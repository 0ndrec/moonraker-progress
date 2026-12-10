//! HTTP client for Moonraker and the background polling thread.

use super::status::{
    Meta, State, Status, klippy_state_status, last_console_error, objects_query, sensor_objects, webcam_snapshot,
};
use serde_json::Value;
use std::sync::mpsc::Sender;
use std::time::Duration;

enum FetchError {
    /// Moonraker answered with an HTTP error (e.g. Klippy not connected).
    Http(u16),
    /// Network/transport failure or invalid JSON.
    Other(String),
}

impl FetchError {
    fn text(&self) -> String {
        match self {
            FetchError::Http(code) => format!("HTTP {code}"),
            FetchError::Other(e) => e.clone(),
        }
    }
}

pub struct Client {
    base: String,
    agent: ureq::Agent,
    meta: Meta,
    /// Filament sensor objects, looked up once per Klipper connection.
    sensors: Option<Vec<String>>,
    /// Webcam snapshot URL, looked up once per Moonraker connection.
    snapshot: Option<Option<String>>,
    last_state: Option<State>,
    console_error: Option<String>,
}

impl Client {
    /// `base` is the printer's web address, e.g. `http://192.168.1.156`.
    pub fn new(base: &str) -> Self {
        Self::with_timeout(base, Duration::from_secs(4))
    }

    pub fn with_timeout(base: &str, timeout: Duration) -> Self {
        let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(timeout)).build().into();
        Client {
            base: base.trim_end_matches('/').to_string(),
            agent,
            meta: Meta::default(),
            sensors: None,
            snapshot: None,
            last_state: None,
            console_error: None,
        }
    }

    fn get(&self, path_and_query: &str) -> Result<Value, FetchError> {
        self.fetch(self.agent.get(format!("{}{path_and_query}", self.base)))
    }

    fn fetch(&self, req: ureq::RequestBuilder<ureq::typestate::WithoutBody>) -> Result<Value, FetchError> {
        let mut resp = req.call().map_err(|e| match e {
            ureq::Error::StatusCode(code) => FetchError::Http(code),
            e => FetchError::Other(e.to_string()),
        })?;
        let text = resp.body_mut().read_to_string().map_err(|e| FetchError::Other(e.to_string()))?;
        let v: Value = serde_json::from_str(&text).map_err(|e| FetchError::Other(e.to_string()))?;
        Ok(v["result"].clone())
    }

    /// Fetches metadata once per file.
    fn load_meta(&mut self, filename: &str) {
        if filename.is_empty() || self.meta.filename == filename {
            return;
        }
        let req = self.agent.get(format!("{}/server/files/metadata", self.base)).query("filename", filename);
        let m = self.fetch(req).unwrap_or(Value::Null);
        self.meta = Meta::from_json(filename, &m);
    }

    /// When the objects query fails with an HTTP error, ask Moonraker why.
    fn klippy_fallback(&self, err: &FetchError) -> Status {
        match self.get("/server/info") {
            Ok(info) => {
                let state = info["klippy_state"].as_str().unwrap_or("disconnected");
                let message = self
                    .get("/printer/info")
                    .ok()
                    .and_then(|p| p["state_message"].as_str().map(|m| m.lines().next().unwrap_or("").to_string()))
                    .unwrap_or_default();
                klippy_state_status(state, message).unwrap_or_else(|| Status::offline(err.text()))
            }
            Err(e) => Status::offline(e.text()),
        }
    }

    pub fn poll(&mut self) -> Status {
        if self.snapshot.is_none() {
            if let Ok(list) = self.get("/server/webcams/list") {
                self.snapshot = Some(webcam_snapshot(&self.base, &list));
            }
        }
        if self.sensors.is_none() {
            if let Ok(list) = self.get("/printer/objects/list") {
                self.sensors = Some(sensor_objects(&list));
            }
        }

        let query = objects_query(self.sensors.as_deref().unwrap_or(&[]));
        let mut st = match self.get(&query) {
            Ok(result) => {
                let filename = result["status"]["print_stats"]["filename"].as_str().unwrap_or("").to_string();
                self.load_meta(&filename);
                Status::from_query(&result, &self.meta)
            }
            Err(e @ FetchError::Http(_)) => self.klippy_fallback(&e),
            Err(e) => {
                self.snapshot = None;
                Status::offline(e.text())
            }
        };
        if matches!(st.state, State::Offline | State::Fault) {
            // Klipper may come back with a different config: look sensors up again.
            self.sensors = None;
        }

        // Read the console only when the state changes to one that needs a reason.
        if self.last_state != Some(st.state) {
            self.console_error = if matches!(st.state, State::Paused | State::Error | State::Cancelled | State::Fault) {
                self.get("/server/gcode_store?count=30").ok().and_then(|s| last_console_error(&s))
            } else {
                None
            };
        }
        self.last_state = Some(st.state);
        st.console_error = self.console_error.clone();
        st.snapshot_url = self.snapshot.clone().flatten();
        st
    }

    /// Downloads the webcam snapshot (JPEG) if there is one.
    pub fn snapshot(agent_timeout: Duration, url: &str) -> Option<Vec<u8>> {
        let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(agent_timeout)).build().into();
        let mut resp = agent.get(url).call().ok()?;
        let bytes = resp.body_mut().with_config().limit(8 * 1024 * 1024).read_to_vec().ok()?;
        (bytes.len() > 100).then_some(bytes)
    }
}

/// Polls `url` forever on a background thread, sending `(index, status)` and calling `wake`
/// after each poll. Stops when the receiver is dropped.
pub fn spawn_poller(
    index: usize,
    url: String,
    interval: Duration,
    tx: Sender<(usize, Status)>,
    wake: impl Fn() + Send + 'static,
) {
    std::thread::spawn(move || {
        let mut client = Client::new(&url);
        loop {
            if tx.send((index, client.poll())).is_err() {
                break;
            }
            wake();
            std::thread::sleep(interval);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::moonraker::State;
    use crate::testing::FakeMoonraker;

    const LIST: &str = r#"{"result": {"objects": ["webhooks", "print_stats", "virtual_sdcard",
        "filament_switch_sensor runout", "filament_motion_sensor encoder", "extruder", "heater_bed"]}}"#;
    const WEBCAMS: &str = r#"{"result": {"webcams": [{"name": "cam", "enabled": true,
        "snapshot_url": "/webcam/?action=snapshot"}]}}"#;

    fn fake() -> FakeMoonraker {
        let f = FakeMoonraker::start();
        f.route("/printer/objects/list", 200, LIST)
            .route("/server/webcams/list", 200, WEBCAMS)
            .route("/server/files/metadata", 200, FakeMoonraker::fixture("metadata.json"))
            .route("/server/gcode_store", 200, r#"{"result": {"gcode_store": []}}"#);
        f
    }

    #[test]
    fn poll_printing_with_sensors_and_webcam() {
        let f = fake();
        f.route("/printer/objects/query", 200, FakeMoonraker::fixture("query_printing.json"));
        let mut c = Client::new(&f.url);
        let st = c.poll();
        assert_eq!(st.state, State::Printing);
        assert_eq!(st.total_layers, Some(270)); // metadata was loaded
        assert_eq!(st.snapshot_url, Some(format!("{}/webcam/?action=snapshot", f.url)));
        // sensor names are part of the query, URL-encoded
        let reqs = f.requests.lock().unwrap().clone();
        let q = reqs.iter().find(|p| p.starts_with("/printer/objects/query")).unwrap();
        assert!(q.contains("filament_switch_sensor%20runout=enabled,filament_detected"), "{q}");
        assert!(q.contains("idle_timeout") && q.contains("webhooks") && q.contains("heater_bed="));
        // lookups happen once, not on every poll
        c.poll();
        assert_eq!(f.requests_to("/printer/objects/list"), 1);
        assert_eq!(f.requests_to("/server/webcams/list"), 1);
        assert_eq!(f.requests_to("/server/gcode_store"), 0, "no console read while printing");
    }

    #[test]
    fn poll_paused_reads_console_once() {
        let f = fake();
        f.route("/printer/objects/query", 200, FakeMoonraker::fixture("query_paused_runout.json")).route(
            "/server/gcode_store",
            200,
            r#"{"result": {"gcode_store": [{"message": "!! Filament jam", "time": 1, "type": "response"}]}}"#,
        );
        let mut c = Client::new(&f.url);
        let st = c.poll();
        assert_eq!(st.state, State::Paused);
        assert_eq!(st.console_error.as_deref(), Some("Filament jam"));
        assert_eq!(st.reason().as_deref(), Some("Filament runout (runout)"));
        let st = c.poll();
        assert_eq!(st.console_error.as_deref(), Some("Filament jam"), "kept while the state lasts");
        assert_eq!(f.requests_to("/server/gcode_store"), 1);
    }

    #[test]
    fn poll_shutdown_is_fault_and_relooks_sensors() {
        let f = fake();
        f.route("/printer/objects/query", 200, FakeMoonraker::fixture("query_shutdown.json"));
        let mut c = Client::new(&f.url);
        let st = c.poll();
        assert_eq!(st.state, State::Fault);
        assert_eq!(st.message, "Lost communication with MCU 'mcu'");
        c.poll();
        assert_eq!(f.requests_to("/printer/objects/list"), 2, "sensors are looked up again after a fault");
    }

    #[test]
    fn klippy_disconnected_falls_back_to_server_info() {
        let f = fake();
        f.route("/printer/objects/query", 503, r#"{"error": {"code": 503, "message": "Klippy Disconnected"}}"#)
            .route("/printer/objects/list", 503, "{}")
            .route("/server/info", 200, r#"{"result": {"klippy_connected": false, "klippy_state": "disconnected"}}"#)
            .route("/printer/info", 503, "{}");
        let st = Client::new(&f.url).poll();
        assert_eq!((st.state, st.message.as_str()), (State::Fault, "Klipper disconnected"));
    }

    #[test]
    fn klippy_startup_is_offline_not_fault() {
        let f = fake();
        f.route("/printer/objects/query", 503, "{}")
            .route("/server/info", 200, r#"{"result": {"klippy_state": "startup"}}"#)
            .route("/printer/info", 200, r#"{"result": {"state_message": "Printer is not ready\nmore"}}"#);
        let st = Client::new(&f.url).poll();
        assert_eq!((st.state, st.message.as_str()), (State::Offline, "Printer is not ready"));
    }

    #[test]
    fn unreachable_printer_is_offline() {
        // a port nothing listens on: connection refused right away
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let st = Client::with_timeout(&format!("http://127.0.0.1:{port}"), Duration::from_secs(1)).poll();
        assert_eq!(st.state, State::Offline);
        assert!(!st.message.is_empty());
    }

    #[test]
    fn snapshot_download() {
        let f = FakeMoonraker::start();
        f.route("/webcam", 200, "x".repeat(500));
        assert_eq!(Client::snapshot(Duration::from_secs(2), &format!("{}/webcam/?action=snapshot", f.url)).unwrap().len(), 500);
        assert_eq!(Client::snapshot(Duration::from_secs(2), &format!("{}/missing", f.url)), None);
    }

    /// Live poll of a real printer: `cargo test -- --ignored --nocapture` (optional MOONRAKER_URL).
    #[test]
    #[ignore]
    fn live_poll() {
        let url = std::env::var("MOONRAKER_URL").unwrap_or("http://192.168.1.156".into());
        let st = Client::new(&url).poll();
        println!("{st:#?}");
        assert_ne!(st.state, State::Offline, "{}", st.message);
    }
}

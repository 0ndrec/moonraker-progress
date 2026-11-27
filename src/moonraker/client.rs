//! HTTP client for Moonraker and the background polling thread.

use super::status::{Meta, Status};
use serde_json::Value;
use std::sync::mpsc::Sender;
use std::time::Duration;

pub struct Client {
    base: String,
    agent: ureq::Agent,
    meta: Meta,
}

impl Client {
    /// `base` is the printer's web address, e.g. `http://192.168.1.156`.
    pub fn new(base: &str) -> Self {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(4)))
            .build()
            .into();
        Client { base: base.trim_end_matches('/').to_string(), agent, meta: Meta::default() }
    }

    fn get_json(&self, req: ureq::RequestBuilder<ureq::typestate::WithoutBody>) -> Result<Value, String> {
        let mut resp = req.call().map_err(|e| e.to_string())?;
        let text = resp.body_mut().read_to_string().map_err(|e| e.to_string())?;
        let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        Ok(v["result"].clone())
    }

    /// Fetches metadata once per file.
    fn load_meta(&mut self, filename: &str) {
        if filename.is_empty() || self.meta.filename == filename {
            return;
        }
        let req = self
            .agent
            .get(format!("{}/server/files/metadata", self.base))
            .query("filename", filename);
        let m = self.get_json(req).unwrap_or(Value::Null);
        self.meta = Meta::from_json(filename, &m);
    }

    pub fn poll(&mut self) -> Status {
        let req = self.agent.get(format!("{}/printer/objects/query?print_stats&virtual_sdcard", self.base));
        let result = match self.get_json(req) {
            Ok(r) => r,
            Err(e) => return Status::offline(e),
        };
        let filename = result["status"]["print_stats"]["filename"].as_str().unwrap_or("").to_string();
        self.load_meta(&filename);
        Status::from_query(&result, &self.meta)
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

    /// Live poll of a real printer: `cargo test -- --ignored --nocapture` (optional MOONRAKER_URL).
    #[test]
    #[ignore]
    fn live_poll() {
        let url = std::env::var("MOONRAKER_URL").unwrap_or("http://192.168.1.156".into());
        let st = Client::new(&url).poll();
        println!("{st:#?}");
        assert_ne!(st.state, State::Offline, "{}", st.message);
    }

    #[test]
    fn unreachable_printer_is_offline() {
        // TEST-NET-1 address, never routable; the request fails fast or times out.
        let st = Client::new("http://192.0.2.1:1").poll();
        assert_eq!(st.state, State::Offline);
        assert!(!st.message.is_empty());
    }
}

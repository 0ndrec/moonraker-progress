//! Printer status model and the pure logic that builds it from Moonraker JSON.

use serde_json::Value;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    /// Moonraker is unreachable, or Klipper is still starting.
    Offline,
    /// Moonraker answers but Klipper is shut down, in error or disconnected.
    Fault,
    #[default]
    Standby,
    Printing,
    Paused,
    Complete,
    Error,
    Cancelled,
}

impl State {
    /// Maps `print_stats.state` from Klipper.
    pub fn from_klipper(s: &str) -> Self {
        match s {
            "printing" => State::Printing,
            "paused" => State::Paused,
            "complete" => State::Complete,
            "error" => State::Error,
            "cancelled" => State::Cancelled,
            _ => State::Standby,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            State::Offline => "offline",
            State::Fault => "Klipper error",
            State::Standby => "idle",
            State::Printing => "printing",
            State::Paused => "paused",
            State::Complete => "complete",
            State::Error => "error",
            State::Cancelled => "cancelled",
        }
    }

    /// A job is loaded and running or paused.
    pub fn is_active(self) -> bool {
        matches!(self, State::Printing | State::Paused)
    }

    /// The job has ended and its parts (or remains) are still on the bed.
    pub fn is_ended(self) -> bool {
        matches!(self, State::Complete | State::Error | State::Cancelled)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Heater {
    /// `extruder`, `heater_bed`, …
    pub name: String,
    pub temperature: f64,
    pub target: f64,
}

impl Heater {
    pub fn is_on(&self) -> bool {
        self.target > 0.0
    }

    /// More than 5 °C below a set target: still heating up.
    pub fn is_heating(&self) -> bool {
        self.is_on() && self.temperature < self.target - 5.0
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FilamentSensor {
    /// The sensor's name from the config, e.g. `runout` for `[filament_switch_sensor runout]`.
    pub name: String,
    pub enabled: bool,
    pub detected: bool,
}

impl FilamentSensor {
    pub fn is_runout(&self) -> bool {
        self.enabled && !self.detected
    }
}

/// Klipper's `idle_timeout` object.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct IdleTimeout {
    /// `Idle`, `Printing` or `Ready`.
    pub state: String,
    /// The runtime timeout, s (includes changes by `SET_IDLE_TIMEOUT`).
    pub timeout: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub state: State,
    pub filename: String,
    /// 0.0..=1.0
    pub progress: f64,
    /// Print time excluding pauses, s.
    pub elapsed: f64,
    /// Estimated time remaining, s.
    pub remaining: Option<f64>,
    pub layer: Option<u32>,
    pub total_layers: Option<u32>,
    /// Filament used / total, mm.
    pub filament_used: f64,
    pub filament_total: Option<f64>,
    pub model: Option<String>,
    /// Klipper's print message, Klipper's state message when `Fault`, or the connection error when `Offline`.
    pub message: String,
    /// Byte position in the G-code file (stall detection).
    pub file_position: f64,
    pub heaters: Vec<Heater>,
    pub idle_timeout: Option<IdleTimeout>,
    pub sensors: Vec<FilamentSensor>,
    /// The last `!!` error line from the G-code console, read when the state changes.
    pub console_error: Option<String>,
    /// Absolute URL of a webcam snapshot, if the printer has a webcam.
    pub snapshot_url: Option<String>,
}

impl Status {
    pub fn offline(msg: impl Into<String>) -> Self {
        Status { state: State::Offline, message: msg.into(), ..Default::default() }
    }

    pub fn fault(msg: impl Into<String>) -> Self {
        Status { state: State::Fault, message: msg.into(), ..Default::default() }
    }

    /// Builds the status from the `result` of `/printer/objects/query` and the file's metadata.
    pub fn from_query(result: &Value, meta: &Meta) -> Self {
        let status = &result["status"];
        if let Some(st) = klippy_status(&status["webhooks"]) {
            return st;
        }

        let ps = &status["print_stats"];
        let sd = &status["virtual_sdcard"];
        if ps.is_null() {
            return Status::offline("Klipper not ready");
        }

        let state = State::from_klipper(ps["state"].as_str().unwrap_or(""));
        let filename = ps["filename"].as_str().unwrap_or("").to_string();
        let same_file = meta.filename == filename;

        let position = sd["file_position"].as_f64().unwrap_or(0.0);
        let mut progress = file_progress(
            position,
            if same_file { meta.start_byte } else { None },
            if same_file { meta.end_byte } else { None },
        )
        .unwrap_or_else(|| sd["progress"].as_f64().unwrap_or(0.0))
        .clamp(0.0, 1.0);
        if state == State::Complete {
            progress = 1.0;
        }

        let elapsed = ps["print_duration"].as_f64().unwrap_or(0.0);
        let estimated = if same_file { meta.estimated_time } else { None };
        let remaining = if state.is_active() { estimate_remaining(progress, elapsed, estimated) } else { None };

        let info = &ps["info"];
        let meta_layers = if same_file { meta.layer_count } else { None };
        Status {
            state,
            filename,
            progress,
            elapsed,
            remaining,
            layer: info["current_layer"].as_u64().map(|v| v as u32),
            total_layers: info["total_layer"].as_u64().map(|v| v as u32).or(meta_layers),
            filament_used: ps["filament_used"].as_f64().unwrap_or(0.0),
            filament_total: if same_file { meta.filament_total } else { None },
            model: if same_file { meta.model.clone() } else { None },
            message: ps["message"].as_str().unwrap_or("").to_string(),
            file_position: position,
            heaters: heaters(status),
            idle_timeout: idle_timeout(&status["idle_timeout"]),
            sensors: filament_sensors(status),
            console_error: None,
            snapshot_url: None,
        }
    }

    pub fn heater(&self, name: &str) -> Option<&Heater> {
        self.heaters.iter().find(|h| h.name == name)
    }

    /// The most specific known cause of a pause, error or fault.
    pub fn reason(&self) -> Option<String> {
        if let Some(s) = self.sensors.iter().find(|s| s.is_runout()) {
            return Some(format!("Filament runout ({})", s.name));
        }
        let message = self.message.trim();
        if !message.is_empty() {
            return Some(first_line(message).to_string());
        }
        self.console_error.clone()
    }
}

fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or(s).trim()
}

/// `webhooks` → a `Fault`/`Offline` status if Klipper is not ready, else `None`.
fn klippy_status(webhooks: &Value) -> Option<Status> {
    let state = webhooks["state"].as_str()?;
    let msg = first_line(webhooks["state_message"].as_str().unwrap_or("")).to_string();
    klippy_state_status(state, msg)
}

/// Maps a Klipper/Klippy state (`webhooks.state` or `/server/info` `klippy_state`).
pub fn klippy_state_status(state: &str, message: String) -> Option<Status> {
    match state {
        "ready" => None,
        "startup" => Some(Status::offline(if message.is_empty() { "Klipper starting".into() } else { message })),
        "shutdown" | "error" | "disconnected" => {
            let msg = if message.is_empty() { format!("Klipper {state}") } else { message };
            Some(Status::fault(msg))
        }
        other => Some(Status::fault(format!("Klipper {other}"))),
    }
}

fn heaters(status: &Value) -> Vec<Heater> {
    ["extruder", "heater_bed"]
        .iter()
        .filter_map(|name| {
            let h = &status[*name];
            Some(Heater {
                name: name.to_string(),
                temperature: h["temperature"].as_f64()?,
                target: h["target"].as_f64().unwrap_or(0.0),
            })
        })
        .collect()
}

fn idle_timeout(v: &Value) -> Option<IdleTimeout> {
    Some(IdleTimeout { state: v["state"].as_str()?.to_string(), timeout: v["idle_timeout"].as_f64().unwrap_or(600.0) })
}

pub const SENSOR_PREFIXES: [&str; 2] = ["filament_switch_sensor ", "filament_motion_sensor "];

fn filament_sensors(status: &Value) -> Vec<FilamentSensor> {
    let Some(map) = status.as_object() else { return Vec::new() };
    let mut sensors: Vec<_> = map
        .iter()
        .filter_map(|(key, v)| {
            let name = SENSOR_PREFIXES.iter().find_map(|p| key.strip_prefix(p))?;
            Some(FilamentSensor {
                name: name.to_string(),
                enabled: v["enabled"].as_bool().unwrap_or(false),
                detected: v["filament_detected"].as_bool().unwrap_or(true),
            })
        })
        .collect();
    sensors.sort_by(|a, b| a.name.cmp(&b.name));
    sensors
}

/// Filament sensor objects from `/printer/objects/list`.
pub fn sensor_objects(list: &Value) -> Vec<String> {
    list["objects"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|o| o.as_str())
                .filter(|o| SENSOR_PREFIXES.iter().any(|p| o.starts_with(p)))
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

/// The objects query path. Object names may contain spaces, which are percent-encoded.
pub fn objects_query(sensors: &[String]) -> String {
    let mut q = String::from(
        "/printer/objects/query?print_stats&virtual_sdcard&webhooks&idle_timeout\
         &extruder=temperature,target&heater_bed=temperature,target",
    );
    for s in sensors {
        q.push('&');
        q.push_str(&s.replace('%', "%25").replace(' ', "%20").replace('&', "%26"));
        q.push_str("=enabled,filament_detected");
    }
    q
}

/// The last error (`!! …`) response in `/server/gcode_store`.
pub fn last_console_error(store: &Value) -> Option<String> {
    store["gcode_store"].as_array()?.iter().rev().find_map(|e| {
        let msg = e["message"].as_str()?;
        (e["type"].as_str() == Some("response") && msg.starts_with("!!"))
            .then(|| first_line(msg.trim_start_matches('!')).to_string())
            .filter(|m| !m.is_empty())
    })
}

/// Snapshot URL of the first enabled webcam from `/server/webcams/list`, made absolute.
pub fn webcam_snapshot(base: &str, list: &Value) -> Option<String> {
    let url = list["webcams"].as_array()?.iter().find_map(|w| {
        let enabled = w["enabled"].as_bool().unwrap_or(true);
        let url = w["snapshot_url"].as_str().unwrap_or("").trim();
        (enabled && !url.is_empty()).then(|| url.to_string())
    })?;
    Some(if url.contains("://") {
        url
    } else if url.starts_with('/') {
        format!("{base}{url}")
    } else {
        format!("{base}/{url}")
    })
}

/// G-code file metadata from `/server/files/metadata`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Meta {
    pub filename: String,
    pub start_byte: Option<f64>,
    pub end_byte: Option<f64>,
    pub estimated_time: Option<f64>,
    pub layer_count: Option<u32>,
    pub filament_total: Option<f64>,
    pub model: Option<String>,
}

impl Meta {
    /// Parses the `result` object. A missing or failed lookup gives empty metadata for `filename`.
    pub fn from_json(filename: &str, m: &Value) -> Self {
        Meta {
            filename: filename.to_string(),
            start_byte: m["gcode_start_byte"].as_f64(),
            end_byte: m["gcode_end_byte"].as_f64(),
            estimated_time: m["estimated_time"].as_f64().filter(|t| *t > 0.0),
            layer_count: m["layer_count"].as_u64().map(|v| v as u32),
            filament_total: m["filament_total"].as_f64().filter(|t| *t > 0.0),
            model: m["printer_model"].as_str().filter(|s| !s.is_empty()).map(String::from),
        }
    }
}

/// Progress like Mainsail: the file position between the first and last G-code byte
/// (skips the slicer header and thumbnails). `None` if the metadata is unknown.
pub fn file_progress(position: f64, start: Option<f64>, end: Option<f64>) -> Option<f64> {
    match (start, end) {
        (Some(s), Some(e)) if e > s && position > 0.0 => Some(((position - s) / (e - s)).clamp(0.0, 1.0)),
        _ => None,
    }
}

/// Blends from the slicer estimate (early in the print) to the file-progress estimate (late).
pub fn estimate_remaining(progress: f64, elapsed: f64, slicer_total: Option<f64>) -> Option<f64> {
    let p = progress;
    let by_file = (p > 0.005 && elapsed > 0.0).then(|| elapsed / p - elapsed);
    let by_slicer = slicer_total.map(|t| (t - elapsed).max(0.0));
    match (by_file, by_slicer) {
        (Some(f), Some(s)) => Some(s * (1.0 - p) + f * p),
        (Some(f), None) => Some(f),
        (None, s) => s,
    }
    .map(|v| v.max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture(name: &str) -> Value {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        let v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        v["result"].clone()
    }

    fn real_meta() -> Meta {
        Meta::from_json("DD_Radiator_Fixture_PETG_4h46m.gcode", &fixture("metadata.json"))
    }

    #[test]
    fn klipper_states() {
        assert_eq!(State::from_klipper("printing"), State::Printing);
        assert_eq!(State::from_klipper("paused"), State::Paused);
        assert_eq!(State::from_klipper("complete"), State::Complete);
        assert_eq!(State::from_klipper("error"), State::Error);
        assert_eq!(State::from_klipper("cancelled"), State::Cancelled);
        assert_eq!(State::from_klipper("standby"), State::Standby);
        assert_eq!(State::from_klipper("something new"), State::Standby);
        assert!(State::Printing.is_active() && State::Paused.is_active());
        assert!(!State::Complete.is_active() && !State::Offline.is_active() && !State::Fault.is_active());
        assert!(State::Complete.is_ended() && State::Error.is_ended() && State::Cancelled.is_ended());
        assert!(!State::Standby.is_ended() && !State::Fault.is_ended());
    }

    #[test]
    fn metadata_from_real_printer() {
        let m = real_meta();
        assert_eq!(m.start_byte, Some(14436.0));
        assert_eq!(m.end_byte, Some(12174923.0));
        assert_eq!(m.estimated_time, Some(17153.0));
        assert_eq!(m.layer_count, Some(270));
        assert_eq!(m.model.as_deref(), Some("Creality Ender-3 V2"));
    }

    #[test]
    fn metadata_missing_fields() {
        let m = Meta::from_json("a.gcode", &json!({"estimated_time": 0, "printer_model": ""}));
        assert_eq!(m.filename, "a.gcode");
        assert_eq!(m.estimated_time, None);
        assert_eq!(m.model, None);
        assert_eq!(Meta::from_json("a.gcode", &Value::Null).start_byte, None);
    }

    #[test]
    fn status_from_real_printer() {
        let st = Status::from_query(&fixture("query_printing.json"), &real_meta());
        assert_eq!(st.state, State::Printing);
        assert_eq!(st.filename, "DD_Radiator_Fixture_PETG_4h46m.gcode");
        // (1721400 - 14436) / (12174923 - 14436) ≈ 14.04 %, slightly below virtual_sdcard's 14.11 %
        assert!((st.progress - 0.14037).abs() < 1e-4, "{}", st.progress);
        assert_eq!(st.file_position, 1721400.0);
        assert_eq!(st.total_layers, Some(270));
        assert_eq!(st.layer, None);
        assert_eq!(st.filament_total, Some(10981.74));
        let rem = st.remaining.unwrap();
        // between the slicer (17153 - 2622 s) and file-based (~16055 s) estimates
        assert!((14_500.0..16_100.0).contains(&rem), "{rem}");
        // the old fixture has no webhooks/heaters: treated as ready, no heater data
        assert!(st.heaters.is_empty() && st.sensors.is_empty() && st.idle_timeout.is_none());
    }

    #[test]
    fn status_without_metadata_uses_sdcard_progress() {
        let st = Status::from_query(&fixture("query_printing.json"), &Meta::default());
        assert!((st.progress - 0.14109).abs() < 1e-4);
        assert_eq!(st.model, None);
        assert_eq!(st.total_layers, None);
    }

    #[test]
    fn metadata_of_another_file_is_ignored() {
        let mut meta = real_meta();
        meta.filename = "other.gcode".into();
        let st = Status::from_query(&fixture("query_printing.json"), &meta);
        assert_eq!(st.filament_total, None);
        assert!((st.progress - 0.14109).abs() < 1e-4);
    }

    #[test]
    fn complete_is_full_and_has_no_remaining() {
        let q = json!({"status": {
            "print_stats": {"state": "complete", "filename": "a.gcode", "print_duration": 100.0,
                            "info": {"current_layer": 270, "total_layer": 270}},
            "virtual_sdcard": {"progress": 0.998, "file_position": 0}
        }});
        let st = Status::from_query(&q, &Meta::default());
        assert_eq!(st.state, State::Complete);
        assert_eq!(st.progress, 1.0);
        assert_eq!(st.remaining, None);
        assert_eq!((st.layer, st.total_layers), (Some(270), Some(270)));
    }

    #[test]
    fn missing_print_stats_means_klipper_not_ready() {
        let st = Status::from_query(&json!({"status": {}}), &Meta::default());
        assert_eq!(st.state, State::Offline);
        assert_eq!(st.message, "Klipper not ready");
    }

    #[test]
    fn paused_with_heaters_sensor_and_idle_timeout() {
        let st = Status::from_query(&fixture("query_paused_runout.json"), &Meta::default());
        assert_eq!(st.state, State::Paused);
        assert_eq!(
            st.heater("extruder"),
            Some(&Heater { name: "extruder".into(), temperature: 239.8, target: 240.0 })
        );
        assert_eq!(st.heater("heater_bed").unwrap().target, 80.0);
        assert_eq!(st.idle_timeout, Some(IdleTimeout { state: "Ready".into(), timeout: 43200.0 }));
        assert_eq!(
            st.sensors,
            vec![
                FilamentSensor { name: "encoder".into(), enabled: false, detected: true },
                FilamentSensor { name: "runout".into(), enabled: true, detected: false },
            ]
        );
        assert_eq!(st.reason().as_deref(), Some("Filament runout (runout)"));
    }

    #[test]
    fn klipper_shutdown_is_a_fault() {
        let st = Status::from_query(&fixture("query_shutdown.json"), &Meta::default());
        assert_eq!(st.state, State::Fault);
        assert_eq!(st.message, "Lost communication with MCU 'mcu'");
        assert_eq!(st.reason().as_deref(), Some("Lost communication with MCU 'mcu'"));
    }

    #[test]
    fn klippy_states() {
        assert_eq!(klippy_state_status("ready", String::new()), None);
        assert_eq!(klippy_state_status("startup", String::new()).unwrap().state, State::Offline);
        let d = klippy_state_status("disconnected", String::new()).unwrap();
        assert_eq!((d.state, d.message.as_str()), (State::Fault, "Klipper disconnected"));
        assert_eq!(klippy_state_status("error", "Config error".into()).unwrap().message, "Config error");
    }

    #[test]
    fn reasons_in_order_of_specificity() {
        let mut st = Status { state: State::Error, ..Default::default() };
        assert_eq!(st.reason(), None);
        st.console_error = Some("Move out of range: 0.000 300.000".into());
        assert_eq!(st.reason().as_deref(), Some("Move out of range: 0.000 300.000"));
        st.message = "Heater extruder not heating at expected rate\nSee the 'verify_heater' section".into();
        assert_eq!(st.reason().as_deref(), Some("Heater extruder not heating at expected rate"));
        st.sensors = vec![FilamentSensor { name: "runout".into(), enabled: true, detected: false }];
        assert_eq!(st.reason().as_deref(), Some("Filament runout (runout)"));
        st.sensors[0].enabled = false; // a disabled sensor is not a reason
        assert_eq!(st.reason().as_deref(), Some("Heater extruder not heating at expected rate"));
    }

    #[test]
    fn heater_states() {
        let h = |temperature, target| Heater { name: "extruder".into(), temperature, target };
        assert!(!h(25.0, 0.0).is_on());
        assert!(h(150.0, 240.0).is_heating());
        assert!(!h(237.0, 240.0).is_heating());
        assert!(!h(25.0, 0.0).is_heating());
    }

    #[test]
    fn sensor_objects_and_query() {
        let list = json!({"objects": ["webhooks", "filament_switch_sensor runout", "extruder",
                                      "filament_motion_sensor my encoder", "filament_switch_sensorx"]});
        let sensors = sensor_objects(&list);
        assert_eq!(sensors, vec!["filament_switch_sensor runout", "filament_motion_sensor my encoder"]);
        let q = objects_query(&sensors);
        assert!(q.starts_with("/printer/objects/query?print_stats&virtual_sdcard&webhooks&idle_timeout"));
        assert!(q.ends_with(
            "&filament_switch_sensor%20runout=enabled,filament_detected\
             &filament_motion_sensor%20my%20encoder=enabled,filament_detected"
        ));
        assert!(!q.contains(' '));
    }

    #[test]
    fn console_errors() {
        let store = json!({"gcode_store": [
            {"message": "!! Must home axis first: 0.000 0.000 0.300", "time": 1.0, "type": "response"},
            {"message": "PAUSE", "time": 2.0, "type": "command"},
            {"message": "// Print paused", "time": 3.0, "type": "response"},
        ]});
        assert_eq!(last_console_error(&store).as_deref(), Some("Must home axis first: 0.000 0.000 0.300"));
        assert_eq!(last_console_error(&json!({"gcode_store": [{"message": "!! ", "type": "response"}]})), None);
        assert_eq!(last_console_error(&json!({"gcode_store": []})), None);
        assert_eq!(last_console_error(&Value::Null), None);
    }

    #[test]
    fn webcam_snapshots() {
        let base = "http://192.168.1.5";
        let list = |url: &str, enabled: bool| json!({"webcams": [{"name": "cam", "enabled": enabled, "snapshot_url": url}]});
        assert_eq!(
            webcam_snapshot(base, &list("/webcam/?action=snapshot", true)).as_deref(),
            Some("http://192.168.1.5/webcam/?action=snapshot")
        );
        assert_eq!(webcam_snapshot(base, &list("webcam/snap.jpg", true)).as_deref(), Some("http://192.168.1.5/webcam/snap.jpg"));
        assert_eq!(webcam_snapshot(base, &list("http://cam.local/s.jpg", true)).as_deref(), Some("http://cam.local/s.jpg"));
        assert_eq!(webcam_snapshot(base, &list("/webcam/?action=snapshot", false)), None);
        assert_eq!(webcam_snapshot(base, &list("", true)), None);
        assert_eq!(webcam_snapshot(base, &json!({"webcams": []})), None);
    }

    #[test]
    fn file_progress_edges() {
        assert_eq!(file_progress(0.0, Some(10.0), Some(110.0)), None);
        assert_eq!(file_progress(60.0, Some(10.0), Some(110.0)), Some(0.5));
        assert_eq!(file_progress(5.0, Some(10.0), Some(110.0)), Some(0.0));
        assert_eq!(file_progress(500.0, Some(10.0), Some(110.0)), Some(1.0));
        assert_eq!(file_progress(60.0, None, Some(110.0)), None);
        assert_eq!(file_progress(60.0, Some(110.0), Some(10.0)), None);
    }

    #[test]
    fn remaining_estimates() {
        assert_eq!(estimate_remaining(0.0, 0.0, None), None);
        assert_eq!(estimate_remaining(0.0, 0.0, Some(3600.0)), Some(3600.0));
        assert_eq!(estimate_remaining(0.25, 600.0, None), Some(1800.0));
        assert_eq!(estimate_remaining(0.5, 1000.0, Some(4000.0)), Some(2000.0));
        let r = estimate_remaining(0.9, 5000.0, Some(4000.0)).unwrap();
        assert!(r > 0.0 && r < 600.0, "{r}");
    }
}

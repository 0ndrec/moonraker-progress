//! Printer status model and the pure logic that builds it from Moonraker JSON.

use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Offline,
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
}

#[derive(Clone, Debug, PartialEq)]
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
    /// Klipper message, or the connection error when offline.
    pub message: String,
}

impl Status {
    pub fn offline(msg: impl Into<String>) -> Self {
        Status {
            state: State::Offline,
            filename: String::new(),
            progress: 0.0,
            elapsed: 0.0,
            remaining: None,
            layer: None,
            total_layers: None,
            filament_used: 0.0,
            filament_total: None,
            model: None,
            message: msg.into(),
        }
    }

    /// Builds the status from the `result` of
    /// `/printer/objects/query?print_stats&virtual_sdcard` and the current file's metadata.
    pub fn from_query(result: &Value, meta: &Meta) -> Self {
        let ps = &result["status"]["print_stats"];
        let sd = &result["status"]["virtual_sdcard"];
        if ps.is_null() {
            return Status::offline("Klipper not ready");
        }

        let state = State::from_klipper(ps["state"].as_str().unwrap_or(""));
        let filename = ps["filename"].as_str().unwrap_or("").to_string();
        let same_file = meta.filename == filename;

        let mut progress = file_progress(
            sd["file_position"].as_f64().unwrap_or(0.0),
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
        }
    }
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
        assert!(!State::Complete.is_active() && !State::Offline.is_active());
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
        assert_eq!(st.total_layers, Some(270));
        assert_eq!(st.layer, None);
        assert_eq!(st.filament_total, Some(10981.74));
        let rem = st.remaining.unwrap();
        // between the slicer (17153 - 2622 s) and file-based (~16055 s) estimates
        assert!((14_500.0..16_100.0).contains(&rem), "{rem}");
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
        // nothing known yet
        assert_eq!(estimate_remaining(0.0, 0.0, None), None);
        // start of print: slicer only
        assert_eq!(estimate_remaining(0.0, 0.0, Some(3600.0)), Some(3600.0));
        // file only: 25 % in 600 s → 1800 s left
        assert_eq!(estimate_remaining(0.25, 600.0, None), Some(1800.0));
        // blend at 50 %: slicer says 3000 s left, file says 1000 s → 2000 s
        assert_eq!(estimate_remaining(0.5, 1000.0, Some(4000.0)), Some(2000.0));
        // slower than slicer: slicer part clamps at 0, file part keeps it positive
        let r = estimate_remaining(0.9, 5000.0, Some(4000.0)).unwrap();
        assert!(r > 0.0 && r < 600.0, "{r}");
    }
}

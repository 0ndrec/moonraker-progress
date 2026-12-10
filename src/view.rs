//! Pure presentation logic: everything the user reads (tooltip, menu lines, notifications),
//! built from a `Status` and the monitor's state. No Windows APIs here, so it is fully unit-tested.

use crate::monitor::{AttentionKind, Event};
use crate::moonraker::{State, Status};
use chrono::NaiveDateTime;

/// `3h 05m`, `12m`, `45s`
pub fn duration(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    let (h, m) = (s / 3600, s % 3600 / 60);
    match (h, m) {
        (0, 0) => format!("{s}s"),
        (0, m) => format!("{m}m"),
        (h, m) => format!("{h}h {m:02}m"),
    }
}

/// Wall-clock finish time: `21:31` today, `Nov 28 02:10` on another day.
pub fn finish_time(now: NaiveDateTime, remaining: f64) -> String {
    let eta = now + chrono::Duration::seconds(remaining as i64);
    if eta.date() == now.date() {
        eta.format("%H:%M").to_string()
    } else {
        eta.format("%b %d %H:%M").to_string()
    }
}

/// Cuts to `max` characters with an ellipsis.
pub fn short(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let head: String = s.chars().take(max.saturating_sub(1)).collect();
        format!("{head}…")
    }
}

/// `gcodes/sub/Part_PETG.gcode` → `Part_PETG`
pub fn file_title(path: &str) -> &str {
    let f = path.rsplit('/').next().unwrap_or(path);
    f.strip_suffix(".gcode").unwrap_or(f)
}

pub fn layer(st: &Status) -> Option<String> {
    match (st.layer, st.total_layers) {
        (Some(l), Some(t)) => Some(format!("Layer {l}/{t}")),
        (Some(l), None) => Some(format!("Layer {l}")),
        _ => None,
    }
}

fn percent(st: &Status) -> u32 {
    (st.progress * 100.0).floor() as u32
}

fn left(rem: f64, now: NaiveDateTime) -> String {
    format!("{} left · done at {}", duration(rem), finish_time(now, rem))
}

/// What the monitor knows beyond the raw status.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Watch {
    /// Unacknowledged attention and how long it has lasted, s.
    pub attention: Option<(AttentionKind, f64)>,
    /// Seconds until Klipper's idle timeout fires during a pause.
    pub pause_left: Option<f64>,
}

/// `parts waiting 47m`, `paused 12m`, …
pub fn attention_text(kind: AttentionKind, waiting: f64) -> String {
    let what = match kind {
        AttentionKind::Finished => "parts waiting",
        AttentionKind::Failed => "failed",
        AttentionKind::Cancelled => "cancelled",
        AttentionKind::Paused => "paused",
        AttentionKind::Fault => "Klipper error",
        AttentionKind::ConnectionLost => "not responding",
    };
    format!("{what} {}", duration(waiting))
}

fn pause_left_text(left: f64) -> String {
    format!("heaters off in {} (idle timeout)", duration(left))
}

/// Tray tooltip. Windows cuts tooltips at 127 characters.
pub fn tooltip(name: &str, st: &Status, w: Watch, now: NaiveDateTime) -> String {
    let mut tip = if st.state.is_active() {
        format!("{name}: {}% · {}", percent(st), st.state.label())
    } else {
        format!("{name}: {}", st.state.label())
    };
    if let Some((kind, waiting)) = w.attention {
        tip.push_str(" · ");
        tip.push_str(&attention_text(kind, waiting));
    }
    let file = file_title(&st.filename);
    if !file.is_empty() && !matches!(st.state, State::Offline | State::Fault) {
        tip.push('\n');
        tip.push_str(&short(file, 48));
    }
    if let Some(l) = w.pause_left {
        tip.push('\n');
        tip.push_str(&pause_left_text(l));
    } else if let Some(rem) = st.remaining {
        tip.push('\n');
        tip.push_str(&left(rem, now));
    }
    short(&tip, 127)
}

/// The four read-only lines at the top of the tray menu.
pub fn menu_lines(name: &str, st: &Status, w: Watch, now: NaiveDateTime) -> [String; 4] {
    let mut head = match st.state {
        s if s.is_active() => format!("{name} — {} {:.1}%", s.label(), st.progress * 100.0),
        State::Offline | State::Fault => format!("{name} — {} ({})", st.state.label(), short(&st.message, 40)),
        s => format!("{name} — {}", s.label()),
    };
    if let Some((kind, waiting)) = w.attention {
        head.push_str(" · ");
        head.push_str(&attention_text(kind, waiting));
    }
    let file = file_title(&st.filename);
    let file = if file.is_empty() { "File: —".to_string() } else { format!("File: {}", short(file, 60)) };
    let time = match (w.pause_left, st.remaining) {
        (Some(l), _) => format!("Elapsed {} · {}", duration(st.elapsed), pause_left_text(l)),
        (None, Some(rem)) => format!("Elapsed {} · {}", duration(st.elapsed), left(rem, now)),
        (None, None) if st.elapsed > 0.0 => format!("Print time: {}", duration(st.elapsed)),
        _ => "Time: —".to_string(),
    };
    let mut extra = Vec::new();
    if matches!(st.state, State::Paused | State::Error | State::Cancelled) {
        if let Some(r) = st.reason() {
            extra.push(short(&r, 60));
        }
    }
    match (layer(st), st.total_layers) {
        (Some(l), _) => extra.push(l),
        (None, Some(t)) => extra.push(format!("{t} layers")),
        _ => {}
    }
    if st.filament_used > 0.0 {
        extra.push(match st.filament_total {
            Some(t) => format!("Filament {:.2}/{:.2} m", st.filament_used / 1000.0, t / 1000.0),
            None => format!("Filament {:.2} m", st.filament_used / 1000.0),
        });
    }
    let extra = if extra.is_empty() { "—".to_string() } else { extra.join(" · ") };
    [head, file, time, extra]
}

/// Contents of the live progress notification.
#[derive(Debug, Clone, PartialEq)]
pub struct ProgressView {
    /// Above the bar (layer), may be empty.
    pub title: String,
    pub value: f64,
    /// Right of the bar.
    pub value_text: String,
    /// Under the bar.
    pub status: String,
}

pub fn progress_view(st: &Status, w: Watch, now: NaiveDateTime) -> ProgressView {
    let status = if st.state == State::Paused {
        let mut s = match st.reason() {
            Some(r) => format!("Paused: {}", short(&r, 40)),
            None => "Paused".to_string(),
        };
        if let Some(l) = w.pause_left {
            s.push_str(" · ");
            s.push_str(&pause_left_text(l));
        }
        s
    } else {
        match st.remaining {
            Some(rem) => format!("Printing · {}", left(rem, now)),
            None => "Printing".to_string(),
        }
    };
    ProgressView { title: layer(st).unwrap_or_default(), value: st.progress, value_text: format!("{}%", percent(st)), status }
}

/// What to do with the progress notification after a status update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgressToast {
    Keep,
    /// A print started (or was already running when the app started): show a new one.
    Show,
    /// Update in place (only while the user has not dismissed it).
    Update,
    /// The print ended: remove it.
    Remove,
}

pub fn progress_toast(was_active: bool, is_active: bool, live: bool) -> ProgressToast {
    match (was_active, is_active) {
        (false, true) => ProgressToast::Show,
        (true, true) if live => ProgressToast::Update,
        (true, false) => ProgressToast::Remove,
        _ => ProgressToast::Keep,
    }
}

fn heater_label(name: &str) -> &str {
    match name {
        "extruder" => "nozzle",
        "heater_bed" => "bed",
        other => other,
    }
}

/// Text of a notification for a monitor event (the title is the printer name).
/// `None` for events that need no notification.
pub fn event_text(ev: &Event, st: &Status, progress_toast_enabled: bool) -> Option<String> {
    let with_reason = |what: String, reason: &Option<String>| match reason {
        Some(r) => format!("{what}: {r}"),
        None => what,
    };
    let msg = match ev {
        Event::Started if progress_toast_enabled => return None,
        Event::Started => "Print started".to_string(),
        Event::Resumed => return None,
        Event::Finished => format!("Print complete in {} — parts are ready", duration(st.elapsed)),
        Event::Failed { reason } => with_reason("Print failed".into(), reason),
        Event::Cancelled => "Print cancelled — clear the bed".to_string(),
        Event::Paused { reason } => with_reason(format!("Paused at {}%", percent(st)), reason),
        Event::Fault { message } => format!("Klipper error: {message}"),
        Event::Recovered => "Klipper is ready again".to_string(),
        Event::ConnectionLost => "Printer is not responding".to_string(),
        Event::Reconnected => "Printer is back online".to_string(),
        Event::Reminder { kind, waiting } => match kind {
            AttentionKind::Finished => format!("Finished {} ago — parts are waiting on the bed", duration(*waiting)),
            AttentionKind::Failed => {
                with_reason(format!("Failed {} ago — the bed needs clearing", duration(*waiting)), &st.reason())
            }
            AttentionKind::Cancelled => format!("Cancelled {} ago — the bed needs clearing", duration(*waiting)),
            AttentionKind::Paused => with_reason(format!("Still paused after {}", duration(*waiting)), &st.reason()),
            AttentionKind::Fault => format!("Klipper error for {}: {}", duration(*waiting), short(&st.message, 60)),
            AttentionKind::ConnectionLost => format!("Not responding for {}", duration(*waiting)),
        },
        Event::PauseTimeoutSoon { left } => format!(
            "Paused print: Klipper turns heaters and motors off in {}. Resume, or raise it with SET_IDLE_TIMEOUT.",
            duration(*left)
        ),
        Event::PauseTimedOut => {
            "Idle timeout turned heaters and motors off during the pause — the print may not be resumable".to_string()
        }
        Event::Stalled { secs } => format!("No progress for {} — the print may be stuck", duration(*secs)),
        Event::HeatersLeftOn { heaters, secs } => {
            let list: Vec<String> = heaters.iter().map(|(n, t)| format!("{} {t:.0}°C", heater_label(n))).collect();
            format!("Heaters still on {} after the print: {}", duration(*secs), list.join(", "))
        }
    };
    let file = file_title(&st.filename);
    let job_related = !matches!(
        ev,
        Event::Fault { .. } | Event::Recovered | Event::ConnectionLost | Event::Reconnected | Event::HeatersLeftOn { .. }
    );
    Some(if job_related && !file.is_empty() { format!("{msg}\n{file}") } else { msg })
}

/// The question asked after a network scan found printers: `(name, url)`.
pub fn found_printers_question(found: &[(String, String)]) -> String {
    let list: Vec<String> = found.iter().map(|(name, url)| format!("•  {name} — {url}")).collect();
    let what = if found.len() == 1 { "a printer".to_string() } else { format!("{} printers", found.len()) };
    format!("Found {what} on the network:\n\n{}\n\nAdd to Moonraker Progress?", list.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::moonraker::{FilamentSensor, Heater};
    use chrono::NaiveDate;

    fn now() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 11, 27).unwrap().and_hms_opt(17, 14, 0).unwrap()
    }

    fn printing() -> Status {
        Status {
            state: State::Printing,
            filename: "sub/DD_Radiator_Fixture_PETG_4h46m.gcode".into(),
            progress: 0.1234,
            elapsed: 1800.0,
            remaining: Some(4.0 * 3600.0 + 9.0 * 60.0),
            layer: Some(33),
            total_layers: Some(270),
            filament_used: 1234.0,
            filament_total: Some(10981.74),
            ..Default::default()
        }
    }

    fn with_state(state: State) -> Status {
        Status { state, ..printing() }
    }

    fn runout() -> Vec<FilamentSensor> {
        vec![FilamentSensor { name: "runout".into(), enabled: true, detected: false }]
    }

    const NONE: Watch = Watch { attention: None, pause_left: None };

    #[test]
    fn durations() {
        assert_eq!(duration(-5.0), "0s");
        assert_eq!(duration(45.9), "45s");
        assert_eq!(duration(60.0), "1m");
        assert_eq!(duration(3599.0), "59m");
        assert_eq!(duration(3600.0), "1h 00m");
        assert_eq!(duration(4.0 * 3600.0 + 9.0 * 60.0 + 30.0), "4h 09m");
    }

    #[test]
    fn finish_times() {
        assert_eq!(finish_time(now(), 4.0 * 3600.0 + 17.0 * 60.0), "21:31");
        assert_eq!(finish_time(now(), 9.0 * 3600.0), "Nov 28 02:14");
    }

    #[test]
    fn text_helpers() {
        assert_eq!(short("abc", 3), "abc");
        assert_eq!(short("abcdef", 4), "abc…");
        assert_eq!(short("привет мир", 4), "при…");
        assert_eq!(file_title("a/b/Part.gcode"), "Part");
        assert_eq!(file_title("Part.gco"), "Part.gco");
        assert_eq!(file_title(""), "");
        assert_eq!(layer(&printing()).as_deref(), Some("Layer 33/270"));
        assert_eq!(layer(&Status { layer: None, ..printing() }), None);
    }

    #[test]
    fn tooltip_while_printing() {
        assert_eq!(
            tooltip("Ender-3 V2", &printing(), NONE, now()),
            "Ender-3 V2: 12% · printing\nDD_Radiator_Fixture_PETG_4h46m\n4h 09m left · done at 21:23"
        );
    }

    #[test]
    fn tooltip_with_attention_and_pause() {
        let done = Status { remaining: None, ..with_state(State::Complete) };
        let w = Watch { attention: Some((AttentionKind::Finished, 47.0 * 60.0)), pause_left: None };
        assert_eq!(tooltip("E", &done, w, now()), "E: complete · parts waiting 47m\nDD_Radiator_Fixture_PETG_4h46m");
        let w = Watch { attention: Some((AttentionKind::Paused, 60.0)), pause_left: Some(240.0) };
        assert_eq!(
            tooltip("E", &with_state(State::Paused), w, now()),
            "E: 12% · paused · paused 1m\nDD_Radiator_Fixture_PETG_4h46m\nheaters off in 4m (idle timeout)"
        );
    }

    #[test]
    fn tooltip_offline_fault_and_limit() {
        assert_eq!(tooltip("P", &Status::offline("timeout"), NONE, now()), "P: offline");
        assert_eq!(tooltip("P", &Status::fault("MCU"), NONE, now()), "P: Klipper error");
        let long = Status { filename: "x".repeat(300), ..printing() };
        assert!(tooltip(&"N".repeat(100), &long, NONE, now()).chars().count() <= 127);
    }

    #[test]
    fn menu_while_printing() {
        let [head, file, time, extra] = menu_lines("Ender", &printing(), NONE, now());
        assert_eq!(head, "Ender — printing 12.3%");
        assert_eq!(file, "File: DD_Radiator_Fixture_PETG_4h46m");
        assert_eq!(time, "Elapsed 30m · 4h 09m left · done at 21:23");
        assert_eq!(extra, "Layer 33/270 · Filament 1.23/10.98 m");
    }

    #[test]
    fn menu_paused_on_runout() {
        let st = Status { sensors: runout(), ..with_state(State::Paused) };
        let w = Watch { attention: Some((AttentionKind::Paused, 125.0)), pause_left: Some(300.0) };
        let [head, _, time, extra] = menu_lines("Ender", &st, w, now());
        assert_eq!(head, "Ender — paused 12.3% · paused 2m");
        assert_eq!(time, "Elapsed 30m · heaters off in 5m (idle timeout)");
        assert_eq!(extra, "Filament runout (runout) · Layer 33/270 · Filament 1.23/10.98 m");
    }

    #[test]
    fn menu_when_idle_offline_fault() {
        let idle = Status { state: State::Standby, ..Default::default() };
        assert_eq!(menu_lines("E", &idle, NONE, now()), ["E — idle", "File: —", "Time: —", "—"].map(String::from));
        assert_eq!(menu_lines("E", &Status::offline("connection refused"), NONE, now())[0], "E — offline (connection refused)");
        let w = Watch { attention: Some((AttentionKind::Fault, 30.0)), pause_left: None };
        assert_eq!(
            menu_lines("E", &Status::fault("Lost communication with MCU 'mcu'"), w, now())[0],
            "E — Klipper error (Lost communication with MCU 'mcu') · Klipper error 30s"
        );
        let done = Status { remaining: None, layer: None, ..with_state(State::Complete) };
        let lines = menu_lines("E", &done, NONE, now());
        assert_eq!(lines[2], "Print time: 30m");
        assert_eq!(lines[3], "270 layers · Filament 1.23/10.98 m");
    }

    #[test]
    fn progress_notification_content() {
        let v = progress_view(&printing(), NONE, now());
        assert_eq!(v.title, "Layer 33/270");
        assert_eq!(v.value_text, "12%");
        assert_eq!(v.status, "Printing · 4h 09m left · done at 21:23");
        let paused = Status { remaining: None, layer: None, ..with_state(State::Paused) };
        let v = progress_view(&paused, NONE, now());
        assert_eq!((v.title.as_str(), v.status.as_str()), ("", "Paused"));
        let paused = Status { sensors: runout(), ..paused };
        let w = Watch { attention: None, pause_left: Some(3600.0 * 12.0) };
        assert_eq!(progress_view(&paused, w, now()).status, "Paused: Filament runout (runout) · heaters off in 12h 00m (idle timeout)");
    }

    #[test]
    fn progress_notification_lifecycle() {
        use ProgressToast::*;
        assert_eq!(progress_toast(false, true, false), Show);
        assert_eq!(progress_toast(true, true, true), Update);
        assert_eq!(progress_toast(true, true, false), Keep);
        assert_eq!(progress_toast(true, false, true), Remove);
        assert_eq!(progress_toast(true, false, false), Remove);
        assert_eq!(progress_toast(false, false, false), Keep);
    }

    #[test]
    fn discovery_question() {
        let one = found_printers_question(&[("mainsail".into(), "http://192.168.1.156".into())]);
        assert_eq!(one, "Found a printer on the network:\n\n•  mainsail — http://192.168.1.156\n\nAdd to Moonraker Progress?");
        let two = found_printers_question(&[("a".into(), "http://a".into()), ("b".into(), "http://b:7125".into())]);
        assert!(two.starts_with("Found 2 printers") && two.contains("•  b — http://b:7125"));
    }

    #[test]
    fn event_texts() {
        let p = printing();
        let t = |ev: Event| event_text(&ev, &p, true);
        let file = "\nDD_Radiator_Fixture_PETG_4h46m";
        assert_eq!(t(Event::Started), None);
        assert_eq!(event_text(&Event::Started, &p, false).unwrap(), format!("Print started{file}"));
        assert_eq!(t(Event::Resumed), None);
        assert_eq!(t(Event::Finished).unwrap(), format!("Print complete in 30m — parts are ready{file}"));
        assert_eq!(t(Event::Failed { reason: Some("Heater extruder not heating at expected rate".into()) }).unwrap(),
            format!("Print failed: Heater extruder not heating at expected rate{file}"));
        assert_eq!(t(Event::Failed { reason: None }).unwrap(), format!("Print failed{file}"));
        assert_eq!(t(Event::Paused { reason: Some("Filament runout (runout)".into()) }).unwrap(),
            format!("Paused at 12%: Filament runout (runout){file}"));
        assert_eq!(t(Event::Fault { message: "Lost communication with MCU 'mcu'".into() }).unwrap(),
            "Klipper error: Lost communication with MCU 'mcu'");
        assert_eq!(t(Event::ConnectionLost).unwrap(), "Printer is not responding");
        assert_eq!(t(Event::Reminder { kind: AttentionKind::Finished, waiting: 2820.0 }).unwrap(),
            format!("Finished 47m ago — parts are waiting on the bed{file}"));
        assert_eq!(t(Event::Reminder { kind: AttentionKind::Cancelled, waiting: 900.0 }).unwrap(),
            format!("Cancelled 15m ago — the bed needs clearing{file}"));
        let runout = Status { sensors: runout(), ..with_state(State::Paused) };
        assert_eq!(event_text(&Event::Reminder { kind: AttentionKind::Paused, waiting: 960.0 }, &runout, true).unwrap(),
            format!("Still paused after 16m: Filament runout (runout){file}"));
        let failed = Status { message: "Move out of range".into(), ..with_state(State::Error) };
        assert_eq!(event_text(&Event::Reminder { kind: AttentionKind::Failed, waiting: 900.0 }, &failed, true).unwrap(),
            format!("Failed 15m ago — the bed needs clearing: Move out of range{file}"));
        assert!(t(Event::PauseTimeoutSoon { left: 240.0 }).unwrap().starts_with("Paused print: Klipper turns heaters and motors off in 4m."));
        assert!(t(Event::PauseTimedOut).unwrap().contains("may not be resumable"));
        assert_eq!(t(Event::Stalled { secs: 600.0 }).unwrap(), format!("No progress for 10m — the print may be stuck{file}"));
        assert_eq!(
            t(Event::HeatersLeftOn { heaters: vec![("heater_bed".into(), 80.0), ("extruder".into(), 240.0)], secs: 600.0 }).unwrap(),
            "Heaters still on 10m after the print: bed 80°C, nozzle 240°C"
        );
        let _ = Heater::default();
    }
}

//! Pure presentation logic: everything the user reads (tooltip, menu lines, notifications),
//! built from a `Status`. No Windows APIs here, so it is fully unit-tested.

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

/// Tray tooltip. Windows cuts tooltips at 127 characters.
pub fn tooltip(name: &str, st: &Status, now: NaiveDateTime) -> String {
    let mut tip = if st.state.is_active() {
        format!("{name}: {}% · {}", percent(st), st.state.label())
    } else {
        format!("{name}: {}", st.state.label())
    };
    let file = file_title(&st.filename);
    if !file.is_empty() && st.state != State::Offline {
        tip.push('\n');
        tip.push_str(&short(file, 48));
    }
    if let Some(rem) = st.remaining {
        tip.push('\n');
        tip.push_str(&left(rem, now));
    }
    short(&tip, 127)
}

/// The four read-only lines at the top of the tray menu.
pub fn menu_lines(name: &str, st: &Status, now: NaiveDateTime) -> [String; 4] {
    let head = match st.state {
        s if s.is_active() => format!("{name} — {} {:.1}%", s.label(), st.progress * 100.0),
        State::Offline => format!("{name} — offline ({})", short(&st.message, 40)),
        s => format!("{name} — {}", s.label()),
    };
    let file = file_title(&st.filename);
    let file = if file.is_empty() { "File: —".to_string() } else { format!("File: {}", short(file, 60)) };
    let time = match st.remaining {
        Some(rem) => format!("Elapsed {} · {}", duration(st.elapsed), left(rem, now)),
        None if st.elapsed > 0.0 => format!("Print time: {}", duration(st.elapsed)),
        None => "Time: —".to_string(),
    };
    let mut extra = Vec::new();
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
    if !st.message.is_empty() && st.state != State::Offline {
        extra.push(short(&st.message, 50));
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

pub fn progress_view(st: &Status, now: NaiveDateTime) -> ProgressView {
    let mut status = if st.state == State::Paused { "Paused" } else { "Printing" }.to_string();
    if let Some(rem) = st.remaining {
        status.push_str(" · ");
        status.push_str(&left(rem, now));
    }
    ProgressView {
        title: layer(st).unwrap_or_default(),
        value: st.progress,
        value_text: format!("{}%", percent(st)),
        status,
    }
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

/// Text of a one-off notification for a state change, if it deserves one.
/// `prev` is `None` on the first poll after start: no notification then.
pub fn event_message(prev: Option<&Status>, st: &Status, progress_toast_enabled: bool) -> Option<String> {
    let prev = prev?;
    if prev.state == st.state {
        return None;
    }
    let msg = match (prev.state, st.state) {
        // resumed or reconnected: the progress notification covers it
        (State::Offline | State::Paused, State::Printing) => return None,
        (_, State::Printing) if progress_toast_enabled => return None,
        (_, State::Printing) => "Print started".to_string(),
        (_, State::Paused) => format!("Paused at {}%", percent(st)),
        (_, State::Complete) => format!("Print complete in {}", duration(st.elapsed)),
        (_, State::Error) if st.message.is_empty() => "Print failed".to_string(),
        (_, State::Error) => format!("Print failed: {}", st.message),
        (_, State::Cancelled) => "Print cancelled".to_string(),
        (p, State::Offline) if p.is_active() => "Printer is not responding".to_string(),
        _ => return None,
    };
    let file = file_title(&st.filename);
    Some(if file.is_empty() || st.state == State::Offline { msg } else { format!("{msg}\n{file}") })
}

#[cfg(test)]
mod tests {
    use super::*;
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
            model: None,
            message: String::new(),
        }
    }

    fn with_state(state: State) -> Status {
        Status { state, ..printing() }
    }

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
            tooltip("Ender-3 V2", &printing(), now()),
            "Ender-3 V2: 12% · printing\nDD_Radiator_Fixture_PETG_4h46m\n4h 09m left · done at 21:23"
        );
    }

    #[test]
    fn tooltip_offline_and_limit() {
        assert_eq!(tooltip("P", &Status::offline("timeout"), now()), "P: offline");
        let long = Status { filename: "x".repeat(300), ..printing() };
        assert!(tooltip(&"N".repeat(100), &long, now()).chars().count() <= 127);
    }

    #[test]
    fn menu_while_printing() {
        let [head, file, time, extra] = menu_lines("Ender", &printing(), now());
        assert_eq!(head, "Ender — printing 12.3%");
        assert_eq!(file, "File: DD_Radiator_Fixture_PETG_4h46m");
        assert_eq!(time, "Elapsed 30m · 4h 09m left · done at 21:23");
        assert_eq!(extra, "Layer 33/270 · Filament 1.23/10.98 m");
    }

    #[test]
    fn menu_when_idle_or_offline() {
        let idle = Status { filename: String::new(), elapsed: 0.0, remaining: None, ..Status::offline("") };
        let idle = Status { state: State::Standby, ..idle };
        assert_eq!(menu_lines("E", &idle, now()), ["E — idle", "File: —", "Time: —", "—"].map(String::from));
        let off = Status::offline("connection refused");
        assert_eq!(menu_lines("E", &off, now())[0], "E — offline (connection refused)");
        let done = Status { remaining: None, layer: None, ..with_state(State::Complete) };
        let lines = menu_lines("E", &done, now());
        assert_eq!(lines[2], "Print time: 30m");
        assert_eq!(lines[3], "270 layers · Filament 1.23/10.98 m");
    }

    #[test]
    fn progress_notification_content() {
        let v = progress_view(&printing(), now());
        assert_eq!(v.title, "Layer 33/270");
        assert_eq!(v.value_text, "12%");
        assert_eq!(v.status, "Printing · 4h 09m left · done at 21:23");
        let paused = progress_view(&Status { remaining: None, layer: None, ..with_state(State::Paused) }, now());
        assert_eq!((paused.title.as_str(), paused.status.as_str()), ("", "Paused"));
    }

    #[test]
    fn progress_notification_lifecycle() {
        use ProgressToast::*;
        assert_eq!(progress_toast(false, true, false), Show); // print started / app started mid-print
        assert_eq!(progress_toast(true, true, true), Update);
        assert_eq!(progress_toast(true, true, false), Keep); // dismissed by the user
        assert_eq!(progress_toast(true, false, true), Remove);
        assert_eq!(progress_toast(true, false, false), Remove);
        assert_eq!(progress_toast(false, false, false), Keep);
    }

    #[test]
    fn event_messages() {
        let p = printing();
        let ev = |prev: State, now: Status, toast: bool| event_message(Some(&with_state(prev)), &now, toast);

        assert_eq!(event_message(None, &p, true), None, "nothing on the first poll");
        assert_eq!(ev(State::Printing, p.clone(), true), None, "no change");
        assert_eq!(ev(State::Standby, p.clone(), true), None, "progress toast covers the start");
        assert_eq!(ev(State::Standby, p.clone(), false).unwrap(), "Print started\nDD_Radiator_Fixture_PETG_4h46m");
        assert_eq!(ev(State::Paused, p.clone(), false), None, "resume");
        assert_eq!(ev(State::Offline, p.clone(), false), None, "reconnect");
        assert_eq!(ev(State::Printing, with_state(State::Paused), true).unwrap(), "Paused at 12%\nDD_Radiator_Fixture_PETG_4h46m");
        assert_eq!(ev(State::Printing, with_state(State::Complete), true).unwrap(), "Print complete in 30m\nDD_Radiator_Fixture_PETG_4h46m");
        let err = Status { message: "Heater extruder not heating".into(), ..with_state(State::Error) };
        assert!(ev(State::Printing, err, true).unwrap().starts_with("Print failed: Heater extruder not heating"));
        assert!(ev(State::Paused, with_state(State::Cancelled), true).unwrap().starts_with("Print cancelled"));
        assert_eq!(ev(State::Printing, Status::offline("timeout"), true).unwrap(), "Printer is not responding");
        assert_eq!(ev(State::Standby, Status::offline("timeout"), true), None, "idle printer switched off");
        assert_eq!(ev(State::Complete, with_state(State::Standby), true), None);
    }
}

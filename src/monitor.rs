//! Per-printer state machine: turns a stream of `Status` snapshots into events
//! (finished, paused, fault, stalled, …) and tracks whether the printer needs an operator.
//!
//! Pure: time is passed in as seconds, so every rule is unit-tested with a fake clock.
//! See `docs/design-attention-alerts-discovery.md` for the rules table.

use crate::moonraker::{State, Status};

/// Consecutive failed polls before a printer counts as offline (debounces short drops).
pub const OFFLINE_POLLS: u32 = 3;

/// Alert thresholds in seconds; `0` disables a rule.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thresholds {
    pub reminder: f64,
    pub pause_warning: f64,
    pub stall: f64,
    pub heater: f64,
}

impl Default for Thresholds {
    fn default() -> Self {
        Thresholds { reminder: 15.0 * 60.0, pause_warning: 5.0 * 60.0, stall: 10.0 * 60.0, heater: 10.0 * 60.0 }
    }
}

/// Why the printer needs an operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttentionKind {
    Finished,
    Failed,
    Cancelled,
    Paused,
    Fault,
    ConnectionLost,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Attention {
    pub kind: AttentionKind,
    /// When it started (clock seconds).
    pub since: f64,
    pub acknowledged: bool,
    last_reminder: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Started,
    Resumed,
    Finished,
    Failed { reason: Option<String> },
    Cancelled,
    Paused { reason: Option<String> },
    Fault { message: String },
    Recovered,
    ConnectionLost,
    Reconnected,
    /// Still needs attention after `waiting` seconds.
    Reminder { kind: AttentionKind, waiting: f64 },
    /// Klipper's idle timeout will turn heaters and motors off in `left` seconds.
    PauseTimeoutSoon { left: f64 },
    /// The idle timeout fired while paused: heaters and motors are off.
    PauseTimedOut,
    /// Printing, but the file position has not moved for `secs`.
    Stalled { secs: f64 },
    /// Heaters still on `secs` after the print ended: `(name, target)`.
    HeatersLeftOn { heaters: Vec<(String, f64)>, secs: f64 },
}

impl Event {
    /// Needs the operator now: the notification stays on screen until dismissed.
    pub fn is_urgent(&self) -> bool {
        matches!(
            self,
            Event::Failed { .. }
                | Event::Paused { .. }
                | Event::Fault { .. }
                | Event::ConnectionLost
                | Event::PauseTimeoutSoon { .. }
                | Event::PauseTimedOut
                | Event::Stalled { .. }
        )
    }

    /// Worth attaching a webcam snapshot.
    pub fn wants_snapshot(&self) -> bool {
        matches!(
            self,
            Event::Finished
                | Event::Failed { .. }
                | Event::Paused { .. }
                | Event::Fault { .. }
                | Event::PauseTimeoutSoon { .. }
                | Event::PauseTimedOut
                | Event::Stalled { .. }
        )
    }
}

#[derive(Debug, Default)]
pub struct Monitor {
    t: Thresholds,
    /// Last confirmed state (`Offline` only after `OFFLINE_POLLS`).
    last: Option<State>,
    before_offline: Option<State>,
    offline_polls: u32,
    attention: Option<Attention>,
    // pause watchdog
    ready_since: Option<f64>,
    pause_warned: bool,
    pause_timed_out: bool,
    // stall
    last_pos: f64,
    pos_since: f64,
    stall_warned: bool,
    // heaters left on
    heaters_on_since: Option<f64>,
    heaters_warned: bool,
}

impl Monitor {
    pub fn new(t: Thresholds) -> Self {
        Monitor { t, ..Default::default() }
    }

    /// The current attention, if the operator has not acknowledged it.
    pub fn attention(&self) -> Option<&Attention> {
        self.attention.as_ref().filter(|a| !a.acknowledged)
    }

    /// Operator confirmed (e.g. bed cleared): stop reminders until the next event.
    pub fn acknowledge(&mut self) {
        if let Some(a) = &mut self.attention {
            a.acknowledged = true;
        }
    }

    /// `true` once the printer has failed `OFFLINE_POLLS` polls in a row.
    pub fn offline_confirmed(&self) -> bool {
        self.offline_polls >= OFFLINE_POLLS
    }

    /// Seconds until Klipper's idle timeout fires during a pause, if counting.
    pub fn pause_time_left(&self, st: &Status, now: f64) -> Option<f64> {
        let it = st.idle_timeout.as_ref()?;
        let since = self.ready_since?;
        (st.state == State::Paused && it.state == "Ready" && !self.pause_timed_out)
            .then(|| (it.timeout - (now - since)).max(0.0))
    }

    fn set_attention(&mut self, kind: AttentionKind, now: f64) {
        self.attention = Some(Attention { kind, since: now, acknowledged: false, last_reminder: now });
    }

    fn clear_attention(&mut self, kind: Option<AttentionKind>) {
        if kind.is_none() || self.attention.map(|a| a.kind) == kind {
            self.attention = None;
        }
    }

    pub fn observe(&mut self, st: &Status, now: f64) -> Vec<Event> {
        let mut ev = Vec::new();

        if st.state == State::Offline {
            self.offline_polls += 1;
            if self.offline_polls == OFFLINE_POLLS && self.last != Some(State::Offline) {
                if self.last.is_some_and(|s| s.is_active()) {
                    ev.push(Event::ConnectionLost);
                    self.set_attention(AttentionKind::ConnectionLost, now);
                }
                self.before_offline = self.last;
                self.last = Some(State::Offline);
            }
            self.tick_reminder(now, &mut ev);
            return ev;
        }
        self.offline_polls = 0;

        let mut prev = self.last.replace(st.state);
        if prev == Some(State::Offline) {
            if self.attention.map(|a| a.kind) == Some(AttentionKind::ConnectionLost) {
                ev.push(Event::Reconnected);
                self.clear_attention(Some(AttentionKind::ConnectionLost));
            }
            prev = self.before_offline.take();
        }

        match prev {
            // First status after start: only conditions that are current (a pause or a fault)
            // are reported; an old `complete`/`error` may have been dealt with long ago.
            None => {
                if matches!(st.state, State::Paused | State::Fault) {
                    self.enter(st, now, &mut ev);
                }
            }
            Some(p) if p != st.state => {
                if p == State::Fault {
                    ev.push(Event::Recovered);
                    self.clear_attention(Some(AttentionKind::Fault));
                    if st.state.is_ended() {
                        // the print died with the fault; already reported
                        self.after_transition(st, now);
                        return self.finish(st, now, ev);
                    }
                }
                match (p, st.state) {
                    (State::Paused, State::Printing) => {
                        ev.push(Event::Resumed);
                        self.clear_attention(None);
                        self.reset_stall(st, now);
                    }
                    _ => self.enter(st, now, &mut ev),
                }
            }
            _ => {}
        }
        self.after_transition(st, now);
        self.finish(st, now, ev)
    }

    /// Events and attention for entering `st.state`.
    fn enter(&mut self, st: &Status, now: f64, ev: &mut Vec<Event>) {
        match st.state {
            State::Printing => {
                ev.push(Event::Started);
                self.clear_attention(None);
                self.reset_stall(st, now);
            }
            State::Paused => {
                ev.push(Event::Paused { reason: st.reason() });
                self.set_attention(AttentionKind::Paused, now);
                self.ready_since = None;
                self.pause_warned = false;
                self.pause_timed_out = false;
            }
            State::Complete => {
                ev.push(Event::Finished);
                self.set_attention(AttentionKind::Finished, now);
            }
            State::Error => {
                ev.push(Event::Failed { reason: st.reason() });
                self.set_attention(AttentionKind::Failed, now);
            }
            State::Cancelled => {
                ev.push(Event::Cancelled);
                self.set_attention(AttentionKind::Cancelled, now);
            }
            State::Fault => {
                ev.push(Event::Fault { message: st.reason().unwrap_or_else(|| st.message.clone()) });
                self.set_attention(AttentionKind::Fault, now);
            }
            // operator reset the job in Mainsail/Fluidd: they are at the printer
            State::Standby => self.clear_attention(None),
            State::Offline => {}
        }
    }

    fn after_transition(&mut self, st: &Status, now: f64) {
        if st.state != State::Paused {
            self.ready_since = None;
        }
        if !st.state.is_ended() {
            self.heaters_on_since = None;
            self.heaters_warned = false;
        }
        let _ = now;
    }

    fn finish(&mut self, st: &Status, now: f64, mut ev: Vec<Event>) -> Vec<Event> {
        match st.state {
            State::Paused => self.watch_pause(st, now, &mut ev),
            State::Printing => self.watch_stall(st, now, &mut ev),
            s if s.is_ended() => self.watch_heaters(st, now, &mut ev),
            _ => {}
        }
        self.tick_reminder(now, &mut ev);
        ev
    }

    fn tick_reminder(&mut self, now: f64, ev: &mut Vec<Event>) {
        let interval = self.t.reminder;
        if let Some(a) = &mut self.attention {
            if !a.acknowledged && interval > 0.0 && now - a.last_reminder >= interval {
                a.last_reminder = now;
                ev.push(Event::Reminder { kind: a.kind, waiting: now - a.since });
            }
        }
    }

    fn watch_pause(&mut self, st: &Status, now: f64, ev: &mut Vec<Event>) {
        let Some(it) = &st.idle_timeout else { return };
        match it.state.as_str() {
            "Ready" => {
                let since = *self.ready_since.get_or_insert(now);
                let left = it.timeout - (now - since);
                if self.t.pause_warning > 0.0 && left <= self.t.pause_warning && !self.pause_warned && !self.pause_timed_out {
                    self.pause_warned = true;
                    ev.push(Event::PauseTimeoutSoon { left: left.max(0.0) });
                }
            }
            // G-code is running (e.g. the operator jogs or heats): Klipper restarts its timer.
            "Printing" => {
                self.ready_since = None;
                self.pause_warned = false;
            }
            "Idle" if !self.pause_timed_out => {
                self.pause_timed_out = true;
                ev.push(Event::PauseTimedOut);
            }
            _ => {}
        }
    }

    fn reset_stall(&mut self, st: &Status, now: f64) {
        self.last_pos = st.file_position;
        self.pos_since = now;
        self.stall_warned = false;
    }

    fn watch_stall(&mut self, st: &Status, now: f64, ev: &mut Vec<Event>) {
        if st.file_position != self.last_pos || st.heaters.iter().any(|h| h.is_heating()) {
            self.reset_stall(st, now);
            return;
        }
        let secs = now - self.pos_since;
        if self.t.stall > 0.0 && !self.stall_warned && secs >= self.t.stall {
            self.stall_warned = true;
            ev.push(Event::Stalled { secs });
        }
    }

    fn watch_heaters(&mut self, st: &Status, now: f64, ev: &mut Vec<Event>) {
        let on: Vec<(String, f64)> = st.heaters.iter().filter(|h| h.is_on()).map(|h| (h.name.clone(), h.target)).collect();
        if on.is_empty() {
            self.heaters_on_since = None;
            self.heaters_warned = false;
            return;
        }
        let since = *self.heaters_on_since.get_or_insert(now);
        let secs = now - since;
        if self.t.heater > 0.0 && !self.heaters_warned && secs >= self.t.heater {
            self.heaters_warned = true;
            ev.push(Event::HeatersLeftOn { heaters: on, secs });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::moonraker::{FilamentSensor, Heater, IdleTimeout};

    const MIN: f64 = 60.0;

    fn st(state: State) -> Status {
        Status { state, ..Default::default() }
    }

    fn printing(pos: f64) -> Status {
        Status { state: State::Printing, file_position: pos, ..Default::default() }
    }

    fn paused(idle_state: &str, timeout: f64) -> Status {
        Status {
            state: State::Paused,
            idle_timeout: Some(IdleTimeout { state: idle_state.into(), timeout }),
            ..Default::default()
        }
    }

    fn heater(name: &str, temperature: f64, target: f64) -> Heater {
        Heater { name: name.into(), temperature, target }
    }

    fn mon() -> Monitor {
        Monitor::new(Thresholds::default())
    }

    /// A monitor that has seen a running print at t=0.
    fn running() -> Monitor {
        running_with(Thresholds::default())
    }

    /// Same, with periodic reminders off (for long timelines that test other rules).
    fn running_quiet() -> Monitor {
        running_with(Thresholds { reminder: 0.0, ..Default::default() })
    }

    fn running_with(t: Thresholds) -> Monitor {
        let mut m = Monitor::new(t);
        m.observe(&st(State::Standby), 0.0);
        assert_eq!(m.observe(&printing(100.0), 0.0), vec![Event::Started]);
        m
    }

    #[test]
    fn startup_reports_only_current_conditions() {
        for s in [State::Complete, State::Error, State::Cancelled, State::Standby, State::Printing] {
            let mut m = mon();
            assert_eq!(m.observe(&st(s), 0.0), vec![], "{s:?}");
            assert!(m.attention().is_none());
        }
        let mut m = mon();
        assert_eq!(m.observe(&paused("Ready", 600.0), 0.0), vec![Event::Paused { reason: None }]);
        assert_eq!(m.attention().unwrap().kind, AttentionKind::Paused);

        let mut m = mon();
        assert_eq!(m.observe(&Status::fault("Lost communication with MCU 'mcu'"), 0.0), vec![Event::Fault {
            message: "Lost communication with MCU 'mcu'".into()
        }]);
        assert_eq!(m.attention().unwrap().kind, AttentionKind::Fault);
    }

    #[test]
    fn job_end_events_and_attention() {
        let cases = [
            (State::Complete, Event::Finished, AttentionKind::Finished),
            (State::Error, Event::Failed { reason: None }, AttentionKind::Failed),
            (State::Cancelled, Event::Cancelled, AttentionKind::Cancelled),
        ];
        for (state, event, kind) in cases {
            let mut m = running();
            assert_eq!(m.observe(&st(state), 10.0), vec![event]);
            let a = m.attention().unwrap();
            assert_eq!((a.kind, a.since), (kind, 10.0));
        }
    }

    #[test]
    fn failure_reason_is_carried() {
        let mut m = running();
        let err = Status { state: State::Error, message: "Heater extruder not heating at expected rate".into(), ..Default::default() };
        assert_eq!(m.observe(&err, 5.0), vec![Event::Failed {
            reason: Some("Heater extruder not heating at expected rate".into())
        }]);
        let mut m = running();
        let runout = Status {
            sensors: vec![FilamentSensor { name: "runout".into(), enabled: true, detected: false }],
            ..paused("Ready", 600.0)
        };
        assert_eq!(m.observe(&runout, 5.0)[0], Event::Paused { reason: Some("Filament runout (runout)".into()) });
    }

    #[test]
    fn reminders_repeat_until_acknowledged() {
        let mut m = running();
        m.observe(&st(State::Complete), 0.0);
        assert_eq!(m.observe(&st(State::Complete), 14.0 * MIN), vec![]);
        assert_eq!(m.observe(&st(State::Complete), 15.0 * MIN), vec![Event::Reminder {
            kind: AttentionKind::Finished,
            waiting: 15.0 * MIN
        }]);
        assert_eq!(m.observe(&st(State::Complete), 20.0 * MIN), vec![]);
        assert_eq!(m.observe(&st(State::Complete), 30.0 * MIN).len(), 1);
        m.acknowledge();
        assert!(m.attention().is_none());
        assert_eq!(m.observe(&st(State::Complete), 60.0 * MIN), vec![]);
    }

    #[test]
    fn reminders_can_be_disabled() {
        let mut m = Monitor::new(Thresholds { reminder: 0.0, ..Default::default() });
        m.observe(&st(State::Standby), 0.0);
        m.observe(&printing(1.0), 0.0);
        m.observe(&st(State::Complete), 0.0);
        assert_eq!(m.observe(&st(State::Complete), 600.0 * MIN), vec![]);
        assert!(m.attention().is_some(), "attention stays, only reminders are off");
    }

    #[test]
    fn attention_clears_on_new_print_or_reset() {
        let mut m = running();
        m.observe(&st(State::Complete), 0.0);
        m.observe(&printing(5.0), 60.0);
        assert!(m.attention().is_none(), "new print started");

        let mut m = running();
        m.observe(&st(State::Complete), 0.0);
        assert_eq!(m.observe(&st(State::Standby), 60.0), vec![]);
        assert!(m.attention().is_none(), "job reset in Mainsail");
    }

    #[test]
    fn new_event_replaces_acknowledged_attention() {
        let mut m = running();
        m.observe(&paused("Ready", 600.0), 0.0);
        m.acknowledge();
        m.observe(&printing(100.0), 10.0);
        m.observe(&st(State::Complete), 20.0);
        assert_eq!(m.attention().unwrap().kind, AttentionKind::Finished);
    }

    #[test]
    fn resume_clears_pause() {
        let mut m = running();
        m.observe(&paused("Ready", 600.0), 0.0);
        assert_eq!(m.observe(&printing(100.0), 30.0), vec![Event::Resumed]);
        assert!(m.attention().is_none());
    }

    #[test]
    fn pause_timeout_warning_then_fired() {
        let mut m = running();
        m.observe(&paused("Ready", 600.0), 0.0);
        assert_eq!(m.pause_time_left(&paused("Ready", 600.0), 60.0), Some(540.0));
        assert_eq!(m.observe(&paused("Ready", 600.0), 4.0 * MIN), vec![]);
        assert_eq!(m.observe(&paused("Ready", 600.0), 5.0 * MIN), vec![Event::PauseTimeoutSoon { left: 300.0 }]);
        assert_eq!(m.observe(&paused("Ready", 600.0), 6.0 * MIN), vec![], "warned once");
        assert_eq!(m.observe(&paused("Idle", 600.0), 10.0 * MIN), vec![Event::PauseTimedOut]);
        assert_eq!(m.observe(&paused("Idle", 600.0), 11.0 * MIN), vec![]);
        assert_eq!(m.pause_time_left(&paused("Idle", 600.0), 11.0 * MIN), None);
    }

    #[test]
    fn pause_timeout_uses_runtime_value() {
        // Mainsail's PAUSE macro raises the timeout with SET_IDLE_TIMEOUT: no early warning.
        let mut m = running_quiet();
        m.observe(&paused("Ready", 43200.0), 0.0);
        assert_eq!(m.observe(&paused("Ready", 43200.0), 60.0 * MIN), vec![]);
        assert_eq!(m.observe(&paused("Ready", 43200.0), 715.0 * MIN), vec![Event::PauseTimeoutSoon { left: 300.0 }]);
    }

    #[test]
    fn activity_during_pause_restarts_the_countdown() {
        let mut m = running();
        m.observe(&paused("Ready", 600.0), 0.0);
        m.observe(&paused("Ready", 600.0), 5.0 * MIN); // warned
        m.observe(&paused("Printing", 600.0), 6.0 * MIN); // operator jogs the head
        m.observe(&paused("Ready", 600.0), 7.0 * MIN);
        assert_eq!(m.observe(&paused("Ready", 600.0), 11.0 * MIN), vec![]);
        assert_eq!(m.observe(&paused("Ready", 600.0), 12.0 * MIN), vec![Event::PauseTimeoutSoon { left: 300.0 }]);
    }

    #[test]
    fn short_timeout_warns_right_away() {
        let mut m = running();
        assert_eq!(m.observe(&paused("Ready", 120.0), 0.0), vec![
            Event::Paused { reason: None },
            Event::PauseTimeoutSoon { left: 120.0 }
        ]);
    }

    #[test]
    fn paused_and_timed_out_at_startup() {
        let mut m = mon();
        assert_eq!(m.observe(&paused("Idle", 600.0), 0.0), vec![Event::Paused { reason: None }, Event::PauseTimedOut]);
    }

    #[test]
    fn stall_detection() {
        let mut m = running();
        assert_eq!(m.observe(&printing(100.0), 9.0 * MIN), vec![]);
        assert_eq!(m.observe(&printing(100.0), 10.0 * MIN), vec![Event::Stalled { secs: 600.0 }]);
        assert_eq!(m.observe(&printing(100.0), 30.0 * MIN), vec![], "once per stall");
        m.observe(&printing(200.0), 31.0 * MIN); // moving again: re-armed
        assert_eq!(m.observe(&printing(200.0), 41.0 * MIN), vec![Event::Stalled { secs: 600.0 }]);
    }

    #[test]
    fn heating_is_not_a_stall() {
        let mut m = running();
        let heating = |t| Status { heaters: vec![heater("heater_bed", t, 100.0)], ..printing(100.0) };
        assert_eq!(m.observe(&heating(40.0), 10.0 * MIN), vec![]);
        assert_eq!(m.observe(&heating(80.0), 20.0 * MIN), vec![]);
        // reached the target: the stall timer runs from the last poll that was still heating (20 min)
        assert_eq!(m.observe(&heating(99.0), 25.0 * MIN), vec![]);
        assert_eq!(m.observe(&heating(99.0), 30.0 * MIN), vec![Event::Stalled { secs: 600.0 }]);
    }

    #[test]
    fn heaters_left_on_after_print() {
        let mut m = running_quiet();
        let done = |bed: f64, nozzle: f64| Status {
            heaters: vec![heater("extruder", nozzle, nozzle), heater("heater_bed", bed, bed)],
            ..st(State::Error)
        };
        m.observe(&done(80.0, 0.0), 0.0);
        assert_eq!(m.observe(&done(80.0, 0.0), 9.0 * MIN), vec![]);
        assert_eq!(m.observe(&done(80.0, 0.0), 10.0 * MIN), vec![Event::HeatersLeftOn {
            heaters: vec![("heater_bed".into(), 80.0)],
            secs: 600.0
        }]);
        assert_eq!(m.observe(&done(80.0, 0.0), 11.0 * MIN), vec![]);
        m.observe(&done(0.0, 0.0), 12.0 * MIN); // turned off: re-armed
        m.observe(&done(60.0, 0.0), 13.0 * MIN);
        assert_eq!(m.observe(&done(60.0, 0.0), 23.0 * MIN).len(), 1);
    }

    #[test]
    fn preheating_in_standby_is_fine() {
        let mut m = mon();
        let preheat = Status { heaters: vec![heater("heater_bed", 60.0, 60.0)], ..st(State::Standby) };
        m.observe(&preheat, 0.0);
        assert_eq!(m.observe(&preheat, 120.0 * MIN), vec![]);
    }

    #[test]
    fn connection_loss_is_debounced() {
        let mut m = running();
        assert_eq!(m.observe(&Status::offline("timeout"), 2.0), vec![]);
        assert_eq!(m.observe(&printing(150.0), 4.0), vec![], "one dropped poll is ignored");
        for t in [6.0, 8.0] {
            assert_eq!(m.observe(&Status::offline("timeout"), t), vec![]);
            assert!(!m.offline_confirmed());
        }
        assert_eq!(m.observe(&Status::offline("timeout"), 10.0), vec![Event::ConnectionLost]);
        assert!(m.offline_confirmed());
        assert_eq!(m.attention().unwrap().kind, AttentionKind::ConnectionLost);
        assert_eq!(m.observe(&Status::offline("timeout"), 12.0), vec![]);
        assert_eq!(m.observe(&printing(300.0), 20.0), vec![Event::Reconnected], "still the same print");
        assert!(m.attention().is_none());
    }

    #[test]
    fn job_ended_while_offline() {
        let mut m = running();
        for t in [2.0, 4.0, 6.0] {
            m.observe(&Status::offline("timeout"), t);
        }
        assert_eq!(m.observe(&st(State::Complete), 100.0), vec![Event::Reconnected, Event::Finished]);
        assert_eq!(m.attention().unwrap().kind, AttentionKind::Finished);
    }

    #[test]
    fn idle_printer_switched_off_is_not_an_alarm() {
        let mut m = mon();
        m.observe(&st(State::Standby), 0.0);
        for t in [2.0, 4.0, 6.0, 8.0] {
            assert_eq!(m.observe(&Status::offline("timeout"), t), vec![]);
        }
        assert!(m.attention().is_none());
        assert_eq!(m.observe(&st(State::Standby), 10.0), vec![]);
    }

    #[test]
    fn fault_and_recovery() {
        let mut m = running();
        assert_eq!(m.observe(&Status::fault("MCU 'mcu' shutdown: Timer too close"), 5.0), vec![Event::Fault {
            message: "MCU 'mcu' shutdown: Timer too close".into()
        }]);
        assert_eq!(m.observe(&Status::fault("MCU 'mcu' shutdown: Timer too close"), 7.0), vec![]);
        // FIRMWARE_RESTART: Klipper is back, the job reads as error → no second alarm
        assert_eq!(m.observe(&st(State::Error), 60.0), vec![Event::Recovered]);
        assert_eq!(m.observe(&st(State::Standby), 70.0), vec![]);
        assert!(m.attention().is_none());
    }

    #[test]
    fn snapshot_worthy_events() {
        assert!(Event::Failed { reason: None }.wants_snapshot());
        assert!(Event::Stalled { secs: 1.0 }.wants_snapshot());
        assert!(!Event::Reminder { kind: AttentionKind::Finished, waiting: 1.0 }.wants_snapshot());
        assert!(!Event::Started.wants_snapshot());
        assert!(!Event::ConnectionLost.wants_snapshot());
        assert!(Event::PauseTimeoutSoon { left: 1.0 }.is_urgent() && Event::ConnectionLost.is_urgent());
        assert!(!Event::Finished.is_urgent() && !Event::Reminder { kind: AttentionKind::Fault, waiting: 1.0 }.is_urgent());
    }
}

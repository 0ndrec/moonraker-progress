# Design: attention, alerts and printer discovery

Status: implemented on `feature/attention-alerts-discovery`.

## Why

Research on print-farm forums (Prusa, Bambu Lab, Klipper Discourse, 3dtoday) found these
recurring problems:

- **Idle beds:** a finished print sits unnoticed and the printer stays idle.
- **Ruined pauses:** a pause overnight lets Klipper's idle timeout turn off heaters and motors,
  and the print cannot be resumed.
- **Vague notifications:** messages like "requires attention" give no reason.
- **Silent faults:** Klipper shutdowns, lost MCUs, stalled prints and heaters left on are noticed
  hours later.
- **Setup friction:** you have to find each printer's address by hand.

This change covers points 1–4 of the P0 list and printer auto-discovery.

## Scope

| # | Feature | User-visible result |
|---|---|---|
| 1 | **Needs-attention state** | After a print completes, fails, is cancelled or pauses, or Klipper faults, the printer *needs attention*. The icon gets an amber badge, and the menu shows "waiting 47m". A reminder notification repeats every `reminder_minutes`. The state clears on **Acknowledge** in the menu, a new print, a resume, a reset in Mainsail (state → standby) or recovery. |
| 2 | **Pause watchdog** | While paused, the app counts down Klipper's *runtime* `idle_timeout.idle_timeout`. It warns `pause_warning_minutes` before the timeout. If the timeout fires anyway (`idle_timeout.state` → `Idle` while paused), an urgent notification says heaters and motors are off. |
| 3 | **Reasons + snapshot** | Pause, error and fault notifications name the cause: a filament sensor that triggered, `print_stats.message`, `webhooks.state_message` or the last `!!` line from the G-code console. If Moonraker has a webcam, its snapshot is attached as the notification image. |
| 4 | **Alarms** | <ul><li>Klipper shutdown or error, or Klippy disconnected, with its message.</li><li>Lost connection during a print: debounced over 3 failed polls, so one dropped poll doesn't trigger it.</li><li>Stalled print: no file progress for `stall_minutes` while not heating.</li><li>Heaters left on: target > 0 for `heater_minutes` after the print ended.</li></ul> |
| 5 | **Discovery** | **Find printers on network…** scans the local /24 for Moonraker on ports 80 and 7125 in the background. It then lists the new printers in a Yes/No dialog; *Yes* appends them to the config and adds their tray icons right away, with no restart. On first start without a config, the app scans and writes the printers it finds into the config. |

Out of scope:
- Notification buttons that act on the app or the printer, such as Acknowledge or Resume: they
  need COM activation or IPC to the running instance. Urgent alerts do get *Open web
  interface* (protocol activation) and *Dismiss* (system) buttons, which need neither.
- mDNS: Moonraker's `[zeroconf]` is off by default.
- Forwarding to Telegram/ntfy.

## Data sources (Moonraker / Klipper)

| Need | Source |
|---|---|
| Klipper state and message | `webhooks.state` (`ready`/`startup`/`shutdown`/`error`), `webhooks.state_message`. If the objects query fails with an HTTP error: `/server/info` → `klippy_state` (`disconnected` …) |
| Pause timeout | `idle_timeout.state` (`Idle`/`Printing`/`Ready`), `idle_timeout.idle_timeout`: the runtime value, including `SET_IDLE_TIMEOUT` from Mainsail's PAUSE macro |
| Heaters | `extruder=temperature,target`, `heater_bed=temperature,target` |
| Filament sensors | `/printer/objects/list` → `filament_switch_sensor <name>` / `filament_motion_sensor <name>` → `enabled`, `filament_detected` |
| Error reason | `print_stats.message`, `/server/gcode_store?count=30`: the last `response` starting with `!!`. Fetched only when the state changes to paused, error, cancelled or fault. |
| Snapshot | `/server/webcams/list` → first `enabled` webcam with a `snapshot_url`. The URL may be relative to the Moonraker host. |
| Discovery | `GET /server/info` must return `result.klippy_state`. Then `GET /printer/info` → `hostname`. |

## Architecture

```
poller thread (per printer)              UI thread (message loop)
┌───────────────────────────┐           ┌─────────────────────────────────────────┐
│ moonraker::Client::poll() │─ Status ─▶│ tray::PrinterTray::update               │
│  objects query            │           │   monitor::Monitor::observe(st, now)    │
│  + reason (gcode_store)   │           │      → Vec<Event>, attention            │
│  + webcam snapshot URL    │           │   view::*  → text (pure)                │
└───────────────────────────┘           │   icon::render(state, progress, badge)  │
                                        │   toast::*  (snapshot fetched on a      │
discovery thread (on demand)            │              short-lived thread)        │
┌───────────────────────────┐           │ menu: Acknowledge / Find printers /     │
│ discovery::scan()         │─ Found ──▶│       Add printer → config::append_*    │
└───────────────────────────┘           └─────────────────────────────────────────┘
```

- **`moonraker::status`** (pure): the `Status` model gains `klippy` (state and message),
  `heaters`, `idle_timeout`, `sensors`, `file_position`, `reason` and `snapshot_url`. It also
  gains `State::Fault`.
- **`moonraker::client`**: discovers sensor names and the webcam once per connection. It builds
  the query, falls back to `/server/info` on HTTP errors, and reads `gcode_store` when the state
  changes.
- **`monitor`** (pure, new): a per-printer state machine over `(Status, now_secs)`. It emits
  `Event`s and keeps the attention state. It holds all timing rules: reminders, pause countdown,
  stall, heaters, offline debounce. Time comes in as a parameter, so every rule is tested
  without waiting.
- **`view`** (pure): text for events, the attention line, and the reason line in the progress
  notification.
- **`discovery`** (new): finds the local IPv4 address with a UDP "connect" (no packets are sent)
  and lists the /24 candidates. It then tries a parallel TCP connect (64 threads, 400 ms), then an
  HTTP check. A full /24 takes about 3.3 s. Candidate listing, URL choice, dedupe and filtering are pure functions.
- **`config`**: adds the `[alerts]` section with defaults, plus `append_printer` (keeps the user's
  comments, and validates before writing) and `new_config` (first start).
- **`tray`**: owns a `Monitor`, handles **Acknowledge**, and draws the badge.
- **`main`**: the scan command, adding printers at runtime, and first-start discovery.

### Monitor rules

| Rule | Trigger | Event | Re-arms |
|---|---|---|---|
| Baseline | first status | none. Exception: `Paused` or `Fault` → their normal event and attention (old `complete`/`error` states may be stale, so they are not reported) | — |
| Finished | → `Complete` | `Finished`, attention | — |
| Failed | → `Error` | `Failed{reason}`, attention | — |
| Cancelled | → `Cancelled` | `Cancelled`, attention | — |
| Paused | → `Paused` | `Paused{reason}`, attention | — |
| Fault | Klipper not ready (`Fault`) | `Fault{message}`, attention | on recovery: `Recovered`; a job left in `error` by the fault is not reported again |
| Offline | 3 consecutive `Offline` polls while a print was active | `ConnectionLost`, attention | when back online: `Reconnected` |
| Clear attention | → `Printing`, → `Standby`, Acknowledge, recovery | — | — |
| Reminder | attention, not acknowledged, `reminder_minutes` since the last one | `Reminder{kind, waiting}` | every interval |
| Pause countdown | `Paused` and `idle_timeout.state == Ready`: time left = `idle_timeout - (now - ready_since)` ≤ warning | `PauseTimeoutSoon{left}` | once per pause |
| Pause timeout fired | `Paused` and `idle_timeout.state` → `Idle` | `PauseTimedOut` | once per pause |
| Stall | `Printing`, `file_position` unchanged ≥ `stall_minutes`, no heater more than 5 °C below its target | `Stalled{secs}` | when the position changes |
| Heaters left on | `Complete`/`Error`/`Cancelled` with any target > 0 for ≥ `heater_minutes` | `HeatersLeftOn{…}` | when targets go back to 0 |

`0` minutes disables a rule. Preheating in `standby` is ignored on purpose, to avoid false
alarms.

### Notifications

| Kind | Tag (group `alert`) | Behaviour |
|---|---|---|
| Event (finished, paused, fault, …) | `alert{i}` | Replaces the printer's previous event. Urgent ones (failed, paused, fault, connection lost, pause timeout, stalled) use `scenario="reminder"`: they stay on screen with *Open web interface* / *Dismiss* buttons. |
| Reminder | `remind{i}` | Replaces the previous reminder, never an event. It is removed when attention clears (resume, new print, reset, reconnect) or on **Acknowledge**. |
| Progress | `printer{i}` (group `progress`) | As before; the status line adds the cause and the pause countdown. |

Snapshots are downloaded on a short-lived thread (5 s timeout). They are saved as
`%LOCALAPPDATA%\MoonrakerProgress\snapshots\printer{i}-<ms>.jpg`, keeping the newest 20, and
shown as `<image placement="hero">`. If the download fails, the alert is sent without a
picture.

## Configuration

```toml
[alerts]
reminder_minutes = 15       # repeat "waiting for operator"; 0 = off
pause_warning_minutes = 5   # warn before Klipper's idle timeout turns heaters off; 0 = off
stall_minutes = 10          # printing but no progress; 0 = off
heater_minutes = 10         # heaters still on after the print ended; 0 = off
snapshots = true            # attach a webcam snapshot to alerts
```

## Test plan

1. **Unit (pure):** each monitor rule with a fake clock, including edge cases (startup in
   pause, flapping connection, heating vs stall, runtime timeout changed by
   `SET_IDLE_TIMEOUT`). Also status parsing for all new fields, reason selection, view text,
   discovery candidate, URL and dedupe logic, config `[alerts]` defaults and validation, and
   `append_printer` keeping comments.
2. **Integration without hardware:** a fake Moonraker HTTP server on `127.0.0.1` in tests. It
   serves canned `/printer/objects/list`, `/printer/objects/query`, `/server/info`,
   `/server/gcode_store` and `/server/webcams/list`, and covers:
   - `Client::poll` for printing, paused on runout, shutdown, and Klippy disconnected (HTTP 503);
   - URL-encoding of sensor names;
   - relative snapshot URLs;
   - `discovery::probe` against the fake server.
3. **Live (ignored):** `live_poll` and `live_scan` against the real network.
4. **App:** run the release build. Check the tray, menu, discovery and notifications by hand.

## Results (2026-12-10)

- **Unit and integration:** 85 tests pass, 6 are ignored (`.\scripts\build-gnu.ps1 test`).
- **Live:**
  - `live_scan` found the local address and scanned the /24 in 3.3 s.
  - `silent_update_cycle` and `alert_with_image_is_accepted` pass in the real action center.
  - `live_poll` was not run: the printer's HTTP ports were closed during the session, though
    the host answered ping.
- **End to end:** the release exe was run against a scripted fake Moonraker (Python, 1 s polls,
  thresholds of a few seconds). The action center was read through WinRT after each step:

  | Step | Seen in the action center |
  |---|---|
  | Printing → filament runout | sticky *Paused at 30%: Filament runout (runout)* with a snapshot; reminder *Still paused after 6s: Filament runout (runout)* |
  | Pause continues | sticky *Klipper turns heaters and motors off in 59s…* with a snapshot; it is not hidden by reminders |
  | Resume | the reminder is removed |
  | No file progress | sticky *No progress for 6s — the print may be stuck* with a snapshot |
  | Klipper shutdown | sticky *Klipper error: Lost communication with MCU 'mcu'* with a snapshot |
  | Recovery | *Klipper is ready again* |
  | Print error | sticky *Print failed: Heater extruder not heating at expected rate* with a snapshot; the progress notification is removed |

  Fixed during this run:
  - Reminders shared a tag with events and could hide an urgent alert.
  - Reminders did not repeat the cause.
  - Stale reminders stayed after a resume.
- **Not verified:**
  - First-start discovery and **Find printers** against a real printer, since the printer was
    down.
  - The menu and the **Acknowledge** click, checked by hand only through the code. The monitor
    logic behind it is unit-tested.

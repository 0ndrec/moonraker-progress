# Moonraker Progress

Print progress of your Klipper printers in the Windows 11 taskbar: a tray icon with the
percentage, a notification with a live progress bar, and alerts when a printer needs you.

![Progress notification](demo.png)

- **Tray icon per printer.** It shows the percentage in large digits, and the tile fills up as
  the print goes. Blue means printing, amber paused, a green check complete, a red `!` error,
  cancelled or Klipper error, `–` idle and `x` offline. An amber dot in the corner means the
  printer is waiting for you.
- **Live progress notification.** It shows the layer, percentage, time left and finish time. It
  pops up once when a print starts, then keeps updating in the notification center (Win+N).
- **Alerts with the cause and a webcam snapshot.** On pause, completion, error, cancel,
  Klipper shutdown and loss of connection. They say why: *Filament runout (runout)*, Klipper's
  error message, or the last `!!` line from the console. Urgent ones stay on screen until you
  dismiss them. Clicking any notification opens the printer's web UI.
- **Waiting for an operator.** After a print ends, fails or pauses, the printer counts as
  waiting. The menu shows for how long (*parts waiting 47m*), and a reminder repeats every
  15 minutes until you choose **Acknowledge — bed cleared** or start the next print.
- **Watchdogs.**
  - *Pause timeout.* A pause countdown to Klipper's `idle_timeout`, which turns heaters and
    motors off. You get a warning 5 minutes before.
  - *Stalled print.* The printer is "printing", but the file position has not moved for
    10 minutes (heating up does not count).
  - *Heaters left on.* Heaters are still on 10 minutes after a print ended.
- **Finds printers on the network.** On first start, and with **Find printers on network…**
  in the menu.
- **Tooltip and menu.** Hover for a summary. Right-click for details (elapsed time, time left,
  layer, filament) and settings. Left-click opens Mainsail/Fluidd.
- **Small.** A single ~0.9 MB exe with no installer, using about 20 MB of RAM. It works with
  any number of printers.

It talks to the Moonraker HTTP API that Mainsail and Fluidd also use, so the printer side needs
no setup.

## Install

1. Download `moonraker_progress.exe` from
   [Releases](https://github.com/0ndrec/moonraker-progress/releases) and put it in a folder of
   its own, for example `%LOCALAPPDATA%\MoonrakerProgress`.
2. Run it. On first start it searches the local network for Moonraker printers (a few seconds)
   and writes the ones it finds into `moonraker_progress.toml` next to the exe.
3. If nothing was found (for example, the printer is off or on another subnet), the config file
   opens: set your printer's address, save, and start the app again. More printers can be
   added later with **Find printers on network…** in the tray menu.
4. Windows 11 puts new tray icons in the hidden area under `^`. To keep the icon visible, drag
   it onto the taskbar, or turn it on in **Settings → Personalization → Taskbar → Other system
   tray icons**.
5. Optional: tick **Start with Windows** in the menu.

> [!NOTE]
> The exe is not code-signed, so SmartScreen may warn on first start: choose
> *More info → Run anyway*, or build it yourself (see below).

## Configuration

`moonraker_progress.toml`, next to the exe:

```toml
# How often to poll the printers, seconds (minimum 0.5)
poll_seconds = 2

# Show a notification with a live progress bar while printing
progress_notification = true

# When to alert. 0 turns a rule off.
[alerts]
reminder_minutes = 15       # repeat "waiting for operator" (finished, failed, paused, Klipper error)
pause_warning_minutes = 5   # warn before Klipper's idle timeout turns heaters off during a pause
stall_minutes = 10          # printing, but no progress through the file
heater_minutes = 10         # heaters still on after the print ended
snapshots = true            # attach a webcam snapshot to alerts

# One tray icon per printer.
[[printer]]
name = "Ender-3 V2"              # optional: defaults to the model from the G-code, or the address
url = "http://192.168.1.156"     # the Mainsail/Fluidd address, or http://host:7125

[[printer]]
name = "Voron"
url = "http://voron.local"
```

Restart the app after changing the config. All settings except `[[printer]]` are optional.

### About alerts

- A short network drop does not raise an alarm: the printer has to miss 3 polls in a row, and
  "not responding" is only reported during a print.
- When the app starts, it reports only what is happening now (a pause or a Klipper error), not a
  print that finished before it started.
- The snapshot comes from the first enabled webcam in Moonraker's webcam list. Snapshots are kept
  in `%LOCALAPPDATA%\MoonrakerProgress\snapshots` (the newest 20).
- Filament sensors (`filament_switch_sensor`, `filament_motion_sensor`) are found
  automatically.
- The pause countdown follows the timeout that is actually set, including `SET_IDLE_TIMEOUT`
  from a `PAUSE` macro. It counts from when Klipper went idle, so it is accurate to one poll.

### Network search

The search checks every address of your /24 subnet (for example 192.168.1.1–254) on ports 80
and 7125. It accepts a host only if `GET /server/info` answers like Moonraker, and names it
after the Klipper host name. Printers that are already configured are skipped. Moonraker's own
mDNS announcement is off by default, so it is not used. A printer on another subnet or VLAN has
to be added by hand.

### About the progress notification

- If you dismiss the notification, it stops updating until the next print. To bring it back,
  use **Show progress notification** in the tray menu.
- Windows shows the pop-up for a few seconds only. After that, the live bar is in the
  notification center.
- To turn the progress notification off, set `progress_notification = false`. You still get
  the event notifications.

## How progress and time are calculated

The app polls `GET /printer/objects/query` for `print_stats`, `virtual_sdcard`, `webhooks`,
`idle_timeout`, the extruder and bed temperatures, and the filament sensors. It reads
`/server/files/metadata` once per file, and `/server/gcode_store` only when a print pauses or
fails.

- **Progress** is calculated like Mainsail's default: the file position between
  `gcode_start_byte` and `gcode_end_byte`, so the slicer header and thumbnails don't count.
  Without metadata, `virtual_sdcard.progress` is used.
- **Time left** blends two estimates. Early in the print it trusts the slicer estimate
  (`estimated_time - print_duration`). As the print goes on, it gives more weight to the
  measured pace (`print_duration / progress - print_duration`).
- **Layer** comes from `print_stats.info`, which Klipper fills only when the G-code sends
  `SET_PRINT_STATS_INFO`. Otherwise only the total layer count from the metadata is shown. In
  OrcaSlicer, add this to *Machine start G-code*:
  `SET_PRINT_STATS_INFO TOTAL_LAYER=[total_layer_count]`. Add this to *Layer change G-code*:
  `SET_PRINT_STATS_INFO CURRENT_LAYER={layer_num + 1}`.

## Build from source

Requires a recent stable [Rust](https://rustup.rs) on Windows 10/11.

```powershell
cargo build --release
```

The exe is `target\release\moonraker_progress.exe`. If you don't have Visual Studio Build Tools,
use the GNU toolchain instead; the script installs it and sets it up:

```powershell
.\scripts\build-gnu.ps1
```

The script passes its arguments to cargo, for example `.\scripts\build-gnu.ps1 test`.

### Tests

```powershell
cargo test
```

Unit tests cover:

- parsing Moonraker responses (`tests/fixtures`), and progress and time estimates;
- every alert rule, run against a fake clock;
- all user-facing text and the notification decisions;
- config parsing and editing, the network-search logic, and icon rendering.

The HTTP client and the network probe are tested against a small fake Moonraker server on
`127.0.0.1`. The fake covers a print, a filament-runout pause, an MCU shutdown, a 503 while
Klippy is disconnected, and relative webcam URLs.

Tests that need a printer, the network or the Windows notification center are marked
`#[ignore]`:

```powershell
$env:MOONRAKER_URL = "http://192.168.1.156"; cargo test -- --ignored --nocapture
```

That run includes:

- `live_poll`: polls your printer.
- `live_scan`: searches your network and prints what it finds.
- `silent_update_cycle`: a hidden notification that is updated and removed.
- `alert_with_image_is_accepted`: a sticky alert with a picture in the action center.
- `preview`: writes `icons_preview.bmp`.
- `toast_demo`: a visible 10-second progress notification.

## Project layout

| Module | Role |
|---|---|
| [`config`](src/config.rs) | `moonraker_progress.toml`: printers, poll interval, alert thresholds, validation, adding printers |
| [`moonraker`](src/moonraker) | HTTP client and polling thread ([`client`](src/moonraker/client.rs)); status model with heaters, sensors and Klipper state, progress and time-left estimate ([`status`](src/moonraker/status.rs)) |
| [`monitor`](src/monitor.rs) | Alert rules and the "waiting for operator" state per printer; pure, with the clock passed in |
| [`discovery`](src/discovery.rs) | Finds Moonraker printers on the local /24 |
| [`view`](src/view.rs) | All user-facing text and the notification decisions; pure functions with no Windows APIs |
| [`icon`](src/icon.rs) | Tray icon bitmap (32×32 RGBA) and the app `.ico` |
| [`toast`](src/toast.rs) | Windows notifications through WinRT: alerts with snapshots, the data-bound progress bar |
| [`tray`](src/tray.rs) | One tray icon and menu per printer, wiring the modules above together |
| [`platform`](src/platform.rs) | Win32 helpers: single instance, autostart, opening URLs, message loop |
| [`main`](src/main.rs) | Startup and first-run search, polling threads, menu commands |

## Uninstall

1. Untick **Start with Windows**, then choose **Exit**.
2. Delete the exe and `moonraker_progress.toml`.
3. Optionally, delete `%LOCALAPPDATA%\MoonrakerProgress` and the registry key
   `HKCU\Software\Classes\AppUserModelId\MoonrakerProgress`. The app uses that key to identify
   its notifications.

## License

[MIT](LICENSE)

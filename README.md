# Moonraker Progress

Print progress of your Klipper printers in the Windows 11 taskbar: a tray icon with the
percentage, and a notification with a live progress bar.

![Progress notification](demo.png)

- **Tray icon per printer.** It shows the percentage in large digits, and the tile fills up as
  the print goes. Blue means printing, amber paused, a green check complete, a red `!` error or
  cancelled, `–` idle and `x` offline.
- **Live progress notification.** It shows the layer, percentage, time left and finish time. It
  pops up once when a print starts, then keeps updating in the notification center (Win+N).
- **Event notifications.** You get one on pause, completion, error, cancel and loss of connection.
  Clicking any notification opens the printer's web UI.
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
2. Run it. On first start it creates `moonraker_progress.toml` next to the exe.
3. Right-click the tray icon, choose **Settings (config file)**, and set your printer's address.
   Then choose **Exit** and start the app again.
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

# One tray icon per printer.
[[printer]]
name = "Ender-3 V2"              # optional: defaults to the model from the G-code, or the address
url = "http://192.168.1.156"     # the Mainsail/Fluidd address, or http://host:7125

[[printer]]
name = "Voron"
url = "http://voron.local"
```

Restart the app after changing the config.

### About the progress notification

- If you dismiss the notification, it stops updating until the next print. To bring it back,
  use **Show progress notification** in the tray menu.
- Windows shows the pop-up for a few seconds only. After that, the live bar is in the
  notification center.
- To turn the progress notification off, set `progress_notification = false`. You still get
  the event notifications.

## How progress and time are calculated

The app polls `GET /printer/objects/query?print_stats&virtual_sdcard`. It reads
`/server/files/metadata` once per file.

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

Unit tests cover parsing real Moonraker responses (`tests/fixtures`), progress and time
estimates, all user-facing text, notification decisions, config parsing and icon rendering.
Tests that need a printer or touch the Windows notification center are marked `#[ignore]`:

```powershell
$env:MOONRAKER_URL = "http://192.168.1.156"; cargo test -- --ignored --nocapture
```

That run includes `live_poll` (polls your printer), `silent_update_cycle` (a hidden notification
that is updated and removed), `preview` (writes `icons_preview.bmp`) and `toast_demo` (a visible
10-second progress notification).

## Project layout

| Module | Role |
|---|---|
| [`config`](src/config.rs) | `moonraker_progress.toml`: printers, poll interval, validation |
| [`moonraker`](src/moonraker) | HTTP client and polling thread ([`client`](src/moonraker/client.rs)); status model, progress and time-left estimate ([`status`](src/moonraker/status.rs)) |
| [`view`](src/view.rs) | All user-facing text and the notification decisions; pure functions with no Windows APIs |
| [`icon`](src/icon.rs) | Tray icon bitmap (32×32 RGBA) and the app `.ico` |
| [`toast`](src/toast.rs) | Windows notifications through WinRT, including the data-bound progress bar |
| [`tray`](src/tray.rs) | One tray icon and menu per printer, wiring the modules above together |
| [`platform`](src/platform.rs) | Win32 helpers: single instance, autostart, opening URLs, message loop |
| [`main`](src/main.rs) | Startup, polling threads and menu commands |

## Uninstall

1. Untick **Start with Windows**, then choose **Exit**.
2. Delete the exe and `moonraker_progress.toml`.
3. Optionally, delete `%LOCALAPPDATA%\MoonrakerProgress` and the registry key
   `HKCU\Software\Classes\AppUserModelId\MoonrakerProgress`. The app uses that key to identify
   its notifications.

## License

[MIT](LICENSE)

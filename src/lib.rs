//! Moonraker Progress: Windows tray icons and notifications with 3D print progress
//! from Klipper/Moonraker printers.
//!
//! | module      | role                                                              |
//! |-------------|-------------------------------------------------------------------|
//! | `config`    | `moonraker_progress.toml`: printers, poll interval, alert thresholds |
//! | `moonraker` | HTTP polling and the printer status model (progress, ETA, heaters) |
//! | `monitor`   | alert rules and "needs attention" state per printer (pure)          |
//! | `discovery` | finds Moonraker printers on the local network                     |
//! | `view`      | all user-facing text and notification decisions (pure)            |
//! | `icon`      | the tray icon bitmap and the app .ico                             |
//! | `toast`     | Windows notifications: alerts with snapshots, live progress bar   |
//! | `tray`      | one tray icon + menu per printer, wiring the above together       |
//! | `platform`  | Win32 helpers: single instance, autostart, message loop           |

pub mod config;
pub mod discovery;
pub mod icon;
pub mod monitor;
pub mod moonraker;
pub mod platform;
pub mod toast;
pub mod tray;
pub mod view;

#[cfg(test)]
pub(crate) mod testing;

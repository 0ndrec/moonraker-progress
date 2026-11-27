//! Moonraker Progress: Windows tray icons and notifications with 3D print progress
//! from Klipper/Moonraker printers.
//!
//! | module      | role                                                        |
//! |-------------|-------------------------------------------------------------|
//! | `config`    | `moonraker_progress.toml`: printers, poll interval           |
//! | `moonraker` | HTTP polling and the printer status model (progress, ETA)    |
//! | `view`      | all user-facing text and notification decisions (pure)       |
//! | `icon`      | the tray icon bitmap and the app .ico                        |
//! | `toast`     | Windows notifications, including the live progress bar       |
//! | `tray`      | one tray icon + menu per printer, wiring the above together  |
//! | `platform`  | Win32 helpers: single instance, autostart, message loop      |

pub mod config;
pub mod icon;
pub mod moonraker;
pub mod platform;
pub mod toast;
pub mod tray;
pub mod view;

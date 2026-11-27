#![windows_subsystem = "windows"]

use moonraker_progress::config::{self, Config};
use moonraker_progress::moonraker::{Status, spawn_poller};
use moonraker_progress::platform::{self, Waker};
use moonraker_progress::tray::{CMD_CONFIG, CMD_EXIT, PrinterTray};
use moonraker_progress::{icon, toast};
use std::sync::mpsc;
use tray_icon::menu::MenuEvent;
use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};

fn main() {
    if !platform::single_instance() {
        return;
    }

    let config_path = config::default_path();
    let cfg = Config::load_or_create(&config_path)
        .unwrap_or_else(|e| platform::fatal(&format!("Error in {}:\n{e}", config_path.display())));
    toast::register_app(&icon::app_icon_ico());

    let autostart = platform::autostart_enabled();
    let waker = Waker::for_current_thread();
    let (tx, rx) = mpsc::channel::<(usize, Status)>();

    let mut printers: Vec<PrinterTray> = Vec::new();
    for (i, p) in cfg.printer.iter().enumerate() {
        let tray = PrinterTray::new(i, p, cfg.progress_notification, autostart)
            .unwrap_or_else(|e| platform::fatal(&format!("Could not create the tray icon: {e}")));
        spawn_poller(i, tray.url.clone(), cfg.poll_interval(), tx.clone(), move || waker.wake());
        printers.push(tray);
    }

    platform::run_message_loop(|| {
        while let Ok((i, st)) = rx.try_recv() {
            printers[i].update(st);
        }

        while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::Click { id, button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
                if let Some(p) = id.0.parse::<usize>().ok().and_then(|i| printers.get(i)) {
                    platform::open(&p.url);
                }
            }
        }

        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            match ev.id.0.as_str() {
                CMD_EXIT => return false,
                CMD_CONFIG => platform::open(&config_path.to_string_lossy()),
                _ => {
                    if let Some(p) = printers.iter().find(|p| *p.autostart.id() == ev.id) {
                        let on = p.autostart.is_checked();
                        platform::set_autostart(on);
                        printers.iter().for_each(|p| p.autostart.set_checked(on));
                    } else if let Some(p) = printers.iter().find(|p| p.open_id == ev.id) {
                        platform::open(&p.url);
                    } else if let Some(p) = printers.iter_mut().find(|p| p.toast_id == ev.id) {
                        p.show_progress();
                    }
                }
            }
        }
        true
    });

    for p in &mut printers {
        p.remove_notifications();
    }
}

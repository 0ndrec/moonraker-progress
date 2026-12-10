#![windows_subsystem = "windows"]

use moonraker_progress::config::{self, Config, PrinterConfig};
use moonraker_progress::discovery::{self, Found};
use moonraker_progress::moonraker::{Status, spawn_poller};
use moonraker_progress::platform::{self, Waker};
use moonraker_progress::tray::{CMD_CONFIG, CMD_EXIT, CMD_SCAN, PrinterTray};
use moonraker_progress::{icon, toast, view};
use std::path::Path;
use std::sync::mpsc::{self, Sender};
use tray_icon::menu::MenuEvent;
use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};

/// No config yet: look for printers on the network and write the ones found.
fn first_run(path: &Path) {
    toast::show("Moonraker Progress", "Searching the local network for Klipper printers…", "");
    let found: Vec<(String, String)> = discovery::scan(&[]).into_iter().map(|f| (f.name, f.url)).collect();
    if let Err(e) = std::fs::write(path, config::new_config(&found)) {
        platform::fatal(&format!("Could not write {}:\n{e}", path.display()));
    }
    if found.is_empty() {
        platform::open(&path.to_string_lossy());
        platform::info(
            "No Moonraker printers were found on the local network.\n\n\
             Enter your printer's address in the config file that just opened, save it, \
             and start Moonraker Progress again.",
        );
        std::process::exit(0);
    }
}

struct App {
    cfg: Config,
    autostart: bool,
    tx: Sender<(usize, Status)>,
    waker: Waker,
    printers: Vec<PrinterTray>,
}

impl App {
    fn add(&mut self, p: &PrinterConfig) {
        let i = self.printers.len();
        let tray = PrinterTray::new(i, p, self.cfg.progress_notification, &self.cfg.alerts, self.autostart)
            .unwrap_or_else(|e| platform::fatal(&format!("Could not create the tray icon: {e}")));
        let waker = self.waker;
        spawn_poller(i, tray.url.clone(), self.cfg.poll_interval(), self.tx.clone(), move || waker.wake());
        self.printers.push(tray);
    }

    fn scan_finished(&mut self, found: Vec<Found>, config_path: &Path) {
        self.printers.iter().for_each(|p| p.set_scanning(false));
        if found.is_empty() {
            toast::show("Moonraker Progress", "No new printers found on the local network", "");
            return;
        }
        let list: Vec<(String, String)> = found.into_iter().map(|f| (f.name, f.url)).collect();
        if !platform::ask(&view::found_printers_question(&list)) {
            return;
        }
        for (name, url) in list {
            match config::append_printer(config_path, &name, &url) {
                Ok(cfg) => {
                    if let Some(p) = cfg.printer.last() {
                        self.add(p);
                    }
                }
                Err(e) => {
                    platform::info(&format!("Could not add {url} to {}:\n{e}", config_path.display()));
                    break;
                }
            }
        }
    }
}

fn main() {
    if !platform::single_instance() {
        return;
    }
    toast::register_app(&icon::app_icon_ico());

    let config_path = config::default_path();
    if !config_path.exists() {
        first_run(&config_path);
    }
    let cfg = Config::load(&config_path)
        .unwrap_or_else(|e| platform::fatal(&format!("Error in {}:\n{e}", config_path.display())));

    let (tx, rx) = mpsc::channel::<(usize, Status)>();
    let (scan_tx, scan_rx) = mpsc::channel::<Vec<Found>>();
    let mut app = App {
        printers: Vec::new(),
        autostart: platform::autostart_enabled(),
        waker: Waker::for_current_thread(),
        tx,
        cfg: cfg.clone(),
    };
    for p in &cfg.printer {
        app.add(p);
    }
    let mut scanning = false;

    platform::run_message_loop(|| {
        while let Ok((i, st)) = rx.try_recv() {
            app.printers[i].update(st);
        }

        if let Ok(found) = scan_rx.try_recv() {
            scanning = false;
            app.scan_finished(found, &config_path);
        }

        while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::Click { id, button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
                if let Some(p) = id.0.parse::<usize>().ok().and_then(|i| app.printers.get(i)) {
                    platform::open(&p.url);
                }
            }
        }

        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            match ev.id.0.as_str() {
                CMD_EXIT => return false,
                CMD_CONFIG => platform::open(&config_path.to_string_lossy()),
                CMD_SCAN if !scanning => {
                    scanning = true;
                    app.printers.iter().for_each(|p| p.set_scanning(true));
                    let configured: Vec<String> = app.printers.iter().map(|p| p.url.clone()).collect();
                    let (scan_tx, waker) = (scan_tx.clone(), app.waker);
                    std::thread::spawn(move || {
                        let _ = scan_tx.send(discovery::scan(&configured));
                        waker.wake();
                    });
                }
                _ => {
                    let printers = &mut app.printers;
                    if let Some(p) = printers.iter().find(|p| *p.autostart.id() == ev.id) {
                        let on = p.autostart.is_checked();
                        platform::set_autostart(on);
                        printers.iter().for_each(|p| p.autostart.set_checked(on));
                    } else if let Some(p) = printers.iter().find(|p| p.open_id == ev.id) {
                        platform::open(&p.url);
                    } else if let Some(p) = printers.iter_mut().find(|p| p.toast_id == ev.id) {
                        p.show_progress();
                    } else if let Some(p) = printers.iter_mut().find(|p| p.ack_id == ev.id) {
                        p.acknowledge();
                    }
                }
            }
        }
        true
    });

    for p in &mut app.printers {
        p.remove_notifications();
    }
}

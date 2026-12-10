//! One tray icon per printer: icon, tooltip, context menu and its notifications.

use crate::config::{AlertsConfig, PrinterConfig, host_of};
use crate::icon;
use crate::monitor::{Event, Monitor};
use crate::moonraker::{Client, State, Status};
use crate::toast::{self, Alert, ProgressToast};
use crate::view::{self, ProgressToast as ToastStep, Watch};
use std::time::{Duration, Instant};
use tray_icon::menu::{CheckMenuItem, Menu, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{TrayIcon, TrayIconBuilder};

/// Menu commands shared by all printer menus.
pub const CMD_CONFIG: &str = "config";
pub const CMD_EXIT: &str = "exit";
pub const CMD_SCAN: &str = "scan";

const SCAN_TEXT: &str = "Find printers on network…";
const SCANNING_TEXT: &str = "Searching the network…";

pub struct PrinterTray {
    index: usize,
    tray: TrayIcon,
    pub url: String,
    name: Option<String>,
    host: String,
    lines: [MenuItem; 4],
    pub open_id: MenuId,
    pub toast_id: MenuId,
    pub ack_id: MenuId,
    ack: MenuItem,
    scan: MenuItem,
    pub autostart: CheckMenuItem,
    last: Option<Status>,
    progress_enabled: bool,
    progress: ProgressToast,
    monitor: Monitor,
    snapshots: bool,
    epoch: Instant,
}

impl PrinterTray {
    pub fn new(
        index: usize,
        cfg: &PrinterConfig,
        progress_enabled: bool,
        alerts: &AlertsConfig,
        autostart: bool,
    ) -> tray_icon::Result<Self> {
        let url = cfg.url();
        let host = host_of(&url).to_string();
        let name = cfg.name();

        let lines = std::array::from_fn(|_| MenuItem::new("…", false, None));
        let ack = MenuItem::new("Acknowledge — bed cleared", false, None);
        let open = MenuItem::new("Open web interface", true, None);
        let show_toast = MenuItem::new("Show progress notification", progress_enabled, None);
        let scan = MenuItem::with_id(CMD_SCAN, SCAN_TEXT, true, None);
        let config = MenuItem::with_id(CMD_CONFIG, "Settings (config file)", true, None);
        let auto = CheckMenuItem::new("Start with Windows", true, autostart, None);
        let exit = MenuItem::with_id(CMD_EXIT, "Exit", true, None);

        let menu = Menu::new();
        for l in &lines {
            let _ = menu.append(l);
        }
        let _ = menu.append_items(&[
            &PredefinedMenuItem::separator(),
            &ack,
            &open,
            &show_toast,
            &PredefinedMenuItem::separator(),
            &scan,
            &config,
            &auto,
            &PredefinedMenuItem::separator(),
            &exit,
        ]);

        let tray = TrayIconBuilder::new()
            .with_id(index.to_string())
            .with_icon(icon::render(State::Offline, 0.0, false))
            .with_tooltip(format!("{}: connecting…", name.as_deref().unwrap_or(&host)))
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()?;

        Ok(PrinterTray {
            index,
            tray,
            url,
            name,
            host,
            lines,
            open_id: open.id().clone(),
            toast_id: show_toast.id().clone(),
            ack_id: ack.id().clone(),
            ack,
            scan,
            autostart: auto,
            last: None,
            progress_enabled,
            progress: ProgressToast::new(format!("printer{index}")),
            monitor: Monitor::new(alerts.thresholds()),
            snapshots: alerts.snapshots,
            epoch: Instant::now(),
        })
    }

    /// Configured name, else the printer model from the G-code, else the address.
    pub fn name(&self) -> String {
        self.name
            .clone()
            .or_else(|| self.last.as_ref().and_then(|s| s.model.clone()))
            .unwrap_or_else(|| self.host.clone())
    }

    fn now(&self) -> f64 {
        self.epoch.elapsed().as_secs_f64()
    }

    fn watch(&self, st: &Status) -> Watch {
        let now = self.now();
        Watch {
            attention: self.monitor.attention().map(|a| (a.kind, now - a.since)),
            pause_left: self.monitor.pause_time_left(st, now),
        }
    }

    pub fn update(&mut self, st: Status) {
        let had_attention = self.monitor.attention().is_some();
        let events = self.monitor.observe(&st, self.now());
        if had_attention && self.monitor.attention().is_none() {
            // resumed, new print, job reset, back online: the reminder is stale now
            toast::remove_alerts(&format!("remind{}", self.index));
        }
        // A dropped poll or two keeps the last good status on screen (see `monitor::OFFLINE_POLLS`).
        let shown = if st.state == State::Offline && !self.monitor.offline_confirmed() {
            self.last.clone().unwrap_or(st)
        } else {
            st
        };
        let prev = self.last.replace(shown.clone());
        let st = shown;
        self.refresh();

        if self.progress_enabled {
            let was_active = prev.as_ref().is_some_and(|p| p.state.is_active());
            let now = chrono::Local::now().naive_local();
            match view::progress_toast(was_active, st.state.is_active(), self.progress.live) {
                ToastStep::Show => self.show_progress(),
                ToastStep::Update => self.progress.update(&view::progress_view(&st, self.watch(&st), now)),
                ToastStep::Remove => self.progress.remove(),
                ToastStep::Keep => {}
            }
        }

        for ev in events {
            self.notify(&ev, &st);
        }
    }

    /// Redraws the icon, tooltip and menu from the last status.
    fn refresh(&self) {
        let Some(st) = &self.last else { return };
        let name = self.name();
        let now = chrono::Local::now().naive_local();
        let w = self.watch(st);
        let _ = self.tray.set_icon(Some(icon::render(st.state, st.progress, w.attention.is_some())));
        let _ = self.tray.set_tooltip(Some(view::tooltip(&name, st, w, now)));
        for (item, text) in self.lines.iter().zip(view::menu_lines(&name, st, w, now)) {
            item.set_text(text);
        }
        self.ack.set_enabled(w.attention.is_some());
    }

    fn notify(&self, ev: &Event, st: &Status) {
        let Some(body) = view::event_text(ev, st, self.progress_enabled) else { return };
        let title = self.name();
        // Reminders replace each other, alerts replace each other; a reminder never hides an alert.
        let tag = match ev {
            Event::Reminder { .. } => format!("remind{}", self.index),
            _ => format!("alert{}", self.index),
        };
        let sticky = ev.is_urgent();
        match st.snapshot_url.clone().filter(|_| self.snapshots && ev.wants_snapshot()) {
            // The download may take a few seconds: do it off the UI thread.
            Some(snap) => {
                let (url, index) = (self.url.clone(), self.index);
                std::thread::spawn(move || {
                    let image = Client::snapshot(Duration::from_secs(5), &snap).and_then(|bytes| {
                        toast::store_snapshot(&toast::snapshot_dir(), &format!("printer{index}"), &bytes, 20)
                    });
                    let alert = Alert { title: &title, body: &body, url: &url, image: image.as_deref(), sticky };
                    toast::show_alert(&alert, Some(&tag));
                });
            }
            None => {
                let alert = Alert { title: &title, body: &body, url: &self.url, image: None, sticky };
                toast::show_alert(&alert, Some(&tag));
            }
        }
    }

    /// Operator confirmed: stop the reminders and the badge.
    pub fn acknowledge(&mut self) {
        self.monitor.acknowledge();
        self.refresh();
        toast::remove_alerts(&format!("alert{}", self.index));
        toast::remove_alerts(&format!("remind{}", self.index));
    }

    pub fn set_scanning(&self, scanning: bool) {
        self.scan.set_text(if scanning { SCANNING_TEXT } else { SCAN_TEXT });
        self.scan.set_enabled(!scanning);
    }

    /// Shows the progress notification again (menu command), if a print is running.
    pub fn show_progress(&mut self) {
        match self.last.clone() {
            Some(st) if st.state.is_active() => {
                let now = chrono::Local::now().naive_local();
                let file = view::file_title(&st.filename).to_string();
                let v = view::progress_view(&st, self.watch(&st), now);
                self.progress.show(&self.name(), &file, &self.url, &v);
            }
            _ => toast::show(&self.name(), "No print in progress", &self.url),
        }
    }

    pub fn remove_notifications(&mut self) {
        self.progress.remove();
    }
}

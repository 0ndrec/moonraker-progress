//! One tray icon per printer: icon, tooltip, context menu and its notifications.

use crate::config::{PrinterConfig, host_of};
use crate::moonraker::{State, Status};
use crate::toast::{self, ProgressToast};
use crate::view::{self, ProgressToast as ToastStep};
use crate::icon;
use tray_icon::menu::{CheckMenuItem, Menu, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{TrayIcon, TrayIconBuilder};

/// Menu commands shared by all printer menus.
pub const CMD_CONFIG: &str = "config";
pub const CMD_EXIT: &str = "exit";

pub struct PrinterTray {
    tray: TrayIcon,
    pub url: String,
    name: Option<String>,
    host: String,
    lines: [MenuItem; 4],
    pub open_id: MenuId,
    pub toast_id: MenuId,
    pub autostart: CheckMenuItem,
    last: Option<Status>,
    progress_enabled: bool,
    progress: ProgressToast,
}

impl PrinterTray {
    pub fn new(index: usize, cfg: &PrinterConfig, progress_enabled: bool, autostart: bool) -> tray_icon::Result<Self> {
        let url = cfg.url();
        let host = host_of(&url).to_string();
        let name = cfg.name();

        let lines = std::array::from_fn(|_| MenuItem::new("…", false, None));
        let open = MenuItem::new("Open web interface", true, None);
        let show_toast = MenuItem::new("Show progress notification", progress_enabled, None);
        let config = MenuItem::with_id(CMD_CONFIG, "Settings (config file)", true, None);
        let auto = CheckMenuItem::new("Start with Windows", true, autostart, None);
        let exit = MenuItem::with_id(CMD_EXIT, "Exit", true, None);

        let menu = Menu::new();
        for l in &lines {
            let _ = menu.append(l);
        }
        let _ = menu.append_items(&[
            &PredefinedMenuItem::separator(),
            &open,
            &show_toast,
            &config,
            &auto,
            &PredefinedMenuItem::separator(),
            &exit,
        ]);

        let tray = TrayIconBuilder::new()
            .with_id(index.to_string())
            .with_icon(icon::render(State::Offline, 0.0))
            .with_tooltip(format!("{}: connecting…", name.as_deref().unwrap_or(&host)))
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()?;

        Ok(PrinterTray {
            tray,
            url,
            name,
            host,
            lines,
            open_id: open.id().clone(),
            toast_id: show_toast.id().clone(),
            autostart: auto,
            last: None,
            progress_enabled,
            progress: ProgressToast::new(format!("printer{index}")),
        })
    }

    /// Configured name, else the printer model from the G-code, else the address.
    pub fn name(&self) -> String {
        self.name
            .clone()
            .or_else(|| self.last.as_ref().and_then(|s| s.model.clone()))
            .unwrap_or_else(|| self.host.clone())
    }

    pub fn update(&mut self, st: Status) {
        let prev = self.last.replace(st.clone());
        let name = self.name();
        let now = chrono::Local::now().naive_local();

        let _ = self.tray.set_icon(Some(icon::render(st.state, st.progress)));
        let _ = self.tray.set_tooltip(Some(view::tooltip(&name, &st, now)));
        for (item, text) in self.lines.iter().zip(view::menu_lines(&name, &st, now)) {
            item.set_text(text);
        }

        if self.progress_enabled {
            let was_active = prev.as_ref().is_some_and(|p| p.state.is_active());
            match view::progress_toast(was_active, st.state.is_active(), self.progress.live) {
                ToastStep::Show => self.show_progress(),
                ToastStep::Update => self.progress.update(&view::progress_view(&st, now)),
                ToastStep::Remove => self.progress.remove(),
                ToastStep::Keep => {}
            }
        }

        if let Some(msg) = view::event_message(prev.as_ref(), &st, self.progress_enabled) {
            toast::show(&name, &msg, &self.url);
        }
    }

    /// Shows the progress notification again (menu command), if a print is running.
    pub fn show_progress(&mut self) {
        match self.last.clone() {
            Some(st) if st.state.is_active() => {
                let now = chrono::Local::now().naive_local();
                let file = view::file_title(&st.filename).to_string();
                self.progress.show(&self.name(), &file, &self.url, &view::progress_view(&st, now));
            }
            _ => toast::show(&self.name(), "No print in progress", &self.url),
        }
    }

    pub fn remove_notifications(&mut self) {
        self.progress.remove();
    }
}

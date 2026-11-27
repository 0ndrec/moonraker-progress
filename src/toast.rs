//! Windows toast notifications via WinRT, including a live-updating progress bar.
//!
//! The progress toast uses data binding (`{v}`, `{s}`, …) so it can be updated in place with
//! `ToastNotifier::UpdateWithTagAndGroup` without popping up again.

use crate::view::ProgressView;
use windows::Data::Xml::Dom::XmlDocument;
use windows::UI::Notifications::{
    NotificationData, NotificationUpdateResult, ToastNotification, ToastNotificationManager, ToastNotifier,
};
use windows::core::{HSTRING, Result};

pub const AUMID: &str = "MoonrakerProgress";
const GROUP: &str = "progress";

/// Registers the AppUserModelID with a display name and icon. Unpackaged apps can do this
/// under HKCU without a Start menu shortcut.
pub fn register_app(icon_ico: &[u8]) {
    let dir = std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("MoonrakerProgress");
    let icon_path = dir.join("icon.ico");
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(&icon_path, icon_ico);

    let hkcu = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
    if let Ok((key, _)) = hkcu.create_subkey(format!(r"Software\Classes\AppUserModelId\{AUMID}")) {
        let _ = key.set_value("DisplayName", &"Moonraker Progress");
        let _ = key.set_value("IconUri", &icon_path.to_string_lossy().to_string());
    }
}

/// Escapes text for XML content and attributes.
pub fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// XML of a one-off notification. Clicking it opens `url` in the browser.
pub fn event_xml(title: &str, body: &str, url: &str) -> String {
    format!(
        r#"<toast activationType="protocol" launch="{}"><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual></toast>"#,
        xml_escape(url),
        xml_escape(title),
        xml_escape(body)
    )
}

/// XML of the progress notification; the bar's fields are bound to `NotificationData`.
pub fn progress_xml(heading: &str, subtitle: &str, url: &str) -> String {
    format!(
        r#"<toast activationType="protocol" launch="{}"><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text><progress title="{{t}}" value="{{v}}" valueStringOverride="{{vs}}" status="{{s}}"/></binding></visual><audio silent="true"/></toast>"#,
        xml_escape(url),
        xml_escape(heading),
        xml_escape(subtitle)
    )
}

fn notifier() -> Result<ToastNotifier> {
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(AUMID))
}

fn build(xml: &str) -> Result<ToastNotification> {
    let doc = XmlDocument::new()?;
    doc.LoadXml(&HSTRING::from(xml))?;
    ToastNotification::CreateToastNotification(&doc)
}

fn data(p: &ProgressView, seq: u32) -> Result<NotificationData> {
    let d = NotificationData::new()?;
    let v = d.Values()?;
    v.Insert(&HSTRING::from("t"), &HSTRING::from(&p.title))?;
    v.Insert(&HSTRING::from("v"), &HSTRING::from(format!("{:.4}", p.value.clamp(0.0, 1.0))))?;
    v.Insert(&HSTRING::from("vs"), &HSTRING::from(&p.value_text))?;
    v.Insert(&HSTRING::from("s"), &HSTRING::from(&p.status))?;
    d.SetSequenceNumber(seq)?;
    Ok(d)
}

/// Shows a one-off notification.
pub fn show(title: &str, body: &str, url: &str) {
    let _ = build(&event_xml(title, body, url)).and_then(|t| notifier()?.Show(&t));
}

/// Live progress notification of one printer, identified by `tag`.
pub struct ProgressToast {
    tag: String,
    seq: u32,
    /// Shown and not dismissed: keep updating it.
    pub live: bool,
}

impl ProgressToast {
    pub fn new(tag: impl Into<String>) -> Self {
        ProgressToast { tag: tag.into(), seq: 0, live: false }
    }

    /// Shows (or replaces) the notification. It pops up once, then stays in the notification center.
    pub fn show(&mut self, heading: &str, subtitle: &str, url: &str, p: &ProgressView) {
        self.show_with(heading, subtitle, url, p, false);
    }

    fn show_with(&mut self, heading: &str, subtitle: &str, url: &str, p: &ProgressView, silent: bool) {
        self.seq = 1;
        let r = (|| {
            let toast = build(&progress_xml(heading, subtitle, url))?;
            toast.SetTag(&HSTRING::from(&self.tag))?;
            toast.SetGroup(&HSTRING::from(GROUP))?;
            toast.SetSuppressPopup(silent)?;
            toast.SetData(&data(p, self.seq)?)?;
            notifier()?.Show(&toast)
        })();
        self.live = r.is_ok();
    }

    /// Updates it in place. If the user dismissed it, `live` becomes false.
    pub fn update(&mut self, p: &ProgressView) {
        self.seq += 1;
        let r = data(p, self.seq).and_then(|d| {
            notifier()?.UpdateWithTagAndGroup(&d, &HSTRING::from(&self.tag), &HSTRING::from(GROUP))
        });
        self.live = !matches!(r, Ok(NotificationUpdateResult::NotificationNotFound));
    }

    pub fn remove(&mut self) {
        self.live = false;
        let _ = ToastNotificationManager::History().and_then(|h| {
            h.RemoveGroupedTagWithId(&HSTRING::from(&self.tag), &HSTRING::from(GROUP), &HSTRING::from(AUMID))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(v: f64) -> ProgressView {
        ProgressView {
            title: format!("Layer {}/270", (v * 270.0) as u32),
            value: v,
            value_text: format!("{}%", (v * 100.0) as u32),
            status: "Printing · 10s left".into(),
        }
    }

    #[test]
    fn escaping() {
        assert_eq!(xml_escape(r#"a&b <c> "d""#), "a&amp;b &lt;c&gt; &quot;d&quot;");
    }

    #[test]
    fn templates_are_valid_xml() {
        for xml in [event_xml("P&1", "<x>", "http://a/?q=1&b=2"), progress_xml("P", "f\"g", "http://a")] {
            let doc = XmlDocument::new().unwrap();
            doc.LoadXml(&HSTRING::from(&xml)).unwrap_or_else(|e| panic!("{e}: {xml}"));
        }
        assert!(progress_xml("a", "b", "c").contains(r#"value="{v}""#));
    }

    /// A silent toast (no popup) in the real notification center: shows, updates in place,
    /// and reports `live = false` once it is gone.
    #[test]
    #[ignore]
    fn silent_update_cycle() {
        let mut t = ProgressToast::new("selftest");
        t.show_with("Self-test", "file", "http://localhost", &view(0.1), true);
        assert!(t.live, "show failed");
        for i in 2..5 {
            t.update(&view(i as f64 / 10.0));
            assert!(t.live, "update {i} failed");
        }
        t.remove();
        t.update(&view(0.9));
        assert!(!t.live, "update after removal should report the toast as gone");
    }

    /// Visible demo: a progress notification that fills up over ~10 s, then "complete".
    /// `cargo test toast_demo -- --ignored`
    #[test]
    #[ignore]
    fn toast_demo() {
        register_app(&crate::icon::app_icon_ico());
        let mut t = ProgressToast::new("demo");
        t.show("Ender-3 V2", "Demo_Part_PETG", "http://localhost", &view(0.0));
        for i in 1..=10 {
            std::thread::sleep(std::time::Duration::from_secs(1));
            t.update(&view(i as f64 / 10.0));
            assert!(t.live, "toast disappeared");
        }
        std::thread::sleep(std::time::Duration::from_secs(2));
        t.remove();
        show("Ender-3 V2", "Print complete in 10s\nDemo_Part_PETG", "http://localhost");
    }
}

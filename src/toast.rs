//! Windows toast notifications via WinRT, including a live-updating progress bar.
//!
//! The progress toast uses data binding (`{v}`, `{s}`, …) so it can be updated in place with
//! `ToastNotifier::UpdateWithTagAndGroup` without popping up again.

use crate::view::ProgressView;
use std::path::{Path, PathBuf};
use windows::Data::Xml::Dom::XmlDocument;
use windows::UI::Notifications::{
    NotificationData, NotificationUpdateResult, ToastNotification, ToastNotificationManager, ToastNotifier,
};
use windows::core::{HSTRING, Result};

pub const AUMID: &str = "MoonrakerProgress";
const GROUP: &str = "progress";
const ALERT_GROUP: &str = "alert";

/// `%LOCALAPPDATA%\MoonrakerProgress`
pub fn app_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("MoonrakerProgress")
}

/// Registers the AppUserModelID with a display name and icon. Unpackaged apps can do this
/// under HKCU without a Start menu shortcut.
pub fn register_app(icon_ico: &[u8]) {
    let dir = app_dir();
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

/// A one-off notification.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Alert<'a> {
    pub title: &'a str,
    pub body: &'a str,
    /// Opened on click.
    pub url: &'a str,
    /// Picture shown above the text (a webcam snapshot).
    pub image: Option<&'a Path>,
    /// Stays on screen until the operator acts on it, with "Open" and "Dismiss" buttons.
    pub sticky: bool,
}

/// `file:///C:/dir/a%20b.jpg`
pub fn file_uri(path: &Path) -> String {
    let p = path.to_string_lossy().replace('\\', "/").replace('%', "%25").replace(' ', "%20").replace('#', "%23");
    format!("file:///{}", p.trim_start_matches('/'))
}

/// XML of a one-off notification. Clicking it opens the URL in the browser.
pub fn event_xml(a: &Alert) -> String {
    let url = xml_escape(a.url);
    let image = a
        .image
        .map(|p| format!(r#"<image placement="hero" src="{}"/>"#, xml_escape(&file_uri(p))))
        .unwrap_or_default();
    let (scenario, actions) = if a.sticky {
        (
            r#" scenario="reminder""#,
            format!(
                r#"<actions><action content="Open web interface" activationType="protocol" arguments="{url}"/><action content="Dismiss" activationType="system" arguments="dismiss"/></actions>"#
            ),
        )
    } else {
        ("", String::new())
    };
    let launch = if a.url.is_empty() { String::new() } else { format!(r#" activationType="protocol" launch="{url}""#) };
    format!(
        r#"<toast{launch}{scenario}><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text>{image}</binding></visual>{actions}</toast>"#,
        xml_escape(a.title),
        xml_escape(a.body)
    )
}

/// Folder for webcam snapshots shown in notifications.
pub fn snapshot_dir() -> PathBuf {
    app_dir().join("snapshots")
}

/// Saves a snapshot as `<prefix>-<millis>.jpg` and deletes all but the newest `keep` files.
/// Notifications in the action center keep pointing at their files, so a few are kept.
pub fn store_snapshot(dir: &Path, prefix: &str, bytes: &[u8], keep: usize) -> Option<PathBuf> {
    std::fs::create_dir_all(dir).ok()?;
    let millis = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_millis();
    let path = dir.join(format!("{prefix}-{millis}.jpg"));
    std::fs::write(&path, bytes).ok()?;
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x == "jpg"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    files.sort();
    for (_, old) in files.iter().rev().skip(keep) {
        if *old != path {
            let _ = std::fs::remove_file(old);
        }
    }
    Some(path)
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
    show_alert(&Alert { title, body, url, ..Default::default() }, None);
}

/// Shows a notification. With a `tag`, it replaces the previous one with the same tag
/// (so repeated reminders of a printer do not pile up in the action center).
pub fn show_alert(a: &Alert, tag: Option<&str>) {
    let _ = build(&event_xml(a)).and_then(|t| {
        if let Some(tag) = tag {
            t.SetTag(&HSTRING::from(tag))?;
            t.SetGroup(&HSTRING::from(ALERT_GROUP))?;
        }
        notifier()?.Show(&t)
    });
}

/// Removes a printer's alert (after the operator acknowledged it).
pub fn remove_alerts(tag: &str) {
    let _ = ToastNotificationManager::History().and_then(|h| {
        h.RemoveGroupedTagWithId(&HSTRING::from(tag), &HSTRING::from(ALERT_GROUP), &HSTRING::from(AUMID))
    });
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
        let img = Path::new(r"C:\Users\A B\snap #1.jpg");
        let plain = Alert { title: "P&1", body: "<x>", url: "http://a/?q=1&b=2", ..Default::default() };
        let full = Alert { image: Some(img), sticky: true, ..plain.clone() };
        for xml in [event_xml(&plain), event_xml(&full), progress_xml("P", "f\"g", "http://a")] {
            let doc = XmlDocument::new().unwrap();
            doc.LoadXml(&HSTRING::from(&xml)).unwrap_or_else(|e| panic!("{e}: {xml}"));
        }
        assert!(progress_xml("a", "b", "c").contains(r#"value="{v}""#));
        let xml = event_xml(&full);
        assert!(xml.contains(r#"<image placement="hero" src="file:///C:/Users/A%20B/snap%20%231.jpg"/>"#), "{xml}");
        assert!(xml.contains(r#"scenario="reminder""#) && xml.contains("<actions>"));
        assert!(!event_xml(&plain).contains("scenario") && !event_xml(&plain).contains("<image"));
        let no_link = event_xml(&Alert { title: "t", body: "b", ..Default::default() });
        assert!(no_link.starts_with("<toast><visual>"), "{no_link}");
    }

    #[test]
    fn file_uris() {
        assert_eq!(file_uri(Path::new(r"C:\a\b.jpg")), "file:///C:/a/b.jpg");
        assert_eq!(file_uri(Path::new("/tmp/x 1.jpg")), "file:///tmp/x%201.jpg");
    }

    #[test]
    fn snapshots_are_rotated() {
        let dir = std::env::temp_dir().join(format!("mp-snap-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut paths = Vec::new();
        for i in 0..5u8 {
            paths.push(store_snapshot(&dir, "p0", &[i; 200], 3).unwrap());
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).collect();
        assert_eq!(left.len(), 3);
        assert!(left.contains(paths.last().unwrap()));
        assert!(!left.contains(&paths[0]));
        assert_eq!(std::fs::read(paths.last().unwrap()).unwrap(), vec![4u8; 200]);
        std::fs::remove_dir_all(&dir).unwrap();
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

    /// A sticky alert with a picture lands in the real action center (no popup check possible here).
    #[test]
    #[ignore]
    fn alert_with_image_is_accepted() {
        register_app(&crate::icon::app_icon_ico());
        let img = Path::new(env!("CARGO_MANIFEST_DIR")).join("demo.png");
        let alert = Alert {
            title: "Self-test",
            body: "Paused at 31%: Filament runout (runout)\nDemo_Part",
            url: "http://localhost",
            image: Some(&img),
            sticky: true,
        };
        show_alert(&alert, Some("selftest-alert"));
        std::thread::sleep(std::time::Duration::from_millis(500));
        let history = ToastNotificationManager::History().unwrap().GetHistoryWithId(&HSTRING::from(AUMID)).unwrap();
        let found = (0..history.Size().unwrap())
            .filter_map(|i| history.GetAt(i).ok())
            .any(|t| t.Tag().map(|x| x == "selftest-alert").unwrap_or(false));
        remove_alerts("selftest-alert");
        assert!(found, "the alert is not in the action center");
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

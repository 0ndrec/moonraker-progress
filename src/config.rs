//! `moonraker_progress.toml` next to the exe.

use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Settings and comments at the top of a new config file.
pub const CONFIG_HEADER: &str = r#"# How often to poll the printers, seconds
poll_seconds = 2

# Show a notification with a live progress bar while printing
progress_notification = true

# When to alert. 0 turns a rule off.
[alerts]
reminder_minutes = 15       # repeat "waiting for operator" (finished, failed, paused, fault)
pause_warning_minutes = 5   # warn before Klipper's idle timeout turns heaters off during a pause
stall_minutes = 10          # printing, but no progress through the file
heater_minutes = 10         # heaters still on after the print ended
snapshots = true            # attach a webcam snapshot to alerts

# One tray icon per printer.
# "name" is optional: the printer model from the G-code or the address is used instead.
# Use "Find printers on network" in the tray menu to add more.
"#;

/// A placeholder printer, used when nothing was found on the network.
const PLACEHOLDER_PRINTER: &str = r#"[[printer]]
name = "My printer"
url = "http://192.168.1.100"

# [[printer]]
# name = "Voron"
# url = "http://voron.local"
"#;

pub fn default_config() -> String {
    format!("{CONFIG_HEADER}{PLACEHOLDER_PRINTER}")
}

/// A new config file listing `printers` as `(name, url)`, or the placeholder if none.
pub fn new_config(printers: &[(String, String)]) -> String {
    if printers.is_empty() {
        return default_config();
    }
    let mut text = CONFIG_HEADER.to_string();
    for (name, url) in printers {
        text.push_str(&printer_block(name, url));
    }
    text
}

fn toml_string(s: &str) -> String {
    toml::Value::String(s.to_string()).to_string()
}

/// A `[[printer]]` table, preceded by a blank line.
pub fn printer_block(name: &str, url: &str) -> String {
    format!("\n[[printer]]\nname = {}\nurl = {}\n", toml_string(name), toml_string(url))
}

/// Appends a printer to the config file, keeping everything already in it (comments included).
/// The result is validated before it is written.
pub fn append_printer(path: &Path, name: &str, url: &str) -> Result<Config, String> {
    let mut text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&printer_block(name, url));
    let cfg = Config::parse(&text)?;
    std::fs::write(path, text).map_err(|e| e.to_string())?;
    Ok(cfg)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default = "default_poll")]
    pub poll_seconds: f64,
    #[serde(default = "default_true")]
    pub progress_notification: bool,
    #[serde(default)]
    pub alerts: AlertsConfig,
    #[serde(default)]
    pub printer: Vec<PrinterConfig>,
}

/// `[alerts]`: thresholds in minutes, `0` disables a rule.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AlertsConfig {
    pub reminder_minutes: f64,
    pub pause_warning_minutes: f64,
    pub stall_minutes: f64,
    pub heater_minutes: f64,
    pub snapshots: bool,
}

impl Default for AlertsConfig {
    fn default() -> Self {
        AlertsConfig {
            reminder_minutes: 15.0,
            pause_warning_minutes: 5.0,
            stall_minutes: 10.0,
            heater_minutes: 10.0,
            snapshots: true,
        }
    }
}

impl AlertsConfig {
    pub fn thresholds(&self) -> crate::monitor::Thresholds {
        let secs = |m: f64| (m.max(0.0)) * 60.0;
        crate::monitor::Thresholds {
            reminder: secs(self.reminder_minutes),
            pause_warning: secs(self.pause_warning_minutes),
            stall: secs(self.stall_minutes),
            heater: secs(self.heater_minutes),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrinterConfig {
    pub name: Option<String>,
    pub url: String,
}

fn default_poll() -> f64 {
    2.0
}

fn default_true() -> bool {
    true
}

impl Config {
    pub fn parse(text: &str) -> Result<Config, String> {
        let cfg: Config = toml::from_str(text).map_err(|e| e.to_string())?;
        if cfg.printer.is_empty() {
            return Err("no [[printer]] configured".into());
        }
        if let Some(p) = cfg.printer.iter().find(|p| p.url.trim().is_empty()) {
            return Err(format!("printer {:?} has an empty url", p.name.as_deref().unwrap_or("")));
        }
        Ok(cfg)
    }

    pub fn load(path: &Path) -> Result<Config, String> {
        Config::parse(&std::fs::read_to_string(path).map_err(|e| e.to_string())?)
    }

    /// Never faster than twice a second, to spare the printer's host.
    pub fn poll_interval(&self) -> Duration {
        Duration::from_secs_f64(self.poll_seconds.max(0.5))
    }
}

impl PrinterConfig {
    pub fn url(&self) -> String {
        normalize_url(&self.url)
    }

    /// Configured name, if not blank.
    pub fn name(&self) -> Option<String> {
        self.name.clone().filter(|n| !n.trim().is_empty())
    }
}

/// `192.168.1.5/` → `http://192.168.1.5`
pub fn normalize_url(u: &str) -> String {
    let u = u.trim().trim_end_matches('/');
    if u.contains("://") { u.to_string() } else { format!("http://{u}") }
}

/// `http://192.168.1.5:7125` → `192.168.1.5:7125`
pub fn host_of(url: &str) -> &str {
    url.split_once("://").map_or(url, |(_, h)| h)
}

/// The config lives next to the executable.
pub fn default_path() -> PathBuf {
    std::env::current_exe().unwrap_or_default().with_file_name("moonraker_progress.toml")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_valid() {
        let c = Config::parse(&default_config()).unwrap();
        assert_eq!(c.alerts, AlertsConfig::default());
        assert_eq!(c.poll_seconds, 2.0);
        assert!(c.progress_notification);
        assert_eq!(c.printer.len(), 1);
        assert_eq!(c.printer[0].name().as_deref(), Some("My printer"));
    }

    #[test]
    fn minimal_config_uses_defaults() {
        let c = Config::parse("[[printer]]\nurl = \"10.0.0.2/\"\n").unwrap();
        assert_eq!(c.alerts, AlertsConfig::default());
        assert_eq!(c.alerts.thresholds(), crate::monitor::Thresholds::default());
        assert_eq!(c.poll_interval(), Duration::from_secs(2));
        assert!(c.progress_notification);
        assert_eq!(c.printer[0].url(), "http://10.0.0.2");
        assert_eq!(c.printer[0].name(), None);
    }

    #[test]
    fn several_printers() {
        let c = Config::parse(
            "poll_seconds = 0.1\nprogress_notification = false\n\
             [[printer]]\nname = \" \"\nurl = \"https://a.local:7125\"\n\
             [[printer]]\nname = \"B\"\nurl = \"b.local\"\n",
        )
        .unwrap();
        assert_eq!(c.poll_interval(), Duration::from_millis(500));
        assert!(!c.progress_notification);
        assert_eq!(c.printer[0].name(), None);
        assert_eq!(c.printer[0].url(), "https://a.local:7125");
        assert_eq!(c.printer[1].url(), "http://b.local");
    }

    #[test]
    fn invalid_configs() {
        assert!(Config::parse("poll_seconds = 2\n").unwrap_err().contains("no [[printer]]"));
        assert!(Config::parse("[[printer]]\nurl = \"\"\n").unwrap_err().contains("empty url"));
        assert!(Config::parse("[[printer]]\nadress = \"x\"\n").is_err()); // typo is reported
        assert!(Config::parse("not toml").is_err());
    }

    #[test]
    fn alerts_section() {
        let c = Config::parse(
            "[alerts]\nreminder_minutes = 0\nstall_minutes = 2.5\nsnapshots = false\n[[printer]]\nurl = \"a\"\n",
        )
        .unwrap();
        let t = c.alerts.thresholds();
        assert_eq!((t.reminder, t.stall, t.pause_warning, t.heater), (0.0, 150.0, 300.0, 600.0));
        assert!(!c.alerts.snapshots);
        assert!(Config::parse("[alerts]\nreminder = 5\n[[printer]]\nurl = \"a\"\n").is_err(), "typo is reported");
    }

    #[test]
    fn new_config_from_discovery() {
        let text = new_config(&[("Ender \"3\"".into(), "http://192.168.1.156".into()), ("voron".into(), "http://10.0.0.7:7125".into())]);
        let c = Config::parse(&text).unwrap();
        assert_eq!(c.printer.len(), 2);
        assert_eq!(c.printer[0].name().as_deref(), Some("Ender \"3\""));
        assert_eq!(c.printer[1].url(), "http://10.0.0.7:7125");
        assert!(text.contains("[alerts]"));
        assert_eq!(new_config(&[]), default_config());
    }

    #[test]
    fn append_keeps_comments() {
        let dir = std::env::temp_dir().join(format!("mp-cfg-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("moonraker_progress.toml");
        let original = "# my notes\npoll_seconds = 3 # fast\n[[printer]]\nurl = \"a.local\"";
        std::fs::write(&path, original).unwrap();
        let c = append_printer(&path, "B", "http://b.local").unwrap();
        assert_eq!(c.printer.len(), 2);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with(original), "{text}");
        assert!(text.ends_with("[[printer]]\nname = \"B\"\nurl = \"http://b.local\"\n"));
        // an invalid file is not touched
        std::fs::write(&path, "broken = [").unwrap();
        assert!(append_printer(&path, "C", "c").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "broken = [");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn hosts() {
        assert_eq!(host_of("http://192.168.1.5:7125"), "192.168.1.5:7125");
        assert_eq!(host_of("printer.local"), "printer.local");
    }
}

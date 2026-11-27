//! `moonraker_progress.toml` next to the exe.

use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const DEFAULT_CONFIG: &str = r#"# How often to poll the printers, seconds
poll_seconds = 2

# Show a notification with a live progress bar while printing
progress_notification = true

# One tray icon per printer.
# "name" is optional: the printer model from the G-code or the address is used instead.
[[printer]]
name = "My printer"
url = "http://192.168.1.100"

# [[printer]]
# name = "Voron"
# url = "http://voron.local"
"#;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default = "default_poll")]
    pub poll_seconds: f64,
    #[serde(default = "default_true")]
    pub progress_notification: bool,
    #[serde(default)]
    pub printer: Vec<PrinterConfig>,
}

#[derive(Debug, Deserialize)]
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

    /// Reads the config, creating it with defaults first if it does not exist.
    pub fn load_or_create(path: &Path) -> Result<Config, String> {
        if !path.exists() {
            std::fs::write(path, DEFAULT_CONFIG).map_err(|e| e.to_string())?;
        }
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        Config::parse(&text)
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
        let c = Config::parse(DEFAULT_CONFIG).unwrap();
        assert_eq!(c.poll_seconds, 2.0);
        assert!(c.progress_notification);
        assert_eq!(c.printer.len(), 1);
        assert_eq!(c.printer[0].name().as_deref(), Some("My printer"));
    }

    #[test]
    fn minimal_config_uses_defaults() {
        let c = Config::parse("[[printer]]\nurl = \"10.0.0.2/\"\n").unwrap();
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
    fn load_creates_default_file() {
        let dir = std::env::temp_dir().join(format!("mp-cfg-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("moonraker_progress.toml");
        let _ = std::fs::remove_file(&path);
        let c = Config::load_or_create(&path).unwrap();
        assert_eq!(c.printer.len(), 1);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), DEFAULT_CONFIG);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn hosts() {
        assert_eq!(host_of("http://192.168.1.5:7125"), "192.168.1.5:7125");
        assert_eq!(host_of("printer.local"), "printer.local");
    }
}

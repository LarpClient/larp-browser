//! User settings, saved in %LOCALAPPDATA%\LarpBrowser\settings.json.
//! Changed on the larp://settings page; every change applies right away.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Search engines to choose from: (key, name, search URL, home URL).
pub const ENGINES: &[(&str, &str, &str)] = &[
    ("google", "Google", "https://www.google.com/search?q="),
    ("bing", "Bing", "https://www.bing.com/search?q="),
    ("duckduckgo", "DuckDuckGo", "https://duckduckgo.com/?q="),
    ("brave", "Brave Search", "https://search.brave.com/search?q="),
    ("startpage", "Startpage", "https://www.startpage.com/do/search?q="),
    ("ecosia", "Ecosia", "https://www.ecosia.org/search?q="),
];

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Settings {
    /// Key from ENGINES.
    pub search_engine: String,
    /// Empty = Larp's home page; otherwise this address.
    pub home_page: String,
    /// "home" = open the home page, "restore" = reopen the tabs from last time.
    pub startup: String,
    /// Put background tabs to sleep after this many minutes (0 = never).
    pub sleep_minutes: u32,
    pub bookmarks_bar: bool,
    pub animations: bool,
    pub adblock: bool,
    /// Empty = the Windows Downloads folder.
    pub download_dir: String,
    /// Most RAM Larp may use, in MB (0 = no limit). Above it, background tabs
    /// are frozen and then closed (oldest first) until it fits.
    pub ram_limit_mb: u32,
    /// Use the graphics card for drawing pages. Off saves ~300 MB with 5 tabs
    /// (no GPU process), but videos and animations use several times more CPU.
    /// Takes effect after restarting Larp.
    pub hardware_acceleration: bool,
    /// Dark pages: "off", "auto" (sites that have a dark look use it) or "force"
    /// (light pages are darkened too).
    pub dark_pages: String,
    /// Sites (host names) where forced dark mode is turned off.
    pub dark_exceptions: Vec<String>,
    /// Zoom per site (host -> factor, 1.0 = 100%).
    pub zoom: std::collections::HashMap<String, f64>,
    /// Open http:// addresses as https:// when the site supports it.
    pub https_only: bool,
    /// Address of the update file (latest.json); empty = no automatic updates.
    pub update_url: String,
    /// When updates were last checked (unix seconds).
    pub last_update_check: u64,
    /// Hide / blur details used for fingerprinting (GPU, cores, RAM, canvas).
    pub fingerprint_protect: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            search_engine: "google".into(),
            home_page: String::new(),
            startup: "home".into(),
            sleep_minutes: 10,
            bookmarks_bar: true,
            animations: true,
            adblock: true,
            download_dir: String::new(),
            ram_limit_mb: 0,
            hardware_acceleration: true,
            dark_pages: "off".into(),
            dark_exceptions: Vec::new(),
            zoom: std::collections::HashMap::new(),
            https_only: true,
            update_url: String::new(),
            last_update_check: 0,
            fingerprint_protect: false,
        }
    }
}

pub fn data_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("LarpBrowser")
}

impl Settings {
    pub fn load() -> Self {
        std::fs::read_to_string(data_dir().join("settings.json"))
            .ok()
            .and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok()) // also files saved with a BOM
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let dir = data_dir();
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let tmp = dir.join("settings.tmp");
            if std::fs::write(&tmp, text).is_ok() {
                let _ = std::fs::rename(&tmp, dir.join("settings.json"));
            }
        }
    }

    fn engine(&self) -> &'static (&'static str, &'static str, &'static str) {
        ENGINES.iter().find(|e| e.0 == self.search_engine).unwrap_or(&ENGINES[0])
    }

    pub fn search_url(&self) -> &'static str {
        self.engine().2
    }

    pub fn engine_name(&self) -> &'static str {
        self.engine().1
    }

    /// Applies one change from the settings page ("key", JSON value).
    /// Returns false if the key or value is not valid.
    pub fn set(&mut self, key: &str, value: &serde_json::Value) -> bool {
        match key {
            "search_engine" => match value.as_str() {
                Some(v) if ENGINES.iter().any(|e| e.0 == v) => self.search_engine = v.into(),
                _ => return false,
            },
            "home_page" => match value.as_str() {
                Some(v) => {
                    let v = v.trim();
                    if !(v.is_empty() || v.starts_with("http://") || v.starts_with("https://")) {
                        return false;
                    }
                    self.home_page = v.into();
                }
                None => return false,
            },
            "startup" => match value.as_str() {
                Some(v @ ("home" | "restore")) => self.startup = v.into(),
                _ => return false,
            },
            "dark_pages" => match value.as_str() {
                Some(v @ ("off" | "auto" | "force")) => self.dark_pages = v.into(),
                _ => return false,
            },
            "update_url" => match value.as_str() {
                Some(v) if v.trim().is_empty() || v.trim().starts_with("https://") => self.update_url = v.trim().into(),
                _ => return false,
            },
            "https_only" => match value.as_bool() {
                Some(v) => self.https_only = v,
                None => return false,
            },
            "fingerprint_protect" => match value.as_bool() {
                Some(v) => self.fingerprint_protect = v,
                None => return false,
            },
            "hardware_acceleration" => match value.as_bool() {
                Some(v) => self.hardware_acceleration = v,
                None => return false,
            },
            "ram_limit_mb" => match value.as_u64() {
                Some(v) if v == 0 || (512..=65_536).contains(&v) => self.ram_limit_mb = v as u32,
                _ => return false,
            },
            "sleep_minutes" => match value.as_u64() {
                Some(v) if v <= 24 * 60 => self.sleep_minutes = v as u32,
                _ => return false,
            },
            "bookmarks_bar" | "animations" | "adblock" => {
                let Some(v) = value.as_bool() else { return false };
                match key {
                    "bookmarks_bar" => self.bookmarks_bar = v,
                    "animations" => self.animations = v,
                    _ => self.adblock = v,
                }
            }
            "download_dir" => match value.as_str() {
                Some(v) => {
                    let v = v.trim();
                    if !v.is_empty() && !std::path::Path::new(v).is_dir() {
                        return false;
                    }
                    self.download_dir = v.into();
                }
                None => return false,
            },
            _ => return false,
        }
        self.save();
        true
    }
}

/// Open tabs, remembered for "reopen the tabs from last time".
#[derive(Serialize, Deserialize, Default)]
pub struct Session {
    pub tabs: Vec<SessionTab>,
    pub active: usize,
}

#[derive(Serialize, Deserialize)]
pub struct SessionTab {
    pub url: String,
    pub title: String,
    #[serde(default)]
    pub pinned: bool,
}

impl Session {
    pub fn load() -> Self {
        std::fs::read_to_string(data_dir().join("session.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        if let Ok(text) = serde_json::to_string(self) {
            let _ = std::fs::write(data_dir().join("session.json"), text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validates_values() {
        let mut s = Settings::default();
        // don't write the real settings file from tests
        let set = |s: &mut Settings, k: &str, v: serde_json::Value| -> bool {
            let saved = std::env::var_os("LOCALAPPDATA");
            std::env::set_var("LOCALAPPDATA", std::env::temp_dir().join("larp-test"));
            let ok = s.set(k, &v);
            match saved {
                Some(p) => std::env::set_var("LOCALAPPDATA", p),
                None => std::env::remove_var("LOCALAPPDATA"),
            }
            ok
        };
        assert!(set(&mut s, "search_engine", json!("duckduckgo")));
        assert_eq!(s.search_url(), "https://duckduckgo.com/?q=");
        assert!(!set(&mut s, "search_engine", json!("evil")));
        assert!(!set(&mut s, "home_page", json!("javascript:alert(1)")));
        assert!(set(&mut s, "home_page", json!("https://example.com")));
        assert!(!set(&mut s, "startup", json!("x")));
        assert!(set(&mut s, "sleep_minutes", json!(30)));
        assert!(!set(&mut s, "download_dir", json!("Z:\\nie\\istnieje\\xyz")));
        assert!(!set(&mut s, "unknown", json!(1)));
    }
}

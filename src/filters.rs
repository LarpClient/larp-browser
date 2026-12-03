//! Full ad-block filter lists (EasyList, EasyPrivacy, Polish filters) using
//! Brave's adblock engine.
//!
//! The lists are downloaded on first start, cached in
//! %LOCALAPPDATA%\LarpBrowser\filters and refreshed every few days. Loading
//! runs on a background thread, so the browser opens immediately; until the
//! engine is ready the small built-in blocklist is used.

use adblock::lists::ParseOptions;
use adblock::request::Request;
use adblock::{Engine, FilterSet};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

/// Filter lists: (cache file name, download URL).
const LISTS: &[(&str, &str)] = &[
    ("easylist.txt", "https://easylist.to/easylist/easylist.txt"),
    ("easyprivacy.txt", "https://easylist.to/easylist/easyprivacy.txt"),
    (
        "polish-filters.txt",
        "https://raw.githubusercontent.com/MajkiIT/polish-ads-filter/master/polish-adblock-filters/adblock.txt",
    ),
];

/// Re-download lists older than this.
const MAX_AGE: Duration = Duration::from_secs(4 * 24 * 60 * 60);

static ENGINE: OnceLock<Engine> = OnceLock::new();
static RULES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Number of rules loaded (0 while loading).
pub fn rule_count() -> usize {
    RULES.load(std::sync::atomic::Ordering::Relaxed)
}

/// The loaded engine, or None while the lists are still loading.
pub fn engine() -> Option<&'static Engine> {
    ENGINE.get()
}

fn cache_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("LarpBrowser").join("filters")
}

fn download(url: &str) -> Result<String, ureq::Error> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .into();
    agent
        .get(url)
        .header("User-Agent", "LarpBrowser/0.1")
        .call()?
        .body_mut()
        .with_config()
        .limit(32 * 1024 * 1024)
        .read_to_string()
}

/// Returns the text of one list: from cache if fresh, otherwise downloaded.
/// Falls back to an old cached copy when offline.
fn load_list(file: &str, url: &str) -> Option<String> {
    let path = cache_dir().join(file);
    let age = std::fs::metadata(&path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok());

    if matches!(age, Some(a) if a < MAX_AGE) {
        if let Ok(text) = std::fs::read_to_string(&path) {
            return Some(text);
        }
    }
    match download(url) {
        Ok(text) => {
            let _ = std::fs::create_dir_all(cache_dir());
            let _ = std::fs::write(&path, &text);
            Some(text)
        }
        Err(e) => {
            eprintln!("[larp] could not download {url}: {e}");
            std::fs::read_to_string(&path).ok()
        }
    }
}

/// Loads the lists on a background thread. `on_ready` gets the number of
/// rules once the engine is usable.
pub fn start_loading(on_ready: impl FnOnce(usize) + Send + 'static) {
    std::thread::spawn(move || {
        let started = std::time::Instant::now();
        let mut set = FilterSet::new(false);
        let mut rules = 0;
        for (file, url) in LISTS {
            if let Some(text) = load_list(file, url) {
                rules += text
                    .lines()
                    .filter(|l| !l.is_empty() && !l.starts_with('!') && !l.starts_with('['))
                    .count();
                set.add_filter_list(text, ParseOptions::default());
            }
        }
        if rules == 0 {
            eprintln!("[larp] no filter lists available, using built-in blocklist only");
            return;
        }
        let engine = Engine::new_with_filter_set(set);
        let _ = ENGINE.set(engine);
        RULES.store(rules, std::sync::atomic::Ordering::Relaxed);
        eprintln!("[larp] filter lists ready: {rules} rules in {:?}", started.elapsed());
        on_ready(rules);
    });
}

/// Checks a request against the filter lists. None while the lists are loading.
/// `request_type` uses filter-list names: script, image, stylesheet, xmlhttprequest, ...
pub fn should_block(url: &str, source_url: &str, request_type: &str) -> Option<bool> {
    let engine = engine()?;
    let request = Request::new(url, source_url, request_type, "get").ok()?;
    Some(engine.check_network_request(&request).should_block())
}

/// Cosmetic (element hiding) info for a page.
pub struct PageCosmetics {
    /// CSS selectors to hide on this site.
    pub hide_selectors: Vec<String>,
    /// Selectors excepted on this site (passed back when checking classes/ids).
    pub exceptions: HashSet<String>,
    /// The site disables generic hiding rules.
    pub generichide: bool,
}

pub fn page_cosmetics(url: &str) -> Option<PageCosmetics> {
    let res = engine()?.url_cosmetic_resources(url);
    Some(PageCosmetics {
        hide_selectors: res.hide_selectors.into_iter().collect(),
        exceptions: res.exceptions,
        generichide: res.generichide,
    })
}

/// Generic hiding rules that apply to these CSS classes / ids.
pub fn class_id_selectors(classes: &[String], ids: &[String], exceptions: &HashSet<String>) -> Vec<String> {
    match engine() {
        Some(e) => e.hidden_class_id_selectors(classes, ids, exceptions),
        None => Vec::new(),
    }
}

/// Builds a stylesheet hiding the given selectors. One rule per selector, so an
/// invalid selector only drops its own rule instead of the whole sheet.
pub fn hide_css(selectors: &[String]) -> String {
    let mut css = String::new();
    for s in selectors {
        css.push_str(s);
        css.push_str("{display:none!important}\n");
    }
    css
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_blocks_and_allows() {
        let mut set = FilterSet::new(false);
        set.add_filter_list(
            "||ads.example.com^\n@@||ads.example.com/ok.js\nexample.org##.banner-ad".into(),
            ParseOptions::default(),
        );
        let engine = Engine::new_with_filter_set(set);
        let check = |u: &str| {
            let r = Request::new(u, "https://news.example.net/", "script", "get").unwrap();
            engine.check_network_request(&r).should_block()
        };
        assert!(check("https://ads.example.com/a.js"));
        assert!(!check("https://ads.example.com/ok.js"));
        assert!(!check("https://cdn.example.net/app.js"));
        let cosm = engine.url_cosmetic_resources("https://example.org/page");
        assert!(cosm.hide_selectors.contains(".banner-ad"));
    }
}

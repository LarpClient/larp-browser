//! History and bookmarks, saved as JSON in %LOCALAPPDATA%\LarpBrowser.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// Oldest history entries are dropped beyond this.
const MAX_HISTORY: usize = 5000;

#[derive(Serialize, Deserialize, Clone)]
pub struct HistoryEntry {
    pub url: String,
    pub title: String,
    /// Page icon address (empty if unknown).
    #[serde(default)]
    pub favicon: String,
    /// Unix time (seconds) of the last visit.
    pub last_visit: u64,
    pub visits: u32,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Bookmark {
    pub url: String,
    pub title: String,
    #[serde(default)]
    pub favicon: String,
}

/// One address-bar suggestion.
#[derive(Serialize)]
pub struct Suggestion {
    pub url: String,
    pub title: String,
    pub bookmark: bool,
    pub favicon: String,
}

pub struct Store {
    /// Oldest first, newest last.
    pub history: Vec<HistoryEntry>,
    pub bookmarks: Vec<Bookmark>,
    dir: PathBuf,
    history_dirty: bool,
    bookmarks_dirty: bool,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Only real web pages go into history (not about:blank or Larp's own pages).
fn is_recordable(url: &str) -> bool {
    (url.starts_with("http://") || url.starts_with("https://")) && !crate::is_internal(url)
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &PathBuf) -> Option<T> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// Writes via a temp file, so a crash mid-write can't corrupt the data.
fn write_json<T: Serialize>(path: &PathBuf, value: &T) {
    let Ok(text) = serde_json::to_string(value) else { return };
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

impl Store {
    pub fn load() -> Self {
        let dir = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("LarpBrowser");
        let _ = std::fs::create_dir_all(&dir);
        Store {
            history: read_json(&dir.join("history.json")).unwrap_or_default(),
            bookmarks: read_json(&dir.join("bookmarks.json")).unwrap_or_default(),
            dir,
            history_dirty: false,
            bookmarks_dirty: false,
        }
    }

    pub fn save(&mut self) {
        if self.history_dirty {
            write_json(&self.dir.join("history.json"), &self.history);
            self.history_dirty = false;
        }
        if self.bookmarks_dirty {
            write_json(&self.dir.join("bookmarks.json"), &self.bookmarks);
            self.bookmarks_dirty = false;
        }
    }

    // ---- History ----

    pub fn add_visit(&mut self, url: &str, title: &str) {
        if !is_recordable(url) {
            return;
        }
        let mut entry = match self.history.iter().position(|e| e.url == url) {
            Some(i) => self.history.remove(i),
            None => HistoryEntry { url: url.to_string(), title: String::new(), favicon: self.favicon_for(url), last_visit: 0, visits: 0 },
        };
        entry.visits += 1;
        entry.last_visit = now();
        if !title.is_empty() {
            entry.title = title.to_string();
        }
        self.history.push(entry);
        if self.history.len() > MAX_HISTORY {
            let extra = self.history.len() - MAX_HISTORY;
            self.history.drain(..extra);
        }
        self.history_dirty = true;
    }

    pub fn set_title(&mut self, url: &str, title: &str) {
        if title.is_empty() {
            return;
        }
        if let Some(e) = self.history.iter_mut().rev().find(|e| e.url == url) {
            if e.title != title {
                e.title = title.to_string();
                self.history_dirty = true;
            }
        }
    }

    /// Remembers a page's icon in its history entry and bookmark.
    pub fn set_favicon(&mut self, url: &str, favicon: &str) {
        if favicon.is_empty() || !favicon.starts_with("http") {
            return;
        }
        if let Some(e) = self.history.iter_mut().rev().find(|e| e.url == url) {
            if e.favicon != favicon {
                e.favicon = favicon.to_string();
                self.history_dirty = true;
            }
        }
        for b in self.bookmarks.iter_mut().filter(|b| b.url == url && b.favicon != favicon) {
            b.favicon = favicon.to_string();
            self.bookmarks_dirty = true;
        }
    }

    /// Known icon for this address (or another page of the same site).
    fn favicon_for(&self, url: &str) -> String {
        let host = |u: &str| u.split("://").nth(1).and_then(|r| r.split('/').next()).unwrap_or("").to_string();
        let h = host(url);
        self.history
            .iter()
            .rev()
            .find(|e| !e.favicon.is_empty() && (e.url == url || host(&e.url) == h))
            .map(|e| e.favicon.clone())
            .unwrap_or_default()
    }

    /// Adds bookmarks and history imported from another browser (no duplicates).
    /// Returns (new bookmarks, new history entries).
    pub fn import(
        &mut self,
        bookmarks: &[crate::import::ImportedBookmark],
        visits: &[crate::import::ImportedVisit],
    ) -> (usize, usize) {
        let mut nb = 0;
        for b in bookmarks {
            if !self.is_bookmarked(&b.url) {
                let title = if b.title.is_empty() { b.url.clone() } else { b.title.clone() };
                self.bookmarks.push(Bookmark { url: b.url.clone(), title, favicon: String::new() });
                nb += 1;
            }
        }
        let mut nh = 0;
        let known: std::collections::HashMap<String, usize> =
            self.history.iter().enumerate().map(|(i, e)| (e.url.clone(), i)).collect();
        let mut fresh = Vec::new();
        for v in visits {
            match known.get(&v.url) {
                Some(&i) => {
                    let e = &mut self.history[i];
                    e.visits = e.visits.max(v.visits);
                    e.last_visit = e.last_visit.max(v.last_visit);
                    if e.title.is_empty() {
                        e.title = v.title.clone();
                    }
                }
                None => {
                    fresh.push(HistoryEntry {
                        url: v.url.clone(),
                        title: v.title.clone(),
                        favicon: String::new(),
                        last_visit: v.last_visit,
                        visits: v.visits,
                    });
                    nh += 1;
                }
            }
        }
        self.history.extend(fresh);
        self.history.sort_by_key(|e| e.last_visit); // oldest first, newest last
        if self.history.len() > MAX_HISTORY {
            let extra = self.history.len() - MAX_HISTORY;
            self.history.drain(..extra);
        }
        self.history_dirty = true;
        self.bookmarks_dirty = true;
        self.save();
        (nb, nh)
    }

    pub fn remove_history(&mut self, url: &str) {
        self.history.retain(|e| e.url != url);
        self.history_dirty = true;
    }

    pub fn clear_history(&mut self) {
        self.history.clear();
        self.history_dirty = true;
    }

    // ---- Bookmarks ----

    pub fn is_bookmarked(&self, url: &str) -> bool {
        self.bookmarks.iter().any(|b| b.url == url)
    }

    /// Adds or removes a bookmark. Returns true if the page is now bookmarked.
    pub fn toggle_bookmark(&mut self, url: &str, title: &str) -> bool {
        self.bookmarks_dirty = true;
        if let Some(i) = self.bookmarks.iter().position(|b| b.url == url) {
            self.bookmarks.remove(i);
            false
        } else {
            let title = if title.is_empty() { url } else { title };
            self.bookmarks.push(Bookmark { url: url.to_string(), title: title.to_string(), favicon: self.favicon_for(url) });
            true
        }
    }

    pub fn rename_bookmark(&mut self, url: &str, title: &str) {
        let title = title.trim();
        if title.is_empty() {
            return;
        }
        if let Some(b) = self.bookmarks.iter_mut().find(|b| b.url == url) {
            b.title = title.chars().take(120).collect();
            self.bookmarks_dirty = true;
        }
    }

    pub fn remove_bookmark(&mut self, url: &str) {
        self.bookmarks.retain(|b| b.url != url);
        self.bookmarks_dirty = true;
    }

    // ---- Home page tiles ----

    /// Most visited sites (one per address), topped up with bookmarks.
    pub fn top_sites(&self, limit: usize) -> Vec<Suggestion> {
        let now = now();
        let mut by_visits: Vec<&HistoryEntry> = self.history.iter().filter(|e| e.visits >= 1).collect();
        // Frequent and recent first.
        by_visits.sort_by_key(|e| {
            let days = now.saturating_sub(e.last_visit) / 86_400;
            std::cmp::Reverse(e.visits as i64 * 10 - days.min(60) as i64)
        });
        let mut out: Vec<Suggestion> = Vec::new();
        let mut seen_hosts = std::collections::HashSet::new();
        let host = |u: &str| -> String {
            u.split("://").nth(1).unwrap_or(u).split('/').next().unwrap_or("").trim_start_matches("www.").to_string()
        };
        for e in by_visits {
            if out.len() >= limit {
                break;
            }
            if seen_hosts.insert(host(&e.url)) {
                out.push(Suggestion { url: e.url.clone(), title: e.title.clone(), bookmark: self.is_bookmarked(&e.url), favicon: e.favicon.clone() });
            }
        }
        for b in &self.bookmarks {
            if out.len() >= limit {
                break;
            }
            if seen_hosts.insert(host(&b.url)) {
                out.push(Suggestion { url: b.url.clone(), title: b.title.clone(), bookmark: true, favicon: b.favicon.clone() });
            }
        }
        out
    }

    // ---- Address bar suggestions ----

    /// Bookmarks and history entries matching every word of `query`, best first.
    pub fn suggest(&self, query: &str, limit: usize) -> Vec<Suggestion> {
        let words: Vec<String> = query.to_lowercase().split_whitespace().map(String::from).collect();
        if words.is_empty() {
            return Vec::new();
        }
        let first = &words[0];
        let now = now();
        let score = |url: &str, title: &str, visits: u32, last: u64, bookmark: bool| -> Option<i64> {
            let u = url.to_lowercase();
            let t = title.to_lowercase();
            if !words.iter().all(|w| u.contains(w.as_str()) || t.contains(w.as_str())) {
                return None;
            }
            // Strip "https://www." so typing "you" ranks youtube.com first.
            let bare = u
                .trim_start_matches("https://")
                .trim_start_matches("http://")
                .trim_start_matches("www.");
            let mut s = 0i64;
            if bare.starts_with(first.as_str()) {
                s += 1000;
            }
            if bookmark {
                s += 500;
            }
            s += (visits.min(50) as i64) * 10;
            let days_ago = now.saturating_sub(last) / 86_400;
            s -= days_ago.min(90) as i64 * 3;
            Some(s)
        };

        let mut found: Vec<(i64, Suggestion)> = Vec::new();
        for b in &self.bookmarks {
            let h = self.history.iter().rev().find(|e| e.url == b.url);
            let (visits, last) = h.map_or((0, 0), |e| (e.visits, e.last_visit));
            if let Some(s) = score(&b.url, &b.title, visits, last.max(now), true) {
                found.push((s, Suggestion { url: b.url.clone(), title: b.title.clone(), bookmark: true, favicon: b.favicon.clone() }));
            }
        }
        for e in self.history.iter().rev() {
            if self.is_bookmarked(&e.url) {
                continue;
            }
            if let Some(s) = score(&e.url, &e.title, e.visits, e.last_visit, false) {
                found.push((s, Suggestion { url: e.url.clone(), title: e.title.clone(), bookmark: false, favicon: e.favicon.clone() }));
            }
        }
        found.sort_by(|a, b| b.0.cmp(&a.0));
        found.into_iter().take(limit).map(|(_, s)| s).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty() -> Store {
        Store {
            history: Vec::new(),
            bookmarks: Vec::new(),
            dir: std::env::temp_dir(),
            history_dirty: false,
            bookmarks_dirty: false,
        }
    }

    #[test]
    fn history_dedupes_and_skips_internal_pages() {
        let mut s = empty();
        s.add_visit("https://a.com/", "A");
        s.add_visit("https://b.com/", "B");
        s.add_visit("https://a.com/", "");
        s.add_visit("about:blank", "");
        s.add_visit("http://larp.localhost/history", "Historia");
        assert_eq!(s.history.len(), 2);
        let last = s.history.last().unwrap();
        assert_eq!((last.url.as_str(), last.visits, last.title.as_str()), ("https://a.com/", 2, "A"));
    }

    #[test]
    fn bookmarks_toggle() {
        let mut s = empty();
        assert!(s.toggle_bookmark("https://a.com/", "A"));
        assert!(s.is_bookmarked("https://a.com/"));
        assert!(!s.toggle_bookmark("https://a.com/", "A"));
        assert!(!s.is_bookmarked("https://a.com/"));
    }

    #[test]
    fn suggestions_rank_prefix_and_bookmarks_first() {
        let mut s = empty();
        s.add_visit("https://www.example.com/youtube-review", "Review");
        s.add_visit("https://www.youtube.com/", "YouTube");
        s.add_visit("https://wikipedia.org/", "Wikipedia");
        s.toggle_bookmark("https://www.youtube.com/", "YouTube");
        let r = s.suggest("you", 5);
        assert_eq!(r[0].url, "https://www.youtube.com/");
        assert!(r[0].bookmark);
        assert_eq!(r.len(), 2);
        assert!(s.suggest("zzz", 5).is_empty());
    }
}

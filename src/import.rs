//! Import from other browsers: bookmarks and history from Firefox / LibreWolf
//! (places.sqlite) and Chrome / Edge / Brave (Bookmarks + History), and
//! passwords from a CSV file exported by any browser.
//!
//! Browser databases are copied to a temp folder first, so it also works
//! while the other browser is open.

use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Serialize, Clone)]
pub struct Source {
    pub id: String,
    pub name: String,
    #[serde(skip)]
    pub kind: Kind,
    #[serde(skip)]
    pub path: PathBuf,
}

#[derive(Clone, Copy)]
pub enum Kind {
    Firefox,
    Chromium,
}

pub struct ImportedBookmark {
    pub url: String,
    pub title: String,
}

pub struct ImportedVisit {
    pub url: String,
    pub title: String,
    pub visits: u32,
    /// Unix seconds
    pub last_visit: u64,
}

fn env_dir(var: &str) -> Option<PathBuf> {
    std::env::var_os(var).map(PathBuf::from)
}

/// Firefox-style profile with the most history.
fn best_firefox_profile(profiles: &Path) -> Option<PathBuf> {
    std::fs::read_dir(profiles)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter_map(|p| {
            let size = std::fs::metadata(p.join("places.sqlite")).ok()?.len();
            Some((size, p))
        })
        .max_by_key(|(s, _)| *s)
        .map(|(_, p)| p)
}

/// Browsers found on this computer.
pub fn sources() -> Vec<Source> {
    let mut out = Vec::new();
    let appdata = env_dir("APPDATA");
    let local = env_dir("LOCALAPPDATA");
    let firefoxes = [("firefox", "Firefox", r"Mozilla\Firefox\Profiles"), ("librewolf", "LibreWolf", r"librewolf\Profiles"), ("waterfox", "Waterfox", r"Waterfox\Profiles")];
    if let Some(a) = &appdata {
        for (id, name, rel) in firefoxes {
            if let Some(p) = best_firefox_profile(&a.join(rel)) {
                out.push(Source { id: id.into(), name: name.into(), kind: Kind::Firefox, path: p });
            }
        }
    }
    let chromiums = [
        ("chrome", "Google Chrome", r"Google\Chrome\User Data\Default"),
        ("edge", "Microsoft Edge", r"Microsoft\Edge\User Data\Default"),
        ("brave", "Brave", r"BraveSoftware\Brave-Browser\User Data\Default"),
        ("opera", "Opera", r"Opera Software\Opera Stable"),
        ("vivaldi", "Vivaldi", r"Vivaldi\User Data\Default"),
    ];
    for (id, name, rel) in chromiums {
        let base = if id == "opera" { appdata.clone() } else { local.clone() };
        if let Some(b) = base {
            let p = b.join(rel);
            if p.join("History").exists() || p.join("Bookmarks").exists() {
                out.push(Source { id: id.into(), name: name.into(), kind: Kind::Chromium, path: p });
            }
        }
    }
    out
}

/// Copies a database (and its -wal journal) to temp, so a running browser's lock doesn't matter.
fn temp_copy(db: &Path) -> Option<PathBuf> {
    let dir = std::env::temp_dir().join(format!("larp-import-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let name = db.file_name()?;
    let target = dir.join(name);
    std::fs::copy(db, &target).ok()?;
    for ext in ["-wal", "-shm"] {
        let side = PathBuf::from(format!("{}{ext}", db.display()));
        if side.exists() {
            let _ = std::fs::copy(&side, PathBuf::from(format!("{}{ext}", target.display())));
        }
    }
    Some(target)
}

fn open(db: &Path) -> Result<rusqlite::Connection, String> {
    let copy = temp_copy(db).ok_or("Nie można odczytać bazy przeglądarki")?;
    rusqlite::Connection::open_with_flags(copy, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|e| e.to_string())
}

pub fn read(source: &Source) -> Result<(Vec<ImportedBookmark>, Vec<ImportedVisit>), String> {
    let result = match source.kind {
        Kind::Firefox => read_firefox(&source.path),
        Kind::Chromium => read_chromium(&source.path),
    };
    let _ = std::fs::remove_dir_all(std::env::temp_dir().join(format!("larp-import-{}", std::process::id())));
    result
}

fn read_firefox(profile: &Path) -> Result<(Vec<ImportedBookmark>, Vec<ImportedVisit>), String> {
    let db = open(&profile.join("places.sqlite"))?;
    let mut bookmarks = Vec::new();
    let mut stmt = db
        .prepare(
            "SELECT COALESCE(b.title, p.title, ''), p.url FROM moz_bookmarks b JOIN moz_places p ON b.fk = p.id \
             WHERE b.type = 1 AND (p.url LIKE 'http%') ORDER BY b.position",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| Ok(ImportedBookmark { title: r.get(0)?, url: r.get(1)? }))
        .map_err(|e| e.to_string())?;
    bookmarks.extend(rows.flatten());

    let mut history = Vec::new();
    let mut stmt = db
        .prepare(
            "SELECT url, COALESCE(title, ''), visit_count, COALESCE(last_visit_date, 0) FROM moz_places \
             WHERE visit_count > 0 AND url LIKE 'http%' ORDER BY last_visit_date DESC LIMIT 5000",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            let us: i64 = r.get(3)?;
            Ok(ImportedVisit { url: r.get(0)?, title: r.get(1)?, visits: r.get::<_, i64>(2)? as u32, last_visit: (us / 1_000_000).max(0) as u64 })
        })
        .map_err(|e| e.to_string())?;
    history.extend(rows.flatten());
    Ok((bookmarks, history))
}

fn read_chromium(profile: &Path) -> Result<(Vec<ImportedBookmark>, Vec<ImportedVisit>), String> {
    let mut bookmarks = Vec::new();
    if let Ok(text) = std::fs::read_to_string(profile.join("Bookmarks")) {
        if let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) {
            fn walk(node: &serde_json::Value, out: &mut Vec<ImportedBookmark>) {
                if node["type"] == "url" {
                    if let Some(url) = node["url"].as_str().filter(|u| u.starts_with("http")) {
                        out.push(ImportedBookmark { url: url.into(), title: node["name"].as_str().unwrap_or("").into() });
                    }
                }
                if let Some(children) = node["children"].as_array() {
                    for c in children {
                        walk(c, out);
                    }
                }
            }
            if let Some(roots) = json["roots"].as_object() {
                for r in roots.values() {
                    walk(r, &mut bookmarks);
                }
            }
        }
    }
    let mut history = Vec::new();
    if profile.join("History").exists() {
        let db = open(&profile.join("History"))?;
        let mut stmt = db
            .prepare(
                "SELECT url, COALESCE(title, ''), visit_count, last_visit_time FROM urls \
                 WHERE url LIKE 'http%' ORDER BY last_visit_time DESC LIMIT 5000",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                // microseconds since 1601-01-01
                let t: i64 = r.get(3)?;
                let unix = (t / 1_000_000 - 11_644_473_600).max(0) as u64;
                Ok(ImportedVisit { url: r.get(0)?, title: r.get(1)?, visits: r.get::<_, i64>(2)?.max(1) as u32, last_visit: unix })
            })
            .map_err(|e| e.to_string())?;
        history.extend(rows.flatten());
    }
    Ok((bookmarks, history))
}

// ------------------------------------------------------------- passwords

/// Minimal CSV parser (quoted fields, "" escapes, commas and newlines inside quotes).
fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = chars.next() {
        match (c, quoted) {
            ('"', true) if chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            ('"', true) => quoted = false,
            ('"', false) if field.is_empty() => quoted = true,
            (',', false) => row.push(std::mem::take(&mut field)),
            ('\r', false) => {}
            ('\n', false) => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            (c, _) => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

/// (url, username, password) from a browser's password export (Firefox, Chrome, Edge, Brave...).
pub fn read_password_csv(path: &Path) -> Result<Vec<(String, String, String)>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("Nie można odczytać pliku: {e}"))?;
    let rows = parse_csv(&text);
    let header: Vec<String> = rows.first().ok_or("Pusty plik")?.iter().map(|h| h.trim().to_lowercase()).collect();
    let col = |names: &[&str]| header.iter().position(|h| names.contains(&h.as_str()));
    let (Some(u), Some(n), Some(p)) = (col(&["url", "origin", "login_uri", "website"]), col(&["username", "login", "login_username", "user"]), col(&["password", "login_password"])) else {
        return Err("To nie wygląda na plik z hasłami (brak kolumn url / username / password).".into());
    };
    Ok(rows
        .iter()
        .skip(1)
        .filter_map(|r| Some((r.get(u)?.clone(), r.get(n).cloned().unwrap_or_default(), r.get(p)?.clone())))
        .filter(|(url, _, pw)| url.starts_with("http") && !pw.is_empty())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_password_csv() {
        let dir = std::env::temp_dir().join("larp-csv-test");
        let _ = std::fs::create_dir_all(&dir);
        let f = dir.join("p.csv");
        std::fs::write(&f, "name,url,username,password,note\nA,https://a.com/login,jan,\"p,a\"\"ss\",\nB,android://x,u,p,\n").unwrap();
        let r = read_password_csv(&f).unwrap();
        assert_eq!(r, vec![("https://a.com/login".to_string(), "jan".to_string(), "p,a\"ss".to_string())]);
        // Firefox format
        std::fs::write(&f, "\"url\",\"username\",\"password\",\"httpRealm\"\n\"https://b.pl\",\"ola\",\"x1\",\"\"\n").unwrap();
        assert_eq!(read_password_csv(&f).unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }
}

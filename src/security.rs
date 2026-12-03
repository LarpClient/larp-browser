//! Security features:
//! - HTTPS always: http:// addresses are opened as https://. If the site has no
//!   https, Larp shows a warning page; only the user's "Kontynuuj" opens it over
//!   http (remembered for the session).
//! - Larp's own pages (larp://) can't be opened by web pages: only Larp itself,
//!   other larp:// pages and back/forward/reload may navigate to them.
//! - Site permissions (camera, microphone, location...): Larp asks once and
//!   remembers the answer per site; manage them in larp://settings.
//! - Password check: weak, reused, and leaked passwords (Have I Been Pwned,
//!   k-anonymity: only the first 5 characters of the password's SHA-1 hash
//!   leave the computer).

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use wry::WebView;

// ---------------------------------------------------------------- HTTPS

static HTTPS_ONLY: AtomicBool = AtomicBool::new(true);
static HTTP_OK_HOSTS: Mutex<Option<HashSet<String>>> = Mutex::new(None);

pub fn set_https_only(on: bool) {
    HTTPS_ONLY.store(on, Ordering::Relaxed);
}

/// Addresses that stay on http: this computer, home network, test names.
fn is_local(host: &str) -> bool {
    let h = host.split(':').next().unwrap_or(host);
    h == "localhost"
        || h.ends_with(".localhost")
        || h.ends_with(".local")
        || h.ends_with(".test")
        || h.ends_with(".lan")
        || h.ends_with(".home")
        || h.starts_with("127.")
        || h.starts_with("10.")
        || h.starts_with("192.168.")
        || (h.starts_with("172.") && h.split('.').nth(1).and_then(|s| s.parse::<u8>().ok()).is_some_and(|n| (16..=31).contains(&n)))
        || h.starts_with('[')
        || !h.contains('.')
}

/// The https:// version of `url`, if Larp should switch to it.
pub fn https_upgrade(url: &str) -> Option<String> {
    if !HTTPS_ONLY.load(Ordering::Relaxed) {
        return None;
    }
    let rest = url.strip_prefix("http://")?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or("").to_ascii_lowercase();
    if host.is_empty() || is_local(&host) {
        return None;
    }
    if HTTP_OK_HOSTS.lock().ok()?.as_ref().is_some_and(|s| s.contains(&host)) {
        return None;
    }
    Some(format!("https://{rest}"))
}

/// The user chose "Kontynuuj przez HTTP" on the warning page.
pub fn remember_http_only(url: &str) {
    let host = url
        .split("://")
        .nth(1)
        .and_then(|r| r.split(['/', '?', '#']).next())
        .unwrap_or("")
        .to_ascii_lowercase();
    if let Ok(mut s) = HTTP_OK_HOSTS.lock() {
        s.get_or_insert_with(HashSet::new).insert(host);
    }
}

// ---------------------------------------------------------- permissions

#[derive(Serialize, Deserialize, Default)]
struct PermissionStore {
    /// origin -> kind -> allowed
    sites: HashMap<String, HashMap<String, bool>>,
}

static PERMS: Mutex<Option<PermissionStore>> = Mutex::new(None);

fn perms_path() -> std::path::PathBuf {
    crate::settings::data_dir().join("permissions.json")
}

fn with_perms<R>(f: impl FnOnce(&mut PermissionStore) -> R) -> R {
    let mut guard = PERMS.lock().unwrap_or_else(|e| e.into_inner());
    let store = guard.get_or_insert_with(|| {
        std::fs::read_to_string(perms_path())
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    });
    f(store)
}

fn save_perms(store: &PermissionStore) {
    if let Ok(t) = serde_json::to_string_pretty(store) {
        let _ = std::fs::create_dir_all(crate::settings::data_dir());
        let _ = std::fs::write(perms_path(), t);
    }
}

pub fn remembered(origin: &str, kind: &str) -> Option<bool> {
    with_perms(|s| s.sites.get(origin).and_then(|k| k.get(kind)).copied())
}

pub fn remember(origin: &str, kind: &str, allow: bool) {
    with_perms(|s| {
        s.sites.entry(origin.to_string()).or_default().insert(kind.to_string(), allow);
        save_perms(s);
    });
}

pub fn forget(origin: &str, kind: &str) {
    with_perms(|s| {
        if let Some(k) = s.sites.get_mut(origin) {
            k.remove(kind);
            if k.is_empty() {
                s.sites.remove(origin);
            }
        }
        save_perms(s);
    });
}

/// For the settings page: [{origin, kind, label, allow}]
pub fn permission_list() -> Vec<serde_json::Value> {
    with_perms(|s| {
        let mut v: Vec<serde_json::Value> = s
            .sites
            .iter()
            .flat_map(|(o, kinds)| {
                kinds.iter().map(move |(k, a)| serde_json::json!({ "origin": o, "kind": k, "label": kind_label(k), "allow": a }))
            })
            .collect();
        v.sort_by(|a, b| a["origin"].as_str().cmp(&b["origin"].as_str()));
        v
    })
}

pub fn kind_label(kind: &str) -> &'static str {
    match kind {
        "camera" => "Kamera",
        "microphone" => "Mikrofon",
        "geolocation" => "Lokalizacja",
        "notifications" => "Powiadomienia",
        "sensors" => "Czujniki ruchu",
        "clipboard-read" => "Odczyt schowka",
        "downloads" => "Wiele pobrań naraz",
        "files" => "Dostęp do plików",
        "fonts" => "Czcionki na komputerze",
        "midi" => "Urządzenia MIDI",
        "windows" => "Zarządzanie oknami",
        _ => "Inne uprawnienie",
    }
}

/// A page asked for a permission Larp hasn't decided yet.
pub struct PermissionAsk {
    /// tab that asked (filled in by Larp)
    pub tab: u32,
    pub request: u32,
    pub origin: String,
    pub kind: String,
}

pub enum SecurityEvent {
    Ask(PermissionAsk),
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::cell::RefCell;
    use std::sync::atomic::AtomicU32;
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::{
        take_pwstr, NavigationCompletedEventHandler, NavigationStartingEventHandler,
        PermissionRequestedEventHandler,
    };
    use windows::core::{Interface, BOOL, HSTRING, PWSTR};
    use wry::WebViewExtWindows;

    static NEXT: AtomicU32 = AtomicU32::new(1);

    thread_local! {
        /// Waiting permission questions: request -> (args, deferral)
        static PENDING: RefCell<HashMap<u32, (ICoreWebView2PermissionRequestedEventArgs, ICoreWebView2Deferral)>> = RefCell::new(HashMap::new());
        /// navigation id -> the http:// address it was upgraded from
        static UPGRADED: RefCell<HashMap<u64, String>> = RefCell::new(HashMap::new());
        /// https:// address Larp just started (from an upgrade) -> the http:// address
        static STARTED: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
        /// larp:// addresses Larp itself is about to open
        static ALLOWED_INTERNAL: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
    }

    fn norm(u: &str) -> String {
        u.trim_end_matches('/').to_ascii_lowercase()
    }

    /// Larp itself (not a web page) is opening this address.
    pub fn allow_internal(url: &str) {
        if crate::is_internal(url) {
            ALLOWED_INTERNAL.with(|s| s.borrow_mut().insert(norm(url)));
        }
    }

    fn encode(s: &str) -> String {
        s.bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
                _ => format!("%{b:02X}"),
            })
            .collect()
    }

    fn kind_name(k: COREWEBVIEW2_PERMISSION_KIND) -> &'static str {
        match k {
            COREWEBVIEW2_PERMISSION_KIND_CAMERA => "camera",
            COREWEBVIEW2_PERMISSION_KIND_MICROPHONE => "microphone",
            COREWEBVIEW2_PERMISSION_KIND_GEOLOCATION => "geolocation",
            COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS => "notifications",
            COREWEBVIEW2_PERMISSION_KIND_OTHER_SENSORS => "sensors",
            COREWEBVIEW2_PERMISSION_KIND_CLIPBOARD_READ => "clipboard-read",
            COREWEBVIEW2_PERMISSION_KIND_MULTIPLE_AUTOMATIC_DOWNLOADS => "downloads",
            COREWEBVIEW2_PERMISSION_KIND_FILE_READ_WRITE => "files",
            COREWEBVIEW2_PERMISSION_KIND_AUTOPLAY => "autoplay",
            COREWEBVIEW2_PERMISSION_KIND_LOCAL_FONTS => "fonts",
            COREWEBVIEW2_PERMISSION_KIND_MIDI_SYSTEM_EXCLUSIVE_MESSAGES => "midi",
            COREWEBVIEW2_PERMISSION_KIND_WINDOW_MANAGEMENT => "windows",
            _ => "other",
        }
    }

    pub fn install(view: &WebView, report: impl Fn(SecurityEvent) + 'static) {
        let core = view.webview();
        let mut token = 0i64;
        unsafe {
            // Permissions
            let h = PermissionRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut k = COREWEBVIEW2_PERMISSION_KIND::default();
                args.PermissionKind(&mut k)?;
                let kind = kind_name(k);
                if kind == "autoplay" {
                    args.SetState(COREWEBVIEW2_PERMISSION_STATE_ALLOW)?; // let videos play
                    return Ok(());
                }
                let mut u = PWSTR::null();
                args.Uri(&mut u)?;
                let origin = crate::passwords::origin_of(&take_pwstr(u)).unwrap_or_default();
                if let Some(allow) = remembered(&origin, kind) {
                    args.SetState(if allow { COREWEBVIEW2_PERMISSION_STATE_ALLOW } else { COREWEBVIEW2_PERMISSION_STATE_DENY })?;
                    return Ok(());
                }
                // Ask the user (Larp's own question instead of Edge's).
                let deferral = args.GetDeferral()?;
                let request = NEXT.fetch_add(1, Ordering::Relaxed);
                PENDING.with(|p| p.borrow_mut().insert(request, (args, deferral)));
                report(SecurityEvent::Ask(PermissionAsk { tab: 0, request, origin, kind: kind.to_string() }));
                Ok(())
            }));
            let _ = core.add_PermissionRequested(&h, &mut token);

            // Larp pages guard + HTTPS always
            let h = NavigationStartingEventHandler::create(Box::new(|wv, args| {
                let (Some(wv), Some(args)) = (wv, args) else { return Ok(()) };
                let mut u = PWSTR::null();
                args.Uri(&mut u)?;
                let uri = take_pwstr(u);
                if crate::is_internal(&uri) {
                    let mut s = PWSTR::null();
                    wv.Source(&mut s)?;
                    let from = take_pwstr(s);
                    let back_forward_reload = args
                        .cast::<ICoreWebView2NavigationStartingEventArgs3>()
                        .ok()
                        .and_then(|a| {
                            let mut k = COREWEBVIEW2_NAVIGATION_KIND::default();
                            a.NavigationKind(&mut k).ok().map(|_| k)
                        })
                        .is_some_and(|k| k != COREWEBVIEW2_NAVIGATION_KIND_NEW_DOCUMENT);
                    let allowed = ALLOWED_INTERNAL.with(|a| a.borrow_mut().remove(&norm(&uri)));
                    if !(allowed || crate::is_internal(&from) || back_forward_reload) {
                        eprintln!("[larp] blocked: web page {from} tried to open {uri}");
                        args.SetCancel(true)?;
                    }
                    return Ok(());
                }
                if let Some(https) = https_upgrade(&uri) {
                    args.SetCancel(true)?;
                    STARTED.with(|m| m.borrow_mut().insert(https.clone(), uri));
                    wv.Navigate(&HSTRING::from(https.as_str()))?;
                } else if uri.starts_with("https://") {
                    // the navigation we just started: remember its id (matched by address,
                    // so two tabs upgrading at once can't mix up)
                    if let Some(http) = STARTED.with(|m| m.borrow_mut().remove(&uri)) {
                        let mut id = 0u64;
                        args.NavigationId(&mut id)?;
                        UPGRADED.with(|m| m.borrow_mut().insert(id, http));
                    }
                }
                Ok(())
            }));
            let _ = core.add_NavigationStarting(&h, &mut token);
            // Frames: a web page can never show a larp:// page inside an iframe
            // (on top of the pages' frame-ancestors 'none' / X-Frame-Options: DENY).
            let h = NavigationStartingEventHandler::create(Box::new(|wv, args| {
                let (Some(wv), Some(args)) = (wv, args) else { return Ok(()) };
                let mut u = PWSTR::null();
                args.Uri(&mut u)?;
                let uri = take_pwstr(u);
                if crate::is_internal(&uri) {
                    let mut s = PWSTR::null();
                    wv.Source(&mut s)?;
                    let top = take_pwstr(s);
                    eprintln!("[larp] blocked: {top} tried to show {uri} in a frame");
                    args.SetCancel(true)?;
                }
                Ok(())
            }));
            let _ = core.add_FrameNavigationStarting(&h, &mut token);
            let h = NavigationCompletedEventHandler::create(Box::new(|wv, args| {
                let (Some(wv), Some(args)) = (wv, args) else { return Ok(()) };
                let mut id = 0u64;
                args.NavigationId(&mut id)?;
                let Some(http) = UPGRADED.with(|m| m.borrow_mut().remove(&id)) else { return Ok(()) };
                let mut ok = BOOL::default();
                args.IsSuccess(&mut ok)?;
                let mut status = COREWEBVIEW2_WEB_ERROR_STATUS::default();
                let _ = args.WebErrorStatus(&mut status);
                if !ok.as_bool() && status != COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED {
                    // No https: never fall back silently (someone on the network could
                    // force that). Show a warning; the user decides.
                    let warn = format!("http://larp.localhost/http-warning?u={}", encode(&http));
                    allow_internal(&warn);
                    wv.Navigate(&HSTRING::from(warn.as_str()))?;
                }
                Ok(())
            }));
            let _ = core.add_NavigationCompleted(&h, &mut token);
        }
    }

    /// Answers a waiting permission question.
    pub fn answer(request: u32, allow: bool) {
        PENDING.with(|p| {
            if let Some((args, deferral)) = p.borrow_mut().remove(&request) {
                unsafe {
                    let _ = args.SetState(if allow { COREWEBVIEW2_PERMISSION_STATE_ALLOW } else { COREWEBVIEW2_PERMISSION_STATE_DENY });
                    let _ = deferral.Complete();
                }
            }
        });
    }
}

#[cfg(windows)]
pub use win::{allow_internal, answer, install};

#[cfg(not(windows))]
pub fn install(_view: &WebView, _report: impl Fn(SecurityEvent) + 'static) {}
#[cfg(not(windows))]
pub fn answer(_request: u32, _allow: bool) {}
#[cfg(not(windows))]
pub fn allow_internal(_url: &str) {}

// ------------------------------------------------------- password check

#[derive(Serialize)]
pub struct PasswordCheck {
    pub id: u32,
    pub weak: bool,
    pub reused: bool,
    /// Times seen in data leaks (0 = not found, -1 = couldn't check).
    pub leaked: i64,
}

fn is_weak(pw: &str) -> bool {
    const COMMON: &[&str] = &[
        "123456", "123456789", "qwerty", "password", "haslo", "hasło", "12345678", "111111", "1234567890",
        "polska", "zaq12wsx", "qwerty123", "abc123", "iloveyou", "admin", "monika", "marcin", "1q2w3e4r",
    ];
    let lower = pw.to_lowercase();
    let classes = [
        pw.chars().any(|c| c.is_lowercase()),
        pw.chars().any(|c| c.is_uppercase()),
        pw.chars().any(|c| c.is_ascii_digit()),
        pw.chars().any(|c| !c.is_alphanumeric()),
    ]
    .iter()
    .filter(|&&b| b)
    .count();
    let len = pw.chars().count();
    len < 8 || COMMON.iter().any(|c| lower.contains(c)) || (len < 12 && classes < 3) || (classes == 1 && len < 16)
}

/// How many times this password appears in known leaks (HIBP range API).
fn leak_count(pw: &str) -> Result<i64, String> {
    let hash = sha1_smol::Sha1::from(pw.as_bytes()).digest().to_string().to_uppercase();
    let (prefix, suffix) = hash.split_at(5);
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(15)))
        .build()
        .into();
    let body = agent
        .get(&format!("https://api.pwnedpasswords.com/range/{prefix}"))
        .header("Add-Padding", "true")
        .call()
        .map_err(|e| e.to_string())?
        .body_mut()
        .read_to_string()
        .map_err(|e| e.to_string())?;
    Ok(body
        .lines()
        .find_map(|l| {
            let (s, n) = l.trim().split_once(':')?;
            (s == suffix).then(|| n.parse().unwrap_or(1))
        })
        .unwrap_or(0))
}

/// Checks passwords (id, password). Runs on a background thread (network).
pub fn check_passwords(list: &[(u32, String)]) -> Vec<PasswordCheck> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for (_, p) in list {
        *counts.entry(p.as_str()).or_default() += 1;
    }
    let mut cache: HashMap<&str, i64> = HashMap::new();
    list.iter()
        .map(|(id, p)| {
            let leaked = *cache.entry(p.as_str()).or_insert_with(|| leak_count(p).unwrap_or(-1));
            PasswordCheck { id: *id, weak: is_weak(p), reused: counts[p.as_str()] > 1, leaked }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn https_upgrade_rules() {
        set_https_only(true);
        assert_eq!(https_upgrade("http://example.com/a?b").as_deref(), Some("https://example.com/a?b"));
        assert_eq!(https_upgrade("https://example.com/"), None);
        assert_eq!(https_upgrade("http://localhost:3000/"), None);
        assert_eq!(https_upgrade("http://larp.localhost/home"), None);
        assert_eq!(https_upgrade("http://192.168.1.1/"), None);
        assert_eq!(https_upgrade("http://router/"), None);
    }

    #[test]
    fn weak_passwords() {
        assert!(is_weak("abc"));
        assert!(is_weak("qwerty2024!"));
        assert!(is_weak("onlylowercase"));
        assert!(!is_weak("Tr0ub4dor&3-horse"));
        assert!(!is_weak("Zx9#mK2$vL8q"));
    }
}

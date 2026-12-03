// Larp Browser - tabs, shortcuts, adblock, tab sleeping, history and bookmarks.
// One window: a toolbar webview (tabs, address bar, bookmarks bar) on top, and
// one webview per tab below it. Only the active tab's webview is visible.
// Settings (search engine, home page, ...): see settings.rs and larp://settings.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod adblock;
mod downloads;
mod extensions;
mod filters;
mod import;
mod memory;
mod passwords;
mod rng;
mod security;
mod settings;
mod shortcuts;
mod store;
mod system;
mod tabfx;
mod tools;
mod update_msg;
mod updates;

use passwords::Vault;
use settings::{Session, SessionTab, Settings};

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use store::Store;
use tao::{
    dpi::LogicalSize,
    event::{ElementState, Event, StartCause, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    keyboard::ModifiersState,
    window::{Window, WindowBuilder},
};
use wry::{
    dpi::{LogicalPosition, LogicalSize as WryLogicalSize},
    NewWindowResponse, PageLoadEvent, Rect, WebView, WebViewBuilder,
};

#[cfg(windows)]
use wry::WebViewBuilderExtWindows;

/// Bottom of the navigation bar (tab strip 36px + navigation bar 42px).
const NAV_BOTTOM: u32 = 78;
/// Height of the optional bookmarks bar.
const BOOKMARKS_BAR: u32 = 30;
/// Current toolbar height: NAV_BOTTOM, plus BOOKMARKS_BAR when it is shown.
static TOOLBAR_H: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(NAV_BOTTOM + BOOKMARKS_BAR);

fn toolbar_height() -> u32 {
    TOOLBAR_H.load(std::sync::atomic::Ordering::Relaxed)
}

/// Larp's own pages (larp://history, larp://bookmarks). WebView2 serves the
/// custom "larp" protocol under this http address.
const INTERNAL_PREFIX: &str = "http://larp.localhost/";

/// Commands the toolbar never sends (answers that belong to Larp's popup or
/// pages). Defence in depth: if the toolbar ever ran foreign script, it still
/// couldn't confirm these.
const TOOLBAR_DENY: &[&str] = &[
    "pw-pick:", "pw-reveal-ok:", "pwpick-", "ext-confirm", "perm-allow:", "perm-block:", "http-continue:",
    "setting:", "settings-action:", "history-clear", "import-", "make-default", "perm-forget:",
];
/// Commands the popup never sends (only Larp's settings / library pages do).
const POPUP_DENY: &[&str] =
    &["setting:", "settings-action:", "history-clear", "http-continue:", "import-", "make-default", "perm-forget:", "history-delete:"];

/// One-time keys of the larp:// pages opened recently. Each page gets its own
/// key inside its script; messages that change data must start with it, so a
/// script injected into the page (e.g. by an extension) can't simply post them.
static IPC_TOKENS: std::sync::Mutex<std::collections::VecDeque<String>> = std::sync::Mutex::new(std::collections::VecDeque::new());

fn new_ipc_token() -> String {
    let t = rng::token(24);
    if let Ok(mut q) = IPC_TOKENS.lock() {
        q.push_back(t.clone());
        while q.len() > 32 {
            q.pop_front();
        }
    }
    t
}

fn valid_ipc_token(t: &str) -> bool {
    t.len() == 24 && IPC_TOKENS.lock().is_ok_and(|q| q.iter().any(|x| x == t))
}

pub fn is_internal(url: &str) -> bool {
    url.starts_with(INTERNAL_PREFIX)
}

/// What the address bar shows: larp://history instead of the internal http
/// address, and nothing on the home page (so you can just start typing).
fn display_url(url: &str) -> String {
    match url.strip_prefix(INTERNAL_PREFIX) {
        Some(page) if page.trim_end_matches('/') == "home" => String::new(),
        Some(page) => format!("larp://{}", page.trim_end_matches('/')),
        None => url.to_string(),
    }
}

const LIBRARY_HTML: &str = include_str!("library.html");
const HOME_HTML: &str = include_str!("home.html");
const SETTINGS_HTML: &str = include_str!("settings.html");
const TASKS_HTML: &str = include_str!("tasks.html");
const LOGO_PNG: &[u8] = include_bytes!("../assets/logo-white.png");
const LOGO_SMALL_PNG: &[u8] = include_bytes!("../assets/logo-white-64.png");
const WINDOW_ICON_RGBA: &[u8] = include_bytes!("../assets/icon-64.rgba");

/// Builds larp://home: search, most visited sites, blocked-ads counter.
fn home_page(store: &Store, settings: &Settings) -> String {
    let data = serde_json::json!({
        "tiles": store.top_sites(8),
        "search": settings.search_url(),
        "engine": settings.engine_name(),
        "blocked": adblock::blocked_total(),
        "adblock": adblock::enabled(),
        "animations": settings.animations,
    });
    let json = data.to_string().replace("</", "<\\/");
    HOME_HTML.replace("/*DATA*/null", &json)
}

/// Builds larp://settings with the current settings embedded.
fn settings_page(settings: &Settings, vault: &Vault) -> String {
    let engines: Vec<[&str; 2]> = settings::ENGINES.iter().map(|e| [e.0, e.1]).collect();
    let data = serde_json::json!({
        "settings": settings,
        "engines": engines,
        "offer_save": vault.offer_save,
        "rules": filters::rule_count(),
        "permissions": security::permission_list(),
        "importSources": import::sources(),
        "isDefault": system::is_default_browser(),
        "currentVersion": updates::CURRENT,
        "installed": updates::installed_dir().is_some(),
        "version": env!("CARGO_PKG_VERSION"),
        "default_download_dir": downloads::default_folder().to_string_lossy(),
    });
    let json = data.to_string().replace("</", "<\\/");
    SETTINGS_HTML.replace("/*DATA*/null", &json)
}

/// Standard base64, for embedding the logo in the toolbar HTML.
fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Builds larp://history, larp://bookmarks or larp://passwords with the current
/// data embedded. Passwords themselves are not included: the page asks for one
/// at a time when you click "Pokaż" / "Kopiuj".
fn library_page(store: &Store, vault: &Vault, mode: &str) -> String {
    let history: Vec<&store::HistoryEntry> = store.history.iter().rev().collect();
    let data = serde_json::json!({
        "mode": mode,
        "history": history,
        "bookmarks": store.bookmarks,
        "passwords": vault.entries(),
    });
    // "</" inside the JSON would end the <script> tag early.
    let json = data.to_string().replace("</", "<\\/");
    let title = match mode {
        "history" => "Historia",
        "bookmarks" => "Zakładki",
        _ => "Hasła",
    };
    LIBRARY_HTML.replace("/*DATA*/null", &json).replace("__TITLE__", title)
}

/// Warning when a site has no https (instead of silently using http).
fn http_warning_page(query: &str) -> String {
    let raw = query.strip_prefix("u=").unwrap_or("");
    let bytes = raw.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(b) = u8::from_str_radix(&raw[i + 1..i + 3], 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    let url = String::from_utf8_lossy(&out).into_owned();
    if !url.starts_with("http://") {
        return String::from("<h1>Nieprawidłowy adres</h1>");
    }
    let host = tools::host_of(&url);
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    let json = serde_json::to_string(&url).unwrap_or_default().replace("</", "<\\/");
    format!(
        r#"<!doctype html><html lang="pl"><head><meta charset="utf-8"><title>Połączenie nie jest bezpieczne</title>
<style>body{{margin:0;height:100vh;display:flex;align-items:center;justify-content:center;background:#0b0b0d;color:#f1f1f4;font:14px "Segoe UI",sans-serif}}
.c{{max-width:520px;padding:32px}}h1{{font-size:22px;font-weight:600;margin:0 0 12px}}p{{color:#a1a1aa;line-height:1.55}}
b{{color:#fff}}.u{{font-family:Consolas,monospace;font-size:12px;color:#8b8b95;word-break:break-all}}
.btns{{display:flex;gap:10px;margin-top:22px}}button{{height:36px;padding:0 16px;border-radius:10px;border:1px solid #2b2b33;background:transparent;color:#f1f1f4;cursor:pointer;font:inherit}}
button.p{{background:#f1f1f4;color:#0b0b0d;border-color:#f1f1f4;font-weight:600}}</style></head>
<body><div class="c"><h1>⚠ {host} nie obsługuje bezpiecznego połączenia</h1>
<p>Larp próbował otworzyć tę stronę przez <b>HTTPS</b>, ale się nie udało. Przez zwykłe HTTP wszystko, co wyślesz
(hasła, formularze), może zostać podejrzane lub zmienione przez kogoś w tej samej sieci.</p>
<p class="u">{url_esc}</p>
<div class="btns"><button class="p" id="back">Wróć (zalecane)</button><button id="go">Kontynuuj przez HTTP</button></div></div>
<script>
  const send = ((post, key) => (m) => post(key + '|' + m))(window.ipc.postMessage.bind(window.ipc), '__IPC_TOKEN__');
  document.currentScript.remove();
  const url = {json};
  document.getElementById('back').onclick = () => history.length > 2 ? history.go(-2) : send('http-back');
  document.getElementById('go').onclick = () => send('http-continue:' + url);
</script></body></html>"#,
        host = esc(&host),
        url_esc = esc(&url),
    )
}

/// Is the left mouse button held down right now? (A page can ask Larp to start
/// resizing the window; that's only honoured during a real mouse press.)
fn left_button_down() -> bool {
    #[cfg(windows)]
    {
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
        unsafe { (GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000) != 0 }
    }
    #[cfg(not(windows))]
    true
}

/// Opens an address in a view. Larp's own pages may be opened this way only
/// (web pages can't navigate to them).
fn larp_load(v: &WebView, url: &str) -> wry::Result<()> {
    security::allow_internal(url);
    v.load_url(url)
}

/// New tab page: Larp's own home page (larp://home). The start page / home
/// button can be changed in the settings.
const HOME_URL: &str = "http://larp.localhost/home";

/// Sleep time for background tabs from the settings (0 = never). The
/// LARP_SLEEP_SECS environment variable overrides it (for testing).
fn sleep_duration(settings: &Settings) -> Duration {
    if let Some(secs) = std::env::var("LARP_SLEEP_SECS").ok().and_then(|s| s.parse().ok()) {
        return Duration::from_secs(secs);
    }
    match settings.sleep_minutes {
        0 => Duration::MAX,
        m => Duration::from_secs(m as u64 * 60),
    }
}

const TOOLBAR_HTML: &str = include_str!("toolbar.html");
/// The ☰ menu and the "save password?" question, in a small window over the page.
const POPUP_HTML: &str = include_str!("popup.html");
const POPUP_MENU_WIDTH: u32 = 340;
const POPUP_PROMPT_WIDTH: u32 = 390;

/// Injected into every page: focus tracking and ad element hiding.
const PAGE_JS: &str = include_str!("page.js");
const FINGERPRINT_JS: &str = include_str!("fingerprint.js");

enum UserEvent {
    /// Message from a page's script (cosmetic:, classes:, pw-...). `source` is the
    /// page address as WebView2 reports it (the page can't fake it).
    PageMessage { tab: u32, msg: String, source: String },
    /// Full filter lists finished loading
    FiltersReady(usize),
    /// Command from the toolbar or a shortcut (back, newtab, select:<id>, nav:<text>, ...)
    Command(String),
    /// A page asked to open a new window (target=_blank, window.open) -> open as a tab
    /// A page asked for a new window (link with target, window.open, middle click).
    OpenFromPage { tab: u32, url: String },
    /// Tab started / finished loading a URL
    PageLoad { tab: u32, url: String, finished: bool },
    /// Tab's page title changed
    TitleChanged { tab: u32, title: String },
    /// Adblock blocked a request in this tab
    Blocked { tab: u32 },
    /// A download started / progressed / finished
    Download(downloads::Event),
    /// JavaScript to run in the active tab (answers for larp://settings)
    ToActive(String),
    /// An extension finished downloading from the Chrome Web Store (folder or error)
    /// `tab`: the store page that asked (gets the answer), None = the settings page.
    ExtensionDownloaded { result: Result<std::path::PathBuf, String>, tab: Option<u32> },
    /// JavaScript to run in one tab
    ToTab(u32, String),
    /// Favicon / sound / address change in a tab
    TabFx(u32, tabfx::TabFx),
    /// Hover-preview picture of a tab (data: URL)
    Preview(u32, String),
    /// Open the picture-in-picture window with this address
    OpenPip(String),
    /// Permission question from a page
    Security(u32, security::SecurityEvent),
    /// A link from another Larp launch (empty = just show the window)
    External(String),
    /// JavaScript memory of a tab (MB)
    TabHeap(u32, f64),
    /// Result of an update check (`manual` = asked from the settings page)
    UpdateChecked { result: Result<Option<updates::Update>, String>, manual: bool },
}

struct Tab {
    id: u32,
    /// None while the tab is asleep.
    view: Option<WebView>,
    title: String,
    url: String,
    loading: bool,
    /// Requests blocked on the current page.
    blocked: u32,
    /// When this tab was last the active one.
    last_active: Instant,
    /// Element-hiding exceptions for the current page (from the filter lists).
    cosmetic_exceptions: HashSet<String>,
    /// Has a real page finished loading in this tab? (A tab opened only for a
    /// download never loads one, and is closed when the download starts.)
    loaded_page: bool,
    /// Frozen by WebView2 to save memory (hidden for a while); resumed when shown.
    suspended: bool,
    /// Page icon address (shown on the tab).
    favicon: String,
    /// Playing sound right now / muted by the user.
    audible: bool,
    muted: bool,
    /// Pinned tabs sit first, small, with only their icon.
    pinned: bool,
    /// Tab group id (see Browser::groups).
    group: Option<u32>,
    /// Private tab: no history, no saved passwords, own cookies, forgotten on close.
    private: bool,
    /// Small picture of the page for the hover preview (data: URL).
    preview: Option<String>,
    /// The page has an article (reader mode available).
    reader_ok: bool,
    /// Current zoom (1.0 = 100%).
    zoom: f64,
    /// JavaScript memory of the page in MB (task manager).
    js_heap_mb: f64,
}

impl Tab {
    fn new(id: u32, url: &str, title: &str, view: Option<WebView>) -> Tab {
        Tab {
            id,
            loading: view.is_some(),
            view,
            title: title.to_string(),
            url: url.to_string(),
            blocked: 0,
            last_active: Instant::now(),
            cosmetic_exceptions: HashSet::new(),
            loaded_page: false,
            suspended: false,
            favicon: String::new(),
            audible: false,
            muted: false,
            pinned: false,
            group: None,
            private: false,
            preview: None,
            reader_ok: false,
            zoom: 1.0,
            js_heap_mb: 0.0,
        }
    }
}

/// A named, coloured group of tabs.
#[derive(serde::Serialize, serde::Deserialize, Clone)]
struct TabGroup {
    id: u32,
    name: String,
    color: String,
    collapsed: bool,
}

/// Colours for new tab groups (cycled).
const GROUP_COLORS: &[&str] = &["#8ab4f8", "#81c995", "#fdd663", "#f28b82", "#c58af9", "#78d9ec", "#fcad70", "#ff8bcb"];

/// A sent login form (see password_message).
struct LoginCandidate {
    tab: u32,
    origin: String,
    user: String,
    pass: String,
    /// Page address when the form was sent.
    url: String,
    at: Instant,
}

struct Browser {
    window: Window,
    toolbar: WebView,
    tabs: Vec<Tab>,
    active: usize,
    next_id: u32,
    proxy: EventLoopProxy<UserEvent>,
    /// Was the address bar the last thing with keyboard focus?
    url_focused: bool,
    /// Modifier keys held, for shortcuts pressed while the outer window has focus.
    modifiers: ModifiersState,
    sleep_after: Duration,
    /// Toolbar needs a redraw (batched, so a burst of blocked requests = one redraw).
    dirty: bool,
    /// Number of rules in the full filter lists (0 while loading).
    filter_rules: usize,
    /// History and bookmarks (shared with the larp:// page server).
    store: Arc<Mutex<Store>>,
    /// Extra toolbar height while the address-bar suggestions are open.
    dropdown_height: u32,
    /// Downloads of this session, oldest first.
    downloads: Vec<downloads::Download>,
    /// Webviews of closed tabs that still have downloads running (closing the
    /// webview would cancel them). Dropped once their downloads end.
    parked: Vec<(u32, WebView)>,
    /// Saved passwords (shared with the larp:// page server).
    vault: Arc<Mutex<Vault>>,
    /// Login waiting for "save password?" (origin, username, password).
    pending_login: Option<(String, String, String)>,
    /// A sent login form, waiting for the page to move on before asking "save?".
    login_candidate: Option<LoginCandidate>,
    /// Counter to tell apart "close the account list" timers.
    pwpick_seq: u64,
    /// One-time tokens: area screenshot started by Larp, picture-in-picture asked by Larp.
    shot_token: Option<(u32, String)>,
    pip_token: Option<(u32, String)>,
    /// Extension downloaded and checked, waiting for the user's "Dodaj" (folder, store tab).
    /// (ext-confirm is accepted only from the popup.)
    pending_ext: Option<(std::path::PathBuf, Option<u32>)>,
    /// The ☰ menu / password question window.
    /// Created on first use and released after a minute unused (saves a process).
    popup: Option<WebView>,
    /// Window is minimized (the active tab then uses the low-memory mode too).
    minimized: bool,
    /// What the popup shows right now: None (hidden), "menu" or "prompt".
    popup_mode: Option<&'static str>,
    popup_height: u32,
    /// When the popup last closed (a click on ☰ that closed it must not reopen it).
    popup_closed_at: Instant,
    /// Where the popup is anchored (tab menu, preview), None = top right.
    popup_anchor: Option<(u32, u32)>,
    /// Tab groups.
    groups: Vec<TabGroup>,
    next_group_id: u32,
    /// Recently closed tabs (url, title, index) for Ctrl+Shift+T, newest last.
    closed_tabs: Vec<(String, String, usize)>,
    /// Last text searched with Ctrl+F.
    last_find: String,
    /// Picture-in-picture window (always on top) and its webview.
    pip: Option<(Window, WebView)>,
    /// A newer Larp found by the update check.
    available_update: Option<updates::Update>,
    /// Password CSV just imported (offered for deletion: it holds plain-text passwords).
    last_csv: Option<std::path::PathBuf>,
    /// Permission questions waiting for an answer (first one is shown).
    pending_perms: std::collections::VecDeque<security::PermissionAsk>,
    /// User settings (shared with the larp:// page server).
    settings: Arc<Mutex<Settings>>,
}

/// Turns what the user typed into a URL: full address, bare domain, or a search.
fn to_url(input: &str, search_url: &str) -> String {
    let s = input.trim();
    if let Some(page) = s.strip_prefix("larp://") {
        format!("{INTERNAL_PREFIX}{page}")
    } else if s.starts_with("http://") || s.starts_with("https://") || s.starts_with("about:") {
        s.to_string()
    } else if s.starts_with("localhost") || (s.contains('.') && !s.contains(' ')) {
        format!("https://{s}")
    } else {
        let q: String = s
            .bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    (b as char).to_string()
                }
                b' ' => "+".to_string(),
                _ => format!("%{b:02X}"),
            })
            .collect();
        format!("{search_url}{q}")
    }
}

/// Encodes a string as a JSON/JS string literal.
fn js_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Toolbar area; `extra` is added while the suggestion dropdown is open (it
/// then overlaps the top of the page).
fn toolbar_rect(w: u32, extra: u32) -> Rect {
    Rect {
        position: LogicalPosition::new(0, 0).into(),
        size: WryLogicalSize::new(w, toolbar_height() + extra).into(),
    }
}

/// Puts a webview above its siblings, so the toolbar's dropdown covers the page.
#[cfg(windows)]
/// Rounded window corners on Windows 11 (the window has no system frame).
#[cfg(windows)]
fn round_corners(window: &Window) {
    use tao::platform::windows::WindowExtWindows;
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND};
    unsafe {
        let hwnd = windows::Win32::Foundation::HWND(window.hwnd() as _);
        let pref = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &pref as *const _ as _,
            std::mem::size_of_val(&pref) as u32,
        );
    }
}

#[cfg(not(windows))]
fn round_corners(_window: &Window) {}

/// Browser extensions on. Every webview needs the same setting, because they
/// all share one WebView2 environment (a mismatch makes creating it fail).
#[cfg(windows)]
fn extensions_on(builder: WebViewBuilder<'_>) -> WebViewBuilder<'_> {
    builder.with_browser_extensions_enabled(true)
}

#[cfg(not(windows))]
fn extensions_on(builder: WebViewBuilder<'_>) -> WebViewBuilder<'_> {
    builder
}

/// Windows "choose folder" dialog.
#[cfg(windows)]
fn pick_folder(window: &Window, title: &str) -> Option<std::path::PathBuf> {
    use tao::platform::windows::WindowExtWindows;
    use windows::core::HSTRING;
    use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::{FileOpenDialog, IFileOpenDialog, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, SIGDN_FILESYSPATH};
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().ok()?;
        dialog.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
        let _ = dialog.SetTitle(&HSTRING::from(title));
        dialog.Show(Some(windows::Win32::Foundation::HWND(window.hwnd() as _))).ok()?;
        let p = dialog.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as _));
        s.map(std::path::PathBuf::from)
    }
}

#[cfg(not(windows))]
fn pick_folder(_window: &Window, _title: &str) -> Option<std::path::PathBuf> {
    None
}

/// Windows "open file" dialog for a .csv file.
#[cfg(windows)]
fn pick_csv(window: &Window, title: &str) -> Option<std::path::PathBuf> {
    use tao::platform::windows::WindowExtWindows;
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH};
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let (name, spec) = (HSTRING::from("Plik z hasłami (*.csv)"), HSTRING::from("*.csv"));
        let filters = [COMDLG_FILTERSPEC { pszName: PCWSTR(name.as_ptr()), pszSpec: PCWSTR(spec.as_ptr()) }];
        let _ = dialog.SetFileTypes(&filters);
        let _ = dialog.SetTitle(&HSTRING::from(title));
        dialog.Show(Some(windows::Win32::Foundation::HWND(window.hwnd() as _))).ok()?;
        let p = dialog.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as _));
        s.map(std::path::PathBuf::from)
    }
}

#[cfg(not(windows))]
fn pick_csv(_window: &Window, _title: &str) -> Option<std::path::PathBuf> {
    None
}

/// Video id of a YouTube page (watch?v=, youtu.be/, shorts/).
fn youtube_id(url: &str) -> Option<String> {
    let host = tools::host_of(url);
    let id = if host.ends_with("youtube.com") {
        url.split(['?', '&'])
            .find_map(|p| p.strip_prefix("v="))
            .or_else(|| url.split("/shorts/").nth(1))
            .map(|s| s.split(['&', '?', '/', '#']).next().unwrap_or(""))
    } else if host == "youtu.be" {
        url.split("youtu.be/").nth(1).map(|s| s.split(['?', '&', '/', '#']).next().unwrap_or(""))
    } else {
        None
    }?;
    (id.len() >= 6 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')).then(|| id.to_string())
}

/// "n", "se", ... (from the edge the mouse grabbed) -> resize direction.
fn resize_direction(d: &str) -> Option<tao::window::ResizeDirection> {
    use tao::window::ResizeDirection::*;
    Some(match d {
        "n" => North,
        "s" => South,
        "e" => East,
        "w" => West,
        "ne" => NorthEast,
        "nw" => NorthWest,
        "se" => SouthEast,
        "sw" => SouthWest,
        _ => return None,
    })
}

fn bring_to_front(view: &WebView) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_TOP, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    };
    use wry::WebViewExtWindows;
    unsafe {
        let mut hwnd = HWND::default();
        if view.controller().ParentWindow(&mut hwnd).is_ok() {
            let _ = SetWindowPos(hwnd, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
}

#[cfg(not(windows))]
fn bring_to_front(_view: &WebView) {}

/// Deletes cookies, cache and site storage of all sites; `done(ok)` runs when finished.
#[cfg(windows)]
fn clear_site_data(view: &WebView, done: impl FnOnce(bool) + 'static) {
    use webview2_com::ClearBrowsingDataCompletedHandler;
    use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2Profile2, ICoreWebView2_13};
    use windows::core::Interface;
    use wry::WebViewExtWindows;
    let result: windows::core::Result<()> = unsafe {
        (|| {
            let profile = view.webview().cast::<ICoreWebView2_13>()?.Profile()?.cast::<ICoreWebView2Profile2>()?;
            let handler = ClearBrowsingDataCompletedHandler::create(Box::new(move |hr| {
                done(hr.is_ok());
                Ok(())
            }));
            profile.ClearBrowsingDataAll(&handler)
        })()
    };
    if let Err(e) = result {
        eprintln!("[larp] clearing site data failed: {e}");
    }
}

#[cfg(not(windows))]
fn clear_site_data(_view: &WebView, done: impl FnOnce(bool) + 'static) {
    done(false);
}

fn content_rect(w: u32, h: u32) -> Rect {
    Rect {
        position: LogicalPosition::new(0, toolbar_height()).into(),
        size: WryLogicalSize::new(w, h.saturating_sub(toolbar_height())).into(),
    }
}

/// True if the page in this webview is currently playing sound (music, video).
#[cfg(windows)]
fn playing_audio(view: &WebView) -> bool {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_8;
    use windows::core::{Interface, BOOL};
    use wry::WebViewExtWindows;
    unsafe {
        let Ok(core) = view.webview().cast::<ICoreWebView2_8>() else { return false };
        let mut playing = BOOL::default();
        core.IsDocumentPlayingAudio(&mut playing).is_ok() && playing.as_bool()
    }
}

#[cfg(not(windows))]
fn playing_audio(_view: &WebView) -> bool {
    false
}

impl Browser {
    fn logical_size(&self) -> (u32, u32) {
        let s = self.window.inner_size().to_logical::<u32>(self.window.scale_factor());
        (s.width, s.height)
    }

    fn active_tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    fn active_view(&self) -> Option<&WebView> {
        self.active_tab().and_then(|t| t.view.as_ref())
    }

    /// Builds the webview for a tab (new tab, or waking a sleeping one).
    fn create_view(&self, id: u32, url: &str, focus_page: bool, private: bool) -> wry::Result<WebView> {
        let (w, h) = self.logical_size();
        let p_ipc = self.proxy.clone();
        let p_new = self.proxy.clone();
        let p_load = self.proxy.clone();
        let p_title = self.proxy.clone();
        let p_keys = self.proxy.clone();
        let p_block = self.proxy.clone();
        let store = self.store.clone();
        let vault = self.vault.clone();
        let user_settings = self.settings.clone();

        security::allow_internal(url);
        // Fingerprinting protection (setting): one more script before the page's own.
        let init_js = if self.settings.lock().is_ok_and(|s| s.fingerprint_protect) {
            static SEED: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
            let seed = SEED.get_or_init(|| rng::bytes(4).iter().fold(0u32, |a, b| a << 8 | *b as u32));
            format!("{PAGE_JS}
{}", FINGERPRINT_JS.replace("__FP_SEED__", &seed.to_string()))
        } else {
            PAGE_JS.to_string()
        };
        let view = extensions_on(WebViewBuilder::new())
            .with_bounds(content_rect(w, h))
            .with_url(url)
            .with_focused(focus_page)
            .with_incognito(private)
            .with_initialization_script(&init_js)
            // Larp's own pages: larp://history, larp://bookmarks
            .with_custom_protocol("larp".into(), move |_id, req| {
                let page = req.uri().path().trim_matches('/').to_string();
                // A fresh nonce per page: only Larp's own <script> tags run, even if
                // some text from a web page (a title, an address) ended up in the HTML.
                let nonce = rng::token(24);
                let csp = format!(
                    "default-src 'none'; script-src 'nonce-{nonce}'; style-src 'unsafe-inline'; img-src * data: blob:; \
                     font-src data:; media-src 'none'; connect-src 'none'; frame-src 'none'; object-src 'none'; \
                     frame-ancestors 'none'; base-uri 'none'; form-action 'self'"
                );
                let respond = |mime: &str, body: Cow<'static, [u8]>| {
                    wry::http::Response::builder()
                        .header("Content-Type", mime)
                        .header("Content-Security-Policy", csp.as_str())
                        .header("X-Frame-Options", "DENY")
                        .header("X-Content-Type-Options", "nosniff")
                        .header("Referrer-Policy", "no-referrer")
                        .header("Cross-Origin-Opener-Policy", "same-origin")
                        .header("Cache-Control", "no-store")
                        .body(body)
                        .unwrap()
                };
                if page == "logo.png" {
                    return respond("image/png", Cow::Borrowed(LOGO_PNG));
                }
                let Ok(cfg) = user_settings.lock().map(|s| s.clone()) else {
                    return respond("text/plain", Cow::Borrowed(b"error"));
                };
                let html = match (page.as_str(), store.lock(), vault.lock()) {
                    ("home" | "", Ok(s), _) => home_page(&s, &cfg),
                    ("settings", _, Ok(v)) => settings_page(&cfg, &v),
                    ("tasks", _, _) => TASKS_HTML.to_string(),
                    ("history" | "bookmarks" | "passwords", Ok(s), Ok(v)) => library_page(&s, &v, &page),
                    ("http-warning", _, _) => http_warning_page(req.uri().query().unwrap_or("")),
                    _ => String::from("<h1>Nie ma takiej strony</h1>"),
                };
                let html = html
                    .replace("<script>", &format!("<script nonce=\"{nonce}\">"))
                    .replace("__IPC_TOKEN__", &new_ipc_token());
                respond("text/html; charset=utf-8", Cow::Owned(html.into_bytes()))
            })
            .with_ipc_handler(move |req| {
                // Pages can post anything to window.ipc, so accept only known messages.
                let raw = req.body();
                let on_larp_page = req.uri().to_string().starts_with(INTERNAL_PREFIX);
                // Larp's own page scripts put their page key first ("<key>|message").
                let (from_larp_page, msg): (bool, String) = match raw.split_once('|') {
                    Some((t, rest)) if on_larp_page && valid_ipc_token(t) => (true, rest.to_string()),
                    _ => (false, raw.clone()),
                };
                // Without the key a message from a larp:// page counts as an ordinary page's.
                let source_of = |u: String| if on_larp_page && !from_larp_page { format!("untrusted:{u}") } else { u };
                if msg.starts_with("resize:") && msg.len() <= 9 {
                    // mouse grabbed the window edge over the page
                    let _ = p_ipc.send_event(UserEvent::Command(msg.clone()));
                } else if msg == "pagefocus" {
                    let _ = p_ipc.send_event(UserEvent::Command("pagefocus".into()));
                } else if (msg.starts_with("cosmetic:")
                    || msg.starts_with("classes:")
                    || msg.starts_with("pw-")
                    || msg.starts_with("ext-store-install")
                    || msg.starts_with("find-result:")
                    || msg == "reader-available"
                    || msg.starts_with("shot-area:")
                    || msg.starts_with("pip-info:"))
                    && msg.len() < 2_000_000
                {
                    // Password messages are checked against `source` (the real page
                    // address), so a page can only get logins saved for itself.
                    let _ = p_ipc.send_event(UserEvent::PageMessage {
                        tab: id,
                        msg: msg.clone(),
                        source: source_of(req.uri().to_string()),
                    });
                } else if from_larp_page
                    && (msg.starts_with("history-delete:")
                        || msg.starts_with("bookmark-delete:")
                        || msg.starts_with("setting:")
                        || msg.starts_with("settings-action:")
                        || (msg.starts_with("ext-") && msg != "ext-confirm" && msg != "ext-cancel")
                        || msg.starts_with("http-continue:")
                        || msg == "http-back"
                        || msg.starts_with("perm-forget:")
                        || msg.starts_with("import-")
                        || msg == "make-default"
                        || msg == "tasks-refresh"
                        || msg.starts_with("task-")
                        || msg.starts_with("update-")
                        || msg == "mem-usage"
                        || msg == "free-memory"
                        || msg == "history-clear")
                {
                    // Only Larp's own pages may change saved data or settings.
                    let _ = p_ipc.send_event(UserEvent::Command(msg.clone()));
                }
            })
            .with_new_window_req_handler(move |url, _features| {
                let _ = p_new.send_event(UserEvent::OpenFromPage { tab: id, url });
                NewWindowResponse::Deny
            })
            .with_on_page_load_handler(move |ev, url| {
                let finished = matches!(ev, PageLoadEvent::Finished);
                let _ = p_load.send_event(UserEvent::PageLoad { tab: id, url, finished });
            })
            .with_document_title_changed_handler(move |title| {
                let _ = p_title.send_event(UserEvent::TitleChanged { tab: id, title });
            })
            .build_as_child(&self.window)?;

        shortcuts::install(&view, move |cmd| {
            let _ = p_keys.send_event(UserEvent::Command(cmd));
        });
        adblock::install(&view, move || {
            let _ = p_block.send_event(UserEvent::Blocked { tab: id });
        });
        let p_dl = self.proxy.clone();
        downloads::install(&view, id, move |e| {
            let _ = p_dl.send_event(UserEvent::Download(e));
        });
        let p_fx = self.proxy.clone();
        tabfx::install(&view, move |fx| {
            let _ = p_fx.send_event(UserEvent::TabFx(id, fx));
        });
        let p_sec = self.proxy.clone();
        security::install(&view, move |e| {
            let _ = p_sec.send_event(UserEvent::Security(id, e));
        });
        Ok(view)
    }

    /// Creates a new tab and makes it active.
    fn new_tab(&mut self, url: &str, focus_page: bool) -> wry::Result<()> {
        self.new_tab_ext(url, focus_page, false)
    }

    /// New tab; `private` = no history, no saved passwords, own cookies.
    fn new_tab_ext(&mut self, url: &str, focus_page: bool, private: bool) -> wry::Result<()> {
        let id = self.next_id;
        self.next_id += 1;
        let view = self.create_view(id, url, focus_page, private)?;
        if self.tabs.is_empty() {
            adblock::set_tracking_prevention(&view, adblock::enabled());
        }

        self.leave_active_tab();
        let mut tab = Tab::new(id, url, "", Some(view));
        tab.private = private;
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
        self.render();
        Ok(())
    }

    /// Hides the active tab and stamps when it stopped being used.
    fn leave_active_tab(&mut self) {
        if let Some(old) = self.tabs.get_mut(self.active) {
            old.last_active = Instant::now();
            if let Some(v) = &old.view {
                // Picture for the hover preview, taken while the page is still shown.
                let (p, id) = (self.proxy.clone(), old.id);
                tabfx::capture_preview(v, move |img| {
                    if let Some(img) = img {
                        let _ = p.send_event(UserEvent::Preview(id, img));
                    }
                });
                let _ = v.set_visible(false);
                memory::set_low_memory(v, true); // hidden: keep less in RAM
            }
        }
    }

    /// Shows the tab at `index`, waking it up first if it is asleep.
    fn show_tab(&mut self, index: usize) {
        if self.tabs[index].view.is_none() {
            let (id, url, private) = (self.tabs[index].id, self.tabs[index].url.clone(), self.tabs[index].private);
            match self.create_view(id, &url, true, private) {
                Ok(v) => {
                    let tab = &mut self.tabs[index];
                    tab.view = Some(v);
                    tab.loading = true;
                    tab.blocked = 0;
                    tab.suspended = false;
                }
                Err(e) => eprintln!("[larp] could not wake tab: {e}"),
            }
        }
        let tab = &mut self.tabs[index];
        tab.last_active = Instant::now();
        if let Some(v) = &tab.view {
            if tab.suspended {
                memory::resume(v);
                tab.suspended = false;
            }
            memory::set_low_memory(v, false);
            let _ = v.set_visible(true);
            let _ = v.focus();
        }
    }

    fn select(&mut self, index: usize) {
        if index >= self.tabs.len() || index == self.active {
            return;
        }
        self.leave_active_tab();
        self.active = index;
        self.url_focused = false;
        self.show_tab(index);
        self.render();
    }

    fn select_id(&mut self, id: u32) {
        if let Some(i) = self.tabs.iter().position(|t| t.id == id) {
            self.select(i);
        }
    }

    /// Closes a tab. Returns false when it was the last one (window should close).
    fn close(&mut self, id: u32) -> bool {
        let Some(index) = self.tabs.iter().position(|t| t.id == id) else {
            return true;
        };
        if self.tabs.len() == 1 {
            return false;
        }
        let was_active = index == self.active;
        let mut tab = self.tabs.remove(index);
        // Questions from this tab can't be answered any more: deny them (and
        // release WebView2's waiting request).
        let showing = (self.popup_mode == Some("permission")).then(|| self.pending_perms.front().map(|a| a.request)).flatten();
        let mut closed_shown = false;
        self.pending_perms.retain(|a| {
            if a.tab == id {
                security::answer(a.request, false);
                closed_shown |= Some(a.request) == showing;
                false
            } else {
                true
            }
        });
        if closed_shown {
            self.close_popup();
            self.show_next_permission();
        }
        // Remember it for Ctrl+Shift+T (private tabs are forgotten).
        if !tab.private && tab.url.starts_with("http") {
            self.closed_tabs.push((tab.url.clone(), tab.title.clone(), index));
            if self.closed_tabs.len() > 25 {
                self.closed_tabs.remove(0);
            }
        }
        // Dropping the WebView destroys it and frees its memory - unless a
        // download is still running in it, then keep it hidden until it ends.
        if let Some(view) = tab.view.take() {
            if self.has_active_download(tab.id) {
                let _ = view.set_visible(false);
                self.parked.push((tab.id, view));
            }
        }

        if index < self.active || (was_active && self.active >= self.tabs.len()) {
            self.active -= 1;
        }
        if was_active {
            self.show_tab(self.active);
        }
        self.render();
        true
    }

    // ---- Task manager ----

    /// Sends tabs + processes with their memory to larp://tasks, and asks each
    /// awake tab for its JavaScript memory (shown on the next refresh).
    fn tasks_refresh(&self) {
        for t in &self.tabs {
            if let (Some(v), false) = (&t.view, t.suspended) {
                let (p, id) = (self.proxy.clone(), t.id);
                tabfx::cdp(v, "Runtime.getHeapUsage", "{}", move |r| {
                    let used = r
                        .ok()
                        .and_then(|j| serde_json::from_str::<serde_json::Value>(&j).ok())
                        .and_then(|v| v["usedSize"].as_f64())
                        .unwrap_or(0.0);
                    let _ = p.send_event(UserEvent::TabHeap(id, used / 1_048_576.0));
                });
            }
        }
        let tabs: Vec<serde_json::Value> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let state = if i == self.active {
                    "active"
                } else if t.view.is_none() {
                    "sleep"
                } else if t.suspended {
                    "frozen"
                } else {
                    "bg"
                };
                serde_json::json!({
                    "id": t.id,
                    "title": if t.title.is_empty() { display_url(&t.url) } else { t.title.clone() },
                    "url": display_url(&t.url),
                    "favicon": t.favicon,
                    "state": state,
                    "heap": if t.view.is_some() { t.js_heap_mb } else { 0.0 },
                    "private": t.private,
                })
            })
            .collect();
        let me = std::process::id();
        let mut procs = memory::process_list();
        procs.sort_by(|a, b| b.mb.cmp(&a.mb));
        let total: u64 = procs.iter().map(|p| p.mb).sum();
        let procs: Vec<serde_json::Value> = procs
            .iter()
            .map(|p| {
                let label = if p.pid == me { "Larp (interfejs)".to_string() } else { format!("Silnik stron ({})", p.name) };
                serde_json::json!({ "pid": p.pid, "label": label, "mb": p.mb })
            })
            .collect();
        let data = serde_json::json!({ "tabs": tabs, "procs": procs, "total": total });
        self.to_active(&format!("window.__tasks && window.__tasks({data})"));
    }

    // ---- Updates ----

    /// Checks the update address in the background (`manual` = from the settings page).
    fn check_updates(&self, manual: bool) {
        let url = self.settings.lock().map(|s| s.update_url.clone()).unwrap_or_default();
        if url.is_empty() {
            if manual {
                self.to_active("window.__updateMsg && window.__updateMsg(false, 'Najpierw wpisz adres aktualizacji')");
            }
            return;
        }
        if let Ok(mut s) = self.settings.lock() {
            s.last_update_check = passwords::now();
            s.save();
        }
        let p = self.proxy.clone();
        std::thread::spawn(move || {
            let result = updates::check(&url);
            let _ = p.send_event(UserEvent::UpdateChecked { result, manual });
        });
    }

    // ---- Site permissions ----

    /// Shows the first waiting permission question (if no other popup is open).
    fn show_next_permission(&mut self) {
        if self.popup_mode.is_some() {
            return;
        }
        let Some(ask) = self.pending_perms.front() else { return };
        let private = self.tabs.iter().find(|t| t.id == ask.tab).is_some_and(|t| t.private);
        let data = serde_json::json!({
            "request": ask.request,
            "origin": ask.origin,
            "kind": ask.kind,
            "label": security::kind_label(&ask.kind),
            "private": private,
        });
        self.open_popup("permission", &format!("window.showPermission({data})"));
    }

    fn answer_permission(&mut self, request: u32, allow: bool, remember: bool) {
        if let Some(pos) = self.pending_perms.iter().position(|a| a.request == request) {
            let ask = self.pending_perms.remove(pos).unwrap();
            security::answer(request, allow);
            // decisions made in a private tab are never saved
            let private = self.tabs.iter().find(|t| t.id == ask.tab).is_some_and(|t| t.private);
            if remember && !private && !ask.origin.is_empty() {
                security::remember(&ask.origin, &ask.kind, allow);
            }
        }
    }

    // ---- Page tools: find, zoom, screenshots, translate, reader, dark, PiP ----

    fn view_of(&self, tab: u32) -> Option<&WebView> {
        self.tabs.iter().find(|t| t.id == tab).and_then(|t| t.view.as_ref())
    }

    fn toast(&self, tab: u32, msg: &str, ok: bool) {
        if let Some(v) = self.view_of(tab) {
            let _ = v.evaluate_script(&format!("window.__larpToast && window.__larpToast({}, {ok})", js_str(msg)));
        }
    }

    /// Messages from page.js for the page tools.
    fn page_tool_message(&mut self, tab: u32, msg: &str) {
        if let Some(rest) = msg.strip_prefix("find-result:") {
            if let (Some("find"), Some(p)) = (self.popup_mode, &self.popup) {
                let (i, n) = rest.split_once(':').unwrap_or(("0", "0"));
                let (i, n) = (i.parse::<u32>().unwrap_or(0), n.parse::<u32>().unwrap_or(0));
                let _ = p.evaluate_script(&format!("window.findResult({i}, {n})"));
            }
        } else if msg == "reader-available" {
            if let Some(t) = self.tabs.iter_mut().find(|t| t.id == tab) {
                t.reader_ok = true;
                self.dirty = true;
            }
        } else if let Some(rest) = msg.strip_prefix("shot-area:") {
            let Some((tok, rect)) = rest.split_once(':') else { return };
            match self.shot_token.take() {
                Some((t, ref good)) if t == tab && good == tok => {}
                _ => {
                    eprintln!("[larp] screenshot request without the user's action ignored");
                    return;
                }
            }
            let v: Vec<f64> = rect.split(',').filter_map(|s| s.parse().ok()).collect();
            if v.len() == 4 {
                self.screenshot(tab, Some([v[0], v[1], v[2], v[3]]), false);
            }
        } else if let Some(rest) = msg.strip_prefix("pip-info:") {
            let Some((tok, json)) = rest.split_once(':') else { return };
            match self.pip_token.take() {
                Some((t, ref good)) if t == tab && good == tok => {}
                _ => {
                    eprintln!("[larp] picture-in-picture request without the user's action ignored");
                    return;
                }
            }
            let v: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
            let url = v["url"].as_str().unwrap_or("");
            let time = v["time"].as_u64().unwrap_or(0);
            match youtube_id(url) {
                Some(id) => {
                    let embed = format!("https://www.youtube.com/embed/{id}?autoplay=1&start={time}");
                    let _ = self.proxy.send_event(UserEvent::OpenPip(embed));
                }
                None => self.toast(tab, "Obraz w obrazie działa tu tylko dla filmów z YouTube", false),
            }
        }
    }

    fn set_zoom(&mut self, z: f64) {
        let Some(t) = self.tabs.get_mut(self.active) else { return };
        let z = z.clamp(0.25, 5.0);
        t.zoom = z;
        if let Some(v) = &t.view {
            let _ = v.zoom(z);
        }
        let host = tools::host_of(&t.url);
        if !host.is_empty() && !t.private {
            if let Ok(mut s) = self.settings.lock() {
                if (z - 1.0).abs() < 0.001 {
                    s.zoom.remove(&host);
                } else {
                    s.zoom.insert(host, z);
                }
                s.save();
            }
        }
        self.render();
    }

    /// When a tab opens a page: its site's zoom and forced dark mode.
    fn apply_site_settings(&mut self, tab: u32) {
        let Some(i) = self.tab_index(tab) else { return };
        let host = tools::host_of(&self.tabs[i].url);
        let (zoom, dark) = match self.settings.lock() {
            Ok(s) => (
                s.zoom.get(&host).copied().unwrap_or(1.0),
                s.dark_pages == "force" && !s.dark_exceptions.contains(&host) && !is_internal(&self.tabs[i].url),
            ),
            Err(_) => (1.0, false),
        };
        let t = &mut self.tabs[i];
        if let Some(v) = &t.view {
            if (t.zoom - zoom).abs() > 0.001 {
                let _ = v.zoom(zoom);
            }
            if dark {
                let _ = v.evaluate_script("window.__larpDark && window.__larpDark(true)");
            }
        }
        t.zoom = zoom;
    }

    /// Screenshot of the active tab: visible part, whole page, or `clip` (page coordinates).
    fn screenshot(&self, tab: u32, clip: Option<[f64; 4]>, full: bool) {
        let Some(view) = self.view_of(tab) else { return };
        let p = self.proxy.clone();
        let finish = move |result: Result<String, String>| {
            let msg = match result
                .and_then(|j| {
                    serde_json::from_str::<serde_json::Value>(&j)
                        .ok()
                        .and_then(|v| v["data"].as_str().and_then(tools::base64_decode))
                        .ok_or_else(|| "Brak obrazu".to_string())
                })
                .and_then(|png| tools::save_screenshot(&png))
            {
                Ok(path) => (true, format!("Zrzut zapisany w Obrazy\\Larp i skopiowany ({})", path.file_name().unwrap_or_default().to_string_lossy())),
                Err(e) => (false, format!("Zrzut nie powiódł się: {e}")),
            };
            let js = format!("window.__larpToast && window.__larpToast({}, {})", js_str(&msg.1), msg.0);
            let _ = p.send_event(UserEvent::ToTab(tab, js));
        };
        if let Some([x, y, w, h]) = clip {
            let params = format!(
                r#"{{"format":"png","captureBeyondViewport":true,"clip":{{"x":{x},"y":{y},"width":{w},"height":{h},"scale":1}}}}"#
            );
            tabfx::cdp(view, "Page.captureScreenshot", &params, finish);
        } else if full {
            // size of the whole page first
            let p2 = self.proxy.clone();
            tabfx::cdp(view, "Page.getLayoutMetrics", "{}", move |r| {
                let size = r.ok().and_then(|j| serde_json::from_str::<serde_json::Value>(&j).ok()).map(|v| {
                    let s = &v["cssContentSize"];
                    (s["width"].as_f64().unwrap_or(1280.0), s["height"].as_f64().unwrap_or(800.0).min(16_000.0))
                });
                let (w, h) = size.unwrap_or((1280.0, 800.0));
                let _ = p2.send_event(UserEvent::Command(format!("shot-full-go:{tab}:{w}:{h}")));
            });
            let _ = finish; // the second step runs from the command
        } else {
            tabfx::cdp(view, "Page.captureScreenshot", r#"{"format":"png"}"#, finish);
        }
    }

    fn page_tool_command(&mut self, cmd: &str) {
        let tab = self.active_id();
        let view = self.active_view();
        match cmd {
            "find" => {
                let q = self.last_find.clone();
                self.open_popup("find", &format!("window.showFind({})", js_str(&q)));
            }
            "find-next" | "find-prev" => {
                if let Some(v) = view {
                    let _ = v.evaluate_script(&format!("window.__larpFindStep({})", if cmd == "find-next" { 1 } else { -1 }));
                }
            }
            "zoom-in" | "zoom-out" | "zoom-reset" => {
                let cur = self.active_tab().map_or(1.0, |t| t.zoom);
                let z = match cmd {
                    "zoom-in" => tools::zoom_step(cur, 1),
                    "zoom-out" => tools::zoom_step(cur, -1),
                    _ => 1.0,
                };
                self.set_zoom(z);
            }
            "screenshot" => self.screenshot(tab, None, false),
            "screenshot-full" => self.screenshot(tab, None, true),
            "screenshot-area" => {
                // one-time token: a page can't take screenshots on its own, only
                // after the user chose this in Larp
                let tok = rng::token(20);
                let js = format!("window.__larpSelectArea && window.__larpSelectArea('{tok}')");
                self.shot_token = Some((tab, tok));
                if let Some(v) = self.view_of(tab) {
                    let _ = v.evaluate_script(&js);
                    let _ = v.focus();
                }
            }
            "translate" => {
                if let (Some(v), Some(t)) = (view, self.active_tab()) {
                    if t.url.starts_with("http") && !is_internal(&t.url) {
                        let _ = larp_load(v, &tools::translate_url(&t.url));
                    }
                }
            }
            "reader" => {
                if let Some(v) = view {
                    let _ = v.evaluate_script("window.__larpReader && window.__larpReader()");
                }
            }
            "pip" => {
                let tok = rng::token(20);
                let js = format!("window.__larpPip && window.__larpPip('{tok}')");
                self.pip_token = Some((tab, tok));
                if let Some(v) = self.view_of(tab) {
                    let _ = v.evaluate_script(&js);
                }
            }
            "dark-site" => {
                // turn forced dark mode off / on for this site
                let Some(t) = self.active_tab() else { return };
                let host = tools::host_of(&t.url);
                let now_dark = match self.settings.lock() {
                    Ok(mut s) => {
                        if s.dark_exceptions.contains(&host) {
                            s.dark_exceptions.retain(|h| h != &host);
                        } else {
                            s.dark_exceptions.push(host.clone());
                        }
                        s.save();
                        s.dark_pages == "force" && !s.dark_exceptions.contains(&host)
                    }
                    Err(_) => false,
                };
                if let Some(v) = self.active_view() {
                    let _ = v.evaluate_script(&format!("window.__larpDark && window.__larpDark({now_dark})"));
                }
            }
            _ => {}
        }
    }

    /// Applies the dark-pages setting to all open tabs.
    fn apply_dark_setting(&self) {
        let mode = self.settings.lock().map_or("off".to_string(), |s| s.dark_pages.clone());
        tools::set_dark_scheme(&self.toolbar, mode != "off");
        let exceptions = self.settings.lock().map(|s| s.dark_exceptions.clone()).unwrap_or_default();
        for t in &self.tabs {
            if let Some(v) = &t.view {
                let on = mode == "force" && !exceptions.contains(&tools::host_of(&t.url)) && !is_internal(&t.url);
                let _ = v.evaluate_script(&format!("window.__larpDark && window.__larpDark({on})"));
            }
        }
    }

    // ---- Tab tools: pin, mute, move, groups, restore, menu, preview ----

    fn tab_index(&self, id: u32) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    fn active_id(&self) -> u32 {
        self.active_tab().map_or(0, |t| t.id)
    }

    /// Keeps pinned tabs first and group members next to each other; keeps the
    /// same tab active.
    fn normalize_tabs(&mut self) {
        let active = self.active_id();
        self.tabs.sort_by_key(|t| !t.pinned); // stable: keeps order otherwise
        if let Some(i) = self.tab_index(active) {
            self.active = i;
        }
        // groups whose tabs are all gone
        let used: HashSet<u32> = self.tabs.iter().filter_map(|t| t.group).collect();
        self.groups.retain(|g| used.contains(&g.id));
    }

    /// Moves a tab to another position (drag & drop on the tab strip).
    fn move_tab(&mut self, id: u32, to: usize) {
        let Some(from) = self.tab_index(id) else { return };
        let active = self.active_id();
        let tab = self.tabs.remove(from);
        let to = to.min(self.tabs.len());
        self.tabs.insert(to, tab);
        // Dropped next to a group's tabs -> joins that group; outside -> leaves it.
        let left = to.checked_sub(1).and_then(|i| self.tabs.get(i)).and_then(|t| t.group);
        let right = self.tabs.get(to + 1).and_then(|t| t.group);
        if left.is_some() && left == right {
            self.tabs[to].group = left;
        } else if self.tabs[to].group.is_some() && self.tabs[to].group != left && self.tabs[to].group != right {
            self.tabs[to].group = None;
        }
        self.active = self.tab_index(active).unwrap_or(0);
        self.normalize_tabs();
        self.render();
    }

    fn restore_closed_tab(&mut self) {
        let Some((url, _title, index)) = self.closed_tabs.pop() else { return };
        if self.new_tab(&url, true).is_ok() {
            let id = self.active_id();
            self.move_tab(id, index);
            if let Some(i) = self.tab_index(id) {
                self.active = i;
            }
            self.render();
        }
    }

    fn tab_command(&mut self, cmd: &str, arg: &str) {
        let mut parts = arg.splitn(3, ':');
        let id: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        let rest = parts.next().unwrap_or("");
        let rest2 = parts.next().unwrap_or("");
        let Some(i) = self.tab_index(id) else { return };
        match cmd {
            "mute" => {
                let m = !self.tabs[i].muted;
                if let Some(v) = &self.tabs[i].view {
                    tabfx::set_muted(v, m);
                }
                self.tabs[i].muted = m;
            }
            "pin" => {
                self.tabs[i].pinned = !self.tabs[i].pinned;
                if self.tabs[i].pinned {
                    self.tabs[i].group = None;
                }
                self.normalize_tabs();
            }
            "movetab" => {
                if let Ok(to) = rest.parse() {
                    self.move_tab(id, to);
                }
                return;
            }
            "duplicate" => {
                let (url, private) = (self.tabs[i].url.clone(), self.tabs[i].private);
                let _ = self.new_tab_ext(&url, true, private);
                let new_id = self.active_id();
                self.move_tab(new_id, i + 1);
                return;
            }
            "closeothers" | "closeright" => {
                let keep_from = if cmd == "closeright" { i + 1 } else { usize::MAX };
                let ids: Vec<u32> = self
                    .tabs
                    .iter()
                    .enumerate()
                    .filter(|(j, t)| t.id != id && !t.pinned && (cmd == "closeothers" || *j >= keep_from))
                    .map(|(_, t)| t.id)
                    .collect();
                for x in ids {
                    self.close(x);
                }
                self.select_id(id);
            }
            "group-new" => {
                let gid = self.next_group_id;
                self.next_group_id += 1;
                let color = GROUP_COLORS[(gid as usize - 1) % GROUP_COLORS.len()].to_string();
                self.groups.push(TabGroup { id: gid, name: format!("Grupa {gid}"), color, collapsed: false });
                self.tabs[i].pinned = false;
                self.tabs[i].group = Some(gid);
                // keep the group together: move the tab after its group's other tabs (none yet)
            }
            "group-add" => {
                if let Ok(gid) = rest.parse::<u32>() {
                    if self.groups.iter().any(|g| g.id == gid) {
                        self.tabs[i].pinned = false;
                        self.tabs[i].group = Some(gid);
                        // move next to the group's last tab
                        if let Some(last) = self.tabs.iter().rposition(|t| t.group == Some(gid) && t.id != id) {
                            let to = if last < i { last + 1 } else { last };
                            self.move_tab(id, to);
                            return;
                        }
                    }
                }
            }
            "group-remove" => self.tabs[i].group = None,
            _ => {}
        }
        let _ = rest2;
        self.normalize_tabs();
        self.render();
    }

    fn group_command(&mut self, cmd: &str, arg: &str) {
        let (gid, value) = arg.split_once(':').unwrap_or((arg, ""));
        let Ok(gid) = gid.parse::<u32>() else { return };
        match cmd {
            "group-toggle" => {
                if let Some(g) = self.groups.iter_mut().find(|g| g.id == gid) {
                    g.collapsed = !g.collapsed;
                }
                // Don't leave the active tab hidden in a collapsed group.
                let collapsed = self.groups.iter().any(|g| g.id == gid && g.collapsed);
                if collapsed && self.active_tab().is_some_and(|t| t.group == Some(gid)) {
                    if let Some(j) = self.tabs.iter().position(|t| t.group != Some(gid)) {
                        self.select(j);
                    }
                }
            }
            "group-rename" => {
                if let Some(g) = self.groups.iter_mut().find(|g| g.id == gid) {
                    let name: String = value.trim().chars().take(30).collect();
                    if !name.is_empty() {
                        g.name = name;
                    }
                }
            }
            "group-color" => {
                if GROUP_COLORS.contains(&value) {
                    if let Some(g) = self.groups.iter_mut().find(|g| g.id == gid) {
                        g.color = value.to_string();
                    }
                }
            }
            "group-ungroup" => {
                for t in self.tabs.iter_mut().filter(|t| t.group == Some(gid)) {
                    t.group = None;
                }
            }
            "group-close" => {
                let ids: Vec<u32> = self.tabs.iter().filter(|t| t.group == Some(gid)).map(|t| t.id).collect();
                for x in ids {
                    if !self.close(x) {
                        break;
                    }
                }
            }
            _ => {}
        }
        self.normalize_tabs();
        self.render();
    }

    /// Right-click menu of a tab, under the tab at `x`.
    fn open_tab_menu(&mut self, id: u32, x: u32) {
        let Some(t) = self.tabs.iter().find(|t| t.id == id) else { return };
        let data = serde_json::json!({
            "id": id,
            "pinned": t.pinned,
            "muted": t.muted,
            "audible": t.audible,
            "group": t.group,
            "groups": self.groups,
            "canRestore": !self.closed_tabs.is_empty(),
        });
        self.open_popup_at("tabmenu", &format!("window.showTabMenu({data})"), Some((x, 36)), true);
    }

    fn open_group_menu(&mut self, gid: u32, x: u32) {
        let Some(g) = self.groups.iter().find(|g| g.id == gid) else { return };
        let data = serde_json::json!({ "group": g, "colors": GROUP_COLORS });
        self.open_popup_at("groupmenu", &format!("window.showGroupMenu({data})"), Some((x, 36)), true);
    }

    /// Hover preview of a background tab.
    fn open_preview(&mut self, id: u32, x: u32) {
        if self.popup_mode.is_some_and(|m| m != "preview") {
            return; // a menu is open
        }
        let Some(t) = self.tabs.iter().find(|t| t.id == id) else { return };
        let data = serde_json::json!({
            "title": if t.title.is_empty() { &t.url } else { &t.title },
            "url": display_url(&t.url),
            "image": t.preview,
            "sleeping": t.view.is_none(),
            "suspended": t.suspended,
            "private": t.private,
        });
        self.open_popup_at("preview", &format!("window.showPreview({data})"), Some((x, 36)), false);
    }

    /// Unloads background tabs that have not been used for `sleep_after`.
    /// Tabs playing sound are left awake.
    fn sleep_idle_tabs(&mut self) {
        let mut changed = false;
        let downloading: HashSet<u32> = self
            .downloads
            .iter()
            .filter(|d| d.state == downloads::State::Active)
            .map(|d| d.tab)
            .collect();
        let suspend_after = memory::suspend_after();
        for (i, tab) in self.tabs.iter_mut().enumerate() {
            if i == self.active || downloading.contains(&tab.id) {
                continue;
            }
            let Some(view) = &tab.view else { continue };
            let hidden_for = tab.last_active.elapsed();
            if hidden_for < suspend_after || playing_audio(view) {
                continue;
            }
            if hidden_for >= self.sleep_after {
                #[cfg(debug_assertions)]
                eprintln!("[larp] sleeping tab {} ({})", tab.id, tab.url);
                tab.view = None; // destroys the webview and frees its memory
                tab.loading = false;
                tab.suspended = false;
                changed = true;
            } else if !tab.suspended {
                // Not long enough to close it, but freeze it to free memory.
                #[cfg(debug_assertions)]
                eprintln!("[larp] suspending tab {} ({})", tab.id, tab.url);
                memory::suspend(view);
                tab.suspended = true;
            }
        }
        if changed {
            self.render();
        }
    }

    /// How long until the next sleep check is worth doing.
    fn next_sleep_check(&self) -> Instant {
        let mut step = (self.sleep_after / 4)
            .min(memory::suspend_after() / 2)
            .clamp(Duration::from_secs(1), Duration::from_secs(30));
        if self.ram_limit_mb() > 0 {
            step = step.min(Duration::from_secs(5)); // keep an eye on the RAM limit
        }
        Instant::now() + step
    }

    // ---- Settings ----

    fn search_url(&self) -> &'static str {
        self.settings.lock().map_or(settings::ENGINES[0].2, |s| s.search_url())
    }

    /// Start page / home button: the custom address from the settings, or larp://home.
    fn home_url(&self) -> String {
        match self.settings.lock() {
            Ok(s) if !s.home_page.is_empty() => s.home_page.clone(),
            _ => HOME_URL.to_string(),
        }
    }

    /// Changes one setting (from larp://settings) and applies it right away.
    fn apply_setting(&mut self, key: &str, value: &serde_json::Value) -> bool {
        if key == "offer_save" {
            let (Some(on), Ok(mut v)) = (value.as_bool(), self.vault.lock()) else { return false };
            v.offer_save = on;
            v.save();
            return true;
        }
        // Change and copy the settings, releasing the lock before applying them.
        let s = {
            let Ok(mut s) = self.settings.lock() else { return false };
            if !s.set(key, value) {
                return false;
            }
            s.clone()
        };
        match key {
            "sleep_minutes" => self.sleep_after = sleep_duration(&s),
            "adblock" => {
                adblock::set_enabled(s.adblock);
                if let Some(v) = self.active_view() {
                    adblock::set_tracking_prevention(v, s.adblock);
                }
            }
            "download_dir" => downloads::set_folder(&s.download_dir),
            "dark_pages" => self.apply_dark_setting(),
            "https_only" => security::set_https_only(s.https_only),
            "bookmarks_bar" => self.relayout(),
            _ => {}
        }
        self.render();
        true
    }

    /// Positions the toolbar and pages again (after the bookmarks bar is shown/hidden).
    fn relayout(&mut self) {
        let bar = self.settings.lock().map_or(true, |s| s.bookmarks_bar);
        TOOLBAR_H.store(NAV_BOTTOM + if bar { BOOKMARKS_BAR } else { 0 }, std::sync::atomic::Ordering::Relaxed);
        let (w, h) = self.logical_size();
        let _ = self.toolbar.set_bounds(toolbar_rect(w, self.dropdown_height));
        for v in self.tabs.iter().filter_map(|t| t.view.as_ref()) {
            let _ = v.set_bounds(content_rect(w, h));
        }
        for (_, v) in &self.parked {
            let _ = v.set_bounds(content_rect(w, h));
        }
    }

    fn settings_action(&mut self, action: &str) {
        match action {
            "clear-history" => {
                if let Ok(mut s) = self.store.lock() {
                    s.clear_history();
                    s.save();
                }
                if let Some(v) = self.active_view() {
                    let _ = v.evaluate_script("window.__saved('clear-history', true, 'Historia wyczyszczona')");
                }
            }
            "clear-site-data" => {
                // Cookies, cache, local storage... of all sites (the WebView2 profile is shared by all tabs).
                if let Some(v) = self.active_view() {
                    let reply = self.proxy.clone();
                    clear_site_data(v, move |ok| {
                        let msg = if ok { "Dane stron wyczyszczone" } else { "Nie udało się wyczyścić danych" };
                        let _ = reply.send_event(UserEvent::Command(format!("settings-done:{ok}:{msg}")));
                    });
                }
            }
            _ => {}
        }
    }

    // ---- RAM limit ----

    fn ram_limit_mb(&self) -> u64 {
        self.settings.lock().map_or(0, |s| s.ram_limit_mb as u64)
    }

    /// Hidden tabs that may give memory back, least recently used first
    /// (not the active one, not playing sound, not downloading).
    fn reclaimable_tabs(&self) -> Vec<usize> {
        let mut idx: Vec<usize> = (0..self.tabs.len())
            .filter(|&i| {
                let t = &self.tabs[i];
                i != self.active
                    && t.view.as_ref().is_some_and(|v| !playing_audio(v))
                    && !self.has_active_download(t.id)
            })
            .collect();
        idx.sort_by_key(|&i| self.tabs[i].last_active);
        idx
    }

    /// Freezes every hidden tab now (menu: "Zwolnij pamięć teraz", or over the limit).
    fn free_memory(&mut self) -> usize {
        let mut n = 0;
        for i in self.reclaimable_tabs() {
            let tab = &mut self.tabs[i];
            if let (false, Some(v)) = (tab.suspended, &tab.view) {
                memory::set_low_memory(v, true);
                memory::suspend(v);
                tab.suspended = true;
                n += 1;
            }
        }
        n
    }

    /// Keeps Larp under the RAM limit from the settings: first freeze hidden
    /// tabs, then close the least recently used ones (they reload on click).
    fn enforce_ram_limit(&mut self) {
        let limit = self.ram_limit_mb();
        if limit == 0 {
            return;
        }
        let used = memory::usage_mb();
        if used <= limit {
            return;
        }
        #[cfg(debug_assertions)]
        eprintln!("[larp] RAM {used} MB over limit {limit} MB");
        if self.free_memory() > 0 {
            return; // give the freeze a moment to take effect, check again next time
        }
        if let Some(&i) = self.reclaimable_tabs().first() {
            let tab = &mut self.tabs[i];
            #[cfg(debug_assertions)]
            eprintln!("[larp] RAM limit: closing tab {} ({})", tab.id, tab.url);
            tab.view = None;
            tab.loading = false;
            tab.suspended = false;
            self.render();
        }
    }

    // ---- Extensions (managed from larp://settings) ----

    fn to_active(&self, js: &str) {
        if let Some(v) = self.active_view() {
            let _ = v.evaluate_script(js);
        }
    }

    /// Sends the extension list to the settings page.
    fn list_extensions(&self) {
        #[cfg(windows)]
        {
            let reply = self.proxy.clone();
            extensions::list(&self.toolbar, move |result| {
                let js = match result {
                    Ok(list) => format!("window.__extensions({})", serde_json::to_string(&list).unwrap_or_default()),
                    Err(e) => format!("window.__extMsg(false, {})", js_str(&e)),
                };
                let _ = reply.send_event(UserEvent::ToActive(js));
            });
        }
    }

    /// Installs an unpacked extension. The answer goes to the store page that
    /// asked (`tab`) or to the settings page.
    fn install_extension(&self, folder: std::path::PathBuf, tab: Option<u32>) {
        #[cfg(windows)]
        {
            let reply = self.proxy.clone();
            extensions::add(&self.toolbar, folder, move |result| {
                let (ok, msg) = match result {
                    Ok(name) => (true, format!("Zainstalowano: {name}")),
                    Err(e) => (false, e),
                };
                match tab {
                    Some(t) => {
                        let js = format!("window.__larpStoreResult({ok}, {})", js_str(&msg));
                        let _ = reply.send_event(UserEvent::ToTab(t, js));
                    }
                    None => {
                        let _ = reply.send_event(UserEvent::ToActive(format!("window.__extMsg({ok}, {})", js_str(&msg))));
                        let _ = reply.send_event(UserEvent::Command("ext-list".into()));
                    }
                }
            });
        }
    }

    /// Shows the answer of an extension install to the store page that asked or
    /// to the settings page.
    fn extension_reply(&self, tab: Option<u32>, ok: bool, msg: &str) {
        match tab {
            Some(t) => {
                if let Some(v) = self.view_of(t) {
                    let _ = v.evaluate_script(&format!("window.__larpStoreResult && window.__larpStoreResult({ok}, {})", js_str(msg)));
                }
            }
            None => self.to_active(&format!("window.__extMsg && window.__extMsg({ok}, {})", js_str(msg))),
        }
    }

    /// An extension is downloaded, its signature checked: ask the user (name and
    /// permissions from its manifest) before installing anything.
    fn confirm_extension(&mut self, folder: std::path::PathBuf, tab: Option<u32>) {
        if let Some((old, _)) = self.pending_ext.take() {
            extensions::discard_pending(&old);
        }
        let info = extensions::describe(&folder);
        self.pending_ext = Some((folder, tab));
        self.open_popup("extinstall", &format!("window.showExtInstall({info})"));
    }

    /// Downloads and installs an extension in the background.
    fn download_extension(&self, id: String, tab: Option<u32>) {
        let done = self.proxy.clone();
        std::thread::spawn(move || {
            let result = extensions::download(&id);
            let _ = done.send_event(UserEvent::ExtensionDownloaded { result, tab });
        });
    }

    /// "Dodaj do Larp" on a Chrome Web Store page. The store address is checked
    /// on the real page address from WebView2, not on what the page says.
    fn store_install(&self, tab: u32, msg: &str, source: &str) {
        let host = source.split("://").nth(1).and_then(|r| r.split('/').next()).unwrap_or("");
        if host != "chromewebstore.google.com" && host != "chrome.google.com" {
            return;
        }
        let page_url = msg.strip_prefix("ext-store-install:").unwrap_or("");
        let Some(id) = extensions::id_from_link(source).or_else(|| extensions::id_from_link(page_url)) else {
            if let Some(v) = self.tabs.iter().find(|t| t.id == tab).and_then(|t| t.view.as_ref()) {
                let _ = v.evaluate_script("window.__larpStoreResult(false, 'Nie rozpoznano rozszerzenia na tej stronie')");
            }
            return;
        };
        self.download_extension(id, Some(tab));
    }

    fn extension_command(&mut self, cmd: &str) {
        let reply = self.proxy.clone();
        let refresh = move |ok: bool, msg: &str| {
            let _ = reply.send_event(UserEvent::ToActive(format!("window.__extMsg({ok}, {})", js_str(msg))));
            let _ = reply.send_event(UserEvent::Command("ext-list".into()));
        };
        if cmd == "ext-list" {
            self.list_extensions();
        } else if let Some(link) = cmd.strip_prefix("ext-add-link:") {
            let Some(id) = extensions::id_from_link(link) else {
                refresh(false, "To nie jest link do rozszerzenia z Chrome Web Store.");
                return;
            };
            self.to_active("window.__extMsg(true, 'Pobieranie rozszerzenia…')");
            let done = self.proxy.clone();
            std::thread::spawn(move || {
                let _ = done.send_event(UserEvent::ExtensionDownloaded { result: extensions::download(&id), tab: None });
            });
        } else if cmd == "ext-add-folder" {
            if let Some(src) = pick_folder(&self.window, "Wybierz folder rozpakowanego rozszerzenia") {
                match extensions::copy_folder(&src) {
                    Ok(folder) => self.confirm_extension(folder, None),
                    Err(e) => refresh(false, &e),
                }
            }
        } else if let Some(rest) = cmd.strip_prefix("ext-toggle:") {
            #[cfg(windows)]
            if let Some((id, on)) = rest.split_once(':') {
                let on = on == "true";
                extensions::set_enabled(&self.toolbar, id.to_string(), on, move |ok| {
                    refresh(ok, if !ok { "Nie udało się zmienić" } else if on { "Włączono" } else { "Wyłączono" })
                });
            }
        } else if let Some(id) = cmd.strip_prefix("ext-remove:") {
            #[cfg(windows)]
            extensions::remove(&self.toolbar, id.to_string(), move |ok| {
                refresh(ok, if ok { "Usunięto rozszerzenie" } else { "Nie udało się usunąć" })
            });
        } else if let Some(rest) = cmd.strip_prefix("ext-open:") {
            // "ext-open:<id>:<page>" -> the extension's own page in a new tab
            if let Some((id, page)) = rest.split_once(':') {
                if id.bytes().all(|b| b.is_ascii_lowercase()) && !page.contains("..") {
                    let _ = self.new_tab(&format!("chrome-extension://{id}/{}", page.trim_start_matches('/')), true);
                }
            }
        }
    }

    /// Remembers the open tabs (for "reopen the tabs from last time").
    fn save_session(&self) {
        let saved = |t: &Tab| t.url.starts_with("http") && !t.private;
        let tabs: Vec<SessionTab> = self
            .tabs
            .iter()
            .filter(|t| saved(t))
            .map(|t| SessionTab { url: t.url.clone(), title: t.title.clone(), pinned: t.pinned })
            .collect();
        // index among the saved tabs (private / other tabs aren't in the file)
        let before = self.tabs.iter().take(self.active).filter(|t| saved(t)).count();
        let active = before.min(tabs.len().saturating_sub(1));
        Session { tabs, active }.save();
    }

    /// Adds a tab without loading it (it loads when you click it).
    fn add_sleeping_tab(&mut self, url: &str, title: &str) {
        let id = self.next_id;
        self.next_id += 1;
        let mut tab = Tab::new(id, url, title, None);
        tab.loaded_page = true;
        self.tabs.push(tab);
    }

    fn focus_url_bar(&mut self) {
        self.url_focused = true;
        let _ = self.toolbar.focus();
        let _ = self.toolbar.evaluate_script("window.focusUrl()");
    }

    /// Element hiding: answers a page's "cosmetic:<url>" / "classes:<json>" messages
    /// with CSS that hides ad elements.
    /// Password messages from pages. `source` is the page address from WebView2.
    fn password_message(&mut self, tab_id: u32, msg: &str, source: &str) {
        let Some(origin) = passwords::origin_of(source) else { return };
        let view = self.tabs.iter().find(|t| t.id == tab_id).and_then(|t| t.view.as_ref());
        let Ok(mut vault) = self.vault.lock() else { return };

        let _ = view;
        if let Some(json) = msg.strip_prefix("pw-save:") {
            // A form with a password was sent. Don't ask right away (a page could
            // fake this): remember it and ask only if the tab then really goes on
            // to another page / address, as it does after logging in.
            let private = self.tabs.iter().any(|t| t.id == tab_id && t.private);
            if is_internal(source) || !vault.offer_save || private {
                return;
            }
            let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else { return };
            let user: String = v["u"].as_str().unwrap_or("").chars().take(200).collect();
            let pass: String = v["p"].as_str().unwrap_or("").chars().take(500).collect();
            if pass.is_empty() || !vault.needs_save(&origin, &user, &pass) {
                return;
            }
            self.login_candidate = Some(LoginCandidate {
                tab: tab_id,
                origin,
                user,
                pass,
                url: source.to_string(),
                at: Instant::now(),
            });
        } else if let Some(rect) = msg.strip_prefix("pw-query:") {
            // A login field got focus: show saved usernames for this site in Larp's
            // own window under the field. The page never gets a password unless the
            // user clicks an account there.
            let accounts: Vec<serde_json::Value> = vault
                .for_origin(&origin)
                .iter()
                .map(|c| serde_json::json!({ "id": c.id, "user": c.username }))
                .collect();
            drop(vault);
            if accounts.is_empty() || self.active_id() != tab_id {
                return;
            }
            let r: serde_json::Value = serde_json::from_str(rect).unwrap_or_default();
            let zoom = self.active_tab().map_or(1.0, |t| t.zoom);
            let x = (r["x"].as_f64().unwrap_or(0.0) * zoom).max(0.0) as u32;
            let y = toolbar_height() + (r["b"].as_f64().unwrap_or(0.0) * zoom).max(0.0) as u32 + 4;
            self.pwpick_seq += 1;
            let data = serde_json::json!({ "tab": tab_id, "host": tools::host_of(source), "accounts": accounts });
            self.open_popup_at("pwpick", &format!("window.showPwPick({data})"), Some((x, y)), false);
        } else if msg == "pw-blur" {
            // field lost focus: close the account list shortly (unless it gets clicked)
            if self.popup_mode == Some("pwpick") {
                self.pwpick_seq += 1;
                let (p, seq) = (self.proxy.clone(), self.pwpick_seq);
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(250));
                    let _ = p.send_event(UserEvent::Command(format!("pwpick-autoclose:{seq}")));
                });
            }
        } else if msg == "pw-check" && is_internal(source) {
            // Check all saved passwords (weak / reused / leaked) in the background.
            let list: Vec<(u32, String)> = vault.creds.iter().map(|c| (c.id, c.password.clone())).collect();
            let p = self.proxy.clone();
            std::thread::spawn(move || {
                let result = security::check_passwords(&list);
                let js = format!("window.__pwCheck({})", serde_json::to_string(&result).unwrap_or_default());
                let _ = p.send_event(UserEvent::ToTab(tab_id, js));
            });
        } else if is_internal(source) {
            // Only Larp's own passwords page may reveal or delete passwords, and a
            // password is shown only after the user confirms in Larp's own window
            // (so a script injected into the page, e.g. by an extension, can't read them).
            if let Some(id) = msg.strip_prefix("pw-reveal:").and_then(|s| s.parse::<u32>().ok()) {
                let Some(c) = vault.get(id) else { return };
                let data = serde_json::json!({ "tab": tab_id, "id": id, "host": tools::host_of(&c.origin), "user": c.username });
                drop(vault);
                self.open_popup("pwreveal", &format!("window.showPwReveal({data})"));
            } else if let Some(id) = msg.strip_prefix("pw-delete:").and_then(|s| s.parse::<u32>().ok()) {
                vault.remove(id);
            }
        }
    }

    /// The tab moved on after a login form was sent: now ask "save password?".
    fn maybe_offer_save(&mut self, tab: u32, new_url: &str) {
        let Some(c) = &self.login_candidate else { return };
        if c.tab != tab || new_url == c.url || c.at.elapsed() > Duration::from_secs(20) {
            if c.at.elapsed() > Duration::from_secs(20) {
                self.login_candidate = None;
            }
            return;
        }
        let c = self.login_candidate.take().unwrap();
        let update = self.vault.lock().map_or(false, |v| v.is_update(&c.origin, &c.user));
        let js = format!(
            "window.showPrompt({})",
            serde_json::json!({ "origin": c.origin, "username": c.user, "update": update })
        );
        self.pending_login = Some((c.origin, c.user, c.pass));
        self.open_popup("prompt", &js);
    }

    /// The user clicked an account in Larp's account list: fill it into that tab,
    /// only if the tab is still on the site the password belongs to.
    fn fill_picked_password(&mut self, tab: u32, id: u32) {
        let Some(t) = self.tabs.iter().find(|t| t.id == tab) else { return };
        let Some(view) = t.view.as_ref() else { return };
        // the address the tab shows right now (not what Larp remembered)
        let Some(origin) = view.url().ok().and_then(|u| passwords::origin_of(&u)) else { return };
        if let Ok(vault) = self.vault.lock() {
            if let Some(c) = vault.get(id).filter(|c| c.origin == origin) {
                let _ = view.evaluate_script(&format!(
                    "window.__larpPwFill && window.__larpPwFill({}, {})",
                    js_str(&c.username),
                    js_str(&c.password)
                ));
            }
        }
        let _ = view.focus();
    }

    // ---- ☰ menu / popup window ----

    fn popup_rect(&self) -> Rect {
        let (w, h) = self.logical_size();
        let width = match self.popup_mode {
            Some("prompt") => POPUP_PROMPT_WIDTH,
            Some("tabmenu") | Some("groupmenu") | Some("bmmenu") => 270,
            Some("preview") => 300,
            Some("pwpick") => 280,
            Some("pwreveal") => POPUP_PROMPT_WIDTH,
            Some("extinstall") => 360,
            Some("find") => 400,
            _ => POPUP_MENU_WIDTH,
        };
        let height = self.popup_height.clamp(40, h.saturating_sub(NAV_BOTTOM + 10).max(100));
        // Anchored under something (a tab), or at the right edge under the toolbar.
        let (x, y) = match self.popup_anchor {
            Some((ax, ay)) => (ax.min(w.saturating_sub(width + 4)), ay),
            None => (w.saturating_sub(width + 8), NAV_BOTTOM),
        };
        Rect {
            position: LogicalPosition::new(x, y).into(),
            size: WryLogicalSize::new(width, height).into(),
        }
    }

    /// Shows the popup with `js` (window.showMenu(...) / window.showPrompt(...)).
    /// Creates the popup window (only when first needed, and again after it was
    /// released to save memory). `first_js` shows its first content.
    fn create_popup(&self, first_js: &str) -> wry::Result<WebView> {
        let p_popup = self.proxy.clone();
        let builder = extensions_on(WebViewBuilder::new())
            .with_bounds(self.popup_rect())
            .with_html(POPUP_HTML.replace("/*INIT*/", first_js))
            .with_ipc_handler(move |req| {
                let m = req.body();
                if POPUP_DENY.iter().any(|d| m.starts_with(d)) {
                    eprintln!("[larp] popup command refused: {}", m.chars().take(40).collect::<String>());
                    return;
                }
                let _ = p_popup.send_event(UserEvent::Command(m.clone()));
            });
        #[cfg(windows)]
        let builder = builder.with_browser_accelerator_keys(false).with_default_context_menus(false);
        let popup = builder.build_as_child(&self.window)?;
        let p_keys = self.proxy.clone();
        shortcuts::install(&popup, move |cmd| {
            let _ = p_keys.send_event(UserEvent::Command(cmd));
        });
        Ok(popup)
    }

    fn open_popup(&mut self, mode: &'static str, js: &str) {
        self.popup_anchor = None;
        self.open_popup_at(mode, js, None, true);
    }

    /// Popup under a point (e.g. a tab); `focus` = take keyboard focus.
    fn open_popup_at(&mut self, mode: &'static str, js: &str, anchor: Option<(u32, u32)>, focus: bool) {
        self.popup_anchor = anchor;
        self.popup_mode = Some(mode);
        if self.popup.is_none() {
            match self.create_popup(js) {
                Ok(p) => self.popup = Some(p),
                Err(e) => {
                    eprintln!("[larp] popup: {e}");
                    self.popup_mode = None;
                    return;
                }
            }
        } else if let Some(p) = &self.popup {
            let _ = p.evaluate_script(js);
        }
        let Some(popup) = &self.popup else { return };
        let _ = popup.set_bounds(self.popup_rect());
        let _ = popup.set_visible(true);
        bring_to_front(popup);
        if focus {
            let _ = popup.focus();
        }
        let _ = self
            .toolbar
            .evaluate_script(&format!("window.setMenuOpen({})", mode == "menu"));
    }

    fn close_popup(&mut self) {
        if self.popup_mode.take().is_none() {
            return;
        }
        if let Some(p) = &self.popup {
            let _ = p.set_visible(false);
        }
        self.popup_closed_at = Instant::now();
        let _ = self.toolbar.evaluate_script("window.setMenuOpen(false)");
        self.pending_login = None; // closing the question = "not now"
        // closing the "add extension?" question = cancel
        if let Some((folder, tab)) = self.pending_ext.take() {
            extensions::discard_pending(&folder);
            self.extension_reply(tab, false, "Anulowano instalację rozszerzenia");
        }
        if let Some(v) = self.active_view() {
            let _ = v.focus();
        }
    }

    /// Everything the ☰ menu shows.
    fn menu_data(&self) -> String {
        let tab = self.active_tab();
        let url = tab.map_or("", |t| t.url.as_str());
        let (recent, bookmarks, bookmarked) = match self.store.lock() {
            Ok(s) => {
                let recent: Vec<serde_json::Value> = s
                    .history
                    .iter()
                    .rev()
                    .take(6)
                    .map(|e| serde_json::json!({ "url": e.url, "title": e.title }))
                    .collect();
                let bms: Vec<serde_json::Value> = s
                    .bookmarks
                    .iter()
                    .take(8)
                    .map(|b| serde_json::json!({ "url": b.url, "title": b.title }))
                    .collect();
                (recent, bms, s.is_bookmarked(url))
            }
            Err(_) => (Vec::new(), Vec::new(), false),
        };
        let (pw_count, offer) = self.vault.lock().map_or((0, true), |v| (v.creds.len(), v.offer_save));
        let downloads: Vec<&downloads::Download> = self.downloads.iter().rev().take(3).collect();
        serde_json::json!({
            "page": { "canBookmark": url.starts_with("http") && !is_internal(url), "bookmarked": bookmarked },
            "recent": recent,
            "bookmarks": bookmarks,
            "passwords": { "count": pw_count, "offer": offer },
            "downloads": downloads,
            "adblock": {
                "on": adblock::enabled(),
                "page": tab.map_or(0, |t| t.blocked),
                "total": adblock::blocked_total(),
                "rules": self.filter_rules,
            },
            "version": env!("CARGO_PKG_VERSION"),
            "animations": self.settings.lock().map_or(true, |s| s.animations),
            "memory": { "used": memory::usage_mb(), "limit": self.ram_limit_mb() },
            "update": self.available_update.as_ref().map(|u| u.version.clone()),
            "zoom": tab.map_or(1.0, |t| t.zoom),
            "dark": self.settings.lock().map_or("off".to_string(), |s| s.dark_pages.clone()),
            "darkSiteOff": self.settings.lock().map_or(false, |s| s.dark_exceptions.contains(&tools::host_of(url))),
            "isWeb": url.starts_with("http") && !is_internal(url),
            "canRestore": !self.closed_tabs.is_empty(),
        })
        .to_string()
    }

    fn toggle_menu(&mut self) {
        if self.popup_mode == Some("menu") {
            self.close_popup();
        } else if self.popup_closed_at.elapsed() > Duration::from_millis(300) {
            let js = format!("window.showMenu({})", self.menu_data());
            self.open_popup("menu", &js);
        }
    }

    fn page_message(&mut self, tab_id: u32, msg: &str) {
        if !adblock::enabled() {
            return;
        }
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else { return };
        let mut js = String::new();

        if let Some(url) = msg.strip_prefix("cosmetic:") {
            let Some(page) = filters::page_cosmetics(url) else { return };
            tab.cosmetic_exceptions = page.exceptions;
            if !page.hide_selectors.is_empty() {
                js += &format!("window.__larpHide({});", js_str(&filters::hide_css(&page.hide_selectors)));
            }
            if !page.generichide {
                js += "window.__larpStartScan();";
            }
            #[cfg(debug_assertions)]
            eprintln!("[larp] cosmetic: {} site rules for {url}", page.hide_selectors.len());
        } else if let Some(json) = msg.strip_prefix("classes:") {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else { return };
            let strings = |key: &str| -> Vec<String> {
                v.get(key)
                    .and_then(|a| a.as_array())
                    .map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect())
                    .unwrap_or_default()
            };
            let selectors =
                filters::class_id_selectors(&strings("c"), &strings("i"), &tab.cosmetic_exceptions);
            if !selectors.is_empty() {
                #[cfg(debug_assertions)]
                eprintln!("[larp] cosmetic: hiding {} generic selectors in tab {tab_id}", selectors.len());
                js = format!("window.__larpHide({});", js_str(&filters::hide_css(&selectors)));
            }
        }

        if let (false, Some(view)) = (js.is_empty(), tab.view.as_ref()) {
            let _ = view.evaluate_script(&js);
        }
    }

    fn has_active_download(&self, tab: u32) -> bool {
        self.downloads
            .iter()
            .any(|d| d.tab == tab && d.state == downloads::State::Active)
    }

    fn download_event(&mut self, event: downloads::Event) {
        match event {
            downloads::Event::Started(d) => {
                #[cfg(debug_assertions)]
                eprintln!("[larp] download started: {} -> {}", d.url, d.path);
                let tab = d.tab;
                self.downloads.push(d);
                // A tab that was opened only for this download (link with
                // target=_blank) would stay blank, so close it.
                let opened_for_download = self
                    .tabs
                    .iter()
                    .any(|t| t.id == tab && !t.loaded_page && t.title.is_empty());
                if opened_for_download && self.tabs.len() > 1 {
                    self.close(tab);
                }
                let _ = self.toolbar.evaluate_script("window.openDownloads(true)");
            }
            downloads::Event::Progress { id, received, total } => {
                if let Some(d) = self.downloads.iter_mut().find(|d| d.id == id) {
                    d.received = received;
                    d.total = total;
                }
            }
            downloads::Event::Extension { url, tab } => {
                // A page (e.g. the store's own "Add" button) tried to download an extension.
                #[cfg(debug_assertions)]
                eprintln!("[larp] extension download intercepted: {url}");
                // Only the Chrome Web Store itself may start an install this way.
                let from_store = self.tabs.iter().find(|t| t.id == tab).is_some_and(|t| {
                    let h = tools::host_of(&t.url);
                    h == "chromewebstore.google.com" || h == "chrome.google.com"
                });
                if !from_store {
                    eprintln!("[larp] extension download from a non-store page ignored: {url}");
                    return;
                }
                if let Some(id) = extensions::id_from_link(&url) {
                    if let Some(v) = self.tabs.iter().find(|t| t.id == tab).and_then(|t| t.view.as_ref()) {
                        let _ = v.evaluate_script("window.__larpToast('Instalowanie rozszerzenia…', true)");
                    }
                    self.download_extension(id, Some(tab));
                }
                return;
            }
            downloads::Event::Finished { id, state, error } => {
                #[cfg(debug_assertions)]
                eprintln!("[larp] download {id} finished: {state:?} {error}");
                if let Some(d) = self.downloads.iter_mut().find(|d| d.id == id) {
                    d.state = state;
                    d.error = error;
                }
                // Free webviews of closed tabs whose downloads are all done.
                let parked = std::mem::take(&mut self.parked);
                self.parked = parked
                    .into_iter()
                    .filter(|(tab, _)| self.has_active_download(*tab))
                    .collect();
            }
        }
        self.render_downloads();
    }

    fn render_downloads(&self) {
        let json = serde_json::to_string(&self.downloads).unwrap_or_else(|_| "[]".into());
        let _ = self.toolbar.evaluate_script(&format!("window.renderDownloads({json})"));
    }

    fn download_command(&mut self, cmd: &str, arg: &str) {
        let find = |list: &[downloads::Download]| -> Option<downloads::Download> {
            let id: u32 = arg.parse().ok()?;
            list.iter().find(|d| d.id == id).cloned()
        };
        match cmd {
            "dl-cancel" => {
                if let Some(d) = find(&self.downloads) {
                    downloads::cancel(d.id);
                }
            }
            "dl-open" => {
                if let Some(d) = find(&self.downloads) {
                    downloads::open_file(&d.path);
                }
            }
            "dl-show" => {
                if let Some(d) = find(&self.downloads) {
                    downloads::show_in_folder(&d.path);
                }
            }
            "dl-remove" => {
                if let Some(d) = find(&self.downloads) {
                    self.downloads.retain(|x| x.id != d.id || x.state == downloads::State::Active);
                }
                self.render_downloads();
            }
            "dl-clear" => {
                self.downloads.retain(|d| d.state == downloads::State::Active);
                self.render_downloads();
            }
            "dl-folder" => {
                let dir = self
                    .downloads
                    .last()
                    .and_then(|d| std::path::Path::new(&d.path).parent().map(|p| p.to_path_buf()))
                    .unwrap_or_else(downloads::default_folder);
                downloads::open_folder(&dir);
            }
            _ => {}
        }
    }

    /// Star button / Ctrl+D: adds or removes the current page from bookmarks.
    fn toggle_bookmark(&mut self) {
        let Some(t) = self.active_tab() else { return };
        if !t.url.starts_with("http") || is_internal(&t.url) {
            return;
        }
        let (url, title) = (t.url.clone(), t.title.clone());
        if let Ok(mut s) = self.store.lock() {
            s.toggle_bookmark(&url, &title);
            s.save();
        }
        self.render();
    }

    /// Opens a Larp page (history/bookmarks), reusing a tab that already shows it.
    fn open_internal(&mut self, page: &str) {
        let url = format!("{INTERNAL_PREFIX}{page}");
        if let Some(i) = self.tabs.iter().position(|t| t.url.starts_with(&url)) {
            self.select(i);
            if let Some(v) = self.active_view() {
                let _ = v.reload(); // show fresh data
            }
        } else {
            let _ = self.new_tab(&url, true);
        }
    }

    /// Address-bar suggestions for what the user is typing.
    fn suggest(&mut self, text: &str) {
        let list = match self.store.lock() {
            Ok(s) => s.suggest(text, 8),
            Err(_) => Vec::new(),
        };
        let json = serde_json::to_string(&list).unwrap_or_else(|_| "[]".into());
        let _ = self.toolbar.evaluate_script(&format!("window.showSuggestions({json})"));
    }

    /// The toolbar grows over the page while the suggestion list is open.
    fn set_dropdown_height(&mut self, px: u32) {
        let px = px.min(600);
        if px == self.dropdown_height {
            return;
        }
        self.dropdown_height = px;
        let (w, _) = self.logical_size();
        let _ = self.toolbar.set_bounds(toolbar_rect(w, px));
        if px > 0 {
            bring_to_front(&self.toolbar);
        }
    }

    fn toggle_adblock(&mut self) {
        let on = !adblock::enabled();
        adblock::set_enabled(on);
        if let Ok(mut s) = self.settings.lock() {
            s.set("adblock", &serde_json::Value::Bool(on)); // remember it
        }
        if let Some(v) = self.active_view() {
            adblock::set_tracking_prevention(v, on);
            let _ = v.reload();
        }
        if let Some(t) = self.tabs.get_mut(self.active) {
            t.blocked = 0;
        }
        self.render();
    }

    /// Sends the current tab list to the toolbar and updates the window title.
    fn render(&mut self) {
        self.dirty = false;
        let tabs: Vec<String> = self
            .tabs
            .iter()
            .map(|t| {
                let title = if t.title.is_empty() { display_url(&t.url) } else { t.title.clone() };
                serde_json::json!({
                    "id": t.id,
                    "title": title,
                    "loading": t.loading,
                    "sleeping": t.view.is_none(),
                    "favicon": t.favicon,
                    "audible": t.audible,
                    "muted": t.muted,
                    "pinned": t.pinned,
                    "group": t.group,
                    "private": t.private,
                })
                .to_string()
            })
            .collect();
        let groups = serde_json::to_string(&self.groups).unwrap_or_else(|_| "[]".into());
        let (active_id, url, blocked, loading) = match self.active_tab() {
            Some(t) => (t.id, t.url.as_str(), t.blocked, t.loading),
            None => (0, "", 0, false),
        };
        let (bookmarked, bookmarks) = match self.store.lock() {
            Ok(s) => (
                s.is_bookmarked(url),
                serde_json::to_string(&s.bookmarks).unwrap_or_else(|_| "[]".into()),
            ),
            Err(_) => (false, "[]".into()),
        };
        let js = format!(
            "window.render({{\"tabs\":[{}],\"active\":{},\"url\":{},\"adblock\":{},\"blocked\":{},\"rules\":{},\
             \"bookmarked\":{},\"canBookmark\":{},\"bookmarks\":{},\"loading\":{},\
             \"engine\":{},\"bookmarksBar\":{},\"animations\":{},\"height\":{},\"groups\":{},\"private\":{},\"canRestore\":{}}})",
            tabs.join(","),
            active_id,
            js_str(&display_url(url)),
            adblock::enabled(),
            blocked,
            self.filter_rules,
            bookmarked,
            url.starts_with("http") && !is_internal(url),
            bookmarks,
            loading,
            js_str(self.settings.lock().map_or("Google", |s| s.engine_name())),
            self.settings.lock().map_or(true, |s| s.bookmarks_bar),
            self.settings.lock().map_or(true, |s| s.animations),
            toolbar_height(),
            groups,
            self.active_tab().is_some_and(|t| t.private),
            !self.closed_tabs.is_empty()
        );
        let _ = self.toolbar.evaluate_script(&js);
        // zoom badge and reader-mode icon in the address bar
        let (zoom, reader) = self.active_tab().map_or((1.0, false), |t| (t.zoom, t.reader_ok));
        let _ = self
            .toolbar
            .evaluate_script(&format!("window.setPageInfo && window.setPageInfo({zoom}, {reader})"));

        let title = match self.active_tab() {
            Some(t) if !t.title.is_empty() => format!("{} - Larp Browser", t.title),
            _ => "Larp Browser".to_string(),
        };
        self.window.set_title(&title);
    }

    /// Handles a command. Returns false when the browser should exit.
    fn command(&mut self, msg: &str) -> bool {
        #[cfg(debug_assertions)]
        if msg != "pagefocus" && msg != "urlfocus" {
            eprintln!("[larp] command: {msg}");
        }
        let n = self.tabs.len();
        match msg {
            "urlfocus" => self.url_focused = true,
            "pagefocus" => self.url_focused = false,
            "newtab" => {
                if self.new_tab(HOME_URL, false).is_ok() {
                    self.focus_url_bar();
                }
            }
            "closetab" => {
                if let Some(id) = self.active_tab().map(|t| t.id) {
                    return self.close(id);
                }
            }
            "nexttab" if n > 0 => self.select((self.active + 1) % n),
            "prevtab" if n > 0 => self.select((self.active + n - 1) % n),
            "lasttab" if n > 0 => self.select(n - 1),
            "focusurl" => self.focus_url_bar(),
            "toggleadblock" => self.toggle_adblock(),
            "bookmark" => self.toggle_bookmark(),
            "history" => self.open_internal("history"),
            "bookmarks" => self.open_internal("bookmarks"),
            "passwords" => self.open_internal("passwords"),
            "quit" => return false,
            // Own title bar: move / minimize / maximize / resize the window
            "drag" => {
                let _ = self.window.drag_window();
            }
            "minimize" => self.window.set_minimized(true),
            "maximize" => self.window.set_maximized(!self.window.is_maximized()),
            m if m.starts_with("resize:") => {
                if !self.window.is_maximized() && left_button_down() {
                    if let Some(dir) = resize_direction(&m["resize:".len()..]) {
                        let _ = self.window.drag_resize_window(dir);
                    }
                }
            }
            "stop" => {
                if let Some(v) = self.active_view() {
                    let _ = v.evaluate_script("window.stop()");
                }
            }
            // ☰ menu and the popup window
            "menu" => self.toggle_menu(),
            "popup-close" => {
                if self.popup_mode == Some("find") {
                    if let Some(v) = self.active_view() {
                        let _ = v.evaluate_script("window.__larpFindClear && window.__larpFindClear()");
                    }
                }
                // closing a permission question without answering = "block" this time
                let unanswered = (self.popup_mode == Some("permission")).then(|| self.pending_perms.front().map(|a| a.request)).flatten();
                if let Some(req) = unanswered {
                    self.answer_permission(req, false, false);
                }
                self.close_popup();
                self.show_next_permission();
            }
            m if m.starts_with("popup-size:") => {
                let h = m["popup-size:".len()..].split('x').nth(1).and_then(|s| s.parse().ok());
                if let Some(h) = h {
                    self.popup_height = h;
                    if let (Some(_), Some(p)) = (self.popup_mode, &self.popup) {
                        let _ = p.set_bounds(self.popup_rect());
                    }
                }
            }
            "dl-panel" => {
                let _ = self.toolbar.evaluate_script("window.openDownloads(false)");
            }
            // "Save password?" answers
            "pw-accept" => {
                if let (Some((origin, user, pass)), Ok(mut v)) = (self.pending_login.take(), self.vault.lock()) {
                    v.upsert(&origin, &user, &pass);
                }
            }
            "pw-dismiss" => self.pending_login = None,
            // Account list / reveal confirmation (only Larp's own popup sends these)
            m if m.starts_with("pw-pick:") => {
                let mut p = m["pw-pick:".len()..].split(':');
                let (tab, id) = (p.next().and_then(|s| s.parse().ok()), p.next().and_then(|s| s.parse().ok()));
                self.close_popup();
                if let (Some(tab), Some(id)) = (tab, id) {
                    self.fill_picked_password(tab, id);
                }
            }
            "pwpick-hold" => self.pwpick_seq += 1,
            "ext-confirm" => {
                if let Some((folder, tab)) = self.pending_ext.take() {
                    self.close_popup();
                    match extensions::accept_pending(&folder) {
                        Ok(f) => self.install_extension(f, tab),
                        Err(e) => self.extension_reply(tab, false, &e),
                    }
                }
            }
            "ext-cancel" => self.close_popup(),
            m if m.starts_with("http-continue:") => {
                // the user chose to open a site without https (from the warning page)
                let url = &m["http-continue:".len()..];
                let on_warning = self.active_tab().is_some_and(|t| t.url.starts_with(&format!("{INTERNAL_PREFIX}http-warning")));
                if url.starts_with("http://") && on_warning {
                    security::remember_http_only(url);
                    if let Some(v) = self.active_view() {
                        let _ = larp_load(v, url);
                    }
                }
            }
            "http-back" => {
                let home = self.home_url();
                if let Some(v) = self.active_view() {
                    let _ = larp_load(v, &home);
                }
            }
            m if m.starts_with("pwpick-autoclose:") => {
                if self.popup_mode == Some("pwpick") && m["pwpick-autoclose:".len()..].parse() == Ok(self.pwpick_seq) {
                    self.close_popup();
                }
            }
            m if m.starts_with("pw-reveal-ok:") => {
                let mut p = m["pw-reveal-ok:".len()..].split(':');
                let (tab, id): (Option<u32>, Option<u32>) = (p.next().and_then(|s| s.parse().ok()), p.next().and_then(|s| s.parse().ok()));
                self.close_popup();
                if let (Some(tab), Some(id)) = (tab, id) {
                    let on_passwords_page = self.tabs.iter().any(|t| t.id == tab && t.url.starts_with(&format!("{INTERNAL_PREFIX}passwords")));
                    let pw = self.vault.lock().ok().and_then(|v| v.get(id).map(|c| c.password.clone()));
                    if let (true, Some(pw), Some(v)) = (on_passwords_page, pw, self.view_of(tab)) {
                        let _ = v.evaluate_script(&format!("window.__reveal({id}, {})", js_str(&pw)));
                    }
                }
            }
            "pw-never" => {
                if let (Some((origin, _, _)), Ok(mut v)) = (self.pending_login.take(), self.vault.lock()) {
                    v.never_for(&origin);
                }
            }
            m if m.starts_with("pw-offer:") => {
                if let Ok(mut v) = self.vault.lock() {
                    v.offer_save = m.ends_with(":on");
                    v.save();
                }
            }
            "history-clear" => {
                if let Ok(mut s) = self.store.lock() {
                    s.clear_history();
                    s.save();
                }
            }
            m if m.starts_with("history-delete:") => {
                if let Ok(mut s) = self.store.lock() {
                    s.remove_history(&m["history-delete:".len()..]);
                }
            }
            m if m.starts_with("bookmark-delete:") => {
                if let Ok(mut s) = self.store.lock() {
                    s.remove_bookmark(&m["bookmark-delete:".len()..]);
                    s.save();
                }
                self.render();
            }
            m if m.starts_with("suggest:") => self.suggest(&m["suggest:".len()..]),
            m if m.starts_with("dl-") => {
                let (cmd, arg) = m.split_once(':').unwrap_or((m, ""));
                self.download_command(cmd, arg);
            }
            m if m.starts_with("dropdown:") => {
                if let Ok(px) = m["dropdown:".len()..].parse() {
                    self.set_dropdown_height(px);
                }
            }
            // Bookmarks bar: open in this tab / in a new tab
            m if m.starts_with("open:") => {
                let url = &m["open:".len()..];
                if let Some(v) = self.active_view() {
                    let _ = larp_load(v, url);
                    let _ = v.focus();
                }
            }
            m if m.starts_with("opennew:") => {
                let _ = self.new_tab(&m["opennew:".len()..], true);
            }
            "back" | "forward" | "reload" | "home" => {
                let home = self.home_url();
                if let Some(v) = self.active_view() {
                    let _ = match msg {
                        "back" => v.evaluate_script("history.back()"),
                        "forward" => v.evaluate_script("history.forward()"),
                        "reload" => v.reload(),
                        _ => larp_load(v, &home),
                    };
                    let _ = v.focus();
                }
            }
            m if m.starts_with("tabnum:") => {
                if let Ok(k) = m[7..].parse::<usize>() {
                    if k >= 1 {
                        self.select(k - 1);
                    }
                }
            }
            m if m.starts_with("select:") => {
                if let Ok(id) = m[7..].parse() {
                    self.select_id(id);
                }
            }
            m if m.starts_with("close:") => {
                if let Ok(id) = m[6..].parse() {
                    return self.close(id);
                }
            }
            m if m.starts_with("nav:") => {
                let input = &m[4..];
                if !input.is_empty() {
                    let target = to_url(input, self.search_url());
                    if let Some(v) = self.active_view() {
                        let _ = larp_load(v, &target);
                        let _ = v.focus();
                    }
                }
            }
            m if m.starts_with("setting:") => {
                // From larp://settings: "setting:<key>=<json value>"
                let Some((key, value)) = m["setting:".len()..].split_once('=') else { return true };
                let value: serde_json::Value = serde_json::from_str(value).unwrap_or(serde_json::Value::Null);
                let ok = self.apply_setting(key, &value);
                if let Some(v) = self.active_view() {
                    let _ = v.evaluate_script(&format!("window.__saved({}, {ok})", js_str(key)));
                }
            }
            m if m.starts_with("settings-action:") => self.settings_action(&m["settings-action:".len()..]),
            // Import from other browsers (from larp://settings)
            m if m.starts_with("import-from:") => {
                let id = &m["import-from:".len()..];
                let Some(source) = import::sources().into_iter().find(|s| s.id == id) else { return true };
                self.to_active(&format!("window.__importMsg(true, {})", js_str(&format!("Importowanie z: {}…", source.name))));
                let (p, store) = (self.proxy.clone(), self.store.clone());
                std::thread::spawn(move || {
                    let msg = match import::read(&source) {
                        Ok((b, h)) => match store.lock() {
                            Ok(mut s) => {
                                let (nb, nh) = s.import(&b, &h);
                                (true, format!("{}: zaimportowano {nb} zakładek i {nh} stron historii", source.name))
                            }
                            Err(_) => (false, "Błąd zapisu".to_string()),
                        },
                        Err(e) => (false, format!("{}: {e}", source.name)),
                    };
                    let _ = p.send_event(UserEvent::ToActive(format!("window.__importMsg({}, {})", msg.0, js_str(&msg.1))));
                    let _ = p.send_event(UserEvent::Command("render".into()));
                });
            }
            "import-csv" => {
                let Some(path) = pick_csv(&self.window, "Wybierz plik z hasłami wyeksportowany z innej przeglądarki") else { return true };
                match import::read_password_csv(&path) {
                    Ok(list) => {
                        let n = list.len();
                        if let Ok(mut v) = self.vault.lock() {
                            for (url, user, pass) in &list {
                                if let Some(origin) = passwords::origin_of(url) {
                                    v.upsert(&origin, user, pass);
                                }
                            }
                        }
                        self.last_csv = Some(path);
                        self.to_active(&format!("window.__importCsvDone({n})"));
                    }
                    Err(e) => self.to_active(&format!("window.__importMsg(false, {})", js_str(&e))),
                }
            }
            "import-delete-csv" => {
                // The exported file holds passwords in plain text: delete it once imported.
                if let Some(p) = self.last_csv.take() {
                    let ok = std::fs::remove_file(&p).is_ok();
                    self.to_active(&format!(
                        "window.__importMsg({ok}, {})",
                        js_str(if ok { "Plik CSV usunięty" } else { "Nie udało się usunąć pliku — usuń go ręcznie" })
                    ));
                }
            }
            "render" => self.render(),
            // Task manager (larp://tasks, Shift+Esc)
            "tasks" => self.open_internal("tasks"),
            "tasks-refresh" => self.tasks_refresh(),
            m if m.starts_with("task-") => {
                let (cmd, id) = m.split_once(':').unwrap_or((m, ""));
                let Ok(id) = id.parse::<u32>() else { return true };
                let Some(i) = self.tab_index(id) else { return true };
                match cmd {
                    "task-close" => return self.close(id),
                    "task-show" => self.select(i),
                    "task-freeze" => {
                        if let (false, Some(v)) = (i == self.active, &self.tabs[i].view) {
                            memory::set_low_memory(v, true);
                            memory::suspend(v);
                            self.tabs[i].suspended = true;
                        }
                    }
                    "task-sleep" => {
                        if i != self.active {
                            self.tabs[i].view = None;
                            self.tabs[i].suspended = false;
                            self.tabs[i].loading = false;
                            self.render();
                        }
                    }
                    _ => {}
                }
            }
            // Updates
            "update-check" => self.check_updates(true),
            "update-install" => {
                let Some(u) = self.available_update.clone() else { return true };
                self.to_active("window.__updateMsg && window.__updateMsg(true, 'Pobieranie aktualizacji…')");
                let p = self.proxy.clone();
                std::thread::spawn(move || match updates::download_and_run(&u) {
                    Ok(()) => {
                        let _ = p.send_event(UserEvent::Command("quit".into()));
                    }
                    Err(e) => {
                        let js = format!("window.__updateMsg && window.__updateMsg(false, {})", js_str(&e));
                        let _ = p.send_event(UserEvent::ToActive(js));
                    }
                });
            }
            "make-default" => {
                match system::register_browser() {
                    Ok(()) => {
                        system::open_default_apps_settings();
                        self.to_active("window.__importMsg(true, 'W Ustawieniach Windows wybierz Larp Browser jako przeglądarkę')");
                    }
                    Err(e) => self.to_active(&format!("window.__importMsg(false, {})", js_str(&e))),
                }
            }
            m if m.starts_with("settings-done:") => {
                // "settings-done:<ok>:<message>" after clearing site data
                let mut parts = m["settings-done:".len()..].splitn(2, ':');
                let ok = parts.next() == Some("true");
                let text = parts.next().unwrap_or("");
                if let Some(v) = self.active_view() {
                    let _ = v.evaluate_script(&format!("window.__saved('action', {ok}, {})", js_str(text)));
                }
            }
            "settings" => self.open_internal("settings"),
            "extensions" => self.open_internal("settings#extensions"),
            // Permission answers: "perm-allow:<request>:<remember>" / "perm-block:..."
            m if m.starts_with("perm-allow:") || m.starts_with("perm-block:") => {
                let allow = m.starts_with("perm-allow:");
                let mut p = m[11..].split(':');
                let req = p.next().and_then(|s| s.parse().ok()).unwrap_or(0);
                let remember = p.next() == Some("true");
                self.answer_permission(req, allow, remember);
                self.close_popup();
                self.show_next_permission();
            }
            m if m.starts_with("perm-forget:") => {
                if let Some((origin, kind)) = m["perm-forget:".len()..].rsplit_once('|') {
                    security::forget(origin, kind);
                }
            }
            // Page tools
            "find" | "find-next" | "find-prev" | "zoom-in" | "zoom-out" | "zoom-reset" | "screenshot" | "screenshot-full"
            | "screenshot-area" | "translate" | "reader" | "pip" | "dark-site" => self.page_tool_command(msg),
            m if m.starts_with("find:") => {
                self.last_find = m[5..].to_string();
                if let Some(v) = self.active_view() {
                    let _ = v.evaluate_script(&format!("window.__larpFind && window.__larpFind({})", js_str(&m[5..])));
                }
            }
            "find-close" => {
                if let Some(v) = self.active_view() {
                    let _ = v.evaluate_script("window.__larpFindClear && window.__larpFindClear()");
                }
                self.close_popup();
            }
            m if m.starts_with("shot-full-go:") => {
                let v: Vec<f64> = m["shot-full-go:".len()..].split(':').filter_map(|s| s.parse().ok()).collect();
                if v.len() == 3 {
                    self.screenshot(v[0] as u32, Some([0.0, 0.0, v[1], v[2]]), false);
                }
            }
            m if m.starts_with("dark-mode:") => {
                self.apply_setting("dark_pages", &serde_json::Value::from(&m["dark-mode:".len()..]));
            }
            // Bookmarks bar: right-click menu ("bmmenu:<index>:<x>"), rename, open private
            m if m.starts_with("bmmenu:") => {
                let mut p = m["bmmenu:".len()..].split(':');
                let i: usize = p.next().and_then(|s| s.parse().ok()).unwrap_or(usize::MAX);
                let x = p.next().and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0).max(0.0) as u32;
                let bm = self.store.lock().ok().and_then(|s| s.bookmarks.get(i).cloned());
                if let Some(b) = bm {
                    let data = serde_json::json!({ "url": b.url, "title": b.title });
                    self.open_popup_at("bmmenu", &format!("window.showBookmarkMenu({data})"), Some((x, toolbar_height())), true);
                }
            }
            m if m.starts_with("bookmark-rename:") => {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&m["bookmark-rename:".len()..]) {
                    if let (Some(url), Some(title), Ok(mut s)) = (v["url"].as_str(), v["title"].as_str(), self.store.lock()) {
                        s.rename_bookmark(url, title);
                        s.save();
                    }
                    self.render();
                }
            }
            m if m.starts_with("openprivate:") => {
                let _ = self.new_tab_ext(&m["openprivate:".len()..], true, true);
            }
            // Tabs
            "restoretab" => self.restore_closed_tab(),
            "privatetab" => {
                let _ = self.new_tab_ext(HOME_URL, false, true);
                self.focus_url_bar();
            }
            "preview-hide" => {
                if self.popup_mode == Some("preview") {
                    self.close_popup();
                }
            }
            m if m.starts_with("tabmenu:") || m.starts_with("groupmenu:") || m.starts_with("preview:") => {
                let (cmd, arg) = m.split_once(':').unwrap_or((m, ""));
                let (id, x) = arg.split_once(':').unwrap_or((arg, "0"));
                let (Ok(id), Ok(x)) = (id.parse::<u32>(), x.parse::<f64>()) else { return true };
                let x = x.max(0.0) as u32;
                match cmd {
                    "tabmenu" => self.open_tab_menu(id, x),
                    "groupmenu" => self.open_group_menu(id, x),
                    _ => self.open_preview(id, x),
                }
            }
            m if ["mute:", "pin:", "movetab:", "duplicate:", "closeothers:", "closeright:", "group-new:", "group-add:", "group-remove:"]
                .iter()
                .any(|p| m.starts_with(p)) =>
            {
                let (cmd, arg) = m.split_once(':').unwrap_or((m, ""));
                self.tab_command(cmd, arg);
            }
            m if m.starts_with("group-") => {
                let (cmd, arg) = m.split_once(':').unwrap_or((m, ""));
                self.group_command(cmd, arg);
            }
            m if m.starts_with("ext-") => self.extension_command(m),
            "free-memory" => {
                let n = self.free_memory();
                let msg = format!("Zamrożono karty w tle: {n}");
                self.to_active(&format!("window.__saved && window.__saved('action', true, {})", js_str(&msg)));
            }
            "mem-usage" => {
                let js = format!("window.__memUsage && window.__memUsage({}, {})", memory::usage_mb(), self.ram_limit_mb());
                self.to_active(&js);
            }
            _ => {}
        }
        true
    }
}

/// Writes crashes to larp-crash.log next to the .exe (there is no console in release builds).
fn install_crash_log() {
    std::panic::set_hook(Box::new(|info| {
        let path = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("larp-crash.log")))
            .unwrap_or_else(|| "larp-crash.log".into());
        let _ = std::fs::write(path, format!("Larp Browser crashed:\n{info}\n"));
    }));
}

fn main() -> wry::Result<()> {
    install_crash_log();

    // Called by the installer: register / unregister Larp as a browser in Windows.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--register") {
        let _ = system::register_browser();
        return Ok(());
    }
    if args.iter().any(|a| a == "--unregister") {
        system::unregister_browser();
        return Ok(());
    }
    // A link / file to open (when Larp is the default browser, Windows passes it here).
    let open_url = args.iter().find_map(|a| system::arg_to_url(a));
    // Already running? Hand the link to that window and quit.
    if std::env::var("LARP_START_URL").is_err() && system::send_to_running(open_url.as_deref().unwrap_or("")) {
        return Ok(());
    }
    let user_settings = Settings::load();
    // Hardware acceleration off: start the engine without the GPU process. Has to
    // be set before the first WebView, and the same for all of them. (Keeps wry's
    // own default flags; a value set by the user in the environment wins.)
    if !user_settings.hardware_acceleration && std::env::var_os("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").is_none() {
        std::env::set_var(
            "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
            "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --disable-gpu",
        );
    }
    let sleep_after = sleep_duration(&user_settings);
    adblock::set_enabled(user_settings.adblock);
    downloads::set_folder(&user_settings.download_dir);
    TOOLBAR_H.store(
        NAV_BOTTOM + if user_settings.bookmarks_bar { BOOKMARKS_BAR } else { 0 },
        std::sync::atomic::Ordering::Relaxed,
    );

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let window_icon = tao::window::Icon::from_rgba(WINDOW_ICON_RGBA.to_vec(), 64, 64).ok();
    // No system title bar: the tabs sit at the very top and Larp draws its own
    // minimize / maximize / close buttons (like Firefox).
    let builder = WindowBuilder::new()
        .with_title("Larp Browser")
        .with_window_icon(window_icon)
        .with_inner_size(LogicalSize::new(1200.0, 800.0))
        .with_min_inner_size(LogicalSize::new(500.0, 300.0))
        .with_decorations(false);
    #[cfg(windows)]
    let builder = {
        use tao::platform::windows::WindowBuilderExtWindows;
        builder.with_undecorated_shadow(true)
    };
    let window = builder.build(&event_loop).expect("failed to create window");
    round_corners(&window);

    let size = window.inner_size().to_logical::<u32>(window.scale_factor());
    let proxy = event_loop.create_proxy();

    let p_toolbar = proxy.clone();
    let toolbar_builder = extensions_on(WebViewBuilder::new())
        .with_bounds(toolbar_rect(size.width, 0))
        .with_html(TOOLBAR_HTML.replace(
            "__LOGO__",
            &format!("data:image/png;base64,{}", base64(LOGO_SMALL_PNG)),
        ))
        .with_ipc_handler(move |req| {
            let m = req.body();
            if TOOLBAR_DENY.iter().any(|d| m.starts_with(d)) {
                eprintln!("[larp] toolbar command refused: {}", m.chars().take(40).collect::<String>());
                return;
            }
            let _ = p_toolbar.send_event(UserEvent::Command(m.clone()));
        });
    // Stop F5/Ctrl+R/zoom/right-click menu from acting on the toolbar itself.
    #[cfg(windows)]
    let toolbar_builder = toolbar_builder
        .with_browser_accelerator_keys(false)
        .with_default_context_menus(false);
    let toolbar = toolbar_builder.build_as_child(&window)?;
    let p_keys = proxy.clone();
    shortcuts::install(&toolbar, move |cmd| {
        let _ = p_keys.send_event(UserEvent::Command(cmd));
    });


    let mut browser = Browser {
        window,
        toolbar,
        tabs: Vec::new(),
        active: 0,
        next_id: 1,
        proxy,
        url_focused: false,
        modifiers: ModifiersState::default(),
        sleep_after,
        dirty: false,
        filter_rules: 0,
        store: Arc::new(Mutex::new(Store::load())),
        dropdown_height: 0,
        downloads: Vec::new(),
        parked: Vec::new(),
        vault: Arc::new(Mutex::new(Vault::load())),
        pending_login: None,
        login_candidate: None,
        pwpick_seq: 0,
        shot_token: None,
        pip_token: None,
        pending_ext: None,
        popup: None,
        minimized: false,
        popup_mode: None,
        popup_height: 100,
        popup_closed_at: Instant::now(),
        popup_anchor: None,
        groups: Vec::new(),
        next_group_id: 1,
        closed_tabs: Vec::new(),
        last_find: String::new(),
        pip: None,
        pending_perms: std::collections::VecDeque::new(),
        last_csv: None,
        available_update: None,
        settings: Arc::new(Mutex::new(user_settings.clone())),
    };

    // First tabs: LARP_START_URL (for testing), the tabs from last time, or the start page.
    let session = Session::load();
    if let Ok(urls) = std::env::var("LARP_START_URL") {
        // Comma-separated: several tabs, all loaded (used to measure memory use).
        for url in urls.split(',').filter(|u| !u.is_empty()) {
            browser.new_tab(url, true)?;
        }
    } else if user_settings.startup == "restore" && !session.tabs.is_empty() {
        // Only the active tab loads now; the others load when clicked (saves memory).
        for t in &session.tabs {
            browser.add_sleeping_tab(&t.url, &t.title);
            if let Some(last) = browser.tabs.last_mut() {
                last.pinned = t.pinned;
            }
        }
        browser.active = session.active.min(browser.tabs.len() - 1);
        browser.show_tab(browser.active);
        if let Some(v) = browser.active_view() {
            adblock::set_tracking_prevention(v, user_settings.adblock);
        }
        browser.render();
    } else if open_url.is_none() {
        let home = browser.home_url();
        browser.new_tab(&home, true)?;
    }
    // Link from the command line (e.g. clicked in another program)
    if let Some(url) = &open_url {
        browser.new_tab(url, true)?;
    }
    // Links from later launches go to this window.
    // Automatic update check (once a day, installed Larp only, if an address is set)
    if updates::installed_dir().is_some()
        && !user_settings.update_url.is_empty()
        && passwords::now().saturating_sub(user_settings.last_update_check) > 86_400
    {
        browser.check_updates(false);
    }
    let p_ext = browser.proxy.clone();
    system::listen(move |url| {
        let _ = p_ext.send_event(UserEvent::External(url));
    });

    // Test builds only: LARP_DEBUG_COMMANDS="5:cmd1;20:cmd2" runs commands
    // after N seconds (for automated tests without clicking).
    #[cfg(debug_assertions)]
    if let Ok(list) = std::env::var("LARP_DEBUG_COMMANDS") {
        let p = browser.proxy.clone();
        std::thread::spawn(move || {
            let start = Instant::now();
            for item in list.split(';') {
                let Some((secs, cmd)) = item.split_once(':') else { continue };
                let at = Duration::from_secs(secs.parse().unwrap_or(0));
                std::thread::sleep(at.saturating_sub(start.elapsed()));
                eprintln!("[larp] debug command: {cmd}");
                let _ = p.send_event(UserEvent::Command(cmd.to_string()));
            }
        });
    }

    let p_filters = browser.proxy.clone();
    filters::start_loading(move |rules| {
        let _ = p_filters.send_event(UserEvent::FiltersReady(rules));
    });
    let mut next_check = browser.next_sleep_check();
    browser.apply_dark_setting();
    security::set_https_only(user_settings.https_only);
    let main_window = browser.window.id();

    event_loop.run(move |event, target, control_flow| {
        *control_flow = ControlFlow::WaitUntil(next_check);

        match event {
            // Picture-in-picture window: closing it just closes it.
            Event::WindowEvent { window_id, event, .. } if window_id != main_window => {
                if let (WindowEvent::CloseRequested, Some((w, _))) = (&event, &browser.pip) {
                    if w.id() == window_id {
                        browser.pip = None;
                    }
                }
                if let (WindowEvent::Resized(size), Some((w, v))) = (&event, &browser.pip) {
                    if w.id() == window_id {
                        let s = size.to_logical::<u32>(w.scale_factor());
                        let _ = v.set_bounds(Rect {
                            position: LogicalPosition::new(0, 0).into(),
                            size: WryLogicalSize::new(s.width, s.height).into(),
                        });
                    }
                }
            }
            Event::UserEvent(UserEvent::Security(tab, security::SecurityEvent::Ask(mut ask))) => {
                ask.tab = tab;
                browser.pending_perms.push_back(ask);
                browser.show_next_permission();
            }
            Event::UserEvent(UserEvent::OpenPip(url)) => {
                browser.pip = None;
                let icon = tao::window::Icon::from_rgba(WINDOW_ICON_RGBA.to_vec(), 64, 64).ok();
                if let Ok(w) = WindowBuilder::new()
                    .with_title("Larp – obraz w obrazie")
                    .with_window_icon(icon)
                    .with_inner_size(LogicalSize::new(480.0, 270.0))
                    .with_always_on_top(true)
                    .build(target)
                {
                    let s = w.inner_size().to_logical::<u32>(w.scale_factor());
                    if let Ok(v) = extensions_on(WebViewBuilder::new())
                        .with_bounds(Rect {
                            position: LogicalPosition::new(0, 0).into(),
                            size: WryLogicalSize::new(s.width, s.height).into(),
                        })
                        .with_url(&url)
                        .build_as_child(&w)
                    {
                        browser.pip = Some((w, v));
                    }
                }
            }
            Event::NewEvents(StartCause::ResumeTimeReached { .. }) => {
                browser.sleep_idle_tabs();
                browser.enforce_ram_limit();
                // Release the menu window when it hasn't been used for a minute.
                if browser.popup_mode.is_none()
                    && browser.popup.is_some()
                    && browser.popup_closed_at.elapsed() > Duration::from_secs(60)
                {
                    browser.popup = None;
                }
                if let Ok(mut s) = browser.store.lock() {
                    s.save(); // history is written every few seconds, not on every page
                }
                browser.save_session();
                next_check = browser.next_sleep_check();
                *control_flow = ControlFlow::WaitUntil(next_check);
            }
            Event::MainEventsCleared => {
                if browser.dirty {
                    browser.render();
                }
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                *control_flow = ControlFlow::Exit;
            }
            Event::LoopDestroyed => {
                if let Ok(mut s) = browser.store.lock() {
                    s.save();
                }
                browser.save_session();
                system::stop_listening();
            }
            Event::UserEvent(UserEvent::TabHeap(id, mb)) => {
                if let Some(t) = browser.tabs.iter_mut().find(|t| t.id == id) {
                    t.js_heap_mb = mb;
                }
            }
            Event::UserEvent(UserEvent::UpdateChecked { result, manual }) => {
                let msg = match &result {
                    Ok(Some(u)) => (true, format!("Dostępna jest nowa wersja {} (masz {})", u.version, updates::CURRENT)),
                    Ok(None) => (true, format!("Masz najnowszą wersję ({})", updates::CURRENT)),
                    Err(e) => (false, e.clone()),
                };
                if let Ok(Some(u)) = result {
                    browser.available_update = Some(u);
                    browser.dirty = true;
                }
                if manual {
                    let js = format!(
                        "window.__updateMsg && window.__updateMsg({}, {}, {})",
                        msg.0,
                        js_str(&msg.1),
                        browser.available_update.is_some()
                    );
                    browser.to_active(&js);
                }
            }
            Event::UserEvent(UserEvent::External(url)) => {
                if !url.is_empty() {
                    let _ = browser.new_tab(&url, true);
                }
                browser.window.set_minimized(false);
                browser.window.set_focus();
            }
            // When the window is activated (Alt+Tab, taskbar), Windows focuses the outer
            // window, not the webview inside it. Put focus back where it was.
            Event::WindowEvent { event: WindowEvent::Focused(true), .. } => {
                if browser.url_focused {
                    let _ = browser.toolbar.focus();
                } else if let Some(v) = browser.active_view() {
                    let _ = v.focus();
                }
            }
            Event::WindowEvent { event: WindowEvent::ModifiersChanged(m), .. } => {
                browser.modifiers = m;
            }
            // Shortcuts pressed while the outer window itself has focus.
            Event::WindowEvent { event: WindowEvent::KeyboardInput { event, .. }, .. } => {
                if event.state == ElementState::Pressed && !event.repeat {
                    if let Some(cmd) = shortcuts::command_for(event.physical_key, browser.modifiers) {
                        if !browser.command(&cmd) {
                            *control_flow = ControlFlow::Exit;
                        }
                    }
                }
            }
            Event::WindowEvent { event: WindowEvent::Resized(_), .. } => {
                // Minimized: nothing is visible, so the active tab can save memory too.
                let minimized = browser.window.is_minimized();
                if minimized != browser.minimized {
                    browser.minimized = minimized;
                    if let Some(v) = browser.active_view() {
                        memory::set_low_memory(v, minimized);
                    }
                }
                if minimized {
                    return;
                }
                let (w, h) = browser.logical_size();
                // Maximized: no resize edges, and the maximize button shows "restore".
                let js = format!("window.__larpMaximized = {}", browser.window.is_maximized());
                let _ = browser.toolbar.evaluate_script(&format!("{js}; window.setMaximized && window.setMaximized()"));
                if let Some(v) = browser.active_view() {
                    let _ = v.evaluate_script(&js);
                }
                let _ = browser.toolbar.set_bounds(toolbar_rect(w, browser.dropdown_height));
                for v in browser.tabs.iter().filter_map(|t| t.view.as_ref()) {
                    let _ = v.set_bounds(content_rect(w, h));
                }
                if let (Some(_), Some(p)) = (browser.popup_mode, &browser.popup) {
                    let _ = p.set_bounds(browser.popup_rect());
                }
            }
            Event::UserEvent(UserEvent::Command(msg)) => {
                if !browser.command(&msg) {
                    *control_flow = ControlFlow::Exit;
                }
            }
            Event::UserEvent(UserEvent::OpenFromPage { tab, url }) => {
                let opener_internal = browser.tabs.iter().find(|t| t.id == tab).is_some_and(|t| is_internal(&t.url));
                if is_internal(&url) && !opener_internal {
                    eprintln!("[larp] blocked: a web page tried to open {url} in a new tab");
                } else {
                    let private = browser.tabs.iter().find(|t| t.id == tab).is_some_and(|t| t.private);
                    let _ = browser.new_tab_ext(&url, true, private);
                }
            }
            Event::UserEvent(UserEvent::PageLoad { tab, url, finished }) => {
                if let Some(t) = browser.tabs.iter_mut().find(|t| t.id == tab) {
                    if !finished && t.url != url {
                        t.blocked = 0; // new page, restart the counter
                        t.title.clear(); // the new page's title arrives separately
                    }
                    if finished {
                        if url.starts_with("http") {
                            t.loaded_page = true;
                        }
                        if let (false, Ok(mut s)) = (t.private, browser.store.lock()) {
                            s.add_visit(&url, &t.title);
                        }
                    }
                    t.url = url;
                    t.loading = !finished;
                    if !finished {
                        t.reader_ok = false;
                    }
                    browser.dirty = true;
                    // new page: its site's zoom, forced dark mode
                    browser.apply_site_settings(tab);
                    // after a login form: the page moved on -> ask "save password?"
                    let now_url = browser.tabs.iter().find(|t| t.id == tab).map(|t| t.url.clone()).unwrap_or_default();
                    browser.maybe_offer_save(tab, &now_url);
                }
            }
            Event::UserEvent(UserEvent::TitleChanged { tab, title }) => {
                if let Some(t) = browser.tabs.iter_mut().find(|t| t.id == tab) {
                    if let (false, Ok(mut s)) = (t.private, browser.store.lock()) {
                        s.set_title(&t.url, &title);
                    }
                    t.title = title;
                    browser.dirty = true;
                }
            }
            Event::UserEvent(UserEvent::Download(e)) => browser.download_event(e),
            Event::UserEvent(UserEvent::ToActive(js)) => {
                #[cfg(debug_assertions)]
                eprintln!("[larp] to page: {}", js.chars().take(300).collect::<String>());
                if let Some(v) = browser.active_view() {
                    let _ = v.evaluate_script(&js);
                }
            }
            Event::UserEvent(UserEvent::ExtensionDownloaded { result, tab }) => match (result, tab) {
                (Ok(folder), tab) => browser.confirm_extension(folder, tab),
                (Err(e), Some(t)) => {
                    if let Some(v) = browser.tabs.iter().find(|x| x.id == t).and_then(|x| x.view.as_ref()) {
                        let _ = v.evaluate_script(&format!("window.__larpStoreResult(false, {})", js_str(&e)));
                    }
                }
                (Err(e), None) => browser.to_active(&format!("window.__extMsg(false, {})", js_str(&e))),
            },
            Event::UserEvent(UserEvent::TabFx(id, fx)) => {
                if let Some(t) = browser.tabs.iter_mut().find(|t| t.id == id) {
                    match fx {
                        tabfx::TabFx::Favicon(uri) => {
                            if !t.private {
                                if let Ok(mut s) = browser.store.lock() {
                                    s.set_favicon(&t.url, &uri);
                                }
                            }
                            t.favicon = uri;
                        }
                        tabfx::TabFx::Audio(on) => t.audible = on,
                        tabfx::TabFx::Muted(m) => t.muted = m,
                        tabfx::TabFx::Source(url) => {
                            // Address changed without a reload (YouTube, ...): show it, remember it.
                            if url != t.url && !url.is_empty() {
                                if !t.loading && !t.private {
                                    if let Ok(mut s) = browser.store.lock() {
                                        s.add_visit(&url, &t.title);
                                    }
                                }
                                t.url = url;
                            }
                        }
                    }
                    browser.dirty = true;
                    let now_url = t.url.clone();
                    browser.maybe_offer_save(id, &now_url);
                }
            }
            Event::UserEvent(UserEvent::Preview(id, img)) => {
                if let Some(t) = browser.tabs.iter_mut().find(|t| t.id == id) {
                    t.preview = Some(img);
                }
            }
            Event::UserEvent(UserEvent::ToTab(t, js)) => {
                if let Some(v) = browser.tabs.iter().find(|x| x.id == t).and_then(|x| x.view.as_ref()) {
                    let _ = v.evaluate_script(&js);
                }
            }
            Event::UserEvent(UserEvent::PageMessage { tab, msg, source }) => {
                if msg.starts_with("pw-") {
                    browser.password_message(tab, &msg, &source);
                } else if msg.starts_with("ext-store-install") {
                    browser.store_install(tab, &msg, &source);
                } else if msg.starts_with("find-result:") || msg == "reader-available" || msg.starts_with("shot-area:") || msg.starts_with("pip-info:") {
                    browser.page_tool_message(tab, &msg);
                } else {
                    browser.page_message(tab, &msg);
                }
            }
            Event::UserEvent(UserEvent::FiltersReady(rules)) => {
                browser.filter_rules = rules;
                browser.dirty = true;
            }
            Event::UserEvent(UserEvent::Blocked { tab }) => {
                adblock::count_blocked();
                if let Some(t) = browser.tabs.iter_mut().find(|t| t.id == tab) {
                    t.blocked += 1;
                    #[cfg(debug_assertions)]
                    eprintln!("[larp] blocked request in tab {tab} (total {})", t.blocked);
                    browser.dirty = true;
                }
            }
            _ => {}
        }
    });
}

//! File downloads.
//!
//! WebView2 does the actual downloading (into the user's Downloads folder).
//! Larp hides Edge's own download pop-up and reports progress to its own
//! downloads panel instead, with cancel / open / show-in-folder.

use serde::Serialize;
use std::path::Path;
use wry::WebView;

#[derive(Serialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Active,
    Done,
    Cancelled,
    Failed,
}

/// One download as shown in the panel.
#[derive(Serialize, Clone)]
pub struct Download {
    pub id: u32,
    /// Tab the download started in (its webview must stay alive until it ends).
    #[serde(skip)]
    pub tab: u32,
    pub url: String,
    pub path: String,
    pub name: String,
    pub received: i64,
    /// -1 when the server doesn't say how big the file is.
    pub total: i64,
    pub state: State,
    /// Why it failed (Polish, for the panel).
    pub error: String,
}

/// Reported from WebView2 to the event loop.
pub enum Event {
    Started(Download),
    Progress { id: u32, received: i64, total: i64 },
    Finished { id: u32, state: State, error: String },
    /// A page tried to download an extension (.crx): Larp installs it instead.
    Extension { url: String, tab: u32 },
}

/// Is this download a browser extension package?
pub fn is_extension(url: &str, path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".crx")
        || url.contains("clients2.google.com/service/update2/crx")
        || url.contains("clients2.googleusercontent.com/crx/")
}

pub fn file_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

/// Opens a downloaded file with its default program.
pub fn open_file(path: &str) {
    if Path::new(path).exists() {
        let _ = std::process::Command::new("explorer").arg(path).spawn();
    }
}

/// Opens Explorer with the file selected.
pub fn show_in_folder(path: &str) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // explorer wants exactly: /select,"C:\path\file" (it can't parse it as normal args)
        let _ = std::process::Command::new("explorer")
            .raw_arg(format!("/select,\"{path}\""))
            .spawn();
    }
}

/// Opens the folder downloads go to.
pub fn open_folder(dir: &Path) {
    let _ = std::process::Command::new("explorer").arg(dir).spawn();
}

/// Folder chosen in the settings (empty = WebView2's default, the Downloads folder).
static FOLDER: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

pub fn set_folder(dir: &str) {
    if let Ok(mut f) = FOLDER.lock() {
        *f = dir.to_string();
    }
}

/// Where a new download should be saved, if the user picked a folder.
/// Picks "name (1).ext", "name (2).ext"... if the file already exists.
fn target_path(default_path: &str) -> Option<std::path::PathBuf> {
    let dir = FOLDER.lock().ok()?.clone();
    if dir.is_empty() {
        return None;
    }
    let dir = std::path::PathBuf::from(dir);
    let name = Path::new(default_path).file_name()?.to_string_lossy().into_owned();
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.clone(), String::new()),
    };
    let mut candidate = dir.join(&name);
    let mut n = 1;
    while candidate.exists() {
        candidate = dir.join(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    Some(candidate)
}

pub fn default_folder() -> std::path::PathBuf {
    std::env::var_os("USERPROFILE")
        .map(|p| std::path::PathBuf::from(p).join("Downloads"))
        .unwrap_or_else(std::env::temp_dir)
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant};
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::{
        take_pwstr, BytesReceivedChangedEventHandler, DownloadStartingEventHandler,
        StateChangedEventHandler,
    };
    use windows::core::{Interface, PWSTR};
    use wry::WebViewExtWindows;

    static NEXT_ID: AtomicU32 = AtomicU32::new(1);

    thread_local! {
        /// Running downloads, so they can be cancelled. WebView2 objects live on the UI thread.
        static OPS: RefCell<HashMap<u32, ICoreWebView2DownloadOperation>> = RefCell::new(HashMap::new());
    }

    fn reason_text(r: COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON) -> &'static str {
        match r {
            COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_DISCONNECTED
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_FAILED
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_TIMEOUT
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_SERVER_DOWN => "Błąd sieci",
            COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_NO_SPACE => "Brak miejsca na dysku",
            COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_ACCESS_DENIED => "Brak dostępu do pliku",
            COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_MALICIOUS
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_SECURITY_CHECK_FAILED => {
                "Zablokowano: plik może być niebezpieczny"
            }
            COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_BLOCKED_BY_POLICY => "Zablokowane przez zasady systemu",
            COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_FORBIDDEN
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_UNAUTHORIZED => "Serwer odmówił dostępu",
            COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_CANCELED => "Anulowano",
            COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_SHUTDOWN => "Przerwano przy zamykaniu",
            _ => "Pobieranie nie powiodło się",
        }
    }

    pub fn install(view: &WebView, tab: u32, report: impl Fn(Event) + Clone + 'static) {
        let result: windows::core::Result<()> = unsafe {
            (|| {
                let core = view.webview().cast::<ICoreWebView2_4>()?;
                let handler = DownloadStartingEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    // Hide Edge's download pop-up; Larp shows its own panel.
                    args.SetHandled(true)?;
                    let op = args.DownloadOperation()?;

                    let mut p = PWSTR::null();
                    args.ResultFilePath(&mut p)?;
                    let mut path = take_pwstr(p);
                    // Folder from the settings, if one was chosen
                    if let Some(target) = target_path(&path) {
                        let t = target.to_string_lossy().into_owned();
                        args.SetResultFilePath(&windows::core::HSTRING::from(t.as_str()))?;
                        path = t;
                    }
                    let mut u = PWSTR::null();
                    op.Uri(&mut u)?;
                    let url = take_pwstr(u);
                    // Extension packages can't be downloaded as files in WebView2
                    // ("network error"); cancel and let Larp install it instead.
                    if is_extension(&url, &path) {
                        args.SetCancel(true)?;
                        report(Event::Extension { url, tab });
                        return Ok(());
                    }
                    let mut total = 0i64;
                    op.TotalBytesToReceive(&mut total)?;

                    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
                    report(Event::Started(Download {
                        id,
                        tab,
                        url,
                        name: file_name(&path),
                        path,
                        received: 0,
                        total,
                        state: State::Active,
                        error: String::new(),
                    }));

                    // Progress, at most 4 updates a second.
                    let r = report.clone();
                    let mut last = Instant::now() - Duration::from_secs(1);
                    let progress = BytesReceivedChangedEventHandler::create(Box::new(move |op, _| {
                        let Some(op) = op else { return Ok(()) };
                        if last.elapsed() >= Duration::from_millis(250) {
                            last = Instant::now();
                            let (mut received, mut total) = (0i64, 0i64);
                            op.BytesReceived(&mut received)?;
                            op.TotalBytesToReceive(&mut total)?;
                            r(Event::Progress { id, received, total });
                        }
                        Ok(())
                    }));
                    let mut t1 = 0i64;
                    op.add_BytesReceivedChanged(&progress, &mut t1)?;

                    // Finished / cancelled / failed
                    let r = report.clone();
                    let state_changed = StateChangedEventHandler::create(Box::new(move |op, _| {
                        let Some(op) = op else { return Ok(()) };
                        let mut st = COREWEBVIEW2_DOWNLOAD_STATE::default();
                        op.State(&mut st)?;
                        let (state, error) = match st {
                            COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED => (State::Done, String::new()),
                            COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED => {
                                let mut reason = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON::default();
                                op.InterruptReason(&mut reason)?;
                                let state = if reason == COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_CANCELED {
                                    State::Cancelled
                                } else {
                                    State::Failed
                                };
                                (state, reason_text(reason).to_string())
                            }
                            _ => return Ok(()), // still running (e.g. resumed)
                        };
                        let (mut received, mut total) = (0i64, 0i64);
                        let _ = op.BytesReceived(&mut received);
                        let _ = op.TotalBytesToReceive(&mut total);
                        r(Event::Progress { id, received, total });
                        r(Event::Finished { id, state, error });
                        OPS.with(|o| o.borrow_mut().remove(&id));
                        Ok(())
                    }));
                    let mut t2 = 0i64;
                    op.add_StateChanged(&state_changed, &mut t2)?;

                    OPS.with(|o| o.borrow_mut().insert(id, op));
                    Ok(())
                }));
                let mut token = 0i64;
                core.add_DownloadStarting(&handler, &mut token)?;
                Ok(())
            })()
        };
        if let Err(e) = result {
            eprintln!("[larp] downloads setup failed: {e}");
        }
    }

    pub fn cancel(id: u32) {
        OPS.with(|o| {
            if let Some(op) = o.borrow().get(&id) {
                unsafe {
                    let _ = op.Cancel();
                }
            }
        });
    }
}

#[cfg(windows)]
pub use win::{cancel, install};

#[cfg(not(windows))]
pub fn install(_view: &WebView, _tab: u32, _report: impl Fn(Event) + Clone + 'static) {}
#[cfg(not(windows))]
pub fn cancel(_id: u32) {}

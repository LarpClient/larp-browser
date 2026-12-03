//! Ad and tracker blocking.
//!
//! Layers:
//! 1. WebView2's built-in tracking prevention, set to "strict".
//! 2. Every request is checked against the full filter lists (see filters.rs)
//!    and blocked ones are answered with an empty 403 before they leave the
//!    computer. While the lists are still loading, the small built-in
//!    `blocklist.txt` is used instead.
//! 3. Element hiding (cosmetic filters) is done per page, see main.rs.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use wry::WebView;

const BLOCKLIST: &str = include_str!("blocklist.txt");

/// Global on/off switch (shield button in the toolbar).
static ENABLED: AtomicBool = AtomicBool::new(true);

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// Ads and trackers blocked since Larp started (shown on the home page).
static BLOCKED_TOTAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn count_blocked() {
    BLOCKED_TOTAL.fetch_add(1, Ordering::Relaxed);
}

pub fn blocked_total() -> u64 {
    BLOCKED_TOTAL.load(Ordering::Relaxed)
}

/// Blocked domains, parsed once from blocklist.txt.
pub fn domains() -> &'static HashSet<&'static str> {
    static DOMAINS: OnceLock<HashSet<&'static str>> = OnceLock::new();
    DOMAINS.get_or_init(|| {
        BLOCKLIST
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#') && !l.contains('/'))
            .collect()
    })
}

/// Host part of a URL ("https://ads.example.com:443/x" -> "ads.example.com").
fn host_of(url: &str) -> Option<&str> {
    let rest = url.split_once("://")?.1;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    let authority = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    Some(authority.split(':').next().unwrap_or(authority))
}

/// True if the URL's host or any parent domain is on the blocklist.
pub fn is_blocked(url: &str) -> bool {
    let Some(host) = host_of(url) else { return false };
    let host = host.to_ascii_lowercase();
    let list = domains();
    let mut h = host.as_str();
    loop {
        if list.contains(h) {
            return true;
        }
        match h.find('.') {
            Some(i) => h = &h[i + 1..],
            None => return false,
        }
    }
}

/// Hooks request blocking into a tab's webview. `on_blocked` runs for every
/// blocked request (used for the counter on the shield button).
#[cfg(windows)]
pub fn install(view: &WebView, on_blocked: impl Fn() + 'static) {
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::{take_pwstr, WebResourceRequestedEventHandler};
    use windows::core::{Interface, HSTRING, PWSTR};
    use windows::Win32::System::Com::IStream;
    use wry::WebViewExtWindows;

    /// WebView2 resource kind -> request type name used by filter lists.
    fn request_type(ctx: COREWEBVIEW2_WEB_RESOURCE_CONTEXT) -> &'static str {
        match ctx {
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT => "document",
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_STYLESHEET => "stylesheet",
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE => "image",
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA => "media",
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FONT => "font",
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT => "script",
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST
            | COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH
            | COREWEBVIEW2_WEB_RESOURCE_CONTEXT_EVENT_SOURCE => "xmlhttprequest",
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_WEBSOCKET => "websocket",
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_PING => "ping",
            _ => "other",
        }
    }

    let result: windows::core::Result<()> = unsafe {
        (|| {
            let core = view.webview();
            // Look at every request. The newer API also covers iframes and workers.
            let filter = HSTRING::from("*");
            match core.cast::<ICoreWebView2_22>() {
                Ok(c) => c.AddWebResourceRequestedFilterWithRequestSourceKinds(
                    &filter,
                    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                    COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
                )?,
                Err(_) => core.AddWebResourceRequestedFilter(&filter, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?,
            }

            let env = core.cast::<ICoreWebView2_2>()?.Environment()?;
            let handler = WebResourceRequestedEventHandler::create(Box::new(move |sender, args| {
                let Some(args) = args else { return Ok(()) };
                if !enabled() {
                    return Ok(());
                }
                let mut uri = PWSTR::null();
                args.Request()?.Uri(&mut uri)?;
                let uri = take_pwstr(uri);
                if !(uri.starts_with("http://") || uri.starts_with("https://") || uri.starts_with("ws")) {
                    return Ok(());
                }
                let mut ctx = COREWEBVIEW2_WEB_RESOURCE_CONTEXT::default();
                args.ResourceContext(&mut ctx)?;
                let mut kind = request_type(ctx);
                let source = match &sender {
                    Some(wv) => {
                        let mut s = PWSTR::null();
                        wv.Source(&mut s)?;
                        take_pwstr(s)
                    }
                    None => String::new(),
                };
                if kind == "document" {
                    // Never block the page itself, only what it loads. Other
                    // documents are iframes (a common way to show ads).
                    if uri == source {
                        return Ok(());
                    }
                    kind = "subdocument";
                }
                let block = crate::filters::should_block(&uri, &source, kind)
                    .unwrap_or_else(|| is_blocked(&uri));
                if block {
                    let response = env.CreateWebResourceResponse(
                        None::<&IStream>,
                        403,
                        &HSTRING::from("Blocked by Larp"),
                        &HSTRING::new(),
                    )?;
                    args.SetResponse(&response)?;
                    on_blocked();
                }
                Ok(())
            }));
            let mut token = 0i64;
            core.add_WebResourceRequested(&handler, &mut token)?;
            Ok(())
        })()
    };
    if let Err(e) = result {
        eprintln!("[larp] adblock setup failed: {e}");
    }
}

#[cfg(not(windows))]
pub fn install(_view: &WebView, _on_blocked: impl Fn() + 'static) {}

/// Sets WebView2's built-in tracking prevention (shared by all tabs).
#[cfg(windows)]
pub fn set_tracking_prevention(view: &WebView, strict: bool) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2Profile3, ICoreWebView2_13, COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_BALANCED,
        COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_STRICT,
    };
    use windows::core::Interface;
    use wry::WebViewExtWindows;

    unsafe {
        let Ok(core) = view.webview().cast::<ICoreWebView2_13>() else { return };
        let Ok(profile) = core.Profile() else { return };
        if let Ok(p3) = profile.cast::<ICoreWebView2Profile3>() {
            let level = if strict {
                COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_STRICT
            } else {
                COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_BALANCED
            };
            let _ = p3.SetPreferredTrackingPreventionLevel(level);
        }
    }
}

#[cfg(not(windows))]
pub fn set_tracking_prevention(_view: &WebView, _strict: bool) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_listed_domains_and_subdomains() {
        assert!(is_blocked("https://doubleclick.net/x"));
        assert!(is_blocked("https://stats.g.doubleclick.net/collect?v=1"));
        assert!(is_blocked("https://www.google-analytics.com/analytics.js"));
        assert!(is_blocked("https://user@ads.criteo.com:8443/a"));
    }

    #[test]
    fn allows_normal_sites() {
        assert!(!is_blocked("https://www.google.com/"));
        assert!(!is_blocked("https://notdoubleclick.net/"));
        assert!(!is_blocked("https://en.wikipedia.org/wiki/Ad"));
        assert!(!is_blocked("about:blank"));
    }
}

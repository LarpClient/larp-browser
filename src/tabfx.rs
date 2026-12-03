//! Per-tab WebView2 extras: favicon, sound / mute, address changes inside
//! single-page apps, and DevTools-protocol calls (previews, screenshots).

use wry::WebView;

pub enum TabFx {
    /// The page's icon changed (an http(s) address, may be empty).
    Favicon(String),
    /// The page started / stopped playing sound.
    Audio(bool),
    Muted(bool),
    /// Address changed (also for single-page apps like YouTube that never reload).
    Source(String),
}

#[cfg(windows)]
mod win {
    use super::*;
    use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2_15, ICoreWebView2_8};
    use webview2_com::{
        take_pwstr, CallDevToolsProtocolMethodCompletedHandler, FaviconChangedEventHandler,
        IsDocumentPlayingAudioChangedEventHandler, IsMutedChangedEventHandler, SourceChangedEventHandler,
    };
    use windows::core::{Interface, BOOL, HSTRING, PWSTR};
    use wry::WebViewExtWindows;

    pub fn install(view: &WebView, report: impl Fn(TabFx) + Clone + 'static) {
        let core = view.webview();
        unsafe {
            let mut token = 0i64;
            if let Ok(c15) = core.cast::<ICoreWebView2_15>() {
                let r = report.clone();
                let h = FaviconChangedEventHandler::create(Box::new(move |wv, _| {
                    if let Some(c) = wv.and_then(|w| w.cast::<ICoreWebView2_15>().ok()) {
                        let mut p = PWSTR::null();
                        c.FaviconUri(&mut p)?;
                        r(TabFx::Favicon(take_pwstr(p)));
                    }
                    Ok(())
                }));
                let _ = c15.add_FaviconChanged(&h, &mut token);
            }
            if let Ok(c8) = core.cast::<ICoreWebView2_8>() {
                let r = report.clone();
                let h = IsDocumentPlayingAudioChangedEventHandler::create(Box::new(move |wv, _| {
                    if let Some(c) = wv.and_then(|w| w.cast::<ICoreWebView2_8>().ok()) {
                        let mut b = BOOL::default();
                        c.IsDocumentPlayingAudio(&mut b)?;
                        r(TabFx::Audio(b.as_bool()));
                    }
                    Ok(())
                }));
                let _ = c8.add_IsDocumentPlayingAudioChanged(&h, &mut token);
                let r = report.clone();
                let h = IsMutedChangedEventHandler::create(Box::new(move |wv, _| {
                    if let Some(c) = wv.and_then(|w| w.cast::<ICoreWebView2_8>().ok()) {
                        let mut b = BOOL::default();
                        c.IsMuted(&mut b)?;
                        r(TabFx::Muted(b.as_bool()));
                    }
                    Ok(())
                }));
                let _ = c8.add_IsMutedChanged(&h, &mut token);
            }
            let r = report.clone();
            let h = SourceChangedEventHandler::create(Box::new(move |wv, _| {
                if let Some(w) = wv {
                    let mut p = PWSTR::null();
                    w.Source(&mut p)?;
                    r(TabFx::Source(take_pwstr(p)));
                }
                Ok(())
            }));
            let _ = core.add_SourceChanged(&h, &mut token);
        }
    }

    pub fn set_muted(view: &WebView, muted: bool) {
        unsafe {
            if let Ok(c8) = view.webview().cast::<ICoreWebView2_8>() {
                let _ = c8.SetIsMuted(muted);
            }
        }
    }

    /// Calls a Chrome DevTools Protocol method; `done` gets the JSON answer.
    pub fn cdp(view: &WebView, method: &str, params: &str, done: impl FnOnce(Result<String, String>) + 'static) {
        unsafe {
            let h = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |hr, json| {
                done(match hr {
                    Ok(()) => Ok(json),
                    Err(e) => Err(e.to_string()),
                });
                Ok(())
            }));
            if let Err(e) =
                view.webview().CallDevToolsProtocolMethod(&HSTRING::from(method), &HSTRING::from(params), &h)
            {
                eprintln!("[larp] devtools {method}: {e}");
            }
        }
    }
}

#[cfg(windows)]
pub use win::{cdp, install, set_muted};

#[cfg(not(windows))]
pub fn install(_view: &WebView, _report: impl Fn(TabFx) + Clone + 'static) {}
#[cfg(not(windows))]
pub fn set_muted(_view: &WebView, _muted: bool) {}
#[cfg(not(windows))]
pub fn cdp(_view: &WebView, _m: &str, _p: &str, done: impl FnOnce(Result<String, String>) + 'static) {
    done(Err("unsupported".into()))
}

/// Small JPEG of what the tab shows (for the hover preview), as a data: URL.
pub fn capture_preview(view: &WebView, done: impl FnOnce(Option<String>) + 'static) {
    cdp(
        view,
        "Page.captureScreenshot",
        r#"{"format":"jpeg","quality":45,"optimizeForSpeed":true}"#,
        move |r| {
            let data = r
                .ok()
                .and_then(|j| serde_json::from_str::<serde_json::Value>(&j).ok())
                .and_then(|v| v["data"].as_str().map(|d| format!("data:image/jpeg;base64,{d}")));
            done(data);
        },
    );
}

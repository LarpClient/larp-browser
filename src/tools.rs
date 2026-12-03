//! Page tools: screenshots (saved to Pictures\Larp + copied to the clipboard),
//! dark colour scheme for pages, zoom steps, translation link.

use std::path::PathBuf;
use wry::WebView;

/// Zoom steps for Ctrl +/- (like Chrome / Firefox).
pub const ZOOM_STEPS: &[f64] = &[0.33, 0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0];

pub fn zoom_step(current: f64, dir: i32) -> f64 {
    let i = ZOOM_STEPS
        .iter()
        .position(|&z| z >= current - 0.001)
        .unwrap_or(ZOOM_STEPS.len() - 1) as i32;
    let i = if dir > 0 && (ZOOM_STEPS[i as usize] - current).abs() < 0.001 { i + 1 } else if dir > 0 { i } else { i - 1 };
    ZOOM_STEPS[i.clamp(0, ZOOM_STEPS.len() as i32 - 1) as usize]
}

pub fn host_of(url: &str) -> String {
    url.split("://").nth(1).and_then(|r| r.split(['/', '?', '#']).next()).unwrap_or("").to_ascii_lowercase()
}

/// Google Translate view of a page, in Polish.
pub fn translate_url(url: &str) -> String {
    let enc: String = url
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect();
    format!("https://translate.google.com/translate?sl=auto&tl=pl&hl=pl&u={enc}")
}

pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let bytes: Vec<u8> = s.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=').collect();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for chunk in bytes.chunks(4) {
        let mut n = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            n |= val(c)? << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if chunk.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(n as u8);
        }
    }
    Some(out)
}

/// Pictures\Larp (created if needed).
pub fn screenshot_dir() -> PathBuf {
    let pictures = known_pictures().unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join("Pictures")
    });
    let dir = pictures.join("Larp");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

#[cfg(windows)]
fn known_pictures() -> Option<PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Pictures, SHGetKnownFolderPath, KNOWN_FOLDER_FLAG};
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Pictures, KNOWN_FOLDER_FLAG(0), None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as _));
        s.map(PathBuf::from)
    }
}

#[cfg(not(windows))]
fn known_pictures() -> Option<PathBuf> {
    None
}

/// Local date-time for file names: 2026-12-02 01-23-45
fn stamp() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64;
    let secs = secs + local_offset_secs();
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}-{:02}-{:02}", tod / 3600, tod / 60 % 60, tod % 60)
}

#[cfg(windows)]
fn local_offset_secs() -> i64 {
    use windows::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
    unsafe {
        let mut tz = TIME_ZONE_INFORMATION::default();
        let r = GetTimeZoneInformation(&mut tz);
        // 2 = daylight saving time in effect
        let bias = tz.Bias + if r == 2 { tz.DaylightBias } else { tz.StandardBias };
        -(bias as i64) * 60
    }
}

#[cfg(not(windows))]
fn local_offset_secs() -> i64 {
    0
}

/// Saves PNG bytes as a screenshot file and copies the image to the clipboard.
/// Returns the file path.
pub fn save_screenshot(png: &[u8]) -> Result<PathBuf, String> {
    let path = screenshot_dir().join(format!("Larp {}.png", stamp()));
    std::fs::write(&path, png).map_err(|e| format!("Nie można zapisać zrzutu: {e}"))?;
    #[cfg(windows)]
    let _ = copy_png_to_clipboard(png);
    Ok(path)
}

/// Clipboard wants a bitmap (CF_DIB): decode the PNG and write BGRA rows bottom-up.
#[cfg(windows)]
fn copy_png_to_clipboard(png_bytes: &[u8]) -> Result<(), String> {
    use windows::Win32::Foundation::{HANDLE, HGLOBAL};
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

    let decoder = png::Decoder::new(std::io::Cursor::new(png_bytes));
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let (w, h) = (info.width as usize, info.height as usize);
    let channels = match info.color_type {
        png::ColorType::Rgba => 4,
        png::ColorType::Rgb => 3,
        _ => return Err("unsupported png".into()),
    };
    if info.bit_depth != png::BitDepth::Eight {
        return Err("unsupported png depth".into());
    }
    // BITMAPINFOHEADER (40 bytes) + 32-bit pixels, bottom-up
    let mut dib = Vec::with_capacity(40 + w * h * 4);
    dib.extend(40u32.to_le_bytes());
    dib.extend((w as i32).to_le_bytes());
    dib.extend((h as i32).to_le_bytes());
    dib.extend(1u16.to_le_bytes());
    dib.extend(32u16.to_le_bytes());
    dib.extend(0u32.to_le_bytes()); // BI_RGB
    dib.extend(((w * h * 4) as u32).to_le_bytes());
    dib.extend([0u8; 16]);
    for row in (0..h).rev() {
        let line = &buf[row * info.line_size..row * info.line_size + w * channels];
        for px in line.chunks(channels) {
            dib.extend([px[2], px[1], px[0], 255]);
        }
    }
    unsafe {
        let mem: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, dib.len()).map_err(|e| e.to_string())?;
        let ptr = GlobalLock(mem) as *mut u8;
        if ptr.is_null() {
            return Err("GlobalLock".into());
        }
        std::ptr::copy_nonoverlapping(dib.as_ptr(), ptr, dib.len());
        let _ = GlobalUnlock(mem);
        OpenClipboard(None).map_err(|e| e.to_string())?;
        let _ = EmptyClipboard();
        let r = SetClipboardData(8 /* CF_DIB */, Some(HANDLE(mem.0)));
        let _ = CloseClipboard();
        r.map(|_| ()).map_err(|e| e.to_string())
    }
}

/// Pages' colour scheme: dark (sites with a dark look use it) or the system's.
#[cfg(windows)]
pub fn set_dark_scheme(view: &WebView, dark: bool) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2_13, COREWEBVIEW2_PREFERRED_COLOR_SCHEME_AUTO, COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK,
    };
    use windows::core::Interface;
    use wry::WebViewExtWindows;
    unsafe {
        if let Ok(p) = view.webview().cast::<ICoreWebView2_13>().and_then(|c| c.Profile()) {
            let _ = p.SetPreferredColorScheme(if dark {
                COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK
            } else {
                COREWEBVIEW2_PREFERRED_COLOR_SCHEME_AUTO
            });
        }
    }
}

#[cfg(not(windows))]
pub fn set_dark_scheme(_view: &WebView, _dark: bool) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_steps_move_one_step() {
        assert_eq!(zoom_step(1.0, 1), 1.1);
        assert_eq!(zoom_step(1.0, -1), 0.9);
        assert_eq!(zoom_step(3.0, 1), 3.0);
        assert_eq!(zoom_step(0.33, -1), 0.33);
        assert_eq!(zoom_step(1.05, 1), 1.1);
    }

    #[test]
    fn base64_roundtrip() {
        assert_eq!(base64_decode("SGVsbG8=").unwrap(), b"Hello");
        assert_eq!(base64_decode("TGFycA==").unwrap(), b"Larp");
    }
}

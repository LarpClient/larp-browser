//! Windows integration:
//! - Larp as the default browser (registered for the current user; Windows
//!   then lets you pick it in Settings -> Apps -> Default apps).
//! - One Larp at a time: opening a link while Larp runs sends it to the open
//!   window instead of starting a second copy.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;

const PROG_ID: &str = "LarpHTML";
const CLIENT_KEY: &str = r"Software\Clients\StartMenuInternet\LarpBrowser";
pub const APP_NAME: &str = "Larp Browser";

/// Registers Larp as a browser Windows can choose (current user, no admin).
#[cfg(windows)]
pub fn register_browser() -> Result<(), String> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe = exe.display().to_string();
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let e = |r: std::io::Result<()>| r.map_err(|e| e.to_string());

    // ProgID: how Windows opens a link with Larp
    let (cls, _) = hkcu.create_subkey(format!(r"Software\Classes\{PROG_ID}")).map_err(|e| e.to_string())?;
    e(cls.set_value("", &"Larp Browser HTML"))?;
    e(cls.set_value("FriendlyTypeName", &"Strona internetowa (Larp)"))?;
    let (icon, _) = cls.create_subkey("DefaultIcon").map_err(|e| e.to_string())?;
    e(icon.set_value("", &format!("{exe},0")))?;
    let (cmd, _) = cls.create_subkey(r"shell\open\command").map_err(|e| e.to_string())?;
    e(cmd.set_value("", &format!("\"{exe}\" \"%1\"")))?;
    let (app, _) = cls.create_subkey("Application").map_err(|e| e.to_string())?;
    e(app.set_value("ApplicationName", &APP_NAME))?;
    e(app.set_value("ApplicationIcon", &format!("{exe},0")))?;
    e(app.set_value("ApplicationCompany", &"Larp"))?;

    // Client + capabilities (what shows in Default apps)
    let (client, _) = hkcu.create_subkey(CLIENT_KEY).map_err(|e| e.to_string())?;
    e(client.set_value("", &APP_NAME))?;
    let (ci, _) = client.create_subkey("DefaultIcon").map_err(|e| e.to_string())?;
    e(ci.set_value("", &format!("{exe},0")))?;
    let (cc, _) = client.create_subkey(r"shell\open\command").map_err(|e| e.to_string())?;
    e(cc.set_value("", &format!("\"{exe}\"")))?;
    let (caps, _) = client.create_subkey("Capabilities").map_err(|e| e.to_string())?;
    e(caps.set_value("ApplicationName", &APP_NAME))?;
    e(caps.set_value("ApplicationDescription", &"Lekka przeglądarka. Szybka, prywatna, bez reklam."))?;
    e(caps.set_value("ApplicationIcon", &format!("{exe},0")))?;
    let (urls, _) = caps.create_subkey("URLAssociations").map_err(|e| e.to_string())?;
    for scheme in ["http", "https"] {
        e(urls.set_value(scheme, &PROG_ID))?;
    }
    let (files, _) = caps.create_subkey("FileAssociations").map_err(|e| e.to_string())?;
    for ext in [".htm", ".html", ".shtml", ".xhtml", ".svg", ".webp"] {
        e(files.set_value(ext, &PROG_ID))?;
    }
    let (sm, _) = caps.create_subkey("StartMenu").map_err(|e| e.to_string())?;
    e(sm.set_value("StartMenuInternet", &"LarpBrowser"))?;

    let (reg, _) = hkcu.create_subkey(r"Software\RegisteredApplications").map_err(|e| e.to_string())?;
    e(reg.set_value(APP_NAME, &format!(r"{CLIENT_KEY}\Capabilities")))?;
    Ok(())
}

#[cfg(windows)]
pub fn unregister_browser() {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let _ = hkcu.delete_subkey_all(format!(r"Software\Classes\{PROG_ID}"));
    let _ = hkcu.delete_subkey_all(CLIENT_KEY);
    if let Ok(reg) = hkcu.open_subkey_with_flags(r"Software\RegisteredApplications", winreg::enums::KEY_SET_VALUE) {
        let _ = reg.delete_value(APP_NAME);
    }
}

/// Is Larp the browser Windows uses for https links?
#[cfg(windows)]
pub fn is_default_browser() -> bool {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\https\UserChoice")
        .and_then(|k| k.get_value::<String, _>("ProgId"))
        .is_ok_and(|p| p == PROG_ID)
}

/// Opens Windows Settings at "Default apps" for Larp (Windows doesn't let
/// programs make themselves the default; the user confirms there).
pub fn open_default_apps_settings() {
    let _ = std::process::Command::new("explorer")
        .arg("ms-settings:defaultapps?registeredAppUser=Larp%20Browser")
        .spawn();
}

#[cfg(not(windows))]
pub fn register_browser() -> Result<(), String> {
    Err("unsupported".into())
}
#[cfg(not(windows))]
pub fn unregister_browser() {}
#[cfg(not(windows))]
pub fn is_default_browser() -> bool {
    false
}

// --------------------------------------------------------- one instance

/// File with the port and secret of the running Larp (per .exe location,
/// so a test build and the installed Larp don't mix).
fn instance_file() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default().display().to_string().to_lowercase();
    let mut h: u64 = 0xcbf29ce484222325;
    for b in exe.bytes() {
        h = (h ^ b as u64).wrapping_mul(0x100000001b3);
    }
    crate::settings::data_dir().join(format!("instance-{h:016x}.txt"))
}

/// If Larp is already running, hands it `url` (or just brings it to the
/// front) and returns true: this copy should then exit.
pub fn send_to_running(url: &str) -> bool {
    let Ok(text) = std::fs::read_to_string(instance_file()) else { return false };
    let Some((port, secret)) = text.trim().split_once(' ') else { return false };
    let Ok(mut s) = TcpStream::connect_timeout(
        &format!("127.0.0.1:{port}").parse().unwrap(),
        std::time::Duration::from_millis(400),
    ) else {
        return false;
    };
    let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(2)));
    if writeln!(s, "{secret}\t{url}").is_err() {
        return false;
    }
    let mut reply = String::new();
    BufReader::new(s).read_line(&mut reply).is_ok() && reply.trim() == "ok"
}

/// Listens for links from other Larp launches; `on_url("")` = just show the window.
pub fn listen(on_url: impl Fn(String) + Send + 'static) {
    let Ok(listener) = TcpListener::bind("127.0.0.1:0") else { return };
    let Ok(addr) = listener.local_addr() else { return };
    // A random secret (system RNG) so other programs can't push pages into Larp.
    let secret = crate::rng::token(32);
    let _ = std::fs::create_dir_all(crate::settings::data_dir());
    let _ = std::fs::write(instance_file(), format!("{} {secret}", addr.port()));
    std::thread::spawn(move || {
        for conn in listener.incoming().flatten() {
            // A client can't hang this loop or fill memory: 2 s and 8 KB at most.
            let _ = conn.set_read_timeout(Some(std::time::Duration::from_secs(2)));
            let _ = conn.set_write_timeout(Some(std::time::Duration::from_secs(2)));
            let mut line = String::new();
            let mut reader = BufReader::new((&conn).take(8192));
            if reader.read_line(&mut line).is_err() || !line.ends_with('\n') {
                continue;
            }
            let Some((s, url)) = line.trim_end().split_once('\t') else { continue };
            // compare without stopping at the first different character
            let same = s.len() == secret.len() && s.bytes().zip(secret.bytes()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0;
            if !same {
                continue;
            }
            let _ = (&conn).write_all(b"ok\n");
            on_url(url.to_string());
        }
    });
}

pub fn stop_listening() {
    let _ = std::fs::remove_file(instance_file());
}

/// Turns a command-line argument into an address (links, or files like page.html).
pub fn arg_to_url(arg: &str) -> Option<String> {
    let a = arg.trim().trim_matches('"');
    if a.is_empty() || a.starts_with("--") {
        return None;
    }
    if a.contains("://") || a.starts_with("about:") || a.starts_with("mailto:") {
        return Some(a.to_string());
    }
    let p = std::path::Path::new(a);
    if p.exists() {
        let full = p.canonicalize().ok()?;
        let s = full.display().to_string();
        let s = s.trim_start_matches(r"\\?\").replace('\\', "/");
        return Some(format!("file:///{}", s.replace(' ', "%20")));
    }
    None
}

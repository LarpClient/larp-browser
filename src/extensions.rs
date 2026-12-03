//! Browser extensions (the same ones Chrome and Edge use).
//!
//! WebView2 runs them; Larp installs them from a Chrome Web Store link (it
//! downloads the .crx, which is a small header + a zip) or from an unpacked
//! folder, and lists / turns on / off / removes them. Files are kept in
//! %LOCALAPPDATA%\LarpBrowser\extensions\<id>.
//!
//! Limitation: WebView2 has no toolbar buttons or pop-ups for extensions, so
//! extensions that work on their own (ad blockers, dark mode, translators...)
//! work best; their settings page can be opened in a tab.

use serde::Serialize;
use std::path::{Path, PathBuf};
use wry::WebView;

#[derive(Serialize, Clone)]
pub struct Extension {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    /// Page to open from the settings (options page or pop-up), if any.
    pub page: Option<String>,
    pub version: String,
}

pub fn dir() -> PathBuf {
    crate::settings::data_dir().join("extensions")
}

/// The 32-letter extension id from a Chrome Web Store link (or a bare id).
pub fn id_from_link(link: &str) -> Option<String> {
    let bytes = link.as_bytes();
    (0..bytes.len().saturating_sub(31)).find_map(|i| {
        let s = &link[i..i + 32];
        let ok = s.bytes().all(|b| (b'a'..=b'p').contains(&b));
        let starts = i == 0 || !(b'a'..=b'p').contains(&bytes[i - 1]);
        let ends = i + 32 == bytes.len() || !(b'a'..=b'p').contains(&bytes[i + 32]);
        (ok && starts && ends).then(|| s.to_string())
    })
}

// ---- CRX3 verification ----
// A .crx3 file is "Cr24", version 3, a header (protobuf CrxFileHeader) and a zip.
// The header holds RSA public keys with signatures over the zip; the extension
// id is the first 16 bytes of SHA-256 of the developer's public key, written with
// the letters a-p. So a valid signature by a key whose hash is the id we asked
// for proves the zip is that extension, unchanged.

/// Reads protobuf fields (number, bytes) of length-delimited (wire type 2)
/// values; other wire types are skipped.
fn proto_fields(mut d: &[u8]) -> Result<Vec<(u64, &[u8])>, String> {
    fn varint(d: &mut &[u8]) -> Result<u64, String> {
        let mut v = 0u64;
        for i in 0..10 {
            let (&b, rest) = d.split_first().ok_or("bad header")?;
            *d = rest;
            v |= ((b & 0x7f) as u64) << (7 * i);
            if b & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err("bad header".into())
    }
    let mut out = Vec::new();
    while !d.is_empty() {
        let key = varint(&mut d)?;
        match key & 7 {
            0 => {
                varint(&mut d)?;
            }
            2 => {
                let len = varint(&mut d)? as usize;
                if len > d.len() {
                    return Err("bad header".into());
                }
                out.push((key >> 3, &d[..len]));
                d = &d[len..];
            }
            5 => d = d.get(4..).ok_or("bad header")?,
            1 => d = d.get(8..).ok_or("bad header")?,
            _ => return Err("bad header".into()),
        }
    }
    Ok(out)
}

/// The id (a-p letters) for 16 bytes of a key hash.
fn id_from_bytes(b: &[u8]) -> String {
    b.iter().flat_map(|x| [x >> 4, x & 15]).map(|n| (b'a' + n) as char).collect()
}

/// Checks the CRX3 signature and that the file really is extension "id";
/// returns the zip inside.
fn verify_crx(data: &[u8], id: &str) -> Result<Vec<u8>, String> {
    use rsa::pkcs8::DecodePublicKey;
    use sha2::{Digest, Sha256};
    if data.len() < 12 || &data[0..4] != b"Cr24" {
        return Err("To nie jest plik rozszerzenia (.crx).".into());
    }
    let u32_at = |o: usize| u32::from_le_bytes([data[o], data[o + 1], data[o + 2], data[o + 3]]) as usize;
    if u32_at(4) != 3 {
        return Err("Nieobsługiwany format pliku rozszerzenia (wymagany CRX3 z podpisem).".into());
    }
    let header_len = u32_at(8);
    let header = data.get(12..12 + header_len).ok_or("Uszkodzony plik .crx.")?;
    let zip = &data[12 + header_len..];
    let fields = proto_fields(header).map_err(|_| "Uszkodzony nagłówek .crx.")?;
    let signed = fields.iter().find(|(n, _)| *n == 10000).map(|(_, v)| *v).ok_or("Plik .crx nie ma podpisanych danych.")?;
    let crx_id = proto_fields(signed)
        .ok()
        .and_then(|f| f.into_iter().find(|(n, _)| *n == 1).map(|(_, v)| v))
        .filter(|v| v.len() == 16)
        .ok_or("Plik .crx nie ma identyfikatora.")?;
    if id_from_bytes(crx_id) != id {
        return Err("Plik nie należy do tego rozszerzenia (inny identyfikator) — przerwano.".into());
    }
    let mut msg = Vec::with_capacity(zip.len() + signed.len() + 20);
    msg.extend_from_slice(b"CRX3 SignedData\x00");
    msg.extend_from_slice(&(signed.len() as u32).to_le_bytes());
    msg.extend_from_slice(signed);
    msg.extend_from_slice(zip);
    let digest = Sha256::digest(&msg);
    // Developer key: an RSA proof whose key hashes to the id, with a valid signature.
    let ok = fields.iter().filter(|(n, _)| *n == 2).any(|(_, proof)| {
        let Ok(p) = proto_fields(proof) else { return false };
        let key = p.iter().find(|(n, _)| *n == 1).map(|(_, v)| *v);
        let sig = p.iter().find(|(n, _)| *n == 2).map(|(_, v)| *v);
        let (Some(key), Some(sig)) = (key, sig) else { return false };
        if &Sha256::digest(key)[..16] != crx_id {
            return false;
        }
        rsa::RsaPublicKey::from_public_key_der(key)
            .map(|k| k.verify(rsa::Pkcs1v15Sign::new::<Sha256>(), &digest, sig).is_ok())
            .unwrap_or(false)
    });
    if !ok {
        return Err("Podpis rozszerzenia jest nieprawidłowy — nie zainstalowano.".into());
    }
    Ok(zip.to_vec())
}

/// Downloads an extension from the Chrome Web Store, checks its signature and
/// unpacks it into a waiting folder (installed only after the user agrees).
/// Runs on a background thread; returns the folder.
pub fn download(id: &str) -> Result<PathBuf, String> {
    if id.len() != 32 || !id.bytes().all(|b| (b'a'..=b'p').contains(&b)) {
        return Err("Nieprawidłowy identyfikator rozszerzenia.".into());
    }
    let url = format!(
        "https://clients2.google.com/service/update2/crx?response=redirect&prodversion=131.0&acceptformat=crx3&x=id%3D{id}%26uc"
    );
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(60)))
        .build()
        .into();
    let mut resp = agent.get(&url).call().map_err(|e| format!("Nie udało się pobrać rozszerzenia: {e}"))?;
    let data = resp
        .body_mut()
        .with_config()
        .limit(100 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| format!("Błąd pobierania: {e}"))?;
    if data.is_empty() {
        return Err("Sklep nie zwrócił rozszerzenia. Sprawdź link.".into());
    }
    let zip = verify_crx(&data, id)?;
    let target = pending_dir().join(id);
    unpack(&zip, &target)?;
    Ok(target)
}

/// Extensions waiting for the user's "Dodaj" are unpacked here.
pub fn pending_dir() -> PathBuf {
    dir().join("_pending")
}

/// Moves a confirmed extension from the waiting folder to its own folder.
pub fn accept_pending(folder: &Path) -> Result<PathBuf, String> {
    if !folder.starts_with(pending_dir()) {
        return Ok(folder.to_path_buf()); // a local folder copy, already in place
    }
    let name = folder.file_name().ok_or("bad folder")?;
    let target = dir().join(name);
    let _ = std::fs::remove_dir_all(&target);
    std::fs::rename(folder, &target).map_err(|e| format!("Nie można przenieść rozszerzenia: {e}"))?;
    Ok(target)
}

/// Removes an extension the user declined (only from Larp's own folders).
pub fn discard_pending(folder: &Path) {
    if folder.starts_with(pending_dir()) || folder.starts_with(dir().join("local-")) {
        let _ = std::fs::remove_dir_all(folder);
    }
}

/// Name, version and permissions (in plain Polish where known) from a
/// manifest, shown before the user agrees to install.
pub fn describe(folder: &Path) -> serde_json::Value {
    let text = std::fs::read_to_string(folder.join("manifest.json")).unwrap_or_default();
    let m: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or_default();
    // "__MSG_appName__" names come from _locales/<lang>/messages.json
    let msg = |v: &str| -> String {
        let Some(key) = v.strip_prefix("__MSG_").and_then(|k| k.strip_suffix("__")) else { return v.to_string() };
        let locales = ["pl", m["default_locale"].as_str().unwrap_or("en"), "en"];
        for l in locales {
            let p = folder.join("_locales").join(l).join("messages.json");
            if let Some(found) = std::fs::read_to_string(p)
                .ok()
                .and_then(|t| serde_json::from_str::<serde_json::Value>(t.trim_start_matches('\u{feff}')).ok())
                .and_then(|j| {
                    j.as_object()?.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).and_then(|(_, v)| v["message"].as_str().map(String::from))
                })
            {
                return found;
            }
        }
        v.to_string()
    };
    let mut perms: Vec<String> = Vec::new();
    let mut hosts_all = false;
    let mut hosts: Vec<String> = Vec::new();
    let mut add = |p: &str| {
        let t = match p {
            "<all_urls>" | "*://*/*" | "http://*/*" | "https://*/*" => {
                hosts_all = true;
                return;
            }
            "tabs" => "Dostęp do listy kart i ich adresów",
            "history" => "Odczyt i zmiana historii",
            "bookmarks" => "Odczyt i zmiana zakładek",
            "cookies" => "Dostęp do ciasteczek",
            "downloads" => "Zarządzanie pobieraniem",
            "webRequest" | "webRequestBlocking" | "declarativeNetRequest" | "declarativeNetRequestWithHostAccess" => "Podgląd / blokowanie ruchu sieciowego",
            "clipboardRead" => "Odczyt schowka",
            "clipboardWrite" => "Zapis do schowka",
            "nativeMessaging" => "Komunikacja z programami na komputerze",
            "scripting" => "Wstrzykiwanie skryptów na strony",
            "storage" | "unlimitedStorage" => return,
            "management" => "Zarządzanie innymi rozszerzeniami",
            "proxy" => "Zmiana ustawień proxy",
            "privacy" => "Zmiana ustawień prywatności",
            "geolocation" => "Lokalizacja",
            "notifications" => "Powiadomienia",
            "debugger" => "Debugger (pełny dostęp do stron)",
            other if other.contains("://") || other.starts_with("*.") => {
                hosts.push(other.to_string());
                return;
            }
            other => other,
        };
        if !perms.iter().any(|x| x == t) {
            perms.push(t.to_string());
        }
    };
    for key in ["permissions", "optional_permissions", "host_permissions"] {
        for p in m[key].as_array().into_iter().flatten().filter_map(|v| v.as_str()) {
            add(p);
        }
    }
    for cs in m["content_scripts"].as_array().into_iter().flatten() {
        for p in cs["matches"].as_array().into_iter().flatten().filter_map(|v| v.as_str()) {
            add(p);
        }
    }
    if hosts_all {
        perms.insert(0, "Odczyt i zmiana danych na WSZYSTKICH stronach".into());
    } else if !hosts.is_empty() {
        hosts.truncate(6);
        perms.insert(0, format!("Odczyt i zmiana danych na: {}", hosts.join(", ")));
    }
    serde_json::json!({
        "name": msg(m["name"].as_str().unwrap_or("Rozszerzenie")),
        "version": m["version"].as_str().unwrap_or(""),
        "permissions": perms,
    })
}

fn unpack(zip: &[u8], target: &Path) -> Result<(), String> {
    let _ = std::fs::remove_dir_all(target);
    std::fs::create_dir_all(target).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(zip)).map_err(|e| format!("Uszkodzone archiwum: {e}"))?;
    // extract() refuses paths that would escape the target folder
    archive.extract(target).map_err(|e| format!("Nie można rozpakować: {e}"))?;
    if !target.join("manifest.json").exists() {
        return Err("W paczce nie ma pliku manifest.json.".into());
    }
    Ok(())
}

/// Copies an unpacked extension folder chosen by the user into Larp's folder.
pub fn copy_folder(src: &Path) -> Result<PathBuf, String> {
    if !src.join("manifest.json").exists() {
        return Err("W tym folderze nie ma pliku manifest.json (to nie jest rozpakowane rozszerzenie).".into());
    }
    let name = src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "rozszerzenie".into());
    let target = dir().join(format!("local-{name}"));
    let _ = std::fs::remove_dir_all(&target);
    copy_dir(src, &target).map_err(|e| format!("Nie można skopiować folderu: {e}"))?;
    Ok(target)
}

fn copy_dir(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let to = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &to)?;
        } else {
            std::fs::copy(entry.path(), to)?;
        }
    }
    Ok(())
}

/// Options page / pop-up and version from an installed extension's manifest.
fn manifest_info(folder: &Path) -> (Option<String>, String) {
    let Ok(text) = std::fs::read_to_string(folder.join("manifest.json")) else { return (None, String::new()) };
    let Ok(m) = serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}')) else {
        return (None, String::new());
    };
    let page = [
        &m["options_ui"]["page"],
        &m["options_page"],
        &m["action"]["default_popup"],
        &m["browser_action"]["default_popup"],
    ]
    .iter()
    .find_map(|v| v.as_str().map(String::from));
    (page, m["version"].as_str().unwrap_or("").to_string())
}

/// Folder of an installed extension: remembered in extensions.json (id -> folder).
fn folders() -> serde_json::Map<String, serde_json::Value> {
    std::fs::read_to_string(dir().join("extensions.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn remember_folder(id: &str, folder: &Path) {
    let mut map = folders();
    map.insert(id.into(), folder.to_string_lossy().into_owned().into());
    let _ = std::fs::create_dir_all(dir());
    let _ = std::fs::write(dir().join("extensions.json"), serde_json::Value::Object(map).to_string());
}

fn forget_folder(id: &str) {
    let mut map = folders();
    if let Some(folder) = map.remove(id).and_then(|v| v.as_str().map(PathBuf::from)) {
        if folder.starts_with(dir()) {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
    let _ = std::fs::write(dir().join("extensions.json"), serde_json::Value::Object(map).to_string());
}

#[cfg(windows)]
mod win {
    use super::*;
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2BrowserExtension, ICoreWebView2Profile7, ICoreWebView2_13,
    };
    use webview2_com::{
        take_pwstr, BrowserExtensionEnableCompletedHandler, BrowserExtensionRemoveCompletedHandler,
        ProfileAddBrowserExtensionCompletedHandler, ProfileGetBrowserExtensionsCompletedHandler,
    };
    use windows::core::{Interface, HSTRING, PWSTR};
    use wry::WebViewExtWindows;

    fn profile(view: &WebView) -> windows::core::Result<ICoreWebView2Profile7> {
        unsafe { view.webview().cast::<ICoreWebView2_13>()?.Profile()?.cast::<ICoreWebView2Profile7>() }
    }

    fn info(ext: &ICoreWebView2BrowserExtension) -> windows::core::Result<Extension> {
        unsafe {
            let (mut id, mut name) = (PWSTR::null(), PWSTR::null());
            ext.Id(&mut id)?;
            ext.Name(&mut name)?;
            let mut enabled = windows::core::BOOL::default();
            ext.IsEnabled(&mut enabled)?;
            let id = take_pwstr(id);
            let (page, version) = folders()
                .get(&id)
                .and_then(|v| v.as_str())
                .map(|f| manifest_info(Path::new(f)))
                .unwrap_or((None, String::new()));
            Ok(Extension { name: take_pwstr(name), id, enabled: enabled.as_bool(), page, version })
        }
    }

    /// All installed extensions.
    pub fn list(view: &WebView, done: impl FnOnce(Result<Vec<Extension>, String>) + 'static) {
        let result = (|| unsafe {
            let handler = ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |hr, list| {
                let out = (|| -> windows::core::Result<Vec<Extension>> {
                    hr?;
                    let mut v = Vec::new();
                    // Only extensions Larp installed (WebView2 also lists built-in
                    // Microsoft components like the PDF viewer).
                    let ours = folders();
                    if let Some(list) = list {
                        let mut n = 0u32;
                        list.Count(&mut n)?;
                        for i in 0..n {
                            let ext = info(&list.GetValueAtIndex(i)?)?;
                            if ours.contains_key(&ext.id) {
                                v.push(ext);
                            }
                        }
                    }
                    v.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
                    Ok(v)
                })();
                done(out.map_err(|e| e.to_string()));
                Ok(())
            }));
            profile(view)?.GetBrowserExtensions(&handler)
        })();
        if let Err(e) = result {
            eprintln!("[larp] extensions list: {e}");
        }
    }

    /// Installs an unpacked extension folder.
    pub fn add(view: &WebView, folder: PathBuf, done: impl FnOnce(Result<String, String>) + 'static) {
        let path = HSTRING::from(folder.as_os_str());
        let result = (|| unsafe {
            let handler = ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |hr, ext| {
                let out = match (hr, ext) {
                    (Ok(()), Some(ext)) => match info(&ext) {
                        Ok(i) => {
                            remember_folder(&i.id, &folder);
                            Ok(i.name)
                        }
                        Err(e) => Err(e.to_string()),
                    },
                    (Err(e), _) => Err(format!("WebView2 nie zainstalował rozszerzenia: {e}")),
                    _ => Err("WebView2 nie zainstalował rozszerzenia.".into()),
                };
                done(out);
                Ok(())
            }));
            profile(view)?.AddBrowserExtension(&path, &handler)
        })();
        if let Err(e) = result {
            eprintln!("[larp] add extension: {e}");
        }
    }

    /// Runs `action` on the extension with this id.
    fn with_extension(
        view: &WebView,
        id: String,
        action: impl FnOnce(ICoreWebView2BrowserExtension) + 'static,
    ) {
        let result = (|| unsafe {
            let handler = ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |_hr, list| {
                if let Some(list) = list {
                    let mut n = 0u32;
                    list.Count(&mut n)?;
                    for i in 0..n {
                        let ext = list.GetValueAtIndex(i)?;
                        let mut eid = PWSTR::null();
                        ext.Id(&mut eid)?;
                        if take_pwstr(eid) == id {
                            action(ext);
                            break;
                        }
                    }
                }
                Ok(())
            }));
            profile(view)?.GetBrowserExtensions(&handler)
        })();
        if let Err(e) = result {
            eprintln!("[larp] extension: {e}");
        }
    }

    pub fn set_enabled(view: &WebView, id: String, on: bool, done: impl FnOnce(bool) + 'static) {
        with_extension(view, id, move |ext| unsafe {
            let h = BrowserExtensionEnableCompletedHandler::create(Box::new(move |hr| {
                done(hr.is_ok());
                Ok(())
            }));
            let _ = ext.Enable(on, &h);
        });
    }

    pub fn remove(view: &WebView, id: String, done: impl FnOnce(bool) + 'static) {
        let id2 = id.clone();
        with_extension(view, id, move |ext| unsafe {
            let h = BrowserExtensionRemoveCompletedHandler::create(Box::new(move |hr| {
                if hr.is_ok() {
                    forget_folder(&id2);
                }
                done(hr.is_ok());
                Ok(())
            }));
            let _ = ext.Remove(&h);
        });
    }
}

#[cfg(windows)]
pub use win::{add, list, remove, set_enabled};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_id_in_store_links() {
        let id = "eimadpbcbfnmbkopoojfekhnkhdbieeh";
        assert_eq!(id_from_link(&format!("https://chromewebstore.google.com/detail/dark-reader/{id}")).as_deref(), Some(id));
        assert_eq!(id_from_link(&format!("https://chrome.google.com/webstore/detail/x/{id}?hl=pl")).as_deref(), Some(id));
        assert_eq!(id_from_link(id).as_deref(), Some(id));
        assert_eq!(id_from_link("https://example.com/abc"), None);
    }

    /// Network test (run with --ignored): a real store package passes, and the
    /// same bytes with one changed byte in the zip fail.
    #[test]
    #[ignore]
    fn real_store_crx_verifies() {
        let id = "eimadpbcbfnmbkopoojfekhnkhdbieeh";
        let url = format!("https://clients2.google.com/service/update2/crx?response=redirect&prodversion=131.0&acceptformat=crx3&x=id%3D{id}%26uc");
        let mut data = ureq::get(&url).call().unwrap().body_mut().with_config().limit(100 << 20).read_to_vec().unwrap();
        assert!(verify_crx(&data, id).is_ok());
        let n = data.len() - 10;
        data[n] ^= 1;
        assert!(verify_crx(&data, id).unwrap_err().contains("Podpis"));
    }

    #[test]
    fn rejects_unsigned_or_foreign_crx() {
        let id = "eimadpbcbfnmbkopoojfekhnkhdbieeh";
        // plain zip / CRX2 / garbage are refused
        assert!(verify_crx(b"PK\x03\x04rest-of-zip", id).is_err());
        let mut crx2 = b"Cr24".to_vec();
        crx2.extend(2u32.to_le_bytes());
        crx2.extend([0u8; 8]);
        assert!(verify_crx(&crx2, id).is_err());
        // CRX3 with a header but no valid signature
        let mut crx = b"Cr24".to_vec();
        crx.extend(3u32.to_le_bytes());
        // signed_header_data { crx_id: 16 bytes of the id }
        let raw: Vec<u8> = id.as_bytes().chunks(2).map(|c| ((c[0] - b'a') << 4) | (c[1] - b'a')).collect();
        let mut signed = vec![0x0a, 16];
        signed.extend(&raw);
        let mut header = vec![0x82, 0xf1, 0x04, signed.len() as u8]; // field 10000, wire type 2
        header.extend(&signed);
        crx.extend((header.len() as u32).to_le_bytes());
        crx.extend(&header);
        crx.extend(b"PK\x03\x04zip");
        let e = verify_crx(&crx, id).unwrap_err();
        assert!(e.contains("Podpis"), "{e}");
        // same file claimed for another id
        assert!(verify_crx(&crx, "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap_err().contains("identyfikator"));
        assert_eq!(id_from_bytes(&raw), id);
    }
}

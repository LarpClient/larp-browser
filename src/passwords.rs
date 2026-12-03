//! Saved passwords.
//!
//! Stored in %LOCALAPPDATA%\LarpBrowser\passwords.dat, encrypted with Windows
//! DPAPI (like Chrome and Edge): only your Windows account on this computer
//! can decrypt it. Passwords are only ever handed to a page of the exact
//! origin (scheme + host + port) they were saved for.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone)]
pub struct Credential {
    pub id: u32,
    /// "https://example.com" (scheme + host + port), taken from WebView2, not from the page.
    pub origin: String,
    pub username: String,
    pub password: String,
    pub saved: u64,
}

/// What the passwords page and menu may see: no password.
#[derive(Serialize)]
pub struct Entry<'a> {
    pub id: u32,
    pub origin: &'a str,
    pub username: &'a str,
}

#[derive(Serialize, Deserialize)]
pub struct Vault {
    pub creds: Vec<Credential>,
    /// Sites where the user chose "never save".
    pub never: Vec<String>,
    /// Offer to save passwords after logging in.
    pub offer_save: bool,
    next_id: u32,
    /// The file exists but couldn't be decrypted: never overwrite it.
    #[serde(skip)]
    unreadable: bool,
}

impl Default for Vault {
    fn default() -> Self {
        Vault { creds: Vec::new(), never: Vec::new(), offer_save: true, next_id: 1, unreadable: false }
    }
}

/// Version 2 files: this marker + a DPAPI blob made with extra entropy (a
/// constant + a random per-install salt in vault.salt). Another program running
/// as the same user can't just call CryptUnprotectData on the file - it would
/// also need Larp's salt and constant. (Not a defence against malware that
/// targets Larp specifically; for that use a Windows account password.)
const V2_MAGIC: &[u8] = b"LARPV2\0";
const ENTROPY_PREFIX: &[u8] = b"LarpBrowser vault v2";

fn salt_path() -> PathBuf {
    path().with_file_name("vault.salt")
}

fn entropy(create: bool) -> Option<Vec<u8>> {
    let p = salt_path();
    let salt = match std::fs::read(&p) {
        Ok(s) if s.len() == 32 => s,
        _ if create => {
            let s = crate::rng::bytes(32);
            if s.iter().all(|&b| b == 0) {
                return None;
            }
            std::fs::write(&p, &s).ok()?;
            s
        }
        _ => return None,
    };
    Some([ENTROPY_PREFIX, &salt].concat())
}

fn path() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("LarpBrowser")
        .join("passwords.dat")
}

/// "https://a.example.com:8443/x?y" -> "https://a.example.com:8443"
pub fn origin_of(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    if scheme != "https" && scheme != "http" {
        return None;
    }
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    if host.is_empty() {
        return None;
    }
    Some(format!("{scheme}://{}", host.to_ascii_lowercase()))
}

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(windows)]
mod dpapi {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    fn take(blob: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        unsafe {
            let out = std::slice::from_raw_parts(blob.pbData, blob.cbData as usize).to_vec();
            let _ = LocalFree(Some(HLOCAL(blob.pbData as _)));
            out
        }
    }

    fn blob(d: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB { cbData: d.len() as u32, pbData: d.as_ptr() as *mut u8 }
    }

    pub fn protect(data: &[u8], entropy: Option<&[u8]>) -> Option<Vec<u8>> {
        let input = blob(data);
        let ent = entropy.map(blob);
        let mut out = CRYPT_INTEGER_BLOB::default();
        unsafe {
            CryptProtectData(&input, PCWSTR::null(), ent.as_ref().map(|e| e as *const _), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
        }
        Some(take(out))
    }

    pub fn unprotect(data: &[u8], entropy: Option<&[u8]>) -> Option<Vec<u8>> {
        let input = blob(data);
        let ent = entropy.map(blob);
        let mut out = CRYPT_INTEGER_BLOB::default();
        unsafe {
            CryptUnprotectData(&input, None, ent.as_ref().map(|e| e as *const _), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
        }
        Some(take(out))
    }
}

#[cfg(not(windows))]
mod dpapi {
    // No DPAPI elsewhere: refuse to store passwords rather than store them in plain text.
    pub fn protect(_data: &[u8], _entropy: Option<&[u8]>) -> Option<Vec<u8>> {
        None
    }
    pub fn unprotect(_data: &[u8], _entropy: Option<&[u8]>) -> Option<Vec<u8>> {
        None
    }
}

impl Vault {
    pub fn load() -> Self {
        let Ok(file) = std::fs::read(path()) else { return Vault::default() };
        let plain = match file.strip_prefix(V2_MAGIC) {
            Some(blob) => entropy(false).and_then(|e| dpapi::unprotect(blob, Some(&e))),
            // older Larp: DPAPI without entropy (re-saved as version 2 on the next save)
            None => dpapi::unprotect(&file, None),
        };
        match plain.and_then(|p| serde_json::from_slice::<Vault>(&p).ok()) {
            Some(v) => v,
            None => {
                // Keep the file as it is (and a copy); never write over it.
                eprintln!("[larp] passwords.dat can't be decrypted - leaving it untouched");
                let backup = path().with_extension(format!("dat.unreadable-{}", now()));
                let _ = std::fs::copy(path(), backup);
                Vault { unreadable: true, ..Vault::default() }
            }
        }
    }

    pub fn save(&self) {
        if self.unreadable {
            eprintln!("[larp] passwords.dat couldn't be read at start; not overwriting it");
            return;
        }
        let Ok(plain) = serde_json::to_vec(self) else { return };
        if let Some(dir) = path().parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let Some(ent) = entropy(true) else {
            eprintln!("[larp] could not create vault.salt; passwords not saved");
            return;
        };
        let Some(enc) = dpapi::protect(&plain, Some(&ent)).map(|b| [V2_MAGIC, &b].concat()) else {
            eprintln!("[larp] could not encrypt passwords; not saved");
            return;
        };
        let p = path();
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = p.with_extension("tmp");
        if std::fs::write(&tmp, enc).is_ok() {
            let _ = std::fs::rename(&tmp, &p);
        }
    }

    pub fn for_origin(&self, origin: &str) -> Vec<&Credential> {
        self.creds.iter().filter(|c| c.origin == origin).collect()
    }

    pub fn get(&self, id: u32) -> Option<&Credential> {
        self.creds.iter().find(|c| c.id == id)
    }

    /// Is there anything to save (new login or a changed password)?
    pub fn needs_save(&self, origin: &str, username: &str, password: &str) -> bool {
        if self.never.iter().any(|n| n == origin) {
            return false;
        }
        !self
            .creds
            .iter()
            .any(|c| c.origin == origin && c.username == username && c.password == password)
    }

    /// True if this replaces the password of an existing login.
    pub fn is_update(&self, origin: &str, username: &str) -> bool {
        self.creds.iter().any(|c| c.origin == origin && c.username == username)
    }

    pub fn upsert(&mut self, origin: &str, username: &str, password: &str) {
        if let Some(c) = self.creds.iter_mut().find(|c| c.origin == origin && c.username == username) {
            c.password = password.to_string();
            c.saved = now();
        } else {
            let id = self.next_id;
            self.next_id += 1;
            self.creds.push(Credential {
                id,
                origin: origin.to_string(),
                username: username.to_string(),
                password: password.to_string(),
                saved: now(),
            });
        }
        self.save();
    }

    pub fn remove(&mut self, id: u32) {
        self.creds.retain(|c| c.id != id);
        self.save();
    }

    pub fn never_for(&mut self, origin: &str) {
        if !self.never.iter().any(|n| n == origin) {
            self.never.push(origin.to_string());
        }
        self.save();
    }

    pub fn entries(&self) -> Vec<Entry<'_>> {
        let mut list: Vec<Entry> = self
            .creds
            .iter()
            .map(|c| Entry { id: c.id, origin: &c.origin, username: &c.username })
            .collect();
        list.sort_by(|a, b| a.origin.cmp(b.origin).then(a.username.cmp(b.username)));
        list
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_is_scheme_host_port() {
        assert_eq!(origin_of("https://Example.com/login?x=1").as_deref(), Some("https://example.com"));
        assert_eq!(origin_of("http://a.b.c:8080/").as_deref(), Some("http://a.b.c:8080"));
        assert_eq!(origin_of("https://u:p@site.com/").as_deref(), Some("https://site.com"));
        assert_eq!(origin_of("http://larp.localhost/x").as_deref(), Some("http://larp.localhost"));
        assert_eq!(origin_of("about:blank"), None);
        assert_eq!(origin_of("file:///c:/x"), None);
    }

    #[test]
    fn save_rules() {
        let mut v = Vault::default();
        v.creds.push(Credential { id: 1, origin: "https://a.com".into(), username: "jan".into(), password: "x".into(), saved: 0 });
        assert!(!v.needs_save("https://a.com", "jan", "x"));
        assert!(v.needs_save("https://a.com", "jan", "y"));
        assert!(v.is_update("https://a.com", "jan"));
        assert!(v.needs_save("https://b.com", "jan", "x"));
        v.never.push("https://b.com".into());
        assert!(!v.needs_save("https://b.com", "jan", "x"));
        assert_eq!(v.for_origin("https://a.com").len(), 1);
        assert!(v.for_origin("https://evil.a.com").is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn dpapi_roundtrip() {
        let enc = dpapi::protect(b"tajne haslo", None).unwrap();
        assert!(!enc.windows(5).any(|w| w == b"tajne"));
        assert_eq!(dpapi::unprotect(&enc, None).unwrap(), b"tajne haslo");
        // with entropy: the right entropy is needed to decrypt
        let enc = dpapi::protect(b"tajne haslo", Some(b"salt-1")).unwrap();
        assert_eq!(dpapi::unprotect(&enc, Some(b"salt-1")).unwrap(), b"tajne haslo");
        assert!(dpapi::unprotect(&enc, None).is_none());
        assert!(dpapi::unprotect(&enc, Some(b"salt-2")).is_none());
    }
}

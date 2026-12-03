//! Automatic updates.
//!
//! Larp reads a small JSON file from the update address set in the settings:
//!   {"version": "0.2.0", "url": "https://.../LarpBrowserSetup.exe", "sha256": "...", "notes": "..."}
//! (build-installer.ps1 writes it next to the installer). If the version is
//! newer, Larp offers the update; it downloads the installer, checks its
//! SHA-256, runs it silently and restarts.
//!
//! The file must carry an Ed25519 signature ("signature") made with Larp's
//! update key (build-installer.ps1 signs with larp-sign). The public key is
//! built in (update-key.pub), so a changed latest.json or installer - even from
//! a hacked server - is refused.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

#[derive(Serialize, Deserialize, Clone)]
pub struct Update {
    pub version: String,
    pub url: String,
    pub sha256: String,
    #[serde(default)]
    pub notes: String,
    /// base64 Ed25519 signature of update_msg::signed_message(version, url, sha256)
    #[serde(default)]
    pub signature: String,
}

/// Larp's update public key (hex), from update-key.pub.
const UPDATE_PUBKEY_HEX: &str = include_str!("../update-key.pub");

/// Checks the signature of an update file against the built-in key.
pub fn verify(u: &Update) -> Result<(), String> {
    verify_with(u, UPDATE_PUBKEY_HEX)
}

fn verify_with(u: &Update, pubkey_hex: &str) -> Result<(), String> {
    use base64::Engine;
    use ed25519_dalek::{Signature, Verifier, VerifyingKey};
    let bad = || "Plik aktualizacji nie ma prawidłowego podpisu Larp — zignorowano.".to_string();
    let h = pubkey_hex.trim();
    let key: Vec<u8> = (0..h.len()).step_by(2).filter_map(|i| h.get(i..i + 2).and_then(|x| u8::from_str_radix(x, 16).ok())).collect();
    let key = VerifyingKey::from_bytes(&key.try_into().map_err(|_| bad())?).map_err(|_| bad())?;
    let sig = base64::engine::general_purpose::STANDARD.decode(u.signature.trim()).map_err(|_| bad())?;
    let sig = Signature::from_slice(&sig).map_err(|_| bad())?;
    let msg = crate::update_msg::signed_message(&u.version, &u.url, &u.sha256);
    key.verify(msg.as_bytes(), &sig).map_err(|_| bad())
}

fn parse_version(v: &str) -> Vec<u32> {
    v.trim().trim_start_matches('v').split(['.', '-']).map(|p| p.parse().unwrap_or(0)).collect()
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    let (a, b) = (parse_version(candidate), parse_version(current));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return x > y;
        }
    }
    false
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(120)))
        .build()
        .into()
}

/// Asks the update address; Some(update) if a newer version is available.
pub fn check(manifest_url: &str) -> Result<Option<Update>, String> {
    if !manifest_url.starts_with("https://") {
        return Err("Adres aktualizacji musi zaczynać się od https://".into());
    }
    let text = agent()
        .get(manifest_url)
        .call()
        .map_err(|e| format!("Nie udało się sprawdzić aktualizacji: {e}"))?
        .body_mut()
        .read_to_string()
        .map_err(|e| e.to_string())?;
    let u: Update = serde_json::from_str(&text).map_err(|_| "Nieprawidłowy plik aktualizacji".to_string())?;
    verify(&u)?;
    Ok(is_newer(&u.version, CURRENT).then_some(u))
}

/// Is this the installed Larp (and not a test build)? Only that one updates itself.
pub fn installed_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?.to_path_buf();
    (dir.join("uninstall.exe").exists()).then_some(dir)
}

/// Downloads the installer, checks it and starts it (Larp should exit right after).
pub fn download_and_run(u: &Update) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    let dir = installed_dir().ok_or("Aktualizacje działają w zainstalowanej wersji Larp")?;
    verify(u)?;
    if !u.url.starts_with("https://") {
        return Err("Instalator musi być pobierany przez https://".into());
    }
    let data = agent()
        .get(&u.url)
        .call()
        .map_err(|e| format!("Nie udało się pobrać aktualizacji: {e}"))?
        .body_mut()
        .with_config()
        .limit(200 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| e.to_string())?;
    let hash: String = Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect();
    if !hash.eq_ignore_ascii_case(u.sha256.trim()) {
        return Err("Pobrany plik nie zgadza się z sumą kontrolną — aktualizacja przerwana.".into());
    }
    // own folder with a random name (nothing planted in %TEMP% next to it gets loaded)
    let folder = std::env::temp_dir().join(format!("larp-update-{}", crate::rng::token(16)));
    std::fs::create_dir(&folder).map_err(|e| e.to_string())?;
    let setup = folder.join("LarpBrowserSetup.exe");
    std::fs::write(&setup, &data).map_err(|e| e.to_string())?;
    std::process::Command::new(&setup)
        .args(["--silent", "--update", "--launch", "--dir"])
        .arg(&dir)
        .spawn()
        .map_err(|e| format!("Nie można uruchomić instalatora: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signatures() {
        use base64::Engine;
        use ed25519_dalek::{Signer, SigningKey};
        let key = SigningKey::from_bytes(&[7u8; 32]);
        let pubhex: String = key.verifying_key().as_bytes().iter().map(|b| format!("{b:02x}")).collect();
        let mut u = Update { version: "9.9.9".into(), url: "https://example.com/s.exe".into(), sha256: "AB".repeat(32), notes: String::new(), signature: String::new() };
        let msg = crate::update_msg::signed_message(&u.version, &u.url, &u.sha256);
        u.signature = base64::engine::general_purpose::STANDARD.encode(key.sign(msg.as_bytes()).to_bytes());
        assert!(verify_with(&u, &pubhex).is_ok());
        // any change breaks it
        let mut changed = u.clone();
        changed.url = "https://evil.example/s.exe".into();
        assert!(verify_with(&changed, &pubhex).is_err());
        let mut changed = u.clone();
        changed.sha256 = "cd".repeat(32);
        assert!(verify_with(&changed, &pubhex).is_err());
        // unsigned, or signed with another key
        let mut unsigned = u.clone();
        unsigned.signature.clear();
        assert!(verify_with(&unsigned, &pubhex).is_err());
        assert!(verify(&u).is_err());
    }

    #[test]
    fn versions() {
        assert!(is_newer("0.2.0", "0.1.0"));
        assert!(is_newer("0.1.10", "0.1.9"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.0.9", "0.1.0"));
        assert!(is_newer("v0.1.1", "0.1.0"));
    }
}

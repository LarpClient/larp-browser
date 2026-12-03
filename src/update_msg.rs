//! The exact text an update's signature covers (shared by Larp and larp-sign).
//! The SHA-256 of the installer is part of it, so the signature also vouches
//! for the downloaded file.

pub fn signed_message(version: &str, url: &str, sha256: &str) -> String {
    format!("larp-update-v1\n{}\n{}\n{}", version.trim(), url.trim(), sha256.trim().to_ascii_lowercase())
}

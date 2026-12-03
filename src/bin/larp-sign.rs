//! Signs Larp updates (Ed25519). Used by build-installer.ps1.
//!
//!   larp-sign keygen <secret-key-file> <public-key-file>
//!       Makes a new key pair. Keep the secret file private and backed up;
//!       the public key is built into Larp (larp-browser/update-key.pub).
//!   larp-sign sign <secret-key-file> <version> <download-url> <installer.exe> <latest.json>
//!       Writes latest.json with the installer's SHA-256 and the signature.

#[path = "../update_msg.rs"]
mod update_msg;

use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};
use sha2::{Digest, Sha256};
use std::process::exit;

fn random32() -> [u8; 32] {
    let mut b = [0u8; 32];
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
        if BCryptGenRandom(None, &mut b, BCRYPT_USE_SYSTEM_PREFERRED_RNG).is_err() {
            eprintln!("random generator failed");
            exit(1);
        }
    }
    #[cfg(not(windows))]
    {
        use std::io::Read;
        std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).expect("urandom");
    }
    b
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    (s.len() % 2 == 0).then(|| (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect())?
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    match a.get(1).map(String::as_str) {
        Some("keygen") if a.len() == 4 => {
            if std::path::Path::new(&a[2]).exists() {
                eprintln!("{} already exists - not overwriting an existing key", a[2]);
                exit(1);
            }
            let key = SigningKey::from_bytes(&random32());
            if let Some(dir) = std::path::Path::new(&a[2]).parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            std::fs::write(&a[2], hex(&key.to_bytes())).expect("write secret key");
            std::fs::write(&a[3], hex(key.verifying_key().as_bytes())).expect("write public key");
            println!("public key: {}", hex(key.verifying_key().as_bytes()));
        }
        Some("sign") if a.len() == 7 => {
            let secret = std::fs::read_to_string(&a[2]).ok().and_then(|s| unhex(&s)).filter(|b| b.len() == 32);
            let Some(secret) = secret else {
                eprintln!("can't read the secret key {}", a[2]);
                exit(1);
            };
            let key = SigningKey::from_bytes(&secret.try_into().unwrap());
            let data = std::fs::read(&a[5]).expect("read installer");
            let sha = hex(&Sha256::digest(&data));
            let msg = update_msg::signed_message(&a[3], &a[4], &sha);
            let sig = base64::engine::general_purpose::STANDARD.encode(key.sign(msg.as_bytes()).to_bytes());
            let json = serde_json::json!({ "version": a[3], "url": a[4], "sha256": sha, "signature": sig, "notes": "" });
            std::fs::write(&a[6], serde_json::to_string_pretty(&json).unwrap()).expect("write latest.json");
            println!("signed {} ({})", a[3], &sha[..12]);
        }
        _ => {
            eprintln!("usage:\n  larp-sign keygen <secret-key-file> <public-key-file>\n  larp-sign sign <secret-key-file> <version> <url> <installer.exe> <latest.json>");
            exit(2);
        }
    }
}

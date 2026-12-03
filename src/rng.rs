//! Secure random values from Windows (BCryptGenRandom) for one-time tokens
//! and secrets.

#[cfg(windows)]
pub fn bytes(n: usize) -> Vec<u8> {
    use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
    let mut buf = vec![0u8; n];
    unsafe {
        let _ = BCryptGenRandom(None, &mut buf, BCRYPT_USE_SYSTEM_PREFERRED_RNG);
    }
    buf
}

#[cfg(not(windows))]
pub fn bytes(n: usize) -> Vec<u8> {
    use std::io::Read;
    let mut buf = vec![0u8; n];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        let _ = f.read_exact(&mut buf);
    }
    buf
}

/// Random token of lowercase letters and digits.
pub fn token(len: usize) -> String {
    const A: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    bytes(len).iter().map(|b| A[*b as usize % A.len()] as char).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn tokens_differ() {
        let a = super::token(24);
        let b = super::token(24);
        assert_eq!(a.len(), 24);
        assert_ne!(a, b);
    }
}

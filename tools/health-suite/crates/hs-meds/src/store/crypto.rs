//! Encryption with what Windows already has: AES-256-GCM from CNG (bcrypt.dll) for the data, and DPAPI (crypt32.dll) to lock the data key to
//! this Windows account. No crypto crate, no OpenSSL. A sealed value is `nonce (12) | tag (16) | ciphertext`.
use windows::Win32::Foundation::{HLOCAL, LocalFree, NTSTATUS};
use windows::Win32::Security::Cryptography::*;
use windows::core::PCWSTR;

pub const KEY_LEN: usize = 32;
const NONCE: usize = 12;
const TAG: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CryptoError {
    #[error("Windows encryption failed ({0}): status {1:#x}")]
    Cng(&'static str, i32),
    #[error("The data could not be decrypted with this key.")]
    BadKeyOrData,
    #[error("This Windows account cannot unlock the key: {0}")]
    Dpapi(String),
}

fn ok(what: &'static str, s: NTSTATUS) -> Result<(), CryptoError> {
    if s.0 >= 0 { Ok(()) } else { Err(CryptoError::Cng(what, s.0)) }
}

pub fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    let s = unsafe { BCryptGenRandom(None, &mut b, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    assert!(s.0 >= 0, "the Windows random number generator failed: {:#x}", s.0);
    b
}

struct Aes {
    alg: BCRYPT_ALG_HANDLE,
    key: BCRYPT_KEY_HANDLE,
}

impl Aes {
    fn new(secret: &[u8; KEY_LEN]) -> Result<Aes, CryptoError> {
        let mut alg = BCRYPT_ALG_HANDLE::default();
        ok("open AES", unsafe { BCryptOpenAlgorithmProvider(&mut alg, BCRYPT_AES_ALGORITHM, PCWSTR::null(), BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0)) })?;
        let mode: Vec<u8> = "ChainingModeGCM\0".encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
        let r = ok("set GCM", unsafe { BCryptSetProperty(BCRYPT_HANDLE(alg.0), BCRYPT_CHAINING_MODE, &mode, 0) });
        let mut key = BCRYPT_KEY_HANDLE::default();
        let r = r.and_then(|_| ok("make key", unsafe { BCryptGenerateSymmetricKey(alg, &mut key, None, secret, 0) }));
        if let Err(e) = r {
            let _ = unsafe { BCryptCloseAlgorithmProvider(alg, 0) };
            return Err(e);
        }
        Ok(Aes { alg, key })
    }
}

// CNG handles may move between threads; every use goes through the app's one state lock, so they are never used at the same time.
unsafe impl Send for Aes {}

impl Drop for Aes {
    fn drop(&mut self) {
        unsafe {
            let _ = BCryptDestroyKey(self.key);
            let _ = BCryptCloseAlgorithmProvider(self.alg, 0);
        }
    }
}

fn mode_info(nonce: &mut [u8], tag: &mut [u8], aad: &mut [u8]) -> BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO {
    BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO {
        cbSize: size_of::<BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO>() as u32,
        dwInfoVersion: 1,
        pbNonce: nonce.as_mut_ptr(),
        cbNonce: nonce.len() as u32,
        pbAuthData: if aad.is_empty() { std::ptr::null_mut() } else { aad.as_mut_ptr() },
        cbAuthData: aad.len() as u32,
        pbTag: tag.as_mut_ptr(),
        cbTag: tag.len() as u32,
        ..Default::default()
    }
}

/// The data key. `aad` names what the value is ("med", "event"), so a value moved to another column does not decrypt.
pub struct Cipher {
    aes: Aes,
}

impl Cipher {
    pub fn new(key: &[u8; KEY_LEN]) -> Result<Cipher, CryptoError> {
        Ok(Cipher { aes: Aes::new(key)? })
    }

    pub fn seal(&self, plain: &[u8], aad: &str) -> Result<Vec<u8>, CryptoError> {
        let mut nonce: [u8; NONCE] = random();
        let mut tag = [0u8; TAG];
        let mut aad = aad.as_bytes().to_vec();
        let info = mode_info(&mut nonce, &mut tag, &mut aad);
        let mut out = vec![0u8; plain.len()];
        let mut n = 0u32;
        ok("encrypt", unsafe { BCryptEncrypt(self.aes.key, Some(plain), Some(&info as *const _ as *const _), None, Some(&mut out), &mut n, BCRYPT_FLAGS(0)) })?;
        out.truncate(n as usize);
        let mut sealed = Vec::with_capacity(NONCE + TAG + out.len());
        sealed.extend_from_slice(&nonce);
        sealed.extend_from_slice(&tag);
        sealed.extend_from_slice(&out);
        Ok(sealed)
    }

    pub fn open(&self, sealed: &[u8], aad: &str) -> Result<Vec<u8>, CryptoError> {
        if sealed.len() < NONCE + TAG {
            return Err(CryptoError::BadKeyOrData);
        }
        let mut nonce: [u8; NONCE] = sealed[..NONCE].try_into().expect("length checked");
        let mut tag: [u8; TAG] = sealed[NONCE..NONCE + TAG].try_into().expect("length checked");
        let body = &sealed[NONCE + TAG..];
        let mut aad = aad.as_bytes().to_vec();
        let info = mode_info(&mut nonce, &mut tag, &mut aad);
        let mut out = vec![0u8; body.len()];
        let mut n = 0u32;
        let s = unsafe { BCryptDecrypt(self.aes.key, Some(body), Some(&info as *const _ as *const _), None, Some(&mut out), &mut n, BCRYPT_FLAGS(0)) };
        if s.0 < 0 {
            return Err(CryptoError::BadKeyOrData);
        }
        out.truncate(n as usize);
        Ok(out)
    }
}

/// Locks the data key so only this Windows account can open it.
pub trait KeyLock {
    fn lock(&self, key: &[u8]) -> Result<Vec<u8>, CryptoError>;
    fn unlock(&self, blob: &[u8]) -> Result<Vec<u8>, CryptoError>;
}

/// DPAPI, current user scope, no prompts.
pub struct Dpapi;

fn blob(b: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB { cbData: b.len() as u32, pbData: b.as_ptr() as *mut u8 }
}

fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    let v = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize) }.to_vec();
    unsafe {
        let _ = LocalFree(Some(HLOCAL(out.pbData as *mut _)));
    }
    v
}

impl KeyLock for Dpapi {
    fn lock(&self, key: &[u8]) -> Result<Vec<u8>, CryptoError> {
        let mut out = CRYPT_INTEGER_BLOB::default();
        unsafe { CryptProtectData(&blob(key), windows::core::w!("hs-meds data key"), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out) }
            .map_err(|e| CryptoError::Dpapi(e.message()))?;
        Ok(take(out))
    }
    fn unlock(&self, b: &[u8]) -> Result<Vec<u8>, CryptoError> {
        let mut out = CRYPT_INTEGER_BLOB::default();
        unsafe { CryptUnprotectData(&blob(b), None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out) }.map_err(|e| CryptoError::Dpapi(e.message()))?;
        Ok(take(out))
    }
}

/// The recovery code is the data key itself, written as 16 groups of 4 hex digits. Whoever has it can open a copy of the data.
pub fn recovery_code(key: &[u8; KEY_LEN]) -> String {
    let hex: String = key.iter().map(|b| format!("{b:02X}")).collect();
    hex.as_bytes().chunks(4).map(|c| std::str::from_utf8(c).expect("ascii")).collect::<Vec<_>>().join("-")
}

/// Reads a recovery code back, ignoring spaces, dashes and case.
pub fn parse_recovery_code(s: &str) -> Option<[u8; KEY_LEN]> {
    let hex: Vec<u8> = s.bytes().filter(|b| b.is_ascii_hexdigit()).collect();
    if hex.len() != KEY_LEN * 2 || s.bytes().any(|b| !(b.is_ascii_hexdigit() || b == b'-' || b.is_ascii_whitespace())) {
        return None;
    }
    let mut key = [0u8; KEY_LEN];
    for (i, pair) in hex.chunks(2).enumerate() {
        key[i] = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_text_round_trips_and_does_not_contain_the_plain_text() {
        let c = Cipher::new(&random()).unwrap();
        let sealed = c.seal(b"Med A, 1 tablet", "med").unwrap();
        assert!(!sealed.windows(5).any(|w| w == b"Med A"));
        assert_eq!(c.open(&sealed, "med").unwrap(), b"Med A, 1 tablet");
        // the same text sealed twice differs (fresh nonce)
        assert_ne!(sealed, c.seal(b"Med A, 1 tablet", "med").unwrap());
    }

    #[test]
    fn a_wrong_key_a_wrong_label_or_a_flipped_bit_is_refused() {
        let c = Cipher::new(&random()).unwrap();
        let sealed = c.seal(b"x", "med").unwrap();
        assert_eq!(Cipher::new(&random()).unwrap().open(&sealed, "med"), Err(CryptoError::BadKeyOrData));
        assert_eq!(c.open(&sealed, "event"), Err(CryptoError::BadKeyOrData));
        let mut bad = sealed.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert_eq!(c.open(&bad, "med"), Err(CryptoError::BadKeyOrData));
        assert_eq!(c.open(&[1, 2, 3], "med"), Err(CryptoError::BadKeyOrData));
    }

    #[test]
    fn dpapi_round_trips_for_this_account() {
        let key: [u8; KEY_LEN] = random();
        let locked = Dpapi.lock(&key).unwrap();
        assert_ne!(&locked[..], &key[..]);
        assert_eq!(Dpapi.unlock(&locked).unwrap(), key);
    }

    #[test]
    fn the_recovery_code_reads_back_however_it_is_typed() {
        let key: [u8; KEY_LEN] = random();
        let code = recovery_code(&key);
        assert_eq!(code.len(), 16 * 4 + 15);
        assert_eq!(parse_recovery_code(&code), Some(key));
        assert_eq!(parse_recovery_code(&code.to_lowercase().replace('-', " ")), Some(key));
        assert_eq!(parse_recovery_code(&code[..20]), None);
        assert_eq!(parse_recovery_code(&format!("{code}Z")), None);
    }
}

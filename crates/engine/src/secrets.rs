//! API keys and sign-in tokens. Encrypted for the current Windows user (DPAPI); a key file is used on
//! other systems, which are only for development. Known values are scrubbed from anything we log.
use crate::{db::Db, error::{Error, Result}, util::now};
use std::sync::RwLock;

static KNOWN: RwLock<Vec<String>> = RwLock::new(Vec::new());

/// Remember a value so it can never appear in logs or error details.
pub fn remember(v: &str) {
    if v.len() < 8 { return; }
    let mut k = KNOWN.write().unwrap();
    if !k.iter().any(|x| x == v) { k.push(v.to_string()); }
}

pub fn redact(s: &str) -> String {
    let mut out = s.to_string();
    for k in KNOWN.read().unwrap().iter() { out = out.replace(k.as_str(), "[hidden]"); }
    static RX: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let rx = RX.get_or_init(|| regex::Regex::new(
        r#"(?i)((?:access_token|refresh_token|client_secret|api[_-]?key|authorization|code|fb_exchange_token|input_token|key)["']?\s*[=:]\s*["']?(?:bearer |oauth )?)[A-Za-z0-9_\-\.\|/+]{12,}"#).unwrap());
    let out = rx.replace_all(&out, "${1}[hidden]").into_owned();
    static RX2: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let rx2 = RX2.get_or_init(|| regex::Regex::new(r"\b(sk-[A-Za-z0-9_\-]{8,}|gsk_[A-Za-z0-9]{8,}|AIza[A-Za-z0-9_\-]{10,}|ya29\.[A-Za-z0-9_\-\.]{8,}|EAA[A-Za-z0-9]{16,})").unwrap());
    rx2.replace_all(&out, "[hidden]").into_owned()
}

pub fn put(db: &Db, id: &str, value: &str) -> Result<()> {
    remember(value);
    let blob = seal(db, value.as_bytes())?;
    let chars: Vec<char> = value.chars().collect();
    let last4: Option<String> = (chars.len() >= 16 && !value.starts_with('{')).then(|| chars[chars.len() - 4..].iter().collect());
    db.run("INSERT INTO secrets(id,blob,last4,updated_at) VALUES(?1,?2,?3,?4) ON CONFLICT(id) DO UPDATE SET blob=excluded.blob,last4=excluded.last4,updated_at=excluded.updated_at",
        &[&id, &blob, &last4, &now()])?;
    Ok(())
}

pub fn get(db: &Db, id: &str) -> Result<Option<String>> {
    let blob: Option<Vec<u8>> = {
        let c = db.lock();
        let r = c.query_row("SELECT blob FROM secrets WHERE id=?1", [id], |r| r.get(0));
        match r { Ok(b) => Some(b), Err(rusqlite::Error::QueryReturnedNoRows) => None, Err(e) => return Err(e.into()) }
    };
    let Some(blob) = blob else { return Ok(None) };
    let v = String::from_utf8(open(db, &blob)?).map_err(|_| unreadable())?;
    if !v.starts_with('{') { remember(&v); }
    Ok(Some(v))
}
pub fn delete(db: &Db, id: &str) -> Result<()> { db.run("DELETE FROM secrets WHERE id=?1", &[&id])?; Ok(()) }
pub fn last4(db: &Db, id: &str) -> Option<String> {
    db.lock().query_row("SELECT last4 FROM secrets WHERE id=?1", [id], |r| r.get::<_, Option<String>>(0)).ok().flatten()
}

fn unreadable() -> Error {
    Error::permanent("secret_unreadable", "This saved key belongs to another PC or Windows user and can't be opened here.")
        .hint("Enter the key again, or reconnect the account.")
}

#[cfg(windows)]
fn seal(_: &Db, data: &[u8]) -> Result<Vec<u8>> { dpapi(data, true) }
#[cfg(windows)]
fn open(_: &Db, data: &[u8]) -> Result<Vec<u8>> { dpapi(data, false) }
#[cfg(windows)]
fn dpapi(data: &[u8], protect: bool) -> Result<Vec<u8>> {
    use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};
    unsafe {
        let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        let ok = if protect {
            CryptProtectData(&input, std::ptr::null(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        } else {
            CryptUnprotectData(&input, std::ptr::null_mut(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        };
        if ok == 0 { return Err(if protect { Error::permanent("encrypt", "Windows could not protect this key.") } else { unreadable() }); }
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(out.pbData as _);
        Ok(v)
    }
}

#[cfg(not(windows))]
fn cipher(db: &Db) -> Result<aes_gcm::Aes256Gcm> {
    use aes_gcm::KeyInit;
    let p = db.path.with_file_name("dev-secret.key");
    let key = match std::fs::read(&p) {
        Ok(k) if k.len() == 32 => k,
        _ => { let k: [u8; 32] = rand::random(); std::fs::write(&p, k)?; k.to_vec() }
    };
    aes_gcm::Aes256Gcm::new_from_slice(&key).map_err(|_| unreadable())
}
#[cfg(not(windows))]
fn seal(db: &Db, data: &[u8]) -> Result<Vec<u8>> {
    use aes_gcm::aead::Aead;
    let n: [u8; 12] = rand::random();
    let mut out = n.to_vec();
    out.extend(cipher(db)?.encrypt((&n).into(), data).map_err(|_| unreadable())?);
    Ok(out)
}
#[cfg(not(windows))]
fn open(db: &Db, data: &[u8]) -> Result<Vec<u8>> {
    use aes_gcm::aead::Aead;
    if data.len() < 13 { return Err(unreadable()); }
    cipher(db)?.decrypt(data[..12].into(), &data[12..]).map_err(|_| unreadable())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trip_and_redaction() {
        let d = tempfile::tempdir().unwrap();
        let db = Db::open(&d.path().join("a.db")).unwrap();
        put(&db, "x", "super-secret-value-1234").unwrap();
        assert_eq!(get(&db, "x").unwrap().unwrap(), "super-secret-value-1234");
        assert_eq!(last4(&db, "x").unwrap(), "1234");
        let raw = std::fs::read(d.path().join("a.db")).unwrap();
        let wal = std::fs::read(d.path().join("a.db-wal")).unwrap_or_default();
        for f in [raw, wal] { assert!(!f.windows(12).any(|w| w == b"super-secret")); }
        assert_eq!(redact("oops super-secret-value-1234!"), "oops [hidden]!");
        assert!(!redact("https://x/?access_token=EAABCDEFGHIJKLMNOP123&x=1").contains("EAAB"));
        assert!(!redact("Authorization: Bearer abcdefghijklmnopqrst").contains("abcdefghijkl"));
    }
}

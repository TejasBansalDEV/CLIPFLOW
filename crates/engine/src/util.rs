use crate::error::{Error, Result};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub fn now() -> i64 { chrono::Utc::now().timestamp_millis() }
pub fn id() -> String { uuid::Uuid::new_v4().simple().to_string() }
pub fn sha(data: &[u8]) -> String { hex::encode(Sha256::digest(data)) }

pub async fn sha_file(path: &std::path::Path) -> Result<String> {
    use tokio::io::AsyncReadExt;
    let mut f = tokio::fs::File::open(path).await?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = f.read(&mut buf).await?;
        if n == 0 { break; }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

/// Short accessors for JSON objects.
pub trait J {
    fn s(&self, k: &str) -> String;
    fn os(&self, k: &str) -> Option<String>;
    fn n(&self, k: &str) -> i64;
    fn on(&self, k: &str) -> Option<i64>;
    fn f(&self, k: &str) -> f64;
    fn of(&self, k: &str) -> Option<f64>;
    fn b(&self, k: &str) -> bool;
    fn need(&self, k: &str, label: &str) -> Result<String>;
}
impl J for Value {
    fn s(&self, k: &str) -> String { self.os(k).unwrap_or_default() }
    fn os(&self, k: &str) -> Option<String> {
        self.get(k).and_then(|v| v.as_str()).map(|s| s.to_string()).filter(|s| !s.is_empty())
    }
    fn n(&self, k: &str) -> i64 { self.on(k).unwrap_or(0) }
    fn on(&self, k: &str) -> Option<i64> {
        self.get(k).and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)).or_else(|| v.as_str().and_then(|s| s.parse().ok())))
    }
    fn f(&self, k: &str) -> f64 { self.of(k).unwrap_or(0.0) }
    fn of(&self, k: &str) -> Option<f64> {
        self.get(k).and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
    }
    fn b(&self, k: &str) -> bool {
        match self.get(k) { Some(Value::Bool(b)) => *b, Some(Value::Number(n)) => n.as_i64() != Some(0), _ => false }
    }
    fn need(&self, k: &str, label: &str) -> Result<String> {
        let v = self.s(k).trim().to_string();
        if v.is_empty() { Err(Error::invalid(format!("{label} is required."))) } else { Ok(v) }
    }
}

pub fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n { return s.to_string(); }
    let cut: String = s.chars().take(n.saturating_sub(1)).collect();
    let cut = match cut.rfind(' ') { Some(i) if i > n / 2 => cut[..i].to_string(), _ => cut };
    format!("{}…", cut.trim_end())
}

pub fn slug(s: &str) -> String {
    let out: String = s.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let out = out.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    if out.is_empty() { "clip".into() } else { out.chars().take(48).collect() }
}

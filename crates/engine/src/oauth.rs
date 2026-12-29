//! Sign-in through the system browser. The answer comes back to a listener on this PC only.
use crate::{engine::{Ctx, Engine}, error::{Error, Result}, secrets, settings, util::*};
use base64::Engine as _;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{sync::Arc, time::Duration};
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpListener};

pub const META_PORT: u16 = 47813;
const YT_SCOPES: &str = "https://www.googleapis.com/auth/youtube https://www.googleapis.com/auth/youtube.upload https://www.googleapis.com/auth/yt-analytics.readonly";
const META_SCOPES: &str = "instagram_basic,instagram_content_publish,instagram_manage_insights,pages_show_list,pages_read_engagement,pages_manage_posts,read_insights,business_management";

fn token(n: usize) -> String { let b: Vec<u8> = (0..n).map(|_| rand::random()).collect(); base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b) }

/// Saves the owner's own app registration for a platform.
pub fn save_app(eng: &Engine, p: &Value) -> Result<()> {
    let (id, secret) = (p.need("client_id", "The app ID")?, p.s("client_secret").trim().to_string());
    let (key, sid, label) = match p.s("platform").as_str() {
        "google" => {
            if !id.ends_with(".apps.googleusercontent.com") { return Err(Error::invalid("A Google client ID ends with .apps.googleusercontent.com. Copy the whole value.")); }
            ("google_client_id", "app:google", "Google")
        }
        "meta" => {
            if !id.chars().all(|c| c.is_ascii_digit()) || id.len() < 8 { return Err(Error::invalid("A Meta app ID is a long number. Copy it from the top of your app's page.")); }
            ("meta_app_id", "app:meta", "Meta")
        }
        _ => return Err(Error::invalid("Unknown platform.")),
    };
    if secret.is_empty() && secrets::get(&eng.db, sid).ok().flatten().is_none() { return Err(Error::invalid("Paste the app secret too.")); }
    eng.db.set_setting(key, &json!(id))?;
    if p.s("platform") == "meta" { eng.db.set_setting("meta_config_id", &json!(p.s("config_id").trim()))?; }
    if !secret.is_empty() { secrets::put(&eng.db, sid, &secret)?; }
    eng.log("info", &Ctx::default(), &format!("{label} app details saved"), None);
    eng.changed(&["settings", "accounts"]);
    Ok(())
}
pub fn app(eng: &Engine, platform: &str) -> Result<(String, String)> {
    let (k, s, l) = if platform == "google" { ("google_client_id", "app:google", "Google") } else { ("meta_app_id", "app:meta", "Meta") };
    let id = settings::text(&eng.db, k);
    let sec = secrets::get(&eng.db, s)?.unwrap_or_default();
    if id.is_empty() || sec.is_empty() { return Err(Error::permanent("app_not_set", format!("Your {l} app details are not filled in yet.")).hint("Open Integrations and follow the one-time setup.")); }
    Ok((id, sec))
}

/// Returns the address to open. The result arrives later as an `oauth` event.
pub async fn begin(eng: &Arc<Engine>, platform: &str, brand: Option<String>) -> Result<Value> {
    let google = platform == "youtube";
    let (cid, secret) = app(eng, if google { "google" } else { "meta" })?;
    let port = if google { 0 } else { META_PORT };
    let l = TcpListener::bind(("127.0.0.1", port)).await.map_err(|_| Error::invalid("A sign-in is already open. Finish it in your browser, or wait a minute and try again."))?;
    let port = l.local_addr()?.port();
    let (state, verifier) = (token(24), token(48));
    let redirect = if google { format!("http://127.0.0.1:{port}") } else { format!("http://localhost:{port}/") };
    let mut u = url::Url::parse(&if google { eng.cfg.endpoints.google_auth.clone() } else { format!("{}/{}/dialog/oauth", eng.cfg.endpoints.facebook_dialog, crate::meta::VERSION) }).map_err(|e| Error::permanent("internal", e.to_string()))?;
    {
        let mut q = u.query_pairs_mut();
        q.append_pair("client_id", &cid).append_pair("redirect_uri", &redirect).append_pair("state", &state).append_pair("response_type", "code");
        if google {
            let ch = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
            q.append_pair("scope", YT_SCOPES).append_pair("access_type", "offline").append_pair("prompt", "consent select_account").append_pair("code_challenge", &ch).append_pair("code_challenge_method", "S256");
        } else {
            let cfg = settings::text(&eng.db, "meta_config_id");
            if cfg.is_empty() { q.append_pair("scope", META_SCOPES); } else { q.append_pair("config_id", &cfg); }
        }
    }
    let e = eng.clone();
    let pf = platform.to_string();
    tokio::spawn(async move {
        let r = tokio::time::timeout(Duration::from_secs(600), wait_code(l, &state)).await
            .unwrap_or_else(|_| Err(Error::invalid("The sign-in wasn't finished in time. Try again when you're ready.")));
        let r = match r {
            Ok(code) if google => crate::youtube::connect(&e, &cid, &secret, &code, &verifier, &redirect, brand).await,
            Ok(code) => crate::meta::connect(&e, &cid, &secret, &code, &redirect, brand).await,
            Err(x) => Err(x),
        };
        match r {
            Ok(msg) => { e.log("success", &Ctx::default(), &msg, None); e.emit(json!({"type":"oauth","ok":true,"platform":pf,"message":msg})); }
            Err(x) => { e.log("error", &Ctx::default(), &format!("Sign-in failed: {}", x.message), x.detail.as_deref()); e.emit(json!({"type":"oauth","ok":false,"platform":pf,"message":x.message,"hint":x.hint})); }
        }
        e.changed(&["accounts", "brands"]);
    });
    Ok(json!({"url": u.to_string()}))
}

async fn wait_code(l: TcpListener, state: &str) -> Result<String> {
    loop {
        let (mut s, _) = l.accept().await?;
        let mut buf = vec![0u8; 8192];
        let n = match tokio::time::timeout(Duration::from_secs(5), s.read(&mut buf)).await { Ok(Ok(n)) => n, _ => continue };
        let line = String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or("").to_string();
        let path = line.split(' ').nth(1).unwrap_or("/");
        let Ok(u) = url::Url::parse(&format!("http://localhost{path}")) else { continue };
        let q = |k: &str| u.query_pairs().find(|(a, _)| a == k).map(|(_, v)| v.into_owned());
        // Browsers also ask for icons; ignore anything that isn't the answer to this sign-in.
        if q("state").as_deref() != Some(state) {
            let _ = s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
            continue;
        }
        let ok = q("code").is_some();
        let (h, m) = if ok { ("You're connected", "You can close this tab and go back to Clipflow.") } else { ("Sign-in was cancelled", "Nothing was changed. You can close this tab.") };
        let html = format!("<!doctype html><meta charset=utf-8><title>Clipflow</title><body style='margin:0;height:100vh;display:grid;place-items:center;background:#0e0e10;color:#f5f3ee;font:16px Segoe UI,system-ui'><div style='text-align:center'><h1 style='font-size:28px;margin:0 0 8px'>{h}</h1><p style='color:#a5a29a'>{m}</p></div>");
        let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}", html.len()).as_bytes()).await;
        let _ = s.shutdown().await;
        return q("code").ok_or_else(|| Error::invalid("The sign-in was cancelled or refused in the browser."));
    }
}

pub fn save_tokens(eng: &Engine, account: &str, t: &Value) -> Result<()> {
    for k in ["access", "refresh"] { if let Some(v) = t.os(k) { secrets::remember(&v); } }
    secrets::put(&eng.db, &format!("account:{account}"), &t.to_string())
}
pub fn tokens(eng: &Engine, account: &str) -> Result<Value> {
    let v = secrets::get(&eng.db, &format!("account:{account}"))?.ok_or_else(|| Error::permanent("account_expired", "This account has to be connected again.").hint("Open Integrations and reconnect it."))?;
    let v: Value = serde_json::from_str(&v)?;
    for k in ["access", "refresh"] { if let Some(x) = v.os(k) { secrets::remember(&x); } }
    Ok(v)
}
/// Adds or refreshes an account. An account already used by another brand stays there.
#[allow(clippy::too_many_arguments)]
pub fn upsert_account(eng: &Engine, platform: &str, ext: &str, name: &str, handle: &str, avatar: &str, meta: &Value, expires: Option<i64>, brand: Option<&str>, tok: &Value) -> Result<String> {
    let old = eng.db.one("SELECT * FROM accounts WHERE platform=?1 AND external_id=?2", &[&platform, &ext])?;
    let aid = old.as_ref().map(|o| o.s("id")).unwrap_or_else(id);
    eng.db.run("INSERT INTO accounts(id,brand_id,platform,external_id,name,handle,avatar_url,meta_json,expires_at,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?10)
        ON CONFLICT(id) DO UPDATE SET name=excluded.name,handle=excluded.handle,avatar_url=excluded.avatar_url,meta_json=excluded.meta_json,expires_at=excluded.expires_at,status='connected',status_reason=NULL,brand_id=coalesce(accounts.brand_id,excluded.brand_id),updated_at=excluded.updated_at",
        &[&aid, &brand, &platform, &ext, &name, &handle, &avatar, &meta.to_string(), &expires, &now()])?;
    save_tokens(eng, &aid, tok)?;
    // Work that stopped because the sign-in had run out can go on.
    eng.db.run("UPDATE jobs SET state='queued',attempts=0,run_after=0 WHERE state IN ('failed','waiting') AND error_code='account_expired' AND post_id IN (SELECT id FROM posts WHERE account_id=?1)", &[&aid])?;
    eng.db.run("UPDATE posts SET status='scheduled',last_error=NULL,last_hint=NULL WHERE status='failed' AND account_id=?1 AND id IN (SELECT post_id FROM jobs WHERE state='queued')", &[&aid])?;
    Ok(aid)
}
pub fn mark_expired(eng: &Engine, account: &str, why: &str) -> Error {
    let was = eng.db.one("SELECT name,status FROM accounts WHERE id=?1", &[&account]).ok().flatten().unwrap_or(Value::Null);
    let _ = eng.db.run("UPDATE accounts SET status='expired',status_reason=?2,updated_at=?3 WHERE id=?1", &[&account, &why, &now()]);
    if was.s("status") != "expired" { eng.notify("error", &format!("{} needs to be reconnected", was.s("name")), why, "integrations"); }
    eng.changed(&["accounts"]);
    Error::permanent("account_expired", why).hint("Open Integrations and reconnect the account. Waiting posts continue afterwards.")
}

/// Whether posts can go to this account at all, as far as is known.
pub fn can_post(a: &Value) -> bool { a.s("platform") == "youtube" || crate::meta::allowed(a, "publish") }
pub fn accounts(eng: &Engine) -> Result<Value> {
    let mut a = eng.db.all("SELECT a.*,b.name brand_name,b.color brand_color FROM accounts a LEFT JOIN brands b ON b.id=a.brand_id ORDER BY a.platform,a.name", &[])?;
    for x in a.iter_mut() { let (l, p) = (crate::meta::limits(x), can_post(x)); x["limits"] = json!(l); x["can_post"] = json!(p); }
    let ready = |k: &str| { let (s, i) = if k == "google" { ("app:google", "google_client_id") } else { ("app:meta", "meta_app_id") }; !settings::text(&eng.db, i).is_empty() && eng.db.int("SELECT count(*) FROM secrets WHERE id=?1", &[&s]).unwrap_or(0) > 0 };
    Ok(json!({"accounts": a, "apps": {"google": ready("google"), "meta": ready("meta"), "meta_redirect": format!("http://localhost:{META_PORT}/")}}))
}
pub fn assign(eng: &Engine, id: &str, brand: Option<String>) -> Result<()> {
    let live = eng.db.int("SELECT count(*) FROM posts WHERE account_id=?1 AND status IN ('scheduled','uploading','publishing','platform_scheduled','needs_verification')", &[&id])?;
    if live > 0 { return Err(Error::invalid("This account still has posts in the calendar. Move or cancel them first.")); }
    eng.db.run("UPDATE accounts SET brand_id=?2,updated_at=?3 WHERE id=?1", &[&id, &brand, &now()])?;
    eng.changed(&["accounts", "brands"]);
    Ok(())
}
pub async fn disconnect(eng: &Engine, id: &str) -> Result<()> {
    let a = eng.db.one("SELECT * FROM accounts WHERE id=?1", &[&id])?.ok_or_else(|| Error::not_found("account"))?;
    if eng.db.int("SELECT count(*) FROM posts WHERE account_id=?1 AND status IN ('uploading','publishing','platform_scheduled','needs_verification')", &[&id])? > 0 {
        return Err(Error::invalid("This account still has posts on their way out. Withdraw them in the calendar first."));
    }
    if a.s("platform") == "youtube" {
        if let Ok(t) = tokens(eng, id) {
            let u = eng.cfg.endpoints.google_token.replace("/token", "/revoke");
            let _ = eng.http.post(u).form(&[("token", t.os("refresh").unwrap_or(t.s("access")))]).timeout(Duration::from_secs(10)).send().await;
        }
    }
    eng.db.run("UPDATE posts SET status='cancelled' WHERE account_id=?1 AND status IN ('scheduled','failed')", &[&id])?;
    secrets::delete(&eng.db, &format!("account:{id}"))?;
    eng.db.run("DELETE FROM accounts WHERE id=?1", &[&id])?;
    eng.log("info", &Ctx::default(), &format!("Disconnected {}", a.s("name")), None);
    eng.changed(&["accounts", "brands", "posts"]);
    Ok(())
}

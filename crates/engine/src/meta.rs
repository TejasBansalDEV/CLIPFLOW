//! Instagram and Facebook Pages through the official Graph API.
use crate::{engine::{Ctx, Engine}, error::{Error, Kind, Result}, jobs::JobCtx, oauth, secrets, sources::Found, util::*};
use serde_json::{json, Value};
use std::{path::Path, time::Duration};

pub const VERSION: &str = "v27.0";

fn graph(eng: &Engine, p: &str) -> String { format!("{}/{VERSION}/{p}", eng.cfg.endpoints.graph) }

async fn answer(eng: &Engine, acc: Option<&str>, r: reqwest::RequestBuilder) -> Result<Value> {
    let res = r.send().await?;
    let st = res.status().as_u16();
    let t = res.text().await?;
    let v: Value = serde_json::from_str(&t).unwrap_or(Value::Null);
    if st < 300 && v.get("error").is_none() { return Ok(v); }
    let e = &v["error"];
    let (code, sub, msg) = (e.n("code"), e.n("error_subcode"), e.os("error_user_msg").unwrap_or(e.s("message")));
    let out = match (code, sub) {
        (190, _) | (102, _) => match acc { Some(a) => oauth::mark_expired(eng, a, "Meta no longer accepts this connection. This happens after a password change or when access is removed."), None => Error::permanent("account_expired", "Meta no longer accepts this connection.").hint("Reconnect in Integrations.") },
        (4 | 17 | 32 | 613 | 80002 | 80006, _) => Error::wait("rate_limited", "Meta asked Clipflow to slow down.", 1800),
        (9, 2207042) | (_, 2207042) => Error::wait("quota", "This account reached Instagram's limit for posts through apps today.", 3 * 3600),
        (_, 2207026) => Error::permanent("format", "Instagram didn't accept the video format."),
        (_, 2207050) => Error::permanent("restricted", "This Instagram account is restricted right now.").hint("Open the Instagram app and resolve any notices there."),
        (_, 2207051) => Error::permanent("spam", "Instagram blocked this post as suspected spam.").hint("Wait a day, then change the text and try again."),
        (10 | 200..=299, _) => Error::permanent("permissions", "Your Meta app isn't allowed to do this.").hint("Add the missing permission to your Meta app, then connect again in Integrations."),
        (110, _) => Error::permanent("not_professional", "This profile isn't a professional Instagram account, so apps can't read it.").hint("Only business and creator accounts can be monitored."),
        (1 | 2, _) => Error::retry("platform_down", "Meta is having problems right now.").after(180),
        _ if st >= 500 => Error::retry("platform_down", "Meta is having problems right now.").after(180),
        _ => Error::permanent("platform", if msg.is_empty() { format!("Meta answered with an error ({st}).") } else { format!("Meta: {}", clip(&msg, 220)) }),
    };
    Err(out.detail(format!("HTTP {st} code {code}/{sub} {}", if msg.is_empty() { t } else { msg })))
}
fn tok(eng: &Engine, acc: &str) -> Result<String> { Ok(oauth::tokens(eng, acc)?.s("access")) }
async fn get(eng: &Engine, acc: &str, path: &str, q: &[(&str, &str)]) -> Result<Value> {
    answer(eng, Some(acc), eng.http.get(graph(eng, path)).query(q).bearer_auth(tok(eng, acc)?).timeout(Duration::from_secs(60))).await
}
async fn post(eng: &Engine, acc: &str, path: &str, b: &Value) -> Result<Value> {
    answer(eng, Some(acc), eng.http.post(graph(eng, path)).json(b).bearer_auth(tok(eng, acc)?).timeout(Duration::from_secs(120))).await
}

// ---------- what this Meta app may do ----------

/// The permission behind each thing Clipflow wants to do.
fn needs(platform: &str, what: &str) -> &'static str {
    match (platform, what) { ("instagram", "publish") => "instagram_content_publish", ("instagram", _) => "instagram_manage_insights", (_, "publish") => "pages_manage_posts", _ => "read_insights" }
}
/// False once Meta told us, at sign-in or by refusing, that this account can't be used for `what`.
pub fn allowed(a: &Value, what: &str) -> bool {
    let m = &a["meta"];
    if m["refused"].b(what) { return false; }
    m["granted"].as_array().map(|g| g.is_empty() || g.iter().any(|x| x == needs(&a.s("platform"), what))).unwrap_or(true)
}
pub fn refused(eng: &Engine, acc: &str, what: &str) -> Result<()> {
    eng.db.run("UPDATE accounts SET meta_json=json_set(json_set(meta_json,'$.refused',json(coalesce(json_extract(meta_json,'$.refused'),'{}'))),'$.refused.'||?2,json('true')) WHERE id=?1", &[&acc, &what])?;
    eng.changed(&["accounts"]);
    Ok(())
}
/// In plain words, what won't work with an account. Shown next to it in Integrations.
pub fn limits(a: &Value) -> Vec<String> {
    if a.s("platform") == "youtube" { return vec![]; }
    let mut out = vec![];
    if !allowed(a, "publish") { out.push(format!("Can't post here yet. Your Meta app is missing {}.", needs(&a.s("platform"), "publish"))); }
    if !allowed(a, "numbers") { out.push(format!("No statistics, because your Meta app is missing {}. Posting is not affected.", needs(&a.s("platform"), "numbers"))); }
    out
}
/// The permissions a sign-in really carries, straight from Meta. None if Meta won't say.
async fn granted(eng: &Engine, cid: &str, secret: &str, token: &str) -> Option<Vec<String>> {
    let v = answer(eng, None, eng.http.get(graph(eng, "debug_token")).query(&[("input_token", token)]).bearer_auth(format!("{cid}|{secret}")).timeout(Duration::from_secs(40))).await.ok()?;
    let l: Vec<String> = v["data"]["scopes"].as_array()?.iter().filter_map(|s| s.as_str().map(String::from)).collect();
    (!l.is_empty()).then_some(l)
}
/// Accounts connected by an earlier version don't have this list yet.
pub async fn learn(eng: &Engine, a: &Value) -> Result<Value> {
    if a["meta"]["granted"].is_array() { return Ok(a.clone()); }
    let (Ok((cid, secret)), Ok(t)) = (oauth::app(eng, "meta"), tok(eng, &a.s("id"))) else { return Ok(a.clone()) };
    let Some(g) = granted(eng, &cid, &secret, &t).await else { return Ok(a.clone()) };
    eng.db.run("UPDATE accounts SET meta_json=json_set(meta_json,'$.granted',json(?2)) WHERE id=?1", &[&a.s("id"), &json!(g).to_string()])?;
    eng.changed(&["accounts"]);
    let mut a = a.clone();
    a["meta"]["granted"] = json!(g);
    Ok(a)
}

pub async fn connect(eng: &Engine, cid: &str, secret: &str, code: &str, redirect: &str, brand: Option<String>) -> Result<String> {
    let v = answer(eng, None, eng.http.post(graph(eng, "oauth/access_token")).form(&[("client_id", cid), ("client_secret", secret), ("redirect_uri", redirect), ("code", code)])).await
        .map_err(|e| if e.kind == Kind::Permanent { Error::permanent("sign_in", "Meta didn't accept the sign-in.").hint("Check the app ID and secret, and that the redirect address is saved in your Meta app.").detail(e.detail.unwrap_or_default()) } else { e })?;
    secrets::remember(&v.s("access_token"));
    let l = answer(eng, None, eng.http.post(graph(eng, "oauth/access_token")).form(&[("grant_type", "fb_exchange_token"), ("client_id", cid), ("client_secret", secret), ("fb_exchange_token", &v.s("access_token"))])).await?;
    let user = l.s("access_token");
    secrets::remember(&user);
    let expires = l.on("expires_in").filter(|n| *n > 0).map(|n| now() + n * 1000);
    let p = answer(eng, None, eng.http.get(graph(eng, "me/accounts")).query(&[("fields", "id,name,access_token,followers_count,picture{url},instagram_business_account{id,username,name,profile_picture_url,followers_count}"), ("limit", "100")]).bearer_auth(&user)).await?;
    let pages = p["data"].as_array().cloned().unwrap_or_default();
    if pages.is_empty() { return Err(Error::permanent("no_page", "No Facebook Page was shared with Clipflow.").hint("Your Instagram account must be linked to a Facebook Page you manage. Connect again and select that Page.")); }
    let can = granted(eng, cid, secret, &user).await.unwrap_or_default();
    let igs = pages.iter().filter(|p| !p["instagram_business_account"].is_null()).count();
    let mut names = vec![];
    for pg in &pages {
        let t = json!({"access": pg.s("access_token")});
        let ig = &pg["instagram_business_account"];
        // With one Instagram account the choice of brand is obvious; otherwise the owner assigns them.
        let b = if igs == 1 && !ig.is_null() { brand.as_deref() } else { None };
        if !ig.is_null() {
            oauth::upsert_account(eng, "instagram", &ig.s("id"), &ig.os("name").unwrap_or(ig.s("username")), &format!("@{}", ig.s("username")), &ig.s("profile_picture_url"), &json!({"page_id": pg.s("id"), "followers": ig.on("followers_count"), "granted": can}), expires, b, &t)?;
            names.push(format!("@{}", ig.s("username")));
        }
        oauth::upsert_account(eng, "facebook", &pg.s("id"), &pg.s("name"), "", &pg["picture"]["data"].s("url"), &json!({"followers": pg.on("followers_count"), "granted": can}), expires, None, &t)?;
    }
    crate::analytics::queue_all(eng)?;
    // Instagram profiles that couldn't be read before may work now.
    eng.db.run("UPDATE sources SET next_check_at=?1,last_status=NULL,last_error=NULL,last_hint=NULL WHERE kind='instagram' AND last_status='error'", &[&now()])?;
    eng.changed(&["sources"]);
    if names.is_empty() {
        return Ok(if !can.is_empty() && !can.iter().any(|c| c == "instagram_basic") { "Facebook Page connected, but not Instagram: your Meta app is missing the permission instagram_basic. Add it to the configuration and connect again.".into() }
            else { "Facebook Page connected, but Meta shared no Instagram account with it. Connect again and select both the Page and the Instagram account.".into() });
    }
    Ok(format!("Instagram connected: {}", names.join(", ")))
}

/// Meta's long-lived access is limited in time; say so before it runs out.
pub fn warn_expiring(eng: &Engine) -> Result<()> {
    for a in eng.db.all("SELECT * FROM accounts WHERE status='connected' AND expires_at IS NOT NULL AND expires_at<?1", &[&(now() + 7 * 86_400_000)])? {
        let key = format!("warned:{}:{}", a.s("id"), a.n("expires_at"));
        if eng.db.setting(&key).is_some() { continue; }
        eng.db.set_setting(&key, &json!(true))?;
        eng.notify("warning", &format!("Reconnect {} soon", a.s("name")), "Meta limits how long a connection lasts. Reconnect within a week so posts keep going out.", "integrations");
    }
    Ok(())
}

fn no_reading() -> Error {
    Error::permanent("no_reading", "Meta doesn't let your app read other people's Instagram profiles.")
        .hint("That needs the permission instagram_manage_insights, and Meta may ask for an app review. Use the creator's YouTube channel or a website instead. Posting to your own Instagram is not affected.")
}

/// Recent videos of another professional account, through Instagram's own business discovery.
pub async fn discover(eng: &Engine, handle: &str) -> Result<Vec<Found>> {
    if !regex::Regex::new(r"^[A-Za-z0-9._]{1,30}$").unwrap().is_match(handle) { return Err(Error::invalid("That isn't a valid Instagram name.")); }
    let a = eng.db.one("SELECT * FROM accounts WHERE platform='instagram' AND status='connected' ORDER BY created_at LIMIT 1", &[])?
        .ok_or_else(|| Error::permanent("needs_account", "Reading Instagram profiles needs a connected Instagram account.").hint("Connect yours in Integrations. This source starts working by itself afterwards."))?;
    let a = learn(eng, &a).await?;
    if !allowed(&a, "read") { return Err(no_reading()); }
    let f = format!("business_discovery.username({handle}){{username,name,media.limit(25){{id,caption,media_type,media_product_type,media_url,permalink,thumbnail_url,timestamp}}}}");
    let v = match get(eng, &a.s("id"), &a.s("external_id"), &[("fields", &f)]).await {
        Err(e) if e.code == "permissions" => { refused(eng, &a.s("id"), "read")?; return Err(no_reading().detail(e.detail.unwrap_or_default())); }
        r => r?,
    };
    let d = &v["business_discovery"];
    Ok(d["media"]["data"].as_array().into_iter().flatten().filter(|m| m.s("media_type") == "VIDEO").map(|m| {
        let cap = m.s("caption");
        Found {
            kind: "video".into(), title: clip(cap.lines().find(|l| !l.trim().is_empty()).unwrap_or(&format!("Reel by @{handle}")), 140), url: m.s("permalink"), author: Some(format!("@{handle}")),
            published_at: chrono::DateTime::parse_from_str(&m.s("timestamp"), "%Y-%m-%dT%H:%M:%S%z").ok().map(|t| t.timestamp_millis()), description: clip(&cap, 1500), thumb: m.os("thumbnail_url"),
            // Instagram leaves this out for reels with licensed music.
            meta: m.os("media_url").map(|u| json!({"media_url": u})).unwrap_or(json!({})), ..Default::default()
        }
    }).collect())
}

// ---------- Instagram publishing ----------

pub async fn quota(eng: &Engine, a: &Value) -> Result<()> {
    let v = match get(eng, &a.s("id"), &format!("{}/content_publishing_limit", a.s("external_id")), &[("fields", "quota_usage,config")]).await {
        Ok(v) => v, Err(e) if ["platform", "permissions"].contains(&e.code.as_str()) => return Ok(()), Err(e) => return Err(e) };
    let d = &v["data"][0];
    if let (Some(u), Some(t)) = (d.on("quota_usage"), d["config"].on("quota_total")) { if u >= t { return Err(Error::wait("quota", format!("This account used all {t} posts Instagram allows through apps in 24 hours."), 2 * 3600)); } }
    Ok(())
}
/// Songs Instagram lets apps use: what is trending now, or the matches for a search.
pub async fn ig_audio(eng: &Engine, a: &Value, search: &str) -> Result<Vec<Value>> {
    let ext = a.s("external_id");
    let mut q = vec![("audio_type", "music"), ("user_id", ext.as_str())];
    if !search.is_empty() { q.push(("search_query", search)); }
    let v = get(eng, &a.s("id"), "ig_audio", &q).await?;
    let l = v["audio"].as_array().or(v["data"].as_array()).cloned().unwrap_or_default();
    Ok(l.iter().filter(|x| x.os("audio_id").or(x.on("audio_id").map(|n| n.to_string())).is_some() && x.on("duration_in_ms").unwrap_or(60_000) >= 10_000)
        .map(|x| json!({"audio_id": x.os("audio_id").or(x.on("audio_id").map(|n| n.to_string())), "title": x.os("title").unwrap_or("Untitled".into()), "artist": x.s("display_artist"), "length": x.n("duration_in_ms") / 1000, "link": x.os("on_platform_audio_preview_link").or(x.os("download_url"))})).collect())
}
/// `song` is an id from `ig_audio`. The sound in the file is then turned down as far as Instagram allows.
pub async fn ig_container(eng: &Engine, a: &Value, caption: &str, thumb_ms: i64, song: Option<&str>) -> Result<String> {
    let mut b = json!({"media_type": "REELS", "upload_type": "resumable", "caption": caption, "share_to_feed": true, "thumb_offset": thumb_ms});
    if let Some(s) = song { b["audio_configuration"] = json!({"audio_id": s, "audio_volume": 100, "video_volume": 1}); }
    let v = post(eng, &a.s("id"), &format!("{}/media", a.s("external_id")), &b).await?;
    v.os("id").ok_or_else(|| Error::retry("platform", "Instagram didn't open an upload."))
}
pub async fn ig_state(eng: &Engine, a: &Value, c: &str) -> Result<Value> { get(eng, &a.s("id"), c, &[("fields", "id,status,status_code,video_status")]).await }
pub async fn send(cx: &JobCtx, a: &Value, url: &str, file: &Path, at: u64) -> Result<()> {
    use tokio::io::AsyncSeekExt;
    let size = std::fs::metadata(file)?.len();
    let mut f = tokio::fs::File::open(file).await?;
    f.seek(std::io::SeekFrom::Start(at)).await?;
    let c2 = cx.clone();
    let mut done = at;
    use futures_util::StreamExt;
    let s = tokio_util::io::ReaderStream::with_capacity(f, 256 * 1024).map(move |b| {
        if c2.stopped() { return Err(std::io::Error::other("cancelled")); }
        if let Ok(b) = &b { done += b.len() as u64; c2.progress(done as f64 / size as f64); }
        b
    });
    let r = cx.eng.http.post(url).header("Authorization", format!("OAuth {}", tok(&cx.eng, &a.s("id"))?)).header("offset", at).header("file_size", size).header("Content-Type", "application/octet-stream").header("Content-Length", size - at).body(reqwest::Body::wrap_stream(s));
    let v = answer(&cx.eng, Some(&a.s("id")), r).await;
    cx.check()?;
    let v = v?;
    if v.get("success").map(|s| s == false).unwrap_or(false) { return Err(Error::retry("upload", "Meta didn't accept the upload.").detail(v.to_string())); }
    Ok(())
}
pub async fn ig_upload(cx: &JobCtx, a: &Value, c: &str, file: &Path) -> Result<()> {
    let st = ig_state(&cx.eng, a, c).await?;
    let at = st["video_status"]["uploading_phase"].n("bytes_transferred").max(0) as u64;
    if at >= std::fs::metadata(file)?.len() { return Ok(()); }
    send(cx, a, &format!("{}/ig-api-upload/{VERSION}/{c}", cx.eng.cfg.endpoints.rupload), file, at).await
}
pub async fn ig_publish(eng: &Engine, a: &Value, c: &str) -> Result<String> {
    let v = post(eng, &a.s("id"), &format!("{}/media_publish", a.s("external_id")), &json!({"creation_id": c})).await?;
    v.os("id").ok_or_else(|| Error::unknown("no_answer", "Instagram didn't confirm the post."))
}
pub async fn permalink(eng: &Engine, a: &Value, id: &str) -> Option<String> { get(eng, &a.s("id"), id, &[("fields", "permalink")]).await.ok()?.os("permalink") }
pub async fn ig_find(eng: &Engine, a: &Value, caption: &str, since: i64) -> Result<Option<(String, String)>> {
    let v = get(eng, &a.s("id"), &format!("{}/media", a.s("external_id")), &[("fields", "id,caption,permalink,timestamp"), ("limit", "15")]).await?;
    let want = caption.trim();
    Ok(v["data"].as_array().into_iter().flatten().find(|m| {
        let t = chrono::DateTime::parse_from_str(&m.s("timestamp"), "%Y-%m-%dT%H:%M:%S%z").map(|t| t.timestamp_millis()).unwrap_or(0);
        m.s("caption").trim() == want && t >= since - 60_000
    }).map(|m| (m.s("id"), m.s("permalink"))))
}

// ---------- Facebook Page reels ----------

pub async fn fb_start(eng: &Engine, a: &Value) -> Result<String> {
    let v = post(eng, &a.s("id"), &format!("{}/video_reels", a.s("external_id")), &json!({"upload_phase": "start"})).await?;
    v.os("video_id").ok_or_else(|| Error::retry("platform", "Facebook didn't open an upload."))
}
pub async fn fb_state(eng: &Engine, a: &Value, vid: &str) -> Result<Value> { Ok(get(eng, &a.s("id"), vid, &[("fields", "status")]).await?["status"].clone()) }
pub async fn fb_upload(cx: &JobCtx, a: &Value, vid: &str, file: &Path) -> Result<()> {
    let st = fb_state(&cx.eng, a, vid).await?;
    let p = &st["uploading_phase"];
    let at = p.on("bytes_transfered").or(p.on("bytes_transferred")).unwrap_or(0).max(0) as u64;
    if p.s("status") == "complete" || at >= std::fs::metadata(file)?.len() { return Ok(()); }
    send(cx, a, &format!("{}/video-upload/{VERSION}/{vid}", cx.eng.cfg.endpoints.rupload), file, at).await
}
pub async fn fb_finish(eng: &Engine, a: &Value, vid: &str, title: &str, text: &str, at: Option<i64>) -> Result<()> {
    let mut b = json!({"upload_phase": "finish", "video_id": vid, "title": title, "description": text, "video_state": if at.is_some() { "SCHEDULED" } else { "PUBLISHED" }});
    if let Some(t) = at { b["scheduled_publish_time"] = json!(t / 1000); }
    post(eng, &a.s("id"), &format!("{}/video_reels", a.s("external_id")), &b).await.map(|_| ())
}
pub async fn fb_move(eng: &Engine, a: &Value, vid: &str, at: i64) -> Result<()> { post(eng, &a.s("id"), vid, &json!({"scheduled_publish_time": at / 1000})).await.map(|_| ()) }
pub async fn fb_delete(eng: &Engine, a: &Value, vid: &str) -> Result<()> {
    answer(eng, Some(&a.s("id")), eng.http.delete(graph(eng, vid)).bearer_auth(tok(eng, &a.s("id"))?)).await.map(|_| ())
}

// ---------- numbers ----------

pub async fn followers(eng: &Engine, a: &Value) -> Result<Option<i64>> { Ok(get(eng, &a.s("id"), &a.s("external_id"), &[("fields", "followers_count")]).await?.on("followers_count")) }
pub async fn insights(eng: &Engine, a: &Value, media: &str) -> Result<Value> {
    let mut out = json!({});
    if a.s("platform") == "instagram" {
        let v = get(eng, &a.s("id"), &format!("{media}/insights"), &[("metric", "views,likes,comments,shares,saved,reach")]).await?;
        for m in v["data"].as_array().into_iter().flatten() { let n = m.s("name"); out[if n == "saved" { "saves" } else { n.as_str() }] = m["values"][0]["value"].clone(); }
    } else {
        let v = get(eng, &a.s("id"), media, &[("fields", "views,likes.summary(true).limit(0),comments.summary(true).limit(0)")]).await?;
        out = json!({"views": v.on("views"), "likes": v["likes"]["summary"].on("total_count"), "comments": v["comments"]["summary"].on("total_count")});
    }
    Ok(out)
}
pub fn ctx(a: &Value) -> Ctx { Ctx { brand: a.os("brand_id"), ..Default::default() } }

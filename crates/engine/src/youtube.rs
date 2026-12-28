//! YouTube Data and Analytics APIs.
use crate::{engine::Engine, error::{Error, Result}, jobs::JobCtx, oauth, util::*};
use serde_json::{json, Value};
use std::{path::Path, time::Duration};

async fn body(res: reqwest::Response) -> (u16, Value, String) {
    let st = res.status().as_u16();
    let t = res.text().await.unwrap_or_default();
    (st, serde_json::from_str(&t).unwrap_or(Value::Null), t)
}
fn fail(st: u16, v: &Value, raw: &str) -> Error {
    let reason = v["error"]["errors"][0].s("reason");
    let msg = v["error"].s("message");
    let e = match reason.as_str() {
        "quotaExceeded" | "dailyLimitExceeded" => Error::wait("quota", "YouTube's daily limit for your Google app has been reached.", 3 * 3600).hint("It resets at midnight Pacific Time. Clipflow continues by itself."),
        "uploadLimitExceeded" => Error::wait("quota", "This YouTube channel has reached its upload limit for today.", 6 * 3600),
        "rateLimitExceeded" | "userRateLimitExceeded" => Error::retry("rate_limited", "YouTube asked Clipflow to slow down.").after(120),
        "youtubeSignupRequired" => Error::permanent("no_channel", "This Google account has no YouTube channel.").hint("Create a channel on YouTube, then reconnect."),
        "accessNotConfigured" => Error::permanent("api_off", "The YouTube API isn't turned on in your Google project.").hint("Open Integrations and repeat the step “Turn on the YouTube API”."),
        "invalidTitle" => Error::permanent("invalid_title", "YouTube didn't accept the title.").hint("Edit the title and approve the video again."),
        "invalidDescription" => Error::permanent("invalid_description", "YouTube didn't accept the description.").hint("Edit the description and approve the video again."),
        "invalidPublishAt" => Error::permanent("invalid_time", "YouTube didn't accept the publishing time.").hint("Choose another time in the calendar."),
        "insufficientPermissions" => Error::permanent("permissions", "Clipflow doesn't have permission to publish to this channel.").hint("Reconnect the channel and tick every permission."),
        "videoNotFound" => Error::permanent("gone", "This video no longer exists on YouTube."),
        _ if st >= 500 || st == 408 => Error::retry("platform_down", "YouTube is having problems right now.").after(180),
        _ if st == 429 => Error::retry("rate_limited", "YouTube asked Clipflow to slow down.").after(300),
        _ => Error::permanent("platform", if msg.is_empty() { format!("YouTube answered with an error ({st}).") } else { format!("YouTube: {}", clip(&msg, 200)) }),
    };
    e.detail(format!("HTTP {st} {reason} {}", if msg.is_empty() { raw } else { &msg }))
}

pub async fn connect(eng: &Engine, cid: &str, secret: &str, code: &str, verifier: &str, redirect: &str, brand: Option<String>) -> Result<String> {
    let r = eng.http.post(&eng.cfg.endpoints.google_token).form(&[("client_id", cid), ("client_secret", secret), ("code", code), ("code_verifier", verifier), ("grant_type", "authorization_code"), ("redirect_uri", redirect)]).send().await?;
    let (st, v, _) = body(r).await;
    if st >= 300 {
        return Err(match v.s("error").as_str() {
            "invalid_client" => Error::permanent("app_wrong", "Google doesn't recognise your app details.").hint("Copy the client ID and secret again. The app type must be “Desktop app”."),
            _ => Error::permanent("sign_in", "Google didn't accept the sign-in.").hint("Try again. If it repeats, check the app details."),
        }.detail(v.s("error_description")));
    }
    let scope = v.s("scope");
    if !scope.contains("youtube.upload") && !scope.split(' ').any(|s| s.ends_with("/auth/youtube")) { return Err(Error::permanent("permissions", "The permission to upload videos wasn't ticked.").hint("Connect again and tick every box on Google's page.")); }
    let Some(refresh) = v.os("refresh_token") else { return Err(Error::permanent("sign_in", "Google didn't allow a lasting connection.").hint("Remove Clipflow at myaccount.google.com/permissions, then connect again.")) };
    let t = json!({"access": v.s("access_token"), "refresh": refresh, "expires": now() + v.n("expires_in") * 1000});
    let r = eng.http.get(format!("{}/youtube/v3/channels?part=snippet,contentDetails,statistics&mine=true", eng.cfg.endpoints.youtube)).bearer_auth(t.s("access")).send().await?;
    let (st, c, raw) = body(r).await;
    if st >= 300 { return Err(fail(st, &c, &raw)); }
    let ch = &c["items"][0];
    if ch.is_null() { return Err(Error::permanent("no_channel", "This Google account has no YouTube channel.").hint("Create a channel on YouTube, then connect again.")); }
    let name = ch["snippet"].s("title");
    oauth::upsert_account(eng, "youtube", &ch.s("id"), &name, &ch["snippet"].s("customUrl"), &ch["snippet"]["thumbnails"]["default"].s("url"),
        &json!({"uploads": ch["contentDetails"]["relatedPlaylists"].s("uploads"), "followers": ch["statistics"].on("subscriberCount")}), None, brand.as_deref(), &t)?;
    crate::analytics::queue_all(eng)?;
    Ok(format!("YouTube channel “{name}” connected"))
}

async fn access(eng: &Engine, acc: &str) -> Result<String> {
    let _g = eng.token_lock.lock().await;
    let mut t = oauth::tokens(eng, acc)?;
    if t.n("expires") > now() + 120_000 { return Ok(t.s("access")); }
    let (cid, sec) = oauth::app(eng, "google")?;
    let r = eng.http.post(&eng.cfg.endpoints.google_token).form(&[("client_id", cid), ("client_secret", sec), ("refresh_token", t.s("refresh")), ("grant_type", "refresh_token".into())]).timeout(Duration::from_secs(40)).send().await?;
    let (st, v, raw) = body(r).await;
    if st >= 500 { return Err(Error::retry("platform_down", "Google sign-in is having problems right now.").after(180)); }
    if st >= 300 {
        if v.s("error") == "invalid_grant" {
            return Err(oauth::mark_expired(eng, acc, "The YouTube connection has run out. If this happens every week, your Google app is still in “Testing”: publish it to production."));
        }
        return Err(Error::permanent("sign_in", "Google didn't renew the connection.").hint("Check the Google app details in Integrations.").detail(raw));
    }
    t["access"] = json!(v.s("access_token"));
    t["expires"] = json!(now() + v.n("expires_in") * 1000);
    oauth::save_tokens(eng, acc, &t)?;
    Ok(t.s("access"))
}
/// Sends a call, renewing the access token once if YouTube says it is stale.
async fn call(eng: &Engine, acc: &str, f: impl Fn(&reqwest::Client) -> reqwest::RequestBuilder) -> Result<Value> {
    for round in 0..2 {
        let tok = access(eng, acc).await?;
        let (st, v, raw) = body(f(&eng.http).bearer_auth(tok).timeout(Duration::from_secs(60)).send().await?).await;
        if st == 401 && round == 0 { let mut t = oauth::tokens(eng, acc)?; t["expires"] = json!(0); oauth::save_tokens(eng, acc, &t)?; continue; }
        if st == 401 { return Err(oauth::mark_expired(eng, acc, "YouTube no longer accepts this connection.")); }
        if st >= 300 { return Err(fail(st, &v, &raw)); }
        return Ok(v);
    }
    unreachable!()
}
fn api(eng: &Engine, p: &str) -> String { format!("{}/youtube/v3/{p}", eng.cfg.endpoints.youtube) }

pub struct Upload<'a> { pub account: &'a Value, pub title: String, pub description: String, pub tags: Vec<String>, pub privacy: String, pub publish_at: Option<i64>, pub file: &'a Path }
fn rfc(t: i64) -> String { chrono::DateTime::from_timestamp_millis(t).unwrap_or_default().to_rfc3339_opts(chrono::SecondsFormat::Secs, true) }

/// Starts an upload session. Nothing exists on YouTube until all bytes have arrived.
pub async fn begin_upload(eng: &Engine, u: &Upload<'_>) -> Result<String> {
    let size = std::fs::metadata(u.file)?.len();
    let mut status = json!({"privacyStatus": if u.publish_at.is_some() { "private" } else { u.privacy.as_str() }, "selfDeclaredMadeForKids": false});
    if let Some(t) = u.publish_at { status["publishAt"] = json!(rfc(t)); }
    let b = json!({"snippet": {"title": u.title, "description": u.description, "tags": u.tags, "categoryId": "22"}, "status": status});
    let acc = u.account.s("id");
    for round in 0..2 {
        let r = eng.http.post(format!("{}/upload/youtube/v3/videos?uploadType=resumable&part=snippet,status", eng.cfg.endpoints.youtube)).bearer_auth(access(eng, &acc).await?)
            .header("X-Upload-Content-Length", size).header("X-Upload-Content-Type", "video/mp4").timeout(Duration::from_secs(60)).json(&b).send().await?;
        let loc = r.headers().get("location").and_then(|v| v.to_str().ok()).map(String::from);
        let (st, v, raw) = body(r).await;
        if st == 401 && round == 0 { let mut t = oauth::tokens(eng, &acc)?; t["expires"] = json!(0); oauth::save_tokens(eng, &acc, &t)?; continue; }
        if st == 401 { return Err(oauth::mark_expired(eng, &acc, "YouTube no longer accepts this connection.")); }
        if st >= 300 { return Err(fail(st, &v, &raw)); }
        return loc.ok_or_else(|| Error::retry("platform", "YouTube didn't open an upload."));
    }
    unreachable!()
}
pub enum Session { At(u64), Done(Value), Gone }
pub async fn upload_state(eng: &Engine, acc: &str, url: &str, size: u64) -> Result<Session> {
    let r = eng.http.put(url).bearer_auth(access(eng, acc).await?).header("Content-Length", "0").header("Content-Range", format!("bytes */{size}")).timeout(Duration::from_secs(60)).send().await?;
    let range = r.headers().get("range").and_then(|v| v.to_str().ok()).and_then(|s| s.rsplit('-').next()).and_then(|s| s.parse::<u64>().ok());
    let (st, v, raw) = body(r).await;
    match st { 308 => Ok(Session::At(range.map(|r| r + 1).unwrap_or(0))), 200 | 201 => Ok(Session::Done(v)), 404 | 410 => Ok(Session::Gone), _ => Err(fail(st, &v, &raw)) }
}
/// Sends the file from `at`. `sent` is told after each accepted part.
pub async fn send_file(cx: &JobCtx, acc: &str, url: &str, file: &Path, mut at: u64, sent: impl Fn(u64)) -> Result<Value> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    const PART: usize = 8 * 1024 * 1024;
    let size = std::fs::metadata(file)?.len();
    let mut f = tokio::fs::File::open(file).await?;
    loop {
        cx.check()?;
        f.seek(std::io::SeekFrom::Start(at)).await?;
        let n = (size - at).min(PART as u64) as usize;
        let mut b = vec![0u8; n];
        f.read_exact(&mut b).await?;
        // Recorded before the last part is sent: from here on the video may exist even if no answer comes.
        if at + n as u64 == size { sent(size); }
        let r = cx.eng.http.put(url).bearer_auth(access(&cx.eng, acc).await?).header("Content-Range", format!("bytes {at}-{}/{size}", at + n as u64 - 1)).body(b).send().await?;
        let range = r.headers().get("range").and_then(|v| v.to_str().ok()).and_then(|s| s.rsplit('-').next()).and_then(|s| s.parse::<u64>().ok());
        let (st, v, raw) = body(r).await;
        match st {
            200 | 201 => return Ok(v),
            308 => { at = range.map(|r| r + 1).unwrap_or(at); if at < size { sent(at); } cx.progress(at as f64 / size as f64); }
            _ => return Err(fail(st, &v, &raw)),
        }
    }
}
/// Looks for an upload that finished without us hearing back.
pub async fn find_recent(eng: &Engine, a: &Value, title: &str, since: i64) -> Result<Option<String>> {
    let v = call(eng, &a.s("id"), |h| h.get(api(eng, "playlistItems")).query(&[("part", "snippet"), ("maxResults", "15"), ("playlistId", &a["meta"].s("uploads"))])).await?;
    Ok(v["items"].as_array().into_iter().flatten().find(|i| {
        let t = chrono::DateTime::parse_from_rfc3339(&i["snippet"].s("publishedAt")).map(|d| d.timestamp_millis()).unwrap_or(0);
        i["snippet"].s("title") == title && t >= since - 60_000
    }).map(|i| i["snippet"]["resourceId"].s("videoId")))
}
pub async fn set_thumbnail(eng: &Engine, acc: &str, vid: &str, file: &Path) -> Result<()> {
    let b = std::fs::read(file)?;
    if b.len() > 2_000_000 { return Err(Error::permanent("thumb", "The thumbnail is larger than YouTube's 2 MB limit.")); }
    call(eng, acc, |h| h.post(format!("{}/upload/youtube/v3/thumbnails/set?videoId={vid}&uploadType=media", eng.cfg.endpoints.youtube)).header("Content-Type", "image/jpeg").body(b.clone())).await.map(|_| ())
}
/// The video's real state on YouTube, or None if it isn't there.
pub async fn video(eng: &Engine, acc: &str, vid: &str) -> Result<Option<Value>> {
    let v = call(eng, acc, |h| h.get(api(eng, "videos")).query(&[("part", "status,statistics"), ("id", vid)])).await?;
    Ok(v["items"].as_array().and_then(|a| a.first().cloned()))
}
pub async fn set_status(eng: &Engine, acc: &str, vid: &str, privacy: &str, at: Option<i64>) -> Result<()> {
    let cur = video(eng, acc, vid).await?.ok_or_else(|| Error::permanent("gone", "This video no longer exists on YouTube."))?;
    // Unsent fields would fall back to defaults, so keep what is there.
    let mut s = json!({"privacyStatus": privacy, "embeddable": cur["status"].get("embeddable").cloned().unwrap_or(json!(true)), "publicStatsViewable": cur["status"].get("publicStatsViewable").cloned().unwrap_or(json!(true)), "license": cur["status"].os("license").unwrap_or("youtube".into()), "selfDeclaredMadeForKids": cur["status"].b("selfDeclaredMadeForKids")});
    if let Some(t) = at { s["publishAt"] = json!(rfc(t)); }
    let b = json!({"id": vid, "status": s});
    call(eng, acc, |h| h.put(api(eng, "videos?part=status")).json(&b)).await.map(|_| ())
}

pub async fn channel_stats(eng: &Engine, acc: &str) -> Result<Value> {
    let v = call(eng, acc, |h| h.get(api(eng, "channels")).query(&[("part", "statistics"), ("mine", "true")])).await?;
    let s = &v["items"][0]["statistics"];
    Ok(json!({"followers": if s.b("hiddenSubscriberCount") { Value::Null } else { json!(s.on("subscriberCount")) }, "views": s.on("viewCount")}))
}
pub async fn stats(eng: &Engine, acc: &str, ids: &[String]) -> Result<Vec<(String, Value)>> {
    let mut out = vec![];
    for c in ids.chunks(50) {
        let v = call(eng, acc, |h| h.get(api(eng, "videos")).query(&[("part", "statistics"), ("id", &c.join(","))])).await?;
        for i in v["items"].as_array().into_iter().flatten() {
            let s = &i["statistics"];
            out.push((i.s("id"), json!({"views": s.on("viewCount"), "likes": s.on("likeCount"), "comments": s.on("commentCount")})));
        }
        // Shares only exist in the separate analytics service, which lags by a day or two.
        let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
        let filt = format!("video=={}", c.join(","));
        let r = call(eng, acc, |h| h.get(format!("{}/v2/reports", eng.cfg.endpoints.youtube_analytics)).query(&[("ids", "channel==MINE"), ("startDate", "2005-01-01"), ("endDate", &today), ("metrics", "shares"), ("dimensions", "video"), ("filters", &filt)])).await;
        if let Ok(r) = r { for row in r["rows"].as_array().into_iter().flatten() { if let Some(e) = out.iter_mut().find(|e| Some(e.0.as_str()) == row[0].as_str()) { e.1["shares"] = row[1].clone(); } } }
    }
    Ok(out)
}

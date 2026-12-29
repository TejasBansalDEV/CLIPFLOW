//! Everything that leaves this PC goes through here. `gate` is the only way to get permission to publish,
//! and each attempt records what it did first, so a lost answer never leads to a second post.
use crate::{brands, captions, engine::{Ctx, Engine}, error::{Error, Kind, Result}, jobs::{self, JobCtx, NewJob}, meta, projects, util::*, youtube::{self, Session, Upload}};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub fn label(p: &str) -> &str { match p { "youtube" => "YouTube", "instagram" => "Instagram", "facebook" => "Facebook", x => x } }

/// The text under a post.
pub fn caption(v: &Value, platform: &str, project: &Value) -> String {
    let c = &v["copy"];
    let tags: Vec<String> = c["hashtags"].as_array().into_iter().flatten().filter_map(|t| t.as_str()).map(|t| format!("#{t}")).collect();
    let src = &project["source"];
    let credit = match (project.s("rights").as_str(), src.os("author")) { ("owned", _) | (_, None) => String::new(), (_, Some(a)) => format!("\n\nSource: {a}{}", if platform == "youtube" && src.s("url").starts_with("http") { format!(" {}", src.s("url")) } else { String::new() }) };
    let credit = credit + &crate::music::credit(&v["plan"]).map(|m| format!("\n\n{m}")).unwrap_or_default();
    match platform {
        "youtube" => format!("{}{credit}\n\n{}", c.s("description"), tags.iter().take(12).cloned().collect::<Vec<_>>().join(" ")).trim().chars().take(4900).collect(),
        _ => {
            let tail = format!("{credit}\n\n{}", tags.join(" "));
            let room = 2190usize.saturating_sub(tail.chars().count());
            format!("{}{tail}", clip(&format!("{}\n\n{}", c.s("title"), c.s("description")), room)).trim().into()
        }
    }
}

pub struct Pass { pub project: Value, pub version: Value, pub account: Value }

/// Every rule that must hold before anything is published. Returns what may be published, or why not.
pub fn gate(eng: &Engine, post: &Value) -> Result<Pass> {
    let no = |code: &str, m: &str, h: &str| Err(Error::permanent(code, m).hint(h));
    let project = projects::get(eng, &post.s("project_id"))?;
    let brand = brands::get(eng, &post.s("brand_id"))?;
    let version = projects::current(eng, &project)?;
    if brand.b("archived") { return no("brand_archived", "This brand is archived.", "Restore the brand to publish again."); }
    if !["approved", "scheduled", "published"].contains(&project.s("status").as_str()) { return no("not_approved", "This video isn't approved.", "Approve it in the Approval Centre."); }
    let Some(hash) = projects::content_hash(&version) else { return no("not_rendered", "This version has no finished video.", "Send it back to make it again.") };
    let last = eng.db.one("SELECT * FROM approvals WHERE project_id=?1 AND decision<>'rights_confirmed' ORDER BY created_at DESC, rowid DESC LIMIT 1", &[&project.s("id")])?.unwrap_or(Value::Null);
    if last.s("decision") != "approved" || last.s("content_hash") != hash { return no("not_approved", "The video changed after you approved it.", "Check the new version and approve it again."); }
    if projects::needs_rights(&project) { return no("rights", "The rights to this material haven't been confirmed.", "Open the video and confirm that you may publish it."); }
    if last.s("actor") != "owner" {
        if brand.s("mode") != "automatic" || !brand.b("auto_permission") { return no("not_approved", "Automatic Mode is off now, so this video needs your own approval.", "Approve it in the Approval Centre."); }
        if project["flags"].as_array().map(|f| !f.is_empty()).unwrap_or(false) { return no("rights", "This video was flagged, so it needs your own approval.", "Review it in the Approval Centre."); }
        if crate::schedule::same_day(eng, &brand, post.n("scheduled_at"), &project.s("id"))? >= brand.n("auto_daily_limit").max(1) {
            return no("daily_limit", "This would go over the daily limit you set for Automatic Mode.", "Move the post to another day, raise the limit, or approve it yourself.");
        }
    }
    let account = eng.db.one("SELECT * FROM accounts WHERE id=?1", &[&post.s("account_id")])?.ok_or_else(|| Error::permanent("no_account", "The account for this post is no longer connected.").hint("Connect it again in Integrations."))?;
    if account.s("brand_id") != brand.s("id") { return no("wrong_account", "This account now belongs to another brand.", "Assign the account to this brand, or cancel the post."); }
    if account.s("status") != "connected" { return Err(Error::permanent("account_expired", format!("{} has to be reconnected.", account.s("name"))).hint("Open Integrations and reconnect the account. Waiting posts continue afterwards.")); }
    if !version.os("video_path").map(|p| Path::new(&p).exists()).unwrap_or(false) { return no("file_missing", "The finished video file is missing.", "Send the video back to make it again."); }
    Ok(Pass { project, version, account })
}

fn load(eng: &Engine, id: &str) -> Result<Value> { eng.db.one("SELECT * FROM posts WHERE id=?1", &[&id])?.ok_or_else(|| Error::not_found("post")) }
fn set_session(eng: &Engine, id: &str, k: &str, v: Value) -> Result<()> { eng.db.run("UPDATE posts SET session_json=json_set(session_json,'$.'||?2,json(?3)),updated_at=?4 WHERE id=?1", &[&id, &k, &v.to_string(), &now()])?; Ok(()) }
fn set_status(eng: &Engine, id: &str, st: &str) -> Result<()> {
    eng.db.run("UPDATE posts SET status=?2,updated_at=?3 WHERE id=?1", &[&id, &st, &now()])?;
    eng.changed(&["posts"]);
    Ok(())
}
fn published(eng: &Engine, post: &Value, remote: &str, url: &str, at: Option<i64>) -> Result<()> {
    eng.db.run("UPDATE posts SET status='published',remote_id=?2,remote_url=?3,published_at=?4,last_error=NULL,last_hint=NULL,updated_at=?5 WHERE id=?1", &[&post.s("id"), &remote, &url, &at.unwrap_or(now()), &now()])?;
    let p = projects::get(eng, &post.s("project_id"))?;
    projects::sync_status(eng, &p.s("id"))?;
    eng.log("success", &Ctx { brand: post.os("brand_id"), project: p.os("id"), ..Default::default() }, &format!("Published on {}: {}", label(&post.s("platform")), p.s("title")), Some(url));
    eng.notify("success", &format!("Published on {}", label(&post.s("platform"))), &p.s("title"), "published");
    eng.changed(&["posts", "projects"]);
    Ok(())
}
/// The answer was lost and the platform can't tell us either. The owner decides from here.
fn unsure(eng: &Engine, post: &Value) -> Result<()> {
    let msg = format!("{} didn't confirm this post, so Clipflow doesn't know whether it is online.", label(&post.s("platform")));
    let hint = "Look at your profile, then tell Clipflow whether the video is there. It won't be posted again by itself.";
    eng.db.run("UPDATE posts SET status='needs_verification',last_error=?2,last_hint=?3,updated_at=?4 WHERE id=?1", &[&post.s("id"), &msg, &hint, &now()])?;
    eng.log("warning", &Ctx { brand: post.os("brand_id"), project: post.os("project_id"), ..Default::default() }, &msg, None);
    eng.notify("warning", "Please check a post", &msg, "published");
    eng.changed(&["posts"]);
    Ok(())
}
fn nap(eng: &Engine, secs: u64) -> tokio::time::Sleep { tokio::time::sleep(if eng.cfg.fast { Duration::from_millis(80) } else { Duration::from_secs(secs) }) }

pub async fn publish_job(cx: JobCtx) -> Result<()> {
    let eng = cx.eng.clone();
    let post = load(&eng, &cx.job.s("post_id"))?;
    if !["scheduled", "uploading", "publishing"].contains(&post.s("status").as_str()) { return Ok(()); }
    // Edited since it was queued: stay in the calendar and go out once it is approved again.
    if !post["session"].b("committing") && !["approved", "scheduled", "published"].contains(&projects::get(&eng, &post.s("project_id"))?.s("status").as_str()) { return Ok(()); }
    eng.db.run("UPDATE posts SET attempts=attempts+1 WHERE id=?1", &[&post.s("id")])?;
    // If an earlier attempt got as far as publishing, find out what happened before anything else.
    let r = if post["session"].b("committing") { settle(&cx, &post).await } else { attempt(&cx, &post).await };
    match r {
        Err(e) if e.kind == Kind::Unknown => {
            // Give the platform a moment, then ask it directly.
            for i in 0..4u64 {
                nap(&eng, 8 * (i + 1)).await;
                match settle(&cx, &load(&eng, &post.s("id"))?).await { Ok(()) => return Ok(()), Err(e) if e.kind == Kind::Cancelled => return Err(e), Err(e) if e.code == "retry_publish" => return Err(e), Err(_) => continue }
            }
            unsure(&eng, &post)
        }
        Err(e) => {
            if e.code == "permissions" && post.s("platform") != "youtube" { meta::refused(&eng, &post.s("account_id"), "publish")?; }
            if e.kind != Kind::Cancelled {
                eng.db.run("UPDATE posts SET last_error=?2,last_hint=?3,updated_at=?4 WHERE id=?1", &[&post.s("id"), &e.message, &e.hint, &now()])?;
                // Waiting or retrying work goes back to "scheduled" so it can still be moved or cancelled.
                eng.db.run("UPDATE posts SET status='scheduled' WHERE id=?1 AND status='uploading'", &[&post.s("id")])?;
            }
            Err(e)
        }
        ok => ok,
    }
}

async fn attempt(cx: &JobCtx, post: &Value) -> Result<()> {
    let eng = &cx.eng;
    let id = post.s("id");
    cx.stage("check", "Checking approval and rights")?;
    let pass = gate(eng, post)?;
    let file = PathBuf::from(pass.version.s("video_path"));
    if sha_file(&file).await? != pass.version.s("video_hash") { return Err(Error::permanent("file_changed", "The video file is different from the one you approved.").hint("Send the video back to make it again.")); }
    // An upload made from older content must not be continued.
    let hash = pass.version.s("content_hash");
    if post["session"].os("hash").map(|h| h != hash).unwrap_or(false) { eng.db.run("UPDATE posts SET session_json='{}',remote_id=NULL WHERE id=?1", &[&id])?; }
    set_session(eng, &id, "hash", json!(hash))?;
    set_status(eng, &id, "uploading")?;
    let post = load(eng, &id)?;
    match post.s("platform").as_str() {
        "youtube" => to_youtube(cx, &post, &pass, &file).await,
        "instagram" => to_instagram(cx, &post, &pass, &file).await,
        "facebook" => to_facebook(cx, &post, &pass, &file).await,
        p => Err(Error::permanent("platform", format!("Publishing to {p} isn't supported."))),
    }
}

fn yt_url(id: &str) -> String { format!("https://www.youtube.com/watch?v={id}") }
/// Leaves room for YouTube's processing; anything sooner is simply published.
fn future(post: &Value) -> Option<i64> { (post.s("visibility") == "public" && post.n("scheduled_at") > now() + 15 * 60_000).then(|| post.n("scheduled_at")) }

async fn to_youtube(cx: &JobCtx, post: &Value, pass: &Pass, file: &Path) -> Result<()> {
    let eng = &cx.eng;
    let (id, acc) = (post.s("id"), pass.account.s("id"));
    let copy = &pass.version["copy"];
    let size = std::fs::metadata(file)?.len();
    let title = clip(&copy.s("title"), 100);
    let up = Upload {
        account: &pass.account, title: title.clone(), description: caption(&pass.version, "youtube", &pass.project),
        tags: copy["hashtags"].as_array().into_iter().flatten().filter_map(|t| t.as_str().map(String::from)).collect(),
        privacy: post.s("visibility"), publish_at: future(post), file,
    };
    let mut vid = post.os("remote_id");
    if vid.is_none() {
        cx.stage("upload", "Uploading to YouTube")?;
        let s = &post["session"];
        let mut at = 0;
        let mut url = s.os("url");
        // A session carries its publish time. If the post was moved since, start a fresh one, unless all bytes were already sent.
        if s.on("sent").unwrap_or(0) < size as i64 && s.on("publish_at") != up.publish_at { url = None; }
        if let Some(u) = &url {
            match youtube::upload_state(eng, &acc, u, size).await? {
                Session::At(n) => at = n,
                Session::Done(v) => vid = v.os("id"),
                Session::Gone => {
                    if s.on("sent").unwrap_or(0) >= size as i64 {
                        match youtube::find_recent(eng, &pass.account, &title, s.n("started")).await? { Some(v) => vid = Some(v), None => return Err(Error::unknown("no_answer", "YouTube didn't confirm the upload.")) }
                    } else { url = None; }
                }
            }
        }
        if vid.is_none() {
            let u = match url { Some(u) => u, None => {
                let u = youtube::begin_upload(eng, &up).await?;
                for (k, v) in [("url", json!(u)), ("started", json!(now())), ("sent", json!(0)), ("publish_at", json!(up.publish_at)), ("size", json!(size))] { set_session(eng, &id, k, v)?; }
                at = 0;
                u
            } };
            let e2 = eng.clone();
            let i2 = id.clone();
            let v = youtube::send_file(cx, &acc, &u, file, at, move |n| { let _ = set_session(&e2, &i2, "sent", json!(n)); }).await?;
            vid = v.os("id");
        }
    }
    let vid = vid.ok_or_else(|| Error::unknown("no_answer", "YouTube didn't confirm the upload."))?;
    eng.db.run("UPDATE posts SET remote_id=?2,remote_url=?3 WHERE id=?1", &[&id, &vid, &yt_url(&vid)])?;
    if let Some(t) = pass.version.os("thumb_path") {
        if let Err(e) = youtube::set_thumbnail(eng, &acc, &vid, Path::new(&t)).await { cx.warn("YouTube kept its own thumbnail. Custom thumbnails need a verified phone number, and Shorts may ignore them.", Some(&e.message)); }
    }
    settle_youtube(eng, &load(eng, &id)?, &pass.account).await
}
/// Reads the video's real state back from YouTube. Never assumes.
async fn settle_youtube(eng: &Engine, post: &Value, acc: &Value) -> Result<()> {
    let (id, vid) = (post.s("id"), post.s("remote_id"));
    let Some(v) = youtube::video(eng, &acc.s("id"), &vid).await? else {
        if now() - post["session"].n("started") < 3_600_000 { return Err(Error::retry("not_listed", "YouTube doesn't list the new video yet.").after(60)); }
        eng.db.run("UPDATE posts SET remote_id=NULL,remote_url=NULL,session_json='{}' WHERE id=?1", &[&id])?;
        return Err(Error::permanent("gone", "This video isn't on YouTube any more.").hint("It may have been removed on YouTube."));
    };
    let st = &v["status"];
    if ["rejected", "failed"].contains(&st.s("uploadStatus").as_str()) { eng.db.run("UPDATE posts SET remote_id=NULL,session_json='{}' WHERE id=?1", &[&id])?; }
    match st.s("uploadStatus").as_str() {
        "rejected" => return Err(Error::permanent("rejected", format!("YouTube rejected the video ({}).", st.os("rejectionReason").unwrap_or("no reason given".into()))).hint("Open YouTube Studio for details.")),
        "failed" => return Err(Error::permanent("processing", format!("YouTube couldn't process the video ({}).", st.os("failureReason").unwrap_or("no reason given".into())))),
        _ => {}
    }
    let (privacy, want) = (st.s("privacyStatus"), post.s("visibility"));
    if privacy == "public" || privacy == want { return published(eng, post, &vid, &yt_url(&vid), Some(post.n("scheduled_at").min(now()).max(post.n("created_at")))); }
    if let Some(t) = st.os("publishAt").and_then(|t| chrono::DateTime::parse_from_rfc3339(&t).ok()).map(|t| t.timestamp_millis()) {
        if t > now() - 15 * 60_000 {
            if post.s("status") != "platform_scheduled" {
                eng.db.run("UPDATE posts SET status='platform_scheduled',last_error=NULL,last_hint=NULL,updated_at=?2 WHERE id=?1", &[&id, &now()])?;
                eng.log("success", &Ctx { brand: post.os("brand_id"), project: post.os("project_id"), ..Default::default() }, "Uploaded to YouTube. It goes public at its time even if this PC is off.", Some(&yt_url(&vid)));
                projects::sync_status(eng, &post.s("project_id"))?;
                eng.changed(&["posts", "projects"]);
            }
            return Ok(());
        }
    }
    let msg = "The video is on YouTube, but YouTube is keeping it private.";
    let hint = "Google can lock uploads from apps it hasn't reviewed. Make it public in YouTube Studio, or request the review explained in Integrations.";
    if post.s("status") != "locked" {
        eng.db.run("UPDATE posts SET status='locked',last_error=?2,last_hint=?3,updated_at=?4 WHERE id=?1", &[&id, &msg, &hint, &now()])?;
        eng.log("warning", &Ctx { brand: post.os("brand_id"), project: post.os("project_id"), ..Default::default() }, msg, Some(&yt_url(&vid)));
        eng.notify("warning", "YouTube kept a video private", hint, "published");
        eng.changed(&["posts"]);
    }
    Ok(())
}

async fn to_instagram(cx: &JobCtx, post: &Value, pass: &Pass, file: &Path) -> Result<()> {
    let eng = &cx.eng;
    let id = post.s("id");
    let a = &pass.account;
    let text = caption(&pass.version, "instagram", &pass.project);
    meta::quota(eng, a).await?;
    let mut c = post["session"].os("container");
    // Uploads that were never published expire after a day.
    if now() - post["session"].n("started") > 23 * 3_600_000 { c = None; }
    if let Some(x) = &c { if ["ERROR", "EXPIRED"].contains(&meta::ig_state(eng, a, x).await.map(|s| s.s("status_code")).unwrap_or("ERROR".into()).as_str()) { c = None; } }
    let c = match c { Some(c) => c, None => {
        let cuts = captions::cuts(&pass.version["plan"]);
        let ms = captions::to_output(&cuts, pass.version["plan"].f("thumb_at")).unwrap_or(1.0) * 1000.0;
        let song = pass.version["plan"]["music"]["instagram"].os("audio_id").filter(|_| !post["session"].b("no_song"));
        let c = match meta::ig_container(eng, a, &text, ms as i64, song.as_deref()).await {
            // The song in the file is there for exactly this case.
            Err(e) if song.is_some() && e.kind == crate::error::Kind::Permanent && ["platform", "permissions", "format"].contains(&e.code.as_str()) => {
                cx.warn("Instagram didn't accept its own song, so the one in the video is used.", Some(&e.message));
                set_session(eng, &id, "no_song", json!(true))?;
                meta::ig_container(eng, a, &text, ms as i64, None).await?
            }
            r => r?,
        };
        set_session(eng, &id, "song", json!(song.is_some()))?;
        set_session(eng, &id, "container", json!(c))?;
        set_session(eng, &id, "started", json!(now()))?;
        c
    } };
    cx.stage("upload", "Uploading to Instagram")?;
    meta::ig_upload(cx, a, &c, file).await?;
    cx.stage("processing", "Instagram is preparing the video")?;
    for i in 0..40 {
        cx.check()?;
        let s = meta::ig_state(eng, a, &c).await?;
        match s.s("status_code").as_str() {
            "FINISHED" => break,
            "ERROR" | "EXPIRED" => { set_session(eng, &id, "container", Value::Null)?; if s.s("status_code") == "ERROR" && pass.version["plan"]["music"]["instagram"].is_object() { set_session(eng, &id, "no_song", json!(true))?; } return Err(Error::retry("processing", "Instagram couldn't process the video.").after(300).detail(s.s("status"))); }
            _ if i == 39 => return Err(Error::wait("processing", "Instagram is still preparing the video.", 60)),
            _ => nap(eng, 8).await,
        }
    }
    // Ask for permission once more: the owner may have changed something during the upload.
    gate(eng, &load(eng, &id)?)?;
    cx.stage("publish", "Publishing on Instagram")?;
    set_session(eng, &id, "caption", json!(text))?;
    set_session(eng, &id, "committing", json!(true))?;
    set_status(eng, &id, "publishing")?;
    match meta::ig_publish(eng, a, &c).await {
        Ok(m) => { let url = meta::permalink(eng, a, &m).await.unwrap_or_default(); published(eng, post, &m, &url, None) }
        Err(e) => Err(commit_error(eng, &id, e)?),
    }
}
/// A clear refusal means nothing was posted. Anything vaguer has to be looked up first.
fn commit_error(eng: &Engine, id: &str, e: Error) -> Result<Error> {
    if ["network", "platform_down", "no_answer", "bad_data"].contains(&e.code.as_str()) {
        let mut u = Error::unknown("no_answer", e.message);
        u.detail = e.detail;
        return Ok(u);
    }
    set_session(eng, id, "committing", Value::Null)?;
    set_status(eng, id, "uploading")?;
    Ok(e)
}

async fn to_facebook(cx: &JobCtx, post: &Value, pass: &Pass, file: &Path) -> Result<()> {
    let eng = &cx.eng;
    let id = post.s("id");
    let a = &pass.account;
    let vid = match post["session"].os("container") { Some(v) => v, None => {
        let v = meta::fb_start(eng, a).await?;
        set_session(eng, &id, "container", json!(v))?;
        set_session(eng, &id, "started", json!(now()))?;
        v
    } };
    cx.stage("upload", "Uploading to Facebook")?;
    meta::fb_upload(cx, a, &vid, file).await?;
    gate(eng, &load(eng, &id)?)?;
    cx.stage("publish", "Handing the reel to Facebook")?;
    let at = future(post);
    set_session(eng, &id, "publish_at", json!(at))?;
    set_session(eng, &id, "committing", json!(true))?;
    set_status(eng, &id, "publishing")?;
    let c = &pass.version["copy"];
    match meta::fb_finish(eng, a, &vid, &c.s("title"), &caption(&pass.version, "facebook", &pass.project), at).await {
        Ok(()) => fb_done(eng, post, &vid, at),
        Err(e) => Err(commit_error(eng, &id, e)?),
    }
}
fn fb_done(eng: &Engine, post: &Value, vid: &str, at: Option<i64>) -> Result<()> {
    let url = format!("https://www.facebook.com/reel/{vid}");
    match at {
        Some(_) => {
            eng.db.run("UPDATE posts SET status='platform_scheduled',remote_id=?2,remote_url=?3,last_error=NULL,last_hint=NULL,updated_at=?4 WHERE id=?1", &[&post.s("id"), &vid, &url, &now()])?;
            eng.log("success", &Ctx { brand: post.os("brand_id"), project: post.os("project_id"), ..Default::default() }, "Handed to Facebook. It goes out at its time even if this PC is off.", None);
            projects::sync_status(eng, &post.s("project_id"))?;
            eng.changed(&["posts", "projects"]);
            Ok(())
        }
        None => published(eng, post, vid, &url, None),
    }
}

/// Finds out from the platform whether a post with a lost answer went through.
async fn settle(cx: &JobCtx, post: &Value) -> Result<()> {
    let eng = &cx.eng;
    let id = post.s("id");
    let a = eng.db.one("SELECT * FROM accounts WHERE id=?1", &[&post.s("account_id")])?.ok_or_else(|| Error::permanent("no_account", "The account for this post is no longer connected."))?;
    let s = &post["session"];
    let again = |m: &str| { set_session(eng, &id, "committing", Value::Null)?; set_status(eng, &id, "scheduled")?; Err(Error::retry("retry_publish", m.to_string()).after(20)) };
    cx.stage("verify", &format!("Asking {} whether the post went through", label(&post.s("platform"))))?;
    match post.s("platform").as_str() {
        "youtube" => {
            if post.os("remote_id").is_some() { return settle_youtube(eng, post, &a).await; }
            let title = projects::current(eng, &projects::get(eng, &post.s("project_id"))?)?["copy"].s("title");
            match youtube::find_recent(eng, &a, &clip(&title, 100), s.n("started")).await? {
                Some(v) => { eng.db.run("UPDATE posts SET remote_id=?2,remote_url=?3 WHERE id=?1", &[&id, &v, &yt_url(&v)])?; settle_youtube(eng, &load(eng, &id)?, &a).await }
                None => Err(Error::unknown("no_answer", "YouTube doesn't show the video yet.")),
            }
        }
        "instagram" => {
            if let Some((m, url)) = meta::ig_find(eng, &a, &s.s("caption"), s.n("started")).await? { return published(eng, post, &m, &url, None); }
            match meta::ig_state(eng, &a, &s.s("container")).await?.s("status_code").as_str() {
                // The upload still waits to be published, so the request never took effect. The same upload can't be posted twice.
                "FINISHED" => again("Instagram never received the request. Trying again."),
                "ERROR" | "EXPIRED" => { set_session(eng, &id, "container", Value::Null)?; again("The upload expired before it was published. Uploading again.") }
                _ => Err(Error::unknown("no_answer", "Instagram hasn't confirmed the post yet.")),
            }
        }
        _ => {
            let st = meta::fb_state(eng, &a, &s.s("container")).await?;
            let p = &st["publishing_phase"];
            match p.s("status").as_str() {
                "complete" | "scheduled" => fb_done(eng, post, &s.s("container"), s.on("publish_at").filter(|t| *t > now() && p.s("publish_status") != "published")),
                "not_started" => again("Facebook never received the request. Trying again."),
                _ => Err(Error::unknown("no_answer", "Facebook hasn't confirmed the post yet.")),
            }
        }
    }
}

// ---------- after the fact ----------

pub fn queue_verify(eng: &Engine, p: &Value) -> Result<()> {
    jobs::enqueue(eng, NewJob { kind: "verify", title: format!("Check a post on {}", label(&p.s("platform"))), brand: p.os("brand_id"), project: p.os("project_id"), post: p.os("id"), dedupe: Some(format!("verify:{}", p.s("id"))), max_attempts: 5, ..Default::default() })?;
    Ok(())
}
pub async fn verify_job(cx: JobCtx) -> Result<()> {
    let eng = &cx.eng;
    let post = load(eng, &cx.job.s("post_id"))?;
    if !["platform_scheduled", "needs_verification", "locked"].contains(&post.s("status").as_str()) { return Ok(()); }
    if post.s("status") == "needs_verification" {
        // The owner asked to look again. Still nothing certain means it stays with the owner.
        return match settle(&cx, &post).await { Err(e) if e.kind == Kind::Unknown => { set_status(eng, &post.s("id"), "needs_verification")?; cx.note("Still no confirmation from the platform."); Ok(()) } Err(e) if e.code == "retry_publish" => { crate::schedule::tick_posts(eng) } r => r };
    }
    let a = eng.db.one("SELECT * FROM accounts WHERE id=?1", &[&post.s("account_id")])?.ok_or_else(|| Error::permanent("no_account", "The account for this post is no longer connected."))?;
    cx.stage("verify", &format!("Checking the post on {}", label(&post.s("platform"))))?;
    let r = if post.s("platform") == "youtube" { settle_youtube(eng, &post, &a).await } else {
        let st = meta::fb_state(eng, &a, &post.s("remote_id")).await?;
        match st["publishing_phase"].s("publish_status").as_str() {
            "published" => published(eng, &post, &post.s("remote_id"), &post.s("remote_url"), Some(post.n("scheduled_at"))),
            _ if post.n("scheduled_at") < now() - 3_600_000 => Err(Error::permanent("not_published", "Facebook didn't publish this reel at its time.").hint("Open Meta Business Suite for details.")),
            _ => Ok(()),
        }
    };
    if let Err(e) = &r { if e.kind == Kind::Permanent && e.code != "account_expired" {
        eng.db.run("UPDATE posts SET status='failed',last_error=?2,last_hint=?3,updated_at=?4 WHERE id=?1", &[&post.s("id"), &e.message, &e.hint, &now()])?;
        projects::sync_status(eng, &post.s("project_id"))?;
    } }
    r
}
/// The owner looked and tells us what is really there.
pub fn resolve(eng: &Engine, id: &str, online: bool, url: &str) -> Result<()> {
    let p = load(eng, id)?;
    if !["needs_verification", "locked"].contains(&p.s("status").as_str()) { return Err(Error::invalid("This post doesn't need checking.")); }
    if online { return published(eng, &p, &p.s("remote_id"), if url.is_empty() { p.s("remote_url") } else { url.to_string() }.as_str(), None); }
    eng.db.run("UPDATE posts SET status='failed',session_json='{}',remote_id=NULL,remote_url=NULL,last_error='You confirmed this post is not online.',last_hint='Choose a new time to publish it again.',updated_at=?2 WHERE id=?1", &[&id, &now()])?;
    projects::sync_status(eng, &p.s("project_id"))?;
    eng.changed(&["posts", "projects"]);
    Ok(())
}
/// Moves or withdraws something already waiting on a platform.
pub fn queue_remote(eng: &Engine, p: &Value, payload: Value) -> Result<()> {
    let t = if payload.s("action") == "move" { "Move a post" } else { "Withdraw a post" };
    jobs::enqueue(eng, NewJob { kind: "remote", title: format!("{t} on {}", label(&p.s("platform"))), brand: p.os("brand_id"), project: p.os("project_id"), post: p.os("id"), dedupe: Some(format!("remote:{}", p.s("id"))), payload, priority: 40, ..Default::default() })?;
    Ok(())
}
pub async fn remote_job(cx: JobCtx) -> Result<()> {
    let eng = &cx.eng;
    let p = load(eng, &cx.job.s("post_id"))?;
    let a = eng.db.one("SELECT * FROM accounts WHERE id=?1", &[&p.s("account_id")])?.ok_or_else(|| Error::permanent("no_account", "The account for this post is no longer connected."))?;
    let (yt, vid, acc) = (p.s("platform") == "youtube", p.s("remote_id"), a.s("id"));
    let pl = cx.job["payload"].clone();
    if pl.s("action") == "move" {
        let t = pl.n("at");
        cx.stage("move", "Changing the time on the platform")?;
        let at = t.max(now() + 60_000);
        if yt { youtube::set_status(eng, &acc, &vid, "private", Some(at)).await?; } else { meta::fb_move(eng, &a, &vid, t.max(now() + 11 * 60_000)).await?; }
        eng.db.run("UPDATE posts SET scheduled_at=?2,status='platform_scheduled',last_error=NULL,last_hint=NULL,updated_at=?3 WHERE id=?1", &[&p.s("id"), &t, &now()])?;
        eng.db.run("UPDATE jobs SET state='dismissed' WHERE post_id=?1 AND state='failed'", &[&p.s("id")])?;
    } else {
        cx.stage("withdraw", "Taking the post back from the platform")?;
        if yt {
            match youtube::video(eng, &acc, &vid).await? {
                None => {}
                Some(v) if v["status"].s("privacyStatus") == "public" => { settle_youtube(eng, &p, &a).await?; return Err(Error::permanent("already_public", "This video is already public, so it can't be withdrawn.").hint("Remove it in YouTube Studio if you don't want it online.")); }
                // It stays in YouTube Studio as a private video. Clipflow never deletes from a channel.
                Some(_) => youtube::set_status(eng, &acc, &vid, "private", None).await?,
            }
        } else { meta::fb_delete(eng, &a, &vid).await?; }
        eng.db.run("UPDATE posts SET status='cancelled',updated_at=?2 WHERE id=?1", &[&p.s("id"), &now()])?;
        if yt { cx.note("Withdrawn. The upload stays in YouTube Studio as a private video."); }
        projects::sync_status(eng, &p.s("project_id"))?;
    }
    eng.changed(&["posts", "projects"]);
    Ok(())
}

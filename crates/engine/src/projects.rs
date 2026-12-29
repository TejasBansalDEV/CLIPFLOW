//! The content library: every video with its source, versions, approvals and publishing results.
use crate::{brands, captions, engine::{Ctx, Engine}, error::{Error, Result}, jobs::{self, NewJob}, sources::rights_clear, util::*};
use serde_json::{json, Value};

pub fn get(eng: &Engine, id: &str) -> Result<Value> { eng.db.one("SELECT * FROM projects WHERE id=?1", &[&id])?.ok_or_else(|| Error::not_found("video")) }
pub fn current(eng: &Engine, p: &Value) -> Result<Value> { Ok(eng.db.one("SELECT * FROM versions WHERE id=?1", &[&p.s("current_version_id")])?.unwrap_or(Value::Null)) }

pub fn create(eng: &Engine, it: &Value, clip_: &Value, meta: &Value) -> Result<String> {
    let id = id();
    let mut flags = vec![];
    if !rights_clear(&it.s("rights")) { flags.push("rights"); }
    // Text posts are written in the owner's own words and carry no footage or music.
    let text = meta.b("text");
    if text { flags.clear(); }
    if !text && !meta.b("speech") { flags.push("music"); }
    let source = json!({"title": it.s("title"), "url": it.s("url"), "author": it.s("author"), "published_at": it["published_at"], "kind": it.s("kind"), "why": clip_.s("why"), "description": it.s("description"), "angle": it.s("angle"), "meta": it["meta"], "item_id": it.s("id")});
    eng.db.run("INSERT INTO projects(id,brand_id,item_id,title,rights,rights_note,flags_json,source_json,clip_start,clip_end,meta_json,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?12)",
        &[&id, &it.s("brand_id"), &it.os("id"), &clip(&clip_.os("title").unwrap_or(it.s("title")), 120), &it.os("rights").unwrap_or("unknown".into()), &it.s("rights_note"), &json!(flags).to_string(), &source.to_string(), &clip_.f("start"), &clip_.f("end"), &meta.to_string(), &now()])?;
    eng.changed(&["projects"]);
    Ok(id)
}
/// The item behind a video, or its stored copy if the item was deleted.
pub fn item_like(eng: &Engine, p: &Value) -> Result<Value> {
    if let Some(i) = eng.db.one("SELECT * FROM items WHERE id=?1", &[&p.s("item_id")])? { return Ok(i); }
    let mut s = p["source"].clone();
    s["id"] = json!(s.os("item_id").unwrap_or(p.s("id")));
    s["brand_id"] = p["brand_id"].clone();
    Ok(s)
}

pub fn set_status(eng: &Engine, id: &str, st: &str) -> Result<()> {
    eng.db.run("UPDATE projects SET status=?2,updated_at=?3 WHERE id=?1", &[&id, &st, &now()])?;
    eng.changed(&["projects"]);
    Ok(())
}
/// Derives scheduled/published from the posts. Leaves review states alone.
pub fn sync_status(eng: &Engine, id: &str) -> Result<()> {
    let p = get(eng, id)?;
    if !["approved", "scheduled", "published"].contains(&p.s("status").as_str()) { return Ok(()); }
    let posts = eng.db.all("SELECT status FROM posts WHERE project_id=?1 AND status<>'cancelled'", &[&id])?;
    let st = if posts.is_empty() { "approved" } else if posts.iter().all(|x| x.s("status") == "published") { "published" } else { "scheduled" };
    if p.s("status") != st { set_status(eng, id, st)?; }
    Ok(())
}

pub fn queue_produce(eng: &Engine, id: &str, payload: Value, priority: i64) -> Result<String> {
    let p = get(eng, id)?;
    jobs::enqueue(eng, NewJob { kind: "produce", title: format!("Make “{}”", clip(&p.s("title"), 60)), brand: p.os("brand_id"), project: Some(id.into()), dedupe: Some(format!("make:{id}")), payload, priority, ..Default::default() })
}
pub fn queue_render(eng: &Engine, id: &str) -> Result<String> {
    let p = get(eng, id)?;
    // The running job (if any) picks up the newest version itself.
    jobs::enqueue(eng, NewJob { kind: "render", title: format!("Render “{}”", clip(&p.s("title"), 60)), brand: p.os("brand_id"), project: Some(id.into()), dedupe: Some(format!("render:{id}:{}", p.s("current_version_id"))), priority: 5, ..Default::default() })
}

pub fn clean_copy(c: &Value) -> Value {
    let mut tags: Vec<String> = vec![];
    for t in c["hashtags"].as_array().into_iter().flatten().filter_map(|t| t.as_str()) {
        for t in t.split([' ', ',', '#']) {
            let t: String = t.chars().filter(|c| c.is_alphanumeric() || *c == '_').collect();
            if !t.is_empty() && !tags.iter().any(|x| x.to_lowercase() == t.to_lowercase()) { tags.push(t); }
        }
    }
    tags.truncate(15);
    json!({"title": clip(c.s("title").trim(), 95), "description": c.s("description").trim(), "hashtags": tags})
}

/// Fingerprint of exactly what would be published. Approval is tied to this value.
pub fn content_hash(v: &Value) -> Option<String> {
    let vh = v.os("video_hash")?;
    let c = &v["copy"];
    let mut l = json!([vh, c.s("title"), c.s("description"), c["hashtags"]]);
    if let Some(s) = v["plan"]["music"]["instagram"].os("audio_id") { l.as_array_mut().unwrap().push(json!(s)); }
    Some(sha(l.to_string().as_bytes()))
}
pub fn rehash(eng: &Engine, vid: &str) -> Result<()> {
    let v = eng.db.one("SELECT * FROM versions WHERE id=?1", &[&vid])?.ok_or_else(|| Error::not_found("version"))?;
    eng.db.run("UPDATE versions SET content_hash=?2 WHERE id=?1", &[&vid, &content_hash(&v)])?;
    Ok(())
}

/// Adds a version and makes it current. `same_video` carries over the rendered files.
#[allow(clippy::too_many_arguments)]
pub fn add_version(eng: &Engine, pid: &str, change: &str, actor: &str, plan: &Value, caps: &Value, copy: &Value, used: &Value, same_video: Option<&Value>) -> Result<String> {
    let vid = id();
    let s = same_video.cloned().unwrap_or(Value::Null);
    eng.db.tx(|c| {
        c.execute("INSERT INTO versions(id,project_id,number,change,actor,plan_json,captions_json,copy_json,ai_json,video_path,thumb_path,srt_path,duration_s,width,height,profile,video_hash,created_at)
            VALUES(?1,?2,(SELECT coalesce(max(number),0)+1 FROM versions WHERE project_id=?2),?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
            rusqlite::params![vid, pid, change, actor, plan.to_string(), caps.to_string(), copy.to_string(), used.to_string(), s.os("video_path"), s.os("thumb_path"), s.os("srt_path"), s.of("duration_s"), s.on("width"), s.on("height"), s.os("profile"), s.os("video_hash"), now()])?;
        c.execute("UPDATE projects SET current_version_id=?2,updated_at=?3 WHERE id=?1", rusqlite::params![pid, vid, now()])?;
        Ok(())
    })?;
    rehash(eng, &vid)?;
    if let Some(t) = copy.os("title") { eng.db.run("UPDATE projects SET title=?2 WHERE id=?1", &[&pid, &t])?; }
    eng.changed(&["projects"]);
    Ok(vid)
}

fn no_live_posts(eng: &Engine, pid: &str) -> Result<()> {
    let r = eng.db.one("SELECT status,platform FROM posts WHERE project_id=?1 AND status IN ('uploading','publishing','platform_scheduled','needs_verification','published') LIMIT 1", &[&pid])?;
    match r.map(|x| x.s("status")).as_deref() {
        Some("published") => Err(Error::invalid("This video is already published, so it can't be changed. Duplicate it to make a new version.")),
        Some("platform_scheduled") => Err(Error::invalid("This video is already waiting on the platform. Withdraw the post in the calendar first, then edit it.")),
        Some(_) => Err(Error::invalid("This video is being published right now.")),
        None => Ok(()),
    }
}
/// Any change cancels an earlier approval. Scheduled posts stay in the calendar but can't go out.
fn unapprove(eng: &Engine, p: &Value) -> Result<()> {
    if ["approved", "scheduled"].contains(&p.s("status").as_str()) {
        eng.log("warning", &Ctx { brand: p.os("brand_id"), project: p.os("id"), ..Default::default() }, "The video changed, so it needs your approval again before it can be published.", None);
    }
    Ok(())
}

pub fn edit_copy(eng: &Engine, p: &Value) -> Result<()> {
    let id = p.need("id", "A video")?;
    let pr = get(eng, &id)?;
    no_live_posts(eng, &id)?;
    let cur = current(eng, &pr)?;
    if cur.is_null() { return Err(Error::invalid("This video isn't ready to edit yet.")); }
    let title = p.need("title", "A title")?;
    if title.chars().count() > 100 { return Err(Error::invalid("Titles can have up to 100 characters.")); }
    if p.s("description").chars().count() > 1800 { return Err(Error::invalid("Descriptions can have up to 1,800 characters.")); }
    if p.s("title").contains(['<', '>']) || p.s("description").contains(['<', '>']) { return Err(Error::invalid("YouTube doesn't allow < or > in titles and descriptions.")); }
    let copy = clean_copy(&json!({"title": title, "description": p.s("description"), "hashtags": p["hashtags"]}));
    let mut old = cur["copy"].clone();
    if let Some(o) = old.as_object_mut() { o.retain(|k, _| ["title", "description", "hashtags"].contains(&k.as_str())); }
    if copy == old { return Ok(()); }
    let what: Vec<&str> = [("title", "title"), ("description", "description"), ("hashtags", "hashtags")].iter().filter(|(k, _)| copy[*k] != old[*k]).map(|x| x.1).collect();
    unapprove(eng, &pr)?;
    add_version(eng, &id, &format!("Edited {}", what.join(", ")), "owner", &cur["plan"], &cur["captions"], &copy, &cur["ai"], Some(&cur))?;
    if ["approved", "scheduled", "rejected"].contains(&pr.s("status").as_str()) { set_status(eng, &id, "review")?; }
    Ok(())
}

/// Saves another choice of music. `render` is false if only the song on Instagram changes.
pub fn edit_music(eng: &Engine, pr: &Value, cur: &Value, music: Value, render: bool) -> Result<()> {
    let id = pr.s("id");
    no_live_posts(eng, &id)?;
    if pr.s("status") == "processing" { return Err(Error::invalid("This video is still being made.")); }
    let mut plan = cur["plan"].clone();
    if plan["music"] == music { return Ok(()); }
    plan["music"] = music;
    unapprove(eng, pr)?;
    add_version(eng, &id, if render { "Changed the music" } else { "Changed the song on Instagram" }, "owner", &plan, &cur["captions"], &cur["copy"], &cur["ai"], (!render).then_some(cur))?;
    if render { set_status(eng, &id, "processing")?; queue_render(eng, &id)?; }
    else if ["approved", "scheduled", "rejected"].contains(&pr.s("status").as_str()) { set_status(eng, &id, "review")?; }
    Ok(())
}

/// Changes to the picture, captions or on-screen text. Renders again without AI.
pub fn edit_video(eng: &Engine, p: &Value) -> Result<()> {
    let id = p.need("id", "A video")?;
    let pr = get(eng, &id)?;
    no_live_posts(eng, &id)?;
    let cur = current(eng, &pr)?;
    if cur.is_null() { return Err(Error::invalid("This video isn't ready to edit yet.")); }
    let mut plan = cur["plan"].clone();
    let mut words = cur["captions"].as_array().cloned().unwrap_or_default();
    let mut what: Vec<String> = vec![];
    if let Some(l) = p.get("lines").and_then(|v| v.as_array()) {
        let w = captions::apply_edits(&words, l);
        if w != words { words = w; what.push("captions".into()); }
    }
    for (k, label) in [("hook", "hook"), ("topic", "topic text"), ("thumb_text", "thumbnail text"), ("kind", "caption type"), ("transition", "transitions"), ("aspect", "shape"), ("profile", "quality profile"), ("enhance", "picture enhancement"), ("thumb_at", "thumbnail frame"), ("reframe", "framing"), ("context", "context lines"), ("headline", "headline"), ("points", "points"), ("source_line", "source line")] {
        if let Some(v) = p.get(k) { if *v != plan[k] { plan[k] = v.clone(); what.push(label.into()); } }
    }
    if let Some(s) = p.get("style").and_then(|v| v.as_object()) {
        let mut ch = false;
        for (k, v) in s { if plan["style"][k] != *v { plan["style"][k] = v.clone(); ch = true; } }
        if ch { what.push("caption style".into()); }
    }
    for (k, max) in [("hook", 90), ("topic", 120), ("thumb_text", 48), ("headline", 90), ("source_line", 60)] { if plan.s(k).chars().count() > max { return Err(Error::invalid(format!("Keep the {} under {max} characters.", if k == "thumb_text" { "thumbnail text" } else if k == "source_line" { "source" } else { k }))); } }
    let text = cur["plan"].s("kind") == "text";
    if text {
        plan["kind"] = json!("text");
        if plan.s("headline").trim().is_empty() { return Err(Error::invalid("Write a headline.")); }
        let pts: Vec<String> = plan["points"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect();
        if pts.len() > 5 || pts.iter().any(|x| x.chars().count() > 130) { return Err(Error::invalid("Use up to 5 points of at most 130 characters each.")); }
        plan["points"] = json!(pts);
        captions::time_text(&mut plan);
    }
    if !text && !["speech", "topic"].contains(&plan.s("kind").as_str()) || !["full", "light"].contains(&plan.s("profile").as_str()) { return Err(Error::invalid("Choose one of the listed options.")); }
    if plan.s("kind") == "topic" && plan.s("topic").trim().is_empty() { return Err(Error::invalid("Write what the reel is about.")); }
    if let (Some(a), Some(b)) = (p.of("start").filter(|_| !text), p.of("end")) {
        if (a - plan.f("start")).abs() > 0.05 || (b - plan.f("end")).abs() > 0.05 {
            if a < 0.0 || b - a < 3.0 || b - a > 180.0 { return Err(Error::invalid("The clip must be between 3 and 180 seconds long.")); }
            // Bring in words that were outside the old range.
            let file = eng.media_sub("transcripts")?.join(format!("{}.json", pr.s("item_id")));
            if let Some(t) = std::fs::read(file).ok().and_then(|x| serde_json::from_slice::<Value>(&x).ok()) {
                let (oa, ob) = (plan.f("start"), plan.f("end"));
                for w in t["words"].as_array().into_iter().flatten() { if w.f("s") >= a && w.f("e") <= b && (w.f("e") < oa || w.f("s") > ob) { words.push(w.clone()); } }
                words.sort_by(|x, y| x.f("s").total_cmp(&y.f("s")));
            }
            let trim = brands::get(eng, &pr.s("brand_id"))?["edit"].b("trim_silence") && plan.s("kind") == "speech";
            let cuts = if trim { captions::tighten(&words, a, b) } else { vec![((a * 30.0).round() / 30.0, (b * 30.0).round() / 30.0)] };
            plan["cuts"] = json!(cuts.iter().map(|c| json!({"s": c.0, "e": c.1})).collect::<Vec<_>>());
            plan["start"] = json!(a);
            plan["end"] = json!(b);
            eng.db.run("UPDATE projects SET clip_start=?2,clip_end=?3 WHERE id=?1", &[&id, &a, &b])?;
            what.push("clip length".into());
        }
    }
    if what.is_empty() { return Ok(()); }
    unapprove(eng, &pr)?;
    add_version(eng, &id, &format!("Edited {}", what.join(", ")), "owner", &plan, &json!(words), &cur["copy"], &cur["ai"], None)?;
    set_status(eng, &id, "processing")?;
    queue_render(eng, &id)?;
    Ok(())
}

pub fn restore_version(eng: &Engine, vid: &str) -> Result<()> {
    let v = eng.db.one("SELECT * FROM versions WHERE id=?1", &[&vid])?.ok_or_else(|| Error::not_found("version"))?;
    let pid = v.s("project_id");
    let pr = get(eng, &pid)?;
    no_live_posts(eng, &pid)?;
    unapprove(eng, &pr)?;
    let have = v.os("video_path").map(|p| std::path::Path::new(&p).exists()).unwrap_or(false);
    add_version(eng, &pid, &format!("Restored version {}", v.n("number")), "owner", &v["plan"], &v["captions"], &v["copy"], &v["ai"], have.then_some(&v))?;
    if have { set_status(eng, &pid, "review") } else { set_status(eng, &pid, "processing")?; queue_render(eng, &pid).map(|_| ()) }
}

fn record(eng: &Engine, p: &Value, v: &Value, decision: &str, note: &str, actor: &str) -> Result<()> {
    eng.db.run("INSERT INTO approvals(id,project_id,version_id,version_number,decision,note,actor,content_hash,created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        &[&id(), &p.s("id"), &v.os("id"), &v.on("number"), &decision, &note, &actor, &v.os("content_hash"), &now()])?;
    Ok(())
}
pub fn needs_rights(p: &Value) -> bool {
    if p["meta"].b("text") || p["plan"].s("kind") == "text" { return false; }
    let flagged = p["flags"].as_array().map(|f| f.iter().any(|x| x == "music")).unwrap_or(false);
    (!rights_clear(&p.s("rights")) || flagged && p.s("rights") != "owned") && p["rights_confirmed_at"].is_null()
}

/// Approves the exact version on screen. `at`: a time, "next" for the next free slot, or nothing.
pub fn approve(eng: &Engine, p: &Value, actor: &str) -> Result<Value> {
    let id = p.need("id", "A video")?;
    let mut pr = get(eng, &id)?;
    if !["review", "rejected", "approved"].contains(&pr.s("status").as_str()) { return Err(Error::invalid(match pr.s("status").as_str() { "processing" => "This video is still being made.", "failed" => "This video could not be finished. Retry it first.", _ => "This video is already approved." })); }
    let v = current(eng, &pr)?;
    let hash = v.os("content_hash").ok_or_else(|| Error::invalid("This version hasn't been rendered yet."))?;
    if let Some(seen) = p.os("version_id") { if seen != v.s("id") { return Err(Error::invalid("The video changed while you were looking at it. Check the new version, then approve.")); } }
    if !v.os("video_path").map(|f| std::path::Path::new(&f).exists()).unwrap_or(false) { return Err(Error::invalid("The finished video file is missing. Use “Send back” to make it again.")); }
    if needs_rights(&pr) {
        if !p.b("confirm_rights") || actor != "owner" {
            let mut e = Error::invalid("Confirm that you may publish this material.");
            e.code = "rights_needed".into();
            return Err(e);
        }
        eng.db.run("UPDATE projects SET rights_confirmed_at=?2 WHERE id=?1", &[&id, &now()])?;
        record(eng, &pr, &v, "rights_confirmed", &p.s("rights_note"), actor)?;
        pr = get(eng, &id)?;
    }
    record(eng, &pr, &v, "approved", &p.s("note"), actor)?;
    set_status(eng, &id, "approved")?;
    // Posts that were waiting for a new approval continue with the approved content.
    eng.db.run("UPDATE posts SET content_hash=?2,last_error=NULL,last_hint=NULL,status=CASE WHEN status='failed' THEN 'scheduled' ELSE status END WHERE project_id=?1 AND status IN ('scheduled','failed')", &[&id, &hash])?;
    eng.db.run("UPDATE jobs SET state='dismissed' WHERE state='failed' AND kind='publish' AND project_id=?1", &[&id])?;
    eng.log("success", &Ctx { brand: pr.os("brand_id"), project: Some(id.clone()), ..Default::default() }, &format!("Approved: {}", pr.s("title")), None);
    let b = brands::get(eng, &pr.s("brand_id"))?;
    let at = p.get("at").cloned().unwrap_or(Value::Null);
    let has = eng.db.int("SELECT count(*) FROM posts WHERE project_id=?1 AND status<>'cancelled'", &[&id])? > 0;
    let at = if at.is_null() && b.s("mode") != "manual" && !has { json!("next") } else { at };
    let mut warning = Value::Null;
    if !at.is_null() && !has {
        match crate::schedule::place(eng, &id, &at, p.get("accounts")) { Ok(_) => {}, Err(e) => warning = json!(e.message) }
    }
    sync_status(eng, &id)?;
    eng.changed(&["projects", "posts"]);
    eng.wake.notify_one();
    Ok(json!({"warning": warning}))
}
pub fn reject(eng: &Engine, id: &str, note: &str) -> Result<()> {
    let p = get(eng, id)?;
    no_live_posts(eng, id)?;
    if p.s("status") == "processing" { return Err(Error::invalid("This video is still being made. Cancel its job in the Activity Centre instead.")); }
    record(eng, &p, &current(eng, &p)?, "rejected", note, "owner")?;
    eng.db.run("UPDATE posts SET status='cancelled',updated_at=?2 WHERE project_id=?1 AND status IN ('scheduled','failed')", &[&id, &now()])?;
    set_status(eng, id, "rejected")?;
    eng.log("info", &Ctx { brand: p.os("brand_id"), project: Some(id.into()), ..Default::default() }, &format!("Rejected: {}", p.s("title")), None);
    eng.changed(&["posts"]);
    Ok(())
}
/// Sends a video back to the AI. scope: "all", "copy" or "restart" (fetch and transcribe again).
pub fn rework(eng: &Engine, id: &str, note: &str, scope: &str) -> Result<()> {
    let p = get(eng, id)?;
    no_live_posts(eng, id)?;
    if p.s("status") == "processing" { return Err(Error::invalid("This video is already being worked on.")); }
    let v = current(eng, &p)?;
    if !v.is_null() { record(eng, &p, &v, match (note.is_empty(), scope) { (false, _) => "changes_requested", (_, "restart") => "sent_back", _ => "regenerate" }, note, "owner")?; }
    unapprove(eng, &p)?;
    if scope == "restart" {
        eng.db.run("UPDATE projects SET media_path=NULL WHERE id=?1", &[&id])?;
        let it = item_like(eng, &p)?;
        if it["meta"].os("path").is_none() { let _ = std::fs::remove_file(eng.media_sub("sources")?.join(format!("{}.mp4", it.s("id")))); }
    }
    set_status(eng, id, "processing")?;
    // A finished or failed job leaves its checkpoints behind; start clean.
    eng.db.run("UPDATE jobs SET state='dismissed' WHERE dedupe=?1 AND state='failed'", &[&format!("make:{id}")])?;
    let scope = if scope == "copy" && !v["video_path"].is_null() { "copy" } else { "all" };
    queue_produce(eng, id, json!({"note": note, "scope": scope}), 5)?;
    Ok(())
}

/// Called when a video is finished: goes to review, or straight on in Automatic Mode if every rule allows it.
pub fn ready(eng: &Engine, id: &str) -> Result<()> {
    let p = get(eng, id)?;
    let b = brands::get(eng, &p.s("brand_id"))?;
    let ctx = Ctx { brand: p.os("brand_id"), project: Some(id.into()), ..Default::default() };
    if b.s("mode") == "automatic" && b.b("auto_permission") {
        if needs_rights(&p) || p["flags"].as_array().map(|f| !f.is_empty()).unwrap_or(false) {
            eng.log("warning", &ctx, "Automatic Mode stopped here: the rights to this material need your review.", None);
        } else {
            // Pick a posting time that stays within the owner's daily limit.
            let mut at = json!("next");
            for s in crate::schedule::free_slots(eng, &b, 200)? { if crate::schedule::same_day(eng, &b, s, id)? < b.n("auto_daily_limit").max(1) { at = json!(s); break; } }
            let r = approve(eng, &json!({"id": id, "at": at, "note": "Approved by Automatic Mode"}), "automatic")?;
            if let Some(w) = r.os("warning") { eng.notify("warning", "Couldn't schedule a video", &w, "calendar"); }
            return Ok(());
        }
    }
    let n = eng.db.int("SELECT count(*) FROM projects WHERE status='review'", &[])?;
    eng.notify("info", "A video is ready for you", &if n > 1 { format!("{} ({n} waiting in total)", p.s("title")) } else { p.s("title") }, "approval");
    Ok(())
}

const LIST: &str = "SELECT p.id,p.brand_id,p.item_id,p.title,p.status,p.rights,p.rights_note,p.rights_confirmed_at,p.flags_json,p.source_json,p.clip_start,p.clip_end,p.created_at,p.updated_at,p.current_version_id,
    b.name brand_name,b.color brand_color,b.mode brand_mode,v.number version,v.duration_s,v.width,v.height,v.profile,v.copy_json,v.video_path IS NOT NULL has_video,v.thumb_path IS NOT NULL has_thumb,v.plan_json,
    (SELECT count(*) FROM versions x WHERE x.project_id=p.id) versions,
    (SELECT json_group_array(json_object('id',q.id,'platform',q.platform,'status',q.status,'scheduled_at',q.scheduled_at,'url',q.remote_url,'account',a.name,'error',q.last_error)) FROM posts q LEFT JOIN accounts a ON a.id=q.account_id WHERE q.project_id=p.id AND q.status<>'cancelled') posts_json,
    (SELECT j.id||'|'||j.state||'|'||j.stage||'|'||coalesce(j.progress,'')||'|'||coalesce(j.error,j.wait_reason,j.message,'') FROM jobs j WHERE j.project_id=p.id AND j.kind IN ('produce','render') ORDER BY j.created_at DESC LIMIT 1) job
    FROM projects p JOIN brands b ON b.id=p.brand_id LEFT JOIN versions v ON v.id=p.current_version_id";

pub fn list(eng: &Engine, f: &Value) -> Result<Value> {
    let q = format!("%{}%", f.s("q").replace(['%', '_'], ""));
    let from = f.n("from");
    let sort = if f.s("sort") == "oldest" { "p.created_at" } else { "p.created_at DESC" };
    let w = "WHERE (?1='' OR p.brand_id=?1) AND (?2='' OR instr(','||?2||',',','||p.status||',')>0) AND (p.title LIKE ?3 OR p.source_json LIKE ?3) AND p.created_at>=?4
        AND (?5='' OR EXISTS(SELECT 1 FROM posts q WHERE q.project_id=p.id AND q.platform=?5 AND q.status<>'cancelled')) AND (?6='' OR p.item_id IN (SELECT id FROM items WHERE source_id=?6))";
    let (b, s, pf, src) = (f.s("brand"), f.s("status"), f.s("platform"), f.s("source"));
    let args: [&dyn rusqlite::ToSql; 6] = [&b, &s, &q, &from, &pf, &src];
    let rows = eng.db.all(&format!("{LIST} {w} ORDER BY {sort} LIMIT {} OFFSET {}", f.on("limit").unwrap_or(60).clamp(1, 300), f.n("offset").max(0)), &args)?;
    Ok(json!({"rows": rows, "total": eng.db.int(&format!("SELECT count(*) FROM projects p {w}"), &args)?}))
}
pub fn detail(eng: &Engine, id: &str) -> Result<Value> {
    let mut p = eng.db.one(&format!("{LIST} WHERE p.id=?1"), &[&id])?.ok_or_else(|| Error::not_found("video"))?;
    let v = current(eng, &p)?;
    let words = v["captions"].as_array().cloned().unwrap_or_default();
    p["lines"] = json!(captions::editable(&words, &captions::cuts(&v["plan"])));
    p["ai"] = v["ai"].clone();
    p["needs_rights"] = json!(needs_rights(&p));
    p["history"] = json!(eng.db.all("SELECT id,number,change,actor,created_at,duration_s,width,height,profile,copy_json,video_path IS NOT NULL has_video FROM versions WHERE project_id=?1 ORDER BY number DESC", &[&id])?);
    p["approvals"] = json!(eng.db.all("SELECT * FROM approvals WHERE project_id=?1 ORDER BY created_at DESC, rowid DESC", &[&id])?);
    p["posts"] = json!(eng.db.all("SELECT q.*,a.name account,a.handle FROM posts q LEFT JOIN accounts a ON a.id=q.account_id WHERE q.project_id=?1 ORDER BY q.created_at", &[&id])?);
    p["source_duration"] = json!(eng.db.one("SELECT duration_s FROM items WHERE id=?1", &[&p.s("item_id")])?.map(|x| x["duration_s"].clone()));
    Ok(p)
}
pub fn set_rights(eng: &Engine, id: &str, r: &str, note: &str) -> Result<()> {
    if !crate::sources::RIGHTS.contains(&r) { return Err(Error::invalid("Choose a rights status.")); }
    let p = get(eng, id)?;
    let mut flags: Vec<Value> = p["flags"].as_array().cloned().unwrap_or_default();
    flags.retain(|f| f != "rights");
    if !rights_clear(r) { flags.push(json!("rights")); }
    if r == "owned" { flags.retain(|f| f != "music"); }
    eng.db.run("UPDATE projects SET rights=?2,rights_note=?3,flags_json=?4,rights_confirmed_at=NULL WHERE id=?1", &[&id, &r, &note, &json!(flags).to_string()])?;
    eng.changed(&["projects"]);
    Ok(())
}
/// Removes a video and its files. Published posts stay online; only our record goes.
pub fn delete(eng: &Engine, id: &str) -> Result<()> {
    let p = get(eng, id)?;
    if p.s("status") == "processing" { return Err(Error::invalid("This video is still being made. Cancel its job in the Activity Centre first.")); }
    if eng.db.int("SELECT count(*) FROM posts WHERE project_id=?1 AND status IN ('uploading','publishing','platform_scheduled','needs_verification')", &[&id])? > 0 {
        return Err(Error::invalid("This video still has a post on its way out. Withdraw it in the calendar first."));
    }
    let files = eng.db.all("SELECT video_path,thumb_path,srt_path FROM versions WHERE project_id=?1", &[&id])?;
    eng.db.run("DELETE FROM projects WHERE id=?1", &[&id])?;
    for f in files { for k in ["video_path", "thumb_path", "srt_path"] { if let Some(x) = f.os(k) { let _ = std::fs::remove_file(x); } } }
    eng.log("info", &Ctx { brand: p.os("brand_id"), ..Default::default() }, &format!("Deleted from the library: {}", p.s("title")), None);
    eng.changed(&["projects", "posts"]);
    Ok(())
}
/// Copies the finished video, thumbnail, captions and text to a folder of the owner's choice.
pub fn export(eng: &Engine, id: &str, dir: &str) -> Result<String> {
    let p = get(eng, id)?;
    let v = current(eng, &p)?;
    let src = v.os("video_path").filter(|f| std::path::Path::new(f).exists()).ok_or_else(|| Error::invalid("This version has no finished video yet."))?;
    let out = std::path::Path::new(dir);
    if !out.is_dir() { return Err(Error::invalid("Choose a folder.")); }
    let name = format!("{}-v{}", slug(&p.s("title")), v.n("number"));
    std::fs::copy(src, out.join(format!("{name}.mp4")))?;
    if let Some(t) = v.os("thumb_path") { let _ = std::fs::copy(t, out.join(format!("{name}.jpg"))); }
    if let Some(t) = v.os("srt_path") { if std::fs::metadata(&t).map(|m| m.len() > 0).unwrap_or(false) { let _ = std::fs::copy(t, out.join(format!("{name}.srt"))); } }
    let c = &v["copy"];
    std::fs::write(out.join(format!("{name}.txt")), format!("{}\n\n{}\n", c.s("title"), crate::publish::caption(&v, "instagram", &p)))?;
    Ok(out.join(format!("{name}.mp4")).to_string_lossy().into())
}
/// Makes a video from a file or item without any AI: the owner picks the part and writes the text.
pub async fn manual(eng: &Engine, p: &Value) -> Result<String> {
    let brand = brands::get(eng, &p.need("brand_id", "A brand")?)?;
    let path = p.need("path", "A video file")?;
    let info = crate::media::probe(eng, std::path::Path::new(&path)).await?;
    if info.width == 0 { return Err(Error::invalid("That file has no picture. Choose a video file.")); }
    let (a, b) = (p.f("start"), p.of("end").unwrap_or(info.duration.min(60.0)).min(info.duration));
    if b - a < 3.0 || b - a > 180.0 { return Err(Error::invalid("The clip must be between 3 and 180 seconds long.")); }
    let title = p.need("title", "A title")?;
    let topic = p.need("topic", "The text shown on the video")?;
    if topic.chars().count() > 120 { return Err(Error::invalid("Keep the text on the video under 120 characters.")); }
    let rights = p.os("rights").unwrap_or("owned".into());
    let item = json!({"id": Value::Null, "brand_id": brand.s("id"), "title": title, "url": url::Url::from_file_path(&path).map(|u| u.to_string()).unwrap_or_default(), "rights": rights, "meta": {"path": path}});
    let id = create(eng, &item, &json!({"start": a, "end": b, "title": title}), &json!({"speech": false, "words": []}))?;
    eng.db.run("UPDATE projects SET item_id=NULL,media_path=?2,flags_json=?3 WHERE id=?1", &[&id, &path, &json!(if rights_clear(&rights) { vec![] } else { vec!["rights"] }).to_string()])?;
    let plan = crate::pipeline::build_plan(&brand["edit"], &json!({"speech": false, "start": a, "end": b}), &json!({"topic": topic, "thumbnail_text": clip(&title, 40)}), &Value::Null, &info);
    add_version(eng, &id, "First version", "owner", &plan, &json!([]), &clean_copy(&json!({"title": title, "description": p.s("description"), "hashtags": p["hashtags"]})), &json!({}), None)?;
    queue_render(eng, &id)?;
    Ok(id)
}

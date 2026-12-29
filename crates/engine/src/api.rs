//! The single entry point used by the interface: a method name and JSON in, JSON out.
use crate::{ai, analytics, backup, brands, business, engine::Engine, error::{Error, Result}, jobs, media, oauth, pipeline, projects, publish, schedule, settings, sources, tools, util::*};
use serde_json::{json, Value};
use std::{path::PathBuf, sync::{atomic::Ordering, Arc}};

pub async fn call(eng: &Arc<Engine>, method: &str, p: Value) -> Result<Value> {
    let ok = || Ok(json!({"ok": true}));
    let id = || p.need("id", "An item");
    match method {
        "app.info" => Ok(json!({"version": env!("CARGO_PKG_VERSION"), "timezone": iana_time_zone::get_timezone().unwrap_or("UTC".into()), "timezones": chrono_tz::TZ_VARIANTS.iter().map(|t| t.name()).collect::<Vec<_>>()})),
        "settings.get" => settings::all(&eng.db),
        "settings.set" => settings::update(eng, &p),

        "brands.list" => Ok(json!(brands::list(eng, p.b("archived"))?)),
        "brands.save" => brands::save(eng, &p),
        "brands.delete" => { brands::delete(eng, &id()?, &p.s("confirm"))?; ok() }
        "brands.slots" => Ok(json!(schedule::free_slots(eng, &brands::get(eng, &id()?)?, p.on("n").unwrap_or(10).clamp(1, 100) as usize)?)),

        "sources.list" => Ok(json!(eng.db.all("SELECT s.*,b.name brand_name,b.color brand_color,(SELECT count(*) FROM items i WHERE i.source_id=s.id) items FROM sources s JOIN brands b ON b.id=s.brand_id WHERE (?1='' OR s.brand_id=?1) ORDER BY s.folder,s.created_at DESC", &[&p.s("brand")])?)),
        "sources.detect" => sources::detect(eng, &p.s("url")).await,
        "sources.add" => sources::add(eng, &p).await,
        "sources.update" => { sources::update(eng, &p)?; ok() }
        "sources.check" => { sources::queue_check(eng, &id()?)?; ok() }
        "sources.remove" => { eng.db.run("DELETE FROM sources WHERE id=?1", &[&id()?])?; eng.changed(&["sources", "brands"]); ok() }

        "items.list" => {
            let q = format!("%{}%", p.s("q").replace(['%', '_'], ""));
            let order = match p.s("sort").as_str() { "new" => "i.discovered_at DESC", "published" => "i.published_at DESC", _ => "i.score IS NULL, (i.kind='article' AND coalesce(json_extract(i.meta_json,'$.path'),json_extract(i.meta_json,'$.media_url')) IS NULL), i.score DESC, i.discovered_at DESC" };
            let w = "WHERE (?1='' OR i.brand_id=?1) AND (?2='' OR instr(','||?2||',',','||i.status||',')>0) AND (i.title LIKE ?3 OR i.author LIKE ?3) AND (?4='' OR i.source_id=?4) AND (?5='' OR i.kind=?5) AND (?6='' OR (?6='picks')=(coalesce(i.score,0)>=(SELECT min_score FROM brands WHERE id=i.brand_id)))";
            let (b, s, src, k, only) = (p.s("brand"), p.s("status"), p.s("source"), p.s("kind"), p.s("only"));
            let a: [&dyn rusqlite::ToSql; 6] = [&b, &s, &q, &src, &k, &only];
            let mut rows = eng.db.all(&format!("SELECT i.*,b.name brand_name,b.color brand_color,b.min_score,s.name source_name FROM items i JOIN brands b ON b.id=i.brand_id LEFT JOIN sources s ON s.id=i.source_id {w} ORDER BY {order} LIMIT {} OFFSET {}", p.on("limit").unwrap_or(60).clamp(1, 200), p.n("offset").max(0)), &a)?;
            for r in rows.iter_mut() { let b = pipeline::blocked_reason(eng, r); r["blocked"] = json!(b); r["as_text"] = json!(pipeline::text_only(r)); }
            Ok(json!({"rows": rows, "total": eng.db.int(&format!("SELECT count(*) FROM items i {w}"), &a)?}))
        }
        "items.add" => Ok(json!({"id": sources::add_item(eng, &p).await?})),
        "items.make" => { pipeline::start_item(eng, &id()?, 10)?; ok() }
        "items.text" => { pipeline::start_as_text(eng, &id()?)?; ok() }
        "items.counts" => Ok(eng.db.one("SELECT count(*) FILTER (WHERE i.status IN ('scored','failed') AND i.score>=b.min_score) picks, count(*) FILTER (WHERE i.status='new') waiting, count(*) FILTER (WHERE i.status IN ('scored','failed') AND coalesce(i.score,0)<b.min_score) below, count(*) FILTER (WHERE i.status IN ('queued','used')) used, count(*) FILTER (WHERE i.status='dismissed') dismissed, count(*) FILTER (WHERE i.status IN ('scored','failed') AND i.score>=b.min_score AND i.kind='video' AND i.url LIKE '%youtu%' AND coalesce(json_extract(i.meta_json,'$.path'),json_extract(i.meta_json,'$.media_url')) IS NULL) youtube FROM items i JOIN brands b ON b.id=i.brand_id WHERE (?1='' OR i.brand_id=?1)", &[&p.s("brand")])?.unwrap_or(json!({}))),
        "items.dismiss" => { pipeline::dismiss_item(eng, &id()?, p.b("back"))?; ok() }
        "items.attach" => { pipeline::attach(eng, &id()?, &p.s("path")).await?; ok() }
        "items.score" => { pipeline::queue_scoring(eng, &p.need("brand", "A brand")?)?; ok() }

        "projects.list" => projects::list(eng, &p),
        "projects.get" => projects::detail(eng, &id()?),
        "projects.manual" => Ok(json!({"id": projects::manual(eng, &p).await?})),
        "projects.edit_copy" => { projects::edit_copy(eng, &p)?; projects::detail(eng, &id()?) }
        "projects.edit_video" => { projects::edit_video(eng, &p)?; projects::detail(eng, &id()?) }
        "projects.music" => { crate::music::change(eng, &p).await?; projects::detail(eng, &id()?) }
        "music.search" => crate::music::search(eng, &p).await,
        "projects.restore" => { projects::restore_version(eng, &p.need("version", "A version")?)?; ok() }
        "projects.approve" => projects::approve(eng, &p, "owner"),
        "projects.reject" => { projects::reject(eng, &id()?, &p.s("note"))?; ok() }
        "projects.rework" => {
            let sc = p.os("scope").unwrap_or("all".into());
            if p.b("needs_note") { p.need("note", "A short note about what to change")?; }
            projects::rework(eng, &id()?, p.s("note").trim(), &sc)?; ok()
        }
        "projects.rights" => { projects::set_rights(eng, &id()?, &p.s("rights"), &p.s("note"))?; ok() }
        "projects.schedule" => Ok(json!({"posts": schedule::place(eng, &id()?, p.get("at").unwrap_or(&json!("next")), p.get("accounts"))?})),
        "projects.export" => Ok(json!({"path": projects::export(eng, &id()?, &p.s("dir"))?})),
        "projects.delete" => { projects::delete(eng, &id()?)?; ok() }
        "media.probe" => { let i = media::probe(eng, std::path::Path::new(&p.need("path", "A file")?)).await?; if i.width == 0 { return Err(Error::invalid("That file has no picture. Choose a video file.")); } Ok(media::info_json(&i)) }

        "calendar.get" => schedule::calendar(eng, p.n("from"), p.n("to"), &p.s("brand")),
        "calendar.fill" => schedule::fill(eng, &p.need("brand", "A brand")?, p.on("days").unwrap_or(30)),
        "posts.list" => Ok(json!(eng.db.all("SELECT q.*,p.title,p.current_version_id version_id,b.name brand_name,b.color brand_color,a.name account,a.handle,
            (SELECT json_object('views',m.views,'likes',m.likes,'comments',m.comments,'shares',m.shares,'ts',m.ts) FROM metrics m WHERE m.post_id=q.id ORDER BY m.ts DESC LIMIT 1) metrics_json
            FROM posts q JOIN projects p ON p.id=q.project_id JOIN brands b ON b.id=q.brand_id LEFT JOIN accounts a ON a.id=q.account_id
            WHERE (?1='' OR q.brand_id=?1) AND (?2='' OR instr(','||?2||',',','||q.status||',')>0) AND (?3='' OR q.platform=?3) ORDER BY coalesce(q.published_at,q.scheduled_at) DESC LIMIT 300", &[&p.s("brand"), &p.s("status"), &p.s("platform")])?)),
        "posts.move" => { schedule::move_post(eng, &id()?, p.n("at"))?; ok() }
        "posts.now" => { schedule::move_post(eng, &id()?, now())?; ok() }
        "posts.cancel" => { schedule::cancel_post(eng, &id()?)?; ok() }
        "posts.visibility" => {
            if !["public", "unlisted", "private"].contains(&p.s("visibility").as_str()) { return Err(Error::invalid("Choose who can see the video.")); }
            if eng.db.run("UPDATE posts SET visibility=?2 WHERE id=?1 AND platform='youtube' AND status IN ('scheduled','failed') AND remote_id IS NULL", &[&id()?, &p.s("visibility")])? == 0 { return Err(Error::invalid("This can only be changed before the video is uploaded to YouTube.")); }
            eng.changed(&["posts"]); ok()
        }
        "posts.verify" => { let q = eng.db.one("SELECT * FROM posts WHERE id=?1", &[&id()?])?.ok_or_else(|| Error::not_found("post"))?; publish::queue_verify(eng, &q)?; ok() }
        "posts.resolve" => { publish::resolve(eng, &id()?, p.b("online"), &p.s("url"))?; ok() }

        "ai.get" => ai::list(eng),
        "ai.save" => ai::save(eng, &p).await,
        "ai.remove" => { ai::remove(eng, &id()?)?; ok() }
        "ai.enable" => { ai::set_enabled(eng, &id()?, p.b("enabled"))?; ok() }
        "ai.route" => { ai::set_route(eng, &p.s("task"), &p["chain"])?; ok() }
        "ai.price" => { ai::set_price(eng, &p)?; ok() }
        "ai.usage" => ai::usage(eng),

        "accounts.get" => oauth::accounts(eng),
        "accounts.app" => { oauth::save_app(eng, &p)?; ok() }
        "accounts.connect" => oauth::begin(eng, &p.s("platform"), p.os("brand")).await,
        "accounts.assign" => { oauth::assign(eng, &id()?, p.os("brand"))?; ok() }
        "accounts.disconnect" => { oauth::disconnect(eng, &id()?).await?; ok() }

        "jobs.get" => jobs::overview(eng),
        "jobs.control" => { jobs::control(eng, &id()?, &p.s("action"))?; ok() }
        "jobs.pause" => {
            let on = p.b("paused");
            eng.paused.store(on, Ordering::Relaxed);
            eng.db.set_setting("paused", &json!(on))?;
            eng.log("info", &Default::default(), if on { "Paused. Work in progress finishes, nothing new starts." } else { "Resumed" }, None);
            eng.changed(&["jobs", "settings"]);
            eng.wake.notify_one(); ok()
        }
        "activity.list" => Ok(json!(eng.db.all("SELECT a.*,b.name brand_name,b.color brand_color,p.title project_title FROM activity a LEFT JOIN brands b ON b.id=a.brand_id LEFT JOIN projects p ON p.id=a.project_id
            WHERE (?1='' OR a.brand_id=?1) AND (?2='' OR a.level=?2) AND (?3='' OR a.stage=?3) AND (?4=0 OR a.id<?4) AND (?5='' OR a.project_id=?5) ORDER BY a.id DESC LIMIT 120", &[&p.s("brand"), &p.s("level"), &p.s("stage"), &p.n("before"), &p.s("project")])?)),
        "notifications.list" => Ok(json!({"rows": eng.db.all("SELECT * FROM notifications ORDER BY id DESC LIMIT 60", &[])?, "unread": eng.db.int("SELECT count(*) FROM notifications WHERE read=0", &[])?})),
        "notifications.read" => { eng.db.run("UPDATE notifications SET read=1", &[])?; eng.changed(&["notifications"]); ok() }

        "overview.get" => analytics::overview(eng, &p.s("brand")),
        "analytics.get" => analytics::report(eng, &p.s("brand"), p.on("days").unwrap_or(30)),
        "analytics.sync" => { analytics::queue_all(eng)?; ok() }

        "business.sponsors" => business::sponsors(eng),
        "business.save_sponsor" => Ok(json!({"id": business::save_sponsor(eng, &p)?})),
        "business.save_deal" => Ok(json!({"id": business::save_deal(eng, &p)?})),
        "business.deal" => business::deal(eng, &id()?),
        "business.note" => { business::event(eng, &id()?, &p.need("note", "A note")?)?; eng.changed(&["business"]); ok() }
        "business.pay" => { business::pay(eng, &p)?; ok() }
        "business.ledger" => business::ledger(eng, &p.s("brand"), &p.s("from"), &p.s("to")),
        "business.save_entry" => { business::save_entry(eng, &p)?; ok() }
        "business.remove" => { business::remove(eng, &p.s("what"), &id()?)?; ok() }

        "ai.local" => ai::local_status(eng).await,
        "ai.local_use" => ai::local_use(eng, &p).await,
        "tools.get" => tools::status(eng),
        "tools.install" => { tools::queue(eng, &p.s("what"))?; ok() }
        "backup.get" => backup::status(eng),
        "backup.now" => { backup::queue(eng)?; ok() }
        "backup.restore" => { let e = eng.clone(); let f = p.need("path", "A backup file")?; tokio::task::spawn_blocking(move || backup::restore(&e, &f)).await.map_err(|e| Error::permanent("internal", e.to_string()))? }
        "export.run" => Ok(json!({"files": backup::export_file(eng, &p)?})),
        "import.run" => backup::import(eng, &p.need("path", "A file")?, p.b("apply")),
        m => Err(Error::invalid(format!("Unknown request: {m}"))),
    }
}

/// Resolves `version/<id>/video`, `version/<id>/thumb`, `project/<id>/source` or `brand/<id>/image` to a file.
/// The interface can only reach files that Clipflow itself recorded.
pub fn media_path(eng: &Engine, r: &str) -> Option<PathBuf> {
    let mut s = r.trim_matches('/').split('/');
    let (kind, id, what) = (s.next()?, s.next()?, s.next()?);
    let (sql, col) = match (kind, what) {
        ("version", "video") => ("SELECT video_path p FROM versions WHERE id=?1", "p"),
        ("version", "thumb") => ("SELECT thumb_path p FROM versions WHERE id=?1", "p"),
        ("project", "source") => ("SELECT media_path p FROM projects WHERE id=?1", "p"),
        ("brand", "image") => ("SELECT image_path p FROM brands WHERE id=?1", "p"),
        _ => return None,
    };
    eng.db.one(sql, &[&id]).ok()??.os(col).map(PathBuf::from).filter(|p| p.is_file())
}
pub fn mime(p: &std::path::Path) -> &'static str {
    match p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase().as_str() { "mp4" | "m4v" | "mov" => "video/mp4", "webm" => "video/webm", "jpg" | "jpeg" => "image/jpeg", "png" => "image/png", "webp" => "image/webp", _ => "application/octet-stream" }
}
/// Reads one byte range, at most 2 MB at a time, so playing a video never loads it into memory.
pub fn read_range(p: &std::path::Path, range: Option<&str>) -> std::io::Result<(u16, u64, u64, u64, Vec<u8>)> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(p)?;
    let len = f.metadata()?.len();
    let parsed = range.and_then(|r| r.strip_prefix("bytes=")).and_then(|r| r.split(',').next()).and_then(|r| {
        let (a, b) = r.split_once('-')?;
        if a.is_empty() { let n: u64 = b.parse().ok()?; return Some((len.saturating_sub(n), len.saturating_sub(1))); }
        Some((a.parse().ok()?, b.parse().unwrap_or(len.saturating_sub(1))))
    });
    let (a, mut b) = parsed.unwrap_or((0, len.saturating_sub(1)));
    if parsed.is_some() { b = b.min(a.saturating_add(2 * 1024 * 1024 - 1)); }
    b = b.min(len.saturating_sub(1));
    if len == 0 || a > b { return Ok((416, 0, 0, len, vec![])); }
    f.seek(SeekFrom::Start(a))?;
    let mut buf = vec![0u8; (b - a + 1) as usize];
    f.read_exact(&mut buf)?;
    Ok((if parsed.is_some() { 206 } else { 200 }, a, b, len, buf))
}

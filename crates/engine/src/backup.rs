//! Backups, restore, export and import, and tidying up.
use crate::{engine::{Ctx, Engine}, error::{Error, Result}, jobs::{self, JobCtx, NewJob}, settings, util::*};
use serde_json::{json, Map, Value};
use std::{io::{Read, Write}, path::{Path, PathBuf}};

pub fn dir(eng: &Engine) -> PathBuf {
    let d = settings::text(&eng.db, "backup_dir");
    if d.is_empty() { eng.cfg.data_dir.join("backups") } else { d.into() }
}
pub fn queue(eng: &Engine) -> Result<()> { jobs::enqueue(eng, NewJob { kind: "backup", title: "Back up Clipflow".into(), dedupe: Some("backup".into()), priority: 2, max_attempts: 3, ..Default::default() }).map(|_| ()) }
fn zerr(e: zip::result::ZipError) -> Error { Error::permanent("backup", "The backup file could not be read or written.").detail(e.to_string()) }

/// One zip with the database and pictures, and the finished videos if wanted. Keys inside stay encrypted for this PC.
pub fn write(eng: &Engine, name: &str, videos: bool, tick: impl Fn(f64) -> Result<()>) -> Result<PathBuf> {
    let d = dir(eng);
    std::fs::create_dir_all(&d).map_err(|e| Error::permanent("backup_folder", format!("The backup folder is not available: {}", d.display())).hint("Reconnect the drive or choose another folder in Settings.").detail(e.to_string()))?;
    let tmp = eng.cfg.data_dir.join(format!("backup-{}.db", id()));
    eng.db.backup_to(&tmp)?;
    let part = d.join(format!("{name}.part"));
    let r = (|| -> Result<()> {
        let mut z = zip::ZipWriter::new(std::fs::File::create(&part)?);
        let o = zip::write::SimpleFileOptions::default().large_file(true);
        let put = |z: &mut zip::ZipWriter<std::fs::File>, n: String, p: &Path, store: bool| -> Result<()> {
            z.start_file(n, if store { o.compression_method(zip::CompressionMethod::Stored) } else { o }).map_err(zerr)?;
            std::io::copy(&mut std::fs::File::open(p)?, z)?;
            Ok(())
        };
        put(&mut z, "clipflow.db".into(), &tmp, false)?;
        if let Ok(rd) = std::fs::read_dir(eng.cfg.data_dir.join("brand-images")) { for f in rd.flatten() { put(&mut z, format!("brand-images/{}", f.file_name().to_string_lossy()), &f.path(), true)?; } }
        if videos {
            let v = eng.db.all("SELECT v.video_path,v.thumb_path,v.srt_path FROM versions v JOIN projects p ON p.current_version_id=v.id WHERE v.video_path IS NOT NULL", &[])?;
            for (i, r) in v.iter().enumerate() {
                tick(i as f64 / v.len() as f64)?;
                for (k, sub) in [("video_path", "videos"), ("thumb_path", "thumbnails"), ("srt_path", "captions")] {
                    if let Some(p) = r.os(k).map(PathBuf::from).filter(|p| p.exists()) { put(&mut z, format!("media/{sub}/{}", p.file_name().unwrap().to_string_lossy()), &p, true)?; }
                }
            }
        }
        z.start_file("about.json", o).map_err(zerr)?;
        z.write_all(json!({"app": "Clipflow", "created_at": now(), "videos": videos}).to_string().as_bytes())?;
        z.finish().map_err(zerr)?;
        Ok(())
    })();
    let _ = std::fs::remove_file(&tmp);
    if let Err(e) = r { let _ = std::fs::remove_file(&part); return Err(e); }
    let out = d.join(format!("{name}.zip"));
    std::fs::rename(part, &out)?;
    Ok(out)
}
fn stamp() -> String { chrono::Local::now().format("%Y-%m-%d-%H%M%S").to_string() }
pub async fn backup_job(cx: JobCtx) -> Result<()> {
    let eng = &cx.eng;
    cx.stage("backup", "Saving a copy of your data")?;
    let c2 = cx.clone();
    let v = settings::flag(&eng.db, "backup_videos");
    let out = tokio::task::spawn_blocking(move || write(&c2.eng, &format!("clipflow-{}", stamp()), v, |p| { c2.progress(p); c2.check() })).await.map_err(|e| Error::permanent("internal", e.to_string()))??;
    // Only our own dated files are ever removed.
    let keep = settings::num(&eng.db, "backup_keep").max(1) as usize;
    let rx = regex::Regex::new(r"^clipflow-\d{4}-\d\d-\d\d-\d{6}\.zip$").unwrap();
    let mut old: Vec<PathBuf> = std::fs::read_dir(dir(eng))?.flatten().map(|f| f.path()).filter(|p| rx.is_match(&p.file_name().unwrap_or_default().to_string_lossy())).collect();
    old.sort();
    while old.len() > keep { let _ = std::fs::remove_file(old.remove(0)); }
    eng.db.set_setting("last_backup", &json!({"at": now(), "path": out.to_string_lossy(), "size": std::fs::metadata(&out)?.len()}))?;
    cx.note(&format!("Backup saved: {}", out.display()));
    eng.changed(&["settings"]);
    Ok(())
}
pub fn status(eng: &Engine) -> Result<Value> {
    let mut files: Vec<Value> = std::fs::read_dir(dir(eng)).into_iter().flatten().flatten().filter(|f| f.path().extension().map(|e| e == "zip").unwrap_or(false))
        .filter_map(|f| { let m = f.metadata().ok()?; Some(json!({"path": f.path().to_string_lossy(), "name": f.file_name().to_string_lossy(), "size": m.len(), "at": m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as i64})) }).collect();
    files.sort_by_key(|f| -f.n("at"));
    Ok(json!({"last": eng.db.setting("last_backup"), "dir": dir(eng).to_string_lossy(), "files": files, "media_dir": eng.media_dir().to_string_lossy(), "data_dir": eng.cfg.data_dir.to_string_lossy()}))
}

/// Replaces everything with a backup. The present state is saved first.
pub fn restore(eng: &Engine, path: &str) -> Result<Value> {
    if !eng.running.lock().unwrap().is_empty() { return Err(Error::invalid("Something is still being worked on. Pause Clipflow in the Activity Centre, wait a moment, then restore.")); }
    let f = std::fs::File::open(path).map_err(|_| Error::invalid("That file could not be opened."))?;
    let mut z = zip::ZipArchive::new(f).map_err(|_| Error::invalid("That file is not a Clipflow backup."))?;
    let tmp = eng.cfg.data_dir.join(format!("restore-{}.db", id()));
    {
        let mut e = z.by_name("clipflow.db").map_err(|_| Error::invalid("That file is not a Clipflow backup."))?;
        std::io::copy(&mut e, &mut std::fs::File::create(&tmp)?)?;
    }
    let before = write(eng, &format!("before-restore-{}", stamp()), false, |_| Ok(()))?;
    let keep_media = eng.media_dir();
    let r = eng.db.restore_from(&tmp);
    let _ = std::fs::remove_file(&tmp);
    r?;
    // Nothing may publish by itself from old data: the platforms may have moved on since the backup.
    eng.db.run("UPDATE jobs SET state='dismissed' WHERE state IN ('queued','running','waiting','paused')", &[])?;
    eng.db.run("UPDATE posts SET status='needs_verification',last_error='This post was waiting when the backup was made.',last_hint='Check whether it is already online, then tell Clipflow.' WHERE status IN ('scheduled','uploading','publishing','platform_scheduled')", &[])?;
    eng.db.run("UPDATE projects SET status='failed' WHERE status='processing'", &[])?;
    // On another PC the old folder may not exist.
    if std::fs::create_dir_all(eng.media_dir()).is_err() { eng.db.set_setting("media_dir", &json!(keep_media.to_string_lossy()))?; }
    let names: Vec<String> = z.file_names().map(String::from).collect();
    for n in names {
        let Some(rel) = z.by_name(&n).ok().and_then(|e| e.enclosed_name()) else { continue };
        let to = if let Ok(r) = rel.strip_prefix("media") { eng.media_dir().join(r) } else if rel.starts_with("brand-images") { eng.cfg.data_dir.join(&rel) } else { continue };
        if to.exists() { continue; }
        if let Some(p) = to.parent() { std::fs::create_dir_all(p)?; }
        std::io::copy(&mut z.by_name(&n).map_err(zerr)?, &mut std::fs::File::create(&to)?)?;
    }
    // Point records at this PC's folders.
    for (col, sub) in [("video_path", "videos"), ("thumb_path", "thumbnails"), ("srt_path", "captions")] {
        for v in eng.db.all(&format!("SELECT id,{col} p FROM versions WHERE {col} IS NOT NULL"), &[])? {
            let base = v.s("p").rsplit(['/', '\\']).next().unwrap_or("").to_string();
            let here = eng.media_dir().join(sub).join(base);
            if !Path::new(&v.s("p")).exists() && here.exists() { eng.db.run(&format!("UPDATE versions SET {col}=?2 WHERE id=?1"), &[&v.s("id"), &here.to_string_lossy().to_string()])?; }
        }
    }
    for b in eng.db.all("SELECT id,image_path FROM brands WHERE image_path<>''", &[])? {
        let base = b.s("image_path").rsplit(['/', '\\']).next().unwrap_or("").to_string();
        eng.db.run("UPDATE brands SET image_path=?2 WHERE id=?1", &[&b.s("id"), &eng.cfg.data_dir.join("brand-images").join(base).to_string_lossy().to_string()])?;
    }
    // Keys from another PC can't be opened here. Say which.
    let mut lost = vec![];
    for a in eng.db.all("SELECT id,name FROM accounts", &[])? {
        if crate::oauth::tokens(eng, &a.s("id")).is_err() { eng.db.run("UPDATE accounts SET status='expired',status_reason='Connect again on this PC.' WHERE id=?1", &[&a.s("id")])?; lost.push(a.s("name")); }
    }
    for p in eng.db.all("SELECT id,name,kind FROM providers", &[])? {
        let r = crate::secrets::get(&eng.db, &crate::ai::secret_id(&p.s("id")));
        if r.is_err() || (r.unwrap().is_none() && p.s("kind") != "compatible") { eng.db.run("UPDATE providers SET status='error',last_error='Enter the key again on this PC.' WHERE id=?1", &[&p.s("id")])?; lost.push(p.s("name")); }
    }
    settings::seed(&eng.db)?;
    eng.log("success", &Ctx::default(), "Backup restored. The earlier state was saved first.", Some(&before.to_string_lossy()));
    eng.changed(&["all"]);
    Ok(json!({"reconnect": lost, "saved_first": before.to_string_lossy()}))
}

// ---------- export and import ----------

const BRAND_COLS: &str = "id,name,handle,color,niche,audience,personality,instructions,mode,auto_daily_limit,autopilot,min_score,daily_production,timezone,slots_json,edit_json";
const LOCAL: &[&str] = &["media_dir", "backup_dir", "onboarding", "paused", "autostart", "google_client_id", "meta_app_id", "meta_config_id"];

pub fn export(eng: &Engine, p: &Value) -> Result<Value> {
    let parts: Vec<String> = p["parts"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect();
    if parts.is_empty() { return Err(Error::invalid("Choose what to export.")); }
    let has = |x: &str| parts.iter().any(|p| p == x);
    let brand = p.s("brand");
    let mut out = json!({"clipflow_export": 1, "created_at": chrono::Utc::now().to_rfc3339()});
    if has("settings") {
        let mut s = settings::all(&eng.db)?;
        for k in LOCAL { s.as_object_mut().unwrap().remove(*k); }
        out["settings"] = s;
    }
    if has("brands") { out["brands"] = json!(eng.db.all(&format!("SELECT {BRAND_COLS} FROM brands WHERE archived=0 AND (?1='' OR id=?1)"), &[&brand])?); }
    if has("sources") { out["sources"] = json!(eng.db.all("SELECT s.brand_id,b.name brand_name,s.kind,s.name,s.url,s.external_id,s.folder,s.enabled,s.rights,s.rights_note,s.interval_min FROM sources s JOIN brands b ON b.id=s.brand_id WHERE (?1='' OR s.brand_id=?1)", &[&brand])?); }
    if has("business") {
        out["business"] = json!({
            "sponsors": eng.db.all("SELECT * FROM sponsors", &[])?, "deals": eng.db.all("SELECT d.*,b.name brand_name FROM deals d LEFT JOIN brands b ON b.id=d.brand_id", &[])?,
            "ledger": eng.db.all("SELECT l.*,b.name brand_name FROM ledger l LEFT JOIN brands b ON b.id=l.brand_id", &[])?, "events": eng.db.all("SELECT deal_id,ts,message FROM deal_events", &[])?,
        });
    }
    Ok(out)
}
pub fn export_file(eng: &Engine, p: &Value) -> Result<Vec<String>> {
    let d = PathBuf::from(p.need("dir", "A folder")?);
    if !d.is_dir() { return Err(Error::invalid("Choose a folder.")); }
    let st = stamp();
    let mut files = vec![];
    if p.s("format") == "csv" {
        for (name, sql) in [
            ("sponsors", "SELECT company Company,contact Contact,email Email,phone Phone,website Website,status Status,notes Notes FROM sponsors ORDER BY company"),
            ("campaigns", "SELECT s.company Company,d.title Campaign,b.name Brand,d.stage Stage,d.amount Amount,d.paid Paid,d.currency Currency,d.starts_on Starts,d.due_on 'Payment due',d.details Details FROM deals d JOIN sponsors s ON s.id=d.sponsor_id LEFT JOIN brands b ON b.id=d.brand_id ORDER BY d.created_at"),
            ("income-and-expenses", "SELECT l.date Date,l.type Type,l.category Category,l.description Description,b.name Brand,l.amount Amount,l.currency Currency FROM ledger l LEFT JOIN brands b ON b.id=l.brand_id ORDER BY l.date"),
        ] {
            let f = d.join(format!("clipflow-{name}-{st}.csv"));
            let cols: Vec<String> = eng.db.lock().prepare(sql)?.column_names().iter().map(|s| s.to_string()).collect();
            let mut out = std::fs::File::create(&f)?;
            out.write_all(b"\xEF\xBB\xBF")?; // lets Excel recognise the text encoding
            let mut w = csv::Writer::from_writer(out);
            let ce = |e: csv::Error| Error::permanent("file", "The file could not be written.").detail(e.to_string());
            w.write_record(&cols).map_err(ce)?;
            for r in eng.db.all(sql, &[])? {
                w.write_record(cols.iter().map(|c| match &r[c.as_str()] {
                    Value::Null => String::new(),
                    // Text that starts like a formula would run when opened in Excel.
                    Value::String(s) if s.starts_with(['=', '+', '-', '@', '\t']) => format!("'{s}"),
                    Value::String(s) => s.clone(), v => v.to_string() })).map_err(ce)?;
            }
            w.flush()?;
            files.push(f.to_string_lossy().into());
        }
        return Ok(files);
    }
    let f = d.join(format!("clipflow-export-{st}.json"));
    std::fs::write(&f, serde_json::to_string_pretty(&export(eng, p)?)?)?;
    files.push(f.to_string_lossy().into());
    Ok(files)
}

/// `apply=false` only reports what would change.
pub fn import(eng: &Engine, path: &str, apply: bool) -> Result<Value> {
    let mut s = String::new();
    std::fs::File::open(path).map_err(|_| Error::invalid("That file could not be opened."))?.take(50_000_000).read_to_string(&mut s).map_err(|_| Error::invalid("That is not a Clipflow export."))?;
    let v: Value = serde_json::from_str(&s).map_err(|_| Error::invalid("That is not a Clipflow export."))?;
    if v.n("clipflow_export") != 1 { return Err(Error::invalid("That is not a Clipflow export, or it was made by a newer version.")); }
    let arr = |x: &Value| x.as_array().cloned().unwrap_or_default();
    let mut plan: Vec<Value> = vec![];
    let mut ids: Map<String, Value> = Map::new(); // brand id in the file -> brand id here
    if let Some(st) = v["settings"].as_object() {
        let cur = settings::all(&eng.db)?;
        let mut patch = json!({});
        for (k, x) in st { if !LOCAL.contains(&k.as_str()) && cur.get(k).is_some() && cur[k] != *x { patch[k] = x.clone(); } }
        let n = patch.as_object().unwrap().len();
        plan.push(json!({"what": "Settings", "text": if n == 0 { "No differences".into() } else { format!("{n} settings change") }}));
        if apply && n > 0 { settings::update(eng, &patch)?; }
    }
    let here = eng.db.all("SELECT id,name FROM brands", &[])?;
    let find = |b: &Value| here.iter().find(|h| h.s("name").eq_ignore_ascii_case(&b.s("name"))).map(|h| h.s("id"));
    for b in arr(&v["brands"]) {
        let ex = find(&b);
        plan.push(json!({"what": "Brand", "text": format!("{}: {}", b.s("name"), if ex.is_some() { "settings are updated" } else { "added" })}));
        if apply {
            let mut p = b.clone();
            let o = p.as_object_mut().unwrap();
            let old = o.remove("id").unwrap_or(Value::Null);
            // Permission to publish without asking is never imported.
            if o.get("mode") == Some(&json!("automatic")) { o.insert("mode".into(), json!("manual")); }
            if let Some(x) = ex { o.insert("id".into(), json!(x)); }
            for k in ["autopilot"] { if let Some(n) = o.get(k).and_then(|x| x.as_i64()) { o.insert(k.into(), json!(n != 0)); } }
            let saved = crate::brands::save(eng, &p)?;
            if let Some(k) = old.as_str() { ids.insert(k.into(), saved["id"].clone()); }
        }
    }
    let brand_of = |r: &Value, ids: &Map<String, Value>| -> Result<Option<String>> {
        if let Some(x) = r.os("brand_id").and_then(|k| ids.get(&k).and_then(|x| x.as_str().map(String::from))) { return Ok(Some(x)); }
        Ok(match r.os("brand_name") { Some(n) => eng.db.one("SELECT id FROM brands WHERE name=?1 COLLATE NOCASE", &[&n])?.map(|b| b.s("id")), None => None })
    };
    let (mut add, mut skip) = (0, 0);
    let incoming: Vec<String> = arr(&v["brands"]).iter().map(|b| b.s("name").to_lowercase()).collect();
    for r in arr(&v["sources"]) {
        let b = brand_of(&r, &ids)?;
        if b.is_none() && (apply || !incoming.contains(&r.s("brand_name").to_lowercase())) { skip += 1; continue; }
        let dup = match &b { Some(b) => eng.db.int("SELECT count(*) FROM sources WHERE brand_id=?1 AND url=?2", &[b, &r.s("url")])? > 0, None => false };
        if dup { skip += 1; continue; }
        add += 1;
        if apply {
            let rights = r.os("rights").filter(|x| crate::sources::RIGHTS.contains(&x.as_str())).unwrap_or("unknown".into());
            eng.db.run("INSERT OR IGNORE INTO sources(id,brand_id,kind,name,url,external_id,folder,enabled,rights,rights_note,interval_min,next_check_at,created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?12)",
                &[&id(), &b, &r.s("kind"), &r.s("name"), &r.s("url"), &r.os("external_id"), &r.s("folder"), &r.b("enabled"), &rights, &r.s("rights_note"), &r.n("interval_min").clamp(15, 10080), &now()])?;
        }
    }
    if v.get("sources").is_some() { plan.push(json!({"what": "Sources", "text": format!("{add} added, {skip} skipped (already here, or their brand is missing)")})); }
    if let Some(bz) = v.get("business") {
        let mut counts = vec![];
        for (table, label, cols) in [
            ("sponsors", "sponsors", &["id", "company", "contact", "email", "phone", "website", "status", "notes", "created_at", "updated_at"][..]),
            ("deals", "campaigns", &["id", "sponsor_id", "brand_id", "title", "stage", "details", "amount", "currency", "paid", "starts_on", "due_on", "created_at", "updated_at"][..]),
            ("ledger", "income and expense entries", &["id", "brand_id", "deal_id", "type", "category", "description", "amount", "currency", "date", "created_at"][..]),
        ] {
            let mut n = 0;
            for r in arr(&bz[table]) {
                if r.s("id").is_empty() || eng.db.int(&format!("SELECT count(*) FROM {table} WHERE id=?1"), &[&r.s("id")])? > 0 { continue; }
                n += 1;
                if !apply { continue; }
                let mut r = r.clone();
                if r.get("brand_id").is_some() { r["brand_id"] = json!(brand_of(&r, &ids)?); }
                let vals: Vec<Box<dyn rusqlite::ToSql>> = cols.iter().map(|c| -> Box<dyn rusqlite::ToSql> { match &r[*c] { Value::Null => Box::new(None::<String>), Value::Number(x) if x.is_i64() => Box::new(x.as_i64()), Value::Number(x) => Box::new(x.as_f64()), Value::String(s) => Box::new(s.clone()), o => Box::new(o.to_string()) } }).collect();
                let refs: Vec<&dyn rusqlite::ToSql> = vals.iter().map(|b| b.as_ref()).collect();
                let q = (1..=cols.len()).map(|i| format!("?{i}")).collect::<Vec<_>>().join(",");
                eng.db.run(&format!("INSERT INTO {table}({}) VALUES({q})", cols.join(",")), &refs)?;
                if table == "deals" { for e in arr(&bz["events"]).iter().filter(|e| e.s("deal_id") == r.s("id")) { eng.db.run("INSERT INTO deal_events(deal_id,ts,message) VALUES(?1,?2,?3)", &[&r.s("id"), &e.n("ts"), &e.s("message")])?; } }
            }
            counts.push(format!("{n} {label}"));
        }
        plan.push(json!({"what": "Business records", "text": format!("New: {}", counts.join(", "))}));
    }
    if plan.is_empty() { return Err(Error::invalid("There is nothing to import in that file.")); }
    if apply { eng.log("success", &Ctx::default(), "Import finished", None); eng.changed(&["all"]); }
    Ok(json!({"changes": plan, "applied": apply}))
}

// ---------- tidying ----------

/// Removes source downloads and replaced renders after the owner's chosen time. Never current videos or history.
pub async fn cleanup_job(cx: JobCtx) -> Result<()> {
    let eng = &cx.eng;
    cx.stage("cleanup", "Looking for files that are no longer needed")?;
    let mut freed = 0u64;
    let mut gone = |p: &Path| { if let Ok(m) = std::fs::metadata(p) { if std::fs::remove_file(p).is_ok() { freed += m.len(); } } };
    let days = settings::num(&eng.db, "retention_days");
    let cut = now() - days * 86_400_000;
    let busy: Vec<String> = eng.db.all("SELECT coalesce(p.item_id,j.item_id) i FROM jobs j LEFT JOIN projects p ON p.id=j.project_id WHERE j.state IN ('queued','running','waiting','paused','failed')", &[])?.iter().map(|r| r.s("i")).collect();
    if days > 0 {
        for f in std::fs::read_dir(eng.media_sub("sources")?)?.flatten() {
            let id = f.file_name().to_string_lossy().split('.').next().unwrap_or("").to_string();
            if busy.contains(&id) { continue; }
            let pending = eng.db.int("SELECT count(*) FROM projects WHERE item_id=?1 AND status IN ('processing','review','approved','scheduled','failed')", &[&id])?;
            let t = f.metadata()?.modified()?.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(i64::MAX);
            if pending == 0 && t < cut { gone(&f.path()); }
        }
    }
    // Songs can be fetched again at any time.
    for f in std::fs::read_dir(eng.media_sub("music")?)?.flatten() {
        let old = f.metadata()?.modified()?.elapsed().map(|e| e.as_secs() > 60 * 86_400).unwrap_or(false);
        if old && f.path().extension().map(|e| e == "mp3" || e == "part").unwrap_or(false) { gone(&f.path()); }
    }
    let rd = settings::num(&eng.db, "retention_renders");
    if rd > 0 {
        let rows = eng.db.all("SELECT v.id,v.video_path FROM versions v JOIN projects p ON p.id=v.project_id WHERE v.video_path IS NOT NULL AND v.id<>p.current_version_id AND v.created_at<?1
            AND NOT EXISTS(SELECT 1 FROM versions c WHERE c.id=p.current_version_id AND c.video_path=v.video_path)", &[&(now() - rd * 86_400_000)])?;
        for v in rows { gone(Path::new(&v.s("video_path"))); eng.db.run("UPDATE versions SET video_path=NULL WHERE id=?1", &[&v.s("id")])?; }
    }
    // Leftovers of renders that were cancelled long ago.
    for f in std::fs::read_dir(eng.media_sub("work")?)?.flatten() {
        let old = f.metadata()?.modified()?.elapsed().map(|e| e.as_secs() > 3 * 86_400).unwrap_or(false);
        if old { if f.path().is_dir() { let _ = std::fs::remove_dir_all(f.path()); } else { gone(&f.path()); } }
    }
    eng.db.run("DELETE FROM activity WHERE ts<?1 AND project_id IS NULL", &[&(now() - 90 * 86_400_000)])?;
    eng.db.run("DELETE FROM notifications WHERE ts<?1", &[&(now() - 60 * 86_400_000)])?;
    eng.db.run("DELETE FROM jobs WHERE state IN ('done','cancelled','dismissed') AND created_at<?1", &[&(now() - 60 * 86_400_000)])?;
    if freed > 0 { cx.note(&format!("Freed {:.0} MB", freed as f64 / 1e6)); }
    Ok(())
}

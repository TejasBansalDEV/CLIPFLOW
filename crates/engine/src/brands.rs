use crate::{engine::{Ctx, Engine}, error::{Error, Result}, util::*};
use serde_json::{json, Value};

pub fn default_edit() -> Value {
    json!({
        "min_s": 20, "max_s": 55, "aspect": "9:16", "reframe": "auto",
        "caption_style": "box-white", "caption_pos": "lower", "font": "Montserrat", "caps": false, "animate": true,
        "hook": true, "context_card": true, "trim_silence": true, "transition": "punch", "enhance": true,
        "progress_bar": false, "profile": "full", "clips_per_video": 2, "music": "auto", "text_posts": "few"
    })
}
pub fn edit_prefs(brand: &Value) -> Value {
    let mut e = default_edit();
    if let Some(o) = brand["edit"].as_object() { for (k, v) in o { e[k] = v.clone(); } }
    e
}
pub fn get(eng: &Engine, id: &str) -> Result<Value> {
    let mut b = eng.db.one("SELECT * FROM brands WHERE id=?1", &[&id])?.ok_or_else(|| Error::not_found("brand"))?;
    b["edit"] = edit_prefs(&b);
    Ok(b)
}
pub fn list(eng: &Engine, archived: bool) -> Result<Vec<Value>> {
    let mut v = eng.db.all("SELECT b.*,
        (SELECT count(*) FROM sources s WHERE s.brand_id=b.id) sources,
        (SELECT count(*) FROM projects p WHERE p.brand_id=b.id AND p.status='review') waiting,
        (SELECT count(*) FROM posts q WHERE q.brand_id=b.id AND q.status IN ('scheduled','uploading','platform_scheduled')) upcoming,
        (SELECT min(scheduled_at) FROM posts q WHERE q.brand_id=b.id AND q.status IN ('scheduled','uploading','platform_scheduled')) next_post_at,
        (SELECT count(*) FROM posts q WHERE q.brand_id=b.id AND q.status='published') published,
        (SELECT json_group_array(json_object('id',a.id,'platform',a.platform,'name',a.name,'status',a.status)) FROM accounts a WHERE a.brand_id=b.id) accounts_json
        FROM brands b WHERE b.archived=?1 ORDER BY b.created_at", &[&archived])?;
    for b in v.iter_mut() { b["edit"] = edit_prefs(b); }
    Ok(v)
}

fn validate(p: &Value) -> Result<()> {
    for (k, opts) in [("music", ["auto", "all", "off"]), ("text_posts", ["few", "mixed", "none"])] { if let Some(v) = p["edit"].os(k) { if !opts.contains(&v.as_str()) { return Err(Error::invalid("Choose one of the listed options.")); } } }
    if let Some(n) = p.get("name") { if n.as_str().map(|s| s.trim().is_empty() || s.chars().count() > 60).unwrap_or(true) { return Err(Error::invalid("Give the brand a name of up to 60 characters.")); } }
    if let Some(m) = p.os("mode") { if !["manual", "scheduled", "automatic"].contains(&m.as_str()) { return Err(Error::invalid("Choose a publishing mode.")); } }
    if let Some(t) = p.os("timezone") { t.parse::<chrono_tz::Tz>().map_err(|_| Error::invalid("Choose a valid time zone."))?; }
    if let Some(s) = p.get("slots").and_then(|v| v.as_array()) {
        for x in s {
            let ok = x["days"].as_array().map(|d| !d.is_empty() && d.iter().all(|n| n.as_i64().map(|n| (0..=6).contains(&n)).unwrap_or(false))).unwrap_or(false)
                && chrono::NaiveTime::parse_from_str(&x.s("time"), "%H:%M").is_ok();
            if !ok { return Err(Error::invalid("Each posting time needs a time and at least one day.")); }
        }
    }
    for (k, a, b, label) in [("min_score", 0, 100, "The minimum score"), ("daily_production", 0, 20, "Videos per day"), ("auto_daily_limit", 1, 20, "The daily publishing limit")] {
        if let Some(n) = p.get(k) { if !n.as_i64().map(|n| n >= a && n <= b).unwrap_or(false) { return Err(Error::invalid(format!("{label} must be between {a} and {b}."))); } }
    }
    if let Some(e) = p.get("edit") {
        let (a, b) = (e.of("min_s").unwrap_or(20.0), e.of("max_s").unwrap_or(55.0));
        if a < 5.0 || b > 180.0 || a >= b { return Err(Error::invalid("Video length must be between 5 and 180 seconds, with the minimum below the maximum.")); }
    }
    if p.s("mode") == "automatic" && !p.b("auto_permission") {
        return Err(Error::invalid("Automatic Mode publishes without asking you. Turn on the publishing permission to use it."));
    }
    Ok(())
}

const FIELDS: &[&str] = &["name", "handle", "image_path", "color", "niche", "audience", "personality", "instructions", "mode", "auto_permission", "auto_daily_limit", "autopilot", "min_score", "daily_production", "timezone", "slots", "edit", "platforms", "archived"];
const COLORS: &[&str] = &["#338ced", "#e76624", "#00a888", "#e24d8b", "#9887ef", "#0aac23", "#eb6263", "#d28e05"];

pub fn save(eng: &Engine, p: &Value) -> Result<Value> {
    let id = match p.os("id") {
        Some(id) => {
            // Check mode and permission together, using stored values for whatever isn't in the patch.
            let mut merged = get(eng, &id)?;
            merged["auto_permission"] = json!(merged.b("auto_permission"));
            for (k, v) in p.as_object().unwrap() { if k == "edit" { for (a, b) in v.as_object().into_iter().flatten() { merged["edit"][a] = b.clone(); } } else { merged[k] = v.clone(); } }
            validate(&merged)?;
            id
        }
        None => {
            p.need("name", "A brand name")?;
            validate(p)?;
            let id = id();
            let n = eng.db.int("SELECT count(*) FROM brands", &[])? as usize;
            let tz = iana_time_zone::get_timezone().ok().filter(|t| t.parse::<chrono_tz::Tz>().is_ok()).unwrap_or_else(|| "UTC".into());
            eng.db.run("INSERT INTO brands(id,name,color,timezone,edit_json,slots_json,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?7)",
                &[&id, &p.s("name").trim(), &COLORS[n % COLORS.len()], &tz, &default_edit().to_string(), &json!([{"days":[1,3,5],"time":"18:00"}]).to_string(), &now()])?;
            eng.log("info", &Ctx { brand: Some(id.clone()), ..Default::default() }, &format!("Brand created: {}", p.s("name")), None);
            id
        }
    };
    for f in FIELDS {
        let Some(v) = p.get(*f) else { continue };
        match *f {
            "slots" | "platforms" => { eng.db.run(&format!("UPDATE brands SET {f}_json=?2 WHERE id=?1"), &[&id, &v.to_string()])?; }
            "edit" => {
                let mut e = get(eng, &id)?["edit"].clone();
                for (a, b) in v.as_object().into_iter().flatten() { if e.get(a).is_some() { e[a] = b.clone(); } }
                eng.db.run("UPDATE brands SET edit_json=?2 WHERE id=?1", &[&id, &e.to_string()])?;
            }
            "image_path" => {
                let src = v.as_str().unwrap_or("");
                let stored = if src.is_empty() { String::new() } else { import_image(eng, &id, src)? };
                eng.db.run("UPDATE brands SET image_path=?2 WHERE id=?1", &[&id, &stored])?;
            }
            "auto_permission" | "autopilot" | "archived" => { eng.db.run(&format!("UPDATE brands SET {f}=?2 WHERE id=?1"), &[&id, &p.b(f)])?; }
            "auto_daily_limit" | "min_score" | "daily_production" => { eng.db.run(&format!("UPDATE brands SET {f}=?2 WHERE id=?1"), &[&id, &p.n(f)])?; }
            _ => { eng.db.run(&format!("UPDATE brands SET {f}=?2 WHERE id=?1"), &[&id, &v.as_str().unwrap_or("").trim()])?; }
        }
    }
    eng.db.run("UPDATE brands SET updated_at=?2 WHERE id=?1", &[&id, &now()])?;
    eng.changed(&["brands"]);
    get(eng, &id)
}

fn import_image(eng: &Engine, id: &str, src: &str) -> Result<String> {
    let p = std::path::Path::new(src);
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    if !["png", "jpg", "jpeg", "webp"].contains(&ext.as_str()) { return Err(Error::invalid("Choose a PNG, JPG or WebP picture.")); }
    let meta = std::fs::metadata(p).map_err(|_| Error::invalid("That picture could not be opened."))?;
    if meta.len() > 15_000_000 { return Err(Error::invalid("Choose a picture smaller than 15 MB.")); }
    let dir = eng.cfg.data_dir.join("brand-images");
    std::fs::create_dir_all(&dir)?;
    let dst = dir.join(format!("{id}-{}.{ext}", now()));
    if p != dst { std::fs::copy(p, &dst)?; }
    Ok(dst.to_string_lossy().into())
}

pub fn delete(eng: &Engine, id: &str, confirm: &str) -> Result<()> {
    let b = get(eng, id)?;
    if confirm.trim() != b.s("name") { return Err(Error::invalid("Type the brand name exactly to delete it.")); }
    let live = eng.db.int("SELECT count(*) FROM posts WHERE brand_id=?1 AND status IN ('uploading','publishing','platform_scheduled','needs_verification')", &[&id])?;
    if live > 0 { return Err(Error::invalid("This brand still has posts on their way out. Cancel or verify them first.")); }
    for j in eng.db.all("SELECT id FROM jobs WHERE brand_id=?1 AND state IN ('queued','waiting','paused','running')", &[&id])? { let _ = crate::jobs::control(eng, &j.s("id"), "cancel"); }
    eng.db.run("DELETE FROM brands WHERE id=?1", &[&id])?;
    eng.log("info", &Ctx::default(), &format!("Brand deleted: {}. Finished video files were left in the media folder.", b.s("name")), None);
    eng.changed(&["brands", "sources", "items", "projects", "posts"]);
    Ok(())
}

use crate::{db::Db, engine::Engine, error::{Error, Result}, util::*};
use serde_json::{json, Value};

pub fn defaults() -> Value {
    json!({
        "theme": "dark", "media_dir": "", "render_when": "always", "downloader": false,
        "retention_days": 14, "retention_renders": 30, "catchup_gap_min": 45, "monthly_cap": 0, "currency": "USD",
        "transcription": "cloud", "whisper_model": "base", "trends_region": "auto",
        "backup_every": "daily", "backup_dir": "", "backup_keep": 7, "backup_videos": false,
        "close_to_tray": true, "autostart": false, "desktop_notifications": true, "paused": false,
        "onboarding": {"done": false, "step": 0, "skipped": []},
        "google_client_id": "", "meta_app_id": "", "meta_config_id": "",
    })
}
pub fn seed(db: &Db) -> Result<()> {
    for (k, v) in defaults().as_object().unwrap() {
        db.run("INSERT OR IGNORE INTO settings(key,value) VALUES(?1,?2)", &[k, &v.to_string()])?;
    }
    for (m, i, o) in [("claude-opus-5-6", 4.0, 20.0), ("claude-sonnet-5-6", 2.0, 10.0), ("claude-haiku-5-5", 0.1, 0.5)] {
        db.run("INSERT OR IGNORE INTO prices(model,input,output) VALUES(?1,?2,?3)", &[&m, &i, &o])?;
    }
    Ok(())
}
pub fn all(db: &Db) -> Result<Value> {
    let mut out = defaults();
    for r in db.all("SELECT key, value AS value_json FROM settings", &[])? {
        if out.get(r.s("key")).is_some() { out[r.s("key")] = r["value"].clone(); }
    }
    Ok(out)
}
pub fn text(db: &Db, k: &str) -> String { db.setting(k).and_then(|v| v.as_str().map(String::from)).unwrap_or_default() }
pub fn num(db: &Db, k: &str) -> i64 { db.setting(k).and_then(|v| v.as_f64()).or_else(|| defaults()[k].as_f64()).unwrap_or(0.0) as i64 }
pub fn flag(db: &Db, k: &str) -> bool { db.setting(k).and_then(|v| v.as_bool()).unwrap_or(false) }

pub fn update(eng: &Engine, patch: &Value) -> Result<Value> {
    let def = defaults();
    let obj = patch.as_object().ok_or_else(|| Error::invalid("Nothing to save."))?;
    for (k, v) in obj {
        let d = def.get(k).ok_or_else(|| Error::invalid(format!("Unknown setting “{k}”.")))?;
        let same = matches!((d, v), (Value::Bool(_), Value::Bool(_)) | (Value::Number(_), Value::Number(_)) | (Value::String(_), Value::String(_)) | (Value::Object(_), Value::Object(_)));
        if !same { return Err(Error::invalid(format!("That value doesn't fit the setting “{k}”."))); }
        let one_of = |opts: &[&str]| if opts.contains(&v.as_str().unwrap_or("")) { Ok(()) } else { Err(Error::invalid(format!("That value doesn't fit the setting “{k}”."))) };
        let range = |a: f64, b: f64, what: &str| { let x = v.as_f64().unwrap_or(-1.0); if x >= a && x <= b { Ok(()) } else { Err(Error::invalid(format!("{what} must be between {a} and {b}."))) } };
        match k.as_str() {
            "theme" => one_of(&["dark", "light"])?,
            "render_when" => one_of(&["always", "window_closed"])?,
            "transcription" => one_of(&["cloud", "local"])?,
            "whisper_model" => one_of(&["tiny", "base", "small"])?,
            "trends_region" => if !v.as_str().map(|s| s == "auto" || s == "off" || s.len() == 2 && s.chars().all(|c| c.is_ascii_uppercase())).unwrap_or(false) { return Err(Error::invalid("Choose one of the listed countries.")) },
            "backup_every" => one_of(&["daily", "weekly", "off"])?,
            "retention_days" => range(0.0, 365.0, "Days to keep downloads")?,
            "retention_renders" => range(0.0, 365.0, "Days to keep old versions")?,
            "catchup_gap_min" => range(0.0, 1440.0, "The gap between late posts")?,
            "backup_keep" => range(1.0, 100.0, "The number of backups to keep")?,
            "monthly_cap" => range(0.0, 1e6, "The monthly limit")?,
            "currency" => if v.as_str().map(|s| s.len() == 3 && s.chars().all(|c| c.is_ascii_uppercase())) != Some(true) { return Err(Error::invalid("Use a three-letter currency code such as USD or INR.")) },
            "media_dir" | "backup_dir" => {
                let p = v.as_str().unwrap_or("");
                if !p.is_empty() {
                    std::fs::create_dir_all(p).and_then(|_| { let t = std::path::Path::new(p).join(".clipflow-test"); std::fs::write(&t, b"ok")?; std::fs::remove_file(t) })
                        .map_err(|_| Error::invalid("Clipflow can't write to that folder. Choose another one."))?;
                }
            }
            _ => {}
        }
    }
    for (k, v) in obj { eng.db.set_setting(k, v)?; }
    eng.changed(&["settings"]);
    eng.wake.notify_one();
    all(&eng.db)
}

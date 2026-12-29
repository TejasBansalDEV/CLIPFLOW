//! Posting slots, the calendar, and the clock that starts periodic work.
use crate::{brands, engine::Engine, error::{Error, Result}, jobs::{self, NewJob}, projects, settings, util::*};
use chrono::{DateTime, Datelike, Duration as Days, LocalResult, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;
use serde_json::{json, Value};
use std::{sync::{atomic::Ordering, Arc}, time::Duration};

pub const ACTIVE: &str = "('scheduled','uploading','platform_scheduled','publishing','published','needs_verification','locked','failed')";

/// Posting times of a brand after `from`, in its own time zone, correct across clock changes.
pub fn slots_after(brand: &Value, from: DateTime<Utc>, days: i64) -> Vec<i64> {
    let tz: Tz = brand.s("timezone").parse().unwrap_or(chrono_tz::UTC);
    let first = from.with_timezone(&tz).date_naive();
    let mut out = vec![];
    for d in 0..=days {
        let date = first + Days::days(d);
        let wd = date.weekday().num_days_from_sunday() as i64;
        for s in brand["slots"].as_array().into_iter().flatten() {
            if !s["days"].as_array().map(|a| a.iter().any(|x| x.as_i64() == Some(wd))).unwrap_or(false) { continue; }
            let Ok(t) = NaiveTime::parse_from_str(&s.s("time"), "%H:%M") else { continue };
            let at = match tz.from_local_datetime(&date.and_time(t)) {
                LocalResult::Single(x) => x, LocalResult::Ambiguous(a, _) => a,
                // The clock skips this time today; post an hour later.
                LocalResult::None => match tz.from_local_datetime(&(date.and_time(t) + Days::hours(1))).earliest() { Some(x) => x, None => continue },
            }.with_timezone(&Utc);
            if at > from { out.push(at.timestamp_millis()); }
        }
    }
    out.sort();
    out.dedup();
    out
}
pub fn free_slots(eng: &Engine, brand: &Value, n: usize) -> Result<Vec<i64>> {
    let taken: Vec<i64> = eng.db.all(&format!("SELECT DISTINCT scheduled_at FROM posts WHERE brand_id=?1 AND scheduled_at>?2 AND status IN {ACTIVE}"), &[&brand.s("id"), &(now() - 3_600_000)])?.iter().map(|r| r.n("scheduled_at")).collect();
    Ok(slots_after(brand, Utc::now() + Days::minutes(10), 120).into_iter().filter(|s| !taken.iter().any(|t| (t - s).abs() < 10 * 60_000)).take(n).collect())
}

/// How many different videos of a brand go out on the same local day as `at`.
pub fn same_day(eng: &Engine, brand: &Value, at: i64, except: &str) -> Result<i64> {
    let tz: Tz = brand.s("timezone").parse().unwrap_or(chrono_tz::UTC);
    let day = |t: i64| Utc.timestamp_millis_opt(t).unwrap().with_timezone(&tz).date_naive();
    let rows = eng.db.all("SELECT project_id,scheduled_at FROM posts WHERE brand_id=?1 AND project_id<>?2 AND status IN ('scheduled','uploading','platform_scheduled','publishing','published','needs_verification') AND abs(scheduled_at-?3)<172800000", &[&brand.s("id"), &except, &at])?;
    let set: std::collections::HashSet<String> = rows.iter().filter(|r| day(r.n("scheduled_at")) == day(at)).map(|r| r.s("project_id")).collect();
    Ok(set.len() as i64)
}

/// Puts an approved video in the calendar for each chosen account.
pub fn place(eng: &Engine, pid: &str, at: &Value, accounts: Option<&Value>) -> Result<Vec<String>> {
    let p = projects::get(eng, pid)?;
    let b = brands::get(eng, &p.s("brand_id"))?;
    let chosen: Option<Vec<String>> = accounts.and_then(|a| a.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect());
    let accs: Vec<Value> = eng.db.all("SELECT * FROM accounts WHERE brand_id=?1", &[&b.s("id")])?.into_iter()
        .filter(|a| chosen.as_ref().map(|c| c.contains(&a.s("id"))).unwrap_or(true)).collect();
    if accs.is_empty() { return Err(Error::invalid("Approved, but this brand has no connected account to publish to. Connect one in Integrations, then schedule the video.")); }
    let accs: Vec<Value> = accs.into_iter().filter(crate::oauth::can_post).collect();
    if accs.is_empty() { return Err(Error::invalid("Your Meta app isn't allowed to post to this account yet. Integrations shows which permission is missing.")); }
    let when = if at == "next" {
        *free_slots(eng, &b, 1)?.first().ok_or_else(|| Error::invalid("Approved, but this brand has no free posting time. Add posting times in the brand's settings."))?
    } else if at == "now" { now() } else {
        let t = at.as_i64().ok_or_else(|| Error::invalid("Choose a date and time."))?;
        check_time(t)?;
        t
    };
    let v = projects::current(eng, &p)?;
    let mut out = vec![];
    for a in accs {
        let id = id();
        let n = eng.db.run("INSERT OR IGNORE INTO posts(id,project_id,brand_id,account_id,platform,scheduled_at,content_hash,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?8)",
            &[&id, &pid, &b.s("id"), &a.s("id"), &a.s("platform"), &when, &v.os("content_hash"), &now()])?;
        if n > 0 { out.push(id); }
    }
    if out.is_empty() { return Err(Error::invalid("This video is already in the calendar for those accounts.")); }
    projects::sync_status(eng, pid)?;
    eng.changed(&["posts", "projects"]);
    eng.wake.notify_one();
    tick_posts(eng)?;
    Ok(out)
}
fn check_time(t: i64) -> Result<()> {
    if t < now() - 60_000 { return Err(Error::invalid("Choose a time in the future.")); }
    if t > now() + 366 * 86_400_000 { return Err(Error::invalid("Choose a time within the next year.")); }
    Ok(())
}

pub fn move_post(eng: &Engine, id: &str, t: i64) -> Result<()> {
    check_time(t)?;
    let p = eng.db.one("SELECT * FROM posts WHERE id=?1", &[&id])?.ok_or_else(|| Error::not_found("post"))?;
    match p.s("status").as_str() {
        // The upload already exists there, with its own release time.
        "scheduled" | "failed" if p.s("platform") == "youtube" && p.os("remote_id").is_some() => return crate::publish::queue_remote(eng, &p, json!({"action": "move", "at": t})),
        "scheduled" | "failed" => {
            eng.db.run("UPDATE posts SET scheduled_at=?2,status='scheduled',last_error=NULL,last_hint=NULL,updated_at=?3 WHERE id=?1", &[&id, &t, &now()])?;
            eng.db.run("UPDATE jobs SET state='dismissed' WHERE post_id=?1 AND state='failed'", &[&id])?;
        }
        "platform_scheduled" => return crate::publish::queue_remote(eng, &p, json!({"action": "move", "at": t})),
        "published" => return Err(Error::invalid("This post is already published.")),
        _ => return Err(Error::invalid("This post is being published right now, so it can't be moved.")),
    }
    projects::sync_status(eng, &p.s("project_id"))?;
    eng.changed(&["posts"]);
    tick_posts(eng)
}
pub fn cancel_post(eng: &Engine, id: &str) -> Result<()> {
    let p = eng.db.one("SELECT * FROM posts WHERE id=?1", &[&id])?.ok_or_else(|| Error::not_found("post"))?;
    match p.s("status").as_str() {
        "scheduled" | "failed" => {
            // Something may already exist on the platform from an earlier attempt.
            if p.os("remote_id").is_some() { return crate::publish::queue_remote(eng, &p, json!({"action": "withdraw"})); }
            eng.db.run("UPDATE posts SET status='cancelled',updated_at=?2 WHERE id=?1", &[&id, &now()])?;
            eng.db.run("UPDATE jobs SET state='dismissed' WHERE post_id=?1 AND state IN ('failed','queued','waiting')", &[&id])?;
        }
        "platform_scheduled" => return crate::publish::queue_remote(eng, &p, json!({"action": "withdraw"})),
        "published" => return Err(Error::invalid("This post is already published. Remove it on the platform itself.")),
        _ => return Err(Error::invalid("This post is being published right now. Wait a moment, then check it.")),
    }
    projects::sync_status(eng, &p.s("project_id"))?;
    eng.changed(&["posts", "projects"]);
    Ok(())
}

/// Gives every approved video without a date the next free posting times.
pub fn fill(eng: &Engine, brand: &str, days: i64) -> Result<Value> {
    let b = brands::get(eng, brand)?;
    let ps = eng.db.all("SELECT id FROM projects p WHERE brand_id=?1 AND status='approved' AND NOT EXISTS(SELECT 1 FROM posts q WHERE q.project_id=p.id AND q.status<>'cancelled') ORDER BY created_at", &[&brand])?;
    let limit = now() + days.clamp(1, 366) * 86_400_000;
    let slots: Vec<i64> = free_slots(eng, &b, 400)?.into_iter().filter(|s| *s < limit).collect();
    let mut n = 0;
    for (p, s) in ps.iter().zip(&slots) { place(eng, &p.s("id"), &json!(s), None)?; n += 1; }
    Ok(json!({"scheduled": n, "left": ps.len() - n, "open_slots": slots.len() - n}))
}

pub fn calendar(eng: &Engine, from: i64, to: i64, brand: &str) -> Result<Value> {
    let posts = eng.db.all("SELECT q.id,q.project_id,q.brand_id,q.platform,q.status,q.scheduled_at,q.published_at,q.remote_url,q.last_error,q.last_hint,q.visibility,a.name account,p.title,p.status project_status,b.name brand_name,b.color brand_color,v.id version_id,v.thumb_path IS NOT NULL has_thumb
        FROM posts q JOIN projects p ON p.id=q.project_id JOIN brands b ON b.id=q.brand_id LEFT JOIN versions v ON v.id=p.current_version_id LEFT JOIN accounts a ON a.id=q.account_id
        WHERE q.status<>'cancelled' AND coalesce(q.published_at,q.scheduled_at)>=?1 AND coalesce(q.published_at,q.scheduled_at)<?2 AND (?3='' OR q.brand_id=?3) ORDER BY q.scheduled_at", &[&from, &to, &brand])?;
    let mut open = vec![];
    for b in brands::list(eng, false)? {
        if !brand.is_empty() && b.s("id") != brand { continue; }
        for s in free_slots(eng, &b, 200)? { if s >= from && s < to { open.push(json!({"brand_id": b.s("id"), "brand_name": b.s("name"), "brand_color": b.s("color"), "at": s})); } }
    }
    let side = |st: &str| eng.db.all("SELECT p.id,p.title,p.status,p.brand_id,b.name brand_name,b.color brand_color,v.id version_id,v.duration_s FROM projects p JOIN brands b ON b.id=p.brand_id LEFT JOIN versions v ON v.id=p.current_version_id WHERE p.status=?1 AND (?2='' OR p.brand_id=?2) AND NOT EXISTS(SELECT 1 FROM posts q WHERE q.project_id=p.id AND q.status<>'cancelled') ORDER BY p.created_at DESC LIMIT 50", &[&st, &brand]);
    Ok(json!({"posts": posts, "open": open, "unscheduled": side("approved")?, "pending": side("review")?, "drafts": side("processing")?}))
}

/// Starts publish jobs that are due.
pub fn tick_posts(eng: &Engine) -> Result<()> {
    let t = now();
    for p in eng.db.all("SELECT q.*,p.title,p.status project_status FROM posts q JOIN projects p ON p.id=q.project_id WHERE q.status='scheduled' ORDER BY q.scheduled_at", &[])? {
        // Platforms with their own scheduler get the video early, so the PC can be off at posting time.
        let native = match p.s("platform").as_str() { "youtube" => 365 * 86_400_000i64, "facebook" => 28 * 86_400_000, _ => 0 };
        let due = p.n("scheduled_at") <= t + native;
        if !due { continue; }
        if !["approved", "scheduled", "published"].contains(&p.s("project_status").as_str()) {
            if p.n("scheduled_at") <= t && p["last_error"].is_null() {
                eng.db.run("UPDATE posts SET last_error='The posting time passed while this video was waiting for your approval.',last_hint='Approve it and it goes out right away.' WHERE id=?1", &[&p.s("id")])?;
                eng.notify("warning", "A post is waiting for approval", &p.s("title"), "approval");
                eng.changed(&["posts"]);
            }
            continue;
        }
        if p.s("platform") == "instagram" {
            // After a break, late posts go out one by one with a gap instead of all at once.
            let gap = settings::num(&eng.db, "catchup_gap_min") * 60_000;
            let late = t - p.n("scheduled_at") > 5 * 60_000;
            let last = eng.db.int("SELECT max(coalesce(published_at,updated_at)) FROM posts WHERE account_id=?1 AND status IN ('published','publishing','uploading')", &[&p.s("account_id")])?;
            let busy = eng.db.int("SELECT count(*) FROM posts WHERE account_id=?1 AND status IN ('uploading','publishing')", &[&p.s("account_id")])? > 0
                || eng.db.int("SELECT count(*) FROM jobs j JOIN posts q ON q.id=j.post_id WHERE q.account_id=?1 AND q.id<>?2 AND j.kind='publish' AND j.state IN ('queued','running','waiting')", &[&p.s("account_id"), &p.s("id")])? > 0;
            if late && (busy || t - last < gap) { continue; }
        }
        let n = eng.db.int("SELECT count(*) FROM jobs WHERE post_id=?1 AND kind='publish' AND state IN ('queued','running','waiting','paused','failed')", &[&p.s("id")])?;
        if n > 0 { continue; }
        jobs::enqueue(eng, NewJob { kind: "publish", title: format!("Publish “{}” to {}", clip(&p.s("title"), 50), crate::publish::label(&p.s("platform"))), brand: p.os("brand_id"), project: p.os("project_id"), post: p.os("id"), dedupe: Some(format!("publish:{}", p.s("id"))), priority: 30, max_attempts: 6, ..Default::default() })?;
    }
    // Check that scheduled videos really appeared.
    for p in eng.db.all("SELECT q.*,p.title FROM posts q JOIN projects p ON p.id=q.project_id WHERE q.status='platform_scheduled' AND q.scheduled_at<?1", &[&(t - 3 * 60_000)])? { crate::publish::queue_verify(eng, &p)?; }
    Ok(())
}

pub async fn run_loop(eng: Arc<Engine>) {
    let mut slow = 0i64;
    loop {
        if eng.stopping.load(Ordering::Relaxed) { return; }
        if !eng.paused.load(Ordering::Relaxed) {
            let r = tick_sources(&eng).and_then(|_| tick_posts(&eng));
            if let Err(e) = r { eng.log("error", &Default::default(), "The scheduler hit a problem and will try again.", e.detail.as_deref()); }
            if now() - slow > 10 * 60_000 { slow = now(); let _ = tick_slow(&eng); }
        }
        tokio::time::sleep(Duration::from_millis(if eng.cfg.fast { 400 } else { 20_000 })).await;
    }
}
fn tick_sources(eng: &Engine) -> Result<()> {
    for s in eng.db.all("SELECT s.id FROM sources s JOIN brands b ON b.id=s.brand_id WHERE s.enabled=1 AND b.archived=0 AND s.next_check_at<=?1 ORDER BY s.next_check_at LIMIT 10", &[&now()])? {
        // Moves the clock forward now, so a slow check isn't queued twice.
        eng.db.run("UPDATE sources SET next_check_at=?2+max(interval_min,15)*60000 WHERE id=?1", &[&s.s("id"), &now()])?;
        crate::sources::queue_check(eng, &s.s("id"))?;
    }
    Ok(())
}
fn once_a_day(eng: &Engine, key: &str, hours: i64) -> bool {
    let k = format!("last:{key}");
    let last = eng.db.setting(&k).and_then(|v| v.as_i64()).unwrap_or(0);
    if now() - last < hours * 3_600_000 { return false; }
    eng.db.set_setting(&k, &json!(now())).is_ok()
}
fn tick_slow(eng: &Engine) -> Result<()> {
    for b in brands::list(eng, false)? {
        let id = b.s("id");
        crate::pipeline::autopilot(eng, &id)?;
        // Finds left unrated, for example after an update. A failed rating waits for the owner instead.
        if eng.db.int("SELECT EXISTS(SELECT 1 FROM items WHERE brand_id=?1 AND status='new') AND NOT EXISTS(SELECT 1 FROM jobs WHERE kind='score' AND brand_id=?1 AND state IN ('queued','waiting','running','paused','failed'))", &[&id])? > 0 { crate::pipeline::queue_scoring(eng, &id)?; }
    }
    if once_a_day(eng, "sync", 6) { 
        crate::analytics::queue_all(eng)?;
        for p in eng.db.all("SELECT * FROM posts WHERE status='locked'", &[])? { crate::publish::queue_verify(eng, &p)?; }
    }
    if once_a_day(eng, "cleanup", 24) { jobs::enqueue(eng, NewJob { kind: "cleanup", title: "Tidy up old downloads".into(), dedupe: Some("cleanup".into()), ..Default::default() })?; }
    let every = settings::text(&eng.db, "backup_every");
    if every != "off" && once_a_day(eng, "backup", if every == "weekly" { 168 } else { 24 }) { crate::backup::queue(eng)?; }
    crate::meta::warn_expiring(eng)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slots_respect_timezone_and_clock_changes() {
        let b = json!({"timezone": "America/New_York", "slots": [{"days": [0,1,2,3,4,5,6], "time": "18:00"}]});
        // Clocks go forward on 8 March 2026.
        let s = slots_after(&b, Utc.with_ymd_and_hms(2026, 3, 7, 0, 0, 0).unwrap(), 3);
        let h: Vec<String> = s.iter().take(3).map(|t| Utc.timestamp_millis_opt(*t).unwrap().format("%dT%H").to_string()).collect();
        assert_eq!(h, ["07T23", "08T22", "09T22"]);
        let gap = json!({"timezone": "America/New_York", "slots": [{"days": [0], "time": "02:30"}]});
        assert_eq!(slots_after(&gap, Utc.with_ymd_and_hms(2026, 3, 8, 0, 0, 0).unwrap(), 1).len(), 1);
        let k = json!({"timezone": "Asia/Kolkata", "slots": [{"days": [1], "time": "09:15"}]});
        let t = slots_after(&k, Utc.with_ymd_and_hms(2026, 6, 1, 0, 0, 0).unwrap(), 1);
        assert_eq!(Utc.timestamp_millis_opt(t[0]).unwrap().format("%H:%M").to_string(), "03:45");
    }
}

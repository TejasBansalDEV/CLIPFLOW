//! Real numbers from the platforms. Anything a platform doesn't report stays empty.
use crate::{engine::Engine, error::{Kind, Result}, jobs::{self, JobCtx, NewJob}, meta, util::*, youtube};
use serde_json::{json, Value};

pub fn queue_all(eng: &Engine) -> Result<()> {
    for a in eng.db.all("SELECT * FROM accounts WHERE status='connected'", &[])? {
        jobs::enqueue(eng, NewJob { kind: "sync", title: format!("Update numbers for {}", a.s("name")), brand: a.os("brand_id"), payload: json!({"account": a.s("id")}), dedupe: Some(format!("sync:{}", a.s("id"))), max_attempts: 3, ..Default::default() })?;
    }
    Ok(())
}
fn store(eng: &Engine, a: &Value, post: Option<&Value>, m: &Value) -> Result<()> {
    let day = chrono::Local::now().format("%Y-%m-%d").to_string();
    let pid = post.map(|p| p.s("id"));
    eng.db.run("DELETE FROM metrics WHERE account_id=?1 AND ifnull(post_id,'')=ifnull(?2,'') AND day=?3", &[&a.s("id"), &pid, &day])?;
    eng.db.run("INSERT INTO metrics(ts,day,account_id,brand_id,post_id,platform,views,likes,comments,shares,saves,reach,followers) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
        &[&now(), &day, &a.s("id"), &post.map(|p| p.s("brand_id")).or(a.os("brand_id")), &pid, &a.s("platform"), &m.on("views"), &m.on("likes"), &m.on("comments"), &m.on("shares"), &m.on("saves"), &m.on("reach"), &m.on("followers")])?;
    Ok(())
}
pub async fn sync_job(cx: JobCtx) -> Result<()> {
    let eng = &cx.eng;
    let Some(a) = eng.db.one("SELECT * FROM accounts WHERE id=?1", &[&cx.job["payload"].s("account")])? else { return Ok(()) };
    let acc = a.s("id");
    cx.stage("numbers", &format!("Getting numbers from {}", crate::publish::label(&a.s("platform"))))?;
    let posts = eng.db.all("SELECT id,brand_id,remote_id FROM posts WHERE account_id=?1 AND status='published' AND remote_id<>'' ORDER BY published_at DESC LIMIT 100", &[&acc])?;
    if a.s("platform") == "youtube" {
        store(eng, &a, None, &json!({"followers": youtube::channel_stats(eng, &acc).await?["followers"]}))?;
        let ids: Vec<String> = posts.iter().map(|p| p.s("remote_id")).collect();
        for (vid, m) in youtube::stats(eng, &acc, &ids).await? { if let Some(p) = posts.iter().find(|p| p.s("remote_id") == vid) { store(eng, &a, Some(p), &m)?; } }
    } else {
        let a = meta::learn(eng, &a).await?;
        match meta::followers(eng, &a).await {
            Ok(n) => store(eng, &a, None, &json!({"followers": n}))?,
            Err(e) if e.code == "permissions" => cx.warn("Meta doesn't share the follower count of this account.", None),
            Err(e) => return Err(e),
        }
        for p in &posts {
            if a.s("platform") == "instagram" && !meta::allowed(&a, "numbers") { cx.note("No statistics: your Meta app doesn't have that permission. Posting is not affected."); break; }
            cx.check()?;
            match meta::insights(eng, &a, &p.s("remote_id")).await {
                Ok(m) => store(eng, &a, Some(p), &m)?,
                Err(e) if e.code == "permissions" => { meta::refused(eng, &acc, "numbers")?; cx.warn("Meta doesn't share statistics with your app. Posting is not affected.", None); break; }
                Err(e) if e.kind == Kind::Permanent && e.code != "account_expired" => cx.warn("No numbers for one post yet.", Some(&e.message)),
                Err(e) => return Err(e),
            }
        }
    }
    eng.db.run("UPDATE accounts SET meta_json=json_set(meta_json,'$.synced_at',?2) WHERE id=?1", &[&acc, &now()])?;
    eng.changed(&["metrics", "accounts"]);
    Ok(())
}

/// The newest reading of each post.
const LATEST: &str = "SELECT m.* FROM metrics m JOIN (SELECT post_id,max(ts) t FROM metrics WHERE post_id IS NOT NULL GROUP BY post_id) l ON l.post_id=m.post_id AND l.t=m.ts";

pub fn report(eng: &Engine, brand: &str, days: i64) -> Result<Value> {
    let days = days.clamp(1, 730);
    let since = now() - days * 86_400_000;
    let day0 = (chrono::Local::now() - chrono::Duration::days(days)).format("%Y-%m-%d").to_string();
    let w = "q.status='published' AND q.published_at>=?1 AND (?2='' OR q.brand_id=?2)";
    let sums = "count(DISTINCT q.id) posts, sum(m.views) views, sum(m.likes) likes, sum(m.comments) comments, sum(m.shares) shares, sum(m.saves) saves, sum(m.reach) reach";
    Ok(json!({
        "totals": eng.db.one(&format!("SELECT {sums}, count(m.id) measured FROM posts q LEFT JOIN ({LATEST}) m ON m.post_id=q.id WHERE {w}"), &[&since, &brand])?,
        "platforms": eng.db.all(&format!("SELECT q.platform, {sums} FROM posts q LEFT JOIN ({LATEST}) m ON m.post_id=q.id WHERE {w} GROUP BY q.platform ORDER BY views DESC"), &[&since, &brand])?,
        "brands": eng.db.all(&format!("SELECT b.id,b.name,b.color, {sums} FROM posts q JOIN brands b ON b.id=q.brand_id LEFT JOIN ({LATEST}) m ON m.post_id=q.id WHERE {w} GROUP BY b.id ORDER BY views DESC"), &[&since, &brand])?,
        "best": eng.db.all(&format!("SELECT q.id,q.project_id,q.platform,q.remote_url,q.published_at,p.title,p.current_version_id version_id,b.name brand_name,b.color brand_color,m.views,m.likes,m.comments,m.shares FROM posts q JOIN projects p ON p.id=q.project_id JOIN brands b ON b.id=q.brand_id JOIN ({LATEST}) m ON m.post_id=q.id WHERE {w} AND m.views IS NOT NULL ORDER BY m.views DESC LIMIT 10"), &[&since, &brand])?,
        // Running totals per day, across all measured posts.
        "views_daily": eng.db.all("SELECT day, sum(views) views, sum(likes) likes FROM metrics WHERE post_id IS NOT NULL AND day>=?1 AND (?2='' OR brand_id=?2) GROUP BY day ORDER BY day", &[&day0, &brand])?,
        "followers": eng.db.all("SELECT m.day,m.followers,m.account_id,a.name,a.platform FROM metrics m JOIN accounts a ON a.id=m.account_id WHERE m.post_id IS NULL AND m.followers IS NOT NULL AND m.day>=?1 AND (?2='' OR a.brand_id=?2) ORDER BY m.day", &[&day0, &brand])?,
        "published_daily": eng.db.all(&format!("SELECT date(q.published_at/1000,'unixepoch','localtime') day, count(*) n FROM posts q WHERE {w} GROUP BY day ORDER BY day"), &[&since, &brand])?,
        "accounts": eng.db.all("SELECT id,name,platform,status,json_extract(meta_json,'$.synced_at') synced_at FROM accounts WHERE (?1='' OR brand_id=?1)", &[&brand])?,
    }))
}
pub fn overview(eng: &Engine, brand: &str) -> Result<Value> {
    let n = |sql: &str| eng.db.int(sql, &[&brand]);
    let day_end = chrono::Local::now().date_naive().and_hms_opt(23, 59, 59).and_then(|d| d.and_local_timezone(chrono::Local).latest()).map(|d| d.timestamp_millis()).unwrap_or(now());
    Ok(json!({
        "review": n("SELECT count(*) FROM projects WHERE status='review' AND (?1='' OR brand_id=?1)")?,
        "making": n("SELECT count(*) FROM projects WHERE status='processing' AND (?1='' OR brand_id=?1)")?,
        "failed": n("SELECT count(*) FROM jobs WHERE state='failed' AND (?1='' OR brand_id=?1)")?,
        "check": n("SELECT count(*) FROM posts WHERE status IN ('needs_verification','locked','failed') AND (?1='' OR brand_id=?1)")?,
        "upcoming_total": n("SELECT count(*) FROM posts WHERE status IN ('scheduled','uploading','platform_scheduled') AND (?1='' OR brand_id=?1)")?,
        "published_30": eng.db.int("SELECT count(*) FROM posts WHERE status='published' AND published_at>?2 AND (?1='' OR brand_id=?1)", &[&brand, &(now() - 30 * 86_400_000)])?,
        "today": eng.db.int("SELECT count(*) FROM posts WHERE status IN ('scheduled','uploading','platform_scheduled') AND scheduled_at<=?2 AND (?1='' OR brand_id=?1)", &[&brand, &day_end])?,
        "finds_week": eng.db.int("SELECT count(*) FROM items WHERE discovered_at>?2 AND (?1='' OR brand_id=?1)", &[&brand, &(now() - 7 * 86_400_000)])?,
        "approved_unscheduled": n("SELECT count(*) FROM projects p WHERE status='approved' AND (?1='' OR brand_id=?1) AND NOT EXISTS(SELECT 1 FROM posts q WHERE q.project_id=p.id AND q.status<>'cancelled')")?,
        "upcoming": eng.db.all("SELECT q.id,q.project_id,q.platform,q.status,q.scheduled_at,p.title,p.status project_status,p.current_version_id version_id,b.name brand_name,b.color brand_color FROM posts q JOIN projects p ON p.id=q.project_id JOIN brands b ON b.id=q.brand_id WHERE q.status IN ('scheduled','uploading','platform_scheduled') AND (?1='' OR q.brand_id=?1) ORDER BY q.scheduled_at LIMIT 6", &[&brand])?,
        "ready": eng.db.all("SELECT p.id,p.title,p.current_version_id version_id,v.duration_s,b.name brand_name,b.color brand_color FROM projects p JOIN brands b ON b.id=p.brand_id JOIN versions v ON v.id=p.current_version_id WHERE p.status='review' AND (?1='' OR p.brand_id=?1) ORDER BY p.updated_at DESC LIMIT 6", &[&brand])?,
    }))
}

//! Persistent background jobs. State lives in SQLite, so nothing is lost when the app closes or crashes.
use crate::{engine::{Ctx, Engine}, error::{Error, Kind, Result}, util::*};
use serde_json::{json, Value};
use std::sync::{atomic::{AtomicU8, Ordering}, Arc};
use std::time::Duration;

const RUN: u8 = 0;
const CANCEL: u8 = 1;
const PAUSE: u8 = 2;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Lane { Heavy, Light, Publish }
fn lane(kind: &str) -> Lane {
    match kind {
        "analyse" | "produce" | "render" => Lane::Heavy,
        "publish" | "verify" | "remote" => Lane::Publish,
        _ => Lane::Light,
    }
}
fn slots(l: Lane) -> usize { match l { Lane::Heavy => 1, Lane::Light => 2, Lane::Publish => 1 } }

#[derive(Default)]
pub struct NewJob {
    pub kind: &'static str,
    pub title: String,
    pub brand: Option<String>,
    pub project: Option<String>,
    pub item: Option<String>,
    pub source: Option<String>,
    pub post: Option<String>,
    pub dedupe: Option<String>,
    pub priority: i64,
    pub payload: Value,
    pub run_after: i64,
    pub max_attempts: i64,
}

/// Adds a job. If the same work is already queued or running, returns that job instead;
/// if it failed earlier, the failed job is started again.
pub fn enqueue(eng: &Engine, j: NewJob) -> Result<String> {
    let id = id();
    let payload = if j.payload.is_null() { json!({}) } else { j.payload };
    let max = if j.max_attempts > 0 { j.max_attempts } else { 4 };
    let out = eng.db.tx(|c| {
        if let Some(d) = &j.dedupe {
            let ex = crate::db::rows(c, "SELECT id,state FROM jobs WHERE dedupe=?1 AND state IN ('queued','running','waiting','paused','failed')", &[d])?;
            if let Some(e) = ex.first() {
                if e.s("state") == "failed" {
                    c.execute("UPDATE jobs SET state='queued',attempts=0,run_after=?2,error=NULL,error_code=NULL,hint=NULL,detail=NULL,wait_reason=NULL,payload_json=?3,finished_at=NULL WHERE id=?1",
                        rusqlite::params![e.s("id"), j.run_after, payload.to_string()])?;
                }
                return Ok(e.s("id"));
            }
        }
        c.execute("INSERT INTO jobs(id,kind,title,brand_id,project_id,item_id,source_id,post_id,dedupe,priority,payload_json,run_after,max_attempts,created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
            rusqlite::params![id, j.kind, j.title, j.brand, j.project, j.item, j.source, j.post, j.dedupe, j.priority, payload.to_string(), j.run_after, max, now()])?;
        Ok(id.clone())
    })?;
    eng.changed(&["jobs"]);
    eng.wake.notify_one();
    Ok(out)
}

#[derive(Clone)]
pub struct JobCtx {
    pub eng: Arc<Engine>,
    pub id: String,
    pub job: Value,
    flag: Arc<AtomicU8>,
    last_emit: Arc<std::sync::atomic::AtomicI64>,
    stage: Arc<std::sync::Mutex<String>>,
}

impl JobCtx {
    pub fn ctx(&self) -> Ctx {
        Ctx { brand: self.job.os("brand_id"), project: self.job.os("project_id"), job: Some(self.id.clone()), stage: Some(self.stage.lock().unwrap().clone()) }
    }
    /// Marks the start of a pipeline stage. Shown live in the Activity Centre.
    pub fn stage(&self, stage: &str, message: &str) -> Result<()> {
        self.check()?;
        *self.stage.lock().unwrap() = stage.into();
        self.eng.db.run("UPDATE jobs SET stage=?2,message=?3,progress=NULL WHERE id=?1", &[&self.id, &stage, &message])?;
        self.eng.log("info", &self.ctx(), message, None);
        self.eng.changed(&["jobs"]);
        Ok(())
    }
    pub fn progress(&self, p: f64) {
        let p = p.clamp(0.0, 1.0);
        let t = now();
        if t - self.last_emit.load(Ordering::Relaxed) < 700 && p < 1.0 { return; }
        self.last_emit.store(t, Ordering::Relaxed);
        let _ = self.eng.db.run("UPDATE jobs SET progress=?2 WHERE id=?1", &[&self.id, &p]);
        self.eng.emit(json!({"type":"progress","job":self.id,"progress":p}));
    }
    pub fn note(&self, message: &str) { self.eng.log("info", &self.ctx(), message, None); }
    pub fn warn(&self, message: &str, detail: Option<&str>) { self.eng.log("warning", &self.ctx(), message, detail); }
    pub fn stopped(&self) -> bool { self.flag.load(Ordering::Relaxed) != RUN || self.eng.stopping.load(Ordering::Relaxed) }
    pub fn check(&self) -> Result<()> { if self.stopped() { Err(Error::cancelled()) } else { Ok(()) } }
    /// Saves a finished step so a restart does not repeat it.
    pub fn save(&self, key: &str, v: &Value) -> Result<()> {
        self.eng.db.run("UPDATE jobs SET checkpoint_json=json_set(checkpoint_json,'$.'||?2,json(?3)) WHERE id=?1", &[&self.id, &key, &v.to_string()])?;
        Ok(())
    }
    pub fn saved(&self, key: &str) -> Option<Value> {
        self.eng.db.one("SELECT checkpoint_json FROM jobs WHERE id=?1", &[&self.id]).ok().flatten()
            .and_then(|v| v["checkpoint"].get(key).cloned()).filter(|v| !v.is_null())
    }
}

/// After a crash or restart, anything that was running goes back in the queue.
pub fn recover(eng: &Engine) -> Result<()> {
    let rows = eng.db.all("SELECT * FROM jobs WHERE state='running'", &[])?;
    for j in rows {
        let attempts = j.n("attempts") + 1;
        let ctx = Ctx { brand: j.os("brand_id"), project: j.os("project_id"), job: j.os("id"), stage: j.os("stage") };
        if attempts >= j.n("max_attempts") + 2 {
            fail(eng, &j, &Error::permanent("crash_loop", "Clipflow closed several times during this job, so it was stopped.")
                .hint("Try again with other programs closed, or choose the light profile for this video."))?;
        } else {
            eng.db.run("UPDATE jobs SET state='queued',attempts=?2,run_after=0 WHERE id=?1", &[&j.s("id"), &attempts])?;
            eng.log("warning", &ctx, &format!("Clipflow closed during “{}”. Continuing from the last finished step.", j.s("title")), None);
        }
    }
    Ok(())
}

pub async fn run_loop(eng: Arc<Engine>) {
    loop {
        if eng.stopping.load(Ordering::Relaxed) { return; }
        while let Ok(Some(j)) = claim(&eng) {
            let e = eng.clone();
            tokio::spawn(async move { execute(e, j).await });
        }
        let nap = if eng.cfg.fast { 60 } else { 1500 };
        tokio::select! { _ = eng.wake.notified() => {}, _ = tokio::time::sleep(Duration::from_millis(nap)) => {} }
    }
}

fn claim(eng: &Engine) -> Result<Option<Value>> {
    if eng.paused.load(Ordering::Relaxed) { return Ok(None); }
    let mut running = eng.running.lock().unwrap();
    let active = eng.db.all("SELECT kind FROM jobs WHERE state='running'", &[])?;
    let hold_heavy = eng.db.setting("render_when").as_ref().and_then(|v| v.as_str()) == Some("window_closed") && eng.window_open.load(Ordering::Relaxed);
    let due = eng.db.all("SELECT * FROM jobs WHERE state IN ('queued','waiting') AND run_after<=?1 ORDER BY priority DESC, run_after, created_at LIMIT 200", &[&now()])?;
    for j in due {
        let l = lane(&j.s("kind"));
        if l == Lane::Heavy && hold_heavy {
            if j.s("wait_reason") != HOLD_MSG { eng.db.run("UPDATE jobs SET wait_reason=?2 WHERE id=?1", &[&j.s("id"), &HOLD_MSG])?; }
            continue;
        }
        if active.iter().filter(|a| lane(&a.s("kind")) == l).count() >= slots(l) { continue; }
        let n = eng.db.run("UPDATE jobs SET state='running',started_at=?2,finished_at=NULL,wait_reason=NULL,error=NULL,error_code=NULL,hint=NULL,detail=NULL WHERE id=?1 AND state IN ('queued','waiting')", &[&j.s("id"), &now()])?;
        if n == 1 {
            running.insert(j.s("id"), Arc::new(AtomicU8::new(RUN)));
            return Ok(Some(j));
        }
    }
    Ok(None)
}
const HOLD_MSG: &str = "Waiting for the window to be closed (your setting)";

async fn execute(eng: Arc<Engine>, j: Value) {
    let id = j.s("id");
    let flag = eng.running.lock().unwrap().get(&id).cloned().unwrap_or_default();
    let cx = JobCtx { eng: eng.clone(), id: id.clone(), job: j.clone(), flag: flag.clone(), last_emit: Default::default(), stage: Arc::new(std::sync::Mutex::new(j.s("stage"))) };
    eng.changed(&["jobs"]);
    let run = cx.clone();
    // A panic in one job must not take the engine down.
    let mut work = tokio::spawn(async move { dispatch(run).await });
    // Making and rating is saved step by step, so a long wait for an answer can simply be dropped when the owner stops it.
    let droppable = matches!(j.s("kind").as_str(), "score" | "analyse" | "produce" | "tool");
    let halt = { let cx = cx.clone(); async move { loop { tokio::time::sleep(Duration::from_millis(500)).await; if droppable && cx.stopped() { tokio::time::sleep(Duration::from_secs(4)).await; return; } } } };
    let res = tokio::select! { r = &mut work => r, _ = halt => { work.abort(); match work.await { Err(e) if e.is_cancelled() => Ok(Err(Error::cancelled())), r => r } } }
        .unwrap_or_else(|p| Err(Error::permanent("internal", "Something unexpected went wrong inside Clipflow.").detail(p.to_string())));
    let how = flag.load(Ordering::Relaxed);
    let stopping = eng.stopping.load(Ordering::Relaxed);
    let fresh = eng.db.one("SELECT * FROM jobs WHERE id=?1", &[&id]).ok().flatten().unwrap_or(j);
    let done = match res {
        Ok(()) => complete(&eng, &fresh),
        Err(e) if e.kind == Kind::Cancelled || how != RUN => settle_stop(&eng, &fresh, how, stopping),
        Err(e) => handle_error(&eng, &fresh, e),
    };
    if let Err(e) = done { eng.log("error", &cx.ctx(), "Could not save a job result", e.detail.as_deref()); }
    eng.running.lock().unwrap().remove(&id);
    eng.changed(&["jobs", "projects", "posts", "items"]);
    eng.wake.notify_one();
}

fn complete(eng: &Engine, j: &Value) -> Result<()> {
    eng.db.run("UPDATE jobs SET state='done',progress=1,finished_at=?2 WHERE id=?1", &[&j.s("id"), &now()])?;
    let ctx = Ctx { brand: j.os("brand_id"), project: j.os("project_id"), job: j.os("id"), stage: j.os("stage") };
    eng.log("success", &ctx, &format!("Finished: {}", j.s("title")), None);
    Ok(())
}
fn settle_stop(eng: &Engine, j: &Value, how: u8, stopping: bool) -> Result<()> {
    let ctx = Ctx { brand: j.os("brand_id"), project: j.os("project_id"), job: j.os("id"), stage: j.os("stage") };
    if stopping { return eng.db.run("UPDATE jobs SET state='queued' WHERE id=?1", &[&j.s("id")]).map(|_| ()); }
    if how == PAUSE {
        eng.db.run("UPDATE jobs SET state='paused',progress=NULL WHERE id=?1", &[&j.s("id")])?;
        eng.log("info", &ctx, &format!("Paused: {}", j.s("title")), None);
    } else {
        mark_cancelled(eng, j)?;
    }
    Ok(())
}
fn mark_cancelled(eng: &Engine, j: &Value) -> Result<()> {
    eng.db.run("UPDATE jobs SET state='cancelled',finished_at=?2 WHERE id=?1", &[&j.s("id"), &now()])?;
    crate::pipeline::after_stop(eng, j, "Cancelled by you")?;
    let ctx = Ctx { brand: j.os("brand_id"), project: j.os("project_id"), job: j.os("id"), stage: j.os("stage") };
    eng.log("info", &ctx, &format!("Cancelled: {}", j.s("title")), None);
    Ok(())
}

pub fn backoff(attempt: i64) -> i64 { (30 * 4i64.pow(attempt.clamp(0, 4) as u32)).min(3600) }

fn handle_error(eng: &Engine, j: &Value, e: Error) -> Result<()> {
    let ctx = Ctx { brand: j.os("brand_id"), project: j.os("project_id"), job: j.os("id"), stage: j.os("stage") };
    let attempts = j.n("attempts") + if e.kind == Kind::Wait { 0 } else { 1 };
    // Losing the network is normal on a home PC, so allow many more tries.
    let max = if e.code == "network" { j.n("max_attempts").max(12) } else { j.n("max_attempts") };
    match e.kind {
        Kind::Wait => {
            let secs = if eng.cfg.fast { 1 } else { e.after_secs.unwrap_or(300) };
            eng.db.run("UPDATE jobs SET state='waiting',run_after=?2,wait_reason=?3,hint=?4,error_code=?5,progress=NULL WHERE id=?1",
                &[&j.s("id"), &(now() + secs * 1000), &e.message, &e.hint, &e.code])?;
            if j.s("wait_reason") != e.message { eng.log("warning", &ctx, &format!("{} is waiting: {}", j.s("title"), e.message), e.detail.as_deref()); }
            Ok(())
        }
        Kind::Retry if attempts < max => {
            let secs = if eng.cfg.fast { 1 } else { e.after_secs.unwrap_or_else(|| backoff(attempts - 1)) };
            eng.db.run("UPDATE jobs SET state='waiting',attempts=?2,run_after=?3,wait_reason=?4,error=?5,error_code=?6,hint=?7,detail=?8,progress=NULL WHERE id=?1",
                &[&j.s("id"), &attempts, &(now() + secs * 1000), &format!("Will try again (attempt {} of {})", attempts + 1, max), &e.message, &e.code, &e.hint, &e.detail])?;
            eng.log("warning", &ctx, &format!("{}: {} Trying again soon.", j.s("title"), e.message), e.detail.as_deref());
            Ok(())
        }
        _ => { eng.db.run("UPDATE jobs SET attempts=?2 WHERE id=?1", &[&j.s("id"), &attempts])?; fail(eng, j, &e) }
    }
}

fn fail(eng: &Engine, j: &Value, e: &Error) -> Result<()> {
    eng.db.run("UPDATE jobs SET state='failed',error=?2,error_code=?3,hint=?4,detail=?5,finished_at=?6,wait_reason=NULL,progress=NULL WHERE id=?1",
        &[&j.s("id"), &e.message, &e.code, &e.hint, &e.detail, &now()])?;
    let ctx = Ctx { brand: j.os("brand_id"), project: j.os("project_id"), job: j.os("id"), stage: j.os("stage") };
    eng.log("error", &ctx, &format!("{} failed: {}", j.s("title"), e.message), e.detail.as_deref());
    crate::pipeline::after_stop(eng, j, &e.message)?;
    if j.s("kind") != "check_source" { eng.notify("error", &format!("{} failed", j.s("title")), &e.message, "activity"); }
    Ok(())
}

async fn dispatch(cx: JobCtx) -> Result<()> {
    match cx.job.s("kind").as_str() {
        "check_source" => crate::sources::check_job(cx).await,
        "score" => crate::pipeline::score_job(cx).await,
        "analyse" => crate::pipeline::analyse_job(cx).await,
        "produce" => crate::pipeline::produce_job(cx).await,
        "render" => crate::pipeline::render_job(cx).await,
        "publish" => crate::publish::publish_job(cx).await,
        "verify" => crate::publish::verify_job(cx).await,
        "remote" => crate::publish::remote_job(cx).await,
        "sync" => crate::analytics::sync_job(cx).await,
        "tool" => crate::tools::install_job(cx).await,
        "backup" => crate::backup::backup_job(cx).await,
        "cleanup" => crate::backup::cleanup_job(cx).await,
        k => Err(Error::permanent("unknown_job", format!("Unknown job type {k}"))),
    }
}

// ---- controls used by the Activity Centre ----

pub fn control(eng: &Engine, id: &str, action: &str) -> Result<()> {
    let j = eng.db.one("SELECT * FROM jobs WHERE id=?1", &[&id])?.ok_or_else(|| Error::not_found("job"))?;
    let state = j.s("state");
    let live = eng.running.lock().unwrap().get(id).cloned();
    match (action, state.as_str()) {
        ("cancel", "running") => { if let Some(f) = live { f.store(CANCEL, Ordering::Relaxed); } }
        ("cancel", "queued" | "waiting" | "paused") => mark_cancelled(eng, &j)?,
        ("pause", "running") => { if let Some(f) = live { f.store(PAUSE, Ordering::Relaxed); } }
        ("pause", "queued" | "waiting") => { eng.db.run("UPDATE jobs SET state='paused' WHERE id=?1", &[&id])?; }
        ("resume", "paused") => { eng.db.run("UPDATE jobs SET state='queued',run_after=0 WHERE id=?1", &[&id])?; }
        ("retry", "failed" | "waiting" | "cancelled") => {
            eng.db.run("UPDATE jobs SET state='queued',attempts=0,run_after=0,wait_reason=NULL,error=NULL,error_code=NULL,hint=NULL,detail=NULL,finished_at=NULL WHERE id=?1", &[&id])
                .map_err(|_| Error::invalid("A newer job is already doing this work."))?;
            crate::pipeline::after_retry(eng, &j)?;
        }
        ("dismiss", "failed") => { eng.db.run("UPDATE jobs SET state='dismissed' WHERE id=?1", &[&id])?; }
        ("first", "queued" | "waiting") => {
            eng.db.run("UPDATE jobs SET priority=(SELECT max(priority)+1 FROM jobs WHERE state IN ('queued','waiting')) WHERE id=?1", &[&id])?;
        }
        _ => return Err(Error::invalid("That can't be done while the job is in this state.")),
    }
    eng.changed(&["jobs", "projects", "posts"]);
    eng.wake.notify_one();
    Ok(())
}

pub fn overview(eng: &Engine) -> Result<Value> {
    const COLS: &str = "SELECT j.*, b.name brand_name, b.color brand_color, p.title project_title FROM jobs j LEFT JOIN brands b ON b.id=j.brand_id LEFT JOIN projects p ON p.id=j.project_id";
    Ok(json!({
        "paused": eng.paused.load(Ordering::Relaxed),
        "running": eng.db.all(&format!("{COLS} WHERE j.state='running' ORDER BY j.started_at"), &[])?,
        "queue": eng.db.all(&format!("{COLS} WHERE j.state IN ('queued','waiting','paused') ORDER BY j.state='paused', j.priority DESC, j.run_after, j.created_at LIMIT 200"), &[])?,
        "problems": eng.db.all(&format!("{COLS} WHERE j.state='failed' ORDER BY j.finished_at DESC LIMIT 200"), &[])?,
        "free_mb": eng.free_mb(),
    }))
}

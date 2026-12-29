use crate::{db::Db, error::Result, util::*};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{atomic::{AtomicBool, AtomicU8, Ordering}, Arc, Mutex},
    time::Duration,
};
use tokio::sync::{broadcast, Notify};

/// Service addresses. Only the test bridge ever changes these.
#[derive(Clone, Debug)]
pub struct Endpoints {
    pub google_auth: String,
    pub google_token: String,
    pub youtube: String,
    pub youtube_analytics: String,
    pub youtube_web: String,
    pub facebook_dialog: String,
    pub graph: String,
    pub rupload: String,
    pub github_api: String,
    pub huggingface: String,
    pub trends: String,
    pub ollama: String,
    pub music: String,
}
impl Default for Endpoints {
    fn default() -> Self {
        Self {
            google_auth: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            google_token: "https://oauth2.googleapis.com/token".into(),
            youtube: "https://www.googleapis.com".into(),
            youtube_analytics: "https://youtubeanalytics.googleapis.com".into(),
            youtube_web: "https://www.youtube.com".into(),
            facebook_dialog: "https://www.facebook.com".into(),
            graph: "https://graph.facebook.com".into(),
            rupload: "https://rupload.facebook.com".into(),
            github_api: "https://api.github.com".into(),
            huggingface: "https://huggingface.co".into(),
            trends: "https://trends.google.com".into(),
            ollama: "http://localhost:11434".into(),
            music: "https://incompetech.com".into(),
        }
    }
}

pub struct Config {
    pub data_dir: PathBuf,
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    pub endpoints: Endpoints,
    /// Pretend this many MB are free. Tests only.
    pub fake_free_mb: Option<u64>,
    /// Shortens waits in tests.
    pub fast: bool,
}

pub struct Engine {
    pub db: Db,
    pub cfg: Config,
    pub http: reqwest::Client,
    pub events: broadcast::Sender<Value>,
    pub running: Mutex<HashMap<String, Arc<AtomicU8>>>,
    pub wake: Notify,
    pub paused: AtomicBool,
    pub window_open: AtomicBool,
    pub stopping: AtomicBool,
    pub oauth: Mutex<HashMap<String, Value>>,
    pub token_lock: tokio::sync::Mutex<()>,
}

/// What a log line belongs to.
#[derive(Default, Clone)]
pub struct Ctx {
    pub brand: Option<String>,
    pub project: Option<String>,
    pub job: Option<String>,
    pub stage: Option<String>,
}

impl Engine {
    pub fn open(cfg: Config) -> Result<Arc<Self>> {
        std::fs::create_dir_all(&cfg.data_dir)?;
        let db = Db::open(&cfg.data_dir.join("clipflow.db"))?;
        let http = reqwest::Client::builder()
            .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) Clipflow/1.0")
            .connect_timeout(Duration::from_secs(20))
            .read_timeout(Duration::from_secs(300))
            .build()?;
        let (events, _) = broadcast::channel(512);
        let eng = Arc::new(Self {
            db, cfg, http, events,
            running: Default::default(), wake: Notify::new(),
            paused: AtomicBool::new(false), window_open: AtomicBool::new(true), stopping: AtomicBool::new(false),
            oauth: Default::default(), token_lock: Default::default(),
        });
        crate::settings::seed(&eng.db)?;
        eng.paused.store(eng.db.setting("paused").and_then(|v| v.as_bool()).unwrap_or(false), Ordering::Relaxed);
        eng.install_fonts()?;
        Ok(eng)
    }

    /// Starts background work. Call once, inside a Tokio runtime.
    pub fn start(self: &Arc<Self>) -> Result<()> {
        crate::jobs::recover(self)?;
        tokio::spawn(crate::jobs::run_loop(self.clone()));
        tokio::spawn(crate::schedule::run_loop(self.clone()));
        Ok(())
    }

    fn install_fonts(&self) -> Result<()> {
        let dir = self.fonts_dir();
        std::fs::create_dir_all(&dir)?;
        for (n, b) in [
            ("Montserrat-ExtraBold.ttf", &include_bytes!("../assets/fonts/Montserrat-ExtraBold.ttf")[..]),
            ("Anton-Regular.ttf", &include_bytes!("../assets/fonts/Anton-Regular.ttf")[..]),
            ("Inter-Bold.ttf", &include_bytes!("../assets/fonts/Inter-Bold.ttf")[..]),
        ] {
            let p = dir.join(n);
            if std::fs::metadata(&p).map(|m| m.len() != b.len() as u64).unwrap_or(true) { std::fs::write(p, b)?; }
        }
        Ok(())
    }
    pub fn fonts_dir(&self) -> PathBuf { self.cfg.data_dir.join("fonts") }
    pub fn tools_dir(&self) -> PathBuf { self.cfg.data_dir.join("tools") }
    pub fn media_dir(&self) -> PathBuf {
        self.db.setting("media_dir").and_then(|v| v.as_str().map(PathBuf::from)).filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| self.cfg.data_dir.join("media"))
    }
    /// Folder for one kind of media, created on demand.
    pub fn media_sub(&self, sub: &str) -> Result<PathBuf> {
        let p = self.media_dir().join(sub);
        std::fs::create_dir_all(&p).map_err(|e| crate::Error::permanent("media_folder", format!("The media folder is not available: {}", p.display()))
            .hint("Reconnect the drive or choose another media folder in Settings.").detail(e.to_string()))?;
        Ok(p)
    }

    pub fn emit(&self, v: Value) { let _ = self.events.send(v); }
    /// Tells the interface which data changed.
    pub fn changed(&self, topics: &[&str]) { self.emit(json!({"type": "changed", "topics": topics})); }

    pub fn log(&self, level: &str, ctx: &Ctx, message: &str, detail: Option<&str>) {
        let msg = crate::secrets::redact(message);
        let det = detail.map(crate::secrets::redact);
        let _ = self.db.run(
            "INSERT INTO activity(ts,level,brand_id,project_id,job_id,stage,message,detail) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
            &[&now(), &level, &ctx.brand, &ctx.project, &ctx.job, &ctx.stage, &msg, &det]);
        self.changed(&["activity"]);
    }

    pub fn notify(&self, level: &str, title: &str, body: &str, link: &str) {
        let body = crate::secrets::redact(body);
        let _ = self.db.run("INSERT INTO notifications(ts,level,title,body,link) VALUES(?1,?2,?3,?4,?5)", &[&now(), &level, &title, &body, &link]);
        self.emit(json!({"type":"notify","level":level,"title":title,"body":body,"link":link}));
        self.changed(&["notifications"]);
    }

    pub fn total_mb(&self) -> u64 {
        let mut s = sysinfo::System::new();
        s.refresh_memory();
        s.total_memory() / 1024 / 1024
    }
    pub fn free_mb(&self) -> u64 {
        if let Some(m) = self.cfg.fake_free_mb { return m; }
        let mut s = sysinfo::System::new();
        s.refresh_memory();
        s.available_memory() / 1024 / 1024
    }
}

//! Test-only: the engine behind a local web server, so the real interface can be driven by Playwright.
use axum::{body::Body, extract::{Path, State}, http::{header, HeaderMap, StatusCode}, response::{sse::{Event, Sse}, IntoResponse, Response}, routing::{get, post}, Json, Router};
use clipflow_engine::{api, Config, Endpoints, Engine};
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::{path::PathBuf, sync::{atomic::Ordering, Arc}};

type E = Arc<Engine>;

#[tokio::main]
async fn main() {
    let env = |k: &str, d: &str| std::env::var(k).unwrap_or(d.into());
    let mock = env("CLIPFLOW_MOCK", "");
    let endpoints = if mock.is_empty() { Endpoints::default() } else {
        Endpoints {
            google_auth: format!("{mock}/google/auth"), google_token: format!("{mock}/google/token"), youtube: format!("{mock}/yt"), youtube_analytics: format!("{mock}/yta"), youtube_web: format!("{mock}/ytweb"),
            facebook_dialog: format!("{mock}/fb"), graph: format!("{mock}/graph"), rupload: format!("{mock}/rupload"), github_api: format!("{mock}/github"), huggingface: format!("{mock}/hf"), trends: format!("{mock}/trends"), ollama: format!("{mock}/ollama"), music: format!("{mock}/incompetech"),
        }
    };
    let eng = Engine::open(Config {
        data_dir: PathBuf::from(env("CLIPFLOW_DATA", ".dev-data")), ffmpeg: env("CLIPFLOW_FFMPEG", "ffmpeg").into(), ffprobe: env("CLIPFLOW_FFPROBE", "ffprobe").into(),
        endpoints, fake_free_mb: std::env::var("CLIPFLOW_FREE_MB").ok().and_then(|v| v.parse().ok()), fast: std::env::var("CLIPFLOW_FAST").is_ok(),
    }).expect("engine");
    eng.start().expect("start");
    let ui = PathBuf::from(env("CLIPFLOW_UI", "ui/dist"));
    let app = Router::new()
        .route("/api/:method", post(call)).route("/events", get(events)).route("/media/*path", get(media)).route("/window/:open", post(window))
        .fallback(move |u: axum::http::Uri| { let ui = ui.clone(); async move { file(ui, u.path()).await } })
        .with_state(eng);
    let l = tokio::net::TcpListener::bind(format!("127.0.0.1:{}", env("CLIPFLOW_PORT", "4780"))).await.expect("port");
    axum::serve(l, app).await.unwrap();
}
async fn call(State(e): State<E>, Path(m): Path<String>, Json(p): Json<Value>) -> Response {
    match api::call(&e, &m, p).await { Ok(v) => Json(v).into_response(), Err(x) => (StatusCode::BAD_REQUEST, Json(json!(x))).into_response() }
}
async fn window(State(e): State<E>, Path(o): Path<String>) -> &'static str { e.window_open.store(o == "open", Ordering::Relaxed); "ok" }
async fn events(State(e): State<E>) -> impl IntoResponse {
    Sse::new(tokio_stream::wrappers::BroadcastStream::new(e.events.subscribe()).filter_map(|v| async move { v.ok().map(|v| Ok::<_, std::convert::Infallible>(Event::default().data(v.to_string()))) }))
}
async fn media(State(e): State<E>, Path(p): Path<String>, h: HeaderMap) -> Response {
    let Some(f) = api::media_path(&e, &p) else { return StatusCode::NOT_FOUND.into_response() };
    match api::read_range(&f, h.get(header::RANGE).and_then(|v| v.to_str().ok())) {
        Ok((st, a, b, len, body)) => Response::builder().status(st).header("Content-Type", api::mime(&f)).header("Accept-Ranges", "bytes").header("Content-Range", format!("bytes {a}-{b}/{len}")).body(Body::from(body)).unwrap(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}
async fn file(ui: PathBuf, p: &str) -> Response {
    let rel = p.trim_start_matches('/');
    let f = if rel.is_empty() || rel.contains("..") { ui.join("index.html") } else { ui.join(rel) };
    let ct = match f.extension().and_then(|e| e.to_str()) { Some("html") => "text/html; charset=utf-8", Some("js") => "text/javascript", Some("css") => "text/css", Some("svg") => "image/svg+xml", Some("woff2") => "font/woff2", _ => "application/octet-stream" };
    match std::fs::read(&f) { Ok(b) => ([(header::CONTENT_TYPE, ct)], b).into_response(), Err(_) => StatusCode::NOT_FOUND.into_response() }
}

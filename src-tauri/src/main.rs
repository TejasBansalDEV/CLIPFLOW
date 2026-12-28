#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! The desktop shell: one window, a tray icon, and a thin bridge to the engine.
use clipflow_engine::{api, Config, Endpoints, Engine};
use serde_json::{json, Value};
use std::{path::PathBuf, sync::{atomic::Ordering, Arc}, time::Duration};
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, RunEvent, State, WebviewUrl, WebviewWindowBuilder, WindowEvent,
};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_opener::OpenerExt;

type Eng = Arc<Engine>;

#[tauri::command]
async fn call(app: AppHandle, eng: State<'_, Eng>, method: String, params: Value) -> Result<Value, Value> {
    let auto = (method == "settings.set").then(|| params.get("autostart").and_then(|v| v.as_bool())).flatten();
    if let Some(on) = auto {
        let m = app.autolaunch();
        let r = if on { m.enable() } else if m.is_enabled().unwrap_or(false) { m.disable() } else { Ok(()) };
        if r.is_err() { return Err(json!({"kind": "invalid", "code": "autostart", "message": "Windows didn't allow that change.", "hint": "Check Settings → Apps → Startup in Windows."})); }
    }
    api::call(&eng, &method, params).await.map_err(|e| json!(e))
}

/// Native file pickers. Returns null when cancelled.
#[tauri::command]
async fn pick(app: AppHandle, kind: String) -> Option<String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let d = app.dialog().file();
    let done = move |p: Option<tauri_plugin_dialog::FilePath>| { let _ = tx.send(p.and_then(|p| p.into_path().ok())); };
    match kind.as_str() {
        "folder" => d.pick_folder(done),
        "image" => d.add_filter("Pictures", &["png", "jpg", "jpeg", "webp"]).pick_file(done),
        "backup" => d.add_filter("Clipflow backup", &["zip"]).pick_file(done),
        "export" => d.add_filter("Clipflow export", &["json"]).pick_file(done),
        _ => d.add_filter("Videos", &["mp4", "mov", "m4v", "webm", "mkv"]).pick_file(done),
    }
    rx.await.ok().flatten().map(|p| p.to_string_lossy().into())
}

/// Opens a web address in the normal browser. Anything else is refused.
#[tauri::command]
fn open_url(app: AppHandle, url: String) -> Result<(), String> {
    let u = url::Url::parse(&url).map_err(|_| "Not a web address")?;
    if !matches!(u.scheme(), "https" | "http") { return Err("Not a web address".into()); }
    app.opener().open_url(u.as_str(), None::<&str>).map_err(|e| e.to_string())
}
/// Shows a file in Explorer without running it.
#[tauri::command]
fn reveal(app: AppHandle, path: String) -> Result<(), String> {
    let p = PathBuf::from(path);
    if !p.exists() { return Err("That file is no longer there.".into()); }
    app.opener().reveal_item_in_dir(p).map_err(|e| e.to_string())
}

fn show(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    // On a small screen the window fills it instead of running off the edge.
    let small = app.primary_monitor().ok().flatten().map(|m| { let z = m.size().to_logical::<f64>(m.scale_factor()); z.width < 1400.0 || z.height < 930.0 }).unwrap_or(false);
    let r = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("Clipflow").inner_size(1320.0, 840.0).min_inner_size(940.0, 620.0).center().maximized(small)
        .background_color(tauri::webview::Color(14, 14, 16, 255))
        // Lets the calendar use normal drag and drop.
        .disable_drag_drop_handler().build();
    if r.is_ok() { app.state::<Eng>().window_open.store(true, Ordering::Relaxed); }
}

fn quit(app: &AppHandle) {
    let eng = app.state::<Eng>().inner().clone();
    // Running work notices this, stops its helpers and is continued next time.
    eng.stopping.store(true, Ordering::Relaxed);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        for _ in 0..50 { if eng.running.lock().unwrap().is_empty() { break; } tokio::time::sleep(Duration::from_millis(100)).await; }
        app.exit(0);
    });
}

fn main() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show(app)))
        .plugin(tauri_plugin_autostart::init(tauri_plugin_autostart::MacosLauncher::LaunchAgent, Some(vec!["--hidden"])))
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .register_asynchronous_uri_scheme_protocol("clipmedia", |ctx, req, respond| {
            let eng = ctx.app_handle().state::<Eng>().inner().clone();
            tauri::async_runtime::spawn_blocking(move || {
                let range = req.headers().get("range").and_then(|v| v.to_str().ok()).map(String::from);
                let none = || tauri::http::Response::builder().status(404).body(vec![]).unwrap();
                let r = api::media_path(&eng, req.uri().path()).and_then(|f| {
                    let (st, a, b, len, body) = api::read_range(&f, range.as_deref()).ok()?;
                    tauri::http::Response::builder().status(st).header("Content-Type", api::mime(&f)).header("Accept-Ranges", "bytes")
                        .header("Content-Range", format!("bytes {a}-{b}/{len}")).header("Content-Length", body.len()).body(body).ok()
                });
                respond.respond(r.unwrap_or_else(none));
            });
        })
        .invoke_handler(tauri::generate_handler![call, pick, open_url, reveal])
        .setup(|app| {
            let bin = app.path().resource_dir()?.join("bin");
            let exe = |n: &str| { let p = bin.join(format!("{n}{}", std::env::consts::EXE_SUFFIX)); if p.exists() { p } else { PathBuf::from(n) } };
            let data = std::env::var_os("CLIPFLOW_DATA").map(PathBuf::from).unwrap_or(app.path().app_data_dir()?);
            let eng = tauri::async_runtime::block_on(async {
                let e = Engine::open(Config { data_dir: data, ffmpeg: exe("ffmpeg"), ffprobe: exe("ffprobe"), endpoints: Endpoints::default(), fake_free_mb: None, fast: false })?;
                e.start()?;
                Ok::<_, clipflow_engine::Error>(e)
            });
            let eng = match eng {
                Ok(e) => e,
                Err(e) => {
                    app.dialog().message(format!("{}\n\n{}", e.message, e.detail.unwrap_or_default())).title("Clipflow could not start").blocking_show();
                    std::process::exit(1);
                }
            };
            eng.window_open.store(false, Ordering::Relaxed);
            app.manage(eng.clone());

            let h = app.handle().clone();
            let mut rx = eng.events.subscribe();
            tauri::async_runtime::spawn(async move {
                use tokio::sync::broadcast::error::RecvError;
                loop {
                    let v = match rx.recv().await { Ok(v) => v, Err(RecvError::Lagged(_)) => json!({"type": "changed", "topics": ["all"]}), Err(_) => return };
                    let open = h.get_webview_window("main").map(|w| w.is_focused().unwrap_or(false)).unwrap_or(false);
                    if v["type"] == "notify" && !open && clipflow_engine::settings::flag(&h.state::<Eng>().db, "desktop_notifications") {
                        let _ = h.notification().builder().title(v["title"].as_str().unwrap_or("Clipflow")).body(v["body"].as_str().unwrap_or("")).show();
                    }
                    let _ = h.emit("clipflow", v);
                }
            });

            let open = MenuItem::with_id(app, "open", "Open Clipflow", true, None::<&str>)?;
            let pause = MenuItem::with_id(app, "pause", "Pause or resume work", true, None::<&str>)?;
            let q = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            TrayIconBuilder::with_id("main").icon(app.default_window_icon().unwrap().clone()).tooltip("Clipflow").menu(&Menu::with_items(app, &[&open, &pause, &q])?).show_menu_on_left_click(false)
                .on_menu_event(|app, e| match e.id().as_ref() {
                    "open" => show(app),
                    "quit" => quit(app),
                    "pause" => {
                        let (app, eng) = (app.clone(), app.state::<Eng>().inner().clone());
                        tauri::async_runtime::spawn(async move {
                            let on = !eng.paused.load(Ordering::Relaxed);
                            if api::call(&eng, "jobs.pause", json!({"paused": on})).await.is_ok() {
                                if let Some(t) = app.tray_by_id("main") { let _ = t.set_tooltip(Some(if on { "Clipflow (paused)" } else { "Clipflow" })); }
                            }
                        });
                    }
                    _ => {}
                })
                .on_tray_icon_event(|t, e| if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e { show(t.app_handle()) })
                .build(app)?;
            if !std::env::args().any(|a| a == "--hidden") { show(app.handle()); }
            Ok(())
        })
        .on_window_event(|w, e| {
            if let WindowEvent::Destroyed = e {
                let eng = w.state::<Eng>();
                eng.window_open.store(false, Ordering::Relaxed);
                eng.wake.notify_one();
                // The window is really gone, which frees its memory. Only the engine stays.
                if !clipflow_engine::settings::flag(&eng.db, "close_to_tray") { quit(w.app_handle()); }
            }
        })
        .build(tauri::generate_context!())
        .expect("Clipflow could not start");
    app.run(|_, e| if let RunEvent::ExitRequested { code: None, api, .. } = e { api.prevent_exit(); });
}

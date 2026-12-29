//! Optional helpers downloaded only when the owner turns them on: the YouTube downloader and local
//! speech recognition. Every file is checked against the publisher's SHA-256 before use.
use crate::{engine::Engine, error::{Error, Result}, jobs::{self, JobCtx, NewJob}, media::{command, run}, settings, util::*};
use serde_json::{json, Value};
use std::{io::Read, path::{Path, PathBuf}};

struct Tool { id: &'static str, name: &'static str, repo: &'static str, asset: &'static [&'static str], exe: &'static str }
#[cfg(windows)]
const TOOLS: &[Tool] = &[
    Tool { id: "yt-dlp", name: "Video downloader", repo: "yt-dlp/yt-dlp", asset: &["yt-dlp.exe"], exe: "yt-dlp.exe" },
    Tool { id: "deno", name: "Downloader helper", repo: "denoland/deno", asset: &["deno-x86_64-pc-windows-msvc.zip"], exe: "deno.exe" },
    Tool { id: "whisper", name: "Local speech recognition", repo: "ggml-org/whisper.cpp", asset: &["whisper-bin-x64.zip"], exe: "whisper-cli.exe" },
];
#[cfg(not(windows))]
const TOOLS: &[Tool] = &[
    Tool { id: "yt-dlp", name: "Video downloader", repo: "yt-dlp/yt-dlp", asset: &["yt-dlp_linux"], exe: "yt-dlp" },
    Tool { id: "deno", name: "Downloader helper", repo: "denoland/deno", asset: &["deno-x86_64-unknown-linux-gnu.zip"], exe: "deno" },
    Tool { id: "whisper", name: "Local speech recognition", repo: "ggml-org/whisper.cpp", asset: &["whisper-bin-ubuntu-x64.tar.gz"], exe: "whisper-cli" },
];

fn tool(id: &str) -> Result<&'static Tool> { TOOLS.iter().find(|t| t.id == id).ok_or_else(|| Error::not_found("tool")) }
fn find(dir: &Path, exe: &str) -> Option<PathBuf> {
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let p = e.path();
        if p.is_dir() { if let Some(x) = find(&p, exe) { return Some(x); } } else if p.file_name().map(|n| n == exe).unwrap_or(false) { return Some(p); }
    }
    None
}
pub fn path(eng: &Engine, id: &str) -> Option<PathBuf> { find(&eng.tools_dir().join(id), tool(id).ok()?.exe) }
pub fn installed(eng: &Engine, id: &str) -> bool { path(eng, id).is_some() }
fn model_file(eng: &Engine) -> PathBuf { eng.tools_dir().join("models").join(format!("ggml-{}.bin", settings::text(&eng.db, "whisper_model"))) }

pub fn status(eng: &Engine) -> Result<Value> {
    let mut out: Vec<Value> = TOOLS.iter().map(|t| json!({"id": t.id, "name": t.name, "installed": installed(eng, t.id), "version": eng.db.setting(&format!("tool:{}", t.id))})).collect();
    out.push(json!({"id": "model", "name": "Speech model", "installed": model_file(eng).exists(), "version": settings::text(&eng.db, "whisper_model")}));
    Ok(json!({"tools": out, "busy": eng.db.all("SELECT id,title,state,progress,error,hint,payload_json FROM jobs WHERE kind='tool' AND state IN ('queued','running','waiting','failed')", &[])?}))
}
pub fn queue(eng: &Engine, what: &str) -> Result<()> {
    let title = match what { "downloader" => "Install the video downloader", "whisper" => "Install local speech recognition", _ => return Err(Error::invalid("Unknown tool.")) };
    jobs::enqueue(eng, NewJob { kind: "tool", title: title.into(), dedupe: Some(format!("tool:{what}")), payload: json!({"what": what}), priority: 20, ..Default::default() })?;
    Ok(())
}

pub async fn install_job(cx: JobCtx) -> Result<()> {
    match cx.job["payload"].s("what").as_str() {
        "downloader" => { install(&cx, "yt-dlp").await?; if path(&cx.eng, "deno").is_none() { install(&cx, "deno").await?; }
            // Videos that were waiting for it can start now.
            for b in crate::brands::list(&cx.eng, false)? { crate::pipeline::autopilot(&cx.eng, &b.s("id"))?; } }
        "llm" => return crate::ai::pull_job(&cx).await,
        "whisper" => {
            if path(&cx.eng, "whisper").is_none() { install(&cx, "whisper").await?; }
            let dst = model_file(&cx.eng);
            if !dst.exists() {
                cx.stage("tool", "Downloading the speech model")?;
                std::fs::create_dir_all(dst.parent().unwrap())?;
                let url = format!("{}/ggerganov/whisper.cpp/resolve/main/{}", cx.eng.cfg.endpoints.huggingface, dst.file_name().unwrap().to_string_lossy());
                // The host publishes the file's SHA-256 in this header, on the redirecting answer.
                let nr = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build()?;
                let h = nr.head(&url).send().await?;
                let want = h.headers().get("x-linked-etag").and_then(|v| v.to_str().ok()).map(|s| s.trim_matches('"').to_string()).filter(|s| s.len() == 64)
                    .ok_or_else(|| Error::retry("no_checksum", "The speech model could not be verified, so it wasn't downloaded."))?;
                let tmp = dst.with_extension("new");
                crate::pipeline::download(&cx, &url, &tmp).await?;
                verify(&tmp, &want).await?;
                std::fs::rename(tmp, dst)?;
            }
        }
        _ => return Err(Error::invalid("Unknown tool.")),
    }
    cx.eng.changed(&["tools", "items"]);
    Ok(())
}
async fn verify(p: &Path, want: &str) -> Result<()> {
    if sha_file(p).await?.eq_ignore_ascii_case(want) { return Ok(()); }
    let _ = std::fs::remove_file(p);
    Err(Error::retry("checksum", "The download didn't match its published checksum, so it was thrown away.").hint("Try again. If this repeats, something on your network may be changing downloads."))
}

async fn install(cx: &JobCtx, id: &str) -> Result<()> {
    let eng = &cx.eng;
    let t = tool(id)?;
    cx.stage("tool", &format!("Downloading: {}", t.name))?;
    let get = |path: &'static str| async move {
        let r = eng.http.get(format!("{}/repos/{}/{path}", eng.cfg.endpoints.github_api, t.repo)).header("Accept", "application/vnd.github+json").send().await?;
        if r.status() == 403 || r.status() == 429 { return Err(Error::retry("rate_limited", "GitHub is limiting downloads right now.").after(1800)); }
        if !r.status().is_success() { return Err(Error::retry("download", "The download page is not available right now.").after(600)); }
        Ok(r.json::<Value>().await?)
    };
    let pick = |rel: &Value| rel["assets"].as_array().into_iter().flatten().find(|a| t.asset.contains(&a.s("name").as_str())).cloned();
    let mut rel = get("releases/latest").await?;
    let mut a = pick(&rel);
    if a.is_none() {
        // Some publishers put the programs in separate build releases, newest first.
        if let Some(r) = get("releases?per_page=30").await?.as_array().into_iter().flatten().find(|r| pick(r).is_some()) { a = pick(r); rel = r.clone(); }
    }
    let a = a.ok_or_else(|| Error::permanent("no_asset", format!("{} has no version for this PC at the moment.", t.name)))?;
    let want = a.s("digest").strip_prefix("sha256:").map(String::from)
        .ok_or_else(|| Error::permanent("no_checksum", format!("{} could not be verified, so it wasn't installed.", t.name)))?;
    let fresh = eng.tools_dir().join(format!("{id}.new"));
    let _ = std::fs::remove_dir_all(&fresh);
    std::fs::create_dir_all(&fresh)?;
    let file = fresh.join(a.s("name"));
    crate::pipeline::download(cx, &a.s("browser_download_url"), &file).await?;
    verify(&file, &want).await?;
    let name = a.s("name");
    if name.ends_with(".zip") {
        let mut z = zip::ZipArchive::new(std::fs::File::open(&file)?).map_err(|e| Error::permanent("bad_zip", "The download was damaged.").detail(e.to_string()))?;
        for i in 0..z.len() {
            let mut f = z.by_index(i).map_err(|e| Error::permanent("bad_zip", "The download was damaged.").detail(e.to_string()))?;
            let Some(rel) = f.enclosed_name() else { continue };
            let to = fresh.join(rel);
            if f.is_dir() { std::fs::create_dir_all(&to)?; continue; }
            if let Some(p) = to.parent() { std::fs::create_dir_all(p)?; }
            let mut b = vec![];
            f.read_to_end(&mut b)?;
            std::fs::write(to, b)?;
        }
        std::fs::remove_file(&file)?;
    } else if name.ends_with(".tar.gz") {
        let mut c = command(Path::new("tar"));
        c.arg("-xzf").arg(&file).arg("-C").arg(&fresh);
        run(c, Some(cx), |_| {}).await?;
    } else { std::fs::rename(&file, fresh.join(t.exe))?; }
    let exe = find(&fresh, t.exe).ok_or_else(|| Error::permanent("bad_zip", "The download didn't contain the expected program."))?;
    #[cfg(unix)]
    { use std::os::unix::fs::PermissionsExt; std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755))?; }
    let _ = exe;
    let dir = eng.tools_dir().join(id);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::rename(&fresh, &dir).map_err(|e| Error::retry("file_busy", "The tool is in use. Trying again shortly.").after(60).detail(e.to_string()))?;
    eng.db.set_setting(&format!("tool:{id}"), &json!(rel.s("tag_name")))?;
    cx.note(&format!("{} {} installed and verified", t.name, rel.s("tag_name")));
    Ok(())
}

// ---------- YouTube downloader ----------

fn ytdlp(eng: &Engine) -> Result<tokio::process::Command> {
    let bin = path(eng, "yt-dlp").ok_or_else(|| Error::wait("tool_missing", "The video downloader is still being installed.", 60).hint("You can follow it in the Activity Centre."))?;
    let mut c = command(&bin);
    c.args(["--ignore-config", "--no-playlist", "--no-colors", "--newline", "--retries", "5", "--socket-timeout", "30"]);
    if let Some(d) = path(eng, "deno") { c.arg("--js-runtimes").arg(format!("deno:{}", d.display())); }
    c.arg("--ffmpeg-location").arg(&eng.cfg.ffmpeg);
    Ok(c)
}
fn yt_error(eng: &Engine, stderr: &str) -> Error {
    let l = stderr.to_lowercase();
    let e = if l.contains("private video") || l.contains("members-only") || l.contains("join this channel") { Error::permanent("private", "This video is private or for members only.") }
        else if l.contains("video unavailable") || l.contains("has been removed") || l.contains("account associated") { Error::permanent("gone", "This video was removed or isn't available.") }
        else if l.contains("not available in your country") || l.contains("geo") && l.contains("restrict") { Error::permanent("region", "This video isn't available in your country.") }
        else if l.contains("confirm your age") { Error::permanent("age", "This video is age-restricted, so Clipflow can't download it.") }
        else if l.contains("not a bot") || l.contains("429") { Error::retry("blocked", "YouTube is blocking downloads from your connection for now.").after(7200).hint("This usually clears by itself. You can also attach the video file yourself.") }
        else if l.contains("premieres in") || l.contains("live event will begin") { Error::retry("not_yet", "This video hasn't been released yet.").after(7200) }
        else if l.contains("timed out") || l.contains("unable to download") || l.contains("connection") || l.contains("getaddrinfo") { Error::retry("network", "The download was interrupted.") }
        else {
            // YouTube changes often. Fetch the newest downloader before the next attempt.
            let _ = queue(eng, "downloader");
            Error::retry("downloader", "YouTube changed something the downloader doesn't understand yet.").after(900).hint("Clipflow is updating the downloader and will try again.")
        };
    e.detail(stderr.lines().rev().take(8).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n"))
}
pub async fn yt_download(cx: &JobCtx, url: &str, dst: &Path, audio_only: bool) -> Result<()> {
    let mut c = ytdlp(&cx.eng)?;
    // H.264 where possible: other formats are far heavier to decode on a small PC.
    let fmt = if audio_only { "ba[ext=m4a]/ba/b" } else { "bv*[height<=1080][vcodec^=avc1]+ba[ext=m4a]/b[height<=1080][ext=mp4]/bv*[height<=1080]+ba/b" };
    let part = dst.with_file_name(format!("{}.dl.{}", dst.file_stem().unwrap().to_string_lossy(), if audio_only { "m4a" } else { "mp4" }));
    c.args(["-f", fmt, "--progress", "--progress-template", "download:@@%(progress._percent_str)s", "--force-overwrites", "-o"]).arg(&part);
    if !audio_only { c.args(["--merge-output-format", "mp4"]); }
    c.arg("--").arg(url);
    let o = run(c, Some(cx), |l| if let Some(p) = l.strip_prefix("@@").and_then(|p| p.trim().trim_end_matches('%').parse::<f64>().ok()) { cx.progress(p / 100.0); }).await?;
    if !o.ok || !part.exists() { return Err(yt_error(&cx.eng, &o.stderr)); }
    std::fs::rename(part, dst)?;
    Ok(())
}
/// Original-language subtitles with timing, if the video has any.
pub async fn yt_subtitles(cx: &JobCtx, vid: &str) -> Result<Option<Value>> {
    let dir = cx.eng.media_sub("work")?.join(format!("subs-{vid}"));
    std::fs::create_dir_all(&dir)?;
    let mut c = ytdlp(&cx.eng)?;
    c.current_dir(&dir).args(["--skip-download", "--write-subs", "--write-auto-subs", "--sub-format", "json3", "--sub-langs", ".*-orig,en,en-US,en-GB,hi", "-o", "s", "--"]).arg(format!("https://www.youtube.com/watch?v={vid}"));
    let _ = run(c, Some(cx), |_| {}).await?;
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)?.flatten().map(|f| f.path()).filter(|p| p.extension().map(|e| e == "json3").unwrap_or(false)).collect();
    files.sort_by_key(|p| !p.to_string_lossy().contains("-orig"));
    let out = files.first().and_then(|p| Some((p.clone(), serde_json::from_slice::<Value>(&std::fs::read(p).ok()?).ok()?))).map(|(p, v)| {
        let lang = p.file_name().unwrap().to_string_lossy().split('.').nth(1).unwrap_or("").trim_end_matches("-orig").to_string();
        json!({"words": json3_words(&v), "language": lang, "no_speech": 0.0, "via": "YouTube subtitles"})
    }).filter(|v| v["words"].as_array().map(|w| w.len() > 10).unwrap_or(false));
    let _ = std::fs::remove_dir_all(&dir);
    Ok(out)
}
pub fn json3_words(v: &Value) -> Vec<Value> {
    let mut out: Vec<Value> = vec![];
    for e in v["events"].as_array().into_iter().flatten() {
        let (t0, d) = (e.f("tStartMs") / 1000.0, e.f("dDurationMs") / 1000.0);
        let segs: Vec<&Value> = e["segs"].as_array().into_iter().flatten().filter(|s| !s.s("utf8").trim().is_empty() && !s.s("utf8").trim().starts_with('[')).collect();
        if segs.is_empty() { continue; }
        if segs.iter().any(|s| s.on("tOffsetMs").is_some()) {
            for s in segs { let a = t0 + s.f("tOffsetMs") / 1000.0; out.push(json!({"w": s.s("utf8").trim(), "s": a, "e": a + 0.6})); }
        } else {
            out.extend(crate::ai::spread(&[json!({"start": t0, "end": t0 + d, "text": segs.iter().map(|s| s.s("utf8")).collect::<Vec<_>>().join(" ")})]));
        }
    }
    out.sort_by(|a, b| a.f("s").total_cmp(&b.f("s")));
    for i in 0..out.len().saturating_sub(1) { let n = out[i + 1].f("s"); if out[i].f("e") > n { out[i]["e"] = json!(n.max(out[i].f("s") + 0.05)); } }
    out
}

// ---------- local speech recognition ----------

pub async fn whisper(eng: &Engine, audio: &Path) -> Result<Value> {
    let (Some(bin), m) = (path(eng, "whisper"), model_file(eng)) else { return Err(Error::wait("tool_missing", "Local speech recognition is not installed yet.", 600).hint("Install it in Settings, or switch transcription to the cloud.")) };
    if !m.exists() { return Err(Error::wait("tool_missing", "The speech model is not installed yet.", 600).hint("Install it in Settings, or switch transcription to the cloud.")); }
    let need = std::fs::metadata(&m)?.len() / 1024 / 1024 + 250;
    if eng.free_mb() < need { return Err(Error::wait("low_memory", format!("Local transcription needs about {need} MB of free memory."), 180).hint("Close other programs, or switch transcription to the cloud in Settings.")); }
    let wav = audio.with_extension("wav");
    let mut c = command(&eng.cfg.ffmpeg);
    c.args(["-y", "-v", "error", "-i"]).arg(audio).args(["-ar", "16000", "-ac", "1"]).arg(&wav);
    run(c, None, |_| {}).await?;
    let mut c = command(&bin);
    c.arg("-m").arg(&m).arg("-f").arg(&wav).args(["-l", "auto", "-ml", "1", "-sow", "-oj", "-np", "-of"]).arg(audio.with_extension("w"));
    let o = run(c, None, |_| {}).await?;
    let _ = std::fs::remove_file(&wav);
    let jf = audio.with_extension("w.json");
    let v: Value = std::fs::read(&jf).ok().and_then(|b| serde_json::from_slice(&b).ok()).ok_or_else(|| Error::permanent("whisper", "Local speech recognition stopped unexpectedly.").hint("Switch transcription to the cloud in Settings.").detail(o.stderr))?;
    let _ = std::fs::remove_file(jf);
    let words: Vec<Value> = v["transcription"].as_array().into_iter().flatten()
        .map(|x| json!({"w": x.s("text").trim(), "s": x["offsets"].f("from") / 1000.0, "e": x["offsets"].f("to") / 1000.0}))
        .filter(|w| !w.s("w").is_empty() && !w.s("w").starts_with(['[', '(', '♪', '*'])).collect();
    Ok(json!({"no_speech": if words.is_empty() { 1.0 } else { 0.0 }, "words": words, "language": v["result"].s("language")}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn youtube_subtitle_timing() {
        let v = json!({"events":[{"tStartMs":1000,"dDurationMs":2000,"segs":[{"utf8":"hello"},{"utf8":" world","tOffsetMs":400}]},{"tStartMs":1500,"segs":[{"utf8":"\n"}]},{"tStartMs":3000,"dDurationMs":500,"segs":[{"utf8":"[Music]"}]}]});
        let w = json3_words(&v);
        assert_eq!(w.len(), 2);
        assert_eq!((w[1].s("w"), w[1].f("s"), w[0].f("e")), ("world".into(), 1.4, 1.4));
    }
}

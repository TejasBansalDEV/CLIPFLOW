//! FFmpeg work: probing, audio extraction, rendering, thumbnails.
//! Low memory changes how a render runs (threads, buffers), never its size or quality.
use crate::{captions, engine::Engine, error::{Error, Result}, jobs::JobCtx, util::*};
use serde_json::{json, Value};
use std::{path::{Path, PathBuf}, process::Stdio, time::Duration};
use tokio::{io::{AsyncBufReadExt, AsyncReadExt, BufReader}, process::Command};

pub fn command(bin: &Path) -> Command {
    let mut c = Command::new(bin);
    c.stdin(Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    c.creation_flags(0x0800_0000 | 0x0000_4000); // no console window, below-normal priority
    c
}

pub struct Out { pub ok: bool, pub code: Option<i32>, pub stdout: String, pub stderr: String }

/// Runs a tool, reporting `out_time` progress and stopping promptly when the job is cancelled.
pub async fn run(mut cmd: Command, cx: Option<&JobCtx>, mut on_line: impl FnMut(&str)) -> Result<Out> {
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()
        .map_err(|e| Error::permanent("tool_missing", "A video tool Clipflow needs could not be started.").hint("Reinstall Clipflow. Some antivirus programs remove these tools.").detail(e.to_string()))?;
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut err = child.stderr.take().unwrap();
    let errs = tokio::spawn(async move {
        let mut keep: Vec<u8> = vec![];
        let mut b = [0u8; 8192];
        while let Ok(n) = err.read(&mut b).await {
            if n == 0 { break; }
            keep.extend_from_slice(&b[..n]);
            if keep.len() > 40_000 { keep.drain(..keep.len() - 20_000); }
        }
        String::from_utf8_lossy(&keep).into_owned()
    });
    let mut stdout = String::new();
    let mut tick = tokio::time::interval(Duration::from_millis(300));
    loop {
        tokio::select! {
            l = lines.next_line() => match l {
                Ok(Some(l)) => { on_line(&l); if stdout.len() < 4_000_000 { stdout.push_str(&l); stdout.push('\n'); } }
                _ => break,
            },
            _ = tick.tick() => if cx.map(|c| c.stopped()).unwrap_or(false) { let _ = child.kill().await; return Err(Error::cancelled()); }
        }
    }
    let st = loop {
        tokio::select! {
            s = child.wait() => break s?,
            _ = tick.tick() => if cx.map(|c| c.stopped()).unwrap_or(false) { let _ = child.kill().await; return Err(Error::cancelled()); }
        }
    };
    Ok(Out { ok: st.success(), code: st.code(), stdout, stderr: errs.await.unwrap_or_default() })
}

fn out_of_memory(o: &Out) -> bool {
    let e = o.stderr.to_lowercase();
    e.contains("cannot allocate memory") || e.contains("out of memory") || e.contains("malloc of size") || matches!(o.code, None | Some(137) | Some(-1073741801) | Some(-1073740791))
}
fn ff_error(o: &Out, what: &str) -> Error {
    let e = &o.stderr;
    let tail: String = e.lines().rev().take(12).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
    if out_of_memory(o) { return Error::retry("out_of_memory", "There wasn't enough free memory to finish the video.").detail(tail); }
    if e.contains("No space left") { return Error::permanent("disk_full", "The disk is full.").hint("Free some space or move the media folder in Settings, then retry.").detail(tail); }
    if e.contains("Invalid data found") || e.contains("moov atom not found") { return Error::permanent("bad_video", "This video file is damaged or incomplete.").hint("Try another copy of the video.").detail(tail); }
    Error::permanent("ffmpeg", what).detail(tail)
}

#[derive(Debug, Clone)]
pub struct Info { pub duration: f64, pub width: u32, pub height: u32, pub audio: bool, pub fps: f64 }
pub async fn probe(eng: &Engine, p: &Path) -> Result<Info> {
    let mut c = command(&eng.cfg.ffprobe);
    c.args(["-v", "error", "-show_entries", "format=duration:stream=codec_type,width,height,avg_frame_rate,duration:stream_disposition=attached_pic:stream_side_data=rotation", "-of", "json"]).arg(p);
    let o = run(c, None, |_| {}).await?;
    if !o.ok { return Err(ff_error(&o, "This video could not be read.")); }
    let v: Value = serde_json::from_str(&o.stdout)?;
    let st: Vec<&Value> = v["streams"].as_array().into_iter().flatten().collect();
    let vid = st.iter().find(|s| s["codec_type"] == "video" && s["disposition"].n("attached_pic") == 0);
    let (mut w, mut h) = vid.map(|s| (s.n("width") as u32, s.n("height") as u32)).unwrap_or((0, 0));
    let rot = vid.and_then(|s| s["side_data_list"].as_array()).into_iter().flatten().map(|d| d.f("rotation")).find(|r| *r != 0.0).unwrap_or(0.0);
    if (rot.abs() as i64) % 180 == 90 { std::mem::swap(&mut w, &mut h); }
    let fps = vid.map(|s| s.s("avg_frame_rate")).and_then(|r| { let (a, b) = r.split_once('/')?; let (a, b): (f64, f64) = (a.parse().ok()?, b.parse().ok()?); (b > 0.0).then(|| a / b) }).unwrap_or(0.0);
    let duration = v["format"].of("duration").or_else(|| st.iter().filter_map(|s| s.of("duration")).reduce(f64::max)).unwrap_or(0.0);
    Ok(Info { duration, width: w, height: h, audio: st.iter().any(|s| s["codec_type"] == "audio"), fps })
}

/// Small mono file for transcription. 25 minutes is about 6 MB.
pub async fn extract_audio(cx: &JobCtx, src: &Path, dst: &Path, start: f64, dur: f64) -> Result<()> {
    let mut c = command(&cx.eng.cfg.ffmpeg);
    c.args(["-y", "-v", "error", "-ss", &format!("{start:.3}"), "-t", &format!("{dur:.3}"), "-i"]).arg(src)
        .args(["-vn", "-ac", "1", "-ar", "16000", "-b:a", "32k", "-f", "mp3"]).arg(dst);
    let o = run(c, Some(cx), |_| {}).await?;
    if !o.ok { return Err(ff_error(&o, "The sound could not be read from this video.")); }
    Ok(())
}

/// Small still frames for the vision model and thumbnail choice.
pub async fn stills(cx: &JobCtx, src: &Path, times: &[f64], width: u32) -> Result<Vec<Vec<u8>>> {
    let mut out = vec![];
    for t in times {
        let mut c = command(&cx.eng.cfg.ffmpeg);
        let tmp = cx.eng.media_sub("work")?.join(format!("still-{}.jpg", id()));
        c.args(["-y", "-v", "error", "-threads", "1", "-ss", &format!("{:.3}", t.max(0.0)), "-i"]).arg(src)
            .args(["-frames:v", "1", "-vf", &format!("scale={width}:-2"), "-q:v", "5"]).arg(&tmp);
        let o = run(c, Some(cx), |_| {}).await?;
        if let Ok(b) = std::fs::read(&tmp) { if o.ok && !b.is_empty() { out.push(b); } }
        let _ = std::fs::remove_file(&tmp);
    }
    Ok(out)
}

pub fn dims(aspect: &str, profile: &str) -> (u32, u32) {
    let light = profile == "light";
    match (aspect, light) {
        ("1:1", false) => (1080, 1080), ("1:1", true) => (720, 720),
        ("4:5", false) => (1080, 1350), ("4:5", true) => (720, 900),
        ("16:9", false) => (1920, 1080), ("16:9", true) => (1280, 720),
        (_, false) => (1080, 1920), (_, true) => (720, 1280),
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tier { pub name: &'static str, pub threads: usize, pub lookahead: u32, pub lean: bool, pub need_mb: u64 }
/// How to run a render with the memory there is. Same size, same preset, same quality target in all of them.
pub const TIERS: &[Tier] = &[
    Tier { name: "fast", threads: 0, lookahead: 40, lean: false, need_mb: 2400 },
    Tier { name: "balanced", threads: 2, lookahead: 20, lean: false, need_mb: 1200 },
    Tier { name: "careful", threads: 1, lookahead: 10, lean: true, need_mb: 620 },
];
pub fn tier_for(free: u64, light: bool) -> Option<usize> {
    let k = if light { 2 } else { 1 };
    TIERS.iter().position(|t| free >= t.need_mb / k)
}

fn frame_filter(plan: &Value, src: &Info, w: u32, h: u32, zoom: f64) -> String {
    let r = &plan["reframe"];
    let (sa, ta) = (src.width.max(1) as f64 / src.height.max(1) as f64, w as f64 / h as f64);
    let even = |x: f64| ((x / 2.0).round() * 2.0) as u32;
    if r.s("mode") == "blur" && (sa / ta - 1.0).abs() > 0.05 {
        let (bw, bh) = (even(w as f64 / 6.0), even(h as f64 / 6.0));
        // Trim the sides a little so the picture fills more of a tall frame.
        let trim = if sa > ta { (1.28f64).min(sa / ta) } else { 1.0 } * zoom;
        return format!("split[fa][fb];[fa]scale={bw}:{bh}:force_original_aspect_ratio=increase:flags=bilinear,crop={bw}:{bh},boxblur=6:2,eq=brightness=-0.10:saturation=1.1,scale={w}:{h}:flags=bicubic[bg];[fb]crop=iw/{trim:.4}:ih/{:.4},scale={w}:{h}:force_original_aspect_ratio=decrease:force_divisible_by=2:flags=lanczos[fg];[bg][fg]overlay=(W-w)/2:(H-h)/2", zoom);
    }
    let x = r.of("x").unwrap_or(0.5).clamp(0.0, 1.0);
    format!("scale={}:{}:force_original_aspect_ratio=increase:flags=lanczos,crop={w}:{h}:(iw-ow)*{x:.3}:(ih-oh)*0.38", even(w as f64 * zoom), even(h as f64 * zoom))
}

struct Piece { src: f64, dur: f64, at: f64, zoom: f64, first: bool, last: bool, open: bool, close: bool }
fn pieces(plan: &Value) -> Vec<Piece> {
    let c = captions::cuts(plan);
    let punch = plan.s("transition") == "punch";
    let (mut at, mut out) = (0.0, vec![]);
    for (i, (a, b)) in c.iter().enumerate() {
        let zoom = if punch && i % 2 == 1 { 1.09 } else { 1.0 };
        // Long cuts are split so a restart only repeats a few seconds of work.
        let n = ((b - a) / 14.0).ceil().max(1.0) as usize;
        let step = ((b - a) / n as f64 * 30.0).round() / 30.0;
        for k in 0..n {
            let s = a + step * k as f64;
            let d = if k + 1 == n { b - s } else { step };
            out.push(Piece { src: s, dur: d, at, zoom, first: i == 0 && k == 0, last: i + 1 == c.len() && k + 1 == n, open: k == 0, close: k + 1 == n });
            at += d;
        }
    }
    out
}

pub struct Rendered { pub path: PathBuf, pub duration: f64, pub width: u32, pub height: u32, pub tier: String }

/// Renders a version. Finished pieces are kept, so an interrupted render continues where it stopped.
pub async fn render(cx: &JobCtx, plan: &Value, words: &[Value], media: &Path, offset: f64, key: &str, song: Option<&Path>) -> Result<Rendered> {
    let eng = &cx.eng;
    let light = plan.s("profile") == "light";
    let (w, h) = dims(&plan.s("aspect"), &plan.s("profile"));
    if !media.exists() { return Err(Error::permanent("source_missing", "The source video is no longer on this PC.").hint("It may have been cleaned up or moved. Use “Send back” to fetch it again.")); }
    let info = probe(eng, media).await?;
    if info.width == 0 { return Err(Error::permanent("no_picture", "This file has sound but no picture.").hint("Attach a video file instead.")); }
    let dir = eng.media_sub("work")?.join(format!("render-{key}"));
    std::fs::create_dir_all(dir.join("fonts"))?;
    for f in std::fs::read_dir(eng.fonts_dir())?.flatten() { let to = dir.join("fonts").join(f.file_name()); if !to.exists() { std::fs::copy(f.path(), to)?; } }
    std::fs::write(dir.join("cap.ass"), captions::ass(plan, words, w, h))?;
    let ps = pieces(plan);
    let total: f64 = ps.iter().map(|p| p.dur).sum();
    if total < 1.0 { return Err(Error::invalid("The chosen part of the video is too short.")); }

    let mut tier = match tier_for(eng.free_mb(), light) {
        Some(t) => t,
        None => return Err(Error::wait("low_memory", format!("Only {} MB of memory is free. Waiting for more, so the video keeps its full quality.", eng.free_mb()), 90)
            .hint(if light { "Close other programs to let it start." } else { "Close other programs to let it start, or choose the light profile for this video." })),
    };
    cx.note(&format!("Rendering at {w}×{h}, {} mode ({} MB of memory free)", TIERS[tier].name, eng.free_mb()));
    let trans = plan.s("transition");
    let mut list = String::new();
    for (i, p) in ps.iter().enumerate() {
        cx.check()?;
        let name = format!("p{i:03}.mp4");
        list += &format!("file '{name}'\n");
        let done = dir.join(format!("p{i:03}.ok"));
        if done.exists() && dir.join(&name).exists() { cx.progress((p.at + p.dur) / total * 0.92); continue; }
        loop {
            let t = TIERS[tier];
            let threads = if t.threads == 0 { std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).min(6) } else { t.threads };
            let mut vf = format!("[0:v:0]setpts=PTS-STARTPTS,fps=30,{}", frame_filter(plan, &info, w, h, p.zoom));
            if plan.b("enhance") { vf += ",eq=contrast=1.04:saturation=1.10,unsharp=3:3:0.35"; }
            vf += &format!(",setsar=1,setpts=PTS+{:.4}/TB,ass=cap.ass:fontsdir=fonts,setpts=PTS-{:.4}/TB", p.at, p.at);
            if trans == "fade" {
                if p.open && !p.first { vf += ",fade=t=in:st=0:d=0.16"; }
                if p.close && !p.last { vf += &format!(",fade=t=out:st={:.3}:d=0.16", (p.dur - 0.16).max(0.0)); }
            } else if trans == "flash" && p.open && !p.first { vf += ",fade=t=in:st=0:d=0.2:color=white"; }
            vf += ",format=yuv420p[v]";
            let mut c = command(&eng.cfg.ffmpeg);
            c.current_dir(&dir).args(["-y", "-v", "error", "-progress", "pipe:1", "-nostats"]);
            if t.lean { c.args(["-filter_threads", "1", "-filter_complex_threads", "1"]); }
            c.args(["-threads", &threads.min(4).to_string(), "-ss", &format!("{:.4}", (p.src - offset).max(0.0)), "-t", &format!("{:.4}", p.dur + 0.2), "-i"]).arg(media)
                .args(["-filter_complex", &vf, "-map", "[v]", "-an", "-frames:v", &((p.dur * 30.0).round() as i64).max(1).to_string(),
                    "-c:v", "libx264", "-preset", "medium", "-crf", "19", "-maxrate", "14M", "-bufsize", "28M", "-profile:v", "high", "-g", "60", "-bf", "2", "-threads", &threads.to_string(),
                    "-x264-params", &format!("rc-lookahead={}:sync-lookahead=0:ref=3:open-gop=0", t.lookahead),
                    "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709", "-video_track_timescale", "15360", &name]);
            let o = run(c, Some(cx), |l| if let Some(us) = l.strip_prefix("out_time_us=").and_then(|x| x.parse::<f64>().ok()) { cx.progress((p.at + (us / 1e6).clamp(0.0, p.dur)) / total * 0.92); }).await?;
            if o.ok { std::fs::write(&done, b"")?; break; }
            if out_of_memory(&o) && tier + 1 < TIERS.len() {
                tier += 1;
                cx.warn("Memory ran short. Continuing more slowly at the same quality.", None);
                continue;
            }
            let mut e = ff_error(&o, "The video could not be rendered.");
            if e.code == "out_of_memory" { e = e.after(180).hint(if light { "Close other programs, then retry." } else { "Close other programs, or choose the light profile for this video." }); }
            return Err(e);
        }
    }

    // Sound is processed in one pass so loudness is even across cuts.
    let mut c = command(&eng.cfg.ffmpeg);
    c.current_dir(&dir).args(["-y", "-v", "error"]);
    let m = &plan["music"];
    let under = m.s("mode") == "under" && info.audio;
    // Song input: repeated if it is short, starting where it comes alive, with soft ends.
    let bed = |i: usize, lufs: i32| format!("[{i}:a:0]atrim=0:{total:.4},asetpts=PTS-STARTPTS,aresample=48000,aformat=channel_layouts=stereo,loudnorm=I={lufs}:TP=-1.5:LRA=11,aresample=48000,afade=t=in:d=0.4,afade=t=out:st={:.3}:d=1.2", (total - 1.2).max(0.0));
    let song_in = |c: &mut Command, s: &Path| { c.args(["-stream_loop", "-1", "-ss", &format!("{:.2}", m.f("from")), "-t", &format!("{:.2}", total + 1.0), "-i"]).arg(s); };
    if let Some(s) = song.filter(|_| !under) {
        song_in(&mut c, s);
        c.args(["-filter_complex", &format!("{},apad=whole_dur={total:.4}[a]", bed(0, -15)), "-map", "[a]", "-t", &format!("{total:.4}")]);
    } else if info.audio {
        let cs = captions::cuts(plan);
        let base = (cs.iter().map(|c| c.0).fold(f64::MAX, f64::min) - offset).max(0.0);
        let end = cs.iter().map(|c| c.1).fold(0.0, f64::max) - offset;
        c.args(["-ss", &format!("{base:.4}"), "-t", &format!("{:.4}", end - base + 0.5), "-i"]).arg(media);
        let n = cs.len();
        let mut f = format!("[0:a:0]aresample=48000,aformat=channel_layouts=stereo,asplit={n}{};", (0..n).map(|i| format!("[s{i}]")).collect::<String>());
        for (i, (a, b)) in cs.iter().enumerate() {
            let (s, d) = (a - offset - base, b - a);
            f += &format!("[s{i}]atrim={s:.4}:{:.4},asetpts=PTS-STARTPTS,apad=whole_dur={d:.4},atrim=0:{d:.4},afade=t=in:d=0.012,afade=t=out:st={:.4}:d=0.012[a{i}];", s + d, (d - 0.012).max(0.0));
        }
        f += &format!("{}concat=n={n}:v=0:a=1,loudnorm=I=-14:TP=-1.5:LRA=11,aresample=48000[v]", (0..n).map(|i| format!("[a{i}]")).collect::<String>());
        // A quiet song under the voice, well below it so every word stays clear.
        f += &match song { Some(s) => { song_in(&mut c, s); format!(";{}[m];[v][m]amix=inputs=2:duration=first:normalize=0,alimiter=limit=0.9:level=0[a]", bed(1, -32)) } None => ";[v]anull[a]".into() };
        c.args(["-filter_complex", &f, "-map", "[a]"]);
    } else {
        c.args(["-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo", "-t", &format!("{total:.4}")]);
    }
    c.args(["-c:a", "aac", "-b:a", "128k", "a.m4a"]);
    let o = run(c, Some(cx), |_| {}).await?;
    if !o.ok { return Err(ff_error(&o, "The sound could not be processed.")); }
    cx.progress(0.96);

    std::fs::write(dir.join("list.txt"), list)?;
    let mut c = command(&eng.cfg.ffmpeg);
    c.current_dir(&dir).args(["-y", "-v", "error", "-f", "concat", "-safe", "0", "-i", "list.txt", "-i", "a.m4a", "-map", "0:v", "-map", "1:a", "-c", "copy", "-t", &format!("{total:.4}"), "-movflags", "+faststart", "-map_metadata", "-1", "out.mp4"]);
    let o = run(c, Some(cx), |_| {}).await?;
    if !o.ok { return Err(ff_error(&o, "The finished video could not be put together.")); }
    let out = probe(eng, &dir.join("out.mp4")).await?;
    if (out.duration - total).abs() > 0.6 || out.width != w || out.height != h || !out.audio {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(Error::retry("bad_render", "The finished video didn't pass its check, so it will be made again.").detail(format!("{out:?}, expected {total:.2}s {w}x{h}")));
    }
    let dst = eng.media_sub("videos")?.join(format!("{key}.mp4"));
    if std::fs::rename(dir.join("out.mp4"), &dst).is_err() { std::fs::copy(dir.join("out.mp4"), &dst)?; }
    let _ = std::fs::remove_dir_all(&dir);
    Ok(Rendered { path: dst, duration: out.duration, width: w, height: h, tier: TIERS[tier].name.into() })
}

/// Seconds into a song at which it has reached its normal loudness. Many tracks open with a long quiet build-up.
pub async fn lively_from(cx: &JobCtx, f: &Path) -> Result<f64> {
    let mut c = command(&cx.eng.cfg.ffmpeg);
    c.args(["-v", "error", "-t", "100", "-i"]).arg(f).args(["-af", "aresample=16000,aformat=channel_layouts=mono,asetnsamples=16000,astats=metadata=1:reset=1,ametadata=print:key=lavfi.astats.Overall.RMS_level:file=-", "-f", "null", "-"]);
    let o = run(c, Some(cx), |_| {}).await?;
    let v: Vec<f64> = o.stdout.lines().filter_map(|l| l.strip_prefix("lavfi.astats.Overall.RMS_level=")).map(|x| x.trim().parse::<f64>().ok().filter(|x| x.is_finite()).unwrap_or(-90.0)).collect();
    Ok(lively(&v))
}
fn lively(v: &[f64]) -> f64 {
    if v.len() < 20 { return 0.0; }
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    let usual = s[s.len() * 6 / 10];
    let i = (0..v.len() - 3).find(|i| v[*i..i + 3].iter().all(|x| *x >= usual - 4.0)).unwrap_or(0);
    // The start of the song is fine if it isn't held back for long.
    if i < 3 { 0.0 } else { i as f64 }
}
/// True if the range has sound worth keeping. Many clips carry an empty sound track.
pub async fn audible(cx: &JobCtx, f: &Path, start: f64, dur: f64) -> Result<bool> {
    if !probe(&cx.eng, f).await?.audio { return Ok(false); }
    let mut c = command(&cx.eng.cfg.ffmpeg);
    c.args(["-v", "info", "-nostats", "-ss", &format!("{start:.3}"), "-t", &format!("{dur:.3}"), "-i"]).arg(f).args(["-map", "0:a:0", "-af", "volumedetect", "-f", "null", "-"]);
    let o = run(c, Some(cx), |_| {}).await?;
    let max = o.stderr.split("max_volume:").nth(1).and_then(|x| x.split_whitespace().next()).and_then(|x| x.parse::<f64>().ok());
    Ok(max.map(|m| m > -45.0).unwrap_or(o.ok))
}

/// A still from the clip with the title over it.
pub async fn thumbnail(cx: &JobCtx, plan: &Value, media: &Path, offset: f64, key: &str) -> Result<PathBuf> {
    let (w, h) = dims(&plan.s("aspect"), "full");
    let info = probe(&cx.eng, media).await?;
    let dir = cx.eng.media_sub("work")?.join(format!("thumb-{key}"));
    std::fs::create_dir_all(dir.join("fonts"))?;
    for f in std::fs::read_dir(cx.eng.fonts_dir())?.flatten() { std::fs::copy(f.path(), dir.join("fonts").join(f.file_name()))?; }
    let text = plan.s("thumb_text");
    let post = plan.s("kind") == "text";
    std::fs::write(dir.join("t.ass"), if post { captions::text_still(plan, w, h) } else { captions::thumb_ass(&text, &plan["style"].s("font"), w, h) })?;
    let dst = cx.eng.media_sub("thumbnails")?.join(format!("{key}.jpg"));
    let mut vf = format!("[0:v:0]setpts=PTS-STARTPTS,{},{}setsar=1", frame_filter(plan, &info, w, h, 1.0), if post { "" } else { "eq=contrast=1.06:saturation=1.15," });
    if post || !text.is_empty() { vf += ",ass=t.ass:fontsdir=fonts"; }
    vf += "[v]";
    let mut c = command(&cx.eng.cfg.ffmpeg);
    c.current_dir(&dir).args(["-y", "-v", "error", "-threads", "1", "-ss", &format!("{:.3}", (plan.f("thumb_at") - offset).max(0.0)), "-i"]).arg(media)
        .args(["-filter_complex", &vf, "-map", "[v]", "-frames:v", "1", "-q:v", "3"]).arg(&dst);
    let o = run(c, Some(cx), |_| {}).await?;
    let _ = std::fs::remove_dir_all(&dir);
    if !o.ok || !dst.exists() { return Err(ff_error(&o, "The thumbnail could not be made.")); }
    Ok(dst)
}

/// The moving dark background of a text post. Small, because it is only a soft gradient that is scaled up.
pub async fn backdrop(cx: &JobCtx, plan: &Value, key: &str) -> Result<PathBuf> {
    let (w, h) = dims(&plan.s("aspect"), "full");
    let (w, h) = ((w / 2) & !1, (h / 2) & !1);
    let dst = cx.eng.media_sub("work")?.join(format!("backdrop-{key}.mkv"));
    if dst.exists() { return Ok(dst); }
    let tmp = dst.with_extension("part.mkv");
    // Black over most of the frame with a deep gold glow in one corner. Drawn once, then moved slowly behind the text.
    let (bw, bh) = ((w * 5 / 4) & !1, (h * 5 / 4) & !1);
    let glow = "(0.95*exp(-(pow((X/W-1.0)/0.55,2)+pow((Y/H-1.02)/0.42,2)))+0.30*exp(-(pow((X/W+0.05)/0.5,2)+pow((Y/H+0.03)/0.25,2))))";
    let g = format!("color=black:s={bw}x{bh}:r=30:d=0.04,format=gbrp,geq=r='132*{glow}':g='92*{glow}':b='6*{glow}',loop=-1:1:0,setpts=N/30/TB,trim=duration={:.3},crop={w}:{h}:x='(iw-ow)*(0.5+0.5*sin(t/5))':y='(ih-oh)*(0.5+0.5*cos(t/7))',scale=out_color_matrix=bt709,noise=c0s=3:c0f=t+u,format=yuv420p", plan.f("end") + 0.5);
    let mut c = command(&cx.eng.cfg.ffmpeg);
    c.args(["-y", "-v", "error", "-f", "lavfi", "-i", &g, "-c:v", "libx264", "-preset", "ultrafast", "-crf", "12", "-threads", "1"]).arg(&tmp);
    let o = run(c, Some(cx), |_| {}).await?;
    if !o.ok { return Err(ff_error(&o, "The background could not be made.")); }
    std::fs::rename(&tmp, &dst)?;
    Ok(dst)
}

pub fn info_json(i: &Info) -> Value { json!({"duration": i.duration, "width": i.width, "height": i.height, "audio": i.audio, "fps": i.fps}) }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn songs_start_where_they_come_alive() {
        let slow: Vec<f64> = (0..60).map(|i| if i < 15 { -45.0 } else { -18.0 }).collect();
        assert_eq!((lively(&slow), lively(&[-18.0; 60]), lively(&[-18.0; 5])), (15.0, 0.0, 0.0));
    }
    #[test]
    fn low_memory_never_lowers_quality() {
        assert_eq!(tier_for(8000, false), Some(0));
        assert_eq!(tier_for(1500, false), Some(1));
        assert_eq!(tier_for(700, false), Some(2));
        assert_eq!(tier_for(300, false), None);
        // Output size depends only on the chosen profile, never on memory.
        assert_eq!(dims("9:16", "full"), (1080, 1920));
        assert_eq!(dims("9:16", ""), (1080, 1920));
    }
}

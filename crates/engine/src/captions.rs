//! Caption timing and styling. Words are stored with their time in the source video; everything drawn
//! on screen is derived from them, so edits never need the AI again.
use crate::util::*;
use serde_json::{json, Value};

pub fn cuts(plan: &Value) -> Vec<(f64, f64)> {
    plan["cuts"].as_array().into_iter().flatten().map(|c| (c.f("s"), c.f("e"))).filter(|(a, b)| b > a).collect()
}
pub fn total(c: &[(f64, f64)]) -> f64 { c.iter().map(|(a, b)| b - a).sum() }

/// Source time to time in the finished video. None if it was cut out.
pub fn to_output(c: &[(f64, f64)], t: f64) -> Option<f64> {
    let mut at = 0.0;
    for (a, b) in c {
        if t >= *a - 0.001 && t <= *b + 0.001 { return Some(at + (t - a).max(0.0)); }
        at += b - a;
    }
    None
}
fn snap(t: f64) -> f64 { (t * 30.0).round() / 30.0 }

/// Removes long pauses between words. Keeps a little air so it doesn't feel chopped.
pub fn tighten(words: &[Value], start: f64, end: f64) -> Vec<(f64, f64)> {
    const MAX_GAP: f64 = 0.65;
    const PAD: f64 = 0.14;
    let inside: Vec<(f64, f64)> = words.iter().map(|w| (w.f("s"), w.f("e"))).filter(|(s, e)| *s >= start - 0.05 && *e <= end + 0.05).collect();
    if inside.is_empty() { return vec![(snap(start), snap(end))]; }
    let mut out = vec![];
    let mut a = (inside[0].0 - PAD).max(start);
    let mut last = inside[0].1;
    for (s, e) in inside.iter().skip(1) {
        if s - last > MAX_GAP {
            out.push((a, last + PAD));
            a = (s - PAD).max(last + PAD);
        }
        last = last.max(*e);
    }
    out.push((a, (last + 0.3).min(end.max(last))));
    // Avoid flashes shorter than a third of a second.
    let mut merged: Vec<(f64, f64)> = vec![];
    for (a, b) in out {
        match merged.last_mut() { Some(m) if b - a < 0.35 || m.1 - m.0 < 0.35 => m.1 = b, _ => merged.push((a, b)) }
    }
    merged.into_iter().map(|(a, b)| (snap(a), snap(b))).filter(|(a, b)| b > a).collect()
}

pub struct Line { pub s: f64, pub e: f64, pub words: Vec<(String, f64, f64)> }

/// Groups words into short on-screen lines, timed for the finished video.
pub fn lines(words: &[Value], c: &[(f64, f64)], max_chars: usize) -> Vec<Line> {
    let mut out: Vec<Line> = vec![];
    let mut cur: Vec<(String, f64, f64)> = vec![];
    let mut len = 0;
    let end = total(c);
    for w in words {
        let mid = (w.f("s") + w.f("e")) / 2.0;
        let Some(_) = to_output(c, mid) else { continue };
        let s = to_output(c, w.f("s")).or(to_output(c, mid)).unwrap();
        let e = to_output(c, w.f("e")).or(to_output(c, mid)).unwrap().max(s + 0.04);
        let t = w.s("w");
        let n = t.chars().count();
        let gap = cur.last().map(|p| s - p.2).unwrap_or(0.0);
        let ends = cur.last().map(|p| p.0.ends_with(['.', '!', '?', '…', '।', '。'])).unwrap_or(false);
        if !cur.is_empty() && (len + 1 + n > max_chars || gap > 0.5 || ends || s - cur[0].1 > 2.6) { push(&mut out, &mut cur); len = 0; }
        len += n + if cur.is_empty() { 0 } else { 1 };
        cur.push((t, s, e));
    }
    push(&mut out, &mut cur);
    // Hold each line until the next one when they are close, so captions don't flicker.
    for i in 0..out.len() {
        let next = out.get(i + 1).map(|l| l.s).unwrap_or(end);
        let e = out[i].e;
        out[i].e = if next - e < 0.35 { next } else { e + 0.15 }.min(end);
    }
    out.retain(|l| l.e > l.s);
    out
}
fn push(out: &mut Vec<Line>, cur: &mut Vec<(String, f64, f64)>) {
    if cur.is_empty() { return; }
    let w = std::mem::take(cur);
    out.push(Line { s: w[0].1, e: w[w.len() - 1].2, words: w });
}

/// What the caption editor shows.
pub fn editable(words: &[Value], c: &[(f64, f64)]) -> Vec<Value> {
    let mut out = vec![];
    let mut cur: Vec<&Value> = vec![];
    let flush = |cur: &mut Vec<&Value>, out: &mut Vec<Value>| {
        if cur.is_empty() { return; }
        let (a, b) = (cur[0].f("s"), cur[cur.len() - 1].f("e"));
        out.push(json!({"src_s": a, "src_e": b, "at": to_output(c, (cur[0].f("s") + cur[0].f("e")) / 2.0), "text": cur.iter().map(|w| w.s("w")).collect::<Vec<_>>().join(" ")}));
        cur.clear();
    };
    for w in words {
        if to_output(c, (w.f("s") + w.f("e")) / 2.0).is_none() { continue; }
        let long = cur.iter().map(|w| w.s("w").len() + 1).sum::<usize>() > 34;
        let ends = cur.last().map(|p| p.s("w").ends_with(['.', '!', '?', '।'])).unwrap_or(false);
        if long || ends { flush(&mut cur, &mut out); }
        cur.push(w);
    }
    flush(&mut cur, &mut out);
    out
}
/// Applies edited lines. Unchanged lines keep exact word timing; changed ones are re-spread.
pub fn apply_edits(words: &[Value], edits: &[Value]) -> Vec<Value> {
    let mut out: Vec<Value> = words.to_vec();
    for e in edits {
        let (a, b) = (e.f("src_s"), e.f("src_e"));
        let within = |w: &Value| w.f("s") >= a - 0.001 && w.f("e") <= b + 0.001;
        let old = out.iter().filter(|w| within(w)).map(|w| w.s("w")).collect::<Vec<_>>().join(" ");
        let text = e.s("text").split_whitespace().collect::<Vec<_>>().join(" ");
        if old == text { continue; }
        let same_count = old.split(' ').count() == text.split(' ').count() && !text.is_empty();
        if same_count {
            let mut it = text.split(' ');
            for w in out.iter_mut().filter(|w| within(w)) { if let Some(t) = it.next() { w["w"] = json!(t); } }
        } else {
            out.retain(|w| !within(w));
            out.extend(crate::ai::spread(&[json!({"start": a, "end": b, "text": text})]));
        }
    }
    out.sort_by(|x, y| x.f("s").total_cmp(&y.f("s")));
    out
}

pub fn srt(words: &[Value], c: &[(f64, f64)]) -> String {
    let f = |t: f64| { let ms = (t * 1000.0).round() as i64; format!("{:02}:{:02}:{:02},{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000) };
    lines(words, c, 38).iter().enumerate().map(|(i, l)| format!("{}\n{} --> {}\n{}\n\n", i + 1, f(l.s), f(l.e), l.words.iter().map(|w| w.0.as_str()).collect::<Vec<_>>().join(" "))).collect()
}

fn t(s: f64) -> String { let cs = (s.max(0.0) * 100.0).round() as i64; format!("{}:{:02}:{:02}.{:02}", cs / 360_000, cs / 6000 % 60, cs / 100 % 60, cs % 100) }
fn clean(s: &str) -> String { s.replace(['{', '}', '\\'], "").replace(['\n', '\r'], " ") }
pub fn wrap(s: &str, max: usize) -> Vec<String> {
    let words: Vec<&str> = s.split_whitespace().collect();
    let len: usize = words.iter().map(|w| w.chars().count() + 1).sum();
    // Aim for lines of similar length.
    let n = len.div_ceil(max).max(1);
    let target = (len / n + 3).min(max);
    let mut out: Vec<String> = vec![];
    for w in words {
        match out.last_mut() { Some(l) if l.chars().count() + 1 + w.chars().count() <= target.max(8) => { l.push(' '); l.push_str(w); } _ => out.push(w.into()) }
    }
    out
}

const WHITE: &str = "&H00FFFFFF";
const YELLOW: &str = "&H0000D4FF";
const BLACK: &str = "&H00000000";

/// Sets how long a text post runs and when each point appears, from how long it takes to read.
pub fn time_text(plan: &mut Value) {
    let read = |s: &str| 0.55 + s.split_whitespace().count() as f64 * 0.34;
    let mut at = (read(&plan.s("headline")) + 0.5).max(2.0);
    let mut times = vec![];
    for x in plan["points"].as_array().cloned().unwrap_or_default() { times.push(json!(snap(at))); at += read(x.as_str().unwrap_or("")).max(1.6); }
    let end = snap((at + 2.6).clamp(7.0, 58.0));
    for (k, v) in [("times", json!(times)), ("start", json!(0.0)), ("end", json!(end)), ("cuts", json!([{"s": 0.0, "e": end}])), ("thumb_at", json!(1.0)), ("thumb_text", json!("")), ("transition", json!("cut")), ("enhance", json!(false)), ("reframe", json!({"mode": "crop", "x": 0.5}))] { plan[k] = v; }
}
/// A text post: a headline, points that appear one after another, and the source. Everything is measured
/// first and shrunk together if needed, so it always stays clear of the buttons apps draw over a video.
fn text_events(plan: &Value, w: u32, h: u32, still: bool) -> (String, String) {
    let st = &plan["style"];
    let font = st.s("font");
    let family = match font.as_str() { "Anton" => "Anton", "Inter" => "Inter", _ => "Montserrat ExtraBold" };
    let caps = st.b("caps");
    let face = ttf_parser::Face::parse(match font.as_str() { "Anton" => &include_bytes!("../assets/fonts/Anton-Regular.ttf")[..], "Inter" => &include_bytes!("../assets/fonts/Inter-Bold.ttf")[..], _ => &include_bytes!("../assets/fonts/Montserrat-ExtraBold.ttf")[..] }, 0).ok();
    // Width of a text at size 1. The renderer's font size is the full line height of the font, not its em size.
    let width = |s: &str| -> f64 {
        let Some(f) = &face else { return s.chars().count() as f64 * 0.6 };
        let tall = f.tables().os2.map(|o| (o.windows_ascender() - o.windows_descender()) as f64).filter(|x| *x > 0.0).unwrap_or(f.height() as f64);
        s.chars().map(|c| f.glyph_index(c).and_then(|g| f.glyph_hor_advance(g)).map(|a| a as f64 / tall).unwrap_or(0.62)).sum::<f64>() * 1.015
    };
    let (wf, hf) = (w as f64, h as f64);
    let (left, right) = (wf * 0.083, wf * if h > w { 0.13 } else { 0.083 });
    let (top, bottom) = if hf / wf > 1.5 { (hf * 0.14, hf * 0.77) } else { (hf * 0.08, hf * 0.91) };
    let up = |x: &str| if caps { clean(x).to_uppercase() } else { clean(x) };
    let head = up(&plan.s("headline"));
    let points: Vec<String> = plan["points"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).map(|x| up(x)).collect();
    let unit = wf / 1080.0;
    // As few lines as fit, then the narrowest setting that keeps that number, so no word is left alone.
    let fill = |s: &str, max: f64| -> Vec<String> {
        let mut out: Vec<String> = vec![];
        for x in s.split_whitespace() { match out.last_mut() { Some(l) if width(l) + width(" ") + width(x) <= max => { l.push(' '); l.push_str(x); } _ => out.push(x.into()) } }
        out
    };
    let set = |s: &str, size: f64, room: f64| -> Vec<String> {
        let max = room / size;
        let best = fill(s, max);
        (1..12).map(|i| fill(s, max * (1.0 - i as f64 * 0.035))).take_while(|l| l.len() == best.len()).last().unwrap_or(best)
    };
    let indent = 44.0 * unit;
    let mut k = if points.is_empty() { 1.6 } else { 1.35 };
    let (hs, ps, hl, pl, gap, total) = loop {
        let (hs, ps, gap) = (116.0 * unit * k, 64.0 * unit * k, 46.0 * unit * k);
        let hl = set(&head, hs, wf - left - right);
        let pl: Vec<Vec<String>> = points.iter().map(|p| set(p, ps, wf - left - right - indent)).collect();
        let total = hl.len() as f64 * hs * 1.0 + if points.is_empty() { 0.0 } else { gap * 1.9 } + pl.iter().map(|l| l.len() as f64 * ps * 1.08).sum::<f64>() + gap * points.len().saturating_sub(1) as f64 + 110.0 * unit;
        let fits = hl.iter().map(|l| (l, hs)).chain(pl.iter().flatten().map(|l| (l, ps))).all(|(l, s)| width(l) * s <= wf - left - right * 0.6);
        if total <= bottom - top && fits || k < 0.42 { break (hs, ps, hl, pl, gap, total); }
        k *= 0.95;
    };
    let bold = if font == "Inter" { -1 } else { 0 };
    let styles = format!("Style: Head,{family},{:.0},{YELLOW},{YELLOW},{BLACK},&H96000000,{bold},0,0,0,100,100,0,0,1,0,{:.0},7,0,0,0,1\nStyle: Point,{family},{:.0},{YELLOW},{YELLOW},{BLACK},&H96000000,{bold},0,0,0,100,100,0,0,1,0,{:.0},7,0,0,0,1\nStyle: Src,Inter,{:.0},&H0085A9B5,&H0085A9B5,{BLACK},{BLACK},0,0,0,0,100,100,0,0,1,0,0,7,0,0,0,1\n", hs, 3.0 * unit, ps, 2.0 * unit, 34.0 * unit);
    let end = t(if still { 10.0 } else { plan.f("end") });
    let animate = !still && st.get("animate").map(|_| st.b("animate")).unwrap_or(true);
    let line = |s: f64, sty: &str, x: f64, y: f64, text: &str| {
        let (x, y) = (x.round() as i64, y.round() as i64);
        let mv = if animate { format!("\\move({x},{},{x},{y},0,260)\\fad(260,0)", y + (26.0 * unit) as i64) } else { format!("\\pos({x},{y})") };
        format!("Dialogue: 3,{},{end},{sty},,0,0,0,,{{{mv}}}{text}\n", t(if still { 0.0 } else { s }))
    };
    let mut y = top + ((bottom - top - total) * 0.38).max(0.0);
    let mut o = String::new();
    // Shown from the first frame, so the cover is never empty.
    for l in &hl { o += &format!("Dialogue: 3,{},{end},Head,,0,0,0,,{{\\pos({:.0},{y:.0})}}{l}\n", t(0.0), left); y += hs; }
    if !pl.is_empty() { y += gap * 0.75; o += &format!("Dialogue: 2,{},{end},Head,,0,0,0,,{{\\pos({left:.0},{y:.0})\\p1}}m 0 0 l {:.0} 0 {:.0} {:.0} 0 {:.0}{{\\p0}}\n", t(0.0), 150.0 * unit, 150.0 * unit, 9.0 * unit, 9.0 * unit); y += gap * 1.15; }
    for (i, p) in pl.iter().enumerate() {
        let s = plan["times"][i].as_f64().unwrap_or(0.0);
        o += &line(s, "Point", left, y, &format!("{{\\p1}}m 0 {:.0} l {:.0} {:.0} {:.0} {:.0} 0 {:.0}{{\\p0}}", ps * 0.44, 18.0 * unit, ps * 0.44, 18.0 * unit, ps * 0.44 + 18.0 * unit, ps * 0.44 + 18.0 * unit));
        for l in p { o += &line(s, "Point", left + indent, y, l); y += ps * 1.08; }
        y += gap;
    }
    if let Some(s) = plan.os("source_line") { y += 24.0 * unit - if pl.is_empty() { -gap } else { gap * 0.4 }; o += &format!("Dialogue: 3,{},{end},Src,,0,0,0,,{{\\pos({left:.0},{y:.0})}}Source: {}\n", t(0.0), clean(&s)); }
    (styles, o)
}
/// The complete post in one picture.
pub fn text_still(plan: &Value, w: u32, h: u32) -> String { text_script(plan, w, h, true) }
fn text_script(plan: &Value, w: u32, h: u32, still: bool) -> String {
    let (styles, ev) = text_events(plan, w, h, still);
    let mut s = format!("[Script Info]\nScriptType: v4.00+\nPlayResX: {w}\nPlayResY: {h}\nWrapStyle: 2\nScaledBorderAndShadow: yes\nYCbCr Matrix: TV.709\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n{styles}Style: Bar,Inter,20,{YELLOW},{YELLOW},{BLACK},{BLACK},0,0,0,0,100,100,0,0,1,0,0,7,0,0,0,1\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n{ev}");
    if plan["style"].b("progress_bar") && !still { s += &bar(w, h, plan.f("end")); }
    s
}
fn bar(w: u32, h: u32, dur: f64) -> String {
    let bh = (10.0 * w.min(h) as f64 / 1080.0).round() as i64;
    format!("Dialogue: 4,{},{},Bar,,0,0,0,,{{\\an7\\pos(0,{})\\clip(0,0,0,{h})\\t(\\clip(0,0,{w},{h}))\\p1}}m 0 0 l {w} 0 {w} {bh} 0 {bh}{{\\p0}}\n", t(0.0), t(dur), h as i64 - bh)
}

/// Builds the subtitle script drawn over the video.
pub fn ass(plan: &Value, words: &[Value], w: u32, h: u32) -> String {
    if plan.s("kind") == "text" { return text_script(plan, w, h, false); }
    let c = cuts(plan);
    let dur = total(&c);
    let st = &plan["style"];
    let (style, font) = (st.os("caption_style").unwrap_or("box-highlight".into()), st.os("font").unwrap_or("Montserrat".into()));
    let family = match font.as_str() { "Anton" => "Anton", "Inter" => "Inter", _ => "Montserrat ExtraBold" };
    let unit = w.min(h) as f64 / 1080.0;
    let px = |v: f64| (v * unit).round() as i64;
    let boxed = style.starts_with("box");
    // Capitals are wider; `scale` is used by thumbnails. Lines fill about three quarters of the width.
    let scale = st.of("scale").unwrap_or(1.0);
    let k = scale * if st.b("caps") && font != "Anton" { 0.86 } else { 1.0 };
    let anton = font == "Anton";
    let size = px(k * if anton { 128.0 } else { 104.0 });
    let (card_step, card_max, small_step) = (px(k * 90.0 + 46.0) as f64, (22.0 / scale) as usize, px(k * 62.0 + 34.0) as f64);
    let main = if style == "box-yellow" { YELLOW } else { WHITE };
    let bold = if font == "Inter" { -1 } else { 0 };
    let caption_y = match st.s("caption_pos").as_str() { "middle" => 0.52, "top" => 0.24, _ => 0.70 } * h as f64;
    let mut s = format!("[Script Info]\nScriptType: v4.00+\nPlayResX: {w}\nPlayResY: {h}\nWrapStyle: 2\nScaledBorderAndShadow: yes\nYCbCr Matrix: TV.709\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n");
    let (bs, ol, sh) = if boxed { (3, px(20.0), 0) } else { (1, px(8.0), px(4.0)) };
    s += &format!("Style: Cap,{family},{size},{main},{main},{BLACK},{BLACK},{bold},0,0,0,100,100,0,0,{bs},{ol},{sh},5,40,40,40,1\n");
    let card = if style == "box-yellow" { YELLOW } else { WHITE };
    s += &format!("Style: Card,{family},{},{card},{card},{BLACK},{BLACK},{bold},0,0,0,100,100,0,0,3,{},0,5,40,40,40,1\n", px(k * if anton { 112.0 } else { 90.0 }), px(20.0));
    s += &format!("Style: Small,{family},{},{WHITE},{WHITE},{BLACK},{BLACK},{bold},0,0,0,100,100,0,0,3,{},0,5,40,40,40,1\n", px(k * if anton { 78.0 } else { 62.0 }), px(16.0));
    s += &format!("Style: Bar,Inter,20,{YELLOW},{YELLOW},{BLACK},{BLACK},0,0,0,0,100,100,0,0,1,0,0,7,0,0,0,1\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n");

    let caps = st.b("caps");
    let up = |x: &str| if caps { clean(x).to_uppercase() } else { clean(x) };
    // Each line is its own event, so the black boxes never overlap a neighbour's text.
    let card_lines = |text: &str, sty: &str, a: f64, b: f64, cy: f64, step: f64, max: usize, accent_last: bool| {
        let ls = wrap(&up(text), max);
        let top = cy - step * (ls.len() as f64 - 1.0) / 2.0;
        let mut o = String::new();
        for (i, l) in ls.iter().enumerate() {
            let col = if accent_last && ls.len() > 1 && i == ls.len() - 1 && style != "box-yellow" { format!("\\c{YELLOW}&") } else { String::new() };
            let y = (top + step * i as f64).round() as i64;
            let d = i as i64 * 70;
            o += &format!("Dialogue: 3,{},{},{sty},,0,0,0,,{{\\an5\\pos({},{y})\\fad(120,120)\\fscx92\\fscy92\\t({d},{},\\fscx100\\fscy100){col}}}{l}\n", t(a), t(b), w / 2, d + 140);
        }
        o
    };
    let top_y = h as f64 * if h > w { 0.215 } else { 0.17 };
    let mut ev = String::new();
    if plan.s("kind") == "topic" {
        if let Some(x) = plan.os("topic") { ev += &card_lines(&x, "Card", 0.0, dur, top_y, card_step, card_max, true); }
    } else {
        let hook = plan.os("hook").filter(|_| st.get("hook").map(|_| st.b("hook")).unwrap_or(true));
        let hook_end = if hook.is_some() { 3.2f64.min(dur) } else { 0.0 };
        if let Some(x) = hook { ev += &card_lines(&x, "Card", 0.0, hook_end, top_y, card_step, card_max, true); }
        if st.get("context_card").map(|_| st.b("context_card")).unwrap_or(true) {
            for x in plan["context"].as_array().into_iter().flatten() {
                let (a, b) = (x.f("s").max(hook_end + 0.15), x.f("e").min(dur));
                if b - a > 1.2 { ev += &card_lines(&x.s("text"), "Small", a, b, top_y, small_step, 30, false); }
            }
        }
        let max_chars = if anton { 22 } else { 18 };
        let y = caption_y.round() as i64;
        let highlight = style == "box-highlight" || style == "clean";
        let animate = st.get("animate").map(|_| st.b("animate")).unwrap_or(true);
        for l in lines(words, &c, max_chars) {
            let full: Vec<String> = l.words.iter().map(|w| up(&w.0)).collect();
            // Very long single words shrink to stay inside the frame.
            let n: usize = full.iter().map(|x| x.chars().count() + 1).sum::<usize>().max(1) - 1;
            let fit = if n > max_chars + 2 { format!("\\fs{}", size * (max_chars as i64 + 2) / n as i64) } else { String::new() };
            let pop = if animate { "\\fscx88\\fscy88\\t(0,90,\\fscx100\\fscy100)" } else { "" };
            if !(highlight && animate) {
                ev += &format!("Dialogue: 2,{},{},Cap,,0,0,0,,{{\\an5\\pos({},{y}){fit}{pop}}}{}\n", t(l.s), t(l.e), w / 2, full.join(" "));
                continue;
            }
            for i in 0..full.len() {
                let a = if i == 0 { l.s } else { l.words[i].1 };
                let b = if i + 1 < full.len() { l.words[i + 1].1 } else { l.e };
                if b - a < 0.01 { continue; }
                let text = full.iter().enumerate().map(|(k, x)| if k == i { format!("{{\\c{YELLOW}&}}{x}{{\\c{WHITE}&}}") } else { x.clone() }).collect::<Vec<_>>().join(" ");
                ev += &format!("Dialogue: 2,{},{},Cap,,0,0,0,,{{\\an5\\pos({},{y}){fit}{}}}{text}\n", t(a), t(b), w / 2, if i == 0 { pop } else { "" });
            }
        }
    }
    if st.b("progress_bar") {
        ev += &bar(w, h, dur);
    }
    s + &ev
}

/// Text laid over a thumbnail frame.
pub fn thumb_ass(text: &str, font: &str, w: u32, h: u32) -> String {
    let words: Vec<Value> = vec![];
    let plan = json!({"kind":"topic","topic":text,"cuts":[{"s":0.0,"e":10.0}],"style":{"font":font,"caption_style":"box-white","caps":true,"scale":1.55}});
    let mut s = ass(&plan, &words, w, h);
    s = regex::Regex::new(r"\\fad\(\d+,\d+\)\\fscx92\\fscy92\\t\([^)]*\)").unwrap().replace_all(&s, "").into_owned();
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    fn w(t: &str, s: f64, e: f64) -> Value { json!({"w": t, "s": s, "e": e}) }
    #[test]
    fn pauses_are_removed_and_times_follow() {
        let ws = vec![w("one", 10.0, 10.4), w("two", 10.5, 10.9), w("three", 13.0, 13.5), w("four.", 13.6, 14.0)];
        let c = tighten(&ws, 9.5, 14.5);
        assert_eq!(c.len(), 2);
        assert!(total(&c) < 2.9, "{}", total(&c));
        let ls = lines(&ws, &c, 20);
        assert!(ls.windows(2).all(|p| p[0].e <= p[1].s + 1e-6));
        let t3 = to_output(&c, 13.0).unwrap();
        assert!((t3 - (c[0].1 - c[0].0) - (13.0 - c[1].0)).abs() < 1e-6);
        assert!(to_output(&c, 12.0).is_none());
    }
    #[test]
    fn edits_keep_timing_when_word_count_matches() {
        let ws = vec![w("helo", 0.0, 0.5), w("world", 0.6, 1.0)];
        let c = vec![(0.0, 2.0)];
        let mut ed = editable(&ws, &c);
        ed[0]["text"] = json!("hello world");
        let out = apply_edits(&ws, &ed);
        assert_eq!((out[0].s("w"), out[1].f("s")), ("hello".into(), 0.6));
        ed[0]["text"] = json!("well hello world");
        assert_eq!(apply_edits(&ws, &ed).len(), 3);
    }
    #[test]
    fn text_posts_stay_inside_the_safe_area() {
        let long = "An unusually long sentence with many words that has to wrap over several lines here";
        for (points, w, h) in [(vec![], 1080, 1920), (vec!["Short."; 2], 1080, 1920), (vec![long; 5], 1080, 1920), (vec![long; 5], 1080, 1080), (vec![long; 4], 720, 1280)] {
            let mut p = json!({"kind": "text", "headline": "A headline that is about as long as a headline may ever get in this app, up to here", "points": points, "source_line": "example.com", "style": {"font": "Montserrat", "caps": true}});
            time_text(&mut p);
            assert!(p.f("end") >= 7.0 && p.f("end") <= 58.0);
            let a = ass(&p, &[], w, h);
            let low = regex::Regex::new(r"\\pos\(\d+,(\d+)\)").unwrap().captures_iter(&a).map(|c| c[1].parse::<u32>().unwrap()).max().unwrap();
            assert!(low as f64 <= h as f64 * if h > w { 0.79 } else { 0.94 }, "{low} of {h}");
        }
    }
    #[test]
    fn script_injection_is_removed() {
        let p = json!({"kind":"topic","topic":"a {\\pos(1,1)} b\nDialogue: x","cuts":[{"s":0.0,"e":5.0}],"style":{}});
        let a = ass(&p, &[], 1080, 1920);
        assert!(!a.contains("\\pos(1,1)"));
        assert!(!a.contains("\nDialogue: x"));
    }
}

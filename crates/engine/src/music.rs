//! Finds a fitting song for each video. YouTube and Facebook don't let apps use their music libraries, so the song in the
//! file comes from Kevin MacLeod's free collection (CC BY, credited under the post). On Instagram, whose library is open
//! to apps, a song from there is attached as well.
use crate::{brands, engine::Engine, error::{Error, Kind, Result}, jobs::JobCtx, media, meta, projects, util::*};
use serde_json::{json, Value};
use std::path::PathBuf;

const ARTIST: &str = "Kevin MacLeod";
pub const LICENCE: &str = "https://creativecommons.org/licenses/by/4.0/";

/// mood, feelings it needs, feelings that spoil it, words that hint at it
type Mood = (&'static str, &'static [&'static str], &'static [&'static str], &'static [&'static str]);
const MOODS: &[Mood] = &[
    ("serious", &["Driving", "Intense", "Suspenseful"], &["Humorous", "Bouncy", "Eerie", "Unnerving"], &["court", "fraud", "lawsuit", "bank", "police", "crisis", "crash", "layoff", "debt", "war", "tax", "accused", "scam", "ban"]),
    ("energetic", &["Driving", "Grooving", "Action"], &["Somber", "Eerie", "Unnerving", "Humorous"], &["record", "launch", "race", "fast", "billion", "million", "win", "sport", "ai", "growth"]),
    ("uplifting", &["Uplifting", "Bright", "Grooving"], &["Dark", "Eerie", "Unnerving", "Humorous", "Aggressive"], &["success", "founder", "built", "dream", "first", "help", "hope", "saved", "started"]),
    ("calm", &["Calming", "Relaxed"], &["Eerie", "Unnerving", "Intense", "Aggressive"], &["nature", "quiet", "sunset", "health", "sleep", "travel", "home", "slow"]),
    ("dark", &["Dark", "Mysterious"], &["Humorous", "Bright", "Bouncy"], &["death", "dies", "killed", "secret", "murder", "missing", "collapse"]),
    ("epic", &["Epic", "Driving"], &["Humorous", "Eerie", "Unnerving"], &["space", "history", "empire", "world", "rocket", "giant"]),
    ("sad", &["Somber", "Relaxed"], &["Humorous", "Bouncy", "Aggressive"], &["loss", "lost", "grief", "farewell", "tragedy"]),
    ("funny", &["Humorous", "Bouncy"], &["Dark", "Eerie", "Somber", "Intense"], &["funny", "joke", "weird", "bizarre", "hilarious", "prank"]),
];
/// What the AI may answer.
pub const ASK: &str = "The mood of background music that fits, one word: serious, energetic, uplifting, calm, dark, epic, sad or funny";

pub fn mood(said: &str, text: &str) -> &'static str {
    let said = said.to_lowercase();
    if let Some(m) = MOODS.iter().find(|m| said.contains(m.0)) { return m.0; }
    let low = text.to_lowercase();
    let words: Vec<&str> = low.split(|c: char| !c.is_alphanumeric()).collect();
    let hits = |m: &Mood| m.3.iter().filter(|w| words.contains(w)).count();
    // Of equals, `max_by_key` takes the last one.
    MOODS.iter().rev().max_by_key(|m| hits(m)).filter(|m| hits(m) > 0).map(|m| m.0).unwrap_or("uplifting")
}

fn seconds(s: &str) -> i64 { s.split(':').fold(0, |a, x| a * 60 + x.trim().parse::<i64>().unwrap_or(0)) }
/// The collection's list, kept for a month.
async fn catalogue(eng: &Engine) -> Result<Vec<Value>> {
    let f = eng.media_sub("music")?.join("list.json");
    let old = std::fs::read(&f).ok().and_then(|b| serde_json::from_slice::<Vec<Value>>(&b).ok()).filter(|l| !l.is_empty());
    let fresh = std::fs::metadata(&f).ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).map(|a| a.as_secs() < 30 * 86_400).unwrap_or(false);
    if let (Some(l), true) = (&old, fresh) { return Ok(l.clone()); }
    match load(eng).await {
        Ok(l) => { std::fs::write(&f, json!(l).to_string())?; Ok(l) }
        Err(e) => old.ok_or(e),
    }
}
async fn load(eng: &Engine) -> Result<Vec<Value>> {
    let r = eng.http.get(format!("{}/music/royalty-free/pieces.json", eng.cfg.endpoints.music)).timeout(std::time::Duration::from_secs(90)).send().await?;
    if !r.status().is_success() { return Err(crate::sources::http_reason(r.status().as_u16())); }
    let v: Value = r.json().await?;
    let l: Vec<Value> = v.as_array().into_iter().flatten().filter(|x| x.s("license").contains("creativecommons.org/licenses/by/") && x.s("url").starts_with(&eng.cfg.endpoints.music)).map(|x| {
        let list = |k: &str| x.s(k).split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect::<Vec<_>>();
        json!({"id": x.s("filename").trim_end_matches(".mp3"), "title": x.s("title"), "url": x.s("url"), "length": seconds(&x.s("length")), "feel": list("feel"), "with": list("instruments"), "genre": x.s("genre"), "bpm": x.s("bpm").parse::<i64>().unwrap_or(0)})
    }).filter(|x| !x.s("id").is_empty()).collect();
    if l.is_empty() { return Err(Error::retry("music", "The list of free music could not be read.")); }
    Ok(l)
}

/// How well a track suits a mood. Below zero it is never used by itself.
fn fit(t: &Value, m: &Mood) -> i64 {
    let feel: Vec<String> = t["feel"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect();
    let has = |l: &[&str]| feel.iter().filter(|f| l.contains(&f.as_str())).count() as i64;
    let good = m.1.iter().enumerate().filter(|(_, w)| feel.iter().any(|f| f == *w)).map(|(i, _)| 5 - i as i64).sum::<i64>();
    if good == 0 { return -100; }
    let mut s = good - 6 * has(m.2);
    // Groups in the collection: electronic, funk, rock and lounge suit short videos. Carols, polkas, ragtime, horror and medieval don't.
    s += match t.s("genre").as_str() { "7" | "16" | "18" | "6" | "8" => 5, "19" | "11" | "21" => 3, "24" | "5" | "12" | "2" => 0, "9" | "15" | "20" | "10" | "23" | "13" => -30, _ => -4 };
    for i in t["with"].as_array().into_iter().flatten().filter_map(|x| x.as_str()) {
        s += match i { "Synths" | "Synth" | "Drum Kit" | "Electric Guitar" | "Electric Piano" => 1, "Accordion" | "Tuba" | "Tubas" | "Pipe Organ" | "Lute" | "Banjo" | "Voice" | "Choir" | "Kazoo" | "Vocals" => -4, _ => 0 };
    }
    let low = t.s("title").to_lowercase();
    if ["waltz", "polka", "rag", "christmas", "holiday", "sting", "canon in d", "jingle", "carol", "rap", "feat"].iter().any(|w| low.split(|c: char| !c.is_alphanumeric()).any(|x| x == *w) || w.contains(' ') && low.contains(w)) { s -= 20; }
    if !(45..=600).contains(&t.n("length")) { s -= 10; }
    s
}
/// Leaves out songs in `skip` while others fit, and never repeats `not` if there is any other.
fn best(list: &[Value], mood: &str, skip: &[String], not: &str, seed: &str) -> Option<Value> {
    let m = MOODS.iter().find(|m| m.0 == mood).unwrap_or(&MOODS[2]);
    let mut l: Vec<(i64, &Value)> = list.iter().map(|t| (fit(t, m), t)).filter(|(s, _)| *s > 0).collect();
    l.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.s("id").cmp(&b.1.s("id"))));
    let fresh: Vec<_> = l.iter().filter(|(_, t)| !skip.contains(&t.s("id"))).take(12).collect();
    let l: Vec<_> = if fresh.is_empty() { let n = l.iter().filter(|(_, t)| t.s("id") != not).count(); l.iter().filter(|(_, t)| n == 0 || t.s("id") != not).take(12).collect() } else { fresh };
    // A cheerful song suits most videos when the mood has none of its own.
    if l.is_empty() { return if mood == "uplifting" { None } else { best(list, "uplifting", skip, not, seed) }; }
    let n = u64::from_str_radix(&sha(seed.as_bytes())[..12], 16).unwrap_or(0) as usize;
    Some(l[n % l.len()].1.clone())
}
/// Songs of the last videos, so they don't repeat.
fn recent(eng: &Engine, path: &str) -> Result<Vec<String>> {
    Ok(eng.db.all(&format!("SELECT DISTINCT json_extract(plan_json,'{path}') s FROM (SELECT plan_json FROM versions ORDER BY created_at DESC LIMIT 60) WHERE s IS NOT NULL"), &[])?.iter().filter_map(|r| r.os("s")).collect())
}
fn entry(t: &Value) -> Value { json!({"id": t.s("id"), "title": t.s("title"), "artist": ARTIST, "url": t.s("url"), "length": t.n("length")}) }

/// The credit the licence asks for, as it appears under the post.
pub fn credit(plan: &Value) -> Option<String> {
    let m = &plan["music"];
    m.os("title").filter(|_| !m.b("off")).map(|t| format!("Music: “{t}” by {} (incompetech.com), CC BY 4.0, {LICENCE}", m.os("artist").unwrap_or(ARTIST.into())))
}

fn file(eng: &Engine, id: &str) -> Result<PathBuf> { Ok(eng.media_sub("music")?.join(format!("{}.mp3", &sha(id.as_bytes())[..24]))) }
async fn fetch(cx: &JobCtx, m: &Value) -> Result<PathBuf> {
    let f = file(&cx.eng, &m.s("id"))?;
    if f.exists() {
        // The date of last use decides when it is tidied away.
        if let Ok(h) = std::fs::File::options().append(true).open(&f) { let _ = h.set_modified(std::time::SystemTime::now()); }
        return Ok(f);
    }
    if !m.s("url").starts_with(&cx.eng.cfg.endpoints.music) { return Err(Error::permanent("music", "This song has no download address.")); }
    crate::pipeline::download(cx, &m.s("url"), &f).await?;
    match media::probe(&cx.eng, &f).await { Ok(i) if i.audio && i.duration > 5.0 => Ok(f), _ => { let _ = std::fs::remove_file(&f); Err(Error::permanent("music", "The song file is damaged.")) } }
}

/// Decides on music for a version and returns the finished `music` part of its plan with the file to mix in.
/// Trouble with a song never stops a video: it is then made without one.
pub async fn prepare(cx: &JobCtx, p: &Value, plan: &Value, sound: bool) -> Result<(Value, Option<PathBuf>)> {
    let eng = &cx.eng;
    let old = plan["music"].clone();
    let want = brands::get(eng, &p.s("brand_id"))?["edit"].s("music");
    if old.b("off") || old.is_null() && want == "off" { return Ok((old, None)); }
    // The clip's own sound stays unless the owner decided otherwise.
    let mode = match old.os("mode") { Some(m) => m, None if !sound => "full".into(), None if want == "all" => "under".into(), None => return Ok((Value::Null, None)) };
    let text = format!("{} {} {}", p.s("title"), plan.s("headline"), plan.s("topic"));
    let mood = mood(&old.os("mood").unwrap_or(plan.s("mood")), &text);
    let res: Result<(Value, PathBuf)> = async {
        let mut m = if old.os("id").is_some() { old.clone() } else {
            let seed = format!("{}{}", p.s("id"), old.n("turn"));
            entry(&best(&catalogue(eng).await?, mood, &recent(eng, "$.music.id")?, &old.s("not"), &seed).ok_or_else(|| Error::permanent("music", "No fitting song was found."))?)
        };
        m["mode"] = json!(mode);
        m["mood"] = json!(mood);
        m["turn"] = json!(old.n("turn"));
        for k in ["instagram", "instagram_off"] { if !old[k].is_null() { m[k] = old[k].clone(); } }
        let f = fetch(cx, &m).await?;
        if m["from"].is_null() { m["from"] = json!(media::lively_from(cx, &f).await?); }
        Ok((m, f))
    }.await;
    match res {
        Ok((mut m, f)) => {
            if mode == "full" && m["instagram"].is_null() && !m.b("instagram_off") { if let Some(i) = instagram_song(eng, &p.s("brand_id"), mood, &p.s("id")).await { m["instagram"] = i; } }
            cx.note(&format!("Music: “{}”{}", m.s("title"), m["instagram"].os("title").map(|t| format!(", and “{t}” on Instagram")).unwrap_or_default()));
            Ok((m, Some(f)))
        }
        Err(e) if e.kind == Kind::Cancelled => Err(e),
        Err(e) => { cx.warn("No song could be added, so the video is made without one. Choose one under Music in AI Studio.", Some(&e.message)); Ok((Value::Null, None)) }
    }
}

// ---------- Instagram's own library ----------

fn account(eng: &Engine, brand: &str) -> Result<Option<Value>> {
    Ok(eng.db.all("SELECT * FROM accounts WHERE brand_id=?1 AND platform='instagram' AND status='connected'", &[&brand])?.into_iter().find(|a| meta::allowed(a, "publish")))
}
/// A search by mood first, then what is trending. Nothing here may hold up a video.
async fn instagram_song(eng: &Engine, brand: &str, mood: &str, seed: &str) -> Option<Value> {
    let a = account(eng, brand).ok()??;
    let used = recent(eng, "$.music.instagram.audio_id").unwrap_or_default();
    // New songs before repeated ones.
    for (q, again) in [(mood, false), ("", false), (mood, true), ("", true)] {
        let l: Vec<Value> = meta::ig_audio(eng, &a, q).await.unwrap_or_default().into_iter().filter(|s| again || !used.contains(&s.s("audio_id"))).take(8).collect();
        if l.is_empty() { continue; }
        let n = u64::from_str_radix(&sha(seed.as_bytes())[..12], 16).unwrap_or(0) as usize;
        return Some(l[n % l.len()].clone());
    }
    None
}

// ---------- the owner's choice ----------

/// Songs to choose from. `where` is "instagram" for Instagram's library.
pub async fn search(eng: &Engine, p: &Value) -> Result<Value> {
    let q = p.s("q").trim().to_lowercase();
    if p.s("where") == "instagram" {
        let pr = projects::get(eng, &p.need("id", "A video")?)?;
        let a = account(eng, &pr.s("brand_id"))?.ok_or_else(|| Error::invalid("Connect an Instagram account to this brand first."))?;
        return Ok(json!(meta::ig_audio(eng, &a, &q).await?));
    }
    let mut l = catalogue(eng).await?;
    let m = MOODS.iter().find(|m| m.0 == p.s("mood"));
    if !q.is_empty() { l.retain(|t| t.s("title").to_lowercase().contains(&q) || t["feel"].as_array().into_iter().chain(t["with"].as_array()).flatten().any(|x| x.as_str().unwrap_or("").to_lowercase().contains(&q))); }
    if let Some(m) = m { l.retain(|t| fit(t, m) > 0); }
    l.sort_by_key(|t| (std::cmp::Reverse(m.map(|m| fit(t, m)).unwrap_or_else(|| MOODS.iter().map(|m| fit(t, m)).max().unwrap_or(0))), t.s("title")));
    Ok(json!(l.iter().take(40).map(|t| { let mut e = entry(t); e["feel"] = t["feel"].clone(); e }).collect::<Vec<_>>()))
}
/// Changes the song of a video. Everything but the Instagram song needs a new render.
pub async fn change(eng: &Engine, p: &Value) -> Result<()> {
    let pr = projects::get(eng, &p.need("id", "A video")?)?;
    let cur = projects::current(eng, &pr)?;
    if cur.is_null() { return Err(Error::invalid("This video isn't ready to edit yet.")); }
    let mut m = cur["plan"]["music"].clone();
    if !m.is_object() { m = json!({}); }
    let act = p.s("action");
    let find = |l: Vec<Value>, k: &str, id: String| l.into_iter().find(|t| t.s(k) == id).ok_or_else(|| Error::invalid("That song is no longer available."));
    match act.as_str() {
        "none" => { m = json!({"off": true}); }
        "another" | "mode" | "track" => {
            let mode = p.os("mode").or(m.os("mode")).unwrap_or("full".into());
            if !["full", "under"].contains(&mode.as_str()) { return Err(Error::invalid("Choose one of the listed options.")); }
            let mut n = match act.as_str() {
                "track" => entry(&find(catalogue(eng).await?, "id", p.s("track"))?),
                "mode" if m.os("id").is_some() => m.clone(),
                _ => json!({}),
            };
            if let Some(x) = p.os("mood").or(m.os("mood")) { n["mood"] = json!(x); }
            n["mode"] = json!(mode);
            n["turn"] = json!(m.n("turn") + 1);
            if act == "another" { n["not"] = json!(m.s("id")); }
            // Under the clip's own sound only the song in the file can be used.
            if mode == "full" { for k in ["instagram", "instagram_off"] { if !m[k].is_null() { n[k] = m[k].clone(); } } } else if let Some(o) = n.as_object_mut() { o.remove("instagram"); }
            m = n;
        }
        "instagram" => {
            if m.s("mode") != "full" { return Err(Error::invalid("A song from Instagram can only be used when it replaces the sound of the video.")); }
            let a = account(eng, &pr.s("brand_id"))?.ok_or_else(|| Error::invalid("Connect an Instagram account to this brand first."))?;
            m["instagram"] = find(meta::ig_audio(eng, &a, &p.s("q").trim().to_lowercase()).await?, "audio_id", p.s("track"))?;
            m.as_object_mut().unwrap().remove("instagram_off");
        }
        "instagram_none" => { m.as_object_mut().unwrap().remove("instagram"); m["instagram_off"] = json!(true); }
        _ => return Err(Error::invalid("Choose one of the listed options.")),
    }
    projects::edit_music(eng, &pr, &cur, m, !act.starts_with("instagram"))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn t(id: &str, feel: &[&str], genre: &str) -> Value { json!({"id": id, "title": id, "feel": feel, "with": ["Synths"], "genre": genre, "length": 180}) }
    #[test]
    fn moods() {
        assert_eq!(mood("Uplifting", "bank fraud"), "uplifting");
        assert_eq!(mood("", "Bank fraud case reaches court"), "serious");
        assert_eq!(mood("nonsense", "nothing special"), "uplifting");
        assert_eq!(seconds("00:02:31"), 151);
    }
    #[test]
    fn picks_fit_and_rotate() {
        let l = vec![t("Fun", &["Humorous", "Bouncy"], "7"), t("News", &["Driving", "Intense"], "7"), t("News Two", &["Driving", "Suspenseful"], "16"), t("Dark Waltz", &["Driving", "Intense"], "24"), t("Carol", &["Driving"], "9")];
        for s in ["a", "b", "c", "d"] { assert!(best(&l, "serious", &[], "", s).unwrap().s("id").starts_with("News")); }
        assert_eq!(best(&l, "serious", &["News".into()], "", "x").unwrap().s("id"), "News Two");
        assert!(best(&l, "serious", &["News".into(), "News Two".into()], "News", "x").unwrap().s("id") == "News Two", "an old song beats none, but not the same one");
        assert!(best(&l[..1], "serious", &[], "", "x").is_none());
    }
    #[test]
    fn credits() {
        assert!(credit(&json!({"music": {"title": "X", "artist": ARTIST}})).unwrap().contains("CC BY 4.0"));
        assert!(credit(&json!({"music": {"off": true}})).is_none() && credit(&json!({})).is_none());
    }
}

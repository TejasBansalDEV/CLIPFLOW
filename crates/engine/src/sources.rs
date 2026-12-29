//! Finds new material: YouTube channels and playlists, feeds, websites, direct links, folders and Instagram.
use crate::{engine::{Ctx, Engine}, error::{Error, Kind, Result}, jobs::{self, JobCtx, NewJob}, util::*};
use regex::Regex;
use serde_json::{json, Value};
use std::sync::OnceLock;
use url::Url;

pub const RIGHTS: &[&str] = &["owned", "licensed", "permission", "fair_use_review", "unknown"];
/// Rights that allow publishing without a separate confirmation.
pub fn rights_clear(r: &str) -> bool { matches!(r, "owned" | "licensed" | "permission") }

#[derive(Default, Debug, Clone)]
pub struct Found {
    pub kind: String,
    pub title: String,
    pub url: String,
    pub author: Option<String>,
    pub published_at: Option<i64>,
    pub duration: Option<f64>,
    pub description: String,
    pub thumb: Option<String>,
    pub meta: Value,
}

macro_rules! rx { ($s:expr) => {{ static R: OnceLock<Regex> = OnceLock::new(); R.get_or_init(|| Regex::new($s).unwrap()) }}; }

pub fn youtube_video_id(u: &str) -> Option<String> {
    let u = Url::parse(u).ok()?;
    let host = u.host_str()?.trim_start_matches("www.").trim_start_matches("m.");
    let ok = |s: &str| rx!(r"^[A-Za-z0-9_-]{11}$").is_match(s).then(|| s.to_string());
    if host == "youtu.be" { return ok(u.path().trim_matches('/')); }
    if host != "youtube.com" && host != "youtube-nocookie.com" { return None; }
    if let Some((_, v)) = u.query_pairs().find(|(k, _)| k == "v") { return ok(&v); }
    let mut seg = u.path().trim_matches('/').split('/');
    match seg.next() { Some("shorts" | "embed" | "live") => ok(seg.next()?), _ => None }
}

/// The same page reached through different links must give the same key.
pub fn dedupe_key(u: &str) -> String {
    if let Some(v) = youtube_video_id(u) { return format!("yt:{v}"); }
    let Ok(p) = Url::parse(u) else { return u.trim().to_lowercase() };
    if p.scheme() == "file" { return u.into(); }
    let host = p.host_str().unwrap_or("").trim_start_matches("www.").to_lowercase();
    let mut q: Vec<(String, String)> = p.query_pairs().map(|(a, b)| (a.into_owned(), b.into_owned()))
        .filter(|(k, _)| !k.starts_with("utm_") && !["fbclid", "gclid", "igshid", "igsh", "si", "ref", "mc_cid", "mc_eid"].contains(&k.as_str())).collect();
    q.sort();
    let qs = q.iter().map(|(a, b)| format!("{a}={b}")).collect::<Vec<_>>().join("&");
    format!("{host}{}{}{qs}", p.path().trim_end_matches('/'), if qs.is_empty() { "" } else { "?" })
}
/// Catches the same story re-uploaded under another link.
pub fn fingerprint(title: &str, url: &str) -> String {
    let words: Vec<String> = title.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() > 1 || w.chars().all(|c| c.is_ascii_digit()) && !w.is_empty()).map(String::from).collect();
    if words.len() < 4 { return sha(dedupe_key(url).as_bytes()); }
    sha(words.join(" ").as_bytes())
}
const VIDEO_EXT: &[&str] = &["mp4", "mov", "m4v", "webm", "mkv", "avi"];
pub fn is_video_path(p: &str) -> bool {
    let p = p.split(['?', '#']).next().unwrap_or("").to_lowercase();
    VIDEO_EXT.iter().any(|e| p.ends_with(&format!(".{e}")))
}

async fn get_text(eng: &Engine, url: &str, src: Option<&Value>) -> Result<Option<(String, Option<String>, Option<String>, String)>> {
    let mut r = eng.http.get(url).timeout(std::time::Duration::from_secs(45)).header("Accept-Language", "en-US,en;q=0.8").header("Cookie", "SOCS=CAI");
    if let Some(s) = src {
        if let Some(e) = s.os("etag") { r = r.header("If-None-Match", e); }
        if let Some(e) = s.os("last_modified") { r = r.header("If-Modified-Since", e); }
    }
    let res = r.send().await?;
    let st = res.status().as_u16();
    if st == 304 { return Ok(None); }
    if !res.status().is_success() { return Err(http_reason(st)); }
    if res.content_length().unwrap_or(0) > 12_000_000 { return Err(Error::permanent("too_large", "That page is too large to read.")); }
    let h = |k: &str| res.headers().get(k).and_then(|v| v.to_str().ok()).map(String::from);
    let (e, l, f) = (h("etag"), h("last-modified"), res.url().to_string());
    Ok(Some((res.text().await?, e, l, f)))
}
pub fn http_reason(st: u16) -> Error {
    match st {
        401 | 403 => Error::permanent("blocked", "This site doesn't allow automatic access.").hint("Look for an RSS feed on the site and add that instead."),
        404 | 410 => Error::permanent("gone", "This address no longer exists.").hint("Check the link. The page or channel may have been renamed or removed."),
        429 => Error::retry("rate_limited", "This site asked Clipflow to slow down.").after(1800),
        500..=599 => Error::retry("site_down", "This site is having problems right now.").after(900),
        s => Error::permanent("http", format!("This site answered with an error ({s}).")),
    }
}

/// Works out what a pasted link is, and what it currently contains.
pub async fn detect(eng: &Engine, input: &str) -> Result<Value> {
    let raw = input.trim();
    if raw.is_empty() { return Err(Error::invalid("Paste a link or choose a file or folder.")); }
    let p = std::path::Path::new(raw);
    if p.is_absolute() && p.exists() {
        let name = p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or(raw.into());
        let kind = if p.is_dir() { "folder" } else if is_video_path(raw) { "file" } else { return Err(Error::invalid("Choose a video file (MP4, MOV, WebM, MKV) or a folder.")) };
        return Ok(json!({"kind": kind, "name": name, "url": raw, "rights": "owned", "preview": preview(&scan_path(raw)?)}));
    }
    let full = if raw.starts_with('@') { format!("https://www.youtube.com/{raw}") } else if raw.contains("://") { raw.to_string() } else { format!("https://{raw}") };
    let u = Url::parse(&full).ok().filter(|u| matches!(u.scheme(), "http" | "https") && u.host_str().map(|h| h.contains('.') || h == "localhost").unwrap_or(false))
        .ok_or_else(|| Error::invalid("That doesn't look like a link. Example: https://www.youtube.com/@channel"))?;
    let host = u.host_str().unwrap().trim_start_matches("www.").trim_start_matches("m.").to_string();

    if host == "instagram.com" {
        let handle = u.path().trim_matches('/').split('/').next().unwrap_or("").to_string();
        if handle.is_empty() || ["p", "reel", "reels", "stories", "explore"].contains(&handle.as_str()) {
            return Err(Error::invalid("Instagram only lets apps read whole professional profiles, not single posts.").hint("Paste the profile link, for example https://www.instagram.com/natgeo"));
        }
        let mut out = json!({"kind": "instagram", "name": format!("@{handle}"), "url": format!("https://www.instagram.com/{handle}/"), "external_id": handle, "preview": []});
        match crate::meta::discover(eng, &handle).await {
            Ok(f) => out["preview"] = preview(&f),
            Err(e) => out["warning"] = json!(format!("{} {}", e.message, e.hint.unwrap_or_default()).trim()),
        }
        return Ok(out);
    }
    if let Some(v) = youtube_video_id(&full) {
        let f = youtube_oembed(eng, &v).await?;
        return Ok(json!({"kind": "youtube_video", "name": f.title, "url": f.url, "external_id": v, "preview": preview(&[f])}));
    }
    if host == "youtube.com" {
        if let Some((_, l)) = u.query_pairs().find(|(k, _)| k == "list") {
            let url = format!("https://www.youtube.com/playlist?list={l}");
            let (name, f) = youtube_feed(eng, "playlist_id", &l, None).await?.unwrap_or_default();
            return Ok(json!({"kind": "youtube_playlist", "name": name, "url": url, "external_id": l, "preview": preview(&f)}));
        }
        let cid = youtube_channel_id(eng, &u).await?;
        let (name, f) = youtube_feed(eng, "channel_id", &cid, None).await?.unwrap_or_default();
        return Ok(json!({"kind": "youtube_channel", "name": name, "url": full, "external_id": cid, "preview": preview(&f)}));
    }
    if is_video_path(u.path()) {
        let f = direct_video(eng, &full).await?;
        return Ok(json!({"kind": "video_url", "name": f.title, "url": full, "preview": preview(&[f])}));
    }
    // A feed, or a page that may point to one.
    let (body, _, _, landed) = get_text(eng, &full, None).await?.ok_or_else(|| Error::retry("empty", "The page sent nothing back."))?;
    if let Ok((name, f)) = parse_feed(&body, &landed) {
        return Ok(json!({"kind": "rss", "name": name, "url": full, "preview": preview(&f)}));
    }
    if let Some(feed) = feed_link(&body, &landed) {
        if let Ok(Some((b, _, _, l))) = get_text(eng, &feed, None).await {
            if let Ok((name, f)) = parse_feed(&b, &l) { return Ok(json!({"kind": "rss", "name": name, "url": feed, "site": full, "preview": preview(&f)})); }
        }
    }
    let (name, f) = scan_page(&body, &landed);
    if f.is_empty() {
        return Err(Error::permanent("nothing_found", "Clipflow couldn't find articles or videos on this page.").hint("Try the site's news or blog page, or its RSS feed."));
    }
    Ok(json!({"kind": "website", "name": name, "url": full, "preview": preview(&f)}))
}
fn preview(f: &[Found]) -> Value {
    f.iter().take(6).map(|x| json!({"title": x.title, "url": x.url, "thumb": x.thumb, "published_at": x.published_at, "kind": x.kind})).collect()
}

async fn youtube_channel_id(eng: &Engine, u: &Url) -> Result<String> {
    if let Some(c) = rx!(r"/channel/(UC[\w-]{22})").captures(u.path()) { return Ok(c[1].into()); }
    let page = format!("{}{}", eng.cfg.endpoints.youtube_web, u.path());
    let missing = || Error::permanent("channel_not_found", "That YouTube channel could not be found.").hint("Open the channel in a browser and copy its address.");
    match get_text(eng, &page, None).await {
        Ok(Some((b, ..))) => {
            for r in [rx!(r#""externalId":"(UC[\w-]{22})""#), rx!(r#"rel="canonical" href="https://www\.youtube\.com/channel/(UC[\w-]{22})""#), rx!(r#""channelId":"(UC[\w-]{22})""#)] {
                if let Some(c) = r.captures(&b) { return Ok(c[1].into()); }
            }
            Err(missing())
        }
        Err(e) if e.code == "gone" => Err(missing()),
        Err(e) => Err(e),
        Ok(None) => Err(missing()),
    }
}
async fn youtube_feed(eng: &Engine, key: &str, id: &str, src: Option<&Value>) -> Result<Option<(String, Vec<Found>)>> {
    let url = format!("{}/feeds/videos.xml?{key}={id}", eng.cfg.endpoints.youtube_web);
    let Some((b, ..)) = get_text(eng, &url, src).await? else { return Ok(None) };
    let (n, mut f) = parse_feed(&b, &url)?;
    for x in f.iter_mut() { x.kind = "video".into(); x.meta["provider"] = json!("youtube"); }
    Ok(Some((n, f)))
}
async fn youtube_oembed(eng: &Engine, id: &str) -> Result<Found> {
    let url = format!("https://www.youtube.com/watch?v={id}");
    let r = eng.http.get(format!("{}/oembed", eng.cfg.endpoints.youtube_web)).query(&[("url", url.as_str()), ("format", "json")]).send().await?;
    let st = r.status().as_u16();
    if st == 401 || st == 403 { return Err(Error::permanent("private", "This video is private or can't be embedded, so Clipflow can't read it.")); }
    if st == 404 || st == 400 { return Err(Error::permanent("gone", "This YouTube video doesn't exist or was removed.")); }
    if st >= 300 { return Err(http_reason(st)); }
    let v: Value = r.json().await?;
    Ok(Found { kind: "video".into(), title: v.s("title"), url, author: v.os("author_name"), thumb: v.os("thumbnail_url"), meta: json!({"provider": "youtube"}), ..Default::default() })
}
async fn direct_video(eng: &Engine, url: &str) -> Result<Found> {
    let r = eng.http.get(url).header("Range", "bytes=0-0").send().await?;
    if !r.status().is_success() { return Err(http_reason(r.status().as_u16())); }
    let ct = r.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    if ct.starts_with("text/") { return Err(Error::permanent("not_video", "That link opens a web page, not a video file.")); }
    let name = Url::parse(url).ok().and_then(|u| u.path_segments().and_then(|mut s| s.next_back().map(String::from))).unwrap_or_default();
    let title = rx!(r"[-_+]|%20").replace_all(name.rsplit_once('.').map(|x| x.0).unwrap_or(&name), " ").trim().to_string();
    Ok(Found { kind: "video".into(), title: if title.is_empty() { "Video".into() } else { title }, url: url.into(), meta: json!({"media_url": url}), ..Default::default() })
}
fn scan_path(p: &str) -> Result<Vec<Found>> {
    let path = std::path::Path::new(p);
    let mut files: Vec<std::path::PathBuf> = if path.is_dir() {
        std::fs::read_dir(path)?.flatten().map(|e| e.path()).filter(|p| p.is_file() && is_video_path(&p.to_string_lossy())).collect()
    } else if path.exists() { vec![path.into()] } else {
        return Err(Error::permanent("missing", "This file or folder is no longer there.").hint("Reconnect the drive or remove this source."));
    };
    files.sort_by_key(|f| std::cmp::Reverse(std::fs::metadata(f).and_then(|m| m.modified()).ok()));
    Ok(files.iter().take(200).map(|f| {
        let m = std::fs::metadata(f).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64);
        Found {
            kind: "video".into(), title: f.file_stem().map(|s| s.to_string_lossy().replace(['_', '-'], " ")).unwrap_or_default(),
            url: Url::from_file_path(f).map(|u| u.to_string()).unwrap_or_default(), published_at: m, meta: json!({"path": f.to_string_lossy()}), ..Default::default()
        }
    }).collect())
}

pub fn parse_feed(body: &str, base: &str) -> Result<(String, Vec<Found>)> {
    let feed = feed_rs::parser::Builder::new().base_uri(Some(base)).build().parse(body.as_bytes())
        .map_err(|e| Error::permanent("bad_feed", "This feed could not be read.").detail(e.to_string()))?;
    let name = feed.title.map(|t| plain(&t.content)).filter(|s| !s.is_empty()).unwrap_or_else(|| base.into());
    let out = feed.entries.into_iter().filter_map(|e| {
        let url = e.links.iter().find(|l| l.rel.as_deref().unwrap_or("alternate") == "alternate").or(e.links.first()).map(|l| l.href.clone())?;
        let title = plain(&e.title?.content);
        let mut desc = e.summary.map(|s| plain(&s.content)).unwrap_or_default();
        let (mut thumb, mut media, mut dur, mut views) = (None, None, None, None);
        for m in &e.media {
            if let Some(v) = m.community.as_ref().and_then(|c| c.stats_views) { views = Some(v); }
            thumb = thumb.or_else(|| m.thumbnails.first().map(|t| t.image.uri.clone()));
            if desc.is_empty() { desc = m.description.as_ref().map(|d| plain(&d.content)).unwrap_or_default(); }
            dur = dur.or(m.duration.map(|d| d.as_secs_f64()));
            for c in &m.content {
                let v = c.content_type.as_ref().map(|t| t.ty() == "video").unwrap_or(false);
                if let Some(u) = &c.url { if v || is_video_path(u.as_str()) { media = Some(u.to_string()); } }
                dur = dur.or(c.duration.map(|d| d.as_secs_f64()));
            }
        }
        for l in &e.links { if l.media_type.as_deref().map(|t| t.starts_with("video/")).unwrap_or(false) { media = Some(l.href.clone()); } }
        let mut meta = json!({});
        if let Some(v) = views { meta["views"] = json!(v); }
        if let Some(m) = &media { if youtube_video_id(m).is_none() && !m.contains("youtube.com/v/") { meta["media_url"] = json!(m); } }
        let video = youtube_video_id(&url).is_some() || meta.get("media_url").is_some();
        Some(Found {
            kind: if video { "video" } else { "article" }.into(), title, url, author: e.authors.first().map(|a| a.name.clone()),
            published_at: e.published.or(e.updated).map(|d| d.timestamp_millis()), duration: dur, description: clip(&desc, 1500), thumb, meta,
        })
    }).filter(|f| !f.title.is_empty()).collect();
    Ok((name, out))
}
pub fn plain(s: &str) -> String {
    let t = if s.contains('<') { scraper::Html::parse_fragment(s).root_element().text().collect::<Vec<_>>().join(" ") } else { s.into() };
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}
fn sel(s: &str) -> scraper::Selector { scraper::Selector::parse(s).unwrap() }
fn feed_link(body: &str, base: &str) -> Option<String> {
    let doc = scraper::Html::parse_document(body);
    let href = doc.select(&sel(r#"link[rel="alternate"][type="application/rss+xml"],link[rel="alternate"][type="application/atom+xml"]"#)).next()?.value().attr("href")?.to_string();
    Url::parse(base).ok()?.join(&href).ok().map(|u| u.into())
}
pub fn scan_page(body: &str, base: &str) -> (String, Vec<Found>) {
    let doc = scraper::Html::parse_document(body);
    let base_u = Url::parse(base).ok();
    let name = doc.select(&sel("title")).next().map(|t| plain(&t.text().collect::<String>())).filter(|s| !s.is_empty()).unwrap_or(base.into());
    let mut seen = std::collections::HashSet::new();
    let mut out = vec![];
    for a in doc.select(&sel("a[href]")) {
        let Some(u) = base_u.as_ref().and_then(|b| b.join(a.value().attr("href").unwrap_or("")).ok()) else { continue };
        let yt = youtube_video_id(u.as_str()).is_some();
        let vid = is_video_path(u.path());
        let title = plain(&a.text().collect::<Vec<_>>().join(" "));
        let title = if title.len() < 12 { a.value().attr("title").or(a.value().attr("aria-label")).map(String::from).unwrap_or(title) } else { title };
        let same = u.host_str() == base_u.as_ref().and_then(|b| b.host_str());
        let article = same && title.split_whitespace().count() >= 5 && title.len() < 220 && u.path().trim_matches('/').len() > 12;
        if !(yt || vid || article) || !seen.insert(dedupe_key(u.as_str())) { continue; }
        let mut meta = json!({});
        if vid { meta["media_url"] = json!(u.to_string()); }
        if yt { meta["provider"] = json!("youtube"); }
        out.push(Found { kind: if yt || vid { "video" } else { "article" }.into(), title: if title.is_empty() { "Video".into() } else { title }, url: u.into(), meta, ..Default::default() });
        if out.len() >= 40 { break; }
    }
    (name, out)
}
/// Looks inside an article for a video we could work with.
pub async fn video_in_page(eng: &Engine, url: &str) -> Result<Option<String>> {
    let Some((b, _, _, landed)) = get_text(eng, url, None).await? else { return Ok(None) };
    let doc = scraper::Html::parse_document(&b);
    let base = Url::parse(&landed).ok();
    for e in doc.select(&sel(r#"meta[property="og:video:secure_url"],meta[property="og:video:url"],meta[property="og:video"],video[src],video source[src],iframe[src]"#)) {
        let Some(s) = e.value().attr("content").or(e.value().attr("src")) else { continue };
        let Some(u) = base.as_ref().and_then(|b| b.join(s).ok()) else { continue };
        if is_video_path(u.path()) { return Ok(Some(u.into())); }
        if let Some(v) = youtube_video_id(u.as_str()) { return Ok(Some(format!("https://www.youtube.com/watch?v={v}"))); }
    }
    Ok(None)
}

/// “www.example.com/story” becomes “example.com”.
pub fn site_name(url: &str) -> String { url::Url::parse(url).ok().and_then(|u| u.host_str().map(|h| h.trim_start_matches("www.").to_string())).unwrap_or_default() }
/// The readable text of an article, without menus, adverts and comments.
pub async fn article_text(eng: &Engine, url: &str) -> Result<String> {
    let Some((b, ..)) = get_text(eng, url, None).await? else { return Ok(String::new()) };
    Ok(page_text(&b))
}
pub fn page_text(body: &str) -> String {
    let doc = scraper::Html::parse_document(body);
    let grab = |s: &str| -> String {
        let mut out: Vec<String> = vec![];
        for p in doc.select(&sel(s)) {
            let t = plain(&p.text().collect::<Vec<_>>().join(" "));
            if t.split_whitespace().count() >= 8 && !out.contains(&t) { out.push(t); }
        }
        out.join("\n")
    };
    let mut best = String::new();
    for s in ["article p, article li", "main p, main li", "p"] { let t = grab(s); if t.len() > best.len() { best = t; } if best.len() > 600 { break; } }
    if best.len() < 200 {
        if let Some(d) = doc.select(&sel(r#"meta[property="og:description"],meta[name="description"]"#)).next().and_then(|m| m.value().attr("content")) { best = format!("{}\n{best}", plain(d)); }
    }
    best.trim().into()
}

pub async fn add(eng: &Engine, p: &Value) -> Result<Value> {
    let brand = p.need("brand_id", "A brand")?;
    crate::brands::get(eng, &brand)?;
    let d = detect(eng, &p.s("url")).await?;
    let rights = p.os("rights").or(d.os("rights")).unwrap_or("unknown".into());
    if !RIGHTS.contains(&rights.as_str()) { return Err(Error::invalid("Choose a rights status.")); }
    if eng.db.int("SELECT count(*) FROM sources WHERE brand_id=?1 AND url=?2", &[&brand, &d.s("url")])? > 0 {
        return Err(Error::invalid("This source is already in this brand."));
    }
    let id = id();
    let name = p.os("name").unwrap_or(d.s("name"));
    let interval = p.on("interval_min").unwrap_or(180).clamp(15, 10080);
    eng.db.run("INSERT INTO sources(id,brand_id,kind,name,url,external_id,folder,rights,rights_note,interval_min,next_check_at,created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?11)",
        &[&id, &brand, &d.s("kind"), &name, &d.s("url"), &d.os("external_id"), &p.s("folder").trim(), &rights, &p.s("rights_note"), &interval, &now()])?;
    eng.log("info", &Ctx { brand: Some(brand), ..Default::default() }, &format!("Source added: {name}"), None);
    eng.changed(&["sources", "brands"]);
    queue_check(eng, &id)?;
    eng.db.one("SELECT * FROM sources WHERE id=?1", &[&id])?.ok_or_else(|| Error::not_found("source"))
}
pub fn update(eng: &Engine, p: &Value) -> Result<()> {
    let id = p.need("id", "A source")?;
    if let Some(r) = p.os("rights") { if !RIGHTS.contains(&r.as_str()) { return Err(Error::invalid("Choose a rights status.")); } }
    if p.get("name").is_some() { p.need("name", "A name")?; }
    for f in ["name", "folder", "rights", "rights_note"] { if let Some(v) = p.get(f).and_then(|v| v.as_str()) { eng.db.run(&format!("UPDATE sources SET {f}=?2 WHERE id=?1"), &[&id, &v.trim()])?; } }
    if p.get("enabled").is_some() { eng.db.run("UPDATE sources SET enabled=?2,next_check_at=?3 WHERE id=?1", &[&id, &p.b("enabled"), &now()])?; }
    if let Some(n) = p.on("interval_min") {
        if !(15..=10080).contains(&n) { return Err(Error::invalid("Check between every 15 minutes and once a week.")); }
        eng.db.run("UPDATE sources SET interval_min=?2,next_check_at=coalesce(last_checked_at,?3)+?2*60000 WHERE id=?1", &[&id, &n, &now()])?;
    }
    if p.os("rights").is_some() {
        // Items not yet turned into videos follow their source.
        eng.db.run("UPDATE items SET rights=(SELECT rights FROM sources WHERE id=?1), rights_note=(SELECT rights_note FROM sources WHERE id=?1) WHERE source_id=?1 AND status IN ('new','scored')", &[&id])?;
    }
    eng.changed(&["sources", "items"]);
    Ok(())
}
pub fn queue_check(eng: &Engine, id: &str) -> Result<String> {
    let s = eng.db.one("SELECT * FROM sources WHERE id=?1", &[&id])?.ok_or_else(|| Error::not_found("source"))?;
    jobs::enqueue(eng, NewJob { kind: "check_source", title: format!("Check {}", s.s("name")), brand: s.os("brand_id"), source: Some(id.into()), dedupe: Some(format!("check:{id}")), max_attempts: 3, ..Default::default() })
}

async fn fetch(eng: &Engine, s: &Value) -> Result<Option<(Vec<Found>, Option<String>, Option<String>)>> {
    let ext = s.s("external_id");
    let simple = |f| Ok(Some((f, None, None)));
    match s.s("kind").as_str() {
        "youtube_channel" => match youtube_feed(eng, "channel_id", &ext, None).await? { Some((_, f)) => simple(f), None => Ok(None) },
        "youtube_playlist" => match youtube_feed(eng, "playlist_id", &ext, None).await? { Some((_, f)) => simple(f), None => Ok(None) },
        "youtube_video" => simple(vec![youtube_oembed(eng, &ext).await?]),
        "video_url" => simple(vec![direct_video(eng, &s.s("url")).await?]),
        "file" | "folder" => simple(scan_path(&s.s("url"))?),
        "instagram" => simple(crate::meta::discover(eng, &ext).await?),
        "rss" => match get_text(eng, &s.s("url"), Some(s)).await? {
            Some((b, e, l, u)) => Ok(Some((parse_feed(&b, &u)?.1, e, l))), None => Ok(None) },
        "website" => match get_text(eng, &s.s("url"), Some(s)).await? {
            Some((b, e, l, u)) => {
                let f = scan_page(&b, &u).1;
                if f.is_empty() { return Err(Error::permanent("nothing_found", "No articles or videos were found on this page any more.").hint("The site may have changed. Check the link or add its RSS feed.")); }
                Ok(Some((f, e, l)))
            } None => Ok(None) },
        k => Err(Error::permanent("source_kind", format!("Unknown source type {k}"))),
    }
}

/// Stores new items and skips anything seen before. Returns (added, duplicates).
pub fn store(eng: &Engine, s: &Value, found: &[Found]) -> Result<(usize, usize)> {
    let (mut added, mut dup) = (0, 0);
    let brand = s.s("brand_id");
    let first = s["last_checked_at"].is_null();
    for f in found.iter().take(if first { 15 } else { 200 }) {
        let (key, fp) = (dedupe_key(&f.url), fingerprint(&f.title, &f.url));
        if eng.db.int("SELECT count(*) FROM items WHERE brand_id=?1 AND dedupe_key=?2", &[&brand, &key])? > 0 {
            // Seen before: only its view count may have moved.
            if let Some(v) = f.meta.on("views") { eng.db.run("UPDATE items SET meta_json=json_set(meta_json,'$.views',?3) WHERE brand_id=?1 AND dedupe_key=?2", &[&brand, &key, &v])?; }
            continue;
        }
        if eng.db.int("SELECT count(*) FROM items WHERE brand_id=?1 AND fingerprint=?2", &[&brand, &fp])? > 0 { dup += 1; continue; }
        let t = now();
        added += eng.db.run("INSERT OR IGNORE INTO items(id,brand_id,source_id,kind,title,url,dedupe_key,fingerprint,author,published_at,duration_s,description,thumbnail_url,rights,rights_note,meta_json,discovered_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?17)",
            &[&id(), &brand, &s.os("id"), &f.kind, &clip(&f.title, 300), &f.url, &key, &fp, &f.author, &f.published_at, &f.duration, &f.description, &f.thumb,
              &s.os("rights").unwrap_or("unknown".into()), &s.s("rights_note"), &if f.meta.is_null() { "{}".to_string() } else { f.meta.to_string() }, &t])?;
    }
    Ok((added, dup))
}

/// Adds one video, by link or file, straight to the finds.
pub async fn add_item(eng: &Engine, p: &Value) -> Result<String> {
    let brand = p.need("brand_id", "A brand")?;
    crate::brands::get(eng, &brand)?;
    let d = detect(eng, &p.s("url")).await?;
    let (url, kind) = (d.s("url"), d.s("kind"));
    let f = match kind.as_str() {
        "youtube_video" => youtube_oembed(eng, &d.s("external_id")).await?,
        "video_url" => direct_video(eng, &url).await?,
        "file" => scan_path(&url)?.remove(0),
        _ => return Err(Error::invalid("That is a source with many videos, not a single one.").hint("Add it in Source Monitor and Clipflow will watch it for you.")),
    };
    let rights = p.os("rights").or(d.os("rights")).unwrap_or("unknown".into());
    if !RIGHTS.contains(&rights.as_str()) { return Err(Error::invalid("Choose a rights status.")); }
    store(eng, &json!({"brand_id": brand, "rights": rights, "last_checked_at": 1}), std::slice::from_ref(&f))?;
    let it = eng.db.one("SELECT id FROM items WHERE brand_id=?1 AND (dedupe_key=?2 OR fingerprint=?3) LIMIT 1", &[&brand, &dedupe_key(&f.url), &fingerprint(&f.title, &f.url)])?.ok_or_else(|| Error::not_found("item"))?;
    if p.b("make") { crate::pipeline::start_item(eng, &it.s("id"), 10)?; } else { crate::pipeline::queue_scoring(eng, &brand)?; }
    eng.changed(&["items"]);
    Ok(it.s("id"))
}

pub async fn check_job(cx: JobCtx) -> Result<()> {
    let eng = &cx.eng;
    let sid = cx.job.s("source_id");
    let Some(s) = eng.db.one("SELECT * FROM sources WHERE id=?1", &[&sid])? else { return Ok(()) };
    cx.stage("discover", &format!("Checking {}", s.s("name")))?;
    let next = now() + s.n("interval_min").max(15) * 60_000;
    match fetch(eng, &s).await {
        Ok(None) => {
            eng.db.run("UPDATE sources SET last_checked_at=?2,next_check_at=?3,last_status='ok',last_error=NULL,last_hint=NULL,last_new=0 WHERE id=?1", &[&sid, &now(), &next])?;
        }
        Ok(Some((found, etag, lm))) => {
            let (added, dup) = store(eng, &s, &found)?;
            eng.db.run("UPDATE sources SET last_checked_at=?2,next_check_at=?3,last_status='ok',last_error=NULL,last_hint=NULL,last_new=?4,etag=?5,last_modified=?6 WHERE id=?1", &[&sid, &now(), &next, &(added as i64), &etag, &lm])?;
            cx.note(&match (added, dup) {
                (0, 0) => format!("{}: nothing new", s.s("name")),
                (a, 0) => format!("{}: {a} new", s.s("name")),
                (a, d) => format!("{}: {a} new, {d} skipped as repeats of earlier stories", s.s("name")),
            });
            if added > 0 { crate::pipeline::queue_scoring(eng, &s.s("brand_id"))?; }
            eng.changed(&["items"]);
        }
        Err(e) => {
            // One-off sources that failed permanently should not be checked for ever.
            let next = if e.kind == Kind::Retry { next } else { now() + s.n("interval_min").max(720) * 60_000 };
            eng.db.run("UPDATE sources SET last_checked_at=coalesce(last_checked_at,NULL),next_check_at=?2,last_status='error',last_error=?3,last_hint=?4 WHERE id=?1", &[&sid, &next, &e.message, &e.hint])?;
            eng.changed(&["sources"]);
            if e.kind != Kind::Permanent { return Err(e); }
            // The source itself shows what is wrong, so it is said once instead of piling up as failed jobs.
            if s.s("last_error") != e.message { cx.warn(&format!("{}: {}", s.s("name"), e.message), e.detail.as_deref()); }
            return Ok(());
        }
    }
    eng.changed(&["sources"]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn same_video_same_key() {
        assert_ne!(fingerprint("Founder story of the week 1", "a"), fingerprint("Founder story of the week 2", "b"));
        for u in ["https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=4", "https://youtu.be/dQw4w9WgXcQ?si=x", "https://m.youtube.com/shorts/dQw4w9WgXcQ", "https://www.youtube.com/embed/dQw4w9WgXcQ"] {
            assert_eq!(dedupe_key(u), "yt:dQw4w9WgXcQ");
        }
        assert_eq!(dedupe_key("https://www.a.com/story/?utm_source=x&b=2&a=1#top"), dedupe_key("http://a.com/story?a=1&b=2"));
        assert_ne!(dedupe_key("https://a.com/story?id=1"), dedupe_key("https://a.com/story?id=2"));
        assert_eq!(fingerprint("How He Built a $1B Company!", "https://a"), fingerprint("how he built a 1b company", "https://b"));
        assert_ne!(fingerprint("Episode 1", "https://a"), fingerprint("Episode 1", "https://b"));
    }
    #[test]
    fn page_scan_finds_articles() {
        let (_, f) = scan_page(r#"<title>N</title><a href="/2026/12/a-long-story-here">The five richest founders under thirty years</a><a href="/about">About</a><a href="https://youtu.be/dQw4w9WgXcQ">v</a>"#, "https://n.com/");
        assert_eq!(f.len(), 2);
        assert_eq!(f[1].kind, "video");
    }
}

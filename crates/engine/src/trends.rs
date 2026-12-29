//! What is current right now, from signals that can be checked: Google's list of rising searches, the same
//! story appearing in several of the owner's sources, how fast a video collects views, and its age.
use crate::{engine::Engine, error::Result, settings, util::*};
use serde_json::{json, Value};
use std::{collections::HashSet, time::Duration};

const FRESH_MS: i64 = 2 * 3_600_000;

/// The country whose searches count: the owner's choice, or a guess from this PC's time zone.
pub fn region(eng: &Engine) -> String {
    let s = settings::text(&eng.db, "trends_region");
    if s != "auto" { return s; }
    let tz = iana_time_zone::get_timezone().unwrap_or_default();
    match tz.as_str() {
        "Asia/Kolkata" | "Asia/Calcutta" => "IN", "Europe/London" => "GB", "Europe/Dublin" => "IE", "Europe/Berlin" => "DE", "Europe/Paris" => "FR", "Europe/Madrid" => "ES", "Europe/Rome" => "IT",
        "Europe/Amsterdam" => "NL", "Asia/Dubai" => "AE", "Asia/Singapore" => "SG", "Asia/Karachi" => "PK", "Asia/Dhaka" => "BD", "Asia/Tokyo" => "JP", "Asia/Manila" => "PH", "Asia/Jakarta" => "ID",
        "America/Toronto" | "America/Vancouver" => "CA", "America/Sao_Paulo" => "BR", "America/Mexico_City" => "MX", "Africa/Lagos" => "NG", "Africa/Johannesburg" => "ZA",
        t if t.starts_with("Australia/") => "AU",
        _ => "US",
    }.into()
}

/// Rising searches. A failed update never stops the rating: the last list, or none, is used instead.
pub async fn current(eng: &Engine) -> Vec<Value> {
    let geo = region(eng);
    if geo == "off" { return vec![]; }
    let old = eng.db.setting("trends:list").unwrap_or(Value::Null);
    let same = old.s("geo") == geo;
    let list = |v: &Value| v["list"].as_array().cloned().unwrap_or_default();
    if same && now() - old.n("at") < FRESH_MS { return list(&old); }
    let url = format!("{}/trending/rss?geo={geo}", eng.cfg.endpoints.trends);
    let got = async { let r = eng.http.get(url).timeout(Duration::from_secs(30)).send().await?.error_for_status()?; r.text().await }.await;
    let l = got.map(|b| parse(&b)).unwrap_or_default();
    if l.is_empty() {
        // Yesterday's trends would be misleading, so only a recent list may stand in.
        return if same && now() - old.n("at") < 24 * 3_600_000 { list(&old) } else { vec![] };
    }
    let _ = eng.db.set_setting("trends:list", &json!({"geo": geo, "at": now(), "list": l}));
    l
}
fn parse(xml: &str) -> Vec<Value> {
    let tag = |s: &str, t: &str| -> Vec<String> {
        regex::Regex::new(&format!(r"(?s)<{t}>(.*?)</{t}>")).unwrap().captures_iter(s)
            .map(|c| crate::sources::plain(c[1].trim().trim_start_matches("<![CDATA[").trim_end_matches("]]>"))).filter(|x| !x.is_empty()).collect()
    };
    regex::Regex::new(r"(?s)<item>(.*?)</item>").unwrap().captures_iter(xml).take(40).filter_map(|c| {
        let title = tag(&c[1], "title").into_iter().next()?;
        Some(json!({"title": title, "searches": tag(&c[1], "ht:approx_traffic").into_iter().next(), "news": tag(&c[1], "ht:news_item_title")}))
    }).collect()
}

const STOP: &[&str] = &["the", "and", "for", "with", "from", "that", "this", "what", "when", "where", "which", "will", "have", "has", "had", "how", "why", "who", "are", "was", "were", "you", "your", "his", "her", "their", "its", "they", "she", "him", "our", "not", "but", "can", "all", "new", "now", "out", "into", "over", "after", "about", "more", "than", "just", "says", "said", "video", "shorts", "short", "today", "news", "live", "watch", "vs", "official", "latest", "update", "episode", "full", "first", "best", "top", "get", "one", "two", "day", "year", "years", "world"];
fn words(s: &str) -> HashSet<String> {
    s.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| w.chars().count() > 2 && !STOP.contains(w) && !w.chars().all(|c| c.is_ascii_digit())).map(String::from).collect()
}
/// Two headlines about the same event.
fn same_story(a: &HashSet<String>, b: &HashSet<String>) -> bool {
    let n = a.intersection(b).count();
    n >= 3 && n as f64 / a.len().min(b.len()).max(1) as f64 >= 0.45
}
fn matches(t: &Value, title: &HashSet<String>, all: &HashSet<String>) -> bool {
    let name = words(&t.s("title"));
    // A single common word is not proof; two or more words, or one long name in the headline, are.
    let named = !name.is_empty() && (name.len() >= 2 && name.iter().all(|w| all.contains(w)) || name.len() == 1 && name.iter().all(|w| w.chars().count() >= 5 && title.contains(w)));
    named || t["news"].as_array().into_iter().flatten().filter_map(|n| n.as_str()).any(|n| same_story(&words(n), title))
}

pub struct Signal { pub score: f64, pub evidence: Vec<String>, pub trend: Option<String> }

/// Rates how current each item is from 1 to 10, and says why in words the owner can check.
pub fn signals(eng: &Engine, brand: &str, items: &[Value], trends: &[Value]) -> Result<Vec<Signal>> {
    let t = now();
    let near: Vec<(String, String, HashSet<String>)> = eng.db.all("SELECT id,source_id,title FROM items WHERE brand_id=?1 AND source_id IS NOT NULL AND coalesce(published_at,discovered_at)>?2 LIMIT 1500", &[&brand, &(t - 3 * 86_400_000)])?
        .iter().map(|r| (r.s("id"), r.s("source_id"), words(&r.s("title")))).collect();
    let mut out = vec![];
    for it in items {
        let title = words(&it.s("title"));
        let all: HashSet<String> = title.union(&words(&it.s("description"))).cloned().collect();
        let mut ev = vec![];
        let hours = it.on("published_at").map(|p| ((t - p) as f64 / 3_600_000.0).max(0.5));
        let mut s = match hours { Some(h) if h < 24.0 => 5.0, Some(h) if h < 72.0 => 4.0, Some(h) if h < 168.0 => 3.0, Some(_) => 2.0, None => 3.0 };
        if let Some(h) = hours { ev.push(if h < 1.5 { "published in the last hour".into() } else if h < 36.0 { format!("published {h:.0} hours ago") } else { format!("published {:.0} days ago", h / 24.0) }); }
        let hit = trends.iter().find(|x| matches(x, &title, &all));
        let trend = hit.map(|x| x.s("title"));
        if let Some(x) = hit { s += 3.5; ev.push(format!("“{}” is rising on Google{}", x.s("title"), x.os("searches").map(|n| format!(" ({n} searches)")).unwrap_or_default())); }
        let others: HashSet<&String> = near.iter().filter(|(id, src, w)| *id != it.s("id") && *src != it.s("source_id") && same_story(w, &title)).map(|x| &x.1).collect();
        if !others.is_empty() { s += others.len().min(3) as f64 * 1.2; ev.push(format!("{} of your other sources report it too", others.len())); }
        if let (Some(v), Some(h)) = (it["meta"].on("views"), hours) {
            let rate = v as f64 / h;
            // Compared with other recent videos of the same channel, so big channels don't always win.
            let mut usual: Vec<f64> = eng.db.all("SELECT published_at,meta_json FROM items WHERE source_id=?1 AND id<>?2 AND published_at IS NOT NULL ORDER BY published_at DESC LIMIT 15", &[&it.s("source_id"), &it.s("id")])?
                .iter().filter_map(|r| Some(r["meta"].on("views")? as f64 / ((t - r.n("published_at")) as f64 / 3_600_000.0).max(0.5))).collect();
            usual.sort_by(f64::total_cmp);
            let times = if usual.len() >= 4 { rate / usual[usual.len() / 2].max(0.1) } else { 0.0 };
            if times >= 2.0 && h < 336.0 { s += if times >= 5.0 { 3.0 } else { 1.8 }; ev.push(format!("{} views, {times:.0} times faster than this channel's usual", nice(v))); }
            else if rate >= 5000.0 { s += 1.5; ev.push(format!("{} views, about {} an hour", nice(v), nice(rate as i64))); }
            else { ev.push(format!("{} views", nice(v))); }
        }
        out.push(Signal { score: s.clamp(1.0, 10.0), evidence: ev, trend });
    }
    Ok(out)
}
fn nice(n: i64) -> String { match n { 1_000_000.. => format!("{:.1}M", n as f64 / 1e6), 10_000.. => format!("{}K", n / 1000), 1000.. => format!("{:.1}K", n as f64 / 1e3), _ => n.to_string() } }

/// The rating out of 10. Fit counts most, and a story that doesn't suit the brand can't be saved by a trend.
pub fn rating(fit: f64, story: f64, trend: f64) -> f64 {
    let c = |x: f64| x.clamp(1.0, 10.0);
    let r = 0.4 * c(fit) + 0.35 * c(story) + 0.25 * c(trend);
    if fit < 4.0 { r.min(4.0) } else if fit < 6.0 { r.min(6.9) } else { r }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn trends_match_stories_not_single_common_words() {
        let t = parse(r#"<rss><item><title>tata motors</title><ht:approx_traffic>50K+</ht:approx_traffic><ht:news_item><ht:news_item_title>Tata Motors shares jump after record electric car sales</ht:news_item_title></ht:news_item></item><item><title>india</title></item></rss>"#);
        assert_eq!((t.len(), t[0].s("searches")), (2, "50K+".into()));
        let hit = |i: usize, s: &str| matches(&t[i], &words(s), &words(s));
        assert!(hit(0, "How Tata bought Jaguar and rebuilt Motors division"));
        assert!(hit(0, "Record electric car sales lift shares"));
        assert!(!hit(0, "Ford motors through the desert"));
        assert!(!hit(1, "A long history of tea"));
    }
    #[test]
    fn a_trend_cannot_rescue_a_bad_fit() {
        assert!(rating(2.0, 9.0, 10.0) <= 4.0);
        assert!(rating(5.0, 10.0, 10.0) < 7.0);
        assert!(rating(9.0, 8.0, 5.0) >= 7.0);
        assert!(rating(7.0, 6.0, 5.0) < 7.0);
    }
}

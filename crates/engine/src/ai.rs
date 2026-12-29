//! Provider-neutral AI layer. Every task has its own ordered list of (provider, model); if one fails
//! for a provider reason, the next is tried. Nothing else in the engine knows which company is behind a call.
use crate::{engine::{Ctx, Engine}, error::{Error, Kind, Result}, secrets, settings, util::*};
use base64::Engine as _;
use serde_json::{json, Value};
use std::time::Duration;

pub const TASKS: &[(&str, &str, &str)] = &[
    ("research", "Research and scoring", "Reads new items and decides which suit each brand"),
    ("strategy", "Finding moments", "Reads transcripts and picks the strongest segments"),
    ("script", "Hooks and on-screen text", "Writes hooks, context lines and topic text"),
    ("vision", "Video understanding", "Looks at still frames to frame the shot and describe silent clips"),
    ("metadata", "Titles and descriptions", "Writes titles, descriptions and hashtags"),
    ("transcription", "Speech to text", "Turns speech into timed words for captions"),
];
pub const KINDS: &[(&str, &str, &str)] = &[
    ("anthropic", "Anthropic Claude", "https://api.anthropic.com"),
    ("openai", "OpenAI", "https://api.openai.com/v1"),
    ("gemini", "Google Gemini", "https://generativelanguage.googleapis.com"),
    ("groq", "Groq", "https://api.groq.com/openai/v1"),
    ("openrouter", "OpenRouter", "https://openrouter.ai/api/v1"),
    ("ollama", "This PC (Ollama)", ""),
    ("compatible", "Other (OpenAI-compatible)", ""),
];

pub struct Ask<'a> {
    pub task: &'a str,
    pub system: String,
    pub user: String,
    pub schema: Value,
    /// JPEG images.
    pub images: Vec<Vec<u8>>,
    pub brand: Option<String>,
    pub project: Option<String>,
}
#[derive(Debug, Clone)]
pub struct Answer { pub value: Value, pub provider: String, pub model: String }

struct Raw { text: String, input: i64, output: i64 }

pub fn secret_id(pid: &str) -> String { format!("provider:{pid}") }

// ---------- configuration ----------

pub fn list(eng: &Engine) -> Result<Value> {
    let mut ps = eng.db.all("SELECT * FROM providers ORDER BY created_at", &[])?;
    for p in ps.iter_mut() {
        let sid = secret_id(&p.s("id"));
        p["key_hint"] = json!(secrets::last4(&eng.db, &sid));
        p["has_key"] = json!(eng.db.int("SELECT count(*) FROM secrets WHERE id=?1", &[&sid])? > 0);
    }
    let routes = eng.db.all("SELECT * FROM routes", &[])?;
    let tasks: Vec<Value> = TASKS.iter().map(|(k, n, d)| json!({"task": k, "name": n, "about": d,
        "chain": routes.iter().find(|r| r.s("task") == *k).map(|r| r["chain"].clone()).unwrap_or(json!([]))})).collect();
    Ok(json!({"providers": ps, "tasks": tasks, "kinds": KINDS.iter().map(|(k, n, u)| json!({"kind": k, "name": n, "base_url": u})).collect::<Vec<_>>(),
        "prices": eng.db.all("SELECT * FROM prices ORDER BY model", &[])?}))
}

/// Saves a provider after a real check with the service.
pub async fn save(eng: &Engine, p: &Value) -> Result<Value> {
    let kind = p.need("kind", "A provider")?;
    let def = KINDS.iter().find(|k| k.0 == kind).ok_or_else(|| Error::invalid("Choose a provider."))?;
    let base = p.os("base_url").unwrap_or(if kind == "ollama" { eng.cfg.endpoints.ollama.clone() } else { def.2.into() }).trim().trim_end_matches('/').to_string();
    let u = url::Url::parse(&base).map_err(|_| Error::invalid("Enter the service address, for example http://localhost:11434/v1"))?;
    let local = matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if u.scheme() != "https" && !local { return Err(Error::invalid("The service address must start with https:// so your key stays private.")); }
    // One PC, one Ollama.
    let same = if kind == "ollama" { eng.db.one("SELECT id FROM providers WHERE kind='ollama'", &[])?.map(|r| r.s("id")) } else { None };
    let id = p.os("id").or(same).unwrap_or_else(id);
    let old = eng.db.one("SELECT * FROM providers WHERE id=?1", &[&id])?;
    let key = p.s("key").trim().to_string();
    if key.is_empty() && !keyless(&kind) && secrets::get(&eng.db, &secret_id(&id)).ok().flatten().is_none() { return Err(Error::invalid("Paste your API key.")); }
    // A stored key must never be sent to a different address than the one it was saved for.
    if let Some(o) = &old { if key.is_empty() && o.s("base_url") != base && o.s("kind") != "compatible" { return Err(Error::invalid("Enter the key again when changing the service address.")); } }
    secrets::remember(&key);
    let use_key = if key.is_empty() { secrets::get(&eng.db, &secret_id(&id))?.unwrap_or_default() } else { key.clone() };
    let models = list_models(eng, &kind, &base, &use_key).await?;
    let name = p.os("name").unwrap_or(def.1.into());
    eng.db.run("INSERT INTO providers(id,kind,name,base_url,models_json,status,last_ok_at,created_at) VALUES(?1,?2,?3,?4,?5,'ok',?6,?6)
        ON CONFLICT(id) DO UPDATE SET name=excluded.name,base_url=excluded.base_url,models_json=excluded.models_json,status='ok',last_error=NULL,last_hint=NULL,blocked_until=NULL,last_ok_at=excluded.last_ok_at",
        &[&id, &kind, &name, &base, &json!(models).to_string(), &now()])?;
    if !key.is_empty() { secrets::put(&eng.db, &secret_id(&id), &key)?; }
    if old.is_none() { auto_route(eng, &id, &kind, &models, &base).await?; }
    resume_waiting(eng)?;
    eng.log("success", &Ctx::default(), &format!("{name} connected. {} models available.", models.len()), None);
    eng.changed(&["providers"]);
    Ok(json!({"id": id, "models": models}))
}
pub fn remove(eng: &Engine, id: &str) -> Result<()> {
    eng.db.run("DELETE FROM providers WHERE id=?1", &[&id])?;
    secrets::delete(&eng.db, &secret_id(id))?;
    for r in eng.db.all("SELECT * FROM routes", &[])? {
        let left: Vec<&Value> = r["chain"].as_array().into_iter().flatten().filter(|c| c.s("provider") != id).collect();
        eng.db.run("UPDATE routes SET chain_json=?2 WHERE task=?1", &[&r.s("task"), &json!(left).to_string()])?;
    }
    eng.changed(&["providers"]);
    Ok(())
}
pub fn set_enabled(eng: &Engine, id: &str, on: bool) -> Result<()> {
    eng.db.run("UPDATE providers SET enabled=?2 WHERE id=?1", &[&id, &on])?;
    if on { resume_waiting(eng)?; }
    eng.changed(&["providers"]);
    Ok(())
}
pub fn set_route(eng: &Engine, task: &str, chain: &Value) -> Result<()> {
    if !TASKS.iter().any(|t| t.0 == task) { return Err(Error::invalid("Unknown task.")); }
    let arr = chain.as_array().ok_or_else(|| Error::invalid("Choose a provider and model."))?;
    for c in arr {
        c.need("provider", "A provider")?;
        c.need("model", "A model")?;
        if eng.db.int("SELECT count(*) FROM providers WHERE id=?1", &[&c.s("provider")])? == 0 { return Err(Error::not_found("provider")); }
    }
    write_route(eng, task, chain)?;
    resume_waiting(eng)?;
    eng.changed(&["providers"]);
    Ok(())
}
fn write_route(eng: &Engine, task: &str, chain: &Value) -> Result<()> {
    eng.db.run("INSERT INTO routes(task,chain_json) VALUES(?1,?2) ON CONFLICT(task) DO UPDATE SET chain_json=excluded.chain_json", &[&task, &chain.to_string()])?;
    Ok(())
}
/// Jobs held back by missing or failing AI can go again as soon as something changes.
fn resume_waiting(eng: &Engine) -> Result<()> {
    eng.db.run("UPDATE jobs SET run_after=0 WHERE state='waiting' AND error_code IN ('ai_not_set','ai_unavailable','ai_cap')", &[])?;
    eng.wake.notify_one();
    Ok(())
}

fn is_transcriber(m: &str) -> bool { let m = m.to_lowercase(); m.contains("whisper") || m.contains("transcribe") }
fn is_chat(kind: &str, m: &str) -> bool {
    let m = m.to_lowercase();
    let bad = ["whisper", "transcribe", "tts", "embed", "image", "dall-e", "moderation", "realtime", "audio", "sora", "guard", "aqa", "veo", "imagen", "babbage", "davinci", "live", "search", "codex", "robotics", "computer-use"];
    if bad.iter().any(|b| m.contains(b)) { return false; }
    match kind { "openai" => m.starts_with("gpt") || m.starts_with('o'), "gemini" => m.starts_with("gemini"), _ => true }
}
/// First sensible model for a new provider. The owner can change it at any time.
fn pick_model(kind: &str, models: &[String]) -> Option<String> {
    if kind == "anthropic" { if let Some(m) = models.iter().find(|m| *m == "claude-opus-5-6") { return Some(m.clone()); } }
    let chat: Vec<&String> = models.iter().filter(|m| is_chat(kind, m)).collect();
    let prefer: &[&str] = match kind { "openai" => &["mini"], "gemini" => &["flash-latest", "flash"], "groq" => &["gpt-oss-120b", "llama-3.3-70b", "70b"], "anthropic" => &["opus", "sonnet"], "ollama" => &["qwen3.5", "gemma", "qwen"], _ => &[] };
    let stable = |m: &&&String| !m.contains("preview") && !m.contains("exp") && !m.contains("lite");
    for p in prefer {
        let mut c: Vec<_> = chat.iter().filter(|m| m.contains(p)).collect();
        c.sort_by(|a, b| b.cmp(a));
        if let Some(m) = c.iter().find(|m| stable(m)).or(c.first()) { return Some(m.to_string()); }
    }
    chat.first().map(|s| s.to_string())
}
fn keyless(kind: &str) -> bool { matches!(kind, "compatible" | "ollama") }
async fn auto_route(eng: &Engine, id: &str, kind: &str, models: &[String], base: &str) -> Result<()> {
    let routes = eng.db.all("SELECT * FROM routes", &[])?;
    for (task, ..) in TASKS {
        let model = if *task == "transcription" {
            match kind {
                "gemini" => pick_model(kind, models),
                "anthropic" | "ollama" => None,
                _ => models.iter().find(|m| m.as_str() == "whisper-large-v3-turbo").or(models.iter().find(|m| m.contains("whisper"))).or(models.iter().find(|m| is_transcriber(m))).cloned(),
            }
        } else { pick_model(kind, models) };
        let Some(model) = model else { continue };
        if kind == "ollama" && *task == "vision" && !sees(base, &model).await { continue; }
        let mut chain = routes.iter().find(|r| r.s("task") == *task).and_then(|r| r["chain"].as_array().cloned()).unwrap_or_default();
        chain.push(json!({"provider": id, "model": model}));
        write_route(eng, task, &json!(chain))?;
    }
    Ok(())
}

async fn list_models(eng: &Engine, kind: &str, base: &str, key: &str) -> Result<Vec<String>> {
    let r = match kind {
        "anthropic" => eng.http.get(format!("{base}/v1/models?limit=100")).header("x-api-key", key).header("anthropic-version", ANTHROPIC_VERSION),
        "gemini" => eng.http.get(format!("{base}/v1beta/models?pageSize=200")).header("x-goog-api-key", key),
        "ollama" => patient()?.get(format!("{base}/api/tags")),
        _ => { let r = eng.http.get(format!("{base}/models")); if key.is_empty() { r } else { r.bearer_auth(key) } }
    };
    let v = send(r.timeout(Duration::from_secs(40)), kind).await?;
    if kind == "ollama" && v["models"].as_array().map(|m| m.is_empty()).unwrap_or(true) { return Err(Error::permanent("no_models", "Ollama is running, but it has no model yet.").hint("Choose a model above. Clipflow downloads it for you.")); }
    let mut out: Vec<String> = if kind == "ollama" { v["models"].as_array().into_iter().flatten().map(|m| m.s("name")).collect() } else if kind == "gemini" {
        v["models"].as_array().into_iter().flatten()
            .filter(|m| m["supportedGenerationMethods"].as_array().map(|a| a.iter().any(|x| x == "generateContent")).unwrap_or(true))
            .map(|m| m.s("name").trim_start_matches("models/").to_string()).collect()
    } else { v["data"].as_array().into_iter().flatten().map(|m| m.s("id")).collect() };
    out.retain(|m| !m.is_empty());
    if kind != "anthropic" { out.sort(); }
    if out.is_empty() { return Err(Error::permanent("no_models", "The service answered but offered no models.").hint("Check that the address and key belong to the same service.")); }
    Ok(out)
}

// ---------- calls ----------

const ANTHROPIC_VERSION: &str = "2026-10-21";

async fn send(r: reqwest::RequestBuilder, kind: &str) -> Result<Value> {
    let res = match r.send().await {
        Err(e) if kind == "ollama" && e.is_connect() => return Err(not_running()),
        Err(e) if kind == "ollama" && e.is_timeout() => return Err(Error::permanent("ai_slow", "The model on this PC took too long to answer.").hint("Choose a smaller model in AI Providers, or close other programs.")),
        r => r?,
    };
    let st = res.status().as_u16();
    let after = res.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<i64>().ok());
    let body = res.text().await?;
    let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    if (200..300).contains(&st) {
        if v.is_null() { return Err(Error::retry("ai_bad_answer", "The AI service sent an unreadable answer.").detail(body)); }
        return Ok(v);
    }
    let msg = v["error"]["message"].as_str().or(v["error"].as_str()).or(v["message"].as_str()).unwrap_or("").to_string();
    let low = msg.to_lowercase();
    let who = KINDS.iter().find(|k| k.0 == kind).map(|k| k.1).unwrap_or("The AI service");
    let e = if kind == "ollama" && low.contains("memory") {
        Error::retry("ai_memory", "The model on this PC needs more free memory than there is.").after(300).hint("Close other programs, or choose a smaller model in AI Providers. Clipflow keeps trying.")
    } else if kind == "ollama" && st == 404 {
        Error::permanent("ai_model", "The chosen model isn't downloaded on this PC.").hint("Open AI Providers and download it again, or choose another one.")
    } else if st == 401 || low.contains("api key not valid") || low.contains("invalid api key") || low.contains("api key expired") {
        Error::permanent("ai_key", format!("{who} rejected the API key. It may be wrong, expired or revoked.")).hint("Paste a new key in AI Providers.")
    } else if low.contains("quota") && low.contains("billing") || low.contains("credit balance") || low.contains("insufficient_quota") || st == 402 || v["error"]["code"] == "insufficient_quota" {
        Error::permanent("ai_credit", format!("Your {who} account has no credit left.")).hint("Add credit on their website, or switch to another provider. A chat subscription doesn't include API use.")
    } else if st == 429 {
        Error::retry("ai_busy", format!("{who} is limiting requests right now.")).after(after.unwrap_or(60).clamp(5, 3600))
    } else if st == 403 {
        Error::permanent("ai_forbidden", format!("{who} doesn't allow this key to use that model.")).hint("Choose another model in AI Providers.")
    } else if st == 404 {
        Error::permanent("ai_model", format!("{who} no longer offers the chosen model.")).hint("Choose another model in AI Providers.")
    } else if st == 413 {
        Error::permanent("ai_too_large", format!("That was too much for {who} to process at once."))
    } else if st >= 500 || st == 408 {
        Error::retry("ai_down", format!("{who} is having problems right now.")).after(after.unwrap_or(120))
    } else {
        Error::permanent("ai_request", format!("{who} could not process the request.")).hint("Try another model for this task in AI Providers.")
    };
    Err(e.detail(if msg.is_empty() { format!("HTTP {st}: {body}") } else { format!("HTTP {st}: {msg}") }))
}

async fn call_text(eng: &Engine, p: &Value, model: &str, key: &str, a: &Ask<'_>) -> Result<Raw> {
    let (kind, base) = (p.s("kind"), p.s("base_url"));
    let b64: Vec<String> = a.images.iter().map(|i| base64::engine::general_purpose::STANDARD.encode(i)).collect();
    let sys = format!("{}\n\nAnswer with one JSON object and nothing else. It must match this JSON Schema:\n{}", a.system, a.schema);
    let t = Duration::from_secs(280);
    match kind.as_str() {
        "anthropic" => {
            let mut content: Vec<Value> = b64.iter().map(|d| json!({"type":"image","source":{"type":"base64","media_type":"image/jpeg","data":d}})).collect();
            content.push(json!({"type":"text","text":a.user}));
            let body = json!({"model": model, "max_tokens": 16000, "system": sys, "messages": [{"role":"user","content":content}],
                "output_config": {"format": {"type": "json_schema", "schema": a.schema}}});
            let r = eng.http.post(format!("{base}/v1/messages")).header("x-api-key", key).header("anthropic-version", ANTHROPIC_VERSION).timeout(t).json(&body);
            let v = send(r, &kind).await?;
            match v.s("stop_reason").as_str() {
                "refusal" => return Err(Error::permanent("ai_refused", "The AI declined to work on this material.").hint("Choose other material, or use another provider for this task.")),
                "max_tokens" => return Err(Error::permanent("ai_cut_off", "The AI's answer was cut off.")),
                "schema_enforcement_failed" => return Err(Error::retry("ai_bad_answer", "The AI's answer didn't fit the expected form.")),
                _ => {}
            }
            let text = v["content"].as_array().into_iter().flatten().filter(|b| b["type"] == "text").map(|b| b.s("text")).collect::<String>();
            Ok(Raw { text, input: v["usage"].n("input_tokens") + v["usage"].n("cache_read_input_tokens") + v["usage"].n("cache_creation_input_tokens"), output: v["usage"].n("output_tokens") })
        }
        "ollama" => {
            // Room for the question and the answer. Kept as small as possible, because it is taken from the PC's memory.
            let need = (sys.len() + a.user.len()) as f64 / 3.2 + b64.len() as f64 * 700.0 + 2600.0;
            let room = ((need / 1024.0).ceil() as i64 * 1024).clamp(4096, 32_768);
            let mut user = json!({"role": "user", "content": a.user});
            if !b64.is_empty() { user["images"] = json!(b64); }
            let body = json!({"model": model, "stream": false, "think": false, "keep_alive": "3m", "format": a.schema,
                "messages": [{"role": "system", "content": sys}, user], "options": {"num_ctx": room, "num_predict": 2400, "temperature": 0.4}});
            let v = send(patient()?.post(format!("{base}/api/chat")).json(&body), &kind).await?;
            if v.s("done_reason") == "length" { return Err(Error::retry("ai_cut_off", "The model on this PC got stuck in its answer.").hint("Try a larger model in AI Providers.")); }
            Ok(Raw { text: v["message"].s("content"), input: v.n("prompt_eval_count"), output: v.n("eval_count") })
        }
        "gemini" => {
            let mut parts: Vec<Value> = b64.iter().map(|d| json!({"inline_data":{"mime_type":"image/jpeg","data":d}})).collect();
            parts.push(json!({"text": a.user}));
            gemini(eng, &base, model, key, &sys, parts).await
        }
        _ => {
            let mut content: Vec<Value> = b64.iter().map(|d| json!({"type":"image_url","image_url":{"url":format!("data:image/jpeg;base64,{d}")}})).collect();
            let user = if content.is_empty() { json!(a.user) } else { content.push(json!({"type":"text","text":a.user})); json!(content) };
            let mut body = json!({"model": model, "messages": [{"role":"system","content":sys},{"role":"user","content":user}], "response_format": {"type":"json_object"}});
            let mk = |b: &Value| { let r = eng.http.post(format!("{base}/chat/completions")).timeout(t).json(b); if key.is_empty() { r } else { r.bearer_auth(key) } };
            let v = match send(mk(&body), &kind).await {
                // Some compatible services don't know response_format; the prompt alone is enough.
                Err(e) if e.code == "ai_request" && e.detail.as_deref().unwrap_or("").contains("response_format") => {
                    body.as_object_mut().unwrap().remove("response_format");
                    send(mk(&body), &kind).await?
                }
                r => r?,
            };
            let ch = &v["choices"][0];
            if ch["message"]["refusal"].is_string() || ch["finish_reason"] == "content_filter" { return Err(Error::permanent("ai_refused", "The AI declined to work on this material.").hint("Choose other material, or use another provider for this task.")); }
            Ok(Raw { text: ch["message"].s("content"), input: v["usage"].n("prompt_tokens"), output: v["usage"].n("completion_tokens") })
        }
    }
}
// ---------- models on this PC ----------

fn not_running() -> Error { Error::retry("ai_down", "Ollama isn't running on this PC.").after(120).hint("Open Ollama from the Start menu. If you don't have it, install it from ollama.com. Clipflow continues by itself.") }
/// A small PC may think for many minutes before the first word arrives.
fn patient() -> Result<reqwest::Client> { Ok(reqwest::Client::builder().no_proxy().connect_timeout(Duration::from_secs(10)).timeout(Duration::from_secs(45 * 60)).build()?) }
async fn sees(base: &str, model: &str) -> bool {
    let Ok(c) = patient() else { return false };
    let r = c.post(format!("{base}/api/show")).timeout(Duration::from_secs(20)).json(&json!({"model": model}));
    send(r, "ollama").await.ok().and_then(|v| v["capabilities"].as_array().map(|c| c.iter().any(|x| x == "vision"))).unwrap_or(false)
}
/// True if the first choice for a task runs on this PC.
pub fn on_this_pc(eng: &Engine, task: &str) -> bool {
    chain(eng, task).ok().and_then(|c| c.into_iter().next()).map(|s| s.p.s("kind") == "ollama" || s.p.s("base_url").contains("//localhost") || s.p.s("base_url").contains("//127.0.0.1")).unwrap_or(false)
}
/// Lets go of a loaded model, so rendering and speech recognition can use the memory.
pub async fn free_memory(eng: &Engine) {
    let Ok(Some(p)) = eng.db.one("SELECT * FROM providers WHERE kind='ollama' AND enabled=1", &[]) else { return };
    let base = p.s("base_url");
    let Ok(c) = patient() else { return };
    let Ok(v) = send(c.get(format!("{base}/api/ps")).timeout(Duration::from_secs(5)), "ollama").await else { return };
    let routes = eng.db.all("SELECT * FROM routes", &[]).unwrap_or_default();
    // Only models Clipflow uses. Another program may be working with a different one.
    let ours = |m: &str| routes.iter().any(|r| r["chain"].as_array().into_iter().flatten().any(|c| c.s("provider") == p.s("id") && c.s("model") == m));
    for m in v["models"].as_array().into_iter().flatten().map(|m| m.s("name")).filter(|m| ours(m)) {
        let _ = send(c.post(format!("{base}/api/generate")).timeout(Duration::from_secs(20)).json(&json!({"model": m, "keep_alive": 0})), "ollama").await;
        tokio::time::sleep(Duration::from_millis(1200)).await;
    }
}

/// Small models that can also look at pictures: name, description, download in GB, free memory it wants in GB.
const LOCAL: &[(&str, &str, f64, f64)] = &[
    ("qwen3.5:0.8b", "Smallest", 1.3, 2.0),
    ("qwen3.5:2b", "Balanced", 2.7, 3.5),
    ("qwen3.5:4b", "Best writing", 3.3, 5.0),
];
pub async fn local_status(eng: &Engine) -> Result<Value> {
    let base = eng.db.one("SELECT base_url FROM providers WHERE kind='ollama'", &[])?.map(|p| p.s("base_url")).unwrap_or(eng.cfg.endpoints.ollama.clone());
    let tags = send(patient()?.get(format!("{base}/api/tags")).timeout(Duration::from_secs(4)), "ollama").await.ok();
    let have: Vec<Value> = tags.iter().flat_map(|t| t["models"].as_array().cloned().unwrap_or_default()).map(|m| json!({"model": m.s("name"), "gb": (m.f("size") / 1e8).round() / 10.0})).collect();
    let total = eng.total_mb();
    let best = if total < 7000 { 0 } else if total < 14_000 { 1 } else { 2 };
    let route = eng.db.one("SELECT * FROM routes WHERE task='script'", &[])?.map(|r| r["chain"][0].clone()).unwrap_or(Value::Null);
    let using = eng.db.one("SELECT kind FROM providers WHERE id=?1", &[&route.s("provider")])?.filter(|p| p.s("kind") == "ollama").map(|_| route.s("model"));
    Ok(json!({"running": tags.is_some(), "installed": have, "memory_mb": total, "free_mb": eng.free_mb(), "using": using, "recommended": LOCAL[best].0,
        "choices": LOCAL.iter().map(|(m, l, gb, need)| json!({"model": m, "label": l, "gb": gb, "need_gb": need, "installed": have.iter().any(|h| h.s("model") == *m)})).collect::<Vec<_>>(),
        "job": eng.db.one("SELECT id,title,state,progress,message,wait_reason,error,hint,payload_json FROM jobs WHERE kind='tool' AND dedupe='tool:model' AND state IN ('queued','running','waiting','failed') ORDER BY created_at DESC LIMIT 1", &[])?}))
}
fn good_name(m: &str) -> bool { !m.is_empty() && m.len() < 120 && m.chars().all(|c| c.is_ascii_alphanumeric() || "._:/-".contains(c)) }
/// Uses one model on this PC for everything, downloading it first if needed.
pub async fn local_use(eng: &Engine, p: &Value) -> Result<Value> {
    let model = p.s("model").trim().to_string();
    if !good_name(&model) { return Err(Error::invalid("Choose a model.")); }
    let st = local_status(eng).await?;
    if !st.b("running") { return Err(not_running()); }
    let only = p.get("only").map(|_| p.b("only")).unwrap_or(true);
    if only {
        settings::update(eng, &json!({"transcription": "local"}))?;
        let t = crate::tools::status(eng)?;
        if t["tools"].as_array().into_iter().flatten().any(|x| ["whisper", "model"].contains(&x.s("id").as_str()) && !x.b("installed")) { crate::tools::queue(eng, "whisper")?; }
    }
    if st["installed"].as_array().into_iter().flatten().any(|m| m.s("model") == model) { local_route(eng, &model, only).await?; return Ok(json!({"ready": true})); }
    crate::jobs::enqueue(eng, crate::jobs::NewJob { kind: "tool", title: format!("Download the AI model {model}"), dedupe: Some("tool:model".into()), payload: json!({"what": "llm", "model": model, "only": only}), priority: 20, ..Default::default() })?;
    Ok(json!({"ready": false}))
}
async fn local_route(eng: &Engine, model: &str, only: bool) -> Result<()> {
    let r = save(eng, &json!({"kind": "ollama"})).await?;
    let id = r.s("id");
    eng.db.run("UPDATE providers SET enabled=1 WHERE id=?1", &[&id])?;
    let base = eng.db.one("SELECT base_url FROM providers WHERE id=?1", &[&id])?.map(|p| p.s("base_url")).unwrap_or_default();
    let eyes = sees(&base, model).await;
    let mut all = vec![];
    for (task, ..) in TASKS.iter().filter(|t| t.0 != "transcription") {
        let old = eng.db.one("SELECT * FROM routes WHERE task=?1", &[task])?.and_then(|r| r["chain"].as_array().cloned()).unwrap_or_default();
        let mut c: Vec<Value> = if *task == "vision" && !eyes { vec![] } else { vec![json!({"provider": id, "model": model})] };
        if !only { c.extend(old.into_iter().filter(|x| x.s("provider") != id)); }
        all.push((*task, json!(c).to_string()));
    }
    // All tasks change over together, so nothing runs with half of them on the old AI.
    eng.db.tx(|c| {
        for (task, chain) in &all { c.execute("INSERT INTO routes(task,chain_json) VALUES(?1,?2) ON CONFLICT(task) DO UPDATE SET chain_json=excluded.chain_json", [*task, chain.as_str()])?; }
        Ok(())
    })?;
    resume_waiting(eng)?;
    eng.log("success", &Ctx::default(), &format!("{model} on this PC now does the AI work."), None);
    eng.changed(&["providers"]);
    Ok(())
}
/// Downloads a model through Ollama, which checks every part itself.
pub async fn pull_job(cx: &crate::jobs::JobCtx) -> Result<()> {
    use futures_util::StreamExt;
    let eng = &cx.eng;
    let p = &cx.job["payload"];
    let model = p.s("model");
    cx.stage("tool", &format!("Downloading {model}"))?;
    let base = eng.db.one("SELECT base_url FROM providers WHERE kind='ollama'", &[])?.map(|p| p.s("base_url")).unwrap_or(eng.cfg.endpoints.ollama.clone());
    let c = reqwest::Client::builder().no_proxy().connect_timeout(Duration::from_secs(10)).read_timeout(Duration::from_secs(300)).build()?;
    let r = c.post(format!("{base}/api/pull")).json(&json!({"model": model})).send().await.map_err(|e| if e.is_connect() { not_running() } else { e.into() })?;
    let (mut s, mut buf, mut done, mut parts) = (r.bytes_stream(), String::new(), false, std::collections::HashMap::<String, (f64, f64)>::new());
    while let Some(b) = s.next().await {
        cx.check()?;
        buf += &String::from_utf8_lossy(&b?);
        while let Some(i) = buf.find('\n') {
            let l: String = buf.drain(..=i).collect();
            let Ok(v) = serde_json::from_str::<Value>(l.trim()) else { continue };
            if let Some(e) = v.os("error") {
                return Err(if e.contains("does not exist") || e.contains("not found") { Error::permanent("ai_model", format!("Ollama has no model called {model}.")).detail(e) } else { Error::retry("download", "The model could not be downloaded.").detail(e) });
            }
            if v.f("total") > 0.0 {
                parts.insert(v.s("digest"), (v.f("completed"), v.f("total")));
                let (a, b) = parts.values().fold((0.0, 0.0), |x, y| (x.0 + y.0, x.1 + y.1));
                cx.progress(a / b * 0.99);
            }
            if v.s("status") == "success" { done = true; }
        }
    }
    if !done { return Err(Error::retry("download", "The model download was interrupted. It continues where it stopped.").after(30)); }
    local_route(eng, &model, p.b("only")).await
}

async fn gemini(eng: &Engine, base: &str, model: &str, key: &str, sys: &str, parts: Vec<Value>) -> Result<Raw> {
    let body = json!({"systemInstruction":{"parts":[{"text":sys}]},"contents":[{"role":"user","parts":parts}],"generationConfig":{"responseMimeType":"application/json"}});
    let v = send(eng.http.post(format!("{base}/v1beta/models/{model}:generateContent")).header("x-goog-api-key", key).timeout(Duration::from_secs(280)).json(&body), "gemini").await?;
    let c = &v["candidates"][0];
    if c.is_null() || matches!(c.s("finishReason").as_str(), "SAFETY" | "PROHIBITED_CONTENT" | "RECITATION" | "BLOCKLIST") {
        return Err(Error::permanent("ai_refused", "The AI declined to work on this material.").hint("Choose other material, or use another provider for this task."));
    }
    let text = c["content"]["parts"].as_array().into_iter().flatten().filter(|p| !p.b("thought")).map(|p| p.s("text")).collect::<String>();
    let u = &v["usageMetadata"];
    Ok(Raw { text, input: u.n("promptTokenCount"), output: u.n("candidatesTokenCount") + u.n("thoughtsTokenCount") })
}

pub fn parse_json(t: &str) -> Option<Value> {
    let t = t.trim();
    if let Ok(v) = serde_json::from_str::<Value>(t) { return v.is_object().then_some(v); }
    let (a, b) = (t.find('{')?, t.rfind('}')?);
    serde_json::from_str::<Value>(t.get(a..=b)?).ok().filter(|v| v.is_object())
}
/// Checks an answer against the subset of JSON Schema we use.
pub fn fits(v: &Value, s: &Value) -> std::result::Result<(), String> {
    match s["type"].as_str().unwrap_or("") {
        "object" => {
            let o = v.as_object().ok_or("expected an object")?;
            for r in s["required"].as_array().into_iter().flatten().filter_map(|r| r.as_str()) { if !o.contains_key(r) { return Err(format!("missing {r}")); } }
            for (k, ps) in s["properties"].as_object().into_iter().flatten() { if let Some(x) = o.get(k) { fits(x, ps).map_err(|e| format!("{k}: {e}"))?; } }
            Ok(())
        }
        "array" => { for x in v.as_array().ok_or("expected a list")? { fits(x, &s["items"])?; } Ok(()) }
        "string" => {
            let t = v.as_str().ok_or("expected text")?;
            match s["enum"].as_array() { Some(e) if !e.iter().any(|x| x == t) => Err(format!("unexpected value {t}")), _ => Ok(()) }
        }
        "number" | "integer" => v.as_f64().map(|_| ()).ok_or("expected a number".into()),
        "boolean" => v.as_bool().map(|_| ()).ok_or("expected true or false".into()),
        _ => Ok(()),
    }
}

pub fn month_start() -> i64 {
    use chrono::{Datelike, Local, TimeZone};
    let n = Local::now();
    Local.with_ymd_and_hms(n.year(), n.month(), 1, 0, 0, 0).earliest().map(|d| d.timestamp_millis()).unwrap_or(0)
}
fn check_cap(eng: &Engine) -> Result<()> {
    let cap = eng.db.setting("monthly_cap").and_then(|v| v.as_f64()).unwrap_or(0.0);
    if cap <= 0.0 { return Ok(()); }
    let spent = eng.db.one("SELECT sum(cost) c FROM usage WHERE ts>=?1", &[&month_start()])?.map(|v| v.f("c")).unwrap_or(0.0);
    if spent >= cap { return Err(Error::wait("ai_cap", format!("The monthly AI limit you set ({cap:.2} USD) has been reached."), 3600).hint("Raise the limit in AI Providers, or wait for next month.")); }
    Ok(())
}
#[allow(clippy::too_many_arguments)]
fn record(eng: &Engine, p: &Value, model: &str, task: &str, brand: &Option<String>, project: &Option<String>, input: i64, output: i64, audio: f64, err: Option<&Error>) -> Result<()> {
    let pr = eng.db.one("SELECT * FROM prices WHERE model=?1", &[&model])?;
    let cost: Option<f64> = if p.s("kind") == "ollama" { Some(0.0) } else { pr.and_then(|r| if audio > 0.0 { r.of("minute").map(|m| m * audio / 60.0) } else { Some((r.of("input")? * input as f64 + r.of("output")? * output as f64) / 1e6) }) };
    eng.db.run("INSERT INTO usage(ts,provider_id,provider_name,model,task,brand_id,project_id,input_tokens,output_tokens,audio_s,cost,ok,error) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
        &[&now(), &p.s("id"), &p.s("name"), &model, &task, brand, project, &input, &output, &audio, &cost, &err.is_none(), &err.map(|e| e.message.clone())])?;
    match err {
        None => { eng.db.run("UPDATE providers SET status='ok',last_error=NULL,last_hint=NULL,blocked_until=NULL,last_ok_at=?2 WHERE id=?1", &[&p.s("id"), &now()])?; }
        Some(e) if ["ai_key", "ai_credit", "ai_busy", "ai_down", "ai_memory"].contains(&e.code.as_str()) => {
            let was = p.s("status");
            let until = if e.kind == Kind::Retry { Some(now() + e.after_secs.unwrap_or(60) * 1000) } else { None };
            let st = if e.kind == Kind::Retry { "busy" } else { "error" };
            eng.db.run("UPDATE providers SET status=?2,last_error=?3,last_hint=?4,blocked_until=?5 WHERE id=?1", &[&p.s("id"), &st, &e.message, &e.hint, &until])?;
            if st == "error" && was != "error" { eng.notify("error", &format!("{} needs attention", p.s("name")), &e.message, "providers"); }
        }
        _ => {}
    }
    eng.changed(&["providers", "usage"]);
    Ok(())
}

struct Step { p: Value, model: String, key: String }
/// The usable providers for a task, best first.
fn chain(eng: &Engine, task: &str) -> Result<Vec<Step>> {
    let name = TASKS.iter().find(|t| t.0 == task).map(|t| t.1).unwrap_or(task);
    let r = eng.db.one("SELECT * FROM routes WHERE task=?1", &[&task])?;
    let mut out = vec![];
    for c in r.as_ref().and_then(|r| r["chain"].as_array()).into_iter().flatten() {
        let Some(p) = eng.db.one("SELECT * FROM providers WHERE id=?1 AND enabled=1", &[&c.s("provider")])? else { continue };
        let key = match secrets::get(&eng.db, &secret_id(&c.s("provider"))) {
            Ok(k) => k.unwrap_or_default(),
            Err(e) => { eng.db.run("UPDATE providers SET status='error',last_error=?2,last_hint=?3 WHERE id=?1", &[&p.s("id"), &e.message, &e.hint])?; continue }
        };
        if key.is_empty() && !keyless(&p.s("kind")) { continue; }
        out.push(Step { p, model: c.s("model"), key });
    }
    if out.is_empty() {
        return Err(Error::wait("ai_not_set", format!("No AI provider is set up for “{name}”."), 1800).hint("Add one in AI Providers. The job continues by itself afterwards."));
    }
    // Providers resting after a limit go last rather than being skipped.
    let t = now();
    out.sort_by_key(|s| (s.p.on("blocked_until").map(|b| b > t).unwrap_or(false), s.p.s("status") == "error"));
    Ok(out)
}
fn all_failed(errs: Vec<(String, Error)>) -> Error {
    let last = errs.last().map(|e| e.1.clone()).unwrap();
    let detail = errs.iter().map(|(n, e)| format!("{n}: {} {}", e.message, e.detail.clone().unwrap_or_default())).collect::<Vec<_>>().join("\n");
    if let Some((_, r)) = errs.iter().find(|(_, e)| e.code == "ai_refused") { return r.clone().detail(detail); }
    let provider_side = |e: &Error| ["ai_key", "ai_credit", "ai_busy", "ai_down", "ai_memory", "ai_model", "ai_forbidden", "network"].contains(&e.code.as_str());
    if errs.iter().all(|(_, e)| provider_side(e)) {
        let secs = errs.iter().filter(|(_, e)| e.kind == Kind::Retry).map(|(_, e)| e.after_secs.unwrap_or(120)).min().unwrap_or(1800);
        return Error::wait("ai_unavailable", if errs.len() == 1 { last.message.clone() } else { format!("None of your AI providers could answer. {}", last.message) }, secs)
            .hint(last.hint.unwrap_or("Clipflow will try again by itself. You can also switch provider in AI Providers.".into())).detail(detail);
    }
    Error::retry("ai_failed", last.message).hint(last.hint.unwrap_or("Try another model for this task in AI Providers.".into())).detail(detail)
}

pub async fn ask(eng: &Engine, a: Ask<'_>) -> Result<Answer> {
    check_cap(eng)?;
    let mut errs = vec![];
    for s in chain(eng, a.task)? {
        // One extra try when the answer isn't in the expected form.
        for round in 0..2 {
            let r = call_text(eng, &s.p, &s.model, &s.key, &a).await.and_then(|raw| {
                let parsed = parse_json(&raw.text).ok_or("not JSON".to_string()).and_then(|v| fits(&v, &a.schema).map(|_| v));
                Ok((raw, parsed))
            });
            match r {
                Ok((raw, Ok(value))) => {
                    record(eng, &s.p, &s.model, a.task, &a.brand, &a.project, raw.input, raw.output, 0.0, None)?;
                    if !errs.is_empty() { eng.log("warning", &Ctx { brand: a.brand.clone(), project: a.project.clone(), ..Default::default() }, &format!("Switched to {} because another provider could not answer.", s.p.s("name")), None); }
                    return Ok(Answer { value, provider: s.p.s("name"), model: s.model });
                }
                Ok((raw, Err(why))) => {
                    let e = Error::retry("ai_bad_answer", format!("{} gave an answer Clipflow could not use.", s.p.s("name"))).detail(format!("{why}: {}", clip(&raw.text, 600)));
                    record(eng, &s.p, &s.model, a.task, &a.brand, &a.project, raw.input, raw.output, 0.0, Some(&e))?;
                    if round == 1 { errs.push((s.p.s("name"), e)); }
                }
                Err(e) => {
                    record(eng, &s.p, &s.model, a.task, &a.brand, &a.project, 0, 0, 0.0, Some(&e))?;
                    errs.push((s.p.s("name"), e));
                    break;
                }
            }
        }
    }
    Err(all_failed(errs))
}

/// Timed words from a compressed audio file.
pub async fn transcribe(eng: &Engine, audio: &std::path::Path, secs: f64, brand: Option<String>, project: Option<String>) -> Result<(Value, String)> {
    if settings::text(&eng.db, "transcription") == "local" { free_memory(eng).await; return Ok((crate::tools::whisper(eng, audio).await?, "On this PC".into())); }
    check_cap(eng)?;
    let bytes = tokio::fs::read(audio).await?;
    let mut errs = vec![];
    for s in chain(eng, "transcription")? {
        let r = match s.p.s("kind").as_str() {
            "gemini" => gemini_transcribe(eng, &s, &bytes).await,
            "ollama" => Err(Error::permanent("ai_request", "Ollama can't transcribe audio.").hint("Use local speech recognition in Settings, Videos.")),
            "anthropic" => Err(Error::permanent("ai_request", "Claude can't transcribe audio.").hint("Choose OpenAI, Groq or Gemini for Speech to text.")),
            k => whisper_api(eng, &s, k, bytes.clone()).await,
        };
        match r {
            Ok(v) => {
                record(eng, &s.p, &s.model, "transcription", &brand, &project, v.n("input_tokens"), v.n("output_tokens"), secs, None)?;
                return Ok((v, format!("{} · {}", s.p.s("name"), s.model)));
            }
            Err(e) => { record(eng, &s.p, &s.model, "transcription", &brand, &project, 0, 0, secs, Some(&e))?; errs.push((s.p.s("name"), e)); }
        }
    }
    Err(all_failed(errs))
}
async fn whisper_api(eng: &Engine, s: &Step, kind: &str, bytes: Vec<u8>) -> Result<Value> {
    let whisper = s.model.to_lowercase().contains("whisper");
    let part = reqwest::multipart::Part::bytes(bytes).file_name("audio.mp3").mime_str("audio/mpeg").map_err(|e| Error::permanent("internal", e.to_string()))?;
    let mut f = reqwest::multipart::Form::new().part("file", part).text("model", s.model.clone());
    f = if whisper { f.text("response_format", "verbose_json").text("timestamp_granularities[]", "word").text("timestamp_granularities[]", "segment") } else { f.text("response_format", "json") };
    let r = eng.http.post(format!("{}/audio/transcriptions", s.p.s("base_url"))).timeout(Duration::from_secs(600)).multipart(f);
    let v = send(if s.key.is_empty() { r } else { r.bearer_auth(&s.key) }, kind).await?;
    let words: Vec<Value> = v["words"].as_array().into_iter().flatten().map(|w| json!({"w": w.s("word").trim(), "s": w.f("start"), "e": w.f("end")})).filter(|w| !w.s("w").is_empty()).collect();
    let segs = v["segments"].as_array().cloned().unwrap_or_default();
    if words.is_empty() && segs.is_empty() && !v.s("text").trim().is_empty() {
        return Err(Error::permanent("ai_no_timing", format!("“{}” doesn't provide word timing, which captions need.", s.model)).hint("Choose a Whisper model for Speech to text in AI Providers."));
    }
    // Whisper reports how likely it is that a stretch has no speech at all.
    let ns = if segs.is_empty() { 0.0 } else { segs.iter().map(|x| x.f("no_speech_prob")).sum::<f64>() / segs.len() as f64 };
    let words = if words.is_empty() { spread(&segs) } else { words };
    Ok(json!({"words": words, "language": v.s("language"), "no_speech": ns}))
}
async fn gemini_transcribe(eng: &Engine, s: &Step, bytes: &[u8]) -> Result<Value> {
    let sys = "Transcribe the audio exactly as spoken, in its own language. Split it into short phrases of at most 6 words. Times are seconds from the start with two decimals. If there is only music, singing or no speech, set kind to music or none and return no phrases.\n\nAnswer with one JSON object: {\"kind\":\"speech\"|\"music\"|\"none\",\"language\":\"en\",\"phrases\":[{\"start\":0.0,\"end\":1.2,\"text\":\"...\"}]}";
    let parts = vec![json!({"inline_data":{"mime_type":"audio/mp3","data":base64::engine::general_purpose::STANDARD.encode(bytes)}}), json!({"text":"Transcribe this."})];
    let raw = gemini(eng, &s.p.s("base_url"), &s.model, &s.key, sys, parts).await?;
    let v = parse_json(&raw.text).ok_or_else(|| Error::retry("ai_bad_answer", "Gemini gave an answer Clipflow could not use.").detail(clip(&raw.text, 400)))?;
    let segs = v["phrases"].as_array().cloned().unwrap_or_default();
    Ok(json!({"words": spread(&segs), "language": v.s("language"), "no_speech": if v.s("kind") == "speech" { 0.0 } else { 1.0 }, "audio_kind": v.s("kind"), "input_tokens": raw.input, "output_tokens": raw.output}))
}
/// Spreads a phrase's words over its duration, by length, when only phrase timing exists.
pub fn spread(segs: &[Value]) -> Vec<Value> {
    let mut out = vec![];
    for g in segs {
        let (a, b) = (g.f("start"), g.f("end"));
        let t = g.s("text");
        let ws: Vec<&str> = t.split_whitespace().collect();
        let total: f64 = ws.iter().map(|w| w.chars().count() as f64 + 1.0).sum();
        let mut at = a;
        for w in ws {
            let d = (b - a).max(0.05) * (w.chars().count() as f64 + 1.0) / total;
            out.push(json!({"w": w, "s": at, "e": at + d}));
            at += d;
        }
    }
    out
}

pub fn usage(eng: &Engine) -> Result<Value> {
    let m = month_start();
    Ok(json!({
        "month": eng.db.one("SELECT count(*) calls, coalesce(sum(input_tokens),0) input, coalesce(sum(output_tokens),0) output, coalesce(sum(audio_s),0) audio_s, coalesce(sum(cost),0) cost, sum(ok=1 AND cost IS NULL) unpriced, sum(ok=0) failed FROM usage WHERE ts>=?1", &[&m])?,
        "by_model": eng.db.all("SELECT provider_name, model, count(*) calls, sum(input_tokens) input, sum(output_tokens) output, sum(audio_s) audio_s, sum(cost) cost, sum(ok=0) failed FROM usage WHERE ts>=?1 GROUP BY provider_name, model ORDER BY calls DESC", &[&m])?,
        "by_task": eng.db.all("SELECT task, count(*) calls, sum(input_tokens+output_tokens) tokens, sum(cost) cost FROM usage WHERE ts>=?1 GROUP BY task ORDER BY calls DESC", &[&m])?,
        "daily": eng.db.all("SELECT date(ts/1000,'unixepoch','localtime') day, sum(input_tokens+output_tokens) tokens, sum(cost) cost, count(*) calls FROM usage WHERE ts>=?1 GROUP BY day ORDER BY day", &[&(now() - 30 * 86_400_000)])?,
    }))
}
pub fn set_price(eng: &Engine, p: &Value) -> Result<()> {
    let m = p.need("model", "A model")?;
    for k in ["input", "output", "minute"] { if p.of(k).map(|v| v < 0.0).unwrap_or(false) { return Err(Error::invalid("Prices can't be negative.")); } }
    eng.db.run("INSERT INTO prices(model,input,output,minute) VALUES(?1,?2,?3,?4) ON CONFLICT(model) DO UPDATE SET input=excluded.input,output=excluded.output,minute=excluded.minute", &[&m, &p.of("input"), &p.of("output"), &p.of("minute")])?;
    eng.changed(&["providers", "usage"]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parsing_and_validation() {
        assert!(parse_json("Sure!\n```json\n{\"a\":1}\n```").is_some());
        assert!(parse_json("[1]").is_none());
        let s = json!({"type":"object","required":["k"],"properties":{"k":{"type":"string","enum":["a","b"]}}});
        assert!(fits(&json!({"k":"a"}), &s).is_ok());
        assert!(fits(&json!({"k":"z"}), &s).is_err());
        assert!(fits(&json!({}), &s).is_err());
    }
    #[test]
    fn picks_usable_models() {
        let m: Vec<String> = ["gpt-5-mini", "whisper-1", "gpt-5", "text-embedding-3"].iter().map(|s| s.to_string()).collect();
        assert_eq!(pick_model("openai", &m).unwrap(), "gpt-5-mini");
    }
}

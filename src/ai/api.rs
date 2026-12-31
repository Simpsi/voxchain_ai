//! The Claude API: sending a request, reading the streamed answer, errors and cost.

use super::config::MODELS;
use super::job::{AiOutcome, AiRequest, Cancel};
use super::prompt::{build_body, build_user_message, TOOL_NAME};
use crate::model::ChainSpec;
use serde_json::{json, Value};
use std::io::BufRead;
use std::time::{Duration, Instant};

pub const API_URL: &str = "https://api.anthropic.com/v1/messages";
pub const API_VERSION: &str = "2026-10-21";
/// One whole request (all rounds) may take this long.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(600);

#[derive(Default, Debug)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cache_write: u64,
    pub cache_read: u64,
    pub searches: u32,
}

impl Usage {
    pub(super) fn add(&mut self, v: &Value) {
        let g = |k: &str| v.get(k).and_then(|x| x.as_u64()).unwrap_or(0);
        self.input += g("input_tokens");
        self.output += g("output_tokens");
        self.cache_write += g("cache_creation_input_tokens");
        self.cache_read += g("cache_read_input_tokens");
        self.searches += v
            .get("server_tool_use")
            .and_then(|s| s.get("web_search_requests"))
            .and_then(|x| x.as_u64())
            .unwrap_or(0) as u32;
    }

    pub fn cost(&self, model: &str) -> f64 {
        let (pin, pout) = MODELS
            .iter()
            .find(|m| m.0 == model)
            .map(|m| (m.2, m.3))
            .unwrap_or((2.0, 10.0));
        (self.input as f64 * pin
            + self.cache_write as f64 * pin * 1.25
            + self.cache_read as f64 * pin * 0.1
            + self.output as f64 * pout)
            / 1_000_000.0
            + self.searches as f64 * 0.01
    }
}

fn push_source(sources: &mut Vec<(String, String)>, v: &Value) {
    let url = v.get("url").and_then(|u| u.as_str()).unwrap_or("");
    if url.is_empty() || sources.iter().any(|(_, u)| u == url) {
        return;
    }
    let title = v.get("title").and_then(|t| t.as_str()).unwrap_or(url);
    sources.push((title.to_string(), url.to_string()));
}

/// Like [`parse_response`], plus the web sources (search results and citations).
pub fn parse_response_full(resp: &Value) -> Result<(Option<ChainSpec>, String, Vec<(String, String)>), String> {
    let content = resp
        .get("content")
        .and_then(|c| c.as_array())
        .ok_or("Antwort ohne Inhalt")?;
    let mut text = String::new();
    let mut spec = None;
    let mut sources = Vec::new();
    for block in content {
        match block.get("type").and_then(|t| t.as_str()) {
            Some("text") => {
                if let Some(t) = block.get("text").and_then(|t| t.as_str()) {
                    text.push_str(t);
                }
                if let Some(cits) = block.get("citations").and_then(|c| c.as_array()) {
                    for c in cits {
                        push_source(&mut sources, c);
                    }
                }
            }
            Some("web_search_tool_result") => {
                if let Some(results) = block.get("content").and_then(|c| c.as_array()) {
                    for r in results {
                        push_source(&mut sources, r);
                    }
                }
            }
            Some("tool_use") if block.get("name").and_then(|n| n.as_str()) == Some(TOOL_NAME) => {
                let input = block.get("input").cloned().unwrap_or(Value::Null);
                let s: ChainSpec = serde_json::from_value(input)
                    .map_err(|e| format!("Die KI-Antwort passte nicht zum Plugin-Format: {e}"))?;
                let mut s = s.sanitized();
                // REC is the user's recording mode, never part of a chain from Claude
                s.settings.tune.rec = false;
                spec = Some(s);
            }
            _ => {}
        }
    }
    Ok((spec, text.trim().to_string(), sources))
}

pub(super) fn friendly_http_error(status: u16, body: &str) -> String {
    let msg = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.get("error").and_then(|e| e.get("message")).and_then(|m| m.as_str()).map(|s| s.to_string()))
        .unwrap_or_else(|| body.chars().take(200).collect());
    let lower = format!("{msg} {body}").to_lowercase();
    match status {
        400 if lower.contains("credit balance") => {
            "Kein API-Guthaben – das Claude-Abo gilt nicht für die API. Guthaben in der Claude Console aufladen oder auf „Abo“ umschalten.".to_string()
        }
        401 => "API-Key ungültig. Prüfe ihn in den Einstellungen (⚙).".to_string(),
        403 => format!("Zugriff verweigert: {msg}"),
        404 => format!("Modell nicht gefunden: {msg}"),
        413 => "Anfrage zu groß.".to_string(),
        429 => "Rate-Limit erreicht – warte kurz und versuch's nochmal.".to_string(),
        500 | 502 | 503 | 504 | 529 => "Claude ist gerade überlastet – versuch es gleich nochmal.".to_string(),
        _ => format!("API-Fehler {status}: {msg}"),
    }
}

/// The API endpoint. Only test builds (feature `test-hooks`) may redirect it to a mock server:
/// in a release build an environment variable must never be able to send the key elsewhere.
pub(super) fn api_url() -> String {
    #[cfg(feature = "test-hooks")]
    {
        if let Ok(u) = std::env::var("VOXCHAIN_API_URL") {
            return u;
        }
    }
    API_URL.to_string()
}

const TIMEOUT_MSG: &str = "Claude braucht zu lange – nochmal versuchen.";

fn is_timeout(e: &ureq::Error) -> bool {
    match e {
        ureq::Error::Timeout(_) => true,
        ureq::Error::Io(io) => io.kind() == std::io::ErrorKind::TimedOut,
        _ => false,
    }
}

/// Puts a streamed answer (server-sent events) back together: the same JSON a request without
/// streaming returns. An error event inside the stream comes back as (HTTP status, error JSON).
pub(super) fn read_stream(mut r: impl BufRead) -> Result<Result<Value, (u16, String)>, std::io::Error> {
    let mut msg = Value::Null;
    let mut blocks: Vec<Value> = Vec::new();
    // tool inputs arrive as pieces of JSON text
    let mut inputs: Vec<String> = Vec::new();
    let mut data = String::new();
    let mut line = String::new();
    loop {
        line.clear();
        if r.read_line(&mut line)? == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        let l = line.trim_end_matches(['\n', '\r']);
        if let Some(d) = l.strip_prefix("data:") {
            data.push_str(d.strip_prefix(' ').unwrap_or(d));
            continue;
        }
        if !l.is_empty() || data.is_empty() {
            continue; // event names repeat the type in the data; comments
        }
        let ev: Value = serde_json::from_str(&std::mem::take(&mut data)).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let i = ev["index"].as_u64().unwrap_or(0) as usize;
        match ev["type"].as_str().unwrap_or("") {
            "message_start" => msg = ev["message"].clone(),
            "content_block_start" => {
                if i == blocks.len() {
                    blocks.push(ev["content_block"].clone());
                    inputs.push(String::new());
                }
            }
            "content_block_delta" => {
                let (Some(b), Some(input)) = (blocks.get_mut(i), inputs.get_mut(i)) else { continue };
                let d = &ev["delta"];
                let mut append = |field: &str| {
                    let mut s = b[field].as_str().unwrap_or("").to_string();
                    s.push_str(d[field].as_str().unwrap_or(""));
                    b[field] = Value::String(s);
                };
                match d["type"].as_str().unwrap_or("") {
                    "text_delta" => append("text"),
                    "thinking_delta" => append("thinking"),
                    "signature_delta" => append("signature"),
                    "input_json_delta" => input.push_str(d["partial_json"].as_str().unwrap_or("")),
                    "citations_delta" => match b["citations"].as_array_mut() {
                        Some(c) => c.push(d["citation"].clone()),
                        None => b["citations"] = json!([d["citation"]]),
                    },
                    _ => {}
                }
            }
            "content_block_stop" => {
                if let (Some(b), Some(input)) = (blocks.get_mut(i), inputs.get(i)) {
                    // cut off by max_tokens: the input stays empty, the stop reason tells why
                    if let Ok(v) = serde_json::from_str::<Value>(input) {
                        b["input"] = v;
                    }
                }
            }
            "message_delta" => {
                for (k, v) in ev["delta"].as_object().into_iter().flatten() {
                    msg[k] = v.clone();
                }
                // the counts are totals, not increments
                for (k, v) in ev["usage"].as_object().into_iter().flatten() {
                    msg["usage"][k] = v.clone();
                }
            }
            "message_stop" => {
                msg["content"] = Value::Array(blocks);
                return Ok(Ok(msg));
            }
            "error" => {
                let status = match ev["error"]["type"].as_str().unwrap_or("") {
                    "invalid_request_error" => 400,
                    "authentication_error" => 401,
                    "permission_error" => 403,
                    "rate_limit_error" => 429,
                    "timeout_error" => 504,
                    "overloaded_error" => 529,
                    _ => 500,
                };
                return Ok(Err((status, ev.to_string())));
            }
            _ => {} // ping, and whatever the API adds later
        }
    }
}

/// One API call: (HTTP status, JSON text). A streamed answer comes back as one message.
fn post(agent: &ureq::Agent, url: &str, key: &str, body: &Value) -> Result<(u16, String), String> {
    let resp = agent
        .post(url)
        .header("x-api-key", key)
        .header("anthropic-version", API_VERSION)
        .header("content-type", "application/json")
        // compressed events would wait in the decoder
        .header("accept-encoding", "identity")
        .send_json(body)
        .map_err(|e| if is_timeout(&e) { TIMEOUT_MSG.to_string() } else { format!("Keine Verbindung zu Claude: {e}") })?;
    let status = resp.status().as_u16();
    let streamed = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).is_some_and(|t| t.contains("event-stream"));
    if status == 200 && streamed {
        let reader = resp.into_body().into_with_config().limit(20 * 1024 * 1024).reader();
        return match read_stream(std::io::BufReader::new(reader)) {
            Ok(Ok(msg)) => Ok((200, msg.to_string())),
            Ok(Err(e)) => Ok(e),
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Err("Verbindung zu Claude unterbrochen – nochmal versuchen.".into()),
            Err(e) => {
                let e = ureq::Error::from(e);
                Err(if is_timeout(&e) { TIMEOUT_MSG.to_string() } else { format!("Antwort konnte nicht gelesen werden: {e}") })
            }
        };
    }
    let text = resp
        .into_body()
        .with_config()
        .limit(20 * 1024 * 1024)
        .read_to_string()
        .map_err(|e| if is_timeout(&e) { TIMEOUT_MSG.to_string() } else { format!("Antwort konnte nicht gelesen werden: {e}") })?;
    Ok((status, text))
}

/// Adds the content of a `pause_turn` response to the conversation: appended to the paused
/// assistant message if there is one, else as a new assistant message.
pub(super) fn continue_paused_turn(messages: &mut Vec<Value>, content: Vec<Value>) {
    if let Some(last) = messages.last_mut().filter(|m| m["role"] == "assistant") {
        if let Some(arr) = last["content"].as_array_mut() {
            arr.extend(content);
            return;
        }
    }
    messages.push(json!({ "role": "assistant", "content": content }));
}

pub fn run_request(req: &AiRequest, cancel: &Cancel) -> Result<AiOutcome, String> {
    run_request_at(req, cancel, &api_url())
}

pub(super) const CANCELLED: &str = "Abgebrochen";

pub(super) fn run_request_at(req: &AiRequest, cancel: &Cancel, url: &str) -> Result<AiOutcome, String> {
    let t0 = Instant::now();
    let key = req.config.api_key.trim().to_string();
    if key.is_empty() {
        return Err("Kein API-Key hinterlegt. Öffne die Einstellungen (⚙) und füge deinen Anthropic-API-Key ein.".into());
    }
    // Prefer the operating system's certificate store (works with antivirus HTTPS scanning and
    // company proxies); fall back to the bundled Mozilla roots if that fails.
    let make_agent = |platform: bool| -> ureq::Agent {
        let roots = if platform { ureq::tls::RootCerts::PlatformVerifier } else { ureq::tls::RootCerts::WebPki };
        ureq::Agent::config_builder()
            .timeout_global(Some(REQUEST_TIMEOUT))
            .http_status_as_error(false)
            .tls_config(ureq::tls::TlsConfig::builder().root_certs(roots).build())
            .build()
            .into()
    };
    let mut agent = make_agent(true);
    cancel.attach(&agent);
    let mut tried_fallback = false;

    let mut web_search = req.config.web_search;
    let first_user = json!({ "role": "user", "content": build_user_message(req) });
    let mut messages = vec![first_user.clone()];
    let mut usage = Usage::default();
    let mut text_acc = String::new();
    let mut sources: Vec<(String, String)> = Vec::new();

    for _round in 0..5 {
        let body = build_body(req, web_search, &messages);
        if cancel.is_cancelled() {
            return Err(CANCELLED.into());
        }
        let (status, text) = match post(&agent, url, &key, &body) {
            Ok(r) => r,
            Err(_) if cancel.is_cancelled() => return Err(CANCELLED.into()),
            Err(e) if !tried_fallback && e.to_lowercase().contains("certificate") => {
                tried_fallback = true;
                agent = make_agent(false);
                cancel.attach(&agent);
                post(&agent, url, &key, &body)?
            }
            Err(e) => return Err(e),
        };
        let lower = text.to_lowercase();
        if status == 400 && web_search && (lower.contains("web search") || lower.contains("web_search")) {
            // web search disabled for this organisation -> retry without it
            web_search = false;
            messages = vec![first_user.clone()];
            continue;
        }
        if status != 200 {
            return Err(friendly_http_error(status, &text));
        }
        let v: Value = serde_json::from_str(&text).map_err(|e| format!("Ungültige Antwort: {e}"))?;
        if let Some(u) = v.get("usage") {
            usage.add(u);
        }
        let stop = v.get("stop_reason").and_then(|s| s.as_str()).unwrap_or("");
        if stop == "max_tokens" {
            // checked first: a cut-off tool call would otherwise show up as a format error
            return Err("Die Antwort wurde abgeschnitten (zu lang) – bitte nochmal versuchen, ggf. mit weniger Aufwand.".into());
        }
        let (spec, t, src) = parse_response_full(&v)?;
        for s in src {
            if !sources.iter().any(|(_, u)| *u == s.1) {
                sources.push(s);
            }
        }
        if !t.is_empty() {
            if !text_acc.is_empty() {
                text_acc.push('\n');
            }
            text_acc.push_str(&t);
        }
        if spec.is_some() {
            return Ok(AiOutcome {
                spec,
                text: text_acc,
                sources,
                cost_usd: usage.cost(&req.config.model),
                searches: usage.searches,
                seconds: t0.elapsed().as_secs_f32(),
            });
        }
        match stop {
            "pause_turn" => {
                // long-running server tool turn: send the paused assistant turn back so Claude
                // continues it; a continuation only returns the new blocks, so they are appended
                let content = v.get("content").and_then(|c| c.as_array()).cloned().unwrap_or_default();
                continue_paused_turn(&mut messages, content);
                continue;
            }
            "schema_enforcement_failed" => return Err("Claudes Antwort war unbrauchbar – nochmal versuchen.".into()),
            "refusal" => {
                return Err(if text_acc.is_empty() { "Claude hat die Anfrage abgelehnt.".into() } else { text_acc });
            }
            _ => {
                // the model answered in text only (question back / unrelated request)
                return Ok(AiOutcome {
                    spec: None,
                    text: if text_acc.is_empty() { "Keine Chain erhalten – formulier deinen Wunsch etwas genauer.".into() } else { text_acc },
                    sources,
                    cost_usd: usage.cost(&req.config.model),
                    searches: usage.searches,
                    seconds: t0.elapsed().as_secs_f32(),
                });
            }
        }
    }
    Err("Zu viele Runden ohne Ergebnis – bitte nochmal versuchen.".into())
}

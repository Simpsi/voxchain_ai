use super::api::{api_url, continue_paused_turn, friendly_http_error, parse_response_full, read_stream, run_request, run_request_at, Usage, API_URL, CANCELLED};
use super::config::{current_model, sane_zoom, AiMode, Config, MicProfile, VoiceProfile};
use super::job::{AiRequest, Cancel};
use super::paste::{loose_number, parse_analog, parse_delay_mode, parse_fx, parse_fx_rate, parse_key, parse_pasted, parse_pasted_chain, parse_sat, parse_scale, parse_slope, parse_sync};
use super::prompt::{build_app_prompt, build_body, build_user_message, describe_analysis, tool_schema, APP_RULES, BEAT_FIT_PROMPT, SYSTEM_PROMPT, TOOL_NAME};
use crate::dsp::analyzer::AnalysisResult;
use crate::mic::MicCurve;
use crate::model::{AnalogType, ChainSpec, DelayMode, DelaySync, ExternalStep, FxRate, FxType, Key, Replaces, SatType, Scale, Settings, Slope, Slot, MAX_EXTERNAL};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Extracts the chain (if the tool was called) and any text from a Messages API response.
fn parse_response(resp: &Value) -> Result<(Option<ChainSpec>, String), String> {
    let (spec, text, _) = parse_response_full(resp)?;
    Ok((spec, text))
}

use super::*;

fn walk_check(v: &Value, path: &str) {
    if v.get("type").and_then(|t| t.as_str()) == Some("object") {
        assert_eq!(v.get("additionalProperties"), Some(&Value::Bool(false)), "{path}: additionalProperties");
        let props = v.get("properties").and_then(|p| p.as_object()).expect("properties");
        let req: Vec<&str> = v.get("required").and_then(|r| r.as_array()).unwrap().iter().map(|x| x.as_str().unwrap()).collect();
        for (k, sub) in props {
            assert!(req.contains(&k.as_str()), "{path}.{k} not required");
            walk_check(sub, &format!("{path}.{k}"));
        }
    }
    if let Some(items) = v.get("items") {
        walk_check(items, &format!("{path}[]"));
    }
    for bad in ["minimum", "maximum", "minLength", "maxLength", "minItems", "maxItems", "oneOf", "anyOf"] {
        assert!(v.get(bad).is_none(), "{path}: unsupported keyword {bad}");
    }
}

#[test]
fn schema_is_strict_compatible() {
    walk_check(&tool_schema(), "root");
}

#[test]
fn schema_matches_chainspec() {
    // A default chain serialised must validate structurally against the schema keys.
    let spec = ChainSpec { name: "x".into(), explanation: "y".into(), settings: Settings::default(), ..Default::default() };
    let v = serde_json::to_value(&spec).unwrap();
    let schema = tool_schema();
    fn same_keys(v: &Value, s: &Value, path: &str) {
        if let (Some(vo), Some(props)) = (v.as_object(), s.get("properties").and_then(|p| p.as_object())) {
            let mut a: Vec<_> = vo.keys().cloned().collect();
            let mut b: Vec<_> = props.keys().cloned().collect();
            a.sort();
            b.sort();
            assert_eq!(a, b, "key mismatch at {path}");
            for (k, sub) in props {
                same_keys(&vo[k], sub, &format!("{path}.{k}"));
            }
        }
        if let (Some(sv), Some(en)) = (v.as_str(), s.get("enum").and_then(|e| e.as_array())) {
            assert!(en.iter().any(|e| e.as_str() == Some(sv)), "{path}: {sv} not in enum");
        }
    }
    same_keys(&v, &schema, "root");
}

#[test]
fn parses_tool_use_response() {
    let mut settings = Settings::default();
    settings.tune.enabled = true;
    settings.tune.retune_ms = 0.0;
    settings.reverb.mix_pct = 250.0; // out of range -> clamped
    let mut input = serde_json::to_value(ChainSpec {
        name: "Dream Lead".into(),
        explanation: "Erklärung".into(),
        settings,
        ..Default::default()
    })
    .unwrap();
    input["tune"]["scale"] = json!("Minor"); // capitalisation drift
    let resp = json!({
        "id": "msg_1", "type": "message", "role": "assistant",
        "content": [
            {"type": "thinking", "thinking": "...", "signature": "abc"},
            {"type": "text", "text": "Klar, hier ist deine Chain."},
            {"type": "tool_use", "id": "toolu_1", "name": TOOL_NAME, "input": input}
        ],
        "stop_reason": "tool_use",
        "usage": {"input_tokens": 1200, "output_tokens": 900, "cache_read_input_tokens": 4000}
    });
    let (spec, text) = parse_response(&resp).unwrap();
    let spec = spec.unwrap();
    assert_eq!(spec.name, "Dream Lead");
    assert_eq!(spec.settings.tune.scale, Scale::Minor);
    assert_eq!(spec.settings.reverb.mix_pct, 100.0);
    assert_eq!(text, "Klar, hier ist deine Chain.");
    let mut u = Usage::default();
    u.add(&resp["usage"]);
    let c = u.cost("claude-sonnet-5-6");
    assert!(c > 0.0 && c < 0.05, "{c}");
}

/// Real network check against api.anthropic.com with a deliberately invalid key:
/// verifies TLS, headers and the 401 error path. Run with `--ignored`.
#[test]
#[ignore]
fn live_invalid_key_is_reported() {
    let req = AiRequest {
        prompt: "test".into(),
        current: ChainSpec::default(),
        tempo: 120.0,
        sample_rate: 48000.0,
        analysis: None,
        history: vec![],
        config: Config { api_key: "sk-ant-api03-invalid-key-for-connectivity-test".into(), ..Default::default() },
        slot_plugins: vec![],
        vst3_names: vec![],
        voice_profile: None,
    };
    let err = run_request(&req, &Cancel::default()).unwrap_err();
    eprintln!("error message: {err}");
    assert!(err.contains("API-Key ungültig"), "{err}");
}

/// A one-request HTTP server: answers with `head`, then hands the socket to `then`.
fn mock_api(then: impl FnOnce(std::net::TcpStream) + Send + 'static) -> (String, std::thread::JoinHandle<()>) {
    use std::io::{Read, Write};
    let srv = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1/messages", srv.local_addr().unwrap());
    let h = std::thread::spawn(move || {
        let (mut s, _) = srv.accept().unwrap();
        let mut req = Vec::new();
        let mut buf = [0u8; 4096];
        // headers and the whole JSON body
        loop {
            let n = s.read(&mut buf).unwrap();
            req.extend_from_slice(&buf[..n]);
            let t = String::from_utf8_lossy(&req).to_ascii_lowercase();
            if let Some((head, _)) = t.split_once("\r\n\r\n") {
                let len: usize = head.split("content-length:").nth(1).map(|l| l.lines().next().unwrap().trim().parse().unwrap()).unwrap_or(0);
                if req.len() >= head.len() + 4 + len || (len == 0 && t.ends_with("0\r\n\r\n")) {
                    break;
                }
            }
            assert!(n > 0, "request ended early");
        }
        let body: String = String::from_utf8_lossy(&req).split_whitespace().collect();
        assert!(body.contains("\"stream\":true"), "{}", body.chars().take(600).collect::<String>());
        s.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream; charset=utf-8\r\nconnection: close\r\n\r\n").unwrap();
        then(s);
    });
    (url, h)
}

fn key_request() -> AiRequest {
    AiRequest { prompt: "mehr hall".into(), config: Config { api_key: "sk-ant-test".into(), web_search: false, ..Default::default() }, ..Default::default() }
}

#[test]
fn a_streamed_answer_becomes_a_chain() {
    use std::io::Write;
    let mut s = Settings::default();
    s.reverb.enabled = true;
    s.reverb.mix_pct = 31.0;
    let input = serde_json::to_string(&ChainSpec { name: "Hallig".into(), explanation: "Mehr Hall.".into(), settings: s, ..Default::default() }).unwrap();
    let mut ev: Vec<Value> = vec![
        json!({"type": "message_start", "message": {"id": "m", "type": "message", "role": "assistant", "content": [], "stop_reason": null,
            "usage": {"input_tokens": 1000, "output_tokens": 1, "cache_read_input_tokens": 500}}}),
        json!({"type": "content_block_start", "index": 0, "content_block": {"type": "thinking", "thinking": "", "signature": ""}}),
        json!({"type": "ping"}),
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "signature_delta", "signature": "abc"}}),
        json!({"type": "content_block_stop", "index": 0}),
        json!({"type": "content_block_start", "index": 1, "content_block": {"type": "text", "text": ""}}),
        json!({"type": "content_block_delta", "index": 1, "delta": {"type": "text_delta", "text": "Klar, "}}),
        json!({"type": "content_block_delta", "index": 1, "delta": {"type": "text_delta", "text": "größerer Raum."}}),
        json!({"type": "content_block_delta", "index": 1, "delta": {"type": "citations_delta", "citation": {"url": "https://a.b", "title": "A"}}}),
        json!({"type": "content_block_stop", "index": 1}),
        json!({"type": "content_block_start", "index": 2, "content_block": {"type": "tool_use", "id": "t", "name": TOOL_NAME, "input": {}}}),
    ];
    // cut at arbitrary places, like the API does
    let chars: Vec<char> = input.chars().collect();
    for part in chars.chunks(37) {
        ev.push(json!({"type": "content_block_delta", "index": 2, "delta": {"type": "input_json_delta", "partial_json": part.iter().collect::<String>()}}));
    }
    ev.push(json!({"type": "content_block_stop", "index": 2}));
    ev.push(json!({"type": "message_delta", "delta": {"stop_reason": "tool_use"}, "usage": {"output_tokens": 900}}));
    ev.push(json!({"type": "message_stop"}));
    let (url, h) = mock_api(move |mut s| {
        for e in &ev {
            write!(s, "event: {}\r\ndata: {e}\r\n\r\n", e["type"].as_str().unwrap()).unwrap();
        }
    });
    let out = run_request_at(&key_request(), &Cancel::default(), &url).unwrap();
    h.join().unwrap();
    let spec = out.spec.unwrap();
    assert_eq!((spec.name.as_str(), spec.settings.reverb.mix_pct), ("Hallig", 31.0));
    assert_eq!(out.text, "Klar, größerer Raum.");
    assert_eq!(out.sources, [("A".to_string(), "https://a.b".to_string())]);
    // totals: 1000 in, 500 cached, 900 out (not 901)
    assert!((out.cost_usd - (1000.0 * 2.0 + 500.0 * 0.2 + 900.0 * 10.0) / 1e6).abs() < 1e-9, "{}", out.cost_usd);
}

#[test]
fn stream_errors_and_cut_offs_are_reported() {
    let sse = |evs: &[Value]| evs.iter().map(|e| format!("event: x\ndata: {e}\n\n")).collect::<String>();
    let err = sse(&[json!({"type": "error", "error": {"type": "overloaded_error", "message": "Overloaded"}})]);
    let (status, text) = read_stream(err.as_bytes()).unwrap().unwrap_err();
    assert_eq!(status, 529);
    assert!(friendly_http_error(status, &text).contains("überlastet"));
    let cut = sse(&[json!({"type": "message_start", "message": {"usage": {}}})]);
    assert_eq!(read_stream(cut.as_bytes()).unwrap_err().kind(), std::io::ErrorKind::UnexpectedEof);
    // max_tokens in the middle of the tool call: the stop reason survives
    let half = sse(&[
        json!({"type": "message_start", "message": {"usage": {}}}),
        json!({"type": "content_block_start", "index": 0, "content_block": {"type": "tool_use", "name": TOOL_NAME, "input": {}}}),
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "input_json_delta", "partial_json": "{\"name\": \"Ha"}}),
        json!({"type": "content_block_stop", "index": 0}),
        json!({"type": "message_delta", "delta": {"stop_reason": "max_tokens"}, "usage": {"output_tokens": 32000}}),
        json!({"type": "message_stop"}),
    ]);
    assert_eq!(read_stream(half.as_bytes()).unwrap().unwrap()["stop_reason"], "max_tokens");
}

#[test]
fn cancelling_closes_the_connection() {
    use std::io::{Read, Write};
    let (tx, rx) = std::sync::mpsc::channel();
    let (url, h) = mock_api(move |mut s| {
        write!(s, "event: ping\ndata: {{\"type\": \"ping\"}}\n\n").unwrap();
        tx.send(()).unwrap();
        // Claude "thinks" silently; the read ends when the plugin hangs up
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let gone = match s.read(&mut [0u8; 16]) {
            Ok(n) => n == 0,
            Err(e) => e.kind() == std::io::ErrorKind::ConnectionReset,
        };
        assert!(gone, "the connection stayed open");
    });
    let cancel = Arc::new(Cancel::default());
    let c = cancel.clone();
    let job = std::thread::spawn(move || run_request_at(&key_request(), &c, &url));
    rx.recv_timeout(Duration::from_secs(10)).unwrap();
    std::thread::sleep(Duration::from_millis(50));
    let t0 = Instant::now();
    cancel.cancel();
    assert_eq!(job.join().unwrap().unwrap_err(), CANCELLED);
    h.join().unwrap();
    assert!(t0.elapsed() < Duration::from_secs(2), "{:?}", t0.elapsed());
    // cancelled before it started: nothing is sent at all
    assert_eq!(run_request_at(&key_request(), &cancel, "http://127.0.0.1:9/").unwrap_err(), CANCELLED);
}

#[test]
fn app_prompt_contains_everything() {
    let req = AiRequest {
        prompt: "bau mir eine lucy bedroque chain".into(),
        current: ChainSpec::default(),
        tempo: 140.0,
        sample_rate: 48000.0,
        analysis: None,
        history: vec![],
        config: Config::default(),
        slot_plugins: vec![],
        vst3_names: vec![],
        voice_profile: None,
    };
    let p = build_app_prompt(&req);
    assert!(p.contains("lucy bedroque") && p.contains("140.0 BPM") && p.contains("\"reverb\""));
    // 1.4: about 12.4 kB, the chain has three more modules (level, stack, new fields)
    assert!(p.len() < 15000, "prompt too long: {}", p.len());
}

#[test]
fn pasted_chain_full_partial_and_messy() {
    let cur = Settings::default();
    // full answer inside a code block with surrounding text
    let mut s = Settings::default();
    s.reverb.enabled = true;
    s.reverb.mix_pct = 33.0;
    s.tune.enabled = true;
    let js = serde_json::to_string_pretty(&ChainSpec { name: "Dream".into(), explanation: "Hi".into(), settings: s, ..Default::default() }).unwrap();
    let answer = format!("Hier ist deine Chain:\n\n```json\n{js}\n```\n\nViel Spaß!");
    let spec = parse_pasted_chain(&answer, &cur).unwrap();
    assert_eq!(spec.name, "Dream");
    assert!(spec.settings.reverb.enabled && spec.settings.tune.enabled);
    assert_eq!(spec.settings.reverb.mix_pct, 33.0);
    // partial answer, string numbers, capitalised enum, no code fence
    let partial = r#"{"name": "Mehr Hall", "reverb": {"enabled": true, "mix_pct": "28", "decay_s": "3,5"}, "tune": {"scale": "Minor"}}"#;
    let spec = parse_pasted_chain(partial, &cur).unwrap();
    assert_eq!(spec.settings.reverb.mix_pct, 28.0);
    assert_eq!(spec.settings.reverb.decay_s, 3.5);
    assert_eq!(spec.settings.tune.scale, Scale::Minor);
    assert_eq!(spec.settings.eq, cur.eq); // untouched modules keep their values
    // garbage
    assert!(parse_pasted_chain("hallo welt", &cur).is_err());
    assert!(parse_pasted_chain("{\"foo\": 1}", &cur).is_err());
}

#[test]
fn voice_profile_basics() {
    let mut a = AnalysisResult {
        active_seconds: 20.0,
        active_rms_db: -21.0,
        noise_floor_db: -60.0,
        bands_db: vec![-6.0, -5.0, -7.0, -14.0, -22.0, -31.0],
        note_low: Some(50.0),
        note_median: Some(57.0),
        note_high: Some(64.0),
        vocal_present: true,
        ..Default::default()
    };
    a.beat = Some(Default::default());
    let v = VoiceProfile::from_analysis(&a).unwrap();
    assert!(v.analysis.beat.is_none() && v.analysis.fit.is_none(), "song data must not be stored");
    assert_eq!(v.range().as_deref(), Some("D3–E4"));
    let at = |t| VoiceProfile { saved_at: t, analysis: a.clone() }.date();
    assert_eq!(at(1_795_780_800), "27.11.2026");
    assert_eq!(at(951_782_400), "29.02.2000");
    assert_eq!(at(946_684_740), "31.12.1999");
    a.vocal_present = false;
    assert!(VoiceProfile::from_analysis(&a).is_none());
}

#[test]
fn voice_profile_reaches_both_prompts() {
    let a = AnalysisResult {
        active_rms_db: -21.0,
        noise_floor_db: -60.0,
        bands_db: vec![-6.0, -5.0, -7.0, -14.0, -22.0, -31.0],
        note_low: Some(50.0),
        note_median: Some(57.0),
        note_high: Some(64.0),
        vocal_present: true,
        ..Default::default()
    };
    let mut req = AiRequest {
        prompt: "mach mir eine chain".into(),
        current: ChainSpec::default(),
        tempo: 140.0,
        sample_rate: 48000.0,
        analysis: None,
        history: vec![],
        config: Config::default(),
        slot_plugins: vec![],
        vst3_names: vec![],
        voice_profile: Some(a),
    };
    let m = build_user_message(&req);
    assert!(m.contains("<voice_profile>") && m.contains("Sung range: D3 to E4") && m.contains("39 dB below"));
    assert!(SYSTEM_PROMPT.contains("VOICE PROFILE:"));
    let app = build_app_prompt(&req);
    assert!(app.contains("Mein Stimmprofil") && app.contains("D3 to E4"));
    req.voice_profile = None;
    assert!(!build_user_message(&req).contains("<voice_profile>"));
}

#[test]
fn mic_profile_survives_the_file_and_starts_switched_on() {
    let p = std::env::temp_dir().join(format!("voxchain-mic-{}.json", std::process::id()));
    let curve = MicCurve { on: false, gain_db: 7.0, eq_db: [0.0, -3.0, 0.0, 0.0, 0.0, 2.0], ..Default::default() };
    let c = Config { mic_profile: Some(MicProfile::new(curve)), ..Default::default() };
    c.save_to(&p).unwrap();
    assert_eq!(Config::load_from(&p).mic_profile, c.mic_profile);
    assert_eq!(Config::load_mic_from(&p), MicCurve { on: true, ..curve });
    for text in ["{}", "kaputt", r#"{"mic_profile":null}"#, r#"{"mic_profile":7}"#] {
        std::fs::write(&p, text).unwrap();
        assert_eq!(Config::load_mic_from(&p), MicCurve::default(), "{text}");
    }
    let _ = std::fs::remove_file(&p);
    assert_eq!(Config::load_mic_from(&p), MicCurve::default());
}

#[test]
fn ui_zoom_is_snapped() {
    assert_eq!(sane_zoom(1.0), 1.0);
    assert_eq!(sane_zoom(1.27), 1.3);
    assert_eq!(sane_zoom(0.1), 0.7);
    assert_eq!(sane_zoom(9.0), 1.5);
    assert_eq!(sane_zoom(f32::NAN), 1.0);
    let c: Config = serde_json::from_str("{\"mode\": \"app\"}").unwrap();
    assert_eq!(c.ui_zoom, 1.0, "old configs get 100 %");
    assert!(c.voice_profile.is_none());
}

#[test]
fn request_body_shape() {
    let req = AiRequest {
        prompt: "bau mir eine lucy bedroque vocal chain".into(),
        current: ChainSpec::default(),
        tempo: 142.0,
        sample_rate: 48000.0,
        analysis: None,
        history: vec![("vorher".into(), "Alt".into())],
        config: Config { api_key: "sk-ant-test".into(), ..Default::default() },
        slot_plugins: vec![],
        vst3_names: vec![],
        voice_profile: None,
    };
    let body = build_body(&req, true, &[json!({"role": "user", "content": build_user_message(&req)})]);
    assert_eq!(body["model"], "claude-sonnet-5-6");
    // a saved choice moves to the same family's current model
    assert_eq!(current_model("claude-opus-5-5"), "claude-opus-5-6");
    assert_eq!(current_model("claude-sonnet-5-5"), "claude-sonnet-5-6");
    assert_eq!(current_model("claude-haiku-5-5"), "claude-haiku-5-5");
    assert_eq!(current_model("gpt"), "claude-sonnet-5-6");
    assert_eq!(body["tools"][0]["type"], "web_search_20250305");
    assert_eq!(body["tools"][1]["name"], TOOL_NAME);
    assert_eq!(body["tools"][1]["strict"], true);
    assert_eq!(body["tool_choice"]["type"], "auto");
    assert!(body.get("temperature").is_none());
    let msg = body["messages"][0]["content"].as_str().unwrap();
    assert!(msg.contains("142.0 BPM") && msg.contains("lucy bedroque") && msg.contains("<current_chain>"));
    // print for manual inspection
    let schema_len = serde_json::to_string(&body["tools"]).unwrap().len();
    eprintln!("tools json size: {schema_len} bytes, system prompt {} chars", SYSTEM_PROMPT.len());
}

#[test]
fn own_plugins_reach_both_prompts_only_when_enabled() {
    let config = Config { my_plugins: vec!["Auto-Tune Pro".into(), "Fruity Limiter".into()], ..Default::default() };
    let mut req = AiRequest {
        prompt: "mach mir eine che chain mit meinem autotune".into(),
        current: ChainSpec::default(),
        tempo: 150.0,
        sample_rate: 48000.0,
        analysis: None,
        history: vec![],
        config,
        slot_plugins: vec![],
        vst3_names: vec![],
        voice_profile: None,
    };
    assert!(build_user_message(&req).contains("<own_plugins>\nAuto-Tune Pro; Fruity Limiter\n</own_plugins>"));
    req.vst3_names = vec!["AutoTune Pro".into()];
    req.slot_plugins = vec!["Slot 1 (pre): Auto-Tune Pro".into()];
    let m = build_user_message(&req);
    assert!(m.contains("Auto-Tune Pro [VST3]; Fruity Limiter"));
    assert!(m.contains("<slot_plugins>\nSlot 1 (pre): Auto-Tune Pro\n</slot_plugins>"));
    assert!(build_app_prompt(&req).contains("Schon in VoxChain-Slots geladen: Slot 1 (pre): Auto-Tune Pro"));
    req.vst3_names.clear();
    req.slot_plugins.clear();
    assert!(build_app_prompt(&req).contains("Meine Plugins (in FL installiert): Auto-Tune Pro; Fruity Limiter"));
    req.config.use_my_plugins = false;
    assert!(!build_user_message(&req).contains("<own_plugins>"));
    assert!(!build_app_prompt(&req).contains("in FL installiert"));
}

#[test]
fn external_plugins_from_api_and_pasted_answers() {
    // API: strict tool input with one step and a capitalised enum
    let mut input = serde_json::to_value(ChainSpec { name: "Rage".into(), explanation: "x".into(), ..Default::default() }).unwrap();
    input["external_plugins"] = json!([
        {"plugin": "Auto-Tune Pro", "slot": "Before", "replaces": "tune", "settings": "Retune Speed 0"},
    ]);
    let resp = json!({"content": [{"type": "tool_use", "name": TOOL_NAME, "input": input}]});
    let (spec, _) = parse_response(&resp).unwrap();
    let spec = spec.unwrap();
    assert_eq!(spec.external_plugins.len(), 1);
    assert_eq!(spec.external_plugins[0].slot, Slot::Before);
    assert_eq!(spec.external_plugins[0].replaces, Replaces::Tune);

    // pasted: German slot words, settings as an object, too many entries
    let pasted = r#"{"name": "Mit Plugins", "tune": {"enabled": false},
        "external_plugins": [
          {"plugin": "Auto-Tune Pro", "slot": "vor", "replaces": "Tune", "settings": {"Key": "A minor", "Retune Speed": 0}},
          {"plugin": "Valhalla VintageVerb", "slot": "danach", "replaces": "reverb", "settings": "Concert Hall, Mix 15 %"},
          {"plugin": "  ", "slot": "after"},
          {"plugin": "C", "slot": "after"}, {"plugin": "D", "slot": "after"}, {"plugin": "E", "slot": "after"}
        ]}"#;
    let spec = parse_pasted_chain(pasted, &Settings::default()).unwrap();
    assert!(!spec.settings.tune.enabled);
    assert_eq!(spec.external_plugins.len(), MAX_EXTERNAL);
    assert_eq!(spec.external_plugins[0].slot, Slot::Before);
    assert_eq!(spec.external_plugins[0].settings, "Key: A minor, Retune Speed: 0");
    assert_eq!(spec.external_plugins[1].slot, Slot::After);
    assert_eq!(spec.external_plugins[1].replaces, Replaces::Reverb);
    let p2 = r#"{"external_plugins": [{"plugin": "Soothe2", "slot": "mid", "replaces": "deesser", "settings": "Depth 4"}]}"#;
    let spec = parse_pasted_chain(p2, &Settings::default()).unwrap();
    assert_eq!(spec.external_plugins[0].slot, Slot::Mid);
    assert!(spec.external_plugins[0].slot.is_internal());
    assert!(names_match("ValhallaVintageVerb", "Valhalla VintageVerb"));
    assert!(!names_match("Pro-Q 3", "Pro-C 2"));
}

#[test]
fn pasted_spelling_drift_is_coerced_or_skipped() {
    let mut cur = Settings::default();
    cur.delay.time_ms = 333.0;
    let pasted = "```json\n{\"name\": \"Drift\", \"tune\": {\"enabled\": 1, \"key\": \"Bb\", \"scale\": \"natural minor\", \"retune_ms\": \"\u{2212}3 ms\"},
        \"eq\": {\"hpf_slope\": \"24\", \"hpf_hz\": \"120 Hz\", \"mid_hz\": \"2.5 kHz\", \"mud_db\": \"-3 dB\", \"color\": 5},
        \"saturation\": {\"mode\": \"tube\", \"drive_db\": \"−6\"},
        \"delay\": {\"sync\": \"1/8 dotted\", \"time_ms\": null, \"pingpong\": \"aus\"},
        \"reverb\": {\"predelay_ms\": \"0,03 s\", \"decay_s\": \"2500 ms\", \"mix_pct\": \"viel\"},
        \"comp1\": {\"ratio\": \"4:1\"}, \"doubler\": false, \"tempo\": 140}\n```";
    let p = parse_pasted(pasted, &ChainSpec { settings: cur, ..Default::default() }).unwrap();
    let s = p.spec.settings;
    assert!(s.tune.enabled);
    assert_eq!((s.tune.key, s.tune.scale), (Key::As, Scale::Minor));
    assert_eq!(s.tune.retune_ms, 0.0, "-3 ms clamps to 0");
    assert_eq!(s.eq.hpf_slope, Slope::Db24);
    assert_eq!((s.eq.hpf_hz, s.eq.mid_hz, s.eq.mud_db), (120.0, 2500.0, -3.0));
    assert_eq!((s.saturation.mode, s.saturation.drive_db), (SatType::Warm, 0.0), "-6 dB drive clamps to 0");
    assert_eq!(s.delay.sync, DelaySync::EighthDotted);
    assert_eq!(s.delay.time_ms, 333.0, "null keeps the current value");
    assert!(!s.delay.pingpong);
    assert_eq!((s.reverb.predelay_ms, s.reverb.decay_s), (30.0, 2.5));
    assert_eq!(s.reverb.mix_pct, cur.reverb.mix_pct);
    assert_eq!(s.comp1.ratio, 4.0);
    assert!(!s.doubler.enabled);
    assert_eq!(p.ignored, vec!["eq.color", "reverb.mix_pct", "tempo"]);
    assert_eq!(p.ignored_note().unwrap(), "3 Werte ignoriert: eq.color, reverb.mix_pct, tempo");

    // more spellings
    for (k, want) in [("F# minor", Key::Fs), ("Ebm", Key::Ds), ("fis-moll", Key::Fs), ("H", Key::B), ("Db", Key::Cs), ("g♯", Key::Gs), ("A flat", Key::Gs)] {
        assert_eq!(parse_key(k), Some(want), "{k}");
    }
    assert_eq!(parse_key("X"), None);
    for (sc, want) in [("aeolian", Scale::Minor), ("Ionian", Scale::Major), ("A minor", Scale::Minor), ("harmonic-minor", Scale::HarmonicMinor), ("Dorisch", Scale::Dorian), ("minor blues", Scale::Blues), ("Mixolydian", Scale::Mixolydian)] {
        assert_eq!(parse_scale(sc), Some(want), "{sc}");
    }
    for (sy, want) in [("1/8.", DelaySync::EighthDotted), ("1/4 triplet", DelaySync::QuarterTriplet), ("1/8 Triole", DelaySync::EighthTriplet), ("dotted quarter", DelaySync::QuarterDotted), ("Frei", DelaySync::Free), ("1/16", DelaySync::Sixteenth)] {
        assert_eq!(parse_sync(sy), Some(want), "{sy}");
    }
    assert_eq!(parse_sync("1/16 dotted"), None);
    assert_eq!(parse_sat("distortion"), Some(SatType::Crunch));
    assert_eq!(parse_sat("hard clip"), Some(SatType::Crunch));
    assert_eq!(parse_slope("12 dB/oct"), Some(Slope::Db12));
    assert_eq!(loose_number("1/4", "time_ms"), None);
    assert_eq!(loose_number("+2 st", "pitch_semi"), Some(2.0));
    // thousands written with a point or comma, not decimals
    for (t, k, want) in [("12.000 Hz", "air_hz", 12000.0), ("3,200", "presence_hz", 3200.0), ("1.500 ms", "time_ms", 1500.0), ("0.050 ms", "attack_ms", 0.05), ("2.125 kHz", "mid_hz", 2125.0), ("1.250", "mid_q", 1.25)] {
        assert_eq!(loose_number(t, k), Some(want), "{t}");
    }
    // nothing usable at all
    let e = parse_pasted("{\"tune\": {\"key\": \"Q\"}}", &ChainSpec::default()).unwrap_err();
    assert!(e.contains("tune.key"), "{e}");
}

#[test]
fn new_settings_reach_schema_prompts_and_pasted_answers() {
    let p = &tool_schema()["properties"];
    for (t, k) in [("Telefon", FxType::Phone), ("Auto-Pan", FxType::AutoPan), ("tape stop", FxType::TapeStop), ("OTT", FxType::Ott), ("Ringmodulator", FxType::Robot), ("Filter-Sweep", FxType::Sweep)] {
        assert_eq!(parse_fx(t), Some(k), "{t}");
    }
    for &k in FxType::ALL {
        assert_eq!(parse_fx(k.as_str()), Some(k));
    }
    for (t, r) in [("1/8 Triole", FxRate::EighthTriplet), ("1 Takt", FxRate::Bar), ("2 bars", FxRate::Bars2), ("1/16t", FxRate::SixteenthTriplet)] {
        assert_eq!(parse_fx_rate(t), Some(r), "{t}");
    }
    for &r in FxRate::ALL {
        assert_eq!(parse_fx_rate(r.as_str()), Some(r));
    }
    assert_eq!((parse_fx("hall"), parse_fx_rate("schnell")), (None, None));
    assert_eq!(parse_analog("Trafo"), Some(AnalogType::Iron));
    assert_eq!(parse_analog("Röhre"), Some(AnalogType::Tube));
    let modes = |m: &str| p[m]["properties"]["mode"]["enum"].clone();
    assert_eq!(modes("saturation"), json!(["warm", "tape", "crunch", "fuzz", "bitcrush"]));
    assert_eq!(modes("delay"), json!(["normal", "reverse"]));
    for (m, k) in [("tune", "rec"), ("tune", "reference_cents"), ("gate", "breath_db"), ("level", "beat_follow_pct"), ("smooth", "sens_pct"), ("tone", "analog_type"), ("stack", "in_key"), ("saturation", "tone_hz"), ("delay", "throw_beats"), ("reverb", "throw_pct")] {
        assert!(p[m]["properties"].get(k).is_some(), "{m}.{k}");
    }
    for rule in ["rec (low-latency monitoring mode for recording) is always false", "reference_cents to beat_tuning_cents, rounded", "harmonic_minor when the beat scale says so", "semi +12 and/or +7 with in_key on", "40-80 % with throw_beats 1-2", "keep fuzz/bitcrush moderate", "target_db about -18"] {
        assert!(SYSTEM_PROMPT.contains(rule), "{rule}");
    }
    for rule in ["rec immer false", "reference_cents = beat_tuning_cents gerundet", "Scale \"harmonic_minor\"", "\"fuzz\"/\"bitcrush\"", "mode \"normal\"/\"reverse\"", "breath_db 0…24", "+12 und/oder +7 mit in_key"] {
        assert!(APP_RULES.contains(rule), "{rule}");
    }

    // the beat's scale and tuning reach both prompts ("An den Beat anpassen")
    let a = AnalysisResult {
        vocal_present: true,
        key: Some("A minor".into()),
        key_scale: Some(Scale::HarmonicMinor),
        beat: Some(crate::dsp::mix::BeatResult { key: Some("E minor".into()), key_confidence: 0.7, ..Default::default() }),
        beat_scale: Some(Scale::HarmonicMinor),
        beat_tuning_cents: -28.4,
        ..Default::default()
    };
    let d = describe_analysis(&a, 0.0);
    assert!(d.contains("vocal alone: A minor, scale harmonic_minor (confidence"), "{d}");
    assert!(d.contains("Beat key estimate: E minor, scale harmonic_minor (confidence 70 %). Beat tuning: beat_tuning_cents -28"), "{d}");
    let req = AiRequest { prompt: BEAT_FIT_PROMPT.into(), analysis: Some(a), ..Default::default() };
    assert!(build_user_message(&req).contains("beat_tuning_cents -28"));
    assert!(build_app_prompt(&req).contains("E minor, scale harmonic_minor"));

    // pasted answers: new enums in other spellings, numbers and booleans as text
    let pasted = r#"{"tune": {"rec": "an", "reference_cents": "-28 ct"}, "gate": {"breath_db": "8 dB"},
        "level": {"enabled": "ja", "target_db": "-18 dBFS", "fast": 1},
        "saturation": {"mode": "Bit-Crusher", "bits": "6", "rate_hz": "8 kHz", "tone_hz": 9000},
        "stack": {"enabled": true, "semi1": "+12 st", "level1_pct": "35 %", "pan1": -70, "in_key": "on"},
        "delay": {"mode": "Rückwärts", "throw_pct": "60 %", "throw_beats": "1,5"}, "reverb": {"throw_pct": 40}}"#;
    let s = parse_pasted(pasted, &ChainSpec::default()).unwrap().spec.settings;
    assert!(!s.tune.rec, "Claude never switches REC on");
    assert_eq!((s.tune.reference_cents, s.gate.breath_db), (-28.0, 8.0));
    assert!(s.level.enabled && s.level.fast && s.level.target_db == -18.0);
    assert_eq!((s.saturation.mode, s.saturation.bits, s.saturation.rate_hz, s.saturation.tone_hz), (SatType::Bitcrush, 6.0, 8000.0, 9000.0));
    assert!(s.stack.enabled && s.stack.in_key);
    assert_eq!((s.stack.semi1, s.stack.level1_pct, s.stack.pan1), (12.0, 35.0, -70.0));
    assert_eq!((s.delay.mode, s.delay.throw_pct, s.delay.throw_beats, s.reverb.throw_pct), (DelayMode::Reverse, 60.0, 1.5, 40.0));
    // "mode" belongs to its module: a delay word for the saturation (and back) is skipped
    let p = parse_pasted(r#"{"saturation": {"mode": "reverse"}, "delay": {"mode": "crunch"}, "reverb": {"mix_pct": 20}}"#, &ChainSpec::default()).unwrap();
    let mut ignored = p.ignored.clone();
    ignored.sort();
    assert_eq!(ignored, vec!["delay.mode", "saturation.mode"]);
    assert_eq!((p.spec.settings.saturation.mode, p.spec.settings.delay.mode), (SatType::Warm, DelayMode::Normal));
    for (m, want) in [("reverse", DelayMode::Reverse), ("backwards", DelayMode::Reverse), ("Reversed", DelayMode::Reverse), ("rueckwaerts", DelayMode::Reverse), ("Normal", DelayMode::Normal), ("vorwärts", DelayMode::Normal)] {
        assert_eq!(parse_delay_mode(m), Some(want), "{m}");
    }
    assert_eq!(parse_delay_mode("ping"), None);
    for (m, want) in [("fuzz", SatType::Fuzz), ("Fuzz-Distortion", SatType::Fuzz), ("crush", SatType::Bitcrush), ("bitcrusher", SatType::Bitcrush), ("8-bit", SatType::Bitcrush), ("crunch", SatType::Crunch)] {
        assert_eq!(parse_sat(m), Some(want), "{m}");
    }

    // API answers cannot switch REC on either
    let mut spec = ChainSpec { name: "x".into(), ..Default::default() };
    spec.settings.tune.rec = true;
    let resp = json!({"content": [{"type": "tool_use", "id": "t", "name": TOOL_NAME, "input": serde_json::to_value(&spec).unwrap()}]});
    assert!(!parse_response(&resp).unwrap().0.unwrap().settings.tune.rec);
}

#[test]
fn pasted_almost_json_is_repaired() {
    let cur = ChainSpec::default();
    // typical slips: a German quote closed with ", a line break inside a text, comments,
    // trailing commas, non-breaking spaces
    let text = "Hier deine Chain:\n```json\n{\n\u{a0}\u{a0}\"name\": \"Rage Lead\", // hart\n  \"explanation\": \"Für den „Rage\"-Sound ist der Tune hart (\"0 ms\"), dazu \"Fuzz\".\nStell noch die Tonart ein: \"A-Moll\".\",\n  \"tune\": {\"enabled\": true, \"key\": \"A\", \"retune_ms\": 0,},\n  /* Zerre */\n  \"saturation\": {\"enabled\": true, \"mode\": \"fuzz\"},\n  \"external_plugins\": [],\n}\n```\nViel Spaß!";
    let p = parse_pasted(text, &cur).expect("repaired");
    assert_eq!(p.spec.name, "Rage Lead");
    assert_eq!(p.spec.explanation, "Für den „Rage\"-Sound ist der Tune hart (\"0 ms\"), dazu \"Fuzz\".\nStell noch die Tonart ein: \"A-Moll\".");
    let s = &p.spec.settings;
    assert!(s.tune.enabled && s.tune.retune_ms == 0.0 && s.tune.key == Key::A);
    assert!(s.saturation.enabled && s.saturation.mode == SatType::Fuzz);
    // a quoted word right before a comma, and in the plugin settings
    let text = r#"{"explanation": "Klingt "dreckig", "laut" und nah.", "external_plugins": [{"plugin": "Soothe2", "settings": "Modus "soft", Depth 3"}], "reverb": {"mix_pct": 30}}"#;
    let p = parse_pasted(text, &cur).expect("repaired");
    assert_eq!(p.spec.settings.reverb.mix_pct, 30.0);
    assert_eq!(p.spec.external_plugins[0].settings, "Modus \"soft\", Depth 3");
    // cut off in the middle stays an error
    assert!(parse_pasted(r#"{"name": "Halb", "reverb": {"mix_pct": 3"#, &cur).is_err());
}

#[test]
fn pasted_partial_answer_keeps_name_and_own_plugins() {
    let current = ChainSpec {
        name: "Dream Lead".into(),
        explanation: "alt".into(),
        external_plugins: vec![ExternalStep {
            plugin: "Auto-Tune Pro".into(),
            slot: Slot::Before,
            replaces: Replaces::Tune,
            settings: "Retune 0".into(),
        }],
        settings: Settings::default(),
    };
    let p = parse_pasted(r#"{"reverb": {"enabled": true, "mix_pct": 30}, "tune": {"enabled": true}}"#, &current).unwrap();
    assert_eq!(p.spec.name, "Dream Lead");
    assert!(p.kept_plugins);
    assert_eq!(p.spec.external_plugins, current.external_plugins);
    assert!(!p.spec.settings.tune.enabled, "the external Auto-Tune still replaces Tune");
    assert!(p.spec.explanation.is_empty());
    // an explicit empty list removes them
    let p = parse_pasted(r#"{"name": "Ohne", "external_plugins": [], "tune": {"enabled": true}}"#, &current).unwrap();
    assert!(p.spec.external_plugins.is_empty() && !p.kept_plugins);
    assert!(p.spec.settings.tune.enabled);
    // the old entry point still works on bare settings
    let spec = parse_pasted_chain(r#"{"reverb": {"mix_pct": 30}}"#, &Settings::default()).unwrap();
    assert_eq!(spec.name, "Chain aus der Claude-App");
}

#[test]
fn config_files_survive_bom_damage_and_env_keys() {
    let dir = std::env::temp_dir().join(format!("voxchain-config-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("config.json");
    // BOM (Notepad) and one value of the wrong type: the rest survives
    std::fs::write(&p, "\u{feff}{\"mode\": \"api\", \"api_key\": \"sk-ant-api03-abcdefghijklmnopqrstuvwxyz\", \"ui_zoom\": \"gross\", \"my_plugins\": [\"Soothe2\"]}").unwrap();
    let c = Config::load_from(&p);
    assert_eq!(c.mode, AiMode::Api);
    assert_eq!(c.my_plugins, vec!["Soothe2"]);
    assert!(c.has_key());
    assert!(c.load_warning.as_deref().unwrap().contains("ui_zoom"));
    assert!(dir.join("config.json.broken").exists());
    // completely broken: moved aside, defaults, warning
    std::fs::write(&p, "{ \"mode\": \"api\", \"api_key\": ").unwrap();
    let c = Config::load_from(&p);
    assert!(!c.has_key() && c.load_warning.is_some());
    assert!(!p.exists() && std::fs::read_to_string(dir.join("config.json.broken")).unwrap().starts_with("{ \"mode\""));
    // a key from the environment is used but never written
    let mut c = Config { api_key: "sk-ant-env-0123456789abcdefghij".into(), ..Default::default() };
    c.env_key = Some(c.api_key.clone());
    c.save_to(&p).unwrap();
    let text = std::fs::read_to_string(&p).unwrap();
    assert!(!text.contains("sk-ant-env"), "{text}");
    // ... unless the user typed a different one
    c.api_key = "sk-ant-typed-0123456789abcdefghij".into();
    c.save_to(&p).unwrap();
    let back = Config::load_from(&p);
    assert_eq!(back.api_key, c.api_key, "stored (plain off Windows, DPAPI on Windows)");
    assert!(back.load_warning.is_none());
    let leftovers: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.path().to_string_lossy().ends_with(".tmp")).collect();
    assert!(leftovers.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn masked_key_handles_non_ascii() {
    let c = Config { api_key: "äöüßäöüßäöüßäöü".into(), ..Default::default() };
    assert_eq!(c.masked_key(), "äöüßäöü…ßäöü");
    let c = Config { api_key: "sk-ant-api03-ABCDEFGH-xyz1".into(), ..Default::default() };
    assert_eq!(c.masked_key(), "sk-ant-…xyz1");
    assert_eq!(Config { api_key: "kurz".into(), ..Default::default() }.masked_key(), "—");
}

#[test]
fn prompts_carry_gain_pitch_and_identity_rules() {
    let a = AnalysisResult {
        active_seconds: 20.0,
        active_rms_db: -21.0,
        noise_floor_db: -58.0,
        input_gain_db: 6.0,
        vocal_present: true,
        ..Default::default()
    };
    let d = describe_analysis(&a, 6.0);
    assert!(d.contains("AFTER the input gain of +6.0 dB"), "{d}");
    assert!(d.contains("input_gain_db for an active RMS of -18 dBFS: +9.0 dB (noise floor then about -55.0 dBFS)"), "{d}");
    assert!(SYSTEM_PROMPT.contains("set input_gain_db = that gain + (-18 - measured active RMS)"));
    assert!(SYSTEM_PROMPT.contains("beat key minus pitch_semi (beat A minor, pitch_semi +3 -> key F# minor)"));
    assert!(SYSTEM_PROMPT.contains("-> output_gain -> limiter."));
    assert!(SYSTEM_PROMPT.contains("ROLES:") && SYSTEM_PROMPT.contains("hpf_hz 150-250"));
    assert!(APP_RULES.contains("Beat-Tonart minus pitch_semi") && APP_RULES.contains("nur mit #"));
    assert!(APP_RULES.contains("output_gain → limiter") && APP_RULES.contains("ohne Einheit"));
    assert!(!APP_RULES.contains('\u{2212}') && !SYSTEM_PROMPT.contains('\u{2212}'), "ASCII minus only");
    let scales = &tool_schema()["properties"]["tune"]["properties"]["scale"]["enum"];
    assert!(scales.as_array().unwrap().iter().any(|v| v == "mixolydian"));

    let config = Config { my_plugins: vec!["Antares Auto-Tune Pro".into(), "Soothe2".into()], ..Default::default() };
    let req = AiRequest {
        prompt: "mehr hall".into(),
        current: ChainSpec {
            name: "Dream Lead".into(),
            external_plugins: vec![ExternalStep { plugin: "Antares Auto-Tune Pro".into(), slot: Slot::Before, replaces: Replaces::Tune, settings: String::new() }],
            ..Default::default()
        },
        analysis: Some(a),
        config,
        ..Default::default()
    };
    let m = build_user_message(&req);
    assert!(m.contains("\"name\":\"Dream Lead\"") && m.contains("\"replaces\":\"tune\""), "{m}");
    assert!(m.trim_end().ends_with("<request>\nmehr hall\n</request>"), "request comes last");
    assert!(m.find("<current_chain>").unwrap() < m.find("<request>").unwrap());
    assert!(m.contains("<own_plugins>\nAntares Auto-Tune Pro; Soothe2\n</own_plugins>"));
    assert!(SYSTEM_PROMPT.contains("return its external_plugins unchanged unless the request is about them"));
    let app = build_app_prompt(&req);
    assert!(app.contains("\"name\": \"Dream Lead\"") && app.contains("\"external_plugins\": ["));
    assert!(app.contains("+9.0 dB"));
}

#[test]
fn api_errors_and_paused_turns() {
    let body = r#"{"type":"error","error":{"type":"invalid_request_error","message":"Your credit balance is too low to access the Anthropic API."}}"#;
    assert!(friendly_http_error(400, body).starts_with("Kein API-Guthaben"));
    assert!(friendly_http_error(400, "{}").starts_with("API-Fehler 400"));
    let mut msgs = vec![json!({"role": "user", "content": "x"})];
    continue_paused_turn(&mut msgs, vec![json!({"type": "server_tool_use", "id": "a"})]);
    continue_paused_turn(&mut msgs, vec![json!({"type": "web_search_tool_result", "tool_use_id": "a"})]);
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[1]["content"].as_array().unwrap().len(), 2, "the second pause appends");
    assert_eq!(api_url(), API_URL);
    assert_eq!(build_body(&AiRequest::default(), false, &[])["max_tokens"], 32000);
}

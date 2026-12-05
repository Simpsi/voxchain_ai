//! Claude API integration: turns a sentence like "bau mir eine Lucy-Bedroque-Chain" into a
//! complete [`ChainSpec`]. Runs on a background thread, never on the audio thread.

use crate::dsp::analyzer::{note_name, AnalysisResult, BAND_NAMES};
use crate::dsp::mix::FIT_BANDS;
use crate::model::{ChainSpec, DelaySync, ExternalStep, Key, Replaces, SatType, Scale, Settings, Slope, Slot, MAX_EXTERNAL};
use crate::plugins;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const API_URL: &str = "https://api.anthropic.com/v1/messages";
pub const API_VERSION: &str = "2026-10-21";
pub const TOOL_NAME: &str = "set_vocal_chain";

/// Models offered in the settings, with (input, output) USD per million tokens for the
/// cost estimate shown after each request.
pub const MODELS: &[(&str, &str, f64, f64)] = &[
    ("claude-sonnet-5-5", "Sonnet 5.5 (empfohlen)", 2.0, 10.0),
    ("claude-opus-5-5", "Opus 5.5 (beste Qualität)", 4.0, 20.0),
    ("claude-haiku-5-5", "Haiku 5.5 (schnell & günstig)", 0.10, 0.50),
];

// ---------------------------------------------------------------------------------------------
// Config (API key etc.) — stored per user, NOT inside FL projects
// ---------------------------------------------------------------------------------------------

/// How the AI is reached: through the user's Claude app (subscription, copy & paste) or
/// directly through the Claude API (API key, pay per use / Max plan API credits).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AiMode {
    App,
    Api,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub mode: AiMode,
    pub api_key: String,
    pub model: String,
    pub web_search: bool,
    pub effort: String,
    /// the user's own plugins (names as shown in FL), see `plugins.rs`
    pub my_plugins: Vec<String>,
    /// let the AI build them into chains
    pub use_my_plugins: bool,
    /// UI size (egui zoom factor), one of `UI_ZOOMS`
    pub ui_zoom: f32,
    /// stored analysis of the user's voice, used when a request has no current vocal analysis
    pub voice_profile: Option<VoiceProfile>,
}

/// A saved vocal analysis ("Stimmprofil"): range and tonal balance of voice + mic.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VoiceProfile {
    /// unix time (s)
    pub saved_at: u64,
    pub analysis: AnalysisResult,
}

impl VoiceProfile {
    pub fn from_analysis(a: &AnalysisResult) -> Option<VoiceProfile> {
        if !a.vocal_present {
            return None;
        }
        let mut analysis = a.clone();
        // only the voice matters here; beat and mix data belong to one song
        analysis.beat = None;
        analysis.fit = None;
        let saved_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        Some(VoiceProfile { saved_at, analysis })
    }

    /// "27.11.2026"
    pub fn date(&self) -> String {
        let days = (self.saved_at / 86_400) as i64;
        // civil-from-days (H. Hinnant)
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
        format!("{d:02}.{m:02}.{y}")
    }

    /// "A2–E4" if a range was measured.
    pub fn range(&self) -> Option<String> {
        match (self.analysis.note_low, self.analysis.note_high) {
            (Some(l), Some(h)) => Some(format!("{}–{}", note_name(l), note_name(h))),
            _ => None,
        }
    }
}

/// Selectable UI sizes (zoom factors); 1120×720 at 100 %.
pub const UI_ZOOMS: [f32; 7] = [0.7, 0.8, 0.9, 1.0, 1.15, 1.3, 1.5];

impl Default for Config {
    fn default() -> Self {
        Self {
            mode: AiMode::App,
            api_key: String::new(),
            model: MODELS[0].0.to_string(),
            web_search: true,
            effort: "medium".to_string(),
            my_plugins: Vec::new(),
            use_my_plugins: true,
            ui_zoom: 1.0,
            voice_profile: None,
        }
    }
}

impl Config {
    pub fn path() -> Option<std::path::PathBuf> {
        dirs::config_dir().map(|d| d.join("VoxChain").join("config.json"))
    }

    pub fn load() -> Self {
        let mut c: Config = Self::path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        if c.api_key.trim().is_empty() {
            if let Ok(k) = std::env::var("ANTHROPIC_API_KEY") {
                c.api_key = k;
            }
        }
        if !MODELS.iter().any(|m| m.0 == c.model) {
            c.model = MODELS[0].0.to_string();
        }
        c.ui_zoom = sane_zoom(c.ui_zoom);
        c
    }

    /// Only the UI size, for creating the editor state.
    pub fn load_zoom() -> f32 {
        sane_zoom(
            Self::path()
                .and_then(|p| std::fs::read_to_string(p).ok())
                .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
                .and_then(|v| v.get("ui_zoom").and_then(|z| z.as_f64()))
                .unwrap_or(1.0) as f32,
        )
    }

    pub fn save(&self) -> Result<(), String> {
        let p = Self::path().ok_or("Kein Konfigurationsordner gefunden")?;
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let s = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(&p, s).map_err(|e| e.to_string())
    }

    pub fn has_key(&self) -> bool {
        self.api_key.trim().len() > 20
    }

    /// The plugin list for AI requests, if the user enabled it and has one.
    pub fn own_plugins_for_prompt(&self) -> Option<String> {
        if self.use_my_plugins {
            plugins::prompt_list(&self.my_plugins)
        } else {
            None
        }
    }

    pub fn masked_key(&self) -> String {
        let k = self.api_key.trim();
        if k.len() < 12 {
            return "—".into();
        }
        format!("{}…{}", &k[..7], &k[k.len() - 4..])
    }
}

// ---------------------------------------------------------------------------------------------
// Request
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct AiRequest {
    pub prompt: String,
    pub current: Settings,
    pub tempo: f64,
    pub sample_rate: f32,
    pub analysis: Option<AnalysisResult>,
    pub history: Vec<(String, String)>,
    pub config: Config,
    /// plugins loaded in VoxChain's slots, e.g. "Slot 1 (pre): Auto-Tune Pro"
    pub slot_plugins: Vec<String>,
    /// names of the user's own plugins that are VST3 (can go into VoxChain's slots)
    pub vst3_names: Vec<String>,
    /// saved voice profile, only filled when `analysis` has no vocal statistics
    pub voice_profile: Option<AnalysisResult>,
}

/// Loose name match ("ValhallaVintageVerb" vs "Valhalla VintageVerb").
pub fn names_match(a: &str, b: &str) -> bool {
    let n = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    let (a, b) = (n(a), n(b));
    !a.is_empty() && !b.is_empty() && (a == b || (a.len() > 5 && b.contains(&a)) || (b.len() > 5 && a.contains(&b)))
}

impl AiRequest {
    /// The own-plugin list for prompts, VST3 plugins marked with " [VST3]".
    fn own_plugins_marked(&self) -> Option<String> {
        if !self.config.use_my_plugins || self.config.my_plugins.is_empty() {
            return None;
        }
        let marked: Vec<String> = self
            .config
            .my_plugins
            .iter()
            .map(|p| if self.vst3_names.iter().any(|v| names_match(v, p)) { format!("{p} [VST3]") } else { p.clone() })
            .collect();
        plugins::prompt_list(&marked)
    }
}

#[derive(Clone, Debug)]
pub struct AiOutcome {
    pub spec: Option<ChainSpec>,
    /// free text from the model (used when it asks back or answers without a chain)
    pub text: String,
    /// (title, url) of web pages Claude looked at / cited
    pub sources: Vec<(String, String)>,
    pub cost_usd: f64,
    pub searches: u32,
    pub seconds: f32,
}

#[derive(Clone, Debug)]
pub enum AiStatus {
    Idle,
    Running { started: Instant, prompt: String },
    Done(Result<AiOutcome, String>),
}

/// Shared job slot polled by the GUI.
#[derive(Clone)]
pub struct AiJob {
    pub status: Arc<Mutex<AiStatus>>,
}

impl Default for AiJob {
    fn default() -> Self {
        Self {
            status: Arc::new(Mutex::new(AiStatus::Idle)),
        }
    }
}

impl AiJob {
    pub fn is_running(&self) -> bool {
        matches!(*self.status.lock(), AiStatus::Running { .. })
    }

    pub fn start(&self, req: AiRequest) {
        {
            let mut st = self.status.lock();
            if matches!(*st, AiStatus::Running { .. }) {
                return;
            }
            *st = AiStatus::Running {
                started: Instant::now(),
                prompt: req.prompt.clone(),
            };
        }
        let status = self.status.clone();
        std::thread::Builder::new()
            .name("voxchain-ai".into())
            .spawn(move || {
                let res = run_request(&req);
                *status.lock() = AiStatus::Done(res);
            })
            .ok();
    }

    /// Takes a finished result (if any) and resets to idle.
    pub fn take_done(&self) -> Option<Result<AiOutcome, String>> {
        let mut st = self.status.lock();
        if let AiStatus::Done(_) = &*st {
            if let AiStatus::Done(r) = std::mem::replace(&mut *st, AiStatus::Idle) {
                return Some(r);
            }
        }
        None
    }
}

// ---------------------------------------------------------------------------------------------
// Prompt + schema
// ---------------------------------------------------------------------------------------------

pub const SYSTEM_PROMPT: &str = r#"You are the built-in mix engineer of "VoxChain AI", an all-in-one vocal plugin running inside FL Studio. The user (usually a rapper/singer producing their own songs, often writing in German) tells you what they want to hear: an artist or song to sound like, a genre, a vibe, or a problem ("zu viel Zischen", "mehr Hall"). You answer by calling the set_vocal_chain tool once with a complete configuration of the plugin. Calling the tool applies the settings instantly.

SIGNAL FLOW (fixed order, mono vocal core, stereo effects):
input_gain -> gate -> tune -> eq (clean-up) -> deesser -> comp1 (FET, fast) -> comp2 (opto, smooth) -> saturation -> tone (low shelf, presence, air) -> doubler -> delay + reverb (parallel, delay also feeds the reverb a little) -> limiter -> output_gain.

LEVEL REFERENCE: Thresholds are absolute dBFS measured after input_gain. Assume the vocal arrives with active RMS around -18 dBFS and peaks around -8 to -6 dBFS unless an input analysis says otherwise. If an analysis is provided, set input_gain_db so that the active RMS lands near -18 dBFS (e.g. measured -24 dBFS -> +6 dB) and then set gate/compressor/de-esser thresholds relative to that normalised level. With no analysis keep input_gain_db at 0 and use thresholds that fit the reference level.

MODULE GUIDE (typical values, go outside them when a style calls for it):
- gate: removes room noise/bleed between phrases. threshold 6-10 dB above the noise floor (typ. -55..-40), range 10-25 dB (natural) or 40+ (hard), attack 0.5-3 ms, hold 20-80 ms, release 80-250 ms. Disable for clean studio recordings or when breaths are part of the vibe.
- tune: real-time pitch correction modelled on Auto-Tune Pro, with a clean varispeed engine (no grainy artefacts). retune_ms 0-5 = hard robotic snap (modern trap/rage/underground melodic), 8-25 = tight but natural, 40-100 = gentle. strength_pct usually 100. humanize_pct: held notes are retuned more slowly so their vibrato and movement stay, short notes still snap at retune_ms (0 = every note snaps; 15-35 strong but smooth tune; 40-70 natural pop/R&B). flex_pct: correct only when the voice is near the note, so slides, scoops and bends pass untouched (0 = classic, always correct; 20-50 natural; 60-100 just gentle nudges). Hard robotic tune: humanize 0-10, flex 0. "Strong but smooth" melodic tune: retune 4-12, humanize 15-35, flex 0-20. Natural tuning: retune 15-40, humanize 30-60, flex 20-50. key/scale MUST match the beat. If the user gives the key, use it. If an analysis gives an estimated key you may use it but say in the explanation that it was estimated from the vocal and should be checked against the beat. Otherwise use scale "chromatic" (works in any key) and tell the user to set key/scale for the stronger effect. pitch_semi transposes the voice (formants stay): pitched-up digicore/hyperpop/"nightcore" leads +2..+5, deep/"slowed" voices or octave-down layers -3..-12; keep 0 unless the style asks for it. formant_semi changes the voice character without changing pitch: +1..+3 smaller/younger/brighter (often together with pitch up for the typical pitched digicore sound), -1..-3 bigger/darker. Both need the tune module on; set strength_pct 0 for a pure pitch shift without correction.
- eq: hpf_hz 70-110 (deep male), 100-160 (female/thin/ad-libs), 24dB slope normally. lpf_hz 20000 = off; lower it only for darker/lo-fi/telephone effects (telephone: hpf 400-700 + lpf 2500-4000). mud_* bell: cut 2-5 dB around 200-450 Hz when boomy/boxy. mid_* bell: cut nasal/honky 800-1500 Hz, or gently boost 1-3 kHz for bite. analog_pct adds harmonics to boosted bells only (cuts stay clean): 20-40 subtle analog bite, 50-70 gritty/lo-fi, 0 for clean hi-fi.
- deesser: split-band, only the band above freq_hz is reduced. freq 5000-6500 (male), 6500-8500 (female). threshold -40..-28 at the reference level, range 4-10 dB (more for bright tuned/air-boosted vocals).
- comp1: FET-style peak compressor for catching transients. threshold so that loud words get 3-8 dB of reduction (about -22..-12 at the reference level), ratio 4-8 (12-20 for aggressive, in-your-face rap), attack 0.5-5 ms, release 40-150 ms, makeup_db roughly half the reduction, mix_pct 100 (or 40-70 for parallel compression).
- comp2: opto-style RMS leveler for a smooth, consistent vocal. threshold for 2-4 dB reduction (about -24..-16), ratio 2-4, attack 10-30 ms, release 200-800 ms (program dependent).
- saturation: warm = subtle tube harmonics, tape = soft + slightly darker top, crunch = hard clipping / distortion (rage, aggressive). drive_db 3-8 subtle, 10-18 obvious, 18-30 extreme. mix_pct below 100 for parallel grit.
- tone: low shelf 100-250 Hz (+ for warmth, - to thin out). presence bell 2500-5000 Hz for clarity and forwardness (avoid big boosts if harsh). air shelf 10000-16000 Hz, +2..+6 dB for an expensive, airy top (pair with enough de-essing). analog_pct makes the boosts sound like an analog EQ: harmonics from boosted bands (low shelf = warmth that also reads on small speakers, presence = bite, air = exciter-like sheen); 20-40 subtle and expensive, 40-60 warm/vintage, 0 for a clean modern top. Cuts stay clean.
- doubler: artificial double/stereo spread. amount_pct 20-40 subtle width, 50-80 obvious double, width_pct 60-100, delay_ms 10-25, detune_cents 5-12.
- delay: sync is a note value relative to the FL Studio tempo ("free" uses time_ms). mix_pct 8-25 typical, 30-45 for washed effects. feedback_pct 20-45. pingpong for width. hpf 200-500 and lpf 3000-8000 keep echoes behind the vocal. duck_pct 30-70 keeps the lead clear (echoes bloom in the gaps).
- reverb: size_pct 15-35 room, 40-70 plate/medium hall, 75-100 big hall/ambient. decay_s 0.6-1.5 tight, 1.8-3.5 lush, 4-10 ambient/ethereal. predelay_ms 10-40 keeps words clear. damping_hz 5000-9000 (lower = darker). hpf 200-500. mix_pct 8-18 typical, 20-40 dreamy/ethereal. width_pct 80-100. duck_pct 0-40.
- limiter: final peak safety, ceiling_db -1.0 (keep between -1.5 and -0.3), drive_db 0-6 for density/loudness, release_ms 30-120.
- output_gain_db: keep near 0; reduce if makeup gains/drive made the chain much louder.
Every module has "enabled". Disabled modules keep their values but are bypassed. Fill in sensible values for disabled modules too.

ARTIST / STYLE REQUESTS: Think about how that artist's vocals are typically produced: tuning intensity and speed, brightness and air, grit or distortion, doubles/stacks and width, delay and reverb character, lo-fi treatment, how upfront the vocal sits. If you are not sure who the artist is or how they sound and the web_search tool is available, search briefly (at most 2-3 searches) for descriptions of their vocal sound. Never claim this is the artist's real preset; it is a chain inspired by their sound. If you still don't know the artist, build the chain from the genre/scene the user mentions and say so honestly in the explanation.

VOICE PROFILE: <voice_profile> is a stored analysis of the user's voice and mic from an earlier session (only sent when there is no current vocal analysis). Use it for voice-dependent choices: hpf_hz and mud cut from the low/low-mid balance, presence and de-esser frequency from the upper bands, tune behaviour from the range. Do not derive input_gain_db or thresholds from it: the recording level may differ, keep the reference level for those.
BEAT FITTING: If the input analysis contains a BEAT section, use it so the vocal sits in the mix:
- tune: if the beat key confidence is at least 50 %, set tune.key and tune.scale (major/minor) from the beat key; it is more reliable than the key estimated from the vocal.
- level: the VOCAL vs BEAT numbers are measured at the plugin output with the output_gain_db shown. Aim for a presence margin (1-4 kHz, vocal minus beat) of about +3..+6 dB for upfront rap/trap leads and +1..+3 dB for embedded, atmospheric or melodic vocals, and change output_gain_db by the difference (account for level changes caused by your other moves, e.g. makeup gain). Assume the vocal fader in FL Studio stays at 0 dB.
- masking: where the beat is dense (strong 2-4 kHz synths, bright 4-8 kHz hats) give the vocal presence/air at slightly different frequencies and keep the de-esser firm; cut vocal low mids (120-500 Hz) where the vocal has excess and the beat already fills that range; a sub-heavy beat (strong 30-120 Hz, 808) calls for a higher vocal hpf (100-150 Hz).
- space: a dense, busy beat leaves less room for long reverb/delay tails (shorter decay, more ducking, higher effect hpf); a sparse beat allows more ambience.
- mention briefly in the explanation what you adjusted for the beat (e.g. level, presence frequency, key).

OWN PLUGINS: If the message contains <own_plugins>, the user also owns these plugins in FL Studio and wants you to use them where they help.
- VoxChain stays the core. Add an own plugin only when (a) the user asks for it or for a plugin type they own ("mit meinem Auto-Tune", "nimm Valhalla"), (b) it does something VoxChain cannot (vocoder, harmonizer/extra voices, creative modulation, stutter/gate effects, multiband or dynamic resonance control; pitch and formant shifting VoxChain's tune module does itself), or (c) it is a clearly better fit for the requested sound. At most 4.
- Use only names from the list, spelled exactly as listed. Never use plugins the user does not own; if one would help, mention it in the explanation instead.
- If an own plugin takes over a VoxChain module, set that module's enabled to false and name the module in "replaces" (otherwise "none").
- slot: "before" = mixer insert slot above VoxChain on the same track (processed first, e.g. pitch correction, clean-up), "after" = slot below VoxChain (processed after VoxChain's limiter, e.g. creative effects), "pre"/"mid"/"post" = VoxChain's own slots (see VOXCHAIN SLOTS). They are inserts, not sends: set wet/dry mixes accordingly.
- settings: concrete German settings with the plugin's own parameter names where you know them (e.g. "Key wie Beat, Retune Speed 0, Humanize 0"); if unsure about exact names, describe by function. Max ~200 characters.
- Without <own_plugins>, or if no own plugin is needed, return an empty external_plugins array. Mention used own plugins briefly in the explanation.

VOXCHAIN SLOTS: VoxChain can also host the user's VST3 plugins itself, in slot "pre" (right after Input, before Gate and Tune, mono), "mid" (after Tone & Air, before Double/Delay/Reverb, mono) or "post" (after Delay/Reverb, before the limiter, stereo). For own plugins marked [VST3], prefer these slots over before/after: the user then needs no extra mixer slots. FL Studio's own plugins (Fruity…, Pitcher, Gross Beat …) and other non-VST3 plugins can only go "before"/"after" in the mixer. <slot_plugins> lists what is already loaded in the slots: take it into account (e.g. pitch correction already in pre: switch VoxChain's Tune off) and, if you give settings for it, use its slot.

REFINEMENTS: When the request is a tweak ("mehr Hall", "weniger Zischen", "härter"), start from the current chain in the message and change only what is needed; keep the name similar.

OUTPUT RULES: Always call set_vocal_chain exactly once and fill every field. name: short and catchy (max 32 characters). explanation: written in the user's language (default German, casual "du"), plain text without markdown, 3-6 short sentences: what you built and why, then 1-2 practical tips (e.g. set the Tune key to the beat, sing into the mic at a healthy level). If the message has nothing to do with vocal processing, reply briefly in text without calling the tool."#;

fn enum_schema(desc: &str, names: Vec<&'static str>) -> Value {
    json!({ "type": "string", "enum": names, "description": desc })
}

fn num(desc: &str) -> Value {
    json!({ "type": "number", "description": desc })
}

fn boolean(desc: &str) -> Value {
    json!({ "type": "boolean", "description": desc })
}

fn obj(desc: &str, props: Vec<(&str, Value)>) -> Value {
    let required: Vec<&str> = props.iter().map(|(k, _)| *k).collect();
    let mut map = serde_json::Map::new();
    for (k, v) in props {
        map.insert(k.to_string(), v);
    }
    json!({
        "type": "object",
        "description": desc,
        "properties": Value::Object(map),
        "required": required,
        "additionalProperties": false
    })
}

/// JSON schema of the tool input (strict mode: every property required, no numeric bounds;
/// ranges are given in the descriptions and enforced by clamping in the plugin).
pub fn tool_schema() -> Value {
    let comp = |desc: &str, th: &str, ra: &str, at: &str, re: &str| {
        obj(
            desc,
            vec![
                ("enabled", boolean("module on/off")),
                ("threshold_db", num(th)),
                ("ratio", num(ra)),
                ("attack_ms", num(at)),
                ("release_ms", num(re)),
                ("makeup_db", num("make-up gain in dB, -6..24")),
                ("mix_pct", num("dry/wet in percent, 0..100 (100 = normal, lower = parallel compression)")),
            ],
        )
    };
    obj(
        "Complete VoxChain configuration",
        vec![
            ("name", json!({"type": "string", "description": "short catchy chain name, max 32 characters, user's language"})),
            ("explanation", json!({"type": "string", "description": "3-6 short plain-text sentences in the user's language (default German): what you built and why plus 1-2 tips"})),
            (
                "external_plugins",
                json!({
                    "type": "array",
                    "description": "the user's own plugins to add in the FL mixer next to VoxChain (at most 4); empty unless <own_plugins> is given and a plugin really helps",
                    "items": obj(
                        "one of the user's own plugins",
                        vec![
                            ("plugin", json!({"type": "string", "description": "exact name from <own_plugins>"})),
                            ("slot", enum_schema("before/after = FL mixer insert slot above/below VoxChain; pre/mid/post = VoxChain's own plugin slots (VST3 only)", Slot::names())),
                            ("replaces", enum_schema("VoxChain module this plugin takes over (that module must be disabled), or none", Replaces::names())),
                            ("settings", json!({"type": "string", "description": "short German settings for this plugin, max ~200 characters"})),
                        ],
                    )
                }),
            ),
            ("input_gain_db", num("input trim in dB, -24..24")),
            (
                "gate",
                obj(
                    "noise gate",
                    vec![
                        ("enabled", boolean("module on/off")),
                        ("threshold_db", num("open threshold in dBFS, -80..-10")),
                        ("range_db", num("attenuation when closed in dB, 0..80")),
                        ("attack_ms", num("0.1..25 ms")),
                        ("hold_ms", num("0..300 ms")),
                        ("release_ms", num("10..1000 ms")),
                    ],
                ),
            ),
            (
                "tune",
                obj(
                    "pitch correction",
                    vec![
                        ("enabled", boolean("module on/off")),
                        ("key", enum_schema("root note of the song's key", Key::names())),
                        ("scale", enum_schema("scale; chromatic works in any key", Scale::names())),
                        ("retune_ms", num("retune speed 0..200 ms, 0 = instant hard-tune")),
                        ("strength_pct", num("correction amount 0..100 %")),
                        ("humanize_pct", num("0..100 %: held notes are retuned more slowly and keep their vibrato; 0 = every note snaps")),
                        ("flex_pct", num("0..100 %: only correct near the note, slides and bends stay free; 0 = classic")),
                        ("pitch_semi", num("transpose -12..12 semitones (0 = off); needs the module on, correction can be 0 %")),
                        ("formant_semi", num("formant shift -5..5 semitones (0 = off): + smaller/brighter, - bigger/darker voice")),
                    ],
                ),
            ),
            (
                "eq",
                obj(
                    "clean-up EQ",
                    vec![
                        ("enabled", boolean("module on/off")),
                        ("hpf_hz", num("low cut 20..800 Hz")),
                        ("hpf_slope", enum_schema("low cut slope", Slope::names())),
                        ("lpf_hz", num("high cut 2000..20000 Hz, 20000 = off")),
                        ("mud_hz", num("bell 1 frequency 120..1000 Hz")),
                        ("mud_db", num("bell 1 gain -15..6 dB")),
                        ("mud_q", num("bell 1 Q 0.3..5")),
                        ("mid_hz", num("bell 2 frequency 500..5000 Hz")),
                        ("mid_db", num("bell 2 gain -15..6 dB")),
                        ("mid_q", num("bell 2 Q 0.3..5")),
                        ("analog_pct", num("0..100 %: harmonics on boosted bells like an analog EQ; 0 = clean")),
                    ],
                ),
            ),
            (
                "deesser",
                obj(
                    "split-band de-esser",
                    vec![
                        ("enabled", boolean("module on/off")),
                        ("freq_hz", num("split frequency 3000..12000 Hz")),
                        ("threshold_db", num("-60..0 dBFS")),
                        ("range_db", num("max reduction 0..20 dB")),
                    ],
                ),
            ),
            ("comp1", comp("FET-style fast peak compressor", "-60..0 dBFS", "1..20", "0.05..50 ms", "10..1000 ms")),
            ("comp2", comp("opto-style smooth leveling compressor", "-60..0 dBFS", "1..10", "1..100 ms", "30..3000 ms")),
            (
                "saturation",
                obj(
                    "saturation / distortion",
                    vec![
                        ("enabled", boolean("module on/off")),
                        ("mode", enum_schema("character", SatType::names())),
                        ("drive_db", num("0..30 dB")),
                        ("mix_pct", num("0..100 %")),
                    ],
                ),
            ),
            (
                "tone",
                obj(
                    "tone EQ",
                    vec![
                        ("enabled", boolean("module on/off")),
                        ("low_hz", num("low shelf 50..500 Hz")),
                        ("low_db", num("low shelf gain -12..12 dB")),
                        ("presence_hz", num("presence bell 1000..8000 Hz")),
                        ("presence_db", num("presence gain -12..12 dB")),
                        ("presence_q", num("presence Q 0.3..4")),
                        ("air_hz", num("air shelf 5000..20000 Hz")),
                        ("air_db", num("air shelf gain -6..15 dB")),
                        ("analog_pct", num("0..100 %: harmonics on boosts like an analog EQ (low shelf warmth, presence bite, air sheen); 0 = clean")),
                    ],
                ),
            ),
            (
                "doubler",
                obj(
                    "artificial double / stereo width",
                    vec![
                        ("enabled", boolean("module on/off")),
                        ("amount_pct", num("level of the doubles 0..100 %")),
                        ("width_pct", num("stereo spread 0..100 %")),
                        ("delay_ms", num("5..45 ms")),
                        ("detune_cents", num("0..30 cents")),
                    ],
                ),
            ),
            (
                "delay",
                obj(
                    "tempo-synced stereo delay with ducking",
                    vec![
                        ("enabled", boolean("module on/off")),
                        ("sync", enum_schema("note value (D = dotted, T = triplet) or free", DelaySync::ALL.iter().map(|d| d.as_str()).collect())),
                        ("time_ms", num("10..2000 ms, only used when sync = free")),
                        ("feedback_pct", num("0..95 %")),
                        ("mix_pct", num("wet level 0..100 %")),
                        ("pingpong", boolean("bounce echoes left/right")),
                        ("hpf_hz", num("echo low cut 20..2000 Hz")),
                        ("lpf_hz", num("echo high cut 1000..20000 Hz")),
                        ("duck_pct", num("duck echoes while the vocal plays 0..100 %")),
                    ],
                ),
            ),
            (
                "reverb",
                obj(
                    "algorithmic reverb with ducking",
                    vec![
                        ("enabled", boolean("module on/off")),
                        ("size_pct", num("room size 0..100 %")),
                        ("decay_s", num("decay time 0.2..10 s")),
                        ("predelay_ms", num("0..200 ms")),
                        ("damping_hz", num("high frequency damping 1000..20000 Hz")),
                        ("hpf_hz", num("reverb low cut 20..1500 Hz")),
                        ("mix_pct", num("wet level 0..100 %")),
                        ("width_pct", num("0..100 %")),
                        ("duck_pct", num("0..100 %")),
                    ],
                ),
            ),
            (
                "limiter",
                obj(
                    "final peak limiter",
                    vec![
                        ("enabled", boolean("module on/off")),
                        ("drive_db", num("0..18 dB")),
                        ("ceiling_db", num("-12..0 dBFS")),
                        ("release_ms", num("5..500 ms")),
                    ],
                ),
            ),
            ("output_gain_db", num("output trim -24..12 dB")),
        ],
    )
}

pub fn tool_definition() -> Value {
    json!({
        "name": TOOL_NAME,
        "description": "Applies a complete vocal chain to the VoxChain plugin in FL Studio. Every module and every parameter must be given; values are in real units (dB, Hz, ms, %, seconds) and are clamped to the ranges listed in the field descriptions. Call it exactly once per request with the full configuration that best matches what the user wants to hear.",
        "strict": true,
        "input_schema": tool_schema()
    })
}

pub const BEAT_FIT_PROMPT: &str =
    "Pass die Vocal-Chain an meinen Beat an, damit die Stimme richtig im Mix sitzt (Pegel, Präsenz, Tonart, Raum). Behalte den Grundsound der aktuellen Chain bei.";

fn describe_analysis(a: &AnalysisResult) -> String {
    let mut s = String::new();
    if a.vocal_present {
        s.push_str(&format!(
            "VOCAL INPUT: measured over {:.0} s of active vocal (input gain at that time: {:+.1} dB): active RMS {:.1} dBFS, loud parts {:.1} dBFS, peak {:.1} dBFS, noise floor between phrases {:.1} dBFS.\nVocal band energy relative to its total (dB):",
            a.active_seconds, a.input_gain_db, a.active_rms_db, a.loud_db, a.peak_db, a.noise_floor_db
        ));
        for (i, v) in a.bands_db.iter().enumerate() {
            if let Some(name) = BAND_NAMES.get(i) {
                s.push_str(&format!(" {name}: {v:.1};"));
            }
        }
        if let (Some(lo), Some(md), Some(hi)) = (a.note_low, a.note_median, a.note_high) {
            s.push_str(&format!(" Sung range: {} to {} (median {}).", note_name(lo), note_name(hi), note_name(md)));
        }
        if let Some(k) = &a.key {
            s.push_str(&format!(
                " Key estimated from the vocal alone: {k} (confidence {:.0} %).",
                a.key_confidence * 100.0
            ));
        }
    } else {
        s.push_str("VOCAL INPUT: no vocal was playing during the analysis (no vocal statistics).");
    }
    match &a.beat {
        Some(b) => {
            s.push_str(&format!(
                "\nBEAT (sidechain): {:.0} s analysed, RMS {:.1} dBFS, peak {:.1} dBFS, crest {:.1} dB, spectral centroid {:.0} Hz. Beat band balance relative to its total (dB):",
                b.active_seconds, b.rms_db, b.peak_db, b.crest_db, b.centroid_hz
            ));
            for (i, v) in b.bands_db.iter().enumerate() {
                if let Some((_, name)) = FIT_BANDS.get(i) {
                    s.push_str(&format!(" {name}: {v:.1};"));
                }
            }
            if let Some(k) = &b.key {
                s.push_str(&format!(" Beat key estimate: {k} (confidence {:.0} %).", b.key_confidence * 100.0));
            }
        }
        None => s.push_str("\nBEAT: not connected to the sidechain input (no beat data)."),
    }
    if let Some(f) = &a.fit {
        s.push_str(&format!(
            "\nVOCAL vs BEAT while both play ({:.0} s, measured at the plugin output with output_gain_db {:+.1}): vocal RMS {:.1} dBFS vs beat {:.1} dBFS. Per band, vocal / beat in dB (difference):",
            f.seconds, f.output_gain_db, f.vocal_rms_db, f.beat_rms_db
        ));
        for i in 0..FIT_BANDS.len().min(f.vocal_bands_db.len()).min(f.beat_bands_db.len()) {
            let (v, b) = (f.vocal_bands_db[i], f.beat_bands_db[i]);
            s.push_str(&format!(" {}: {:.1} / {:.1} ({:+.1});", FIT_BANDS[i].1, v, b, v - b));
        }
        s.push_str(&format!(" Presence margin (1-4 kHz, vocal minus beat): {:+.1} dB.", f.presence_margin_db()));
    }
    s
}

/// The voice-only part of a stored analysis (levels left out: they belong to one recording).
fn describe_voice_profile(a: &AnalysisResult) -> String {
    let mut s = String::from("Tonal balance of the voice through the user's mic, band energy relative to its total (dB):");
    for (i, v) in a.bands_db.iter().enumerate() {
        if let Some(name) = BAND_NAMES.get(i) {
            s.push_str(&format!(" {name}: {v:.1};"));
        }
    }
    if let (Some(lo), Some(md), Some(hi)) = (a.note_low, a.note_median, a.note_high) {
        s.push_str(&format!(" Sung range: {} to {} (median {}).", note_name(lo), note_name(hi), note_name(md)));
    }
    s.push_str(&format!(
        " Room/mic noise between phrases was {:.0} dB below the active vocal.",
        (a.active_rms_db - a.noise_floor_db).max(0.0)
    ));
    s
}

pub fn build_user_message(req: &AiRequest) -> String {
    let current = serde_json::to_string(&req.current).unwrap_or_default();
    let mut m = String::new();
    m.push_str(&format!("<request>\n{}\n</request>\n\n", req.prompt.trim()));
    m.push_str(&format!(
        "<host>FL Studio tempo: {:.1} BPM, sample rate {:.0} Hz</host>\n\n",
        req.tempo, req.sample_rate
    ));
    m.push_str(&format!("<current_chain>\n{current}\n</current_chain>\n\n"));
    match &req.analysis {
        Some(a) => m.push_str(&format!("<input_analysis>\n{}\n</input_analysis>\n\n", describe_analysis(a))),
        None => m.push_str("<input_analysis>none (assume the reference level)</input_analysis>\n\n"),
    }
    if let Some(v) = &req.voice_profile {
        m.push_str(&format!("<voice_profile>\n{}\n</voice_profile>\n\n", describe_voice_profile(v)));
    }
    if let Some(list) = req.own_plugins_marked() {
        m.push_str(&format!("<own_plugins>\n{list}\n</own_plugins>\n\n"));
    }
    if !req.slot_plugins.is_empty() {
        m.push_str(&format!("<slot_plugins>\n{}\n</slot_plugins>\n\n", req.slot_plugins.join("; ")));
    }
    if !req.history.is_empty() {
        m.push_str("<session_history>\n");
        let start = req.history.len().saturating_sub(6);
        for (i, (p, n)) in req.history[start..].iter().enumerate() {
            m.push_str(&format!("{}. \"{}\" -> \"{}\"\n", i + 1, p, n));
        }
        m.push_str("</session_history>\n");
    }
    m
}

pub fn build_body(req: &AiRequest, web_search: bool, messages: &[Value]) -> Value {
    let mut tools = vec![];
    if web_search {
        tools.push(json!({ "type": "web_search_20250305", "name": "web_search", "max_uses": 3 }));
    }
    tools.push(tool_definition());
    json!({
        "model": req.config.model,
        "max_tokens": 16000,
        "system": [{ "type": "text", "text": SYSTEM_PROMPT, "cache_control": { "type": "ephemeral" } }],
        "tools": tools,
        "tool_choice": { "type": "auto" },
        "output_config": { "effort": req.config.effort },
        "messages": messages,
    })
}

// ---------------------------------------------------------------------------------------------
// Subscription mode: prompt for the Claude app + parsing the pasted answer
// ---------------------------------------------------------------------------------------------

const APP_RULES: &str = r#"SO FUNKTIONIERT DAS PLUGIN
Signalfluss (feste Reihenfolge, Mono-Vocal, Effekte stereo): input_gain → gate → tune → eq → deesser → comp1 (FET, schnell) → comp2 (Opto, weich) → saturation → tone → doubler → delay + reverb (parallel) → limiter → output_gain.
Pegel: Thresholds sind absolute dBFS nach input_gain. Ohne Analyse annehmen: aktive Vocals ca. −18 dBFS RMS, Peaks −8…−6 dBFS. Mit Analyse input_gain_db so setzen, dass der aktive RMS bei ca. −18 dBFS landet.

WERTE (Einheit, erlaubter Bereich, typisch)
- gate: threshold_db −80…−10 (6–10 dB über dem Rauschen), range_db 0…80, attack_ms 0.1…25, hold_ms 0…300, release_ms 10…1000
- tune: key C…B, scale chromatic/major/minor/harmonic_minor/major_pentatonic/minor_pentatonic, retune_ms 0…200 (0–5 = harter Robo-Snap, 8–25 = tight, 40+ = natürlich), strength_pct 0…100, humanize_pct 0…100 (gehaltene Töne werden langsamer korrigiert und behalten ihr Vibrato; 0 = alles snappt, 15–35 stark aber weich, 40–70 natürlich), flex_pct 0…100 (korrigiert nur nahe am Ton, Slides/Bends bleiben frei; 0 = klassisch, 20–50 natürlich). Tonart unbekannt → "chromatic". pitch_semi −12…12 (Transponieren, 0 = aus; Pitched-Up-Sound +2…+5), formant_semi −5…5 (0 = aus; + kleiner/heller, − größer/dunkler). Beide brauchen tune enabled; strength_pct 0 = nur Pitch-Shift ohne Korrektur.
- eq: hpf_hz 20…800 (Männerstimme 70–110, dünn/Ad-Libs 100–160), hpf_slope "12dB"/"24dB", lpf_hz 2000…20000 (20000 = aus), mud_hz 120…1000 / mud_db −15…6 / mud_q 0.3…5, mid_hz 500…5000 / mid_db −15…6 / mid_q 0.3…5, analog_pct 0…100 (Obertöne auf angehobenen Bändern wie ein Analog-EQ; 20–40 dezent, 50–70 dreckig)
- deesser: freq_hz 3000…12000 (m 5000–6500, w 6500–8500), threshold_db −60…0 (typ. −40…−28), range_db 0…20
- comp1 (FET): threshold_db −60…0, ratio 1…20, attack_ms 0.05…50, release_ms 10…1000, makeup_db −6…24, mix_pct 0…100 (laute Wörter 3–8 dB Reduktion)
- comp2 (Opto): threshold_db −60…0, ratio 1…10, attack_ms 1…100, release_ms 30…3000, makeup_db −6…24, mix_pct 0…100 (2–4 dB Reduktion)
- saturation: mode "warm"/"tape"/"crunch", drive_db 0…30 (3–8 dezent, 10–18 deutlich), mix_pct 0…100
- tone: low_hz 50…500 / low_db −12…12, presence_hz 1000…8000 / presence_db −12…12 / presence_q 0.3…4, air_hz 5000…20000 / air_db −6…15, analog_pct 0…100 (Obertöne auf Anhebungen: Low-Shelf Wärme, Präsenz Biss, Air Glanz; 20–40 dezent, 40–60 warm/vintage)
- doubler: amount_pct 0…100, width_pct 0…100, delay_ms 5…45, detune_cents 0…30
- delay: sync "free"/"1/2"/"1/4"/"1/4D"/"1/4T"/"1/8"/"1/8D"/"1/8T"/"1/16" (D = punktiert, T = triole), time_ms 10…2000 (nur bei free), feedback_pct 0…95, mix_pct 0…100 (typ. 8–25), pingpong true/false, hpf_hz 20…2000, lpf_hz 1000…20000, duck_pct 0…100
- reverb: size_pct 0…100, decay_s 0.2…10, predelay_ms 0…200, damping_hz 1000…20000, hpf_hz 20…1500, mix_pct 0…100 (typ. 8–20, verträumt 20–40), width_pct 0…100, duck_pct 0…100
- limiter: drive_db 0…18, ceiling_db −12…0 (typ. −1), release_ms 5…500
- input_gain_db −24…24, output_gain_db −24…12
Jedes Modul hat "enabled" (true/false).

BEI ARTISTS: Überleg, wie deren Vocals typischerweise produziert sind (Tuning-Stärke, Helligkeit/Air, Verzerrung, Doubles/Breite, Delay/Hall, Lo-Fi). Wenn du dir unsicher bist und Websuche hast, recherchier kurz. Nenn es eine von ihnen inspirierte Chain, nicht ihr echtes Preset.
MIT BEAT-ANALYSE (Abschnitt BEAT im Kontext): Tune-Key/Scale von der Beat-Tonart übernehmen, wenn sie mindestens 50 % sicher ist. Die VOCAL-vs-BEAT-Werte sind am Plugin-Ausgang gemessen (mit dem angegebenen output_gain_db): Ziel ist eine Präsenz-Marge (1–4 kHz, Vocal minus Beat) von ca. +3…+6 dB für Rap/Trap-Leads, +1…+3 dB für eingebettete, atmosphärische Vocals – output_gain_db um die Differenz ändern (Vocal-Fader in FL bleibt auf 0 dB). Wo der Beat dicht ist, Präsenz/Air leicht versetzt anheben und den De-Esser fest lassen; überschüssige Low-Mids (120–500 Hz) der Stimme kürzen; viel 808/Sub → höherer hpf (100–150 Hz); dichter Beat → kürzere Hall-/Delay-Fahnen, mehr Ducking.
MIT STIMMPROFIL: für Low-Cut, Mud, Präsenz/De-Esser-Frequenz und Tune nutzen, nicht für Pegel oder Thresholds.
BEI KORREKTUREN („mehr Hall“, „weniger Zischen“): von der aktuellen Chain ausgehen und nur das Nötige ändern.
MEINE PLUGINS (nur wenn oben im Kontext „Meine Plugins“ steht): VoxChain bleibt der Kern. Ein eigenes Plugin nur nehmen, wenn ich danach frage, wenn es etwas kann, was VoxChain nicht kann (Vocoder, Harmonizer, kreative Effekte, Multiband, Resonanzen – Pitch/Formant kann VoxChain selbst), oder wenn es für den Sound klar besser passt; höchstens 4. Nur Namen aus meiner Liste, genau so geschrieben. Übernimmt ein Plugin ein VoxChain-Modul, dieses Modul auf "enabled": false setzen und unter "replaces" eintragen. Die Plugins kommen als Inserts auf dieselbe Spur (keine Sends), also Dry/Wet passend einstellen. VoxChain kann VST3-Plugins (in der Liste mit [VST3] markiert) auch selbst laden: "slot": "pre" (direkt nach Input, mono), "mid" (nach Tone & Air, vor Double/Delay/Hall, mono) oder "post" (nach Delay/Hall, vor dem Limiter, stereo) – für VST3 bevorzugen. FL-eigene Plugins (Fruity …) nur "before"/"after".

ANTWORTFORMAT: genau EIN ```json-Codeblock mit ALLEN Feldern in derselben Struktur wie die aktuelle Chain, zusätzlich "name" (kurz, max. 32 Zeichen), "explanation" (3–6 kurze Sätze auf Deutsch, locker mit „du“: was du gebaut hast und warum, plus 1–2 Tipps) und "external_plugins": eine Liste wie [{"plugin": "Name aus meiner Liste", "slot": "before"/"after" (FL-Insert über/unter VoxChain) oder "pre"/"mid"/"post" (VoxChain-Slot), "replaces": "none" oder das ersetzte Modul (gate, tune, eq, deesser, comp1, comp2, saturation, tone, doubler, delay, reverb, limiter), "settings": "kurze Einstellungen auf Deutsch"}], leer [] wenn keins nötig ist. Außerhalb des Codeblocks gern ein, zwei Sätze."#;

/// The complete prompt the user pastes into the Claude app (subscription mode).
pub fn build_app_prompt(req: &AiRequest) -> String {
    let mut m = String::new();
    m.push_str("Hey Claude! Ich nutze das Vocal-Plugin „VoxChain AI“ in FL Studio. Bau mir bitte die passende Vocal-Chain und antworte mit genau einem ```json-Codeblock (Format unten). Ich kopiere den Block danach ins Plugin.\n\n");
    m.push_str("MEIN WUNSCH:\n");
    let p = req.prompt.trim();
    if p.is_empty() {
        m.push_str("(hier deinen Wunsch eintragen, z.B. „bau mir eine Chain im Stil von …“)\n\n");
    } else {
        m.push_str(p);
        m.push_str("\n\n");
    }
    m.push_str(&format!("KONTEXT:\n- FL-Studio-Tempo: {:.1} BPM\n", req.tempo));
    match &req.analysis {
        Some(a) => m.push_str(&format!("- Input-Analyse: {}\n", describe_analysis(a).replace('\n', " "))),
        None => m.push_str("- Input-Analyse: keine (Referenzpegel annehmen)\n"),
    }
    if let Some(v) = &req.voice_profile {
        m.push_str(&format!(
            "- Mein Stimmprofil (aus einer früheren Analyse, für Stimmlage und Klang, nicht für Pegel): {}\n",
            describe_voice_profile(v)
        ));
    }
    if let Some(list) = req.own_plugins_marked() {
        m.push_str(&format!("- Meine Plugins (in FL installiert): {list}\n"));
    }
    if !req.slot_plugins.is_empty() {
        m.push_str(&format!("- Schon in VoxChain-Slots geladen: {}\n", req.slot_plugins.join("; ")));
    }
    if !req.history.is_empty() {
        let start = req.history.len().saturating_sub(5);
        let items: Vec<String> = req.history[start..]
            .iter()
            .map(|(p, n)| format!("„{p}“ → {n}"))
            .collect();
        m.push_str(&format!("- Bisherige Wünsche: {}\n", items.join("; ")));
    }
    m.push_str("\nAKTUELLE CHAIN (Startpunkt):\n```json\n");
    m.push_str(&serde_json::to_string_pretty(&req.current).unwrap_or_default());
    m.push_str("\n```\n\n");
    m.push_str(APP_RULES);
    m.push('\n');
    m
}

/// Finds the JSON object in a pasted Claude answer (code block or raw JSON).
fn extract_json(text: &str) -> Option<Value> {
    // 1) fenced code blocks
    let mut rest = text;
    while let Some(start) = rest.find("```") {
        let after = &rest[start + 3..];
        let Some(end) = after.find("```") else { break };
        let mut block = &after[..end];
        if let Some(nl) = block.find('\n') {
            let first = block[..nl].trim();
            if first.is_empty() || first.chars().all(|c| c.is_ascii_alphabetic()) {
                block = &block[nl + 1..];
            }
        }
        if let Ok(v) = serde_json::from_str::<Value>(block.trim()) {
            if v.is_object() {
                return Some(v);
            }
        }
        rest = &after[end + 3..];
    }
    // 2) outermost braces
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    if end <= start {
        return None;
    }
    let raw = &text[start..=end];
    if let Some(v) = serde_json::from_str::<Value>(raw).ok().filter(|v| v.is_object()) {
        return Some(v);
    }
    // only if strict parsing fails: an editor may have turned the JSON quotes into typographic
    // ones (German „…“ inside string values must stay untouched, hence this order)
    let cleaned = raw.replace(['“', '”', '„'], "\"");
    serde_json::from_str::<Value>(&cleaned).ok().filter(|v| v.is_object())
}

/// Merges `patch` into `base` for keys that exist in `base` (with light type coercion).
fn merge_known(base: &mut Value, patch: &Value) {
    let (Some(b), Some(p)) = (base.as_object_mut(), patch.as_object()) else { return };
    for (k, pv) in p {
        let Some(bv) = b.get_mut(k) else { continue };
        match (bv.is_object(), pv) {
            (true, Value::Object(_)) => merge_known(bv, pv),
            (true, _) => {}
            (false, Value::String(sv)) if bv.is_number() => {
                if let Ok(f) = sv.trim().replace(',', ".").parse::<f64>() {
                    *bv = json!(f);
                }
            }
            (false, Value::String(sv)) if bv.is_boolean() => {
                let t = sv.trim().to_lowercase();
                *bv = Value::Bool(matches!(t.as_str(), "true" | "an" | "on" | "ja" | "yes" | "1"));
            }
            (false, v) => *bv = v.clone(),
        }
    }
}

/// Parses a chain pasted from the Claude app. Missing fields keep their current value, so
/// partial answers ("only the reverb changed") work too.
pub fn parse_pasted_chain(text: &str, current: &Settings) -> Result<ChainSpec, String> {
    let v = extract_json(text).ok_or(
        "In der Zwischenablage ist keine VoxChain-Chain. Kopier den kompletten ```json-Block aus der Claude-Antwort.",
    )?;
    let obj = v.as_object().unwrap();
    // accept {"settings": {...}} wrappers too
    let patch = obj.get("settings").filter(|s| s.is_object()).unwrap_or(&v);
    let mut base = serde_json::to_value(current).map_err(|e| e.to_string())?;
    let before = base.clone();
    merge_known(&mut base, patch);
    let has_plugins = obj.get("external_plugins").and_then(|x| x.as_array()).map(|a| !a.is_empty()).unwrap_or(false);
    if base == before && !obj.contains_key("name") && !has_plugins {
        return Err("Der eingefügte Text enthält keine bekannten VoxChain-Einstellungen.".into());
    }
    let settings: Settings = serde_json::from_value(base).map_err(|e| format!("Chain konnte nicht gelesen werden: {e}"))?;
    let name = obj
        .get("name")
        .and_then(|n| n.as_str())
        .map(|s| s.chars().take(40).collect::<String>())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Chain aus der Claude-App".to_string());
    let explanation = obj.get("explanation").and_then(|e| e.as_str()).unwrap_or("").to_string();
    let external_plugins = obj
        .get("external_plugins")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(parse_step).take(MAX_EXTERNAL).collect())
        .unwrap_or_default();
    Ok(ChainSpec { name, explanation, external_plugins, settings }.sanitized())
}

/// One entry of "external_plugins" from a pasted answer, tolerant to small format drift.
fn parse_step(v: &Value) -> Option<ExternalStep> {
    let o = v.as_object()?;
    let plugin = o.get("plugin").or_else(|| o.get("name"))?.as_str()?.trim().to_string();
    if plugin.is_empty() {
        return None;
    }
    let text = |k: &str| o.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let settings = match o.get("settings") {
        Some(Value::String(s)) => s.clone(),
        // a settings object instead of a sentence: "Key: A, Retune: 0"
        Some(Value::Object(m)) => m
            .iter()
            .map(|(k, v)| format!("{k}: {}", v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())))
            .collect::<Vec<_>>()
            .join(", "),
        _ => String::new(),
    };
    Some(ExternalStep {
        plugin,
        slot: Slot::parse_loose(&text("slot")).unwrap_or_default(),
        replaces: Replaces::from_str_ci(&text("replaces")).unwrap_or_default(),
        settings,
    })
}

// ---------------------------------------------------------------------------------------------
// Response handling
// ---------------------------------------------------------------------------------------------

#[derive(Default, Debug)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cache_write: u64,
    pub cache_read: u64,
    pub searches: u32,
}

impl Usage {
    fn add(&mut self, v: &Value) {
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

/// Extracts the chain (if the tool was called) and any text from a Messages API response.
pub fn parse_response(resp: &Value) -> Result<(Option<ChainSpec>, String), String> {
    let (spec, text, _) = parse_response_full(resp)?;
    Ok((spec, text))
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
                spec = Some(s.sanitized());
            }
            _ => {}
        }
    }
    Ok((spec, text.trim().to_string(), sources))
}

fn friendly_http_error(status: u16, body: &str) -> String {
    let msg = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.get("error").and_then(|e| e.get("message")).and_then(|m| m.as_str()).map(|s| s.to_string()))
        .unwrap_or_else(|| body.chars().take(200).collect());
    match status {
        401 => "API-Key ungültig. Prüfe ihn in den Einstellungen (⚙).".to_string(),
        403 => format!("Zugriff verweigert: {msg}"),
        404 => format!("Modell nicht gefunden: {msg}"),
        413 => "Anfrage zu groß.".to_string(),
        429 => "Rate-Limit erreicht – warte kurz und versuch's nochmal.".to_string(),
        500 | 502 | 503 | 504 | 529 => "Claude ist gerade überlastet – versuch es gleich nochmal.".to_string(),
        _ => format!("API-Fehler {status}: {msg}"),
    }
}

/// The API endpoint (overridable for local testing with a mock server).
fn api_url() -> String {
    std::env::var("VOXCHAIN_API_URL").unwrap_or_else(|_| API_URL.to_string())
}

fn post(agent: &ureq::Agent, key: &str, body: &Value) -> Result<(u16, String), String> {
    let resp = agent
        .post(&api_url())
        .header("x-api-key", key)
        .header("anthropic-version", API_VERSION)
        .header("content-type", "application/json")
        .send_json(body)
        .map_err(|e| format!("Keine Verbindung zu Claude: {e}"))?;
    let status = resp.status().as_u16();
    let text = resp
        .into_body()
        .with_config()
        .limit(20 * 1024 * 1024)
        .read_to_string()
        .map_err(|e| format!("Antwort konnte nicht gelesen werden: {e}"))?;
    Ok((status, text))
}

pub fn run_request(req: &AiRequest) -> Result<AiOutcome, String> {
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
            .timeout_global(Some(Duration::from_secs(240)))
            .http_status_as_error(false)
            .tls_config(ureq::tls::TlsConfig::builder().root_certs(roots).build())
            .build()
            .into()
    };
    let mut agent = make_agent(true);
    let mut tried_fallback = false;

    let mut web_search = req.config.web_search;
    let first_user = json!({ "role": "user", "content": build_user_message(req) });
    let mut messages = vec![first_user.clone()];
    let mut usage = Usage::default();
    let mut text_acc = String::new();
    let mut sources: Vec<(String, String)> = Vec::new();

    for _round in 0..5 {
        let body = build_body(req, web_search, &messages);
        let (status, text) = match post(&agent, &key, &body) {
            Ok(r) => r,
            Err(e) if !tried_fallback && e.to_lowercase().contains("certificate") => {
                tried_fallback = true;
                agent = make_agent(false);
                post(&agent, &key, &body)?
            }
            Err(e) => return Err(e),
        };
        if status == 400 && web_search && text.to_lowercase().contains("web search") {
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
                // long-running server tool turn: send the paused assistant message back unchanged
                let content = v.get("content").cloned().unwrap_or(Value::Array(vec![]));
                messages.truncate(1);
                messages.push(json!({ "role": "assistant", "content": content }));
                continue;
            }
            "max_tokens" => return Err("Die Antwort wurde abgeschnitten (max_tokens). Bitte nochmal versuchen.".into()),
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

/// Snap a stored UI size to the nearest offered one (1.0 for garbage).
pub fn sane_zoom(z: f32) -> f32 {
    if !z.is_finite() {
        return 1.0;
    }
    *UI_ZOOMS.iter().min_by(|a, b| (*a - z).abs().partial_cmp(&(*b - z).abs()).unwrap()).unwrap()
}

#[cfg(test)]
mod tests {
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
        let c = u.cost("claude-sonnet-5-5");
        assert!(c > 0.0 && c < 0.05, "{c}");
    }

    /// Real network check against api.anthropic.com with a deliberately invalid key:
    /// verifies TLS, headers and the 401 error path. Run with `--ignored`.
    #[test]
    #[ignore]
    fn live_invalid_key_is_reported() {
        let req = AiRequest {
            prompt: "test".into(),
            current: Settings::default(),
            tempo: 120.0,
            sample_rate: 48000.0,
            analysis: None,
            history: vec![],
            config: Config { api_key: "sk-ant-api03-invalid-key-for-connectivity-test".into(), ..Default::default() },
            slot_plugins: vec![],
            vst3_names: vec![],
            voice_profile: None,
        };
        let err = run_request(&req).unwrap_err();
        eprintln!("error message: {err}");
        assert!(err.contains("API-Key ungültig"), "{err}");
    }

    #[test]
    fn app_prompt_contains_everything() {
        let req = AiRequest {
            prompt: "bau mir eine lucy bedroque chain".into(),
            current: Settings::default(),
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
        assert!(p.len() < 12000, "prompt too long: {}", p.len());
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
            current: Settings::default(),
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
            current: Settings::default(),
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
        assert_eq!(body["model"], "claude-sonnet-5-5");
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
        let mut config = Config::default();
        config.my_plugins = vec!["Auto-Tune Pro".into(), "Fruity Limiter".into()];
        let mut req = AiRequest {
            prompt: "mach mir eine che chain mit meinem autotune".into(),
            current: Settings::default(),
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
}

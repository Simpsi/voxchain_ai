//! Claude API integration: turns a sentence like "bau mir eine Lucy-Bedroque-Chain" into a
//! complete [`ChainSpec`]. Runs on a background thread, never on the audio thread.

use crate::dsp::analyzer::{note_name, AnalysisResult, BAND_NAMES};
use crate::dsp::mix::FIT_BANDS;
use crate::mic::MicCurve;
use crate::model::{ranges, AnalogType, ChainSpec, DelayMode, DelaySync, ExternalStep, FxRate, FxType, Key, Replaces, SatType, Scale, Settings, Slope, Slot, MAX_EXTERNAL};
use crate::plugins;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::BufRead;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub use crate::plugins::names_match;

pub const API_URL: &str = "https://api.anthropic.com/v1/messages";
pub const API_VERSION: &str = "2026-10-21";
pub const TOOL_NAME: &str = "set_vocal_chain";
/// Output budget per API call (thinking included).
pub const MAX_TOKENS: u32 = 32000;
/// One whole request (all rounds) may take this long.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(600);

/// Models offered in the settings, with (input, output) USD per million tokens for the
/// cost estimate shown after each request.
pub const MODELS: &[(&str, &str, f64, f64)] = &[
    ("claude-sonnet-5-6", "Sonnet 5.6 (empfohlen)", 2.0, 10.0),
    ("claude-opus-5-6", "Opus 5.6 (beste Qualität)", 4.0, 20.0),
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
    /// The API key (in memory). On disk it is stored encrypted for the Windows user
    /// (`api_key_protected`); plain text only where the OS offers no protection.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub api_key: String,
    /// the API key encrypted with DPAPI for the current Windows user (base64)
    #[serde(skip_serializing_if = "String::is_empty")]
    api_key_protected: String,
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
    /// correction for the user's mic and room, new instances start with it
    pub mic_profile: Option<MicProfile>,
    /// the key came from the `ANTHROPIC_API_KEY` environment variable: used, never saved
    #[serde(skip)]
    env_key: Option<String>,
    /// A problem found while loading (damaged file moved aside, key not decryptable), for the
    /// GUI to show once (take it with `.take()`).
    #[serde(skip)]
    pub load_warning: Option<String>,
}

/// A saved vocal analysis ("Stimmprofil"): range and tonal balance of voice + mic.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceProfile {
    /// unix time (s)
    pub saved_at: u64,
    pub analysis: AnalysisResult,
}

/// The saved "Mikro-Profil".
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MicProfile {
    /// unix time (s)
    pub saved_at: u64,
    pub curve: MicCurve,
}

impl MicProfile {
    pub fn new(curve: MicCurve) -> Self {
        Self { saved_at: unix_now(), curve }
    }

    pub fn date(&self) -> String {
        date_text(self.saved_at)
    }
}

/// "27.11.2026"
fn date_text(unix: u64) -> String {
    let days = (unix / 86_400) as i64;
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

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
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
        Some(VoiceProfile { saved_at: unix_now(), analysis })
    }

    /// "27.11.2026"
    pub fn date(&self) -> String {
        date_text(self.saved_at)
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
            api_key_protected: String::new(),
            model: MODELS[0].0.to_string(),
            web_search: true,
            effort: "medium".to_string(),
            my_plugins: Vec::new(),
            use_my_plugins: true,
            ui_zoom: 1.0,
            voice_profile: None,
            mic_profile: None,
            env_key: None,
            load_warning: None,
        }
    }
}

impl Config {
    pub fn path() -> Option<std::path::PathBuf> {
        dirs::config_dir().map(|d| d.join("VoxChain").join("config.json"))
    }

    /// Loads the settings. Never fails: a missing file gives the defaults, a damaged one is moved
    /// aside as `config.json.broken` (see `load_warning`) so the next save cannot silently wipe
    /// the key, the plugin list and the voice profile.
    pub fn load() -> Self {
        let mut c = Self::path().map(|p| Self::load_from(&p)).unwrap_or_default();
        if c.api_key.trim().is_empty() {
            if let Ok(k) = std::env::var("ANTHROPIC_API_KEY") {
                let k = k.trim().to_string();
                if !k.is_empty() {
                    c.api_key = k.clone();
                    c.env_key = Some(k);
                }
            }
        }
        c
    }

    fn load_from(p: &Path) -> Self {
        let bytes = match std::fs::read(p) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Config::default(),
            Err(e) => {
                return Config {
                    load_warning: Some(format!("Einstellungen konnten nicht gelesen werden: {e}")),
                    ..Default::default()
                }
            }
        };
        let text = String::from_utf8_lossy(&bytes);
        let mut c = match parse_config(strip_bom(&text)) {
            Ok((c, bad)) if bad.is_empty() => c,
            Ok((mut c, bad)) => {
                let _ = std::fs::copy(p, broken_path(p));
                c.load_warning = Some(format!(
                    "Einstellungen teilweise beschädigt ({} ignoriert) – das Original liegt als config.json.broken daneben.",
                    bad.join(", ")
                ));
                c
            }
            Err(_) => {
                let _ = std::fs::rename(p, broken_path(p));
                return Config {
                    load_warning: Some(
                        "Die Einstellungen (config.json) waren beschädigt und wurden zurückgesetzt – die alte Datei liegt als config.json.broken daneben."
                            .into(),
                    ),
                    ..Default::default()
                };
            }
        };
        c.model = current_model(&c.model).to_string();
        c.ui_zoom = sane_zoom(c.ui_zoom);
        if !c.api_key_protected.is_empty() {
            match unprotect_secret(&c.api_key_protected) {
                Some(k) if c.api_key.trim().is_empty() => c.api_key = k,
                Some(_) => {}
                None => {
                    c.load_warning.get_or_insert_with(|| {
                        "Der gespeicherte API-Key ließ sich nicht entschlüsseln (anderer Windows-Benutzer oder PC?) – bitte neu eingeben.".into()
                    });
                }
            }
        }
        // a key stored in plain text by an older version: store it encrypted right away
        if !c.api_key.trim().is_empty() && c.api_key_protected.is_empty() && cfg!(windows) {
            let _ = c.save_to(p);
        }
        c
    }

    /// Only the mic profile, for a new instance (off and flat without one).
    pub fn load_mic() -> MicCurve {
        Self::path().map(|p| Self::load_mic_from(&p)).unwrap_or_default()
    }

    fn load_mic_from(p: &Path) -> MicCurve {
        std::fs::read_to_string(p)
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(strip_bom(&s)).ok())
            .and_then(|v| serde_json::from_value::<MicProfile>(v.get("mic_profile")?.clone()).ok())
            .map(|m| MicCurve { on: true, ..m.curve.sanitized() })
            .unwrap_or_default()
    }

    /// Only the UI size, for creating the editor state.
    pub fn load_zoom() -> f32 {
        sane_zoom(
            Self::path()
                .and_then(|p| std::fs::read_to_string(p).ok())
                .and_then(|s| serde_json::from_str::<serde_json::Value>(strip_bom(&s)).ok())
                .and_then(|v| v.get("ui_zoom").and_then(|z| z.as_f64()))
                .unwrap_or(1.0) as f32,
        )
    }

    pub fn save(&self) -> Result<(), String> {
        let p = Self::path().ok_or("Kein Konfigurationsordner gefunden")?;
        self.save_to(&p)
    }

    /// Writes atomically (temp file + rename). The key is written encrypted (Windows), never
    /// when it came from the environment.
    fn save_to(&self, p: &Path) -> Result<(), String> {
        let mut disk = self.clone();
        disk.api_key_protected.clear();
        let key = self.api_key.trim();
        if key.is_empty() || self.env_key.as_deref() == Some(key) {
            disk.api_key.clear();
        } else if let Some(enc) = protect_secret(key) {
            disk.api_key.clear();
            disk.api_key_protected = enc;
        }
        let s = serde_json::to_string_pretty(&disk).map_err(|e| e.to_string())?;
        write_atomic(p, s.as_bytes())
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
        // by characters: a pasted key may contain non-ASCII junk (byte slicing would panic)
        let k: Vec<char> = self.api_key.trim().chars().collect();
        if k.len() < 12 {
            return "—".into();
        }
        let head: String = k[..7].iter().collect();
        let tail: String = k[k.len() - 4..].iter().collect();
        format!("{head}…{tail}")
    }
}

/// `config.json` -> `config.json.broken`
fn broken_path(p: &Path) -> std::path::PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".broken");
    s.into()
}

/// Text without a leading UTF-8 byte order mark (Notepad adds one).
pub(crate) fn strip_bom(s: &str) -> &str {
    s.strip_prefix('\u{feff}').unwrap_or(s)
}

/// Parses config JSON. Values of the wrong type are left out (named in the second result)
/// instead of losing the whole file; `Err` only for text that is no JSON object at all.
fn parse_config(text: &str) -> Result<(Config, Vec<String>), String> {
    let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    if let Ok(c) = serde_json::from_value::<Config>(v.clone()) {
        return Ok((c, Vec::new()));
    }
    let Value::Object(map) = v else { return Err("kein JSON-Objekt".into()) };
    let mut good = serde_json::Map::new();
    let mut bad = Vec::new();
    for (k, val) in map {
        let mut one = serde_json::Map::new();
        one.insert(k.clone(), val.clone());
        if serde_json::from_value::<Config>(Value::Object(one)).is_ok() {
            good.insert(k, val);
        } else {
            bad.push(k);
        }
    }
    let c = serde_json::from_value(Value::Object(good)).map_err(|e| e.to_string())?;
    Ok((c, bad))
}

/// Writes `data` to `path` through a temporary file next to it, so a crash or a second plugin
/// instance saving at the same time never leaves a half-written file.
pub(crate) fn write_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}-{n}.tmp", std::process::id()));
    let tmp = std::path::PathBuf::from(tmp);
    std::fs::write(&tmp, data).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })
}

/// The API key encrypted for the current Windows user (DPAPI), base64. `None` where there is no
/// such protection (other systems) or it failed: the caller then stores the key as before.
#[cfg(windows)]
fn protect_secret(plain: &str) -> Option<String> {
    use base64::Engine;
    dpapi::protect(plain.as_bytes()).map(|b| base64::engine::general_purpose::STANDARD.encode(b))
}

#[cfg(not(windows))]
fn protect_secret(_plain: &str) -> Option<String> {
    None
}

#[cfg(windows)]
fn unprotect_secret(stored: &str) -> Option<String> {
    use base64::Engine;
    let raw = base64::engine::general_purpose::STANDARD.decode(stored.trim()).ok()?;
    String::from_utf8(dpapi::unprotect(&raw)?).ok()
}

#[cfg(not(windows))]
fn unprotect_secret(_stored: &str) -> Option<String> {
    None
}

/// Windows Data Protection API: encryption bound to the logged-in Windows user.
#[cfg(windows)]
mod dpapi {
    use windows_sys::Win32::Foundation::{LocalFree, HLOCAL};
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    const ENTROPY: &[u8] = b"VoxChain AI API key";

    fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 }
    }

    /// Copies the output blob and frees it (DPAPI allocates it with LocalAlloc).
    fn take(ok: i32, out: CRYPT_INTEGER_BLOB) -> Option<Vec<u8>> {
        if out.pbData.is_null() {
            return None;
        }
        // SAFETY: on success DPAPI returns `cbData` valid bytes at `pbData`
        let v = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize) }.to_vec();
        // SAFETY: the buffer was allocated by DPAPI with LocalAlloc and is not used afterwards
        unsafe { LocalFree(out.pbData as HLOCAL) };
        (ok != 0).then_some(v)
    }

    pub fn protect(data: &[u8]) -> Option<Vec<u8>> {
        let (input, entropy) = (blob(data), blob(ENTROPY));
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        // SAFETY: all pointers are valid for the duration of the call (DPAPI only reads the inputs)
        let ok = unsafe {
            CryptProtectData(&input, std::ptr::null(), &entropy, std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        };
        take(ok, out)
    }

    pub fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
        let (input, entropy) = (blob(data), blob(ENTROPY));
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        // SAFETY: as above; no description is requested
        let ok = unsafe {
            CryptUnprotectData(&input, std::ptr::null_mut(), &entropy, std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        };
        take(ok, out)
    }
}

// ---------------------------------------------------------------------------------------------
// Request
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub struct AiRequest {
    pub prompt: String,
    /// The chain that is live now: settings plus its name, explanation and own plugins
    /// (refinements keep the name and the plugins, see REFINEMENTS in the system prompt).
    pub current: ChainSpec,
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

impl AiRequest {
    /// The own-plugin list for prompts: ranked for this request (named plugins and the current
    /// chain's plugins first), VST3 plugins marked with " [VST3]".
    fn own_plugins_marked(&self) -> Option<String> {
        if !self.config.use_my_plugins || self.config.my_plugins.is_empty() {
            return None;
        }
        let mut mentions = self.prompt.clone();
        for e in &self.current.external_plugins {
            mentions.push(' ');
            mentions.push_str(&e.plugin);
        }
        plugins::prompt_list_for(&self.config.my_plugins, &mentions, &self.vst3_names)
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

/// Stops a running request from another thread: closes its connection, so the API stops
/// writing (and charging for) an answer nobody reads.
#[derive(Default)]
pub struct Cancel {
    flag: AtomicBool,
    agent: Mutex<Option<ureq::Agent>>,
}

impl Cancel {
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::Release);
        if let Some(a) = self.agent.lock().take() {
            a.shutdown();
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::Acquire)
    }

    /// The agent the request runs on from now on.
    fn attach(&self, agent: &ureq::Agent) {
        let mut slot = self.agent.lock();
        if self.is_cancelled() {
            agent.clone().shutdown();
        } else {
            *slot = Some(agent.clone());
        }
    }
}

/// Shared job slot polled by the GUI.
#[derive(Clone)]
pub struct AiJob {
    pub status: Arc<Mutex<AiStatus>>,
    cancel: Arc<Cancel>,
}

impl Default for AiJob {
    fn default() -> Self {
        Self {
            status: Arc::new(Mutex::new(AiStatus::Idle)),
            cancel: Arc::new(Cancel::default()),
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
        let cancel = self.cancel.clone();
        std::thread::Builder::new()
            .name("voxchain-ai".into())
            .spawn(move || {
                let res = run_request(&req, &cancel);
                *status.lock() = AiStatus::Done(res);
            })
            .ok();
    }

    /// Stops the running request and drops its result; this job is ready for the next one.
    pub fn abort(&mut self) {
        self.cancel.cancel();
        *self = Self::default();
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
input_gain -> gate (with de-breath) -> tune -> eq (clean-up) -> deesser -> level (Auto-Level rider) -> comp1 (FET, fast) -> comp2 (opto, smooth) -> saturation -> tone (low shelf, presence, air) -> smooth (resonance suppressor) -> stack (pitched layers) -> doubler -> fx1 -> fx2 (creative effects) -> delay + reverb (parallel, delay also feeds the reverb a little) -> output_gain -> limiter. The stack layers skip the doubler but feed delay and reverb.

LEVEL REFERENCE: Thresholds are absolute dBFS measured after input_gain. Assume the vocal arrives with active RMS around -18 dBFS and peaks around -8 to -6 dBFS unless an input analysis says otherwise. The analysis measures the vocal AFTER the input gain that was active while it ran (stated in the analysis), so set input_gain_db = that gain + (-18 - measured active RMS), e.g. gain +6 dB and active RMS -21 dBFS -> +9 dB (the analysis also states the result). The noise floor moves by the same change: set the gate from the shifted floor and the compressor/de-esser thresholds relative to the normalised level. With no analysis keep the current input_gain_db and use thresholds that fit the reference level.

MODULE GUIDE (typical values, go outside them when a style calls for it):
- gate: removes room noise/bleed between phrases. threshold 6-10 dB above the noise floor (typ. -55..-40), range 10-25 dB (natural) or 40+ (hard), attack 0.5-3 ms, hold 20-80 ms, release 80-250 ms. Disable for clean studio recordings or when breaths are part of the vibe. breath_db (de-breath, works only with the gate on; range_db 0 = de-breath without gating): 6-12 for exposed vocals (clean/R&B leads, dry upfront rap, ballads), else 0.
- tune: real-time pitch correction modelled on Auto-Tune Pro, with a clean varispeed engine (no grainy artefacts). retune_ms 0-5 = hard robotic snap (modern trap/rage/underground melodic), 8-25 = tight but natural, 40-100 = gentle. strength_pct usually 100. humanize_pct: held notes are retuned more slowly so their vibrato and movement stay, short notes still snap at retune_ms (0 = every note snaps; 15-35 strong but smooth tune; 40-70 natural pop/R&B). flex_pct: correct only when the voice is near the note, so slides, scoops and bends pass untouched (0 = classic, always correct; 20-50 natural; 60-100 just gentle nudges). Hard robotic tune: humanize 0-10, flex 0. "Strong but smooth" melodic tune: retune 4-12, humanize 15-35, flex 0-20. Natural tuning: retune 15-40, humanize 30-60, flex 20-50. key/scale MUST match the beat. If the user gives the key, use it. If an analysis gives an estimated key you may use it but say in the explanation that it was estimated from the vocal and should be checked against the beat. Otherwise use scale "chromatic" (works in any key) and tell the user to set key/scale for the stronger effect. Keys are written with sharps only (C#, D#, F#, G#, A#). The modes dorian, phrygian, mixolydian and blues (minor blues scale) only when the beat or the user clearly calls for them; most beats are major or minor. pitch_semi shifts the output AFTER the correction (formants stay), so it moves the whole melody: +12/-12 (an octave) stays in key; any other value is only in key if the user sings that many semitones lower (higher for negative values), e.g. records with the FL project transposed down - then set tune.key to the beat key minus pitch_semi (beat A minor, pitch_semi +3 -> key F# minor) and say so in the explanation. Keep pitch_semi 0 unless the user asks for a transposed voice or an octave layer. For the small, bright pitched-up digicore/hyperpop voice that stays in key use formant_semi +1..+3 with pitch_semi 0 (or pitch_semi +12 for a chipmunk octave). formant_semi changes the voice character without changing pitch: +1..+3 smaller/younger/brighter, -1..-3 bigger/darker. Both need the tune module on; set strength_pct 0 for a pure pitch shift without correction. rec (low-latency monitoring mode for recording) is always false. reference_cents: tuning grid for beats that are not tuned to A440 (see BEAT FITTING), else 0.
- eq: hpf_hz 70-110 (deep male), 100-160 (female/thin/ad-libs), 24dB slope normally. lpf_hz 20000 = off; lower it only for darker/lo-fi/telephone effects (telephone: hpf 400-700 + lpf 2500-4000). mud_* bell: cut 2-5 dB around 200-450 Hz when boomy/boxy. mid_* bell: cut nasal/honky 800-1500 Hz, or gently boost 1-3 kHz for bite. analog_pct adds harmonics to boosted bells only (cuts stay clean): 20-40 subtle analog bite, 50-70 gritty/lo-fi, 0 for clean hi-fi.
- deesser: split-band, only the band above freq_hz is reduced. freq 5000-6500 (male), 6500-8500 (female). threshold -40..-28 at the reference level, range 4-10 dB (more for bright tuned/air-boosted vocals). relative true (normal): the threshold follows the level of the voice, so quiet esses are caught too; the same threshold values apply.
- level (Auto-Level): rides the vocal towards target_db before the compressors. Only when the vocal level varies a lot (quiet and loud parts, distance to the mic): target_db about -18, range_db 4-8, fast for rap, beat_follow_pct 0 unless a beat is on the sidechain. Otherwise off.
- comp1: FET-style peak compressor for catching transients. threshold so that loud words get 3-8 dB of reduction (about -22..-12 at the reference level), ratio 4-8 (12-20 for aggressive, in-your-face rap), attack 0.5-5 ms, release 40-150 ms, makeup_db roughly half the reduction, mix_pct 100 (or 40-70 for parallel compression).
- comp2: opto-style RMS leveler for a smooth, consistent vocal. threshold for 2-4 dB reduction (about -24..-16), ratio 2-4, attack 10-30 ms, release 200-800 ms (program dependent).
- saturation: warm = subtle tube harmonics, tape = soft + slightly darker top, crunch = hard clipping / distortion (rage, aggressive), fuzz = biased hard clip, buzzy and torn (rage, che-style digicore, hyperpop), bitcrush = lower bits (4-8 dirty, 10-16 subtle) and rate_hz (4000-12000 lo-fi) for lo-fi/hyperpop. drive_db 3-8 subtle, 10-18 obvious, 18-30 extreme. mix_pct below 100 for parallel grit; keep fuzz/bitcrush moderate (mix 25-50) so the words stay clear. tone_hz low-passes the saturation (6000-10000 tames fizz, 20000 = off).
- tone: low shelf 100-250 Hz (+ for warmth, - to thin out). presence bell 2500-5000 Hz for clarity and forwardness (avoid big boosts if harsh). air shelf 10000-16000 Hz, +2..+6 dB for an expensive, airy top (pair with enough de-essing). analog_pct makes the boosts sound like an analog EQ: harmonics from boosted bands (low shelf = warmth that also reads on small speakers, presence = bite, air = exciter-like sheen); 20-40 subtle and expensive, 40-60 warm/vintage, 0 for a clean modern top. Cuts stay clean.
- stack: two pitched copies of the lead (octave/fifth layers, in-key harmonies), level 0 = layer off. Digicore/hyperpop layered vocals: semi +12 and/or +7 with in_key on, levels 20-45 %, wide pans (+-50..100), hpf_hz 200-300, spread_ms 10-25. in_key snaps to the tune key/scale (tune must be on). Off for clean, natural or rap styles.
- doubler: artificial double/stereo spread. amount_pct 20-40 subtle width, 50-80 obvious double, width_pct 60-100, delay_ms 10-25, detune_cents 5-12.
- fx1 / fx2: two creative effects in series, off for normal leads; for ad-libs, effect lines, transitions, or when the user asks. kind: chorus (color = density), flanger and phaser (color = feedback; rate 1/2 to 2/1), wobble (pitch wobble), autopan and tremolo (color = hardness; 1/4 to 1/16), stutter (repeats a slice of length rate, amount = number of repeats; chops words, so only for effect lines), sweep (low-pass moves in tempo, color = resonance), phone (telephone band, color = dirt), robot (ring modulator, color = pitch; amount 40-70), ott (multiband up/down compression, dense and bright; amount 20-50, color = brightness), tapestop (slows to a halt after being switched on: leave it off, only for automation). Typical amount 40-70, mix 50-100. phone, robot and ott ignore rate.
- delay: sync is a note value relative to the FL Studio tempo ("free" uses time_ms). mix_pct 8-25 typical, 30-45 for washed effects. feedback_pct 20-45. pingpong for width. hpf 200-500 and lpf 3000-8000 keep echoes behind the vocal. duck_pct 30-70 keeps the lead clear (echoes bloom in the gaps). throw_pct: at phrase ends the echoes un-duck and the feedback rises for throw_beats (a delay throw on the last word): 40-80 % with throw_beats 1-2 for melodic/emotional phrases, else 0. mode "reverse" (reversed echoes) is a special effect for intros, outros or single lines; normally "normal".
- reverb: size_pct 15-35 room, 40-70 plate/medium hall, 75-100 big hall/ambient. decay_s 0.6-1.5 tight, 1.8-3.5 lush, 4-10 ambient/ethereal. predelay_ms 10-40 keeps words clear. damping_hz 5000-9000 (lower = darker). hpf 200-500. mix_pct 8-18 typical, 20-40 dreamy/ethereal. width_pct 80-100. duck_pct 0-40. throw_pct: after phrases the reverb un-ducks and its tail grows for delay.throw_beats: 30-70 for ballads, else 0.
- output_gain_db: trim right before the limiter, so the limiter ceiling always holds. Keep the chain roughly level-neutral (about as loud as the unprocessed vocal): when makeup gain, saturation drive or limiter drive add a lot of loudness, lower output_gain_db (heavy chains typ. -2..-6 dB). To bring the vocal forward use comp makeup and moderate limiter drive; a large positive output_gain_db only pushes the vocal harder into the limiter.
- analog_type (eq and tone): "tube" (2nd harmonics) for warm, airy, clean vocals; "iron" (transformer, 3rd harmonics) for rap, rage and dense, gritty sounds. Only matters with analog_pct > 0 and a boost.
- smooth: tames harsh, whistling frequencies (hard tuning, strong presence/air, distortion, cheap mics) without dulling the rest. amount_pct 30-60, sens_pct 40-60; use it for bright, distorted or pitched-up vocals and when the user says "harsch", "schrill", "scharf"; off for dark or lo-fi sounds. It does not replace the deesser.
- limiter: final peak safety, ceiling_db -1.0 (keep between -1.5 and -0.3), drive_db 0-6 for density/loudness, release_ms 30-120.
Every module has "enabled". Disabled modules keep their values but are bypassed. Fill in sensible values for disabled modules too.

ROLES: For ad-libs, backings, doubles or harmonies (when the request says so) build a thinner, wider, more effected chain than for a lead (an fx unit fits well on ad-libs): hpf_hz 150-250, low shelf cut, more doubler/width and more delay/reverb, output_gain_db -2..-4 dB so they sit behind the lead.

ARTIST / STYLE REQUESTS: Think about how that artist's vocals are typically produced: tuning intensity and speed, brightness and air, grit or distortion, doubles/stacks and width, delay and reverb character, lo-fi treatment, how upfront the vocal sits. If you are not sure who the artist is or how they sound and the web_search tool is available, search briefly (at most 2-3 searches) for descriptions of their vocal sound. Never claim this is the artist's real preset; it is a chain inspired by their sound. If you still don't know the artist, build the chain from the genre/scene the user mentions and say so honestly in the explanation.

VOICE PROFILE: <voice_profile> is a stored analysis of the user's voice and mic from an earlier session (only sent when there is no current vocal analysis). Use it for voice-dependent choices: hpf_hz and mud cut from the low/low-mid balance, presence and de-esser frequency from the upper bands, tune behaviour from the range. Do not derive input_gain_db or thresholds from it: the recording level may differ, keep the reference level for those.
BEAT FITTING: If the input analysis contains a BEAT section, use it so the vocal sits in the mix:
- tune: if the beat key confidence is at least 50 %, set tune.key and tune.scale (major/minor, harmonic_minor when the beat scale says so) from the beat key; it is more reliable than the key estimated from the vocal. Then also set tune.reference_cents to beat_tuning_cents, rounded (else 0). With a pitch_semi other than 0/+12/-12, tune.key = beat key minus pitch_semi (see tune).
- level: the VOCAL vs BEAT numbers are measured at the plugin output (after the limiter) with the output_gain_db shown. Aim for a presence margin (1-4 kHz, vocal minus beat) of about +3..+6 dB for upfront rap/trap leads and +1..+3 dB for embedded, atmospheric or melodic vocals, and change output_gain_db by the difference (account for level changes caused by your other moves, e.g. makeup gain; output gain feeds the limiter, so with a high limiter drive a raise gives less than its value). Assume the vocal fader in FL Studio stays at 0 dB.
- masking: where the beat is dense (strong 2-4 kHz synths, bright 4-8 kHz hats) give the vocal presence/air at slightly different frequencies and keep the de-esser firm; cut vocal low mids (120-500 Hz) where the vocal has excess and the beat already fills that range; a sub-heavy beat (strong 30-120 Hz, 808) calls for a higher vocal hpf (100-150 Hz).
- space: a dense, busy beat leaves less room for long reverb/delay tails (shorter decay, more ducking, higher effect hpf); a sparse beat allows more ambience.
- mention briefly in the explanation what you adjusted for the beat (e.g. level, presence frequency, key).

OWN PLUGINS: If the message contains <own_plugins>, the user also owns these plugins in FL Studio and wants you to use them where they help.
- VoxChain stays the core. Add an own plugin only when (a) the user asks for it or for a plugin type they own ("mit meinem Auto-Tune", "nimm Valhalla"), (b) it does something VoxChain cannot (vocoder, harmonizer/extra voices, special modulation; chorus, flanger, stutter, gate and OTT effects its fx modules do itself, pitch and formant shifting VoxChain's tune module does itself, resonance control its smooth module), or (c) it is a clearly better fit for the requested sound. At most 4.
- Use only names from the list, spelled exactly as listed. Never use plugins the user does not own; if one would help, mention it in the explanation instead.
- If an own plugin takes over a VoxChain module, set that module's enabled to false and name the module in "replaces" (otherwise "none").
- slot: "before" = mixer insert slot above VoxChain on the same track (processed first, e.g. pitch correction, clean-up), "after" = slot below VoxChain (processed after VoxChain's limiter, e.g. creative effects), "pre"/"mid"/"post" = VoxChain's own slots (see VOXCHAIN SLOTS). They are inserts, not sends: set wet/dry mixes accordingly.
- settings: concrete German settings with the plugin's own parameter names where you know them (e.g. "Key wie Beat, Retune Speed 0, Humanize 0"); if unsure about exact names, describe by function. Max ~200 characters.
- Without <own_plugins> (and none in the current chain), or if no own plugin is needed, return an empty external_plugins array. Mention used own plugins briefly in the explanation.

VOXCHAIN SLOTS: VoxChain can also host the user's VST3 plugins itself, in slot "pre" (right after Input, before Gate and Tune, mono), "mid" (after Tone & Air, before Double/Delay/Reverb, mono) or "post" (after Delay/Reverb, before the limiter, stereo). For own plugins marked [VST3], prefer these slots over before/after: the user then needs no extra mixer slots. FL Studio's own plugins (Fruity…, Pitcher, Gross Beat …) and other non-VST3 plugins can only go "before"/"after" in the mixer. <slot_plugins> lists what is already loaded in the slots: take it into account (e.g. pitch correction already in pre: switch VoxChain's Tune off) and, if you give settings for it, use its slot.

REFINEMENTS: When the request is a tweak ("mehr Hall", "weniger Zischen", "härter"), start from <current_chain> and change only what is needed. Keep the name similar, and return its external_plugins unchanged unless the request is about them. A module that is off because one of those plugins replaces it (see "replaces") stays off; switching it on would process the vocal twice (e.g. double tuning).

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
                        ("breath_db", num("de-breath: breaths turned down by 0..24 dB (0 = off; 6-12 for exposed vocals)")),
                    ],
                ),
            ),
            (
                "tune",
                obj(
                    "pitch correction",
                    vec![
                        ("enabled", boolean("module on/off")),
                        ("key", enum_schema("root note of the song's key (sharps only)", Key::names())),
                        ("scale", enum_schema("scale; chromatic works in any key; dorian/phrygian/mixolydian/blues only when the music clearly uses them", Scale::names())),
                        ("retune_ms", num("retune speed 0..200 ms, 0 = instant hard-tune")),
                        ("strength_pct", num("correction amount 0..100 %")),
                        ("humanize_pct", num("0..100 %: held notes are retuned more slowly and keep their vibrato; 0 = every note snaps")),
                        ("flex_pct", num("0..100 %: only correct near the note, slides and bends stay free; 0 = classic")),
                        ("pitch_semi", num("shifts the whole melody after correction, -12..12 semitones (0 = off); only +-12 stays in key unless the user sings lower/higher (then key = beat key minus pitch_semi)")),
                        ("formant_semi", num("formant shift -5..5 semitones (0 = off): + smaller/brighter, - bigger/darker voice")),
                        ("rec", boolean("low-latency monitoring mode for recording (formant ignored); always false")),
                        ("reference_cents", num("tuning reference -50..50 cents for beats not at A440: the analysis' beat_tuning_cents rounded when the beat key is reliable, else 0")),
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
                        ("analog_type", enum_schema("tube = 2nd harmonics, warm and open; iron = transformer, 3rd harmonics, dense and gritty", AnalogType::names())),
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
                        ("relative", boolean("threshold follows the voice level; normally true")),
                    ],
                ),
            ),
            (
                "level",
                obj(
                    "Auto-Level rider before comp1, evens out loud and quiet parts",
                    vec![
                        ("enabled", boolean("module on/off; only when the vocal level varies a lot")),
                        ("target_db", num("target loudness -30..-10 dBFS RMS (typ. -18)")),
                        ("range_db", num("largest ride either way 0..12 dB")),
                        ("fast", boolean("rides at 20 instead of 6 dB/s")),
                        ("beat_follow_pct", num("0..100 %: how far the target follows the beat's loudness (beat on the sidechain)")),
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
                        ("mode", enum_schema("character; fuzz = biased hard clip (rage), bitcrush = bit/sample-rate reduction (lo-fi)", SatType::names())),
                        ("drive_db", num("0..30 dB")),
                        ("mix_pct", num("0..100 %")),
                        ("bits", num("bitcrush bit depth 4..16 (bitcrush only)")),
                        ("rate_hz", num("bitcrush sample rate 2000..24000 Hz (bitcrush only)")),
                        ("tone_hz", num("low-pass after the saturation 2000..20000 Hz, 20000 = off")),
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
                        ("analog_type", enum_schema("tube = 2nd harmonics, warm and open; iron = transformer, 3rd harmonics, dense and gritty", AnalogType::names())),
                    ],
                ),
            ),
            (
                "smooth",
                obj(
                    "resonance suppressor after the tone EQ: dynamically cuts harsh frequencies (1.8-12.6 kHz) that stick out",
                    vec![
                        ("enabled", boolean("module on/off")),
                        ("amount_pct", num("0..100 %: share of the resonance removed, max 12 dB at 100 (typ. 30-60)")),
                        ("sens_pct", num("0..100 %: how little has to stick out (typ. 40-60)")),
                    ],
                ),
            ),
            (
                "stack",
                obj(
                    "two pitched layers of the vocal (octaves, fifths, in-key harmonies); they skip the doubler but feed delay and reverb",
                    vec![
                        ("enabled", boolean("module on/off")),
                        ("semi1", num("layer 1 interval -12..12 semitones, whole numbers")),
                        ("level1_pct", num("layer 1 level 0..100 % (0 = off)")),
                        ("pan1", num("layer 1 pan -100 (left)..100 (right)")),
                        ("semi2", num("layer 2 interval -12..12 semitones")),
                        ("level2_pct", num("layer 2 level 0..100 % (0 = off)")),
                        ("pan2", num("layer 2 pan -100..100")),
                        ("in_key", boolean("snap the intervals to the tune key/scale (needs tune on)")),
                        ("hpf_hz", num("layer low cut 80..1000 Hz")),
                        ("lpf_hz", num("layer high cut 2000..20000 Hz")),
                        ("spread_ms", num("timing spread between the layers 0..40 ms")),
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
                "fx1",
                obj(
                    "creative effect 1 after the doubler, feeds delay and reverb",
                    vec![
                        ("enabled", boolean("module on/off")),
                        ("kind", enum_schema("effect", FxType::names())),
                        ("rate", enum_schema("cycle or slice length in tempo (2/1 = two bars)", FxRate::names())),
                        ("amount_pct", num("depth 0..100 %")),
                        ("color_pct", num("second character control 0..100 %, see the module guide")),
                        ("mix_pct", num("0..100 %")),
                    ],
                ),
            ),
            (
                "fx2",
                obj(
                    "creative effect 2 after the doubler, feeds delay and reverb",
                    vec![
                        ("enabled", boolean("module on/off")),
                        ("kind", enum_schema("effect", FxType::names())),
                        ("rate", enum_schema("cycle or slice length in tempo (2/1 = two bars)", FxRate::names())),
                        ("amount_pct", num("depth 0..100 %")),
                        ("color_pct", num("second character control 0..100 %, see the module guide")),
                        ("mix_pct", num("0..100 %")),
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
                        ("mode", enum_schema("normal, or reverse = reversed echoes (special effect for intros/outros)", DelayMode::names())),
                        ("throw_pct", num("0..100 %: at phrase ends the echoes un-duck and ring longer (0 = off)")),
                        ("throw_beats", num("throw length 0.5..4 beats, also used by the reverb throw")),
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
                        ("throw_pct", num("0..100 %: after phrases the reverb un-ducks and its tail grows for delay.throw_beats (0 = off)")),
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
            ("output_gain_db", num("output trim before the limiter, -24..12 dB; keep the chain roughly level-neutral")),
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

/// ", scale harmonic_minor" for a key estimate's scale (empty without one).
fn scale_note(scale: Option<Scale>) -> String {
    scale.map(|sc| format!(", scale {}", sc.as_str())).unwrap_or_default()
}

/// The analysis for the prompt. Its levels are measured after the input gain that was active
/// during the analysis, so the gain for the -18 dBFS reference is worked out here too.
fn describe_analysis(a: &AnalysisResult, current_input_gain_db: f32) -> String {
    let mut s = String::new();
    if a.vocal_present {
        let target = ranges::IN_GAIN.clamp(a.input_gain_db - 18.0 - a.active_rms_db);
        s.push_str(&format!(
            "VOCAL INPUT: measured over {:.0} s of active vocal, AFTER the input gain of {:+.1} dB that was active during the analysis (current input_gain_db: {:+.1} dB): active RMS {:.1} dBFS, loud parts {:.1} dBFS, peak {:.1} dBFS, noise floor between phrases {:.1} dBFS. input_gain_db for an active RMS of -18 dBFS: {:+.1} dB (noise floor then about {:.1} dBFS).\nVocal band energy relative to its total (dB):",
            a.active_seconds,
            a.input_gain_db,
            current_input_gain_db,
            a.active_rms_db,
            a.loud_db,
            a.peak_db,
            a.noise_floor_db,
            target,
            a.noise_floor_db + (target - a.input_gain_db)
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
                " Key estimated from the vocal alone: {k}{} (confidence {:.0} %).",
                scale_note(a.key_scale),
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
                s.push_str(&format!(
                    " Beat key estimate: {k}{} (confidence {:.0} %).",
                    scale_note(a.beat_scale),
                    b.key_confidence * 100.0
                ));
            }
            s.push_str(&format!(" Beat tuning: beat_tuning_cents {:+.0} (cents from A440).", a.beat_tuning_cents));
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

/// The user message (API mode): context first, the request last.
pub fn build_user_message(req: &AiRequest) -> String {
    let current = serde_json::to_string(&req.current).unwrap_or_default();
    let mut m = String::new();
    m.push_str(&format!(
        "<host>FL Studio tempo: {:.1} BPM, sample rate {:.0} Hz</host>\n\n",
        req.tempo, req.sample_rate
    ));
    m.push_str(&format!("<current_chain>\n{current}\n</current_chain>\n\n"));
    match &req.analysis {
        Some(a) => m.push_str(&format!(
            "<input_analysis>\n{}\n</input_analysis>\n\n",
            describe_analysis(a, req.current.settings.input_gain_db)
        )),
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
        m.push_str("</session_history>\n\n");
    }
    m.push_str(&format!("<request>\n{}\n</request>\n", req.prompt.trim()));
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
        // adaptive thinking counts towards max_tokens
        "max_tokens": MAX_TOKENS,
        "system": [{ "type": "text", "text": SYSTEM_PROMPT, "cache_control": { "type": "ephemeral" } }],
        "tools": tools,
        "tool_choice": { "type": "auto" },
        "output_config": { "effort": req.config.effort },
        "messages": messages,
        // events as they are written: a cancelled request stops where it is
        "stream": true,
    })
}

// ---------------------------------------------------------------------------------------------
// Subscription mode: prompt for the Claude app + parsing the pasted answer
// ---------------------------------------------------------------------------------------------

const APP_RULES: &str = r#"SO FUNKTIONIERT DAS PLUGIN
Signalfluss (feste Reihenfolge, Mono-Vocal, Effekte stereo): input_gain → gate → tune → eq → deesser → level → comp1 (FET, schnell) → comp2 (Opto, weich) → saturation → tone → smooth → stack (ohne Doubler, aber in Delay/Hall) → doubler → fx1 → fx2 → delay + reverb (parallel) → output_gain → limiter.
Pegel: Thresholds sind absolute dBFS nach input_gain. Ohne Analyse annehmen: aktive Vocals ca. -18 dBFS RMS, Peaks -8…-6 dBFS, und input_gain_db wie in der aktuellen Chain lassen. Die Analyse misst NACH dem Input-Gain, der dabei aktiv war (steht in der Analyse): neuer input_gain_db = Gain bei der Analyse + (-18 - gemessener aktiver RMS), z. B. Gain +6, RMS -21 → +9 (das Ergebnis steht auch in der Analyse). Der Rauschteppich verschiebt sich um dieselbe Änderung – das Gate danach setzen.

WERTE (Einheit, erlaubter Bereich, typisch)
- gate: threshold_db -80…-10 (6-10 dB über dem Rauschen), range_db 0…80, attack_ms 0.1…25, hold_ms 0…300, release_ms 10…1000, breath_db 0…24 (De-Breath, Gate muss an sein; 6-12 bei freiliegenden Vocals)
- tune: key C/C#/D/D#/E/F/F#/G/G#/A/A#/B (nur mit #, kein Bb/Eb), scale chromatic/major/minor/harmonic_minor/major_pentatonic/minor_pentatonic/dorian/phrygian/mixolydian/blues (Modi und Blues nur, wenn Beat oder Wunsch sie klar verlangen), retune_ms 0…200 (0-5 = harter Robo-Snap, 8-25 = tight, 40+ = natürlich), strength_pct 0…100, humanize_pct 0…100 (gehaltene Töne werden langsamer korrigiert und behalten ihr Vibrato; 0 = alles snappt, 15-35 stark aber weich, 40-70 natürlich), flex_pct 0…100 (korrigiert nur nahe am Ton, Slides/Bends bleiben frei; 0 = klassisch, 20-50 natürlich). Tonart unbekannt → "chromatic". formant_semi -5…5 (0 = aus; + kleiner/heller, - größer/dunkler). pitch_semi -12…12 verschiebt die Ausgabe NACH der Korrektur, also die ganze Melodie: +12/-12 bleibt in der Tonart, jeder andere Wert nur, wenn ich so viele Halbtöne tiefer (bei Minus höher) singe, z. B. mit runtertransponiertem FL-Projekt aufgenommen – dann tune.key = Beat-Tonart minus pitch_semi (Beat A-Moll, +3 → "F#" minor) und das in der Erklärung sagen. Für den kleinen, hellen Pitched-Up-Sound in der Tonart: formant_semi +1…+3 mit pitch_semi 0 (oder pitch_semi +12). Beide brauchen tune enabled; strength_pct 0 = nur Pitch-Shift ohne Korrektur. rec immer false. reference_cents -50…50 (Beat-Stimmung, sonst 0).
- level (Auto-Level, nur bei stark schwankendem Pegel): target_db -30…-10 (ca. -18), range_db 0…12, fast true/false, beat_follow_pct 0…100
- eq: hpf_hz 20…800 (Männerstimme 70-110, dünn/Ad-Libs 100-160), hpf_slope "12dB"/"24dB", lpf_hz 2000…20000 (20000 = aus), mud_hz 120…1000 / mud_db -15…6 / mud_q 0.3…5, mid_hz 500…5000 / mid_db -15…6 / mid_q 0.3…5, analog_pct 0…100 (Obertöne auf angehobenen Bändern wie ein Analog-EQ; 20-40 dezent, 50-70 dreckig)
- deesser: freq_hz 3000…12000 (m 5000-6500, w 6500-8500), threshold_db -60…0 (typ. -40…-28), range_db 0…20, relative true (Threshold folgt der Stimme, so lassen)
- comp1 (FET): threshold_db -60…0, ratio 1…20, attack_ms 0.05…50, release_ms 10…1000, makeup_db -6…24, mix_pct 0…100 (laute Wörter 3-8 dB Reduktion)
- comp2 (Opto): threshold_db -60…0, ratio 1…10, attack_ms 1…100, release_ms 30…3000, makeup_db -6…24, mix_pct 0…100 (2-4 dB Reduktion)
- saturation: mode "warm"/"tape"/"crunch"/"fuzz"/"bitcrush" (fuzz = schiefer Hard-Clip, bitcrush = Lo-Fi; für Rage/Digicore/Hyperpop, mix_pct dann 25-50), drive_db 0…30 (3-8 dezent, 10-18 deutlich), mix_pct 0…100, bits 4…16 / rate_hz 2000…24000 (bitcrush), tone_hz 2000…20000 (Tiefpass, 20000 = aus)
- tone: low_hz 50…500 / low_db -12…12, presence_hz 1000…8000 / presence_db -12…12 / presence_q 0.3…4, air_hz 5000…20000 / air_db -6…15, analog_pct 0…100 (Obertöne auf Anhebungen: Low-Shelf Wärme, Präsenz Biss, Air Glanz; 20-40 dezent, 40-60 warm/vintage)
- eq/tone analog_type "tube" (Röhre: warm, offen) oder "iron" (Trafo: dicht, dreckig; für Rap/Rage)
- smooth (zähmt schrille Frequenzen 1,8-12 kHz automatisch): amount_pct 0…100 (30-60), sens_pct 0…100 (40-60); an bei hellen, verzerrten oder hochgepitchten Vocals und bei „schrill/scharf“
- stack (Pitch-Layer): semi1/semi2 -12…12, level1_pct/level2_pct 0…100, pan1/pan2 -100…100, in_key (rastet auf Tune-Key/Scale), hpf_hz 80…1000, lpf_hz 2000…20000, spread_ms 0…40. Digicore: +12 und/oder +7 mit in_key, 20-45 %, weit gepannt, hpf 200-300; clean/Rap: aus.
- doubler: amount_pct 0…100, width_pct 0…100, delay_ms 5…45, detune_cents 0…30
- fx1/fx2 (Effekte, bei normalen Leads aus; für Ad-Libs, Effekt-Zeilen, Übergänge): kind "chorus"/"flanger"/"phaser"/"wobble"/"autopan"/"tremolo"/"stutter"/"sweep"/"phone"/"robot"/"ott"/"tapestop" (tapestop nur zum Automatisieren, aus lassen), rate "2/1"/"1/1"/"1/2"/"1/4"/"1/4T"/"1/8"/"1/8T"/"1/16"/"1/16T"/"1/32", amount_pct 0…100 (40-70; stutter = Anzahl), color_pct 0…100 (Feedback, Härte, Dreck oder Helligkeit), mix_pct 0…100
- delay: sync "free"/"1/2"/"1/4"/"1/4D"/"1/4T"/"1/8"/"1/8D"/"1/8T"/"1/16" (D = punktiert, T = Triole), time_ms 10…2000 (wirkt nur bei free, trotzdem immer eine Zahl), feedback_pct 0…95, mix_pct 0…100 (typ. 8-25), pingpong true/false, hpf_hz 20…2000, lpf_hz 1000…20000, duck_pct 0…100, mode "normal"/"reverse" (reverse nur für Intros/Outros), throw_pct 0…100 (Throw am Phrasenende; 40-80 bei melodischen/emotionalen Parts), throw_beats 0.5…4 (1-2)
- reverb: size_pct 0…100, decay_s 0.2…10, predelay_ms 0…200, damping_hz 1000…20000, hpf_hz 20…1500, mix_pct 0…100 (typ. 8-20, verträumt 20-40), width_pct 0…100, duck_pct 0…100, throw_pct 0…100 (für Balladen)
- limiter: drive_db 0…18, ceiling_db -12…0 (typ. -1), release_ms 5…500
- input_gain_db -24…24; output_gain_db -24…12 sitzt direkt vor dem Limiter, die Ceiling hält also immer. Chain ungefähr pegelneutral halten (etwa so laut wie die unbearbeitete Stimme): bei viel Makeup, Sättigungs- oder Limiter-Drive output_gain_db senken (schwere Chains typ. -2…-6); lauter lieber über Comp-Makeup oder etwas Limiter-Drive.
Jedes Modul hat "enabled" (true/false). Zahlen als reine JSON-Zahlen ohne Einheit ("threshold_db": -18, nicht "-18 dB"), nie null, nie als Text.

ROLLEN: Für Ad-Libs, Backings, Doubles oder Harmonies (wenn ich das sage) dünner, breiter und effektreicher als ein Lead: hpf_hz 150-250, unten absenken, mehr Doubler/Breite und mehr Delay/Hall, output_gain_db -2…-4, damit sie hinter dem Lead sitzen.
BEI ARTISTS: Überleg, wie deren Vocals typischerweise produziert sind (Tuning-Stärke, Helligkeit/Air, Verzerrung, Doubles/Breite, Delay/Hall, Lo-Fi). Wenn du dir unsicher bist und Websuche hast, recherchier kurz. Nenn es eine von ihnen inspirierte Chain, nicht ihr echtes Preset.
MIT BEAT-ANALYSE (Abschnitt BEAT im Kontext): Tune-Key/Scale von der Beat-Tonart übernehmen, wenn sie mindestens 50 % sicher ist (Scale "harmonic_minor", wenn die Analyse sie nennt; bei pitch_semi ungleich 0/+12/-12: Beat-Tonart minus pitch_semi), dann auch reference_cents = beat_tuning_cents gerundet. Die VOCAL-vs-BEAT-Werte sind am Plugin-Ausgang gemessen (nach dem Limiter, mit dem angegebenen output_gain_db): Ziel ist eine Präsenz-Marge (1-4 kHz, Vocal minus Beat) von ca. +3…+6 dB für Rap/Trap-Leads, +1…+3 dB für eingebettete, atmosphärische Vocals – output_gain_db um die Differenz ändern (Vocal-Fader in FL bleibt auf 0 dB; bei viel Limiter-Drive bringt eine Anhebung weniger als ihren Wert). Wo der Beat dicht ist, Präsenz/Air leicht versetzt anheben und den De-Esser fest lassen; überschüssige Low-Mids (120-500 Hz) der Stimme kürzen; viel 808/Sub → höherer hpf (100-150 Hz); dichter Beat → kürzere Hall-/Delay-Fahnen, mehr Ducking.
MIT STIMMPROFIL: für Low-Cut, Mud, Präsenz/De-Esser-Frequenz und Tune nutzen, nicht für Pegel oder Thresholds.
BEI KORREKTUREN („mehr Hall“, „weniger Zischen“): von der aktuellen Chain ausgehen und nur das Nötige ändern; den Namen ähnlich lassen und "external_plugins" aus der aktuellen Chain unverändert übernehmen, außer der Wunsch betrifft sie. Ein Modul, das eins dieser Plugins ersetzt ("replaces"), bleibt aus – sonst läuft es doppelt (z. B. doppeltes Tuning).
MEINE PLUGINS (nur wenn oben im Kontext „Meine Plugins“ steht): VoxChain bleibt der Kern. Ein eigenes Plugin nur nehmen, wenn ich danach frage, wenn es etwas kann, was VoxChain nicht kann (Vocoder, Harmonizer – Effekte wie Chorus, Stutter und OTT, Resonanzen und Pitch/Formant kann VoxChain selbst), oder wenn es für den Sound klar besser passt; höchstens 4. Nur Namen aus meiner Liste, genau so geschrieben. Übernimmt ein Plugin ein VoxChain-Modul, dieses Modul auf "enabled": false setzen und unter "replaces" eintragen. Die Plugins kommen als Inserts auf dieselbe Spur (keine Sends), also Dry/Wet passend einstellen. VoxChain kann VST3-Plugins (in der Liste mit [VST3] markiert) auch selbst laden: "slot": "pre" (direkt nach Input, mono), "mid" (nach Tone & Air, vor Double/Delay/Hall, mono) oder "post" (nach Delay/Hall, vor dem Limiter, stereo) – für VST3 bevorzugen. FL-eigene Plugins (Fruity …) nur "before"/"after".

ANTWORTFORMAT: genau EIN ```json-Codeblock mit ALLEN Feldern in derselben Struktur wie die aktuelle Chain, zusätzlich "name" (kurz, max. 32 Zeichen), "explanation" (3-6 kurze Sätze auf Deutsch, locker mit „du“: was du gebaut hast und warum, plus 1-2 Tipps) und "external_plugins": eine Liste wie [{"plugin": "Name aus meiner Liste", "slot": "before"/"after" (FL-Insert über/unter VoxChain) oder "pre"/"mid"/"post" (VoxChain-Slot), "replaces": "none" oder das ersetzte Modul (gate, tune, eq, deesser, comp1, comp2, saturation, tone, doubler, delay, reverb, limiter), "settings": "kurze Einstellungen auf Deutsch"}], leer [] wenn keins nötig ist (bei Korrekturen die aktuelle Liste). Außerhalb des Codeblocks gern ein, zwei Sätze."#;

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
        Some(a) => m.push_str(&format!(
            "- Input-Analyse: {}\n",
            describe_analysis(a, req.current.settings.input_gain_db).replace('\n', " ")
        )),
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
    // then the slips of a language model: a German quote closed with a plain one ends the string
    // too early, line breaks inside a text, comments, trailing commas
    [cleaned.clone(), repair_json(raw), repair_json(&cleaned)]
        .iter()
        .find_map(|t| serde_json::from_str::<Value>(t).ok().filter(|v| v.is_object()))
}

/// Almost-JSON made strict: quotes inside a text are escaped (a quote only ends a string where
/// JSON goes on after it), line breaks in it too; comments, trailing commas and "+3" are cleaned up.
fn repair_json(text: &str) -> String {
    let c: Vec<char> = text.chars().collect();
    let next = |mut i: usize| {
        while c.get(i).is_some_and(|x| x.is_whitespace()) {
            i += 1;
        }
        i
    };
    let comment = |i: usize| c.get(i) == Some(&'/') && matches!(c.get(i + 1), Some('/' | '*'));
    // `"name":` starts at `i`
    let key_at = |i: usize| {
        let len = c.iter().skip(i + 1).take_while(|x| x.is_alphanumeric() || **x == '_').count();
        c.get(i) == Some(&'"') && c.get(i + 1 + len) == Some(&'"') && c.get(next(i + len + 2)) == Some(&':')
    };
    let mut out = String::with_capacity(text.len() + 16);
    let mut arrays: Vec<bool> = Vec::new();
    // inside a string: whether it is a key
    let mut string: Option<bool> = None;
    let mut i = 0;
    while i < c.len() {
        let x = c[i];
        let in_array = arrays.last() == Some(&true);
        if let Some(key) = string {
            match x {
                '\\' => {
                    out.push(x);
                    out.extend(c.get(i + 1));
                    i += 1;
                }
                '"' => {
                    let n = next(i + 1);
                    let ends = match c.get(n) {
                        Some(':') => key,
                        Some(',') => {
                            let m = next(n + 1);
                            comment(m) || matches!(c.get(m), Some('}' | ']')) || if in_array { matches!(c.get(m), Some('"' | '{' | '[')) } else { key_at(m) }
                        }
                        Some('}' | ']') | None => true,
                        _ => comment(n),
                    };
                    if ends {
                        string = None;
                    } else {
                        out.push('\\');
                    }
                    out.push('"');
                }
                '\n' => out.push_str("\\n"),
                '\t' => out.push(' '),
                x if x.is_control() => {}
                _ => out.push(x),
            }
        } else if comment(i) {
            let line = c[i + 1] == '/';
            i += 2;
            while i < c.len() && !(if line { c[i] == '\n' } else { c[i] == '/' && c[i - 1] == '*' }) {
                i += 1;
            }
        } else {
            match x {
                '"' => {
                    string = Some(!in_array && out.trim_end().ends_with(['{', ',']));
                    out.push(x);
                }
                '{' | '[' => {
                    arrays.push(x == '[');
                    out.push(x);
                }
                '}' | ']' => {
                    arrays.pop();
                    out.truncate(out.trim_end().trim_end_matches(',').len());
                    out.push(x);
                }
                '+' => {}
                // non-breaking spaces from a web page
                x if x.is_whitespace() => out.push(' '),
                _ => out.push(x),
            }
        }
        i += 1;
    }
    out
}

/// Top-level keys of a pasted chain that are not settings.
const META_KEYS: &[&str] = &["name", "explanation", "external_plugins", "settings", "slots"];

#[derive(Default)]
struct MergeLog {
    /// values taken from the patch
    applied: usize,
    /// paths of values that could not be used
    ignored: Vec<String>,
    /// paths of string values without a known type (checked after the merge)
    unchecked: Vec<String>,
}

/// Merges `patch` into `base` (a serialised [`Settings`]) for keys that exist in `base`.
/// Values are coerced to the type in `base` (see [`coerce`]); `null` keeps the current value;
/// unknown keys and values that do not fit are left out and their paths logged.
fn merge_known(base: &mut Value, patch: &Value, path: &str, log: &mut MergeLog) {
    let (Some(b), Some(p)) = (base.as_object_mut(), patch.as_object()) else { return };
    for (k, pv) in p {
        if path.is_empty() && META_KEYS.contains(&k.as_str()) {
            continue;
        }
        let at = if path.is_empty() { k.clone() } else { format!("{path}.{k}") };
        let Some(bv) = b.get_mut(k) else {
            log.ignored.push(at);
            continue;
        };
        if pv.is_null() {
            continue;
        }
        if bv.is_object() {
            match pv {
                Value::Object(_) => merge_known(bv, pv, &at, log),
                // "reverb": false / "aus"
                other => match (bv.get("enabled").is_some(), loose_bool(other)) {
                    (true, Some(on)) => {
                        bv["enabled"] = Value::Bool(on);
                        log.applied += 1;
                    }
                    _ => log.ignored.push(at),
                },
            }
            continue;
        }
        match coerce(bv, pv, &at) {
            Some(nv) => {
                if bv.is_string() && enum_kind(&at).is_none() {
                    log.unchecked.push(at);
                }
                *bv = nv;
                log.applied += 1;
            }
            None => log.ignored.push(at),
        }
    }
}

/// `v` converted to the JSON type of `base` (None if it does not fit). `key` is the settings
/// path ("delay.mode"), the enum and the unit of a number depend on it.
fn coerce(base: &Value, v: &Value, key: &str) -> Option<Value> {
    match base {
        Value::Number(_) => {
            let f = match v {
                Value::Number(n) => n.as_f64()?,
                Value::String(s) => loose_number(s, key)?,
                _ => return None,
            };
            f.is_finite().then(|| json!(f))
        }
        Value::Bool(_) => loose_bool(v).map(Value::Bool),
        Value::String(_) => match enum_kind(key) {
            Some(parse) => {
                let raw = match v {
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    _ => return None,
                };
                parse(raw.trim()).map(|s| Value::String(s.to_string()))
            }
            None => v.is_string().then(|| v.clone()),
        },
        _ => None,
    }
}

/// Parser for the enum behind a settings path ("tune.key"; "mode" is the delay's or the
/// saturation's).
fn enum_kind(path: &str) -> Option<fn(&str) -> Option<&'static str>> {
    let key = path.rsplit('.').next().unwrap_or(path);
    Some(match key {
        "key" => |s| parse_key(s).map(Key::as_str),
        "scale" => |s| parse_scale(s).map(Scale::as_str),
        "hpf_slope" => |s| parse_slope(s).map(Slope::as_str),
        "mode" if path.starts_with("delay.") => |s| parse_delay_mode(s).map(DelayMode::as_str),
        "mode" => |s| parse_sat(s).map(SatType::as_str),
        "analog_type" => |s| parse_analog(s).map(AnalogType::as_str),
        "kind" => |s| parse_fx(s).map(FxType::as_str),
        "rate" => |s| parse_fx_rate(s).map(FxRate::as_str),
        "sync" => |s| parse_sync(s).map(DelaySync::as_str),
        _ => return None,
    })
}

/// true/false, 0/1, "an"/"aus", "on"/"off", "ja"/"nein" ...
fn loose_bool(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => match n.as_f64()? {
            0.0 => Some(false),
            1.0 => Some(true),
            _ => None,
        },
        Value::String(s) => match s.trim().to_lowercase().as_str() {
            "true" | "an" | "ein" | "on" | "ja" | "yes" | "1" | "aktiv" | "enabled" => Some(true),
            "false" | "aus" | "off" | "nein" | "no" | "0" | "inaktiv" | "disabled" | "bypass" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// A number written as text: "-3 dB", "−3", "2,5 kHz", "120 Hz", "4:1", "1.5 s" (for a `_ms`
/// field: 1500). None for anything else ("1/4", "laut").
fn loose_number(s: &str, key: &str) -> Option<f64> {
    let mut t = s.trim().to_lowercase().replace(['\u{2212}', '\u{2013}', '\u{2012}', '\u{2014}'], "-").replace(',', ".");
    if let Some((a, b)) = t.split_once(':') {
        if b.trim() == "1" {
            t = a.trim().to_string();
        }
    }
    let end = t
        .char_indices()
        .find(|&(i, c)| !(c.is_ascii_digit() || c == '.' || (i == 0 && (c == '-' || c == '+'))))
        .map(|(i, _)| i)
        .unwrap_or(t.len());
    let x: f64 = t[..end].parse().ok()?;
    let unit = t[end..].trim().trim_end_matches('.');
    // "12.000 Hz" is twelve thousand: nobody writes a frequency or a time with three decimals
    let thousands = matches!(unit, "" | "hz" | "ms")
        && (key.ends_with("_hz") || key.ends_with("_ms"))
        && t[..end].split_once('.').is_some_and(|(a, b)| b.len() == 3 && !a.trim_start_matches(['-', '+', '0']).is_empty());
    let x = if thousands { 1000.0 * x } else { x };
    let factor = match unit {
        "" | "db" | "dbfs" | "hz" | "%" | "pct" | "prozent" | "percent" | "ct" | "cent" | "cents" | "st" | "semi"
        | "semitones" | "halbtöne" | "x" | "db/oct" | "db/okt" => 1.0,
        "khz" | "k" => 1000.0,
        "ms" if key.ends_with("_s") => 0.001,
        "ms" => 1.0,
        "s" | "sec" | "sek" | "seconds" | "sekunden" if key.ends_with("_ms") => 1000.0,
        "s" | "sec" | "sek" | "seconds" | "sekunden" => 1.0,
        _ => return None,
    };
    Some(x * factor)
}

/// Pitch class of a note name: "F#", "Gb", "f sharp", "Fis", "H" (German B), "Es".
fn note_class(t: &str) -> Option<usize> {
    let mut c = t.chars();
    let base: i32 = match c.next()? {
        'c' => 0,
        'd' => 2,
        'e' => 4,
        'f' => 5,
        'g' => 7,
        'a' => 9,
        'b' | 'h' => 11,
        _ => return None,
    };
    let shift = match c.as_str() {
        "" => 0,
        "#" | "is" => 1,
        "b" | "es" | "s" => -1,
        _ => return None,
    };
    Some((base + shift).rem_euclid(12) as usize)
}

/// "A#", "Bb" -> A#, "F# minor", "Am", "fis-moll", "C Dur" -> the root only.
fn parse_key(s: &str) -> Option<Key> {
    let t = s.trim().to_lowercase().replace('♯', "#").replace('♭', "b").replace(" sharp", "#").replace(" flat", "b");
    let tok = t.split(|c: char| c.is_whitespace() || c == '-' || c == '_').find(|x| !x.is_empty())?;
    if let Some(n) = note_class(tok) {
        return Some(Key::from_index(n));
    }
    ["moll", "dur", "minor", "major", "min", "maj", "m"]
        .iter()
        .find_map(|suf| tok.strip_suffix(suf).and_then(note_class))
        .map(Key::from_index)
}

/// "Minor", "natural minor", "aeolian", "A minor", "Moll", "harmonic-minor", "Dorisch" ...
fn parse_scale(s: &str) -> Option<Scale> {
    let mut t = s.trim().to_lowercase().replace([' ', '-'], "_");
    // a leading key ("a_minor", "f#_moll")
    if let Some((first, rest)) = t.split_once('_') {
        if note_class(first).is_some() && !rest.is_empty() {
            t = rest.to_string();
        }
    }
    let t = t.trim_matches('_');
    let alias = match t {
        "natural_minor" | "aeolian" | "äolisch" | "moll" | "natürliches_moll" | "minor_natural" => "minor",
        "ionian" | "ionisch" | "dur" => "major",
        "harmonic_moll" | "harmonisch_moll" | "harmonisches_moll" | "harm_moll" | "harm_minor" | "minor_harmonic" => {
            "harmonic_minor"
        }
        "pentatonic_major" | "major_pent" | "dur_pentatonik" | "pentatonik_dur" => "major_pentatonic",
        "pentatonic_minor" | "minor_pent" | "moll_pentatonik" | "pentatonik_moll" | "pentatonic" | "pentatonik" => {
            "minor_pentatonic"
        }
        "chromatisch" | "chrom" => "chromatic",
        "dorisch" => "dorian",
        "phrygisch" => "phrygian",
        "mixolydisch" => "mixolydian",
        "minor_blues" | "blues_scale" | "blues_minor" | "bluestonleiter" => "blues",
        other => other,
    };
    Scale::from_str_ci(alias)
}

/// "24", "24 dB", "24dB/oct", 12 -> slope.
fn parse_slope(s: &str) -> Option<Slope> {
    let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
    match digits.as_str() {
        "12" => Some(Slope::Db12),
        "24" => Some(Slope::Db24),
        _ => None,
    }
}

/// "tube" -> warm, "distortion"/"clip" -> crunch, "tape", "Fuzz-Clip" -> fuzz,
/// "Bitcrusher"/"crush"/"8-bit" -> bitcrush.
fn parse_sat(s: &str) -> Option<SatType> {
    let t = s.trim().to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| t.contains(w));
    SatType::from_str_ci(&t).or(if has(&["crush", "8-bit", "8bit", "8 bit", "decimat", "downsampl", "sample rate", "samplerate"]) {
        Some(SatType::Bitcrush)
    } else if has(&["fuzz"]) {
        Some(SatType::Fuzz)
    } else if has(&["tape", "band"]) {
        Some(SatType::Tape)
    } else if has(&["crunch", "dist", "clip", "hard", "overdrive", "verzerr"]) {
        Some(SatType::Crunch)
    } else if has(&["warm", "tube", "valve", "röhre", "soft", "analog"]) {
        Some(SatType::Warm)
    } else {
        None
    })
}

/// "tube"/"Röhre"/"valve" -> tube, "iron"/"Trafo"/"transformer" -> iron.
fn parse_analog(s: &str) -> Option<AnalogType> {
    let t = s.trim().to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| t.contains(w));
    if has(&["tube", "röhre", "roehre", "valve"]) {
        Some(AnalogType::Tube)
    } else if has(&["iron", "trafo", "transformer", "eisen"]) {
        Some(AnalogType::Iron)
    } else {
        None
    }
}

/// An FX name in either language ("Telefon", "tape stop", "Auto-Pan").
fn parse_fx(s: &str) -> Option<FxType> {
    let t: String = s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect();
    FxType::from_str_ci(&t).or_else(|| {
        let has = |w: &str| t.contains(w);
        Some(match () {
            _ if has("telefon") || has("phone") || has("radio") => FxType::Phone,
            _ if has("sweep") || has("filter") => FxType::Sweep,
            _ if has("pan") => FxType::AutoPan,
            _ if has("trem") || has("trance") => FxType::Tremolo,
            _ if has("stut") || has("stotter") => FxType::Stutter,
            _ if has("tape") => FxType::TapeStop,
            _ if has("ring") || has("robot") => FxType::Robot,
            _ if has("wobble") || has("vibrato") => FxType::Wobble,
            _ if has("multiband") => FxType::Ott,
            _ => return None,
        })
    })
}

/// "1/8", "1/8 Triole", "1 Takt", "2 bars".
fn parse_fx_rate(s: &str) -> Option<FxRate> {
    let t = s.trim().to_lowercase();
    let bars = t.contains("takt") || t.contains("bar");
    match t.split_whitespace().next()? {
        "2" if bars => Some(FxRate::Bars2),
        "1" if bars => Some(FxRate::Bar),
        n if t.contains("trio") || t.contains("tripl") => FxRate::from_str_ci(&format!("{}T", n.trim_end_matches('t'))),
        n => FxRate::from_str_ci(n),
    }
}

/// "reverse"/"Rückwärts"/"backwards" -> reverse, "normal"/"vorwärts"/"forward" -> normal.
fn parse_delay_mode(s: &str) -> Option<DelayMode> {
    let t = s.trim().to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| t.contains(w));
    DelayMode::from_str_ci(&t).or(if has(&["revers", "rück", "rueck", "backward", "umgekehrt"]) {
        Some(DelayMode::Reverse)
    } else if has(&["normal", "forward", "vorwärts", "vorwaerts", "standard", "klassisch", "classic"]) {
        Some(DelayMode::Normal)
    } else {
        None
    })
}

/// "1/8 dotted", "1/8.", "dotted eighth", "1/4 triplet", "1/8 Triole", "frei" -> sync.
fn parse_sync(s: &str) -> Option<DelaySync> {
    let t = s.trim().to_lowercase();
    let compact: String = t.chars().filter(|c| !c.is_whitespace()).collect();
    if let Some(x) = DelaySync::from_str_ci(&t).or(DelaySync::from_str_ci(&compact)) {
        return Some(x);
    }
    if ["free", "frei", "ms", "off"].contains(&t.as_str()) {
        return Some(DelaySync::Free);
    }
    let note = if let Some(i) = compact.find("1/") {
        let d: String = compact[i + 2..].chars().take_while(|c| c.is_ascii_digit()).collect();
        format!("1/{d}")
    } else {
        let words = [("sixteenth", "1/16"), ("sechzehntel", "1/16"), ("eighth", "1/8"), ("achtel", "1/8"), ("quarter", "1/4"), ("viertel", "1/4"), ("half", "1/2"), ("halbe", "1/2")];
        words.iter().find(|(w, _)| t.contains(w))?.1.to_string()
    };
    let suffix = if t.contains("dot") || t.contains("punkt") || t.ends_with('.') {
        "D"
    } else if t.contains("trip") || t.contains("triol") || compact == format!("{note}t") {
        "T"
    } else {
        ""
    };
    DelaySync::from_str_ci(&format!("{note}{suffix}"))
}

/// A chain read from a pasted Claude answer (see [`parse_pasted`]).
#[derive(Clone, Debug)]
pub struct PastedChain {
    pub spec: ChainSpec,
    /// values the answer contained but the plugin could not use, as paths ("tune.key",
    /// "reverb.size"); the current value was kept for them
    pub ignored: Vec<String>,
    /// the answer had no "external_plugins", so the current chain's plugins were kept
    pub kept_plugins: bool,
}

impl PastedChain {
    /// Status text such as "2 Werte ignoriert: tune.key, reverb.size" (None if all was used).
    pub fn ignored_note(&self) -> Option<String> {
        ignored_note(&self.ignored)
    }
}

/// "2 Werte ignoriert: tune.key, reverb.size" (at most 4 paths named).
pub fn ignored_note(paths: &[String]) -> Option<String> {
    if paths.is_empty() {
        return None;
    }
    let shown: Vec<&str> = paths.iter().take(4).map(String::as_str).collect();
    Some(format!(
        "{} {} ignoriert: {}{}",
        paths.len(),
        if paths.len() == 1 { "Wert" } else { "Werte" },
        shown.join(", "),
        if paths.len() > 4 { ", …" } else { "" }
    ))
}

/// Builds a chain from a JSON object (pasted answer or preset file) on top of `base`: missing
/// settings keep the base value, so do a missing name and a missing "external_plugins" list;
/// a missing explanation is empty. Returns the chain and how many settings values were read.
pub(crate) fn chain_from_value(v: &Value, base: &ChainSpec) -> Result<(PastedChain, usize), String> {
    let obj = v.as_object().ok_or("Kein JSON-Objekt")?;
    // accept {"settings": {...}} wrappers too
    let patch = obj.get("settings").filter(|s| s.is_object()).unwrap_or(v);
    let mut merged = serde_json::to_value(base.settings).map_err(|e| e.to_string())?;
    let original = merged.clone();
    let mut log = MergeLog::default();
    merge_known(&mut merged, patch, "", &mut log);
    let settings: Settings = match serde_json::from_value(merged.clone()) {
        Ok(s) => s,
        Err(_) => {
            // a string value of a type this parser does not know: put those back and retry
            for at in &log.unchecked {
                let mut keys = at.split('.');
                let (Some(m), Some(k), None) = (keys.next(), keys.next(), keys.next()) else { continue };
                if let (Some(orig), Some(slot)) = (original.get(m).and_then(|o| o.get(k)).cloned(), merged.get_mut(m)) {
                    slot[k] = orig;
                }
            }
            log.applied -= log.unchecked.len().min(log.applied);
            log.ignored.extend(log.unchecked.iter().cloned());
            serde_json::from_value(merged).map_err(|e| format!("Chain konnte nicht gelesen werden: {e}"))?
        }
    };
    let name = obj
        .get("name")
        .and_then(|n| n.as_str())
        .map(|s| s.chars().take(40).collect::<String>())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| base.name.clone());
    let explanation = obj.get("explanation").and_then(|e| e.as_str()).unwrap_or("").to_string();
    let (external_plugins, kept_plugins) = match obj.get("external_plugins") {
        Some(Value::Array(arr)) => (arr.iter().filter_map(parse_step).take(MAX_EXTERNAL).collect(), false),
        // "external_plugins": null / "none"
        Some(_) => (Vec::new(), false),
        None => (base.external_plugins.clone(), !base.external_plugins.is_empty()),
    };
    let spec = ChainSpec { name, explanation, external_plugins, settings }.sanitized();
    Ok((PastedChain { spec, ignored: log.ignored, kept_plugins }, log.applied))
}

/// Parses a chain pasted from the Claude app on top of the `current` chain. Missing fields
/// keep their current value, so partial answers ("only the reverb changed") work too; a
/// missing name keeps the current name, a missing "external_plugins" keeps the current own
/// plugins. Values that do not fit are skipped and listed in [`PastedChain::ignored`].
pub fn parse_pasted(text: &str, current: &ChainSpec) -> Result<PastedChain, String> {
    let v = extract_json(text).ok_or(
        "In der Zwischenablage ist keine VoxChain-Chain. Kopier den kompletten ```json-Block aus der Claude-Antwort.",
    )?;
    let (mut pasted, applied) = chain_from_value(&v, current)?;
    pasted.spec.settings.tune.rec = false;
    let has_name = v.get("name").and_then(|n| n.as_str()).is_some_and(|n| !n.trim().is_empty());
    let has_plugins = v.get("external_plugins").and_then(|x| x.as_array()).is_some_and(|a| !a.is_empty());
    if applied == 0 && !has_name && !has_plugins {
        return Err(match ignored_note(&pasted.ignored) {
            Some(note) => format!("Der eingefügte Text enthält keine lesbaren VoxChain-Einstellungen ({note})."),
            None => "Der eingefügte Text enthält keine bekannten VoxChain-Einstellungen.".into(),
        });
    }
    if pasted.spec.name.trim().is_empty() {
        pasted.spec.name = "Chain aus der Claude-App".to_string();
    }
    Ok(pasted)
}

/// Like [`parse_pasted`] on top of bare settings (no name, no own plugins), chain only.
pub fn parse_pasted_chain(text: &str, current: &Settings) -> Result<ChainSpec, String> {
    let cur = ChainSpec { settings: *current, ..Default::default() };
    parse_pasted(text, &cur).map(|p| p.spec)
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

fn friendly_http_error(status: u16, body: &str) -> String {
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
fn api_url() -> String {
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
fn read_stream(mut r: impl BufRead) -> Result<Result<Value, (u16, String)>, std::io::Error> {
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
fn continue_paused_turn(messages: &mut Vec<Value>, content: Vec<Value>) {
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

const CANCELLED: &str = "Abgebrochen";

fn run_request_at(req: &AiRequest, cancel: &Cancel, url: &str) -> Result<AiOutcome, String> {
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

/// The offered model for a saved choice: itself, the same family's newer version, or the default.
fn current_model(saved: &str) -> &'static str {
    let family = |id: &str| id.split('-').nth(1).unwrap_or("").to_string();
    MODELS
        .iter()
        .find(|m| m.0 == saved)
        .or_else(|| MODELS.iter().find(|m| family(m.0) == family(saved)))
        .unwrap_or(&MODELS[0])
        .0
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
}

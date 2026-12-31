//! Settings kept per user, not in FL projects: AI access (the key is stored protected), window
//! size, voice and mic profile.

use crate::dsp::analyzer::{note_name, AnalysisResult};
use crate::mic::MicCurve;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

/// Models offered in the settings, with (input, output) USD per million tokens for the
/// cost estimate shown after each request.
pub const MODELS: &[(&str, &str, f64, f64)] = &[
    ("claude-sonnet-5-6", "Sonnet 5.6 (empfohlen)", 2.0, 10.0),
    ("claude-opus-5-6", "Opus 5.6 (beste Qualität)", 4.0, 20.0),
    ("claude-haiku-5-5", "Haiku 5.5 (schnell & günstig)", 0.10, 0.50),
];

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
    pub(super) api_key_protected: String,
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
    pub(super) env_key: Option<String>,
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

    pub(super) fn load_from(p: &Path) -> Self {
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

    pub(super) fn load_mic_from(p: &Path) -> MicCurve {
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
    pub(super) fn save_to(&self, p: &Path) -> Result<(), String> {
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

/// The offered model for a saved choice: itself, the same family's newer version, or the default.
pub(super) fn current_model(saved: &str) -> &'static str {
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

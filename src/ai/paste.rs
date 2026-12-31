//! Reads answers pasted from the Claude app, tolerant to small format errors.

use crate::model::{AnalogType, ChainSpec, DelayMode, DelaySync, ExternalStep, FxRate, FxType, Key, Replaces, SatType, Scale, Settings, Slope, Slot, MAX_EXTERNAL};
use serde_json::{json, Value};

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
pub(super) fn loose_number(s: &str, key: &str) -> Option<f64> {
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
pub(super) fn parse_key(s: &str) -> Option<Key> {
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
pub(super) fn parse_scale(s: &str) -> Option<Scale> {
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
pub(super) fn parse_slope(s: &str) -> Option<Slope> {
    let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
    match digits.as_str() {
        "12" => Some(Slope::Db12),
        "24" => Some(Slope::Db24),
        _ => None,
    }
}

/// "tube" -> warm, "distortion"/"clip" -> crunch, "tape", "Fuzz-Clip" -> fuzz,
/// "Bitcrusher"/"crush"/"8-bit" -> bitcrush.
pub(super) fn parse_sat(s: &str) -> Option<SatType> {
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
pub(super) fn parse_analog(s: &str) -> Option<AnalogType> {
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
pub(super) fn parse_fx(s: &str) -> Option<FxType> {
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
pub(super) fn parse_fx_rate(s: &str) -> Option<FxRate> {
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
pub(super) fn parse_delay_mode(s: &str) -> Option<DelayMode> {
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
pub(super) fn parse_sync(s: &str) -> Option<DelaySync> {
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

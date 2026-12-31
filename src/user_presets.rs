//! The user's own presets: one JSON file per preset in `<config>/VoxChain/Presets`.
//!
//! A file is a normal chain (same JSON as the AI answer, so it can also be pasted with
//! "Antwort einfügen") plus, optionally, the plugins loaded in VoxChain's slots.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::host::SlotConfig;
use crate::model::ChainSpec;

/// More would make the menu unusable; the rest stays on disk.
pub const MAX_LISTED: usize = 200;

pub const NO_PRESET_DIR: &str = "Kein Konfigurationsordner gefunden";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UserPreset {
    #[serde(flatten)]
    pub spec: ChainSpec,
    /// plugins in VoxChain's slots (empty = the preset leaves the slots alone)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub slots: Vec<SlotConfig>,
    #[serde(skip)]
    pub file: PathBuf,
}

impl UserPreset {
    pub fn has_slots(&self) -> bool {
        self.slots.iter().any(|s| !s.path.is_empty())
    }
}

/// `<config>/VoxChain/Presets` (env `VOXCHAIN_PRESET_DIR` overrides it, for tests).
pub fn dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("VOXCHAIN_PRESET_DIR") {
        return Some(PathBuf::from(d));
    }
    dirs::config_dir().map(|d| d.join("VoxChain").join("Presets"))
}

/// All presets in `dir`, sorted by name. Files that are no JSON chain are skipped.
pub fn list_in(dir: &Path) -> Vec<UserPreset> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<UserPreset> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("json")))
        .filter_map(|p| {
            let text = std::fs::read_to_string(&p).ok()?;
            let mut up = parse_preset(&text)?;
            if up.spec.name.trim().is_empty() {
                up.spec.name = p.file_stem()?.to_string_lossy().into_owned();
            }
            up.file = p;
            Some(up)
        })
        .collect();
    out.sort_by_key(|p| p.spec.name.to_lowercase());
    out.truncate(MAX_LISTED);
    out
}

/// One preset file. Read like a pasted chain: fields that are missing (older/newer version,
/// edited by hand) or unusable get the defaults instead of hiding the whole preset.
fn parse_preset(text: &str) -> Option<UserPreset> {
    let v: serde_json::Value = serde_json::from_str(crate::ai::strip_bom(text)).ok()?;
    let (mut pasted, applied) = crate::ai::chain_from_value(&v, &{
        // files from before 1.4.1 lack this and were made with the absolute threshold
        let mut base = ChainSpec::default();
        base.settings.deesser.relative = false;
        base
    }).ok()?;
    match v.get("name").and_then(|n| n.as_str()).filter(|n| !n.trim().is_empty()) {
        // the whole name (an answer from Claude is cut to 40 characters)
        Some(name) => pasted.spec.name = name.to_string(),
        None if applied == 0 => return None,
        None => {}
    }
    let slots = v
        .get("slots")
        .and_then(|s| serde_json::from_value::<Vec<SlotConfig>>(s.clone()).ok())
        .unwrap_or_default();
    Some(UserPreset { spec: pasted.spec, slots, file: PathBuf::new() })
}

pub fn list() -> Vec<UserPreset> {
    dir().map(|d| list_in(&d)).unwrap_or_default()
}

/// Saves under `<name>.json` (an existing preset with that name is replaced).
pub fn save_in(dir: &Path, spec: &ChainSpec, slots: Vec<SlotConfig>) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("Ordner {}: {e}", dir.display()))?;
    let up = UserPreset { spec: spec.clone(), slots, file: PathBuf::new() };
    let json = serde_json::to_string_pretty(&up).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{}.json", file_stem(&spec.name)));
    // write next to it first, so a crash never leaves a half-written preset
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })?;
    Ok(path)
}

pub fn save(spec: &ChainSpec, slots: Vec<SlotConfig>) -> Result<PathBuf, String> {
    let d = dir().ok_or(NO_PRESET_DIR)?;
    save_in(&d, spec, slots)
}

pub fn delete(p: &UserPreset) -> Result<(), String> {
    std::fs::remove_file(&p.file).map_err(|e| e.to_string())
}

/// Whether saving `name` would replace an existing preset.
pub fn exists_in(dir: &Path, name: &str) -> bool {
    dir.join(format!("{}.json", file_stem(name))).exists()
}

pub fn exists(name: &str) -> bool {
    dir().is_some_and(|d| exists_in(&d, name))
}

/// A file name that works on Windows: no reserved characters or device names, short.
pub fn file_stem(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { ' ' } else { c })
        .collect();
    let mut s: String = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    s = s.trim_matches(|c: char| c == '.' || c == ' ').chars().take(60).collect();
    let s = s.trim_end_matches(['.', ' ']).to_string();
    if s.is_empty() {
        return "Preset".into();
    }
    let upper = s.to_ascii_uppercase();
    let base = upper.split('.').next().unwrap_or("");
    let reserved = matches!(base, "CON" | "PRN" | "AUX" | "NUL")
        || ((base.starts_with("COM") || base.starts_with("LPT")) && base.len() == 4 && base.as_bytes()[3].is_ascii_digit());
    if reserved {
        // the device name is the part before the first dot: "con.x" -> "con_.x"
        let (b, rest) = s.split_at(base.len());
        format!("{b}_{rest}")
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("voxchain-presets-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn file_names_are_safe() {
        assert_eq!(file_stem("Knot Me · Lucy Bedroque Style"), "Knot Me · Lucy Bedroque Style");
        assert_eq!(file_stem("a/b\\c:d*e?f\"g<h>i|j"), "a b c d e f g h i j");
        assert_eq!(file_stem("  ...  "), "Preset");
        assert_eq!(file_stem("con"), "con_");
        assert_eq!(file_stem("COM3"), "COM3_");
        assert_eq!(file_stem("con.x"), "con_.x");
        assert_eq!(file_stem("Lpt1.Vocal Lead"), "Lpt1_.Vocal Lead");
        assert_eq!(file_stem("Console"), "Console");
        assert_eq!(file_stem("Comet"), "Comet");
        assert_eq!(file_stem("Lead."), "Lead");
        assert!(file_stem(&"x".repeat(200)).len() <= 60);
    }

    #[test]
    fn save_list_delete_roundtrip() {
        let d = tmp_dir("rt");
        let mut spec = crate::presets::all()[3].clone();
        spec.name = "Mein Lead".into();
        let slot = SlotConfig { path: "C:\\x.vst3".into(), name: "X".into(), comp_state: "AAEC".into(), ..Default::default() };
        save_in(&d, &spec, vec![slot.clone(), SlotConfig::default()]).unwrap();
        let mut b = spec.clone();
        b.name = "Ad-Libs Mine".into();
        save_in(&d, &b, Vec::new()).unwrap();
        std::fs::write(d.join("kaputt.json"), "{ nope").unwrap();

        let l = list_in(&d);
        assert_eq!(l.len(), 2, "broken file must be skipped");
        assert_eq!(l[0].spec.name, "Ad-Libs Mine");
        assert!(!l[0].has_slots());
        assert_eq!(l[1].spec, spec);
        assert_eq!(l[1].slots[0], slot);
        assert!(l[1].has_slots());
        assert!(exists_in(&d, "Mein Lead"));

        // overwrite keeps one file
        save_in(&d, &spec, Vec::new()).unwrap();
        let l = list_in(&d);
        assert_eq!(l.len(), 2);
        assert!(!l[1].has_slots());

        // a preset file is also a valid chain for "Antwort einfügen"
        let text = std::fs::read_to_string(&l[1].file).unwrap();
        let pasted = crate::ai::parse_pasted_chain(&text, &crate::model::Settings::default()).unwrap();
        assert_eq!(pasted.settings, spec.settings);

        delete(&l[0]).unwrap();
        assert_eq!(list_in(&d).len(), 1);

        // a long name comes back whole: loading and saving it again replaces the same file
        spec.name = "Lead für den neuen Song mit Oktave und viel Hall".into();
        save_in(&d, &spec, Vec::new()).unwrap();
        let long = list_in(&d).into_iter().find(|p| p.spec.name.starts_with("Lead für")).unwrap();
        assert_eq!(long.spec.name, spec.name);
        assert!(exists_in(&d, &long.spec.name));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn incomplete_and_bom_files_still_load() {
        let d = tmp_dir("lenient");
        std::fs::create_dir_all(&d).unwrap();
        // hand-edited: BOM, no explanation, modules without newer fields, one odd value
        std::fs::write(
            d.join("alt.json"),
            "\u{feff}{\"name\": \"Alt\", \"tune\": {\"enabled\": true, \"key\": \"Bb\"}, \"reverb\": {\"mix_pct\": \"20 %\"}, \"slots\": \"kaputt\"}",
        )
        .unwrap();
        // no name: the file name is used
        std::fs::write(d.join("Ohne Namen.json"), r#"{"eq": {"hpf_hz": 140}}"#).unwrap();
        std::fs::write(d.join("andere.json"), r#"{"foo": 1}"#).unwrap();
        let l = list_in(&d);
        assert_eq!(l.len(), 2, "a JSON file without any chain values is not a preset");
        assert_eq!(l[0].spec.name, "Alt");
        assert!(l[0].spec.settings.tune.enabled);
        assert_eq!(l[0].spec.settings.tune.key, crate::model::Key::As);
        assert_eq!(l[0].spec.settings.reverb.mix_pct, 20.0);
        assert_eq!(l[0].spec.settings.eq, crate::model::Settings::default().eq);
        assert!(l[0].slots.is_empty());
        assert_eq!(l[1].spec.name, "Ohne Namen");
        assert_eq!(l[1].spec.settings.eq.hpf_hz, 140.0);
        let _ = std::fs::remove_dir_all(&d);
    }
}

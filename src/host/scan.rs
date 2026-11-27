//! Installed VST3 effects for the slot picker. Reads only file names and `moduleinfo.json`,
//! nothing is loaded or executed.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    pub vendor: String,
    pub path: PathBuf,
    /// class to pick inside the module (from moduleinfo.json), if known
    pub class_name: Option<String>,
}

/// Everything in the standard VST3 folder (sorted by name).
pub fn scan() -> Vec<Entry> {
    match crate::plugins::vst3_dir() {
        Some(dir) => scan_dir(&dir),
        None => Vec::new(),
    }
}

pub fn scan_dir(dir: &Path) -> Vec<Entry> {
    let mut out = Vec::new();
    walk(dir, 0, &mut out);
    out.sort_by_key(|e| e.name.to_lowercase());
    out.dedup_by(|a, b| a.name.eq_ignore_ascii_case(&b.name) && a.path == b.path);
    out
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<Entry>) {
    if depth > 4 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let is_vst3 = p.extension().map(|x| x.to_string_lossy().eq_ignore_ascii_case("vst3")).unwrap_or(false);
        if is_vst3 {
            add(&p, out);
        } else if p.is_dir() {
            walk(&p, depth + 1, out);
        }
    }
}

fn add(path: &Path, out: &mut Vec<Entry>) {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    if stem.to_lowercase().contains("voxchain") {
        return; // not inside itself
    }
    if let Some(classes) = module_info(path) {
        let before = out.len();
        for c in classes {
            out.push(Entry { name: c.0.clone(), vendor: c.1, path: path.to_path_buf(), class_name: Some(c.0) });
        }
        if out.len() > before {
            return;
        }
    }
    out.push(Entry { name: stem, vendor: String::new(), path: path.to_path_buf(), class_name: None });
}

/// (name, vendor) of the audio effects listed in the bundle's moduleinfo.json.
fn module_info(bundle: &Path) -> Option<Vec<(String, String)>> {
    let f = bundle.join("Contents").join("Resources").join("moduleinfo.json");
    let text = std::fs::read_to_string(f).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).or_else(|_| serde_json::from_str(&relax_json(&text))).ok()?;
    let mut out = Vec::new();
    for c in v.get("Classes")?.as_array()? {
        let cat = c.get("Category").and_then(|x| x.as_str()).unwrap_or("");
        let subs: Vec<String> = c
            .get("Sub Categories")
            .and_then(|x| x.as_array())
            .map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        if cat != "Audio Module Class" || subs.iter().any(|s| s.contains("Instrument")) {
            continue;
        }
        let name = c.get("Name").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
        if !name.is_empty() {
            let vendor = c.get("Vendor").and_then(|x| x.as_str()).unwrap_or("").to_string();
            out.push((name, vendor));
        }
    }
    Some(out)
}

/// moduleinfo.json is JSON5: drop // comments and trailing commas.
fn relax_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_str = false;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if in_str {
            out.push(c);
            if c == '\\' {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        match c {
            '"' => {
                in_str = true;
                out.push(c);
            }
            '/' if chars.peek() == Some(&'/') => {
                for n in chars.by_ref() {
                    if n == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            _ => out.push(c),
        }
    }
    // trailing commas
    let mut res = String::with_capacity(out.len());
    let bytes: Vec<char> = out.chars().collect();
    for (i, &c) in bytes.iter().enumerate() {
        if c == ',' {
            let next = bytes[i + 1..].iter().find(|x| !x.is_whitespace());
            if matches!(next, Some('}') | Some(']')) {
                continue;
            }
        }
        res.push(c);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_bundles_files_and_module_info() {
        let root = std::env::temp_dir().join(format!("voxchain-vst3scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let res = root.join("Valhalla/ValhallaVintageVerb.vst3/Contents/Resources");
        std::fs::create_dir_all(&res).unwrap();
        std::fs::write(
            res.join("moduleinfo.json"),
            r#"{
              // JSON5 with comments and trailing commas
              "Name": "ValhallaVintageVerb",
              "Classes": [
                {"Category": "Audio Module Class", "Name": "ValhallaVintageVerb", "Vendor": "Valhalla DSP, LLC", "Sub Categories": ["Fx", "Reverb",],},
                {"Category": "Component Controller Class", "Name": "ValhallaVintageVerb"},
                {"Category": "Audio Module Class", "Name": "Some Synth", "Sub Categories": ["Instrument"]},
              ],
            }"#,
        )
        .unwrap();
        std::fs::write(root.join("Soothe2.vst3"), b"x").unwrap();
        std::fs::create_dir_all(root.join("VoxChain AI.vst3")).unwrap();
        let found = scan_dir(&root);
        let names: Vec<&str> = found.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["Soothe2", "ValhallaVintageVerb"]);
        assert_eq!(found[1].vendor, "Valhalla DSP, LLC");
        assert_eq!(found[1].class_name.as_deref(), Some("ValhallaVintageVerb"));
        assert_eq!(found[0].class_name, None);
        let _ = std::fs::remove_dir_all(&root);
    }
}

//! The user's own plugins as a plain name list the AI may build into its chains.
//!
//! Sources (Windows): FL Studio's plugin database (effects only, includes the Fruity plugins)
//! and the standard VST3 folder. Nothing is loaded or executed, only file names are read.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// At most this many names go into one AI request.
pub const MAX_IN_PROMPT: usize = 250;

/// FL Studio's plugin database folder (`Documents\Image-Line\FL Studio\Presets\Plugin database`).
pub fn fl_database_dir() -> Option<PathBuf> {
    let docs = dirs::document_dir().or_else(|| dirs::home_dir().map(|h| h.join("Documents")))?;
    let p = docs.join("Image-Line").join("FL Studio").join("Presets").join("Plugin database");
    p.is_dir().then_some(p)
}

/// The standard VST3 folder (`C:\Program Files\Common Files\VST3`).
pub fn vst3_dir() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("VOXCHAIN_VST3_DIR").map(PathBuf::from) {
        return p.is_dir().then_some(p);
    }
    let common = std::env::var_os("CommonProgramFiles")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files\Common Files"));
    let p = common.join("VST3");
    p.is_dir().then_some(p)
}

/// Scans all sources. Returns sorted, de-duplicated names.
pub fn scan() -> Vec<String> {
    let mut found = Found::default();
    if let Some(db) = fl_database_dir() {
        // "Installed\Effects\{VST,VST3,New,...}" holds every scanned effect,
        // "Effects\<category>" the categorised stock plugins and favourites
        collect_db(&db.join("Installed").join("Effects"), 0, &mut found);
        collect_db(&db.join("Effects"), 0, &mut found);
    }
    if let Some(v) = vst3_dir() {
        collect_vst3(&v, 0, &mut found);
    }
    found.into_sorted()
}

/// Merges new names into an existing list (keeps the user's own spelling and order of existing
/// entries, appends new ones sorted).
pub fn merge(existing: &[String], new: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for n in existing.iter().chain(new.iter()) {
        let n = n.trim();
        if !n.is_empty() && seen.insert(key(n)) {
            out.push(n.to_string());
        }
    }
    out
}

/// One name per line -> clean list (trimmed, no empties, no duplicates).
pub fn parse_lines(text: &str) -> Vec<String> {
    let lines: Vec<String> = text.lines().map(|l| l.trim().to_string()).collect();
    merge(&lines, &[])
}

/// Text for the AI request (`None` if there is nothing to send).
pub fn prompt_list(names: &[String]) -> Option<String> {
    if names.is_empty() {
        return None;
    }
    let shown: Vec<&str> = names.iter().take(MAX_IN_PROMPT).map(|s| s.as_str()).collect();
    let mut s = shown.join("; ");
    if names.len() > MAX_IN_PROMPT {
        s.push_str(&format!(" (and {} more not listed)", names.len() - MAX_IN_PROMPT));
    }
    Some(s)
}

fn key(name: &str) -> String {
    name.trim().to_lowercase()
}

#[derive(Default)]
struct Found(BTreeMap<String, String>);

impl Found {
    fn add(&mut self, name: &str) {
        let name = name.trim();
        if name.is_empty() || name.to_lowercase().contains("voxchain") {
            return;
        }
        self.0.entry(key(name)).or_insert_with(|| name.to_string());
    }

    fn into_sorted(self) -> Vec<String> {
        self.0.into_values().collect()
    }
}

fn collect_db(dir: &Path, depth: usize, found: &mut Found) {
    if depth > 5 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let path = e.path();
        if path.is_dir() {
            collect_db(&path, depth + 1, found);
        } else if matches!(ext(&path).as_deref(), Some("fst") | Some("nfo")) {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                found.add(stem);
            }
        }
    }
}

fn collect_vst3(dir: &Path, depth: usize, found: &mut Found) {
    if depth > 4 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let path = e.path();
        if ext(&path).as_deref() == Some("vst3") {
            // a bundle folder or a single file; never look inside a bundle
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                found.add(stem);
            }
        } else if path.is_dir() {
            collect_vst3(&path, depth + 1, found);
        }
    }
}

fn ext(p: &Path) -> Option<String> {
    p.extension().and_then(|e| e.to_str()).map(|e| e.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_database_and_vst3_layouts() {
        let root = std::env::temp_dir().join(format!("voxchain-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let db = root.join("db");
        let vst3 = root.join("vst3");
        for (dir, file) in [
            (db.join("Installed/Effects/VST3"), "FabFilter Pro-Q 3.nfo"),
            (db.join("Installed/Effects/VST3"), "FabFilter Pro-Q 3.fst"),
            (db.join("Installed/Effects/New"), "FabFilter Pro-Q 3.nfo"),
            (db.join("Installed/Effects/VST"), "Auto-Tune Pro.nfo"),
            (db.join("Effects/Dynamics"), "Fruity Limiter.fst"),
            (db.join("Effects/Dynamics"), "Fruity Limiter.png"),
            (db.join("Installed/Effects/VST3"), "VoxChain AI.nfo"),
        ] {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(file), b"x").unwrap();
        }
        // bundle with an inner binary that must not be listed twice
        std::fs::create_dir_all(vst3.join("Valhalla/ValhallaVintageVerb.vst3/Contents/x86_64-win")).unwrap();
        std::fs::write(vst3.join("Valhalla/ValhallaVintageVerb.vst3/Contents/x86_64-win/ValhallaVintageVerb.vst3"), b"x").unwrap();
        std::fs::write(vst3.join("Soothe2.vst3"), b"x").unwrap();

        let mut f = Found::default();
        collect_db(&db.join("Installed").join("Effects"), 0, &mut f);
        collect_db(&db.join("Effects"), 0, &mut f);
        collect_vst3(&vst3, 0, &mut f);
        let names = f.into_sorted();
        assert_eq!(
            names,
            vec!["Auto-Tune Pro", "FabFilter Pro-Q 3", "Fruity Limiter", "Soothe2", "ValhallaVintageVerb"]
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn merge_and_lines() {
        let a = vec!["Auto-Tune Pro".to_string(), "fruity limiter".to_string()];
        let b = vec!["Fruity Limiter".to_string(), "Soothe2".to_string()];
        assert_eq!(merge(&a, &b), vec!["Auto-Tune Pro", "fruity limiter", "Soothe2"]);
        assert_eq!(parse_lines("  A \n\nB\na\n"), vec!["A", "B"]);
        let many: Vec<String> = (0..300).map(|i| format!("P{i}")).collect();
        assert!(prompt_list(&many).unwrap().ends_with("(and 50 more not listed)"));
        assert!(prompt_list(&[]).is_none());
    }
}

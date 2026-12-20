//! The user's own plugins as a plain name list the AI may build into its chains.
//!
//! Sources (Windows): FL Studio's plugin database (effects only, includes the Fruity plugins)
//! and the standard VST3 folder. Nothing is loaded or executed, only file names are read.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

/// At most this many characters of plugin names go into one AI request (about 1000 tokens).
/// The list is ranked first (see [`prompt_list_for`]), so what is cut is the least useful part.
pub const MAX_PROMPT_CHARS: usize = 4000;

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
    scan_dirs(fl_database_dir().as_deref(), vst3_dir().as_deref())
}

/// [`scan`] on given folders:
/// - `Installed\Effects\{VST,VST3,Fruity,New,...}` holds every scanned effect;
/// - `Effects\<category>` holds the categorised stock plugins and favourites, but also presets
///   the user saved into the database: only names that are installed effects or FL Studio's own
///   plugins are taken from there (all of them if FL has no `Installed` list);
/// - the VST3 folder holds instruments too: names FL lists under `Installed\Generators` (and
///   not as an effect) are skipped.
pub fn scan_dirs(db: Option<&Path>, vst3: Option<&Path>) -> Vec<String> {
    let mut installed = Found::default();
    let mut generators = Found::default();
    let mut categorized = Found::default();
    if let Some(db) = db {
        collect_db(&db.join("Installed").join("Effects"), 0, &mut installed);
        collect_db(&db.join("Installed").join("Generators"), 0, &mut generators);
        collect_db(&db.join("Effects"), 0, &mut categorized);
    }
    let has_installed = !installed.0.is_empty();
    let generator_keys: HashSet<String> = generators.0.keys().map(|k| name_key(k)).collect();
    let installed_norm: HashSet<String> = installed.0.keys().map(|k| name_key(k)).collect();
    let mut found = Found::default();
    for n in installed.0.values() {
        found.add(n);
    }
    for n in categorized.0.values() {
        if !has_installed || installed_norm.contains(&name_key(n)) || is_fl_stock(n) {
            found.add(n);
        }
    }
    if let Some(v) = vst3 {
        let mut vf = Found::default();
        collect_vst3(v, 0, &mut vf);
        for n in vf.0.values() {
            let k = name_key(n);
            if !generator_keys.contains(&k) || installed_norm.contains(&k) {
                found.add(n);
            }
        }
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

/// Text for the AI request (`None` if there is nothing to send), ranked without a request.
pub fn prompt_list(names: &[String]) -> Option<String> {
    prompt_list_for(names, "", &[])
}

/// Text for one AI request (`None` if there is nothing to send). The list is ranked so the
/// character cap ([`MAX_PROMPT_CHARS`]) cuts the least useful names:
/// 1. plugins `mentions` names (the request text, plus the current chain's plugins),
/// 2. third-party VST3 plugins, 3. vocal tools (tune, pitch, verb, delay, comp, eq, ...),
/// 4. other third-party plugins, FL Studio's own plugins (Fruity ...) last.
///
/// Mono/Stereo variants of one plugin are listed once (the Stereo one if there is one). Names
/// that are VST3 plugins (`vst3`, loose match) are marked " [VST3]".
pub fn prompt_list_for(names: &[String], mentions: &str, vst3: &[String]) -> Option<String> {
    let names = collapse_variants(names);
    if names.is_empty() {
        return None;
    }
    let req = norm(mentions);
    let mut ranked: Vec<(u32, String)> = names
        .iter()
        .map(|n| {
            let is_vst3 = vst3.iter().any(|v| names_match(v, n));
            // mentioned 8 | third party 4, VST3 +2 | vocal tool +1 | FL's own plugins 0..1
            let mut score = if mentioned(n, &req) { 8 } else { 0 };
            if !is_fl_stock(n) {
                score += 4 + if is_vst3 { 2 } else { 0 };
            }
            if is_vocal_tool(n) {
                score += 1;
            }
            (score, if is_vst3 { format!("{n} [VST3]") } else { n.to_string() })
        })
        .collect();
    ranked.sort_by_key(|r| std::cmp::Reverse(r.0)); // stable: keeps the user's order within a rank
    let mut s = String::new();
    let mut shown = 0;
    for (_, n) in &ranked {
        if !s.is_empty() && s.chars().count() + n.chars().count() + 2 > MAX_PROMPT_CHARS {
            break;
        }
        if !s.is_empty() {
            s.push_str("; ");
        }
        s.push_str(n);
        shown += 1;
    }
    if shown < ranked.len() {
        s.push_str(&format!(" (and {} more not listed)", ranked.len() - shown));
    }
    Some(s)
}

/// Lowercase alphanumerics only: "Valhalla VintageVerb" -> "valhallavintageverb".
pub fn name_key(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase()
}

/// Loose name match ("ValhallaVintageVerb" vs "Valhalla VintageVerb").
pub fn names_match(a: &str, b: &str) -> bool {
    let (a, b) = (name_key(a), name_key(b));
    !a.is_empty() && !b.is_empty() && (a == b || (a.len() > 5 && b.contains(&a)) || (b.len() > 5 && a.contains(&b)))
}

/// The entry of `list` a plugin name from the AI means: exact (case-insensitive), then same
/// letters and digits, then [`names_match`], then all words of `name` in the entry
/// ("Pro-Q 3" -> "FabFilter Pro-Q 3"). The closest (shortest) candidate wins.
pub fn best_match<'a>(name: &str, list: &'a [String]) -> Option<&'a str> {
    let t = name.trim();
    if t.is_empty() {
        return None;
    }
    if let Some(e) = list.iter().find(|e| e.trim().eq_ignore_ascii_case(t)) {
        return Some(e.as_str());
    }
    let k = name_key(t);
    if let Some(e) = list.iter().find(|e| name_key(e) == k) {
        return Some(e.as_str());
    }
    let shortest = |c: Vec<&'a String>| c.into_iter().min_by_key(|e| e.chars().count()).map(|e| e.as_str());
    let loose: Vec<&String> = list.iter().filter(|e| names_match(e, t)).collect();
    if !loose.is_empty() {
        return shortest(loose);
    }
    let want = words(t);
    if want.is_empty() || !want.iter().any(|w| w.len() >= 3 || w.chars().any(|c| c.is_ascii_digit())) {
        return None;
    }
    shortest(list.iter().filter(|e| {
        let have = words(e);
        want.iter().all(|w| have.contains(w))
    }).collect())
}

fn key(name: &str) -> String {
    name.trim().to_lowercase()
}

/// Lowercase alphanumerics of a request (spaces removed).
fn norm(s: &str) -> String {
    name_key(s)
}

/// Words of a plugin name, split at separators, camelCase and letter/digit changes:
/// "ValhallaVintageVerb" -> valhalla, vintage, verb; "Pro-Q3" -> pro, q, 3.
fn words(name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut prev: Option<char> = None;
    for c in name.chars() {
        if !c.is_alphanumeric() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur).to_lowercase());
            }
            prev = None;
            continue;
        }
        if let Some(p) = prev {
            let split = (p.is_lowercase() && c.is_uppercase()) || (p.is_alphabetic() != c.is_alphabetic());
            if split && !cur.is_empty() {
                out.push(std::mem::take(&mut cur).to_lowercase());
            }
        }
        cur.push(c);
        prev = Some(c);
    }
    if !cur.is_empty() {
        out.push(cur.to_lowercase());
    }
    out
}

/// Words that say nothing about which plugin is meant.
const GENERIC_WORDS: &[&str] = &[
    "fruity", "pro", "free", "lite", "stereo", "mono", "plugin", "audio", "edition", "studio", "effect", "effects",
    "version", "the", "and", "with", "vst", "vst3", "x64", "native",
];

/// Whether a request (normalised with [`norm`]) names this plugin or one of its words.
fn mentioned(name: &str, req: &str) -> bool {
    if req.is_empty() {
        return false;
    }
    let full = name_key(name);
    if full.len() >= 4 && req.contains(&full) {
        return true;
    }
    words(name)
        .iter()
        .any(|w| w.len() >= 4 && !GENERIC_WORDS.contains(&w.as_str()) && !w.chars().all(|c| c.is_ascii_digit()) && req.contains(w.as_str()))
}

const VOCAL_WORDS: &[&str] = &[
    "tune", "pitch", "vox", "vocal", "verb", "delay", "echo", "ess", "comp", "eq", "sat", "tape", "dist", "soothe",
    "harmon", "vocoder", "double", "width", "formant",
];

fn is_vocal_tool(name: &str) -> bool {
    let l = name.to_lowercase();
    VOCAL_WORDS.iter().any(|w| l.contains(w))
}

/// FL Studio's own effects that are not called "Fruity ...".
const FL_STOCK: &[&str] = &[
    "gross beat", "maximus", "pitcher", "vocodex", "newtone", "soundgoodizer", "edison", "patcher", "effector",
    "hardcore", "distructor", "transient processor", "frequency shifter", "frequency splitter", "multiband delay",
    "delay bank", "luxeverb", "vintage chorus", "vintage phaser", "hyper chorus", "pitch shifter", "wave candy",
    "spectroman", "control surface", "zgameeditor visualizer", "tuner", "stereo shaper", "stereo enhancer",
];

/// FL Studio's own plugins (always available, the AI knows them anyway).
pub fn is_fl_stock(name: &str) -> bool {
    let l = name.trim().to_lowercase();
    l.starts_with("fruity") || FL_STOCK.contains(&l.as_str())
}

/// "CLA-76 Mono", "CLA-76 Stereo" -> one entry (Stereo preferred, it works on every track).
fn collapse_variants(names: &[String]) -> Vec<String> {
    // (base key, rank: 0 = no suffix, 1 = Stereo, 2 = Mono/Stereo, 3 = Mono)
    fn variant(name: &str) -> (String, u8) {
        let l = name.trim().to_lowercase();
        let core = l.trim_end_matches([')', ']', ' ']);
        for (suffix, rank) in [("mono/stereo", 2), ("mono-stereo", 2), ("mono>stereo", 2), ("stereo", 1), ("mono", 3)] {
            if let Some(rest) = core.strip_suffix(suffix) {
                // only as a separate word: "CLA-76 Mono", "Pro-Q 3 (Stereo)", not "Monoverb"
                if rest.ends_with([' ', '(', '[', '-', '_']) {
                    let base = rest.trim_end_matches([' ', '(', '[', '-', '_']);
                    if !base.is_empty() {
                        return (name_key(base), rank);
                    }
                }
            }
        }
        (name_key(name), 0)
    }
    let mut best: BTreeMap<String, (usize, u8)> = BTreeMap::new(); // base -> (index in names, rank)
    for (i, n) in names.iter().enumerate() {
        if n.trim().is_empty() {
            continue;
        }
        let (base, rank) = variant(n);
        let e = best.entry(base).or_insert((i, rank));
        if rank < e.1 {
            *e = (i, rank);
        }
    }
    let mut keep: Vec<usize> = best.into_values().map(|(i, _)| i).collect();
    keep.sort_unstable();
    keep.into_iter().map(|i| names[i].trim().to_string()).collect()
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

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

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

        // presets saved into the database and instruments in the VST3 folder are left out
        for (dir, file) in [
            (db.join("Effects/Dynamics"), "My Vocal Bus Comp.fst"),
            (db.join("Effects/Favorites"), "FabFilter Pro-Q 3.fst"),
            (db.join("Installed/Generators/VST3"), "Serum.nfo"),
        ] {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(file), b"x").unwrap();
        }
        std::fs::write(vst3.join("Serum.vst3"), b"x").unwrap();
        let names = scan_dirs(Some(&db), Some(&vst3));
        assert_eq!(
            names,
            vec!["Auto-Tune Pro", "FabFilter Pro-Q 3", "Fruity Limiter", "Soothe2", "ValhallaVintageVerb"]
        );
        // without an Installed list, every database entry counts
        let _ = std::fs::remove_dir_all(db.join("Installed"));
        assert!(scan_dirs(Some(&db), None).contains(&"My Vocal Bus Comp".to_string()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn merge_and_lines() {
        let a = vec!["Auto-Tune Pro".to_string(), "fruity limiter".to_string()];
        let b = vec!["Fruity Limiter".to_string(), "Soothe2".to_string()];
        assert_eq!(merge(&a, &b), vec!["Auto-Tune Pro", "fruity limiter", "Soothe2"]);
        assert_eq!(parse_lines("  A \n\nB\na\n"), vec!["A", "B"]);
        assert!(prompt_list(&[]).is_none());
    }

    #[test]
    fn prompt_list_is_ranked_collapsed_and_capped() {
        let names = s(&[
            "Fruity Limiter", "Fruity Reeverb 2", "Ozone 11 Maximizer", "CLA-76 Mono", "CLA-76 Stereo", "RVox Mono",
            "Valhalla VintageVerb", "Antares Auto-Tune Pro", "Kickstart 2", "Pitcher",
        ]);
        let vst3 = s(&["ValhallaVintageVerb", "Antares Auto-Tune Pro"]);
        let l = prompt_list_for(&names, "bau mir was mit kickstart", &vst3).unwrap();
        let order: Vec<&str> = l.split("; ").collect();
        assert_eq!(
            order,
            vec![
                "Kickstart 2", // named in the request
                "Valhalla VintageVerb [VST3]",
                "Antares Auto-Tune Pro [VST3]",
                "RVox Mono",     // third party, vocal word
                "Ozone 11 Maximizer",
                "CLA-76 Stereo", // Mono/Stereo collapsed
                "Fruity Reeverb 2",
                "Pitcher",
                "Fruity Limiter", // FL's own, no vocal word: last
            ]
        );
        // the character cap cuts the tail and says how much is missing
        let many: Vec<String> = (0..600).map(|i| format!("Fruity Thing {i}")).collect();
        let l = prompt_list_for(&many, "", &[]).unwrap();
        assert!(l.chars().count() < MAX_PROMPT_CHARS + 40, "{}", l.len());
        assert!(l.ends_with(" more not listed)"), "{l}");
    }

    #[test]
    fn matching_helpers() {
        assert!(names_match("ValhallaVintageVerb", "Valhalla VintageVerb"));
        assert!(!names_match("Pro-Q 3", "Pro-C 2"));
        assert_eq!(words("ValhallaVintageVerb"), vec!["valhalla", "vintage", "verb"]);
        assert_eq!(words("FabFilter Pro-Q3"), vec!["fab", "filter", "pro", "q", "3"]);
        let list = s(&["FabFilter Pro-Q 3", "FabFilter Pro-C 2", "Fruity Limiter", "Antares Auto-Tune Pro"]);
        assert_eq!(best_match("fabfilter pro-q 3", &list), Some("FabFilter Pro-Q 3"));
        assert_eq!(best_match("Pro-Q 3", &list), Some("FabFilter Pro-Q 3"));
        assert_eq!(best_match("Auto-Tune Pro", &list), Some("Antares Auto-Tune Pro"));
        assert_eq!(best_match("Limiter", &list), Some("Fruity Limiter"));
        assert_eq!(best_match("Pro-L 2", &list), None);
        assert_eq!(best_match("Q", &list), None);
        assert!(is_fl_stock("Fruity Delay 3") && is_fl_stock("Pitcher") && !is_fl_stock("Soothe2"));
    }
}

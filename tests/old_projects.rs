//! FL projects saved with older VoxChain versions must keep loading.
//!
//! `tests/fixtures/ai-state-<version>.json` is the non-parameter state (`#[persist = "ai-state"]`)
//! exactly as 1.1, 1.2.1 and 1.3 wrote it into a project. The files were generated with the
//! structs of those releases taken from git history (src/params.rs, src/model.rs,
//! src/dsp/analyzer.rs, src/dsp/mix.rs at the release commits; 1.1 and 1.2.1 share one format).
//! `param-ids-1.3.txt` lists the parameter IDs of 1.3: FL stores parameter values and automation
//! under these IDs, so none of them may disappear or be renamed.
//!
//! Only public items are used, so these tests could also move into src/params.rs.

use std::collections::{BTreeMap, HashSet};

use nice_plug::prelude::Params;
use serde_json::Value;
use voxchain::params::{AiPersist, VoxParams};

fn fixture(name: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Loads the AI state of `version` the way the plugin does when a project is opened.
fn load(version: &str) -> AiPersist {
    let json = fixture(&format!("ai-state-{version}.json"));
    // nice-plug restores #[persist] fields with serde_json::from_str and silently skips a field it
    // cannot read: an error here means old projects would lose their AI state without a message
    let a: AiPersist =
        serde_json::from_str(&json).unwrap_or_else(|e| panic!("AI state saved by {version} no longer loads: {e}"));

    // the real restore path (derived Params::deserialize_fields) ends up with the same state
    let params = VoxParams::default();
    params.deserialize_fields(&BTreeMap::from([("ai-state".to_string(), json.clone())]));
    assert_eq!(params.ai.read().chain_name, a.chain_name, "{version}: deserialize_fields");

    // load + save again keeps every value of the old file (new fields may be added)
    let old: Value = serde_json::from_str(&json).unwrap();
    // through the JSON text, like a project save (to_value would widen f32 values to f64 digits)
    let new: Value = serde_json::from_str(&serde_json::to_string(&a).unwrap()).unwrap();
    assert_kept(&old, &new, version);
    a
}

fn assert_kept(old: &Value, new: &Value, path: &str) {
    match (old, new) {
        (Value::Object(o), Value::Object(n)) => {
            for (k, v) in o {
                let p = format!("{path}.{k}");
                let nv = n.get(k).unwrap_or_else(|| panic!("{p} is lost when an old project is loaded and saved"));
                assert_kept(v, nv, &p);
            }
        }
        (Value::Array(o), Value::Array(n)) => {
            assert_eq!(o.len(), n.len(), "{path}: length changed");
            for (i, (a, b)) in o.iter().zip(n).enumerate() {
                assert_kept(a, b, &format!("{path}[{i}]"));
            }
        }
        _ => assert_eq!(old, new, "{path} changed"),
    }
}

#[test]
fn ai_state_of_1_1_loads() {
    let a = load("1.1");
    assert_eq!(a.history.len(), 1);
    let an = a.analysis.expect("analysis");
    assert!(an.vocal_present && an.beat.is_none());
    assert!(!a.ab_b && a.ab_other.is_none());
}

#[test]
fn ai_state_of_1_2_1_loads() {
    let a = load("1.2.1");
    assert_eq!(a.chain_name, "Havana · Pz' Style");
    assert_eq!(a.external.len(), 1);
    let an = a.analysis.expect("analysis");
    assert!(an.beat.is_some() && an.fit.is_some());
    assert!(a.ab_b);
    let b = a.ab_other.expect("A/B side");
    assert!(b.settings.tune.enabled && b.settings.reverb.enabled);
    // 1.2.1 had no Humanize, Flex and Analog: they load as 0 % (LIESMICH promises this)
    let s = b.settings;
    assert_eq!(
        (s.tune.humanize_pct, s.tune.flex_pct, s.eq.analog_pct, s.tone.analog_pct),
        (0.0, 0.0, 0.0, 0.0)
    );
    assert_eq!(s, s.sanitized(), "old settings are in range");
}

#[test]
fn ai_state_of_1_3_loads() {
    let a = load("1.3");
    let s = a.ab_other.expect("A/B side").settings;
    assert_eq!((s.tune.humanize_pct, s.tune.flex_pct, s.eq.analog_pct, s.tone.analog_pct), (20.0, 30.0, 35.0, 25.0));
    assert_eq!(s, s.sanitized(), "old settings are in range");
}

#[test]
fn no_parameter_id_of_1_3_disappeared() {
    let now: HashSet<String> = VoxParams::default().param_map().into_iter().map(|(id, _, _)| id).collect();
    let ids = fixture("param-ids-1.3.txt");
    let old: Vec<&str> = ids.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    assert_eq!(old.len(), 86, "1.3 had 86 parameters");
    let missing: Vec<&str> = old.into_iter().filter(|id| !now.contains(*id)).collect();
    assert!(missing.is_empty(), "parameter IDs of 1.3 are gone (projects and automation use them): {missing:?}");
}

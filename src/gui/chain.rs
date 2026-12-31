//! The loaded chain: what goes to Claude and comes back, applying it, undo/redo, A/B, own
//! presets. No drawing here.

use super::status::StatusKind;
use super::text::{redo_text, sung_root, undo_text};
use super::{VoxGui, CLIPBOARD_EMPTY};
use crate::ai::{build_app_prompt, parse_pasted, AiMode, AiRequest, Config};
use crate::host::{scan, SlotJob};
use crate::mic;
use crate::model::{ChainSpec, ExternalStep, Key, Scale, Settings};
use crate::params::{AbSide, HistoryItem};
use crate::user_presets::{self, UserPreset};
use nice_plug::context::gui::ParamSetter;
use std::cell::Cell;
use std::sync::atomic::Ordering;

/// A chain state for undo and redo.
#[derive(Clone)]
pub(super) struct Snap {
    settings: Settings,
    name: String,
    explanation: String,
    /// web pages the AI used for it
    sources: Vec<(String, String)>,
    external: Vec<ExternalStep>,
    /// what it was loaded as (reference for the "modified" mark), if known
    base: Option<Settings>,
}

/// The last settings sent to the host. The host passes parameter changes back with its next
/// audio block, so until then the parameters still report the old values.
pub(super) struct Applied {
    target: Settings,
    before: Settings,
    /// process() count at the time
    tick: u32,
    /// the parameters once they took the change
    settled: Cell<Option<Settings>>,
    /// reference for the "modified" mark when it isn't `settled` (a restored undo step or A/B side)
    base: Option<Settings>,
}

impl VoxGui {
    /// The loaded chain: name, explanation and own plugins with the live settings.
    fn current_spec(&self) -> ChainSpec {
        let settings = self.live_settings();
        let ai = self.params.ai.read();
        ChainSpec { name: ai.chain_name.clone(), explanation: ai.explanation.clone(), external_plugins: ai.external.clone(), settings }
    }

    fn build_request(&mut self, prompt: String) -> AiRequest {
        // the VST3 folder is read once (↻ in the plugin list reads it again)
        let vst3_names = if self.config.use_my_plugins && !self.config.my_plugins.is_empty() {
            self.vst3_list.get_or_insert_with(scan::scan).iter().map(|e| e.name.clone()).collect()
        } else {
            Vec::new()
        };
        let mic_now = self.params.mic();
        let (analysis, history) = {
            let ai = self.params.ai.read();
            (
                ai.analysis.as_ref().map(|a| mic::as_if(a, &mic_now)),
                ai.history.iter().map(|h| (h.prompt.clone(), h.chain_name.clone())).collect(),
            )
        };
        AiRequest {
            prompt,
            current: self.current_spec(),
            tempo: self.shared.tempo.load(Ordering::Relaxed) as f64,
            sample_rate: self.shared.sample_rate.load(Ordering::Relaxed),
            analysis,
            history,
            config: self.config.clone(),
            slot_plugins: self
                .params
                .slots
                .0
                .loaded_names()
                .into_iter()
                .map(|(n, pos, name)| format!("Slot {n} ({}): {name}", pos.label().to_lowercase()))
                .collect(),
            vst3_names,
            voice_profile: match self.params.ai.read().analysis.as_ref() {
                Some(a) if a.vocal_present => None,
                _ => self.config.voice_profile.as_ref().map(|v| mic::as_if(&v.analysis, &mic_now)),
            },
        }
    }

    /// A ready-made wish (chip, beat key), sent the way the mode has it. The prompt line keeps
    /// what the user is typing.
    pub(super) fn send_wish(&mut self, wish: &str) {
        if self.config.mode == AiMode::App {
            self.copy_app_prompt(wish.to_string());
        } else {
            self.generate(wish.to_string());
        }
    }

    /// Subscription mode, step 1: copy a complete prompt for the Claude app.
    pub(super) fn copy_app_prompt(&mut self, prompt: String) {
        // another VoxChain may have changed the settings file meanwhile (plugins, voice profile)
        self.config = Config::load();
        let prompt = prompt.trim().to_string();
        let req = self.build_request(prompt.clone());
        if self.set_clipboard(build_app_prompt(&req)) {
            self.last_prompt = prompt;
            self.set_status_more(
                "✔ Prompt kopiert – in Claude einfügen und senden",
                "✔ Prompt kopiert. In der Claude-App einfügen und senden, Claudes Antwort kopieren (der ```json-Block reicht) und hier „Antwort einfügen“ drücken.",
                StatusKind::Ok,
            );
        } else {
            self.set_status("Zwischenablage nicht verfügbar.", StatusKind::Err);
        }
    }

    /// Subscription mode, step 2: apply the chain Claude answered with.
    pub(super) fn paste_chain(&mut self, setter: &ParamSetter) {
        let Some(text) = self.clipboard_text() else {
            self.set_status(CLIPBOARD_EMPTY, StatusKind::Err);
            return;
        };
        match parse_pasted(&text, &self.current_spec()) {
            Ok(pasted) => {
                let mut warns: Vec<String> = pasted.ignored_note().into_iter().collect();
                let mut spec = pasted.spec;
                warns.extend(removed_note(&spec.match_own_plugins(&self.config.my_plugins)));
                let prompt = if self.last_prompt.is_empty() { "Claude-App".to_string() } else { self.last_prompt.clone() };
                self.apply_spec(setter, &spec, Some(&prompt));
                self.clear_sent_prompt();
                self.last_prompt.clear();
                self.ai_reply = None;
                self.applied_status(&spec, String::new(), &warns);
            }
            Err(e) => self.set_status(e, StatusKind::Err),
        }
    }

    /// "✔ „Name“ angewendet"; own plugins and AI details behind a click. With `warns` (ignored
    /// values, plugins the user doesn't have) it is a warning that names them.
    fn applied_status(&mut self, spec: &ChainSpec, extra: String, warns: &[String]) {
        let text = format!("✔ „{}“ angewendet", spec.name);
        let note = plugin_note(spec);
        if !warns.is_empty() {
            let short = format!("„{}“ angewendet · {}", spec.name, warns.join(" · "));
            self.set_status_more(short, format!("{text}{note}{extra}\n\n{}", warns.join("\n")), StatusKind::Warn);
        } else if note.is_empty() && extra.is_empty() {
            self.set_status(text, StatusKind::Ok);
        } else {
            self.set_status_more(text.clone(), format!("{text}{note}{extra}"), StatusKind::Ok);
        }
    }

    /// Empties the prompt line when a chain came back for exactly what it holds (a chip or the
    /// beat key must not throw away what the user is typing).
    fn clear_sent_prompt(&mut self) {
        if !self.last_prompt.is_empty() && self.prompt.trim() == self.last_prompt.trim() {
            self.prompt.clear();
        }
    }

    pub(super) fn current_name(&self) -> String {
        self.params.ai.read().chain_name.clone()
    }

    /// The current state, for undo/redo and A/B.
    pub(super) fn snap(&self) -> Snap {
        let settings = self.live_settings();
        let ai = self.params.ai.read();
        Snap {
            settings,
            name: ai.chain_name.clone(),
            explanation: ai.explanation.clone(),
            sources: ai.sources.clone(),
            external: ai.external.clone(),
            base: self.baseline(),
        }
    }

    /// Sends settings to the host and remembers them until the parameters report them.
    /// Every apply (preset, AI chain, A/B, undo/redo, user preset) goes through here and keeps
    /// REC as it is.
    pub(super) fn apply_settings(&mut self, setter: &ParamSetter, s: &Settings) {
        let before = self.params.settings();
        let s = &keep_rec(s, &before);
        self.params.apply(setter, s);
        let tick = self.shared.process_ticks.load(Ordering::Relaxed);
        self.applied = Some(Applied { target: s.sanitized(), before, tick, settled: Cell::new(None), base: None });
    }

    /// The parameters after the last apply, once they took it.
    fn settled(&self) -> Option<Settings> {
        let a = self.applied.as_ref()?;
        if let Some(s) = a.settled.get() {
            return Some(s);
        }
        let now = self.params.settings();
        // changed, or the host ran two audio blocks since (it delivers changes with the next one)
        if now != a.before || self.shared.process_ticks.load(Ordering::Relaxed).wrapping_sub(a.tick) >= 2 {
            a.settled.set(Some(now));
            return Some(now);
        }
        None
    }

    /// The current settings, including changes the host has not passed back yet.
    pub(super) fn live_settings(&self) -> Settings {
        match &self.applied {
            Some(a) if self.settled().is_none() => a.target,
            _ => self.params.settings(),
        }
    }

    /// What the current state was loaded as, once the parameters took it.
    pub(super) fn baseline(&self) -> Option<Settings> {
        let s = self.settled()?;
        Some(self.applied.as_ref().and_then(|a| a.base).unwrap_or(s))
    }

    /// Settings differ from the last loaded preset or chain ("*" on the preset display).
    pub(super) fn modified(&self) -> bool {
        self.baseline().is_some_and(|b| !same_sound(&b, &self.params.settings()))
    }

    pub(super) fn push_undo(&mut self, s: Snap) {
        // nothing changed since the last step
        if self.undo.last().is_some_and(|t| t.name == s.name && same_sound(&t.settings, &s.settings)) {
            return;
        }
        self.undo.push(s);
        if self.undo.len() > 40 {
            self.undo.remove(0);
        }
    }

    pub(super) fn apply_spec(&mut self, setter: &ParamSetter, spec: &ChainSpec, prompt: Option<&str>) {
        let before = self.snap();
        // loading what is loaded and unchanged is no step to undo
        let same = before.name == spec.name && !self.modified() && self.applied.as_ref().is_some_and(|a| same_sound(&a.target, &spec.settings.sanitized()));
        if !same {
            self.push_undo(before);
            self.redo.clear();
        }
        self.apply_settings(setter, &spec.settings);
        // a fresh AI explanation or plugins to place: point at the i key
        self.info_new = prompt.is_some() || !spec.external_plugins.is_empty();
        let mut ai = self.params.ai.write();
        ai.chain_name = spec.name.clone();
        ai.explanation = spec.explanation.clone();
        ai.external = spec.external_plugins.clone();
        ai.sources.clear();
        if let Some(p) = prompt {
            ai.history.push(HistoryItem {
                prompt: p.to_string(),
                chain_name: spec.name.clone(),
            });
            let len = ai.history.len();
            if len > 30 {
                ai.history.drain(0..len - 30);
            }
        }
    }

    /// Settings changed for the user (a tip): an own step to undo; the chain keeps its name and
    /// counts as changed.
    pub(super) fn apply_change(&mut self, setter: &ParamSetter, s: &Settings) {
        let before = self.snap();
        let base = self.baseline();
        self.push_undo(before);
        self.redo.clear();
        self.apply_settings(setter, s);
        if let Some(a) = self.applied.as_mut() {
            a.base = base;
        }
    }

    fn restore(&mut self, setter: &ParamSetter, s: &Snap) {
        self.apply_settings(setter, &s.settings);
        if let Some(a) = self.applied.as_mut() {
            a.base = s.base;
        }
        let mut ai = self.params.ai.write();
        ai.chain_name = s.name.clone();
        ai.explanation = s.explanation.clone();
        ai.sources = s.sources.clone();
        ai.external = s.external.clone();
    }

    pub(super) fn undo(&mut self, setter: &ParamSetter) {
        if let Some(prev) = self.undo.pop() {
            let cur = self.snap();
            self.restore(setter, &prev);
            self.redo.push(cur);
            self.set_status(undo_text(&prev.name), StatusKind::Info);
        }
    }

    pub(super) fn redo(&mut self, setter: &ParamSetter) {
        if let Some(next) = self.redo.pop() {
            let cur = self.snap();
            self.restore(setter, &next);
            self.push_undo(cur);
            self.set_status(redo_text(&next.name), StatusKind::Info);
        }
    }

    /// Tooltip of the undo key.
    pub(super) fn undo_tip(&self) -> String {
        let mut t = match self.undo.last() {
            Some(s) => undo_text(&s.name),
            None => "Rückgängig".to_string(),
        };
        if let Some(s) = self.redo.last() {
            t.push_str(&format!("\nRechtsklick: {}", redo_text(&s.name)));
        }
        t
    }

    /// The live version, for the A/B compare.
    fn ab_current(&self) -> AbSide {
        let s = self.snap();
        AbSide { settings: s.settings, chain_name: s.name, explanation: s.explanation, external: s.external }
    }

    /// Swap A and B. The first switch starts B as a copy of A.
    pub(super) fn ab_switch(&mut self, setter: &ParamSetter) {
        let cur = self.ab_current();
        let cur_base = self.baseline();
        let other = self.params.ai.write().ab_other.take();
        let first = other.is_none();
        if let Some(o) = &other {
            self.apply_settings(setter, &o.settings);
            let base = self.ab_other_base.take();
            if let Some(a) = self.applied.as_mut() {
                a.base = base;
            }
        }
        self.ab_other_base = cur_base;
        let mut ai = self.params.ai.write();
        if let Some(o) = other {
            ai.chain_name = o.chain_name;
            ai.explanation = o.explanation;
            ai.external = o.external;
            std::mem::swap(&mut ai.sources, &mut self.ab_other_sources);
        } else {
            self.ab_other_sources = ai.sources.clone();
        }
        ai.ab_other = Some(cur);
        ai.ab_b = !ai.ab_b;
        let (from, to) = if ai.ab_b { ("A", "B") } else { ("B", "A") };
        drop(ai);
        // undo steps belong to the version they were made in
        self.undo.clear();
        self.redo.clear();
        if first {
            self.set_status(format!("{to} = Kopie von {from} – jetzt ändern und vergleichen"), StatusKind::Info);
        }
    }

    pub(super) fn ab_copy_to_other(&mut self) {
        let cur = self.ab_current();
        self.ab_other_base = self.baseline();
        let mut ai = self.params.ai.write();
        ai.ab_other = Some(cur);
        self.ab_other_sources = ai.sources.clone();
        let (from, to) = if ai.ab_b { ("B", "A") } else { ("A", "B") };
        drop(ai);
        self.set_status(format!("{from} nach {to} kopiert"), StatusKind::Info);
    }

    pub(super) fn load_user_preset(&mut self, setter: &ParamSetter, up: &UserPreset) {
        self.apply_spec(setter, &up.spec, None);
        self.ai_reply = None;
        if up.has_slots() {
            // the plugins load after this frame; the result comes back through poll_slots()
            self.params.slots.0.post(SlotJob::Restore { cfgs: up.slots.clone(), label: Some(up.spec.name.clone()) });
            self.set_status(format!("„{}“ wird geladen …", up.spec.name), StatusKind::Info);
        } else {
            self.status = None;
        }
    }

    pub(super) fn save_user_preset(&mut self, name: &str, with_slots: bool) -> bool {
        let name = name.trim();
        if name.is_empty() {
            self.set_status("Bitte einen Namen eingeben.", StatusKind::Err);
            return false;
        }
        let spec = ChainSpec { name: name.to_string(), ..self.current_spec() };
        if with_slots {
            // the plugins are asked for their state after this frame, then the preset is
            // written; the result comes back through poll_slots()
            let Some(dir) = user_presets::dir() else {
                self.set_status(user_presets::NO_PRESET_DIR, StatusKind::Err);
                return false;
            };
            self.set_status(format!("„{}“ wird gespeichert …", spec.name), StatusKind::Info);
            self.params.slots.0.post(SlotJob::SavePreset { spec: Box::new(spec), dir });
            return true;
        }
        match user_presets::save(&spec, Vec::new()) {
            Ok(_) => {
                self.set_status(format!("✔ Preset „{}“ gespeichert", spec.name), StatusKind::Ok);
                self.preset_saved(spec.name);
                true
            }
            Err(e) => {
                self.set_status(format!("Nicht gespeichert: {e}"), StatusKind::Err);
                false
            }
        }
    }

    /// The live state is now the preset `name` on disk.
    pub(super) fn preset_saved(&mut self, name: String) {
        self.params.ai.write().chain_name = name;
        // the saved state is the new reference for the "modified" mark
        if self.applied.is_none() || self.settled().is_some() {
            let p = self.params.settings();
            self.applied = Some(Applied { target: p, before: p, tick: 0, settled: Cell::new(Some(p)), base: None });
        }
        self.user_presets = user_presets::list();
    }

    pub(super) fn generate(&mut self, prompt: String) {
        let prompt = prompt.trim().to_string();
        if prompt.is_empty() || self.job.is_running() {
            return;
        }
        // another VoxChain may have changed the settings file meanwhile (API key, profile)
        self.config = Config::load();
        if !self.config.has_key() {
            self.open_settings();
            self.set_status("Kein API-Key (⚙). Oder auf „Abo“ umschalten.", StatusKind::Err);
            return;
        }
        let req = self.build_request(prompt.clone());
        self.last_prompt = prompt;
        self.ai_reply = None;
        self.job.start(req);
    }

    pub(super) fn poll_job(&mut self, setter: &ParamSetter) {
        if let Some(res) = self.job.take_done() {
            match res {
                Ok(out) => {
                    let cost = format!("≈ {:.3} $", out.cost_usd).replace('.', ",");
                    let search = match out.searches {
                        0 => String::new(),
                        1 => " · 1 Websuche".into(),
                        n => format!(" · {n} Websuchen"),
                    };
                    if let Some(mut spec) = out.spec {
                        let warns: Vec<String> = removed_note(&spec.match_own_plugins(&self.config.my_plugins)).into_iter().collect();
                        let prompt = self.last_prompt.clone();
                        self.apply_spec(setter, &spec, Some(&prompt));
                        self.params.ai.write().sources = out.sources;
                        self.clear_sent_prompt();
                        self.applied_status(&spec, format!(" · {:.0} s · {cost}{search}", out.seconds), &warns);
                    } else {
                        let mut text = out.text;
                        if !out.sources.is_empty() {
                            text.push_str("\n\nQuellen:");
                            for (t, u) in out.sources.iter().take(6) {
                                text.push_str(&format!("\n• {t} – {u}"));
                            }
                        }
                        self.ai_reply = Some(text);
                        self.show_info = true;
                        self.set_status(format!("KI hat geantwortet · {cost}{search}"), StatusKind::Info);
                    }
                }
                Err(e) => self.set_status(e, StatusKind::Err),
            }
        }
    }
}

/// `s` with REC as in `now`. REC is a monitoring mode for recording (14 instead of 46 ms
/// latency), not a sound setting: if a preset, AI chain, A/B switch, undo/redo or user preset
/// switched it, the latency would change mid-recording and FL would restart the plugin.
fn keep_rec(s: &Settings, now: &Settings) -> Settings {
    let mut s = *s;
    s.tune.rec = now.tune.rec;
    s
}

/// Same sound: equal apart from REC (switching REC is no change to the preset or an undo step).
fn same_sound(a: &Settings, b: &Settings) -> bool {
    keep_rec(a, b) == *b
}

/// A factory preset on the user's song: the input gain (it belongs to the mic) stays, and so do
/// key, scale and tuning reference once a scale is set (moved along if the preset pitches
/// differently).
pub(super) fn keep_song(preset: &Settings, now: &Settings, own_key: bool) -> Settings {
    let mut s = *preset;
    s.input_gain_db = now.input_gain_db;
    if own_key && now.tune.scale != Scale::Chromatic {
        let beat = now.tune.key.index() as i32 + now.tune.pitch_semi.round() as i32;
        s.tune.key = Key::from_index(sung_root(beat.rem_euclid(12) as usize, s.tune.pitch_semi.round() as i32));
        s.tune.scale = now.tune.scale;
        s.tune.reference_cents = now.tune.reference_cents;
    }
    s
}

/// " · 2 eigene Plugins" when a chain brings own plugins.
fn plugin_note(spec: &ChainSpec) -> String {
    match spec.external_plugins.len() {
        0 => String::new(),
        1 => " · 1 eigenes Plugin (i)".into(),
        n => format!(" · {n} eigene Plugins (i)"),
    }
}

/// Own plugins an AI chain named that are not in "Meine Plugins" (they were left out).
fn removed_note(removed: &[String]) -> Option<String> {
    (!removed.is_empty()).then(|| format!("Nicht in „Meine Plugins“, weggelassen: {}", removed.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::VoxParams;
    use crate::presets;

    #[test]
    fn presets_keep_the_song() {
        let mut now = Settings { input_gain_db: 6.5, ..Default::default() };
        (now.tune.key, now.tune.scale, now.tune.reference_cents) = (Key::A, Scale::Minor, -20.0);
        let mut p = Settings::default();
        p.tune.pitch_semi = 4.0;
        // A minor beat, +4: sung in F minor; back without pitch it is A minor again
        let s = keep_song(&p, &now, true);
        assert_eq!((s.input_gain_db, s.tune.key, s.tune.scale, s.tune.reference_cents), (6.5, Key::F, Scale::Minor, -20.0));
        assert_eq!(keep_song(&Settings::default(), &s, true).tune.key, Key::A);
        assert_eq!(keep_song(&p, &now, false).tune, p.tune);
        // no scale set: the preset decides
        now.tune.scale = Scale::Chromatic;
        assert_eq!(keep_song(&p, &now, true).tune, p.tune);
        assert_eq!((sung_root(9, 4), sung_root(9, 12), sung_root(0, 3)), (5, 9, 9));
    }

    #[test]
    fn applies_keep_rec() {
        for rec in [false, true] {
            let p = VoxParams::default();
            let mut now = p.settings();
            now.tune.rec = rec;
            p.load_like_host(&now);
            let mut chains = presets::all();
            let mut ai = presets::all()[0].clone();
            ai.settings.tune.rec = !rec;
            chains.push(ai);
            for spec in &chains {
                let sent = keep_rec(&spec.settings, &p.settings());
                assert!(!p.changed_by(&sent).contains(&"tune_rec"), "{}: REC switched", spec.name);
                assert_eq!(sent.tune.rec, rec);
                // everything else comes from the chain
                assert!(same_sound(&sent, &spec.settings));
            }
        }
        // REC alone is no sound change ("*" on the preset, undo step), anything else is
        let a = Settings::default();
        let mut b = a;
        b.tune.rec = !a.tune.rec;
        assert!(same_sound(&a, &b) && same_sound(&b, &a));
        b.tune.pitch_semi = 4.0;
        assert!(!same_sound(&a, &b));
    }

    #[test]
    fn applied_chain_warnings() {
        assert_eq!(removed_note(&[]), None);
        assert_eq!(removed_note(&["Soothe2".into(), "Pro-Q 3".into()]).unwrap(), "Nicht in „Meine Plugins“, weggelassen: Soothe2, Pro-Q 3");
    }
}

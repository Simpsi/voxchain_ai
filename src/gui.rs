//! The plugin window: AI prompt panel on the left, the module rack on the right.

use crate::ai::{names_match, build_app_prompt, parse_pasted_chain, AiJob, AiMode, AiRequest, AiStatus, Config, VoiceProfile, BEAT_FIT_PROMPT, MODELS};
use crate::dsp::analyzer::NOTE_NAMES;
use crate::model::{Key, Scale};
use crate::dsp::analyzer::{note_name, AnalysisResult};
use crate::model::{ChainSpec, ExternalStep, Settings, Slot};
use crate::params::{AbSide, HistoryItem, VoxParams};
use crate::theme::{self, *};
use crate::host::{scan, SlotPos, SlotView, NUM_SLOTS};
use crate::spectrum::SpectrumView;
use crate::user_presets::{self, UserPreset};
use crate::{plugins, presets, Shared, ANALYSIS_START, ANALYSIS_STOP};
use egui::{
    pos2, vec2, Align, Align2, Color32, CornerRadius, FontId, Layout, Margin, RichText, Sense,
    Stroke, Ui,
};
use nice_plug::context::gui::{GuiContext, ParamSetter};
use nice_plug_egui::{create_egui_editor, EguiEditor, EguiEditorState, EguiNiceSettings, KeyCapture, NiceEguiApp, RepaintNotifier};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

pub const WIDTH: f64 = 1120.0;
pub const HEIGHT: f64 = 720.0;

const QUICK: &[&str] = &[
    "mehr Hall",
    "trockener",
    "mehr Autotune",
    "natürlicher",
    "weniger Zischen",
    "mehr Air",
    "wärmer",
    "mehr Druck",
    "breiter",
];

/// Help window: (section, bullet points). Everything explanatory lives here, not in the main UI.
const HELP: &[(&str, &[&str])] = &[
    (
        "Schnellstart",
        &[
            "VoxChain als Insert auf deine Vocal-Spur im FL-Mixer legen.",
            "Oben ein Preset wählen oder links beschreiben, wie es klingen soll.",
            "Mit kurzen Sätzen oder den Chips nachschärfen („mehr Hall“, „härter“). ⟲ nimmt die letzte Änderung zurück.",
        ],
    ),
    (
        "KI: Abo oder API",
        &[
            "Claude-App (Abo): „Prompt kopieren“, in der Claude-App einfügen und senden, die Antwort kopieren (der ```json-Block reicht) und „Chain einfügen“ drücken.",
            "API: „Chain bauen“ läuft direkt aus dem Plugin und braucht einen API-Key (⚙). Die API wird getrennt vom Abo abgerechnet, meist ein paar Cent pro Chain. Max-, Ultra- und Team-Pläne enthalten monatliche API-Credits.",
            "Der API-Key liegt nur lokal auf deinem PC, nicht im FL-Projekt.",
        ],
    ),
    (
        "Analyse & Beat",
        &[
            "„Analysieren“ drücken und den Song in FL abspielen (bis 30 s). Danach kennt die KI Pegel, Rauschen, Tonumfang und, mit Sidechain, den Beat.",
            "Tonart übernehmen: stellt Key und Scale bei Tune auf die erkannte Tonart.",
            "Pegel an Beat: setzt den Output so, dass die Stimme ca. 4 dB über dem Beat liegt (1–4 kHz).",
            "Auto-Gain: bringt den Input auf etwa −18 dBFS RMS.",
            "An Beat anpassen: Die KI stimmt Pegel, Präsenz, Tonart und Raum auf den Beat ab.",
            "Stimmprofil speichern: merkt sich Stimmlage und Klang deiner Stimme (mit deinem Mic). Die KI nutzt es in allen Projekten, wenn keine aktuelle Analyse da ist. Löschen unter ⚙.",
            "Spektrum (links unten): weiß deine Stimme nach VoxChain, blau der Beat. Die Zahl zeigt, wie weit die Stimme bei 1–4 kHz über dem Beat liegt.",
        ],
    ),
    (
        "Beat verbinden (Sidechain)",
        &[
            "Beat und Vocals liegen auf eigenen Mixer-Tracks, VoxChain sitzt auf dem Vocal-Track.",
            "Vocal-Track im Mixer anklicken, dann auf dem Beat-Track den Routing-Pfeil rechtsklicken und „Sidechain to this track“ wählen. Der Beat läuft normal weiter auf den Master.",
            "In FLs Plugin-Fenster oben links aufs Zahnrad (nicht das ⚙ von VoxChain), dann Processing › Connections: bei „Beat (Sidechain)“ statt „--“ die 1 wählen.",
            "Play drücken: Die BEAT-Anzeige oben muss sich bewegen.",
        ],
    ),
    (
        "Presets",
        &[
            "Werks-Presets sind nach Sound benannt und gute Startpunkte.",
            "Die Artist-Presets (Lucy Bedroque, che) sind eigene Annäherungen, gebaut aus Beschreibungen der Songs, keine Original-Settings. Danach mit der KI oder den Knöpfen an deine Stimme und deinen Beat anpassen.",
            "Unter dem Chain-Namen links klappt „Erklärung“ auf, was eine Chain macht.",
            "Eigene Presets: Preset-Menü › „+ Aktuelle speichern…“. Mit „Plugin-Slots mitspeichern“ kommen deine geladenen VST3s samt Einstellungen mit (🔌 im Menü). ✖ zweimal klicken = Löschen.",
            "Die Dateien liegen in %APPDATA%\\VoxChain\\Presets. Zum Teilen die .json weitergeben: Inhalt kopieren und mit „Chain einfügen“ laden.",
            "A/B (neben ⟲): zwei Versionen vergleichen. Beim ersten Umschalten startet B als Kopie von A, Rechtsklick kopiert die aktive Version auf die andere Seite. Beide werden mit dem Projekt gespeichert.",
        ],
    ),
    (
        "Pitch & Formant",
        &[
            "Im Tune-Modul. Pitch transponiert die Stimme (±12 Halbtöne, z. B. +3…+5 für Pitched-Up-Vocals), Formant macht sie kleiner und heller (+) oder größer und dunkler (−), ohne die Tonhöhe zu ändern.",
            "Beides braucht Tune an. Amount 0 % = nur Pitch/Formant ohne Autotune. Startpunkt: Preset „Pitched-Up Digicore“.",
        ],
    ),
    (
        "Meine Plugins",
        &[
            "⚙ › Meine Plugins › „Liste…“: „Scannen“ liest FLs Plugin-Datenbank (inkl. Fruity-Plugins) und den VST3-Ordner. Die Liste kannst du bearbeiten, ein Plugin pro Zeile.",
            "Ist „In KI-Chains verwenden“ an, darf die KI deine Plugins einbauen, z. B. „Chain mit meinem Auto-Tune“. Links unter dem Chain-Namen steht dann, welches Plugin in welchen Insert-Slot kommt und wie du es einstellst (📋 kopiert die Anleitung).",
            "FL-eigene Plugins setzt du selbst im Mixer ein, über oder unter VoxChain. VST3-Plugins kann die KI in einen VoxChain-Slot legen: „In Slot laden“ reicht. Ersetzt ein Plugin ein Modul, schaltet die KI das Modul aus.",
        ],
    ),
    (
        "Plugin-Slots",
        &[
            "„+ Plugin laden“ oben im Rack lädt bis zu 4 VST3-Plugins aus deinem VST3-Ordner direkt in VoxChain. Alles wird mit dem FL-Projekt gespeichert.",
            "Pre: direkt nach Input, vor Gate und Tune. Mid: nach Tone & Air, vor Double/Delay/Hall. Post: nach Delay/Hall, vor dem Limiter. Pre und Mid laufen mono, Post stereo.",
            "„Fenster“ öffnet die Oberfläche des Plugins, der Schalter links schaltet es auf Bypass.",
            "Nur VST3. FL-eigene Plugins (Fruity …) und VST2 lassen sich nicht laden. Stürzt ein geladenes Plugin ab, reißt es FL mit – wie in jedem Host.",
        ],
    ),
    (
        "Bedienung",
        &[
            "Knöpfe: ziehen zum Drehen, Shift = fein, Doppelklick = Standardwert, Mausrad geht auch.",
            "Der Schalter links oben in jedem Modul schaltet es an und aus.",
            "Wenn Tippen im Plugin-Fenster nicht geht: Text woanders schreiben, kopieren und „Einfügen“ nutzen.",
            "Fenster zu groß oder zu klein: ⚙ › Fenstergröße (70–150 %). Wächst das FL-Fenster nicht mit, Plugin-Fenster einmal schließen und neu öffnen.",
        ],
    ),
    (
        "Latenz",
        &[
            "Tune braucht ca. 40 ms Vorlauf (Anzeige oben rechts). FL gleicht das beim Abspielen aus.",
            "Beim Einsingen Tune ausschalten, sonst hörst du dich verzögert.",
        ],
    ),
];

pub fn create(
    params: Arc<VoxParams>,
    shared: Arc<Shared>,
    state: Arc<EguiEditorState>,
    repaint: RepaintNotifier,
    job: AiJob,
) -> Option<VoxEditor> {
    let app = VoxGui::new(params, shared, job);
    let inner = create_egui_editor(state.clone(), repaint, EguiNiceSettings::new().with_tile("VoxChain AI"), app)?;
    Some(VoxEditor { inner, state })
}

/// The egui editor, but with the UI size (zoom) included in the size reported to the host.
/// nice-plug-egui reports the unzoomed size, so at 130 % FL would open a frame that is too
/// small for the window (and at 80 % one that is too big).
pub struct VoxEditor {
    inner: EguiEditor<VoxGui>,
    state: Arc<EguiEditorState>,
}

impl nice_plug::editor::Editor for VoxEditor {
    type Handle = <EguiEditor<VoxGui> as nice_plug::editor::Editor>::Handle;

    fn spawn(
        &self,
        parent: Option<nice_plug::editor::ParentWindowHandle>,
        wait_for_parent: bool,
        fallback_scale_factor: Option<f64>,
        gui_context: GuiContext,
        host: Option<nice_plug::editor::HostMethods>,
    ) -> Result<nice_plug::editor::SpawnedEditor<Self::Handle>, Box<dyn std::error::Error>> {
        self.inner.spawn(parent, wait_for_parent, fallback_scale_factor, gui_context, host)
    }

    fn size(&self) -> nice_plug::editor::dpi::NativeSize<u32> {
        use nice_plug::editor::dpi::{LogicalSize, NativeSize, Size};
        let z = self.state.user_scale_factor() as f64;
        let l = self.state.logical_size();
        let p = self.state.physical_size();
        if (z - 1.0).abs() < 1e-4 || l.width <= 0.0 {
            return self.inner.size();
        }
        // same arithmetic as egui-baseview when it creates the window: logical × zoom × scale
        let scale = p.width as f64 / l.width as f64;
        NativeSize::from_size(Size::Logical(LogicalSize::new(l.width as f64 * z, l.height as f64 * z)), scale)
    }

    fn resize_hint(&self) -> nice_plug::editor::ResizeHint {
        self.inner.resize_hint()
    }

    fn track_info_updated(&self, info: nice_plug::plugin::TrackInfo) {
        self.inner.track_info_updated(info)
    }

    unsafe fn assume_standalone_in_process(&self) {
        unsafe { self.inner.assume_standalone_in_process() }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum StatusKind {
    Info,
    Ok,
    Err,
}

pub struct VoxGui {
    params: Arc<VoxParams>,
    shared: Arc<Shared>,
    job: AiJob,
    gui_ctx: Option<GuiContext>,
    config: Config,
    prompt: String,
    status: Option<(String, StatusKind)>,
    ai_reply: Option<String>,
    undo: Vec<(Settings, String, String, Vec<ExternalStep>)>,
    show_settings: bool,
    key_input: String,
    presets: Vec<presets::Group>,
    clipboard: Option<copypasta::ClipboardContext>,
    last_prompt: String,
    analysis_started: Option<Instant>,
    show_help: bool,
    show_plugins: bool,
    plugins_text: String,
    plugins_note: Option<String>,
    vst3_list: Option<Vec<scan::Entry>>,
    vst3_search: String,
    perf: FramePerf,
    user_presets: Vec<UserPreset>,
    /// own preset whose ✖ was clicked once (second click deletes)
    delete_armed: Option<usize>,
    save_dialog: Option<SaveDialog>,
    spectrum: SpectrumView,
}

/// "Preset speichern" dialog state.
struct SaveDialog {
    name: String,
    with_slots: bool,
}

impl VoxGui {
    pub fn new(params: Arc<VoxParams>, shared: Arc<Shared>, job: AiJob) -> Self {
        // screenshot/demo helper: VOXCHAIN_DEMO=1 fills in an example analysis
        if std::env::var("VOXCHAIN_DEMO").is_ok() {
            use crate::dsp::mix::{BeatResult, FitResult};
            let mut a = AnalysisResult {
                active_seconds: 24.0,
                active_rms_db: -21.3,
                loud_db: -15.2,
                peak_db: -5.8,
                noise_floor_db: -61.0,
                bands_db: vec![-6.0, -5.5, -7.0, -14.0, -22.0, -31.0],
                note_low: Some(50.0),
                note_median: Some(57.0),
                note_high: Some(64.0),
                key: Some("A minor".into()),
                key_root: Some(9),
                key_minor: Some(true),
                key_confidence: 0.55,
                input_gain_db: 0.0,
                vocal_present: true,
                ..Default::default()
            };
            a.beat = Some(BeatResult {
                active_seconds: 26.0,
                rms_db: -13.8,
                peak_db: -0.9,
                crest_db: 12.9,
                bands_db: vec![-3.1, -4.0, -9.5, -13.0, -15.5, -17.0, -18.5, -21.0, -27.0],
                key: Some("A minor".into()),
                key_root: Some(9),
                key_minor: Some(true),
                key_confidence: 0.81,
                centroid_hz: 1850.0,
            });
            a.fit = Some(FitResult {
                seconds: 22.0,
                vocal_rms_db: -19.5,
                beat_rms_db: -13.9,
                vocal_bands_db: vec![-70.0, -48.0, -31.0, -27.0, -26.0, -29.0, -31.5, -36.0, -44.0],
                beat_bands_db: vec![-17.0, -18.0, -23.5, -27.0, -29.5, -31.0, -32.5, -35.0, -41.0],
                output_gain_db: 0.0,
            });
            params.ai.write().analysis = Some(a);
        }
        Self {
            params,
            shared,
            job,
            gui_ctx: None,
            config: Config::load(),
            prompt: String::new(),
            status: None,
            ai_reply: None,
            undo: Vec::new(),
            show_settings: false,
            key_input: String::new(),
            presets: presets::groups(),
            clipboard: None,
            last_prompt: String::new(),
            analysis_started: None,
            show_help: false,
            show_plugins: false,
            plugins_text: String::new(),
            plugins_note: None,
            vst3_list: None,
            vst3_search: String::new(),
            perf: FramePerf::default(),
            user_presets: user_presets::list(),
            delete_armed: None,
            save_dialog: None,
            spectrum: SpectrumView::default(),
        }
    }

    fn clipboard_text(&mut self) -> Option<String> {
        use copypasta::ClipboardProvider;
        if self.clipboard.is_none() {
            self.clipboard = copypasta::ClipboardContext::new().ok();
        }
        self.clipboard.as_mut().and_then(|c| c.get_contents().ok())
    }

    fn set_clipboard(&mut self, text: String) -> bool {
        use copypasta::ClipboardProvider;
        if self.clipboard.is_none() {
            self.clipboard = copypasta::ClipboardContext::new().ok();
        }
        self.clipboard.as_mut().map(|c| c.set_contents(text).is_ok()).unwrap_or(false)
    }

    fn build_request(&self, prompt: String) -> AiRequest {
        let (analysis, history) = {
            let ai = self.params.ai.read();
            (
                ai.analysis.clone(),
                ai.history.iter().map(|h| (h.prompt.clone(), h.chain_name.clone())).collect(),
            )
        };
        AiRequest {
            prompt,
            current: self.params.settings(),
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
            vst3_names: if self.config.use_my_plugins && !self.config.my_plugins.is_empty() {
                scan::scan().into_iter().map(|e| e.name).collect()
            } else {
                Vec::new()
            },
            voice_profile: match self.params.ai.read().analysis.as_ref() {
                Some(a) if a.vocal_present => None,
                _ => self.config.voice_profile.as_ref().map(|v| v.analysis.clone()),
            },
        }
    }

    /// Subscription mode, step 1: copy a complete prompt for the Claude app.
    fn copy_app_prompt(&mut self, prompt: String) {
        let prompt = prompt.trim().to_string();
        let text = build_app_prompt(&self.build_request(prompt.clone()));
        if self.set_clipboard(text) {
            self.last_prompt = prompt;
            self.set_status(
                "✔ Kopiert. In Claude einfügen, Antwort kopieren, dann „Chain einfügen“.",
                StatusKind::Ok,
            );
        } else {
            self.set_status("Zwischenablage nicht verfügbar.", StatusKind::Err);
        }
    }

    /// Subscription mode, step 2: apply the chain Claude answered with.
    fn paste_chain(&mut self, setter: &ParamSetter) {
        let Some(text) = self.clipboard_text() else {
            self.set_status("Zwischenablage ist leer.", StatusKind::Err);
            return;
        };
        match parse_pasted_chain(&text, &self.params.settings()) {
            Ok(spec) => {
                let prompt = if self.last_prompt.is_empty() { "Claude-App".to_string() } else { self.last_prompt.clone() };
                self.apply_spec(setter, &spec, Some(&prompt));
                self.last_prompt.clear();
                self.prompt.clear();
                self.ai_reply = None;
                self.set_status(format!("✔ „{}“ angewendet{}", spec.name, plugin_note(&spec)), StatusKind::Ok);
            }
            Err(e) => self.set_status(e, StatusKind::Err),
        }
    }

    fn set_status(&mut self, text: impl Into<String>, kind: StatusKind) {
        self.status = Some((text.into(), kind));
    }

    fn current_name(&self) -> String {
        self.params.ai.read().chain_name.clone()
    }

    fn apply_spec(&mut self, setter: &ParamSetter, spec: &ChainSpec, prompt: Option<&str>) {
        let before = self.params.settings();
        let (name, expl, ext) = {
            let ai = self.params.ai.read();
            (ai.chain_name.clone(), ai.explanation.clone(), ai.external.clone())
        };
        self.undo.push((before, name, expl, ext));
        if self.undo.len() > 40 {
            self.undo.remove(0);
        }
        self.params.apply(setter, &spec.settings);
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

    fn undo(&mut self, setter: &ParamSetter) {
        if let Some((s, name, expl, ext)) = self.undo.pop() {
            self.params.apply(setter, &s);
            let mut ai = self.params.ai.write();
            ai.chain_name = name;
            ai.explanation = expl;
            ai.external = ext;
            drop(ai);
            self.set_status("⟲ Rückgängig gemacht", StatusKind::Info);
        }
    }

    /// The live version, for the A/B compare.
    fn ab_current(&self) -> AbSide {
        let ai = self.params.ai.read();
        AbSide {
            settings: self.params.settings(),
            chain_name: ai.chain_name.clone(),
            explanation: ai.explanation.clone(),
            external: ai.external.clone(),
        }
    }

    /// Swap A and B. The first switch starts B as a copy of A.
    fn ab_switch(&mut self, setter: &ParamSetter) {
        let cur = self.ab_current();
        let other = self.params.ai.write().ab_other.take();
        if let Some(o) = &other {
            self.params.apply(setter, &o.settings);
        }
        let mut ai = self.params.ai.write();
        if let Some(o) = other {
            ai.chain_name = o.chain_name;
            ai.explanation = o.explanation;
            ai.external = o.external;
        }
        ai.ab_other = Some(cur);
        ai.ab_b = !ai.ab_b;
        drop(ai);
        // undo steps belong to the version they were made in
        self.undo.clear();
    }

    fn ab_copy_to_other(&mut self) {
        let cur = self.ab_current();
        let mut ai = self.params.ai.write();
        ai.ab_other = Some(cur);
        let (from, to) = if ai.ab_b { ("B", "A") } else { ("A", "B") };
        drop(ai);
        self.set_status(format!("{from} nach {to} kopiert"), StatusKind::Info);
    }

    fn load_user_preset(&mut self, setter: &ParamSetter, up: &UserPreset) {
        self.apply_spec(setter, &up.spec, None);
        self.ai_reply = None;
        if up.has_slots() {
            self.params.slots.0.restore(up.slots.clone());
            let n = up.slots.iter().filter(|s| !s.path.is_empty()).count();
            let failed = (0..NUM_SLOTS).filter(|&i| self.params.slots.0.view(i).error.is_some()).count();
            if failed > 0 {
                self.set_status(format!("„{}“ geladen, {failed} von {n} Plugins fehlen (siehe Slots)", up.spec.name), StatusKind::Err);
            } else {
                self.set_status(format!("✔ „{}“ geladen (mit {n} Plugin{})", up.spec.name, if n == 1 { "" } else { "s" }), StatusKind::Ok);
            }
        } else {
            self.status = None;
        }
    }

    fn save_user_preset(&mut self, name: &str, with_slots: bool) -> bool {
        let name = name.trim();
        if name.is_empty() {
            self.set_status("Bitte einen Namen eingeben.", StatusKind::Err);
            return false;
        }
        let (explanation, external) = {
            let ai = self.params.ai.read();
            (ai.explanation.clone(), ai.external.clone())
        };
        let spec = ChainSpec { name: name.to_string(), explanation, external_plugins: external, settings: self.params.settings() };
        let slots = if with_slots { self.params.slots.0.snapshot() } else { Vec::new() };
        match user_presets::save(&spec, slots) {
            Ok(_) => {
                self.params.ai.write().chain_name = spec.name.clone();
                self.user_presets = user_presets::list();
                self.set_status(format!("✔ Preset „{}“ gespeichert", spec.name), StatusKind::Ok);
                true
            }
            Err(e) => {
                self.set_status(format!("Nicht gespeichert: {e}"), StatusKind::Err);
                false
            }
        }
    }

    fn generate(&mut self, prompt: String) {
        let prompt = prompt.trim().to_string();
        if prompt.is_empty() || self.job.is_running() {
            return;
        }
        if !self.config.has_key() {
            self.show_settings = true;
            self.set_status("Kein API-Key (⚙). Oder „Claude-App (Abo)“ nutzen.", StatusKind::Err);
            return;
        }
        let req = self.build_request(prompt.clone());
        self.last_prompt = prompt;
        self.ai_reply = None;
        self.job.start(req);
    }

    fn poll_job(&mut self, setter: &ParamSetter) {
        if let Some(res) = self.job.take_done() {
            match res {
                Ok(out) => {
                    let cost = format!("≈ {:.3} $", out.cost_usd).replace('.', ",");
                    let search = match out.searches {
                        0 => String::new(),
                        1 => " · 1 Websuche".into(),
                        n => format!(" · {n} Websuchen"),
                    };
                    if let Some(spec) = out.spec {
                        let prompt = self.last_prompt.clone();
                        self.apply_spec(setter, &spec, Some(&prompt));
                        self.params.ai.write().sources = out.sources;
                        self.prompt.clear();
                        self.set_status(
                            format!("✔ „{}“ angewendet{} · {:.0} s · {cost}{search}", spec.name, plugin_note(&spec), out.seconds),
                            StatusKind::Ok,
                        );
                    } else {
                        let mut text = out.text;
                        if !out.sources.is_empty() {
                            text.push_str("\n\nQuellen:");
                            for (t, u) in out.sources.iter().take(6) {
                                text.push_str(&format!("\n• {t} – {u}"));
                            }
                        }
                        self.ai_reply = Some(text);
                        self.set_status(format!("KI hat geantwortet · {cost}{search}"), StatusKind::Info);
                    }
                }
                Err(e) => self.set_status(e, StatusKind::Err),
            }
        }
    }

    fn poll_analysis(&mut self) {
        let res = self.shared.analysis_result.lock().take();
        if let Some(r) = res {
            self.analysis_started = None;
            match (r.vocal_present, r.beat.is_some()) {
                (false, false) => {
                    self.set_status("Nichts erkannt – Play drücken, während Vocals laufen.", StatusKind::Err);
                }
                (true, false) => {
                    self.set_status(format!("✔ Vocals analysiert ({:.0} s), kein Beat am Sidechain", r.active_seconds), StatusKind::Ok);
                    self.params.ai.write().analysis = Some(r);
                }
                (false, true) => {
                    self.set_status("✔ Beat analysiert (ohne Gesang)", StatusKind::Ok);
                    self.params.ai.write().analysis = Some(r);
                }
                (true, true) => {
                    self.set_status(format!("✔ Vocals + Beat analysiert ({:.0} s)", r.active_seconds), StatusKind::Ok);
                    self.params.ai.write().analysis = Some(r);
                }
            }
        }
    }
}

fn key_label(root: usize, minor: bool) -> String {
    format!("{}-{}", NOTE_NAMES[root % 12], if minor { "Moll" } else { "Dur" })
}

// ---------------------------------------------------------------------------------------------
// App
// ---------------------------------------------------------------------------------------------

impl NiceEguiApp for VoxGui {
    fn build(
        &mut self,
        egui_ctx: egui::Context,
        nice_gui_ctx: GuiContext,
        _frame: &mut nice_plug_egui::Frame,
    ) -> Result<(), nice_plug_egui::baseview::HandlerError> {
        self.gui_ctx = Some(nice_gui_ctx);
        theme::apply_visuals(&egui_ctx);
        theme::install_fonts(&egui_ctx);
        // the UI size is set in the settings only (Ctrl +/- would also resize the host window)
        egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
        Ok(())
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut nice_plug_egui::Frame) {
        let t0 = std::time::Instant::now();
        self.ui_inner(ui, frame);
        self.perf.record(t0.elapsed());
    }
}

/// Optional frame-time log (env VOXCHAIN_PERF=1), printed every 3 s to stderr.
#[derive(Default)]
struct FramePerf {
    enabled: Option<bool>,
    frames: u32,
    total: std::time::Duration,
    max: std::time::Duration,
    since: Option<std::time::Instant>,
}

impl FramePerf {
    fn record(&mut self, d: std::time::Duration) {
        let on = *self.enabled.get_or_insert_with(|| std::env::var_os("VOXCHAIN_PERF").is_some());
        if !on {
            return;
        }
        let since = *self.since.get_or_insert_with(std::time::Instant::now);
        self.frames += 1;
        self.total += d;
        self.max = self.max.max(d);
        let el = since.elapsed().as_secs_f32();
        if el >= 3.0 {
            eprintln!(
                "[gui] {:.1} fps, ui avg {:.2} ms, max {:.2} ms",
                self.frames as f32 / el,
                self.total.as_secs_f32() * 1000.0 / self.frames.max(1) as f32,
                self.max.as_secs_f32() * 1000.0
            );
            *self = FramePerf { enabled: Some(true), ..Default::default() };
        }
    }
}

impl VoxGui {
    fn ui_inner(&mut self, ui: &mut Ui, frame: &mut nice_plug_egui::Frame) {
        let Some(gui_ctx) = self.gui_ctx.clone() else {
            return;
        };
        let setter = gui_ctx.param_setter();
        self.poll_job(&setter);
        self.poll_analysis();
        if self.job.is_running() || self.shared.analysis_running.load(Ordering::Relaxed) {
            ui.ctx().request_repaint();
        }

        self.header(ui, &setter);
        egui::Panel::left("ai_panel")
            .exact_size(345.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(PANEL).inner_margin(Margin::same(12)))
            .show(ui, |ui| self.ai_panel(ui, &setter));
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG).inner_margin(Margin::same(10)))
            .show(ui, |ui| self.rack(ui, &setter));

        if self.show_settings {
            self.settings_window(ui.ctx());
        }
        if self.show_help {
            self.help_window(ui.ctx());
        }
        if self.show_plugins {
            self.plugins_window(ui.ctx());
        }
        if self.save_dialog.is_some() {
            self.save_window(ui.ctx());
        }

        // let FL Studio keep its shortcuts unless the user is typing in one of our text fields
        let typing = ui.ctx().egui_wants_keyboard_input();
        frame.set_key_capture(if typing { KeyCapture::CaptureAll } else { KeyCapture::IgnoreAll });
    }
}

impl VoxGui {
    fn header(&mut self, ui: &mut Ui, setter: &ParamSetter) {
        egui::Panel::top("header")
            .exact_size(80.0)
            .frame(egui::Frame::new().fill(Color32::from_rgb(9, 9, 12)).inner_margin(Margin::symmetric(14, 8)))
            .show(ui, |ui| {
                let full = ui.max_rect();
                ui.horizontal_centered(|ui| {
                    // chrome logo with sigil flourishes
                    let (logo_rect, _) = ui.allocate_exact_size(vec2(222.0, 60.0), Sense::hover());
                    let painter = ui.painter();
                    let c = logo_rect.center() + vec2(0.0, -4.0);
                    let orn = Color32::from_rgba_unmultiplied(214, 219, 226, 110);
                    let tr = chrome_text_font(painter, c, Align2::CENTER_CENTER, "VOXCHAIN", logo_font(31.0));
                    sigil_flourish(painter, pos2(tr.left() - 2.0, c.y + 2.0), 26.0, -1.0, 1.0, orn);
                    sigil_flourish(painter, pos2(tr.right() + 2.0, c.y + 2.0), 26.0, 1.0, 1.0, orn);
                    thorn(painter, pos2(c.x, tr.top() + 2.0), vec2(0.0, -1.0), 9.0, 2.0, orn);
                    painter.text(
                        c + vec2(0.0, 22.0),
                        Align2::CENTER_CENTER,
                        "A I   V O C A L   R A C K",
                        FontId::proportional(9.0),
                        DIM,
                    );
                    ui.add_space(10.0);

                    // presets (grouped: factory + artist-inspired)
                    let name = self.current_name();
                    let label = if name.is_empty() {
                        "Preset / Chain wählen".to_string()
                    } else {
                        // "Knot Me · Lucy Bedroque Style" -> "Knot Me" (the panel shows the full name)
                        name.split(" · ").next().unwrap_or(&name).to_string()
                    };
                    let mut chosen: Option<(usize, usize)> = None;
                    let mut chosen_user: Option<usize> = None;
                    let mut delete_user: Option<usize> = None;
                    let mut open_save = false;
                    let picker_resp = picker(ui, &label, 220.0).on_hover_text("Preset laden oder speichern");
                    if picker_resp.clicked() {
                        self.user_presets = user_presets::list();
                        self.delete_armed = None;
                    }
                    let mut arm_delete: Option<usize> = None;
                    egui::Popup::menu(&picker_resp)
                        .gap(4.0)
                        // the delete buttons of own presets must not close the list
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                        .show(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            ui.spacing_mut().button_padding.y = 3.0;
                            ui.horizontal_top(|ui| {
                                let n = self.presets.len();
                                for (gi, g) in self.presets.iter().enumerate() {
                                    ui.vertical(|ui| {
                                        ui.set_width(if gi == 0 { 170.0 } else { 215.0 });
                                        menu_header(ui, g.title);
                                        for (pi, p) in g.presets.iter().enumerate() {
                                            let selected = p.spec.name == name;
                                            let r = ui.add(egui::Button::selectable(selected, p.label.as_str()).min_size(vec2(ui.available_width(), 0.0)));
                                            if r.clicked() {
                                                chosen = Some((gi, pi));
                                                ui.close();
                                            }
                                        }
                                    });
                                    if gi + 1 < n {
                                        ui.add_space(6.0);
                                        let (r, _) = ui.allocate_exact_size(vec2(1.0, 250.0), Sense::hover());
                                        ui.painter().vline(r.center().x, r.y_range(), Stroke::new(1.0, Color32::from_rgb(52, 56, 64)));
                                        ui.add_space(6.0);
                                    }
                                }
                                // own presets
                                ui.add_space(6.0);
                                let (r, _) = ui.allocate_exact_size(vec2(1.0, 250.0), Sense::hover());
                                ui.painter().vline(r.center().x, r.y_range(), Stroke::new(1.0, Color32::from_rgb(52, 56, 64)));
                                ui.add_space(6.0);
                                ui.vertical(|ui| {
                                    ui.set_width(190.0);
                                    menu_header(ui, "MEINE PRESETS");
                                    if ui
                                        .add(egui::Button::selectable(false, RichText::new("+ Aktuelle speichern…").color(ICE)).min_size(vec2(ui.available_width(), 0.0)))
                                        .clicked()
                                    {
                                        open_save = true;
                                        ui.close();
                                    }
                                    egui::ScrollArea::vertical().id_salt("user_presets").max_height(228.0).show(ui, |ui| {
                                        for (i, up) in self.user_presets.iter().enumerate() {
                                            let short: String = if up.spec.name.chars().count() > 22 {
                                                up.spec.name.chars().take(21).chain(std::iter::once('…')).collect()
                                            } else {
                                                up.spec.name.clone()
                                            };
                                            let text = if up.has_slots() { format!("{short} 🔌") } else { short };
                                            let r = ui
                                                .add(egui::Button::selectable(up.spec.name == name, text).min_size(vec2(ui.available_width(), 0.0)))
                                                .on_hover_text(if up.has_slots() { format!("{} · mit Plugin-Slots", up.spec.name) } else { up.spec.name.clone() });
                                            // delete button laid over the right end of the row (added last = on top)
                                            let armed = self.delete_armed == Some(i);
                                            let x_rect = egui::Rect::from_min_size(pos2(r.rect.right() - 20.0, r.rect.top()), vec2(20.0, r.rect.height()));
                                            let del = ui
                                                .put(
                                                    x_rect,
                                                    egui::Button::new(RichText::new(if armed { "✔" } else { "✖" }).size(10.0).color(if armed { BAD } else { FAINT }))
                                                        .frame(false),
                                                )
                                                .on_hover_text(if armed { "Wirklich löschen" } else { "Löschen" });
                                            if del.clicked() {
                                                if armed {
                                                    delete_user = Some(i);
                                                } else {
                                                    arm_delete = Some(i);
                                                }
                                            } else if r.clicked() {
                                                chosen_user = Some(i);
                                                ui.close();
                                            }
                                        }
                                    });
                                });
                            });
                        });
                    if arm_delete.is_some() {
                        self.delete_armed = arm_delete;
                    }
                    if open_save {
                        self.open_save_dialog();
                    }
                    if let Some(i) = chosen_user {
                        let up = self.user_presets[i].clone();
                        self.load_user_preset(setter, &up);
                    }
                    if let Some(i) = delete_user {
                        let up = self.user_presets[i].clone();
                        match user_presets::delete(&up) {
                            Ok(()) => self.set_status(format!("Preset „{}“ gelöscht", up.spec.name), StatusKind::Info),
                            Err(e) => self.set_status(format!("Nicht gelöscht: {e}"), StatusKind::Err),
                        }
                        self.user_presets = user_presets::list();
                        self.delete_armed = None;
                    }
                    if let Some((gi, pi)) = chosen {
                        let spec = self.presets[gi].presets[pi].spec.clone();
                        self.apply_spec(setter, &spec, None);
                        self.ai_reply = None;
                        self.status = None;
                    }

                    if button(ui, "⟲", Btn::Secondary, !self.undo.is_empty(), 30.0)
                        .on_hover_text("Rückgängig: letzte KI-/Preset-Änderung zurücknehmen")
                        .clicked()
                    {
                        self.undo(setter);
                    }
                    let mut ab: Option<bool> = None; // Some(false) = switch, Some(true) = copy over
                    ui.scope(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        let b_live = self.params.ai.read().ab_b;
                        for (is_b, l) in [(false, "A"), (true, "B")] {
                            let on = b_live == is_b;
                            let r = button(ui, l, if on { Btn::Primary } else { Btn::Secondary }, true, 24.0).on_hover_text(if on {
                                "Aktive Version"
                            } else {
                                "A/B-Vergleich: umschalten · Rechtsklick: aktive Version hierher kopieren"
                            });
                            if !on && r.clicked() {
                                ab = Some(false);
                            }
                            if !on && r.secondary_clicked() {
                                ab = Some(true);
                            }
                        }
                    });
                    match ab {
                        Some(false) => self.ab_switch(setter),
                        Some(true) => self.ab_copy_to_other(),
                        None => {}
                    }

                    ui.add_space(8.0);
                    knob(ui, setter, &self.params.in_gain, "Input", true);
                    level_meter(ui, "IN", self.shared.in_peak.load(Ordering::Relaxed));
                    ui.add_space(2.0);
                    knob(ui, setter, &self.params.out_gain, "Output", true);
                    level_meter(ui, "OUT", self.shared.out_peak.load(Ordering::Relaxed));
                    ui.add_space(2.0);
                    level_meter(ui, "BEAT", self.shared.beat_peak.load(Ordering::Relaxed));

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if button(ui, "⚙", Btn::Secondary, true, 32.0).on_hover_text("Einstellungen").clicked() {
                            self.show_settings = !self.show_settings;
                        }
                        if button(ui, "?", Btn::Secondary, true, 32.0).on_hover_text("Hilfe").clicked() {
                            self.show_help = !self.show_help;
                        }
                        ui.add_space(4.0);
                        let tempo = self.shared.tempo.load(Ordering::Relaxed);
                        let lat = self.shared.latency.load(Ordering::Relaxed) as f32;
                        let sr = self.shared.sample_rate.load(Ordering::Relaxed).max(1.0);
                        ui.allocate_ui_with_layout(vec2(58.0, 40.0), Layout::top_down(Align::Max), |ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            ui.add(egui::Label::new(RichText::new(format!("{tempo:.0} BPM")).size(12.0).color(CHROME_LT)).extend());
                            ui.add(egui::Label::new(RichText::new(format!("{:.0} ms", lat / sr * 1000.0)).size(10.5).color(DIM)).extend())
                                .on_hover_text("Latenz des Plugins (Tune braucht ca. 40 ms)");
                        });
                    });
                });
                barbed_line(
                    ui.painter(),
                    pos2(full.left() + 6.0, full.bottom() + 6.0),
                    pos2(full.right() - 6.0, full.bottom() + 6.0),
                    Color32::from_rgb(74, 79, 87),
                );
            });
    }

    fn ai_panel(&mut self, ui: &mut Ui, setter: &ParamSetter) {
        // live spectrum, pinned to the bottom
        let sr = self.shared.sample_rate.load(Ordering::Relaxed);
        egui::Panel::bottom("spectrum_panel")
            .exact_size(132.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new())
            .show(ui, |ui| {
                let r = ui.max_rect();
                barbed_line(ui.painter(), pos2(r.left() + 6.0, r.top() + 3.0), pos2(r.right() - 10.0, r.top() + 3.0), Color32::from_rgb(58, 62, 70));
                ui.add_space(10.0);
                self.spectrum.show(ui, &self.shared.scope, sr);
            });

        // mode switch
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (mode, label, tip) in [
                (AiMode::App, "Claude-App (Abo)", "Mit deinem Claude-Abo: Prompt kopieren, in der App einfügen, Antwort zurück ins Plugin"),
                (AiMode::Api, "API (automatisch)", "Direkt aus dem Plugin, braucht einen API-Key"),
            ] {
                let on = self.config.mode == mode;
                if button(ui, label, if on { Btn::Primary } else { Btn::Secondary }, true, 156.0)
                    .on_hover_text(tip)
                    .clicked()
                    && !on
                {
                    self.config.mode = mode;
                    let _ = self.config.save();
                    self.status = None;
                }
            }
        });
        ui.add_space(8.0);
        let app_mode = self.config.mode == AiMode::App;

        let edit = egui::TextEdit::multiline(&mut self.prompt)
            .hint_text("z. B. „Lucy-Bedroque-Chain“ oder „mehr Hall“")
            .desired_rows(3)
            .desired_width(f32::INFINITY)
            .font(FontId::proportional(13.5));
        let resp = ui.add(edit);
        let enter = resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);
        if enter {
            // remove the newline the enter key just inserted
            while self.prompt.ends_with('\n') {
                self.prompt.pop();
            }
        }

        let running = self.job.is_running();
        if app_mode {
            let mut copy = enter;
            ui.horizontal(|ui| {
                if button(ui, "📋 Prompt kopieren", Btn::Primary, true, 150.0)
                    .on_hover_text("Prompt für die Claude-App kopieren")
                    .clicked()
                {
                    copy = true;
                }
                if button(ui, "▶ Chain einfügen", Btn::Special, true, 130.0)
                    .on_hover_text("Claudes Antwort aus der Zwischenablage übernehmen")
                    .clicked()
                {
                    self.paste_chain(setter);
                }
                if button(ui, "✖", Btn::Secondary, true, 30.0).on_hover_text("Leeren").clicked() {
                    self.prompt.clear();
                }
            });
            if copy {
                let p = self.prompt.clone();
                self.copy_app_prompt(p);
            }
        } else {
            let mut go = enter;
            ui.horizontal(|ui| {
                if button(ui, "✨ Chain bauen", Btn::Primary, !running && !self.prompt.trim().is_empty(), 130.0).clicked() {
                    go = true;
                }
                if button(ui, "📋 Einfügen", Btn::Secondary, true, 0.0)
                    .on_hover_text("Text aus der Zwischenablage einfügen")
                    .clicked()
                {
                    if let Some(t) = self.clipboard_text() {
                        if !self.prompt.is_empty() && !self.prompt.ends_with(' ') {
                            self.prompt.push(' ');
                        }
                        self.prompt.push_str(t.trim());
                    }
                }
                if button(ui, "✖", Btn::Secondary, true, 30.0).on_hover_text("Leeren").clicked() {
                    self.prompt.clear();
                }
            });
            if go && !running {
                let p = self.prompt.clone();
                self.generate(p);
            }
        }

        // quick refinements
        ui.add_space(2.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
            for q in QUICK {
                if button(ui, q, Btn::Chip, !running, 0.0).clicked() {
                    if app_mode {
                        self.prompt = q.to_string();
                        self.copy_app_prompt(q.to_string());
                    } else {
                        self.generate(q.to_string());
                    }
                }
            }
        });

        // status line (only when something happened)
        let status = self.job.status.lock().clone();
        if let AiStatus::Running { started, .. } = status {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(14.0).color(CHROME_HI));
                ui.label(RichText::new(format!("Claude baut deine Chain… {:.0} s", started.elapsed().as_secs_f32())).color(TEXT));
            });
        } else if let Some((t, k)) = &self.status {
            ui.add_space(4.0);
            let col = match k {
                StatusKind::Ok => GOOD,
                StatusKind::Err => BAD,
                StatusKind::Info => DIM,
            };
            ui.label(RichText::new(t).size(12.0).color(col));
        }

        ui.add_space(6.0);
        {
            let r = ui.available_rect_before_wrap();
            barbed_line(ui.painter(), pos2(r.left() + 6.0, r.top() + 4.0), pos2(r.right() - 10.0, r.top() + 4.0), Color32::from_rgb(58, 62, 70));
            ui.add_space(10.0);
        }

        // analysis
        self.analysis_box(ui, setter);
        {
            let r = ui.available_rect_before_wrap();
            barbed_line(ui.painter(), pos2(r.left() + 6.0, r.top() + 4.0), pos2(r.right() - 10.0, r.top() + 4.0), Color32::from_rgb(58, 62, 70));
            ui.add_space(10.0);
        }

        // current chain: name, then the explanation folded away
        let (name, expl, sources, external) = {
            let ai = self.params.ai.read();
            (ai.chain_name.clone(), ai.explanation.clone(), ai.sources.clone(), ai.external.clone())
        };
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            if let Some(r) = &self.ai_reply {
                egui::Frame::new()
                    .fill(Color32::from_rgb(30, 26, 44))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::same(8))
                    .show(ui, |ui| {
                        ui.label(RichText::new("KI").size(11.0).strong().color(ICE));
                        ui.label(RichText::new(r).size(12.5));
                    });
                ui.add_space(6.0);
            }
            if !name.is_empty() {
                chain_title(ui, &name);
            }
            if !external.is_empty() {
                self.external_steps(ui, &name, &external);
            }
            if !expl.is_empty() || !sources.is_empty() {
                egui::CollapsingHeader::new(RichText::new("Erklärung").size(11.5).color(DIM))
                    .id_salt("chain_explanation")
                    .default_open(false)
                    .show(ui, |ui| {
                        if !expl.is_empty() {
                            ui.label(RichText::new(&expl).size(12.0).color(Color32::from_rgb(205, 205, 220)));
                        }
                        if !sources.is_empty() {
                            ui.add_space(4.0);
                            for (t, u) in sources.iter().take(5) {
                                let short: String = t.chars().take(48).collect();
                                ui.hyperlink_to(RichText::new(short).size(11.0), u);
                            }
                        }
                    });
            }
        });
    }

    fn analysis_box(&mut self, ui: &mut Ui, setter: &ParamSetter) {
        let running = self.shared.analysis_running.load(Ordering::Relaxed)
            || self.analysis_started.is_some_and(|t| t.elapsed().as_millis() < 300);
        let analysis: Option<AnalysisResult> = self.params.ai.read().analysis.clone();
        ui.horizontal(|ui| {
            ui.label(RichText::new("🎤 ANALYSE").size(11.5).strong().color(CHROME_LT));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if running {
                    if button(ui, "■ Stop", Btn::Secondary, true, 0.0).clicked() {
                        self.shared.analysis_cmd.store(ANALYSIS_STOP, Ordering::Release);
                    }
                } else if button(ui, "Analysieren", Btn::Secondary, true, 0.0)
                    .on_hover_text("Starten, dann den Song in FL abspielen (bis 30 s)")
                    .clicked()
                {
                    self.shared.analysis_cmd.store(ANALYSIS_START, Ordering::Release);
                    self.analysis_started = Some(Instant::now());
                    self.status = None;
                }
            });
        });

        if running {
            let p = self.shared.analysis_progress.load(Ordering::Relaxed);
            let vs = self.shared.analysis_seconds.load(Ordering::Relaxed);
            let bs = self.shared.analysis_beat_seconds.load(Ordering::Relaxed);
            let playing = self.shared.playing.load(Ordering::Relaxed);
            ui.add(
                egui::ProgressBar::new(p)
                    .desired_width(ui.available_width())
                    .text(format!("Vocals {vs:.0} s · Beat {bs:.0} s")),
            );
            if !playing && vs < 1.0 && bs < 1.0 {
                ui.label(RichText::new("▶ Play in FL drücken").size(11.0).color(WARN));
            }
            return;
        }

        let Some(a) = analysis else {
            return;
        };

        // results
        if a.vocal_present {
            let range = match (a.note_low, a.note_high) {
                (Some(l), Some(h)) => format!(" · {}–{}", note_name(l), note_name(h)),
                _ => String::new(),
            };
            ui.label(
                RichText::new(format!(
                    "Vocals {:.1} dB RMS · Peak {:.1} · Rauschen {:.0}{range}",
                    a.active_rms_db, a.peak_db, a.noise_floor_db
                ))
                .size(11.0)
                .color(DIM),
            );
        }
        match &a.beat {
            Some(b) => {
                let key = b
                    .key
                    .as_ref()
                    .map(|_| format!("{} ({:.0} %)", key_label(b.key_root.unwrap_or(0), b.key_minor.unwrap_or(false)), b.key_confidence * 100.0))
                    .unwrap_or_else(|| "Tonart ?".into());
                let pow = |db: f32| 10f32.powf(db / 10.0);
                let sub = b.bands_db.first().map(|v| pow(*v)).unwrap_or(0.0) + b.bands_db.get(1).map(|v| pow(*v)).unwrap_or(0.0);
                let sub_txt = if sub > 0.45 { " · viel Sub" } else { "" };
                ui.label(RichText::new(format!("Beat {key} · {:.0} dB RMS{sub_txt}", b.rms_db)).size(11.0).color(DIM));
            }
            None => {
                ui.label(RichText::new("Beat nicht verbunden").size(11.0).color(DIM))
                    .on_hover_text("Sidechain einrichten: siehe Hilfe (?)");
            }
        }
        if let Some(f) = &a.fit {
            let m = f.presence_margin_db();
            let col = if (2.0..=7.0).contains(&m) { GOOD } else { WARN };
            ui.label(RichText::new(format!("Stimme über Beat {m:+.1} dB")).size(11.0).color(col))
                .on_hover_text("Präsenz der Stimme gegenüber dem Beat (1–4 kHz). Gut: +3…+6 dB für Rap, +1…+3 dB eingebettet.");
        }

        // actions
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
            let key_src = match &a.beat {
                Some(b) if b.key_root.is_some() && b.key_confidence >= 0.3 => Some((b.key_root.unwrap(), b.key_minor.unwrap_or(false), "Beat")),
                _ => match (a.key_root, a.key_minor) {
                    (Some(r), Some(m)) => Some((r, m, "Vocals")),
                    _ => None,
                },
            };
            if let Some((root, minor, src)) = key_src {
                if button(ui, "Tonart übernehmen", Btn::Chip, true, 0.0)
                    .on_hover_text(format!("Tune auf {} stellen (erkannt aus: {src})", key_label(root, minor)))
                    .clicked()
                {
                    setter.begin_set_parameter(&self.params.tune_key);
                    setter.set_parameter(&self.params.tune_key, Key::from_index(root));
                    setter.end_set_parameter(&self.params.tune_key);
                    setter.begin_set_parameter(&self.params.tune_scale);
                    setter.set_parameter(&self.params.tune_scale, if minor { Scale::Minor } else { Scale::Major });
                    setter.end_set_parameter(&self.params.tune_scale);
                    self.set_status(format!("Tune: {}", key_label(root, minor)), StatusKind::Ok);
                }
            }
            if let Some(f) = &a.fit {
                let target = 4.0;
                let new_out = (f.output_gain_db + (target - f.presence_margin_db())).clamp(-24.0, 12.0);
                if button(ui, "Pegel an Beat", Btn::Chip, true, 0.0)
                    .on_hover_text(format!("Output-Gain auf {new_out:+.1} dB, damit die Stimme ca. 4 dB über dem Beat liegt (1–4 kHz)"))
                    .clicked()
                {
                    setter.begin_set_parameter(&self.params.out_gain);
                    setter.set_parameter(&self.params.out_gain, new_out);
                    setter.end_set_parameter(&self.params.out_gain);
                    self.set_status(format!("Output-Gain auf {new_out:+.1} dB gesetzt"), StatusKind::Ok);
                }
            }
            if a.vocal_present {
                let target = (a.input_gain_db + (-18.0 - a.active_rms_db)).clamp(-24.0, 24.0);
                if button(ui, "Auto-Gain", Btn::Chip, true, 0.0)
                    .on_hover_text(format!("Input-Gain auf {target:+.1} dB setzen (Ziel: −18 dBFS RMS)"))
                    .clicked()
                {
                    setter.begin_set_parameter(&self.params.in_gain);
                    setter.set_parameter(&self.params.in_gain, target);
                    setter.end_set_parameter(&self.params.in_gain);
                    self.set_status(format!("Input-Gain auf {target:+.1} dB gesetzt"), StatusKind::Ok);
                }
                let saved = self
                    .config
                    .voice_profile
                    .as_ref()
                    .is_some_and(|v| v.analysis.active_seconds == a.active_seconds && v.analysis.bands_db == a.bands_db);
                if button(ui, if saved { "✔ Stimmprofil" } else { "Stimmprofil speichern" }, Btn::Chip, !saved, 0.0)
                    .on_hover_text("Stimmlage und Klang deiner Stimme merken. Die KI nutzt das Profil in allen Projekten, wenn keine aktuelle Analyse da ist.")
                    .clicked()
                {
                    self.config.voice_profile = VoiceProfile::from_analysis(&a);
                    match self.config.save() {
                        Ok(()) => self.set_status("✔ Stimmprofil gespeichert", StatusKind::Ok),
                        Err(e) => self.set_status(format!("Nicht gespeichert: {e}"), StatusKind::Err),
                    }
                }
            }
            if a.beat.is_some() {

                let hover = if self.config.mode == AiMode::App {
                    "Kopiert einen Prompt für die Claude-App: Pegel, Präsenz, Tonart und Raum passend zum Beat"
                } else {
                    "Die KI passt Pegel, Präsenz, Tonart und Raum an den Beat an"
                };
                if button(ui, "✨ An Beat anpassen", Btn::Special, !self.job.is_running(), 0.0).on_hover_text(hover).clicked() {
                    if self.config.mode == AiMode::App {
                        self.prompt = BEAT_FIT_PROMPT.to_string();
                        self.copy_app_prompt(BEAT_FIT_PROMPT.to_string());
                    } else {
                        self.generate(BEAT_FIT_PROMPT.to_string());
                    }
                }
            }
        });
    }

    /// The user's own VST3 plugins running inside VoxChain.
    fn slots_card(&mut self, ui: &mut Ui, setter: &ParamSetter, width: f32) {
        let slots = self.params.slots.0.clone();
        let views: Vec<SlotView> = (0..NUM_SLOTS).map(|i| slots.view(i)).collect();
        let free = slots.first_free();
        let mut action: Option<SlotAction> = None;
        let mut list = self.vst3_list.take();
        let mut search = std::mem::take(&mut self.vst3_search);

        card(ui, width, "Plugin-Slots", setter, None, |ui| {
            let total: u32 = views.iter().filter(|v| v.loaded && !v.bypass).map(|v| v.latency).sum();
            if total > 0 {
                let sr = self.shared.sample_rate.load(Ordering::Relaxed).max(1.0);
                ui.label(RichText::new(format!("{:.1} ms", total as f32 / sr * 1000.0)).size(11.0).color(DIM))
                    .on_hover_text("Zusätzliche Latenz durch die Plugins");
            }
        }, |ui, _| {
            ui.vertical(|ui| {
                ui.set_width(width - 24.0);
                for (i, v) in views.iter().enumerate().filter(|(_, v)| v.used) {
                    slot_row(ui, i, v, &mut action);
                }
                let resp = button(ui, "+ Plugin laden", Btn::Secondary, free.is_some(), 0.0)
                    .on_hover_text("Eigenes VST3-Plugin in VoxChain laden");
                egui::Popup::menu(&resp)
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                    .width(320.0)
                    .show(|ui| {
                        if list.is_none() {
                            list = Some(scan::scan());
                        }
                        ui.horizontal(|ui| {
                            ui.add(egui::TextEdit::singleline(&mut search).hint_text("Suchen").desired_width(250.0));
                            if button(ui, "↻", Btn::Chip, true, 0.0).on_hover_text("VST3-Ordner neu lesen").clicked() {
                                list = Some(scan::scan());
                            }
                        });
                        ui.add_space(4.0);
                        let entries = list.as_deref().unwrap_or(&[]);
                        if entries.is_empty() {
                            ui.label(RichText::new("Keine VST3-Plugins gefunden").color(DIM));
                        }
                        let q = search.trim().to_lowercase();
                        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                            for (k, e) in entries.iter().enumerate() {
                                if !q.is_empty() && !e.name.to_lowercase().contains(&q) && !e.vendor.to_lowercase().contains(&q) {
                                    continue;
                                }
                                let text = if e.vendor.is_empty() { e.name.clone() } else { format!("{}  ·  {}", e.name, e.vendor) };
                                if ui.add(egui::Button::selectable(false, text).min_size(vec2(ui.available_width(), 0.0))).clicked() {
                                    action = Some(SlotAction::Load(k));
                                    ui.close();
                                }
                            }
                        });
                    });
            });
        });

        self.vst3_search = search;
        if let Some(a) = action {
            match a {
                SlotAction::Load(k) => {
                    if let (Some(e), Some(i)) = (list.as_ref().and_then(|l| l.get(k)).cloned(), free) {
                        match slots.load(i, &e.path, e.class_name.as_deref(), default_pos(&e.name)) {
                            Ok(name) => self.set_status(format!("✔ {name} in Slot {} geladen", i + 1), StatusKind::Ok),
                            Err(err) => self.set_status(format!("{}: {err}", e.name), StatusKind::Err),
                        }
                    }
                }
                SlotAction::Remove(i) => slots.unload(i),
                SlotAction::Pos(i, pos) => slots.set_pos(i, pos),
                SlotAction::Bypass(i, b) => slots.set_bypass(i, b),
                SlotAction::Editor(i) => {
                    if let Err(e) = slots.open_editor(i) {
                        self.set_status(e, StatusKind::Err);
                    }
                }
            }
        }
        self.vst3_list = list;
    }

    /// Own plugins the current chain wants in the FL mixer.
    fn external_steps(&mut self, ui: &mut Ui, chain: &str, steps: &[ExternalStep]) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("DEINE PLUGINS").size(10.5).strong().color(CHROME_LT));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, "📋", Btn::Chip, true, 0.0).on_hover_text("Anleitung kopieren").clicked() {
                    if self.set_clipboard(external_text(chain, steps)) {
                        self.set_status("✔ Anleitung kopiert", StatusKind::Ok);
                    }
                }
            });
        });
        let loaded = self.params.slots.0.loaded_aliases();
        let mut load: Option<ExternalStep> = None;
        for (slot, title) in STEP_GROUPS {
            let list: Vec<&ExternalStep> = steps.iter().filter(|s| s.slot == slot).collect();
            if list.is_empty() {
                continue;
            }
            ui.label(RichText::new(title).size(10.5).color(DIM));
            for st in list {
                let head = match st.replaces.label() {
                    Some(m) => format!("{} · statt {m}", st.plugin),
                    None => st.plugin.clone(),
                };
                ui.horizontal(|ui| {
                    ui.label(RichText::new(head).size(12.0).strong().color(TEXT));
                    if st.slot.is_internal() && !loaded.iter().any(|n| names_match(n, &st.plugin)) {
                        if button(ui, "In Slot laden", Btn::Chip, true, 0.0).clicked() {
                            load = Some(st.clone());
                        }
                    }
                });
                if !st.settings.is_empty() {
                    ui.label(RichText::new(&st.settings).size(11.5).color(Color32::from_rgb(190, 192, 205)));
                }
                ui.add_space(2.0);
            }
        }
        if let Some(st) = load {
            self.load_step(&st);
        }
    }

    /// Loads a plugin the AI placed in a VoxChain slot.
    fn load_step(&mut self, st: &ExternalStep) {
        let list = self.vst3_list.get_or_insert_with(scan::scan);
        let Some(e) = list.iter().find(|e| names_match(&e.name, &st.plugin)).cloned() else {
            self.set_status(format!("{} nicht als VST3 gefunden – im FL-Mixer einsetzen", st.plugin), StatusKind::Err);
            return;
        };
        let slots = self.params.slots.0.clone();
        let Some(i) = slots.first_free() else {
            self.set_status("Alle Slots belegt", StatusKind::Err);
            return;
        };
        let pos = match st.slot {
            Slot::Pre => SlotPos::Pre,
            Slot::Mid => SlotPos::Mid,
            _ => SlotPos::Post,
        };
        match slots.load(i, &e.path, e.class_name.as_deref(), pos) {
            Ok(name) => self.set_status(format!("✔ {name} in Slot {} ({})", i + 1, pos.label()), StatusKind::Ok),
            Err(err) => self.set_status(format!("{}: {err}", e.name), StatusKind::Err),
        }
    }

    fn plugins_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_plugins;
        let mut save = false;
        egui::Window::new("Meine Plugins")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(380.0)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if button(ui, "Scannen", Btn::Primary, true, 0.0)
                        .on_hover_text("FL-Plugin-Datenbank und VST3-Ordner lesen")
                        .clicked()
                    {
                        let current = plugins::parse_lines(&self.plugins_text);
                        let found = plugins::scan();
                        let merged = plugins::merge(&current, &found);
                        self.plugins_note = Some(if found.is_empty() {
                            "Nichts gefunden".to_string()
                        } else {
                            format!("{} gefunden, {} neu", found.len(), merged.len() - current.len())
                        });
                        self.plugins_text = merged.join("\n");
                        save = true;
                    }
                    if button(ui, "Leeren", Btn::Secondary, !self.plugins_text.is_empty(), 0.0).clicked() {
                        self.plugins_text.clear();
                        self.plugins_note = None;
                        save = true;
                    }
                    if ui.checkbox(&mut self.config.use_my_plugins, "KI nutzt sie").changed() {
                        save = true;
                    }
                });
                if let Some(n) = &self.plugins_note {
                    ui.label(RichText::new(n).size(11.0).color(DIM));
                }
                ui.add_space(4.0);
                egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                    let r = ui.add(
                        egui::TextEdit::multiline(&mut self.plugins_text)
                            .hint_text("Ein Plugin pro Zeile")
                            .desired_rows(16)
                            .desired_width(f32::INFINITY),
                    );
                    if r.changed() {
                        save = true;
                    }
                });
                ui.label(RichText::new(format!("{} Plugins", plugins::parse_lines(&self.plugins_text).len())).size(11.0).color(DIM));
            });
        if save {
            self.config.my_plugins = plugins::parse_lines(&self.plugins_text);
            if let Err(e) = self.config.save() {
                self.set_status(format!("Nicht gespeichert: {e}"), StatusKind::Err);
            }
        }
        self.show_plugins = open;
    }

    fn help_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_help;
        egui::Window::new("Hilfe")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(520.0)
            .max_height(560.0)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().max_height(520.0).show(ui, |ui| {
                    for (i, (title, lines)) in HELP.iter().enumerate() {
                        egui::CollapsingHeader::new(RichText::new(*title).strong().color(CHROME_HI))
                            .id_salt(("help", i))
                            .default_open(i == 0)
                            .show(ui, |ui| {
                                for l in *lines {
                                    ui.horizontal_top(|ui| {
                                        ui.label(RichText::new("•").color(CHROME_MD));
                                        ui.add(egui::Label::new(RichText::new(*l).size(12.5)).wrap());
                                    });
                                }
                                ui.add_space(4.0);
                            });
                    }
                });
            });
        self.show_help = open;
    }

    fn rack(&mut self, ui: &mut Ui, setter: &ParamSetter) {
        // faint sigil watermark behind the rack
        let area = ui.max_rect();
        sigil_emblem(ui.painter(), area.center() + vec2(0.0, 30.0), area.height() * 0.40, Color32::from_rgba_unmultiplied(214, 219, 226, 13));
        // thorny divider along the left edge of the rack
        {
            let x = area.left() - 6.0;
            let painter = ui.painter();
            painter.line_segment([pos2(x, area.top()), pos2(x, area.bottom())], Stroke::new(1.0, Color32::from_rgb(40, 43, 49)));
            let mut y = area.top() + 30.0;
            let mut side = 1.0;
            while y < area.bottom() - 20.0 {
                thorn(painter, pos2(x, y), vec2(side * 0.8, -0.6), 6.0, 1.6, Color32::from_rgb(58, 62, 70));
                y += 46.0;
                side = -side;
            }
        }
        let p = self.params.clone();
        let sh = self.shared.clone();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let full = ui.available_width();
            let w = ((full - 8.0 - 16.0) / 2.0).floor();
            let none = |_: &mut Ui| {};

            self.slots_card(ui, setter, 2.0 * w + ui.spacing().item_spacing.x);
            ui.add_space(4.0);

            ui.horizontal_top(|ui| {
                card(ui, w, "Gate", setter, Some(&p.gate_on), |ui| {
                    gr_meter(ui, sh.gate_gr.load(Ordering::Relaxed));
                }, |ui, en| {
                    knob(ui, setter, &p.gate_thresh, "Threshold", en);
                    knob(ui, setter, &p.gate_range, "Range", en);
                    knob(ui, setter, &p.gate_attack, "Attack", en);
                    knob(ui, setter, &p.gate_hold, "Hold", en);
                    knob(ui, setter, &p.gate_release, "Release", en);
                });
                card(ui, w, "Tune", setter, Some(&p.tune_on), |ui| {
                    if p.tune_on.value() && sh.tune_voiced.load(Ordering::Relaxed) {
                        let n = sh.tune_note.load(Ordering::Relaxed);
                        let c = sh.tune_cents.load(Ordering::Relaxed);
                        ui.label(RichText::new(format!("{}  {:+.0} ct", note_name(n), c)).size(11.5).color(CHROME_HI));
                    }
                }, |ui, en| {
                    labeled_combo(ui, setter, &p.tune_key, "Key", 54.0);
                    labeled_combo(ui, setter, &p.tune_scale, "Scale", 120.0);
                    knob(ui, setter, &p.tune_speed, "Speed", en);
                    knob(ui, setter, &p.tune_amount, "Amount", en);
                    knob(ui, setter, &p.tune_pitch, "Pitch", en);
                    knob(ui, setter, &p.tune_formant, "Formant", en);
                });
            });
            ui.add_space(6.0);
            ui.horizontal_top(|ui| {
                card(ui, w, "EQ", setter, Some(&p.eq_on), none, |ui, en| {
                    knob(ui, setter, &p.hpf, "Low Cut", en);
                    labeled_combo(ui, setter, &p.hpf_slope, "Slope", 100.0);
                    knob(ui, setter, &p.lpf, "High Cut", en);
                    knob(ui, setter, &p.mud_freq, "Mud Freq", en);
                    knob(ui, setter, &p.mud_gain, "Mud Gain", en);
                    knob(ui, setter, &p.mud_q, "Mud Q", en);
                    knob(ui, setter, &p.mid_freq, "Mid Freq", en);
                    knob(ui, setter, &p.mid_gain, "Mid Gain", en);
                    knob(ui, setter, &p.mid_q, "Mid Q", en);
                });
                card(ui, w, "De-Esser", setter, Some(&p.ds_on), |ui| {
                    gr_meter(ui, sh.ds_gr.load(Ordering::Relaxed));
                }, |ui, en| {
                    knob(ui, setter, &p.ds_freq, "Freq", en);
                    knob(ui, setter, &p.ds_thresh, "Threshold", en);
                    knob(ui, setter, &p.ds_range, "Range", en);
                });
            });
            ui.add_space(6.0);
            ui.horizontal_top(|ui| {
                card(ui, w, "Comp 1 · FET", setter, Some(&p.c1_on), |ui| {
                    gr_meter(ui, sh.c1_gr.load(Ordering::Relaxed));
                }, |ui, en| {
                    knob(ui, setter, &p.c1_thresh, "Threshold", en);
                    knob(ui, setter, &p.c1_ratio, "Ratio", en);
                    knob(ui, setter, &p.c1_attack, "Attack", en);
                    knob(ui, setter, &p.c1_release, "Release", en);
                    knob(ui, setter, &p.c1_makeup, "Makeup", en);
                    knob(ui, setter, &p.c1_mix, "Mix", en);
                });
                card(ui, w, "Comp 2 · Opto", setter, Some(&p.c2_on), |ui| {
                    gr_meter(ui, sh.c2_gr.load(Ordering::Relaxed));
                }, |ui, en| {
                    knob(ui, setter, &p.c2_thresh, "Threshold", en);
                    knob(ui, setter, &p.c2_ratio, "Ratio", en);
                    knob(ui, setter, &p.c2_attack, "Attack", en);
                    knob(ui, setter, &p.c2_release, "Release", en);
                    knob(ui, setter, &p.c2_makeup, "Makeup", en);
                    knob(ui, setter, &p.c2_mix, "Mix", en);
                });
            });
            ui.add_space(6.0);
            ui.horizontal_top(|ui| {
                card(ui, w, "Saturation", setter, Some(&p.sat_on), none, |ui, en| {
                    labeled_combo(ui, setter, &p.sat_mode, "Mode", 90.0);
                    knob(ui, setter, &p.sat_drive, "Drive", en);
                    knob(ui, setter, &p.sat_mix, "Mix", en);
                });
                card(ui, w, "Tone & Air", setter, Some(&p.tone_on), none, |ui, en| {
                    knob(ui, setter, &p.low_freq, "Low Freq", en);
                    knob(ui, setter, &p.low_gain, "Low", en);
                    knob(ui, setter, &p.pres_freq, "Pres Freq", en);
                    knob(ui, setter, &p.pres_gain, "Presence", en);
                    knob(ui, setter, &p.pres_q, "Pres Q", en);
                    knob(ui, setter, &p.air_freq, "Air Freq", en);
                    knob(ui, setter, &p.air_gain, "Air", en);
                });
            });
            ui.add_space(6.0);
            ui.horizontal_top(|ui| {
                card(ui, w, "Double", setter, Some(&p.dbl_on), none, |ui, en| {
                    knob(ui, setter, &p.dbl_amount, "Amount", en);
                    knob(ui, setter, &p.dbl_width, "Width", en);
                    knob(ui, setter, &p.dbl_delay, "Delay", en);
                    knob(ui, setter, &p.dbl_detune, "Detune", en);
                });
                card(ui, w, "Limiter", setter, Some(&p.lim_on), |ui| {
                    gr_meter(ui, sh.lim_gr.load(Ordering::Relaxed));
                }, |ui, en| {
                    knob(ui, setter, &p.lim_drive, "Drive", en);
                    knob(ui, setter, &p.lim_ceiling, "Ceiling", en);
                    knob(ui, setter, &p.lim_release, "Release", en);
                });
            });
            ui.add_space(6.0);
            ui.horizontal_top(|ui| {
                let tempo = sh.tempo.load(Ordering::Relaxed).max(20.0);
                card(ui, w, "Delay", setter, Some(&p.dly_on), |ui| {
                    let ms = match p.dly_sync.value().beats() {
                        Some(b) => b * 60_000.0 / tempo,
                        None => p.dly_time.value(),
                    };
                    ui.label(RichText::new(format!("{ms:.0} ms")).size(11.0).color(DIM));
                }, |ui, en| {
                    labeled_combo(ui, setter, &p.dly_sync, "Sync", 110.0);
                    knob(ui, setter, &p.dly_time, "Time (free)", en);
                    knob(ui, setter, &p.dly_feedback, "Feedback", en);
                    knob(ui, setter, &p.dly_mix, "Mix", en);
                    bool_chip(ui, setter, &p.dly_pingpong, "Ping-Pong");
                    knob(ui, setter, &p.dly_hpf, "Low Cut", en);
                    knob(ui, setter, &p.dly_lpf, "High Cut", en);
                    knob(ui, setter, &p.dly_duck, "Ducking", en);
                });
                card(ui, w, "Reverb", setter, Some(&p.rev_on), none, |ui, en| {
                    knob(ui, setter, &p.rev_size, "Size", en);
                    knob(ui, setter, &p.rev_decay, "Decay", en);
                    knob(ui, setter, &p.rev_predelay, "Pre-Delay", en);
                    knob(ui, setter, &p.rev_damp, "Damping", en);
                    knob(ui, setter, &p.rev_hpf, "Low Cut", en);
                    knob(ui, setter, &p.rev_mix, "Mix", en);
                    knob(ui, setter, &p.rev_width, "Width", en);
                    knob(ui, setter, &p.rev_duck, "Ducking", en);
                });
            });
        });
    }

    fn open_save_dialog(&mut self) {
        let name = self.current_name();
        let base = name.split(" · ").next().unwrap_or("").trim().to_string();
        let with_slots = !self.params.slots.0.loaded_names().is_empty();
        self.save_dialog = Some(SaveDialog { name: if base.is_empty() { "Mein Preset".into() } else { base }, with_slots });
        self.show_settings = false;
    }

    fn save_window(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.save_dialog.take() else {
            return;
        };
        let mut open = true;
        let mut cancel = false;
        let mut save = false;
        let n_slots = self.params.slots.0.loaded_names().len();
        egui::Window::new("Preset speichern")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(330.0)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, -80.0))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let r = ui.add(egui::TextEdit::singleline(&mut d.name).desired_width(250.0).hint_text("Name"));
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        save = true;
                    }
                    if button(ui, "📋", Btn::Secondary, true, 30.0).on_hover_text("Name aus der Zwischenablage").clicked() {
                        if let Some(t) = self.clipboard_text() {
                            d.name = t.lines().next().unwrap_or("").trim().chars().take(60).collect();
                        }
                    }
                });
                if n_slots > 0 {
                    ui.checkbox(&mut d.with_slots, format!("Plugin-Slots mitspeichern ({n_slots})"));
                }
                if user_presets::exists(&d.name) {
                    ui.label(RichText::new("Überschreibt das vorhandene Preset.").size(11.0).color(WARN));
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if button(ui, "Speichern", Btn::Primary, !d.name.trim().is_empty(), 100.0).clicked() {
                        save = true;
                    }
                    if button(ui, "Abbrechen", Btn::Secondary, true, 0.0).clicked() {
                        cancel = true;
                    }
                });
            });
        let done = save && self.save_user_preset(&d.name, d.with_slots);
        if open && !cancel && !done {
            self.save_dialog = Some(d);
        }
    }

    fn settings_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_settings;
        let mut changed = false;
        let mut close = false;
        let mut clear_profile = false;
        egui::Window::new("⚙ Einstellungen")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(440.0)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.label(RichText::new("KI-Modus").strong());
                ui.horizontal(|ui| {
                    if ui.radio(self.config.mode == AiMode::App, "Claude-App (Abo)").clicked() {
                        self.config.mode = AiMode::App;
                        changed = true;
                    }
                    if ui.radio(self.config.mode == AiMode::Api, "API").clicked() {
                        self.config.mode = AiMode::Api;
                        changed = true;
                    }
                });
                ui.add_space(6.0);
                ui.separator();
                ui.label(RichText::new("API-Key").strong());
                ui.label(
                    RichText::new(if self.config.has_key() {
                        format!("Hinterlegt: {}", self.config.masked_key())
                    } else {
                        "Noch keiner hinterlegt.".to_string()
                    })
                    .color(if self.config.has_key() { GOOD } else { WARN }),
                );
                ui.horizontal(|ui| {
                    if ui.button("📋 Key aus Zwischenablage").clicked() {
                        match self.clipboard_text() {
                            Some(t) if t.trim().starts_with("sk-ant-") => {
                                self.config.api_key = t.trim().to_string();
                                self.config.mode = AiMode::Api;
                                changed = true;
                            }
                            _ => self.set_status("In der Zwischenablage ist kein Anthropic-Key (beginnt mit sk-ant-).", StatusKind::Err),
                        }
                    }
                    if self.config.has_key() && ui.button("Löschen").clicked() {
                        self.config.api_key.clear();
                        changed = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.key_input).password(true).hint_text("oder hier eintippen").desired_width(300.0));
                    if ui.button("Übernehmen").clicked() && self.key_input.trim().len() > 20 {
                        self.config.api_key = self.key_input.trim().to_string();
                        self.config.mode = AiMode::Api;
                        self.key_input.clear();
                        changed = true;
                    }
                });
                ui.hyperlink_to("API-Key erstellen (platform.claude.com)", "https://platform.claude.com/settings/keys");
                ui.add_space(8.0);
                ui.separator();

                ui.label(RichText::new("Modell").strong());
                for (id, label, _, _) in MODELS {
                    if ui.radio(self.config.model == *id, *label).clicked() {
                        self.config.model = id.to_string();
                        changed = true;
                    }
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("Denktiefe:");
                    for (v, l) in [("low", "schnell"), ("medium", "normal"), ("high", "gründlich")] {
                        if ui.selectable_label(self.config.effort == v, l).clicked() {
                            self.config.effort = v.to_string();
                            changed = true;
                        }
                    }
                });
                if ui
                    .checkbox(&mut self.config.web_search, "Web-Recherche für Artists")
                    .on_hover_text("Bei neuen Artists sucht Claude kurz im Web (ca. 1 Cent pro Suche)")
                    .changed()
                {
                    changed = true;
                }
                ui.add_space(8.0);
                ui.separator();
                ui.label(RichText::new("Stimmprofil").strong());
                match &self.config.voice_profile {
                    Some(v) => {
                        let text = format!("Gespeichert am {}{}", v.date(), v.range().map(|r| format!(" · {r}")).unwrap_or_default());
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(text).color(DIM));
                            if ui.button("Löschen").clicked() {
                                clear_profile = true;
                            }
                        });
                    }
                    None => {
                        ui.label(RichText::new("Keins gespeichert (Analyse mit Gesang › „Stimmprofil speichern“).").size(11.5).color(DIM));
                    }
                }
                ui.add_space(8.0);
                ui.separator();
                ui.label(RichText::new("Fenstergröße").strong());
                ui.horizontal(|ui| {
                    for z in crate::ai::UI_ZOOMS {
                        let on = (self.config.ui_zoom - z).abs() < 0.001;
                        if ui.selectable_label(on, format!("{:.0} %", z * 100.0)).clicked() && !on {
                            self.config.ui_zoom = z;
                            ctx.set_zoom_factor(z);
                            changed = true;
                        }
                    }
                });
                ui.add_space(8.0);
                ui.separator();
                ui.label(RichText::new("Meine Plugins").strong());
                ui.horizontal(|ui| {
                    if ui.checkbox(&mut self.config.use_my_plugins, "In KI-Chains verwenden").changed() {
                        changed = true;
                    }
                    ui.label(RichText::new(format!("{} Plugins", self.config.my_plugins.len())).color(DIM));
                    if ui.button("Liste…").clicked() {
                        self.plugins_text = self.config.my_plugins.join("\n");
                        self.plugins_note = None;
                        self.show_plugins = true;
                        close = true;
                    }
                });
            });
        if clear_profile {
            self.config.voice_profile = None;
            changed = true;
        }
        if changed {
            if let Err(e) = self.config.save() {
                self.set_status(format!("Einstellungen nicht gespeichert: {e}"), StatusKind::Err);
            } else if self.config.has_key() {
                self.set_status("✔ Einstellungen gespeichert", StatusKind::Ok);
            }
        }
        self.show_settings = open && !close;
    }
}

/// Section header inside the preset menu.
fn menu_header(ui: &mut Ui, title: &str) {
    ui.label(RichText::new(title).size(10.5).strong().color(CHROME_LT));
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 5.0), Sense::hover());
    ui.painter().hline(r.x_range(), r.center().y, Stroke::new(1.0, Color32::from_rgb(64, 68, 76)));
}

/// Current chain name: "Title · Subtitle" -> chrome title (shrinks to fit) plus a small subtitle.
fn chain_title(ui: &mut Ui, name: &str) {
    let (title, sub) = match name.split_once(" · ") {
        Some((t, s)) => (t, Some(s)),
        None => (name, None),
    };
    let avail = ui.available_width() - 4.0;
    let mut size = 21.0;
    let w = ui.painter().layout_no_wrap(title.to_string(), logo_font(size), Color32::WHITE).size().x;
    if w > avail {
        size = (size * avail / w).max(12.0);
    }
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), size + 6.0), Sense::hover());
    chrome_text_font(ui.painter(), r.left_center(), Align2::LEFT_CENTER, title, logo_font(size));
    if let Some(sub) = sub {
        ui.label(RichText::new(sub).size(11.0).color(CHROME_MD));
        ui.add_space(2.0);
    }
}

/// Order and titles of own-plugin steps (signal flow).
const STEP_GROUPS: [(Slot, &str); 5] = [
    (Slot::Before, "über VoxChain (FL-Mixer)"),
    (Slot::Pre, "in VoxChain · Slot Pre"),
    (Slot::Mid, "in VoxChain · Slot Mid"),
    (Slot::Post, "in VoxChain · Slot Post"),
    (Slot::After, "unter VoxChain (FL-Mixer)"),
];

/// " · 2 Plugins im Mixer" when a chain brings own plugins.
fn plugin_note(spec: &ChainSpec) -> String {
    match spec.external_plugins.len() {
        0 => String::new(),
        1 => " · 1 eigenes Plugin".into(),
        n => format!(" · {n} eigene Plugins"),
    }
}

/// Plain-text version of the mixer steps for the clipboard.
fn external_text(chain: &str, steps: &[ExternalStep]) -> String {
    let mut t = format!("{chain}: eigene Plugins (FL-Mixer = gleiche Spur wie VoxChain)\n");
    for (slot, title) in STEP_GROUPS {
        let list: Vec<&ExternalStep> = steps.iter().filter(|s| s.slot == slot).collect();
        if list.is_empty() {
            continue;
        }
        t.push_str(&format!("\n{}:\n", title));
        for st in list {
            let repl = st.replaces.label().map(|m| format!(" (statt {m})")).unwrap_or_default();
            t.push_str(&format!("• {}{repl}: {}\n", st.plugin, st.settings));
        }
    }
    t
}

enum SlotAction {
    Load(usize),
    Remove(usize),
    Pos(usize, SlotPos),
    Bypass(usize, bool),
    Editor(usize),
}

/// One loaded plugin: on/off, name, position, window, remove.
fn slot_row(ui: &mut Ui, i: usize, v: &SlotView, action: &mut Option<SlotAction>) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let on = v.loaded && !v.bypass;
        if toggle(ui, on).on_hover_text(if on { "An (klicken = Bypass)" } else { "Bypass (klicken = an)" }).clicked() && v.loaded {
            *action = Some(SlotAction::Bypass(i, on));
        }
        let name = RichText::new(&v.name).size(13.0).strong().color(if on { TEXT } else { DIM });
        let mut tip = if v.vendor.is_empty() { v.name.clone() } else { format!("{} · {}", v.name, v.vendor) };
        if v.latency > 0 {
            tip.push_str(&format!("\nLatenz: {} Samples", v.latency));
        }
        ui.add(egui::Label::new(name).truncate()).on_hover_text(tip);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if button(ui, "✖", Btn::Secondary, true, 28.0).on_hover_text("Plugin entfernen").clicked() {
                *action = Some(SlotAction::Remove(i));
            }
            if button(ui, "Fenster", Btn::Secondary, v.loaded && v.has_editor, 0.0)
                .on_hover_text("Fenster des Plugins öffnen")
                .clicked()
            {
                *action = Some(SlotAction::Editor(i));
            }
            ui.add_space(6.0);
            for pos in SlotPos::ALL.iter().rev() {
                if ui.selectable_label(v.pos == *pos, pos.label()).on_hover_text(pos.hint()).clicked() {
                    *action = Some(SlotAction::Pos(i, *pos));
                }
            }
        });
    });
    if let Some(e) = &v.error {
        ui.label(RichText::new(e).size(11.0).color(BAD));
    }
}

/// Sensible first position for a plugin, from its name.
fn default_pos(name: &str) -> SlotPos {
    let n = name.to_lowercase();
    if ["tune", "pitch", "melodyne", "autokey", "auto-key", "waves tune", "graillon"].iter().any(|k| n.contains(k)) {
        SlotPos::Pre
    } else if ["verb", "delay", "echo", "room", "hall", "space", "chorus", "stereo", "wide", "imager", "gross beat", "shimmer"]
        .iter()
        .any(|k| n.contains(k))
    {
        SlotPos::Post
    } else {
        SlotPos::Mid
    }
}

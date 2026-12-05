//! The plugin window in the "Clear Grape" look: header with the preset LCD, the AI prompt
//! line, one row of twelve identical modules in signal order (each with its three main
//! knobs; a click on the name opens all settings), and meters, spectrum and analysis at the
//! bottom. Everything explanatory lives in the help window.

use crate::ai::{build_app_prompt, names_match, parse_pasted_chain, AiJob, AiMode, AiRequest, AiStatus, Config, VoiceProfile, BEAT_FIT_PROMPT, MODELS};
use crate::dsp::analyzer::{note_name, AnalysisResult, NOTE_NAMES};
use crate::host::{scan, SlotPos, SlotView, NUM_SLOTS};
use crate::model::{ChainSpec, ExternalStep, Key, Scale, Settings, Slot};
use crate::params::{AbSide, HistoryItem, VoxParams};
use crate::spectrum::SpectrumView;
use crate::theme::{self, *};
use crate::user_presets::{self, UserPreset};
use crate::{plugins, presets, Shared, ANALYSIS_START, ANALYSIS_STOP};
use egui::{pos2, vec2, Align, Align2, Color32, Layout, Rect, RichText, Sense, Stroke, Ui, UiBuilder};
use nice_plug::context::gui::{GuiContext, ParamSetter};
use nice_plug::prelude::{BoolParam, Enum, EnumParam};
use nice_plug_egui::{create_egui_editor, EguiEditor, EguiEditorState, EguiNiceSettings, KeyCapture, NiceEguiApp, RepaintNotifier};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

pub const WIDTH: f64 = 1120.0;
pub const HEIGHT: f64 = 720.0;

/// Quick refinements: (chip text, what is sent to the AI).
const CHIPS: &[(&str, &str)] = &[
    ("Mehr Hall", "mehr Hall"),
    ("Trockener", "trockener"),
    ("Mehr Tune", "mehr Autotune"),
    ("Weniger S", "weniger Zischen"),
    ("Mehr Air", "mehr Air"),
    ("Wärmer", "wärmer"),
];

/// Help window: (section, bullet points). Everything explanatory lives here, not in the main UI.
const HELP: &[(&str, &[&str])] = &[
    (
        "Schnellstart",
        &[
            "VoxChain als Insert auf deine Vocal-Spur im FL-Mixer legen.",
            "Oben im Display ein Preset wählen oder in die grüne Zeile schreiben, wie es klingen soll.",
            "Mit kurzen Sätzen oder den Chips nachschärfen („mehr Hall“). Der Pfeil neben A/B nimmt die letzte Änderung zurück.",
        ],
    ),
    (
        "Bedienung",
        &[
            "Jedes Modul zeigt seine drei wichtigsten Regler. Ein Klick auf den Modulnamen öffnet alle Einstellungen.",
            "Knöpfe: ziehen zum Drehen, Shift = fein, Doppelklick = Standardwert, Mausrad geht auch. Der Wert erscheint, solange du den Knopf berührst.",
            "Knöpfe mit Stufen (Sättigung „Modus“, Delay „Time“) schalten per Klick oder Mausrad weiter.",
            "Die orange LED unten im Modul schaltet es an und aus.",
            "A/B: zwei Versionen vergleichen. Beim ersten Klick auf B startet B als Kopie von A, Rechtsklick kopiert die aktive Version auf die andere Seite. Beide werden mit dem Projekt gespeichert.",
            "Das i neben dem Preset zeigt, was die Chain macht und welche deiner Plugins sie nutzt. Ein Punkt darauf heißt: Da steht etwas Neues.",
            "Fenster zu groß oder zu klein: ⚙ › Fenstergröße. Wächst das FL-Fenster nicht mit, Plugin-Fenster schließen und neu öffnen.",
            "Wenn Tippen im Plugin-Fenster nicht geht: Im API-Modus den Text woanders schreiben, kopieren und „Einfügen“ drücken. Im Abo-Modus den Wunsch einfach in der Claude-App dazuschreiben.",
        ],
    ),
    (
        "KI: Abo oder API",
        &[
            "Abo: „Prompt kopieren“, in der Claude-App einfügen und senden, die Antwort kopieren (der ```json-Block reicht) und „Antwort einfügen“ drücken.",
            "API: „Chain bauen“ läuft direkt aus dem Plugin und braucht einen API-Key (⚙). Die API wird getrennt vom Abo abgerechnet, meist ein paar Cent pro Chain. Max-, Ultra- und Team-Pläne enthalten monatliche API-Credits.",
            "Der API-Key liegt nur lokal auf deinem PC, nicht im FL-Projekt.",
        ],
    ),
    (
        "Analyse & Beat",
        &[
            "„Analysieren“ drücken und den Song in FL abspielen (bis 30 s).",
            "Das Display darunter zeigt Tonart, Pegel der Stimme und wie weit sie über dem Beat liegt. Ein Klick auf eine Zeile wendet sie an: Tonart › Tune, Stimme › Auto-Gain auf −18 dBFS, Über Beat › Stimme ca. 4 dB über den Beat.",
            "„An den Beat anpassen“: Die KI stimmt Pegel, Präsenz, Tonart und Raum auf den Song ab.",
            "Stimmprofil: ⚙ › Stimmprofil › „Aus Analyse speichern“. Die KI kennt deine Stimme dann auch in neuen Projekten.",
            "Spektrum: die dunkle Linie ist deine Stimme nach VoxChain, die Fläche der Beat. Die große Zahl zeigt, wie weit die Stimme bei 1–4 kHz über dem Beat liegt.",
        ],
    ),
    (
        "Beat verbinden (Sidechain)",
        &[
            "Beat und Vocals liegen auf eigenen Mixer-Tracks, VoxChain sitzt auf dem Vocal-Track.",
            "Die Beat-Spur im Mixer anklicken, dann unten an der Vocal-Spur den kleinen Pfeil rechtsklicken und „Sidechain to this track“ wählen. Der Regler, der dort erscheint, bleibt auf 0 % – sonst läuft der Beat auch durch VoxChain. Auf den Master läuft der Beat normal weiter.",
            "In FLs Plugin-Fenster oben links aufs Zahnrad (nicht das ⚙ von VoxChain), dann Processing › Connections: bei „Beat (Sidechain)“ statt „--“ die 1 wählen.",
            "Im selben Processing-Tab „Allow smart disable“ ausschalten. Sonst pausiert FL VoxChain, solange die Vocal-Spur still ist.",
            "Play drücken: Der Beat-Balken unten links muss sich bewegen. Die Maus auf dem Balken zeigt, ob FL den Beat überhaupt schickt.",
        ],
    ),
    (
        "Presets",
        &[
            "Werks-Presets sind nach Sound benannt. Die Artist-Presets (Lucy Bedroque, che, Pz') sind eigene Annäherungen, keine Original-Settings.",
            "Eigene Presets: Preset-Display › „+ Aktuelle speichern…“. Mit „Plugin-Slots mitspeichern“ kommen deine geladenen VST3s samt Einstellungen mit (🔌). ✖ zweimal klicken = Löschen.",
            "Die Dateien liegen in %APPDATA%\\VoxChain\\Presets. Ihr Inhalt lässt sich auch mit „Antwort einfügen“ als Chain laden.",
        ],
    ),
    (
        "Tune (Autotune)",
        &[
            "Tonart und Skala vom Beat übernehmen (analysieren, dann auf „Tonart“ klicken). Chromatisch passt immer, snappt aber auf jeden Halbton.",
            "Speed: wie schnell ein Ton auf die richtige Höhe gezogen wird. 0–5 ms = harter Robo-Snap, 8–25 ms = tight, ab 40 ms natürlich.",
            "Humanize: gehaltene Töne werden langsamer korrigiert und behalten ihr Vibrato, kurze Töne snappen weiter. Gegen den „Roboter“ auf langen Tönen.",
            "Flex: korrigiert nur, wenn du nah am Ton bist. Slides, Scoops und Bends bleiben natürlich. 0 % = klassisch, alles wird korrigiert.",
            "Breites Vibrato: Auf gehaltenen Tönen erkennt Tune das Vibrato und bleibt auf dem Ton. Nur am Tonanfang kann es bei Speed 0 kurz zum Nachbarton springen; mit der Skala vom Beat passiert das kaum.",
        ],
    ),
    (
        "Analog (EQ, Tone & Air)",
        &[
            "Der Analog-Regler im EQ und in Tone & Air gibt Anhebungen Obertöne dazu, wie ein analoger EQ: Low-Shelf klingt wärmer und ist auch auf kleinen Boxen zu hören, Präsenz bekommt Biss, Air glänzt.",
            "Nur angehobene Bänder bekommen Obertöne, Absenkungen bleiben sauber. Lautere Stellen färben etwas mehr, wie bei echter Hardware.",
            "20–40 % = dezent, 50–70 % = deutlich bis dreckig. 0 % = sauberer, moderner EQ.",
        ],
    ),
    (
        "Pitch & Formant",
        &[
            "Im Tune-Modul: Pitch (±12 Halbtöne) ist einer der drei Regler. Formant macht die Stimme kleiner und heller (+) oder größer und dunkler (−) und steckt in den Einstellungen (Klick auf „Tune“).",
            "Beides braucht Tune an. Amount 0 % = nur Pitch/Formant ohne Autotune. Startpunkt: Preset „Pitched-Up Digicore“.",
        ],
    ),
    (
        "Eigene Plugins",
        &[
            "Die + in der Modulreihe sind Einschübe: Pre (vor Gate und Tune), Mid (nach Tone & Air) und Post (vor dem Limiter). Ein Klick lädt dort ein VST3-Plugin.",
            "Geladene Plugins stehen als schmale Streifen in der Reihe: LED = an/aus, Klick auf den Namen = Fenster, Position, Entfernen.",
            "Bis zu 4 Plugins, alles wird mit dem FL-Projekt gespeichert. Nur VST3: FL-eigene Plugins (Fruity …) und VST2 gehen nicht. Stürzt ein geladenes Plugin ab, reißt es FL mit.",
            "⚙ › Meine Plugins: Die KI darf deine Plugins dann in Chains einbauen. Was wohin gehört, steht unter i.",
        ],
    ),
    (
        "Latenz",
        &[
            "Tune braucht ca. 46 ms Vorlauf. FL gleicht das beim Abspielen aus.",
            "Beim Einsingen Tune ausschalten, sonst hörst du dich verzögert.",
        ],
    ),
];

/// The twelve modules, in signal order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Module {
    Gate,
    Tune,
    Eq,
    DeEss,
    Fet,
    Opto,
    Sat,
    Tone,
    Double,
    Delay,
    Hall,
    Limiter,
}

impl Module {
    /// Name on the module (short).
    fn name(self) -> &'static str {
        match self {
            Module::Gate => "Gate",
            Module::Tune => "Tune",
            Module::Eq => "EQ",
            Module::DeEss => "De-Ess",
            Module::Fet => "Comp FET",
            Module::Opto => "Comp Opto",
            Module::Sat => "Sättigung",
            Module::Tone => "Tone & Air",
            Module::Double => "Double",
            Module::Delay => "Delay",
            Module::Hall => "Hall",
            Module::Limiter => "Limiter",
        }
    }

    /// Title of the settings window.
    fn title(self) -> &'static str {
        match self {
            Module::DeEss => "De-Esser",
            Module::Fet => "Kompressor 1 · FET",
            Module::Opto => "Kompressor 2 · Opto",
            m => m.name(),
        }
    }

    fn on_param(self, p: &VoxParams) -> &BoolParam {
        match self {
            Module::Gate => &p.gate_on,
            Module::Tune => &p.tune_on,
            Module::Eq => &p.eq_on,
            Module::DeEss => &p.ds_on,
            Module::Fet => &p.c1_on,
            Module::Opto => &p.c2_on,
            Module::Sat => &p.sat_on,
            Module::Tone => &p.tone_on,
            Module::Double => &p.dbl_on,
            Module::Delay => &p.dly_on,
            Module::Hall => &p.rev_on,
            Module::Limiter => &p.lim_on,
        }
    }
}

/// One element of the module row.
#[derive(Clone, Copy)]
enum RackItem {
    /// "+" where own plugins can go
    Insert(SlotPos),
    /// a loaded plugin (slot index)
    Plugin(usize),
    Module(Module),
}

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
    /// chain info window (explanation, AI answer, own plugins)
    show_info: bool,
    /// the info window holds something the user has not opened yet
    info_new: bool,
    /// module whose full settings are open
    detail: Option<Module>,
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
            show_info: false,
            info_new: false,
            detail: None,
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
                "✔ Kopiert. In Claude senden, Antwort kopieren, „Antwort einfügen“.",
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

    fn undo(&mut self, setter: &ParamSetter) {
        if let Some((s, name, expl, ext)) = self.undo.pop() {
            self.params.apply(setter, &s);
            let mut ai = self.params.ai.write();
            ai.chain_name = name;
            ai.explanation = expl;
            ai.external = ext;
            drop(ai);
            self.set_status("Rückgängig gemacht", StatusKind::Info);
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
                self.set_status(format!("„{}“ geladen, {failed} von {n} Plugins fehlen", up.spec.name), StatusKind::Err);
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
            self.set_status("Kein API-Key (⚙). Oder auf „Abo“ umschalten.", StatusKind::Err);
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
                        self.show_info = true;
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
                    self.set_status(
                        format!("✔ Vocals analysiert ({:.0} s), kein Beat am Sidechain – Maus auf den Beat-Balken zeigt, woran es liegt", r.active_seconds),
                        StatusKind::Ok,
                    );
                    self.params.ai.write().analysis = Some(r);
                }
                (false, true) => {
                    self.set_status("✔ Beat analysiert (ohne Gesang)", StatusKind::Ok);
                    self.params.ai.write().analysis = Some(r);
                }
                (true, true) if r.sidechain_corr > 0.5 => {
                    // a dry vocal and a beat are nearly independent; this much in common means a
                    // routing mistake, and the vocal numbers then describe the mix
                    self.set_status(
                        "Vocal-Spur und Beat klingen fast gleich: Der Beat läuft wohl auch über die Vocal-Spur. Beat-Spur anwählen, Regler unter der Vocal-Spur auf 0 % (nur Sidechain).",
                        StatusKind::Err,
                    );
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

        let s = ui.ctx().content_rect();
        theme::shell(ui.painter(), s);
        let x0 = s.left() + 16.0;
        let w = s.width() - 32.0;
        let row = |y: f32, h: f32| Rect::from_min_size(pos2(x0, s.top() + y), vec2(w, h));
        self.header(ui, &setter, row(14.0, 52.0));
        let lcd_left = self.prompt_bar(ui, &setter, row(76.0, 44.0));
        self.chips_row(ui, row(130.0, 26.0), lcd_left);
        self.rack(ui, &setter, row(166.0, 330.0));
        let bottom = Rect::from_min_max(pos2(x0, s.top() + 506.0), pos2(x0 + w, (s.bottom() - 14.0).max(s.top() + 640.0)));
        self.bottom_bar(ui, &setter, bottom);

        let ctx = ui.ctx().clone();
        if self.detail.is_some() {
            self.detail_window(&ctx, &setter);
        }
        if self.show_info {
            self.info_window(&ctx);
        }
        if self.show_settings {
            self.settings_window(&ctx);
        }
        if self.show_help {
            self.help_window(&ctx);
        }
        if self.show_plugins {
            self.plugins_window(&ctx);
        }
        if self.save_dialog.is_some() {
            self.save_window(&ctx);
        }

        // let FL Studio keep its shortcuts unless the user is typing in one of our text fields
        let typing = ui.ctx().egui_wants_keyboard_input();
        frame.set_key_capture(if typing { KeyCapture::CaptureAll } else { KeyCapture::IgnoreAll });
    }

    // ----------------------------------------------------------------------------------- header

    fn header(&mut self, ui: &mut Ui, setter: &ParamSetter, r: Rect) {
        let painter = ui.painter().clone();
        let logo = emboss_text(
            &painter,
            pos2(r.left() + 4.0, r.center().y),
            Align2::LEFT_CENTER,
            "VoxChain",
            theme::logo(27.0),
            Color32::from_rgb(0xE9, 0xE0, 0xFF),
        );

        let lcd_r = Rect::from_min_size(pos2(logo.right() + 18.0, r.center().y - 21.0), vec2(300.0, 42.0));
        let resp = ui
            .interact(lcd_r, ui.scope_id().with("preset_lcd"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Preset laden oder speichern");
        self.preset_lcd(&painter, lcd_r, resp.hovered());
        if resp.clicked() {
            self.user_presets = user_presets::list();
            self.delete_armed = None;
        }
        self.preset_menu(setter, &resp);

        let rest = Rect::from_min_max(pos2(lcd_r.right() + 10.0, r.top()), r.max);
        ui.scope_builder(UiBuilder::new().max_rect(rest).layout(Layout::left_to_right(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let info = icon_key(ui, Icon::Info, Btn::Secondary, vec2(38.0, 38.0), false, true).on_hover_text("Was die Chain macht");
            if self.info_new {
                ui.painter().circle_filled(info.rect.right_top() + vec2(-7.0, 7.0), 4.0, CANDY);
            }
            if info.clicked() {
                self.show_info = !self.show_info;
                self.info_new = false;
            }
            if icon_key(ui, Icon::Undo, Btn::Secondary, vec2(38.0, 38.0), false, !self.undo.is_empty())
                .on_hover_text("Rückgängig")
                .clicked()
            {
                self.undo(setter);
            }
            ui.add_space(4.0);
            let mut ab: Option<bool> = None; // Some(false) = switch, Some(true) = copy over
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let b_live = self.params.ai.read().ab_b;
                for (is_b, l) in [(false, "A"), (true, "B")] {
                    let on = b_live == is_b;
                    let resp = button_sized(ui, l, if on { Btn::Primary } else { Btn::Secondary }, true, 36.0, 38.0).on_hover_text(if on {
                        "Aktive Version"
                    } else {
                        "A/B: umschalten · Rechtsklick: aktive Version hierher kopieren"
                    });
                    if !on && resp.clicked() {
                        ab = Some(false);
                    }
                    if !on && resp.secondary_clicked() {
                        ab = Some(true);
                    }
                }
            });
            match ab {
                Some(false) => self.ab_switch(setter),
                Some(true) => self.ab_copy_to_other(),
                None => {}
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if icon_key(ui, Icon::Gear, Btn::Secondary, vec2(38.0, 38.0), true, true).on_hover_text("Einstellungen").clicked() {
                    self.show_settings = !self.show_settings;
                }
                if icon_key(ui, Icon::Help, Btn::Secondary, vec2(38.0, 38.0), true, true).on_hover_text("Hilfe").clicked() {
                    self.show_help = !self.show_help;
                }
            });
        });
    }

    /// The chain name on a green LCD (title and artist), with a dropdown arrow.
    fn preset_lcd(&self, painter: &egui::Painter, r: Rect, hover: bool) {
        lcd(painter, r, 6.0, 2.0);
        let name = self.current_name();
        let (title, sub) = split_name(&name);
        let max_w = r.width() - 46.0;
        let x = r.left() + 12.0;
        if title.is_empty() {
            painter.text(pos2(x, r.center().y), Align2::LEFT_CENTER, "Preset wählen", lcd_font(22.0), LCD_DIM);
        } else if let Some(sub) = sub {
            painter.text(pos2(x, r.top() + 15.0), Align2::LEFT_CENTER, fit_text(painter, &title, lcd_font(22.0), max_w), lcd_font(22.0), LCD_INK);
            painter.text(pos2(x, r.top() + 30.0), Align2::LEFT_CENTER, fit_text(painter, &sub, lcd_font(16.0), max_w), lcd_font(16.0), LCD_DIM);
        } else {
            painter.text(pos2(x, r.center().y), Align2::LEFT_CENTER, fit_text(painter, &title, lcd_font(22.0), max_w), lcd_font(22.0), LCD_INK);
        }
        draw_icon(painter, Rect::from_center_size(pos2(r.right() - 19.0, r.center().y), vec2(16.0, 16.0)), Icon::Chevron, LCD_INK, 14.0);
        if hover {
            painter.rect_stroke(r.shrink(3.0), egui::CornerRadius::same(4), Stroke::new(1.0, with_alpha(LCD_INK, 0.35)), egui::StrokeKind::Inside);
        }
    }

    /// Factory, artist and own presets in four columns.
    fn preset_menu(&mut self, setter: &ParamSetter, resp: &egui::Response) {
        let name = self.current_name();
        let mut chosen: Option<(usize, usize)> = None;
        let mut chosen_user: Option<usize> = None;
        let mut delete_user: Option<usize> = None;
        let mut arm_delete: Option<usize> = None;
        let mut open_save = false;
        egui::Popup::menu(resp)
            .gap(6.0)
            // the delete buttons of own presets must not close the list
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.spacing_mut().button_padding.y = 3.0;
                ui.horizontal_top(|ui| {
                    let separator = |ui: &mut Ui| {
                        ui.add_space(6.0);
                        let (r, _) = ui.allocate_exact_size(vec2(1.0, 250.0), Sense::hover());
                        ui.painter().vline(r.center().x, r.y_range(), Stroke::new(1.0, with_alpha(Color32::WHITE, 0.16)));
                        ui.add_space(6.0);
                    };
                    let button_font = egui::TextStyle::Button.resolve(ui.style());
                    for (gi, g) in self.presets.iter().enumerate() {
                        // each column as wide as its longest entry, so short artist lists stay narrow
                        let painter = ui.painter();
                        let widest = g
                            .presets
                            .iter()
                            .map(|p| text_width(painter, &p.label, &button_font) + 18.0)
                            .fold(text_width(painter, g.title, &bold(12.0)) + 4.0, f32::max);
                        ui.vertical(|ui| {
                            ui.set_width(widest.clamp(130.0, 230.0));
                            menu_header(ui, g.title);
                            for (pi, p) in g.presets.iter().enumerate() {
                                let r = ui.add(egui::Button::selectable(p.spec.name == name, p.label.as_str()).min_size(vec2(ui.available_width(), 0.0)));
                                if r.clicked() {
                                    chosen = Some((gi, pi));
                                    ui.close();
                                }
                            }
                        });
                        separator(ui);
                    }
                    ui.vertical(|ui| {
                        ui.set_width(190.0);
                        menu_header(ui, "Meine Presets");
                        if ui
                            .add(egui::Button::selectable(false, RichText::new("+ Aktuelle speichern…").color(CANDY_LIGHT)).min_size(vec2(ui.available_width(), 0.0)))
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
                                let on_candy = up.spec.name == name;
                                let x_rect = Rect::from_min_size(pos2(r.rect.right() - 20.0, r.rect.top()), vec2(20.0, r.rect.height()));
                                let del = ui
                                    .put(
                                        x_rect,
                                        egui::Button::new(RichText::new(if armed { "✔" } else { "✖" }).size(10.0).color(match (on_candy, armed) {
                                            (true, _) => Color32::from_rgb(0x2A, 0x14, 0x05),
                                            (false, true) => BAD,
                                            (false, false) => TEXT_FAINT,
                                        }))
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
        if let Some((gi, pi)) = chosen {
            let spec = self.presets[gi].presets[pi].spec.clone();
            self.apply_spec(setter, &spec, None);
            self.ai_reply = None;
            self.status = None;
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
    }

    // ----------------------------------------------------------------------------------- prompt

    /// Mode switch, the prompt LCD and the two actions. Returns the LCD's left edge.
    fn prompt_bar(&mut self, ui: &mut Ui, setter: &ParamSetter, r: Rect) -> f32 {
        let mut lcd_left = r.left();
        let app = self.config.mode == AiMode::App;
        let running = self.job.is_running();
        let (mut copy, mut go, mut paste_chain) = (false, false, false);
        ui.scope_builder(UiBuilder::new().max_rect(r).layout(Layout::left_to_right(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if let Some(i) = segmented(ui, &["Abo", "API"], if app { 0 } else { 1 }, 42.0) {
                self.config.mode = if i == 0 { AiMode::App } else { AiMode::Api };
                let _ = self.config.save();
                self.status = None;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if app {
                    if button_sized(ui, "Antwort einfügen", Btn::Secondary, true, 0.0, 39.0)
                        .on_hover_text("Claudes Antwort aus der Zwischenablage übernehmen")
                        .clicked()
                    {
                        paste_chain = true;
                    }
                    if button_sized(ui, "Prompt kopieren", Btn::Primary, true, 0.0, 39.0)
                        .on_hover_text("Prompt für die Claude-App kopieren")
                        .clicked()
                    {
                        copy = true;
                    }
                } else {
                    if button_sized(ui, "Einfügen", Btn::Secondary, true, 0.0, 39.0)
                        .on_hover_text("Text aus der Zwischenablage in die Zeile einfügen")
                        .clicked()
                    {
                        if let Some(t) = self.clipboard_text() {
                            if !self.prompt.is_empty() && !self.prompt.ends_with(' ') {
                                self.prompt.push(' ');
                            }
                            self.prompt.push_str(t.trim());
                        }
                    }
                    if button_sized(ui, "Chain bauen", Btn::Primary, !running && !self.prompt.trim().is_empty(), 0.0, 39.0).clicked() {
                        go = true;
                    }
                }
                let (lr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::hover());
                lcd_left = lr.left();
                if self.prompt_lcd(ui, lr) {
                    if app {
                        copy = true;
                    } else {
                        go = true;
                    }
                }
            });
        });
        if paste_chain {
            self.paste_chain(setter);
        }
        if copy {
            let p = self.prompt.clone();
            self.copy_app_prompt(p);
        }
        if go && !running {
            let p = self.prompt.clone();
            self.generate(p);
        }
        lcd_left
    }

    /// The prompt line as a green LCD. Returns true when Enter was pressed.
    fn prompt_lcd(&mut self, ui: &mut Ui, r: Rect) -> bool {
        lcd(ui.painter(), r, 6.0, 2.0);
        let has_text = !self.prompt.is_empty();
        let right = if has_text { 36.0 } else { 12.0 };
        let inner = Rect::from_min_max(pos2(r.left() + 12.0, r.top() + 3.0), pos2(r.right() - right, r.bottom() - 3.0));
        let mut enter = false;
        ui.scope_builder(UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)), |ui| {
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.prompt)
                    .id_salt("prompt")
                    .frame(egui::Frame::NONE)
                    .font(lcd_font(22.0))
                    .text_color(LCD_INK)
                    .hint_text(RichText::new("Wie soll deine Stimme klingen?").font(lcd_font(22.0)).color(LCD_FAINT))
                    .desired_width(inner.width()),
            );
            enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        });
        if has_text {
            let cr = Rect::from_center_size(pos2(r.right() - 20.0, r.center().y), vec2(22.0, 22.0));
            let c = ui.interact(cr, ui.scope_id().with("prompt_clear"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Leeren");
            draw_icon(ui.painter(), cr, Icon::Close, if c.hovered() { LCD_INK } else { LCD_DIM }, 12.0);
            if c.clicked() {
                self.prompt.clear();
            }
        }
        enter
    }

    /// Quick refinements on the left, status on the right.
    fn chips_row(&mut self, ui: &mut Ui, r: Rect, lcd_left: f32) {
        let running = self.job.is_running();
        let mut clicked: Option<&'static str> = None;
        let area = Rect::from_min_max(pos2(lcd_left, r.top()), r.max);
        ui.scope_builder(UiBuilder::new().max_rect(area).layout(Layout::left_to_right(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            for &(label, prompt) in CHIPS {
                if button(ui, label, Btn::Chip, !running, 0.0).clicked() {
                    clicked = Some(prompt);
                }
            }
            ui.add_space(10.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| self.status_line(ui));
        });
        if let Some(p) = clicked {
            if self.config.mode == AiMode::App {
                self.prompt = p.to_string();
                self.copy_app_prompt(p.to_string());
            } else {
                self.generate(p.to_string());
            }
        }
    }

    fn status_line(&mut self, ui: &mut Ui) {
        let status = self.job.status.lock().clone();
        if let AiStatus::Running { started, .. } = status {
            ui.label(RichText::new(format!("Claude baut deine Chain… {:.0} s", started.elapsed().as_secs_f32())).font(body(13.0)).color(TEXT));
            ui.add(egui::Spinner::new().size(14.0).color(TEXT));
        } else if let Some((t, k)) = &self.status {
            let col = match k {
                StatusKind::Ok => GOOD,
                StatusKind::Err => BAD,
                StatusKind::Info => TEXT_DIM,
            };
            ui.add(egui::Label::new(RichText::new(t.as_str()).font(body(13.0)).color(col)).truncate()).on_hover_text(t.as_str());
        }
    }

    // ----------------------------------------------------------------------------------- rack

    /// The twelve modules in signal order, with the insert points for own plugins.
    fn rack(&mut self, ui: &mut Ui, setter: &ParamSetter, r: Rect) {
        let screen = ui.ctx().content_rect();
        well(ui.painter(), screen, r, 18.0);
        let slots = self.params.slots.0.clone();
        let views: Vec<SlotView> = (0..NUM_SLOTS).map(|i| slots.view(i)).collect();
        let mut items: Vec<RackItem> = Vec::with_capacity(20);
        let inserts = |items: &mut Vec<RackItem>, pos: SlotPos| {
            items.push(RackItem::Insert(pos));
            for (i, v) in views.iter().enumerate() {
                if v.used && v.pos == pos {
                    items.push(RackItem::Plugin(i));
                }
            }
        };
        inserts(&mut items, SlotPos::Pre);
        for m in [Module::Gate, Module::Tune, Module::Eq, Module::DeEss, Module::Fet, Module::Opto, Module::Sat, Module::Tone] {
            items.push(RackItem::Module(m));
        }
        inserts(&mut items, SlotPos::Mid);
        for m in [Module::Double, Module::Delay, Module::Hall] {
            items.push(RackItem::Module(m));
        }
        inserts(&mut items, SlotPos::Post);
        items.push(RackItem::Module(Module::Limiter));

        let inner = r.shrink(8.0);
        let gap = 5.0;
        let fixed_w = |it: &RackItem| match it {
            RackItem::Insert(_) => 20.0,
            RackItem::Plugin(_) => 28.0,
            RackItem::Module(_) => 0.0,
        };
        let fixed: f32 = items.iter().map(fixed_w).sum();
        let mw = ((inner.width() - fixed - gap * (items.len() as f32 - 1.0)) / 12.0).floor();
        let free = slots.first_free();
        let mut action: Option<SlotAction> = None;
        let mut x = inner.left();
        for it in &items {
            let w = match it {
                RackItem::Module(_) => mw,
                other => fixed_w(other),
            };
            let cell = Rect::from_min_size(pos2(x, inner.top()), vec2(w, inner.height()));
            match *it {
                RackItem::Insert(pos) => self.insert_point(ui, cell, pos, free, &mut action),
                RackItem::Plugin(i) => plugin_strip(ui, cell, i, &views[i], &mut action),
                RackItem::Module(m) => self.module_strip(ui, setter, cell, m),
            }
            x += w + gap;
        }
        if let Some(a) = action {
            self.slot_action(a);
        }
    }

    /// One module: name (click = all settings), optional LCD tag, three knobs, meter, power LED.
    fn module_strip(&mut self, ui: &mut Ui, setter: &ParamSetter, r: Rect, m: Module) {
        let screen = ui.ctx().content_rect();
        let base = well_color(screen, r.center());
        let face = over(base, Color32::WHITE, 0.09);
        let painter = ui.painter().clone();
        plastic(&painter, r, 12.0, base);
        let p = self.params.clone();
        let on = m.on_param(&p).value();
        let open = self.detail == Some(m);

        let head = Rect::from_min_size(r.min, vec2(r.width(), 48.0));
        let hr = ui
            .interact(head, ui.scope_id().with(("module", m as u8)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Alle Einstellungen");
        if hr.clicked() {
            self.detail = if open { None } else { Some(m) };
        }
        let name_col = if hr.hovered() || open {
            CANDY_LIGHT
        } else if on {
            Color32::WHITE
        } else {
            TEXT_FAINT
        };
        painter.text(pos2(r.center().x, r.top() + 18.0), Align2::CENTER_CENTER, m.name(), fit_font(&painter, m.name(), bold(13.0), r.width() - 8.0), name_col);
        if let Some(tag) = self.module_tag(m) {
            let size = fit_size(&painter, &tag, lcd_font(16.0), r.width() - 16.0, 16.0, 11.0);
            lcd_tag(&painter, pos2(r.center().x, r.top() + 38.0), &tag, size);
        }

        let kh = 42.0 + 5.0 + 16.0;
        for k in 0..3 {
            let cell = Rect::from_min_size(pos2(r.left(), r.top() + 54.0 + k as f32 * (kh + 8.0)), vec2(r.width(), kh));
            ui.scope_builder(UiBuilder::new().max_rect(cell).layout(Layout::top_down(Align::Center)), |ui| {
                self.module_knob(ui, setter, m, k, on);
            });
        }

        if let Some(gr) = self.module_gr(m) {
            gr_leds(&painter, Rect::from_center_size(pos2(r.center().x, r.bottom() - 44.0), vec2(52.0, 6.0)), if on { gr } else { 0.0 }, face);
        }
        let pr = Rect::from_center_size(pos2(r.center().x, r.bottom() - 20.0), vec2(34.0, 22.0));
        let presp = ui
            .interact(pr, ui.scope_id().with(("power", m as u8)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(if on { "Ausschalten" } else { "Einschalten" });
        led_pill(&painter, pr, on, face, presp.hovered());
        if presp.clicked() {
            let bp = m.on_param(&p);
            setter.begin_set_parameter(bp);
            setter.set_parameter(bp, !on);
            setter.end_set_parameter(bp);
        }
    }

    /// The three main knobs of each module.
    fn module_knob(&self, ui: &mut Ui, setter: &ParamSetter, m: Module, k: usize, on: bool) {
        let p = &self.params;
        macro_rules! kn {
            ($param:expr, $label:expr) => {
                knob(ui, setter, &$param, $label, on, 42.0, KnobLabel::Hover)
            };
        }
        let _ = match (m, k) {
            (Module::Gate, 0) => kn!(p.gate_thresh, "Threshold"),
            (Module::Gate, 1) => kn!(p.gate_range, "Range"),
            (Module::Gate, _) => kn!(p.gate_release, "Release"),
            (Module::Tune, 0) => kn!(p.tune_speed, "Speed"),
            (Module::Tune, 1) => kn!(p.tune_amount, "Amount"),
            (Module::Tune, _) => kn!(p.tune_pitch, "Pitch"),
            (Module::Eq, 0) => kn!(p.hpf, "Low Cut"),
            (Module::Eq, 1) => kn!(p.mud_gain, "Mud"),
            (Module::Eq, _) => kn!(p.lpf, "High Cut"),
            (Module::DeEss, 0) => kn!(p.ds_freq, "Freq"),
            (Module::DeEss, 1) => kn!(p.ds_thresh, "Threshold"),
            (Module::DeEss, _) => kn!(p.ds_range, "Range"),
            (Module::Fet, 0) => kn!(p.c1_thresh, "Threshold"),
            (Module::Fet, 1) => kn!(p.c1_ratio, "Ratio"),
            (Module::Fet, _) => kn!(p.c1_makeup, "Makeup"),
            (Module::Opto, 0) => kn!(p.c2_thresh, "Threshold"),
            (Module::Opto, 1) => kn!(p.c2_ratio, "Ratio"),
            (Module::Opto, _) => kn!(p.c2_makeup, "Makeup"),
            (Module::Sat, 0) => kn!(p.sat_mode, "Modus"),
            (Module::Sat, 1) => kn!(p.sat_drive, "Drive"),
            (Module::Sat, _) => kn!(p.sat_mix, "Mix"),
            (Module::Tone, 0) => kn!(p.low_gain, "Low"),
            (Module::Tone, 1) => kn!(p.pres_gain, "Presence"),
            (Module::Tone, _) => kn!(p.air_gain, "Air"),
            (Module::Double, 0) => kn!(p.dbl_amount, "Amount"),
            (Module::Double, 1) => kn!(p.dbl_width, "Width"),
            (Module::Double, _) => kn!(p.dbl_detune, "Detune"),
            (Module::Delay, 0) => kn!(p.dly_sync, "Time"),
            (Module::Delay, 1) => kn!(p.dly_feedback, "Feedback"),
            (Module::Delay, _) => kn!(p.dly_mix, "Mix"),
            (Module::Hall, 0) => kn!(p.rev_size, "Size"),
            (Module::Hall, 1) => kn!(p.rev_decay, "Decay"),
            (Module::Hall, _) => kn!(p.rev_mix, "Mix"),
            (Module::Limiter, 0) => kn!(p.lim_drive, "Drive"),
            (Module::Limiter, 1) => kn!(p.lim_ceiling, "Ceiling"),
            (Module::Limiter, _) => kn!(p.lim_release, "Release"),
        };
    }

    /// Small LCD under the module name: key/scale for Tune, delay time for Delay.
    fn module_tag(&self, m: Module) -> Option<String> {
        let p = &self.params;
        match m {
            Module::Tune => Some(tune_tag(p.tune_key.value(), p.tune_scale.value())),
            Module::Delay => {
                let tempo = self.shared.tempo.load(Ordering::Relaxed).max(20.0);
                let ms = match p.dly_sync.value().beats() {
                    Some(b) => b * 60_000.0 / tempo,
                    None => p.dly_time.value(),
                };
                Some(format!("{ms:.0} ms"))
            }
            _ => None,
        }
    }

    /// Gain reduction of the dynamics modules (dB, ≤ 0).
    fn module_gr(&self, m: Module) -> Option<f32> {
        let sh = &self.shared;
        let a = match m {
            Module::Gate => &sh.gate_gr,
            Module::DeEss => &sh.ds_gr,
            Module::Fet => &sh.c1_gr,
            Module::Opto => &sh.c2_gr,
            Module::Limiter => &sh.lim_gr,
            _ => return None,
        };
        Some(a.load(Ordering::Relaxed))
    }

    /// "+" between the modules where own plugins can go.
    fn insert_point(&mut self, ui: &mut Ui, r: Rect, pos: SlotPos, free: Option<usize>, action: &mut Option<SlotAction>) {
        let screen = ui.ctx().content_rect();
        let base = well_color(screen, r.center());
        let painter = ui.painter().clone();
        painter.rect_filled(r, egui::CornerRadius::same(10), over(base, Color32::from_rgb(12, 4, 36), 0.35));
        let kr = Rect::from_center_size(pos2(r.center().x, r.center().y - 22.0), vec2(18.0, 18.0));
        let enabled = free.is_some();
        let resp = ui.interact(kr.expand(3.0), ui.scope_id().with(("insert", pos as u8)), if enabled { Sense::click() } else { Sense::hover() });
        let resp = if enabled { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp };
        let hi = if enabled && resp.hovered() { 0.55 } else { 0.35 };
        gradient_rrect(&painter, kr, 9.0, over(base, Color32::WHITE, hi), over(base, Color32::WHITE, 0.12));
        draw_icon(&painter, kr, Icon::Plus, if enabled { Color32::WHITE } else { TEXT_FAINT }, 11.0);
        vertical_text(&painter, pos2(r.center().x, r.center().y + 16.0), pos.label(), bold(11.0), TEXT_FAINT);
        let resp = resp.on_hover_text(if enabled {
            format!("Eigenes Plugin laden: {}", pos.hint())
        } else {
            "Alle 4 Plugin-Slots sind belegt".to_string()
        });
        if enabled {
            self.plugin_picker(&resp, pos, action);
        }
    }

    /// Searchable list of the VST3 plugins on this PC.
    fn plugin_picker(&mut self, resp: &egui::Response, pos: SlotPos, action: &mut Option<SlotAction>) {
        let mut list = self.vst3_list.take();
        let mut search = std::mem::take(&mut self.vst3_search);
        egui::Popup::menu(resp)
            .align(egui::RectAlign::RIGHT_START)
            .gap(8.0)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .width(320.0)
            .show(|ui| {
                if list.is_none() {
                    list = Some(scan::scan());
                }
                ui.label(RichText::new(format!("Plugin laden · {}", pos.label())).font(bold(14.0)));
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut search).hint_text("Suchen").desired_width(250.0));
                    if button(ui, "↻", Btn::Chip, true, 0.0).on_hover_text("VST3-Ordner neu lesen").clicked() {
                        list = Some(scan::scan());
                    }
                });
                ui.add_space(4.0);
                let entries = list.as_deref().unwrap_or(&[]);
                if entries.is_empty() {
                    ui.label(RichText::new("Keine VST3-Plugins gefunden").color(TEXT_FAINT));
                }
                let q = search.trim().to_lowercase();
                egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    for (k, e) in entries.iter().enumerate() {
                        if !q.is_empty() && !e.name.to_lowercase().contains(&q) && !e.vendor.to_lowercase().contains(&q) {
                            continue;
                        }
                        let text = if e.vendor.is_empty() { e.name.clone() } else { format!("{}  ·  {}", e.name, e.vendor) };
                        if ui.add(egui::Button::selectable(false, text).min_size(vec2(ui.available_width(), 0.0))).clicked() {
                            *action = Some(SlotAction::Load(k, pos));
                            ui.close();
                        }
                    }
                });
            });
        self.vst3_search = search;
        self.vst3_list = list;
    }

    fn slot_action(&mut self, a: SlotAction) {
        let slots = self.params.slots.0.clone();
        match a {
            SlotAction::Load(k, pos) => {
                let entry = self.vst3_list.as_ref().and_then(|l| l.get(k)).cloned();
                if let (Some(e), Some(i)) = (entry, slots.first_free()) {
                    match slots.load(i, &e.path, e.class_name.as_deref(), pos) {
                        Ok(name) => self.set_status(format!("✔ {name} geladen ({})", pos.label()), StatusKind::Ok),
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

    // ----------------------------------------------------------------------------------- bottom

    fn bottom_bar(&mut self, ui: &mut Ui, setter: &ParamSetter, r: Rect) {
        let io = Rect::from_min_size(r.min, vec2(236.0, r.height()));
        let an = Rect::from_min_size(pos2(r.right() - 250.0, r.top()), vec2(250.0, r.height()));
        let sp = Rect::from_min_max(pos2(io.right() + 10.0, r.top()), pos2(an.left() - 10.0, r.bottom()));
        self.io_panel(ui, setter, io);
        let sr = self.shared.sample_rate.load(Ordering::Relaxed);
        let shared = self.shared.clone();
        self.spectrum.draw(ui, sp, &shared.scope, sr);
        self.analysis_panel(ui, setter, an);
    }

    /// Input and output gain, peak meters for input, output and the beat.
    fn io_panel(&mut self, ui: &mut Ui, setter: &ParamSetter, r: Rect) {
        let base = shell_at(ui.ctx().content_rect(), r.center());
        let painter = ui.painter().clone();
        plastic(&painter, r, 14.0, base);
        let p = self.params.clone();
        for (k, (param, label)) in [(&p.in_gain, "Input"), (&p.out_gain, "Output")].into_iter().enumerate() {
            let cell = Rect::from_center_size(pos2(r.left() + 43.0 + k as f32 * 70.0, r.center().y + 2.0), vec2(70.0, 54.0 + 5.0 + 16.0));
            ui.scope_builder(UiBuilder::new().max_rect(cell).layout(Layout::top_down(Align::Center)), |ui| {
                knob(ui, setter, param, label, true, 54.0, KnobLabel::Hover);
            });
        }
        let sh = &self.shared;
        let meters = [
            ("In", sh.in_peak.load(Ordering::Relaxed)),
            ("Out", sh.out_peak.load(Ordering::Relaxed)),
            ("Beat", sh.beat_peak.load(Ordering::Relaxed)),
        ];
        let x0 = r.left() + 156.0;
        for (k, (label, v)) in meters.into_iter().enumerate() {
            let mr = Rect::from_min_size(pos2(x0 + k as f32 * 26.0, r.center().y - 58.0), vec2(10.0, 100.0));
            lcd_meter(&painter, mr, v);
            painter.text(pos2(mr.center().x, mr.bottom() + 11.0), Align2::CENTER_CENTER, label, bold(10.5), TEXT_FAINT);
            if k == 2 {
                // what actually arrives on the sidechain, so a broken FL routing can be told apart
                let hover = Rect::from_min_max(pos2(mr.left() - 7.0, mr.top()), pos2(mr.right() + 9.0, mr.bottom() + 18.0));
                ui.interact(hover, ui.scope_id().with("beat_meter"), Sense::hover()).on_hover_text(sidechain_tip(v));
            }
        }
    }

    /// Analyse key, the three results on an LCD (each clickable), "An den Beat anpassen".
    fn analysis_panel(&mut self, ui: &mut Ui, setter: &ParamSetter, r: Rect) {
        let base = shell_at(ui.ctx().content_rect(), r.center());
        let painter = ui.painter().clone();
        plastic(&painter, r, 14.0, base);
        let inner = r.shrink(12.0);
        let running = self.shared.analysis_running.load(Ordering::Relaxed)
            || self.analysis_started.is_some_and(|t| t.elapsed().as_millis() < 300);
        let top = Rect::from_min_size(inner.min, vec2(inner.width(), 37.0));
        ui.scope_builder(UiBuilder::new().max_rect(top), |ui| {
            if running {
                if button_sized(ui, "Stop", Btn::Special, true, inner.width(), 34.0).clicked() {
                    self.shared.analysis_cmd.store(ANALYSIS_STOP, Ordering::Release);
                }
            } else if button_sized(ui, "Analysieren", Btn::Special, true, inner.width(), 34.0)
                .on_hover_text("Starten, dann den Song in FL abspielen (bis 30 s)")
                .clicked()
            {
                self.shared.analysis_cmd.store(ANALYSIS_START, Ordering::Release);
                self.analysis_started = Some(Instant::now());
                self.status = None;
            }
        });
        let bottom = Rect::from_min_size(pos2(inner.left(), inner.bottom() - 37.0), vec2(inner.width(), 37.0));
        let lr = Rect::from_min_max(pos2(inner.left(), top.bottom() + 6.0), pos2(inner.right(), bottom.top() - 6.0));
        lcd(&painter, lr, 8.0, 2.0);
        let analysis: Option<AnalysisResult> = self.params.ai.read().analysis.clone();
        if running {
            self.analysis_progress(&painter, lr);
        } else {
            self.analysis_rows(ui, setter, lr, analysis.as_ref());
        }
        let has_beat = analysis.as_ref().is_some_and(|a| a.beat.is_some());
        let job_running = self.job.is_running();
        ui.scope_builder(UiBuilder::new().max_rect(bottom), |ui| {
            let tip = if !has_beat {
                "Erst mit verbundenem Beat analysieren"
            } else if self.config.mode == AiMode::App {
                "Kopiert einen Prompt für die Claude-App: Pegel, Präsenz, Tonart und Raum passend zum Beat"
            } else {
                "Die KI passt Pegel, Präsenz, Tonart und Raum an den Beat an"
            };
            if button_sized(ui, "An den Beat anpassen", Btn::Primary, has_beat && !job_running, inner.width(), 34.0)
                .on_hover_text(tip)
                .clicked()
            {
                if self.config.mode == AiMode::App {
                    self.prompt = BEAT_FIT_PROMPT.to_string();
                    self.copy_app_prompt(BEAT_FIT_PROMPT.to_string());
                } else {
                    self.generate(BEAT_FIT_PROMPT.to_string());
                }
            }
        });
    }

    fn analysis_progress(&self, painter: &egui::Painter, lr: Rect) {
        let sh = &self.shared;
        let prog = sh.analysis_progress.load(Ordering::Relaxed);
        let vs = sh.analysis_seconds.load(Ordering::Relaxed);
        let bs = sh.analysis_beat_seconds.load(Ordering::Relaxed);
        let playing = sh.playing.load(Ordering::Relaxed);
        let area = lr.shrink2(vec2(10.0, 4.0));
        let row_h = area.height() / 3.0;
        for (i, (l, v)) in [("Stimme", vs), ("Beat", bs)].into_iter().enumerate() {
            let y = area.top() + (i as f32 + 0.5) * row_h;
            painter.text(pos2(area.left(), y), Align2::LEFT_CENTER, l, lcd_font(19.0), LCD_DIM);
            painter.text(pos2(area.right(), y), Align2::RIGHT_CENTER, format!("{v:.0} s"), lcd_font(19.0), LCD_INK);
        }
        let y = area.top() + 2.5 * row_h;
        if !playing && vs < 1.0 && bs < 1.0 {
            painter.text(pos2(area.center().x, y), Align2::CENTER_CENTER, "Play in FL drücken", lcd_font(19.0), LCD_INK);
        } else {
            let bar = Rect::from_center_size(pos2(area.center().x, y), vec2(area.width(), 10.0));
            painter.rect_stroke(bar, egui::CornerRadius::same(2), Stroke::new(1.5, LCD_INK), egui::StrokeKind::Inside);
            let fill = Rect::from_min_size(bar.min + vec2(3.0, 3.0), vec2((bar.width() - 6.0) * prog.clamp(0.0, 1.0), bar.height() - 6.0));
            painter.rect_filled(fill, egui::CornerRadius::same(1), LCD_INK);
        }
    }

    /// Key, vocal level and "over the beat"; a click on a row applies it.
    fn analysis_rows(&mut self, ui: &mut Ui, setter: &ParamSetter, lr: Rect, a: Option<&AnalysisResult>) {
        let painter = ui.painter().clone();
        let area = lr.shrink2(vec2(10.0, 4.0));
        let row_h = area.height() / 3.0;
        let key = a.and_then(|a| match &a.beat {
            Some(b) if b.key_root.is_some() && b.key_confidence >= 0.3 => Some((b.key_root.unwrap_or(0), b.key_minor.unwrap_or(false), "Beat")),
            _ => match (a.key_root, a.key_minor) {
                (Some(r), Some(m)) => Some((r, m, "Stimme")),
                _ => None,
            },
        });
        let vocal = a.filter(|a| a.vocal_present);
        let fit = a.and_then(|a| a.fit.as_ref());
        let dash = || "–".to_string();
        let rows: [(&str, String, Option<String>); 3] = [
            (
                "Tonart",
                key.map(|(r, m, _)| key_label(r, m)).unwrap_or_else(dash),
                key.map(|(r, m, src)| format!("Klick: Tune auf {} stellen (erkannt aus: {src})", key_label(r, m))),
            ),
            (
                "Stimme",
                vocal.map(|a| format!("{:.0} dB", a.active_rms_db).replace('-', "−")).unwrap_or_else(dash),
                vocal.map(|a| {
                    let t = (a.input_gain_db + (-18.0 - a.active_rms_db)).clamp(-24.0, 24.0);
                    format!("Klick: Input-Gain auf {t:+.1} dB (Ziel −18 dBFS)")
                }),
            ),
            (
                "Über Beat",
                fit.map(|f| format!("{:+.1} dB", f.presence_margin_db()).replace('.', ",")).unwrap_or_else(dash),
                fit.map(|_| "Klick: Output so setzen, dass die Stimme ca. 4 dB über dem Beat liegt".to_string()),
            ),
        ];
        let mut clicked: Option<usize> = None;
        for (i, (label, value, tip)) in rows.iter().enumerate() {
            let rr = Rect::from_min_size(pos2(area.left() - 5.0, area.top() + i as f32 * row_h), vec2(area.width() + 10.0, row_h));
            let resp = ui.interact(rr, ui.scope_id().with(("analysis_row", i)), if tip.is_some() { Sense::click() } else { Sense::hover() });
            let resp = if tip.is_some() { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp };
            if tip.is_some() && resp.hovered() {
                painter.rect_filled(rr, egui::CornerRadius::same(3), with_alpha(LCD_INK, 0.10));
            }
            painter.text(pos2(area.left(), rr.center().y), Align2::LEFT_CENTER, *label, lcd_font(19.0), LCD_DIM);
            painter.text(pos2(area.right(), rr.center().y), Align2::RIGHT_CENTER, value, lcd_font(19.0), if tip.is_some() { LCD_INK } else { LCD_FAINT });
            if let Some(t) = tip {
                if resp.on_hover_text(t.as_str()).clicked() {
                    clicked = Some(i);
                }
            }
        }
        let Some(i) = clicked else {
            return;
        };
        let p = self.params.clone();
        match i {
            0 => {
                if let Some((root, minor, _)) = key {
                    setter.begin_set_parameter(&p.tune_key);
                    setter.set_parameter(&p.tune_key, Key::from_index(root));
                    setter.end_set_parameter(&p.tune_key);
                    setter.begin_set_parameter(&p.tune_scale);
                    setter.set_parameter(&p.tune_scale, if minor { Scale::Minor } else { Scale::Major });
                    setter.end_set_parameter(&p.tune_scale);
                    self.set_status(format!("Tune: {}", key_label(root, minor)), StatusKind::Ok);
                }
            }
            1 => {
                if let Some(a) = vocal {
                    let target = (a.input_gain_db + (-18.0 - a.active_rms_db)).clamp(-24.0, 24.0);
                    setter.begin_set_parameter(&p.in_gain);
                    setter.set_parameter(&p.in_gain, target);
                    setter.end_set_parameter(&p.in_gain);
                    self.set_status(format!("Input-Gain auf {target:+.1} dB gesetzt"), StatusKind::Ok);
                }
            }
            _ => {
                if let Some(f) = fit {
                    let new_out = (f.output_gain_db + (4.0 - f.presence_margin_db())).clamp(-24.0, 12.0);
                    setter.begin_set_parameter(&p.out_gain);
                    setter.set_parameter(&p.out_gain, new_out);
                    setter.end_set_parameter(&p.out_gain);
                    self.set_status(format!("Output-Gain auf {new_out:+.1} dB gesetzt"), StatusKind::Ok);
                }
            }
        }
    }

    // ----------------------------------------------------------------------------------- windows

    /// All settings of one module.
    fn detail_window(&mut self, ctx: &egui::Context, setter: &ParamSetter) {
        let Some(m) = self.detail else {
            return;
        };
        let mut open = true;
        let p = self.params.clone();
        let info = self.detail_info(m);
        egui::Window::new(m.title())
            .id(egui::Id::unique(("module_detail", m as u8)))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_TOP, vec2(0.0, 176.0))
            .show(ctx, |ui| {
                ui.set_width(detail_width(m));
                let on = m.on_param(&p).value();
                ui.horizontal(|ui| {
                    switch(ui, setter, m.on_param(&p), vec2(34.0, 22.0));
                    ui.label(RichText::new(if on { "An" } else { "Aus" }).color(TEXT_DIM));
                    if let Some(info) = &info {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(RichText::new(format!(" {info} ")).font(lcd_font(19.0)).color(LCD_INK).background_color(LCD));
                        });
                    }
                });
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(4.0, 10.0);
                    detail_controls(ui, setter, &p, m, on);
                });
            });
        if !open {
            self.detail = None;
        }
    }

    fn detail_info(&self, m: Module) -> Option<String> {
        match m {
            Module::Tune if self.params.tune_on.value() && self.shared.tune_voiced.load(Ordering::Relaxed) => {
                let n = self.shared.tune_note.load(Ordering::Relaxed);
                let c = self.shared.tune_cents.load(Ordering::Relaxed);
                Some(format!("{}  {:+.0} ct", note_name(n), c))
            }
            Module::Delay => self.module_tag(m),
            _ => None,
        }
    }

    /// What the chain does, the AI's answer, and the user's own plugins it uses.
    fn info_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_info;
        let (name, expl, sources, external) = {
            let ai = self.params.ai.read();
            (ai.chain_name.clone(), ai.explanation.clone(), ai.sources.clone(), ai.external.clone())
        };
        let reply = self.ai_reply.clone();
        egui::Window::new("Chain")
            .id(egui::Id::unique("chain_info"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(440.0)
            .anchor(Align2::LEFT_TOP, vec2(150.0, 70.0))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().max_height(470.0).show(ui, |ui| {
                    if let Some(r) = &reply {
                        ui.label(RichText::new("Antwort der KI").font(bold(14.0)).color(CANDY_LIGHT));
                        ui.label(RichText::new(r).size(13.0));
                        ui.add_space(6.0);
                        ui.separator();
                    }
                    let (title, sub) = split_name(&name);
                    if title.is_empty() {
                        ui.label(RichText::new("Noch keine Chain geladen.").color(TEXT_FAINT));
                    } else {
                        ui.label(RichText::new(title).font(bold(18.0)).color(Color32::WHITE));
                        if let Some(s) = sub {
                            ui.label(RichText::new(s).color(TEXT_FAINT));
                        }
                    }
                    if !expl.is_empty() {
                        ui.add_space(4.0);
                        ui.label(RichText::new(&expl).size(13.0).color(TEXT_DIM));
                    }
                    if !sources.is_empty() {
                        ui.add_space(4.0);
                        for (t, u) in sources.iter().take(5) {
                            let short: String = t.chars().take(56).collect();
                            ui.hyperlink_to(RichText::new(short).size(12.0), u);
                        }
                    }
                    if !external.is_empty() {
                        ui.add_space(6.0);
                        ui.separator();
                        self.external_steps(ui, &name, &external);
                    }
                });
            });
        self.show_info = open;
    }

    /// Own plugins the current chain wants (FL mixer or VoxChain's slots).
    fn external_steps(&mut self, ui: &mut Ui, chain: &str, steps: &[ExternalStep]) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Deine Plugins").font(bold(14.0)).color(Color32::WHITE));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, "Kopieren", Btn::Chip, true, 0.0).on_hover_text("Anleitung kopieren").clicked() && self.set_clipboard(external_text(chain, steps)) {
                    self.set_status("✔ Anleitung kopiert", StatusKind::Ok);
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
            ui.add_space(2.0);
            ui.label(RichText::new(title).size(12.0).color(TEXT_FAINT));
            for st in list {
                let head = match st.replaces.label() {
                    Some(m) => format!("{} · statt {m}", st.plugin),
                    None => st.plugin.clone(),
                };
                ui.horizontal(|ui| {
                    ui.label(RichText::new(head).font(bold(13.0)).color(TEXT));
                    if st.slot.is_internal()
                        && !loaded.iter().any(|n| names_match(n, &st.plugin))
                        && button(ui, "In Slot laden", Btn::Chip, true, 0.0).clicked()
                    {
                        load = Some(st.clone());
                    }
                });
                if !st.settings.is_empty() {
                    ui.label(RichText::new(&st.settings).size(12.5).color(TEXT_DIM));
                }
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
            self.set_status("Alle 4 Plugin-Slots sind belegt", StatusKind::Err);
            return;
        };
        let pos = match st.slot {
            Slot::Pre => SlotPos::Pre,
            Slot::Mid => SlotPos::Mid,
            _ => SlotPos::Post,
        };
        match slots.load(i, &e.path, e.class_name.as_deref(), pos) {
            Ok(name) => self.set_status(format!("✔ {name} geladen ({})", pos.label()), StatusKind::Ok),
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
                    ui.label(RichText::new(n).size(12.0).color(TEXT_FAINT));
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
                ui.label(RichText::new(format!("{} Plugins", plugins::parse_lines(&self.plugins_text).len())).size(12.0).color(TEXT_FAINT));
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
            .default_width(540.0)
            .max_height(560.0)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().min_scrolled_height(480.0).max_height(520.0).show(ui, |ui| {
                    for (i, (title, lines)) in HELP.iter().enumerate() {
                        egui::CollapsingHeader::new(RichText::new(*title).font(bold(14.0)).color(Color32::WHITE))
                            .id_salt(("help", i))
                            .default_open(i == 0)
                            .show(ui, |ui| {
                                for l in *lines {
                                    ui.horizontal_top(|ui| {
                                        ui.label(RichText::new("•").color(CANDY_LIGHT));
                                        ui.add(egui::Label::new(RichText::new(*l).size(13.0).color(TEXT_DIM)).wrap());
                                    });
                                }
                                ui.add_space(4.0);
                            });
                    }
                });
            });
        self.show_help = open;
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
            .default_width(340.0)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, -80.0))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let r = ui.add(egui::TextEdit::singleline(&mut d.name).desired_width(230.0).hint_text("Name"));
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        save = true;
                    }
                    if button(ui, "Einfügen", Btn::Chip, true, 0.0).on_hover_text("Name aus der Zwischenablage").clicked() {
                        if let Some(t) = self.clipboard_text() {
                            d.name = t.lines().next().unwrap_or("").trim().chars().take(60).collect();
                        }
                    }
                });
                if n_slots > 0 {
                    ui.checkbox(&mut d.with_slots, format!("Plugin-Slots mitspeichern ({n_slots})"));
                }
                if user_presets::exists(&d.name) {
                    ui.label(RichText::new("Überschreibt das vorhandene Preset.").size(12.0).color(WARN));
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
        let mut save_profile = false;
        let analysis: Option<AnalysisResult> = self.params.ai.read().analysis.clone().filter(|a| a.vocal_present);
        let section = |ui: &mut Ui, t: &str| {
            ui.label(RichText::new(t).font(bold(14.0)).color(Color32::WHITE));
        };
        egui::Window::new("Einstellungen")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(440.0)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                section(ui, "KI-Modus");
                ui.horizontal(|ui| {
                    if ui.radio(self.config.mode == AiMode::App, "Abo (Claude-App)").clicked() {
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
                section(ui, "API-Key");
                ui.label(
                    RichText::new(if self.config.has_key() {
                        format!("Hinterlegt: {}", self.config.masked_key())
                    } else {
                        "Noch keiner hinterlegt.".to_string()
                    })
                    .color(if self.config.has_key() { GOOD } else { WARN }),
                );
                ui.horizontal(|ui| {
                    if ui.button("Aus Zwischenablage einfügen").clicked() {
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
                    ui.add(egui::TextEdit::singleline(&mut self.key_input).password(true).hint_text("oder hier eintippen").desired_width(290.0));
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

                section(ui, "Modell");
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
                section(ui, "Stimmprofil");
                ui.horizontal(|ui| {
                    match &self.config.voice_profile {
                        Some(v) => {
                            let text = format!("Gespeichert am {}{}", v.date(), v.range().map(|r| format!(" · {r}")).unwrap_or_default());
                            ui.label(RichText::new(text).color(TEXT_DIM));
                        }
                        None => {
                            ui.label(RichText::new("Keins gespeichert").color(TEXT_FAINT));
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if self.config.voice_profile.is_some() && ui.button("Löschen").clicked() {
                            clear_profile = true;
                        }
                        let saved = match (&self.config.voice_profile, &analysis) {
                            (Some(v), Some(a)) => v.analysis.active_seconds == a.active_seconds && v.analysis.bands_db == a.bands_db,
                            _ => false,
                        };
                        if ui
                            .add_enabled(analysis.is_some() && !saved, egui::Button::new("Aus Analyse speichern"))
                            .on_hover_text("Stimmlage und Klang deiner Stimme merken. Die KI nutzt das Profil in allen Projekten, wenn keine aktuelle Analyse da ist.")
                            .on_disabled_hover_text(if saved { "Die aktuelle Analyse ist schon gespeichert" } else { "Erst mit Gesang analysieren" })
                            .clicked()
                        {
                            save_profile = true;
                        }
                    });
                });
                ui.add_space(8.0);
                ui.separator();
                section(ui, "Fenstergröße");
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
                section(ui, "Meine Plugins");
                ui.horizontal(|ui| {
                    if ui.checkbox(&mut self.config.use_my_plugins, "In KI-Chains verwenden").changed() {
                        changed = true;
                    }
                    ui.label(RichText::new(format!("{} Plugins", self.config.my_plugins.len())).color(TEXT_FAINT));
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
        if save_profile {
            if let Some(a) = &analysis {
                self.config.voice_profile = VoiceProfile::from_analysis(a);
                changed = true;
            }
        }
        if changed {
            if let Err(e) = self.config.save() {
                self.set_status(format!("Einstellungen nicht gespeichert: {e}"), StatusKind::Err);
            } else if save_profile {
                self.set_status("✔ Stimmprofil gespeichert", StatusKind::Ok);
            } else if self.config.has_key() {
                self.set_status("✔ Einstellungen gespeichert", StatusKind::Ok);
            }
        }
        self.show_settings = open && !close;
    }
}

/// Order and titles of own-plugin steps (signal flow).
const STEP_GROUPS: [(Slot, &str); 5] = [
    (Slot::Before, "Über VoxChain (FL-Mixer)"),
    (Slot::Pre, "In VoxChain · Pre"),
    (Slot::Mid, "In VoxChain · Mid"),
    (Slot::Post, "In VoxChain · Post"),
    (Slot::After, "Unter VoxChain (FL-Mixer)"),
];

/// " · 2 eigene Plugins" when a chain brings own plugins.
fn plugin_note(spec: &ChainSpec) -> String {
    match spec.external_plugins.len() {
        0 => String::new(),
        1 => " · 1 eigenes Plugin (i)".into(),
        n => format!(" · {n} eigene Plugins (i)"),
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
    /// load entry k of the VST3 list at a position
    Load(usize, SlotPos),
    Remove(usize),
    Pos(usize, SlotPos),
    Bypass(usize, bool),
    Editor(usize),
}

/// A loaded plugin in the module row: LED = on/off, a click on the name opens its menu.
fn plugin_strip(ui: &mut Ui, r: Rect, i: usize, v: &SlotView, action: &mut Option<SlotAction>) {
    let screen = ui.ctx().content_rect();
    let base = well_color(screen, r.center());
    let face = over(base, Color32::WHITE, 0.10);
    let painter = ui.painter().clone();
    plastic(&painter, r, 8.0, base);
    let on = v.loaded && !v.bypass;

    let led = Rect::from_center_size(pos2(r.center().x, r.top() + 17.0), vec2(20.0, 14.0));
    let lr = ui.interact(led, ui.scope_id().with(("plugin_led", i)), if v.loaded { Sense::click() } else { Sense::hover() });
    let lr = if v.loaded { lr.on_hover_cursor(egui::CursorIcon::PointingHand) } else { lr };
    led_pill(&painter, led, on, face, v.loaded && lr.hovered());
    if lr.on_hover_text(if on { "An (Klick = Bypass)" } else { "Bypass (Klick = an)" }).clicked() {
        *action = Some(SlotAction::Bypass(i, on));
    }

    let body = Rect::from_min_max(pos2(r.left(), led.bottom() + 6.0), r.max);
    let resp = ui.interact(body, ui.scope_id().with(("plugin", i)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.hovered() {
        painter.rect_filled(body.shrink2(vec2(2.0, 0.0)).with_max_y(r.bottom() - 4.0), egui::CornerRadius::same(6), with_alpha(Color32::WHITE, 0.07));
    }
    let col = if v.error.is_some() {
        BAD
    } else if resp.hovered() {
        CANDY_LIGHT
    } else if on {
        Color32::WHITE
    } else {
        TEXT_FAINT
    };
    let name = fit_text(&painter, &v.name, bold(12.0), body.height() - 24.0);
    vertical_text(&painter, body.center(), &name, bold(12.0), col);

    let mut tip = if v.vendor.is_empty() { v.name.clone() } else { format!("{} · {}", v.name, v.vendor) };
    if v.latency > 0 {
        tip.push_str(&format!("\nLatenz: {} Samples", v.latency));
    }
    if let Some(e) = &v.error {
        tip.push_str(&format!("\n{e}"));
    }
    let resp = resp.on_hover_text(tip);
    egui::Popup::menu(&resp).align(egui::RectAlign::RIGHT_START).gap(6.0).show(|ui| {
        ui.set_min_width(170.0);
        ui.label(RichText::new(&v.name).font(bold(14.0)).color(Color32::WHITE));
        if let Some(e) = &v.error {
            ui.label(RichText::new(e).size(12.0).color(BAD));
        }
        ui.add_space(2.0);
        if ui.add_enabled(v.loaded && v.has_editor, egui::Button::new("Fenster öffnen")).clicked() {
            *action = Some(SlotAction::Editor(i));
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for pos in SlotPos::ALL {
                if ui.selectable_label(v.pos == pos, pos.label()).on_hover_text(pos.hint()).clicked() && v.pos != pos {
                    *action = Some(SlotAction::Pos(i, pos));
                }
            }
        });
        if ui.button(RichText::new("Entfernen").color(BAD)).clicked() {
            *action = Some(SlotAction::Remove(i));
        }
    });
}

/// Every setting of one module, for its window.
fn detail_controls(ui: &mut Ui, setter: &ParamSetter, p: &VoxParams, m: Module, on: bool) {
    macro_rules! kn {
        ($param:expr, $label:expr) => {
            knob(ui, setter, &$param, $label, on, 46.0, KnobLabel::Always);
        };
    }
    match m {
        Module::Gate => {
            kn!(p.gate_thresh, "Threshold");
            kn!(p.gate_range, "Range");
            kn!(p.gate_attack, "Attack");
            kn!(p.gate_hold, "Hold");
            kn!(p.gate_release, "Release");
        }
        Module::Tune => {
            enum_select(ui, setter, &p.tune_key, "Tonart", 64.0, None);
            enum_select(ui, setter, &p.tune_scale, "Skala", 128.0, Some(&SCALE_NAMES));
            kn!(p.tune_speed, "Speed");
            kn!(p.tune_amount, "Amount");
            ui.end_row();
            knob(ui, setter, &p.tune_humanize, "Humanize", on, 46.0, KnobLabel::Always)
                .on_hover_text("Gehaltene Töne werden langsamer korrigiert und behalten ihr Vibrato. Kurze Töne snappen weiter mit Speed.");
            knob(ui, setter, &p.tune_flex, "Flex", on, 46.0, KnobLabel::Always)
                .on_hover_text("Korrigiert nur, wenn die Stimme nah am Ton ist: Slides, Scoops und Bends bleiben natürlich.");
            kn!(p.tune_pitch, "Pitch");
            kn!(p.tune_formant, "Formant");
        }
        Module::Eq => {
            kn!(p.hpf, "Low Cut");
            enum_select(ui, setter, &p.hpf_slope, "Flanke", 104.0, None);
            kn!(p.lpf, "High Cut");
            knob(ui, setter, &p.eq_analog, "Analog", on, 46.0, KnobLabel::Always)
                .on_hover_text("Gibt angehobenen Bändern Obertöne wie ein analoger EQ. Absenkungen bleiben sauber.");
            ui.end_row();
            kn!(p.mud_freq, "Mud Freq");
            kn!(p.mud_gain, "Mud");
            kn!(p.mud_q, "Mud Q");
            kn!(p.mid_freq, "Mid Freq");
            kn!(p.mid_gain, "Mid");
            kn!(p.mid_q, "Mid Q");
        }
        Module::DeEss => {
            kn!(p.ds_freq, "Freq");
            kn!(p.ds_thresh, "Threshold");
            kn!(p.ds_range, "Range");
        }
        Module::Fet => {
            kn!(p.c1_thresh, "Threshold");
            kn!(p.c1_ratio, "Ratio");
            kn!(p.c1_attack, "Attack");
            kn!(p.c1_release, "Release");
            kn!(p.c1_makeup, "Makeup");
            kn!(p.c1_mix, "Mix");
        }
        Module::Opto => {
            kn!(p.c2_thresh, "Threshold");
            kn!(p.c2_ratio, "Ratio");
            kn!(p.c2_attack, "Attack");
            kn!(p.c2_release, "Release");
            kn!(p.c2_makeup, "Makeup");
            kn!(p.c2_mix, "Mix");
        }
        Module::Sat => {
            enum_select(ui, setter, &p.sat_mode, "Modus", 104.0, None);
            kn!(p.sat_drive, "Drive");
            kn!(p.sat_mix, "Mix");
        }
        Module::Tone => {
            kn!(p.low_freq, "Low Freq");
            kn!(p.low_gain, "Low");
            kn!(p.pres_freq, "Pres Freq");
            kn!(p.pres_gain, "Presence");
            kn!(p.pres_q, "Pres Q");
            kn!(p.air_freq, "Air Freq");
            kn!(p.air_gain, "Air");
            knob(ui, setter, &p.tone_analog, "Analog", on, 46.0, KnobLabel::Always)
                .on_hover_text("Gibt Anhebungen Obertöne wie ein analoger EQ: Low = Wärme, Präsenz = Biss, Air = Glanz. Absenkungen bleiben sauber.");
        }
        Module::Double => {
            kn!(p.dbl_amount, "Amount");
            kn!(p.dbl_width, "Width");
            kn!(p.dbl_delay, "Delay");
            kn!(p.dbl_detune, "Detune");
        }
        Module::Delay => {
            enum_select(ui, setter, &p.dly_sync, "Sync", 112.0, None);
            kn!(p.dly_time, "Time (frei)");
            kn!(p.dly_feedback, "Feedback");
            kn!(p.dly_mix, "Mix");
            bool_cell(ui, setter, &p.dly_pingpong, "Ping-Pong");
            kn!(p.dly_hpf, "Low Cut");
            kn!(p.dly_lpf, "High Cut");
            kn!(p.dly_duck, "Ducking");
        }
        Module::Hall => {
            kn!(p.rev_size, "Size");
            kn!(p.rev_decay, "Decay");
            kn!(p.rev_predelay, "Pre-Delay");
            kn!(p.rev_damp, "Damping");
            kn!(p.rev_hpf, "Low Cut");
            kn!(p.rev_width, "Width");
            kn!(p.rev_duck, "Ducking");
            kn!(p.rev_mix, "Mix");
        }
        Module::Limiter => {
            kn!(p.lim_drive, "Drive");
            kn!(p.lim_ceiling, "Ceiling");
            kn!(p.lim_release, "Release");
        }
    }
}

/// Width of the settings window: the widest row of `detail_controls`.
fn detail_width(m: Module) -> f32 {
    // knob cells are 72 wide, 4 apart
    let row = |knobs: f32, extra: &[f32]| knobs * 72.0 + extra.iter().sum::<f32>() + (knobs + extra.len() as f32 - 1.0) * 4.0;
    let w = match m {
        Module::Gate => row(5.0, &[]),
        Module::Tune => row(2.0, &[64.0, 128.0]),
        Module::Eq => row(6.0, &[]),
        Module::DeEss | Module::Limiter => row(3.0, &[]),
        Module::Fet | Module::Opto => row(6.0, &[]),
        Module::Sat => row(2.0, &[104.0]),
        Module::Tone => row(8.0, &[]),
        Module::Double => row(4.0, &[]),
        Module::Delay => row(6.0, &[112.0, 76.0]),
        Module::Hall => row(8.0, &[]),
    };
    w.max(260.0) + 2.0
}

/// Height of a knob cell with KnobLabel::Always at d = 46, so selects line up with knobs.
const DETAIL_CELL_H: f32 = 46.0 + 5.0 + 31.0;

const SCALE_NAMES: [&str; 6] = ["Chromatisch", "Dur", "Moll", "Harmonisch Moll", "Dur pentatonisch", "Moll pentatonisch"];

/// Dropdown for an enum parameter, in a cell as tall as a knob.
fn enum_select<T: Enum + PartialEq + 'static>(ui: &mut Ui, setter: &ParamSetter, p: &EnumParam<T>, label: &str, w: f32, names: Option<&[&str]>) {
    let variants = T::variants();
    let name = |i: usize| names.and_then(|n| n.get(i).copied()).unwrap_or(variants[i]);
    let cur = p.value().to_index();
    ui.allocate_ui_with_layout(vec2(w, DETAIL_CELL_H), Layout::top_down(Align::Center), |ui| {
        ui.set_min_size(vec2(w, DETAIL_CELL_H));
        ui.add_space(10.0);
        let mut sel = cur;
        egui::ComboBox::from_id_salt(("enum", label))
            .selected_text(name(cur))
            .width(w - 6.0)
            .show_ui(ui, |ui| {
                for i in 0..variants.len() {
                    ui.selectable_value(&mut sel, i, name(i));
                }
            });
        ui.add_space(4.0);
        ui.label(RichText::new(label).font(body(12.0)).color(TEXT_DIM));
        if sel != cur {
            setter.begin_set_parameter(p);
            setter.set_parameter(p, T::from_index(sel));
            setter.end_set_parameter(p);
        }
    });
}

/// On/off LED pill with a label, in a cell as tall as a knob.
fn bool_cell(ui: &mut Ui, setter: &ParamSetter, p: &BoolParam, label: &str) {
    ui.allocate_ui_with_layout(vec2(76.0, DETAIL_CELL_H), Layout::top_down(Align::Center), |ui| {
        ui.set_min_size(vec2(76.0, DETAIL_CELL_H));
        ui.add_space(14.0);
        switch(ui, setter, p, vec2(40.0, 24.0));
        ui.add_space(8.0);
        ui.label(RichText::new(label).font(body(12.0)).color(TEXT_DIM));
    });
}

/// Tooltip for the beat meter: whether the host delivers the sidechain and whether a beat arrives.
fn sidechain_tip(peak: f32) -> String {
    const FIX: &str = "Im FL-Plugin-Fenster (Zahnrad oben links) › Processing: „Process inactive inputs and outputs“ einschalten.";
    match nice_plug::VST3_SIDECHAIN_PROBE.load(Ordering::Relaxed) {
        nice_plug::SIDECHAIN_UNKNOWN => "Beat am Sidechain-Eingang".to_string(),
        nice_plug::SIDECHAIN_NOT_PASSED => format!("FL gibt den Sidechain-Eingang gerade nicht an VoxChain weiter. {FIX}"),
        0 => format!("FL meldet den Sidechain-Eingang, schickt aber kein Audio. {FIX}"),
        _ if peak > 0.001 => format!("Sidechain verbunden, der Beat kommt an ({:.0} dB).", nice_plug::util::gain_to_db(peak)).replace('-', "−"),
        _ => "Sidechain verbunden, aber still. Beat-Spur anwählen, unten an der Vocal-Spur den Pfeil rechtsklicken › „Sidechain to this track“, dann unter Processing bei „Beat (Sidechain)“ die Nummer wählen.".to_string(),
    }
}

/// "Knot Me · Lucy Bedroque Style" -> ("Knot Me", Some("Lucy Bedroque")).
fn split_name(name: &str) -> (String, Option<String>) {
    match name.split_once(" · ") {
        Some((t, s)) => {
            let s = s.trim();
            let s = s.strip_suffix(" Style").unwrap_or(s);
            (t.trim().to_string(), Some(s.to_string()))
        }
        None => (name.trim().to_string(), None),
    }
}

fn text_width(painter: &egui::Painter, text: &str, font: &egui::FontId) -> f32 {
    painter.layout_no_wrap(text.to_string(), font.clone(), Color32::PLACEHOLDER).size().x
}

/// `text`, cut with "…" so it fits into `max_w`.
fn fit_text(painter: &egui::Painter, text: &str, font: egui::FontId, max_w: f32) -> String {
    if text_width(painter, text, &font) <= max_w {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut n = chars.len();
    while n > 1 {
        n -= 1;
        let t: String = chars[..n].iter().collect::<String>().trim_end().to_string() + "…";
        if text_width(painter, &t, &font) <= max_w {
            return t;
        }
    }
    "…".into()
}

/// Font size between `min` and `max` at which `text` fits into `max_w`.
fn fit_size(painter: &egui::Painter, text: &str, font: egui::FontId, max_w: f32, max: f32, min: f32) -> f32 {
    let w = text_width(painter, text, &egui::FontId::new(max, font.family.clone()));
    if w <= max_w {
        max
    } else {
        (max * max_w / w).floor().max(min)
    }
}

/// `font`, made smaller (down to 9 px) until `text` fits into `max_w`.
fn fit_font(painter: &egui::Painter, text: &str, font: egui::FontId, max_w: f32) -> egui::FontId {
    let size = fit_size(painter, text, font.clone(), max_w, font.size, 9.0);
    egui::FontId::new(size, font.family)
}

/// Key and scale for the Tune module's display.
fn tune_tag(key: Key, scale: Scale) -> String {
    let s = match scale {
        Scale::Chromatic => return "Chromatisch".into(),
        Scale::Major => "Dur",
        Scale::Minor => "Moll",
        Scale::HarmonicMinor => "harm. Moll",
        Scale::MajorPentatonic => "Dur pent.",
        Scale::MinorPentatonic => "Moll pent.",
    };
    format!("{} {s}", NOTE_NAMES[key.index()])
}

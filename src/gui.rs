//! The plugin window in the "Clear Grape" look: header with the preset LCD, the AI prompt
//! line, one row of thirteen identical modules in signal order (each with its three main
//! knobs; a click on the name opens all settings), and meters, spectrum and analysis at the
//! bottom. Everything explanatory lives in the help window.

use crate::ai::{build_app_prompt, names_match, parse_pasted, AiJob, AiMode, AiRequest, AiStatus, Config, MicProfile, VoiceProfile, BEAT_FIT_PROMPT, MODELS};
use crate::dsp::analyzer::{note_name, AnalysisResult, NOTE_NAMES};
use crate::host::{scan, SlotJob, SlotPos, SlotView, NUM_SLOTS};
use crate::check::{self, Tip};
use crate::mic::{self, MicCurve};
use crate::model::{ranges, ChainSpec, ExternalStep, FxType, Key, SatType, Scale, Settings, Slot, TuneS};
use crate::params::{AbSide, HistoryItem, VoxParams};
use crate::spectrum::SpectrumView;
use crate::theme::{self, *};
use crate::user_presets::{self, UserPreset};
use crate::{plugins, presets, Shared, ANALYSIS_NONE, ANALYSIS_START, ANALYSIS_STOP};
use egui::{pos2, vec2, Align, Align2, Color32, Layout, Rect, RichText, Sense, Stroke, Ui, UiBuilder};
use nice_plug::context::gui::{GuiContext, ParamSetter};
use nice_plug::prelude::{BoolParam, Enum, EnumParam, FloatParam, Param};
use nice_plug_egui::{create_egui_editor, EguiEditor, EguiEditorState, EguiNiceSettings, KeyCapture, NiceEguiApp, RepaintNotifier};
use parking_lot::Mutex;
use std::cell::Cell;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const WIDTH: f64 = 1120.0;
pub const HEIGHT: f64 = 720.0;

/// Quick refinements: (chip text, what is sent to the AI).
const CHIPS: &[(&str, &str)] = &[
    ("Mehr Hall", "mehr Hall"),
    ("Trockener", "trockener"),
    ("Mehr Tune", "mehr Autotune"),
    ("Weniger Zischen", "weniger Zischen"),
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
            "Mit kurzen Sätzen oder den Chips nachschärfen („mehr Hall“). Der Pfeil neben A/B nimmt den letzten Preset-/KI-Wechsel zurück, Rechtsklick holt ihn wieder.",
        ],
    ),
    (
        "Bedienung",
        &[
            "Jedes Modul zeigt seine drei wichtigsten Regler. Ein Klick auf den Modulnamen öffnet alle Einstellungen.",
            "Knöpfe: ziehen zum Drehen, Shift = fein, Doppelklick = Standardwert, Mausrad geht auch. Der Wert erscheint, solange du den Knopf berührst.",
            "Knöpfe mit Stufen (Sättigung „Modus“, Delay „Time“) schalten per Klick oder Mausrad weiter. Esc schließt das oberste Fenster.",
            "Die orange LED unten im Modul schaltet es an und aus.",
            "Gelber Punkt unter „In“: Die Stimme kommt zu leise oder zu laut an. Ein Klick stellt den Input auf ca. −18 dBFS.",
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
            "API: „Chain bauen“ läuft direkt aus dem Plugin und braucht einen API-Key (⚙). Die API wird getrennt vom Abo abgerechnet, meist ein paar Cent pro Chain. Max-, Ultra- und Team-Pläne enthalten monatliche API-Credits (in der Claude Console mit dem Abo verknüpfen).",
            "Der API-Key liegt nur lokal auf deinem PC, nicht im FL-Projekt.",
        ],
    ),
    (
        "Analyse & Beat",
        &[
            "„Analysieren“ drücken und den Song in FL abspielen (bis 30 s).",
            "Das Display darunter zeigt Tonart, Pegel der Stimme und wie weit sie über dem Beat liegt. Ein Klick auf eine Zeile wendet sie an: Tonart › Tune (mit Skala und Stimmton), Stimme › Auto-Gain auf −18 dBFS, Über Beat › Stimme ca. 4 dB über den Beat.",
            "„An den Beat anpassen“: Die KI stimmt Pegel, Präsenz, Tonart und Raum auf den Song ab.",
            "Stimmprofil: ⚙ › Stimmprofil › „Aus Analyse speichern“. Die KI kennt deine Stimme dann auch in neuen Projekten.",
            "Spektrum: die dunkle Linie ist deine Stimme nach VoxChain, die Fläche der Beat. Die große Zahl zeigt, wie weit die Stimme bei 1–4 kHz über dem Beat liegt.",
        ],
    ),
    (
        "Mikro-Profil",
        &[
            "Gleicht dein Mikro und deinen Raum aus, bevor die Chain anfängt: Lautstärke, EQ und ein sanftes Gate. So bekommt jedes Preset eine ausgeglichene Stimme.",
            "Einmessen: „Analysieren“, 20 Sekunden trockene Vocals abspielen, unten links „Mikro“ anklicken und „Einmessen“ drücken. Der Input-Knopf geht dabei auf 0.",
            "Presets und die KI ändern daran nichts. Jedes neue VoxChain startet damit; in alten Projekten „Gespeichertes laden“. Neues Mikro oder anderer Raum: neu einmessen. Für Aufnahmen von anderen ausschalten.",
        ],
    ),
    (
        "Tipps (Stimme prüfen)",
        &[
            "Nach dem Analysieren steht neben dem Knopf, wie viele Tipps es gibt. Sie zeigen, was an deiner Aufnahme auffällt, z. B. „Mulmig um 300 Hz“, und beheben es per Klick. Ohne KI und ohne Internet.",
            "Ein Preset überschreibt diese Einstellungen (das Mikro-Profil nicht): erst das Preset wählen, dann die Tipps übernehmen.",
        ],
    ),
    (
        "Beat verbinden (Sidechain)",
        &[
            "Beat und Vocals liegen auf eigenen Mixer-Tracks, VoxChain sitzt auf dem Vocal-Track.",
            "Die Beat-Spur im Mixer anklicken, dann unten an der Vocal-Spur den kleinen Pfeil rechtsklicken und „Sidechain to this track“ wählen. Der Regler, der dort erscheint, bleibt auf 0 % – sonst läuft der Beat auch durch VoxChain. Auf den Master läuft der Beat normal weiter.",
            "In FLs Plugin-Fenster oben links aufs Zahnrad (nicht das ⚙ von VoxChain), dann Processing › Connections: bei „Beat (Sidechain)“ statt „--“ die 1 wählen.",
            "Im selben Processing-Tab „Allow smart disable“ ausschalten. Sonst pausiert FL VoxChain, solange die Vocal-Spur still ist.",
            "Play drücken: Der Beat-Balken unten links muss sich bewegen. Steht darunter „Beat?“, kommt nichts an; die Maus auf dem Balken zeigt, woran es liegt.",
        ],
    ),
    (
        "Presets",
        &[
            "Ad-libs haben eine eigene Gruppe: VoxChain auf die Ad-lib-Spur legen und dort eins davon wählen.",
            "Werks-Presets sind nach Sound benannt. Die Artist-Presets sind eigene Annäherungen, keine Original-Settings.",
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
        "REC (Einsingen)",
        &[
            "REC im Tune-Fenster: Tune hört mit ca. 14 statt 46 ms Verzögerung, so kannst du mit Autotune im Kopfhörer einsingen.",
            "Dafür arbeitet Tune einfacher (Formant wird ignoriert). Zum Mixen REC wieder ausschalten.",
        ],
    ),
    (
        "Stimmton",
        &[
            "Viele Beats sind nicht genau auf 440 Hz gestimmt (gepitchte Samples, Loops). Stimmton im Tune-Fenster verschiebt das Raster um bis zu ±50 Cent.",
            "Am einfachsten: analysieren und auf „Tonart“ klicken. Tonart, Skala und Stimmton kommen dann vom Beat.",
        ],
    ),
    (
        "Analog (EQ, Tone & Air)",
        &[
            "Der Analog-Regler im EQ und in Tone & Air gibt Anhebungen Obertöne dazu, wie ein analoger EQ: Low-Shelf klingt wärmer und ist auch auf kleinen Boxen zu hören, Präsenz bekommt Biss, Air glänzt.",
            "Klang: Röhre = warm und offen, Trafo = dichter und dreckiger. Ohne Anhebung passiert nichts.",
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
        "Stack (Oktaven & Harmonien)",
        &[
            "Legt bis zu zwei gepitchte Kopien deiner Stimme dazu: +12 = Oktave hoch, −12 = Oktave tief, +7 = Quinte. An/aus mit „Stack“ im Double-Modul, alles Weitere per Klick auf „Double“.",
            "In Tonart (mit Tune an): Die Intervalle bleiben in der Skala, so entstehen saubere Harmonien. Lautstärke 0 % schaltet eine Stimme aus.",
        ],
    ),
    (
        "Smooth (scharfe Stellen)",
        &[
            "Sucht zwischen 1,8 und 12 kHz nach Frequenzen, die schrill herausstechen, und senkt nur sie ab, solange sie da sind. An/aus mit „Smooth“ im Modul Tone & Air, Regler per Klick auf „Tone & Air“.",
            "Stärke = wie viel weg kommt, Empfindlich = ab wann. Mit „Entferntes hören“ hörst du nur, was wegkommt.",
        ],
    ),
    (
        "Auto-Level",
        &[
            "Fährt die Stimme automatisch auf gleiche Lautstärke, wie eine Hand am Fader. Die Pille unter „Input“ zeigt, wie weit gerade gefahren wird.",
            "Klick auf die Pille: Ziel, Bereich, Schnell und „Folgt Beat“ (die Stimme geht mit, wenn der Beat lauter wird). Rechtsklick: an/aus.",
        ],
    ),
    (
        "Effekte",
        &[
            "Zwölf Effekte in zwei Plätzen, FX 1 läuft in FX 2: Chorus, Flanger, Phaser, Wobble, Auto-Pan, Tremolo, Stutter, Filter-Sweep, Telefon, Robot, OTT und Tape-Stop. Klick auf „Effekt“ öffnet beide.",
            "Sie laufen im Tempo von FL. Delay und Hall hören den Effekt mit.",
            "Nur für ein Wort: den Schalter FX 1 oder FX 2 einmal klicken, dann in FL Tools › Last tweaked › Create automation clip.",
        ],
    ),
    (
        "Throw & Rückwärts (Delay, Hall)",
        &[
            "Throw: Am Ende jeder Phrase werden die Echos bzw. der Hall frei und länger, wie ein Delay-Throw von Hand. Die Throw-Länge im Delay gilt für beide.",
            "Throw jetzt (Delay-Fenster): für einzelne Wörter. Nur was gesungen wird, solange es an ist, bekommt Echos. Automatisieren: einmal klicken, dann in FL Tools › Last tweaked › Create automation clip.",
            "Delay-Modus „Rückwärts“: Die Echos laufen rückwärts, gut für Übergänge und Ad-libs.",
        ],
    ),
    (
        "Fuzz & Bitcrush (Sättigung)",
        &[
            "Fuzz = harte, kaputte Verzerrung. Bitcrush = Lo-Fi, digitaler Dreck.",
            "Bits und Rate wirken nur bei Bitcrush. Ton rundet die Höhen danach ab (ganz rechts = aus).",
        ],
    ),
    (
        "De-Breath (Gate)",
        &["Im Gate-Fenster: macht Atmer zwischen den Phrasen leiser, ohne sie ganz wegzuschneiden. 6–12 dB klingen natürlich, 0 = aus."],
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
            "Tune braucht ca. 46 ms Vorlauf, mit REC nur ca. 14 ms. FL gleicht das beim Abspielen aus.",
            "Beim Einsingen REC einschalten (oder Tune aus), sonst hörst du dich verzögert. Zum Mixen REC wieder aus.",
        ],
    ),
];

/// The modules, in signal order.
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
    Fx,
    Delay,
    Hall,
    Limiter,
}

impl Module {
    const ALL: [Module; 13] = [
        Module::Gate,
        Module::Tune,
        Module::Eq,
        Module::DeEss,
        Module::Fet,
        Module::Opto,
        Module::Sat,
        Module::Tone,
        Module::Double,
        Module::Fx,
        Module::Delay,
        Module::Hall,
        Module::Limiter,
    ];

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
            Module::Fx => "Effekt",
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
            Module::Fx => "Effekte",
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
            Module::Fx => &p.fx1_on,
            Module::Delay => &p.dly_on,
            Module::Hall => &p.rev_on,
            Module::Limiter => &p.lim_on,
        }
    }
}

/// The windows over the module row and the bottom bar. One at a time, they share their place.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Panel {
    /// all settings of a module
    Module(Module),
    /// the Auto-Level settings
    Level,
    /// the mic profile
    Mic,
    /// tips from the last analysis
    Tips,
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
    let geom = Arc::new(WindowGeom::default());
    let app = VoxGui::new(params, shared, job, geom.clone());
    // the audio thread asks for a repaint whenever a meter moves; 30 frames a second are plenty
    let settings = EguiNiceSettings::new().with_tile("VoxChain AI").with_repaint_poll_interval(Duration::from_millis(33));
    let inner = create_egui_editor(state.clone(), repaint, settings, app)?;
    Some(VoxEditor { inner, state, geom })
}

/// The window's real size, kept by the GUI for the size the editor reports to the host.
#[derive(Default)]
pub struct WindowGeom {
    /// physical size of the open window
    physical: Mutex<Option<(u32, u32)>>,
    /// system (DPI) scale factor without the UI zoom, from the last time the window was open
    system_scale: Mutex<Option<f64>>,
}

impl WindowGeom {
    fn store(&self, physical: (u32, u32), system_scale: Option<f64>) {
        if physical.0 > 0 && physical.1 > 0 {
            *self.physical.lock() = Some(physical);
        }
        if let Some(s) = system_scale.filter(|s| s.is_finite() && *s > 0.0) {
            *self.system_scale.lock() = Some(s);
        }
    }
}

/// The egui editor, but reporting the window's real size to the host.
///
/// egui-baseview passes system scale × zoom as the scale factor after a resize and
/// nice-plug-egui keeps the unzoomed size, so a size computed from those (with the zoom applied
/// on top) was too big by the zoom: every getSize/onSize round trip of the host and every reopen
/// grew the window by the zoom (1456 → 1893 → 2460 px at 130 %).
pub struct VoxEditor {
    inner: EguiEditor<VoxGui>,
    state: Arc<EguiEditorState>,
    geom: Arc<WindowGeom>,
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
        use nice_plug::editor::dpi::{LogicalSize, NativeSize, PhysicalSize, Size};
        let scale = self.geom.system_scale.lock().unwrap_or(1.0);
        // open: exactly the window as it is
        if self.state.is_open() {
            if let Some((w, h)) = *self.geom.physical.lock() {
                return NativeSize::from_size(Size::Physical(PhysicalSize::new(w, h)), scale);
            }
        }
        // closed: what egui-baseview will create (logical size × zoom × system scale)
        let z = self.state.user_scale_factor() as f64;
        let l = self.state.logical_size();
        if l.width <= 0.0 || l.height <= 0.0 {
            // no stored size (nice-plug-egui keeps it unchecked, 0x0 is possible): the last real
            // window, or the default size; never 0x0
            if let Some((w, h)) = *self.geom.physical.lock() {
                return NativeSize::from_size(Size::Physical(PhysicalSize::new(w, h)), scale);
            }
            let z = if z.is_finite() && z > 0.0 { z } else { 1.0 };
            return NativeSize::from_size(Size::Logical(LogicalSize::new(WIDTH * z, HEIGHT * z)), scale);
        }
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
    Warn,
    Err,
}

impl StatusKind {
    fn color(self) -> Color32 {
        match self {
            StatusKind::Ok => GOOD,
            StatusKind::Warn => WARN,
            StatusKind::Err => BAD,
            StatusKind::Info => TEXT_DIM,
        }
    }
}

/// A message in the status line. Ok and Info fade out after a while, warnings and errors stay
/// until the next action. A click opens the whole message.
struct Status {
    /// short (it has to fit next to the chips)
    text: String,
    /// the whole story, if there is more than `text`
    detail: Option<String>,
    kind: StatusKind,
    at: Instant,
}

/// Seconds an Ok/Info message stays before it fades out (over one more second).
const STATUS_FADE_S: f32 = 8.0;

/// A chain state for undo and redo.
#[derive(Clone)]
struct Snap {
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
struct Applied {
    target: Settings,
    before: Settings,
    /// process() count at the time
    tick: u32,
    /// the parameters once they took the change
    settled: Cell<Option<Settings>>,
    /// reference for the "modified" mark when it isn't `settled` (a restored undo step or A/B side)
    base: Option<Settings>,
}

/// Live input level for the traffic light under the input meter. Only peaks are metered, so the
/// level is estimated from the peak envelope of active passages (a voice peaks about
/// `VOICE_CREST_DB` above its RMS there).
#[derive(Default)]
struct LevelWatch {
    env_db: Option<f32>,
    /// seconds of active signal seen
    active_s: f32,
    /// seconds the estimate has been outside the good range
    outside_s: f32,
    /// input gain at the last update (the meter sits after it)
    gain_db: Option<f32>,
    last: Option<Instant>,
}

const VOICE_CREST_DB: f32 = 7.0;
/// Good active vocal level (dBFS RMS) and the target of a click on the light.
const LEVEL_RANGE: (f32, f32) = (-26.0, -10.0);
const LEVEL_TARGET: f32 = -18.0;

impl LevelWatch {
    fn update(&mut self, peak: f32, gain_db: f32) {
        let now = Instant::now();
        let dt = self.last.map(|l| (now - l).as_secs_f32()).unwrap_or(0.0).min(0.25);
        self.last = Some(now);
        // the meter sits after the input gain: follow knob changes right away
        if let (Some(g), Some(e)) = (self.gain_db, self.env_db.as_mut()) {
            *e += gain_db - g;
        }
        self.gain_db = Some(gain_db);
        let db = 20.0 * peak.max(1e-9).log10();
        let active = db > -55.0;
        if active {
            let k = 1.0 - (-dt / 2.0).exp();
            self.env_db = Some(match self.env_db {
                Some(e) => e + (db - e) * k,
                None => db,
            });
            self.active_s += dt;
        }
        match self.rms() {
            Some(r) if r < LEVEL_RANGE.0 || r > LEVEL_RANGE.1 => {
                if active {
                    self.outside_s += dt;
                }
            }
            _ => self.outside_s = 0.0,
        }
    }

    /// Estimated active RMS (dBFS), once a few seconds of signal came by.
    fn rms(&self) -> Option<f32> {
        self.env_db.filter(|_| self.active_s >= 3.0).map(|e| e - VOICE_CREST_DB)
    }

    /// The estimate while it has been out of range for a few seconds.
    fn warning(&self) -> Option<f32> {
        self.rms().filter(|_| self.outside_s >= 3.0)
    }
}

pub struct VoxGui {
    params: Arc<VoxParams>,
    shared: Arc<Shared>,
    job: AiJob,
    gui_ctx: Option<GuiContext>,
    config: Config,
    prompt: String,
    status: Option<Status>,
    /// the status message is open in its own window
    status_open: bool,
    ai_reply: Option<String>,
    undo: Vec<Snap>,
    redo: Vec<Snap>,
    applied: Option<Applied>,
    /// reference for the "modified" mark of the other A/B side
    ab_other_base: Option<Settings>,
    /// web pages the AI used for the other A/B side
    ab_other_sources: Vec<(String, String)>,
    geom: Arc<WindowGeom>,
    /// last process() count seen and when it changed (the host may stop calling process)
    tick_seen: (u32, Instant),
    show_settings: bool,
    /// feedback inside the settings window
    settings_note: Option<(String, StatusKind)>,
    key_input: String,
    presets: Vec<presets::Group>,
    clipboard: Option<copypasta::ClipboardContext>,
    last_prompt: String,
    analysis_started: Option<Instant>,
    show_help: bool,
    /// help section to open (and scroll to) with the next frame
    help_section: Option<usize>,
    show_plugins: bool,
    plugins_text: String,
    plugins_note: Option<String>,
    /// the plugin list was edited and is not saved yet (saved on leaving the field or closing)
    plugins_dirty: bool,
    plugins_count: usize,
    /// "Leeren" was clicked once (the second click clears)
    clear_armed: bool,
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
    panel: Option<Panel>,
    /// since when the beat input has been silent while FL plays
    beat_silent_since: Option<Instant>,
    level: LevelWatch,
}

/// "Preset speichern" dialog state.
struct SaveDialog {
    name: String,
    with_slots: bool,
    /// whether a preset of that name exists (name, answer), so the disk is asked once per name
    exists: Option<(String, bool)>,
    /// just opened: the name gets the keyboard, all of it selected
    fresh: bool,
}

/// A change of the configuration, applied on top of the file's current content.
type CfgEdit = Box<dyn FnOnce(&mut Config)>;

impl VoxGui {
    pub fn new(params: Arc<VoxParams>, shared: Arc<Shared>, job: AiJob, geom: Arc<WindowGeom>) -> Self {
        // screenshot/demo helper: VOXCHAIN_DEMO=1 fills in an example analysis
        if std::env::var("VOXCHAIN_DEMO").is_ok() {
            use crate::dsp::mix::{BeatResult, FitResult};
            let mut a = AnalysisResult {
                active_seconds: 24.0,
                active_rms_db: -21.3,
                loud_db: -15.2,
                peak_db: -5.8,
                noise_floor_db: -49.0,
                bands_db: vec![-6.0, -1.0, -7.0, -14.0, -20.0, -29.0],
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
        let mut gui = Self {
            params,
            shared,
            job,
            gui_ctx: None,
            config: Config::load(),
            prompt: String::new(),
            status: None,
            status_open: false,
            ai_reply: None,
            undo: Vec::new(),
            redo: Vec::new(),
            applied: None,
            ab_other_base: None,
            ab_other_sources: Vec::new(),
            geom,
            tick_seen: (0, Instant::now()),
            show_settings: false,
            settings_note: None,
            key_input: String::new(),
            presets: presets::groups(),
            clipboard: None,
            last_prompt: String::new(),
            analysis_started: None,
            show_help: false,
            help_section: None,
            show_plugins: false,
            plugins_text: String::new(),
            plugins_note: None,
            plugins_dirty: false,
            plugins_count: 0,
            clear_armed: false,
            vst3_list: None,
            vst3_search: String::new(),
            perf: FramePerf::default(),
            user_presets: user_presets::list(),
            delete_armed: None,
            save_dialog: None,
            spectrum: SpectrumView::default(),
            show_info: false,
            info_new: false,
            panel: None,
            beat_silent_since: None,
            level: LevelWatch::default(),
        };
        gui.take_load_warning();
        gui
    }

    /// A settings file that could not be read is reported once (it was set aside).
    fn take_load_warning(&mut self) {
        if let Some(w) = self.config.load_warning.take() {
            self.set_status(w, StatusKind::Warn);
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
        let settings = self.live_settings();
        let mic_now = self.params.mic();
        let (analysis, history, current) = {
            let ai = self.params.ai.read();
            (
                ai.analysis.as_ref().map(|a| mic::as_if(a, &mic_now)),
                ai.history.iter().map(|h| (h.prompt.clone(), h.chain_name.clone())).collect(),
                ChainSpec {
                    name: ai.chain_name.clone(),
                    explanation: ai.explanation.clone(),
                    external_plugins: ai.external.clone(),
                    settings,
                },
            )
        };
        AiRequest {
            prompt,
            current,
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

    /// Subscription mode, step 1: copy a complete prompt for the Claude app.
    fn copy_app_prompt(&mut self, prompt: String) {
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
    fn paste_chain(&mut self, setter: &ParamSetter) {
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

    fn set_status(&mut self, text: impl Into<String>, kind: StatusKind) {
        self.status = Some(Status { text: text.into(), detail: None, kind, at: Instant::now() });
        // an opened message was the old one
        self.status_open = false;
    }

    /// A short status line with the whole explanation behind a click.
    fn set_status_more(&mut self, text: impl Into<String>, detail: impl Into<String>, kind: StatusKind) {
        self.set_status(text, kind);
        if let Some(s) = self.status.as_mut() {
            s.detail = Some(detail.into());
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

    /// Writes config changes on top of the file's current content, so two VoxChain instances
    /// don't overwrite each other's key, profile or plugin list with an old copy.
    fn save_config(&mut self, edits: Vec<CfgEdit>) -> Result<(), String> {
        let mut c = Config::load();
        for e in edits {
            e(&mut c);
        }
        let r = c.save();
        self.config = c;
        r
    }

    /// Saves the "Meine Plugins" text.
    fn save_plugin_list(&mut self) {
        let list = plugins::parse_lines(&self.plugins_text);
        self.plugins_count = list.len();
        self.plugins_dirty = false;
        if let Err(e) = self.save_config(vec![Box::new(move |c: &mut Config| c.my_plugins = list)]) {
            self.plugins_note = Some(format!("Nicht gespeichert: {e}"));
        }
    }

    /// Help, settings, plugin list and the save dialog sit in the middle: one at a time.
    fn close_center_windows(&mut self) {
        self.show_help = false;
        self.show_settings = false;
        // an edited plugin list is saved after the windows are drawn
        self.show_plugins = false;
        self.clear_armed = false;
        self.save_dialog = None;
    }

    /// One of VoxChain's own windows is open.
    fn window_open(&self) -> bool {
        self.status_open || self.show_help || self.show_settings || self.show_plugins || self.save_dialog.is_some() || self.panel.is_some() || self.show_info
    }

    /// Esc: closes the message, else a window in the middle, else the panel, else the chain info.
    fn close_top_window(&mut self) {
        if self.status_open {
            self.status_open = false;
        } else if self.show_help || self.show_settings || self.show_plugins || self.save_dialog.is_some() {
            self.close_center_windows();
        } else if self.panel.is_some() {
            self.panel = None;
        } else {
            self.show_info = false;
        }
    }

    fn open_settings(&mut self) {
        self.close_center_windows();
        // another VoxChain may have changed the settings file meanwhile
        self.config = Config::load();
        self.settings_note = None;
        self.show_settings = true;
    }

    fn open_help(&mut self, section: Option<usize>) {
        self.close_center_windows();
        self.show_help = true;
        self.help_section = section;
    }

    /// Stops the request to Claude (its connection is closed). A result that still arrives lands in
    /// the old job, which nothing reads any more, so it can't overwrite later changes.
    fn cancel_job(&mut self) {
        self.job.abort();
        self.set_status("Abgebrochen", StatusKind::Info);
    }

    /// Whether the host is running the plugin (FL stops calling it on a disabled or bypassed
    /// track, and with "smart disable").
    fn audio_alive(&self) -> bool {
        self.tick_seen.1.elapsed() < Duration::from_millis(500)
    }

    fn current_name(&self) -> String {
        self.params.ai.read().chain_name.clone()
    }

    /// The current state, for undo/redo and A/B.
    fn snap(&self) -> Snap {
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
    fn apply_settings(&mut self, setter: &ParamSetter, s: &Settings) {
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
    fn live_settings(&self) -> Settings {
        match &self.applied {
            Some(a) if self.settled().is_none() => a.target,
            _ => self.params.settings(),
        }
    }

    /// What the current state was loaded as, once the parameters took it.
    fn baseline(&self) -> Option<Settings> {
        let s = self.settled()?;
        Some(self.applied.as_ref().and_then(|a| a.base).unwrap_or(s))
    }

    /// Settings differ from the last loaded preset or chain ("*" on the preset display).
    fn modified(&self) -> bool {
        self.baseline().is_some_and(|b| !same_sound(&b, &self.params.settings()))
    }

    fn push_undo(&mut self, s: Snap) {
        // nothing changed since the last step
        if self.undo.last().is_some_and(|t| t.name == s.name && same_sound(&t.settings, &s.settings)) {
            return;
        }
        self.undo.push(s);
        if self.undo.len() > 40 {
            self.undo.remove(0);
        }
    }

    fn apply_spec(&mut self, setter: &ParamSetter, spec: &ChainSpec, prompt: Option<&str>) {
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

    fn undo(&mut self, setter: &ParamSetter) {
        if let Some(prev) = self.undo.pop() {
            let cur = self.snap();
            self.restore(setter, &prev);
            self.redo.push(cur);
            self.set_status(undo_text(&prev.name), StatusKind::Info);
        }
    }

    fn redo(&mut self, setter: &ParamSetter) {
        if let Some(next) = self.redo.pop() {
            let cur = self.snap();
            self.restore(setter, &next);
            self.push_undo(cur);
            self.set_status(redo_text(&next.name), StatusKind::Info);
        }
    }

    /// Tooltip of the undo key.
    fn undo_tip(&self) -> String {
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
    fn ab_switch(&mut self, setter: &ParamSetter) {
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

    fn ab_copy_to_other(&mut self) {
        let cur = self.ab_current();
        self.ab_other_base = self.baseline();
        let mut ai = self.params.ai.write();
        ai.ab_other = Some(cur);
        self.ab_other_sources = ai.sources.clone();
        let (from, to) = if ai.ab_b { ("B", "A") } else { ("A", "B") };
        drop(ai);
        self.set_status(format!("{from} nach {to} kopiert"), StatusKind::Info);
    }

    fn load_user_preset(&mut self, setter: &ParamSetter, up: &UserPreset) {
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
        let spec = ChainSpec { name: name.to_string(), explanation, external_plugins: external, settings: self.live_settings() };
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
    fn preset_saved(&mut self, name: String) {
        self.params.ai.write().chain_name = name;
        // the saved state is the new reference for the "modified" mark
        if self.applied.is_none() || self.settled().is_some() {
            let p = self.params.settings();
            self.applied = Some(Applied { target: p, before: p, tick: 0, settled: Cell::new(Some(p)), base: None });
        }
        self.user_presets = user_presets::list();
    }

    fn generate(&mut self, prompt: String) {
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

    fn poll_analysis(&mut self) {
        // the audio thread hands over plain data; the allocating result is built here
        let res = self.shared.analysis_result.lock().take().map(|s| s.to_result());
        if let Some(mut r) = res {
            r.mic = self.params.mic();
            self.analysis_started = None;
            match (r.vocal_present, r.beat.is_some()) {
                (false, false) => {
                    self.set_status("Nichts erkannt – Play drücken, während Vocals laufen.", StatusKind::Err);
                }
                (true, false) if r.sidechain_corr > 0.998 => {
                    self.set_status_more(
                        format!("✔ Vocals analysiert ({:.0} s), ohne Beat", r.active_seconds),
                        format!("Vocals analysiert ({:.0} s). Am Sidechain hängt kein Beat, dort kommt nur deine Stimme an. Für Tipps und Mikro-Profil reicht das. Mit Beat: Hilfe › „Beat verbinden“.", r.active_seconds),
                        StatusKind::Ok,
                    );
                    self.params.ai.write().analysis = Some(r);
                }
                (true, false) => {
                    self.set_status_more(
                        format!("Vocals analysiert ({:.0} s), aber kein Beat", r.active_seconds),
                        format!(
                            "Vocals analysiert ({:.0} s). Am Sidechain kam kein Beat an. Die Maus auf dem Beat-Balken zeigt, woran es liegt; Anleitung: Hilfe › „Beat verbinden“.",
                            r.active_seconds
                        ),
                        StatusKind::Warn,
                    );
                    self.params.ai.write().analysis = Some(r);
                }
                (false, true) => {
                    self.set_status("✔ Beat analysiert (ohne Gesang)", StatusKind::Ok);
                    self.params.ai.write().analysis = Some(r);
                }
                (true, true) if r.beat_in_vocal() => {
                    // a dry vocal and a beat are nearly independent; this much in common means a
                    // routing mistake, and the vocal numbers then describe the mix
                    self.set_status_more(
                        "Beat läuft auch über die Vocal-Spur",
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

/// "Zurück zu „Knot Me“" (undo).
fn undo_text(name: &str) -> String {
    if name.trim().is_empty() {
        "Zurück zum vorigen Stand".to_string()
    } else {
        format!("Zurück zu „{}“", name.trim())
    }
}

/// "Wiederholen: „Knot Me“" (redo).
fn redo_text(name: &str) -> String {
    if name.trim().is_empty() {
        "Wiederholen".to_string()
    } else {
        format!("Wiederholen: „{}“", name.trim())
    }
}

/// "+3,5" / "−3,5" (dB values in German).
fn db_text(v: f32) -> String {
    de_decimal(&format!("{v:+.1}")).replace('-', "−")
}

/// "1 Plugin" / "3 Plugins".
fn plugin_count(n: usize) -> String {
    if n == 1 {
        "1 Plugin".to_string()
    } else {
        format!("{n} Plugins")
    }
}

fn key_label(root: usize, minor: bool) -> String {
    format!("{}-{}", NOTE_NAMES[root % 12], if minor { "Moll" } else { "Dur" })
}

/// "A-Moll", "C-Dur", "A harm. Moll": the same name as on the Tune module.
fn key_text(root: usize, scale: Scale) -> String {
    tune_tag(Key::from_index(root % 12), scale)
}

/// Root to set in Tune so that the voice lands in `beat` after Pitch.
fn sung_root(beat: usize, pitch: i32) -> usize {
    (beat as i32 - pitch).rem_euclid(12) as usize
}

/// A factory preset on the user's song: the input gain (it belongs to the mic) stays, and so do
/// key, scale and tuning reference once a scale is set (moved along if the preset pitches
/// differently).
fn keep_song(preset: &Settings, now: &Settings, own_key: bool) -> Settings {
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

/// ", Stimmton −28 ct" for the analysis key (nothing without a beat tuning).
fn tuning_note(cents: Option<f32>) -> String {
    cents.map(|c| format!(", Stimmton {}", cents_text(c).replace('-', "−"))).unwrap_or_default()
}

// ---------------------------------------------------------------------------------------------
// App
// ---------------------------------------------------------------------------------------------

impl NiceEguiApp for VoxGui {
    fn build(
        &mut self,
        egui_ctx: egui::Context,
        nice_gui_ctx: GuiContext,
        frame: &mut nice_plug_egui::Frame,
    ) -> Result<(), nice_plug_egui::baseview::HandlerError> {
        self.gui_ctx = Some(nice_gui_ctx);
        theme::apply_visuals(&egui_ctx);
        theme::install_fonts(&egui_ctx);
        // the UI size is set in the settings only (Ctrl +/- would also resize the host window)
        egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
        // baseview already knows the real (DPI-scaled) size here, before the first frame
        let ws = frame.baseview_window().size();
        self.geom.store((ws.physical.width, ws.physical.height), Some(ws.scale_factor));
        // another VoxChain may have changed the settings file while this window was closed
        self.config = Config::load();
        self.take_load_warning();
        Ok(())
    }

    fn resized(&mut self, size: nice_plug_egui::baseview::WindowSize) {
        // the scale factor here includes the zoom; the system scale comes with the next frame
        self.geom.store((size.physical.width, size.physical.height), None);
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
        let ctx = ui.ctx().clone();
        tame_focus(&ctx, frame.baseview_window().has_focus());
        let ws = frame.baseview_window().size();
        self.geom.store((ws.physical.width, ws.physical.height), Some(ws.scale_factor));
        let ticks = self.shared.process_ticks.load(Ordering::Relaxed);
        if ticks != self.tick_seen.0 {
            self.tick_seen = (ticks, Instant::now());
        }

        // an open menu closes itself with Esc, the topmost window comes after it. While a knob is
        // dragged Esc only ends the drag (closing its window would leave FL waiting for the end)
        if ctx.input(|i| i.key_pressed(egui::Key::Escape) && !i.pointer.any_down()) && !egui::Popup::is_any_open(&ctx) {
            self.close_top_window();
        }

        let setter = gui_ctx.param_setter();
        self.poll_slots();
        self.poll_job(&setter);
        self.poll_analysis();
        // timers and progress only: meters and progress bring their own repaints from the audio
        // thread (an immediate repaint request here redrew ~66 times a second on FL's UI thread)
        if self.job.is_running() || self.analysis_busy() {
            ctx.request_repaint_after(Duration::from_millis(if self.audio_alive() { 100 } else { 250 }));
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

        match self.panel {
            Some(Panel::Module(m)) => self.detail_window(&ctx, &setter, m),
            Some(Panel::Level) => self.level_window(&ctx, &setter),
            Some(Panel::Mic) => self.mic_window(&ctx, &setter),
            Some(Panel::Tips) => self.tips_window(&ctx, &setter),
            None => {}
        }
        if self.panel != Some(Panel::Module(Module::Tone)) {
            // listening to Smooth ends with its window, however it was closed
            self.shared.sm_listen.store(false, Ordering::Relaxed);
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
        if self.status_open {
            self.status_window(&ctx);
        }
        // an edited plugin list is saved when its window closes, however it was closed
        if !self.show_plugins && self.plugins_dirty {
            self.save_plugin_list();
        }

        // let FL Studio keep its shortcuts (Space!) unless the user is typing in a text field
        frame.set_key_capture(if ctx.text_edit_focused() {
            KeyCapture::CaptureAll
        } else if self.window_open() || egui::Popup::is_any_open(&ctx) {
            // Esc closes the window or menu; in FL it would close the whole plugin window
            KeyCapture::CaptureKeys("Escape".parse().into_iter().collect())
        } else {
            KeyCapture::IgnoreAll
        });
    }

    /// An analysis is running or about to start.
    fn analysis_busy(&self) -> bool {
        self.shared.analysis_running.load(Ordering::Relaxed)
            || self.shared.analysis_cmd.load(Ordering::Relaxed) == ANALYSIS_START
            || self.analysis_started.is_some_and(|t| t.elapsed().as_millis() < 300)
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

        // while Claude works, a preset or A/B switch would be overwritten by its answer
        let busy = self.job.is_running();
        let lcd_r = Rect::from_min_size(pos2(logo.right() + 18.0, r.center().y - 21.0), vec2(300.0, 42.0));
        let resp = ui.interact(lcd_r, ui.scope_id().with("preset_lcd"), if busy { Sense::hover() } else { Sense::click() });
        let resp = if busy {
            resp.on_hover_text("Claude arbeitet noch…")
        } else {
            resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Preset laden oder speichern")
        };
        self.preset_lcd(&painter, lcd_r, resp.hovered() && !busy);
        if resp.clicked() {
            self.user_presets = user_presets::list();
            self.delete_armed = None;
        }
        if !busy {
            self.preset_menu(setter, &resp);
        }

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
            let undo = icon_key(ui, Icon::Undo, Btn::Secondary, vec2(38.0, 38.0), false, !self.undo.is_empty() || !self.redo.is_empty());
            let undo = undo.on_hover_ui(|ui| {
                ui.label(self.undo_tip());
            });
            if undo.clicked() {
                self.undo(setter);
            } else if undo.secondary_clicked() {
                self.redo(setter);
            }
            ui.add_space(4.0);
            let mut ab: Option<bool> = None; // Some(false) = switch, Some(true) = copy over
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let b_live = self.params.ai.read().ab_b;
                for (is_b, l) in [(false, "A"), (true, "B")] {
                    let on = b_live == is_b;
                    let resp = button_sized(ui, l, if on { Btn::Primary } else { Btn::Secondary }, on || !busy, 36.0, 38.0).on_hover_text(if on {
                        "Aktive Version"
                    } else if busy {
                        "Claude arbeitet noch…"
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
                    if self.show_settings {
                        self.show_settings = false;
                    } else {
                        self.open_settings();
                    }
                }
                if icon_key(ui, Icon::Help, Btn::Secondary, vec2(38.0, 38.0), true, true).on_hover_text("Hilfe").clicked() {
                    if self.show_help {
                        self.show_help = false;
                    } else {
                        self.open_help(None);
                    }
                }
            });
        });
    }

    /// The chain name on a green LCD (title and artist), with a dropdown arrow.
    fn preset_lcd(&self, painter: &egui::Painter, r: Rect, hover: bool) {
        lcd(painter, r, 6.0, 2.0);
        let name = self.current_name();
        let (title, sub) = split_name(&name);
        // "Knot Me *": changed since it was loaded
        let mark = if !title.is_empty() && self.modified() { " *" } else { "" };
        let max_w = r.width() - 46.0;
        let title_w = max_w - if mark.is_empty() { 0.0 } else { text_width(painter, mark, &lcd_font(22.0)) };
        let x = r.left() + 12.0;
        if title.is_empty() {
            painter.text(pos2(x, r.center().y), Align2::LEFT_CENTER, "Preset wählen", lcd_font(22.0), LCD_DIM);
        } else if let Some(sub) = sub {
            painter.text(pos2(x, r.top() + 15.0), Align2::LEFT_CENTER, fit_text(painter, &title, lcd_font(22.0), title_w) + mark, lcd_font(22.0), LCD_INK);
            painter.text(pos2(x, r.top() + 30.0), Align2::LEFT_CENTER, fit_text(painter, &sub, lcd_font(16.0), max_w), lcd_font(16.0), LCD_DIM);
        } else {
            painter.text(pos2(x, r.center().y), Align2::LEFT_CENTER, fit_text(painter, &title, lcd_font(22.0), title_w) + mark, lcd_font(22.0), LCD_INK);
        }
        draw_icon(painter, Rect::from_center_size(pos2(r.right() - 19.0, r.center().y), vec2(16.0, 16.0)), Icon::Chevron, LCD_INK, 14.0);
        if hover {
            painter.rect_stroke(r.shrink(3.0), egui::CornerRadius::same(4), Stroke::new(1.0, with_alpha(LCD_INK, 0.35)), egui::StrokeKind::Inside);
        }
    }

    /// Factory, artist and own presets in columns.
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
                ui.spacing_mut().button_padding = vec2(MENU_PAD, 3.0);
                ui.horizontal_top(|ui| {
                    let separator = |ui: &mut Ui| {
                        ui.add_space(6.0);
                        let (r, _) = ui.allocate_exact_size(vec2(1.0, 325.0), Sense::hover());
                        ui.painter().vline(r.center().x, r.y_range(), Stroke::new(1.0, with_alpha(Color32::WHITE, 0.16)));
                        ui.add_space(6.0);
                    };
                    let button_font = egui::TextStyle::Button.resolve(ui.style());
                    let sizes: Vec<usize> = self.presets.iter().map(|g| g.presets.len()).collect();
                    for column in preset_columns(&sizes) {
                        // each column as wide as its longest entry, so short artist lists stay narrow
                        let groups = &self.presets[column.clone()];
                        let painter = ui.painter();
                        let widest = groups
                            .iter()
                            .flat_map(|g| g.presets.iter().map(|p| text_width(painter, &p.label, &button_font)).chain([text_width(painter, g.title, &bold(12.0))]))
                            .fold(0.0, f32::max);
                        ui.vertical(|ui| {
                            ui.set_width((widest + 2.0 * MENU_PAD + 2.0).clamp(60.0, 230.0));
                            for (gi, g) in column.clone().zip(groups) {
                                if gi > column.start {
                                    ui.add_space(12.0);
                                }
                                menu_header(ui, g.title);
                                for (pi, p) in g.presets.iter().enumerate() {
                                    let r = ui.add(egui::Button::selectable(p.spec.name == name, p.label.as_str()).min_size(vec2(ui.available_width(), 0.0)));
                                    if r.clicked() {
                                        chosen = Some((gi, pi));
                                        ui.close();
                                    }
                                }
                            }
                        });
                        separator(ui);
                    }
                    ui.vertical(|ui| {
                        ui.set_width(200.0);
                        menu_header(ui, "Meine Presets");
                        if ui
                            .add(egui::Button::selectable(false, RichText::new("+ Aktuelle speichern…").color(CANDY_LIGHT)).min_size(vec2(ui.available_width(), 0.0)))
                            .clicked()
                        {
                            open_save = true;
                            ui.close();
                        }
                        egui::ScrollArea::vertical().id_salt("user_presets").max_height(300.0).show(ui, |ui| {
                            for (i, up) in self.user_presets.iter().enumerate() {
                                // one line that ends before the ✖
                                let plug = if up.has_slots() { " 🔌" } else { "" };
                                let max_w = ui.available_width() - MENU_PAD - 22.0 - text_width(ui.painter(), plug, &button_font);
                                let text = fit_text(ui.painter(), &up.spec.name, button_font.clone(), max_w) + plug;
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
            let mut spec = self.presets[gi].presets[pi].spec.clone();
            if (gi, pi) != (0, 0) {
                // everything but Neutral (Reset): the song's key and the mic's gain stay
                let now = self.live_settings();
                let name = self.params.ai.read().chain_name.clone();
                // a key that merely came with the loaded preset (Havana) is not the user's
                let preset_key = |t: &TuneS| (t.key, t.scale) == (now.tune.key, now.tune.scale) && t.scale != Scale::Chromatic;
                let own = !self.presets.iter().flat_map(|g| &g.presets).any(|q| q.spec.name == name && preset_key(&q.spec.settings.tune));
                spec.settings = keep_song(&spec.settings, &now, own);
            }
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
                let mode = if i == 0 { AiMode::App } else { AiMode::Api };
                let r = self.save_config(vec![Box::new(move |c: &mut Config| c.mode = mode)]);
                self.status = None;
                if let Err(e) = r {
                    self.set_status(format!("Nicht gespeichert: {e}"), StatusKind::Err);
                }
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
                        match self.clipboard_text().filter(|t| !t.trim().is_empty()) {
                            Some(t) => {
                                if !self.prompt.is_empty() && !self.prompt.ends_with(' ') {
                                    self.prompt.push(' ');
                                }
                                self.prompt.push_str(t.trim());
                            }
                            None => self.set_status(CLIPBOARD_EMPTY, StatusKind::Err),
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
            // egui paints hints in the weak text colour, whatever colour the hint itself has
            ui.visuals_mut().weak_text_color = Some(LCD_DIM);
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.prompt)
                    .id_salt("prompt")
                    .frame(egui::Frame::NONE)
                    .font(lcd_font(22.0))
                    .text_color(LCD_INK)
                    .hint_text(RichText::new("Wie soll deine Stimme klingen?").font(lcd_font(22.0)))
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
            // the prompt line keeps what the user is typing
            if self.config.mode == AiMode::App {
                self.copy_app_prompt(p.to_string());
            } else {
                self.generate(p.to_string());
            }
        }
    }

    /// Right to left: what Claude is doing (with "Abbrechen"), or the last message.
    fn status_line(&mut self, ui: &mut Ui) {
        let started = match &*self.job.status.lock() {
            AiStatus::Running { started, .. } => Some(*started),
            _ => None,
        };
        if let Some(started) = started {
            if button(ui, "Abbrechen", Btn::Chip, true, 0.0).on_hover_text("Stoppt die Anfrage an Claude").clicked() {
                self.cancel_job();
                return;
            }
            spinner(ui, 14.0, TEXT);
            ui.add(egui::Label::new(RichText::new(format!("Claude baut deine Chain… {:.0} s", started.elapsed().as_secs_f32())).font(body(13.0)).color(TEXT)).truncate());
            return;
        }
        let Some(st) = &self.status else {
            return;
        };
        // Ok and Info fade out (not while the message is open), the others stay
        let age = st.at.elapsed().as_secs_f32();
        let fades = matches!(st.kind, StatusKind::Ok | StatusKind::Info) && !self.status_open;
        let alpha = if fades { (STATUS_FADE_S + 1.0 - age).clamp(0.0, 1.0) } else { 1.0 };
        if alpha <= 0.0 {
            self.status = None;
            return;
        }
        if fades {
            let wait = if age < STATUS_FADE_S { STATUS_FADE_S - age } else { 0.05 };
            ui.ctx().request_repaint_after(Duration::from_secs_f32(wait));
        }
        let col = with_alpha(st.kind.color(), alpha);
        let resp = ui
            .add(egui::Label::new(RichText::new(st.text.as_str()).font(body(13.0)).color(col)).truncate().sense(Sense::click()))
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Ganze Meldung");
        if resp.clicked() {
            self.status_open = !self.status_open;
        }
    }

    /// The whole status message, wrapped.
    fn status_window(&mut self, ctx: &egui::Context) {
        let Some(st) = &self.status else {
            self.status_open = false;
            return;
        };
        let text = st.detail.clone().unwrap_or_else(|| st.text.clone());
        let col = st.kind.color();
        let mut open = true;
        egui::Window::new("Meldung")
            .id(egui::Id::unique("status_message"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(380.0)
            .anchor(Align2::RIGHT_TOP, vec2(-16.0, 166.0))
            .show(ctx, |ui| {
                ui.set_max_width(380.0);
                ui.add(egui::Label::new(RichText::new(text).size(13.0).color(col)).wrap());
            });
        if !open {
            self.status_open = false;
        }
    }

    // ----------------------------------------------------------------------------------- rack

    /// The thirteen modules in signal order, with the insert points for own plugins.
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
        for m in Module::ALL {
            match m {
                Module::Double => inserts(&mut items, SlotPos::Mid),
                Module::Limiter => inserts(&mut items, SlotPos::Post),
                _ => {}
            }
            items.push(RackItem::Module(m));
        }

        let inner = r.shrink(8.0);
        let gap = 5.0;
        let fixed_w = |it: &RackItem| match it {
            RackItem::Insert(_) => 20.0,
            RackItem::Plugin(_) => 28.0,
            RackItem::Module(_) => 0.0,
        };
        let fixed: f32 = items.iter().map(fixed_w).sum();
        let mw = (inner.width() - fixed - gap * (items.len() as f32 - 1.0)) / Module::ALL.len() as f32;
        // all names in the size at which the longest one fits
        let painter = ui.painter();
        let name_size = Module::ALL.iter().map(|m| fit_size(painter, m.name(), bold(13.0), mw - 6.0, 13.0, 9.0)).fold(13.0, f32::min);
        let free = slots.first_free();
        let mut action: Option<SlotAction> = None;
        let mut x = inner.left();
        for it in &items {
            let w = match it {
                RackItem::Module(_) => mw,
                other => fixed_w(other),
            };
            // edges on whole pixels; the row ends exactly at the right edge
            let cell = Rect::from_x_y_ranges(x.round()..=(x + w).round(), inner.y_range());
            match *it {
                RackItem::Insert(pos) => self.insert_point(ui, cell, pos, free, &mut action),
                RackItem::Plugin(i) => plugin_strip(ui, cell, i, &views[i], &mut action),
                RackItem::Module(m) => self.module_strip(ui, setter, cell, m, name_size),
            }
            x += w + gap;
        }
        if let Some(a) = action {
            self.slot_action(a);
        }
    }

    /// One module: name (click = all settings), optional LCD tag, three knobs, meter, power LED.
    fn module_strip(&mut self, ui: &mut Ui, setter: &ParamSetter, r: Rect, m: Module, name_size: f32) {
        let screen = ui.ctx().content_rect();
        let base = well_color(screen, r.center());
        let face = over(base, Color32::WHITE, 0.09);
        let painter = ui.painter().clone();
        plastic(&painter, r, 12.0, base);
        let p = self.params.clone();
        let on = m.on_param(&p).value();
        let open = self.panel == Some(Panel::Module(m));

        let head = Rect::from_min_size(r.min, vec2(r.width(), 48.0));
        let hr = ui
            .interact(head, ui.scope_id().with(("module", m as u8)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Alle Einstellungen");
        if hr.clicked() {
            self.toggle_panel(Panel::Module(m));
        }
        let name_col = if hr.hovered() || open {
            CANDY_LIGHT
        } else if on {
            Color32::WHITE
        } else {
            TEXT_FAINT
        };
        painter.text(pos2(r.center().x, r.top() + 18.0), Align2::CENTER_CENTER, m.name(), bold(name_size), name_col);
        if let Some(tag) = self.module_tag(m) {
            let size = fit_size(&painter, &tag, lcd_font(16.0), r.width() - 16.0, 16.0, 11.0);
            lcd_tag(&painter, pos2(r.center().x, r.top() + 38.0), &tag, size);
        }
        // Stack, Smooth and the second effect live in another module's window; their on/off sits where other modules
        // show a tag
        let extra = match m {
            Module::Double => Some((&p.stk_on, "Stack", STACK_TIP)),
            Module::Tone => Some((&p.sm_on, "Smooth", SMOOTH_TIP)),
            Module::Fx => Some((&p.fx2_on, "FX 2", FX2_TIP)),
            _ => None,
        };
        if let Some((param, label, tip)) = extra {
            let sr = Rect::from_center_size(pos2(r.center().x, r.top() + 38.0), vec2((r.width() - 6.0).min(66.0), 17.0));
            let on = param.value();
            let resp = ui
                .interact(sr, ui.scope_id().with(label), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(format!("{tip}\nKlick: an/aus · Einstellungen: Klick auf „{}“", m.name()));
            led_text_pill(&painter, sr, on, face, resp.hovered(), label);
            if resp.clicked() {
                setter.begin_set_parameter(param);
                setter.set_parameter(param, !on);
                setter.end_set_parameter(param);
            }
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
            (Module::Fx, 0) => kn!(p.fx1_type, "Art"),
            (Module::Fx, 1) => kn!(p.fx1_amount, "Stärke"),
            (Module::Fx, _) => kn!(p.fx1_mix, "Mix"),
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
        // every opening starts with an empty search
        if resp.clicked() {
            search.clear();
        }
        egui::Popup::menu(resp)
            .align(egui::RectAlign::RIGHT_START)
            .gap(8.0)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .width(320.0)
            .show(|ui| {
                if list.is_none() {
                    list = Some(scan::scan());
                }
                ui.spacing_mut().button_padding = vec2(MENU_PAD, 4.0);
                ui.label(RichText::new(format!("Plugin laden · {}", pos.label())).font(bold(14.0)));
                row(ui, 26.0, |ui| {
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
                    let mut shown = 0;
                    for (k, e) in entries.iter().enumerate() {
                        if !q.is_empty() && !e.name.to_lowercase().contains(&q) && !e.vendor.to_lowercase().contains(&q) {
                            continue;
                        }
                        shown += 1;
                        let text = if e.vendor.is_empty() { e.name.clone() } else { format!("{}  ·  {}", e.name, e.vendor) };
                        if ui.add(egui::Button::selectable(false, text).min_size(vec2(ui.available_width(), 0.0))).clicked() {
                            *action = Some(SlotAction::Load(k, pos));
                            ui.close();
                        }
                    }
                    if shown == 0 && !entries.is_empty() {
                        ui.label(RichText::new("Keine Treffer").color(TEXT_FAINT));
                    }
                });
            });
        self.vst3_search = search;
        self.vst3_list = list;
    }

    /// Everything that calls into a hosted plugin is queued and runs outside of this frame
    /// (a plugin may open a dialog and run a message loop, which would draw this GUI again).
    fn slot_action(&mut self, a: SlotAction) {
        let slots = self.params.slots.0.clone();
        match a {
            SlotAction::Load(k, pos) => {
                let entry = self.vst3_list.as_ref().and_then(|l| l.get(k)).cloned();
                if let Some(e) = entry {
                    self.set_status(format!("{} wird geladen …", e.name), StatusKind::Info);
                    slots.post(SlotJob::Load { path: e.path, class_name: e.class_name, pos, label: e.name });
                }
            }
            SlotAction::Remove(i) => slots.post(SlotJob::Unload(i)),
            SlotAction::Pos(i, pos) => slots.set_pos(i, pos),
            SlotAction::Bypass(i, b) => slots.set_bypass(i, b),
            SlotAction::Editor(i) => slots.post(SlotJob::OpenEditor(i)),
        }
    }

    /// Start of every frame: queued slot jobs (outside Windows, where the host's message loop
    /// runs them) and their results for the status line.
    fn poll_slots(&mut self) {
        let slots = self.params.slots.0.clone();
        #[cfg(not(windows))]
        slots.run_deferred();
        for n in slots.take_notices() {
            self.set_status(n.text, if n.ok { StatusKind::Ok } else { StatusKind::Err });
            if let Some(name) = n.saved_preset {
                self.preset_saved(name);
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

    /// Input and output gain, peak meters for input, output and the beat. Under the meters: the
    /// level light (input) and the beat check.
    fn io_panel(&mut self, ui: &mut Ui, setter: &ParamSetter, r: Rect) {
        let base = shell_at(ui.ctx().content_rect(), r.center());
        let painter = ui.painter().clone();
        plastic(&painter, r, 14.0, base);
        let p = self.params.clone();
        for (k, (param, label)) in [(&p.in_gain, "Input"), (&p.out_gain, "Output")].into_iter().enumerate() {
            let cell = Rect::from_center_size(pos2(r.left() + 43.0 + k as f32 * 70.0, r.center().y + 2.0), vec2(70.0, 54.0 + 5.0 + 31.0));
            ui.scope_builder(UiBuilder::new().max_rect(cell).layout(Layout::top_down(Align::Center)), |ui| {
                knob(ui, setter, param, label, true, 54.0, KnobLabel::Always);
            });
        }

        // Auto-Level under the Input knob: the current ride while on; click = settings
        let lr = Rect::from_center_size(pos2(r.left() + 43.0, r.center().y + 73.0), vec2(68.0, 20.0));
        let lvl_on = p.lvl_on.value();
        let text = if lvl_on { format!("{} dB", db_text(self.shared.lvl_ride.load(Ordering::Relaxed))) } else { "Auto".to_string() };
        let resp = ui
            .interact(lr, ui.scope_id().with("auto_level"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Auto-Level: hält die Stimme gleich laut, wie eine Hand am Fader.\nKlick: Einstellungen · Rechtsklick: an/aus");
        led_text_pill(&painter, lr, lvl_on, base, resp.hovered() || self.panel == Some(Panel::Level), &text);
        if resp.clicked() {
            self.toggle_panel(Panel::Level);
        }
        if resp.secondary_clicked() {
            setter.begin_set_parameter(&p.lvl_on);
            setter.set_parameter(&p.lvl_on, !lvl_on);
            setter.end_set_parameter(&p.lvl_on);
        }

        // the mic profile under the Output knob (it is the very first thing in the chain, but
        // there is no room left of the input)
        let mr = Rect::from_center_size(pos2(r.left() + 113.0, r.center().y + 73.0), vec2(64.0, 20.0));
        let resp = ui
            .interact(mr, ui.scope_id().with("mic_profile"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Mikro-Profil: gleicht dein Mikro und deinen Raum aus, bevor die Chain anfängt.\nKlick: einmessen und einstellen");
        led_text_pill(&painter, mr, p.mic_on.value(), base, resp.hovered() || self.panel == Some(Panel::Mic), "Mikro");
        if resp.clicked() {
            self.toggle_panel(Panel::Mic);
        }

        let sh = self.shared.clone();
        let (v_in, v_out, v_beat) = (sh.in_peak.load(Ordering::Relaxed), sh.out_peak.load(Ordering::Relaxed), sh.beat_peak.load(Ordering::Relaxed));
        let x0 = r.left() + 156.0;
        let meter = |k: usize| Rect::from_min_size(pos2(x0 + k as f32 * 26.0, r.center().y - 58.0), vec2(10.0, 100.0));
        for (k, (label, v)) in [("In", v_in), ("Out", v_out), ("Beat", v_beat)].into_iter().enumerate() {
            let mr = meter(k);
            lcd_meter(&painter, mr, v);
            painter.text(pos2(mr.center().x, mr.bottom() + 11.0), Align2::CENTER_CENTER, label, bold(10.5), TEXT_DIM);
        }

        // what actually arrives on the sidechain, so a broken FL routing can be told apart
        let mr = meter(2);
        let probe = sh.sidechain_probe.load(Ordering::Relaxed);
        let hover = Rect::from_min_max(pos2(mr.left() - 7.0, mr.top()), pos2(mr.right() + 9.0, mr.bottom() + 18.0));
        ui.interact(hover, ui.scope_id().with("beat_meter"), Sense::hover()).on_hover_ui(|ui| {
            ui.label(sidechain_tip(probe, v_beat));
        });
        if sh.playing.load(Ordering::Relaxed) && self.audio_alive() && v_beat < 1e-4 {
            self.beat_silent_since.get_or_insert_with(Instant::now);
        } else {
            self.beat_silent_since = None;
        }
        let no_beat = probe == nice_plug::SIDECHAIN_NOT_PASSED || probe == 0 || self.beat_silent_since.is_some_and(|t| t.elapsed() > Duration::from_secs(2));
        if no_beat {
            let rr = Rect::from_center_size(pos2(mr.center().x - 5.0, mr.bottom() + 31.0), vec2(40.0, 16.0));
            let resp = ui.interact(rr, ui.scope_id().with("beat_check"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            let resp = resp.on_hover_ui(|ui| {
                ui.label(sidechain_tip(probe, v_beat));
                ui.label(RichText::new("Klick: Anleitung").color(TEXT_FAINT));
            });
            painter.circle_filled(pos2(rr.left() + 4.0, rr.center().y), 3.5, CANDY);
            painter.text(pos2(rr.left() + 11.0, rr.center().y), Align2::LEFT_CENTER, "Beat?", bold(10.5), if resp.hovered() { CANDY_LIGHT } else { TEXT });
            if resp.clicked() {
                self.open_help(help_index("Beat verbinden"));
            }
        }

        // level light: the voice stays too quiet or too loud
        let gain = p.in_gain.value();
        self.level.update(v_in, gain);
        if let Some(rms) = self.level.warning() {
            let c = pos2(meter(0).center().x, meter(0).bottom() + 31.0);
            let target = (gain + (LEVEL_TARGET - rms)).clamp(-24.0, 24.0);
            let resp = ui
                .interact(Rect::from_center_size(c, vec2(18.0, 18.0)), ui.scope_id().with("level_light"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            let resp = resp.on_hover_ui(|ui| {
                let what = if rms < LEVEL_RANGE.0 { "zu leise" } else { "zu laut" };
                ui.label(format!("Stimme {what} (ca. {} dBFS)", format!("{rms:.0}").replace('-', "−")));
                ui.label(RichText::new(format!("Klick: Input auf {} dB (Ziel −18 dBFS)", db_text(target))).color(TEXT_FAINT));
            });
            painter.circle_filled(c, if resp.hovered() { 7.0 } else { 6.0 }, with_alpha(WARN, 0.28));
            painter.circle_filled(c, 3.5, WARN);
            if resp.clicked() {
                setter.begin_set_parameter(&p.in_gain);
                setter.set_parameter(&p.in_gain, target);
                setter.end_set_parameter(&p.in_gain);
                self.set_status(format!("Input-Gain auf {} dB gesetzt", db_text(target)), StatusKind::Ok);
            }
        }
    }

    /// Analyse key, the three results on an LCD (each clickable), "An den Beat anpassen".
    fn analysis_panel(&mut self, ui: &mut Ui, setter: &ParamSetter, r: Rect) {
        let base = shell_at(ui.ctx().content_rect(), r.center());
        let painter = ui.painter().clone();
        plastic(&painter, r, 14.0, base);
        let inner = r.shrink(12.0);
        let running = self.analysis_busy();
        // FL is not running VoxChain (track off or bypassed, smart disable): nothing would move
        let waiting = running && !self.audio_alive();
        let top = Rect::from_min_size(inner.min, vec2(inner.width(), 37.0));
        ui.scope_builder(UiBuilder::new().max_rect(top), |ui| {
            if running {
                if button_sized(ui, "Stop", Btn::Special, true, inner.width(), 34.0).clicked() {
                    self.stop_analysis(waiting);
                }
                return;
            }
            let heard = self.params.ai.read().analysis.as_ref().is_some_and(|a| a.vocal_present);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let tips_w = if heard { 84.0 } else { 0.0 };
                let w = inner.width() - if heard { tips_w + 6.0 } else { 0.0 };
                if button_sized(ui, "Analysieren", Btn::Special, true, w, 34.0)
                    .on_hover_text("Starten, dann den Song in FL abspielen (bis 30 s)")
                    .clicked()
                {
                    self.shared.analysis_cmd.store(ANALYSIS_START, Ordering::Release);
                    self.analysis_started = Some(Instant::now());
                    self.status = None;
                    if self.panel == Some(Panel::Tips) {
                        self.panel = None;
                    }
                }
                if heard {
                    let n = self.tips().len();
                    let kind = if n == 0 { Btn::Secondary } else { Btn::Primary };
                    let label = match n {
                        0 => "Passt".to_string(),
                        1 => "1 Tipp".to_string(),
                        n => format!("{n} Tipps"),
                    };
                    if button_sized(ui, &label, kind, true, tips_w, 34.0).on_hover_text("Was an deiner Stimme auffällt und wie du es behebst, ohne KI").clicked() {
                        self.toggle_panel(Panel::Tips);
                    }
                }
            });
        });
        let bottom = Rect::from_min_size(pos2(inner.left(), inner.bottom() - 37.0), vec2(inner.width(), 37.0));
        let lr = Rect::from_min_max(pos2(inner.left(), top.bottom() + 6.0), pos2(inner.right(), bottom.top() - 6.0));
        lcd(&painter, lr, 8.0, 2.0);
        let view = self.analysis_view();
        if running {
            self.analysis_progress(&painter, lr, waiting);
        } else {
            self.analysis_rows(ui, setter, lr, &view);
        }
        let has_beat = view.has_beat;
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
                // the prompt line keeps what the user is typing
                if self.config.mode == AiMode::App {
                    self.copy_app_prompt(BEAT_FIT_PROMPT.to_string());
                } else {
                    self.generate(BEAT_FIT_PROMPT.to_string());
                }
            }
        });
    }

    /// Tips for the analysed voice at the current settings.
    fn tips(&self) -> Vec<Tip> {
        let s = self.live_settings();
        self.params.ai.read().analysis.as_ref().map(|a| check::tips(a, &s, &self.params.mic())).unwrap_or_default()
    }

    /// The tips without the AI: what stands out in the voice, each with its fix.
    fn tips_window(&mut self, ctx: &egui::Context, setter: &ParamSetter) {
        let tips = self.tips();
        let mut open = true;
        let mut apply: Option<(String, Settings)> = None;
        let mic_on = self.params.mic_on.value();
        let mut open_mic = false;
        egui::Window::new("Stimme geprüft")
            .id(egui::Id::unique("tips"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_TOP, vec2(0.0, 120.0))
            .show(ctx, |ui| {
                ui.set_width(500.0);
                if tips.is_empty() {
                    ui.label(RichText::new("Passt! An deiner Stimme fällt gerade nichts auf.").font(bold(14.0)).color(TEXT));
                }
                for (i, t) in tips.iter().enumerate() {
                    if i > 0 {
                        ui.separator();
                    }
                    ui.horizontal(|ui| {
                        ui.allocate_ui_with_layout(vec2(340.0, 20.0), Layout::top_down(Align::Min), |ui| {
                            ui.set_width(340.0);
                            ui.label(RichText::new(&t.title).font(bold(14.0)).color(TEXT));
                            ui.label(RichText::new(&t.text).color(TEXT_DIM));
                        });
                        if let Some((label, s)) = &t.fix {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if button_sized(ui, label, Btn::Primary, true, 140.0, 30.0).on_hover_text("Übernehmen. Der Pfeil neben A/B nimmt es zurück.").clicked() {
                                    apply = Some((format!("Übernommen: {label}"), *s));
                                }
                            });
                        }
                    });
                }
                ui.add_space(6.0);
                if !mic_on && !tips.is_empty() && button_sized(ui, "Lieber einmal für immer: Mikro-Profil …", Btn::Chip, true, 0.0, 24.0).on_hover_text("Gleicht dein Mikro vor der Chain aus, Presets ändern daran nichts.").clicked() {
                    open_mic = true;
                }
                ui.label(RichText::new("Aus der letzten Analyse, verglichen mit einer durchschnittlichen Stimme. Dein Ohr entscheidet.").font(body(12.0)).color(TEXT_FAINT));
            });
        if let Some((what, s)) = apply {
            // an own step to undo; the chain keeps its name and counts as changed
            let before = self.snap();
            let base = self.baseline();
            self.push_undo(before);
            self.redo.clear();
            self.apply_settings(setter, &s);
            if let Some(a) = self.applied.as_mut() {
                a.base = base;
            }
            self.set_status(format!("✔ {what}"), StatusKind::Ok);
        }
        if !open {
            self.panel = None;
        }
        if open_mic {
            self.toggle_panel(Panel::Mic);
        }
    }

    fn stop_analysis(&mut self, waiting: bool) {
        if !waiting {
            self.shared.analysis_cmd.store(ANALYSIS_STOP, Ordering::Release);
            return;
        }
        // FL doesn't call VoxChain, so nothing reads the command: a start that never happened is
        // dropped, a running analysis stops (and reports) when FL runs VoxChain again
        if self.shared.analysis_cmd.compare_exchange(ANALYSIS_START, ANALYSIS_NONE, Ordering::AcqRel, Ordering::Relaxed).is_err() {
            self.shared.analysis_cmd.store(ANALYSIS_STOP, Ordering::Release);
        }
        self.shared.analysis_running.store(false, Ordering::Relaxed);
        self.analysis_started = None;
    }

    /// What the analysis display needs, read under the lock (the whole result is large).
    fn analysis_view(&self) -> AnalysisView {
        let ai = self.params.ai.read();
        let Some(a) = ai.analysis.as_ref().map(|a| mic::as_if(a, &self.params.mic())) else {
            return AnalysisView::default();
        };
        let mode = |minor: bool| if minor { Scale::Minor } else { Scale::Major };
        let key = match &a.beat {
            Some(b) if b.key_root.is_some() && b.key_confidence >= 0.3 => {
                Some((b.key_root.unwrap_or(0), a.beat_scale.unwrap_or(mode(b.key_minor.unwrap_or(false))), "Beat"))
            }
            _ => match (a.key_root, a.key_minor) {
                (Some(r), Some(m)) => Some((r, a.key_scale.unwrap_or(mode(m)), "Stimme")),
                _ => None,
            },
        };
        // the beat's tuning comes with a key taken from the beat
        let tuning = matches!(key, Some((_, _, "Beat"))).then(|| ranges::TUNE_REF.clamp(a.beat_tuning_cents.round()));
        let vocal = a.vocal_present.then(|| (a.active_rms_db, (a.input_gain_db + (-18.0 - a.active_rms_db)).clamp(-24.0, 24.0)));
        let fit = a.fit.as_ref().filter(|_| a.beat.is_some()).map(|f| {
            let m = f.presence_margin_db();
            (m, (f.output_gain_db + (4.0 - m)).clamp(-24.0, 12.0))
        });
        AnalysisView { key, tuning, vocal, fit, has_beat: a.beat.is_some() }
    }

    fn analysis_progress(&self, painter: &egui::Painter, lr: Rect, waiting: bool) {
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
        if waiting {
            let t = "Warte auf FL – Play drücken";
            let size = fit_size(painter, t, lcd_font(19.0), area.width(), 19.0, 12.0);
            painter.text(pos2(area.center().x, y), Align2::CENTER_CENTER, t, lcd_font(size), LCD_INK);
        } else if !playing && vs < 1.0 && bs < 1.0 {
            painter.text(pos2(area.center().x, y), Align2::CENTER_CENTER, "Play in FL drücken", lcd_font(19.0), LCD_INK);
        } else {
            let bar = Rect::from_center_size(pos2(area.center().x, y), vec2(area.width(), 10.0));
            painter.rect_stroke(bar, egui::CornerRadius::same(2), Stroke::new(1.5, LCD_INK), egui::StrokeKind::Inside);
            let fill = Rect::from_min_size(bar.min + vec2(3.0, 3.0), vec2((bar.width() - 6.0) * prog.clamp(0.0, 1.0), bar.height() - 6.0));
            painter.rect_filled(fill, egui::CornerRadius::same(1), LCD_INK);
        }
    }

    /// Key, vocal level and "over the beat"; a click on a row applies it.
    fn analysis_rows(&mut self, ui: &mut Ui, setter: &ParamSetter, lr: Rect, v: &AnalysisView) {
        let painter = ui.painter().clone();
        let area = lr.shrink2(vec2(10.0, 4.0));
        let row_h = area.height() / 3.0;
        let dash = || "–".to_string();
        let rows: [(&str, String, Option<String>); 3] = [
            (
                "Tonart",
                v.key.map(|(r, s, _)| key_text(r, s)).unwrap_or_else(dash),
                v.key.map(|(r, s, src)| format!("Klick: Tune auf {}{} stellen (erkannt aus: {src})", key_text(r, s), tuning_note(v.tuning))),
            ),
            (
                "Stimme",
                v.vocal.map(|(rms, _)| format!("{rms:.0} dB").replace('-', "−")).unwrap_or_else(dash),
                v.vocal.map(|(_, t)| format!("Klick: Input-Gain auf {} dB (Ziel −18 dBFS)", db_text(t))),
            ),
            (
                // the average of the analysed take; the spectrum shows the live value
                "Ø über Beat",
                v.fit.map(|(m, _)| format!("{} dB", db_text(m))).unwrap_or_else(dash),
                v.fit.map(|_| "Mittelwert der Analyse (das Spektrum zeigt ihn live) · Klick: Output so setzen, dass die Stimme ca. 4 dB über dem Beat liegt".to_string()),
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
                if let Some((beat, scale, _)) = v.key {
                    // Pitch moves the voice after Tune: set the key that has to be sung
                    let pitch = p.tune_pitch.value().round() as i32;
                    let root = sung_root(beat, pitch);
                    setter.begin_set_parameter(&p.tune_key);
                    setter.set_parameter(&p.tune_key, Key::from_index(root % 12));
                    setter.end_set_parameter(&p.tune_key);
                    setter.begin_set_parameter(&p.tune_scale);
                    setter.set_parameter(&p.tune_scale, scale);
                    setter.end_set_parameter(&p.tune_scale);
                    if let Some(c) = v.tuning {
                        setter.begin_set_parameter(&p.tune_ref);
                        setter.set_parameter(&p.tune_ref, c);
                        setter.end_set_parameter(&p.tune_ref);
                    }
                    self.set_status(format!(
                            "Tune: {}{}{}",
                            key_text(root, scale),
                            if root != beat % 12 { format!(" (Pitch {pitch:+})") } else { String::new() },
                            tuning_note(v.tuning)
                        ), StatusKind::Ok);
                }
            }
            1 => {
                if let Some((_, target)) = v.vocal {
                    setter.begin_set_parameter(&p.in_gain);
                    setter.set_parameter(&p.in_gain, target);
                    setter.end_set_parameter(&p.in_gain);
                    self.set_status(format!("Input-Gain auf {} dB gesetzt", db_text(target)), StatusKind::Ok);
                }
            }
            _ => {
                if let Some((_, new_out)) = v.fit {
                    setter.begin_set_parameter(&p.out_gain);
                    setter.set_parameter(&p.out_gain, new_out);
                    setter.end_set_parameter(&p.out_gain);
                    self.set_status(format!("Output-Gain auf {} dB gesetzt", db_text(new_out)), StatusKind::Ok);
                }
            }
        }
    }

    // ----------------------------------------------------------------------------------- windows

    /// All settings of one module.
    fn detail_window(&mut self, ctx: &egui::Context, setter: &ParamSetter, m: Module) {
        let mut open = true;
        let p = self.params.clone();
        let info = self.detail_info(m);
        // 2 more than needed, so rounding never wraps a row
        let w = cols(detail_cols(m)) + 2.0;
        egui::Window::new(m.title())
            .id(egui::Id::unique(("module_detail", m as u8)))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_TOP, vec2(0.0, 176.0))
            .default_width(w)
            .show(ctx, |ui| {
                ui.set_width(w);
                let on = m.on_param(&p).value();
                if m == Module::Fx {
                    fx_section(ui, setter, &p);
                    return;
                }
                ui.horizontal(|ui| {
                    switch(ui, setter, m.on_param(&p), vec2(34.0, 22.0));
                    ui.label(RichText::new(if on { "An" } else { "Aus" }).color(TEXT_DIM));
                    if let Some(info) = &info {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            lcd_value(ui, info);
                        });
                    }
                });
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(CELL_GAP, 10.0);
                    detail_controls(ui, setter, &p, m, on);
                });
                if m == Module::Double {
                    stack_section(ui, setter, &p);
                }
                if m == Module::Tone {
                    smooth_section(ui, setter, &p, &self.shared);
                }
            });
        if !open {
            self.panel = None;
        }
    }

    /// Auto-Level settings, above the bottom bar next to its pill.
    fn level_window(&mut self, ctx: &egui::Context, setter: &ParamSetter) {
        let mut open = true;
        let p = self.params.clone();
        let ride = self.shared.lvl_ride.load(Ordering::Relaxed);
        let s = ctx.content_rect();
        let w = cols(4) + 2.0;
        egui::Window::new("Auto-Level")
            .id(egui::Id::unique("auto_level"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            // bottom edge just above the bottom bar (it starts 506 below the top)
            .anchor(Align2::LEFT_BOTTOM, vec2(16.0, -(s.height() - 500.0).max(0.0)))
            .default_width(w)
            .show(ctx, |ui| {
                ui.set_width(w);
                let on = p.lvl_on.value();
                ui.horizontal(|ui| {
                    switch(ui, setter, &p.lvl_on, vec2(34.0, 22.0));
                    ui.label(RichText::new(if on { "An" } else { "Aus" }).color(TEXT_DIM));
                    if on {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            lcd_value(ui, &format!("{} dB", db_text(ride)))
                                .on_hover_text("So weit hebt Auto-Level die Stimme gerade an (+) oder senkt sie ab (−).");
                        });
                    }
                });
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(CELL_GAP, 10.0);
                    knob(ui, setter, &p.lvl_target, "Ziel", on, DETAIL_KNOB, KnobLabel::Always).on_hover_text("Auf diese Lautstärke (RMS) wird die Stimme gefahren. −18 dB passt meist.");
                    knob(ui, setter, &p.lvl_range, "Bereich", on, DETAIL_KNOB, KnobLabel::Always).on_hover_text("So weit darf Auto-Level höchstens anheben oder absenken.");
                    bool_cell(ui, setter, &p.lvl_fast, "Schnell").on_hover_text("Reagiert schneller (20 statt 6 dB/s), für sehr wechselhafte Takes.");
                    knob(ui, setter, &p.lvl_beat, "Folgt Beat", on, DETAIL_KNOB, KnobLabel::Always)
                        .on_hover_text("Folgt dem Beat: Wird der Beat lauter (Hook, Drop), geht die Stimme mit.");
                });
            });
        if !open {
            self.panel = None;
        }
    }

    /// Opens a panel in place of the open one, or closes it.
    fn toggle_panel(&mut self, p: Panel) {
        self.panel = (self.panel != Some(p)).then_some(p);
        if self.panel == Some(Panel::Mic) {
            // another VoxChain may have saved a profile meanwhile
            self.config = Config::load();
        }
    }

    /// Puts a mic profile into this instance.
    fn apply_mic(&self, setter: &ParamSetter, m: &MicCurve) {
        let p = &self.params;
        let m = m.sanitized();
        let set = |param: &FloatParam, v: f32| {
            setter.begin_set_parameter(param);
            setter.set_parameter(param, v);
            setter.end_set_parameter(param);
        };
        set(&p.mic_gain, m.gain_db);
        set(&p.mic_hpf, m.hpf_hz);
        for (param, v) in p.mic_eq().into_iter().zip(m.eq_db) {
            set(param, v);
        }
        set(&p.mic_gate, m.gate_db);
        setter.begin_set_parameter(&p.mic_on);
        setter.set_parameter(&p.mic_on, m.on);
        setter.end_set_parameter(&p.mic_on);
    }

    /// The mic profile: on/off, its curve, measuring, the saved one.
    fn mic_window(&mut self, ctx: &egui::Context, setter: &ParamSetter) {
        let mut open = true;
        let now = self.params.mic();
        let busy = self.analysis_busy();
        let measured = self.params.ai.read().analysis.as_ref().map(mic::measure).unwrap_or(Err("Erst mit Gesang analysieren."));
        let saved = self.config.mic_profile.clone();
        // the parameters round a little
        let same = |a: &MicCurve, b: &MicCurve| {
            let near = |x: f32, y: f32| (x - y).abs() < 0.11;
            near(a.gain_db, b.gain_db) && near(a.hpf_hz, b.hpf_hz) && near(a.gate_db, b.gate_db) && a.eq_db.iter().zip(b.eq_db).all(|(x, y)| near(*x, y))
        };
        let saved_here = saved.as_ref().is_some_and(|s| same(&s.curve, &now));
        let up_to_date = measured.as_ref().is_ok_and(|m| same(m, &now));
        let (mut switch_to, mut save, mut load, mut delete) = (None, false, false, false);
        let s = ctx.content_rect();
        egui::Window::new("Mikro-Profil")
            .id(egui::Id::unique("mic_profile"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::LEFT_BOTTOM, vec2(16.0, -(s.height() - 500.0).max(0.0)))
            .show(ctx, |ui| {
                ui.set_width(430.0);
                if now.is_flat() {
                    ui.label(RichText::new("Einmal einmessen, dann bekommt jedes Preset eine ausgeglichene Stimme:").color(TEXT));
                    ui.add_space(4.0);
                    for t in [
                        "1.  „Analysieren“ drücken und 20 Sekunden trockene Vocals abspielen (ohne andere Effekte davor).",
                        "2.  Hier „Einmessen“ drücken.",
                    ] {
                        ui.label(RichText::new(t).color(TEXT_DIM));
                    }
                } else {
                    ui.horizontal(|ui| {
                        let (r, resp) = ui.allocate_exact_size(vec2(92.0, 24.0), Sense::click());
                        led_text_pill(ui.painter(), r, now.on, WINDOW, resp.hovered(), if now.on { "An" } else { "Aus" });
                        if resp.on_hover_text("Zum Vergleichen aus- und anschalten").clicked() && !busy {
                            switch_to = Some(!now.on);
                        }
                        ui.label(RichText::new("läuft vor der ganzen Chain").color(TEXT_DIM));
                    });
                    ui.add_space(6.0);
                    mic_curve(ui, &now);
                    ui.add_space(4.0);
                    ui.label(RichText::new(mic::describe(&now)).color(TEXT));
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let ok = measured.is_ok() && !busy && !up_to_date;
                    if button_sized(ui, if now.is_flat() { "Einmessen" } else { "Neu einmessen" }, Btn::Primary, ok, 130.0, 30.0)
                        .on_hover_text("Aus der letzten Analyse. Wird gespeichert und gilt für jedes neue VoxChain.")
                        .clicked()
                        && ok
                    {
                        save = true;
                    }
                    if let Some(p) = &saved {
                        if !saved_here && button_sized(ui, "Gespeichertes laden", Btn::Secondary, !busy, 130.0, 30.0).on_hover_text(format!("Vom {}", p.date())).clicked() && !busy {
                            load = true;
                        }
                        if button_sized(ui, "Löschen", Btn::Secondary, !busy, 80.0, 30.0).on_hover_text("Profil vergessen und hier ausschalten. Andere Projekte behalten ihres.").clicked() && !busy {
                            delete = true;
                        }
                    }
                });
                ui.add_space(4.0);
                let note = match (&measured, &saved) {
                    _ if busy => "Analyse läuft …".to_string(),
                    (_, Some(p)) if saved_here => format!("Gespeichert am {}. Neue VoxChains starten damit, alte Projekte bleiben, wie sie sind.", p.date()),
                    (Err(e), _) => e.to_string(),
                    (Ok(_), Some(p)) => format!("Gespeichert ist ein Profil vom {}.", p.date()),
                    (Ok(_), None) => "Die Analyse ist da, du kannst einmessen.".to_string(),
                };
                ui.label(RichText::new(note).font(body(12.0)).color(TEXT_FAINT));
            });
        if let Some(on) = switch_to {
            self.apply_mic(setter, &MicCurve { on, ..now });
        }
        if load {
            if let Some(p) = &saved {
                self.apply_mic(setter, &MicCurve { on: true, ..p.curve });
                self.set_status("✔ Mikro-Profil geladen", StatusKind::Ok);
            }
        }
        if save {
            if let Ok(m) = measured {
                self.apply_mic(setter, &m);
                // the profile brings the voice to its level: the knob would come on top
                let g = &self.params.in_gain;
                if g.value().abs() > 0.05 {
                    setter.begin_set_parameter(g);
                    setter.set_parameter(g, 0.0);
                    setter.end_set_parameter(g);
                }
                let profile = MicProfile::new(m);
                match self.save_config(vec![Box::new(move |c: &mut Config| c.mic_profile = Some(profile))]) {
                    Ok(()) => self.set_status("✔ Mikro eingemessen, gilt für jedes neue VoxChain", StatusKind::Ok),
                    Err(e) => self.set_status(format!("Mikro-Profil läuft hier, ließ sich aber nicht speichern: {e}"), StatusKind::Err),
                }
            }
        }
        if delete {
            self.apply_mic(setter, &MicCurve::default());
            match self.save_config(vec![Box::new(|c: &mut Config| c.mic_profile = None)]) {
                Ok(()) => self.set_status("Mikro-Profil gelöscht", StatusKind::Info),
                Err(e) => self.set_status(format!("Nicht gelöscht: {e}"), StatusKind::Err),
            }
        }
        if !open {
            self.panel = None;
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
        row(ui, ROW_H, |ui| {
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
                let loadable = st.slot.is_internal() && !loaded.iter().any(|n| names_match(n, &st.plugin));
                row(ui, if loadable { ROW_H } else { 0.0 }, |ui| {
                    ui.label(RichText::new(head).font(bold(13.0)).color(TEXT));
                    if loadable {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if button(ui, "In Slot laden", Btn::Chip, true, 0.0).clicked() {
                                load = Some(st.clone());
                            }
                        });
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
        if slots.first_free().is_none() {
            self.set_status("Alle 4 Plugin-Slots sind belegt", StatusKind::Err);
            return;
        }
        let pos = match st.slot {
            Slot::Pre => SlotPos::Pre,
            Slot::Mid => SlotPos::Mid,
            _ => SlotPos::Post,
        };
        self.set_status(format!("{} wird geladen …", e.name), StatusKind::Info);
        slots.post(SlotJob::Load { path: e.path, class_name: e.class_name, pos, label: e.name });
    }

    fn plugins_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_plugins;
        let mut save_now = false;
        let mut use_mine: Option<bool> = None;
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
                        self.clear_armed = false;
                        save_now = true;
                    }
                    // two clicks, like deleting a preset
                    let armed = self.clear_armed;
                    if button(ui, if armed { "Wirklich leeren?" } else { "Leeren" }, Btn::Secondary, !self.plugins_text.is_empty(), 0.0).clicked() {
                        if armed {
                            self.plugins_text.clear();
                            self.plugins_note = None;
                            save_now = true;
                        }
                        self.clear_armed = !armed;
                    }
                    let mut on = self.config.use_my_plugins;
                    if ui.checkbox(&mut on, USE_MY_PLUGINS).changed() {
                        use_mine = Some(on);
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
                        self.plugins_dirty = true;
                        self.clear_armed = false;
                        self.plugins_count = plugins::parse_lines(&self.plugins_text).len();
                    }
                    // saved when leaving the field or closing the window, not on every key
                    if r.lost_focus() && self.plugins_dirty {
                        save_now = true;
                    }
                });
                ui.label(RichText::new(plugin_count(self.plugins_count)).size(12.0).color(TEXT_FAINT));
            });
        if save_now {
            self.save_plugin_list();
        }
        if let Some(on) = use_mine {
            if let Err(e) = self.save_config(vec![Box::new(move |c: &mut Config| c.use_my_plugins = on)]) {
                self.plugins_note = Some(format!("Nicht gespeichert: {e}"));
            }
        }
        if !open {
            self.clear_armed = false;
        }
        self.show_plugins = open;
    }

    fn help_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_help;
        // opened from elsewhere (e.g. "Beat?"): that section open and in view, once
        let focus = self.help_section.take();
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
                        let mut header = egui::CollapsingHeader::new(RichText::new(*title).font(bold(14.0)).color(Color32::WHITE))
                            .id_salt(("help", i))
                            .default_open(i == 0);
                        if let Some(f) = focus {
                            header = header.open(Some(i == f));
                        }
                        let r = header.show(ui, |ui| {
                            for l in *lines {
                                ui.horizontal_top(|ui| {
                                    ui.label(RichText::new("•").color(CANDY_LIGHT));
                                    ui.add(egui::Label::new(RichText::new(*l).size(13.0).color(TEXT_DIM)).wrap());
                                });
                            }
                            ui.add_space(4.0);
                        });
                        if focus == Some(i) {
                            r.header_response.scroll_to_me(Some(Align::TOP));
                        }
                    }
                });
            });
        self.show_help = open;
    }

    fn open_save_dialog(&mut self) {
        let name = self.current_name();
        let base = name.split(" · ").next().unwrap_or("").trim().to_string();
        let with_slots = !self.params.slots.0.loaded_names().is_empty();
        self.close_center_windows();
        self.save_dialog = Some(SaveDialog { name: if base.is_empty() { "Mein Preset".into() } else { base }, with_slots, exists: None, fresh: true });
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
                    if std::mem::take(&mut d.fresh) {
                        r.request_focus();
                        select_all(ctx, r.id, d.name.chars().count());
                    }
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        save = true;
                    }
                    if button(ui, "Einfügen", Btn::Chip, true, 0.0).on_hover_text("Name aus der Zwischenablage").clicked() {
                        match self.clipboard_text().as_deref().and_then(|t| t.lines().map(str::trim).find(|l| !l.is_empty())) {
                            Some(l) => d.name = l.chars().take(60).collect(),
                            None => self.set_status(CLIPBOARD_EMPTY, StatusKind::Err),
                        }
                    }
                });
                if n_slots > 0 {
                    ui.checkbox(&mut d.with_slots, format!("Plugin-Slots mitspeichern ({n_slots})"));
                }
                // the disk is asked once per typed name, not every frame
                let exists = match &d.exists {
                    Some((n, e)) if *n == d.name => *e,
                    _ => {
                        let e = user_presets::exists(&d.name);
                        d.exists = Some((d.name.clone(), e));
                        e
                    }
                };
                if exists {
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
        let mut edits: Vec<CfgEdit> = Vec::new();
        let mut note: Option<(String, StatusKind)> = None;
        let mut open_list = false;
        let mut save_profile = false;
        // only what the window shows, not a copy of the whole analysis every frame
        let (has_vocal, saved) = {
            let ai = self.params.ai.read();
            let a = ai.analysis.as_ref().filter(|a| a.vocal_present);
            let saved = match (&self.config.voice_profile, a) {
                (Some(v), Some(a)) => v.analysis.active_seconds == a.active_seconds && v.analysis.bands_db == a.bands_db,
                _ => false,
            };
            (a.is_some(), saved)
        };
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
                    for (mode, label) in [(AiMode::App, "Abo (Claude-App)"), (AiMode::Api, "API")] {
                        if ui.radio(self.config.mode == mode, label).clicked() && self.config.mode != mode {
                            edits.push(Box::new(move |c: &mut Config| c.mode = mode));
                        }
                    }
                });
                ui.add_space(4.0);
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
                row(ui, ROW_H, |ui| {
                    if ui.button("Aus Zwischenablage einfügen").clicked() {
                        match self.clipboard_text() {
                            Some(t) if t.trim().starts_with("sk-ant-") => {
                                let key = t.trim().to_string();
                                edits.push(Box::new(move |c: &mut Config| {
                                    c.api_key = key;
                                    c.mode = AiMode::Api;
                                }));
                                note = Some(("✔ API-Key gespeichert".into(), StatusKind::Ok));
                            }
                            _ => note = Some(("In der Zwischenablage ist kein Anthropic-Key (beginnt mit sk-ant-).".into(), StatusKind::Err)),
                        }
                    }
                    if self.config.has_key() && ui.button("Löschen").clicked() {
                        edits.push(Box::new(|c: &mut Config| c.api_key.clear()));
                        note = Some(("API-Key gelöscht".into(), StatusKind::Info));
                    }
                });
                row(ui, ROW_H, |ui| {
                    let field = ui.add(egui::TextEdit::singleline(&mut self.key_input).password(true).hint_text("oder hier eintippen").desired_width(290.0));
                    let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if ui.button("Übernehmen").clicked() || enter {
                        let key = self.key_input.trim().to_string();
                        if key.len() > 20 {
                            edits.push(Box::new(move |c: &mut Config| {
                                c.api_key = key;
                                c.mode = AiMode::Api;
                            }));
                            self.key_input.clear();
                            note = Some(("✔ API-Key gespeichert".into(), StatusKind::Ok));
                        } else {
                            note = Some(("Zu kurz für einen API-Key (er beginnt mit sk-ant-).".into(), StatusKind::Err));
                        }
                    }
                });
                ui.hyperlink_to("API-Key erstellen (platform.claude.com)", "https://platform.claude.com/settings/keys");
                ui.add_space(4.0);
                ui.separator();

                section(ui, "Modell");
                for (id, label, _, _) in MODELS {
                    if ui.radio(self.config.model == *id, *label).clicked() && self.config.model != *id {
                        let id = id.to_string();
                        edits.push(Box::new(move |c: &mut Config| c.model = id));
                    }
                }
                ui.add_space(4.0);
                row(ui, ROW_H, |ui| {
                    ui.label("Denktiefe:");
                    for (v, l) in [("low", "schnell"), ("medium", "normal"), ("high", "gründlich")] {
                        if ui.selectable_label(self.config.effort == v, l).clicked() && self.config.effort != v {
                            edits.push(Box::new(move |c: &mut Config| c.effort = v.to_string()));
                        }
                    }
                });
                let mut web = self.config.web_search;
                if ui
                    .checkbox(&mut web, "Web-Recherche für Artists")
                    .on_hover_text("Bei neuen Artists sucht Claude kurz im Web (ca. 1 Cent pro Suche)")
                    .changed()
                {
                    edits.push(Box::new(move |c: &mut Config| c.web_search = web));
                }
                ui.add_space(4.0);
                ui.separator();
                section(ui, "Stimmprofil");
                row(ui, ROW_H, |ui| {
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
                            edits.push(Box::new(|c: &mut Config| c.voice_profile = None));
                            note = Some(("Stimmprofil gelöscht".into(), StatusKind::Info));
                        }
                        if ui
                            .add_enabled(has_vocal && !saved, egui::Button::new("Aus Analyse speichern"))
                            .on_hover_text("Stimmlage und Klang deiner Stimme merken. Die KI nutzt das Profil in allen Projekten, wenn keine aktuelle Analyse da ist.")
                            .on_disabled_hover_text(if saved { "Die aktuelle Analyse ist schon gespeichert" } else { "Erst mit Gesang analysieren" })
                            .clicked()
                        {
                            save_profile = true;
                        }
                    });
                });
                ui.add_space(4.0);
                ui.separator();
                section(ui, "Fenstergröße");
                row(ui, ROW_H, |ui| {
                    for z in crate::ai::UI_ZOOMS {
                        let on = (self.config.ui_zoom - z).abs() < 0.001;
                        if ui.selectable_label(on, format!("{:.0} %", z * 100.0)).clicked() && !on {
                            ctx.set_zoom_factor(z);
                            edits.push(Box::new(move |c: &mut Config| c.ui_zoom = z));
                        }
                    }
                });
                ui.add_space(4.0);
                ui.separator();
                section(ui, "Meine Plugins");
                row(ui, ROW_H, |ui| {
                    let mut on = self.config.use_my_plugins;
                    if ui.checkbox(&mut on, USE_MY_PLUGINS).changed() {
                        edits.push(Box::new(move |c: &mut Config| c.use_my_plugins = on));
                    }
                    ui.label(RichText::new(plugin_count(self.config.my_plugins.len())).color(TEXT_FAINT));
                    if ui.button("Liste…").clicked() {
                        open_list = true;
                    }
                });
                // feedback here, the status line is hidden behind this window; its line is always
                // there, so the window (centred) doesn't jump under the mouse
                let (t, k) = self.settings_note.as_ref().map_or((" ", StatusKind::Info), |(t, k)| (t.as_str(), *k));
                ui.add(egui::Label::new(RichText::new(t).size(12.5).color(k.color())).wrap());
            });
        if save_profile {
            let profile = self.params.ai.read().analysis.as_ref().and_then(VoiceProfile::from_analysis);
            if let Some(p) = profile {
                edits.push(Box::new(move |c: &mut Config| c.voice_profile = Some(p)));
                note = Some(("✔ Stimmprofil gespeichert".into(), StatusKind::Ok));
            }
        }
        if !edits.is_empty() {
            match self.save_config(edits) {
                Ok(()) => {
                    note.get_or_insert_with(|| ("✔ Gespeichert".into(), StatusKind::Ok));
                }
                Err(e) => note = Some((format!("Nicht gespeichert: {e}"), StatusKind::Err)),
            }
        }
        if note.is_some() {
            self.settings_note = note;
        }
        self.show_settings = open;
        if open_list {
            self.close_center_windows();
            self.plugins_text = self.config.my_plugins.join("\n");
            self.plugins_count = self.config.my_plugins.len();
            self.plugins_note = None;
            self.plugins_dirty = false;
            self.show_plugins = true;
        }
    }
}

const CLIPBOARD_EMPTY: &str = "Zwischenablage ist leer.";

/// One label for the same option in the settings and the plugin list.
const USE_MY_PLUGINS: &str = "In KI-Chains verwenden";

/// What the analysis display needs (see `VoxGui::analysis_view`).
#[derive(Default)]
struct AnalysisView {
    /// root, scale, where it was detected
    key: Option<(usize, Scale, &'static str)>,
    /// the beat's tuning for Tune's reference (whole cents; with a key from the beat)
    tuning: Option<f32>,
    /// active vocal RMS (dBFS) and the input gain that lands it at −18 dBFS
    vocal: Option<(f32, f32)>,
    /// voice over the beat (dB) and the output gain for +4 dB
    fit: Option<(f32, f32)>,
    has_beat: bool,
}

/// Space left and right of the text in menu entries (egui's menus leave 2).
const MENU_PAD: f32 = 8.0;

/// Preset groups per column of the preset menu: neighbouring short lists (an artist with a song
/// or two) share a column, so the menu keeps fitting into the window.
fn preset_columns(sizes: &[usize]) -> Vec<std::ops::Range<usize>> {
    const SHORT: usize = 3;
    /// entries and headers, as many as the longest list has
    const ROWS: usize = 13;
    let mut out: Vec<std::ops::Range<usize>> = Vec::new();
    for (i, &n) in sizes.iter().enumerate() {
        match out.last_mut() {
            Some(c) if n <= SHORT && sizes[c.clone()].iter().all(|&k| k <= SHORT) && sizes[c.start..=i].iter().map(|k| k + 2).sum::<usize>() <= ROWS + 1 => c.end = i + 1,
            _ => out.push(i..i + 1),
        }
    }
    out
}

/// Index of the help section whose title starts with `title`.
fn help_index(title: &str) -> Option<usize> {
    HELP.iter().position(|(t, _)| t.starts_with(title))
}

/// Keyboard focus only for text fields, and none while the user works elsewhere.
///
/// egui keeps a text field focused when the window loses the keyboard, and egui-baseview
/// (feature keyboard_focus_workaround) calls SetFocus on every frame in which a text field
/// reports IME output. Clicks in FL or in a plugin window never reach egui, so a focused prompt
/// line made VoxChain pull the keyboard and its window to the front with every frame.
///
/// `has_keyboard`: the window has the keyboard focus (on Windows asked from the system). Within
/// 300 ms of a click into VoxChain the field stays: some hosts take the keyboard right after a
/// click into a plugin, and that is what the workaround is there for. Later (an FL dialog or a
/// licence window took the keyboard while the pointer merely rests over VoxChain) it goes.
fn tame_focus(ctx: &egui::Context, has_keyboard: bool) {
    let click = egui::Id::unique("tame_focus_click");
    let now = ctx.input(|i| i.time);
    if ctx.input(|i| i.pointer.any_pressed()) {
        ctx.data_mut(|d| d.insert_temp(click, now));
    }
    let Some(id) = ctx.memory(|m| m.focused()) else {
        return;
    };
    let lost = ctx.input(|i| !has_keyboard || i.viewport().focused == Some(false) || i.raw.events.iter().any(|e| matches!(e, egui::Event::WindowFocused(false))));
    let just_clicked = ctx.data(|d| d.get_temp::<f64>(click)).is_some_and(|t| (0.0..0.3).contains(&(now - t)));
    // a button focused by Tab or the arrow keys would take FL's Space as a click
    if (lost && !just_clicked) || !ctx.text_edit_focused() {
        ctx.memory_mut(|m| m.surrender_focus(id));
    }
}

/// Selects the `n` characters of a text field.
fn select_all(ctx: &egui::Context, id: egui::Id, n: usize) {
    use egui::text::{CCursor, CCursorRange};
    let mut state = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
    state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(n))));
    state.store(ctx, id);
}

/// A small spinning arc. egui's spinner asks for a repaint every frame; this one ~12 times a second.
fn spinner(ui: &mut Ui, size: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let start = ui.input(|i| i.time) as f32 * 6.0;
    let r = size * 0.5 - 1.5;
    let pts: Vec<egui::Pos2> = (0..=20)
        .map(|k| {
            let a = start + k as f32 / 20.0 * 4.4;
            rect.center() + vec2(a.cos(), a.sin()) * r
        })
        .collect();
    ui.painter().add(egui::Shape::line(pts, Stroke::new(2.0, color)));
    ui.ctx().request_repaint_after(Duration::from_millis(80));
}

/// Order and titles of own-plugin steps (signal flow).
const STEP_GROUPS: [(Slot, &str); 5] = [
    (Slot::Before, "Vor VoxChain (FL-Mixer)"),
    (Slot::Pre, "In VoxChain · Pre"),
    (Slot::Mid, "In VoxChain · Mid"),
    (Slot::Post, "In VoxChain · Post"),
    (Slot::After, "Nach VoxChain (FL-Mixer)"),
];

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
    // "Entfernen" takes two clicks, so the menu closes by itself only on a click outside
    let armed_id = resp.id.with("remove_armed");
    let menu = egui::Popup::menu(&resp)
        .align(egui::RectAlign::RIGHT_START)
        .gap(6.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_min_width(170.0);
            ui.spacing_mut().button_padding = vec2(MENU_PAD, 4.0);
            ui.label(RichText::new(&v.name).font(bold(14.0)).color(Color32::WHITE));
            if let Some(e) = &v.error {
                ui.label(RichText::new(e).size(12.0).color(BAD));
            }
            ui.add_space(2.0);
            if ui.add_enabled(v.loaded && v.has_editor, egui::Button::new("Fenster öffnen")).clicked() {
                *action = Some(SlotAction::Editor(i));
                ui.close();
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for pos in SlotPos::ALL {
                    if ui.selectable_label(v.pos == pos, pos.label()).on_hover_text(pos.hint()).clicked() && v.pos != pos {
                        *action = Some(SlotAction::Pos(i, pos));
                        ui.close();
                    }
                }
            });
            let armed = ui.data(|d| d.get_temp::<bool>(armed_id)).unwrap_or(false);
            if ui.button(RichText::new(if armed { "Wirklich entfernen?" } else { "Entfernen" }).color(BAD)).clicked() {
                if armed {
                    *action = Some(SlotAction::Remove(i));
                    ui.close();
                }
                ui.data_mut(|d| d.insert_temp(armed_id, !armed));
            }
        });
    if menu.is_none() {
        ui.data_mut(|d| d.remove::<bool>(armed_id));
    }
}

/// Every setting of one module, for its window.
fn detail_controls(ui: &mut Ui, setter: &ParamSetter, p: &VoxParams, m: Module, on: bool) {
    macro_rules! kn {
        ($param:expr, $label:expr) => {
            knob(ui, setter, &$param, $label, on, DETAIL_KNOB, KnobLabel::Always);
        };
    }
    match m {
        Module::Gate => {
            kn!(p.gate_thresh, "Threshold");
            kn!(p.gate_range, "Range");
            kn!(p.gate_attack, "Attack");
            kn!(p.gate_hold, "Hold");
            kn!(p.gate_release, "Release");
            knob(ui, setter, &p.gate_breath, "De-Breath", on, DETAIL_KNOB, KnobLabel::Always)
                .on_hover_text("Macht Atmer zwischen den Phrasen leiser (bis 24 dB). 0 = aus.");
        }
        Module::Tune => {
            enum_select(ui, setter, &p.tune_key, "Tonart");
            enum_select(ui, setter, &p.tune_scale, "Skala");
            knob_with(ui, setter, &p.tune_ref, "Stimmton", on, DETAIL_KNOB, KnobLabel::Always, Some(&cents_text))
                .on_hover_text("Stimmung in Cent gegenüber A = 440 Hz, für Beats, die etwas höher oder tiefer gestimmt sind. Klick auf „Tonart“ in der Analyse setzt ihn.");
            kn!(p.tune_speed, "Speed");
            kn!(p.tune_amount, "Amount");
            ui.end_row();
            knob(ui, setter, &p.tune_humanize, "Humanize", on, DETAIL_KNOB, KnobLabel::Always)
                .on_hover_text("Gehaltene Töne werden langsamer korrigiert und behalten ihr Vibrato. Kurze Töne snappen weiter mit Speed.");
            knob(ui, setter, &p.tune_flex, "Flex", on, DETAIL_KNOB, KnobLabel::Always)
                .on_hover_text("Korrigiert nur, wenn die Stimme nah am Ton ist: Slides, Scoops und Bends bleiben natürlich.");
            kn!(p.tune_pitch, "Pitch");
            kn!(p.tune_formant, "Formant");
            bool_cell(ui, setter, &p.tune_rec, "REC")
                .on_hover_text("Zum Einsingen: ca. 14 statt 46 ms Verzögerung (Formant wird dabei ignoriert). Beim Mixen aus lassen.");
        }
        Module::Eq => {
            kn!(p.hpf, "Low Cut");
            enum_select(ui, setter, &p.hpf_slope, "Flanke");
            kn!(p.lpf, "High Cut");
            knob(ui, setter, &p.eq_analog, "Analog", on, DETAIL_KNOB, KnobLabel::Always)
                .on_hover_text("Gibt angehobenen Bändern Obertöne wie ein analoger EQ. Absenkungen bleiben sauber.");
            enum_select(ui, setter, &p.eq_analog_type, "Klang");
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
            bool_cell(ui, setter, &p.ds_relative, "Folgt Stimme")
                .on_hover_text("Der Threshold folgt der Lautstärke deiner Stimme: Leise Zischlaute werden genauso erwischt wie laute.");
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
            enum_select(ui, setter, &p.sat_mode, "Modus");
            kn!(p.sat_drive, "Drive");
            kn!(p.sat_mix, "Mix");
            knob_with(ui, setter, &p.sat_tone, "Ton", on, DETAIL_KNOB, KnobLabel::Always, Some(&tone_text))
                .on_hover_text("Rundet die Höhen nach der Sättigung ab. Ganz rechts = aus.");
            // only the bit crusher uses these
            let crush = on && p.sat_mode.value() == SatType::Bitcrush;
            knob_with(ui, setter, &p.sat_bits, "Bits", crush, DETAIL_KNOB, KnobLabel::Always, Some(&bits_text)).on_hover_text("Nur bei Bitcrush: weniger Bits = mehr Rauschen und Krümel.");
            knob(ui, setter, &p.sat_rate, "Rate", crush, DETAIL_KNOB, KnobLabel::Always).on_hover_text("Nur bei Bitcrush: tiefere Rate = mehr Lo-Fi-Klirren.");
        }
        Module::Tone => {
            kn!(p.low_freq, "Low Freq");
            kn!(p.low_gain, "Low");
            kn!(p.pres_freq, "Pres Freq");
            kn!(p.pres_gain, "Presence");
            kn!(p.pres_q, "Pres Q");
            kn!(p.air_freq, "Air Freq");
            kn!(p.air_gain, "Air");
            knob(ui, setter, &p.tone_analog, "Analog", on, DETAIL_KNOB, KnobLabel::Always)
                .on_hover_text("Gibt Anhebungen Obertöne wie ein analoger EQ: Low = Wärme, Präsenz = Biss, Air = Glanz. Absenkungen bleiben sauber.");
            enum_select(ui, setter, &p.tone_analog_type, "Klang");
        }
        Module::Double => {
            kn!(p.dbl_amount, "Amount");
            kn!(p.dbl_width, "Width");
            kn!(p.dbl_delay, "Delay");
            kn!(p.dbl_detune, "Detune");
        }
        // its two rows come from `fx_section`
        Module::Fx => {}
        Module::Delay => {
            enum_select(ui, setter, &p.dly_sync, "Sync");
            enum_select(ui, setter, &p.dly_mode, "Modus");
            kn!(p.dly_time, "Time (frei)");
            kn!(p.dly_feedback, "Feedback");
            kn!(p.dly_mix, "Mix");
            bool_cell(ui, setter, &p.dly_pingpong, "Ping-Pong");
            ui.end_row();
            kn!(p.dly_hpf, "Low Cut");
            kn!(p.dly_lpf, "High Cut");
            kn!(p.dly_duck, "Ducking");
            knob(ui, setter, &p.dly_throw, "Throw", on, DETAIL_KNOB, KnobLabel::Always)
                .on_hover_text("Am Ende jeder Phrase kommen die Echos frei und hallen länger nach. 0 % = aus.");
            knob_with(ui, setter, &p.dly_throw_beats, "Throw-Länge", on, DETAIL_KNOB, KnobLabel::Always, Some(&beats_text))
                .on_hover_text("Wie lange ein Throw am Phrasenende dauert. Gilt auch für den Throw im Hall.");
            bool_cell(ui, setter, &p.dly_throw_now, "Throw jetzt")
                .on_hover_text("Nur was du singst, solange das an ist, fliegt ins Echo – auch wenn das Delay aus ist. Zum Automatisieren: einmal klicken, dann in FL Tools › Last tweaked › Create automation clip.");
        }
        Module::Hall => {
            kn!(p.rev_size, "Size");
            kn!(p.rev_decay, "Decay");
            kn!(p.rev_predelay, "Pre-Delay");
            kn!(p.rev_damp, "Damping");
            kn!(p.rev_hpf, "Low Cut");
            ui.end_row();
            kn!(p.rev_width, "Width");
            kn!(p.rev_duck, "Ducking");
            kn!(p.rev_mix, "Mix");
            knob(ui, setter, &p.rev_throw, "Throw", on, DETAIL_KNOB, KnobLabel::Always)
                .on_hover_text("Am Ende jeder Phrase wird der Hall frei und länger. Die Länge kommt vom Delay (Throw-Länge).");
        }
        Module::Limiter => {
            kn!(p.lim_drive, "Drive");
            kn!(p.lim_ceiling, "Ceiling");
            kn!(p.lim_release, "Release");
        }
    }
}

/// Width of `n` cells of the settings windows (a knob is one cell, a dropdown two), 4 apart.
fn cols(n: usize) -> f32 {
    n as f32 * (CELL_W + CELL_GAP) - CELL_GAP
}

/// Cells in the widest row of `detail_controls`.
fn detail_cols(m: Module) -> usize {
    match m {
        Module::DeEss | Module::Double => 4,
        Module::Gate | Module::Tune | Module::Fet | Module::Opto => 6,
        Module::Eq | Module::Sat => 7,
        Module::Fx | Module::Delay => 8,
        Module::Tone => 10,
        Module::Hall => 5,
        Module::Limiter => 3,
    }
}

/// Knobs in the settings windows.
const DETAIL_KNOB: f32 = 46.0;
const CELL_W: f32 = DETAIL_KNOB + 26.0;
const CELL_GAP: f32 = 4.0;
/// Height of a knob cell with KnobLabel::Always, so everything else lines up with the knobs.
const DETAIL_CELL_H: f32 = DETAIL_KNOB + 5.0 + 31.0;

/// An empty cell of the settings grid, `n` columns wide.
fn grid_cell(ui: &mut Ui, n: usize) -> Rect {
    ui.allocate_exact_size(vec2(cols(n), DETAIL_CELL_H), Sense::hover()).0
}

/// A control of the given size where a knob would sit in `cell`.
fn cell_control<R>(ui: &mut Ui, cell: Rect, size: egui::Vec2, add: impl FnOnce(&mut Ui) -> R) -> R {
    let at = Rect::from_center_size(pos2(cell.center().x, cell.top() + DETAIL_KNOB * 0.5), size);
    // a child, not a scope: the cell is allocated already
    add(&mut ui.new_child(UiBuilder::new().max_rect(at).layout(Layout::top_down(Align::Center))))
}

/// The name of a cell, on one line with the names of the knobs.
fn cell_label(ui: &Ui, cell: Rect, text: &str, font: egui::FontId, color: Color32) {
    ui.painter().text(pos2(cell.center().x, cell.top() + DETAIL_KNOB + KNOB_NAME_DY), Align2::CENTER_CENTER, text, font, color);
}

/// Dropdown for an enum parameter. The key ("C#") takes one cell, everything else two.
fn enum_select<T: Enum + PartialEq + 'static>(ui: &mut Ui, setter: &ParamSetter, p: &EnumParam<T>, label: &str) -> Option<T> {
    let variants = T::variants();
    let cur = p.value().to_index();
    let mut sel = cur;
    let cell = grid_cell(ui, select_cols(variants));
    let w = cell.width() - 2.0;
    let h = ui.text_style_height(&egui::TextStyle::Button) + 2.0 * ui.spacing().button_padding.y;
    cell_control(ui, cell, vec2(w, h), |ui| {
        egui::ComboBox::from_id_salt(("enum", label, p.name()))
            .height(440.0)
            .selected_text(variants[cur])
            .width(w)
            .truncate()
            .show_ui(ui, |ui| {
                for (i, name) in variants.iter().enumerate() {
                    ui.selectable_value(&mut sel, i, *name);
                }
            });
    });
    cell_label(ui, cell, label, body(12.0), TEXT_DIM);
    if sel == cur {
        return None;
    }
    setter.begin_set_parameter(p);
    setter.set_parameter(p, T::from_index(sel));
    setter.end_set_parameter(p);
    Some(T::from_index(sel))
}

/// Cells of a dropdown with these entries.
fn select_cols(variants: &[&str]) -> usize {
    if variants.iter().all(|v| v.len() <= 2) {
        1
    } else {
        2
    }
}

/// The EQ of the mic profile on a small display, 40 Hz to 18 kHz, ±8 dB.
fn mic_curve(ui: &mut Ui, m: &MicCurve) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 96.0), Sense::hover());
    let painter = ui.painter_at(r);
    painter.rect_filled(r, 6.0, LCD);
    let x_of = |f: f32| r.left() + 6.0 + (r.width() - 12.0) * (f / 40.0).ln() / (18_000.0f32 / 40.0).ln();
    let y_of = |db: f32| r.center().y - 4.0 - db.clamp(-8.0, 8.0) / 8.0 * (r.height() * 0.5 - 12.0);
    painter.hline(r.x_range(), y_of(0.0), egui::Stroke::new(1.0, LCD_FAINT));
    for (f, label) in [(100.0, "100"), (300.0, "300"), (1000.0, "1k"), (3000.0, "3k"), (10_000.0, "10k")] {
        painter.vline(x_of(f), r.y_range(), egui::Stroke::new(1.0, LCD_LINE));
        painter.text(pos2(x_of(f), r.bottom() - 7.0), Align2::CENTER_CENTER, label, lcd_font(14.0), LCD_DIM);
    }
    let n = 110;
    let pts: Vec<egui::Pos2> = (0..=n)
        .map(|i| {
            let f = 40.0 * (18_000.0f32 / 40.0).powf(i as f32 / n as f32);
            pos2(x_of(f), y_of(m.response_db(f)))
        })
        .collect();
    painter.add(egui::Shape::line(pts, egui::Stroke::new(2.0, if m.on { LCD_INK } else { LCD_FAINT })));
}

/// What an effect does, and the names of its two character controls.
fn fx_labels(k: FxType) -> (&'static str, &'static str, &'static str) {
    match k {
        FxType::Chorus => ("Macht die Stimme weich und breit, wie mehrere Sänger.", "Stärke", "Dichte"),
        FxType::Flanger => ("Zieht metallisch durch die Stimme, wie ein Düsenjet.", "Stärke", "Feedback"),
        FxType::Phaser => ("Weiches, kreisendes Wabern.", "Stärke", "Feedback"),
        FxType::Wobble => ("Die Tonhöhe eiert im Takt, wie eine alte Kassette.", "Stärke", "Stereo"),
        FxType::AutoPan => ("Die Stimme wandert im Takt zwischen links und rechts.", "Stärke", "Härte"),
        FxType::Tremolo => ("Hackt die Lautstärke im Takt (hart = Trance-Gate).", "Stärke", "Härte"),
        FxType::Stutter => ("Wiederholt kurze Stücke im Takt. Am besten nur für einzelne Wörter automatisieren.", "Anzahl", "Ausklang"),
        FxType::Sweep => ("Ein Filter geht im Takt zu und wieder auf.", "Stärke", "Resonanz"),
        FxType::Phone => ("Klingt wie durchs Telefon oder Radio.", "Stärke", "Dreck"),
        FxType::Robot => ("Metallische Maschinenstimme.", "Stärke", "Tonhöhe"),
        FxType::Ott => ("Zieht Leises hoch und drückt Lautes runter: dicht, hell und nah.", "Stärke", "Helligkeit"),
        FxType::TapeStop => ("Bremst die Stimme bis zum Stillstand, dann stumm bis zum Ausschalten. Zum Automatisieren.", "Tiefe", "Kurve"),
    }
}

/// The two effect units: type, tempo and three knobs each.
fn fx_section(ui: &mut Ui, setter: &ParamSetter, p: &VoxParams) {
    let units = [
        ("1", &p.fx1_on, &p.fx1_type, &p.fx1_rate, &p.fx1_amount, &p.fx1_color, &p.fx1_mix),
        ("2", &p.fx2_on, &p.fx2_type, &p.fx2_rate, &p.fx2_amount, &p.fx2_color, &p.fx2_mix),
    ];
    for (n, on_p, kind_p, rate_p, amount_p, color_p, mix_p) in units {
        let on = on_p.value();
        let kind = kind_p.value();
        let (what, amount, color) = fx_labels(kind);
        if n == "2" {
            ui.add_space(4.0);
            ui.separator();
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(CELL_GAP, 0.0);
            let cell = grid_cell(ui, 1);
            let size = vec2(34.0, 22.0);
            cell_control(ui, cell, size, |ui| switch(ui, setter, on_p, size));
            cell_label(ui, cell, &format!("FX {n}"), bold(12.0), if on { TEXT } else { TEXT_DIM });
            if let Some(k) = enum_select(ui, setter, kind_p, "Effekt") {
                // a picked effect starts at values that suit it
                let s = k.start();
                setter.begin_set_parameter(rate_p);
                setter.set_parameter(rate_p, s.rate);
                setter.end_set_parameter(rate_p);
                for (param, v) in [(amount_p, s.amount_pct), (color_p, s.color_pct), (mix_p, s.mix_pct)] {
                    setter.begin_set_parameter(param);
                    setter.set_parameter(param, v);
                    setter.end_set_parameter(param);
                }
            }
            ui.add_enabled_ui(kind.uses_rate(), |ui| {
                enum_select(ui, setter, rate_p, "Tempo");
            });
            knob(ui, setter, amount_p, amount, on, DETAIL_KNOB, KnobLabel::Always);
            knob(ui, setter, color_p, color, on, DETAIL_KNOB, KnobLabel::Always);
            knob(ui, setter, mix_p, "Mix", on, DETAIL_KNOB, KnobLabel::Always);
        });
        ui.label(RichText::new(what).font(body(12.0)).color(TEXT_DIM));
    }
}

const FX2_TIP: &str = "Zweiter Effekt, läuft nach dem ersten.";

/// On/off LED pill with a label. Returns the pill (for a tooltip).
fn bool_cell(ui: &mut Ui, setter: &ParamSetter, p: &BoolParam, label: &str) -> egui::Response {
    let cell = grid_cell(ui, 1);
    let size = vec2(40.0, 24.0);
    let r = cell_control(ui, cell, size, |ui| switch(ui, setter, p, size));
    cell_label(ui, cell, label, body(12.0), TEXT_DIM);
    r
}

/// A cell with a row number ("1", "2").
fn row_tag(ui: &mut Ui, text: &str) {
    let r = grid_cell(ui, 1);
    ui.painter().text(pos2(r.center().x, r.top() + DETAIL_KNOB * 0.5), Align2::CENTER_CENTER, text, bold(16.0), TEXT_FAINT);
}

/// Height of a row with buttons or text fields in the windows.
const ROW_H: f32 = 30.0;

/// A row with everything centred in it. (`ui.horizontal` starts at the height of the text; a
/// taller button after it hangs down.)
fn row<R>(ui: &mut Ui, h: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.allocate_ui_with_layout(vec2(ui.available_width(), h), Layout::left_to_right(Align::Center), add).inner
}

/// A live value on a small LCD (the sung note, the delay in ms, the gain ride).
fn lcd_value(ui: &mut Ui, text: &str) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), lcd_font(19.0), LCD_INK);
    let (r, resp) = ui.allocate_exact_size(vec2(galley.size().x + 14.0, 22.0), Sense::hover());
    ui.painter().rect_filled(r, egui::CornerRadius::same(4), LCD);
    ui.painter().galley(r.center() - galley.size() * 0.5, galley, LCD_INK);
    resp
}

/// The Stack in the Double window: own on/off, two layers, the shared settings.
fn stack_section(ui: &mut Ui, setter: &ParamSetter, p: &VoxParams) {
    let on = p.stk_on.value();
    ui.add_space(6.0);
    ui.separator();
    ui.horizontal(|ui| {
        switch(ui, setter, &p.stk_on, vec2(34.0, 22.0));
        ui.label(RichText::new("Stack").font(bold(14.0)).color(if on { TEXT } else { TEXT_DIM }));
    })
    .response
    .on_hover_text(STACK_TIP);
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(CELL_GAP, 10.0);
        for (n, semi, level, pan) in [("1", &p.stk1_semi, &p.stk1_level, &p.stk1_pan), ("2", &p.stk2_semi, &p.stk2_level, &p.stk2_pan)] {
            row_tag(ui, n);
            knob_with(ui, setter, semi, "Intervall", on, DETAIL_KNOB, KnobLabel::Always, Some(&semi_text)).on_hover_text("Halbtöne: +12 = Oktave hoch, +7 = Quinte, −12 = Oktave tief");
            knob(ui, setter, level, "Lautstärke", on, DETAIL_KNOB, KnobLabel::Always).on_hover_text("0 % = Stimme aus");
            knob_with(ui, setter, pan, "Panorama", on, DETAIL_KNOB, KnobLabel::Always, Some(&pan_text));
            ui.end_row();
        }
        bool_cell(ui, setter, &p.stk_in_key, "In Tonart").on_hover_text("Mit Tune an: Die Intervalle bleiben in Tonart und Skala, eine Terz wird groß oder klein, wie es passt.");
        knob(ui, setter, &p.stk_hpf, "Low Cut", on, DETAIL_KNOB, KnobLabel::Always);
        knob(ui, setter, &p.stk_lpf, "High Cut", on, DETAIL_KNOB, KnobLabel::Always);
        knob(ui, setter, &p.stk_spread, "Spread", on, DETAIL_KNOB, KnobLabel::Always).on_hover_text("Kleiner Zeitversatz zwischen den Stimmen: lockerer und breiter.");
        // without a scale "In Tonart" has nothing to snap to; octaves always fit
        let odd = |semi: &nice_plug::prelude::FloatParam, level: &nice_plug::prelude::FloatParam| level.value() > 0.0 && semi.value().round() as i32 % 12 != 0;
        if on && p.stk_in_key.value() && p.tune_scale.value() == Scale::Chromatic && (odd(&p.stk1_semi, &p.stk1_level) || odd(&p.stk2_semi, &p.stk2_level)) {
            ui.end_row();
            ui.label(RichText::new("Für saubere Quinten: Tonart im Tune-Modul setzen.").color(CANDY));
        }
    });
}

/// Smooth (resonance suppressor) in the Tone & Air window: own on/off, two knobs, the live cut.
fn smooth_section(ui: &mut Ui, setter: &ParamSetter, p: &VoxParams, sh: &Shared) {
    let cut_db = sh.sm_gr.load(Ordering::Relaxed);
    let on = p.sm_on.value();
    ui.add_space(6.0);
    ui.separator();
    ui.horizontal(|ui| {
        switch(ui, setter, &p.sm_on, vec2(34.0, 22.0));
        ui.label(RichText::new("Smooth").font(bold(14.0)).color(if on { TEXT } else { TEXT_DIM })).on_hover_text(SMOOTH_TIP);
        if on {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                lcd_value(ui, &format!("{} dB", db_text(if cut_db < 0.05 { 0.0 } else { -cut_db })))
                    .on_hover_text("So stark senkt Smooth die schärfste Stelle gerade ab.");
            });
        }
    });
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = vec2(CELL_GAP, 10.0);
        knob(ui, setter, &p.sm_amount, "Stärke", on, DETAIL_KNOB, KnobLabel::Always).on_hover_text("Wie viel von einer scharfen Stelle weggenommen wird (bis 12 dB).");
        knob(ui, setter, &p.sm_sens, "Empfindlich", on, DETAIL_KNOB, KnobLabel::Always).on_hover_text("Höher = greift schon bei kleinen Spitzen ein. Klingt es dumpf, runterdrehen.");
        let mut listen = on && sh.sm_listen.load(Ordering::Relaxed);
        let cell = grid_cell(ui, 2);
        let size = vec2(cell.width() - 6.0, 26.0);
        cell_control(ui, cell, size, |ui| {
            let (rect, resp) = ui.allocate_exact_size(size, if on { Sense::click() } else { Sense::hover() });
            let resp = resp.on_hover_text("Nur das hören, was Smooth wegnimmt. So stellen: Man hört Pfeifen und Zischen, aber kaum Worte. Geht aus, wenn du das Fenster schließt.");
            if resp.clicked() {
                listen = !listen;
            }
            led_text_pill(ui.painter(), rect, listen, WINDOW, resp.hovered(), "Entferntes hören");
        });
        sh.sm_listen.store(listen, Ordering::Relaxed);
    });
}

const SMOOTH_TIP: &str = "Smooth: zähmt scharfe, pfeifende Stellen automatisch, nur solange sie herausstechen.";

const STACK_TIP: &str = "Stack: bis zu zwei gepitchte Kopien deiner Stimme dazu (Oktave, Quinte, Harmonie).";

/// Tooltip for the beat meter: whether the host delivers the sidechain and whether a beat arrives.
/// `probe` is this instance's `Shared::sidechain_probe`.
fn sidechain_tip(probe: i32, peak: f32) -> String {
    const FIX: &str = "Im FL-Plugin-Fenster (Zahnrad oben links) › Processing: „Process inactive inputs and outputs“ einschalten.";
    match probe {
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

/// Key and scale for the Tune module's display.
fn tune_tag(key: Key, scale: Scale) -> String {
    let s = match scale {
        Scale::Chromatic => return "Chromatisch".into(),
        Scale::Major | Scale::Minor => return key_label(key.index(), scale == Scale::Minor),
        Scale::HarmonicMinor => "harm. Moll",
        Scale::MajorPentatonic => "Dur pent.",
        Scale::MinorPentatonic => "Moll pent.",
        Scale::Dorian => "Dorisch",
        Scale::Phrygian => "Phrygisch",
        Scale::Mixolydian => "Mixolydisch",
        Scale::Blues => "Blues",
    };
    format!("{} {s}", NOTE_NAMES[key.index()])
}

// Knob texts of the new controls (decimal comma, ASCII minus like the other knobs).

/// Tune reference: "+5 ct", "0 ct", "-28 ct".
fn cents_text(c: f32) -> String {
    match c.round() as i32 {
        0 => "0 ct".into(),
        n => format!("{n:+} ct"),
    }
}

/// Stack interval in semitones: "+12", "0", "-5".
fn semi_text(v: f32) -> String {
    match v.round() as i32 {
        0 => "0".into(),
        n => format!("{n:+}"),
    }
}

/// Panorama: "L 50", "Mitte", "R 30".
fn pan_text(v: f32) -> String {
    match v.round() as i32 {
        0 => "Mitte".into(),
        n if n < 0 => format!("L {}", -n),
        n => format!("R {n}"),
    }
}

/// Saturation tone: "Aus" at the top (the DSP's filter is off from 19,5 kHz), else "8,5 kHz".
fn tone_text(hz: f32) -> String {
    if hz >= 19_500.0 {
        "Aus".into()
    } else {
        de_decimal(&format!("{:.1} kHz", hz / 1000.0))
    }
}

/// Throw length in beats: "1 Beat", "0,5 Beats", "2,25 Beats".
fn beats_text(b: f32) -> String {
    match trim_num(b, 2).as_str() {
        "1" => "1 Beat".into(),
        n => format!("{n} Beats"),
    }
}

/// Bit depth: "8 Bit", "7,5 Bit".
fn bits_text(b: f32) -> String {
    format!("{} Bit", trim_num(b, 1))
}

/// At most `digits` decimals without trailing zeros, decimal comma: 2.50 -> "2,5".
fn trim_num(v: f32, digits: usize) -> String {
    let s = format!("{v:.digits$}");
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.') } else { s.as_str() };
    de_decimal(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AnalogType, DelayMode, DelaySync, FxRate, Slope};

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
    fn knob_texts_of_the_new_controls() {
        assert_eq!((cents_text(5.2), cents_text(-0.3), cents_text(-28.0)), ("+5 ct".into(), "0 ct".into(), "-28 ct".into()));
        assert_eq!((semi_text(12.0), semi_text(0.0), semi_text(-5.0)), ("+12".into(), "0".into(), "-5".into()));
        assert_eq!((pan_text(-50.0), pan_text(0.4), pan_text(30.0)), ("L 50".into(), "Mitte".into(), "R 30".into()));
        assert_eq!((tone_text(20_000.0), tone_text(8_500.0)), ("Aus".into(), "8,5 kHz".into()));
        assert_eq!((beats_text(1.0), beats_text(0.5), beats_text(2.25), beats_text(4.0)), ("1 Beat".into(), "0,5 Beats".into(), "2,25 Beats".into(), "4 Beats".into()));
        assert_eq!((bits_text(8.0), bits_text(7.5)), ("8 Bit".into(), "7,5 Bit".into()));
        // "Aus" exactly at the top of the range
        assert_eq!(tone_text(ranges::SAT_TONE.max), "Aus");
        assert_ne!(tone_text(ranges::SAT_TONE.min), "Aus");
    }

    #[test]
    fn analysis_key_names_scale_and_tuning() {
        assert_eq!(key_text(9, Scale::Minor), "A-Moll");
        assert_eq!(key_text(0, Scale::Major), "C-Dur");
        assert_eq!(key_text(9, Scale::HarmonicMinor), "A harm. Moll");
        assert_eq!(key_text(21, Scale::Dorian), "A Dorisch");
        assert_eq!(tuning_note(Some(-28.0)), ", Stimmton −28 ct");
        assert_eq!(tuning_note(None), "");
    }

    #[test]
    fn applied_chain_warnings() {
        assert_eq!(removed_note(&[]), None);
        assert_eq!(removed_note(&["Soothe2".into(), "Pro-Q 3".into()]).unwrap(), "Nicht in „Meine Plugins“, weggelassen: Soothe2, Pro-Q 3");
    }

    #[test]
    fn help_covers_the_new_features_briefly() {
        for t in ["REC", "Stimmton", "Tipps", "Mikro-Profil", "Effekte", "Stack", "Smooth", "Auto-Level", "Throw", "Fuzz", "De-Breath"] {
            let i = help_index(t).unwrap_or_else(|| panic!("help section {t}"));
            assert!(HELP[i].1.len() <= 3, "{t}: at most 3 lines");
        }
        let lat = help_index("Latenz").unwrap();
        assert!(HELP[lat].1[0].contains("46 ms") && HELP[lat].1[0].contains("14 ms"));
    }

    /// Feeds `secs` of frames at 30 fps with a peak level of `peak_db` after `gain_db` input gain.
    fn feed(w: &mut LevelWatch, peak_db: f32, gain_db: f32, secs: f32) {
        for _ in 0..(secs * 30.0) as usize {
            w.last = Some(Instant::now() - Duration::from_millis(33));
            w.update(10f32.powf(peak_db / 20.0), gain_db);
        }
    }

    #[test]
    fn level_light_waits_and_follows_the_input_knob() {
        let mut w = LevelWatch::default();
        // peaks around -38 dBFS: a voice far too quiet
        feed(&mut w, -38.0, 0.0, 2.0);
        assert!(w.warning().is_none(), "not after two seconds");
        feed(&mut w, -38.0, 0.0, 5.0);
        let rms = w.warning().expect("too quiet for a while");
        assert!((rms - (-38.0 - VOICE_CREST_DB)).abs() < 0.5, "rms {rms}");
        // a click sets the gain for -18 dBFS: the meter (after the gain) follows, the light goes out
        let gain = LEVEL_TARGET - rms;
        feed(&mut w, -38.0 + gain, gain, 0.1);
        assert!(w.warning().is_none());
        assert!((w.rms().unwrap() - LEVEL_TARGET).abs() < 0.5);
        // silence is not "too quiet"
        let mut s = LevelWatch::default();
        feed(&mut s, -90.0, 0.0, 10.0);
        assert!(s.warning().is_none());
    }

    #[test]
    fn dropdown_entries_fit_on_one_line() {
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        theme::apply_visuals(&ctx);
        let entries = [
            Key::variants(),
            Scale::variants(),
            Slope::variants(),
            AnalogType::variants(),
            SatType::variants(),
            DelaySync::variants(),
            DelayMode::variants(),
            FxType::variants(),
            FxRate::variants(),
        ];
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            let font = egui::TextStyle::Button.resolve(ui.style());
            let sp = ui.spacing();
            // the button's padding and the arrow
            let extra = 2.0 * sp.button_padding.x + sp.icon_spacing + sp.icon_width;
            for list in entries {
                let room = cols(select_cols(list)) - 2.0 - extra;
                for name in list {
                    let w = text_width(ui.painter(), name, &font);
                    assert!(w <= room, "{name}: {w} px, room for {room}");
                }
            }
        });
    }

    #[test]
    fn short_preset_lists_share_a_column() {
        assert_eq!(preset_columns(&[9, 12, 7, 3, 1, 1]), [0..1, 1..2, 2..3, 3..6]);
        // full: the next one starts a new column
        assert_eq!(preset_columns(&[3, 3, 3]), [0..2, 2..3]);
        assert_eq!(preset_columns(&[1, 9, 1]), [0..1, 1..2, 2..3]);
        assert!(preset_columns(&[]).is_empty());
    }

    #[test]
    fn german_numbers_and_plurals() {
        assert_eq!(db_text(3.46), "+3,5");
        assert_eq!(db_text(-2.0), "−2,0");
        assert_eq!(plugin_count(1), "1 Plugin");
        assert_eq!(plugin_count(0), "0 Plugins");
        assert_eq!(undo_text("Knot Me"), "Zurück zu „Knot Me“");
    }

    #[test]
    fn beat_check_links_to_its_help_section() {
        let i = help_index("Beat verbinden").expect("section");
        assert!(HELP[i].1.iter().any(|l| l.contains("Beat?")));
    }
}

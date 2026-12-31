//! The plugin window in the "Clear Grape" look: header with the preset LCD, the AI prompt
//! line, one row of thirteen identical modules in signal order (each with its three main
//! knobs; a click on the name opens all settings), and meters, spectrum and analysis at the
//! bottom. Everything explanatory lives in the help window.

mod analysis;
mod chain;
mod detail;
mod editor;
mod header;
mod help;
mod info;
mod level;
mod mic_profile;
mod preset_menu;
mod rack;
mod settings;
mod slots;
mod status;
mod text;
mod widgets;

pub use editor::{create, VoxEditor};

use self::chain::{Applied, Snap};
use self::editor::WindowGeom;
use self::level::LevelWatch;
use self::preset_menu::SaveDialog;
use self::rack::Module;
use self::status::{Status, StatusKind};
use self::widgets::tame_focus;
use crate::ai::{AiJob, Config};
use crate::dsp::analyzer::AnalysisResult;
use crate::host::scan;
use crate::model::Settings;
use crate::params::VoxParams;
use crate::spectrum::SpectrumView;
use crate::theme;
use crate::user_presets::{self, UserPreset};
use crate::{presets, Shared};
use egui::{pos2, vec2, Rect, Ui};
use nice_plug::context::gui::GuiContext;
use nice_plug_egui::{KeyCapture, NiceEguiApp};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const WIDTH: f64 = 1120.0;

pub const HEIGHT: f64 = 720.0;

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

    /// Whether the host is running the plugin (FL stops calling it on a disabled or bypassed
    /// track, and with "smart disable").
    fn audio_alive(&self) -> bool {
        self.tick_seen.1.elapsed() < Duration::from_millis(500)
    }
}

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

    /// Opens a panel in place of the open one, or closes it.
    fn toggle_panel(&mut self, p: Panel) {
        self.panel = (self.panel != Some(p)).then_some(p);
        if self.panel == Some(Panel::Mic) {
            // another VoxChain may have saved a profile meanwhile
            self.config = Config::load();
        }
    }
}

const CLIPBOARD_EMPTY: &str = "Zwischenablage ist leer.";

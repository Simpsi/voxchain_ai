//! VoxChain AI — all-in-one vocal chain plugin with an AI mix assistant.

pub mod ai;
pub mod dsp;
pub mod gui;
pub mod host;
pub mod model;
pub mod params;
pub mod plugins;
pub mod presets;
pub mod spectrum;
pub mod theme;
pub mod user_presets;

use atomic_float::AtomicF32;
use dsp::analyzer::AnalysisResult;
use dsp::VoxDsp;
use nice_plug::prelude::*;
use nice_plug_egui::{EguiEditorState, RepaintNotifier};
use params::VoxParams;
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::Arc;

pub const ANALYSIS_NONE: u8 = 0;
pub const ANALYSIS_START: u8 = 1;
pub const ANALYSIS_STOP: u8 = 2;

/// Lock-free state shared between the audio thread and the GUI.
pub struct Shared {
    pub in_peak: AtomicF32,
    pub out_peak: AtomicF32,
    pub beat_peak: AtomicF32,
    pub analysis_beat_seconds: AtomicF32,
    pub gate_gr: AtomicF32,
    pub ds_gr: AtomicF32,
    pub c1_gr: AtomicF32,
    pub c2_gr: AtomicF32,
    pub lim_gr: AtomicF32,
    pub tune_note: AtomicF32,
    pub tune_cents: AtomicF32,
    pub tune_voiced: AtomicBool,
    pub tempo: AtomicF32,
    pub sample_rate: AtomicF32,
    pub latency: AtomicU32,
    pub analysis_cmd: AtomicU8,
    pub analysis_running: AtomicBool,
    pub analysis_progress: AtomicF32,
    pub analysis_seconds: AtomicF32,
    pub analysis_result: Mutex<Option<AnalysisResult>>,
    pub playing: AtomicBool,
    /// output and beat samples for the live spectrum (only written while the editor is open)
    pub scope: spectrum::Scope,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            in_peak: AtomicF32::new(0.0),
            out_peak: AtomicF32::new(0.0),
            beat_peak: AtomicF32::new(0.0),
            analysis_beat_seconds: AtomicF32::new(0.0),
            gate_gr: AtomicF32::new(0.0),
            ds_gr: AtomicF32::new(0.0),
            c1_gr: AtomicF32::new(0.0),
            c2_gr: AtomicF32::new(0.0),
            lim_gr: AtomicF32::new(0.0),
            tune_note: AtomicF32::new(0.0),
            tune_cents: AtomicF32::new(0.0),
            tune_voiced: AtomicBool::new(false),
            tempo: AtomicF32::new(120.0),
            sample_rate: AtomicF32::new(44100.0),
            latency: AtomicU32::new(0),
            analysis_cmd: AtomicU8::new(ANALYSIS_NONE),
            analysis_running: AtomicBool::new(false),
            analysis_progress: AtomicF32::new(0.0),
            analysis_seconds: AtomicF32::new(0.0),
            analysis_result: Mutex::new(None),
            playing: AtomicBool::new(false),
            scope: spectrum::Scope::default(),
        }
    }
}

pub struct VoxChain {
    params: Arc<VoxParams>,
    shared: Arc<Shared>,
    dsp: Option<VoxDsp>,
    reported_latency: u32,
    /// meter state at the last repaint request (only repaint when something visible changed)
    last_meters: [i16; 12],
    repaint_wait: u32,
    editor_state: Arc<EguiEditorState>,
    repaint: RepaintNotifier,
    job: ai::AiJob,
    /// per-block scratch for the staged chain (vocal in, mono, stereo, slot copies)
    scratch: Box<Scratch>,
    /// test hook (VOXCHAIN_TEST_BEAT_THRU): add the sidechain to the output, so a host test can
    /// check that the beat arrives through the VST3 interface
    beat_thru: bool,
}

struct Scratch {
    vin: [f32; BLOCK],
    mono: [f32; BLOCK],
    l: [f32; BLOCK],
    r: [f32; BLOCK],
    beat: [(f32, f32); BLOCK],
    /// mono output and beat for the spectrum
    scope_v: [f32; BLOCK],
    scope_b: [f32; BLOCK],
}

impl Default for Scratch {
    fn default() -> Self {
        Scratch {
            vin: [0.0; BLOCK],
            mono: [0.0; BLOCK],
            l: [0.0; BLOCK],
            r: [0.0; BLOCK],
            beat: [(0.0, 0.0); BLOCK],
            scope_v: [0.0; BLOCK],
            scope_b: [0.0; BLOCK],
        }
    }
}

impl Default for VoxChain {
    fn default() -> Self {
        Self {
            params: Arc::new(VoxParams::default()),
            shared: Arc::new(Shared::default()),
            dsp: None,
            reported_latency: 0,
            editor_state: EguiEditorState::from_size(
                nice_plug::editor::dpi::LogicalSize::new(gui::WIDTH, gui::HEIGHT),
                ai::Config::load_zoom(),
            ),
            repaint: RepaintNotifier::new(),
            job: ai::AiJob::default(),
            scratch: Box::default(),
            last_meters: [i16::MIN; 12],
            repaint_wait: 0,
            beat_thru: std::env::var_os("VOXCHAIN_TEST_BEAT_THRU").is_some(),
        }
    }
}

pub(crate) const BLOCK: usize = 64;

/// Mono slot positions: the vocal goes in on both channels and comes back summed.
fn run_mono_slots(slots: &host::HostSlots, pos: host::SlotPos, sc: &mut Scratch, len: usize, t: &host::Transport, offset: usize) {
    if !slots.active_at(pos) {
        return;
    }
    sc.l[..len].copy_from_slice(&sc.mono[..len]);
    sc.r[..len].copy_from_slice(&sc.mono[..len]);
    slots.process(pos, &mut sc.l[..len], &mut sc.r[..len], t, offset);
    for k in 0..len {
        sc.mono[k] = 0.5 * (sc.l[k] + sc.r[k]);
    }
}

impl Plugin for VoxChain {
    const NAME: &'static str = "VoxChain AI";
    const VENDOR: &'static str = "VoxChain";
    const URL: &'static str = "";
    const EMAIL: &'static str = "";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[
        AudioIOLayout {
            main_input_channels: NonZeroU32::new(2),
            main_output_channels: NonZeroU32::new(2),
            aux_input_ports: &[new_nonzero_u32(2)],
            names: PortNames {
                layout: Some("Stereo + Beat Sidechain"),
                main_input: Some("Vocal"),
                main_output: Some("Output"),
                aux_inputs: &["Beat (Sidechain)"],
                aux_outputs: &[],
            },
            ..AudioIOLayout::const_default()
        },
        // VST3 hosts expect a fixed number of busses, so the sidechain stays in every layout
        // (a layout without it let a host's main-only request drop the beat input)
        AudioIOLayout {
            main_input_channels: NonZeroU32::new(1),
            main_output_channels: NonZeroU32::new(2),
            aux_input_ports: &[new_nonzero_u32(2)],
            names: PortNames {
                layout: Some("Mono + Beat Sidechain"),
                main_input: Some("Vocal"),
                main_output: Some("Output"),
                aux_inputs: &["Beat (Sidechain)"],
                aux_outputs: &[],
            },
            ..AudioIOLayout::const_default()
        },
    ];

    type Editor = gui::VoxEditor;
    type SysExMessage = ();
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Self::Editor> {
        gui::create(
            self.params.clone(),
            self.shared.clone(),
            self.editor_state.clone(),
            self.repaint.clone(),
            self.job.clone(),
        )
    }

    fn activate(
        &mut self,
        _audio_io_layout: &AudioIOLayout,
        buffer_config: &BufferConfig,
        context: &mut impl ActivateContext<Self>,
    ) -> bool {
        let sr = buffer_config.sample_rate;
        self.shared.sample_rate.store(sr, Ordering::Relaxed);
        let needs_new = self.dsp.as_ref().map(|d| d.sample_rate() != sr).unwrap_or(true);
        if needs_new {
            self.dsp = Some(VoxDsp::new(sr));
        }
        self.params.slots.0.configure(sr as f64);
        let dsp = self.dsp.as_mut().unwrap();
        let s = self.params.settings();
        dsp.set(&s, 120.0);
        // settle the tune state immediately so the reported latency is right from the start
        let lat = dsp.pending_latency() as u32 + self.params.slots.0.latency();
        self.reported_latency = lat;
        context.set_latency_samples(lat);
        self.shared.latency.store(lat, Ordering::Relaxed);
        true
    }

    fn reset(&mut self) {
        if let Some(d) = self.dsp.as_mut() {
            d.reset();
        }
    }

    fn process(
        &mut self,
        buffer: &mut Buffer,
        aux: &mut AuxiliaryBuffers,
        context: &mut impl ProcessContext<Self>,
    ) -> ProcessStatus {
        let Some(dsp) = self.dsp.as_mut() else {
            return ProcessStatus::Normal;
        };
        let transport = context.transport();
        let tempo = transport.tempo.unwrap_or(120.0);
        self.shared.tempo.store(tempo as f32, Ordering::Relaxed);
        self.shared.playing.store(transport.playing, Ordering::Relaxed);

        // analysis commands from the GUI
        match self.shared.analysis_cmd.swap(ANALYSIS_NONE, Ordering::AcqRel) {
            ANALYSIS_START => dsp.analysis_start(self.params.in_gain.value(), self.params.out_gain.value()),
            ANALYSIS_STOP => dsp.analysis_stop(),
            _ => {}
        }

        let n = buffer.samples();
        let channels = buffer.as_slice();
        let n_ch = channels.len();
        // sidechain (beat) input, if the host provides one
        let beat: Option<&mut [&mut [f32]]> = aux.inputs.get_mut(0).map(|b| b.as_slice());
        let (beat_l, beat_r): (Option<&[f32]>, Option<&[f32]>) = match beat {
            Some(ch) if !ch.is_empty() => {
                let l: &[f32] = &*ch[0];
                let r: &[f32] = if ch.len() > 1 { &*ch[1] } else { &*ch[0] };
                (Some(l), Some(r))
            }
            _ => (None, None),
        };
        dsp.meters.in_peak = 0.0;
        dsp.meters.out_peak = 0.0;
        dsp.meters.beat_peak = 0.0;

        let slots = self.params.slots.0.clone();
        let host_t = host::Transport {
            sample_rate: self.shared.sample_rate.load(Ordering::Relaxed) as f64,
            tempo,
            playing: transport.playing,
            pos_samples: transport.pos_samples(),
            pos_beats: transport.pos_beats(),
            bar_start_beats: transport.bar_start_pos_beats(),
            time_sig: match (transport.time_sig_numerator, transport.time_sig_denominator) {
                (Some(a), Some(b)) => Some((a, b)),
                _ => None,
            },
        };
        let sc = &mut *self.scratch;
        let scope_on = self.editor_state.is_open();

        let mut start = 0;
        while start < n {
            let end = (start + BLOCK).min(n);
            let len = end - start;
            let s = self.params.settings();
            dsp.set(&s, tempo);

            // 1) input
            for k in 0..len {
                let i = start + k;
                let l = channels[0][i];
                let r = if n_ch > 1 { channels[1][i] } else { l };
                sc.beat[k] = match (beat_l, beat_r) {
                    (Some(bl), Some(br)) if i < bl.len() && i < br.len() => (bl[i], br[i]),
                    _ => (0.0, 0.0),
                };
                sc.vin[k] = dsp.stage_in(l, r, sc.beat[k]);
            }
            sc.mono[..len].copy_from_slice(&sc.vin[..len]);
            run_mono_slots(&slots, host::SlotPos::Pre, sc, len, &host_t, start);

            // 2) gate … tone
            for k in 0..len {
                sc.mono[k] = dsp.stage_mono(sc.mono[k]);
            }
            run_mono_slots(&slots, host::SlotPos::Mid, sc, len, &host_t, start);

            // 3) double, delay, reverb
            for k in 0..len {
                let (l, r) = dsp.stage_space(sc.mono[k]);
                sc.l[k] = l;
                sc.r[k] = r;
            }
            if slots.active_at(host::SlotPos::Post) {
                slots.process(host::SlotPos::Post, &mut sc.l[..len], &mut sc.r[..len], &host_t, start);
            }

            // 4) limiter, output
            for k in 0..len {
                let (mut ol, mut or) = dsp.stage_out(sc.l[k], sc.r[k], sc.vin[k], sc.beat[k]);
                if self.beat_thru {
                    ol += sc.beat[k].0;
                    or += sc.beat[k].1;
                }
                channels[0][start + k] = ol;
                if n_ch > 1 {
                    channels[1][start + k] = or;
                }
                sc.scope_v[k] = 0.5 * (ol + or);
                sc.scope_b[k] = 0.5 * (sc.beat[k].0 + sc.beat[k].1);
            }
            if scope_on {
                self.shared.scope.push(&sc.scope_v[..len], &sc.scope_b[..len]);
            }
            start = end;
        }

        // latency follows the tune switch
        let lat = dsp.latency() as u32 + slots.latency();
        if lat != self.reported_latency {
            self.reported_latency = lat;
            context.set_latency_samples(lat);
            self.shared.latency.store(lat, Ordering::Relaxed);
        }

        dsp.analysis_tick();

        // meters for the GUI
        dsp.update_meters();
        let m = dsp.meters;
        let sh = &self.shared;
        let decay = |a: &AtomicF32, v: f32| {
            let old = a.load(Ordering::Relaxed);
            a.store(v.max(old * 0.85), Ordering::Relaxed);
        };
        decay(&sh.in_peak, m.in_peak);
        decay(&sh.out_peak, m.out_peak);
        decay(&sh.beat_peak, m.beat_peak);
        sh.gate_gr.store(m.gate_gr, Ordering::Relaxed);
        sh.ds_gr.store(m.ds_gr, Ordering::Relaxed);
        sh.c1_gr.store(m.c1_gr, Ordering::Relaxed);
        sh.c2_gr.store(m.c2_gr, Ordering::Relaxed);
        sh.lim_gr.store(m.lim_gr, Ordering::Relaxed);
        sh.tune_note.store(m.tune_note, Ordering::Relaxed);
        sh.tune_cents.store(m.tune_cents, Ordering::Relaxed);
        sh.tune_voiced.store(m.tune_voiced, Ordering::Relaxed);

        // analysis progress / result
        let (prog, vsec, bsec) = dsp.analysis_progress();
        sh.analysis_running.store(dsp.analysis_active(), Ordering::Relaxed);
        sh.analysis_progress.store(prog, Ordering::Relaxed);
        sh.analysis_seconds.store(vsec, Ordering::Relaxed);
        sh.analysis_beat_seconds.store(bsec, Ordering::Relaxed);
        if dsp.analyzer.finished.is_some() {
            if let Some(mut slot) = sh.analysis_result.try_lock() {
                *slot = dsp.analyzer.finished.take();
            }
        }

        if self.editor_state.is_open() {
            // quantised meter state: 0.5 dB steps for levels, 0.25 dB for gain reduction
            let lvl = |a: &AtomicF32| (util::gain_to_db(a.load(Ordering::Relaxed)).max(-90.0) * 2.0) as i16;
            let gr = |a: &AtomicF32| (a.load(Ordering::Relaxed) * 4.0) as i16;
            let now = [
                lvl(&sh.in_peak),
                lvl(&sh.out_peak),
                lvl(&sh.beat_peak),
                gr(&sh.gate_gr),
                gr(&sh.ds_gr),
                gr(&sh.c1_gr),
                gr(&sh.c2_gr),
                gr(&sh.lim_gr),
                sh.tune_note.load(Ordering::Relaxed) as i16,
                (sh.tune_cents.load(Ordering::Relaxed) / 5.0) as i16,
                sh.tune_voiced.load(Ordering::Relaxed) as i16,
                (sh.analysis_progress.load(Ordering::Relaxed) * 200.0) as i16,
            ];
            // otherwise ~4 times a second (tempo, latency, slot changes)
            let slow = (0.25 * self.shared.sample_rate.load(Ordering::Relaxed) / n.max(1) as f32) as u32;
            self.repaint_wait += 1;
            if now != self.last_meters || self.repaint_wait >= slow.max(1) {
                self.last_meters = now;
                self.repaint_wait = 0;
                self.repaint.request_repaint();
            }
        }
        // Ask the host to keep calling us while the vocal track is silent: the beat on the sidechain,
        // the analysis, the meters and the delay/reverb tails all need it (FL Studio's "smart
        // disable" would otherwise pause the plugin as soon as the vocal stops)
        ProcessStatus::KeepAlive
    }
}

impl Vst3Plugin for VoxChain {
    const VST3_CLASS_ID: [u8; 16] = *b"VoxChainAI_Vocal";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[
        Vst3SubCategory::Fx,
        Vst3SubCategory::Dynamics,
        Vst3SubCategory::Eq,
    ];
}

nice_export_vst3!(VoxChain);

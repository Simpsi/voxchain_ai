//! VoxChain AI — all-in-one vocal chain plugin with an AI mix assistant.

pub mod ai;
pub mod check;
pub mod dsp;
pub mod gui;
pub mod host;
pub mod mic;
pub mod model;
pub mod params;
pub mod plugins;
pub mod presets;
pub mod spectrum;
pub mod theme;
pub mod user_presets;

use atomic_float::AtomicF32;
use dsp::analyzer::AnalysisSummary;
use dsp::{Voice, VoxDsp};
use nice_plug::plugin::ParamValue;
use nice_plug::prelude::*;
use nice_plug_egui::{EguiEditorState, RepaintNotifier};
use params::VoxParams;
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU8, Ordering};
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
    /// Auto-Level: current ride in dB (+ = turned up), 0 when off
    pub lvl_ride: AtomicF32,
    /// Smooth: deepest cut in dB (>= 0), 0 when off
    pub sm_gr: AtomicF32,
    /// Tone window: only what Smooth removes is let through (never with the editor closed)
    pub sm_listen: AtomicBool,
    pub tempo: AtomicF32,
    pub sample_rate: AtomicF32,
    pub latency: AtomicU32,
    /// what the host passed for this instance's sidechain in the last process call
    /// (`nice_plug::SIDECHAIN_*` or the channel count)
    pub sidechain_probe: AtomicI32,
    pub analysis_cmd: AtomicU8,
    pub analysis_running: AtomicBool,
    pub analysis_progress: AtomicF32,
    pub analysis_seconds: AtomicF32,
    /// the last finished analysis as plain data; the GUI turns it into an `AnalysisResult`
    /// (`AnalysisSummary::to_result`), so the audio thread never allocates or frees one
    pub analysis_result: Mutex<Option<AnalysisSummary>>,
    pub playing: AtomicBool,
    /// counts process() calls, so the GUI can tell whether the host is running the plugin
    pub process_ticks: AtomicU32,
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
            lvl_ride: AtomicF32::new(0.0),
            sm_gr: AtomicF32::new(0.0),
            sm_listen: AtomicBool::new(false),
            tempo: AtomicF32::new(120.0),
            sample_rate: AtomicF32::new(44100.0),
            latency: AtomicU32::new(0),
            sidechain_probe: AtomicI32::new(nice_plug::SIDECHAIN_UNKNOWN),
            analysis_cmd: AtomicU8::new(ANALYSIS_NONE),
            analysis_running: AtomicBool::new(false),
            analysis_progress: AtomicF32::new(0.0),
            analysis_seconds: AtomicF32::new(0.0),
            analysis_result: Mutex::new(None),
            playing: AtomicBool::new(false),
            process_ticks: AtomicU32::new(0),
            scope: spectrum::Scope::default(),
        }
    }
}

pub struct VoxChain {
    params: Arc<VoxParams>,
    shared: Arc<Shared>,
    dsp: Option<VoxDsp>,
    /// tells the host about latency changes once they settled
    latency_gate: LatencyGate,
    /// rendering/exporting: listening to Smooth never ends up in the file
    offline: bool,
    /// channels of the main (vocal) input in the current layout
    main_in_channels: usize,
    /// the host's reset right after activate needs no plugin reset (they were just set up)
    slots_fresh: bool,
    hooks: Option<nice_plug::wrapper::vst3::Vst3HostHooks>,
    /// meter state at the last repaint request (only repaint when something visible changed)
    last_meters: [i16; 14],
    repaint_wait: u32,
    editor_state: Arc<EguiEditorState>,
    repaint: RepaintNotifier,
    job: ai::AiJob,
    /// per-block scratch for the staged chain (vocal in, mono, stereo, slot copies)
    scratch: Box<Scratch>,
    /// test hook (VOXCHAIN_TEST_BEAT_THRU): add the sidechain to the output, so a host test can
    /// check that the beat arrives through the VST3 interface
    #[cfg(feature = "test-hooks")]
    beat_thru: bool,
    /// test hook (VOXCHAIN_TEST_AUDIO): raw f32 pairs (vocal, beat), looped in place of the
    /// host's input, for screenshots of the standalone
    #[cfg(feature = "test-hooks")]
    test_audio: (Vec<(f32, f32)>, usize),
}

struct Scratch {
    vin: [f32; BLOCK],
    mono: [f32; BLOCK],
    l: [f32; BLOCK],
    r: [f32; BLOCK],
    beat: [(f32, f32); BLOCK],
    /// pitch of the tuned vocal per sample, from the mono stage to the stereo stage
    voice: [Voice; BLOCK],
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
            voice: [Voice::default(); BLOCK],
            scope_v: [0.0; BLOCK],
            scope_b: [0.0; BLOCK],
        }
    }
}

impl Default for VoxChain {
    fn default() -> Self {
        crash::install();
        let params = Arc::new(VoxParams::with_mic(&ai::Config::load_mic()));
        let repaint = RepaintNotifier::new();
        // a finished slot job shows in the status line even while no audio runs
        let r = repaint.clone();
        params.slots.0.set_repaint(Arc::new(move || r.request_repaint()));
        Self {
            params,
            shared: Arc::new(Shared::default()),
            dsp: None,
            latency_gate: LatencyGate::default(),
            offline: false,
            main_in_channels: 2,
            slots_fresh: false,
            hooks: None,
            editor_state: EguiEditorState::from_size(
                nice_plug::editor::dpi::LogicalSize::new(gui::WIDTH, gui::HEIGHT),
                ai::Config::load_zoom(),
            ),
            repaint,
            job: ai::AiJob::default(),
            scratch: Box::default(),
            last_meters: [i16::MIN; 14],
            repaint_wait: 0,
            #[cfg(feature = "test-hooks")]
            beat_thru: std::env::var_os("VOXCHAIN_TEST_BEAT_THRU").is_some(),
            #[cfg(feature = "test-hooks")]
            test_audio: (
                std::env::var_os("VOXCHAIN_TEST_AUDIO")
                    .and_then(|p| std::fs::read(p).ok())
                    .map(|b| {
                        let f = |c: &[u8]| f32::from_le_bytes([c[0], c[1], c[2], c[3]]);
                        b.chunks_exact(8).map(|c| (f(&c[..4]), f(&c[4..]))).collect()
                    })
                    .unwrap_or_default(),
                0,
            ),
        }
    }
}

pub(crate) const BLOCK: usize = 64;

/// Mono slot positions: the vocal goes in on both channels and comes back summed.
fn run_mono_slots(slots: &host::HostSlots, pos: host::SlotPos, sc: &mut Scratch, len: usize, t: &host::Transport, offset: usize) {
    if !slots.runs_at(pos) {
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

    fn filter_state(state: &mut PluginState) {
        // projects from older versions lack the newer parameters: those take their defaults
        // instead of keeping whatever this instance had before
        if state.params.is_empty() {
            return;
        }
        // up to 1.4 the de-esser's threshold was absolute; only new instances start with "Folgt Stimme"
        state.params.entry("ds_rel".into()).or_insert(ParamValue::Bool(false));
        for (id, v) in param_defaults() {
            state.params.entry(id.clone()).or_insert_with(|| v.clone());
        }
    }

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
        audio_io_layout: &AudioIOLayout,
        buffer_config: &BufferConfig,
        context: &mut impl ActivateContext<Self>,
    ) -> bool {
        let sr = buffer_config.sample_rate;
        self.shared.sample_rate.store(sr, Ordering::Relaxed);
        self.main_in_channels = audio_io_layout.main_input_channels.map(|c| c.get() as usize).unwrap_or(2);
        let needs_new = self.dsp.as_ref().map(|d| d.sample_rate() != sr).unwrap_or(true);
        if needs_new {
            self.dsp = Some(VoxDsp::new(sr));
        }
        self.offline = matches!(buffer_config.process_mode, ProcessMode::Offline);
        let mode = match buffer_config.process_mode {
            ProcessMode::Realtime => host::HostMode::Realtime,
            ProcessMode::Buffered => host::HostMode::Prefetch,
            ProcessMode::Offline => host::HostMode::Offline,
        };
        // only plugins that are not yet running at this rate and mode get (re)activated
        self.params.slots.0.configure_with(sr as f64, mode);
        self.slots_fresh = true;
        let dsp = self.dsp.as_mut().unwrap();
        let s = self.params.settings();
        dsp.set_mic(&self.params.mic());
        dsp.set(&s, 120.0);
        // take the tune state over at once: the latency is final now, process() reports the same
        dsp.settle();
        let lat = total_latency(dsp, &self.params.slots.0);
        self.latency_gate.reset(lat);
        context.set_latency_samples(lat);
        self.shared.latency.store(lat, Ordering::Relaxed);
        true
    }

    fn deactivate(&mut self) {
        self.params.slots.0.deactivate();
    }

    fn reset(&mut self) {
        if let Some(d) = self.dsp.as_mut() {
            d.reset();
        }
        // stop/loop/jump: hosted reverbs and delays must stop ringing too (not needed right
        // after activate, they were just set up)
        if !std::mem::take(&mut self.slots_fresh) {
            self.params.slots.0.reset();
        }
    }

    fn process(
        &mut self,
        buffer: &mut Buffer,
        aux: &mut AuxiliaryBuffers,
        context: &mut impl ProcessContext<Self>,
    ) -> ProcessStatus {
        self.shared.process_ticks.fetch_add(1, Ordering::Relaxed);
        let Some(dsp) = self.dsp.as_mut() else {
            return ProcessStatus::Normal;
        };
        let transport = context.transport();
        let tempo = transport.tempo.unwrap_or(120.0);
        self.shared.tempo.store(tempo as f32, Ordering::Relaxed);
        // what the host passed on this instance's sidechain bus in this very call
        self.shared.sidechain_probe.store(nice_plug::vst3_sidechain_probe(), Ordering::Relaxed);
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
        // a mono vocal input: the host's second buffer channel is silence, not the right side
        let mono_in = self.main_in_channels < 2 || n_ch < 2;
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
            behind: 0,
        };
        let sc = &mut *self.scratch;
        let scope_on = self.editor_state.is_open();

        // what lies in front of the Mid slots, the effects and the Post slots: their audio is this
        // much behind the host's position (the limiter comes after all of them)
        let tune_lag = dsp.latency_before_effects() as u32;
        let mid_t = host::Transport { behind: tune_lag + slots.latency_before(host::SlotPos::Mid), ..host_t };
        let post_t = host::Transport { behind: tune_lag + slots.latency_before(host::SlotPos::Post), ..host_t };
        let mut start = 0;
        while start < n {
            let end = (start + BLOCK).min(n);
            let len = end - start;
            let s = self.params.settings();
            dsp.set_song_pos(
                host_t.pos_beats.filter(|_| host_t.playing).map(|b| b + start as f64 / host_t.sample_rate * tempo / 60.0),
                tempo,
                post_t.behind as usize,
            );
            dsp.set_mic(&self.params.mic());
            dsp.set_throw_now(self.params.dly_throw_now.value());
            dsp.set_smooth_listen(scope_on && !self.offline && s.smooth.enabled && self.shared.sm_listen.load(Ordering::Relaxed));
            dsp.set(&s, tempo);

            // 1) input
            for k in 0..len {
                let i = start + k;
                let l = channels[0][i];
                let r = if mono_in { l } else { channels[1][i] };
                let b = match (beat_l, beat_r) {
                    (Some(bl), Some(br)) if i < bl.len() && i < br.len() => (bl[i], br[i]),
                    _ => (0.0, 0.0),
                };
                #[cfg(feature = "test-hooks")]
                let (l, r, b) = if self.test_audio.0.is_empty() {
                    (l, r, b)
                } else {
                    let (v, b) = self.test_audio.0[self.test_audio.1];
                    self.test_audio.1 = (self.test_audio.1 + 1) % self.test_audio.0.len();
                    (v, v, (b, b))
                };
                // a broken host sample must not reach the meters, the spectrum or the analysis
                sc.beat[k] = dsp::clean_beat(b);
                sc.vin[k] = dsp.stage_in(l, r, sc.beat[k]);
            }
            sc.mono[..len].copy_from_slice(&sc.vin[..len]);
            run_mono_slots(&slots, host::SlotPos::Pre, sc, len, &host_t, start);

            // 2) gate … tone (the beat for auto-level, already sanitised above)
            for k in 0..len {
                let (x, voice) = dsp.stage_mono(sc.mono[k], 0.5 * (sc.beat[k].0 + sc.beat[k].1));
                sc.mono[k] = x;
                sc.voice[k] = voice;
            }
            run_mono_slots(&slots, host::SlotPos::Mid, sc, len, &mid_t, start);

            // 3) stack, double, delay, reverb
            for k in 0..len {
                let (l, r) = dsp.stage_space(sc.mono[k], sc.voice[k]);
                sc.l[k] = l;
                sc.r[k] = r;
            }
            if slots.runs_at(host::SlotPos::Post) {
                slots.process(host::SlotPos::Post, &mut sc.l[..len], &mut sc.r[..len], &post_t, start);
            }

            // 4) limiter, output
            for k in 0..len {
                #[allow(unused_mut)]
                let (mut ol, mut or) = dsp.stage_out(sc.l[k], sc.r[k], sc.vin[k], sc.beat[k]);
                #[cfg(feature = "test-hooks")]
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

        // latency follows the tune switch and the slots; the host hears of a change once it held
        // for a moment (in FL every report restarts the plugin)
        let lat = total_latency(dsp, &slots);
        if let Some(l) = self.latency_gate.update(lat, n, self.shared.sample_rate.load(Ordering::Relaxed)) {
            context.set_latency_samples(l);
            self.shared.latency.store(l, Ordering::Relaxed);
        }
        // the slots or a hosted plugin's settings changed: the project needs saving
        if slots.take_dirty() {
            if let Some(h) = &self.hooks {
                h.mark_dirty();
            }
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
        sh.lvl_ride.store(m.lvl_ride, Ordering::Relaxed);
        sh.sm_gr.store(m.sm_gr, Ordering::Relaxed);

        // analysis progress / result
        let (prog, vsec, bsec) = dsp.analysis_progress();
        sh.analysis_running.store(dsp.analysis_active(), Ordering::Relaxed);
        sh.analysis_progress.store(prog, Ordering::Relaxed);
        sh.analysis_seconds.store(vsec, Ordering::Relaxed);
        sh.analysis_beat_seconds.store(bsec, Ordering::Relaxed);
        if dsp.analysis_done.is_some() {
            // plain data: a result the GUI has not taken yet is simply replaced by the newer one
            if let Some(mut slot) = sh.analysis_result.try_lock() {
                *slot = dsp.analysis_done.take();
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
                (sh.lvl_ride.load(Ordering::Relaxed) * 4.0) as i16,
                (sh.sm_gr.load(Ordering::Relaxed) * 4.0) as i16,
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
    // keep-alive from the first call on (process() always asks for it, see there)
    const VST3_INFINITE_TAIL: bool = true;

    fn vst3_host_hooks(&mut self, hooks: nice_plug::wrapper::vst3::Vst3HostHooks) {
        // plugin windows belong to the window VoxChain's own editor sits in
        let h = hooks.clone();
        self.params.slots.0.set_owner_window(Arc::new(move || h.editor_parent()));
        self.hooks = Some(hooks);
    }
}

/// One formula for activate() and process(): VoxChain's own latency plus the slots'.
fn total_latency(dsp: &VoxDsp, slots: &host::HostSlots) -> u32 {
    dsp.latency() as u32 + slots.latency()
}

/// Default value of every parameter, by id (for [`Plugin::filter_state`]).
fn param_defaults() -> &'static [(String, ParamValue)] {
    use nice_plug::params::internals::ParamPtr;
    static D: std::sync::OnceLock<Vec<(String, ParamValue)>> = std::sync::OnceLock::new();
    D.get_or_init(|| {
        let p = VoxParams::default();
        p.param_map()
            .into_iter()
            .map(|(id, ptr, _)| {
                // SAFETY: the pointers point into `p`, which lives until the end of this closure
                let v = unsafe { ptr.default_plain_value() };
                let v = match ptr {
                    ParamPtr::FloatParam(_) => ParamValue::F32(v),
                    ParamPtr::BoolParam(_) => ParamValue::Bool(v >= 0.5),
                    ParamPtr::IntParam(_) | ParamPtr::EnumParam(_) => ParamValue::I32(v.round() as i32),
                };
                (id, v)
            })
            .collect()
    })
}

/// Decides when the host hears of a new latency: once it held for a moment, and less often while
/// it keeps changing. In FL every report restarts the plugin, so a hosted plugin that flips its
/// latency back and forth must not turn into an endless chain of restarts.
#[derive(Debug)]
struct LatencyGate {
    reported: u32,
    candidate: u32,
    /// seconds the candidate has held
    stable: f32,
    /// seconds a change must hold before it is reported
    hold: f32,
    since_report: f32,
}

impl LatencyGate {
    const HOLD_MIN: f32 = 0.2;
    const HOLD_MAX: f32 = 10.0;

    /// The host was told `lat` (activate).
    fn reset(&mut self, lat: u32) {
        self.reported = lat;
        self.candidate = lat;
        self.stable = 0.0;
    }

    /// Once per buffer with the current latency; returns a value to report.
    fn update(&mut self, lat: u32, samples: usize, sample_rate: f32) -> Option<u32> {
        let dt = samples as f32 / sample_rate.max(1.0);
        self.since_report += dt;
        if lat != self.candidate {
            self.candidate = lat;
            self.stable = 0.0;
        } else {
            self.stable += dt;
        }
        // quiet long enough since the last report: a single change waits the short hold again
        if self.since_report >= 2.0 * self.hold + 1.0 {
            self.hold = Self::HOLD_MIN;
        }
        if self.candidate == self.reported || self.stable < self.hold {
            return None;
        }
        // reports in quick succession: wait longer for the next one
        self.hold = if self.since_report < 2.0 * self.hold + 1.0 { (self.hold * 2.0).min(Self::HOLD_MAX) } else { Self::HOLD_MIN };
        self.since_report = 0.0;
        self.reported = self.candidate;
        Some(self.reported)
    }
}

impl Default for LatencyGate {
    fn default() -> Self {
        LatencyGate { reported: 0, candidate: 0, stable: 0.0, hold: Self::HOLD_MIN, since_report: f32::MAX }
    }
}

/// Crash log: a panic in VoxChain is appended to `<config>/VoxChain/absturz.log`
/// (`%APPDATA%\VoxChain` on Windows), then the usual panic handling runs.
mod crash {
    use std::io::Write;

    pub fn install() {
        // tests keep the default output (and don't write into the user's folder)
        if cfg!(test) {
            return;
        }
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            let previous = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                write_log(info);
                previous(info);
            }));
        });
    }

    /// Must never panic (a panic inside the hook aborts the host): only calls that report errors.
    fn write_log(info: &std::panic::PanicHookInfo<'_>) {
        let Some(dir) = dirs::config_dir().map(|d| d.join("VoxChain")) else { return };
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("absturz.log");
        // keep it small: beyond 1 MB the old log moves aside
        if std::fs::metadata(&path).map(|m| m.len() > 1 << 20).unwrap_or(false) {
            let _ = std::fs::rename(&path, dir.join("absturz.alt.log"));
        }
        let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) else { return };
        let bt = std::backtrace::Backtrace::force_capture();
        let _ = writeln!(f, "==== {} · VoxChain AI {}\n{info}\n{bt}\n", timestamp(), env!("CARGO_PKG_VERSION"));
    }

    /// "2026-12-15 13:05:09 UTC" (no time zone database needed).
    pub(super) fn timestamp() -> String {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
        // days since 1970-01-01 -> civil date (H. Hinnant)
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let y = yoe + era * 400 + i64::from(m <= 2);
        format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} UTC", rem / 3600, rem % 3600 / 60, rem % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latency_reports_wait_until_settled() {
        let mut g = LatencyGate::default();
        g.reset(100);
        let block = |g: &mut LatencyGate, lat: u32| g.update(lat, 480, 48_000.0); // 10 ms
        assert_eq!(block(&mut g, 100), None);
        // a change is reported once it held for 0.2 s, exactly once
        let mut got = Vec::new();
        for _ in 0..30 {
            got.extend(block(&mut g, 2308));
        }
        assert_eq!(got, vec![2308]);
        // flipping every 100 ms is never reported
        let mut got = Vec::new();
        for i in 0..200 {
            got.extend(block(&mut g, if (i / 10) % 2 == 0 { 100 } else { 2308 }));
        }
        assert!(got.is_empty(), "{got:?}");
        // a plugin that settles on a new value briefly after each report: reports get rarer
        let mut times = Vec::new();
        let mut lat = 100;
        for i in 0..3000 {
            if let Some(v) = block(&mut g, lat) {
                times.push(i);
                lat = if v == 100 { 2308 } else { 100 };
            }
        }
        assert!(times.len() >= 5 && times.len() <= 9, "{times:?}");
        let gaps: Vec<i32> = times.windows(2).map(|w| w[1] - w[0]).collect();
        assert!(gaps.windows(2).all(|g| g[1] >= g[0]), "{gaps:?}");
        assert!(*gaps.last().unwrap() >= 500, "at most one restart per 5 s in the end: {gaps:?}");
        assert!(g.hold >= 3.0, "the burst raised the hold to {}", g.hold);
        // a quiet minute later, a single change is reported after the short hold again
        let settled = g.reported;
        for _ in 0..6000 {
            assert_eq!(block(&mut g, settled), None);
        }
        let other = if settled == 100 { 2308 } else { 100 };
        let waited = (0..100).position(|_| block(&mut g, other).is_some());
        assert!(waited.is_some_and(|b| (19..=22).contains(&b)), "reported after {waited:?} blocks");
    }

    #[test]
    fn old_projects_get_defaults_for_new_parameters() {
        let mut st = PluginState { version: "1.2.1".into(), params: Default::default(), fields: Default::default() };
        st.params.insert("tune_on".into(), ParamValue::Bool(true));
        st.params.insert("rev_mix".into(), ParamValue::F32(33.0));
        VoxChain::filter_state(&mut st);
        let d = crate::model::Settings::default();
        let f32_of = |id: &str| match st.params.get(id) {
            Some(ParamValue::F32(v)) => Some(*v),
            _ => None,
        };
        assert_eq!(f32_of("tune_hum"), Some(d.tune.humanize_pct));
        assert_eq!(f32_of("tune_flex"), Some(d.tune.flex_pct));
        assert_eq!(f32_of("eq_ana"), Some(d.eq.analog_pct));
        assert_eq!(f32_of("tone_ana"), Some(d.tone.analog_pct));
        assert_eq!(f32_of("rev_mix"), Some(33.0), "saved values stay");
        assert!(matches!(st.params.get("tune_on"), Some(ParamValue::Bool(true))));
        assert!(matches!(st.params.get("tune_key"), Some(ParamValue::I32(_))));
        // the 1.4 parameters of a 1.3 project: everything new is off
        let bool_of = |id: &str| match st.params.get(id) {
            Some(ParamValue::Bool(b)) => Some(*b),
            _ => None,
        };
        for id in ["ds_rel", "tune_rec", "lvl_on", "stk_on", "lvl_fast", "fx1_on", "fx2_on", "mic_on"] {
            assert_eq!(bool_of(id), Some(false), "{id}");
        }
        assert_eq!(bool_of("stk_inkey"), Some(true));
        assert_eq!(f32_of("sat_tone"), Some(20000.0), "tone filter off");
        for id in ["gate_breath", "tune_ref", "dly_throw", "rev_throw", "lvl_beat", "stk2_lvl"] {
            assert_eq!(f32_of(id), Some(0.0), "{id}");
        }
        assert_eq!((f32_of("stk1_semi"), f32_of("dly_throw_beats")), (Some(12.0), Some(1.0)));
        assert!(matches!(st.params.get("dly_mode"), Some(ParamValue::I32(0))));
        let mut empty = PluginState { version: String::new(), params: Default::default(), fields: Default::default() };
        VoxChain::filter_state(&mut empty);
        assert!(empty.params.is_empty());
    }

    #[test]
    fn crash_log_timestamp() {
        let t = crash::timestamp();
        assert_eq!(t.len(), 23, "{t}");
        assert!(t.starts_with("20") && t.ends_with(" UTC"), "{t}");
    }
}

nice_export_vst3!(VoxChain);

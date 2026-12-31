//! The complete vocal chain DSP.
//!
//! Signal flow (mono core, stereo effects):
//! input gain -> gate -> tune -> clean-up EQ -> de-esser -> auto-level -> comp 1 (FET)
//! -> comp 2 (opto) -> saturation -> tone/air EQ -> stack layers + doubler + delay + reverb
//! -> output gain -> limiter
//! (the limiter comes last, so its ceiling holds whatever the output gain is)

pub mod analyzer;
pub mod biquad;
pub mod color;
pub mod dynamics;
pub mod fx;
pub mod mix;
pub mod pitch;
pub mod space;
pub mod tune;
pub mod util;

use crate::model::{AnalogType, DelayMode, FxType, SatType, Settings, Slope};
use analyzer::{clean, AnalysisSummary, Analyzer, MAX_SAMPLE};
use color::{CleanEq, CleanEqSettings, SatMode, Saturator, ToneEq, ToneSettings};
use dynamics::{CompStyle, Compressor, DeEsser, Gate, Limiter, Rider, Suppressor};
use fx::{FxParams, FxUnit, SongPos};
use crate::mic::{MicCurve, MicStage};
use mix::MixAnalyzer;
use pitch::{nearest_note, scale_mask};
use tune::Tuner;
use space::{Doubler, Ducker, Reverb, StackLayer, StackSettings, Stacker, StereoDelay, ThrowSend};
use util::{db_to_gain, peak, Smooth};

/// Values the GUI shows (copied to atomics by the plugin after each buffer).
#[derive(Clone, Copy, Debug, Default)]
pub struct Meters {
    pub in_peak: f32,
    pub out_peak: f32,
    pub beat_peak: f32,
    pub gate_gr: f32,
    pub ds_gr: f32,
    pub c1_gr: f32,
    pub c2_gr: f32,
    pub lim_gr: f32,
    pub tune_note: f32,
    pub tune_cents: f32,
    pub tune_voiced: bool,
    /// Auto-Level: current ride in dB (+ = turned up), 0 when off
    pub lvl_ride: f32,
    /// Smooth: deepest cut in dB (>= 0), 0 when off
    pub sm_gr: f32,
}

/// Pitch of the tuned vocal for the stack layers, handed from [`VoxDsp::stage_mono`] to
/// [`VoxDsp::stage_space`] (the plugin runs a whole block of one stage, then the next).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Voice {
    /// pitch period in samples while voiced
    pub period: Option<f32>,
    /// false on consonants and breaths (the layers duck); true when Tune is off (no pitch info)
    pub voiced: bool,
}

impl Default for Voice {
    fn default() -> Self {
        Voice { period: None, voiced: true }
    }
}

/// Longest block the stage functions take.
pub const BLOCK: usize = 64;

/// Serial-module bypass crossfade.
struct Enable {
    s: Smooth,
    /// fully bypassed since the last processed sample: the module's memory is stale
    idle: bool,
}

impl Enable {
    fn new(sr: f32, on: bool) -> Self {
        let mut s = Smooth::new(if on { 1.0 } else { 0.0 });
        s.set_time(8.0, sr);
        Self { s, idle: false }
    }
    #[inline]
    fn set(&mut self, on: bool) {
        self.s.set_target(if on { 1.0 } else { 0.0 });
    }
    /// Fully off for the whole block (the target only changes between blocks).
    #[inline]
    fn off(&mut self) -> bool {
        let off = self.s.value <= 0.0 && self.s.target() <= 0.0;
        self.idle |= off;
        off
    }
}

/// The switches that are automated for single words: Throw and the two effects. The automation
/// comes with the input, the effects sit behind Tune's latency, so a change waits until the audio
/// it belongs to gets there.
#[derive(Default)]
struct WordSwitches {
    asked: [bool; 3],
    now: [bool; 3],
    /// samples through the effects since the last reset
    clock: u64,
    /// changes on their way: when they are due, and the switches from then on
    waiting: [(u64, [bool; 3]); 16],
    len: usize,
}

impl WordSwitches {
    /// The switches as asked for now; returns the ones for the audio at the effects, `delay`
    /// samples behind.
    fn set(&mut self, want: [bool; 3], delay: usize) -> [bool; 3] {
        if want != self.asked {
            self.asked = want;
            if self.len == self.waiting.len() {
                self.next();
            }
            self.waiting[self.len] = (self.clock + delay as u64, want);
            self.len += 1;
        }
        // before the first sample there is no audio to wait for
        while self.len > 0 && (self.clock == 0 || self.waiting[0].0 <= self.clock) {
            self.next();
        }
        self.now
    }

    fn next(&mut self) {
        self.now = self.waiting[0].1;
        self.waiting.copy_within(1..self.len, 0);
        self.len -= 1;
    }

    fn reset(&mut self) {
        *self = Self { asked: self.asked, now: self.asked, ..Self::default() };
    }
}

/// Runs one serial module over a block (in place) with its bypass crossfade: nothing at all while
/// it is off. A module that comes back from a full bypass starts from a clean state (no old
/// envelope, filter memory or gain reduction). Extra arguments (one value per sample) go to the
/// module's `process_block` after the samples.
macro_rules! stage {
    ($en:expr, $m:expr, $x:expr $(, $arg:expr)*) => {{
        let x: &mut [f32] = $x;
        if $en.off() {
        } else if $en.s.is_still() {
            // on (the fade usually comes to rest a hair before 1)
            let a = $en.s.value;
            let mut dry = [0.0; BLOCK];
            let dry = &mut dry[..x.len()];
            dry.copy_from_slice(x);
            $m.process_block(x $(, $arg)*);
            if a < 1.0 {
                x.iter_mut().zip(dry).for_each(|(x, dry)| *x = *dry + (*x - *dry) * a);
            }
        } else {
            for k in 0..x.len() {
                let a = $en.s.next();
                if a <= 0.0 && $en.s.target() <= 0.0 {
                    // faded out with this sample: it is dry already
                    $en.idle = true;
                    break;
                }
                if std::mem::take(&mut $en.idle) {
                    $m.reset();
                }
                let dry = x[k];
                $m.process_block(&mut x[k..=k] $(, &$arg[k..=k])*);
                if a < 1.0 {
                    x[k] = dry + (x[k] - dry) * a;
                }
            }
        }
    }};
}

/// A sidechain sample pair the host may have filled with garbage (NaN, inf, absurd values) ->
/// silence.
#[inline]
pub(crate) fn clean_beat(beat: (f32, f32)) -> (f32, f32) {
    if beat.0.abs() <= MAX_SAMPLE && beat.1.abs() <= MAX_SAMPLE {
        beat
    } else {
        (0.0, 0.0)
    }
}

pub struct VoxDsp {
    sr: f32,
    dbl_idle: bool,
    dly_idle: bool,
    rev_idle: bool,
    mic: MicStage,
    in_gain: Smooth,
    out_gain: Smooth,
    gate: Gate,
    tuner: Tuner,
    eq: CleanEq,
    ds: DeEsser,
    rider: Rider,
    c1: Compressor,
    c2: Compressor,
    sat: Saturator,
    tone: ToneEq,
    smooth: Suppressor,
    stacker: Stacker,
    dbl: Doubler,
    fx: [FxUnit; 2],
    /// song position for the effects (None while the host stands still)
    song: Option<SongPos>,
    ducker: Ducker,
    delay: StereoDelay,
    throw_send: ThrowSend,
    /// the "Throw" switch, for automation: not a setting, so presets and the AI leave it alone
    throw_now: bool,
    word: WordSwitches,
    /// latency in front of the effects (samples)
    fx_lag: usize,
    /// listen to what Smooth removes: on / crossfade
    sm_listen: bool,
    sm_listen_mix: f32,
    reverb: Reverb,
    lim: Limiter,
    en_gate: Enable,
    en_eq: Enable,
    en_ds: Enable,
    en_lvl: Enable,
    en_c1: Enable,
    en_c2: Enable,
    en_sat: Enable,
    en_tone: Enable,
    en_smooth: Enable,
    dbl_on: bool,
    dly_on: bool,
    rev_on: bool,
    /// stack: switched on with a layer above 0 %, not processed since it went quiet, the
    /// intervals in use and the raw ones they were made from (in key, they are held while the
    /// voice has no target note)
    stack_on: bool,
    stack_idle: bool,
    stack_semi: [f32; 2],
    stack_raw: [f32; 2],
    // tune switching (changes latency, so it is a hard switch with a short fade)
    tune_active: bool,
    tune_want: bool,
    tune_fade: f32,
    pub analyzer: Analyzer,
    pub mix: MixAnalyzer,
    /// the last finished analysis (plain data: handing it over allocates and frees nothing)
    pub analysis_done: Option<AnalysisSummary>,
    pub meters: Meters,
}

fn analog_kind(t: AnalogType) -> color::AnalogKind {
    match t {
        AnalogType::Tube => color::AnalogKind::Tube,
        AnalogType::Iron => color::AnalogKind::Iron,
    }
}

impl VoxDsp {
    pub fn new(sr: f32) -> Self {
        let mut in_gain = Smooth::new(1.0);
        in_gain.set_time(20.0, sr);
        let mut out_gain = Smooth::new(1.0);
        out_gain.set_time(20.0, sr);
        Self {
            sr,
            dbl_idle: false,
            dly_idle: false,
            rev_idle: false,
            mic: MicStage::new(sr),
            in_gain,
            out_gain,
            gate: Gate::new(sr),
            tuner: Tuner::new(sr),
            eq: CleanEq::new(sr),
            ds: DeEsser::new(sr),
            rider: Rider::new(sr),
            c1: Compressor::new(sr, CompStyle::Fet),
            c2: Compressor::new(sr, CompStyle::Opto),
            sat: Saturator::new(sr),
            tone: ToneEq::new(sr),
            smooth: Suppressor::new(sr),
            stacker: Stacker::new(sr),
            dbl: Doubler::new(sr),
            fx: [FxUnit::new(sr), FxUnit::new(sr)],
            song: None,
            ducker: Ducker::new(sr),
            delay: StereoDelay::new(sr),
            throw_send: ThrowSend::new(sr),
            throw_now: false,
            word: WordSwitches::default(),
            fx_lag: 0,
            sm_listen: false,
            sm_listen_mix: 0.0,
            reverb: Reverb::new(sr),
            lim: Limiter::new(sr),
            en_gate: Enable::new(sr, false),
            en_eq: Enable::new(sr, true),
            en_ds: Enable::new(sr, false),
            en_lvl: Enable::new(sr, false),
            en_c1: Enable::new(sr, false),
            en_c2: Enable::new(sr, false),
            en_sat: Enable::new(sr, false),
            en_tone: Enable::new(sr, false),
            en_smooth: Enable::new(sr, false),
            dbl_on: false,
            dly_on: false,
            rev_on: false,
            stack_on: false,
            stack_idle: true,
            stack_semi: [0.0; 2],
            stack_raw: [f32::NAN; 2],
            tune_active: false,
            tune_want: false,
            tune_fade: 1.0,
            analyzer: Analyzer::new(sr),
            mix: MixAnalyzer::new(sr),
            analysis_done: None,
            meters: Meters::default(),
        }
    }

    pub fn sample_rate(&self) -> f32 {
        self.sr
    }

    /// Total latency in samples for the *current* tune state.
    pub fn latency(&self) -> usize {
        self.lim.latency() + if self.tune_active { self.tuner.latency() } else { 0 }
    }

    /// The part of [`latency`](Self::latency) in front of the effects.
    pub fn latency_before_effects(&self) -> usize {
        self.latency() - self.lim.latency()
    }

    pub fn reset(&mut self) {
        self.mic.reset();
        self.gate.reset();
        self.tuner.reset();
        self.eq.reset();
        self.ds.reset();
        self.rider.reset();
        self.c1.reset();
        self.c2.reset();
        self.sat.reset();
        self.tone.reset();
        self.smooth.reset();
        self.stacker.reset();
        self.dbl.reset();
        self.fx.iter_mut().for_each(|f| f.reset());
        self.ducker.reset();
        self.delay.reset();
        self.throw_send.reset();
        self.word.reset();
        self.reverb.reset();
        self.lim.reset();
    }

    /// Applies settings. Cheap when nothing changed; call every few dozen samples.
    pub fn set(&mut self, s: &Settings, tempo: f64) {
        let sr = self.sr;
        self.in_gain.set_target(db_to_gain(s.input_gain_db));
        self.out_gain.set_target(db_to_gain(s.output_gain_db));

        self.en_gate.set(s.gate.enabled);
        self.gate.set_params(s.gate.threshold_db, s.gate.range_db, s.gate.attack_ms, s.gate.hold_ms, s.gate.release_ms);
        self.gate.set_breath(s.gate.breath_db);

        self.tune_want = s.tune.enabled;
        self.tuner.set_params(s.tune.key.index(), s.tune.scale.index(), s.tune.retune_ms, s.tune.strength_pct / 100.0);
        self.tuner.set_humanize(s.tune.humanize_pct / 100.0, s.tune.flex_pct / 100.0);
        self.tuner.set_shift(s.tune.pitch_semi, s.tune.formant_semi);
        // REC: the latency follows at once (see `latency()`), the host restarts the plugin
        self.tuner.set_live(s.tune.rec);
        self.tuner.set_reference(s.tune.reference_cents);

        self.en_eq.set(s.eq.enabled);
        self.eq.set(CleanEqSettings {
            hpf_hz: s.eq.hpf_hz,
            hpf_24db: s.eq.hpf_slope == Slope::Db24,
            lpf_hz: s.eq.lpf_hz,
            mud_hz: s.eq.mud_hz,
            mud_db: s.eq.mud_db,
            mud_q: s.eq.mud_q,
            mid_hz: s.eq.mid_hz,
            mid_db: s.eq.mid_db,
            mid_q: s.eq.mid_q,
            analog: s.eq.analog_pct / 100.0,
            kind: analog_kind(s.eq.analog_type),
        });

        self.en_ds.set(s.deesser.enabled);
        self.ds.set_params(s.deesser.freq_hz, s.deesser.threshold_db, s.deesser.range_db);
        self.ds.set_relative(s.deesser.relative);

        self.en_lvl.set(s.level.enabled);
        let l = &s.level;
        self.rider.set(l.target_db, l.range_db, l.fast, l.beat_follow_pct / 100.0);

        self.en_c1.set(s.comp1.enabled);
        let c = &s.comp1;
        self.c1.set_params(c.threshold_db, c.ratio, c.attack_ms, c.release_ms, c.makeup_db, c.mix_pct / 100.0);
        self.en_c2.set(s.comp2.enabled);
        let c = &s.comp2;
        self.c2.set_params(c.threshold_db, c.ratio, c.attack_ms, c.release_ms, c.makeup_db, c.mix_pct / 100.0);

        self.en_sat.set(s.saturation.enabled);
        let mode = match s.saturation.mode {
            SatType::Warm => SatMode::Warm,
            SatType::Tape => SatMode::Tape,
            SatType::Crunch => SatMode::Crunch,
            SatType::Fuzz => SatMode::Fuzz,
            SatType::Bitcrush => SatMode::Bitcrush,
        };
        self.sat.set_params(mode, s.saturation.drive_db, s.saturation.mix_pct / 100.0);
        self.sat.set_extra(s.saturation.bits, s.saturation.rate_hz, s.saturation.tone_hz);

        self.en_tone.set(s.tone.enabled);
        self.tone.set(ToneSettings {
            low_hz: s.tone.low_hz,
            low_db: s.tone.low_db,
            pres_hz: s.tone.presence_hz,
            pres_db: s.tone.presence_db,
            pres_q: s.tone.presence_q,
            air_hz: s.tone.air_hz,
            air_db: s.tone.air_db,
            analog: s.tone.analog_pct / 100.0,
            kind: analog_kind(s.tone.analog_type),
        });
        // the air exciter backs off while the de-esser works (esses are not squared into fizz)
        self.tone.set_air_duck(if self.en_ds.s.target() > 0.0 { self.ds.gain_reduction_db() } else { 0.0 });

        self.en_smooth.set(s.smooth.enabled);
        self.smooth.set(s.smooth.amount_pct / 100.0, s.smooth.sens_pct / 100.0);

        self.set_stack(s);

        self.dbl_on = s.doubler.enabled;
        let d = &s.doubler;
        self.dbl.set_params(
            if d.enabled { d.amount_pct / 100.0 } else { 0.0 },
            d.width_pct / 100.0,
            d.delay_ms,
            d.detune_cents,
        );

        let [throw_now, on1, on2] = self.word.set([self.throw_now, s.fx1.enabled, s.fx2.enabled], self.fx_lag);
        for (unit, (f, on)) in self.fx.iter_mut().zip([(&s.fx1, on1), (&s.fx2, on2)]) {
            let p = FxParams {
                // the stutter plans its first slice itself, from the host's position
                on: on || (f.enabled && f.kind == FxType::Stutter),
                kind: f.kind,
                beats: f.rate.beats(),
                amount: f.amount_pct / 100.0,
                color: f.color_pct / 100.0,
                mix: f.mix_pct / 100.0,
            };
            unit.set(p, if tempo.is_finite() && tempo > 20.0 { tempo as f32 } else { 120.0 }, self.song);
        }

        self.dly_on = s.delay.enabled;
        let d = &s.delay;
        let tempo = if tempo.is_finite() && tempo > 20.0 { tempo as f32 } else { 120.0 };
        let time_s = match d.sync.beats() {
            Some(b) => b * 60.0 / tempo,
            None => d.time_ms / 1000.0,
        };
        self.delay.set_params(
            time_s,
            d.feedback_pct / 100.0,
            if d.enabled { d.mix_pct / 100.0 } else { 0.0 },
            d.pingpong,
            d.hpf_hz,
            d.lpf_hz,
            d.duck_pct / 100.0,
        );
        let mode = match d.mode {
            DelayMode::Normal => space::DelayMode::Normal,
            DelayMode::Reverse => space::DelayMode::Reverse,
        };
        self.delay.set_mode(mode);
        self.throw_send.set(throw_now, time_s, d.feedback_pct / 100.0, d.mix_pct / 100.0, d.pingpong, d.hpf_hz, d.lpf_hz, mode);
        self.delay.set_throw(d.throw_pct / 100.0, d.throw_beats, tempo);

        self.rev_on = s.reverb.enabled;
        let r = &s.reverb;
        self.reverb.set_params(
            r.size_pct / 100.0,
            r.decay_s,
            r.predelay_ms,
            r.damping_hz,
            r.hpf_hz,
            if r.enabled { r.mix_pct / 100.0 } else { 0.0 },
            r.width_pct / 100.0,
            r.duck_pct / 100.0,
        );
        // one throw length for both (the reverb has no own)
        self.reverb.set_throw(r.throw_pct / 100.0, s.delay.throw_beats, tempo);

        self.lim.enabled = s.limiter.enabled;
        self.lim.set_params(s.limiter.drive_db, s.limiter.ceiling_db, s.limiter.release_ms, sr);
    }

    /// Song position of the block that comes next, in quarter notes (None: not playing);
    /// `latency` = samples until its audio reaches the effects (what comes after them delays the
    /// effects along with the voice). Takes effect with the next `set`.
    pub fn set_song_pos(&mut self, beats: Option<f64>, tempo: f64, latency: usize) {
        self.fx_lag = latency;
        self.song = beats.filter(|b| b.is_finite()).map(|host| SongPos {
            host,
            heard: host - latency as f64 / self.sr as f64 * tempo.max(20.0) / 60.0,
        });
    }

    /// The mic profile in front of everything else (level, EQ, soft gate).
    pub fn set_mic(&mut self, m: &MicCurve) {
        self.mic.set(m);
    }

    /// The "Throw" switch: what is sung while it is on echoes. Takes effect with the next `set`.
    pub fn set_throw_now(&mut self, on: bool) {
        self.throw_now = on;
    }

    /// Lets through only what Smooth removes (to set its knobs by ear).
    pub fn set_smooth_listen(&mut self, on: bool) {
        self.sm_listen = on;
    }

    /// Stack layers: levels, filters and the intervals (in key: per block, from the note Tune is
    /// heading for). Off and faded out, the stacker is not touched at all.
    fn set_stack(&mut self, s: &Settings) {
        let k = &s.stack;
        self.stack_on = k.enabled && (k.level1_pct > 0.0 || k.level2_pct > 0.0);
        if !self.stack_on && !self.stacker.is_active() {
            return;
        }
        // the note before Pitch: Tune's key is the key that is sung, Pitch moves lead and layers
        // together afterwards
        let info = self.tuner.output_info();
        let target = if self.tune_active { info.target - info.shift } else { f32::NAN };
        let in_key = k.in_key && s.tune.enabled;
        let (key, mask, r) = (s.tune.key.index(), scale_mask(s.tune.scale.index()), s.tune.reference_cents / 100.0);
        for (i, semi) in [k.semi1, k.semi2].into_iter().enumerate() {
            let changed = semi != self.stack_raw[i];
            self.stack_raw[i] = semi;
            self.stack_semi[i] = if !in_key {
                semi
            } else if target.is_finite() {
                // the layer's note snapped to the scale (on the tuning reference's grid)
                r + nearest_note(target + semi - r, key, mask) - target
            } else if changed {
                semi
            } else {
                // between notes: keep the interval (no glide on every consonant)
                self.stack_semi[i]
            };
        }
        let level = |pct: f32| if k.enabled { pct / 100.0 } else { 0.0 };
        self.stacker.set(&StackSettings {
            layers: [
                StackLayer { semi: self.stack_semi[0], level: level(k.level1_pct), pan: k.pan1 / 100.0 },
                StackLayer { semi: self.stack_semi[1], level: level(k.level2_pct), pan: k.pan2 / 100.0 },
            ],
            hpf_hz: k.hpf_hz,
            lpf_hz: k.lpf_hz,
            spread_ms: k.spread_ms,
        });
    }

    /// Whether the tune on/off state is about to change latency.
    pub fn pending_latency(&self) -> usize {
        self.lim.latency() + if self.tune_want { self.tuner.latency() } else { 0 }
    }

    /// Takes over the tune on/off state from the last `set()` at once, without the fade (when the
    /// host (re)activates the plugin): `latency()` is then final right away, so the host is told
    /// one latency instead of the old one first and the new one a few milliseconds later.
    pub fn settle(&mut self) {
        self.mic.settle();
        if self.tune_active != self.tune_want {
            self.tune_active = self.tune_want;
            self.tuner.reset();
        }
        self.tune_fade = 1.0;
    }

    // ------------------------------------------------------------------ analysis control

    pub const ANALYSIS_SECONDS: f32 = 30.0;

    pub fn analysis_start(&mut self, input_gain_db: f32, output_gain_db: f32) {
        self.analyzer.max_seconds = Self::ANALYSIS_SECONDS;
        self.analyzer.start(input_gain_db);
        self.mix.start(output_gain_db);
    }

    /// Stops the analysis; the result lands in `analysis_done` (no allocation: audio thread).
    pub fn analysis_stop(&mut self) {
        let Some(vocal) = self.analyzer.stop_summary() else { return };
        self.mix.stop();
        self.analysis_done = Some(self.mix.summary(vocal));
    }

    pub fn analysis_active(&self) -> bool {
        self.analyzer.active
    }

    /// (progress 0..1, vocal seconds, beat seconds)
    pub fn analysis_progress(&self) -> (f32, f32, f32) {
        let v = self.analyzer.active_seconds();
        let b = self.mix.beat_seconds();
        let p = if v >= 1.0 { v } else { v.max(b) } / Self::ANALYSIS_SECONDS;
        (p.clamp(0.0, 1.0), v, b)
    }

    /// Call once per buffer: stops automatically when enough material was collected.
    pub fn analysis_tick(&mut self) {
        if !self.analyzer.active {
            return;
        }
        let (_, v, b) = self.analysis_progress();
        let done = v >= Self::ANALYSIS_SECONDS
            || (v < 1.0 && b >= Self::ANALYSIS_SECONDS)
            || self.analyzer.elapsed_seconds() > 180.0
            || self.analyzer.is_full();
        if done {
            self.analysis_stop();
        }
    }

    /// The whole chain for a block (no plugin slots), in place: the four stages as the plugin
    /// runs them. `beat` is the (optional) sidechain. At most [`BLOCK`] samples.
    pub fn process_block(&mut self, l: &mut [f32], r: &mut [f32], beat: &[(f32, f32)]) {
        let n = l.len();
        let mut beat_m = [0.0; BLOCK];
        for (m, b) in beat_m.iter_mut().zip(beat) {
            let b = clean_beat(*b);
            *m = 0.5 * (b.0 + b.1);
        }
        let beat = &beat_m[..n];
        let (mut vin, mut voice) = ([0.0; BLOCK], [Voice::default(); BLOCK]);
        self.stage_in(l, r, beat, &mut vin[..n]);
        let mut x = vin;
        self.stage_mono(&mut x[..n], beat, &mut voice[..n]);
        self.stage_space(&x[..n], &voice[..n], l, r);
        self.stage_out(l, r, &vin[..n], beat);
    }

    /// [`process_block`](Self::process_block) for a single sample: simple, but several times
    /// slower per sample.
    pub fn process(&mut self, l: f32, r: f32, beat: (f32, f32)) -> (f32, f32) {
        let (mut l, mut r) = ([l], [r]);
        self.process_block(&mut l, &mut r, &[beat]);
        (l[0], r[0])
    }

    /// Stage 1: input gain, input/beat meters, analysis. Writes the mono vocal ("Pre" slots
    /// follow) to `vin`. `beat` is the mono sidechain after `clean_beat` (as in the other stages).
    /// Blocks hold at most [`BLOCK`] samples; settings only change between them.
    pub fn stage_in(&mut self, l: &[f32], r: &[f32], beat: &[f32], vin: &mut [f32]) {
        // never let a broken host sample into the filter states: NaN and inf, but also what an
        // unstable plugin sends on its way there (squared, that overflows in the envelopes)
        for ((v, l), r) in vin.iter_mut().zip(l).zip(r) {
            *v = clean(0.5 * (l + r));
        }
        if self.mix.active {
            vin.iter().zip(beat).for_each(|(&x, &b)| self.mix.correlate(x, b));
        }
        self.mic.process_block(vin);
        self.in_gain.apply(vin);
        self.meters.in_peak = peak(self.meters.in_peak, vin);
        self.meters.beat_peak = peak(self.meters.beat_peak, beat);
        if self.analyzer.active {
            vin.iter().for_each(|&v| self.analyzer.push(v));
        }
    }

    /// Whether the stack runs in this block (it then needs the pitch of the tuned vocal).
    fn stack_runs(&self) -> bool {
        self.stack_on || self.stacker.is_active()
    }

    /// Stage 2: gate, tune, EQ, de-esser, auto-level, compressors, saturation, tone, resonance
    /// suppressor ("Mid" slots follow), in place. `beat` is for auto-level's beat follow. While
    /// the stack runs, `voice` gets the pitch of the tuned vocal for `stage_space`.
    pub fn stage_mono(&mut self, x: &mut [f32], beat: &[f32], voice: &mut [Voice]) {
        stage!(self.en_gate, self.gate, x);
        self.tune(x, voice);
        stage!(self.en_eq, self.eq, x);
        stage!(self.en_ds, self.ds, x);
        stage!(self.en_lvl, self.rider, x, beat);
        stage!(self.en_c1, self.c1, x);
        stage!(self.en_c2, self.c2, x);
        stage!(self.en_sat, self.sat, x);
        stage!(self.en_tone, self.tone, x);
        let to = if self.sm_listen && !self.mix.active { 1.0 } else { 0.0 };
        if self.sm_listen_mix == to && to == 0.0 {
            stage!(self.en_smooth, self.smooth, x);
            return;
        }
        let mut kept = [0.0; BLOCK];
        let kept = &mut kept[..x.len()];
        kept.copy_from_slice(x);
        stage!(self.en_smooth, self.smooth, kept);
        for (x, &y) in x.iter_mut().zip(kept.iter()) {
            if self.sm_listen_mix != to || to != 0.0 {
                self.sm_listen_mix += (to - self.sm_listen_mix) * 0.005;
                if (self.sm_listen_mix - to).abs() < 1e-4 {
                    self.sm_listen_mix = to;
                }
                *x = y + (*x - y - y) * self.sm_listen_mix;
            } else {
                *x = y;
            }
        }
    }

    /// Tune: a hard switch with a 4 ms fade out/in.
    fn tune(&mut self, x: &mut [f32], voice: &mut [Voice]) {
        // the stack only needs the pitch while it runs (and Tune is the only source of it)
        let stack = self.stack_runs();
        let voice_of = |t: &Tuner| {
            let o = t.output_info();
            Voice { period: if o.voiced { Some(o.period) } else { None }, voiced: o.voiced }
        };
        if self.tune_want == self.tune_active && self.tune_fade >= 1.0 {
            match (self.tune_active, stack) {
                (true, true) => self.tuner.process_block(x, |k, t| voice[k] = voice_of(t)),
                (true, false) => self.tuner.process_block(x, |_, _| {}),
                (false, true) => voice.fill(Voice::default()),
                (false, false) => {}
            }
            return;
        }
        for (x, voice) in x.iter_mut().zip(voice) {
            if self.tune_want != self.tune_active {
                self.tune_fade -= 1.0 / (0.004 * self.sr);
                if self.tune_fade <= 0.0 {
                    self.tune_fade = 0.0;
                    self.tune_active = self.tune_want;
                    self.tuner.reset();
                }
            } else if self.tune_fade < 1.0 {
                self.tune_fade = (self.tune_fade + 1.0 / (0.004 * self.sr)).min(1.0);
            }
            if self.tune_active {
                *x = self.tuner.process(*x);
            }
            *x *= self.tune_fade;
            if stack {
                *voice = if self.tune_active { voice_of(&self.tuner) } else { Voice::default() };
            }
        }
    }

    /// Stage 3: stack, double, effects, delay, reverb -> stereo ("Post" slots follow).
    /// Effects that are off and faded out are skipped; their buffers are cleared once so they
    /// restart clean (no stale echoes) when switched on again.
    ///
    /// The stack layers come from the same mono signal (after the "Mid" slot, so a plugin there
    /// and its latency apply to them too) and are added in stereo next to the doubled vocal; their
    /// mono sum also feeds delay and reverb. They skip the doubler: it puts its input in the
    /// centre, which would fold the layers' panning, and they carry their own drift and spread.
    pub fn stage_space(&mut self, x: &[f32], voice: &[Voice], l: &mut [f32], r: &mut [f32]) {
        // what fades out drops out at an exact sample: go one by one until it has
        let n = x.len();
        self.word.clock += n as u64;
        let step = if self.space_fades_out(n) { 1 } else { n.max(1) };
        for a in (0..n).step_by(step) {
            let k = a..(a + step).min(n);
            self.space_block(&x[k.clone()], &voice[k.clone()], &mut l[k.clone()], &mut r[k]);
        }
    }

    fn space_fades_out(&self, n: usize) -> bool {
        (!self.stack_on && self.stacker.is_active())
            || self.dbl.fades_out()
            || self.fx.iter().any(|u| u.fades_out())
            || self.delay.fades_out()
            || self.reverb.fades_out()
            || self.throw_send.fades_out(n)
    }

    /// `stage_space` for a block in which every effect is either running or off throughout.
    fn space_block(&mut self, x: &[f32], voice: &[Voice], ol: &mut [f32], or: &mut [f32]) {
        let n = x.len();
        if self.dbl.is_active() {
            self.dbl_idle = false;
            self.dbl.process_block(x, ol, or);
        } else {
            if !self.dbl_idle {
                self.dbl.reset();
                self.dbl_idle = true;
            }
            ol.copy_from_slice(x);
            or.copy_from_slice(x);
        }
        let (dly, rev, throw) = (self.delay.is_active(), self.reverb.is_active(), self.throw_send.is_active());
        if !dly && !self.dly_idle {
            self.delay.reset();
            self.dly_idle = true;
        }
        if !rev && !self.rev_idle {
            self.reverb.reset();
            self.rev_idle = true;
        }
        let stack = self.stack_runs();
        self.stack_idle |= !stack;
        if !stack && !dly && !rev && !throw && !self.fx.iter().any(|u| u.is_active()) {
            return;
        }
        // dry vocal for the ducking, vocal + layers into the effects
        let mut fx = [0.0; BLOCK];
        let fx = &mut fx[..n];
        fx.copy_from_slice(x);
        let (mut a, mut b) = ([0.0; BLOCK], [0.0; BLOCK]);
        let (a, b) = (&mut a[..n], &mut b[..n]);
        if stack {
            if std::mem::take(&mut self.stack_idle) {
                // nothing was written while it was off: forget the old audio
                self.stacker.reset();
            }
            self.stacker.process_block(x, voice, a, b);
            for k in 0..n {
                ol[k] += a[k];
                or[k] += b[k];
                fx[k] += 0.5 * (a[k] + b[k]);
            }
        }
        for unit in self.fx.iter_mut().filter(|u| u.is_active()) {
            for k in 0..n {
                a[k] = 0.5 * (ol[k] + or[k]);
            }
            unit.process_block(ol, or);
            // echoes and reverb hear the effect too
            for k in 0..n {
                fx[k] += 0.5 * (ol[k] + or[k]) - a[k];
            }
        }
        if !dly && !rev && !throw {
            return;
        }
        let mut presence = [0.0; BLOCK];
        let presence = &mut presence[..n];
        self.ducker.process_block(x, presence);
        // the echoes, then the reverb of vocal and echoes
        if dly {
            self.dly_idle = false;
            self.delay.process_block(fx, presence, a, b);
        } else {
            a.fill(0.0);
            b.fill(0.0);
        }
        if throw {
            for k in 0..n {
                let (tl, tr) = self.throw_send.process(fx[k]);
                a[k] += tl;
                b[k] += tr;
            }
        }
        if rev {
            self.rev_idle = false;
            for k in 0..n {
                fx[k] += 0.35 * (a[k] + b[k]);
            }
            self.reverb.process_block(fx, presence, ol, or);
        }
        for k in 0..n {
            ol[k] += a[k];
            or[k] += b[k];
        }
    }

    /// Stage 4, in place: output gain, limiter (its ceiling also holds a raised output gain),
    /// output meter, beat-fit analysis (`vin`: what `stage_in` returned).
    pub fn stage_out(&mut self, l: &mut [f32], r: &mut [f32], vin: &[f32], beat: &[f32]) {
        if self.out_gain.is_still() {
            let g = self.out_gain.value;
            l.iter_mut().chain(r.iter_mut()).for_each(|v| *v *= g);
        } else {
            for (l, r) in l.iter_mut().zip(r.iter_mut()) {
                let g = self.out_gain.next();
                *l *= g;
                *r *= g;
            }
        }
        self.lim.process_block(l, r);
        self.meters.out_peak = peak(peak(self.meters.out_peak, l), r);
        if self.mix.active {
            for k in 0..l.len() {
                self.mix.push_frame(vin[k], 0.5 * (l[k] + r[k]), beat[k]);
            }
        }
    }

    /// Updates gain reduction meters (call once per buffer).
    pub fn update_meters(&mut self) {
        self.meters.gate_gr = if self.en_gate.s.target() > 0.0 { self.gate.gain_reduction_db() } else { 0.0 };
        self.meters.ds_gr = if self.en_ds.s.target() > 0.0 { self.ds.gain_reduction_db() } else { 0.0 };
        self.meters.c1_gr = if self.en_c1.s.target() > 0.0 { self.c1.gain_reduction_db() } else { 0.0 };
        self.meters.c2_gr = if self.en_c2.s.target() > 0.0 { self.c2.gain_reduction_db() } else { 0.0 };
        self.meters.lim_gr = self.lim.gain_reduction_db();
        self.meters.sm_gr = if self.en_smooth.s.target() > 0.0 { self.smooth.reduction_db() } else { 0.0 };
        self.meters.lvl_ride = if self.en_lvl.s.target() > 0.0 { self.rider.ride_db() } else { 0.0 };
        match (self.tune_active, self.tuner.display()) {
            (true, Some((note, cents))) => {
                self.meters.tune_note = note;
                self.meters.tune_cents = cents;
                self.meters.tune_voiced = true;
            }
            _ => self.meters.tune_voiced = false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Settings;

    /// One sample through the mono stage.
    fn mono(dsp: &mut VoxDsp, x: f32) -> f32 {
        let mut x = [x];
        dsp.stage_mono(&mut x, &[0.0], &mut [Voice::default()]);
        x[0]
    }

    #[test]
    fn full_chain_is_stable_and_finite() {
        let sr = 44100.0;
        let mut dsp = VoxDsp::new(sr);
        let mut s = Settings::default();
        s.gate.enabled = true;
        s.tune.enabled = true;
        s.deesser.enabled = true;
        s.comp1.enabled = true;
        s.comp2.enabled = true;
        s.saturation.enabled = true;
        s.tone.enabled = true;
        s.tone.air_db = 6.0;
        s.doubler.enabled = true;
        s.delay.enabled = true;
        s.delay.feedback_pct = 90.0;
        s.reverb.enabled = true;
        s.reverb.decay_s = 8.0;
        dsp.set(&s, 140.0);
        let mut peak = 0.0f32;
        for i in 0..(sr as usize * 4) {
            let t = i as f32 / sr;
            let x = 0.3 * (std::f32::consts::TAU * 196.0 * t).sin() * if (t * 2.0) as i32 % 2 == 0 { 1.0 } else { 0.0 };
            let (l, r) = dsp.process(x, x, (0.0, 0.0));
            assert!(l.is_finite() && r.is_finite());
            peak = peak.max(l.abs()).max(r.abs());
            if i % 64 == 0 {
                dsp.set(&s, 140.0);
            }
        }
        assert!(peak > 0.05 && peak <= db_to_gain(-1.0) + 1e-4, "peak {peak}");
    }

    #[test]
    fn output_gain_cannot_pass_the_ceiling() {
        let sr = 48000.0;
        let mut dsp = VoxDsp::new(sr);
        let mut s = Settings::default();
        s.limiter.enabled = true;
        s.output_gain_db = 12.0;
        dsp.set(&s, 120.0);
        let ceiling = db_to_gain(s.limiter.ceiling_db);
        let mut peak = 0.0f32;
        for i in 0..(sr as usize) {
            let x = 0.5 * (i as f32 * 0.05).sin();
            let (l, r) = dsp.process(x, x, (f32::NAN, 0.0));
            if i > 4800 {
                peak = peak.max(l.abs()).max(r.abs());
            }
        }
        assert!(peak > 0.5 * ceiling && peak <= ceiling + 1e-4, "peak {peak}, ceiling {ceiling}");
    }

    #[test]
    fn settle_makes_the_tune_latency_final() {
        let mut dsp = VoxDsp::new(48000.0);
        let mut s = Settings::default();
        s.tune.enabled = !s.tune.enabled;
        dsp.set(&s, 120.0);
        assert_ne!(dsp.latency(), dsp.pending_latency());
        dsp.settle();
        assert_eq!(dsp.latency(), dsp.pending_latency());
        // and the first samples are not faded in from silence
        let y = mono(&mut dsp, 0.5);
        assert!(y.is_finite());
    }

    #[test]
    fn module_restarts_clean_after_bypass() {
        let sr = 48000.0;
        let mut dsp = VoxDsp::new(sr);
        let mut s = Settings::default();
        s.eq.enabled = false;
        s.comp1.enabled = true;
        s.comp1.threshold_db = -40.0;
        dsp.set(&s, 120.0);
        // loud signal: the compressor clamps down
        for i in 0..24000 {
            mono(&mut dsp, 0.9 * (i as f32 * 0.07).sin());
        }
        assert!(dsp.c1.gain_reduction_db() < -6.0);
        // off long enough to fade out completely (the 8 ms fade settles after ~130 ms), then on
        s.comp1.enabled = false;
        dsp.set(&s, 120.0);
        for _ in 0..12000 {
            mono(&mut dsp, 0.0);
        }
        s.comp1.enabled = true;
        dsp.set(&s, 120.0);
        mono(&mut dsp, 0.0);
        assert!(dsp.c1.gain_reduction_db() > -0.5, "old gain reduction kept: {}", dsp.c1.gain_reduction_db());
    }

    /// Deterministic test material: sung syllables (220 Hz, vibrato) with "s" bursts, plus a beat.
    fn material(sr: f32, n: usize) -> (Vec<f32>, Vec<f32>) {
        let mut seed = 0x1234_5678u32;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed as f32 / u32::MAX as f32) * 2.0 - 1.0
        };
        let (mut v, mut b) = (Vec::with_capacity(n), Vec::with_capacity(n));
        let (mut ph, mut hp) = (0.0f64, 0.0f32);
        for i in 0..n {
            let t = i as f32 / sr;
            let f = 220.0 * (1.0 + 0.01 * (std::f32::consts::TAU * 5.0 * t).sin()) * if (t * 2.0) as i32 % 2 == 0 { 1.0 } else { 1.12 };
            ph = (ph + f as f64 / sr as f64).fract();
            let syl = (t * 4.0).fract();
            let env = if syl < 0.7 { (syl / 0.05).min(1.0) * ((0.7 - syl) / 0.1).min(1.0) } else { 0.0 };
            let mut x = 0.0;
            for h in 1..=20 {
                x += (std::f64::consts::TAU * ph * h as f64).sin() as f32 / h as f32;
            }
            let noise = rnd();
            let s_env = if syl > 0.75 && syl < 0.95 { 0.15 } else { 0.0 };
            let hs = noise - hp;
            hp = noise;
            v.push(0.25 * env * x + s_env * hs);
            let beat_t = (t * 2.0).fract();
            b.push(0.5 * (std::f32::consts::TAU * 55.0 * beat_t).sin() * (-beat_t * 8.0).exp() + 0.03 * rnd());
        }
        (v, b)
    }

    /// The whole chain, block by block like the plugin, on a mono vocal and a mono beat.
    fn render(s: &Settings, v: &[f32], b: &[f32]) -> Vec<(f32, f32)> {
        let mut dsp = VoxDsp::new(48000.0);
        dsp.set(s, 120.0);
        dsp.settle();
        let mut out = Vec::with_capacity(v.len());
        for (i, (&x, &y)) in v.iter().zip(b).enumerate() {
            if i % 64 == 0 {
                dsp.set(s, 120.0);
            }
            out.push(dsp.process(x, x, (y, y)));
        }
        out
    }

    fn rms_db(x: impl Iterator<Item = f32>) -> f32 {
        let (mut e, mut n) = (0.0f64, 0usize);
        for v in x {
            e += (v * v) as f64;
            n += 1;
        }
        10.0 * (e / n.max(1) as f64 + 1e-30).log10() as f32
    }

    #[test]
    fn new_features_switched_off_change_nothing() {
        use crate::model::{LevelS, StackS};
        // the knobs of a switched-off stack, auto-level, bitcrusher or throw do not reach the
        // sound (bit for bit); presets that use a new feature (presets::tests lists them) are
        // compared with it switched off
        let (v, b) = material(48000.0, 48000);
        for spec in crate::presets::all() {
            let mut s = spec.settings;
            (s.stack.enabled, s.level.enabled, s.delay.throw_pct, s.reverb.throw_pct) = (false, false, 0.0, 0.0);
            (s.delay.mode, s.gate.breath_db, s.saturation.tone_hz) = (DelayMode::Normal, 0.0, 20000.0);
            s.smooth.enabled = false;
            let mut t = s;
            (t.smooth.amount_pct, t.smooth.sens_pct) = (100.0, 100.0);
            t.stack = StackS { enabled: false, semi1: -5.0, level1_pct: 90.0, pan1: 100.0, semi2: 3.0, level2_pct: 80.0, pan2: -100.0, in_key: false, hpf_hz: 900.0, lpf_hz: 3000.0, spread_ms: 2.0 };
            t.level = LevelS { enabled: false, target_db: -11.0, range_db: 12.0, fast: true, beat_follow_pct: 100.0 };
            if s.saturation.mode != SatType::Bitcrush {
                t.saturation.bits = 4.0;
                t.saturation.rate_hz = 2000.0;
            }
            t.delay.throw_beats = 4.0;
            assert!(render(&s, &v, &b) == render(&t, &v, &b), "{}: a switched-off feature changes the sound", spec.name);
        }
    }

    #[test]
    fn rec_mode_changes_the_reported_latency() {
        let sr = 48000.0;
        let mut dsp = VoxDsp::new(sr);
        let lim = dsp.lim.latency();
        let ms = |l: usize| (l - lim) as f32 / sr * 1000.0;
        let mut s = Settings::default();
        s.tune.enabled = true;
        dsp.set(&s, 120.0);
        dsp.settle();
        let normal = dsp.latency();
        s.tune.rec = true;
        dsp.set(&s, 120.0);
        // at once (the plugin's latency gate tells the host once it held for 0.2 s)
        let rec = dsp.latency();
        assert_eq!(rec, dsp.pending_latency());
        assert!(ms(normal) >= 45.0 && (ms(rec) - 14.0).abs() < 1.0, "{} ms / REC {} ms", ms(normal), ms(rec));
        // the audio keeps running through the switch
        for i in 0..9600 {
            assert!(dsp.process(0.3 * (i as f32 * 0.03).sin(), 0.0, (0.0, 0.0)).0.is_finite());
        }
        s.tune.rec = false;
        dsp.set(&s, 120.0);
        assert_eq!(dsp.latency(), normal);
        // with Tune off REC does not matter
        s.tune.enabled = false;
        s.tune.rec = true;
        dsp.set(&s, 120.0);
        dsp.settle();
        assert_eq!(dsp.latency(), lim);
    }

    #[test]
    fn stack_adds_a_layer_an_octave_up() {
        use super::pitch::tests::{measure, voice_like};
        let sr = 48000.0;
        let x = voice_like(sr, 196.0, 72000);
        let silence = vec![0.0; x.len()];
        for tune in [false, true] {
            let mut s = Settings::default();
            s.eq.enabled = false;
            s.limiter.enabled = false;
            // Tune only for the pitch information (layer splices on whole periods, in key)
            s.tune.enabled = tune;
            s.tune.strength_pct = 0.0;
            s.stack.level1_pct = 100.0;
            let dry = render(&s, &x, &silence);
            s.stack.enabled = true;
            let wet = render(&s, &x, &silence);
            // the dry path is untouched: the difference is the layer
            let (l, r): (Vec<f32>, Vec<f32>) = wet.iter().zip(&dry).map(|(w, d)| (w.0 - d.0, w.1 - d.1)).unzip();
            let mono: Vec<f32> = l.iter().zip(&r).map(|(a, b)| a + b).collect();
            let f = measure(sr, &mono[24000..]);
            assert!((1200.0 * (f / 392.0).log2()).abs() < 25.0, "tune {tune}: layer at {f:.1} Hz, want 392");
            let (ll, lr, ld) = (rms_db(l[24000..].iter().copied()), rms_db(r[24000..].iter().copied()), rms_db(dry[24000..].iter().map(|d| d.0)));
            assert!(ll > lr + 3.0, "tune {tune}: layer 1 is panned left ({ll:.1} / {lr:.1} dB)");
            assert!(ll > ld - 12.0 && ll < ld + 3.0, "tune {tune}: layer {ll:.1} dB, dry {ld:.1} dB");
        }
    }

    #[test]
    fn stack_intervals_snap_into_the_key() {
        let mut dsp = VoxDsp::new(48000.0);
        let mut s = Settings::default();
        s.tune.enabled = true;
        s.tune.scale = crate::model::Scale::Major;
        s.stack.enabled = true;
        s.stack.semi1 = 4.0;
        dsp.set(&s, 120.0);
        dsp.settle();
        // a held D (MIDI 62) in C major: a third up is F (+3), not F# (+4)
        let x = super::pitch::tests::voice_like(48000.0, 293.66, 24000);
        for (i, &v) in x.iter().enumerate() {
            if i % 64 == 0 {
                dsp.set(&s, 120.0);
            }
            dsp.process(v, v, (0.0, 0.0));
        }
        assert_eq!(dsp.stack_semi[0], 3.0);
        // the fifth stays a fifth (A is in C major)
        assert_eq!(dsp.stack_semi[1], 7.0);
        s.stack.in_key = false;
        dsp.set(&s, 120.0);
        assert_eq!(dsp.stack_semi[0], 4.0);
    }

    #[test]
    fn throw_switch_and_smooth_listen() {
        let sr = 48000.0;
        let x = super::pitch::tests::voice_like(sr, 196.0, 48000);
        let silence = vec![0.0; 48000];
        let e = |y: &[(f32, f32)]| y.iter().map(|o| o.0 * o.0).sum::<f32>();
        // delay module off: the switch still throws, and nothing rings without it
        let run = |throw: bool| {
            let mut dsp = VoxDsp::new(sr);
            let s = Settings::default();
            dsp.set(&s, 120.0);
            let mut y = Vec::new();
            for (i, &v) in x.iter().chain(&silence).enumerate() {
                if i % 64 == 0 {
                    dsp.set_throw_now(throw && i < 48000);
                    dsp.set(&s, 120.0);
                }
                y.push(dsp.process(v, v, (0.0, 0.0)));
            }
            e(&y[52800..])
        };
        assert!(run(false) < 1e-6 && run(true) > 1.0, "{} {}", run(false), run(true));
        // listening to Smooth: kept + removed = the signal without Smooth
        let run = |on: bool, listen: bool| {
            let mut dsp = VoxDsp::new(sr);
            let mut s = Settings::default();
            s.limiter.enabled = false;
            s.smooth = crate::model::SmoothS { enabled: on, amount_pct: 100.0, sens_pct: 100.0 };
            dsp.set_smooth_listen(listen);
            dsp.set(&s, 120.0);
            x.iter().map(|&v| dsp.process(v, v, (0.0, 0.0)).0).collect::<Vec<f32>>()
        };
        let (dry, kept, removed) = (run(false, false), run(true, false), run(true, true));
        let mut peak = 0.0f32;
        for i in 24000..48000 {
            assert!((dry[i] - kept[i] - removed[i]).abs() < 2e-3, "{i}: {} {} {}", dry[i], kept[i], removed[i]);
            peak = peak.max(removed[i].abs());
        }
        assert!(peak > 1e-3, "nothing removed: {peak}");
    }

    /// The chain gives the same bit for bit whatever pieces it is fed in, also while modules
    /// switch on and off.
    #[test]
    fn block_lengths_do_not_change_the_sound() {
        let (v, b) = material(48000.0, 2 * 48000);
        let mut on = Settings::default();
        for m in crate::model::Replaces::ALL.iter().filter(|m| **m != crate::model::Replaces::Nothing) {
            on.set_module_enabled(*m, true);
        }
        (on.eq.analog_pct, on.tone.analog_pct) = (50.0, 50.0);
        (on.smooth.enabled, on.stack.enabled, on.level.enabled) = (true, true, true);
        (on.fx1.enabled, on.fx2.enabled, on.fx2.kind) = (true, true, FxType::Phaser);
        let off = Settings::default();
        let run = |lens: &[usize]| {
            let mut dsp = VoxDsp::new(48000.0);
            let (mut out, mut at, mut k) = (Vec::new(), 0, 0);
            while at < v.len() {
                if at % BLOCK == 0 {
                    dsp.set(if (at / 24_000) % 2 == 0 { &on } else { &off }, 120.0);
                }
                let n = lens[k % lens.len()].min(BLOCK - at % BLOCK).min(v.len() - at);
                k += 1;
                let (mut l, mut r) = (v[at..at + n].to_vec(), v[at..at + n].to_vec());
                let beat: Vec<_> = b[at..at + n].iter().map(|b| (*b, *b)).collect();
                dsp.process_block(&mut l, &mut r, &beat);
                out.extend(l.into_iter().zip(r));
                at += n;
            }
            out
        };
        let single = run(&[1]);
        assert!(single.iter().any(|o| o.0.abs() > 0.05));
        for lens in [&[BLOCK][..], &[7, 1, 30, 64, 13]] {
            let first = run(lens).iter().zip(&single).position(|(a, b)| a != b);
            assert_eq!(first, None, "pieces of {lens:?} differ from single samples");
        }
    }

    /// Tempo-synced effects sit on the song's grid in what the host plays: it takes the whole
    /// latency off, so only the part in front of the effects may move their cycle.
    #[test]
    fn effects_run_on_the_song_grid() {
        use crate::model::{FxRate, FxS, FxType};
        let sr = 48000.0f32;
        for tune in [false, true] {
            let mut s = Settings::default();
            s.eq.enabled = false;
            s.limiter.enabled = false;
            s.tune.enabled = tune;
            s.fx1 = FxS { enabled: true, kind: FxType::Tremolo, rate: FxRate::Quarter, amount_pct: 100.0, color_pct: 0.0, mix_pct: 100.0 };
            let mut dsp = VoxDsp::new(sr);
            dsp.set(&s, 120.0);
            dsp.settle();
            let mut out = Vec::new();
            for i in 0..110_000 {
                if i % 64 == 0 {
                    dsp.set_song_pos(Some(i as f64 / 24_000.0), 120.0, dsp.latency_before_effects());
                    dsp.set(&s, 120.0);
                }
                let x = 0.2 * (i as f32 * 0.4).sin();
                out.push(dsp.process(x, x, (0.0, 0.0)).0.abs());
            }
            // the tremolo is quietest at three quarters of each beat
            let quietest = 90_000 + dsp.latency();
            let level = |i: usize| out[i - 32..i + 32].iter().fold(0.0f32, |m, v| m.max(*v));
            let edge = |step: i64| (0..12_000i64).find(|k| level((quietest as i64 + k * step) as usize) > 0.05).unwrap();
            let off = (edge(1) - edge(-1)) as f32 / 2.0 / 48.0;
            assert!(off.abs() < 0.3, "tune {tune}: {off} ms off the beat");
        }
    }

    /// "Throw" and the effect switches are automated for single words. The automation comes with
    /// the input, the effects sit behind Tune's latency: without waiting for the audio they took
    /// the end of the word before along and missed the last 46 ms of the word.
    #[test]
    fn word_switches_meet_their_word() {
        use crate::model::{DelaySync, FxRate, FxS, FxType};
        // clicks every 5 ms; the switch is on from 0.5 to 0.8 s
        let (from, to, n) = (24_000usize, 38_400usize, 100_000usize);
        for tune in [false, true] {
            for fx in [false, true] {
                let mut s = Settings::default();
                s.eq.enabled = false;
                s.limiter.enabled = false;
                s.tune.enabled = tune;
                (s.delay.sync, s.delay.feedback_pct) = (DelaySync::Half, 0.0);
                let mut lat = 0;
                let mut run = |switch: bool| -> Vec<f32> {
                    let mut dsp = VoxDsp::new(48000.0);
                    dsp.set(&s, 120.0);
                    dsp.settle();
                    lat = dsp.latency();
                    (0..n)
                        .map(|i| {
                            if i % 64 == 0 {
                                let on = switch && (from..to).contains(&i);
                                let mut t = s;
                                t.fx1 = FxS { enabled: on && fx, kind: FxType::Phone, rate: FxRate::Quarter, amount_pct: 100.0, color_pct: 0.0, mix_pct: 100.0 };
                                dsp.set_throw_now(on && !fx);
                                dsp.set_song_pos(None, 120.0, dsp.latency_before_effects());
                                dsp.set(&t, 120.0);
                            }
                            let x = if i % 240 == 0 { 0.5 } else { 0.0 };
                            dsp.process(x, x, (0.0, 0.0)).0
                        })
                        .collect()
                };
                let (dry, wet) = (run(false), run(true));
                // a half note at 120 BPM later for the throw
                let base = (from + lat + if fx { 0 } else { 48_000 }) as f32;
                let differs = |i: &usize| (dry[*i] - wet[*i]).abs() > 0.02;
                let first = ((0..n).find(differs).unwrap() as f32 - base) / 48.0;
                let last = ((0..n).rev().find(differs).unwrap() as f32 - base) / 48.0;
                // (the send fades in and out over 8 ms)
                assert!((0.0..=6.0).contains(&first) && (294.0..=310.0).contains(&last), "tune {tune}, effect {fx}: {first:.0} to {last:.0} of 0 to 300 ms");
            }
        }
    }

    #[test]
    fn stack_stays_in_key_with_pitch() {
        // beat in A minor, Pitch +4: the key to set is F minor. Singing F comes out as A; the
        // layers must stay octave and fifth
        let mut dsp = VoxDsp::new(48000.0);
        let mut s = Settings::default();
        s.tune.enabled = true;
        (s.tune.key, s.tune.scale) = (crate::model::Key::F, crate::model::Scale::Minor);
        s.tune.pitch_semi = 4.0;
        s.stack.enabled = true;
        (s.stack.semi1, s.stack.semi2) = (12.0, 7.0);
        dsp.set(&s, 120.0);
        dsp.settle();
        let x = super::pitch::tests::voice_like(48000.0, 349.23, 24000);
        for (i, &v) in x.iter().enumerate() {
            if i % 64 == 0 {
                dsp.set(&s, 120.0);
            }
            dsp.process(v, v, (0.0, 0.0));
        }
        assert_eq!(dsp.stack_semi, [12.0, 7.0]);
    }

    #[test]
    fn auto_level_converges() {
        let sr = 48000.0;
        let x = super::pitch::tests::voice_like(sr, 196.0, 4 * 48000);
        let x_db = rms_db(x.iter().copied());
        let silence = vec![0.0; x.len()];
        // (input RMS, expected output RMS): -18 dB target, at most 6 dB either way
        for (in_db, want) in [(-22.0f32, -18.0f32), (-13.0, -18.0), (-30.0, -24.0)] {
            let g = 10f32.powf((in_db - x_db) / 20.0);
            let v: Vec<f32> = x.iter().map(|s| s * g).collect();
            let mut s = Settings::default();
            s.eq.enabled = false;
            s.limiter.enabled = false;
            s.level.enabled = true;
            let y = render(&s, &v, &silence);
            let out = rms_db(y[3 * 48000..].iter().map(|o| o.0));
            assert!((out - want).abs() < 1.0, "input {in_db} dB: output {out:.1} dB, want {want}");
        }
    }

    #[test]
    fn color_and_space_extras_are_wired() {
        let (v, b) = material(48000.0, 48000);
        let mut s = Settings::default();
        s.saturation.enabled = true;
        s.saturation.drive_db = 18.0;
        let mut outs = Vec::new();
        for mode in SatType::ALL {
            s.saturation.mode = *mode;
            outs.push(render(&s, &v, &b));
        }
        for i in 0..outs.len() {
            for j in i + 1..outs.len() {
                assert!(outs[i] != outs[j], "saturation modes {i} and {j} sound the same");
            }
        }
        s.saturation.mode = SatType::Bitcrush;
        let crushed = render(&s, &v, &b);
        s.saturation.bits = 14.0;
        assert!(render(&s, &v, &b) != crushed, "bits");
        s.saturation.tone_hz = 3000.0;
        let dark = render(&s, &v, &b);
        let hf = |y: &[(f32, f32)]| rms_db(y.windows(2).map(|w| w[1].0 - w[0].0));
        assert!(hf(&dark) < hf(&crushed) - 3.0, "tone low-pass");

        // throws need a phrase of at least 0.4 s, then a pause
        let mut v = super::pitch::tests::voice_like(48000.0, 196.0, 38400);
        v.resize(72000, 0.0);
        let b = vec![0.0; v.len()];
        let mut s = Settings::default();
        s.delay.enabled = true;
        s.delay.mix_pct = 50.0;
        s.reverb.enabled = true;
        let base = render(&s, &v, &b);
        let mut t = s;
        t.delay.mode = DelayMode::Reverse;
        assert!(render(&t, &v, &b) != base, "delay mode");
        let mut t = s;
        t.delay.throw_pct = 100.0;
        assert!(render(&t, &v, &b) != base, "delay throw");
        let mut t = s;
        t.reverb.throw_pct = 100.0;
        assert!(render(&t, &v, &b) != base, "reverb throw");
    }

    /// Without a beat FL puts the vocal itself on the sidechain: that is no beat on the vocal
    /// track, and tips and mic profile have to work, also with a profile already running.
    #[test]
    fn vocal_mirrored_on_the_sidechain_is_a_clean_vocal() {
        let sr = 48000.0;
        let x = super::pitch::tests::voice_like(sr, 196.0, 12 * 48000);
        let curve = crate::mic::MicCurve { on: true, gain_db: 4.0, hpf_hz: 90.0, eq_db: [-4.0, -5.0, 2.0, 4.0, 3.0, 5.0], gate_db: -60.0 };
        for mic in [crate::mic::MicCurve::default(), curve] {
            let mut dsp = VoxDsp::new(sr);
            dsp.set_mic(&mic);
            dsp.set(&Settings::default(), 120.0);
            dsp.settle();
            dsp.analysis_start(0.0, 0.0);
            for &v in &x {
                dsp.process(0.5 * v, 0.5 * v, (0.5 * v, 0.5 * v));
            }
            dsp.analysis_stop();
            let mut r = dsp.analysis_done.take().unwrap().to_result();
            r.mic = mic;
            assert!(r.vocal_present && r.beat.is_none() && r.fit.is_none(), "corr {}", r.sidechain_corr);
            assert!(!r.beat_in_vocal());
            assert!(crate::mic::measure(&r).is_ok(), "{:?}", crate::mic::measure(&r));
            assert!(crate::check::tips(&r, &Settings::default(), &mic).iter().all(|t| !t.title.contains("Beat")));
        }
    }

    #[test]
    fn analysis_result_is_handed_over_as_plain_data() {
        let (v, b) = material(48000.0, 96000);
        let mut dsp = VoxDsp::new(48000.0);
        dsp.set(&Settings::default(), 120.0);
        dsp.analysis_start(0.0, 0.0);
        for (&x, &y) in v.iter().zip(&b) {
            dsp.process(x, x, (y, y));
        }
        dsp.analysis_stop();
        assert!(!dsp.analysis_active());
        let r = dsp.analysis_done.take().expect("summary").to_result();
        assert!(r.vocal_present && r.active_seconds > 1.0 && r.fit.is_some(), "{r:?}");
        // a second stop does nothing
        dsp.analysis_stop();
        assert!(dsp.analysis_done.is_none());
    }

    /// An unstable plugin in front of VoxChain sends every finite value on its way to infinity.
    /// Squared, those used to overflow into the envelopes: silence or NaN until the next stop.
    #[test]
    fn recovers_from_an_exploding_input() {
        let (v, b) = material(48000.0, 6 * 48000);
        let mut s = Settings::default();
        s.gate.enabled = true;
        s.gate.breath_db = 12.0;
        s.tune.enabled = true;
        s.deesser.enabled = true;
        s.level.enabled = true;
        s.level.beat_follow_pct = 100.0;
        s.comp1.enabled = true;
        s.comp2.enabled = true;
        s.saturation.enabled = true;
        s.tone.enabled = true;
        (s.tone.air_db, s.tone.analog_pct) = (6.0, 50.0);
        s.smooth.enabled = true;
        s.stack.enabled = true;
        s.doubler.enabled = true;
        (s.fx1.enabled, s.fx1.kind) = (true, crate::model::FxType::Ott);
        s.delay.enabled = true;
        s.reverb.enabled = true;
        for limiter in [true, false] {
            s.limiter.enabled = limiter;
            let clean = render(&s, &v, &b);
            let (mut v2, mut b2) = (v.clone(), b.clone());
            for i in 0..128 {
                let x = 10f32.powf(i as f32 * 0.3) * if i % 2 == 0 { 1.0 } else { -1.0 };
                v2[48000 + i] = x;
                b2[48000 + i] = x;
            }
            let out = render(&s, &v2, &b2);
            assert!(out.iter().all(|o| o.0.is_finite() && o.1.is_finite()), "limiter {limiter}: NaN or inf in the output");
            let end = |y: &[(f32, f32)]| rms_db(y[5 * 48000..].iter().map(|o| o.0 + o.1));
            assert!((end(&out) - end(&clean)).abs() < 1.0, "limiter {limiter}: {:.1} dB afterwards, {:.1} dB without the explosion", end(&out), end(&clean));
        }
    }

    #[test]
    fn neutral_chain_is_transparent_apart_from_latency() {
        let sr = 48000.0;
        let mut dsp = VoxDsp::new(sr);
        let mut s = Settings::default();
        s.eq.enabled = false;
        s.limiter.enabled = false;
        dsp.set(&s, 120.0);
        let lat = dsp.latency();
        let input: Vec<f32> = (0..9600).map(|i| 0.25 * (i as f32 * 0.013).sin()).collect();
        let out: Vec<f32> = input.iter().map(|&x| dsp.process(x, x, (0.0, 0.0)).0).collect();
        for i in 6000..9600 {
            assert!((out[i] - input[i - lat]).abs() < 1e-3, "sample {i}: {} vs {}", out[i], input[i - lat]);
        }
    }
}

#[cfg(test)]
mod bench {
    use super::*;
    use crate::model::Settings;

    #[test]
    #[ignore]
    fn cpu_load_full_chain() {
        let sr = 48000.0;
        let mut dsp = VoxDsp::new(sr);
        let mut s = Settings::default();
        s.gate.enabled = true;
        s.tune.enabled = true;
        s.tune.scale = crate::model::Scale::Minor;
        s.deesser.enabled = true;
        s.comp1.enabled = true;
        s.comp2.enabled = true;
        s.saturation.enabled = true;
        s.tone.enabled = true;
        s.doubler.enabled = true;
        s.delay.enabled = true;
        s.reverb.enabled = true;
        dsp.set(&s, 140.0);
        let secs = 10.0;
        let n = (sr * secs) as usize;
        let t0 = std::time::Instant::now();
        let mut acc = 0.0f32;
        for i in 0..n {
            let t = i as f32 / sr;
            let f = 180.0 + 40.0 * (t * 0.5).sin();
            let x = 0.2 * (std::f32::consts::TAU * f * t).sin().signum() * 0.5;
            let (l, r) = dsp.process(x, x, (0.0, 0.0));
            acc += l + r;
            if i % 64 == 0 {
                dsp.set(&s, 140.0);
            }
        }
        let el = t0.elapsed().as_secs_f32();
        eprintln!("processed {secs}s of audio in {el:.3}s -> {:.1}% of one core (acc {acc})", el / secs * 100.0);
    }
}

//! The complete vocal chain DSP.
//!
//! Signal flow (mono core, stereo effects):
//! input gain -> gate -> tune -> clean-up EQ -> de-esser -> comp 1 (FET) -> comp 2 (opto)
//! -> saturation -> tone/air EQ -> doubler + delay + reverb -> limiter -> output gain

pub mod analyzer;
pub mod biquad;
pub mod color;
pub mod dynamics;
pub mod mix;
pub mod pitch;
pub mod space;
pub mod tune;
pub mod util;

use crate::model::{SatType, Settings, Slope};
use analyzer::Analyzer;
use color::{CleanEq, CleanEqSettings, SatMode, Saturator, ToneEq, ToneSettings};
use dynamics::{CompStyle, Compressor, DeEsser, Gate, Limiter};
use mix::MixAnalyzer;
use tune::Tuner;
use space::{Doubler, Ducker, Reverb, StereoDelay};
use util::{db_to_gain, Smooth};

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
}

/// Serial-module bypass crossfade.
struct Enable {
    s: Smooth,
}

impl Enable {
    fn new(sr: f32, on: bool) -> Self {
        let mut s = Smooth::new(if on { 1.0 } else { 0.0 });
        s.set_time(8.0, sr);
        Self { s }
    }
    #[inline]
    fn set(&mut self, on: bool) {
        self.s.set_target(if on { 1.0 } else { 0.0 });
    }
    /// Returns None when fully bypassed (skip processing), else the wet amount.
    #[inline]
    fn amount(&mut self) -> Option<f32> {
        let v = self.s.next();
        if v <= 0.0 && self.s.target() <= 0.0 {
            None
        } else {
            Some(v)
        }
    }
}

#[inline]
fn run<F: FnMut(f32) -> f32>(en: &mut Enable, x: f32, mut f: F) -> f32 {
    match en.amount() {
        None => x,
        Some(a) if a >= 1.0 => f(x),
        Some(a) => {
            let y = f(x);
            x + (y - x) * a
        }
    }
}

pub struct VoxDsp {
    sr: f32,
    dbl_idle: bool,
    dly_idle: bool,
    rev_idle: bool,
    in_gain: Smooth,
    out_gain: Smooth,
    gate: Gate,
    tuner: Tuner,
    eq: CleanEq,
    ds: DeEsser,
    c1: Compressor,
    c2: Compressor,
    sat: Saturator,
    tone: ToneEq,
    dbl: Doubler,
    ducker: Ducker,
    delay: StereoDelay,
    reverb: Reverb,
    lim: Limiter,
    en_gate: Enable,
    en_eq: Enable,
    en_ds: Enable,
    en_c1: Enable,
    en_c2: Enable,
    en_sat: Enable,
    en_tone: Enable,
    dbl_on: bool,
    dly_on: bool,
    rev_on: bool,
    // tune switching (changes latency, so it is a hard switch with a short fade)
    tune_active: bool,
    tune_want: bool,
    tune_fade: f32,
    pub analyzer: Analyzer,
    pub mix: MixAnalyzer,
    pub meters: Meters,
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
            in_gain,
            out_gain,
            gate: Gate::new(sr),
            tuner: Tuner::new(sr),
            eq: CleanEq::new(sr),
            ds: DeEsser::new(sr),
            c1: Compressor::new(sr, CompStyle::Fet),
            c2: Compressor::new(sr, CompStyle::Opto),
            sat: Saturator::new(sr),
            tone: ToneEq::new(sr),
            dbl: Doubler::new(sr),
            ducker: Ducker::new(sr),
            delay: StereoDelay::new(sr),
            reverb: Reverb::new(sr),
            lim: Limiter::new(sr),
            en_gate: Enable::new(sr, false),
            en_eq: Enable::new(sr, true),
            en_ds: Enable::new(sr, false),
            en_c1: Enable::new(sr, false),
            en_c2: Enable::new(sr, false),
            en_sat: Enable::new(sr, false),
            en_tone: Enable::new(sr, false),
            dbl_on: false,
            dly_on: false,
            rev_on: false,
            tune_active: false,
            tune_want: false,
            tune_fade: 1.0,
            analyzer: Analyzer::new(sr),
            mix: MixAnalyzer::new(sr),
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

    pub fn reset(&mut self) {
        self.gate.reset();
        self.tuner.reset();
        self.eq.reset();
        self.ds.reset();
        self.c1.reset();
        self.c2.reset();
        self.sat.reset();
        self.tone.reset();
        self.dbl.reset();
        self.ducker.reset();
        self.delay.reset();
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

        self.tune_want = s.tune.enabled;
        self.tuner.set_params(s.tune.key.index(), s.tune.scale.index(), s.tune.retune_ms, s.tune.strength_pct / 100.0);
        self.tuner.set_humanize(s.tune.humanize_pct / 100.0, s.tune.flex_pct / 100.0);
        self.tuner.set_shift(s.tune.pitch_semi, s.tune.formant_semi);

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
        });

        self.en_ds.set(s.deesser.enabled);
        self.ds.set_params(s.deesser.freq_hz, s.deesser.threshold_db, s.deesser.range_db);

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
        };
        self.sat.set_params(mode, s.saturation.drive_db, s.saturation.mix_pct / 100.0);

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
        });

        self.dbl_on = s.doubler.enabled;
        let d = &s.doubler;
        self.dbl.set_params(
            if d.enabled { d.amount_pct / 100.0 } else { 0.0 },
            d.width_pct / 100.0,
            d.delay_ms,
            d.detune_cents,
        );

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

        self.lim.enabled = s.limiter.enabled;
        self.lim.set_params(s.limiter.drive_db, s.limiter.ceiling_db, s.limiter.release_ms, sr);
    }

    /// Whether the tune on/off state is about to change latency.
    pub fn pending_latency(&self) -> usize {
        self.lim.latency() + if self.tune_want { self.tuner.latency() } else { 0 }
    }

    // ------------------------------------------------------------------ analysis control

    pub const ANALYSIS_SECONDS: f32 = 30.0;

    pub fn analysis_start(&mut self, input_gain_db: f32, output_gain_db: f32) {
        self.analyzer.max_seconds = Self::ANALYSIS_SECONDS;
        self.analyzer.start(input_gain_db);
        self.mix.start(output_gain_db);
    }

    pub fn analysis_stop(&mut self) {
        if !self.analyzer.active {
            return;
        }
        self.analyzer.stop();
        self.mix.stop();
        if let Some(r) = self.analyzer.finished.as_mut() {
            r.beat = self.mix.beat_result();
            r.fit = self.mix.fit_result();
            r.sidechain_corr = self.mix.input_correlation();
        }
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

    /// Processes one stereo sample. `beat` is the (optional) sidechain input.
    #[inline]
    /// The whole chain for one sample (no plugin slots). Same as running the four stages.
    pub fn process(&mut self, l: f32, r: f32, beat: (f32, f32)) -> (f32, f32) {
        let vin = self.stage_in(l, r, beat);
        let x = self.stage_mono(vin);
        let (sl, sr) = self.stage_space(x);
        self.stage_out(sl, sr, vin, beat)
    }

    /// Stage 1: input gain, input/beat meters, analysis. Returns the mono vocal ("Pre" slots follow).
    pub fn stage_in(&mut self, l: f32, r: f32, beat: (f32, f32)) -> f32 {
        // never let a broken host sample (NaN/Inf) into the filter states
        let x = 0.5 * (l + r);
        let x = if x.is_finite() { x } else { 0.0 };
        let beat = if beat.0.is_finite() && beat.1.is_finite() { beat } else { (0.0, 0.0) };
        let vin = x * self.in_gain.next();
        self.meters.in_peak = self.meters.in_peak.max(vin.abs());
        let beat_mono = 0.5 * (beat.0 + beat.1);
        self.meters.beat_peak = self.meters.beat_peak.max(beat_mono.abs());
        if self.analyzer.active {
            self.analyzer.push(vin);
        }
        vin
    }

    /// Stage 2: gate, tune, EQ, de-esser, compressors, saturation, tone ("Mid" slots follow).
    pub fn stage_mono(&mut self, mut x: f32) -> f32 {
        x = run(&mut self.en_gate, x, |v| self.gate.process(v));

        // tune: hard switch with a 4 ms fade out/in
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
            x = self.tuner.process(x);
        }
        x *= self.tune_fade;

        x = run(&mut self.en_eq, x, |v| self.eq.process(v));
        x = run(&mut self.en_ds, x, |v| self.ds.process(v));
        x = run(&mut self.en_c1, x, |v| self.c1.process(v));
        x = run(&mut self.en_c2, x, |v| self.c2.process(v));
        x = run(&mut self.en_sat, x, |v| self.sat.process(v));
        run(&mut self.en_tone, x, |v| self.tone.process(v))
    }

    /// Stage 3: double, delay, reverb -> stereo ("Post" slots follow).
    /// Effects that are off and faded out are skipped; their buffers are cleared once so they
    /// restart clean (no stale echoes) when switched on again.
    pub fn stage_space(&mut self, x: f32) -> (f32, f32) {
        let (mut ol, mut or) = if self.dbl.is_active() {
            self.dbl_idle = false;
            self.dbl.process(x)
        } else {
            if !self.dbl_idle {
                self.dbl.reset();
                self.dbl_idle = true;
            }
            (x, x)
        };
        let dly = self.delay.is_active();
        let rev = self.reverb.is_active();
        if !dly && !self.dly_idle {
            self.delay.reset();
            self.dly_idle = true;
        }
        if !rev && !self.rev_idle {
            self.reverb.reset();
            self.rev_idle = true;
        }
        if !dly && !rev {
            return (ol, or);
        }
        let presence = self.ducker.process(x);
        let (dl, dr) = if dly {
            self.dly_idle = false;
            self.delay.process(x, presence)
        } else {
            (0.0, 0.0)
        };
        if rev {
            self.rev_idle = false;
            let (rl, rr) = self.reverb.process(x + 0.35 * (dl + dr), presence);
            ol += rl;
            or += rr;
        }
        (ol + dl, or + dr)
    }

    /// Stage 4: limiter, output gain, output meter, beat-fit analysis.
    pub fn stage_out(&mut self, l: f32, r: f32, vin: f32, beat: (f32, f32)) -> (f32, f32) {
        let (ol, or) = self.lim.process(l, r);
        let g = self.out_gain.next();
        let (ol, or) = (ol * g, or * g);
        self.meters.out_peak = self.meters.out_peak.max(ol.abs().max(or.abs()));
        if self.mix.active {
            self.mix.push(vin, 0.5 * (ol + or), 0.5 * (beat.0 + beat.1));
        }
        (ol, or)
    }

    /// Updates gain reduction meters (call once per buffer).
    pub fn update_meters(&mut self) {
        self.meters.gate_gr = if self.en_gate.s.target() > 0.0 { self.gate.gain_reduction_db() } else { 0.0 };
        self.meters.ds_gr = if self.en_ds.s.target() > 0.0 { self.ds.gain_reduction_db() } else { 0.0 };
        self.meters.c1_gr = if self.en_c1.s.target() > 0.0 { self.c1.gain_reduction_db() } else { 0.0 };
        self.meters.c2_gr = if self.en_c2.s.target() > 0.0 { self.c2.gain_reduction_db() } else { 0.0 };
        self.meters.lim_gr = self.lim.gain_reduction_db();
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

//! Dynamics processors: noise gate with de-breath, de-esser, compressors (FET / opto style),
//! the look-ahead output limiter and the auto-level rider.
//!
//! Parameters that would step audibly (makeup, mix, threshold, drive, ceiling, crossover) glide
//! per sample; settings given before the first sample (or after `reset()`) apply at once.

use super::biquad::{Biquad, Biquad2, Coeffs};
use super::util::{db_to_gain, gain_to_db, peak, select, tc_coeff};
use super::BLOCK;

/// Moves `v` towards `t` (one-pole coefficient `c`), snapping when closer than `eps`.
#[inline]
fn glide(v: &mut f32, t: f32, c: f32, eps: f32) {
    *v = t + (*v - t) * c;
    if (*v - t).abs() < eps {
        *v = t;
    }
}

// ---------------------------------------------------------------------------------------------
// Gate
// ---------------------------------------------------------------------------------------------

/// Noise gate / downward expander with hysteresis and hold. The side chain is high-passed so
/// rumble and plosive thumps don't keep it open.
pub struct Gate {
    sr: f32,
    sc_hp: Biquad,
    env: f32,
    env_rel: f32,
    gain: f32,
    open: bool,
    hold_left: usize,
    // derived params
    open_lin: f32,
    close_lin: f32,
    floor: f32,
    att: f32,
    rel: f32,
    hold: usize,
    breath: Breath,
}

impl Gate {
    pub fn new(sr: f32) -> Self {
        let mut g = Self {
            sr,
            sc_hp: Biquad::new(Coeffs::highpass(sr, 120.0, 0.707)),
            env: 0.0,
            env_rel: tc_coeff(8.0, sr),
            gain: 1.0,
            open: true,
            hold_left: 0,
            open_lin: 0.0,
            close_lin: 0.0,
            floor: 0.0,
            att: 0.0,
            rel: 0.0,
            hold: 0,
            breath: Breath::new(sr),
        };
        g.set_params(-50.0, 18.0, 1.0, 40.0, 150.0);
        g
    }

    pub fn set_params(&mut self, thresh_db: f32, range_db: f32, attack_ms: f32, hold_ms: f32, release_ms: f32) {
        self.open_lin = db_to_gain(thresh_db);
        self.close_lin = db_to_gain(thresh_db - 4.0); // 4 dB hysteresis
        self.floor = db_to_gain(-range_db.max(0.0));
        self.att = tc_coeff(attack_ms.max(0.05), self.sr);
        self.rel = tc_coeff(release_ms.max(1.0), self.sr);
        self.hold = (hold_ms.max(0.0) * 0.001 * self.sr) as usize;
    }

    /// De-breath: how far breaths are turned down (0..24 dB, 0 = off, then the gate behaves
    /// exactly as before).
    pub fn set_breath(&mut self, breath_db: f32) {
        self.breath.set_depth(breath_db);
    }

    /// Current de-breath reduction in dB (<= 0); also part of `gain_reduction_db`.
    pub fn breath_reduction_db(&self) -> f32 {
        gain_to_db(self.breath.gain).min(0.0)
    }

    /// Whether the de-breath currently hears a breath.
    pub fn breath_detected(&self) -> bool {
        self.breath.breath
    }

    pub fn reset(&mut self) {
        self.env = 0.0;
        self.gain = 1.0;
        self.open = true;
        self.hold_left = 0;
        self.sc_hp.reset();
        self.breath.reset();
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let sc = self.sc_hp.process(x);
        let s = sc.abs();
        self.env = if s > self.env { s } else { s + (self.env - s) * self.env_rel };
        if self.env > self.open_lin {
            self.open = true;
            self.hold_left = self.hold;
        } else if self.env < self.close_lin {
            if self.hold_left > 0 {
                self.hold_left -= 1;
            } else {
                self.open = false;
            }
        }
        let target = if self.open { 1.0 } else { self.floor };
        let c = select(target > self.gain, self.att, self.rel);
        self.gain = target + (self.gain - target) * c;
        let y = x * self.gain;
        if self.breath.active() {
            y * self.breath.process(sc)
        } else {
            y
        }
    }

    /// A block, in place.
    pub fn process_block(&mut self, x: &mut [f32]) {
        x.iter_mut().for_each(|x| *x = self.process(*x));
    }

    /// Gate plus de-breath reduction in dB (<= 0).
    pub fn gain_reduction_db(&self) -> f32 {
        gain_to_db(self.gain * self.breath.gain).min(0.0)
    }
}

/// Decisions of the de-breath happen every this many samples.
const BREATH_TICK: u32 = 32;

/// De-breath: finds breaths and turns them down. A breath is unvoiced (little energy below
/// 1 kHz, many zero crossings), has its energy mostly between 1 and 6 kHz (sibilants lie
/// higher), is at least 6 dB quieter than the recent singing but 6 dB above the noise floor,
/// and lasts longer than 80 ms. No look-ahead and no pitch detection: two one-pole band splits,
/// a zero-crossing rate and the levels; the gain goes down in 10 ms and back up in 60 ms.
struct Breath {
    sr: f32,
    /// gain for breaths (1 = off)
    depth: f32,
    gain: f32,
    down: f32,
    up: f32,
    lp1: f32,
    lp2: f32,
    c1: f32,
    c2: f32,
    e_low: f32,
    e_mid: f32,
    e_high: f32,
    e_c: f32,
    zc: f32,
    zc_c: f32,
    pos: bool,
    tick: u32,
    /// loudest recent singing (dB), decays 1.5 dB/s
    voiced_db: f32,
    voiced_decay: f32,
    /// noise floor (dB): follows dips at once, creeps up 4 dB/s while nothing is sung
    floor_db: f32,
    floor_rise: f32,
    /// decisions in a row that looked like a breath
    run: u32,
    min_run: u32,
    breath: bool,
}

impl Breath {
    fn new(sr: f32) -> Self {
        let tick_s = BREATH_TICK as f32 / sr;
        let pole = |hz: f32| 1.0 - (-2.0 * std::f32::consts::PI * hz / sr).exp();
        Self {
            sr,
            depth: 1.0,
            gain: 1.0,
            down: tc_coeff(10.0, sr),
            up: tc_coeff(60.0, sr),
            lp1: 0.0,
            lp2: 0.0,
            c1: pole(1000.0),
            c2: pole(6000.0),
            e_low: 0.0,
            e_mid: 0.0,
            e_high: 0.0,
            e_c: 1.0 - tc_coeff(15.0, sr),
            zc: 0.0,
            zc_c: 1.0 - tc_coeff(20.0, sr),
            pos: false,
            tick: 0,
            voiced_db: -120.0,
            voiced_decay: 1.5 * tick_s,
            floor_db: -90.0,
            floor_rise: 4.0 * tick_s,
            run: 0,
            min_run: (0.080 / tick_s) as u32,
            breath: false,
        }
    }

    fn set_depth(&mut self, db: f32) {
        self.depth = db_to_gain(-db.clamp(0.0, 24.0));
    }

    #[inline]
    fn active(&self) -> bool {
        self.depth < 1.0 || self.gain < 1.0
    }

    fn reset(&mut self) {
        let depth = self.depth;
        *self = Self::new(self.sr);
        self.depth = depth;
    }

    /// `s`: the gate's high-passed side chain. Returns the de-breath gain.
    #[inline]
    fn process(&mut self, s: f32) -> f32 {
        self.lp1 += (s - self.lp1) * self.c1;
        self.lp2 += (s - self.lp2) * self.c2;
        let (lo, mid, hi) = (self.lp1, self.lp2 - self.lp1, s - self.lp2);
        self.e_low += (lo * lo - self.e_low) * self.e_c;
        self.e_mid += (mid * mid - self.e_mid) * self.e_c;
        self.e_high += (hi * hi - self.e_high) * self.e_c;
        let pos = s > 0.0;
        let crossed = if pos != self.pos { 1.0 } else { 0.0 };
        self.zc += (crossed - self.zc) * self.zc_c;
        self.pos = pos;
        self.tick += 1;
        if self.tick >= BREATH_TICK {
            self.tick = 0;
            self.decide();
        }
        let t = if self.breath { self.depth } else { 1.0 };
        let c = if t < self.gain { self.down } else { self.up };
        self.gain = t + (self.gain - t) * c;
        if (self.gain - t).abs() < 1e-6 {
            self.gain = t;
        }
        self.gain
    }

    fn decide(&mut self) {
        let lvl = 10.0 * (self.e_low + self.e_mid + self.e_high + 1e-14).log10();
        let voiced = self.e_low > self.e_mid;
        let sibilant = self.e_high > self.e_mid;
        self.voiced_db -= self.voiced_decay;
        if voiced && lvl > self.voiced_db {
            self.voiced_db = lvl;
        }
        if lvl < self.floor_db {
            self.floor_db = lvl;
        } else if !voiced {
            self.floor_db += self.floor_rise;
        }
        let unvoiced = self.e_low < 0.7 * self.e_mid && self.zc * self.sr > 2000.0;
        if voiced || sibilant || lvl > self.voiced_db - 6.0 {
            // singing, an ess or something loud: never a breath, let go at once
            self.run = 0;
        } else if unvoiced && lvl > self.floor_db + 6.0 {
            self.run = (self.run + 1).min(self.min_run + 30);
        } else {
            // unclear for a moment: keep a breath going for up to 20 ms
            self.run = self.run.saturating_sub(1);
        }
        self.breath = self.run >= self.min_run;
    }
}

// ---------------------------------------------------------------------------------------------
// De-esser
// ---------------------------------------------------------------------------------------------

/// Split-band de-esser: only the band above `freq` is turned down when sibilance exceeds the
/// threshold. Transparent (exact reconstruction) when no reduction is applied.
///
/// Detection is absolute by default (older projects keep their sound). `set_relative(true)`
/// compares the sibilance band with the whole signal instead, so quiet esses are caught like
/// loud ones and the input gain no longer matters. The threshold then reads 22 dB higher
/// (-32 dB: the band may come within 10 dB of the whole signal), which gives about the same
/// reduction as absolute detection at the reference level (-18 dBFS active RMS, measured on
/// speech). Passages below -60 dBFS are left alone.
pub struct DeEsser {
    sr: f32,
    /// two in a row, each low-pass | high-pass
    split: [Biquad2; 2],
    env: f32,
    env_full: f32,
    env_att: f32,
    env_rel: f32,
    gr_db: f32,
    gr_att: f32,
    gr_rel: f32,
    thresh_db: f32,
    range_db: f32,
    /// crossover now and its target: glides in log space, coefficients every 16 samples
    freq: f32,
    freq_t: f32,
    ftick: u32,
    fglide: f32,
    relative: bool,
    fresh: bool,
}

impl DeEsser {
    const RATIO: f32 = 5.0;
    /// Relative detection: the threshold is read this much higher.
    const REL_OFFSET_DB: f32 = 22.0;

    pub fn new(sr: f32) -> Self {
        Self {
            sr,
            split: [Biquad2::new([Coeffs::lowpass(sr, 6500.0, 0.707), Coeffs::highpass(sr, 6500.0, 0.707)]); 2],
            env: 0.0,
            env_full: 0.0,
            env_att: tc_coeff(0.3, sr),
            env_rel: tc_coeff(40.0, sr),
            gr_db: 0.0,
            gr_att: tc_coeff(0.8, sr),
            gr_rel: tc_coeff(45.0, sr),
            thresh_db: -30.0,
            range_db: 8.0,
            freq: 6500.0,
            freq_t: 6500.0,
            ftick: 0,
            fglide: (-16.0 / (0.020 * sr)).exp(),
            relative: false,
            fresh: true,
        }
    }

    pub fn set_params(&mut self, freq: f32, thresh_db: f32, range_db: f32) {
        self.freq_t = freq.max(20.0);
        if self.fresh && self.freq != self.freq_t {
            self.freq = self.freq_t;
            self.set_split();
        }
        self.thresh_db = thresh_db;
        self.range_db = range_db.max(0.0);
    }

    /// Relative (level-independent) detection on/off; see the type's documentation.
    pub fn set_relative(&mut self, on: bool) {
        self.relative = on;
    }

    fn set_split(&mut self) {
        // Linkwitz-Riley 4th order split: low + high sum to an all-pass, both bands in phase
        let lp = Coeffs::lowpass(self.sr, self.freq, 0.707);
        let hp = Coeffs::highpass(self.sr, self.freq, 0.707);
        self.split.iter_mut().for_each(|b| b.set([lp, hp]));
    }

    pub fn reset(&mut self) {
        if self.freq != self.freq_t {
            self.freq = self.freq_t;
            self.set_split();
        }
        self.split.iter_mut().for_each(|b| b.reset());
        self.env = 0.0;
        self.env_full = 0.0;
        self.gr_db = 0.0;
        self.fresh = true;
    }

    /// One sample.
    pub fn process(&mut self, x: f32) -> f32 {
        let mut x = [x];
        self.process_block(&mut x);
        x[0]
    }

    /// A block, in place.
    pub fn process_block(&mut self, x: &mut [f32]) {
        self.fresh = false;
        let mut at = 0;
        while at < x.len() {
            // one by one while the crossover glides
            let n = if self.freq != self.freq_t {
                self.glide_split();
                1
            } else {
                (x.len() - at).min(BLOCK)
            };
            self.run(&mut x[at..at + n]);
            at += n;
        }
    }

    /// Moves the crossover on by one sample (in steps of 16).
    fn glide_split(&mut self) {
        self.ftick += 1;
        if self.ftick >= 16 {
            self.ftick = 0;
            let (lf, lt) = (self.freq.log2(), self.freq_t.log2());
            self.freq = if (lt - lf).abs() < 1e-3 { self.freq_t } else { (lt + (lf - lt) * self.fglide).exp2() };
            self.set_split();
        }
    }

    /// At most `BLOCK` samples with settings that stand still.
    fn run(&mut self, x: &mut [f32]) {
        let n = x.len();
        let (mut high, mut env, mut full) = ([0.0; BLOCK], [0.0; BLOCK], [0.0; BLOCK]);
        for (k, x) in x.iter_mut().enumerate() {
            let ax = x.abs();
            self.env_full = if self.relative {
                ax + (self.env_full - ax) * select(ax > self.env_full, self.env_att, self.env_rel)
            } else {
                self.env_full
            };
            full[k] = self.env_full;
            let y = self.split[0].process([*x, *x]);
            [*x, high[k]] = self.split[1].process(y);
            let a = high[k].abs();
            self.env = a + (self.env - a) * select(a > self.env, self.env_att, self.env_rel);
            env[k] = self.env;
        }
        // how much each sample calls for
        let mut gr = [0.0; BLOCK];
        let gr = &mut gr[..n];
        if self.relative {
            let thresh = self.thresh_db + Self::REL_OFFSET_DB;
            for ((over, env), full) in gr.iter_mut().zip(&env).zip(&full) {
                let full_db = gain_to_db(*full);
                *over = gain_to_db(*env) - full_db - thresh - (-60.0 - full_db).max(0.0);
            }
        } else {
            gr.iter_mut().zip(&env).for_each(|(over, env)| *over = gain_to_db(*env) - self.thresh_db);
        }
        for gr in gr.iter_mut() {
            let over = *gr;
            let target = if over > 0.0 { -(over * (1.0 - 1.0 / Self::RATIO)).min(self.range_db) } else { 0.0 };
            *gr = target;
        }
        for gr in gr.iter_mut() {
            let target = *gr;
            self.gr_db = target + (self.gr_db - target) * select(target < self.gr_db, self.gr_att, self.gr_rel);
            *gr = self.gr_db;
        }
        for ((low, high), gr) in x.iter_mut().zip(&high).zip(gr) {
            *low += db_to_gain(*gr) * high;
        }
    }

    /// Current reduction of the sibilance band in dB (<= 0). Also meant for
    /// `ToneEq::set_air_duck`, so the air exciter backs off while esses are tamed.
    pub fn gain_reduction_db(&self) -> f32 {
        self.gr_db
    }
}

// ---------------------------------------------------------------------------------------------
// Compressor
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompStyle {
    /// Fast peak detector, hard-ish knee: "1176" flavour for grabbing transients.
    Fet,
    /// RMS detector, wide knee, program dependent release: "LA-2A" flavour for levelling.
    Opto,
}

pub struct Compressor {
    sr: f32,
    style: CompStyle,
    thresh: f32,
    thresh_t: f32,
    ratio: f32,
    knee: f32,
    att: f32,
    rel_ms: f32,
    rel: f32,
    makeup_db: f32,
    makeup_t: f32,
    mix: f32,
    mix_t: f32,
    glide: f32,
    moving: bool,
    fresh: bool,
    // state
    rms: f32,
    rms_c: f32,
    y: f32,
    slow_gr: f32,
    slow_c: f32,
    /// opto: how long and hard it has been compressing (0..1); slows the release
    depth: f32,
    counter: u32,
}

impl Compressor {
    pub fn new(sr: f32, style: CompStyle) -> Self {
        let mut c = Self {
            sr,
            style,
            thresh: -18.0,
            thresh_t: -18.0,
            ratio: 4.0,
            knee: if style == CompStyle::Fet { 3.0 } else { 9.0 },
            att: 0.0,
            rel_ms: 100.0,
            rel: 0.0,
            makeup_db: 0.0,
            makeup_t: 0.0,
            mix: 1.0,
            mix_t: 1.0,
            glide: tc_coeff(10.0, sr),
            moving: false,
            fresh: true,
            rms: 0.0,
            rms_c: tc_coeff(8.0, sr),
            y: 0.0,
            slow_gr: 0.0,
            slow_c: tc_coeff(1200.0, sr / 32.0),
            depth: 0.0,
            counter: 0,
        };
        c.set_params(-18.0, 4.0, 2.0, 100.0, 0.0, 1.0);
        c
    }

    pub fn set_params(&mut self, thresh_db: f32, ratio: f32, attack_ms: f32, release_ms: f32, makeup_db: f32, mix: f32) {
        self.thresh_t = thresh_db;
        self.ratio = ratio.max(1.0);
        self.att = tc_coeff(attack_ms.max(0.02), self.sr);
        self.rel_ms = release_ms.max(5.0);
        // keeps the opto's program-dependent part (this used to reset it every block)
        self.rel = tc_coeff(self.rel_ms * (1.0 + 2.5 * self.depth), self.sr);
        self.makeup_t = makeup_db;
        self.mix_t = mix.clamp(0.0, 1.0);
        if self.fresh {
            self.thresh = self.thresh_t;
            self.makeup_db = self.makeup_t;
            self.mix = self.mix_t;
        }
        self.moving = self.thresh != self.thresh_t || self.makeup_db != self.makeup_t || self.mix != self.mix_t;
    }

    pub fn reset(&mut self) {
        self.rms = 0.0;
        self.y = 0.0;
        self.slow_gr = 0.0;
        self.depth = 0.0;
        self.rel = tc_coeff(self.rel_ms, self.sr);
        self.thresh = self.thresh_t;
        self.makeup_db = self.makeup_t;
        self.mix = self.mix_t;
        self.moving = false;
        self.fresh = true;
    }

    /// Output level for the input level `l` (dB).
    #[inline(always)]
    fn static_curve(l: f32, t: f32, w: f32, r: f32) -> f32 {
        let d = l - t;
        if 2.0 * d < -w {
            l
        } else if 2.0 * d.abs() <= w {
            l + (1.0 / r - 1.0) * (d + w * 0.5).powi(2) / (2.0 * w)
        } else {
            t + d / r
        }
    }

    /// One sample.
    pub fn process(&mut self, x: f32) -> f32 {
        let mut x = [x];
        self.process_block(&mut x);
        x[0]
    }

    /// A block, in place.
    pub fn process_block(&mut self, x: &mut [f32]) {
        self.fresh = false;
        let mut at = 0;
        while at < x.len() {
            // one by one while threshold, makeup or mix glide
            let n = if self.glides() { 1 } else { (x.len() - at).min(BLOCK) };
            self.run(&mut x[at..at + n]);
            at += n;
        }
    }

    /// Moves the gliding parameters on by one sample; false once they stand still.
    fn glides(&mut self) -> bool {
        if !self.moving {
            return false;
        }
        let before = (self.thresh, self.makeup_db, self.mix);
        glide(&mut self.thresh, self.thresh_t, self.glide, 1e-4);
        glide(&mut self.makeup_db, self.makeup_t, self.glide, 1e-4);
        glide(&mut self.mix, self.mix_t, self.glide, 1e-5);
        self.moving = self.thresh != self.thresh_t || self.makeup_db != self.makeup_t || self.mix != self.mix_t;
        before != (self.thresh, self.makeup_db, self.mix)
    }

    /// At most `BLOCK` samples with settings that stand still.
    fn run(&mut self, x: &mut [f32]) {
        let n = x.len();
        // the level, then the reduction it calls for, then the one it gets (dB)
        let mut gr = [0.0; BLOCK];
        let gr = &mut gr[..n];
        match self.style {
            CompStyle::Fet => gr.iter_mut().zip(x.iter()).for_each(|(l, x)| *l = x.abs()),
            CompStyle::Opto => {
                for (l, &x) in gr.iter_mut().zip(x.iter()) {
                    self.rms = x * x + (self.rms - x * x) * self.rms_c;
                    *l = (self.rms * 2.0).sqrt() // sine-calibrated RMS (peak-equivalent)
                }
            }
        }
        let (t, w, r) = (self.thresh, self.knee, self.ratio);
        for gr in gr.iter_mut() {
            let l = gain_to_db(*gr);
            *gr = Self::static_curve(l, t, w, r) - l;
        }
        for g in gr.iter_mut() {
            if self.style == CompStyle::Opto {
                self.counter += 1;
                if self.counter >= 32 {
                    self.counter = 0;
                    self.slow_gr = self.y + (self.slow_gr - self.y) * self.slow_c;
                    // the longer and harder it compresses, the slower it lets go (opto behaviour)
                    self.depth = (-self.slow_gr / 10.0).clamp(0.0, 1.0);
                    self.rel = tc_coeff(self.rel_ms * (1.0 + 2.5 * self.depth), self.sr);
                }
            }
            self.y = *g + (self.y - *g) * select(*g < self.y, self.att, self.rel);
            *g = self.y;
        }
        let (makeup, mix) = (self.makeup_db, self.mix);
        for (x, y) in x.iter_mut().zip(gr) {
            let wet = *x * db_to_gain(*y + makeup);
            *x += (wet - *x) * mix;
        }
    }

    pub fn gain_reduction_db(&self) -> f32 {
        self.y.min(0.0)
    }
}

// ---------------------------------------------------------------------------------------------
// Look-ahead limiter
// ---------------------------------------------------------------------------------------------

/// Peaks between the samples (true peak, like ITU-R BS.1770): the signal is interpolated at
/// 4x (2x from 88.2 kHz, none from 176.4 kHz) with a short windowed sinc. D/A converters and
/// MP3/AAC encoders reproduce these peaks, a sample-peak limiter lets them pass.
struct TruePeak {
    /// interpolators for the points 1/n, 2/n .. between two samples: per tap one value for each
    /// (the unused ones are 0)
    fir: [[f32; TP_POINTS]; TP_TAPS],
    /// largest possible interpolated value for samples within +-1
    bound: f32,
    /// last TP_TAPS samples per channel, stored twice so the FIR reads one straight slice
    hist: [[f32; 2 * TP_TAPS]; 2],
    pos: usize,
    /// samples left in which a loud one is still in the filter (quiet passages skip it)
    hot: usize,
}

/// Length of the true-peak interpolators; they look TP_TAPS / 2 samples ahead.
const TP_TAPS: usize = 16;
/// Lanes for the points between two samples (at most three are used).
const TP_POINTS: usize = 4;

impl TruePeak {
    fn new(sr: f32) -> Self {
        let n = if sr < 80_000.0 {
            4
        } else if sr < 160_000.0 {
            2
        } else {
            1
        };
        let bessel = |x: f64| {
            let (mut sum, mut term) = (1.0, 1.0);
            for k in 1..30 {
                term *= (x / (2.0 * k as f64)).powi(2);
                sum += term;
            }
            sum
        };
        let mut fir = [[0.0; TP_POINTS]; TP_TAPS];
        let mut bound = 1.0f32;
        for p in 1..n {
            let at = (TP_TAPS / 2 - 1) as f64 + p as f64 / n as f64;
            let mut h = [0f64; TP_TAPS];
            for (i, h) in h.iter_mut().enumerate() {
                let t = i as f64 - at;
                let w = 1.0 - (t / (TP_TAPS as f64 / 2.0)).powi(2);
                let sinc = (std::f64::consts::PI * t).sin() / (std::f64::consts::PI * t);
                *h = sinc * bessel(5.0 * w.max(0.0).sqrt()) / bessel(5.0);
            }
            let dc: f64 = h.iter().sum();
            let h = h.map(|v| (v / dc) as f32);
            bound = bound.max(h.iter().map(|v| v.abs()).sum());
            fir.iter_mut().zip(h).for_each(|(f, h)| f[p - 1] = h);
        }
        Self { fir, bound, hist: [[0.0; 2 * TP_TAPS]; 2], pos: 0, hot: 0 }
    }

    fn reset(&mut self) {
        self.hist = [[0.0; 2 * TP_TAPS]; 2];
        self.hot = 0;
    }

    #[inline]
    fn push(&mut self, l: f32, r: f32) {
        let p = self.pos;
        for (h, x) in self.hist.iter_mut().zip([l, r]) {
            h[p] = x;
            h[p + TP_TAPS] = x;
        }
        self.pos = (p + 1) % TP_TAPS;
    }

    /// Whether samples up to `peak` leave the detector at rest.
    #[inline]
    fn rests(&self, peak: f32, limit: f32) -> bool {
        self.hot == 0 && peak * self.bound < limit
    }

    /// Takes the next sample; returns the peak between two samples TP_TAPS / 2 back, or 0 while
    /// nothing in the filter can reach `limit`.
    #[inline]
    fn process(&mut self, l: f32, r: f32, limit: f32) -> f32 {
        self.push(l, r);
        if l.abs().max(r.abs()) * self.bound >= limit {
            self.hot = TP_TAPS;
        } else if self.hot == 0 {
            return 0.0;
        }
        self.hot -= 1;
        let mut peak = 0.0f32;
        for h in &self.hist {
            // oldest .. newest; the points lie between the two in the middle
            let mut y = [0.0f32; TP_POINTS];
            for (x, f) in h[self.pos..self.pos + TP_TAPS].iter().zip(&self.fir) {
                y.iter_mut().zip(f).for_each(|(y, f)| *y += x * f);
            }
            peak = y.iter().fold(peak, |p, y| p.max(y.abs()));
        }
        peak
    }
}

/// Brick-wall style peak limiter: sliding-minimum gain over the look-ahead window followed by
/// a box filter, so the gain is already down when the peak arrives (no overs, no clicks).
/// The release runs in the log (dB) domain, so it glides back evenly. Detection covers the
/// peaks between the samples too (see `TruePeak`). Drive and ceiling glide; switching `enabled`
/// crossfades over 10 ms (the look-ahead delay, and so the latency, stays the same either way).
pub struct Limiter {
    la: usize,
    tp: TruePeak,
    dl: Vec<f32>,
    dr: Vec<f32>,
    /// drive each delayed sample was detected with
    dg: Vec<f32>,
    dpos: usize,
    // sliding min of the log gain (monotonic deque over a ring of capacity la+1)
    q_idx: Vec<u64>,
    q_val: Vec<f32>,
    q_head: usize,
    q_len: usize,
    n: u64,
    // box filter; shorter than the look-ahead, because the true-peak detector answers late
    boxb: Vec<f32>,
    box_pos: usize,
    box_sum: f64,
    /// how many samples in a row needed no reduction (from `boxb.len()` on the limiter rests)
    rest: usize,
    /// released gain, natural log (<= 0)
    lg_rel: f32,
    rel: f32,
    ceiling: f32,
    ceiling_t: f32,
    drive: f32,
    drive_t: f32,
    glide: f32,
    pub enabled: bool,
    /// enable crossfade, 0 = bypassed .. 1 = limiting
    amt: f32,
    amt_inc: f32,
    fresh: bool,
    last_gain: f32,
}

impl Limiter {
    pub fn new(sr: f32) -> Self {
        let la = ((sr * 0.0015) as usize).max(TP_TAPS + 8);
        // full reduction from two samples before a peak between samples
        let smooth = la - TP_TAPS / 2 - 2;
        let mut l = Self {
            la,
            tp: TruePeak::new(sr),
            dl: vec![0.0; la],
            dr: vec![0.0; la],
            dg: vec![1.0; la],
            dpos: 0,
            q_idx: vec![0; la + 2],
            q_val: vec![0.0; la + 2],
            q_head: 0,
            q_len: 0,
            n: 0,
            boxb: vec![1.0; smooth],
            box_pos: 0,
            box_sum: smooth as f64,
            rest: smooth,
            lg_rel: 0.0,
            rel: tc_coeff(60.0, sr),
            ceiling: db_to_gain(-1.0),
            ceiling_t: db_to_gain(-1.0),
            drive: 1.0,
            drive_t: 1.0,
            glide: tc_coeff(20.0, sr),
            enabled: true,
            amt: 1.0,
            amt_inc: 1.0 / (0.010 * sr),
            fresh: true,
            last_gain: 1.0,
        };
        l.set_params(0.0, -1.0, 60.0, sr);
        l
    }

    pub fn latency(&self) -> usize {
        self.la
    }

    pub fn set_params(&mut self, drive_db: f32, ceiling_db: f32, release_ms: f32, sr: f32) {
        self.drive_t = db_to_gain(drive_db);
        self.ceiling_t = db_to_gain(ceiling_db.min(0.0));
        self.rel = tc_coeff(release_ms.max(1.0), sr);
        if self.fresh {
            self.drive = self.drive_t;
            self.ceiling = self.ceiling_t;
            self.amt = if self.enabled { 1.0 } else { 0.0 };
        }
    }

    pub fn reset(&mut self) {
        self.drive = self.drive_t;
        self.ceiling = self.ceiling_t;
        self.amt = if self.enabled { 1.0 } else { 0.0 };
        self.dl.iter_mut().for_each(|x| *x = 0.0);
        self.dr.iter_mut().for_each(|x| *x = 0.0);
        let d = self.drive;
        self.dg.iter_mut().for_each(|x| *x = d);
        self.boxb.iter_mut().for_each(|x| *x = 1.0);
        self.box_sum = self.boxb.len() as f64;
        self.rest = self.boxb.len();
        self.tp.reset();
        self.q_len = 0;
        self.lg_rel = 0.0;
        self.last_gain = 1.0;
        self.fresh = true;
    }

    #[inline]
    fn push_min(&mut self, v: f32) -> f32 {
        let cap = self.q_idx.len();
        // drop larger values from the back
        while self.q_len > 0 {
            let back = (self.q_head + self.q_len - 1) % cap;
            if self.q_val[back] >= v {
                self.q_len -= 1;
            } else {
                break;
            }
        }
        let slot = (self.q_head + self.q_len) % cap;
        self.q_idx[slot] = self.n;
        self.q_val[slot] = v;
        self.q_len += 1;
        // expire the front (window length la + 1)
        let window = self.la as u64 + 1;
        while self.q_len > 0 && self.n - self.q_idx[self.q_head] >= window {
            self.q_head = (self.q_head + 1) % cap;
            self.q_len -= 1;
        }
        self.n += 1;
        self.q_val[self.q_head]
    }

    #[inline]
    pub fn process(&mut self, l: f32, r: f32) -> (f32, f32) {
        self.fresh = false;
        if self.drive != self.drive_t {
            glide(&mut self.drive, self.drive_t, self.glide, 1e-6);
        }
        if self.ceiling != self.ceiling_t {
            glide(&mut self.ceiling, self.ceiling_t, self.glide, 1e-7);
        }
        if self.enabled {
            self.amt = (self.amt + self.amt_inc).min(1.0);
        } else {
            self.amt = (self.amt - self.amt_inc).max(0.0);
        }
        // gain computer, in the log domain (it rests while fully bypassed)
        let between = self.tp.process(l, r, if self.amt > 0.0 { self.ceiling / self.drive } else { f32::MAX });
        let lgt = if self.amt > 0.0 {
            let peak = l.abs().max(r.abs()).max(between) * self.drive;
            if peak > self.ceiling {
                (self.ceiling / peak).ln()
            } else {
                0.0
            }
        } else {
            0.0
        };
        let lmin = self.push_min(lgt);
        self.lg_rel = if lmin < self.lg_rel { lmin } else { lmin + (self.lg_rel - lmin) * self.rel };
        if self.lg_rel > -1e-6 {
            self.lg_rel = 0.0;
        }
        let g_rel = if self.lg_rel == 0.0 { 1.0 } else { self.lg_rel.exp() };
        self.rest = if g_rel == 1.0 { self.rest.saturating_add(1) } else { 0 };
        self.box_sum += (g_rel - self.boxb[self.box_pos]) as f64;
        self.boxb[self.box_pos] = g_rel;
        self.box_pos = (self.box_pos + 1) % self.boxb.len();
        let g = (self.box_sum / self.boxb.len() as f64) as f32;
        self.last_gain = 1.0 + (g - 1.0) * self.amt;

        // delay audio by la samples (dry, with the drive it was detected with)
        let len = self.dl.len();
        let out_l = self.dl[self.dpos];
        let out_r = self.dr[self.dpos];
        let d = self.dg[self.dpos];
        self.dl[self.dpos] = l;
        self.dr[self.dpos] = r;
        self.dg[self.dpos] = self.drive;
        self.dpos = (self.dpos + 1) % len;

        if self.amt <= 0.0 {
            return (out_l, out_r);
        }
        let c = self.ceiling;
        let gd = g * d;
        let (wl, wr) = ((out_l * gd).clamp(-c, c), (out_r * gd).clamp(-c, c));
        if self.amt >= 1.0 {
            (wl, wr)
        } else {
            (out_l + (wl - out_l) * self.amt, out_r + (wr - out_r) * self.amt)
        }
    }

    /// A block, in place.
    pub fn process_block(&mut self, l: &mut [f32], r: &mut [f32]) {
        if self.rests(l, r) {
            self.pass(l, r);
            return;
        }
        for (l, r) in l.iter_mut().zip(r) {
            (*l, *r) = self.process(*l, *r);
        }
    }

    /// Whether nothing happens in this block: no reduction left, none coming up, nothing gliding.
    fn rests(&self, l: &[f32], r: &[f32]) -> bool {
        let glided = |v: f32, t: f32, eps: f32| {
            let mut next = v;
            glide(&mut next, t, self.glide, eps);
            next == v
        };
        let still = glided(self.drive, self.drive_t, 1e-6)
            && glided(self.ceiling, self.ceiling_t, 1e-7)
            && self.amt == if self.enabled { 1.0 } else { 0.0 };
        if !still || self.rest < self.boxb.len() {
            return false;
        }
        if !self.enabled {
            return self.tp.hot == 0;
        }
        let p = peak(peak(0.0, l), r);
        self.tp.rests(p, self.ceiling / self.drive) && p * self.drive <= self.ceiling
    }

    /// What `process` comes down to while the limiter rests: the look-ahead delay with the drive.
    fn pass(&mut self, l: &mut [f32], r: &mut [f32]) {
        let n = l.len();
        self.fresh = false;
        let newest = n.saturating_sub(TP_TAPS);
        l[newest..].iter().zip(&r[newest..]).for_each(|(&l, &r)| self.tp.push(l, r));
        // `n` samples without reduction leave one entry in the sliding minimum
        self.n += n as u64;
        self.q_idx[self.q_head] = self.n - 1;
        self.q_val[self.q_head] = 0.0;
        self.q_len = 1;
        self.box_pos = (self.box_pos + n) % self.boxb.len();
        let g = (self.box_sum / self.boxb.len() as f64) as f32;
        self.last_gain = 1.0 + (g - 1.0) * self.amt;
        let c = self.ceiling;
        let mut done = 0;
        while done < n {
            let (at, len) = (self.dpos, (n - done).min(self.la - self.dpos));
            let (dl, dr, dg) = (&mut self.dl[at..at + len], &mut self.dr[at..at + len], &mut self.dg[at..at + len]);
            let (l, r) = (&mut l[done..done + len], &mut r[done..done + len]);
            l.swap_with_slice(dl);
            r.swap_with_slice(dr);
            if self.enabled {
                for ((l, r), &d) in l.iter_mut().zip(r).zip(dg.iter()) {
                    let gd = g * d;
                    *l = (*l * gd).clamp(-c, c);
                    *r = (*r * gd).clamp(-c, c);
                }
            }
            dg.fill(self.drive);
            self.dpos = (at + len) % self.la;
            done += len;
        }
    }

    pub fn gain_reduction_db(&self) -> f32 {
        gain_to_db(self.last_gain).min(0.0)
    }
}

// ---------------------------------------------------------------------------------------------
// Auto-level rider
// ---------------------------------------------------------------------------------------------

/// Control updates of the rider happen every this many samples (the gain is interpolated).
const RIDE_TICK: u32 = 32;

/// Auto-level rider: rides the vocal towards a target loudness like an engineer on the fader.
/// 300 ms RMS (plain RMS in dBFS: a full-scale sine is -3 dB), slew-limited gain (6 dB/s, fast
/// 20 dB/s) within ±range. It holds still in pauses, breaths and noise (a 30 ms level more than
/// 25 dB below the loudest recent phrase, or below -60 dBFS) and while a phrase starts or ends
/// (the 30 ms level more than 4 dB below or 10 dB above the lagging 300 ms RMS). Beat follow: when the beat's 1.5 s RMS rises
/// above its long-term average, the target rises with it (up to ±4 dB × beat_follow); no beat
/// (below -60 dBFS) means no shift. Zero latency.
pub struct Rider {
    sr: f32,
    target_db: f32,
    range_db: f32,
    /// dB per control tick
    slew: f32,
    beat_follow: f32,
    ms: f32,
    ms_c: f32,
    fast_ms: f32,
    fast_c: f32,
    beat_ms: f32,
    beat_c: f32,
    beat_long_db: f32,
    beat_long_c: f32,
    /// control ticks since the beat appeared (its long-term average starts after a warm-up)
    beat_warm: u32,
    warm_ticks: u32,
    loud_db: f32,
    loud_decay: f32,
    ride: f32,
    g: f32,
    g_to: f32,
    g_step: f32,
    tick: u32,
}

impl Rider {
    pub fn new(sr: f32) -> Self {
        let tick_rate = sr / RIDE_TICK as f32;
        let mut r = Self {
            sr,
            target_db: -18.0,
            range_db: 6.0,
            slew: 0.0,
            beat_follow: 0.0,
            ms: 0.0,
            ms_c: 1.0 - tc_coeff(300.0, sr),
            fast_ms: 0.0,
            fast_c: 1.0 - tc_coeff(30.0, sr),
            beat_ms: 0.0,
            beat_c: 1.0 - tc_coeff(1500.0, sr),
            beat_long_db: -120.0,
            beat_long_c: 1.0 - tc_coeff(20_000.0, tick_rate),
            beat_warm: 0,
            warm_ticks: (3.0 * tick_rate) as u32,
            loud_db: -120.0,
            loud_decay: 1.0 / tick_rate,
            ride: 0.0,
            g: 1.0,
            g_to: 1.0,
            g_step: 0.0,
            tick: 0,
        };
        r.set(-18.0, 6.0, false, 0.0);
        r
    }

    /// Target loudness (RMS dBFS, -30..-10, default -18), largest ride either way (dB, 0..12,
    /// default 6), fast (20 instead of 6 dB/s) and how much the target follows the beat (0..1).
    pub fn set(&mut self, target_db: f32, range_db: f32, fast: bool, beat_follow: f32) {
        self.target_db = target_db.clamp(-30.0, -10.0);
        self.range_db = range_db.clamp(0.0, 12.0);
        self.slew = if fast { 20.0 } else { 6.0 } * RIDE_TICK as f32 / self.sr;
        self.beat_follow = beat_follow.clamp(0.0, 1.0);
    }

    pub fn reset(&mut self) {
        self.ms = 0.0;
        self.fast_ms = 0.0;
        self.beat_ms = 0.0;
        self.beat_long_db = -120.0;
        self.beat_warm = 0;
        self.loud_db = -120.0;
        self.ride = 0.0;
        self.g = 1.0;
        self.g_to = 1.0;
        self.g_step = 0.0;
        self.tick = 0;
    }

    /// The current ride in dB (+ = turned up).
    pub fn ride_db(&self) -> f32 {
        self.ride
    }

    /// One vocal sample (and the beat's, mono, 0 without side chain); returns the ridden vocal.
    #[inline]
    pub fn process(&mut self, x: f32, beat: f32) -> f32 {
        let e = x * x;
        self.ms += (e - self.ms) * self.ms_c;
        self.fast_ms += (e - self.fast_ms) * self.fast_c;
        self.beat_ms += (beat * beat - self.beat_ms) * self.beat_c;
        self.tick += 1;
        if self.tick >= RIDE_TICK {
            self.tick = 0;
            self.control();
        }
        self.g += self.g_step;
        x * self.g
    }

    /// A block of the vocal, in place, with the beat.
    pub fn process_block(&mut self, x: &mut [f32], beat: &[f32]) {
        x.iter_mut().zip(beat).for_each(|(x, &b)| *x = self.process(*x, b));
    }

    fn control(&mut self) {
        let lvl = 10.0 * (self.ms + 1e-14).log10();
        self.loud_db = (self.loud_db - self.loud_decay).max(lvl);
        let mut target = self.target_db;
        let beat = 10.0 * (self.beat_ms + 1e-14).log10();
        if beat > -60.0 {
            if self.beat_warm < self.warm_ticks {
                // the 1.5 s RMS is still settling: the long-term average starts after 3 s
                self.beat_warm += 1;
                self.beat_long_db = beat;
            } else {
                self.beat_long_db += (beat - self.beat_long_db) * self.beat_long_c;
            }
            target += (beat - self.beat_long_db).clamp(-4.0, 4.0) * self.beat_follow;
        }
        // pauses, breaths, noise, phrase starts and ends: hold the ride where it is
        let fast = 10.0 * (self.fast_ms + 1e-14).log10();
        if fast > -60.0 && fast > self.loud_db - 25.0 && (-4.0..10.0).contains(&(fast - lvl)) {
            let want = (target - lvl).clamp(-self.range_db, self.range_db);
            self.ride += (want - self.ride).clamp(-self.slew, self.slew);
        }
        self.ride = self.ride.clamp(-self.range_db, self.range_db);
        self.g = self.g_to;
        self.g_to = db_to_gain(self.ride);
        self.g_step = (self.g_to - self.g) / RIDE_TICK as f32;
    }
}

/// Bands of the resonance suppressor: a sixth of an octave apart from 1.25 kHz up. The outer
/// ones only listen (they are the neighbours the inner ones are compared with).
const SM_BANDS: usize = 24;
const SM_FIRST: usize = 3;
const SM_LAST: usize = 20;
const SM_Q: f32 = 8.0;
/// Samples between two gain updates.
const SM_STEP: usize = 32;
/// Deepest cut at 100 %.
const SM_MAX_DB: f32 = 12.0;

/// Resonance suppressor: turns down single frequencies from 1.8 to 12.6 kHz that stick out of
/// their surroundings (harsh, whistling spots), and only while they do. Each band's level is
/// compared with the bands a half to two thirds of an octave away, so neither the input level
/// nor a broad boost (presence, air) triggers it. The cuts are the band-pass outputs subtracted
/// from the signal: zero latency, and what is not cut passes bit for bit.
pub struct Suppressor {
    a1: [f32; SM_BANDS],
    a2: [f32; SM_BANDS],
    a3: [f32; SM_BANDS],
    k: f32,
    s1: [f32; SM_BANDS],
    s2: [f32; SM_BANDS],
    pow: [f32; SM_BANDS],
    pow_c: f32,
    full: f32,
    /// how much of band j's output arrives at the centre of band k (real part)
    mix: [[f32; SM_BANDS]; SM_BANDS],
    /// smoothed cut per band (dB), and the amount subtracted now / its step per sample
    cut_db: [f32; SM_BANDS],
    sub: [f32; SM_BANDS],
    inc: [f32; SM_BANDS],
    att: f32,
    rel: f32,
    n: usize,
    active: bool,
    amount: f32,
    thr_db: f32,
}

impl Suppressor {
    pub fn new(sr: f32) -> Self {
        let f = |k: usize| (1250.0 * (k as f32 / 6.0).exp2()).min(0.45 * sr);
        let k = 1.0 / SM_Q;
        let (mut a1, mut a2, mut a3) = ([0.0; SM_BANDS], [0.0; SM_BANDS], [0.0; SM_BANDS]);
        let mut mix = [[0.0; SM_BANDS]; SM_BANDS];
        for i in 0..SM_BANDS {
            let g = (std::f32::consts::PI * f(i) / sr).tan();
            a1[i] = 1.0 / (1.0 + g * (g + k));
            a2[i] = g * a1[i];
            a3[i] = g * a2[i];
            for (j, m) in mix[i].iter_mut().enumerate() {
                // prewarped, as the filters see it
                let x = g / (std::f32::consts::PI * f(j) / sr).tan();
                let d = SM_Q * (x - 1.0 / x);
                *m = 1.0 / (1.0 + d * d);
            }
        }
        let c = |ms: f32| 1.0 - (-(SM_STEP as f32) / (ms * 0.001 * sr)).exp();
        Self {
            a1,
            a2,
            a3,
            k,
            s1: [0.0; SM_BANDS],
            s2: [0.0; SM_BANDS],
            pow: [0.0; SM_BANDS],
            pow_c: 1.0 - (-1.0 / (0.012 * sr)).exp(),
            full: 0.0,
            mix,
            cut_db: [0.0; SM_BANDS],
            sub: [0.0; SM_BANDS],
            inc: [0.0; SM_BANDS],
            att: c(8.0),
            rel: c(70.0),
            n: 0,
            active: false,
            amount: 0.0,
            thr_db: 6.0,
        }
    }

    /// `amount` 0..1: share of the excess that is removed (up to 12 dB at 1). `sens` 0..1: how
    /// little a frequency has to stick out (10 dB at 0, 2 dB at 1).
    pub fn set(&mut self, amount: f32, sens: f32) {
        self.amount = amount.clamp(0.0, 1.0);
        self.thr_db = 10.0 - 8.0 * sens.clamp(0.0, 1.0);
    }

    pub fn reset(&mut self) {
        self.s1 = [0.0; SM_BANDS];
        self.s2 = [0.0; SM_BANDS];
        self.pow = [0.0; SM_BANDS];
        self.cut_db = [0.0; SM_BANDS];
        self.sub = [0.0; SM_BANDS];
        self.inc = [0.0; SM_BANDS];
        self.full = 0.0;
        self.n = 0;
        self.active = false;
    }

    /// The deepest cut right now (dB, >= 0).
    pub fn reduction_db(&self) -> f32 {
        self.cut_db.iter().cloned().fold(0.0, f32::max)
    }

    /// One sample through all bands; returns what they take away.
    #[inline(always)]
    fn bands(&mut self, x: f32) -> f32 {
        let mut part = [0.0; SM_BANDS];
        for i in 0..SM_BANDS {
            let v3 = x - self.s2[i];
            let v1 = self.a1[i] * self.s1[i] + self.a2[i] * v3;
            let v2 = self.s2[i] + self.a2[i] * self.s1[i] + self.a3[i] * v3;
            self.s1[i] = 2.0 * v1 - self.s1[i];
            self.s2[i] = 2.0 * v2 - self.s2[i];
            let bp = self.k * v1;
            self.pow[i] += self.pow_c * (bp * bp - self.pow[i]);
            self.sub[i] += self.inc[i];
            part[i] = self.sub[i] * bp;
        }
        self.full += self.pow_c * (x * x - self.full);
        if self.active {
            part[SM_FIRST..=SM_LAST].iter().fold(0.0, |cut, p| cut + p)
        } else {
            0.0
        }
    }

    /// One sample.
    pub fn process(&mut self, x: f32) -> f32 {
        let mut x = [x];
        self.process_block(&mut x);
        x[0]
    }

    /// A block, in place.
    pub fn process_block(&mut self, mut x: &mut [f32]) {
        while !x.is_empty() {
            let (now, later) = x.split_at_mut((SM_STEP - self.n).min(x.len()));
            let last = now[now.len() - 1];
            for x in now.iter_mut() {
                *x -= self.bands(*x);
            }
            self.n += now.len();
            if self.n >= SM_STEP {
                self.n = 0;
                self.update();
                if !self.active {
                    now[now.len() - 1] = last;
                }
            }
            x = later;
        }
    }

    fn update(&mut self) {
        // pauses and room noise are left alone (-60 dBFS)
        let on = self.full > 1e-6;
        let mut lv = [0.0f32; SM_BANDS];
        for (l, p) in lv.iter_mut().zip(&self.pow) {
            *l = 10.0 * (p + 1e-12).log10();
        }
        let mut want = [0.0f32; SM_BANDS];
        let mut any = false;
        for k in SM_FIRST..=SM_LAST {
            let (mut sum, mut n) = (0.0, 0.0);
            for d in 3..=4 {
                // pairs only, so a falling spectrum does not count as sticking out
                if k >= d && k + d < SM_BANDS {
                    sum += lv[k - d] + lv[k + d];
                    n += 2.0;
                }
            }
            let over = lv[k] - sum / n - self.thr_db;
            let to = if on && over > 0.0 { (over * self.amount).min(SM_MAX_DB * self.amount) } else { 0.0 };
            let c = if to > self.cut_db[k] { self.att } else { self.rel };
            self.cut_db[k] += c * (to - self.cut_db[k]);
            if self.cut_db[k] < 0.01 && to == 0.0 {
                self.cut_db[k] = 0.0;
            }
            want[k] = 1.0 - 10f32.powf(-self.cut_db[k] / 20.0);
            any |= want[k] > 0.0;
        }
        // neighbouring band-passes overlap: solve for the amounts that give the wanted cut at
        // each centre (Gauss-Seidel, never negative)
        let mut c = want;
        if any {
            for _ in 0..4 {
                for k in SM_FIRST..=SM_LAST {
                    if want[k] > 0.0 {
                        let others: f32 = (SM_FIRST..=SM_LAST).filter(|&j| j != k).map(|j| self.mix[k][j] * c[j]).sum();
                        c[k] = (want[k] - others).max(0.0);
                    }
                }
            }
        }
        self.active = any || self.sub.iter().any(|v| v.abs() > 1e-6);
        for k in 0..SM_BANDS {
            if !self.active {
                self.sub[k] = 0.0;
            }
            self.inc[k] = (c[k] - self.sub[k]) / SM_STEP as f32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(sr: f32, f: f32, amp: f32, n: usize) -> Vec<f32> {
        (0..n).map(|i| amp * (2.0 * std::f32::consts::PI * f * i as f32 / sr).sin()).collect()
    }

    #[test]
    fn gate_closes_on_silence_and_opens_on_signal() {
        let sr = 48000.0;
        let mut g = Gate::new(sr);
        g.set_params(-40.0, 30.0, 1.0, 10.0, 50.0);
        // quiet noise-ish signal at -60 dB
        let quiet = sine(sr, 1000.0, 0.001, 48000);
        let mut last = 0.0;
        for x in &quiet {
            last = g.process(*x);
        }
        assert!(last.abs() < 0.001 * 0.1, "gate should attenuate quiet signal");
        let loud = sine(sr, 1000.0, 0.3, 4800);
        let mut peak: f32 = 0.0;
        for (i, x) in loud.iter().enumerate() {
            let y = g.process(*x);
            if i > 2400 {
                peak = peak.max(y.abs());
            }
        }
        assert!(peak > 0.25, "gate should open for loud signal, peak {peak}");
    }

    /// Blocks of any length (also beyond `BLOCK`, and while settings glide) give the same as
    /// single samples.
    #[test]
    fn blocks_match_single_samples() {
        let sr = 48000.0;
        let input: Vec<f32> = (0..9600)
            .map(|i| {
                let t = i as f32 / sr;
                let env = 0.5 + 0.5 * (t * 40.0).sin();
                env * (0.5 * (t * 1500.0).sin() + 0.3 * (t * 48000.0).sin())
            })
            .collect();
        // (block lengths, output) of a processor whose settings change half way
        fn run(input: &[f32], lens: &[usize], mut f: impl FnMut(&mut [f32], bool)) -> Vec<f32> {
            let mut out = input.to_vec();
            for (half, part) in out.chunks_mut(input.len() / 2).enumerate() {
                f(&mut [], half == 1);
                let (mut at, mut k) = (0, 0);
                while at < part.len() {
                    let n = lens[k % lens.len()].min(part.len() - at);
                    f(&mut part[at..at + n], half == 1);
                    at += n;
                    k += 1;
                }
            }
            out
        }
        for lens in [&[64][..], &[200], &[1, 7, 64, 65, 130, 3]] {
            for relative in [false, true] {
                let deess = |lens: &[usize]| {
                    let mut d = DeEsser::new(sr);
                    d.set_relative(relative);
                    run(&input, lens, move |x, late| {
                        if x.is_empty() {
                            d.set_params(if late { 5200.0 } else { 7000.0 }, -34.0, 9.0);
                        }
                        d.process_block(x);
                    })
                };
                assert!(deess(&[1]) == deess(lens), "de-esser, relative {relative}, {lens:?}");
            }
            for style in [CompStyle::Fet, CompStyle::Opto] {
                let comp = |lens: &[usize]| {
                    let mut c = Compressor::new(sr, style);
                    run(&input, lens, move |x, late| {
                        if x.is_empty() {
                            let (t, mix) = if late { (-30.0, 0.6) } else { (-18.0, 1.0) };
                            c.set_params(t, 4.0, 5.0, 80.0, 3.0, mix);
                        }
                        c.process_block(x);
                    })
                };
                assert!(comp(&[1]) == comp(lens), "compressor, {lens:?}");
            }
        }
    }

    #[test]
    fn gate_reset_forgets_the_hold() {
        // noise after a stop: the gate closes as fast as in a new instance
        let sr = 48000.0;
        let mut g = Gate::new(sr);
        g.set_params(-40.0, 30.0, 1.0, 300.0, 50.0);
        let quiet = sine(sr, 1000.0, 0.001, 4800);
        let fresh: Vec<f32> = quiet.iter().map(|x| g.process(*x)).collect();
        sine(sr, 1000.0, 0.3, 4800).iter().for_each(|x| {
            g.process(*x);
        });
        g.reset();
        let again: Vec<f32> = quiet.iter().map(|x| g.process(*x)).collect();
        assert!(fresh == again, "the old hold keeps the gate open");
    }

    #[test]
    fn compressor_reduces_by_ratio() {
        let sr = 48000.0;
        let mut c = Compressor::new(sr, CompStyle::Fet);
        c.set_params(-20.0, 4.0, 1.0, 50.0, 0.0, 1.0);
        // 0 dBFS-ish sine (amp 1.0) -> 20 dB over threshold -> 15 dB reduction (minus knee effects)
        let s = sine(sr, 1000.0, 1.0, 48000);
        for x in &s {
            c.process(*x);
        }
        let gr = c.gain_reduction_db();
        assert!(gr < -13.0 && gr > -16.5, "gr = {gr}");
    }

    #[test]
    fn deesser_only_touches_highs() {
        let sr = 48000.0;
        let mut d = DeEsser::new(sr);
        d.set_params(6000.0, -30.0, 12.0);
        // low tone at -6 dB: should pass essentially untouched
        let low = sine(sr, 300.0, 0.5, 24000);
        let mut pk_low: f32 = 0.0;
        for (i, x) in low.iter().enumerate() {
            let y = d.process(*x);
            if i > 4800 {
                pk_low = pk_low.max(y.abs());
            }
        }
        assert!((pk_low - 0.5).abs() < 0.01, "low band level changed: {pk_low}");
        // loud sibilant tone: reduced
        let hi = sine(sr, 9000.0, 0.5, 24000);
        let mut pk: f32 = 0.0;
        for (i, x) in hi.iter().enumerate() {
            let y = d.process(*x);
            if i > 12000 {
                pk = pk.max(y.abs());
            }
        }
        assert!(pk < 0.2, "sibilance not reduced: {pk}");
    }

    #[test]
    fn limiter_never_exceeds_ceiling() {
        let sr = 48000.0;
        let mut l = Limiter::new(sr);
        l.set_params(6.0, -1.0, 50.0, sr);
        let ceiling = db_to_gain(-1.0);
        let mut over = 0.0f32;
        for i in 0..48000 {
            let x = if i % 3000 < 30 { 1.5 } else { 0.4 * ((i as f32) * 0.05).sin() };
            let (a, b) = l.process(x, -x);
            over = over.max(a.abs()).max(b.abs());
        }
        assert!(over <= ceiling + 1e-5, "over {over} > {ceiling}");
    }

    use std::f32::consts::TAU;

    /// True peak of `x` in dBFS: 16x interpolation with a long sinc (independent of the limiter's).
    fn true_peak_db(x: &[f32]) -> f32 {
        let half = 48isize;
        let mut peak = 0f64;
        for n in half as usize..x.len() - half as usize {
            if x[n].abs().max(x[n + 1].abs()) < 0.3 {
                continue;
            }
            for p in 0..16 {
                let frac = p as f64 / 16.0;
                let mut y = 0f64;
                for k in -half + 1..=half {
                    let t = k as f64 - frac;
                    let s = if t == 0.0 { 1.0 } else { (std::f64::consts::PI * t).sin() / (std::f64::consts::PI * t) };
                    let w = (std::f64::consts::PI * t / (2.0 * half as f64)).cos().powi(2);
                    y += x[(n as isize + k) as usize] as f64 * s * w;
                }
                peak = peak.max(y.abs());
            }
        }
        20.0 * peak.log10() as f32
    }

    /// Level of `x` at `f` (dB, Hann window).
    fn level_at(x: &[f32], f: f32, sr: f32) -> f32 {
        let (mut re, mut im) = (0f64, 0f64);
        let n = x.len();
        for (i, &v) in x.iter().enumerate() {
            let w = 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / n as f64).cos();
            let p = std::f64::consts::TAU * f as f64 * i as f64 / sr as f64;
            re += w * v as f64 * p.cos();
            im += w * v as f64 * p.sin();
        }
        (20.0 * ((re * re + im * im).sqrt() * 4.0 / n as f64 + 1e-12).log10()) as f32
    }

    /// A 140 Hz voice-like buzz (-9 dB/oct) with an optional resonance at `f`, `db` above.
    fn buzz(sr: f32, f: f32, db: f32, n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| {
                (1..90)
                    .map(|h| {
                        let fh = 140.0 * h as f32;
                        let bump = db * (-((fh / f).log2() * 10.0).powi(2)).exp();
                        0.2 * (h as f32).powf(-1.5) * 10f32.powf(bump / 20.0) * (TAU * fh * i as f32 / sr + h as f32 * h as f32).sin()
                    })
                    .sum()
            })
            .collect()
    }

    #[test]
    fn suppressor_cuts_what_sticks_out() {
        for sr in [44100.0f32, 48000.0, 96000.0] {
            for f in [2520.0f32, 3920.0, 7000.0] {
                let x = buzz(sr, f, 18.0, (sr * 0.6) as usize);
                let mut s = Suppressor::new(sr);
                s.set(1.0, 0.8);
                let y: Vec<f32> = x.iter().map(|&v| s.process(v)).collect();
                let tail = (sr * 0.3) as usize;
                let d = |fq: f32| level_at(&y[tail..], fq, sr) - level_at(&x[tail..], fq, sr);
                eprintln!("{sr} {f}: {:.1} dB, 980 Hz {:.2}, reduction {:.1}", d(f), d(980.0), s.reduction_db());
                assert!(d(f) < -5.0, "{sr} {f}: {} dB", d(f));
                assert!(d(f) > -13.0, "{sr} {f}: too deep");
                assert!(d(980.0).abs() < 0.4, "{sr} {f}: the body stays");
                // the same at -20 dB input: it works on shape, not level
                let mut q = Suppressor::new(sr);
                q.set(1.0, 0.8);
                let z: Vec<f32> = x.iter().map(|&v| q.process(v * 0.1) * 10.0).collect();
                assert!((level_at(&z[tail..], f, sr) - level_at(&y[tail..], f, sr)).abs() < 0.3);
            }
        }
    }

    #[test]
    fn suppressor_leaves_the_rest_alone() {
        let sr = 48000.0;
        // an even voice spectrum, a broad tilt and white noise: next to nothing happens
        let mut seed = 1u32;
        let noise: Vec<f32> = (0..48000)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 8) as f32 / (1u32 << 24) as f32 * 0.4 - 0.2
            })
            .collect();
        for (name, x) in [("buzz", buzz(sr, 1000.0, 0.0, 48000)), ("noise", noise)] {
            let mut s = Suppressor::new(sr);
            s.set(1.0, 0.5);
            let y: Vec<f32> = x.iter().map(|&v| s.process(v)).collect();
            let e = |v: &[f32]| v[9600..].iter().map(|a| (a * a) as f64).sum::<f64>();
            let diff: Vec<f32> = x.iter().zip(&y).map(|(a, b)| a - b).collect();
            let db = 10.0 * (e(&diff) / e(&x) + 1e-12).log10();
            eprintln!("{name}: change {db:.1} dB");
            assert!(db < -25.0, "{name}: {db} dB");
        }
        // 0 % and silence are bit-exact; pauses release the cut
        let x = buzz(sr, 3500.0, 16.0, 24000);
        let mut s = Suppressor::new(sr);
        s.set(0.0, 1.0);
        assert!(x.iter().all(|&v| s.process(v) == v));
        s.set(1.0, 0.5);
        x.iter().for_each(|&v| {
            s.process(v);
        });
        assert!(s.reduction_db() > 3.0);
        (0..48000).for_each(|_| {
            assert!(s.process(0.0).abs() < 1.0);
        });
        assert_eq!((s.reduction_db(), s.process(1e-5)), (0.0, 1e-5));
    }

    #[test]
    fn suppressor_moves_without_clicks() {
        let sr = 48000.0;
        // the resonance jumps on and off and the knobs jump too
        let (a, b) = (buzz(sr, 3500.0, 0.0, 48000), buzz(sr, 3500.0, 16.0, 48000));
        let x: Vec<f32> = (0..48000)
            .map(|i| {
                let m = 0.5 - 0.5 * (TAU * i as f32 / 9600.0).cos();
                a[i] + (b[i] - a[i]) * m
            })
            .collect();
        let mut s = Suppressor::new(sr);
        let y: Vec<f32> = x
            .iter()
            .enumerate()
            .map(|(i, &v)| {
                let on = (i / 4000) % 2 == 0;
                s.set(if on { 1.0 } else { 0.2 }, if on { 0.8 } else { 0.3 });
                s.process(v)
            })
            .collect();
        assert!(max_d2(&y) < 1.15 * max_d2(&x), "{} vs {}", max_d2(&y), max_d2(&x));
        assert!(y.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn limiter_catches_peaks_between_the_samples() {
        for sr in [44100.0f32, 48000.0, 96000.0] {
            // a quarter of the sample rate, sampled 45 degrees off its peaks: they lie 3 dB
            // above every sample
            let sine: Vec<f32> = (0..9600).map(|i| 1.2 * (TAU * (i as f32 * 0.25 + 0.125)).sin()).collect();
            // short bright bursts (consonants) at changing phases
            let bursts: Vec<f32> = (0..19200)
                .map(|i| {
                    let t = (i % 1777) as f32 / sr;
                    let f = 3000.0 + 900.0 * (i / 1777) as f32;
                    2.5 * (1.0 - (-t * 9000.0).exp()) * (-t * 900.0).exp() * (TAU * f * t + 0.7 * (i / 1777) as f32).sin()
                })
                .collect();
            for (name, x) in [("sine", sine), ("bursts", bursts)] {
                let limited = |between: bool| {
                    let mut l = Limiter::new(sr);
                    if !between {
                        l.tp.fir = Default::default(); // samples only, as up to 1.4
                    }
                    l.set_params(3.0, -1.0, 60.0, sr);
                    true_peak_db(&x.iter().map(|&v| l.process(v, -v).0).collect::<Vec<_>>())
                };
                let (tp, old) = (limited(true), limited(false));
                eprintln!("{sr} {name}: {tp:.2} dBTP, samples only {old:.2}");
                assert!(tp < -1.0 + 0.25, "{sr} {name}: {tp} dBTP");
                assert!(tp > -2.0, "{sr} {name}: over-limited, {tp} dBTP");
                assert!(sr > 80_000.0 || old > tp + 0.3, "{sr} {name}: samples only {old}, now {tp}");
            }
        }
    }

    /// Largest second difference: steps and kinks (clicks) stand out against smooth signals.
    fn max_d2(y: &[f32]) -> f32 {
        y.windows(3).map(|w| (w[2] - 2.0 * w[1] + w[0]).abs()).fold(0.0, f32::max)
    }

    /// Largest step from one sample to the next.
    fn max_d1(y: &[f32]) -> f32 {
        y.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max)
    }

    /// No rougher across a parameter jump at sample 12000 than on either side of it.
    fn assert_smooth(y: &[f32], what: &str) {
        let steady = max_d2(&y[1000..12000]).max(max_d2(&y[36000..]));
        let worst = max_d2(&y[1000..]);
        assert!(worst < 1.2 * steady, "{what}: {worst} vs steady {steady}");
    }

    fn rms_db(y: &[f32]) -> f32 {
        10.0 * (y.iter().map(|v| v * v).sum::<f32>() / y.len() as f32).log10()
    }

    /// A 220 Hz tone at the given RMS level (dBFS).
    fn tone_db(sr: f32, secs: f32, db: f32) -> Vec<f32> {
        sine(sr, 220.0, db_to_gain(db) * std::f32::consts::SQRT_2, (secs * sr) as usize)
    }

    #[test]
    fn opto_release_stays_program_dependent() {
        // set_params (every block) used to reset the slowed release to the base value
        let sr = 48000.0;
        let mut c = Compressor::new(sr, CompStyle::Opto);
        for (i, x) in sine(sr, 200.0, 1.0, 3 * 48000).iter().enumerate() {
            if i % 64 == 0 {
                c.set_params(-30.0, 4.0, 10.0, 300.0, 0.0, 1.0);
            }
            c.process(*x);
        }
        c.set_params(-30.0, 4.0, 10.0, 300.0, 0.0, 1.0);
        assert!(c.depth > 0.9, "depth {}", c.depth);
        assert!(c.rel > tc_coeff(300.0 * 3.0, sr), "release back at {}", c.rel);
    }

    #[test]
    fn compressor_parameter_jumps_glide() {
        let sr = 48000.0;
        let x = sine(sr, 1000.0, 0.3, 48000);
        let mut c = Compressor::new(sr, CompStyle::Opto);
        c.set_params(-20.0, 4.0, 10.0, 200.0, 0.0, 1.0);
        let y: Vec<f32> = x
            .iter()
            .enumerate()
            .map(|(i, &v)| {
                if i == 12000 {
                    c.set_params(-26.0, 4.0, 10.0, 200.0, 12.0, 0.5);
                }
                c.process(v)
            })
            .collect();
        assert_smooth(&y, "makeup / mix / threshold");
    }

    #[test]
    fn limiter_enable_switch_crossfades() {
        let sr = 48000.0;
        let mut l = Limiter::new(sr);
        l.set_params(12.0, -1.0, 50.0, sr);
        let x = sine(sr, 220.0, 0.5, 72000);
        let mut y = Vec::with_capacity(x.len());
        for (i, &v) in x.iter().enumerate() {
            if i == 24000 {
                l.enabled = false;
            }
            if i == 48000 {
                l.enabled = true;
            }
            y.push(l.process(v, v).0);
        }
        let steady = max_d1(&y[1000..24000]).max(max_d1(&y[30000..48000])).max(max_d1(&y[60000..]));
        let worst = max_d1(&y[1000..]);
        assert!(worst < 1.2 * steady, "{worst} vs steady {steady}");
        // and the drive glides as well
        let mut l = Limiter::new(sr);
        l.set_params(0.0, -1.0, 50.0, sr);
        let x = sine(sr, 220.0, 0.2, 48000);
        let y: Vec<f32> = x
            .iter()
            .enumerate()
            .map(|(i, &v)| {
                if i == 12000 {
                    l.set_params(12.0, -1.0, 50.0, sr);
                }
                l.process(v, v).0
            })
            .collect();
        let steady = max_d1(&y[1000..12000]).max(max_d1(&y[36000..]));
        let worst = max_d1(&y[1000..]);
        assert!(worst < 1.2 * steady, "drive: {worst} vs steady {steady}");
    }

    #[test]
    fn limiter_releases_evenly_in_db() {
        let sr = 48000.0;
        let mut l = Limiter::new(sr);
        l.set_params(0.0, -24.0, 50.0, sr);
        let mut gr = Vec::new();
        for i in 0..48000 {
            let x = if i < 4800 { 1.0 } else { 0.0 };
            l.process(x, x);
            gr.push(l.gain_reduction_db());
        }
        // exponential in dB: the same ratio over the same time (one time constant)
        let at = |ms: f32| gr[4800 + (ms * 48.0) as usize];
        let (a, b, c) = (at(20.0), at(70.0), at(120.0));
        let e = (-1.0f32).exp();
        assert!(a < -12.0 && (b / a - e).abs() < 0.03 && (c / b - e).abs() < 0.03, "{a} {b} {c}");
    }

    #[test]
    fn deesser_crossover_glides_without_clicks() {
        let sr = 48000.0;
        let mut d = DeEsser::new(sr);
        // no reduction: only the crossover's all-pass phase moves
        d.set_params(6500.0, -30.0, 0.0);
        let x = sine(sr, 3000.0, 0.3, 48000);
        let y: Vec<f32> = x
            .iter()
            .enumerate()
            .map(|(i, &v)| {
                if i == 12000 {
                    d.set_params(3500.0, -30.0, 0.0);
                }
                d.process(v)
            })
            .collect();
        assert_smooth(&y, "crossover");
    }

    #[test]
    fn relative_deessing_ignores_the_input_gain() {
        let sr = 48000.0;
        let gr_at = |gain: f32, relative: bool| {
            let mut d = DeEsser::new(sr);
            d.set_params(6500.0, -32.0, 12.0);
            d.set_relative(relative);
            for i in 0..24000 {
                let t = i as f32 / sr;
                d.process(gain * (0.2 * (TAU * 300.0 * t).sin() + 0.3 * (TAU * 8000.0 * t).sin()));
            }
            d.gain_reduction_db()
        };
        let (a, b) = (gr_at(1.0, true), gr_at(0.1, true));
        assert!(a < -3.0 && (a - b).abs() < 1.0, "relative: {a} vs {b}");
        let (a, b) = (gr_at(1.0, false), gr_at(0.1, false));
        assert!((a - b).abs() > 3.0, "absolute: {a} vs {b}");
    }

    /// Voice-like: 200 Hz with harmonics falling 6 dB per octave, at the given RMS (dBFS).
    fn voiced(sr: f32, secs: f32, db: f32) -> Vec<f32> {
        let amp = db_to_gain(db) / 0.893;
        (0..(secs * sr) as usize)
            .map(|i| {
                let t = i as f32 / sr;
                amp * (1..=20).map(|k| (TAU * 200.0 * k as f32 * t).sin() / k as f32).sum::<f32>()
            })
            .collect()
    }

    /// White noise between `lo` and `hi` Hz at the given RMS (dBFS).
    fn noise_band(sr: f32, secs: f32, db: f32, lo: f32, hi: f32) -> Vec<f32> {
        let mut rng = super::super::util::Rng::new(7);
        let hp = Biquad::new(Coeffs::highpass(sr, lo, 0.707));
        let lp = Biquad::new(Coeffs::lowpass(sr, hi, 0.707));
        let mut f = [hp, hp, lp, lp];
        let v: Vec<f32> = (0..(secs * sr) as usize)
            .map(|_| f.iter_mut().fold(2.0 * rng.next_f32() - 1.0, |v, b| b.process(v)))
            .collect();
        let k = db_to_gain(db) / db_to_gain(rms_db(&v));
        v.iter().map(|x| x * k).collect()
    }

    #[test]
    fn debreath_turns_down_breaths_only() {
        let sr = 48000.0;
        // phrase, breath, phrase, ess, phrase
        let parts = [
            voiced(sr, 1.0, -18.0),
            noise_band(sr, 0.5, -40.0, 1000.0, 5000.0),
            voiced(sr, 0.5, -18.0),
            noise_band(sr, 0.3, -35.0, 6000.0, 14000.0),
            voiced(sr, 0.5, -18.0),
        ];
        let x: Vec<f32> = parts.concat();
        let run = |breath_db: f32| {
            let mut g = Gate::new(sr);
            g.set_params(-80.0, 0.0, 1.0, 40.0, 150.0);
            g.set_breath(breath_db);
            let mut y = Vec::new();
            let mut gr = Vec::new();
            for &v in &x {
                y.push(g.process(v));
                gr.push(g.gain_reduction_db());
            }
            (y, gr)
        };
        let s = |t: f32| (t * sr) as usize;
        let (_, gr) = run(12.0);
        let mean = |a: usize, b: usize| gr[a..b].iter().sum::<f32>() / (b - a) as f32;
        let worst = |a: usize, b: usize| gr[a..b].iter().cloned().fold(0.0, f32::min);
        assert!(worst(0, s(1.0)) > -0.1, "first phrase touched: {}", worst(0, s(1.0)));
        assert!(mean(s(1.25), s(1.5)) < -10.0, "breath only {:.1} dB down", mean(s(1.25), s(1.5)));
        assert!(worst(s(1.7), s(2.0)) > -0.5, "phrase after the breath: {}", worst(s(1.7), s(2.0)));
        assert!(worst(s(2.0), s(2.3)) > -1.0, "the ess was taken for a breath: {}", worst(s(2.0), s(2.3)));
        assert!(worst(s(2.3), s(2.8)) > -0.5, "last phrase: {}", worst(s(2.3), s(2.8)));
        // off: exactly the plain gate
        let (y0, _) = run(0.0);
        let mut plain = Gate::new(sr);
        plain.set_params(-80.0, 0.0, 1.0, 40.0, 150.0);
        assert!(x.iter().zip(&y0).all(|(&v, &y)| plain.process(v) == y), "breath 0 dB changed the gate");
    }

    #[test]
    fn rider_brings_quiet_and_loud_phrases_to_the_target() {
        let sr = 48000.0;
        for level in [-28.0, -10.0] {
            let mut r = Rider::new(sr);
            r.set(-18.0, 12.0, false, 0.0);
            let y: Vec<f32> = tone_db(sr, 5.0, level).iter().map(|&v| r.process(v, 0.0)).collect();
            let out = rms_db(&y[4 * 48000..]);
            assert!((out + 18.0).abs() < 2.0, "{level} dB phrase came out at {out:.1} dB");
        }
    }

    #[test]
    fn rider_holds_in_pauses_and_keeps_its_range() {
        let sr = 48000.0;
        let mut r = Rider::new(sr);
        r.set(-18.0, 6.0, true, 0.0);
        for v in tone_db(sr, 2.0, -16.0) {
            r.process(v, 0.0);
        }
        let before = r.ride_db();
        // 3 s of room noise at -50 dBFS: not pumped up
        let mut rng = super::super::util::Rng::new(5);
        for _ in 0..3 * 48000 {
            r.process(0.011 * (rng.next_f32() - 0.5), 0.0);
        }
        assert!((r.ride_db() - before).abs() < 1.0, "ride moved from {before} to {} in the pause", r.ride_db());
        for (level, limit) in [(-30.0, 6.0), (-2.0, -6.0)] {
            let mut r = Rider::new(sr);
            r.set(-18.0, 6.0, true, 0.0);
            for v in tone_db(sr, 3.0, level) {
                r.process(v, 0.0);
            }
            assert!((r.ride_db() - limit).abs() < 1e-3, "{level} dB: ride {}", r.ride_db());
        }
    }

    #[test]
    fn rider_follows_the_beat() {
        let sr = 48000.0;
        let mut r = Rider::new(sr);
        r.set(-18.0, 12.0, true, 1.0);
        let mut steady = 0.0;
        for (i, v) in tone_db(sr, 12.0, -18.0).into_iter().enumerate() {
            // the beat gets 6 dB louder for the last 4 s
            let b = if i < 8 * 48000 { 0.1 } else { 0.2 } * (TAU * 55.0 * i as f32 / sr).sin();
            r.process(v, b);
            if i == 8 * 48000 - 1 {
                steady = r.ride_db();
            }
        }
        assert!(steady.abs() < 1.0, "steady beat moved the ride to {steady}");
        assert!(r.ride_db() > 2.5, "louder beat: ride {}", r.ride_db());
    }
}

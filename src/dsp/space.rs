//! Width and space: doubler (micro-pitch double tracking), stack layers (pitched duplicates for
//! vocal stacks), tempo-synced stereo delay (normal / reverse, auto-throw) with ducking, FDN reverb.
//!
//! No delay line is ever cleared in one go on the audio thread (that is several MiB at high sample
//! rates): `reset()` only restarts a count of the samples written since, and every read of older
//! data returns silence, exactly as if the buffer had been cleared.

use super::biquad::{Biquad2, Coeffs};
use super::util::{cubic, db_to_gain, floor, sanitize, tc_coeff, DelayLine, Rng, Smooth};
use super::{Voice, BLOCK};
use std::f32::consts::{LN_10, LN_2, PI, SQRT_2, TAU};

// ---------------------------------------------------------------------------------------------
// Cheap sine LFO
// ---------------------------------------------------------------------------------------------

/// Sine oscillator by rotating a unit phasor (a few multiplies per sample instead of `sin()`).
#[derive(Clone, Copy)]
pub struct Lfo {
    c: f32,
    s: f32,
    rc: f32,
    rs: f32,
}

impl Lfo {
    pub fn new(rate_hz: f32, phase: f32, sr: f32) -> Self {
        let w = TAU * rate_hz / sr;
        Lfo { c: (TAU * phase).cos(), s: (TAU * phase).sin(), rc: w.cos(), rs: w.sin() }
    }

    /// Next value of sin(2π·rate·t + phase).
    #[inline]
    pub fn next(&mut self) -> f32 {
        let c = self.c * self.rc - self.s * self.rs;
        let s = self.c * self.rs + self.s * self.rc;
        // keep the phasor on the unit circle (one Newton step of 1/sqrt)
        let k = 1.5 - 0.5 * (c * c + s * s);
        self.c = c * k;
        self.s = s * k;
        self.s
    }
}

// ---------------------------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------------------------

/// Delay-line read that treats everything older than the last `valid` writes as silence.
#[inline]
fn tap(line: &DelayLine, d: usize, valid: usize) -> f32 {
    if d < valid {
        line.read_int(d)
    } else {
        0.0
    }
}

/// Linear-interpolated read, same rule.
#[inline]
fn read_lin(line: &DelayLine, d: f32, valid: usize) -> f32 {
    let d = d.max(0.0);
    let i = d as usize;
    if i + 1 < valid {
        return line.read(d);
    }
    let a = tap(line, i, valid);
    a + (tap(line, i + 1, valid) - a) * (d - i as f32)
}

/// Cubic (Hermite) read, same rule.
#[inline]
fn read_cub(line: &DelayLine, d: f32, valid: usize) -> f32 {
    let d = d.max(1.0);
    let i = d as usize;
    if i + 2 < valid {
        return line.read_cubic(d);
    }
    let [xm1, x0, x1, x2] = [i - 1, i, i + 1, i + 2].map(|d| tap(line, d, valid));
    cubic(xm1, x0, x1, x2, d - i as f32)
}

#[inline]
fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Soft limit for what goes into a delay line: unity gain for normal levels, saturating at ±2,
/// so hot vocals reach the first echo undistorted and only runaway feedback gets squashed.
#[inline]
fn soft_limit(v: f32) -> f32 {
    sanitize(2.0 * (0.5 * v).tanh())
}

/// `beats` quarter notes in seconds (a missing or odd tempo counts as 120 BPM).
fn beats_to_seconds(beats: f32, tempo_bpm: f32) -> f32 {
    let tempo = if tempo_bpm.is_finite() && tempo_bpm > 20.0 { tempo_bpm.min(999.0) } else { 120.0 };
    beats * 60.0 / tempo
}

/// 12 dB/oct high-pass and (optionally) low-pass for two channels. Corner changes glide in
/// octaves (~25 ms) and the coefficients follow every 8 samples, so automation never makes a
/// running biquad jump far (no zipper noise, no clicks).
struct Filters2 {
    sr: f32,
    hp: Biquad2,
    lp: Biquad2,
    use_lp: bool,
    /// log2 of the corner frequencies, current and target
    hp_cur: f32,
    hp_tgt: f32,
    lp_cur: f32,
    lp_tgt: f32,
    k: f32,
    tick: u32,
    moving: bool,
}

impl Filters2 {
    fn new(sr: f32, hp_hz: f32, lp_hz: Option<f32>) -> Self {
        let hp = Self::corner(sr, hp_hz);
        let lp = Self::corner(sr, lp_hz.unwrap_or(20000.0));
        let mut f = Self {
            sr,
            hp: Biquad2::default(),
            lp: Biquad2::default(),
            use_lp: lp_hz.is_some(),
            hp_cur: hp,
            hp_tgt: hp,
            lp_cur: lp,
            lp_tgt: lp,
            k: tc_coeff(25.0, sr / 8.0),
            tick: 0,
            moving: false,
        };
        f.update();
        f
    }

    fn corner(sr: f32, hz: f32) -> f32 {
        let hz = if hz.is_finite() { hz } else { 1000.0 };
        hz.clamp(10.0, sr * 0.45).log2()
    }

    fn set(&mut self, hp_hz: f32, lp_hz: f32) {
        let hp = Self::corner(self.sr, hp_hz);
        let lp = if self.use_lp { Self::corner(self.sr, lp_hz) } else { self.lp_tgt };
        if hp != self.hp_tgt || lp != self.lp_tgt {
            self.hp_tgt = hp;
            self.lp_tgt = lp;
            self.moving = true;
        }
    }

    /// Jump to the targets (when nothing is playing through the filters).
    fn snap(&mut self) {
        if self.moving {
            self.hp_cur = self.hp_tgt;
            self.lp_cur = self.lp_tgt;
            self.moving = false;
            self.update();
        }
    }

    fn update(&mut self) {
        let c = Coeffs::highpass(self.sr, self.hp_cur.exp2(), 0.707);
        self.hp.set([c; 2]);
        if self.use_lp {
            let c = Coeffs::lowpass(self.sr, self.lp_cur.exp2(), 0.707);
            self.lp.set([c; 2]);
        }
    }

    /// Advances the corner glide; call once per sample.
    #[inline]
    fn tick(&mut self) {
        if !self.moving {
            return;
        }
        self.tick += 1;
        if self.tick < 8 {
            return;
        }
        self.tick = 0;
        let glide = |cur: f32, tgt: f32, k: f32| {
            let v = tgt + (cur - tgt) * k;
            if (v - tgt).abs() < 0.002 {
                tgt
            } else {
                v
            }
        };
        self.hp_cur = glide(self.hp_cur, self.hp_tgt, self.k);
        self.lp_cur = glide(self.lp_cur, self.lp_tgt, self.k);
        self.moving = self.hp_cur != self.hp_tgt || self.lp_cur != self.lp_tgt;
        self.update();
    }

    #[inline]
    fn process(&mut self, x: [f32; 2]) -> [f32; 2] {
        let y = self.hp.process(x);
        if self.use_lp {
            self.lp.process(y)
        } else {
            y
        }
    }

    /// A block, in place, with the glide.
    fn process_block(&mut self, l: &mut [f32], r: &mut [f32]) {
        for (l, r) in l.iter_mut().zip(r) {
            self.tick();
            [*l, *r] = self.process([*l, *r]);
        }
    }

    fn reset(&mut self) {
        self.hp.reset();
        self.lp.reset();
    }
}

/// Slow random wander in about -1..1: a new random goal every 0.5-1.3 s, approached through two
/// one-pole stages (no periodic wobble, no corners). `rate` = calls of `next()` per second.
struct Drift {
    rng: Rng,
    goal: f32,
    s1: f32,
    value: f32,
    left: u32,
    k: f32,
    rate: f32,
}

impl Drift {
    fn new(seed: u32, rate: f32) -> Self {
        let mut rng = Rng::new(seed);
        let start = rng.next_f32() * 2.0 - 1.0;
        Self { rng, goal: start, s1: start, value: start, left: 0, k: 1.0 - tc_coeff(250.0, rate), rate }
    }

    #[inline]
    fn next(&mut self) -> f32 {
        if self.left == 0 {
            self.goal = self.rng.next_f32() * 2.0 - 1.0;
            self.left = (self.rate * (0.5 + 0.8 * self.rng.next_f32())) as u32 + 1;
        }
        self.left -= 1;
        self.s1 += (self.goal - self.s1) * self.k;
        self.value += (self.s1 - self.value) * self.k;
        self.value
    }
}

// ---------------------------------------------------------------------------------------------
// Doubler
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct ShiftConst {
    /// shortest delay a tap may be heard at
    margin: f32,
    span_min: f32,
    span_max: f32,
    /// length of a tap crossfade (samples)
    xfade: f32,
}

/// One doubled voice: a two-tap delay-line pitch shifter with a constant small detune (a
/// "second take" slightly sharp or flat, not a chorus wobble).
struct MicroShift {
    /// position in the shifter cycle (0..1); the second tap sits half a cycle away
    phase: f32,
    /// +1 = detuned up, -1 = down
    dir: f32,
    /// delay relative to the base delay
    mul: f32,
    drift: Drift,
}

impl MicroShift {
    /// A block, added to `y`. The line holds the block already.
    fn process(&mut self, line: &DelayLine, valid: usize, base: &[f32], cents: &[f32], k: &ShiftConst, y: &mut [f32]) {
        // each step is a loop of its own, so that all but the two serial ones (drift, phase) run
        // four samples at a time
        let n = y.len().min(BLOCK);
        let (mut drift, mut phase) = ([0.0; BLOCK], [0.0; BLOCK]);
        let (mut center, mut cycle, mut xf) = ([0.0; BLOCK], [0.0; BLOCK], [0.0; BLOCK]);
        drift[..n].iter_mut().for_each(|d| *d = self.drift.next());
        for i in 0..n {
            let c = self.dir * cents[i] + drift[i] * (Doubler::DRIFT_CENTS + Doubler::DRIFT_REL * cents[i]);
            let a = c * (LN_2 / 1200.0);
            let rate = a + 0.5 * a * a; // pitch ratio - 1
            center[i] = base[i] * self.mul;
            // the audible part of each tap's sweep covers `span` samples around the centre
            let span = (2.0 * (center[i] - k.margin)).clamp(k.span_min, k.span_max);
            // crossfade share of the cycle: always about `xfade` samples long, whatever the detune
            xf[i] = (0.5 * k.xfade * rate.abs() / span).clamp(0.01, 0.25);
            cycle[i] = span / (0.5 + xf[i]);
            phase[i] = rate / cycle[i];
        }
        for p in &mut phase[..n] {
            self.phase += *p;
            self.phase -= floor(self.phase);
            *p = self.phase;
        }
        // delay and gain of the two taps
        let (mut d, mut g) = ([[0.0; BLOCK]; 2], [[0.0; BLOCK]; 2]);
        for (t, (d, g)) in d.iter_mut().zip(&mut g).enumerate() {
            for i in 0..n {
                let ph = phase[i] + 0.5 * t as f32;
                let ph = if ph >= 1.0 { ph - 1.0 } else { ph };
                // trapezoid window around the middle of the cycle; the two taps always sum to 1
                // and a tap only jumps back (phase wrap) while it is silent
                g[i] = smoothstep((0.25 + 0.5 * xf[i] - (ph - 0.5).abs()) * (1.0 / xf[i]));
                d[i] = center[i] + cycle[i] * (0.5 - ph);
            }
        }
        for (d, g) in d.iter().zip(&g) {
            if g[..n].iter().any(|&g| g > 0.0) {
                let mut tap = [0.0; BLOCK];
                line.cubic_block(&d[..n], n as isize - 1, valid, &mut tap[..n]);
                for ((y, tap), g) in y.iter_mut().zip(&tap).zip(g) {
                    *y += g * tap;
                }
            }
        }
    }
}

/// Two short pitch-shifted copies of the (mono) vocal, one a few cents sharp and one a few cents
/// flat, at different short delays and panned left/right: automatic double tracking without the
/// slow-chorus wobble of a modulated delay (which shows on hard-tuned notes).
pub struct Doubler {
    sr: f32,
    line: DelayLine,
    valid: usize,
    /// see `StereoDelay::was_reset`
    was_reset: bool,
    voices: [MicroShift; 2],
    k: ShiftConst,
    lp1: f32,
    lp2: f32,
    lp_c: f32,
    amount: Smooth,
    width: Smooth,
    base: Smooth,
    cents: Smooth,
}

impl Doubler {
    /// random pitch wander of each voice (cents): fixed part + share of the detune
    const DRIFT_CENTS: f32 = 1.5;
    const DRIFT_REL: f32 = 0.2;

    pub fn new(sr: f32) -> Self {
        let mut amount = Smooth::new(0.0);
        amount.set_time(25.0, sr);
        let mut base = Smooth::new(16.0 * 0.001 * sr);
        base.set_time(80.0, sr);
        let mut width = Smooth::new(0.8);
        width.set_time(30.0, sr);
        let mut cents = Smooth::new(8.0);
        cents.set_time(60.0, sr);
        let ms = 0.001 * sr;
        Self {
            sr,
            line: DelayLine::new((sr * 0.12) as usize),
            valid: 0,
            was_reset: false,
            voices: [
                MicroShift { phase: 0.5, dir: 1.0, mul: 1.0, drift: Drift::new(0x0D0B_1E01, sr) },
                MicroShift { phase: 0.3, dir: -1.0, mul: 1.37, drift: Drift::new(0x0D0B_1E02, sr) },
            ],
            k: ShiftConst { margin: 1.5 * ms, span_min: 1.0 * ms, span_max: 12.0 * ms, xfade: 40.0 * ms },
            lp1: 0.0,
            lp2: 0.0,
            lp_c: (-2.0 * PI * 9000.0f32.min(sr * 0.45) / sr).exp(),
            amount,
            width,
            base,
            cents,
        }
    }

    /// Forgets the audio in the delay line (constant time, nothing is cleared).
    pub fn reset(&mut self) {
        self.valid = 0;
        self.was_reset = true;
        self.lp1 = 0.0;
        self.lp2 = 0.0;
    }

    pub fn set_params(&mut self, amount: f32, width: f32, delay_ms: f32, detune_cents: f32) {
        self.amount.set_target(amount.clamp(0.0, 1.0));
        self.width.set_target(width.clamp(0.0, 1.0));
        self.base.set_target(delay_ms.clamp(3.0, 50.0) * 0.001 * self.sr);
        self.cents.set_target(detune_cents.clamp(0.0, 40.0));
        if self.was_reset && self.valid == 0 {
            // just switched on: gliding there would bend the pitch
            self.base.snap(self.base.target());
            self.cents.snap(self.cents.target());
        }
    }

    /// False once it is switched off and faded out (then it can be skipped).
    #[inline]
    pub fn is_active(&self) -> bool {
        self.amount.target() > 0.0 || self.amount.value > 0.0
    }

    /// One sample; returns (left, right) including the dry signal in the centre.
    pub fn process(&mut self, x: f32) -> (f32, f32) {
        let (mut l, mut r) = ([0.0], [0.0]);
        self.process_block(&[x], &mut l, &mut r);
        (l[0], r[0])
    }

    /// A block of the vocal; the stereo result (dry included) goes to `l`, `r`.
    pub fn process_block(&mut self, x: &[f32], l: &mut [f32], r: &mut [f32]) {
        let n = x.len();
        self.line.write_block(x);
        self.valid = self.valid.saturating_add(n);
        let (mut base, mut cents, mut amount, mut width) = ([0.0; BLOCK], [0.0; BLOCK], [0.0; BLOCK], [0.0; BLOCK]);
        self.base.fill(&mut base[..n]);
        self.cents.fill(&mut cents[..n]);
        self.amount.fill(&mut amount[..n]);
        self.width.fill(&mut width[..n]);
        l.fill(0.0);
        r.fill(0.0);
        for (voice, y) in self.voices.iter_mut().zip([&mut *l, &mut *r]) {
            voice.process(&self.line, self.valid, &base[..n], &cents[..n], &self.k, y);
        }
        for i in 0..n {
            // keep the doubles a bit darker than the lead
            let (v1, v2) = (l[i], r[i]);
            self.lp1 = v1 + (self.lp1 - v1) * self.lp_c;
            self.lp2 = v2 + (self.lp2 - v2) * self.lp_c;
            let (g, w) = (amount[i] * 0.75, width[i]);
            l[i] = x[i] + (self.lp1 * (1.0 + w) * 0.5 + self.lp2 * (1.0 - w) * 0.5) * g;
            r[i] = x[i] + (self.lp2 * (1.0 + w) * 0.5 + self.lp1 * (1.0 - w) * 0.5) * g;
        }
    }

    /// Switched off, but still fading out.
    pub fn fades_out(&self) -> bool {
        self.is_active() && self.amount.target() <= 0.0
    }
}

// ---------------------------------------------------------------------------------------------
// Stack layers
// ---------------------------------------------------------------------------------------------

/// One stack layer: a pitched duplicate of the vocal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StackLayer {
    /// Interval in semitones, -12..+12 (fractional is fine; the caller may change it per block).
    pub semi: f32,
    /// 0..1; a layer at 0 is skipped entirely.
    pub level: f32,
    /// -1 = left .. +1 = right (constant power, unity gain in the centre).
    pub pan: f32,
}

/// Settings of the [`Stacker`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StackSettings {
    pub layers: [StackLayer; 2],
    /// High-pass of the layers, 80..1000 Hz.
    pub hpf_hz: f32,
    /// Low-pass of the layers, 2..20 kHz.
    pub lpf_hz: f32,
    /// Timing spread 0..40 ms: layer 1 comes 0.32 x spread and layer 2 the full spread later
    /// (8 and 25 ms at 25 ms), on top of the shifter's own ~10-20 ms.
    pub spread_ms: f32,
}

impl Default for StackSettings {
    fn default() -> Self {
        Self {
            layers: [
                StackLayer { semi: 12.0, level: 0.0, pan: -0.5 },
                StackLayer { semi: -12.0, level: 0.0, pan: 0.5 },
            ],
            hpf_hz: 150.0,
            lpf_hz: 12000.0,
            spread_ms: 15.0,
        }
    }
}

struct Layer {
    /// interval (semitones), smoothed at control rate
    semi: f32,
    semi_tgt: f32,
    ratio: f32,
    gl: Smooth,
    gr: Smooth,
    /// share of the spread this layer is delayed by
    offset: f32,
    /// main tap delay and the tap fading out after a splice (samples)
    d: f32,
    d_old: f32,
    fade: f32,
    fade_step: f32,
    drift: Drift,
    on: bool,
}

impl Layer {
    fn new(sr: f32, seed: u32, offset: f32) -> Self {
        let mut g = Smooth::new(0.0);
        g.set_time(20.0, sr);
        Self {
            semi: 0.0,
            semi_tgt: 0.0,
            ratio: 1.0,
            gl: g,
            gr: g,
            offset,
            d: 0.0,
            d_old: 0.0,
            fade: 0.0,
            fade_step: 0.0,
            drift: Drift::new(seed, sr / Stacker::CTL as f32),
            on: false,
        }
    }

    /// Splicing delay-line shifter: the main tap reads at `ratio` x speed (so formants move with
    /// the pitch); when it leaves [lo, lo + j] it jumps by whole multiples of `j` (a whole number
    /// of periods when the period is known, so it lands on the same point of the waveform) while
    /// the old tap fades out over about `xf` samples.
    #[inline]
    fn shift(&mut self, line: &DelayLine, valid: usize, lo: f32, j: f32, xf: f32, room: f32) -> f32 {
        let step = 1.0 - self.ratio;
        self.d += step;
        if self.fade <= 0.0 {
            let hi = lo + j;
            if self.d < lo || self.d > hi {
                let n = if self.d < lo { ((lo - self.d) / j).ceil() } else { -((self.d - hi) / j).ceil() };
                self.d_old = self.d;
                self.d += n * j;
                let speed = step.abs().max(1e-6);
                // the old tap keeps moving: it must neither overlap the next splice nor (pitch up)
                // run into the write position
                let mut x = xf.min(0.9 * j / speed);
                if step < 0.0 {
                    x = x.min(room / speed);
                }
                self.fade = 1.0;
                self.fade_step = 1.0 / x.max(8.0);
            }
        }
        let y = read_cub(line, self.d, valid);
        if self.fade > 0.0 {
            self.d_old += step;
            let g = smoothstep(self.fade);
            self.fade -= self.fade_step;
            y + (read_cub(line, self.d_old, valid) - y) * g
        } else {
            y
        }
    }
}

/// Stack layers: two pitched duplicates of the vocal (octaves, fifths, in-key harmonies; the
/// "chipmunk" formant shift of +12 is part of the sound), each with level and pan, a shared
/// band-pass, timing spread and slow random pitch drift so they sound like separate takes.
///
/// `process()` returns only the layers (stereo); the dry vocal is not touched or delayed.
pub struct Stacker {
    sr: f32,
    line: DelayLine,
    valid: usize,
    layers: [Layer; 2],
    filt: Filters2,
    spread: Smooth,
    duck: f32,
    duck_up: f32,
    duck_down: f32,
    drift_cents: f32,
    semi_k: f32,
    tick: u32,
    /// shortest delay of a main tap (samples): margin + room for a fading tap
    lo: f32,
    room: f32,
    j_min: f32,
    j_fixed: f32,
    xf_min: f32,
    xf_max: f32,
    xf_unvoiced: f32,
    p_min: f32,
    p_max: f32,
}

impl Stacker {
    /// gain of the layers on unvoiced sounds (consonants, breaths)
    pub const UNVOICED_GAIN: f32 = 0.3;
    /// control-rate period (intervals, drift)
    const CTL: u32 = 8;

    pub fn new(sr: f32) -> Self {
        let ms = 0.001 * sr;
        let mut spread = Smooth::new(15.0);
        spread.set_time(100.0, sr);
        let mut s = Self {
            sr,
            line: DelayLine::new((0.15 * sr) as usize),
            valid: 0,
            layers: [Layer::new(sr, 0x57AC_0001, 0.32), Layer::new(sr, 0x57AC_0002, 1.0)],
            filt: Filters2::new(sr, 150.0, Some(12000.0)),
            spread,
            duck: 1.0,
            duck_up: 1.0 - tc_coeff(8.0, sr),
            duck_down: 1.0 - tc_coeff(30.0, sr),
            drift_cents: 5.0,
            semi_k: tc_coeff(15.0, sr / Self::CTL as f32),
            tick: 0,
            lo: 6.5 * ms,
            room: 5.0 * ms,
            j_min: 6.0 * ms,
            j_fixed: 30.0 * ms,
            xf_min: 2.0 * ms,
            xf_max: 8.0 * ms,
            xf_unvoiced: 10.0 * ms,
            p_min: sr / 1500.0,
            p_max: sr / 50.0,
        };
        s.set(&StackSettings::default());
        s
    }

    pub fn set(&mut self, s: &StackSettings) {
        let was_on = self.is_active();
        let spread = self.spread.value * 0.001 * self.sr;
        for (l, c) in self.layers.iter_mut().zip(s.layers.iter()) {
            let fin = |v: f32, lo: f32, hi: f32| if v.is_finite() { v.clamp(lo, hi) } else { 0.0 };
            let level = fin(c.level, 0.0, 1.0);
            let a = (fin(c.pan, -1.0, 1.0) + 1.0) * (PI / 4.0);
            // (cos(π/2) is -4e-8 in f32: clamp so hard pans are exactly silent on the other side)
            l.gl.set_target(level * SQRT_2 * a.cos().max(0.0));
            l.gr.set_target(level * SQRT_2 * a.sin().max(0.0));
            l.semi_tgt = fin(c.semi, -12.0, 12.0);
            if level > 0.0 && !l.on {
                // (re)start the layer: take the interval at once, tap in the middle of its range
                l.on = true;
                l.semi = l.semi_tgt;
                l.ratio = (l.semi / 12.0).exp2();
                l.d = self.lo + l.offset * spread + 0.5 * self.j_fixed;
                l.fade = 0.0;
            }
        }
        if !was_on && self.is_active() {
            self.filt.reset();
        }
        self.filt.set(s.hpf_hz.clamp(20.0, 2000.0), s.lpf_hz.clamp(1000.0, 20000.0));
        if !self.is_active() {
            self.filt.snap();
        }
        self.spread.set_target(if s.spread_ms.is_finite() { s.spread_ms.clamp(0.0, 40.0) } else { 0.0 });
    }

    /// Random pitch drift of each layer in cents (default 5; 0 = exact intervals).
    pub fn set_drift_cents(&mut self, cents: f32) {
        self.drift_cents = cents.clamp(0.0, 20.0);
    }

    /// False when every layer is at level 0 and faded out (process() then returns silence at
    /// almost no cost).
    pub fn is_active(&self) -> bool {
        self.layers.iter().any(|l| l.on)
    }

    /// Forgets the audio in the delay line (constant time, nothing is cleared).
    pub fn reset(&mut self) {
        self.valid = 0;
        self.filt.reset();
        let spread = self.spread.value * 0.001 * self.sr;
        for l in self.layers.iter_mut() {
            l.fade = 0.0;
            l.d = self.lo + l.offset * spread + 0.5 * self.j_fixed;
        }
    }

    /// One mono sample in; the stereo layer signal out (no dry). `period` is the current pitch
    /// period of the input in samples, if known: splices then jump by whole periods (clean on
    /// sung notes); without it they use a fixed ~30 ms window. `voiced` = false (consonants,
    /// breaths) ducks the layers smoothly, but not to zero.
    #[inline]
    pub fn process(&mut self, x: f32, period: Option<f32>, voiced: bool) -> (f32, f32) {
        self.line.write(x);
        self.valid = self.valid.saturating_add(1);
        if !(self.layers[0].on || self.layers[1].on) {
            return (0.0, 0.0);
        }
        if self.tick == 0 {
            let (dc, k) = (self.drift_cents, self.semi_k);
            for l in self.layers.iter_mut().filter(|l| l.on) {
                l.semi = l.semi_tgt + (l.semi - l.semi_tgt) * k;
                if (l.semi - l.semi_tgt).abs() < 1e-4 {
                    l.semi = l.semi_tgt;
                }
                let c = l.semi * 100.0 + l.drift.next() * dc;
                l.ratio = (c * (1.0 / 1200.0)).exp2();
            }
        }
        self.tick = (self.tick + 1) % Self::CTL;
        let (j, xf) = match period {
            Some(p) if p.is_finite() && p >= self.p_min && p <= self.p_max => {
                ((self.j_min / p).ceil().max(1.0) * p, (2.0 * p).clamp(self.xf_min, self.xf_max))
            }
            _ => (self.j_fixed, self.xf_unvoiced),
        };
        let goal = if voiced { 1.0 } else { Self::UNVOICED_GAIN };
        self.duck += (goal - self.duck) * if goal > self.duck { self.duck_up } else { self.duck_down };
        let spread = self.spread.next() * 0.001 * self.sr;
        let (line, valid, lo, room) = (&self.line, self.valid, self.lo, self.room);
        let (mut l, mut r) = (0.0, 0.0);
        for layer in self.layers.iter_mut() {
            if !layer.on {
                continue;
            }
            let gl = layer.gl.next();
            let gr = layer.gr.next();
            let y = layer.shift(line, valid, lo + layer.offset * spread, j, xf, room);
            l += y * gl;
            r += y * gr;
            if gl == 0.0 && gr == 0.0 && layer.gl.target() == 0.0 && layer.gr.target() == 0.0 {
                layer.on = false;
            }
        }
        self.filt.tick();
        let g = self.duck;
        let [l, r] = self.filt.process([l, r]);
        (l * g, r * g)
    }

    /// A block; the layers (no dry) go to `l`, `r`.
    pub fn process_block(&mut self, x: &[f32], voice: &[Voice], l: &mut [f32], r: &mut [f32]) {
        for (((&x, v), l), r) in x.iter().zip(voice).zip(l).zip(r) {
            (*l, *r) = self.process(x, v.period, v.voiced);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Ducking envelope shared by delay & reverb
// ---------------------------------------------------------------------------------------------

/// Turns the dry vocal level into a 0..1 "presence" for the wet signals: effects get out of the
/// way while the vocal is present and bloom in the gaps. The threshold follows the vocal's own
/// level, so the ducking does not depend on gain staging.
pub struct Ducker {
    ms: f32,
    ms_c: f32,
    ref_db: f32,
    ref_up: f32,
    ref_down: f32,
    tick: u32,
    hold: u32,
    hold_ticks: u32,
    release: f32,
    presence: f32,
}

impl Ducker {
    const TICK: u32 = 16;
    /// starting guess of the vocal level (vocals normalised to around -18 dBFS RMS)
    const REF_START_DB: f32 = -18.0;

    pub fn new(sr: f32) -> Self {
        let rate = sr / Self::TICK as f32;
        Self {
            ms: 0.0,
            ms_c: tc_coeff(10.0, sr),
            ref_db: Self::REF_START_DB,
            ref_up: 1.0 - tc_coeff(250.0, rate),
            ref_down: 1.0 - tc_coeff(3000.0, rate),
            tick: 0,
            hold: 0,
            hold_ticks: (0.08 * rate) as u32,
            release: 1.0 / (0.15 * rate),
            presence: 0.0,
        }
    }

    /// Feed the dry signal, returns the 0..1 presence (updated every 16 samples, the effects
    /// smooth it anyway).
    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let p = x * x;
        self.ms = sanitize(p + (self.ms - p) * self.ms_c);
        self.tick = self.tick.wrapping_add(1);
        if self.tick.is_multiple_of(Self::TICK) {
            self.update();
        }
        self.presence
    }

    /// A block of the dry signal; the presence per sample goes to `out`.
    pub fn process_block(&mut self, x: &[f32], out: &mut [f32]) {
        x.iter().zip(out).for_each(|(&x, p)| *p = self.process(x));
    }

    fn update(&mut self) {
        // RMS over ~10 ms
        let db = 10.0 * self.ms.max(1e-12).log10();
        // the vocal's own level: rises quickly to louder singing, follows quieter singing slowly
        // and ignores the gaps (anything 25 dB or more below it)
        if db > self.ref_db {
            self.ref_db += (db - self.ref_db) * self.ref_up;
        } else if db > self.ref_db - 25.0 {
            self.ref_db += (db - self.ref_db) * self.ref_down;
        }
        self.ref_db = self.ref_db.max(-60.0);
        // fully present down to 12 dB below that level, gone 30 dB below it
        let p = ((db - self.ref_db + 30.0) / 18.0).clamp(0.0, 1.0);
        if p >= self.presence {
            self.presence = p;
            self.hold = self.hold_ticks;
        } else if self.hold > 0 {
            // 80 ms hold: short gaps between syllables don't open the effects
            self.hold -= 1;
        } else {
            // then let go within 150 ms
            self.presence = (self.presence - self.release).max(p);
        }
    }

    /// Last presence value (0..1).
    pub fn presence(&self) -> f32 {
        self.presence
    }

    pub fn reset(&mut self) {
        self.ms = 0.0;
        self.ref_db = Self::REF_START_DB;
        self.hold = 0;
        self.presence = 0.0;
    }
}

#[inline]
pub fn duck_gain(presence: f32, amount: f32) -> f32 {
    // up to -18 dB of ducking at 100 %
    db_to_gain(-18.0 * amount.clamp(0.0, 1.0) * presence)
}

/// Ducking of one effect: the gain follows the presence, un-ducked during a throw.
struct Duck {
    amount: f32,
    s: Smooth,
    /// presence the gain was computed for (-1 = recompute), and the gain
    at: f32,
    gain: f32,
}

impl Duck {
    fn new(ms: f32, sr: f32) -> Self {
        let mut s = Smooth::new(1.0);
        s.set_time(ms, sr);
        Self { amount: 0.0, s, at: -1.0, gain: 1.0 }
    }

    fn set(&mut self, amount: f32) {
        if amount != self.amount {
            self.amount = amount;
            self.at = -1.0;
        }
    }

    /// `th`: how much of a throw is on.
    #[inline]
    fn next(&mut self, presence: f32, th: f32) -> f32 {
        if presence != self.at {
            self.at = presence;
            self.gain = duck_gain(presence, self.amount);
        }
        self.s.set_target(self.gain + (1.0 - self.gain) * th);
        self.s.next()
    }
}

/// Auto-throw state of one effect, driven by the ducker's presence: when the voice stops after
/// at least 400 ms, the effect gets a throw window (it un-ducks and holds its tail); singing
/// again ends it early.
struct Throw {
    amount: f32,
    len: u32,
    voiced: u32,
    min_voiced: u32,
    left: u32,
    env: f32,
    up: f32,
    down: f32,
    down_fast: f32,
}

impl Throw {
    fn new(sr: f32) -> Self {
        Self {
            amount: 0.0,
            len: (sr * 0.5) as u32,
            voiced: 0,
            min_voiced: (sr * 0.4) as u32,
            left: 0,
            env: 0.0,
            up: 1.0 / (0.02 * sr),
            down: 1.0 / (0.3 * sr),
            down_fast: 1.0 / (0.04 * sr),
        }
    }

    fn set(&mut self, amount: f32, seconds: f32, sr: f32) {
        self.amount = if amount.is_finite() { amount.clamp(0.0, 1.0) } else { 0.0 };
        self.len = (seconds.clamp(0.05, 20.0) * sr) as u32;
    }

    fn reset(&mut self) {
        self.voiced = 0;
        self.left = 0;
        self.env = 0.0;
    }

    /// Feed the presence; returns how much of a throw is on (0..1, already scaled by the amount).
    #[inline]
    fn next(&mut self, presence: f32) -> f32 {
        if presence >= 0.5 {
            self.voiced = self.voiced.saturating_add(1);
            self.left = 0;
            self.env = (self.env - self.down_fast).max(0.0);
        } else {
            if self.voiced >= self.min_voiced && self.amount > 0.0 {
                self.left = self.len;
            }
            self.voiced = 0;
            if self.left > 0 {
                self.left -= 1;
                self.env = (self.env + self.up).min(1.0);
            } else if self.env > 0.0 {
                self.env = (self.env - self.down).max(0.0);
            }
        }
        self.env * self.amount
    }
}

// ---------------------------------------------------------------------------------------------
// Stereo delay
// ---------------------------------------------------------------------------------------------

/// Delay playback mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DelayMode {
    /// ordinary echoes
    #[default]
    Normal,
    /// every echo plays the last delay-length segment backwards
    Reverse,
}

impl DelayMode {
    /// 0 = normal, 1 = reverse (anything else = normal).
    pub fn from_index(i: usize) -> Self {
        if i == 1 {
            DelayMode::Reverse
        } else {
            DelayMode::Normal
        }
    }
}

pub struct StereoDelay {
    sr: f32,
    l: DelayLine,
    r: DelayLine,
    /// samples written since the last reset (older content reads as silence)
    valid: usize,
    /// false until the first reset: lines that never ran glide from their start values as they
    /// always did, which keeps offline renders bit for bit the same
    was_reset: bool,
    time: Smooth,
    feedback: Smooth,
    pingpong: bool,
    filt: Filters2,
    mix: Smooth,
    duck: Duck,
    mode: DelayMode,
    /// 0 = normal .. 1 = reverse (crossfade when switching)
    rev_mix: Smooth,
    /// reverse playback: position in / length of the current segment, length of the previous
    rev_pos: f32,
    rev_len: f32,
    rev_prev: f32,
    rev_x: f32,
    rev_max: f32,
    throw: Throw,
}

impl StereoDelay {
    /// feedback during a throw (unless the set feedback is higher)
    const THROW_FEEDBACK: f32 = 0.65;

    pub fn new(sr: f32) -> Self {
        let max = (sr * 4.2) as usize;
        let mut time = Smooth::new(0.375 * sr);
        time.set_time(60.0, sr);
        let mut feedback = Smooth::new(0.3);
        feedback.set_time(30.0, sr);
        let mut mix = Smooth::new(0.0);
        mix.set_time(30.0, sr);
        let mut rev_mix = Smooth::new(0.0);
        rev_mix.set_time(12.0, sr);
        let l = DelayLine::new(max);
        // a reverse segment of length T reads up to 2T (+ crossfade) back
        let rev_max = ((l.capacity() as f32 - 8.0) * 0.5 - 0.016 * sr).max(64.0);
        let mut d = Self {
            sr,
            r: DelayLine::new(max),
            l,
            valid: 0,
            was_reset: false,
            time,
            feedback,
            pingpong: true,
            filt: Filters2::new(sr, 250.0, Some(6000.0)),
            mix,
            duck: Duck::new(15.0, sr),
            mode: DelayMode::Normal,
            rev_mix,
            rev_pos: 0.0,
            rev_len: 0.0,
            rev_prev: 0.0,
            rev_x: 0.0,
            rev_max,
            throw: Throw::new(sr),
        };
        d.start_reverse();
        d
    }

    /// Forgets the audio in the delay lines (constant time, nothing is cleared).
    pub fn reset(&mut self) {
        self.valid = 0;
        self.was_reset = true;
        self.filt.reset();
        self.filt.snap();
        self.throw.reset();
        self.start_reverse();
    }

    pub fn set_params(&mut self, time_s: f32, feedback: f32, mix: f32, pingpong: bool, hpf: f32, lpf: f32, duck: f32) {
        let max_s = self.l.capacity() as f32 / self.sr - 0.05;
        self.time.set_target(time_s.clamp(0.005, max_s) * self.sr);
        self.feedback.set_target(feedback.clamp(0.0, 0.95));
        self.mix.set_target(mix.clamp(0.0, 1.0));
        self.pingpong = pingpong;
        self.duck.set(duck);
        self.filt.set(hpf, lpf);
        if self.was_reset && self.valid == 0 {
            // just switched on, nothing in the lines: no need to glide
            self.time.snap(self.time.target());
            self.filt.snap();
            self.start_reverse();
        }
    }

    /// Normal or reverse echoes (switching crossfades over ~40 ms). Reverse segments are as
    /// long as the delay time (at most half the line, ~2.7 s).
    pub fn set_mode(&mut self, mode: DelayMode) {
        if mode == self.mode {
            return;
        }
        self.mode = mode;
        if mode == DelayMode::Reverse && self.rev_mix.value <= 0.0 {
            self.start_reverse();
        }
        self.rev_mix.set_target(if mode == DelayMode::Reverse { 1.0 } else { 0.0 });
    }

    pub fn mode(&self) -> DelayMode {
        self.mode
    }

    /// Auto-throw: when a phrase ends, the echoes un-duck and the feedback rises to ~65 % for
    /// `beats` (0.5..4 quarter notes at `tempo_bpm`), then everything returns. `amount` 0..1
    /// (0 = off).
    pub fn set_throw(&mut self, amount: f32, beats: f32, tempo_bpm: f32) {
        let beats = if beats.is_finite() { beats.clamp(0.5, 4.0) } else { 1.0 };
        self.throw.set(amount, beats_to_seconds(beats, tempo_bpm), self.sr);
    }

    fn start_reverse(&mut self) {
        self.rev_pos = 0.0;
        self.rev_prev = 0.0;
        self.rev_len = self.time.value.clamp(64.0, self.rev_max).round();
        self.rev_x = (0.015 * self.sr).min(0.25 * self.rev_len);
    }

    /// False once it is switched off and faded out (then it can be skipped).
    #[inline]
    pub fn is_active(&self) -> bool {
        self.mix.target() > 0.0 || self.mix.value > 0.0
    }

    /// Switched off, but still fading out.
    pub fn fades_out(&self) -> bool {
        self.is_active() && self.mix.target() <= 0.0
    }

    /// `presence` comes from the shared [`Ducker`]. Returns the wet signal only.
    #[inline]
    pub fn process(&mut self, x: f32, presence: f32) -> (f32, f32) {
        let t = self.time.next();
        let rev = self.rev_mix.next();
        let (mut rl, mut rr) = (0.0, 0.0);
        if rev < 1.0 {
            let tr = if self.pingpong { t } else { t * 1.011 };
            let g = 1.0 - rev;
            rl = read_lin(&self.l, t, self.valid) * g;
            rr = read_lin(&self.r, tr, self.valid) * g;
        }
        if rev > 0.0 {
            let (a, b) = self.reverse_read(t);
            rl += a * rev;
            rr += b * rev;
        }
        self.filt.tick();
        let [fl, fr] = self.filt.process([rl, rr]);
        let (g, l, r) = self.feed(x, [fl, fr], presence);
        self.l.write(l);
        self.r.write(r);
        self.valid = self.valid.saturating_add(1);
        (fl * g, fr * g)
    }

    /// A block; the wet signal goes to `l`, `r`.
    pub fn process_block(&mut self, x: &[f32], presence: &[f32], l: &mut [f32], r: &mut [f32]) {
        // a steady delay time without reverse echoes: straight copies (they are at least 5 ms old)
        let t = self.time.value;
        if !(self.time.is_still() && self.rev_mix.value == 0.0 && self.rev_mix.is_still() && t > x.len() as f32) {
            for (((&x, &p), l), r) in x.iter().zip(presence).zip(l).zip(r) {
                (*l, *r) = self.process(x, p);
            }
            return;
        }
        self.l.linear_block(t, 0, self.valid, l);
        self.r.linear_block(if self.pingpong { t } else { t * 1.011 }, 0, self.valid, r);
        self.filt.process_block(l, r);
        let (mut to_l, mut to_r) = ([0.0; BLOCK], [0.0; BLOCK]);
        for k in 0..x.len() {
            let (g, in_l, in_r) = self.feed(x[k], [l[k], r[k]], presence[k]);
            (to_l[k], to_r[k]) = (in_l, in_r);
            l[k] *= g;
            r[k] *= g;
        }
        self.l.write_block(&to_l[..x.len()]);
        self.r.write_block(&to_r[..x.len()]);
        self.valid = self.valid.saturating_add(x.len());
    }

    /// What follows the echoes `f` read for one sample: their gain, and what goes into the lines.
    #[inline]
    fn feed(&mut self, x: f32, [fl, fr]: [f32; 2], presence: f32) -> (f32, f32, f32) {
        let th = self.throw.next(presence);
        let fb = self.feedback.next();
        let fb = fb + (fb.max(Self::THROW_FEEDBACK) - fb) * th;
        let (l, r) = if self.pingpong { (x + fr * fb, fl * fb) } else { (x + fl * fb, x + fr * fb) };
        (self.mix.next() * self.duck.next(presence, th), soft_limit(l), soft_limit(r))
    }

    /// Reverse playback: each segment plays the input of the previous one backwards (read delay
    /// 0 .. 2T, so nothing is added to the latency); consecutive segments overlap by a short
    /// Hann crossfade.
    #[inline]
    fn reverse_read(&mut self, t: f32) -> (f32, f32) {
        let pos = self.rev_pos;
        let d = 2.0 * pos;
        let mut a = read_lin(&self.l, d, self.valid);
        let mut b = read_lin(&self.r, d, self.valid);
        if pos < self.rev_x {
            let s = (0.5 * PI * pos / self.rev_x).sin();
            let g = s * s;
            a *= g;
            b *= g;
            if self.rev_prev > 0.0 {
                let dp = 2.0 * (self.rev_prev + pos);
                a += read_lin(&self.l, dp, self.valid) * (1.0 - g);
                b += read_lin(&self.r, dp, self.valid) * (1.0 - g);
            }
        }
        self.rev_pos += 1.0;
        if self.rev_pos >= self.rev_len {
            self.rev_prev = self.rev_len;
            self.rev_pos = 0.0;
            self.rev_len = t.clamp(64.0, self.rev_max).round();
            self.rev_x = (0.015 * self.sr).min(0.25 * self.rev_len);
        }
        (a, b)
    }
}

// ---------------------------------------------------------------------------------------------
// Manual throw
// ---------------------------------------------------------------------------------------------

/// Delay throw by hand: only what is sung while the switch is on goes into its own delay, so
/// just those words echo. Takes over the delay's time, sound and mode; always clearly audible,
/// whatever the delay's mix is, and it works with the delay off too.
pub struct ThrowSend {
    delay: StereoDelay,
    on: bool,
    gate: f32,
    step: f32,
    /// samples until the tail has died away after the switch went off
    left: u32,
    tail: u32,
}

impl ThrowSend {
    const FEEDBACK: f32 = 0.55;
    const MIX: f32 = 0.55;

    pub fn new(sr: f32) -> Self {
        Self { delay: StereoDelay::new(sr), on: false, gate: 0.0, step: 1.0 / (0.008 * sr), left: 0, tail: 0 }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn set(&mut self, on: bool, time_s: f32, feedback: f32, mix: f32, pingpong: bool, hpf: f32, lpf: f32, mode: DelayMode) {
        if on && !self.on && self.left == 0 {
            self.delay.reset();
        }
        self.on = on;
        let fb = feedback.clamp(Self::FEEDBACK, 0.8);
        self.delay.set_params(time_s, fb, mix.max(Self::MIX), pingpong, hpf, lpf, 0.0);
        self.delay.set_mode(mode);
        // until the repeats are 60 dB down (ping-pong takes a round trip per repeat at most)
        let repeats = 6.91 / -fb.ln() + 2.0;
        self.tail = (time_s.clamp(0.005, 4.0) * repeats * self.delay.sr) as u32;
    }

    pub fn reset(&mut self) {
        self.delay.reset();
        self.gate = 0.0;
        self.left = 0;
    }

    #[inline]
    pub fn is_active(&self) -> bool {
        self.on || self.left > 0
    }

    /// The tail ends within the next `n` samples.
    pub fn fades_out(&self, n: usize) -> bool {
        self.is_active() && !self.on && (self.left as usize) < n
    }

    /// Returns the echoes only.
    #[inline]
    pub fn process(&mut self, x: f32) -> (f32, f32) {
        if self.on {
            self.gate = (self.gate + self.step).min(1.0);
            self.left = self.tail;
        } else {
            self.gate = (self.gate - self.step).max(0.0);
            self.left = self.left.saturating_sub(1);
        }
        self.delay.process(x * self.gate, 0.0)
    }
}

// ---------------------------------------------------------------------------------------------
// FDN reverb
// ---------------------------------------------------------------------------------------------

const N: usize = 8;
/// Control-rate period: decay / damping smoothing, loop gains (ramped in between). The reverb
/// works through one period at a time.
const CTL: usize = 32;
/// Its eight channels for one period.
type Channels = [[f32; CTL]; N];
const DIFF_MS: [f32; 4] = [7.0, 13.0, 23.0, 41.0];

/// Fast Walsh-Hadamard transform, normalised.
#[inline(always)]
fn hadamard8(v: [f32; N]) -> [f32; N] {
    let a = [v[0] + v[1], v[0] - v[1], v[2] + v[3], v[2] - v[3], v[4] + v[5], v[4] - v[5], v[6] + v[7], v[6] - v[7]];
    let b = [a[0] + a[2], a[1] + a[3], a[0] - a[2], a[1] - a[3], a[4] + a[6], a[5] + a[7], a[4] - a[6], a[5] - a[7]];
    let c = [b[0] + b[4], b[1] + b[5], b[2] + b[6], b[3] + b[7], b[0] - b[4], b[1] - b[5], b[2] - b[6], b[3] - b[7]];
    let s = 1.0 / (N as f32).sqrt();
    c.map(|x| x * s)
}

#[inline(always)]
fn householder8(v: [f32; N]) -> [f32; N] {
    let sum = v.iter().sum::<f32>() * (2.0 / N as f32);
    v.map(|x| x - sum)
}

/// One sample of all channels.
#[inline(always)]
fn frame(v: &Channels, k: usize) -> [f32; N] {
    std::array::from_fn(|i| v[i][k])
}

#[inline(always)]
fn set_frame(v: &mut Channels, k: usize, x: [f32; N]) {
    v.iter_mut().zip(x).for_each(|(v, x)| v[k] = x);
}

/// Eight [`Lfo`]s side by side.
struct Lfos {
    c: [f32; N],
    s: [f32; N],
    rc: [f32; N],
    rs: [f32; N],
}

impl Lfos {
    fn new(l: [Lfo; N]) -> Self {
        Self { c: l.map(|l| l.c), s: l.map(|l| l.s), rc: l.map(|l| l.rc), rs: l.map(|l| l.rs) }
    }

    /// `Lfo::next` of each.
    #[inline(always)]
    fn next(&mut self) -> [f32; N] {
        for i in 0..N {
            let c = self.c[i] * self.rc[i] - self.s[i] * self.rs[i];
            let s = self.c[i] * self.rs[i] + self.s[i] * self.rc[i];
            let k = 1.5 - 0.5 * (c * c + s * s);
            self.c[i] = c * k;
            self.s[i] = s * k;
        }
        self.s
    }
}

/// Moves `cur` toward `tgt` (one-pole, at most `rate * base` per call, finishing linearly);
/// returns whether anything still moves.
#[inline]
fn glide8(cur: &mut [f32; N], tgt: &[f32; N], base: &[f32; N], k: f32, rate: f32, min: f32) -> bool {
    let mut moving = false;
    for i in 0..N {
        let diff = tgt[i] - cur[i];
        let lim = rate * base[i];
        let s = (diff * k).clamp(-lim, lim);
        let s = if s.abs() < min { diff.clamp(-min, min) } else { s };
        let v = cur[i] + s;
        cur[i] = if (tgt[i] - v).abs() < 1e-3 { tgt[i] } else { v };
        moving |= cur[i] != tgt[i];
    }
    moving
}

/// One-pole low-pass coefficient whose gain is `m` (< 1) at the frequency with cosine `cos_w`.
#[inline]
fn damp_coeff(m: f32, cos_w: f32) -> f32 {
    let m2 = (m * m).min(0.99999);
    let b = (1.0 - m2 * cos_w) / (1.0 - m2);
    1.0 / (b + (b * b - 1.0).max(0.0).sqrt())
}

struct Diffuser {
    lines: Vec<DelayLine>,
    /// delays at scale 1 (samples)
    base: [f32; N],
    /// current delays (fractional while the size glides)
    cur: [f32; N],
    /// whole-sample targets
    tgt: [f32; N],
    int: [usize; N],
    flip: [bool; N],
}

impl Diffuser {
    /// A block through the delays, then shuffle + polarity flips, then mix. `gliding`: fractional
    /// taps while the size changes (one sample at a time).
    fn process(&mut self, v: &mut Channels, w: &mut Channels, n: usize, gliding: bool, valid: usize) {
        for (line, v) in self.lines.iter_mut().zip(v.iter()) {
            line.write_block(&v[..n]);
        }
        for (i, w) in w.iter_mut().enumerate() {
            let from = (i + 3) % N;
            let (line, w) = (&self.lines[from], &mut w[..n]);
            if gliding {
                w.fill(read_lin(line, self.cur[from], valid));
            } else {
                line.read_block(self.int[from], valid, w);
            }
            if self.flip[i] {
                w.iter_mut().for_each(|x| *x = -*x);
            }
        }
        for k in 0..n.min(CTL) {
            set_frame(v, k, hadamard8(frame(w, k)));
        }
    }
}

pub struct Reverb {
    sr: f32,
    /// samples written since the last reset (older content reads as silence)
    valid: usize,
    pre: DelayLine,
    pre_samples: Smooth,
    diff: Vec<Diffuser>,
    fb_lines: Vec<DelayLine>,
    fb_base: [f32; N],
    fb_len: [f32; N],
    fb_tgt: [f32; N],
    /// size change in progress: delays move toward their targets
    gliding: bool,
    glide_k: f32,
    glide_rate: f32,
    glide_min: f32,
    gain: [f32; N],
    gain_t: [f32; N],
    gain_d: [f32; N],
    damp: [f32; N],
    damp_t: [f32; N],
    damp_d: [f32; N],
    damp_state: [f32; N],
    /// level into the loop (decay-normalised), ramped
    late: f32,
    late_t: f32,
    late_d: f32,
    late_gain: f32,
    er_gain: f32,
    /// gains, damping or the loop level are being ramped
    ramp: bool,
    lfo: Lfos,
    hp: Filters2,
    size: f32,
    decay: f32,
    decay_cur: f32,
    damp_hz: f32,
    damp_cur: f32,
    ctl_k: f32,
    ctl: usize,
    mix: Smooth,
    width: Smooth,
    duck: Duck,
    throw: Throw,
    th: f32,
    /// work space: diffusion channels, loop outputs, loop delays
    v: Channels,
    fb: Channels,
    d: Channels,
}

impl Reverb {
    const MAX_SCALE: f32 = 1.6;
    /// feedback delays at scale 1, exponentially spaced
    const FB_MS_MIN: f32 = 32.0;
    const FB_MS_MAX: f32 = 82.0;
    /// early reflections (the diffused burst) and level into the loop: the reflections lead
    /// smoothly into the tail, and the steady level for a vocal stays within ~0.5 dB of the
    /// previous (gap-onset) design at default settings
    const ER_GAIN: f32 = 0.35;
    const LATE_GAIN: f32 = 0.38;
    /// the level into the loop scales with (T_REF / decay)^NORM_EXP so longer decays don't get
    /// much louder
    const T_REF: f32 = 1.8;
    const NORM_EXP: f32 = 0.35;
    /// the decay time at the damping frequency is this share of the set decay
    const DAMP_RT: f32 = 0.6;
    /// a full throw makes the tail this much longer (x (1 + 1.5))
    const THROW_DECAY: f32 = 1.5;

    pub fn new(sr: f32) -> Self {
        let mut rng = Rng::new(0xC0FF_EE11);
        let mut diff = Vec::with_capacity(DIFF_MS.len());
        for (k, ms) in DIFF_MS.iter().enumerate() {
            let range = ms * 0.001 * sr;
            let max = (range * Self::MAX_SCALE) as usize + 4;
            let mut flip = [false; N];
            let mut base = [1.0; N];
            for i in 0..N {
                flip[i] = (i + k) % 3 == 0;
                // spread the channels across the range with some jitter
                base[i] = range * (i as f32 + rng.next_f32()) / N as f32;
            }
            diff.push(Diffuser {
                lines: (0..N).map(|_| DelayLine::new(max)).collect(),
                base,
                cur: [1.0; N],
                tgt: [1.0; N],
                int: [1; N],
                flip,
            });
        }
        let mut fb_base = [0.0; N];
        for (i, b) in fb_base.iter_mut().enumerate() {
            let ms = Self::FB_MS_MIN * (Self::FB_MS_MAX / Self::FB_MS_MIN).powf(i as f32 / (N - 1) as f32);
            *b = ms * 0.001 * sr;
        }
        // longest line + modulation depth
        let fb_max = ((Self::FB_MS_MAX * Self::MAX_SCALE + 2.0) * 0.001 * sr) as usize + 8;
        let mut mix = Smooth::new(0.0);
        mix.set_time(30.0, sr);
        let mut width = Smooth::new(1.0);
        width.set_time(30.0, sr);
        let mut pre_samples = Smooth::new(0.02 * sr);
        pre_samples.set_time(50.0, sr);
        let mut lrng = Rng::new(0x5eed_1234);
        let lfo = std::array::from_fn(|i| Lfo::new(0.35 + 0.05 * i as f32, (lrng.next_f32() + i as f32 * 0.1).fract(), sr));
        let mut r = Self {
            sr,
            valid: 0,
            pre: DelayLine::new((0.25 * sr) as usize + 8),
            pre_samples,
            diff,
            fb_lines: (0..N).map(|_| DelayLine::new(fb_max)).collect(),
            fb_base,
            fb_len: fb_base,
            fb_tgt: fb_base,
            gliding: false,
            glide_k: 1.0 - tc_coeff(60.0, sr),
            // the longest line moves at most 0.12 samples per sample (about ±2 semitones of
            // Doppler on the tail while the size changes)
            glide_rate: 0.12 / (Self::FB_MS_MAX * 0.001 * sr),
            glide_min: 0.002,
            gain: [0.0; N],
            gain_t: [0.0; N],
            gain_d: [0.0; N],
            damp: [0.0; N],
            damp_t: [0.0; N],
            damp_d: [0.0; N],
            damp_state: [0.0; N],
            late: 0.0,
            late_t: 0.0,
            late_d: 0.0,
            late_gain: Self::LATE_GAIN,
            er_gain: Self::ER_GAIN,
            ramp: false,
            lfo: Lfos::new(lfo),
            hp: Filters2::new(sr, 250.0, None),
            size: -1.0,
            decay: -1.0,
            decay_cur: 1.8,
            damp_hz: 7000f32.log2(),
            damp_cur: 7000f32.log2(),
            ctl_k: tc_coeff(60.0, sr / CTL as f32),
            ctl: 0,
            mix,
            width,
            duck: Duck::new(20.0, sr),
            throw: Throw::new(sr),
            th: 0.0,
            v: [[0.0; CTL]; N],
            fb: [[0.0; CTL]; N],
            d: [[0.0; CTL]; N],
        };
        r.set_params(0.5, 1.8, 20.0, 7000.0, 250.0, 0.0, 1.0, 0.0);
        r.snap();
        r
    }

    fn scale_for(size: f32) -> f32 {
        0.35 + 1.25 * size.clamp(0.0, 1.0)
    }

    fn late_target(&self, decay: f32) -> f32 {
        self.late_gain * (Self::T_REF / decay.max(0.2)).powf(Self::NORM_EXP)
    }

    /// Jumps to all targets at once (only when there is no tail to disturb).
    fn snap(&mut self) {
        for d in self.diff.iter_mut() {
            d.cur = d.tgt;
            for i in 0..N {
                d.int[i] = d.tgt[i] as usize;
            }
        }
        self.fb_len = self.fb_tgt;
        self.gliding = false;
        self.decay_cur = self.decay;
        self.damp_cur = self.damp_hz;
        self.th = 0.0;
        self.compute_targets();
        self.gain = self.gain_t;
        self.damp = self.damp_t;
        self.late = self.late_t;
        self.gain_d = [0.0; N];
        self.damp_d = [0.0; N];
        self.late_d = 0.0;
        self.ramp = false;
        self.pre_samples.snap(self.pre_samples.target());
        self.hp.snap();
    }

    /// Loop gains and damping for the current line lengths, decay and damping frequency.
    fn compute_targets(&mut self) {
        let t = self.decay_cur.max(0.05);
        let cos_w = (TAU * self.damp_cur.exp2() / self.sr).cos();
        // gain per pass: -60 dB per decay time; at the damping frequency the extra loss makes
        // the decay DAMP_RT times as long (the same at any size and decay)
        let k = -3.0 * LN_10 / (self.sr * t);
        let kd = k * (1.0 / Self::DAMP_RT - 1.0);
        for i in 0..N {
            self.gain_t[i] = (k * self.fb_len[i]).exp();
            self.damp_t[i] = damp_coeff((kd * self.fb_len[i]).exp(), cos_w);
        }
    }

    /// Control-rate update: smooths decay (lengthened during a throw) and damping, recomputes the
    /// loop gains if anything moved and ramps all of them over the next CTL samples.
    fn control(&mut self) {
        let goal = self.decay * (1.0 + Self::THROW_DECAY * self.th);
        let mut t = goal + (self.decay_cur - goal) * self.ctl_k;
        if (t - goal).abs() < 1e-4 * goal {
            t = goal;
        }
        let mut dmp = self.damp_hz + (self.damp_cur - self.damp_hz) * self.ctl_k;
        if (dmp - self.damp_hz).abs() < 1e-3 {
            dmp = self.damp_hz;
        }
        let changed = self.gliding || t != self.decay_cur || dmp != self.damp_cur;
        self.decay_cur = t;
        self.damp_cur = dmp;
        if changed {
            self.compute_targets();
        }
        let inv = 1.0 / CTL as f32;
        // ramp toward the targets; a leftover rounding residue is simply snapped
        let step = |cur: &mut f32, tgt: f32| -> f32 {
            if (tgt - *cur).abs() < 1e-7 {
                *cur = tgt;
                0.0
            } else {
                (tgt - *cur) * inv
            }
        };
        let mut ramp = false;
        for i in 0..N {
            self.gain_d[i] = step(&mut self.gain[i], self.gain_t[i]);
            self.damp_d[i] = step(&mut self.damp[i], self.damp_t[i]);
            ramp |= self.gain_d[i] != 0.0 || self.damp_d[i] != 0.0;
        }
        self.late_d = step(&mut self.late, self.late_t);
        self.ramp = ramp || self.late_d != 0.0;
    }

    /// One step of the size glide (only while it runs).
    fn glide(&mut self) {
        let (k, rate, min) = (self.glide_k, self.glide_rate, self.glide_min);
        let mut moving = glide8(&mut self.fb_len, &self.fb_tgt, &self.fb_base, k, rate, min);
        for d in self.diff.iter_mut() {
            moving |= glide8(&mut d.cur, &d.tgt, &d.base, k, rate, min);
        }
        if !moving {
            self.gliding = false;
            for d in self.diff.iter_mut() {
                for i in 0..N {
                    d.int[i] = d.tgt[i] as usize;
                }
            }
        }
    }

    /// Forgets the tail (constant time, nothing is cleared).
    pub fn reset(&mut self) {
        self.valid = 0;
        self.damp_state = [0.0; N];
        self.hp.reset();
        self.throw.reset();
        self.th = 0.0;
        // nothing left to glide
        if self.gliding {
            self.snap();
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn set_params(&mut self, size: f32, decay_s: f32, predelay_ms: f32, damp_hz: f32, hpf_hz: f32, mix: f32, width: f32, duck: f32) {
        let mut changed = false;
        let size = size.clamp(0.0, 1.0);
        if size != self.size {
            // never clear: the delays glide to the new size and the tail goes on
            self.size = size;
            let scale = Self::scale_for(size);
            for d in self.diff.iter_mut() {
                for i in 0..N {
                    d.tgt[i] = (d.base[i] * scale).round().max(1.0);
                }
            }
            for i in 0..N {
                self.fb_tgt[i] = self.fb_base[i] * scale;
            }
            self.gliding = true;
            changed = true;
        }
        let decay = decay_s.clamp(0.1, 30.0);
        if decay != self.decay {
            self.decay = decay;
            self.late_t = self.late_target(decay);
            changed = true;
        }
        self.pre_samples.set_target(predelay_ms.clamp(0.0, 240.0) * 0.001 * self.sr);
        let dmp = damp_hz.clamp(500.0, self.sr * 0.45).log2();
        if dmp != self.damp_hz {
            self.damp_hz = dmp;
            changed = true;
        }
        self.hp.set(hpf_hz, 20000.0);
        self.mix.set_target(mix.clamp(0.0, 1.0));
        self.width.set_target(width.clamp(0.0, 1.0));
        self.duck.set(duck);
        if self.valid == 0 {
            // nothing in the lines yet (start-up, idle): no need to glide
            if changed {
                self.snap();
            } else {
                self.pre_samples.snap(self.pre_samples.target());
                self.hp.snap();
            }
        }
    }

    /// Auto-throw: when a phrase ends, the reverb un-ducks and its tail gets up to 2.5x longer
    /// for `beats` (0.5..4 quarter notes at `tempo_bpm`). `amount` 0..1 (0 = off).
    pub fn set_throw(&mut self, amount: f32, beats: f32, tempo_bpm: f32) {
        let beats = if beats.is_finite() { beats.clamp(0.5, 4.0) } else { 1.0 };
        self.throw.set(amount, beats_to_seconds(beats, tempo_bpm), self.sr);
    }

    /// False once it is switched off and faded out (then it can be skipped).
    #[inline]
    pub fn is_active(&self) -> bool {
        self.mix.target() > 0.0 || self.mix.value > 0.0
    }

    /// Switched off, but still fading out.
    pub fn fades_out(&self) -> bool {
        self.is_active() && self.mix.target() <= 0.0
    }

    /// One sample; returns the wet signal only.
    pub fn process(&mut self, x: f32, presence: f32) -> (f32, f32) {
        let (mut l, mut r) = ([0.0], [0.0]);
        self.process_block(&[x], &[presence], &mut l, &mut r);
        (l[0], r[0])
    }

    /// A block; the wet signal is added to `l`, `r`.
    pub fn process_block(&mut self, x: &[f32], presence: &[f32], l: &mut [f32], r: &mut [f32]) {
        let mut at = 0;
        while at < x.len() {
            let mut th = [0.0; CTL];
            th[0] = self.throw.next(presence[at]);
            self.th = th[0];
            if self.ctl == 0 {
                self.control();
            }
            // up to the next control step; one by one while the size glides
            let n = if self.gliding { 1 } else { (CTL - self.ctl).min(x.len() - at) };
            self.ctl = (self.ctl + n) % CTL;
            let k = at..at + n;
            for (th, &p) in th[1..n].iter_mut().zip(&presence[at + 1..]) {
                *th = self.throw.next(p);
            }
            self.th = th[n - 1];
            self.period(&x[k.clone()], &presence[k.clone()], &th[..n], &mut l[k.clone()], &mut r[k]);
            at += n;
        }
    }

    /// At most one control period (one sample while the size glides).
    fn period(&mut self, x: &[f32], presence: &[f32], th: &[f32], l: &mut [f32], r: &mut [f32]) {
        let n = x.len().min(CTL);
        if self.gliding {
            self.glide();
        }
        // lines written before they are read see this block's samples too
        let valid = self.valid;
        let fresh = valid + n;

        self.pre.write_block(x);
        let mut p = [0.0; CTL];
        let p = &mut p[..n];
        if self.pre_samples.is_still() {
            self.pre.linear_block(self.pre_samples.value, n as isize - 1, fresh, p);
        } else {
            for (k, p) in p.iter_mut().enumerate() {
                let (d, back) = (self.pre_samples.next().max(0.0), n - 1 - k);
                let i = d as usize;
                let a = tap(&self.pre, i + back, fresh);
                *p = a + (tap(&self.pre, i + 1 + back, fresh) - a) * (d - i as f32);
            }
        }

        let (v, fb) = (&mut self.v, &mut self.fb);
        for (i, v) in v.iter_mut().enumerate() {
            let sign = if i % 2 == 0 { 1.0 } else { -1.0 };
            v.iter_mut().zip(p.iter()).for_each(|(v, p)| *v = p * sign);
        }
        for d in self.diff.iter_mut() {
            d.process(v, fb, n, self.gliding, fresh);
        }

        // feedback loop
        let depth = 0.0006 * self.sr; // +-0.6 ms
        for k in 0..n {
            let m = self.lfo.next();
            for i in 0..N {
                self.d[i][k] = self.fb_len[i] + m[i] * depth;
            }
        }
        for ((line, d), fb) in self.fb_lines.iter().zip(&self.d).zip(fb.iter_mut()) {
            line.cubic_block(&d[..n], 0, valid, &mut fb[..n]);
        }
        let (mut wl, mut wr) = ([0.0; CTL], [0.0; CTL]);
        for k in 0..n {
            let out = frame(fb, k);
            // early reflections: the diffused burst itself, so the reverb answers right away
            // instead of only after the shortest loop delay. One output of the last Hadamard mix
            // per side carries all eight delayed channels (a sum of the even/odd outputs would
            // only see two)
            wl[k] = 0.5 * (0.0 + out[0] + out[2] + out[4] + out[6]) + self.er_gain * v[0][k];
            wr[k] = 0.5 * (0.0 + out[1] + out[3] + out[5] + out[7]) + self.er_gain * v[1][k];
            set_frame(fb, k, householder8(out));
        }
        for k in 0..n {
            if self.ramp {
                self.late += self.late_d;
                for i in 0..N {
                    self.gain[i] += self.gain_d[i];
                    self.damp[i] += self.damp_d[i];
                }
            }
            for i in 0..N {
                let y = fb[i][k] * self.gain[i];
                self.damp_state[i] = y + (self.damp_state[i] - y) * self.damp[i];
                fb[i][k] = v[i][k] * self.late + self.damp_state[i];
            }
        }
        for (line, fb) in self.fb_lines.iter_mut().zip(fb.iter_mut()) {
            fb[..n].iter_mut().for_each(|x| *x = sanitize(*x));
            line.write_block(&fb[..n]);
        }
        self.valid = self.valid.saturating_add(n);

        self.hp.process_block(&mut wl[..n], &mut wr[..n]);
        let mut width = [0.0; CTL];
        self.width.fill(&mut width[..n]);
        for k in 0..n {
            let g = self.mix.next() * self.duck.next(presence[k], th[k]);
            let m = 0.5 * (wl[k] + wr[k]);
            let s = 0.5 * (wl[k] - wr[k]) * width[k];
            l[k] += (m + s) * g;
            r[k] += (m - s) * g;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The delay times used to glide from their last value after switching on, so what was sung
    /// first came back at the wrong time and pitch.
    #[test]
    fn delays_start_at_the_set_time() {
        let sr = 48000.0f32;
        let peak = |y: &[f32]| y.iter().enumerate().max_by(|a, b| a.1.abs().total_cmp(&b.1.abs())).unwrap().0 as f32 / sr * 1000.0;
        let impulse = |i: usize| if i == 0 { 1.0 } else { 0.0 };
        // delay: ran with 1 s, switched off (the chain resets it then) and on again with 120 ms
        let mut d = StereoDelay::new(sr);
        d.set_params(1.0, 0.0, 1.0, false, 20.0, 20000.0, 0.0);
        for _ in 0..48000 {
            d.process(0.0, 0.0);
        }
        d.reset();
        d.set_params(0.12, 0.0, 1.0, false, 20.0, 20000.0, 0.0);
        let y: Vec<f32> = (0..24000).map(|i| d.process(impulse(i), 0.0).0).collect();
        assert!((peak(&y) - 120.0).abs() < 0.2, "echo after {} ms", peak(&y));
        // the throw switch, first used on a short delay time
        let mut t = ThrowSend::new(sr);
        t.set(false, 0.12, 0.0, 1.0, false, 20.0, 20000.0, DelayMode::Normal);
        t.set(true, 0.12, 0.0, 1.0, false, 20.0, 20000.0, DelayMode::Normal);
        t.gate = 1.0;
        let y: Vec<f32> = (0..9000).map(|i| t.process(impulse(i)).0).collect();
        assert!((peak(&y) - 120.0).abs() < 0.2, "throw after {} ms", peak(&y));
        // doubler
        let mut d = Doubler::new(sr);
        d.reset();
        d.set_params(1.0, 1.0, 40.0, 0.0);
        let y: Vec<f32> = (0..9600).map(|i| d.process(impulse(i))).enumerate().map(|(i, o)| if i == 0 { 0.0 } else { o.0 }).collect();
        assert!((peak(&y) - 40.0).abs() < 3.0, "double after {} ms", peak(&y));
    }

    #[test]
    fn hadamard_is_orthonormal() {
        let v = hadamard8([1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        let e: f32 = v.iter().map(|x| x * x).sum();
        assert!((e - 1.0).abs() < 1e-5);
        let h = [1.0, 2.0, -1.0, 0.5, 0.0, 3.0, -2.0, 1.0];
        let e0: f32 = h.iter().map(|x| x * x).sum();
        let h = householder8(h);
        let e1: f32 = h.iter().map(|x| x * x).sum();
        assert!((e0 - e1).abs() < 1e-4);
    }

    #[test]
    fn reverb_decays_and_is_stable() {
        let sr = 48000.0;
        let mut r = Reverb::new(sr);
        r.set_params(0.6, 2.0, 10.0, 8000.0, 100.0, 1.0, 1.0, 0.0);
        // let the size change and smoothers settle
        for _ in 0..(sr as usize / 5) {
            r.process(0.0, 0.0);
        }
        // impulse
        let mut energy_early = 0.0f32;
        let mut energy_late = 0.0f32;
        for i in 0..(sr as usize * 6) {
            let x = if i == 0 { 1.0 } else { 0.0 };
            let (l, rr) = r.process(x, 0.0);
            assert!(l.is_finite() && rr.is_finite());
            let e = l * l + rr * rr;
            if i < sr as usize / 2 {
                energy_early += e;
            } else if i > sr as usize * 4 {
                energy_late += e;
            }
        }
        assert!(energy_early > 1e-4, "no reverb output");
        // after 4 s with RT60 2 s energy should have dropped by > 60 dB-ish (ratio < 1e-4)
        assert!(energy_late < energy_early * 1e-4, "early {energy_early} late {energy_late}");
    }

    #[test]
    fn delay_echo_arrives_on_time() {
        let sr = 48000.0;
        let mut d = StereoDelay::new(sr);
        d.set_params(0.25, 0.0, 1.0, false, 20.0, 20000.0, 0.0);
        // let the smoothers settle
        for _ in 0..48000 {
            d.process(0.0, 0.0);
        }
        let mut first = None;
        for i in 0..24000 {
            let x = if i == 0 { 1.0 } else { 0.0 };
            let (l, _) = d.process(x, 0.0);
            if first.is_none() && l.abs() > 0.1 {
                first = Some(i);
            }
        }
        let t = first.expect("no echo") as f32 / sr;
        assert!((t - 0.25).abs() < 0.002, "echo at {t}");
    }

    #[test]
    fn doubler_widens() {
        let sr = 48000.0;
        let mut d = Doubler::new(sr);
        d.set_params(1.0, 1.0, 16.0, 8.0);
        let mut diff = 0.0f32;
        for i in 0..48000 {
            let x = (2.0 * PI * 330.0 * i as f32 / sr).sin() * 0.3;
            let (l, r) = d.process(x);
            if i > 24000 {
                diff += (l - r).abs();
            }
        }
        assert!(diff > 100.0, "no stereo difference: {diff}");
    }

    use crate::dsp::pitch::tests::{measure, voice_like};

    fn max_step(x: &[f32]) -> f32 {
        x.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max)
    }

    fn cents(f: f32, reference: f32) -> f32 {
        1200.0 * (f / reference).log2()
    }

    /// `count` x (`on` seconds of a voice-like 200 Hz tone at `gain`, then `off` seconds of silence)
    fn phrases(sr: f32, gain: f32, on: f32, off: f32, count: usize) -> Vec<f32> {
        let tone = voice_like(sr, 200.0, (on * sr) as usize);
        let mut x = Vec::new();
        for _ in 0..count {
            x.extend(tone.iter().map(|v| v * gain));
            x.extend(std::iter::repeat_n(0.0, (off * sr) as usize));
        }
        x
    }

    /// white noise -> 1-pole low-pass 2.5 kHz -> 1-pole high-pass 150 Hz (a vocal-like spectrum)
    fn vocal_noise(n: usize, sr: f32) -> Vec<f32> {
        let mut rng = Rng::new(11);
        let (cl, ch) = ((-TAU * 2500.0 / sr).exp(), (-TAU * 150.0 / sr).exp());
        let (mut lp, mut lp2) = (0.0f32, 0.0f32);
        (0..n)
            .map(|_| {
                let w = rng.next_f32() - 0.5;
                lp = w + (lp - w) * cl;
                lp2 = lp + (lp2 - lp) * ch;
                3.0 * (lp - lp2)
            })
            .collect()
    }

    /// Share of the energy at the harmonics of `f0` (`x` must span whole periods of `f0`).
    fn harmonic_share(x: &[f32], sr: f32, f0: f32) -> f32 {
        let total: f64 = x.iter().map(|v| (*v as f64).powi(2)).sum();
        let mut harm = 0.0f64;
        let mut h = 1.0f64;
        while f0 as f64 * h < sr as f64 * 0.5 - 1.0 {
            let w = std::f64::consts::TAU * f0 as f64 * h / sr as f64;
            let (mut re, mut im) = (0.0f64, 0.0f64);
            for (i, &v) in x.iter().enumerate() {
                let (s, c) = (w * i as f64).sin_cos();
                re += v as f64 * c;
                im += v as f64 * s;
            }
            harm += 2.0 * (re * re + im * im) / x.len() as f64;
            h += 1.0;
        }
        (harm / total) as f32
    }

    // --------------------------------------------------------------------------- doubler

    #[test]
    fn doubler_voices_are_statically_detuned() {
        // one voice sharp and one flat by about the detune, not a wobble around the original
        let sr = 48000.0;
        let mut d = Doubler::new(sr);
        d.set_params(1.0, 1.0, 16.0, 10.0);
        let x = voice_like(sr, 220.0, 96000);
        let (mut v1, mut v2) = (Vec::new(), Vec::new());
        for (i, &s) in x.iter().enumerate() {
            let (l, r) = d.process(s);
            if i > 9600 {
                // width 1: the left side carries only voice 1, the right side only voice 2
                v1.push(l - s);
                v2.push(r - s);
            }
        }
        let (up, down) = (cents(measure(sr, &v1), 220.0), cents(measure(sr, &v2), 220.0));
        assert!(up > 5.0 && up < 16.0, "voice 1 at {up} cents");
        assert!(down < -5.0 && down > -16.0, "voice 2 at {down} cents");
    }

    #[test]
    fn doubler_parameter_jumps_do_not_click() {
        let sr = 48000.0;
        let mut d = Doubler::new(sr);
        d.set_params(1.0, 1.0, 16.0, 0.0);
        let mut out = Vec::new();
        for i in 0..48000 {
            if i == 24000 {
                // detune, width and delay jump at once
                d.set_params(1.0, 0.0, 30.0, 30.0);
            }
            let (l, _) = d.process(0.3 * (TAU * 330.0 * i as f32 / sr).sin());
            if i > 12000 {
                out.push(l);
            }
        }
        // the dry sine plus its doubles never steps much faster than the dry sine alone
        let dry = 0.3 * TAU * 330.0 / sr;
        let m = max_step(&out);
        assert!(m < 2.2 * dry, "step {m}, dry sine steps up to {dry}");
    }

    // --------------------------------------------------------------------------- ducker

    #[test]
    fn ducker_follows_the_vocal_level_not_absolute_dbfs() {
        let sr = 48000.0;
        // vocals around -40 and -12 dBFS RMS both duck fully while singing ...
        for gain in [0.06f32, 1.5] {
            let x = phrases(sr, gain, 1.5, 0.6, 4);
            let mut d = Ducker::new(sr);
            let p: Vec<f32> = x.iter().map(|&v| d.process(v)).collect();
            let start = (3.0 * 2.1 * sr) as usize;
            let end = start + (1.5 * sr) as usize;
            let on = &p[start + 4800..end];
            let mean = on.iter().sum::<f32>() / on.len() as f32;
            assert!(mean > 0.95, "gain {gain}: presence while singing {mean}");
            // ... hold over short gaps and let go within 300 ms after a phrase (was ~0.9 s)
            assert!(p[end + (0.05 * sr) as usize] > 0.9, "gain {gain}: no hold");
            assert!(p[end + (0.3 * sr) as usize] == 0.0, "gain {gain}: still ducked 300 ms after the phrase");
        }
    }

    // --------------------------------------------------------------------------- delay

    #[test]
    fn delay_first_echo_is_clean_at_hot_levels() {
        let sr = 48000.0;
        let mut d = StereoDelay::new(sr);
        d.set_params(0.1, 0.0, 1.0, false, 20.0, 20000.0, 0.0);
        for _ in 0..48000 {
            d.process(0.0, 0.0);
        }
        // a full-scale sine keeps its level in the echo (tanh(1) squashed it to 0.76)
        let mut peak = 0.0f32;
        for i in 0..24000 {
            let (l, _) = d.process((TAU * 220.0 * i as f32 / sr).sin(), 0.0);
            if i > 9600 {
                peak = peak.max(l.abs());
            }
        }
        assert!(peak > 0.9, "echo peak {peak}");
    }

    #[test]
    fn delay_feedback_jump_does_not_click() {
        let sr = 48000.0;
        let mut d = StereoDelay::new(sr);
        d.set_params(0.1, 0.0, 1.0, false, 20.0, 20000.0, 0.0);
        let mut out = Vec::new();
        for i in 0..96000 {
            // at a peak of the echo, so an instant jump would step by ~0.9 x its level
            if i == 48054 {
                d.set_params(0.1, 0.9, 1.0, false, 20.0, 20000.0, 0.0);
            }
            let (l, _) = d.process(0.05 * (TAU * 220.0 * i as f32 / sr).sin(), 0.0);
            if i > 24000 {
                out.push(l);
            }
        }
        let peak = out.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        let rel = max_step(&out) / peak;
        assert!(rel < 1.5 * TAU * 220.0 / sr, "relative step {rel}");
    }

    #[test]
    fn filter_corners_glide() {
        let sr = 48000.0;
        let mut f = Filters2::new(sr, 100.0, Some(8000.0));
        f.set(2000.0, 2000.0);
        let (mut hp, mut lp) = (f.hp_cur, f.lp_cur);
        for _ in 0..(0.3 * sr) as usize {
            f.tick();
            assert!((f.hp_cur - hp).abs() < 0.1 && (f.lp_cur - lp).abs() < 0.1, "corner jumped");
            hp = f.hp_cur;
            lp = f.lp_cur;
        }
        assert!(f.hp_cur == f.hp_tgt && f.lp_cur == f.lp_tgt && !f.moving);
    }

    #[test]
    fn reverse_delay_plays_segments_backwards() {
        let sr = 48000.0;
        let mut d = StereoDelay::new(sr);
        d.set_params(0.25, 0.0, 1.0, false, 20.0, 20000.0, 0.0);
        d.set_mode(DelayMode::Reverse);
        for _ in 0..48000 {
            d.process(0.0, 0.0);
        }
        // a strong and (200 samples later) a weak click in the middle of the next segment ...
        let seg = d.rev_len as usize;
        let at = seg - d.rev_pos as usize + seg / 2;
        let mut out = Vec::new();
        for i in 0..4 * seg {
            let x = if i == at { 1.0 } else if i == at + 200 { 0.5 } else { 0.0 };
            out.push(d.process(x, 0.0).0);
        }
        // ... come back in the segment after it, weak one first, and only there
        let peak = out.iter().enumerate().fold((0, 0.0f32), |m, (i, v)| if v.abs() > m.1 { (i, v.abs()) } else { m });
        // (the 20 kHz low-pass alone takes a one-sample click down to ~0.69)
        assert!(peak.1 > 0.5, "peak {}", peak.1);
        // segment k + 1 at position p reads 2p back: the click at seg/2 comes back at seg - seg/2 - 1
        let want = at + seg - 1;
        assert!(peak.0.abs_diff(want) <= 2, "strong click came back at {} instead of {want}", peak.0);
        let weak = out[peak.0 - 200].abs();
        assert!(weak > 0.4 * peak.1 && weak < 0.6 * peak.1, "weak click {weak}");
        assert!(out[peak.0 + 200].abs() < 0.05 * peak.1, "click order not reversed");
        let rest: f32 = out.iter().enumerate().filter(|(i, _)| i.abs_diff(peak.0) > 260).map(|(_, v)| v * v).sum();
        assert!(rest < 0.02, "echo outside the reversed segment ({rest})");
    }

    #[test]
    fn reverse_delay_has_no_clicks() {
        let sr = 48000.0;
        let mut d = StereoDelay::new(sr);
        d.set_params(0.2, 0.0, 1.0, false, 20.0, 20000.0, 0.0);
        d.set_mode(DelayMode::Reverse);
        let mut out = Vec::new();
        for i in 0..3 * 48000 {
            let (l, _) = d.process(0.5 * (TAU * 440.0 * i as f32 / sr).sin(), 0.0);
            if i > 48000 {
                out.push(l);
            }
        }
        // the segment boundaries are crossfaded: nothing steps faster than the sine itself
        let m = max_step(&out);
        assert!(m < 1.5 * 0.5 * TAU * 440.0 / sr, "step {m}");
        // feedback, filters and ping-pong keep working in reverse
        d.set_params(0.2, 0.7, 1.0, true, 200.0, 6000.0, 0.0);
        let mut e = 0.0f32;
        for i in 0..3 * 48000 {
            let (l, r) = d.process(if i < 24000 { 0.5 * (TAU * 440.0 * i as f32 / sr).sin() } else { 0.0 }, 0.0);
            assert!(l.is_finite() && r.is_finite() && l.abs() < 4.0 && r.abs() < 4.0);
            if i > 48000 {
                e += r * r;
            }
        }
        assert!(e > 1.0, "no reversed repeats on the right ({e})");
    }

    #[test]
    fn manual_throw_echoes_only_what_was_sent() {
        let sr = 48000.0;
        let mut t = ThrowSend::new(sr);
        // clicks at 0.1 s (before), 0.5 s (switch on) and 0.9 s (after); 250 ms delay
        let set = |t: &mut ThrowSend, on| t.set(on, 0.25, 0.3, 0.1, false, 20.0, 20000.0, DelayMode::Normal);
        set(&mut t, false);
        assert!(!t.is_active());
        let mut y = vec![0.0f32; 12 * 48000];
        let mut end = 0;
        for (i, o) in y.iter_mut().enumerate() {
            if i % 64 == 0 {
                set(&mut t, (19200..33600).contains(&i));
            }
            if t.is_active() {
                let x = if [4800, 24000, 43200].contains(&i) { 0.5 } else { 0.0 };
                *o = t.process(x).0;
                end = i;
            }
        }
        let e = |a: f32, b: f32| y[(a * sr) as usize..(b * sr) as usize].iter().map(|v| v * v).sum::<f32>();
        assert!(e(0.0, 0.74) < 1e-9, "the word before the throw must not echo");
        assert!(e(0.74, 0.77) > 0.01 && e(0.99, 1.02) > 0.002, "the thrown word repeats");
        assert!(e(1.14, 1.17) < 1e-9, "the word after must not echo");
        // rings out, then costs nothing
        let last = y.iter().rposition(|v| v.abs() > 1e-3).unwrap();
        assert!(last < end && end < 8 * 48000, "last {last}, end {end}");
    }

    #[test]
    fn delay_auto_throw_blooms_after_a_phrase_only() {
        let sr = 48000.0;
        let x = phrases(sr, 1.0, 1.2, 2.5, 1);
        let run = |amount: f32| -> Vec<(f32, f32)> {
            let mut duck = Ducker::new(sr);
            let mut d = StereoDelay::new(sr);
            d.set_params(0.25, 0.3, 1.0, true, 100.0, 10000.0, 0.8);
            d.set_throw(amount, 2.0, 120.0);
            x.iter().map(|&v| d.process(v, duck.process(v))).collect()
        };
        let (off, on) = (run(0.0), run(1.0));
        let end = (1.2 * sr) as usize;
        assert!(off[..end] == on[..end], "the throw changed the sound while singing");
        let e = |v: &[(f32, f32)], from: f32, to: f32| -> f32 { v[(from * sr) as usize..(to * sr) as usize].iter().map(|(l, r)| l * l + r * r).sum() };
        let (a, b) = (e(&off, 1.2, 3.7), e(&on, 1.2, 3.7));
        assert!(b > 1.3 * a, "throw {b} vs {a}");
        let (a, b) = (e(&off, 2.2, 3.7), e(&on, 2.2, 3.7));
        assert!(b > 10.0 * a, "late tail: throw {b} vs {a}");
    }

    #[test]
    fn idle_reset_is_instant_and_forgets_everything() {
        let sr = 48000.0;
        let mut d = StereoDelay::new(sr);
        d.set_params(0.3, 0.6, 1.0, true, 100.0, 8000.0, 0.0);
        let mut r = Reverb::new(sr);
        r.set_params(0.7, 4.0, 0.0, 8000.0, 100.0, 1.0, 1.0, 0.0);
        let mut dbl = Doubler::new(sr);
        dbl.set_params(1.0, 1.0, 20.0, 8.0);
        let mut st = Stacker::new(sr);
        let mut s = StackSettings::default();
        s.layers[0].level = 1.0;
        st.set(&s);
        let mut rng = Rng::new(5);
        for _ in 0..48000 {
            let x = rng.next_f32() - 0.5;
            d.process(x, 0.0);
            r.process(x, 0.0);
            dbl.process(x);
            st.process(x, None, true);
        }
        d.reset();
        r.reset();
        dbl.reset();
        st.reset();
        // nothing was cleared (that took MiBs of writes in one go) ...
        assert!(d.l.read_int(100) != 0.0);
        // ... and none of the old audio is ever heard again
        for _ in 0..(5.6 * sr) as usize {
            let outs = [d.process(0.0, 0.0), r.process(0.0, 0.0), dbl.process(0.0), st.process(0.0, None, true)];
            assert!(outs.iter().all(|&(a, b)| a == 0.0 && b == 0.0), "{outs:?}");
        }
    }

    // --------------------------------------------------------------------------- reverb

    #[test]
    fn reverb_size_changes_keep_the_tail() {
        let sr = 48000.0;
        // 0 = size kept, 1 = dragged 0.4 -> 0.9 over 0.5 s, 2 = jump to 0.9
        let tail = |mode: u32| -> f32 {
            let mut r = Reverb::new(sr);
            r.set_params(0.4, 2.5, 0.0, 9000.0, 100.0, 1.0, 1.0, 0.0);
            let mut rng = Rng::new(3);
            for _ in 0..48000 {
                r.process(rng.next_f32() - 0.5, 0.0);
            }
            let mut e = 0.0f32;
            for i in 0..24000 {
                if i % 64 == 0 {
                    let s = match mode {
                        0 => 0.4,
                        1 => 0.4 + 0.5 * i as f32 / 24000.0,
                        _ => 0.9,
                    };
                    r.set_params(s, 2.5, 0.0, 9000.0, 100.0, 1.0, 1.0, 0.0);
                }
                let (l, rr) = r.process(0.0, 0.0);
                assert!(l.is_finite() && rr.is_finite());
                if i >= 2400 {
                    e += l * l + rr * rr;
                }
            }
            e
        };
        let (kept, dragged, jumped) = (tail(0), tail(1), tail(2));
        assert!(dragged > 0.4 * kept && jumped > 0.4 * kept, "kept {kept} dragged {dragged} jumped {jumped}");
    }

    #[test]
    fn reverb_answers_without_a_gap() {
        // the old design stayed silent for 65 ms x size after the pre-delay
        let sr = 48000.0;
        let mut r = Reverb::new(sr);
        r.set_params(0.5, 1.8, 0.0, 7000.0, 100.0, 1.0, 1.0, 0.0);
        let mut bins = [0.0f32; 12];
        for i in 0..12 * 480 {
            let (l, rr) = r.process(if i == 0 { 1.0 } else { 0.0 }, 0.0);
            bins[i / 480] += l * l + rr * rr;
        }
        let peak = bins.iter().fold(0.0f32, |m, &b| m.max(b));
        // it starts within 10 ms and from 20 ms on every 10 ms is within 10 dB of the loudest
        assert!(bins[1] > 0.01 * peak && bins[2..].iter().all(|&b| b > 0.1 * peak), "{bins:?}");
    }

    #[test]
    fn reverb_level_barely_depends_on_decay() {
        let sr = 48000.0;
        let x = vocal_noise(sr as usize * 6, sr);
        let level = |decay: f32| -> f32 {
            let mut r = Reverb::new(sr);
            r.set_params(0.5, decay, 0.0, 7000.0, 250.0, 1.0, 1.0, 0.0);
            let mut e = 0.0f32;
            for (i, &v) in x.iter().enumerate() {
                let (l, rr) = r.process(v, 0.0);
                if i >= x.len() / 2 {
                    e += l * l + rr * rr;
                }
            }
            e
        };
        let l = [level(0.6), level(1.8), level(6.0)];
        let (mx, mn) = (l.iter().fold(0.0f32, |a, &b| a.max(b)), l.iter().fold(f32::MAX, |a, &b| a.min(b)));
        assert!(mx < 2.0 * mn, "levels {l:?}");
    }

    #[test]
    fn reverb_damping_is_the_same_in_small_and_large_rooms() {
        // high-frequency share of the tail after 0.8 s: with per-pass damping the small room
        // (more passes per second) went much darker than the large one
        let sr = 48000.0;
        let hf_share = |size: f32| -> f32 {
            let mut r = Reverb::new(sr);
            r.set_params(size, 2.5, 0.0, 6000.0, 100.0, 1.0, 1.0, 0.0);
            let (mut e, mut ed, mut prev) = (0.0f32, 0.0f32, 0.0f32);
            for i in 0..sr as usize {
                let (l, _) = r.process(if i == 0 { 1.0 } else { 0.0 }, 0.0);
                if i > (0.8 * sr) as usize {
                    e += l * l;
                    ed += (l - prev) * (l - prev);
                }
                prev = l;
            }
            ed / e
        };
        let (small, large) = (hf_share(0.1), hf_share(0.9));
        assert!(small > 0.5 * large && small < 2.0 * large, "small {small} large {large}");
    }

    #[test]
    fn reverb_parameters_are_smoothed() {
        let sr = 48000.0;
        let mut r = Reverb::new(sr);
        r.set_params(0.5, 1.0, 0.0, 6000.0, 100.0, 1.0, 0.0, 0.0);
        for _ in 0..4800 {
            r.process(0.0, 0.0);
        }
        let (g0, d0) = (r.gain, r.damp);
        r.set_params(0.5, 8.0, 0.0, 16000.0, 100.0, 1.0, 1.0, 0.0);
        let mut prev = (r.gain, r.damp, r.width.value);
        for _ in 0..4800 {
            r.process(0.0, 0.0);
            for i in 0..N {
                assert!((r.gain[i] - prev.0[i]).abs() < 0.002 && (r.damp[i] - prev.1[i]).abs() < 0.01, "loop gains jumped");
            }
            assert!((r.width.value - prev.2).abs() < 0.01, "width jumped");
            prev = (r.gain, r.damp, r.width.value);
        }
        assert!(r.width.value > 0.95 && r.gain[0] > g0[0] + 0.05 && r.damp[0] < d0[0]);
    }

    #[test]
    fn reverb_auto_throw_holds_the_tail() {
        let sr = 48000.0;
        let x = phrases(sr, 1.0, 1.0, 3.0, 1);
        let run = |amount: f32| -> Vec<(f32, f32)> {
            let mut duck = Ducker::new(sr);
            let mut r = Reverb::new(sr);
            r.set_params(0.5, 1.5, 0.0, 8000.0, 100.0, 1.0, 1.0, 0.5);
            r.set_throw(amount, 4.0, 120.0);
            x.iter().map(|&v| r.process(v, duck.process(v))).collect()
        };
        let (off, on) = (run(0.0), run(1.0));
        let end = sr as usize;
        assert!(off[..end] == on[..end], "the throw changed the sound while singing");
        let e = |v: &[(f32, f32)]| -> f32 { v[end + 48000..end + 120000].iter().map(|(l, r)| l * l + r * r).sum() };
        assert!(e(&on) > 4.0 * e(&off), "tail {} vs {}", e(&on), e(&off));
    }

    // --------------------------------------------------------------------------- stacker

    fn stack(sr: f32, x: &[f32], period: Option<f32>, voiced: bool, drift: f32, set: impl Fn(&mut StackSettings)) -> Vec<(f32, f32)> {
        let mut s = Stacker::new(sr);
        s.set_drift_cents(drift);
        let mut st = StackSettings::default();
        set(&mut st);
        s.set(&st);
        x.iter().map(|&v| s.process(v, period, voiced)).collect()
    }

    #[test]
    fn stacker_shifts_by_the_interval() {
        let sr = 48000.0;
        let x = voice_like(sr, 220.0, 48000);
        for (semi, want) in [(12.0f32, 440.0f32), (7.0, 220.0 * 2f32.powf(7.0 / 12.0)), (-12.0, 110.0)] {
            let y = stack(sr, &x, Some(sr / 220.0), true, 5.0, |s| {
                s.layers[0] = StackLayer { semi, level: 1.0, pan: 0.0 };
                s.hpf_hz = 80.0;
            });
            let left: Vec<f32> = y[4800..].iter().map(|v| v.0).collect();
            let c = cents(measure(sr, &left), want);
            assert!(c.abs() < 10.0, "{semi} semitones: {c} cents off");
        }
    }

    #[test]
    fn stacker_splices_cleanly_on_the_period() {
        let sr = 48000.0;
        let x = voice_like(sr, 220.0, 72000);
        let share = |period: Option<f32>| -> f32 {
            let y = stack(sr, &x, period, true, 0.0, |s| {
                s.layers[0] = StackLayer { semi: 12.0, level: 1.0, pan: 0.0 };
                s.hpf_hz = 80.0;
                s.lpf_hz = 20000.0;
            });
            // 24000 samples = 220 whole periods of 440 Hz
            let left: Vec<f32> = y[48000..72000].iter().map(|v| v.0).collect();
            harmonic_share(&left, sr, 440.0)
        };
        let (with, without) = (share(Some(sr / 220.0)), share(None));
        assert!(with > 0.98, "harmonic share {with} with the period");
        assert!(with > without, "with the period {with}, without {without}");
    }

    #[test]
    fn stacker_pans_and_levels() {
        let sr = 48000.0;
        let x = voice_like(sr, 220.0, 24000);
        let energy = |l1: (f32, f32), l2: (f32, f32)| -> (f32, f32) {
            let y = stack(sr, &x, Some(sr / 220.0), true, 5.0, |s| {
                s.layers[0] = StackLayer { semi: 7.0, level: l1.0, pan: l1.1 };
                s.layers[1] = StackLayer { semi: -5.0, level: l2.0, pan: l2.1 };
            });
            y[4800..].iter().fold((0.0, 0.0), |(a, b), (l, r)| (a + l * l, b + r * r))
        };
        let (l, r) = energy((1.0, -1.0), (0.0, 0.0));
        assert!(l > 1.0 && r == 0.0, "hard left: {l} {r}");
        let (l, r) = energy((0.0, 0.0), (1.0, 1.0));
        assert!(r > 1.0 && l == 0.0, "hard right: {l} {r}");
        let (l, r) = energy((1.0, 0.0), (0.0, 0.0));
        assert!((l / r - 1.0).abs() < 1e-3, "centre: {l} {r}");
        let (half, _) = energy((0.5, 0.0), (0.0, 0.0));
        assert!((half / l - 0.25).abs() < 0.01, "half level: {}", half / l);
        assert_eq!(energy((0.0, 0.0), (0.0, 0.0)), (0.0, 0.0));
        // a layer turned down switches itself off
        let mut s = Stacker::new(sr);
        let mut st = StackSettings::default();
        st.layers[1].level = 0.8;
        s.set(&st);
        assert!(s.is_active());
        st.layers[1].level = 0.0;
        s.set(&st);
        for &v in &x[..9600] {
            s.process(v, None, true);
        }
        assert!(!s.is_active());
    }

    #[test]
    fn stacker_ducks_unvoiced_sounds_but_not_to_zero() {
        let sr = 48000.0;
        let x = voice_like(sr, 220.0, 48000);
        let energy = |voiced: bool| -> f32 {
            let y = stack(sr, &x, None, voiced, 5.0, |s| s.layers[0] = StackLayer { semi: 7.0, level: 1.0, pan: 0.0 });
            y[9600..].iter().map(|v| v.0 * v.0).sum()
        };
        let ratio = energy(false) / energy(true);
        let want = Stacker::UNVOICED_GAIN * Stacker::UNVOICED_GAIN;
        assert!(ratio > 0.8 * want && ratio < 1.25 * want, "unvoiced / voiced energy {ratio}");
    }

    #[test]
    #[ignore]
    fn bench_space_modules() {
        let sr = 48000.0;
        let n = sr as usize * 10;
        let x = vocal_noise(n, sr);
        let time = |name: &str, f: &mut dyn FnMut(f32) -> f32| {
            let t0 = std::time::Instant::now();
            let mut acc = 0.0f32;
            for &v in &x {
                acc += f(v);
            }
            println!("{name:<22} {:6.1} ns/sample ({acc:.1})", t0.elapsed().as_secs_f64() / n as f64 * 1e9);
        };
        let mut d = Doubler::new(sr);
        d.set_params(0.4, 0.8, 16.0, 8.0);
        time("doubler", &mut |v| d.process(v).0);
        for layers in [1usize, 2] {
            let mut s = Stacker::new(sr);
            let mut st = StackSettings::default();
            for l in st.layers.iter_mut().take(layers) {
                l.level = 0.5;
            }
            s.set(&st);
            time(&format!("stacker {layers} layer(s)"), &mut |v| s.process(v, Some(200.0), true).0);
        }
        let mut s = Stacker::new(sr);
        time("stacker off", &mut |v| s.process(v, Some(200.0), true).0);
        for mode in [DelayMode::Normal, DelayMode::Reverse] {
            let mut d = StereoDelay::new(sr);
            d.set_params(0.3, 0.4, 0.3, true, 200.0, 6000.0, 0.5);
            d.set_mode(mode);
            let mut duck = Ducker::new(sr);
            time(&format!("delay {mode:?}"), &mut |v| d.process(v, duck.process(v)).0);
        }
        let mut r = Reverb::new(sr);
        r.set_params(0.5, 1.8, 20.0, 7000.0, 250.0, 0.3, 1.0, 0.5);
        let mut duck = Ducker::new(sr);
        time("reverb", &mut |v| r.process(v, duck.process(v)).0);
        let mut r = Reverb::new(sr);
        let mut i = 0usize;
        time("reverb, size dragged", &mut |v| {
            if i.is_multiple_of(64) {
                r.set_params(0.2 + 0.6 * ((i / 64) % 200) as f32 / 200.0, 1.8, 20.0, 7000.0, 250.0, 0.3, 1.0, 0.5);
            }
            i += 1;
            r.process(v, 0.3).0
        });
    }
}


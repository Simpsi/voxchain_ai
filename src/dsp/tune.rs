//! Real-time pitch correction ("Tune").
//!
//! Three parts, all lined up with the audio:
//! 1. [`PitchDetector`] gives a pitch every 5 ms together with the input time it describes.
//! 2. [`Model`] turns that into a correction curve: the target note (key/scale, hysteresis), how
//!    strongly to pull (Amount, Flex) and how fast (Speed, Humanize). Because every point of the
//!    curve carries its input time, the correction hits the note it was measured on instead of
//!    arriving ~20 ms late (which used to cause wobbles at every note change).
//! 3. Synthesis, at a fixed latency:
//!    - correction only: **varispeed**. The input is read at the corrected rate (16-tap windowed
//!      sinc). When the read position drifts too far it jumps by whole pitch periods, with a short
//!      crossfade at the best-matching point. No grains, so no phasiness or clicks; the formants
//!      move by the small correction only, like the classic hardware/plugin auto-tuners.
//!    - transpose/formant: **PSOLA**, which keeps the formants for large shifts.
//!
//! Both engines run at the same latency, so switching between them only needs a short fade.

use super::pitch::{freq_to_midi, in_scale, nearest_note, scale_mask, PitchDetector, PitchEstimate, MAX_FREQ, MIN_FREQ};
use std::collections::VecDeque;

/// Latency of the tune module (both engines), seconds.
pub const LATENCY_S: f32 = 0.046;
/// Pitch estimates the note decision looks ahead (15 ms). Costs no extra delay of its own: the
/// engines run far enough behind the input anyway.
const LOOKAHEAD: usize = 3;
/// Most estimates kept to measure the vibrato (0.45 s at the 5 ms hop).
const SWING: usize = 96;
/// Largest correction the model asks for, semitones.
const MAX_CORR: f32 = 3.0;
/// Size of the jumps the varispeed engine makes (rounded to whole periods), seconds.
const JUMP_S: f64 = 0.010;

#[inline]
fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Coefficient of one stage of the two-stage glide that gets 90 % of the way in `glide_s`
/// (critically damped: an S-curve, no overshoot). Per `step` samples.
#[inline]
fn glide_coef(glide_s: f32, sr: f32, step: f32) -> f32 {
    if glide_s < 1e-4 {
        1.0
    } else {
        1.0 - (-step * 3.89 / (glide_s * sr)).exp()
    }
}

// ---------------------------------------------------------------------------------------------
// Correction curve
// ---------------------------------------------------------------------------------------------

/// One point of the correction curve, at the input time it applies to.
#[derive(Clone, Copy, Debug)]
struct Point {
    t: f64,
    /// correction to apply (semitones), before the glide
    ct: f32,
    /// glide time (s): 90 % of a change is applied after this long
    glide: f32,
    /// pitch period (input samples), the last known one while unvoiced
    period: f32,
    voiced: bool,
}

const CURVE: usize = 128;

struct Curve {
    p: [Point; CURVE],
    head: usize,
    count: usize,
    idle: Point,
}

impl Curve {
    fn new(period: f32) -> Self {
        let idle = Point { t: 0.0, ct: 0.0, glide: 0.03, period, voiced: false };
        Self { p: [idle; CURVE], head: 0, count: 0, idle }
    }

    fn clear(&mut self) {
        self.count = 0;
    }

    fn push(&mut self, pt: Point) {
        self.head = (self.head + 1) % CURVE;
        self.p[self.head] = pt;
        self.count = (self.count + 1).min(CURVE);
    }

    fn newest_t(&self) -> f64 {
        if self.count == 0 {
            f64::NEG_INFINITY
        } else {
            self.p[self.head].t
        }
    }

    /// The curve at input time `t`: linear between points, held outside.
    fn at(&self, t: f64) -> Point {
        if self.count == 0 {
            return self.idle;
        }
        let mut i = self.head;
        for k in 0..self.count {
            let a = self.p[i];
            if a.t <= t {
                if k == 0 {
                    return a;
                }
                let b = self.p[(i + 1) % CURVE];
                let f = ((t - a.t) / (b.t - a.t).max(1e-9)) as f32;
                let near = if f < 0.5 { a } else { b };
                return Point {
                    t,
                    ct: a.ct + (b.ct - a.ct) * f,
                    glide: near.glide,
                    period: a.period + (b.period - a.period) * f,
                    voiced: near.voiced,
                };
            }
            i = (i + CURVE - 1) % CURVE;
        }
        self.p[(i + 1) % CURVE]
    }
}

// ---------------------------------------------------------------------------------------------
// Correction model
// ---------------------------------------------------------------------------------------------

struct Model {
    sr: f32,
    hop_s: f32,
    centre_c: f32,
    key: usize,
    mask: u16,
    strength: f32,
    retune_s: f32,
    humanize: f32,
    flex: f32,
    voiced: bool,
    uv_time: f32,
    target: f32,
    queue: [PitchEstimate; LOOKAHEAD + 1],
    queued: usize,
    p_prev: f32,
    vel: f32,
    /// pitch with the vibrato smoothed out (two-pole low-pass at about 2.5 Hz)
    c1: f32,
    c2: f32,
    /// scale note the centre sits on, and for how long (s) it has stayed there
    centre_note: f32,
    held: f32,
    /// recent distances between pitch and centre, i.e. the vibrato swing
    devs: [f32; SWING],
    dev_len: usize,
    dev_i: usize,
    dev_n: usize,
    last_ct: f32,
    last_period: f32,
    midi: f32,
}

impl Model {
    fn new(sr: f32, hop_s: f32) -> Self {
        Self {
            sr,
            hop_s,
            centre_c: 1.0 - (-hop_s / 0.064).exp(),
            key: 0,
            mask: scale_mask(0),
            strength: 1.0,
            retune_s: 0.02,
            humanize: 0.0,
            flex: 0.0,
            voiced: false,
            uv_time: 1.0,
            target: f32::NAN,
            queue: [PitchEstimate { freq: 0.0, clarity: 0.0, rms: 0.0, time: 0.0 }; LOOKAHEAD + 1],
            queued: 0,
            p_prev: 0.0,
            vel: 0.0,
            c1: 0.0,
            c2: 0.0,
            devs: [0.0; SWING],
            dev_len: ((0.45 / hop_s).round() as usize).clamp(8, SWING),
            dev_i: 0,
            dev_n: 0,
            centre_note: f32::NAN,
            held: 0.0,
            last_ct: 0.0,
            last_period: sr / 200.0,
            midi: 0.0,
        }
    }

    fn reset(&mut self) {
        self.voiced = false;
        self.uv_time = 1.0;
        self.target = f32::NAN;
        self.queued = 0;
        self.vel = 0.0;
        self.held = 0.0;
        self.dev_n = 0;
        self.last_ct = 0.0;
    }

    /// A new phrase: target and centre start at the voice, the vibrato is measured afresh.
    fn start_phrase(&mut self, p: f32) {
        self.target = nearest_note(p, self.key, self.mask);
        self.centre_note = self.target;
        self.c1 = p;
        self.c2 = p;
        self.held = 0.0;
        self.dev_n = 0;
        self.vel = 0.0;
    }

    /// Takes the newest estimate; returns the curve point for the estimate `LOOKAHEAD` before it.
    fn push(&mut self, e: PitchEstimate) -> Option<Point> {
        if self.queued <= LOOKAHEAD {
            self.queue[self.queued] = e;
            self.queued += 1;
            if self.queued <= LOOKAHEAD {
                return None;
            }
        } else {
            self.queue.copy_within(1.., 0);
            self.queue[LOOKAHEAD] = e;
        }
        let mut ahead = [f32::NAN; LOOKAHEAD];
        for (a, f) in ahead.iter_mut().zip(&self.queue[1..]) {
            if f.freq > 0.0 && f.clarity >= 0.55 && f.rms >= 0.0008 {
                *a = freq_to_midi(f.freq);
            }
        }
        let cur = self.queue[0];
        Some(self.update(&cur, &ahead))
    }

    fn update(&mut self, e: &PitchEstimate, ahead: &[f32; LOOKAHEAD]) -> Point {
        // voicing with hysteresis: harder to start than to keep
        let enter = e.freq > 0.0 && e.clarity >= 0.75 && e.rms >= 0.0015;
        let stay = e.freq > 0.0 && e.clarity >= 0.55 && e.rms >= 0.0008;
        if !(if self.voiced { stay } else { enter }) {
            self.voiced = false;
            self.uv_time += self.hop_s;
            // hold the correction across short gaps (consonants, dropouts), then let it go
            let ct = if self.uv_time <= 0.045 { self.last_ct } else { 0.0 };
            return Point { t: e.time, ct, glide: self.retune_s.max(0.03), period: self.last_period, voiced: false };
        }
        let p = freq_to_midi(e.freq);
        if !self.voiced {
            if self.uv_time > 0.12 || !self.target.is_finite() {
                self.start_phrase(p);
            }
            self.p_prev = p;
        }
        self.voiced = true;
        self.uv_time = 0.0;
        self.midi = p;

        if !in_scale(self.target, self.key, self.mask) || !in_scale(self.centre_note, self.key, self.mask) {
            // key or scale changed
            self.start_phrase(p);
        }
        // note centre (vibrato smoothed out), the note it sits on, and how far the voice swings
        self.c1 += self.centre_c * (p - self.c1);
        self.c2 += self.centre_c * (self.c1 - self.c2);
        let centre = self.c2;
        let cn = nearest_note(centre, self.key, self.mask);
        if cn != self.centre_note && (centre - self.centre_note).abs() - (centre - cn).abs() > 0.2 {
            self.centre_note = cn;
            self.held = 0.0;
            self.dev_n = 0;
        } else {
            self.held += self.hop_s;
        }
        let dev = (p - centre).abs();
        let swing = self.devs[..self.dev_n].iter().fold(0.0f32, |m, &d| m.max(d));
        if self.held >= 0.2 {
            // only once the centre has settled on the note, so its glide there does not count
            self.devs[self.dev_i] = dev;
            self.dev_i = (self.dev_i + 1) % self.dev_len;
            self.dev_n = (self.dev_n + 1).min(self.dev_len);
        }

        // target note: the nearest scale note, with hysteresis, and only if the move lasts (a
        // vibrato peak or glitch that turns back within the next 15 ms keeps the note)
        let need = 0.24;
        let cand = nearest_note(p, self.key, self.mask);
        if cand != self.target {
            let margin = (p - self.target).abs() - (p - cand).abs();
            if margin > need {
                let dir = (cand - self.target).signum();
                let lasts = ahead.iter().all(|&pf| {
                    if !pf.is_finite() {
                        return true;
                    }
                    // octave slips of the detector do not count
                    let pf = pf + 12.0 * ((p - pf) / 12.0).round();
                    let mf = (pf - self.target).abs() - (pf - cand).abs();
                    mf > need - 0.25 || (pf - p) * dir > 0.0
                });
                // on a held note, a swing away from it that is no wider than the vibrato so far
                // is the vibrato, not a new note (no warbling between neighbour notes). Once the
                // centre itself moves over, the held time restarts and the switch goes through.
                let measured = self.dev_n as f32 * self.hop_s >= 0.15;
                let vibrato = self.held > 0.4
                    && measured
                    && self.target == self.centre_note
                    && cand != self.centre_note
                    && dev <= (swing * 1.15).max(swing + 0.1);
                if lasts && !vibrato {
                    self.target = cand;
                }
            }
        }

        // movement (semitones/s)
        let v = (p - self.p_prev).abs() / self.hop_s;
        self.vel += (v - self.vel) * 0.5;
        self.p_prev = p;

        // Flex: only pull when the voice is near the note and not in the middle of a move
        let f = self.flex;
        let reach = 0.35 + 3.0 * (1.0 - f) * (1.0 - f);
        let w_near = 1.0 - smoothstep(0.5 * reach, reach, (p - self.target).abs());
        let w_still = 1.0 - f * smoothstep(12.0, 40.0, self.vel);
        let ct = (self.strength * w_near * w_still * (self.target - p)).clamp(-MAX_CORR, MAX_CORR);
        self.last_ct = ct;
        // Humanize: held notes glide much more slowly, so their natural movement stays
        let glide = self.retune_s + self.humanize * 0.4 * smoothstep(0.08, 0.4, self.held);
        self.last_period = self.sr / e.freq;
        Point { t: e.time, ct, glide, period: self.last_period, voiced: true }
    }
}

// ---------------------------------------------------------------------------------------------
// Windowed-sinc interpolation
// ---------------------------------------------------------------------------------------------

const TAPS: usize = 16;
const PHASES: usize = 512;

struct Sinc {
    t: Vec<f32>,
}

impl Sinc {
    fn new() -> Self {
        fn i0(x: f64) -> f64 {
            let (mut sum, mut term) = (1.0, 1.0);
            for k in 1..40 {
                term *= (x / 2.0) / k as f64;
                sum += term * term;
            }
            sum
        }
        let beta = 8.0;
        let half = TAPS as f64 / 2.0;
        let mut t = vec![0.0f32; (PHASES + 1) * TAPS];
        for ph in 0..=PHASES {
            let frac = ph as f64 / PHASES as f64;
            let mut row = [0.0f64; TAPS];
            let mut sum = 0.0;
            for (k, r) in row.iter_mut().enumerate() {
                let x = k as f64 - (half - 1.0) - frac;
                let s = if x.abs() < 1e-12 { 1.0 } else { (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x) };
                let u = x / half;
                let w = if u.abs() >= 1.0 { 0.0 } else { i0(beta * (1.0 - u * u).sqrt()) / i0(beta) };
                *r = s * w;
                sum += *r;
            }
            for (k, r) in row.iter().enumerate() {
                t[ph * TAPS + k] = (r / sum) as f32;
            }
        }
        // whole positions: an exact delta (sin(k pi) is not exactly 0 in floating point)
        for (k, v) in t.iter_mut().take(TAPS).enumerate() {
            *v = if k == TAPS / 2 - 1 { 1.0 } else { 0.0 };
        }
        Self { t }
    }

    /// Value of `buf` (ring, `mask`) at fractional sample position `pos`. Exact at whole positions.
    #[inline]
    fn read(&self, buf: &[f32], mask: usize, pos: f64) -> f32 {
        let i = pos.floor();
        let frac = (pos - i) as f32;
        let base = i as i64 - (TAPS as i64 / 2 - 1);
        let pf = frac * PHASES as f32;
        let ph = (pf as usize).min(PHASES - 1);
        let w = pf - ph as f32;
        let r0 = &self.t[ph * TAPS..ph * TAPS + TAPS];
        let r1 = &self.t[(ph + 1) * TAPS..(ph + 1) * TAPS + TAPS];
        let mut acc = 0.0f32;
        for k in 0..TAPS {
            let c = r0[k] + (r1[k] - r0[k]) * w;
            acc += c * buf[((base + k as i64) as usize) & mask];
        }
        acc
    }
}

/// Crossfade gains at `u` (0..1) for two signals with correlation `rho`: equal gain for matching
/// waveforms, equal power for unrelated ones.
#[inline]
fn xfade(u: f32, rho: f32) -> (f32, f32) {
    let rc = 0.5 - 0.5 * (std::f32::consts::PI * u).cos();
    let (c, s) = ((0.5 * std::f32::consts::PI * u).cos(), (0.5 * std::f32::consts::PI * u).sin());
    let m = ((rho - 0.3) / 0.6).clamp(0.0, 1.0);
    ((1.0 - rc) * m + c * (1.0 - m), rc * m + s * (1.0 - m))
}

// ---------------------------------------------------------------------------------------------
// Engines
// ---------------------------------------------------------------------------------------------

/// Varispeed state (correction only).
struct Vari {
    pos: f64,
    xf: bool,
    xf_pos: f64,
    xf_i: u32,
    xf_len: u32,
    xf_rho: f32,
    s1: f32,
    s2: f32,
    glide: f32,
    coef: f32,
    tick: u32,
}

/// PSOLA state (transpose/formant).
struct Psola {
    out: Vec<f32>,
    wsum: Vec<f32>,
    hann: Vec<f32>,
    marks: VecDeque<(i64, f32)>,
    last_mark: i64,
    last_voiced: bool,
    next_syn: f64,
    syn_voiced: bool,
    locked: bool,
    off: f32,
    last_s: i64,
    last_a: i64,
    s1: f32,
    s2: f32,
}

pub struct Tuner {
    sr: f32,
    det: PitchDetector,
    model: Model,
    curve: Curve,
    inp: Vec<f32>,
    mask: usize,
    n: i64,
    lat: usize,
    d_nom: f64,
    d_min: f64,
    guard: f64,
    p_max: f32,
    uv_period: f32,
    sinc: Sinc,
    var: Vari,
    ps: Psola,
    use_psola: bool,
    want_psola: bool,
    fade: f32,
    fade_step: f32,
    /// constant transposition (semitones) on top of the correction
    shift_semi: f32,
    /// input samples read per output sample inside a PSOLA grain (formant scale factor)
    formant: f32,
}

impl Tuner {
    pub fn new(sr: f32) -> Self {
        let det = PitchDetector::new(sr);
        let hop_s = det.hop_seconds();
        // the engines need the correction curve at the sample they read
        let look = det.lookahead() + (LOOKAHEAD as f32 * hop_s * sr).ceil() as usize;
        let p_max = sr / MIN_FREQ;
        let lat = ((LATENCY_S * sr).round() as usize).max(look + TAPS + (0.009 * sr) as usize);
        let size = (lat * 4 + (4.0 * p_max) as usize).next_power_of_two();
        let hann_len = 2048;
        let hann = (0..=hann_len)
            .map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / hann_len as f32).cos())
            .collect();
        let mut t = Self {
            sr,
            det,
            model: Model::new(sr, hop_s),
            curve: Curve::new(sr / 200.0),
            inp: vec![0.0; size],
            mask: size - 1,
            n: 0,
            lat,
            d_nom: lat as f64,
            d_min: (look + TAPS) as f64,
            guard: (0.0015 * sr) as f64,
            p_max,
            uv_period: (sr * 0.004).round(),
            sinc: Sinc::new(),
            var: Vari { pos: 0.0, xf: false, xf_pos: 0.0, xf_i: 0, xf_len: 1, xf_rho: 0.0, s1: 0.0, s2: 0.0, glide: -1.0, coef: 1.0, tick: 0 },
            ps: Psola {
                out: vec![0.0; size],
                wsum: vec![0.0; size],
                hann,
                marks: VecDeque::with_capacity(1024),
                last_mark: 0,
                last_voiced: false,
                next_syn: 0.0,
                syn_voiced: false,
                locked: false,
                off: 0.0,
                last_s: 0,
                last_a: 0,
                s1: 0.0,
                s2: 0.0,
            },
            use_psola: false,
            want_psola: false,
            fade: 1.0,
            fade_step: 1.0 / (0.004 * sr),
            shift_semi: 0.0,
            formant: 1.0,
        };
        t.start_engine(1);
        t
    }

    pub fn latency(&self) -> usize {
        self.lat
    }

    pub fn reset(&mut self) {
        self.inp.iter_mut().for_each(|x| *x = 0.0);
        self.det.reset();
        self.model.reset();
        self.curve.clear();
        self.use_psola = self.want_psola;
        self.fade = 1.0;
        self.start_engine(self.n + 1);
    }

    pub fn set_params(&mut self, key: usize, scale: usize, speed_ms: f32, strength: f32) {
        let m = &mut self.model;
        m.key = key % 12;
        m.mask = scale_mask(scale);
        // speed = time to (90 % of the way to) the target pitch; 0 = instant ("robot" hard-tune)
        m.retune_s = if speed_ms.is_finite() { speed_ms.max(0.0) / 1000.0 } else { 0.02 };
        m.strength = if strength.is_finite() { strength.clamp(0.0, 1.0) } else { 1.0 };
    }

    /// Humanize (0..1): held notes are retuned more slowly, so their natural movement stays.
    /// Flex (0..1): only correct when the voice is near the note; bends and slides stay free.
    pub fn set_humanize(&mut self, humanize: f32, flex: f32) {
        let c = |v: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
        self.model.humanize = c(humanize);
        self.model.flex = c(flex);
    }

    /// Transpose and formant shift, both in semitones.
    pub fn set_shift(&mut self, pitch_semi: f32, formant_semi: f32) {
        self.shift_semi = if pitch_semi.is_finite() { pitch_semi.clamp(-12.0, 12.0) } else { 0.0 };
        let f = if formant_semi.is_finite() { formant_semi.clamp(-5.0, 5.0) } else { 0.0 };
        if self.shift_semi.abs() < 0.005 {
            self.shift_semi = 0.0;
        }
        // snap tiny values to exactly 1 so the varispeed engine (no formant change) is used
        self.formant = if f.abs() < 0.005 { 1.0 } else { 2f32.powf(f / 12.0) };
        self.want_psola = self.shift_semi != 0.0 || self.formant != 1.0;
    }

    /// (detected MIDI note, applied correction in cents) for the GUI.
    pub fn display(&self) -> Option<(f32, f32)> {
        if self.model.voiced {
            let c = if self.use_psola { self.ps.s2 } else { self.var.s2 };
            Some((self.model.midi, c * 100.0))
        } else {
            None
        }
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        self.n += 1;
        self.inp[(self.n as usize) & self.mask] = x;
        if let Some(e) = self.det.push(x) {
            if let Some(pt) = self.model.push(e) {
                self.curve.push(pt);
            }
        }
        // transpose/formant switched on or off: short fade, then the other engine
        if self.want_psola != self.use_psola {
            self.fade -= self.fade_step;
            if self.fade <= 0.0 {
                self.fade = 0.0;
                self.use_psola = self.want_psola;
                self.start_engine(self.n);
            }
        } else if self.fade < 1.0 {
            self.fade = (self.fade + self.fade_step).min(1.0);
        }
        let y = if self.use_psola { self.psola() } else { self.varispeed() };
        if self.fade < 1.0 {
            y * self.fade
        } else {
            y
        }
    }

    /// (Re)starts the active engine so that the call that processes input sample `next` emits
    /// the input sample `next - lat`.
    fn start_engine(&mut self, next: i64) {
        let start = next - self.lat as i64;
        let ct = self.curve.at(start as f64).ct;
        let v = &mut self.var;
        v.pos = start as f64;
        v.xf = false;
        v.s1 = ct;
        v.s2 = ct;
        v.glide = -1.0;
        v.tick = 0;
        let p = &mut self.ps;
        p.out.iter_mut().for_each(|x| *x = 0.0);
        p.wsum.iter_mut().for_each(|x| *x = 0.0);
        p.marks.clear();
        p.last_mark = start - self.p_max as i64;
        p.last_voiced = false;
        p.next_syn = start as f64;
        p.syn_voiced = false;
        p.locked = false;
        p.off = 0.0;
        p.last_s = start;
        p.last_a = start;
        p.s1 = ct;
        p.s2 = ct;
    }

    // ------------------------------------------------------------------ varispeed

    #[inline]
    fn varispeed(&mut self) -> f32 {
        let cp = self.curve.at(self.var.pos);
        let v = &mut self.var;
        if cp.glide != v.glide {
            v.glide = cp.glide;
            v.coef = glide_coef(cp.glide, self.sr, 1.0);
        }
        v.s1 += v.coef * (cp.ct - v.s1);
        v.s2 += v.coef * (v.s1 - v.s2);
        // one-cent dead band: in-tune material passes bit-exactly and the read position stays put
        let c = v.s2.abs() - 0.01;
        let ratio = if c <= 0.0 { 1.0 } else { (c.copysign(v.s2) * (1.0 / 12.0)).exp2() as f64 };
        let mut y = self.sinc.read(&self.inp, self.mask, v.pos);
        v.pos += ratio;
        if v.xf {
            let u = (v.xf_i as f32 + 0.5) / v.xf_len as f32;
            let (g1, g2) = xfade(u, v.xf_rho);
            y = g1 * y + g2 * self.sinc.read(&self.inp, self.mask, v.xf_pos);
            v.xf_pos += ratio;
            v.xf_i += 1;
            if v.xf_i >= v.xf_len {
                v.xf = false;
                v.pos = v.xf_pos;
            }
        } else {
            v.tick += 1;
            if v.tick >= 16 {
                v.tick = 0;
                self.vari_check(cp.period, cp.voiced);
            }
        }
        y
    }

    /// Keeps the read position near the nominal latency: jumps by whole periods when it drifts.
    fn vari_check(&mut self, period: f32, voiced: bool) {
        let sr = self.sr as f64;
        let pos = self.var.pos;
        // delay of the sample the next call reads
        let d = (self.n + 1) as f64 - pos;
        let per = (period as f64).clamp(sr / MAX_FREQ as f64, sr / MIN_FREQ as f64);
        let j = (JUMP_S * sr / per).round().max(1.0) * per;
        let lo = (self.d_nom - 0.5 * j - self.guard).max(self.d_min);
        let hi = self.d_nom + 0.5 * j + self.guard;
        if d < lo {
            // reading faster than the input arrives (pitch up): jump back
            self.splice(pos - j, per);
        } else if d > hi && d - j >= self.d_min {
            // reading slower (pitch down): jump ahead
            self.splice(pos + j, per);
        } else if !voiced && (d - self.d_nom).abs() > 0.0005 * sr && self.quiet(pos) {
            // in silence, go back to the exact nominal timing
            let v = &mut self.var;
            v.xf = true;
            v.xf_pos = (self.n + 1) as f64 - self.d_nom;
            v.xf_i = 0;
            v.xf_len = (0.004 * sr) as u32;
            v.xf_rho = 0.0;
        }
    }

    fn quiet(&self, pos: f64) -> bool {
        let b = pos as i64;
        let mut e = 0.0f32;
        for j in -128..128 {
            let v = self.inp[((b + j) as usize) & self.mask];
            e += v * v;
        }
        e < 256.0 * 1e-7
    }

    fn splice(&mut self, to: f64, per: f64) {
        let (p2, rho) = self.best_match(self.var.pos, to, per);
        let sr = self.sr as f64;
        let v = &mut self.var;
        v.xf = true;
        v.xf_pos = p2;
        v.xf_i = 0;
        v.xf_len = (1.5 * per).clamp(0.003 * sr, 0.010 * sr) as u32;
        v.xf_rho = rho;
    }

    /// Position near `to` (within half a period) whose waveform matches the one at `from` best,
    /// with the same fractional part; plus the normalised correlation there.
    fn best_match(&self, from: f64, to: f64, per: f64) -> (f64, f32) {
        let fb = from.floor();
        let frac = from - fb;
        let b = fb as i64;
        let t0 = to.floor() as i64;
        let r = ((0.5 * per) as i64).max(1);
        let win = (per as usize).clamp(48, (0.008 * self.sr) as usize);
        let step = if per > 320.0 { 2 } else { 1 };
        let js = if win > 192 { 2 } else { 1 };
        let (x, m) = (&self.inp, self.mask);
        let mut e1 = 0.0f32;
        for j in (0..win).step_by(js) {
            let a = x[((b + j as i64) as usize) & m];
            e1 += a * a;
        }
        let mut best = (0i64, f32::MIN, 0.0f32);
        let mut dlt = -r;
        while dlt <= r {
            let o = t0 + dlt;
            let (mut c, mut e2) = (0.0f32, 0.0f32);
            for j in (0..win).step_by(js) {
                let a = x[((b + j as i64) as usize) & m];
                let q = x[((o + j as i64) as usize) & m];
                c += a * q;
                e2 += q * q;
            }
            let rho = c / (e1 * e2).sqrt().max(1e-12);
            // a slight preference for the plain whole-period jump
            let score = rho - 0.05 * dlt.abs() as f32 / r as f32;
            if score > best.1 {
                best = (dlt, score, rho);
            }
            dlt += step;
        }
        ((t0 + best.0) as f64 + frac, best.2)
    }

    // ------------------------------------------------------------------ PSOLA

    #[inline]
    fn window(&self, k: f32, half: f32) -> f32 {
        let h = &self.ps.hann;
        let pos = (k / half + 1.0) * 0.5 * (h.len() - 1) as f32;
        if pos < 0.0 {
            return 0.0;
        }
        let i = pos as usize;
        if i + 1 >= h.len() {
            return 0.0;
        }
        let f = pos - i as f32;
        h[i] + (h[i + 1] - h[i]) * f
    }

    /// Analysis marks, one per period, each at the point that best matches the previous one
    /// (consistent marks = no roughness when grains are re-spaced).
    fn place_marks(&mut self) {
        let n = self.n;
        loop {
            let lm = self.ps.last_mark;
            let cp = self.curve.at(lm as f64);
            let step = if cp.voiced { cp.period.clamp(self.sr / MAX_FREQ, self.p_max) } else { self.uv_period };
            let exp = lm + step.round() as i64;
            if exp + (step * 1.5) as i64 + 4 > n {
                break;
            }
            let mut pos = exp;
            if cp.voiced {
                pos = if self.ps.last_voiced { self.align_mark(lm, exp, step) } else { self.peak_near(exp, step) };
                pos = pos.max(lm + (step * 0.5) as i64);
            }
            let p = &mut self.ps;
            p.marks.push_back((pos, step));
            p.last_mark = pos;
            p.last_voiced = cp.voiced;
            if p.marks.len() > 800 {
                p.marks.pop_front();
            }
        }
    }

    fn peak_near(&self, c: i64, step: f32) -> i64 {
        let r = (step * 0.5) as i64;
        let mut best = (c, f32::MIN);
        for p in c - r..=c + r {
            let v = self.inp[(p as usize) & self.mask].abs();
            if v > best.1 {
                best = (p, v);
            }
        }
        best.0
    }

    fn align_mark(&self, prev: i64, exp: i64, step: f32) -> i64 {
        let h = ((step * 0.5) as i64).max(8);
        let r = ((step * 0.2) as i64).max(2);
        let js = if h > 160 { 2 } else { 1 };
        let (x, m) = (&self.inp, self.mask);
        let mut best = (exp, f32::MIN);
        for c in exp - r..=exp + r {
            let (mut s, mut e) = (0.0f32, 0.0f32);
            let mut j = -h;
            while j < h {
                let a = x[((prev + j) as usize) & m];
                let b = x[((c + j) as usize) & m];
                s += a * b;
                e += b * b;
                j += js;
            }
            let score = s / e.sqrt().max(1e-9);
            if score > best.1 {
                best = (c, score);
            }
        }
        best.0
    }

    /// Nearest analysis mark to `t`, together with the local mark spacing.
    fn nearest_mark(&mut self, t: i64) -> Option<(i64, f32)> {
        let p = &mut self.ps;
        while p.marks.len() > 3 && p.marks[1].0 < t - (self.p_max as i64) * 3 {
            p.marks.pop_front();
        }
        let mut best: Option<usize> = None;
        let mut best_d = i64::MAX;
        for (i, &(m, _)) in p.marks.iter().enumerate() {
            let d = (m - t).abs();
            if d < best_d {
                best_d = d;
                best = Some(i);
            } else if m > t {
                break;
            }
        }
        best.map(|i| {
            let (m, per) = p.marks[i];
            let spacing = if i + 1 < p.marks.len() { (p.marks[i + 1].0 - m) as f32 } else { per };
            (m, spacing.clamp(per * 0.5, per * 1.5))
        })
    }

    fn mark_after(&self, pos: i64) -> Option<(i64, f32)> {
        self.ps.marks.iter().find(|(m, _)| *m > pos).copied()
    }

    fn add_grain(&mut self, s: i64, a: i64, half: f32) {
        let half = half.max(16.0);
        let f = self.formant;
        let out_half = if f != 1.0 { (half / f).max(8.0) } else { half };
        let h = out_half as i64;
        let read_pos = self.n - self.lat as i64;
        for k in -h..=h {
            if s + k <= read_pos {
                continue; // never write into already emitted output
            }
            let w = self.window(k as f32, out_half);
            let src = if f == 1.0 {
                self.inp[((a + k) as usize) & self.mask]
            } else {
                // grain read faster (formants up) or slower (formants down) than it is written;
                // the grain spacing still sets the pitch, so pitch and formants move independently
                let off = k as f32 * f;
                let i0 = off.floor();
                let fr = off - i0;
                let i0 = i0 as i64;
                let x0 = self.inp[((a + i0) as usize) & self.mask];
                let x1 = self.inp[((a + i0 + 1) as usize) & self.mask];
                x0 + (x1 - x0) * fr
            };
            let idx = ((s + k) as usize) & self.mask;
            self.ps.out[idx] += src * w;
            self.ps.wsum[idx] += w;
        }
    }

    /// Correction (semitones) for a grain at analysis time `a`, glided per grain.
    fn grain_ratio(&mut self, a: i64, step: f32) -> f32 {
        let cp = self.curve.at(a as f64);
        let c = glide_coef(cp.glide, self.sr, step.max(1.0));
        let p = &mut self.ps;
        p.s1 += c * (cp.ct - p.s1);
        p.s2 += c * (p.s1 - p.s2);
        ((p.s2 + self.shift_semi) / 12.0).exp2()
    }

    fn psola(&mut self) -> f32 {
        self.place_marks();
        let n = self.n;
        let read = n - self.lat as i64;
        loop {
            let s = self.ps.next_syn.round() as i64;
            let at = s - self.ps.off.round() as i64;
            let cp = self.curve.at(at as f64);
            // wait for the pitch at this time unless the grain is about to be played
            let reach = (cp.period.max(self.uv_period) * 1.6 / self.formant.min(1.0)) as i64;
            let due = s - reach <= read + 1;
            if at as f64 > self.curve.newest_t() && !due {
                break;
            }
            if cp.voiced {
                let period = cp.period.clamp(self.sr / MAX_FREQ, self.p_max);
                if !self.ps.syn_voiced {
                    // entering a voiced region: align the synthesis grid to a pitch mark
                    let off = self.ps.off;
                    let Some((a0, _)) = self.nearest_mark(at) else { break };
                    let p = &mut self.ps;
                    p.next_syn = a0 as f64 + off as f64;
                    p.last_a = a0 - 1;
                    p.last_s = p.last_a + off.round() as i64;
                    p.syn_voiced = true;
                    p.locked = false;
                }
                let ratio = self.grain_ratio(at, period / 1.0);
                if (ratio - 1.0).abs() < 1e-4 {
                    // no pitch change (formant only): walk the marks one by one, no time warp
                    if !self.ps.locked {
                        self.ps.off = (self.ps.last_s - self.ps.last_a) as f32;
                        self.ps.locked = true;
                    }
                    let Some((a, per)) = self.mark_after(self.ps.last_a) else { break };
                    let s = a + self.ps.off.round() as i64;
                    if a + per.ceil() as i64 + 2 > n {
                        break;
                    }
                    self.add_grain(s, a, per);
                    let p = &mut self.ps;
                    p.last_s = s;
                    p.last_a = a;
                    p.next_syn = s as f64 + per as f64;
                } else {
                    if self.ps.locked {
                        // leaving the walk: continue one (shifted) period after the last grain
                        let p = &mut self.ps;
                        p.next_syn = p.last_s as f64 + (period / ratio) as f64;
                        p.locked = false;
                    }
                    let s = self.ps.next_syn.round() as i64;
                    let t = s - self.ps.off.round() as i64;
                    if self.ps.last_mark < t + (period * 0.5) as i64 && !due {
                        break;
                    }
                    let Some((a, spacing)) = self.nearest_mark(t) else { break };
                    if a + spacing.ceil() as i64 + 2 > n {
                        break;
                    }
                    self.add_grain(s, a, spacing);
                    let p = &mut self.ps;
                    p.last_s = s;
                    p.last_a = a;
                    p.next_syn += (spacing / ratio).max(16.0) as f64;
                }
            } else {
                let s = self.ps.next_syn.round() as i64;
                if self.ps.syn_voiced {
                    // leaving a voiced region: continue from where the last grain read
                    let p = &mut self.ps;
                    p.off = (p.last_s - p.last_a) as f32;
                    p.syn_voiced = false;
                    p.locked = false;
                }
                let per = self.uv_period;
                let a = s - self.ps.off.round() as i64;
                if a + per as i64 + 2 > n {
                    break;
                }
                let _ = self.grain_ratio(a, per);
                self.add_grain(s, a, per);
                // slowly return to zero offset (tiny, inaudible time warp on noise/silence)
                let p = &mut self.ps;
                let step = 0.2 * per;
                p.off -= p.off.clamp(-step, step);
                p.next_syn += per as f64;
            }
        }
        // emit the sample `lat` behind the input
        let r = (read as usize) & self.mask;
        let p = &mut self.ps;
        let ws = p.wsum[r];
        let y = if ws > 0.25 { p.out[r] / ws } else { p.out[r] * 4.0 };
        p.out[r] = 0.0;
        p.wsum[r] = 0.0;
        y
    }
}

#[cfg(test)]
mod tests {
    use super::super::pitch::tests::{measure, voice_like};
    use super::*;

    fn run(t: &mut Tuner, x: &[f32]) -> Vec<f32> {
        x.iter().map(|&v| t.process(v)).collect()
    }

    /// Output with the latency removed (same length as the input).
    fn aligned(t: &mut Tuner, x: &[f32]) -> Vec<f32> {
        let lat = t.latency();
        let mut y: Vec<f32> = x.iter().chain(std::iter::repeat_n(&0.0, lat)).map(|&v| t.process(v)).collect();
        y.drain(..lat);
        y
    }

    /// (input time in samples, MIDI pitch) of every clear estimate.
    fn track(sr: f32, x: &[f32]) -> Vec<(f64, f32)> {
        let mut det = PitchDetector::new(sr);
        let mut out = Vec::new();
        for &v in x {
            if let Some(e) = det.push(v) {
                if e.freq > 0.0 && e.clarity > 0.8 {
                    out.push((e.time, freq_to_midi(e.freq)));
                }
            }
        }
        out
    }

    /// Voice-like signal following a pitch curve (MIDI per sample).
    fn voice_curve(sr: f32, midi: impl Fn(f32) -> f32, n: usize) -> Vec<f32> {
        let mut ph = 0.0f64;
        (0..n)
            .map(|i| {
                let f = 440.0 * 2f64.powf((midi(i as f32 / sr) as f64 - 69.0) / 12.0);
                ph = (ph + f / sr as f64).fract();
                let mut s = 0.0;
                let hmax = ((sr as f64 * 0.45) / f) as usize;
                for h in 1..=hmax.min(30) {
                    s += (std::f64::consts::TAU * ph * h as f64).sin() / h as f64;
                }
                (s * 0.2) as f32
            })
            .collect()
    }

    #[test]
    fn tuner_corrects_sharp_note() {
        let sr = 48000.0;
        let mut t = Tuner::new(sr);
        t.set_params(0, 1, 0.0, 1.0); // C major, instant
        let f_in = 220.0 * 2f32.powf(35.0 / 1200.0); // A3 + 35 cents
        let x = voice_like(sr, f_in, 48000 * 2);
        let y = run(&mut t, &x);
        let m = measure(sr, &y[24000..]);
        let cents = 1200.0 * (m / 220.0).log2();
        assert!(cents.abs() < 3.0, "output {m} Hz is {cents} cents off A3");
        assert!(y[24000..].iter().all(|v| v.is_finite()));
        let rms_in = (x[24000..].iter().map(|v| v * v).sum::<f32>() / 72000.0).sqrt();
        let rms_out = (y[24000..].iter().map(|v| v * v).sum::<f32>() / 72000.0).sqrt();
        assert!((rms_out / rms_in - 1.0).abs() < 0.05, "level changed {rms_in} -> {rms_out}");
    }

    #[test]
    fn corrects_flat_and_low_and_high_voices() {
        for (sr, f0, off_c) in [(44100.0f32, 98.0f32, -40.0f32), (48000.0, 196.0, 30.0), (96000.0, 523.25, -25.0), (44100.0, 740.0, 45.0)] {
            let target = 440.0 * 2f32.powf(((freq_to_midi(f0)).round() - 69.0) / 12.0);
            let f_in = target * 2f32.powf(off_c / 1200.0);
            let mut t = Tuner::new(sr);
            t.set_params(0, 0, 5.0, 1.0);
            let x = voice_like(sr, f_in, (sr * 1.5) as usize);
            let y = run(&mut t, &x);
            let m = measure(sr, &y[(sr * 0.5) as usize..]);
            let cents = 1200.0 * (m / target).log2();
            assert!(cents.abs() < 4.0, "{sr} Hz, {f0} Hz {off_c:+} ct: output {cents:+.1} ct off");
        }
    }

    #[test]
    fn in_tune_and_zero_amount_are_bit_exact() {
        let sr = 48000.0;
        let x = voice_like(sr, 233.0, 48000);
        let mut t = Tuner::new(sr);
        t.set_params(0, 0, 0.0, 0.0); // no correction
        let y = aligned(&mut t, &x);
        let bad: Vec<(usize, f32, f32)> = x.iter().zip(&y).enumerate().filter(|(_, (a, b))| a != b).map(|(i, (a, b))| (i, *a, *b)).take(5).collect();
        assert!(bad.is_empty(), "zero amount must pass the input through untouched: {bad:?} (n={})", x.len());
    }

    #[test]
    fn tuner_is_transparent_when_in_tune() {
        let sr = 44100.0;
        let mut t = Tuner::new(sr);
        t.set_params(9, 0, 10.0, 1.0);
        let x = voice_like(sr, 220.0, 44100);
        let y = aligned(&mut t, &x);
        // tiny corrections of the detector's error are allowed to warp the timing by a few samples
        let mut best = (0i64, f32::MAX);
        for lag in -60i64..60 {
            let e: f32 = (20000..40000).map(|k| (y[k] - x[(k as i64 - lag) as usize]).powi(2)).sum();
            if e < best.1 {
                best = (lag, e);
            }
        }
        let sig: f32 = (20000..40000).map(|k| x[k].powi(2)).sum();
        let snr = 10.0 * (sig / best.1.max(1e-12)).log10();
        assert!(best.0.abs() < 50, "offset too large: {}", best.0);
        assert!(snr > 40.0, "in-tune signal degraded, SNR {snr} dB");
    }

    #[test]
    fn correction_is_time_aligned_with_the_note() {
        // A3+40c for 0.5 s, then C4+40c: with instant retune the new note must be corrected from
        // its first milliseconds on (the old tuner corrected ~20 ms late and wobbled)
        let sr = 48000.0;
        let n = (sr * 1.0) as usize;
        let x = voice_curve(sr, |t| if t < 0.5 { 57.4 } else { 60.4 }, n);
        let mut t = Tuner::new(sr);
        t.set_params(0, 0, 0.0, 1.0);
        let y = aligned(&mut t, &x);
        let tr = track(sr, &y);
        let step = 0.5 * sr as f64;
        for &(time, m) in &tr {
            let dt = (time - step) / sr as f64;
            if (0.012..0.2).contains(&dt) {
                assert!((m - 60.0).abs() < 0.12, "{:.1} ms after the change: {m:.2}", dt * 1000.0);
            }
            if (0.1..0.488).contains(&(time / sr as f64)) {
                assert!((m - 57.0).abs() < 0.12, "before the change at {:.3} s: {m:.2}", time / sr as f64);
            }
        }
    }

    #[test]
    fn humanize_keeps_vibrato_on_held_notes() {
        // 2 s held note, 20 cents flat, with a 5.5 Hz vibrato of ±40 cents
        let sr = 48000.0;
        let n = (sr * 2.0) as usize;
        let x = voice_curve(sr, |t| 56.8 + 0.4 * (std::f32::consts::TAU * 5.5 * t).sin(), n);
        let stats = |humanize: f32| {
            let mut t = Tuner::new(sr);
            t.set_params(0, 0, 0.0, 1.0);
            t.set_humanize(humanize, 0.0);
            let y = aligned(&mut t, &x);
            let v: Vec<f32> = track(sr, &y).iter().filter(|(time, _)| *time > 1.0 * sr as f64 && *time < 1.9 * sr as f64).map(|p| p.1).collect();
            let mean = v.iter().sum::<f32>() / v.len() as f32;
            let sd = (v.iter().map(|m| (m - mean).powi(2)).sum::<f32>() / v.len() as f32).sqrt();
            (mean, sd)
        };
        let (m0, sd0) = stats(0.0);
        let (m1, sd1) = stats(1.0);
        let sd_in = 0.4 / 2f32.sqrt();
        assert!((m0 - 57.0).abs() < 0.05 && sd0 < 0.06, "hard tune: mean {m0:.3}, spread {sd0:.3}");
        assert!(sd1 > 0.6 * sd_in, "humanize should keep the vibrato: spread {sd1:.3} vs input {sd_in:.3}");
        assert!((m1 - 57.0).abs() < 0.12, "humanize must still centre the note: mean {m1:.3}");
    }

    #[test]
    fn wide_vibrato_does_not_warble_between_notes() {
        // a held E4, 15 cents sharp, with a 5.5 Hz vibrato of ±65 cents: the swings cross the
        // midpoints to D# and F every cycle. Hard tune must stay on E instead of trilling.
        for sr in [44100.0f32, 48000.0] {
            let n = (sr * 2.5) as usize;
            let x = voice_curve(sr, |t| 64.15 + 0.65 * (std::f32::consts::TAU * 5.5 * t).sin(), n);
            let mut t = Tuner::new(sr);
            t.set_params(4, 0, 0.0, 1.0); // chromatic: every semitone is a candidate
            let y = aligned(&mut t, &x);
            let off: Vec<f32> = track(sr, &y)
                .iter()
                .filter(|(time, _)| *time > 0.6 * sr as f64 && *time < 2.4 * sr as f64)
                .map(|p| (p.1 - 64.0).abs())
                .collect();
            let worst = off.iter().fold(0.0f32, |m, &d| m.max(d));
            assert!(worst < 0.25, "{sr}: output left E4 by {worst:.2} st");
        }
    }

    #[test]
    fn melody_still_snaps_after_held_notes() {
        // held notes with a light vibrato, then semitone steps with 30 ms glides: every new note
        // has to be reached right when the voice arrives
        let sr = 48000.0;
        let notes = [57.0f32, 58.0, 59.0, 58.0, 60.0, 59.0];
        let len = 0.35f32;
        let curve = move |t: f32| {
            let i = ((t / len) as usize).min(notes.len() - 1);
            let local = t - i as f32 * len;
            let from = if i == 0 { notes[0] } else { notes[i - 1] };
            let glide = smoothstep(0.0, 0.03, local);
            from + (notes[i] - from) * glide + 0.12 * (std::f32::consts::TAU * 5.0 * t).sin() + 0.2
        };
        let x = voice_curve(sr, curve, (sr * len * notes.len() as f32) as usize);
        let mut t = Tuner::new(sr);
        t.set_params(0, 0, 0.0, 1.0);
        let y = aligned(&mut t, &x);
        let tr = track(sr, &y);
        for (i, &note) in notes.iter().enumerate().skip(1) {
            let start = i as f32 * len;
            let late: Vec<f32> = tr
                .iter()
                .filter(|(time, _)| {
                    let s = *time as f32 / sr - start;
                    (0.045..len - 0.02).contains(&s)
                })
                .map(|p| (p.1 - note).abs())
                .collect();
            let worst = late.iter().fold(0.0f32, |m, &d| m.max(d));
            assert!(!late.is_empty() && worst < 0.15, "note {i} ({note}): up to {worst:.2} st off");
        }
    }

    #[test]
    fn flex_leaves_slow_bends_alone() {
        // a slow 400 ms bend from A3 up to C4 between two held notes
        let sr = 48000.0;
        let n = (sr * 1.6) as usize;
        let curve = |t: f32| 57.0 + 3.0 * smoothstep(0.6, 1.0, t);
        let x = voice_curve(sr, curve, n);
        let follow = |flex: f32| {
            let mut t = Tuner::new(sr);
            t.set_params(0, 0, 0.0, 1.0);
            t.set_humanize(0.0, flex);
            let y = aligned(&mut t, &x);
            let tr = track(sr, &y);
            let mid: Vec<f32> = tr
                .iter()
                .filter(|(time, _)| (0.68..0.92).contains(&(*time / sr as f64)))
                .map(|&(time, m)| (m - curve(time as f32 / sr)).abs())
                .collect();
            mid.iter().sum::<f32>() / mid.len() as f32
        };
        let stair = follow(0.0);
        let free = follow(1.0);
        assert!(stair > 0.15, "hard tune should step through the bend: {stair:.3}");
        assert!(free < 0.06, "flex 100 % should follow the bend: {free:.3} st away on average");
    }

    /// Share of the energy (up to 5 kHz) on the harmonics of `f0` in the last 16384 samples.
    fn harmonic_share(sr: f32, x: &[f32], f0: f32) -> f32 {
        harmonics(sr, x, f0).1
    }

    #[test]
    fn splices_are_clean() {
        // a long sharp note keeps the varispeed jumping; every jump must be inaudible
        for (sr, f) in [(44100.0f32, 110.0f32), (48000.0, 247.0), (48000.0, 415.0)] {
            let mut t = Tuner::new(sr);
            t.set_params(0, 0, 0.0, 1.0);
            let f_in = f * 2f32.powf(45.0 / 1200.0);
            let x = voice_like(sr, f_in, (sr * 3.0) as usize);
            let y = run(&mut t, &x);
            let target = 440.0 * 2f32.powf((freq_to_midi(f_in).round() - 69.0) / 12.0);
            // several windows, each containing a few jumps
            for k in 0..4 {
                let end = y.len() - k * 16384;
                let h = harmonic_share(sr, &y[..end], target);
                assert!(h > 0.998, "{sr}/{f}: harmonic share {h:.4} in window {k}");
            }
        }
    }

    #[test]
    fn transpose_keeps_tracking() {
        let sr = 48000.0;
        let x = voice_like(sr, 220.0, 96000);
        for (semi, want) in [(12.0, 440.0), (4.0, 220.0 * 2f32.powf(4.0 / 12.0)), (-5.0, 220.0 * 2f32.powf(-5.0 / 12.0))] {
            let mut t = Tuner::new(sr);
            t.set_params(0, 0, 0.0, 0.0); // no correction, pure transpose
            t.set_shift(semi, 0.0);
            t.reset();
            let y = run(&mut t, &x);
            let f = measure(sr, &y[48000..]);
            let cents = 1200.0 * (f / want).log2();
            assert!(cents.abs() < 15.0, "shift {semi}: got {f:.1} Hz, want {want:.1} Hz ({cents:+.1} ct)");
        }
    }

    #[test]
    fn switching_engines_is_safe() {
        let sr = 48000.0;
        let x = voice_like(sr, 200.0, 96000 * 2);
        let mut t = Tuner::new(sr);
        t.set_params(0, 0, 10.0, 1.0);
        let mut y = Vec::new();
        for (i, &v) in x.iter().enumerate() {
            if i % 24000 == 0 {
                let on = (i / 24000) % 2 == 1;
                t.set_shift(if on { 3.0 } else { 0.0 }, if on { -1.0 } else { 0.0 });
            }
            y.push(t.process(v));
        }
        assert!(y.iter().all(|v| v.is_finite() && v.abs() < 1.0));
        let rms = |s: &[f32]| (s.iter().map(|v| v * v).sum::<f32>() / s.len() as f32).sqrt();
        let (a, b) = (rms(&y[30000..45000]), rms(&y[54000..69000]));
        assert!(a > 0.05 && b > 0.05 && (a / b - 1.0).abs() < 0.3, "levels {a} {b}");
    }

    /// Vowel-like test signal: a glottal-like source (1/h harmonics of `f0`) through one
    /// resonance ("formant") at `formant` Hz, so the fundamental stays strong like in a real voice.
    fn vowel(sr: f32, f0: f32, formant: f32, n: usize) -> Vec<f32> {
        let harmonics = ((sr * 0.45) / f0) as usize;
        let amps: Vec<f32> = (1..=harmonics)
            .map(|h| {
                let f = h as f32 * f0;
                (1.0 + 8.0 * (-((f - formant) / 160.0).powi(2)).exp()) / h as f32
            })
            .collect();
        (0..n)
            .map(|i| {
                let t = i as f32 / sr;
                amps.iter()
                    .enumerate()
                    .map(|(h, a)| a * (std::f32::consts::TAU * f0 * (h + 1) as f32 * t).sin())
                    .sum::<f32>()
                    * 0.1
            })
            .collect()
    }

    /// Harmonic magnitudes |X(h*f0)| (h = 1..40) and the share of energy that sits on the
    /// harmonics of `f0` (1.0 = perfectly periodic at f0), from the last 16384 samples.
    fn harmonics(sr: f32, x: &[f32], f0: f32) -> (Vec<f32>, f32) {
        use realfft::RealFftPlanner;
        let n = 16384;
        let seg = &x[x.len() - n..];
        let mut planner = RealFftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(n);
        let mut input: Vec<f32> = seg
            .iter()
            .enumerate()
            .map(|(i, v)| v * (0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / n as f32).cos()))
            .collect();
        let mut out = fft.make_output_vec();
        fft.process(&mut input, &mut out).unwrap();
        let hz = sr / n as f32;
        let mut on = 0.0f64;
        let mut all = 0.0f64;
        for (k, c) in out.iter().enumerate().skip(1) {
            let f = k as f32 * hz;
            if f > 5000.0 {
                break;
            }
            let e = c.norm_sqr() as f64;
            all += e;
            let d = (f / f0 - (f / f0).round()).abs() * f0;
            if d < 4.0 * hz {
                on += e;
            }
        }
        let mags = (1..=40)
            .map(|h| {
                let k = (h as f32 * f0 / hz).round() as usize;
                (k - 2..=k + 2).map(|j| out[j].norm()).fold(0.0, f32::max)
            })
            .collect();
        (mags, (on / all) as f32)
    }

    /// Formant centre (Hz): peak of the tilt-compensated harmonic envelope, refined by a
    /// parabola through the log magnitudes of the neighbouring harmonics.
    fn formant_peak(mags: &[f32], f0: f32) -> f32 {
        let env: Vec<f32> = mags.iter().enumerate().map(|(i, m)| (m * (i + 1) as f32).max(1e-9).ln()).collect();
        let k = (2..env.len() - 1).max_by(|&a, &b| env[a].partial_cmp(&env[b]).unwrap()).unwrap();
        let (a, b, c) = (env[k - 1], env[k], env[k + 1]);
        let den = a - 2.0 * b + c;
        let d = if den.abs() > 1e-6 { (0.5 * (a - c) / den).clamp(-0.5, 0.5) } else { 0.0 };
        (k as f32 + 1.0 + d) * f0
    }

    #[test]
    fn formant_shift_moves_timbre_not_pitch() {
        let sr = 48000.0;
        let f0 = 110.0;
        let x = vowel(sr, f0, 1000.0, 96000);
        let (m_in, h_in) = harmonics(sr, &x, f0);
        let p_in = formant_peak(&m_in, f0);
        assert!((p_in - 1000.0).abs() < 40.0 && h_in > 0.99, "test signal: formant {p_in}, harmonic {h_in}");
        let rms = |v: &[f32]| (v[48000..].iter().map(|s| s * s).sum::<f32>() / 48000.0).sqrt();
        for semi in [4.0f32, -4.0, 5.0, -5.0] {
            let mut t = Tuner::new(sr);
            t.set_params(0, 0, 0.0, 0.0);
            t.set_shift(0.0, semi);
            t.reset();
            let y = run(&mut t, &x);
            let f = measure(sr, &y[48000..]);
            let (m, harm) = harmonics(sr, &y, f0);
            let peak = formant_peak(&m, f0);
            let want = 1000.0 * 2f32.powf(semi / 12.0);
            assert!((1200.0 * (f / f0).log2()).abs() < 15.0, "formant {semi:+}: pitch moved to {f} Hz");
            assert!(harm > 0.9, "formant {semi:+}: only {harm:.3} of the energy on the f0 harmonics");
            assert!(rms(&y) > rms(&x) * 0.5 && rms(&y) < rms(&x) * 1.6, "formant {semi:+}: level {} -> {}", rms(&x), rms(&y));
            assert!((peak - want).abs() < 80.0, "formant {semi:+}: peak {peak:.0} Hz, want ~{want:.0}");
        }
    }

    #[test]
    fn pitch_and_formant_combine() {
        // the "pitched-up" sound: voice up, formants held back so it does not turn into a chipmunk
        let sr = 48000.0;
        let f0 = 110.0;
        let x = vowel(sr, f0, 1000.0, 96000);
        for (p, fm) in [(5.0f32, -3.0f32), (7.0, -5.0), (-5.0, 3.0)] {
            let mut t = Tuner::new(sr);
            t.set_params(0, 0, 0.0, 0.0);
            t.set_shift(p, fm);
            t.reset();
            let y = run(&mut t, &x);
            let want_f0 = f0 * 2f32.powf(p / 12.0);
            let f = measure(sr, &y[48000..]);
            assert!((1200.0 * (f / want_f0).log2()).abs() < 15.0, "{p:+}/{fm:+}: pitch {f:.1}, want {want_f0:.1}");
            let (m, harm) = harmonics(sr, &y, want_f0);
            assert!(harm > 0.85, "{p:+}/{fm:+}: harmonicity {harm:.3}");
            let peak = formant_peak(&m, want_f0);
            // the formant moves with the formant knob only (± one harmonic spacing of the new pitch)
            let want = 1000.0 * 2f32.powf(fm / 12.0);
            assert!((peak - want).abs() < want_f0 * 0.75, "{p:+}/{fm:+}: formant {peak:.0} Hz, want ~{want:.0}");
        }
    }

    #[test]
    fn tiny_shift_values_use_the_varispeed_engine() {
        let mut t = Tuner::new(48000.0);
        t.set_shift(0.001, 0.001);
        assert_eq!(t.formant, 1.0);
        assert!(!t.want_psola);
        t.set_shift(0.0, 1.0);
        assert!(t.want_psola);
    }
}

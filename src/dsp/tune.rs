//! Real-time pitch correction ("Tune").
//!
//! Three parts, all lined up with the audio:
//! 1. [`PitchDetector`] gives a pitch every 5 ms together with the input time it describes.
//! 2. [`Model`] turns that into a correction curve: the target note (key/scale, hysteresis), how
//!    strongly to pull (Amount, Flex) and how fast (Speed, Humanize). Because every point of the
//!    curve carries its input time, the correction hits the note it was measured on instead of
//!    arriving ~20 ms late (which used to cause wobbles at every note change).
//! 3. Synthesis, at a fixed latency:
//!    - correction only: **varispeed**. The input is read at the corrected rate (32-tap windowed
//!      sinc). When the read position drifts too far it jumps by whole pitch periods, with a short
//!      crossfade at the best-matching point. No grains, so no phasiness or clicks; the formants
//!      move by the small correction only, like the classic hardware/plugin auto-tuners.
//!    - transpose/formant: **PSOLA**, which keeps the formants for large shifts.
//!
//! Both engines run at the same latency, so switching between them only needs a short fade.

use super::pitch::{freq_to_midi, in_scale, nearest_note, scale_mask, PitchDetector, PitchEstimate, MAX_FREQ, MIN_FREQ};
use std::cell::Cell;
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
/// REC mode: how far the varispeed engine reads behind the input (s), and the lowest pitch its
/// splices are sized for (Hz; they jump by one period).
const LIVE_S: f32 = 0.014;
const LIVE_MIN_FREQ: f32 = 80.0;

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
    /// target note (MIDI on the tuning grid), NaN if none
    target: f32,
    /// detected pitch (MIDI on the tuning grid), the last known one while unvoiced
    midi: f32,
}

const CURVE: usize = 128;

struct Curve {
    p: [Point; CURVE],
    head: usize,
    count: usize,
    idle: Point,
    /// where the last lookup ended (points back from the newest): the next one is mostly there too
    near: Cell<usize>,
}

impl Curve {
    fn new(period: f32) -> Self {
        let idle = Point { t: 0.0, ct: 0.0, glide: 0.03, period, voiced: false, target: f32::NAN, midi: f32::NAN };
        Self { p: [idle; CURVE], head: 0, count: 0, idle, near: Cell::new(0) }
    }

    fn clear(&mut self) {
        self.count = 0;
    }

    fn push(&mut self, pt: Point) {
        self.head = (self.head + 1) % CURVE;
        self.p[self.head] = pt;
        self.count = (self.count + 1).min(CURVE);
        self.near.set(self.near.get() + 1);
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
        // the points are in order of time: find the newest one that is not after `t`
        let back = |k: usize| &self.p[(self.head + CURVE - k) % CURVE];
        let mut k = self.near.get().min(self.count - 1);
        while k > 0 && back(k - 1).t <= t {
            k -= 1;
        }
        while back(k).t > t {
            k += 1;
            if k == self.count {
                // older than all of them
                return *back(k - 1);
            }
        }
        self.near.set(k);
        let a = back(k);
        if k == 0 {
            return *a;
        }
        let b = back(k - 1);
        let f = ((t - a.t) / (b.t - a.t).max(1e-9)) as f32;
        let near = if f < 0.5 { a } else { b };
        let both = a.voiced && b.voiced;
        Point {
            t,
            ct: a.ct + (b.ct - a.ct) * f,
            glide: near.glide,
            period: a.period + (b.period - a.period) * f,
            voiced: near.voiced,
            target: near.target,
            midi: if both { a.midi + (b.midi - a.midi) * f } else { near.midi },
        }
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
    /// REC mode: every estimate is used at once, without the look-ahead queue
    live: bool,
    /// tuning reference: offset of the scale grid from A4 = 440 Hz (semitones)
    ref_semi: f32,
    /// the last voiced pitches (newest last), for the movement estimate
    hist: [f32; HIST],
    vel: f32,
    /// pitch with the vibrato smoothed out (two-pole low-pass at about 2.5 Hz)
    c1: f32,
    c2: f32,
    /// pitch minus centre at the last estimate, and the time (s) since the voice crossed its centre
    side_prev: f32,
    since_cross: f32,
    /// scale note the centre sits on, and for how long (s) it has stayed there
    centre_note: f32,
    held: f32,
    /// time (s) since the target note last changed or the phrase started
    note_age: f32,
    /// a note change the vibrato guard holds back, and for how long (s) it has been asked for
    pend_note: f32,
    pending: f32,
    /// recent distances between pitch and centre, i.e. the vibrato swing
    devs: [f32; SWING],
    dev_len: usize,
    dev_i: usize,
    dev_n: usize,
    last_ct: f32,
    last_period: f32,
    midi: f32,
}

/// Earlier estimates the movement (Flex) estimate uses besides the current and coming ones.
const HIST: usize = 3;
/// How long (s) the vibrato guard may hold back a note change that keeps being asked for: a
/// vibrato peak stays past the switch point for at most ~45 ms, a new note stays.
const PENDING_S: f32 = 0.065;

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
            live: false,
            ref_semi: 0.0,
            hist: [f32::NAN; HIST],
            vel: 0.0,
            c1: 0.0,
            c2: 0.0,
            side_prev: 0.0,
            since_cross: 0.0,
            devs: [0.0; SWING],
            dev_len: ((0.45 / hop_s).round() as usize).clamp(8, SWING),
            dev_i: 0,
            dev_n: 0,
            centre_note: f32::NAN,
            held: 0.0,
            note_age: 0.0,
            pend_note: f32::NAN,
            pending: 0.0,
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
        self.note_age = 0.0;
        self.pending = 0.0;
        self.dev_n = 0;
        self.last_ct = 0.0;
    }

    /// REC mode on/off: estimates queued for the look-ahead are dropped (the curve just skips them).
    fn set_live(&mut self, on: bool) {
        self.live = on;
        self.queued = 0;
    }

    /// A new phrase: target and centre start at the voice, the vibrato is measured afresh.
    fn start_phrase(&mut self, p: f32) {
        self.target = nearest_note(p, self.key, self.mask);
        self.centre_note = self.target;
        self.c1 = p;
        self.c2 = p;
        self.side_prev = 0.0;
        self.since_cross = 0.0;
        self.held = 0.0;
        self.note_age = 0.0;
        self.pending = 0.0;
        self.dev_n = 0;
        self.vel = 0.0;
        self.hist = [f32::NAN; HIST];
    }

    /// Takes the newest estimate; returns the curve point for the estimate `LOOKAHEAD` before it
    /// (in REC mode for the newest one).
    fn push(&mut self, e: PitchEstimate) -> Option<Point> {
        if self.live {
            return Some(self.update(&e, &[f32::NAN; LOOKAHEAD]));
        }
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
                *a = freq_to_midi(f.freq) - self.ref_semi;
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
            let hold = self.uv_time <= 0.045;
            let ct = if hold { self.last_ct } else { 0.0 };
            let target = if hold { self.target } else { f32::NAN };
            let glide = self.retune_s.max(0.03);
            return Point { t: e.time, ct, glide, period: self.last_period, voiced: false, target, midi: self.midi };
        }
        let mut p = freq_to_midi(e.freq) - self.ref_semi;
        let mut freq = e.freq;
        if !self.voiced {
            if self.uv_time > 0.12 || !self.target.is_finite() {
                self.start_phrase(p);
            }
            self.hist = [f32::NAN; HIST];
        } else if (p - self.c2).abs() > 6.0 {
            // an octave slip of the detector that the next estimates do not share: keep the
            // voice's octave (it would move the note, the centre and the vibrato measure)
            let pf = p + 12.0 * ((self.c2 - p) / 12.0).round();
            let (mut seen, mut back) = (0, 0);
            for &a in ahead.iter().filter(|a| a.is_finite()) {
                seen += 1;
                back += ((a - pf).abs() < 3.0) as usize;
            }
            if seen >= 2 && back == seen {
                freq *= ((pf - p) / 12.0).exp2();
                p = pf;
            }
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
        // time since the voice last crossed its centre (a vibrato does so every ~90 ms, a bend not)
        let side = p - centre;
        if side.abs() < 0.02 || side * self.side_prev < 0.0 {
            self.since_cross = 0.0;
        } else {
            self.since_cross += self.hop_s;
        }
        self.side_prev = side;
        let dev = side.abs();
        let swing = self.devs[..self.dev_n].iter().fold(0.0f32, |m, &d| m.max(d));
        // the swing before the last 0.1 s: the start of a move away does not count as vibrato
        let recent = (0.1 / self.hop_s) as usize;
        let swing_old = (recent..self.dev_n).map(|k| self.devs[(self.dev_i + self.dev_len - 1 - k) % self.dev_len]).fold(0.0f32, f32::max);
        if self.held >= 0.2 && dev < 1.5 {
            // only once the centre has settled on the note, so its glide there does not count;
            // and no detector slips (a ±12 st "vibrato" would hold back every note change)
            self.devs[self.dev_i] = dev;
            self.dev_i = (self.dev_i + 1) % self.dev_len;
            self.dev_n = (self.dev_n + 1).min(self.dev_len);
        }

        // target note: the nearest scale note, with hysteresis, and only if the move lasts (a
        // vibrato peak or glitch that turns back within the next 15 ms keeps the note)
        let need = 0.24;
        let cand = nearest_note(p, self.key, self.mask);
        let mut switched = false;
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
                // is the vibrato, not a new note (no warbling between neighbour notes). A real
                // change gets through once the centre moves over (the held time restarts) or once
                // it has been asked for longer than a vibrato peak lasts.
                let measured = self.dev_n as f32 * self.hop_s >= 0.15;
                let vibrato = self.held > 0.4
                    && measured
                    && self.target == self.centre_note
                    && cand != self.centre_note
                    && dev <= (swing * 1.15).max(swing + 0.1);
                if cand != self.pend_note {
                    self.pend_note = cand;
                    self.pending = 0.0;
                }
                self.pending += self.hop_s;
                if lasts && (!vibrato || self.pending >= PENDING_S - 1e-4) {
                    self.target = cand;
                    switched = true;
                }
            } else {
                self.pending = 0.0;
            }
        } else {
            self.pending = 0.0;
        }
        if switched {
            self.note_age = 0.0;
            self.pending = 0.0;
        } else {
            self.note_age += self.hop_s;
        }

        // movement (semitones/s): slope over the last, the current and the coming estimates, so
        // the detector's jitter does not read as movement (octave slips folded, glitches left out)
        let near = |q: f32| -> Option<f32> {
            if !q.is_finite() {
                return None;
            }
            let q = if (q - p).abs() > 6.0 { q + 12.0 * ((p - q) / 12.0).round() } else { q };
            ((q - p).abs() <= 6.0).then_some(q)
        };
        let (mut sx, mut sy, mut sxx, mut sxy, mut cnt) = (0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32);
        let mut add = |x: f32, y: f32| {
            sx += x;
            sy += y;
            sxx += x * x;
            sxy += x * y;
            cnt += 1.0;
        };
        for (k, &q) in self.hist.iter().enumerate() {
            if let Some(q) = near(q) {
                add(k as f32 - HIST as f32, q - p);
            }
        }
        add(0.0, 0.0);
        for (k, &q) in ahead.iter().enumerate() {
            if let Some(q) = near(q) {
                add(k as f32 + 1.0, q - p);
            }
        }
        let den = cnt * sxx - sx * sx;
        let slope = if den > 1e-6 { (cnt * sxy - sx * sy) / den } else { 0.0 };
        self.vel += ((slope / self.hop_s).abs() - self.vel) * 0.5;
        self.hist.copy_within(1.., 0);
        self.hist[HIST - 1] = p;

        // Flex: only pull when the voice is near the note and not in the middle of a move. On a
        // held note with a vibrato the distance counts from the note's centre and its speed is
        // not looked at (so the pull does not switch on and off with every swing), and the reach
        // widens a little; a voice that stops crossing its centre is moving away, and then the
        // voice itself and its speed count.
        let f = self.flex;
        let hold_w = if self.centre_note == self.target {
            smoothstep(0.1, 0.25, self.note_age.min(self.held))
                * smoothstep(0.06, 0.12, swing_old)
                * (1.0 - smoothstep(0.09, 0.15, self.since_cross))
        } else {
            0.0
        };
        let reach = (0.35 + 3.0 * (1.0 - f) * (1.0 - f)) * (1.0 + 0.5 * hold_w);
        let d_voice = (p - self.target).abs();
        let dist = d_voice + hold_w * ((centre - self.target).abs() - d_voice);
        let w_near = 1.0 - smoothstep(0.5 * reach, reach, dist);
        let w_still = 1.0 - f * (1.0 - hold_w) * smoothstep(5.0, 12.0, self.vel);
        let ct = (self.strength * w_near * w_still * (self.target - p)).clamp(-MAX_CORR, MAX_CORR);
        self.last_ct = ct;
        // Humanize: notes that are held glide much more slowly, so their natural movement stays;
        // a new note is reached at the normal speed first
        let glide = self.retune_s + self.humanize * 0.4 * smoothstep(0.08, 0.4, self.note_age);
        self.last_period = self.sr / freq;
        Point { t: e.time, ct, glide, period: self.last_period, voiced: true, target: self.target, midi: p }
    }
}

// ---------------------------------------------------------------------------------------------
// Windowed-sinc interpolation
// ---------------------------------------------------------------------------------------------

/// 32 taps (Kaiser, beta 9): flat to ~0.8 of Nyquist; 16 taps rolled off from ~0.66.
const TAPS: usize = 32;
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
        let beta = 9.0;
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

    /// The products whose sum is the value of `buf` at `pos`.
    #[inline]
    fn products(&self, buf: &Ring, pos: f64, part: &mut [f32; TAPS]) {
        let i = floor(pos);
        let frac = (pos - i as f64) as f32;
        let x = buf.from(i - (TAPS as i64 / 2 - 1), TAPS);
        let pf = frac * PHASES as f32;
        let ph = (pf as i32 as usize).min(PHASES - 1);
        let w = pf - ph as f32;
        let (r0, r1) = self.t[ph * TAPS..(ph + 2) * TAPS].split_at(TAPS);
        // all products first (SIMD), the sums in order come later
        for (((p, x), r0), r1) in part.iter_mut().zip(x).zip(r0).zip(r1) {
            *p = (r0 + (r1 - r0) * w) * x;
        }
    }

    /// Value of `buf` at the fractional sample position `pos`. Exact at whole positions.
    fn read(&self, buf: &Ring, pos: f64) -> f32 {
        let mut part = [0.0; TAPS];
        self.products(buf, pos, &mut part);
        part.iter().fold(0.0, |acc, p| acc + p)
    }

    /// `read` at four positions: the sums run side by side.
    fn read4(&self, buf: &Ring, pos: [f64; 4]) -> [f32; 4] {
        let mut part = [[0.0; TAPS]; 4];
        for (part, pos) in part.iter_mut().zip(pos) {
            self.products(buf, pos, part);
        }
        let [a, b, c, d] = part.each_ref().map(|p| p.as_chunks::<4>().0);
        let mut acc = [0.0; 4];
        for (((a, b), c), d) in a.iter().zip(b).zip(c).zip(d) {
            for k in 0..4 {
                let v = [a[k], b[k], c[k], d[k]];
                acc = std::array::from_fn(|l| acc[l] + v[l]);
            }
        }
        acc
    }
}

/// Ring of the last samples, addressed by their number. Everything is stored twice, so that any
/// stretch of it is one straight slice.
struct Ring {
    buf: Vec<f32>,
    size: usize,
}

impl Ring {
    fn new(size: usize) -> Self {
        Self { buf: vec![0.0; 2 * size], size }
    }

    fn clear(&mut self) {
        self.buf.fill(0.0);
    }

    #[inline]
    fn set(&mut self, n: i64, x: f32) {
        let i = n as usize & (self.size - 1);
        self.buf[i] = x;
        self.buf[i + self.size] = x;
    }

    #[inline]
    fn get(&self, n: i64) -> f32 {
        self.buf[n as usize & (self.size - 1)]
    }

    /// `len` samples from number `n` on.
    #[inline]
    fn from(&self, n: i64, len: usize) -> &[f32] {
        let i = n as usize & (self.size - 1);
        &self.buf[i..i + len]
    }
}

/// Correlates every `js`-th sample of `a` with four stretches of `b` that start `gap` samples
/// apart, `n` samples long: (sums of products, energies of the stretches). The four sums run side
/// by side, each in order.
#[inline]
fn correlate4(a: &[f32], b: &[f32], n: usize, js: usize, gap: usize) -> ([f32; 4], [f32; 4]) {
    let (mut s, mut e) = ([0.0f32; 4], [0.0f32; 4]);
    for (a, b) in a[..n].iter().step_by(js).zip(b[..n + 3 * gap].windows(3 * gap + 1).step_by(js)) {
        for l in 0..4 {
            let q = b[l * gap];
            s[l] += a * q;
            e[l] += q * q;
        }
    }
    (s, e)
}

/// `x.floor()` as an integer (without SSE4.1 the library call costs more than all of this).
#[inline]
fn floor(x: f64) -> i64 {
    let i = x as i64;
    i - (i as f64 > x) as i64
}

/// `x.round()` as an integer.
#[inline]
fn round(x: f32) -> i64 {
    (x as f64 + 0.5f64.copysign(x as f64)) as i64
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
    /// splices put off because the waveforms matched badly (L2)
    retry: u32,
}

/// Where a varispeed jump goes, and the crossfade gains (old position, new position).
#[derive(Clone, Copy)]
struct Splice {
    pos: f64,
    g1: f32,
    g2: f32,
}

/// PSOLA state (transpose/formant).
struct Psola {
    out: Vec<f32>,
    wsum: Vec<f32>,
    hann: Vec<f32>,
    marks: VecDeque<(i64, f32)>,
    last_mark: i64,
    last_voiced: bool,
    /// first provisional mark (placed past the pitch curve for a grain that could not wait;
    /// placed again once the curve covers it), `i64::MAX` if none; the last confirmed mark
    prov_from: i64,
    /// earliest input sample at which the next mark / the next grain can be placed (0 = look; a
    /// new point on the pitch curve resets them)
    mark_due: i64,
    grain_due: i64,
    conf_mark: i64,
    conf_voiced: bool,
    next_syn: f64,
    syn_voiced: bool,
    locked: bool,
    off: f32,
    last_s: i64,
    last_a: i64,
    s1: f32,
    s2: f32,
    /// Level match on voiced parts (see `Tuner::level`): energy of the input at the output's
    /// analysis time and of the output, the gain, its weight (voiced 1, unvoiced 0), whether the
    /// output is voiced (looked up every `LEVEL_TICK` samples), voiced samples seen
    lv_in: f32,
    lv_out: f32,
    lv_gain: f32,
    lv_w: f32,
    lv_voiced: bool,
    lv_n: u32,
    lv_tick: u32,
    /// one-pole coefficients: energies, gain, voiced weight
    lv_c: f32,
    lv_gc: f32,
    lv_wc: f32,
}

/// How often the level match looks up whether the output is voiced (samples).
const LEVEL_TICK: u32 = 32;

pub struct Tuner {
    sr: f32,
    det: PitchDetector,
    model: Model,
    curve: Curve,
    inp: Ring,
    /// for the PSOLA output rings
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
    want_psola: bool,
    fade: f32,
    fade_step: f32,
    /// constant transposition (semitones) on top of the correction
    shift_semi: f32,
    /// input samples read per output sample inside a PSOLA grain (formant scale factor)
    formant: f32,
    /// REC mode (low latency, varispeed only): active and asked for
    live: bool,
    want_live: bool,
    /// REC mode: nominal and smallest read delay, latency
    d_live: f64,
    d_min_live: f64,
    lat_live: usize,
    /// output samples still to keep silent after a reset (until real input reaches the read position)
    hold: u32,
    /// weight of the PSOLA engine (0 = varispeed only, 1 = PSOLA only; in between both run)
    mix: f32,
    mix_step: f32,
    /// step of the coarse correlation searches (about one sample at 24 kHz)
    cs: usize,
    /// input time of the sample the last call emitted, and the pitch change applied to it (semitones)
    out_t: f64,
    out_semi: f32,
}

/// What the tune module emitted with the last sample (for pitched layers after it).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TuneOut {
    /// the emitted sample belongs to a voiced (pitched) part
    pub voiced: bool,
    /// target note (MIDI, tuning reference and transpose included), NaN if none
    pub target: f32,
    /// transpose contained in `target` (semitones)
    pub shift: f32,
    /// pitch of the emitted sample (MIDI, correction, transpose and reference included), NaN if unvoiced
    pub midi: f32,
    /// pitch period of the emitted sample in samples, the last known one while unvoiced
    pub period: f32,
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
        let lat_live = (LIVE_S * sr).round() as usize;
        let mut t = Self {
            sr,
            det,
            model: Model::new(sr, hop_s),
            curve: Curve::new(sr / 200.0),
            inp: Ring::new(size),
            mask: size - 1,
            n: 0,
            lat,
            d_nom: lat as f64,
            d_min: (look + TAPS) as f64,
            guard: (0.0015 * sr) as f64,
            p_max,
            uv_period: (sr * 0.004).round(),
            sinc: Sinc::new(),
            var: Vari { pos: 0.0, xf: false, xf_pos: 0.0, xf_i: 0, xf_len: 1, xf_rho: 0.0, s1: 0.0, s2: 0.0, glide: -1.0, coef: 1.0, tick: 0, retry: 0 },
            ps: Psola {
                out: vec![0.0; size],
                wsum: vec![0.0; size],
                hann,
                marks: VecDeque::with_capacity(1024),
                last_mark: 0,
                last_voiced: false,
                prov_from: i64::MAX,
                mark_due: 0,
                grain_due: 0,
                conf_mark: 0,
                conf_voiced: false,
                next_syn: 0.0,
                syn_voiced: false,
                locked: false,
                off: 0.0,
                last_s: 0,
                last_a: 0,
                s1: 0.0,
                s2: 0.0,
                lv_in: 0.0,
                lv_out: 0.0,
                lv_gain: 1.0,
                lv_w: 0.0,
                lv_voiced: false,
                lv_n: 0,
                lv_tick: 0,
                lv_c: 1.0 - (-1.0 / (0.05 * sr)).exp(),
                lv_gc: 1.0 - (-1.0 / (0.1 * sr)).exp(),
                lv_wc: 1.0 - (-1.0 / (0.005 * sr)).exp(),
            },
            want_psola: false,
            fade: 1.0,
            fade_step: 1.0 / (0.004 * sr),
            shift_semi: 0.0,
            formant: 1.0,
            live: false,
            want_live: false,
            d_live: lat_live as f64,
            d_min_live: (TAPS + (0.002 * sr) as usize) as f64,
            lat_live,
            hold: 0,
            mix: 0.0,
            mix_step: 1.0 / (0.010 * sr),
            cs: ((sr / 24000.0).round() as usize).max(1),
            out_t: 0.0,
            out_semi: 0.0,
        };
        t.start_engines(1);
        t
    }

    /// Latency in samples: 46 ms, or the REC-mode latency (~14 ms) as soon as REC mode is asked for
    /// (the switch itself follows within a 4 ms fade).
    pub fn latency(&self) -> usize {
        if self.want_live {
            self.lat_live
        } else {
            self.lat
        }
    }

    pub fn reset(&mut self) {
        self.inp.clear();
        self.det.reset();
        self.model.reset();
        self.curve.clear();
        self.live = self.want_live;
        self.model.set_live(self.live);
        self.mix = if self.want_psola && !self.live { 1.0 } else { 0.0 };
        // silent until real input reaches the read position, then a short fade-in (the fade
        // used to run over the cleared buffer and the input then started as a hard step)
        self.fade = 0.0;
        self.hold = self.latency() as u32;
        self.start_engines(self.n + 1);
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
        let formant = if f.abs() < 0.005 { 1.0 } else { 2f32.powf(f / 12.0) };
        if formant != self.formant {
            self.formant = formant;
            self.ps.grain_due = 0;
        }
        self.want_psola = self.shift_semi != 0.0 || self.formant != 1.0;
    }

    /// REC mode for monitoring while recording: ~14 ms latency instead of 46 ms. Each pitch is
    /// used as soon as it is measured (no look-ahead) and only the varispeed engine runs: Pitch
    /// moves the formants along, Formant is ignored. Switching fades out and in (4 ms each).
    pub fn set_live(&mut self, on: bool) {
        self.want_live = on;
    }

    /// Tuning reference in cents (-50..+50): moves the scale grid to A4 = 440 Hz * 2^(cents/1200),
    /// for the note decisions and the corrections (a beat tuned 30 cents flat gets a voice to match).
    pub fn set_reference(&mut self, cents: f32) {
        self.model.ref_semi = if cents.is_finite() { cents.clamp(-50.0, 50.0) / 100.0 } else { 0.0 };
    }

    /// (detected MIDI note on the tuning grid, applied correction in cents) for the GUI.
    pub fn display(&self) -> Option<(f32, f32)> {
        if self.model.voiced {
            let c = if self.mix > 0.5 { self.ps.s2 } else { self.var.s2 };
            Some((self.model.midi, c * 100.0))
        } else {
            None
        }
    }

    /// Pitch of the sample the last `process` call returned, at the input time it came from.
    pub fn output_info(&self) -> TuneOut {
        let cp = self.curve.at(self.out_t);
        let r = self.model.ref_semi;
        let shift = if self.live || self.mix > 0.5 { self.shift_semi } else { 0.0 };
        TuneOut {
            voiced: cp.voiced,
            target: cp.target + r + shift,
            shift,
            midi: if cp.voiced { cp.midi + r + self.out_semi } else { f32::NAN },
            period: cp.period * (-self.out_semi / 12.0).exp2(),
        }
    }

    /// A block, in place. `each` is called after every sample, while `output_info` describes it.
    pub fn process_block(&mut self, x: &mut [f32], mut each: impl FnMut(usize, &Self)) {
        // varispeed alone, nothing fading or switching: read four samples at a time
        let steady = self.mix <= 0.0 && (self.live || !self.want_psola) && self.want_live == self.live && self.hold == 0 && self.fade >= 1.0;
        for (i, x) in x.chunks_mut(4).enumerate() {
            if !steady || x.len() < 4 {
                for (k, x) in x.iter_mut().enumerate() {
                    *x = self.process(*x);
                    each(4 * i + k, self);
                }
                continue;
            }
            let (mut pos, mut old) = ([0.0; 4], [None; 4]);
            for (k, x) in x.iter().enumerate() {
                self.input(*x);
                (pos[k], old[k]) = self.varispeed();
                each(4 * i + k, self);
            }
            x.copy_from_slice(&self.sinc.read4(&self.inp, pos));
            for (x, old) in x.iter_mut().zip(old) {
                *x = self.splice(*x, old);
            }
        }
    }

    /// Takes the next input sample and keeps the correction curve going.
    #[inline]
    fn input(&mut self, x: f32) {
        self.n += 1;
        self.inp.set(self.n, x);
        if let Some(e) = self.det.push(x) {
            if let Some(pt) = self.model.push(e) {
                self.curve.push(pt);
                (self.ps.mark_due, self.ps.grain_due) = (0, 0);
            }
        }
    }

    pub fn process(&mut self, x: f32) -> f32 {
        self.input(x);
        if self.hold > 0 {
            // after a reset: nothing real to play yet (a REC switch can happen at once)
            self.hold -= 1;
            if self.want_live != self.live {
                self.switch_live();
            }
        } else if self.want_live != self.live {
            // REC mode switched (other latency): short fade out, then the other timing
            self.fade -= self.fade_step;
            if self.fade <= 0.0 {
                self.fade = 0.0;
                self.switch_live();
            }
        } else if self.fade < 1.0 {
            self.fade = (self.fade + self.fade_step).min(1.0);
        }
        // transpose/formant switched on or off: both engines run through a 10 ms crossfade
        // (same latency, so no gap and no restart click)
        let want = if self.want_psola && !self.live { 1.0 } else { 0.0 };
        if self.mix != want {
            if self.mix <= 0.0 {
                self.start_psola(self.n);
            } else if self.mix >= 1.0 {
                self.start_vari(self.n);
            }
            self.mix = if want > self.mix { (self.mix + self.mix_step).min(1.0) } else { (self.mix - self.mix_step).max(0.0) };
        }
        let y = if self.mix <= 0.0 {
            self.varispeed_now()
        } else if self.mix >= 1.0 {
            self.psola()
        } else {
            let (a, b) = (self.varispeed_now(), self.psola());
            let (g1, g2) = xfade(self.mix, 0.6);
            g1 * a + g2 * b
        };
        if self.fade < 1.0 {
            y * self.fade
        } else {
            y
        }
    }

    fn switch_live(&mut self) {
        self.live = self.want_live;
        self.model.set_live(self.live);
        self.mix = if self.want_psola && !self.live { 1.0 } else { 0.0 };
        self.start_engines(self.n);
    }

    /// (Re)starts the engine(s) in use so that the call that processes input sample `next`
    /// emits the input sample `next - latency`.
    fn start_engines(&mut self, next: i64) {
        if self.mix < 1.0 {
            self.start_vari(next);
        }
        if self.mix > 0.0 {
            self.start_psola(next);
        }
    }

    fn start_vari(&mut self, next: i64) {
        let start = next as f64 - if self.live { self.d_live } else { self.d_nom };
        let ct = self.curve.at(start).ct;
        let v = &mut self.var;
        v.pos = start;
        v.xf = false;
        v.s1 = ct;
        v.s2 = ct;
        v.glide = -1.0;
        v.tick = 0;
        v.retry = 0;
        self.out_t = start;
    }

    fn start_psola(&mut self, next: i64) {
        let start = next - self.lat as i64;
        let ct = self.curve.at(start as f64).ct;
        let p = &mut self.ps;
        p.out.iter_mut().for_each(|x| *x = 0.0);
        p.wsum.iter_mut().for_each(|x| *x = 0.0);
        p.marks.clear();
        p.last_mark = start - self.p_max as i64;
        p.last_voiced = false;
        p.prov_from = i64::MAX;
        (p.mark_due, p.grain_due) = (0, 0);
        p.conf_mark = p.last_mark;
        p.conf_voiced = false;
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

    fn varispeed_now(&mut self) -> f32 {
        let (pos, old) = self.varispeed();
        self.splice(self.sinc.read(&self.inp, pos), old)
    }

    /// Fades from `y` to the read position after a jump.
    #[inline]
    fn splice(&self, y: f32, to: Option<Splice>) -> f32 {
        match to {
            None => y,
            Some(s) => s.g1 * y + s.g2 * self.sinc.read(&self.inp, s.pos),
        }
    }

    /// Moves on by one sample; returns where to read it, and what it fades to while it jumps.
    #[inline]
    fn varispeed(&mut self) -> (f64, Option<Splice>) {
        let cp = self.curve.at(self.var.pos);
        let shift = if self.live { self.shift_semi } else { 0.0 };
        let v = &mut self.var;
        if cp.glide != v.glide {
            v.glide = cp.glide;
            v.coef = glide_coef(cp.glide, self.sr, 1.0);
        }
        v.s1 += v.coef * (cp.ct - v.s1);
        v.s2 += v.coef * (v.s1 - v.s2);
        // dead band with a knee: in-tune material passes bit-exactly and the read position stays
        // put (below 1 cent), and no correction comes out a cent short (1-2 cents ramp in)
        let a = v.s2.abs();
        let c = if a < 0.01 { 0.0 } else if a < 0.02 { 2.0 * (a - 0.01) } else { a };
        let semi = c.copysign(v.s2) + shift;
        let ratio = if semi == 0.0 { 1.0 } else { (semi * (1.0 / 12.0)).exp2() as f64 };
        if self.mix <= 0.5 {
            self.out_t = v.pos;
            self.out_semi = semi;
        }
        let pos = v.pos;
        let mut to = None;
        v.pos += ratio;
        if v.xf {
            let u = (v.xf_i as f32 + 0.5) / v.xf_len as f32;
            let (g1, g2) = xfade(u, v.xf_rho);
            to = Some(Splice { pos: v.xf_pos, g1, g2 });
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
        (pos, to)
    }

    /// Keeps the read position near the nominal delay: jumps by whole periods when it drifts.
    fn vari_check(&mut self, period: f32, voiced: bool) {
        let sr = self.sr as f64;
        let pos = self.var.pos;
        let (d_nom, d_min, f_lo) = if self.live { (self.d_live, self.d_min_live, LIVE_MIN_FREQ) } else { (self.d_nom, self.d_min, MIN_FREQ) };
        // delay of the sample the next call reads
        let now = (self.n + 1) as f64;
        let d = now - pos;
        let per = (period as f64).clamp(sr / MAX_FREQ as f64, sr / f_lo as f64);
        // REC mode jumps by one period (it has little room), otherwise by about 10 ms
        let j = if self.live { per } else { (JUMP_S * sr / per).round().max(1.0) * per };
        let lo = (d_nom - 0.5 * j - self.guard).max(d_min);
        let hi = d_nom + 0.5 * j + self.guard;
        let to = if d < lo {
            // reading faster than the input arrives (pitch up): jump back
            Some(pos - j)
        } else if d > hi && d - j >= d_min {
            // reading slower (pitch down): jump ahead
            Some(pos + j)
        } else {
            None
        };
        if let Some(to) = to {
            // wherever the best match lies, the delay after the jump stays within [lo, hi]
            let (p2, rho) = self.best_match(pos, to, per, (now - hi).ceil() as i64, (now - lo).floor() as i64);
            // a bad match on a voiced sound: try again a little later while there is room
            let room = if d < lo { d > (lo - self.guard).max(d_min + 32.0) } else { d < hi + self.guard };
            if voiced && rho < 0.5 && self.var.retry < 4 && room {
                self.var.retry += 1;
                return;
            }
            let v = &mut self.var;
            v.retry = 0;
            v.xf = true;
            v.xf_pos = p2;
            v.xf_i = 0;
            v.xf_len = (1.5 * per).clamp(0.003 * sr, 0.010 * sr) as u32;
            v.xf_rho = rho;
        } else if !voiced && (d - d_nom).abs() > 0.0005 * sr {
            // in silence, go back to the exact nominal timing (all the audio the crossfade
            // touches has to be silent, not just the part around the read position)
            let tgt = now - d_nom;
            let xf = (0.004 * sr).round();
            if self.quiet(pos.min(tgt) - xf, pos.max(tgt) + 2.0 * xf) {
                let v = &mut self.var;
                v.xf = true;
                v.xf_pos = tgt;
                v.xf_i = 0;
                v.xf_len = xf as u32;
                v.xf_rho = 0.0;
            }
        }
    }

    /// Whether the input between positions `a` and `b` (at most up to the newest sample) is silent.
    fn quiet(&self, a: f64, b: f64) -> bool {
        let (a, b) = (a.floor() as i64, (b.ceil() as i64).min(self.n));
        let step = self.cs as i64;
        let limit = 1e-7 * ((b - a).max(0) / step + 1) as f32;
        let mut e = 0.0f32;
        let mut i = a;
        while i <= b {
            let v = self.inp.get(i);
            e += v * v;
            if e > limit {
                return false;
            }
            i += step;
        }
        true
    }

    /// Position near `to` (within half a period, and within `o_min..=o_max`) whose waveform
    /// matches the one at `from` best, with the same fractional part; plus the normalised
    /// correlation there. A coarse search in steps of about one sample at 24 kHz, then a fine one
    /// around its best, so the cost does not grow with the sample rate.
    fn best_match(&self, from: f64, to: f64, per: f64, o_min: i64, o_max: i64) -> (f64, f32) {
        let fb = from.floor();
        let frac = from - fb;
        let t0 = to.floor() as i64;
        let r = ((0.5 * per) as i64).max(1);
        let (lo, hi) = ((t0 - r).max(o_min), (t0 + r).min(o_max));
        if lo > hi {
            return (t0.clamp(o_min, o_max.max(o_min)) as f64 + frac, 0.0);
        }
        let win = (per as i64).clamp(48, (0.008 * self.sr) as i64);
        // the compared stretches end at the newest input sample at the latest (REC mode)
        let back = (hi + win - self.n).max(0);
        let b = fb as i64 - back;
        let a = self.inp.from(b, win as usize);
        // best of the offsets `from..=to` in steps of `gap`, looking at every `js`-th sample, with
        // a slight preference for the plain whole-period jump: (offset, score, correlation)
        let search = |from: i64, to: i64, gap: usize, js: usize| {
            let e1 = a.iter().step_by(js).fold(0.0f32, |e, a| e + a * a);
            let mut best = (t0.clamp(lo, hi), f32::MIN, 0.0f32);
            let mut at = (from..=to).step_by(gap);
            while let Some(o) = at.next() {
                let x = self.inp.from(o - back, win as usize + 3 * gap);
                let (c, e2) = correlate4(a, x, win as usize, js, gap);
                for (l, o) in std::iter::once(o).chain(at.by_ref()).take(4).enumerate() {
                    let rho = c[l] / (e1 * e2[l]).sqrt().max(1e-12);
                    let s = rho - 0.05 * (o - t0).abs() as f32 / r as f32;
                    if s > best.1 {
                        best = (o, s, rho);
                    }
                }
            }
            best
        };
        let cs = self.cs;
        let mut best = search(lo, hi, cs, cs);
        if cs > 1 {
            let c0 = best.0;
            let fine = search((c0 - cs as i64 + 1).max(lo), (c0 + cs as i64 - 1).min(hi), 1, (cs / 2).max(1));
            best = if fine.1 > f32::MIN { fine } else { best };
        }
        (best.0 as f64 + frac, best.2)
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
    /// (consistent marks = no roughness when grains are re-spaced). Marks are only placed where
    /// the pitch curve already knows the pitch (placed with an older pitch, the first 20-35 ms of
    /// every onset and leap got wrong marks); `extend_marks` places provisional ones beyond that for
    /// grains that cannot wait, and those are placed again once the curve covers them.
    fn place_marks(&mut self) {
        if self.n < self.ps.mark_due {
            return;
        }
        let newest = self.curve.newest_t();
        if self.ps.prov_from as f64 <= newest {
            let p = &mut self.ps;
            while p.marks.back().is_some_and(|m| m.0 >= p.prov_from) {
                p.marks.pop_back();
            }
            p.prov_from = i64::MAX;
            p.last_mark = p.conf_mark;
            p.last_voiced = p.conf_voiced;
        }
        // a few correlation searches per call at most (a restart needs several marks at once)
        let mut searches = 0;
        self.ps.mark_due = loop {
            match self.next_mark(newest, searches < 3) {
                Ok(m) => {
                    searches += m.2 as usize;
                    self.push_mark(m, false);
                }
                Err(due) => break due,
            }
        };
    }

    /// Provisional marks up to `until`, with the newest pitch known.
    fn extend_marks(&mut self, until: i64) {
        while self.ps.last_mark < until {
            let Ok(m) = self.next_mark(f64::INFINITY, true) else { break };
            if self.ps.prov_from == i64::MAX {
                self.ps.prov_from = m.0;
            }
            self.push_mark(m, true);
            self.ps.mark_due = 0;
        }
    }

    fn push_mark(&mut self, (pos, step, voiced): (i64, f32, bool), provisional: bool) {
        let p = &mut self.ps;
        p.marks.push_back((pos, step));
        p.last_mark = pos;
        p.last_voiced = voiced;
        if !provisional {
            p.conf_mark = pos;
            p.conf_voiced = voiced;
        }
        if p.marks.len() > 800 {
            p.marks.pop_front();
        }
    }

    /// The mark after the last one: (position, spacing, voiced). Err if it would lie past `limit`
    /// (input time) or too close to the newest input: the input sample from which on there is
    /// enough. `search` = align by correlation.
    fn next_mark(&self, limit: f64, search: bool) -> Result<(i64, f32, bool), i64> {
        let lm = self.ps.last_mark;
        let per = |q: &Point| q.period.clamp(self.sr / MAX_FREQ, self.p_max);
        let cp = self.curve.at(lm as f64);
        let mut step = if cp.voiced { per(&cp) } else { self.uv_period };
        let mut exp = lm + step.round() as i64;
        let check = |exp: i64, step: f32| {
            let need = exp + (step * 1.5) as i64 + 4;
            if exp as f64 > limit {
                Err(i64::MAX)
            } else if need > self.n {
                Err(need)
            } else {
                Ok(())
            }
        };
        check(exp, step)?;
        if !cp.voiced {
            return Ok((exp, step, false));
        }
        // the pitch may change before the next mark: take the mean period over the span and
        // search wider after a big change (a leap restarts the marks at a peak)
        let mut r = 0.2 * step;
        let mut fresh = !self.ps.last_voiced;
        let c2 = self.curve.at(exp as f64);
        if c2.voiced {
            let (p1, p2) = (step, per(&c2));
            if (p2 / p1 - 1.0).abs() > 0.03 {
                step = 0.5 * (p1 + p2);
                exp = lm + step.round() as i64;
                r = r.max(0.6 * (p2 - p1).abs());
                fresh |= (p2 / p1).ln().abs() > 0.22;
                check(exp, step)?;
            }
        }
        let pos = if fresh || !search { self.peak_near(exp, step) } else { self.align_mark(lm, exp, step, r) };
        Ok((pos.max(lm + (step * 0.5) as i64), step, true))
    }

    fn peak_near(&self, c: i64, step: f32) -> i64 {
        let r = (step * 0.5) as i64;
        let mut best = (c, f32::MIN);
        for p in c - r..=c + r {
            let v = self.inp.get(p).abs();
            if v > best.1 {
                best = (p, v);
            }
        }
        best.0
    }

    /// Position within `r` of `exp` whose waveform matches the one around `prev` best (coarse
    /// search in steps of about one sample at 24 kHz, then a fine one).
    fn align_mark(&self, prev: i64, exp: i64, step: f32, r: f32) -> i64 {
        let h = ((step * 0.5) as i64).max(8);
        let r = (r as i64).max(2);
        let a = self.inp.from(prev - h, 2 * h as usize);
        // best of the positions `from..=to` in steps of `gap`, looking at every `js`-th sample
        let search = |from: i64, to: i64, gap: usize, js: usize| {
            let mut best = (exp, f32::MIN);
            let mut at = (from..=to).step_by(gap);
            while let Some(c) = at.next() {
                let b = self.inp.from(c - h, 2 * h as usize + 3 * gap);
                let (s, e) = correlate4(a, b, 2 * h as usize, js, gap);
                for (l, c) in std::iter::once(c).chain(at.by_ref()).take(4).enumerate() {
                    let s = s[l] / e[l].sqrt().max(1e-9);
                    if s > best.1 {
                        best = (c, s);
                    }
                }
            }
            best.0
        };
        let cs = self.cs;
        let c = search(exp - r, exp + r, cs, cs);
        if cs > 1 {
            search((c - cs as i64 + 1).max(exp - r), (c + cs as i64 - 1).min(exp + r), 1, (cs / 2).max(1))
        } else {
            c
        }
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

    /// One grain: input around `a` (half length `half`), windowed, written around `s`. `ratio`
    /// is the pitch change of a re-spaced grain (0 for grains that keep their spacing).
    ///
    /// A grain lasts two periods of the slower of input (formant-scaled) and output. It used to
    /// last two input periods also when the pitch went up: up to 2 x ratio / formant grains then
    /// overlapped, and the new harmonics read the grain spectrum almost a harmonic away from the
    /// voice's fundamental, where a 2-period window has nearly nothing (pitch +7 with formant -4:
    /// 1.9 x f0, about -15 dB on a high voice; +12: -16 dB).
    fn add_grain(&mut self, s: i64, a: i64, half: f32, ratio: f32) {
        let half = half.max(16.0);
        let f = self.formant;
        let out_half = if f != 1.0 || ratio > 1.0 { (half / f.max(ratio)).max(8.0) } else { half };
        let h = out_half as i64;
        // never write into already emitted output
        let first = (self.n - self.lat as i64 + 1 - s).max(-h);
        for k in (first..=h).step_by(4) {
            let src = if f == 1.0 {
                std::array::from_fn(|i| self.inp.get(a + k + i as i64))
            } else {
                // grain read faster (formants up) or slower (formants down) than it is written;
                // the grain spacing still sets the pitch, so pitch and formants move independently
                self.sinc.read4(&self.inp, std::array::from_fn(|i| a as f64 + ((k + i as i64) as f32 * f) as f64))
            };
            for (k, src) in (k..=h).zip(src) {
                let w = self.window(k as f32, out_half);
                let idx = ((s + k) as usize) & self.mask;
                self.ps.out[idx] += src * w;
                self.ps.wsum[idx] += w;
            }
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
        // a grain may read this far past its centre + half length (interpolator taps)
        let margin = TAPS as i64 / 2 + 2;
        while n >= self.ps.grain_due {
            let s = self.ps.next_syn.round() as i64;
            let at = s - round(self.ps.off);
            let cp = self.curve.at(at as f64);
            // wait for the pitch at this time unless the grain is about to be played
            let reach = (cp.period.max(self.uv_period) * 1.6 / self.formant.min(1.0)) as i64;
            let due = s - reach <= read + 1;
            if at as f64 > self.curve.newest_t() && !due {
                self.ps.grain_due = s - reach - 1 + self.lat as i64;
                break;
            }
            if cp.voiced {
                let period = cp.period.clamp(self.sr / MAX_FREQ, self.p_max);
                if !self.ps.syn_voiced {
                    // entering a voiced region: align the synthesis grid to a pitch mark
                    if self.ps.last_mark < at {
                        if !due {
                            break;
                        }
                        self.extend_marks(at + (period * 0.5) as i64);
                    }
                    let off = self.ps.off;
                    let Some((a0, _)) = self.nearest_mark(at) else { break };
                    let p = &mut self.ps;
                    p.next_syn = a0 as f64 + off as f64;
                    p.last_a = a0 - 1;
                    p.last_s = p.last_a + round(off);
                    p.syn_voiced = true;
                    p.locked = false;
                }
                let ratio = self.grain_ratio(at, period);
                if (ratio - 1.0).abs() < 1e-4 {
                    // no pitch change (formant only): walk the marks one by one, no time warp
                    if !self.ps.locked {
                        self.ps.off = (self.ps.last_s - self.ps.last_a) as f32;
                        self.ps.locked = true;
                    }
                    let mut next = self.mark_after(self.ps.last_a);
                    if next.is_none() && due {
                        self.extend_marks(self.ps.last_a + (period * 1.5) as i64);
                        next = self.mark_after(self.ps.last_a);
                    }
                    let Some((a, per)) = next else { break };
                    let s = a + round(self.ps.off);
                    if a + per.ceil() as i64 + margin > n {
                        break;
                    }
                    self.add_grain(s, a, per, 0.0);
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
                    let t = s - round(self.ps.off);
                    if self.ps.last_mark < t + (period * 0.5) as i64 {
                        if !due {
                            break;
                        }
                        // due: provisional marks past the pitch curve (placed again later)
                        self.extend_marks(t + (period * 0.5) as i64);
                    }
                    let Some((a, spacing)) = self.nearest_mark(t) else { break };
                    if a + spacing.ceil() as i64 + margin > n {
                        break;
                    }
                    self.add_grain(s, a, spacing, ratio);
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
                let a = s - round(self.ps.off);
                if a + per as i64 + margin > n {
                    break;
                }
                let _ = self.grain_ratio(a, per);
                self.add_grain(s, a, per, 0.0);
                // slowly return to zero offset (tiny, inaudible time warp on noise/silence)
                let p = &mut self.ps;
                let step = 0.2 * per;
                p.off -= p.off.clamp(-step, step);
                p.next_syn += per as f64;
            }
        }
        if self.mix > 0.5 {
            self.out_t = (read - round(self.ps.off)) as f64;
            self.out_semi = self.ps.s2 + self.shift_semi;
        }
        // emit the sample `lat` behind the input
        let r = (read as usize) & self.mask;
        let p = &mut self.ps;
        let ws = p.wsum[r];
        let y = if ws > 0.25 { p.out[r] / ws } else { p.out[r] * 4.0 };
        p.out[r] = 0.0;
        p.wsum[r] = 0.0;
        self.level(y, read - round(self.ps.off))
    }

    /// Keeps the PSOLA output of voiced parts at the input's level. Re-spaced grains sample the
    /// voice's spectrum at the new harmonics, so the level moves with the harmonics: a lowered
    /// pitch leaves dips between the grains (up to -3.5 dB at -12 with formant +5), a voice whose
    /// formant falls between its harmonics gets quieter. Both energies are measured on the same
    /// time base (`t_in` = input time of the emitted sample), so the gain only follows the slow
    /// ratio of the two; unvoiced parts (grains not re-spaced) keep their level and freeze it.
    fn level(&mut self, y: f32, t_in: i64) -> f32 {
        let p = &mut self.ps;
        if p.lv_tick == 0 {
            p.lv_voiced = self.curve.at(t_in as f64).voiced;
        }
        p.lv_tick = (p.lv_tick + 1) % LEVEL_TICK;
        if p.lv_voiced {
            let x = self.inp.get(t_in);
            p.lv_in += (x * x - p.lv_in) * p.lv_c;
            p.lv_out += (y * y - p.lv_out) * p.lv_c;
            p.lv_n = p.lv_n.saturating_add(1);
            // after 20 ms of voice the energies mean something; not on silence
            if p.lv_n as f32 > 0.02 * self.sr && p.lv_in > 1e-9 && p.lv_out > 1e-12 {
                let g = (p.lv_in / p.lv_out).sqrt().clamp(0.5, 4.0);
                p.lv_gain += (g - p.lv_gain) * p.lv_gc;
            }
        }
        p.lv_w += (if p.lv_voiced { 1.0 } else { 0.0 } - p.lv_w) * p.lv_wc;
        y * (1.0 + (p.lv_gain - 1.0) * p.lv_w)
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
    fn pitch_and_formant_keep_the_level() {
        // Grains two analysis periods long, overlapped at the shorter period of a raised pitch,
        // read the voice's spectrum almost a harmonic away from its fundamental: pitch +7 with
        // formant -4 came out ~15 dB quieter on a high voice, +12 ~16 dB.
        let sr = 48000.0;
        let rms = |v: &[f32]| (v[36000..].iter().map(|s| s * s).sum::<f32>() / v[36000..].len() as f32).sqrt();
        let mut worst = (0.0f32, String::new());
        // where the grains themselves lost the voice (pitch up), the level match only trims
        let mut most = (1.0f32, String::new());
        for f0 in [110.0f32, 196.0, 330.0] {
            let x = vowel(sr, f0, 1000.0, 72000);
            let r0 = rms(&x);
            for p in [-12.0f32, -7.0, -4.0, 0.0, 4.0, 7.0, 12.0] {
                for fm in [-6.0f32, -4.0, -2.0, 0.0, 2.0, 4.0, 6.0] {
                    let mut t = Tuner::new(sr);
                    t.set_params(0, 0, 0.0, 0.0);
                    t.set_shift(p, fm);
                    t.reset();
                    let mut gain = 1.0f32;
                    let y: Vec<f32> = x.iter().map(|&v| (t.process(v), gain = gain.max(t.ps.lv_gain)).0).collect();
                    let db = 20.0 * (rms(&y) / r0).log10();
                    let at = format!("f0 {f0} Hz, pitch {p:+}, formant {fm:+}");
                    if db.abs() > worst.0.abs() {
                        worst = (db, at.clone());
                    }
                    if p > 0.0 && gain > most.0 {
                        most = (gain, at);
                    }
                }
            }
        }
        eprintln!("largest level change: {:+.2} dB at {}; largest level match with pitch up {:+.1} dB at {}", worst.0, worst.1, 20.0 * most.0.log10(), most.1);
        assert!(worst.0.abs() < 2.0, "level changed by {:+.1} dB at {}", worst.0, worst.1);
        assert!(most.0 < 2.0, "the grains lose {:+.1} dB at {}", 20.0 * most.0.log10(), most.1);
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

    /// Worst |pitch - note| (with its time) of the tracked output between `from` and `to` seconds,
    /// and how many estimates that covers.
    fn worst_off(sr: f32, y: &[f32], from: f32, to: f32, note: f32) -> (f32, f32, usize) {
        let v: Vec<(f32, f32)> = track(sr, y)
            .iter()
            .filter(|(time, _)| (from..to).contains(&(*time as f32 / sr)))
            .map(|&(time, m)| (time as f32 / sr, (m - note).abs()))
            .collect();
        let w = v.iter().fold((0.0f32, 0.0f32), |w, &(s, d)| if d > w.1 { (s, d) } else { w });
        (w.0, w.1, v.len())
    }

    #[test]
    fn psola_follows_onsets_and_leaps() {
        // silence, A3, then up a fifth to E4, transposed +4 st: the first periods after the onset
        // and after the leap must already have the new pitch (marks placed with the pitch of
        // 20-35 ms earlier gave a chirp/buzz there)
        for sr in [44100.0f32, 48000.0] {
            let (on, leap, end) = (0.3f32, 0.7f32, 1.1f32);
            let mut x = voice_curve(sr, |t| if t < leap { 57.0 } else { 64.0 }, (sr * end) as usize);
            x[..(sr * on) as usize].iter_mut().for_each(|v| *v = 0.0);
            let mut t = Tuner::new(sr);
            t.set_params(0, 0, 0.0, 0.0);
            t.set_shift(4.0, 0.0);
            t.reset();
            let y = aligned(&mut t, &x);
            for (start, stop, note) in [(on, leap, 61.0f32), (leap, end - 0.03, 68.0)] {
                let (at, off, n) = worst_off(sr, &y, start + 0.012, stop, note);
                let (_, _, early) = worst_off(sr, &y, start + 0.012, start + 0.04, note);
                assert!(off < 0.3 && early >= 5, "{sr}: after {start} s: {off:.2} st off at {at:.3} s ({early} early of {n} estimates)");
            }
        }
    }

    #[test]
    fn glide_after_a_held_vibrato_note_is_followed() {
        // A3 (+15 c) held 0.8 s with a 5.5 Hz ±25 c vibrato, then a 110 ms glide up to B3 (55 ms
        // per semitone): hard tune must take the new note when the voice arrives, not drag it back
        // to A3 until the note centre has moved over
        let sr = 48000.0;
        let (g0, gl) = (0.8f32, 0.11f32);
        let curve = move |t: f32| 57.15 + 2.0 * ((t - g0) / gl).clamp(0.0, 1.0) + 0.25 * (std::f32::consts::TAU * 5.5 * t).sin();
        let x = voice_curve(sr, curve, (sr * 1.4) as usize);
        let mut t = Tuner::new(sr);
        t.set_params(0, 1, 0.0, 1.0); // C major: A3 -> B3
        let y = aligned(&mut t, &x);
        let arrive = g0 + gl;
        let (at, off, n) = worst_off(sr, &y, arrive + 0.045, 1.38, 59.0);
        assert!(n > 50 && off < 0.15, "B3 at {at:.3} s still {off:.2} st off ({n} estimates)");
    }

    #[test]
    fn humanize_corrects_a_new_note_at_once() {
        // A3 +30 c held 0.8 s, then a quick step to B3 -20 c: the new note gets the fast retune
        // (the slow Humanize glide is for notes that are held), not the previous note's glide
        let sr = 48000.0;
        let step = 0.8f32;
        let x = voice_curve(sr, move |t| 57.3 + 1.5 * smoothstep(step, step + 0.02, t), (sr * 1.4) as usize);
        let mut t = Tuner::new(sr);
        t.set_params(0, 1, 0.0, 1.0);
        t.set_humanize(1.0, 0.0);
        let y = aligned(&mut t, &x);
        let (at, off, n) = worst_off(sr, &y, step + 0.05, step + 0.55, 59.0);
        assert!(n > 50 && off < 0.12, "B3 at {at:.3} s still {off:.2} st off ({n} estimates)");
    }

    #[test]
    fn flex_pulls_a_held_vibrato_note_evenly() {
        // a held note 15 c sharp with a ±30 c vibrato: at Flex 100 % the pull must not switch on
        // and off with every swing of the vibrato (stair-stepped warble)
        let sr = 48000.0;
        let x = voice_curve(sr, |t| 57.15 + 0.3 * (std::f32::consts::TAU * 5.5 * t).sin(), (sr * 1.6) as usize);
        let mut t = Tuner::new(sr);
        t.set_params(0, 0, 0.0, 1.0);
        t.set_humanize(0.0, 1.0);
        let y = aligned(&mut t, &x);
        let v: Vec<f32> = track(sr, &y).iter().filter(|(time, _)| (0.6..1.5).contains(&(*time / sr as f64))).map(|p| p.1).collect();
        let mean = v.iter().sum::<f32>() / v.len() as f32;
        let sd = (v.iter().map(|m| (m - mean).powi(2)).sum::<f32>() / v.len() as f32).sqrt();
        assert!((mean - 57.0).abs() < 0.05 && sd < 0.06, "mean {mean:.3}, spread {sd:.3}");
    }

    /// Feeds the model one clear estimate per hop of the pitch curve `midi(frame)`; returns the
    /// curve points with the input pitch of their frame.
    fn model_run(m: &mut Model, sr: f32, frames: usize, midi: impl Fn(usize) -> f32) -> Vec<(Point, f32)> {
        let hop = m.hop_s;
        let mut out = Vec::new();
        for k in 0..frames {
            let f = 440.0 * 2f32.powf((midi(k) - 69.0) / 12.0);
            let e = PitchEstimate { freq: f, clarity: 0.95, rms: 0.05, time: (k as f32 * hop * sr) as f64 };
            if let Some(p) = m.push(e) {
                let kk = (p.t / (hop * sr) as f64).round() as usize;
                out.push((p, midi(kk)));
            }
        }
        out
    }

    fn test_model(sr: f32, scale: usize, flex: f32) -> Model {
        let mut m = Model::new(sr, PitchDetector::new(sr).hop_seconds());
        m.mask = scale_mask(scale);
        m.retune_s = 0.0;
        m.flex = flex;
        m
    }

    #[test]
    fn octave_glitch_does_not_freeze_the_note() {
        // one estimate an octave up on a held A3 must not count as a ±12 st vibrato that blocks
        // the step to B3 that follows
        let sr = 48000.0;
        let mut m = test_model(sr, 1, 0.0);
        let hop = m.hop_s;
        let (glitch, step) = ((0.6 / hop) as usize, (0.8 / hop) as usize);
        let vib = move |k: usize| 0.2 * (std::f32::consts::TAU * 5.5 * k as f32 * hop).sin();
        let pts = model_run(&mut m, sr, (1.2 / hop) as usize, |k| {
            if k == glitch {
                69.1
            } else if k < step {
                57.1 + vib(k)
            } else {
                59.1 + vib(k)
            }
        });
        for (p, midi) in &pts {
            let k = (p.t / (hop * sr) as f64).round() as usize;
            let want = if k < step { 57.0 } else { 59.0 };
            if k != glitch && (k < step || k > step + 2) {
                assert!((midi + p.ct - want).abs() < 0.01, "frame {k}: pitch {midi:.2} corrected by {:.2}, want {want}", p.ct);
            }
        }
    }

    #[test]
    fn flex_ignores_detector_jitter() {
        // a steady note 10 c sharp with ±15 c of estimate jitter: at Flex 100 % the pull must stay
        // on (raw 5 ms differences read the jitter as fast movement and dropped it at random)
        let sr = 48000.0;
        let mut m = test_model(sr, 0, 1.0);
        let mut rng = super::super::util::Rng::new(3);
        let jit: Vec<f32> = (0..400).map(|_| 0.3 * (rng.next_f32() - 0.5)).collect();
        let pts = model_run(&mut m, sr, 400, |k| 57.1 + jit[k]);
        let late: Vec<&(Point, f32)> = pts.iter().filter(|(p, _)| p.t > 0.3 * sr as f64).collect();
        let full = late.iter().filter(|(p, midi)| (midi + p.ct - 57.0).abs() < 0.02).count();
        assert!(full * 100 >= late.len() * 95, "only {full} of {} estimates fully corrected", late.len());
    }

    #[test]
    fn rec_mode_is_fast_and_still_corrects() {
        for sr in [44100.0f32, 48000.0, 96000.0] {
            let mut t = Tuner::new(sr);
            t.set_live(true);
            assert!(t.latency() as f32 / sr <= 0.016, "{sr}: REC latency {} ms", t.latency() as f32 / sr * 1000.0);
            // the reported latency is the real one: zero amount passes the input through exactly
            t.set_params(0, 0, 0.0, 0.0);
            t.reset();
            let x = voice_like(sr, 233.0, (sr * 0.5) as usize);
            let mut y: Vec<f32> = x.iter().chain(std::iter::repeat_n(&0.0, t.latency())).map(|&v| t.process(v)).collect();
            y.drain(..t.latency());
            let n0 = (sr * 0.1) as usize;
            assert!(x[n0..].iter().zip(&y[n0..]).all(|(a, b)| a == b), "{sr}: REC output is not the input delayed by latency()");
            // a sharp note is corrected
            let mut t = Tuner::new(sr);
            t.set_live(true);
            t.set_params(0, 0, 0.0, 1.0);
            t.reset();
            let x = voice_like(sr, 220.0 * 2f32.powf(35.0 / 1200.0), (sr * 1.5) as usize);
            let y = run(&mut t, &x);
            let cents = 1200.0 * (measure(sr, &y[(sr * 0.5) as usize..]) / 220.0).log2();
            assert!(cents.abs() < 5.0, "{sr}: REC output {cents:+.1} cents off A3");
        }
        // transpose works in REC mode too (varispeed, formants move along)
        let sr = 48000.0;
        let mut t = Tuner::new(sr);
        t.set_live(true);
        t.set_params(0, 0, 0.0, 0.0);
        t.set_shift(3.0, -2.0);
        t.reset();
        let x = voice_like(sr, 220.0, 96000);
        let y = run(&mut t, &x);
        let want = 220.0 * 2f32.powf(3.0 / 12.0);
        let cents = 1200.0 * (measure(sr, &y[48000..]) / want).log2();
        assert!(cents.abs() < 15.0, "REC +3 st: {cents:+.1} cents off");
        let h = harmonic_share(sr, &y, want);
        assert!(h > 0.99, "REC +3 st: harmonic share {h:.4}");
    }

    #[test]
    fn toggling_rec_mode_is_safe() {
        let sr = 48000.0;
        let x = voice_curve(sr, |t| 57.3 + 2.0 * (t * 2.0).floor() % 3.0, (sr * 2.5) as usize);
        for shift in [0.0f32, 4.0] {
            let mut t = Tuner::new(sr);
            t.set_params(0, 1, 10.0, 1.0);
            t.set_shift(shift, 0.0);
            let mut y = Vec::new();
            for (i, &v) in x.iter().enumerate() {
                if i % 12000 == 0 {
                    t.set_live((i / 12000) % 2 == 1);
                    assert_eq!(t.latency(), if (i / 12000) % 2 == 1 { (0.014 * sr) as usize } else { t.lat });
                }
                y.push(t.process(v));
            }
            assert!(y.iter().all(|v| v.is_finite() && v.abs() < 1.0), "shift {shift}: blow-up");
            let rms = |s: &[f32]| (s.iter().map(|v| v * v).sum::<f32>() / s.len() as f32).sqrt();
            let (a, b) = (rms(&y[30000..34000]), rms(&y[42000..46000]));
            assert!(a > 0.05 && b > 0.05, "shift {shift}: levels {a} {b}");
        }
    }

    #[test]
    fn reference_moves_the_scale_grid() {
        // a beat tuned 30 cents flat: a voice in tune with it stays, a voice at A = 440 Hz moves
        let sr = 48000.0;
        for (f_in, want) in [(220.0 * 2f32.powf(-30.0 / 1200.0), -30.0f32), (220.0, -30.0), (220.0 * 2f32.powf(-55.0 / 1200.0), -30.0)] {
            let mut t = Tuner::new(sr);
            t.set_params(0, 0, 0.0, 1.0);
            t.set_reference(-30.0);
            let y = run(&mut t, &voice_like(sr, f_in, 72000));
            let cents = 1200.0 * (measure(sr, &y[24000..]) / 220.0).log2();
            assert!((cents - want).abs() < 3.0, "{f_in:.1} Hz: output at {cents:+.1} c, want {want:+.0} c");
            let (note, corr) = t.display().unwrap();
            assert!((note - 57.0 - (1200.0 * (f_in / 220.0).log2() + 30.0) / 100.0).abs() < 0.05, "display {note:.3}");
            assert!(corr.is_finite());
        }
        let mut t = Tuner::new(sr);
        t.set_reference(f32::NAN);
        t.set_reference(80.0);
        assert!((t.model.ref_semi - 0.5).abs() < 1e-6);
    }

    #[test]
    fn output_info_describes_the_emitted_sample() {
        let sr = 48000.0;
        let x = voice_like(sr, 220.0 * 2f32.powf(35.0 / 1200.0), 72000);
        for (shift, live) in [(0.0f32, false), (5.0, false), (3.0, true)] {
            let mut t = Tuner::new(sr);
            t.set_params(0, 1, 0.0, 1.0);
            t.set_shift(shift, 0.0);
            t.set_live(live);
            t.reset();
            let mut infos = Vec::new();
            let y: Vec<f32> = x
                .iter()
                .map(|&v| {
                    let o = t.process(v);
                    infos.push(t.output_info());
                    o
                })
                .collect();
            let want = 57.0 + shift;
            let f_out = measure(sr, &y[36000..]);
            for o in &infos[40000..] {
                assert!(o.voiced && o.target == want, "{shift}/{live}: {o:?}");
                assert!((o.midi - want).abs() < 0.05, "{shift}/{live}: midi {:.3}, want {want}", o.midi);
                assert!((o.period / (sr / f_out) - 1.0).abs() < 0.01, "{shift}/{live}: period {:.2}, output has {:.2}", o.period, sr / f_out);
            }
        }
        // silence: unvoiced, no target, the period stays the last one
        let mut t = Tuner::new(sr);
        run(&mut t, &vec![0.0; 9600]);
        let o = t.output_info();
        assert!(!o.voiced && o.target.is_nan() && o.midi.is_nan() && o.period > 0.0, "{o:?}");
    }

    #[test]
    fn reset_mid_signal_fades_in_without_a_step() {
        // Tune switched on while the music plays (the host resets it): the output stays silent
        // until real input reaches the read position, then fades in; no hard step 46 ms later
        let sr = 48000.0;
        let x = voice_like(sr, 220.0, 48000);
        for shift in [0.0f32, 3.0] {
            let mut t = Tuner::new(sr);
            t.set_params(0, 0, 10.0, 1.0);
            t.set_shift(shift, 0.0);
            run(&mut t, &x[..12000]);
            t.reset();
            let y = run(&mut t, &x[12000..]);
            let lat = t.latency();
            assert!(y[..lat].iter().all(|&v| v == 0.0), "{shift}: sound before the buffered input");
            let ramp = (0.004 * sr) as usize;
            let peak = x.iter().fold(0.0f32, |m, v| m.max(v.abs()));
            for (k, v) in y[lat..lat + ramp].iter().enumerate() {
                assert!(v.abs() <= peak * (k + 2) as f32 / ramp as f32 + 1e-3, "{shift}: {k} samples into the fade: {v}");
            }
            let rms = (y[lat + ramp..].iter().map(|v| v * v).sum::<f32>() / (y.len() - lat - ramp) as f32).sqrt();
            assert!(rms > 0.05, "{shift}: level {rms}");
        }
    }

    #[test]
    fn engine_switch_crossfades_without_a_gap() {
        // transpose switched on and off (e.g. the knob moved through 0): no fade to silence
        let sr = 48000.0;
        let x = voice_like(sr, 200.0, 72000);
        let mut t = Tuner::new(sr);
        t.set_params(0, 0, 10.0, 1.0);
        let mut y = Vec::new();
        for (i, &v) in x.iter().enumerate() {
            if i == 24000 {
                t.set_shift(0.4, 0.0);
            } else if i == 48000 {
                t.set_shift(0.0, 0.0);
            }
            y.push(t.process(v));
        }
        let rms = |s: &[f32]| (s.iter().map(|v| v * v).sum::<f32>() / s.len() as f32).sqrt();
        let steady = rms(&y[12000..20000]);
        for k in (22000..60000).step_by(48) {
            let r = rms(&y[k..k + 240]); // one period
            assert!(r > 0.6 * steady && r < 1.4 * steady, "level {r:.3} vs {steady:.3} at sample {k}");
        }
    }

    #[test]
    fn corrections_are_not_a_cent_short() {
        // the 1-cent dead band used to be subtracted from every correction
        let sr = 48000.0;
        let reference = measure(sr, &voice_like(sr, 220.0, 48000));
        for off in [15.0f32, -25.0] {
            let mut t = Tuner::new(sr);
            t.set_params(0, 0, 0.0, 1.0);
            let y = run(&mut t, &voice_like(sr, 220.0 * 2f32.powf(off / 1200.0), 96000));
            let cents = 1200.0 * (measure(sr, &y[48000..]) / reference).log2();
            assert!(cents.abs() < 0.5, "{off:+} c in: output {cents:+.2} c off");
        }
    }

    #[test]
    fn sinc_is_flat_to_high_frequencies() {
        let s = Sinc::new();
        let n = 4096;
        for fr in [0.3f64, 0.6, 0.75] {
            let mut buf = Ring::new(n);
            (0..n as i64).for_each(|i| buf.set(i, (std::f64::consts::PI * fr * i as f64).sin() as f32));
            for frac in [0.25f64, 0.5, 0.8] {
                let (mut e_out, mut e_ref) = (0.0f64, 0.0f64);
                for i in 1000..3000 {
                    let v = s.read(&buf, i as f64 + frac) as f64;
                    e_out += v * v;
                    e_ref += (std::f64::consts::PI * fr * (i as f64 + frac)).sin().powi(2);
                }
                let db = 10.0 * (e_out / e_ref).log10();
                assert!(db.abs() < 0.3, "{fr} of Nyquist at +{frac}: {db:+.2} dB");
            }
        }
    }

    #[test]
    fn works_at_192_khz() {
        let sr = 192000.0;
        let x = voice_like(sr, 110.0 * 2f32.powf(40.0 / 1200.0), (sr * 1.2) as usize);
        for shift in [0.0f32, 4.0] {
            let mut t = Tuner::new(sr);
            t.set_params(0, 0, 0.0, 1.0);
            t.set_shift(shift, 0.0);
            t.reset();
            let y = run(&mut t, &x);
            let want = 110.0 * 2f32.powf(shift / 12.0);
            let cents = 1200.0 * (measure(sr, &y[(sr * 0.5) as usize..]) / want).log2();
            assert!(cents.abs() < 6.0, "192 kHz, shift {shift}: {cents:+.1} c off");
        }
    }

    #[test]
    #[ignore]
    fn cpu_estimate() {
        // cargo test --release --lib -- --ignored cpu_estimate --nocapture
        for sr in [48000.0f32, 192000.0] {
            let x = voice_curve(sr, |t| 57.3 + 2.0 * (t * 3.0).floor() % 4.0 + 0.3 * (std::f32::consts::TAU * 5.5 * t).sin(), (sr * 4.0) as usize);
            for (name, shift, fm, live) in [("vari", 0.0f32, 0.0f32, false), ("psola", 4.0, 2.0, false), ("rec", 3.0, 0.0, true)] {
                let mut t = Tuner::new(sr);
                t.set_params(0, 1, 0.0, 1.0);
                t.set_shift(shift, fm);
                t.set_live(live);
                t.reset();
                let t0 = std::time::Instant::now();
                let mut worst = 0.0f64;
                let mut acc = 0.0f32;
                for c in x.chunks(64) {
                    let b = std::time::Instant::now();
                    for &v in c {
                        acc += t.process(v);
                    }
                    worst = worst.max(b.elapsed().as_secs_f64());
                }
                let us = t0.elapsed().as_secs_f64() * 1e6 / x.len() as f64;
                println!("{sr} {name}: {us:.3} us/sample, worst 64-block {:.1} us ({acc:.1})", worst * 1e6);
            }
        }
    }
}

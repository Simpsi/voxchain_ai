//! Tone shaping: clean-up EQ, tone/air EQ and anti-aliased saturation.
//!
//! Nothing jumps when a parameter moves: `set()` / `set_params()` only store targets.
//! Frequencies and Q glide in log space, gains in dB, and the filter coefficients follow every
//! `GLIDE_STEP` samples while something moves, so knob turns and automation never zipper.
//! Settings given before the first sample (or after `reset()`) apply at once.

use super::biquad::{Biquad, Biquad2, Coeffs, BUTTER4_Q};
use super::util::select;
use super::BLOCK;

// ---------------------------------------------------------------------------------------------
// Parameter glides and small filters
// ---------------------------------------------------------------------------------------------

/// Samples between coefficient updates while a parameter glides.
const GLIDE_STEP: u32 = 16;
/// Time constant of the parameter glides.
const GLIDE_MS: f32 = 20.0;

/// Parameters of one module on their way to the targets (in their glide domain: log2 Hz,
/// log2 Q, dB, amounts), one step every `GLIDE_STEP` samples.
#[derive(Clone, Copy)]
struct Glide<const N: usize> {
    cur: [f32; N],
    target: [f32; N],
    coeff: f32,
    tick: u32,
    moving: bool,
}

impl<const N: usize> Glide<N> {
    fn new(sr: f32) -> Self {
        Self {
            cur: [0.0; N],
            target: [0.0; N],
            coeff: (-(GLIDE_STEP as f32) / (GLIDE_MS * 0.001 * sr)).exp(),
            tick: 0,
            moving: false,
        }
    }

    fn snap(&mut self, v: [f32; N]) {
        self.cur = v;
        self.target = v;
        self.moving = false;
    }

    fn set_target(&mut self, v: [f32; N]) {
        self.target = v;
        self.moving = self.cur != v;
    }

    /// Once per sample; true when the values moved (time to recompute the coefficients).
    #[inline]
    fn advance(&mut self) -> bool {
        if !self.moving {
            return false;
        }
        self.tick += 1;
        if self.tick < GLIDE_STEP {
            return false;
        }
        self.tick = 0;
        let k = 1.0 - self.coeff;
        let mut moving = false;
        for (c, &t) in self.cur.iter_mut().zip(self.target.iter()) {
            let d = t - *c;
            if d.abs() < 1e-3 {
                *c = t;
            } else {
                *c += d * k;
                moving = true;
            }
        }
        self.moving = moving;
        true
    }

    /// Moves on by up to `n` samples, but not past the next change; returns by how many.
    fn skip(&mut self, n: usize) -> usize {
        if !self.moving {
            return n;
        }
        let k = n.min((GLIDE_STEP - 1 - self.tick) as usize);
        self.tick += k as u32;
        k
    }
}

/// Small f32 Butterworth low-pass (TDF-II) for the band limits of the harmonics.
#[derive(Clone, Copy, Default)]
struct Lp2 {
    b0: f32,
    b1: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Lp2 {
    fn new(sr: f32, f: f32) -> Self {
        let c = Coeffs::lowpass(sr, f, std::f32::consts::FRAC_1_SQRT_2);
        Self { b0: c.b0 as f32, b1: c.b1 as f32, a1: c.a1 as f32, a2: c.a2 as f32, z1: 0.0, z2: 0.0 }
    }

    fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }

    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b0 * x - self.a2 * y;
        y
    }
}

/// TPT state-variable low-pass (Butterworth): stays clean while its cutoff moves.
#[derive(Clone, Copy, Default)]
struct Svf {
    a1: f32,
    a2: f32,
    a3: f32,
    ic1: f32,
    ic2: f32,
}

impl Svf {
    fn set(&mut self, sr: f32, f: f32) {
        let g = (std::f32::consts::PI * f.min(0.49 * sr) / sr).tan();
        self.a1 = 1.0 / (1.0 + g * (g + std::f32::consts::SQRT_2));
        self.a2 = g * self.a1;
        self.a3 = g * self.a2;
    }

    /// Starts settled on `x`: no transient when it is switched in.
    fn reset_to(&mut self, x: f32) {
        self.ic1 = 0.0;
        self.ic2 = x;
    }

    #[inline]
    fn lowpass(&mut self, x: f32) -> f32 {
        let v3 = x - self.ic2;
        let v1 = self.a1 * self.ic1 + self.a2 * v3;
        let v2 = self.ic2 + self.a2 * self.ic1 + self.a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;
        v2
    }
}

// ---------------------------------------------------------------------------------------------
// "Analog" harmonics for boosting EQ bands
// ---------------------------------------------------------------------------------------------

/// Level of the whole voice (RMS) at which the harmonic mix is exactly as designed: singing at
/// about -20 dBFS.
const HARM_REF: f32 = 0.1;

/// Which stage colours the boosts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AnalogKind {
    /// mostly 2nd harmonics: an octave above, warm and open
    #[default]
    Tube,
    /// mostly 3rd harmonics, denser and with more weight in the lows
    Iron,
}

/// How strongly a boost feeds the harmonics, relative to what the band really adds: 1 at 6 dB,
/// more for small boosts and less for big ones, so 2 dB are audible and 12 dB don't take over.
fn boost_feed(db: f32) -> f32 {
    if db <= 0.0 {
        return 0.0;
    }
    let add = |db: f32| 10f32.powf(db / 20.0) - 1.0;
    (db / 6.0).sqrt() * add(6.0) / add(db.max(0.1))
}

/// Untouched up to ±1.2, then a soft knee to ±1.6: keeps the polynomials in range on
/// transients without bending normal signals (which would leak back into the band).
#[inline]
fn soft_limit(u: f32) -> f32 {
    let a = u.abs();
    if a <= 1.2 {
        return u;
    }
    let v = ((a - 1.2) * 2.5).min(3.0);
    let t = v * (27.0 + v * v) / (27.0 + 9.0 * v * v);
    (1.2 + 0.4 * t).copysign(u)
}

/// The harmonic orders (2nd | 3rd) side by side: their high-pass and their polarity. The
/// overtones a voice already has sit at the same frequencies; a harmonic that arrives in opposite
/// phase would thin them out. So the polarity follows the voice: whenever adding it would cost
/// energy, it is turned over.
#[derive(Clone, Copy)]
struct Orders {
    hp: [Biquad2; 2],
    /// running product with the dry signal, and own energy
    corr: [f32; 2],
    pow: [f32; 2],
    want: [f32; 2],
    sign: [f32; 2],
}

impl Orders {
    fn new() -> Self {
        Self { hp: [Biquad2::default(); 2], corr: [0.0; 2], pow: [0.0; 2], want: [1.0; 2], sign: [1.0; 2] }
    }

    fn reset(&mut self) {
        self.hp.iter_mut().for_each(|b| b.reset());
        (self.corr, self.pow) = ([0.0; 2], [0.0; 2]);
        self.sign = self.want;
    }

    /// The first `M` orders; the other one rests.
    #[inline(always)]
    fn process<const M: usize>(&mut self, h: [f32; 2], dry: f32, slow: f32, flip: f32) -> [f32; 2] {
        let y = self.hp[0].process_first::<M>(h);
        let mut y = self.hp[1].process_first::<M>(y);
        for i in 0..M {
            self.corr[i] += (y[i] * dry - self.corr[i]) * slow;
            self.pow[i] += (y[i] * y[i] - self.pow[i]) * slow;
            if self.want[i] * self.corr[i] < -0.25 * self.pow[i] - 1e-12 {
                self.want[i] = -self.want[i];
            }
            self.sign[i] += (self.want[i] - self.sign[i]) * flip;
            y[i] *= self.sign[i];
        }
        y
    }
}

/// Harmonics for one boosting band, the way the tube or transformer stage of an analog EQ
/// colours a boost: what the band adds is turned into 2nd and 3rd harmonics (Chebyshev
/// polynomials of the signal normalised to its own level) and only what lies above the band is
/// mixed in. Cuts never make harmonics. The amount follows the level of the whole voice, so
/// dark voices get their share while breaths and room noise get almost none.
#[derive(Clone, Copy)]
struct Harmonics {
    sr: f32,
    target: f32,
    gain: f32,
    glide: f32,
    k2: f32,
    k3: f32,
    /// peak level of the band
    env: f32,
    att: f32,
    rel: f32,
    slow: f32,
    flip: f32,
    orders: Orders,
    /// Low-pass the sources (2nd harmonics only from below 0.22 fs, 3rd from below 0.15 fs) so
    /// the products stay below Nyquist; off where the source is band-limited already.
    band_limit: bool,
    lp2: Lp2,
    lp3: Lp2,
}

impl Harmonics {
    fn new(sr: f32, band_limit: bool) -> Self {
        let c = |s: f32| 1.0 - (-1.0 / (s * sr)).exp();
        Self {
            sr,
            target: 0.0,
            gain: 0.0,
            glide: c(0.010),
            k2: 0.0,
            k3: 0.0,
            env: 0.0,
            att: c(0.0005),
            rel: c(0.040),
            slow: c(0.050),
            flip: c(0.015),
            orders: Orders::new(),
            band_limit,
            lp2: Lp2::new(sr, 0.22 * sr),
            lp3: Lp2::new(sr, 0.15 * sr),
        }
    }

    /// `center_hz`: the band; products below `above_hz` are dropped; `gain` 0 = off.
    fn configure(&mut self, center_hz: f32, above_hz: f32, gain: f32, k2: f32, k3: f32) {
        let sr = self.sr;
        self.target = gain.max(0.0);
        self.k2 = k2;
        // the 3rd harmonics of a band near the top would fold back below Nyquist: fade them out
        self.k3 = k3 * ((0.4 * sr - 3.0 * center_hz) / (0.1 * sr)).clamp(0.0, 1.0);
        let f = above_hz.min(sr * 0.45);
        for (hp, q) in self.orders.hp.iter_mut().zip(BUTTER4_Q) {
            hp.set([Coeffs::highpass(sr, f, q); 2]);
        }
    }

    #[inline]
    fn active(&self) -> bool {
        self.target > 0.0 || self.gain > 1e-6
    }

    fn reset(&mut self) {
        self.env = 0.0;
        self.gain = self.target;
        self.orders.reset();
        self.lp2.reset();
        self.lp3.reset();
    }

    /// Switched off, but still fading out.
    fn fades_out(&self) -> bool {
        self.target <= 0.0 && self.gain > 1e-6
    }

    /// A block. `b`: what the band adds, or where its harmonics come from; `dry`: the signal they
    /// are added to in `out`; `drive`: see `Drive`.
    fn add_to(&mut self, out: &mut [f32], b: &[f32], dry: &[f32], drive: &[f32]) {
        let n = b.len().min(BLOCK);
        let (mut env, mut gain) = ([0.0; BLOCK], [0.0; BLOCK]);
        let (mut s2, mut s3) = ([0.0; BLOCK], [0.0; BLOCK]);
        let (att, rel, band_limit) = (self.att, self.rel, self.band_limit);
        let (mut lp2, mut lp3) = (self.lp2, self.lp3);
        for k in 0..n {
            self.gain += (self.target - self.gain) * self.glide;
            gain[k] = self.gain;
            // the peak, not the average: voices are spiky, and the polynomials only stay clean
            // within +-1
            let e = b[k].abs();
            self.env += (e - self.env) * select(e > self.env, att, rel);
            env[k] = self.env;
            if band_limit {
                s2[k] = lp2.process(b[k]);
                s3[k] = lp3.process(s2[k]);
            } else {
                (s2[k], s3[k]) = (b[k], b[k]);
            }
        }
        (self.lp2, self.lp3) = (lp2, lp3);
        // normalised to a unit sine, Chebyshev polynomials give clean 2nd and 3rd harmonics
        let (mut h2, mut h3) = ([0.0; BLOCK], [0.0; BLOCK]);
        for k in 0..n {
            let a = env[k];
            let inv = 1.0 / (a + 1e-6);
            let u2 = soft_limit(s2[k] * inv);
            let u3 = soft_limit(s3[k] * inv);
            let g = a * drive[k] * gain[k];
            h2[k] = g * self.k2 * (2.0 * u2 * u2 - 1.0);
            h3[k] = g * drive[k].sqrt() * self.k3 * (4.0 * u3 * u3 - 3.0) * u3;
        }
        let mut orders = self.orders;
        if self.k3 != 0.0 {
            for k in 0..n {
                let y = orders.process::<2>([h2[k], h3[k]], dry[k], self.slow, self.flip);
                out[k] += y[0] + y[1];
            }
        } else {
            for k in 0..n {
                out[k] += orders.process::<1>([h2[k], 0.0], dry[k], self.slow, self.flip)[0];
            }
        }
        self.orders = orders;
    }
}

/// How hard the voice as a whole drives the stage: 1 at `HARM_REF`, proportional to the level
/// below (as 2nd harmonics are), at most 1.4.
#[derive(Clone, Copy)]
struct Drive {
    pow: f32,
    att: f32,
    rel: f32,
}

impl Drive {
    fn new(sr: f32) -> Self {
        Self { pow: 0.0, att: 1.0 - (-1.0 / (0.005 * sr)).exp(), rel: 1.0 - (-1.0 / (0.060 * sr)).exp() }
    }

    fn process_block(&mut self, x: &[f32], out: &mut [f32]) {
        for (x, out) in x.iter().zip(out) {
            let e = x * x;
            self.pow += (e - self.pow) * select(e > self.pow, self.att, self.rel);
            *out = (self.pow.sqrt() * (1.0 / HARM_REF)).min(1.4);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Clean-up EQ: HPF (12/24 dB), LPF, two bells
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CleanEqSettings {
    pub hpf_hz: f32,
    pub hpf_24db: bool,
    pub lpf_hz: f32,
    pub mud_hz: f32,
    pub mud_db: f32,
    pub mud_q: f32,
    pub mid_hz: f32,
    pub mid_db: f32,
    pub mid_q: f32,
    /// harmonics on boosting bells, 0..1
    pub analog: f32,
    pub kind: AnalogKind,
}

pub struct CleanEq {
    sr: f32,
    hp: [Biquad; 2],
    lp: [Biquad; 2],
    mud: Biquad,
    mid: Biquad,
    h_mud: Harmonics,
    h_mid: Harmonics,
    drive: Drive,
    target: Option<CleanEqSettings>,
    /// what the filters are set to now
    now: Option<CleanEqSettings>,
    glide: Glide<9>,
    fresh: bool,
    /// the low-pass is bypassed from 19.5 kHz up; switching it crossfades
    lp_want: bool,
    lp_mix: f32,
    fade: f32,
}

impl CleanEq {
    pub fn new(sr: f32) -> Self {
        Self {
            sr,
            hp: [Biquad::default(); 2],
            lp: [Biquad::default(); 2],
            mud: Biquad::default(),
            mid: Biquad::default(),
            h_mud: Harmonics::new(sr, true),
            h_mid: Harmonics::new(sr, true),
            drive: Drive::new(sr),
            target: None,
            now: None,
            glide: Glide::new(sr),
            fresh: true,
            lp_want: false,
            lp_mix: 0.0,
            fade: 1.0 / (0.005 * sr),
        }
    }

    pub fn reset(&mut self) {
        self.hp.iter_mut().for_each(|b| b.reset());
        self.lp.iter_mut().for_each(|b| b.reset());
        self.mud.reset();
        self.mid.reset();
        if let Some(t) = self.target {
            self.glide.snap(Self::glide_values(&t));
            self.apply();
        }
        self.h_mud.reset();
        self.h_mid.reset();
        self.drive.pow = 0.0;
        self.lp_mix = if self.lp_want { 1.0 } else { 0.0 };
        self.fresh = true;
    }

    fn glide_values(s: &CleanEqSettings) -> [f32; 9] {
        [
            s.hpf_hz.max(1.0).log2(),
            s.lpf_hz.max(1.0).log2(),
            s.mud_hz.max(1.0).log2(),
            s.mud_db,
            s.mud_q.max(0.01).log2(),
            s.mid_hz.max(1.0).log2(),
            s.mid_db,
            s.mid_q.max(0.01).log2(),
            s.analog,
        ]
    }

    pub fn set(&mut self, s: CleanEqSettings) {
        if self.fresh || self.target.is_none() {
            self.target = Some(s);
            self.glide.snap(Self::glide_values(&s));
            self.apply();
            self.lp_mix = if self.lp_want { 1.0 } else { 0.0 };
            return;
        }
        if self.target == Some(s) {
            return;
        }
        let slope_changed = self.target.is_none_or(|t| t.hpf_24db != s.hpf_24db || t.kind != s.kind);
        self.target = Some(s);
        self.glide.set_target(Self::glide_values(&s));
        if slope_changed || !self.glide.moving {
            self.apply();
        }
    }

    /// Points the filters at the current (gliding) values; only sections that moved are
    /// recomputed. Settled, the exact target values are used.
    fn apply(&mut self) {
        let Some(t) = self.target else { return };
        let s = if self.glide.moving {
            let c = self.glide.cur;
            CleanEqSettings {
                hpf_hz: c[0].exp2(),
                hpf_24db: t.hpf_24db,
                lpf_hz: c[1].exp2(),
                mud_hz: c[2].exp2(),
                mud_db: c[3],
                mud_q: c[4].exp2(),
                mid_hz: c[5].exp2(),
                mid_db: c[6],
                mid_q: c[7].exp2(),
                analog: c[8],
                kind: t.kind,
            }
        } else {
            t
        };
        let sr = self.sr;
        let first = self.now.is_none();
        let o = self.now.unwrap_or(s);
        if first || s.hpf_hz != o.hpf_hz || s.hpf_24db != o.hpf_24db {
            if s.hpf_24db {
                self.hp[0].set(Coeffs::highpass(sr, s.hpf_hz, BUTTER4_Q[0]));
                self.hp[1].set(Coeffs::highpass(sr, s.hpf_hz, BUTTER4_Q[1]));
            } else {
                self.hp[0].set(Coeffs::highpass(sr, s.hpf_hz, 0.707));
                self.hp[1].set(Coeffs::identity());
            }
        }
        if first || s.lpf_hz != o.lpf_hz {
            self.lp_want = s.lpf_hz < 19_500.0 && s.lpf_hz < sr * 0.45;
            self.lp[0].set(Coeffs::lowpass(sr, s.lpf_hz, BUTTER4_Q[0]));
            self.lp[1].set(Coeffs::lowpass(sr, s.lpf_hz, BUTTER4_Q[1]));
        }
        let amt = |db: f32| s.analog.clamp(0.0, 1.0) * boost_feed(db);
        let analog = s.analog != o.analog || s.kind != o.kind;
        let k = match s.kind {
            AnalogKind::Tube => (0.34, 0.12),
            AnalogKind::Iron => (0.10, 0.30),
        };
        if first || analog || s.mud_hz != o.mud_hz || s.mud_db != o.mud_db || s.mud_q != o.mud_q {
            self.mud.set(Coeffs::peaking(sr, s.mud_hz, s.mud_q, s.mud_db));
            self.h_mud.configure(s.mud_hz, 1.5 * s.mud_hz, amt(s.mud_db), k.0, k.1);
        }
        if first || analog || s.mid_hz != o.mid_hz || s.mid_db != o.mid_db || s.mid_q != o.mid_q {
            self.mid.set(Coeffs::peaking(sr, s.mid_hz, s.mid_q, s.mid_db));
            self.h_mid.configure(s.mid_hz, 1.5 * s.mid_hz, amt(s.mid_db), k.0, k.1);
        }
        self.now = Some(s);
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
            if self.glide.advance() {
                self.apply();
            }
            // up to the next new coefficients; one by one while harmonics fade out
            let fades = self.h_mud.fades_out() || self.h_mid.fades_out();
            let n = if fades { 1 } else { 1 + self.glide.skip(x.len() - at - 1) };
            self.run(&mut x[at..at + n]);
            at += n;
        }
    }

    fn run(&mut self, x: &mut [f32]) {
        let n = x.len().min(BLOCK);
        // what each boosting bell adds
        let (mut mud, mut mid) = ([0.0; BLOCK], [0.0; BLOCK]);
        let mut d = [0.0; BLOCK];
        for k in 0..n {
            let y0 = self.hp[0].process(x[k]);
            let mut y = self.hp[1].process(y0);
            if self.lp_want || self.lp_mix > 0.0 {
                if self.lp_mix <= 0.0 {
                    self.lp.iter_mut().for_each(|b| b.reset());
                }
                let y1 = self.lp[0].process(y);
                let yl = self.lp[1].process(y1);
                self.lp_mix = if self.lp_want { (self.lp_mix + self.fade).min(1.0) } else { (self.lp_mix - self.fade).max(0.0) };
                y = if self.lp_mix >= 1.0 { yl } else { y + (yl - y) * self.lp_mix };
            }
            let m = self.mud.process(y);
            d[k] = self.mid.process(m);
            (mud[k], mid[k]) = (m - y, d[k] - m);
        }
        let d = &d[..n];
        if !self.h_mud.active() && !self.h_mid.active() {
            x.copy_from_slice(d);
            return;
        }
        let mut drive = [0.0; BLOCK];
        self.drive.process_block(x, &mut drive);
        x.copy_from_slice(d);
        // what each boosting bell adds, turned into harmonics
        for (h, b) in [(&mut self.h_mud, &mud), (&mut self.h_mid, &mid)] {
            if h.active() {
                h.add_to(x, &b[..n], d, &drive);
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Tone EQ: low shelf, presence bell, air shelf
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToneSettings {
    pub low_hz: f32,
    pub low_db: f32,
    pub pres_hz: f32,
    pub pres_db: f32,
    pub pres_q: f32,
    pub air_hz: f32,
    pub air_db: f32,
    /// harmonics on boosts, 0..1
    pub analog: f32,
    pub kind: AnalogKind,
}

pub struct ToneEq {
    sr: f32,
    low: Biquad,
    pres: Biquad,
    air: Biquad,
    h_low: Harmonics,
    h_pres: Harmonics,
    h_air: Harmonics,
    drive: Drive,
    /// band an octave below the air shelf, the source of the air harmonics
    air_src: [Biquad; 2],
    /// what lies below the low shelf, the source of its harmonics, and the shelf's boost factor
    low_src: [Biquad; 2],
    low_boost: f32,
    target: Option<ToneSettings>,
    /// what the filters are set to now
    now: Option<ToneSettings>,
    glide: Glide<8>,
    fresh: bool,
    /// air exciter turned down while the de-esser works (linear, glides)
    duck: f32,
    duck_t: f32,
    duck_c: f32,
}

impl ToneEq {
    pub fn new(sr: f32) -> Self {
        Self {
            sr,
            low: Biquad::default(),
            pres: Biquad::default(),
            air: Biquad::default(),
            h_low: Harmonics::new(sr, false),
            h_pres: Harmonics::new(sr, true),
            h_air: Harmonics::new(sr, false),
            drive: Drive::new(sr),
            air_src: [Biquad::default(); 2],
            low_src: [Biquad::default(); 2],
            low_boost: 0.0,
            target: None,
            now: None,
            glide: Glide::new(sr),
            fresh: true,
            duck: 1.0,
            duck_t: 1.0,
            duck_c: (-1.0 / (0.002 * sr)).exp(),
        }
    }

    pub fn reset(&mut self) {
        self.low.reset();
        self.pres.reset();
        self.air.reset();
        if let Some(t) = self.target {
            self.glide.snap(Self::glide_values(&t));
            self.apply();
        }
        self.h_low.reset();
        self.h_pres.reset();
        self.h_air.reset();
        self.drive.pow = 0.0;
        self.air_src.iter_mut().for_each(|b| b.reset());
        self.low_src.iter_mut().for_each(|b| b.reset());
        self.duck = self.duck_t;
        self.fresh = true;
    }

    fn glide_values(s: &ToneSettings) -> [f32; 8] {
        [
            s.low_hz.max(1.0).log2(),
            s.low_db,
            s.pres_hz.max(1.0).log2(),
            s.pres_db,
            s.pres_q.max(0.01).log2(),
            s.air_hz.max(1.0).log2(),
            s.air_db,
            s.analog,
        ]
    }

    pub fn set(&mut self, s: ToneSettings) {
        if self.fresh || self.target.is_none() {
            self.target = Some(s);
            self.glide.snap(Self::glide_values(&s));
            self.apply();
            return;
        }
        if self.target == Some(s) {
            return;
        }
        let kind_changed = self.target.is_none_or(|t| t.kind != s.kind);
        self.target = Some(s);
        self.glide.set_target(Self::glide_values(&s));
        if kind_changed || !self.glide.moving {
            self.apply();
        }
    }

    /// Turns the air exciter down while the de-esser works: pass the de-esser's gain reduction
    /// (dB, <= 0; `DeEsser::gain_reduction_db`) once per block. The exciter's harmonics drop by
    /// twice that (they grow with the square of the sibilance), so esses are not squared into
    /// 10-20 kHz fizz. 0 dB = no ducking; glides over about 2 ms.
    pub fn set_air_duck(&mut self, deesser_gr_db: f32) {
        self.duck_t = 10f32.powf(0.1 * deesser_gr_db.clamp(-60.0, 0.0));
    }

    /// Points the filters at the current (gliding) values; only sections that moved are
    /// recomputed. Settled, the exact target values are used.
    fn apply(&mut self) {
        let Some(t) = self.target else { return };
        let s = if self.glide.moving {
            let c = self.glide.cur;
            ToneSettings {
                low_hz: c[0].exp2(),
                low_db: c[1],
                pres_hz: c[2].exp2(),
                pres_db: c[3],
                pres_q: c[4].exp2(),
                air_hz: c[5].exp2(),
                air_db: c[6],
                analog: c[7],
                kind: t.kind,
            }
        } else {
            t
        };
        let sr = self.sr;
        let first = self.now.is_none();
        let o = self.now.unwrap_or(s);
        let analog = s.analog.clamp(0.0, 1.0);
        let amt = |db: f32| analog * boost_feed(db);
        let moved = first || s.analog != o.analog || s.kind != o.kind;
        // (low, presence, air): 2nd and 3rd harmonics
        let k = match s.kind {
            AnalogKind::Tube => [(0.22, 0.09), (0.42, 0.13), (0.42, 0.0)],
            AnalogKind::Iron => [(0.08, 0.20), (0.12, 0.26), (0.34, 0.0)],
        };
        if moved || s.low_hz != o.low_hz || s.low_db != o.low_db {
            self.low.set(Coeffs::low_shelf(sr, s.low_hz, 0.707, s.low_db));
            // low shelf: its harmonics come from the fundamental and its neighbours, also of
            // voices that sit above the shelf: warmth has to reach small speakers
            let src = (2.2 * s.low_hz).clamp(220.0, 600.0);
            self.h_low.configure(s.low_hz, 1.5 * s.low_hz, amt(s.low_db), k[0].0, k[0].1);
            self.low_boost = 10f32.powf(s.low_db.max(0.0) / 20.0) - 1.0;
            self.low_src[0].set(Coeffs::lowpass(sr, src, BUTTER4_Q[0]));
            self.low_src[1].set(Coeffs::lowpass(sr, src, BUTTER4_Q[1]));
        }
        if moved || s.pres_hz != o.pres_hz || s.pres_db != o.pres_db || s.pres_q != o.pres_q {
            self.pres.set(Coeffs::peaking(sr, s.pres_hz, s.pres_q, s.pres_db));
            self.h_pres.configure(s.pres_hz, 1.5 * s.pres_hz, amt(s.pres_db), k[1].0, k[1].1);
        }
        if moved || s.air_hz != o.air_hz || s.air_db != o.air_db {
            // gentle, wide "air" shelf (Q 0.5 = smooth Baxandall-like slope)
            let air_hz = s.air_hz.min(sr * 0.42);
            self.air.set(Coeffs::high_shelf(sr, air_hz, 0.5, s.air_db));
            // air: an exciter. The shelf's own band would put its harmonics above Nyquist, so
            // they come from the octave below (2nd harmonic only, kept under Nyquist) and land in
            // the air band, as much as the shelf boosts.
            let air_amt = amt(s.air_db) * (10f32.powf(s.air_db.max(0.0) / 20.0) - 1.0);
            self.h_air.configure(air_hz, 0.8 * air_hz, air_amt, k[2].0, k[2].1);
            self.air_src[0].set(Coeffs::highpass(sr, 0.5 * air_hz, 0.707));
            self.air_src[1].set(Coeffs::lowpass(sr, (0.9 * air_hz).min(0.23 * sr), 0.707));
        }
        self.now = Some(s);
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
            if self.glide.advance() {
                self.apply();
            }
            // up to the next new coefficients; one by one while harmonics fade out
            let fades = [&self.h_low, &self.h_pres, &self.h_air].iter().any(|h| h.fades_out());
            let n = if fades { 1 } else { 1 + self.glide.skip(x.len() - at - 1) };
            self.run(&mut x[at..at + n]);
            at += n;
        }
    }

    fn run(&mut self, x: &mut [f32]) {
        let n = x.len().min(BLOCK);
        let on = [self.h_low.active(), self.h_pres.active(), self.h_air.active()];
        // what each band adds, or where its harmonics come from
        let (mut low, mut pres, mut air) = ([0.0; BLOCK], [0.0; BLOCK], [0.0; BLOCK]);
        let mut dry = [0.0; BLOCK];
        for (k, &x) in x[..n].iter().enumerate() {
            let l = self.low.process(x);
            let p = self.pres.process(l);
            dry[k] = self.air.process(p);
            pres[k] = p - l;
            if on[0] {
                let s = self.low_src[0].process(x);
                low[k] = self.low_src[1].process(s) * self.low_boost;
            }
            if on[2] {
                let s = self.air_src[0].process(x);
                air[k] = self.air_src[1].process(s);
            }
        }
        let dry = &dry[..n];
        if on == [false; 3] {
            x.copy_from_slice(dry);
            return;
        }
        let mut drive = [0.0; BLOCK];
        self.drive.process_block(x, &mut drive);
        x.copy_from_slice(dry);
        for (h, b) in [(&mut self.h_low, &low), (&mut self.h_pres, &pres)] {
            if h.active() {
                h.add_to(x, &b[..n], dry, &drive);
            }
        }
        if on[2] {
            let mut h = [0.0; BLOCK];
            self.h_air.add_to(&mut h, &air[..n], dry, &drive);
            for (x, h) in x.iter_mut().zip(h) {
                if self.duck != self.duck_t {
                    self.duck = self.duck_t + (self.duck - self.duck_t) * self.duck_c;
                    if (self.duck - self.duck_t).abs() < 1e-6 {
                        self.duck = self.duck_t;
                    }
                }
                *x += h * self.duck;
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Saturation: residual ADAA (first-order anti-derivative anti-aliasing), fuzz and bit crusher
// ---------------------------------------------------------------------------------------------

/// Saturation curves, in parameter order (index 0..4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SatMode {
    /// Biased tanh: 2nd and 3rd harmonics, tube-like.
    Warm,
    /// tanh that gets darker the harder it is hit.
    Tape,
    /// Hard clip.
    Crunch,
    /// Biased hard clip: strong odd and even harmonics, raw and spitty (che / rage style).
    Fuzz,
    /// Sample-and-hold at `rate_hz` plus quantisation to `bits`: digital grit, aliasing intended.
    Bitcrush,
}

impl SatMode {
    pub const ALL: [SatMode; 5] = [SatMode::Warm, SatMode::Tape, SatMode::Crunch, SatMode::Fuzz, SatMode::Bitcrush];

    /// Mode by index (0 Warm, 1 Tape, 2 Crunch, 3 Fuzz, 4 Bitcrush); out of range = Warm.
    pub fn from_index(i: usize) -> Self {
        Self::ALL.get(i).copied().unwrap_or(SatMode::Warm)
    }
}

/// Input bias of the warm curve (asymmetric tanh).
const WARM_BIAS: f64 = 0.25;
/// Input bias of the fuzz curve (asymmetric hard clip).
const FUZZ_BIAS: f64 = 0.35;

/// log(cosh(x)) and tanh(x) from one exp, without overflow.
#[inline]
fn log_cosh_tanh(x: f64) -> (f64, f64) {
    let a = x.abs();
    let e = (-2.0 * a).exp();
    (a + e.ln_1p() - std::f64::consts::LN_2, ((1.0 - e) / (1.0 + e)).copysign(x))
}

/// Per-sample values the curves share.
#[derive(Clone, Copy)]
struct CoreParams {
    drive: f64,
    w_c: f32,
    tape_c: f32,
    dc_r: f32,
    levels: f32,
    hold_inc: f32,
}

/// One saturation curve with its state (two of them run while a mode change crossfades).
///
/// Anti-aliasing works on the residual g(u) = f(u) - f'(0) u only: plain ADAA averages
/// neighbouring samples (-3 dB at 12 kHz) and took the air off everything. Here the linear part
/// passes exactly (small signals are untouched, at any mix) and only what the curve adds is
/// ADAA-filtered. Where the curve is flat (clipping) the half-sample average of ADAA is the
/// consistent result, so the step between sample and average is weighted by the local slope
/// (smoothed): no air is lost in the linear region and no unclipped treble leaks past a clip.
#[derive(Clone, Copy)]
struct SatCore {
    mode: SatMode,
    bias: f64,
    /// f(0) of the biased curve, subtracted so silence stays silent
    off: f64,
    /// log cosh(bias): makes G(0) = 0
    lc_b: f64,
    /// small-signal slope f'(0)
    k: f64,
    /// residual antiderivative G at the previous input
    g1: f64,
    /// local slope relative to k, smoothed (1 = linear region)
    w: f32,
    tape_lp: f32,
    dc_x1: f32,
    dc_y1: f32,
    hold_phase: f32,
    held: f32,
}

impl SatCore {
    fn new(mode: SatMode) -> Self {
        let bias = match mode {
            SatMode::Warm => WARM_BIAS,
            SatMode::Fuzz => FUZZ_BIAS,
            _ => 0.0,
        };
        let (lc_b, tb) = log_cosh_tanh(bias);
        let (off, k) = match mode {
            SatMode::Warm => (tb, 1.0 - tb * tb),
            SatMode::Fuzz => (bias, 1.0),
            _ => (0.0, 1.0),
        };
        Self {
            mode,
            bias,
            off,
            lc_b,
            k,
            g1: 0.0,
            w: 1.0,
            tape_lp: 0.0,
            dc_x1: 0.0,
            dc_y1: 0.0,
            hold_phase: 1.0,
            held: 0.0,
        }
    }

    /// Antiderivative of the residual (G(0) = 0) and the local slope relative to f'(0).
    #[inline]
    fn anti(&self, u: f64) -> (f64, f32) {
        match self.mode {
            SatMode::Warm | SatMode::Tape => {
                let (lc, th) = log_cosh_tanh(u + self.bias);
                (lc - self.lc_b - u * self.off - 0.5 * self.k * u * u, ((1.0 - th * th) / self.k) as f32)
            }
            SatMode::Crunch | SatMode::Fuzz => {
                let e = (u + self.bias).abs() - 1.0;
                if e > 0.0 {
                    (-0.5 * e * e, 0.0)
                } else {
                    (0.0, 1.0)
                }
            }
            SatMode::Bitcrush => (0.0, 1.0),
        }
    }

    /// The residual itself, for inputs too close together for the divided difference.
    #[inline]
    fn resid(&self, u: f64) -> f64 {
        let v = u + self.bias;
        match self.mode {
            SatMode::Warm | SatMode::Tape => v.tanh() - self.off - self.k * u,
            SatMode::Crunch | SatMode::Fuzz => v.clamp(-1.0, 1.0) - v,
            SatMode::Bitcrush => 0.0,
        }
    }

    /// What the curve adds to `x` (at the input's level; 0 in the linear region).
    #[inline]
    fn process(&mut self, x: f32, x1: f32, p: &CoreParams) -> f32 {
        if self.mode == SatMode::Bitcrush {
            self.hold_phase += p.hold_inc;
            if self.hold_phase >= 1.0 {
                self.hold_phase -= 1.0;
                let v = (x as f64 * p.drive).clamp(-1.0, 1.0) as f32;
                self.held = ((v * p.levels).round() / p.levels) / p.drive as f32;
            }
            return self.held - x;
        }
        let u = x as f64 * p.drive;
        let u1 = x1 as f64 * p.drive;
        let (gu, s) = self.anti(u);
        let du = u - u1;
        let r = if du.abs() > 1e-6 { (gu - self.g1) / du } else { self.resid(0.5 * (u + u1)) };
        self.g1 = gu;
        self.w += (s - self.w) * p.w_c;
        if (self.w - 1.0).abs() < 1e-6 {
            self.w = 1.0;
        }
        let mut add = (r / (p.drive * self.k)) as f32 - (1.0 - self.w).max(0.0) * 0.5 * (x - x1);
        match self.mode {
            SatMode::Tape => {
                // the harder you hit it, the darker it gets
                let wet = x + add;
                self.tape_lp = wet + (self.tape_lp - wet) * p.tape_c;
                add = self.tape_lp - x;
            }
            SatMode::Warm | SatMode::Fuzz => {
                // DC blocker: the biased curves are asymmetric
                let dc = add - self.dc_x1 + p.dc_r * self.dc_y1;
                self.dc_x1 = add;
                self.dc_y1 = if dc.abs() < 1e-20 { 0.0 } else { dc };
                add = dc;
            }
            _ => {}
        }
        add
    }
}

/// Saturation with dry/wet, a post tone low-pass and gliding drive and mix. Mode changes
/// crossfade over 10 ms.
pub struct Saturator {
    sr: f32,
    cur: SatCore,
    /// the previous curve, faded out after a mode change
    old: SatCore,
    xf: f32,
    xf_inc: f32,
    drive: f64,
    drive_t: f64,
    mix: f32,
    mix_t: f32,
    glide: f32,
    w_c: f32,
    tape_c: f32,
    tape_c_t: f32,
    dc_r: f32,
    levels: f32,
    hold_inc: f32,
    x1: f32,
    tone: Svf,
    tone_g: Glide<1>,
    tone_want: bool,
    tone_mix: f32,
    fade: f32,
    fresh: bool,
}

impl Saturator {
    pub fn new(sr: f32) -> Self {
        let core = SatCore::new(SatMode::Warm);
        let mut s = Self {
            sr,
            cur: core,
            old: core,
            xf: 1.0,
            xf_inc: 1.0 / (0.010 * sr),
            drive: 1.0,
            drive_t: 1.0,
            mix: 1.0,
            mix_t: 1.0,
            glide: (-1.0 / (0.015 * sr)).exp(),
            w_c: 1.0 - (-1.0 / (0.002 * sr)).exp(),
            tape_c: 0.0,
            tape_c_t: 0.0,
            dc_r: (-2.0 * std::f32::consts::PI * 4.0 / sr).exp(),
            levels: 128.0,
            hold_inc: 0.25,
            x1: 0.0,
            tone: Svf::default(),
            tone_g: Glide::new(sr),
            tone_want: false,
            tone_mix: 0.0,
            fade: 1.0 / (0.005 * sr),
            fresh: true,
        };
        s.set_params(SatMode::Warm, 6.0, 1.0);
        s.set_extra(8.0, 12_000.0, 20_000.0);
        s
    }

    /// Curve, drive (dB) and dry/wet (0..1). Drive and mix glide; a new curve crossfades in.
    pub fn set_params(&mut self, mode: SatMode, drive_db: f32, mix: f32) {
        self.drive_t = 10f64.powf(drive_db as f64 / 20.0);
        self.mix_t = mix.clamp(0.0, 1.0);
        if self.fresh {
            self.drive = self.drive_t;
            self.mix = self.mix_t;
        }
        if mode != self.cur.mode {
            let mut c = SatCore::new(mode);
            // the new curve starts at the last input: no divided-difference spike
            c.g1 = c.anti(self.x1 as f64 * self.drive).0;
            c.w = self.cur.w;
            c.tape_lp = self.x1;
            self.old = self.cur;
            self.cur = c;
            self.xf = if self.fresh { 1.0 } else { 0.0 };
        }
        // tape: the harder you hit it, the darker it gets
        let cutoff = (17_000.0 - drive_db * 250.0).clamp(7_000.0, 18_000.0).min(self.sr * 0.45);
        self.tape_c_t = (-2.0 * std::f32::consts::PI * cutoff / self.sr).exp();
        if self.fresh {
            self.tape_c = self.tape_c_t;
        }
    }

    /// Bit depth (4..16, fractional values glide smoothly) and sample-and-hold rate
    /// (2..24 kHz) of the Bitcrush curve, and the tone low-pass after every curve
    /// (2..20 kHz, 20 kHz = off; glides).
    pub fn set_extra(&mut self, bits: f32, rate_hz: f32, tone_hz: f32) {
        self.levels = 2f32.powf(bits.clamp(4.0, 16.0) - 1.0);
        self.hold_inc = (rate_hz.clamp(2_000.0, 24_000.0) / self.sr).min(1.0);
        let t = [tone_hz.clamp(2_000.0, 20_000.0).log2()];
        if self.fresh {
            self.tone_g.snap(t);
            self.update_tone();
            self.tone_mix = if self.tone_want { 1.0 } else { 0.0 };
        } else if t != self.tone_g.target {
            self.tone_g.set_target(t);
        }
    }

    fn update_tone(&mut self) {
        let hz = self.tone_g.cur[0].exp2();
        self.tone_want = hz < 19_500.0 && hz < 0.45 * self.sr;
        if self.tone_want {
            self.tone.set(self.sr, hz);
        }
    }

    pub fn reset(&mut self) {
        self.x1 = 0.0;
        self.cur = SatCore::new(self.cur.mode);
        self.old = self.cur;
        self.xf = 1.0;
        self.drive = self.drive_t;
        self.mix = self.mix_t;
        self.tape_c = self.tape_c_t;
        let t = self.tone_g.target;
        self.tone_g.snap(t);
        self.update_tone();
        self.tone.reset_to(0.0);
        self.tone_mix = if self.tone_want { 1.0 } else { 0.0 };
        self.fresh = true;
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        self.fresh = false;
        if self.drive != self.drive_t {
            self.drive = self.drive_t + (self.drive - self.drive_t) * self.glide as f64;
            if (self.drive - self.drive_t).abs() < 1e-5 * self.drive_t {
                self.drive = self.drive_t;
            }
            // the antiderivative of the last input moves to the new drive's scale (a stale one
            // would break the divided difference: crackle)
            let u1 = self.x1 as f64 * self.drive;
            self.cur.g1 = self.cur.anti(u1).0;
            if self.xf < 1.0 {
                self.old.g1 = self.old.anti(u1).0;
            }
        }
        if self.mix != self.mix_t {
            self.mix = self.mix_t + (self.mix - self.mix_t) * self.glide;
            if (self.mix - self.mix_t).abs() < 1e-5 {
                self.mix = self.mix_t;
            }
        }
        if self.tape_c != self.tape_c_t {
            // a one-pole's output steps when its coefficient does: glide it with the drive
            self.tape_c = self.tape_c_t + (self.tape_c - self.tape_c_t) * self.glide;
            if (self.tape_c - self.tape_c_t).abs() < 1e-6 {
                self.tape_c = self.tape_c_t;
            }
        }
        let p = CoreParams {
            drive: self.drive,
            w_c: self.w_c,
            tape_c: self.tape_c,
            dc_r: self.dc_r,
            levels: self.levels,
            hold_inc: self.hold_inc,
        };
        let mut add = self.cur.process(x, self.x1, &p);
        if self.xf < 1.0 {
            let before = self.old.process(x, self.x1, &p);
            add = before + (add - before) * self.xf;
            self.xf = (self.xf + self.xf_inc).min(1.0);
        }
        self.x1 = x;
        let mut wet = x + add;
        if self.tone_g.advance() {
            self.update_tone();
        }
        if self.tone_want || self.tone_mix > 0.0 {
            if self.tone_mix <= 0.0 {
                self.tone.reset_to(wet);
            }
            let lp = self.tone.lowpass(wet);
            self.tone_mix = if self.tone_want { (self.tone_mix + self.fade).min(1.0) } else { (self.tone_mix - self.fade).max(0.0) };
            wet = if self.tone_mix >= 1.0 { lp } else { wet + (lp - wet) * self.tone_mix };
        }
        x + (wet - x) * self.mix
    }

    /// A block, in place.
    pub fn process_block(&mut self, x: &mut [f32]) {
        x.iter_mut().for_each(|x| *x = self.process(*x));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saturator_small_signal_is_near_unity() {
        for mode in [SatMode::Warm, SatMode::Tape, SatMode::Crunch, SatMode::Fuzz] {
            let mut s = Saturator::new(48000.0);
            s.set_params(mode, 6.0, 1.0);
            let mut err: f32 = 0.0;
            for i in 0..48000 {
                let x = 0.001 * (2.0 * std::f32::consts::PI * 220.0 * i as f32 / 48000.0).sin();
                let y = s.process(x);
                // no half-sample averaging any more: compare against the input itself; the
                // clippers are exactly linear below their knee, so they pass it bit-exact
                if matches!(mode, SatMode::Crunch | SatMode::Fuzz) {
                    assert_eq!(y, x, "{mode:?} sample {i}");
                } else if i > 4800 {
                    err = err.max((y - x).abs());
                }
            }
            assert!(err < 1e-5, "{mode:?} small-signal error {err}");
        }
    }

    /// Largest second difference: steps and kinks (clicks) stand out against smooth signals.
    fn max_d2(y: &[f32]) -> f32 {
        y.windows(3).map(|w| (w[2] - 2.0 * w[1] + w[0]).abs()).fold(0.0, f32::max)
    }

    fn db(r: f32) -> f32 {
        20.0 * r.log10()
    }

    #[test]
    fn saturator_keeps_the_air() {
        // plain ADAA averaged neighbouring samples: -3 dB at 12 kHz, also on quiet signals
        let sr = 48000.0;
        let x = sine(sr, 12000.0, 0.01, 65536);
        let ref_amp = tones(sr, &x, &[12000.0])[0];
        for mode in [SatMode::Warm, SatMode::Crunch, SatMode::Fuzz] {
            for mix in [1.0, 0.5] {
                let mut s = Saturator::new(sr);
                s.set_params(mode, 6.0, mix);
                let y: Vec<f32> = x.iter().map(|&v| s.process(v)).collect();
                let g = db(tones(sr, &y, &[12000.0])[0] / ref_amp);
                assert!(g.abs() < 0.1, "{mode:?} mix {mix}: 12 kHz at {g:.2} dB");
            }
        }
    }

    #[test]
    fn heavy_drive_does_not_leak_unclipped_treble() {
        // the plain residual form would let the input's treble pass a hard clip at -5 dB
        let sr = 48000.0;
        let x: Vec<f32> = (0..65536)
            .map(|i| {
                let t = i as f32 / sr;
                0.5 * (std::f32::consts::TAU * 200.0 * t).sin() + 0.02 * (std::f32::consts::TAU * 9100.0 * t).sin()
            })
            .collect();
        for mode in [SatMode::Warm, SatMode::Crunch, SatMode::Fuzz] {
            let mut s = Saturator::new(sr);
            s.set_params(mode, 30.0, 1.0);
            let y: Vec<f32> = x.iter().map(|&v| s.process(v)).collect();
            let leak = db(tones(sr, &y, &[9100.0])[0] / 0.02);
            assert!(leak < -15.0, "{mode:?}: 9.1 kHz at {leak:.1} dB");
        }
    }

    #[test]
    fn mode_switches_do_not_spike() {
        // switching to warm used to start the divided difference from F = 0: about +18 dBFS
        let sr = 48000.0;
        for amp in [0.001f32, 0.3] {
            let mut s = Saturator::new(sr);
            s.set_params(SatMode::Tape, 6.0, 1.0);
            let mut worst = 0.0f32;
            for i in 0..96000 {
                if i % 4800 == 2400 {
                    s.set_params(SatMode::from_index((i / 4800 + 1) % 5), 6.0, 1.0);
                }
                let x = amp * (std::f32::consts::TAU * 220.0 * i as f32 / sr).sin();
                let y = s.process(x);
                worst = worst.max((y - x).abs());
            }
            // bit crushing a 0.001 sine may round it to silence; anything above is a spike
            assert!(worst < amp + 0.01, "amp {amp}: worst deviation {worst}");
        }
    }

    #[test]
    fn drive_and_mix_jumps_glide_without_clicks() {
        // a jump used to switch at once (a step of up to 0.24 here, plus ADAA crackle); gliding,
        // the transition is no rougher than the settings on either side of it
        let sr = 48000.0;
        let x = sine(sr, 220.0, 0.3, 48000);
        for mode in [SatMode::Warm, SatMode::Tape, SatMode::Crunch, SatMode::Fuzz] {
            for (from, to) in [((0.0, 1.0), (24.0, 1.0)), ((12.0, 1.0), (12.0, 0.3))] {
                let mut s = Saturator::new(sr);
                s.set_params(mode, from.0, from.1);
                let mut y = Vec::with_capacity(x.len());
                for (i, &v) in x.iter().enumerate() {
                    if i == 12000 {
                        s.set_params(mode, to.0, to.1);
                    }
                    y.push(s.process(v));
                }
                let steady = max_d2(&y[1000..12000]).max(max_d2(&y[36000..]));
                let worst = max_d2(&y[1000..]);
                assert!(worst < 1.2 * steady, "{mode:?} {from:?} -> {to:?}: {worst} vs steady {steady}");
            }
        }
    }

    #[test]
    fn fuzz_makes_odd_and_even_harmonics() {
        let sr = 48000.0;
        let x = sine(sr, 1000.0, 0.3, 65536);
        let mut s = Saturator::new(sr);
        s.set_params(SatMode::Fuzz, 18.0, 1.0);
        let y: Vec<f32> = x.iter().map(|&v| s.process(v)).collect();
        let m = tones(sr, &y, &[1000.0, 2000.0, 3000.0]);
        let (h2, h3) = (db(m[1] / m[0]), db(m[2] / m[0]));
        assert!(h2 > -20.0 && h3 > -20.0, "h2 {h2:.1} dB, h3 {h3:.1} dB");
        let pk = y.iter().fold(0.0f32, |a, v| a.max(v.abs()));
        assert!(pk < 0.3, "peak {pk}");
    }

    #[test]
    fn bitcrush_holds_and_quantises() {
        let sr = 48000.0;
        let mut s = Saturator::new(sr);
        s.set_params(SatMode::Bitcrush, 0.0, 1.0);
        s.set_extra(8.0, 8000.0, 20_000.0);
        let x = sine(sr, 440.0, 0.5, 48000);
        let y: Vec<f32> = x.iter().map(|&v| s.process(v)).collect();
        // 8 bits: a grid of 1/128 (full scale = 1)
        for v in &y[100..] {
            let q = v * 128.0;
            assert!((q - q.round()).abs() < 0.01, "{v} is off the grid");
        }
        // 8 kHz sample-and-hold at 48 kHz: every value is held for about 6 samples
        let mut runs = Vec::new();
        let mut len = 1;
        for w in y[100..].windows(2) {
            if (w[0] - w[1]).abs() < 1e-6 {
                len += 1;
            } else {
                runs.push(len);
                len = 1;
            }
        }
        assert!(runs.len() > 5000, "only {} changes", runs.len());
        assert!(runs[1..].iter().all(|&r| r >= 5), "a value was held for less than 5 samples");
    }

    #[test]
    fn tone_low_pass_darkens_every_curve() {
        let sr = 48000.0;
        let x: Vec<f32> = (0..65536)
            .map(|i| {
                let t = i as f32 / sr;
                0.1 * ((std::f32::consts::TAU * 300.0 * t).sin() + (std::f32::consts::TAU * 10000.0 * t).sin())
            })
            .collect();
        for mode in [SatMode::Warm, SatMode::Crunch, SatMode::Bitcrush] {
            let mut s = Saturator::new(sr);
            s.set_params(mode, 0.0, 1.0);
            s.set_extra(16.0, 24_000.0, 3000.0);
            let y: Vec<f32> = x.iter().map(|&v| s.process(v)).collect();
            let m = tones(sr, &y, &[300.0, 10000.0]);
            assert!(db(m[0] / 0.1).abs() < 0.5 && db(m[1] / 0.1) < -15.0, "{mode:?}: {m:?}");
        }
    }

    #[test]
    fn eq_jumps_glide_without_clicks() {
        let sr = 48000.0;
        let x = sine(sr, 1000.0, 0.2, 48000);
        let check = |y: &[f32], what: &str| {
            let steady = max_d2(&y[1000..12000]).max(max_d2(&y[36000..]));
            let worst = max_d2(&y[1000..]);
            assert!(worst < 1.2 * steady, "{what}: {worst} vs steady {steady}");
        };
        // tone: shelves, presence and Q all jump at once
        let a = ToneSettings { low_hz: 150.0, low_db: 0.0, pres_hz: 2000.0, pres_db: 0.0, pres_q: 0.9, air_hz: 12000.0, air_db: 0.0, analog: 0.0, kind: AnalogKind::Tube };
        let b = ToneSettings { low_hz: 400.0, low_db: 9.0, pres_hz: 1000.0, pres_db: 12.0, pres_q: 2.0, air_hz: 6000.0, air_db: 9.0, analog: 0.5, kind: AnalogKind::Tube };
        let mut t = ToneEq::new(sr);
        t.set(a);
        let y: Vec<f32> = x
            .iter()
            .enumerate()
            .map(|(i, &v)| {
                if i == 12000 {
                    t.set(b);
                }
                t.process(v)
            })
            .collect();
        check(&y, "tone");
        // clean-up EQ: low cut, bells and the low-pass (switched in from 20 kHz)
        let a = CleanEqSettings {
            hpf_hz: 80.0,
            hpf_24db: true,
            lpf_hz: 20000.0,
            mud_hz: 300.0,
            mud_db: 0.0,
            mud_q: 1.0,
            mid_hz: 2500.0,
            mid_db: 0.0,
            mid_q: 1.0,
            analog: 0.0,
            kind: AnalogKind::Tube,
        };
        let b = CleanEqSettings { hpf_hz: 400.0, lpf_hz: 5000.0, mud_hz: 600.0, mud_db: -9.0, mid_hz: 1000.0, mid_db: 6.0, mid_q: 2.0, analog: 1.0, ..a };
        let mut e = CleanEq::new(sr);
        e.set(a);
        let y: Vec<f32> = x
            .iter()
            .enumerate()
            .map(|(i, &v)| {
                if i == 12000 {
                    e.set(b);
                }
                e.process(v)
            })
            .collect();
        check(&y, "clean");
    }

    #[test]
    fn quiet_boosts_get_fewer_harmonics() {
        // breaths and room noise should not be excited like the singing: 30 dB less level now
        // gives about 20 dB less 2nd harmonic relative to the tone (it used to be 9 dB)
        let sr = 48000.0;
        let rel_h2 = |amp: f32| {
            let mut t = ToneEq::new(sr);
            t.set(tone_settings(1.0));
            let y: Vec<f32> = sine(sr, 3000.0, amp, 65536).iter().map(|&v| t.process(v)).collect();
            let m = tones(sr, &y, &[3000.0, 6000.0]);
            db(m[1] / m[0])
        };
        let (loud, quiet) = (rel_h2(0.1), rel_h2(0.1 * 10f32.powf(-1.5)));
        assert!(loud - quiet > 15.0, "loud {loud:.1} dB, quiet {quiet:.1} dB");
    }

    #[test]
    fn harmonics_never_thin_the_voice() {
        // a voice with overtones exactly where the harmonics land, at every phase: together they
        // may only get stronger (single ones can still dip a little: one polarity per order)
        let sr = 48000.0;
        for kind in [AnalogKind::Tube, AnalogKind::Iron] {
            for step in 0..8 {
                let ph = step as f32 * std::f32::consts::TAU / 8.0;
                let x: Vec<f32> = (0..72000)
                    .map(|i| {
                        let p = std::f32::consts::TAU * 3000.0 * i as f32 / sr;
                        0.15 * p.sin() + 0.03 * (2.0 * p + ph).sin() + 0.02 * (3.0 * p + ph).sin()
                    })
                    .collect();
                let run = |analog: f32| {
                    let mut t = ToneEq::new(sr);
                    t.set(ToneSettings { kind, ..tone_settings(analog) });
                    let y: Vec<f32> = x.iter().map(|&v| t.process(v)).collect();
                    tones(sr, &y, &[6000.0, 9000.0])
                };
                let (c, w) = (run(0.0), run(0.6));
let e = |m: &[f32]| m[0] * m[0] + m[1] * m[1];
                assert!(e(&w) > e(&c), "{kind:?} phase {step}: {c:?} -> {w:?}");
            }
        }
    }

    #[test]
    fn small_boosts_are_audible_and_types_differ() {
        let sr = 48000.0;
        let x = sine(sr, 3000.0, 0.14, 72000);
        let run = |db_: f32, kind| {
            let mut t = ToneEq::new(sr);
            t.set(ToneSettings { pres_db: db_, kind, ..tone_settings(1.0) });
            let y: Vec<f32> = x.iter().map(|&v| t.process(v)).collect();
            let m = tones(sr, &y, &[3000.0, 6000.0, 9000.0]);
            (db(m[1] / m[0]), db(m[2] / m[0]))
        };
        let (small, big) = (run(2.0, AnalogKind::Tube), run(6.0, AnalogKind::Tube));
        assert!(big.0 - small.0 < 6.0 && big.0 > small.0, "2 dB: {small:?}, 6 dB: {big:?}");
        let iron = run(6.0, AnalogKind::Iron);
        assert!(big.0 > big.1 + 5.0 && iron.1 > iron.0 + 2.0, "tube {big:?}, iron {iron:?}");
    }

    #[test]
    fn high_band_harmonics_do_not_fold_back() {
        // a presence boost at 6 kHz on a 13 kHz tone: its 3rd harmonic (39 kHz) folded back to
        // 9 kHz at about -30 dB, the 2nd (26 kHz) to 22 kHz
        let sr = 48000.0;
        let mut t = ToneEq::new(sr);
        t.set(ToneSettings { pres_hz: 6000.0, pres_db: 6.0, ..tone_settings(1.0) });
        let y: Vec<f32> = sine(sr, 13000.0, 0.1, 65536).iter().map(|&v| t.process(v)).collect();
        let m = tones(sr, &y, &[13000.0, 9000.0, 22000.0]);
        let (a3, a2) = (db(m[1] / m[0]), db(m[2] / m[0]));
        assert!(a3 < -60.0 && a2 < -25.0, "folded 3rd {a3:.1} dB, folded 2nd {a2:.1} dB");
    }

    #[test]
    fn de_essing_ducks_the_air_exciter() {
        let sr = 48000.0;
        let run = |duck_db: f32| {
            let mut t = ToneEq::new(sr);
            t.set(ToneSettings { pres_db: 0.0, air_hz: 12000.0, air_db: 6.0, ..tone_settings(1.0) });
            t.set_air_duck(duck_db);
            let y: Vec<f32> = sine(sr, 7000.0, 0.1, 65536).iter().map(|&v| t.process(v)).collect();
            tones(sr, &y, &[14000.0])[0]
        };
        let d = db(run(-6.0) / run(0.0));
        assert!((d + 12.0).abs() < 0.5, "air harmonics ducked by {d:.1} dB");
    }

    #[test]
    fn saturator_limits_large_signals() {
        let mut s = Saturator::new(48000.0);
        s.set_params(SatMode::Tape, 18.0, 1.0);
        let mut pk: f32 = 0.0;
        for i in 0..48000 {
            let x = (2.0 * std::f32::consts::PI * 220.0 * i as f32 / 48000.0).sin();
            pk = pk.max(s.process(x).abs());
        }
        assert!(pk < 0.3, "peak {pk}");
    }

    /// Magnitudes (linear, Hann window) at the given frequencies, from the last 32768 samples.
    fn tones(sr: f32, x: &[f32], freqs: &[f32]) -> Vec<f32> {
        use realfft::RealFftPlanner;
        let n = 32768;
        let seg = &x[x.len() - n..];
        let mut planner = RealFftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(n);
        let mut input: Vec<f32> =
            seg.iter().enumerate().map(|(i, v)| v * (0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / n as f32).cos())).collect();
        let mut out = fft.make_output_vec();
        fft.process(&mut input, &mut out).unwrap();
        freqs
            .iter()
            .map(|f| {
                let k = (f / sr * n as f32).round() as usize;
                (k.saturating_sub(3)..=(k + 3).min(out.len() - 1)).map(|j| out[j].norm()).fold(0.0, f32::max) * 4.0 / n as f32
            })
            .collect()
    }

    fn sine(sr: f32, f: f32, a: f32, n: usize) -> Vec<f32> {
        (0..n).map(|i| a * (std::f32::consts::TAU * f * i as f32 / sr).sin()).collect()
    }

    fn tone_settings(analog: f32) -> ToneSettings {
        ToneSettings { low_hz: 150.0, low_db: 0.0, pres_hz: 3000.0, pres_db: 6.0, pres_q: 0.9, air_hz: 12000.0, air_db: 0.0, analog, kind: AnalogKind::Tube }
    }

    #[test]
    fn analog_off_leaves_the_eq_untouched() {
        let sr = 48000.0;
        let x: Vec<f32> = (0..48000).map(|i| 0.2 * ((i as f32 * 0.031).sin() + (i as f32 * 0.43).sin())).collect();
        let mut a = ToneEq::new(sr);
        a.set(tone_settings(0.0));
        let mut b = ToneEq::new(sr);
        b.set(ToneSettings { analog: 0.6, pres_db: -6.0, ..tone_settings(0.0) }); // cuts never colour
        let mut r = ToneEq::new(sr);
        r.set(ToneSettings { pres_db: -6.0, ..tone_settings(0.0) });
        for &v in &x {
            let (ya, yb, yr) = (a.process(v), b.process(v), r.process(v));
            assert_eq!(yb, yr, "a cut with analog on must stay clean");
            assert!(ya.is_finite());
        }
    }

    #[test]
    fn boosts_get_harmonics_above_the_band() {
        let sr = 48000.0;
        let x = sine(sr, 3000.0, 0.1, 96000);
        let run = |analog: f32| {
            let mut t = ToneEq::new(sr);
            t.set(tone_settings(analog));
            x.iter().map(|&v| t.process(v)).collect::<Vec<f32>>()
        };
        let clean = tones(sr, &run(0.0), &[3000.0, 6000.0, 9000.0]);
        assert!(clean[1] / clean[0] < 1e-4, "clean EQ made harmonics: {clean:?}");
        let y = run(1.0);
        let m = tones(sr, &y, &[3000.0, 6000.0, 9000.0, 1500.0]);
        let db = |r: f32| 20.0 * r.log10();
        let (h2, h3) = (db(m[1] / m[0]), db(m[2] / m[0]));
        assert!((-24.0..-12.0).contains(&h2), "2nd harmonic {h2:.1} dB");
        assert!((-34.0..-18.0).contains(&h3), "3rd harmonic {h3:.1} dB");
        assert!(db(m[3] / m[0]) < -50.0, "nothing below the band: {:.1} dB", db(m[3] / m[0]));
        assert!((m[0] / clean[0] - 1.0).abs() < 0.12, "the boost itself stays: {} vs {}", m[0], clean[0]);
        // half the amount: about 6 dB less
        let half = tones(sr, &run(0.5), &[3000.0, 6000.0]);
        let d = h2 - db(half[1] / half[0]);
        assert!((4.5..7.5).contains(&d), "analog 50 % is {d:.1} dB below 100 %");
    }

    #[test]
    fn air_harmonics_stay_below_nyquist() {
        for sr in [44100.0f32, 48000.0] {
            let mut t = ToneEq::new(sr);
            t.set(ToneSettings { pres_db: 0.0, air_hz: 12000.0, air_db: 6.0, ..tone_settings(1.0) });
            let x = sine(sr, 7000.0, 0.1, 96000);
            let y: Vec<f32> = x.iter().map(|&v| t.process(v)).collect();
            let m = tones(sr, &y, &[7000.0, 14000.0, sr - 21000.0, sr - 14000.0]);
            let db = |r: f32| 20.0 * r.log10();
            assert!(db(m[1] / m[0]) > -30.0 && db(m[1] / m[0]) < -8.0, "{sr}: air harmonic {:.1} dB", db(m[1] / m[0]));
            assert!(db(m[2] / m[0]) < -70.0 && db(m[3] / m[0]) < -70.0, "{sr}: aliasing {:?}", m);
        }
    }

    #[test]
    fn analog_is_stable_on_loud_and_quiet_signals() {
        let sr = 48000.0;
        let mut e = CleanEq::new(sr);
        e.set(CleanEqSettings {
            hpf_hz: 80.0,
            hpf_24db: true,
            lpf_hz: 20000.0,
            mud_hz: 250.0,
            mud_db: 6.0,
            mud_q: 1.0,
            mid_hz: 2000.0,
            mid_db: 6.0,
            mid_q: 1.0,
            analog: 1.0,
            kind: AnalogKind::Iron,
        });
        let mut rng = super::super::util::Rng::new(3);
        let mut peak = 0.0f32;
        for i in 0..96000 {
            let level = if i < 48000 { 1.0 } else { 1e-4 };
            let y = e.process(level * rng.next_f32());
            assert!(y.is_finite());
            peak = peak.max(y.abs());
        }
        assert!(peak < 8.0, "peak {peak}");
    }

    #[test]
    fn clean_eq_hpf_removes_rumble() {
        let sr = 48000.0;
        let mut eq = CleanEq::new(sr);
        eq.set(CleanEqSettings {
            hpf_hz: 100.0,
            hpf_24db: true,
            lpf_hz: 20000.0,
            mud_hz: 300.0,
            mud_db: 0.0,
            mud_q: 1.0,
            mid_hz: 1000.0,
            mid_db: 0.0,
            mid_q: 1.0,
            analog: 0.0,
            kind: AnalogKind::Tube,
        });
        let mut pk: f32 = 0.0;
        for i in 0..96000 {
            let x = (2.0 * std::f32::consts::PI * 30.0 * i as f32 / sr).sin();
            let y = eq.process(x);
            if i > 48000 {
                pk = pk.max(y.abs());
            }
        }
        assert!(pk < 0.02, "30 Hz leaked: {pk}");
    }
}

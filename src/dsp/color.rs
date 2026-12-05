//! Tone shaping: clean-up EQ, tone/air EQ and anti-aliased saturation.

use super::biquad::{Biquad, Coeffs, BUTTER4_Q};

// ---------------------------------------------------------------------------------------------
// "Analog" harmonics for boosting EQ bands
// ---------------------------------------------------------------------------------------------

/// Level (peak) of a band's boost at which the harmonic mix is exactly as designed: about what
/// a few dB of boost add to a vocal at -18 dBFS.
const HARM_REF: f32 = 0.02;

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

/// Harmonics for one boosting band, the way the tube or transformer stage of an analog EQ
/// colours a boost: what the band adds is turned into 2nd and 3rd harmonics (Chebyshev
/// polynomials of the signal normalised to its own level, a little more on loud parts) and only
/// what lies above the band is mixed in. Cuts never make harmonics.
#[derive(Clone, Copy, Default)]
struct Harmonics {
    target: f32,
    gain: f32,
    glide: f32,
    k2: f32,
    k3: f32,
    env: f32,
    att: f32,
    rel: f32,
    drive: f32,
    tick: u32,
    hp: [Biquad; 2],
}

impl Harmonics {
    /// `above_hz`: products below this are dropped; `gain` 0 = off.
    fn configure(&mut self, sr: f32, above_hz: f32, gain: f32, k2: f32, k3: f32) {
        self.target = gain.max(0.0);
        self.k2 = k2;
        self.k3 = k3;
        self.att = 1.0 - (-1.0 / (0.002 * sr)).exp();
        self.rel = 1.0 - (-1.0 / (0.040 * sr)).exp();
        self.glide = 1.0 - (-1.0 / (0.010 * sr)).exp();
        let f = above_hz.min(sr * 0.45);
        self.hp[0].set(Coeffs::highpass(sr, f, BUTTER4_Q[0]));
        self.hp[1].set(Coeffs::highpass(sr, f, BUTTER4_Q[1]));
    }

    #[inline]
    fn active(&self) -> bool {
        self.target > 0.0 || self.gain > 1e-6
    }

    fn reset(&mut self) {
        self.env = 0.0;
        self.gain = self.target;
        self.drive = 1.0;
        self.hp.iter_mut().for_each(|b| b.reset());
    }

    #[inline]
    fn process(&mut self, b: f32) -> f32 {
        self.gain += (self.target - self.gain) * self.glide;
        let e = b * b;
        self.env += (e - self.env) * if e > self.env { self.att } else { self.rel };
        // peak amplitude of a sine with this mean square
        let a = (2.0 * self.env).sqrt();
        self.tick += 1;
        if self.tick >= 16 {
            self.tick = 0;
            self.drive = (a / HARM_REF).max(1e-6).powf(0.15).clamp(0.6, 1.4);
        }
        // normalised to a unit sine, Chebyshev polynomials give clean 2nd and 3rd harmonics;
        // louder parts get more of them, like a real tube or transformer stage
        let u = soft_limit(b / (a + 1e-6));
        let u2 = u * u;
        let d2 = self.drive * self.drive;
        let h = a * d2 * (self.k2 * (2.0 * u2 - 1.0) + self.k3 * self.drive * (4.0 * u2 - 3.0) * u);
        let y = self.hp[0].process(h);
        self.hp[1].process(y) * self.gain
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
}

pub struct CleanEq {
    sr: f32,
    hp: [Biquad; 2],
    lp: [Biquad; 2],
    mud: Biquad,
    mid: Biquad,
    h_mud: Harmonics,
    h_mid: Harmonics,
    cur: Option<CleanEqSettings>,
    lpf_active: bool,
}

impl CleanEq {
    pub fn new(sr: f32) -> Self {
        Self {
            sr,
            hp: [Biquad::default(); 2],
            lp: [Biquad::default(); 2],
            mud: Biquad::default(),
            mid: Biquad::default(),
            h_mud: Harmonics::default(),
            h_mid: Harmonics::default(),
            cur: None,
            lpf_active: false,
        }
    }

    pub fn reset(&mut self) {
        self.hp.iter_mut().for_each(|b| b.reset());
        self.lp.iter_mut().for_each(|b| b.reset());
        self.mud.reset();
        self.mid.reset();
        self.h_mud.reset();
        self.h_mid.reset();
    }

    pub fn set(&mut self, s: CleanEqSettings) {
        if self.cur == Some(s) {
            return;
        }
        let sr = self.sr;
        if s.hpf_24db {
            self.hp[0].set(Coeffs::highpass(sr, s.hpf_hz, BUTTER4_Q[0]));
            self.hp[1].set(Coeffs::highpass(sr, s.hpf_hz, BUTTER4_Q[1]));
        } else {
            self.hp[0].set(Coeffs::highpass(sr, s.hpf_hz, 0.707));
            self.hp[1].set(Coeffs::identity());
        }
        self.lpf_active = s.lpf_hz < 19_500.0 && s.lpf_hz < sr * 0.45;
        self.lp[0].set(Coeffs::lowpass(sr, s.lpf_hz, BUTTER4_Q[0]));
        self.lp[1].set(Coeffs::lowpass(sr, s.lpf_hz, BUTTER4_Q[1]));
        self.mud.set(Coeffs::peaking(sr, s.mud_hz, s.mud_q, s.mud_db));
        self.mid.set(Coeffs::peaking(sr, s.mid_hz, s.mid_q, s.mid_db));
        let amt = |db: f32| if db > 0.0 { s.analog.clamp(0.0, 1.0) } else { 0.0 };
        self.h_mud.configure(sr, 1.5 * s.mud_hz, amt(s.mud_db), 0.30, 0.12);
        self.h_mid.configure(sr, 1.5 * s.mid_hz, amt(s.mid_db), 0.25, 0.12);
        self.cur = Some(s);
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let y0 = self.hp[0].process(x);
        let mut y = self.hp[1].process(y0);
        if self.lpf_active {
            let y1 = self.lp[0].process(y);
            y = self.lp[1].process(y1);
        }
        let m = self.mud.process(y);
        let d = self.mid.process(m);
        let mut out = d;
        // what each boosting bell adds, turned into harmonics
        if self.h_mud.active() {
            out += self.h_mud.process(m - y);
        }
        if self.h_mid.active() {
            out += self.h_mid.process(d - m);
        }
        out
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
}

pub struct ToneEq {
    sr: f32,
    low: Biquad,
    pres: Biquad,
    air: Biquad,
    h_low: Harmonics,
    h_pres: Harmonics,
    h_air: Harmonics,
    /// band an octave below the air shelf, the source of the air harmonics
    air_src: [Biquad; 2],
    /// what lies below the low shelf, the source of its harmonics, and the shelf's boost factor
    low_src: [Biquad; 2],
    low_boost: f32,
    cur: Option<ToneSettings>,
}

impl ToneEq {
    pub fn new(sr: f32) -> Self {
        Self {
            sr,
            low: Biquad::default(),
            pres: Biquad::default(),
            air: Biquad::default(),
            h_low: Harmonics::default(),
            h_pres: Harmonics::default(),
            h_air: Harmonics::default(),
            air_src: [Biquad::default(); 2],
            low_src: [Biquad::default(); 2],
            low_boost: 0.0,
            cur: None,
        }
    }

    pub fn reset(&mut self) {
        self.low.reset();
        self.pres.reset();
        self.air.reset();
        self.h_low.reset();
        self.h_pres.reset();
        self.h_air.reset();
        self.air_src.iter_mut().for_each(|b| b.reset());
        self.low_src.iter_mut().for_each(|b| b.reset());
    }

    pub fn set(&mut self, s: ToneSettings) {
        if self.cur == Some(s) {
            return;
        }
        let sr = self.sr;
        self.low.set(Coeffs::low_shelf(sr, s.low_hz, 0.707, s.low_db));
        self.pres.set(Coeffs::peaking(sr, s.pres_hz, s.pres_q, s.pres_db));
        // gentle, wide "air" shelf (Q 0.5 = smooth Baxandall-like slope)
        let air_hz = s.air_hz.min(sr * 0.42);
        self.air.set(Coeffs::high_shelf(sr, air_hz, 0.5, s.air_db));
        let analog = s.analog.clamp(0.0, 1.0);
        let amt = |db: f32| if db > 0.0 { analog } else { 0.0 };
        // low shelf: harmonics only from what really lies below the shelf (a voice whose
        // fundamental sits higher gets none; the shelf's own transition would put phase-shifted
        // copies on the voice's overtones and thin them out instead of warming)
        self.h_low.configure(sr, 1.5 * s.low_hz, amt(s.low_db), 0.35, 0.15);
        self.low_boost = 10f32.powf(s.low_db.max(0.0) / 20.0) - 1.0;
        self.low_src[0].set(Coeffs::lowpass(sr, s.low_hz, BUTTER4_Q[0]));
        self.low_src[1].set(Coeffs::lowpass(sr, s.low_hz, BUTTER4_Q[1]));
        self.h_pres.configure(sr, 1.5 * s.pres_hz, amt(s.pres_db), 0.25, 0.10);
        // air: an exciter. The shelf's own band would put its harmonics above Nyquist, so they
        // come from the octave below (2nd harmonic only, kept under Nyquist) and land in the air
        // band, as much as the shelf boosts.
        let air_amt = if s.air_db > 0.0 { analog * (10f32.powf(s.air_db / 20.0) - 1.0).min(2.0) } else { 0.0 };
        self.h_air.configure(sr, 0.8 * air_hz, air_amt, 0.35, 0.0);
        self.air_src[0].set(Coeffs::highpass(sr, 0.5 * air_hz, 0.707));
        self.air_src[1].set(Coeffs::lowpass(sr, (0.9 * air_hz).min(0.23 * sr), 0.707));
        self.cur = Some(s);
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let l = self.low.process(x);
        let p = self.pres.process(l);
        let mut out = self.air.process(p);
        if self.h_low.active() {
            let s0 = self.low_src[0].process(x);
            let s = self.low_src[1].process(s0) * self.low_boost;
            out += self.h_low.process(s);
        }
        if self.h_pres.active() {
            out += self.h_pres.process(p - l);
        }
        if self.h_air.active() {
            let s0 = self.air_src[0].process(x);
            let s = self.air_src[1].process(s0);
            out += self.h_air.process(s);
        }
        out
    }
}

// ---------------------------------------------------------------------------------------------
// Saturation with first-order anti-derivative anti-aliasing (ADAA)
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SatMode {
    Warm,
    Tape,
    Crunch,
}

/// log(cosh(x)) without overflow.
#[inline]
fn log_cosh(x: f64) -> f64 {
    let a = x.abs();
    a + (-2.0 * a).exp().ln_1p() - std::f64::consts::LN_2
}

pub struct Saturator {
    mode: SatMode,
    drive: f64,
    mix: f32,
    bias: f64,
    tanh_bias: f64,
    x1: f64,
    f1: f64,
    tape_lp: f32,
    tape_c: f32,
    dc_x1: f32,
    dc_y1: f32,
    sr: f32,
}

impl Saturator {
    pub fn new(sr: f32) -> Self {
        let mut s = Self {
            mode: SatMode::Warm,
            drive: 1.0,
            mix: 1.0,
            bias: 0.0,
            tanh_bias: 0.0,
            x1: 0.0,
            f1: 0.0,
            tape_lp: 0.0,
            tape_c: 0.0,
            dc_x1: 0.0,
            dc_y1: 0.0,
            sr,
        };
        s.set_params(SatMode::Warm, 6.0, 1.0);
        s
    }

    pub fn set_params(&mut self, mode: SatMode, drive_db: f32, mix: f32) {
        if mode != self.mode {
            self.x1 = 0.0;
            self.f1 = 0.0;
        }
        self.mode = mode;
        self.drive = 10f64.powf(drive_db as f64 / 20.0);
        self.mix = mix.clamp(0.0, 1.0);
        self.bias = if mode == SatMode::Warm { 0.25 } else { 0.0 };
        self.tanh_bias = self.bias.tanh();
        // tape: the harder you hit it, the darker it gets
        let cutoff = (17_000.0 - drive_db * 250.0).clamp(7_000.0, 18_000.0).min(self.sr * 0.45);
        self.tape_c = (-2.0 * std::f32::consts::PI * cutoff / self.sr).exp();
    }

    pub fn reset(&mut self) {
        self.x1 = 0.0;
        self.f1 = self.antideriv(0.0);
        self.tape_lp = 0.0;
        self.dc_x1 = 0.0;
        self.dc_y1 = 0.0;
    }

    #[inline]
    fn shape(&self, x: f64) -> f64 {
        match self.mode {
            SatMode::Warm => (x + self.bias).tanh() - self.tanh_bias,
            SatMode::Tape => x.tanh(),
            SatMode::Crunch => x.clamp(-1.0, 1.0),
        }
    }

    #[inline]
    fn antideriv(&self, x: f64) -> f64 {
        match self.mode {
            SatMode::Warm => log_cosh(x + self.bias) - x * self.tanh_bias,
            SatMode::Tape => log_cosh(x),
            SatMode::Crunch => {
                if x.abs() <= 1.0 {
                    0.5 * x * x
                } else {
                    x.abs() - 0.5
                }
            }
        }
    }

    /// Slope at zero, used to keep small signals at unity gain.
    #[inline]
    fn small_signal_gain(&self) -> f64 {
        match self.mode {
            SatMode::Warm => 1.0 - self.tanh_bias * self.tanh_bias,
            _ => 1.0,
        }
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let u = x as f64 * self.drive;
        let fu = self.antideriv(u);
        let d = u - self.x1;
        let y = if d.abs() > 1e-6 {
            (fu - self.f1) / d
        } else {
            self.shape(0.5 * (u + self.x1))
        };
        self.x1 = u;
        self.f1 = fu;
        let mut y = (y / (self.drive * self.small_signal_gain())) as f32;
        if self.mode == SatMode::Tape {
            self.tape_lp = y + (self.tape_lp - y) * self.tape_c;
            y = self.tape_lp;
        }
        // DC blocker (the warm mode is asymmetric)
        let dc = y - self.dc_x1 + 0.9995 * self.dc_y1;
        self.dc_x1 = y;
        self.dc_y1 = dc;
        x + (dc - x) * self.mix
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saturator_small_signal_is_near_unity() {
        for mode in [SatMode::Warm, SatMode::Tape, SatMode::Crunch] {
            let mut s = Saturator::new(48000.0);
            s.set_params(mode, 6.0, 1.0);
            let mut err: f32 = 0.0;
            let mut prev_in = 0.0;
            for i in 0..48000 {
                let x = 0.001 * (2.0 * std::f32::consts::PI * 220.0 * i as f32 / 48000.0).sin();
                let y = s.process(x);
                if i > 4800 {
                    // ADAA adds half a sample of delay, compare against the midpoint
                    err = err.max((y - 0.5 * (x + prev_in)).abs());
                }
                prev_in = x;
            }
            assert!(err < 0.0002, "{mode:?} small-signal error {err}");
        }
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
        ToneSettings { low_hz: 150.0, low_db: 0.0, pres_hz: 3000.0, pres_db: 6.0, pres_q: 0.9, air_hz: 12000.0, air_db: 0.0, analog }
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

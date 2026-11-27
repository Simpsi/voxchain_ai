//! Tone shaping: clean-up EQ, tone/air EQ and anti-aliased saturation.

use super::biquad::{Biquad, Coeffs, BUTTER4_Q};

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
}

pub struct CleanEq {
    sr: f32,
    hp: [Biquad; 2],
    lp: [Biquad; 2],
    mud: Biquad,
    mid: Biquad,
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
            cur: None,
            lpf_active: false,
        }
    }

    pub fn reset(&mut self) {
        self.hp.iter_mut().for_each(|b| b.reset());
        self.lp.iter_mut().for_each(|b| b.reset());
        self.mud.reset();
        self.mid.reset();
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
        y = self.mud.process(y);
        self.mid.process(y)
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
}

pub struct ToneEq {
    sr: f32,
    low: Biquad,
    pres: Biquad,
    air: Biquad,
    cur: Option<ToneSettings>,
}

impl ToneEq {
    pub fn new(sr: f32) -> Self {
        Self {
            sr,
            low: Biquad::default(),
            pres: Biquad::default(),
            air: Biquad::default(),
            cur: None,
        }
    }

    pub fn reset(&mut self) {
        self.low.reset();
        self.pres.reset();
        self.air.reset();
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
        self.cur = Some(s);
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        self.air.process(self.pres.process(self.low.process(x)))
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

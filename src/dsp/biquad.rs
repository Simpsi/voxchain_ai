//! RBJ-cookbook biquads in transposed direct form II (f64 state for low-frequency precision).

use std::f64::consts::PI;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Coeffs {
    pub b0: f64,
    pub b1: f64,
    pub b2: f64,
    pub a1: f64,
    pub a2: f64,
}

impl Default for Coeffs {
    fn default() -> Self {
        Self::identity()
    }
}

#[inline]
fn clamp_freq(sr: f32, f: f32) -> f64 {
    (f as f64).clamp(5.0, sr as f64 * 0.49)
}

impl Coeffs {
    pub fn identity() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
        }
    }

    fn norm(b0: f64, b1: f64, b2: f64, a0: f64, a1: f64, a2: f64) -> Self {
        Self {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
        }
    }

    pub fn lowpass(sr: f32, f: f32, q: f32) -> Self {
        let w0 = 2.0 * PI * clamp_freq(sr, f) / sr as f64;
        let (s, c) = w0.sin_cos();
        let alpha = s / (2.0 * q.max(0.05) as f64);
        Self::norm(
            (1.0 - c) / 2.0,
            1.0 - c,
            (1.0 - c) / 2.0,
            1.0 + alpha,
            -2.0 * c,
            1.0 - alpha,
        )
    }

    pub fn highpass(sr: f32, f: f32, q: f32) -> Self {
        let w0 = 2.0 * PI * clamp_freq(sr, f) / sr as f64;
        let (s, c) = w0.sin_cos();
        let alpha = s / (2.0 * q.max(0.05) as f64);
        Self::norm(
            (1.0 + c) / 2.0,
            -(1.0 + c),
            (1.0 + c) / 2.0,
            1.0 + alpha,
            -2.0 * c,
            1.0 - alpha,
        )
    }

    /// Band-pass with 0 dB peak gain.
    pub fn bandpass(sr: f32, f: f32, q: f32) -> Self {
        let w0 = 2.0 * PI * clamp_freq(sr, f) / sr as f64;
        let (s, c) = w0.sin_cos();
        let alpha = s / (2.0 * q.max(0.05) as f64);
        Self::norm(alpha, 0.0, -alpha, 1.0 + alpha, -2.0 * c, 1.0 - alpha)
    }

    pub fn peaking(sr: f32, f: f32, q: f32, gain_db: f32) -> Self {
        if gain_db.abs() < 0.01 {
            return Self::identity();
        }
        let a = 10f64.powf(gain_db as f64 / 40.0);
        let w0 = 2.0 * PI * clamp_freq(sr, f) / sr as f64;
        let (s, c) = w0.sin_cos();
        let alpha = s / (2.0 * q.max(0.05) as f64);
        Self::norm(
            1.0 + alpha * a,
            -2.0 * c,
            1.0 - alpha * a,
            1.0 + alpha / a,
            -2.0 * c,
            1.0 - alpha / a,
        )
    }

    pub fn low_shelf(sr: f32, f: f32, q: f32, gain_db: f32) -> Self {
        if gain_db.abs() < 0.01 {
            return Self::identity();
        }
        let a = 10f64.powf(gain_db as f64 / 40.0);
        let w0 = 2.0 * PI * clamp_freq(sr, f) / sr as f64;
        let (s, c) = w0.sin_cos();
        let alpha = s / (2.0 * q.max(0.05) as f64);
        let sa = 2.0 * a.sqrt() * alpha;
        Self::norm(
            a * ((a + 1.0) - (a - 1.0) * c + sa),
            2.0 * a * ((a - 1.0) - (a + 1.0) * c),
            a * ((a + 1.0) - (a - 1.0) * c - sa),
            (a + 1.0) + (a - 1.0) * c + sa,
            -2.0 * ((a - 1.0) + (a + 1.0) * c),
            (a + 1.0) + (a - 1.0) * c - sa,
        )
    }

    pub fn high_shelf(sr: f32, f: f32, q: f32, gain_db: f32) -> Self {
        if gain_db.abs() < 0.01 {
            return Self::identity();
        }
        let a = 10f64.powf(gain_db as f64 / 40.0);
        let w0 = 2.0 * PI * clamp_freq(sr, f) / sr as f64;
        let (s, c) = w0.sin_cos();
        let alpha = s / (2.0 * q.max(0.05) as f64);
        let sa = 2.0 * a.sqrt() * alpha;
        Self::norm(
            a * ((a + 1.0) + (a - 1.0) * c + sa),
            -2.0 * a * ((a - 1.0) + (a + 1.0) * c),
            a * ((a + 1.0) + (a - 1.0) * c - sa),
            (a + 1.0) - (a - 1.0) * c + sa,
            2.0 * ((a - 1.0) - (a + 1.0) * c),
            (a + 1.0) - (a - 1.0) * c - sa,
        )
    }

    /// Magnitude response in dB at frequency `f` (used by tests and the GUI).
    pub fn magnitude_db(&self, sr: f32, f: f32) -> f32 {
        let w = 2.0 * PI * f as f64 / sr as f64;
        let (s1, c1) = w.sin_cos();
        let (s2, c2) = (2.0 * w).sin_cos();
        let nr = self.b0 + self.b1 * c1 + self.b2 * c2;
        let ni = -(self.b1 * s1 + self.b2 * s2);
        let dr = 1.0 + self.a1 * c1 + self.a2 * c2;
        let di = -(self.a1 * s1 + self.a2 * s2);
        let num = (nr * nr + ni * ni).sqrt();
        let den = (dr * dr + di * di).sqrt().max(1e-30);
        (20.0 * (num / den).log10()) as f32
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Biquad {
    pub c: Coeffs,
    z1: f64,
    z2: f64,
}

impl Biquad {
    pub fn new(c: Coeffs) -> Self {
        Self { c, z1: 0.0, z2: 0.0 }
    }

    #[inline]
    pub fn set(&mut self, c: Coeffs) {
        self.c = c;
    }

    pub fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let x = x as f64;
        let y = self.c.b0 * x + self.z1;
        self.z1 = self.c.b1 * x - self.c.a1 * y + self.z2;
        self.z2 = self.c.b2 * x - self.c.a2 * y;
        // flush denormals in the state
        if self.z1.abs() < 1e-25 {
            self.z1 = 0.0;
        }
        if self.z2.abs() < 1e-25 {
            self.z2 = 0.0;
        }
        y as f32
    }
}

/// Two independent biquads side by side (left/right, or two bands), in one SIMD register. Gives
/// exactly what two [`Biquad`]s give.
#[derive(Clone, Copy, Debug)]
pub struct Biquad2 {
    b0: [f64; 2],
    b1: [f64; 2],
    b2: [f64; 2],
    a1: [f64; 2],
    a2: [f64; 2],
    z1: [f64; 2],
    z2: [f64; 2],
}

impl Default for Biquad2 {
    fn default() -> Self {
        Self::new([Coeffs::identity(); 2])
    }
}

impl Biquad2 {
    pub fn new(c: [Coeffs; 2]) -> Self {
        let z = [0.0; 2];
        let mut b = Self { b0: z, b1: z, b2: z, a1: z, a2: z, z1: z, z2: z };
        b.set(c);
        b
    }

    pub fn set(&mut self, c: [Coeffs; 2]) {
        self.b0 = c.map(|c| c.b0);
        self.b1 = c.map(|c| c.b1);
        self.b2 = c.map(|c| c.b2);
        self.a1 = c.map(|c| c.a1);
        self.a2 = c.map(|c| c.a2);
    }

    pub fn reset(&mut self) {
        self.z1 = [0.0; 2];
        self.z2 = [0.0; 2];
    }

    #[inline(always)]
    pub fn process(&mut self, x: [f32; 2]) -> [f32; 2] {
        self.process_first::<2>(x)
    }

    /// Runs only the first `M` of the two (the other one rests, its output is 0).
    #[inline(always)]
    pub fn process_first<const M: usize>(&mut self, x: [f32; 2]) -> [f32; 2] {
        // flush denormals in the state
        let flush = |z: f64| if z.abs() < 1e-25 { 0.0 } else { z };
        let mut y = [0.0f64; 2];
        for i in 0..M {
            let v = x[i] as f64;
            y[i] = self.b0[i] * v + self.z1[i];
            self.z1[i] = flush(self.b1[i] * v - self.a1[i] * y[i] + self.z2[i]);
            self.z2[i] = flush(self.b2[i] * v - self.a2[i] * y[i]);
        }
        [y[0] as f32, y[1] as f32]
    }
}

/// Butterworth Qs for a 4th order (24 dB/oct) response built from two biquads.
pub const BUTTER4_Q: [f32; 2] = [0.541_196_1, 1.306_563];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peaking_gain_at_center() {
        let c = Coeffs::peaking(48000.0, 1000.0, 1.0, 6.0);
        assert!((c.magnitude_db(48000.0, 1000.0) - 6.0).abs() < 0.05);
        assert!(c.magnitude_db(48000.0, 50.0).abs() < 0.3);
    }

    #[test]
    fn shelves() {
        let ls = Coeffs::low_shelf(48000.0, 200.0, 0.707, -6.0);
        assert!((ls.magnitude_db(48000.0, 20.0) + 6.0).abs() < 0.3);
        assert!(ls.magnitude_db(48000.0, 5000.0).abs() < 0.3);
        let hs = Coeffs::high_shelf(48000.0, 8000.0, 0.707, 6.0);
        assert!((hs.magnitude_db(48000.0, 20000.0) - 6.0).abs() < 0.6);
        assert!(hs.magnitude_db(48000.0, 200.0).abs() < 0.2);
    }

    #[test]
    fn highpass_cut() {
        let c = Coeffs::highpass(48000.0, 100.0, 0.707);
        assert!((c.magnitude_db(48000.0, 100.0) + 3.01).abs() < 0.1);
        assert!(c.magnitude_db(48000.0, 25.0) < -20.0);
        assert!(c.magnitude_db(48000.0, 2000.0).abs() < 0.1);
    }

    #[test]
    fn biquad_runs_stable() {
        let mut b = Biquad::new(Coeffs::lowpass(44100.0, 1000.0, 0.707));
        let mut last = 0.0;
        for _ in 0..10000 {
            last = b.process(1.0);
        }
        assert!((last - 1.0).abs() < 1e-4);
    }
}

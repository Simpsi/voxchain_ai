//! Small DSP helpers shared by all modules.

#[inline]
pub fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db * 0.05)
}

#[inline]
pub fn gain_to_db(g: f32) -> f32 {
    20.0 * g.abs().max(1e-12).log10()
}

/// Coefficient of a one-pole smoother with the given time constant.
/// `rate` is the rate at which the smoother is advanced (samples per second).
#[inline]
pub fn tc_coeff(ms: f32, rate: f32) -> f32 {
    if ms <= 0.0 || rate <= 0.0 {
        0.0
    } else {
        (-1.0 / (ms * 0.001 * rate)).exp()
    }
}

/// One-pole exponential smoother (used for gains, mix amounts and filter frequencies).
#[derive(Clone, Copy, Debug)]
pub struct Smooth {
    pub value: f32,
    target: f32,
    coeff: f32,
}

impl Smooth {
    pub fn new(value: f32) -> Self {
        Self {
            value,
            target: value,
            coeff: 0.0,
        }
    }

    pub fn set_time(&mut self, ms: f32, rate: f32) {
        self.coeff = tc_coeff(ms, rate);
    }

    #[inline]
    pub fn set_target(&mut self, t: f32) {
        self.target = t;
    }

    #[inline]
    pub fn target(&self) -> f32 {
        self.target
    }

    pub fn snap(&mut self, v: f32) {
        self.value = v;
        self.target = v;
    }

    #[inline]
    pub fn next(&mut self) -> f32 {
        self.value = self.step();
        self.value
    }

    #[inline]
    fn step(&self) -> f32 {
        let v = self.target + (self.value - self.target) * self.coeff;
        if (v - self.target).abs() < 1e-7 {
            self.target
        } else {
            v
        }
    }

    /// Whether the value stands still until the next target: it is there, or as close as it gets
    /// (just before most targets the steps get so small that they round away).
    #[inline]
    pub fn is_still(&self) -> bool {
        self.step() == self.value
    }

    /// The next `out.len()` values.
    pub fn fill(&mut self, out: &mut [f32]) {
        if self.is_still() {
            out.fill(self.value);
        } else {
            out.iter_mut().for_each(|v| *v = self.next());
        }
    }

    /// Multiplies a block with the smoothed value.
    pub fn apply(&mut self, x: &mut [f32]) {
        if self.is_still() {
            let g = self.value;
            x.iter_mut().for_each(|v| *v *= g);
        } else {
            x.iter_mut().for_each(|v| *v *= self.next());
        }
    }
}

/// Largest magnitude in `x` and `p`.
#[inline]
pub fn peak(p: f32, x: &[f32]) -> f32 {
    x.iter().fold(p, |p, v| p.max(v.abs()))
}

/// Simple ring-buffer delay line with fractional (linear / cubic) reads.
#[derive(Clone, Debug)]
pub struct DelayLine {
    buf: Vec<f32>,
    mask: usize,
    pos: usize,
}

impl DelayLine {
    /// Allocates a power-of-two buffer that can hold at least `max_len` samples of delay.
    pub fn new(max_len: usize) -> Self {
        let size = (max_len + 4).next_power_of_two().max(8);
        Self {
            buf: vec![0.0; size],
            mask: size - 1,
            pos: 0,
        }
    }

    pub fn capacity(&self) -> usize {
        self.buf.len() - 4
    }

    pub fn clear(&mut self) {
        self.buf.iter_mut().for_each(|x| *x = 0.0);
    }

    #[inline]
    pub fn write(&mut self, x: f32) {
        self.pos = (self.pos + 1) & self.mask;
        self.buf[self.pos] = x;
    }

    /// Writes a block (at most the length of the buffer).
    pub fn write_block(&mut self, x: &[f32]) {
        let at = (self.pos + 1) & self.mask;
        let (a, b) = x.split_at(x.len().min(self.buf.len() - at));
        self.buf[at..at + a.len()].copy_from_slice(a);
        self.buf[..b.len()].copy_from_slice(b);
        self.pos = (self.pos + x.len()) & self.mask;
    }

    /// Reads a stretch of the past, oldest first; its last sample has the delay `d`.
    pub fn read_block(&self, d: usize, out: &mut [f32]) {
        let at = (self.pos + 1).wrapping_sub(d + out.len()) & self.mask;
        let n = out.len().min(self.buf.len() - at);
        let (a, b) = out.split_at_mut(n);
        a.copy_from_slice(&self.buf[at..at + a.len()]);
        b.copy_from_slice(&self.buf[..b.len()]);
    }

    /// Integer delay read: `d = 0` returns the most recently written sample.
    #[inline]
    pub fn read_int(&self, d: usize) -> f32 {
        self.buf[(self.pos.wrapping_sub(d)) & self.mask]
    }

    /// Linear-interpolated fractional read.
    #[inline]
    pub fn read(&self, d: f32) -> f32 {
        let d = d.max(0.0);
        let i = d as usize;
        let f = d - i as f32;
        let a = self.read_int(i);
        let b = self.read_int(i + 1);
        a + (b - a) * f
    }

    /// Cubic (Hermite) fractional read, smoother for modulated delays.
    #[inline]
    pub fn read_cubic(&self, d: f32) -> f32 {
        let d = d.max(1.0);
        let i = d as usize;
        let f = d - i as f32;
        let xm1 = self.read_int(i - 1);
        let x0 = self.read_int(i);
        let x1 = self.read_int(i + 1);
        let x2 = self.read_int(i + 2);
        cubic(xm1, x0, x1, x2, f)
    }
}

/// Cubic (Hermite) interpolation between `x0` and `x1`.
#[inline(always)]
pub fn cubic(xm1: f32, x0: f32, x1: f32, x2: f32, f: f32) -> f32 {
    let c1 = 0.5 * (x1 - xm1);
    let c2 = xm1 - 2.5 * x0 + 2.0 * x1 - 0.5 * x2;
    let c3 = 0.5 * (x2 - xm1) + 1.5 * (x0 - x1);
    ((c3 * f + c2) * f + c1) * f + x0
}

/// Peak envelope follower with separate attack and release (linear domain).
#[derive(Clone, Copy, Debug, Default)]
pub struct EnvFollower {
    pub env: f32,
    att: f32,
    rel: f32,
}

impl EnvFollower {
    pub fn new(attack_ms: f32, release_ms: f32, sr: f32) -> Self {
        Self {
            env: 0.0,
            att: tc_coeff(attack_ms, sr),
            rel: tc_coeff(release_ms, sr),
        }
    }

    pub fn set_times(&mut self, attack_ms: f32, release_ms: f32, sr: f32) {
        self.att = tc_coeff(attack_ms, sr);
        self.rel = tc_coeff(release_ms, sr);
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let a = x.abs();
        let c = if a > self.env { self.att } else { self.rel };
        self.env = a + (self.env - a) * c;
        self.env
    }
}

/// Removes NaN/inf and denormal-range values from a feedback path.
#[inline]
pub fn sanitize(x: f32) -> f32 {
    if x.is_finite() {
        if x.abs() < 1e-20 {
            0.0
        } else {
            x
        }
    } else {
        0.0
    }
}

/// Deterministic tiny PRNG (xorshift) for reverb delay jitter etc.
pub struct Rng(u32);
impl Rng {
    pub fn new(seed: u32) -> Self {
        Self(seed.max(1))
    }
    pub fn next_f32(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        (x as f32) / (u32::MAX as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn db_roundtrip() {
        for db in [-60.0f32, -6.0, 0.0, 6.0, 12.0] {
            assert!((gain_to_db(db_to_gain(db)) - db).abs() < 1e-3);
        }
    }

    #[test]
    fn delay_line_reads() {
        let mut d = DelayLine::new(100);
        for i in 0..50 {
            d.write(i as f32);
        }
        assert_eq!(d.read_int(0), 49.0);
        assert_eq!(d.read_int(10), 39.0);
        assert!((d.read(10.5) - 38.5).abs() < 1e-6);
        assert!((d.read_cubic(10.5) - 38.5).abs() < 1e-4);
    }
}

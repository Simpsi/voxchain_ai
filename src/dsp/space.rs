//! Width and space: doubler (ADT), tempo-synced stereo delay with ducking, FDN reverb.

use super::biquad::{Biquad, Coeffs};
use super::util::{sanitize, DelayLine, Rng, Smooth};
use std::f32::consts::{PI, TAU};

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
// Doubler
// ---------------------------------------------------------------------------------------------

/// Two slowly modulated short delays of the (mono) vocal, panned left/right. This is the
/// classic automatic double tracking trick: small pitch drift + timing offset = "second take".
pub struct Doubler {
    sr: f32,
    line: DelayLine,
    lfo1: Lfo,
    lfo2: Lfo,
    lp1: f32,
    lp2: f32,
    lp_c: f32,
    amount: Smooth,
    width: f32,
    base: Smooth,
    depth: f32,
}

impl Doubler {
    const RATE1: f32 = 0.31;
    const RATE2: f32 = 0.43;

    pub fn new(sr: f32) -> Self {
        let mut amount = Smooth::new(0.0);
        amount.set_time(25.0, sr);
        let mut base = Smooth::new(16.0 * 0.001 * sr);
        base.set_time(80.0, sr);
        Self {
            sr,
            line: DelayLine::new((sr * 0.12) as usize),
            lfo1: Lfo::new(Self::RATE1, 0.0, sr),
            lfo2: Lfo::new(Self::RATE2, 0.37, sr),
            lp1: 0.0,
            lp2: 0.0,
            lp_c: (-2.0 * PI * 9000.0f32.min(sr * 0.45) / sr).exp(),
            amount,
            width: 0.8,
            base,
            depth: 0.0,
        }
    }

    pub fn reset(&mut self) {
        self.line.clear();
        self.lp1 = 0.0;
        self.lp2 = 0.0;
    }

    pub fn set_params(&mut self, amount: f32, width: f32, delay_ms: f32, detune_cents: f32) {
        self.amount.set_target(amount.clamp(0.0, 1.0));
        self.width = width.clamp(0.0, 1.0);
        self.base.set_target(delay_ms.clamp(3.0, 50.0) * 0.001 * self.sr);
        // peak pitch deviation of a sinusoidally modulated delay: dev = 2*pi*rate*depth (s)
        let dev = detune_cents.clamp(0.0, 40.0) * std::f32::consts::LN_2 / 1200.0;
        self.depth = dev / (TAU * Self::RATE1) * self.sr;
    }

    /// False once it is switched off and faded out (then it can be skipped).
    #[inline]
    pub fn is_active(&self) -> bool {
        self.amount.target() > 0.0 || self.amount.value > 0.0
    }

    /// Returns (left, right) including the dry signal in the centre.
    #[inline]
    pub fn process(&mut self, x: f32) -> (f32, f32) {
        self.line.write(x);
        let amount = self.amount.next();
        let base = self.base.next();
        let d1 = base + self.depth * self.lfo1.next() + self.depth + 2.0;
        let d2 = base * 1.37 + self.depth * (Self::RATE1 / Self::RATE2) * self.lfo2.next() + self.depth + 2.0;
        let v1 = self.line.read_cubic(d1);
        let v2 = self.line.read_cubic(d2);
        // keep the doubles a bit darker than the lead
        self.lp1 = v1 + (self.lp1 - v1) * self.lp_c;
        self.lp2 = v2 + (self.lp2 - v2) * self.lp_c;
        let w = self.width;
        let g = amount * 0.75;
        let l = self.lp1 * (1.0 + w) * 0.5 + self.lp2 * (1.0 - w) * 0.5;
        let r = self.lp2 * (1.0 + w) * 0.5 + self.lp1 * (1.0 - w) * 0.5;
        (x + l * g, x + r * g)
    }
}

// ---------------------------------------------------------------------------------------------
// Ducking envelope shared by delay & reverb
// ---------------------------------------------------------------------------------------------

/// Turns the dry vocal level into a gain for the wet signals: effects get out of the way while
/// the vocal is present and bloom in the gaps.
pub struct Ducker {
    env: f32,
    att: f32,
    rel: f32,
    tick: u32,
    presence: f32,
}

impl Ducker {
    pub fn new(sr: f32) -> Self {
        Self {
            env: 0.0,
            att: super::util::tc_coeff(4.0, sr),
            rel: super::util::tc_coeff(260.0, sr),
            tick: 0,
            presence: 0.0,
        }
    }

    /// Feed the dry signal, returns a 0..1 "presence" value (updated every 16 samples,
    /// the effects smooth it anyway).
    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let a = x.abs();
        let c = if a > self.env { self.att } else { self.rel };
        self.env = a + (self.env - a) * c;
        self.tick = self.tick.wrapping_add(1);
        if self.tick & 15 == 0 {
            // map -42 dBFS .. -12 dBFS to 0..1 (vocals normalised to around -18 dBFS RMS)
            let db = super::util::gain_to_db(self.env);
            self.presence = ((db + 42.0) / 30.0).clamp(0.0, 1.0);
        }
        self.presence
    }

    pub fn reset(&mut self) {
        self.env = 0.0;
        self.presence = 0.0;
    }
}

#[inline]
pub fn duck_gain(presence: f32, amount: f32) -> f32 {
    // up to -18 dB of ducking at 100 %
    super::util::db_to_gain(-18.0 * amount.clamp(0.0, 1.0) * presence)
}

// ---------------------------------------------------------------------------------------------
// Stereo delay
// ---------------------------------------------------------------------------------------------

pub struct StereoDelay {
    sr: f32,
    l: DelayLine,
    r: DelayLine,
    time: Smooth,
    feedback: f32,
    pingpong: bool,
    hp: [Biquad; 2],
    lp: [Biquad; 2],
    cur_filter: (f32, f32),
    mix: Smooth,
    duck: f32,
    duck_s: Smooth,
    /// presence the current duck target was computed for (-1 = recompute)
    duck_in: f32,
}

impl StereoDelay {
    pub fn new(sr: f32) -> Self {
        let max = (sr * 4.2) as usize;
        let mut time = Smooth::new(0.375 * sr);
        time.set_time(60.0, sr);
        let mut mix = Smooth::new(0.0);
        mix.set_time(30.0, sr);
        let mut duck_s = Smooth::new(1.0);
        duck_s.set_time(15.0, sr);
        let mut d = Self {
            sr,
            l: DelayLine::new(max),
            r: DelayLine::new(max),
            time,
            feedback: 0.3,
            pingpong: true,
            hp: [Biquad::default(); 2],
            lp: [Biquad::default(); 2],
            cur_filter: (0.0, 0.0),
            mix,
            duck: 0.0,
            duck_s,
            duck_in: -1.0,
        };
        d.set_filters(250.0, 6000.0);
        d
    }

    pub fn reset(&mut self) {
        self.l.clear();
        self.r.clear();
        self.hp.iter_mut().for_each(|b| b.reset());
        self.lp.iter_mut().for_each(|b| b.reset());
    }

    fn set_filters(&mut self, hpf: f32, lpf: f32) {
        if self.cur_filter == (hpf, lpf) {
            return;
        }
        self.cur_filter = (hpf, lpf);
        for b in self.hp.iter_mut() {
            b.set(Coeffs::highpass(self.sr, hpf, 0.707));
        }
        for b in self.lp.iter_mut() {
            b.set(Coeffs::lowpass(self.sr, lpf, 0.707));
        }
    }

    pub fn set_params(&mut self, time_s: f32, feedback: f32, mix: f32, pingpong: bool, hpf: f32, lpf: f32, duck: f32) {
        let max_s = self.l.capacity() as f32 / self.sr - 0.05;
        self.time.set_target(time_s.clamp(0.005, max_s) * self.sr);
        self.feedback = feedback.clamp(0.0, 0.95);
        self.mix.set_target(mix.clamp(0.0, 1.0));
        self.pingpong = pingpong;
        if duck != self.duck {
            self.duck = duck;
            self.duck_in = -1.0;
        }
        self.set_filters(hpf, lpf);
    }

    /// False once it is switched off and faded out (then it can be skipped).
    #[inline]
    pub fn is_active(&self) -> bool {
        self.mix.target() > 0.0 || self.mix.value > 0.0
    }

    /// `presence` comes from the shared [`Ducker`]. Returns the wet signal only.
    #[inline]
    pub fn process(&mut self, x: f32, presence: f32) -> (f32, f32) {
        let t = self.time.next();
        let mix = self.mix.next();
        let tl = t;
        let tr = if self.pingpong { t } else { t * 1.011 };
        let rl = self.l.read(tl);
        let rr = self.r.read(tr);
        let fl = self.lp[0].process(self.hp[0].process(rl));
        let fr = self.lp[1].process(self.hp[1].process(rr));
        let fb = self.feedback;
        if self.pingpong {
            self.l.write(sanitize((x + fr * fb).tanh()));
            self.r.write(sanitize((fl * fb).tanh()));
        } else {
            self.l.write(sanitize((x + fl * fb).tanh()));
            self.r.write(sanitize((x + fr * fb).tanh()));
        }
        if presence != self.duck_in {
            self.duck_in = presence;
            self.duck_s.set_target(duck_gain(presence, self.duck));
        }
        let g = mix * self.duck_s.next();
        (fl * g, fr * g)
    }
}

// ---------------------------------------------------------------------------------------------
// FDN reverb
// ---------------------------------------------------------------------------------------------

const N: usize = 8;

#[inline]
fn hadamard8(v: &mut [f32; N]) {
    // in-place fast Walsh-Hadamard transform, normalised
    let mut h = 1;
    while h < N {
        let mut i = 0;
        while i < N {
            for j in i..i + h {
                let a = v[j];
                let b = v[j + h];
                v[j] = a + b;
                v[j + h] = a - b;
            }
            i += h * 2;
        }
        h *= 2;
    }
    let s = 1.0 / (N as f32).sqrt();
    v.iter_mut().for_each(|x| *x *= s);
}

#[inline]
fn householder8(v: &mut [f32; N]) {
    let sum: f32 = v.iter().sum::<f32>() * (2.0 / N as f32);
    v.iter_mut().for_each(|x| *x -= sum);
}

struct Diffuser {
    lines: Vec<DelayLine>,
    delays: [usize; N],
    flip: [bool; N],
}

pub struct Reverb {
    sr: f32,
    pre: DelayLine,
    pre_samples: Smooth,
    diff: Vec<Diffuser>,
    fb_lines: Vec<DelayLine>,
    fb_len: [f32; N],
    fb_gain: [f32; N],
    damp_state: [f32; N],
    damp_c: f32,
    lfo: [Lfo; N],
    hp: [Biquad; 2],
    cur_hp: f32,
    size: f32,
    decay: f32,
    pending_size: Option<f32>,
    fade: f32,
    mix: Smooth,
    width: f32,
    duck: f32,
    duck_s: Smooth,
    /// presence the current duck target was computed for (-1 = recompute)
    duck_in: f32,
}

impl Reverb {
    const MAX_SCALE: f32 = 1.6;

    pub fn new(sr: f32) -> Self {
        let mut rng = Rng::new(0x5eed_1234);
        // allocate for the largest size
        let diff_ms = [7.0f32, 13.0, 23.0, 41.0];
        let mut diff = Vec::new();
        for (k, ms) in diff_ms.iter().enumerate() {
            let max = (ms * 0.001 * sr * Self::MAX_SCALE) as usize + 4;
            let mut flip = [false; N];
            for (i, f) in flip.iter_mut().enumerate() {
                *f = (i + k) % 3 == 0;
            }
            diff.push(Diffuser {
                lines: (0..N).map(|_| DelayLine::new(max)).collect(),
                delays: [1; N],
                flip,
            });
        }
        let fb_max = (0.21 * sr * Self::MAX_SCALE) as usize + 64;
        let mut mix = Smooth::new(0.0);
        mix.set_time(30.0, sr);
        let mut pre_samples = Smooth::new(0.02 * sr);
        pre_samples.set_time(50.0, sr);
        let mut duck_s = Smooth::new(1.0);
        duck_s.set_time(20.0, sr);
        let mut r = Self {
            sr,
            pre: DelayLine::new((0.25 * sr) as usize + 8),
            pre_samples,
            diff,
            fb_lines: (0..N).map(|_| DelayLine::new(fb_max)).collect(),
            fb_len: [1.0; N],
            fb_gain: [0.0; N],
            damp_state: [0.0; N],
            damp_c: 0.0,
            lfo: [Lfo::new(0.35, 0.0, sr); N],
            hp: [Biquad::default(); 2],
            cur_hp: 0.0,
            size: 0.5,
            decay: 1.8,
            pending_size: None,
            fade: 1.0,
            mix,
            width: 1.0,
            duck: 0.0,
            duck_s,
            duck_in: -1.0,
        };
        for (i, l) in r.lfo.iter_mut().enumerate() {
            *l = Lfo::new(0.35 + 0.05 * i as f32, (rng.next_f32() + i as f32 * 0.1).fract(), sr);
        }
        r.apply_size(0.5);
        r.set_params(0.5, 1.8, 20.0, 7000.0, 250.0, 0.0, 1.0, 0.0);
        r
    }

    fn scale_for(size: f32) -> f32 {
        0.35 + 1.25 * size.clamp(0.0, 1.0)
    }

    fn apply_size(&mut self, size: f32) {
        self.size = size;
        let scale = Self::scale_for(size);
        let mut rng = Rng::new(0xC0FF_EE11);
        let diff_ms = [7.0f32, 13.0, 23.0, 41.0];
        for (k, d) in self.diff.iter_mut().enumerate() {
            let range = diff_ms[k] * 0.001 * self.sr * scale;
            for i in 0..N {
                // spread channels across the range with some jitter
                let lo = range * i as f32 / N as f32;
                let hi = range * (i + 1) as f32 / N as f32;
                d.delays[i] = ((lo + (hi - lo) * rng.next_f32()) as usize).max(1);
            }
            for l in d.lines.iter_mut() {
                l.clear();
            }
        }
        // feedback delays exponentially spaced between ~65 ms and ~130 ms (times scale)
        for i in 0..N {
            let ms = 65.0 * 2f32.powf(i as f32 / N as f32) * scale;
            self.fb_len[i] = ms * 0.001 * self.sr;
        }
        for l in self.fb_lines.iter_mut() {
            l.clear();
        }
        self.damp_state = [0.0; N];
        self.update_gains();
    }

    fn update_gains(&mut self) {
        let rt60 = self.decay.max(0.1);
        for i in 0..N {
            let t = self.fb_len[i] / self.sr;
            self.fb_gain[i] = 10f32.powf(-3.0 * t / rt60);
        }
    }

    pub fn reset(&mut self) {
        self.pre.clear();
        for d in self.diff.iter_mut() {
            for l in d.lines.iter_mut() {
                l.clear();
            }
        }
        for l in self.fb_lines.iter_mut() {
            l.clear();
        }
        self.damp_state = [0.0; N];
        self.hp.iter_mut().for_each(|b| b.reset());
    }

    #[allow(clippy::too_many_arguments)]
    pub fn set_params(&mut self, size: f32, decay_s: f32, predelay_ms: f32, damp_hz: f32, hpf_hz: f32, mix: f32, width: f32, duck: f32) {
        if (size - self.size).abs() > 0.02 && self.pending_size.is_none() {
            self.pending_size = Some(size);
        }
        if (decay_s - self.decay).abs() > 1e-3 {
            self.decay = decay_s;
            self.update_gains();
        }
        self.pre_samples.set_target(predelay_ms.clamp(0.0, 240.0) * 0.001 * self.sr);
        self.damp_c = (-2.0 * PI * damp_hz.clamp(500.0, self.sr * 0.45) / self.sr).exp();
        if (hpf_hz - self.cur_hp).abs() > 0.5 {
            self.cur_hp = hpf_hz;
            for b in self.hp.iter_mut() {
                b.set(Coeffs::highpass(self.sr, hpf_hz, 0.707));
            }
        }
        self.mix.set_target(mix.clamp(0.0, 1.0));
        self.width = width.clamp(0.0, 1.0);
        if duck != self.duck {
            self.duck = duck;
            self.duck_in = -1.0;
        }
    }

    /// False once it is switched off and faded out (then it can be skipped).
    #[inline]
    pub fn is_active(&self) -> bool {
        self.mix.target() > 0.0 || self.mix.value > 0.0
    }

    /// Returns the wet signal only.
    #[inline]
    pub fn process(&mut self, x: f32, presence: f32) -> (f32, f32) {
        // size changes: fade the tail out, rebuild, fade back in
        if let Some(s) = self.pending_size {
            self.fade -= 1.0 / (0.03 * self.sr);
            if self.fade <= 0.0 {
                self.fade = 0.0;
                self.apply_size(s);
                self.pending_size = None;
            }
        } else if self.fade < 1.0 {
            self.fade = (self.fade + 1.0 / (0.03 * self.sr)).min(1.0);
        }

        let pre = self.pre_samples.next();
        self.pre.write(x);
        let p = self.pre.read(pre);

        let mut v = [0.0f32; N];
        for (i, s) in v.iter_mut().enumerate() {
            *s = if i % 2 == 0 { p } else { -p };
        }
        // diffusion stages
        for d in self.diff.iter_mut() {
            for i in 0..N {
                d.lines[i].write(v[i]);
                v[i] = d.lines[i].read_int(d.delays[i]);
            }
            // shuffle + polarity flips, then mix
            v.rotate_left(3);
            for i in 0..N {
                if d.flip[i] {
                    v[i] = -v[i];
                }
            }
            hadamard8(&mut v);
        }

        // feedback loop
        let mut fb = [0.0f32; N];
        for i in 0..N {
            let m = self.lfo[i].next() * 0.0006 * self.sr; // +-0.6 ms
            fb[i] = self.fb_lines[i].read_cubic(self.fb_len[i] + m);
        }
        let out = fb;
        householder8(&mut fb);
        for i in 0..N {
            let y = fb[i] * self.fb_gain[i];
            self.damp_state[i] = y + (self.damp_state[i] - y) * self.damp_c;
            self.fb_lines[i].write(sanitize(v[i] * 0.5 + self.damp_state[i]));
        }

        let mut l = 0.0;
        let mut r = 0.0;
        for i in 0..N {
            if i % 2 == 0 {
                l += out[i];
            } else {
                r += out[i];
            }
        }
        l *= 0.5;
        r *= 0.5;
        l = self.hp[0].process(l);
        r = self.hp[1].process(r);
        let m = 0.5 * (l + r);
        let s = 0.5 * (l - r) * self.width;
        if presence != self.duck_in {
            self.duck_in = presence;
            self.duck_s.set_target(duck_gain(presence, self.duck));
        }
        let g = self.mix.next() * self.duck_s.next() * self.fade;
        ((m + s) * g, (m - s) * g)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hadamard_is_orthonormal() {
        let mut v = [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        hadamard8(&mut v);
        let e: f32 = v.iter().map(|x| x * x).sum();
        assert!((e - 1.0).abs() < 1e-5);
        let mut h = [1.0, 2.0, -1.0, 0.5, 0.0, 3.0, -2.0, 1.0];
        let e0: f32 = h.iter().map(|x| x * x).sum();
        householder8(&mut h);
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
}

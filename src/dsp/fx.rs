//! Creative effects ("Effekte" module): two units in series after Double + Stack, before Delay
//! and Reverb. Each unit runs one of twelve effects with the same four controls (rate, amount,
//! colour, mix), tempo-synced where a rate matters.
//!
//! Real-time safe: all memory comes from `new()`, a reset only forgets positions. Switching the
//! effect or the unit fades over 8 ms.

use super::biquad::{Biquad, Coeffs};
use super::util::{db_to_gain, select, tc_coeff, DelayLine, Smooth};
use super::BLOCK;
use crate::model::FxType;
use std::f32::consts::{PI, TAU};

/// Control rate for filter coefficients and band gains (samples).
const CTL: u32 = 16;

/// Song position in quarter notes while the host plays.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SongPos {
    /// of the audio that reaches the effects now (the latency in front of them taken off)
    pub heard: f64,
    /// the host's position: automation (an effect switched on) belongs to this one
    pub host: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FxParams {
    pub on: bool,
    pub kind: FxType,
    /// cycle or slice length in quarter notes
    pub beats: f32,
    pub amount: f32,
    pub color: f32,
    pub mix: f32,
}

/// One band of the multiband dynamics.
#[derive(Clone, Copy, Default)]
struct Band {
    pow: f32,
    gain: f32,
    step: f32,
}

pub struct FxUnit {
    sr: f32,
    p: FxParams,
    kind: FxType,
    /// 0 = bypassed .. 1 = on
    env: f32,
    env_step: f32,
    amount: Smooth,
    color: Smooth,
    mix: Smooth,
    /// cycle: position 0..1, step per sample, length in samples
    phase: f32,
    dphi: f32,
    period: f64,
    ctl: u32,
    // modulated delays, tape stop
    line: [DelayLine; 2],
    valid: usize,
    feedback: [f32; 2],
    // phaser
    ap: [[f32; 6]; 2],
    ap_c: [f32; 2],
    ap_d: [f32; 2],
    // filter sweep
    svf: [[f32; 2]; 2],
    svf_g: f32,
    svf_d: f32,
    // phone
    phone: [Biquad; 4],
    phone_a: f32,
    // ring modulator
    ring: f32,
    // OTT
    split: [[f32; 2]; 2],
    split_c: [f32; 2],
    bands: [Band; 3],
    pow_up: f32,
    pow_down: f32,
    // stutter
    buf: [Vec<f32>; 2],
    /// slice within the pattern (< 0: before the first), position in it, recorded samples
    slice: i64,
    pos: f64,
    slice_len: f64,
    repeats: i64,
    /// the recorded part of the slice: it starts late when the host jumps into a slice
    from: usize,
    rec: usize,
    // tape stop
    age: f32,
    lag: f32,
}

/// Sine bent towards a square (0 = sine, 1 = nearly square, still without clicks).
#[inline]
fn shaped(s: f32, color: f32) -> f32 {
    let k = 0.2 + 9.0 * color * color;
    (k * s).tanh() / k.tanh()
}

#[inline]
fn soft(v: f32) -> f32 {
    let y = 2.0 * (0.5 * v).tanh();
    if y.is_finite() {
        y
    } else {
        0.0
    }
}

impl FxUnit {
    pub fn new(sr: f32) -> Self {
        let sm = |v: f32| {
            let mut s = Smooth::new(v);
            s.set_time(20.0, sr);
            s
        };
        let one_pole = |f: f32| 1.0 - (-TAU * f / sr).exp();
        let line = DelayLine::new((2.0 * sr) as usize);
        Self {
            sr,
            p: FxParams { on: false, kind: FxType::Chorus, beats: 1.0, amount: 0.5, color: 0.5, mix: 1.0 },
            kind: FxType::Chorus,
            env: 0.0,
            env_step: 1.0 / (0.008 * sr),
            amount: sm(0.5),
            color: sm(0.5),
            mix: sm(1.0),
            phase: 0.0,
            dphi: 0.0,
            period: sr as f64 * 0.5,
            ctl: 0,
            line: [line.clone(), line],
            valid: 0,
            feedback: [0.0; 2],
            ap: [[0.0; 6]; 2],
            ap_c: [0.0; 2],
            ap_d: [0.0; 2],
            svf: [[0.0; 2]; 2],
            svf_g: 1.0,
            svf_d: 0.0,
            phone: std::array::from_fn(|_| Biquad::new(Coeffs::identity())),
            phone_a: -1.0,
            ring: 0.0,
            split: [[0.0; 2]; 2],
            split_c: [one_pole(220.0), one_pole(2600.0)],
            bands: [Band { pow: 0.0, gain: 1.0, step: 0.0 }; 3],
            pow_up: 1.0 - tc_coeff(4.0, sr),
            pow_down: 1.0 - tc_coeff(70.0, sr),
            buf: [vec![0.0; sr as usize + 2], vec![0.0; sr as usize + 2]],
            slice: 0,
            pos: 0.0,
            slice_len: 1.0,
            repeats: 1,
            from: 0,
            rec: 0,
            age: 0.0,
            lag: 0.0,
        }
    }

    /// Forgets all audio (constant time).
    pub fn reset(&mut self) {
        self.valid = 0;
        self.feedback = [0.0; 2];
        self.ap = [[0.0; 6]; 2];
        self.svf = [[0.0; 2]; 2];
        self.phone.iter_mut().for_each(|b| b.reset());
        self.phone_a = -1.0;
        self.split = [[0.0; 2]; 2];
        self.bands = [Band { pow: 0.0, gain: 1.0, step: 0.0 }; 3];
        self.ctl = 0;
        self.rec = 0;
        self.slice = 0;
        self.pos = 0.0;
        self.age = 0.0;
        self.lag = 0.0;
    }

    #[inline]
    pub fn is_active(&self) -> bool {
        self.p.on || self.env > 0.0
    }

    /// Switched off, but still fading out.
    pub fn fades_out(&self) -> bool {
        self.is_active() && !self.p.on
    }

    /// Control rate (every block). `pos` while the host plays: cycles then sit on its grid.
    pub fn set(&mut self, p: FxParams, tempo: f32, pos: Option<SongPos>) {
        let beats = p.beats.clamp(0.0625, 16.0);
        let period = (beats * 60.0 / tempo.max(20.0) * self.sr) as f64;
        self.p = p;
        self.amount.set_target(p.amount);
        self.color.set_target(p.color);
        self.mix.set_target(p.mix);
        self.period = period;
        self.dphi = (1.0 / period) as f32;
        let starting = p.on && self.env <= 0.0;
        if starting {
            self.kind = p.kind;
            self.reset();
            self.amount.snap(p.amount);
            self.color.snap(p.color);
            self.mix.snap(p.mix);
        }
        if !self.is_active() {
            return;
        }
        if let Some(at) = pos {
            self.phase = (at.heard / beats as f64).rem_euclid(1.0) as f32;
        }
        if self.kind == FxType::Stutter {
            // a slice has to fit into the buffer: halve long ones
            let mut len = beats as f64;
            let per_beat = period / beats as f64;
            while len * per_beat > (self.buf[0].len() - 2) as f64 {
                len *= 0.5;
            }
            let was = self.slice_len;
            self.slice_len = (len * per_beat).max(32.0);
            if self.slice <= 0 {
                self.repeats = 1 + (p.amount * 6.0).round() as i64;
            }
            if let Some(at) = pos {
                let g = at.heard / len;
                let here = g.rem_euclid(1.0) * self.slice_len;
                let off = (here - self.pos).abs();
                let off = off.min(self.slice_len - off);
                if starting || was != self.slice_len || off > 0.05 * self.slice_len + 8.0 {
                    // the first live slice is the one the switch was set in
                    let first = if starting { (at.host / len + 1e-3).floor() } else { g.floor() };
                    self.slice = (g.floor() - first) as i64;
                    self.pos = here;
                    self.rec = 0;
                }
            }
        }
    }

    /// One sample.
    pub fn process(&mut self, l: f32, r: f32) -> (f32, f32) {
        let (mut l, mut r) = ([l], [r]);
        self.process_block(&mut l, &mut r);
        (l[0], r[0])
    }

    /// A block, in place.
    pub fn process_block(&mut self, l: &mut [f32], r: &mut [f32]) {
        let mut at = 0;
        while at < l.len() {
            let want = self.p.on && self.p.kind == self.kind;
            // while it fades, one by one
            let n = if want && self.env >= 1.0 { l.len() - at } else { 1 };
            self.env = if want { (self.env + self.env_step).min(1.0) } else { (self.env - self.env_step).max(0.0) };
            if self.env > 0.0 {
                self.run(&mut l[at..at + n], &mut r[at..at + n]);
            } else if self.p.on {
                // another effect takes over (`set` starts it afresh)
                self.kind = self.p.kind;
                self.reset();
            }
            at += n;
        }
    }

    fn run(&mut self, l: &mut [f32], r: &mut [f32]) {
        let n = l.len().min(BLOCK);
        let (mut a, mut c, mut m) = ([0.0; BLOCK], [0.0; BLOCK], [0.0; BLOCK]);
        let (a, c, m) = (&mut a[..n], &mut c[..n], &mut m[..n]);
        self.amount.fill(a);
        self.color.fill(c);
        self.mix.fill(m);
        let (mut wl, mut wr) = ([0.0; BLOCK], [0.0; BLOCK]);
        let (wl, wr) = (&mut wl[..n], &mut wr[..n]);
        wl.copy_from_slice(&l[..n]);
        wr.copy_from_slice(&r[..n]);
        match self.kind {
            FxType::Chorus => self.chorus(wl, wr, a, c),
            FxType::Flanger => self.flanger(wl, wr, a, c),
            FxType::Wobble => self.wobble(wl, wr, a, c),
            _ => {
                for k in 0..n {
                    (wl[k], wr[k]) = self.sample(wl[k], wr[k], a[k], c[k]);
                    self.next_phase();
                    self.ctl = (self.ctl + 1) % CTL;
                }
            }
        }
        for k in 0..n {
            let m = m[k] * self.env;
            l[k] += (soft_guard(wl[k]) - l[k]) * m;
            r[k] += (soft_guard(wr[k]) - r[k]) * m;
        }
    }

    /// The effects that work sample by sample.
    fn sample(&mut self, l: f32, r: f32, a: f32, c: f32) -> (f32, f32) {
        match self.kind {
            FxType::Phaser => self.phaser(l, r, a, c),
            FxType::AutoPan => {
                let s = a * shaped((TAU * self.phase).sin(), c);
                let (sn, cs) = (0.25 * PI * (1.0 + s)).sin_cos();
                (l * cs * std::f32::consts::SQRT_2, r * sn * std::f32::consts::SQRT_2)
            }
            FxType::Tremolo => {
                let g = 1.0 - a * (0.5 - 0.5 * shaped((TAU * self.phase).sin(), c));
                (l * g, r * g)
            }
            FxType::Stutter => self.stutter(l, r, c),
            FxType::Sweep => self.sweep(l, r, a, c),
            FxType::Phone => self.phone(l, r, a, c),
            FxType::Robot => {
                self.ring = (self.ring + 30.0 * 20f32.powf(c) / self.sr).fract();
                let s = (TAU * self.ring).sin() * std::f32::consts::SQRT_2;
                let g = 1.0 - a + a * s;
                (l * g, r * g)
            }
            FxType::Ott => self.ott(l, r, a, c),
            FxType::TapeStop => self.tape_stop(l, r, a, c),
            FxType::Chorus | FxType::Flanger | FxType::Wobble => (l, r),
        }
    }

    /// The position in the cycle, then on by one sample.
    #[inline]
    fn next_phase(&mut self) -> f32 {
        let p = self.phase;
        self.phase += self.dphi;
        if self.phase >= 1.0 {
            self.phase -= 1.0;
        }
        p
    }

    #[inline]
    fn push(&mut self, l: f32, r: f32) {
        self.line[0].write(l);
        self.line[1].write(r);
        self.valid = self.valid.saturating_add(1);
    }

    /// Fade at the start of what the line knows: nothing older than the last reset.
    #[inline]
    fn known(valid: usize, d: f32) -> f32 {
        ((valid as f32 - d - 3.0) * (1.0 / 256.0)).clamp(0.0, 1.0)
    }

    #[inline]
    fn read(&self, ch: usize, d: f32) -> f32 {
        let g = Self::known(self.valid, d);
        if g > 0.0 {
            self.line[ch].read_cubic(d) * g
        } else {
            0.0
        }
    }

    /// Reads for a block with one delay per sample, `valid` samples known at the first one;
    /// `back` as in [`DelayLine::linear_block`].
    fn read_block(&self, ch: usize, d: &[f32], back: isize, valid: usize, out: &mut [f32]) {
        self.line[ch].cubic_block(d, back, usize::MAX, out);
        if d.iter().any(|&d| Self::known(valid, d) < 1.0) {
            for (k, (y, &d)) in out.iter_mut().zip(d).enumerate() {
                let g = Self::known(valid + k, d);
                *y = if g > 0.0 { *y * g } else { 0.0 };
            }
        }
    }

    /// Delay swing (samples) whose pitch deviation stays at `ratio`, at most `max_ms`.
    #[inline]
    fn swing(&self, ratio: f32, max_ms: f32) -> f32 {
        (ratio / (TAU * self.dphi)).min(max_ms * 0.001 * self.sr)
    }

    fn chorus(&mut self, l: &mut [f32], r: &mut [f32], a: &[f32], c: &[f32]) {
        let (n, first) = (l.len(), self.valid + 1);
        self.line[0].write_block(l);
        self.line[1].write_block(r);
        self.valid = self.valid.saturating_add(n);
        let swing = self.swing(0.014, 5.0);
        let mut d = [[0.0; BLOCK]; 4];
        for k in 0..n {
            let depth = a[k] * swing;
            let base = (6.0 + 16.0 * c[k]) * 0.001 * self.sr + depth;
            let phase = self.next_phase();
            for (i, d) in d.iter_mut().enumerate() {
                let s = (TAU * (phase + 0.25 * i as f32)).sin();
                d[k] = base * (1.0 + 0.23 * i as f32) + depth * s;
            }
        }
        let mut v = [[0.0; BLOCK]; 4];
        for (i, (v, d)) in v.iter_mut().zip(&d).enumerate() {
            self.read_block(i & 1, &d[..n], n as isize - 1, first, &mut v[..n]);
        }
        for k in 0..n {
            let g = 0.35 + 0.45 * a[k];
            l[k] = 0.75 * l[k] + g * v[0][k] + 0.5 * g * v[2][k];
            r[k] = 0.75 * r[k] + g * v[1][k] + 0.5 * g * v[3][k];
        }
    }

    fn flanger(&mut self, l: &mut [f32], r: &mut [f32], a: &[f32], c: &[f32]) {
        let shortest = 0.4 * (0.001 * self.sr);
        let swing = self.swing(0.03, 3.0);
        // the shortest delay is longer than a piece: its echoes are all in the lines already
        let piece = (shortest as usize).saturating_sub(1).max(1);
        for (((l, r), a), c) in l.chunks_mut(piece).zip(r.chunks_mut(piece)).zip(a.chunks(piece)).zip(c.chunks(piece)) {
            let (n, first) = (l.len(), self.valid + 1);
            let mut d = [[0.0; BLOCK]; 2];
            for k in 0..n {
                let depth = a[k] * swing;
                let phase = self.next_phase();
                for (ch, d) in d.iter_mut().enumerate() {
                    let s = 0.5 - 0.5 * (TAU * (phase + 0.2 * ch as f32)).cos();
                    d[k] = shortest + 2.0 * depth * s;
                }
            }
            for (ch, x) in [l, r].into_iter().enumerate() {
                let (mut y, mut to) = ([0.0; BLOCK], [0.0; BLOCK]);
                self.read_block(ch, &d[ch][..n], -1, first, &mut y[..n]);
                for k in 0..n {
                    to[k] = soft(x[k] + self.feedback[ch] * (0.85 * c[k]));
                    self.feedback[ch] = y[k];
                    x[k] = 0.7 * x[k] + (0.5 + 0.35 * a[k]) * y[k];
                }
                self.line[ch].write_block(&to[..n]);
            }
            self.valid = self.valid.saturating_add(n);
        }
    }

    fn wobble(&mut self, l: &mut [f32], r: &mut [f32], a: &[f32], c: &[f32]) {
        let (n, first) = (l.len(), self.valid + 1);
        self.line[0].write_block(l);
        self.line[1].write_block(r);
        self.valid = self.valid.saturating_add(n);
        let swing = self.swing(0.06, 14.0);
        let mut d = [[0.0; BLOCK]; 2];
        for k in 0..n {
            let depth = a[k] * swing;
            let base = depth + 0.001 * self.sr;
            let phase = self.next_phase();
            for (ch, d) in d.iter_mut().enumerate() {
                d[k] = base + depth * (TAU * phase + 0.5 * PI * c[k] * ch as f32).sin();
            }
        }
        self.read_block(0, &d[0][..n], n as isize - 1, first, l);
        self.read_block(1, &d[1][..n], n as isize - 1, first, r);
    }

    fn phaser(&mut self, l: f32, r: f32, a: f32, c: f32) -> (f32, f32) {
        if self.ctl == 0 {
            for ch in 0..2 {
                let s = (TAU * (self.phase + 0.15 * ch as f32)).sin();
                let f = (900.0 * (2.3 * a * s).exp2()).min(0.4 * self.sr);
                let t = (PI * f / self.sr).tan();
                let to = (t - 1.0) / (t + 1.0);
                if self.valid == 0 {
                    self.ap_c[ch] = to;
                }
                self.ap_d[ch] = (to - self.ap_c[ch]) / CTL as f32;
            }
            self.valid = 1;
        }
        let mut out = [l, r];
        for (ch, o) in out.iter_mut().enumerate() {
            let x = *o;
            self.ap_c[ch] += self.ap_d[ch];
            let k = self.ap_c[ch];
            let mut y = soft(x + 0.75 * c * self.feedback[ch]);
            for z in self.ap[ch].iter_mut() {
                let v = k * y + *z;
                *z = y - k * v;
                y = v;
            }
            self.feedback[ch] = y;
            *o = 0.65 * (x + y);
        }
        (out[0], out[1])
    }

    fn sweep(&mut self, l: f32, r: f32, a: f32, c: f32) -> (f32, f32) {
        if self.ctl == 0 {
            // open at the start of the cycle, darkest in the middle
            let s = 0.5 - 0.5 * (TAU * self.phase).cos();
            let f = 14_000.0 * (250.0f32 / 14_000.0).powf(a * s);
            let to = (PI * f.min(0.45 * self.sr) / self.sr).tan();
            if self.valid == 0 {
                self.svf_g = to;
                self.valid = 1;
            }
            self.svf_d = (to - self.svf_g) / CTL as f32;
        }
        self.svf_g += self.svf_d;
        let g = self.svf_g;
        let k = 1.0 / (0.7 + 4.0 * c);
        let a1 = 1.0 / (1.0 + g * (g + k));
        let mut out = [l, r];
        for (ch, o) in out.iter_mut().enumerate() {
            let [z1, z2] = &mut self.svf[ch];
            let v3 = *o - *z2;
            let v1 = a1 * (*z1 + g * v3);
            let v2 = *z2 + g * v1;
            *z1 = 2.0 * v1 - *z1;
            *z2 = 2.0 * v2 - *z2;
            *o = v2;
        }
        (soft(out[0]), soft(out[1]))
    }

    fn phone(&mut self, l: f32, r: f32, a: f32, c: f32) -> (f32, f32) {
        if self.ctl == 0 && (a - self.phone_a).abs() > 1e-3 {
            self.phone_a = a;
            let (lo, hi) = (250.0 * (1.5 * a).exp2(), 6000.0 * (-1.2 * a).exp2());
            for (i, b) in self.phone.iter_mut().enumerate() {
                b.c = if i < 2 { Coeffs::highpass(self.sr, lo, 0.71) } else { Coeffs::lowpass(self.sr, hi, 0.9) };
            }
        }
        let mut x = 0.5 * (l + r);
        for b in self.phone.iter_mut() {
            x = b.process(x);
        }
        let g = db_to_gain(6.0 + 22.0 * c);
        let y = (g * x).tanh() / g.powf(0.65);
        (y, y)
    }

    /// Three bands, each pulled towards its own level: quiet detail up, peaks down.
    fn ott(&mut self, l: f32, r: f32, a: f32, c: f32) -> (f32, f32) {
        let mut b = [[0.0f32; 2]; 3];
        for (ch, x) in [l, r].into_iter().enumerate() {
            for i in 0..2 {
                self.split[ch][i] += self.split_c[i] * (x - self.split[ch][i]);
            }
            let (lo, up) = (self.split[ch][0], self.split[ch][1]);
            b[0][ch] = lo;
            b[1][ch] = up - lo;
            b[2][ch] = x - up;
        }
        for (i, band) in self.bands.iter_mut().enumerate() {
            let p = 0.5 * (b[i][0] * b[i][0] + b[i][1] * b[i][1]);
            band.pow += select(p > band.pow, self.pow_up, self.pow_down) * (p - band.pow);
        }
        if self.ctl == 0 {
            let total = 10.0 * (self.bands.iter().map(|b| b.pow).sum::<f32>() + 1e-12).log10();
            // room noise between the words is not pulled up
            let voice = ((total + 54.0) / 14.0).clamp(0.0, 1.0);
            const LEVEL: [f32; 3] = [-26.0, -21.0, -31.0];
            for (i, band) in self.bands.iter_mut().enumerate() {
                let level = 10.0 * (band.pow + 1e-12).log10();
                let g = (0.6 * (LEVEL[i] - level)).clamp(-10.0, 12.0);
                let g = if g > 0.0 { g * voice } else { g };
                let tilt = [-3.0, 0.0, 6.0][i] * (c - 0.5) * 2.0;
                band.step = (db_to_gain(a * (g + tilt)) - band.gain) / CTL as f32;
            }
        }
        let mut out = [0.0f32; 2];
        for (band, x) in self.bands.iter_mut().zip(&b) {
            band.gain += band.step;
            out[0] += band.gain * x[0];
            out[1] += band.gain * x[1];
        }
        (out[0], out[1])
    }

    /// One slice plays live, then it repeats; `color` fades the repeats out.
    fn stutter(&mut self, l: f32, r: f32, c: f32) -> (f32, f32) {
        let i = self.pos as usize;
        let edge = 0.002 * self.sr as f64;
        let out = if self.slice < 0 {
            (l, r)
        } else {
            let ends = (self.pos / edge).min((self.slice_len - self.pos) / edge).clamp(0.0, 1.0) as f32;
            if self.slice == 0 {
                if self.rec == 0 {
                    self.from = i;
                }
                if i < self.buf[0].len() {
                    self.buf[0][i] = l;
                    self.buf[1][i] = r;
                    self.rec = i + 1;
                }
                (l * ends, r * ends)
            } else if (self.from..self.rec).contains(&i) {
                let start = if self.from == 0 { 1.0 } else { ((i - self.from) as f32 / edge as f32).min(1.0) };
                let g = ends * start * (1.0 - 0.7 * c).powi(self.slice as i32);
                (self.buf[0][i] * g, self.buf[1][i] * g)
            } else {
                (0.0, 0.0)
            }
        };
        self.pos += 1.0;
        if self.pos >= self.slice_len {
            self.pos -= self.slice_len;
            self.slice += 1;
            if self.slice > self.repeats {
                self.slice = 0;
                self.rec = 0;
                self.repeats = 1 + (self.p.amount * 6.0).round() as i64;
            }
        }
        out
    }

    /// From switching on, the voice slows down to a halt within the set length, then silence.
    fn tape_stop(&mut self, l: f32, r: f32, a: f32, c: f32) -> (f32, f32) {
        self.push(l, r);
        let t = self.age / self.period as f32;
        if t >= 1.0 {
            return (0.0, 0.0);
        }
        self.age += 1.0;
        let run = (1.0 - t).powf(0.5 + 1.5 * c);
        let speed = 1.0 - a * (1.0 - run);
        self.lag = (self.lag + 1.0 - speed).min(1.95 * self.sr);
        let g = (run / 0.12).min((1.0 - t) / 0.05).min(1.0);
        // the first samples read less than the cubic interpolation needs: they pass directly
        if self.lag < 1.0 {
            return (l, r);
        }
        (self.read(0, self.lag) * g, self.read(1, self.lag) * g)
    }
}

/// Keeps a runaway or broken value out of the chain.
#[inline]
fn soft_guard(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(-8.0, 8.0)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48_000.0;

    fn p(kind: FxType) -> FxParams {
        FxParams { on: true, kind, beats: 0.5, amount: 0.7, color: 0.5, mix: 1.0 }
    }

    fn voice(n: usize) -> Vec<f32> {
        crate::dsp::pitch::tests::voice_like(SR, 196.0, n)
    }

    fn run(p: FxParams, x: &[f32]) -> Vec<(f32, f32)> {
        let mut fx = FxUnit::new(SR);
        x.iter()
            .enumerate()
            .map(|(i, &v)| {
                if i % 64 == 0 {
                    fx.set(p, 120.0, None);
                }
                fx.process(v, v)
            })
            .collect()
    }

    fn rms(x: impl Iterator<Item = f32>) -> f32 {
        let (s, n) = x.fold((0.0f64, 0usize), |(s, n), v| (s + (v * v) as f64, n + 1));
        ((s / n.max(1) as f64) as f32).sqrt()
    }

    #[test]
    fn every_effect_is_audible_bounded_and_near_the_input_level() {
        let x = voice(96_000);
        let dry = rms(x.iter().copied());
        for &kind in FxType::ALL {
            for (amount, color) in [(0.0, 0.0), (0.7, 0.5), (1.0, 1.0)] {
                let y = run(FxParams { amount, color, ..p(kind) }, &x);
                assert!(y.iter().all(|v| v.0.is_finite() && v.1.is_finite() && v.0.abs() < 4.0), "{kind:?}");
                if amount == 0.7 && kind != FxType::TapeStop {
                    let db = 20.0 * (rms(y.iter().skip(24_000).flat_map(|v| [v.0, v.1])) / dry).log10();
                    assert!((-9.0..6.0).contains(&db), "{kind:?}: {db:.1} dB");
                    let diff = rms(y.iter().zip(&x).skip(24_000).map(|(v, &d)| v.0 - d));
                    assert!(diff > 0.05 * dry, "{kind:?} is not audible");
                }
            }
        }
    }

    #[test]
    fn off_or_mix_zero_changes_nothing() {
        let x = voice(9_600);
        for q in [FxParams { on: false, ..p(FxType::Flanger) }, FxParams { mix: 0.0, ..p(FxType::Phaser) }] {
            assert!(run(q, &x).iter().zip(&x).all(|(y, &d)| (y.0 - d).abs() < 1e-6 && (y.1 - d).abs() < 1e-6));
        }
    }

    #[test]
    fn switching_effects_does_not_click() {
        // a slow sine: any jump between samples stands out
        let x: Vec<f32> = (0..96_000).map(|i| 0.4 * (TAU * 110.0 * i as f32 / SR).sin()).collect();
        let smooth = [FxType::Chorus, FxType::Flanger, FxType::Phaser, FxType::Tremolo, FxType::Sweep, FxType::Ott, FxType::AutoPan];
        let mut fx = FxUnit::new(SR);
        let mut last = 0.0;
        for (i, &v) in x.iter().enumerate() {
            if i % 64 == 0 {
                fx.set(FxParams { on: (i / 6000) % 4 != 3, color: 0.0, ..p(smooth[(i / 6000) % smooth.len()]) }, 120.0, None);
            }
            let y = fx.process(v, v).0;
            assert!((y - last).abs() < 0.05, "jump of {} at {i}", (y - last).abs());
            last = y;
        }
    }

    #[test]
    fn stutter_repeats_the_first_slice_on_the_grid() {
        // 120 BPM, 1/16 = 6000 samples; amount 0 = one repeat, no fade
        let q = FxParams { beats: 0.25, amount: 0.0, color: 0.0, ..p(FxType::Stutter) };
        let x: Vec<f32> = (0..48_000).map(|i| (i % 7001) as f32 / 7001.0 - 0.5).collect();
        let mut fx = FxUnit::new(SR);
        // switched on 100 ms of latency before the audio of beat 4 arrives
        let lat = 4800.0;
        let mut y = Vec::new();
        for (i, &v) in x.iter().enumerate() {
            if i % 64 == 0 {
                let host = 4.0 + i as f64 / 24_000.0;
                fx.set(q, 120.0, Some(SongPos { heard: host - lat / 24_000.0, host }));
            }
            y.push(fx.process(v, v).0);
        }
        // until 4800 the audio before beat 4 passes, then live / repeat alternate every 6000
        for i in 500..4700 {
            assert!((y[i] - x[i]).abs() < 1e-4, "{i}");
        }
        for start in [4800usize, 16_800] {
            for k in 200..5800 {
                assert!((y[start + k] - x[start + k]).abs() < 1e-4, "live {start}+{k}");
                assert!((y[start + 6000 + k] - x[start + k]).abs() < 1e-4, "repeat {start}+{k}");
            }
        }
    }

    #[test]
    fn stutter_never_repeats_audio_from_before_a_jump() {
        // a loud take, then the host jumps into the middle of a slice where nothing is sung
        let q = FxParams { beats: 1.0, amount: 1.0, color: 0.0, ..p(FxType::Stutter) };
        for reset in [false, true] {
            let mut fx = FxUnit::new(SR);
            let run = |fx: &mut FxUnit, from: f64, level: f32| {
                let mut peak = 0.0f32;
                for i in 0..96_000 {
                    if i % 64 == 0 {
                        let at = from + i as f64 / 24_000.0;
                        fx.set(q, 120.0, Some(SongPos { heard: at, host: at }));
                    }
                    let y = fx.process(level * (i as f32 * 0.1).sin(), 0.0).0;
                    peak = peak.max(y.abs());
                }
                peak
            };
            assert!(run(&mut fx, 0.0, 0.5) > 0.4);
            if reset {
                fx.reset();
            }
            let old = run(&mut fx, 32.6, 0.0);
            assert!(old == 0.0, "reset {reset}: old audio at {old}");
        }
    }

    #[test]
    fn tape_stop_falls_silent_and_comes_back() {
        let x = voice(96_000);
        let q = FxParams { beats: 1.0, amount: 1.0, ..p(FxType::TapeStop) };
        let y = run(q, &x);
        assert!(rms(y[2_000..6_000].iter().map(|v| v.0)) > 0.02);
        assert!(y[24_100..].iter().all(|v| v.0.abs() < 1e-6), "silent after a quarter note at 120 BPM");
        let mut fx = FxUnit::new(SR);
        for i in 0..60_000 {
            if i % 64 == 0 {
                fx.set(FxParams { on: i < 40_000, ..q }, 120.0, None);
            }
            let v = fx.process(x[i], x[i]).0;
            if i > 41_000 {
                assert_eq!(v, x[i]);
            }
        }
    }

    #[test]
    fn ott_leaves_room_noise_alone_and_lifts_quiet_words() {
        let q = FxParams { amount: 1.0, ..p(FxType::Ott) };
        let gain = |level: f32| {
            let x: Vec<f32> = voice(96_000).iter().map(|v| v * level).collect();
            20.0 * (rms(run(q, &x)[48_000..].iter().map(|v| v.0)) / rms(x[48_000..].iter().copied())).log10()
        };
        let v = rms(voice(96_000).into_iter());
        let at = |db: f32| gain(db_to_gain(db) / v);
        assert!(at(-32.0) > 3.0, "quiet words {:.1}", at(-32.0));
        assert!(at(-8.0) < -3.0, "loud words {:.1}", at(-8.0));
        assert!(at(-66.0) < 1.0, "noise {:.1}", at(-66.0));
    }
}

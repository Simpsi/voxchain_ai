//! Pitch detection (YIN on a decimated, low-passed signal) and real-time pitch correction
//! using pitch-synchronous overlap-add (PSOLA), which keeps the formants of the voice intact.

use super::biquad::{Biquad, Coeffs};
use std::collections::VecDeque;

// ---------------------------------------------------------------------------------------------
// Pitch detector
// ---------------------------------------------------------------------------------------------

/// Sum of squared differences. Eight independent partial sums let the compiler use SIMD
/// (a single running float sum can't be vectorised without changing the rounding order).
#[inline]
fn sq_diff(a: &[f32], b: &[f32]) -> f32 {
    let n = a.len().min(b.len());
    let (a, b) = (&a[..n], &b[..n]);
    let mut acc = [0.0f32; 8];
    let mut ca = a.chunks_exact(8);
    let mut cb = b.chunks_exact(8);
    for (pa, pb) in (&mut ca).zip(&mut cb) {
        for k in 0..8 {
            let d = pa[k] - pb[k];
            acc[k] += d * d;
        }
    }
    let mut s = (acc[0] + acc[4]) + (acc[1] + acc[5]) + (acc[2] + acc[6]) + (acc[3] + acc[7]);
    for (p, q) in ca.remainder().iter().zip(cb.remainder()) {
        let d = p - q;
        s += d * d;
    }
    s
}

pub const MIN_FREQ: f32 = 70.0;
pub const MAX_FREQ: f32 = 1100.0;

#[derive(Clone, Copy, Debug)]
pub struct PitchEstimate {
    pub freq: f32,
    /// 0..1, higher is more periodic
    pub clarity: f32,
    /// RMS of the analysed window (linear)
    pub rms: f32,
}

pub struct PitchDetector {
    decim: usize,
    decim_count: usize,
    sr_d: f32,
    lp: [Biquad; 2],
    buf: Vec<f32>,
    pos: usize,
    filled: usize,
    w: usize,
    tau_min: usize,
    tau_max: usize,
    hop: usize,
    hop_count: usize,
    diff: Vec<f32>,
    frame: Vec<f32>,
    threshold: f32,
}

impl PitchDetector {
    pub fn new(sr: f32) -> Self {
        let decim = ((sr / 24000.0).round() as usize).max(1);
        let sr_d = sr / decim as f32;
        let tau_max = (sr_d / MIN_FREQ).ceil() as usize + 2;
        let tau_min = ((sr_d / MAX_FREQ).floor() as usize).max(2);
        let w = ((sr_d * 0.022) as usize).max(tau_max); // ~22 ms integration window
        let size = (w + tau_max + 8).next_power_of_two();
        Self {
            decim,
            decim_count: 0,
            sr_d,
            lp: [
                Biquad::new(Coeffs::lowpass(sr, 1800.0, 0.541)),
                Biquad::new(Coeffs::lowpass(sr, 1800.0, 1.307)),
            ],
            buf: vec![0.0; size],
            pos: 0,
            filled: 0,
            w,
            tau_min,
            tau_max,
            hop: ((sr_d * 0.005) as usize).max(16),
            hop_count: 0,
            diff: vec![0.0; tau_max + 2],
            frame: vec![0.0; w + tau_max + 2],
            threshold: 0.18,
        }
    }

    pub fn reset(&mut self) {
        self.buf.iter_mut().for_each(|x| *x = 0.0);
        self.filled = 0;
        self.lp.iter_mut().for_each(|b| b.reset());
    }

    /// Pushes one full-rate sample. Returns a new estimate every hop (~5 ms), `None` otherwise.
    /// An estimate with `freq == 0` means "unvoiced".
    #[inline]
    pub fn push(&mut self, x: f32) -> Option<PitchEstimate> {
        let y0 = self.lp[0].process(x);
        let y = self.lp[1].process(y0);
        self.decim_count += 1;
        if self.decim_count < self.decim {
            return None;
        }
        self.decim_count = 0;
        let mask = self.buf.len() - 1;
        self.pos = (self.pos + 1) & mask;
        self.buf[self.pos] = y;
        self.filled = (self.filled + 1).min(self.buf.len());
        self.hop_count += 1;
        if self.hop_count < self.hop || self.filled < self.w + self.tau_max + 1 {
            return None;
        }
        self.hop_count = 0;
        Some(self.detect())
    }

    fn detect(&mut self) -> PitchEstimate {
        let mask = self.buf.len() - 1;
        let len = self.w + self.tau_max + 1;
        // copy the most recent `len` samples in chronological order
        let start = self.pos.wrapping_sub(len - 1);
        for i in 0..len {
            self.frame[i] = self.buf[(start + i) & mask];
        }
        let w = self.w;
        let x = &self.frame[..len];
        let mut energy = 0.0f32;
        for v in &x[..w] {
            energy += v * v;
        }
        let rms = (energy / w as f32).sqrt();
        if rms < 1e-4 {
            return PitchEstimate { freq: 0.0, clarity: 0.0, rms };
        }
        // difference function
        self.diff[0] = 0.0;
        for tau in 1..=self.tau_max {
            self.diff[tau] = sq_diff(&x[..w], &x[tau..tau + w]);
        }
        // cumulative mean normalised difference
        let mut running = 0.0f32;
        self.diff[0] = 1.0;
        for tau in 1..=self.tau_max {
            running += self.diff[tau];
            self.diff[tau] = if running > 0.0 { self.diff[tau] * tau as f32 / running } else { 1.0 };
        }
        // absolute threshold: first dip below threshold, then walk to the local minimum
        let mut found = None;
        let mut tau = self.tau_min;
        while tau < self.tau_max {
            if self.diff[tau] < self.threshold {
                while tau + 1 < self.tau_max && self.diff[tau + 1] < self.diff[tau] {
                    tau += 1;
                }
                found = Some(tau);
                break;
            }
            tau += 1;
        }
        let tau = match found {
            Some(t) => t,
            None => return PitchEstimate { freq: 0.0, clarity: 0.0, rms },
        };
        // parabolic interpolation
        let (a, b, c) = (self.diff[tau - 1], self.diff[tau], self.diff[tau + 1]);
        let denom = a - 2.0 * b + c;
        let shift = if denom.abs() > 1e-9 { (0.5 * (a - c) / denom).clamp(-0.5, 0.5) } else { 0.0 };
        let period = tau as f32 + shift;
        PitchEstimate {
            freq: self.sr_d / period,
            clarity: (1.0 - b).clamp(0.0, 1.0),
            rms,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Scales
// ---------------------------------------------------------------------------------------------

/// Bit masks of allowed pitch classes relative to the root (bit 0 = root).
pub fn scale_mask(scale: usize) -> u16 {
    let steps: &[u16] = match scale {
        1 => &[0, 2, 4, 5, 7, 9, 11],  // major
        2 => &[0, 2, 3, 5, 7, 8, 10],  // natural minor
        3 => &[0, 2, 3, 5, 7, 8, 11],  // harmonic minor
        4 => &[0, 2, 4, 7, 9],         // major pentatonic
        5 => &[0, 3, 5, 7, 10],        // minor pentatonic
        _ => &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
    };
    steps.iter().fold(0u16, |m, s| m | (1 << s))
}

/// Nearest allowed MIDI note (fractional input) for the given key (0 = C) and scale mask.
pub fn nearest_note(midi: f32, key: usize, mask: u16) -> f32 {
    let base = midi.round() as i32;
    let mut best = base as f32;
    let mut best_d = f32::MAX;
    for off in -6..=6 {
        let n = base + off;
        let pc = ((n - key as i32) % 12 + 12) % 12;
        if mask & (1 << pc) != 0 {
            let d = (n as f32 - midi).abs();
            if d < best_d {
                best_d = d;
                best = n as f32;
            }
        }
    }
    best
}

#[inline]
pub fn freq_to_midi(f: f32) -> f32 {
    69.0 + 12.0 * (f / 440.0).log2()
}

// ---------------------------------------------------------------------------------------------
// PSOLA tuner
// ---------------------------------------------------------------------------------------------

pub struct Tuner {
    sr: f32,
    det: PitchDetector,
    input: Vec<f32>,
    out: Vec<f32>,
    wsum: Vec<f32>,
    mask: usize,
    n: i64,
    latency: usize,
    p_max: f32,
    // pitch state
    voiced: bool,
    period: f32,
    detected_midi: f32,
    target_note: f32,
    corr_semi: f32,
    corr_target: f32,
    // analysis marks (position, period)
    marks: VecDeque<(i64, f32)>,
    last_mark: i64,
    // synthesis state
    next_syn: f64,
    syn_voiced: bool,
    locked: bool,
    off: f32,
    last_s: i64,
    last_a: i64,
    uv_period: f32,
    // window table
    hann: Vec<f32>,
    // params
    key: usize,
    scale: u16,
    speed_c: f32,
    strength: f32,
    /// constant transposition (semitones) on top of the correction
    shift_semi: f32,
    /// input samples read per output sample inside a grain (formant scale factor)
    formant: f32,
}

impl Tuner {
    pub fn new(sr: f32) -> Self {
        let p_max = sr / MIN_FREQ;
        let latency = (2.6 * p_max) as usize + 64;
        let size = (latency * 4).next_power_of_two();
        let hann_len = 2048;
        let hann = (0..=hann_len)
            .map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / hann_len as f32).cos())
            .collect();
        Self {
            sr,
            det: PitchDetector::new(sr),
            input: vec![0.0; size],
            out: vec![0.0; size],
            wsum: vec![0.0; size],
            mask: size - 1,
            n: 0,
            latency,
            p_max,
            voiced: false,
            period: sr * 0.005,
            detected_midi: 0.0,
            target_note: 0.0,
            corr_semi: 0.0,
            corr_target: 0.0,
            marks: VecDeque::with_capacity(512),
            last_mark: 0,
            next_syn: 0.0,
            syn_voiced: false,
            locked: false,
            off: 0.0,
            last_s: 0,
            last_a: 0,
            uv_period: (sr * 0.004).round(),
            hann,
            key: 0,
            scale: scale_mask(0),
            speed_c: 0.0,
            strength: 1.0,
            shift_semi: 0.0,
            formant: 1.0,
        }
    }

    /// Transpose and formant shift, both in semitones.
    pub fn set_shift(&mut self, pitch_semi: f32, formant_semi: f32) {
        self.shift_semi = if pitch_semi.is_finite() { pitch_semi.clamp(-12.0, 12.0) } else { 0.0 };
        let f = if formant_semi.is_finite() { formant_semi.clamp(-5.0, 5.0) } else { 0.0 };
        // snap tiny values to exactly 1 so the bit-exact identity path stays available
        self.formant = if f.abs() < 0.005 { 1.0 } else { 2f32.powf(f / 12.0) };
    }

    pub fn latency(&self) -> usize {
        self.latency
    }

    pub fn reset(&mut self) {
        self.input.iter_mut().for_each(|x| *x = 0.0);
        self.out.iter_mut().for_each(|x| *x = 0.0);
        self.wsum.iter_mut().for_each(|x| *x = 0.0);
        self.marks.clear();
        self.det.reset();
        self.voiced = false;
        self.syn_voiced = false;
        self.locked = false;
        self.off = 0.0;
        self.corr_semi = 0.0;
        self.corr_target = 0.0;
        self.last_mark = self.n;
        self.next_syn = self.n as f64;
    }

    pub fn set_params(&mut self, key: usize, scale: usize, speed_ms: f32, strength: f32) {
        self.key = key % 12;
        self.scale = scale_mask(scale);
        // speed is the time to (roughly) reach the target pitch; 0 = instant ("robot" hard-tune)
        self.speed_c = super::util::tc_coeff(speed_ms * 0.4, self.sr);
        self.strength = strength.clamp(0.0, 1.0);
    }

    /// (detected MIDI note, applied correction in cents) for the GUI.
    pub fn display(&self) -> Option<(f32, f32)> {
        if self.voiced {
            Some((self.detected_midi, self.corr_semi * 100.0))
        } else {
            None
        }
    }

    #[inline]
    fn window(&self, k: f32, half: f32) -> f32 {
        // k in [-half, half] -> hann table
        let pos = (k / half + 1.0) * 0.5 * (self.hann.len() - 1) as f32;
        if pos < 0.0 {
            return 0.0;
        }
        let i = pos as usize;
        if i + 1 >= self.hann.len() {
            return 0.0;
        }
        let f = pos - i as f32;
        self.hann[i] + (self.hann[i + 1] - self.hann[i]) * f
    }

    fn update_pitch(&mut self, est: PitchEstimate) {
        let voiced = est.freq > 0.0 && est.clarity > 0.75 && est.rms > 0.001;
        if voiced {
            let midi = freq_to_midi(est.freq);
            // note hysteresis: stick to the current target until clearly closer to another note
            let keep = self.voiced
                && (midi - self.target_note).abs() < 0.65
                && nearest_note(self.target_note, self.key, self.scale) == self.target_note;
            if !keep {
                self.target_note = nearest_note(midi, self.key, self.scale);
            }
            self.detected_midi = midi;
            self.corr_target = ((self.target_note - midi) * self.strength).clamp(-2.5, 2.5);
            let new_period = self.sr / est.freq;
            if !self.voiced {
                self.period = new_period;
            } else {
                self.period += (new_period - self.period) * 0.5;
            }
        } else {
            self.corr_target = 0.0;
        }
        self.voiced = voiced;
    }

    fn place_marks(&mut self) {
        // analysis marks need a full period of input on both sides
        loop {
            let step = if self.voiced { self.period } else { self.uv_period };
            let mut pos = self.last_mark + step.round() as i64;
            if pos + step.ceil() as i64 + 2 > self.n {
                break;
            }
            if self.voiced {
                // snap to the strongest peak near the expected position (pitch-synchronous marks)
                let r = (step * 0.25) as i64;
                let mut best = pos;
                let mut best_v = f32::MIN;
                let lo = pos - r;
                let hi = (pos + r).min(self.n - step.ceil() as i64 - 2);
                let mut p = lo;
                while p <= hi {
                    let v = self.input[(p as usize) & self.mask].abs();
                    if v > best_v {
                        best_v = v;
                        best = p;
                    }
                    p += 1;
                }
                pos = best.max(self.last_mark + (step * 0.5) as i64);
            }
            self.marks.push_back((pos, step));
            self.last_mark = pos;
            if self.marks.len() > 400 {
                self.marks.pop_front();
            }
        }
    }

    /// Nearest analysis mark to `t`, together with the local mark spacing.
    fn nearest_mark(&mut self, t: f32) -> Option<(i64, f32)> {
        let t = t.round() as i64;
        while self.marks.len() > 3 && self.marks[1].0 < t - (self.p_max as i64) * 3 {
            self.marks.pop_front();
        }
        let mut best: Option<usize> = None;
        let mut best_d = i64::MAX;
        for (i, &(p, _)) in self.marks.iter().enumerate() {
            let d = (p - t).abs();
            if d < best_d {
                best_d = d;
                best = Some(i);
            } else if p > t {
                break;
            }
        }
        best.map(|i| {
            let (p, per) = self.marks[i];
            let spacing = if i + 1 < self.marks.len() {
                (self.marks[i + 1].0 - p) as f32
            } else {
                per
            };
            (p, spacing.clamp(per * 0.5, per * 1.5))
        })
    }

    /// First analysis mark after position `pos`.
    fn mark_after(&self, pos: i64) -> Option<(i64, f32)> {
        self.marks.iter().find(|(p, _)| *p > pos).copied()
    }

    fn add_grain(&mut self, s: i64, a: i64, half: f32) {
        let half = half.max(16.0);
        if self.formant != 1.0 {
            self.add_grain_formant(s, a, half);
            return;
        }
        let h = half as i64;
        let read_pos = self.n - self.latency as i64;
        for k in -h..=h {
            if s + k <= read_pos {
                continue; // never write into already emitted output
            }
            let w = self.window(k as f32, half);
            let src = self.input[((a + k) as usize) & self.mask];
            let idx = ((s + k) as usize) & self.mask;
            self.out[idx] += src * w;
            self.wsum[idx] += w;
        }
    }

    /// Grain read faster (formants up) or slower (formants down) than it is written; the grain
    /// spacing still sets the pitch, so pitch and formants move independently.
    fn add_grain_formant(&mut self, s: i64, a: i64, half: f32) {
        let f = self.formant;
        let out_half = (half / f).max(8.0);
        let h = out_half as i64;
        let read_pos = self.n - self.latency as i64;
        for k in -h..=h {
            if s + k <= read_pos {
                continue;
            }
            let w = self.window(k as f32, out_half);
            let off = k as f32 * f;
            let i0 = off.floor();
            let fr = off - i0;
            let i0 = i0 as i64;
            let x0 = self.input[((a + i0) as usize) & self.mask];
            let x1 = self.input[((a + i0 + 1) as usize) & self.mask];
            let idx = ((s + k) as usize) & self.mask;
            self.out[idx] += (x0 + (x1 - x0) * fr) * w;
            self.wsum[idx] += w;
        }
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        self.n += 1;
        let n = self.n;
        self.input[(n as usize) & self.mask] = x;

        if let Some(est) = self.det.push(x) {
            self.update_pitch(est);
        }
        // smooth the correction (retune speed)
        self.corr_semi = self.corr_target + (self.corr_semi - self.corr_target) * self.speed_c;

        self.place_marks();

        loop {
            if self.voiced {
                // soft dead band of 3 cents: in-tune material is reconstructed bit-exactly
                let c = self.corr_semi;
                let c = c.signum() * (c.abs() - 0.03).max(0.0) + self.shift_semi;
                let ratio = 2f32.powf(c / 12.0);

                if !self.syn_voiced {
                    // entering a voiced region: align the synthesis grid to a pitch mark
                    let s = self.next_syn.round() as i64;
                    let Some((a0, _)) = self.nearest_mark(s as f32 - self.off) else {
                        break;
                    };
                    self.next_syn = a0 as f64 + self.off as f64;
                    self.last_a = a0 - 1;
                    self.last_s = self.last_a + self.off.round() as i64;
                    self.syn_voiced = true;
                    self.locked = false;
                }

                if ratio == 1.0 {
                    // no correction needed: walk the analysis marks one by one (identity)
                    if !self.locked {
                        self.off = (self.last_s - self.last_a) as f32;
                        self.locked = true;
                    }
                    let Some((a, per)) = self.mark_after(self.last_a) else {
                        break;
                    };
                    let s = a + self.off.round() as i64;
                    if a + per.ceil() as i64 + 2 > n || s + per.ceil() as i64 + 2 > n {
                        break;
                    }
                    self.add_grain(s, a, per);
                    self.last_s = s;
                    self.last_a = a;
                    self.next_syn = s as f64 + per as f64;
                } else {
                    // PSOLA: grains from the nearest analysis mark, re-spaced at the new period
                    if self.locked {
                        // leaving identity mode: continue one (corrected) period after the last grain
                        self.next_syn = self.last_s as f64 + (self.period / ratio) as f64;
                        self.locked = false;
                    }
                    let s = self.next_syn.round() as i64;
                    let t = s - self.off.round() as i64;
                    // wait until the analysis marks around the target time exist
                    if self.last_mark < t - (self.period * 0.5) as i64 {
                        break;
                    }
                    let Some((a, spacing)) = self.nearest_mark(t as f32) else {
                        break;
                    };
                    if a + spacing.ceil() as i64 + 2 > n || s + spacing.ceil() as i64 + 2 > n {
                        break;
                    }
                    self.add_grain(s, a, spacing);
                    self.last_s = s;
                    self.last_a = a;
                    self.next_syn += (spacing / ratio).max(16.0) as f64;
                }
            } else {
                let s = self.next_syn.round() as i64;
                if self.syn_voiced {
                    // leaving a voiced region: continue from where the last grain read
                    self.off = (self.last_s - self.last_a) as f32;
                    self.syn_voiced = false;
                    self.locked = false;
                }
                let per = self.uv_period;
                let a = s - self.off.round() as i64;
                if a + per as i64 + 2 > n || s + per as i64 + 2 > n {
                    break;
                }
                self.add_grain(s, a, per);
                // slowly return to zero offset (tiny, inaudible time warp on noise/silence)
                let step = 0.2 * per;
                self.off -= self.off.clamp(-step, step);
                self.next_syn += per as f64;
            }
        }

        // read the output `latency` samples behind
        let r = ((n - self.latency as i64) as usize) & self.mask;
        let ws = self.wsum[r];
        let y = if ws > 0.25 { self.out[r] / ws } else { self.out[r] * 4.0 };
        self.out[r] = 0.0;
        self.wsum[r] = 0.0;
        y
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Glottal-pulse-like test signal (band-limited sawtooth).
    fn voice_like(sr: f32, f: f32, n: usize) -> Vec<f32> {
        let mut out = vec![0.0; n];
        let harmonics = ((sr * 0.45) / f) as usize;
        for (i, o) in out.iter_mut().enumerate() {
            let t = i as f32 / sr;
            let mut s = 0.0;
            for h in 1..=harmonics.min(40) {
                s += (std::f32::consts::TAU * f * h as f32 * t).sin() / h as f32;
            }
            *o = s * 0.2;
        }
        out
    }

    fn measure(sr: f32, x: &[f32]) -> f32 {
        let mut det = PitchDetector::new(sr);
        let mut freqs = Vec::new();
        for &v in x {
            if let Some(e) = det.push(v) {
                if e.freq > 0.0 && e.clarity > 0.8 {
                    freqs.push(e.freq);
                }
            }
        }
        freqs.sort_by(|a, b| a.partial_cmp(b).unwrap());
        freqs[freqs.len() / 2]
    }

    #[test]
    fn detector_finds_pitch() {
        let sr = 48000.0;
        for f in [82.0f32, 110.0, 196.0, 330.0, 523.0, 880.0] {
            let x = voice_like(sr, f, 24000);
            let m = measure(sr, &x);
            let cents = 1200.0 * (m / f).log2();
            assert!(cents.abs() < 5.0, "f {f} measured {m} ({cents} cents)");
        }
    }

    #[test]
    fn scale_quantisation() {
        let mask = scale_mask(1); // C major
        assert_eq!(nearest_note(60.8, 0, mask), 60.0); // C+80c -> C (D is 120c away)
        assert_eq!(nearest_note(61.6, 0, mask), 62.0);
        assert_eq!(nearest_note(65.9, 0, mask), 65.0); // F+90c -> F (G is 110c away)
        assert_eq!(nearest_note(66.4, 0, mask), 67.0); // F#+40c -> G
        let chrom = scale_mask(0);
        assert_eq!(nearest_note(66.4, 0, chrom), 66.0);
    }

    #[test]
    fn tuner_corrects_sharp_note() {
        let sr = 48000.0;
        let mut t = Tuner::new(sr);
        t.set_params(0, 1, 0.0, 1.0); // C major, instant
        let f_in = 220.0 * 2f32.powf(35.0 / 1200.0); // A3 + 35 cents
        let x = voice_like(sr, f_in, 48000 * 2);
        let y: Vec<f32> = x.iter().map(|&v| t.process(v)).collect();
        let m = measure(sr, &y[24000..]);
        let cents = 1200.0 * (m / 220.0).log2();
        assert!(cents.abs() < 8.0, "output {m} Hz is {cents} cents off A3");
        assert!(y[24000..].iter().all(|v| v.is_finite()));
        let rms_in = (x[24000..].iter().map(|v| v * v).sum::<f32>() / 72000.0).sqrt();
        let rms_out = (y[24000..].iter().map(|v| v * v).sum::<f32>() / 72000.0).sqrt();
        assert!((rms_out / rms_in - 1.0).abs() < 0.25, "level changed {rms_in} -> {rms_out}");
    }

    #[test]
    fn tuner_is_transparent_when_in_tune() {
        let sr = 44100.0;
        let mut t = Tuner::new(sr);
        t.set_params(9, 0, 10.0, 1.0);
        let x = voice_like(sr, 220.0, 44100);
        let y: Vec<f32> = x.iter().map(|&v| t.process(v)).collect();
        let lat = t.latency() as i64;
        // PSOLA may settle with a constant offset of a few samples after the onset; in tune the
        // output must then be an exact (delayed) copy of the input.
        let mut best = (0i64, f32::MAX);
        for lag in (lat - 60)..(lat + 60) {
            let e: f32 = (20000..44100).map(|k| (y[k] - x[(k as i64 - lag) as usize]).powi(2)).sum();
            if e < best.1 {
                best = (lag, e);
            }
        }
        let sig: f32 = (20000..44100).map(|k| x[k - lat as usize].powi(2)).sum();
        let snr = 10.0 * (sig / best.1.max(1e-12)).log10();
        assert!((best.0 - lat).abs() < 50, "offset too large: {} vs {}", best.0, lat);
        assert!(snr > 40.0, "in-tune signal degraded, SNR {snr} dB");
    }

    /// Spectral centroid (Hz) of the last second.
    fn centroid(sr: f32, x: &[f32]) -> f32 {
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
        let (mut num, mut den) = (0.0f64, 0.0f64);
        for (k, c) in out.iter().enumerate() {
            let m = c.norm() as f64;
            num += k as f64 * sr as f64 / n as f64 * m;
            den += m;
        }
        (num / den) as f32
    }

    fn run(t: &mut Tuner, x: &[f32]) -> Vec<f32> {
        x.iter().map(|&v| t.process(v)).collect()
    }

    #[test]
    fn transpose_keeps_tracking() {
        let sr = 48000.0;
        let x = voice_like(sr, 220.0, 96000);
        for (semi, want) in [(12.0, 440.0), (4.0, 220.0 * 2f32.powf(4.0 / 12.0)), (-5.0, 220.0 * 2f32.powf(-5.0 / 12.0))] {
            let mut t = Tuner::new(sr);
            t.set_params(0, 0, 0.0, 0.0); // no correction, pure transpose
            t.set_shift(semi, 0.0);
            let y = run(&mut t, &x);
            let f = measure(sr, &y[48000..]);
            let cents = 1200.0 * (f / want).log2();
            assert!(cents.abs() < 15.0, "shift {semi}: got {f:.1} Hz, want {want:.1} Hz ({cents:+.1} ct)");
        }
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
    fn zero_shift_stays_bit_exact_identity_path() {
        let mut t = Tuner::new(48000.0);
        t.set_shift(0.001, 0.001);
        assert_eq!(t.formant, 1.0);
    }
}

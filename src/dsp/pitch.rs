//! Pitch detection and musical scales.
//!
//! The detector is YIN on a low-passed, decimated copy of the input, with two changes for
//! real-time pitch correction:
//! - centred difference function: for every lag the two compared segments are centred on the
//!   same instant, so each estimate describes one well-defined input time (`time`). The tuner
//!   uses it to line the correction up with the audio instead of correcting ~20 ms too late;
//! - continuity: while a voice is tracked, a dip near the previous period wins over a jump of
//!   more than a few semitones unless the jump is clearly better (no octave flips on breathy or
//!   formant-heavy notes).

use super::biquad::{Biquad, Coeffs};

/// Sums of squared differences of `LAGS` pairs of equally long slices. Eight independent partial
/// sums each let the compiler use SIMD (a single running float sum can't be vectorised without
/// changing the rounding order); four pairs at once keep the CPU busy while each sum waits for its
/// last addition.
#[inline]
fn sq_diffs(a: [&[f32]; LAGS], b: [&[f32]; LAGS]) -> [f32; LAGS] {
    let n = a[0].len();
    let (a, b) = (a.map(|a| a[..n].as_chunks::<8>()), b.map(|b| b[..n].as_chunks::<8>()));
    let mut acc = [[0.0f32; 8]; LAGS];
    for at in 0..n / 8 {
        for i in 0..LAGS {
            let (a, b) = (&a[i].0[at], &b[i].0[at]);
            let d: [f32; 8] = std::array::from_fn(|k| a[k] - b[k]);
            acc[i] = std::array::from_fn(|k| acc[i][k] + d[k] * d[k]);
        }
    }
    std::array::from_fn(|i| total(&acc[i], a[i].1, b[i].1))
}

/// The partial sums plus the last few samples. (Kept out of line: inlined, the compiler would
/// vectorise across the pairs instead of along them.)
#[inline(never)]
fn total(acc: &[f32; 8], a: &[f32], b: &[f32]) -> f32 {
    let s = (acc[0] + acc[4]) + (acc[1] + acc[5]) + (acc[2] + acc[6]) + (acc[3] + acc[7]);
    a.iter().zip(b).fold(s, |s, (a, b)| s + (a - b) * (a - b))
}

pub const MIN_FREQ: f32 = 70.0;
pub const MAX_FREQ: f32 = 1100.0;

/// Lags of the difference function worked out in one go.
const LAGS: usize = 4;

/// Corner of the detector's 4th-order Butterworth low-pass.
const LP_HZ: f32 = 1800.0;

#[derive(Clone, Copy, Debug)]
pub struct PitchEstimate {
    /// Hz; 0 = no periodicity found
    pub freq: f32,
    /// 0..1, higher is more periodic
    pub clarity: f32,
    /// RMS of the analysed window (linear)
    pub rms: f32,
    /// input sample index (counting pushed samples from 1) the estimate describes
    pub time: f64,
}

pub struct PitchDetector {
    decim: usize,
    decim_count: usize,
    sr_d: f32,
    lp: [Biquad; 2],
    /// ring of `size` samples, stored twice so that every stretch of it is one straight slice
    buf: Vec<f32>,
    size: usize,
    pos: usize,
    filled: usize,
    w: usize,
    tau_min: usize,
    tau_max: usize,
    half: usize,
    hop: usize,
    hop_count: usize,
    /// difference function of the next estimate, per lag; lags `1..=ready` are worked out already
    diff: Vec<f32>,
    ready: usize,
    /// lags the next estimate looks at (0 = silence), and the RMS of its frame
    lags: usize,
    rms: f32,
    n: i64,
    /// full-rate samples between the newest input sample and the centre of an estimate
    delay: f64,
    /// period (decimated samples) of the voice being tracked, 0 = none
    prev_tau: f32,
    prev_age: u32,
}

impl PitchDetector {
    pub fn new(sr: f32) -> Self {
        let decim = ((sr / 24000.0).round() as usize).max(1);
        let sr_d = sr / decim as f32;
        let tau_max = (sr_d / MIN_FREQ).ceil() as usize + 2;
        let tau_min = ((sr_d / MAX_FREQ).floor() as usize).max(2);
        // 16 ms integration window: about one period of the lowest note, several of a normal one
        let w = ((sr_d * 0.016) as usize).max(tau_max / 2 + 8);
        let half = (w + tau_max) / 2 + 2;
        let size = (2 * half + 8).next_power_of_two();
        // group delay of the two low-pass sections at low frequencies: sum of 1/(Q w0)
        let lp_delay = (1.0 / 0.541 + 1.0 / 1.307) / (std::f32::consts::TAU * LP_HZ) * sr;
        Self {
            decim,
            decim_count: 0,
            sr_d,
            lp: [
                Biquad::new(Coeffs::lowpass(sr, LP_HZ, 0.541)),
                Biquad::new(Coeffs::lowpass(sr, LP_HZ, 1.307)),
            ],
            buf: vec![0.0; 2 * size],
            size,
            pos: 0,
            filled: 0,
            w,
            tau_min,
            tau_max,
            half,
            hop: ((sr_d * 0.005) as usize).max(16),
            hop_count: 0,
            diff: vec![0.0; tau_max + 4 + LAGS],
            ready: 0,
            lags: 0,
            rms: 0.0,
            n: 0,
            delay: (half * decim) as f64 + lp_delay as f64,
            prev_tau: 0.0,
            prev_age: 0,
        }
    }

    /// How far (full-rate samples) behind the newest input the newest estimate can lie, one hop
    /// included: run this far behind the input and there is always a pitch for the sample at hand.
    pub fn lookahead(&self) -> usize {
        (self.delay + (self.hop * self.decim) as f64).ceil() as usize + 1
    }

    /// Time between two estimates in seconds.
    pub fn hop_seconds(&self) -> f32 {
        self.hop as f32 / self.sr_d
    }

    pub fn reset(&mut self) {
        self.buf.iter_mut().for_each(|x| *x = 0.0);
        self.filled = 0;
        self.hop_count = 0;
        self.lp.iter_mut().for_each(|b| b.reset());
        self.prev_tau = 0.0;
        self.prev_age = 0;
    }

    /// Pushes one full-rate sample. Returns a new estimate every hop (~5 ms), `None` otherwise.
    #[inline]
    pub fn push(&mut self, x: f32) -> Option<PitchEstimate> {
        self.n += 1;
        let y0 = self.lp[0].process(x);
        let y = self.lp[1].process(y0);
        self.decim_count += 1;
        if self.decim_count < self.decim {
            return None;
        }
        self.decim_count = 0;
        self.pos = (self.pos + 1) & (self.size - 1);
        self.buf[self.pos] = y;
        self.buf[self.pos + self.size] = y;
        self.filled = (self.filled + 1).min(self.size);
        self.hop_count += 1;
        if self.hop_count < self.hop || self.filled < 2 * self.half + 1 {
            self.work_ahead();
            return None;
        }
        if self.hop_count > self.hop {
            // right after a reset: nothing was worked out ahead
            self.start_frame(0);
        }
        self.hop_count = 0;
        Some(self.detect())
    }

    /// `n` samples of the frame of the estimate due in `left` samples, from the frame's sample `at` on.
    #[inline]
    fn frame(&self, left: usize, at: usize, n: usize) -> &[f32] {
        let start = (self.pos + left).wrapping_sub(2 * self.half - at) & (self.size - 1);
        &self.buf[start..start + n]
    }

    /// Starts the frame of the estimate due in `left` samples: its level, and how many lags to
    /// look at. While tracking, up to a bit more than an octave below the voice (cheaper; a bigger
    /// leap down is found as soon as tracking lapses); none in silence.
    fn start_frame(&mut self, left: usize) {
        let mut energy = 0.0f32;
        for v in self.frame(left, self.half - self.w / 2, self.w) {
            energy += v * v;
        }
        self.rms = (energy / self.w as f32).sqrt();
        self.ready = 0;
        self.lags = if self.rms < 1e-4 {
            0
        } else if self.prev_tau > 0.0 {
            ((self.prev_tau * 2.3) as usize).clamp(self.tau_min + 4, self.tau_max) + 1
        } else {
            self.tau_max + 1
        };
    }

    /// Centred difference function for the next lags: both segments of a lag are centred on the
    /// middle of the frame.
    fn next_lags(&mut self, left: usize) {
        let (tau, w) = (self.ready + 1, self.w);
        let at = |i: usize| self.half - (w + tau + i) / 2;
        let a = std::array::from_fn(|i| self.frame(left, at(i), w));
        let b = std::array::from_fn(|i| self.frame(left, at(i) + tau + i, w));
        let d = sq_diffs(a, b);
        self.diff[tau..tau + LAGS].copy_from_slice(&d);
        self.ready += LAGS;
    }

    /// The difference function is most of the work of an estimate. Most lags only need audio from
    /// well before it is due, so they are worked out evenly over the samples until then instead of
    /// all at once (which made one audio block in four much slower than the others).
    #[inline]
    fn work_ahead(&mut self) {
        if self.filled < 2 * self.half + 1 {
            return;
        }
        let left = self.hop - self.hop_count;
        if self.hop_count == 1 {
            self.start_frame(left);
        }
        while self.ready * self.hop < self.lags * self.hop_count && self.ready < self.lags {
            // the later segment of the longest one has to be there already
            let tau = self.ready + LAGS;
            if self.half - (self.w + tau) / 2 + tau + self.w > 2 * self.half + 1 - left {
                break;
            }
            self.next_lags(left);
        }
    }

    fn lost(&mut self) {
        self.prev_age += 1;
        if self.prev_age > 3 {
            self.prev_tau = 0.0;
        }
    }

    fn detect(&mut self) -> PitchEstimate {
        let time = self.n as f64 - self.delay;
        let rms = self.rms;
        let none = PitchEstimate { freq: 0.0, clarity: 0.0, rms, time };
        if self.lags == 0 {
            self.lost();
            return none;
        }
        while self.ready < self.lags {
            self.next_lags(0);
        }
        let hi = self.lags - 1;
        // cumulative mean normalised difference
        let mut running = 0.0f32;
        self.diff[0] = 1.0;
        for tau in 1..=hi + 1 {
            running += self.diff[tau];
            self.diff[tau] = if running > 0.0 { self.diff[tau] * tau as f32 / running } else { 1.0 };
        }
        // candidate dips
        let mut cand = [(0usize, 0.0f32); 24];
        let mut nc = 0;
        for tau in self.tau_min..=hi {
            let v = self.diff[tau];
            if v < 0.6 && v <= self.diff[tau - 1] && v < self.diff[tau + 1] && nc < cand.len() {
                cand[nc] = (tau, v);
                nc += 1;
            }
        }
        let cand = &cand[..nc];
        let Some(deepest) = cand.iter().copied().min_by(|a, b| a.1.total_cmp(&b.1)) else {
            self.lost();
            return none;
        };
        // YIN: the first dip below the threshold (shortest period, no subharmonics), else the deepest
        let mut pick = cand.iter().copied().find(|c| c.1 < 0.2).unwrap_or(deepest);
        // continuity: stay with the tracked voice unless the jump is clearly better
        if self.prev_tau > 0.0 && (pick.0 as f32 / self.prev_tau).log2().abs() > 0.3 {
            let close = cand.iter().copied().filter(|c| (c.0 as f32 / self.prev_tau).log2().abs() < 0.34);
            if let Some(nb) = close.min_by(|a, b| a.1.total_cmp(&b.1)) {
                // a dip at a whole multiple of the pick is that tone's own subharmonic dip (after a
                // leap up by about an octave it sits right at the old period): only clearly
                // better counts there, or the tracker locks an octave (or more) low
                let k = (nb.0 as f32 / pick.0 as f32).round();
                let multiple = k >= 2.0 && (nb.0 as f32 / (k * pick.0 as f32) - 1.0).abs() < 0.08;
                if if multiple { nb.1 < pick.1 - 0.05 } else { nb.1 < pick.1 + 0.1 } {
                    pick = nb;
                }
            }
        }
        let (tau, v) = pick;
        if v > 0.5 {
            self.lost();
            return none;
        }
        // parabolic interpolation
        let (a, b, cc) = (self.diff[tau - 1], self.diff[tau], self.diff[tau + 1]);
        let denom = a - 2.0 * b + cc;
        let shift = if denom.abs() > 1e-9 { (0.5 * (a - cc) / denom).clamp(-0.5, 0.5) } else { 0.0 };
        let period = tau as f32 + shift;
        if v < 0.35 {
            self.prev_tau = period;
            self.prev_age = 0;
        } else {
            self.lost();
        }
        PitchEstimate {
            freq: self.sr_d / period,
            clarity: (1.0 - v).clamp(0.0, 1.0),
            rms,
            time,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Scales
// ---------------------------------------------------------------------------------------------

/// Bit masks of allowed pitch classes relative to the root (bit 0 = root).
pub fn scale_mask(scale: usize) -> u16 {
    let steps: &[u16] = match scale {
        1 => &[0, 2, 4, 5, 7, 9, 11], // major
        2 => &[0, 2, 3, 5, 7, 8, 10], // natural minor
        3 => &[0, 2, 3, 5, 7, 8, 11], // harmonic minor
        4 => &[0, 2, 4, 7, 9],        // major pentatonic
        5 => &[0, 3, 5, 7, 10],       // minor pentatonic
        6 => &[0, 2, 3, 5, 7, 9, 10], // dorian
        7 => &[0, 1, 3, 5, 7, 8, 10], // phrygian
        8 => &[0, 2, 4, 5, 7, 9, 10], // mixolydian
        9 => &[0, 3, 5, 6, 7, 10],    // blues
        _ => &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
    };
    steps.iter().fold(0u16, |m, s| m | (1 << s))
}

/// Whether a (whole) MIDI note belongs to the key/scale.
#[inline]
pub fn in_scale(note: f32, key: usize, mask: u16) -> bool {
    let pc = ((note.round() as i32 - key as i32) % 12 + 12) % 12;
    mask & (1 << pc) != 0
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

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Glottal-pulse-like test signal (band-limited sawtooth).
    pub fn voice_like(sr: f32, f: f32, n: usize) -> Vec<f32> {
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

    /// Median pitch (Hz) of a signal.
    pub fn measure(sr: f32, x: &[f32]) -> f32 {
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
    fn estimate_time_is_the_centre_of_the_analysed_audio() {
        // a pitch step at a known sample: the first estimate that sees the new pitch must be
        // stamped (close to) the step time, not ~20 ms later
        for sr in [44100.0f32, 48000.0, 96000.0] {
            let step = (sr * 0.5) as usize;
            let mut x = voice_like(sr, 220.0, step);
            x.extend(voice_like(sr, 330.0, step));
            let mut det = PitchDetector::new(sr);
            let mut first = None;
            for &v in &x {
                if let Some(e) = det.push(v) {
                    if first.is_none() && e.time > step as f64 - 0.01 * sr as f64 && e.freq > 300.0 && e.clarity > 0.8 {
                        first = Some(e.time);
                    }
                }
            }
            let t = first.unwrap();
            let err_ms = (t - step as f64) / sr as f64 * 1000.0;
            // the 16 ms window sees a change ±8 ms around it; estimates come every 5 ms
            assert!(err_ms > -6.0 && err_ms < 11.0, "{sr}: new pitch stamped {err_ms:.1} ms after the step");
            assert!(det.lookahead() as f32 / sr < 0.025, "{sr}: lookahead {} ms", det.lookahead() as f32 / sr * 1000.0);
        }
    }

    #[test]
    fn no_octave_flips_on_a_breathy_note() {
        // weak fundamental + noise: YIN alone tends to jump to the octave; tracking must not
        let sr = 48000.0;
        let n = 48000;
        let mut rng = super::super::util::Rng::new(7);
        let x: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f32 / sr;
                let w = std::f32::consts::TAU * 147.0 * t;
                0.05 * w.sin() + 0.2 * (2.0 * w).sin() + 0.12 * (3.0 * w).sin() + 0.04 * rng.next_f32()
            })
            .collect();
        let mut det = PitchDetector::new(sr);
        let (mut ok, mut all) = (0, 0);
        for &v in &x {
            if let Some(e) = det.push(v) {
                if e.freq > 0.0 && e.clarity > 0.5 {
                    all += 1;
                    if (1200.0 * (e.freq / 147.0).log2()).abs() < 50.0 {
                        ok += 1;
                    }
                }
            }
        }
        assert!(all > 150 && ok * 100 >= all * 97, "{ok}/{all} estimates on the fundamental");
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
        assert!(in_scale(64.0, 0, mask) && !in_scale(66.0, 0, mask));
        assert!(in_scale(68.0, 8, scale_mask(2))); // G# in G# minor
    }

    #[test]
    fn modes_and_blues() {
        let pcs = |scale: usize| (0..12).filter(|&s| scale_mask(scale) & (1 << s) != 0).collect::<Vec<_>>();
        assert_eq!(pcs(6), [0, 2, 3, 5, 7, 9, 10]); // dorian
        assert_eq!(pcs(7), [0, 1, 3, 5, 7, 8, 10]); // phrygian
        assert_eq!(pcs(8), [0, 2, 4, 5, 7, 9, 10]); // mixolydian
        assert_eq!(pcs(9), [0, 3, 5, 6, 7, 10]); // blues
        assert_eq!(pcs(10), (0..12).collect::<Vec<_>>()); // unknown: chromatic
        // D dorian = the white keys: C#+40c goes to D
        assert_eq!(nearest_note(61.4, 2, scale_mask(6)), 62.0);
        assert!(in_scale(71.0, 2, scale_mask(6)) && !in_scale(70.0, 2, scale_mask(6)));
        // E phrygian has F, not F#
        assert_eq!(nearest_note(65.7, 4, scale_mask(7)), 65.0);
        // G mixolydian has F, not F#
        assert!(in_scale(65.0, 7, scale_mask(8)) && !in_scale(66.0, 7, scale_mask(8)));
        // A blues: A C D D# E G; G#+40c -> A (60c) rather than G (140c), A#/B -> A or C by distance
        let blues = scale_mask(9);
        assert_eq!(nearest_note(68.4, 9, blues), 69.0);
        assert_eq!(nearest_note(63.2, 9, blues), 63.0);
        assert_eq!(nearest_note(70.4, 9, blues), 69.0);
        assert_eq!(nearest_note(71.6, 9, blues), 72.0);
    }

    #[test]
    fn follows_upward_leaps_of_an_octave_and_more() {
        // the new tone also dips at twice (three times) its period, right where the old voice
        // was: the tracker must take the new pitch, not stay an octave (or more) low
        for sr in [44100.0f32, 48000.0] {
            for (f1, f2) in [(196.0f32, 392.0f32), (165.0, 370.0), (130.0, 392.0), (220.0, 415.0)] {
                let step = (sr * 0.4) as usize;
                let mut x = voice_like(sr, f1, step);
                x.extend(voice_like(sr, f2, step));
                let mut det = PitchDetector::new(sr);
                let (mut ok, mut all) = (0, 0);
                for &v in &x {
                    if let Some(e) = det.push(v) {
                        if e.time > step as f64 + 0.02 * sr as f64 && e.freq > 0.0 && e.clarity > 0.5 {
                            all += 1;
                            if (1200.0 * (e.freq / f2).log2()).abs() < 50.0 {
                                ok += 1;
                            }
                        }
                    }
                }
                assert!(all > 50 && ok == all, "{sr}: {f1} -> {f2} Hz: {ok}/{all} estimates on the new pitch");
            }
        }
    }
}


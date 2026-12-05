//! Input analysis: levels, noise floor, spectral balance, vocal range and key estimate.
//! Runs on the audio thread only while the user has started an analysis.

use super::biquad::{Biquad, Coeffs};
use super::pitch::{freq_to_midi, PitchDetector};
use super::util::gain_to_db;
use super::mix::{BeatResult, FitResult};
use serde::{Deserialize, Serialize};

pub const BAND_NAMES: [&str; 6] = [
    "60-200 Hz (body/boom)",
    "200-500 Hz (mud)",
    "500-2k Hz (nasal/honk)",
    "2-5 kHz (presence/harshness)",
    "5-10 kHz (sibilance)",
    "10-16 kHz (air)",
];
const BAND_CENTERS: [(f32, f32); 6] = [
    (110.0, 0.8),
    (316.0, 1.1),
    (1000.0, 0.7),
    (3160.0, 1.1),
    (7070.0, 1.4),
    (12650.0, 1.6),
];

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct AnalysisResult {
    /// seconds of signal that were above the activity threshold
    pub active_seconds: f32,
    /// RMS of the active parts (dBFS)
    pub active_rms_db: f32,
    /// loudest 50 ms blocks (90th percentile, dBFS)
    pub loud_db: f32,
    /// sample peak (dBFS)
    pub peak_db: f32,
    /// noise floor estimate from the quietest blocks (dBFS)
    pub noise_floor_db: f32,
    /// band energy relative to the total energy of the active parts (dB)
    pub bands_db: Vec<f32>,
    /// lowest / median / highest sung note (MIDI numbers), if pitched material was found
    pub note_low: Option<f32>,
    pub note_median: Option<f32>,
    pub note_high: Option<f32>,
    /// estimated key, e.g. "A minor", with a 0..1 confidence
    pub key: Option<String>,
    pub key_root: Option<usize>,
    pub key_minor: Option<bool>,
    pub key_confidence: f32,
    /// input gain (dB) that was active while analysing
    pub input_gain_db: f32,
    /// whether enough vocal was heard for the vocal statistics to be meaningful
    #[serde(default)]
    pub vocal_present: bool,
    /// beat (sidechain) analysis, if a beat was connected
    #[serde(default)]
    pub beat: Option<BeatResult>,
    /// processed vocal vs. beat while both played
    #[serde(default)]
    pub fit: Option<FitResult>,
    /// correlation of the vocal input with the sidechain (about 0 for a dry vocal and a beat).
    /// High values mean the beat also runs through the vocal track, or the sidechain carries
    /// the vocal itself
    #[serde(default)]
    pub sidechain_corr: f32,
}

pub struct Analyzer {
    sr: f32,
    pub active: bool,
    block_len: usize,
    block_pos: usize,
    block_sq: f64,
    block_band_sq: [f64; 6],
    blocks_db: Vec<f32>,
    total_sq: f64,
    total_n: u64,
    band_sq: [f64; 6],
    peak: f32,
    bands: Vec<Biquad>,
    det: PitchDetector,
    pc_hist: [f32; 12],
    notes: Vec<f32>,
    pub max_seconds: f32,
    elapsed: usize,
    pub finished: Option<AnalysisResult>,
    input_gain_db: f32,
}

impl Analyzer {
    pub fn new(sr: f32) -> Self {
        Self {
            sr,
            active: false,
            block_len: (sr * 0.05) as usize,
            block_pos: 0,
            block_sq: 0.0,
            block_band_sq: [0.0; 6],
            blocks_db: Vec::with_capacity(4096),
            total_sq: 0.0,
            total_n: 0,
            band_sq: [0.0; 6],
            peak: 0.0,
            bands: BAND_CENTERS
                .iter()
                .map(|(f, q)| Biquad::new(Coeffs::bandpass(sr, *f, *q)))
                .collect(),
            det: PitchDetector::new(sr),
            pc_hist: [0.0; 12],
            notes: Vec::with_capacity(16384),
            max_seconds: 30.0,
            elapsed: 0,
            finished: None,
            input_gain_db: 0.0,
        }
    }

    pub fn start(&mut self, input_gain_db: f32) {
        self.active = true;
        self.block_pos = 0;
        self.block_sq = 0.0;
        self.block_band_sq = [0.0; 6];
        self.blocks_db.clear();
        self.total_sq = 0.0;
        self.total_n = 0;
        self.band_sq = [0.0; 6];
        self.peak = 0.0;
        self.pc_hist = [0.0; 12];
        self.notes.clear();
        self.elapsed = 0;
        self.finished = None;
        self.input_gain_db = input_gain_db;
        self.bands.iter_mut().for_each(|b| b.reset());
        self.det.reset();
    }

    /// Stops and computes the result (stored in `finished`).
    pub fn stop(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        self.finished = Some(self.compute());
    }

    #[inline]
    pub fn push(&mut self, x: f32) {
        if !self.active {
            return;
        }
        self.peak = self.peak.max(x.abs());
        self.block_sq += (x * x) as f64;
        for (i, b) in self.bands.iter_mut().enumerate() {
            let y = b.process(x);
            self.block_band_sq[i] += (y * y) as f64;
        }
        if let Some(e) = self.det.push(x) {
            if e.freq > 0.0 && e.clarity > 0.85 && e.rms > 0.003 {
                let m = freq_to_midi(e.freq);
                let pc = ((m.round() as i32 % 12) + 12) % 12;
                self.pc_hist[pc as usize] += e.rms;
                if self.notes.len() < self.notes.capacity() {
                    self.notes.push(m);
                }
            }
        }
        self.block_pos += 1;
        if self.block_pos >= self.block_len {
            let rms = (self.block_sq / self.block_len as f64).sqrt() as f32;
            let db = gain_to_db(rms);
            if self.blocks_db.len() < self.blocks_db.capacity() {
                self.blocks_db.push(db);
            }
            if db > -50.0 {
                self.total_sq += self.block_sq;
                self.total_n += self.block_len as u64;
                for i in 0..6 {
                    self.band_sq[i] += self.block_band_sq[i];
                }
            }
            self.block_pos = 0;
            self.block_sq = 0.0;
            self.block_band_sq = [0.0; 6];
            self.elapsed += 1;
        }
    }

    /// Progress 0..1 based on collected active audio.
    pub fn progress(&self) -> f32 {
        (self.total_n as f32 / self.sr / self.max_seconds).clamp(0.0, 1.0)
    }

    /// Seconds since the analysis started.
    pub fn elapsed_seconds(&self) -> f32 {
        self.elapsed as f32 * self.block_len as f32 / self.sr
    }

    /// True when the block history buffer is full.
    pub fn is_full(&self) -> bool {
        self.blocks_db.len() >= self.blocks_db.capacity()
    }

    pub fn active_seconds(&self) -> f32 {
        self.total_n as f32 / self.sr
    }

    fn compute(&mut self) -> AnalysisResult {
        let mut r = AnalysisResult {
            input_gain_db: self.input_gain_db,
            ..Default::default()
        };
        r.active_seconds = self.total_n as f32 / self.sr;
        r.vocal_present = r.active_seconds >= 2.0;
        r.peak_db = gain_to_db(self.peak);
        if self.total_n > 0 {
            r.active_rms_db = gain_to_db((self.total_sq / self.total_n as f64).sqrt() as f32);
            r.bands_db = (0..6)
                .map(|i| 10.0 * ((self.band_sq[i] / self.total_sq.max(1e-20)).max(1e-12)).log10() as f32)
                .collect();
        } else {
            r.active_rms_db = -100.0;
            r.bands_db = vec![-100.0; 6];
        }
        if !self.blocks_db.is_empty() {
            self.blocks_db.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let pick = |p: f32, v: &Vec<f32>| v[((v.len() - 1) as f32 * p) as usize];
            r.noise_floor_db = pick(0.08, &self.blocks_db).max(-120.0);
            r.loud_db = pick(0.9, &self.blocks_db);
        }
        if self.notes.len() > 20 {
            self.notes.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let n = self.notes.len();
            r.note_low = Some(self.notes[n / 20].round());
            r.note_median = Some(self.notes[n / 2].round());
            r.note_high = Some(self.notes[n - 1 - n / 20].round());
            let (root, minor, conf) = estimate_key(&self.pc_hist);
            r.key_root = Some(root);
            r.key_minor = Some(minor);
            r.key_confidence = conf;
            r.key = Some(format!("{} {}", NOTE_NAMES[root], if minor { "minor" } else { "major" }));
        }
        r
    }
}

pub const NOTE_NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

pub fn note_name(midi: f32) -> String {
    let m = midi.round() as i32;
    format!("{}{}", NOTE_NAMES[((m % 12) + 12) as usize % 12], m / 12 - 1)
}

/// Krumhansl-Kessler key profiles, correlated against the pitch class histogram.
pub fn estimate_key(hist: &[f32; 12]) -> (usize, bool, f32) {
    const MAJOR: [f32; 12] = [6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88];
    const MINOR: [f32; 12] = [6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17];
    fn corr(a: &[f32; 12], b: &[f32; 12], rot: usize) -> f32 {
        let ma = a.iter().sum::<f32>() / 12.0;
        let mb = b.iter().sum::<f32>() / 12.0;
        let mut num = 0.0;
        let mut da = 0.0;
        let mut db = 0.0;
        for i in 0..12 {
            let x = a[(i + rot) % 12] - ma;
            let y = b[i] - mb;
            num += x * y;
            da += x * x;
            db += y * y;
        }
        num / (da * db).sqrt().max(1e-9)
    }
    let mut scores = Vec::with_capacity(24);
    for root in 0..12 {
        scores.push((corr(hist, &MAJOR, root), root, false));
        scores.push((corr(hist, &MINOR, root), root, true));
    }
    scores.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let best = scores[0];
    let second = scores[1];
    // confidence from correlation strength and the margin to the runner-up
    let conf = ((best.0 - 0.3) * 1.2 + (best.0 - second.0) * 3.0).clamp(0.0, 1.0);
    (best.1, best.2, conf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_estimate_a_minor() {
        // A natural minor scale weighted like a melody (tonic/fifth heavier)
        let mut h = [0.0f32; 12];
        let notes = [(9, 5.0), (11, 2.0), (0, 3.5), (2, 2.5), (4, 4.0), (5, 2.0), (7, 2.5)];
        for (pc, w) in notes {
            h[pc] = w;
        }
        let (root, minor, _) = estimate_key(&h);
        assert_eq!((root, minor), (9, true));
    }

    #[test]
    fn analyzer_measures_level() {
        let sr = 48000.0;
        let mut a = Analyzer::new(sr);
        a.max_seconds = 2.0;
        a.start(0.0);
        for i in 0..(sr as usize * 3) {
            let x = 0.1 * (std::f32::consts::TAU * 220.0 * i as f32 / sr).sin();
            a.push(x);
        }
        a.stop();
        let r = a.finished.clone().expect("analysis did not finish");
        // sine RMS = amp / sqrt(2) -> -23 dBFS
        assert!((r.active_rms_db + 23.0).abs() < 0.5, "{}", r.active_rms_db);
        assert!((r.note_median.unwrap() - 57.0).abs() < 0.5);
    }
}

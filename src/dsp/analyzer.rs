//! Input analysis: levels, noise floor, spectral balance, vocal range and key estimate.
//! Runs on the audio thread only while the user has started an analysis.
//!
//! Real-time safety: `push`, `stop_summary` and [`estimate_scale`] only use memory that `new()`
//! allocated (fixed arrays, and a block history that is filled up to the capacity it got in
//! `new()`, never beyond), and they never sort the history: the range percentiles come from a
//! note histogram, the level percentiles from `select_nth_unstable`. Their output
//! ([`VocalSummary`], [`AnalysisSummary`]) is plain data. The serialisable [`AnalysisResult`]
//! holds Vecs and Strings, so building it ([`AnalysisSummary::to_result`]) allocates and belongs
//! on the GUI thread. `stop()` still builds it right away because `VoxDsp::analysis_stop` and the
//! plugin hand an `AnalysisResult` to the GUI; switching that hand-over to `AnalysisSummary`
//! makes the end of an analysis allocation-free.

use super::biquad::{Biquad, Coeffs};
use super::mix::{BeatResult, BeatSummary, FitResult, FitSummary};
use super::pitch::{freq_to_midi, PitchDetector};
use super::util::gain_to_db;
use crate::model::Scale;
use serde::{Deserialize, Serialize};

pub const BAND_NAMES: [&str; 6] = [
    "60-200 Hz (body/boom)",
    "200-500 Hz (mud)",
    "500-2k Hz (nasal/honk)",
    "2-5 kHz (presence/harshness)",
    "5-10 kHz (sibilance)",
    "10-16 kHz (air)",
];
pub(crate) const BAND_CENTERS: [(f32, f32); 6] = [
    (110.0, 0.8),
    (316.0, 1.1),
    (1000.0, 0.7),
    (3160.0, 1.1),
    (7070.0, 1.4),
    (12650.0, 1.6),
];

/// Blocks below this level are digital silence (transport stopped, muted or cut gaps).
const SILENCE_DB: f32 = -100.0;
/// What the level statistics report for digital silence.
const FLOOR_DB: f32 = -120.0;
/// Largest sample magnitude VoxChain accepts (+120 dBFS): keeps every sum finite.
pub(super) const MAX_SAMPLE: f32 = 1.0e6;

/// A sample as the chain and the analysers use it: NaN, inf and absurd values (a broken host or plugin) count
/// as silence instead of dominating or poisoning the statistics.
#[inline]
pub(super) fn clean(x: f32) -> f32 {
    if x.abs() <= MAX_SAMPLE {
        x
    } else {
        0.0
    }
}

/// `x` if it is a finite number, else `fallback`.
#[inline]
pub(super) fn finite(x: f32, fallback: f32) -> f32 {
    if x.is_finite() {
        x
    } else {
        fallback
    }
}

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
    /// scale of the vocal key estimate (Tune scale names: "major", "minor", "harmonic_minor");
    /// `key` names root and mode
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_scale: Option<Scale>,
    /// scale of the beat key estimate (as `key_scale`); `beat.key` names root and mode
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beat_scale: Option<Scale>,
    /// tuning of the beat relative to A = 440 Hz in cents (-50..+50): pitched or slowed loops
    /// often sit 20-40 cents off the grid that a hard tune snaps to
    #[serde(default)]
    pub beat_tuning_cents: f32,
    /// mic profile the vocal ran through while analysing
    #[serde(default)]
    pub mic: crate::mic::MicCurve,
}

/// A key estimate: root (0 = C), mode, the 7-note set for Tune and a 0..1 confidence.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KeyEstimate {
    pub root: usize,
    pub minor: bool,
    /// `Major`, `Minor` or `HarmonicMinor`
    pub scale: Scale,
    pub confidence: f32,
}

impl KeyEstimate {
    /// "A minor" / "C major", the format of the `key` fields (allocates).
    pub fn name(&self) -> String {
        format!("{} {}", NOTE_NAMES[self.root % 12], if self.minor { "minor" } else { "major" })
    }
}

/// The vocal statistics of one analysis as plain data (no heap), see [`Analyzer::stop_summary`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VocalSummary {
    pub active_seconds: f32,
    pub active_rms_db: f32,
    pub loud_db: f32,
    pub peak_db: f32,
    pub noise_floor_db: f32,
    pub bands_db: [f32; 6],
    pub note_low: Option<f32>,
    pub note_median: Option<f32>,
    pub note_high: Option<f32>,
    pub key: Option<KeyEstimate>,
    pub input_gain_db: f32,
    pub vocal_present: bool,
}

impl VocalSummary {
    /// The vocal part of an [`AnalysisResult`] (allocates: GUI thread).
    pub fn to_result(&self) -> AnalysisResult {
        AnalysisResult {
            active_seconds: self.active_seconds,
            active_rms_db: self.active_rms_db,
            loud_db: self.loud_db,
            peak_db: self.peak_db,
            noise_floor_db: self.noise_floor_db,
            bands_db: self.bands_db.to_vec(),
            note_low: self.note_low,
            note_median: self.note_median,
            note_high: self.note_high,
            key: self.key.map(|k| k.name()),
            key_root: self.key.map(|k| k.root),
            key_minor: self.key.map(|k| k.minor),
            key_confidence: self.key.map_or(0.0, |k| k.confidence),
            input_gain_db: self.input_gain_db,
            vocal_present: self.vocal_present,
            key_scale: self.key.map(|k| k.scale),
            ..Default::default()
        }
    }
}

/// Everything one analysis measured, as plain data (`Copy`, no heap): what the audio thread can
/// hand over without allocating. Build it with `MixAnalyzer::summary(analyzer.stop_summary()?)`
/// and turn it into the serialisable result with [`AnalysisSummary::to_result`] on the GUI
/// thread (same values and JSON as the `stop()` / `beat_result()` / `fit_result()` path).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AnalysisSummary {
    pub vocal: VocalSummary,
    pub beat: Option<BeatSummary>,
    pub fit: Option<FitSummary>,
    pub sidechain_corr: f32,
}

impl AnalysisResult {
    /// The beat also runs through the vocal track, so the vocal numbers describe the mix. A high
    /// correlation without a beat only means that the sidechain mirrors the vocal.
    pub fn beat_in_vocal(&self) -> bool {
        self.beat.is_some() && self.sidechain_corr > 0.5
    }
}

impl AnalysisSummary {
    /// The serialisable result (allocates: call it on the GUI thread).
    pub fn to_result(&self) -> AnalysisResult {
        let mut r = self.vocal.to_result();
        self.fill_mix(&mut r);
        r
    }

    /// Writes the beat / vocal-vs-beat part into `r` (allocates).
    pub(super) fn fill_mix(&self, r: &mut AnalysisResult) {
        r.beat = self.beat.map(|b| b.to_result());
        r.beat_scale = self.beat.and_then(|b| b.key).map(|k| k.scale);
        r.beat_tuning_cents = self.beat.map_or(0.0, |b| b.tuning_cents);
        r.fit = self.fit.map(|f| f.to_result());
        r.sidechain_corr = finite(self.sidechain_corr, 0.0);
    }
}

pub struct Analyzer {
    sr: f32,
    pub active: bool,
    block_len: usize,
    block_pos: usize,
    block_sq: f64,
    block_band_sq: [f64; 6],
    /// levels (dB) of the blocks that were not digital silence; capacity fixed in `new()`
    blocks_db: Vec<f32>,
    /// digital-silence blocks between signal (cut or gated gaps); silence before the first and
    /// after the last signal (transport stopped) is not counted
    gap_blocks: usize,
    silent_run: usize,
    seen_signal: bool,
    total_sq: f64,
    total_n: u64,
    band_sq: [f64; 6],
    peak: f32,
    bands: Vec<Biquad>,
    det: PitchDetector,
    pc_hist: [f32; 12],
    /// detected notes per (rounded) MIDI number: the range percentiles without sorting
    note_hist: [u32; 128],
    note_count: u32,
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
            gap_blocks: 0,
            silent_run: 0,
            seen_signal: false,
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
            note_hist: [0; 128],
            note_count: 0,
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
        self.gap_blocks = 0;
        self.silent_run = 0;
        self.seen_signal = false;
        self.total_sq = 0.0;
        self.total_n = 0;
        self.band_sq = [0.0; 6];
        self.peak = 0.0;
        self.pc_hist = [0.0; 12];
        self.note_hist = [0; 128];
        self.note_count = 0;
        self.elapsed = 0;
        self.finished = None;
        self.input_gain_db = input_gain_db;
        self.bands.iter_mut().for_each(|b| b.reset());
        self.det.reset();
    }

    /// Stops and computes the result (stored in `finished`). Building the `AnalysisResult`
    /// allocates (a Vec and a String); [`Self::stop_summary`] is the allocation-free variant.
    pub fn stop(&mut self) {
        if let Some(s) = self.stop_summary() {
            self.finished = Some(s.to_result());
        }
    }

    /// Stops and returns the vocal statistics without allocating (`None` if no analysis ran).
    /// `finished` is left untouched.
    pub fn stop_summary(&mut self) -> Option<VocalSummary> {
        if !self.active {
            return None;
        }
        self.active = false;
        Some(self.summary())
    }

    #[inline]
    pub fn push(&mut self, x: f32) {
        if !self.active {
            return;
        }
        let x = clean(x);
        self.peak = self.peak.max(x.abs());
        self.block_sq += (x as f64) * (x as f64);
        for (i, b) in self.bands.iter_mut().enumerate() {
            let y = b.process(x) as f64;
            self.block_band_sq[i] += y * y;
        }
        if let Some(e) = self.det.push(x) {
            if e.freq > 0.0 && e.clarity > 0.85 && e.rms > 0.003 && e.rms.is_finite() {
                let m = freq_to_midi(e.freq).round();
                if m.is_finite() {
                    self.pc_hist[(m as i32).rem_euclid(12) as usize] += e.rms;
                    self.note_hist[m.clamp(0.0, 127.0) as usize] += 1;
                    self.note_count += 1;
                }
            }
        }
        self.block_pos += 1;
        if self.block_pos >= self.block_len {
            let rms = (self.block_sq / self.block_len as f64).sqrt() as f32;
            let db = gain_to_db(rms);
            if db > SILENCE_DB {
                // within the capacity from new(): never reallocates
                if self.blocks_db.len() < self.blocks_db.capacity() {
                    if self.seen_signal {
                        self.gap_blocks += self.silent_run;
                    }
                    self.blocks_db.push(db);
                }
                self.seen_signal = true;
                self.silent_run = 0;
            } else {
                self.silent_run += 1;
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

    /// Percentile `p` of the block levels of the take. Digital silence before the first and
    /// after the last signal (transport stopped) does not count; silent gaps between phrases
    /// (cut or gated clips) count as [`FLOOR_DB`]. Reorders `blocks_db` in place.
    fn block_percentile(&mut self, p: f32) -> f32 {
        let n = self.blocks_db.len();
        if n == 0 {
            return FLOOR_DB;
        }
        let k = ((n + self.gap_blocks - 1) as f32 * p) as usize;
        if k < self.gap_blocks {
            FLOOR_DB
        } else {
            let k = (k - self.gap_blocks).min(n - 1);
            *self.blocks_db.select_nth_unstable_by(k, |a, b| a.total_cmp(b)).1
        }
    }

    /// The statistics so far (allocation-free, reorders the block history).
    fn summary(&mut self) -> VocalSummary {
        let mut s = VocalSummary {
            input_gain_db: finite(self.input_gain_db, 0.0),
            ..Default::default()
        };
        s.active_seconds = self.total_n as f32 / self.sr;
        s.vocal_present = s.active_seconds >= 2.0;
        s.peak_db = gain_to_db(self.peak);
        if self.total_n > 0 {
            s.active_rms_db = gain_to_db((self.total_sq / self.total_n as f64).sqrt() as f32);
            for (i, b) in s.bands_db.iter_mut().enumerate() {
                *b = 10.0 * ((self.band_sq[i] / self.total_sq.max(1e-20)).max(1e-12)).log10() as f32;
            }
        } else {
            s.active_rms_db = -100.0;
            s.bands_db = [-100.0; 6];
        }
        s.noise_floor_db = self.block_percentile(0.08).max(FLOOR_DB);
        s.loud_db = self.block_percentile(0.9);
        if self.note_count > 20 {
            let n = self.note_count;
            s.note_low = Some(nth_note(&self.note_hist, n / 20));
            s.note_median = Some(nth_note(&self.note_hist, n / 2));
            s.note_high = Some(nth_note(&self.note_hist, n - 1 - n / 20));
            s.key = estimate_scale(&self.pc_hist);
        }
        s
    }
}

/// The `k`-th smallest (0-based) of the notes counted in `hist`. Rounding is monotonic, so this
/// equals rounding the `k`-th smallest raw note of a sorted list.
fn nth_note(hist: &[u32; 128], k: u32) -> f32 {
    let mut seen = 0u32;
    for (note, &count) in hist.iter().enumerate() {
        seen += count;
        if seen > k {
            return note as f32;
        }
    }
    127.0
}

pub const NOTE_NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

pub fn note_name(midi: f32) -> String {
    let m = midi.round() as i32;
    format!("{}{}", NOTE_NAMES[((m % 12) + 12) as usize % 12], m / 12 - 1)
}

/// Krumhansl-Kessler key profiles.
const KK_MAJOR: [f32; 12] = [6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88];
const KK_MINOR: [f32; 12] = [6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17];
/// Steps of the major scale: the diatonic set (natural minor is the same set from step 9).
const DIATONIC: [usize; 7] = [0, 2, 4, 5, 7, 9, 11];
const HARMONIC_MINOR: [usize; 7] = [0, 2, 3, 5, 7, 8, 11];
/// Sets that hold at most this share of the total energy less than the best one still compete
/// for the name (a pentatonic line fits three diatonic sets equally well).
const SET_TIE: f32 = 0.02;

fn set_energy(h: &[f32; 12], root: usize, steps: &[usize; 7]) -> f32 {
    steps.iter().map(|s| h[(root + s) % 12]).sum()
}

/// Correlation of the histogram, read from `rot` on, with a key profile.
fn kk_corr(a: &[f32; 12], profile: &[f32; 12], rot: usize) -> f32 {
    let ma = a.iter().sum::<f32>() / 12.0;
    let mb = profile.iter().sum::<f32>() / 12.0;
    let mut num = 0.0;
    let mut da = 0.0;
    let mut db = 0.0;
    for i in 0..12 {
        let x = a[(i + rot) % 12] - ma;
        let y = profile[i] - mb;
        num += x * y;
        da += x * x;
        db += y * y;
    }
    num / (da * db).sqrt().max(1e-9)
}

/// Key and scale of a pitch-class histogram (index 0 = C); `None` without any energy.
///
/// For Tune only the pitch set matters, so the set is chosen first: the diatonic set that holds
/// the most energy. Krumhansl-Kessler profiles then only name root and mode, among the sets
/// that hold about as much. A minor key whose leading tone is clearly stronger than its minor
/// seventh (the major V chord of trap and drill) is harmonic minor.
///
/// `confidence` (0..1) says how well one 7-note set explains the histogram: the share of the
/// energy inside it, its lead over the best other set (diatonic or harmonic minor), and how many
/// of its notes sound at all (one chord or a pentatonic line fits several sets). Uncertainty
/// between relative major and minor does not lower it: both give Tune the same notes.
/// Allocation-free (runs on the audio thread at the end of an analysis).
pub fn estimate_scale(hist: &[f32; 12]) -> Option<KeyEstimate> {
    let mut h = [0f32; 12];
    for (o, &x) in h.iter_mut().zip(hist.iter()) {
        *o = if x.is_finite() && x > 0.0 { x } else { 0.0 };
    }
    let max = h.iter().fold(0f32, |a, &b| a.max(b));
    if !(max > 0.0) {
        return None;
    }
    h.iter_mut().for_each(|x| *x /= max);
    let total: f32 = h.iter().sum();

    let mut diatonic = [0f32; 12];
    for (t, e) in diatonic.iter_mut().enumerate() {
        *e = set_energy(&h, t, &DIATONIC);
    }
    let best = diatonic.iter().fold(0f32, |a, &b| a.max(b));
    let mut pick = (f32::NEG_INFINITY, 0usize, false);
    for (t, &e) in diatonic.iter().enumerate() {
        if e < best - SET_TIE * total {
            continue;
        }
        for (root, minor) in [(t, false), ((t + 9) % 12, true)] {
            let c = kk_corr(&h, if minor { &KK_MINOR } else { &KK_MAJOR }, root);
            if c > pick.0 {
                pick = (c, root, minor);
            }
        }
    }
    let (_, root, minor) = pick;
    let harmonic = minor && h[(root + 11) % 12] > 1.25 * h[(root + 10) % 12] + 0.01 * total;
    let (scale, set_root, steps) = if harmonic {
        (Scale::HarmonicMinor, root, &HARMONIC_MINOR)
    } else if minor {
        (Scale::Minor, (root + 3) % 12, &DIATONIC)
    } else {
        (Scale::Major, root, &DIATONIC)
    };
    let inside = set_energy(&h, set_root, steps);
    let mut other = 0f32;
    for t in 0..12 {
        if harmonic || t != set_root {
            other = other.max(diatonic[t]);
        }
        if !harmonic || t != set_root {
            other = other.max(set_energy(&h, t, &HARMONIC_MINOR));
        }
    }
    let sounding = steps.iter().filter(|&&s| h[(set_root + s) % 12] >= 0.04 * inside).count();
    let tonal = ((inside / total - 0.6) / 0.3).clamp(0.0, 1.0);
    let lead = ((inside - other) / total / 0.04).clamp(0.0, 1.0);
    let cover = ((sounding as f32 - 2.0) / 3.0).clamp(0.0, 1.0);
    Some(KeyEstimate {
        root,
        minor,
        scale,
        confidence: finite(tonal * (0.45 + 0.55 * lead) * cover, 0.0),
    })
}

/// Root, minor and confidence of [`estimate_scale`] ((0, false, 0.0) without any energy).
pub fn estimate_key(hist: &[f32; 12]) -> (usize, bool, f32) {
    estimate_scale(hist).map_or((0, false, 0.0), |k| (k.root, k.minor, k.confidence))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    fn hist(notes: &[(usize, f32)]) -> [f32; 12] {
        let mut h = [0.0f32; 12];
        for &(pc, w) in notes {
            h[pc] = w;
        }
        h
    }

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
    fn scale_estimate_finds_set_root_and_mode() {
        let natural = hist(&[(9, 5.0), (11, 2.0), (0, 3.5), (2, 2.5), (4, 4.0), (5, 2.0), (7, 2.5)]);
        // the same with a leading tone (G#) instead of the minor seventh
        let harmonic = hist(&[(9, 5.0), (11, 2.0), (0, 3.5), (2, 2.5), (4, 4.0), (5, 2.0), (7, 0.3), (8, 2.5)]);
        let major = hist(&[(0, 5.0), (2, 2.0), (4, 3.5), (5, 2.5), (7, 4.0), (9, 2.5), (11, 2.0)]);
        let cases = [
            (natural, (9, true, Scale::Minor)),
            (harmonic, (9, true, Scale::HarmonicMinor)),
            (major, (0, false, Scale::Major)),
        ];
        for (h, want) in cases {
            let k = estimate_scale(&h).unwrap();
            assert_eq!((k.root, k.minor, k.scale), want, "{k:?}");
            assert!(k.confidence > 0.8, "{k:?}");
        }
        // material that several sets explain equally well keeps the confidence low
        assert!(estimate_scale(&[1.0; 12]).unwrap().confidence < 0.1);
        let triad = hist(&[(9, 3.0), (0, 2.0), (4, 2.5)]);
        assert!(estimate_scale(&triad).unwrap().confidence < 0.3);
        let pentatonic = hist(&[(9, 5.0), (0, 3.5), (2, 2.5), (4, 4.0), (7, 3.0)]);
        let p = estimate_scale(&pentatonic).unwrap();
        assert!((0.3..0.5).contains(&p.confidence), "{p:?}");
        // nothing to go on / broken values
        assert_eq!(estimate_scale(&[0.0; 12]), None);
        assert_eq!(estimate_key(&[0.0; 12]), (0, false, 0.0));
        let mut broken = natural;
        broken[3] = f32::NAN;
        broken[6] = f32::INFINITY;
        assert_eq!(estimate_scale(&broken).map(|k| (k.root, k.minor)), Some((9, true)));
    }

    #[test]
    fn note_histogram_percentiles_match_sorting() {
        let mut rng = 7u32;
        for len in [21usize, 100, 1000, 5000] {
            let mut notes = Vec::new();
            let mut h = [0u32; 128];
            for _ in 0..len {
                rng ^= rng << 13;
                rng ^= rng >> 17;
                rng ^= rng << 5;
                let m = 40.0 + 40.0 * (rng as f32 / u32::MAX as f32);
                notes.push(m);
                h[m.round() as usize] += 1;
            }
            notes.sort_by(|a, b| a.total_cmp(b));
            let n = len as u32;
            for k in [n / 20, n / 2, n - 1 - n / 20] {
                assert_eq!(nth_note(&h, k), notes[k as usize].round(), "len {len}, k {k}");
            }
        }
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

    /// 2 s before play, 6 s of phrases (0.6 s sung, 0.4 s gap), 2 s after stop.
    fn take_with_gaps(sr: f32, gap_noise: bool) -> AnalysisResult {
        let mut a = Analyzer::new(sr);
        a.start(0.0);
        let mut rng = 1u32;
        for i in 0..(sr as usize * 10) {
            let t = i as f32 / sr;
            let x = if !(2.0..8.0).contains(&t) {
                0.0
            } else if (t - 2.0) % 1.0 < 0.6 {
                0.1 * (TAU * 220.0 * t).sin()
            } else if gap_noise {
                // room noise at -60 dBFS RMS (uniform: RMS = amplitude / sqrt 3)
                rng ^= rng << 13;
                rng ^= rng >> 17;
                rng ^= rng << 5;
                (rng as f32 / u32::MAX as f32 * 2.0 - 1.0) * 0.001 * 3f32.sqrt()
            } else {
                0.0
            };
            a.push(x);
        }
        a.stop();
        a.finished.clone().expect("analysis did not finish")
    }

    #[test]
    fn noise_floor_ignores_digital_silence_around_the_take() {
        let sr = 48000.0;
        let r = take_with_gaps(sr, true);
        assert!((r.noise_floor_db + 60.0).abs() < 3.0, "noise floor {}", r.noise_floor_db);
        // sung blocks: 0.1 sine = -23 dBFS
        assert!((r.loud_db + 23.0).abs() < 1.0, "loud {}", r.loud_db);
        // gaps that are digital silence (cut clips) are the floor between phrases
        let r = take_with_gaps(sr, false);
        assert!(r.noise_floor_db <= -100.0, "noise floor {}", r.noise_floor_db);
        // nothing but silence: no absurd levels
        let mut a = Analyzer::new(sr);
        a.start(0.0);
        (0..48000).for_each(|_| a.push(0.0));
        a.stop();
        let r = a.finished.clone().unwrap();
        assert_eq!((r.noise_floor_db, r.loud_db, r.vocal_present), (FLOOR_DB, FLOOR_DB, false));
    }

    #[test]
    fn analysis_cycle_stays_in_preallocated_memory() {
        // The audio-side path must not allocate: buffers keep their address and capacity over
        // whole analysis cycles, and the summary converts to exactly what stop() stores.
        let sr = 44100.0;
        let mut a = Analyzer::new(sr);
        let mut b = Analyzer::new(sr);
        let mem = (a.blocks_db.as_ptr(), a.blocks_db.capacity());
        for round in 0..2 {
            a.start(-3.0);
            b.start(-3.0);
            for i in 0..(sr as usize * 4) {
                let t = i as f32 / sr;
                let f = if t % 2.0 < 1.0 { 196.0 } else { 261.6 };
                let x = 0.2 * (TAU * f * t).sin() * if t % 1.0 < 0.7 { 1.0 } else { 0.0 };
                a.push(x);
                b.push(x);
            }
            let s = a.stop_summary().expect("not running");
            assert!(a.stop_summary().is_none() && a.finished.is_none());
            assert_eq!((a.blocks_db.as_ptr(), a.blocks_db.capacity()), mem, "round {round}");
            b.stop();
            let old = b.finished.clone().expect("no result");
            assert!(old.vocal_present && old.key.is_some(), "{old:?}");
            assert_eq!(s.to_result(), old);
            let json = serde_json::to_string(&s.to_result()).unwrap();
            assert_eq!(json, serde_json::to_string(&old).unwrap());
        }
    }

    #[test]
    fn old_saved_results_still_load() {
        // an analysis as saved by 1.3 (no scale / tuning fields)
        let old = r#"{"active_seconds":24.0,"active_rms_db":-21.3,"loud_db":-15.2,"peak_db":-5.8,
            "noise_floor_db":-61.0,"bands_db":[-6.0,-5.5,-7.0,-14.0,-22.0,-31.0],"note_low":50.0,
            "note_median":57.0,"note_high":64.0,"key":"A minor","key_root":9,"key_minor":true,
            "key_confidence":0.55,"input_gain_db":0.0}"#;
        let r: AnalysisResult = serde_json::from_str(old).unwrap();
        assert_eq!(r.key.as_deref(), Some("A minor"));
        assert_eq!((r.key_scale, r.beat_scale, r.beat_tuning_cents), (None, None, 0.0));
        // without the new data the JSON only gains the tuning number
        let json = serde_json::to_string(&r).unwrap();
        assert!(!json.contains("scale") && json.contains("\"key\":\"A minor\""), "{json}");
        let mut n = r.clone();
        n.key_scale = Some(Scale::HarmonicMinor);
        n.beat_scale = Some(Scale::Minor);
        n.beat_tuning_cents = -28.0;
        let json = serde_json::to_string(&n).unwrap();
        assert!(json.contains("\"key_scale\":\"harmonic_minor\""), "{json}");
        assert_eq!(serde_json::from_str::<AnalysisResult>(&json).unwrap(), n);
    }

    #[test]
    fn broken_samples_do_not_poison_the_result() {
        let sr = 44100.0;
        let mut a = Analyzer::new(sr);
        a.start(f32::NAN);
        for i in 0..(sr as usize * 3) {
            let x = match i % 1000 {
                0 => f32::NAN,
                1 => f32::INFINITY,
                2 => -1e30,
                _ => 0.1 * (TAU * 220.0 * i as f32 / sr).sin(),
            };
            a.push(x);
        }
        a.stop();
        let r = a.finished.clone().unwrap();
        let nums = [r.active_seconds, r.active_rms_db, r.loud_db, r.peak_db, r.noise_floor_db, r.key_confidence];
        assert!(nums.iter().chain(r.bands_db.iter()).all(|x| x.is_finite()), "{r:?}");
        assert_eq!(r.input_gain_db, 0.0);
        let back: AnalysisResult = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
        assert_eq!(back, r);
    }
}

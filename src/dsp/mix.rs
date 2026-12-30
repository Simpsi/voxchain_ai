//! Beat analysis via the sidechain input: level, spectral balance, key and tuning (chroma), and
//! how the processed vocal sits against the beat band by band (masking).
//!
//! Real-time safety: `start`, `push`, `stop` and the `*_summary` methods run on the audio thread
//! and only touch memory allocated in `new()` (FFT plans, rings and scratch buffers sized for
//! the sample rate, fixed arrays for peaks and histograms). The `*_result` / `to_result` methods
//! build the serialisable Vec/String structs and allocate (see [`AnalysisSummary`]).

use super::analyzer::{clean, estimate_scale, finite, AnalysisResult, AnalysisSummary, KeyEstimate, VocalSummary};
use super::util::gain_to_db;
use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Octave bands used for the vocal-vs-beat comparison.
pub const FIT_BANDS: [(f32, &str); 9] = [
    (45.0, "30-60 Hz Sub/808"),
    (90.0, "60-120 Hz Bass"),
    (175.0, "120-250 Hz Body"),
    (350.0, "250-500 Hz Mud"),
    (700.0, "500 Hz-1 kHz Mitten"),
    (1400.0, "1-2 kHz obere Mitten"),
    (2800.0, "2-4 kHz Präsenz"),
    (5600.0, "4-8 kHz Biss/Zischen"),
    (11000.0, "8-16 kHz Air"),
];

/// Edges of [`FIT_BANDS`] (Hz): band `i` covers `BAND_EDGES[i]..BAND_EDGES[i + 1]`.
const BAND_EDGES: [f32; 10] = [30.0, 60.0, 120.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0];
/// Band frames: about 85 ms (a power of two), one every half frame.
const BAND_FRAME_S: f32 = 0.085;
/// Chroma frames: about 3 Hz frequency resolution at every sample rate.
const CHROMA_BIN_HZ: f32 = 3.0;
/// Pitch classes come from peaks in this range; lower peaks only serve as fundamentals.
const CHROMA_LO_HZ: f32 = 100.0;
const CHROMA_HI_HZ: f32 = 2500.0;
const PEAK_LO_HZ: f32 = 30.0;
const MAX_PEAKS: usize = 128;
/// Fine pitch-class histogram: 10-cent bins, folded to 12 classes around the beat's tuning.
const FINE_PER_SEMI: usize = 10;
const FINE_BINS: usize = 12 * FINE_PER_SEMI;
/// A peak this close (cents) to a non-octave harmonic of a stronger, lower peak is a partial.
const HARMONIC_TOL_CENTS: f32 = 12.0;
/// Activity thresholds (dBFS): beat and processed vocal per frame, vocal input per hop.
const BEAT_DB: f64 = -55.0;
const VOCAL_OUT_DB: f64 = -45.0;
const VOCAL_IN_DB: f64 = -45.0;
/// The processed vocal lags the input by the plugin latency (Tune ~46 ms, hosted plugins
/// more): a frame can belong to the vocal while the input was active within this many hops.
const VIN_HOLD_HOPS: u32 = 3;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct BeatResult {
    pub active_seconds: f32,
    pub rms_db: f32,
    pub peak_db: f32,
    pub crest_db: f32,
    /// band energy relative to the beat's total energy (dB), see [`FIT_BANDS`]
    pub bands_db: Vec<f32>,
    pub key: Option<String>,
    pub key_root: Option<usize>,
    pub key_minor: Option<bool>,
    pub key_confidence: f32,
    /// spectral centroid (brightness) in Hz
    pub centroid_hz: f32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct FitResult {
    /// seconds in which vocal and beat played together
    pub seconds: f32,
    /// processed vocal (plugin output) RMS during those moments (dBFS)
    pub vocal_rms_db: f32,
    /// beat RMS during the same moments (dBFS)
    pub beat_rms_db: f32,
    /// absolute band levels (dB) of processed vocal and beat, see [`FIT_BANDS`]
    pub vocal_bands_db: Vec<f32>,
    pub beat_bands_db: Vec<f32>,
    /// output gain that was active while measuring
    pub output_gain_db: f32,
}

impl FitResult {
    /// Vocal minus beat in the intelligibility region (1-4 kHz), in dB (0 without data).
    pub fn presence_margin_db(&self) -> f32 {
        if self.vocal_bands_db.len() < 7 || self.beat_bands_db.len() < 7 {
            return 0.0;
        }
        let pow = |db: f32| 10f32.powf(db / 10.0);
        let v = pow(self.vocal_bands_db[5]) + pow(self.vocal_bands_db[6]);
        let b = pow(self.beat_bands_db[5]) + pow(self.beat_bands_db[6]);
        finite(10.0 * (v / b.max(1e-20)).log10(), 0.0)
    }
}

/// The beat statistics as plain data (no heap), see [`MixAnalyzer::beat_summary`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BeatSummary {
    pub active_seconds: f32,
    pub rms_db: f32,
    pub peak_db: f32,
    pub crest_db: f32,
    pub bands_db: [f32; 9],
    pub key: Option<KeyEstimate>,
    /// tuning relative to A = 440 Hz in cents (-50..+50)
    pub tuning_cents: f32,
    pub centroid_hz: f32,
}

impl BeatSummary {
    /// The serialisable form (allocates: GUI thread).
    pub fn to_result(&self) -> BeatResult {
        BeatResult {
            active_seconds: self.active_seconds,
            rms_db: self.rms_db,
            peak_db: self.peak_db,
            crest_db: self.crest_db,
            bands_db: self.bands_db.to_vec(),
            key: self.key.map(|k| k.name()),
            key_root: self.key.map(|k| k.root),
            key_minor: self.key.map(|k| k.minor),
            key_confidence: self.key.map_or(0.0, |k| k.confidence),
            centroid_hz: self.centroid_hz,
        }
    }
}

/// The vocal-vs-beat statistics as plain data (no heap), see [`MixAnalyzer::fit_summary`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FitSummary {
    pub seconds: f32,
    pub vocal_rms_db: f32,
    pub beat_rms_db: f32,
    pub vocal_bands_db: [f32; 9],
    pub beat_bands_db: [f32; 9],
    pub output_gain_db: f32,
}

impl FitSummary {
    /// The serialisable form (allocates: GUI thread).
    pub fn to_result(&self) -> FitResult {
        FitResult {
            seconds: self.seconds,
            vocal_rms_db: self.vocal_rms_db,
            beat_rms_db: self.beat_rms_db,
            vocal_bands_db: self.vocal_bands_db.to_vec(),
            beat_bands_db: self.beat_bands_db.to_vec(),
            output_gain_db: self.output_gain_db,
        }
    }
}

fn hann(n: usize) -> Vec<f32> {
    (0..n)
        .map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / n as f32).cos())
        .collect()
}

pub struct MixAnalyzer {
    sr: f32,
    pub active: bool,
    // vocal-vs-beat bands: Hann frames of `band_n` samples every `band_hop` samples, band
    // energies summed from FFT bins (exact band edges, no filter leakage between bands)
    band_fft: Arc<dyn RealToComplex<f32>>,
    band_n: usize,
    band_hop: usize,
    band_win: Vec<f32>,
    /// 1 / (frame length * sum of the squared window): periodogram -> mean square
    band_norm: f64,
    /// first FFT bin of every band, plus the end of the last band
    band_bins: [usize; 10],
    vring: Vec<f32>,
    bring: Vec<f32>,
    band_pos: usize,
    band_filled: usize,
    band_count: usize,
    band_in: Vec<f32>,
    band_out: Vec<Complex<f32>>,
    band_scratch: Vec<Complex<f32>>,
    hop_vin: f64,
    /// band hops since the vocal input was last above [`VOCAL_IN_DB`]
    vin_quiet: u32,
    // beat totals (mean square * samples, i.e. energy)
    beat_sq: f64,
    beat_n: u64,
    beat_band: [f64; 9],
    beat_peak: f32,
    // fit totals
    fit_n: u64,
    fit_vout: f64,
    fit_beat: f64,
    fit_vband: [f64; 9],
    fit_bband: [f64; 9],
    // correlation vocal-in vs beat (detects an unconnected sidechain that mirrors the input)
    corr_vb: f64,
    corr_vv: f64,
    corr_bb: f64,
    // chroma and tuning
    fft: Arc<dyn RealToComplex<f32>>,
    n_fft: usize,
    ring: Vec<f32>,
    ring_pos: usize,
    hop: usize,
    hop_count: usize,
    hop_energy: f64,
    window: Vec<f32>,
    fft_in: Vec<f32>,
    fft_out: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
    mags: Vec<f32>,
    /// (frequency, magnitude) of the spectral peaks of the current frame
    peaks: [(f32, f32); MAX_PEAKS],
    chroma_fine: [f32; FINE_BINS],
    /// magnitude-weighted sum of e^(i 2 pi (midi - round(midi))) over all peaks
    tune_re: f64,
    tune_im: f64,
    tune_w: f64,
    centroid_num: f64,
    centroid_den: f64,
    output_gain_db: f32,
}

impl MixAnalyzer {
    pub fn new(sr: f32) -> Self {
        let mut planner = RealFftPlanner::<f32>::new();
        // chroma: ~3 Hz bins (16384 at 44.1/48 kHz ... 65536 at 176.4/192 kHz)
        let n_fft = ((sr / CHROMA_BIN_HZ).ceil() as usize).next_power_of_two().clamp(4096, 1 << 17);
        let fft = planner.plan_fft_forward(n_fft);
        let fft_out = fft.make_output_vec();
        let scratch = fft.make_scratch_vec();
        // bands: ~85-93 ms frames (4096 at 44.1/48 kHz)
        let band_n = ((sr * BAND_FRAME_S).ceil() as usize).next_power_of_two().clamp(1024, 1 << 15);
        let band_fft = planner.plan_fft_forward(band_n);
        let band_out = band_fft.make_output_vec();
        let band_scratch = band_fft.make_scratch_vec();
        let band_win = hann(band_n);
        let win_sq: f64 = band_win.iter().map(|&w| w as f64 * w as f64).sum();
        let bin_hz = sr / band_n as f32;
        let mut band_bins = [0usize; 10];
        for (b, e) in band_bins.iter_mut().zip(BAND_EDGES.iter()) {
            *b = ((e / bin_hz).ceil() as usize).clamp(1, band_n / 2 + 1);
        }
        Self {
            sr,
            active: false,
            band_fft,
            band_n,
            band_hop: band_n / 2,
            band_win,
            band_norm: 1.0 / (band_n as f64 * win_sq.max(1e-9)),
            band_bins,
            vring: vec![0.0; band_n],
            bring: vec![0.0; band_n],
            band_pos: 0,
            band_filled: 0,
            band_count: 0,
            band_in: vec![0.0; band_n],
            band_out,
            band_scratch,
            hop_vin: 0.0,
            vin_quiet: u32::MAX,
            beat_sq: 0.0,
            beat_n: 0,
            beat_band: [0.0; 9],
            beat_peak: 0.0,
            fit_n: 0,
            fit_vout: 0.0,
            fit_beat: 0.0,
            fit_vband: [0.0; 9],
            fit_bband: [0.0; 9],
            corr_vb: 0.0,
            corr_vv: 0.0,
            corr_bb: 0.0,
            fft,
            n_fft,
            ring: vec![0.0; n_fft],
            ring_pos: 0,
            hop: n_fft / 2,
            hop_count: 0,
            hop_energy: 0.0,
            window: hann(n_fft),
            fft_in: vec![0.0; n_fft],
            fft_out,
            scratch,
            mags: vec![0.0; n_fft / 2 + 1],
            peaks: [(0.0, 0.0); MAX_PEAKS],
            chroma_fine: [0.0; FINE_BINS],
            tune_re: 0.0,
            tune_im: 0.0,
            tune_w: 0.0,
            centroid_num: 0.0,
            centroid_den: 0.0,
            output_gain_db: 0.0,
        }
    }

    pub fn start(&mut self, output_gain_db: f32) {
        self.active = true;
        self.vring.iter_mut().for_each(|x| *x = 0.0);
        self.bring.iter_mut().for_each(|x| *x = 0.0);
        self.band_pos = 0;
        self.band_filled = 0;
        self.band_count = 0;
        self.hop_vin = 0.0;
        self.vin_quiet = u32::MAX;
        self.beat_sq = 0.0;
        self.beat_n = 0;
        self.beat_band = [0.0; 9];
        self.beat_peak = 0.0;
        self.fit_n = 0;
        self.fit_vout = 0.0;
        self.fit_beat = 0.0;
        self.fit_vband = [0.0; 9];
        self.fit_bband = [0.0; 9];
        self.corr_vb = 0.0;
        self.corr_vv = 0.0;
        self.corr_bb = 0.0;
        self.ring.iter_mut().for_each(|x| *x = 0.0);
        self.ring_pos = 0;
        self.hop_count = 0;
        self.hop_energy = 0.0;
        self.chroma_fine = [0.0; FINE_BINS];
        self.tune_re = 0.0;
        self.tune_im = 0.0;
        self.tune_w = 0.0;
        self.centroid_num = 0.0;
        self.centroid_den = 0.0;
        self.output_gain_db = output_gain_db;
    }

    pub fn stop(&mut self) {
        self.active = false;
    }

    /// The sidechain carries the vocal itself: FL does that while no beat is routed to it.
    fn mirrored(&self) -> bool {
        self.input_correlation() > 0.998
    }

    /// Correlation of the vocal input with the sidechain over the whole analysis (0 = independent).
    pub fn input_correlation(&self) -> f32 {
        finite((self.corr_vb / (self.corr_vv * self.corr_bb).sqrt().max(1e-20)) as f32, 0.0)
    }

    pub fn beat_seconds(&self) -> f32 {
        self.beat_n as f32 / self.sr
    }

    /// `vin` = vocal at the plugin input (after input gain), `vout` = processed vocal (mono),
    /// `beat` = sidechain (mono). Non-finite samples count as silence.
    #[inline]
    pub fn push(&mut self, vin: f32, vout: f32, beat: f32) {
        self.correlate(vin, beat);
        self.push_frame(vin, vout, beat);
    }

    /// Compares the vocal track with the sidechain. `raw` is the input before the mic profile:
    /// its EQ would hide that both are the same signal.
    #[inline]
    pub fn correlate(&mut self, raw: f32, beat: f32) {
        if !self.active {
            return;
        }
        let (v, b) = (clean(raw) as f64, clean(beat) as f64);
        self.corr_vb += v * b;
        self.corr_vv += v * v;
        self.corr_bb += b * b;
    }

    /// `push` without the comparison.
    pub fn push_frame(&mut self, vin: f32, vout: f32, beat: f32) {
        if !self.active {
            return;
        }
        let (vin, vout, beat) = (clean(vin), clean(vout), clean(beat));
        let (vi, b) = (vin as f64, beat as f64);
        self.beat_peak = self.beat_peak.max(beat.abs());

        // band frames: processed vocal and beat
        self.vring[self.band_pos] = vout;
        self.bring[self.band_pos] = beat;
        self.band_pos = (self.band_pos + 1) & (self.band_n - 1);
        self.band_filled = (self.band_filled + 1).min(self.band_n);
        self.hop_vin += vi * vi;
        self.band_count += 1;
        if self.band_count >= self.band_hop {
            self.band_frame();
            self.band_count = 0;
        }

        // chroma frames: beat
        self.ring[self.ring_pos] = beat;
        self.ring_pos = (self.ring_pos + 1) & (self.n_fft - 1);
        self.hop_energy += b * b;
        self.hop_count += 1;
        if self.hop_count >= self.hop {
            let rms = (self.hop_energy / self.hop as f64).sqrt();
            if rms > 0.003 {
                self.chroma_frame();
            }
            self.hop_count = 0;
            self.hop_energy = 0.0;
        }
    }

    /// One band frame: activity gates, then band energies of the processed vocal and the beat.
    fn band_frame(&mut self) {
        let hop = self.band_hop as f64;
        let vin_db = 10.0 * (self.hop_vin / hop).max(1e-30).log10();
        self.hop_vin = 0.0;
        self.vin_quiet = if vin_db > VOCAL_IN_DB { 0 } else { self.vin_quiet.saturating_add(1) };
        if self.band_filled < self.band_n {
            return;
        }
        let mut vb = [0f64; 9];
        let mut bb = [0f64; 9];
        let v_ms = self.band_spectrum(false, &mut vb);
        let b_ms = self.band_spectrum(true, &mut bb);
        let db = |ms: f64| 10.0 * ms.max(1e-30).log10();
        let beat_active = db(b_ms) > BEAT_DB;
        // The processed vocal decides whether the singer is heard: it lags the input by the
        // plugin latency, so gating on the input counted silent onsets and dropped the ends of
        // phrases. The input only vetoes frames that hold nothing but echoes and reverb tails.
        let vocal_active = db(v_ms) > VOCAL_OUT_DB && self.vin_quiet <= VIN_HOLD_HOPS;
        if beat_active {
            self.beat_sq += b_ms * hop;
            self.beat_n += self.band_hop as u64;
            for (t, e) in self.beat_band.iter_mut().zip(bb.iter()) {
                *t += e * hop;
            }
        }
        if beat_active && vocal_active {
            self.fit_n += self.band_hop as u64;
            self.fit_vout += v_ms * hop;
            self.fit_beat += b_ms * hop;
            for i in 0..9 {
                self.fit_vband[i] += vb[i] * hop;
                self.fit_bband[i] += bb[i] * hop;
            }
        }
    }

    /// Mean square of the newest frame of the beat or the processed vocal, total and per band.
    fn band_spectrum(&mut self, beat: bool, bands: &mut [f64; 9]) -> f64 {
        let mask = self.band_n - 1;
        let ring = if beat { &self.bring } else { &self.vring };
        for (i, (o, w)) in self.band_in.iter_mut().zip(self.band_win.iter()).enumerate() {
            *o = ring[(self.band_pos + i) & mask] * w;
        }
        if self
            .band_fft
            .process_with_scratch(&mut self.band_in, &mut self.band_out, &mut self.band_scratch)
            .is_err()
        {
            return 0.0;
        }
        // one-sided periodogram: every bin but DC and Nyquist stands for two
        let last = self.band_out.len() - 1;
        let pw = |k: usize, c: Complex<f32>| {
            let (re, im) = (c.re as f64, c.im as f64);
            (re * re + im * im) * if k == 0 || k == last { 1.0 } else { 2.0 }
        };
        let total: f64 = self.band_out.iter().enumerate().map(|(k, c)| pw(k, *c)).sum();
        for (b, e) in bands.iter_mut().enumerate() {
            let (lo, hi) = (self.band_bins[b], self.band_bins[b + 1]);
            *e = (lo..hi).map(|k| pw(k, self.band_out[k])).sum::<f64>() * self.band_norm;
        }
        total * self.band_norm
    }

    fn chroma_frame(&mut self) {
        let mask = self.n_fft - 1;
        for (i, (o, w)) in self.fft_in.iter_mut().zip(self.window.iter()).enumerate() {
            *o = self.ring[(self.ring_pos + i) & mask] * w;
        }
        if self
            .fft
            .process_with_scratch(&mut self.fft_in, &mut self.fft_out, &mut self.scratch)
            .is_err()
        {
            return;
        }
        let bin_hz = self.sr / self.n_fft as f32;
        let mut frame_max = 0.0f32;
        for (k, c) in self.fft_out.iter().enumerate() {
            let m = c.norm();
            self.mags[k] = m;
            frame_max = frame_max.max(m);
            let f = k as f32 * bin_hz;
            if f > 30.0 && f < 16_000.0 {
                self.centroid_num += (f * m) as f64;
                self.centroid_den += m as f64;
            }
        }
        if !(frame_max > 0.0 && frame_max.is_finite()) {
            return;
        }
        // spectral peaks, refined by a parabola through the log magnitudes
        let k_lo = ((PEAK_LO_HZ / bin_hz).ceil() as usize).max(1);
        let k_hi = ((CHROMA_HI_HZ / bin_hz).floor() as usize).min(self.mags.len() - 2);
        let thresh = frame_max * 0.01;
        let mut np = 0;
        for k in k_lo..=k_hi {
            let m = self.mags[k];
            if m > thresh && m > self.mags[k - 1] && m >= self.mags[k + 1] {
                let a = self.mags[k - 1].max(1e-12).ln();
                let b = m.max(1e-12).ln();
                let c = self.mags[k + 1].max(1e-12).ln();
                let d = a - 2.0 * b + c;
                let delta = if d.abs() > 1e-9 { (0.5 * (a - c) / d).clamp(-0.5, 0.5) } else { 0.0 };
                self.peaks[np] = ((k as f32 + delta) * bin_hz, m);
                np += 1;
                if np == MAX_PEAKS {
                    break;
                }
            }
        }
        for j in 0..np {
            let (fj, mj) = self.peaks[j];
            if fj < CHROMA_LO_HZ {
                continue;
            }
            // A partial of a stronger, lower note is not a note of its own (an 808's 5th partial
            // is a major third, its 7th a flat minor seventh): weaken peaks within a few cents of
            // a non-octave harmonic. Equal-tempered thirds and sevenths over the bass sit 14 and
            // 31 cents away from those harmonics and keep their weight.
            let mut w = 1.0f32;
            for &(fi, mi) in &self.peaks[..j] {
                let r = fj / fi;
                if mi <= mj || !(2.5..=14.5).contains(&r) {
                    continue;
                }
                let h = r.round();
                if h == 4.0 || h == 8.0 {
                    continue;
                }
                let dev = (1200.0 * (r / h).log2()).abs();
                if dev < HARMONIC_TOL_CENTS {
                    w = w.min(0.1 + 0.9 * dev / HARMONIC_TOL_CENTS);
                }
            }
            let midi = 69.0 + 12.0 * (fj / 440.0).log2();
            let bin = ((midi.rem_euclid(12.0) * FINE_PER_SEMI as f32) as usize).min(FINE_BINS - 1);
            self.chroma_fine[bin] += mj.sqrt() * w;
            // tuning: deviation from the equal-tempered A440 grid as a phase (circular mean)
            let phase = std::f32::consts::TAU * (midi - midi.round());
            let tw = (mj * w) as f64;
            self.tune_re += tw * phase.cos() as f64;
            self.tune_im += tw * phase.sin() as f64;
            self.tune_w += tw;
        }
    }

    /// Tuning of the beat relative to A440 in semitones (-0.5..0.5): magnitude-weighted circular
    /// mean of the peaks' deviations from the nearest equal-tempered note, 0 when the deviations
    /// do not agree.
    fn tuning_semitones(&self) -> f32 {
        if !(self.tune_w > 0.0) || self.tune_re.hypot(self.tune_im) < 0.1 * self.tune_w {
            return 0.0;
        }
        finite((self.tune_im.atan2(self.tune_re) / std::f64::consts::TAU) as f32, 0.0)
    }

    /// Pitch-class profile with the class borders centred on the beat's own tuning.
    fn chroma(&self, tuning: f32) -> [f32; 12] {
        let mut c = [0f32; 12];
        for (b, &e) in self.chroma_fine.iter().enumerate() {
            let semi = (b as f32 + 0.5) / FINE_PER_SEMI as f32 - tuning;
            c[(semi.round() as i32).rem_euclid(12) as usize] += e;
        }
        c
    }

    /// Beat statistics without allocating (`None` without enough beat or for a mirrored input).
    pub fn beat_summary(&self) -> Option<BeatSummary> {
        let secs = self.beat_n as f32 / self.sr;
        if secs < 2.0 {
            return None;
        }
        // An unconnected sidechain that just mirrors the vocal input is not a beat. Only a copy
        // counts: a vocal track that also carries the beat (a bounce, heavy bleed) correlates
        // with the real beat at 0.9–0.97, and that beat must still be analysed.
        if self.mirrored() {
            return None;
        }
        let rms_db = gain_to_db((self.beat_sq / self.beat_n as f64).sqrt() as f32);
        let peak_db = gain_to_db(self.beat_peak);
        let mut bands_db = [0f32; 9];
        for (d, e) in bands_db.iter_mut().zip(self.beat_band.iter()) {
            *d = 10.0 * ((e / self.beat_sq.max(1e-20)).max(1e-12)).log10() as f32;
        }
        let tuning = self.tuning_semitones();
        Some(BeatSummary {
            active_seconds: secs,
            rms_db,
            peak_db,
            crest_db: peak_db - rms_db,
            bands_db,
            key: estimate_scale(&self.chroma(tuning)),
            tuning_cents: 100.0 * tuning,
            centroid_hz: finite((self.centroid_num / self.centroid_den.max(1e-20)) as f32, 0.0),
        })
    }

    /// Vocal-vs-beat statistics without allocating (`None` below 1.5 s together).
    pub fn fit_summary(&self) -> Option<FitSummary> {
        let secs = self.fit_n as f32 / self.sr;
        if secs < 1.5 {
            return None;
        }
        let n = self.fit_n as f64;
        let db = |sq: f64| 10.0 * ((sq / n).max(1e-14)).log10() as f32;
        let mut s = FitSummary {
            seconds: secs,
            vocal_rms_db: db(self.fit_vout),
            beat_rms_db: db(self.fit_beat),
            output_gain_db: finite(self.output_gain_db, 0.0),
            ..Default::default()
        };
        for i in 0..9 {
            s.vocal_bands_db[i] = db(self.fit_vband[i]);
            s.beat_bands_db[i] = db(self.fit_bband[i]);
        }
        Some(s)
    }

    /// The whole analysis as plain data, without allocating: `vocal` from
    /// `Analyzer::stop_summary`. Turn it into an `AnalysisResult` on the GUI thread.
    pub fn summary(&self, vocal: VocalSummary) -> AnalysisSummary {
        AnalysisSummary {
            vocal,
            beat: self.beat_summary(),
            // a mirrored vocal is no beat to compare with
            fit: if self.mirrored() { None } else { self.fit_summary() },
            sidechain_corr: self.input_correlation(),
        }
    }

    /// Allocates (Vec, String): prefer [`Self::beat_summary`] on the audio thread.
    pub fn beat_result(&self) -> Option<BeatResult> {
        self.beat_summary().map(|b| b.to_result())
    }

    /// Allocates (Vecs): prefer [`Self::fit_summary`] on the audio thread.
    pub fn fit_result(&self) -> Option<FitResult> {
        self.fit_summary().map(|f| f.to_result())
    }

    /// Writes beat, fit, sidechain correlation, beat scale and beat tuning into `r`
    /// (allocates, like `beat_result`).
    pub fn fill_result(&self, r: &mut AnalysisResult) {
        self.summary(VocalSummary::default()).fill_mix(r);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Scale;
    use std::f32::consts::TAU;

    /// A minor-ish progression with harmonics (Am - F - C - G) plus a noisy hi-hat.
    fn synth_beat(sr: f32, secs: f32) -> Vec<f32> {
        let chords: [[f32; 3]; 4] = [
            [57.0, 60.0, 64.0], // A C E
            [53.0, 57.0, 60.0], // F A C
            [48.0, 52.0, 55.0], // C E G
            [55.0, 59.0, 62.0], // G B D
        ];
        let n = (sr * secs) as usize;
        let mut rng = 12345u32;
        (0..n)
            .map(|i| {
                let t = i as f32 / sr;
                let c = &chords[((t / 2.0) as usize) % 4];
                let mut s = 0.0;
                for &m in c {
                    let f = 440.0 * 2f32.powf((m - 69.0) / 12.0);
                    for h in 1..=5 {
                        s += (TAU * f * h as f32 * t).sin() / (h * h) as f32;
                    }
                }
                // bass note an octave below the root, and the tonic A pedal for weight
                let root = 440.0 * 2f32.powf((c[0] - 12.0 - 69.0) / 12.0);
                s += 0.8 * (TAU * root * t).sin();
                rng ^= rng << 13;
                rng ^= rng >> 17;
                rng ^= rng << 5;
                let noise = (rng as f32 / u32::MAX as f32 - 0.5) * 0.05;
                0.08 * s + noise
            })
            .collect()
    }

    fn hz(midi: f32, cents: f32) -> f32 {
        440.0 * 2f32.powf((midi - 69.0 + cents / 100.0) / 12.0)
    }

    /// Chords (2 s each, partials at 1/h²) over a distorted 808 (tanh-driven sine: strong odd
    /// partials, the 5th one a major third above the bass, louder than a chord tone) and hats;
    /// everything detuned by `cents`.
    fn beat_808(sr: f32, chords: &[[f32; 3]; 4], bass: &[f32; 4], cents: f32) -> Vec<f32> {
        let mut rng = 999u32;
        (0..(sr * 16.0) as usize)
            .map(|i| {
                let t = i as f32 / sr;
                let seg = (t / 2.0) as usize % 4;
                let mut s = 0.0;
                for &m in &chords[seg] {
                    let f = hz(m, cents);
                    for h in 1..=5 {
                        s += (TAU * f * h as f32 * t).sin() / (h * h) as f32;
                    }
                }
                let env = (-0.7 * (t % 2.0)).exp();
                let b808 = (4.0 * (TAU * hz(bass[seg], cents) * t).sin()).tanh() * env;
                rng ^= rng << 13;
                rng ^= rng >> 17;
                rng ^= rng << 5;
                let hat = if (t * 8.0).fract() < 0.03 { (rng as f32 / u32::MAX as f32 - 0.5) * 0.3 } else { 0.0 };
                0.06 * s + 0.5 * b808 + hat
            })
            .collect()
    }

    fn analyse_beat(sr: f32, beat: &[f32]) -> BeatSummary {
        let mut m = MixAnalyzer::new(sr);
        m.start(0.0);
        for &b in beat {
            m.push(0.0, 0.0, b);
        }
        m.beat_summary().expect("no beat result")
    }

    const NATURAL_MINOR: ([[f32; 3]; 4], [f32; 4]) = (
        [[57.0, 60.0, 64.0], [57.0, 60.0, 64.0], [53.0, 57.0, 60.0], [55.0, 59.0, 62.0]], // Am Am F G
        [33.0, 33.0, 29.0, 31.0],
    );
    const HARMONIC_MINOR: ([[f32; 3]; 4], [f32; 4]) = (
        [[57.0, 60.0, 64.0], [50.0, 53.0, 57.0], [52.0, 56.0, 59.0], [57.0, 60.0, 64.0]], // Am Dm E Am
        [33.0, 38.0, 28.0, 33.0],
    );
    const MAJOR: ([[f32; 3]; 4], [f32; 4]) = (
        [[60.0, 64.0, 67.0], [55.0, 59.0, 62.0], [57.0, 60.0, 64.0], [53.0, 57.0, 60.0]], // C G Am F
        [36.0, 31.0, 33.0, 29.0],
    );

    #[test]
    fn beat_key_and_levels() {
        let sr = 44100.0;
        let mut m = MixAnalyzer::new(sr);
        m.start(0.0);
        let beat = synth_beat(sr, 16.0);
        for (i, &b) in beat.iter().enumerate() {
            // vocal: a 300 Hz tone in the second half only
            let v = if i > beat.len() / 2 { 0.1 * (TAU * 300.0 * i as f32 / sr).sin() } else { 0.0 };
            m.push(v, v, b);
        }
        let r = m.beat_result().expect("no beat result");
        // a separate vocal and beat have little in common: no routing warning
        assert!(m.input_correlation().abs() < 0.2, "corr {}", m.input_correlation());
        assert_eq!(r.key_root, Some(9), "key {:?}", r.key);
        assert_eq!(r.key_minor, Some(true), "key {:?}", r.key);
        assert!(r.rms_db < -5.0 && r.rms_db > -40.0, "rms {}", r.rms_db);
        let f = m.fit_result().expect("no fit result");
        assert!(f.seconds > 6.0);
        // vocal tone at 300 Hz -> strongest in the 250-500 band
        let max_band = f
            .vocal_bands_db
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .unwrap()
            .0;
        assert_eq!(max_band, 3);
    }

    #[test]
    fn beat_also_on_the_vocal_track_is_still_a_beat() {
        // the "vocal" track is a bounce: the same beat plus a voice 10 dB below it
        let sr = 44100.0;
        let mut m = MixAnalyzer::new(sr);
        m.start(0.0);
        let beat = synth_beat(sr, 8.0);
        let beat_rms = (beat.iter().map(|b| b * b).sum::<f32>() / beat.len() as f32).sqrt();
        for (i, &b) in beat.iter().enumerate() {
            let voice = beat_rms * 0.316 * 1.414 * (TAU * 300.0 * i as f32 / sr).sin();
            m.push(b + voice, b + voice, b);
        }
        let corr = m.input_correlation();
        assert!(corr > 0.95, "test should be in the range the old check rejected, corr {corr}");
        assert!(m.beat_result().is_some(), "corr {corr}");
        // ... and the GUI warns about the routing (threshold 0.5)
        assert!(corr > 0.5);
    }

    #[test]
    fn mirrored_input_is_not_a_beat() {
        let sr = 44100.0;
        let mut m = MixAnalyzer::new(sr);
        m.start(0.0);
        for i in 0..(sr as usize * 5) {
            let v = 0.2 * (TAU * 220.0 * i as f32 / sr).sin();
            m.push(v, v, v);
        }
        assert!(m.beat_result().is_none());
    }

    #[test]
    fn presence_margin_matches_known_levels() {
        // Vocal phrases (1.2 s sung, 0.6 s gap) with loud low mids (250 + 600 Hz) and a known
        // presence part (1.3 + 2.6 kHz); a beat with 808, bass and known presence (1.7 + 3.3 kHz).
        // The old 2nd-order band-passes let the low mids leak into 1-4 kHz (margin ~4 dB high).
        let sr = 44100.0;
        let (va, vb, ba, bb) = (0.03f32, 0.02f32, 0.02f32, 0.015f32);
        let want = 10.0 * ((va * va + vb * vb) / (ba * ba + bb * bb)).log10();
        let sine = |f: f32, t: f32| (TAU * f * t).sin();
        let vocal = |t: f32| {
            if t % 1.8 < 1.2 {
                0.25 * sine(250.0, t) + 0.15 * sine(600.0, t) + va * sine(1300.0, t) + vb * sine(2600.0, t)
            } else {
                0.0
            }
        };
        // phrases: RMS of the four sines
        let vocal_rms_db = 10.0 * ((0.25f32.powi(2) + 0.15f32.powi(2) + va * va + vb * vb) / 2.0).log10();
        // without latency, and with the processed vocal 50 ms late (Tune)
        for latency in [0usize, 2205] {
            let mut m = MixAnalyzer::new(sr);
            m.start(0.0);
            for i in 0..(sr * 12.0) as usize {
                let t = i as f32 / sr;
                let beat = 0.5 * sine(50.0, t) + 0.1 * sine(150.0, t) + ba * sine(1700.0, t) + bb * sine(3300.0, t);
                let vout = if i >= latency { vocal((i - latency) as f32 / sr) } else { 0.0 };
                m.push(vocal(t), vout, beat);
            }
            let f = m.fit_result().expect("no fit result");
            let got = f.presence_margin_db();
            assert!((got - want).abs() < 1.0, "latency {latency}: margin {got:.2} dB, want {want:.2}");
            assert!((f.vocal_rms_db - vocal_rms_db).abs() < 1.0, "latency {latency}: vocal {} dB", f.vocal_rms_db);
            assert!(f.seconds > 6.5 && f.seconds < 9.0, "latency {latency}: {} s together", f.seconds);
        }
    }

    #[test]
    fn key_and_scale_with_a_distorted_808() {
        let sr = 44100.0;
        let cases = [
            (NATURAL_MINOR, (9, true, Scale::Minor), "natural minor"),
            (HARMONIC_MINOR, (9, true, Scale::HarmonicMinor), "harmonic minor"),
            (MAJOR, (0, false, Scale::Major), "major"),
        ];
        for ((chords, bass), want, name) in cases {
            let s = analyse_beat(sr, &beat_808(sr, &chords, &bass, 0.0));
            let k = s.key.expect(name);
            assert_eq!((k.root, k.minor, k.scale), want, "{name}: {k:?}");
            assert!(k.confidence >= 0.5, "{name}: {k:?}");
            assert!(s.tuning_cents.abs() < 5.0, "{name}: tuning {}", s.tuning_cents);
        }
    }

    #[test]
    fn detuned_beat_reports_its_tuning() {
        // a loop pitched 30 cents flat: tuning found, key still right
        let sr = 48000.0;
        let (chords, bass) = NATURAL_MINOR;
        let s = analyse_beat(sr, &beat_808(sr, &chords, &bass, -30.0));
        assert!((s.tuning_cents + 30.0).abs() < 5.0, "tuning {}", s.tuning_cents);
        let k = s.key.expect("no key");
        assert_eq!((k.root, k.minor, k.scale), (9, true, Scale::Minor), "{k:?}");
        let mut m = MixAnalyzer::new(sr);
        m.start(0.0);
        for b in beat_808(sr, &chords, &bass, -30.0) {
            m.push(0.0, 0.0, b);
        }
        let mut r = AnalysisResult::default();
        m.fill_result(&mut r);
        assert_eq!((r.beat_tuning_cents, r.beat_scale), (s.tuning_cents, Some(Scale::Minor)));
    }

    #[test]
    fn frame_sizes_follow_the_sample_rate() {
        for sr in [44100.0f32, 48000.0, 88200.0, 96000.0, 176400.0, 192000.0] {
            let m = MixAnalyzer::new(sr);
            let res = sr / m.n_fft as f32;
            assert!(m.n_fft.is_power_of_two() && (2.5..=3.0).contains(&res), "{sr}: {} -> {res} Hz", m.n_fft);
            let frame_ms = 1000.0 * m.band_n as f32 / sr;
            assert!(m.band_n.is_power_of_two() && (80.0..=95.0).contains(&frame_ms), "{sr}: {frame_ms} ms");
        }
    }

    #[test]
    fn broken_samples_do_not_poison_the_result() {
        let sr = 44100.0;
        let mut m = MixAnalyzer::new(sr);
        m.start(f32::NAN);
        let beat = synth_beat(sr, 8.0);
        for (i, &b) in beat.iter().enumerate() {
            let v = 0.1 * (TAU * 300.0 * i as f32 / sr).sin();
            let bad = |x: f32| match i % 997 {
                0 => f32::NAN,
                1 => f32::INFINITY,
                2 => f32::NEG_INFINITY,
                3 => 1e30,
                _ => x,
            };
            m.push(bad(v), bad(v), bad(b));
        }
        let mut r = AnalysisResult::default();
        m.fill_result(&mut r);
        let b = r.beat.clone().expect("beat lost");
        let f = r.fit.clone().expect("fit lost");
        assert_eq!(b.key_root, Some(9), "{b:?}");
        let nums = [
            b.rms_db, b.peak_db, b.crest_db, b.key_confidence, b.centroid_hz, f.seconds, f.vocal_rms_db,
            f.beat_rms_db, f.output_gain_db, f.presence_margin_db(), r.sidechain_corr, r.beat_tuning_cents,
        ];
        let bands = b.bands_db.iter().chain(&f.vocal_bands_db).chain(&f.beat_bands_db);
        assert!(nums.iter().chain(bands).all(|x| x.is_finite()), "{r:?}");
        let back: AnalysisResult = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
        assert_eq!(back, r);
        // a broken stored result still gives a usable margin
        let broken = FitResult { vocal_bands_db: vec![f32::NAN; 9], beat_bands_db: vec![-30.0; 9], ..f };
        assert_eq!(broken.presence_margin_db(), 0.0);
    }

    #[test]
    fn analysis_cycle_stays_in_preallocated_memory() {
        // The audio-side path must not allocate: every buffer keeps its address and capacity
        // over whole analysis cycles, and the summary gives what the allocating calls give.
        let sr = 48000.0;
        let mut m = MixAnalyzer::new(sr);
        let mem = |m: &MixAnalyzer| {
            [
                (m.ring.as_ptr() as usize, m.ring.capacity()),
                (m.window.as_ptr() as usize, m.window.capacity()),
                (m.fft_in.as_ptr() as usize, m.fft_in.capacity()),
                (m.fft_out.as_ptr() as usize, m.fft_out.capacity()),
                (m.scratch.as_ptr() as usize, m.scratch.capacity()),
                (m.mags.as_ptr() as usize, m.mags.capacity()),
                (m.vring.as_ptr() as usize, m.vring.capacity()),
                (m.bring.as_ptr() as usize, m.bring.capacity()),
                (m.band_win.as_ptr() as usize, m.band_win.capacity()),
                (m.band_in.as_ptr() as usize, m.band_in.capacity()),
                (m.band_out.as_ptr() as usize, m.band_out.capacity()),
                (m.band_scratch.as_ptr() as usize, m.band_scratch.capacity()),
            ]
        };
        let before = mem(&m);
        let beat = synth_beat(sr, 6.0);
        for _ in 0..2 {
            m.start(-1.5);
            for (i, &b) in beat.iter().enumerate() {
                let v = if i % 48000 < 30000 { 0.1 * (TAU * 300.0 * i as f32 / sr).sin() } else { 0.0 };
                m.push(v, v, b);
            }
            m.stop();
            let s = m.summary(VocalSummary::default());
            assert!(s.beat.is_some() && s.fit.is_some(), "{s:?}");
            assert_eq!(s.beat.map(|b| b.to_result()), m.beat_result());
            assert_eq!(s.fit.map(|f| f.to_result()), m.fit_result());
            assert_eq!(s.fit.map(|f| f.output_gain_db), Some(-1.5));
            let mut r = s.vocal.to_result();
            m.fill_result(&mut r);
            assert_eq!(r, s.to_result());
        }
        assert_eq!(mem(&m), before);
    }
}

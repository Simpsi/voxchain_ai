//! Beat analysis via the sidechain input: level, spectral balance, key (chroma), and how the
//! processed vocal sits against the beat band by band (masking).

use super::analyzer::{estimate_key, NOTE_NAMES};
use super::biquad::{Biquad, Coeffs};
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
    /// Vocal minus beat in the intelligibility region (1-4 kHz), in dB.
    pub fn presence_margin_db(&self) -> f32 {
        if self.vocal_bands_db.len() < 7 || self.beat_bands_db.len() < 7 {
            return 0.0;
        }
        let pow = |db: f32| 10f32.powf(db / 10.0);
        let v = pow(self.vocal_bands_db[5]) + pow(self.vocal_bands_db[6]);
        let b = pow(self.beat_bands_db[5]) + pow(self.beat_bands_db[6]);
        10.0 * (v / b.max(1e-20)).log10()
    }
}

pub struct MixAnalyzer {
    sr: f32,
    pub active: bool,
    block_len: usize,
    block_pos: usize,
    blk_vin: f64,
    blk_vout: f64,
    blk_beat: f64,
    blk_vband: [f64; 9],
    blk_bband: [f64; 9],
    vfilt: Vec<Biquad>,
    bfilt: Vec<Biquad>,
    // beat totals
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
    // chroma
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
    chroma: [f32; 12],
    centroid_num: f64,
    centroid_den: f64,
    output_gain_db: f32,
}

impl MixAnalyzer {
    pub fn new(sr: f32) -> Self {
        let n_fft = if sr > 50_000.0 { 16384 } else { 8192 };
        let mut planner = RealFftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(n_fft);
        let fft_out = fft.make_output_vec();
        let scratch = fft.make_scratch_vec();
        let mk = |sr: f32| -> Vec<Biquad> {
            FIT_BANDS
                .iter()
                .map(|(f, _)| Biquad::new(Coeffs::bandpass(sr, (*f).min(sr * 0.45), 1.41)))
                .collect()
        };
        Self {
            sr,
            active: false,
            block_len: (sr * 0.05) as usize,
            block_pos: 0,
            blk_vin: 0.0,
            blk_vout: 0.0,
            blk_beat: 0.0,
            blk_vband: [0.0; 9],
            blk_bband: [0.0; 9],
            vfilt: mk(sr),
            bfilt: mk(sr),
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
            window: (0..n_fft)
                .map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / n_fft as f32).cos())
                .collect(),
            fft_in: vec![0.0; n_fft],
            fft_out,
            scratch,
            mags: vec![0.0; n_fft / 2 + 1],
            chroma: [0.0; 12],
            centroid_num: 0.0,
            centroid_den: 0.0,
            output_gain_db: 0.0,
        }
    }

    pub fn start(&mut self, output_gain_db: f32) {
        self.active = true;
        self.block_pos = 0;
        self.blk_vin = 0.0;
        self.blk_vout = 0.0;
        self.blk_beat = 0.0;
        self.blk_vband = [0.0; 9];
        self.blk_bband = [0.0; 9];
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
        self.hop_count = 0;
        self.hop_energy = 0.0;
        self.chroma = [0.0; 12];
        self.centroid_num = 0.0;
        self.centroid_den = 0.0;
        self.output_gain_db = output_gain_db;
        self.vfilt.iter_mut().for_each(|b| b.reset());
        self.bfilt.iter_mut().for_each(|b| b.reset());
    }

    pub fn stop(&mut self) {
        self.active = false;
    }

    /// Correlation of the vocal input with the sidechain over the whole analysis (0 = independent).
    pub fn input_correlation(&self) -> f32 {
        (self.corr_vb / (self.corr_vv * self.corr_bb).sqrt().max(1e-20)) as f32
    }

    pub fn beat_seconds(&self) -> f32 {
        self.beat_n as f32 / self.sr
    }

    /// `vin` = vocal at the plugin input (after input gain), `vout` = processed vocal (mono),
    /// `beat` = sidechain (mono).
    #[inline]
    pub fn push(&mut self, vin: f32, vout: f32, beat: f32) {
        if !self.active {
            return;
        }
        self.blk_vin += (vin * vin) as f64;
        self.blk_vout += (vout * vout) as f64;
        self.blk_beat += (beat * beat) as f64;
        self.corr_vb += (vin * beat) as f64;
        self.corr_vv += (vin * vin) as f64;
        self.corr_bb += (beat * beat) as f64;
        self.beat_peak = self.beat_peak.max(beat.abs());
        for i in 0..9 {
            let v = self.vfilt[i].process(vout);
            let b = self.bfilt[i].process(beat);
            self.blk_vband[i] += (v * v) as f64;
            self.blk_bband[i] += (b * b) as f64;
        }

        // chroma frames
        self.ring[self.ring_pos] = beat;
        self.ring_pos = (self.ring_pos + 1) % self.n_fft;
        self.hop_energy += (beat * beat) as f64;
        self.hop_count += 1;
        if self.hop_count >= self.hop {
            let rms = (self.hop_energy / self.hop as f64).sqrt() as f32;
            if rms > 0.003 {
                self.chroma_frame();
            }
            self.hop_count = 0;
            self.hop_energy = 0.0;
        }

        self.block_pos += 1;
        if self.block_pos >= self.block_len {
            let n = self.block_len as f64;
            let vin_db = gain_to_db((self.blk_vin / n).sqrt() as f32);
            let beat_db = gain_to_db((self.blk_beat / n).sqrt() as f32);
            let beat_active = beat_db > -55.0;
            let vocal_active = vin_db > -45.0;
            if beat_active {
                self.beat_sq += self.blk_beat;
                self.beat_n += self.block_len as u64;
                for i in 0..9 {
                    self.beat_band[i] += self.blk_bband[i];
                }
            }
            if beat_active && vocal_active {
                self.fit_n += self.block_len as u64;
                self.fit_vout += self.blk_vout;
                self.fit_beat += self.blk_beat;
                for i in 0..9 {
                    self.fit_vband[i] += self.blk_vband[i];
                    self.fit_bband[i] += self.blk_bband[i];
                }
            }
            self.block_pos = 0;
            self.blk_vin = 0.0;
            self.blk_vout = 0.0;
            self.blk_beat = 0.0;
            self.blk_vband = [0.0; 9];
            self.blk_bband = [0.0; 9];
        }
    }

    fn chroma_frame(&mut self) {
        let n = self.n_fft;
        for i in 0..n {
            self.fft_in[i] = self.ring[(self.ring_pos + i) % n] * self.window[i];
        }
        if self
            .fft
            .process_with_scratch(&mut self.fft_in, &mut self.fft_out, &mut self.scratch)
            .is_err()
        {
            return;
        }
        let bin_hz = self.sr / n as f32;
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
        if frame_max <= 0.0 {
            return;
        }
        let k_lo = (100.0 / bin_hz).ceil() as usize;
        let k_hi = ((2500.0 / bin_hz).floor() as usize).min(self.mags.len() - 2);
        let thresh = frame_max * 0.01;
        for k in k_lo.max(1)..=k_hi {
            let m = self.mags[k];
            if m > thresh && m > self.mags[k - 1] && m >= self.mags[k + 1] {
                // parabolic peak refinement on log magnitude
                let a = self.mags[k - 1].max(1e-12).ln();
                let b = m.max(1e-12).ln();
                let c = self.mags[k + 1].max(1e-12).ln();
                let d = a - 2.0 * b + c;
                let delta = if d.abs() > 1e-9 { (0.5 * (a - c) / d).clamp(-0.5, 0.5) } else { 0.0 };
                let f = (k as f32 + delta) * bin_hz;
                let midi = 69.0 + 12.0 * (f / 440.0).log2();
                let pc = ((midi.round() as i32 % 12) + 12) % 12;
                self.chroma[pc as usize] += m.sqrt();
            }
        }
    }

    pub fn beat_result(&self) -> Option<BeatResult> {
        let secs = self.beat_n as f32 / self.sr;
        if secs < 2.0 {
            return None;
        }
        // An unconnected sidechain that just mirrors the vocal input is not a beat. Only a copy
        // counts: a vocal track that also carries the beat (a bounce, heavy bleed) correlates
        // with the real beat at 0.9–0.97, and that beat must still be analysed.
        if self.input_correlation() > 0.998 {
            return None;
        }
        let rms = (self.beat_sq / self.beat_n as f64).sqrt() as f32;
        let rms_db = gain_to_db(rms);
        let peak_db = gain_to_db(self.beat_peak);
        let bands_db = (0..9)
            .map(|i| 10.0 * ((self.beat_band[i] / self.beat_sq.max(1e-20)).max(1e-12)).log10() as f32)
            .collect();
        let chroma_sum: f32 = self.chroma.iter().sum();
        let (key, key_root, key_minor, key_confidence) = if chroma_sum > 0.0 {
            let (root, minor, conf) = estimate_key(&self.chroma);
            (
                Some(format!("{} {}", NOTE_NAMES[root], if minor { "minor" } else { "major" })),
                Some(root),
                Some(minor),
                conf,
            )
        } else {
            (None, None, None, 0.0)
        };
        Some(BeatResult {
            active_seconds: secs,
            rms_db,
            peak_db,
            crest_db: peak_db - rms_db,
            bands_db,
            key,
            key_root,
            key_minor,
            key_confidence,
            centroid_hz: (self.centroid_num / self.centroid_den.max(1e-20)) as f32,
        })
    }

    pub fn fit_result(&self) -> Option<FitResult> {
        let secs = self.fit_n as f32 / self.sr;
        if secs < 1.5 {
            return None;
        }
        let n = self.fit_n as f64;
        let db = |sq: f64| 10.0 * ((sq / n).max(1e-14)).log10() as f32;
        Some(FitResult {
            seconds: secs,
            vocal_rms_db: db(self.fit_vout),
            beat_rms_db: db(self.fit_beat),
            vocal_bands_db: self.fit_vband.iter().map(|v| db(*v)).collect(),
            beat_bands_db: self.fit_bband.iter().map(|v| db(*v)).collect(),
            output_gain_db: self.output_gain_db,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
}

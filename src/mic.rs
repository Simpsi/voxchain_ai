//! "Mikro-Profil": a small fixed correction for the user's mic and room (level, EQ, soft gate)
//! in front of the chain. Worked out once from an analysis, saved with the settings and used by
//! every new VoxChain; each project keeps the values it was made with. Not part of `Settings`,
//! so presets, A/B and the AI leave it alone.

use crate::check::{balance, VOICE};
use crate::dsp::analyzer::{AnalysisResult, BAND_CENTERS};
use crate::dsp::biquad::{Biquad, Coeffs};
use crate::dsp::dynamics::Gate;
use crate::dsp::util::db_to_gain;
use serde::{Deserialize, Serialize};

/// Gate threshold that means "no gate".
pub const NO_GATE: f32 = -100.0;
/// How far the profile's gate turns the pauses down.
const GATE_RANGE_DB: f32 = 8.0;

/// EQ bands of the correction, matching the analyzer's bands: low shelf, four bells, high shelf.
const FREQS: [f32; 6] = [150.0, 320.0, 1000.0, 3200.0, 7000.0, 11_000.0];
/// Allowed correction per band (cut, boost): a mic and a room are corrected, not the voice.
pub const LIMITS: [(f32, f32); 6] = [(-6.0, 2.0), (-6.0, 2.0), (-4.0, 2.0), (-4.0, 4.0), (-4.0, 3.0), (-3.0, 5.0)];
/// Deviations up to this are the character of the voice and stay.
const KEEP_DB: f32 = 1.5;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MicCurve {
    pub on: bool,
    pub gain_db: f32,
    pub hpf_hz: f32,
    pub eq_db: [f32; 6],
    /// after `gain_db`; `NO_GATE` = off
    pub gate_db: f32,
}

impl Default for MicCurve {
    fn default() -> Self {
        Self { on: false, gain_db: 0.0, hpf_hz: 20.0, eq_db: [0.0; 6], gate_db: NO_GATE }
    }
}

impl MicCurve {
    pub fn sanitized(mut self) -> Self {
        let fix = |v: f32, lo: f32, hi: f32, def: f32| if v.is_finite() { v.clamp(lo, hi) } else { def };
        self.gain_db = fix(self.gain_db, -24.0, 24.0, 0.0);
        self.hpf_hz = fix(self.hpf_hz, 20.0, 120.0, 20.0);
        for (v, (lo, hi)) in self.eq_db.iter_mut().zip(LIMITS) {
            *v = fix(*v, lo, hi, 0.0);
        }
        self.gate_db = fix(self.gate_db, NO_GATE, -20.0, NO_GATE);
        self
    }

    /// Whether there is anything to correct (an untouched instance has none).
    pub fn is_flat(&self) -> bool {
        MicCurve { on: false, ..*self } == MicCurve::default()
    }

    pub fn has_gate(&self) -> bool {
        self.gate_db > NO_GATE + 0.5
    }

    fn coeffs(&self, sr: f32) -> [Coeffs; 7] {
        let g = &self.eq_db;
        [
            Coeffs::highpass(sr, self.hpf_hz.max(10.0), 0.707),
            Coeffs::low_shelf(sr, FREQS[0], 0.707, g[0]),
            Coeffs::peaking(sr, FREQS[1], 1.0, g[1]),
            Coeffs::peaking(sr, FREQS[2], 0.8, g[2]),
            Coeffs::peaking(sr, FREQS[3], 1.0, g[3]),
            Coeffs::peaking(sr, FREQS[4], 1.3, g[4]),
            Coeffs::high_shelf(sr, FREQS[5], 0.707, g[5]),
        ]
    }

    /// EQ curve at `f` without the level (dB).
    pub fn response_db(&self, f: f32) -> f32 {
        self.coeffs(48_000.0).iter().map(|c| c.magnitude_db(48_000.0, f)).sum()
    }

    /// EQ curve in use: flat while off.
    fn active_coeffs(&self) -> [Coeffs; 7] {
        if self.on {
            self.coeffs(48_000.0)
        } else {
            [Coeffs::identity(); 7]
        }
    }

    /// What going from this EQ to `to` does to a voice with the band levels `bands` (measured
    /// behind this one): per analyzer band and in total (dB).
    fn effect(&self, to: &MicCurve, bands: &[f32]) -> ([f32; 6], f32) {
        // the measured bands bend the average spectrum towards this voice
        let bend = |f: f32| {
            if bands.len() != 6 || bands.iter().any(|b| !b.is_finite()) {
                return 0.0;
            }
            let dev = |i: usize| (bands[i] - VOICE[i]).clamp(-24.0, 24.0);
            let k = (1..5).find(|&i| f < BAND_CENTERS[i].0).unwrap_or(5);
            let (a, b) = (BAND_CENTERS[k - 1].0, BAND_CENTERS[k].0);
            let t = ((f / a).ln() / (b / a).ln()).clamp(0.0, 1.0);
            dev(k - 1) + t * (dev(k) - dev(k - 1))
        };
        // third-octave levels of the same average speech spectrum as `VOICE` (Byrne et al. 1994)
        const SPEECH: [(f32, f32); 25] = [
            (63.0, 38.6), (80.0, 43.5), (100.0, 54.4), (125.0, 57.7), (160.0, 56.8), (200.0, 60.2), (250.0, 60.3),
            (315.0, 59.0), (400.0, 62.1), (500.0, 62.1), (630.0, 60.5), (800.0, 56.8), (1000.0, 53.7), (1250.0, 53.0),
            (1600.0, 52.0), (2000.0, 48.7), (2500.0, 48.1), (3150.0, 46.8), (4000.0, 45.6), (5000.0, 44.5),
            (6300.0, 44.3), (8000.0, 43.7), (10_000.0, 43.4), (12_500.0, 41.3), (16_000.0, 40.7),
        ];
        let (from, to) = (self.active_coeffs(), to.active_coeffs());
        let (mut before, mut after) = ([0.0f32; 7], [0.0f32; 7]);
        for (f, level) in SPEECH {
            let p = 10f32.powf(0.1 * (level + bend(f)));
            let h: f32 = to.iter().zip(&from).map(|(t, s)| t.magnitude_db(48_000.0, f) - s.magnitude_db(48_000.0, f)).sum();
            let g = 10f32.powf(0.1 * h);
            for (i, (fc, q)) in BAND_CENTERS.iter().enumerate() {
                let w = p / (1.0 + (q * (f / fc - fc / f)).powi(2));
                before[i] += w;
                after[i] += w * g;
            }
            before[6] += p;
            after[6] += p * g;
        }
        let db: [f32; 7] = std::array::from_fn(|i| 10.0 * (after[i] / before[i]).log10());
        (std::array::from_fn(|i| db[i]), db[6])
    }
}

/// The analysis as it would look with the correction `to` instead of the one it was measured
/// with (`a.mic`): no new analysis needed after switching the profile.
pub fn as_if(a: &AnalysisResult, to: &MicCurve) -> AnalysisResult {
    let mut r = a.clone();
    r.mic = *to;
    if !a.vocal_present || a.mic == *to {
        return r;
    }
    let (bands, total) = a.mic.effect(to, &a.bands_db);
    let gain = |m: &MicCurve| if m.on { m.gain_db } else { 0.0 };
    let level = gain(to) - gain(&a.mic) + total;
    r.active_rms_db += level;
    r.loud_db += level;
    r.peak_db += level;
    let gate = |m: &MicCurve| if m.on && m.has_gate() { GATE_RANGE_DB } else { 0.0 };
    r.noise_floor_db += level + gate(&a.mic) - gate(to);
    if r.bands_db.len() == 6 {
        for i in 0..6 {
            r.bands_db[i] += bands[i] - total;
        }
    }
    r
}

/// Works out the correction from an analysis of a dry vocal.
pub fn measure(a: &AnalysisResult) -> Result<MicCurve, &'static str> {
    if !a.vocal_present {
        return Err("Erst mit Gesang analysieren.");
    }
    if a.beat_in_vocal() {
        return Err("Der Beat läuft über die Vocal-Spur, so lässt sich das Mikro nicht messen.");
    }
    if a.active_seconds < 10.0 {
        return Err("Zu kurz: mindestens 10, besser 20 Sekunden singen oder rappen.");
    }
    if !a.mic.on && a.peak_db - a.input_gain_db > -0.2 {
        return Err("Die Aufnahme übersteuert. Mikro am Interface leiser drehen und neu aufnehmen.");
    }
    let raw = as_if(a, &MicCurve::default());
    if balance(&raw.bands_db).is_none() || !raw.active_rms_db.is_finite() {
        return Err("Die Analyse ist unvollständig, bitte neu analysieren.");
    }
    let snr = raw.active_rms_db - raw.noise_floor_db;
    let mut m = MicCurve { on: true, hpf_hz: 70.0, ..Default::default() };
    if let Some(n) = raw.note_low.filter(|n| n.is_finite()) {
        // rumble only: well below the lowest note
        m.hpf_hz = (0.7 * 440.0 * ((n - 69.0) / 12.0).exp2()).clamp(60.0, 100.0).round();
    }
    // the bands overlap: a few small steps towards the target
    for _ in 0..12 {
        let Some(dev) = balance(&as_if(&raw, &m).bands_db) else { break };
        for i in 0..6 {
            let over = dev[i] - dev[i].clamp(-KEEP_DB, KEEP_DB);
            let (lo, mut hi) = LIMITS[i];
            if snr < 30.0 && i >= 3 {
                // more top would bring the noise up with it
                hi = hi.min(1.5);
            }
            m.eq_db[i] = (m.eq_db[i] - 0.4 * over).clamp(lo, hi);
        }
    }
    m.eq_db.iter_mut().for_each(|v| *v = (*v * 2.0).round() * 0.5);
    // raw level: the input knob is not part of the profile
    let eq = as_if(&raw, &m).active_rms_db - raw.active_rms_db;
    let rms = raw.active_rms_db - raw.input_gain_db + eq;
    m.gain_db = ((-18.0 - rms) * 2.0).round() * 0.5;
    if (12.0..45.0).contains(&snr) {
        let noise = raw.noise_floor_db - raw.input_gain_db + eq + m.gain_db;
        m.gate_db = (noise + 6.0).min(-34.0).round();
    }
    Ok(m.sanitized())
}

/// The profile in words: "+4 dB lauter, weniger Mulm, mehr Höhen, Gate".
pub fn describe(m: &MicCurve) -> String {
    let mut out = Vec::new();
    if m.gain_db.abs() >= 0.5 {
        let n = format!("{:.1}", m.gain_db.abs()).replace('.', ",");
        out.push(format!("{} dB {}", n.trim_end_matches(",0"), if m.gain_db > 0.0 { "lauter" } else { "leiser" }));
    }
    const NAMES: [&str; 6] = ["Bass", "Mulm (300 Hz)", "Mitten", "Präsenz", "Schärfe (7 kHz)", "Luft"];
    for (v, name) in m.eq_db.iter().zip(NAMES) {
        if v.abs() >= 1.0 {
            out.push(format!("{} {name}", if *v > 0.0 { "mehr" } else { "weniger" }));
        }
    }
    if m.has_gate() {
        out.push("leiser in den Pausen".into());
    }
    if out.is_empty() {
        "Dein Mikro ist schon ausgeglichen, es bleibt fast alles, wie es ist.".into()
    } else {
        out.join(", ")
    }
}

/// The correction on the audio thread.
pub struct MicStage {
    sr: f32,
    want: MicCurve,
    cur: MicCurve,
    filters: [Biquad; 7],
    gate: Gate,
    gain: f32,
    /// 0 = bypassed .. 1 = on; a changed curve swaps at 0
    env: f32,
    step: f32,
}

impl MicStage {
    pub fn new(sr: f32) -> Self {
        Self {
            sr,
            want: MicCurve::default(),
            cur: MicCurve::default(),
            filters: std::array::from_fn(|_| Biquad::new(Coeffs::identity())),
            gate: Gate::new(sr),
            gain: 1.0,
            env: 0.0,
            step: 1.0 / (0.01 * sr),
        }
    }

    #[inline]
    pub fn set(&mut self, m: &MicCurve) {
        self.want = *m;
    }

    /// Takes the set curve over at once (before the first sample).
    pub fn settle(&mut self) {
        self.take_over();
        self.env = if self.cur.on { 1.0 } else { 0.0 };
    }

    pub fn reset(&mut self) {
        self.filters.iter_mut().for_each(|f| f.reset());
        self.gate.reset();
    }

    fn take_over(&mut self) {
        self.cur = self.want;
        for (f, c) in self.filters.iter_mut().zip(self.cur.coeffs(self.sr)) {
            f.set(c);
        }
        self.gain = db_to_gain(self.cur.gain_db);
        self.gate.set_params(self.cur.gate_db, GATE_RANGE_DB, 1.0, 100.0, 220.0);
        self.reset();
    }

    /// A block, in place. Costs nothing while there is no profile.
    pub fn process_block(&mut self, x: &mut [f32]) {
        if !self.cur.on && self.cur == self.want {
            return;
        }
        x.iter_mut().for_each(|x| *x = self.process(*x));
    }

    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        if self.cur != self.want {
            self.env -= self.step;
            if self.env <= 0.0 {
                self.env = 0.0;
                self.take_over();
            }
        } else if self.cur.on && self.env < 1.0 {
            self.env = (self.env + self.step).min(1.0);
        }
        if self.env <= 0.0 && !self.cur.on {
            return x;
        }
        let mut y = x;
        for f in self.filters.iter_mut() {
            y = f.process(y);
        }
        y *= self.gain;
        if self.cur.has_gate() {
            y = self.gate.process(y);
        }
        x + (y - x) * self.env
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::analyzer::Analyzer;
    use crate::model::Settings;

    fn voice(dev: [f32; 6]) -> AnalysisResult {
        AnalysisResult {
            active_seconds: 20.0,
            active_rms_db: -26.0,
            loud_db: -21.0,
            peak_db: -12.0,
            noise_floor_db: -80.0,
            bands_db: VOICE.iter().zip(dev).map(|(v, d)| v + d).collect(),
            note_low: Some(45.0),
            vocal_present: true,
            ..Default::default()
        }
    }

    #[test]
    fn balanced_voice_gets_level_only() {
        let m = measure(&voice([0.0; 6])).unwrap();
        assert!(m.on && m.eq_db.iter().all(|g| g.abs() < 1.0), "{m:?}");
        assert!((m.gain_db - 8.0).abs() <= 1.0 && !m.has_gate(), "{m:?}");
        assert_eq!(m.hpf_hz, 77.0);
    }

    #[test]
    fn coloured_mics_end_up_near_the_average_voice() {
        for dev in [[4.0, 6.0, 0.0, -4.0, -4.0, -6.0], [0.0, 0.0, 0.0, 6.0, 7.0, 4.0], [7.0, 3.0, 0.0, 0.0, 0.0, 0.0], [-2.0, 0.0, 4.5, 0.0, 0.0, -6.0]] {
            let a = voice(dev);
            let m = measure(&a).unwrap();
            let after = as_if(&a, &m);
            let size = |a: &AnalysisResult| balance(&a.bands_db).unwrap().iter().map(|d| d * d).sum::<f32>().sqrt();
            assert!(size(&after) < 0.75 * size(&a), "{dev:?}: {} -> {} with {m:?}", size(&a), size(&after));
            assert!((after.active_rms_db + 18.0).abs() < 0.6, "{}", after.active_rms_db);
            assert!(m.eq_db.iter().zip(LIMITS).all(|(g, (lo, hi))| (lo..=hi).contains(g)));
        }
    }

    #[test]
    fn as_if_round_trip_and_measuring_again_is_stable() {
        let a = voice([3.0, 6.0, 0.0, -4.0, 0.0, -7.0]);
        let m = measure(&a).unwrap();
        let on = as_if(&a, &m);
        let back = as_if(&on, &MicCurve::default());
        assert!(back.bands_db.iter().zip(&a.bands_db).all(|(x, y)| (x - y).abs() < 0.7));
        assert!((back.active_rms_db - a.active_rms_db).abs() < 0.5 && (back.noise_floor_db - a.noise_floor_db).abs() < 0.5);
        // an analysis made through the profile gives the same profile, not one on top
        let again = measure(&on).unwrap();
        assert!(again.eq_db.iter().zip(m.eq_db).all(|(x, y)| (x - y).abs() <= 0.5) && (again.gain_db - m.gain_db).abs() <= 0.5);
        // and the input knob does not end up in it
        let loud = AnalysisResult { input_gain_db: 6.0, active_rms_db: -20.0, peak_db: -6.0, noise_floor_db: -74.0, ..a };
        assert_eq!(measure(&loud).unwrap(), m);
    }

    #[test]
    fn noisy_rooms_get_a_gate_and_no_big_treble_boost() {
        let mut a = voice([0.0, 0.0, 0.0, -8.0, -8.0, -10.0]);
        a.noise_floor_db = -52.0;
        let m = measure(&a).unwrap();
        assert!(m.has_gate() && m.eq_db[3] <= 1.5 && m.eq_db[5] <= 1.5, "{m:?}");
        assert!(m.gate_db > -52.0 + m.gain_db && m.gate_db <= -34.0, "{m:?}");
    }

    #[test]
    fn unusable_recordings_are_refused() {
        assert!(measure(&AnalysisResult::default()).is_err());
        for a in [
            AnalysisResult { active_seconds: 4.0, ..voice([0.0; 6]) },
            AnalysisResult { sidechain_corr: 0.9, beat: Some(Default::default()), ..voice([0.0; 6]) },
            AnalysisResult { peak_db: 0.0, ..voice([0.0; 6]) },
            AnalysisResult { bands_db: vec![], ..voice([0.0; 6]) },
        ] {
            assert!(measure(&a).is_err());
        }
    }

    /// The prediction has to agree with what the analyzer really measures behind the filters.
    #[test]
    fn prediction_matches_the_audio() {
        let sr = 48_000.0;
        // noise shaped roughly like speech: nothing below 100 Hz, -6 dB/oct above 500 Hz
        let (mut seed, mut lp) = (1u32, 0.0f32);
        let mut hp = Biquad::new(Coeffs::highpass(sr, 110.0, 0.707));
        let x: Vec<f32> = (0..12 * 48_000)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let n = (seed >> 8) as f32 / 8_388_608.0 - 1.0;
                lp += 0.063 * (n - lp);
                0.4 * hp.process(lp)
            })
            .collect();
        let run = |m: &MicCurve| {
            let (mut stage, mut an) = (MicStage::new(sr), Analyzer::new(sr));
            stage.set(m);
            stage.settle();
            an.start(0.0);
            x.iter().for_each(|&v| an.push(stage.process(v)));
            an.stop_summary().unwrap().to_result()
        };
        let m = MicCurve { on: true, gain_db: 5.0, hpf_hz: 80.0, eq_db: [-4.0, -4.0, 0.0, 3.0, -2.0, 4.0], gate_db: NO_GATE };
        let (dry, wet) = (run(&MicCurve::default()), run(&m));
        let want = as_if(&AnalysisResult { vocal_present: true, ..dry }, &m);
        assert!((want.active_rms_db - wet.active_rms_db).abs() < 1.0, "{} {}", want.active_rms_db, wet.active_rms_db);
        for i in 0..6 {
            assert!((want.bands_db[i] - wet.bands_db[i]).abs() < 1.2, "band {i}: {} {}", want.bands_db[i], wet.bands_db[i]);
        }
    }

    #[test]
    fn off_is_transparent_and_switching_does_not_click() {
        let mut s = MicStage::new(48_000.0);
        assert!((0..1000).all(|i| s.process(i as f32 * 1e-3) == i as f32 * 1e-3));
        let m = MicCurve { on: true, gain_db: 6.0, hpf_hz: 80.0, eq_db: [2.0, -5.0, 2.0, 4.0, 3.0, 5.0], gate_db: -60.0 };
        let mut last = 0.0;
        for i in 0..96_000 {
            if i % 12_000 == 0 {
                s.set(&match (i / 12_000) % 3 {
                    0 => m,
                    1 => MicCurve { gain_db: -6.0, ..m },
                    _ => MicCurve::default(),
                });
            }
            let y = s.process(0.3 * (std::f32::consts::TAU * 110.0 * i as f32 / 48_000.0).sin());
            assert!((y - last).abs() < 0.03, "jump {} at {i}", y - last);
            last = y;
        }
    }

    #[test]
    fn tips_fade_once_the_profile_is_on() {
        let mut a = voice([0.0, 5.0, 0.0, -2.0, 0.0, 0.0]);
        a.noise_floor_db = -54.0;
        let s = Settings::default();
        let before = crate::check::tips(&a, &s, &MicCurve::default()).len();
        let m = measure(&a).unwrap();
        assert!(before >= 3);
        assert!(crate::check::tips(&a, &s, &m).is_empty(), "{:?}", crate::check::tips(&a, &s, &m));
        let words = describe(&m);
        assert!(words.contains("lauter") && words.contains("weniger Mulm") && words.contains("Pausen"), "{words}");
    }

    #[test]
    fn broken_values_from_a_file_are_repaired() {
        let m: MicCurve = serde_json::from_str(r#"{"on":true,"gain_db":900,"eq_db":[-99,0,0,0,0,99]}"#).unwrap();
        let m = m.sanitized();
        assert_eq!((m.gain_db, m.eq_db[0], m.eq_db[5], m.gate_db), (24.0, -6.0, 5.0, NO_GATE));
        assert!(!m.is_flat() && MicCurve::default().is_flat());
    }
}

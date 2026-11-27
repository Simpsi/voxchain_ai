//! Dynamics processors: noise gate, de-esser, compressors (FET / opto style) and the
//! look-ahead output limiter.

use super::biquad::{Biquad, Coeffs};
use super::util::{db_to_gain, gain_to_db, tc_coeff};

// ---------------------------------------------------------------------------------------------
// Gate
// ---------------------------------------------------------------------------------------------

/// Noise gate / downward expander with hysteresis and hold. The side chain is high-passed so
/// rumble and plosive thumps don't keep it open.
pub struct Gate {
    sr: f32,
    sc_hp: Biquad,
    env: f32,
    env_rel: f32,
    gain: f32,
    open: bool,
    hold_left: usize,
    // derived params
    open_lin: f32,
    close_lin: f32,
    floor: f32,
    att: f32,
    rel: f32,
    hold: usize,
}

impl Gate {
    pub fn new(sr: f32) -> Self {
        let mut g = Self {
            sr,
            sc_hp: Biquad::new(Coeffs::highpass(sr, 120.0, 0.707)),
            env: 0.0,
            env_rel: tc_coeff(8.0, sr),
            gain: 1.0,
            open: true,
            hold_left: 0,
            open_lin: 0.0,
            close_lin: 0.0,
            floor: 0.0,
            att: 0.0,
            rel: 0.0,
            hold: 0,
        };
        g.set_params(-50.0, 18.0, 1.0, 40.0, 150.0);
        g
    }

    pub fn set_params(&mut self, thresh_db: f32, range_db: f32, attack_ms: f32, hold_ms: f32, release_ms: f32) {
        self.open_lin = db_to_gain(thresh_db);
        self.close_lin = db_to_gain(thresh_db - 4.0); // 4 dB hysteresis
        self.floor = db_to_gain(-range_db.max(0.0));
        self.att = tc_coeff(attack_ms.max(0.05), self.sr);
        self.rel = tc_coeff(release_ms.max(1.0), self.sr);
        self.hold = (hold_ms.max(0.0) * 0.001 * self.sr) as usize;
    }

    pub fn reset(&mut self) {
        self.env = 0.0;
        self.gain = 1.0;
        self.open = true;
        self.sc_hp.reset();
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let s = self.sc_hp.process(x).abs();
        self.env = if s > self.env { s } else { s + (self.env - s) * self.env_rel };
        if self.env > self.open_lin {
            self.open = true;
            self.hold_left = self.hold;
        } else if self.env < self.close_lin {
            if self.hold_left > 0 {
                self.hold_left -= 1;
            } else {
                self.open = false;
            }
        }
        let target = if self.open { 1.0 } else { self.floor };
        let c = if target > self.gain { self.att } else { self.rel };
        self.gain = target + (self.gain - target) * c;
        x * self.gain
    }

    pub fn gain_reduction_db(&self) -> f32 {
        gain_to_db(self.gain).min(0.0)
    }
}

// ---------------------------------------------------------------------------------------------
// De-esser
// ---------------------------------------------------------------------------------------------

/// Split-band de-esser: only the band above `freq` is turned down when sibilance exceeds the
/// threshold. Transparent (exact reconstruction) when no reduction is applied.
pub struct DeEsser {
    sr: f32,
    lp: [Biquad; 2],
    hp: [Biquad; 2],
    env: f32,
    env_att: f32,
    env_rel: f32,
    gr_db: f32,
    gr_att: f32,
    gr_rel: f32,
    thresh_db: f32,
    range_db: f32,
    freq: f32,
}

impl DeEsser {
    const RATIO: f32 = 5.0;

    pub fn new(sr: f32) -> Self {
        Self {
            sr,
            lp: [Biquad::new(Coeffs::lowpass(sr, 6500.0, 0.707)); 2],
            hp: [Biquad::new(Coeffs::highpass(sr, 6500.0, 0.707)); 2],
            env: 0.0,
            env_att: tc_coeff(0.3, sr),
            env_rel: tc_coeff(40.0, sr),
            gr_db: 0.0,
            gr_att: tc_coeff(0.8, sr),
            gr_rel: tc_coeff(45.0, sr),
            thresh_db: -30.0,
            range_db: 8.0,
            freq: 6500.0,
        }
    }

    pub fn set_params(&mut self, freq: f32, thresh_db: f32, range_db: f32) {
        if (freq - self.freq).abs() > 1.0 {
            self.freq = freq;
            // Linkwitz-Riley 4th order split: low + high sum to an all-pass, both bands in phase
            let lp = Coeffs::lowpass(self.sr, freq, 0.707);
            let hp = Coeffs::highpass(self.sr, freq, 0.707);
            self.lp.iter_mut().for_each(|b| b.set(lp));
            self.hp.iter_mut().for_each(|b| b.set(hp));
        }
        self.thresh_db = thresh_db;
        self.range_db = range_db.max(0.0);
    }

    pub fn reset(&mut self) {
        self.lp.iter_mut().for_each(|b| b.reset());
        self.hp.iter_mut().for_each(|b| b.reset());
        self.env = 0.0;
        self.gr_db = 0.0;
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let l0 = self.lp[0].process(x);
        let low = self.lp[1].process(l0);
        let h0 = self.hp[0].process(x);
        let high = self.hp[1].process(h0);
        let a = high.abs();
        let c = if a > self.env { self.env_att } else { self.env_rel };
        self.env = a + (self.env - a) * c;
        let over = gain_to_db(self.env) - self.thresh_db;
        let target = if over > 0.0 {
            -(over * (1.0 - 1.0 / Self::RATIO)).min(self.range_db)
        } else {
            0.0
        };
        let c = if target < self.gr_db { self.gr_att } else { self.gr_rel };
        self.gr_db = target + (self.gr_db - target) * c;
        let g = db_to_gain(self.gr_db);
        low + g * high
    }

    pub fn gain_reduction_db(&self) -> f32 {
        self.gr_db
    }
}

// ---------------------------------------------------------------------------------------------
// Compressor
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompStyle {
    /// Fast peak detector, hard-ish knee: "1176" flavour for grabbing transients.
    Fet,
    /// RMS detector, wide knee, program dependent release: "LA-2A" flavour for levelling.
    Opto,
}

pub struct Compressor {
    sr: f32,
    style: CompStyle,
    thresh: f32,
    ratio: f32,
    knee: f32,
    att: f32,
    rel_ms: f32,
    rel: f32,
    makeup_db: f32,
    mix: f32,
    // state
    rms: f32,
    rms_c: f32,
    y: f32,
    slow_gr: f32,
    slow_c: f32,
    counter: u32,
}

impl Compressor {
    pub fn new(sr: f32, style: CompStyle) -> Self {
        let mut c = Self {
            sr,
            style,
            thresh: -18.0,
            ratio: 4.0,
            knee: if style == CompStyle::Fet { 3.0 } else { 9.0 },
            att: 0.0,
            rel_ms: 100.0,
            rel: 0.0,
            makeup_db: 0.0,
            mix: 1.0,
            rms: 0.0,
            rms_c: tc_coeff(8.0, sr),
            y: 0.0,
            slow_gr: 0.0,
            slow_c: tc_coeff(1200.0, sr / 32.0),
            counter: 0,
        };
        c.set_params(-18.0, 4.0, 2.0, 100.0, 0.0, 1.0);
        c
    }

    pub fn set_params(&mut self, thresh_db: f32, ratio: f32, attack_ms: f32, release_ms: f32, makeup_db: f32, mix: f32) {
        self.thresh = thresh_db;
        self.ratio = ratio.max(1.0);
        self.att = tc_coeff(attack_ms.max(0.02), self.sr);
        self.rel_ms = release_ms.max(5.0);
        self.rel = tc_coeff(self.rel_ms, self.sr);
        self.makeup_db = makeup_db;
        self.mix = mix.clamp(0.0, 1.0);
    }

    pub fn reset(&mut self) {
        self.rms = 0.0;
        self.y = 0.0;
        self.slow_gr = 0.0;
    }

    #[inline]
    fn static_curve(&self, l: f32) -> f32 {
        let t = self.thresh;
        let w = self.knee;
        let r = self.ratio;
        let d = l - t;
        if 2.0 * d < -w {
            l
        } else if 2.0 * d.abs() <= w {
            l + (1.0 / r - 1.0) * (d + w * 0.5).powi(2) / (2.0 * w)
        } else {
            t + d / r
        }
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let level = match self.style {
            CompStyle::Fet => x.abs(),
            CompStyle::Opto => {
                self.rms = x * x + (self.rms - x * x) * self.rms_c;
                (self.rms * 2.0).sqrt() // sine-calibrated RMS (peak-equivalent)
            }
        };
        let l = gain_to_db(level);
        let gr = self.static_curve(l) - l;

        if self.style == CompStyle::Opto {
            self.counter += 1;
            if self.counter >= 32 {
                self.counter = 0;
                self.slow_gr = self.y + (self.slow_gr - self.y) * self.slow_c;
                // the longer and harder it compresses, the slower it lets go (opto behaviour)
                let depth = (-self.slow_gr / 10.0).clamp(0.0, 1.0);
                self.rel = tc_coeff(self.rel_ms * (1.0 + 2.5 * depth), self.sr);
            }
        }

        if gr < self.y {
            self.y = gr + (self.y - gr) * self.att;
        } else {
            self.y = gr + (self.y - gr) * self.rel;
        }
        let wet = x * db_to_gain(self.y + self.makeup_db);
        x + (wet - x) * self.mix
    }

    pub fn gain_reduction_db(&self) -> f32 {
        self.y.min(0.0)
    }
}

// ---------------------------------------------------------------------------------------------
// Look-ahead limiter
// ---------------------------------------------------------------------------------------------

/// Brick-wall style peak limiter: sliding-minimum gain over the look-ahead window followed by
/// a box filter, so the gain is already down when the peak arrives (no overs, no clicks).
pub struct Limiter {
    la: usize,
    dl: Vec<f32>,
    dr: Vec<f32>,
    dpos: usize,
    // sliding min (monotonic deque over a ring of capacity la+1)
    q_idx: Vec<u64>,
    q_val: Vec<f32>,
    q_head: usize,
    q_len: usize,
    n: u64,
    // box filter
    boxb: Vec<f32>,
    box_pos: usize,
    box_sum: f64,
    g_rel: f32,
    rel: f32,
    ceiling: f32,
    drive: f32,
    pub enabled: bool,
    last_gain: f32,
}

impl Limiter {
    pub fn new(sr: f32) -> Self {
        let la = ((sr * 0.0015) as usize).max(8);
        let mut l = Self {
            la,
            dl: vec![0.0; la],
            dr: vec![0.0; la],
            dpos: 0,
            q_idx: vec![0; la + 2],
            q_val: vec![1.0; la + 2],
            q_head: 0,
            q_len: 0,
            n: 0,
            boxb: vec![1.0; la],
            box_pos: 0,
            box_sum: la as f64,
            g_rel: 1.0,
            rel: tc_coeff(60.0, sr),
            ceiling: db_to_gain(-1.0),
            drive: 1.0,
            enabled: true,
            last_gain: 1.0,
        };
        l.set_params(0.0, -1.0, 60.0, sr);
        l
    }

    pub fn latency(&self) -> usize {
        self.la
    }

    pub fn set_params(&mut self, drive_db: f32, ceiling_db: f32, release_ms: f32, sr: f32) {
        self.drive = db_to_gain(drive_db);
        self.ceiling = db_to_gain(ceiling_db.min(0.0));
        self.rel = tc_coeff(release_ms.max(1.0), sr);
    }

    pub fn reset(&mut self) {
        self.dl.iter_mut().for_each(|x| *x = 0.0);
        self.dr.iter_mut().for_each(|x| *x = 0.0);
        self.boxb.iter_mut().for_each(|x| *x = 1.0);
        self.box_sum = self.la as f64;
        self.q_len = 0;
        self.g_rel = 1.0;
    }

    #[inline]
    fn push_min(&mut self, v: f32) -> f32 {
        let cap = self.q_idx.len();
        // drop larger values from the back
        while self.q_len > 0 {
            let back = (self.q_head + self.q_len - 1) % cap;
            if self.q_val[back] >= v {
                self.q_len -= 1;
            } else {
                break;
            }
        }
        let slot = (self.q_head + self.q_len) % cap;
        self.q_idx[slot] = self.n;
        self.q_val[slot] = v;
        self.q_len += 1;
        // expire the front (window length la + 1)
        let window = self.la as u64 + 1;
        while self.q_len > 0 && self.n - self.q_idx[self.q_head] >= window {
            self.q_head = (self.q_head + 1) % cap;
            self.q_len -= 1;
        }
        self.n += 1;
        self.q_val[self.q_head]
    }

    #[inline]
    pub fn process(&mut self, l: f32, r: f32) -> (f32, f32) {
        let (l, r) = if self.enabled { (l * self.drive, r * self.drive) } else { (l, r) };
        let peak = l.abs().max(r.abs());
        let gt = if self.enabled && peak > self.ceiling { self.ceiling / peak } else { 1.0 };
        let gmin = self.push_min(gt);
        self.g_rel = if gmin < self.g_rel { gmin } else { gmin + (self.g_rel - gmin) * self.rel };
        self.box_sum += (self.g_rel - self.boxb[self.box_pos]) as f64;
        self.boxb[self.box_pos] = self.g_rel;
        self.box_pos = (self.box_pos + 1) % self.la;
        let g = (self.box_sum / self.la as f64) as f32;
        self.last_gain = g;

        // delay audio by la samples
        let len = self.dl.len();
        let out_l = self.dl[self.dpos];
        let out_r = self.dr[self.dpos];
        self.dl[self.dpos] = l;
        self.dr[self.dpos] = r;
        self.dpos = (self.dpos + 1) % len;

        if self.enabled {
            let c = self.ceiling;
            ((out_l * g).clamp(-c, c), (out_r * g).clamp(-c, c))
        } else {
            (out_l, out_r)
        }
    }

    pub fn gain_reduction_db(&self) -> f32 {
        gain_to_db(self.last_gain).min(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(sr: f32, f: f32, amp: f32, n: usize) -> Vec<f32> {
        (0..n).map(|i| amp * (2.0 * std::f32::consts::PI * f * i as f32 / sr).sin()).collect()
    }

    #[test]
    fn gate_closes_on_silence_and_opens_on_signal() {
        let sr = 48000.0;
        let mut g = Gate::new(sr);
        g.set_params(-40.0, 30.0, 1.0, 10.0, 50.0);
        // quiet noise-ish signal at -60 dB
        let quiet = sine(sr, 1000.0, 0.001, 48000);
        let mut last = 0.0;
        for x in &quiet {
            last = g.process(*x);
        }
        assert!(last.abs() < 0.001 * 0.1, "gate should attenuate quiet signal");
        let loud = sine(sr, 1000.0, 0.3, 4800);
        let mut peak: f32 = 0.0;
        for (i, x) in loud.iter().enumerate() {
            let y = g.process(*x);
            if i > 2400 {
                peak = peak.max(y.abs());
            }
        }
        assert!(peak > 0.25, "gate should open for loud signal, peak {peak}");
    }

    #[test]
    fn compressor_reduces_by_ratio() {
        let sr = 48000.0;
        let mut c = Compressor::new(sr, CompStyle::Fet);
        c.set_params(-20.0, 4.0, 1.0, 50.0, 0.0, 1.0);
        // 0 dBFS-ish sine (amp 1.0) -> 20 dB over threshold -> 15 dB reduction (minus knee effects)
        let s = sine(sr, 1000.0, 1.0, 48000);
        for x in &s {
            c.process(*x);
        }
        let gr = c.gain_reduction_db();
        assert!(gr < -13.0 && gr > -16.5, "gr = {gr}");
    }

    #[test]
    fn deesser_only_touches_highs() {
        let sr = 48000.0;
        let mut d = DeEsser::new(sr);
        d.set_params(6000.0, -30.0, 12.0);
        // low tone at -6 dB: should pass essentially untouched
        let low = sine(sr, 300.0, 0.5, 24000);
        let mut pk_low: f32 = 0.0;
        for (i, x) in low.iter().enumerate() {
            let y = d.process(*x);
            if i > 4800 {
                pk_low = pk_low.max(y.abs());
            }
        }
        assert!((pk_low - 0.5).abs() < 0.01, "low band level changed: {pk_low}");
        // loud sibilant tone: reduced
        let hi = sine(sr, 9000.0, 0.5, 24000);
        let mut pk: f32 = 0.0;
        for (i, x) in hi.iter().enumerate() {
            let y = d.process(*x);
            if i > 12000 {
                pk = pk.max(y.abs());
            }
        }
        assert!(pk < 0.2, "sibilance not reduced: {pk}");
    }

    #[test]
    fn limiter_never_exceeds_ceiling() {
        let sr = 48000.0;
        let mut l = Limiter::new(sr);
        l.set_params(6.0, -1.0, 50.0, sr);
        let ceiling = db_to_gain(-1.0);
        let mut over = 0.0f32;
        for i in 0..48000 {
            let x = if i % 3000 < 30 { 1.5 } else { 0.4 * ((i as f32) * 0.05).sin() };
            let (a, b) = l.process(x, -x);
            over = over.max(a.abs()).max(b.abs());
        }
        assert!(over <= ceiling + 1e-5, "over {over} > {ceiling}");
    }
}

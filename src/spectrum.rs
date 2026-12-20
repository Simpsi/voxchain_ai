//! Live spectrum: processed vocal against the beat (sidechain).
//!
//! The audio thread writes both signals into a small lock-free ring while the editor is open;
//! the GUI reads the newest 4096 samples, runs two FFTs and draws them on a log axis.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::Arc;

use egui::{pos2, vec2, Align2, Mesh, Rect, Sense, Shape, Stroke, Ui};
use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};

use crate::theme::*;

pub const FFT_LEN: usize = 4096;
const RING: usize = 8192;
const POINTS: usize = 112;
const F_LO: f32 = 30.0;
const F_HI: f32 = 18_000.0;
const DB_TOP: f32 = -6.0;
const DB_BOTTOM: f32 = -84.0;
/// presence band used for the "voice over beat" number
const PRESENCE: (f32, f32) = (1000.0, 4000.0);

/// Ring of the most recent output (vocal) and sidechain (beat) samples.
pub struct Scope {
    vocal: Box<[AtomicU32]>,
    beat: Box<[AtomicU32]>,
    pos: AtomicUsize,
    fresh: AtomicUsize,
}

impl Default for Scope {
    fn default() -> Self {
        let mk = || (0..RING).map(|_| AtomicU32::new(0)).collect::<Vec<_>>().into_boxed_slice();
        Scope { vocal: mk(), beat: mk(), pos: AtomicUsize::new(0), fresh: AtomicUsize::new(0) }
    }
}

impl Scope {
    /// Audio thread: append one block (no allocation, no locks).
    #[inline]
    pub fn push(&self, vocal: &[f32], beat: &[f32]) {
        let mut p = self.pos.load(Ordering::Relaxed);
        for (v, b) in vocal.iter().zip(beat) {
            let i = p & (RING - 1);
            self.vocal[i].store(v.to_bits(), Ordering::Relaxed);
            self.beat[i].store(b.to_bits(), Ordering::Relaxed);
            p = p.wrapping_add(1);
        }
        self.pos.store(p, Ordering::Release);
        self.fresh.fetch_add(vocal.len().min(beat.len()), Ordering::Relaxed);
    }

    /// GUI: copy the newest samples (oldest first). Returns how many samples arrived since the
    /// previous call (0 = the host is not processing).
    pub fn read(&self, vocal: &mut [f32], beat: &mut [f32]) -> usize {
        let end = self.pos.load(Ordering::Acquire);
        let n = vocal.len().min(beat.len()).min(RING);
        let start = end.wrapping_sub(n);
        for k in 0..n {
            let i = start.wrapping_add(k) & (RING - 1);
            vocal[k] = f32::from_bits(self.vocal[i].load(Ordering::Relaxed));
            beat[k] = f32::from_bits(self.beat[i].load(Ordering::Relaxed));
        }
        self.fresh.swap(0, Ordering::Relaxed)
    }
}

/// GUI side: FFT, smoothing and drawing.
pub struct SpectrumView {
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    v_in: Vec<f32>,
    b_in: Vec<f32>,
    work: Vec<f32>,
    out: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
    /// display frequencies and the FFT bin range each one averages
    freqs: Vec<f32>,
    bins: Vec<(usize, usize)>,
    bins_sr: f32,
    /// smoothed curves (dB, third-octave band levels)
    pub vocal_db: Vec<f32>,
    pub beat_db: Vec<f32>,
    /// smoothed "voice over beat" in the presence band, when both are audible
    pub margin_db: Option<f32>,
    vocal_on: bool,
    beat_on: bool,
    last: Option<std::time::Instant>,
    /// synthetic signals instead of the host (env VOXCHAIN_SCOPE_TEST, for screenshots)
    test: Option<u32>,
}

impl Default for SpectrumView {
    fn default() -> Self {
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(FFT_LEN);
        let window = (0..FFT_LEN)
            .map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / FFT_LEN as f32).cos())
            .collect();
        let freqs = (0..POINTS)
            .map(|i| F_LO * (F_HI / F_LO).powf(i as f32 / (POINTS - 1) as f32))
            .collect();
        SpectrumView {
            work: fft.make_input_vec(),
            out: fft.make_output_vec(),
            scratch: fft.make_scratch_vec(),
            fft,
            window,
            v_in: vec![0.0; FFT_LEN],
            b_in: vec![0.0; FFT_LEN],
            freqs,
            bins: Vec::new(),
            bins_sr: 0.0,
            vocal_db: vec![DB_BOTTOM; POINTS],
            beat_db: vec![DB_BOTTOM; POINTS],
            margin_db: None,
            vocal_on: false,
            beat_on: false,
            last: None,
            test: std::env::var_os("VOXCHAIN_SCOPE_TEST").map(|_| 0),
        }
    }
}

impl SpectrumView {
    fn plan_bins(&mut self, sr: f32) {
        if self.bins_sr == sr && !self.bins.is_empty() {
            return;
        }
        let hz = sr / FFT_LEN as f32;
        let half = 2f32.powf(1.0 / 6.0); // ±1/6 octave (third-octave bands)
        let max_bin = FFT_LEN / 2 - 1;
        self.bins = self
            .freqs
            .iter()
            .map(|&f| {
                let lo = ((f / half / hz).floor() as usize).clamp(1, max_bin);
                let hi = ((f * half / hz).ceil() as usize).clamp(lo, max_bin);
                (lo, hi)
            })
            .collect();
        self.bins_sr = sr;
    }

    /// Power spectrum of `x` into `self.out` (normalised: a full-scale sine peaks at 0 dB).
    fn power(&mut self, which_beat: bool) {
        let src = if which_beat { &self.b_in } else { &self.v_in };
        for ((w, s), win) in self.work.iter_mut().zip(src).zip(&self.window) {
            *w = s * win;
        }
        let _ = self.fft.process_with_scratch(&mut self.work, &mut self.out, &mut self.scratch);
    }

    /// Third-octave band powers (linear) for the display points from `self.out`. Summed like a
    /// classic RTA: a sine shows at its level, pink noise (≈ music) reads flat.
    fn bands(&self, dst: &mut [f32]) {
        // full-scale sine -> 0 dB: Hann peak (N/4)², spread over 1.5 bins (noise bandwidth)
        let norm = (FFT_LEN as f32 / 4.0).powi(2) * 1.5;
        for (d, &(lo, hi)) in dst.iter_mut().zip(&self.bins) {
            *d = self.out[lo..=hi].iter().map(|c| c.norm_sqr()).sum::<f32>() / norm;
        }
    }

    /// Total power (linear) between two frequencies.
    fn band_power(&self, sr: f32, f0: f32, f1: f32) -> f32 {
        let hz = sr / FFT_LEN as f32;
        let (a, b) = ((f0 / hz) as usize, ((f1 / hz) as usize).min(FFT_LEN / 2));
        self.out[a..=b].iter().map(|c| c.norm_sqr()).sum::<f32>() / (FFT_LEN as f32 / 4.0).powi(2)
    }

    /// Pull new audio and update the curves. Returns true while something is audible.
    pub fn update(&mut self, scope: &Scope, sr: f32) -> bool {
        let sr = if sr > 1000.0 { sr } else { 48_000.0 };
        self.plan_bins(sr);
        let fresh = match self.test.as_mut() {
            Some(t) => {
                *t = t.wrapping_add(1);
                synth(&mut self.v_in, &mut self.b_in, sr, *t);
                FFT_LEN
            }
            None => scope.read(&mut self.v_in, &mut self.b_in),
        };
        // frame-rate independent smoothing
        let now = std::time::Instant::now();
        let dt = self.last.map(|l| (now - l).as_secs_f32()).unwrap_or(0.033).clamp(0.005, 0.25);
        self.last = Some(now);
        let (att, rel) = (1.0 - (-dt / 0.035).exp(), 1.0 - (-dt / 0.30).exp());

        let mut v = [0.0f32; POINTS];
        let mut b = [0.0f32; POINTS];
        let (mut pv, mut pb) = (0.0, 0.0);
        if fresh > 0 {
            self.power(false);
            self.bands(&mut v);
            pv = self.band_power(sr, PRESENCE.0, PRESENCE.1);
            self.power(true);
            self.bands(&mut b);
            pb = self.band_power(sr, PRESENCE.0, PRESENCE.1);
        }
        let to_db = |p: f32| (10.0 * (p + 1e-14).log10()).max(DB_BOTTOM - 6.0);
        let mut any_v = false;
        let mut any_b = false;
        for i in 0..POINTS {
            for (cur, p, any) in [(&mut self.vocal_db[i], v[i], &mut any_v), (&mut self.beat_db[i], b[i], &mut any_b)] {
                let target = to_db(p);
                let k = if target > *cur { att } else { rel };
                *cur += (target - *cur) * k;
                *any |= *cur > DB_BOTTOM + 6.0;
            }
        }
        self.vocal_on = any_v;
        self.beat_on = any_b;
        // presence margin only while both are clearly there
        let audible = |p: f32| p > 1e-7; // about -70 dB in the band
        self.margin_db = if audible(pv) && audible(pb) {
            let m = 10.0 * (pv / pb).log10();
            Some(match self.margin_db {
                Some(old) => old + (m - old) * (1.0 - (-dt / 0.5).exp()),
                None => m,
            })
        } else if self.vocal_on && self.beat_on {
            self.margin_db
        } else {
            None
        };
        self.vocal_on || self.beat_on
    }

    /// LCD panel: legend, the live "voice over beat" number, the two curves and frequency marks.
    pub fn draw(&mut self, ui: &mut Ui, rect: Rect, scope: &Scope, sr: f32) {
        let active = self.update(scope, sr);
        if active {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
        }
        let painter = ui.painter();
        lcd(painter, rect, 10.0, 3.0);
        let inner = rect.shrink(3.0);
        let p = painter.with_clip_rect(inner);
        let plot = inner.shrink2(vec2(0.0, 4.0));
        let x_of = |f: f32| plot.left() + plot.width() * ((f / F_LO).ln() / (F_HI / F_LO).ln());
        let y_of = |db: f32| {
            let t = ((db - DB_BOTTOM) / (DB_TOP - DB_BOTTOM)).clamp(0.0, 1.0);
            plot.bottom() - t * plot.height()
        };

        // presence band and dashed frequency marks
        p.rect_filled(
            Rect::from_x_y_ranges(x_of(PRESENCE.0)..=x_of(PRESENCE.1), inner.y_range()),
            0.0,
            with_alpha(LCD_INK, 0.07),
        );
        for f in [100.0, 1000.0, 10_000.0] {
            let x = x_of(f);
            let mut y = inner.top();
            while y < inner.bottom() {
                p.line_segment([pos2(x, y), pos2(x, (y + 3.0).min(inner.bottom()))], Stroke::new(1.0, with_alpha(LCD_INK, 0.18)));
                y += 7.0;
            }
        }
        for (f, t) in [(100.0, "100"), (1000.0, "1k"), (10_000.0, "10k")] {
            p.text(pos2(x_of(f) + 4.0, inner.bottom() - 2.0), Align2::LEFT_BOTTOM, t, lcd_font(16.0), LCD_FAINT);
        }

        let pts = |c: &[f32]| -> Vec<egui::Pos2> { self.freqs.iter().zip(c).map(|(&f, &d)| pos2(x_of(f), y_of(d))).collect() };
        if self.beat_on {
            let line = pts(&self.beat_db);
            let fill = with_alpha(LCD_INK, 0.16);
            let mut mesh = Mesh::default();
            for (i, q) in line.iter().enumerate() {
                mesh.colored_vertex(*q, fill);
                mesh.colored_vertex(pos2(q.x, inner.bottom()), fill);
                if i > 0 {
                    let k = (i * 2) as u32;
                    mesh.add_triangle(k - 2, k - 1, k);
                    mesh.add_triangle(k - 1, k + 1, k);
                }
            }
            p.add(Shape::mesh(mesh));
            p.add(Shape::line(line, Stroke::new(1.0, with_alpha(LCD_INK, 0.45))));
        }
        if self.vocal_on {
            p.add(Shape::line(pts(&self.vocal_db), Stroke::new(2.4, LCD_INK)));
        }

        // legend and the live margin
        let lg = inner.left_top() + vec2(11.0, 5.0);
        let r = p.text(lg, Align2::LEFT_TOP, "Stimme", lcd_font(19.0), LCD_INK);
        p.text(pos2(r.right() + 14.0, lg.y), Align2::LEFT_TOP, "Beat", lcd_font(19.0), LCD_FAINT);
        let rt = inner.right_top() + vec2(-11.0, 1.0);
        match self.margin_db {
            Some(m) => {
                // "+2,4 dB über dem Beat · live" or "3,1 dB unter dem Beat · live" (the analysis
                // panel shows the average of a whole take, so this one is marked as live)
                let (value, words) = if m >= 0.0 { (format!("{m:+.1} dB"), "über dem Beat · live") } else { (format!("{:.1} dB", -m), "unter dem Beat · live") };
                let r = p.text(rt, Align2::RIGHT_TOP, value.replace('.', ","), lcd_font(34.0), LCD_INK);
                p.text(pos2(rt.x, r.bottom() - 4.0), Align2::RIGHT_TOP, words, lcd_font(17.0), LCD_DIM);
            }
            None if !self.vocal_on && !self.beat_on => {
                p.text(inner.center(), Align2::CENTER_CENTER, "kein Signal", lcd_font(20.0), LCD_FAINT);
            }
            None => {}
        }
        let resp = ui.interact(rect, ui.scope_id().with("spectrum"), Sense::hover());
        resp.on_hover_text("Linie: deine Stimme nach VoxChain · Fläche: der Beat (Sidechain) · Zahl: Abstand der Stimme zum Beat bei 1–4 kHz, live (das Analyse-Display zeigt den Mittelwert)");
    }
}

/// Test signal for screenshots: a sung vowel with two formants and a beat (kick + hats + pad).
fn synth(v: &mut [f32], b: &mut [f32], sr: f32, frame: u32) {
    let mut seed = 0x9E37_79B9u32 ^ frame.wrapping_mul(2_654_435_761);
    let mut rnd = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        (seed as f32 / u32::MAX as f32) * 2.0 - 1.0
    };
    let t0 = frame as f32 * 0.033;
    let f0 = 196.0 * (1.0 + 0.01 * (t0 * 5.0).sin());
    let mut hp = 0.0f32;
    for (i, (vo, bo)) in v.iter_mut().zip(b.iter_mut()).enumerate() {
        let t = t0 + i as f32 / sr;
        let mut s = 0.0;
        for h in 1..40 {
            let f = f0 * h as f32;
            let env = 0.6 * (-((f - 700.0) / 260.0).powi(2)).exp() + 0.35 * (-((f - 2600.0) / 500.0).powi(2)).exp() + 0.05;
            s += env / h as f32 * (std::f32::consts::TAU * f * t).sin();
        }
        *vo = 0.35 * s + 0.004 * rnd();
        let kick = (std::f32::consts::TAU * 52.0 * t).sin() * 0.5;
        let n = rnd();
        hp = 0.85 * hp + 0.15 * n;
        let hats = (n - hp) * 0.05;
        let pad = 0.06 * ((std::f32::consts::TAU * 440.0 * t).sin() + (std::f32::consts::TAU * 554.4 * t).sin());
        *bo = kick + hats + pad + 0.03 * hp;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(view: &mut SpectrumView, scope: &Scope, v: &[f32], b: &[f32]) {
        for _ in 0..40 {
            for (cv, cb) in v.chunks(64).zip(b.chunks(64)) {
                scope.push(cv, cb);
            }
            view.last = Some(std::time::Instant::now() - std::time::Duration::from_millis(33));
            view.update(scope, 48_000.0);
        }
    }

    #[test]
    fn scope_ring_keeps_order() {
        let s = Scope::default();
        let a: Vec<f32> = (0..10_000).map(|i| i as f32).collect();
        for c in a.chunks(64) {
            s.push(c, c);
        }
        let mut v = vec![0.0; FFT_LEN];
        let mut b = vec![0.0; FFT_LEN];
        assert_eq!(s.read(&mut v, &mut b), 10_000);
        assert_eq!(v[FFT_LEN - 1], 9999.0);
        assert_eq!(v[0], (10_000 - FFT_LEN) as f32);
        assert_eq!(s.read(&mut v, &mut b), 0, "nothing new");
    }

    #[test]
    fn sine_shows_at_its_level_and_margin_is_right() {
        let sr = 48_000.0;
        let n = FFT_LEN;
        // vocal: 2 kHz sine at -12 dBFS; beat: 2 kHz sine at -18 dBFS -> margin +6 dB
        let v: Vec<f32> = (0..n).map(|i| 0.251 * (std::f32::consts::TAU * 2000.0 * i as f32 / sr).sin()).collect();
        let b: Vec<f32> = (0..n).map(|i| 0.126 * (std::f32::consts::TAU * 2000.0 * i as f32 / sr).sin()).collect();
        let scope = Scope::default();
        let mut view = SpectrumView { test: None, ..Default::default() };
        feed(&mut view, &scope, &v, &b);
        let m = view.margin_db.expect("both audible");
        assert!((m - 6.0).abs() < 0.3, "margin {m}");
        // the band around 2 kHz shows the sine at its level
        let (i, peak) = view.vocal_db.iter().enumerate().fold((0, f32::MIN), |a, (i, &d)| if d > a.1 { (i, d) } else { a });
        assert!((view.freqs[i] / 2000.0).log2().abs() < 0.2, "peak at {} Hz", view.freqs[i]);
        assert!((peak + 12.0).abs() < 1.0, "peak {peak} dB, want -12");
        // far away from the sine there is (almost) nothing
        assert!(view.vocal_db[5] < -70.0);
    }

    #[test]
    fn silence_has_no_margin_and_goes_quiet() {
        let scope = Scope::default();
        let mut view = SpectrumView { test: None, ..Default::default() };
        let z = vec![0.0; FFT_LEN];
        feed(&mut view, &scope, &z, &z);
        assert!(view.margin_db.is_none());
        assert!(!view.update(&scope, 48_000.0));
    }
}

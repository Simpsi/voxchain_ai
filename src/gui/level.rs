//! Bottom left: input and output, meters, the level light, the beat check and Auto-Level.

use super::help::help_index;
use super::status::StatusKind;
use super::text::db_text;
use super::widgets::{bool_cell, cols, lcd_value, CELL_GAP, DETAIL_KNOB};
use super::{Panel, VoxGui};
use crate::theme::*;
use egui::{pos2, vec2, Align, Align2, Layout, Rect, RichText, Sense, Ui, UiBuilder};
use nice_plug::context::gui::ParamSetter;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// Live input level for the traffic light under the input meter. Only peaks are metered, so the
/// level is estimated from the peak envelope of active passages (a voice peaks about
/// `VOICE_CREST_DB` above its RMS there).
#[derive(Default)]
pub(super) struct LevelWatch {
    env_db: Option<f32>,
    /// seconds of active signal seen
    active_s: f32,
    /// seconds the estimate has been outside the good range
    outside_s: f32,
    /// input gain at the last update (the meter sits after it)
    gain_db: Option<f32>,
    last: Option<Instant>,
}

const VOICE_CREST_DB: f32 = 7.0;

/// Good active vocal level (dBFS RMS) and the target of a click on the light.
const LEVEL_RANGE: (f32, f32) = (-26.0, -10.0);

const LEVEL_TARGET: f32 = -18.0;

impl LevelWatch {
    fn update(&mut self, peak: f32, gain_db: f32) {
        let now = Instant::now();
        let dt = self.last.map(|l| (now - l).as_secs_f32()).unwrap_or(0.0).min(0.25);
        self.last = Some(now);
        // the meter sits after the input gain: follow knob changes right away
        if let (Some(g), Some(e)) = (self.gain_db, self.env_db.as_mut()) {
            *e += gain_db - g;
        }
        self.gain_db = Some(gain_db);
        let db = 20.0 * peak.max(1e-9).log10();
        let active = db > -55.0;
        if active {
            let k = 1.0 - (-dt / 2.0).exp();
            self.env_db = Some(match self.env_db {
                Some(e) => e + (db - e) * k,
                None => db,
            });
            self.active_s += dt;
        }
        match self.rms() {
            Some(r) if r < LEVEL_RANGE.0 || r > LEVEL_RANGE.1 => {
                if active {
                    self.outside_s += dt;
                }
            }
            _ => self.outside_s = 0.0,
        }
    }

    /// Estimated active RMS (dBFS), once a few seconds of signal came by.
    fn rms(&self) -> Option<f32> {
        self.env_db.filter(|_| self.active_s >= 3.0).map(|e| e - VOICE_CREST_DB)
    }

    /// The estimate while it has been out of range for a few seconds.
    fn warning(&self) -> Option<f32> {
        self.rms().filter(|_| self.outside_s >= 3.0)
    }
}

impl VoxGui {
    pub(super) fn bottom_bar(&mut self, ui: &mut Ui, setter: &ParamSetter, r: Rect) {
        let io = Rect::from_min_size(r.min, vec2(236.0, r.height()));
        let an = Rect::from_min_size(pos2(r.right() - 250.0, r.top()), vec2(250.0, r.height()));
        let sp = Rect::from_min_max(pos2(io.right() + 10.0, r.top()), pos2(an.left() - 10.0, r.bottom()));
        self.io_panel(ui, setter, io);
        let sr = self.shared.sample_rate.load(Ordering::Relaxed);
        let shared = self.shared.clone();
        self.spectrum.draw(ui, sp, &shared.scope, sr);
        self.analysis_panel(ui, setter, an);
    }

    /// Input and output gain, peak meters for input, output and the beat. Under the meters: the
    /// level light (input) and the beat check.
    fn io_panel(&mut self, ui: &mut Ui, setter: &ParamSetter, r: Rect) {
        let base = shell_at(ui.ctx().content_rect(), r.center());
        let painter = ui.painter().clone();
        plastic(&painter, r, 14.0, base);
        let p = self.params.clone();
        for (k, (param, label)) in [(&p.in_gain, "Input"), (&p.out_gain, "Output")].into_iter().enumerate() {
            let cell = Rect::from_center_size(pos2(r.left() + 43.0 + k as f32 * 70.0, r.center().y + 2.0), vec2(70.0, 54.0 + 5.0 + 31.0));
            ui.scope_builder(UiBuilder::new().max_rect(cell).layout(Layout::top_down(Align::Center)), |ui| {
                knob(ui, setter, param, label, true, 54.0, KnobLabel::Always);
            });
        }

        // Auto-Level under the Input knob: the current ride while on; click = settings
        let lr = Rect::from_center_size(pos2(r.left() + 43.0, r.center().y + 73.0), vec2(68.0, 20.0));
        let lvl_on = p.lvl_on.value();
        let text = if lvl_on { format!("{} dB", db_text(self.shared.lvl_ride.load(Ordering::Relaxed))) } else { "Auto".to_string() };
        let resp = ui
            .interact(lr, ui.scope_id().with("auto_level"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Auto-Level: hält die Stimme gleich laut, wie eine Hand am Fader.\nKlick: Einstellungen · Rechtsklick: an/aus");
        led_text_pill(&painter, lr, lvl_on, base, resp.hovered() || self.panel == Some(Panel::Level), &text);
        if resp.clicked() {
            self.toggle_panel(Panel::Level);
        }
        if resp.secondary_clicked() {
            setter.begin_set_parameter(&p.lvl_on);
            setter.set_parameter(&p.lvl_on, !lvl_on);
            setter.end_set_parameter(&p.lvl_on);
        }

        // the mic profile under the Output knob (it is the very first thing in the chain, but
        // there is no room left of the input)
        let mr = Rect::from_center_size(pos2(r.left() + 113.0, r.center().y + 73.0), vec2(64.0, 20.0));
        let resp = ui
            .interact(mr, ui.scope_id().with("mic_profile"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Mikro-Profil: gleicht dein Mikro und deinen Raum aus, bevor die Chain anfängt.\nKlick: einmessen und einstellen");
        led_text_pill(&painter, mr, p.mic_on.value(), base, resp.hovered() || self.panel == Some(Panel::Mic), "Mikro");
        if resp.clicked() {
            self.toggle_panel(Panel::Mic);
        }

        let sh = self.shared.clone();
        let (v_in, v_out, v_beat) = (sh.in_peak.load(Ordering::Relaxed), sh.out_peak.load(Ordering::Relaxed), sh.beat_peak.load(Ordering::Relaxed));
        let x0 = r.left() + 156.0;
        let meter = |k: usize| Rect::from_min_size(pos2(x0 + k as f32 * 26.0, r.center().y - 58.0), vec2(10.0, 100.0));
        for (k, (label, v)) in [("In", v_in), ("Out", v_out), ("Beat", v_beat)].into_iter().enumerate() {
            let mr = meter(k);
            lcd_meter(&painter, mr, v);
            painter.text(pos2(mr.center().x, mr.bottom() + 11.0), Align2::CENTER_CENTER, label, bold(10.5), TEXT_DIM);
        }

        // what actually arrives on the sidechain, so a broken FL routing can be told apart
        let mr = meter(2);
        let probe = sh.sidechain_probe.load(Ordering::Relaxed);
        let hover = Rect::from_min_max(pos2(mr.left() - 7.0, mr.top()), pos2(mr.right() + 9.0, mr.bottom() + 18.0));
        ui.interact(hover, ui.scope_id().with("beat_meter"), Sense::hover()).on_hover_ui(|ui| {
            ui.label(sidechain_tip(probe, v_beat));
        });
        if sh.playing.load(Ordering::Relaxed) && self.audio_alive() && v_beat < 1e-4 {
            self.beat_silent_since.get_or_insert_with(Instant::now);
        } else {
            self.beat_silent_since = None;
        }
        let no_beat = probe == nice_plug::SIDECHAIN_NOT_PASSED || probe == 0 || self.beat_silent_since.is_some_and(|t| t.elapsed() > Duration::from_secs(2));
        if no_beat {
            let rr = Rect::from_center_size(pos2(mr.center().x - 5.0, mr.bottom() + 31.0), vec2(40.0, 16.0));
            let resp = ui.interact(rr, ui.scope_id().with("beat_check"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            let resp = resp.on_hover_ui(|ui| {
                ui.label(sidechain_tip(probe, v_beat));
                ui.label(RichText::new("Klick: Anleitung").color(TEXT_FAINT));
            });
            painter.circle_filled(pos2(rr.left() + 4.0, rr.center().y), 3.5, CANDY);
            painter.text(pos2(rr.left() + 11.0, rr.center().y), Align2::LEFT_CENTER, "Beat?", bold(10.5), if resp.hovered() { CANDY_LIGHT } else { TEXT });
            if resp.clicked() {
                self.open_help(help_index("Beat verbinden"));
            }
        }

        // level light: the voice stays too quiet or too loud
        let gain = p.in_gain.value();
        self.level.update(v_in, gain);
        if let Some(rms) = self.level.warning() {
            let c = pos2(meter(0).center().x, meter(0).bottom() + 31.0);
            let target = (gain + (LEVEL_TARGET - rms)).clamp(-24.0, 24.0);
            let resp = ui
                .interact(Rect::from_center_size(c, vec2(18.0, 18.0)), ui.scope_id().with("level_light"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            let resp = resp.on_hover_ui(|ui| {
                let what = if rms < LEVEL_RANGE.0 { "zu leise" } else { "zu laut" };
                ui.label(format!("Stimme {what} (ca. {} dBFS)", format!("{rms:.0}").replace('-', "−")));
                ui.label(RichText::new(format!("Klick: Input auf {} dB (Ziel −18 dBFS)", db_text(target))).color(TEXT_FAINT));
            });
            painter.circle_filled(c, if resp.hovered() { 7.0 } else { 6.0 }, with_alpha(WARN, 0.28));
            painter.circle_filled(c, 3.5, WARN);
            if resp.clicked() {
                setter.begin_set_parameter(&p.in_gain);
                setter.set_parameter(&p.in_gain, target);
                setter.end_set_parameter(&p.in_gain);
                self.set_status(format!("Input-Gain auf {} dB gesetzt", db_text(target)), StatusKind::Ok);
            }
        }
    }

    /// Auto-Level settings, above the bottom bar next to its pill.
    pub(super) fn level_window(&mut self, ctx: &egui::Context, setter: &ParamSetter) {
        let mut open = true;
        let p = self.params.clone();
        let ride = self.shared.lvl_ride.load(Ordering::Relaxed);
        let s = ctx.content_rect();
        let w = cols(4) + 2.0;
        egui::Window::new("Auto-Level")
            .id(egui::Id::unique("auto_level"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            // bottom edge just above the bottom bar (it starts 506 below the top)
            .anchor(Align2::LEFT_BOTTOM, vec2(16.0, -(s.height() - 500.0).max(0.0)))
            .default_width(w)
            .show(ctx, |ui| {
                ui.set_width(w);
                let on = p.lvl_on.value();
                ui.horizontal(|ui| {
                    switch(ui, setter, &p.lvl_on, vec2(34.0, 22.0));
                    ui.label(RichText::new(if on { "An" } else { "Aus" }).color(TEXT_DIM));
                    if on {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            lcd_value(ui, &format!("{} dB", db_text(ride)))
                                .on_hover_text("So weit hebt Auto-Level die Stimme gerade an (+) oder senkt sie ab (−).");
                        });
                    }
                });
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(CELL_GAP, 10.0);
                    knob(ui, setter, &p.lvl_target, "Ziel", on, DETAIL_KNOB, KnobLabel::Always).on_hover_text("Auf diese Lautstärke (RMS) wird die Stimme gefahren. −18 dB passt meist.");
                    knob(ui, setter, &p.lvl_range, "Bereich", on, DETAIL_KNOB, KnobLabel::Always).on_hover_text("So weit darf Auto-Level höchstens anheben oder absenken.");
                    bool_cell(ui, setter, &p.lvl_fast, "Schnell").on_hover_text("Reagiert schneller (20 statt 6 dB/s), für sehr wechselhafte Takes.");
                    knob(ui, setter, &p.lvl_beat, "Folgt Beat", on, DETAIL_KNOB, KnobLabel::Always)
                        .on_hover_text("Folgt dem Beat: Wird der Beat lauter (Hook, Drop), geht die Stimme mit.");
                });
            });
        if !open {
            self.panel = None;
        }
    }
}

/// Tooltip for the beat meter: whether the host delivers the sidechain and whether a beat arrives.
/// `probe` is this instance's `Shared::sidechain_probe`.
fn sidechain_tip(probe: i32, peak: f32) -> String {
    const FIX: &str = "Im FL-Plugin-Fenster (Zahnrad oben links) › Processing: „Process inactive inputs and outputs“ einschalten.";
    match probe {
        nice_plug::SIDECHAIN_UNKNOWN => "Beat am Sidechain-Eingang".to_string(),
        nice_plug::SIDECHAIN_NOT_PASSED => format!("FL gibt den Sidechain-Eingang gerade nicht an VoxChain weiter. {FIX}"),
        0 => format!("FL meldet den Sidechain-Eingang, schickt aber kein Audio. {FIX}"),
        _ if peak > 0.001 => format!("Sidechain verbunden, der Beat kommt an ({:.0} dB).", nice_plug::util::gain_to_db(peak)).replace('-', "−"),
        _ => "Sidechain verbunden, aber still. Beat-Spur anwählen, unten an der Vocal-Spur den Pfeil rechtsklicken › „Sidechain to this track“, dann unter Processing bei „Beat (Sidechain)“ die Nummer wählen.".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feeds `secs` of frames at 30 fps with a peak level of `peak_db` after `gain_db` input gain.
    fn feed(w: &mut LevelWatch, peak_db: f32, gain_db: f32, secs: f32) {
        for _ in 0..(secs * 30.0) as usize {
            w.last = Some(Instant::now() - Duration::from_millis(33));
            w.update(10f32.powf(peak_db / 20.0), gain_db);
        }
    }

    #[test]
    fn level_light_waits_and_follows_the_input_knob() {
        let mut w = LevelWatch::default();
        // peaks around -38 dBFS: a voice far too quiet
        feed(&mut w, -38.0, 0.0, 2.0);
        assert!(w.warning().is_none(), "not after two seconds");
        feed(&mut w, -38.0, 0.0, 5.0);
        let rms = w.warning().expect("too quiet for a while");
        assert!((rms - (-38.0 - VOICE_CREST_DB)).abs() < 0.5, "rms {rms}");
        // a click sets the gain for -18 dBFS: the meter (after the gain) follows, the light goes out
        let gain = LEVEL_TARGET - rms;
        feed(&mut w, -38.0 + gain, gain, 0.1);
        assert!(w.warning().is_none());
        assert!((w.rms().unwrap() - LEVEL_TARGET).abs() < 0.5);
        // silence is not "too quiet"
        let mut s = LevelWatch::default();
        feed(&mut s, -90.0, 0.0, 10.0);
        assert!(s.warning().is_none());
    }
}

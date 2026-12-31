//! The mic profile: measuring, comparing, the saved one.

use super::status::StatusKind;
use super::VoxGui;
use crate::ai::{Config, MicProfile};
use crate::mic::{self, MicCurve};
use crate::theme::*;
use egui::{pos2, vec2, Align2, RichText, Sense, Ui};
use nice_plug::context::gui::ParamSetter;
use nice_plug::prelude::FloatParam;

impl VoxGui {
    /// Puts a mic profile into this instance.
    fn apply_mic(&self, setter: &ParamSetter, m: &MicCurve) {
        let p = &self.params;
        let m = m.sanitized();
        let set = |param: &FloatParam, v: f32| {
            setter.begin_set_parameter(param);
            setter.set_parameter(param, v);
            setter.end_set_parameter(param);
        };
        set(&p.mic_gain, m.gain_db);
        set(&p.mic_hpf, m.hpf_hz);
        for (param, v) in p.mic_eq().into_iter().zip(m.eq_db) {
            set(param, v);
        }
        set(&p.mic_gate, m.gate_db);
        setter.begin_set_parameter(&p.mic_on);
        setter.set_parameter(&p.mic_on, m.on);
        setter.end_set_parameter(&p.mic_on);
    }

    /// The mic profile: on/off, its curve, measuring, the saved one.
    pub(super) fn mic_window(&mut self, ctx: &egui::Context, setter: &ParamSetter) {
        let mut open = true;
        let now = self.params.mic();
        let busy = self.analysis_busy();
        let measured = self.params.ai.read().analysis.as_ref().map(mic::measure).unwrap_or(Err("Erst mit Gesang analysieren."));
        let saved = self.config.mic_profile.clone();
        // the parameters round a little
        let same = |a: &MicCurve, b: &MicCurve| {
            let near = |x: f32, y: f32| (x - y).abs() < 0.11;
            near(a.gain_db, b.gain_db) && near(a.hpf_hz, b.hpf_hz) && near(a.gate_db, b.gate_db) && a.eq_db.iter().zip(b.eq_db).all(|(x, y)| near(*x, y))
        };
        let saved_here = saved.as_ref().is_some_and(|s| same(&s.curve, &now));
        let up_to_date = measured.as_ref().is_ok_and(|m| same(m, &now));
        let (mut switch_to, mut save, mut load, mut delete) = (None, false, false, false);
        let s = ctx.content_rect();
        egui::Window::new("Mikro-Profil")
            .id(egui::Id::unique("mic_profile"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::LEFT_BOTTOM, vec2(16.0, -(s.height() - 500.0).max(0.0)))
            .show(ctx, |ui| {
                ui.set_width(430.0);
                if now.is_flat() {
                    ui.label(RichText::new("Einmal einmessen, dann bekommt jedes Preset eine ausgeglichene Stimme:").color(TEXT));
                    ui.add_space(4.0);
                    for t in [
                        "1.  „Analysieren“ drücken und 20 Sekunden trockene Vocals abspielen (ohne andere Effekte davor).",
                        "2.  Hier „Einmessen“ drücken.",
                    ] {
                        ui.label(RichText::new(t).color(TEXT_DIM));
                    }
                } else {
                    ui.horizontal(|ui| {
                        let (r, resp) = ui.allocate_exact_size(vec2(92.0, 24.0), Sense::click());
                        led_text_pill(ui.painter(), r, now.on, WINDOW, resp.hovered(), if now.on { "An" } else { "Aus" });
                        if resp.on_hover_text("Zum Vergleichen aus- und anschalten").clicked() && !busy {
                            switch_to = Some(!now.on);
                        }
                        ui.label(RichText::new("läuft vor der ganzen Chain").color(TEXT_DIM));
                    });
                    ui.add_space(6.0);
                    mic_curve(ui, &now);
                    ui.add_space(4.0);
                    ui.label(RichText::new(mic::describe(&now)).color(TEXT));
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let ok = measured.is_ok() && !busy && !up_to_date;
                    if button_sized(ui, if now.is_flat() { "Einmessen" } else { "Neu einmessen" }, Btn::Primary, ok, 130.0, 30.0)
                        .on_hover_text("Aus der letzten Analyse. Wird gespeichert und gilt für jedes neue VoxChain.")
                        .clicked()
                        && ok
                    {
                        save = true;
                    }
                    if let Some(p) = &saved {
                        if !saved_here && button_sized(ui, "Gespeichertes laden", Btn::Secondary, !busy, 130.0, 30.0).on_hover_text(format!("Vom {}", p.date())).clicked() && !busy {
                            load = true;
                        }
                        if button_sized(ui, "Löschen", Btn::Secondary, !busy, 80.0, 30.0).on_hover_text("Profil vergessen und hier ausschalten. Andere Projekte behalten ihres.").clicked() && !busy {
                            delete = true;
                        }
                    }
                });
                ui.add_space(4.0);
                let note = match (&measured, &saved) {
                    _ if busy => "Analyse läuft …".to_string(),
                    (_, Some(p)) if saved_here => format!("Gespeichert am {}. Neue VoxChains starten damit, alte Projekte bleiben, wie sie sind.", p.date()),
                    (Err(e), _) => e.to_string(),
                    (Ok(_), Some(p)) => format!("Gespeichert ist ein Profil vom {}.", p.date()),
                    (Ok(_), None) => "Die Analyse ist da, du kannst einmessen.".to_string(),
                };
                ui.label(RichText::new(note).font(body(12.0)).color(TEXT_FAINT));
            });
        if let Some(on) = switch_to {
            self.apply_mic(setter, &MicCurve { on, ..now });
        }
        if load {
            if let Some(p) = &saved {
                self.apply_mic(setter, &MicCurve { on: true, ..p.curve });
                self.set_status("✔ Mikro-Profil geladen", StatusKind::Ok);
            }
        }
        if save {
            if let Ok(m) = measured {
                self.apply_mic(setter, &m);
                // the profile brings the voice to its level: the knob would come on top
                let g = &self.params.in_gain;
                if g.value().abs() > 0.05 {
                    setter.begin_set_parameter(g);
                    setter.set_parameter(g, 0.0);
                    setter.end_set_parameter(g);
                }
                let profile = MicProfile::new(m);
                match self.save_config(vec![Box::new(move |c: &mut Config| c.mic_profile = Some(profile))]) {
                    Ok(()) => self.set_status("✔ Mikro eingemessen, gilt für jedes neue VoxChain", StatusKind::Ok),
                    Err(e) => self.set_status(format!("Mikro-Profil läuft hier, ließ sich aber nicht speichern: {e}"), StatusKind::Err),
                }
            }
        }
        if delete {
            self.apply_mic(setter, &MicCurve::default());
            match self.save_config(vec![Box::new(|c: &mut Config| c.mic_profile = None)]) {
                Ok(()) => self.set_status("Mikro-Profil gelöscht", StatusKind::Info),
                Err(e) => self.set_status(format!("Nicht gelöscht: {e}"), StatusKind::Err),
            }
        }
        if !open {
            self.panel = None;
        }
    }
}

/// The EQ of the mic profile on a small display, 40 Hz to 18 kHz, ±8 dB.
fn mic_curve(ui: &mut Ui, m: &MicCurve) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 96.0), Sense::hover());
    let painter = ui.painter_at(r);
    painter.rect_filled(r, 6.0, LCD);
    let x_of = |f: f32| r.left() + 6.0 + (r.width() - 12.0) * (f / 40.0).ln() / (18_000.0f32 / 40.0).ln();
    let y_of = |db: f32| r.center().y - 4.0 - db.clamp(-8.0, 8.0) / 8.0 * (r.height() * 0.5 - 12.0);
    painter.hline(r.x_range(), y_of(0.0), egui::Stroke::new(1.0, LCD_FAINT));
    for (f, label) in [(100.0, "100"), (300.0, "300"), (1000.0, "1k"), (3000.0, "3k"), (10_000.0, "10k")] {
        painter.vline(x_of(f), r.y_range(), egui::Stroke::new(1.0, LCD_LINE));
        painter.text(pos2(x_of(f), r.bottom() - 7.0), Align2::CENTER_CENTER, label, lcd_font(14.0), LCD_DIM);
    }
    let n = 110;
    let pts: Vec<egui::Pos2> = (0..=n)
        .map(|i| {
            let f = 40.0 * (18_000.0f32 / 40.0).powf(i as f32 / n as f32);
            pos2(x_of(f), y_of(m.response_db(f)))
        })
        .collect();
    painter.add(egui::Shape::line(pts, egui::Stroke::new(2.0, if m.on { LCD_INK } else { LCD_FAINT })));
}

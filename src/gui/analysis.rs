//! Bottom right: the analysis with its three results, and the tips that come out of it.

use super::status::StatusKind;
use super::text::{db_text, key_text, sung_root, tuning_note};
use super::{Panel, VoxGui};
use crate::ai::{AiMode, BEAT_FIT_PROMPT};
use crate::check::{self, Tip};
use crate::mic;
use crate::model::{ranges, Key, Scale, Settings};
use crate::theme::*;
use crate::{ANALYSIS_NONE, ANALYSIS_START, ANALYSIS_STOP};
use egui::{pos2, vec2, Align, Align2, Layout, Rect, RichText, Sense, Stroke, Ui, UiBuilder};
use nice_plug::context::gui::ParamSetter;
use std::sync::atomic::Ordering;
use std::time::Instant;

impl VoxGui {
    pub(super) fn poll_analysis(&mut self) {
        // the audio thread hands over plain data; the allocating result is built here
        let res = self.shared.analysis_result.lock().take().map(|s| s.to_result());
        if let Some(mut r) = res {
            r.mic = self.params.mic();
            self.analysis_started = None;
            match (r.vocal_present, r.beat.is_some()) {
                (false, false) => {
                    self.set_status("Nichts erkannt – Play drücken, während Vocals laufen.", StatusKind::Err);
                }
                (true, false) if r.sidechain_corr > 0.998 => {
                    self.set_status_more(
                        format!("✔ Vocals analysiert ({:.0} s), ohne Beat", r.active_seconds),
                        format!("Vocals analysiert ({:.0} s). Am Sidechain hängt kein Beat, dort kommt nur deine Stimme an. Für Tipps und Mikro-Profil reicht das. Mit Beat: Hilfe › „Beat verbinden“.", r.active_seconds),
                        StatusKind::Ok,
                    );
                    self.params.ai.write().analysis = Some(r);
                }
                (true, false) => {
                    self.set_status_more(
                        format!("Vocals analysiert ({:.0} s), aber kein Beat", r.active_seconds),
                        format!(
                            "Vocals analysiert ({:.0} s). Am Sidechain kam kein Beat an. Die Maus auf dem Beat-Balken zeigt, woran es liegt; Anleitung: Hilfe › „Beat verbinden“.",
                            r.active_seconds
                        ),
                        StatusKind::Warn,
                    );
                    self.params.ai.write().analysis = Some(r);
                }
                (false, true) => {
                    self.set_status("✔ Beat analysiert (ohne Gesang)", StatusKind::Ok);
                    self.params.ai.write().analysis = Some(r);
                }
                (true, true) if r.beat_in_vocal() => {
                    // a dry vocal and a beat are nearly independent; this much in common means a
                    // routing mistake, and the vocal numbers then describe the mix
                    self.set_status_more(
                        "Beat läuft auch über die Vocal-Spur",
                        "Vocal-Spur und Beat klingen fast gleich: Der Beat läuft wohl auch über die Vocal-Spur. Beat-Spur anwählen, Regler unter der Vocal-Spur auf 0 % (nur Sidechain).",
                        StatusKind::Err,
                    );
                    self.params.ai.write().analysis = Some(r);
                }
                (true, true) => {
                    self.set_status(format!("✔ Vocals + Beat analysiert ({:.0} s)", r.active_seconds), StatusKind::Ok);
                    self.params.ai.write().analysis = Some(r);
                }
            }
        }
    }

    /// An analysis is running or about to start.
    pub(super) fn analysis_busy(&self) -> bool {
        self.shared.analysis_running.load(Ordering::Relaxed)
            || self.shared.analysis_cmd.load(Ordering::Relaxed) == ANALYSIS_START
            || self.analysis_started.is_some_and(|t| t.elapsed().as_millis() < 300)
    }

    /// Analyse key, the three results on an LCD (each clickable), "An den Beat anpassen".
    pub(super) fn analysis_panel(&mut self, ui: &mut Ui, setter: &ParamSetter, r: Rect) {
        let base = shell_at(ui.ctx().content_rect(), r.center());
        let painter = ui.painter().clone();
        plastic(&painter, r, 14.0, base);
        let inner = r.shrink(12.0);
        let running = self.analysis_busy();
        // FL is not running VoxChain (track off or bypassed, smart disable): nothing would move
        let waiting = running && !self.audio_alive();
        let top = Rect::from_min_size(inner.min, vec2(inner.width(), 37.0));
        ui.scope_builder(UiBuilder::new().max_rect(top), |ui| {
            if running {
                if button_sized(ui, "Stop", Btn::Special, true, inner.width(), 34.0).clicked() {
                    self.stop_analysis(waiting);
                }
                return;
            }
            let heard = self.params.ai.read().analysis.as_ref().is_some_and(|a| a.vocal_present);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let tips_w = if heard { 84.0 } else { 0.0 };
                let w = inner.width() - if heard { tips_w + 6.0 } else { 0.0 };
                if button_sized(ui, "Analysieren", Btn::Special, true, w, 34.0)
                    .on_hover_text("Starten, dann den Song in FL abspielen (bis 30 s)")
                    .clicked()
                {
                    self.shared.analysis_cmd.store(ANALYSIS_START, Ordering::Release);
                    self.analysis_started = Some(Instant::now());
                    self.status = None;
                    if self.panel == Some(Panel::Tips) {
                        self.panel = None;
                    }
                }
                if heard {
                    let n = self.tips().len();
                    let kind = if n == 0 { Btn::Secondary } else { Btn::Primary };
                    let label = match n {
                        0 => "Passt".to_string(),
                        1 => "1 Tipp".to_string(),
                        n => format!("{n} Tipps"),
                    };
                    if button_sized(ui, &label, kind, true, tips_w, 34.0).on_hover_text("Was an deiner Stimme auffällt und wie du es behebst, ohne KI").clicked() {
                        self.toggle_panel(Panel::Tips);
                    }
                }
            });
        });
        let bottom = Rect::from_min_size(pos2(inner.left(), inner.bottom() - 37.0), vec2(inner.width(), 37.0));
        let lr = Rect::from_min_max(pos2(inner.left(), top.bottom() + 6.0), pos2(inner.right(), bottom.top() - 6.0));
        lcd(&painter, lr, 8.0, 2.0);
        let view = self.analysis_view();
        if running {
            self.analysis_progress(&painter, lr, waiting);
        } else {
            self.analysis_rows(ui, setter, lr, &view);
        }
        let has_beat = view.has_beat;
        let job_running = self.job.is_running();
        ui.scope_builder(UiBuilder::new().max_rect(bottom), |ui| {
            let tip = if !has_beat {
                "Erst mit verbundenem Beat analysieren"
            } else if self.config.mode == AiMode::App {
                "Kopiert einen Prompt für die Claude-App: Pegel, Präsenz, Tonart und Raum passend zum Beat"
            } else {
                "Die KI passt Pegel, Präsenz, Tonart und Raum an den Beat an"
            };
            if button_sized(ui, "An den Beat anpassen", Btn::Primary, has_beat && !job_running, inner.width(), 34.0)
                .on_hover_text(tip)
                .clicked()
            {
                // the prompt line keeps what the user is typing
                if self.config.mode == AiMode::App {
                    self.copy_app_prompt(BEAT_FIT_PROMPT.to_string());
                } else {
                    self.generate(BEAT_FIT_PROMPT.to_string());
                }
            }
        });
    }

    /// Tips for the analysed voice at the current settings.
    fn tips(&self) -> Vec<Tip> {
        let s = self.live_settings();
        self.params.ai.read().analysis.as_ref().map(|a| check::tips(a, &s, &self.params.mic())).unwrap_or_default()
    }

    /// The tips without the AI: what stands out in the voice, each with its fix.
    pub(super) fn tips_window(&mut self, ctx: &egui::Context, setter: &ParamSetter) {
        let tips = self.tips();
        let mut open = true;
        let mut apply: Option<(String, Settings)> = None;
        let mic_on = self.params.mic_on.value();
        let mut open_mic = false;
        egui::Window::new("Stimme geprüft")
            .id(egui::Id::unique("tips"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_TOP, vec2(0.0, 120.0))
            .show(ctx, |ui| {
                ui.set_width(500.0);
                if tips.is_empty() {
                    ui.label(RichText::new("Passt! An deiner Stimme fällt gerade nichts auf.").font(bold(14.0)).color(TEXT));
                }
                for (i, t) in tips.iter().enumerate() {
                    if i > 0 {
                        ui.separator();
                    }
                    ui.horizontal(|ui| {
                        ui.allocate_ui_with_layout(vec2(340.0, 20.0), Layout::top_down(Align::Min), |ui| {
                            ui.set_width(340.0);
                            ui.label(RichText::new(&t.title).font(bold(14.0)).color(TEXT));
                            ui.label(RichText::new(&t.text).color(TEXT_DIM));
                        });
                        if let Some((label, s)) = &t.fix {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if button_sized(ui, label, Btn::Primary, true, 140.0, 30.0).on_hover_text("Übernehmen. Der Pfeil neben A/B nimmt es zurück.").clicked() {
                                    apply = Some((format!("Übernommen: {label}"), *s));
                                }
                            });
                        }
                    });
                }
                ui.add_space(6.0);
                if !mic_on && !tips.is_empty() && button_sized(ui, "Lieber einmal für immer: Mikro-Profil …", Btn::Chip, true, 0.0, 24.0).on_hover_text("Gleicht dein Mikro vor der Chain aus, Presets ändern daran nichts.").clicked() {
                    open_mic = true;
                }
                ui.label(RichText::new("Aus der letzten Analyse, verglichen mit einer durchschnittlichen Stimme. Dein Ohr entscheidet.").font(body(12.0)).color(TEXT_FAINT));
            });
        if let Some((what, s)) = apply {
            // an own step to undo; the chain keeps its name and counts as changed
            let before = self.snap();
            let base = self.baseline();
            self.push_undo(before);
            self.redo.clear();
            self.apply_settings(setter, &s);
            if let Some(a) = self.applied.as_mut() {
                a.base = base;
            }
            self.set_status(format!("✔ {what}"), StatusKind::Ok);
        }
        if !open {
            self.panel = None;
        }
        if open_mic {
            self.toggle_panel(Panel::Mic);
        }
    }

    fn stop_analysis(&mut self, waiting: bool) {
        if !waiting {
            self.shared.analysis_cmd.store(ANALYSIS_STOP, Ordering::Release);
            return;
        }
        // FL doesn't call VoxChain, so nothing reads the command: a start that never happened is
        // dropped, a running analysis stops (and reports) when FL runs VoxChain again
        if self.shared.analysis_cmd.compare_exchange(ANALYSIS_START, ANALYSIS_NONE, Ordering::AcqRel, Ordering::Relaxed).is_err() {
            self.shared.analysis_cmd.store(ANALYSIS_STOP, Ordering::Release);
        }
        self.shared.analysis_running.store(false, Ordering::Relaxed);
        self.analysis_started = None;
    }

    /// What the analysis display needs, read under the lock (the whole result is large).
    fn analysis_view(&self) -> AnalysisView {
        let ai = self.params.ai.read();
        let Some(a) = ai.analysis.as_ref().map(|a| mic::as_if(a, &self.params.mic())) else {
            return AnalysisView::default();
        };
        let mode = |minor: bool| if minor { Scale::Minor } else { Scale::Major };
        let key = match &a.beat {
            Some(b) if b.key_root.is_some() && b.key_confidence >= 0.3 => {
                Some((b.key_root.unwrap_or(0), a.beat_scale.unwrap_or(mode(b.key_minor.unwrap_or(false))), "Beat"))
            }
            _ => match (a.key_root, a.key_minor) {
                (Some(r), Some(m)) => Some((r, a.key_scale.unwrap_or(mode(m)), "Stimme")),
                _ => None,
            },
        };
        // the beat's tuning comes with a key taken from the beat
        let tuning = matches!(key, Some((_, _, "Beat"))).then(|| ranges::TUNE_REF.clamp(a.beat_tuning_cents.round()));
        let vocal = a.vocal_present.then(|| (a.active_rms_db, (a.input_gain_db + (-18.0 - a.active_rms_db)).clamp(-24.0, 24.0)));
        let fit = a.fit.as_ref().filter(|_| a.beat.is_some()).map(|f| {
            let m = f.presence_margin_db();
            (m, (f.output_gain_db + (4.0 - m)).clamp(-24.0, 12.0))
        });
        AnalysisView { key, tuning, vocal, fit, has_beat: a.beat.is_some() }
    }

    fn analysis_progress(&self, painter: &egui::Painter, lr: Rect, waiting: bool) {
        let sh = &self.shared;
        let prog = sh.analysis_progress.load(Ordering::Relaxed);
        let vs = sh.analysis_seconds.load(Ordering::Relaxed);
        let bs = sh.analysis_beat_seconds.load(Ordering::Relaxed);
        let playing = sh.playing.load(Ordering::Relaxed);
        let area = lr.shrink2(vec2(10.0, 4.0));
        let row_h = area.height() / 3.0;
        for (i, (l, v)) in [("Stimme", vs), ("Beat", bs)].into_iter().enumerate() {
            let y = area.top() + (i as f32 + 0.5) * row_h;
            painter.text(pos2(area.left(), y), Align2::LEFT_CENTER, l, lcd_font(19.0), LCD_DIM);
            painter.text(pos2(area.right(), y), Align2::RIGHT_CENTER, format!("{v:.0} s"), lcd_font(19.0), LCD_INK);
        }
        let y = area.top() + 2.5 * row_h;
        if waiting {
            let t = "Warte auf FL – Play drücken";
            let size = fit_size(painter, t, lcd_font(19.0), area.width(), 19.0, 12.0);
            painter.text(pos2(area.center().x, y), Align2::CENTER_CENTER, t, lcd_font(size), LCD_INK);
        } else if !playing && vs < 1.0 && bs < 1.0 {
            painter.text(pos2(area.center().x, y), Align2::CENTER_CENTER, "Play in FL drücken", lcd_font(19.0), LCD_INK);
        } else {
            let bar = Rect::from_center_size(pos2(area.center().x, y), vec2(area.width(), 10.0));
            painter.rect_stroke(bar, egui::CornerRadius::same(2), Stroke::new(1.5, LCD_INK), egui::StrokeKind::Inside);
            let fill = Rect::from_min_size(bar.min + vec2(3.0, 3.0), vec2((bar.width() - 6.0) * prog.clamp(0.0, 1.0), bar.height() - 6.0));
            painter.rect_filled(fill, egui::CornerRadius::same(1), LCD_INK);
        }
    }

    /// Key, vocal level and "over the beat"; a click on a row applies it.
    fn analysis_rows(&mut self, ui: &mut Ui, setter: &ParamSetter, lr: Rect, v: &AnalysisView) {
        let painter = ui.painter().clone();
        let area = lr.shrink2(vec2(10.0, 4.0));
        let row_h = area.height() / 3.0;
        let dash = || "–".to_string();
        let rows: [(&str, String, Option<String>); 3] = [
            (
                "Tonart",
                v.key.map(|(r, s, _)| key_text(r, s)).unwrap_or_else(dash),
                v.key.map(|(r, s, src)| format!("Klick: Tune auf {}{} stellen (erkannt aus: {src})", key_text(r, s), tuning_note(v.tuning))),
            ),
            (
                "Stimme",
                v.vocal.map(|(rms, _)| format!("{rms:.0} dB").replace('-', "−")).unwrap_or_else(dash),
                v.vocal.map(|(_, t)| format!("Klick: Input-Gain auf {} dB (Ziel −18 dBFS)", db_text(t))),
            ),
            (
                // the average of the analysed take; the spectrum shows the live value
                "Ø über Beat",
                v.fit.map(|(m, _)| format!("{} dB", db_text(m))).unwrap_or_else(dash),
                v.fit.map(|_| "Mittelwert der Analyse (das Spektrum zeigt ihn live) · Klick: Output so setzen, dass die Stimme ca. 4 dB über dem Beat liegt".to_string()),
            ),
        ];
        let mut clicked: Option<usize> = None;
        for (i, (label, value, tip)) in rows.iter().enumerate() {
            let rr = Rect::from_min_size(pos2(area.left() - 5.0, area.top() + i as f32 * row_h), vec2(area.width() + 10.0, row_h));
            let resp = ui.interact(rr, ui.scope_id().with(("analysis_row", i)), if tip.is_some() { Sense::click() } else { Sense::hover() });
            let resp = if tip.is_some() { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp };
            if tip.is_some() && resp.hovered() {
                painter.rect_filled(rr, egui::CornerRadius::same(3), with_alpha(LCD_INK, 0.10));
            }
            painter.text(pos2(area.left(), rr.center().y), Align2::LEFT_CENTER, *label, lcd_font(19.0), LCD_DIM);
            painter.text(pos2(area.right(), rr.center().y), Align2::RIGHT_CENTER, value, lcd_font(19.0), if tip.is_some() { LCD_INK } else { LCD_FAINT });
            if let Some(t) = tip {
                if resp.on_hover_text(t.as_str()).clicked() {
                    clicked = Some(i);
                }
            }
        }
        let Some(i) = clicked else {
            return;
        };
        let p = self.params.clone();
        match i {
            0 => {
                if let Some((beat, scale, _)) = v.key {
                    // Pitch moves the voice after Tune: set the key that has to be sung
                    let pitch = p.tune_pitch.value().round() as i32;
                    let root = sung_root(beat, pitch);
                    setter.begin_set_parameter(&p.tune_key);
                    setter.set_parameter(&p.tune_key, Key::from_index(root % 12));
                    setter.end_set_parameter(&p.tune_key);
                    setter.begin_set_parameter(&p.tune_scale);
                    setter.set_parameter(&p.tune_scale, scale);
                    setter.end_set_parameter(&p.tune_scale);
                    if let Some(c) = v.tuning {
                        setter.begin_set_parameter(&p.tune_ref);
                        setter.set_parameter(&p.tune_ref, c);
                        setter.end_set_parameter(&p.tune_ref);
                    }
                    self.set_status(format!(
                            "Tune: {}{}{}",
                            key_text(root, scale),
                            if root != beat % 12 { format!(" (Pitch {pitch:+})") } else { String::new() },
                            tuning_note(v.tuning)
                        ), StatusKind::Ok);
                }
            }
            1 => {
                if let Some((_, target)) = v.vocal {
                    setter.begin_set_parameter(&p.in_gain);
                    setter.set_parameter(&p.in_gain, target);
                    setter.end_set_parameter(&p.in_gain);
                    self.set_status(format!("Input-Gain auf {} dB gesetzt", db_text(target)), StatusKind::Ok);
                }
            }
            _ => {
                if let Some((_, new_out)) = v.fit {
                    setter.begin_set_parameter(&p.out_gain);
                    setter.set_parameter(&p.out_gain, new_out);
                    setter.end_set_parameter(&p.out_gain);
                    self.set_status(format!("Output-Gain auf {} dB gesetzt", db_text(new_out)), StatusKind::Ok);
                }
            }
        }
    }
}

/// What the analysis display needs (see `VoxGui::analysis_view`).
#[derive(Default)]
struct AnalysisView {
    /// root, scale, where it was detected
    key: Option<(usize, Scale, &'static str)>,
    /// the beat's tuning for Tune's reference (whole cents; with a key from the beat)
    tuning: Option<f32>,
    /// active vocal RMS (dBFS) and the input gain that lands it at −18 dBFS
    vocal: Option<(f32, f32)>,
    /// voice over the beat (dB) and the output gain for +4 dB
    fit: Option<(f32, f32)>,
    has_beat: bool,
}

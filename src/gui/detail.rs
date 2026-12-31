//! The settings window of a module.

use super::rack::Module;
use super::text::{beats_text, bits_text, cents_text, db_text, pan_text, semi_text, tone_text};
use super::widgets::{bool_cell, cell_control, cell_label, cols, enum_select, grid_cell, lcd_value, row_tag, CELL_GAP, DETAIL_KNOB};
use super::VoxGui;
use crate::dsp::analyzer::note_name;
use crate::model::{FxType, SatType, Scale};
use crate::params::VoxParams;
use crate::theme::*;
use crate::Shared;
use egui::{vec2, Align, Align2, Layout, RichText, Sense, Ui};
use nice_plug::context::gui::ParamSetter;
use std::sync::atomic::Ordering;

impl VoxGui {
    /// All settings of one module.
    pub(super) fn detail_window(&mut self, ctx: &egui::Context, setter: &ParamSetter, m: Module) {
        let mut open = true;
        let p = self.params.clone();
        let info = self.detail_info(m);
        // 2 more than needed, so rounding never wraps a row
        let w = cols(detail_cols(m)) + 2.0;
        egui::Window::new(m.title())
            .id(egui::Id::unique(("module_detail", m as u8)))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_TOP, vec2(0.0, 176.0))
            .default_width(w)
            .show(ctx, |ui| {
                ui.set_width(w);
                let on = m.on_param(&p).value();
                if m == Module::Fx {
                    fx_section(ui, setter, &p);
                    return;
                }
                ui.horizontal(|ui| {
                    switch(ui, setter, m.on_param(&p), vec2(34.0, 22.0));
                    ui.label(RichText::new(if on { "An" } else { "Aus" }).color(TEXT_DIM));
                    if let Some(info) = &info {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            lcd_value(ui, info);
                        });
                    }
                });
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(CELL_GAP, 10.0);
                    detail_controls(ui, setter, &p, m, on);
                });
                if m == Module::Double {
                    stack_section(ui, setter, &p);
                }
                if m == Module::Tone {
                    smooth_section(ui, setter, &p, &self.shared);
                }
            });
        if !open {
            self.panel = None;
        }
    }

    fn detail_info(&self, m: Module) -> Option<String> {
        match m {
            Module::Tune if self.params.tune_on.value() && self.shared.tune_voiced.load(Ordering::Relaxed) => {
                let n = self.shared.tune_note.load(Ordering::Relaxed);
                let c = self.shared.tune_cents.load(Ordering::Relaxed);
                Some(format!("{}  {:+.0} ct", note_name(n), c))
            }
            Module::Delay => self.module_tag(m),
            _ => None,
        }
    }
}

/// Every setting of one module, for its window.
fn detail_controls(ui: &mut Ui, setter: &ParamSetter, p: &VoxParams, m: Module, on: bool) {
    macro_rules! kn {
        ($param:expr, $label:expr) => {
            knob(ui, setter, &$param, $label, on, DETAIL_KNOB, KnobLabel::Always);
        };
    }
    match m {
        Module::Gate => {
            kn!(p.gate_thresh, "Threshold");
            kn!(p.gate_range, "Range");
            kn!(p.gate_attack, "Attack");
            kn!(p.gate_hold, "Hold");
            kn!(p.gate_release, "Release");
            knob(ui, setter, &p.gate_breath, "De-Breath", on, DETAIL_KNOB, KnobLabel::Always)
                .on_hover_text("Macht Atmer zwischen den Phrasen leiser (bis 24 dB). 0 = aus.");
        }
        Module::Tune => {
            enum_select(ui, setter, &p.tune_key, "Tonart");
            enum_select(ui, setter, &p.tune_scale, "Skala");
            knob_with(ui, setter, &p.tune_ref, "Stimmton", on, DETAIL_KNOB, KnobLabel::Always, Some(&cents_text))
                .on_hover_text("Stimmung in Cent gegenüber A = 440 Hz, für Beats, die etwas höher oder tiefer gestimmt sind. Klick auf „Tonart“ in der Analyse setzt ihn.");
            kn!(p.tune_speed, "Speed");
            kn!(p.tune_amount, "Amount");
            ui.end_row();
            knob(ui, setter, &p.tune_humanize, "Humanize", on, DETAIL_KNOB, KnobLabel::Always)
                .on_hover_text("Gehaltene Töne werden langsamer korrigiert und behalten ihr Vibrato. Kurze Töne snappen weiter mit Speed.");
            knob(ui, setter, &p.tune_flex, "Flex", on, DETAIL_KNOB, KnobLabel::Always)
                .on_hover_text("Korrigiert nur, wenn die Stimme nah am Ton ist: Slides, Scoops und Bends bleiben natürlich.");
            kn!(p.tune_pitch, "Pitch");
            kn!(p.tune_formant, "Formant");
            bool_cell(ui, setter, &p.tune_rec, "REC")
                .on_hover_text("Zum Einsingen: ca. 14 statt 46 ms Verzögerung (Formant wird dabei ignoriert). Beim Mixen aus lassen.");
        }
        Module::Eq => {
            kn!(p.hpf, "Low Cut");
            enum_select(ui, setter, &p.hpf_slope, "Flanke");
            kn!(p.lpf, "High Cut");
            knob(ui, setter, &p.eq_analog, "Analog", on, DETAIL_KNOB, KnobLabel::Always)
                .on_hover_text("Gibt angehobenen Bändern Obertöne wie ein analoger EQ. Absenkungen bleiben sauber.");
            enum_select(ui, setter, &p.eq_analog_type, "Klang");
            ui.end_row();
            kn!(p.mud_freq, "Mud Freq");
            kn!(p.mud_gain, "Mud");
            kn!(p.mud_q, "Mud Q");
            kn!(p.mid_freq, "Mid Freq");
            kn!(p.mid_gain, "Mid");
            kn!(p.mid_q, "Mid Q");
        }
        Module::DeEss => {
            kn!(p.ds_freq, "Freq");
            kn!(p.ds_thresh, "Threshold");
            kn!(p.ds_range, "Range");
            bool_cell(ui, setter, &p.ds_relative, "Folgt Stimme")
                .on_hover_text("Der Threshold folgt der Lautstärke deiner Stimme: Leise Zischlaute werden genauso erwischt wie laute.");
        }
        Module::Fet => {
            kn!(p.c1_thresh, "Threshold");
            kn!(p.c1_ratio, "Ratio");
            kn!(p.c1_attack, "Attack");
            kn!(p.c1_release, "Release");
            kn!(p.c1_makeup, "Makeup");
            kn!(p.c1_mix, "Mix");
        }
        Module::Opto => {
            kn!(p.c2_thresh, "Threshold");
            kn!(p.c2_ratio, "Ratio");
            kn!(p.c2_attack, "Attack");
            kn!(p.c2_release, "Release");
            kn!(p.c2_makeup, "Makeup");
            kn!(p.c2_mix, "Mix");
        }
        Module::Sat => {
            enum_select(ui, setter, &p.sat_mode, "Modus");
            kn!(p.sat_drive, "Drive");
            kn!(p.sat_mix, "Mix");
            knob_with(ui, setter, &p.sat_tone, "Ton", on, DETAIL_KNOB, KnobLabel::Always, Some(&tone_text))
                .on_hover_text("Rundet die Höhen nach der Sättigung ab. Ganz rechts = aus.");
            // only the bit crusher uses these
            let crush = on && p.sat_mode.value() == SatType::Bitcrush;
            knob_with(ui, setter, &p.sat_bits, "Bits", crush, DETAIL_KNOB, KnobLabel::Always, Some(&bits_text)).on_hover_text("Nur bei Bitcrush: weniger Bits = mehr Rauschen und Krümel.");
            knob(ui, setter, &p.sat_rate, "Rate", crush, DETAIL_KNOB, KnobLabel::Always).on_hover_text("Nur bei Bitcrush: tiefere Rate = mehr Lo-Fi-Klirren.");
        }
        Module::Tone => {
            kn!(p.low_freq, "Low Freq");
            kn!(p.low_gain, "Low");
            kn!(p.pres_freq, "Pres Freq");
            kn!(p.pres_gain, "Presence");
            kn!(p.pres_q, "Pres Q");
            kn!(p.air_freq, "Air Freq");
            kn!(p.air_gain, "Air");
            knob(ui, setter, &p.tone_analog, "Analog", on, DETAIL_KNOB, KnobLabel::Always)
                .on_hover_text("Gibt Anhebungen Obertöne wie ein analoger EQ: Low = Wärme, Präsenz = Biss, Air = Glanz. Absenkungen bleiben sauber.");
            enum_select(ui, setter, &p.tone_analog_type, "Klang");
        }
        Module::Double => {
            kn!(p.dbl_amount, "Amount");
            kn!(p.dbl_width, "Width");
            kn!(p.dbl_delay, "Delay");
            kn!(p.dbl_detune, "Detune");
        }
        // its two rows come from `fx_section`
        Module::Fx => {}
        Module::Delay => {
            enum_select(ui, setter, &p.dly_sync, "Sync");
            enum_select(ui, setter, &p.dly_mode, "Modus");
            kn!(p.dly_time, "Time (frei)");
            kn!(p.dly_feedback, "Feedback");
            kn!(p.dly_mix, "Mix");
            bool_cell(ui, setter, &p.dly_pingpong, "Ping-Pong");
            ui.end_row();
            kn!(p.dly_hpf, "Low Cut");
            kn!(p.dly_lpf, "High Cut");
            kn!(p.dly_duck, "Ducking");
            knob(ui, setter, &p.dly_throw, "Throw", on, DETAIL_KNOB, KnobLabel::Always)
                .on_hover_text("Am Ende jeder Phrase kommen die Echos frei und hallen länger nach. 0 % = aus.");
            knob_with(ui, setter, &p.dly_throw_beats, "Throw-Länge", on, DETAIL_KNOB, KnobLabel::Always, Some(&beats_text))
                .on_hover_text("Wie lange ein Throw am Phrasenende dauert. Gilt auch für den Throw im Hall.");
            bool_cell(ui, setter, &p.dly_throw_now, "Throw jetzt")
                .on_hover_text("Nur was du singst, solange das an ist, fliegt ins Echo – auch wenn das Delay aus ist. Zum Automatisieren: einmal klicken, dann in FL Tools › Last tweaked › Create automation clip.");
        }
        Module::Hall => {
            kn!(p.rev_size, "Size");
            kn!(p.rev_decay, "Decay");
            kn!(p.rev_predelay, "Pre-Delay");
            kn!(p.rev_damp, "Damping");
            kn!(p.rev_hpf, "Low Cut");
            ui.end_row();
            kn!(p.rev_width, "Width");
            kn!(p.rev_duck, "Ducking");
            kn!(p.rev_mix, "Mix");
            knob(ui, setter, &p.rev_throw, "Throw", on, DETAIL_KNOB, KnobLabel::Always)
                .on_hover_text("Am Ende jeder Phrase wird der Hall frei und länger. Die Länge kommt vom Delay (Throw-Länge).");
        }
        Module::Limiter => {
            kn!(p.lim_drive, "Drive");
            kn!(p.lim_ceiling, "Ceiling");
            kn!(p.lim_release, "Release");
        }
    }
}

/// Cells in the widest row of `detail_controls`.
fn detail_cols(m: Module) -> usize {
    match m {
        Module::DeEss | Module::Double => 4,
        Module::Gate | Module::Tune | Module::Fet | Module::Opto => 6,
        Module::Eq | Module::Sat => 7,
        Module::Fx | Module::Delay => 8,
        Module::Tone => 10,
        Module::Hall => 5,
        Module::Limiter => 3,
    }
}

/// What an effect does, and the names of its two character controls.
fn fx_labels(k: FxType) -> (&'static str, &'static str, &'static str) {
    match k {
        FxType::Chorus => ("Macht die Stimme weich und breit, wie mehrere Sänger.", "Stärke", "Dichte"),
        FxType::Flanger => ("Zieht metallisch durch die Stimme, wie ein Düsenjet.", "Stärke", "Feedback"),
        FxType::Phaser => ("Weiches, kreisendes Wabern.", "Stärke", "Feedback"),
        FxType::Wobble => ("Die Tonhöhe eiert im Takt, wie eine alte Kassette.", "Stärke", "Stereo"),
        FxType::AutoPan => ("Die Stimme wandert im Takt zwischen links und rechts.", "Stärke", "Härte"),
        FxType::Tremolo => ("Hackt die Lautstärke im Takt (hart = Trance-Gate).", "Stärke", "Härte"),
        FxType::Stutter => ("Wiederholt kurze Stücke im Takt. Am besten nur für einzelne Wörter automatisieren.", "Anzahl", "Ausklang"),
        FxType::Sweep => ("Ein Filter geht im Takt zu und wieder auf.", "Stärke", "Resonanz"),
        FxType::Phone => ("Klingt wie durchs Telefon oder Radio.", "Stärke", "Dreck"),
        FxType::Robot => ("Metallische Maschinenstimme.", "Stärke", "Tonhöhe"),
        FxType::Ott => ("Zieht Leises hoch und drückt Lautes runter: dicht, hell und nah.", "Stärke", "Helligkeit"),
        FxType::TapeStop => ("Bremst die Stimme bis zum Stillstand, dann stumm bis zum Ausschalten. Zum Automatisieren.", "Tiefe", "Kurve"),
    }
}

/// The two effect units: type, tempo and three knobs each.
fn fx_section(ui: &mut Ui, setter: &ParamSetter, p: &VoxParams) {
    let units = [
        ("1", &p.fx1_on, &p.fx1_type, &p.fx1_rate, &p.fx1_amount, &p.fx1_color, &p.fx1_mix),
        ("2", &p.fx2_on, &p.fx2_type, &p.fx2_rate, &p.fx2_amount, &p.fx2_color, &p.fx2_mix),
    ];
    for (n, on_p, kind_p, rate_p, amount_p, color_p, mix_p) in units {
        let on = on_p.value();
        let kind = kind_p.value();
        let (what, amount, color) = fx_labels(kind);
        if n == "2" {
            ui.add_space(4.0);
            ui.separator();
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(CELL_GAP, 0.0);
            let cell = grid_cell(ui, 1);
            let size = vec2(34.0, 22.0);
            cell_control(ui, cell, size, |ui| switch(ui, setter, on_p, size));
            cell_label(ui, cell, &format!("FX {n}"), bold(12.0), if on { TEXT } else { TEXT_DIM });
            if let Some(k) = enum_select(ui, setter, kind_p, "Effekt") {
                // a picked effect starts at values that suit it
                let s = k.start();
                setter.begin_set_parameter(rate_p);
                setter.set_parameter(rate_p, s.rate);
                setter.end_set_parameter(rate_p);
                for (param, v) in [(amount_p, s.amount_pct), (color_p, s.color_pct), (mix_p, s.mix_pct)] {
                    setter.begin_set_parameter(param);
                    setter.set_parameter(param, v);
                    setter.end_set_parameter(param);
                }
            }
            ui.add_enabled_ui(kind.uses_rate(), |ui| {
                enum_select(ui, setter, rate_p, "Tempo");
            });
            knob(ui, setter, amount_p, amount, on, DETAIL_KNOB, KnobLabel::Always);
            knob(ui, setter, color_p, color, on, DETAIL_KNOB, KnobLabel::Always);
            knob(ui, setter, mix_p, "Mix", on, DETAIL_KNOB, KnobLabel::Always);
        });
        ui.label(RichText::new(what).font(body(12.0)).color(TEXT_DIM));
    }
}

pub(super) const FX2_TIP: &str = "Zweiter Effekt, läuft nach dem ersten.";

/// The Stack in the Double window: own on/off, two layers, the shared settings.
fn stack_section(ui: &mut Ui, setter: &ParamSetter, p: &VoxParams) {
    let on = p.stk_on.value();
    ui.add_space(6.0);
    ui.separator();
    ui.horizontal(|ui| {
        switch(ui, setter, &p.stk_on, vec2(34.0, 22.0));
        ui.label(RichText::new("Stack").font(bold(14.0)).color(if on { TEXT } else { TEXT_DIM }));
    })
    .response
    .on_hover_text(STACK_TIP);
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(CELL_GAP, 10.0);
        for (n, semi, level, pan) in [("1", &p.stk1_semi, &p.stk1_level, &p.stk1_pan), ("2", &p.stk2_semi, &p.stk2_level, &p.stk2_pan)] {
            row_tag(ui, n);
            knob_with(ui, setter, semi, "Intervall", on, DETAIL_KNOB, KnobLabel::Always, Some(&semi_text)).on_hover_text("Halbtöne: +12 = Oktave hoch, +7 = Quinte, −12 = Oktave tief");
            knob(ui, setter, level, "Lautstärke", on, DETAIL_KNOB, KnobLabel::Always).on_hover_text("0 % = Stimme aus");
            knob_with(ui, setter, pan, "Panorama", on, DETAIL_KNOB, KnobLabel::Always, Some(&pan_text));
            ui.end_row();
        }
        bool_cell(ui, setter, &p.stk_in_key, "In Tonart").on_hover_text("Mit Tune an: Die Intervalle bleiben in Tonart und Skala, eine Terz wird groß oder klein, wie es passt.");
        knob(ui, setter, &p.stk_hpf, "Low Cut", on, DETAIL_KNOB, KnobLabel::Always);
        knob(ui, setter, &p.stk_lpf, "High Cut", on, DETAIL_KNOB, KnobLabel::Always);
        knob(ui, setter, &p.stk_spread, "Spread", on, DETAIL_KNOB, KnobLabel::Always).on_hover_text("Kleiner Zeitversatz zwischen den Stimmen: lockerer und breiter.");
        // without a scale "In Tonart" has nothing to snap to; octaves always fit
        let odd = |semi: &nice_plug::prelude::FloatParam, level: &nice_plug::prelude::FloatParam| level.value() > 0.0 && semi.value().round() as i32 % 12 != 0;
        if on && p.stk_in_key.value() && p.tune_scale.value() == Scale::Chromatic && (odd(&p.stk1_semi, &p.stk1_level) || odd(&p.stk2_semi, &p.stk2_level)) {
            ui.end_row();
            ui.label(RichText::new("Für saubere Quinten: Tonart im Tune-Modul setzen.").color(CANDY));
        }
    });
}

/// Smooth (resonance suppressor) in the Tone & Air window: own on/off, two knobs, the live cut.
fn smooth_section(ui: &mut Ui, setter: &ParamSetter, p: &VoxParams, sh: &Shared) {
    let cut_db = sh.sm_gr.load(Ordering::Relaxed);
    let on = p.sm_on.value();
    ui.add_space(6.0);
    ui.separator();
    ui.horizontal(|ui| {
        switch(ui, setter, &p.sm_on, vec2(34.0, 22.0));
        ui.label(RichText::new("Smooth").font(bold(14.0)).color(if on { TEXT } else { TEXT_DIM })).on_hover_text(SMOOTH_TIP);
        if on {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                lcd_value(ui, &format!("{} dB", db_text(if cut_db < 0.05 { 0.0 } else { -cut_db })))
                    .on_hover_text("So stark senkt Smooth die schärfste Stelle gerade ab.");
            });
        }
    });
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = vec2(CELL_GAP, 10.0);
        knob(ui, setter, &p.sm_amount, "Stärke", on, DETAIL_KNOB, KnobLabel::Always).on_hover_text("Wie viel von einer scharfen Stelle weggenommen wird (bis 12 dB).");
        knob(ui, setter, &p.sm_sens, "Empfindlich", on, DETAIL_KNOB, KnobLabel::Always).on_hover_text("Höher = greift schon bei kleinen Spitzen ein. Klingt es dumpf, runterdrehen.");
        let mut listen = on && sh.sm_listen.load(Ordering::Relaxed);
        let cell = grid_cell(ui, 2);
        let size = vec2(cell.width() - 6.0, 26.0);
        cell_control(ui, cell, size, |ui| {
            let (rect, resp) = ui.allocate_exact_size(size, if on { Sense::click() } else { Sense::hover() });
            let resp = resp.on_hover_text("Nur das hören, was Smooth wegnimmt. So stellen: Man hört Pfeifen und Zischen, aber kaum Worte. Geht aus, wenn du das Fenster schließt.");
            if resp.clicked() {
                listen = !listen;
            }
            led_text_pill(ui.painter(), rect, listen, WINDOW, resp.hovered(), "Entferntes hören");
        });
        sh.sm_listen.store(listen, Ordering::Relaxed);
    });
}

pub(super) const SMOOTH_TIP: &str = "Smooth: zähmt scharfe, pfeifende Stellen automatisch, nur solange sie herausstechen.";

pub(super) const STACK_TIP: &str = "Stack: bis zu zwei gepitchte Kopien deiner Stimme dazu (Oktave, Quinte, Harmonie).";

//! The row of thirteen modules, each with its three main knobs.

use super::detail::{FX2_TIP, SMOOTH_TIP, STACK_TIP};
use super::slots::{plugin_strip, SlotAction};
use super::text::tune_tag;
use super::{Panel, VoxGui};
use crate::host::{SlotPos, SlotView, NUM_SLOTS};
use crate::params::VoxParams;
use crate::theme::*;
use egui::{pos2, vec2, Align, Align2, Color32, Layout, Rect, Sense, Ui, UiBuilder};
use nice_plug::context::gui::ParamSetter;
use nice_plug::prelude::BoolParam;
use std::sync::atomic::Ordering;

/// The modules, in signal order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Module {
    Gate,
    Tune,
    Eq,
    DeEss,
    Fet,
    Opto,
    Sat,
    Tone,
    Double,
    Fx,
    Delay,
    Hall,
    Limiter,
}

impl Module {
    const ALL: [Module; 13] = [
        Module::Gate,
        Module::Tune,
        Module::Eq,
        Module::DeEss,
        Module::Fet,
        Module::Opto,
        Module::Sat,
        Module::Tone,
        Module::Double,
        Module::Fx,
        Module::Delay,
        Module::Hall,
        Module::Limiter,
    ];

    /// Name on the module (short).
    pub(super) fn name(self) -> &'static str {
        match self {
            Module::Gate => "Gate",
            Module::Tune => "Tune",
            Module::Eq => "EQ",
            Module::DeEss => "De-Ess",
            Module::Fet => "Comp FET",
            Module::Opto => "Comp Opto",
            Module::Sat => "Sättigung",
            Module::Tone => "Tone & Air",
            Module::Double => "Double",
            Module::Fx => "Effekt",
            Module::Delay => "Delay",
            Module::Hall => "Hall",
            Module::Limiter => "Limiter",
        }
    }

    /// Title of the settings window.
    pub(super) fn title(self) -> &'static str {
        match self {
            Module::DeEss => "De-Esser",
            Module::Fet => "Kompressor 1 · FET",
            Module::Opto => "Kompressor 2 · Opto",
            Module::Fx => "Effekte",
            m => m.name(),
        }
    }

    pub(super) fn on_param(self, p: &VoxParams) -> &BoolParam {
        match self {
            Module::Gate => &p.gate_on,
            Module::Tune => &p.tune_on,
            Module::Eq => &p.eq_on,
            Module::DeEss => &p.ds_on,
            Module::Fet => &p.c1_on,
            Module::Opto => &p.c2_on,
            Module::Sat => &p.sat_on,
            Module::Tone => &p.tone_on,
            Module::Double => &p.dbl_on,
            Module::Fx => &p.fx1_on,
            Module::Delay => &p.dly_on,
            Module::Hall => &p.rev_on,
            Module::Limiter => &p.lim_on,
        }
    }
}

/// One element of the module row.
#[derive(Clone, Copy)]
enum RackItem {
    /// "+" where own plugins can go
    Insert(SlotPos),
    /// a loaded plugin (slot index)
    Plugin(usize),
    Module(Module),
}

impl VoxGui {
    /// The thirteen modules in signal order, with the insert points for own plugins.
    pub(super) fn rack(&mut self, ui: &mut Ui, setter: &ParamSetter, r: Rect) {
        let screen = ui.ctx().content_rect();
        well(ui.painter(), screen, r, 18.0);
        let slots = self.params.slots.0.clone();
        let views: Vec<SlotView> = (0..NUM_SLOTS).map(|i| slots.view(i)).collect();
        let mut items: Vec<RackItem> = Vec::with_capacity(20);
        let inserts = |items: &mut Vec<RackItem>, pos: SlotPos| {
            items.push(RackItem::Insert(pos));
            for (i, v) in views.iter().enumerate() {
                if v.used && v.pos == pos {
                    items.push(RackItem::Plugin(i));
                }
            }
        };
        inserts(&mut items, SlotPos::Pre);
        for m in Module::ALL {
            match m {
                Module::Double => inserts(&mut items, SlotPos::Mid),
                Module::Limiter => inserts(&mut items, SlotPos::Post),
                _ => {}
            }
            items.push(RackItem::Module(m));
        }

        let inner = r.shrink(8.0);
        let gap = 5.0;
        let fixed_w = |it: &RackItem| match it {
            RackItem::Insert(_) => 20.0,
            RackItem::Plugin(_) => 28.0,
            RackItem::Module(_) => 0.0,
        };
        let fixed: f32 = items.iter().map(fixed_w).sum();
        let mw = (inner.width() - fixed - gap * (items.len() as f32 - 1.0)) / Module::ALL.len() as f32;
        // all names in the size at which the longest one fits
        let painter = ui.painter();
        let name_size = Module::ALL.iter().map(|m| fit_size(painter, m.name(), bold(13.0), mw - 6.0, 13.0, 9.0)).fold(13.0, f32::min);
        let free = slots.first_free();
        let mut action: Option<SlotAction> = None;
        let mut x = inner.left();
        for it in &items {
            let w = match it {
                RackItem::Module(_) => mw,
                other => fixed_w(other),
            };
            // edges on whole pixels; the row ends exactly at the right edge
            let cell = Rect::from_x_y_ranges(x.round()..=(x + w).round(), inner.y_range());
            match *it {
                RackItem::Insert(pos) => self.insert_point(ui, cell, pos, free, &mut action),
                RackItem::Plugin(i) => plugin_strip(ui, cell, i, &views[i], &mut action),
                RackItem::Module(m) => self.module_strip(ui, setter, cell, m, name_size),
            }
            x += w + gap;
        }
        if let Some(a) = action {
            self.slot_action(a);
        }
    }

    /// One module: name (click = all settings), optional LCD tag, three knobs, meter, power LED.
    fn module_strip(&mut self, ui: &mut Ui, setter: &ParamSetter, r: Rect, m: Module, name_size: f32) {
        let screen = ui.ctx().content_rect();
        let base = well_color(screen, r.center());
        let face = over(base, Color32::WHITE, 0.09);
        let painter = ui.painter().clone();
        plastic(&painter, r, 12.0, base);
        let p = self.params.clone();
        let on = m.on_param(&p).value();
        let open = self.panel == Some(Panel::Module(m));

        let head = Rect::from_min_size(r.min, vec2(r.width(), 48.0));
        let hr = ui
            .interact(head, ui.scope_id().with(("module", m as u8)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Alle Einstellungen");
        if hr.clicked() {
            self.toggle_panel(Panel::Module(m));
        }
        let name_col = if hr.hovered() || open {
            CANDY_LIGHT
        } else if on {
            Color32::WHITE
        } else {
            TEXT_FAINT
        };
        painter.text(pos2(r.center().x, r.top() + 18.0), Align2::CENTER_CENTER, m.name(), bold(name_size), name_col);
        if let Some(tag) = self.module_tag(m) {
            let size = fit_size(&painter, &tag, lcd_font(16.0), r.width() - 16.0, 16.0, 11.0);
            lcd_tag(&painter, pos2(r.center().x, r.top() + 38.0), &tag, size);
        }
        // Stack, Smooth and the second effect live in another module's window; their on/off sits where other modules
        // show a tag
        let extra = match m {
            Module::Double => Some((&p.stk_on, "Stack", STACK_TIP)),
            Module::Tone => Some((&p.sm_on, "Smooth", SMOOTH_TIP)),
            Module::Fx => Some((&p.fx2_on, "FX 2", FX2_TIP)),
            _ => None,
        };
        if let Some((param, label, tip)) = extra {
            let sr = Rect::from_center_size(pos2(r.center().x, r.top() + 38.0), vec2((r.width() - 6.0).min(66.0), 17.0));
            let on = param.value();
            let resp = ui
                .interact(sr, ui.scope_id().with(label), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(format!("{tip}\nKlick: an/aus · Einstellungen: Klick auf „{}“", m.name()));
            led_text_pill(&painter, sr, on, face, resp.hovered(), label);
            if resp.clicked() {
                setter.begin_set_parameter(param);
                setter.set_parameter(param, !on);
                setter.end_set_parameter(param);
            }
        }

        let kh = 42.0 + 5.0 + 16.0;
        for k in 0..3 {
            let cell = Rect::from_min_size(pos2(r.left(), r.top() + 54.0 + k as f32 * (kh + 8.0)), vec2(r.width(), kh));
            ui.scope_builder(UiBuilder::new().max_rect(cell).layout(Layout::top_down(Align::Center)), |ui| {
                self.module_knob(ui, setter, m, k, on);
            });
        }

        if let Some(gr) = self.module_gr(m) {
            gr_leds(&painter, Rect::from_center_size(pos2(r.center().x, r.bottom() - 44.0), vec2(52.0, 6.0)), if on { gr } else { 0.0 }, face);
        }
        let pr = Rect::from_center_size(pos2(r.center().x, r.bottom() - 20.0), vec2(34.0, 22.0));
        let presp = ui
            .interact(pr, ui.scope_id().with(("power", m as u8)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(if on { "Ausschalten" } else { "Einschalten" });
        led_pill(&painter, pr, on, face, presp.hovered());
        if presp.clicked() {
            let bp = m.on_param(&p);
            setter.begin_set_parameter(bp);
            setter.set_parameter(bp, !on);
            setter.end_set_parameter(bp);
        }
    }

    /// The three main knobs of each module.
    fn module_knob(&self, ui: &mut Ui, setter: &ParamSetter, m: Module, k: usize, on: bool) {
        let p = &self.params;
        macro_rules! kn {
            ($param:expr, $label:expr) => {
                knob(ui, setter, &$param, $label, on, 42.0, KnobLabel::Hover)
            };
        }
        let _ = match (m, k) {
            (Module::Gate, 0) => kn!(p.gate_thresh, "Threshold"),
            (Module::Gate, 1) => kn!(p.gate_range, "Range"),
            (Module::Gate, _) => kn!(p.gate_release, "Release"),
            (Module::Tune, 0) => kn!(p.tune_speed, "Speed"),
            (Module::Tune, 1) => kn!(p.tune_amount, "Amount"),
            (Module::Tune, _) => kn!(p.tune_pitch, "Pitch"),
            (Module::Eq, 0) => kn!(p.hpf, "Low Cut"),
            (Module::Eq, 1) => kn!(p.mud_gain, "Mud"),
            (Module::Eq, _) => kn!(p.lpf, "High Cut"),
            (Module::DeEss, 0) => kn!(p.ds_freq, "Freq"),
            (Module::DeEss, 1) => kn!(p.ds_thresh, "Threshold"),
            (Module::DeEss, _) => kn!(p.ds_range, "Range"),
            (Module::Fet, 0) => kn!(p.c1_thresh, "Threshold"),
            (Module::Fet, 1) => kn!(p.c1_ratio, "Ratio"),
            (Module::Fet, _) => kn!(p.c1_makeup, "Makeup"),
            (Module::Opto, 0) => kn!(p.c2_thresh, "Threshold"),
            (Module::Opto, 1) => kn!(p.c2_ratio, "Ratio"),
            (Module::Opto, _) => kn!(p.c2_makeup, "Makeup"),
            (Module::Sat, 0) => kn!(p.sat_mode, "Modus"),
            (Module::Sat, 1) => kn!(p.sat_drive, "Drive"),
            (Module::Sat, _) => kn!(p.sat_mix, "Mix"),
            (Module::Tone, 0) => kn!(p.low_gain, "Low"),
            (Module::Tone, 1) => kn!(p.pres_gain, "Presence"),
            (Module::Tone, _) => kn!(p.air_gain, "Air"),
            (Module::Double, 0) => kn!(p.dbl_amount, "Amount"),
            (Module::Double, 1) => kn!(p.dbl_width, "Width"),
            (Module::Double, _) => kn!(p.dbl_detune, "Detune"),
            (Module::Fx, 0) => kn!(p.fx1_type, "Art"),
            (Module::Fx, 1) => kn!(p.fx1_amount, "Stärke"),
            (Module::Fx, _) => kn!(p.fx1_mix, "Mix"),
            (Module::Delay, 0) => kn!(p.dly_sync, "Time"),
            (Module::Delay, 1) => kn!(p.dly_feedback, "Feedback"),
            (Module::Delay, _) => kn!(p.dly_mix, "Mix"),
            (Module::Hall, 0) => kn!(p.rev_size, "Size"),
            (Module::Hall, 1) => kn!(p.rev_decay, "Decay"),
            (Module::Hall, _) => kn!(p.rev_mix, "Mix"),
            (Module::Limiter, 0) => kn!(p.lim_drive, "Drive"),
            (Module::Limiter, 1) => kn!(p.lim_ceiling, "Ceiling"),
            (Module::Limiter, _) => kn!(p.lim_release, "Release"),
        };
    }

    /// Small LCD under the module name: key/scale for Tune, delay time for Delay.
    pub(super) fn module_tag(&self, m: Module) -> Option<String> {
        let p = &self.params;
        match m {
            Module::Tune => Some(tune_tag(p.tune_key.value(), p.tune_scale.value())),
            Module::Delay => {
                let tempo = self.shared.tempo.load(Ordering::Relaxed).max(20.0);
                let ms = match p.dly_sync.value().beats() {
                    Some(b) => b * 60_000.0 / tempo,
                    None => p.dly_time.value(),
                };
                Some(format!("{ms:.0} ms"))
            }
            _ => None,
        }
    }

    /// Gain reduction of the dynamics modules (dB, ≤ 0).
    fn module_gr(&self, m: Module) -> Option<f32> {
        let sh = &self.shared;
        let a = match m {
            Module::Gate => &sh.gate_gr,
            Module::DeEss => &sh.ds_gr,
            Module::Fet => &sh.c1_gr,
            Module::Opto => &sh.c2_gr,
            Module::Limiter => &sh.lim_gr,
            _ => return None,
        };
        Some(a.load(Ordering::Relaxed))
    }
}

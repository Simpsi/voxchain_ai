//! Own plugins in the module row: the "+" with its list, the strip of a loaded plugin.

use super::status::StatusKind;
use super::widgets::{row, MENU_PAD};
use super::VoxGui;
use crate::host::{scan, SlotJob, SlotPos, SlotView};
use crate::theme::*;
use egui::{pos2, vec2, Color32, Rect, RichText, Sense, Ui};

impl VoxGui {
    /// "+" between the modules where own plugins can go.
    pub(super) fn insert_point(&mut self, ui: &mut Ui, r: Rect, pos: SlotPos, free: Option<usize>, action: &mut Option<SlotAction>) {
        let screen = ui.ctx().content_rect();
        let base = well_color(screen, r.center());
        let painter = ui.painter().clone();
        painter.rect_filled(r, egui::CornerRadius::same(10), over(base, Color32::from_rgb(12, 4, 36), 0.35));
        let kr = Rect::from_center_size(pos2(r.center().x, r.center().y - 22.0), vec2(18.0, 18.0));
        let enabled = free.is_some();
        let resp = ui.interact(kr.expand(3.0), ui.scope_id().with(("insert", pos as u8)), if enabled { Sense::click() } else { Sense::hover() });
        let resp = if enabled { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp };
        let hi = if enabled && resp.hovered() { 0.55 } else { 0.35 };
        gradient_rrect(&painter, kr, 9.0, over(base, Color32::WHITE, hi), over(base, Color32::WHITE, 0.12));
        draw_icon(&painter, kr, Icon::Plus, if enabled { Color32::WHITE } else { TEXT_FAINT }, 11.0);
        vertical_text(&painter, pos2(r.center().x, r.center().y + 16.0), pos.label(), bold(11.0), TEXT_FAINT);
        let resp = resp.on_hover_text(if enabled {
            format!("Eigenes Plugin laden: {}", pos.hint())
        } else {
            "Alle 4 Plugin-Slots sind belegt".to_string()
        });
        if enabled {
            self.plugin_picker(&resp, pos, action);
        }
    }

    /// Searchable list of the VST3 plugins on this PC.
    fn plugin_picker(&mut self, resp: &egui::Response, pos: SlotPos, action: &mut Option<SlotAction>) {
        let mut list = self.vst3_list.take();
        let mut search = std::mem::take(&mut self.vst3_search);
        // every opening starts with an empty search
        if resp.clicked() {
            search.clear();
        }
        egui::Popup::menu(resp)
            .align(egui::RectAlign::RIGHT_START)
            .gap(8.0)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .width(320.0)
            .show(|ui| {
                if list.is_none() {
                    list = Some(scan::scan());
                }
                ui.spacing_mut().button_padding = vec2(MENU_PAD, 4.0);
                ui.label(RichText::new(format!("Plugin laden · {}", pos.label())).font(bold(14.0)));
                row(ui, 26.0, |ui| {
                    ui.add(egui::TextEdit::singleline(&mut search).hint_text("Suchen").desired_width(250.0));
                    if button(ui, "↻", Btn::Chip, true, 0.0).on_hover_text("VST3-Ordner neu lesen").clicked() {
                        list = Some(scan::scan());
                    }
                });
                ui.add_space(4.0);
                let entries = list.as_deref().unwrap_or(&[]);
                if entries.is_empty() {
                    ui.label(RichText::new("Keine VST3-Plugins gefunden").color(TEXT_FAINT));
                }
                let q = search.trim().to_lowercase();
                egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    let mut shown = 0;
                    for (k, e) in entries.iter().enumerate() {
                        if !q.is_empty() && !e.name.to_lowercase().contains(&q) && !e.vendor.to_lowercase().contains(&q) {
                            continue;
                        }
                        shown += 1;
                        let text = if e.vendor.is_empty() { e.name.clone() } else { format!("{}  ·  {}", e.name, e.vendor) };
                        if ui.add(egui::Button::selectable(false, text).min_size(vec2(ui.available_width(), 0.0))).clicked() {
                            *action = Some(SlotAction::Load(k, pos));
                            ui.close();
                        }
                    }
                    if shown == 0 && !entries.is_empty() {
                        ui.label(RichText::new("Keine Treffer").color(TEXT_FAINT));
                    }
                });
            });
        self.vst3_search = search;
        self.vst3_list = list;
    }

    /// Everything that calls into a hosted plugin is queued and runs outside of this frame
    /// (a plugin may open a dialog and run a message loop, which would draw this GUI again).
    pub(super) fn slot_action(&mut self, a: SlotAction) {
        let slots = self.params.slots.0.clone();
        match a {
            SlotAction::Load(k, pos) => {
                let entry = self.vst3_list.as_ref().and_then(|l| l.get(k)).cloned();
                if let Some(e) = entry {
                    self.set_status(format!("{} wird geladen …", e.name), StatusKind::Info);
                    slots.post(SlotJob::Load { path: e.path, class_name: e.class_name, pos, label: e.name });
                }
            }
            SlotAction::Remove(i) => slots.post(SlotJob::Unload(i)),
            SlotAction::Pos(i, pos) => slots.set_pos(i, pos),
            SlotAction::Bypass(i, b) => slots.set_bypass(i, b),
            SlotAction::Editor(i) => slots.post(SlotJob::OpenEditor(i)),
        }
    }

    /// Start of every frame: queued slot jobs (outside Windows, where the host's message loop
    /// runs them) and their results for the status line.
    pub(super) fn poll_slots(&mut self) {
        let slots = self.params.slots.0.clone();
        #[cfg(not(windows))]
        slots.run_deferred();
        for n in slots.take_notices() {
            self.set_status(n.text, if n.ok { StatusKind::Ok } else { StatusKind::Err });
            if let Some(name) = n.saved_preset {
                self.preset_saved(name);
            }
        }
    }
}

pub(super) enum SlotAction {
    /// load entry k of the VST3 list at a position
    Load(usize, SlotPos),
    Remove(usize),
    Pos(usize, SlotPos),
    Bypass(usize, bool),
    Editor(usize),
}

/// A loaded plugin in the module row: LED = on/off, a click on the name opens its menu.
pub(super) fn plugin_strip(ui: &mut Ui, r: Rect, i: usize, v: &SlotView, action: &mut Option<SlotAction>) {
    let screen = ui.ctx().content_rect();
    let base = well_color(screen, r.center());
    let face = over(base, Color32::WHITE, 0.10);
    let painter = ui.painter().clone();
    plastic(&painter, r, 8.0, base);
    let on = v.loaded && !v.bypass;

    let led = Rect::from_center_size(pos2(r.center().x, r.top() + 17.0), vec2(20.0, 14.0));
    let lr = ui.interact(led, ui.scope_id().with(("plugin_led", i)), if v.loaded { Sense::click() } else { Sense::hover() });
    let lr = if v.loaded { lr.on_hover_cursor(egui::CursorIcon::PointingHand) } else { lr };
    led_pill(&painter, led, on, face, v.loaded && lr.hovered());
    if lr.on_hover_text(if on { "An (Klick = Bypass)" } else { "Bypass (Klick = an)" }).clicked() {
        *action = Some(SlotAction::Bypass(i, on));
    }

    let body = Rect::from_min_max(pos2(r.left(), led.bottom() + 6.0), r.max);
    let resp = ui.interact(body, ui.scope_id().with(("plugin", i)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.hovered() {
        painter.rect_filled(body.shrink2(vec2(2.0, 0.0)).with_max_y(r.bottom() - 4.0), egui::CornerRadius::same(6), with_alpha(Color32::WHITE, 0.07));
    }
    let col = if v.error.is_some() {
        BAD
    } else if resp.hovered() {
        CANDY_LIGHT
    } else if on {
        Color32::WHITE
    } else {
        TEXT_FAINT
    };
    let name = fit_text(&painter, &v.name, bold(12.0), body.height() - 24.0);
    vertical_text(&painter, body.center(), &name, bold(12.0), col);

    let mut tip = if v.vendor.is_empty() { v.name.clone() } else { format!("{} · {}", v.name, v.vendor) };
    if v.latency > 0 {
        tip.push_str(&format!("\nLatenz: {} Samples", v.latency));
    }
    if let Some(e) = &v.error {
        tip.push_str(&format!("\n{e}"));
    }
    let resp = resp.on_hover_text(tip);
    // "Entfernen" takes two clicks, so the menu closes by itself only on a click outside
    let armed_id = resp.id.with("remove_armed");
    let menu = egui::Popup::menu(&resp)
        .align(egui::RectAlign::RIGHT_START)
        .gap(6.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_min_width(170.0);
            ui.spacing_mut().button_padding = vec2(MENU_PAD, 4.0);
            ui.label(RichText::new(&v.name).font(bold(14.0)).color(Color32::WHITE));
            if let Some(e) = &v.error {
                ui.label(RichText::new(e).size(12.0).color(BAD));
            }
            ui.add_space(2.0);
            if ui.add_enabled(v.loaded && v.has_editor, egui::Button::new("Fenster öffnen")).clicked() {
                *action = Some(SlotAction::Editor(i));
                ui.close();
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for pos in SlotPos::ALL {
                    if ui.selectable_label(v.pos == pos, pos.label()).on_hover_text(pos.hint()).clicked() && v.pos != pos {
                        *action = Some(SlotAction::Pos(i, pos));
                        ui.close();
                    }
                }
            });
            let armed = ui.data(|d| d.get_temp::<bool>(armed_id)).unwrap_or(false);
            if ui.button(RichText::new(if armed { "Wirklich entfernen?" } else { "Entfernen" }).color(BAD)).clicked() {
                if armed {
                    *action = Some(SlotAction::Remove(i));
                    ui.close();
                }
                ui.data_mut(|d| d.insert_temp(armed_id, !armed));
            }
        });
    if menu.is_none() {
        ui.data_mut(|d| d.remove::<bool>(armed_id));
    }
}

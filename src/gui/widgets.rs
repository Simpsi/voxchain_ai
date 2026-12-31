//! Building blocks of the windows: the grid of the module settings, rows, focus.

use crate::theme::*;
use egui::{pos2, vec2, Align, Align2, Color32, Layout, Rect, RichText, Sense, Stroke, Ui, UiBuilder};
use nice_plug::context::gui::ParamSetter;
use nice_plug::prelude::{BoolParam, Enum, EnumParam, Param};
use std::time::Duration;

/// Space left and right of the text in menu entries (egui's menus leave 2).
pub(super) const MENU_PAD: f32 = 8.0;

/// Keyboard focus only for text fields, and none while the user works elsewhere.
///
/// egui keeps a text field focused when the window loses the keyboard, and egui-baseview
/// (feature keyboard_focus_workaround) calls SetFocus on every frame in which a text field
/// reports IME output. Clicks in FL or in a plugin window never reach egui, so a focused prompt
/// line made VoxChain pull the keyboard and its window to the front with every frame.
///
/// `has_keyboard`: the window has the keyboard focus (on Windows asked from the system). Within
/// 300 ms of a click into VoxChain the field stays: some hosts take the keyboard right after a
/// click into a plugin, and that is what the workaround is there for. Later (an FL dialog or a
/// licence window took the keyboard while the pointer merely rests over VoxChain) it goes.
pub(super) fn tame_focus(ctx: &egui::Context, has_keyboard: bool) {
    let click = egui::Id::unique("tame_focus_click");
    let now = ctx.input(|i| i.time);
    if ctx.input(|i| i.pointer.any_pressed()) {
        ctx.data_mut(|d| d.insert_temp(click, now));
    }
    let Some(id) = ctx.memory(|m| m.focused()) else {
        return;
    };
    let lost = ctx.input(|i| !has_keyboard || i.viewport().focused == Some(false) || i.raw.events.iter().any(|e| matches!(e, egui::Event::WindowFocused(false))));
    let just_clicked = ctx.data(|d| d.get_temp::<f64>(click)).is_some_and(|t| (0.0..0.3).contains(&(now - t)));
    // a button focused by Tab or the arrow keys would take FL's Space as a click
    if (lost && !just_clicked) || !ctx.text_edit_focused() {
        ctx.memory_mut(|m| m.surrender_focus(id));
    }
}

/// Selects the `n` characters of a text field.
pub(super) fn select_all(ctx: &egui::Context, id: egui::Id, n: usize) {
    use egui::text::{CCursor, CCursorRange};
    let mut state = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
    state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(n))));
    state.store(ctx, id);
}

/// A small spinning arc. egui's spinner asks for a repaint every frame; this one ~12 times a second.
pub(super) fn spinner(ui: &mut Ui, size: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let start = ui.input(|i| i.time) as f32 * 6.0;
    let r = size * 0.5 - 1.5;
    let pts: Vec<egui::Pos2> = (0..=20)
        .map(|k| {
            let a = start + k as f32 / 20.0 * 4.4;
            rect.center() + vec2(a.cos(), a.sin()) * r
        })
        .collect();
    ui.painter().add(egui::Shape::line(pts, Stroke::new(2.0, color)));
    ui.ctx().request_repaint_after(Duration::from_millis(80));
}

/// Width of `n` cells of the settings windows (a knob is one cell, a dropdown two), 4 apart.
pub(super) fn cols(n: usize) -> f32 {
    n as f32 * (CELL_W + CELL_GAP) - CELL_GAP
}

/// Knobs in the settings windows.
pub(super) const DETAIL_KNOB: f32 = 46.0;

const CELL_W: f32 = DETAIL_KNOB + 26.0;

pub(super) const CELL_GAP: f32 = 4.0;

/// Height of a knob cell with KnobLabel::Always, so everything else lines up with the knobs.
const DETAIL_CELL_H: f32 = DETAIL_KNOB + 5.0 + 31.0;

/// An empty cell of the settings grid, `n` columns wide.
pub(super) fn grid_cell(ui: &mut Ui, n: usize) -> Rect {
    ui.allocate_exact_size(vec2(cols(n), DETAIL_CELL_H), Sense::hover()).0
}

/// A control of the given size where a knob would sit in `cell`.
pub(super) fn cell_control<R>(ui: &mut Ui, cell: Rect, size: egui::Vec2, add: impl FnOnce(&mut Ui) -> R) -> R {
    let at = Rect::from_center_size(pos2(cell.center().x, cell.top() + DETAIL_KNOB * 0.5), size);
    // a child, not a scope: the cell is allocated already
    add(&mut ui.new_child(UiBuilder::new().max_rect(at).layout(Layout::top_down(Align::Center))))
}

/// The name of a cell, on one line with the names of the knobs.
pub(super) fn cell_label(ui: &Ui, cell: Rect, text: &str, font: egui::FontId, color: Color32) {
    ui.painter().text(pos2(cell.center().x, cell.top() + DETAIL_KNOB + KNOB_NAME_DY), Align2::CENTER_CENTER, text, font, color);
}

/// Dropdown for an enum parameter. The key ("C#") takes one cell, everything else two.
pub(super) fn enum_select<T: Enum + PartialEq + 'static>(ui: &mut Ui, setter: &ParamSetter, p: &EnumParam<T>, label: &str) -> Option<T> {
    let variants = T::variants();
    let cur = p.value().to_index();
    let mut sel = cur;
    let cell = grid_cell(ui, select_cols(variants));
    let w = cell.width() - 2.0;
    let h = ui.text_style_height(&egui::TextStyle::Button) + 2.0 * ui.spacing().button_padding.y;
    cell_control(ui, cell, vec2(w, h), |ui| {
        egui::ComboBox::from_id_salt(("enum", label, p.name()))
            .height(440.0)
            .selected_text(variants[cur])
            .width(w)
            .truncate()
            .show_ui(ui, |ui| {
                for (i, name) in variants.iter().enumerate() {
                    ui.selectable_value(&mut sel, i, *name);
                }
            });
    });
    cell_label(ui, cell, label, body(12.0), TEXT_DIM);
    if sel == cur {
        return None;
    }
    set_param(setter, p, T::from_index(sel));
    Some(T::from_index(sel))
}

/// Cells of a dropdown with these entries.
fn select_cols(variants: &[&str]) -> usize {
    if variants.iter().all(|v| v.len() <= 2) {
        1
    } else {
        2
    }
}

/// On/off LED pill with a label. Returns the pill (for a tooltip).
pub(super) fn bool_cell(ui: &mut Ui, setter: &ParamSetter, p: &BoolParam, label: &str) -> egui::Response {
    let cell = grid_cell(ui, 1);
    let size = vec2(40.0, 24.0);
    let r = cell_control(ui, cell, size, |ui| switch(ui, setter, p, size));
    cell_label(ui, cell, label, body(12.0), TEXT_DIM);
    r
}

/// A cell with a row number ("1", "2").
pub(super) fn row_tag(ui: &mut Ui, text: &str) {
    let r = grid_cell(ui, 1);
    ui.painter().text(pos2(r.center().x, r.top() + DETAIL_KNOB * 0.5), Align2::CENTER_CENTER, text, bold(16.0), TEXT_FAINT);
}

/// One of VoxChain's windows: fixed size, fixed place (the caller anchors it). The title is its id.
pub(super) fn window<'a>(title: &'a str, open: &'a mut bool) -> egui::Window<'a> {
    egui::Window::new(title).open(open).collapsible(false).resizable(false)
}

/// Something painted that can be clicked: a hand over it while `enabled`.
pub(super) fn click_area(ui: &Ui, r: Rect, salt: impl egui::AsIdSalt, enabled: bool) -> egui::Response {
    let id = ui.scope_id().with(salt);
    if enabled {
        ui.interact(r, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        ui.interact(r, id, Sense::hover())
    }
}

/// First line of a settings section: its switch with a name (or just "An"/"Aus") and, on the
/// right, a live value with its tooltip ("" = none).
pub(super) fn power_row(ui: &mut Ui, setter: &ParamSetter, p: &BoolParam, name: Option<(&str, &str)>, value: Option<(&str, &str)>) {
    let on = p.value();
    ui.horizontal(|ui| {
        switch(ui, setter, p, vec2(34.0, 22.0));
        match name {
            Some((name, tip)) => {
                ui.label(RichText::new(name).font(bold(14.0)).color(if on { TEXT } else { TEXT_DIM })).on_hover_text(tip);
            }
            None => {
                ui.label(RichText::new(if on { "An" } else { "Aus" }).color(TEXT_DIM));
            }
        }
        if let Some((text, tip)) = value {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let r = lcd_value(ui, text);
                if !tip.is_empty() {
                    r.on_hover_text(tip);
                }
            });
        }
    });
    ui.add_space(8.0);
}

/// Height of a row with buttons or text fields in the windows.
pub(super) const ROW_H: f32 = 30.0;

/// A row with everything centred in it. (`ui.horizontal` starts at the height of the text; a
/// taller button after it hangs down.)
pub(super) fn row<R>(ui: &mut Ui, h: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.allocate_ui_with_layout(vec2(ui.available_width(), h), Layout::left_to_right(Align::Center), add).inner
}

/// A live value on a small LCD (the sung note, the delay in ms, the gain ride).
fn lcd_value(ui: &mut Ui, text: &str) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), lcd_font(19.0), LCD_INK);
    let (r, resp) = ui.allocate_exact_size(vec2(galley.size().x + 14.0, 22.0), Sense::hover());
    ui.painter().rect_filled(r, egui::CornerRadius::same(4), LCD);
    ui.painter().galley(r.center() - galley.size() * 0.5, galley, LCD_INK);
    resp
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AnalogType, DelayMode, DelaySync, FxRate, FxType, Key, SatType, Scale, Slope};
    use crate::theme;

    #[test]
    fn dropdown_entries_fit_on_one_line() {
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        theme::apply_visuals(&ctx);
        let entries = [
            Key::variants(),
            Scale::variants(),
            Slope::variants(),
            AnalogType::variants(),
            SatType::variants(),
            DelaySync::variants(),
            DelayMode::variants(),
            FxType::variants(),
            FxRate::variants(),
        ];
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            let font = egui::TextStyle::Button.resolve(ui.style());
            let sp = ui.spacing();
            // the button's padding and the arrow
            let extra = 2.0 * sp.button_padding.x + sp.icon_spacing + sp.icon_width;
            for list in entries {
                let room = cols(select_cols(list)) - 2.0 - extra;
                for name in list {
                    let w = text_width(ui.painter(), name, &font);
                    assert!(w <= room, "{name}: {w} px, room for {room}");
                }
            }
        });
    }
}

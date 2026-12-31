//! The preset menu and "Preset speichern".

use super::chain::keep_song;
use super::status::StatusKind;
use super::widgets::{select_all, MENU_PAD};
use super::{VoxGui, CLIPBOARD_EMPTY};
use crate::model::{Scale, TuneS};
use crate::theme::*;
use crate::user_presets;
use egui::{pos2, vec2, Align2, Color32, Rect, RichText, Sense, Stroke, Ui};
use nice_plug::context::gui::ParamSetter;

/// "Preset speichern" dialog state.
pub(super) struct SaveDialog {
    name: String,
    with_slots: bool,
    /// whether a preset of that name exists (name, answer), so the disk is asked once per name
    exists: Option<(String, bool)>,
    /// just opened: the name gets the keyboard, all of it selected
    fresh: bool,
}

impl VoxGui {
    /// Factory, artist and own presets in columns.
    pub(super) fn preset_menu(&mut self, setter: &ParamSetter, resp: &egui::Response) {
        let name = self.current_name();
        let mut chosen: Option<(usize, usize)> = None;
        let mut chosen_user: Option<usize> = None;
        let mut delete_user: Option<usize> = None;
        let mut arm_delete: Option<usize> = None;
        let mut open_save = false;
        egui::Popup::menu(resp)
            .gap(6.0)
            // the delete buttons of own presets must not close the list
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.spacing_mut().button_padding = vec2(MENU_PAD, 3.0);
                ui.horizontal_top(|ui| {
                    let separator = |ui: &mut Ui| {
                        ui.add_space(6.0);
                        let (r, _) = ui.allocate_exact_size(vec2(1.0, 325.0), Sense::hover());
                        ui.painter().vline(r.center().x, r.y_range(), Stroke::new(1.0, with_alpha(Color32::WHITE, 0.16)));
                        ui.add_space(6.0);
                    };
                    let button_font = egui::TextStyle::Button.resolve(ui.style());
                    let sizes: Vec<usize> = self.presets.iter().map(|g| g.presets.len()).collect();
                    for column in preset_columns(&sizes) {
                        // each column as wide as its longest entry, so short artist lists stay narrow
                        let groups = &self.presets[column.clone()];
                        let painter = ui.painter();
                        let widest = groups
                            .iter()
                            .flat_map(|g| g.presets.iter().map(|p| text_width(painter, &p.label, &button_font)).chain([text_width(painter, g.title, &bold(12.0))]))
                            .fold(0.0, f32::max);
                        ui.vertical(|ui| {
                            ui.set_width((widest + 2.0 * MENU_PAD + 2.0).clamp(60.0, 230.0));
                            for (gi, g) in column.clone().zip(groups) {
                                if gi > column.start {
                                    ui.add_space(12.0);
                                }
                                menu_header(ui, g.title);
                                for (pi, p) in g.presets.iter().enumerate() {
                                    let r = ui.add(egui::Button::selectable(p.spec.name == name, p.label.as_str()).min_size(vec2(ui.available_width(), 0.0)));
                                    if r.clicked() {
                                        chosen = Some((gi, pi));
                                        ui.close();
                                    }
                                }
                            }
                        });
                        separator(ui);
                    }
                    ui.vertical(|ui| {
                        ui.set_width(200.0);
                        menu_header(ui, "Meine Presets");
                        if ui
                            .add(egui::Button::selectable(false, RichText::new("+ Aktuelle speichern…").color(CANDY_LIGHT)).min_size(vec2(ui.available_width(), 0.0)))
                            .clicked()
                        {
                            open_save = true;
                            ui.close();
                        }
                        egui::ScrollArea::vertical().id_salt("user_presets").max_height(300.0).show(ui, |ui| {
                            for (i, up) in self.user_presets.iter().enumerate() {
                                // one line that ends before the ✖
                                let plug = if up.has_slots() { " 🔌" } else { "" };
                                let max_w = ui.available_width() - MENU_PAD - 22.0 - text_width(ui.painter(), plug, &button_font);
                                let text = fit_text(ui.painter(), &up.spec.name, button_font.clone(), max_w) + plug;
                                let r = ui
                                    .add(egui::Button::selectable(up.spec.name == name, text).min_size(vec2(ui.available_width(), 0.0)))
                                    .on_hover_text(if up.has_slots() { format!("{} · mit Plugin-Slots", up.spec.name) } else { up.spec.name.clone() });
                                // delete button laid over the right end of the row (added last = on top)
                                let armed = self.delete_armed == Some(i);
                                let on_candy = up.spec.name == name;
                                let x_rect = Rect::from_min_size(pos2(r.rect.right() - 20.0, r.rect.top()), vec2(20.0, r.rect.height()));
                                let del = ui
                                    .put(
                                        x_rect,
                                        egui::Button::new(RichText::new(if armed { "✔" } else { "✖" }).size(10.0).color(match (on_candy, armed) {
                                            (true, _) => Color32::from_rgb(0x2A, 0x14, 0x05),
                                            (false, true) => BAD,
                                            (false, false) => TEXT_FAINT,
                                        }))
                                        .frame(false),
                                    )
                                    .on_hover_text(if armed { "Wirklich löschen" } else { "Löschen" });
                                if del.clicked() {
                                    if armed {
                                        delete_user = Some(i);
                                    } else {
                                        arm_delete = Some(i);
                                    }
                                } else if r.clicked() {
                                    chosen_user = Some(i);
                                    ui.close();
                                }
                            }
                        });
                    });
                });
            });
        if arm_delete.is_some() {
            self.delete_armed = arm_delete;
        }
        if open_save {
            self.open_save_dialog();
        }
        if let Some((gi, pi)) = chosen {
            let mut spec = self.presets[gi].presets[pi].spec.clone();
            if (gi, pi) != (0, 0) {
                // everything but Neutral (Reset): the song's key and the mic's gain stay
                let now = self.live_settings();
                let name = self.params.ai.read().chain_name.clone();
                // a key that merely came with the loaded preset (Havana) is not the user's
                let preset_key = |t: &TuneS| (t.key, t.scale) == (now.tune.key, now.tune.scale) && t.scale != Scale::Chromatic;
                let own = !self.presets.iter().flat_map(|g| &g.presets).any(|q| q.spec.name == name && preset_key(&q.spec.settings.tune));
                spec.settings = keep_song(&spec.settings, &now, own);
            }
            self.apply_spec(setter, &spec, None);
            self.ai_reply = None;
            self.status = None;
        }
        if let Some(i) = chosen_user {
            let up = self.user_presets[i].clone();
            self.load_user_preset(setter, &up);
        }
        if let Some(i) = delete_user {
            let up = self.user_presets[i].clone();
            match user_presets::delete(&up) {
                Ok(()) => self.set_status(format!("Preset „{}“ gelöscht", up.spec.name), StatusKind::Info),
                Err(e) => self.set_status(format!("Nicht gelöscht: {e}"), StatusKind::Err),
            }
            self.user_presets = user_presets::list();
            self.delete_armed = None;
        }
    }

    fn open_save_dialog(&mut self) {
        let name = self.current_name();
        let base = name.split(" · ").next().unwrap_or("").trim().to_string();
        let with_slots = !self.params.slots.0.loaded_names().is_empty();
        self.close_center_windows();
        self.save_dialog = Some(SaveDialog { name: if base.is_empty() { "Mein Preset".into() } else { base }, with_slots, exists: None, fresh: true });
    }

    pub(super) fn save_window(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.save_dialog.take() else {
            return;
        };
        let mut open = true;
        let mut cancel = false;
        let mut save = false;
        let n_slots = self.params.slots.0.loaded_names().len();
        egui::Window::new("Preset speichern")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(340.0)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, -80.0))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let r = ui.add(egui::TextEdit::singleline(&mut d.name).desired_width(230.0).hint_text("Name"));
                    if std::mem::take(&mut d.fresh) {
                        r.request_focus();
                        select_all(ctx, r.id, d.name.chars().count());
                    }
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        save = true;
                    }
                    if button(ui, "Einfügen", Btn::Chip, true, 0.0).on_hover_text("Name aus der Zwischenablage").clicked() {
                        match self.clipboard_text().as_deref().and_then(|t| t.lines().map(str::trim).find(|l| !l.is_empty())) {
                            Some(l) => d.name = l.chars().take(60).collect(),
                            None => self.set_status(CLIPBOARD_EMPTY, StatusKind::Err),
                        }
                    }
                });
                if n_slots > 0 {
                    ui.checkbox(&mut d.with_slots, format!("Plugin-Slots mitspeichern ({n_slots})"));
                }
                // the disk is asked once per typed name, not every frame
                let exists = match &d.exists {
                    Some((n, e)) if *n == d.name => *e,
                    _ => {
                        let e = user_presets::exists(&d.name);
                        d.exists = Some((d.name.clone(), e));
                        e
                    }
                };
                if exists {
                    ui.label(RichText::new("Überschreibt das vorhandene Preset.").size(12.0).color(WARN));
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if button(ui, "Speichern", Btn::Primary, !d.name.trim().is_empty(), 100.0).clicked() {
                        save = true;
                    }
                    if button(ui, "Abbrechen", Btn::Secondary, true, 0.0).clicked() {
                        cancel = true;
                    }
                });
            });
        let done = save && self.save_user_preset(&d.name, d.with_slots);
        if open && !cancel && !done {
            self.save_dialog = Some(d);
        }
    }
}

/// Preset groups per column of the preset menu: neighbouring short lists (an artist with a song
/// or two) share a column, so the menu keeps fitting into the window.
fn preset_columns(sizes: &[usize]) -> Vec<std::ops::Range<usize>> {
    const SHORT: usize = 3;
    /// entries and headers, as many as the longest list has
    const ROWS: usize = 13;
    let mut out: Vec<std::ops::Range<usize>> = Vec::new();
    for (i, &n) in sizes.iter().enumerate() {
        match out.last_mut() {
            Some(c) if n <= SHORT && sizes[c.clone()].iter().all(|&k| k <= SHORT) && sizes[c.start..=i].iter().map(|k| k + 2).sum::<usize>() <= ROWS + 1 => c.end = i + 1,
            _ => out.push(i..i + 1),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_preset_lists_share_a_column() {
        assert_eq!(preset_columns(&[9, 12, 7, 3, 1, 1]), [0..1, 1..2, 2..3, 3..6]);
        // full: the next one starts a new column
        assert_eq!(preset_columns(&[3, 3, 3]), [0..2, 2..3]);
        assert_eq!(preset_columns(&[1, 9, 1]), [0..1, 1..2, 2..3]);
        assert!(preset_columns(&[]).is_empty());
    }
}

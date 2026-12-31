//! The top: logo, preset display, info, undo, A/B, then the prompt line and the chips.

use super::status::StatusKind;
use super::text::split_name;
use super::{VoxGui, CLIPBOARD_EMPTY};
use crate::ai::{AiMode, Config};
use crate::theme::{self, *};
use crate::user_presets;
use egui::{pos2, vec2, Align, Align2, Color32, Layout, Rect, RichText, Sense, Stroke, Ui, UiBuilder};
use nice_plug::context::gui::ParamSetter;

/// Quick refinements: (chip text, what is sent to the AI).
const CHIPS: &[(&str, &str)] = &[
    ("Mehr Hall", "mehr Hall"),
    ("Trockener", "trockener"),
    ("Mehr Tune", "mehr Autotune"),
    ("Weniger Zischen", "weniger Zischen"),
    ("Mehr Air", "mehr Air"),
    ("Wärmer", "wärmer"),
];

impl VoxGui {
    pub(super) fn header(&mut self, ui: &mut Ui, setter: &ParamSetter, r: Rect) {
        let painter = ui.painter().clone();
        let logo = emboss_text(
            &painter,
            pos2(r.left() + 4.0, r.center().y),
            Align2::LEFT_CENTER,
            "VoxChain",
            theme::logo(27.0),
            Color32::from_rgb(0xE9, 0xE0, 0xFF),
        );

        // while Claude works, a preset or A/B switch would be overwritten by its answer
        let busy = self.job.is_running();
        let lcd_r = Rect::from_min_size(pos2(logo.right() + 18.0, r.center().y - 21.0), vec2(300.0, 42.0));
        let resp = ui.interact(lcd_r, ui.scope_id().with("preset_lcd"), if busy { Sense::hover() } else { Sense::click() });
        let resp = if busy {
            resp.on_hover_text("Claude arbeitet noch…")
        } else {
            resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Preset laden oder speichern")
        };
        self.preset_lcd(&painter, lcd_r, resp.hovered() && !busy);
        if resp.clicked() {
            self.user_presets = user_presets::list();
            self.delete_armed = None;
        }
        if !busy {
            self.preset_menu(setter, &resp);
        }

        let rest = Rect::from_min_max(pos2(lcd_r.right() + 10.0, r.top()), r.max);
        ui.scope_builder(UiBuilder::new().max_rect(rest).layout(Layout::left_to_right(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let info = icon_key(ui, Icon::Info, Btn::Secondary, vec2(38.0, 38.0), false, true).on_hover_text("Was die Chain macht");
            if self.info_new {
                ui.painter().circle_filled(info.rect.right_top() + vec2(-7.0, 7.0), 4.0, CANDY);
            }
            if info.clicked() {
                self.show_info = !self.show_info;
                self.info_new = false;
            }
            let undo = icon_key(ui, Icon::Undo, Btn::Secondary, vec2(38.0, 38.0), false, !self.undo.is_empty() || !self.redo.is_empty());
            let undo = undo.on_hover_ui(|ui| {
                ui.label(self.undo_tip());
            });
            if undo.clicked() {
                self.undo(setter);
            } else if undo.secondary_clicked() {
                self.redo(setter);
            }
            ui.add_space(4.0);
            let mut ab: Option<bool> = None; // Some(false) = switch, Some(true) = copy over
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let b_live = self.params.ai.read().ab_b;
                for (is_b, l) in [(false, "A"), (true, "B")] {
                    let on = b_live == is_b;
                    let resp = button_sized(ui, l, if on { Btn::Primary } else { Btn::Secondary }, on || !busy, 36.0, 38.0).on_hover_text(if on {
                        "Aktive Version"
                    } else if busy {
                        "Claude arbeitet noch…"
                    } else {
                        "A/B: umschalten · Rechtsklick: aktive Version hierher kopieren"
                    });
                    if !on && resp.clicked() {
                        ab = Some(false);
                    }
                    if !on && resp.secondary_clicked() {
                        ab = Some(true);
                    }
                }
            });
            match ab {
                Some(false) => self.ab_switch(setter),
                Some(true) => self.ab_copy_to_other(),
                None => {}
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if icon_key(ui, Icon::Gear, Btn::Secondary, vec2(38.0, 38.0), true, true).on_hover_text("Einstellungen").clicked() {
                    if self.show_settings {
                        self.show_settings = false;
                    } else {
                        self.open_settings();
                    }
                }
                if icon_key(ui, Icon::Help, Btn::Secondary, vec2(38.0, 38.0), true, true).on_hover_text("Hilfe").clicked() {
                    if self.show_help {
                        self.show_help = false;
                    } else {
                        self.open_help(None);
                    }
                }
            });
        });
    }

    /// The chain name on a green LCD (title and artist), with a dropdown arrow.
    fn preset_lcd(&self, painter: &egui::Painter, r: Rect, hover: bool) {
        lcd(painter, r, 6.0, 2.0);
        let name = self.current_name();
        let (title, sub) = split_name(&name);
        // "Knot Me *": changed since it was loaded
        let mark = if !title.is_empty() && self.modified() { " *" } else { "" };
        let max_w = r.width() - 46.0;
        let title_w = max_w - if mark.is_empty() { 0.0 } else { text_width(painter, mark, &lcd_font(22.0)) };
        let x = r.left() + 12.0;
        if title.is_empty() {
            painter.text(pos2(x, r.center().y), Align2::LEFT_CENTER, "Preset wählen", lcd_font(22.0), LCD_DIM);
        } else if let Some(sub) = sub {
            painter.text(pos2(x, r.top() + 15.0), Align2::LEFT_CENTER, fit_text(painter, &title, lcd_font(22.0), title_w) + mark, lcd_font(22.0), LCD_INK);
            painter.text(pos2(x, r.top() + 30.0), Align2::LEFT_CENTER, fit_text(painter, &sub, lcd_font(16.0), max_w), lcd_font(16.0), LCD_DIM);
        } else {
            painter.text(pos2(x, r.center().y), Align2::LEFT_CENTER, fit_text(painter, &title, lcd_font(22.0), title_w) + mark, lcd_font(22.0), LCD_INK);
        }
        draw_icon(painter, Rect::from_center_size(pos2(r.right() - 19.0, r.center().y), vec2(16.0, 16.0)), Icon::Chevron, LCD_INK, 14.0);
        if hover {
            painter.rect_stroke(r.shrink(3.0), egui::CornerRadius::same(4), Stroke::new(1.0, with_alpha(LCD_INK, 0.35)), egui::StrokeKind::Inside);
        }
    }

    /// Mode switch, the prompt LCD and the two actions. Returns the LCD's left edge.
    pub(super) fn prompt_bar(&mut self, ui: &mut Ui, setter: &ParamSetter, r: Rect) -> f32 {
        let mut lcd_left = r.left();
        let app = self.config.mode == AiMode::App;
        let running = self.job.is_running();
        let (mut copy, mut go, mut paste_chain) = (false, false, false);
        ui.scope_builder(UiBuilder::new().max_rect(r).layout(Layout::left_to_right(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if let Some(i) = segmented(ui, &["Abo", "API"], if app { 0 } else { 1 }, 42.0) {
                let mode = if i == 0 { AiMode::App } else { AiMode::Api };
                let r = self.save_config(vec![Box::new(move |c: &mut Config| c.mode = mode)]);
                self.status = None;
                if let Err(e) = r {
                    self.set_status(format!("Nicht gespeichert: {e}"), StatusKind::Err);
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if app {
                    if button_sized(ui, "Antwort einfügen", Btn::Secondary, true, 0.0, 39.0)
                        .on_hover_text("Claudes Antwort aus der Zwischenablage übernehmen")
                        .clicked()
                    {
                        paste_chain = true;
                    }
                    if button_sized(ui, "Prompt kopieren", Btn::Primary, true, 0.0, 39.0)
                        .on_hover_text("Prompt für die Claude-App kopieren")
                        .clicked()
                    {
                        copy = true;
                    }
                } else {
                    if button_sized(ui, "Einfügen", Btn::Secondary, true, 0.0, 39.0)
                        .on_hover_text("Text aus der Zwischenablage in die Zeile einfügen")
                        .clicked()
                    {
                        match self.clipboard_text().filter(|t| !t.trim().is_empty()) {
                            Some(t) => {
                                if !self.prompt.is_empty() && !self.prompt.ends_with(' ') {
                                    self.prompt.push(' ');
                                }
                                self.prompt.push_str(t.trim());
                            }
                            None => self.set_status(CLIPBOARD_EMPTY, StatusKind::Err),
                        }
                    }
                    if button_sized(ui, "Chain bauen", Btn::Primary, !running && !self.prompt.trim().is_empty(), 0.0, 39.0).clicked() {
                        go = true;
                    }
                }
                let (lr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::hover());
                lcd_left = lr.left();
                if self.prompt_lcd(ui, lr) {
                    if app {
                        copy = true;
                    } else {
                        go = true;
                    }
                }
            });
        });
        if paste_chain {
            self.paste_chain(setter);
        }
        if copy {
            let p = self.prompt.clone();
            self.copy_app_prompt(p);
        }
        if go && !running {
            let p = self.prompt.clone();
            self.generate(p);
        }
        lcd_left
    }

    /// The prompt line as a green LCD. Returns true when Enter was pressed.
    fn prompt_lcd(&mut self, ui: &mut Ui, r: Rect) -> bool {
        lcd(ui.painter(), r, 6.0, 2.0);
        let has_text = !self.prompt.is_empty();
        let right = if has_text { 36.0 } else { 12.0 };
        let inner = Rect::from_min_max(pos2(r.left() + 12.0, r.top() + 3.0), pos2(r.right() - right, r.bottom() - 3.0));
        let mut enter = false;
        ui.scope_builder(UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)), |ui| {
            // egui paints hints in the weak text colour, whatever colour the hint itself has
            ui.visuals_mut().weak_text_color = Some(LCD_DIM);
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.prompt)
                    .id_salt("prompt")
                    .frame(egui::Frame::NONE)
                    .font(lcd_font(22.0))
                    .text_color(LCD_INK)
                    .hint_text(RichText::new("Wie soll deine Stimme klingen?").font(lcd_font(22.0)))
                    .desired_width(inner.width()),
            );
            enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        });
        if has_text {
            let cr = Rect::from_center_size(pos2(r.right() - 20.0, r.center().y), vec2(22.0, 22.0));
            let c = ui.interact(cr, ui.scope_id().with("prompt_clear"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Leeren");
            draw_icon(ui.painter(), cr, Icon::Close, if c.hovered() { LCD_INK } else { LCD_DIM }, 12.0);
            if c.clicked() {
                self.prompt.clear();
            }
        }
        enter
    }

    /// Quick refinements on the left, status on the right.
    pub(super) fn chips_row(&mut self, ui: &mut Ui, r: Rect, lcd_left: f32) {
        let running = self.job.is_running();
        let mut clicked: Option<&'static str> = None;
        let area = Rect::from_min_max(pos2(lcd_left, r.top()), r.max);
        ui.scope_builder(UiBuilder::new().max_rect(area).layout(Layout::left_to_right(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            for &(label, prompt) in CHIPS {
                if button(ui, label, Btn::Chip, !running, 0.0).clicked() {
                    clicked = Some(prompt);
                }
            }
            ui.add_space(10.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| self.status_line(ui));
        });
        if let Some(p) = clicked {
            // the prompt line keeps what the user is typing
            if self.config.mode == AiMode::App {
                self.copy_app_prompt(p.to_string());
            } else {
                self.generate(p.to_string());
            }
        }
    }
}

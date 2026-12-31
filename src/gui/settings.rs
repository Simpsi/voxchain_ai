//! The settings window and the list "Meine Plugins".

use super::status::StatusKind;
use super::text::plugin_count;
use super::widgets::{row, ROW_H};
use super::{CfgEdit, VoxGui};
use crate::ai::{AiMode, Config, VoiceProfile, MODELS};
use crate::plugins;
use crate::theme::*;
use egui::{vec2, Align, Align2, Color32, Layout, RichText, Ui};

impl VoxGui {
    /// Saves the "Meine Plugins" text.
    pub(super) fn save_plugin_list(&mut self) {
        let list = plugins::parse_lines(&self.plugins_text);
        self.plugins_count = list.len();
        self.plugins_dirty = false;
        if let Err(e) = self.save_config(vec![Box::new(move |c: &mut Config| c.my_plugins = list)]) {
            self.plugins_note = Some(format!("Nicht gespeichert: {e}"));
        }
    }

    pub(super) fn plugins_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_plugins;
        let mut save_now = false;
        let mut use_mine: Option<bool> = None;
        egui::Window::new("Meine Plugins")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(380.0)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if button(ui, "Scannen", Btn::Primary, true, 0.0)
                        .on_hover_text("FL-Plugin-Datenbank und VST3-Ordner lesen")
                        .clicked()
                    {
                        let current = plugins::parse_lines(&self.plugins_text);
                        let found = plugins::scan();
                        let merged = plugins::merge(&current, &found);
                        self.plugins_note = Some(if found.is_empty() {
                            "Nichts gefunden".to_string()
                        } else {
                            format!("{} gefunden, {} neu", found.len(), merged.len() - current.len())
                        });
                        self.plugins_text = merged.join("\n");
                        self.clear_armed = false;
                        save_now = true;
                    }
                    // two clicks, like deleting a preset
                    let armed = self.clear_armed;
                    if button(ui, if armed { "Wirklich leeren?" } else { "Leeren" }, Btn::Secondary, !self.plugins_text.is_empty(), 0.0).clicked() {
                        if armed {
                            self.plugins_text.clear();
                            self.plugins_note = None;
                            save_now = true;
                        }
                        self.clear_armed = !armed;
                    }
                    let mut on = self.config.use_my_plugins;
                    if ui.checkbox(&mut on, USE_MY_PLUGINS).changed() {
                        use_mine = Some(on);
                    }
                });
                if let Some(n) = &self.plugins_note {
                    ui.label(RichText::new(n).size(12.0).color(TEXT_FAINT));
                }
                ui.add_space(4.0);
                egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                    let r = ui.add(
                        egui::TextEdit::multiline(&mut self.plugins_text)
                            .hint_text("Ein Plugin pro Zeile")
                            .desired_rows(16)
                            .desired_width(f32::INFINITY),
                    );
                    if r.changed() {
                        self.plugins_dirty = true;
                        self.clear_armed = false;
                        self.plugins_count = plugins::parse_lines(&self.plugins_text).len();
                    }
                    // saved when leaving the field or closing the window, not on every key
                    if r.lost_focus() && self.plugins_dirty {
                        save_now = true;
                    }
                });
                ui.label(RichText::new(plugin_count(self.plugins_count)).size(12.0).color(TEXT_FAINT));
            });
        if save_now {
            self.save_plugin_list();
        }
        if let Some(on) = use_mine {
            if let Err(e) = self.save_config(vec![Box::new(move |c: &mut Config| c.use_my_plugins = on)]) {
                self.plugins_note = Some(format!("Nicht gespeichert: {e}"));
            }
        }
        if !open {
            self.clear_armed = false;
        }
        self.show_plugins = open;
    }

    pub(super) fn settings_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_settings;
        let mut edits: Vec<CfgEdit> = Vec::new();
        let mut note: Option<(String, StatusKind)> = None;
        let mut open_list = false;
        let mut save_profile = false;
        // only what the window shows, not a copy of the whole analysis every frame
        let (has_vocal, saved) = {
            let ai = self.params.ai.read();
            let a = ai.analysis.as_ref().filter(|a| a.vocal_present);
            let saved = match (&self.config.voice_profile, a) {
                (Some(v), Some(a)) => v.analysis.active_seconds == a.active_seconds && v.analysis.bands_db == a.bands_db,
                _ => false,
            };
            (a.is_some(), saved)
        };
        let section = |ui: &mut Ui, t: &str| {
            ui.label(RichText::new(t).font(bold(14.0)).color(Color32::WHITE));
        };
        egui::Window::new("Einstellungen")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(440.0)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                section(ui, "KI-Modus");
                ui.horizontal(|ui| {
                    for (mode, label) in [(AiMode::App, "Abo (Claude-App)"), (AiMode::Api, "API")] {
                        if ui.radio(self.config.mode == mode, label).clicked() && self.config.mode != mode {
                            edits.push(Box::new(move |c: &mut Config| c.mode = mode));
                        }
                    }
                });
                ui.add_space(4.0);
                ui.separator();
                section(ui, "API-Key");
                ui.label(
                    RichText::new(if self.config.has_key() {
                        format!("Hinterlegt: {}", self.config.masked_key())
                    } else {
                        "Noch keiner hinterlegt.".to_string()
                    })
                    .color(if self.config.has_key() { GOOD } else { WARN }),
                );
                row(ui, ROW_H, |ui| {
                    if ui.button("Aus Zwischenablage einfügen").clicked() {
                        match self.clipboard_text() {
                            Some(t) if t.trim().starts_with("sk-ant-") => {
                                let key = t.trim().to_string();
                                edits.push(Box::new(move |c: &mut Config| {
                                    c.api_key = key;
                                    c.mode = AiMode::Api;
                                }));
                                note = Some(("✔ API-Key gespeichert".into(), StatusKind::Ok));
                            }
                            _ => note = Some(("In der Zwischenablage ist kein Anthropic-Key (beginnt mit sk-ant-).".into(), StatusKind::Err)),
                        }
                    }
                    if self.config.has_key() && ui.button("Löschen").clicked() {
                        edits.push(Box::new(|c: &mut Config| c.api_key.clear()));
                        note = Some(("API-Key gelöscht".into(), StatusKind::Info));
                    }
                });
                row(ui, ROW_H, |ui| {
                    let field = ui.add(egui::TextEdit::singleline(&mut self.key_input).password(true).hint_text("oder hier eintippen").desired_width(290.0));
                    let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if ui.button("Übernehmen").clicked() || enter {
                        let key = self.key_input.trim().to_string();
                        if key.len() > 20 {
                            edits.push(Box::new(move |c: &mut Config| {
                                c.api_key = key;
                                c.mode = AiMode::Api;
                            }));
                            self.key_input.clear();
                            note = Some(("✔ API-Key gespeichert".into(), StatusKind::Ok));
                        } else {
                            note = Some(("Zu kurz für einen API-Key (er beginnt mit sk-ant-).".into(), StatusKind::Err));
                        }
                    }
                });
                ui.hyperlink_to("API-Key erstellen (platform.claude.com)", "https://platform.claude.com/settings/keys");
                ui.add_space(4.0);
                ui.separator();

                section(ui, "Modell");
                for (id, label, _, _) in MODELS {
                    if ui.radio(self.config.model == *id, *label).clicked() && self.config.model != *id {
                        let id = id.to_string();
                        edits.push(Box::new(move |c: &mut Config| c.model = id));
                    }
                }
                ui.add_space(4.0);
                row(ui, ROW_H, |ui| {
                    ui.label("Denktiefe:");
                    for (v, l) in [("low", "schnell"), ("medium", "normal"), ("high", "gründlich")] {
                        if ui.selectable_label(self.config.effort == v, l).clicked() && self.config.effort != v {
                            edits.push(Box::new(move |c: &mut Config| c.effort = v.to_string()));
                        }
                    }
                });
                let mut web = self.config.web_search;
                if ui
                    .checkbox(&mut web, "Web-Recherche für Artists")
                    .on_hover_text("Bei neuen Artists sucht Claude kurz im Web (ca. 1 Cent pro Suche)")
                    .changed()
                {
                    edits.push(Box::new(move |c: &mut Config| c.web_search = web));
                }
                ui.add_space(4.0);
                ui.separator();
                section(ui, "Stimmprofil");
                row(ui, ROW_H, |ui| {
                    match &self.config.voice_profile {
                        Some(v) => {
                            let text = format!("Gespeichert am {}{}", v.date(), v.range().map(|r| format!(" · {r}")).unwrap_or_default());
                            ui.label(RichText::new(text).color(TEXT_DIM));
                        }
                        None => {
                            ui.label(RichText::new("Keins gespeichert").color(TEXT_FAINT));
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if self.config.voice_profile.is_some() && ui.button("Löschen").clicked() {
                            edits.push(Box::new(|c: &mut Config| c.voice_profile = None));
                            note = Some(("Stimmprofil gelöscht".into(), StatusKind::Info));
                        }
                        if ui
                            .add_enabled(has_vocal && !saved, egui::Button::new("Aus Analyse speichern"))
                            .on_hover_text("Stimmlage und Klang deiner Stimme merken. Die KI nutzt das Profil in allen Projekten, wenn keine aktuelle Analyse da ist.")
                            .on_disabled_hover_text(if saved { "Die aktuelle Analyse ist schon gespeichert" } else { "Erst mit Gesang analysieren" })
                            .clicked()
                        {
                            save_profile = true;
                        }
                    });
                });
                ui.add_space(4.0);
                ui.separator();
                section(ui, "Fenstergröße");
                row(ui, ROW_H, |ui| {
                    for z in crate::ai::UI_ZOOMS {
                        let on = (self.config.ui_zoom - z).abs() < 0.001;
                        if ui.selectable_label(on, format!("{:.0} %", z * 100.0)).clicked() && !on {
                            ctx.set_zoom_factor(z);
                            edits.push(Box::new(move |c: &mut Config| c.ui_zoom = z));
                        }
                    }
                });
                ui.add_space(4.0);
                ui.separator();
                section(ui, "Meine Plugins");
                row(ui, ROW_H, |ui| {
                    let mut on = self.config.use_my_plugins;
                    if ui.checkbox(&mut on, USE_MY_PLUGINS).changed() {
                        edits.push(Box::new(move |c: &mut Config| c.use_my_plugins = on));
                    }
                    ui.label(RichText::new(plugin_count(self.config.my_plugins.len())).color(TEXT_FAINT));
                    if ui.button("Liste…").clicked() {
                        open_list = true;
                    }
                });
                // feedback here, the status line is hidden behind this window; its line is always
                // there, so the window (centred) doesn't jump under the mouse
                let (t, k) = self.settings_note.as_ref().map_or((" ", StatusKind::Info), |(t, k)| (t.as_str(), *k));
                ui.add(egui::Label::new(RichText::new(t).size(12.5).color(k.color())).wrap());
            });
        if save_profile {
            let profile = self.params.ai.read().analysis.as_ref().and_then(VoiceProfile::from_analysis);
            if let Some(p) = profile {
                edits.push(Box::new(move |c: &mut Config| c.voice_profile = Some(p)));
                note = Some(("✔ Stimmprofil gespeichert".into(), StatusKind::Ok));
            }
        }
        if !edits.is_empty() {
            match self.save_config(edits) {
                Ok(()) => {
                    note.get_or_insert_with(|| ("✔ Gespeichert".into(), StatusKind::Ok));
                }
                Err(e) => note = Some((format!("Nicht gespeichert: {e}"), StatusKind::Err)),
            }
        }
        if note.is_some() {
            self.settings_note = note;
        }
        self.show_settings = open;
        if open_list {
            self.close_center_windows();
            self.plugins_text = self.config.my_plugins.join("\n");
            self.plugins_count = self.config.my_plugins.len();
            self.plugins_note = None;
            self.plugins_dirty = false;
            self.show_plugins = true;
        }
    }
}

/// One label for the same option in the settings and the plugin list.
const USE_MY_PLUGINS: &str = "In KI-Chains verwenden";

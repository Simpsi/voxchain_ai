//! "Chain": what it does, the AI's answer, and the own plugins it wants.

use super::status::StatusKind;
use super::text::split_name;
use super::widgets::{row, ROW_H};
use super::VoxGui;
use crate::ai::names_match;
use crate::host::{scan, SlotJob, SlotPos};
use crate::model::{ExternalStep, Slot};
use crate::theme::*;
use egui::{vec2, Align, Align2, Color32, Layout, RichText, Ui};

impl VoxGui {
    /// What the chain does, the AI's answer, and the user's own plugins it uses.
    pub(super) fn info_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_info;
        let (name, expl, sources, external) = {
            let ai = self.params.ai.read();
            (ai.chain_name.clone(), ai.explanation.clone(), ai.sources.clone(), ai.external.clone())
        };
        let reply = self.ai_reply.clone();
        egui::Window::new("Chain")
            .id(egui::Id::unique("chain_info"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(440.0)
            .anchor(Align2::LEFT_TOP, vec2(150.0, 70.0))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().max_height(470.0).show(ui, |ui| {
                    if let Some(r) = &reply {
                        ui.label(RichText::new("Antwort der KI").font(bold(14.0)).color(CANDY_LIGHT));
                        ui.label(RichText::new(r).size(13.0));
                        ui.add_space(6.0);
                        ui.separator();
                    }
                    let (title, sub) = split_name(&name);
                    if title.is_empty() {
                        ui.label(RichText::new("Noch keine Chain geladen.").color(TEXT_FAINT));
                    } else {
                        ui.label(RichText::new(title).font(bold(18.0)).color(Color32::WHITE));
                        if let Some(s) = sub {
                            ui.label(RichText::new(s).color(TEXT_FAINT));
                        }
                    }
                    if !expl.is_empty() {
                        ui.add_space(4.0);
                        ui.label(RichText::new(&expl).size(13.0).color(TEXT_DIM));
                    }
                    if !sources.is_empty() {
                        ui.add_space(4.0);
                        for (t, u) in sources.iter().take(5) {
                            let short: String = t.chars().take(56).collect();
                            ui.hyperlink_to(RichText::new(short).size(12.0), u);
                        }
                    }
                    if !external.is_empty() {
                        ui.add_space(6.0);
                        ui.separator();
                        self.external_steps(ui, &name, &external);
                    }
                });
            });
        self.show_info = open;
    }

    /// Own plugins the current chain wants (FL mixer or VoxChain's slots).
    fn external_steps(&mut self, ui: &mut Ui, chain: &str, steps: &[ExternalStep]) {
        row(ui, ROW_H, |ui| {
            ui.label(RichText::new("Deine Plugins").font(bold(14.0)).color(Color32::WHITE));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, "Kopieren", Btn::Chip, true, 0.0).on_hover_text("Anleitung kopieren").clicked() && self.set_clipboard(external_text(chain, steps)) {
                    self.set_status("✔ Anleitung kopiert", StatusKind::Ok);
                }
            });
        });
        let loaded = self.params.slots.0.loaded_aliases();
        let mut load: Option<ExternalStep> = None;
        for (slot, title) in STEP_GROUPS {
            let list: Vec<&ExternalStep> = steps.iter().filter(|s| s.slot == slot).collect();
            if list.is_empty() {
                continue;
            }
            ui.add_space(2.0);
            ui.label(RichText::new(title).size(12.0).color(TEXT_FAINT));
            for st in list {
                let head = match st.replaces.label() {
                    Some(m) => format!("{} · statt {m}", st.plugin),
                    None => st.plugin.clone(),
                };
                let loadable = st.slot.is_internal() && !loaded.iter().any(|n| names_match(n, &st.plugin));
                row(ui, if loadable { ROW_H } else { 0.0 }, |ui| {
                    ui.label(RichText::new(head).font(bold(13.0)).color(TEXT));
                    if loadable {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if button(ui, "In Slot laden", Btn::Chip, true, 0.0).clicked() {
                                load = Some(st.clone());
                            }
                        });
                    }
                });
                if !st.settings.is_empty() {
                    ui.label(RichText::new(&st.settings).size(12.5).color(TEXT_DIM));
                }
            }
        }
        if let Some(st) = load {
            self.load_step(&st);
        }
    }

    /// Loads a plugin the AI placed in a VoxChain slot.
    fn load_step(&mut self, st: &ExternalStep) {
        let list = self.vst3_list.get_or_insert_with(scan::scan);
        let Some(e) = list.iter().find(|e| names_match(&e.name, &st.plugin)).cloned() else {
            self.set_status(format!("{} nicht als VST3 gefunden – im FL-Mixer einsetzen", st.plugin), StatusKind::Err);
            return;
        };
        let slots = self.params.slots.0.clone();
        if slots.first_free().is_none() {
            self.set_status("Alle 4 Plugin-Slots sind belegt", StatusKind::Err);
            return;
        }
        let pos = match st.slot {
            Slot::Pre => SlotPos::Pre,
            Slot::Mid => SlotPos::Mid,
            _ => SlotPos::Post,
        };
        self.set_status(format!("{} wird geladen …", e.name), StatusKind::Info);
        slots.post(SlotJob::Load { path: e.path, class_name: e.class_name, pos, label: e.name });
    }
}

/// Order and titles of own-plugin steps (signal flow).
const STEP_GROUPS: [(Slot, &str); 5] = [
    (Slot::Before, "Vor VoxChain (FL-Mixer)"),
    (Slot::Pre, "In VoxChain · Pre"),
    (Slot::Mid, "In VoxChain · Mid"),
    (Slot::Post, "In VoxChain · Post"),
    (Slot::After, "Nach VoxChain (FL-Mixer)"),
];

/// Plain-text version of the mixer steps for the clipboard.
fn external_text(chain: &str, steps: &[ExternalStep]) -> String {
    let mut t = format!("{chain}: eigene Plugins (FL-Mixer = gleiche Spur wie VoxChain)\n");
    for (slot, title) in STEP_GROUPS {
        let list: Vec<&ExternalStep> = steps.iter().filter(|s| s.slot == slot).collect();
        if list.is_empty() {
            continue;
        }
        t.push_str(&format!("\n{}:\n", title));
        for st in list {
            let repl = st.replaces.label().map(|m| format!(" (statt {m})")).unwrap_or_default();
            t.push_str(&format!("• {}{repl}: {}\n", st.plugin, st.settings));
        }
    }
    t
}

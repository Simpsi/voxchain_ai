//! The status line next to the chips and its message window.

use super::widgets::spinner;
use super::VoxGui;
use crate::ai::AiStatus;
use crate::theme::*;
use egui::{vec2, Align2, Color32, RichText, Sense, Ui};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum StatusKind {
    Info,
    Ok,
    Warn,
    Err,
}

impl StatusKind {
    pub(super) fn color(self) -> Color32 {
        match self {
            StatusKind::Ok => GOOD,
            StatusKind::Warn => WARN,
            StatusKind::Err => BAD,
            StatusKind::Info => TEXT_DIM,
        }
    }
}

/// A message in the status line. Ok and Info fade out after a while, warnings and errors stay
/// until the next action. A click opens the whole message.
pub(super) struct Status {
    /// short (it has to fit next to the chips)
    text: String,
    /// the whole story, if there is more than `text`
    detail: Option<String>,
    kind: StatusKind,
    at: Instant,
}

/// Seconds an Ok/Info message stays before it fades out (over one more second).
const STATUS_FADE_S: f32 = 8.0;

impl VoxGui {
    pub(super) fn set_status(&mut self, text: impl Into<String>, kind: StatusKind) {
        self.status = Some(Status { text: text.into(), detail: None, kind, at: Instant::now() });
        // an opened message was the old one
        self.status_open = false;
    }

    /// A short status line with the whole explanation behind a click.
    pub(super) fn set_status_more(&mut self, text: impl Into<String>, detail: impl Into<String>, kind: StatusKind) {
        self.set_status(text, kind);
        if let Some(s) = self.status.as_mut() {
            s.detail = Some(detail.into());
        }
    }

    /// Stops the request to Claude (its connection is closed). A result that still arrives lands in
    /// the old job, which nothing reads any more, so it can't overwrite later changes.
    fn cancel_job(&mut self) {
        self.job.abort();
        self.set_status("Abgebrochen", StatusKind::Info);
    }

    /// Right to left: what Claude is doing (with "Abbrechen"), or the last message.
    pub(super) fn status_line(&mut self, ui: &mut Ui) {
        let started = match &*self.job.status.lock() {
            AiStatus::Running { started, .. } => Some(*started),
            _ => None,
        };
        if let Some(started) = started {
            if button(ui, "Abbrechen", Btn::Chip, true, 0.0).on_hover_text("Stoppt die Anfrage an Claude").clicked() {
                self.cancel_job();
                return;
            }
            spinner(ui, 14.0, TEXT);
            ui.add(egui::Label::new(RichText::new(format!("Claude baut deine Chain… {:.0} s", started.elapsed().as_secs_f32())).font(body(13.0)).color(TEXT)).truncate());
            return;
        }
        let Some(st) = &self.status else {
            return;
        };
        // Ok and Info fade out (not while the message is open), the others stay
        let age = st.at.elapsed().as_secs_f32();
        let fades = matches!(st.kind, StatusKind::Ok | StatusKind::Info) && !self.status_open;
        let alpha = if fades { (STATUS_FADE_S + 1.0 - age).clamp(0.0, 1.0) } else { 1.0 };
        if alpha <= 0.0 {
            self.status = None;
            return;
        }
        if fades {
            let wait = if age < STATUS_FADE_S { STATUS_FADE_S - age } else { 0.05 };
            ui.ctx().request_repaint_after(Duration::from_secs_f32(wait));
        }
        let col = with_alpha(st.kind.color(), alpha);
        let resp = ui
            .add(egui::Label::new(RichText::new(st.text.as_str()).font(body(13.0)).color(col)).truncate().sense(Sense::click()))
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Ganze Meldung");
        if resp.clicked() {
            self.status_open = !self.status_open;
        }
    }

    /// The whole status message, wrapped.
    pub(super) fn status_window(&mut self, ctx: &egui::Context) {
        let Some(st) = &self.status else {
            self.status_open = false;
            return;
        };
        let text = st.detail.clone().unwrap_or_else(|| st.text.clone());
        let col = st.kind.color();
        let mut open = true;
        egui::Window::new("Meldung")
            .id(egui::Id::unique("status_message"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(380.0)
            .anchor(Align2::RIGHT_TOP, vec2(-16.0, 166.0))
            .show(ctx, |ui| {
                ui.set_max_width(380.0);
                ui.add(egui::Label::new(RichText::new(text).size(13.0).color(col)).wrap());
            });
        if !open {
            self.status_open = false;
        }
    }
}

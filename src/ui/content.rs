//! The middle of the window (docs/ui-handoff.md §5, §11): the tab or the highway, the empty and loading states, and the
//! overlays that never cover the cursor: toasts, the network band, the count-in.

use eframe::egui::{Align2, Rect, Ui, UiBuilder, pos2, vec2};

use super::theme::{BG, BRASS, FAINT, ROW, mono};
use super::{App, FRAME};

#[derive(Default)]
pub struct ContentState {}

impl App {
    pub(super) fn content(&mut self, ui: &mut Ui) {
        let rect = ui.max_rect();
        let p = ui.painter().clone();
        p.rect_filled(rect, 0.0, BG);
        let inner = rect;
        let position = self.position();
        let playing = self.playing();

        if self.cur.loading.is_none() && self.cur.song.is_some() {
            if self.following {
                self.cur.highway.set_position(position);
                self.cur.highway.draw(&p, inner);
            } else {
                ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| self.sheet_view(ui, position, playing));
            }
        } else if self.cur.song.is_none() && self.cur.loading.is_none() {
            p.text(inner.center(), Align2::CENTER_CENTER, "▸ busque uma música para abrir a tablatura", mono(13.0), FAINT);
        }
        // covers the sheet while a song downloads and lays out.
        if let Some(text) = &self.cur.loading {
            p.rect_filled(inner, 0.0, BG);
            p.text(inner.center() - vec2(0.0, 8.0), Align2::CENTER_CENTER, format!("carregando {text}…"), mono(13.0), FAINT);
            let track = Rect::from_center_size(inner.center() + vec2(0.0, 12.0), vec2(160.0, 2.0));
            p.rect_filled(track, 0.0, ROW);
            let t = (self.started.elapsed().as_secs_f32() * 0.8).fract();
            let x0 = track.left() + track.width() * (t * 1.3 - 0.3).max(0.0);
            let x1 = track.left() + track.width() * (t * 1.3).min(1.0);
            p.rect_filled(Rect::from_min_max(pos2(x0, track.top()), pos2(x1, track.bottom())), 0.0, BRASS);
            ui.ctx().request_repaint_after(FRAME);
        }
    }
}

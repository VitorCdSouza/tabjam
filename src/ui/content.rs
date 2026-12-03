//! The middle of the window (docs/ui-handoff.md §5, §11): the tab or the highway, the empty, loading and failed
//! states, and the overlays that never cover the cursor: toasts, the network band, the count-in.

use std::f32::consts::{FRAC_PI_2, TAU};

use eframe::egui::{Align2, Color32, CornerRadius, Pos2, Rect, Sense, Shadow, Shape, Stroke, StrokeKind, Ui, UiBuilder, pos2, vec2};

use super::widgets::{self, icon, text_width};
use super::{App, FRAME, ToastAction, ToastKind};
use crate::state::History;
use crate::theme::color::*;
use crate::theme::{font, motion, radius, text};

// the skeleton systems' fill while a song downloads, as the handoff spells it out (§11).
const SKELETON: Color32 = Color32::from_rgb(0x16, 0x15, 0x13);
const BAND_H: f32 = 64.0;
const TOAST_W: f32 = 400.0;
const RECENT_W: f32 = 520.0;
const RECENT_H: f32 = 56.0;

#[derive(Default)]
pub struct ContentState {}

impl App {
    pub(super) fn content(&mut self, ui: &mut Ui) {
        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0.0, BG_0);
        // the network band pushes the rest down under it.
        let mut area = full;
        if self.net_error.is_some() {
            area.min.y += BAND_H;
        }

        if self.cur.song.is_some() && self.cur.loading.is_none() {
            let position = self.position();
            if self.following {
                let waiting = self.player.as_ref().and_then(|p| p.waiting());
                self.cur.highway.waiting = waiting;
                self.cur.highway.set_position(position);
                let p = ui.painter().with_clip_rect(area);
                self.cur.highway.draw(&p, area);
            } else {
                let playing = self.playing();
                ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
                    ui.set_clip_rect(area);
                    self.sheet_view(ui, position, playing)
                });
            }
        } else if self.cur.loading.is_some() {
            self.loading_view(ui, area);
        } else if let Some(e) = self.cur.load_error.clone() {
            self.failed_view(ui, area, &e);
        } else {
            self.empty_view(ui, area);
        }

        if let Some(left) = self.count_in_left()
            && self.cur.song.is_some()
        {
            self.count_in_overlay(ui, area, left);
        }
        if self.net_error.is_some() {
            self.network_band(ui, Rect::from_min_max(full.min, pos2(full.right(), full.top() + BAND_H)));
        }
        self.toasts_overlay(ui, area);
    }

    // ------------------------------------------------------------------ empty (§11 "Sem música")

    fn empty_view(&mut self, ui: &mut Ui, area: Rect) {
        let recents: Vec<_> = self.history.iter().take(3).cloned().collect();
        let list_h = if recents.is_empty() { 0.0 } else { 40.0 + 28.0 + recents.len() as f32 * (RECENT_H + 4.0) };
        let total = 72.0 + 24.0 + 28.0 + 8.0 + 22.0 + 28.0 + 48.0 + list_h;
        let cx = area.center().x;
        let mut y = (area.center().y - total / 2.0).max(area.top() + 24.0);
        let p = ui.painter().clone();

        let circle = pos2(cx, y + 36.0);
        p.circle_filled(circle, 36.0, BG_2);
        icon::tab_view(&p, Rect::from_center_size(circle, vec2(34.0, 34.0)), ACCENT);
        y += 72.0 + 24.0;
        p.text(pos2(cx, y), Align2::CENTER_TOP, "Nenhuma música aberta", text::title(), TEXT_1);
        y += 28.0 + 8.0;
        p.text(pos2(cx, y), Align2::CENTER_TOP, "Busque uma música ou volte a uma recente.", text::body(), TEXT_2);
        y += 22.0 + 28.0;

        let label = "Buscar música  /";
        let bw = text_width(&p, label, &font::ui_bold(17.0)) + 40.0;
        let button = Rect::from_min_size(pos2(cx - bw / 2.0, y), vec2(bw, 48.0));
        if ui.scope_builder(UiBuilder::new().max_rect(button), |ui| widgets::primary_button(ui, label, true)).inner.clicked() {
            self.focus = false;
            self.open_search();
        }
        y += 48.0 + 40.0;

        if recents.is_empty() {
            return;
        }
        let left = cx - RECENT_W / 2.0;
        widgets::overline(&p, pos2(left + 16.0, y), Align2::LEFT_TOP, "Recentes", TEXT_3);
        y += 28.0;
        let mut open = None;
        let mut forget = None;
        for (i, song) in recents.iter().enumerate() {
            let row = Rect::from_min_size(pos2(left, y), vec2(RECENT_W, RECENT_H));
            let resp = ui.interact(row, ui.scope_id().with(("recent", song.song_id)), Sense::click());
            let x_rect = Rect::from_center_size(pos2(row.right() - 28.0, row.center().y), vec2(44.0, 44.0));
            let x_resp = ui.interact(x_rect, ui.scope_id().with(("forget", song.song_id)), Sense::click()).on_hover_text("Tirar dos recentes");
            if resp.hovered() || x_resp.hovered() {
                p.rect_filled(row, radius::MD, BG_3);
            }
            if resp.has_focus() {
                widgets::focus_ring(&p, row, radius::MD);
            }
            let text_w = RECENT_W - 16.0 - 60.0;
            let title = widgets::elide(&p, &song.title, &font::ui_semibold(16.0), text_w);
            p.text(pos2(row.left() + 16.0, row.top() + 9.0), Align2::LEFT_TOP, title, font::ui_semibold(16.0), TEXT_1);
            let artist = widgets::elide(&p, &song.artist, &text::label(), text_w);
            p.text(pos2(row.left() + 16.0, row.top() + 30.0), Align2::LEFT_TOP, artist, text::label(), TEXT_2);
            if x_resp.hovered() {
                p.rect_filled(x_rect.shrink(6.0), radius::SM, BG_2);
            }
            icon::close(&p, Rect::from_center_size(x_rect.center(), vec2(18.0, 18.0)), if x_resp.hovered() { TEXT_1 } else { TEXT_3 });
            if x_resp.clicked() {
                forget = Some(i);
            } else if resp.clicked() {
                open = Some(song.clone());
            }
            if i + 1 < recents.len() {
                p.hline(row.x_range().shrink(16.0), row.bottom() + 2.0, Stroke::new(1.0, LINE_FAINT));
            }
            y += RECENT_H + 4.0;
        }
        if let Some(i) = forget {
            self.history.remove(i);
            History::save(&self.history);
        } else if let Some(song) = open {
            self.open_song(song.song_id, Some(song.clone()), None, false);
        }
    }

    // ------------------------------------------------------------------ loading (§11 "Carregando")

    fn loading_view(&mut self, ui: &mut Ui, area: Rect) {
        let p = ui.painter().with_clip_rect(area);
        let inner = area.shrink2(vec2(28.0, 0.0));
        let top = area.top() + 24.0;

        widgets::spinner(ui, pos2(inner.left() + 16.0, top + 22.0), 14.0, 3.0, ACCENT, LINE);
        let tx = inner.left() + 48.0;
        p.text(pos2(tx, top + 1.0), Align2::LEFT_TOP, "Baixando a tablatura do Songsterr…", text::heading(), TEXT_1);
        let mut name = self.cur.loading.clone().unwrap_or_default();
        if name.is_empty()
            && let Some(t) = self.tabs.get(self.active)
        {
            name = if t.artist.is_empty() { t.title.clone() } else { format!("{} — {}", t.title, t.artist) };
        }
        p.text(pos2(tx, top + 28.0), Align2::LEFT_TOP, name, text::label(), TEXT_2);

        let bw = text_width(&p, "Cancelar", &text::control()) + 32.0;
        let cancel = Rect::from_min_size(pos2(inner.right() - bw, top), vec2(bw, 44.0));
        if ui.scope_builder(UiBuilder::new().max_rect(cancel), |ui| widgets::secondary_button(ui, "Cancelar", 44.0, true)).inner.clicked() {
            self.cancel_load();
            return;
        }

        // an indeterminate bar: a third of the track sweeping across.
        let track = Rect::from_min_size(pos2(inner.left(), top + 64.0), vec2(inner.width(), 6.0));
        p.rect_filled(track, 3, LINE);
        let t = (ui.input(|i| i.time) as f32 * 0.7).fract();
        let x0 = track.left() + track.width() * (t * 1.4 - 0.4).max(0.0);
        let x1 = track.left() + track.width() * (t * 1.4).min(1.0);
        p.rect_filled(Rect::from_min_max(pos2(x0, track.top()), pos2(x1, track.bottom())), 3, ACCENT);
        ui.ctx().request_repaint_after(FRAME);

        // two systems' skeletons where the tab will come.
        let mut y = track.bottom() + 28.0;
        for system in 0..2 {
            let r = Rect::from_min_size(pos2(inner.left(), y), vec2(inner.width(), 196.0));
            skeleton_system(&p, r, system);
            y += 196.0 + 20.0;
        }
    }

    // ------------------------------------------------------------------ failed

    fn failed_view(&mut self, ui: &mut Ui, area: Rect, error: &str) {
        let p = ui.painter().clone();
        let cx = area.center().x;
        let detail = p.layout(error.to_owned(), text::label(), TEXT_2, 520.0);
        let total = 72.0 + 24.0 + 28.0 + 10.0 + detail.size().y + 28.0 + 48.0;
        let mut y = (area.center().y - total / 2.0).max(area.top() + 24.0);
        let circle = pos2(cx, y + 36.0);
        p.circle_filled(circle, 36.0, BG_2);
        icon::wifi_off(&p, Rect::from_center_size(circle, vec2(32.0, 32.0)), MISS);
        y += 72.0 + 24.0;
        p.text(pos2(cx, y), Align2::CENTER_TOP, "Não deu para abrir a música", text::title(), TEXT_1);
        y += 28.0 + 10.0;
        let dh = detail.size().y;
        p.galley(pos2(cx - detail.size().x / 2.0, y), detail, TEXT_2);
        y += dh + 28.0;

        let retry = "Tentar de novo";
        let close = "Fechar aba";
        let rw = text_width(&p, retry, &font::ui_bold(17.0)) + 40.0;
        let cw = text_width(&p, close, &text::control()) + 32.0;
        let left = cx - (rw + 12.0 + cw) / 2.0;
        let r1 = Rect::from_min_size(pos2(left, y), vec2(rw, 48.0));
        let r2 = Rect::from_min_size(pos2(left + rw + 12.0, y + 2.0), vec2(cw, 44.0));
        if ui.scope_builder(UiBuilder::new().max_rect(r1), |ui| widgets::primary_button(ui, retry, true)).inner.clicked() {
            self.retry_load();
        } else if ui.scope_builder(UiBuilder::new().max_rect(r2), |ui| widgets::secondary_button(ui, close, 44.0, true)).inner.clicked() {
            self.close_tab(self.active);
        }
    }

    // ------------------------------------------------------------------ network band (§5.3)

    fn network_band(&mut self, ui: &mut Ui, band: Rect) {
        let p = ui.painter().clone();
        p.rect_filled(band, 0.0, ALERT_BG);
        p.hline(band.x_range(), band.bottom() - 0.5, Stroke::new(1.0, ALERT_LINE));
        icon::wifi_off(&p, Rect::from_center_size(pos2(band.left() + 32.0, band.center().y), vec2(24.0, 24.0)), MISS);
        let label = "Tentar de novo";
        let bw = text_width(&p, label, &text::control()) + 32.0;
        let button = Rect::from_min_size(pos2(band.right() - 20.0 - bw, band.center().y - 18.0), vec2(bw, 36.0));
        let tx = band.left() + 60.0;
        p.text(pos2(tx, band.top() + 11.0), Align2::LEFT_TOP, "Sem conexão com o Songsterr", font::ui_semibold(16.0), TEXT_1);
        let detail = self.net_error.clone().unwrap_or_default();
        let detail = widgets::elide(&p, &detail, &text::label(), button.left() - 24.0 - tx);
        p.text(pos2(tx, band.top() + 33.0), Align2::LEFT_TOP, detail, text::label(), ALERT_TEXT_2);
        if ui.scope_builder(UiBuilder::new().max_rect(button), |ui| widgets::secondary_button(ui, label, 36.0, true)).inner.clicked() {
            if self.cur.load_error.is_some() {
                self.retry_load();
            } else {
                self.search.searched = None;
                self.run_search();
            }
        }
    }

    // ------------------------------------------------------------------ toasts (§5.3)

    fn toasts_overlay(&mut self, ui: &mut Ui, area: Rect) {
        if self.toasts.is_empty() {
            return;
        }
        let p = ui.painter().clone();
        let mut bottom = area.bottom() - 20.0;
        let right = area.right() - 24.0;
        let mut act: Option<(usize, ToastAction)> = None;
        let mut dismiss = None;
        // the newest at the bottom, the older ones stacked above it.
        for i in (0..self.toasts.len()).rev() {
            let t = &self.toasts[i];
            let closable = t.kind == ToastKind::Error;
            let text_w = TOAST_W - 16.0 - 28.0 - 12.0 - 16.0 - if closable { 32.0 } else { 0.0 };
            let title = p.layout(t.title.clone(), font::ui_semibold(16.0), TEXT_1, text_w);
            let detail = (!t.detail.is_empty()).then(|| p.layout(t.detail.clone(), text::label(), TEXT_2, text_w));
            let mut h = title.size().y + detail.as_ref().map(|d| 4.0 + d.size().y).unwrap_or(0.0);
            if t.action.is_some() {
                h += 12.0 + 36.0;
            }
            let h = h.max(28.0) + 32.0;
            let rect = Rect::from_min_max(pos2(right - TOAST_W, bottom - h), pos2(right, bottom));
            bottom = rect.top() - 12.0;

            p.add(Shadow { offset: [0, 14], blur: 36, spread: 0, color: SHADOW }.as_shape(rect, CornerRadius::same(radius::LG)));
            p.rect(rect, radius::LG, BG_2, Stroke::new(1.0, LINE_STRONG), StrokeKind::Inside);
            // block the clicks under the toast.
            ui.interact(rect, ui.scope_id().with(("toast", i)), Sense::click());

            let (color, mark) = match t.kind {
                ToastKind::Success => (HIT, "✓"),
                ToastKind::Error => (MISS, "✗"),
                ToastKind::Warn => (WARN, "!"),
                ToastKind::Info => (ACCENT, "i"),
            };
            let ic = pos2(rect.left() + 16.0 + 14.0, rect.top() + 16.0 + 14.0);
            p.circle_filled(ic, 14.0, with_alpha(color, 0.2));
            let glyph = Rect::from_center_size(ic, vec2(16.0, 16.0));
            match t.kind {
                ToastKind::Success => icon::check(&p, glyph, color),
                ToastKind::Error => icon::close(&p, glyph.shrink(1.0), color),
                _ => {
                    p.text(ic, Align2::CENTER_CENTER, mark, font::ui_bold(17.0), color);
                }
            }

            let tx = rect.left() + 16.0 + 28.0 + 12.0;
            let mut y = rect.top() + 16.0 + (if detail.is_none() && t.action.is_none() { (28.0 - title.size().y).max(0.0) / 2.0 } else { 0.0 });
            let th = title.size().y;
            p.galley(pos2(tx, y), title, TEXT_1);
            y += th;
            if let Some(d) = detail {
                let dh = d.size().y;
                p.galley(pos2(tx, y + 4.0), d, TEXT_2);
                y += 4.0 + dh;
            }
            if let Some((label, action)) = &t.action {
                let bw = text_width(&p, label, &text::control()) + 32.0;
                let br = Rect::from_min_size(pos2(tx, y + 12.0), vec2(bw.min(text_w), 36.0));
                let label = label.clone();
                let action = action.clone();
                if ui.scope_builder(UiBuilder::new().max_rect(br), |ui| widgets::secondary_button_wide(ui, &label, br.width(), 36.0, true)).inner.clicked() {
                    act = Some((i, action));
                }
            }
            if closable {
                let cr = Rect::from_center_size(pos2(rect.right() - 26.0, rect.top() + 26.0), vec2(44.0, 44.0));
                let resp = ui.interact(cr, ui.scope_id().with(("toast-close", i)), Sense::click()).on_hover_text("Fechar");
                if resp.hovered() {
                    p.rect_filled(Rect::from_center_size(cr.center(), vec2(32.0, 32.0)), radius::SM, BG_3);
                }
                icon::close(&p, Rect::from_center_size(cr.center(), vec2(16.0, 16.0)), if resp.hovered() { TEXT_1 } else { TEXT_3 });
                if resp.clicked() {
                    dismiss = Some(i);
                }
            }
        }
        if let Some(i) = dismiss {
            self.toasts.remove(i);
        }
        if let Some((i, action)) = act {
            if i < self.toasts.len() {
                self.toasts.remove(i);
            }
            match action {
                ToastAction::Retry => {
                    // a song that came in fine is not asked for again.
                    if self.cur.load_error.is_some() {
                        self.retry_load();
                    }
                    if self.search.open {
                        self.search.searched = None;
                        self.run_search();
                    }
                }
                ToastAction::CopyToneSlot => {
                    self.show_pedal(true);
                    if let Some(p) = &mut self.pedal {
                        p.start_copy_tone_slot();
                    }
                }
                ToastAction::OpenPedal => self.show_pedal(true),
            }
        }
    }

    // ------------------------------------------------------------------ count-in (§11 "Contagem")

    fn count_in_overlay(&mut self, ui: &mut Ui, area: Rect, left: f64) {
        let p = ui.painter().with_clip_rect(area);
        p.rect_filled(area, 0.0, with_alpha(BG_DEEP, 0.55));
        // the clicks under the veil stay there.
        ui.interact(area, ui.scope_id().with("count-in"), Sense::click());
        let total = motion::COUNT_IN;
        let left = left as f32;
        let shown = left.ceil().max(1.0) as u32;
        let height = 210.0 + 32.0 + 26.0 + 20.0 + 18.0 + 20.0 + 20.0;
        let top = area.center().y - height / 2.0;
        let c = pos2(area.center().x, top + 105.0);
        // a darker ground under the ring and the words, so they read over a busy tab.
        let words = Rect::from_min_max(pos2(c.x - 230.0, top + 210.0 + 14.0), pos2(c.x + 230.0, top + height + 14.0));
        p.rect_filled(words, radius::XL, with_alpha(BG_DEEP, 0.6));
        p.circle_filled(c, 105.0, with_alpha(BG_DEEP, 0.6));
        p.circle_stroke(c, 102.0, Stroke::new(6.0, LINE));
        let done = ((total - left) / total).clamp(0.0, 1.0);
        if done > 0.0 {
            p.add(Shape::line(arc(c, 102.0, done), Stroke::new(6.0, ACCENT)));
        }
        p.text(c, Align2::CENTER_CENTER, shown.to_string(), text::count_in(), ACCENT);
        let mut y = top + 210.0 + 32.0;
        let bar = self.cur.highway.bar_number_at(self.position()).unwrap_or(1);
        p.text(pos2(c.x, y), Align2::CENTER_TOP, format!("Prepare-se · começa no compasso {bar}"), text::heading(), TEXT_1);
        y += 26.0 + 20.0;
        let past = (total.round() as u32).saturating_sub(shown).min(4);
        for i in 0..4u32 {
            let x = c.x + (i as f32 - 1.5) * (18.0 + 14.0);
            p.circle_filled(pos2(x, y + 9.0), 9.0, if i < past { ACCENT } else { LINE });
        }
        y += 18.0 + 20.0;
        p.text(pos2(c.x, y), Align2::CENTER_TOP, "Espaço pausa · Esc cancela", text::label(), TEXT_2);
    }
}

// an arc from the top of the circle, clockwise, over `fraction` of the turn.
fn arc(c: Pos2, r: f32, fraction: f32) -> Vec<Pos2> {
    let n = ((fraction * 96.0).ceil() as usize).max(2);
    (0..=n)
        .map(|k| {
            let a = -FRAC_PI_2 + k as f32 / n as f32 * fraction * TAU;
            c + vec2(a.cos(), a.sin()) * r
        })
        .collect()
}

// a tab system as a placeholder: the strings, some bar lines and fret-sized blocks.
fn skeleton_system(p: &eframe::egui::Painter, r: Rect, seed: usize) {
    p.rect_filled(r, radius::LG, SKELETON);
    let first = r.top() + 44.0;
    let (left, right) = (r.left() + 52.0, r.right() - 16.0);
    for s in 0..6 {
        p.hline(left..=right, first + s as f32 * 22.0, Stroke::new(1.0, LINE_FAINT));
        p.rect_filled(Rect::from_center_size(pos2(r.left() + 26.0, first + s as f32 * 22.0), vec2(12.0, 12.0)), 3, LINE_FAINT);
    }
    let bars = 4;
    let bar_w = (right - left) / bars as f32;
    for b in 0..=bars {
        let x = left + b as f32 * bar_w;
        p.vline(x, first..=first + 110.0, Stroke::new(2.0, LINE_FAINT));
    }
    let cols = ((right - left) / 56.0) as usize;
    for col in 0..cols {
        let x = left + 28.0 + col as f32 * 56.0;
        if ((x - left) % bar_w) < 14.0 {
            continue;
        }
        let s = (col * 7 + seed * 3 + col / 3) % 6;
        p.rect_filled(Rect::from_center_size(pos2(x, first + s as f32 * 22.0), vec2(18.0, 20.0)), 5, LINE_FAINT);
        if col % 4 == seed % 4 {
            let s2 = (s + 2) % 6;
            p.rect_filled(Rect::from_center_size(pos2(x, first + s2 as f32 * 22.0), vec2(18.0, 20.0)), 5, LINE_FAINT);
        }
        p.rect_filled(Rect::from_min_size(pos2(x - 1.0, r.top() + 162.0), vec2(2.0, 16.0)), 0, LINE_FAINT);
    }
    // the bar numbers' and chords' places.
    for b in 0..bars {
        p.rect_filled(Rect::from_min_size(pos2(left + b as f32 * bar_w + 8.0, r.top() + 8.0), vec2(48.0, 14.0)), 4, LINE_FAINT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arc_starts_at_the_top() {
        let pts = arc(pos2(0.0, 0.0), 10.0, 0.25);
        assert!((pts[0].y + 10.0).abs() < 1e-4);
        let end = pts.last().unwrap();
        assert!((end.x - 10.0).abs() < 1e-3 && end.y.abs() < 1e-3);
    }
}

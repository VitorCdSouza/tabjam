//! The tab in the middle (docs/ui-handoff.md §5.1): the scrolling page of systems, ctrl+scroll zoom, a click on a
//! beat to seek, the chord popover; `sheet.rs` lays it out and draws it.

use std::time::Instant;

use eframe::egui::{self, Key, Modifiers, Order, Rect, RichText, Sense, Stroke, Ui, emath::TSTransform, vec2};

use super::theme::{BG, FAINT, INK, SUBTLE, bold, mono};
use super::{App, ZOOM, ZOOM_STEP, chord_diagram, sheet};
use super::sheet::{CursorMap, Layout as SheetLayout};
use crate::state::Zoom;

impl App {
    // ctrl+scroll over the tab zooms it, keeping the line under the pointer in place; ctrl+plus, minus and 0 do too.
    // The rest of the window keeps its size.
    pub(super) fn zoom_sheet(&mut self, ui: &Ui) {
        let typing = ui.ctx().memory(|m| m.focused().is_some());
        let area = ui.max_rect();
        let (delta, pointer) = ui.input_mut(|i| {
            let mut delta = if i.pointer.hover_pos().is_some_and(|p| area.contains(p)) { i.zoom_delta() } else { 1.0 };
            if !typing {
                if i.consume_key(Modifiers::COMMAND, Key::Plus) || i.consume_key(Modifiers::COMMAND, Key::Equals) {
                    delta = ZOOM_STEP;
                } else if i.consume_key(Modifiers::COMMAND, Key::Minus) {
                    delta = 1.0 / ZOOM_STEP;
                } else if i.consume_key(Modifiers::COMMAND, Key::Num0) {
                    delta = 1.0 / self.zoom;
                }
            }
            (delta, i.pointer.hover_pos())
        });
        if delta == 1.0 {
            return;
        }
        let zoom = (self.zoom * delta).clamp(*ZOOM.start(), *ZOOM.end());
        if zoom == self.zoom {
            return;
        }
        let anchor = pointer.filter(|p| area.contains(*p)).map_or(0.0, |p| p.y - area.top());
        self.scroll_to = Some(((self.scroll_now + anchor) * zoom / self.zoom - anchor).max(0.0));
        self.scroll_anim = None;
        self.zoom = zoom;
        Zoom::save(zoom);
    }

    pub(super) fn sheet_view(&mut self, ui: &mut Ui, position: f64, playing: bool) {
        self.zoom_sheet(ui);
        let z = self.zoom;
        let width = ui.available_width().floor();
        // the page is laid out narrower by the zoom, then drawn larger by it.
        let page_w = (width / z).floor();
        let Some(song) = &self.cur.song else { return };
        let track = &song.score.tracks[self.cur.track];
        let stale = self.cur.sheet.as_ref().is_none_or(|s| (s.2 - page_w).abs() > 1.0 || s.3 != self.cur.track);
        if stale {
            let layout = SheetLayout::new(&song.score, track, page_w);
            let cursor = CursorMap::new(&layout, &song.timeline);
            self.cur.sheet = Some((layout, cursor, page_w, self.cur.track));
        }
        let (layout, cursor_map, _, _) = self.cur.sheet.as_ref().unwrap();
        let cursor = if position > 0.0 || playing { cursor_map.at(position) } else { None };

        // the system the cursor is on comes up to the top as the song moves to it.
        let view_h = ui.available_height();
        if let Some(c) = cursor
            && let Some(bb) = layout.bars.get(c.bar)
        {
            if self.last_system != Some(bb.system) {
                let system = &layout.systems[bb.system];
                let (top, bottom) = (system.top * z, system.bottom * z);
                let visible = top >= self.scroll_now && bottom <= self.scroll_now + view_h;
                if playing || !visible {
                    let target = (top - 12.0).clamp(0.0, (layout.height * z - view_h).max(0.0));
                    self.scroll_anim = Some((self.scroll_now, target, Instant::now()));
                }
                self.last_system = Some(bb.system);
            }
        }
        let mut area = egui::ScrollArea::vertical().id_salt(("sheet", self.cur.track)).auto_shrink([false, false]);
        if let Some(y) = self.scroll_to.take() {
            area = area.vertical_scroll_offset(y);
            self.scroll_anim = None;
        } else if let Some((from, to, at)) = self.scroll_anim {
            let k = (at.elapsed().as_secs_f32() / 0.35).min(1.0);
            let eased = 1.0 - (1.0 - k).powi(3);
            area = area.vertical_scroll_offset(from + (to - from) * eased);
            if k >= 1.0 {
                self.scroll_anim = None;
            }
        }
        let song = self.cur.song.as_ref().unwrap();
        let (layout, cursor_map, _, _) = self.cur.sheet.as_ref().unwrap();
        let mut seek_to = None;
        let output = area.show_viewport(ui, |ui, viewport| {
            let origin = ui.max_rect().min.to_vec2();
            let (rect, response) = ui.allocate_exact_size(vec2(width, layout.height * z), Sense::click());
            let paint = sheet::Paint { score: &song.score, track, layout, cursor };
            // the zoom about the page's corner: what the pen draws through, undone for the pointer.
            let zoom = TSTransform::new(origin * (1.0 - z), z);
            let visible = Rect::from_min_max((viewport.min.to_vec2() / z).to_pos2(), (viewport.max.to_vec2() / z).to_pos2());
            let spots = paint.draw(&sheet::Pen::new(ui.painter(), origin, z), origin, visible);
            if response.clicked()
                && let Some(p) = response.interact_pointer_pos()
                && let Some((bar, tick)) = layout.hit(zoom.inverse() * p - origin)
            {
                seek_to = cursor_map.time_of(bar, tick, &song.timeline, position);
            }
            // the chord under the pointer: its name, how to hold it in the track's tuning and which finger is which.
            if let Some(hover) = response.hover_pos()
                && let Some(spot) = spots.iter().find(|s| s.rect.contains(zoom.inverse() * hover))
            {
                chord_tooltip(ui.ctx(), &spot.name, &track.tuning, zoom * spot.rect);
            }
            let _ = rect;
        });
        self.scroll_now = output.state.offset().y;
        if let Some(ms) = seek_to {
            self.seek(ms);
        }
    }
}

fn chord_tooltip(ctx: &egui::Context, name: &str, tuning: &[i32], near: Rect) {
    egui::Area::new(egui::Id::new("chord-hint")).order(Order::Tooltip).fixed_pos(near.left_bottom() + vec2(0.0, 6.0)).show(ctx, |ui| {
        egui::Frame::new().fill(BG).stroke(Stroke::new(1.0, FAINT)).inner_margin(10).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.label(RichText::new(name).font(bold(13.0)).color(INK));
            match crate::chords::shape(name, tuning) {
                Some(shape) => {
                    chord_diagram::show(ui, &shape);
                    ui.label(RichText::new("1 indicador · 2 médio\n3 anelar · 4 mínimo").font(mono(11.0)).color(SUBTLE));
                }
                None => {
                    ui.label(RichText::new("não sei montar esse acorde").font(mono(11.0)).color(SUBTLE));
                }
            }
        });
    });
}

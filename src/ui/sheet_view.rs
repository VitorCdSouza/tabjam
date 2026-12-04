//! The tab in the middle (docs/ui-handoff.md §5.1): the info line that stays over the page (section, tempo, tuning,
//! time signature), the scrolling page of systems, ctrl+scroll zoom, a click on a beat to seek, and the chord
//! popover; `sheet.rs` lays the page out and draws it, `chord_diagram.rs` draws the popover.

use std::time::Instant;

use eframe::egui::{self, Align2, Key, Modifiers, Painter, Rect, Sense, Shape, Ui, UiBuilder, emath::TSTransform, pos2, vec2};

use super::sheet::{self, CursorMap, Layout as SheetLayout};
use super::{App, ZOOM, ZOOM_STEP, chord_diagram, widgets};
use crate::state::Zoom;
use crate::theme::{color::*, font, radius, text};

const HINT: &str = "Ctrl + rolar: zoom · clique numa batida para ir até ela";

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

    /// The middle with the tab: the info line on top, the page under it. `ui.max_rect()` is the whole middle.
    pub(super) fn sheet_view(&mut self, ui: &mut Ui, position: f64, playing: bool) {
        let area = ui.max_rect();
        let info = Rect::from_min_size(
            area.min + vec2(sheet::PAD_X, sheet::PAD_TOP),
            vec2((area.width() - 2.0 * sheet::PAD_X).max(0.0), sheet::INFO_H),
        );
        let page = Rect::from_min_max(pos2(area.left(), info.bottom()), area.max);
        let bar = ui.scope_builder(UiBuilder::new().max_rect(page), |ui| self.sheet_page(ui, position, playing)).inner;
        self.info_line(ui.painter(), info, bar.unwrap_or(0));
    }

    // "INTRO  ♩ = 120 · tocando a 90 | Afinação padrão | 4/4", for the bar the cursor is in, and the hint on the right.
    fn info_line(&self, p: &Painter, rect: Rect, bar: usize) {
        let Some(song) = &self.cur.song else { return };
        let score = &song.score;
        let Some(track) = score.tracks.get(self.cur.track) else { return };
        let cy = rect.center().y;
        let mut x = rect.left();
        if let Some(section) = sheet::section_at(score, bar) {
            let galley = p.layout_no_wrap(section.to_uppercase(), text::overline(), ON_ACCENT);
            let tag = Rect::from_min_size(pos2(x, cy - 12.0), vec2(galley.size().x + 16.0, 24.0));
            p.rect_filled(tag, radius::XS, ACCENT);
            p.galley(tag.center() - galley.size() / 2.0, galley, ON_ACCENT);
            x = tag.right() + 14.0;
        }
        let font = font::ui(15.0);
        let mut first = true;
        let mut sep = |x: &mut f32| {
            if !first {
                let r = p.text(pos2(*x + 12.0, cy), Align2::LEFT_CENTER, "|", font.clone(), LINE);
                *x = r.right() + 12.0;
            }
            first = false;
        };
        if let Some(bpm) = sheet::tempo_at(score, bar) {
            sep(&mut x);
            let add = |s: Shape| {
                p.add(s);
            };
            x += sheet::quarter_note(&add, pos2(x, cy), 15.0, TEXT_2) + 5.0;
            let now = (bpm * self.cur.speed as f64 / 100.0).round();
            let r = p.text(pos2(x, cy), Align2::LEFT_CENTER, format!("= {} · tocando a {now}", bpm.round()), font.clone(), TEXT_2);
            x = r.right();
        }
        if !track.is_drums && !track.tuning.is_empty() {
            sep(&mut x);
            x = p.text(pos2(x, cy), Align2::LEFT_CENTER, sheet::tuning_text(&track.tuning), font.clone(), TEXT_2).right();
        }
        if let Some(mb) = score.master_bars.get(bar) {
            sep(&mut x);
            x = p.text(pos2(x, cy), Align2::LEFT_CENTER, format!("{}/{}", mb.num, mb.den), font.clone(), TEXT_2).right();
        }
        // the hint only where it fits beside the rest.
        if x + 32.0 + widgets::text_width(p, HINT, &text::caption()) <= rect.right() {
            p.text(pos2(rect.right(), cy), Align2::RIGHT_CENTER, HINT, text::caption(), TEXT_3);
        }
    }

    // the scrolling page; gives back the bar the cursor is in.
    fn sheet_page(&mut self, ui: &mut Ui, position: f64, playing: bool) -> Option<usize> {
        self.zoom_sheet(ui);
        let z = self.zoom;
        let width = ui.available_width().floor();
        // the page is laid out narrower by the zoom, then drawn larger by it.
        let page_w = (width / z).floor();
        let song = self.cur.song.as_ref()?;
        let track = song.score.tracks.get(self.cur.track)?;
        // laid out again only when the width (the pedal panel opening, the window, the zoom) or the track changes.
        let stale = self.cur.sheet.as_ref().is_none_or(|s| (s.2 - page_w).abs() > 1.0 || s.3 != self.cur.track);
        if stale {
            let layout = SheetLayout::new(&song.score, track, page_w);
            let cursor = CursorMap::new(&layout, &song.timeline);
            self.cur.sheet = Some((layout, cursor, page_w, self.cur.track));
        }
        let (layout, cursor_map, _, _) = self.cur.sheet.as_ref().unwrap();
        let cursor = cursor_map.at(position);

        // the system the cursor is on comes up to the top as the song moves to it.
        let view_h = ui.available_height();
        if let Some(c) = cursor
            && let Some(bb) = layout.bars.get(c.bar)
            && self.last_system != Some(bb.system)
        {
            let system = &layout.systems[bb.system];
            let (top, bottom) = (system.top * z, system.bottom * z);
            let visible = top >= self.scroll_now && bottom <= self.scroll_now + view_h;
            if playing || !visible {
                let target = ((system.top - sheet::GAP) * z).clamp(0.0, (layout.height * z - view_h).max(0.0));
                self.scroll_anim = Some((self.scroll_now, target, Instant::now()));
            }
            self.last_system = Some(bb.system);
        }
        // the tab's scroll bar stays in sight (the user asked): floating over the page's right margin, so the layout
        // keeps its width, but drawn even when the pointer is elsewhere.
        ui.spacing_mut().scroll = egui::style::ScrollStyle {
            floating_width: 6.0,
            dormant_background_opacity: 0.5,
            dormant_handle_opacity: 0.8,
            ..egui::style::ScrollStyle::floating()
        };
        let mut area = egui::ScrollArea::vertical()
            .id_salt(("sheet", self.cur.track))
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible);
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
            let (_, response) = ui.allocate_exact_size(vec2(width, layout.height * z), Sense::click());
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
            // the chord under the pointer: its name, where it sits and how to hold it in the track's tuning, beside
            // the name and off the beat sounding now.
            if let Some(hover) = response.hover_pos()
                && let Some(spot) = spots.iter().find(|s| s.rect.contains(zoom.inverse() * hover))
            {
                let avoid = paint.cursor_rect().map(|r| zoom * r.translate(origin));
                chord_diagram::popover(ui.ctx(), &spot.name, &track.tuning, zoom * spot.rect, avoid, ui.clip_rect());
            }
        });
        self.scroll_now = output.state.clamped_offset().y;
        if let Some(ms) = seek_to {
            self.seek(ms);
        }
        cursor.map(|c| c.bar)
    }
}

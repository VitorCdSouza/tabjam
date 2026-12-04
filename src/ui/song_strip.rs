//! The song tabs (docs/ui-handoff.md §4.1), shown with two songs or more, and the song strip under them (§4): title
//! and artist, the tracks as a combo, capo, key, and the Mixer and Braço toggles that open the bottom dock.
//!
//! Capo and Tom (§4) are per tab (`TabState::capo`, `TabState::transpose`):
//! - **Capo** changes how the frets read, never the sound. Songsterr writes each guitar part's frets from that part's
//!   own capo, so the stored value is 0 for "as written" (the part's own capo, songsterr's view), -1 for no capo and
//!   n for a capo on fret n; the score is built again with `BuildOptions::capo` and the played MIDI stays as it was.
//! - **Tom** moves the playback's pitch in half steps (-6 to +6) and what listening expects to hear; the tab stays as
//!   written. It is for a song in another tuning: play the written frets on a standard-tuned guitar and move the
//!   recording to meet them.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, Id, Order, Painter, Pos2, Rect, Response, Sense, Stroke, StrokeKind,
    Ui, pos2, vec2,
};

use super::pedal_panel::TabTone;
use super::widgets::{self, Icon, elide, icon, text_width};
use super::{App, Dock};
use crate::score::{self, BuildOptions};
use crate::songsterr::LoadedSong;
use crate::theme::{color::*, font, radius, size, text};

/// `TabState::capo` for "as the song is written": each guitar part keeps its own capo.
pub const CAPO_AS_WRITTEN: i32 = 0;
/// `TabState::capo` for no capo at all.
pub const CAPO_NONE: i32 = -1;
// the highest capo fret the list offers.
const CAPO_MAX: i32 = 9;
// the key change's reach, in half steps either way.
const TRANSPOSE_MAX: i32 = 6;

// the song tabs: the gap between two, and the "+" after the last.
const TAB_GAP: f32 = 2.0;
const PLUS: f32 = 36.0;
const TAB_TOP: CornerRadius = CornerRadius { nw: 10, ne: 10, sw: 0, se: 0 };
// the track combo: height (§4), and how wide a name may run before the ellipsis.
const TRACK_H: f32 = 44.0;
const TRACK_NAME_MAX: f32 = 300.0;

/// The capo option `TabState::capo` stands for: None keeps each part's own (songsterr's frets as they are).
pub fn capo_option(capo: i32) -> Option<i32> {
    match capo {
        CAPO_NONE => Some(0),
        c if c > 0 => Some(c),
        _ => None,
    }
}

/// The short code of each track (§4: `G1`, `G2`, `B`, `BAT`), from its instrument: guitars always numbered, the
/// others plain the first time and numbered from the second (`B`, `B2`). Each entry is (instrument, drums, vocal).
pub fn track_codes(tracks: &[(&str, bool, bool)]) -> Vec<String> {
    let bases: Vec<String> = tracks.iter().map(|(instrument, drums, vocal)| track_base(instrument, *drums, *vocal)).collect();
    let mut seen: Vec<(&str, usize)> = vec![];
    bases
        .iter()
        .map(|base| {
            let n = match seen.iter_mut().find(|(b, _)| *b == base.as_str()) {
                Some((_, n)) => {
                    *n += 1;
                    *n
                }
                None => {
                    seen.push((base, 1));
                    1
                }
            };
            if base == "G" || n > 1 { format!("{base}{n}") } else { base.clone() }
        })
        .collect()
}

fn track_base(instrument: &str, drums: bool, vocal: bool) -> String {
    let i = instrument.to_lowercase();
    let any = |words: &[&str]| words.iter().any(|w| i.contains(w));
    if drums || any(&["drum", "percussion"]) {
        "BAT".into()
    } else if vocal || any(&["voice", "vocal", "choir"]) {
        "VOZ".into()
    } else if any(&["contrabass", "violin", "viola", "cello", "string", "harp", "orchestra"]) {
        // contrabass before bass: it is the orchestra's.
        "CRD".into()
    } else if any(&["sax", "trumpet", "trombone", "horn", "tuba", "brass", "flute", "clarinet", "oboe", "bassoon", "piccolo", "recorder", "pipe", "whistle", "ocarina"]) {
        "SOP".into()
    } else if i.contains("bass") {
        "B".into()
    } else if i.contains("guitar") {
        "G".into()
    } else if any(&["piano", "organ", "harpsichord", "clavi", "keyboard", "synth", "pad ", "lead ", "celesta", "accordion", "rhodes"]) {
        "TEC".into()
    } else {
        let code: String = i.chars().filter(char::is_ascii_alphabetic).take(3).collect::<String>().to_uppercase();
        if code.is_empty() { "?".into() } else { code }
    }
}

/// The song tabs' width (§4.1): as much of the ideal as `avail` allows for `n` tabs, never under the minimum (past
/// it, the row scrolls).
pub fn song_tab_width(n: usize, avail: f32) -> f32 {
    if n == 0 {
        return size::SONG_TAB_W;
    }
    ((avail - TAB_GAP * (n - 1) as f32) / n as f32).clamp(size::SONG_TAB_MIN_W, size::SONG_TAB_W)
}

/// The scroll that keeps `left..right` (content coordinates) inside a `view` wide window over `content`.
pub fn keep_visible(scroll: f32, left: f32, right: f32, view: f32, content: f32) -> f32 {
    let mut s = scroll;
    if right > s + view {
        s = right - view;
    }
    if left < s {
        s = left;
    }
    clamp_scroll(s, view, content)
}

pub fn clamp_scroll(scroll: f32, view: f32, content: f32) -> f32 {
    scroll.clamp(0.0, (content - view).max(0.0))
}

/// Where a tab dragged with its left edge at `left` (content coordinates) lands among `n` tabs `w` wide.
pub fn drop_index(left: f32, w: f32, n: usize) -> usize {
    let slot = ((left + w / 2.0) / (w + TAB_GAP)).floor();
    (slot.max(0.0) as usize).min(n.saturating_sub(1))
}

/// The strip's own state: the song tab being dragged, the rows' scrolls, the capo list.
#[derive(Default)]
pub struct StripState {
    drag: Option<TabDrag>,
    tabs_scroll: f32,
    // the tab in front and the count last time: a change scrolls the row to show it.
    tabs_seen: Option<(u64, usize)>,
    capo_open: bool,
    track_open: bool,
}

struct TabDrag {
    key: u64,
    // where the pointer took the tab, from its left edge.
    grab: f32,
}

enum Indicator {
    None,
    Playing,
    Busy,
    ToneFailed(String),
}

struct TabInfo {
    key: u64,
    title: String,
    artist: String,
    indicator: Indicator,
}

enum TabAction {
    Activate(usize),
    Close(usize),
    Move(usize, usize),
    Retry(usize),
    New,
}

impl App {
    /// The row of song tabs (§4.1).
    pub(super) fn song_tabs(&mut self, ui: &mut Ui) {
        let row = ui.max_rect();
        let playing = self.playing();
        let infos: Vec<TabInfo> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let front = i == self.active;
                let loading = if front { self.cur.loading.is_some() } else { t.parked.loading.is_some() };
                let tone = self.pedal.as_ref().map(|p| p.tone_state(t.song_id)).unwrap_or(TabTone::Idle);
                let indicator = if front && playing {
                    Indicator::Playing
                } else if loading || matches!(tone, TabTone::Generating) {
                    Indicator::Busy
                } else if let TabTone::Failed(why) = tone {
                    Indicator::ToneFailed(why)
                } else {
                    Indicator::None
                };
                let title = if !t.title.is_empty() {
                    t.title.clone()
                } else if loading {
                    "Carregando…".into()
                } else {
                    format!("Música {}", t.song_id)
                };
                TabInfo { key: t.key, title, artist: t.artist.clone(), indicator }
            })
            .collect();
        let n = infos.len();
        if n == 0 {
            return;
        }
        let active = self.active.min(n - 1);

        let view_w = row.width() - PLUS - 8.0;
        let w = song_tab_width(n, view_w);
        let content = n as f32 * w + (n - 1) as f32 * TAB_GAP;
        let scrolls = content > view_w + 0.5;
        let view = Rect::from_min_size(row.min, vec2(view_w.min(content), row.height()));
        let row_id = ui.scope_id().with("song-tabs");

        // the wheel scrolls the row sideways; a new tab in front (or one more or less) comes into view.
        let hover = ui.interact(view, row_id, Sense::hover());
        let st = &mut self.strip;
        if scrolls && hover.contains_pointer() {
            let d = ui.input(|i| i.smooth_scroll_delta);
            st.tabs_scroll -= d.x + d.y;
            ui.input_mut(|i| i.smooth_scroll_delta = egui::Vec2::ZERO);
        }
        let seen = (infos[active].key, n);
        if st.tabs_seen != Some(seen) {
            st.tabs_seen = Some(seen);
            let left = active as f32 * (w + TAB_GAP);
            st.tabs_scroll = keep_visible(st.tabs_scroll, left, left + w, view.width(), content);
        }
        st.tabs_scroll = clamp_scroll(st.tabs_scroll, view.width(), content);
        let scroll = st.tabs_scroll;

        // a drag going on: where the tab is, and the slot it would drop into.
        let pointer = ui.input(|i| i.pointer.interact_pos());
        if st.drag.as_ref().is_some_and(|d| !infos.iter().any(|t| t.key == d.key)) {
            st.drag = None;
        }
        let dragging = st.drag.as_ref().and_then(|d| {
            let from = infos.iter().position(|t| t.key == d.key)?;
            let left = pointer?.x - d.grab;
            let left = left.clamp(view.left() - 8.0, view.left() + view.width() - w + 8.0);
            let to = drop_index(left - view.left() + scroll, w, n);
            Some((from, to, left))
        });

        let slot_x = |slot: usize| view.left() - scroll + slot as f32 * (w + TAB_GAP);
        let painter = ui.painter().with_clip_rect(view.expand2(vec2(0.0, 4.0)));
        let mut action = None;
        let mut drag_started = None;
        let mut drag_rect = None;
        let compact = w <= size::SONG_TAB_MIN_W + 0.5;

        for (i, info) in infos.iter().enumerate() {
            let slot = match dragging {
                Some((from, to, _)) if i != from => {
                    let rest = if i > from { i - 1 } else { i };
                    if rest >= to { rest + 1 } else { rest }
                }
                _ => i,
            };
            let mut rect = Rect::from_min_size(pos2(slot_x(slot), row.top()), vec2(w, size::SONG_TAB_H));
            let lifted = matches!(dragging, Some((from, _, _)) if from == i);
            if let Some((_, _, left)) = dragging.filter(|_| lifted) {
                rect = Rect::from_min_size(pos2(left, row.top() - 2.0), vec2(w, size::SONG_TAB_H));
            }
            let hit = rect.intersect(view);
            if hit.width() <= 0.0 {
                continue;
            }
            let id = row_id.with(info.key);
            let resp = ui.interact(hit, id, Sense::click_and_drag());
            let hovered = resp.contains_pointer() && dragging.is_none();
            let front = i == active;
            let show_x = !compact || front || hovered;
            let x_rect = Rect::from_center_size(pos2(rect.right() - 6.0 - 14.0, rect.center().y), vec2(28.0, 28.0));
            let x_resp = show_x.then(|| ui.interact(x_rect.intersect(view), id.with("x"), Sense::click()));
            if lifted {
                drag_rect = Some((rect, i));
            } else {
                let next_front = i + 1 == active;
                let divider = !front && !hovered && !next_front && i + 1 < n;
                paint_song_tab(&painter, rect, info, front, hovered, x_resp.as_ref(), divider);
            }

            // the indicator's own hit: the failed tone's "!" says why, and a click asks again.
            let mut retry_hit = false;
            if let Indicator::ToneFailed(why) = &info.indicator {
                let dot = Rect::from_center_size(pos2(rect.left() + 12.0 + 8.0, rect.center().y), vec2(24.0, 24.0));
                let r = ui
                    .interact(dot.intersect(view), id.with("retry"), Sense::click())
                    .on_hover_text(format!("Não deu para gerar o timbre: {why}\nClique para tentar de novo."));
                if r.clicked() {
                    action = Some(TabAction::Retry(i));
                    retry_hit = true;
                }
            }

            if x_resp.as_ref().is_some_and(|r| r.clicked()) || resp.middle_clicked() {
                action = Some(TabAction::Close(i));
            } else if resp.clicked() && !retry_hit {
                action = Some(TabAction::Activate(i));
            }
            if resp.drag_started_by(egui::PointerButton::Primary)
                && let Some(p) = pointer
            {
                drag_started = Some((info.key, p.x - rect.left()));
            }
            if resp.drag_stopped()
                && let Some((from, to, _)) = dragging
            {
                action = Some(TabAction::Move(from, to));
            }
            let tip = if info.artist.is_empty() { info.title.clone() } else { format!("{}\n{}", info.title, info.artist) };
            if dragging.is_none() {
                resp.on_hover_text(tip);
            }
        }
        // the tab in the air is drawn last, over the others.
        if let Some((rect, i)) = drag_rect {
            painter.add(egui::Shadow { offset: [0, 8], blur: 20, spread: 0, color: with_alpha(Color32::BLACK, 0.6) }.as_shape(rect, TAB_TOP));
            paint_song_tab(&painter, rect, &infos[i], true, false, None, false);
        }
        if let Some((key, grab)) = drag_started {
            self.strip.drag = Some(TabDrag { key, grab });
        }
        // dropped: the move is made below; a button that came up where the tab's own response did not see it (the
        // tab scrolled out of the row) just ends the drag.
        if matches!(action, Some(TabAction::Move(..))) || !ui.input(|i| i.pointer.any_down()) && drag_started.is_none() {
            self.strip.drag = None;
        }

        // the row's edges fade when there is more past them.
        if scrolls {
            let fade_w = 24.0;
            if scroll > 0.5 {
                fade(ui.painter(), Rect::from_min_size(view.min, vec2(fade_w, view.height())), BG_1, true);
            }
            if scroll < content - view.width() - 0.5 {
                fade(ui.painter(), Rect::from_min_size(pos2(view.right() - fade_w, view.top()), vec2(fade_w, view.height())), BG_1, false);
            }
        }

        // "+" right after the last tab (or at the row's end while it scrolls): a new tab, which opens the search.
        let plus_left = (view.left() - scroll + content).min(view.right()) + 6.0;
        let plus = Rect::from_min_size(pos2(plus_left, row.center().y - PLUS / 2.0), vec2(PLUS, PLUS));
        let r = ui.interact(plus, row_id.with("plus"), Sense::click()).on_hover_text("Nova aba (Ctrl+T)");
        let p = ui.painter();
        if r.hovered() {
            p.rect_filled(plus, radius::SM, BG_2);
        }
        icon::plus(p, Rect::from_center_size(plus.center(), vec2(20.0, 20.0)), if r.hovered() { TEXT_1 } else { TEXT_2 });
        if r.clicked() {
            action = Some(TabAction::New);
        }

        match action {
            Some(TabAction::Activate(i)) => self.activate(i),
            Some(TabAction::Close(i)) => self.close_tab(i),
            Some(TabAction::Move(from, to)) => self.move_tab(from, to),
            Some(TabAction::Retry(i)) => {
                self.activate(i);
                if let Some(p) = &mut self.pedal {
                    p.retry_tone();
                }
            }
            Some(TabAction::New) => {
                self.focus = false;
                self.open_search();
            }
            None => {}
        }
    }

    /// The song strip (§4).
    pub(super) fn song_strip(&mut self, ui: &mut Ui) {
        let rect = ui.max_rect();
        // "Sem música" (§11): the strip stays empty.
        let Some(tab) = self.tabs.get(self.active) else { return };
        let p = ui.painter().clone();
        let cy = rect.center().y;
        let mut x = rect.left();

        // title and artist, unless the song tabs already say them.
        if self.tabs.len() < 2 {
            let (title, artist) = match &self.cur.song {
                Some(s) => (s.score.title.clone(), s.score.artist.clone()),
                None if !tab.title.is_empty() => (tab.title.clone(), tab.artist.clone()),
                None => ("Carregando…".to_owned(), String::new()),
            };
            let title_full = format!("{title}\n{artist}");
            let title = elide(&p, &title, &text::heading(), 300.0);
            let artist = elide(&p, &artist, &font::ui(15.0), 300.0);
            let tw = text_width(&p, &title, &text::heading()).max(text_width(&p, &artist, &font::ui(15.0)));
            p.text(pos2(x, cy - 10.0), Align2::LEFT_CENTER, &title, text::heading(), TEXT_1);
            p.text(pos2(x, cy + 13.0), Align2::LEFT_CENTER, &artist, font::ui(15.0), TEXT_2);
            ui.interact(Rect::from_min_max(pos2(x, cy - 22.0), pos2(x + tw, cy + 22.0)), ui.scope_id().with("title"), Sense::hover())
                .on_hover_text(title_full);
            x += tw + 20.0;
            p.vline(x + 0.5, cy - 18.0..=cy + 18.0, Stroke::new(1.0, LINE));
            x += 1.0 + 20.0;
        }

        let right = self.strip_controls(ui, rect);
        let tracks = Rect::from_min_max(pos2(x, cy - TRACK_H / 2.0), pos2(right - 20.0, cy + TRACK_H / 2.0));
        if tracks.width() > 40.0 {
            self.track_combo(ui, tracks);
        }
    }

    // the tracks as a combo (§4 had them as tabs; the user asked for a dropdown): the shown track's code tag and name,
    // and under it a list of every track to pick from.
    fn track_combo(&mut self, ui: &mut Ui, view: Rect) {
        let Some(song) = &self.cur.song else { return };
        let p = ui.painter().clone();
        let tag_font = font::mono_bold(11.0);
        let name_font = font::ui_semibold(16.0);
        let kinds: Vec<(&str, bool, bool)> = song
            .score
            .tracks
            .iter()
            .enumerate()
            .map(|(i, t)| (song.meta.tracks.get(i).map(|m| m.instrument.as_str()).unwrap_or(""), t.is_drums, t.is_vocal))
            .collect();
        if kinds.is_empty() {
            return;
        }
        let codes = track_codes(&kinds);
        // each track: code, full name, tag width, the hover text.
        let items: Vec<(String, String, f32, String)> = song
            .score
            .tracks
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let code = codes[i].clone();
                let tag_w = text_width(&p, &code, &tag_font) + 12.0;
                let instrument = kinds[i].0;
                let tip = if instrument.is_empty() || instrument == t.name { t.name.clone() } else { format!("{}\n{instrument}", t.name) };
                (code, t.name.clone(), tag_w, tip)
            })
            .collect();
        let selected = self.cur.track.min(items.len() - 1);
        // the combo keeps the widest track's width, so it does not jump when the track changes: 12 + tag + 8 + name +
        // 8 + chevron + 12.
        // the list sets every name after the widest tag, so the names line up.
        let tags_w = items.iter().map(|it| it.2).fold(0.0, f32::max);
        let names_w = items.iter().map(|(_, name, _, _)| text_width(&p, &elide(&p, name, &name_font, TRACK_NAME_MAX), &name_font)).fold(0.0, f32::max);
        let widest = 12.0 + tags_w + 8.0 + names_w;
        let w = (widest + 8.0 + 16.0 + 12.0).min(view.width());
        let r = Rect::from_min_size(view.left_top(), vec2(w, TRACK_H));

        let id = ui.scope_id().with("tracks");
        let resp = ui.interact(r, id, Sense::click());
        let open = self.strip.track_open;
        let (fill, stroke) = if open {
            (BG_2, Stroke::new(2.0, ACCENT))
        } else if resp.hovered() {
            (BG_2, Stroke::new(1.0, LINE_STRONG))
        } else {
            (BG_1, Stroke::new(1.0, LINE))
        };
        p.rect(r, radius::MD, fill, stroke, StrokeKind::Inside);
        let (code, name, tag_w, tip) = &items[selected];
        let tag = Rect::from_min_size(pos2(r.left() + 12.0, r.center().y - 10.0), vec2(*tag_w, 20.0));
        p.rect_filled(tag, 4, ACCENT);
        p.text(tag.center(), Align2::CENTER_CENTER, code, tag_font.clone(), ON_ACCENT);
        let chev = Rect::from_min_size(pos2(r.right() - 12.0 - 16.0, r.center().y - 8.0), vec2(16.0, 16.0));
        let name_room = (chev.left() - 8.0 - (tag.right() + 8.0)).min(TRACK_NAME_MAX);
        let shown = elide(&p, name, &name_font, name_room);
        p.text(pos2(tag.right() + 8.0, r.center().y), Align2::LEFT_CENTER, shown, name_font.clone(), TEXT_1);
        if open {
            icon::chevron_up(&p, chev, TEXT_2);
        } else {
            icon::chevron_down(&p, chev, TEXT_2);
        }
        if resp.has_focus() {
            widgets::focus_ring(&p, r, radius::MD);
        }
        let resp = resp.on_hover_text(tip.as_str());
        if resp.clicked() {
            self.strip.track_open = !open;
        }
        if !self.strip.track_open {
            return;
        }

        // the list: every track with its tag and name, a check on the shown one.
        let ctx = ui.ctx().clone();
        let list_w = (widest + 12.0 + 20.0 + 14.0).max(w);
        let max_h = ctx.content_rect().height() * 0.6;
        let mut picked = None;
        let area = egui::Area::new(Id::unique("track-list")).order(Order::Foreground).fixed_pos(r.left_bottom() + vec2(0.0, 6.0)).show(&ctx, |ui| {
            widgets::popover_frame().inner_margin(6).show(ui, |ui| {
                egui::ScrollArea::vertical().max_height(max_h).show(ui, |ui| {
                    ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
                    for (i, (code, name, tag_w, tip)) in items.iter().enumerate() {
                        let (row, resp) = ui.allocate_exact_size(vec2(list_w, 44.0), Sense::click());
                        let on = i == selected;
                        let p = ui.painter();
                        if on || resp.hovered() {
                            p.rect_filled(row, radius::SM, BG_3);
                        }
                        let tag = Rect::from_min_size(pos2(row.left() + 12.0, row.center().y - 10.0), vec2(*tag_w, 20.0));
                        let (tag_bg, tag_fg) = if on { (ACCENT, ON_ACCENT) } else { (BG_2, TEXT_2) };
                        p.rect_filled(tag, 4, tag_bg);
                        p.text(tag.center(), Align2::CENTER_CENTER, code, tag_font.clone(), tag_fg);
                        let name = elide(p, name, &name_font, TRACK_NAME_MAX);
                        let name_x = row.left() + 12.0 + tags_w + 8.0;
                        p.text(pos2(name_x, row.center().y), Align2::LEFT_CENTER, name, name_font.clone(), if on { TEXT_1 } else { TEXT_2 });
                        if on {
                            icon::check(p, Rect::from_center_size(pos2(row.right() - 22.0, row.center().y), vec2(20.0, 20.0)), ACCENT);
                        }
                        if resp.on_hover_text(tip.as_str()).clicked() {
                            picked = Some(i);
                        }
                    }
                });
            });
        });
        let outside = ctx.input(|i| i.pointer.any_pressed())
            && ctx.input(|i| i.pointer.interact_pos()).is_some_and(|p| !area.response.rect.contains(p) && !r.contains(p));
        if outside || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.strip.track_open = false;
        }
        if let Some(i) = picked {
            self.strip.track_open = false;
            self.set_track(i);
        }
    }

    // the right side of the strip, laid out from the right edge: Capo, Tom, a divider, Mixer and Braço. Gives back the
    // left edge of the group.
    fn strip_controls(&mut self, ui: &mut Ui, rect: Rect) -> f32 {
        let cy = rect.center().y;
        let has_song = self.cur.song.is_some();
        let gap = 8.0;
        let mut right = rect.right();

        // Mixer and Braço: toggles that open the bottom dock, one at a time.
        for (dock, label, ico) in [(Dock::Fretboard, "Braço", icon::fretboard as Icon), (Dock::Mixer, "Mixer", icon::mixer as Icon)] {
            let w = 12.0 + 20.0 + 8.0 + text_width(ui.painter(), label, &text::control()) + 14.0;
            let r = Rect::from_min_size(pos2(right - w, cy - 22.0), vec2(w, 44.0));
            right = r.left() - gap;
            let on = self.dock == Some(dock);
            let resp = ui.interact(r, ui.scope_id().with(("dock", label)), Sense::click());
            let p = ui.painter();
            let (fill, stroke, fg, ic) = if on {
                (PRACTICE_TINT, Stroke::new(2.0, PRACTICE), TEXT_1, PRACTICE)
            } else if resp.hovered() {
                (BG_2, Stroke::new(1.0, LINE_STRONG), TEXT_1, TEXT_1)
            } else {
                (BG_1, Stroke::new(1.0, LINE), TEXT_1, TEXT_2)
            };
            p.rect(r, radius::MD, fill, stroke, StrokeKind::Inside);
            ico(p, Rect::from_min_size(pos2(r.left() + 12.0, cy - 10.0), vec2(20.0, 20.0)), ic);
            p.text(pos2(r.left() + 40.0, cy), Align2::LEFT_CENTER, label, text::control(), fg);
            if resp.clicked() {
                self.dock = if on { None } else { Some(dock) };
            }
            let tip = if dock == Dock::Mixer { "Mudo e solo de cada faixa" } else { "O braço da guitarra seguindo a nota atual" };
            resp.on_hover_text(tip);
        }

        right -= 4.0;
        ui.painter().vline(right + 0.5, cy - 14.0..=cy + 14.0, Stroke::new(1.0, LINE));
        right -= 4.0 + gap;

        // Tom: [−] value [+], half steps.
        let k = self.cur.transpose;
        let label_w = text_width(ui.painter(), "Tom", &font::ui(15.0));
        let w = 14.0 + label_w + 8.0 + 34.0 + 40.0 + 34.0 + 5.0;
        let r = Rect::from_min_size(pos2(right - w, cy - 22.0), vec2(w, 44.0));
        right = r.left() - gap;
        ui.painter().rect(r, radius::MD, BG_1, Stroke::new(1.0, LINE), StrokeKind::Inside);
        ui.painter().text(pos2(r.left() + 14.0, cy), Align2::LEFT_CENTER, "Tom", font::ui(15.0), if has_song { TEXT_2 } else { TEXT_OFF });
        let minus = Rect::from_min_size(pos2(r.left() + 14.0 + label_w + 8.0, cy - 17.0), vec2(34.0, 34.0));
        let value = Rect::from_min_size(pos2(minus.right(), cy - 17.0), vec2(40.0, 34.0));
        let plus = Rect::from_min_size(pos2(value.right(), cy - 17.0), vec2(34.0, 34.0));
        let down = small_button(ui, minus, "tom-down", icon::minus, has_song && k > -TRANSPOSE_MAX).on_hover_text("Meio tom abaixo");
        let up = small_button(ui, plus, "tom-up", icon::plus, has_song && k < TRANSPOSE_MAX).on_hover_text("Meio tom acima");
        let shown = match k {
            0 => "0".to_owned(),
            k if k > 0 => format!("+{k}"),
            k => format!("−{}", -k),
        };
        let vr = ui.interact(value, ui.scope_id().with("tom-value"), if k != 0 { Sense::click() } else { Sense::hover() });
        let vc = if !has_song { TEXT_OFF } else if k != 0 { ACCENT } else { TEXT_1 };
        ui.painter().text(value.center(), Align2::CENTER_CENTER, shown, font::mono_bold(15.0), vc);
        let vr = vr.on_hover_text(if k != 0 {
            "O som está em outro tom; a tablatura segue como está escrita. Clique para voltar ao original."
        } else {
            "Muda o tom do som, em meios tons; a tablatura segue como está escrita"
        });
        if down.clicked() {
            self.set_transpose(k - 1);
        } else if up.clicked() {
            self.set_transpose(k + 1);
        } else if vr.clicked() {
            self.set_transpose(0);
        }

        // Capo: a combo whose list is a popover under it.
        let capo_info = self.capo_info();
        let enabled = capo_info.is_some();
        let (own, effective) = capo_info.unwrap_or((0, 0));
        let shown = effective.to_string();
        let label_w = text_width(ui.painter(), "Capo", &font::ui(15.0));
        let value_w = text_width(ui.painter(), &shown, &font::ui_semibold(16.0));
        let w = 14.0 + label_w + 8.0 + value_w + 6.0 + 16.0 + 12.0;
        let r = Rect::from_min_size(pos2(right - w, cy - 22.0), vec2(w, 44.0));
        right = r.left();
        let resp = ui.interact(r, ui.scope_id().with("capo"), if enabled { Sense::click() } else { Sense::hover() });
        let open = self.strip.capo_open && enabled;
        let (fill, stroke) = if !enabled {
            (BG_1, Stroke::new(1.0, LINE_FAINT))
        } else if open {
            (BG_2, Stroke::new(2.0, ACCENT))
        } else if resp.hovered() {
            (BG_2, Stroke::new(1.0, LINE_STRONG))
        } else {
            (BG_1, Stroke::new(1.0, LINE))
        };
        let p = ui.painter();
        p.rect(r, radius::MD, fill, stroke, StrokeKind::Inside);
        p.text(pos2(r.left() + 14.0, cy), Align2::LEFT_CENTER, "Capo", font::ui(15.0), if enabled { TEXT_2 } else { TEXT_OFF });
        let vx = r.left() + 14.0 + label_w + 8.0;
        p.text(pos2(vx, cy), Align2::LEFT_CENTER, &shown, font::ui_semibold(16.0), if enabled { TEXT_1 } else { TEXT_OFF });
        let chev = Rect::from_min_size(pos2(vx + value_w + 6.0, cy - 8.0), vec2(16.0, 16.0));
        if open {
            icon::chevron_up(p, chev, TEXT_2);
        } else {
            icon::chevron_down(p, chev, if enabled { TEXT_2 } else { TEXT_OFF });
        }
        let tip = if !enabled {
            "O capo vale para as faixas de guitarra".to_owned()
        } else if effective == 0 {
            "Sem capo: os trastes contam da pestana".to_owned()
        } else if self.cur.capo == CAPO_AS_WRITTEN || effective == own {
            format!("Capo na casa {effective}, como a música foi escrita")
        } else {
            format!("Capo na casa {effective}: os trastes contam dele; o som não muda")
        };
        let resp = resp.on_hover_text(tip);
        if resp.clicked() {
            self.strip.capo_open = !self.strip.capo_open;
        }
        if !enabled {
            self.strip.capo_open = false;
        }
        if self.strip.capo_open {
            self.capo_list(ui, r, own);
        }
        right
    }

    // the capo's options in a popover under the combo.
    fn capo_list(&mut self, ui: &Ui, combo: Rect, own: i32) {
        let ctx = ui.ctx().clone();
        let current = self.cur.capo;
        let written = if own > 0 { format!("Como está escrita (casa {own})") } else { "Como está escrita (sem capo)".to_owned() };
        let mut options: Vec<(i32, String)> = vec![(CAPO_AS_WRITTEN, written)];
        if own > 0 {
            options.push((CAPO_NONE, "Sem capo".into()));
        }
        options.extend((1..=CAPO_MAX).filter(|c| *c != own).map(|c| (c, format!("Casa {c}"))));
        let mut picked = None;
        let area = egui::Area::new(Id::unique("capo-list")).order(Order::Foreground).fixed_pos(combo.left_bottom() + vec2(0.0, 6.0)).show(&ctx, |ui| {
            widgets::popover_frame().inner_margin(6).show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
                for (value, label) in &options {
                    let (r, resp) = ui.allocate_exact_size(vec2(260.0, 44.0), Sense::click());
                    let on = *value == current;
                    let p = ui.painter();
                    if on || resp.hovered() {
                        p.rect_filled(r, radius::SM, BG_3);
                    }
                    p.text(pos2(r.left() + 14.0, r.center().y), Align2::LEFT_CENTER, label, font::ui(16.0), if on { TEXT_1 } else { TEXT_2 });
                    if on {
                        icon::check(p, Rect::from_center_size(pos2(r.right() - 22.0, r.center().y), vec2(20.0, 20.0)), ACCENT);
                    }
                    if resp.clicked() {
                        picked = Some(*value);
                    }
                }
            });
        });
        let outside = ctx.input(|i| i.pointer.any_pressed())
            && ctx.input(|i| i.pointer.interact_pos()).is_some_and(|p| !area.response.rect.contains(p) && !combo.contains(p));
        if outside {
            self.strip.capo_open = false;
        }
        if let Some(v) = picked {
            self.strip.capo_open = false;
            self.set_capo(v);
        }
    }

    // the shown track's own capo and the one its frets are read from now; None when the track is no guitar's.
    fn capo_info(&self) -> Option<(i32, i32)> {
        let song = self.cur.song.as_ref()?;
        let instrument = &song.meta.tracks.get(self.cur.track)?.instrument;
        let track = song.score.tracks.get(self.cur.track)?;
        if track.is_drums || !score::is_guitar(instrument) {
            return None;
        }
        let own = song.parts.get(self.cur.track).and_then(|p| p.get("capo")).and_then(|c| c.as_f64()).unwrap_or(0.0) as i32;
        Some((own, capo_option(self.cur.capo).unwrap_or(own)))
    }

    /// Picks the capo the frets are read from (`CAPO_AS_WRITTEN`, `CAPO_NONE` or a fret).
    pub fn set_capo(&mut self, capo: i32) {
        if capo == self.cur.capo {
            return;
        }
        self.cur.capo = capo;
        self.sync_capo();
        self.save_session();
    }

    /// Builds the tab in front's score again when its capo is not the one it was built with (a capo picked, or a tab
    /// restored with one). The played MIDI stays: a capo moves the frets, not the notes.
    pub(super) fn sync_capo(&mut self) {
        let capo = self.cur.capo;
        let Some(song) = &mut self.cur.song else { return };
        if song.built_capo == capo {
            return;
        }
        let loaded = LoadedSong { meta: song.meta.clone(), parts: std::mem::take(&mut song.parts) };
        song.score = score::build(&loaded, BuildOptions { capo: capo_option(capo), transpose: 0 });
        song.parts = loaded.parts;
        song.built_capo = capo;
        self.prepare_track();
    }

    /// Moves the playback's pitch by `k` half steps (§4 "Tom"), keeping the place and whether it plays.
    pub fn set_transpose(&mut self, k: i32) {
        let k = k.clamp(-TRANSPOSE_MAX, TRANSPOSE_MAX);
        if k == self.cur.transpose {
            return;
        }
        let was = self.playing();
        self.cur.transpose = k;
        if self.cur.song.is_some() {
            self.cur.position = self.position();
            // the expected notes follow the key; `load_player` makes them again when they are gone.
            self.cur.moments.clear();
            self.load_player();
            if was && let Some(p) = &self.player {
                p.play();
            }
        }
        self.save_session();
    }
}

// one song tab (§4.1): the active joins the strip below with a brass rule on top; the others are bare with a faint
// divider, `BG_2` under the pointer.
fn paint_song_tab(p: &Painter, rect: Rect, info: &TabInfo, front: bool, hovered: bool, x: Option<&Response>, divider: bool) {
    let (fill, title_c, artist_c, x_c) = if front {
        (BG_0, TEXT_1, TEXT_2, TEXT_2)
    } else if hovered {
        (BG_2, TEXT_1, TEXT_3, TEXT_3)
    } else {
        (Color32::TRANSPARENT, TEXT_2, TEXT_3, TEXT_3)
    };
    p.rect_filled(rect, TAB_TOP, fill);
    if front {
        let rule = Rect::from_min_max(rect.min, pos2(rect.right(), rect.top() + 2.0));
        p.with_clip_rect(rule.intersect(p.clip_rect())).rect_filled(rect, TAB_TOP, ACCENT);
    }
    if divider {
        p.vline(rect.right() + TAB_GAP / 2.0, rect.top() + 10.0..=rect.bottom() - 10.0, Stroke::new(1.0, LINE_FAINT));
    }

    let cy = rect.center().y;
    let mut left = rect.left() + 12.0;
    let ind = Rect::from_min_size(pos2(left, cy - 8.0), vec2(16.0, 16.0));
    match &info.indicator {
        Indicator::None => {}
        Indicator::Playing => {
            // three brass bars, 3 wide: 8, 14 and 10 high, 2 apart, standing on a common base.
            let base = cy + 7.0;
            for (k, h) in [8.0, 14.0, 10.0].into_iter().enumerate() {
                let x0 = ind.left() + 2.5 + k as f32 * 5.0;
                p.rect_filled(Rect::from_min_max(pos2(x0, base - h), pos2(x0 + 3.0, base)), 1, ACCENT);
            }
        }
        Indicator::Busy => spinner(p, ind.center(), 6.5, 2.0),
        Indicator::ToneFailed(_) => {
            p.circle_filled(ind.center(), 8.0, WARN);
            p.text(ind.center(), Align2::CENTER_CENTER, "!", font::ui_bold(13.0), ON_ACCENT);
        }
    }
    if !matches!(info.indicator, Indicator::None) {
        left += 16.0 + 6.0;
    }

    let right = match x {
        Some(_) => rect.right() - 6.0 - 28.0 - 6.0,
        None => rect.right() - 12.0,
    };
    let avail = right - left;
    let title_font = font::ui_semibold(15.0);
    let artist_font = font::ui(15.0);
    let title = elide(p, &info.title, &title_font, avail);
    let tw = text_width(p, &title, &title_font);
    p.text(pos2(left, cy), Align2::LEFT_CENTER, &title, title_font, title_c);
    let rest = avail - tw;
    if title == info.title && !info.artist.is_empty() && rest > 28.0 {
        let artist = elide(p, &format!(" · {}", info.artist), &artist_font, rest);
        p.text(pos2(left + tw, cy), Align2::LEFT_CENTER, artist, artist_font, artist_c);
    }

    if let Some(x) = x {
        let xr = Rect::from_center_size(pos2(rect.right() - 6.0 - 14.0, cy), vec2(28.0, 28.0));
        let fg = if x.hovered() {
            p.rect_filled(xr, 7, BG_3);
            TEXT_1
        } else {
            x_c
        };
        icon::close(p, Rect::from_center_size(xr.center(), vec2(15.0, 15.0)), fg);
    }
}

// the tab's spinner: a `LINE` ring with a `TEXT_2` arc. `widgets::spinner` wants a Ui; this one draws on a clipped
// painter and asks the context for the next frame itself.
fn spinner(p: &Painter, center: Pos2, r: f32, width: f32) {
    p.circle_stroke(center, r, Stroke::new(width, LINE));
    let t = p.ctx().input(|i| i.time) as f32;
    let start = t * std::f32::consts::TAU;
    let points: Vec<Pos2> = (0..=16)
        .map(|k| {
            let a = start + k as f32 / 16.0 * std::f32::consts::FRAC_PI_2 * 1.2;
            center + vec2(a.cos(), a.sin()) * r
        })
        .collect();
    p.add(egui::Shape::line(points, Stroke::new(width, TEXT_2)));
    p.ctx().request_repaint_after(std::time::Duration::from_millis(16));
}

// a 34 × 34 stepper button inside a control: transparent, `BG_2` under the pointer.
fn small_button(ui: &Ui, rect: Rect, id: &str, ico: Icon, enabled: bool) -> Response {
    let resp = ui.interact(rect, ui.scope_id().with(id), if enabled { Sense::click() } else { Sense::hover() });
    let p = ui.painter();
    if enabled && resp.is_pointer_button_down_on() {
        p.rect_filled(rect, radius::SM, BG_3);
    } else if enabled && resp.hovered() {
        p.rect_filled(rect, radius::SM, BG_2);
    }
    let fg = if !enabled {
        TEXT_OFF
    } else if resp.hovered() {
        TEXT_1
    } else {
        TEXT_2
    };
    ico(p, Rect::from_center_size(rect.center(), vec2(18.0, 18.0)), fg);
    resp
}

/// A sideways fade from `color` to nothing, over the edge of a row that scrolls.
pub fn fade(p: &Painter, rect: Rect, color: Color32, solid_left: bool) {
    let (l, r) = if solid_left { (color, Color32::TRANSPARENT) } else { (Color32::TRANSPARENT, color) };
    let mut m = egui::Mesh::default();
    m.colored_vertex(rect.left_top(), l);
    m.colored_vertex(rect.right_top(), r);
    m.colored_vertex(rect.right_bottom(), r);
    m.colored_vertex(rect.left_bottom(), l);
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    p.add(m);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_number_guitars_and_repeat_the_rest() {
        let tracks = [
            ("Distortion Guitar", false, false),
            ("Overdriven Guitar", false, false),
            ("Electric Bass (finger)", false, false),
            ("Drums", true, false),
            ("Acoustic Grand Piano", false, false),
            ("Clarinet", false, true),
            ("Electric Bass (pick)", false, false),
            ("Contrabass", false, false),
            ("Bassoon", false, false),
            ("Banjo", false, false),
        ];
        let codes = track_codes(&tracks);
        assert_eq!(codes, ["G1", "G2", "B", "BAT", "TEC", "VOZ", "B2", "CRD", "SOP", "BAN"]);
    }

    #[test]
    fn a_single_guitar_is_still_numbered() {
        assert_eq!(track_codes(&[("Acoustic Guitar (steel)", false, false), ("", false, false)]), ["G1", "?"]);
    }

    #[test]
    fn tabs_shrink_to_the_minimum_then_scroll() {
        // room for all at the ideal width.
        assert_eq!(song_tab_width(2, 1200.0), size::SONG_TAB_W);
        // squeezed between the two.
        let w = song_tab_width(6, 1000.0);
        assert!((w - (1000.0 - 5.0 * TAB_GAP) / 6.0).abs() < 1e-3);
        // never under the minimum: past it the row scrolls.
        assert_eq!(song_tab_width(20, 1000.0), size::SONG_TAB_MIN_W);
    }

    #[test]
    fn the_scroll_keeps_the_item_in_view() {
        // already in view: no change.
        assert_eq!(keep_visible(100.0, 150.0, 250.0, 400.0, 2000.0), 100.0);
        // past the right edge: scrolls just enough.
        assert_eq!(keep_visible(0.0, 900.0, 1020.0, 400.0, 2000.0), 620.0);
        // before the left edge.
        assert_eq!(keep_visible(800.0, 120.0, 240.0, 400.0, 2000.0), 120.0);
        // never past the content's end, nor below 0.
        assert_eq!(clamp_scroll(5000.0, 400.0, 2000.0), 1600.0);
        assert_eq!(clamp_scroll(50.0, 400.0, 300.0), 0.0);
    }

    #[test]
    fn a_dragged_tab_drops_into_the_nearest_slot() {
        let w = 200.0;
        assert_eq!(drop_index(0.0, w, 4), 0);
        assert_eq!(drop_index(-150.0, w, 4), 0);
        // past half of the next slot.
        assert_eq!(drop_index(110.0, w, 4), 1);
        assert_eq!(drop_index(90.0, w, 4), 0);
        assert_eq!(drop_index(5000.0, w, 4), 3);
    }

    #[test]
    fn capo_values() {
        assert_eq!(capo_option(CAPO_AS_WRITTEN), None);
        assert_eq!(capo_option(CAPO_NONE), Some(0));
        assert_eq!(capo_option(3), Some(3));
    }
}

//! The transport (docs/ui-handoff.md §6): the seek bar split by section with the A–B loop, and the controls under it
//! (listening on the left, loop, bars and play in the middle, speed, metronome and count-in on the right).
//!
//! The loop and the metronome play in the player, on the sample (`crate::audio::player`); this file sets them and
//! draws them. At the window's narrowest (1180) the side columns give way step by step: the device leaves the listen
//! button's caption, the note boxes and the level meter narrow, the speed's middle column shrinks.

use std::time::{Duration, Instant};

use eframe::egui::{self, Align2, Color32, CursorIcon, Id, LayerId, Order, Painter, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, UiBuilder, pos2, vec2};

use super::App;
use super::widgets::{self, icon};
use crate::audio::chroma;
use crate::audio::input::InputChannel;
use crate::audio::pitch::SILENCE_RMS;
use crate::music::{format_time, note_name};
use crate::score::Score;
use crate::sound::SoundSource;
use crate::theme::{color::*, font, radius, size, text};
use crate::timeline::Timeline;

// the space between the seek bar's sections.
const SECTION_GAP: f32 = 3.0;
// a step back this far into a bar goes to its start; nearer the start, to the bar before (as media players do).
const BACK_GRACE_MS: f64 = 300.0;
// the listening reads "no signal" after this long under the silence level.
const NO_SIGNAL_AFTER: Duration = Duration::from_millis(1500);
// how long a strum's pitch classes stay in "Tocada".
const CHORD_SHOWN: Duration = Duration::from_millis(1500);
// the middle block: four 66 buttons, the 80 play with 6 either side, gaps of 10.
const CENTER_W: f32 = 66.0 * 4.0 + 92.0 + 10.0 * 4.0;
const COLUMN_GAP: f32 = 24.0;
const MIN_COLUMN_GAP: f32 = 6.0;
// the right column at its narrowest: the two mode buttons, the speed with a 64 middle, the sound button as an icon.
const RIGHT_MIN: f32 = 66.0 * 2.0 + 10.0 + 10.0 + 112.0 + 64.0 + 4.0 + 48.0;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Drag {
    Playhead,
    EdgeA,
    EdgeB,
    // shift + drag: a new loop from the bar line nearest where it started.
    NewLoop(f64),
}

/// The transport's own state: drags on the seek bar, the input menu, the listening's silence.
#[derive(Default)]
pub struct TransportState {
    drag: Option<Drag>,
    // where a playhead drag stands, in ms; the song seeks there when it is let go.
    drag_ms: f64,
    pub menu_open: bool,
    // the "▾" that opens the menu: the menu grows up from it, and a click on it is not a click outside.
    menu_anchor: Option<Rect>,
    quiet_since: Option<Instant>,
}

/// One section of the song as played: its label (empty before the first marked one) and where it starts and ends.
#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub label: String,
    pub start: f64,
    pub end: f64,
}

/// The song's sections in played order (repeats unrolled): a new one starts on every bar that carries a section
/// marker, so a repeated chorus shows twice.
pub fn sections(score: &Score, timeline: &Timeline) -> Vec<Segment> {
    let mut out: Vec<Segment> = vec![];
    for bar in &timeline.bars {
        let (start, end) = (timeline.tick_to_ms(bar.start_tick), timeline.tick_to_ms(bar.end_tick));
        match (&score.master_bars[bar.master].section, out.last_mut()) {
            (None, Some(last)) => last.end = end,
            (label, _) => out.push(Segment { label: label.clone().unwrap_or_default(), start, end }),
        }
    }
    out
}

// every played bar's start and end, in ms.
fn bar_spans(timeline: &Timeline) -> Vec<(f64, f64)> {
    timeline.bars.iter().map(|b| (timeline.tick_to_ms(b.start_tick), timeline.tick_to_ms(b.end_tick))).collect()
}

// where ← (step -1) and → (step 1) go from `pos`, given the played bars' starts: the next bar's start, or back to the
// start of the bar under way, or of the one before when `pos` is within `BACK_GRACE_MS` of its start.
fn bar_step(starts: &[f64], pos: f64, step: i32) -> Option<f64> {
    if starts.is_empty() {
        return None;
    }
    let i = starts.partition_point(|s| *s <= pos + 0.5).saturating_sub(1);
    if step > 0 {
        return starts.get(i + 1).copied();
    }
    if i == 0 || pos - starts[i] > BACK_GRACE_MS { Some(starts[i]) } else { Some(starts[i - 1]) }
}

// the loop L makes when none is set: the section under `pos` when the song has sections, else the bar under it.
fn default_loop(segments: &[Segment], bars: &[(f64, f64)], pos: f64) -> Option<(f64, f64)> {
    if segments.len() > 1 {
        segments.iter().find(|s| pos < s.end).or(segments.last()).map(|s| (s.start, s.end))
    } else {
        bars.iter().find(|b| pos < b.1).or(bars.last()).copied()
    }
}

// the bar line nearest `ms`: the loop's ends sit on bar lines.
fn snap(lines: &[f64], ms: f64) -> f64 {
    lines.iter().copied().min_by(|a, b| (a - ms).abs().total_cmp(&(b - ms).abs())).unwrap_or(ms)
}

// the written tempo (quarters per minute) at `ms`: the last one marked on a bar up to there.
pub(super) fn tempo_at(score: &Score, timeline: &Timeline, ms: f64) -> f64 {
    let i = timeline.bars.partition_point(|b| timeline.tick_to_ms(b.start_tick) <= ms + 0.5).saturating_sub(1);
    let bars = timeline.bars.get(..=i).unwrap_or(&[]);
    bars.iter().rev().find_map(|b| score.master_bars[b.master].tempo.filter(|t| *t > 0.0)).unwrap_or(120.0)
}

/// The seek bar's sections laid out on `width`: each as wide as it lasts, `SECTION_GAP` between them.
struct SeekGeom {
    // left, right, start ms, end ms.
    segs: Vec<(f32, f32, f64, f64)>,
}

impl SeekGeom {
    fn new(segments: &[Segment], left: f32, width: f32) -> SeekGeom {
        let total = segments.last().map(|s| s.end).unwrap_or(0.0) - segments.first().map(|s| s.start).unwrap_or(0.0);
        let gaps = SECTION_GAP * segments.len().saturating_sub(1) as f32;
        let room = (width - gaps).max(1.0);
        let mut x = left;
        let mut segs = vec![];
        for s in segments {
            let w = if total > 0.0 { ((s.end - s.start) / total) as f32 * room } else { room };
            segs.push((x, x + w, s.start, s.end));
            x += w + SECTION_GAP;
        }
        SeekGeom { segs }
    }

    fn x_of(&self, ms: f64) -> f32 {
        let Some(&(x0, x1, a, b)) = self.segs.iter().find(|s| ms < s.3).or(self.segs.last()) else { return 0.0 };
        let k = if b > a { ((ms - a) / (b - a)).clamp(0.0, 1.0) as f32 } else { 0.0 };
        x0 + (x1 - x0) * k
    }

    // a point in a gap counts as the start of the section after it.
    fn ms_of(&self, x: f32) -> f64 {
        let Some(&(x0, x1, a, b)) = self.segs.iter().find(|s| x <= s.1).or(self.segs.last()) else { return 0.0 };
        let k = if x1 > x0 { ((x - x0) / (x1 - x0)).clamp(0.0, 1.0) as f64 } else { 0.0 };
        a + (b - a) * k
    }
}

fn channel_short(c: InputChannel) -> &'static str {
    match c {
        InputChannel::Mix => "mix",
        InputChannel::Left => "L",
        InputChannel::Right => "R",
    }
}

// "1·2·3" in place of an icon, for the count-in button.
fn count_in_icon(p: &Painter, r: Rect, c: Color32) {
    p.text(r.center(), Align2::CENTER_CENTER, "1·2·3", font::display(19.0), c);
}

// `text` in the largest mono bold from `from` down that fits `width`, cut if even the smallest does not.
fn fitted(p: &Painter, text: &str, from: f32, width: f32) -> (String, egui::FontId) {
    let mut size = from;
    while size > 14.0 && widgets::text_width(p, text, &font::mono_bold(size)) > width {
        size -= 2.0;
    }
    let f = font::mono_bold(size);
    (widgets::elide(p, text, &f, width), f)
}

impl App {
    /// ← and →: to the start of the previous or next bar as played. Back from the middle of a bar goes to its start
    /// first; within 300 ms of the start, to the bar before.
    pub(super) fn step_bar(&mut self, step: i32) {
        let Some(song) = &self.cur.song else { return };
        let starts: Vec<f64> = bar_spans(&song.timeline).iter().map(|b| b.0).collect();
        if let Some(ms) = bar_step(&starts, self.position(), step) {
            self.seek(ms);
        }
    }

    /// L: the A–B loop on or off. On with none set, it loops the section being played, or the bar when the song
    /// has no sections.
    pub(super) fn toggle_loop(&mut self) {
        if self.cur.loop_ab.is_some() {
            self.set_loop(None);
            return;
        }
        let Some(song) = &self.cur.song else { return };
        let ab = default_loop(&sections(&song.score, &song.timeline), &bar_spans(&song.timeline), self.position());
        self.set_loop(ab);
    }

    fn set_loop(&mut self, ab: Option<(f64, f64)>) {
        self.live_loop(ab);
        self.save_session();
    }

    // the loop as it changes under a drag; kept in the session when the drag ends.
    fn live_loop(&mut self, ab: Option<(f64, f64)>) {
        self.cur.loop_ab = ab;
        if let Some(p) = &self.player {
            p.set_loop(ab);
        }
    }

    /// Called every frame. The player goes back to A on the sample it passes B, so nothing is left to do here.
    pub(super) fn loop_tick(&mut self) {}

    /// The tab in front's loop reaches the player, with the metronome's clicks for its song.
    pub(super) fn apply_loop(&mut self) {
        if let Some(p) = &self.player {
            p.set_loop(self.cur.loop_ab);
        }
        self.apply_clicks();
    }

    /// M: the click over the music on or off. With the click alone it is on and stays on.
    pub(super) fn set_metronome(&mut self, on: bool) {
        if self.cur.sound.source == SoundSource::ClickOnly || self.cur.sound.click_over_music == on {
            return;
        }
        self.cur.sound.click_over_music = on;
        self.sound_changed();
        self.save_session();
    }

    fn set_count_in(&mut self, on: bool) {
        self.count_in_on = on;
        self.save_session();
    }

    pub(super) fn transport(&mut self, ui: &mut Ui) {
        // the panel keeps 20 px either side; the handoff's padding is 24.
        let full = ui.max_rect().shrink2(vec2(4.0, 0.0));
        let seek = Rect::from_min_max(full.min + vec2(0.0, 4.0), pos2(full.right(), full.top() + size::TRANSPORT_SEEK_ROW_H));
        let controls = Rect::from_min_max(pos2(full.left(), seek.bottom()), full.max - vec2(0.0, 6.0));
        self.seek_row(ui, seek);
        self.controls_row(ui, controls);
        self.input_menu(ui.ctx());
        self.sound_popover(ui.ctx());
    }

    // ------------------------------------------------------------------ seek row (§6.1)

    fn seek_row(&mut self, ui: &mut Ui, row: Rect) {
        let p = ui.painter().clone();
        let rail_y = row.top() + 26.0;
        let label_y = row.top() + 8.0;
        let bar = Rect::from_min_max(pos2(row.left() + 48.0 + 12.0, row.top()), pos2(row.right() - 48.0 - 12.0, row.bottom()));
        let Some(song) = self.cur.song.as_ref().filter(|s| !s.timeline.bars.is_empty()) else {
            // no song: an empty rail, no playhead, nothing to grab.
            p.text(pos2(row.left() + 48.0, rail_y), Align2::RIGHT_CENTER, "0:00", text::time(), TEXT_OFF);
            p.text(pos2(bar.right() + 12.0, rail_y), Align2::LEFT_CENTER, "0:00", text::time(), TEXT_OFF);
            let rail = Rect::from_min_max(pos2(bar.left(), rail_y - 4.0), pos2(bar.right(), rail_y + 4.0));
            p.rect_filled(rail, 4, LINE);
            self.transport.drag = None;
            return;
        };
        let segments = sections(&song.score, &song.timeline);
        let spans = bar_spans(&song.timeline);
        let mut lines: Vec<f64> = spans.iter().map(|b| b.0).collect();
        lines.push(song.timeline.end_ms);
        let end = song.timeline.end_ms;
        let geom = SeekGeom::new(&segments, bar.left(), bar.width());
        let position = self.position();

        // the rail and its loop answer to one area; the labels above to their own.
        let hit = Rect::from_min_max(pos2(bar.left() - 9.0, label_y + 9.0), pos2(bar.right() + 9.0, row.bottom() + 2.0));
        let id = ui.scope_id().with("seek");
        let r = ui.interact(hit, id, Sense::click_and_drag());
        let pointer = r.interact_pointer_pos().or(r.hover_pos());
        let near = |x: f32, ms: f64| (x - geom.x_of(ms)).abs() <= 8.0;
        if let (Some(at), Some((a, b)), None) = (r.hover_pos(), self.cur.loop_ab, self.transport.drag)
            && (near(at.x, a) || near(at.x, b))
        {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
        if r.drag_started()
            && let Some(at) = r.interact_pointer_pos()
        {
            let ms = geom.ms_of(at.x);
            let shift = ui.input(|i| i.modifiers.shift);
            self.transport.drag = Some(match self.cur.loop_ab {
                _ if shift => Drag::NewLoop(snap(&lines, ms)),
                Some((a, _)) if near(at.x, a) => Drag::EdgeA,
                Some((_, b)) if near(at.x, b) => Drag::EdgeB,
                _ => Drag::Playhead,
            });
            self.transport.drag_ms = ms;
        }
        if let (Some(drag), Some(at)) = (self.transport.drag, r.interact_pointer_pos()) {
            let ms = geom.ms_of(at.x);
            self.transport.drag_ms = ms;
            let s = snap(&lines, ms);
            match (drag, self.cur.loop_ab) {
                (Drag::EdgeA, Some((_, b))) if s < b => self.live_loop(Some((s, b))),
                (Drag::EdgeB, Some((a, _))) if s > a => self.live_loop(Some((a, s))),
                (Drag::NewLoop(from), _) if s != from => self.live_loop(Some((from.min(s), from.max(s)))),
                _ => {}
            }
        }
        if r.drag_stopped() {
            match self.transport.drag.take() {
                Some(Drag::Playhead) => self.seek(self.transport.drag_ms),
                Some(Drag::NewLoop(_)) => {
                    // a new loop away from the song's place takes the song to it.
                    if let Some((a, b)) = self.cur.loop_ab
                        && !(a..b).contains(&position)
                    {
                        self.seek(a);
                    }
                    self.save_session();
                }
                Some(_) => self.save_session(),
                None => {}
            }
        } else if r.clicked()
            && let Some(at) = r.interact_pointer_pos()
        {
            self.seek(geom.ms_of(at.x));
        }
        let dragging = self.transport.drag;
        let shown = if dragging == Some(Drag::Playhead) { self.transport.drag_ms } else { self.position() };

        // the times either side.
        p.text(pos2(row.left() + 48.0, rail_y), Align2::RIGHT_CENTER, format_time(shown), text::time(), TEXT_1);
        p.text(pos2(bar.right() + 12.0, rail_y), Align2::LEFT_CENTER, format_time(end), text::time(), TEXT_2);

        // the section labels: the one playing in brass; a click goes to its start.
        let current = segments.iter().position(|s| shown < s.end).unwrap_or(segments.len().saturating_sub(1));
        let mut go_to = None;
        for (i, (s, &(x0, x1, start, _))) in segments.iter().zip(&geom.segs).enumerate() {
            if s.label.is_empty() || x1 - x0 < 18.0 {
                continue;
            }
            let area = Rect::from_min_max(pos2(x0, row.top() - 2.0), pos2(x1, label_y + 9.0));
            let lr = ui.interact(area, id.with(("section", i)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
            let color = if i == current {
                ACCENT
            } else if lr.hovered() {
                TEXT_1
            } else {
                TEXT_3
            };
            let label = widgets::elide(&p, &s.label.to_uppercase(), &text::overline(), x1 - x0 - 2.0);
            p.text(pos2(x0, label_y), Align2::LEFT_CENTER, label, text::overline(), color);
            if lr.clicked() {
                go_to = Some(start);
            }
        }
        if let Some(ms) = go_to {
            self.seek(ms);
        }

        // the rail, section by section, played part in brass.
        let hover = r.hovered() || dragging.is_some();
        let half = if hover { 6.0 } else { 4.0 };
        let px = geom.x_of(shown);
        for &(x0, x1, _, _) in &geom.segs {
            let rail = Rect::from_min_max(pos2(x0, rail_y - half), pos2(x1.max(x0 + 1.0), rail_y + half));
            p.rect_filled(rail, 4, LINE);
            if px > x0 {
                p.rect_filled(Rect::from_min_max(rail.min, pos2(px.min(x1), rail.max.y)), 4, ACCENT);
            }
        }

        // the loop over it, "A" and "B" under its edges.
        if let Some((a, b)) = self.cur.loop_ab {
            let (ax, bx) = (geom.x_of(a), geom.x_of(b));
            let rect = Rect::from_min_max(pos2(ax, rail_y - 9.0), pos2(bx.max(ax + 4.0), rail_y + 9.0));
            p.rect(rect, radius::XS, PRACTICE_TINT, Stroke::new(2.0, PRACTICE), StrokeKind::Inside);
            for (x, l) in [(ax, "A"), (bx, "B")] {
                p.text(pos2(x, rail_y + 16.0), Align2::CENTER_CENTER, l, font::mono_bold(10.0), PRACTICE);
            }
        }

        // the playhead, larger while dragged.
        let r_head = if dragging == Some(Drag::Playhead) { 13.0 } else { 9.0 };
        p.circle_filled(pos2(px, rail_y), r_head + 3.0, BG_1);
        p.circle_filled(pos2(px, rail_y), r_head, ACCENT);

        // the time under the pointer (or of what is dragged) in a tag over the rail.
        let tag_ms = match dragging {
            Some(Drag::EdgeA) => self.cur.loop_ab.map(|l| l.0),
            Some(Drag::EdgeB) => self.cur.loop_ab.map(|l| l.1),
            Some(Drag::NewLoop(_)) => pointer.map(|at| snap(&lines, geom.ms_of(at.x))),
            Some(Drag::Playhead) => Some(shown),
            None if r.hovered() => pointer.map(|at| geom.ms_of(at.x)),
            None => None,
        };
        if let Some(ms) = tag_ms {
            let fg = ui.ctx().layer_painter(LayerId::new(Order::Tooltip, id.with("tag")));
            let galley = fg.layout_no_wrap(format_time(ms), text::time(), TEXT_1);
            let x = geom.x_of(ms).clamp(bar.left() + 30.0, bar.right() - 30.0);
            let tag = Rect::from_center_size(pos2(x, rail_y - 22.0), galley.size() + vec2(14.0, 6.0));
            fg.rect(tag, radius::XS, BG_1, Stroke::new(1.0, LINE_STRONG), StrokeKind::Inside);
            fg.galley(tag.center() - galley.size() / 2.0, galley, TEXT_1);
        }
    }

    // ------------------------------------------------------------------ controls row (§6.2)

    fn controls_row(&mut self, ui: &mut Ui, row: Rect) {
        // the middle block stays in the middle while the right column has its least; in a narrow window the gaps
        // close first, then the middle moves left.
        let half = (row.width() - CENTER_W) / 2.0;
        let gap = (COLUMN_GAP - (RIGHT_MIN - (half - COLUMN_GAP)).max(0.0)).max(MIN_COLUMN_GAP);
        let shift = (RIGHT_MIN - (half - gap)).max(0.0);
        let center = Rect::from_center_size(row.center() - vec2(shift, 0.0), vec2(CENTER_W, row.height()));
        let left = Rect::from_min_max(row.min, pos2(center.left() - gap, row.bottom()));
        let right = Rect::from_min_max(pos2(center.right() + gap, row.top()), row.max);
        self.center_controls(ui, center);
        ui.scope_builder(UiBuilder::new().max_rect(left), |ui| {
            ui.set_clip_rect(left.expand(2.0));
            self.listen_block(ui, left);
        });
        let top = ui.max_rect().top();
        ui.scope_builder(UiBuilder::new().max_rect(right), |ui| {
            ui.set_clip_rect(right.expand2(vec2(2.0, 8.0)));
            self.speed_block(ui, right, top);
        });
    }

    fn center_controls(&mut self, ui: &mut Ui, rect: Rect) {
        let has_song = self.cur.song.is_some();
        let top = rect.center().y - 35.0;
        let at = |x: f32| Rect::from_min_size(pos2(x, top), vec2(66.0, 70.0));
        let mut x = rect.left();
        let put = |ui: &mut Ui, r: Rect, f: &mut dyn FnMut(&mut Ui) -> Response| ui.scope_builder(UiBuilder::new().max_rect(r), |ui| f(ui)).inner;

        let looping = self.cur.loop_ab.is_some();
        if put(ui, at(x), &mut |ui| widgets::mode_button(ui, icon::loop_, "Loop", looping, has_song))
            .on_hover_text("Loop do trecho (L) · Shift + arrastar na barra marca outro")
            .clicked()
        {
            self.toggle_loop();
        }
        x += 76.0;
        if put(ui, at(x), &mut |ui| widgets::step_button(ui, icon::prev_bar, "Anterior", has_song)).on_hover_text("Compasso anterior (←)").clicked() {
            self.step_bar(-1);
        }
        x += 76.0;
        self.play_button(ui, pos2(x + 46.0, rect.center().y), has_song);
        x += 102.0;
        if put(ui, at(x), &mut |ui| widgets::step_button(ui, icon::next_bar, "Próximo", has_song)).on_hover_text("Próximo compasso (→)").clicked() {
            self.step_bar(1);
        }
        x += 76.0;
        let (following, wait_on) = (self.following, self.wait_on);
        let r = put(ui, at(x), &mut |ui| widgets::mode_button(ui, icon::wait, "Esperar", wait_on, has_song && following));
        let r = r.on_hover_text(if following { "Esperar a nota (W)" } else { "Esperar a nota (W) · só na Highway" });
        if r.clicked() {
            self.set_wait(!self.wait_on);
        }
    }

    // the 80 px play (§10 "Play"): brass with a halo, the pause while the song runs or counts in.
    fn play_button(&mut self, ui: &mut Ui, center: Pos2, enabled: bool) {
        let rect = Rect::from_center_size(center, vec2(size::PLAY, size::PLAY));
        let r = ui.interact(rect, ui.scope_id().with("play"), if enabled { Sense::click() } else { Sense::hover() });
        let waiting = self.player.as_ref().and_then(|p| p.waiting()).is_some();
        let running = self.playing() || self.counting_in() || (self.wait_on && waiting);
        let (fill, halo, alpha, fg) = if !enabled {
            (BG_3, 0.0, 0.0, TEXT_OFF)
        } else if r.is_pointer_button_down_on() {
            (ACCENT_PRESS, 4.0, 0.14, ON_ACCENT)
        } else if r.hovered() {
            (ACCENT_HOVER, 8.0, 0.22, ON_ACCENT)
        } else {
            (ACCENT, 6.0, 0.14, ON_ACCENT)
        };
        let p = ui.painter();
        if halo > 0.0 {
            p.circle_filled(center, size::PLAY / 2.0 + halo, with_alpha(ACCENT, alpha));
        }
        p.circle_filled(center, size::PLAY / 2.0, fill);
        let glyph = Rect::from_center_size(center, vec2(36.0, 36.0));
        if running { icon::pause(p, glyph, fg) } else { icon::play(p, glyph, fg) }
        if r.has_focus() {
            widgets::focus_ring(p, rect, radius::PILL);
        }
        if r.on_hover_text(if running { "Pausar (Espaço)" } else { "Tocar (Espaço)" }).clicked() {
            // the plain play leaves the listening play, which pauses.
            if self.wait_on { self.set_wait(false) } else { self.play_pause() }
        }
    }

    // ------------------------------------------------------------------ left: listening

    fn listen_block(&mut self, ui: &mut Ui, col: Rect) {
        let on = self.input.is_some();
        let enabled = !self.devices.is_empty();
        let rms = self.input.as_ref().map(|i| i.last.lock().unwrap().rms).unwrap_or(0.0);
        if !on || rms > SILENCE_RMS {
            self.transport.quiet_since = None;
        } else {
            self.transport.quiet_since.get_or_insert_with(Instant::now);
        }
        let no_signal = on && self.transport.quiet_since.is_some_and(|t| t.elapsed() >= NO_SIGNAL_AFTER || self.heard_midi.is_none());
        // rms of a guitar DI sits around 0.01–0.3; a square root spreads that over the meter.
        let level = (rms * 3.0).sqrt().min(1.0) as f32;

        // the widest layout that fits: meter segment, note box, gap round the indicator, short title.
        let p = ui.painter().clone();
        let title_font = font::ui_semibold(17.0);
        let channel = format!("canal {}", channel_short(self.input_channel));
        let device = self.devices.get(self.device).map(|d| d.1.clone()).unwrap_or_else(|| "Sem entrada".into());
        let layouts = [(6.0, 96.0, 8.0, false), (6.0, 80.0, 6.0, false), (4.0, 72.0, 4.0, false), (4.0, 64.0, 4.0, true)];
        let mut pick = layouts[layouts.len() - 1];
        let mut col_w = 0.0;
        for l in layouts {
            let title = if on || l.3 { "Escuta" } else { "Escuta desligada" };
            let meter = 16.0 * l.0 + 15.0 * 2.0;
            let least_caption = if l.3 && !on { "desligada" } else { &channel };
            let least_caption = widgets::text_width(&p, least_caption, &text::caption()) + 16.0;
            let min_col = widgets::text_width(&p, title, &title_font).max(meter).max(least_caption);
            let total = 12.0 + 26.0 + 12.0 + min_col + 14.0 + 12.0 + 2.0 * l.1 + 2.0 * l.2 + 38.0;
            pick = l;
            col_w = min_col;
            if total <= col.width() {
                // what is left lets the caption grow toward its full length.
                let full = widgets::text_width(&p, &format!("{device} · {channel}"), &text::caption()) + 16.0;
                col_w = full.min(min_col + col.width() - total).min(240.0).max(min_col);
                break;
            }
        }
        let (seg_w, box_w, ind_gap, short) = pick;
        let title = if on || short { "Escuta" } else { "Escuta desligada" };
        // the caption: the device as far as it fits, then the channel; at the narrowest "desligada" takes the device's
        // place when the title had to drop it.
        let caption = if short && !on {
            "desligada".to_owned()
        } else {
            let room = col_w - 16.0 - widgets::text_width(&p, &format!(" · {channel}"), &text::caption());
            if room < 40.0 { channel.clone() } else { format!("{} · {channel}", widgets::elide(&p, &device, &text::caption(), room)) }
        };

        let cy = col.center().y;
        let button = Rect::from_min_size(pos2(col.left(), cy - size::LISTEN_BUTTON_H / 2.0), vec2(12.0 + 26.0 + 12.0 + col_w + 14.0, size::LISTEN_BUTTON_H));
        let text_x = button.left() + 50.0;
        let caption_zone = Rect::from_min_max(pos2(text_x - 4.0, button.top() + 44.0), pos2(button.right(), button.bottom()));
        let body = ui.interact(button, ui.scope_id().with("listen"), if enabled { Sense::click() } else { Sense::hover() });
        let menu = ui.interact(caption_zone, ui.scope_id().with("listen-menu"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let body = body.on_hover_text(if on { "Desligar a escuta (E)" } else { "Ligar a escuta (E)" });
        let hovered = body.hovered() && !menu.hovered();
        let fill = if body.is_pointer_button_down_on() && !menu.hovered() {
            LINE
        } else if hovered {
            BG_3
        } else {
            BG_2
        };
        let (stroke, glyph) = if !enabled {
            (Stroke::new(1.0, LINE_FAINT), TEXT_OFF)
        } else if on {
            (Stroke::new(2.0, PRACTICE), PRACTICE)
        } else {
            (Stroke::new(1.0, if hovered { LINE_STRONG } else { LINE }), TEXT_3)
        };
        p.rect(button, radius::LG, fill, stroke, StrokeKind::Inside);
        icon::wave(&p, Rect::from_center_size(pos2(button.left() + 12.0 + 13.0, cy), vec2(26.0, 26.0)), glyph);
        p.text(pos2(text_x, button.top() + 17.0), Align2::LEFT_CENTER, title, title_font, if enabled { TEXT_1 } else { TEXT_OFF });
        let lit = if on { (level * 16.0).round() as usize } else { 0 };
        for i in 0..16 {
            let seg = Rect::from_min_size(pos2(text_x + i as f32 * (seg_w + 2.0), button.top() + 29.0), vec2(seg_w, 12.0));
            p.rect_filled(seg, 1, meter_segment(i, i < lit));
        }
        let caption_color = if menu.hovered() || self.transport.menu_open { TEXT_1 } else { TEXT_2 };
        let shown = p.text(pos2(text_x, button.top() + 55.0), Align2::LEFT_CENTER, caption, text::caption(), caption_color);
        icon::chevron_down(&p, Rect::from_min_size(pos2(shown.right() + 2.0, shown.center().y - 7.0), vec2(14.0, 14.0)), caption_color);
        if menu.clicked() {
            self.transport.menu_open = !self.transport.menu_open;
            if self.transport.menu_open {
                self.load_devices();
            }
        } else if body.clicked() {
            self.toggle_listening();
        }
        self.transport.menu_anchor = Some(Rect::from_min_max(button.left_top(), caption_zone.max));

        // "Tocada", the indicator, "Esperada".
        let (heard, result) = (self.heard_midi, self.result);
        let expected = self.expected.clone();
        let [_, box_h] = size::NOTE_BOX;
        let heard_box = Rect::from_min_size(pos2(button.right() + 12.0, cy - box_h / 2.0), vec2(box_w, box_h));
        let indicator = pos2(heard_box.right() + ind_gap + 19.0, cy);
        let expected_box = Rect::from_min_size(pos2(indicator.x + 19.0 + ind_gap, heard_box.top()), vec2(box_w, box_h));
        let shown_result = if on && !no_signal { result } else { None };
        let border = match shown_result {
            Some(true) => Stroke::new(2.0, HIT),
            Some(false) => Stroke::new(2.0, MISS),
            None => Stroke::new(1.0, LINE),
        };
        // a strum on an expected chord shows its pitch classes for a while, not the one pitch YIN reads in it.
        let chord = self.heard_chord.as_ref().filter(|c| c.1.elapsed() < CHORD_SHOWN).map(|c| c.0.clone());
        let heard_text = chord.filter(|_| chroma::is_chord(&expected)).or_else(|| heard.map(note_name)).filter(|_| on && !no_signal);
        let heard_label = if no_signal { "Sem sinal" } else { "Tocada" };
        note_box(&p, heard_box, heard_label, heard_text.as_deref(), border, if on { TEXT_3 } else { TEXT_OFF });
        match shown_result {
            Some(true) => {
                p.circle_filled(indicator, 19.0, HIT);
                icon::check(&p, Rect::from_center_size(indicator, vec2(22.0, 22.0)), ON_HIT);
            }
            Some(false) => {
                p.circle_filled(indicator, 19.0, MISS);
                icon::close(&p, Rect::from_center_size(indicator, vec2(20.0, 20.0)), ON_MISS);
            }
            None => widgets::dashed_circle(&p, indicator, 18.5, Stroke::new(1.0, LINE)),
        }
        let expected_text = (on && !expected.is_empty()).then(|| expected.iter().map(|m| note_name(*m)).collect::<Vec<_>>().join(" "));
        note_box(&p, expected_box, "Esperada", expected_text.as_deref(), Stroke::new(1.0, LINE), if on { TEXT_3 } else { TEXT_OFF });
        if no_signal {
            let rect = Rect::from_min_max(heard_box.min, expected_box.max);
            ui.interact(rect, ui.scope_id().with("no-signal"), Sense::hover()).on_hover_text("Sem sinal na entrada: confira o cabo e o volume do pedal");
        }
    }

    // the menu under the listen button's "▾": the input device and its channel.
    fn input_menu(&mut self, ctx: &egui::Context) {
        if !self.transport.menu_open {
            return;
        }
        let Some(anchor) = self.transport.menu_anchor else { return };
        let mut pick_device = None;
        let mut pick_channel = None;
        let area = egui::Area::new(Id::unique("input-menu"))
            .order(Order::Foreground)
            .pivot(Align2::LEFT_BOTTOM)
            .fixed_pos(anchor.left_top() - vec2(0.0, 8.0))
            .show(ctx, |ui| {
                widgets::popover_frame().inner_margin(8).show(ui, |ui| {
                    ui.set_width(320.0);
                    ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
                    menu_heading(ui, "Entrada");
                    if self.devices.is_empty() {
                        menu_row(ui, "Nenhuma entrada de áudio", false, false);
                    }
                    for (i, (_, name)) in self.devices.iter().enumerate() {
                        if menu_row(ui, name, i == self.device, true).clicked() {
                            pick_device = Some(i);
                        }
                    }
                    ui.add_space(6.0);
                    menu_heading(ui, "Canal");
                    for c in InputChannel::ALL {
                        if menu_row(ui, c.label(), c == self.input_channel, true).clicked() {
                            pick_channel = Some(c);
                        }
                    }
                });
            });
        if let Some(i) = pick_device {
            self.transport.menu_open = false;
            self.device_picked = true;
            if i != self.device {
                self.device = i;
                // an open input moves to the new device.
                if self.input.is_some() {
                    self.stop_listening();
                    self.start_listening();
                }
            }
        }
        if let Some(c) = pick_channel {
            self.transport.menu_open = false;
            self.input_channel = c;
            if let Some(input) = &self.input {
                input.set_channel(c);
            }
        }
        // a click anywhere else folds it away.
        let outside = ctx.input(|i| i.pointer.any_pressed())
            && ctx.input(|i| i.pointer.interact_pos()).is_some_and(|p| !area.response.rect.contains(p) && !anchor.contains(p));
        if outside {
            self.transport.menu_open = false;
        }
    }

    // ------------------------------------------------------------------ right: sound, speed, metronome, count-in

    fn speed_block(&mut self, ui: &mut Ui, col: Rect, top: f32) {
        let has_song = self.cur.song.is_some();
        let cy = col.center().y;
        let modes = 66.0 * 2.0 + 10.0;
        let p = ui.painter().clone();
        // the sound button takes what it would like; then the speed's middle column shrinks, and its bpm line with it,
        // and then the sound button gives up its words for an icon.
        let sound_want = self.sound_button_width(&p);
        let mid = (col.width() - modes - 10.0 - 112.0 - 4.0 - sound_want).clamp(72.0, 100.0);
        let mid = mid.min((col.width() - modes - 10.0 - 112.0 - 4.0 - 48.0).max(64.0));
        let group_w = 112.0 + mid;
        let count = Rect::from_min_size(pos2(col.right() - 66.0, cy - 35.0), vec2(66.0, 70.0));
        let metronome = count.translate(vec2(-76.0, 0.0));
        let group = Rect::from_min_size(pos2(metronome.left() - 10.0 - group_w, cy - size::SPEED_GROUP_H / 2.0), vec2(group_w, size::SPEED_GROUP_H));
        let sound_w = sound_want.min(group.left() - 4.0 - col.left()).max(48.0);
        let sound = Rect::from_min_size(pos2(group.left() - 4.0 - sound_w, cy - size::SOUND_BUTTON_H / 2.0), vec2(sound_w, size::SOUND_BUTTON_H));
        self.sound_button(ui, sound, top);

        p.rect(group, radius::XL, BG_0, Stroke::new(1.0, LINE), StrokeKind::Inside);
        let speed = self.cur.speed;
        let minus = Rect::from_center_size(pos2(group.left() + 6.0 + 22.0, cy), vec2(44.0, 44.0));
        let plus = Rect::from_center_size(pos2(group.right() - 6.0 - 22.0, cy), vec2(44.0, 44.0));
        if speed_step(ui, minus, "speed-", icon::minus, has_song && speed > 25).on_hover_text("Mais devagar (↓)").clicked() {
            self.set_speed(speed.saturating_sub(5));
        }
        if speed_step(ui, plus, "speed+", icon::plus, has_song && speed < 100).on_hover_text("Mais rápido (↑)").clicked() {
            self.set_speed(speed + 5);
        }
        let middle = Rect::from_center_size(pos2((minus.right() + plus.left()) / 2.0, cy), vec2(mid, size::SPEED_GROUP_H));
        widgets::overline(&p, pos2(middle.center().x, group.top() + 14.0), Align2::CENTER_CENTER, "Velocidade", TEXT_3);
        let value = format!("{speed}%");
        p.text(pos2(middle.center().x, group.top() + 38.0), Align2::CENTER_CENTER, value, text::number(), if has_song { TEXT_1 } else { TEXT_OFF });
        let bpm = match &self.cur.song {
            Some(song) => {
                let written = tempo_at(&song.score, &song.timeline, self.position());
                let played = (written * speed as f64 / 100.0).round();
                let long = format!("{played} de {} bpm", written.round());
                if widgets::text_width(&p, &long, &font::mono(12.0)) <= mid + 8.0 { long } else { format!("{played}/{} bpm", written.round()) }
            }
            None => "— bpm".into(),
        };
        p.text(pos2(middle.center().x, group.top() + 63.0), Align2::CENTER_CENTER, bpm, font::mono(12.0), if has_song { TEXT_2 } else { TEXT_OFF });
        let r = ui.interact(middle.shrink2(vec2(0.0, 4.0)), ui.scope_id().with("speed-value"), Sense::click());
        if has_song && r.on_hover_text("Duplo clique volta a 100%").double_clicked() {
            self.set_speed(100);
        }

        // with the click alone the metronome is on and locked: it shows on and takes no click.
        let locked = self.cur.sound.source == SoundSource::ClickOnly;
        let on = self.cur.sound.clicking();
        let put = |ui: &mut Ui, r: Rect, f: &mut dyn FnMut(&mut Ui) -> Response| ui.scope_builder(UiBuilder::new().max_rect(r), |ui| f(ui)).inner;
        let tip = if locked { "Ligado pela fonte Só metrônomo" } else { "Metrônomo por cima da música (M)" };
        let r = put(ui, metronome, &mut |ui| widgets::mode_button(ui, icon::metronome, "Metrônomo", on, has_song)).on_hover_text(tip);
        if r.clicked() && !locked {
            self.set_metronome(!on);
        }
        let on = self.count_in_on;
        if put(ui, count, &mut |ui| widgets::mode_button(ui, count_in_icon, "Contagem", on, has_song))
            .on_hover_text("Contagem antes de tocar (C)")
            .clicked()
        {
            self.set_count_in(!on);
        }
    }
}

// a box of the listening (§6.2): an overline and a note in `note()`, "—" when there is none.
fn note_box(p: &Painter, rect: Rect, label: &str, note: Option<&str>, border: Stroke, label_color: Color32) {
    p.rect(rect, radius::LG, BG_0, border, StrokeKind::Inside);
    widgets::overline(p, pos2(rect.center().x, rect.top() + 15.0), Align2::CENTER_CENTER, label, label_color);
    let at = pos2(rect.center().x, rect.top() + 44.0);
    match note {
        Some(n) => {
            let (n, f) = fitted(p, n, text::note().size, rect.width() - 12.0);
            p.text(at, Align2::CENTER_CENTER, n, f, TEXT_1);
        }
        None => {
            p.text(at, Align2::CENTER_CENTER, "—", text::note(), TEXT_OFF);
        }
    }
}

// the speed's − and +: 44, `BG_2`, radius 10.
fn speed_step(ui: &mut Ui, rect: Rect, id: &str, glyph: widgets::Icon, enabled: bool) -> Response {
    let r = ui.interact(rect, ui.scope_id().with(id), if enabled { Sense::click() } else { Sense::hover() });
    let fill = if !enabled {
        BG_1
    } else if r.is_pointer_button_down_on() {
        LINE
    } else if r.hovered() {
        BG_3
    } else {
        BG_2
    };
    let p = ui.painter();
    p.rect_filled(rect, radius::MD, fill);
    glyph(p, Rect::from_center_size(rect.center(), vec2(20.0, 20.0)), if enabled { TEXT_1 } else { TEXT_OFF });
    r
}

fn menu_heading(ui: &mut Ui, label: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
    widgets::overline(ui.painter(), pos2(rect.left() + 10.0, rect.center().y), Align2::LEFT_CENTER, label, TEXT_3);
}

// a row of the input menu: the one picked has the check.
fn menu_row(ui: &mut Ui, label: &str, picked: bool, enabled: bool) -> Response {
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), if enabled { Sense::click() } else { Sense::hover() });
    let p = ui.painter();
    if enabled && r.hovered() {
        p.rect_filled(rect, radius::SM, BG_3);
    }
    let fg = if !enabled {
        TEXT_3
    } else if picked || r.hovered() {
        TEXT_1
    } else {
        TEXT_2
    };
    let label = widgets::elide(p, label, &text::body(), rect.width() - 52.0);
    p.text(pos2(rect.left() + 10.0, rect.center().y), Align2::LEFT_CENTER, label, text::body(), fg);
    if picked {
        icon::check(p, Rect::from_center_size(pos2(rect.right() - 20.0, rect.center().y), vec2(18.0, 18.0)), ACCENT);
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::score::MasterBar;

    fn bar(section: Option<&str>) -> MasterBar {
        MasterBar { num: 4, den: 4, section: section.map(String::from), tempo: Some(120.0), ..Default::default() }
    }

    fn song(bars: Vec<MasterBar>) -> (Score, Timeline) {
        let score = Score { title: String::new(), artist: String::new(), master_bars: bars, tracks: vec![] };
        let timeline = Timeline::new(&score);
        (score, timeline)
    }

    // at 120 a 4/4 bar lasts 2 s; a repeated section shows once per pass, and bars before the first marker make an
    // unlabelled one.
    #[test]
    fn sections_in_played_order() {
        let mut bars = vec![bar(None), bar(Some("Verse")), bar(None), bar(Some("Chorus"))];
        bars[1].repeat_start = true;
        bars[2].repeat_count = 2;
        let (score, timeline) = song(bars);
        let s = sections(&score, &timeline);
        let got: Vec<(&str, f64, f64)> = s.iter().map(|s| (s.label.as_str(), s.start, s.end)).collect();
        assert_eq!(got, vec![("", 0.0, 2000.0), ("Verse", 2000.0, 6000.0), ("Verse", 6000.0, 10000.0), ("Chorus", 10000.0, 12000.0)]);
    }

    #[test]
    fn stepping_bars() {
        let starts = [0.0, 2000.0, 4000.0, 6000.0];
        assert_eq!(bar_step(&starts, 2500.0, 1), Some(4000.0));
        assert_eq!(bar_step(&starts, 6500.0, 1), None);
        // back from the middle of a bar: its start; from its start: the bar before; from the first: stays.
        assert_eq!(bar_step(&starts, 2500.0, -1), Some(2000.0));
        assert_eq!(bar_step(&starts, 2100.0, -1), Some(0.0));
        assert_eq!(bar_step(&starts, 4000.0, -1), Some(2000.0));
        assert_eq!(bar_step(&starts, 100.0, -1), Some(0.0));
    }

    #[test]
    fn default_loop_is_the_section_or_the_bar() {
        let (score, timeline) = song(vec![bar(Some("Intro")), bar(None), bar(Some("Verse")), bar(None)]);
        let spans = bar_spans(&timeline);
        assert_eq!(default_loop(&sections(&score, &timeline), &spans, 4500.0), Some((4000.0, 8000.0)));
        let (score, timeline) = song(vec![bar(None), bar(None), bar(None)]);
        let spans = bar_spans(&timeline);
        assert_eq!(default_loop(&sections(&score, &timeline), &spans, 2500.0), Some((2000.0, 4000.0)));
    }

    // the rail's sections are as wide as they last, with the gaps between; a point in a gap is the next start.
    #[test]
    fn seek_geometry() {
        let segs = vec![
            Segment { label: "A".into(), start: 0.0, end: 1000.0 },
            Segment { label: "B".into(), start: 1000.0, end: 4000.0 },
        ];
        let g = SeekGeom::new(&segs, 0.0, 403.0);
        assert_eq!(g.segs[0].1, 100.0);
        assert_eq!(g.segs[1].0, 103.0);
        assert_eq!(g.x_of(500.0), 50.0);
        assert_eq!(g.x_of(2500.0), 253.0);
        assert_eq!(g.ms_of(101.5), 1000.0);
        assert_eq!(g.ms_of(253.0), 2500.0);
        assert_eq!(snap(&[0.0, 2000.0, 4000.0], 2900.0), 2000.0);
    }

    #[test]
    fn tempo_where_the_song_is() {
        let mut bars = vec![bar(None), bar(None), bar(None)];
        bars[1].tempo = None;
        bars[2].tempo = Some(60.0);
        let (score, timeline) = song(bars);
        assert_eq!(tempo_at(&score, &timeline, 3000.0), 120.0);
        assert_eq!(tempo_at(&score, &timeline, 4500.0), 60.0);
    }
}

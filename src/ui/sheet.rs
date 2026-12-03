//! The tab as a page (docs/ui-handoff.md §5.1), drawn by the app: bars laid out in systems across the width, the
//! strings with the frets on them, the rhythm under the staff and the marks above it (bar numbers, chords, sections,
//! tempo, endings, palm mute, bends, vibrato), a beat cursor that glides between beats while the song plays, the
//! current bar lit and the system it is on raised on a card. Drum tracks get a five-line percussion staff instead,
//! each drum on its line or space with its head, stems up and beams over the staff.
//!
//! Every system is `size::TAB_SYSTEM_H` tall for a six-string track with nothing over its staff; the rows a system
//! needs for its marks (tempo changes, endings, palm mute, bends…) go between the chords and the staff and push the
//! staff down, and other string counts move everything under the staff with it.
//!
//! The page has a zoom of its own, apart from the window's: it is laid out at the width divided by the zoom and
//! drawn through a [`Pen`] that scales every shape and font size, so a zoomed tab stays sharp.

use std::collections::BTreeMap;

use eframe::egui::epaint::EllipseShape;
use eframe::egui::emath::TSTransform;
use eframe::egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2, pos2, vec2};

use super::widgets;
use crate::music::pitch_class;
use crate::score::{Beat, Brush, Harmonic, MasterBar, Note, QUARTER_TICKS, Score, Slide, Stroke as Pick, Track};
use crate::theme::{color::*, font, size, text};
use crate::timeline::Timeline;

/// The page's padding left and right (§5.1, "Padding 16/28").
pub const PAD_X: f32 = 28.0;
/// The page's padding over the info line, which stays above the scrolling page.
pub const PAD_TOP: f32 = 16.0;
/// The info line's height (§5.1).
pub const INFO_H: f32 = 28.0;
/// The gap between the blocks of the page: info line, systems.
pub const GAP: f32 = size::TAB_SYSTEM_GAP;
const PAD_BOTTOM: f32 = 16.0;
// the bars end this far inside the system's right edge.
const INNER_RIGHT: f32 = 16.0;
// the header (bar number and chords) at the system's top + 4; the rows for marks go between it and the staff.
const HEADER_Y: f32 = 4.0;
const HEADER_MID: f32 = HEADER_Y + 13.0;
const ROWS_TOP: f32 = 30.0;
const ROW_H: f32 = 20.0;
const RADIUS: f32 = 12.0;
// how far the current bar's light reaches over and under the staff, and the cursor past it (y 36–162, 30–170).
const LIT_OVER: f32 = 8.0;
const CURSOR_OVER: f32 = 6.0;
const CURSOR_UNDER: f32 = 8.0;
// under a tab staff: the stems start 8 under it and are 16 long, the beams end with them.
const STEM_GAP: f32 = 8.0;
const STEM_LEN: f32 = 16.0;
const BEAM_H: f32 = 4.0;
const BEAM_STEP: f32 = 7.0;
const STEM_W: f32 = 2.0;
// what a six-string system has under its last line: stems, beams, tuplet numbers (196 − 44 − 5 × 22).
const UNDER_TAB: f32 = size::TAB_SYSTEM_H - size::TAB_FIRST_LINE_Y - 5.0 * size::TAB_LINE_GAP;
const FRET_SIZE: f32 = 19.0;
const GRACE_SIZE: f32 = 14.0;
// JetBrains Mono's advance, in ems.
const MONO_ADVANCE: f32 = 0.6;
// a fret's cut through its line and its pill when it sounds now.
const FRET_PAD: f32 = 4.0;
const PILL_H: f32 = 24.0;
// the digits sit a little high in their line box; this centres them on the string.
const FRET_NUDGE: f32 = 1.0;
const BEAT_PAD_LEFT: f32 = 18.0;
const BEAT_PAD_RIGHT: f32 = 14.0;
const TIME_SIG_W: f32 = 30.0;
const REPEAT_W: f32 = 14.0;
const DRUM_GAP: f32 = 14.0;
// room over a drum staff for the cymbals' ledger lines and the beams, and under it for the feet's stems.
const DRUM_ABOVE: f32 = 3.0 * DRUM_GAP;
const DRUM_BELOW: f32 = 2.5 * DRUM_GAP;
const TECH: f32 = 2.0;

// a beat's place in its bar: the tick it starts on and, for grace notes, how far before the beat they sit (-1 the
// nearest).
type Key = (i64, i32);

pub struct BarBox {
    pub system: usize,
    pub x0: f32,
    pub x1: f32,
    time_sig: bool,
    repeat_start: bool,
    // x of every onset, main beats and grace notes.
    onsets: BTreeMap<Key, f32>,
    // per voice, per beat: the beat's key.
    keys: Vec<Vec<Key>>,
}

impl BarBox {
    pub fn beat_x(&self, voice: usize, beat: usize) -> Option<f32> {
        self.onsets.get(self.keys.get(voice)?.get(beat)?).copied()
    }

    // the main onsets (no grace notes), by tick within the bar.
    fn main_onsets(&self) -> impl Iterator<Item = (f64, f32)> + '_ {
        self.onsets.iter().filter(|(k, _)| k.1 == 0).map(|(k, x)| (k.0 as f64, *x))
    }
}

// a bar before it goes into a system: its onsets' widths, its beats' keys, its natural width, whether it shows a
// time signature and starts a repeat.
type Natural = (BTreeMap<Key, f32>, Vec<Vec<Key>>, f32, bool, bool);

// the rows over the staff a system needs, at their middle's y on the page.
#[derive(Default, Clone, Copy)]
struct Rows {
    marks: Option<f32>,
    sustain: Option<f32>,
    effect: Option<f32>,
}

pub struct System {
    pub top: f32,
    pub staff_top: f32,
    pub bottom: f32,
    pub bars: std::ops::Range<usize>,
    rows: Rows,
}

pub struct Layout {
    pub height: f32,
    pub width: f32,
    pub systems: Vec<System>,
    pub bars: Vec<BarBox>,
    strings: usize,
    gap: f32,
    drums: bool,
    // the strings' names, the highest first.
    names: Vec<String>,
}

// the room a beat takes after it, growing with its length but less than in proportion, as engravers space notes.
fn spring(ticks: f64) -> f32 {
    24.0 + 34.0 * ((ticks / QUARTER_TICKS) as f32).powf(0.62)
}

// a tied note shows, in parentheses, only on a bar's first beat or under a bend; elsewhere the tie says it all, as
// in alphaTab.
fn fret_text(note: &Note, first: bool) -> String {
    if note.tie && !first && note.bend.is_empty() {
        return String::new();
    }
    if note.dead {
        return "x".into();
    }
    let fret = match note.harmonic {
        Some(Harmonic::Natural(at)) => format!("<{}>", trim(at)),
        Some(Harmonic::Artificial(_)) => format!("{}<>", note.fret),
        None => note.fret.to_string(),
    };
    if note.ghost || note.tie { format!("({fret})") } else { fret }
}

fn trim(v: f64) -> String {
    if v.fract().abs() < 0.01 { format!("{}", v.round() as i64) } else { format!("{v:.1}") }
}

/// The strings' names as the gutter shows them, the highest first: "e B G D A E" in standard tuning, the top one in
/// lower case when it has the bottom one's name.
pub fn string_names(tuning: &[i32]) -> Vec<String> {
    let mut names: Vec<String> = tuning.iter().map(|&m| pitch_class(m).to_owned()).collect();
    if names.len() > 1 && names.first() == names.last() {
        names[0] = names[0].to_lowercase();
    }
    names
}

/// The tuning for the info line: "Afinação padrão" for standard guitar or bass tuning, otherwise the strings' names
/// from the lowest up ("D A D G B E"), sharps as "#".
pub fn tuning_text(tuning: &[i32]) -> String {
    // standard guitar (7 strings down to B) and bass (5 strings down to B), highest first.
    const GUITAR: [i32; 7] = [64, 59, 55, 50, 45, 40, 35];
    const BASS: [i32; 5] = [43, 38, 33, 28, 23];
    let standard = match tuning.len() {
        6 | 7 => tuning == &GUITAR[..tuning.len()],
        4 | 5 => tuning == &BASS[..tuning.len()],
        _ => false,
    };
    if standard {
        return "Afinação padrão".into();
    }
    // Barlow has no ♯.
    tuning.iter().rev().map(|&m| pitch_class(m).replace('♯', "#")).collect::<Vec<_>>().join(" ")
}

/// The section the bar is in: the last one named at or before it.
pub fn section_at(score: &Score, bar: usize) -> Option<&str> {
    score.master_bars.get(..=bar.min(score.master_bars.len().saturating_sub(1)))?.iter().rev().find_map(|m| m.section.as_deref())
}

/// The written tempo at the bar, in quarters per minute.
pub fn tempo_at(score: &Score, bar: usize) -> Option<f64> {
    score.master_bars.get(..=bar.min(score.master_bars.len().saturating_sub(1)))?.iter().rev().find_map(|m| m.tempo)
}

/// A bend's amount as tab writes it, in whole tones: "¼", "½", "1", "1½".
pub fn bend_label(semis: f64) -> String {
    let quarters = (semis * 2.0).round() as i64;
    let frac = ["", "¼", "½", "¾"][(quarters % 4) as usize];
    match quarters / 4 {
        0 => frac.to_owned(),
        w => format!("{w}{frac}"),
    }
}

/// A quarter note drawn with shapes (the fonts have no ♩): its head's left at `left`, the note `h` tall with its
/// middle at `left.y`. Returns its width.
pub fn quarter_note(add: &dyn Fn(Shape), left: Pos2, h: f32, color: Color32) -> f32 {
    let (rx, ry) = (h * 0.25, h * 0.18);
    let head = pos2(left.x + rx, left.y + h * 0.5 - ry);
    let mut e = EllipseShape::filled(head, vec2(rx, ry), color);
    e.angle = -0.35;
    add(e.into());
    let x = head.x + rx * 0.9;
    add(Shape::line_segment([pos2(x, head.y - ry * 0.2), pos2(x, left.y - h * 0.5)], Stroke::new((h * 0.09).max(1.2), color)));
    2.0 * rx + 1.0
}

/// A painter for the page at a zoom: points are drawn scaled by `zoom` about `base`, the page's top left on screen.
/// Callers keep working in unzoomed coordinates; what it gives back (text rects) is in those too.
pub struct Pen<'a> {
    painter: &'a Painter,
    zoom: TSTransform,
}

impl<'a> Pen<'a> {
    pub fn new(painter: &'a Painter, base: Vec2, zoom: f32) -> Pen<'a> {
        Pen { painter, zoom: TSTransform::new(base * (1.0 - zoom), zoom) }
    }

    pub fn add(&self, shape: impl Into<Shape>) {
        let mut shape = shape.into();
        shape.transform(self.zoom);
        self.painter.add(shape);
    }

    pub fn line_segment(&self, points: [Pos2; 2], stroke: impl Into<Stroke>) {
        self.add(Shape::line_segment(points, stroke));
    }

    pub fn circle_filled(&self, center: Pos2, radius: f32, color: Color32) {
        self.add(Shape::circle_filled(center, radius, color));
    }

    pub fn circle_stroke(&self, center: Pos2, radius: f32, stroke: impl Into<Stroke>) {
        self.add(Shape::circle_stroke(center, radius, stroke));
    }

    pub fn rect_filled(&self, rect: Rect, corner_radius: f32, color: Color32) {
        self.add(Shape::rect_filled(rect, corner_radius, color));
    }

    pub fn rect_stroke(&self, rect: Rect, corner_radius: f32, stroke: Stroke) {
        self.add(Shape::rect_stroke(rect, corner_radius, stroke, StrokeKind::Inside));
    }

    // `text` cut with an ellipsis to fit `width` (unzoomed, as the page measures).
    pub fn elide(&self, text: &str, font: &FontId, width: f32) -> String {
        widgets::elide(self.painter, text, font, width)
    }

    // laid out at the zoomed size rather than scaled, so the glyphs are drawn for it.
    pub fn text(&self, pos: Pos2, anchor: Align2, text: impl ToString, font: FontId, color: Color32) -> Rect {
        let font = FontId::new(font.size * self.zoom.scaling, font.family);
        let r = self.painter.text(self.zoom * pos, anchor, text, font, color);
        self.zoom.inverse() * r
    }
}

fn fret_width(text: &str, size: f32) -> f32 {
    text.chars().count() as f32 * size * MONO_ADVANCE
}

impl Layout {
    pub fn new(score: &Score, track: &Track, width: f32) -> Layout {
        let drums = track.is_drums;
        let strings = if drums { 5 } else { track.strings().max(1) };
        let gap = if drums { DRUM_GAP } else { size::TAB_LINE_GAP };
        let staff_h = (strings - 1) as f32 * gap;
        let left = PAD_X + size::TAB_GUTTER_L;
        let content_w = (width - left - PAD_X - INNER_RIGHT).max(200.0);

        // each bar's onsets and natural width.
        let mut naturals: Vec<Natural> = Vec::new();
        let mut last_sig = (0, 0);
        for (i, mb) in score.master_bars.iter().enumerate() {
            let bar = track.bars.get(i);
            let mut widths: BTreeMap<Key, f32> = BTreeMap::new();
            let mut keys = Vec::new();
            for voice in bar.map(|b| b.voices.as_slice()).unwrap_or(&[]) {
                let mut tick = 0.0f64;
                let mut vkeys = Vec::new();
                let mut graces: Vec<usize> = Vec::new();
                for (b, beat) in voice.beats.iter().enumerate() {
                    vkeys.push((0, 0));
                    if beat.grace.is_some() {
                        graces.push(b);
                        continue;
                    }
                    let t = tick.round() as i64;
                    let n = graces.len() as i32;
                    for (g, &gb) in graces.iter().enumerate() {
                        let key = (t, g as i32 - n);
                        vkeys[gb] = key;
                        let chars = voice.beats[gb].notes.iter().map(|n| fret_text(n, gb == 0).len().max(1)).max().unwrap_or(1);
                        let need = chars as f32 * GRACE_SIZE * MONO_ADVANCE + 8.0;
                        let w = widths.entry(key).or_insert(0.0f32);
                        *w = w.max(need.max(26.0));
                    }
                    graces.clear();
                    vkeys[b] = (t, 0);
                    if beat.empty {
                        continue;
                    }
                    let chars = beat.notes.iter().map(|n| fret_text(n, b == 0).len().max(1)).max().unwrap_or(1);
                    let need = chars as f32 * FRET_SIZE * MONO_ADVANCE + 2.0 * FRET_PAD + 8.0;
                    let w = widths.entry((t, 0)).or_insert(f32::MAX);
                    *w = w.min(spring(beat.ticks())).max(need);
                    tick += beat.ticks();
                }
                let t = tick.round() as i64;
                let n = graces.len() as i32;
                for (g, &gb) in graces.iter().enumerate() {
                    vkeys[gb] = (t, g as i32 - n);
                    widths.insert((t, g as i32 - n), 26.0);
                }
                keys.push(vkeys);
            }
            for w in widths.values_mut() {
                if *w == f32::MAX {
                    *w = spring(QUARTER_TICKS);
                }
            }
            let sig = (mb.num, mb.den);
            let time_sig = i == 0 || sig != last_sig;
            last_sig = sig;
            let mut natural = BEAT_PAD_LEFT + BEAT_PAD_RIGHT + widths.values().sum::<f32>();
            if time_sig {
                natural += TIME_SIG_W;
            }
            if mb.repeat_start {
                natural += REPEAT_W;
            }
            naturals.push((widths, keys, natural.max(72.0), time_sig, mb.repeat_start));
        }

        // bars into systems, greedily, each system stretched to the width but a short last one.
        let mut lines: Vec<std::ops::Range<usize>> = Vec::new();
        let mut start = 0;
        let mut used = 0.0;
        for (i, n) in naturals.iter().enumerate() {
            if i > start && used + n.2 > content_w {
                lines.push(start..i);
                start = i;
                used = 0.0;
            }
            used += n.2;
        }
        if start < naturals.len() {
            lines.push(start..naturals.len());
        }

        let mut bars: Vec<BarBox> = Vec::with_capacity(naturals.len());
        let mut systems = Vec::new();
        let mut y = GAP;
        let last_line = lines.len().saturating_sub(1);
        for (s, range) in lines.into_iter().enumerate() {
            let total: f32 = naturals[range.clone()].iter().map(|n| n.2).sum();
            let springs: f32 = naturals[range.clone()].iter().map(|n| n.0.values().sum::<f32>()).sum();
            let fill = total / content_w;
            let extra = if s == last_line && fill < 0.75 { 0.0 } else { (content_w - total).max(0.0) };
            let k = if springs > 0.0 { 1.0 + extra / springs } else { 1.0 };
            let mut x = left;
            for i in range.clone() {
                let (widths, keys, _, time_sig, repeat_start) = &naturals[i];
                let x0 = x;
                x += BEAT_PAD_LEFT;
                if *time_sig {
                    x += TIME_SIG_W;
                }
                if *repeat_start {
                    x += REPEAT_W;
                }
                let mut onsets = BTreeMap::new();
                for (key, w) in widths {
                    // a grace note sits just before its beat; the main beat's spring takes the stretch.
                    onsets.insert(*key, x);
                    x += if key.1 == 0 { w * k } else { *w };
                }
                x += BEAT_PAD_RIGHT;
                bars.push(BarBox { system: s, x0, x1: x, time_sig: *time_sig, repeat_start: *repeat_start, onsets, keys: keys.clone() });
            }
            if extra > 0.0
                && let Some(last) = bars.last_mut()
            {
                last.x1 = left + content_w;
            }

            // the rows over the staff this system needs.
            let mut has = [false; 3];
            for i in range.clone() {
                let mb = &score.master_bars[i];
                let prev_tempo = if i > 0 { tempo_at(score, i - 1) } else { None };
                has[0] |= mb.tempo.is_some() && i > 0 && mb.tempo != prev_tempo;
                has[0] |= mb.alternate_endings != 0 || mb.repeat_count > 2;
                for voice in track.bars.get(i).map(|b| b.voices.as_slice()).unwrap_or(&[]) {
                    for beat in &voice.beats {
                        has[0] |= beat.text.is_some();
                        has[1] |= beat.palm_mute || beat.let_ring;
                        has[2] |= beat.vibrato_any()
                            || beat.notes.iter().any(|n| !n.bend.is_empty() || matches!(n.harmonic, Some(Harmonic::Artificial(_))) || n.accent > 0)
                            || beat.tremolo
                            || !beat.whammy.is_empty()
                            || beat.pick_stroke.is_some();
                    }
                }
            }
            let mut row_y = y + ROWS_TOP;
            let mut take = |on: bool| -> Option<f32> {
                if !on {
                    return None;
                }
                let at = row_y + ROW_H / 2.0;
                row_y += ROW_H;
                Some(at)
            };
            let rows = Rows { marks: take(has[0]), sustain: take(has[1]), effect: take(has[2]) };
            let pushed = row_y - (y + ROWS_TOP);
            let staff_top = y + size::TAB_FIRST_LINE_Y + pushed + if drums { DRUM_ABOVE } else { 0.0 };
            let under = if drums { DRUM_BELOW + 18.0 } else { UNDER_TAB };
            let bottom = staff_top + staff_h + under;
            systems.push(System { top: y, staff_top, bottom, bars: range, rows });
            y = bottom + GAP;
        }
        let names = if drums { vec![] } else { string_names(&track.tuning) };
        Layout { height: y - GAP + PAD_BOTTOM, width, systems, bars, strings, gap, drums, names }
    }

    fn string_y(&self, system: &System, string: usize) -> f32 {
        system.staff_top + string as f32 * self.gap
    }

    fn staff_bottom(&self, system: &System) -> f32 {
        system.staff_top + (self.strings - 1) as f32 * self.gap
    }

    // a drum staff's place, in half gaps down from the top line.
    fn step_y(&self, system: &System, step: i32) -> f32 {
        system.staff_top + step as f32 * self.gap / 2.0
    }

    // the band the current bar lights: from just over the staff to just under it (over the cymbals and under the
    // feet's stems on a drum staff).
    fn lit_span(&self, system: &System) -> (f32, f32) {
        if self.drums {
            (system.staff_top - DRUM_ABOVE - LIT_OVER, self.staff_bottom(system) + DRUM_BELOW + LIT_OVER)
        } else {
            (system.staff_top - LIT_OVER, self.staff_bottom(system) + LIT_OVER)
        }
    }

    fn cursor_span(&self, system: &System) -> (f32, f32) {
        let (top, bottom) = self.lit_span(system);
        (top - CURSOR_OVER, bottom + CURSOR_UNDER)
    }

    /// The system's card, from the page's padding on the left to the one on the right.
    pub fn system_rect(&self, system: &System) -> Rect {
        Rect::from_min_max(pos2(PAD_X, system.top), pos2(self.width - PAD_X, system.bottom))
    }

    // the bar and the tick within it under a point of the page.
    pub fn hit(&self, p: Pos2) -> Option<(usize, f64)> {
        let s = self.systems.iter().position(|s| p.y >= s.top - GAP / 2.0 && p.y <= s.bottom + GAP / 2.0)?;
        let bar = self.systems[s].bars.clone().find(|&b| p.x >= self.bars[b].x0 && p.x < self.bars[b].x1)?;
        let tick = self.bars[bar]
            .main_onsets()
            .min_by(|a, b| (a.1 - p.x).abs().total_cmp(&(b.1 - p.x).abs()))
            .map(|o| o.0)
            .unwrap_or(0.0);
        Some((bar, tick))
    }
}

impl Beat {
    fn vibrato_any(&self) -> bool {
        self.whammy_vibrato.is_some() || self.notes.iter().any(|n| n.vibrato.is_some())
    }
}

/// Where the cursor stands at each moment of the song: per played bar and main onset, the times it spans and the x
/// it glides between.
pub struct CursorMap {
    steps: Vec<Step>,
}

#[derive(Clone, Copy)]
struct Step {
    start_ms: f64,
    end_ms: f64,
    bar: usize,
    x0: f32,
    x1: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct Cursor {
    pub bar: usize,
    pub x: f32,
    /// The x of the beat sounding now, which the cursor glides away from.
    pub beat_x: f32,
}

impl CursorMap {
    pub fn new(layout: &Layout, timeline: &Timeline) -> CursorMap {
        let mut steps = Vec::new();
        for pb in &timeline.bars {
            let Some(bb) = layout.bars.get(pb.master) else { continue };
            let onsets: Vec<(f64, f32)> = bb.main_onsets().collect();
            for (i, &(tick, x)) in onsets.iter().enumerate() {
                let (next_tick, next_x) = onsets.get(i + 1).copied().unwrap_or((pb.end_tick - pb.start_tick, bb.x1 - BEAT_PAD_RIGHT * 0.5));
                steps.push(Step {
                    start_ms: timeline.tick_to_ms(pb.start_tick + tick),
                    end_ms: timeline.tick_to_ms(pb.start_tick + next_tick),
                    bar: pb.master,
                    x0: x,
                    x1: next_x,
                });
            }
        }
        CursorMap { steps }
    }

    pub fn at(&self, ms: f64) -> Option<Cursor> {
        let i = self.steps.partition_point(|s| s.start_ms <= ms);
        let s = self.steps.get(i.checked_sub(1)?)?;
        let k = if s.end_ms > s.start_ms { ((ms - s.start_ms) / (s.end_ms - s.start_ms)).clamp(0.0, 1.0) } else { 0.0 };
        Some(Cursor { bar: s.bar, x: s.x0 + (s.x1 - s.x0) * k as f32, beat_x: s.x0 })
    }

    // the time of the step at a bar and tick, in the pass closest to `near`.
    pub fn time_of(&self, bar: usize, tick: f64, timeline: &Timeline, near: f64) -> Option<f64> {
        timeline
            .bars
            .iter()
            .filter(|pb| pb.master == bar)
            .map(|pb| timeline.tick_to_ms(pb.start_tick + tick))
            .min_by(|a, b| (a - near).abs().total_cmp(&(b - near).abs()))
    }
}

/// When a beat sounds against the cursor: already played (on the cursor's system, before it), now, or later.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum When {
    Played,
    Now,
    Later,
}

/// Where a beat at `x` in bar `bar` stands against the cursor `cur`, given on the cursor's system only.
pub fn when(cur: Option<Cursor>, bar: usize, x: f32) -> When {
    let Some(c) = cur else { return When::Later };
    if bar == c.bar && (x - c.beat_x).abs() <= 0.5 {
        When::Now
    } else if bar < c.bar || bar == c.bar && x < c.beat_x {
        When::Played
    } else {
        When::Later
    }
}

/// A chord name drawn on the page, for the pointer to find (in the page's coordinates moved to its origin, unzoomed).
pub struct ChordSpot {
    pub rect: Rect,
    pub name: String,
}

pub struct Paint<'a> {
    pub score: &'a Score,
    pub track: &'a Track,
    pub layout: &'a Layout,
    pub cursor: Option<Cursor>,
}

// the system being drawn: where, whether the cursor is on it, and its card's colour (what the frets cut the lines
// with).
struct Sys<'a> {
    system: &'a System,
    cur: Option<Cursor>,
    fill: Color32,
}

impl Sys<'_> {
    fn lit(&self, bar: usize) -> bool {
        self.cur.is_some_and(|c| c.bar == bar)
    }
}

impl Paint<'_> {
    /// The current beat's column on the page (from the beat to the cursor, over the cursor's height): what the chord
    /// popover must not cover.
    pub fn cursor_rect(&self) -> Option<Rect> {
        let c = self.cursor?;
        let system = &self.layout.systems[self.layout.bars.get(c.bar)?.system];
        let (top, bottom) = self.layout.cursor_span(system);
        Some(Rect::from_min_max(pos2(c.beat_x.min(c.x) - 18.0, top), pos2(c.beat_x.max(c.x) + 18.0, bottom)))
    }

    /// Draws the systems that cross `visible` (page coordinates), with the page's origin at `origin`.
    pub fn draw(&self, pen: &Pen, origin: Vec2, visible: Rect) -> Vec<ChordSpot> {
        let mut spots = Vec::new();
        let at = |p: Pos2| p + origin;
        let l = self.layout;
        for (s, system) in l.systems.iter().enumerate() {
            if system.bottom < visible.top() || system.top > visible.bottom() {
                continue;
            }
            let cur = self.cursor.filter(|c| l.bars.get(c.bar).is_some_and(|b| b.system == s));
            let sys = Sys { system, cur, fill: if cur.is_some() { BG_1 } else { BG_0 } };
            let card = l.system_rect(system).translate(origin);
            if cur.is_some() {
                pen.rect_filled(card, RADIUS, BG_1);
                pen.rect_stroke(card, RADIUS, Stroke::new(1.0, LINE));
            }
            if let Some(c) = cur {
                let b = &l.bars[c.bar];
                let (top, bottom) = l.lit_span(system);
                pen.rect_filled(Rect::from_min_max(at(pos2(b.x0, top)), at(pos2(b.x1, bottom))), 6.0, ACCENT_TINT);
            }
            // the strings' names in the gutter, aligned to their lines.
            for (string, name) in l.names.iter().enumerate() {
                let y = l.string_y(system, string);
                pen.text(at(pos2(PAD_X + size::TAB_GUTTER_L / 2.0, y)), Align2::CENTER_CENTER, name, text::kbd(), TEXT_3);
            }
            let x_first = l.bars[system.bars.start].x0;
            let x_last = l.bars[system.bars.end - 1].x1;
            for string in 0..l.strings {
                let y = l.string_y(system, string);
                pen.line_segment([at(pos2(x_first, y)), at(pos2(x_last, y))], Stroke::new(1.0, LINE_STRONG));
            }
            if let Some(c) = cur {
                let (top, bottom) = l.cursor_span(system);
                // under the frets, so the beat sounding now stays readable as the cursor leaves it. The glow: the bar
                // repeated wider and fainter, no blur needed.
                for (w, a) in [(10.0, 0.16), (8.0, 0.24), (6.0, 0.36)] {
                    let r = Rect::from_min_max(pos2(c.x - w / 2.0, top), pos2(c.x + w / 2.0, bottom));
                    pen.rect_filled(r.translate(origin), w / 2.0, ACCENT_GLOW.gamma_multiply(a));
                }
                let w = size::TAB_CURSOR_W;
                let r = Rect::from_min_max(pos2(c.x - w / 2.0, top), pos2(c.x + w / 2.0, bottom));
                pen.rect_filled(r.translate(origin), w / 2.0, ACCENT);
            }
            for b in system.bars.clone() {
                self.draw_bar(pen, origin, &sys, b, &mut spots);
            }
        }
        spots
    }

    fn draw_bar(&self, pen: &Pen, origin: Vec2, sys: &Sys, b: usize, spots: &mut Vec<ChordSpot>) {
        let l = self.layout;
        let system = sys.system;
        let bb = &l.bars[b];
        let mb = &self.score.master_bars[b];
        let at = |p: Pos2| p + origin;
        let top = system.staff_top;
        let bottom = l.staff_bottom(system);
        let mid = (top + bottom) / 2.0;
        let line = |x: f32, w: f32| {
            pen.line_segment([at(pos2(x, top)), at(pos2(x, bottom + 1.0))], Stroke::new(w, LINE_BAR));
        };
        let dots = |x: f32| {
            for dy in [-l.gap * 0.5, l.gap * 0.5] {
                pen.circle_filled(at(pos2(x, mid + dy)), 2.5, LINE_BAR);
            }
        };

        // the bar's own lines: a start of repeat on the left, the end (plain, double, repeat, final) on the right.
        let mut x = bb.x0;
        if b == system.bars.start {
            line(bb.x0, 2.0);
        }
        if bb.repeat_start {
            line(bb.x0 + 2.0, 4.0);
            line(bb.x0 + 7.0, 2.0);
            dots(bb.x0 + 12.0);
            x += REPEAT_W;
        }
        let end = bb.x1;
        let last = b + 1 == l.bars.len();
        if mb.repeat_count > 0 {
            dots(end - 12.0);
            line(end - 7.0, 2.0);
            line(end - 2.0, 4.0);
            if mb.repeat_count > 2
                && let Some(y) = system.rows.marks
            {
                pen.text(at(pos2(end - 2.0, y)), Align2::RIGHT_CENTER, format!("x{}", mb.repeat_count), text::kbd(), TEXT_2);
            }
        } else if last {
            line(end - 7.0, 2.0);
            line(end - 2.0, 4.0);
        } else if mb.double_bar {
            line(end - 5.0, 2.0);
            line(end, 2.0);
        } else {
            line(end, 2.0);
        }

        // the header: the bar's number, the section it starts, and the chords over their beats.
        let header = system.top + HEADER_MID;
        let number = pen.text(at(pos2(bb.x0 + 6.0, header)), Align2::LEFT_CENTER, format!("{}", b + 1), text::kbd(), TEXT_3);
        let mut free_x = number.right() - origin.x + 8.0;
        if let Some(section) = &mb.section {
            let room = bb.x1 - free_x - 8.0;
            let section = pen.elide(&section.to_uppercase(), &text::overline(), room);
            let r = pen.text(at(pos2(free_x, header)), Align2::LEFT_CENTER, section, text::overline(), TEXT_2);
            free_x = r.right() - origin.x + 10.0;
        }

        if bb.time_sig {
            let cx = x + BEAT_PAD_LEFT * 0.5 + TIME_SIG_W * 0.5;
            let size = (l.gap * 1.5).min(30.0);
            pen.text(at(pos2(cx, mid - size * 0.42)), Align2::CENTER_CENTER, mb.num.to_string(), font::display(size), TEXT_2);
            pen.text(at(pos2(cx, mid + size * 0.42)), Align2::CENTER_CENTER, mb.den.to_string(), font::display(size), TEXT_2);
        }

        // the marks row: a tempo change, the endings.
        if let Some(y) = system.rows.marks {
            if let Some(bpm) = mb.tempo
                && b > 0
                && tempo_at(self.score, b - 1) != Some(bpm)
            {
                let add = |s: Shape| pen.add(s);
                let w = quarter_note(&add, at(pos2(bb.x0 + 6.0, y)), 14.0, TEXT_2);
                pen.text(at(pos2(bb.x0 + 6.0 + w + 4.0, y)), Align2::LEFT_CENTER, format!("= {}", bpm.round()), text::caption(), TEXT_2);
            }
            if mb.alternate_endings != 0 {
                let label: String = (0..32).filter(|i| mb.alternate_endings & (1 << i) != 0).map(|i| format!("{}.", i + 1)).collect();
                let s = Stroke::new(TECH, TEXT_2);
                pen.line_segment([at(pos2(bb.x0 + 2.0, y - 8.0)), at(pos2(bb.x1 - 4.0, y - 8.0))], s);
                pen.line_segment([at(pos2(bb.x0 + 2.0, y - 8.0)), at(pos2(bb.x0 + 2.0, y + 8.0))], s);
                pen.text(at(pos2(bb.x0 + 8.0, y + 1.0)), Align2::LEFT_CENTER, label, text::caption(), TEXT_1);
            }
        }

        let Some(bar) = self.track.bars.get(b) else { return };
        for (v, voice) in bar.voices.iter().enumerate() {
            for (i, beat) in voice.beats.iter().enumerate() {
                let Some(bx) = bb.beat_x(v, i) else { continue };
                if beat.empty {
                    continue;
                }
                if let Some(y) = system.rows.marks
                    && let Some(text) = &beat.text
                {
                    pen.text(at(pos2(bx - 4.0, y)), Align2::LEFT_CENTER, text, text::caption(), TEXT_3);
                }
                if let Some(name) = &beat.chord {
                    let x = (bx - 8.0).max(free_x);
                    let r = pen.text(at(pos2(x, system.top + HEADER_Y)), Align2::LEFT_TOP, name, font::display(21.0), TEXT_1);
                    // a dotted underline says the name opens its diagram.
                    let uy = r.bottom() - 1.0;
                    let mut dx = r.left() + 1.0;
                    while dx < r.right() {
                        pen.circle_filled(pos2(dx, uy), 0.9, TEXT_3);
                        dx += 4.0;
                    }
                    free_x = r.right() - origin.x + 8.0;
                    spots.push(ChordSpot { rect: r.expand2(vec2(4.0, 2.0)), name: name.clone() });
                }
                self.draw_beat(pen, origin, sys, bb, b, v, i, beat, bx);
            }
            if v == 0 || l.drums && v == 1 {
                self.draw_rhythm(pen, origin, system, bb, b, v, voice);
            }
        }
    }

    // a fret's cut through its line, in the card's colour (and the current bar's light over it).
    fn cut(&self, pen: &Pen, sys: &Sys, b: usize, rect: Rect) {
        pen.rect_filled(rect, 0.0, sys.fill);
        if sys.lit(b) {
            pen.rect_filled(rect, 0.0, ACCENT_TINT);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_beat(&self, pen: &Pen, origin: Vec2, sys: &Sys, bb: &BarBox, b: usize, v: usize, i: usize, beat: &Beat, x: f32) {
        let l = self.layout;
        let system = sys.system;
        let at = |p: Pos2| p + origin;
        let top = system.staff_top;
        let bottom = l.staff_bottom(system);
        let grace = beat.grace.is_some();
        let size = if grace { GRACE_SIZE } else { FRET_SIZE };
        let state = when(sys.cur, b, x);
        let tech = Stroke::new(TECH, TEXT_2);

        if beat.rest {
            if v == 0 {
                // a whole bar's rest sits in the middle of the bar.
                let x = if beat.duration == 1 { (bb.x0 + bb.x1) / 2.0 } else { x };
                draw_rest(pen, at(pos2(x, (top + bottom) / 2.0)), beat.duration, l.gap, sys.fill);
            }
            return;
        }
        let next_x = self.next_x(bb, v, i).unwrap_or(bb.x1 - BEAT_PAD_RIGHT);
        if l.drums {
            self.draw_drums(pen, origin, system, beat, x, state);
        }

        for note in &beat.notes {
            if note.articulation.is_some() {
                continue;
            }
            let y = l.string_y(system, note.string.min(l.strings - 1));
            let text = fret_text(note, i == 0);
            if text.is_empty() {
                continue;
            }
            let w = fret_width(&text, size);
            let font = font::mono_bold(size);
            let p = at(pos2(x, y));
            if state == When::Now {
                let h = if grace { PILL_H - 6.0 } else { PILL_H };
                pen.rect_filled(Rect::from_center_size(p, vec2(w + 2.0 * FRET_PAD, h)), 5.0, ACCENT);
                pen.text(p + vec2(0.0, FRET_NUDGE), Align2::CENTER_CENTER, &text, font, ON_ACCENT);
            } else {
                self.cut(pen, sys, b, Rect::from_center_size(p, vec2(w + 2.0 * FRET_PAD, size * 0.8)));
                let color = match state {
                    When::Played => TEXT_PLAYED,
                    _ if note.out_of_reach => WARN,
                    _ if note.tie || note.ghost => TEXT_2,
                    _ => TEXT_1,
                };
                pen.text(p + vec2(0.0, FRET_NUDGE), Align2::CENTER_CENTER, &text, font, color);
            }
            let right = x + w / 2.0 + FRET_PAD;
            let left = x - w / 2.0 - FRET_PAD;

            // a hammer-on or pull-off: an arc over both notes, h or p over it.
            if note.hammer
                && let Some((nx, nfret)) = self.next_on_string(b, v, i, note.string, bb)
            {
                let x2 = nx.unwrap_or(bb.x1);
                let arc_y = y - size * 0.62;
                arc(pen, at(pos2(x + 2.0, arc_y)), at(pos2(x2 - 2.0, arc_y)), -7.0, tech);
                let letter = if nfret.is_some_and(|f| f < note.fret) { "p" } else { "h" };
                let c = pos2((x + x2) / 2.0, arc_y - 13.0);
                self.cut(pen, sys, b, Rect::from_center_size(at(c), vec2(10.0, 12.0)));
                pen.text(at(c), Align2::CENTER_CENTER, letter, font::display(14.0), TEXT_2);
            }
            match note.slide {
                Some(Slide::Shift | Slide::Legato) => {
                    let (nx, nfret) = self.next_on_string(b, v, i, note.string, bb).unwrap_or((None, None));
                    let x2 = nx.map(|n| n - w / 2.0 - FRET_PAD - 1.0).unwrap_or(next_x - 6.0);
                    let up = nfret.is_none_or(|f| f >= note.fret);
                    let (y1, y2) = if up { (y + 5.0, y - 5.0) } else { (y - 5.0, y + 5.0) };
                    pen.line_segment([at(pos2(right + 1.0, y1)), at(pos2(x2, y2))], tech);
                }
                Some(Slide::OutDown) => pen.line_segment([at(pos2(right, y - 4.0)), at(pos2(right + 14.0, y + 6.0))], tech),
                Some(Slide::OutUp) => pen.line_segment([at(pos2(right, y + 4.0)), at(pos2(right + 14.0, y - 6.0))], tech),
                Some(Slide::InFromBelow) => pen.line_segment([at(pos2(left - 14.0, y + 6.0)), at(pos2(left, y - 4.0))], tech),
                Some(Slide::InFromAbove) => pen.line_segment([at(pos2(left - 14.0, y - 6.0)), at(pos2(left, y + 4.0))], tech),
                None => {}
            }
            if !note.bend.is_empty()
                && let Some(ey) = system.rows.effect
            {
                draw_bend(pen, origin, &note.bend, right, y - 6.0, ey, next_x);
            }
        }

        // what goes in the rows over the staff.
        if let Some(y) = system.rows.effect {
            let mut parts: Vec<&str> = vec![];
            if beat.notes.iter().any(|n| matches!(n.harmonic, Some(Harmonic::Artificial(_)))) {
                parts.push("A.H.");
            }
            if let Some(a) = beat.notes.iter().map(|n| n.accent).max().filter(|a| *a > 0) {
                parts.push(if a >= 2 { "^" } else { ">" });
            }
            if let Some(p) = beat.pick_stroke {
                parts.push(if p == Pick::Up { "↑" } else { "↓" });
            }
            if beat.tremolo {
                parts.push("≡");
            }
            if !parts.is_empty() {
                // in mono: Barlow has no arrows nor ≡.
                pen.text(at(pos2(x, y)), Align2::CENTER_CENTER, parts.join(" "), font::mono(14.0), TEXT_2);
            }
            if beat.vibrato_any() {
                let wide = beat.whammy_vibrato.or(beat.notes.iter().find_map(|n| n.vibrato)).unwrap_or(false);
                wave(pen, at(pos2(x - 4.0, y + 2.0)), (next_x - x - 4.0).max(14.0), if wide { 7.0 } else { 4.5 }, tech);
            }
            if !beat.whammy.is_empty() {
                let min = beat.whammy.iter().map(|p| p.semis).fold(0.0, f64::min);
                let max = beat.whammy.iter().map(|p| p.semis).fold(0.0, f64::max);
                let label = if min.abs() > max.abs() { format!("w/bar {}", trim(min / 2.0)) } else { format!("w/bar +{}", trim(max / 2.0)) };
                pen.text(at(pos2(x, y)), Align2::LEFT_CENTER, label, text::caption(), TEXT_2);
            }
        }
        if let Some(y) = system.rows.sustain {
            for (on, label) in [(beat.palm_mute, "P.M."), (beat.let_ring, "let ring")] {
                if !on {
                    continue;
                }
                let starts = i == 0 || !self.track.bars[b].voices[v].beats.get(i - 1).is_some_and(|p| sustained(p, label));
                let dash_from = if starts {
                    let font = if label == "P.M." { text::overline() } else { text::caption() };
                    let r = pen.text(at(pos2(x - 6.0, y)), Align2::LEFT_CENTER, label, font, TEXT_2);
                    r.right() - origin.x + 4.0
                } else {
                    x - 8.0
                };
                dashed(pen, at(pos2(dash_from, y)), at(pos2(next_x - 8.0, y)), tech);
            }
        }
        if let Some(brush) = beat.brush
            && beat.notes.len() > 1
        {
            let ys: Vec<f32> = beat.notes.iter().map(|n| l.string_y(system, n.string.min(l.strings - 1))).collect();
            let (y0, y1) = (ys.iter().copied().fold(f32::MAX, f32::min) - 4.0, ys.iter().copied().fold(f32::MIN, f32::max) + 4.0);
            let bx = x - size * 0.9 - 6.0;
            if matches!(brush, Brush::ArpeggioUp | Brush::ArpeggioDown) {
                wave_vertical(pen, at(pos2(bx, y0)), y1 - y0, tech);
            } else {
                pen.line_segment([at(pos2(bx, y0)), at(pos2(bx, y1))], tech);
            }
            // songsterr's strings run high to low down the staff: up the neck is a stroke drawn upwards.
            let up = matches!(brush, Brush::BrushUp | Brush::ArpeggioUp);
            let (tip, dir) = if up { (pos2(bx, y0), -1.0) } else { (pos2(bx, y1), 1.0) };
            pen.line_segment([at(tip), at(tip + vec2(-4.0, -5.0 * dir))], tech);
            pen.line_segment([at(tip), at(tip + vec2(4.0, -5.0 * dir))], tech);
        }
    }

    // stems under the staff, beamed by beat, with dots and tuplet numbers.
    #[allow(clippy::too_many_arguments)]
    fn draw_rhythm(&self, pen: &Pen, origin: Vec2, system: &System, bb: &BarBox, b: usize, v: usize, voice: &crate::score::Voice) {
        let l = self.layout;
        let at = |p: Pos2| p + origin;
        let mb = &self.score.master_bars[b];
        // tab: stems hang under the staff. Drums: the hands' voice has its stems up from the lowest head to beams over
        // the staff, the feet's voice down from the highest head.
        let (sx, dir, y1) = if !l.drums {
            (0.0, 1.0, l.staff_bottom(system) + STEM_GAP + STEM_LEN)
        } else if v == 0 {
            (DRUM_GAP * 0.55, -1.0, system.staff_top - DRUM_ABOVE + 2.0)
        } else {
            (-DRUM_GAP * 0.55, 1.0, l.staff_bottom(system) + DRUM_BELOW)
        };
        let stem_from = |beat: &Beat| -> f32 {
            if !l.drums {
                return l.staff_bottom(system) + STEM_GAP;
            }
            let ys = beat.notes.iter().filter_map(drum_place).map(|(step, _)| l.step_y(system, step));
            if dir < 0.0 { ys.fold(f32::MIN, f32::max) } else { ys.fold(f32::MAX, f32::min) }
        };
        let stroke = Stroke::new(STEM_W, LINE_BAR);
        // a beam's band at a level: it ends with the stems and stacks towards the notes.
        let beam = |xa: f32, xb: f32, level: usize| {
            let edge = y1 - dir * level as f32 * BEAM_STEP;
            let other = edge - dir * BEAM_H;
            let r = Rect::from_min_max(pos2(xa - STEM_W / 2.0, edge.min(other)), pos2(xb + STEM_W / 2.0, edge.max(other)));
            pen.rect_filled(r.translate(origin), 0.0, LINE_BAR);
        };
        let group_ticks = group_ticks(mb);

        // beats that take part: not grace notes, not empty; with their x, tick and duration.
        let mut items: Vec<(f32, f64, &Beat)> = Vec::new();
        let mut tick = 0.0;
        for (i, beat) in voice.beats.iter().enumerate() {
            if beat.grace.is_some() || beat.empty {
                continue;
            }
            if let Some(x) = bb.beat_x(v, i) {
                items.push((x + sx, tick, beat));
            }
            tick += beat.ticks();
        }

        let mut i = 0;
        while i < items.len() {
            let (x, t, beat) = items[i];
            if beat.rest || l.drums && !beat.notes.iter().any(|n| n.articulation.is_some()) {
                i += 1;
                continue;
            }
            // a run of beamable beats within one beat group.
            let group = (t / group_ticks).floor();
            let mut j = i;
            if beat.duration >= 8 {
                while j + 1 < items.len()
                    && !items[j + 1].2.rest
                    && !items[j + 1].2.notes.is_empty()
                    && items[j + 1].2.duration >= 8
                    && (items[j + 1].1 / group_ticks).floor() == group
                {
                    j += 1;
                }
            }
            if j == i {
                let y0 = stem_from(beat);
                match beat.duration {
                    1 => {}
                    2 if !l.drums => {
                        pen.line_segment([at(pos2(x, y0)), at(pos2(x, y0 + STEM_LEN * 0.5))], stroke);
                    }
                    d => {
                        pen.line_segment([at(pos2(x, y0)), at(pos2(x, y1))], stroke);
                        for f in 0..flags(d) {
                            let fy = y1 - dir * f as f32 * BEAM_STEP;
                            pen.line_segment([at(pos2(x, fy)), at(pos2(x + 8.0, fy - dir * 8.0))], stroke);
                        }
                    }
                }
                if !l.drums {
                    rhythm_dots(pen, at(pos2(x, y1)), beat.dots);
                }
            } else {
                let run = &items[i..=j];
                for &(bx, _, bt) in run {
                    pen.line_segment([at(pos2(bx, stem_from(bt))), at(pos2(bx, y1))], stroke);
                    if !l.drums {
                        rhythm_dots(pen, at(pos2(bx, y1)), bt.dots);
                    }
                }
                let max_flags = run.iter().map(|r| flags(r.2.duration)).max().unwrap_or(1);
                for level in 0..max_flags {
                    let mut k = 0;
                    while k < run.len() {
                        if flags(run[k].2.duration) <= level {
                            k += 1;
                            continue;
                        }
                        let mut e = k;
                        while e + 1 < run.len() && flags(run[e + 1].2.duration) > level {
                            e += 1;
                        }
                        let (xa, xb) = if e > k {
                            (run[k].0, run[e].0)
                        } else if k + 1 < run.len() {
                            (run[k].0, run[k].0 + 8.0)
                        } else {
                            (run[k].0 - 8.0, run[k].0)
                        };
                        beam(xa, xb, level);
                        k = e + 1;
                    }
                }
            }
            if let Some((n, _)) = beat.tuplet {
                // the number goes past the stems' ends of each run of the tuplet.
                let first = i == 0 || items[i - 1].2.tuplet != beat.tuplet || (items[i - 1].1 / group_ticks).floor() != group;
                if first {
                    let mut k = j;
                    while k + 1 < items.len() && items[k + 1].2.tuplet == beat.tuplet && (items[k + 1].1 / group_ticks).floor() == group {
                        k += 1;
                    }
                    let cx = (items[i].0 + items[k].0) / 2.0;
                    pen.text(at(pos2(cx, y1 + dir * 10.0)), Align2::CENTER_CENTER, n.to_string(), text::kbd(), TEXT_3);
                }
            }
            i = j + 1;
        }
    }

    // a drum beat's heads, with ledger lines over and under the staff, ghost notes in parentheses and the beat's dots.
    #[allow(clippy::too_many_arguments)]
    fn draw_drums(&self, pen: &Pen, origin: Vec2, system: &System, beat: &Beat, x: f32, state: When) {
        let l = self.layout;
        let at = |p: Pos2| p + origin;
        let hw = DRUM_GAP * 0.62;
        let mut heads: Vec<(i32, Head, bool)> =
            beat.notes.iter().filter_map(|n| drum_place(n).map(|(step, head)| (step, head, n.ghost))).collect();
        heads.sort_by_key(|h| std::cmp::Reverse(h.0));
        heads.dedup_by_key(|h| (h.0, h.1));
        let (Some(high), Some(low)) = (heads.iter().map(|h| h.0).min(), heads.iter().map(|h| h.0).max()) else { return };
        let ledger = Stroke::new(1.0, LINE_STRONG);
        for step in (high..=-2).filter(|s| s % 2 == 0).chain((10..=low).filter(|s| s % 2 == 0)) {
            let y = l.step_y(system, step);
            pen.line_segment([at(pos2(x - hw - 4.0, y)), at(pos2(x + hw + 4.0, y))], ledger);
        }
        let hollow = beat.duration <= 2;
        let base = match state {
            When::Now => ACCENT,
            When::Played => TEXT_PLAYED,
            When::Later => TEXT_1,
        };
        // heads a step apart sit side by side, the upper one right of the stem, as engravers set seconds.
        let mut last: Option<(i32, bool)> = None;
        for &(step, head, ghost) in &heads {
            let shifted = last.is_some_and(|(s, moved)| s - step == 1 && !moved);
            last = Some((step, shifted));
            let c = at(pos2(if shifted { x + 2.0 * hw } else { x }, l.step_y(system, step)));
            let color = if ghost && state == When::Later { TEXT_2 } else { base };
            draw_head(pen, c, head, hollow, color);
            if ghost {
                pen.text(c - vec2(hw + 4.0, 0.0), Align2::CENTER_CENTER, "(", text::kbd(), color);
                pen.text(c + vec2(hw + 4.0, 0.0), Align2::CENTER_CENTER, ")", text::kbd(), color);
            }
        }
        for d in 0..beat.dots {
            let y = l.step_y(system, low) - if low % 2 == 0 { DRUM_GAP / 2.0 } else { 0.0 };
            pen.circle_filled(at(pos2(x + hw + 5.0 + d as f32 * 5.0, y)), 2.0, base);
        }
    }

    // the x of the beat after this one in the voice, in the same bar.
    fn next_x(&self, bb: &BarBox, v: usize, i: usize) -> Option<f32> {
        let keys = bb.keys.get(v)?;
        let me = *keys.get(i)?;
        keys.iter().skip(i + 1).find(|k| **k != me && k.1 == 0).and_then(|k| bb.onsets.get(k)).copied()
    }

    // the next note on a string in the voice: its x when it is in the same bar, and its fret.
    fn next_on_string(&self, b: usize, v: usize, i: usize, string: usize, bb: &BarBox) -> Option<(Option<f32>, Option<i32>)> {
        let voice = self.track.bars.get(b)?.voices.get(v)?;
        for (k, beat) in voice.beats.iter().enumerate().skip(i + 1) {
            if let Some(n) = beat.notes.iter().find(|n| n.string == string) {
                return Some((bb.beat_x(v, k), Some(n.fret)));
            }
            if !beat.notes.is_empty() || beat.rest {
                return Some((bb.beat_x(v, k), None));
            }
        }
        let next = self.track.bars.get(b + 1)?.voices.get(v)?;
        let fret = next.beats.first().and_then(|bt| bt.notes.iter().find(|n| n.string == string)).map(|n| n.fret);
        Some((None, fret))
    }
}

fn sustained(beat: &Beat, label: &str) -> bool {
    if label == "P.M." { beat.palm_mute } else { beat.let_ring }
}

fn group_ticks(mb: &MasterBar) -> f64 {
    let unit = QUARTER_TICKS * 4.0 / mb.den.max(1) as f64;
    if mb.den >= 8 && mb.num.is_multiple_of(3) { unit * 3.0 } else if mb.den >= 8 { unit * 2.0 } else { unit }
}

fn flags(duration: u32) -> usize {
    match duration {
        8 => 1,
        16 => 2,
        32 => 3,
        64 => 4,
        128 => 5,
        _ => 0,
    }
}

fn rhythm_dots(pen: &Pen, stem_end: Pos2, dots: u32) {
    for d in 0..dots {
        pen.circle_filled(stem_end + vec2(6.0 + d as f32 * 5.0, -BEAM_H), 2.0, LINE_BAR);
    }
}

// rests as small shapes in the middle of the staff, as the rhythm under it would read them, on a cut of the card's
// colour so the lines do not run through them.
fn draw_rest(pen: &Pen, center: Pos2, duration: u32, gap: f32, fill: Color32) {
    let c = TEXT_3;
    let s = Stroke::new(TECH, c);
    match duration {
        1 => {
            pen.rect_filled(Rect::from_min_size(center + vec2(-7.0, -gap * 0.5), vec2(14.0, 6.0)), 0.0, c);
        }
        2 => {
            pen.rect_filled(Rect::from_min_size(center + vec2(-7.0, -6.0), vec2(14.0, 6.0)), 0.0, c);
        }
        4 => {
            pen.rect_filled(Rect::from_center_size(center, vec2(12.0, 26.0)), 2.0, fill);
            let pts = [(-2.0, -12.0), (4.0, -5.5), (-2.5, 1.0), (4.0, 7.5), (-1.5, 6.0), (1.5, 12.0)];
            let line: Vec<Pos2> = pts.iter().map(|(x, y)| center + vec2(*x, *y)).collect();
            pen.add(Shape::line(line, s));
        }
        d => {
            // thin and on the lines, so it does not read as a fret.
            let n = flags(d).max(1);
            let top = center + vec2(3.0, -6.0 - 2.0 * (n - 1) as f32);
            pen.line_segment([top, center + vec2(-1.0, 8.0)], Stroke::new(1.5, c));
            for k in 0..n {
                let p = top + vec2(-0.8 * k as f32, 4.5 * k as f32);
                pen.circle_filled(p + vec2(-4.5, 0.0), 2.0, c);
                pen.line_segment([p + vec2(-4.5, 0.0), p], Stroke::new(1.2, c));
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Head {
    Normal,
    Cross,
    // open hi-hat: a cross in a circle.
    CircleCross,
    Diamond,
    Triangle,
}

// where a drum note sits on the percussion staff (half gaps down from the top line) and its head. Songsterr gives
// the place; without it, the usual one for the drum: cymbals over the staff, toms and snare on the upper lines and
// spaces, the bass drum low.
fn drum_place(note: &Note) -> Option<(i32, Head)> {
    let articulation = note.articulation?;
    let (step, head) = match articulation {
        // GP's half-open hi-hat is the hi-hat most parts are written on: a plain cross.
        92 => (-1, Head::Cross),
        a => drum_default(crate::score::drum_key(a).unwrap_or(38)),
    };
    Some((note.staff_step.unwrap_or(step), head))
}

fn drum_default(key: u8) -> (i32, Head) {
    match key {
        35 | 36 => (7, Head::Normal),
        37 => (3, Head::Cross),
        38 | 40 => (3, Head::Normal),
        39 => (3, Head::Cross),
        41 => (6, Head::Normal),
        43 => (5, Head::Normal),
        45 | 47 => (2, Head::Normal),
        48 | 50 => (1, Head::Normal),
        42 => (-1, Head::Cross),
        44 => (9, Head::Cross),
        46 => (-1, Head::CircleCross),
        49 | 55 | 57 => (-2, Head::Cross),
        51 | 59 => (0, Head::Cross),
        52 => (-3, Head::Cross),
        53 => (0, Head::Diamond),
        54 => (1, Head::Cross),
        56 => (1, Head::Triangle),
        _ => (4, Head::Normal),
    }
}

fn draw_head(pen: &Pen, c: Pos2, head: Head, hollow: bool, color: Color32) {
    let (rx, ry) = (DRUM_GAP * 0.62, DRUM_GAP * 0.45);
    let s = Stroke::new(TECH, color);
    match head {
        Head::Normal => {
            let mut e = if hollow { EllipseShape::stroke(c, vec2(rx, ry), s) } else { EllipseShape::filled(c, vec2(rx, ry), color) };
            e.angle = -0.35;
            pen.add(e);
        }
        Head::Cross | Head::CircleCross => {
            let d = ry;
            pen.line_segment([c + vec2(-d, -d), c + vec2(d, d)], s);
            pen.line_segment([c + vec2(-d, d), c + vec2(d, -d)], s);
            if head == Head::CircleCross {
                pen.circle_stroke(c, rx, Stroke::new(1.5, color));
            }
        }
        Head::Diamond => {
            let pts = vec![c + vec2(0.0, -ry - 1.0), c + vec2(rx, 0.0), c + vec2(0.0, ry + 1.0), c + vec2(-rx, 0.0)];
            pen.add(if hollow { Shape::closed_line(pts, s) } else { Shape::convex_polygon(pts, color, Stroke::NONE) });
        }
        Head::Triangle => {
            let pts = vec![c + vec2(0.0, -ry - 1.0), c + vec2(rx, ry), c + vec2(-rx, ry)];
            pen.add(if hollow { Shape::closed_line(pts, s) } else { Shape::convex_polygon(pts, color, Stroke::NONE) });
        }
    }
}

fn arc(pen: &Pen, a: Pos2, b: Pos2, lift: f32, stroke: Stroke) {
    let mid = pos2((a.x + b.x) / 2.0, (a.y + b.y) / 2.0 + lift);
    let pts: Vec<Pos2> = (0..=12)
        .map(|i| {
            let t = i as f32 / 12.0;
            let u = 1.0 - t;
            pos2(u * u * a.x + 2.0 * u * t * mid.x + t * t * b.x, u * u * a.y + 2.0 * u * t * mid.y + t * t * b.y)
        })
        .collect();
    pen.add(Shape::line(pts, stroke));
}

// a vibrato's wave: a smooth line `width` long swinging `height` from crest to trough.
fn wave(pen: &Pen, start: Pos2, width: f32, height: f32, stroke: Stroke) {
    let n = (width / 1.5).max(4.0) as usize;
    let pts: Vec<Pos2> = (0..=n)
        .map(|i| {
            let x = i as f32 * width / n as f32;
            start + vec2(x, -(x / 8.0 * std::f32::consts::TAU).sin() * height / 2.0)
        })
        .collect();
    pen.add(Shape::line(pts, stroke));
}

fn wave_vertical(pen: &Pen, start: Pos2, height: f32, stroke: Stroke) {
    let step = 4.0;
    let n = (height / step).max(2.0) as usize;
    let pts: Vec<Pos2> = (0..=n).map(|i| start + vec2(if i % 2 == 0 { -2.0 } else { 2.0 }, i as f32 * step)).collect();
    pen.add(Shape::line(pts, stroke));
}

fn dashed(pen: &Pen, a: Pos2, b: Pos2, stroke: Stroke) {
    if b.x <= a.x {
        return;
    }
    pen.add(Shape::dashed_line(&[a, b], stroke, 5.0, 4.0));
}

// a bend as tab draws it: a curve from the note up to the row over the staff, the amount over its arrow, and a line
// back down when it releases.
fn draw_bend(pen: &Pen, origin: Vec2, points: &[crate::score::BendPoint], x: f32, y: f32, top: f32, next_x: f32) {
    let at = |p: Pos2| p + origin;
    let max = points.iter().map(|p| p.semis).fold(0.0, f64::max);
    let last = points.last().map(|p| p.semis).unwrap_or(0.0);
    let first = points.first().map(|p| p.semis).unwrap_or(0.0);
    let s = Stroke::new(TECH, TEXT_2);
    let peak_x = x + ((next_x - x) * 0.45).clamp(10.0, 28.0);
    let tip = pos2(peak_x, top + 2.0);
    if max <= 0.0 {
        return;
    }
    let from = if first > 0.0 { pos2(x + 2.0, top + 8.0) } else { pos2(x, y) };
    let ctrl = pos2(peak_x, from.y);
    let pts: Vec<Pos2> = (0..=12)
        .map(|i| {
            let t = i as f32 / 12.0;
            let u = 1.0 - t;
            at(pos2(u * u * from.x + 2.0 * u * t * ctrl.x + t * t * tip.x, u * u * from.y + 2.0 * u * t * ctrl.y + t * t * tip.y))
        })
        .collect();
    pen.add(Shape::line(pts, s));
    pen.add(Shape::convex_polygon(vec![at(tip), at(tip + vec2(-4.0, 6.0)), at(tip + vec2(4.0, 6.0))], TEXT_2, Stroke::NONE));
    pen.text(at(tip + vec2(6.0, -1.0)), Align2::LEFT_CENTER, bend_label(max), font::display(15.0), TEXT_2);
    if last < max - 0.01 {
        let end = pos2(peak_x + ((next_x - peak_x) * 0.5).clamp(8.0, 20.0), y);
        pen.line_segment([at(tip + vec2(1.0, 3.0)), at(end)], s);
        pen.add(Shape::convex_polygon(vec![at(end + vec2(0.0, 4.0)), at(end + vec2(-4.0, -2.0)), at(end + vec2(4.0, -2.0))], TEXT_2, Stroke::NONE));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_the_strings() {
        assert_eq!(string_names(&[64, 59, 55, 50, 45, 40]), ["e", "B", "G", "D", "A", "E"]);
        assert_eq!(string_names(&[64, 59, 55, 50, 45, 38]), ["E", "B", "G", "D", "A", "D"]);
        assert_eq!(string_names(&[43, 38, 33, 28]), ["G", "D", "A", "E"]);
    }

    #[test]
    fn tuning_for_the_info_line() {
        assert_eq!(tuning_text(&[64, 59, 55, 50, 45, 40]), "Afinação padrão");
        assert_eq!(tuning_text(&[64, 59, 55, 50, 45, 40, 35]), "Afinação padrão");
        assert_eq!(tuning_text(&[43, 38, 33, 28]), "Afinação padrão");
        assert_eq!(tuning_text(&[64, 59, 55, 50, 45, 38]), "D A D G B E");
        assert_eq!(tuning_text(&[63, 58, 54, 49, 44, 39]), "D# G# C# F# A# D#");
    }

    #[test]
    fn bend_amounts() {
        assert_eq!(bend_label(0.5), "¼");
        assert_eq!(bend_label(1.0), "½");
        assert_eq!(bend_label(2.0), "1");
        assert_eq!(bend_label(3.0), "1½");
        assert_eq!(bend_label(4.0), "2");
    }

    #[test]
    fn beats_against_the_cursor() {
        let c = Some(Cursor { bar: 3, x: 130.0, beat_x: 120.0 });
        assert_eq!(when(c, 3, 120.0), When::Now);
        assert_eq!(when(c, 3, 100.0), When::Played);
        assert_eq!(when(c, 2, 400.0), When::Played);
        assert_eq!(when(c, 3, 140.0), When::Later);
        assert_eq!(when(c, 4, 10.0), When::Later);
        assert_eq!(when(None, 0, 0.0), When::Later);
    }

    fn score(bars: usize, beats: usize) -> (Score, Track) {
        let beat = Beat { duration: 8, notes: vec![Note { string: 0, fret: 3, ..Default::default() }], ..Default::default() };
        let bar = crate::score::Bar { voices: vec![crate::score::Voice { beats: vec![beat; beats] }] };
        let track = Track {
            name: "g".into(),
            program: 0,
            channel: 0,
            volume: 1.0,
            balance: 0.0,
            is_drums: false,
            is_vocal: false,
            tuning: vec![64, 59, 55, 50, 45, 40],
            capo: 0,
            bars: vec![bar; bars],
        };
        let mb = MasterBar { num: 4, den: 4, ..Default::default() };
        let score = Score { title: String::new(), artist: String::new(), master_bars: vec![mb; bars], tracks: vec![] };
        (score, track)
    }

    #[test]
    fn a_plain_six_string_system_has_the_handoff_geometry() {
        let (score, track) = score(12, 8);
        let l = Layout::new(&score, &track, 1200.0);
        let s = &l.systems[0];
        assert_eq!(s.staff_top - s.top, size::TAB_FIRST_LINE_Y);
        assert_eq!(s.bottom - s.top, size::TAB_SYSTEM_H);
        assert_eq!(l.lit_span(s), (s.top + 36.0, s.top + 162.0));
        assert_eq!(l.cursor_span(s), (s.top + 30.0, s.top + 170.0));
        assert_eq!(l.staff_bottom(s) + STEM_GAP - s.top, size::TAB_STEM_Y);
        assert_eq!(l.systems[1].top - s.bottom, GAP);
        // the bars start after the gutter and fill the card but its inner padding.
        assert_eq!(l.bars[0].x0, PAD_X + size::TAB_GUTTER_L);
        assert_eq!(l.bars[s.bars.end - 1].x1, 1200.0 - PAD_X - INNER_RIGHT);
    }

    #[test]
    fn narrower_pages_take_more_systems() {
        let (score, track) = score(24, 8);
        let wide = Layout::new(&score, &track, 1600.0);
        let narrow = Layout::new(&score, &track, 900.0);
        assert!(narrow.systems.len() > wide.systems.len());
        assert!(narrow.height > wide.height);
    }
}

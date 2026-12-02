//! The tab as a page, drawn by the app: bars laid out in systems across the width, the strings with the frets on
//! them, the rhythm under the staff and the marks above it (sections, chords, tempo, endings, palm mute, bends,
//! vibrato), a beat cursor that glides between beats while the song plays, and the current bar lit. It takes the
//! place of alphaTab's tab renderer, without its TAB clef, as the earlier .NET version had it. Drum tracks get a five-line
//! percussion staff instead, each drum on its line or space with its head, stems up and beams over the staff.
//!
//! The page has a zoom of its own, apart from the window's: it is laid out at the width divided by the zoom and
//! drawn through a [`Pen`] that scales every shape and font size, so a zoomed tab stays sharp.

use std::collections::BTreeMap;

use eframe::egui::epaint::EllipseShape;
use eframe::egui::emath::TSTransform;
use eframe::egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, Vec2, pos2, vec2};

use super::theme::{self, BG, BRASS, COPPER, FAINT, INK, ROW, SUBTLE, alpha, bold, mono};
use crate::score::{Beat, Brush, Harmonic, MasterBar, Note, QUARTER_TICKS, Score, Slide, Stroke as Pick, Track};
use crate::timeline::Timeline;

const MARGIN_X: f32 = 28.0;
const TOP_PAD: f32 = 18.0;
const LINE_GAP: f32 = 11.5;
const ROW_H: f32 = 17.0;
const ABOVE_STAFF: f32 = 14.0;
const STEM_TOP: f32 = 7.0;
const STEM_LEN: f32 = 20.0;
const BELOW_STAFF: f32 = 40.0;
const SYSTEM_GAP: f32 = 18.0;
const FRET_FONT: f32 = 12.5;
const PAD_LEFT: f32 = 12.0;
const PAD_RIGHT: f32 = 10.0;
const TIME_SIG_W: f32 = 22.0;
const REPEAT_W: f32 = 9.0;
const DRUM_GAP: f32 = 9.0;
// room over a drum staff for the cymbals' ledger lines and the beams.
const DRUM_ABOVE: f32 = 3.6 * DRUM_GAP;

const BAR_LINE: Color32 = Color32::from_rgb(0x7D, 0x6C, 0x59);
fn secondary() -> Color32 {
    alpha(INK, 0.55)
}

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

#[derive(Default, Clone, Copy)]
struct Rows {
    text: Option<f32>,
    chord: Option<f32>,
    tempo: Option<f32>,
    ending: Option<f32>,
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
    pub systems: Vec<System>,
    pub bars: Vec<BarBox>,
    strings: usize,
    gap: f32,
    drums: bool,
}

// the room a beat takes after it, growing with its length but less than in proportion, as engravers space notes.
fn spring(ticks: f64) -> f32 {
    14.0 + 22.0 * ((ticks / QUARTER_TICKS) as f32).powf(0.62)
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

    // laid out at the zoomed size rather than scaled, so the glyphs are drawn for it.
    pub fn text(&self, pos: Pos2, anchor: Align2, text: impl ToString, font: FontId, color: Color32) -> Rect {
        let font = FontId::new(font.size * self.zoom.scaling, font.family);
        let r = self.painter.text(self.zoom * pos, anchor, text, font, color);
        self.zoom.inverse() * r
    }

    pub fn text_width(&self, text: &str, font: &FontId) -> f32 {
        theme::text_width_painter(self.painter, text, font)
    }
}

fn char_w() -> f32 {
    FRET_FONT * 0.6
}

impl Layout {
    pub fn new(score: &Score, track: &Track, width: f32) -> Layout {
        let drums = track.is_drums;
        let strings = if drums { 5 } else { track.strings().max(1) };
        let gap = if drums { DRUM_GAP } else { LINE_GAP };
        let staff_h = (strings - 1) as f32 * gap;
        let content_w = (width - 2.0 * MARGIN_X).max(200.0);

        // each bar's onsets and natural width.
        let mut naturals: Vec<(BTreeMap<Key, f32>, Vec<Vec<Key>>, f32, bool, bool)> = Vec::new();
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
                        let need = voice.beats[gb].notes.iter().map(|n| fret_text(n, gb == 0).len().max(1)).max().unwrap_or(1) as f32 * char_w() * 0.8 + 6.0;
                        let w = widths.entry(key).or_insert(0.0f32);
                        *w = w.max(need.max(11.0));
                    }
                    graces.clear();
                    vkeys[b] = (t, 0);
                    if beat.empty {
                        continue;
                    }
                    let need = beat.notes.iter().map(|n| fret_text(n, b == 0).len().max(1)).max().unwrap_or(1) as f32 * char_w() + 9.0;
                    let w = widths.entry((t, 0)).or_insert(f32::MAX);
                    *w = w.min(spring(beat.ticks())).max(need);
                    tick += beat.ticks();
                }
                let t = tick.round() as i64;
                let n = graces.len() as i32;
                for (g, &gb) in graces.iter().enumerate() {
                    vkeys[gb] = (t, g as i32 - n);
                    widths.insert((t, g as i32 - n), 12.0);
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
            let mut natural = PAD_LEFT + PAD_RIGHT + widths.values().sum::<f32>();
            if time_sig {
                natural += TIME_SIG_W;
            }
            if mb.repeat_start {
                natural += REPEAT_W;
            }
            naturals.push((widths, keys, natural.max(48.0), time_sig, mb.repeat_start));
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
        let mut y = TOP_PAD;
        let last_line = lines.len().saturating_sub(1);
        for (s, range) in lines.into_iter().enumerate() {
            let total: f32 = naturals[range.clone()].iter().map(|n| n.2).sum();
            let springs: f32 = naturals[range.clone()].iter().map(|n| n.0.values().sum::<f32>()).sum();
            let fill = total / content_w;
            let extra = if s == last_line && fill < 0.75 { 0.0 } else { (content_w - total).max(0.0) };
            let k = if springs > 0.0 { 1.0 + extra / springs } else { 1.0 };
            let mut x = MARGIN_X;
            for i in range.clone() {
                let (widths, keys, _, time_sig, repeat_start) = &naturals[i];
                let x0 = x;
                x += PAD_LEFT;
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
                x += PAD_RIGHT;
                bars.push(BarBox { system: s, x0, x1: x, time_sig: *time_sig, repeat_start: *repeat_start, onsets, keys: keys.clone() });
            }
            if extra > 0.0
                && let Some(last) = bars.last_mut()
            {
                last.x1 = MARGIN_X + content_w;
            }

            // the rows above the staff this system needs.
            let mut rows = Rows::default();
            let mut has = [false; 6];
            let mut prev_tempo = None;
            for i in range.clone() {
                let mb = &score.master_bars[i];
                if i > 0 {
                    prev_tempo = score.master_bars[..i].iter().rev().find_map(|m| m.tempo);
                }
                has[0] |= mb.section.is_some();
                has[2] |= mb.tempo.is_some() && (i == 0 || mb.tempo != prev_tempo);
                has[3] |= mb.alternate_endings != 0 || mb.repeat_count > 2;
                for voice in track.bars.get(i).map(|b| b.voices.as_slice()).unwrap_or(&[]) {
                    for beat in &voice.beats {
                        has[0] |= beat.text.is_some();
                        has[1] |= beat.chord.is_some();
                        has[4] |= beat.palm_mute || beat.let_ring;
                        has[5] |= beat.vibrato_any()
                            || beat.notes.iter().any(|n| !n.bend.is_empty() || n.harmonic.is_some() || n.accent > 0)
                            || beat.tremolo
                            || !beat.whammy.is_empty()
                            || beat.pick_stroke.is_some();
                    }
                }
            }
            let mut row_y = y;
            let mut take = |on: bool| -> Option<f32> {
                if !on {
                    return None;
                }
                let at = row_y + ROW_H / 2.0;
                row_y += ROW_H;
                Some(at)
            };
            rows.text = take(has[0]);
            rows.chord = take(has[1]);
            rows.tempo = take(has[2]);
            rows.ending = take(has[3]);
            rows.sustain = take(has[4]);
            rows.effect = take(has[5]);
            let staff_top = row_y + ABOVE_STAFF + if drums { DRUM_ABOVE } else { 0.0 };
            let bottom = staff_top + staff_h + BELOW_STAFF;
            systems.push(System { top: y, staff_top, bottom, bars: range, rows });
            y = bottom + SYSTEM_GAP;
        }
        Layout { height: y + 40.0, systems, bars, strings, gap, drums }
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

    // the bar and the tick within it under a point of the page.
    pub fn hit(&self, p: Pos2) -> Option<(usize, f64)> {
        let s = self.systems.iter().position(|s| p.y >= s.top - SYSTEM_GAP / 2.0 && p.y <= s.bottom + SYSTEM_GAP / 2.0)?;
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

#[derive(Clone, Copy)]
pub struct Cursor {
    pub bar: usize,
    pub x: f32,
}

impl CursorMap {
    pub fn new(layout: &Layout, timeline: &Timeline) -> CursorMap {
        let mut steps = Vec::new();
        for pb in &timeline.bars {
            let Some(bb) = layout.bars.get(pb.master) else { continue };
            let onsets: Vec<(f64, f32)> = bb.main_onsets().collect();
            for (i, &(tick, x)) in onsets.iter().enumerate() {
                let (next_tick, next_x) = onsets.get(i + 1).copied().unwrap_or((pb.end_tick - pb.start_tick, bb.x1 - PAD_RIGHT * 0.5));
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
        Some(Cursor { bar: s.bar, x: s.x0 + (s.x1 - s.x0) * k as f32 })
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

/// A chord name drawn on the page, for the pointer to find.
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

impl Paint<'_> {
    /// Draws the systems that cross `visible` (page coordinates), with the page's origin at `origin`.
    pub fn draw(&self, painter: &Pen, origin: Vec2, visible: Rect) -> Vec<ChordSpot> {
        let mut spots = Vec::new();
        let at = |p: Pos2| p + origin;
        let l = self.layout;
        for (s, system) in l.systems.iter().enumerate() {
            if system.bottom < visible.top() || system.top > visible.bottom() {
                continue;
            }
            let staff_bottom = l.staff_bottom(system);
            if let Some(c) = self.cursor
                && l.bars.get(c.bar).is_some_and(|b| b.system == s)
            {
                let b = &l.bars[c.bar];
                let lit = Rect::from_min_max(pos2(b.x0, system.staff_top - 9.0), pos2(b.x1, staff_bottom + 9.0));
                painter.rect_filled(lit.translate(origin), 0.0, alpha(ROW, 0.9));
            }
            let x_first = l.bars[system.bars.start].x0;
            let x_last = l.bars[system.bars.end - 1].x1;
            for string in 0..l.strings {
                let y = l.string_y(system, string);
                painter.line_segment([at(pos2(x_first, y)), at(pos2(x_last, y))], Stroke::new(1.0, FAINT));
            }
            for b in system.bars.clone() {
                self.draw_bar(painter, origin, s, b, &mut spots);
            }
            if let Some(c) = self.cursor
                && l.bars.get(c.bar).is_some_and(|b| b.system == s)
            {
                let r = Rect::from_min_max(pos2(c.x - 1.5, system.staff_top - 9.0), pos2(c.x + 1.5, staff_bottom + 9.0));
                painter.rect_filled(r.translate(origin), 1.0, alpha(BRASS, 0.8));
            }
        }
        spots
    }

    fn draw_bar(&self, painter: &Pen, origin: Vec2, s: usize, b: usize, spots: &mut Vec<ChordSpot>) {
        let l = self.layout;
        let system = &l.systems[s];
        let bb = &l.bars[b];
        let mb = &self.score.master_bars[b];
        let at = |p: Pos2| p + origin;
        let top = system.staff_top;
        let bottom = l.staff_bottom(system);
        let mid = (top + bottom) / 2.0;
        let line = |x: f32, w: f32| {
            painter.line_segment([at(pos2(x, top)), at(pos2(x, bottom))], Stroke::new(w, BAR_LINE));
        };
        let dots = |x: f32| {
            for dy in [-l.gap * 0.5, l.gap * 0.5] {
                painter.circle_filled(at(pos2(x, mid + dy)), 1.8, BAR_LINE);
            }
        };

        // the bar's own lines: a start of repeat on the left, the end (plain, double, repeat, final) on the right.
        let mut x = bb.x0;
        if s == 0 && b == 0 || b == l.systems[s].bars.start {
            line(bb.x0, 1.0);
        }
        if bb.repeat_start {
            line(bb.x0 + 1.5, 3.0);
            line(bb.x0 + 5.0, 1.0);
            dots(bb.x0 + 8.5);
            x += REPEAT_W;
        }
        let end = bb.x1;
        let last = b + 1 == l.bars.len();
        if mb.repeat_count > 0 {
            dots(end - 8.5);
            line(end - 5.0, 1.0);
            line(end - 1.5, 3.0);
            if mb.repeat_count > 2
                && let Some(y) = system.rows.ending
            {
                painter.text(at(pos2(end - 2.0, y)), Align2::RIGHT_CENTER, format!("x{}", mb.repeat_count), mono(11.0), SUBTLE);
            }
        } else if last {
            line(end - 4.0, 1.0);
            line(end - 1.5, 3.0);
        } else if mb.double_bar {
            line(end - 3.0, 1.0);
            line(end, 1.0);
        } else {
            line(end, 1.0);
        }
        // over a drum staff the cymbals and the beams take the room the number has over tab.
        let number_y = if l.drums { top - 3.0 * DRUM_GAP - 8.0 } else { top - 9.0 };
        painter.text(at(pos2(bb.x0 + 2.0, number_y)), Align2::LEFT_CENTER, format!("{}", b + 1), mono(9.5), BRASS);

        if bb.time_sig {
            let cx = x + PAD_LEFT * 0.5 + TIME_SIG_W * 0.5;
            let size = (l.gap * 1.45).min(18.0);
            painter.text(at(pos2(cx, mid - size * 0.48)), Align2::CENTER_CENTER, mb.num.to_string(), bold(size), INK);
            painter.text(at(pos2(cx, mid + size * 0.48)), Align2::CENTER_CENTER, mb.den.to_string(), bold(size), INK);
        }

        // above the staff: section, tempo, endings.
        if let Some(y) = system.rows.tempo
            && let Some(bpm) = mb.tempo
            && (b == 0 || self.score.master_bars[..b].iter().rev().find_map(|m| m.tempo) != Some(bpm))
        {
            painter.text(at(pos2(bb.x0 + 2.0, y)), Align2::LEFT_CENTER, format!("♩ = {}", bpm.round()), mono(11.5), SUBTLE);
        }
        if let Some(y) = system.rows.ending
            && mb.alternate_endings != 0
        {
            let label: String = (0..32).filter(|i| mb.alternate_endings & (1 << i) != 0).map(|i| format!("{}.", i + 1)).collect();
            let s = Stroke::new(1.0, SUBTLE);
            painter.line_segment([at(pos2(bb.x0 + 2.0, y - 6.0)), at(pos2(bb.x1 - 4.0, y - 6.0))], s);
            painter.line_segment([at(pos2(bb.x0 + 2.0, y - 6.0)), at(pos2(bb.x0 + 2.0, y + 6.0))], s);
            painter.text(at(pos2(bb.x0 + 6.0, y + 1.0)), Align2::LEFT_CENTER, label, mono(11.0), INK);
        }
        let mut text_used = false;
        if let Some(y) = system.rows.text
            && let Some(section) = &mb.section
        {
            painter.text(at(pos2(bb.x0 + 2.0, y)), Align2::LEFT_CENTER, section, bold(12.5), BRASS);
            text_used = true;
        }

        let Some(bar) = self.track.bars.get(b) else { return };
        for (v, voice) in bar.voices.iter().enumerate() {
            for (i, beat) in voice.beats.iter().enumerate() {
                let Some(bx) = bb.beat_x(v, i) else { continue };
                if beat.empty {
                    continue;
                }
                if let Some(y) = system.rows.text
                    && let Some(text) = &beat.text
                {
                    let x = if text_used && i == 0 && v == 0 {
                        let w = painter.text_width(mb.section.as_deref().unwrap_or(""), &bold(12.5));
                        bb.x0 + 2.0 + w + 8.0
                    } else {
                        bx - 3.0
                    };
                    painter.text(at(pos2(x, y)), Align2::LEFT_CENTER, text, mono(11.5), SUBTLE);
                }
                if let Some(y) = system.rows.chord
                    && let Some(name) = &beat.chord
                {
                    let r = painter.text(at(pos2(bx, y)), Align2::CENTER_CENTER, name, bold(12.0), INK);
                    spots.push(ChordSpot { rect: r.expand(3.0), name: name.clone() });
                }
                self.draw_beat(painter, origin, system, bb, b, v, i, beat, bx);
            }
            if v == 0 || l.drums && v == 1 {
                self.draw_rhythm(painter, origin, system, bb, b, v, voice);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_beat(&self, painter: &Pen, origin: Vec2, system: &System, bb: &BarBox, b: usize, v: usize, i: usize, beat: &Beat, x: f32) {
        let l = self.layout;
        let at = |p: Pos2| p + origin;
        let top = system.staff_top;
        let bottom = l.staff_bottom(system);
        let grace = beat.grace.is_some();
        let size = if grace { FRET_FONT * 0.78 } else { FRET_FONT };

        if beat.rest {
            if v == 0 {
                draw_rest(painter, at(pos2(x, (top + bottom) / 2.0)), beat.duration, l.gap);
            }
            return;
        }
        let next_x = self.next_x(bb, v, i).unwrap_or(bb.x1 - PAD_RIGHT);
        if l.drums {
            self.draw_drums(painter, origin, system, beat, x);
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
            let color = if note.out_of_reach {
                COPPER
            } else if note.tie || note.ghost {
                secondary()
            } else {
                INK
            };
            let w = text.chars().count() as f32 * size * 0.6;
            painter.rect_filled(Rect::from_center_size(at(pos2(x, y)), vec2(w + 3.0, size * 0.95)), 0.0, BG);
            painter.text(at(pos2(x, y)), Align2::CENTER_CENTER, &text, mono(size), color);
            let right = x + w / 2.0 + 2.0;
            let left = x - w / 2.0 - 2.0;

            // a hammer-on or pull-off: an arc over to the next note on the string, H or P over it.
            if note.hammer
                && let Some((nx, nfret)) = self.next_on_string(b, v, i, note.string, bb)
            {
                let x2 = nx.unwrap_or(bb.x1);
                let arc_y = y - size * 0.55;
                arc(painter, at(pos2(x + 2.0, arc_y)), at(pos2(x2 - 2.0, arc_y)), -6.0, Stroke::new(1.0, SUBTLE));
                let letter = if nfret.is_some_and(|f| f < note.fret) { "P" } else { "H" };
                painter.text(at(pos2((x + x2) / 2.0, arc_y - 9.0)), Align2::CENTER_CENTER, letter, mono(9.0), SUBTLE);
            }
            match note.slide {
                Some(Slide::Shift | Slide::Legato) => {
                    let (nx, nfret) = self.next_on_string(b, v, i, note.string, bb).unwrap_or((None, None));
                    let x2 = nx.map(|n| n - w / 2.0 - 3.0).unwrap_or(next_x - 4.0);
                    let up = nfret.is_none_or(|f| f >= note.fret);
                    let (y1, y2) = if up { (y + 3.0, y - 3.0) } else { (y - 3.0, y + 3.0) };
                    painter.line_segment([at(pos2(right, y1)), at(pos2(x2, y2))], Stroke::new(1.0, INK));
                }
                Some(Slide::OutDown) => {
                    painter.line_segment([at(pos2(right, y - 2.0)), at(pos2(right + 10.0, y + 4.0))], Stroke::new(1.0, INK));
                }
                Some(Slide::OutUp) => {
                    painter.line_segment([at(pos2(right, y + 2.0)), at(pos2(right + 10.0, y - 4.0))], Stroke::new(1.0, INK));
                }
                Some(Slide::InFromBelow) => {
                    painter.line_segment([at(pos2(left - 10.0, y + 4.0)), at(pos2(left, y - 2.0))], Stroke::new(1.0, INK));
                }
                Some(Slide::InFromAbove) => {
                    painter.line_segment([at(pos2(left - 10.0, y - 4.0)), at(pos2(left, y + 2.0))], Stroke::new(1.0, INK));
                }
                None => {}
            }
            if !note.bend.is_empty()
                && let Some(ey) = system.rows.effect
            {
                draw_bend(painter, origin, &note.bend, right, y, ey, next_x);
            }
        }

        // what goes in the rows above the staff.
        if let Some(y) = system.rows.effect {
            let mut parts: Vec<(String, Color32)> = vec![];
            if let Some(h) = beat.notes.iter().find_map(|n| n.harmonic) {
                parts.push((if matches!(h, Harmonic::Natural(_)) { "N.H." } else { "A.H." }.into(), SUBTLE));
            }
            if let Some(a) = beat.notes.iter().map(|n| n.accent).max().filter(|a| *a > 0) {
                parts.push((if a >= 2 { "^" } else { ">" }.into(), INK));
            }
            if let Some(p) = beat.pick_stroke {
                parts.push((if p == Pick::Up { "↑" } else { "↓" }.into(), SUBTLE));
            }
            if beat.tremolo {
                parts.push(("≡".into(), INK));
            }
            if !parts.is_empty() {
                let text: Vec<String> = parts.iter().map(|p| p.0.clone()).collect();
                painter.text(at(pos2(x, y)), Align2::CENTER_CENTER, text.join(" "), mono(10.5), parts[0].1);
            }
            if beat.vibrato_any() {
                let wide = beat.whammy_vibrato.or(beat.notes.iter().find_map(|n| n.vibrato)).unwrap_or(false);
                wave(painter, at(pos2(x + 6.0, y + 2.0)), (next_x - x - 8.0).max(8.0), if wide { 3.0 } else { 2.0 }, Stroke::new(1.2, INK));
            }
            if !beat.whammy.is_empty() {
                let min = beat.whammy.iter().map(|p| p.semis).fold(0.0, f64::min);
                let max = beat.whammy.iter().map(|p| p.semis).fold(0.0, f64::max);
                let label = if min.abs() > max.abs() { format!("w/bar {}", trim(min / 2.0)) } else { format!("w/bar +{}", trim(max / 2.0)) };
                painter.text(at(pos2(x, y)), Align2::LEFT_CENTER, label, mono(9.5), SUBTLE);
            }
        }
        if let Some(y) = system.rows.sustain {
            for (on, label) in [(beat.palm_mute, "P.M."), (beat.let_ring, "let ring")] {
                if !on {
                    continue;
                }
                let starts = i == 0 || !self.track.bars[b].voices[v].beats.get(i - 1).is_some_and(|p| sustained(p, label));
                let dash_from = if starts {
                    let r = painter.text(at(pos2(x - 4.0, y)), Align2::LEFT_CENTER, label, mono(10.0), SUBTLE);
                    r.right() - origin.x + 3.0
                } else {
                    x - 6.0
                };
                dashed(painter, at(pos2(dash_from, y)), at(pos2(next_x - 4.0, y)), Stroke::new(1.0, FAINT));
            }
        }
        if let Some(brush) = beat.brush
            && beat.notes.len() > 1
        {
            let ys: Vec<f32> = beat.notes.iter().map(|n| l.string_y(system, n.string.min(l.strings - 1))).collect();
            let (y0, y1) = (ys.iter().copied().fold(f32::MAX, f32::min) - 3.0, ys.iter().copied().fold(f32::MIN, f32::max) + 3.0);
            let bx = x - size * 0.9 - 4.0;
            let s = Stroke::new(1.0, SUBTLE);
            if matches!(brush, Brush::ArpeggioUp | Brush::ArpeggioDown) {
                wave_vertical(painter, at(pos2(bx, y0)), y1 - y0, s);
            } else {
                painter.line_segment([at(pos2(bx, y0)), at(pos2(bx, y1))], s);
            }
            // songsterr's strings run high to low down the staff: up the neck is a stroke drawn upwards.
            let up = matches!(brush, Brush::BrushUp | Brush::ArpeggioUp);
            let (tip, dir) = if up { (pos2(bx, y0), -1.0) } else { (pos2(bx, y1), 1.0) };
            painter.line_segment([at(tip), at(tip + vec2(-3.0, -4.0 * dir))], s);
            painter.line_segment([at(tip), at(tip + vec2(3.0, -4.0 * dir))], s);
        }
    }

    // stems under the staff, beamed by beat, with dots and tuplet numbers.
    #[allow(clippy::too_many_arguments)]
    fn draw_rhythm(&self, painter: &Pen, origin: Vec2, system: &System, bb: &BarBox, b: usize, v: usize, voice: &crate::score::Voice) {
        let l = self.layout;
        let at = |p: Pos2| p + origin;
        let mb = &self.score.master_bars[b];
        // tab: stems hang under the staff. Drums: the hands' voice has its stems up from the lowest head to beams over
        // the staff, the feet's voice down from the highest head.
        let (sx, dir, y1) = if !l.drums {
            (0.0, 1.0, l.staff_bottom(system) + STEM_TOP + STEM_LEN)
        } else if v == 0 {
            (DRUM_GAP * 0.55, -1.0, system.staff_top - 3.0 * DRUM_GAP)
        } else {
            (-DRUM_GAP * 0.55, 1.0, l.staff_bottom(system) + 3.0 * DRUM_GAP)
        };
        let stem_from = |beat: &Beat| -> f32 {
            if !l.drums {
                return l.staff_bottom(system) + STEM_TOP;
            }
            let ys = beat.notes.iter().filter_map(drum_place).map(|(step, _)| l.step_y(system, step));
            if dir < 0.0 { ys.fold(f32::MIN, f32::max) } else { ys.fold(f32::MAX, f32::min) }
        };
        let stroke = Stroke::new(1.0, if l.drums { INK } else { secondary() });
        let beam = if l.drums { INK } else { secondary() };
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
                        painter.line_segment([at(pos2(x, y0)), at(pos2(x, y0 + STEM_LEN * 0.55))], stroke);
                    }
                    d => {
                        painter.line_segment([at(pos2(x, y0)), at(pos2(x, y1))], stroke);
                        for f in 0..flags(d) {
                            let fy = y1 - dir * f as f32 * 5.0;
                            painter.line_segment([at(pos2(x, fy)), at(pos2(x + 6.0, fy - dir * 6.0))], Stroke::new(1.5, beam));
                        }
                    }
                }
                if !l.drums {
                    rhythm_dots(painter, at(pos2(x, y1)), beat.dots);
                }
            } else {
                let run = &items[i..=j];
                for &(bx, _, bt) in run {
                    painter.line_segment([at(pos2(bx, stem_from(bt))), at(pos2(bx, y1))], stroke);
                    if !l.drums {
                        rhythm_dots(painter, at(pos2(bx, y1)), bt.dots);
                    }
                }
                let max_flags = run.iter().map(|r| flags(r.2.duration)).max().unwrap_or(1);
                for level in 0..max_flags {
                    let by = y1 - dir * level as f32 * 4.5;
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
                            (run[k].0, run[k].0 + 6.0)
                        } else {
                            (run[k].0 - 6.0, run[k].0)
                        };
                        painter.rect_filled(Rect::from_min_max(at(pos2(xa, by - 1.6)), at(pos2(xb + 0.5, by + 1.6))), 0.0, beam);
                        k = e + 1;
                    }
                }
            }
            if let Some((n, _)) = beat.tuplet {
                // the number goes under the first beat of each run of the tuplet.
                let first = i == 0 || items[i - 1].2.tuplet != beat.tuplet || (items[i - 1].1 / group_ticks).floor() != group;
                if first {
                    let mut k = j;
                    while k + 1 < items.len() && items[k + 1].2.tuplet == beat.tuplet && (items[k + 1].1 / group_ticks).floor() == group {
                        k += 1;
                    }
                    let cx = (items[i].0 + items[k].0) / 2.0;
                    painter.text(at(pos2(cx, y1 + dir * 9.0)), Align2::CENTER_CENTER, n.to_string(), mono(10.0), secondary());
                }
            }
            i = j + 1;
        }
    }

    // a drum beat's heads, with ledger lines over and under the staff, ghost notes in parentheses and the beat's dots.
    fn draw_drums(&self, painter: &Pen, origin: Vec2, system: &System, beat: &Beat, x: f32) {
        let l = self.layout;
        let at = |p: Pos2| p + origin;
        let hw = DRUM_GAP * 0.62;
        let mut heads: Vec<(i32, Head, bool)> =
            beat.notes.iter().filter_map(|n| drum_place(n).map(|(step, head)| (step, head, n.ghost))).collect();
        heads.sort_by_key(|h| std::cmp::Reverse(h.0));
        heads.dedup_by_key(|h| (h.0, h.1));
        let (Some(high), Some(low)) = (heads.iter().map(|h| h.0).min(), heads.iter().map(|h| h.0).max()) else { return };
        let ledger = Stroke::new(1.0, FAINT);
        for step in (high..=-2).filter(|s| s % 2 == 0).chain((10..=low).filter(|s| s % 2 == 0)) {
            let y = l.step_y(system, step);
            painter.line_segment([at(pos2(x - hw - 3.0, y)), at(pos2(x + hw + 3.0, y))], ledger);
        }
        let hollow = beat.duration <= 2;
        // heads a step apart sit side by side, the upper one right of the stem, as engravers set seconds.
        let mut last: Option<(i32, bool)> = None;
        for &(step, head, ghost) in &heads {
            let shifted = last.is_some_and(|(s, moved)| s - step == 1 && !moved);
            last = Some((step, shifted));
            let c = at(pos2(if shifted { x + 2.0 * hw } else { x }, l.step_y(system, step)));
            let color = if ghost { secondary() } else { INK };
            draw_head(painter, c, head, hollow, color);
            if ghost {
                painter.text(c - vec2(hw + 3.0, 0.0), Align2::CENTER_CENTER, "(", mono(10.0), color);
                painter.text(c + vec2(hw + 3.0, 0.0), Align2::CENTER_CENTER, ")", mono(10.0), color);
            }
        }
        for d in 0..beat.dots {
            let y = l.step_y(system, low) - if low % 2 == 0 { DRUM_GAP / 2.0 } else { 0.0 };
            painter.circle_filled(at(pos2(x + hw + 4.0 + d as f32 * 4.0, y)), 1.4, INK);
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
    if mb.den >= 8 && mb.num % 3 == 0 { unit * 3.0 } else if mb.den >= 8 { unit * 2.0 } else { unit }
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

fn rhythm_dots(painter: &Pen, stem_end: Pos2, dots: u32) {
    for d in 0..dots {
        painter.circle_filled(stem_end + vec2(4.0 + d as f32 * 4.0, -2.0), 1.4, secondary());
    }
}

// rests as small shapes in the middle of the staff, as the rhythm under it would read them.
fn draw_rest(painter: &Pen, center: Pos2, duration: u32, gap: f32) {
    let c = secondary();
    match duration {
        1 => {
            painter.rect_filled(Rect::from_min_size(center + vec2(-5.0, -gap * 0.5), vec2(10.0, 4.0)), 0.0, c);
        }
        2 => {
            painter.rect_filled(Rect::from_min_size(center + vec2(-5.0, -4.0), vec2(10.0, 4.0)), 0.0, c);
        }
        4 => {
            let pts = [(-1.5, -9.0), (3.0, -4.0), (-2.0, 1.0), (3.0, 6.0), (-1.0, 4.5), (1.0, 9.0)];
            let line: Vec<Pos2> = pts.iter().map(|(x, y)| center + vec2(*x, *y)).collect();
            painter.add(Shape::line(line, Stroke::new(1.6, c)));
        }
        d => {
            let n = flags(d).max(1);
            let top = center + vec2(3.0, -6.0);
            painter.line_segment([top, center + vec2(-1.0, 7.0)], Stroke::new(1.3, c));
            for k in 0..n {
                let p = top + vec2(-0.8 * k as f32, 4.0 * k as f32);
                painter.circle_filled(p + vec2(-4.0, 0.0), 1.8, c);
                painter.line_segment([p + vec2(-4.0, 0.0), p], Stroke::new(1.0, c));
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

fn draw_head(painter: &Pen, c: Pos2, head: Head, hollow: bool, color: Color32) {
    let (rx, ry) = (DRUM_GAP * 0.62, DRUM_GAP * 0.45);
    let s = Stroke::new(1.3, color);
    match head {
        Head::Normal => {
            let mut e = if hollow {
                EllipseShape::stroke(c, vec2(rx, ry), s)
            } else {
                EllipseShape::filled(c, vec2(rx, ry), color)
            };
            e.angle = -0.35;
            painter.add(e);
        }
        Head::Cross | Head::CircleCross => {
            let d = ry;
            painter.line_segment([c + vec2(-d, -d), c + vec2(d, d)], s);
            painter.line_segment([c + vec2(-d, d), c + vec2(d, -d)], s);
            if head == Head::CircleCross {
                painter.circle_stroke(c, rx, Stroke::new(1.0, color));
            }
        }
        Head::Diamond => {
            let pts = vec![c + vec2(0.0, -ry - 1.0), c + vec2(rx, 0.0), c + vec2(0.0, ry + 1.0), c + vec2(-rx, 0.0)];
            painter.add(if hollow { Shape::closed_line(pts, s) } else { Shape::convex_polygon(pts, color, Stroke::NONE) });
        }
        Head::Triangle => {
            let pts = vec![c + vec2(0.0, -ry - 1.0), c + vec2(rx, ry), c + vec2(-rx, ry)];
            painter.add(if hollow { Shape::closed_line(pts, s) } else { Shape::convex_polygon(pts, color, Stroke::NONE) });
        }
    }
}

fn arc(painter: &Pen, a: Pos2, b: Pos2, lift: f32, stroke: Stroke) {
    let mid = pos2((a.x + b.x) / 2.0, (a.y + b.y) / 2.0 + lift);
    let pts: Vec<Pos2> = (0..=12)
        .map(|i| {
            let t = i as f32 / 12.0;
            let u = 1.0 - t;
            pos2(u * u * a.x + 2.0 * u * t * mid.x + t * t * b.x, u * u * a.y + 2.0 * u * t * mid.y + t * t * b.y)
        })
        .collect();
    painter.add(Shape::line(pts, stroke));
}

fn wave(painter: &Pen, start: Pos2, width: f32, height: f32, stroke: Stroke) {
    let step = 3.0;
    let n = (width / step).max(2.0) as usize;
    let pts: Vec<Pos2> = (0..=n).map(|i| start + vec2(i as f32 * step, if i % 2 == 0 { -height / 2.0 } else { height / 2.0 })).collect();
    painter.add(Shape::line(pts, stroke));
}

fn wave_vertical(painter: &Pen, start: Pos2, height: f32, stroke: Stroke) {
    let step = 3.0;
    let n = (height / step).max(2.0) as usize;
    let pts: Vec<Pos2> = (0..=n).map(|i| start + vec2(if i % 2 == 0 { -1.5 } else { 1.5 }, i as f32 * step)).collect();
    painter.add(Shape::line(pts, stroke));
}

fn dashed(painter: &Pen, a: Pos2, b: Pos2, stroke: Stroke) {
    if b.x <= a.x {
        return;
    }
    painter.add(Shape::dashed_line(&[a, b], stroke, 4.0, 3.0));
}

// a bend as tab draws it: a curve from the note up to the row above the staff, the amount over its arrow, and a
// line back down when it releases.
fn draw_bend(painter: &Pen, origin: Vec2, points: &[crate::score::BendPoint], x: f32, y: f32, top: f32, next_x: f32) {
    let at = |p: Pos2| p + origin;
    let max = points.iter().map(|p| p.semis).fold(0.0, f64::max);
    let last = points.last().map(|p| p.semis).unwrap_or(0.0);
    let first = points.first().map(|p| p.semis).unwrap_or(0.0);
    let s = Stroke::new(1.0, INK);
    let peak_x = x + ((next_x - x) * 0.45).clamp(8.0, 22.0);
    let tip = pos2(peak_x, top + 6.0);
    if max <= 0.0 {
        return;
    }
    let from = if first > 0.0 { pos2(x + 2.0, top + 6.0) } else { pos2(x, y) };
    let ctrl = pos2(peak_x, from.y);
    let pts: Vec<Pos2> = (0..=10)
        .map(|i| {
            let t = i as f32 / 10.0;
            let u = 1.0 - t;
            at(pos2(u * u * from.x + 2.0 * u * t * ctrl.x + t * t * tip.x, u * u * from.y + 2.0 * u * t * ctrl.y + t * t * tip.y))
        })
        .collect();
    painter.add(Shape::line(pts, s));
    painter.add(Shape::convex_polygon(vec![at(tip), at(tip + vec2(-3.0, 5.0)), at(tip + vec2(3.0, 5.0))], INK, Stroke::NONE));
    let label = match (max * 2.0).round() as i64 {
        1 => "¼".to_owned(),
        2 => "½".to_owned(),
        3 => "¾".to_owned(),
        4 => "full".to_owned(),
        q if q % 4 == 0 => format!("{}", q / 4),
        q => format!("{}{}", q / 4, ["", "¼", "½", "¾"][(q % 4) as usize]),
    };
    painter.text(at(tip + vec2(0.0, -6.5)), Align2::CENTER_BOTTOM, label, mono(9.5), INK);
    if last < max - 0.01 {
        let end = pos2(peak_x + ((next_x - peak_x) * 0.5).clamp(6.0, 16.0), y - 4.0);
        painter.line_segment([at(tip + vec2(1.0, 2.0)), at(end)], Stroke::new(1.0, INK));
        painter.add(Shape::convex_polygon(vec![at(end + vec2(0.0, 3.0)), at(end + vec2(-3.0, -2.0)), at(end + vec2(3.0, -2.0))], INK, Stroke::NONE));
    }
}

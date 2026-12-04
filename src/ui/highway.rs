//! The "following" view (docs/ui-handoff.md §5.2), as Guitar Hero and Rocksmith draw a part: one lane per string (the
//! low one on the left, E A D G B e), the track's notes coming down them in perspective with their fret written on,
//! and a line near the bottom they cross as they sound. It follows the player; with listening on, a note heard while
//! it is on the line lights the lane and counts as a hit.
//!
//! Everything is laid out on the handoff's 1000 × 720 reference stage (`size::HW_STAGE`), projected with
//! `theme::highway`, and the stage is scaled into the middle area keeping its aspect. The HUD sits on the area's
//! corners instead, at its own size, so it reads the same at any window size.

use std::collections::HashMap;
use std::time::Instant;

use eframe::egui::{Align2, Color32, CornerRadius, Mesh, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, pos2, vec2};

use super::widgets::{self, text_width};
use crate::audio::chroma::{self, Chroma};
use crate::music::pitch_class;
use crate::score::{QUARTER_TICKS, Score};
use crate::theme::color::*;
use crate::theme::highway as hw;
use crate::theme::{font, motion, size, text};
use crate::timeline::Timeline;

// how far ahead the lanes reach: z = 1 at the horizon is this far from now.
const AHEAD_MS: f64 = 2600.0;
// a note heard this close to its time counts as played on it.
const HIT_WINDOW_MS: f64 = 200.0;
const PERFECT_MS: f64 = 60.0;
const GREAT_MS: f64 = 120.0;
// the floor reaches a little under the line.
const NEAR_Z: f32 = -0.04;
// notes held at least this long get a tail.
const LONG_MS: f64 = 300.0;
// a target shows its note this long at least, so a short one is still seen sounding.
const SOUNDING_MIN_MS: f64 = 140.0;
// how long the judgement stays on screen, in seconds.
const JUDGEMENT_FOR: f32 = 0.6;
// the floor's gradient, bottom and top, as the handoff spells them out (§5.2).
const FLOOR_NEAR: Color32 = Color32::from_rgb(0x20, 0x1D, 0x1A);
const FLOOR_FAR: Color32 = Color32::from_rgb(0x14, 0x13, 0x12);

struct Gem {
    ms: f64,
    end_ms: f64,
    lane: usize,
    fret: i32,
    midi: i32,
    dead: bool,
    // the gems of one beat share it, so one note heard of a chord plays the chord, as the wait counts it.
    group: usize,
    hit: bool,
    missed: bool,
}

/// A played bar: where it starts, its number in the score and the section that starts on it.
struct BarMark {
    ms: f64,
    number: usize,
    section: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Verdict {
    Perfect,
    Great,
    Good,
    Miss,
}

impl Verdict {
    fn text(self) -> &'static str {
        match self {
            Verdict::Perfect => "Perfeito",
            Verdict::Great => "Ótimo",
            Verdict::Good => "Bom",
            Verdict::Miss => "Errou",
        }
    }

    fn color(self) -> Color32 {
        match self {
            Verdict::Perfect | Verdict::Great => HIT,
            Verdict::Good => TEXT_1,
            Verdict::Miss => MISS,
        }
    }
}

pub struct Highway {
    gems: Vec<Gem>,
    lines: Vec<(f64, bool)>,
    bars: Vec<BarMark>,
    bar_total: usize,
    labels: Vec<String>,
    // why there is nothing to follow (drums, a track with no notes): a title and a hint.
    message: Option<(String, String)>,
    shown_ms: f64,
    flash: HashMap<usize, Instant>,
    hits: u32,
    passed: u32,
    streak: u32,
    // points as Guitar Hero counts them: a hit is worth more the nearer its time, times a multiplier that grows by
    // one every 10 in a row up to 4.
    points: u64,
    judgement: Option<(Verdict, u64, Instant)>,
    pub listening: bool,
    /// The beat the player waits on ("Esperar"), set before each draw: its notes sit on the line and their lanes pulse.
    pub waiting: Option<f64>,
}

impl Default for Highway {
    fn default() -> Self {
        Highway {
            gems: vec![],
            lines: vec![],
            bars: vec![],
            bar_total: 0,
            labels: vec![],
            message: Some(("Nenhuma música aberta".into(), "Abra uma música para seguir a faixa.".into())),
            shown_ms: 0.0,
            flash: HashMap::new(),
            hits: 0,
            passed: 0,
            streak: 0,
            points: 0,
            judgement: None,
            listening: false,
            waiting: None,
        }
    }
}

/// z of a note at `ms` with the player at `now`: 0 on the line, 1 at the horizon, negative past the line.
pub fn z_of(ms: f64, now: f64) -> f32 {
    ((ms - now) / AHEAD_MS) as f32
}

/// The multiplier for a streak: one more every 10 in a row, up to 4.
pub fn multiplier(streak: u32) -> u64 {
    1 + (streak / 10).min(3) as u64
}

/// The caption under the multiplier: how many notes in a row to the next one.
pub fn multiplier_caption(streak: u32) -> String {
    let m = multiplier(streak);
    if m >= 4 {
        return "multiplicador máximo".into();
    }
    let left = 10 - streak % 10;
    format!("x{} em {left} {}", m + 1, if left == 1 { "nota" } else { "notas" })
}

/// The section bar of the pill: "compasso 6 de 48 · Solo em 4 compassos", and the section the bar `at` is in.
fn section_text(bars: &[BarMark], at: usize, total: usize) -> (Option<String>, String) {
    let Some(bar) = bars.get(at) else { return (None, String::new()) };
    let current = bars[..=at].iter().rev().find_map(|b| b.section.clone());
    let mut line = format!("compasso {} de {total}", bar.number);
    if let Some((d, next)) = bars[at + 1..].iter().enumerate().find_map(|(d, b)| b.section.as_ref().map(|s| (d + 1, s))) {
        if d == 1 {
            line += &format!(" · {next} no próximo compasso");
        } else {
            line += &format!(" · {next} em {d} compassos");
        }
    }
    (current, line)
}

// the floor's half width at `z`: a bass keeps a guitar's lane width on a narrower floor, a 7-string squeezes its
// lanes into a guitar's floor.
fn floor_half(z: f32, lanes: usize) -> f32 {
    hw::half_width(z) * lanes.min(6) as f32 / 6.0
}

/// Stage x of edge `b` (0..=lanes) between lanes at `z`.
fn edge_x(b: usize, lanes: usize, z: f32) -> f32 {
    if lanes == 6 {
        return hw::lane_edge_x(b, z);
    }
    size::HW_STAGE[0] / 2.0 + (-1.0 + 2.0 * b as f32 / lanes as f32) * floor_half(z, lanes)
}

fn center_x(lane: usize, lanes: usize, z: f32) -> f32 {
    if lanes == 6 {
        return hw::lane_center_x(lane, z);
    }
    (edge_x(lane, lanes, z) + edge_x(lane + 1, lanes, z)) / 2.0
}

fn note_width(lanes: usize, z: f32) -> f32 {
    if lanes == 6 {
        return hw::note_width(z);
    }
    2.0 * floor_half(z, lanes) / lanes as f32 * 0.78
}

fn lane_width(lanes: usize, z: f32) -> f32 {
    edge_x(1, lanes, z) - edge_x(0, lanes, z)
}

/// The colour of a lane: a bass's four take the guitar's four low ones; the low B of a 5-string bass or a 7-string
/// guitar takes the high e's purple, the rest keep their strings' colours.
fn lane_color(lane: usize, lanes: usize) -> Color32 {
    if lanes == 5 || lanes == 7 {
        if lane == 0 { STR_E_HIGH } else { LANES[(lane - 1) % 6] }
    } else {
        LANES[lane % 6]
    }
}

// the z whose y is `y` on the stage (y falls as z grows).
fn z_at_y(y: f32) -> f32 {
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..30 {
        let mid = (lo + hi) / 2.0;
        if hw::y(mid) > y { lo = mid } else { hi = mid }
    }
    (lo + hi) / 2.0
}

/// The reference stage placed in the area: stage px times `k` from `origin`.
struct Stage {
    origin: Pos2,
    k: f32,
    lanes: usize,
}

impl Stage {
    fn at(&self, x: f32, z: f32) -> Pos2 {
        self.origin + vec2(x, hw::y(z)) * self.k
    }
    fn edge(&self, b: usize, z: f32) -> Pos2 {
        self.at(edge_x(b, self.lanes, z), z)
    }
    fn center(&self, lane: usize, z: f32) -> Pos2 {
        self.at(center_x(lane, self.lanes, z), z)
    }
    // a band from z0 (near) to z1 (far) between two stage x's per z, its near and far ends coloured apart.
    fn band(&self, x: impl Fn(f32) -> (f32, f32), z0: f32, z1: f32, near: Color32, far: Color32) -> Shape {
        let mut mesh = Mesh::default();
        let (l0, r0) = x(z0);
        let (l1, r1) = x(z1);
        mesh.colored_vertex(self.at(l0, z0), near);
        mesh.colored_vertex(self.at(r0, z0), near);
        mesh.colored_vertex(self.at(r1, z1), far);
        mesh.colored_vertex(self.at(l1, z1), far);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        Shape::mesh(mesh)
    }
    // the same band in one colour, as a polygon so its slanted edges are smoothed.
    fn quad(&self, x: impl Fn(f32) -> (f32, f32), z0: f32, z1: f32, fill: Color32) -> Shape {
        let ((l0, r0), (l1, r1)) = (x(z0), x(z1));
        let points = vec![self.at(l0, z0), self.at(r0, z0), self.at(r1, z1), self.at(l1, z1)];
        Shape::convex_polygon(points, fill, Stroke::NONE)
    }
}

// a fixed instant the pulse counts from; any will do as long as it stays put.
fn epoch() -> Instant {
    static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

// text sizes are rounded so the font atlas does not fill up with every size a note passes through.
fn px(size: f32) -> f32 {
    size.round().max(1.0)
}

impl Highway {
    // true while something moves on its own: a lane fading, a judgement showing, a lane pulsing.
    pub fn animating(&self) -> bool {
        !self.flash.is_empty() || self.judgement.is_some() || self.waiting.is_some()
    }

    /// The number of the bar playing at `ms`, as the tab numbers it.
    pub fn bar_number_at(&self, ms: f64) -> Option<usize> {
        let i = self.bars.partition_point(|b| b.ms <= ms + 0.5);
        self.bars.get(i.saturating_sub(1)).map(|b| b.number)
    }

    // every played note of `track` in the order the player plays them, repeats unrolled.
    pub fn load(&mut self, score: &Score, timeline: &Timeline, track: usize) {
        let listening = self.listening;
        *self = Highway { listening, message: None, ..Default::default() };
        self.bar_total = score.master_bars.len();
        for pb in &timeline.bars {
            let mb = &score.master_bars[pb.master];
            let ms = timeline.tick_to_ms(pb.start_tick);
            self.bars.push(BarMark { ms, number: pb.master + 1, section: mb.section.clone() });
            self.lines.push((ms, true));
            let beat_ticks = QUARTER_TICKS * 4.0 / mb.den.max(1) as f64;
            let mut tick = pb.start_tick + beat_ticks;
            while tick < pb.end_tick - 1.0 {
                self.lines.push((timeline.tick_to_ms(tick), false));
                tick += beat_ticks;
            }
        }
        let t = &score.tracks[track];
        if t.is_drums {
            self.message = Some((
                "A bateria não tem cordas para seguir".into(),
                "Escolha outra faixa ou volte para a tablatura (1).".into(),
            ));
            return;
        }
        let strings = t.strings();
        // tunings run from the high string down; the lanes run from the low one up.
        self.labels = (0..strings).map(|lane| pitch_class(t.tuning[strings - 1 - lane]).to_owned()).collect();
        if strings > 1 && self.labels[strings - 1] == self.labels[0] {
            self.labels[strings - 1] = self.labels[strings - 1].to_lowercase();
        }
        let mut group = 0;
        for pb in timeline.beats(score, track) {
            let beat = &t.bars[pb.bar].voices[pb.voice].beats[pb.beat];
            let mut any = false;
            for note in &beat.notes {
                if note.string >= strings {
                    continue;
                }
                let lane = strings - 1 - note.string;
                // a tied note lengthens the one it carries on.
                if note.tie {
                    if let Some(held) = self.gems.iter_mut().rev().find(|g| g.lane == lane) {
                        held.end_ms = held.end_ms.max(pb.end_ms);
                    }
                    continue;
                }
                self.gems.push(Gem {
                    ms: pb.start_ms,
                    end_ms: pb.end_ms,
                    lane,
                    fret: note.fret,
                    midi: note.midi(t),
                    dead: note.dead,
                    group,
                    hit: false,
                    missed: false,
                });
                any = true;
            }
            if any {
                group += 1;
            }
        }
        self.gems.sort_by(|a, b| a.ms.total_cmp(&b.ms));
        if self.gems.is_empty() {
            self.message = Some(("Essa faixa não tem notas para seguir".into(), "Escolha outra faixa acima.".into()));
        }
    }

    // the player's place; a jump back (a seek) makes the gems ahead of it new again.
    pub fn set_position(&mut self, ms: f64) {
        if ms < self.shown_ms - 150.0 {
            for g in &mut self.gems {
                if g.ms >= ms - HIT_WINDOW_MS {
                    g.hit = false;
                    g.missed = false;
                }
            }
        }
        self.shown_ms = ms;
    }

    // a note heard on the input: the nearest unplayed beat within the window with a note of that pitch (an octave
    // either way, as the low strings sometimes read up one) is played.
    pub fn heard(&mut self, midi: i32) {
        let now = self.shown_ms;
        let mut best: Option<usize> = None;
        for (i, g) in self.gems.iter().enumerate() {
            if g.ms > now + HIT_WINDOW_MS {
                break;
            }
            if g.hit || g.dead || g.ms < now - HIT_WINDOW_MS {
                continue;
            }
            if (midi - g.midi) % 12 != 0 || (midi - g.midi).abs() > 12 {
                continue;
            }
            if best.is_none_or(|b| (g.ms - now).abs() < (self.gems[b].ms - now).abs()) {
                best = Some(i);
            }
        }
        let Some(best) = best else { return };
        self.credit(best, (self.gems[best].ms - now).abs());
    }

    // a strum's chromagram, read `late_ms` after its pick: the nearest unplayed chord within the window that it
    // plays is played. A chord seldom reads as one of its notes, so it is judged by its pitch classes instead.
    pub fn heard_chord(&mut self, c: &Chroma, late_ms: f64) {
        let now = self.shown_ms - late_ms;
        let mut best: Option<usize> = None;
        for (i, g) in self.gems.iter().enumerate() {
            if g.ms > now + HIT_WINDOW_MS {
                break;
            }
            if g.hit || g.dead || g.ms < now - HIT_WINDOW_MS || best.is_some_and(|b| self.gems[b].group == g.group) {
                continue;
            }
            if best.is_some_and(|b| (self.gems[b].ms - now).abs() <= (g.ms - now).abs()) {
                continue;
            }
            let notes: Vec<i32> = self.gems.iter().filter(|o| o.group == g.group && !o.dead).map(|o| o.midi).collect();
            if chroma::is_chord(&notes) && chroma::plays(c, &notes) {
                best = Some(i);
            }
        }
        let Some(best) = best else { return };
        self.credit(best, (self.gems[best].ms - now).abs());
    }

    // the beat of gem `best` is played, `off` ms from its time.
    fn credit(&mut self, best: usize, off: f64) {
        let group = self.gems[best].group;
        let at = Instant::now();
        for g in self.gems.iter_mut().filter(|g| g.group == group) {
            g.hit = true;
            self.flash.insert(g.lane, at);
        }
        self.hits += 1;
        self.passed += 1;
        self.streak += 1;
        let (verdict, worth) = if off <= PERFECT_MS {
            (Verdict::Perfect, 100)
        } else if off <= GREAT_MS {
            (Verdict::Great, 70)
        } else {
            (Verdict::Good, 40)
        };
        let points = worth * multiplier(self.streak);
        self.points += points;
        self.judgement = Some((verdict, points, at));
    }

    fn miss(&mut self, i: usize) {
        let group = self.gems[i].group;
        let mut any = false;
        for g in self.gems.iter_mut().filter(|g| g.group == group && !g.hit && !g.missed) {
            g.missed = true;
            any = true;
        }
        if any {
            self.passed += 1;
            self.streak = 0;
            self.judgement = Some((Verdict::Miss, 0, Instant::now()));
        }
    }

    pub fn draw(&mut self, painter: &Painter, area: Rect) {
        painter.rect_filled(area, 0.0, BG_0);
        if let Some((title, hint)) = &self.message {
            painter.text(area.center() - vec2(0.0, 14.0), Align2::CENTER_CENTER, title, text::title(), TEXT_1);
            painter.text(area.center() + vec2(0.0, 18.0), Align2::CENTER_CENTER, hint, text::label(), TEXT_2);
            return;
        }
        if self.labels.is_empty() {
            return;
        }
        // waiting, the player holds on the waited beat: its notes sit on the line.
        let now = self.waiting.unwrap_or(self.shown_ms);
        let lanes = self.labels.len();
        let [sw, sh] = size::HW_STAGE;
        let k = (area.width() / sw).min(area.height() / sh);
        let stage = Stage { origin: area.center() - vec2(sw, sh) * k / 2.0, k, lanes };
        let at = Instant::now();

        // passing the line unplayed while listening is a miss.
        if self.listening && self.waiting.is_none() {
            let from = self.gems.partition_point(|g| g.ms < now - 1000.0);
            for i in from..self.gems.len() {
                if self.gems[i].ms >= now - HIT_WINDOW_MS {
                    break;
                }
                if !self.gems[i].hit && !self.gems[i].missed && !self.gems[i].dead {
                    self.miss(i);
                }
            }
        }

        // the floor, darker toward the horizon.
        painter.add(stage.band(|z| (edge_x(0, lanes, z), edge_x(lanes, lanes, z)), NEAR_Z, 1.0, FLOOR_NEAR, FLOOR_FAR));

        // the lanes in their strings' colours; a lane that hit flashes, the waited notes' lanes pulse.
        let mid_z = z_at_y((size::HW_HIT_Y + size::HW_HORIZON_Y) / 2.0);
        let waited: Vec<usize> = match self.waiting {
            Some(w) => self.gems.iter().filter(|g| (g.ms - w).abs() < 1.0).map(|g| g.lane).collect(),
            None => vec![],
        };
        let pulse = {
            let t = at.duration_since(epoch()).as_secs_f32();
            0.5 + 0.5 * (t * std::f32::consts::TAU * 1.2).sin()
        };
        for lane in 0..lanes {
            let color = lane_color(lane, lanes);
            let x = |z: f32| (edge_x(lane, lanes, z), edge_x(lane + 1, lanes, z));
            let bg = with_alpha(color, 0.045);
            painter.add(stage.quad(x, NEAR_Z, 1.0, bg));
            let mut glow = 0.0f32;
            if let Some(lit) = self.flash.get(&lane) {
                glow = 1.0 - at.duration_since(*lit).as_secs_f32() / motion::HIT_FLASH;
                if glow <= 0.0 {
                    self.flash.remove(&lane);
                }
            }
            if waited.contains(&lane) {
                glow = glow.max(0.35 + 0.45 * pulse);
            }
            if glow > 0.0 {
                let near = with_alpha(color, 0.32 * glow);
                painter.add(stage.quad(x, NEAR_Z, 0.0, near));
                painter.add(stage.band(x, 0.0, mid_z, near, with_alpha(color, 0.04 * glow)));
            }
        }

        // the dividers, thinner toward the horizon.
        let (w_near, w_far) = (2.4, 0.8);
        for b in 0..=lanes {
            let half = |z: f32| {
                let t = (size::HW_HIT_Y - hw::y(z)) / (size::HW_HIT_Y - size::HW_HORIZON_Y);
                (w_near + (w_far - w_near) * t.clamp(0.0, 1.0)) / 2.0
            };
            let x = |z: f32| (edge_x(b, lanes, z) - half(z), edge_x(b, lanes, z) + half(z));
            painter.add(stage.quad(x, NEAR_Z, 1.0, LINE));
        }

        // the beats across the floor, the bars' starts stronger.
        let s1 = (stage.k).max(1.0);
        for &(ms, bar) in &self.lines {
            let z = z_of(ms, now);
            if !(NEAR_Z..=1.0).contains(&z) {
                continue;
            }
            let stroke = if bar { Stroke::new(2.0 * s1, LINE_STRONG) } else { Stroke::new(s1, LINE_FAINT) };
            painter.line_segment([stage.edge(0, z), stage.edge(lanes, z)], stroke);
        }

        // the hit line, and a target per lane on it.
        painter.line_segment([stage.edge(0, 0.0), stage.edge(lanes, 0.0)], Stroke::new(4.0 * k, with_alpha(TEXT_1, 0.9)));
        let target_size = vec2(lane_width(lanes, 0.0) * 0.8, size::HW_TARGET_H) * k;
        for lane in 0..lanes {
            let color = lane_color(lane, lanes);
            let c = stage.center(lane, 0.0);
            let r = Rect::from_center_size(c, target_size);
            let corner = CornerRadius::same(px(10.0 * k) as u8);
            let sounding = self.gems.iter().find(|g| {
                g.lane == lane && !g.missed && g.ms <= now + 0.5 && now < g.end_ms.max(g.ms + SOUNDING_MIN_MS)
            });
            match sounding {
                Some(g) => {
                    for (grow, a) in [(10.0, 0.08), (6.0, 0.16), (3.0, 0.28)] {
                        painter.rect_filled(r.expand(grow * k), CornerRadius::same(px((10.0 + grow) * k) as u8), with_alpha(color, a));
                    }
                    painter.rect_filled(r, corner, color);
                    let label = if g.dead { "x".to_owned() } else { g.fret.to_string() };
                    painter.text(c, Align2::CENTER_CENTER, label, font::mono_bold(px(26.0 * k)), BG_0);
                }
                None => {
                    painter.rect(r, corner, with_alpha(BG_0, 0.6), Stroke::new(3.0 * k, color), StrokeKind::Inside);
                }
            }
            let name_y = r.bottom() + 18.0 * k;
            painter.text(pos2(c.x, name_y), Align2::CENTER_CENTER, &self.labels[lane], font::mono_bold(px(17.0 * k).max(12.0)), color);
        }

        // the notes from the horizon down, far ones first so the nearer draw over them; tails under every note.
        let first = self.gems.partition_point(|g| g.end_ms < now);
        let last = self.gems.partition_point(|g| g.ms <= now + AHEAD_MS);
        let first = first.min(last);
        for g in &self.gems[first..last] {
            if g.end_ms - g.ms < LONG_MS || g.dead || g.hit && g.end_ms < now {
                continue;
            }
            let (z0, z1) = (z_of(g.ms, now).max(0.0), z_of(g.end_ms, now).min(1.0));
            if z1 <= z0 {
                continue;
            }
            let x = |z: f32| {
                let (c, w) = (center_x(g.lane, lanes, z), note_width(lanes, z) * 0.22);
                (c - w / 2.0, c + w / 2.0)
            };
            let color = if g.missed { with_alpha(TEXT_OFF, 0.45) } else { with_alpha(lane_color(g.lane, lanes), 0.45) };
            painter.add(stage.quad(x, z0, z1, color));
        }
        for g in self.gems[first..last].iter().rev() {
            let z = z_of(g.ms, now);
            if z <= 0.0 || z > 1.0 || g.hit {
                continue;
            }
            let s = hw::scale(z);
            let c = stage.center(g.lane, z);
            let r = Rect::from_center_size(c, vec2(note_width(lanes, z), size::HW_NOTE_H * s) * k);
            let corner = CornerRadius::same(px((9.0 * s).max(3.0) * k) as u8);
            painter.rect_filled(r.translate(vec2(0.0, 2.0 * k)), corner, with_alpha(Color32::BLACK, 0.35));
            painter.rect_filled(r, corner, lane_color(g.lane, lanes));
            let label = if g.dead { "x".to_owned() } else { g.fret.to_string() };
            painter.text(c, Align2::CENTER_CENTER, label, font::mono_bold(px((26.0 * s * k).max(11.0))), BG_0);
        }

        // the far end fades into the background: covered down to the horizon, clear 180 px down the stage.
        let top = stage.origin.y + size::HW_HORIZON_Y * k;
        let mut fog = Mesh::default();
        let (l, r) = (area.left(), area.right());
        let bottom = stage.origin.y + 180.0 * k;
        fog.colored_vertex(pos2(l, area.top().min(top)), BG_0);
        fog.colored_vertex(pos2(r, area.top().min(top)), BG_0);
        fog.colored_vertex(pos2(r, top), BG_0);
        fog.colored_vertex(pos2(l, top), BG_0);
        fog.colored_vertex(pos2(r, bottom), Color32::TRANSPARENT);
        fog.colored_vertex(pos2(l, bottom), Color32::TRANSPARENT);
        fog.add_triangle(0, 1, 2);
        fog.add_triangle(0, 2, 3);
        fog.add_triangle(3, 2, 4);
        fog.add_triangle(3, 4, 5);
        painter.add(Shape::mesh(fog));

        self.hud(painter, area, &stage, now);
    }

    fn hud(&mut self, painter: &Painter, area: Rect, stage: &Stage, now: f64) {
        // left: hits, misses, streak.
        let o = area.min + vec2(28.0, 20.0);
        let misses = self.passed - self.hits;
        let stats = [("Acertos", self.hits, 1), ("Erros", misses, 2), ("Sequência", self.streak, 0)];
        let mut x = o.x;
        for (label, n, marker) in stats {
            let mut lx = x;
            match marker {
                1 => {
                    painter.circle_filled(pos2(x + 4.0, o.y + 7.0), 4.0, HIT);
                    lx += 14.0;
                }
                2 => {
                    painter.rect_filled(Rect::from_center_size(pos2(x + 4.0, o.y + 7.0), vec2(8.0, 8.0)), 1.0, MISS);
                    lx += 14.0;
                }
                _ => {}
            }
            let head = widgets::overline(painter, pos2(lx, o.y), Align2::LEFT_TOP, label, TEXT_2);
            let color = if marker == 0 { ACCENT } else { TEXT_1 };
            let num = painter.text(pos2(x, o.y + 16.0), Align2::LEFT_TOP, n.to_string(), text::display_l(), color);
            x = head.right().max(num.right()) + 36.0;
        }

        // right: points, the multiplier, the pips and how far the next one is.
        let right = area.right() - 28.0;
        widgets::overline(painter, pos2(right, o.y), Align2::RIGHT_TOP, "Pontos", TEXT_2);
        painter.text(pos2(right, o.y + 12.0), Align2::RIGHT_TOP, group_thousands(self.points), font::display(52.0), TEXT_1);
        let m = multiplier(self.streak);
        let bx = Rect::from_min_size(pos2(right - 72.0, o.y + 82.0), vec2(72.0, 56.0));
        painter.rect_stroke(bx, 10, Stroke::new(2.0, ACCENT), StrokeKind::Inside);
        painter.text(bx.center(), Align2::CENTER_CENTER, format!("x{m}"), font::display(40.0), ACCENT);
        let pips_right = bx.left() - 16.0;
        for i in 0..4 {
            let pr = Rect::from_min_size(pos2(pips_right - (4 - i) as f32 * 22.0 - (3 - i) as f32 * 4.0, bx.top() + 12.0), vec2(22.0, 8.0));
            painter.rect_filled(pr, 2, if (i as u64) < m { ACCENT } else { LINE });
        }
        painter.text(pos2(pips_right, bx.top() + 30.0), Align2::RIGHT_TOP, multiplier_caption(self.streak), text::caption(), TEXT_2);

        // top centre: the section and how far the next one is.
        let i = self.bars.partition_point(|b| b.ms <= now + 0.5).saturating_sub(1);
        let (section, line) = section_text(&self.bars, i, self.bar_total);
        if !line.is_empty() {
            let section = section.map(|s| s.to_uppercase());
            let sec_w = section.as_ref().map(|s| text_width(painter, s, &text::overline()) + 12.0).unwrap_or(0.0);
            let w = sec_w + text_width(painter, &line, &text::label()) + 36.0;
            let pill = Rect::from_center_size(pos2(stage.origin.x + size::HW_STAGE[0] * stage.k / 2.0, area.top() + 38.0), vec2(w, 36.0));
            painter.rect_filled(pill, CornerRadius::same(255), BG_1);
            let mut tx = pill.left() + 18.0;
            if let Some(s) = section {
                painter.text(pos2(tx, pill.center().y), Align2::LEFT_CENTER, s, text::overline(), ACCENT);
                tx += sec_w;
            }
            painter.text(pos2(tx, pill.center().y), Align2::LEFT_CENTER, line, text::label(), TEXT_1);
        }

        // the last judgement, right of the floor at the line's height.
        if let Some((verdict, points, at)) = self.judgement {
            let age = at.elapsed().as_secs_f32();
            if age > JUDGEMENT_FOR {
                self.judgement = None;
            } else {
                let fade = ((JUDGEMENT_FOR - age) / 0.15).min(1.0);
                let line_y = stage.at(0.0, 0.0).y;
                let width = text_width(painter, verdict.text(), &font::display(44.0));
                let x = (stage.edge(stage.lanes, 0.0).x + 32.0).min(area.right() - 16.0 - width);
                let rect = painter.text(pos2(x, line_y - 4.0), Align2::LEFT_BOTTOM, verdict.text(), font::display(44.0), with_alpha(verdict.color(), fade));
                if points > 0 {
                    painter.text(pos2(x, rect.bottom() + 6.0), Align2::LEFT_TOP, format!("+{points}"), font::mono_bold(18.0), with_alpha(ACCENT, fade));
                }
            }
        }
    }
}

fn group_thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push('.');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn z_runs_from_the_line_to_the_horizon() {
        assert_eq!(z_of(1000.0, 1000.0), 0.0);
        assert!((z_of(1000.0 + AHEAD_MS, 1000.0) - 1.0).abs() < 1e-6);
        assert!(z_of(900.0, 1000.0) < 0.0);
        assert!((hw::y(z_of(1000.0, 1000.0)) - size::HW_HIT_Y).abs() < 0.01);
        assert!((z_at_y(hw::y(0.3)) - 0.3).abs() < 1e-4);
    }

    #[test]
    fn lanes_match_the_guitar_projection() {
        for z in [0.0, 0.5, 1.0] {
            // a generic 6-lane edge would land where the theme puts it.
            let generic = size::HW_STAGE[0] / 2.0 + (-1.0 + 2.0 * 2.0 / 6.0) * floor_half(z, 6);
            assert!((edge_x(2, 6, z) - generic).abs() < 1e-3);
        }
        // a bass keeps the guitar's lane width, centred.
        assert!((lane_width(4, 0.0) - lane_width(6, 0.0)).abs() < 1e-3);
        assert!((edge_x(0, 4, 0.0) + edge_x(4, 4, 0.0) - size::HW_STAGE[0]).abs() < 1e-3);
        // seven lanes share the guitar's floor.
        assert!((edge_x(7, 7, 0.0) - edge_x(6, 6, 0.0)).abs() < 1e-3);
        assert_eq!(lane_color(0, 7), STR_E_HIGH);
        assert_eq!(lane_color(1, 7), STR_E_LOW);
        assert_eq!(lane_color(3, 4), STR_G);
    }

    #[test]
    fn multiplier_and_its_caption() {
        assert_eq!(multiplier(0), 1);
        assert_eq!(multiplier(10), 2);
        assert_eq!(multiplier(99), 4);
        assert_eq!(multiplier_caption(0), "x2 em 10 notas");
        assert_eq!(multiplier_caption(9), "x2 em 1 nota");
        assert_eq!(multiplier_caption(23), "x4 em 7 notas");
        assert_eq!(multiplier_caption(30), "multiplicador máximo");
    }

    #[test]
    fn section_pill_text() {
        let bar = |n: usize, s: Option<&str>| BarMark { ms: n as f64 * 1000.0, number: n, section: s.map(Into::into) };
        let bars = vec![bar(1, Some("Intro")), bar(2, None), bar(3, None), bar(4, Some("Solo")), bar(5, None)];
        assert_eq!(section_text(&bars, 0, 48), (Some("Intro".into()), "compasso 1 de 48 · Solo em 3 compassos".into()));
        assert_eq!(section_text(&bars, 2, 48), (Some("Intro".into()), "compasso 3 de 48 · Solo no próximo compasso".into()));
        assert_eq!(section_text(&bars, 4, 48), (Some("Solo".into()), "compasso 5 de 48".into()));
        assert_eq!(section_text(&[], 0, 0), (None, String::new()));
    }

    #[test]
    fn thousands() {
        assert_eq!(group_thousands(0), "0");
        assert_eq!(group_thousands(12345), "12.345");
    }
}

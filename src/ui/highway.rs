//! The "following" view, as Guitar Hero and Rocksmith draw a part: one lane per string (the low one on the left,
//! E A D G B e), the track's notes coming down them in perspective with their fret written on, and a line near the
//! bottom they cross as they sound. It follows the player; with listening on, a note heard while its gem is on the
//! line lights the lane and counts as a hit.

use std::collections::HashMap;
use std::time::Instant;

use eframe::egui::{Align2, Color32, CornerRadius, Painter, Rect, Shape, Stroke, StrokeKind, vec2};

use super::theme::{BG, BRASS, FAINT, INK, ROW, RUST, SAGE, SUBTLE, alpha, bold, mono};
use crate::music::pitch_class;
use crate::score::{QUARTER_TICKS, Score};
use crate::timeline::Timeline;

// how far ahead the lanes reach, and how far a gem is drawn past the line before it goes.
const AHEAD_MS: f64 = 2600.0;
const PAST_MS: f64 = 260.0;
// a note heard this close to its time counts as played on it.
const HIT_WINDOW_MS: f64 = 200.0;
// the far end of the lanes is drawn at 1 / (1 + DEPTH) of the near end's width.
const DEPTH: f64 = 1.3;
const NOTE_HEIGHT: f32 = 26.0;
const PERFECT_MS: f64 = 60.0;
const GREAT_MS: f64 = 120.0;

// Rocksmith's string colors (red, yellow, blue, orange, green, purple from the low E up), toned to the palette.
const LANE_COLORS: [Color32; 6] = [
    Color32::from_rgb(0xD9, 0x60, 0x3F),
    Color32::from_rgb(0xD9, 0xA4, 0x41),
    Color32::from_rgb(0x6E, 0x9C, 0xC4),
    Color32::from_rgb(0xCF, 0x8B, 0x4C),
    Color32::from_rgb(0x8F, 0xBF, 0x6F),
    Color32::from_rgb(0xA8, 0x89, 0xC9),
];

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

pub struct Highway {
    gems: Vec<Gem>,
    lines: Vec<(f64, bool)>,
    labels: Vec<String>,
    message: Option<String>,
    shown_ms: f64,
    flash: HashMap<usize, Instant>,
    hits: u32,
    passed: u32,
    streak: u32,
    // points as Guitar Hero counts them: a hit is worth more the nearer its time, times a multiplier that grows by
    // one every 10 in a row up to 4.
    points: u64,
    judgement: Option<(String, Color32, Instant)>,
    pub listening: bool,
    // the count before the song starts: when it ends.
    count_end: Option<Instant>,
}

impl Default for Highway {
    fn default() -> Self {
        Highway {
            gems: vec![],
            lines: vec![],
            labels: vec![],
            message: Some("▸ abra uma música para seguir a faixa".into()),
            shown_ms: 0.0,
            flash: HashMap::new(),
            hits: 0,
            passed: 0,
            streak: 0,
            points: 0,
            judgement: None,
            listening: false,
            count_end: None,
        }
    }
}

impl Highway {
    fn multiplier(&self) -> u64 {
        1 + (self.streak / 10).min(3) as u64
    }

    pub fn counting_in(&self) -> bool {
        self.count_end.is_some()
    }

    pub fn count_in(&mut self, seconds: u64) {
        self.count_end = Some(Instant::now() + std::time::Duration::from_secs(seconds));
    }

    pub fn cancel_count_in(&mut self) {
        self.count_end = None;
    }

    // true once, when the count has run out and the song should start.
    pub fn count_done(&mut self) -> bool {
        if self.count_end.is_some_and(|end| Instant::now() >= end) {
            self.count_end = None;
            return true;
        }
        false
    }

    // true while something moves on its own: a glow fading, a judgement rising, the count running.
    pub fn animating(&self) -> bool {
        !self.flash.is_empty() || self.judgement.is_some() || self.count_end.is_some()
    }

    // every played note of `track` in the order the player plays them, repeats unrolled.
    pub fn load(&mut self, score: &Score, timeline: &Timeline, track: usize) {
        let listening = self.listening;
        *self = Highway { listening, message: None, ..Default::default() };
        let t = &score.tracks[track];
        if t.is_drums {
            self.message = Some("a bateria não tem cordas para seguir".into());
            return;
        }
        let strings = t.strings();
        // tunings run from the high string down; the lanes run from the low one up.
        self.labels = (0..strings).map(|lane| pitch_class(t.tuning[strings - 1 - lane]).to_owned()).collect();
        if strings > 1 && self.labels[strings - 1] == self.labels[0] {
            self.labels[strings - 1] = self.labels[strings - 1].to_lowercase();
        }
        for pb in &timeline.bars {
            self.lines.push((timeline.tick_to_ms(pb.start_tick), true));
            let mb = &score.master_bars[pb.master];
            let beat_ticks = QUARTER_TICKS * 4.0 / mb.den.max(1) as f64;
            let mut tick = pb.start_tick + beat_ticks;
            while tick < pb.end_tick - 1.0 {
                self.lines.push((timeline.tick_to_ms(tick), false));
                tick += beat_ticks;
            }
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
            self.message = Some("essa faixa não tem notas para seguir".into());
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
        let (group, off) = (self.gems[best].group, (self.gems[best].ms - now).abs());
        let at = Instant::now();
        for g in self.gems.iter_mut().filter(|g| g.group == group) {
            g.hit = true;
            self.flash.insert(g.lane, at);
        }
        self.hits += 1;
        self.passed += 1;
        self.streak += 1;
        let (text, color, worth) = if off <= PERFECT_MS {
            ("perfeito", BRASS, 100)
        } else if off <= GREAT_MS {
            ("ótimo", SAGE, 70)
        } else {
            ("bom", SUBTLE, 40)
        };
        self.points += worth * self.multiplier();
        self.judgement = Some((text.into(), color, at));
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
            self.judgement = Some(("errou".into(), RUST, Instant::now()));
        }
    }

    // the gems of a 4-string bass take the four low colors, a 7-string's low B the high E's purple.
    fn lane_color(lane: usize, lanes: usize) -> Color32 {
        let n = LANE_COLORS.len();
        LANE_COLORS[if lanes <= n { lane } else { (lane + n - (lanes - n)) % n }]
    }

    pub fn draw(&mut self, painter: &Painter, rect: Rect) {
        painter.rect_filled(rect, 0.0, BG);
        let now = self.shown_ms;
        let (w, h) = (rect.width() as f64, rect.height() as f64);
        let o = rect.min;
        if self.message.is_some() || self.labels.is_empty() {
            painter.text(rect.center(), Align2::CENTER_CENTER, self.message.as_deref().unwrap_or(""), mono(13.0), FAINT);
            return;
        }

        let lanes = self.labels.len();
        let lane_w = ((w - 120.0) / lanes as f64).clamp(44.0, 92.0);
        let cx = w / 2.0;
        let hit_y = h - 64.0;
        let top_y = 18.0;
        let far = 1.0 / (1.0 + DEPTH);
        // the vanishing point sits above the top so the far end of the lanes lands on it.
        let span = (hit_y - top_y) / (1.0 - far);
        let scale = |ms: f64| 1.0 / (1.0 + DEPTH * ((ms - now) / AHEAD_MS).max(-0.4));
        let y = |ms: f64| hit_y - span * (1.0 - scale(ms));
        let x = |offset: f64, ms: f64| cx + offset * scale(ms);
        let lane_x = |lane: usize| (lane as f64 - (lanes as f64 - 1.0) / 2.0) * lane_w;
        let p = |x: f64, y: f64| o + vec2(x as f32, y as f32);
        let half = lanes as f64 * lane_w / 2.0;
        let bottom_ms = now - PAST_MS;
        let top_ms = now + AHEAD_MS;

        // the board: a trapezoid from the far end to a little past the line.
        let quad = |fl: f64, fr: f64, fy: f64, nl: f64, nr: f64, ny: f64| vec![p(fl, fy), p(fr, fy), p(nr, ny), p(nl, ny)];
        painter.add(Shape::convex_polygon(quad(x(-half, top_ms), x(half, top_ms), y(top_ms), x(-half, bottom_ms), x(half, bottom_ms), y(bottom_ms)), ROW, Stroke::NONE));
        for off in [-half, half] {
            painter.line_segment([p(x(off, top_ms), y(top_ms)), p(x(off, bottom_ms), y(bottom_ms))], Stroke::new(1.0, FAINT));
        }
        // a thin string down the middle of each lane, in its color.
        for lane in 0..lanes {
            let s = Stroke::new(2.0, alpha(Self::lane_color(lane, lanes), 0.4));
            painter.line_segment([p(x(lane_x(lane), top_ms), y(top_ms)), p(x(lane_x(lane), bottom_ms), y(bottom_ms))], s);
        }
        // bar lines across the board, the beats fainter between them.
        for &(ms, bar) in &self.lines {
            if ms < bottom_ms || ms > top_ms {
                continue;
            }
            let s = if bar { Stroke::new(1.5, alpha(FAINT, 0.9)) } else { Stroke::new(1.0, alpha(FAINT, 0.35)) };
            painter.line_segment([p(x(-half, ms), y(ms)), p(x(half, ms), y(ms))], s);
        }

        // the line notes sound on, with a target per lane that lights when its note is played.
        let flash_at = Instant::now();
        painter.line_segment([p(cx - half, hit_y), p(cx + half, hit_y)], Stroke::new(2.0, INK));
        for lane in 0..lanes {
            let color = Self::lane_color(lane, lanes);
            let lx = cx + lane_x(lane);
            let mut glow = 0.0f32;
            if let Some(lit) = self.flash.get(&lane) {
                glow = 1.0 - flash_at.duration_since(*lit).as_secs_f32() * 1000.0 / 350.0;
                if glow <= 0.0 {
                    self.flash.remove(&lane);
                }
            }
            let target = Rect::from_center_size(p(lx, hit_y), vec2((lane_w * 0.8) as f32, NOTE_HEIGHT));
            if glow > 0.0 {
                painter.rect_filled(target.expand(4.0 * glow), 8.0, alpha(color, 0.7 * glow));
            }
            painter.rect_stroke(target, 6.0, Stroke::new(2.0, alpha(color, 0.8)), StrokeKind::Middle);
            painter.text(p(lx, hit_y + 30.0), Align2::CENTER_CENTER, &self.labels[lane], bold(15.0), color);
        }

        // gems far to near, so the nearer ones draw over the ones behind; sustains first, under every gem.
        let first = self.gems.iter().position(|g| g.end_ms >= bottom_ms).unwrap_or(self.gems.len());
        let mut last = first;
        while last < self.gems.len() && self.gems[last].ms <= top_ms {
            last += 1;
        }
        for g in &self.gems[first..last] {
            if g.end_ms - g.ms < 300.0 || g.dead {
                continue;
            }
            let (from, to) = (g.ms.max(now), g.end_ms.min(top_ms));
            if to <= from {
                continue;
            }
            let gx = lane_x(g.lane);
            let tw = lane_w * 0.06;
            let a = if g.missed { 0.18 } else { 0.5 };
            painter.add(Shape::convex_polygon(
                quad(x(gx - tw, to), x(gx + tw, to), y(to), x(gx - tw, from), x(gx + tw, from), y(from)),
                alpha(Self::lane_color(g.lane, lanes), a),
                Stroke::NONE,
            ));
        }
        for i in (first..last).rev() {
            if self.gems[i].ms < bottom_ms {
                continue;
            }
            // passing the line unplayed while listening is a miss.
            if self.listening && !self.gems[i].hit && !self.gems[i].missed && self.gems[i].ms < now - HIT_WINDOW_MS {
                self.miss(i);
            }
            let g = &self.gems[i];
            // a played gem flies off at the line instead of crossing it.
            if g.hit && g.ms < now {
                continue;
            }
            let s = scale(g.ms) as f32;
            let center = p(x(lane_x(g.lane), g.ms), y(g.ms));
            let size = vec2((lane_w * 0.8) as f32 * s, NOTE_HEIGHT * s);
            let fill = if g.missed { FAINT } else { Self::lane_color(g.lane, lanes) };
            let r = Rect::from_center_size(center, size);
            painter.rect(r, CornerRadius::same((6.0 * s) as u8), fill, Stroke::new(1.5, BG), StrokeKind::Middle);
            let label = if g.dead { "x".to_owned() } else { g.fret.to_string() };
            painter.text(center, Align2::CENTER_CENTER, label, bold((16.0 * s).max(9.0)), BG);
        }

        if self.listening || self.passed > 0 {
            let score = if self.passed == 0 {
                "—".to_owned()
            } else {
                format!("{}/{}  {}%", self.hits, self.passed, (100.0 * self.hits as f64 / self.passed as f64).round())
            };
            painter.text(o + vec2(16.0, 16.0), Align2::LEFT_TOP, format!("acertos {score}"), mono(13.0), SUBTLE);
            let streak_color = if self.streak >= 10 { BRASS } else { SUBTLE };
            painter.text(o + vec2(16.0, 36.0), Align2::LEFT_TOP, format!("sequência {}", self.streak), mono(13.0), streak_color);
            // the points and the multiplier in the right corner.
            let points = group_thousands(self.points);
            painter.text(o + vec2(w as f32 - 16.0, 12.0), Align2::RIGHT_TOP, points, bold(22.0), INK);
            let m = self.multiplier();
            painter.text(o + vec2(w as f32 - 16.0, 42.0), Align2::RIGHT_TOP, format!("x{m}"), bold(15.0), if m > 1 { BRASS } else { SUBTLE });
        }
        // the last hit's judgement right of the line, rising and fading.
        if let Some((text, color, at)) = &self.judgement {
            let age = flash_at.duration_since(*at).as_secs_f64() * 1000.0;
            if age > 800.0 {
                self.judgement = None;
            } else {
                let fade = if age < 500.0 { 1.0 } else { 1.0 - (age - 500.0) / 300.0 };
                let jx = (cx + half + w) / 2.0;
                let size = 30.0 + 8.0 * (1.0 - age / 120.0).max(0.0);
                painter.text(p(jx, hit_y - 90.0 - age * 0.04), Align2::CENTER_CENTER, text, bold(size as f32), alpha(*color, fade as f32));
            }
        }

        // the count in, big over the middle of the lanes, each second shrinking as it runs out.
        if let Some(end) = self.count_end {
            let left = end.saturating_duration_since(Instant::now()).as_secs_f64();
            let second = (left.ceil() as i64).max(1);
            let fraction = left - left.floor();
            let center = p(cx, hit_y / 2.0);
            painter.circle(center, 70.0, alpha(BG, 0.85), Stroke::new(2.0, BRASS));
            painter.text(center + vec2(0.0, -4.0), Align2::CENTER_CENTER, second.to_string(), bold((64.0 + 24.0 * fraction) as f32), BRASS);
            painter.text(center + vec2(0.0, 46.0), Align2::CENTER_CENTER, "prepare-se", mono(12.0), SUBTLE);
        }
    }
}

fn group_thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push('.');
        }
        out.push(c);
    }
    out
}

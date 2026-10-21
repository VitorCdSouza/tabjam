//! A chord box as chord books draw it: the low string on the left, the nut on top (or the first fret's number beside
//! the box higher up the neck), x over a muted string, o over an open one, a dot with its finger on each pressed note
//! and a bar across a barre.

use eframe::egui::{Align2, Painter, Pos2, Rect, Stroke, Ui, Vec2, pos2, vec2};

use super::theme::{BG, BRASS, INK, SUBTLE, bold, mono};
use crate::chords::ChordShape;

const STRING_GAP: f32 = 16.0;
const FRET_GAP: f32 = 19.0;
const TOP: f32 = 16.0;
const LEFT: f32 = 24.0;
const DOT: f32 = 6.5;

// a box starting at the nut when the shape fits under the fourth fret, else at its lowest pressed fret.
fn first_fret(shape: &ChordShape) -> i32 {
    if shape.highest_fret() <= 4 { 1 } else { shape.lowest_fretted() }
}

fn rows(shape: &ChordShape) -> i32 {
    4.max(shape.highest_fret() - first_fret(shape) + 1)
}

pub fn size(shape: &ChordShape) -> Vec2 {
    vec2(LEFT + (shape.frets.len() as f32 - 1.0) * STRING_GAP + 12.0, TOP + rows(shape) as f32 * FRET_GAP + 4.0)
}

pub fn show(ui: &mut Ui, shape: &ChordShape) {
    let (rect, _) = ui.allocate_exact_size(size(shape), eframe::egui::Sense::hover());
    paint(ui.painter(), rect.min, shape);
}

pub fn paint(p: &Painter, origin: Pos2, shape: &ChordShape) {
    let strings = shape.frets.len();
    let first = first_fret(shape);
    let rows = rows(shape);
    // strings run high first in the shape, so the low one, last, is drawn on the left.
    let x = |s: usize| origin.x + LEFT + (strings - 1 - s) as f32 * STRING_GAP;
    let y = |fret: i32| origin.y + TOP + ((fret - first) as f32 + 0.5) * FRET_GAP;
    let line = Stroke::new(1.0, SUBTLE);
    let bottom = origin.y + TOP + rows as f32 * FRET_GAP;
    for s in 0..strings {
        p.line_segment([pos2(x(s), origin.y + TOP), pos2(x(s), bottom)], line);
    }
    let (left, right) = (x(strings - 1), x(0));
    for r in 0..=rows {
        let ry = origin.y + TOP + r as f32 * FRET_GAP;
        p.line_segment([pos2(left, ry), pos2(right, ry)], line);
    }
    if first == 1 {
        p.line_segment([pos2(left - 0.5, origin.y + TOP - 1.0), pos2(right + 0.5, origin.y + TOP - 1.0)], Stroke::new(3.0, INK));
    } else {
        p.text(pos2(left - 14.0, y(first)), Align2::CENTER_CENTER, first.to_string(), mono(11.0), SUBTLE);
    }
    for (s, &fret) in shape.frets.iter().enumerate() {
        if fret <= 0 {
            p.text(pos2(x(s), origin.y + TOP - 9.0), Align2::CENTER_CENTER, if fret < 0 { "x" } else { "o" }, mono(11.0), SUBTLE);
        }
    }
    if shape.barre_fret > 0 {
        let barred: Vec<usize> = (0..strings).filter(|&s| shape.frets[s] == shape.barre_fret).collect();
        let from = x(*barred.iter().max().unwrap());
        let to = x(*barred.iter().min().unwrap());
        let by = y(shape.barre_fret);
        p.rect_filled(Rect::from_min_max(pos2(from - DOT, by - DOT), pos2(to + DOT, by + DOT)), DOT, BRASS);
    }
    for (s, &fret) in shape.frets.iter().enumerate() {
        if fret <= 0 {
            continue;
        }
        let center = pos2(x(s), y(fret));
        p.circle_filled(center, DOT, BRASS);
        if shape.fingers[s] > 0 {
            p.text(center, Align2::CENTER_CENTER, shape.fingers[s].to_string(), bold(10.0), BG);
        }
    }
}

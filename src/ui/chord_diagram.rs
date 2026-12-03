//! The chord popover (docs/ui-handoff.md §5.1): the chord's name, where on the neck it sits, and its box as chord
//! books draw it: the low string on the left, the nut on top when the shape starts at the first fret, x over a
//! muted string, o over an open one, a numbered dot for each finger and a pill across a barre, the strings' names
//! under it. It opens to the right of the name and never over the beat sounding now.

use eframe::egui::{self, Align2, Id, Order, Pos2, Rect, Sense, Stroke, Vec2, pos2, vec2};

use super::widgets;
use crate::chords::ChordShape;
use crate::theme::{color::*, font, text};

pub const POPOVER_W: f32 = 176.0;
const MARGIN: f32 = 16.0;
const GRID: Vec2 = vec2(120.0, 100.0);
const NAME_H: f32 = 32.0;
const LABEL_H: f32 = 20.0;
const MARKS_H: f32 = 22.0;
const FOOTER_H: f32 = 22.0;
const DOT_R: f32 = 10.0;
// the popover keeps this far from the chord name and from the edges of the page.
const OFFSET: f32 = 8.0;
const NOT_KNOWN: &str = "não sei montar esse acorde";

// a box starting at the nut when the shape fits under the fourth fret, else at its lowest pressed fret.
fn first_fret(shape: &ChordShape) -> i32 {
    if shape.highest_fret() <= 4 { 1 } else { shape.lowest_fretted() }
}

fn rows(shape: &ChordShape) -> i32 {
    4.max(shape.highest_fret() - first_fret(shape) + 1)
}

/// Where the shape sits, for the line under the name: the barre's fret, the open position, or the frets it spans.
pub fn position_label(shape: &ChordShape) -> String {
    if shape.barre_fret > 0 {
        return format!("pestana na {}ª casa", shape.barre_fret);
    }
    if shape.frets.contains(&0) {
        return "posição aberta".into();
    }
    let (low, high) = (shape.lowest_fretted(), shape.highest_fret());
    if low == high { format!("casa {low}") } else { format!("casas {low}–{high}") }
}

/// The popover's size with a shape, or with the "não sei montar" note.
pub fn popover_size(shape: Option<&ChordShape>) -> Vec2 {
    let content = match shape {
        Some(_) => NAME_H + LABEL_H + 12.0 + MARKS_H + GRID.y + FOOTER_H,
        None => NAME_H + 2.0 * LABEL_H,
    };
    vec2(POPOVER_W, content + 2.0 * MARGIN)
}

/// Where a popover of `size` opens for the chord name at `name`: to its right, else to its left, else over it; kept
/// inside `bounds` and off `avoid` (the beat sounding now) when one of those fits.
pub fn place(name: Rect, size: Vec2, avoid: Option<Rect>, bounds: Rect) -> Pos2 {
    let inside = |p: Pos2| {
        let x = p.x.min(bounds.right() - OFFSET - size.x).max(bounds.left() + OFFSET);
        let y = p.y.min(bounds.bottom() - OFFSET - size.y).max(bounds.top() + OFFSET);
        pos2(x, y)
    };
    let candidates = [
        pos2(name.right() + OFFSET, name.top()),
        pos2(name.left() - OFFSET - size.x, name.top()),
        pos2(name.left(), name.top() - OFFSET - size.y),
        pos2(name.left(), name.bottom() + OFFSET),
    ];
    let clear = |p: Pos2| avoid.is_none_or(|a| !Rect::from_min_size(p, size).intersects(a));
    // as asked, then pushed inside the page; the name itself stays visible either way.
    let covers_name = |p: Pos2| Rect::from_min_size(p, size).intersects(name);
    candidates
        .iter()
        .map(|&p| inside(p))
        .find(|&p| clear(p) && !covers_name(p))
        .unwrap_or_else(|| inside(candidates[0]))
}

/// Shows the popover for the chord `name` in a track tuned to `tuning` (MIDI, highest string first), next to `near`
/// (the name on screen), off `avoid`, inside `bounds`.
pub fn popover(ctx: &egui::Context, name: &str, tuning: &[i32], near: Rect, avoid: Option<Rect>, bounds: Rect) {
    let shape = crate::chords::shape(name, tuning);
    let size = popover_size(shape.as_ref());
    let pos = place(near, size, avoid, bounds);
    egui::Area::new(Id::unique("chord-popover")).order(Order::Tooltip).fixed_pos(pos).interactable(false).show(ctx, |ui| {
        widgets::popover_frame().inner_margin(MARGIN as i8).show(ui, |ui| {
            let (rect, _) = ui.allocate_exact_size(size - Vec2::splat(2.0 * MARGIN), Sense::hover());
            let p = ui.painter();
            p.text(rect.left_top(), Align2::LEFT_TOP, name, font::display(26.0), TEXT_1);
            let label_at = pos2(rect.left(), rect.top() + NAME_H);
            match &shape {
                Some(shape) => {
                    p.text(label_at, Align2::LEFT_TOP, position_label(shape), text::label(), TEXT_2);
                    let top = label_at.y + LABEL_H + 12.0;
                    let grid = Rect::from_min_size(pos2(rect.center().x - GRID.x / 2.0, top + MARKS_H), GRID);
                    paint(p, grid, shape, &super::sheet::string_names(tuning));
                }
                None => {
                    let galley = p.layout(NOT_KNOWN.into(), text::label(), TEXT_2, rect.width());
                    p.galley(label_at, galley, TEXT_2);
                }
            }
        });
    });
}

/// The box in `grid` (120 × 100 in the handoff): marks for open and muted strings over it, the strings' names
/// (`names`, highest first) under it.
pub fn paint(p: &egui::Painter, grid: Rect, shape: &ChordShape, names: &[String]) {
    let strings = shape.frets.len().max(2);
    let first = first_fret(shape);
    let rows = rows(shape);
    let gap = grid.width() / (strings - 1) as f32;
    let fret_h = grid.height() / rows as f32;
    // strings run high first in the shape, so the low one, last, is drawn on the left.
    let x = |s: usize| grid.left() + (strings - 1 - s) as f32 * gap;
    let y = |fret: i32| grid.top() + ((fret - first) as f32 + 0.5) * fret_h;

    for r in 0..=rows {
        let ry = grid.top() + r as f32 * fret_h;
        p.line_segment([pos2(grid.left(), ry), pos2(grid.right(), ry)], Stroke::new(1.5, LINE_BAR));
    }
    for s in 0..shape.frets.len() {
        p.line_segment([pos2(x(s), grid.top()), pos2(x(s), grid.bottom())], Stroke::new(1.0, TEXT_3));
    }
    if first == 1 {
        let nut = Rect::from_min_max(pos2(grid.left() - 1.0, grid.top() - 4.0), pos2(grid.right() + 1.0, grid.top()));
        p.rect_filled(nut, 1.0, TEXT_1);
    }

    // over the box: o for an open string, x for a muted one.
    let mark_y = grid.top() - MARKS_H / 2.0 - 2.0;
    for (s, &fret) in shape.frets.iter().enumerate() {
        let c = pos2(x(s), mark_y);
        if fret == 0 {
            p.circle_stroke(c, 5.0, Stroke::new(1.5, TEXT_2));
        } else if fret < 0 {
            let d = 4.5;
            let st = Stroke::new(1.5, TEXT_3);
            p.line_segment([c + vec2(-d, -d), c + vec2(d, d)], st);
            p.line_segment([c + vec2(-d, d), c + vec2(d, -d)], st);
        }
    }

    // the barre: a pill across the strings it holds, with the index finger's 1.
    let finger_font = font::ui_bold(12.0);
    let mut barred = vec![];
    if shape.barre_fret > 0 {
        barred = (0..shape.frets.len()).filter(|&s| shape.frets[s] == shape.barre_fret).collect();
        if let (Some(&high), Some(&low)) = (barred.iter().min(), barred.iter().max()) {
            let by = y(shape.barre_fret);
            let pill = Rect::from_min_max(pos2(x(low) - DOT_R, by - DOT_R), pos2(x(high) + DOT_R, by + DOT_R));
            p.rect_filled(pill, DOT_R, ACCENT);
            p.text(pill.center(), Align2::CENTER_CENTER, "1", finger_font.clone(), ON_ACCENT);
        }
    }
    for (s, &fret) in shape.frets.iter().enumerate() {
        if fret <= 0 || barred.contains(&s) {
            continue;
        }
        let center = pos2(x(s), y(fret));
        p.circle_filled(center, DOT_R, ACCENT);
        if shape.fingers[s] > 0 {
            p.text(center, Align2::CENTER_CENTER, shape.fingers[s].to_string(), finger_font.clone(), ON_ACCENT);
        }
    }

    // under it, the strings' names, the low one on the left.
    for (s, name) in names.iter().enumerate().take(shape.frets.len()) {
        p.text(pos2(x(s), grid.bottom() + FOOTER_H / 2.0 + 2.0), Align2::CENTER_CENTER, name, text::kbd(), TEXT_3);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(frets: &[i32], barre: i32) -> ChordShape {
        ChordShape { frets: frets.to_vec(), fingers: vec![0; frets.len()], barre_fret: barre }
    }

    #[test]
    fn where_the_shape_sits() {
        // F as a barre on the first fret, C open, a closed shape high up.
        assert_eq!(position_label(&shape(&[1, 1, 2, 3, 3, 1], 1)), "pestana na 1ª casa");
        assert_eq!(position_label(&shape(&[0, 1, 0, 2, 3, -1], 0)), "posição aberta");
        assert_eq!(position_label(&shape(&[-1, 3, 2, 1, -1, -1], 0)), "casas 1–3");
        assert_eq!(position_label(&shape(&[-1, 5, 5, 5, -1, -1], 0)), "casa 5");
    }

    #[test]
    fn the_popover_opens_right_of_the_name() {
        let bounds = Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 800.0));
        let name = Rect::from_min_size(pos2(100.0, 100.0), vec2(30.0, 24.0));
        let size = popover_size(None);
        assert_eq!(place(name, size, None, bounds), pos2(138.0, 100.0));
    }

    #[test]
    fn the_popover_never_covers_the_current_beat() {
        let bounds = Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 800.0));
        let name = Rect::from_min_size(pos2(400.0, 300.0), vec2(30.0, 24.0));
        let size = popover_size(Some(&shape(&[0, 1, 0, 2, 3, -1], 0)));
        // the beat sounding now is just right of the name: the popover goes to the left.
        let beat = Rect::from_min_max(pos2(480.0, 320.0), pos2(500.0, 460.0));
        let p = place(name, size, Some(beat), bounds);
        assert!(!Rect::from_min_size(p, size).intersects(beat));
        assert!(p.x + size.x <= name.left());
        // with the beat on both sides, it goes over the name.
        let wide = Rect::from_min_max(pos2(150.0, 320.0), pos2(700.0, 460.0));
        let p = place(name, size, Some(wide), bounds);
        assert!(!Rect::from_min_size(p, size).intersects(wide));
        assert!(p.y + size.y <= name.top());
    }

    #[test]
    fn the_popover_stays_on_the_page() {
        let bounds = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0));
        let name = Rect::from_min_size(pos2(760.0, 40.0), vec2(30.0, 24.0));
        let size = popover_size(None);
        let p = place(name, size, None, bounds);
        assert!(bounds.contains_rect(Rect::from_min_size(p, size)));
    }
}

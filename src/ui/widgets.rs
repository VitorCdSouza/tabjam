//! The redesign's shared controls (docs/ui-handoff.md §10), drawn with the painter on the tokens of `crate::theme`:
//! buttons, the mode and step buttons of the transport, switches, kbd hints, overlines, the focus ring, spinners and
//! the line icons. A screen's own pieces live in that screen's file; what two screens share lives here.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui,
    pos2, vec2,
};

use crate::theme::{color::*, font, radius, size, text};

/// A line icon drawn inside `rect` in `color`.
pub type Icon = fn(&Painter, Rect, Color32);

pub fn text_width(painter: &Painter, text: &str, font: &FontId) -> f32 {
    painter.layout_no_wrap(text.to_owned(), font.clone(), TEXT_1).size().x
}

/// `text` cut with an ellipsis to fit `width`.
pub fn elide(painter: &Painter, text: &str, font: &FontId, width: f32) -> String {
    if text_width(painter, text, font) <= width {
        return text.to_owned();
    }
    let mut chars: Vec<char> = text.chars().collect();
    while !chars.is_empty() {
        chars.pop();
        let s: String = chars.iter().collect::<String>().trim_end().to_owned() + "…";
        if text_width(painter, &s, font) <= width {
            return s;
        }
    }
    "…".into()
}

/// An overline label: upper case, condensed semibold (egui has no letter spacing).
pub fn overline(painter: &Painter, pos: Pos2, anchor: Align2, label: &str, color: Color32) -> Rect {
    painter.text(pos, anchor, label.to_uppercase(), text::overline(), color)
}

/// A key hint ("1", "/", "Esc") in a small box. Returns the box.
pub fn kbd(painter: &Painter, pos: Pos2, anchor: Align2, key: &str) -> Rect {
    let galley = painter.layout_no_wrap(key.to_owned(), text::kbd(), TEXT_3);
    let size = vec2((galley.size().x + 10.0).max(20.0), 20.0);
    let rect = anchor.anchor_size(pos, size);
    painter.rect(rect, radius::XS, BG_0, Stroke::new(1.0, LINE), StrokeKind::Inside);
    painter.galley(rect.center() - galley.size() / 2.0, galley, TEXT_3);
    rect
}

/// The keyboard focus ring: 2 px of `ACCENT`, 2 px away from the control, over a `BG_DEEP` gap.
pub fn focus_ring(painter: &Painter, rect: Rect, corner: u8) {
    let gap = rect.expand(2.0);
    painter.rect_stroke(gap, corner.saturating_add(2), Stroke::new(2.0, BG_DEEP), StrokeKind::Inside);
    painter.rect_stroke(rect.expand(4.0), corner.saturating_add(4), Stroke::new(2.0, ACCENT), StrokeKind::Inside);
}

fn ring_if_focused(ui: &Ui, response: &Response, corner: u8) {
    if response.has_focus() && ui.input(|i| i.pointer.any_down()).eq(&false) {
        focus_ring(ui.painter(), response.rect, corner);
    }
}

/// A spinner: a ring in `ring` with a quarter arc in `arc` turning once a second.
pub fn spinner(ui: &Ui, center: Pos2, r: f32, width: f32, arc: Color32, ring: Color32) {
    let p = ui.painter();
    p.circle_stroke(center, r, Stroke::new(width, ring));
    let t = ui.input(|i| i.time) as f32;
    let start = t * std::f32::consts::TAU;
    let points: Vec<Pos2> = (0..=24)
        .map(|k| {
            let a = start + k as f32 / 24.0 * std::f32::consts::FRAC_PI_2 * 1.2;
            center + vec2(a.cos(), a.sin()) * r
        })
        .collect();
    p.add(Shape::line(points, Stroke::new(width, arc)));
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(16));
}

/// The primary button: 48 high, radius 10, `ui_bold(17)`, brass.
pub fn primary_button(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font::ui_bold(17.0), ON_ACCENT);
    let size = vec2(galley.size().x + 40.0, 48.0);
    let (rect, response) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    let (fill, fg) = if !enabled {
        (BG_3, TEXT_OFF)
    } else if response.is_pointer_button_down_on() {
        (ACCENT_PRESS, ON_ACCENT)
    } else if response.hovered() {
        (ACCENT_HOVER, ON_ACCENT)
    } else {
        (ACCENT, ON_ACCENT)
    };
    let p = ui.painter();
    p.rect_filled(rect, radius::MD, fill);
    if enabled && response.is_pointer_button_down_on() {
        p.rect_stroke(rect.shrink(1.0), radius::MD, Stroke::new(2.0, with_alpha(Color32::BLACK, 0.25)), StrokeKind::Inside);
    }
    p.text(rect.center(), Align2::CENTER_CENTER, label, font::ui_bold(17.0), fg);
    ring_if_focused(ui, &response, radius::MD);
    response
}

/// The secondary button, `height` high (44 by default in the handoff, 36 and 40 in places).
pub fn secondary_button(ui: &mut Ui, label: &str, height: f32, enabled: bool) -> Response {
    let font = text::control();
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font.clone(), TEXT_1);
    let size = vec2(galley.size().x + 32.0, height);
    let (rect, response) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    paint_secondary(ui, rect, &response, label, enabled);
    response
}

/// A secondary button that fills `width`.
pub fn secondary_button_wide(ui: &mut Ui, label: &str, width: f32, height: f32, enabled: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), if enabled { Sense::click() } else { Sense::hover() });
    paint_secondary(ui, rect, &response, label, enabled);
    response
}

fn paint_secondary(ui: &Ui, rect: Rect, response: &Response, label: &str, enabled: bool) {
    let (fill, stroke, fg) = if !enabled {
        (BG_1, LINE_FAINT, TEXT_OFF)
    } else if response.is_pointer_button_down_on() {
        (LINE, LINE_BAR, TEXT_1)
    } else if response.hovered() {
        (BG_3, LINE_STRONG, TEXT_1)
    } else {
        (BG_2, LINE, TEXT_1)
    };
    let p = ui.painter();
    p.rect(rect, radius::MD, fill, Stroke::new(1.0, stroke), StrokeKind::Inside);
    let label = elide(p, label, &text::control(), rect.width() - 16.0);
    p.text(rect.center(), Align2::CENTER_CENTER, label, text::control(), fg);
    ring_if_focused(ui, response, radius::MD);
}

/// The destructive confirm button: `MISS` with `ON_MISS` text.
pub fn danger_button(ui: &mut Ui, label: &str, height: f32) -> Response {
    let font = text::control();
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font.clone(), ON_MISS);
    let (rect, response) = ui.allocate_exact_size(vec2(galley.size().x + 32.0, height), Sense::click());
    let fill = if response.hovered() { lighten(MISS, 0.12) } else { MISS };
    ui.painter().rect_filled(rect, radius::MD, fill);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, label, font, ON_MISS);
    ring_if_focused(ui, &response, radius::MD);
    response
}

/// `c` moved toward white by `k` (0–1).
pub fn lighten(c: Color32, k: f32) -> Color32 {
    let m = |v: u8| (v as f32 + (255.0 - v as f32) * k).round() as u8;
    Color32::from_rgba_unmultiplied(m(c.r()), m(c.g()), m(c.b()), c.a())
}

/// A switch, 56 × 32 or (small) 48 × 28. Gives back the response; a click flips it.
pub fn switch(ui: &mut Ui, on: bool, small: bool, enabled: bool) -> Response {
    let [w, h] = if small { size::SWITCH_SMALL } else { size::SWITCH };
    let (rect, response) = ui.allocate_exact_size(vec2(w, h), if enabled { Sense::click() } else { Sense::hover() });
    paint_switch(ui, rect, &response, on, enabled);
    response
}

pub fn paint_switch(ui: &Ui, rect: Rect, response: &Response, on: bool, enabled: bool) {
    let k = ui.ctx().animate_bool_with_time(response.id.with("switch"), on, 0.12);
    let track = if !enabled {
        BG_2
    } else if on {
        ACCENT
    } else if response.hovered() {
        LINE_STRONG
    } else {
        LINE
    };
    let thumb = if enabled { TEXT_1 } else { TEXT_OFF };
    let p = ui.painter();
    p.rect_filled(rect, radius::PILL, track);
    let r = rect.height() / 2.0 - 4.0;
    let x = egui::lerp(rect.left() + 4.0 + r..=rect.right() - 4.0 - r, k);
    p.circle_filled(pos2(x, rect.center().y), r, if on && enabled { ON_ACCENT } else { thumb });
    ring_if_focused(ui, response, radius::PILL);
}

/// The transport's mode button (§6.2): a 48 box with radius 12 and a caption under it, 66 wide.
pub fn mode_button(ui: &mut Ui, icon: Icon, caption: &str, on: bool, enabled: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(66.0, 48.0 + 22.0), if enabled { Sense::click() } else { Sense::hover() });
    let bx = Rect::from_center_size(pos2(rect.center().x, rect.top() + 24.0), vec2(48.0, 48.0));
    let p = ui.painter();
    let (fill, stroke, fg, cap) = if !enabled {
        (BG_1, Stroke::new(1.0, LINE), TEXT_OFF, TEXT_OFF)
    } else if on {
        (PRACTICE_TINT, Stroke::new(2.0, PRACTICE), PRACTICE, TEXT_1)
    } else if response.hovered() {
        (BG_3, Stroke::new(1.0, LINE_STRONG), TEXT_1, TEXT_1)
    } else {
        (BG_2, Stroke::new(1.0, LINE), TEXT_1, TEXT_2)
    };
    p.rect(bx, radius::LG, fill, if enabled { stroke } else { Stroke::NONE }, StrokeKind::Inside);
    if !enabled {
        dashed_rect(p, bx.shrink(0.5), radius::LG as f32, Stroke::new(1.0, LINE));
    }
    icon(p, Rect::from_center_size(bx.center(), vec2(24.0, 24.0)), fg);
    p.text(pos2(rect.center().x, bx.bottom() + 11.0), Align2::CENTER_CENTER, caption, text::caption(), cap);
    ring_if_focused(ui, &response, radius::LG);
    response
}

/// The transport's step button: the mode button's Normal and Hover rows; pressed fills with `LINE`.
pub fn step_button(ui: &mut Ui, icon: Icon, caption: &str, enabled: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(66.0, 48.0 + 22.0), if enabled { Sense::click() } else { Sense::hover() });
    let bx = Rect::from_center_size(pos2(rect.center().x, rect.top() + 24.0), vec2(48.0, 48.0));
    let p = ui.painter();
    let (fill, stroke, fg, cap) = if !enabled {
        (BG_1, LINE, TEXT_OFF, TEXT_OFF)
    } else if response.is_pointer_button_down_on() {
        (LINE, LINE_STRONG, TEXT_1, TEXT_1)
    } else if response.hovered() {
        (BG_3, LINE_STRONG, TEXT_1, TEXT_1)
    } else {
        (BG_2, LINE, TEXT_1, TEXT_2)
    };
    p.rect(bx, radius::LG, fill, Stroke::new(1.0, stroke), StrokeKind::Inside);
    icon(p, Rect::from_center_size(bx.center(), vec2(24.0, 24.0)), fg);
    p.text(pos2(rect.center().x, bx.bottom() + 11.0), Align2::CENTER_CENTER, caption, text::caption(), cap);
    ring_if_focused(ui, &response, radius::LG);
    response
}

/// A transparent 44 × 44 icon button (top bar): `TEXT_2`, `BG_2` under the pointer, `BG_3` and `TEXT_1` when `on`.
pub fn icon_button(ui: &mut Ui, icon: Icon, side: f32, on: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(side, side), Sense::click());
    let p = ui.painter();
    if on {
        p.rect_filled(rect, radius::MD, BG_3);
    } else if response.hovered() {
        p.rect_filled(rect, radius::MD, BG_2);
    }
    let fg = if on || response.hovered() { TEXT_1 } else { TEXT_2 };
    icon(p, Rect::from_center_size(rect.center(), vec2(22.0, 22.0)), fg);
    ring_if_focused(ui, &response, radius::MD);
    response
}

/// A dashed rounded outline (disabled mode buttons, the "no signal" indicator uses `dashed_circle`).
pub fn dashed_rect(p: &Painter, rect: Rect, corner: f32, stroke: Stroke) {
    let r = corner.min(rect.width() / 2.0).min(rect.height() / 2.0);
    let mut path = vec![];
    let arc = |c: Pos2, a0: f32, path: &mut Vec<Pos2>| {
        for k in 0..=6 {
            let a = a0 + k as f32 / 6.0 * std::f32::consts::FRAC_PI_2;
            path.push(c + vec2(a.cos(), a.sin()) * r);
        }
    };
    use std::f32::consts::PI;
    arc(pos2(rect.right() - r, rect.top() + r), -PI / 2.0, &mut path);
    arc(pos2(rect.right() - r, rect.bottom() - r), 0.0, &mut path);
    arc(pos2(rect.left() + r, rect.bottom() - r), PI / 2.0, &mut path);
    arc(pos2(rect.left() + r, rect.top() + r), PI, &mut path);
    path.push(path[0]);
    p.add(Shape::dashed_line(&path, stroke, 4.0, 3.0));
}

pub fn dashed_circle(p: &Painter, center: Pos2, r: f32, stroke: Stroke) {
    let path: Vec<Pos2> = (0..=48)
        .map(|k| {
            let a = k as f32 / 48.0 * std::f32::consts::TAU;
            center + vec2(a.cos(), a.sin()) * r
        })
        .collect();
    p.add(Shape::dashed_line(&path, stroke, 4.0, 3.0));
}

/// The popover look (§5.1, §8): `BG_2`, `LINE_STRONG` border, radius 12, the popover shadow.
pub fn popover_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(BG_2)
        .stroke(Stroke::new(1.0, LINE_STRONG))
        .corner_radius(CornerRadius::same(radius::LG))
        .shadow(egui::Shadow { offset: [0, 14], blur: 36, spread: 0, color: SHADOW })
}

/// A card: `BG_2`, radius 14.
pub fn card_frame() -> egui::Frame {
    egui::Frame::new().fill(BG_2).corner_radius(CornerRadius::same(radius::XL))
}

/// Line icons, 24 × 24 nominal, scaled to `rect`.
pub mod icon {
    use super::*;

    fn k(rect: Rect) -> f32 {
        rect.width().min(rect.height()) / 24.0
    }
    fn at(rect: Rect, x: f32, y: f32) -> Pos2 {
        let s = k(rect);
        rect.center() + vec2((x - 12.0) * s, (y - 12.0) * s)
    }
    fn st(rect: Rect, color: Color32) -> Stroke {
        Stroke::new(2.0 * k(rect).max(0.75), color)
    }
    fn poly(p: &Painter, rect: Rect, pts: &[(f32, f32)], color: Color32) {
        let pts: Vec<Pos2> = pts.iter().map(|&(x, y)| at(rect, x, y)).collect();
        p.add(Shape::line(pts, st(rect, color)));
    }

    pub fn search(p: &Painter, r: Rect, c: Color32) {
        p.circle_stroke(at(r, 10.5, 10.5), 6.5 * k(r), st(r, c));
        poly(p, r, &[(15.5, 15.5), (20.5, 20.5)], c);
    }
    pub fn close(p: &Painter, r: Rect, c: Color32) {
        poly(p, r, &[(6.0, 6.0), (18.0, 18.0)], c);
        poly(p, r, &[(18.0, 6.0), (6.0, 18.0)], c);
    }
    pub fn plus(p: &Painter, r: Rect, c: Color32) {
        poly(p, r, &[(12.0, 5.0), (12.0, 19.0)], c);
        poly(p, r, &[(5.0, 12.0), (19.0, 12.0)], c);
    }
    pub fn minus(p: &Painter, r: Rect, c: Color32) {
        poly(p, r, &[(5.0, 12.0), (19.0, 12.0)], c);
    }
    pub fn check(p: &Painter, r: Rect, c: Color32) {
        poly(p, r, &[(5.0, 12.5), (10.0, 17.5), (19.0, 7.0)], c);
    }
    pub fn chevron_down(p: &Painter, r: Rect, c: Color32) {
        poly(p, r, &[(7.0, 10.0), (12.0, 15.0), (17.0, 10.0)], c);
    }
    pub fn chevron_up(p: &Painter, r: Rect, c: Color32) {
        poly(p, r, &[(7.0, 14.0), (12.0, 9.0), (17.0, 14.0)], c);
    }
    /// The play triangle, filled.
    pub fn play(p: &Painter, r: Rect, c: Color32) {
        let pts = vec![at(r, 8.0, 5.0), at(r, 19.5, 12.0), at(r, 8.0, 19.0)];
        p.add(Shape::convex_polygon(pts, c, Stroke::NONE));
    }
    /// Two pause bars, filled.
    pub fn pause(p: &Painter, r: Rect, c: Color32) {
        let s = k(r);
        for x in [7.0, 14.0] {
            p.rect_filled(Rect::from_min_max(at(r, x, 5.0), at(r, x + 3.5, 19.0)), 1.5 * s, c);
        }
    }
    /// Previous bar: a bar and a left triangle.
    pub fn prev_bar(p: &Painter, r: Rect, c: Color32) {
        poly(p, r, &[(6.0, 6.0), (6.0, 18.0)], c);
        p.add(Shape::convex_polygon(vec![at(r, 18.0, 6.0), at(r, 18.0, 18.0), at(r, 9.0, 12.0)], c, Stroke::NONE));
    }
    pub fn next_bar(p: &Painter, r: Rect, c: Color32) {
        poly(p, r, &[(18.0, 6.0), (18.0, 18.0)], c);
        p.add(Shape::convex_polygon(vec![at(r, 6.0, 6.0), at(r, 15.0, 12.0), at(r, 6.0, 18.0)], c, Stroke::NONE));
    }
    /// Loop: two arrows chasing each other round a rounded box.
    pub fn loop_(p: &Painter, r: Rect, c: Color32) {
        poly(p, r, &[(4.0, 13.0), (4.0, 10.0), (6.0, 7.5), (17.0, 7.5)], c);
        poly(p, r, &[(14.5, 4.5), (17.5, 7.5), (14.5, 10.5)], c);
        poly(p, r, &[(20.0, 11.0), (20.0, 14.0), (18.0, 16.5), (7.0, 16.5)], c);
        poly(p, r, &[(9.5, 13.5), (6.5, 16.5), (9.5, 19.5)], c);
    }
    /// A waveform (listening).
    pub fn wave(p: &Painter, r: Rect, c: Color32) {
        for (x, h) in [(4.0, 3.0), (8.0, 8.0), (12.0, 14.0), (16.0, 8.0), (20.0, 4.0)] {
            poly(p, r, &[(x, 12.0 - h / 2.0), (x, 12.0 + h / 2.0)], c);
        }
    }
    /// Wait for the note: a hand-held pause, drawn as an hourglass.
    pub fn wait(p: &Painter, r: Rect, c: Color32) {
        poly(p, r, &[(7.0, 4.0), (17.0, 4.0)], c);
        poly(p, r, &[(7.0, 20.0), (17.0, 20.0)], c);
        poly(p, r, &[(8.0, 4.0), (8.0, 7.0), (12.0, 12.0), (16.0, 7.0), (16.0, 4.0)], c);
        poly(p, r, &[(8.0, 20.0), (8.0, 17.0), (12.0, 12.0), (16.0, 17.0), (16.0, 20.0)], c);
    }
    /// Piano keys (the Tab MIDI sound source): a keyboard's outline, its white keys and three black ones.
    pub fn keys(p: &Painter, r: Rect, c: Color32) {
        poly(p, r, &[(3.0, 5.0), (21.0, 5.0), (21.0, 19.0), (3.0, 19.0), (3.0, 5.0)], c);
        for x in [9.0, 15.0] {
            poly(p, r, &[(x, 13.0), (x, 19.0)], c);
        }
        for x in [6.5, 12.0, 17.5] {
            p.rect_filled(Rect::from_min_max(at(r, x - 1.5, 5.0), at(r, x + 1.5, 13.0)), 0.0, c);
        }
    }
    pub fn metronome(p: &Painter, r: Rect, c: Color32) {
        poly(p, r, &[(9.0, 4.0), (15.0, 4.0), (19.0, 20.0), (5.0, 20.0), (9.0, 4.0)], c);
        poly(p, r, &[(12.0, 16.0), (17.0, 7.0)], c);
        poly(p, r, &[(7.0, 16.0), (17.0, 16.0)], c);
    }
    /// The tab view: six lines with two frets.
    pub fn tab_view(p: &Painter, r: Rect, c: Color32) {
        for y in [6.0, 10.0, 14.0, 18.0] {
            poly(p, r, &[(3.0, y), (21.0, y)], c);
        }
        p.circle_filled(at(r, 9.0, 10.0), 2.0 * k(r), c);
        p.circle_filled(at(r, 15.0, 14.0), 2.0 * k(r), c);
    }
    /// The highway view: lanes in perspective.
    pub fn highway_view(p: &Painter, r: Rect, c: Color32) {
        poly(p, r, &[(9.0, 4.0), (3.0, 20.0)], c);
        poly(p, r, &[(15.0, 4.0), (21.0, 20.0)], c);
        poly(p, r, &[(12.0, 4.0), (12.0, 20.0)], c);
        poly(p, r, &[(4.5, 16.0), (19.5, 16.0)], c);
    }
    /// A pedalboard seen from above: body, three knobs, two footswitches.
    pub fn pedal(p: &Painter, r: Rect, c: Color32) {
        let s = k(r);
        p.rect_stroke(Rect::from_min_max(at(r, 3.0, 6.0), at(r, 21.0, 18.0)), 3.0 * s, st(r, c), StrokeKind::Middle);
        for x in [7.5, 12.0, 16.5] {
            p.circle_filled(at(r, x, 9.5), 1.3 * s, c);
        }
        for x in [8.5, 15.5] {
            p.circle_stroke(at(r, x, 14.0), 1.8 * s, Stroke::new(1.5 * s, c));
        }
    }
    /// The pedal crossed out (disconnected).
    pub fn pedal_off(p: &Painter, r: Rect, c: Color32) {
        pedal(p, r, c);
        poly(p, r, &[(3.0, 3.0), (21.0, 21.0)], c);
    }
    /// Focus mode: four corners.
    pub fn focus(p: &Painter, r: Rect, c: Color32) {
        poly(p, r, &[(4.0, 9.0), (4.0, 4.0), (9.0, 4.0)], c);
        poly(p, r, &[(15.0, 4.0), (20.0, 4.0), (20.0, 9.0)], c);
        poly(p, r, &[(20.0, 15.0), (20.0, 20.0), (15.0, 20.0)], c);
        poly(p, r, &[(9.0, 20.0), (4.0, 20.0), (4.0, 15.0)], c);
    }
    pub fn help(p: &Painter, r: Rect, c: Color32) {
        p.circle_stroke(r.center(), 9.0 * k(r), st(r, c));
        poly(p, r, &[(9.5, 9.5), (10.0, 8.0), (12.0, 7.2), (14.0, 8.0), (14.5, 9.8), (12.0, 12.0), (12.0, 13.5)], c);
        p.circle_filled(at(r, 12.0, 16.8), 1.2 * k(r), c);
    }
    pub fn gear(p: &Painter, r: Rect, c: Color32) {
        let s = k(r);
        p.circle_stroke(r.center(), 3.0 * s, st(r, c));
        for i in 0..8 {
            let a = i as f32 / 8.0 * std::f32::consts::TAU;
            let d = vec2(a.cos(), a.sin());
            p.line_segment([r.center() + d * 6.0 * s, r.center() + d * 9.0 * s], st(r, c));
        }
        p.circle_stroke(r.center(), 6.5 * s, st(r, c));
    }
    pub fn lock(p: &Painter, r: Rect, c: Color32) {
        let s = k(r);
        p.rect_stroke(Rect::from_min_max(at(r, 5.0, 11.0), at(r, 19.0, 21.0)), 2.0 * s, st(r, c), StrokeKind::Middle);
        poly(p, r, &[(8.0, 11.0), (8.0, 7.5), (10.0, 4.5), (14.0, 4.5), (16.0, 7.5), (16.0, 11.0)], c);
    }
    pub fn wifi_off(p: &Painter, r: Rect, c: Color32) {
        poly(p, r, &[(3.0, 9.0), (7.0, 6.5), (12.0, 5.5), (17.0, 6.5), (21.0, 9.0)], c);
        poly(p, r, &[(6.5, 12.5), (12.0, 10.0), (17.5, 12.5)], c);
        poly(p, r, &[(9.5, 16.0), (12.0, 15.0), (14.5, 16.0)], c);
        p.circle_filled(at(r, 12.0, 19.5), 1.3 * k(r), c);
        poly(p, r, &[(4.0, 3.0), (20.0, 21.0)], c);
    }
    /// The mixer: three faders.
    pub fn mixer(p: &Painter, r: Rect, c: Color32) {
        for (x, y) in [(6.0, 14.0), (12.0, 8.0), (18.0, 12.0)] {
            poly(p, r, &[(x, 4.0), (x, 20.0)], c);
            poly(p, r, &[(x - 2.5, y), (x + 2.5, y)], c);
        }
    }
    /// The fretboard: strings across frets.
    pub fn fretboard(p: &Painter, r: Rect, c: Color32) {
        poly(p, r, &[(3.0, 6.0), (21.0, 6.0)], c);
        poly(p, r, &[(3.0, 18.0), (21.0, 18.0)], c);
        for x in [8.0, 14.0, 20.0] {
            poly(p, r, &[(x, 6.0), (x, 18.0)], c);
        }
        p.circle_filled(at(r, 11.0, 12.0), 1.8 * k(r), c);
    }
}

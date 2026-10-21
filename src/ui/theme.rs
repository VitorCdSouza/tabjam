//! fretdeck's palette and look (fretdeck/internal/ui/styles.go): a terminal background, brass for the accent, a warm
//! off white for text, flat controls in a monospace font. The controls the app draws itself live here: a toggle is a
//! tab with a bar under it, a button is a word that turns brass under the pointer, a knob is a hairline.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Pos2, Rect, Response, Sense,
    Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};

pub const BG: Color32 = Color32::from_rgb(0x23, 0x26, 0x27);
pub const ROW: Color32 = Color32::from_rgb(0x33, 0x2C, 0x23);
pub const FAINT: Color32 = Color32::from_rgb(0x5C, 0x53, 0x48);
pub const SUBTLE: Color32 = Color32::from_rgb(0xA2, 0x96, 0x8A);
pub const INK: Color32 = Color32::from_rgb(0xED, 0xE6, 0xD8);
pub const BRASS: Color32 = Color32::from_rgb(0xD9, 0xA4, 0x41);
pub const SAGE: Color32 = Color32::from_rgb(0x8F, 0xBF, 0x6F);
pub const RUST: Color32 = Color32::from_rgb(0xD9, 0x60, 0x3F);
pub const COPPER: Color32 = Color32::from_rgb(0xCF, 0x8B, 0x4C);

pub fn alpha(c: Color32, a: f32) -> Color32 {
    let a = a.clamp(0.0, 1.0);
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a * 255.0) as u8)
}

pub fn mono(size: f32) -> FontId {
    FontId::monospace(size)
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

// the system's file for a font, as fontconfig picks it.
fn font_file(pattern: &str) -> Option<Vec<u8>> {
    let out = std::process::Command::new("fc-match").args(["-f", "%{file}", pattern]).output().ok()?;
    std::fs::read(String::from_utf8(out.stdout).ok()?.trim()).ok()
}

pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let mut regular = vec![];
    let mut heavy = vec![];
    for (name, pattern, list) in [
        ("mono", "Noto Sans Mono", &mut regular),
        ("mono-bold", "Noto Sans Mono:bold", &mut heavy),
    ] {
        if let Some(data) = font_file(pattern) {
            fonts.font_data.insert(name.into(), FontData::from_owned(data).into());
            list.push(name.to_owned());
        }
    }
    // the symbols the mono font lacks (♩ ✓ ✗ ▸ ●) come from these, then from egui's own.
    let mut fallback = vec![];
    for (name, pattern) in [("sans", "Noto Sans"), ("symbols", "Noto Sans Symbols 2"), ("symbols1", "Noto Sans Symbols")] {
        if let Some(data) = font_file(pattern) {
            fonts.font_data.insert(name.into(), FontData::from_owned(data).into());
            fallback.push(name.to_owned());
        }
    }
    let defaults = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let chain = |first: &[String]| -> Vec<String> {
        first.iter().chain(&fallback).chain(&defaults).cloned().collect()
    };
    let regular_chain = chain(&regular);
    let bold_chain = chain(if heavy.is_empty() { &regular } else { &heavy });
    fonts.families.insert(FontFamily::Proportional, regular_chain.clone());
    fonts.families.insert(FontFamily::Monospace, regular_chain);
    fonts.families.insert(FontFamily::Name("bold".into()), bold_chain);
    ctx.set_fonts(fonts);

    ctx.all_styles_mut(|s| {
        s.text_styles.insert(egui::TextStyle::Body, mono(13.0));
        s.text_styles.insert(egui::TextStyle::Button, mono(13.0));
        s.text_styles.insert(egui::TextStyle::Monospace, mono(13.0));
        s.text_styles.insert(egui::TextStyle::Small, mono(11.0));
        s.text_styles.insert(egui::TextStyle::Heading, bold(16.0));
        s.spacing.item_spacing = vec2(8.0, 6.0);
        s.spacing.button_padding = vec2(6.0, 2.0);
        s.interaction.tooltip_delay = 0.4;
        let v = &mut s.visuals;
        *v = egui::Visuals::dark();
        v.panel_fill = BG;
        v.window_fill = BG;
        v.extreme_bg_color = BG;
        v.faint_bg_color = ROW;
        v.window_stroke = Stroke::new(1.0, FAINT);
        v.window_corner_radius = CornerRadius::ZERO;
        v.menu_corner_radius = CornerRadius::ZERO;
        v.popup_shadow = egui::Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(160) };
        v.selection.bg_fill = ROW;
        v.selection.stroke = Stroke::new(1.0, BRASS);
        v.hyperlink_color = BRASS;
        v.override_text_color = None;
        v.text_cursor.stroke = Stroke::new(1.5, BRASS);
        for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
            w.corner_radius = CornerRadius::ZERO;
            w.bg_fill = Color32::TRANSPARENT;
            w.weak_bg_fill = Color32::TRANSPARENT;
            w.bg_stroke = Stroke::NONE;
            w.expansion = 0.0;
        }
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, INK);
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, FAINT);
        v.widgets.inactive.fg_stroke = Stroke::new(1.0, INK);
        v.widgets.inactive.bg_stroke = Stroke::new(1.0, FAINT);
        v.widgets.hovered.fg_stroke = Stroke::new(1.0, INK);
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, BRASS);
        v.widgets.hovered.weak_bg_fill = ROW;
        v.widgets.active.fg_stroke = Stroke::new(1.0, BRASS);
        v.widgets.active.bg_stroke = Stroke::new(1.0, BRASS);
        v.widgets.active.weak_bg_fill = ROW;
        v.widgets.open.fg_stroke = Stroke::new(1.0, INK);
        v.widgets.open.bg_stroke = Stroke::new(1.0, BRASS);
        v.widgets.open.weak_bg_fill = ROW;
        // scroll bars as octo-hub draws them: a thin faint line that widens and lightens under the pointer.
        s.spacing.scroll = egui::style::ScrollStyle::thin();
        s.spacing.scroll.floating = true;
    });
}

pub fn text_width(ui: &Ui, text: &str, font: &FontId) -> f32 {
    ui.painter().layout_no_wrap(text.to_owned(), font.clone(), INK).size().x
}

pub fn text_width_painter(painter: &egui::Painter, text: &str, font: &FontId) -> f32 {
    painter.layout_no_wrap(text.to_owned(), font.clone(), INK).size().x
}

/// A word to click: subtle, brass under the pointer, no box; `primary` is brass and bold; disabled is faint.
pub fn word(ui: &mut Ui, label: &str, primary: bool, enabled: bool) -> Response {
    let font = if primary { bold(13.0) } else { mono(13.0) };
    let size = vec2(text_width(ui, label, &font) + 12.0, 22.0);
    let (rect, response) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    let color = if !enabled {
        FAINT
    } else if response.hovered() || primary {
        BRASS
    } else {
        SUBTLE
    };
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, label, font, color);
    if enabled { response.on_hover_cursor(egui::CursorIcon::PointingHand) } else { response }
}

/// A toggle is a tab: a thin faint bar under it, the thick brass one and bold text when on.
pub fn tab(ui: &mut Ui, label: &str, on: bool, enabled: bool) -> Response {
    let font = if on { bold(13.0) } else { mono(13.0) };
    let size = vec2(text_width(ui, label, &bold(13.0)) + 16.0, 24.0);
    let (rect, response) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    let color = if !enabled {
        FAINT
    } else if on || response.hovered() {
        INK
    } else {
        SUBTLE
    };
    ui.painter().text(rect.center() - vec2(0.0, 1.0), Align2::CENTER_CENTER, label, font, color);
    let (bar, thick) = if on && enabled { (BRASS, 2.0) } else { (FAINT, 1.0) };
    ui.painter().rect_filled(Rect::from_min_max(pos2(rect.left(), rect.bottom() - thick), rect.max), 0.0, bar);
    response
}

/// An on/off written as a word behind a dot, brass when on: a pedal block's switch, "tuning automático".
pub fn flag(ui: &mut Ui, label_on: &str, label_off: &str, on: bool, enabled: bool) -> Response {
    let label = if on { label_on } else { label_off };
    let font = mono(13.0);
    let size = vec2(text_width(ui, label, &font) + 8.0, 22.0);
    let (rect, response) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    let color = if !enabled {
        FAINT
    } else if on {
        BRASS
    } else if response.hovered() {
        INK
    } else {
        FAINT
    };
    ui.painter().text(rect.left_center() + vec2(4.0, 0.0), Align2::LEFT_CENTER, label, font, color);
    response
}

/// A flat line icon button, its rounded row band under the pointer; `paint` draws in the given color.
pub fn icon(ui: &mut Ui, size: Vec2, on: bool, paint: impl FnOnce(&egui::Painter, Rect, Color32)) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, 6.0, ROW);
    }
    let color = if on {
        BRASS
    } else if response.hovered() {
        INK
    } else {
        SUBTLE
    };
    paint(ui.painter(), rect, color);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A knob is a hairline with brass up to its value and a small brass thumb; returns true when dragged to a new
/// value.
pub fn knob(ui: &mut Ui, width: f32, value: &mut i32, min: i32, max: i32, enabled: bool) -> Response {
    let (rect, mut response) = ui.allocate_exact_size(vec2(width, 20.0), if enabled { Sense::click_and_drag() } else { Sense::hover() });
    let span = (max - min).max(1) as f32;
    let track = rect.shrink2(vec2(4.0, 0.0));
    if enabled
        && (response.dragged() || response.clicked())
        && let Some(p) = response.interact_pointer_pos()
    {
        let k = ((p.x - track.left()) / track.width()).clamp(0.0, 1.0);
        let v = min + (k * span).round() as i32;
        if v != *value {
            *value = v;
            response.mark_changed();
        }
    }
    let k = ((*value - min) as f32 / span).clamp(0.0, 1.0);
    let x = track.left() + k * track.width();
    let y = rect.center().y;
    let p = ui.painter();
    p.line_segment([pos2(track.left(), y), pos2(track.right(), y)], Stroke::new(2.0, if enabled { FAINT } else { ROW }));
    p.line_segment([pos2(track.left(), y), pos2(x, y)], Stroke::new(2.0, if enabled { BRASS } else { FAINT }));
    let thumb = if !enabled {
        FAINT
    } else if response.hovered() || response.dragged() {
        INK
    } else {
        BRASS
    };
    p.rect_filled(Rect::from_center_size(pos2(x, y), vec2(8.0, 14.0)), 1.0, thumb);
    response
}

/// The thin seek bar of the player bar: ink up to the position (brass under the pointer) and a round thumb. Gives
/// back the fraction the user put it at, while held.
pub fn seek_bar(ui: &mut Ui, width: f32, fraction: f32, enabled: bool) -> (Response, Option<f32>) {
    let (rect, response) = ui.allocate_exact_size(vec2(width, 18.0), if enabled { Sense::click_and_drag() } else { Sense::hover() });
    let mut picked = None;
    if enabled
        && (response.dragged() || response.clicked())
        && let Some(p) = response.interact_pointer_pos()
    {
        picked = Some(((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0));
    }
    let k = picked.unwrap_or(fraction).clamp(0.0, 1.0);
    let y = rect.center().y;
    let x = rect.left() + k * rect.width();
    let p = ui.painter();
    p.rect_filled(Rect::from_min_max(pos2(rect.left(), y - 1.5), pos2(rect.right(), y + 1.5)), 1.5, ROW);
    let hot = response.hovered() || response.dragged();
    if enabled {
        p.rect_filled(Rect::from_min_max(pos2(rect.left(), y - 1.5), pos2(x, y + 1.5)), 1.5, if hot { BRASS } else { INK });
        if hot {
            p.circle_filled(pos2(x, y), 5.5, if response.dragged() { BRASS } else { INK });
        }
    }
    (response, picked)
}

/// A thin bar from 0 to 1 on the row band, as a level meter.
pub fn level(ui: &mut Ui, width: f32, value: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 18.0), Sense::hover());
    let bar = Rect::from_center_size(rect.center(), vec2(width, 3.0));
    ui.painter().rect_filled(bar, 0.0, ROW);
    ui.painter().rect_filled(Rect::from_min_size(bar.min, vec2(width * value.clamp(0.0, 1.0), 3.0)), 0.0, color);
}

/// The small caps title a section opens with.
pub fn head(ui: &mut Ui, text: &str) {
    ui.label(egui::RichText::new(text).font(mono(12.0)).color(BRASS).extra_letter_spacing(0.5));
}

pub fn faint(ui: &mut Ui, text: impl Into<String>) -> Response {
    ui.label(egui::RichText::new(text.into()).color(FAINT))
}

/// A picker: its value and a caret over a faint line, the list opening on the background.
pub fn combo<T: PartialEq + Clone>(
    ui: &mut Ui,
    id: &str,
    width: f32,
    selected: &mut T,
    options: &[(T, String)],
) -> bool {
    let shown = options.iter().find(|o| o.0 == *selected).map(|o| o.1.clone()).unwrap_or_default();
    let mut changed = false;
    let before = selected.clone();
    egui::ComboBox::from_id_salt(id).width(width).selected_text(shown).show_ui(ui, |ui| {
        for (value, label) in options {
            if ui.selectable_label(*value == before, label).clicked() && *value != before {
                *selected = value.clone();
                changed = true;
            }
        }
    });
    changed
}

// the drawn shapes of the player bar and the drawers, in a box of their own size.
pub fn triangle(p: &egui::Painter, center: Pos2, w: f32, h: f32, color: Color32) {
    // the triangle sits 1px right so it looks centered.
    let c = center + vec2(1.0, 0.0);
    p.add(egui::Shape::convex_polygon(
        vec![pos2(c.x - w / 2.0, c.y - h / 2.0), pos2(c.x + w / 2.0, c.y), pos2(c.x - w / 2.0, c.y + h / 2.0)],
        color,
        Stroke::NONE,
    ));
}

pub fn pause_bars(p: &egui::Painter, center: Pos2, w: f32, h: f32, color: Color32) {
    let bar = w * 0.35;
    p.rect_filled(Rect::from_min_size(pos2(center.x - w / 2.0, center.y - h / 2.0), vec2(bar, h)), 0.0, color);
    p.rect_filled(Rect::from_min_size(pos2(center.x + w / 2.0 - bar, center.y - h / 2.0), vec2(bar, h)), 0.0, color);
}

pub fn chevron(p: &egui::Painter, center: Pos2, up: bool, color: Color32) {
    let (dy, s) = (if up { -2.0 } else { 2.0 }, Stroke::new(1.5, color));
    p.line_segment([pos2(center.x - 4.0, center.y - dy), pos2(center.x, center.y + dy)], s);
    p.line_segment([pos2(center.x, center.y + dy), pos2(center.x + 4.0, center.y - dy)], s);
}

pub fn cross(p: &egui::Painter, center: Pos2, r: f32, color: Color32) {
    let s = Stroke::new(1.5, color);
    p.line_segment([center + vec2(-r, -r), center + vec2(r, r)], s);
    p.line_segment([center + vec2(r, -r), center + vec2(-r, r)], s);
}

// the tabs on the lines around the sheet that pull the drawers open: `hanging` hangs from its line (the top bar's),
// else it stands on it (the player bar's).
pub fn handle(ui: &mut Ui, at: Pos2, hanging: bool, arrow_up: bool) -> Response {
    let rect = Rect::from_min_size(at, vec2(44.0, 14.0));
    let response = ui.interact(rect, ui.id().with(("handle", hanging)), Sense::click());
    let p = ui.painter();
    let radius = if hanging { CornerRadius { nw: 0, ne: 0, sw: 6, se: 6 } } else { CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 } };
    let hot = response.hovered();
    p.rect_filled(rect, radius, if hot { ROW } else { BG });
    p.rect_stroke(rect, radius, Stroke::new(1.0, if hot { BRASS } else { FAINT }), StrokeKind::Inside);
    // the side on the line stays open.
    let edge = if hanging { rect.top() } else { rect.bottom() };
    p.line_segment([pos2(rect.left() + 1.0, edge), pos2(rect.right() - 1.0, edge)], Stroke::new(1.5, BG));
    chevron(p, rect.center(), arrow_up, SUBTLE);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

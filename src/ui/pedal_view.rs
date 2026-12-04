//! The pedal panel's drawing (docs/ui-handoff.md §7, §7.1): the 440 column on the right, with a header of 64, a
//! scrolling body and a footer of 68. The grid of presets, the effect chain and the sliders are painted on the
//! tokens of `crate::theme`; buttons, switches and icons come from `widgets`.

use eframe::egui::{
    self, Align, Align2, Color32, FontId, Layout, Margin, Painter, Pos2, Rect, Response, RichText, Sense, Stroke,
    StrokeKind, Ui, UiBuilder, pos2, text::LayoutJob, vec2,
};

use super::{PedalPanel, TONE_SLOT, TabTone, is_on, on_default};
use crate::pedal::preset::{self, BLOCKS, Block, Control, Preset};
use crate::pedal::tankg::{PRESET_COUNT, from_table};
use crate::pedal::tone::{ToneRequest, amp_name, ir_name};
use crate::theme::{color::*, font, radius, size, text};
use crate::ui::widgets::{self, icon};

// the one loose colour the handoff spells out: the dot of a sounding preset with unsaved changes (§7).
const CHANGED_DOT: Color32 = Color32::from_rgb(0xC2, 0x41, 0x0C);
const PAD_X: f32 = 20.0;
const GAP: f32 = 18.0;
const ROW_GAP: f32 = 8.0;

const TUNING_TEXT: &str = "Ligado, o pedal fica no 9D com o timbre que a IA fez para a aba ativa, no mesmo volume do preset \
                           anterior. Escolher outro preset desliga; escolher o 9D liga.";
const LOCK_TEXT: &str = "O 9D é do tuning automático: só leitura. Para mexer, copie para outro preset e ajuste lá.";
const OFF_TEXT: &str =
    "Ligue a Tank-G no USB. O TabJam conecta sozinho quando ela aparecer; a tablatura e o playback continuam funcionando.";

/// What only the panel's drawing keeps: the preset picked in the grid, the confirmation shown, the effect open.
pub struct ViewState {
    pub selected: Option<usize>,
    pub confirm: Option<Confirm>,
    pub block: usize,
    pub copy_focus: bool,
    pub restore_shown: bool,
    // a cell was clicked since the sounding preset last changed: the selection stays where the user put it.
    pub picked: bool,
    pub last_sounding: Option<usize>,
}

impl Default for ViewState {
    // the editor opens on AMP, the block a tone mostly lives in.
    fn default() -> Self {
        ViewState { selected: None, confirm: None, block: 1, copy_focus: false, restore_shown: false, picked: false, last_sounding: None }
    }
}

/// An inline confirmation (§7.1), in place of the action it confirms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Confirm {
    /// The sound of the first preset stored in the second.
    SaveTo(usize, usize),
    /// 9D copied to the preset.
    Copy(usize),
}

// what the drawing reads from the shared state, taken once per frame.
struct Snap {
    connected: Option<(String, String)>,
    connecting: bool,
    sounding: Option<usize>,
    bypassed: bool,
    busy: bool,
    live: Option<Preset>,
    table: Option<Vec<u8>>,
    dirty: bool,
    can_edit: bool,
    editable: bool,
    auto: bool,
    auto_sounding: bool,
    in_9d: Option<ToneRequest>,
    active: Option<ToneRequest>,
    playing: bool,
    note: String,
    restore: Option<(String, Vec<usize>)>,
}

impl super::super::App {
    /// The pedal panel on the right (§7): it gets the whole column.
    pub(in crate::ui) fn pedal_side(&mut self, ui: &mut Ui) {
        let rect = ui.max_rect();
        let close = self.pedal.as_mut().is_some_and(|panel| panel.ui(ui, rect));
        if close {
            self.show_pedal(false);
        }
    }
}

impl PedalPanel {
    fn snap(&self) -> Snap {
        let sh = self.sh();
        Snap {
            connected: sh.connected.clone(),
            connecting: sh.connecting,
            sounding: sh.sounding,
            bypassed: sh.bypassed,
            busy: sh.busy,
            live: sh.live.clone(),
            table: sh.table.clone(),
            dirty: sh.dirty(),
            can_edit: sh.can_edit(),
            editable: sh.can_edit_preset(),
            auto: sh.tone_slot.auto,
            auto_sounding: sh.auto_sounding(),
            in_9d: sh.in_9d.clone(),
            active: sh.active.clone(),
            playing: sh.audio_playing,
            note: sh.note.clone(),
            restore: sh.restore.as_ref().map(|r| (r.name.clone(), r.slots.clone())),
        }
    }

    /// The panel in `rect`; true when its close button was clicked.
    pub fn ui(&mut self, ui: &mut Ui, rect: Rect) -> bool {
        let s = self.snap();
        // a confirmation outlives nothing it was about.
        match self.view.confirm {
            Some(Confirm::SaveTo(from, _)) if s.sounding != Some(from) => self.view.confirm = None,
            Some(Confirm::Copy(_)) if s.sounding != Some(TONE_SLOT) => self.view.confirm = None,
            _ => {}
        }
        // the selection follows the preset sounding until a cell is clicked, and again once the pedal moves on its
        // own (footswitch, a load): an old pick never stays as the silent target of "Salvar em…" or "Copiar 9D para…".
        if s.sounding != self.view.last_sounding {
            self.view.last_sounding = s.sounding;
            self.view.picked = false;
        }
        if !self.view.picked || self.view.selected.is_none() {
            self.view.selected = s.sounding;
        }
        let header = Rect::from_min_size(rect.min, vec2(rect.width(), size::PEDAL_HEADER_H));
        let footer = Rect::from_min_max(pos2(rect.left(), rect.bottom() - size::PEDAL_FOOTER_H), rect.max);
        let body = Rect::from_min_max(header.left_bottom(), footer.right_top());
        let close = self.header(ui, header, &s);
        if s.connected.is_none() {
            self.empty_state(ui, body, &s);
        } else {
            self.body(ui, body, &s);
        }
        self.footer(ui, footer, &s);
        let p = ui.painter();
        p.hline(rect.x_range(), header.bottom() - 0.5, Stroke::new(1.0, LINE_FAINT));
        p.hline(rect.x_range(), footer.top() + 0.5, Stroke::new(1.0, LINE_FAINT));
        close
    }

    // "Pedaleira", the device line and the close button.
    fn header(&mut self, ui: &mut Ui, r: Rect, s: &Snap) -> bool {
        let p = ui.painter();
        p.text(pos2(r.left() + PAD_X, r.top() + 9.0), Align2::LEFT_TOP, "Pedaleira", text::heading(), TEXT_1);
        let (dot, line) = match &s.connected {
            Some((version, port)) => (HIT, device_line(version, port)),
            None => (TEXT_OFF, "Desconectada".to_owned()),
        };
        let y = r.top() + 45.0;
        p.circle_filled(pos2(r.left() + PAD_X + 4.0, y), 4.0, dot);
        p.text(pos2(r.left() + PAD_X + 14.0, y), Align2::LEFT_CENTER, line, text::label(), TEXT_2);
        let close = Rect::from_center_size(pos2(r.right() - 12.0 - 22.0, r.center().y), vec2(44.0, 44.0));
        let mut child = ui.new_child(UiBuilder::new().max_rect(close));
        widgets::icon_button(&mut child, icon::close, 44.0, false).on_hover_text("Fechar (P)").clicked()
    }

    fn footer(&mut self, ui: &mut Ui, r: Rect, s: &Snap) {
        ui.painter().text(pos2(r.left() + PAD_X, r.center().y), Align2::LEFT_CENTER, "Backup dos 36 presets", text::label(), TEXT_2);
        let inner = Rect::from_min_max(pos2(r.left() + PAD_X, r.top()), pos2(r.right() - PAD_X, r.bottom()));
        let mut child = ui.new_child(UiBuilder::new().max_rect(inner).layout(Layout::right_to_left(Align::Center)));
        child.spacing_mut().item_spacing.x = 8.0;
        let enabled = s.connected.is_some() && !s.busy;
        if widgets::secondary_button(&mut child, "Restaurar", 40.0, enabled)
            .on_hover_text("Grava de volta, de um backup, os presets que estiverem diferentes (o 9D fica de fora)")
            .clicked()
        {
            self.pick_restore();
        }
        if widgets::secondary_button(&mut child, "Exportar", 40.0, enabled)
            .on_hover_text("Grava os 36 presets num arquivo .bin (758 bytes)")
            .clicked()
        {
            self.backup();
        }
    }

    // §7 "Desconectada": the body becomes an empty state.
    fn empty_state(&mut self, ui: &mut Ui, r: Rect, s: &Snap) {
        let inner = r.shrink2(vec2(40.0, 0.0));
        let mut child = ui.new_child(UiBuilder::new().max_rect(inner).layout(Layout::top_down(Align::Center)));
        let ui = &mut child;
        ui.add_space(((r.height() - 300.0) / 2.0).max(24.0));
        let (icon_rect, _) = ui.allocate_exact_size(vec2(64.0, 64.0), Sense::hover());
        icon::pedal_off(ui.painter(), icon_rect, TEXT_OFF);
        ui.add_space(16.0);
        ui.label(RichText::new("Pedaleira desconectada").font(text::title()).color(TEXT_1));
        ui.add_space(8.0);
        let mut job = LayoutJob::simple(OFF_TEXT.into(), font::ui(16.0), TEXT_2, inner.width());
        job.halign = Align::Center;
        ui.label(job);
        ui.add_space(24.0);
        let label = if s.connecting { "Procurando…" } else { "Procurar de novo" };
        if widgets::primary_button(ui, label, !s.connecting).clicked() {
            self.connect(false);
        }
    }

    fn body(&mut self, ui: &mut Ui, r: Rect, s: &Snap) {
        let mut child = ui.new_child(UiBuilder::new().max_rect(r).layout(Layout::top_down(Align::Min)));
        egui::ScrollArea::vertical().id_salt("pedal-body").auto_shrink([false, false]).show(&mut child, |ui| {
            egui::Frame::new().inner_margin(Margin { left: 20, right: 20, top: 18, bottom: 18 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing = vec2(8.0, ROW_GAP);
                self.now_card(ui, s);
                ui.add_space(GAP - ROW_GAP);
                self.presets(ui, s);
                ui.add_space(GAP - ROW_GAP);
                self.effects(ui, s);
                ui.add_space(GAP - ROW_GAP);
                self.tuning_card(ui, s);
                if let Some((name, slots)) = &s.restore {
                    ui.add_space(GAP - ROW_GAP);
                    self.restore_card(ui, name, slots);
                } else {
                    self.view.restore_shown = false;
                }
            });
        });
    }

    // ------------------------------------------------------------------ "Tocando agora"

    fn now_card(&mut self, ui: &mut Ui, s: &Snap) {
        widgets::card_frame().inner_margin(Margin { left: 16, right: 16, top: 14, bottom: 14 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let name = s.sounding.map(preset::name).unwrap_or_else(|| "—".into());
            let big = ui.painter().layout_no_wrap(name, text::display_xl(), TEXT_1);
            // the condensed figures sit high in their line: the state row tucks under the glyphs, not the line.
            let glyphs = big.size().y * 0.78;
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 16.0 + glyphs + 26.0), Sense::hover());
            let p = ui.painter();
            widgets::overline(p, rect.left_top(), Align2::LEFT_TOP, "Tocando agora", TEXT_3);
            let color = if s.bypassed { TEXT_OFF } else { TEXT_1 };
            let at = pos2(rect.left() - 2.0, rect.top() + 12.0);
            let width = big.size().x;
            p.galley(at, big, color);
            if s.bypassed {
                let y = at.y + glyphs * 0.62;
                p.hline(at.x..=at.x + width + 2.0, y, Stroke::new(4.0, TEXT_OFF));
            }
            let (dot, label, label_color) = self.state_line(s);
            let y = rect.bottom() - 10.0;
            p.circle_filled(pos2(rect.left() + 4.5, y), 4.5, dot);
            let label = widgets::elide(p, &label, &font::ui_semibold(15.0), rect.width() - 20.0);
            p.text(pos2(rect.left() + 16.0, y), Align2::LEFT_CENTER, label, font::ui_semibold(15.0), label_color);

            // Bypass, on the right: a 56 × 32 switch with its caption under it.
            let sw = Rect::from_min_size(pos2(rect.right() - size::SWITCH[0], rect.top() + 20.0), vec2(size::SWITCH[0], size::SWITCH[1]));
            let mut child = ui.new_child(UiBuilder::new().max_rect(sw));
            let response = widgets::switch(&mut child, s.bypassed, false, s.can_edit);
            if response.on_hover_text("Bypass (B): som limpo; ao desligar, o preset volta como está salvo").clicked() {
                self.toggle_bypass();
            }
            ui.painter().text(pos2(sw.center().x, sw.bottom() + 10.0), Align2::CENTER_CENTER, "Bypass", text::caption(), TEXT_2);

            if s.dirty {
                ui.add_space(4.0);
                let half = (ui.available_width() - 8.0) / 2.0;
                ui.horizontal(|ui| {
                    let slot = s.sounding.unwrap_or(0);
                    if primary(ui, &format!("Salvar em {}", preset::name(slot)), half, s.editable).clicked() {
                        self.save_to(slot);
                    }
                    if widgets::secondary_button_wide(ui, "Descartar mudanças", half, 44.0, s.can_edit).clicked() {
                        self.discard();
                    }
                });
            }
        });
    }

    // the hero's dot and text (§7, §7.1).
    fn state_line(&self, s: &Snap) -> (Color32, String, Color32) {
        if s.bypassed {
            (TEXT_3, "Bypass: som limpo".into(), TEXT_2)
        } else if s.auto_sounding {
            let song = s.in_9d.as_ref().or(s.active.as_ref()).map(|r| r.title.clone());
            (HIT, song.map(|t| format!("Automático · {t}")).unwrap_or_else(|| "Automático".into()), TEXT_1)
        } else if s.sounding == Some(TONE_SLOT) {
            (TEXT_3, "Reservado ao tuning automático".into(), TEXT_2)
        } else if s.sounding.is_none() {
            (TEXT_3, "Preset não identificado: escolha um na grade".into(), TEXT_2)
        } else if s.dirty {
            (WARN, "Alterado, não salvo".into(), WARN_TEXT)
        } else {
            (HIT, "Salvo".into(), TEXT_1)
        }
    }

    // ------------------------------------------------------------------ the 36 presets

    fn presets(&mut self, ui: &mut Ui, s: &Snap) {
        let w = ui.available_width();
        let (head, _) = ui.allocate_exact_size(vec2(w, 18.0), Sense::hover());
        let p = ui.painter();
        widgets::overline(p, head.left_center(), Align2::LEFT_CENTER, "Presets", TEXT_3);
        legend(p, head.right_center());

        let cw = (w - 8.0 * 5.0) / 9.0;
        let (grid, _) = ui.allocate_exact_size(vec2(w, 4.0 * 40.0 + 3.0 * 5.0), Sense::hover());
        if self.view.copy_focus {
            ui.scroll_to_rect(grid.expand(60.0), Some(Align::Center));
            self.view.copy_focus = false;
        }
        let enabled = !s.busy;
        for slot in 0..PRESET_COUNT {
            let cell = Rect::from_min_size(grid.min + vec2((slot / 4) as f32 * (cw + 5.0), (slot % 4) as f32 * 45.0), vec2(cw, 40.0));
            let sense = if enabled { Sense::click() } else { Sense::hover() };
            let response = ui.interact(cell, ui.make_persistent_id(("pedal-preset", slot)), sense);
            if response.double_clicked() {
                self.view.selected = Some(slot);
                self.view.confirm = None;
                self.choose(slot);
            } else if response.clicked() {
                self.view.selected = Some(slot);
                self.view.picked = true;
                self.view.confirm = None;
            }
            let hover = if slot == TONE_SLOT {
                "9D: o timbre automático da aba ativa. Duplo clique liga o tuning automático."
            } else {
                "Clique seleciona; duplo clique troca para ele."
            };
            response.on_hover_text(format!("{} · {hover}", preset::name(slot)));
            self.paint_cell(ui.painter(), cell, slot, s, ui.rect_contains_pointer(cell) && enabled);
        }

        // the actions on the selected preset, with the target written; none when it is the one sounding.
        let Some(sel) = self.view.selected.filter(|&sel| Some(sel) != s.sounding) else { return };
        match self.view.confirm {
            Some(Confirm::SaveTo(from, to)) => {
                let title = format!("Salvar {} em {}?", preset::name(from), preset::name(to));
                let body = format!("O que está no {} hoje será substituído.", preset::name(to));
                match confirm_card(ui, &title, &body, &format!("Substituir {}", preset::name(to))) {
                    Some(true) => {
                        self.view.confirm = None;
                        self.save_to(to);
                    }
                    Some(false) => self.view.confirm = None,
                    None => {}
                }
            }
            Some(Confirm::Copy(to)) => {
                let title = format!("Copiar 9D para {}?", preset::name(to));
                let body = format!(
                    "O que está no {} hoje será substituído. Depois o pedal vai para o {} e o tuning automático desliga.",
                    preset::name(to),
                    preset::name(to)
                );
                match confirm_card(ui, &title, &body, &format!("Substituir {}", preset::name(to))) {
                    Some(true) => {
                        self.view.confirm = None;
                        self.copy_tone_slot(to);
                    }
                    Some(false) => self.view.confirm = None,
                    None => {}
                }
            }
            None => self.actions(ui, sel, s),
        }
    }

    fn paint_cell(&self, p: &Painter, cell: Rect, slot: usize, s: &Snap, hovered: bool) {
        let sounding = s.sounding == Some(slot);
        let selected = self.view.selected == Some(slot);
        let (fill, stroke, fg) = if sounding {
            (if s.bypassed { TEXT_OFF } else { ACCENT }, Stroke::NONE, ON_ACCENT)
        } else if selected {
            (BG_3, Stroke::new(2.0, ACCENT), TEXT_1)
        } else if hovered {
            (BG_3, Stroke::new(1.0, LINE_STRONG), TEXT_1)
        } else {
            (BG_2, Stroke::new(1.0, LINE), TEXT_2)
        };
        p.rect(cell, 7, fill, stroke, StrokeKind::Inside);
        let tagged = slot == TONE_SLOT;
        let label_at = cell.center() + vec2(0.0, if tagged { 5.0 } else { 1.0 });
        p.text(label_at, Align2::CENTER_CENTER, preset::name(slot), font::display(17.0), fg);
        if sounding && s.dirty {
            p.circle_filled(cell.left_top() + vec2(7.0, 7.0), 3.0, CHANGED_DOT);
        }
        if tagged {
            ia_tag(p, cell.right_top() + vec2(-3.0, 3.0), Align2::RIGHT_TOP);
        }
    }

    fn actions(&mut self, ui: &mut Ui, sel: usize, s: &Snap) {
        let half = (ui.available_width() - 8.0) / 2.0;
        ui.horizontal(|ui| {
            let go = widgets::secondary_button_wide(ui, &format!("Trocar para {}", preset::name(sel)), half, 44.0, !s.busy);
            if go.clicked() {
                self.choose(sel);
            }
            let target = s.table.as_ref().map(|t| from_table(t, sel));
            if s.sounding == Some(TONE_SLOT) {
                let ok = s.can_edit && !s.bypassed && s.live.is_some();
                if widgets::secondary_button_wide(ui, &format!("Copiar 9D para {}", preset::name(sel)), half, 44.0, ok).clicked() {
                    if target.is_some() && target == s.live {
                        self.copy_tone_slot(sel);
                    } else {
                        self.view.confirm = Some(Confirm::Copy(sel));
                    }
                }
                return;
            }
            let from = s.sounding.map(preset::name).unwrap_or_else(|| "—".into());
            let ok = s.editable && sel != TONE_SLOT;
            let response = widgets::secondary_button_wide(ui, &format!("Salvar {from} em {}", preset::name(sel)), half, 44.0, ok);
            let response = if sel == TONE_SLOT {
                response.on_hover_text("O 9D é do tuning automático: não é alvo de “Salvar em…”.")
            } else {
                response
            };
            if response.clicked()
                && let Some(from) = s.sounding
            {
                self.view.confirm = Some(Confirm::SaveTo(from, sel));
            }
        });
    }

    // ------------------------------------------------------------------ the effect chain and its editor

    fn effects(&mut self, ui: &mut Ui, s: &Snap) {
        let w = ui.available_width();
        let (head, _) = ui.allocate_exact_size(vec2(w, 18.0), Sense::hover());
        widgets::overline(ui.painter(), head.left_center(), Align2::LEFT_CENTER, "Cadeia de efeitos", TEXT_3);
        ui.scope(|ui| {
            // bypass: the chain and the editor fade (§7).
            if s.bypassed {
                ui.multiply_opacity(0.4);
            }
            let cw = (w - 5.0 * 6.0) / 6.0;
            let (row, _) = ui.allocate_exact_size(vec2(w, 54.0), Sense::hover());
            for (i, block) in BLOCKS.iter().enumerate() {
                let cell = Rect::from_min_size(row.min + vec2(i as f32 * (cw + 6.0), 0.0), vec2(cw, 54.0));
                let response = ui.interact(cell, ui.make_persistent_id(("pedal-block", i)), Sense::click());
                if response.clicked() {
                    self.view.block = i;
                }
                let on = s.live.as_ref().is_some_and(|l| is_on(block, l));
                let selected = self.view.block == i;
                let (fill, stroke) = if selected {
                    (BG_3, Stroke::new(2.0, ACCENT))
                } else if response.hovered() {
                    (BG_3, Stroke::new(1.0, LINE_STRONG))
                } else {
                    (BG_2, Stroke::new(1.0, LINE))
                };
                let p = ui.painter();
                p.rect(cell, radius::SM, fill, stroke, StrokeKind::Inside);
                p.text(cell.center() - vec2(0.0, 8.0), Align2::CENTER_CENTER, block.name, font::display(17.0), if on { TEXT_1 } else { TEXT_3 });
                let (status, color) = if on { ("ligado", HIT) } else { ("desligado", TEXT_3) };
                p.text(cell.center() + vec2(0.0, 13.0), Align2::CENTER_CENTER, status, font::ui_semibold(12.0), color);
            }
            ui.add_space(4.0);
            self.editor(ui, s);
        });
    }

    fn editor(&mut self, ui: &mut Ui, s: &Snap) {
        let block = &BLOCKS[self.view.block.min(BLOCKS.len() - 1)];
        let locked = s.sounding == Some(TONE_SLOT);
        egui::Frame::new()
            .fill(BG_2)
            .corner_radius(radius::LG)
            .inner_margin(Margin { left: 16, right: 16, top: 14, bottom: 14 })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                if locked {
                    lock_notice(ui);
                    ui.add_space(4.0);
                }
                let Some(live) = s.live.clone() else {
                    ui.label(RichText::new("Carregue um preset para ver os valores.").font(text::label()).color(TEXT_3));
                    return;
                };
                ui.scope(|ui| {
                    // 9D shows its values and takes no edits (§7.1).
                    if locked {
                        ui.multiply_opacity(0.5);
                    }
                    let enabled = s.editable;
                    let on = is_on(block, &live);
                    let model = model_control(block);
                    ui.horizontal(|ui| {
                        ui.set_min_height(44.0);
                        ui.label(RichText::new(block.name).font(font::display(20.0)).color(TEXT_1));
                        if let Some(control) = model {
                            ui.add_space(4.0);
                            self.model_combo(ui, block, control, &live, enabled);
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if widgets::switch(ui, on, true, enabled).clicked() {
                                self.switch(block, !on);
                            }
                        });
                    });
                    for control in block.controls.iter().filter(|c| model.is_none_or(|m| !std::ptr::eq(*c, m))) {
                        self.slider_row(ui, control, &live, enabled);
                    }
                });
            });
    }

    fn model_combo(&self, ui: &mut Ui, block: &Block, control: &'static Control, live: &Preset, enabled: bool) {
        let mut shown = control.shown(live);
        // CAB's IR is 0 while the block is off: show the one it comes back with.
        if shown == 0 && control.min > 0 {
            shown = self.remembered(control);
        }
        let active = !(on_default(control.offset).is_some() && live[control.offset] == 0);
        ui.add_enabled_ui(enabled && active, |ui| {
            egui::ComboBox::from_id_salt(("pedal-model", block.name))
                .width(200.0)
                .selected_text(RichText::new(model_name(block, control, shown)).font(text::label()))
                .show_ui(ui, |ui| {
                    for n in control.min..=control.max {
                        if ui.selectable_label(n == shown, model_name(block, control, n)).clicked() {
                            self.set_control(control, n);
                        }
                    }
                });
        });
    }

    fn remembered(&self, control: &Control) -> i32 {
        self.sh().remembered.get(&control.offset).copied().or(on_default(control.offset)).unwrap_or(1) as i32
    }

    // one 26-high row: label of 72, a 6 px rail with a 20 px thumb, the value on the right; sent live.
    fn slider_row(&self, ui: &mut Ui, control: &'static Control, live: &Preset, enabled: bool) {
        let w = ui.available_width();
        let (row, _) = ui.allocate_exact_size(vec2(w, 26.0), Sense::hover());
        // GATE's threshold does nothing while the gate is off: it shows the value it comes back with.
        let active = !(on_default(control.offset).is_some() && live[control.offset] == 0);
        let mut shown = control.shown(live);
        if !active {
            shown = self.remembered(control);
        }
        let max = control.max.max(shown);
        let label = control_label(control.label);
        let label_w = widgets::text_width(ui.painter(), label, &font::ui(15.0)).max(72.0);
        let rail = Rect::from_min_max(pos2(row.left() + label_w + 10.0, row.center().y - 3.0), pos2(row.right() - 40.0, row.center().y + 3.0));
        let can = enabled && active;
        let hit = Rect::from_min_max(pos2(rail.left() - 10.0, row.top()), pos2(rail.right() + 10.0, row.bottom()));
        let response = ui.interact(hit, ui.make_persistent_id(("pedal-slider", control.offset)), if can { Sense::click_and_drag() } else { Sense::hover() });
        if can
            && (response.dragged() || response.clicked())
            && let Some(x) = response.interact_pointer_pos().map(|p| p.x)
        {
            let t = ((x - rail.left()) / rail.width()).clamp(0.0, 1.0);
            let value = control.min + (t * (max - control.min) as f32).round() as i32;
            if value != shown {
                self.set_control(control, value);
                shown = value;
            }
        }
        let t = if max > control.min { (shown - control.min) as f32 / (max - control.min) as f32 } else { 0.0 };
        let x = egui::lerp(rail.left()..=rail.right(), t);
        let p = ui.painter();
        let (fill, thumb, value_color) = if active { (ACCENT, TEXT_1, TEXT_1) } else { (LINE_STRONG, LINE_STRONG, TEXT_OFF) };
        p.text(row.left_center(), Align2::LEFT_CENTER, label, font::ui(15.0), if active { TEXT_2 } else { TEXT_OFF });
        p.rect_filled(rail, radius::PILL, LINE);
        p.rect_filled(Rect::from_min_max(rail.min, pos2(x, rail.bottom())), radius::PILL, fill);
        let center = pos2(x, rail.center().y);
        if can && response.dragged() {
            p.circle_stroke(center, 14.0, Stroke::new(8.0, with_alpha(ACCENT, 0.3)));
            p.circle_filled(center, 10.0, ACCENT);
        } else {
            if can && response.hovered() {
                p.circle_stroke(center, 13.0, Stroke::new(6.0, with_alpha(ACCENT, 0.25)));
            }
            p.circle_filled(center, 10.0, thumb);
        }
        p.text(row.right_center(), Align2::RIGHT_CENTER, shown.to_string(), font::mono_bold(15.0), value_color);
    }

    // ------------------------------------------------------------------ tuning automático

    fn tuning_card(&mut self, ui: &mut Ui, s: &Snap) {
        egui::Frame::new()
            .stroke(Stroke::new(1.0, LINE))
            .corner_radius(radius::LG)
            .inner_margin(Margin { left: 16, right: 16, top: 14, bottom: 14 })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Tuning automático").font(font::ui_semibold(16.0)).color(TEXT_1));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::switch(ui, s.auto, true, true).clicked() {
                            self.set_tone_slot(!s.auto);
                        }
                    });
                });
                ui.add(egui::Label::new(RichText::new(TUNING_TEXT).font(font::ui(14.0)).color(TEXT_2)).wrap());
                if s.auto {
                    self.tuning_status(ui, s);
                }
            });
    }

    // where the active tab's tone is: being made, failed, waiting for the song to stop, or matching its volume.
    fn tuning_status(&mut self, ui: &mut Ui, s: &Snap) {
        let Some(active) = &s.active else {
            status_line(ui, None, "A faixa ativa não usa o pedal (bateria ou voz): ele fica como está.", TEXT_3);
            return;
        };
        match self.tone_state(active.song_id) {
            TabTone::Generating => {
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
                widgets::spinner(ui, pos2(r.left() + 8.0, r.center().y), 7.0, 2.0, TEXT_2, LINE);
                let text = format!("Gerando o timbre de {}… O pedal fica onde está até ele ficar pronto.", active.title);
                let text = widgets::elide(ui.painter(), &text, &text::label(), r.width() - 24.0);
                ui.painter().text(pos2(r.left() + 24.0, r.center().y), Align2::LEFT_CENTER, text, text::label(), TEXT_2);
            }
            TabTone::Failed(why) => {
                status_line(ui, Some(WARN), &format!("Não deu para gerar o timbre de {}: {why}", active.title), WARN_TEXT);
                if widgets::secondary_button(ui, "Tentar de novo", 40.0, true).clicked() {
                    self.retry_tone();
                }
            }
            TabTone::Idle => {
                let waiting = s.in_9d.as_ref() != Some(active);
                if waiting && s.playing {
                    status_line(ui, None, &format!("O timbre de {} entra no 9D quando a música parar.", active.title), TEXT_2);
                } else if waiting && s.bypassed {
                    status_line(ui, None, &format!("O timbre de {} entra no 9D quando o bypass desligar.", active.title), TEXT_2);
                } else if !s.note.is_empty() {
                    status_line(ui, None, &s.note, TEXT_2);
                }
            }
        }
    }

    fn restore_card(&mut self, ui: &mut Ui, name: &str, slots: &[usize]) {
        let names: Vec<String> = slots.iter().map(|&s| preset::name(s)).collect();
        let title = format!("Restaurar {} presets de {name}?", slots.len());
        let body = format!(
            "O que está em {} hoje será substituído. O 9D fica de fora: o tuning automático o regrava.",
            names.join(" ")
        );
        let top = ui.cursor().min;
        let response = confirm_card(ui, &title, &body, &format!("Restaurar {}", slots.len()));
        // the file is picked from the footer: the confirmation is brought into view once.
        if !self.view.restore_shown {
            self.view.restore_shown = true;
            ui.scroll_to_rect(Rect::from_min_max(top, ui.cursor().min + vec2(ui.available_width(), 0.0)), Some(Align::Max));
        }
        match response {
            Some(true) => self.restore(),
            Some(false) => self.sh().restore = None,
            None => {}
        }
    }
}

fn device_line(version: &str, port: &str) -> String {
    let link = if port == "simulador" { "simulador" } else { "USB" };
    let firmware = version.strip_prefix("TANK-G").unwrap_or(version).trim();
    if firmware.is_empty() {
        format!("M-Vave Tank-G · {link}")
    } else {
        format!("M-Vave Tank-G · {link} · firmware {firmware}")
    }
}

// the primary button at a given width and 44 high (the hero's "Salvar em 1A").
fn primary(ui: &mut Ui, label: &str, width: f32, enabled: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(width, 44.0), if enabled { Sense::click() } else { Sense::hover() });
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
    let label = widgets::elide(p, label, &font::ui_bold(17.0), rect.width() - 16.0);
    p.text(rect.center(), Align2::CENTER_CENTER, label, font::ui_bold(17.0), fg);
    if response.has_focus() {
        widgets::focus_ring(p, rect, radius::MD);
    }
    response
}

// §7.1's inline confirmation: Some(true) confirmed, Some(false) cancelled.
fn confirm_card(ui: &mut Ui, title: &str, body: &str, danger: &str) -> Option<bool> {
    egui::Frame::new()
        .fill(BG_2)
        .stroke(Stroke::new(1.0, LINE_STRONG))
        .corner_radius(radius::LG)
        .inner_margin(Margin { left: 16, right: 16, top: 14, bottom: 14 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title).font(font::ui_semibold(16.0)).color(TEXT_1));
            ui.add(egui::Label::new(RichText::new(body).font(font::ui(14.0)).color(TEXT_2)).wrap());
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if widgets::danger_button(ui, danger, 44.0).clicked() {
                    return Some(true);
                }
                widgets::secondary_button(ui, "Cancelar", 44.0, true).clicked().then_some(false)
            })
            .inner
        })
        .inner
}

// the editor's notice while 9D sounds (§7.1).
fn lock_notice(ui: &mut Ui) {
    egui::Frame::new()
        .fill(BG_1)
        .stroke(Stroke::new(1.0, LINE))
        .corner_radius(9)
        .inner_margin(Margin { left: 12, right: 12, top: 10, bottom: 10 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                icon::lock(ui.painter(), r, TEXT_2);
                ui.add(egui::Label::new(RichText::new(LOCK_TEXT).font(text::label()).color(TEXT_2)).wrap());
            });
        });
}

fn status_line(ui: &mut Ui, dot: Option<Color32>, text: &str, color: Color32) {
    ui.horizontal_top(|ui| {
        if let Some(dot) = dot {
            let (r, _) = ui.allocate_exact_size(vec2(10.0, 18.0), Sense::hover());
            ui.painter().circle_filled(r.center(), 4.5, dot);
        }
        ui.add(egui::Label::new(RichText::new(text).font(text::label()).color(color)).wrap());
    });
}

// "■ soando □ selecionado · IA = automático", painted right-aligned at `right`.
fn legend(p: &Painter, right: Pos2) {
    let f: FontId = text::caption();
    let parts = ["soando", "selecionado", "= automático"];
    let widths: Vec<f32> = parts.iter().map(|t| widgets::text_width(p, t, &f)).collect();
    let total = 10.0 + 4.0 + widths[0] + 12.0 + 10.0 + 4.0 + widths[1] + 12.0 + 18.0 + 4.0 + widths[2];
    let mut x = right.x - total;
    let y = right.y;
    p.rect_filled(Rect::from_center_size(pos2(x + 5.0, y), vec2(10.0, 10.0)), 2, ACCENT);
    x += 14.0;
    p.text(pos2(x, y), Align2::LEFT_CENTER, parts[0], f.clone(), TEXT_3);
    x += widths[0] + 12.0;
    p.rect_stroke(Rect::from_center_size(pos2(x + 5.0, y), vec2(10.0, 10.0)), 2, Stroke::new(2.0, ACCENT), StrokeKind::Inside);
    x += 14.0;
    p.text(pos2(x, y), Align2::LEFT_CENTER, parts[1], f.clone(), TEXT_3);
    x += widths[1] + 12.0;
    ia_tag(p, pos2(x, y), Align2::LEFT_CENTER);
    x += 22.0;
    p.text(pos2(x, y), Align2::LEFT_CENTER, parts[2], f, TEXT_3);
}

// 9D's "IA" mark: PRACTICE on a dark chip, readable on any cell.
fn ia_tag(p: &Painter, at: Pos2, anchor: Align2) -> Rect {
    let rect = anchor.anchor_size(at, vec2(18.0, 13.0));
    p.rect_filled(rect, 4, BG_0);
    p.text(rect.center() + vec2(0.0, 0.5), Align2::CENTER_CENTER, "IA", font::display_semibold(12.0), PRACTICE);
    rect
}

// the block's model picker: AMP's preamp, MOD's effect and CAB's IR.
fn model_control(block: &'static Block) -> Option<&'static Control> {
    matches!(block.name, "AMP" | "MOD" | "CAB").then(|| &block.controls[0])
}

fn model_name(block: &Block, control: &Control, n: i32) -> String {
    match (block.name, control.names) {
        ("AMP", _) => amp_name(n),
        ("CAB", _) => ir_name(n),
        (_, Some(names)) => names.get((n - control.min).max(0) as usize).map(|s| s.to_string()).unwrap_or_else(|| n.to_string()),
        _ => n.to_string(),
    }
}

// the knobs as a Brazilian player calls them.
fn control_label(label: &str) -> &str {
    match label {
        "Gain" => "Ganho",
        "Treble" => "Agudos",
        "Middle" => "Médios",
        "Bass" => "Graves",
        "Speed" => "Velocidade",
        "Time" => "Tempo",
        "Decay" => "Decaimento",
        other => other,
    }
}

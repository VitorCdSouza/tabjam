//! The top bar (docs/ui-handoff.md §3): the logo and the view on the left, the search pill in the exact middle of the
//! window, the pedal chip and the icon buttons on the right. Also the search list over the middle (§8) and the help
//! and preferences windows (§9).

use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, Id, Key, Layout, Modifiers, Order, Painter, Pos2, Rect, RichText, Sense, Stroke,
    StrokeKind, TextEdit, Ui, UiBuilder, pos2, vec2,
};

use super::App;
use super::pedal_panel::{ChipState, PedalChip};
use super::widgets::{self, Icon, icon, text_width};
use crate::audio::input::InputChannel;
use crate::songsterr::{self, SearchDifficulty, SearchSong, SearchTrack};
use crate::state::{History, Zoom};
use crate::theme::{color::*, font, radius, size, text};

type SearchReply = (u64, Result<Vec<SearchSong>, String>, bool);

const SEARCH_FIELD: &str = "search-box";
// the list hangs this far from the window's top, 6 under the pill (§8).
const LIST_TOP: f32 = 66.0;
// a pause this long in the typing searches what is in the field.
const TYPING_PAUSE: Duration = Duration::from_millis(400);
// the instrument tags' fill: the handoff spells it as #2A2622, which is `LINE_FAINT`.
const TAG_FILL: Color32 = LINE_FAINT;

/// The search's own state: the text, the filter, the answers, the row the arrows picked.
pub struct SearchState {
    pub text: String,
    pub difficulty: SearchDifficulty,
    // the text and level last asked for, so the same search is not asked twice in a row.
    pub searched: Option<String>,
    pub results: Vec<SearchSong>,
    // the results came with a difficulty: each opens on the part that met it, as songsterr's do.
    pub filtered: bool,
    pub searching: bool,
    // the last search failed on the network: the list shows the offline state with the recent songs (§8).
    pub error: Option<String>,
    // a message that is not a network failure (a songsterr link without a song id).
    pub notice: Option<String>,
    /// The list is open over the middle.
    pub open: bool,
    pub typing_at: Option<Instant>,
    pub version: u64,
    pub rx: (Sender<SearchReply>, Receiver<SearchReply>),
    // the field asks for the keyboard on the next frame.
    pub focus: bool,
    // the row the arrows picked, and whether it still has to scroll into view.
    highlight: Option<usize>,
    reveal: bool,
    // the list's keys, taken from the field before it sees them: the ↑/↓ steps and Enter (`true` with Alt).
    step: i32,
    enter: Option<bool>,
}

impl Default for SearchState {
    fn default() -> Self {
        SearchState {
            text: String::new(),
            difficulty: SearchDifficulty::Any,
            searched: None,
            results: vec![],
            filtered: false,
            searching: false,
            error: None,
            notice: None,
            open: false,
            typing_at: None,
            version: 0,
            rx: channel(),
            focus: false,
            highlight: None,
            reveal: false,
            step: 0,
            enter: None,
        }
    }
}

// what the list shows under its header.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum View {
    // nothing typed: the recent songs.
    Recent,
    // the search failed on the network: a message and the recent songs, which open without it.
    Offline,
    Results,
    Searching,
    Nothing,
    Notice,
    // one letter typed: not searched by itself.
    Short,
}

enum Action {
    Open(usize, bool),
    Forget(usize),
    Difficulty(SearchDifficulty),
    Retry,
    Close,
}

impl App {
    /// Opens the search list with the field focused (/, Ctrl+T, a click on the pill, the empty state's button). Focus
    /// mode hides the bar the list hangs from, so it ends.
    pub(super) fn open_search(&mut self) {
        self.focus = false;
        self.search.open = true;
        self.search.focus = true;
        self.search.highlight = None;
    }

    pub(super) fn close_search(&mut self) {
        self.leave_search();
    }

    pub(super) fn poll_search(&mut self) {
        while let Ok((version, result, filtered)) = self.search.rx.1.try_recv() {
            if version != self.search.version {
                continue;
            }
            self.search.searching = false;
            self.search.highlight = None;
            match result {
                Ok(results) => {
                    self.net_error = None;
                    self.search.error = None;
                    self.search.results = results;
                    self.search.filtered = filtered;
                }
                Err(e) => {
                    // a failed search can be asked again with Enter or "Tentar de novo".
                    self.search.searched = None;
                    self.search.results.clear();
                    self.net_error = Some(e.clone());
                    self.search.error = Some(e);
                }
            }
        }
        if let Some(at) = self.search.typing_at
            && at.elapsed() >= TYPING_PAUSE
        {
            self.search.typing_at = None;
            self.run_search();
        }
    }

    // ------------------------------------------------------------------ the bar

    pub(super) fn top_bar(&mut self, ui: &mut Ui) {
        let bar = ui.max_rect();
        let cx = ui.ctx().content_rect().center().x;
        let cy = bar.center().y;
        let p = ui.painter().clone();

        // the right column has fixed widths; the left one gives up its key hints, then the name, before the pill
        // has to narrow (a window under 1920 wide).
        let chip = self.pedal.as_ref().map(|p| p.chip()).unwrap_or(PedalChip { preset: "—".into(), state: ChipState::Disconnected });
        let chip_w = chip_width(&p, &chip);
        let right_start = bar.right() - 3.0 * size::TARGET_MIN - 3.0 * 6.0 - chip_w;
        let name_w = text_width(&p, "TabJam", &font::display(26.0));
        let left_w = |keys: bool, name: bool| 34.0 + if name { 10.0 + name_w } else { 0.0 } + 20.0 + vista_width(&p, keys);
        let left_room = |w: f32| cx - (bar.left() + w) - 16.0;
        let want = (size::SEARCH_W / 2.0).min(right_start - 16.0 - cx);
        let keys = left_room(left_w(true, true)) >= want;
        let name = keys || left_room(left_w(false, true)) >= want;
        let half = left_room(left_w(keys, name)).min(want).max(140.0);

        // the logo: a brass square with four strokes, and the name.
        let logo = Rect::from_min_size(pos2(bar.left(), cy - 17.0), vec2(34.0, 34.0));
        p.rect_filled(logo, radius::SM, ACCENT);
        for k in 0..4 {
            let y = logo.top() + 9.5 + k as f32 * 5.0;
            p.line_segment([pos2(logo.left() + 8.0, y), pos2(logo.right() - 8.0, y)], Stroke::new(2.0, ON_ACCENT));
        }
        let mut x = logo.right() + 20.0;
        if name {
            p.text(pos2(logo.right() + 10.0, cy), Align2::LEFT_CENTER, "TabJam", font::display(26.0), TEXT_1);
            x += 10.0 + name_w;
        }
        self.vista(ui, &p, pos2(x, cy), keys);

        self.search_pill(ui, &p, Rect::from_center_size(pos2(cx, cy), vec2(half * 2.0, size::SEARCH_H)));

        // the right: the pedal chip, then focus mode, help and preferences.
        let mut x = bar.right();
        let buttons: [(Icon, &str, u8); 3] =
            [(icon::gear, "Preferências", 2), (icon::help, "Ajuda e atalhos (?)", 1), (icon::focus, "Modo foco (F)", 0)];
        for (ic, tip, which) in buttons {
            let r = Rect::from_min_size(pos2(x - size::TARGET_MIN, cy - size::TARGET_MIN / 2.0), vec2(size::TARGET_MIN, size::TARGET_MIN));
            x = r.left() - 6.0;
            let on = match which {
                0 => self.focus,
                1 => self.help_open,
                _ => self.prefs_open,
            };
            let clicked = ui
                .scope_builder(UiBuilder::new().max_rect(r), |ui| widgets::icon_button(ui, ic, size::TARGET_MIN, on))
                .inner
                .on_hover_text(tip)
                .clicked();
            if clicked {
                match which {
                    0 => self.focus = !self.focus,
                    1 => self.help_open = !self.help_open,
                    _ => self.prefs_open = !self.prefs_open,
                }
            }
        }
        let chip_rect = Rect::from_min_size(pos2(x - chip_w, cy - size::PEDAL_CHIP_H / 2.0), vec2(chip_w, size::PEDAL_CHIP_H));
        let r = ui.interact(chip_rect, Id::unique("pedal-chip"), Sense::click()).on_hover_text("Pedaleira (P)");
        paint_chip(&p, chip_rect, &chip, self.pedal_open, r.hovered());
        if r.clicked() {
            self.show_pedal(!self.pedal_open);
        }
    }

    // "Vista": the tab or the highway, a segmented control with the keys 1 and 2.
    fn vista(&mut self, ui: &mut Ui, p: &Painter, left_center: Pos2, keys: bool) {
        let frame = Rect::from_min_size(left_center - vec2(0.0, 26.0), vec2(vista_width(p, keys), 52.0));
        p.rect(frame, radius::LG, BG_0, Stroke::new(1.0, LINE), StrokeKind::Inside);
        let mut x = frame.left() + 4.0;
        let views: [(&str, &str, Icon, bool); 2] = [("Tablatura", "1", icon::tab_view, false), ("Highway", "2", icon::highway_view, true)];
        for (label, key, ic, following) in views {
            let r = Rect::from_min_size(pos2(x, frame.top() + 4.0), vec2(vista_button_width(p, label, keys), 44.0));
            x = r.right() + 4.0;
            let resp = ui.interact(r, Id::unique(("vista", following)), Sense::click()).on_hover_text(format!("{label} ({key})"));
            let selected = self.following == following;
            let (fill, fg, ic_color) = if selected {
                (BG_3, TEXT_1, ACCENT)
            } else if resp.hovered() {
                (BG_2, TEXT_1, TEXT_1)
            } else {
                (Color32::TRANSPARENT, TEXT_2, TEXT_2)
            };
            p.rect_filled(r, radius::SM, fill);
            ic(p, Rect::from_center_size(pos2(r.left() + 12.0 + 11.0, r.center().y), vec2(22.0, 22.0)), ic_color);
            p.text(pos2(r.left() + 12.0 + 22.0 + 8.0, r.center().y), Align2::LEFT_CENTER, label, text::control(), fg);
            if keys {
                widgets::kbd(p, pos2(r.right() - 12.0, r.center().y), Align2::RIGHT_CENTER, key);
            }
            if resp.clicked() {
                self.set_mode(following);
            }
        }
    }

    // the pill: magnifier, field, and the "/" hint, or the clear button while it is in use.
    fn search_pill(&mut self, ui: &mut Ui, p: &Painter, pill: Rect) {
        let field_id = Id::unique(SEARCH_FIELD);
        let focused = ui.ctx().memory(|m| m.has_focus(field_id));
        // the list's keys are taken before the field sees them: a one-line field would move its cursor on ↑/↓ and let
        // go of the keyboard on Enter.
        if focused {
            let (up, down, alt_enter, enter) = ui.input_mut(|i| {
                let up = i.count_and_consume_key(Modifiers::NONE, Key::ArrowUp);
                let down = i.count_and_consume_key(Modifiers::NONE, Key::ArrowDown);
                let alt_enter = i.consume_key(Modifiers::ALT, Key::Enter);
                let enter = i.consume_key(Modifiers::NONE, Key::Enter);
                (up, down, alt_enter, enter)
            });
            self.search.step += down as i32 - up as i32;
            if alt_enter || enter {
                self.search.enter = Some(alt_enter);
            }
        }
        let active = focused || !self.search.text.is_empty();
        let pill_resp = ui.interact(pill, Id::unique("search-pill"), Sense::click());
        let border = if active {
            Stroke::new(2.0, ACCENT)
        } else {
            Stroke::new(1.0, if pill_resp.hovered() { LINE_STRONG } else { LINE })
        };
        p.rect(pill, radius::PILL, BG_2, border, StrokeKind::Inside);
        icon::search(p, Rect::from_center_size(pos2(pill.left() + 18.0 + 11.0, pill.center().y), vec2(22.0, 22.0)), TEXT_2);

        let field = Rect::from_min_max(pos2(pill.left() + 52.0, pill.top() + 4.0), pos2(pill.right() - 50.0, pill.bottom() - 4.0));
        let edit = ui.put(
            field,
            TextEdit::singleline(&mut self.search.text)
                .id(field_id)
                .hint_text(RichText::new("Buscar música ou artista").font(font::ui(18.0)).color(TEXT_3))
                .frame(egui::Frame::NONE)
                .align(Align2::LEFT_CENTER)
                .font(font::ui(18.0))
                .text_color(TEXT_1)
                .desired_width(field.width()),
        );
        if pill_resp.clicked() {
            self.open_search();
        }
        // while the list is open the field keeps the keyboard, so ↑/↓ and Enter reach the list and not the player.
        if (self.search.focus || self.search.open) && !edit.has_focus() {
            edit.request_focus();
        }
        self.search.focus = false;
        if edit.gained_focus() || edit.clicked() {
            self.search.open = true;
        }
        if edit.changed() {
            self.search.open = true;
            self.search.highlight = None;
            self.search.notice = None;
            self.search.typing_at = (self.search.text.trim().chars().count() >= 2).then(Instant::now);
            if self.search.text.trim().is_empty() {
                self.forget_search();
            }
        }

        if active {
            let clear = Rect::from_center_size(pos2(pill.right() - 6.0 - 18.0, pill.center().y), vec2(36.0, 36.0));
            let r = ui.interact(clear, Id::unique("search-clear"), Sense::click()).on_hover_text("Limpar");
            p.circle_filled(clear.center(), 18.0, if r.hovered() { LINE } else { BG_3 });
            icon::close(p, Rect::from_center_size(clear.center(), vec2(18.0, 18.0)), if r.hovered() { TEXT_1 } else { TEXT_2 });
            if r.clicked() {
                // clearing brings the recent songs back; an empty field's ✗ closes the list.
                if self.search.text.is_empty() {
                    self.close_search();
                } else {
                    self.search.text.clear();
                    self.search.typing_at = None;
                    self.search.highlight = None;
                    self.search.notice = None;
                    self.forget_search();
                    self.search.focus = true;
                }
            }
        } else {
            widgets::kbd(p, pos2(pill.right() - 18.0, pill.center().y), Align2::RIGHT_CENTER, "/");
        }
    }

    // the field emptied: a search under way is dropped and its failure forgotten.
    fn forget_search(&mut self) {
        self.search.version += 1;
        self.search.searched = None;
        self.search.searching = false;
        self.search.error = None;
    }

    // ------------------------------------------------------------------ the list (§8)

    fn view(&self) -> View {
        let s = &self.search;
        if s.text.trim().is_empty() {
            View::Recent
        } else if s.error.is_some() {
            View::Offline
        } else if s.notice.is_some() {
            View::Notice
        } else if !s.results.is_empty() {
            View::Results
        } else if s.searching || s.typing_at.is_some() {
            View::Searching
        } else if s.searched.is_some() {
            View::Nothing
        } else {
            View::Short
        }
    }

    fn rows(&self, view: View) -> &[SearchSong] {
        match view {
            View::Recent | View::Offline => &self.history,
            View::Results => &self.search.results,
            _ => &[],
        }
    }

    fn search_key(&self) -> String {
        format!("{}\n{:?}", self.search.text.trim(), self.search.difficulty)
    }

    pub(super) fn search_overlay(&mut self, ctx: &egui::Context) {
        if !self.search.open || self.focus {
            return;
        }
        let view = self.view();
        let n = self.rows(view).len();
        // the keys the field gave up this frame.
        let step = std::mem::take(&mut self.search.step);
        if step != 0 && n > 0 {
            let last = n as i32 - 1;
            let next = match self.search.highlight {
                None if step > 0 => step - 1,
                None => last + 1 + step,
                Some(h) => h.min(n - 1) as i32 + step,
            };
            self.search.highlight = Some(next.clamp(0, last) as usize);
            self.search.reveal = true;
        }
        let mut action = None;
        if let Some(replace) = self.search.enter.take() {
            let stale = !self.search.text.trim().is_empty()
                && (self.search.typing_at.is_some() || self.search.searched.as_deref() != Some(self.search_key().as_str()));
            if let Some(h) = self.search.highlight.filter(|h| *h < n) {
                action = Some(Action::Open(h, replace));
            } else if stale {
                action = Some(Action::Retry);
            } else if n > 0 {
                action = Some(Action::Open(0, replace));
            }
        }

        let screen = ctx.content_rect();
        let veil = Rect::from_min_max(pos2(screen.left(), screen.top() + size::TOP_BAR_H), screen.max);
        let w = size::SEARCH_DROPDOWN_W.min(screen.width() - 32.0);
        let list = Rect::from_min_max(
            pos2(screen.center().x - w / 2.0, screen.top() + LIST_TOP),
            pos2(screen.center().x + w / 2.0, screen.bottom() - 24.0),
        );
        let reveal = std::mem::take(&mut self.search.reveal);
        let mut drawn = None;
        let mut list_rect = Rect::NOTHING;
        // one layer holds the veil and the list, so the list is always over its veil.
        let veil_resp = egui::Area::new(Id::unique("search-list"))
            .order(Order::Foreground)
            .fixed_pos(list.min)
            .show(ctx, |ui| {
                let veil_resp = ui.allocate_rect(veil, Sense::click());
                ui.painter().rect_filled(veil, 0.0, SCRIM);
                list_rect = ui
                    .scope_builder(UiBuilder::new().max_rect(list), |ui| {
                        list_frame().show(ui, |ui| {
                            ui.set_width(list.width() - 2.0 * 12.0);
                            ui.set_max_height(list.height() - 2.0 * 12.0);
                            drawn = self.search_list(ui, view, reveal);
                        })
                    })
                    .response
                    .rect;
                veil_resp
            })
            .inner;
        let pointer = ctx.input(|i| i.pointer.interact_pos());
        if veil_resp.clicked() && pointer.is_some_and(|p| !list_rect.contains(p)) {
            action = Some(Action::Close);
        }
        if let Some(a) = drawn {
            action = Some(a);
        }
        match action {
            Some(Action::Open(i, replace)) => {
                let Some(song) = self.rows(view).get(i).cloned() else { return };
                // filtered results open on the part that met the difficulty.
                let track = if view == View::Results && self.search.filtered {
                    song.default_track.and_then(|t| usize::try_from(t).ok())
                } else {
                    None
                };
                // picking a song closes the list, so the tab it opens is in full view.
                self.leave_search();
                self.open_song(song.song_id, Some(song), track, replace);
            }
            Some(Action::Forget(i)) => {
                if i < self.history.len() {
                    self.history.remove(i);
                    History::save(&self.history);
                }
                self.search.highlight = self.search.highlight.filter(|_| !self.history.is_empty()).map(|h| h.min(self.history.len() - 1));
                self.search.focus = true;
            }
            Some(Action::Difficulty(d)) => {
                // a new level searches the text again; with nothing typed the recent songs stay.
                self.search.difficulty = d;
                self.search.typing_at = None;
                self.search.focus = true;
                self.run_search();
            }
            Some(Action::Retry) => {
                self.search.typing_at = None;
                self.search.searched = None;
                self.search.error = None;
                self.search.focus = true;
                self.run_search();
            }
            Some(Action::Close) => self.close_search(),
            None => {}
        }
    }

    fn search_list(&self, ui: &mut Ui, view: View, reveal: bool) -> Option<Action> {
        let mut action = None;
        let p = ui.painter().clone();
        let width = ui.available_width();

        // the top: the difficulty filter and the count.
        let (head, _) = ui.allocate_exact_size(vec2(width, 42.0), Sense::hover());
        let over = widgets::overline(&p, pos2(head.left() + 4.0, head.center().y), Align2::LEFT_CENTER, "Dificuldade", TEXT_3);
        let levels: [(SearchDifficulty, &str); 4] = [
            (SearchDifficulty::Any, "Todas"),
            (SearchDifficulty::Beginner, "Iniciante"),
            (SearchDifficulty::Intermediate, "Intermediário"),
            (SearchDifficulty::Advanced, "Avançado"),
        ];
        let seg_font = font::ui_semibold(15.0);
        let widths: Vec<f32> = levels.iter().map(|(_, l)| text_width(&p, l, &seg_font) + 28.0).collect();
        let seg = Rect::from_min_size(pos2(over.right() + 12.0, head.top()), vec2(widths.iter().sum::<f32>() + 4.0 * 5.0, 42.0));
        p.rect(seg, radius::MD, BG_0, Stroke::new(1.0, LINE), StrokeKind::Inside);
        let mut x = seg.left() + 4.0;
        for ((d, label), w) in levels.iter().zip(widths) {
            let r = Rect::from_min_size(pos2(x, seg.top() + 4.0), vec2(w, 34.0));
            x = r.right() + 4.0;
            let resp = ui.interact(r, Id::unique(("difficulty", *d as u8)), Sense::click());
            let selected = self.search.difficulty == *d;
            let (fill, fg) = if selected {
                (BG_3, TEXT_1)
            } else if resp.hovered() {
                (BG_2, TEXT_1)
            } else {
                (Color32::TRANSPARENT, TEXT_2)
            };
            p.rect_filled(r, radius::SM - 2, fill);
            p.text(r.center(), Align2::CENTER_CENTER, label, seg_font.clone(), fg);
            if resp.clicked() && !selected {
                action = Some(Action::Difficulty(*d));
            }
        }
        let count = match view {
            View::Results if self.search.searching => "Buscando…".to_owned(),
            View::Results if self.search.results.len() == 1 => "1 música".to_owned(),
            View::Results => format!("{} músicas", self.search.results.len()),
            View::Searching => "Buscando…".to_owned(),
            _ => String::new(),
        };
        p.text(pos2(head.right() - 4.0, head.center().y), Align2::RIGHT_CENTER, count, text::label(), TEXT_3);
        ui.add_space(4.0);
        let line = ui.allocate_exact_size(vec2(width, 1.0), Sense::hover()).0;
        p.hline(line.x_range(), line.center().y, Stroke::new(1.0, LINE_FAINT));

        // the footer's room is kept before the rows take the rest.
        let footer_h = 36.0;
        let body_h = (ui.available_height() - footer_h).max(120.0);
        egui::ScrollArea::vertical().max_height(body_h).auto_shrink([false, true]).show(ui, |ui| {
            ui.add_space(6.0);
            let rows = self.rows(view);
            match view {
                View::Recent => {
                    if rows.is_empty() {
                        message(ui, "Nenhuma música recente ainda.", "Digite o nome de uma música ou de um artista.");
                    } else {
                        section(ui, "Recentes", 18.0);
                    }
                }
                View::Offline => {
                    ui.add_space(6.0);
                    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
                    icon::wifi_off(ui.painter(), Rect::from_center_size(pos2(r.left() + 18.0, r.center().y), vec2(22.0, 22.0)), MISS);
                    ui.painter().text(pos2(r.left() + 40.0, r.center().y), Align2::LEFT_CENTER, "Não deu para buscar agora", text::heading(), TEXT_1);
                    if let Some(e) = &self.search.error {
                        let e = widgets::elide(ui.painter(), e, &text::caption(), r.width() - 40.0);
                        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
                        ui.painter().text(pos2(r.left() + 40.0, r.center().y), Align2::LEFT_CENTER, e, text::caption(), TEXT_3);
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.add_space(40.0);
                        if widgets::secondary_button(ui, "Tentar de novo", 40.0, true).clicked() {
                            action = Some(Action::Retry);
                        }
                    });
                    ui.add_space(10.0);
                    if rows.is_empty() {
                        message(ui, "Nenhuma música recente salva.", "");
                    } else {
                        section(ui, "Suas recentes estão salvas e abrem sem rede:", 18.0);
                    }
                }
                View::Searching => {
                    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 72.0), Sense::hover());
                    widgets::spinner(ui, pos2(r.left() + 30.0, r.center().y), 11.0, 3.0, ACCENT, LINE);
                    ui.painter().text(pos2(r.left() + 56.0, r.center().y), Align2::LEFT_CENTER, "Buscando no Songsterr…", text::body(), TEXT_2);
                }
                View::Nothing => {
                    let title = format!("Nada encontrado para “{}”", self.search.text.trim());
                    let detail = if self.search.difficulty == SearchDifficulty::Any {
                        "Confira o nome, ou busque só pelo artista."
                    } else {
                        "Tente outra dificuldade, ou Todas."
                    };
                    message(ui, &title, detail);
                }
                View::Notice => {
                    message(ui, self.search.notice.as_deref().unwrap_or_default(), "Um link do Songsterr termina em -s seguido do número da música.");
                }
                View::Short => message(ui, "Continue digitando…", "A busca começa com duas letras, ou com Enter."),
                View::Results => {}
            }
            let forgettable = matches!(view, View::Recent | View::Offline);
            for (i, song) in rows.iter().enumerate() {
                let lit = self.search.highlight == Some(i);
                let (open, forget) = self.result_row(ui, song, lit, lit && reveal, forgettable);
                if forget {
                    action = Some(Action::Forget(i));
                } else if open {
                    action = Some(Action::Open(i, false));
                }
            }
            ui.add_space(4.0);
        });

        let (foot, _) = ui.allocate_exact_size(vec2(width, footer_h), Sense::hover());
        p.hline(foot.x_range(), foot.top() + 0.5, Stroke::new(1.0, LINE_FAINT));
        // the arrows come from the mono face: Barlow has none.
        let y = foot.center().y + 4.0;
        let arrows = p.text(pos2(foot.left() + 4.0, y), Align2::LEFT_CENTER, "↑ ↓", font::mono(13.0), TEXT_3);
        let hint = " navegar · Enter abre em nova aba · Alt+Enter troca nesta aba · Esc fechar";
        p.text(pos2(arrows.right(), y), Align2::LEFT_CENTER, hint, text::caption(), TEXT_3);
        p.text(pos2(foot.right() - 4.0, foot.center().y + 4.0), Align2::RIGHT_CENTER, "Busca no Songsterr", text::caption(), TEXT_3);
        action
    }

    // one result: title and artist on the left; difficulty dots and instrument tags on the right; "EM ABA" when the song
    // is open in a tab; the ✗ that forgets a recent one. Gives back whether the row and whether its ✗ were clicked.
    fn result_row(&self, ui: &mut Ui, song: &SearchSong, lit: bool, reveal: bool, forgettable: bool) -> (bool, bool) {
        let (slot, resp) = ui.allocate_exact_size(vec2(ui.available_width(), size::RESULT_ROW_H), Sense::click());
        // the row is inset so its focus ring, 4 px outside it, is not cut by the scroll area.
        let row = slot.shrink2(vec2(6.0, 0.0));
        let x_rect = Rect::from_center_size(pos2(row.right() - 8.0 - 20.0, row.center().y), vec2(40.0, 40.0));
        let x_resp = forgettable.then(|| ui.interact(x_rect, Id::unique(("forget", song.song_id)), Sense::click()).on_hover_text("Esquecer"));
        if reveal {
            resp.scroll_to_me(None);
        }
        let x_hover = x_resp.as_ref().is_some_and(|r| r.hovered());
        let hover = resp.hovered() || x_hover;
        let in_tab = self.tabs.iter().any(|t| t.song_id == song.song_id);
        let p = ui.painter();
        if hover || lit {
            p.rect_filled(row, radius::MD, BG_3);
            widgets::focus_ring(p, row, radius::MD);
        } else if in_tab {
            p.rect_filled(row, radius::MD, BG_2);
        }

        let inner = row.shrink2(vec2(12.0, 10.0));
        let top_y = inner.top() + 12.0;
        let bottom_y = inner.bottom() - 11.0;
        let mut right = inner.right();
        if forgettable {
            if x_hover {
                p.circle_filled(x_rect.center(), 18.0, LINE);
            }
            icon::close(p, Rect::from_center_size(x_rect.center(), vec2(18.0, 18.0)), if x_hover { TEXT_1 } else { TEXT_2 });
            right = x_rect.left() - 8.0;
        }

        // difficulty: eight dots, as many lit as songsterr's level.
        let mut title_right = right;
        if let Some(level) = song.difficulty() {
            let x0 = right - (8.0 * 9.0 + 7.0 * 3.0);
            for i in 0..8 {
                let c = pos2(x0 + 4.5 + i as f32 * 12.0, top_y);
                p.circle_filled(c, 4.5, if (i as i64) < level { ACCENT } else { LINE });
            }
            title_right = x0 - 16.0;
        }
        // instruments as tags, right-aligned on the artist's line.
        let (tags, full) = song.tracks.as_deref().map(instrument_summary).unwrap_or_default();
        let mut x = right;
        for t in tags.iter().rev() {
            let r = tag(p, pos2(x, bottom_y), Align2::RIGHT_CENTER, t, TEXT_2, Some(TAG_FILL), None);
            x = r.left() - 6.0;
        }
        let artist_right = if tags.is_empty() { right } else { x - 10.0 };

        let title_font = font::ui_semibold(18.0);
        let em_aba_w = if in_tab { text_width(p, "EM ABA", &font::ui_semibold(13.0)) + 14.0 + 10.0 } else { 0.0 };
        let title = widgets::elide(p, &song.title, &title_font, title_right - inner.left() - em_aba_w);
        let t = p.text(pos2(inner.left(), top_y), Align2::LEFT_CENTER, title, title_font, TEXT_1);
        if in_tab {
            tag(p, pos2(t.right() + 10.0, top_y), Align2::LEFT_CENTER, "EM ABA", ACCENT, None, Some(ACCENT));
        }
        let artist = widgets::elide(p, &song.artist, &font::ui(15.0), artist_right - inner.left());
        p.text(pos2(inner.left(), bottom_y), Align2::LEFT_CENTER, artist, font::ui(15.0), TEXT_2);

        let clicked = resp.clicked();
        if !full.is_empty() {
            resp.on_hover_text(format!("{} · {full}", song.artist));
        }
        let forget = x_resp.is_some_and(|r| r.clicked());
        (clicked && !forget, forget)
    }

    // runs on Enter and when typing pauses; the same text and level twice in a row are not asked again.
    pub(super) fn run_search(&mut self) {
        let q = self.search.text.trim().to_owned();
        let key = self.search_key();
        if q.is_empty() || self.search.searched.as_deref() == Some(&key) {
            return;
        }
        self.search.searched = Some(key);
        self.search.notice = None;
        self.search.highlight = None;
        // a songsterr link opens its song directly.
        if q.to_lowercase().contains("songsterr.com/") {
            match songsterr::parse_song_id(&q) {
                Some(id) => {
                    self.leave_search();
                    self.open_song(id, None, None, false);
                }
                None => self.search.notice = Some("Não achei o número da música nesse link".into()),
            }
            return;
        }
        self.search.version += 1;
        let version = self.search.version;
        // a search under way keeps the previous results until its own arrive, so typing does not blink the list.
        self.search.searching = true;
        let (client, tx, wake, difficulty) = (self.client.clone(), self.search.rx.0.clone(), self.egui.clone(), self.search.difficulty);
        std::thread::spawn(move || {
            let result = client.search(&q, difficulty);
            let _ = tx.send((version, result, difficulty != SearchDifficulty::Any));
            wake.request_repaint();
        });
    }

    // a picked song closes the list and leaves the field, so the keys go back to the player.
    fn leave_search(&mut self) {
        self.search.open = false;
        self.search.focus = false;
        self.search.highlight = None;
        self.egui.memory_mut(|m| m.surrender_focus(Id::unique(SEARCH_FIELD)));
    }

    // ------------------------------------------------------------------ windows (§9)

    /// The help and preferences windows, opened from the top bar.
    pub(super) fn windows(&mut self, ctx: &egui::Context) {
        self.help_window(ctx);
        self.prefs_window(ctx);
    }

    fn help_window(&mut self, ctx: &egui::Context) {
        if !self.help_open {
            return;
        }
        let mut close = false;
        let half = SHORTCUTS.len().div_ceil(2);
        let columns = [&SHORTCUTS[..half], &SHORTCUTS[half..]];
        // each column's keys take as much room as its widest; the descriptions line up after them.
        let keys_w = columns.map(|c| c.iter().map(|(k, _)| keys_width(ctx, k)).fold(0.0, f32::max) + 20.0);
        let col_w = keys_w.map(|k| k + 230.0);
        window("help-window").show(ctx, |ui| {
            ui.set_width(col_w[0] + 32.0 + col_w[1]);
            close = window_header(ui, "Ajuda e atalhos");
            ui.add_space(8.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing = vec2(32.0, 4.0);
                for (i, column) in columns.iter().enumerate() {
                    ui.vertical(|ui| {
                        ui.set_width(col_w[i]);
                        for (keys, what) in column.iter() {
                            shortcut_row(ui, col_w[i], keys_w[i], keys, what);
                        }
                    });
                }
            });
            ui.add_space(12.0);
            ui.label(RichText::new("Atalhos de uma letra não disparam com o foco num campo de texto.").font(text::label()).color(TEXT_3));
        });
        if close {
            self.help_open = false;
        }
    }

    // what is global and exists today: the input that listening hears, the count-in, the metronome, the tab's zoom.
    fn prefs_window(&mut self, ctx: &egui::Context) {
        if !self.prefs_open {
            return;
        }
        let mut close = false;
        let mut device = self.device;
        let mut channel = self.input_channel;
        let mut count_in = self.count_in_on;
        let mut metronome = self.cur.sound.click_over_music;
        let mut reset_zoom = false;
        let mut rescan = false;
        let width = 520.0;
        window("prefs-window").show(ctx, |ui| {
            ui.set_width(width);
            close = window_header(ui, "Preferências");

            section(ui, "Escuta", 0.0);
            caption(ui, "A entrada de áudio onde a guitarra chega: a pedaleira, pela USB.");
            ui.add_space(4.0);
            if self.devices.is_empty() {
                setting_row(ui, "Entrada", |ui| {
                    rescan = widgets::secondary_button(ui, "Procurar de novo", 40.0, true).clicked();
                    ui.label(RichText::new("nenhuma encontrada").font(text::label()).color(TEXT_3));
                });
            } else {
                setting_row(ui, "Entrada", |ui| {
                    let name = self.devices.get(device).map(|d| d.1.clone()).unwrap_or_default();
                    egui::ComboBox::from_id_salt("pref-device").width(320.0).selected_text(name).show_ui(ui, |ui| {
                        for (i, (_, name)) in self.devices.iter().enumerate() {
                            ui.selectable_value(&mut device, i, name);
                        }
                    });
                });
            }
            setting_row(ui, "Canal", |ui| {
                egui::ComboBox::from_id_salt("pref-channel").width(320.0).selected_text(channel.label()).show_ui(ui, |ui| {
                    for c in InputChannel::ALL {
                        ui.selectable_value(&mut channel, c, c.label());
                    }
                });
            });

            ui.add_space(8.0);
            section(ui, "Tocar", 0.0);
            setting_row(ui, "Contagem de 5 s antes de tocar (C)", |ui| {
                if widgets::switch(ui, count_in, true, true).clicked() {
                    count_in = !count_in;
                }
            });
            setting_row(ui, "Metrônomo por cima da música (M)", |ui| {
                if widgets::switch(ui, metronome, true, true).clicked() {
                    metronome = !metronome;
                }
            });

            ui.add_space(8.0);
            section(ui, "Tablatura", 0.0);
            let zoom = format!("Zoom {}%", (self.zoom * 100.0).round());
            setting_row(ui, &zoom, |ui| {
                reset_zoom = widgets::secondary_button(ui, "Voltar a 100%", 40.0, (self.zoom - 1.0).abs() > 0.001).clicked();
            });
            caption(ui, "Ctrl + roda do mouse sobre a tab, Ctrl + / − e Ctrl+0 também mudam o zoom.");
        });

        if rescan {
            self.load_devices();
        }
        if device != self.device {
            self.device = device;
            self.device_picked = true;
            // the input open listens on the device picked from now on.
            if self.input.is_some() {
                self.stop_listening();
                self.start_listening();
            }
        }
        if channel != self.input_channel {
            self.input_channel = channel;
            if let Some(input) = &self.input {
                input.set_channel(channel);
            }
        }
        if count_in != self.count_in_on {
            self.count_in_on = count_in;
            self.save_session();
        }
        if metronome != self.cur.sound.click_over_music {
            self.set_metronome(metronome);
        }
        if reset_zoom {
            self.scroll_to = Some(self.scroll_now / self.zoom);
            self.scroll_anim = None;
            self.zoom = 1.0;
            Zoom::save(1.0);
        }
        if close {
            self.prefs_open = false;
        }
    }
}

// ---------------------------------------------------------------------- pieces

fn vista_button_width(p: &Painter, label: &str, keys: bool) -> f32 {
    let kbd = if keys { 10.0 + 20.0 } else { 0.0 };
    12.0 + 22.0 + 8.0 + text_width(p, label, &text::control()) + kbd + 12.0
}

fn vista_width(p: &Painter, keys: bool) -> f32 {
    4.0 + vista_button_width(p, "Tablatura", keys) + 4.0 + vista_button_width(p, "Highway", keys) + 4.0
}

// the chip's dot, state text and its colour (§3's table).
fn chip_look(state: ChipState) -> (Color32, &'static str, Color32) {
    match state {
        ChipState::Saved => (HIT, "salvo", TEXT_2),
        ChipState::Auto => (HIT, "timbre da aba", TEXT_2),
        ChipState::Changed => (WARN, "alterado", WARN_TEXT),
        ChipState::Bypass => (TEXT_3, "bypass", TEXT_2),
        ChipState::Disconnected => (TEXT_OFF, "desconectada", TEXT_3),
    }
}

fn chip_width(p: &Painter, chip: &PedalChip) -> f32 {
    let (_, state, _) = chip_look(chip.state);
    let row = 9.0 + 7.0 + text_width(p, &chip.preset, &text::chip_value()) + 8.0 + text_width(p, state, &text::label());
    let over = text_width(p, "PEDALEIRA", &text::overline());
    12.0 + 26.0 + 10.0 + row.max(over) + 16.0
}

fn paint_chip(p: &Painter, rect: Rect, chip: &PedalChip, open: bool, hovered: bool) {
    let (fill, stroke) = if open {
        (BG_3, Stroke::new(2.0, ACCENT))
    } else if hovered {
        (BG_3, Stroke::new(1.0, LINE_STRONG))
    } else {
        (BG_2, Stroke::new(1.0, LINE))
    };
    p.rect(rect, radius::LG, fill, stroke, StrokeKind::Inside);
    let disconnected = chip.state == ChipState::Disconnected;
    let ic: Icon = if disconnected { icon::pedal_off } else { icon::pedal };
    ic(p, Rect::from_center_size(pos2(rect.left() + 12.0 + 13.0, rect.center().y), vec2(26.0, 26.0)), if disconnected { TEXT_3 } else { TEXT_2 });
    let x = rect.left() + 12.0 + 26.0 + 10.0;
    widgets::overline(p, pos2(x, rect.top() + 14.0), Align2::LEFT_CENTER, "Pedaleira", TEXT_3);
    let (dot, state, state_color) = chip_look(chip.state);
    let y = rect.top() + 36.0;
    p.circle_filled(pos2(x + 4.5, y), 4.5, dot);
    let preset = p.text(pos2(x + 9.0 + 7.0, y), Align2::LEFT_CENTER, &chip.preset, text::chip_value(), if disconnected { TEXT_3 } else { TEXT_1 });
    p.text(pos2(preset.right() + 8.0, y + 1.0), Align2::LEFT_CENTER, state, text::label(), state_color);
}

/// A small tag (instrument, "EM ABA"): 13 semibold in a 22-high box.
fn tag(p: &Painter, pos: Pos2, anchor: Align2, label: &str, fg: Color32, fill: Option<Color32>, outline: Option<Color32>) -> Rect {
    let font = font::ui_semibold(13.0);
    let rect = anchor.anchor_size(pos, vec2(text_width(p, label, &font) + 14.0, 22.0));
    p.rect(rect, radius::XS, fill.unwrap_or(Color32::TRANSPARENT), outline.map_or(Stroke::NONE, |c| Stroke::new(1.0, c)), StrokeKind::Inside);
    p.text(rect.center(), Align2::CENTER_CENTER, label, font, fg);
    rect
}

// "2 guit", "baixo", "bat": what the song has, short so the artist keeps the room; the row's tooltip spells it out.
fn instrument_summary(tracks: &[SearchTrack]) -> (Vec<String>, String) {
    let (mut guitars, mut basses, mut drums) = (0, 0, 0);
    for t in tracks {
        let i = t.instrument.to_lowercase();
        if i.contains("drum") || i.contains("percussion") {
            drums += 1;
        } else if i.contains("bass") {
            basses += 1;
        } else if i.contains("guitar") {
            guitars += 1;
        }
    }
    let (mut tags, mut full) = (vec![], vec![]);
    if guitars > 0 {
        tags.push(if guitars == 1 { "guit".to_owned() } else { format!("{guitars} guit") });
        full.push(if guitars == 1 { "1 guitarra".to_owned() } else { format!("{guitars} guitarras") });
    }
    if basses > 0 {
        tags.push(if basses == 1 { "baixo".to_owned() } else { format!("{basses} baixos") });
        full.push(if basses == 1 { "1 baixo".to_owned() } else { format!("{basses} baixos") });
    }
    if drums > 0 {
        tags.push("bat".into());
        full.push("bateria".into());
    }
    (tags, full.join(" · "))
}

fn list_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(BG_POPOVER)
        .stroke(Stroke::new(1.0, LINE_STRONG))
        .corner_radius(16)
        .shadow(egui::Shadow { offset: [0, 14], blur: 36, spread: 0, color: SHADOW })
        .inner_margin(12)
}

fn section(ui: &mut Ui, label: &str, indent: f32) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
    widgets::overline(ui.painter(), pos2(r.left() + indent, r.center().y), Align2::LEFT_CENTER, label, TEXT_3);
}

fn caption(ui: &mut Ui, s: &str) {
    ui.label(RichText::new(s).font(text::caption()).color(TEXT_3));
}

// an empty state inside the list: a line in `TEXT_1` and an explanation under it.
fn message(ui: &mut Ui, title: &str, detail: &str) {
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        ui.vertical(|ui| {
            ui.label(RichText::new(title).font(text::body()).color(TEXT_1));
            if !detail.is_empty() {
                ui.label(RichText::new(detail).font(text::label()).color(TEXT_3));
            }
        });
    });
    ui.add_space(10.0);
}

// the popover look for the windows (§9): `BG_POPOVER`, `LINE_STRONG`, radius 14, in the middle of the window.
fn window(id: &str) -> egui::Window<'static> {
    egui::Window::new(id.to_owned())
        .id(Id::unique(id.to_owned()))
        .title_bar(false)
        .resizable(false)
        .collapsible(false)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .frame(
            egui::Frame::new()
                .fill(BG_POPOVER)
                .stroke(Stroke::new(1.0, LINE_STRONG))
                .corner_radius(radius::XL)
                .shadow(egui::Shadow { offset: [0, 14], blur: 36, spread: 0, color: SHADOW })
                .inner_margin(24),
        )
}

// the window's title and its ✗; gives back whether the ✗ was clicked.
fn window_header(ui: &mut Ui, title: &str) -> bool {
    let mut close = false;
    ui.horizontal(|ui| {
        ui.set_min_height(size::TARGET_MIN);
        ui.label(RichText::new(title).font(text::heading()).color(TEXT_1));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            close = widgets::icon_button(ui, icon::close, size::TARGET_MIN, false).on_hover_text("Fechar (Esc)").clicked();
        });
    });
    ui.add_space(4.0);
    close
}

// a setting: its name on the left, its control on the right.
fn setting_row(ui: &mut Ui, label: &str, control: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(48.0);
        ui.label(RichText::new(label).font(text::body()).color(TEXT_1));
        ui.with_layout(Layout::right_to_left(Align::Center), control);
    });
}

// §12, as the help window lists it. A key in a box; a part starting with a space is plain text between keys.
const SHORTCUTS: &[(&[&str], &str)] = &[
    (&["Espaço"], "Tocar / pausar"),
    (&["←", " / ", "→"], "Compasso anterior / próximo"),
    (&["↑", " / ", "↓"], "Velocidade ±5%"),
    (&["L"], "Loop do trecho"),
    (&["W"], "Esperar a nota (Highway)"),
    (&["E"], "Escuta"),
    (&["M"], "Metrônomo"),
    (&["C"], "Contagem"),
    (&["S"], "Abrir / fechar o som"),
    (&["Shift", " + ", "S"], "Próxima fonte do som"),
    (&["1", " / ", "2"], "Tablatura / Highway"),
    (&["/"], "Buscar"),
    (&["P"], "Pedaleira"),
    (&["B"], "Bypass"),
    (&["F"], "Modo foco"),
    (&["?"], "Ajuda e atalhos"),
    (&["Ctrl+T"], "Nova aba (abre a busca)"),
    (&["Ctrl+W"], "Fecha a aba"),
    (&["Ctrl+Tab", " / ", "Ctrl+Shift+Tab"], "Próxima / anterior aba"),
    (&["Ctrl+1", " … ", "9"], "Vai para a aba N"),
    (&["Ctrl+Shift+T"], "Reabre a última aba fechada"),
    (&["Esc"], "Fecha o que estiver aberto"),
];

// how wide a shortcut's keys draw: a key's box is its text plus 10, at least 20 (`widgets::kbd`).
fn keys_width(ctx: &egui::Context, keys: &[&str]) -> f32 {
    ctx.fonts_mut(|f| {
        keys.iter()
            .map(|k| {
                if k.starts_with(' ') {
                    f.layout_no_wrap(k.to_string(), text::label(), TEXT_3).size().x
                } else {
                    (f.layout_no_wrap(k.to_string(), text::kbd(), TEXT_3).size().x + 10.0).max(20.0)
                }
            })
            .sum()
    })
}

fn shortcut_row(ui: &mut Ui, width: f32, keys_w: f32, keys: &[&str], what: &str) {
    let (r, _) = ui.allocate_exact_size(vec2(width, 34.0), Sense::hover());
    let p = ui.painter();
    let mut x = r.left();
    for k in keys {
        if k.starts_with(' ') {
            let t = p.text(pos2(x, r.center().y), Align2::LEFT_CENTER, k, text::label(), TEXT_3);
            x = t.right();
        } else {
            x = widgets::kbd(p, pos2(x, r.center().y), Align2::LEFT_CENTER, k).right();
        }
    }
    let label_x = r.left() + keys_w;
    let what = widgets::elide(p, what, &text::body(), r.right() - label_x);
    p.text(pos2(label_x, r.center().y), Align2::LEFT_CENTER, what, text::body(), TEXT_1);
}

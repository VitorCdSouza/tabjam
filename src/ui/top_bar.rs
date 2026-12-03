//! The top bar (docs/ui-handoff.md §3): the logo and the view on the left, the search in the exact middle, the pedal
//! chip and the icon buttons on the right; and the search list over the middle (§8), the help and preferences windows.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, Key, Layout, Order, Rect, RichText, Sense, Stroke, StrokeKind, TextEdit, Ui,
    UiBuilder, pos2, vec2,
};

use super::App;
use super::theme::{self, BG, BRASS, FAINT, INK, ROW, RUST, SUBTLE, bold, mono};
use crate::songsterr::{self, SearchDifficulty, SearchSong};
use crate::state::History;

type SearchReply = (u64, Result<Vec<SearchSong>, String>, bool);

/// The search's own state: the text, the filter, the answers.
pub struct SearchState {
    pub text: String,
    pub difficulty: SearchDifficulty,
    pub searched: Option<String>,
    pub results: Vec<SearchSong>,
    pub filtered: bool,
    pub showing_history: bool,
    pub status: Option<(String, bool)>,
    pub results_count: String,
    /// The list is open over the middle.
    pub open: bool,
    pub typing_at: Option<Instant>,
    pub version: u64,
    pub rx: (Sender<SearchReply>, Receiver<SearchReply>),
    pub focus: bool,
    pub pill_rect: Rect,
}

impl Default for SearchState {
    fn default() -> Self {
        SearchState {
            text: String::new(),
            difficulty: SearchDifficulty::Any,
            searched: None,
            results: vec![],
            filtered: false,
            showing_history: true,
            status: None,
            results_count: String::new(),
            open: false,
            typing_at: None,
            version: 0,
            rx: channel(),
            focus: false,
            pill_rect: Rect::NOTHING,
        }
    }
}

impl App {
    /// Opens the search list with the field focused (/ and Ctrl+T).
    pub(super) fn open_search(&mut self) {
        self.search.open = true;
        self.search.focus = true;
    }

    pub(super) fn close_search(&mut self) {
        self.leave_search();
    }

    pub(super) fn poll_search(&mut self) {
        while let Ok((version, result, filtered)) = self.search.rx.1.try_recv() {
            if version != self.search.version {
                continue;
            }
            match result {
                Ok(results) => {
                    self.net_error = None;
                    self.search.results_count = if results.len() == 1 { "1 música".into() } else { format!("{} músicas", results.len()) };
                    self.search.status = results.is_empty().then(|| (format!("nada encontrado para “{}”", self.search.text.trim()), false));
                    self.search.results = results;
                    self.search.filtered = filtered;
                    self.search.showing_history = false;
                }
                Err(e) => {
                    // a failed search can be asked again with Enter.
                    self.search.searched = None;
                    self.net_error = Some(e.clone());
                    self.search_failed(e);
                }
            }
        }
        if let Some(at) = self.search.typing_at
            && at.elapsed() >= Duration::from_millis(400)
        {
            self.search.typing_at = None;
            self.run_search();
        }
    }

    /// The help and preferences windows (§9), opened from the top bar.
    pub(super) fn windows(&mut self, _ctx: &egui::Context) {}

    pub(super) fn top_bar(&mut self, ui: &mut Ui) {
        let full = ui.max_rect();
        ui.horizontal(|ui| {
            if theme::tab(ui, "normal", !self.following, true).on_hover_text("a tablatura").clicked() {
                self.set_mode(false);
            }
            if theme::tab(ui, "following", self.following, true)
                .on_hover_text("as notas da faixa descendo pelas cordas até a linha onde soam")
                .clicked()
            {
                self.set_mode(true);
            }
        });
        // the search in the middle, a pill with the difficulty beside it.
        let pill_w = (full.width() - 420.0 - 184.0).clamp(260.0, 760.0 - 184.0);
        let total = pill_w + 14.0 + 170.0;
        let left = full.center().x - total / 2.0;
        let pill = Rect::from_min_size(pos2(left, full.center().y - 18.0), vec2(pill_w, 36.0));
        self.search.pill_rect = pill;
        let focused = self.egui.memory(|m| m.has_focus(egui::Id::new("search-box")));
        let p = ui.painter();
        let go = Rect::from_min_max(pos2(pill.right() - 56.0, pill.top()), pill.max);
        let go_resp = ui.interact(go, ui.scope_id().with("search-go"), Sense::click()).on_hover_text("buscar");
        p.rect_filled(go, CornerRadius { nw: 0, sw: 0, ne: 18, se: 18 }, if go_resp.hovered() { FAINT } else { ROW });
        p.line_segment([go.left_top(), go.left_bottom()], Stroke::new(1.0, FAINT));
        p.rect_stroke(pill, 18.0, Stroke::new(1.0, if focused { BRASS } else { FAINT }), StrokeKind::Inside);
        // a magnifier: a ring and its handle.
        let c = go.center() + vec2(-2.0, -2.0);
        p.circle_stroke(c, 5.5, Stroke::new(1.5, INK));
        p.line_segment([c + vec2(4.0, 4.0), c + vec2(8.5, 8.5)], Stroke::new(1.5, INK));
        if go_resp.clicked() {
            self.search.typing_at = None;
            self.search.open = true;
            self.search.searched = None;
            self.run_search();
        }

        let text_rect = Rect::from_min_max(pos2(pill.left() + 16.0, pill.top()), pos2(go.left() - 30.0, pill.bottom()));
        let edit = ui.put(
            text_rect,
            TextEdit::singleline(&mut self.search.text)
                .id(egui::Id::new("search-box"))
                .hint_text(RichText::new("buscar artista, música ou link").color(FAINT))
                .frame(egui::Frame::NONE)
                .vertical_align(Align::Center)
                .font(mono(13.0))
                .text_color(INK)
                .desired_width(text_rect.width()),
        );
        if self.search.focus {
            self.search.focus = false;
            edit.request_focus();
        }
        if edit.gained_focus() || edit.clicked() {
            self.search.open = true;
        }
        if edit.changed() {
            self.search.open = true;
            self.search.typing_at = (self.search.text.trim().chars().count() >= 2).then(Instant::now);
            // with nothing searched the search lists the recent songs; clearing the box brings them back.
            if self.search.text.trim().is_empty() {
                self.search.version += 1;
                self.search.searched = None;
                self.show_history();
            }
        }
        if edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            self.search.typing_at = None;
            self.search.open = true;
            self.run_search();
            edit.request_focus();
        }
        if focused && ui.input(|i| i.key_pressed(Key::Escape)) {
            self.search.open = false;
        }
        // the x inside the box clears it, which brings the recent songs back.
        if !self.search.text.is_empty() {
            let x = Rect::from_center_size(pos2(go.left() - 16.0, pill.center().y), vec2(22.0, 22.0));
            let r = ui.interact(x, ui.scope_id().with("search-clear"), Sense::click()).on_hover_text("limpar");
            if r.hovered() {
                ui.painter().rect_filled(x, 6.0, ROW);
            }
            theme::cross(ui.painter(), x.center(), 4.0, if r.hovered() { INK } else { SUBTLE });
            if r.clicked() {
                self.search.text.clear();
                self.search.version += 1;
                self.search.searched = None;
                self.show_history();
                edit.request_focus();
            }
        }

        // songsterr's difficulty filter: it keeps the songs with a guitar part at the level picked.
        let combo_rect = Rect::from_min_size(pos2(pill.right() + 14.0, pill.center().y - 12.0), vec2(170.0, 24.0));
        let options: Vec<(SearchDifficulty, String)> = SearchDifficulty::ALL.iter().map(|d| (*d, d.label().to_owned())).collect();
        let mut difficulty = self.search.difficulty;
        let changed = ui
            .scope_builder(UiBuilder::new().max_rect(combo_rect), |ui| theme::combo(ui, "difficulty", 150.0, &mut difficulty, &options))
            .inner;
        if changed {
            // a new level searches the text in the box again; with nothing typed the recent songs stay.
            self.search.difficulty = difficulty;
            self.search.typing_at = None;
            self.run_search();
        }
    }

    pub(super) fn search_overlay(&mut self, ctx: &egui::Context) {
        if !self.search.open || self.focus {
            return;
        }
        let pill = self.search.pill_rect;
        let area = egui::Area::new(egui::Id::new("search-dropdown"))
            .order(Order::Foreground)
            .fixed_pos(pos2(pill.left(), pill.bottom() + 16.0))
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(BG)
                    .stroke(Stroke::new(1.0, FAINT))
                    .corner_radius(10.0)
                    .shadow(egui::Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(160) })
                    .inner_margin(egui::Margin { left: 6, right: 10, top: 8, bottom: 10 })
                    .show(ui, |ui| {
                        ui.set_width(pill.width() - 16.0);
                        ui.horizontal(|ui| {
                            ui.add_space(10.0);
                            if let Some((text, error)) = &self.search.status {
                                ui.label(RichText::new(text).color(if *error { RUST } else { FAINT }));
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                theme::faint(ui, &self.search.results_count);
                            });
                        });
                        egui::ScrollArea::vertical().max_height(500.0).auto_shrink([false, true]).show(ui, |ui| {
                            self.result_rows(ui);
                        });
                    });
            });
        // a click anywhere but on the search folds the list away.
        let clicked_outside = ctx.input(|i| i.pointer.any_pressed())
            && ctx.input(|i| i.pointer.interact_pos()).is_some_and(|p| !area.response.rect.contains(p) && !pill.expand2(vec2(200.0, 4.0)).contains(p))
            && !egui::Popup::is_any_open(ctx);
        if clicked_outside {
            self.search.open = false;
        }
    }

    fn result_rows(&mut self, ui: &mut Ui) {
        let mut open: Option<(SearchSong, Option<usize>)> = None;
        let mut forget: Option<i64> = None;
        if self.search.showing_history {
            if self.history.is_empty() {
                return;
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add_space(10.0);
                ui.label(RichText::new("Recent searches").font(bold(13.0)).color(INK));
            });
            ui.add_space(4.0);
            for song in &self.history {
                let (row, x) = result_row(ui, song, None, Some(song.song_id) == self.active_song_id(), true);
                if x {
                    forget = Some(song.song_id);
                } else if row {
                    open = Some((song.clone(), None));
                }
            }
        } else {
            for song in &self.search.results {
                // filtered results open on the part that met the difficulty, as songsterr's do.
                let track = if self.search.filtered { song.default_track.and_then(|t| usize::try_from(t).ok()) } else { None };
                if result_row(ui, song, track, Some(song.song_id) == self.active_song_id(), false).0 {
                    open = Some((song.clone(), track));
                }
            }
        }
        if let Some(id) = forget {
            self.history.retain(|h| h.song_id != id);
            History::save(&self.history);
        }
        if let Some((song, track)) = open {
            // picking a song closes the search, so the sheet it opens is in full view.
            self.leave_search();
            self.open_song(song.song_id, Some(song), track, false);
        }
    }

    // runs on Enter and when typing pauses; the same text twice in a row is not asked again.
    pub(super) fn run_search(&mut self) {
        let q = self.search.text.trim().to_owned();
        let key = format!("{q}\n{:?}", self.search.difficulty);
        if q.is_empty() || self.search.searched.as_deref() == Some(&key) {
            return;
        }
        self.search.searched = Some(key);
        if q.to_lowercase().contains("songsterr.com/") {
            match songsterr::parse_song_id(&q) {
                Some(id) => {
                    self.leave_search();
                    self.open_song(id, None, None, false);
                }
                None => self.search_failed("não achei o id da música (-s<número>) nesse link".into()),
            }
            return;
        }
        self.search.version += 1;
        let version = self.search.version;
        // a search under way keeps the previous results until its own arrive, so typing does not blink the list.
        self.search.status = Some(("buscando…".into(), false));
        let (client, tx, wake, difficulty) = (self.client.clone(), self.search.rx.0.clone(), self.egui.clone(), self.search.difficulty);
        std::thread::spawn(move || {
            let result = client.search(&q, difficulty);
            let _ = tx.send((version, result, difficulty != SearchDifficulty::Any));
            wake.request_repaint();
        });
    }

    fn search_failed(&mut self, text: String) {
        self.search.status = Some((text, true));
        self.search.results.clear();
        self.search.results_count.clear();
        self.search.showing_history = false;
    }

    fn show_history(&mut self) {
        self.search.showing_history = true;
        self.search.status = None;
        self.search.results_count.clear();
    }

    // a picked song closes the list and leaves the box, so the keys go back to the player.
    fn leave_search(&mut self) {
        self.search.open = false;
        self.egui.memory_mut(|m| m.surrender_focus(egui::Id::new("search-box")));
    }
}

// a search result is two lines; the one under the cursor sits on the row band, the open song with a brass bar. Gives
// back whether the row was clicked, and whether its x (recent songs only) was.
fn result_row(ui: &mut Ui, song: &SearchSong, _track: Option<usize>, selected: bool, forgettable: bool) -> (bool, bool) {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, 40.0), Sense::click());
    let p = ui.painter();
    if response.hovered() || selected {
        p.rect_filled(rect, 0.0, ROW);
    }
    if selected {
        p.rect_filled(Rect::from_min_size(rect.min, vec2(2.0, rect.height())), 0.0, BRASS);
    }
    let right_pad = if forgettable { 34.0 } else { 8.0 };
    let text_left = rect.left() + 10.0;
    let mut title_right = rect.right() - right_pad;
    if let Some(level) = song.difficulty() {
        // eight dots with the first `level` filled, as songsterr marks a song's difficulty.
        let x0 = rect.right() - right_pad - 8.0 * 6.0;
        for i in 1..=8 {
            p.circle_filled(pos2(x0 + (i - 1) as f32 * 6.0 + 2.0, rect.top() + 11.0), 2.0, if i <= level { BRASS } else { FAINT });
        }
        title_right = x0 - 8.0;
    }
    let title_font = if selected { bold(13.0) } else { mono(13.0) };
    let title = elide(ui, &song.title, &title_font, title_right - text_left);
    p.text(pos2(text_left, rect.top() + 11.0), Align2::LEFT_CENTER, title, title_font, INK);
    // songs opened by id or link come into the history without their instruments.
    let (brief, full) = song.tracks.as_ref().map(|t| instrument_summary(t)).unwrap_or_default();
    let brief_w = theme::text_width(ui, &brief, &mono(13.0));
    p.text(pos2(rect.right() - right_pad, rect.top() + 29.0), Align2::RIGHT_CENTER, &brief, mono(13.0), FAINT);
    let artist = elide(ui, &song.artist, &mono(13.0), rect.width() - right_pad - brief_w - 26.0);
    p.text(pos2(text_left, rect.top() + 29.0), Align2::LEFT_CENTER, artist, mono(13.0), FAINT);
    let mut forget = false;
    if forgettable && response.hovered() || forgettable && ui.rect_contains_pointer(rect) {
        let x = Rect::from_center_size(pos2(rect.right() - 18.0, rect.center().y), vec2(24.0, 24.0));
        let xr = ui.interact(x, ui.scope_id().with(("forget", song.song_id)), Sense::click()).on_hover_text("tirar do histórico");
        if xr.hovered() {
            ui.painter().circle_filled(x.center(), 12.0, FAINT);
        }
        theme::cross(ui.painter(), x.center(), 4.0, INK);
        forget = xr.clicked();
    }
    let response = if song.tracks.is_some() { response.on_hover_text(format!("{} · {full}", song.artist)) } else { response };
    (response.clicked() && !forget, forget)
}

fn elide(ui: &Ui, text: &str, font: &egui::FontId, width: f32) -> String {
    if theme::text_width(ui, text, font) <= width {
        return text.to_owned();
    }
    let mut s: String = text.to_owned();
    while !s.is_empty() && theme::text_width(ui, &format!("{s}…"), font) > width {
        s.pop();
    }
    format!("{s}…")
}

// "6g 1b bat", short as fretdeck's source tags so the artist keeps the room; the row's tooltip spells it out.
fn instrument_summary(tracks: &[songsterr::SearchTrack]) -> (String, String) {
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
    let (mut brief, mut full) = (vec![], vec![]);
    if guitars > 0 {
        brief.push(format!("{guitars}g"));
        full.push(if guitars == 1 { "1 guitarra".to_owned() } else { format!("{guitars} guitarras") });
    }
    if basses > 0 {
        brief.push(format!("{basses}b"));
        full.push(if basses == 1 { "1 baixo".to_owned() } else { format!("{basses} baixos") });
    }
    if drums > 0 {
        brief.push("bat".into());
        full.push("bateria".into());
    }
    (brief.join(" "), full.join(" · "))
}

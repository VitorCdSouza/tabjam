//! The song's sound (docs/ui-handoff-som.md): the "Som" button in the transport, its popover, and what reaches the
//! player — the source, the parts taken out, the volumes, the click, and the user's recording as it is read and
//! separated (`crate::audio::recording`).
//!
//! The expected note, the cursor and the highway never change with the source: they come from the tab.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};

use eframe::egui::{self, Align2, CursorIcon, Id, Order, Painter, Rect, Response, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use super::song_strip::track_codes;
use super::transport::tempo_at;
use super::widgets::{self, icon};
use super::{App, COUNT_IN_SECONDS, Song};
use crate::audio::player::{Click, Sound, metronome_clicks};
use crate::audio::recording::{self, Load, Progress};
use crate::audio::youtube::{self, Download, Search, Video};
use crate::audio::align::{self, Warp};
use crate::sound::{ClickSubdivision, SoundSource, Stem, code_label};
use crate::theme::{color::*, font, radius, size, text};

// the switches of the popover: 44 × 26.
const SWITCH: [f32; 2] = [44.0, 26.0];
// the sync's step, and the step with Shift held.
const SYNC_STEP: i32 = 10;
const SYNC_BIG_STEP: i32 = 100;
// how far the output's correction goes either way: past any Bluetooth headphones' latency.
const OUTPUT_FIX_RANGE: i32 = 1000;
// how far the sync goes either way: two minutes.
const SYNC_RANGE: i32 = 120_000;
// how much of the tab the sync has to have placed by its harmony (0 to 1) to be taken as sure.
const SURE: f32 = 0.4;

/// The popover's state, the file chooser, and the front tab's recording.
#[derive(Default)]
pub struct SoundUi {
    pub open: bool,
    // the Sound button and the transport's top: the popover's right edge is the button's, 8 over the transport.
    anchor: Option<(Rect, f32)>,
    // the file chooser, open on a thread: the tab it was opened for, and its answer.
    pick: Option<(u64, Receiver<Option<PathBuf>>)>,
    // the front tab's recording as it is read and separated, and the last version the player got.
    load: Option<Load>,
    given: u32,
    // the count-in under way, and how many of its clicks have sounded.
    counting: bool,
    count_clicks: u32,
    // the recording being picked again ("Trocar"), the YouTube search (its words, as asked, and its state) and the
    // download under way, for the tab it was started in.
    choosing: bool,
    query: String,
    search: Option<(String, Arc<Mutex<Search>>)>,
    download: Option<(u64, Video, Arc<Mutex<Download>>)>,
    download_error: Option<String>,
    // the search made on its own for a song without a recording, for the tab it was started in.
    auto: Option<(u64, Arc<Mutex<Search>>)>,
    // the sync being found for a file, and its answer: the map and how much of the tab it placed for sure.
    align: Option<(PathBuf, Receiver<Found>)>,
}

/// Each track's part of the recording, its name in the popover's list, and whether it is a vocal track.
pub fn song_stems(song: &Song) -> (Vec<Stem>, Vec<String>, Vec<bool>) {
    let kinds: Vec<(&str, bool, bool)> = song
        .score
        .tracks
        .iter()
        .enumerate()
        .map(|(i, t)| (song.meta.tracks.get(i).map(|m| m.instrument.as_str()).unwrap_or(""), t.is_drums, t.is_vocal))
        .collect();
    let codes = track_codes(&kinds);
    let stems = codes.iter().map(|c| Stem::of_code(c)).collect();
    let names = codes.iter().zip(&song.score.tracks).map(|(c, t)| code_label(c).unwrap_or_else(|| t.name.clone())).collect();
    let vocal = song.score.tracks.iter().map(|t| t.is_vocal).collect();
    (stems, names, vocal)
}

fn source_icon(source: SoundSource) -> widgets::Icon {
    match source {
        SoundSource::Original => icon::wave,
        SoundSource::Midi => icon::keys,
        SoundSource::ClickOnly => icon::metronome,
    }
}

// the sync's answer: the map from tab to recording, and how much of the tab it placed for sure.
type Found = Option<(Warp, f32)>;

impl App {
    // ------------------------------------------------------------------ to the player

    /// The front tab's sound reaches the player: source, parts, volumes, click, recording and the tracks muted.
    pub(super) fn apply_sound(&mut self) {
        self.sync_recording();
        let s = &self.cur.sound;
        if let Some(p) = &self.player {
            p.set_sound(Sound {
                source: s.source,
                removed_stems: s.removed_stems.iter().copied().collect(),
                music: s.music_volume,
                click: s.click_gain(),
                clicking: s.clicking(),
                warp: (!s.sync_map.is_empty()).then(|| Arc::new(Warp::new(s.sync_map.iter().map(|&(t, r)| (t as f64, r as f64)).collect()))),
                offset_ms: s.sync_offset_ms as f64,
            });
        }
        self.apply_mutes();
    }

    /// The metronome's clicks for the front tab's song, with the click's accent and subdivision.
    pub(super) fn apply_clicks(&self) {
        let Some(p) = &self.player else { return };
        p.set_clicks(self.cur.song.as_ref().map(|s| metronome_clicks(&s.score, &s.timeline, self.click)).unwrap_or_default());
    }

    /// After any change to the front tab's sound: kept for its song, and played.
    pub(super) fn sound_changed(&mut self) {
        if let Some(id) = self.active_song_id() {
            self.sound_store.put(id, &self.cur.sound);
        }
        self.apply_sound();
    }

    // the front tab's file is read, and separated, while the tab has one; another file starts over.
    fn sync_recording(&mut self) {
        let want = self.cur.sound.audio_file.clone().filter(|_| self.cur.song.is_some());
        let same = match (&self.sound_ui.load, &want) {
            (Some(l), Some(w)) => &l.path == w,
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        let ctx = self.egui.clone();
        self.sound_ui.load = want.map(|path| Load::start(path, move || ctx.request_repaint()));
        self.sound_ui.given = 0;
        if let Some(p) = &self.player {
            p.set_recording(None);
        }
    }

    /// Every frame: the file chooser's answer, a file dropped on the window, the newest recording to the player, and
    /// the count-in's clicks.
    pub(super) fn poll_sound(&mut self, ctx: &egui::Context) {
        if let Some((key, rx)) = &self.sound_ui.pick
            && let Ok(answer) = rx.try_recv()
        {
            let key = *key;
            self.sound_ui.pick = None;
            if let Some(path) = answer
                && self.tabs.get(self.active).is_some_and(|t| t.key == key)
            {
                self.set_audio_file(path);
            }
        }
        // a file dropped with the Original source picked is this song's recording.
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        if self.cur.song.is_some()
            && self.cur.sound.source == SoundSource::Original
            && let Some(path) = dropped.into_iter().find(|p| recording::is_audio(p))
        {
            self.set_audio_file(path);
        }
        if let Some(load) = &self.sound_ui.load {
            let (version, rec) = {
                let s = load.shared.lock().unwrap();
                (s.version, s.recording.clone())
            };
            if version != self.sound_ui.given {
                self.sound_ui.given = version;
                if let Some(p) = &self.player {
                    p.set_recording(rec.clone());
                }
            }
            self.find_sync(rec);
        }
        self.fetch_recording();
        self.poll_youtube();

        // the count-in clicks once a second when the click is on, the first one accented.
        let counting = self.count_end.is_some();
        if counting != self.sound_ui.counting {
            self.sound_ui.counting = counting;
            self.sound_ui.count_clicks = 0;
            if let Some(p) = &self.player {
                p.set_counting(counting);
            }
        }
        if let (Some(left), Some(p)) = (self.count_in_left(), &self.player)
            && self.cur.sound.clicking()
        {
            let elapsed = COUNT_IN_SECONDS as f64 - left;
            let due = (elapsed.max(0.0).floor() as u32 + 1).min(COUNT_IN_SECONDS as u32);
            while self.sound_ui.count_clicks < due {
                let first = self.sound_ui.count_clicks == 0 && self.click.accent_downbeat;
                p.click_now(if first { Click::Accent } else { Click::Beat });
                self.sound_ui.count_clicks += 1;
            }
        }
    }

    // the sync of a file read for the first time is found on a thread: where each moment of the tab falls in it.
    fn find_sync(&mut self, rec: Option<Arc<recording::Recording>>) {
        if let Some((path, rx)) = &self.sound_ui.align
            && let Ok(answer) = rx.try_recv()
        {
            let path = path.clone();
            self.sound_ui.align = None;
            if self.cur.sound.audio_file.as_ref() == Some(&path) {
                self.cur.sound.sync_found_for = Some(path);
                if let Some((warp, sure)) = answer {
                    self.cur.sound.sync_map = warp.points().iter().map(|&(t, r)| (t.round() as i32, r.round() as i32)).collect();
                    self.cur.sound.sync_offset_ms = 0;
                    let when = format!("{:.2} s", warp.start() / 1000.0).replace('.', ",");
                    let pace = (warp.pace() - 1.0) * 100.0;
                    let pace = if pace.abs() < 0.3 {
                        "no andamento da tab".to_owned()
                    } else {
                        format!("{:.1}% mais {}", pace.abs(), if pace > 0.0 { "lenta" } else { "rápida" }).replace('.', ",")
                    };
                    if sure >= SURE {
                        self.toast(super::ToastKind::Success, "Gravação sincronizada com a tab", format!("a tab começa em {when}; a gravação vai {pace}"));
                    } else {
                        self.toast(super::ToastKind::Warn, "Sincronia incerta", format!("a tab parece começar em {when}; ajuste em Som se precisar"));
                    }
                }
                self.sound_changed();
            }
        }
        let Some(rec) = rec else { return };
        let Some(path) = self.cur.sound.audio_file.clone() else { return };
        if self.cur.sound.sync_found_for.as_ref() == Some(&path) || self.sound_ui.align.as_ref().is_some_and(|a| a.0 == path) {
            return;
        }
        let events = self.cur.events.clone();
        if events.is_empty() {
            return;
        }
        let (tx, rx) = channel();
        let ctx = self.egui.clone();
        std::thread::spawn(move || {
            let _ = tx.send(align::align(&rec, &events));
            ctx.request_repaint();
        });
        self.sound_ui.align = Some((path, rx));
    }

    // the search's answer shows by itself; a finished download becomes the tab's recording.
    fn poll_youtube(&mut self) {
        let Some((key, video, state)) = &self.sound_ui.download else { return };
        let done = state.lock().unwrap().clone();
        match done {
            Download::Running(_) => {}
            Download::Done(path) => {
                let (key, video) = (*key, video.clone());
                self.sound_ui.download = None;
                if self.tabs.get(self.active).is_some_and(|t| t.key == key) {
                    self.sound_ui.choosing = false;
                    self.cur.sound.video = Some((video.id, video.title.clone()));
                    self.set_audio_file(path);
                    if !self.sound_ui.open {
                        self.toast(super::ToastKind::Success, "Tocando a gravação do YouTube", video.title);
                    }
                } else if let Some(tab) = self.tabs.iter_mut().find(|t| t.key == key) {
                    // the tab went to the back meanwhile: it plays the recording when it comes to the front.
                    let sound = &mut tab.parked.sound;
                    sound.video = Some((video.id, video.title));
                    sound.audio_file = Some(path);
                    sound.source = SoundSource::Original;
                    sound.sync_map.clear();
                    sound.sync_offset_ms = 0;
                    let (id, sound) = (tab.song_id, sound.clone());
                    self.sound_store.put(id, &sound);
                }
            }
            Download::Failed(why) => {
                self.sound_ui.download = None;
                self.sound_ui.download_error = Some(why);
            }
        }
    }

    // the words the search starts with: the song's artist and title.
    fn default_query(&self) -> String {
        self.cur.song.as_ref().map(|s| format!("{} {}", s.score.artist, s.score.title)).unwrap_or_default()
    }

    fn start_search(&mut self, query: String) {
        if query.trim().is_empty() {
            return;
        }
        let ctx = self.egui.clone();
        let state = youtube::search(query.clone(), move || ctx.request_repaint());
        self.sound_ui.search = Some((query, state));
    }

    fn start_download(&mut self, video: Video) {
        let Some(key) = self.tabs.get(self.active).map(|t| t.key) else { return };
        self.download_for(key, video);
    }

    fn download_for(&mut self, key: u64, video: Video) {
        let ctx = self.egui.clone();
        let state = youtube::download(video.id.clone(), move || ctx.request_repaint());
        self.sound_ui.download_error = None;
        self.sound_ui.download = Some((key, video, state));
    }

    // a song opened without a recording has one looked for on YouTube once: the video whose length is the tab's,
    // downloaded, and the source switched to it when it is in.
    fn fetch_recording(&mut self) {
        if let Some((key, state)) = &self.sound_ui.auto {
            let key = *key;
            let found = state.lock().unwrap().clone();
            let videos = match found {
                Search::Running => return,
                Search::Done(videos) => videos,
                Search::Failed(_) => Vec::new(),
            };
            self.sound_ui.auto = None;
            let front = self.tabs.get(self.active).is_some_and(|t| t.key == key);
            let (song, sound) = match self.tabs.iter().find(|t| t.key == key) {
                Some(_) if front => (self.cur.song.as_ref(), &self.cur.sound),
                Some(t) => (t.parked.song.as_ref(), &t.parked.sound),
                None => return,
            };
            let Some(tab_s) = song.map(|s| s.timeline.end_ms / 1000.0) else { return };
            if sound.audio_file.is_some() || self.sound_ui.download.is_some() {
                return;
            }
            match youtube::best_match(&videos, tab_s) {
                Some(i) => self.download_for(key, videos[i].clone()),
                None if front && !videos.is_empty() => {
                    self.toast(super::ToastKind::Info, "Nenhum vídeo com a duração da tab", "escolha a gravação em Som (S)");
                }
                None => {}
            }
            return;
        }
        let Some(key) = self.tabs.get(self.active).map(|t| t.key) else { return };
        if self.cur.song.is_none() || self.cur.sound.fetched || self.cur.sound.audio_file.is_some() || self.sound_ui.download.is_some() {
            return;
        }
        // without yt-dlp there is nothing to look with; it is looked for again once it is installed.
        if youtube::ytdlp().is_none() {
            return;
        }
        self.cur.sound.fetched = true;
        if let Some(id) = self.active_song_id() {
            self.sound_store.put(id, &self.cur.sound);
        }
        let ctx = self.egui.clone();
        let state = youtube::search(self.default_query(), move || ctx.request_repaint());
        self.sound_ui.auto = Some((key, state));
    }

    // ------------------------------------------------------------------ actions

    pub(super) fn set_source(&mut self, source: SoundSource) {
        if self.cur.song.is_none() || self.cur.sound.source == source {
            return;
        }
        self.cur.sound.source = source;
        self.sound_changed();
    }

    /// Shift+S: the next source, without opening the popover.
    pub(super) fn next_source(&mut self) {
        let next = self.cur.sound.source.next();
        self.set_source(next);
        self.toast(super::ToastKind::Info, format!("Som: {}", next.label()), "");
    }

    /// S: the popover open or closed.
    pub(super) fn toggle_sound(&mut self) {
        self.sound_ui.open = !self.sound_ui.open && self.cur.song.is_some();
    }

    pub(super) fn close_sound(&mut self) -> bool {
        std::mem::take(&mut self.sound_ui.open)
    }

    fn set_audio_file(&mut self, path: PathBuf) {
        // a file of the user's is no video.
        if !path.starts_with(crate::state::cache_dir().join("youtube")) {
            self.cur.sound.video = None;
        }
        self.sound_ui.choosing = false;
        if self.cur.sound.audio_file.as_ref() != Some(&path) {
            self.cur.sound.sync_map.clear();
            self.cur.sound.sync_offset_ms = 0;
        }
        self.cur.sound.audio_file = Some(path);
        self.cur.sound.source = SoundSource::Original;
        self.sound_changed();
    }

    // the system's file chooser, on a thread of its own so the window keeps drawing.
    fn choose_audio_file(&mut self) {
        let Some(tab) = self.tabs.get(self.active) else { return };
        if self.sound_ui.pick.is_some() {
            return;
        }
        let (tx, rx) = channel();
        let ctx = self.egui.clone();
        let dir = self.cur.sound.audio_file.as_ref().and_then(|f| f.parent().map(|d| d.to_owned()));
        std::thread::spawn(move || {
            let mut dialog = rfd::FileDialog::new().set_title("Escolha o áudio desta música").add_filter("Áudio", recording::EXTENSIONS);
            if let Some(dir) = dir {
                dialog = dialog.set_directory(dir);
            }
            let _ = tx.send(dialog.pick_file());
            ctx.request_repaint();
        });
        self.sound_ui.pick = Some((tab.key, rx));
    }

    // the separation failed: read and separate the file again.
    fn retry_separation(&mut self) {
        self.sound_ui.load = None;
        self.sync_recording();
    }

    // ------------------------------------------------------------------ the button (§2)

    /// The width the Sound button would like: its longest line, the chevron and the padding.
    pub(super) fn sound_button_width(&self, p: &Painter) -> f32 {
        let (source, summary) = self.sound_lines();
        let w = widgets::text_width(p, &source, &font::display(24.0)).max(widgets::text_width(p, &summary, &font::ui(13.0)));
        14.0 + w.min(200.0) + 12.0 + 16.0 + 12.0
    }

    // the source's name and the line under it.
    fn sound_lines(&self) -> (String, String) {
        let s = &self.cur.sound;
        let names = self.cur.song.as_ref().map(|s| song_stems(s).1).unwrap_or_default();
        let bpm = self.cur.song.as_ref().map(|song| tempo_at(&song.score, &song.timeline, self.position()) * self.cur.speed as f64 / 100.0);
        (s.source.label().to_owned(), if self.cur.song.is_some() { s.summary(&names, bpm) } else { String::new() })
    }

    /// The "Som" button: the source and what is out; a click or S opens the popover over it. `top` is the
    /// transport's top edge.
    pub(super) fn sound_button(&mut self, ui: &mut Ui, rect: Rect, top: f32) {
        let has_song = self.cur.song.is_some();
        let r = ui.interact(rect, ui.scope_id().with("sound"), if has_song { Sense::click() } else { Sense::hover() });
        let open = self.sound_ui.open;
        let p = ui.painter().clone();
        let (fill, stroke) = if open {
            (BG_3, Stroke::new(2.0, ACCENT))
        } else if has_song && r.hovered() {
            (BG_2, Stroke::new(1.0, LINE_STRONG))
        } else {
            (BG_0, Stroke::new(1.0, LINE))
        };
        p.rect(rect, radius::XL, fill, stroke, StrokeKind::Inside);
        let (fg, dim) = if has_song { (TEXT_1, TEXT_2) } else { (TEXT_OFF, TEXT_OFF) };
        // under 64 wide the chevron goes too, and "SOM" and the icon take the middle.
        let narrow = rect.width() < 64.0;
        let chevron = if narrow { Rect::from_center_size(pos2(rect.right() + 4.0, rect.center().y), vec2(0.0, 16.0)) } else { Rect::from_center_size(pos2(rect.right() - 12.0 - 8.0, rect.center().y), vec2(16.0, 16.0)) };
        let left = rect.left() + 14.0;
        let room = chevron.left() - 12.0 - left;
        let (source, summary) = self.sound_lines();
        if room >= 56.0 {
            widgets::overline(&p, pos2(left, rect.top() + 16.0), Align2::LEFT_CENTER, "Som", TEXT_3);
            let source = widgets::elide(&p, &source, &font::display(24.0), room);
            p.text(pos2(left, rect.top() + 39.0), Align2::LEFT_CENTER, source, font::display(24.0), fg);
            let summary = widgets::elide(&p, &summary, &font::ui(13.0), room);
            p.text(pos2(left, rect.top() + 61.0), Align2::LEFT_CENTER, summary, font::ui(13.0), dim);
        } else {
            // too narrow for words: "SOM" over the source's icon.
            let mid = (rect.left() + chevron.left()) / 2.0;
            widgets::overline(&p, pos2(mid, rect.top() + 16.0), Align2::CENTER_CENTER, "Som", TEXT_3);
            source_icon(self.cur.sound.source)(&p, Rect::from_center_size(pos2(mid, rect.top() + 46.0), vec2(24.0, 24.0)), fg);
        }
        if narrow {
        } else if open {
            icon::chevron_down(&p, chevron, dim)
        } else {
            icon::chevron_up(&p, chevron, dim)
        }
        if r.has_focus() {
            widgets::focus_ring(&p, rect, radius::XL);
        }
        let tip = format!("Som: {source}, {summary} (S) · Shift+S troca a fonte");
        if r.on_hover_text(tip).clicked() {
            self.toggle_sound();
        }
        self.sound_ui.anchor = Some((rect, top));
    }

    // ------------------------------------------------------------------ the popover (§3)

    pub(super) fn sound_popover(&mut self, ctx: &egui::Context) {
        if !self.sound_ui.open {
            return;
        }
        if self.cur.song.is_none() {
            return;
        }
        let Some((button, top)) = self.sound_ui.anchor else { return };
        let room = (top - 8.0 - ctx.content_rect().top() - 12.0).max(240.0);
        let before = self.cur.sound.clone();
        let click_before = self.click;
        let mut close = false;
        let width = size::SOUND_POPOVER_W;
        let area = egui::Area::new(Id::unique("sound-popover"))
            .order(Order::Foreground)
            .pivot(Align2::RIGHT_BOTTOM)
            .fixed_pos(pos2(button.right(), top - 8.0))
            .constrain(false)
            .show(ctx, |ui| {
                popover_frame().show(ui, |ui| {
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    close = header(ui, width);
                    egui::ScrollArea::vertical().max_height(room - 56.0).min_scrolled_height(room - 56.0).auto_shrink([false, true]).show(ui, |ui| {
                        egui::Frame::new().inner_margin(16).show(ui, |ui| {
                            ui.set_width(width - 32.0);
                            self.source_section(ui);
                            ui.add_space(16.0);
                            match self.cur.sound.source {
                                SoundSource::Original => self.original_section(ui),
                                SoundSource::Midi => self.midi_section(ui),
                                SoundSource::ClickOnly => self.click_section(ui),
                            }
                            ui.add_space(16.0);
                            self.output_row(ui);
                        });
                    });
                });
            });
        if self.cur.sound != before {
            self.sound_changed();
        }
        if self.click != click_before {
            self.apply_clicks();
            self.save_session();
        }
        // a click anywhere else folds it away; the button's own click toggles it.
        let outside = ctx.input(|i| i.pointer.any_pressed())
            && ctx.input(|i| i.pointer.interact_pos()).is_some_and(|p| !area.response.rect.contains(p) && !button.contains(p));
        if close || outside {
            self.sound_ui.open = false;
        }
    }

    // §3.1: the three sources and what the picked one is.
    fn source_section(&mut self, ui: &mut Ui) {
        overline_row(ui, "Tocar", None);
        ui.add_space(8.0);
        let w = ui.available_width();
        let card_w = (w - 12.0) / 3.0;
        let (row, _) = ui.allocate_exact_size(vec2(w, size::SOUND_SOURCE_CARD_H), Sense::hover());
        let p = ui.painter().clone();
        for (i, source) in SoundSource::ALL.into_iter().enumerate() {
            let r = Rect::from_min_size(pos2(row.left() + i as f32 * (card_w + 6.0), row.top()), vec2(card_w, size::SOUND_SOURCE_CARD_H));
            let resp = ui.interact(r, Id::unique(("sound-source", i)), Sense::click());
            let picked = self.cur.sound.source == source;
            let (fill, stroke, glyph, fg) = if picked {
                (BG_3, Stroke::new(2.0, ACCENT), ACCENT, TEXT_1)
            } else if resp.hovered() {
                (BG_3, Stroke::new(1.0, LINE_STRONG), TEXT_1, TEXT_1)
            } else {
                (BG_2, Stroke::new(1.0, LINE), TEXT_2, TEXT_2)
            };
            p.rect(r, radius::LG, fill, stroke, StrokeKind::Inside);
            source_icon(source)(&p, Rect::from_center_size(pos2(r.center().x, r.top() + 27.0), vec2(24.0, 24.0)), glyph);
            let name = widgets::elide(&p, source.label(), &font::ui_semibold(15.0), card_w - 12.0);
            p.text(pos2(r.center().x, r.top() + 56.0), Align2::CENTER_CENTER, name, font::ui_semibold(15.0), fg);
            if resp.has_focus() {
                widgets::focus_ring(&p, r, radius::LG);
            }
            if resp.clicked() {
                self.cur.sound.source = source;
            }
        }
        ui.add_space(8.0);
        wrapped(ui, self.cur.sound.source.description(), text::label(), TEXT_2);
    }

    // §3.2: the recording — no file yet, being read or separated, or ready.
    fn original_section(&mut self, ui: &mut Ui) {
        let downloading = self.sound_ui.download.as_ref().filter(|d| self.tabs.get(self.active).is_some_and(|t| t.key == d.0));
        if let Some((_, video, state)) = downloading {
            let percent = match *state.lock().unwrap() {
                Download::Running(p) => p,
                _ => 100,
            };
            let note = format!("{} · depois os instrumentos são separados.", video.title);
            busy_card(ui, "Baixando do YouTube…", Some(percent), &note);
            return;
        }
        let path = match self.cur.sound.audio_file.clone() {
            Some(p) if !self.sound_ui.choosing => p,
            _ => {
                self.chooser(ui);
                return;
            }
        };
        let progress = self.sound_ui.load.as_ref().map(|l| l.progress()).unwrap_or(Progress::Reading);
        self.file_row(ui, &path);
        ui.add_space(12.0);
        let mut ready = false;
        match &progress {
            Progress::Reading => busy_card(ui, "Lendo o arquivo…", None, ""),
            Progress::Separating(percent) => busy_card(
                ui,
                "Separando os instrumentos…",
                Some(*percent),
                "Só na primeira vez; depois fica guardado. Enquanto isso, a gravação toca inteira.",
            ),
            Progress::Ready => {
                ready = true;
            }
            Progress::NoSeparator => {
                notice_card(
                    ui,
                    "O separador de instrumentos não está instalado",
                    "Rode tools/install-demucs.sh e abra o TabJam de novo. Enquanto isso, a gravação toca inteira.",
                    None,
                );
            }
            Progress::SeparationFailed(why) => {
                let detail = format!("{why}\nEnquanto isso, a gravação toca inteira.");
                if notice_card(ui, "Não deu para separar os instrumentos", &detail, Some("Tentar de novo")) {
                    self.retry_separation();
                }
            }
            Progress::Failed(why) => {
                if notice_card(ui, "Não deu para ler este arquivo", why, Some("Escolher outro…")) {
                    self.choose_audio_file();
                }
                return;
            }
        }
        if !ready {
            ui.add_space(16.0);
        }
        // the parts, dimmed and still until the separation is in.
        let rows: Vec<(String, bool, bool)> = Stem::ALL.iter().map(|s| (s.label().to_owned(), self.my_stem() == Some(*s), !self.cur.sound.removed_stems.contains(s))).collect();
        let hint = if ready { "as duas guitarras saem juntas" } else { "disponível ao terminar" };
        if let Some(i) = parts_list(ui, hint, &rows, ready) {
            let s = Stem::ALL[i];
            if !self.cur.sound.removed_stems.remove(&s) {
                self.cur.sound.removed_stems.insert(s);
            }
        }
        ui.add_space(10.0);
        self.auto_row(ui, true);
        ui.add_space(16.0);
        self.volumes(ui, true);
        ui.add_space(16.0);
        self.sync_row(ui);
    }

    fn my_stem(&self) -> Option<Stem> {
        let song = self.cur.song.as_ref()?;
        song_stems(song).0.get(self.cur.track).copied()
    }

    // the recording picked from YouTube, or a file of the user's.
    fn chooser(&mut self, ui: &mut Ui) {
        if self.sound_ui.query.is_empty() || self.sound_ui.search.is_none() {
            let q = self.default_query();
            if self.sound_ui.search.as_ref().is_none_or(|s| s.0 != q) {
                self.sound_ui.query = q.clone();
                self.start_search(q);
            }
        }
        overline_row(ui, "Do YouTube", Some("o áudio do vídeo"));
        ui.add_space(8.0);
        let w = ui.available_width();
        let (row, _) = ui.allocate_exact_size(vec2(w, 40.0), Sense::hover());
        let button_w = 80.0;
        let field = Rect::from_min_max(row.min, pos2(row.right() - button_w - 8.0, row.bottom()));
        let edit = ui.put(
            field,
            egui::TextEdit::singleline(&mut self.sound_ui.query).font(text::body()).hint_text("artista e música").margin(vec2(10.0, 9.0)),
        );
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let go = ui.put(Rect::from_min_max(pos2(field.right() + 8.0, row.top()), row.max), |ui: &mut Ui| widgets::secondary_button_wide(ui, "Buscar", button_w, 40.0, true));
        if enter || go.clicked() {
            let q = self.sound_ui.query.clone();
            self.start_search(q);
        }
        ui.add_space(8.0);
        if let Some(why) = self.sound_ui.download_error.clone() {
            notice_card(ui, "Não deu para baixar", &format!("{why}\nSe o YouTube mudou, rodar tools/install-demucs.sh de novo atualiza o yt-dlp."), None);
            ui.add_space(8.0);
        }
        let tab_s = self.cur.song.as_ref().map(|s| s.timeline.end_ms / 1000.0);
        let state = self.sound_ui.search.as_ref().map(|s| s.1.lock().unwrap().clone());
        match state {
            Some(Search::Running) | None => busy_card(ui, "Buscando no YouTube…", None, ""),
            Some(Search::Failed(why)) => {
                notice_card(ui, "A busca falhou", &why, None);
            }
            Some(Search::Done(videos)) if videos.is_empty() => {
                notice_card(ui, "Nada encontrado", "Tente outras palavras.", None);
            }
            Some(Search::Done(videos)) => {
                let cached: Vec<bool> = videos.iter().map(|v| youtube::cached(&v.id).is_some()).collect();
                if let Some(i) = video_list(ui, &videos, &cached, tab_s) {
                    self.start_download(videos[i].clone());
                }
            }
        }
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
            let picking = self.sound_ui.pick.is_some();
            if widgets::secondary_button(ui, "Usar um arquivo meu…", 40.0, !picking).clicked() {
                self.choose_audio_file();
            }
            if self.sound_ui.choosing && self.cur.sound.audio_file.is_some() && widgets::secondary_button(ui, "Cancelar", 40.0, true).clicked() {
                self.sound_ui.choosing = false;
            }
        });
        ui.add_space(6.0);
        wrapped(ui, "Arrastar um arquivo de áudio para a janela também funciona.", text::caption(), TEXT_3);
    }

    // the file's name and "Trocar".
    fn file_row(&mut self, ui: &mut Ui, path: &std::path::Path) {
        let w = ui.available_width();
        let (row, _) = ui.allocate_exact_size(vec2(w, 40.0), Sense::hover());
        let p = ui.painter().clone();
        p.rect_filled(row, radius::MD, BG_2);
        let label = "Trocar";
        let bw = widgets::text_width(&p, label, &text::control()) + 32.0;
        let button = Rect::from_min_size(pos2(row.right() - 4.0 - bw, row.top() + 4.0), vec2(bw, 32.0));
        let (name, f) = match &self.cur.sound.video {
            Some((_, title)) => (format!("YouTube · {title}"), font::ui(14.0)),
            None => (path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), font::mono(13.0)),
        };
        let name = widgets::elide(&p, &name, &f, button.left() - row.left() - 24.0);
        p.text(pos2(row.left() + 12.0, row.center().y), Align2::LEFT_CENTER, name, f, TEXT_2);
        let r = ui.put(button, |ui: &mut Ui| widgets::secondary_button(ui, label, 32.0, true));
        if r.on_hover_text(path.display().to_string()).clicked() {
            self.sound_ui.choosing = true;
        }
    }

    // §3.3: one row per track of the tab.
    fn midi_section(&mut self, ui: &mut Ui) {
        let Some(song) = &self.cur.song else { return };
        let (_, names, _) = song_stems(song);
        let rows: Vec<(String, bool, bool)> =
            names.iter().enumerate().map(|(i, n)| (n.clone(), i == self.cur.track, !self.cur.sound.removed_tracks.contains(&i))).collect();
        if let Some(i) = parts_list(ui, "cada faixa da tab", &rows, true)
            && !self.cur.sound.removed_tracks.remove(&i)
        {
            self.cur.sound.removed_tracks.insert(i);
        }
        ui.add_space(10.0);
        self.auto_row(ui, true);
        ui.add_space(16.0);
        self.volumes(ui, true);
    }

    // §3.6: the click alone.
    fn click_section(&mut self, ui: &mut Ui) {
        let accent = self.click.accent_downbeat;
        if setting(ui, "Acento no 1º tempo", accent, true) {
            self.click.accent_downbeat = !accent;
        }
        ui.add_space(12.0);
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
        ui.painter().text(row.left_center(), Align2::LEFT_CENTER, "Subdivisão", font::ui(15.0), TEXT_1);
        let seg = Rect::from_min_max(pos2(row.right() - 220.0, row.top()), row.max);
        if let Some(pick) = segmented(ui, seg, &["Tempo", "Colcheia"], (self.click.subdivision == ClickSubdivision::Eighth) as usize) {
            self.click.subdivision = if pick == 1 { ClickSubdivision::Eighth } else { ClickSubdivision::Beat };
        }
        ui.add_space(16.0);
        self.volumes(ui, false);
    }

    // "Tirar sempre a faixa que eu escolher para tocar": on, the track picked now leaves the sound at once.
    fn auto_row(&mut self, ui: &mut Ui, enabled: bool) {
        let on = self.cur.sound.auto_remove_mine;
        if setting(ui, "Tirar sempre a faixa que eu escolher para tocar", on, enabled) {
            self.cur.sound.auto_remove_mine = !on;
            if !on && let Some(song) = &self.cur.song {
                let stems = song_stems(song).0;
                self.cur.sound.track_changed(&stems, usize::MAX, self.cur.track);
            }
        }
    }

    // §3.5: "Música" (not with the click alone) and "Clique".
    fn volumes(&mut self, ui: &mut Ui, music: bool) {
        overline_row(ui, "Volumes", None);
        ui.add_space(6.0);
        if music {
            let mut v = self.cur.sound.music_volume;
            if slider_row(ui, "Música", &mut v, "sound-music") {
                self.cur.sound.music_volume = v;
            }
            ui.add_space(8.0);
        }
        let click_only = self.cur.sound.source == SoundSource::ClickOnly;
        let mut v = if click_only { self.cur.sound.click_only_volume } else { self.cur.sound.click_volume };
        if slider_row(ui, "Clique", &mut v, "sound-click") {
            if click_only {
                self.cur.sound.click_only_volume = v;
            } else {
                self.cur.sound.click_volume = v;
            }
        }
    }

    // "Atraso da saída": the correction to how late the speakers or headphones are heard, for every source and song,
    // in steps of 10 ms. The cursor follows the ear by the measured latency; this moves it on screen.
    fn output_row(&mut self, ui: &mut Ui) {
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
        let p = ui.painter().clone();
        p.text(pos2(row.left(), row.center().y - 9.0), Align2::LEFT_CENTER, "Atraso da saída", font::ui(15.0), TEXT_1);
        let measured = self.player.as_ref().map(|p| p.measured_latency_ms()).unwrap_or(0.0);
        p.text(pos2(row.left(), row.center().y + 11.0), Align2::LEFT_CENTER, format!("medido {measured:.0} ms · Shift: 100 ms"), text::caption(), TEXT_3);
        let plus = Rect::from_min_size(pos2(row.right() - 40.0, row.top() + 2.0), vec2(40.0, 40.0));
        let value = Rect::from_min_size(pos2(plus.left() - 4.0 - 88.0, row.top() + 2.0), vec2(88.0, 40.0));
        let minus = Rect::from_min_size(pos2(value.left() - 4.0 - 40.0, row.top() + 2.0), vec2(40.0, 40.0));
        let step = if ui.input(|i| i.modifiers.shift) { SYNC_BIG_STEP } else { SYNC_STEP };
        let ms = self.output_fix_ms;
        let mut fix = ms;
        if small_step(ui, minus, "output-", icon::minus).on_hover_text("Barra mais cedo").clicked() {
            fix = (ms - step).max(-OUTPUT_FIX_RANGE);
        }
        if small_step(ui, plus, "output+", icon::plus).on_hover_text("Barra mais tarde").clicked() {
            fix = (ms + step).min(OUTPUT_FIX_RANGE);
        }
        p.rect(value, radius::MD, BG_0, Stroke::new(1.0, LINE), StrokeKind::Inside);
        let shown = if ms > 0 { format!("+{ms} ms") } else { format!("{ms} ms") };
        p.text(value.center(), Align2::CENTER_CENTER, shown, font::mono_bold(15.0), TEXT_1);
        let r = ui.interact(value, Id::unique("output-value"), Sense::click());
        if r.on_hover_text("Duplo clique volta a 0").double_clicked() {
            fix = 0;
        }
        if fix != ms {
            self.output_fix_ms = fix;
            if let Some(p) = &self.player {
                p.set_latency_fix(fix as f64);
            }
            self.save_session();
        }
    }

    // "Sincronia com a tab": how much later the recording sounds than the cursor, in steps of 10 ms.
    fn sync_row(&mut self, ui: &mut Ui) {
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
        let p = ui.painter().clone();
        p.text(pos2(row.left(), row.center().y - 9.0), Align2::LEFT_CENTER, "Sincronia com a tab", font::ui(15.0), TEXT_1);
        let what = if self.cur.sound.sync_map.is_empty() { "atraso da gravação" } else { "acerto sobre a sincronia achada" };
        p.text(pos2(row.left(), row.center().y + 11.0), Align2::LEFT_CENTER, format!("{what} · Shift: 100 ms"), text::caption(), TEXT_3);
        let plus = Rect::from_min_size(pos2(row.right() - 40.0, row.top() + 2.0), vec2(40.0, 40.0));
        let value = Rect::from_min_size(pos2(plus.left() - 4.0 - 88.0, row.top() + 2.0), vec2(88.0, 40.0));
        let minus = Rect::from_min_size(pos2(value.left() - 4.0 - 40.0, row.top() + 2.0), vec2(40.0, 40.0));
        let step = if ui.input(|i| i.modifiers.shift) { SYNC_BIG_STEP } else { SYNC_STEP };
        let ms = self.cur.sound.sync_offset_ms;
        if small_step(ui, minus, "sync-", icon::minus).on_hover_text("Gravação mais cedo").clicked() {
            self.cur.sound.sync_offset_ms = (ms - step).max(-SYNC_RANGE);
        }
        if small_step(ui, plus, "sync+", icon::plus).on_hover_text("Gravação mais tarde").clicked() {
            self.cur.sound.sync_offset_ms = (ms + step).min(SYNC_RANGE);
        }
        p.rect(value, radius::MD, BG_0, Stroke::new(1.0, LINE), StrokeKind::Inside);
        let shown = if ms > 0 { format!("+{ms} ms") } else { format!("{ms} ms") };
        p.text(value.center(), Align2::CENTER_CENTER, shown, font::mono_bold(15.0), TEXT_1);
        let r = ui.interact(value, Id::unique("sync-value"), Sense::click());
        if r.on_hover_text("Duplo clique volta a 0").double_clicked() {
            self.cur.sound.sync_offset_ms = 0;
        }
        ui.add_space(8.0);
        let finding = self.sound_ui.align.is_some();
        let label = if finding { "Procurando onde a tab começa…" } else { "Sincronizar sozinho de novo" };
        if widgets::secondary_button(ui, label, 36.0, !finding).on_hover_text("Acha onde cada trecho da tab cai na gravação, seguindo o andamento dela").clicked() {
            self.cur.sound.sync_found_for = None;
        }
    }
}

// ------------------------------------------------------------------ pieces

fn popover_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(BG_POPOVER)
        .stroke(Stroke::new(1.0, LINE_STRONG))
        .corner_radius(16)
        .shadow(egui::Shadow { offset: [0, 14], blur: 36, spread: 0, color: SHADOW })
}

// the popover's head (56): "Som" and the ✗; gives back whether the ✗ was clicked.
fn header(ui: &mut Ui, width: f32) -> bool {
    let (row, _) = ui.allocate_exact_size(vec2(width, 56.0), Sense::hover());
    let p = ui.painter().clone();
    p.text(pos2(row.left() + 16.0, row.center().y), Align2::LEFT_CENTER, "Som", text::heading(), TEXT_1);
    let close = Rect::from_center_size(pos2(row.right() - 8.0 - 20.0, row.center().y), vec2(40.0, 40.0));
    let r = ui.put(close, |ui: &mut Ui| widgets::icon_button(ui, icon::close, 40.0, false));
    p.hline(row.x_range(), row.bottom() - 0.5, Stroke::new(1.0, LINE_FAINT));
    r.on_hover_text("Fechar (Esc)").clicked()
}

fn wrapped(ui: &mut Ui, s: &str, font: egui::FontId, color: egui::Color32) {
    ui.add(egui::Label::new(RichText::new(s).font(font).color(color)).wrap());
}

// an overline on the left, and a hint on the right.
fn overline_row(ui: &mut Ui, label: &str, hint: Option<&str>) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
    let p = ui.painter();
    widgets::overline(p, pos2(r.left(), r.center().y), Align2::LEFT_CENTER, label, TEXT_3);
    if let Some(h) = hint {
        p.text(pos2(r.right(), r.center().y), Align2::RIGHT_CENTER, h, font::ui(12.0), TEXT_3);
    }
}

// a 44 × 26 switch at `rect`'s right edge, centred.
fn switch_at(ui: &mut Ui, rect: Rect, id: Id, on: bool, enabled: bool) -> Response {
    let r = Rect::from_min_size(pos2(rect.right() - SWITCH[0], rect.center().y - SWITCH[1] / 2.0), vec2(SWITCH[0], SWITCH[1]));
    let resp = ui.interact(r, id, if enabled { Sense::click() } else { Sense::hover() });
    widgets::paint_switch(ui, r, &resp, on, enabled);
    resp
}

// a setting's line and its switch; gives back whether the switch was clicked.
fn setting(ui: &mut Ui, label: &str, on: bool, enabled: bool) -> bool {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
    let p = ui.painter().clone();
    let shown = widgets::elide(&p, label, &font::ui(14.0), row.width() - SWITCH[0] - 12.0);
    p.text(row.left_center(), Align2::LEFT_CENTER, shown, font::ui(14.0), if enabled { TEXT_1 } else { TEXT_3 });
    switch_at(ui, row, Id::unique(("sound-setting", label)), on, enabled).clicked()
}

// §3.4 "No som": rows of (name, the user's track, playing); gives back the row whose switch was clicked.
fn parts_list(ui: &mut Ui, hint: &str, rows: &[(String, bool, bool)], enabled: bool) -> Option<usize> {
    overline_row(ui, "No som", Some(hint));
    ui.add_space(8.0);
    let w = ui.available_width();
    let row_h = size::SOUND_PART_ROW_H;
    let h = rows.len() as f32 * row_h + rows.len().saturating_sub(1) as f32 + 4.0;
    let (card, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let p = ui.painter().clone();
    let alpha = if enabled { 1.0 } else { 0.45 };
    let fade = |c: egui::Color32| with_alpha(c, alpha * c.a() as f32 / 255.0);
    p.rect_filled(card, radius::LG, fade(BG_2));
    let mut clicked = None;
    for (i, (name, mine, on)) in rows.iter().enumerate() {
        let top = card.top() + 2.0 + i as f32 * (row_h + 1.0);
        let row = Rect::from_min_max(pos2(card.left() + 12.0, top), pos2(card.right() - 12.0, top + row_h));
        if i > 0 {
            p.hline(card.left() + 12.0..=card.right() - 12.0, top - 0.5, Stroke::new(1.0, fade(BG_3)));
        }
        let color = if *on { TEXT_1 } else { TEXT_3 };
        let name_font = font::ui_semibold(15.0);
        let shown = p.text(row.left_center(), Align2::LEFT_CENTER, name, name_font, fade(color));
        if !on {
            p.hline(shown.x_range(), shown.center().y + 1.0, Stroke::new(1.5, fade(TEXT_3)));
        }
        if *mine {
            let tag_font = font::display_semibold(11.0);
            let galley = p.layout_no_wrap("SUA FAIXA".into(), tag_font.clone(), ACCENT);
            let tag = Rect::from_min_size(pos2(shown.right() + 8.0, row.center().y - 10.0), vec2(galley.size().x + 12.0, 20.0));
            p.rect(tag, radius::XS, egui::Color32::TRANSPARENT, Stroke::new(1.0, fade(ACCENT)), StrokeKind::Inside);
            p.text(tag.center(), Align2::CENTER_CENTER, "SUA FAIXA", tag_font, fade(ACCENT));
        }
        if !on {
            p.text(pos2(row.right() - SWITCH[0] - 10.0, row.center().y), Align2::RIGHT_CENTER, "fora", font::ui(13.0), fade(TEXT_3));
        }
        ui.set_opacity(alpha);
        if switch_at(ui, row, Id::unique(("sound-part", hint, i)), *on, enabled).clicked() {
            clicked = Some(i);
        }
        ui.set_opacity(1.0);
    }
    clicked
}

// a volume: label of 64, rail, the value in percent; gives back whether it moved.
fn slider_row(ui: &mut Ui, label: &str, value: &mut f32, id: &str) -> bool {
    let w = ui.available_width();
    let (row, _) = ui.allocate_exact_size(vec2(w, 26.0), Sense::hover());
    let rail = Rect::from_min_max(pos2(row.left() + 64.0 + 10.0, row.center().y - 3.0), pos2(row.right() - 52.0, row.center().y + 3.0));
    let hit = Rect::from_min_max(pos2(rail.left() - 10.0, row.top()), pos2(rail.right() + 10.0, row.bottom()));
    let resp = ui.interact(hit, Id::unique(id), Sense::click_and_drag()).on_hover_cursor(CursorIcon::PointingHand);
    let mut changed = false;
    if (resp.dragged() || resp.clicked())
        && let Some(x) = resp.interact_pointer_pos().map(|p| p.x)
    {
        let v = (((x - rail.left()) / rail.width()).clamp(0.0, 1.0) * 100.0).round() / 100.0;
        if (v - *value).abs() > 1e-4 {
            *value = v;
            changed = true;
        }
    }
    let x = egui::lerp(rail.left()..=rail.right(), value.clamp(0.0, 1.0));
    let p = ui.painter();
    p.text(row.left_center(), Align2::LEFT_CENTER, label, font::ui(15.0), TEXT_2);
    p.rect_filled(rail, radius::PILL, LINE);
    p.rect_filled(Rect::from_min_max(rail.min, pos2(x, rail.bottom())), radius::PILL, ACCENT);
    let center = pos2(x, rail.center().y);
    if resp.dragged() {
        p.circle_stroke(center, 14.0, Stroke::new(8.0, with_alpha(ACCENT, 0.3)));
        p.circle_filled(center, 10.0, ACCENT);
    } else {
        if resp.hovered() {
            p.circle_stroke(center, 13.0, Stroke::new(6.0, with_alpha(ACCENT, 0.25)));
        }
        p.circle_filled(center, 10.0, TEXT_1);
    }
    let shown = format!("{}", (*value * 100.0).round() as i32);
    p.text(row.right_center(), Align2::RIGHT_CENTER, shown, font::mono_bold(15.0), TEXT_1);
    changed
}

// a segmented control over `rect`; gives back the segment clicked.
fn segmented(ui: &mut Ui, rect: Rect, labels: &[&str], picked: usize) -> Option<usize> {
    let p = ui.painter().clone();
    p.rect(rect, radius::MD, BG_0, Stroke::new(1.0, LINE), StrokeKind::Inside);
    let w = (rect.width() - 8.0 - 4.0 * (labels.len() - 1) as f32) / labels.len() as f32;
    let mut out = None;
    for (i, label) in labels.iter().enumerate() {
        let r = Rect::from_min_size(pos2(rect.left() + 4.0 + i as f32 * (w + 4.0), rect.top() + 4.0), vec2(w, rect.height() - 8.0));
        let resp = ui.interact(r, Id::unique(("sound-seg", label)), Sense::click());
        let (fill, fg) = if i == picked {
            (BG_3, TEXT_1)
        } else if resp.hovered() {
            (BG_2, TEXT_1)
        } else {
            (egui::Color32::TRANSPARENT, TEXT_2)
        };
        p.rect_filled(r, radius::SM, fill);
        p.text(r.center(), Align2::CENTER_CENTER, *label, text::control(), fg);
        if resp.clicked() {
            out = Some(i);
        }
    }
    out
}

// a 40 square − or + in `BG_2`.
fn small_step(ui: &mut Ui, rect: Rect, id: &str, glyph: widgets::Icon) -> Response {
    let r = ui.interact(rect, Id::unique(id), Sense::click());
    let fill = if r.is_pointer_button_down_on() {
        LINE
    } else if r.hovered() {
        BG_3
    } else {
        BG_2
    };
    let p = ui.painter();
    p.rect_filled(rect, radius::MD, fill);
    glyph(p, Rect::from_center_size(rect.center(), vec2(18.0, 18.0)), TEXT_1);
    r
}

// a card with a spinner, a line, the percent and its bar when there is one, and a note under it.
fn busy_card(ui: &mut Ui, title: &str, percent: Option<u8>, note: &str) {
    widgets::card_frame().corner_radius(radius::LG).inner_margin(14).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
        widgets::spinner(ui, pos2(row.left() + 10.0, row.center().y), 9.0, 2.5, ACCENT, LINE);
        let p = ui.painter().clone();
        p.text(pos2(row.left() + 30.0, row.center().y), Align2::LEFT_CENTER, title, font::ui_semibold(15.0), TEXT_1);
        if let Some(pc) = percent {
            p.text(row.right_center(), Align2::RIGHT_CENTER, format!("{pc}%"), font::mono_bold(14.0), TEXT_1);
            ui.add_space(10.0);
            let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
            p.rect_filled(bar, radius::PILL, LINE);
            let k = pc.min(100) as f32 / 100.0;
            if k > 0.0 {
                p.rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * k, bar.height())), radius::PILL, ACCENT);
            }
        }
        if !note.is_empty() {
            ui.add_space(10.0);
            wrapped(ui, note, text::label(), TEXT_2);
        }
    });
}

// a card with a title, a detail and an optional button; gives back whether the button was clicked.
fn notice_card(ui: &mut Ui, title: &str, detail: &str, action: Option<&str>) -> bool {
    let mut clicked = false;
    widgets::card_frame().corner_radius(radius::LG).inner_margin(14).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(title).font(font::ui_semibold(15.0)).color(TEXT_1));
        ui.add_space(6.0);
        wrapped(ui, detail, text::label(), TEXT_2);
        if let Some(a) = action {
            ui.add_space(10.0);
            clicked = widgets::secondary_button(ui, a, 36.0, true).clicked();
        }
    });
    clicked
}

// the search's videos: title, channel and length, the length in the accent when it is the tab's (within 8 s);
// gives back the row clicked.
fn video_list(ui: &mut Ui, videos: &[Video], cached: &[bool], tab_s: Option<f64>) -> Option<usize> {
    let w = ui.available_width();
    let row_h = 52.0;
    let h = videos.len() as f32 * row_h + videos.len().saturating_sub(1) as f32 + 4.0;
    let (card, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let p = ui.painter().clone();
    p.rect_filled(card, radius::LG, BG_2);
    let mut clicked = None;
    for (i, v) in videos.iter().enumerate() {
        let top = card.top() + 2.0 + i as f32 * (row_h + 1.0);
        let row = Rect::from_min_max(pos2(card.left(), top), pos2(card.right(), top + row_h));
        if i > 0 {
            p.hline(card.left() + 12.0..=card.right() - 12.0, top - 0.5, Stroke::new(1.0, BG_3));
        }
        let r = ui.interact(row, Id::unique(("yt-video", &v.id)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        if r.hovered() {
            p.rect_filled(row.shrink2(vec2(4.0, 1.0)), radius::SM, BG_3);
        }
        let inner = row.shrink2(vec2(12.0, 0.0));
        let length = v.duration.map(youtube::duration_text).unwrap_or_default();
        let matches = matches!((v.duration, tab_s), (Some(d), Some(t)) if (d - t).abs() <= 8.0);
        let len = p.text(pos2(inner.right(), row.top() + 17.0), Align2::RIGHT_CENTER, &length, font::mono_bold(13.0), if matches { ACCENT } else { TEXT_2 });
        let title = widgets::elide(&p, &v.title, &font::ui_semibold(14.0), len.left() - inner.left() - 10.0);
        p.text(pos2(inner.left(), row.top() + 17.0), Align2::LEFT_CENTER, title, font::ui_semibold(14.0), TEXT_1);
        let mut sub = v.channel.clone();
        if cached[i] {
            sub.push_str(" · já baixado");
        } else if matches {
            sub.push_str(" · mesma duração da tab");
        }
        let sub = widgets::elide(&p, &sub, &font::ui(13.0), inner.width());
        p.text(pos2(inner.left(), row.top() + 37.0), Align2::LEFT_CENTER, sub, font::ui(13.0), TEXT_3);
        if r.on_hover_text("Baixar o áudio deste vídeo").clicked() {
            clicked = Some(i);
        }
    }
    clicked
}

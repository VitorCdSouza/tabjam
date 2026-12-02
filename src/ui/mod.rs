//! The window: the bar on top (the view on the left, the search in the middle as YouTube has it), the sheet or the
//! "following" lanes in the middle with the pedal drawer over its right side, the drawer with the track and the
//! listening controls, and the player bar in Spotify's layout at the bottom.

mod chord_diagram;
mod highway;
mod pedal_panel;
mod sheet;
mod theme;

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, Key, Layout, Modifiers, Order, Rect, RichText, Sense, Stroke, StrokeKind,
    TextEdit, Ui, UiBuilder, ViewportCommand, emath::TSTransform, pos2, vec2,
};

use crate::audio::input::{Heard, Input, InputChannel};
use crate::audio::pitch::SILENCE_RMS;
use crate::audio::player::{ChannelSetup, Player};
use crate::audio::sdl;
use crate::music::{format_time, note_name};
use crate::pedal::tone::ToneRequest;
use crate::score::{self, Score};
use crate::songsterr::{self, Client, SearchDifficulty, SearchSong, SongMeta};
use crate::state::{History, Session, SongTracks, Zoom};
use crate::timeline::{self, Timeline};
use highway::Highway;
use pedal_panel::PedalPanel;
use sheet::{CursorMap, Layout as SheetLayout};
use theme::{BG, BRASS, FAINT, INK, ROW, RUST, SAGE, SUBTLE, bold, mono};

const COUNT_IN_SECONDS: u64 = 5;
// the speeds the player bar offers, in percent of the written tempo.
const SPEEDS: [u32; 9] = [25, 40, 50, 60, 70, 75, 80, 90, 100];
// the pace of everything that moves: about 60 frames a second.
const FRAME: Duration = Duration::from_millis(16);
// a note played this long before its beat comes still lets the beat through.
const EARLY_PICK: Duration = Duration::from_millis(250);
// how far ctrl+scroll zooms the tab out and in, and how much a ctrl+plus or minus does.
const ZOOM: std::ops::RangeInclusive<f32> = 0.5..=3.0;
const ZOOM_STEP: f32 = 1.1;

pub fn run(args: Vec<String>) -> i32 {
    let icon = image::load_from_memory(include_bytes!("../../assets/tabjam.png")).ok().map(|i| {
        let i = i.to_rgba8();
        egui::IconData { width: i.width(), height: i.height(), rgba: i.into_raw() }
    });
    let mut viewport = egui::ViewportBuilder::default().with_title("TabJam").with_app_id("tabjam").with_inner_size([1400.0, 900.0]);
    if let Some(icon) = icon {
        viewport = viewport.with_icon(Arc::new(icon));
    }
    // without vsync a window the compositor is not showing never blocks the loop waiting for a frame; the
    // animations ask for their own pace instead.
    let mut options = eframe::NativeOptions { viewport, ..Default::default() };
    options.glow_options.vsync = false;
    let result = eframe::run_native(
        "TabJam",
        options,
        Box::new(move |cc| {
            theme::install(&cc.egui_ctx);
            // ctrl+plus and minus zoom the tab, not the window.
            cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
            Ok(Box::new(App::new(cc.egui_ctx.clone(), args)))
        }),
    );
    match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("tabjam: {e}");
            1
        }
    }
}

struct Song {
    meta: SongMeta,
    score: Score,
    timeline: Timeline,
}

struct Loaded {
    song: Song,
    events: Vec<timeline::MidiEvent>,
}

// the notes of one moment of the shown track: where it starts, and what it expects to hear.
struct Moment {
    ms: f64,
    midi: Vec<i32>,
}

struct App {
    egui: egui::Context,
    client: Arc<Client>,
    player: Option<Player>,
    // how fast the song plays, in percent of the written tempo.
    speed: u32,
    song: Option<Song>,
    song_id: Option<i64>,
    track: usize,
    sheet: Option<(SheetLayout, CursorMap, f32, usize)>,
    moments: Vec<Moment>,
    highway: Highway,
    following: bool,
    top_open: bool,
    info_open: bool,
    pedal_open: bool,
    pedal: Option<PedalPanel>,
    pedal_sim: bool,

    search_text: String,
    difficulty: SearchDifficulty,
    searched: Option<String>,
    results: Vec<SearchSong>,
    filtered: bool,
    showing_history: bool,
    history: Vec<SearchSong>,
    search_status: Option<(String, bool)>,
    results_count: String,
    dropdown: bool,
    typing_at: Option<Instant>,
    search_version: u64,
    search_rx: (Sender<(u64, Result<Vec<SearchSong>, String>, bool)>, Receiver<(u64, Result<Vec<SearchSong>, String>, bool)>),
    focus_search: bool,
    pill_rect: Rect,

    load_version: u64,
    load_rx: (Sender<(u64, Result<Loaded, String>, Option<SearchSong>, Option<usize>)>, Receiver<(u64, Result<Loaded, String>, Option<SearchSong>, Option<usize>)>),
    loading: Option<String>,
    status: (String, bool),

    devices: Vec<(u32, String)>,
    device: usize,
    input_channel: InputChannel,
    input: Option<Input>,
    wait_on: bool,
    wait_listens: bool,
    strikes: Vec<(i32, i32, Instant)>,
    used_pick: i32,
    expected: Vec<i32>,
    heard_text: String,
    result: Option<bool>,

    song_tracks: SongTracks,
    snapshot: Option<(String, Instant, u32, u32)>,
    play_when_ready: bool,
    zoom: f32,
    started: Instant,
    last_system: Option<usize>,
    scroll_to: Option<f32>,
    scroll_anim: Option<(f32, f32, Instant)>,
    scroll_now: f32,
}

impl App {
    fn new(egui: egui::Context, mut args: Vec<String>) -> App {
        // `--snapshot <png>` saves the window as drawn, three times 150 ms apart, 7 s in, then closes it: a look at the
        // UI without a screen capture that could catch other windows.
        let mut snapshot = None;
        if let Some(at) = args.iter().position(|a| a == "--snapshot")
            && at + 1 < args.len()
        {
            snapshot = Some((args[at + 1].clone(), Instant::now(), 0, 0));
            args.drain(at..at + 2);
        }
        let (player, player_error) = match Player::open() {
            Ok(p) => (Some(p), None),
            Err(e) => (None, Some(e)),
        };
        let mut app = App {
            egui: egui.clone(),
            client: Arc::new(Client::default()),
            player,
            song: None,
            song_id: None,
            track: 0,
            sheet: None,
            moments: vec![],
            highway: Highway::default(),
            following: false,
            top_open: true,
            info_open: false,
            pedal_open: false,
            pedal: None,
            pedal_sim: args.iter().any(|a| a == "--pedal-sim"),
            search_text: String::new(),
            difficulty: SearchDifficulty::Any,
            searched: None,
            results: vec![],
            filtered: false,
            showing_history: true,
            history: History::load(),
            search_status: None,
            results_count: String::new(),
            dropdown: false,
            typing_at: None,
            search_version: 0,
            search_rx: channel(),
            focus_search: false,
            pill_rect: Rect::NOTHING,
            load_version: 0,
            load_rx: channel(),
            loading: None,
            status: (String::new(), false),
            devices: vec![],
            device: 0,
            input_channel: InputChannel::Mix,
            input: None,
            speed: 100,
            wait_on: false,
            wait_listens: false,
            strikes: vec![],
            used_pick: 0,
            expected: vec![],
            heard_text: "—".into(),
            result: None,
            song_tracks: SongTracks::load(),
            snapshot,
            play_when_ready: args.iter().any(|a| a == "--play"),
            started: Instant::now(),
            last_system: None,
            scroll_to: None,
            scroll_anim: None,
            scroll_now: 0.0,
            zoom: Zoom::load().unwrap_or(1.0).clamp(*ZOOM.start(), *ZOOM.end()),
        };
        if let Some(e) = player_error {
            app.set_status(format!("sem som: {e}"), true);
        }
        app.load_devices();

        // a song id or songsterr link on the command line opens it; anything else is a search, so `tabjam metallica`
        // opens with the results. Nothing asked for: reopen the song and track open when TabJam last closed; the
        // view is the last one either way, or "following" with `--following`.
        let id = args.iter().find_map(|a| songsterr::parse_song_id(a));
        let text: Vec<&str> = args.iter().filter(|a| !a.starts_with("--")).map(String::as_str).collect();
        let text = text.join(" ");
        let saved = Session::load();
        app.following = saved.as_ref().is_some_and(|s| s.following) || args.iter().any(|a| a == "--following");
        if args.iter().any(|a| a == "--pedal") {
            app.show_pedal(true);
        }
        if let Some(id) = id {
            app.open(id, None, None);
        } else if text.is_empty()
            && let Some(last) = saved
        {
            app.open(last.song_id, None, Some(last.track));
        } else if !text.is_empty() {
            app.search_text = text;
            app.dropdown = true;
            app.search();
        } else {
            app.focus_search = true;
        }
        app
    }

    fn set_status(&mut self, text: impl Into<String>, error: bool) {
        self.status = (text.into(), error);
    }

    // ------------------------------------------------------------------ songs

    // `from` is the search row the song was picked from, whose instruments the history keeps; `track` is the one to
    // show instead of the one last picked for this song, or songsterr's most popular when none was.
    fn open(&mut self, id: i64, from: Option<SearchSong>, track: Option<usize>) {
        self.load_version += 1;
        let version = self.load_version;
        self.song_id = Some(id);
        self.loading = Some(match &from {
            Some(f) if !f.title.is_empty() => format!("carregando {}…", f.title),
            _ => "carregando…".into(),
        });
        let (client, tx, wake) = (self.client.clone(), self.load_rx.0.clone(), self.egui.clone());
        std::thread::spawn(move || {
            let result = client.load(id).map(|loaded| {
                let score = score::build(&loaded, Default::default());
                let timeline = Timeline::new(&score);
                let events = timeline::midi(&score, &timeline);
                Loaded { song: Song { meta: loaded.meta, score, timeline }, events }
            });
            let _ = tx.send((version, result, from, track));
            wake.request_repaint();
        });
    }

    fn opened(&mut self, loaded: Loaded, from: Option<SearchSong>, track: Option<usize>) {
        let Loaded { song, events } = loaded;
        self.highway.cancel_count_in();
        let setup: Vec<ChannelSetup> = song
            .score
            .tracks
            .iter()
            .map(|t| ChannelSetup {
                channel: t.channel,
                program: t.program,
                volume: (((t.volume * 15.0).round() * 127.0 / 16.0) as i64).clamp(0, 127) as u8,
                pan: (((8.0 + t.balance * 8.0).round() * 127.0 / 16.0) as i64).clamp(0, 127) as u8,
            })
            .collect();
        if let Some(p) = &self.player {
            p.load(events, setup, song.timeline.end_ms);
        }
        let id = song.meta.song_id;
        self.egui.send_viewport_cmd(ViewportCommand::Title(format!("{} — {} · TabJam", song.score.title, song.score.artist)));
        let entry = from.unwrap_or(SearchSong { song_id: id, title: song.score.title.clone(), artist: song.score.artist.clone(), ..Default::default() });
        History::add(&mut self.history, entry);
        let count = song.score.tracks.len();
        let pick = track.or(self.song_tracks.get(id)).filter(|t| *t < count);
        self.track = pick.unwrap_or((song.meta.popular_track.max(0) as usize).min(count.saturating_sub(1)));
        self.song = Some(song);
        self.sheet = None;
        self.loading = None;
        self.set_status("", false);
        self.track_changed();
        if std::mem::take(&mut self.play_when_ready) {
            self.play();
        }
    }

    // the shown track changed (or a song opened): the sheet, the lanes, the waits, the mutes, the pedal's tone.
    fn track_changed(&mut self) {
        self.sheet = None;
        self.last_system = None;
        self.scroll_to = Some(0.0);
        let Some(song) = &self.song else { return };
        let track = &song.score.tracks[self.track];
        self.moments.clear();
        for pb in song.timeline.beats(&song.score, self.track) {
            let beat = &track.bars[pb.bar].voices[pb.voice].beats[pb.beat];
            let midi: Vec<i32> = if track.is_drums {
                vec![]
            } else {
                beat.notes.iter().filter(|n| !n.dead && !n.tie).map(|n| n.midi(track)).collect()
            };
            match self.moments.last_mut() {
                Some(m) if (m.ms - pb.start_ms).abs() < 0.5 => m.midi.extend(midi),
                _ => self.moments.push(Moment { ms: pb.start_ms, midi }),
            }
        }
        for m in &mut self.moments {
            m.midi.sort();
            m.midi.dedup();
        }
        self.highway.load(&song.score, &song.timeline, self.track);
        self.apply_waits();
        self.apply_mutes();
        self.save_session();
        let request = self.tone_request();
        if let Some(p) = &mut self.pedal {
            p.set_song(request);
        } else if request.is_some() && crate::pedal::tone::ToneSlotState::load(&crate::state::data_dir().join("tank-g/tone-slot.json")).auto {
            // the panel is made with the first song, closed, so the suggested tone is ready when it opens.
            self.pedal_panel().set_song(request);
        }
    }

    // vocal tracks come as sax or clarinet melodies; they stay muted, as in the web version. The listening play
    // leaves the shown track to the player.
    fn apply_mutes(&self) {
        let (Some(song), Some(p)) = (&self.song, &self.player) else { return };
        for (i, t) in song.score.tracks.iter().enumerate() {
            p.set_muted(t.channel, t.is_vocal || (self.wait_on && i == self.track));
        }
    }

    fn apply_waits(&self) {
        let Some(p) = &self.player else { return };
        let waits = if self.wait_on { self.moments.iter().filter(|m| !m.midi.is_empty()).map(|m| m.ms).collect() } else { vec![] };
        p.set_waits(waits);
    }

    fn save_session(&mut self) {
        let Some(id) = self.song_id else { return };
        if self.song.as_ref().is_none_or(|s| s.meta.song_id != id) {
            return;
        }
        Session { song_id: id, track: self.track, following: self.following }.save();
        self.song_tracks.remember(id, self.track);
    }

    // the selected track as a tone request; drums and vocals get none.
    fn tone_request(&self) -> Option<ToneRequest> {
        let song = self.song.as_ref()?;
        let meta = song.meta.tracks.get(self.track)?;
        let track = song.score.tracks.get(self.track)?;
        if meta.is_vocal_track || track.is_drums {
            return None;
        }
        Some(ToneRequest {
            song_id: song.meta.song_id,
            title: song.meta.title.clone(),
            artist: song.meta.artist.clone(),
            track: meta.name.clone(),
            instrument: meta.instrument.clone(),
        })
    }

    fn pedal_panel(&mut self) -> &mut PedalPanel {
        let (egui, sim) = (self.egui.clone(), self.pedal_sim);
        self.pedal.get_or_insert_with(|| PedalPanel::new(egui, sim))
    }

    fn show_pedal(&mut self, show: bool) {
        self.pedal_open = show;
        if show {
            let request = self.tone_request();
            let panel = self.pedal_panel();
            panel.set_song(request);
        }
        if let Some(p) = &mut self.pedal {
            p.set_active(show);
        }
    }

    // ------------------------------------------------------------------ playing

    fn playing(&self) -> bool {
        self.player.as_ref().is_some_and(|p| p.playing())
    }

    // "following" counts 5 s down on the lanes before the song starts, time to get the hands on the strings.
    fn play(&mut self) {
        if self.following {
            self.highway.count_in(COUNT_IN_SECONDS);
        } else if let Some(p) = &self.player {
            p.play();
        }
    }

    // the plain play and the space bar; a press while "following" counts in calls the count off.
    fn play_pause(&mut self) {
        if self.highway.counting_in() {
            self.highway.cancel_count_in();
        } else if self.playing() {
            if let Some(p) = &self.player {
                p.pause();
            }
        } else {
            self.play();
        }
    }

    // the listening play: on, it listens to the chosen input and plays, and every played beat with notes waits for
    // one of them to be heard before it goes on; off, it pauses.
    fn set_wait(&mut self, on: bool) {
        self.wait_on = on;
        if let Some(p) = &self.player {
            p.pause();
        }
        self.highway.cancel_count_in();
        self.set_status("", false);
        if on {
            if self.input.is_none() {
                self.wait_listens = true;
                self.start_listening();
            }
            // the input did not open: the wait has nothing to listen to.
            if self.input.is_none() {
                self.wait_on = false;
            }
        } else if self.wait_listens {
            self.wait_listens = false;
            self.stop_listening();
        }
        self.apply_waits();
        self.apply_mutes();
        if self.wait_on {
            self.play();
        }
    }

    fn set_mode(&mut self, following: bool) {
        if self.following == following {
            return;
        }
        self.following = following;
        self.highway.cancel_count_in();
        // listening while playing belongs to "following"; going back to the tab turns it off.
        if !following && self.wait_on {
            self.set_wait(false);
        }
        self.last_system = None;
        self.save_session();
    }

    fn set_speed(&mut self, percent: u32) {
        self.speed = percent;
        if let Some(p) = &self.player {
            p.set_speed(percent as f64 / 100.0);
        }
    }

    fn seek(&mut self, ms: f64) {
        if let Some(p) = &self.player {
            p.seek(ms);
        }
    }

    // ------------------------------------------------------------------ listening

    fn load_devices(&mut self) {
        match sdl::recording_devices() {
            Ok(d) => self.devices = d,
            Err(e) => {
                self.set_status(format!("sem áudio: {e}"), true);
                return;
            }
        }
        // the pedalboard shows up as a generic USB composite device; prefer it over webcams and headsets.
        self.device = self.devices.iter().position(|d| d.1.to_lowercase().contains("usb composite")).unwrap_or(0);
    }

    fn start_listening(&mut self) {
        let Some((id, _)) = self.devices.get(self.device).cloned() else { return };
        let wake = self.egui.clone();
        match Input::open(id, self.input_channel, move || wake.request_repaint()) {
            Ok(input) => {
                self.input = Some(input);
                self.highway.listening = true;
                // a new input counts its starts from zero.
                self.used_pick = 0;
                self.strikes.clear();
            }
            Err(e) => self.set_status(format!("não abriu a entrada: {e}"), true),
        }
    }

    fn stop_listening(&mut self) {
        self.input = None;
        self.highway.listening = false;
        self.heard_text = "—".into();
    }

    // the low strings sometimes read an octave up, so the pitch class has to match within an octave.
    fn hits(expected: &[i32], midi: i32) -> bool {
        expected.iter().any(|e| (midi - e) % 12 == 0 && (midi - e).abs() <= 12)
    }

    fn moment_at(&self, ms: f64) -> Option<&Moment> {
        let i = self.moments.partition_point(|m| m.ms <= ms + 0.5);
        self.moments.get(i.checked_sub(1)?)
    }

    fn listen(&mut self) {
        let Some(input) = &self.input else { return };
        let frame = *input.last.lock().unwrap();
        let mut heard = vec![];
        while let Some(h) = input.try_recv() {
            heard.push(h);
        }
        if frame.has_pitch() && frame.confidence > 0.7 && frame.rms > SILENCE_RMS {
            let midi = frame.midi().round() as i32;
            self.heard_text = format!("{} {:+.0}¢", note_name(midi), (frame.midi() - midi as f64) * 100.0);
        }
        let now = Instant::now();
        for h in heard {
            match h {
                Heard::Note(n) => {
                    self.result = if self.expected.is_empty() { None } else { Some(Self::hits(&self.expected, n.midi)) };
                }
                // a start's first sure pitch lets the waited beat through, without waiting for the note to hold.
                Heard::Struck(pick, midi) => {
                    self.strikes.push((pick, midi, now));
                    self.highway.heard(midi);
                }
            }
        }
        self.strikes.retain(|s| now.duration_since(s.2) <= EARLY_PICK);
        let Some(waited) = self.player.as_ref().and_then(|p| p.waiting()) else { return };
        let expected = self.moment_at(waited).map(|m| m.midi.clone()).unwrap_or_default();
        if let Some(&(pick, _, _)) = self.strikes.iter().rev().find(|s| s.0 > self.used_pick && Self::hits(&expected, s.1)) {
            self.used_pick = pick;
            if let Some(p) = &self.player {
                p.release();
            }
            self.set_status("", false);
        } else {
            let names: Vec<String> = expected.iter().map(|m| note_name(*m)).collect();
            self.set_status(format!("esperando {}", names.join(" ")), false);
        }
    }

    // ------------------------------------------------------------------ search

    // runs on Enter and when typing pauses; the same text twice in a row is not asked again.
    fn search(&mut self) {
        let q = self.search_text.trim().to_owned();
        let key = format!("{q}\n{:?}", self.difficulty);
        if q.is_empty() || self.searched.as_deref() == Some(&key) {
            return;
        }
        self.searched = Some(key);
        if q.to_lowercase().contains("songsterr.com/") {
            match songsterr::parse_song_id(&q) {
                Some(id) => {
                    self.leave_search();
                    self.open(id, None, None);
                }
                None => self.search_failed("não achei o id da música (-s<número>) nesse link".into()),
            }
            return;
        }
        self.search_version += 1;
        let version = self.search_version;
        // a search under way keeps the previous results until its own arrive, so typing does not blink the list.
        self.search_status = Some(("buscando…".into(), false));
        let (client, tx, wake, difficulty) = (self.client.clone(), self.search_rx.0.clone(), self.egui.clone(), self.difficulty);
        std::thread::spawn(move || {
            let result = client.search(&q, difficulty);
            let _ = tx.send((version, result, difficulty != SearchDifficulty::Any));
            wake.request_repaint();
        });
    }

    fn search_failed(&mut self, text: String) {
        self.search_status = Some((text, true));
        self.results.clear();
        self.results_count.clear();
        self.showing_history = false;
    }

    fn show_history(&mut self) {
        self.showing_history = true;
        self.search_status = None;
        self.results_count.clear();
    }

    // a picked song closes the list and leaves the box, so the keys go back to the player.
    fn leave_search(&mut self) {
        self.dropdown = false;
        self.egui.memory_mut(|m| m.surrender_focus(egui::Id::new("search-box")));
    }

    fn poll_background(&mut self) {
        while let Ok((version, result, filtered)) = self.search_rx.1.try_recv() {
            if version != self.search_version {
                continue;
            }
            match result {
                Ok(results) => {
                    self.results_count = if results.len() == 1 { "1 música".into() } else { format!("{} músicas", results.len()) };
                    self.search_status = results.is_empty().then(|| (format!("nada encontrado para “{}”", self.search_text.trim()), false));
                    self.results = results;
                    self.filtered = filtered;
                    self.showing_history = false;
                }
                Err(e) => {
                    // a failed search can be asked again with Enter.
                    self.searched = None;
                    self.search_failed(e);
                }
            }
        }
        while let Ok((version, result, from, track)) = self.load_rx.1.try_recv() {
            if version != self.load_version {
                continue;
            }
            match result {
                Ok(loaded) => self.opened(loaded, from, track),
                Err(e) => {
                    self.loading = None;
                    self.set_status(format!("não abriu: {e}"), true);
                }
            }
        }
        if let Some(at) = self.typing_at
            && at.elapsed() >= Duration::from_millis(400)
        {
            self.typing_at = None;
            self.search();
        }
    }

    // ------------------------------------------------------------------ drawing

    fn top_bar(&mut self, ui: &mut Ui) {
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
        self.pill_rect = pill;
        let focused = self.egui.memory(|m| m.has_focus(egui::Id::new("search-box")));
        let p = ui.painter();
        let go = Rect::from_min_max(pos2(pill.right() - 56.0, pill.top()), pill.max);
        let go_resp = ui.interact(go, ui.id().with("search-go"), Sense::click()).on_hover_text("buscar");
        p.rect_filled(go, CornerRadius { nw: 0, sw: 0, ne: 18, se: 18 }, if go_resp.hovered() { FAINT } else { ROW });
        p.line_segment([go.left_top(), go.left_bottom()], Stroke::new(1.0, FAINT));
        p.rect_stroke(pill, 18.0, Stroke::new(1.0, if focused { BRASS } else { FAINT }), StrokeKind::Inside);
        // a magnifier: a ring and its handle.
        let c = go.center() + vec2(-2.0, -2.0);
        p.circle_stroke(c, 5.5, Stroke::new(1.5, INK));
        p.line_segment([c + vec2(4.0, 4.0), c + vec2(8.5, 8.5)], Stroke::new(1.5, INK));
        if go_resp.clicked() {
            self.typing_at = None;
            self.dropdown = true;
            self.searched = None;
            self.search();
        }

        let text_rect = Rect::from_min_max(pos2(pill.left() + 16.0, pill.top()), pos2(go.left() - 30.0, pill.bottom()));
        let edit = ui.put(
            text_rect,
            TextEdit::singleline(&mut self.search_text)
                .id(egui::Id::new("search-box"))
                .hint_text(RichText::new("buscar artista, música ou link").color(FAINT))
                .frame(egui::Frame::NONE)
                .vertical_align(Align::Center)
                .font(mono(13.0))
                .text_color(INK)
                .desired_width(text_rect.width()),
        );
        if self.focus_search {
            self.focus_search = false;
            edit.request_focus();
        }
        if edit.gained_focus() || edit.clicked() {
            self.dropdown = true;
        }
        if edit.changed() {
            self.dropdown = true;
            self.typing_at = (self.search_text.trim().chars().count() >= 2).then(Instant::now);
            // with nothing searched the search lists the recent songs; clearing the box brings them back.
            if self.search_text.trim().is_empty() {
                self.search_version += 1;
                self.searched = None;
                self.show_history();
            }
        }
        if edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            self.typing_at = None;
            self.dropdown = true;
            self.search();
            edit.request_focus();
        }
        if focused && ui.input(|i| i.key_pressed(Key::Escape)) {
            self.dropdown = false;
        }
        // the x inside the box clears it, which brings the recent songs back.
        if !self.search_text.is_empty() {
            let x = Rect::from_center_size(pos2(go.left() - 16.0, pill.center().y), vec2(22.0, 22.0));
            let r = ui.interact(x, ui.id().with("search-clear"), Sense::click()).on_hover_text("limpar");
            if r.hovered() {
                ui.painter().rect_filled(x, 6.0, ROW);
            }
            theme::cross(ui.painter(), x.center(), 4.0, if r.hovered() { INK } else { SUBTLE });
            if r.clicked() {
                self.search_text.clear();
                self.search_version += 1;
                self.searched = None;
                self.show_history();
                edit.request_focus();
            }
        }

        // songsterr's difficulty filter: it keeps the songs with a guitar part at the level picked.
        let combo_rect = Rect::from_min_size(pos2(pill.right() + 14.0, pill.center().y - 12.0), vec2(170.0, 24.0));
        let options: Vec<(SearchDifficulty, String)> = SearchDifficulty::ALL.iter().map(|d| (*d, d.label().to_owned())).collect();
        let mut difficulty = self.difficulty;
        let changed = ui
            .scope_builder(UiBuilder::new().max_rect(combo_rect), |ui| theme::combo(ui, "difficulty", 150.0, &mut difficulty, &options))
            .inner;
        if changed {
            // a new level searches the text in the box again; with nothing typed the recent songs stay.
            self.difficulty = difficulty;
            self.typing_at = None;
            self.search();
        }
    }

    fn dropdown(&mut self, ctx: &egui::Context) {
        if !self.dropdown || !self.top_open {
            return;
        }
        let pill = self.pill_rect;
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
                            if let Some((text, error)) = &self.search_status {
                                ui.label(RichText::new(text).color(if *error { RUST } else { FAINT }));
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                theme::faint(ui, &self.results_count);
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
            self.dropdown = false;
        }
    }

    fn result_rows(&mut self, ui: &mut Ui) {
        let mut open: Option<(SearchSong, Option<usize>)> = None;
        let mut forget: Option<i64> = None;
        if self.showing_history {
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
                let (row, x) = result_row(ui, song, None, Some(song.song_id) == self.song_id, true);
                if x {
                    forget = Some(song.song_id);
                } else if row {
                    open = Some((song.clone(), None));
                }
            }
        } else {
            for song in &self.results {
                // filtered results open on the part that met the difficulty, as songsterr's do.
                let track = if self.filtered { song.default_track.and_then(|t| usize::try_from(t).ok()) } else { None };
                if result_row(ui, song, track, Some(song.song_id) == self.song_id, false).0 {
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
            self.open(song.song_id, Some(song), track);
        }
    }

    fn info_drawer(&mut self, ui: &mut Ui) {
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            theme::head(ui, "FAIXA");
            ui.add_space(6.0);
            if let Some(song) = &self.song {
                let options: Vec<(usize, String)> = song.score.tracks.iter().enumerate().map(|(i, t)| (i, t.name.clone())).collect();
                let mut track = self.track;
                if theme::combo(ui, "track", 320.0, &mut track, &options) {
                    self.track = track;
                    self.track_changed();
                }
            } else {
                theme::faint(ui, "—");
            }
        });
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.add_space(16.0);
            theme::head(ui, "ESCUTA");
            ui.add_space(6.0);
            self.input_picker(ui, "input", 240.0);
            let channels: Vec<(InputChannel, String)> = InputChannel::ALL.iter().map(|c| (*c, c.label().to_owned())).collect();
            let mut channel = self.input_channel;
            if theme::combo(ui, "channel", 136.0, &mut channel, &channels) {
                self.input_channel = channel;
                if let Some(i) = &self.input {
                    i.set_channel(channel);
                }
            }
            if theme::tab(ui, "escutar", self.input.is_some(), !self.devices.is_empty()).clicked() {
                if self.input.is_some() {
                    self.stop_listening();
                    if self.wait_on {
                        self.set_wait(false);
                    }
                } else {
                    self.start_listening();
                }
            }
            // rms of a guitar DI sits around 0.01–0.3; a square root spreads that over the bar.
            let level = self.input.as_ref().map(|i| i.last.lock().unwrap().rms).unwrap_or(0.0);
            theme::level(ui, 80.0, (level * 3.0).sqrt().min(1.0) as f32, SAGE);
            ui.add_space(20.0);
            theme::faint(ui, "tocada");
            ui.add_sized(vec2(96.0, 22.0), egui::Label::new(RichText::new(&self.heard_text).font(bold(16.0)).color(INK)));
            theme::faint(ui, "esperada");
            let expected = if self.expected.is_empty() {
                "—".to_owned()
            } else {
                self.expected.iter().map(|m| note_name(*m)).collect::<Vec<_>>().join(" ")
            };
            ui.add_sized(vec2(72.0, 22.0), egui::Label::new(RichText::new(expected).font(bold(16.0)).color(INK)));
            if let Some(hit) = self.result {
                ui.label(RichText::new(if hit { "✓" } else { "✗" }).font(bold(16.0)).color(if hit { SAGE } else { RUST }));
            }
        });
        ui.add_space(8.0);
    }

    // the input the listening reads; the drawer's and the wait's pickers are one choice under two faces.
    fn input_picker(&mut self, ui: &mut Ui, id: &str, width: f32) {
        let options: Vec<(usize, String)> = self.devices.iter().enumerate().map(|(i, d)| (i, d.1.clone())).collect();
        let mut device = self.device;
        if theme::combo(ui, id, width, &mut device, &options) {
            self.device = device;
            if self.input.is_some() {
                self.stop_listening();
                self.start_listening();
            }
        }
    }

    fn player_bar(&mut self, ui: &mut Ui) {
        let full = ui.max_rect();
        let third = full.width() / 4.0;
        let left = Rect::from_min_max(full.min, pos2(full.left() + third, full.bottom()));
        let middle = Rect::from_min_max(pos2(left.right() + 24.0, full.top()), pos2(full.right() - third - 24.0, full.bottom()));
        let right = Rect::from_min_max(pos2(full.right() - third, full.top()), full.max);

        ui.scope_builder(UiBuilder::new().max_rect(left), |ui| {
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.add_space(6.0);
                let (title, artist) = self.song.as_ref().map(|s| (s.score.title.clone(), s.score.artist.clone())).unwrap_or(("—".into(), String::new()));
                ui.add(egui::Label::new(RichText::new(title).font(bold(13.0)).color(INK)).truncate());
                ui.add(egui::Label::new(RichText::new(artist).color(FAINT)).truncate());
            });
        });

        let middle = Rect::from_center_size(middle.center(), vec2(middle.width().min(640.0), middle.height()));
        let has_song = self.song.is_some();
        let playing = self.playing();
        // the round play keeps the center; the listening play sits to its right, "following"'s only.
        let play = Rect::from_center_size(pos2(middle.center().x, middle.top() + 21.0), vec2(34.0, 34.0));
        let r = ui.interact(play, ui.id().with("play"), if has_song { Sense::click() } else { Sense::hover() });
        let fill = if !has_song {
            FAINT
        } else if r.hovered() {
            BRASS
        } else {
            INK
        };
        ui.painter().circle_filled(play.center(), 17.0, fill);
        if playing && !self.wait_on {
            theme::pause_bars(ui.painter(), play.center(), 10.0, 12.0, BG);
        } else {
            theme::triangle(ui.painter(), play.center(), 10.0, 12.0, BG);
        }
        if r.clicked() {
            // the plain play leaves the listening play, which pauses.
            if self.wait_on {
                self.set_wait(false);
            } else {
                self.play_pause();
            }
        }
        // the speed sits left of the play: slower to learn a part, at the same pitch.
        let speed_rect = Rect::from_min_size(pos2(play.left() - 16.0 - 86.0, play.center().y - 12.0), vec2(86.0, 24.0));
        let options: Vec<(u32, String)> = SPEEDS.iter().map(|s| (*s, format!("{s}%"))).collect();
        let mut speed = self.speed;
        let changed = ui.scope_builder(UiBuilder::new().max_rect(speed_rect), |ui| theme::combo(ui, "speed", 66.0, &mut speed, &options)).inner;
        if changed {
            self.set_speed(speed);
        }
        if self.following {
            let wait = Rect::from_center_size(pos2(play.right() + 14.0 + 13.0, play.center().y), vec2(26.0, 26.0));
            let r = ui
                .interact(wait, ui.id().with("wait"), if has_song { Sense::click() } else { Sense::hover() })
                .on_hover_text("tocar escutando: pausa em cada nota até ela ser tocada na entrada escolhida");
            let p = ui.painter();
            let (ring, icon_color, fill) = if !has_song {
                (FAINT, FAINT, Color32::TRANSPARENT)
            } else if self.wait_on {
                (BRASS, BG, BRASS)
            } else if r.hovered() {
                (BRASS, BRASS, Color32::TRANSPARENT)
            } else {
                (SUBTLE, SUBTLE, Color32::TRANSPARENT)
            };
            p.circle(wait.center(), 12.5, fill, Stroke::new(1.5, ring));
            if self.wait_on {
                theme::pause_bars(p, wait.center(), 8.0, 10.0, icon_color);
            } else {
                theme::triangle(p, wait.center(), 8.0, 10.0, icon_color);
            }
            // a note in its corner.
            let badge = wait.right_bottom() + vec2(-1.0, -2.0);
            p.circle_filled(badge, 6.5, BG);
            p.circle_filled(badge + vec2(-1.5, 2.0), 2.0, BRASS);
            p.line_segment([badge + vec2(0.3, 2.0), badge + vec2(0.3, -4.0)], Stroke::new(1.0, BRASS));
            p.line_segment([badge + vec2(0.3, -4.0), badge + vec2(3.0, -2.0)], Stroke::new(1.0, BRASS));
            if r.clicked() {
                self.set_wait(!self.wait_on);
            }
            let picker = Rect::from_min_size(pos2(wait.right() + 14.0, wait.center().y - 12.0), vec2(160.0, 24.0));
            ui.scope_builder(UiBuilder::new().max_rect(picker), |ui| self.input_picker(ui, "wait-input", 150.0));
        }

        // the seek bar under it, with the times either side.
        let position = self.player.as_ref().map(|p| p.position()).unwrap_or(0.0);
        let end = self.song.as_ref().map(|s| s.timeline.end_ms).unwrap_or(0.0);
        let y = play.bottom() + 12.0;
        let p = ui.painter();
        p.text(pos2(middle.left() + 36.0, y), Align2::RIGHT_CENTER, format_time(position), mono(11.0), SUBTLE);
        p.text(pos2(middle.right() - 36.0, y), Align2::LEFT_CENTER, format_time(end), mono(11.0), SUBTLE);
        let bar = Rect::from_min_max(pos2(middle.left() + 46.0, y - 9.0), pos2(middle.right() - 46.0, y + 9.0));
        let fraction = if end > 0.0 { (position / end) as f32 } else { 0.0 };
        let picked = ui.scope_builder(UiBuilder::new().max_rect(bar), |ui| theme::seek_bar(ui, bar.width(), fraction, has_song).1).inner;
        if let Some(k) = picked {
            self.seek(k as f64 * end);
        }

        // the pedal icon in the corner opens the pedal drawer; only what needs seeing shows beside it.
        ui.scope_builder(UiBuilder::new().max_rect(right), |ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let r = theme::icon(ui, vec2(36.0, 36.0), self.pedal_open, |p, rect, color| pedal_icon(p, rect, color)).on_hover_text("pedaleira");
                if r.clicked() {
                    self.show_pedal(!self.pedal_open);
                }
                ui.add_space(12.0);
                let (text, error) = &self.status;
                ui.add(egui::Label::new(RichText::new(text).color(if *error { RUST } else { FAINT })).truncate());
            });
        });
    }

    fn content(&mut self, ui: &mut Ui) {
        let rect = ui.max_rect();
        let p = ui.painter().clone();
        p.rect_filled(rect, 0.0, BG);
        // the 15px on top leave room for the tab hanging from the top bar's line.
        let inner = Rect::from_min_max(pos2(rect.left(), rect.top() + 15.0), rect.max);
        let position = self.player.as_ref().map(|p| p.position()).unwrap_or(0.0);
        let playing = self.playing();

        if self.loading.is_none() && self.song.is_some() {
            if self.following {
                self.highway.set_position(position);
                self.highway.draw(&p, inner);
            } else {
                ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| self.sheet(ui, position, playing));
            }
        } else if self.song.is_none() && self.loading.is_none() {
            p.text(inner.center(), Align2::CENTER_CENTER, "▸ busque uma música para abrir a tablatura", mono(13.0), FAINT);
        }
        // covers the sheet while a song downloads and lays out.
        if let Some(text) = &self.loading {
            p.rect_filled(inner, 0.0, BG);
            p.text(inner.center() - vec2(0.0, 8.0), Align2::CENTER_CENTER, text, mono(13.0), FAINT);
            let track = Rect::from_center_size(inner.center() + vec2(0.0, 12.0), vec2(160.0, 2.0));
            p.rect_filled(track, 0.0, ROW);
            let t = (self.started.elapsed().as_secs_f32() * 0.8).fract();
            let x0 = track.left() + track.width() * (t * 1.3 - 0.3).max(0.0);
            let x1 = track.left() + track.width() * (t * 1.3).min(1.0);
            p.rect_filled(Rect::from_min_max(pos2(x0, track.top()), pos2(x1, track.bottom())), 0.0, BRASS);
            ui.ctx().request_repaint_after(FRAME);
        }
        p.rect_filled(Rect::from_min_size(rect.min, vec2(rect.width(), 1.0)), 0.0, FAINT);
        if theme::handle(ui, pos2(rect.left() + 16.0, rect.top()), true, self.top_open).on_hover_text("busca e modo").clicked() {
            self.top_open = !self.top_open;
            if !self.top_open {
                self.dropdown = false;
            }
        }

        // the pedal on the right, drawn over the sheet.
        if self.pedal_open && self.pedal.is_some() {
            let drawer = Rect::from_min_max(pos2(rect.right() - pedal_panel::WIDTH, rect.top() + 1.0), rect.max);
            egui::Area::new(egui::Id::new("pedal-drawer")).order(Order::Middle).fixed_pos(drawer.min).show(ui.ctx(), |ui| {
                ui.set_min_size(drawer.size());
                ui.set_max_size(drawer.size());
                ui.painter().rect_filled(drawer, 0.0, BG);
                ui.painter().rect_filled(Rect::from_min_size(drawer.min, vec2(1.0, drawer.height())), 0.0, FAINT);
                let body = Rect::from_min_max(drawer.min + vec2(16.0, 22.0), drawer.max - vec2(14.0, 0.0));
                ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
                    if let Some(panel) = &mut self.pedal {
                        panel.ui(ui);
                    }
                });
            });
        }
    }

    // ctrl+scroll over the tab zooms it, keeping the line under the pointer in place; ctrl+plus, minus and 0 do too.
    // The rest of the window keeps its size.
    fn zoom_sheet(&mut self, ui: &Ui) {
        let typing = ui.ctx().memory(|m| m.focused().is_some());
        let area = ui.max_rect();
        let (delta, pointer) = ui.input_mut(|i| {
            let mut delta = if i.pointer.hover_pos().is_some_and(|p| area.contains(p)) { i.zoom_delta() } else { 1.0 };
            if !typing {
                if i.consume_key(Modifiers::COMMAND, Key::Plus) || i.consume_key(Modifiers::COMMAND, Key::Equals) {
                    delta = ZOOM_STEP;
                } else if i.consume_key(Modifiers::COMMAND, Key::Minus) {
                    delta = 1.0 / ZOOM_STEP;
                } else if i.consume_key(Modifiers::COMMAND, Key::Num0) {
                    delta = 1.0 / self.zoom;
                }
            }
            (delta, i.pointer.hover_pos())
        });
        if delta == 1.0 {
            return;
        }
        let zoom = (self.zoom * delta).clamp(*ZOOM.start(), *ZOOM.end());
        if zoom == self.zoom {
            return;
        }
        let anchor = pointer.filter(|p| area.contains(*p)).map_or(0.0, |p| p.y - area.top());
        self.scroll_to = Some(((self.scroll_now + anchor) * zoom / self.zoom - anchor).max(0.0));
        self.scroll_anim = None;
        self.zoom = zoom;
        Zoom::save(zoom);
    }

    fn sheet(&mut self, ui: &mut Ui, position: f64, playing: bool) {
        self.zoom_sheet(ui);
        let z = self.zoom;
        let width = ui.available_width().floor();
        // the page is laid out narrower by the zoom, then drawn larger by it.
        let page_w = (width / z).floor();
        let Some(song) = &self.song else { return };
        let track = &song.score.tracks[self.track];
        let stale = self.sheet.as_ref().is_none_or(|s| (s.2 - page_w).abs() > 1.0 || s.3 != self.track);
        if stale {
            let layout = SheetLayout::new(&song.score, track, page_w);
            let cursor = CursorMap::new(&layout, &song.timeline);
            self.sheet = Some((layout, cursor, page_w, self.track));
        }
        let (layout, cursor_map, _, _) = self.sheet.as_ref().unwrap();
        let cursor = if position > 0.0 || playing { cursor_map.at(position) } else { None };

        // the system the cursor is on comes up to the top as the song moves to it.
        let view_h = ui.available_height();
        if let Some(c) = cursor
            && let Some(bb) = layout.bars.get(c.bar)
        {
            if self.last_system != Some(bb.system) {
                let system = &layout.systems[bb.system];
                let (top, bottom) = (system.top * z, system.bottom * z);
                let visible = top >= self.scroll_now && bottom <= self.scroll_now + view_h;
                if playing || !visible {
                    let target = (top - 12.0).clamp(0.0, (layout.height * z - view_h).max(0.0));
                    self.scroll_anim = Some((self.scroll_now, target, Instant::now()));
                }
                self.last_system = Some(bb.system);
            }
        }
        let mut area = egui::ScrollArea::vertical().id_salt(("sheet", self.track)).auto_shrink([false, false]);
        if let Some(y) = self.scroll_to.take() {
            area = area.vertical_scroll_offset(y);
            self.scroll_anim = None;
        } else if let Some((from, to, at)) = self.scroll_anim {
            let k = (at.elapsed().as_secs_f32() / 0.35).min(1.0);
            let eased = 1.0 - (1.0 - k).powi(3);
            area = area.vertical_scroll_offset(from + (to - from) * eased);
            if k >= 1.0 {
                self.scroll_anim = None;
            }
        }
        let song = self.song.as_ref().unwrap();
        let (layout, cursor_map, _, _) = self.sheet.as_ref().unwrap();
        let mut seek_to = None;
        let output = area.show_viewport(ui, |ui, viewport| {
            let origin = ui.max_rect().min.to_vec2();
            let (rect, response) = ui.allocate_exact_size(vec2(width, layout.height * z), Sense::click());
            let paint = sheet::Paint { score: &song.score, track, layout, cursor };
            // the zoom about the page's corner: what the pen draws through, undone for the pointer.
            let zoom = TSTransform::new(origin * (1.0 - z), z);
            let visible = Rect::from_min_max((viewport.min.to_vec2() / z).to_pos2(), (viewport.max.to_vec2() / z).to_pos2());
            let spots = paint.draw(&sheet::Pen::new(ui.painter(), origin, z), origin, visible);
            if response.clicked()
                && let Some(p) = response.interact_pointer_pos()
                && let Some((bar, tick)) = layout.hit(zoom.inverse() * p - origin)
            {
                seek_to = cursor_map.time_of(bar, tick, &song.timeline, position);
            }
            // the chord under the pointer: its name, how to hold it in the track's tuning and which finger is which.
            if let Some(hover) = response.hover_pos()
                && let Some(spot) = spots.iter().find(|s| s.rect.contains(zoom.inverse() * hover))
            {
                chord_tooltip(ui.ctx(), &spot.name, &track.tuning, zoom * spot.rect);
            }
            let _ = rect;
        });
        self.scroll_now = output.state.offset.y;
        if let Some(ms) = seek_to {
            self.seek(ms);
        }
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
        let xr = ui.interact(x, ui.id().with(("forget", song.song_id)), Sense::click()).on_hover_text("tirar do histórico");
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

fn chord_tooltip(ctx: &egui::Context, name: &str, tuning: &[i32], near: Rect) {
    egui::Area::new(egui::Id::new("chord-hint")).order(Order::Tooltip).fixed_pos(near.left_bottom() + vec2(0.0, 6.0)).show(ctx, |ui| {
        egui::Frame::new().fill(BG).stroke(Stroke::new(1.0, FAINT)).inner_margin(10).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.label(RichText::new(name).font(bold(13.0)).color(INK));
            match crate::chords::shape(name, tuning) {
                Some(shape) => {
                    chord_diagram::show(ui, &shape);
                    ui.label(RichText::new("1 indicador · 2 médio\n3 anelar · 4 mínimo").font(mono(11.0)).color(SUBTLE));
                }
                None => {
                    ui.label(RichText::new("não sei montar esse acorde").font(mono(11.0)).color(SUBTLE));
                }
            }
        });
    });
}

// a pedalboard seen from above: its body, three knobs and two footswitches.
fn pedal_icon(p: &egui::Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let s = Stroke::new(1.3, color);
    let body = Rect::from_center_size(c, vec2(19.5, 14.5));
    p.rect_stroke(body, 2.25, s, StrokeKind::Middle);
    for dx in [-5.25, 0.0, 5.25] {
        p.circle_stroke(c + vec2(dx, -3.75), 0.6, s);
    }
    for dx in [-4.5, 4.5] {
        p.circle_stroke(c + vec2(dx, 3.0), 1.85, s);
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_background();
        self.listen();
        if let Some(p) = &mut self.pedal {
            p.update();
        }
        if self.highway.count_done()
            && let Some(p) = &self.player
        {
            p.play();
        }
        let position = self.player.as_ref().map(|p| p.position()).unwrap_or(0.0);
        let waited = self.player.as_ref().and_then(|p| p.waiting());
        self.expected = self.moment_at(waited.unwrap_or(position)).map(|m| m.midi.clone()).unwrap_or_default();
        if waited.is_none() && self.status.0.starts_with("esperando") {
            self.set_status("", false);
        }

        // keys reach the player unless a text field has them.
        let typing = ctx.memory(|m| m.focused().is_some());
        if !typing {
            let (space, slash, p) = ctx.input(|i| {
                let plain = i.modifiers.is_none();
                (plain && i.key_pressed(Key::Space), plain && i.key_pressed(Key::Slash), plain && i.key_pressed(Key::P))
            });
            if space && self.song.is_some() {
                if waited.is_some() {
                    if let Some(p) = &self.player {
                        p.release();
                    }
                } else {
                    self.play_pause();
                }
            }
            if slash {
                self.top_open = true;
                self.focus_search = true;
            }
            if p {
                self.show_pedal(!self.pedal_open);
            }
        }

        if self.playing() || self.highway.animating() || self.input.is_some() || self.scroll_anim.is_some() {
            ctx.request_repaint_after(FRAME);
        }
        if self.typing_at.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        self.snapshot(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        egui::Panel::bottom("player-bar")
            .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin { left: 16, right: 12, top: 8, bottom: 8 }))
            .exact_size(80.0)
            .show(ui, |ui| self.player_bar(ui));
        // the drawer over the player bar: a tab on the line pulls up the track and listening controls.
        egui::Panel::bottom("info-drawer").frame(egui::Frame::new().fill(BG)).show(ui, |ui| {
            let line = ui.max_rect();
            ui.add_space(14.0);
            ui.painter().rect_filled(Rect::from_min_size(line.min + vec2(0.0, 13.0), vec2(line.width(), 1.0)), 0.0, FAINT);
            if theme::handle(ui, pos2(line.left() + 16.0, line.top()), false, !self.info_open).on_hover_text("faixa e escuta").clicked() {
                self.info_open = !self.info_open;
            }
            if self.info_open {
                self.info_drawer(ui);
            }
        });
        if self.top_open {
            egui::Panel::top("top-bar")
                .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin { left: 16, right: 16, top: 10, bottom: 10 }))
                .exact_size(56.0)
                .show(ui, |ui| self.top_bar(ui));
        }
        egui::CentralPanel::no_frame().show(ui, |ui| self.content(ui));
        self.dropdown(&ctx);
    }
}

impl App {
    fn snapshot(&mut self, ctx: &egui::Context) {
        let Some((path, start, asked, saved)) = &mut self.snapshot else { return };
        let images: Vec<Arc<egui::ColorImage>> = ctx.input(|i| {
            i.raw
                .events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Screenshot { image, .. } => Some(image.clone()),
                    _ => None,
                })
                .collect()
        });
        for image in images {
            *saved += 1;
            let stem = path.strip_suffix(".png").unwrap_or(path);
            let file = format!("{stem}-{saved}.png");
            let bytes: Vec<u8> = image.pixels.iter().flat_map(|c| [c.r(), c.g(), c.b(), 255]).collect();
            if let Some(img) = image::RgbaImage::from_raw(image.size[0] as u32, image.size[1] as u32, bytes) {
                let _ = img.save(&file);
            }
        }
        if *saved >= 3 {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        let due = Duration::from_millis(7000 + 150 * *asked as u64);
        if *asked < 3 && start.elapsed() >= due {
            *asked += 1;
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::UserData::default()));
        }
        ctx.request_repaint_after(Duration::from_millis(50));
    }
}

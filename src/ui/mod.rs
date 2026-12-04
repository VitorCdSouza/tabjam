//! The window, laid out as docs/ui-handoff.md §2 draws it: the top bar (view, search, pedal chip), the row of song
//! tabs (with two songs or more), the song strip (title, tracks, capo, key), the tab or the highway in the middle,
//! the bottom dock, the transport at the bottom and the pedal panel on the right, pushing the middle aside.
//!
//! Every open song is a tab (§4.1). The tab in front lives in `App::cur`; the others keep theirs in `SongTab::parked`
//! and swap in when they come to the front. One player plays the tab in front only.
//!
//! Each region is drawn by its own file: `top_bar.rs` (bar and search), `song_strip.rs` (song tabs and strip),
//! `content.rs` (the middle: empty and loading states, toasts, the network band, the count-in), `sheet_view.rs`
//! (the scrolling, zooming tab), `highway.rs`, `transport.rs`, `dock.rs` and `pedal_panel.rs`. Shared controls are
//! in `widgets.rs`; the tokens in `crate::theme`.

mod chord_diagram;
mod content;
mod dock;
mod highway;
mod pedal_panel;
mod sheet;
mod sheet_view;
mod song_strip;
mod sound;
mod theme;
mod top_bar;
mod transport;
mod widgets;

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use eframe::egui::{self, Key, Modifiers, Rect, Ui, ViewportCommand};

use crate::audio::input::{Heard, Input, InputChannel};
use crate::audio::chroma::{self, Chroma};
use crate::audio::pitch::{self, SILENCE_RMS};
use crate::audio::sdl::RATE;
use crate::audio::player::{ChannelSetup, Player};
use crate::audio::sdl;
use crate::music::{format_time, note_name};
use crate::pedal::tone::ToneRequest;
use crate::score::{self, Score};
use crate::songsterr::{self, Client, SearchSong, SongMeta};
use crate::sound::{ClickSettings, SoundSettings, SoundStore};
use crate::state::{History, SavedTab, Session, SongTracks, TabsSession, Zoom};
use crate::theme::{color, size};
use crate::timeline::{self, MidiEvent, Timeline};
use highway::Highway;
use pedal_panel::PedalPanel;
use sheet::{CursorMap, Layout as SheetLayout};

const COUNT_IN_SECONDS: u64 = 5;
// the pace of everything that moves: about 60 frames a second.
const FRAME: Duration = Duration::from_millis(16);
// a note played this long before its beat comes still lets the beat through.
const EARLY_PICK: Duration = Duration::from_millis(250);
// a strum's chromagram is read this long after its pick.
const CHORD_LATE_MS: f64 = (chroma::AFTER_PICK as f64 + 0.5) * pitch::HOP as f64 * 1000.0 / RATE as f64;
// how far ctrl+scroll zooms the tab out and in, and how much a ctrl+plus or minus does.
const ZOOM: std::ops::RangeInclusive<f32> = 0.5..=3.0;
const ZOOM_STEP: f32 = 1.1;
// the egui zoom factor the whole window is drawn at, on top of the screen's own scale.
const UI_SCALE: f32 = 0.9;
// the speed's step and range, in percent of the written tempo (§6.2).
const SPEED_STEP: u32 = 5;
const SPEED_MIN: u32 = 25;
const SPEED_MAX: u32 = 100;
// a toast goes away after this; errors stay until resolved (§5.3).
const TOAST_FOR: Duration = Duration::from_secs(4);

pub fn run(args: Vec<String>) -> i32 {
    let icon = image::load_from_memory(include_bytes!("../../assets/tabjam.png")).ok().map(|i| {
        let i = i.to_rgba8();
        egui::IconData { width: i.width(), height: i.height(), rgba: i.into_raw() }
    });
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("TabJam")
        .with_app_id("tabjam")
        .with_inner_size([1600.0, 960.0])
        .with_min_inner_size([1180.0, 720.0]);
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
            // the whole interface at 90% of its designed size: the user found it too big.
            cc.egui_ctx.set_zoom_factor(UI_SCALE);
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

pub struct Song {
    pub meta: SongMeta,
    pub score: Score,
    pub timeline: Timeline,
    // songsterr's parts as downloaded, so a capo change can build the score again (song_strip.rs), and the
    // `TabState::capo` the score was built with.
    pub parts: Vec<serde_json::Value>,
    pub built_capo: i32,
}

struct Loaded {
    song: Song,
    events: Vec<MidiEvent>,
}

// the notes of one moment of the shown track: where it starts, and what it expects to hear.
pub struct Moment {
    pub ms: f64,
    pub midi: Vec<i32>,
}

/// What one song tab keeps (§4.1, "Cada aba guarda"). The tab in front keeps it in `App::cur`.
#[derive(Default)]
pub struct TabState {
    pub song: Option<Song>,
    // the song's MIDI as built, before the key (`transpose`) is applied, and the channels' setup.
    pub events: Vec<MidiEvent>,
    pub setup: Vec<ChannelSetup>,
    pub track: usize,
    // where the tab stood when it went to the back, in ms.
    pub position: f64,
    // percent of the written tempo.
    pub speed: u32,
    // the A–B loop, in ms; the player goes back to A when it reaches B.
    pub loop_ab: Option<(f64, f64)>,
    // the capo the frets are read from (0 = as the song is written, -1 = none, n = fret n; see song_strip.rs) and the
    // key change in half steps (the playback's pitch; the tab stays as written).
    pub capo: i32,
    pub transpose: i32,
    pub highway: Highway,
    pub moments: Vec<Moment>,
    // the sheet laid out for a page width and track: layout, cursor map, width, track.
    pub sheet: Option<(SheetLayout, CursorMap, f32, usize)>,
    pub scroll: f32,
    // "Baixando a tablatura…" while the song downloads; the track asked for before it came.
    pub loading: Option<String>,
    pub wanted_track: Option<usize>,
    pub load_error: Option<String>,
    // what the song plays (docs/ui-handoff-som.md), kept by song in `SoundStore`.
    pub sound: SoundSettings,
}

impl TabState {
    fn new() -> TabState {
        TabState { speed: 100, ..Default::default() }
    }
}

pub struct SongTab {
    // stays the same while the tab is open, so a download that arrives late finds its tab.
    pub key: u64,
    pub song_id: i64,
    pub title: String,
    pub artist: String,
    // the tab's state while another tab is in front; a placeholder while this one is.
    pub parked: TabState,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ToastKind {
    Info,
    Success,
    Warn,
    Error,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ToastAction {
    /// Opens the pedal panel on the "copy 9D to…" action (§4.1 step 3).
    CopyToneSlot,
    /// Asks the network again: the search or the song that failed.
    Retry,
}

pub struct Toast {
    pub kind: ToastKind,
    pub title: String,
    pub detail: String,
    pub action: Option<(String, ToastAction)>,
    pub at: Instant,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dock {
    Mixer,
    Fretboard,
}

pub struct App {
    egui: egui::Context,
    client: Arc<Client>,
    player: Option<Player>,

    // the song tabs and the one in front; `cur` is its state.
    tabs: Vec<SongTab>,
    active: usize,
    cur: TabState,
    next_key: u64,
    closed: Vec<SavedTab>,
    // the song that was playing when its tab went to the back, and where: the tone's toast tells it.
    pub last_switch: Option<(String, f64)>,

    // global (§4.1 "Vale para todas").
    following: bool,
    focus: bool,
    pedal_open: bool,
    pedal: Option<PedalPanel>,
    pedal_sim: bool,
    dock: Option<Dock>,
    help_open: bool,
    prefs_open: bool,
    // the click's accent and subdivision, for every song; each song's source and volumes are in its `TabState`.
    click: ClickSettings,
    sound_store: SoundStore,
    sound_ui: sound::SoundUi,
    count_in_on: bool,
    // the correction to the output's measured latency, in ms (`Player::set_latency_fix`).
    output_fix_ms: i32,
    count_end: Option<Instant>,

    search: top_bar::SearchState,
    transport: transport::TransportState,
    strip: song_strip::StripState,
    dock_state: dock::DockState,

    load_rx: (Sender<(u64, Result<Loaded, String>, Option<SearchSong>, Option<usize>)>, Receiver<(u64, Result<Loaded, String>, Option<SearchSong>, Option<usize>)>),
    toasts: Vec<Toast>,
    // the network failed (search or download): the band over the middle (§5.3) until something gets through.
    net_error: Option<String>,

    devices: Vec<(u32, String)>,
    device: usize,
    // an input picked by hand stays picked; until then the pedal's input is taken when it shows up.
    device_picked: bool,
    devices_at: Instant,
    input_channel: InputChannel,
    input: Option<Input>,
    wait_on: bool,
    wait_listens: bool,
    strikes: Vec<(i32, i32, Instant)>,
    // the chromagrams of the latest starts, as (start number, chromagram, when), for a waited chord.
    chords: Vec<(i32, Chroma, Instant)>,
    used_pick: i32,
    expected: Vec<i32>,
    heard_text: String,
    heard_midi: Option<i32>,
    // the pitch classes of the last strum on an expected chord, shown in "Tocada" for a while instead of the one
    // pitch YIN reads in it.
    heard_chord: Option<(String, Instant)>,
    result: Option<bool>,

    song_tracks: SongTracks,
    history: Vec<SearchSong>,
    snapshot: Option<(String, Instant, u32, Arc<std::sync::atomic::AtomicU32>)>,
    play_when_ready: bool,
    zoom: f32,
    last_system: Option<usize>,
    scroll_to: Option<f32>,
    scroll_anim: Option<(f32, f32, Instant)>,
    scroll_now: f32,
    session_saved: Instant,
    // `TABJAM_CLICKS`, with `--snapshot`: clicks to make at set times, for a look at what they do.
    clicks: Vec<(Duration, egui::Pos2)>,
    clicked: Option<egui::Pos2>,
}

impl App {
    fn new(egui: egui::Context, mut args: Vec<String>) -> App {
        // `--snapshot <png>` saves the window as drawn, three times 150 ms apart, 7 s in (`TABJAM_SNAPSHOT_MS` sets
        // when), then closes it: a look at the UI without a screen capture that could catch other windows.
        // `TABJAM_CLICKS="x,y@ms;…"` clicks there at those times first.
        let mut snapshot = None;
        if let Some(at) = args.iter().position(|a| a == "--snapshot")
            && at + 1 < args.len()
        {
            snapshot = Some((args[at + 1].clone(), Instant::now(), 0, Arc::default()));
            args.drain(at..at + 2);
        }
        let (player, player_error) = match Player::open() {
            Ok(p) => (Some(p), None),
            Err(e) => (None, Some(e)),
        };
        let clicks: Vec<(Duration, egui::Pos2)> = if snapshot.is_some() {
            std::env::var("TABJAM_CLICKS")
                .unwrap_or_default()
                .split(';')
                .filter_map(|c| {
                    let (at, ms) = c.split_once('@')?;
                    let (x, y) = at.split_once(',')?;
                    Some((Duration::from_millis(ms.trim().parse().ok()?), egui::pos2(x.trim().parse().ok()?, y.trim().parse().ok()?)))
                })
                .collect()
        } else {
            Vec::new()
        };
        let mut app = App {
            egui: egui.clone(),
            client: Arc::new(Client::default()),
            player,
            tabs: vec![],
            active: 0,
            cur: TabState::new(),
            next_key: 1,
            closed: vec![],
            last_switch: None,
            following: false,
            focus: false,
            pedal_open: false,
            pedal: None,
            pedal_sim: args.iter().any(|a| a == "--pedal-sim"),
            dock: None,
            help_open: false,
            prefs_open: false,
            click: ClickSettings::default(),
            sound_store: SoundStore::load(),
            sound_ui: sound::SoundUi::default(),
            count_in_on: true,
            output_fix_ms: 0,
            count_end: None,
            search: top_bar::SearchState::default(),
            transport: transport::TransportState::default(),
            strip: song_strip::StripState::default(),
            dock_state: dock::DockState::default(),
            load_rx: channel(),
            toasts: vec![],
            net_error: None,
            devices: vec![],
            device: 0,
            device_picked: false,
            devices_at: Instant::now(),
            input_channel: InputChannel::Mix,
            input: None,
            wait_on: false,
            wait_listens: false,
            strikes: vec![],
            chords: vec![],
            used_pick: 0,
            expected: vec![],
            heard_text: "—".into(),
            heard_midi: None,
            heard_chord: None,
            result: None,
            song_tracks: SongTracks::load(),
            history: History::load(),
            snapshot,
            play_when_ready: args.iter().any(|a| a == "--play"),
            last_system: None,
            scroll_to: None,
            scroll_anim: None,
            scroll_now: 0.0,
            session_saved: Instant::now(),
            clicks: Vec::new(),
            clicked: None,
            zoom: Zoom::load().unwrap_or(1.0).clamp(*ZOOM.start(), *ZOOM.end()),
        };
        if let Some(e) = player_error {
            app.set_status(format!("sem som: {e}"), true);
        }
        app.load_devices();

        // a song id or songsterr link on the command line opens it; anything else is a search, so `tabjam metallica`
        // opens with the results. Nothing asked for: every tab open when TabJam last closed comes back, each where it
        // stood, with the same one in front (§4.1). The view is the last one either way, or the highway with
        // `--following`.
        let id = args.iter().find_map(|a| songsterr::parse_song_id(a));
        let text: Vec<&str> = args.iter().filter(|a| !a.starts_with("--")).map(String::as_str).collect();
        let text = text.join(" ");
        let saved = TabsSession::load().or_else(|| {
            Session::load().map(|s| TabsSession {
                tabs: vec![SavedTab { song_id: s.song_id, track: Some(s.track), ..SavedTab::default() }],
                active: 0,
                following: s.following,
                ..TabsSession::default()
            })
        });
        app.following = saved.as_ref().is_some_and(|s| s.following) || args.iter().any(|a| a == "--following");
        if let Some(s) = &saved {
            app.click = s.click;
            app.count_in_on = s.count_in.unwrap_or(true);
            app.output_fix_ms = s.output_fix_ms;
        }
        if let Some(p) = &app.player {
            p.set_latency_fix(app.output_fix_ms as f64);
        }
        // the sound popover open from the start, for a look at it with `--snapshot`.
        app.sound_ui.open = args.iter().any(|a| a == "--sound");
        app.clicks = clicks;
        if args.iter().any(|a| a == "--pedal") {
            app.show_pedal(true);
        }
        if let Some(id) = id {
            app.open_song(id, None, None, false);
        } else if text.is_empty()
            && let Some(saved) = saved
            && !saved.tabs.is_empty()
        {
            app.restore_tabs(saved);
        } else if !text.is_empty() {
            app.search.text = text;
            app.search.open = true;
            app.run_search();
        }
        app
    }

    /// The old status line, now a toast (§5.3): errors stay until something replaces them.
    fn set_status(&mut self, text: impl Into<String>, error: bool) {
        let text = text.into();
        if text.is_empty() {
            return;
        }
        self.toast(if error { ToastKind::Error } else { ToastKind::Info }, text, "");
    }

    pub fn toast(&mut self, kind: ToastKind, title: impl Into<String>, detail: impl Into<String>) {
        self.toast_with(kind, title, detail, None);
    }

    pub fn toast_with(&mut self, kind: ToastKind, title: impl Into<String>, detail: impl Into<String>, action: Option<(String, ToastAction)>) {
        let title = title.into();
        // one toast at a time on screen; a new one replaces the last, and the same one again just restarts its clock.
        self.toasts.retain(|t| t.title != title);
        self.toasts.push(Toast { kind, title, detail: detail.into(), action, at: Instant::now() });
        if self.toasts.len() > 3 {
            self.toasts.remove(0);
        }
    }

    fn expire_toasts(&mut self) {
        self.toasts.retain(|t| t.kind == ToastKind::Error || t.at.elapsed() < TOAST_FOR);
    }

    // ------------------------------------------------------------------ tabs

    pub fn active_song_id(&self) -> Option<i64> {
        self.tabs.get(self.active).map(|t| t.song_id)
    }

    fn new_key(&mut self) -> u64 {
        self.next_key += 1;
        self.next_key
    }

    fn tab_index(&self, key: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.key == key)
    }

    /// Opens a song (§4.1): in a new tab that comes to the front, or, with `replace`, in the tab in front. A song
    /// already open in a tab just brings that tab to the front.
    pub fn open_song(&mut self, id: i64, from: Option<SearchSong>, track: Option<usize>, replace: bool) {
        if let Some(i) = self.tabs.iter().position(|t| t.song_id == id) {
            // a tab in the back takes the asked track before it comes to the front, so the pedal hears of one track
            // only, not the old one first.
            if let Some(t) = track
                && i != self.active
            {
                let st = &mut self.tabs[i].parked;
                if st.song.as_ref().is_some_and(|s| t < s.score.tracks.len()) && t != st.track {
                    st.track = t;
                    st.moments.clear();
                    st.sheet = None;
                }
            }
            self.activate(i);
            if let Some(t) = track
                && self.cur.song.is_some()
                && t != self.cur.track
            {
                self.set_track(t);
            }
            return;
        }
        let key = self.new_key();
        let (title, artist) = from.as_ref().map(|f| (f.title.clone(), f.artist.clone())).unwrap_or_default();
        let tab = SongTab { key, song_id: id, title, artist, parked: TabState::new() };
        if replace && !self.tabs.is_empty() {
            self.park_player();
            let i = self.active;
            self.tabs[i] = tab;
            self.cur = TabState::new();
            self.unload_player();
        } else {
            self.park_player();
            if !self.tabs.is_empty() {
                let i = self.active;
                std::mem::swap(&mut self.cur, &mut self.tabs[i].parked);
            }
            self.tabs.push(tab);
            self.active = self.tabs.len() - 1;
            self.cur = TabState::new();
            self.unload_player();
        }
        self.reset_view();
        self.load(key, id, from, track);
        self.after_switch();
    }

    fn restore_tabs(&mut self, saved: TabsSession) {
        for s in &saved.tabs {
            let key = self.new_key();
            let mut state = TabState::new();
            state.position = s.position;
            state.speed = s.speed.clamp(SPEED_MIN, SPEED_MAX);
            state.loop_ab = s.loop_ab;
            state.capo = s.capo;
            state.transpose = s.transpose;
            state.wanted_track = s.track;
            self.tabs.push(SongTab { key, song_id: s.song_id, title: s.title.clone(), artist: s.artist.clone(), parked: state });
        }
        self.active = saved.active.min(self.tabs.len() - 1);
        let i = self.active;
        std::mem::swap(&mut self.cur, &mut self.tabs[i].parked);
        for i in 0..self.tabs.len() {
            let (key, id) = (self.tabs[i].key, self.tabs[i].song_id);
            let track = if i == self.active { self.cur.wanted_track } else { self.tabs[i].parked.wanted_track };
            self.load(key, id, None, track);
        }
        self.after_switch();
    }

    /// Brings tab `i` to the front: the one playing pauses and keeps its place; the new one does not start by itself.
    pub fn activate(&mut self, i: usize) {
        if i >= self.tabs.len() || i == self.active {
            return;
        }
        let was = self.playing();
        self.park_player();
        self.last_switch = was.then(|| (self.tabs[self.active].title.clone(), self.cur.position));
        let a = self.active;
        std::mem::swap(&mut self.cur, &mut self.tabs[a].parked);
        self.active = i;
        std::mem::swap(&mut self.cur, &mut self.tabs[i].parked);
        self.reset_view();
        self.scroll_to = Some(self.cur.scroll);
        self.load_player();
        self.after_switch();
    }

    pub fn close_tab(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        if i == self.active {
            self.park_player();
            self.closed.push(self.saved_tab(i));
            self.tabs.remove(i);
            self.cur = TabState::new();
            self.unload_player();
            if self.tabs.is_empty() {
                self.active = 0;
                self.egui.send_viewport_cmd(ViewportCommand::Title("TabJam".into()));
            } else {
                // the one on the right, or on the left when it was the last (§4.1).
                self.active = i.min(self.tabs.len() - 1);
                let a = self.active;
                std::mem::swap(&mut self.cur, &mut self.tabs[a].parked);
                self.reset_view();
                self.scroll_to = Some(self.cur.scroll);
                self.load_player();
            }
            self.after_switch();
        } else {
            self.closed.push(self.saved_tab(i));
            self.tabs.remove(i);
            if i < self.active {
                self.active -= 1;
            }
        }
        self.save_session();
    }

    /// Ctrl+Shift+T: the last tab closed opens again where it stood.
    pub fn reopen_closed(&mut self) {
        let Some(s) = self.closed.pop() else { return };
        self.open_song(s.song_id, None, s.track, false);
        if self.active_song_id() == Some(s.song_id) && self.cur.song.is_none() {
            self.cur.position = s.position;
            self.cur.speed = s.speed.clamp(SPEED_MIN, SPEED_MAX);
            self.cur.loop_ab = s.loop_ab;
            self.cur.capo = s.capo;
            self.cur.transpose = s.transpose;
        }
    }

    /// Drag to reorder: moves tab `from` to `to`, keeping the one in front in front.
    pub fn move_tab(&mut self, from: usize, to: usize) {
        if from >= self.tabs.len() || to >= self.tabs.len() || from == to {
            return;
        }
        let key = self.tabs[self.active].key;
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = self.tab_index(key).unwrap_or(0);
        self.save_session();
    }

    fn saved_tab(&self, i: usize) -> SavedTab {
        let t = &self.tabs[i];
        let s = if i == self.active { &self.cur } else { &t.parked };
        // the player holds the place of the tab in front only once its song is in; before that the saved place stands.
        let live = i == self.active && s.song.is_some();
        let position = if live { self.player.as_ref().map(|p| p.position()).unwrap_or(s.position) } else { s.position };
        SavedTab {
            song_id: t.song_id,
            title: t.title.clone(),
            artist: t.artist.clone(),
            track: if s.song.is_some() { Some(s.track) } else { s.wanted_track },
            position,
            speed: s.speed,
            loop_ab: s.loop_ab,
            capo: s.capo,
            transpose: s.transpose,
        }
    }

    // the tab in front goes to the back: the player pauses and its place is kept.
    fn park_player(&mut self) {
        self.count_end = None;
        if let Some(p) = &self.player {
            if self.cur.song.is_some() {
                self.cur.position = p.position();
            }
            p.pause();
        }
        if self.wait_on {
            self.set_wait(false);
        }
        self.cur.scroll = self.scroll_now;
    }

    fn unload_player(&mut self) {
        if let Some(p) = &self.player {
            p.load(vec![], vec![], 0.0);
        }
        self.apply_sound();
    }

    // the tab in front reaches the player: its song, place, speed, key, loop and mutes.
    fn load_player(&mut self) {
        let Some(song) = &self.cur.song else {
            self.unload_player();
            return;
        };
        if let Some(p) = &self.player {
            p.load(self.played_events(), self.cur.setup.clone(), song.timeline.end_ms);
            p.seek(self.cur.position);
            p.set_speed(self.cur.speed as f64 / 100.0);
        }
        if self.cur.moments.is_empty() {
            self.prepare_track();
        }
        // listening is global; the tab's lanes may have been parked with the other state.
        self.cur.highway.listening = self.input.is_some();
        self.apply_waits();
        self.apply_loop();
        self.apply_sound();
    }

    /// The song's events with the key change applied (§4 "Tom"): every note moved by `transpose` half steps; the drum
    /// channel stays.
    pub fn played_events(&self) -> Vec<MidiEvent> {
        let k = self.cur.transpose;
        if k == 0 {
            return self.cur.events.clone();
        }
        self.cur.events.iter().map(|e| e.transposed(k)).collect()
    }

    fn reset_view(&mut self) {
        self.last_system = None;
        self.scroll_anim = None;
        self.scroll_to = Some(0.0);
    }

    // after the tab in front changed: the title, the pedal's tone, the session.
    fn after_switch(&mut self) {
        let title = match self.tabs.get(self.active) {
            Some(t) if !t.title.is_empty() => format!("{} — {} · TabJam", t.title, t.artist),
            _ => "TabJam".into(),
        };
        self.egui.send_viewport_cmd(ViewportCommand::Title(title));
        self.update_tone();
        self.save_session();
    }

    // ------------------------------------------------------------------ songs

    // `from` is the search row the song was picked from, whose instruments the history keeps; `track` is the one to
    // show instead of the one last picked for this song, or songsterr's most popular when none was.
    fn load(&mut self, key: u64, id: i64, from: Option<SearchSong>, track: Option<usize>) {
        let title = from.as_ref().map(|f| f.title.clone()).filter(|t| !t.is_empty());
        let state = if self.tabs.get(self.active).is_some_and(|t| t.key == key) {
            &mut self.cur
        } else {
            let Some(i) = self.tab_index(key) else { return };
            &mut self.tabs[i].parked
        };
        state.loading = Some(title.unwrap_or_default());
        state.load_error = None;
        state.wanted_track = track;
        state.sound = self.sound_store.get(id);
        let (client, tx, wake) = (self.client.clone(), self.load_rx.0.clone(), self.egui.clone());
        std::thread::spawn(move || {
            let result = client.load(id).map(|loaded| {
                let score = score::build(&loaded, Default::default());
                let timeline = Timeline::new(&score);
                let events = timeline::midi(&score, &timeline);
                Loaded { song: Song { meta: loaded.meta, score, timeline, parts: loaded.parts, built_capo: 0 }, events }
            });
            let _ = tx.send((key, result, from, track));
            wake.request_repaint();
        });
    }

    /// Asks the network again for the tab in front's song, after a failed download.
    pub fn retry_load(&mut self) {
        let Some(t) = self.tabs.get(self.active) else { return };
        let (key, id, track) = (t.key, t.song_id, self.cur.wanted_track);
        self.load(key, id, None, track);
    }

    /// Stops a download under way ("Cancelar" in the loading state): the tab closes.
    pub fn cancel_load(&mut self) {
        if self.cur.loading.is_some() && self.cur.song.is_none() {
            self.close_tab(self.active);
        }
    }

    fn arrived(&mut self, key: u64, result: Result<Loaded, String>, from: Option<SearchSong>, track: Option<usize>) {
        let Some(i) = self.tab_index(key) else { return };
        let front = i == self.active;
        let loaded = match result {
            Ok(l) => l,
            Err(e) => {
                let state = if front { &mut self.cur } else { &mut self.tabs[i].parked };
                state.loading = None;
                state.load_error = Some(e.clone());
                if front {
                    self.net_error = Some(e.clone());
                    self.toast_with(ToastKind::Error, "Não deu para abrir a música", e, Some(("Tentar de novo".into(), ToastAction::Retry)));
                }
                return;
            }
        };
        if front {
            self.net_error = None;
        }
        let Loaded { song, events } = loaded;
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
        let id = song.meta.song_id;
        let entry = from.unwrap_or(SearchSong { song_id: id, title: song.score.title.clone(), artist: song.score.artist.clone(), ..Default::default() });
        History::add(&mut self.history, entry);
        let count = song.score.tracks.len();
        let pick = track.or(self.song_tracks.get(id)).filter(|t| *t < count);
        let picked = pick.unwrap_or((song.meta.popular_track.max(0) as usize).min(count.saturating_sub(1)));
        self.tabs[i].title = song.score.title.clone();
        self.tabs[i].artist = song.score.artist.clone();
        let (stems, _, vocal) = sound::song_stems(&song);
        let state = if front { &mut self.cur } else { &mut self.tabs[i].parked };
        state.sound.prepare(&vocal, &stems, picked);
        self.sound_store.put(id, &state.sound);
        state.track = picked;
        state.song = Some(song);
        state.events = events;
        state.setup = setup;
        state.sheet = None;
        state.loading = None;
        state.moments.clear();
        if front {
            self.load_player();
            self.prepare_track();
            self.after_switch();
            if std::mem::take(&mut self.play_when_ready) {
                self.play();
            }
        }
    }

    /// Picks the track shown (§4 "Faixas").
    pub fn set_track(&mut self, track: usize) {
        if self.cur.song.as_ref().is_none_or(|s| track >= s.score.tracks.len()) || track == self.cur.track {
            return;
        }
        let old = self.cur.track;
        self.cur.track = track;
        if let Some(song) = &self.cur.song {
            let stems = sound::song_stems(song).0;
            self.cur.sound.track_changed(&stems, old, track);
        }
        self.reset_view();
        self.prepare_track();
        self.sound_changed();
        self.save_session();
        self.update_tone();
    }

    // the shown track's moments, lanes, waits and mutes.
    fn prepare_track(&mut self) {
        self.cur.sheet = None;
        let Some(song) = &self.cur.song else { return };
        let track = &song.score.tracks[self.cur.track];
        self.cur.moments.clear();
        for pb in song.timeline.beats(&song.score, self.cur.track) {
            let beat = &track.bars[pb.bar].voices[pb.voice].beats[pb.beat];
            let midi: Vec<i32> = if track.is_drums {
                vec![]
            } else {
                beat.notes.iter().filter(|n| !n.dead && !n.tie).map(|n| n.midi(track) + self.cur.transpose).collect()
            };
            match self.cur.moments.last_mut() {
                Some(m) if (m.ms - pb.start_ms).abs() < 0.5 => m.midi.extend(midi),
                _ => self.cur.moments.push(Moment { ms: pb.start_ms, midi }),
            }
        }
        for m in &mut self.cur.moments {
            m.midi.sort();
            m.midi.dedup();
        }
        let listening = self.input.is_some();
        self.cur.highway.load(&song.score, &song.timeline, self.cur.track);
        self.cur.highway.listening = listening;
        self.apply_waits();
        self.apply_mutes();
    }

    // the tracks taken out of the sound (vocal tracks among them at first: they come as sax or clarinet melodies) and
    // the ones the mixer silences. The listening play leaves the shown track to the player.
    fn apply_mutes(&self) {
        let (Some(song), Some(p)) = (&self.cur.song, &self.player) else { return };
        for (i, t) in song.score.tracks.iter().enumerate() {
            let mixer = self.dock_state.muted(song.meta.song_id, i, song.score.tracks.len());
            let removed = self.cur.sound.removed_tracks.contains(&i);
            p.set_muted(t.channel, removed || mixer || (self.wait_on && i == self.cur.track));
        }
    }

    fn apply_waits(&self) {
        let Some(p) = &self.player else { return };
        let waits = if self.wait_on { self.cur.moments.iter().filter(|m| !m.midi.is_empty()).map(|m| m.ms).collect() } else { vec![] };
        p.set_waits(waits);
    }

    fn save_session(&mut self) {
        self.session_saved = Instant::now();
        let tabs: Vec<SavedTab> = (0..self.tabs.len()).map(|i| self.saved_tab(i)).collect();
        TabsSession {
            tabs,
            active: self.active,
            following: self.following,
            metronome: self.cur.sound.click_over_music,
            count_in: Some(self.count_in_on),
            click: self.click,
            output_fix_ms: self.output_fix_ms,
        }
        .save();
        if let (Some(id), Some(song)) = (self.active_song_id(), &self.cur.song)
            && song.meta.song_id == id
        {
            Session { song_id: id, track: self.cur.track, following: self.following }.save();
            self.song_tracks.remember(id, self.cur.track);
        }
    }

    // the selected track as a tone request; drums and vocals get none.
    fn tone_request(&self) -> Option<ToneRequest> {
        let song = self.cur.song.as_ref()?;
        let meta = song.meta.tracks.get(self.cur.track)?;
        let track = song.score.tracks.get(self.cur.track)?;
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

    // "tuning automático" follows the tab in front (§4.1): the panel hears of every change of song or track.
    fn update_tone(&mut self) {
        let request = self.tone_request();
        // the song a switch paused, for the tone's toast: taken with the first request of the tab in front.
        let paused = if request.is_some() { self.last_switch.take() } else { None };
        if let Some(p) = &mut self.pedal {
            p.set_last_switch(paused);
            p.set_song(request);
        } else if request.is_some() && PedalPanel::auto_on_disk(self.pedal_sim) {
            // the panel is made with the first song, closed, so the suggested tone is ready when it opens.
            let p = self.pedal_panel();
            p.set_last_switch(paused);
            p.set_song(request);
        }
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

    pub fn position(&self) -> f64 {
        self.player.as_ref().map(|p| p.position()).unwrap_or(0.0)
    }

    pub fn counting_in(&self) -> bool {
        self.count_end.is_some()
    }

    /// Seconds left in the count-in, when one runs.
    pub fn count_in_left(&self) -> Option<f64> {
        self.count_end.map(|end| end.saturating_duration_since(Instant::now()).as_secs_f64())
    }

    // with "Contagem" on, 5 s are counted down before the song starts, time to get the hands on the strings.
    fn play(&mut self) {
        if self.cur.song.is_none() {
            return;
        }
        if self.count_in_on {
            self.count_end = Some(Instant::now() + Duration::from_secs(COUNT_IN_SECONDS));
        } else if let Some(p) = &self.player {
            p.play();
        }
    }

    // the play button and the space bar; a press during the count-in calls the count off.
    pub fn play_pause(&mut self) {
        if self.count_end.is_some() {
            self.count_end = None;
        } else if self.playing() {
            if let Some(p) = &self.player {
                p.pause();
            }
        } else {
            self.play();
        }
    }

    // the listening play ("Esperar", W): on, it listens to the chosen input and plays, and every played beat with notes
    // waits for one of them to be heard before it goes on; off, it pauses.
    fn set_wait(&mut self, on: bool) {
        self.wait_on = on;
        if let Some(p) = &self.player {
            p.pause();
        }
        self.count_end = None;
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
        self.count_end = None;
        // waiting for the note belongs to the highway; going back to the tab turns it off.
        if !following && self.wait_on {
            self.set_wait(false);
        }
        self.last_system = None;
        self.save_session();
    }

    pub fn set_speed(&mut self, percent: u32) {
        let percent = percent.clamp(SPEED_MIN, SPEED_MAX);
        self.cur.speed = percent;
        if let Some(p) = &self.player {
            p.set_speed(percent as f64 / 100.0);
        }
    }

    pub fn seek(&mut self, ms: f64) {
        if let Some(p) = &self.player {
            p.seek(ms);
        }
    }

    // ------------------------------------------------------------------ listening

    // the inputs as they are now: a device plugged in after the start shows up, the one picked stays picked.
    fn load_devices(&mut self) {
        self.devices_at = Instant::now();
        let devices = match sdl::recording_devices() {
            Ok(d) => d,
            Err(e) => {
                self.set_status(format!("sem áudio: {e}"), true);
                return;
            }
        };
        if devices == self.devices {
            return;
        }
        let current = self.devices.get(self.device).cloned();
        self.devices = devices;
        // the pedalboard shows up as a generic USB composite device; prefer it over webcams and headsets.
        let pedal = self.devices.iter().position(|d| d.1.to_lowercase().contains("usb composite"));
        let kept = current.as_ref().and_then(|c| self.devices.iter().position(|d| d == c));
        self.device = match (self.device_picked, kept, pedal) {
            (true, Some(k), _) => k,
            (_, _, Some(p)) => p,
            (_, Some(k), None) => k,
            _ => 0,
        };
        // an input open on a device that left, or that is not the one chosen any more, moves to the chosen one.
        if self.input.is_some() && self.devices.get(self.device) != current.as_ref() {
            self.stop_listening();
            self.start_listening();
        }
    }

    fn start_listening(&mut self) {
        let Some((id, _)) = self.devices.get(self.device).cloned() else { return };
        let wake = self.egui.clone();
        match Input::open(id, self.input_channel, move || wake.request_repaint()) {
            Ok(input) => {
                self.input = Some(input);
                self.cur.highway.listening = true;
                // a new input counts its starts from zero.
                self.used_pick = 0;
                self.strikes.clear();
                self.chords.clear();
            }
            Err(e) => self.set_status(format!("não abriu a entrada: {e}"), true),
        }
    }

    fn stop_listening(&mut self) {
        self.input = None;
        self.cur.highway.listening = false;
        self.heard_text = "—".into();
        self.heard_midi = None;
        self.heard_chord = None;
        self.result = None;
    }

    /// "Escuta" on or off (E).
    pub fn toggle_listening(&mut self) {
        if self.input.is_some() {
            self.stop_listening();
            if self.wait_on {
                self.set_wait(false);
            }
        } else {
            self.start_listening();
        }
    }

    // the low strings sometimes read an octave up, so the pitch class has to match within an octave.
    fn hits(expected: &[i32], midi: i32) -> bool {
        expected.iter().any(|e| (midi - e) % 12 == 0 && (midi - e).abs() <= 12)
    }

    fn moment_at(&self, ms: f64) -> Option<&Moment> {
        let i = self.cur.moments.partition_point(|m| m.ms <= ms + 0.5);
        self.cur.moments.get(i.checked_sub(1)?)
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
            self.heard_midi = Some(midi);
            self.heard_text = format!("{} {:+.0}¢", note_name(midi), (frame.midi() - midi as f64) * 100.0);
        }
        let now = Instant::now();
        for h in heard {
            match h {
                // a chord is judged by its chromagram, which comes after the note; its one pitch says little.
                Heard::Note(n) => {
                    if !chroma::is_chord(&self.expected) {
                        self.result = if self.expected.is_empty() { None } else { Some(Self::hits(&self.expected, n.midi)) };
                    }
                }
                Heard::Chord(pick, c) => {
                    if chroma::is_chord(&self.expected) {
                        self.result = Some(chroma::plays(&c, &self.expected));
                        self.heard_chord = Some((chroma::label(&c), now));
                    }
                    self.chords.push((pick, c, now));
                    self.cur.highway.heard_chord(&c, CHORD_LATE_MS);
                }
                // a start's first sure pitch lets the waited beat through, without waiting for the note to hold.
                Heard::Struck(pick, midi) => {
                    self.strikes.push((pick, midi, now));
                    self.cur.highway.heard(midi);
                }
            }
        }
        self.strikes.retain(|s| now.duration_since(s.2) <= EARLY_PICK);
        self.chords.retain(|s| now.duration_since(s.2) <= EARLY_PICK);
        let Some(waited) = self.player.as_ref().and_then(|p| p.waiting()) else { return };
        let expected = self.moment_at(waited).map(|m| m.midi.clone()).unwrap_or_default();
        let by_note = self.strikes.iter().rev().find(|s| s.0 > self.used_pick && Self::hits(&expected, s.1)).map(|s| s.0);
        let by_chord = || {
            let chord = chroma::is_chord(&expected);
            self.chords.iter().rev().find(|s| chord && s.0 > self.used_pick && chroma::plays(&s.1, &expected)).map(|s| s.0)
        };
        if let Some(pick) = by_note.or_else(by_chord) {
            self.used_pick = pick;
            if let Some(p) = &self.player {
                p.release();
            }
        }
    }

    fn poll_background(&mut self) {
        self.poll_search();
        while let Ok((key, result, from, track)) = self.load_rx.1.try_recv() {
            self.arrived(key, result, from, track);
        }
    }

    // ------------------------------------------------------------------ keys (§12)

    fn keys(&mut self, ctx: &egui::Context) {
        // the tab shortcuts work everywhere, the field included.
        let (ctrl_t, ctrl_w, ctrl_shift_t, tab_step, tab_n) = ctx.input_mut(|i| {
            let ctrl_shift_t = i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::T);
            let ctrl_t = i.consume_key(Modifiers::COMMAND, Key::T);
            let ctrl_w = i.consume_key(Modifiers::COMMAND, Key::W);
            let back = i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Tab);
            let fwd = i.consume_key(Modifiers::COMMAND, Key::Tab);
            let step = if back { -1 } else if fwd { 1 } else { 0 };
            let nums = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9];
            let n = nums.iter().position(|k| i.consume_key(Modifiers::COMMAND, *k));
            (ctrl_t, ctrl_w, ctrl_shift_t, step, n)
        });
        if ctrl_shift_t {
            self.reopen_closed();
        }
        if ctrl_t {
            self.focus = false;
            self.open_search();
        }
        if ctrl_w && !self.tabs.is_empty() {
            self.close_tab(self.active);
        }
        if tab_step != 0 && self.tabs.len() > 1 {
            let n = self.tabs.len() as i32;
            self.activate(((self.active as i32 + tab_step).rem_euclid(n)) as usize);
        }
        if let Some(n) = tab_n {
            // Ctrl+9 is the last tab, as browsers do.
            let i = if n == 8 { self.tabs.len().saturating_sub(1) } else { n };
            self.activate(i);
        }

        let escape = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        if escape {
            self.escape();
        }

        // one-letter keys do not fire while a text field has the keyboard.
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let pressed = |k: Key| ctx.input(|i| i.modifiers.is_none() && i.key_pressed(k));
        let shift_slash = ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Text(t) if t == "?")));
        let waited = self.player.as_ref().and_then(|p| p.waiting());
        let has_song = self.cur.song.is_some();
        if pressed(Key::Space) && has_song {
            if waited.is_some() {
                if let Some(p) = &self.player {
                    p.release();
                }
            } else {
                self.play_pause();
            }
        }
        if shift_slash {
            self.help_open = !self.help_open;
        } else if pressed(Key::Slash) {
            self.focus = false;
            self.open_search();
        }
        if pressed(Key::P) {
            self.show_pedal(!self.pedal_open);
        }
        if pressed(Key::B)
            && let Some(p) = &mut self.pedal
        {
            p.toggle_bypass();
        }
        if pressed(Key::F) {
            self.focus = !self.focus;
        }
        if pressed(Key::Num1) {
            self.set_mode(false);
        }
        if pressed(Key::Num2) {
            self.set_mode(true);
        }
        if !has_song {
            return;
        }
        if pressed(Key::ArrowLeft) {
            self.step_bar(-1);
        }
        if pressed(Key::ArrowRight) {
            self.step_bar(1);
        }
        if pressed(Key::ArrowUp) {
            self.set_speed(self.cur.speed + SPEED_STEP);
        }
        if pressed(Key::ArrowDown) {
            self.set_speed(self.cur.speed.saturating_sub(SPEED_STEP));
        }
        if pressed(Key::L) {
            self.toggle_loop();
        }
        if pressed(Key::W) && self.following {
            self.set_wait(!self.wait_on);
        }
        if pressed(Key::E) {
            self.toggle_listening();
        }
        if pressed(Key::M) {
            self.set_metronome(!self.cur.sound.click_over_music);
        }
        if pressed(Key::S) {
            self.toggle_sound();
        }
        if ctx.input(|i| i.modifiers.shift_only() && i.key_pressed(Key::S)) {
            self.next_source();
        }
        if pressed(Key::C) {
            self.count_in_on = !self.count_in_on;
            self.save_session();
        }
    }

    // Esc closes what is open, one thing per press: the count-in, the search list, the windows, the panel, focus mode.
    fn escape(&mut self) {
        if self.count_end.is_some() {
            self.count_end = None;
        } else if self.close_sound() {
        } else if self.transport.menu_open {
            self.transport.menu_open = false;
        } else if self.search.open {
            self.close_search();
        } else if self.help_open || self.prefs_open {
            self.help_open = false;
            self.prefs_open = false;
        } else if self.pedal_open {
            self.show_pedal(false);
        } else if self.dock.is_some() {
            self.dock = None;
        } else if self.focus {
            self.focus = false;
        }
    }
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let Some((_, start, ..)) = &self.snapshot else { return };
        let pressed = |pos, down| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: down, modifiers: Default::default() };
        if let Some(pos) = self.clicked.take() {
            raw.events.push(pressed(pos, false));
        } else if self.clicks.first().is_some_and(|c| start.elapsed() >= c.0) {
            let (_, pos) = self.clicks.remove(0);
            raw.events.push(egui::Event::PointerMoved(pos));
            raw.events.push(pressed(pos, true));
            self.clicked = Some(pos);
        }
        if !self.clicks.is_empty() || self.clicked.is_some() {
            ctx.request_repaint_after(Duration::from_millis(30));
        }
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // a pedal plugged in while the app runs: its input is looked for every couple of seconds.
        if self.devices_at.elapsed() > Duration::from_secs(2) {
            self.load_devices();
        }
        ctx.request_repaint_after(Duration::from_secs(2));
        self.poll_background();
        self.poll_sound(ctx);
        self.listen();
        self.expire_toasts();
        let playing = self.playing();
        if let Some(p) = &mut self.pedal {
            // waiting for a note stops the player between beats, but the song is still being played over.
            p.set_audio_playing(playing || self.wait_on || self.count_end.is_some());
            p.update();
            for t in p.take_toasts() {
                self.toasts.retain(|o| o.title != t.title);
                self.toasts.push(t);
            }
        }
        if self.count_end.is_some_and(|end| Instant::now() >= end) {
            self.count_end = None;
            if let Some(p) = &self.player {
                p.play();
            }
        }
        self.loop_tick();
        self.sync_capo();
        let position = self.position();
        let waited = self.player.as_ref().and_then(|p| p.waiting());
        self.expected = self.moment_at(waited.unwrap_or(position)).map(|m| m.midi.clone()).unwrap_or_default();

        self.keys(ctx);

        if playing || self.cur.highway.animating() || self.input.is_some() || self.scroll_anim.is_some() || self.count_end.is_some() {
            ctx.request_repaint_after(FRAME);
        }
        if !self.toasts.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        if self.search.typing_at.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        // the places in the songs are kept every few seconds, so a crash loses little.
        if self.session_saved.elapsed() >= Duration::from_secs(5) && !self.tabs.is_empty() {
            self.save_session();
        }
        self.snapshot(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let bar = |fill| egui::Frame::new().fill(fill).inner_margin(egui::Margin::symmetric(20, 0));

        // the order matters: each panel takes what the ones before it left (§2).
        if !self.focus {
            egui::Panel::top("top_bar")
                .exact_size(size::TOP_BAR_H)
                .resizable(false)
                .frame(egui::Frame::new().fill(color::BG_1).inner_margin(egui::Margin { left: 20, right: 16, top: 0, bottom: 0 }))
                .show(ui, |ui| self.top_bar(ui));
        }
        egui::Panel::bottom("transport")
            .exact_size(size::TRANSPORT_H)
            .resizable(false)
            .frame(bar(color::BG_1))
            .show(ui, |ui| self.transport(ui));
        if self.pedal_open {
            egui::Panel::right("pedal")
                .exact_size(size::PEDAL_PANEL_W)
                .resizable(false)
                .frame(egui::Frame::new().fill(color::BG_1))
                .show(ui, |ui| self.pedal_side(ui));
        }
        if self.dock.is_some() {
            egui::Panel::bottom("bottom_dock")
                .exact_size(size::BOTTOM_DOCK_H)
                .resizable(false)
                .frame(egui::Frame::new().fill(color::BG_1))
                .show(ui, |ui| self.bottom_dock(ui));
        }
        if self.tabs.len() >= 2 {
            egui::Panel::top("song_tabs")
                .exact_size(size::SONG_TABS_H)
                .resizable(false)
                .frame(egui::Frame::new().fill(color::BG_1).inner_margin(egui::Margin { left: 12, right: 12, top: 4, bottom: 0 }))
                .show(ui, |ui| self.song_tabs(ui));
        }
        if !self.focus {
            egui::Panel::top("song_strip")
                .exact_size(size::SONG_STRIP_H)
                .resizable(false)
                .frame(egui::Frame::new().fill(color::BG_0).inner_margin(egui::Margin::symmetric(20, 0)))
                .show(ui, |ui| self.song_strip(ui));
        }
        egui::CentralPanel::no_frame().frame(egui::Frame::new().fill(color::BG_0)).show(ui, |ui| self.content(ui));
        self.separators(&ctx);
        self.search_overlay(&ctx);
        self.windows(&ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if !self.tabs.is_empty() {
            self.save_session();
        }
    }
}

impl App {
    // the 1 px lines between the regions (§2): `LINE` under the top bar, over the transport and left of the pedal
    // panel, `LINE_FAINT` under the song strip.
    fn separators(&self, ctx: &egui::Context) {
        let screen = ctx.content_rect();
        let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, egui::Id::unique("separators")));
        let top = if self.focus { screen.top() } else { screen.top() + size::TOP_BAR_H };
        if !self.focus {
            p.hline(screen.x_range(), top - 0.5, egui::Stroke::new(1.0, color::LINE));
        }
        let bottom = screen.bottom() - size::TRANSPORT_H;
        p.hline(screen.x_range(), bottom + 0.5, egui::Stroke::new(1.0, color::LINE));
        let right = if self.pedal_open { screen.right() - size::PEDAL_PANEL_W } else { screen.right() };
        if self.pedal_open {
            p.vline(right + 0.5, top..=bottom, egui::Stroke::new(1.0, color::LINE));
        }
        if !self.focus {
            let tabs = if self.tabs.len() >= 2 { size::SONG_TABS_H } else { 0.0 };
            let y = top + tabs + size::SONG_STRIP_H;
            p.hline(screen.left()..=right, y - 0.5, egui::Stroke::new(1.0, color::LINE_FAINT));
        }
        let _ = Rect::NOTHING;
    }

    fn snapshot(&mut self, ctx: &egui::Context) {
        let Some((path, start, asked, saved)) = &mut self.snapshot else { return };
        if saved.load(std::sync::atomic::Ordering::SeqCst) >= 3 {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        let first = std::env::var("TABJAM_SNAPSHOT_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(7000u64);
        let due = Duration::from_millis(first + 150 * *asked as u64);
        if *asked < 3 && start.elapsed() >= due {
            *asked += 1;
            let n = *asked;
            let stem = path.strip_suffix(".png").unwrap_or(path).to_owned();
            let saved = saved.clone();
            let repaint = ctx.clone();
            ctx.request_screenshot(move |image| {
                let file = format!("{stem}-{n}.png");
                let bytes: Vec<u8> = image.pixels().iter().flat_map(|c| [c.r(), c.g(), c.b(), 255]).collect();
                if let Some(img) = image::RgbaImage::from_raw(image.resolution()[0] as u32, image.resolution()[1] as u32, bytes) {
                    let _ = img.save(&file);
                }
                saved.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                repaint.request_repaint();
            });
        }
        ctx.request_repaint_after(Duration::from_millis(50));
    }
}

#[allow(dead_code)]
fn time_text(ms: f64) -> String {
    format_time(ms)
}

//! The song's MIDI through rustysynth with the app's SoundFont, rendered in SDL's playback callback. The UI and the
//! callback share one state behind a lock: the UI changes it (play, seek, mute) and reads the position from it.
//!
//! The SoundFont is the system's General MIDI one when there is one (Fedora's fluid-soundfont-gm, 148 MB of
//! sampled instruments), loaded off the UI thread; the small Sonivox one built into the binary plays until then, or
//! for good when the system has none.
//!
//! The playback stream is open only while the song plays, waits for a note, or rings out after a pause: an open
//! stream is what the desktop shows as an app playing audio.
//!
//! The song can play slower than written: the position moves through the song at `speed` song samples per output
//! sample, so the notes start later but sound at their own pitch.
//!
//! The listening play lives here too: given the times of the beats that wait for a note, the player stops on the
//! sample a waited beat starts at, before its notes sound, until the UI lets it through.
//!
//! So do the A–B loop and the metronome, both on the sample: passing B jumps back to A with the notes let go, and the
//! metronome's click is a short tone mixed over the synth on every beat of the song's own time (its tempo map and time
//! signatures), so it slows down with the song and never touches a channel the song plays on.
//!
//! What sounds under the click is the tab's sound source (docs/ui-handoff-som.md §6): the synth (Tab MIDI), the
//! user's recording (Original, `super::recording`), or nothing (Só metrônomo). A change of source while the song plays
//! keeps its place: the music fades out over 25 ms, the source changes, and the new one fades in.
//!
//! The position the UI reads is the one at the listener's ear (`super::latency`), not the one rendered: on Bluetooth
//! headphones the two are a quarter of a second apart.

use std::fs::File;
use std::io::{BufReader, Cursor};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::thread;
use std::time::{Duration, Instant};

use rustysynth::{SoundFont, Synthesizer, SynthesizerSettings};

use super::align::Warp;
use super::latency::{self, Heard};
use super::recording::{HOP, Recording, Stretch};
use super::sdl::{RATE, Stream};
use crate::score::{QUARTER_TICKS, Score};
use crate::sound::{ClickSettings, ClickSubdivision, SoundSource, Stem};
use crate::timeline::{MidiEvent, MidiKind, Timeline};

static SOUNDFONT: &[u8] = include_bytes!("../../assets/sonivox.sf2");
// where the distributions put a General MIDI SoundFont; `TABJAM_SOUNDFONT` names another.
const SYSTEM_SOUNDFONTS: &[&str] = &[
    "/usr/share/soundfonts/default.sf2",
    "/usr/share/soundfonts/FluidR3_GM.sf2",
    "/usr/share/sounds/sf2/default-GM.sf2",
    "/usr/share/sounds/sf2/FluidR3_GM.sf2",
];
// how long the stream stays open after the song stops: time for the last notes to ring out.
const RING_OUT: Duration = Duration::from_secs(3);
// the metronome's click: a short sine that dies away; the bar's first beat higher and louder.
const CLICK_SAMPLES: usize = (RATE as usize) / 25;
const CLICK_DECAY: f32 = RATE as f32 * 0.008;
// how often the output's latency is asked again while the stream is open: the sink may change.
const LATENCY_EVERY: Duration = Duration::from_secs(5);
// half the crossfade between two sources, in samples: 25 ms out, 25 ms in.
const FADE_SAMPLES: f32 = RATE as f32 * 0.025;

/// One of the metronome's clicks: a bar's first beat (when accented), any other beat, or a subdivision between beats.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Click {
    Accent,
    Beat,
    Sub,
}

/// What the player plays under the click, and how loud (docs/ui-handoff-som.md §5).
#[derive(Clone, Debug, PartialEq)]
pub struct Sound {
    pub source: SoundSource,
    pub removed_stems: Vec<Stem>,
    pub music: f32,
    pub click: f32,
    pub clicking: bool,
    /// The recording's moment for each of the tab's (`super::align`), and a nudge on top: how much later it sounds.
    pub warp: Option<Arc<Warp>>,
    pub offset_ms: f64,
}

impl Default for Sound {
    fn default() -> Self {
        Sound { source: SoundSource::Midi, removed_stems: vec![], music: 1.0, click: 0.6, clicking: false, warp: None, offset_ms: 0.0 }
    }
}

#[derive(Clone, Copy)]
pub struct ChannelSetup {
    pub channel: u8,
    pub program: u8,
    pub volume: u8,
    pub pan: u8,
}

struct State {
    synth: Synthesizer,
    events: Arc<Vec<MidiEvent>>,
    setup: Vec<ChannelSetup>,
    next: usize,
    // the position in the song's own samples, which the output passes through at `speed` per sample.
    at: f64,
    speed: f64,
    playing: bool,
    end_ms: f64,
    muted: [bool; 16],
    // the times of the beats that wait for a note (listening play), sorted; the next one ahead of the position, and
    // the one let through, which plays on.
    waits: Vec<f64>,
    next_wait: usize,
    released: Option<usize>,
    waiting: Option<usize>,
    // the A–B loop in ms: passing B goes back to A.
    loop_ab: Option<(f64, f64)>,
    // the metronome's clicks in song ms with their kind; the next one ahead, and the click sounding (samples
    // into it, kind).
    clicks: Arc<Vec<(f64, Click)>>,
    next_click: usize,
    click: Option<(usize, Click)>,
    // the source, volumes and parts; the source playing while a change fades over (`sound.source` is the one asked
    // for), and the music's level in that fade, 0 to 1.
    sound: Sound,
    source: SoundSource,
    fade: f32,
    // the user's recording, the gain of each of its parts, and the stretch that slows it down.
    recording: Option<Arc<Recording>>,
    gains: Vec<f32>,
    stretch: Stretch,
    stretch_stale: bool,
    rec: Vec<[f32; 2]>,
    // a count-in is running: the stream stays open for its clicks.
    counting: bool,
    left: Vec<f32>,
    right: Vec<f32>,
    // when the song last stopped without waiting for a note; the stream closes a while after.
    quiet_since: Option<Instant>,
    // how late the output is heard, as PipeWire reports it and with the user's correction on top, in ms; and where
    // the song is at the ear.
    latency: Duration,
    latency_fix_ms: f64,
    heard: Heard,
}

impl State {
    fn quiet(&self) -> bool {
        !self.playing && self.waiting.is_none() && !self.counting
    }

    fn update_gains(&mut self) {
        self.gains = match &self.recording {
            Some(r) => r.gains(&self.sound.removed_stems, self.sound.music),
            None => vec![],
        };
    }

    // the recording's frame under song sample `at`: through the sync's map, then `offset_ms` later.
    fn rec_frame(&self, at: f64) -> f64 {
        rec_frame(self.sound.warp.as_deref(), self.sound.offset_ms, at)
    }

    // the recording's frames for the next `n` output samples, into `self.rec`: straight at full speed, stretched
    // slower. Silent unless the song plays the recording.
    fn render_recording(&mut self, n: usize) {
        self.rec.clear();
        self.rec.resize(n, [0.0; 2]);
        let Some(rec) = self.recording.clone() else { return };
        if !self.playing || self.source != SoundSource::Original {
            self.stretch_stale = true;
            return;
        }
        let start = self.rec_frame(self.at);
        if (self.speed - 1.0).abs() < 1e-6 && self.sound.warp.is_none() {
            let first = start.round() as i64;
            for (i, f) in self.rec.iter_mut().enumerate() {
                *f = rec.frame(first + i as i64, &self.gains);
            }
            self.stretch_stale = true;
            return;
        }
        // the stretch runs up to a hop ahead of the position; further off, it starts again where the song is.
        if self.stretch_stale || (self.stretch.position() - self.at).abs() > 3.0 * HOP as f64 {
            self.stretch.reset(self.at);
            self.stretch_stale = false;
        }
        let mut buf = std::mem::take(&mut self.rec);
        let (warp, offset) = (self.sound.warp.clone(), self.sound.offset_ms);
        self.stretch.render(&rec, &self.gains, self.speed, &|at| rec_frame(warp.as_deref(), offset, at), &mut buf);
        self.rec = buf;
    }

    fn ms(&self) -> f64 {
        self.at * 1000.0 / RATE as f64
    }

    // how late the output reaches the ear: the measured latency, moved by the user's correction, never below 0.
    fn heard_latency(&self) -> Duration {
        Duration::from_secs_f64((self.latency.as_secs_f64() + self.latency_fix_ms / 1000.0).max(0.0))
    }

    // the position at the listener's ear, in ms: behind the rendered one by the output's latency while it plays.
    fn heard_ms(&mut self) -> f64 {
        match self.heard.at(Instant::now()) {
            Some(sample) => sample * 1000.0 / RATE as f64,
            None => self.ms(),
        }
    }

    fn sample_of(ms: f64) -> f64 {
        ms.max(0.0) * RATE as f64 / 1000.0
    }

    // the output samples it takes to pass `song` samples of the song; rounded up, so the position reaches them.
    fn frames_for(&self, song: f64) -> usize {
        (song / self.speed).ceil() as usize
    }

    fn apply_setup(&mut self) {
        for c in &self.setup {
            let ch = c.channel as i32;
            self.synth.process_midi_message(ch, 0xB0, 0x79, 0);
            self.synth.process_midi_message(ch, 0xC0, c.program as i32, 0);
            self.synth.process_midi_message(ch, 0xB0, 0x07, c.volume as i32);
            self.synth.process_midi_message(ch, 0xB0, 0x0A, c.pan as i32);
            self.synth.process_midi_message(ch, 0xB0, 0x0B, 127);
            // bends are written in semitones up to an octave: the range is twelve.
            self.synth.process_midi_message(ch, 0xB0, 0x65, 0);
            self.synth.process_midi_message(ch, 0xB0, 0x64, 0);
            self.synth.process_midi_message(ch, 0xB0, 0x06, 12);
            self.synth.process_midi_message(ch, 0xB0, 0x26, 0);
            self.synth.process_midi_message(ch, 0xE0, 0, 64);
        }
    }

    fn dispatch(&mut self, e: MidiEvent) {
        let ch = e.channel as i32;
        match e.kind {
            MidiKind::NoteOn { key, velocity } => {
                if !self.muted[e.channel as usize & 15] && self.source == SoundSource::Midi {
                    self.synth.note_on(ch, key as i32, velocity as i32);
                }
            }
            MidiKind::NoteOff { key } => self.synth.note_off(ch, key as i32),
            MidiKind::Bend(semis) => {
                let value = (8192.0 + semis / 12.0 * 8192.0).clamp(0.0, 16383.0) as i32;
                self.synth.process_midi_message(ch, 0xE0, value & 0x7F, value >> 7);
            }
        }
    }

    // the song goes to `ms` at once, to the ear too: what was on its way is not shown.
    fn seek(&mut self, ms: f64) {
        self.place(ms);
        self.heard.hold(Instant::now(), self.at);
        self.synth.note_off_all(true);
        self.apply_setup();
    }

    // the position moves to `ms` with every list's next entry after it; what sounds is left to the caller.
    fn place(&mut self, ms: f64) {
        self.at = Self::sample_of(ms);
        self.next = self.events.partition_point(|e| e.ms < ms);
        self.next_wait = self.waits.partition_point(|w| *w < ms - 0.5);
        self.next_click = self.clicks.partition_point(|c| c.0 < ms - 0.5);
        self.waiting = None;
        self.stretch_stale = true;
    }

    // the loop goes back to A: the notes still sounding are let go (their release rings, nothing clicks) and the
    // bends straighten, so A starts as it does from a stop.
    fn jump(&mut self, ms: f64) {
        self.place(ms);
        self.released = None;
        self.synth.note_off_all(false);
        for c in &self.setup {
            self.synth.process_midi_message(c.channel as i32, 0xE0, 0, 64);
        }
    }

    fn fill(&mut self, out: &mut [f32]) {
        let frames = out.len() / 2;
        // these samples reach the ear one latency from now, one after the other.
        let heard_from = Instant::now() + self.heard_latency();
        let mut done = 0;
        while done < frames {
            let mut chunk = (frames - done).min(self.left.len());
            if self.playing {
                // the next event, or the next waited beat, splits the chunk where it falls.
                let now = self.at;
                if let Some(&w) = self.waits.get(self.next_wait) {
                    let ws = Self::sample_of(w);
                    if ws <= now {
                        if self.released == Some(self.next_wait) {
                            self.next_wait += 1;
                            continue;
                        }
                        self.waiting = Some(self.next_wait);
                        self.playing = false;
                        self.synth.note_off_all(false);
                        continue;
                    }
                    chunk = chunk.min(self.frames_for(ws - now));
                }
                // B ends the chunk too, so the jump back falls on its sample.
                if let Some((_, b)) = self.loop_ab {
                    let bs = Self::sample_of(b);
                    if bs > now {
                        chunk = chunk.min(self.frames_for(bs - now));
                    }
                }
                while let Some(&(ms, kind)) = self.clicks.get(self.next_click) {
                    let cs = Self::sample_of(ms);
                    if cs > now {
                        chunk = chunk.min(self.frames_for(cs - now));
                        break;
                    }
                    if self.sound.clicking {
                        self.click = Some((0, kind));
                    }
                    self.next_click += 1;
                }
                while let Some(&e) = self.events.get(self.next) {
                    let es = Self::sample_of(e.ms);
                    if es > now {
                        chunk = chunk.min(self.frames_for(es - now));
                        break;
                    }
                    self.dispatch(e);
                    self.next += 1;
                }
                if self.ms() >= self.end_ms + 1500.0 {
                    self.playing = false;
                }
            }
            let chunk = chunk.max(1);
            let when = heard_from + Duration::from_secs_f64(done as f64 / RATE as f64);
            let rate = if self.playing { self.speed * RATE as f64 } else { 0.0 };
            self.heard.mark(when, self.at, rate);
            let (l, r) = (&mut self.left[..chunk], &mut self.right[..chunk]);
            self.synth.render(l, r);
            self.render_recording(chunk);
            let synth_gain = if self.source == SoundSource::Midi { self.sound.music } else { 1.0 };
            let click_gain = self.sound.click / 0.6;
            let fading = self.source != self.sound.source;
            for i in 0..chunk {
                let click = self.click.map(|(n, kind)| click_sample(n, kind)).unwrap_or(0.0) * click_gain;
                self.click = self.click.and_then(|(n, kind)| (n + 1 < CLICK_SAMPLES).then_some((n + 1, kind)));
                self.fade = if fading { (self.fade - 1.0 / FADE_SAMPLES).max(0.0) } else { (self.fade + 1.0 / FADE_SAMPLES).min(1.0) };
                let rec = self.rec[i];
                out[2 * (done + i)] = (self.left[i] * synth_gain + rec[0]) * self.fade + click;
                out[2 * (done + i) + 1] = (self.right[i] * synth_gain + rec[1]) * self.fade + click;
            }
            // the music has faded out (or nothing plays): the new source takes over and fades in.
            if fading && (self.fade <= 0.0 || !self.playing) {
                if self.source == SoundSource::Midi {
                    self.synth.note_off_all(true);
                }
                self.source = self.sound.source;
                self.stretch_stale = true;
            }
            if self.playing {
                let before = self.at;
                self.at += chunk as f64 * self.speed;
                if let Some((a, b)) = self.loop_ab {
                    let bs = Self::sample_of(b);
                    if before < bs && self.at >= bs {
                        self.jump(a);
                    }
                }
            }
            done += chunk;
        }
    }
}

pub struct Player {
    state: Arc<Mutex<State>>,
    stream: Arc<Mutex<Option<Stream>>>,
}

impl Player {
    pub fn open() -> Result<Player, String> {
        let font = SoundFont::new(&mut Cursor::new(SOUNDFONT)).map_err(|e| format!("soundfont: {e:?}"))?;
        let synth = synthesizer(font)?;
        let state = Arc::new(Mutex::new(State {
            synth,
            events: Arc::new(vec![]),
            setup: vec![],
            next: 0,
            at: 0.0,
            speed: 1.0,
            playing: false,
            end_ms: 0.0,
            muted: [false; 16],
            waits: vec![],
            next_wait: 0,
            released: None,
            waiting: None,
            loop_ab: None,
            clicks: Arc::new(vec![]),
            next_click: 0,
            click: None,
            sound: Sound::default(),
            source: SoundSource::Midi,
            fade: 1.0,
            recording: None,
            gains: vec![],
            stretch: Stretch::default(),
            stretch_stale: true,
            rec: vec![],
            counting: false,
            left: vec![0.0; 512],
            right: vec![0.0; 512],
            quiet_since: None,
            latency: Duration::ZERO,
            latency_fix_ms: 0.0,
            heard: Heard::default(),
        }));
        let player = Player { state, stream: Arc::new(Mutex::new(None)) };
        // the stream opens here once, so a machine without SDL or a playback device says so at start.
        drop(player.open_stream()?);
        player.state.lock().unwrap().quiet_since = Some(Instant::now());
        player.watch();
        load_system_soundfont(Arc::downgrade(&player.state));
        Ok(player)
    }

    // opens the stream if it is closed. The guard keeps the watcher from closing it until the caller has set the
    // song going: the watcher takes this lock before the state's, as the callers do.
    fn open_stream(&self) -> Result<MutexGuard<'_, Option<Stream>>, String> {
        let mut stream = self.stream.lock().unwrap();
        if stream.is_none() {
            let shared = self.state.clone();
            let s = Stream::play(move |out| shared.lock().unwrap().fill(out)).map_err(|e| format!("SDL playback: {e}"))?;
            s.resume();
            *stream = Some(s);
        }
        Ok(stream)
    }

    // closes the stream once the song has been quiet for a while, and asks how late the output is heard while it is
    // open; it ends with the player.
    fn watch(&self) {
        let state = Arc::downgrade(&self.state);
        let stream = Arc::downgrade(&self.stream);
        thread::spawn(move || {
            let mut asked: Option<Instant> = None;
            loop {
                thread::sleep(Duration::from_millis(500));
                let (Some(state), Some(stream)) = (state.upgrade(), stream.upgrade()) else { return };
                // asked outside every lock: pw-dump takes some tens of ms.
                let open = stream.lock().unwrap().is_some();
                if open && asked.is_none_or(|t| t.elapsed() >= LATENCY_EVERY) {
                    asked = Some(Instant::now());
                    if let Some(l) = latency::output_latency() {
                        state.lock().unwrap().latency = l;
                    }
                }
                let mut stream = stream.lock().unwrap();
                let idle = {
                    let mut s = state.lock().unwrap();
                    if !s.quiet() {
                        s.quiet_since = None;
                        false
                    } else {
                        let since = *s.quiet_since.get_or_insert_with(Instant::now);
                        since.elapsed() >= RING_OUT
                    }
                };
                // dropped outside the state's lock: SDL waits for a running callback, which takes that lock.
                if idle {
                    drop(stream.take());
                }
            }
        });
    }

    // the song starts or goes on: the stream opens again if it was closed. A failure leaves the song silent and
    // standing still, since the stream's callback is what moves it.
    fn wake(&self) -> Option<MutexGuard<'_, Option<Stream>>> {
        self.open_stream().map_err(|e| eprintln!("tabjam: {e}")).ok()
    }

    pub fn load(&self, events: Vec<MidiEvent>, setup: Vec<ChannelSetup>, end_ms: f64) {
        let mut s = self.state.lock().unwrap();
        s.events = Arc::new(events);
        s.setup = setup;
        s.end_ms = end_ms;
        s.playing = false;
        s.waits.clear();
        s.released = None;
        s.loop_ab = None;
        s.clicks = Arc::new(vec![]);
        s.seek(0.0);
    }

    pub fn play(&self) {
        let _stream = self.wake();
        let mut s = self.state.lock().unwrap();
        if s.ms() >= s.end_ms {
            s.seek(0.0);
        }
        s.waiting = None;
        s.playing = true;
        let at = s.at;
        s.heard.hold(Instant::now(), at);
    }

    pub fn pause(&self) {
        let mut s = self.state.lock().unwrap();
        s.playing = false;
        s.synth.note_off_all(false);
    }

    pub fn playing(&self) -> bool {
        self.state.lock().unwrap().playing
    }

    /// How late the output is heard as PipeWire reports it, in ms (0 until it has answered).
    pub fn measured_latency_ms(&self) -> f64 {
        self.state.lock().unwrap().latency.as_secs_f64() * 1000.0
    }

    /// The user's correction to the measured latency, in ms: more shows the song later on screen.
    pub fn set_latency_fix(&self, ms: f64) {
        self.state.lock().unwrap().latency_fix_ms = ms;
    }

    /// Where the song is at the listener's ear, in ms.
    pub fn position(&self) -> f64 {
        self.state.lock().unwrap().heard_ms()
    }

    pub fn seek(&self, ms: f64) {
        let mut s = self.state.lock().unwrap();
        let end = s.end_ms;
        s.seek(ms.clamp(0.0, end));
        s.released = None;
    }

    pub fn set_muted(&self, channel: u8, muted: bool) {
        let mut s = self.state.lock().unwrap();
        s.muted[channel as usize & 15] = muted;
        if muted {
            s.synth.note_off_all_channel(channel as i32, false);
        }
    }

    // how fast the song plays, 1 as written; the pitch stays.
    pub fn set_speed(&self, speed: f64) {
        self.state.lock().unwrap().speed = speed.clamp(0.1, 2.0);
    }

    // the beats the listening play waits on; empty turns it off.
    pub fn set_waits(&self, waits: Vec<f64>) {
        let mut s = self.state.lock().unwrap();
        let now = s.ms();
        s.next_wait = waits.partition_point(|w| *w < now - 0.5);
        s.waits = waits;
        s.released = None;
        s.waiting = None;
    }

    // the A–B loop in ms, or none. A position past B plays on: the loop takes it back only when it crosses B.
    pub fn set_loop(&self, ab: Option<(f64, f64)>) {
        self.state.lock().unwrap().loop_ab = ab.filter(|(a, b)| b > a);
    }

    // the metronome's beats for the song loaded, from `metronome_clicks`.
    pub fn set_clicks(&self, clicks: Vec<(f64, Click)>) {
        let mut s = self.state.lock().unwrap();
        let now = s.ms();
        s.next_click = clicks.partition_point(|c| c.0 < now - 0.5);
        s.clicks = Arc::new(clicks);
    }

    /// The source, parts, volumes and click. A new source fades in where the song is; stopped, it takes over at once.
    pub fn set_sound(&self, sound: Sound) {
        let mut s = self.state.lock().unwrap();
        if s.sound == sound {
            return;
        }
        let offset_moved = s.sound.offset_ms != sound.offset_ms || s.sound.warp != sound.warp;
        s.sound = sound;
        if offset_moved {
            s.stretch_stale = true;
        }
        if !s.playing && s.source != s.sound.source {
            if s.source == SoundSource::Midi {
                s.synth.note_off_all(true);
            }
            s.source = s.sound.source;
        }
        s.update_gains();
    }

    /// The tab in front's recording, whole or in parts; `None` when it has none.
    pub fn set_recording(&self, recording: Option<Arc<Recording>>) {
        let mut s = self.state.lock().unwrap();
        let same = match (&s.recording, &recording) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same {
            s.recording = recording;
            s.stretch_stale = true;
            s.update_gains();
        }
    }

    /// A count-in runs: the stream opens and stays open for its clicks.
    pub fn set_counting(&self, on: bool) {
        let _stream = if on { self.wake() } else { None };
        self.state.lock().unwrap().counting = on;
    }

    /// One click now, outside the song's beats: the count-in's.
    pub fn click_now(&self, kind: Click) {
        let _stream = self.wake();
        let mut s = self.state.lock().unwrap();
        s.click = Some((0, kind));
    }

    // the waited beat's time while the player stands on it.
    pub fn waiting(&self) -> Option<f64> {
        let s = self.state.lock().unwrap();
        s.waiting.and_then(|w| s.waits.get(w).copied())
    }

    // lets the waited beat through and plays on.
    pub fn release(&self) {
        let _stream = self.wake();
        let mut s = self.state.lock().unwrap();
        if let Some(w) = s.waiting.take() {
            s.released = Some(w);
            s.playing = true;
        }
    }
}

// the recording's frame for song sample `at`: the sync's map, then `offset_ms` later.
fn rec_frame(warp: Option<&Warp>, offset_ms: f64, at: f64) -> f64 {
    let ms = at * 1000.0 / RATE as f64;
    let rec_ms = warp.map(|w| w.rec_ms(ms)).unwrap_or(ms) - offset_ms;
    rec_ms * RATE as f64 / 1000.0
}

// sample `n` of the metronome's click.
fn click_sample(n: usize, kind: Click) -> f32 {
    let (freq, gain) = match kind {
        Click::Accent => (1760.0, 0.5),
        Click::Beat => (1320.0, 0.32),
        Click::Sub => (1100.0, 0.18),
    };
    let t = n as f32 / RATE as f32;
    // a few samples of attack, so the tone does not start on a step.
    let attack = (n as f32 / 24.0).min(1.0);
    gain * attack * (-(n as f32) / CLICK_DECAY).exp() * (std::f32::consts::TAU * freq * t).sin()
}

/// The metronome's clicks in song ms, in the order they play: each bar's first beat accented when `click` says so. A
/// beat is the time signature's note (a quarter in 3/4, an eighth in 7/8), except in compound time (6/8, 9/8, 12/16),
/// where it is three of them, as it is counted. With the eighth subdivision, the eighths between the beats click
/// softer (none when the beat is an eighth already).
pub fn metronome_clicks(score: &Score, timeline: &Timeline, click: ClickSettings) -> Vec<(f64, Click)> {
    let eighth = QUARTER_TICKS / 2.0;
    let mut out = Vec::new();
    for bar in &timeline.bars {
        let m = &score.master_bars[bar.master];
        let (num, den) = (m.num.max(1), m.den.max(1));
        let note = QUARTER_TICKS * 4.0 / den as f64;
        let (beats, beat) = if den >= 8 && num > 3 && num % 3 == 0 { (num / 3, note * 3.0) } else { (num, note) };
        let subs = if click.subdivision == ClickSubdivision::Eighth { (beat / eighth).round().max(1.0) as u32 } else { 1 };
        for k in 0..beats {
            for j in 0..subs {
                let tick = bar.start_tick + beat * k as f64 + eighth * j as f64;
                if tick >= bar.end_tick - 0.5 {
                    break;
                }
                let kind = match (k, j) {
                    (0, 0) if click.accent_downbeat => Click::Accent,
                    (_, 0) => Click::Beat,
                    _ => Click::Sub,
                };
                out.push((timeline.tick_to_ms(tick), kind));
            }
        }
    }
    out
}

fn synthesizer(font: SoundFont) -> Result<Synthesizer, String> {
    let settings = SynthesizerSettings::new(RATE);
    Synthesizer::new(&Arc::new(font), &settings).map_err(|e| format!("synth: {e:?}"))
}

// swaps the built-in SoundFont for the system's General MIDI one once it is read, keeping the song's channel setup.
fn load_system_soundfont(state: Weak<Mutex<State>>) {
    let path = std::env::var("TABJAM_SOUNDFONT")
        .ok()
        .into_iter()
        .chain(SYSTEM_SOUNDFONTS.iter().map(|p| p.to_string()))
        .find(|p| std::path::Path::new(p).is_file());
    let Some(path) = path else { return };
    thread::spawn(move || {
        let synth = File::open(&path)
            .map_err(|e| e.to_string())
            .and_then(|f| SoundFont::new(&mut BufReader::new(f)).map_err(|e| format!("{e:?}")))
            .and_then(synthesizer);
        let synth = match synth {
            Ok(synth) => synth,
            Err(e) => {
                eprintln!("tabjam: soundfont {path}: {e}");
                return;
            }
        };
        let Some(state) = state.upgrade() else { return };
        let mut s = state.lock().unwrap();
        s.synth = synth;
        s.apply_setup();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(events: Vec<MidiEvent>, speed: f64) -> State {
        let font = SoundFont::new(&mut Cursor::new(SOUNDFONT)).unwrap();
        State {
            synth: synthesizer(font).unwrap(),
            events: Arc::new(events),
            setup: vec![],
            next: 0,
            at: 0.0,
            speed,
            playing: true,
            end_ms: 10_000.0,
            muted: [false; 16],
            waits: vec![],
            next_wait: 0,
            released: None,
            waiting: None,
            loop_ab: None,
            clicks: Arc::new(vec![]),
            next_click: 0,
            click: None,
            sound: Sound::default(),
            source: SoundSource::Midi,
            fade: 1.0,
            recording: None,
            gains: vec![],
            stretch: Stretch::default(),
            stretch_stale: true,
            rec: vec![],
            counting: false,
            left: vec![0.0; 512],
            right: vec![0.0; 512],
            quiet_since: None,
            latency: Duration::ZERO,
            latency_fix_ms: 0.0,
            heard: Heard::default(),
        }
    }

    // a second of output at half speed is half a second of the song, and a note at 300 ms waits 600 ms to start.
    #[test]
    fn half_speed_takes_twice_as_long() {
        let note = MidiEvent { ms: 300.0, channel: 0, kind: MidiKind::NoteOn { key: 60, velocity: 100 } };
        let mut s = state(vec![note], 0.5);
        let frames_before = (RATE as f64 * 0.599) as usize;
        s.fill(&mut vec![0.0; frames_before * 2]);
        assert_eq!(s.next, 0);
        s.fill(&mut vec![0.0; (RATE as usize - frames_before) * 2]);
        assert_eq!(s.next, 1);
        assert!((s.ms() - 500.0).abs() < 0.1, "{}", s.ms());
    }

    // a waited beat stops the slowed song on the beat itself, not before or after it.
    #[test]
    fn slowed_song_stops_on_the_waited_beat() {
        let mut s = state(vec![], 0.7);
        s.waits = vec![250.0];
        s.fill(&mut vec![0.0; RATE as usize * 2]);
        assert_eq!(s.waiting, Some(0));
        assert!((s.ms() - 250.0).abs() < 0.1, "{}", s.ms());
    }

    // the loop goes back to A on the sample B falls on, and plays A's notes again.
    #[test]
    fn loop_wraps_at_b() {
        let on = |ms| MidiEvent { ms, channel: 0, kind: MidiKind::NoteOn { key: 60, velocity: 100 } };
        let mut s = state(vec![on(50.0), on(200.0)], 1.0);
        s.loop_ab = Some((100.0, 300.0));
        // 300 ms to B, then 150 more from A.
        s.fill(&mut vec![0.0; (RATE as f64 * 0.45) as usize * 2]);
        assert!((s.ms() - 250.0).abs() < 0.1, "{}", s.ms());
        assert_eq!(s.next, 2);
        // a position already past B plays on.
        s.seek(400.0);
        s.fill(&mut vec![0.0; RATE as usize / 10 * 2]);
        assert!((s.ms() - 500.0).abs() < 0.1, "{}", s.ms());
    }

    // the metronome clicks on its beats, and only when on.
    #[test]
    fn metronome_clicks_on_the_beats() {
        let mut s = state(vec![], 1.0);
        s.clicks = Arc::new(vec![(0.0, Click::Accent), (500.0, Click::Beat), (1000.0, Click::Beat)]);
        s.fill(&mut vec![0.0; (RATE as f64 * 0.6) as usize * 2]);
        assert_eq!(s.next_click, 2);
        assert!(s.click.is_none());
        let mut s = state(vec![], 1.0);
        s.clicks = Arc::new(vec![(0.0, Click::Accent), (500.0, Click::Beat)]);
        s.sound.clicking = true;
        let mut out = vec![0.0; 2000];
        s.fill(&mut out);
        assert!(out.iter().any(|x| x.abs() > 0.05));
    }

    fn bar(num: u32, den: u32, tempo: Option<f64>) -> crate::score::MasterBar {
        crate::score::MasterBar { num, den, tempo, ..Default::default() }
    }

    // 4/4 and 3/4 at 120 click every 500 ms; 6/8 at 60 clicks two dotted quarters of 1500 ms.
    #[test]
    fn beats_follow_signatures_and_tempo() {
        let bars = vec![bar(4, 4, Some(120.0)), bar(3, 4, None), bar(6, 8, Some(60.0))];
        let score = Score { title: String::new(), artist: String::new(), master_bars: bars, tracks: vec![] };
        let timeline = Timeline::new(&score);
        let clicks = metronome_clicks(&score, &timeline, ClickSettings::default());
        let ms: Vec<f64> = clicks.iter().map(|c| c.0).collect();
        assert_eq!(ms, vec![0.0, 500.0, 1000.0, 1500.0, 2000.0, 2500.0, 3000.0, 3500.0, 5000.0]);
        let accents: Vec<usize> = clicks.iter().enumerate().filter(|c| c.1.1 == Click::Accent).map(|c| c.0).collect();
        assert_eq!(accents, vec![0, 4, 7]);
        // eighths: two per quarter, three per dotted quarter; no accent when it is off.
        let click = ClickSettings { accent_downbeat: false, subdivision: ClickSubdivision::Eighth };
        let clicks = metronome_clicks(&score, &timeline, click);
        assert_eq!(clicks.len(), 4 * 2 + 3 * 2 + 2 * 3);
        assert_eq!(clicks[1], (250.0, Click::Sub));
        assert!(clicks.iter().all(|c| c.1 != Click::Accent));
    }

    // the click alone plays no note; a change of source while stopped takes over at once.
    #[test]
    fn click_only_plays_no_notes() {
        let note = MidiEvent { ms: 0.0, channel: 0, kind: MidiKind::NoteOn { key: 60, velocity: 100 } };
        let mut s = state(vec![note], 1.0);
        s.sound.source = SoundSource::ClickOnly;
        s.source = SoundSource::ClickOnly;
        let mut out = vec![0.0; 4000];
        s.fill(&mut out);
        assert_eq!(s.next, 1);
        assert!(out.iter().all(|x| x.abs() < 1e-4));
    }

    // a source change while playing fades the music out, then the new source takes over.
    #[test]
    fn source_change_fades() {
        let mut s = state(vec![], 1.0);
        s.sound.source = SoundSource::ClickOnly;
        s.fill(&mut vec![0.0; 2 * 512]);
        assert_eq!(s.source, SoundSource::Midi);
        s.fill(&mut vec![0.0; 2 * 2048]);
        assert_eq!(s.source, SoundSource::ClickOnly);
    }

    // the recording plays from where the song is, `offset_ms` later.
    #[test]
    fn recording_follows_the_position() {
        let frames = RATE as usize;
        let pcm: Vec<i16> = (0..frames).flat_map(|n| [n as i16, n as i16]).collect();
        let mut s = state(vec![], 1.0);
        s.recording = Some(Arc::new(Recording { frames, parts: vec![(None, pcm)] }));
        s.sound.source = SoundSource::Original;
        s.source = SoundSource::Original;
        s.sound.music = 1.0;
        s.sound.offset_ms = 10.0;
        s.update_gains();
        s.place(100.0);
        let mut out = vec![0.0; 2];
        s.fill(&mut out);
        // 100 ms into the song is 90 ms into the recording: frame 3969.
        assert!((out[0] * 32768.0 - 3969.0).abs() < 1.0, "{}", out[0] * 32768.0);
    }

    // with a sync map, the recording plays where the map puts the song: 2 s into the song, 1 s later, is frame 132300.
    #[test]
    fn recording_follows_the_sync_map() {
        let frames = RATE as usize * 5;
        let pcm: Vec<i16> = (0..frames).flat_map(|n| [(n / 10) as i16, (n / 10) as i16]).collect();
        let mut s = state(vec![], 1.0);
        s.recording = Some(Arc::new(Recording { frames, parts: vec![(None, pcm)] }));
        s.sound.source = SoundSource::Original;
        s.source = SoundSource::Original;
        s.sound.music = 1.0;
        s.sound.warp = Some(Arc::new(Warp::new(vec![(0.0, 1000.0), (4000.0, 5000.0)])));
        s.update_gains();
        s.place(2000.0);
        let mut out = vec![0.0; 2 * 4096];
        s.fill(&mut out);
        let mid = out[2 * 2048] * 32768.0;
        assert!((mid - (132300.0 + 2048.0) / 10.0).abs() < 400.0, "{mid}");
    }
}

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

use std::fs::File;
use std::io::{BufReader, Cursor};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::thread;
use std::time::{Duration, Instant};

use rustysynth::{SoundFont, Synthesizer, SynthesizerSettings};

use super::sdl::{RATE, Stream};
use crate::timeline::{MidiEvent, MidiKind};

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
    left: Vec<f32>,
    right: Vec<f32>,
    // when the song last stopped without waiting for a note; the stream closes a while after.
    quiet_since: Option<Instant>,
}

impl State {
    fn quiet(&self) -> bool {
        !self.playing && self.waiting.is_none()
    }

    fn ms(&self) -> f64 {
        self.at * 1000.0 / RATE as f64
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
                if !self.muted[e.channel as usize & 15] {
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

    fn seek(&mut self, ms: f64) {
        self.at = Self::sample_of(ms);
        self.next = self.events.partition_point(|e| e.ms < ms);
        self.next_wait = self.waits.partition_point(|w| *w < ms - 0.5);
        self.waiting = None;
        self.synth.note_off_all(true);
        self.apply_setup();
    }

    fn fill(&mut self, out: &mut [f32]) {
        let frames = out.len() / 2;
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
            let (l, r) = (&mut self.left[..chunk], &mut self.right[..chunk]);
            self.synth.render(l, r);
            for i in 0..chunk {
                out[2 * (done + i)] = self.left[i];
                out[2 * (done + i) + 1] = self.right[i];
            }
            if self.playing {
                self.at += chunk as f64 * self.speed;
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
            left: vec![0.0; 512],
            right: vec![0.0; 512],
            quiet_since: None,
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

    // closes the stream once the song has been quiet for a while; it ends with the player.
    fn watch(&self) {
        let state = Arc::downgrade(&self.state);
        let stream = Arc::downgrade(&self.stream);
        thread::spawn(move || {
            loop {
                thread::sleep(Duration::from_millis(500));
                let (Some(state), Some(stream)) = (state.upgrade(), stream.upgrade()) else { return };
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
    }

    pub fn pause(&self) {
        let mut s = self.state.lock().unwrap();
        s.playing = false;
        s.synth.note_off_all(false);
    }

    pub fn playing(&self) -> bool {
        self.state.lock().unwrap().playing
    }

    pub fn position(&self) -> f64 {
        self.state.lock().unwrap().ms()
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
            left: vec![0.0; 512],
            right: vec![0.0; 512],
            quiet_since: None,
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
}

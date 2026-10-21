//! The song's MIDI through rustysynth with the app's SoundFont, rendered in SDL's playback callback. The UI and the
//! callback share one state behind a lock: the UI changes it (play, seek, mute) and reads the position from it.
//!
//! The listening play lives here too: given the times of the beats that wait for a note, the player stops on the
//! sample a waited beat starts at, before its notes sound, until the UI lets it through.

use std::io::Cursor;
use std::sync::{Arc, Mutex};

use rustysynth::{SoundFont, Synthesizer, SynthesizerSettings};

use super::sdl::{RATE, Stream};
use crate::timeline::{MidiEvent, MidiKind};

static SOUNDFONT: &[u8] = include_bytes!("../../../src/TabJam/Assets/sonivox.sf2");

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
    // the position in samples.
    at: u64,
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
}

impl State {
    fn ms(&self) -> f64 {
        self.at as f64 * 1000.0 / RATE as f64
    }

    fn sample_of(ms: f64) -> u64 {
        (ms.max(0.0) * RATE as f64 / 1000.0) as u64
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
                    chunk = chunk.min((ws - now) as usize);
                }
                while let Some(&e) = self.events.get(self.next) {
                    let es = Self::sample_of(e.ms);
                    if es > now {
                        chunk = chunk.min((es - now) as usize);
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
                self.at += chunk as u64;
            }
            done += chunk;
        }
    }
}

pub struct Player {
    state: Arc<Mutex<State>>,
    _stream: Stream,
}

impl Player {
    pub fn open() -> Result<Player, String> {
        let font = SoundFont::new(&mut Cursor::new(SOUNDFONT)).map_err(|e| format!("soundfont: {e:?}"))?;
        let settings = SynthesizerSettings::new(RATE);
        let synth = Synthesizer::new(&Arc::new(font), &settings).map_err(|e| format!("synth: {e:?}"))?;
        let state = Arc::new(Mutex::new(State {
            synth,
            events: Arc::new(vec![]),
            setup: vec![],
            next: 0,
            at: 0,
            playing: false,
            end_ms: 0.0,
            muted: [false; 16],
            waits: vec![],
            next_wait: 0,
            released: None,
            waiting: None,
            left: vec![0.0; 512],
            right: vec![0.0; 512],
        }));
        let shared = state.clone();
        let stream = Stream::play(move |out| shared.lock().unwrap().fill(out)).map_err(|e| format!("SDL playback: {e}"))?;
        stream.resume();
        Ok(Player { state, _stream: stream })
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
        let mut s = self.state.lock().unwrap();
        if let Some(w) = s.waiting.take() {
            s.released = Some(w);
            s.playing = true;
        }
    }
}

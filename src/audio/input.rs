//! Listening on one recording device: the pitch tracker runs on its own thread, off the audio callback, and what it
//! hears comes back as events.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use super::chroma::{self, Chroma};
use super::pitch::{self, DetectedNote, NoteTracker, PitchFrame};
use super::sdl::{RATE, Stream};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum InputChannel {
    #[default]
    Mix,
    Left,
    Right,
}

impl InputChannel {
    pub const ALL: [InputChannel; 3] = [Self::Mix, Self::Left, Self::Right];

    pub fn label(self) -> &'static str {
        match self {
            Self::Mix => "Mistura L+R",
            Self::Left => "Esquerdo",
            Self::Right => "Direito",
        }
    }
}

pub enum Heard {
    Note(DetectedNote),
    // the pitch of a note just started, raised for each of its first frames once sure, as (start number, MIDI note):
    // sooner than Note, which waits for the pitch to hold.
    Struck(i32, i32),
    // the chromagram of a start, as (start number, chromagram), raised once, chroma::AFTER_PICK hops after it: a
    // chord is judged by it, as YIN reads no single pitch in one.
    Chord(i32, Chroma),
}

pub struct Input {
    _stream: Stream,
    channel: Arc<AtomicU8>,
    // the last frame, for the level and the note on screen; the UI reads it when it draws.
    pub last: Arc<Mutex<PitchFrame>>,
    pub heard: Receiver<Heard>,
}

impl Input {
    // `wake` is called with every event, from the analysis thread.
    pub fn open(device: u32, channel: InputChannel, wake: impl Fn() + Send + 'static) -> Result<Input, String> {
        let selected = Arc::new(AtomicU8::new(channel as u8));
        let (chunks_tx, chunks_rx) = sync_channel::<Vec<f32>>(256);
        let (heard_tx, heard) = sync_channel::<Heard>(1024);
        let last = Arc::new(Mutex::new(PitchFrame::default()));

        let sel = selected.clone();
        let stream = Stream::record(device, move |samples| {
            let channel = sel.load(Ordering::Relaxed);
            let mono: Vec<f32> = samples
                .chunks_exact(2)
                .map(|lr| match channel {
                    1 => lr[0],
                    2 => lr[1],
                    _ => (lr[0] + lr[1]) * 0.5,
                })
                .collect();
            // a stalled analysis thread drops audio rather than blocking the device.
            let _ = chunks_tx.try_send(mono);
        })
        .map_err(|e| format!("SDL recording: {e}"))?;

        let frames = last.clone();
        std::thread::Builder::new()
            .name("pitch".into())
            .spawn(move || analyze(chunks_rx, heard_tx, frames, wake))
            .map_err(|e| e.to_string())?;
        Ok(Input { _stream: stream, channel: selected, last, heard })
    }

    pub fn set_channel(&self, channel: InputChannel) {
        self.channel.store(channel as u8, Ordering::Relaxed);
    }

    pub fn try_recv(&self) -> Option<Heard> {
        match self.heard.try_recv() {
            Ok(h) => Some(h),
            Err(TryRecvError::Empty | TryRecvError::Disconnected) => None,
        }
    }
}

// ends when the stream is dropped and its sender with it.
fn analyze(chunks: Receiver<Vec<f32>>, heard: SyncSender<Heard>, last: Arc<Mutex<PitchFrame>>, wake: impl Fn()) {
    let clock = Instant::now();
    let mut frame = vec![0f32; pitch::FRAME];
    let mut diff = vec![0f32; pitch::TAU_MAX];
    let mut filled = 0;
    let mut tracker = NoteTracker::default();
    // YIN reads the low-passed frame; the chromagram wants the harmonics, so it reads the raw one.
    let mut low_pass = pitch::LowPass::new(RATE as f64);
    let mut raw = vec![0f32; pitch::FRAME];
    // the newest chroma::LEN raw samples, longer than the frame, for the chromagram.
    let mut long = vec![0f32; chroma::LEN];
    let mut fresh = pitch::FRAME;
    let mut since_chord = i32::MAX;
    let mut before_pick = 0.0;
    for chunk in chunks {
        let mut offset = 0;
        while offset < chunk.len() {
            let take = (pitch::FRAME - filled).min(chunk.len() - offset);
            frame[filled..filled + take].copy_from_slice(&low_pass.run(&chunk[offset..offset + take]));
            raw[filled..filled + take].copy_from_slice(&chunk[offset..offset + take]);
            filled += take;
            offset += take;
            if filled < pitch::FRAME {
                continue;
            }
            let result = pitch::detect(&frame, &raw, RATE as f64, &mut diff);
            *last.lock().unwrap() = result;
            long.copy_within(fresh.., 0);
            long[chroma::LEN - fresh..].copy_from_slice(&raw[pitch::FRAME - fresh..]);
            fresh = pitch::HOP;
            let note = tracker.push(result, clock.elapsed());
            let mut any = false;
            since_chord = since_chord.saturating_add(1);
            // the level of the frame a pick lands at the end of is the level before it; strings beating against
            // each other lift a hop's level as a pick does, but not the frame's, a strum does.
            if tracker.since_pick() == Some(0) {
                before_pick = result.rms;
            }
            // the strings of a strum lift the level one after another, which the tracker may take for more than
            // one start; a strum raises one chromagram.
            if tracker.since_pick() == Some(chroma::AFTER_PICK)
                && result.rms > pitch::SILENCE_RMS
                && result.rms >= before_pick * chroma::STRUM_RISE
                && since_chord >= chroma::STRUM_GAP
            {
                since_chord = 0;
                any |= heard.try_send(Heard::Chord(tracker.starts, chroma::chroma(&long, RATE as f64))).is_ok();
            }
            if let Some(struck) = tracker.struck() {
                any |= heard.try_send(Heard::Struck(tracker.starts, struck)).is_ok();
            }
            if let Some(n) = note {
                any |= heard.try_send(Heard::Note(n)).is_ok();
            }
            if any {
                wake();
            }
            // slide the window by one hop.
            frame.copy_within(pitch::HOP.., 0);
            raw.copy_within(pitch::HOP.., 0);
            filled = pitch::FRAME - pitch::HOP;
        }
    }
}

/// The level of one recording device in blocks of 4096 frames (93 ms at 44.1 kHz), with no pitch work: the pedal
/// panel weighs with it how loud a preset plays on what the pedalboard sends over USB.
pub struct LevelMeter {
    _stream: Stream,
    pub blocks: Receiver<f64>,
}

impl LevelMeter {
    const BLOCK_FRAMES: usize = 4096;

    pub fn open(device: u32, wake: impl Fn() + Send + 'static) -> Result<LevelMeter, String> {
        let (tx, blocks) = sync_channel(256);
        let (mut sum, mut frames) = (0f64, 0usize);
        let stream = Stream::record(device, move |samples| {
            for lr in samples.chunks_exact(2) {
                sum += (lr[0] * lr[0] + lr[1] * lr[1]) as f64;
                frames += 1;
                if frames < Self::BLOCK_FRAMES {
                    continue;
                }
                // the RMS of both channels over one block.
                let _ = tx.try_send((sum / (2 * Self::BLOCK_FRAMES) as f64).sqrt());
                wake();
                sum = 0.0;
                frames = 0;
            }
        })
        .map_err(|e| format!("SDL recording: {e}"))?;
        Ok(LevelMeter { _stream: stream, blocks })
    }

    // the pedalboard shows up as a generic USB composite device, as the listening input picks it; None when it is
    // not there.
    pub fn open_pedal(wake: impl Fn() + Send + 'static) -> Result<Option<LevelMeter>, String> {
        let devices = super::sdl::recording_devices()?;
        match devices.iter().find(|d| d.1.to_lowercase().contains("usb composite")) {
            Some(d) => LevelMeter::open(d.0, wake).map(Some),
            None => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::pitch::synthetic::pluck;

    // two strums through the analysis thread, as the device would hand them over: each raises one chromagram, and
    // the chromagram plays the chord strummed.
    #[test]
    fn a_strum_raises_its_chord() {
        let rate = RATE as usize;
        let bm = [47, 54, 59, 62, 66];
        let a = [45, 52, 57, 61, 64];
        let mut x = vec![0f32; rate * 2];
        for (at, chord) in [(0.2, &bm), (1.1, &a)] {
            let start = (at * rate as f64) as usize;
            for (k, &m) in chord.iter().enumerate() {
                let freq = 440.0 * 2f64.powf((m - 69) as f64 / 12.0);
                let from = start + k * rate * 12 / 1000;
                let end = if at < 1.0 { (1.1 * rate as f64) as usize } else { x.len() };
                for (i, v) in pluck(freq, rate, end - from).iter().enumerate() {
                    x[from + i] += v;
                }
            }
            // the next strum cuts the strings off.
            if at < 1.0 {
                x[(1.1 * rate as f64) as usize..].iter_mut().for_each(|v| *v = 0.0);
            }
        }
        let (tx, rx) = sync_channel(4096);
        let (heard_tx, heard) = sync_channel(4096);
        for chunk in x.chunks(441) {
            tx.send(chunk.to_vec()).unwrap();
        }
        drop(tx);
        analyze(rx, heard_tx, Arc::new(Mutex::new(PitchFrame::default())), || {});
        let chords: Vec<Chroma> = heard.try_iter().filter_map(|h| if let Heard::Chord(_, c) = h { Some(c) } else { None }).collect();
        assert_eq!(chords.len(), 2);
        assert!(chroma::plays(&chords[0], &bm) && !chroma::plays(&chords[0], &a), "{}", chroma::label(&chords[0]));
        assert!(chroma::plays(&chords[1], &a) && !chroma::plays(&chords[1], &bm), "{}", chroma::label(&chords[1]));
    }
}

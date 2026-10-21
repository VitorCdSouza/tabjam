//! Listening on one recording device: the pitch tracker runs on its own thread, off the audio callback, and what it
//! hears comes back as events.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::Instant;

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
    for chunk in chunks {
        let mut offset = 0;
        while offset < chunk.len() {
            let take = (pitch::FRAME - filled).min(chunk.len() - offset);
            frame[filled..filled + take].copy_from_slice(&chunk[offset..offset + take]);
            filled += take;
            offset += take;
            if filled < pitch::FRAME {
                continue;
            }
            let result = pitch::detect(&frame, RATE as f64, &mut diff);
            *last.lock().unwrap() = result;
            let note = tracker.push(result, clock.elapsed());
            let mut any = false;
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

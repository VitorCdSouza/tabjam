//! YIN, ported from fretdeck's pitch.py with the same constants, which were tuned against a real guitar, and the
//! tracker that turns its frames into note starts.

use std::time::Duration;

use crate::music::note_name;

/// One analysis frame: the pitch found in it, how sure, and how loud, over the whole frame and over its newest hop,
/// which a pick lifts at once while the frame's level takes the whole frame to follow.
#[derive(Clone, Copy, Debug, Default)]
pub struct PitchFrame {
    pub freq: f64,
    pub confidence: f64,
    pub rms: f64,
    pub hop_rms: f64,
}

impl PitchFrame {
    pub fn has_pitch(&self) -> bool {
        self.freq > 0.0
    }

    pub fn midi(&self) -> f64 {
        69.0 + 12.0 * (self.freq / 440.0).log2()
    }
}

/// A note start, announced once per attack.
#[derive(Clone, Copy, Debug)]
pub struct DetectedNote {
    pub midi: i32,
    pub cents: f64,
    pub confidence: f64,
    pub time: Duration,
}

impl DetectedNote {
    pub fn name(&self) -> String {
        note_name(self.midi)
    }
}

pub const FRAME: usize = 2048;
pub const HOP: usize = 512;
// tau_max sets the lowest note: 44100 / 640 is 68.9 Hz, under the low E of a guitar in standard tuning.
pub const TAU_MAX: usize = 640;
const WINDOW: usize = FRAME - TAU_MAX;
// 1400 Hz is above the 22nd fret of the high E string.
pub const F_MAX: f64 = 1400.0;
const THRESHOLD: f32 = 0.12;
// below this the frame is silence; a decaying string would otherwise keep producing octave noise. The pedalboard's
// USB input is quiet (a soft open A or B peaks at 0.07, 0.013 RMS at most, half the frames of a held note under
// 0.003) over a floor of 0.0001, so the gate sits low.
pub const SILENCE_RMS: f64 = 0.002;
// the input is low-passed here before YIN. A real string's high partials are stretched (inharmonicity): on the
// pedalboard's tone the open A's partials around 2.5 kHz were the loudest and stood 117.6 Hz apart, so YIN read
// A#2 +15 cents on a 110 Hz note. Fundamentals reach F_MAX, under this.
pub const LOW_PASS: f64 = 1500.0;

/// The low-pass before YIN: fourth-order Butterworth at LOW_PASS, two biquads, streamed sample by sample.
pub struct LowPass {
    stages: [Biquad; 2],
}

#[derive(Clone, Copy, Default)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    x: [f64; 2],
    y: [f64; 2],
}

impl Biquad {
    // the low-pass of the Audio EQ Cookbook.
    fn low_pass(freq: f64, q: f64, rate: f64) -> Biquad {
        let w0 = 2.0 * std::f64::consts::PI * freq / rate;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * q);
        let a0 = 1.0 + alpha;
        let b = [(1.0 - cos) / 2.0 / a0, (1.0 - cos) / a0, (1.0 - cos) / 2.0 / a0];
        Biquad { b, a: [-2.0 * cos / a0, (1.0 - alpha) / a0], ..Default::default() }
    }

    fn run(&mut self, v: f64) -> f64 {
        let out = self.b[0] * v + self.b[1] * self.x[0] + self.b[2] * self.x[1] - self.a[0] * self.y[0] - self.a[1] * self.y[1];
        self.x = [v, self.x[0]];
        self.y = [out, self.y[0]];
        out
    }
}

impl LowPass {
    pub fn new(rate: f64) -> LowPass {
        // the two Q values that make a fourth-order Butterworth.
        LowPass { stages: [Biquad::low_pass(LOW_PASS, 0.5412, rate), Biquad::low_pass(LOW_PASS, 1.3066, rate)] }
    }

    pub fn run(&mut self, x: &[f32]) -> Vec<f32> {
        x.iter().map(|&v| self.stages.iter_mut().fold(v as f64, |s, st| st.run(s)) as f32).collect()
    }
}

/// YIN on `frame`, the low-passed input; the level, and with it the silence gate, comes from `level`, the same
/// samples unfiltered: on the pedalboard's tone almost all the energy is above the low-pass (96% between 1.5 and 5
/// kHz on an open B), so the filtered level says nothing of how hard a string was played.
pub fn detect(frame: &[f32], level: &[f32], sample_rate: f64, diff: &mut [f32]) -> PitchFrame {
    let sum: f64 = level.iter().map(|&s| (s * s) as f64).sum();
    let rms = (sum / level.len() as f64).sqrt();
    let hop_sum: f64 = level[level.len() - HOP..].iter().map(|&s| (s * s) as f64).sum();
    let hop_rms = (hop_sum / HOP as f64).sqrt();
    let quiet = PitchFrame { freq: 0.0, confidence: 0.0, rms, hop_rms };
    if rms < SILENCE_RMS {
        return quiet;
    }

    difference(frame, diff);
    cumulative_mean(diff);

    let tau_min = ((sample_rate / F_MAX) as usize).max(2);
    let mut tau = 0;
    let mut candidate = tau_min;
    while candidate < TAU_MAX {
        if diff[candidate] < THRESHOLD {
            // walk to the bottom of the dip instead of taking its first sample, which is where octave errors come
            // from.
            while candidate + 1 < TAU_MAX && diff[candidate + 1] < diff[candidate] {
                candidate += 1;
            }
            tau = candidate;
            break;
        }
        candidate += 1;
    }
    if tau == 0 {
        tau = tau_min;
        for t in tau_min..TAU_MAX {
            if diff[t] < diff[tau] {
                tau = t;
            }
        }
    }

    let freq = sample_rate / parabolic(diff, tau);
    let confidence = (1.0 - diff[tau] as f64).clamp(0.0, 1.0);
    if freq <= 0.0 || freq > F_MAX {
        return quiet;
    }
    PitchFrame { freq, confidence, rms, hop_rms }
}

// d(tau) = sum (x[j] - x[j+tau])^2 over the window; ~0.9M multiply-adds a frame, in lanes of eight so the
// compiler vectorizes it.
fn difference(x: &[f32], diff: &mut [f32]) {
    let head = &x[..WINDOW];
    diff[0] = 0.0;
    for tau in 1..TAU_MAX {
        let shifted = &x[tau..tau + WINDOW];
        let mut acc = [0f32; 8];
        let mut hc = head.chunks_exact(8);
        let mut sc = shifted.chunks_exact(8);
        for (h, s) in (&mut hc).zip(&mut sc) {
            for k in 0..8 {
                let d = h[k] - s[k];
                acc[k] += d * d;
            }
        }
        let mut total: f32 = acc.iter().sum();
        for (h, s) in hc.remainder().iter().zip(sc.remainder()) {
            let d = h - s;
            total += d * d;
        }
        diff[tau] = total;
    }
}

// the normalization that makes the threshold mean the same thing at every pitch; tau 0 can never win.
fn cumulative_mean(diff: &mut [f32]) {
    let mut running = 0f64;
    diff[0] = 1.0;
    for tau in 1..TAU_MAX {
        running += diff[tau] as f64;
        diff[tau] = (diff[tau] as f64 * tau as f64 / running.max(1e-12)) as f32;
    }
}

// the true minimum sits between samples; without this the high strings read in steps of several cents.
fn parabolic(v: &[f32], tau: usize) -> f64 {
    if tau == 0 || tau >= TAU_MAX - 1 {
        return tau as f64;
    }
    let (a, b, c) = (v[tau - 1] as f64, v[tau] as f64, v[tau + 1] as f64);
    let denom = a + c - 2.0 * b;
    if denom == 0.0 { tau as f64 } else { tau as f64 + 0.5 * (a - c) / denom }
}

const MIN_FRAMES: i32 = 3;
const MIN_CONFIDENCE: f64 = 0.7;
const ATTACK_RISE: f64 = 2.0;
const FLOOR_FALL: f64 = 0.5;
const FLOOR_RISE: f64 = 0.02;
// the pitch settles a frame or two after the strike; eight frames is 93 ms.
const ATTACK_MEMORY: i32 = 8;
// a pick lifts the newest hop's level this far over the lowest of the three hops before it, even on a string
// still ringing; the floor above only sees a rise out of quiet. A low E's period is about a hop long, so its hops
// differ by a fifth or so on a steady note, under the rise.
const PICK_SPAN: usize = 3;
const PICK_RISE: f64 = 1.4;
// a new start needs this many frames (46 ms) after the last.
const PICK_GAP: i32 = 4;

/// Turns frames into note starts, as fretdeck's Tracker: a pitch has to hold for a few frames, and a note has to
/// begin with a rise in level, so room noise holding one pitch is never a note.
pub struct NoteTracker {
    current: Option<i32>,
    pending: Option<i32>,
    pending_count: i32,
    silence: i32,
    floor: Option<f64>,
    since_rise: i32,
    recent: [f64; PICK_SPAN],
    recent_at: usize,
    picking: bool,
    since_start: i32,
    // the notes started so far, counted: by a pick, or by a new pitch on a sounding string (a hammer-on or a slide).
    pub starts: i32,
    struck_midi: i32,
    struck_count: i32,
    // whether the last start was a pick, not a new pitch on a string still sounding.
    by_pick: bool,
}

impl Default for NoteTracker {
    fn default() -> Self {
        NoteTracker {
            current: None,
            pending: None,
            pending_count: 0,
            silence: 0,
            floor: None,
            since_rise: ATTACK_MEMORY,
            recent: [0.0; PICK_SPAN],
            recent_at: 0,
            picking: false,
            since_start: ATTACK_MEMORY,
            starts: 0,
            struck_midi: 0,
            struck_count: 0,
            by_pick: false,
        }
    }
}

impl NoteTracker {
    /// The pitch of the note just started, once two sure frames after its start agree on it, until it has had time
    /// to settle: the first frame after a pick still holds the note before it.
    pub fn struck(&self) -> Option<i32> {
        (self.since_start < ATTACK_MEMORY && self.struck_count >= 2).then_some(self.struck_midi)
    }

    /// Hops since the last note was picked, or None when it began without a pick (a hammer-on, a slide, or a
    /// strum's strings fading one after another); the chord of a strum is read a fixed number of hops after it.
    pub fn since_pick(&self) -> Option<i32> {
        self.by_pick.then_some(self.since_start)
    }

    pub fn push(&mut self, frame: PitchFrame, time: Duration) -> Option<DetectedNote> {
        self.rose(frame.rms);
        // a pick starts the note over, so the same note picked again with no gap counts again.
        if self.picked(frame.hop_rms) {
            self.starts += 1;
            self.since_start = 0;
            self.by_pick = true;
            self.since_rise = 0;
            self.current = None;
            self.pending_count = 0;
            self.struck_count = 0;
        } else {
            self.since_start += 1;
        }

        if !frame.has_pitch() || frame.confidence < MIN_CONFIDENCE {
            // three silent frames is 35 ms, enough for the same note played twice to count twice.
            self.silence += 1;
            if self.silence >= 3 {
                self.current = None;
                self.pending = None;
                self.pending_count = 0;
            }
            return None;
        }

        self.silence = 0;
        let exact = frame.midi();
        let midi = exact.round() as i32;
        self.struck_count = if midi == self.struck_midi { self.struck_count + 1 } else { 1 };
        self.struck_midi = midi;

        if Some(midi) != self.pending {
            self.pending = Some(midi);
            self.pending_count = 1;
            return None;
        }

        self.pending_count += 1;
        // a new pitch held two frames on a string still sounding starts a note without a pick.
        if self.pending_count == 2 && self.current.is_some_and(|c| c != midi) && self.since_start >= PICK_GAP {
            self.starts += 1;
            self.since_start = 0;
            self.by_pick = false;
            self.struck_count = 2;
        }
        if self.pending_count != MIN_FRAMES || Some(midi) == self.current {
            return None;
        }

        // a note right after another with no gap is a hammer-on or a slide and has no attack of its own.
        if self.current.is_none() && self.since_rise >= ATTACK_MEMORY {
            return None;
        }

        self.current = Some(midi);
        Some(DetectedNote { midi, cents: (exact - midi as f64) * 100.0, confidence: frame.confidence, time })
    }

    fn picked(&mut self, rms: f64) -> bool {
        let low = self.recent.iter().copied().fold(f64::INFINITY, f64::min);
        self.recent[self.recent_at] = rms;
        self.recent_at = (self.recent_at + 1) % PICK_SPAN;
        let rising = rms > SILENCE_RMS && rms > low * PICK_RISE;
        let picked = rising && !self.picking && self.since_start >= PICK_GAP;
        self.picking = rising;
        picked
    }

    fn rose(&mut self, rms: f64) {
        // the first frame is the room, unless it is loud.
        let floor = *self.floor.get_or_insert(rms.min(SILENCE_RMS));
        let rose = rms > floor * ATTACK_RISE;
        let rate = if rms > floor { FLOOR_RISE } else { FLOOR_FALL };
        self.floor = Some(floor + (rms - floor) * rate);
        self.since_rise = if rose { 0 } else { self.since_rise + 1 };
    }
}

/// Synthetic strings for the tests and `--selftest`.
pub mod synthetic {
    use super::*;

    // a plucked string: fundamental plus decaying harmonics, the shape YIN has to cope with.
    pub fn pluck(freq: f64, rate: usize, length: usize) -> Vec<f32> {
        (0..length)
            .map(|i| {
                let t = i as f64 / rate as f64;
                let v: f64 = (1..=6).map(|h| (2.0 * std::f64::consts::PI * freq * h as f64 * t).sin() / (h as f64 * 1.5)).sum();
                (0.3 * v * (-t * 3.0).exp()) as f32
            })
            .collect()
    }

    // a string picked at each time, each pick cutting the one before as on the same string.
    pub fn picked(picks: &[(f64, f64)], rate: usize, seconds: f64) -> Vec<f32> {
        let mut x = vec![0f32; (seconds * rate as f64) as usize];
        for (p, &(at, freq)) in picks.iter().enumerate() {
            let start = (at * rate as f64) as usize;
            let end = picks.get(p + 1).map(|n| (n.0 * rate as f64) as usize).unwrap_or(x.len());
            x[start..end].copy_from_slice(&pluck(freq, rate, end - start));
        }
        x
    }

    // the first sure pitch of every pick, as the input raises it, with the time the frame ends at, and the notes the
    // tracker started in all.
    pub fn strikes(x: &[f32], rate: usize) -> (Vec<(i32, i32, f64)>, i32) {
        let mut tracker = NoteTracker::default();
        let mut diff = vec![0f32; TAU_MAX];
        let mut heard: Vec<(i32, i32, f64)> = Vec::new();
        let low = LowPass::new(rate as f64).run(x);
        let mut end = FRAME;
        while end <= x.len() {
            let frame = detect(&low[end - FRAME..end], &x[end - FRAME..end], rate as f64, &mut diff);
            let time = end as f64 / rate as f64;
            tracker.push(frame, Duration::from_secs_f64(time));
            if let Some(struck) = tracker.struck()
                && heard.last().is_none_or(|h| h.0 != tracker.starts)
            {
                heard.push((tracker.starts, struck, time));
            }
            end += HOP;
        }
        (heard, tracker.starts)
    }
}

#[cfg(test)]
mod tests {
    use super::synthetic::*;
    use super::*;

    #[test]
    fn yin_notes() {
        for (name, freq) in [("E2", 82.41), ("A2", 110.0), ("G3", 196.0), ("E4", 329.63), ("B4", 493.88)] {
            let frame = pluck(freq, 44100, FRAME);
            let r = detect(&frame, &frame, 44100.0, &mut vec![0f32; TAU_MAX]);
            assert_eq!(note_name(r.midi().round() as i32), name, "{freq} Hz read {:.2}", r.freq);
        }
    }

    #[test]
    fn every_pick_counts() {
        let picks = [(0.10, 329.63), (0.30, 329.63), (0.45, 392.0), (0.60, 392.0)];
        let (heard, started) = strikes(&picked(&picks, 44100, 0.8), 44100);
        for &(at, freq) in &picks {
            let first = heard.iter().find(|h| h.2 >= at).expect("a strike after each pick");
            let name = note_name((69.0 + 12.0 * (freq / 440.0f64).log2()).round() as i32);
            assert_eq!(note_name(first.1), name);
            assert!((first.2 - at) * 1000.0 < 60.0, "late {}", (first.2 - at) * 1000.0);
        }
        let mut picks_heard: Vec<i32> = heard.iter().map(|h| h.0).collect();
        picks_heard.dedup();
        assert_eq!(picks_heard.len(), picks.len());
        assert_eq!(started as usize, picks.len());
    }

    #[test]
    fn ringing_low_string_is_one_note() {
        for freq in [82.41, 110.0] {
            assert_eq!(strikes(&picked(&[(0.05, freq)], 44100, 1.5), 44100).1, 1);
        }
    }
}

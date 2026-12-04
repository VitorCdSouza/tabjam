//! Where the tab falls in a recording, moment by moment: the "Original" source's sync, found instead of set by hand.
//!
//! A tab is rarely played at the recording's exact tempo: Can't Stop's tab, at 92, runs about 1% ahead of the record,
//! so a single offset that fits the start is three seconds off by the end. So the tab is matched with the recording
//! all along, as a map from tab time to recording time (`Warp`):
//!
//! 1. Harmony: the recording's chromagram ten times a second (`super::chroma`) and the pitch classes the tab sounds at
//!    each moment (drums left out), aligned by dynamic time warping. The path may start anywhere in the recording (an
//!    intro the tab skips) and moves at no less than half and no more than twice the tab's pace.
//! 2. Onsets: every half second along that path, the tab's note starts in the two seconds around are matched with
//!    the recording's onsets (how much its energy rises, 100 times a second) up to 60 ms either way, closer than a
//!    sixteenth at any usual tempo, so a busy riff cannot pull it a note off. A median over neighbours drops the odd
//!    miss.

use super::chroma::{self, Chroma};
use super::recording::Recording;
use super::sdl::RATE;
use crate::timeline::{MidiEvent, MidiKind};

/// Frames per second of the onset envelope.
const FPS: usize = 100;
const HOP: usize = RATE as usize / FPS;
/// Chromagrams a second.
const CPS: usize = 10;
/// The MIDI channel of drums: no pitch to match.
const DRUMS: u8 = 9;
/// The map's points: every half second of tab.
const STEP_MS: f64 = 500.0;
/// The note starts that place a point: those this close to it.
const AROUND_MS: f64 = 2000.0;
/// How far the onsets may move a point off the harmony's path, in onset frames.
const NUDGE: i64 = 6;
/// A note start counts on an onset up to 20 ms away.
const SLACK: usize = 2;
/// The harmony is trusted at a point when the path there sounds this much more alike (mean likeness over
/// `AROUND_MS` either way) than the lags around it do; elsewhere (a riff whose chords sound the same at any lag) the
/// lag is taken from the trusted points either side.
const CONTRAST: f32 = 0.05;
/// What a step off the tab's pace costs on top of the two moments' unlikeness: a band keeps its tempo, so where a
/// riff repeats the same over and over, the path keeps going straight instead of sliding along it.
const OFF_PACE: f32 = 0.2;

/// Tab time to recording time, both in ms: straight lines between its points, and the tab's own pace past either end.
#[derive(Clone, Debug, PartialEq)]
pub struct Warp {
    points: Vec<(f64, f64)>,
}

impl Warp {
    pub fn new(points: Vec<(f64, f64)>) -> Warp {
        Warp { points }
    }

    pub fn rec_ms(&self, tab_ms: f64) -> f64 {
        let p = &self.points;
        match p.len() {
            0 => tab_ms,
            1 => tab_ms + p[0].1 - p[0].0,
            _ => {
                let i = p.partition_point(|q| q.0 <= tab_ms).clamp(1, p.len() - 1);
                let ((t0, r0), (t1, r1)) = (p[i - 1], p[i]);
                if tab_ms < t0 {
                    return tab_ms + r0 - t0;
                }
                if tab_ms > t1 {
                    return tab_ms + r1 - t1;
                }
                r0 + (tab_ms - t0) * (r1 - r0) / (t1 - t0).max(1e-9)
            }
        }
    }

    pub fn points(&self) -> &[(f64, f64)] {
        &self.points
    }

    /// Where the tab's start falls in the recording, in ms.
    pub fn start(&self) -> f64 {
        self.rec_ms(0.0)
    }

    /// How much longer the recording takes than the tab between the map's ends: 1.01 is 1% slower.
    pub fn pace(&self) -> f64 {
        match (self.points.first(), self.points.last()) {
            (Some(a), Some(b)) if b.0 > a.0 => (b.1 - a.1) / (b.0 - a.0),
            _ => 1.0,
        }
    }
}

/// The recording's onset strength, `FPS` frames a second.
pub fn onsets(rec: &Recording) -> Vec<f32> {
    let gains = rec.gains(&[], 1.0);
    let frames = rec.frames / HOP;
    let mut energy = Vec::with_capacity(frames);
    let mut prev = 0.0f32;
    for f in 0..frames {
        let mut e = 0.0f32;
        for i in 0..HOP {
            let s = rec.frame((f * HOP + i) as i64, &gains);
            let m = s[0] + s[1];
            // the first difference: the attacks, more than the sustained low end.
            let d = m - prev;
            prev = m;
            e += d * d;
        }
        energy.push((e + 1e-6).ln());
    }
    let rise: Vec<f32> = (0..frames).map(|f| if f == 0 { 0.0 } else { (energy[f] - energy[f - 1]).max(0.0) }).collect();
    // against the mean of the second around it, so a loud passage does not win for being loud.
    let w = FPS / 2;
    let mut prefix = vec![0.0f64; frames + 1];
    for f in 0..frames {
        prefix[f + 1] = prefix[f] + rise[f] as f64;
    }
    (0..frames)
        .map(|f| {
            let (a, b) = (f.saturating_sub(w), (f + w + 1).min(frames));
            let mean = (prefix[b] - prefix[a]) / (b - a) as f64;
            (rise[f] as f64 - mean).max(0.0) as f32
        })
        .collect()
}

/// The tab's note starts in ms, one per onset frame.
pub fn note_starts(events: &[MidiEvent]) -> Vec<f64> {
    let mut frames: Vec<i64> =
        events.iter().filter(|e| matches!(e.kind, MidiKind::NoteOn { .. }) && e.ms >= 0.0).map(|e| (e.ms * FPS as f64 / 1000.0).round() as i64).collect();
    frames.sort();
    frames.dedup();
    frames.into_iter().map(|f| f as f64 * 1000.0 / FPS as f64).collect()
}

/// The recording's chromagram, `CPS` a second, each scaled to length 1 (near silence stays 0).
pub fn chroma_frames(rec: &Recording) -> Vec<Chroma> {
    let gains = rec.gains(&[], 1.0);
    let hop = RATE as usize / CPS;
    let mut window = vec![0f32; chroma::LEN];
    (0..rec.frames / hop)
        .map(|f| {
            let start = (f * hop + hop / 2) as i64 - chroma::LEN as i64 / 2;
            for (i, w) in window.iter_mut().enumerate() {
                let s = rec.frame(start + i as i64, &gains);
                *w = s[0] + s[1];
            }
            let power = window.iter().map(|x| x * x).sum::<f32>() / window.len() as f32;
            if power < 1e-5 { [0.0; 12] } else { unit(chroma::chroma(&window, RATE as f64)) }
        })
        .collect()
}

/// The pitch classes the tab sounds, `CPS` a second: every note from its start to its end (drums left out), each
/// scaled to length 1.
pub fn tab_chroma(events: &[MidiEvent]) -> Vec<Chroma> {
    let end = events.iter().map(|e| e.ms).fold(0.0, f64::max);
    let frames = (end * CPS as f64 / 1000.0).ceil() as usize + 1;
    let mut out = vec![[0f32; 12]; frames];
    let mut on: std::collections::HashMap<(u8, u8), f64> = Default::default();
    let frame = |ms: f64| ((ms * CPS as f64 / 1000.0) as usize).min(frames - 1);
    for e in events.iter().filter(|e| e.channel != DRUMS) {
        match e.kind {
            MidiKind::NoteOn { key, .. } => {
                on.insert((e.channel, key), e.ms);
            }
            MidiKind::NoteOff { key } => {
                if let Some(start) = on.remove(&(e.channel, key)) {
                    for c in &mut out[frame(start)..=frame(e.ms)] {
                        c[key as usize % 12] += 1.0;
                    }
                }
            }
            _ => {}
        }
    }
    out.into_iter().map(unit).collect()
}

fn unit(c: Chroma) -> Chroma {
    let n = c.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 { c.map(|x| x / n) } else { c }
}

// how unlike a tab moment and a recording moment sound: 0 the same pitch classes, 1 none shared; a rest or a silence
// is neither like nor unlike.
fn cost(a: &Chroma, b: &Chroma) -> f32 {
    let silent = |c: &Chroma| c.iter().all(|x| *x == 0.0);
    if silent(a) || silent(b) {
        return 0.5;
    }
    1.0 - a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>()
}

/// The harmony's path: for every tab chromagram frame, the recording frame it lines up with, and the path's mean
/// likeness (0 to 1).
pub fn harmony_path(tab: &[Chroma], rec: &[Chroma]) -> Option<(Vec<f64>, f32)> {
    let (n, m) = (tab.len(), rec.len());
    if n < 3 || m < 3 {
        return None;
    }
    let mut d = vec![f32::INFINITY; n * m];
    // 0: one tab frame for one, 1: two tab frames for one, 2: one tab frame for two.
    let mut from = vec![0u8; n * m];
    let c = |i: usize, j: usize| cost(&tab[i], &rec[j]);
    // the path may start anywhere in the recording: an intro the tab does not have.
    for (j, first) in d[..m].iter_mut().enumerate() {
        *first = c(0, j);
    }
    for i in 1..n {
        for j in 1..m {
            let mut best = d[(i - 1) * m + j - 1];
            let mut step = 0;
            if i >= 2 {
                let v = d[(i - 2) * m + j - 1] + c(i - 1, j) + OFF_PACE;
                if v < best {
                    best = v;
                    step = 1;
                }
            }
            if j >= 2 {
                let v = d[(i - 1) * m + j - 2] + c(i, j - 1) + OFF_PACE;
                if v < best {
                    best = v;
                    step = 2;
                }
            }
            d[i * m + j] = best + c(i, j);
            from[i * m + j] = step;
        }
    }
    // and end anywhere: an outro the tab does not have.
    let (mut j, total) = (0..m).map(|j| (j, d[(n - 1) * m + j])).min_by(|a, b| a.1.total_cmp(&b.1))?;
    if !total.is_finite() {
        return None;
    }
    let mut at = vec![0.0f64; n];
    let mut i = n - 1;
    let mut cells = 0usize;
    loop {
        at[i] = j as f64;
        cells += 1;
        if i == 0 {
            break;
        }
        match from[i * m + j] {
            1 => {
                at[i - 1] = j as f64;
                cells += 1;
                if i < 2 {
                    break;
                }
                i -= 2;
                j -= 1;
            }
            2 => {
                at[i] = j as f64 - 0.5;
                cells += 1;
                i -= 1;
                j -= 2;
            }
            _ => {
                i -= 1;
                j -= 1;
            }
        }
    }
    Some((at, (1.0 - total / cells.max(1) as f32).clamp(0.0, 1.0)))
}

/// The map from tab to recording, and how much of the tab the harmony placed for sure (0 to 1): a recording of
/// another song, or another arrangement, places little. `None` when there is nothing to match.
pub fn warp(rec_chroma: &[Chroma], tab: &[Chroma], env: &[f32], starts: &[f64]) -> Option<(Warp, f32)> {
    let (path, _) = harmony_path(tab, rec_chroma)?;
    // the path as a lag in ms, smoothed over a second, at a tab time.
    let lag: Vec<f64> = path.iter().enumerate().map(|(i, j)| (j - i as f64) * 1000.0 / CPS as f64).collect();
    let smooth = |t_ms: f64| {
        let i = ((t_ms * CPS as f64 / 1000.0).round() as usize).min(lag.len() - 1);
        let (a, b) = (i.saturating_sub(CPS / 2), (i + CPS / 2 + 1).min(lag.len()));
        lag[a..b].iter().sum::<f64>() / (b - a) as f64
    };
    // how much better the path's lag sounds around tab time `t` than lags half a second to two seconds off it.
    let contrast = |t: f64, lag_ms: f64| -> f32 {
        let i = (t * CPS as f64 / 1000.0).round() as i64;
        let around = (AROUND_MS * CPS as f64 / 1000.0) as i64;
        let at = |off: i64| -> Option<f32> {
            let l = (lag_ms * CPS as f64 / 1000.0).round() as i64 + off;
            let cs: Vec<f32> = (i - around..=i + around)
                .filter(|k| *k >= 0 && (*k as usize) < tab.len() && k + l >= 0 && ((k + l) as usize) < rec_chroma.len())
                .map(|k| cost(&tab[k as usize], &rec_chroma[(k + l) as usize]))
                .collect();
            (cs.len() > around as usize).then(|| cs.iter().sum::<f32>() / cs.len() as f32)
        };
        let Some(here) = at(0) else { return 0.0 };
        let others: Vec<f32> = [-20, -15, -10, -5, 5, 10, 15, 20].into_iter().filter_map(at).collect();
        if others.is_empty() { 0.0 } else { others.iter().sum::<f32>() / others.len() as f32 - here }
    };
    let end_ms = (tab.len() - 1) as f64 * 1000.0 / CPS as f64;
    let times: Vec<f64> = (0..).map(|k| k as f64 * STEP_MS).take_while(|t| *t <= end_ms).collect();
    let harmony: Vec<(f64, bool)> = times.iter().map(|&t| {
        let lag = smooth(t);
        (lag, contrast(t, lag) >= CONTRAST)
    }).collect();
    let trusted: Vec<usize> = (0..harmony.len()).filter(|k| harmony[*k].1).collect();
    // an untrusted point between two trusted ones gets the line between them; before the first or after the last, theirs.
    let rough_at = |k: usize| -> f64 {
        if harmony[k].1 || trusted.is_empty() {
            return harmony[k].0;
        }
        let after = trusted.partition_point(|&j| j < k);
        match (after.checked_sub(1).map(|b| trusted[b]), trusted.get(after).copied()) {
            (Some(a), Some(b)) => harmony[a].0 + (harmony[b].0 - harmony[a].0) * (k - a) as f64 / (b - a) as f64,
            (Some(a), None) => harmony[a].0,
            (None, Some(b)) => harmony[b].0,
            (None, None) => harmony[k].0,
        }
    };
    let rough_ms: Vec<f64> = (0..harmony.len()).map(rough_at).collect();
    let rough_of = |t_ms: f64| rough_ms[((t_ms / STEP_MS).round() as usize).min(rough_ms.len() - 1)];
    let wide = widen(env, SLACK);
    let mut lags = vec![];
    for (k, &t) in times.iter().enumerate() {
        let rough = rough_ms[k];
        let near: Vec<f64> = starts.iter().copied().filter(|s| (s - t).abs() <= AROUND_MS).collect();
        let mut placed = rough;
        if near.len() >= 3 && !wide.is_empty() {
            // each note where the path puts it, so a drifting tempo does not smear them; then all moved together.
            let on_path: Vec<i64> = near.iter().map(|s| ((s + rough_of(*s)) * FPS as f64 / 1000.0).round() as i64).collect();
            let score = |l: i64| -> f32 {
                on_path.iter().filter_map(|f| usize::try_from(f + l).ok().and_then(|i| wide.get(i))).sum()
            };
            // a tie goes to the smallest move.
            let best = (-NUDGE..=NUDGE).map(|l| (l, score(l))).fold((0i64, score(0)), |a, b| if b.1 > a.1 || (b.1 == a.1 && b.0.abs() < a.0.abs()) { b } else { a });
            if best.1 > 0.0 {
                placed = rough + best.0 as f64 * 1000.0 / FPS as f64;
            }
        }
        lags.push((t, placed));
    }
    // the median of five drops a point the onsets pulled away alone.
    let points = (0..lags.len())
        .map(|k| {
            let (a, b) = (k.saturating_sub(2), (k + 3).min(lags.len()));
            let mut w: Vec<f64> = lags[a..b].iter().map(|l| l.1).collect();
            w.sort_by(|x, y| x.total_cmp(y));
            (lags[k].0, lags[k].0 + w[w.len() / 2])
        })
        .collect();
    Some((Warp::new(points), trusted.len() as f32 / harmony.len().max(1) as f32))
}

// every frame the best of its neighbours `slack` frames either way, so a note a little off its onset still counts.
fn widen(env: &[f32], slack: usize) -> Vec<f32> {
    (0..env.len()).map(|f| env[f.saturating_sub(slack)..(f + slack + 1).min(env.len())].iter().copied().fold(0.0, f32::max)).collect()
}

/// Everything above, for a recording and the tab's MIDI.
pub fn align(rec: &Recording, events: &[MidiEvent]) -> Option<(Warp, f32)> {
    warp(&chroma_frames(rec), &tab_chroma(events), &onsets(rec), &note_starts(events))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(pcm: &mut [i16], at: usize, key: u8, len: usize) {
        let freq = 440.0 * 2f32.powf((key as f32 - 69.0) / 12.0);
        for i in 0..len {
            if (at + i) * 2 + 1 >= pcm.len() {
                break;
            }
            let t = i as f32 / RATE as f32;
            let v = ((std::f32::consts::TAU * freq * t).sin() * 9000.0 * (-(i as f32) / 6000.0).exp()) as i16;
            pcm[(at + i) * 2] = pcm[(at + i) * 2].saturating_add(v);
            pcm[(at + i) * 2 + 1] = pcm[(at + i) * 2 + 1].saturating_add(v);
        }
    }

    // a melody the recording plays 1.5 s in and 4% slower than the tab: the map follows it to the end.
    #[test]
    fn follows_a_slower_recording() {
        let (start, slower) = (1500.0, 1.04);
        let keys = [60u8, 64, 67, 72, 65, 69, 62, 59, 57, 64, 71, 66, 63, 68];
        let notes: Vec<(f64, u8)> = (0..70).map(|k| (k as f64 * 400.0 + if k % 3 == 0 { 120.0 } else { 0.0 }, keys[(k * 5 + k / 4) % keys.len()])).collect();
        let frames = RATE as usize * 34;
        let mut pcm = vec![0i16; frames * 2];
        for &(ms, key) in &notes {
            tone(&mut pcm, ((start + ms * slower) * RATE as f64 / 1000.0) as usize, key, 15000);
        }
        let rec = Recording { frames, parts: vec![(None, pcm)] };
        let mut events = vec![];
        for &(ms, key) in &notes {
            events.push(MidiEvent { ms, channel: 0, kind: MidiKind::NoteOn { key, velocity: 100 } });
            events.push(MidiEvent { ms: ms + 360.0, channel: 0, kind: MidiKind::NoteOff { key } });
        }
        events.sort_by(|a, b| a.ms.total_cmp(&b.ms));
        let (w, sure) = align(&rec, &events).unwrap();
        for t in [0.0, 6000.0, 14000.0, 26000.0] {
            let want = start + t * slower;
            assert!((w.rec_ms(t) - want).abs() <= 40.0, "at {t}: {} want {want}", w.rec_ms(t));
        }
        assert!(sure > 0.5, "{sure}");
    }

    #[test]
    fn warp_between_and_past_its_points() {
        let w = Warp::new(vec![(0.0, 300.0), (1000.0, 1310.0), (2000.0, 2320.0)]);
        assert_eq!(w.rec_ms(500.0), 805.0);
        assert_eq!(w.rec_ms(-100.0), 200.0);
        assert_eq!(w.rec_ms(3000.0), 3320.0);
        assert_eq!(w.start(), 300.0);
        assert!((w.pace() - 1.01).abs() < 1e-9);
    }
}

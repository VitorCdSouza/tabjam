//! The song in playback order: repeats and alternate endings unrolled, ticks turned into milliseconds by the tempo
//! map, the beats of a track as moments the cursor and the listening play step through, and the MIDI the synth
//! plays.

use crate::score::{BendPoint, Score, Slide, Track, QUARTER_TICKS};

#[derive(Clone, Copy, Debug)]
pub struct PlayedBar {
    pub master: usize,
    pub start_tick: f64,
    pub end_tick: f64,
}

pub struct Timeline {
    pub bars: Vec<PlayedBar>,
    // from each tick on, the ms it falls on and the tempo after it (quarters per minute).
    tempo: Vec<(f64, f64, f64)>,
    pub end_ms: f64,
}

impl Timeline {
    pub fn new(score: &Score) -> Timeline {
        let mut bars = Vec::new();
        let mut tick = 0.0;
        for master in play_order(score) {
            let length = score.master_bars[master].ticks();
            bars.push(PlayedBar { master, start_tick: tick, end_tick: tick + length });
            tick += length;
        }
        let mut tempo: Vec<(f64, f64, f64)> = Vec::new();
        for bar in &bars {
            let Some(bpm) = score.master_bars[bar.master].tempo.filter(|b| *b > 0.0) else { continue };
            match tempo.last() {
                None => tempo.push((bar.start_tick, 0.0, bpm)),
                Some(&(t, ms, b)) if b != bpm => {
                    tempo.push((bar.start_tick, ms + (bar.start_tick - t) * 60000.0 / (b * QUARTER_TICKS), bpm))
                }
                _ => {}
            }
        }
        let mut timeline = Timeline { bars, tempo, end_ms: 0.0 };
        timeline.end_ms = timeline.tick_to_ms(tick);
        timeline
    }

    pub fn tick_to_ms(&self, tick: f64) -> f64 {
        let Some(&(t, ms, bpm)) = self.tempo.iter().rev().find(|seg| seg.0 <= tick).or(self.tempo.first()) else {
            return tick * 60000.0 / (120.0 * QUARTER_TICKS);
        };
        ms + (tick - t) * 60000.0 / (bpm * QUARTER_TICKS)
    }

    // the beats of one track in the order they play, each with where it starts and ends.
    pub fn beats(&self, score: &Score, track: usize) -> Vec<PlayedBeat> {
        let mut out = Vec::new();
        let Some(t) = score.tracks.get(track) else { return out };
        for (played, bar) in self.bars.iter().enumerate() {
            let Some(b) = t.bars.get(bar.master) else { continue };
            for (v, voice) in b.voices.iter().enumerate() {
                let mut tick = bar.start_tick;
                for (i, beat) in voice.beats.iter().enumerate() {
                    if beat.empty {
                        continue;
                    }
                    let length = beat.ticks();
                    let start = if beat.grace == Some(crate::score::Grace::BeforeBeat) {
                        tick - beat.played_ticks().min(QUARTER_TICKS / 8.0)
                    } else {
                        tick
                    };
                    let played_length = if beat.grace.is_some() { beat.played_ticks().min(QUARTER_TICKS / 8.0) } else { length };
                    out.push(PlayedBeat {
                        played,
                        bar: bar.master,
                        voice: v,
                        beat: i,
                        start_tick: start,
                        end_tick: start + played_length,
                        start_ms: self.tick_to_ms(start),
                        end_ms: self.tick_to_ms(start + played_length),
                    });
                    tick += length;
                }
            }
        }
        out.sort_by(|a, b| a.start_tick.total_cmp(&b.start_tick).then(a.voice.cmp(&b.voice)));
        out
    }

}

#[derive(Clone, Copy, Debug)]
pub struct PlayedBeat {
    // which pass through the song (index into Timeline::bars) and which bar, voice and beat of the track.
    pub played: usize,
    pub bar: usize,
    pub voice: usize,
    pub beat: usize,
    pub start_tick: f64,
    pub end_tick: f64,
    pub start_ms: f64,
    pub end_ms: f64,
}

// bars in the order they play: a repeat goes back to its start until it has played its count, and a bar with
// alternate endings plays only on the passes it is marked for. Without a start, a repeat goes back to the song's
// start or to the bar after the last repeat.
pub fn play_order(score: &Score) -> Vec<usize> {
    let bars = &score.master_bars;
    let mut order = Vec::new();
    let (mut i, mut start, mut pass, mut jumped) = (0usize, 0usize, 0u32, false);
    while i < bars.len() && order.len() < 20_000 {
        let bar = &bars[i];
        if bar.repeat_start && !jumped {
            start = i;
            pass = 0;
        }
        jumped = false;
        let plays = bar.alternate_endings == 0 || pass >= 32 || bar.alternate_endings & (1 << pass) != 0;
        if plays {
            order.push(i);
        }
        if bar.repeat_count > 0 && plays {
            if pass + 1 < bar.repeat_count {
                pass += 1;
                i = start;
                jumped = true;
                continue;
            }
            pass = 0;
            start = i + 1;
        }
        i += 1;
    }
    order
}

#[derive(Clone, Copy, Debug)]
pub enum MidiKind {
    NoteOn { key: u8, velocity: u8 },
    NoteOff { key: u8 },
    // semitones off the written pitch; the range is set to 12 for every channel.
    Bend(f64),
}

#[derive(Clone, Copy, Debug)]
pub struct MidiEvent {
    pub ms: f64,
    pub channel: u8,
    pub kind: MidiKind,
}

impl MidiEvent {
    /// The event with its note moved by `half_steps`; the drum channel (9) and bends stay as they are.
    pub fn transposed(&self, half_steps: i32) -> MidiEvent {
        let shift = |key: u8| (key as i32 + half_steps).clamp(0, 127) as u8;
        let kind = match self.kind {
            _ if self.channel == 9 => self.kind,
            MidiKind::NoteOn { key, velocity } => MidiKind::NoteOn { key: shift(key), velocity },
            MidiKind::NoteOff { key } => MidiKind::NoteOff { key: shift(key) },
            other => other,
        };
        MidiEvent { kind, ..*self }
    }
}

struct Sounding {
    start: f64,
    end: f64,
    key: i32,
    velocity: u8,
    string: usize,
    bends: Vec<(f64, f64)>,
}

// velocities as alphaTab plays the dynamics: ppp 15 up to fff 127.
fn velocity(dynamics: u8) -> i32 {
    15 + 16 * dynamics as i32
}

const SLIDE_TICKS: f64 = QUARTER_TICKS / 4.0;

/// The MIDI of every track, sorted by time; muting happens in the player, by channel.
pub fn midi(score: &Score, timeline: &Timeline) -> Vec<MidiEvent> {
    let mut events = Vec::new();
    for (t, track) in score.tracks.iter().enumerate() {
        let mut notes = track_notes(score, timeline, t, track);
        notes.sort_by(|a, b| a.start.total_cmp(&b.start));
        // one string sounds one note: the next note on it cuts the one before.
        let strings = track.strings().max(1);
        if !track.is_drums {
            let mut last: Vec<Option<usize>> = vec![None; strings + 1];
            for i in 0..notes.len() {
                let s = notes[i].string.min(strings);
                if let Some(prev) = last[s]
                    && notes[prev].end > notes[i].start
                {
                    notes[prev].end = notes[i].start.max(notes[prev].start + 1.0);
                }
                last[s] = Some(i);
            }
        }
        // a note with no bend of its own straightens the channel a bend left bent.
        let mut bent = false;
        for n in &notes {
            let ms = timeline.tick_to_ms(n.start);
            if n.bends.is_empty() {
                if bent {
                    events.push(MidiEvent { ms: ms - 0.01, channel: track.channel, kind: MidiKind::Bend(0.0) });
                    bent = false;
                }
            } else {
                for &(tick, semis) in &n.bends {
                    let at = timeline.tick_to_ms(tick.min(n.end));
                    events.push(MidiEvent { ms: at - 0.01, channel: track.channel, kind: MidiKind::Bend(semis) });
                }
                bent = true;
            }
            let key = n.key.clamp(0, 127) as u8;
            events.push(MidiEvent { ms, channel: track.channel, kind: MidiKind::NoteOn { key, velocity: n.velocity } });
            events.push(MidiEvent { ms: timeline.tick_to_ms(n.end), channel: track.channel, kind: MidiKind::NoteOff { key } });
        }
    }
    // offs before ons at the same time, so a note picked again restarts.
    events.sort_by(|a, b| {
        a.ms.total_cmp(&b.ms).then_with(|| rank(&a.kind).cmp(&rank(&b.kind)))
    });
    events
}

fn rank(kind: &MidiKind) -> u8 {
    match kind {
        MidiKind::NoteOff { .. } => 0,
        MidiKind::Bend(_) => 1,
        MidiKind::NoteOn { .. } => 2,
    }
}

fn track_notes(score: &Score, timeline: &Timeline, t: usize, track: &Track) -> Vec<Sounding> {
    let mut notes: Vec<Sounding> = Vec::new();
    // the last note per string, for ties and slides into the next note.
    let mut on_string: Vec<Option<usize>> = vec![None; track.strings() + 1];
    for pb in timeline.beats(score, t) {
        let beat = &track.bars[pb.bar].voices[pb.voice].beats[pb.beat];
        if beat.rest || beat.notes.is_empty() {
            continue;
        }
        let bar_end = timeline.bars[pb.played].end_tick;
        let length = pb.end_tick - pb.start_tick;
        // the strings of a strum or arpeggio start one after another.
        let spread = match beat.brush {
            Some(crate::score::Brush::ArpeggioUp | crate::score::Brush::ArpeggioDown) => (length / beat.notes.len().max(1) as f64).min(QUARTER_TICKS / 4.0),
            Some(_) => (length / 4.0 / beat.notes.len().max(1) as f64).min(QUARTER_TICKS / 32.0),
            None => 0.0,
        };
        let mut order: Vec<usize> = (0..beat.notes.len()).collect();
        // a down stroke starts on the low string, the last in songsterr's order.
        if matches!(beat.brush, Some(crate::score::Brush::BrushDown | crate::score::Brush::ArpeggioDown)) {
            order.sort_by_key(|&i| std::cmp::Reverse(beat.notes[i].string));
        } else {
            order.sort_by_key(|&i| beat.notes[i].string);
        }
        for (k, &i) in order.iter().enumerate() {
            let note = &beat.notes[i];
            let string = note.string.min(track.strings());
            if note.tie && !track.is_drums {
                if let Some(prev) = on_string[string] {
                    notes[prev].end = notes[prev].end.max(pb.end_tick);
                }
                continue;
            }
            let start = pb.start_tick + spread * k as f64;
            let mut end = pb.end_tick;
            let mut vel = velocity(beat.dynamics);
            if note.ghost {
                vel -= 16;
            }
            vel += 8 * note.accent as i32;
            if note.dead {
                end = start + (QUARTER_TICKS / 16.0).min(length);
                vel -= 10;
            }
            if beat.palm_mute {
                end = start + (end - start) * 0.6;
            }
            if note.staccato {
                end = start + (end - start) * 0.5;
            }
            if beat.let_ring {
                end = end.max(bar_end);
            }
            let key = note.midi(track);
            let mut bends = Vec::new();
            if !note.bend.is_empty() {
                bends = curve(&note.bend, start, end);
            }
            match note.slide {
                Some(Slide::InFromBelow) => bends = vec![(start, -2.0), (start + SLIDE_TICKS / 2.0, -1.0), (start + SLIDE_TICKS, 0.0)],
                Some(Slide::InFromAbove) => bends = vec![(start, 2.0), (start + SLIDE_TICKS / 2.0, 1.0), (start + SLIDE_TICKS, 0.0)],
                Some(Slide::OutDown) => bends.extend(glide(start, end, -5.0)),
                Some(Slide::OutUp) => bends.extend(glide(start, end, 5.0)),
                _ => {}
            }
            if let Some(wide) = note.vibrato.or(beat.whammy_vibrato)
                && bends.is_empty()
            {
                let depth = if wide { 0.5 } else { 0.25 };
                let mut at = start + QUARTER_TICKS / 8.0;
                let mut up = true;
                while at < end && bends.len() < 400 {
                    bends.push((at, if up { depth } else { -depth }));
                    up = !up;
                    at += QUARTER_TICKS / 8.0;
                }
                bends.push((end, 0.0));
            }
            if !beat.whammy.is_empty() && bends.is_empty() {
                bends = curve(&beat.whammy, start, end);
            }
            // a shift or legato slide glides into the next note on the string, found once it comes.
            if let Some(prev) = on_string[string]
                && let Some(slide) = pending_slide(&notes[prev])
            {
                let delta = (key - notes[prev].key) as f64;
                if delta.abs() <= 12.0 && slide {
                    let from = notes[prev].start.max(notes[prev].end.min(start) - SLIDE_TICKS);
                    notes[prev].bends.extend(glide(from, start, delta));
                }
            }
            let velocity = vel.clamp(1, 127) as u8;
            if beat.tremolo && !note.dead {
                let step = QUARTER_TICKS / 8.0;
                let mut at = start;
                while at < end - 1.0 {
                    notes.push(Sounding { start: at, end: (at + step).min(end), key, velocity, string, bends: vec![] });
                    at += step;
                }
            } else {
                notes.push(Sounding { start, end, key, velocity, string, bends });
            }
            on_string[string] = Some(notes.len() - 1);
            if matches!(note.slide, Some(Slide::Shift | Slide::Legato)) {
                notes.last_mut().unwrap().bends.push((f64::NAN, 0.0));
            }
        }
    }
    for n in &mut notes {
        n.bends.retain(|b| !b.0.is_nan());
    }
    notes
}

// a note waiting for the next one on its string to slide into it: marked by a NaN point until then.
fn pending_slide(n: &Sounding) -> Option<bool> {
    n.bends.last().map(|b| b.0.is_nan())
}

fn glide(from: f64, to: f64, semis: f64) -> Vec<(f64, f64)> {
    let steps = 6;
    (1..=steps).map(|i| (from + (to - from) * i as f64 / steps as f64, semis * i as f64 / steps as f64)).collect()
}

// bend points spread over the note, with steps in between so the pitch slides instead of jumping.
fn curve(points: &[BendPoint], start: f64, end: f64) -> Vec<(f64, f64)> {
    let at = |p: &BendPoint| start + (end - start) * (p.position / 60.0).clamp(0.0, 1.0);
    let mut out = Vec::new();
    for pair in points.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        let (ta, tb) = (at(a), at(b));
        let steps = if a.semis == b.semis { 1 } else { 8 };
        for i in 0..steps {
            let k = i as f64 / steps as f64;
            out.push((ta + (tb - ta) * k, a.semis + (b.semis - a.semis) * k));
        }
    }
    if let Some(last) = points.last() {
        out.push((at(last), last.semis));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::score::MasterBar;

    fn score(bars: Vec<MasterBar>) -> Score {
        Score { title: String::new(), artist: String::new(), master_bars: bars, tracks: vec![] }
    }

    fn bar() -> MasterBar {
        MasterBar { num: 4, den: 4, ..Default::default() }
    }

    #[test]
    fn repeats_and_endings() {
        let mut b = vec![bar(), bar(), bar(), bar(), bar()];
        b[1].repeat_start = true;
        b[2].alternate_endings = 1;
        b[2].repeat_count = 2;
        b[3].alternate_endings = 2;
        assert_eq!(play_order(&score(b)), vec![0, 1, 2, 1, 3, 4]);

        let mut c = vec![bar(), bar(), bar()];
        c[1].repeat_count = 3;
        assert_eq!(play_order(&score(c)), vec![0, 1, 0, 1, 0, 1, 2]);
    }

    #[test]
    fn tempo_map() {
        let mut b = vec![bar(), bar()];
        b[0].tempo = Some(120.0);
        b[1].tempo = Some(60.0);
        let t = Timeline::new(&score(b));
        assert_eq!(t.tick_to_ms(3840.0), 2000.0);
        assert_eq!(t.end_ms, 6000.0);
    }
}

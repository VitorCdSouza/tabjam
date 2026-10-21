//! Songsterr gives a chord only as its name, so the shape is worked out here: the name gives the notes, and a
//! search over the neck in the track's own tuning picks the voicing a guitarist would reach for first, open chords
//! before barres, low on the neck before high.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use crate::music::mod12;

/// A way to hold a chord on the neck. Strings are the highest first; a fret of -1 is a muted string, 0 an open one.
/// Fingers are 1 (index) to 4 (little), 0 where no finger presses.
#[derive(Clone, Debug, PartialEq)]
pub struct ChordShape {
    pub frets: Vec<i32>,
    pub fingers: Vec<i32>,
    pub barre_fret: i32,
}

impl ChordShape {
    pub fn lowest_fretted(&self) -> i32 {
        self.frets.iter().copied().filter(|f| *f > 0).min().unwrap_or(0)
    }

    pub fn highest_fret(&self) -> i32 {
        self.frets.iter().copied().max().unwrap_or(0)
    }
}

fn quality(suffix: &str) -> Option<&'static [i32]> {
    Some(match suffix {
        "" | "M" | "maj" => &[0, 4, 7],
        "m" | "min" | "-" => &[0, 3, 7],
        "5" => &[0, 7],
        "6" => &[0, 4, 7, 9],
        "m6" => &[0, 3, 7, 9],
        "69" | "6/9" => &[0, 4, 7, 9, 2],
        "7" => &[0, 4, 7, 10],
        "maj7" | "M7" | "Maj7" | "7M" | "Δ" | "Δ7" => &[0, 4, 7, 11],
        "m7" | "min7" | "-7" => &[0, 3, 7, 10],
        "mmaj7" | "mMaj7" | "mM7" => &[0, 3, 7, 11],
        "9" => &[0, 4, 7, 10, 2],
        "maj9" | "M9" => &[0, 4, 7, 11, 2],
        "m9" => &[0, 3, 7, 10, 2],
        "add9" | "add2" | "2" => &[0, 4, 7, 2],
        "madd9" => &[0, 3, 7, 2],
        "add11" => &[0, 4, 7, 5],
        "11" => &[0, 7, 10, 2, 5],
        "m11" => &[0, 3, 7, 10, 5],
        "13" => &[0, 4, 7, 10, 9],
        "sus2" => &[0, 2, 7],
        "sus4" | "sus" => &[0, 5, 7],
        "7sus4" | "7sus" => &[0, 5, 7, 10],
        "7sus2" => &[0, 2, 7, 10],
        "dim" | "°" | "o" => &[0, 3, 6],
        "dim7" | "°7" | "o7" => &[0, 3, 6, 9],
        "m7b5" | "m7-5" | "ø" | "ø7" => &[0, 3, 6, 10],
        "aug" | "+" | "+5" | "#5" => &[0, 4, 8],
        "7#5" | "+7" | "aug7" => &[0, 4, 8, 10],
        "7b5" => &[0, 4, 6, 10],
        "7b9" => &[0, 4, 7, 10, 1],
        "7#9" => &[0, 4, 7, 10, 3],
        _ => return None,
    })
}

fn letter(c: char) -> Option<i32> {
    Some(match c.to_ascii_uppercase() {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    })
}

fn accidental(text: &[char], i: &mut usize) -> i32 {
    let mut shift = 0;
    // a 'b' right after the letter is a flat; "Cb" never stands for anything else in a chord name.
    while *i < text.len() && matches!(text[*i], '#' | '♯' | 'b' | '♭') {
        shift += if matches!(text[*i], '#' | '♯') { 1 } else { -1 };
        *i += 1;
    }
    shift
}

/// The root's pitch class, the chord's pitch classes and the bass's, or None for a name it cannot read.
pub fn parse(name: &str) -> Option<(i32, Vec<i32>, i32)> {
    let text: Vec<char> = name.trim().chars().filter(|c| !matches!(c, '(' | ')' | ' ')).collect();
    let mut root = letter(*text.first()?)?;
    let mut i = 1;
    root = mod12(root + accidental(&text, &mut i));
    let mut suffix: String = text[i..].iter().collect();
    let mut bass = root;
    // "6/9" is a quality; any other slash names the bass note.
    let slash = if suffix.starts_with("6/9") { suffix[3..].find('/').map(|p| p + 3) } else { suffix.find('/') };
    if let Some(slash) = slash {
        let over: Vec<char> = suffix[slash + 1..].chars().collect();
        suffix.truncate(slash);
        let b = letter(*over.first()?)?;
        let mut j = 1;
        bass = mod12(b + accidental(&over, &mut j));
    }
    let suffix = suffix.replace('♯', "#").replace('♭', "b");
    let intervals = quality(&suffix)?;
    Some((root, intervals.iter().map(|n| mod12(root + n)).collect(), bass))
}

static CACHE: Mutex<Option<HashMap<String, Option<ChordShape>>>> = Mutex::new(None);

/// The shape for `name` on strings tuned to `tuning` (MIDI, highest string first), or None when the name is not
/// understood or nothing playable holds it.
pub fn shape(name: &str, tuning: &[i32]) -> Option<ChordShape> {
    let key = format!("{name}|{tuning:?}");
    if let Some(known) = CACHE.lock().unwrap().get_or_insert_default().get(&key) {
        return known.clone();
    }
    let found = parse(name).and_then(|(_, notes, bass)| search(&notes, bass, tuning));
    CACHE.lock().unwrap().get_or_insert_default().insert(key, found.clone());
    found
}

// where the search stands while it goes from the bass string up: before the lowest note, among the notes that
// ring, or past the top one.
#[derive(Clone, Copy, PartialEq)]
enum Strum {
    Before,
    Ringing,
    After,
}

struct Search<'a> {
    tuning: &'a [i32],
    power: bool,
    bass: i32,
    fifth: i32,
    required: Vec<i32>,
    allowed: HashSet<i32>,
    min_sounding: usize,
    low: i32,
    frets: Vec<i32>,
    best: Option<ChordShape>,
    best_score: f64,
}

impl Search<'_> {
    // strings are muted only below the lowest note, and above the top one of a power chord.
    fn place(&mut self, s: isize, strum: Strum) {
        if s < 0 {
            self.consider();
            return;
        }
        let su = s as usize;
        if strum != Strum::Ringing || self.power {
            self.frets[su] = -1;
            self.place(s - 1, if strum == Strum::Before { Strum::Before } else { Strum::After });
        }
        if strum == Strum::After {
            return;
        }
        for f in 0..=self.low + 3 {
            if f > 0 && f < self.low {
                continue;
            }
            let pc = mod12(self.tuning[su] + f);
            if if strum == Strum::Before { pc != self.bass } else { !self.allowed.contains(&pc) } {
                continue;
            }
            self.frets[su] = f;
            self.place(s - 1, Strum::Ringing);
        }
    }

    fn consider(&mut self) {
        let frets = &self.frets;
        let playing = frets.iter().filter(|f| **f >= 0).count();
        // a power chord is two or three strings; more is a riff, not a chord.
        if playing < self.min_sounding || (self.power && playing > 3) {
            return;
        }
        let pcs: HashSet<i32> =
            (0..frets.len()).filter(|&s| frets[s] >= 0).map(|s| mod12(self.tuning[s] + frets[s])).collect();
        if !self.required.iter().all(|n| pcs.contains(n)) {
            return;
        }
        let Some((fingers, barre)) = fingering(frets) else { return };
        let used: HashSet<i32> = fingers.iter().copied().filter(|f| *f > 0).collect();
        let max = *frets.iter().max().unwrap();
        // open strings belong to chords held near the nut; with a stretch to the fourth fret they make odd shapes
        // nobody reaches for first.
        let stretched = frets.contains(&0) && max >= 4;
        let score = 2.0 * playing as f64 - 1.5 * max as f64 - 0.5 * used.len() as f64
            - if pcs.contains(&self.fifth) { 0.0 } else { 1.0 }
            - if stretched { 1.5 } else { 0.0 };
        if score > self.best_score {
            self.best_score = score;
            self.best = Some(ChordShape { frets: frets.clone(), fingers, barre_fret: barre });
        }
    }
}

fn search(notes: &[i32], bass: i32, tuning: &[i32]) -> Option<ChordShape> {
    let count = tuning.len();
    if count == 0 {
        return None;
    }
    let power = notes.len() == 2;
    // the fifth can be left out of a chord of four notes or more, as guitarists do.
    let fifth = mod12(notes[0] + 7);
    let mut required: Vec<i32> = Vec::new();
    for &n in notes {
        if !(notes.len() >= 4 && n == fifth) && !required.contains(&n) {
            required.push(n);
        }
    }
    let mut allowed: HashSet<i32> = notes.iter().copied().collect();
    allowed.insert(bass);
    let mut search = Search {
        tuning,
        power,
        bass,
        fifth,
        required,
        allowed,
        min_sounding: if power { 2 } else { count.min(4) },
        low: 1,
        frets: vec![0; count],
        best: None,
        best_score: f64::MIN,
    };
    // a hand spans four frets: the window starts at `low`, open strings ring under any window.
    for low in 1..=12 {
        search.low = low;
        search.place(count as isize - 1, Strum::Before);
    }
    search.best
}

// fingers by fret, then from the bass up, as chord books number them. When four fingers do not reach, the index
// bars the lowest fret, which needs two notes there and no open string ringing above them. None when even that
// leaves a note without a finger.
fn fingering(frets: &[i32]) -> Option<(Vec<i32>, i32)> {
    let mut fingers = vec![0; frets.len()];
    let pressed: Vec<usize> = (0..frets.len()).filter(|&s| frets[s] > 0).collect();
    if pressed.is_empty() {
        return Some((fingers, 0));
    }
    let lowest = pressed.iter().map(|&s| frets[s]).min().unwrap();
    let at_lowest: Vec<usize> = pressed.iter().copied().filter(|&s| frets[s] == lowest).collect();
    let bassmost = *at_lowest.iter().max().unwrap();
    let barre = if pressed.len() > 4 && at_lowest.len() >= 2 && !(0..bassmost).any(|s| frets[s] == 0) { lowest } else { 0 };

    let mut next = 1;
    if barre > 0 {
        for &s in &at_lowest {
            fingers[s] = 1;
        }
        next = 2;
    }
    let mut rest: Vec<usize> = pressed.iter().copied().filter(|&s| fingers[s] == 0).collect();
    rest.sort_by(|&a, &b| frets[a].cmp(&frets[b]).then(b.cmp(&a)));
    for s in rest {
        if next > 4 {
            return None;
        }
        fingers[s] = next;
        next += 1;
    }
    Some((fingers, barre))
}

#[cfg(test)]
mod tests {
    use super::*;

    // shapes from their names, written from the low string up as chord books do; fingers after the slash.
    pub fn written(shape: &ChordShape) -> String {
        let frets: String = shape.frets.iter().rev().map(|f| if *f < 0 { "x".into() } else { f.to_string() }).collect();
        let fingers: String = shape
            .fingers
            .iter()
            .rev()
            .zip(shape.frets.iter().rev())
            .map(|(g, f)| if *f < 0 { "x".into() } else { g.to_string() })
            .collect();
        format!("{frets}/{fingers}")
    }

    #[test]
    fn common_shapes() {
        let standard = [64, 59, 55, 50, 45, 40];
        for (name, want) in [
            ("C", "x32010/x32010"),
            ("G", "320003/210003"),
            ("D", "xx0232/xx0132"),
            ("A", "x02220/x01230"),
            ("E", "022100/023100"),
            ("Am", "x02210/x02310"),
            ("Em", "022000/012000"),
            ("Dm", "xx0231/xx0231"),
            ("F", "133211/134211"),
            ("Bm", "x24432/x13421"),
            ("E7", "020100/020100"),
            ("Am7", "x02010/x02010"),
            ("B", "x24442/x12341"),
            ("D/F#", "200232/100243"),
            ("E5", "022xxx/012xxx"),
        ] {
            let got = shape(name, &standard).map(|s| written(&s)).unwrap_or("none".into());
            assert_eq!(got, want, "{name}");
        }
    }
}

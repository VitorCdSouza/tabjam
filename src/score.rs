//! The song as the app draws and plays it, built from songsterr's per-track JSON: a port of the earlier .NET
//! version's ScoreBuilder, itself a port of the web version's lib/songsterr.ts. Every number is read leniently:
//! songsterr writes drum "strings" as halves (3.5) and some marks as their details instead of true.

use serde_json::Value;

use crate::songsterr::{DRUMS_INSTRUMENT_ID, LoadedSong};

pub struct Score {
    pub title: String,
    pub artist: String,
    pub master_bars: Vec<MasterBar>,
    pub tracks: Vec<Track>,
}

#[derive(Clone, Default)]
pub struct MasterBar {
    pub num: u32,
    pub den: u32,
    pub section: Option<String>,
    pub repeat_start: bool,
    // how many times the repeat this bar closes plays; 0 when it closes none.
    pub repeat_count: u32,
    // bit n set: the bar plays on pass n + 1 of its repeat.
    pub alternate_endings: u32,
    pub double_bar: bool,
    // in quarter notes per minute, from the bar's start.
    pub tempo: Option<f64>,
}

impl MasterBar {
    pub fn ticks(&self) -> f64 {
        QUARTER_TICKS * 4.0 * self.num as f64 / self.den.max(1) as f64
    }
}

pub const QUARTER_TICKS: f64 = 960.0;

pub struct Track {
    pub name: String,
    pub program: u8,
    pub channel: u8,
    // 0 to 1, songsterr's own scale.
    pub volume: f64,
    // -1 (left) to 1.
    pub balance: f64,
    pub is_drums: bool,
    pub is_vocal: bool,
    // MIDI notes, the highest string first, as songsterr lists them.
    pub tuning: Vec<i32>,
    pub capo: i32,
    pub bars: Vec<Bar>,
}

impl Track {
    pub fn strings(&self) -> usize {
        self.tuning.len()
    }
}

#[derive(Clone, Default)]
pub struct Bar {
    pub voices: Vec<Voice>,
}

#[derive(Clone, Default)]
pub struct Voice {
    pub beats: Vec<Beat>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Grace {
    BeforeBeat,
    OnBeat,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stroke {
    Up,
    Down,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Brush {
    BrushUp,
    BrushDown,
    ArpeggioUp,
    ArpeggioDown,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct BendPoint {
    // 0 to 60 along the note, as Guitar Pro counts.
    pub position: f64,
    // semitones.
    pub semis: f64,
}

#[derive(Clone, Default)]
pub struct Beat {
    // 1 whole, 2 half, 4 quarter … 128.
    pub duration: u32,
    pub dots: u32,
    pub tuplet: Option<(u32, u32)>,
    pub rest: bool,
    // a placeholder in a bar the voice does not use.
    pub empty: bool,
    pub notes: Vec<Note>,
    pub text: Option<String>,
    pub chord: Option<String>,
    pub grace: Option<Grace>,
    pub pick_stroke: Option<Stroke>,
    pub brush: Option<Brush>,
    pub tremolo: bool,
    pub palm_mute: bool,
    pub let_ring: bool,
    // ppp = 0 … fff = 7.
    pub dynamics: u8,
    pub whammy_vibrato: Option<bool>,
    pub whammy: Vec<BendPoint>,
}

impl Beat {
    // ticks the beat takes in its voice; a grace note takes none of the bar's time.
    pub fn ticks(&self) -> f64 {
        if self.grace.is_some() {
            return 0.0;
        }
        self.played_ticks()
    }

    pub fn played_ticks(&self) -> f64 {
        let mut t = QUARTER_TICKS * 4.0 / self.duration.max(1) as f64;
        t *= match self.dots {
            0 => 1.0,
            1 => 1.5,
            2 => 1.75,
            _ => 1.875,
        };
        if let Some((n, d)) = self.tuplet {
            t *= d as f64 / n.max(1) as f64;
        }
        t
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Slide {
    Shift,
    Legato,
    OutDown,
    OutUp,
    InFromBelow,
    InFromAbove,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Harmonic {
    Natural(f64),
    Artificial(f64),
}

#[derive(Clone, Default)]
pub struct Note {
    // 0 is the highest string, as songsterr counts.
    pub string: usize,
    pub fret: i32,
    // drum tracks: the GP articulation played, and its place on the staff in half gaps down from the top line
    // (songsterr's "string" there, in gaps, with halves for the spaces).
    pub articulation: Option<i32>,
    pub staff_step: Option<i32>,
    pub tie: bool,
    pub dead: bool,
    pub ghost: bool,
    pub staccato: bool,
    // 1 accent, 2 heavy accent.
    pub accent: u8,
    pub hammer: bool,
    pub slide: Option<Slide>,
    pub harmonic: Option<Harmonic>,
    pub bend: Vec<BendPoint>,
    pub vibrato: Option<bool>,
    // a fret that fell below the capo after shifting.
    pub out_of_reach: bool,
}

// capo on guitar tracks makes tab numbers relative to it (None keeps the song's own, as songsterr shows it);
// transpose moves every note along its string.
#[derive(Clone, Copy, Default)]
pub struct BuildOptions {
    pub capo: Option<i32>,
    pub transpose: i32,
}

pub fn is_guitar(instrument: &str) -> bool {
    let i = instrument.to_lowercase();
    i.contains("guitar") && !i.contains("bass")
}

fn f(v: &Value, key: &str) -> Option<f64> {
    match v.get(key)? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

// a mark songsterr writes as true, or on some files as its details ("tremolo": [1, 32]); either way it is there.
fn flag(v: &Value, key: &str) -> bool {
    match v.get(key) {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0) != 0.0,
        Some(_) => true,
    }
}

fn s<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key)?.as_str()
}

fn arr<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

fn text(v: &Value, key: &str) -> Option<String> {
    s(v.get(key)?, "text").filter(|t| !t.is_empty()).map(str::to_owned)
}

fn dynamics(velocity: &str) -> Option<u8> {
    ["ppp", "pp", "p", "mp", "mf", "f", "ff", "fff"].iter().position(|d| *d == velocity).map(|i| i as u8)
}

fn default_tuning(strings: usize) -> Vec<i32> {
    match strings {
        7 => vec![64, 59, 55, 50, 45, 40, 35],
        5 => vec![43, 38, 33, 28, 23],
        4 => vec![43, 38, 33, 28],
        _ => vec![64, 59, 55, 50, 45, 40],
    }
}

// songsterr bend tones are in hundredths of a whole step.
fn bend_points(v: Option<&Value>) -> Vec<BendPoint> {
    let Some(v) = v else { return vec![] };
    arr(v, "points")
        .iter()
        .map(|p| BendPoint { position: f(p, "position").unwrap_or(0.0), semis: f(p, "tone").unwrap_or(0.0) / 50.0 })
        .collect()
}

pub fn build(song: &LoadedSong, options: BuildOptions) -> Score {
    let reference = song.parts.iter().max_by_key(|p| arr(p, "measures").len());
    let master_bars = reference.map(master_bars_of).unwrap_or_default();
    let tracks = song
        .parts
        .iter()
        .enumerate()
        .map(|(i, part)| {
            let meta = song.meta.tracks.get(i);
            build_track(part, meta.map(|m| m.name.as_str()), meta.is_some_and(|m| m.is_vocal_track), i, master_bars.len(), options)
        })
        .collect();
    Score { title: song.meta.title.clone(), artist: song.meta.artist.clone(), master_bars, tracks }
}

fn master_bars_of(part: &Value) -> Vec<MasterBar> {
    let (mut num, mut den) = (4, 4);
    let tempos = part.get("automations").map(|a| arr(a, "tempo")).unwrap_or(&[]);
    let mut bars: Vec<MasterBar> = arr(part, "measures")
        .iter()
        .enumerate()
        .map(|(index, m)| {
            if let [n, d] = arr(m, "signature") {
                num = n.as_f64().unwrap_or(4.0) as u32;
                den = d.as_f64().unwrap_or(4.0) as u32;
            }
            let alternate_endings = arr(m, "alternateEnding")
                .iter()
                .filter_map(Value::as_f64)
                .filter(|e| *e >= 1.0)
                .fold(0, |flags, e| flags | 1 << (e as u32 - 1));
            // the beat songsterr counts the tempo in: 8 an eighth, 4 a quarter, 2 a half.
            let tempo = tempos
                .iter()
                .find(|t| f(t, "measure") == Some(index as f64))
                .and_then(|t| Some(f(t, "bpm")? * 4.0 / f(t, "type").filter(|t| *t > 0.0).unwrap_or(4.0)));
            MasterBar {
                num,
                den,
                section: text(m, "marker"),
                repeat_start: flag(m, "repeatStart"),
                repeat_count: f(m, "repeat").filter(|r| *r > 0.0).map(|r| r as u32).unwrap_or(0),
                alternate_endings,
                double_bar: flag(m, "doubleBarline"),
                tempo,
            }
        })
        .collect();
    if let Some(first) = bars.first_mut()
        && first.tempo.is_none()
    {
        first.tempo = Some(120.0);
    }
    bars
}

fn build_track(part: &Value, name: Option<&str>, is_vocal: bool, index: usize, bar_count: usize, options: BuildOptions) -> Track {
    let instrument = s(part, "instrument").unwrap_or("").to_owned();
    let instrument_id = f(part, "instrumentId").unwrap_or(0.0) as i64;
    let is_drums = instrument_id == DRUMS_INSTRUMENT_ID;
    // one channel per track so muting a track never silences another; 9 is percussion.
    const FREE: [u8; 15] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 11, 12, 13, 14, 15];
    let channel = if is_drums { 9 } else { FREE[index % FREE.len()] };

    let mut tuning: Vec<i32> = arr(part, "tuning").iter().filter_map(Value::as_f64).map(|t| t as i32).collect();
    if tuning.is_empty() && !is_drums {
        tuning = default_tuning(f(part, "strings").unwrap_or(6.0) as usize);
    }
    let own_capo = f(part, "capo").unwrap_or(0.0) as i32;
    let capo = if is_drums { 0 } else if is_guitar(&instrument) { options.capo.unwrap_or(own_capo) } else { 0 };
    // songsterr frets are already relative to the song's own capo; ours shifts them further.
    let fret_shift = if is_drums { 0 } else { options.transpose + own_capo - capo };
    let strings = tuning.len();

    let measures = arr(part, "measures");
    let mut dyn_now = 5u8;
    let mut bars = Vec::with_capacity(bar_count);
    for i in 0..bar_count {
        let voices = measures.get(i).map(|m| arr(m, "voices")).unwrap_or(&[]);
        let mut bar = Bar::default();
        for sv in voices {
            let beats = arr(sv, "beats");
            let voice = Voice {
                beats: beats.iter().map(|sb| build_beat(sb, is_drums, strings, fret_shift, &mut dyn_now)).collect(),
            };
            bar.voices.push(voice);
        }
        if bar.voices.iter().all(|v| v.beats.is_empty()) {
            bar.voices = vec![Voice { beats: vec![Beat { duration: 1, empty: true, rest: true, ..Default::default() }] }];
        }
        bars.push(bar);
    }

    let name = name.filter(|n| !n.is_empty()).or_else(|| s(part, "name")).unwrap_or(&instrument).to_owned();
    Track {
        name,
        program: if is_drums { 0 } else { instrument_id.clamp(0, 127) as u8 },
        channel,
        volume: f(part, "volume").unwrap_or(1.0),
        balance: f(part, "balance").unwrap_or(0.0),
        is_drums,
        is_vocal,
        tuning,
        capo,
        bars,
    }
}

fn build_beat(sb: &Value, is_drums: bool, strings: usize, fret_shift: i32, dyn_now: &mut u8) -> Beat {
    let duration = match f(sb, "type").unwrap_or(4.0) as u32 {
        d @ (1 | 2 | 4 | 8 | 16 | 32 | 64 | 128) => d,
        _ => 4,
    };
    let dots = f(sb, "dots").map(|d| d as u32).unwrap_or(if flag(sb, "dotted") { 1 } else { 0 });
    // a tuplet of n fits in the largest power of two below n (3:2, 5:4, 6:4, 7:4, 9:8).
    let tuplet = f(sb, "tuplet").filter(|t| *t > 1.0).map(|t| {
        let n = t as u32;
        (n, 1 << (31 - (n - 1).leading_zeros()))
    });
    if let Some(d) = s(sb, "velocity").and_then(dynamics) {
        *dyn_now = d;
    }
    let notes_json = arr(sb, "notes");
    let direction = |key: &str| sb.get(key).filter(|v| !v.is_null()).map(|v| s(v, "direction") == Some("up"));
    let mut brush = match direction("brushStroke") {
        Some(true) => Some(Brush::BrushUp),
        Some(false) => Some(Brush::BrushDown),
        None if f(sb, "upStroke").is_some_and(|u| u > 0.0) => Some(Brush::BrushUp),
        None => None,
    };
    if let Some(up) = direction("arpeggio") {
        brush = Some(if up { Brush::ArpeggioUp } else { Brush::ArpeggioDown });
    }

    let mut beat = Beat {
        duration,
        dots,
        tuplet,
        rest: flag(sb, "rest"),
        text: text(sb, "text"),
        chord: if is_drums { None } else { text(sb, "chord") },
        grace: s(sb, "graceNote").map(|g| if g == "onBeat" { Grace::OnBeat } else { Grace::BeforeBeat }),
        pick_stroke: s(sb, "pickStroke").map(|p| if p == "up" { Stroke::Up } else { Stroke::Down }),
        brush,
        tremolo: flag(sb, "tremolo") || notes_json.iter().any(|n| flag(n, "tremolo")),
        palm_mute: flag(sb, "palmMute"),
        let_ring: flag(sb, "letRing"),
        dynamics: *dyn_now,
        whammy_vibrato: s(sb, "vibratoWithTremoloBar").map(|v| v == "wide"),
        whammy: bend_points(sb.get("tremoloBar")),
        ..Default::default()
    };
    if beat.rest {
        return beat;
    }
    for sn in notes_json {
        if flag(sn, "rest") {
            continue;
        }
        let Some(fret) = f(sn, "fret") else { continue };
        let note = if is_drums { drum_note(sn, fret) } else { string_note(sn, fret, strings, fret_shift) };
        if let Some(note) = note {
            beat.notes.push(note);
        }
    }
    if beat.notes.is_empty() && notes_json.iter().all(|n| flag(n, "rest") || n.get("fret").is_none()) {
        beat.rest = true;
    }
    beat
}

fn accent(sn: &Value) -> u8 {
    match f(sn, "accentuated") {
        Some(a) if a >= 2.0 => 2,
        Some(a) if a > 0.0 => 1,
        _ => 0,
    }
}

fn drum_note(sn: &Value, articulation: f64) -> Option<Note> {
    // songsterr's "fret" on drum tracks is the articulation (MIDI-like) number.
    let articulation = articulation as i32;
    drum_key(articulation)?;
    Some(Note {
        articulation: Some(articulation),
        string: f(sn, "string").unwrap_or(0.0).max(0.0) as usize,
        staff_step: f(sn, "string").map(|g| (g * 2.0).round() as i32),
        ghost: flag(sn, "ghost"),
        accent: accent(sn),
        ..Default::default()
    })
}

// the General MIDI drum a Guitar Pro articulation sounds as: GM numbers sound as themselves, GP's own ones (91 and
// up, as alphaTab's PercussionMapper names them) as the drum they are a way of playing.
pub fn drum_key(articulation: i32) -> Option<u8> {
    let key = match articulation {
        27..=87 => articulation,
        91 => 38,
        92 => 46,
        93 | 94 => 51,
        95 => 55,
        96 => 52,
        97 => 49,
        98 => 57,
        99..=103 => 56,
        104 | 105 => 60,
        106 | 107 => 61,
        108 | 109 => 64,
        110 => 63,
        111..=113 => 54,
        114 => 36,
        115 | 116 => 49,
        _ => return None,
    };
    Some(key as u8)
}

fn string_note(sn: &Value, fret: f64, strings: usize, fret_shift: i32) -> Option<Note> {
    let string = f(sn, "string")?;
    if string < 0.0 || string as usize >= strings {
        return None;
    }
    let fret = fret as i32 + fret_shift;
    let slide = match s(sn, "slide") {
        Some("shift") => Some(Slide::Shift),
        Some("legato") => Some(Slide::Legato),
        Some("downwards") => Some(Slide::OutDown),
        Some("upwards") => Some(Slide::OutUp),
        Some("below") => Some(Slide::InFromBelow),
        Some("above") => Some(Slide::InFromAbove),
        _ => None,
    };
    let harmonic = s(sn, "harmonic").map(|h| {
        let at = f(sn, "harmonicFret").map(|h| h + fret_shift as f64).unwrap_or(fret as f64);
        if h == "natural" { Harmonic::Natural(at) } else { Harmonic::Artificial(at) }
    });
    Some(Note {
        string: string as usize,
        fret,
        out_of_reach: fret < 0,
        tie: flag(sn, "tie"),
        dead: flag(sn, "dead"),
        ghost: flag(sn, "ghost"),
        staccato: flag(sn, "staccato"),
        accent: accent(sn),
        hammer: flag(sn, "hp"),
        slide,
        harmonic,
        bend: bend_points(sn.get("bend")),
        vibrato: s(sn, "leftHandVibrato").map(|v| v == "wide"),
        ..Default::default()
    })
}

impl Note {
    // the pitch sounded, with the capo.
    pub fn midi(&self, track: &Track) -> i32 {
        if let Some(a) = self.articulation {
            return drum_key(a).map(i32::from).unwrap_or(38);
        }
        let open = track.tuning.get(self.string).copied().unwrap_or(40) + track.capo;
        match self.harmonic {
            Some(Harmonic::Natural(at)) => open + natural_harmonic(at),
            Some(Harmonic::Artificial(_)) => open + self.fret + 12,
            None => open + self.fret,
        }
    }
}

// the overtone a natural harmonic at that fret sounds, in semitones over the open string.
fn natural_harmonic(fret: f64) -> i32 {
    let f = (fret * 10.0).round() as i32;
    match f {
        120 | 240 => 12 * (f / 120),
        70 | 190 => 19,
        50 => 24,
        40 | 90 | 160 | 280 => 28,
        32 | 33 | 150 => 31,
        27 => 34,
        _ => fret.round() as i32,
    }
}

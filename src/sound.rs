//! What the song plays (docs/ui-handoff-som.md): its source — the user's recording of the song, the tab's MIDI or
//! the click alone — the parts taken out of it, and the volumes. Each song keeps its own settings, in
//! $XDG_STATE_HOME/tabjam/sound.json by songsterr id, so a song opened again sounds as it was left; the click's accent
//! and subdivision hold for every song and live in the tabs' session.
//!
//! A song is open in one tab at most (`App::open_song` brings the open one to the front), so "per tab" and "per song"
//! are the same thing here.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::state::{load_json, save_json, state_path};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum SoundSource {
    /// The recording of the song, from a file of the user's, with its instruments separated.
    Original,
    /// The tab's MIDI, synthesized.
    #[default]
    Midi,
    /// The click alone, on the tab's tempo map.
    ClickOnly,
}

impl SoundSource {
    pub const ALL: [SoundSource; 3] = [SoundSource::Original, SoundSource::Midi, SoundSource::ClickOnly];

    pub fn label(self) -> &'static str {
        match self {
            SoundSource::Original => "Original",
            SoundSource::Midi => "Tab (MIDI)",
            SoundSource::ClickOnly => "Só metrônomo",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            SoundSource::Original => "A gravação da música. A IA separa os instrumentos para você tirar o seu.",
            SoundSource::Midi => "Som sintetizado a partir das faixas da tab.",
            SoundSource::ClickOnly => "Só o clique, seguindo o andamento e as mudanças de tempo da tab.",
        }
    }

    /// Shift+S: Original, Tab (MIDI), Só metrônomo, and round again.
    pub fn next(self) -> SoundSource {
        match self {
            SoundSource::Original => SoundSource::Midi,
            SoundSource::Midi => SoundSource::ClickOnly,
            SoundSource::ClickOnly => SoundSource::Original,
        }
    }
}

/// The parts the separator hands back, in the order the popover lists them.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
pub enum Stem {
    Guitar,
    Bass,
    Drums,
    Vocals,
    Keys,
    Other,
}

impl Stem {
    pub const ALL: [Stem; 6] = [Stem::Guitar, Stem::Bass, Stem::Drums, Stem::Vocals, Stem::Keys, Stem::Other];

    pub fn label(self) -> &'static str {
        match self {
            Stem::Guitar => "Guitarra",
            Stem::Bass => "Baixo",
            Stem::Drums => "Bateria",
            Stem::Vocals => "Voz",
            Stem::Keys => "Teclado",
            Stem::Other => "Outros",
        }
    }

    /// The name of the part's file in the separation's cache, and of the source in Demucs' htdemucs_6s.
    pub fn file(self) -> &'static str {
        match self {
            Stem::Guitar => "guitar",
            Stem::Bass => "bass",
            Stem::Drums => "drums",
            Stem::Vocals => "vocals",
            Stem::Keys => "piano",
            Stem::Other => "other",
        }
    }

    /// The part of the recording a track of the tab plays, from its short code (`song_strip::track_codes`): any
    /// guitar is the guitar, the bass the bass, and so on; what the separator has no part for is "Outros".
    pub fn of_code(code: &str) -> Stem {
        let base = code.trim_end_matches(|c: char| c.is_ascii_digit());
        match base {
            "G" => Stem::Guitar,
            "B" => Stem::Bass,
            "BAT" => Stem::Drums,
            "VOZ" => Stem::Vocals,
            "TEC" => Stem::Keys,
            _ => Stem::Other,
        }
    }
}

/// A track's name in the popover's list, from its short code: "Guitarra 1", "Baixo", "Bateria"…; `None` when the code
/// is one of the made-up ones, and the track's own name reads better.
pub fn code_label(code: &str) -> Option<String> {
    let base = code.trim_end_matches(|c: char| c.is_ascii_digit());
    let n = &code[base.len()..];
    let name = match base {
        "G" => "Guitarra",
        "B" => "Baixo",
        "BAT" => "Bateria",
        "VOZ" => "Voz",
        "TEC" => "Teclado",
        "CRD" => "Cordas",
        "SOP" => "Sopro",
        _ => return None,
    };
    Some(if n.is_empty() { name.to_owned() } else { format!("{name} {n}") })
}

/// One song's sound.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SoundSettings {
    pub source: SoundSource,
    /// The user's file for the Original source, or the audio downloaded from YouTube.
    pub audio_file: Option<PathBuf>,
    /// The YouTube video `audio_file` came from, as (id, title).
    pub video: Option<(String, String)>,
    /// The file the sync was last found for on its own (`crate::audio::align`); another file finds it again.
    pub sync_found_for: Option<PathBuf>,
    /// Where each moment of the tab falls in the recording, as found on its own: (tab ms, recording ms) every half
    /// second. Empty when not found; then the recording plays at the tab's time.
    pub sync_map: Vec<(i32, i32)>,
    /// How much later the recording sounds than the tab (or than `sync_map`), in ms (steps of 10).
    pub sync_offset_ms: i32,
    /// The parts taken out of the recording.
    pub removed_stems: BTreeSet<Stem>,
    /// The tab's tracks taken out of the MIDI, by index.
    pub removed_tracks: BTreeSet<usize>,
    /// Take out the part of the track picked to play, and give back the one before.
    pub auto_remove_mine: bool,
    pub music_volume: f32,
    /// The click over the music (Original and MIDI).
    pub click_volume: f32,
    /// The click as the only sound.
    pub click_only_volume: f32,
    /// The click over the music (the M button).
    pub click_over_music: bool,
    /// The defaults that need the song (its vocal tracks out, the picked track out) were applied once; they are not
    /// applied again over what the user changed since.
    pub tracks_ready: bool,
    /// The song's recording was looked for on YouTube on its own once (`crate::audio::youtube::best_match`); it is not
    /// looked for again, whatever came of it.
    pub fetched: bool,
}

impl Default for SoundSettings {
    fn default() -> Self {
        SoundSettings {
            source: SoundSource::Midi,
            audio_file: None,
            video: None,
            sync_found_for: None,
            sync_map: Vec::new(),
            sync_offset_ms: 0,
            removed_stems: BTreeSet::new(),
            removed_tracks: BTreeSet::new(),
            auto_remove_mine: true,
            music_volume: 0.85,
            click_volume: 0.60,
            click_only_volume: 0.80,
            click_over_music: false,
            tracks_ready: false,
            fetched: false,
        }
    }
}

impl SoundSettings {
    /// Whether the click sounds: over the music when M is on, always with the click alone.
    pub fn clicking(&self) -> bool {
        self.source == SoundSource::ClickOnly || self.click_over_music
    }

    /// The click's volume for the source playing.
    pub fn click_gain(&self) -> f32 {
        if self.source == SoundSource::ClickOnly { self.click_only_volume } else { self.click_volume }
    }

    /// The first time the song is in: vocal tracks out (songsterr's vocals come as sax or clarinet melodies), and
    /// the picked track out when the rule is on. `vocal` and `stems` are per track.
    pub fn prepare(&mut self, vocal: &[bool], stems: &[Stem], picked: usize) {
        if !self.tracks_ready {
            self.tracks_ready = true;
            self.removed_tracks.extend(vocal.iter().enumerate().filter(|v| *v.1).map(|v| v.0));
            if self.auto_remove_mine {
                self.take_out(stems, picked);
            }
        }
        self.removed_tracks.retain(|t| *t < stems.len());
    }

    /// The picked track changed: with the rule on, the new one's part leaves the sound and the old one's comes back.
    /// A switch moved by hand does not turn the rule off; the next change applies it again.
    pub fn track_changed(&mut self, stems: &[Stem], old: usize, new: usize) {
        if !self.auto_remove_mine || old == new {
            return;
        }
        self.removed_tracks.remove(&old);
        if let Some(s) = stems.get(old) {
            self.removed_stems.remove(s);
        }
        self.take_out(stems, new);
    }

    fn take_out(&mut self, stems: &[Stem], track: usize) {
        if track < stems.len() {
            self.removed_tracks.insert(track);
            self.removed_stems.insert(stems[track]);
        }
    }

    /// The line under the source on the Sound button: what is out, or the click's tempo.
    pub fn summary(&self, track_names: &[String], bpm: Option<f64>) -> String {
        match self.source {
            SoundSource::ClickOnly => match bpm {
                Some(b) => format!("{} bpm, segue a tab", b.round()),
                None => "segue a tab".into(),
            },
            SoundSource::Original => sans(self.removed_stems.iter().map(|s| s.label().to_lowercase()).collect()),
            SoundSource::Midi => {
                sans(self.removed_tracks.iter().filter_map(|t| track_names.get(*t)).map(|n| lower_first(n)).collect())
            }
        }
    }
}

// "sem guitarra", "sem guitarra e baixo", "sem guitarra, baixo e voz"; "tudo no som" when nothing is out.
fn sans(names: Vec<String>) -> String {
    match names.len() {
        0 => "tudo no som".into(),
        1 => format!("sem {}", names[0]),
        n => format!("sem {} e {}", names[..n - 1].join(", "), names[n - 1]),
    }
}

fn lower_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_lowercase().chain(c).collect(),
        None => String::new(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum ClickSubdivision {
    #[default]
    Beat,
    Eighth,
}

/// The click, for every song.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ClickSettings {
    pub accent_downbeat: bool,
    pub subdivision: ClickSubdivision,
}

impl Default for ClickSettings {
    fn default() -> Self {
        ClickSettings { accent_downbeat: true, subdivision: ClickSubdivision::Beat }
    }
}

/// Every song's sound settings, by songsterr id.
pub struct SoundStore {
    songs: BTreeMap<String, SoundSettings>,
}

impl SoundStore {
    fn path() -> PathBuf {
        state_path("sound.json")
    }

    pub fn load() -> SoundStore {
        SoundStore { songs: load_json(&Self::path()).unwrap_or_default() }
    }

    pub fn get(&self, song_id: i64) -> SoundSettings {
        self.songs.get(&song_id.to_string()).cloned().unwrap_or_default()
    }

    pub fn put(&mut self, song_id: i64, settings: &SoundSettings) {
        let key = song_id.to_string();
        if self.songs.get(&key) == Some(settings) {
            return;
        }
        self.songs.insert(key, settings.clone());
        save_json(&Self::path(), &self.songs);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stems_of_track_codes() {
        assert_eq!(Stem::of_code("G1"), Stem::Guitar);
        assert_eq!(Stem::of_code("G2"), Stem::Guitar);
        assert_eq!(Stem::of_code("B"), Stem::Bass);
        assert_eq!(Stem::of_code("BAT"), Stem::Drums);
        assert_eq!(Stem::of_code("VOZ2"), Stem::Vocals);
        assert_eq!(Stem::of_code("TEC"), Stem::Keys);
        assert_eq!(Stem::of_code("SOP"), Stem::Other);
        assert_eq!(code_label("G2").as_deref(), Some("Guitarra 2"));
        assert_eq!(code_label("BAT").as_deref(), Some("Bateria"));
        assert_eq!(code_label("XYZ"), None);
    }

    // the first load takes the vocals and the picked track out; a track change gives the old one back.
    #[test]
    fn picked_track_leaves_the_sound() {
        let stems = [Stem::Guitar, Stem::Guitar, Stem::Bass, Stem::Vocals];
        let vocal = [false, false, false, true];
        let mut s = SoundSettings::default();
        s.prepare(&vocal, &stems, 0);
        assert_eq!(s.removed_tracks, BTreeSet::from([0, 3]));
        assert_eq!(s.removed_stems, BTreeSet::from([Stem::Guitar]));
        s.track_changed(&stems, 0, 2);
        assert_eq!(s.removed_tracks, BTreeSet::from([2, 3]));
        assert_eq!(s.removed_stems, BTreeSet::from([Stem::Bass]));
        // what the user turned back on stays on until the next change; prepare does not run twice.
        s.removed_tracks.remove(&3);
        s.prepare(&vocal, &stems, 2);
        assert!(!s.removed_tracks.contains(&3));
        // with the rule off, nothing moves.
        s.auto_remove_mine = false;
        s.track_changed(&stems, 2, 0);
        assert_eq!(s.removed_tracks, BTreeSet::from([2]));
    }

    #[test]
    fn summaries() {
        let names = vec!["Guitarra 1".to_owned(), "Baixo".to_owned()];
        let mut s = SoundSettings::default();
        assert_eq!(s.summary(&names, None), "tudo no som");
        s.removed_tracks.insert(0);
        assert_eq!(s.summary(&names, None), "sem guitarra 1");
        s.removed_tracks.insert(1);
        assert_eq!(s.summary(&names, None), "sem guitarra 1 e baixo");
        s.source = SoundSource::Original;
        s.removed_stems = BTreeSet::from([Stem::Guitar, Stem::Bass, Stem::Vocals]);
        assert_eq!(s.summary(&names, None), "sem guitarra, baixo e voz");
        s.source = SoundSource::ClickOnly;
        assert_eq!(s.summary(&names, Some(90.0)), "90 bpm, segue a tab");
    }
}

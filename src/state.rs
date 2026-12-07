//! What TabJam remembers between runs: the session, the recent songs, the track last picked per song and the tab's zoom, all in
//! $XDG_STATE_HOME/tabjam, in the same files and shapes the earlier .NET version wrote, so its state carries over.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde::de::DeserializeOwned;

use crate::songsterr::SearchSong;
use crate::sound::ClickSettings;

fn env_dir(var: &str) -> Option<PathBuf> {
    std::env::var_os(var).filter(|x| !x.is_empty()).map(PathBuf::from)
}

// Windows names the user's folder USERPROFILE and seldom sets HOME.
pub fn home() -> PathBuf {
    env_dir("HOME").or_else(|| env_dir("USERPROFILE")).unwrap_or_else(|| PathBuf::from("/"))
}

// TabJam's folder of one kind: under the XDG variable when it is set; otherwise in ~/.local/... on Linux and in
// %LOCALAPPDATA%\TabJam\<kind> on Windows, which has no XDG folders.
fn app_dir(var: &str, fallback: &[&str], kind: &str) -> PathBuf {
    if let Some(dir) = env_dir(var) {
        return dir.join("tabjam");
    }
    if cfg!(windows)
        && let Some(local) = env_dir("LOCALAPPDATA")
    {
        return local.join("TabJam").join(kind);
    }
    fallback.iter().fold(home(), |p, part| p.join(part)).join("tabjam")
}

pub fn state_path(file: &str) -> PathBuf {
    app_dir("XDG_STATE_HOME", &[".local", "state"], "state").join(file)
}

pub fn cache_dir() -> PathBuf {
    app_dir("XDG_CACHE_HOME", &[".cache"], "cache")
}

pub fn data_dir() -> PathBuf {
    app_dir("XDG_DATA_HOME", &[".local", "share"], "data")
}

// a missing or broken file reads as nothing, never an error at startup.
pub fn load_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

// written beside and moved over, so a crash mid-write leaves the previous file intact; losing it is not worth
// interrupting the user over.
pub fn save_json<T: Serialize>(path: &Path, value: &T) {
    let _ = write_atomic(path, &serde_json::to_vec(value).unwrap_or_default());
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

/// The song, track and view ("following" or not) open when TabJam last ran, so the next start opens them again.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub song_id: i64,
    pub track: usize,
    #[serde(default)]
    pub following: bool,
}

impl Session {
    pub fn load() -> Option<Session> {
        load_json(&state_path("session.json"))
    }

    pub fn save(&self) {
        save_json(&state_path("session.json"), self);
    }
}

/// Every song tab open when TabJam last ran, each where it stood, and the one in front (docs/ui-handoff.md §4.1),
/// with the settings that hold for all of them.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TabsSession {
    pub tabs: Vec<SavedTab>,
    pub active: usize,
    pub following: bool,
    pub metronome: bool,
    pub count_in: Option<bool>,
    pub click: ClickSettings,
    /// The correction to the output's measured latency, in ms, for the device it plays on.
    pub output_fix_ms: i32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SavedTab {
    pub song_id: i64,
    pub title: String,
    pub artist: String,
    pub track: Option<usize>,
    pub position: f64,
    pub speed: u32,
    pub loop_ab: Option<(f64, f64)>,
    pub capo: i32,
    pub transpose: i32,
}

impl Default for SavedTab {
    fn default() -> Self {
        SavedTab { song_id: 0, title: String::new(), artist: String::new(), track: None, position: 0.0, speed: 100, loop_ab: None, capo: 0, transpose: 0 }
    }
}

impl TabsSession {
    pub fn load() -> Option<TabsSession> {
        load_json(&state_path("tabs.json"))
    }

    pub fn save(&self) {
        save_json(&state_path("tabs.json"), self);
    }
}

/// How much the tab is zoomed, from ctrl+scroll or ctrl+plus/minus over it; the rest of the window keeps its size.
pub struct Zoom;

impl Zoom {
    pub fn load() -> Option<f32> {
        load_json(&state_path("zoom.json"))
    }

    pub fn save(zoom: f32) {
        save_json(&state_path("zoom.json"), &zoom);
    }
}

/// The songs opened lately, newest first; the search lists them while nothing is searched, as Spotify's recent
/// searches.
pub struct History;

impl History {
    const MAX: usize = 30;

    pub fn load() -> Vec<SearchSong> {
        load_json(&state_path("history.json")).unwrap_or_default()
    }

    // moves the song to the top, keeping the instruments a search gave it when this open has none.
    pub fn add(history: &mut Vec<SearchSong>, mut song: SearchSong) {
        if let Some(old) = history.iter().position(|h| h.song_id == song.song_id) {
            if song.tracks.is_none() {
                song.tracks = history[old].tracks.clone();
            }
            history.remove(old);
        }
        history.insert(0, song);
        history.truncate(Self::MAX);
        Self::save(history);
    }

    pub fn save(history: &[SearchSong]) {
        save_json(&state_path("history.json"), &history);
    }
}

/// The track last picked for each song, so going back to a song shows that track again instead of songsterr's most
/// popular one.
pub struct SongTracks {
    picked: BTreeMap<String, usize>,
}

impl SongTracks {
    pub fn load() -> SongTracks {
        SongTracks { picked: load_json(&state_path("song-tracks.json")).unwrap_or_default() }
    }

    pub fn get(&self, song_id: i64) -> Option<usize> {
        self.picked.get(&song_id.to_string()).copied()
    }

    pub fn remember(&mut self, song_id: i64, track: usize) {
        if self.get(song_id) == Some(track) {
            return;
        }
        self.picked.insert(song_id.to_string(), track);
        save_json(&state_path("song-tracks.json"), &self.picked);
    }
}

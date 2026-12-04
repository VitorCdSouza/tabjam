//! The song's recording from YouTube, for the "Original" sound source: a search for the song's title and artist, and
//! the audio of the video picked, downloaded with yt-dlp into $XDG_CACHE_HOME/tabjam/youtube/<id>.<ext>. From there it
//! is a file like any other: read, separated and played by `super::recording`.
//!
//! yt-dlp comes with the environment tools/install-demucs.sh makes (or from the PATH). YouTube's player needs a
//! JavaScript runtime to be read; node is passed to it when there is one.

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;

use crate::state::{cache_dir, data_dir};

/// One search result.
#[derive(Clone, Debug, PartialEq)]
pub struct Video {
    pub id: String,
    pub title: String,
    pub channel: String,
    /// Seconds, when YouTube gives it.
    pub duration: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Search {
    Running,
    Done(Vec<Video>),
    Failed(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Download {
    Running(u8),
    Done(PathBuf),
    Failed(String),
}

/// yt-dlp: `TABJAM_YTDLP`, the one beside Demucs, or the PATH's.
pub fn ytdlp() -> Option<PathBuf> {
    let named = std::env::var_os("TABJAM_YTDLP").map(PathBuf::from);
    let beside = data_dir().join("demucs/bin/yt-dlp");
    if let Some(p) = named.into_iter().chain([beside]).find(|p| p.is_file()) {
        return Some(p);
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join("yt-dlp")).find(|p| p.is_file())
}

fn command(bin: &Path) -> Command {
    let mut c = Command::new(bin);
    c.args(["--no-warnings", "--ignore-config"]);
    let has_node = std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("node").is_file()));
    if has_node {
        c.args(["--js-runtimes", "node"]);
    }
    c.stdin(Stdio::null());
    c
}

const NOT_INSTALLED: &str = "yt-dlp não está instalado: rode tools/install-demucs.sh";

/// Searches YouTube for `query` on a thread; `wake` asks the UI to look again.
pub fn search(query: String, wake: impl Fn() + Send + 'static) -> Arc<Mutex<Search>> {
    let state = Arc::new(Mutex::new(Search::Running));
    let out = state.clone();
    thread::spawn(move || {
        let result = run_search(&query);
        *out.lock().unwrap() = match result {
            Ok(v) => Search::Done(v),
            Err(e) => Search::Failed(e),
        };
        wake();
    });
    state
}

fn run_search(query: &str) -> Result<Vec<Video>, String> {
    let bin = ytdlp().ok_or(NOT_INSTALLED)?;
    let out = command(&bin)
        .args(["--flat-playlist", "-J"])
        .arg(format!("ytsearch8:{query}"))
        .output()
        .map_err(|e| format!("yt-dlp não rodou: {e}"))?;
    if !out.status.success() {
        return Err(last_line(&out.stderr));
    }
    parse_search(&out.stdout)
}

fn parse_search(json: &[u8]) -> Result<Vec<Video>, String> {
    let v: serde_json::Value = serde_json::from_slice(json).map_err(|e| e.to_string())?;
    let entries = v.get("entries").and_then(|e| e.as_array()).cloned().unwrap_or_default();
    Ok(entries
        .iter()
        .filter_map(|e| {
            let s = |k: &str| e.get(k).and_then(|x| x.as_str()).unwrap_or("").to_owned();
            let id = s("id");
            (!id.is_empty()).then(|| Video {
                id,
                title: s("title"),
                channel: Some(s("channel")).filter(|c| !c.is_empty()).unwrap_or_else(|| s("uploader")),
                duration: e.get("duration").and_then(|d| d.as_f64()),
            })
        })
        .collect())
}

/// The downloaded audio of video `id`, if it is in the cache already.
pub fn cached(id: &str) -> Option<PathBuf> {
    let dir = cache_dir().join("youtube");
    std::fs::read_dir(dir).ok()?.filter_map(|e| e.ok()).map(|e| e.path()).find(|p| {
        p.file_stem().is_some_and(|s| s == id) && p.extension().is_some_and(|x| x != "part" && x != "ytdl" && x != "tmp")
    })
}

/// Downloads the audio of video `id` on a thread, with its percent.
pub fn download(id: String, wake: impl Fn() + Send + 'static) -> Arc<Mutex<Download>> {
    let state = Arc::new(Mutex::new(Download::Running(0)));
    let out = state.clone();
    thread::spawn(move || {
        let progress = out.clone();
        let report = |p: u8| {
            *progress.lock().unwrap() = Download::Running(p);
            wake();
        };
        let result = match cached(&id) {
            Some(p) => Ok(p),
            None => run_download(&id, &report),
        };
        *out.lock().unwrap() = match result {
            Ok(p) => Download::Done(p),
            Err(e) => Download::Failed(e),
        };
        wake();
    });
    state
}

fn run_download(id: &str, report: &dyn Fn(u8)) -> Result<PathBuf, String> {
    let bin = ytdlp().ok_or(NOT_INSTALLED)?;
    let dir = cache_dir().join("youtube");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut child = command(&bin)
        .args(["--newline", "--no-playlist", "-f", "bestaudio/best", "--print", "after_move:filepath", "-o"])
        .arg(dir.join("%(id)s.%(ext)s"))
        .arg(format!("https://www.youtube.com/watch?v={id}"))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("yt-dlp não rodou: {e}"))?;
    let stderr = child.stderr.take();
    let err = thread::spawn(move || {
        let mut text = String::new();
        if let Some(mut e) = stderr {
            let _ = e.read_to_string(&mut text);
        }
        text
    });
    let mut path = None;
    if let Some(out) = child.stdout.take() {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if let Some(p) = percent(&line) {
                report(p);
            } else if line.starts_with('/') {
                path = Some(PathBuf::from(line.trim()));
            }
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    let err = err.join().unwrap_or_default();
    match path.filter(|p| p.is_file()).or_else(|| cached(id)) {
        Some(p) if status.success() => Ok(p),
        _ => Err(last_line(err.as_bytes())),
    }
}

// "[download]  46.4% of    4.31MiB at …" as 46.
fn percent(line: &str) -> Option<u8> {
    let rest = line.strip_prefix("[download]")?.trim_start();
    let n = rest.split('%').next()?.trim().parse::<f64>().ok()?;
    rest.contains('%').then_some(n.clamp(0.0, 100.0) as u8)
}

fn last_line(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let line = text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("o yt-dlp saiu sem terminar");
    line.trim_start_matches("ERROR: ").to_owned()
}

// words in a title that mark another recording than the record's: a concert, someone else playing it, a lesson,
// the song changed.
const NOT_THE_RECORD: &[&str] = &[
    "live", "ao vivo", "en vivo", "cover", "lesson", "aula", "tutorial", "how to play", "karaoke", "backing track",
    "instrumental", "remix", "reaction", "slowed", "sped up", "8d", "nightcore", "acoustic", "acústico", "drum cam",
    "guitar cam", "bass cover", "playthrough", "isolated", "piano version", "demo", "mix", "radio edit", "extended",
];

/// How far a video's length may be from the tab's, in seconds, for it to be taken on its own.
pub const LENGTH_SLACK: f64 = 25.0;

/// The video most likely to be the record: its length nearest the tab's (`tab_s`, seconds), a concert, cover or
/// lesson never, the label's "official audio" and YouTube Music's "- Topic" channels a little ahead and a music
/// video, which may carry sounds of its own over the song, a little behind. `None` when no
/// video is within `LENGTH_SLACK` of the tab or is not plainly something else.
pub fn best_match(videos: &[Video], tab_s: f64) -> Option<usize> {
    videos
        .iter()
        .enumerate()
        .filter_map(|(i, v)| {
            let off = (v.duration? - tab_s).abs();
            let title = v.title.to_lowercase();
            let other = NOT_THE_RECORD.iter().any(|w| has_word(&title, w));
            if off > LENGTH_SLACK || other {
                return None;
            }
            let official = v.channel.ends_with(" - Topic") || title.contains("official audio");
            let clip = title.contains("music video") || title.contains("official video");
            Some((i, off - if official { 3.0 } else { 0.0 } + if clip { 4.0 } else { 0.0 }))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

// `word` in `text` as whole words: "live" in "Live at Slane", not in "delivery".
fn has_word(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(at, _)| {
        let before = text[..at].chars().next_back().is_none_or(|c| !c.is_alphanumeric());
        let after = text[at + word.len()..].chars().next().is_none_or(|c| !c.is_alphanumeric());
        before && after
    })
}

/// "4:31".
pub fn duration_text(seconds: f64) -> String {
    let s = seconds.round() as i64;
    format!("{}:{:02}", s / 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_progress_and_results() {
        assert_eq!(percent("[download]  46.4% of    4.31MiB at   15.34MiB/s ETA 00:00"), Some(46));
        assert_eq!(percent("[download] Destination: x.webm"), None);
        let json = br#"{"entries":[{"id":"abc","title":"Song","channel":"Band","duration":270.0},{"id":"","title":"x"}]}"#;
        let v = parse_search(json).unwrap();
        assert_eq!(v, vec![Video { id: "abc".into(), title: "Song".into(), channel: "Band".into(), duration: Some(270.0) }]);
        assert_eq!(duration_text(271.4), "4:31");
    }

    #[test]
    fn picks_the_record() {
        let v = |title: &str, channel: &str, d: f64| Video { id: title.into(), title: title.into(), channel: channel.into(), duration: Some(d) };
        let videos = [
            v("Red Hot Chili Peppers - Can't Stop [Official Music Video]", "Red Hot Chili Peppers", 278.0),
            v("Can't Stop - Live at Slane Castle", "x", 269.0),
            v("Can't Stop (Guitar Lesson)", "x", 270.0),
            v("Red Hot Chili Peppers - Can't Stop - Remastered", "y", 270.0),
            v("Can't Stop", "Red Hot Chili Peppers - Topic", 271.0),
        ];
        assert_eq!(best_match(&videos, 268.0), Some(4));
        assert_eq!(best_match(&videos[..4], 268.0), Some(3));
        assert_eq!(best_match(&videos[..1], 200.0), None);
        assert!(has_word("live at slane", "live") && !has_word("delivery", "live"));
    }
}

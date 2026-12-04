//! The user's recording of the song, for the "Original" sound source (docs/ui-handoff-som.md §6): read whole first, so
//! it plays at once, then in the six parts Demucs separates it into, which the player mixes leaving out the ones taken
//! out of the sound.
//!
//! TabJam never fetches audio: the file is one the user already has. ffmpeg reads it (any format it knows: mp3, flac,
//! wav, ogg…) as 16-bit stereo at the player's rate. The separation runs tools/separate.py, built into the binary, with
//! the Python that tools/install-demucs.sh sets up, and is kept in the cache by the file's content (its SHA-256), not
//! by tab: closing the tab keeps the parts, another file separates again.
//!
//! Slowed down, or following a tab whose tempo is not quite the recording's, the recording keeps its pitch through
//! WSOLA: frames of `2 * HOP` samples taken from where the song is every `HOP` output samples (the song moving `speed`
//! per sample, and mapped into the recording by the sync), each nudged by up to `SEEK` to where it best continues the
//! frame before, overlapped by half under a Hann window.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::thread;
use std::time::Duration;

use sha2::{Digest, Sha256};

use super::sdl::RATE;
use crate::sound::Stem;
use crate::state::{cache_dir, data_dir};

static SEPARATE_PY: &str = include_str!("../../tools/separate.py");

/// The audio files the chooser offers and a drop onto the window takes.
pub const EXTENSIONS: &[&str] = &["mp3", "flac", "wav", "ogg", "oga", "opus", "m4a", "aac", "wma", "aif", "aiff"];

pub fn is_audio(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTENSIONS.contains(&e.to_lowercase().as_str()))
}

/// A recording in memory: interleaved 16-bit stereo at `RATE`, whole (`None`) or in parts.
pub struct Recording {
    pub frames: usize,
    pub parts: Vec<(Option<Stem>, Vec<i16>)>,
}

impl Recording {
    /// Frame `i` mixed from the parts, each with its gain (0 for a part taken out); silence outside the recording.
    #[inline]
    pub fn frame(&self, i: i64, gains: &[f32]) -> [f32; 2] {
        if i < 0 || i as usize >= self.frames {
            return [0.0; 2];
        }
        let i = i as usize * 2;
        let mut out = [0.0; 2];
        for (k, (_, pcm)) in self.parts.iter().enumerate() {
            let g = gains[k];
            if g != 0.0 && i + 1 < pcm.len() {
                out[0] += pcm[i] as f32 * g;
                out[1] += pcm[i + 1] as f32 * g;
            }
        }
        out
    }

    /// The gain of each part: `music` for the ones that play, 0 for the ones out. The whole recording always plays.
    pub fn gains(&self, removed: &[Stem], music: f32) -> Vec<f32> {
        let unit = music / 32768.0;
        self.parts.iter().map(|(s, _)| if s.is_some_and(|s| removed.contains(&s)) { 0.0 } else { unit }).collect()
    }
}

// ------------------------------------------------------------------ time stretch

/// Half a WSOLA frame: 23 ms.
pub const HOP: usize = 1024;
/// How far a frame may move to fit the one before: 11.6 ms either way.
const SEEK: usize = 512;

/// The WSOLA state between two calls of the player's callback.
#[derive(Default)]
pub struct Stretch {
    // output ready to go, and the second half of the last frame, to overlap with the next.
    ready: std::collections::VecDeque<[f32; 2]>,
    tail: Vec<[f32; 2]>,
    // the song sample the next frame is due at, and the recording frame the last one was taken from.
    next_in: f64,
    last_in: Option<i64>,
    window: Vec<f32>,
    scratch: Vec<[f32; 2]>,
}

impl Stretch {
    /// Starts over at song sample `at`, as after a seek.
    pub fn reset(&mut self, at: f64) {
        self.ready.clear();
        self.tail.clear();
        self.next_in = at;
        self.last_in = None;
    }

    /// The song sample the next frame is due at.
    pub fn position(&self) -> f64 {
        self.next_in
    }

    /// The next `out.len()` stretched frames, the song moving `speed` samples per output frame and `map` taking a song
    /// sample to the recording's frame.
    pub fn render(&mut self, rec: &Recording, gains: &[f32], speed: f64, map: &dyn Fn(f64) -> f64, out: &mut [[f32; 2]]) {
        if self.window.len() != 2 * HOP {
            self.window = (0..2 * HOP).map(|n| 0.5 - 0.5 * (std::f32::consts::TAU * n as f32 / (2 * HOP) as f32).cos()).collect();
        }
        for o in out.iter_mut() {
            if self.ready.is_empty() {
                self.hop(rec, gains, speed, map);
            }
            *o = self.ready.pop_front().unwrap_or([0.0; 2]);
        }
    }

    fn hop(&mut self, rec: &Recording, gains: &[f32], speed: f64, map: &dyn Fn(f64) -> f64) {
        let nominal = map(self.next_in).round() as i64;
        // the frame that best continues the last one: the natural continuation (`last + HOP`) compared with the first
        // half of every candidate around the nominal place, on the left + right sum.
        let start = match self.last_in {
            None => nominal,
            Some(last) => {
                let natural = last + HOP as i64;
                let lo = nominal - SEEK as i64;
                self.scratch.clear();
                self.scratch.extend((0..HOP as i64).map(|k| rec.frame(natural + k, gains)));
                let target: Vec<f32> = self.scratch.iter().map(|f| f[0] + f[1]).collect();
                let region: Vec<f32> = (0..(2 * SEEK + HOP) as i64).map(|k| rec.frame(lo + k, gains)).map(|f| f[0] + f[1]).collect();
                let mut best = (f32::MIN, SEEK);
                // every second offset, every second sample: plenty for a fit at this scale.
                for off in (0..=2 * SEEK).step_by(2) {
                    let mut dot = 0.0f32;
                    let mut energy = 1e-9f32;
                    for k in (0..HOP).step_by(2) {
                        let x = region[off + k];
                        dot += x * target[k];
                        energy += x * x;
                    }
                    let score = dot / energy.sqrt();
                    if score > best.0 {
                        best = (score, off);
                    }
                }
                lo + best.1 as i64
            }
        };
        if self.tail.len() != HOP {
            self.tail = vec![[0.0; 2]; HOP];
        }
        for k in 0..2 * HOP {
            let f = rec.frame(start + k as i64, gains);
            let w = self.window[k];
            if k < HOP {
                let t = self.tail[k];
                self.ready.push_back([t[0] + f[0] * w, t[1] + f[1] * w]);
            } else {
                self.tail[k - HOP] = [f[0] * w, f[1] * w];
            }
        }
        self.last_in = Some(start);
        self.next_in += HOP as f64 * speed;
    }
}

// ------------------------------------------------------------------ reading and separating

/// How far a recording got for the front tab's file.
#[derive(Clone, Debug, PartialEq)]
pub enum Progress {
    /// Reading the file (and its hash).
    Reading,
    /// The whole recording plays; the parts are being separated, this many percent done.
    Separating(u8),
    /// The parts are in, and a finer separation of them (BS-RoFormer, see tools/separate.py) is this many percent
    /// done; it takes their place when it is in.
    Refining(u8),
    /// The parts are in.
    Ready,
    /// The whole recording plays, but there is nothing to separate it with.
    NoSeparator,
    /// The separation failed; the whole recording plays.
    SeparationFailed(String),
    /// The file could not be read.
    Failed(String),
}

/// A file being read and separated: the progress, and each recording as it comes (the whole, then the parts), with a
/// count the player's side compares to see a new one.
pub struct Load {
    pub path: PathBuf,
    pub shared: Arc<Mutex<Shared>>,
}

pub struct Shared {
    pub progress: Progress,
    pub recording: Option<Arc<Recording>>,
    pub version: u32,
}

impl Load {
    /// Starts reading `path` on a thread of its own; `wake` asks the UI to look again when something changed.
    pub fn start(path: PathBuf, wake: impl Fn() + Send + 'static) -> Load {
        let shared = Arc::new(Mutex::new(Shared { progress: Progress::Reading, recording: None, version: 0 }));
        let weak = Arc::downgrade(&shared);
        let p = path.clone();
        thread::spawn(move || run(&p, &weak, &wake));
        Load { path, shared }
    }

    pub fn progress(&self) -> Progress {
        self.shared.lock().unwrap().progress.clone()
    }
}

fn set(shared: &Weak<Mutex<Shared>>, wake: &dyn Fn(), progress: Progress, recording: Option<Arc<Recording>>) -> bool {
    let Some(s) = shared.upgrade() else { return false };
    let mut s = s.lock().unwrap();
    s.progress = progress;
    if recording.is_some() {
        s.recording = recording;
        s.version += 1;
    }
    drop(s);
    wake();
    true
}

fn run(path: &Path, shared: &Weak<Mutex<Shared>>, wake: &dyn Fn()) {
    let hash = match hash_file(path) {
        Ok(h) => h,
        Err(e) => {
            set(shared, wake, Progress::Failed(format!("não abriu o arquivo: {e}")), None);
            return;
        }
    };
    let (dir, fine_dir) = (stems_dir(&hash), fine_stems_dir(&hash));
    if let Ok(rec) = load_stems(&fine_dir) {
        set(shared, wake, Progress::Ready, Some(Arc::new(rec)));
        return;
    }
    let python = separator();
    if let Ok(rec) = load_stems(&dir) {
        match &python {
            Some(python) => refine(python, path, &hash, &fine_dir, Arc::new(rec), shared, wake),
            None => {
                set(shared, wake, Progress::Ready, Some(Arc::new(rec)));
            }
        }
        return;
    }
    let whole = match decode(path) {
        Ok(pcm) => Recording { frames: pcm.len() / 2, parts: vec![(None, pcm)] },
        Err(e) => {
            set(shared, wake, Progress::Failed(e), None);
            return;
        }
    };
    let Some(python) = python else {
        set(shared, wake, Progress::NoSeparator, Some(Arc::new(whole)));
        return;
    };
    if !set(shared, wake, Progress::Separating(0), Some(Arc::new(whole))) {
        return;
    }
    let result = separate(&python, path, &hash, Model::Fast, &dir, &|p| {
        set(shared, wake, Progress::Separating(p), None);
    });
    match result.and_then(|_| load_stems(&dir)) {
        Ok(rec) => refine(&python, path, &hash, &fine_dir, Arc::new(rec), shared, wake),
        Err(e) => {
            set(shared, wake, Progress::SeparationFailed(e), None);
        }
    }
}

// the quick parts play while the fine ones are made, then give way to them; if the fine ones fail (the model not
// installed, say), the quick ones stay.
fn refine(python: &Path, path: &Path, hash: &str, dir: &Path, quick: Arc<Recording>, shared: &Weak<Mutex<Shared>>, wake: &dyn Fn()) {
    if !set(shared, wake, Progress::Refining(0), Some(quick)) {
        return;
    }
    let result = separate(python, path, hash, Model::Fine, dir, &|p| {
        set(shared, wake, Progress::Refining(p), None);
    });
    match result.and_then(|_| load_stems(dir)) {
        Ok(rec) => {
            set(shared, wake, Progress::Ready, Some(Arc::new(rec)));
        }
        Err(e) => {
            eprintln!("tabjam: separação fina: {e}");
            set(shared, wake, Progress::Ready, None);
        }
    }
}

/// The two separations tools/separate.py makes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Model {
    /// Demucs: a few minutes a song.
    Fast,
    /// BS-RoFormer SW: cleaner between guitar and bass, about a quarter of an hour a song.
    Fine,
}

impl Model {
    fn arg(self) -> &'static str {
        match self {
            Model::Fast => "fast",
            Model::Fine => "fine",
        }
    }
}

/// The file's SHA-256, in hex: the separation's cache key.
pub fn hash_file(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

pub fn stems_dir(hash: &str) -> PathBuf {
    cache_dir().join("stems").join(hash)
}

/// The finer separation's parts, beside the quick one's.
pub fn fine_stems_dir(hash: &str) -> PathBuf {
    stems_dir(hash).join("fine")
}

/// The file as 16-bit stereo at the player's rate, through ffmpeg.
pub fn decode(path: &Path) -> Result<Vec<i16>, String> {
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-f", "s16le", "-ac", "2", "-ar", &RATE.to_string(), "-"])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("ffmpeg não rodou ({e}); instale o ffmpeg"))?;
    if !out.status.success() || out.stdout.is_empty() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("não deu para ler o áudio: {}", err.lines().last().unwrap_or("formato desconhecido")));
    }
    Ok(pcm_of(&out.stdout))
}

fn pcm_of(bytes: &[u8]) -> Vec<i16> {
    bytes.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect()
}

fn load_stems(dir: &Path) -> Result<Recording, String> {
    if !dir.join("done").is_file() {
        return Err("sem partes".into());
    }
    let mut parts = vec![];
    for stem in Stem::ALL {
        let bytes = std::fs::read(dir.join(format!("{}.pcm", stem.file()))).map_err(|e| e.to_string())?;
        parts.push((Some(stem), pcm_of(&bytes)));
    }
    let frames = parts.iter().map(|p| p.1.len() / 2).max().unwrap_or(0);
    Ok(Recording { frames, parts })
}

/// The Python that can separate: `TABJAM_PYTHON`, or the environment tools/install-demucs.sh makes.
pub fn separator() -> Option<PathBuf> {
    let named = std::env::var_os("TABJAM_PYTHON").map(PathBuf::from);
    named.into_iter().chain([data_dir().join("demucs/bin/python")]).find(|p| p.is_file())
}

// the separations under way by file hash, with their percent: a second ask for the same file follows the first.
fn running() -> &'static Mutex<HashMap<String, Arc<Mutex<u8>>>> {
    static RUNNING: OnceLock<Mutex<HashMap<String, Arc<Mutex<u8>>>>> = OnceLock::new();
    RUNNING.get_or_init(Default::default)
}

fn separate(python: &Path, src: &Path, hash: &str, model: Model, dir: &Path, report: &dyn Fn(u8)) -> Result<(), String> {
    let hash = &format!("{hash}/{}", model.arg());
    let (percent, mine) = {
        let mut r = running().lock().unwrap();
        match r.get(hash) {
            Some(p) => (p.clone(), false),
            None => {
                let p = Arc::new(Mutex::new(0));
                r.insert(hash.to_owned(), p.clone());
                (p, true)
            }
        }
    };
    if !mine {
        while running().lock().unwrap().contains_key(hash) {
            report(*percent.lock().unwrap());
            thread::sleep(Duration::from_millis(300));
        }
        return Ok(());
    }
    // one fine separation at a time: each takes every core for a quarter of an hour.
    static FINE: Mutex<()> = Mutex::new(());
    let _turn = (model == Model::Fine).then(|| FINE.lock().unwrap_or_else(|e| e.into_inner()));
    let result = run_separator(python, src, model, dir, &|p| {
        *percent.lock().unwrap() = p;
        report(p);
    });
    running().lock().unwrap().remove(hash);
    result
}

fn run_separator(python: &Path, src: &Path, model: Model, dir: &Path, report: &dyn Fn(u8)) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let script = cache_dir().join("separate.py");
    crate::state::write_atomic(&script, SEPARATE_PY.as_bytes()).map_err(|e| e.to_string())?;
    // at a lower priority, so the player and the UI keep up while every core works; the long fine one lowest.
    let mut child = Command::new("nice")
        .args(["-n", if model == Model::Fine { "19" } else { "10" }])
        .arg(python)
        .arg("-I")
        .arg(&script)
        .arg(src)
        .arg(dir)
        .arg(model.arg())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("o separador não rodou: {e}"))?;
    let stderr = child.stderr.take();
    let err_tail = thread::spawn(move || {
        let mut text = String::new();
        if let Some(mut e) = stderr {
            let _ = e.read_to_string(&mut text);
        }
        text
    });
    if let Some(out) = child.stdout.take() {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if let Some(p) = line.strip_prefix("PROGRESS ").and_then(|p| p.trim().parse::<u8>().ok()) {
                report(p.min(100));
            }
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    let err = err_tail.join().unwrap_or_default();
    if status.success() && dir.join("done").is_file() {
        Ok(())
    } else {
        let last = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("saiu sem terminar").to_owned();
        Err(last)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(freq: f32, frames: usize) -> Recording {
        let pcm: Vec<i16> = (0..frames)
            .flat_map(|n| {
                let v = ((std::f32::consts::TAU * freq * n as f32 / RATE as f32).sin() * 12000.0) as i16;
                [v, v]
            })
            .collect();
        Recording { frames, parts: vec![(None, pcm)] }
    }

    // zero crossings per second of the output: the pitch.
    fn crossings(out: &[[f32; 2]]) -> f32 {
        let n = out.windows(2).filter(|w| (w[0][0] < 0.0) != (w[1][0] < 0.0)).count();
        n as f32 / 2.0 / (out.len() as f32 / RATE as f32)
    }

    // at half speed the recording moves half as far and keeps its pitch.
    #[test]
    fn stretch_keeps_the_pitch() {
        let rec = tone(440.0, RATE as usize * 2);
        let gains = rec.gains(&[], 1.0);
        let mut s = Stretch::default();
        s.reset(0.0);
        let mut out = vec![[0.0f32; 2]; RATE as usize];
        s.render(&rec, &gains, 0.5, &|x| x, &mut out);
        let f = crossings(&out[HOP * 2..]);
        assert!((f - 440.0).abs() < 8.0, "{f}");
        assert!((s.position() - RATE as f64 * 0.5).abs() < (HOP * 2) as f64, "{}", s.position());
        // and loud enough: the overlapped windows add back to the tone's level.
        let peak = out[HOP * 2..].iter().map(|f| f[0].abs()).fold(0.0, f32::max);
        assert!(peak > 0.3, "{peak}");
    }

    #[test]
    fn parts_taken_out_are_silent() {
        let one = vec![1000i16, 1000, 1000, 1000];
        let rec = Recording { frames: 2, parts: vec![(Some(Stem::Guitar), one.clone()), (Some(Stem::Bass), one)] };
        let gains = rec.gains(&[Stem::Guitar], 1.0);
        let f = rec.frame(0, &gains);
        assert!((f[0] - 1000.0 / 32768.0).abs() < 1e-6);
        assert_eq!(rec.frame(5, &gains), [0.0; 2]);
    }
}

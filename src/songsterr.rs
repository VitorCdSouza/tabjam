//! Talks to songsterr the way the Go backend of the web version did: rate limited, cached on disk. The fields of
//! songsterr's JSON the app uses were surveyed from real files by the web version.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

const API: &str = "https://www.songsterr.com/api";
// songsterr's player loads each track as a JSON file from this CloudFront distribution.
const CDN: &str = "https://dqsljvtekg760.cloudfront.net";
const USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130 Safari/537.36";

const SEARCH_TTL: Duration = Duration::from_secs(6 * 3600);
const INTERVAL: Duration = Duration::from_millis(250);

// songsterr numbers instruments as General MIDI programs; 1024 is a drum kit.
pub const DRUMS_INSTRUMENT_ID: i64 = 1024;

// numbers sometimes come as strings; either reads.
fn lenient_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn de_i64<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
    Ok(lenient_f64(&Value::deserialize(d)?).unwrap_or(0.0) as i64)
}

fn de_opt_i64<'de, D: Deserializer<'de>>(d: D) -> Result<Option<i64>, D::Error> {
    Ok(lenient_f64(&Value::deserialize(d)?).map(|f| f as i64))
}

fn de_string<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::String(s) => s,
        Value::Null => String::new(),
        other => other.to_string(),
    })
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SearchTrack {
    #[serde(deserialize_with = "de_string")]
    pub name: String,
    #[serde(deserialize_with = "de_string")]
    pub instrument: String,
    #[serde(deserialize_with = "de_i64")]
    pub instrument_id: i64,
    #[serde(deserialize_with = "de_i64")]
    pub views: i64,
    #[serde(deserialize_with = "de_opt_i64")]
    pub difficulty: Option<i64>,
}

impl SearchTrack {
    // songsterr numbers instruments as General MIDI programs, whose guitars are 24 to 31.
    pub fn is_guitar(&self) -> bool {
        (24..=31).contains(&self.instrument_id)
    }
}

// `default_track` is the part songsterr's search points at: with a difficulty asked, the guitar part that has it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SearchSong {
    #[serde(deserialize_with = "de_i64")]
    pub song_id: i64,
    #[serde(deserialize_with = "de_string")]
    pub title: String,
    #[serde(deserialize_with = "de_string")]
    pub artist: String,
    pub tracks: Option<Vec<SearchTrack>>,
    #[serde(deserialize_with = "de_opt_i64", skip_serializing_if = "Option::is_none")]
    pub default_track: Option<i64>,
}

impl SearchSong {
    // the dots songsterr draws beside a song: the difficulty of the part it points at when that is a guitar,
    // else of the most viewed guitar part that has one. 1 to 8; None when no guitar part is rated.
    pub fn difficulty(&self) -> Option<i64> {
        let tracks = self.tracks.as_ref()?;
        if let Some(d) = self.default_track
            && d >= 0
            && let Some(t) = tracks.get(d as usize)
            && t.is_guitar()
            && t.difficulty.is_some()
        {
            return t.difficulty;
        }
        tracks
            .iter()
            .filter(|t| t.is_guitar() && t.difficulty.is_some())
            .max_by_key(|t| t.views)
            .and_then(|t| t.difficulty)
    }
}

// songsterr's difficulty filter: beginner is a part rated 1 or 2, intermediate 3 to 5, advanced 6 and up.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SearchDifficulty {
    #[default]
    Any,
    Beginner,
    Intermediate,
    Advanced,
}

impl SearchDifficulty {
    // the enum's name, as the earlier .NET version hashed it into the cache key, so its cache stays good.
    fn key(self) -> &'static str {
        match self {
            Self::Any => "Any",
            Self::Beginner => "Beginner",
            Self::Intermediate => "Intermediate",
            Self::Advanced => "Advanced",
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MetaTrack {
    #[serde(deserialize_with = "de_string")]
    pub name: String,
    #[serde(deserialize_with = "de_string")]
    pub instrument: String,
    #[serde(deserialize_with = "de_i64")]
    pub instrument_id: i64,
    pub is_vocal_track: bool,
    pub is_empty: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SongMeta {
    #[serde(deserialize_with = "de_i64")]
    pub song_id: i64,
    #[serde(deserialize_with = "de_i64")]
    pub revision_id: i64,
    #[serde(deserialize_with = "de_string")]
    pub title: String,
    #[serde(deserialize_with = "de_string")]
    pub artist: String,
    pub image: Option<String>,
    pub has_player: bool,
    #[serde(deserialize_with = "de_i64")]
    pub popular_track: i64,
    pub tracks: Vec<MetaTrack>,
}

/// One song as songsterr serves it: the meta and each track's JSON, read leniently by `score::build`.
pub struct LoadedSong {
    pub meta: SongMeta,
    pub parts: Vec<Value>,
}

static GATE: Mutex<Option<Instant>> = Mutex::new(None);

pub struct Client {
    agent: ureq::Agent,
    cache_dir: PathBuf,
    // one file per song opened before, meta and every track together, read back instead of asking the network.
    saved_dir: PathBuf,
}

impl Default for Client {
    fn default() -> Self {
        Client::new(crate::state::cache_dir(), crate::state::data_dir().join("tabs"))
    }
}

// the shape of a saved song's file: the meta and the tracks as songsterr sent them.
#[derive(Serialize, Deserialize)]
struct SavedSong {
    meta: Value,
    parts: Vec<Value>,
}

impl Client {
    pub fn new(cache_dir: PathBuf, saved_dir: PathBuf) -> Client {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .user_agent(USER_AGENT)
            .build()
            .new_agent();
        Client { agent, cache_dir, saved_dir }
    }

    // asks what songsterr's own search page asks; a difficulty narrows the songs to those with a guitar part at
    // that level, and each song then points at that part.
    pub fn search(&self, text: &str, difficulty: SearchDifficulty) -> Result<Vec<SearchSong>, String> {
        let filter = match difficulty {
            SearchDifficulty::Any => String::new(),
            d => format!("&inst=guitar&difficulty={}", d as i32 - 1),
        };
        let key = format!("search/{}.json", hash(&format!("{}\n{}", text.to_lowercase(), difficulty.key())));
        let url = format!("{API}/search?pattern={}{filter}&size=50&from=0&more=true", escape(text));
        let body = self.cached(&key, Some(SEARCH_TTL), &url)?;
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Page {
            records: Vec<SearchSong>,
        }
        let page: Page = serde_json::from_slice(&body).map_err(|e| format!("busca ilegível: {e}"))?;
        Ok(page.records)
    }

    /// Asks songsterr only for the song's meta: when its revision is the one saved, the saved song opens and its
    /// tracks are not downloaded again; a new revision is downloaded and saved over it. Offline, the saved song opens.
    pub fn load(&self, song_id: i64) -> Result<LoadedSong, String> {
        let saved = self.saved(song_id);
        let key = meta_key(song_id);
        let raw = match self.get(&format!("{API}/meta/{song_id}")) {
            Ok(raw) => {
                let _ = crate::state::write_atomic(&self.cache_dir.join(&key), &raw);
                raw
            }
            Err(e) => match saved {
                Some(song) => return Ok(song),
                // offline and never saved: a meta cached before songs were saved, whose tracks are likely cached too.
                None => std::fs::read(self.cache_dir.join(&key)).map_err(|_| e)?,
            },
        };
        let meta = parse_meta(&raw)?;
        // the track files' address ("image") changes now and then while the revision stays, so only the revision
        // says whether the tab changed.
        if let Some(song) = saved
            && song.meta.revision_id == meta.revision_id
        {
            return Ok(song);
        }
        let parts = self.download(&meta)?;
        let file = SavedSong { meta: serde_json::from_slice(&raw).unwrap_or_default(), parts };
        let _ = crate::state::write_atomic(&self.saved_path(song_id), &serde_json::to_vec(&file).unwrap_or_default());
        Ok(LoadedSong { meta, parts: file.parts })
    }

    fn saved_path(&self, song_id: i64) -> PathBuf {
        self.saved_dir.join(format!("{song_id}.json"))
    }

    // a missing or unreadable file, or one for another song, reads as not saved.
    fn saved(&self, song_id: i64) -> Option<LoadedSong> {
        let file: SavedSong = crate::state::load_json(&self.saved_path(song_id))?;
        let meta: SongMeta = serde_json::from_value(file.meta).ok()?;
        (meta.song_id == song_id && !meta.tracks.is_empty() && file.parts.len() == meta.tracks.len())
            .then_some(LoadedSong { meta, parts: file.parts })
    }

    // each track's JSON, at the meta's revision.
    fn download(&self, meta: &SongMeta) -> Result<Vec<Value>, String> {
        let image = meta.image.clone().unwrap_or_default();
        if !meta.has_player || image.is_empty() || meta.tracks.is_empty() {
            return Err("esta música não tem tablatura tocável no Songsterr".into());
        }
        let mut parts = Vec::new();
        for i in 0..meta.tracks.len() {
            let path = format!("{}/{}/{}/{}.json", meta.song_id, meta.revision_id, image, i);
            // track files are addressed by revision, so they never change once published.
            let body = self.cached(&format!("parts/{path}"), None, &format!("{CDN}/{path}"))?;
            parts.push(serde_json::from_slice(&body).map_err(|e| format!("faixa {i} ilegível: {e}"))?);
        }
        Ok(parts)
    }

    fn cached(&self, key: &str, ttl: Option<Duration>, url: &str) -> Result<Vec<u8>, String> {
        let path = self.cache_dir.join(key);
        let age = std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .ok()
            .map(|t| SystemTime::now().duration_since(t).unwrap_or_default());
        if let Some(age) = age
            && ttl.is_none_or(|ttl| age < ttl)
            && let Ok(body) = std::fs::read(&path)
        {
            return Ok(body);
        }
        match self.get(url) {
            Ok(body) => {
                let _ = crate::state::write_atomic(&path, &body);
                Ok(body)
            }
            // offline: a stale copy beats no tab at all.
            Err(e) => std::fs::read(&path).map_err(|_| e),
        }
    }

    fn get(&self, url: &str) -> Result<Vec<u8>, String> {
        let mut gate = GATE.lock().unwrap();
        if let Some(last) = *gate {
            let wait = (last + INTERVAL).saturating_duration_since(Instant::now());
            std::thread::sleep(wait);
        }
        *gate = Some(Instant::now());
        drop(gate);

        match self.agent.get(url).header("Accept", "application/json").call() {
            Ok(mut resp) => resp
                .body_mut()
                .with_config()
                .limit(64 << 20)
                .read_to_vec()
                .map_err(|e| e.to_string()),
            // cloudfront answers 403 for missing objects.
            Err(ureq::Error::StatusCode(404 | 403)) => Err("não encontrado no Songsterr".into()),
            Err(e) => Err(e.to_string()),
        }
    }
}

fn meta_key(song_id: i64) -> String {
    format!("meta/{song_id}.json")
}

fn parse_meta(raw: &[u8]) -> Result<SongMeta, String> {
    serde_json::from_slice(raw).map_err(|e| format!("meta ilegível: {e}"))
}

// a songsterr song URL ends in "-s<songId>", e.g. .../metallica-nothing-else-matters-tab-s439171
pub fn parse_song_id(text: &str) -> Option<i64> {
    let text = text.trim();
    if let Ok(id) = text.parse::<i64>() {
        return (id > 0).then_some(id);
    }
    let rest = text.strip_prefix("https://").or_else(|| text.strip_prefix("http://"))?;
    let (host, path) = rest.split_once('/')?;
    if !host.ends_with("songsterr.com") {
        return None;
    }
    let path = path.split(['?', '#']).next().unwrap_or("").trim_end_matches('/');
    let tail = &path[path.rfind("-s")? + 2..];
    // "-s<songId>" may carry a track as "t<n>".
    let digits = tail.split('t').next().unwrap_or("");
    let rest_ok = tail[digits.len()..].strip_prefix('t').is_none_or(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()));
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) || !rest_ok {
        return None;
    }
    digits.parse().ok()
}

fn hash(text: &str) -> String {
    hex::encode(Sha256::digest(text.as_bytes()))
}

// Uri.EscapeDataString: everything but the unreserved characters.
fn escape(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_songs_read_back() {
        let dir = std::env::temp_dir().join(format!("tabjam-saved-{}", std::process::id()));
        let client = Client::new(dir.join("cache"), dir.join("tabs"));
        let meta = serde_json::json!({"songId": 7, "revisionId": 1, "title": "T", "hasPlayer": true, "image": "x",
            "tracks": [{"name": "Guitar", "instrumentId": 30}]});
        let file = SavedSong { meta, parts: vec![serde_json::json!({"measures": []})] };
        crate::state::write_atomic(&client.saved_path(7), &serde_json::to_vec(&file).unwrap()).unwrap();
        let song = client.saved(7).expect("read from the saved file");
        assert_eq!((song.meta.title.as_str(), song.parts.len()), ("T", 1));
        // a file whose tracks do not match its meta is not trusted.
        let broken = SavedSong { meta: file.meta.clone(), parts: vec![] };
        crate::state::write_atomic(&client.saved_path(7), &serde_json::to_vec(&broken).unwrap()).unwrap();
        assert!(client.saved(7).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn song_ids() {
        assert_eq!(parse_song_id("439171"), Some(439171));
        assert_eq!(parse_song_id("https://www.songsterr.com/a/wsa/metallica-nothing-else-matters-tab-s439171"), Some(439171));
        assert_eq!(parse_song_id("https://www.songsterr.com/a/wsa/metallica-nothing-else-matters-tab-s439171t2/"), Some(439171));
        assert_eq!(parse_song_id("https://example.com/x-s12"), None);
        assert_eq!(parse_song_id("metallica"), None);
    }
}

//! Asks Claude, through the `claude` CLI in print mode, how to set the Tank-G for a song, and keeps each answer on
//! disk ($XDG_CACHE_HOME/tabjam/tone) so a song is asked about once per track. `TABJAM_CLAUDE` names the CLI when it
//! is not on the PATH or in ~/.local/bin. Tests answer through `ToneAdvisor::answering` instead, so they never run
//! the CLI.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::preset::{BLOCKS, Preset};
use super::tankg::PRESET_COUNT;

/// The song and track a tone is asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToneRequest {
    pub song_id: i64,
    pub title: String,
    pub artist: String,
    pub track: String,
    pub instrument: String,
}

impl ToneRequest {
    /// The song and track: a song's tracks sound different, so each gets its own tone, and the volume found for a
    /// tone is remembered under the same key.
    pub fn key(&self) -> String {
        let track: String = self.track.chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).collect();
        format!("{}-{track}", self.song_id)
    }
}

/// A Tank-G setting for one song: bytes 0–17 of a preset (switches and knobs) and a few words on the sound it aims
/// for (asked for, not kept). Bytes 18–20 are not understood and stay as they are on the pedal.
#[derive(Clone, Debug)]
pub struct ToneAdvice {
    pub bytes: BTreeMap<usize, u8>,
}

impl ToneAdvice {
    pub fn apply_to(&self, p: &Preset) -> Preset {
        let mut result = p.clone();
        for (&offset, &value) in &self.bytes {
            result[offset] = value;
        }
        result
    }

    // reads the answer shaped by `schema`; None when it does not fit the blocks.
    pub fn parse(answer: &Value) -> Option<ToneAdvice> {
        let mut bytes = BTreeMap::new();
        for block in &BLOCKS {
            let values = answer.get(block.name)?;
            let on = values.get("on")?.as_bool()?;
            if let Some(offset) = block.switch_offset {
                bytes.insert(offset, on as u8);
            }
            for control in block.controls {
                let value = values.get(control.label)?;
                let shown = match control.names {
                    Some(names) => control.min + names.iter().position(|n| Some(*n) == value.as_str())? as i32,
                    None => i32::try_from(value.as_i64()?).ok()?,
                };
                if shown < control.min || shown > control.max {
                    return None;
                }
                bytes.insert(control.offset, control.stored(shown));
            }
            // GATE and CAB have no switch: they are off at 0, as on the pedal's knobs.
            if block.switch_offset.is_none() && !on {
                bytes.insert(block.controls[0].offset, 0);
            }
        }
        answer.get("summary")?.as_str()?;
        Some(ToneAdvice { bytes })
    }
}

// bumped when the blocks or the prompt change, so older answers are asked again.
const VERSION: &str = "v4";
const MODEL: &str = "sonnet";
const TIMEOUT: Duration = Duration::from_secs(120);

/// Answers in place of the CLI: the structured output for a request, or why there is none.
pub type Answerer = Arc<dyn Fn(&ToneRequest) -> Result<Value, String> + Send + Sync>;

#[derive(Clone)]
pub struct ToneAdvisor {
    cache_dir: PathBuf,
    answerer: Option<Answerer>,
}

impl Default for ToneAdvisor {
    fn default() -> Self {
        ToneAdvisor { cache_dir: crate::state::cache_dir().join("tone"), answerer: None }
    }
}

impl ToneAdvisor {
    /// An advisor whose answers come from `answer` instead of the `claude` CLI, cached in `cache_dir` as Claude's
    /// would be.
    #[cfg(test)]
    pub fn answering(
        cache_dir: PathBuf,
        answer: impl Fn(&ToneRequest) -> Result<Value, String> + Send + Sync + 'static,
    ) -> ToneAdvisor {
        ToneAdvisor { cache_dir, answerer: Some(Arc::new(answer)) }
    }

    fn cache_path(&self, r: &ToneRequest) -> PathBuf {
        self.cache_dir.join(format!("{VERSION}-{}.json", r.key()))
    }

    pub fn cached(&self, r: &ToneRequest) -> Option<ToneAdvice> {
        ToneAdvice::parse(&crate::state::load_json::<Value>(&self.cache_path(r))?)
    }

    // blocking: run it off the UI thread. `cancelled` is checked while the CLI runs.
    pub fn ask(&self, r: &ToneRequest, cancelled: &dyn Fn() -> bool) -> Result<ToneAdvice, String> {
        let answer = match &self.answerer {
            Some(answer) => answer(r)?,
            None => self.run_claude(&prompt(r), cancelled)?,
        };
        let advice = ToneAdvice::parse(&answer).ok_or("a resposta do Claude não cabe nos controles da Tank-G")?;
        crate::state::write_atomic(&self.cache_path(r), answer.to_string().as_bytes()).map_err(|e| e.to_string())?;
        Ok(advice)
    }

    // no tools, no settings, no MCP and no saved session: one structured answer and nothing else. It runs in the
    // cache directory so no project CLAUDE.md is read along.
    fn run_claude(&self, prompt: &str, cancelled: &dyn Fn() -> bool) -> Result<Value, String> {
        std::fs::create_dir_all(&self.cache_dir).map_err(|e| e.to_string())?;
        let mut child = Command::new(find_claude()?)
            .current_dir(&self.cache_dir)
            .args(["-p", "--output-format", "json", "--model", MODEL, "--tools", "", "--setting-sources", ""])
            .args(["--strict-mcp-config", "--no-session-persistence"])
            .args(["--system-prompt", "You are a guitar tone expert. Answer only with the structured output asked for."])
            .args(["--json-schema", &schema(), prompt])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("o claude não abriu: {e}"))?;
        let mut stdout = child.stdout.take().unwrap();
        let mut stderr = child.stderr.take().unwrap();
        let out = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = stdout.read_to_string(&mut s);
            s
        });
        let err = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = stderr.read_to_string(&mut s);
            s
        });
        let start = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                break status;
            }
            if cancelled() || start.elapsed() > TIMEOUT {
                let _ = child.kill();
                let _ = child.wait();
                return Err(if cancelled() { "cancelado".into() } else { "o claude não respondeu em 2 minutos".into() });
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        let output = out.join().unwrap_or_default();
        let root: Value = serde_json::from_str(&output)
            .map_err(|_| format!("o claude saiu com {} sem resposta em JSON", status.code().unwrap_or(-1)))?;
        let failed = root.get("is_error").and_then(Value::as_bool).unwrap_or(false);
        match root.get("structured_output") {
            Some(answer @ Value::Object(_)) if !failed => Ok(answer.clone()),
            _ => {
                let why = match root.get("result") {
                    Some(r) => r.as_str().map(str::to_owned).unwrap_or_else(|| r.to_string()),
                    None => err.join().unwrap_or_default(),
                };
                Err(format!("o claude não respondeu: {}", why.trim()))
            }
        }
    }
}

/// The Tank-G's factory preamps by `Tipo`, from the M-Vave manual's chart (as copied by the tank-g-controller
/// project): the model each is based on and how much it breaks up. `None` is a slot whose sound is not known: M-EFCS
/// stored a community amp capture in slot 2 while the protocol was captured on 2026-10-09, and it may still be there.
const AMPS: [Option<&str>; 9] = [
    Some("VOX AC30HW Normal: British clean, bright and articulate"),
    None,
    Some("Bogner Shiva: boutique overdrive, warm smooth mids"),
    Some("Marshall JTM45 OD: vintage overdrive, dynamic"),
    Some("Marshall Plexi 100: saturated crunch, 60s/70s rock"),
    Some("Marshall JCM800: classic hard rock distortion"),
    Some("EVH 5150 Lead: modern high gain"),
    Some("ENGL Powerball: modern European high gain"),
    Some("Mesa Boogie Dual Rectifier: heavy modern high gain"),
];

/// The factory cabinet IRs by `IR`, from the same chart. Slot 3 may hold the community IR M-EFCS stored there on
/// 2026-10-09.
const IRS: [Option<&str>; 8] = [
    Some("VHT Deliverance 4x12"),
    Some("Sperimental 4x12"),
    None,
    Some("Mesa Boogie 4x12"),
    Some("Fender Champ 1x8"),
    Some("Fender Pro Junior 1x10"),
    Some("Marshall 1960 V30 4x12"),
    Some("Diezel V30 4x12"),
];

/// The preamp model `n` (1–9) as the editor's combo names it.
pub fn amp_name(n: i32) -> String {
    slot_name(&AMPS, n, "captura")
}

/// The cabinet IR `n` (1–8) as the editor's combo names it.
pub fn ir_name(n: i32) -> String {
    slot_name(&IRS, n, "IR do usuário")
}

// the model's name before the colon, or what the slot may hold when its sound is not known.
fn slot_name(slots: &[Option<&str>], n: i32, unknown: &str) -> String {
    match usize::try_from(n - 1).ok().and_then(|i| slots.get(i)) {
        Some(Some(name)) => format!("{n} · {}", name.split(':').next().unwrap_or(name)),
        Some(None) => format!("{n} · {unknown}"),
        None => n.to_string(),
    }
}

// the slots a tone may pick: the ones whose sound is known.
fn known(slots: &[Option<&str>]) -> Vec<i32> {
    (1..).zip(slots).filter(|(_, name)| name.is_some()).map(|(n, _)| n).collect()
}

fn listed(slots: &[Option<&str>]) -> String {
    (1..)
        .zip(slots)
        .filter_map(|(n, name)| name.map(|name| format!("    {n}. {name}")))
        .collect::<Vec<_>>()
        .join("\n")
}

// one object per block, with `on` and the controls as the panel shows them.
pub fn schema() -> String {
    let mut properties = serde_json::Map::new();
    properties.insert("summary".into(), json!({ "type": "string" }));
    let mut required = vec![json!("summary")];
    for block in &BLOCKS {
        let mut controls = serde_json::Map::new();
        controls.insert("on".into(), json!({ "type": "boolean" }));
        let mut names = vec![json!("on")];
        for c in block.controls {
            controls.insert(
                c.label.into(),
                match (c.names, block.name, c.label) {
                    (Some(options), _, _) => json!({ "type": "string", "enum": options }),
                    (None, "AMP", "Tipo") => json!({ "type": "integer", "enum": known(&AMPS) }),
                    (None, "CAB", "IR") => json!({ "type": "integer", "enum": known(&IRS) }),
                    _ => json!({ "type": "integer", "minimum": c.min, "maximum": c.max }),
                },
            );
            names.push(json!(c.label));
        }
        properties.insert(
            block.name.into(),
            json!({ "type": "object", "properties": controls, "required": names, "additionalProperties": false }),
        );
        required.push(json!(block.name));
    }
    json!({ "type": "object", "properties": properties, "required": required, "additionalProperties": false }).to_string()
}

fn prompt(r: &ToneRequest) -> String {
    format!(
        r#"Suggest how to set an M-Vave Tank-G multi-effects pedal so a guitarist practicing along gets close
to the recorded tone of this part:

Song: "{}" by {}
Part: {}

The part's name is the tab's track name, written by whoever made the tab: words like "Lead" or
"Main" there do not mean the part is a solo or distorted. "{}" is only the MIDI sound the tab
site plays the track with, not the recorded tone, so do not take gain from it. Judge the tone
from what you know of the recording.

The Tank-G chain is GATE, AMP, MOD, DLY, REV, CAB, and the answer fills one object per block:
- GATE: noise gate; `Limiar` is the threshold, 1–100. `on` false turns it off. A gate cuts the
  tail of ringing notes, so leave it off for clean and edge-of-breakup parts and turn it on only
  for high-gain parts, where it keeps the hiss down between phrases.
- AMP: preamp. `Tipo` picks the preamp model, one of these (the only ones you may use):
{}
  Pick the model closest to the amp and the amount of breakup on the recording: a clean part
  gets a clean model, not a drive model with the Gain turned down. Gain, Treble, Middle, Bass
  and Volume go 0–127 (factory presets sit between about 40 and 115); Gain is relative to the
  model, so a clean model takes more of it before it breaks up. Keep Volume between 70 and 95
  so the level does not jump between songs.
- MOD: Chorus, Phaser or Tremolo in `FX`, with `Speed` 0–100.
- DLY: `Mix` 1–100 (wet amount) and `Time` 0–100 (repeat time).
- REV: `Decay` 1–100 and `Mix` 0–100.

The effect knobs are far stronger than their numbers suggest. The 36 factory presets set REV
to Decay 4–10 with Mix 1–9 (Mix 1 in most), DLY to Mix 7 or 20 with Time 30–35, and MOD Speed
to 0–5; a REV Mix of 20 is already a huge wash. Turn MOD, DLY and REV off unless that effect is
clearly audible on the recording's guitar: a dry recording gets them off, not set low. When
one is on, stay within the factory amounts above.
- CAB: `IR` picks the cabinet impulse response, one of these (the only ones you may use):
{}
  Match the cabinet to the amp on the recording. `on` false bypasses the cabinet; keep it on,
  since the pedal goes to headphones or an interface.

The guitarist plays one sound for the whole song, so pick the setting for the part's main
riff or rhythm, which fills most of the song, rather than for a solo or a short louder section.
Set Gain from how much the recorded guitar actually breaks up: clean and edge-of-breakup parts
stay low, and only parts that are clearly distorted on the record get high gain. Write
`summary` in Brazilian Portuguese, two or three plain sentences without markdown: the amp and
cabinet you picked and why, and the guitar's pickup and tone settings that help."#,
        r.title,
        r.artist,
        r.track,
        r.instrument,
        listed(&AMPS),
        listed(&IRS)
    )
}

fn find_claude() -> Result<PathBuf, String> {
    if let Ok(set) = std::env::var("TABJAM_CLAUDE")
        && !set.is_empty()
    {
        return Ok(set.into());
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain([crate::state::home().join(".local").join("bin")])
        .map(|d| d.join("claude"))
        .find(|p| p.is_file())
        .ok_or_else(|| "o comando claude não foi encontrado (TABJAM_CLAUDE indica onde está)".into())
}

/// The "tuning automático" flag and the preset to go back to, with the level measured on that preset (dB of the
/// pedal's USB sound) and the AMP Volume each song's tone matched it at; a missing or broken file means off. Written
/// in the earlier .NET version's shape, PascalCase, so its file carries over.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "PascalCase")]
pub struct ToneSlotState {
    pub auto: bool,
    pub back: Option<usize>,
    #[serde(default)]
    pub reference: Option<f64>,
    #[serde(default)]
    pub volumes: Option<BTreeMap<String, i32>>,
}

impl ToneSlotState {
    pub fn load(path: &Path) -> ToneSlotState {
        let mut state: ToneSlotState = crate::state::load_json(path).unwrap_or_default();
        if state.back.is_some_and(|b| b >= PRESET_COUNT) {
            state.back = None;
        }
        state
    }

    pub fn save(&self, path: &Path) {
        crate::state::save_json(path, self);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_slots_are_left_out() {
        let schema: Value = serde_json::from_str(&schema()).unwrap();
        assert_eq!(schema["properties"]["AMP"]["properties"]["Tipo"]["enum"], json!([1, 3, 4, 5, 6, 7, 8, 9]));
        assert_eq!(schema["properties"]["CAB"]["properties"]["IR"]["enum"], json!([1, 2, 4, 5, 6, 7, 8]));
        let text = prompt(&ToneRequest {
            song_id: 439,
            title: "Californication".into(),
            artist: "Red Hot Chili Peppers".into(),
            track: "Rhythm Guitar".into(),
            instrument: "Electric Guitar (clean)".into(),
        });
        assert!(text.contains("    1. VOX AC30HW Normal") && !text.contains("Twin") && !text.contains("Electrovoice"));
        assert!(text.contains("    5. Fender Champ 1x8") && !text.contains("{}"));
    }
}

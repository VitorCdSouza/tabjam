//! What the listener hears now, which is not what the player renders now: the samples written in the playback
//! callback reach the ear a while later. On wired speakers that is a few ms; on Bluetooth headphones PipeWire
//! reports a quarter of a second or more, enough for the cursor to run visibly ahead of the music.
//!
//! `output_latency` asks PipeWire (through `pw-dump`) how late the app's playback stream is heard: the latency it
//! propagates up from the sink to the stream's node, plus one cycle of the graph. `Heard` turns that into the song's
//! position at the ear: every chunk the callback renders leaves a mark of when it will be heard and where in the song
//! it starts, and the position between marks moves at the song's rate.

use std::collections::VecDeque;
use std::process::Command;
use std::time::{Duration, Instant};

use serde_json::Value;

// the marks kept at most: one per callback while nothing changes is far fewer, as continuous marks are skipped.
const MAX_MARKS: usize = 256;

#[derive(Clone, Copy, Debug)]
struct Mark {
    // when this sample of the song reaches the ear, and how fast the song moves from there, in its samples a second.
    when: Instant,
    sample: f64,
    rate: f64,
}

/// The song's position at the listener's ear, from the marks the playback callback leaves.
#[derive(Default)]
pub struct Heard {
    marks: VecDeque<Mark>,
}

impl Heard {
    /// The song stands on `sample` from now on, whatever was still on its way: a seek, a start, a load.
    pub fn hold(&mut self, now: Instant, sample: f64) {
        self.marks.clear();
        self.marks.push_back(Mark { when: now, sample, rate: 0.0 });
    }

    /// From `when` on, the ear hears the song from `sample`, moving `rate` samples a second. A mark that only says
    /// what the last one already does is left out.
    pub fn mark(&mut self, when: Instant, sample: f64, rate: f64) {
        if let Some(last) = self.marks.back() {
            if when < last.when {
                return;
            }
            let expected = last.sample + when.duration_since(last.when).as_secs_f64() * last.rate;
            if last.rate == rate && (expected - sample).abs() < 2.0 {
                return;
            }
        }
        if self.marks.len() >= MAX_MARKS {
            self.marks.pop_front();
        }
        self.marks.push_back(Mark { when, sample, rate });
    }

    /// The song's sample at the ear at `now`, or none before any mark.
    pub fn at(&mut self, now: Instant) -> Option<f64> {
        while self.marks.len() > 1 && self.marks[1].when <= now {
            self.marks.pop_front();
        }
        let m = *self.marks.front()?;
        if m.when > now {
            return Some(m.sample);
        }
        // the song moves only up to where the next mark takes over: a stop or a jump lands on its sample.
        let mut elapsed = now.duration_since(m.when).as_secs_f64();
        if let Some(next) = self.marks.get(1) {
            elapsed = elapsed.min(next.when.duration_since(m.when).as_secs_f64());
        }
        Some(m.sample + elapsed * m.rate)
    }
}

/// How late this process's playback is heard, from PipeWire; none without `pw-dump` or without a stream of ours.
pub fn output_latency() -> Option<Duration> {
    let out = Command::new("pw-dump").output().ok()?;
    if !out.status.success() {
        return None;
    }
    let dump: Value = serde_json::from_slice(&out.stdout).ok()?;
    latency_in(&dump, std::process::id())
}

// the playback latency of process `pid`'s stream in a pw-dump: its node's downstream latency and one graph cycle.
// Without a stream of the process's own (it closes when the song has been quiet), the default sink's.
fn latency_in(dump: &Value, pid: u32) -> Option<Duration> {
    let objects = dump.as_array()?;
    let props = |o: &Value| o.pointer("/info/props").cloned().unwrap_or(Value::Null);
    let num = |v: Option<&Value>| -> Option<f64> {
        let v = v?;
        v.as_f64().or_else(|| v.as_str()?.trim().parse().ok())
    };
    let ours = |p: &Value| num(p.get("application.process.id")) == Some(pid as f64);
    let clients: Vec<f64> = objects
        .iter()
        .filter(|o| o["type"] == "PipeWire:Interface:Client" && ours(&props(o)))
        .filter_map(|o| o["id"].as_f64())
        .collect();
    let metadata = |name: &str, key: &str| -> Option<Value> {
        let m = objects.iter().find(|o| o["type"] == "PipeWire:Interface:Metadata" && o["props"]["metadata.name"] == name)?;
        let entry = m["metadata"].as_array()?.iter().find(|e| e["key"] == key)?;
        Some(entry["value"].clone())
    };
    let setting = |key: &str| num(metadata("settings", key).as_ref()).filter(|v| *v > 0.0);
    let rate = setting("clock.force-rate").or_else(|| setting("clock.rate")).unwrap_or(48_000.0);
    let mut quantum = setting("clock.force-quantum").or_else(|| setting("clock.quantum")).unwrap_or(1024.0);

    let node = objects
        .iter()
        .find(|o| {
            let p = props(o);
            o["type"] == "PipeWire:Interface:Node"
                && p["media.class"] == "Stream/Output/Audio"
                && (ours(&p) || num(p.get("client.id")).is_some_and(|c| clients.contains(&c)))
        })
        .or_else(|| {
            let sink = metadata("default", "default.audio.sink")?;
            let name = sink["name"].as_str()?.to_string();
            objects.iter().find(|o| o["type"] == "PipeWire:Interface:Node" && props(o)["node.name"] == name.as_str())
        })?;
    // the node asks for a shorter cycle than the graph's default ("256/48000"): the graph runs at the shortest asked.
    if setting("clock.force-quantum").is_none()
        && let Some((q, r)) = props(node)["node.latency"].as_str().and_then(|l| l.split_once('/'))
        && let (Ok(q), Ok(r)) = (q.parse::<f64>(), r.parse::<f64>())
        && r > 0.0
    {
        quantum = quantum.min(q * rate / r);
    }
    let downstream = node
        .pointer("/info/params/Latency")?
        .as_array()?
        .iter()
        .find(|l| l["direction"] == "Input")
        .map(|l| {
            let get = |k: &str| l[k].as_f64().unwrap_or(0.0);
            get("maxQuantum") * quantum / rate + get("maxRate") / rate + get("maxNs") / 1e9
        })
        .unwrap_or(0.0);
    Some(Duration::from_secs_f64(downstream + quantum / rate))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn dump(our_node: bool) -> Value {
        let mut objects = vec![
            json!({"id": 30, "type": "PipeWire:Interface:Metadata", "props": {"metadata.name": "settings"},
                   "metadata": [{"key": "clock.rate", "value": "48000"}, {"key": "clock.quantum", "value": "1024"},
                                {"key": "clock.force-quantum", "value": "0"}]}),
            json!({"id": 31, "type": "PipeWire:Interface:Metadata", "props": {"metadata.name": "default"},
                   "metadata": [{"key": "default.audio.sink", "value": {"name": "bluez_output.x"}}]}),
            json!({"id": 89, "type": "PipeWire:Interface:Node", "info": {
                "props": {"node.name": "bluez_output.x", "media.class": "Audio/Sink"},
                "params": {"Latency": [{"direction": "Input", "minQuantum": 0.0, "maxQuantum": 0.0, "minRate": 0,
                                        "maxRate": 0, "minNs": 264854166, "maxNs": 264854166}]}}}),
            json!({"id": 100, "type": "PipeWire:Interface:Client", "info": {"props": {"application.process.id": 4242}}}),
        ];
        if our_node {
            objects.push(json!({"id": 101, "type": "PipeWire:Interface:Node", "info": {
                "props": {"media.class": "Stream/Output/Audio", "client.id": 100, "node.latency": "256/44100"},
                "params": {"Latency": [{"direction": "Input", "minQuantum": 0.0, "maxQuantum": 1.0, "minRate": 0,
                                        "maxRate": 0, "minNs": 264854166, "maxNs": 264854166}]}}}));
        }
        Value::Array(objects)
    }

    #[test]
    fn our_stream_counts_its_own_latency_and_a_cycle() {
        let l = latency_in(&dump(true), 4242).unwrap().as_secs_f64();
        // 256 frames at 44.1 kHz is ~278.6 at 48 kHz: one cycle downstream, one written ahead, plus the headphones.
        let cycle = 256.0 / 44100.0;
        assert!((l - (0.264854166 + 2.0 * cycle)).abs() < 1e-6, "{l}");
    }

    #[test]
    fn without_a_stream_the_default_sink_says() {
        let l = latency_in(&dump(false), 4242).unwrap().as_secs_f64();
        assert!((l - (0.264854166 + 1024.0 / 48000.0)).abs() < 1e-6, "{l}");
    }

    #[test]
    fn heard_follows_the_marks() {
        let t = Instant::now();
        let ms = |d: u64| t + Duration::from_millis(d);
        let mut h = Heard::default();
        h.hold(t, 1000.0);
        // the music reaches the ear 250 ms later, at 44.1 kHz, then stops on sample 10_000.
        h.mark(ms(250), 1000.0, 44100.0);
        h.mark(ms(260), 1441.0, 44100.0);
        h.mark(ms(450), 10_000.0, 0.0);
        assert_eq!(h.at(ms(100)), Some(1000.0));
        assert!((h.at(ms(350)).unwrap() - (1000.0 + 0.1 * 44100.0)).abs() < 1.0);
        assert_eq!(h.at(ms(900)), Some(10_000.0));
    }

    #[test]
    fn a_jump_back_lands_on_its_sample() {
        let t = Instant::now();
        let ms = |d: u64| t + Duration::from_millis(d);
        let mut h = Heard::default();
        h.mark(t, 0.0, 44100.0);
        h.mark(ms(100), 500.0, 44100.0);
        // just before the jump the song reaches 100 ms worth, not past it.
        assert!((h.at(ms(99)).unwrap() - 0.099 * 44100.0).abs() < 1.0);
        assert!((h.at(ms(110)).unwrap() - (500.0 + 441.0)).abs() < 1.0);
    }
}

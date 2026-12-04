//! `tabjam --selftest <outdir>` checks the pieces without a window: songsterr to score and timeline, the chord
//! shapes, the pitch detector on synthetic strings and the SDL device list. `tabjam --listen <name> <seconds>` prints
//! what the tracker hears on one input.

use std::time::Duration;

use crate::audio::input::{Heard, Input, InputChannel};
use crate::audio::pitch::{self, synthetic};
use crate::audio::sdl;
use crate::music::note_name;
use crate::songsterr::Client;
use crate::{chords, score, timeline};

pub fn run(out_dir: &str) -> i32 {
    let _ = std::fs::create_dir_all(out_dir);
    let mut failures = 0;

    match Client::default().load(439171) {
        Ok(song) => {
            let score = score::build(&song, Default::default());
            let timeline = timeline::Timeline::new(&score);
            let events = timeline::midi(&score, &timeline);
            println!(
                "score: {} / {}, {} tracks, {} bars, {} played, {} MIDI events, {}",
                score.title,
                score.artist,
                score.tracks.len(),
                score.master_bars.len(),
                timeline.bars.len(),
                events.len(),
                crate::music::format_time(timeline.end_ms)
            );
            let track = song.meta.popular_track.clamp(0, score.tracks.len() as i64 - 1) as usize;
            let beats = timeline.beats(&score, track);
            println!("track {track} '{}': {} beats played", score.tracks[track].name, beats.len());
            if beats.is_empty() || events.is_empty() {
                failures += 1;
            }
        }
        Err(e) => {
            println!("songsterr: {e}");
            failures += 1;
        }
    }

    // chord shapes from their names, written from the low string up as chord books do; fingers after the slash.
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
        let got = match chords::shape(name, &standard) {
            None => "none".to_owned(),
            Some(s) => {
                let frets: String = s.frets.iter().rev().map(|f| if *f < 0 { "x".into() } else { f.to_string() }).collect();
                let fingers: String = s
                    .fingers
                    .iter()
                    .rev()
                    .zip(s.frets.iter().rev())
                    .map(|(g, f)| if *f < 0 { "x".into() } else { g.to_string() })
                    .collect();
                format!("{frets}/{fingers}")
            }
        };
        let ok = got == want;
        failures += !ok as i32;
        println!("chord: {name} -> {got} {}", if ok { "ok".into() } else { format!("FAIL (want {want})") });
    }

    // a plucked string: fundamental plus decaying harmonics, the shape YIN has to cope with.
    for (name, freq) in [("E2", 82.41), ("A2", 110.0), ("G3", 196.0), ("E4", 329.63), ("B4", 493.88)] {
        let frame = synthetic::pluck(freq, 44100, pitch::FRAME);
        let r = pitch::detect(&frame, &frame, 44100.0, &mut vec![0f32; pitch::TAU_MAX]);
        let got = note_name(r.midi().round() as i32);
        let ok = got == name;
        failures += !ok as i32;
        println!("yin: {name} {freq} Hz -> {:.2} Hz {got} conf {:.2} {}", r.freq, r.confidence, if ok { "ok" } else { "FAIL" });
    }

    // the same string picked again before it stops, then another note on it: every pick has to count, with its
    // pitch sure within a few frames of the pick.
    let picks = [(0.10, 329.63), (0.30, 329.63), (0.45, 392.0), (0.60, 392.0)];
    let (heard, started) = synthetic::strikes(&synthetic::picked(&picks, 44100, 0.8), 44100);
    for &(at, freq) in &picks {
        let first = heard.iter().find(|h| h.2 >= at);
        let name = note_name((69.0 + 12.0 * (freq / 440.0f64).log2()).round() as i32);
        let late = first.map(|f| (f.2 - at) * 1000.0).unwrap_or(f64::INFINITY);
        let ok = first.is_some_and(|f| note_name(f.1) == name) && late < 60.0;
        failures += !ok as i32;
        println!(
            "pick: {name} at {at:.2}s -> {} {late:.0} ms later {}",
            first.map(|f| note_name(f.1)).unwrap_or("-".into()),
            if ok { "ok" } else { "FAIL" }
        );
    }
    let mut counted: Vec<i32> = heard.iter().map(|h| h.0).collect();
    counted.dedup();
    let ok = counted.len() == picks.len() && started as usize == picks.len();
    failures += !ok as i32;
    println!("picks: {} of {} {}", counted.len(), picks.len(), if ok { "ok" } else { "FAIL" });

    // a low string left ringing is one note: its hops differ with its period, which must not read as picks.
    for (name, freq) in [("E2", 82.41), ("A2", 110.0)] {
        let starts = synthetic::strikes(&synthetic::picked(&[(0.05, freq)], 44100, 1.5), 44100).1;
        failures += (starts != 1) as i32;
        println!("ringing: {name} -> {starts} notes {}", if starts == 1 { "ok" } else { "FAIL" });
    }

    match sdl::recording_devices() {
        Ok(devices) => devices.iter().for_each(|(id, name)| println!("input {id}: {name}")),
        Err(e) => println!("sdl: {e}"),
    }

    println!("{}", if failures == 0 { "selftest ok".to_owned() } else { format!("selftest: {failures} failures") });
    (failures > 0) as i32
}

pub fn listen(name_part: &str, seconds: u64) -> i32 {
    let devices = match sdl::recording_devices() {
        Ok(d) => d,
        Err(e) => {
            println!("sdl: {e}");
            return 1;
        }
    };
    let Some((id, name)) = devices.into_iter().find(|d| d.1.to_lowercase().contains(&name_part.to_lowercase())) else {
        println!("no input matching '{name_part}'");
        return 1;
    };
    println!("listening to {name} for {seconds}s");
    let input = match Input::open(id, InputChannel::Mix, || {}) {
        Ok(i) => i,
        Err(e) => {
            println!("{e}");
            return 1;
        }
    };
    let end = std::time::Instant::now() + Duration::from_secs(seconds);
    let mut peak = 0f64;
    while std::time::Instant::now() < end {
        peak = peak.max(input.last.lock().unwrap().rms);
        while let Some(h) = input.try_recv() {
            if let Heard::Note(n) = h {
                println!("{:7.3}s {:<4} {:+5.0}¢ conf {:.2}", n.time.as_secs_f64(), n.name(), n.cents, n.confidence);
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    println!("peak rms {peak:.4}");
    0
}

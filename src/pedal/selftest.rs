//! `tabjam --pedal-selftest` checks the Tank-G code without the pedal: the frames against mv.py and the M-EFCS
//! captures, then the client against the simulator, its guards included. `tabjam --pedal-probe` only reads from the
//! real pedal: version, register, live block, table. `tabjam --pedal-hwtest` runs the panel's writes on the real
//! pedal, on 2A and up only, and puts everything back.

use std::collections::BTreeMap;

use super::frame;
use super::loudness::{Loudness, next_volume};
use super::preset::{self, Preset};
use super::rawmidi::AlsaRawMidi;
use super::sim::SimulatedTankG;
use super::tankg::{self, PRESET_COUNT, PedalError, TankG, decode_register, from_table, slot_address};
use super::tone::{ToneAdvice, ToneSlotState, schema};

struct Checks(usize);

impl Checks {
    fn check(&mut self, ok: bool, what: &str) {
        if !ok {
            self.0 += 1;
        }
        println!("{} {what}", if ok { "ok  " } else { "FAIL" });
    }
}

fn hex(s: &str) -> Vec<u8> {
    hex::decode(s.replace(' ', "")).unwrap()
}

pub fn run() -> i32 {
    let mut c = Checks(0);

    // sysex from `python3 mv.py enc …` and `mv.py read 04 20000000 4`.
    c.check(frame::to_sysex(&frame::version()) == hex("F0 00 32 45 00 00 00 40 7F F7"), "version sysex");
    c.check(
        frame::to_sysex(&frame::read(4, 0x2000_0000, 4)) == hex("F0 00 32 0D 41 00 00 00 02 00 00 00 00 42 00 00 00 57 01 F7"),
        "register read sysex",
    );
    c.check(
        frame::to_sysex(&frame::write(4, 0xE000_0004, &[1])) == hex("F0 00 32 09 49 00 00 00 02 04 00 00 00 1E 00 00 00 01 2A 00 F7"),
        "load 2A sysex",
    );

    // raw frames of the capture's save of 2A.
    let block = hex("01 01 01 01 00 02 53 2B 57 4C 5C 02 05 13 23 09 0F 02 00 00 00");
    c.check(
        frame::write(4, slot_address(4), &block)
            == hex("00 59 22 1D 00 00 04 56 00 00 00 15 00 00 01 01 01 01 00 02 53 2B 57 4C 5C 02 05 13 23 09 0F 02 00 00 00 B6"),
        "store 2A frame",
    );
    c.check(frame::write(4, 0xF000_0000, &[]) == hex("00 59 22 08 00 00 04 00 00 00 F0 00 00 00 0B"), "commit frame");
    c.check(frame::write(4, 0x1000_0004, &block[4..18]).len() == 6 + 8 + 14 + 1, "knobs frame length");

    // a reply from the capture: the live block of 2A.
    let reply = hex("00 59 23 1D 00 00 04 00 00 00 10 15 00 00 01 01 01 01 00 02 53 2B 57 4C 5C 02 05 13 23 09 0F 02 00 00 00 FC");
    let parsed = frame::parse(&frame::unpack(&frame::pack(&reply)));
    c.check(
        parsed.is_some_and(|(op, payload)| {
            op == 0x23 && frame::parse_memory(&payload).is_some_and(|m| m.address == 0x1000_0000 && m.data == block)
        }),
        "live reply parses",
    );
    let mut bad = reply.clone();
    *bad.last_mut().unwrap() ^= 1;
    c.check(frame::parse(&bad).is_none(), "bad checksum refused");

    let mut seed = 1u32;
    let mut round_trip = true;
    for n in (0..800).step_by(7) {
        let data: Vec<u8> = (0..n)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 24) as u8
            })
            .collect();
        let packed = frame::pack(&data);
        round_trip &= packed.iter().all(|b| *b < 0x80) && frame::unpack(&packed) == data;
    }
    c.check(round_trip, "base-128 round trip, 0–800 bytes");

    // register values read from the pedal on 2026-10-09.
    for (h, slot) in [("00000001", 0), ("01010001", 4), ("01010101", 5), ("02020201", 10), ("08080301", 35), ("00000101", 1)] {
        c.check(
            decode_register(&hex(h)).is_some_and(|r| r.slot == Some(slot) && !r.bypassed),
            &format!("register {h} = {}", preset::name(slot)),
        );
    }
    c.check(
        decode_register(&hex("0202FF01")) == Some(tankg::Register { bank: 2, slot: None, bypassed: true }),
        "register 0202FF01 = bypass, bank 3",
    );
    c.check(decode_register(&hex("01020001")).is_none(), "register with two different banks is unknown");

    // a suggested tone as Claude answers it, shaped by the schema.
    let answer: serde_json::Value = serde_json::from_str(
        r#"{"GATE":{"on":false,"Limiar":20},"AMP":{"on":true,"Tipo":2,"Gain":40,"Treble":70,"Middle":60,"Bass":55,"Volume":80},
         "MOD":{"on":false,"FX":"Tremolo","Speed":30},"DLY":{"on":true,"Mix":10,"Time":30},"REV":{"on":true,"Decay":30,"Mix":20},
         "CAB":{"on":true,"IR":3},"summary":"limpo"}"#,
    )
    .unwrap();
    let applied = ToneAdvice::parse(&answer).map(|a| a.apply_to(&Preset::from_slice(&block).unwrap()));
    c.check(
        applied.is_some_and(|p| p.0.to_vec() == hex("01 00 01 01 00 01 28 46 3C 37 50 02 1E 09 1E 1D 14 03 00 00 00")),
        "suggested tone: switches, offsets, GATE off at 0, bytes 18–20 kept",
    );
    let partial: serde_json::Value = serde_json::from_str(r#"{"summary":"x","AMP":{"on":true}}"#).unwrap();
    c.check(ToneAdvice::parse(&partial).is_none(), "a tone missing blocks is refused");
    let schema: serde_json::Value = serde_json::from_str(&schema()).unwrap();
    c.check(schema["required"].as_array().is_some_and(|r| r.len() == 7), "tone schema asks for the summary and six blocks");

    // 9D's level: gaps between notes are left out, and the volume rises 3 dB a step at most.
    let mut heard = Loudness::default();
    for i in 0..60 {
        heard.push(if i % 2 == 0 { 0.1 } else { 0.001 });
    }
    c.check(heard.level().is_some_and(|l| (l + 20.0).abs() < 0.01), "level of 0.1 RMS playing with silent gaps is -20 dB");
    heard.clear();
    for _ in 0..23 {
        heard.push(0.1);
    }
    c.check(heard.level().is_none(), "no level before 24 played blocks");
    c.check(
        next_volume(80, 6.0) == 40 && next_volume(40, -10.0) == 57 && next_volume(120, -6.0) == 127 && next_volume(2, 40.0) == 1,
        "volume steps: 6 dB loud halves it, a quiet one rises 3 dB, within 1–127",
    );
    let state_path = std::env::temp_dir().join(format!("tabjam-tone-slot-{}.json", std::process::id()));
    let _ = std::fs::write(&state_path, r#"{"Auto":true,"Back":0}"#);
    c.check(
        ToneSlotState::load(&state_path) == ToneSlotState { auto: true, back: Some(0), reference: None, volumes: None },
        "older tone-slot.json still loads",
    );
    ToneSlotState { auto: true, back: Some(0), reference: Some(-18.5), volumes: Some(BTreeMap::from([("1-x".into(), 70)])) }
        .save(&state_path);
    let back = ToneSlotState::load(&state_path);
    c.check(
        back.reference == Some(-18.5) && back.volumes.is_some_and(|v| v.get("1-x") == Some(&70)),
        "reference and volumes saved",
    );
    let _ = std::fs::remove_file(&state_path);

    if let Err(e) = simulator_checks(&mut c) {
        c.check(false, &format!("simulator: {e}"));
    }

    println!("{}", if c.0 == 0 { "pedal selftest ok".to_owned() } else { format!("pedal selftest: {} failures", c.0) });
    (c.0 > 0) as i32
}

fn simulator_checks(c: &mut Checks) -> Result<(), PedalError> {
    let sim = SimulatedTankG::new(None);
    let table = |sim: &SimulatedTankG| sim.0.lock().unwrap().table.clone();
    let mut pedal = TankG::connect(Box::new(sim.clone()))?;
    c.check(pedal.version == "TANK-Gv2_097", &format!("version “{}”", pedal.version));
    c.check(pedal.read_table()? == table(&sim), "table read");

    // 1A is edited like any other preset.
    pedal.load(0)?;
    let mut live = pedal.read_live()?;
    live[6] = 77;
    pedal.save(0, &live)?;
    let t = table(&sim);
    c.check(from_table(&t, 0) == live && t[0] == 0xA5 && t[1] == 0x5A, "save 1A, header kept");

    pedal.sounding = None;
    c.check(matches!(pedal.write_knobs(&live), Err(PedalError::Refused(_))), "edits refused while the sounding preset is unknown");

    // 2A: live edit, save, save to, footswitch.
    pedal.load(4)?;
    live = pedal.read_live()?;
    c.check(live == from_table(&table(&sim), 4), "2A loads");
    live[6] = 60;
    live[4] = 30;
    pedal.write_knobs(&live)?;
    pedal.set_switch(1, true)?;
    live[1] = 1;
    c.check(Preset(sim.0.lock().unwrap().live) == live, "live edits reach the live block");
    pedal.save(4, &live)?;
    {
        let s = sim.0.lock().unwrap();
        c.check(from_table(&s.table, 4) == live && s.commits == 2 && s.sounding == 4, "save 2A");
    }
    pedal.save(9, &live)?;
    c.check(from_table(&table(&sim), 9) == live && sim.0.lock().unwrap().sounding == 9, "save to 3B");
    pedal.bypass()?;
    c.check(sim.0.lock().unwrap().bypassed, "bypass 3B");
    c.check(pedal.read_live()?.0.iter().all(|b| *b == 0), "live block reads zeros in bypass");
    c.check(matches!(pedal.write_knobs(&live), Err(PedalError::Refused(_))), "edits refused in bypass");
    c.check(matches!(pedal.store(9, &Preset([0; preset::SIZE])), Err(PedalError::Refused(_))), "an all-zero block is not stored");
    pedal.load(9)?;

    let register = pedal.read_register()?;
    sim.footswitch(2);
    c.check(pedal.read_register()? != register, "footswitch changes the register");
    c.check(sim.0.lock().unwrap().writes.iter().all(|w| w.0 >= slot_address(0)), "no write to the table header");
    Ok(())
}

pub fn probe() -> i32 {
    let Some(port) = AlsaRawMidi::find_port() else {
        println!("no Tank-G port (is the pedal passed through to the VM?)");
        return 1;
    };
    let result = (|| -> Result<(), String> {
        let midi = AlsaRawMidi::open(&port)?;
        let mut pedal = TankG::connect(Box::new(midi)).map_err(|e| e.to_string())?;
        println!("{port}: {}", pedal.version);
        println!("register {}", frame::hex(&pedal.read_register().map_err(|e| e.to_string())?));
        let live = pedal.read_live().map_err(|e| e.to_string())?;
        println!("live     {}", frame::hex(&live.0));
        let table = pedal.read_table().map_err(|e| e.to_string())?;
        for s in 0..PRESET_COUNT {
            let p = from_table(&table, s);
            println!("{}       {}{}", preset::name(s), frame::hex(&p.0), if p == live { "  = live" } else { "" });
        }
        Ok(())
    })();
    match result {
        Ok(()) => 0,
        Err(e) => {
            println!("{port}: {e}");
            1
        }
    }
}

// writes 2A and up only, and restores the presets it touched from a backup it takes first, then loads 1A.
pub fn hardware_test() -> i32 {
    let mut c = Checks(0);
    let Some(port) = AlsaRawMidi::find_port() else {
        println!("no Tank-G port");
        return 1;
    };
    let mut pedal = match AlsaRawMidi::open(&port).and_then(|m| TankG::connect(Box::new(m)).map_err(|e| e.to_string())) {
        Ok(p) => p,
        Err(e) => {
            println!("{port}: {e}");
            return 1;
        }
    };
    let backup = match pedal.read_table() {
        Ok(t) => t,
        Err(e) => {
            println!("backup: {e}");
            return 1;
        }
    };
    let dir = crate::state::home().join(".local/share/tabjam/tank-g");
    let path = dir.join(format!("auto-hwtest-{}.bin", stamp()));
    if std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&path, &backup)).is_err() {
        println!("could not write the backup to {}", path.display());
        return 1;
    }
    println!("backup {}", path.display());
    let pause = || std::thread::sleep(std::time::Duration::from_millis(150));
    let h = |b: &[u8]| frame::hex(b);
    let start_1a = pedal.read_register().unwrap_or_default();
    println!("register 1A {}", h(&start_1a));

    let run = |pedal: &mut TankG, c: &mut Checks| -> Result<(), PedalError> {
        for slot in [4, 5, 10, 35, 1] {
            pedal.load(slot)?;
            pause();
            let live = pedal.read_live()?;
            let register = pedal.read_register()?;
            c.check(decode_register(&register).and_then(|r| r.slot) == Some(slot), &format!("register {} = {}", h(&register), preset::name(slot)));
            c.check(live == from_table(&backup, slot), &format!("load {}: live = stored", preset::name(slot)));
        }
        pedal.load(4)?;
        pause();
        let mut edit = pedal.read_live()?;
        edit[6] = 60;
        pedal.write_knobs(&edit)?;
        pause();
        c.check(pedal.read_live()?[6] == 60, "2A gain 83 -> 60 live");
        edit[1] = 0;
        pedal.set_switch(1, false)?;
        pause();
        c.check(pedal.read_live()? == edit, "2A MOD off live, block as sent");
        c.check(pedal.read_slot(4)? == from_table(&backup, 4), "2A stored unchanged before save");
        pedal.save(4, &edit)?;
        pause();
        c.check(pedal.read_slot(4)? == edit, "save 2A: stored");
        c.check(pedal.read_live()? == edit, "save 2A: sounding");
        pedal.save(9, &edit)?;
        pause();
        c.check(pedal.read_slot(9)? == edit, "save to 3B: stored");
        println!("register 3B {}", h(&pedal.read_register()?));
        let (a, b) = (pedal.read_slot(8)?, pedal.read_slot(9)?);
        pedal.store(9, &a)?;
        pedal.store(8, &b)?;
        pedal.commit()?;
        pedal.load(9)?;
        pause();
        c.check(pedal.read_slot(8)? == b && pedal.read_slot(9)? == a, "swap 3A/3B");
        c.check(pedal.read_live()? == a, "swap: 3B sounds old 3A");
        let before = pedal.read_register()?;
        pedal.bypass()?;
        pause();
        c.check(decode_register(&pedal.read_register()?).is_some_and(|r| r.bypassed && r.bank == 2), "bypass 3B: register says bypass");
        pedal.load(9)?;
        pause();
        c.check(pedal.read_register()? == before, "bypass off: register back");
        Ok(())
    };
    if let Err(e) = run(&mut pedal, &mut c) {
        c.check(false, &format!("{e}"));
    }

    let restore = |pedal: &mut TankG, c: &mut Checks| -> Result<(), PedalError> {
        let now = pedal.read_table()?;
        let changed: Vec<usize> = (1..PRESET_COUNT).filter(|&s| from_table(&now, s) != from_table(&backup, s)).collect();
        for &s in &changed {
            pedal.store(s, &from_table(&backup, s))?;
        }
        if !changed.is_empty() {
            pedal.commit()?;
        }
        pedal.load(0)?;
        pause();
        println!("restored {}", changed.iter().map(|&s| preset::name(s)).collect::<Vec<_>>().join(" "));
        c.check(pedal.read_table()? == backup, "table = backup");
        c.check(pedal.read_register()? == start_1a, "register back to 1A");
        c.check(pedal.read_live()? == from_table(&backup, 0), "1A sounding as stored");
        Ok(())
    };
    if let Err(e) = restore(&mut pedal, &mut c) {
        c.check(false, &format!("restore: {e}"));
    }
    println!("{}", if c.0 == 0 { "hwtest ok".to_owned() } else { format!("hwtest: {} failures", c.0) });
    (c.0 > 0) as i32
}

// local time as yyyyMMdd-HHmmss, for backup names, from `date` so no time zone code is needed here.
pub fn stamp() -> String {
    std::process::Command::new("date")
        .arg("+%Y%m%d-%H%M%S")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs().to_string()
        })
}

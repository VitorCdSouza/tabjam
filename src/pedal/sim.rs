//! A Tank-G in memory, answering the frames the real one answered in the M-EFCS captures. It lets the panel run
//! without the pedal (`--pedal-sim`) and the self-test check what the client sends.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::frame;
use super::preset;
use super::rawmidi::PedalPort;
use super::tankg::{PRESET_COUNT, TABLE_SIZE};

pub struct SimState {
    pub table: Vec<u8>,
    pub live: [u8; preset::SIZE],
    pub sounding: usize,
    pub bypassed: bool,
    pub commits: usize,
    // every write frame the client sent, as (address, data).
    pub writes: Vec<(u32, Vec<u8>)>,
    // the cable pulled: every frame fails, as the ALSA port does when the pedal goes away.
    pub unplugged: bool,
    replies: VecDeque<Vec<u8>>,
}

/// The pedal; clones share it, so a test can keep one while the client owns another.
#[derive(Clone)]
pub struct SimulatedTankG(pub Arc<Mutex<SimState>>);

impl SimulatedTankG {
    pub fn new(table: Option<Vec<u8>>) -> SimulatedTankG {
        let state = SimState {
            table: table.unwrap_or_else(factory_like),
            live: [0; preset::SIZE],
            sounding: 0,
            bypassed: false,
            commits: 0,
            writes: vec![],
            unplugged: false,
            replies: VecDeque::new(),
        };
        let sim = SimulatedTankG(Arc::new(Mutex::new(state)));
        sim.0.lock().unwrap().load(0);
        sim
    }

    // what the pedal's footswitches do: no frame goes out, the editor finds out by polling.
    pub fn footswitch(&self, slot: usize) {
        self.0.lock().unwrap().load(slot);
    }

    #[cfg(test)]
    // a knob turned on the pedal in LIVE mode: the live block changes, the stored preset does not.
    pub fn turn_knob(&self, offset: usize, value: u8) {
        self.0.lock().unwrap().live[offset] = value;
    }

    #[cfg(test)]
    // the stored writes that reached `slot`'s 21 bytes of the table.
    pub fn stores_to(&self, slot: usize) -> usize {
        let at = super::tankg::slot_address(slot);
        self.0.lock().unwrap().writes.iter().filter(|(a, d)| *a < at + preset::SIZE as u32 && *a + d.len() as u32 > at).count()
    }

    #[cfg(test)]
    // the presets loaded, in order, from the load frames the client sent.
    pub fn loads(&self) -> Vec<usize> {
        let s = self.0.lock().unwrap();
        s.writes.iter().filter(|(a, _)| (0xE000_0000..0xE000_0024).contains(a)).map(|(a, _)| (a - 0xE000_0000) as usize).collect()
    }
}

// presets shaped like the factory ones: amp on, delay and reverb on, a type and IR per bank.
fn factory_like() -> Vec<u8> {
    let mut table = vec![0u8; TABLE_SIZE];
    table[0] = 0xA5;
    table[1] = 0x5A;
    let mut seed = 97u32;
    let mut next = |lo: u32, hi: u32| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
        (lo + (seed >> 16) % (hi - lo)) as u8
    };
    for slot in 0..PRESET_COUNT {
        let p = [
            1,
            0,
            1,
            1,
            if slot % 3 == 2 { 20 + slot as u8 } else { 0 },
            (slot % 9) as u8,
            next(40, 115),
            next(40, 100),
            next(40, 100),
            next(40, 100),
            next(50, 100),
            0,
            0,
            6,
            35,
            5,
            1,
            (slot / 4 % 9) as u8,
            0xFF,
            0,
            0,
        ];
        table[2 + slot * preset::SIZE..2 + (slot + 1) * preset::SIZE].copy_from_slice(&p);
    }
    table
}

impl SimState {
    fn load(&mut self, slot: usize) {
        self.sounding = slot;
        self.bypassed = false;
        self.live.copy_from_slice(&self.table[2 + slot * preset::SIZE..2 + (slot + 1) * preset::SIZE]);
    }

    // bank, bank, letter, 01; the letter is FF in bypass (see tankg::decode_register).
    fn register(&self) -> Vec<u8> {
        let bank = (self.sounding / 4) as u8;
        vec![bank, bank, if self.bypassed { 0xFF } else { (self.sounding % 4) as u8 }, 1]
    }

    fn handle(&mut self, op: u8, payload: &[u8]) -> Option<Vec<u8>> {
        if op == frame::OP_VERSION {
            let mut text = vec![0u8; 27];
            text[..12].copy_from_slice(b"TANK-Gv2_097");
            return Some(frame::build(frame::OP_VERSION, &text));
        }
        let m = frame::parse_memory(payload)?;
        if op == frame::OP_READ {
            let size = m.size;
            let data: Vec<u8> = if m.space != 4 {
                vec![0; size]
            } else {
                match m.address {
                    // in bypass the real pedal reads the live block as zeros.
                    0x1000_0000 if self.bypassed => vec![0; size.min(preset::SIZE)],
                    0x1000_0000 => self.live[..size.min(preset::SIZE)].to_vec(),
                    0x2000_0000 => self.register(),
                    0xD000_0000 => vec![1],
                    0 => self.table[..size.min(self.table.len())].to_vec(),
                    a if a >= 2 && a as usize + size <= self.table.len() => self.table[a as usize..a as usize + size].to_vec(),
                    _ => vec![0; size],
                }
            };
            let mut reply = frame::memory_header(m.space, m.address, data.len()).to_vec();
            reply.extend(data);
            return Some(frame::build(frame::OP_READ, &reply));
        }
        if op != frame::OP_WRITE {
            return None;
        }
        self.writes.push((m.address, m.data.clone()));
        if m.space == 4 {
            let a = m.address as usize;
            match m.address {
                0x1000_0000..0x1000_0015 => {
                    let at = a - 0x1000_0000;
                    let n = m.data.len().min(preset::SIZE - at);
                    self.live[at..at + n].copy_from_slice(&m.data[..n]);
                }
                0xE000_0000..0xE000_0024 => self.load(a - 0xE000_0000),
                0xE100_0000..0xE100_0024 => self.bypassed = true,
                0xF000_0000 => self.commits += 1,
                _ if a + m.data.len() <= self.table.len() => self.table[a..a + m.data.len()].copy_from_slice(&m.data),
                _ => {}
            }
        }
        Some(vec![0x00, 0x59, 0x00, 0x01, 0x00, 0x00, 0x00, 0xFF])
    }
}

impl PedalPort for SimulatedTankG {
    fn name(&self) -> String {
        "simulador".into()
    }

    fn send(&mut self, sysex: &[u8]) -> Result<(), String> {
        if sysex.len() < 2 || sysex[0] != 0xF0 || *sysex.last().unwrap() != 0xF7 {
            return Ok(());
        }
        let Some((op, payload)) = frame::parse(&frame::unpack(&sysex[1..sysex.len() - 1])) else { return Ok(()) };
        let mut s = self.0.lock().unwrap();
        if s.unplugged {
            return Err("o simulador foi desligado".into());
        }
        if let Some(reply) = s.handle(op, &payload) {
            s.replies.push_back(frame::pack(&reply));
        }
        Ok(())
    }

    fn receive(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>, String> {
        Ok(self.0.lock().unwrap().replies.pop_front())
    }

    fn discard(&mut self) -> Result<(), String> {
        self.0.lock().unwrap().replies.clear();
        Ok(())
    }
}

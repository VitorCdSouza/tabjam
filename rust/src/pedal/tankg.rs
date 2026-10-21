//! The M-Vave Tank-G over its USB MIDI port: one request at a time, each answered by the pedal (a read by its data,
//! a write by the 8-byte ack). Addresses are those of tools/tank-g/README.md.
//!
//! Live edits are refused in bypass and while the sounding preset is unknown, and the table is only ever written one
//! preset at a time: its `A5 5A` header is never touched.

use std::time::{Duration, Instant};

use super::frame;
use super::preset::{self, Preset};
use super::rawmidi::PedalPort;

pub const PRESET_COUNT: usize = 36;
pub const TABLE_SIZE: usize = 2 + PRESET_COUNT * preset::SIZE;

const SPACE: u8 = 0x04;
const LIVE: u32 = 0x1000_0000;
const REGISTER: u32 = 0x2000_0000;
const LOAD_PRESET: u32 = 0xE000_0000;
const BYPASS_PRESET: u32 = 0xE100_0000;
const COMMIT: u32 = 0xF000_0000;
const REPLY_TIMEOUT: Duration = Duration::from_secs(1);

/// Lost: the pedal stopped answering or the port failed, and the panel lets go of it. Refused: a guard said no.
#[derive(Debug, Clone)]
pub enum PedalError {
    Lost(String),
    Refused(String),
}

impl std::fmt::Display for PedalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PedalError::Lost(s) | PedalError::Refused(s) => f.write_str(s),
        }
    }
}

pub type PedalResult<T> = Result<T, PedalError>;

fn lost(e: String) -> PedalError {
    PedalError::Lost(e)
}

/// The active preset register as read from the pedal: bank, bank, letter, 01, with letter FF in bypass (1A = 00 00
/// 00 01, 3C = 02 02 02 01, bypass on 3B = 02 02 FF 01). Which of the two bank bytes is the one shown while BANK±
/// flashes is not known, so they have to agree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Register {
    pub bank: usize,
    pub slot: Option<usize>,
    pub bypassed: bool,
}

pub fn decode_register(r: &[u8]) -> Option<Register> {
    if r.len() != 4 || r[0] > 8 || r[0] != r[1] {
        return None;
    }
    let bank = r[0] as usize;
    if r[2] == 0xFF {
        return Some(Register { bank, slot: None, bypassed: true });
    }
    if r[2] > 3 {
        return None;
    }
    Some(Register { bank, slot: Some(bank * 4 + r[2] as usize), bypassed: false })
}

pub fn slot_address(slot: usize) -> u32 {
    2 + (slot * preset::SIZE) as u32
}

pub fn from_table(table: &[u8], slot: usize) -> Preset {
    Preset::from_slice(&table[2 + slot * preset::SIZE..2 + (slot + 1) * preset::SIZE]).unwrap()
}

pub struct TankG {
    port: Box<dyn PedalPort>,
    pub version: String,
    // the preset sounding now, when known; None means the client cannot tell, and then it edits nothing.
    pub sounding: Option<usize>,
    // in bypass the live block reads all zero, so nothing is edited until a preset is loaded again.
    pub bypassed: bool,
}

impl TankG {
    pub fn connect(port: Box<dyn PedalPort>) -> PedalResult<TankG> {
        let mut pedal = TankG { port, version: String::new(), sounding: None, bypassed: false };
        let reply = pedal.transact(&frame::version(), frame::OP_VERSION, None)?;
        pedal.version = String::from_utf8_lossy(&reply).trim_end_matches('\0').to_owned();
        if !pedal.version.starts_with("TANK-G") {
            return Err(lost(format!("{} não é uma Tank-G (respondeu “{}”)", pedal.port.name(), pedal.version)));
        }
        Ok(pedal)
    }

    pub fn port_name(&self) -> String {
        self.port.name()
    }

    pub fn read_register(&mut self) -> PedalResult<Vec<u8>> {
        self.read(REGISTER, 4)
    }

    pub fn read_live(&mut self) -> PedalResult<Preset> {
        Preset::from_slice(&self.read(LIVE, preset::SIZE)?).map_err(lost)
    }

    pub fn read_slot(&mut self, slot: usize) -> PedalResult<Preset> {
        Preset::from_slice(&self.read(slot_address(slot), preset::SIZE)?).map_err(lost)
    }

    // `A5 5A` and the 36 presets: the same 758 bytes the editor's "share all" reads.
    pub fn read_table(&mut self) -> PedalResult<Vec<u8>> {
        let table = self.read(0, TABLE_SIZE)?;
        if table[0] != 0xA5 || table[1] != 0x5A {
            return Err(lost("a tabela de presets não começa com A5 5A".into()));
        }
        Ok(table)
    }

    pub fn load(&mut self, slot: usize) -> PedalResult<()> {
        check_slot(slot)?;
        self.write(LOAD_PRESET + slot as u32, &[1])?;
        self.sounding = Some(slot);
        self.bypassed = false;
        Ok(())
    }

    pub fn bypass(&mut self) -> PedalResult<()> {
        let slot = self.sounding.ok_or_else(|| PedalError::Refused("não sei qual preset está tocando".into()))?;
        self.write(BYPASS_PRESET + slot as u32, &[1])?;
        self.bypassed = true;
        Ok(())
    }

    // AMP, MOD, DLY and REV on/off, bytes 0–3 of the sounding preset.
    pub fn set_switch(&mut self, offset: usize, on: bool) -> PedalResult<()> {
        if offset > 3 {
            return Err(PedalError::Refused(format!("byte {offset} não é uma chave")));
        }
        self.editable_sounding()?;
        self.write(LIVE + offset as u32, &[on as u8])
    }

    // GATE through CAB IR of the sounding preset in one frame, as the editor sends every knob turn.
    pub fn write_knobs(&mut self, p: &Preset) -> PedalResult<()> {
        self.editable_sounding()?;
        self.write(LIVE + preset::KNOBS_OFFSET as u32, &p.0[preset::KNOBS_OFFSET..preset::KNOBS_OFFSET + preset::KNOBS_LENGTH])
    }

    // stores a block without committing; `commit` makes the stored presets stick.
    pub fn store(&mut self, slot: usize, p: &Preset) -> PedalResult<()> {
        check_slot(slot)?;
        // what the live block reads in bypass; never a preset anyone meant to keep.
        if p.0.iter().all(|b| *b == 0) {
            return Err(PedalError::Refused("bloco todo zerado: não é gravado".into()));
        }
        self.write(slot_address(slot), &p.0)
    }

    pub fn commit(&mut self) -> PedalResult<()> {
        self.write(COMMIT, &[])
    }

    // the editor's save: store, commit, then load the slot so it sounds as stored.
    pub fn save(&mut self, slot: usize, p: &Preset) -> PedalResult<()> {
        self.store(slot, p)?;
        self.commit()?;
        self.load(slot)
    }

    fn editable_sounding(&self) -> PedalResult<usize> {
        let slot = self.sounding.ok_or_else(|| PedalError::Refused("não sei qual preset está tocando".into()))?;
        if self.bypassed {
            return Err(PedalError::Refused("em bypass: carregue o preset de novo para editar".into()));
        }
        Ok(slot)
    }

    fn read(&mut self, address: u32, size: usize) -> PedalResult<Vec<u8>> {
        let data = self.transact(&frame::read(SPACE, address, size), frame::OP_READ, Some(address))?;
        if data.len() != size {
            return Err(lost(format!("leitura de {address:08X}: vieram {} de {size} bytes", data.len())));
        }
        Ok(data)
    }

    fn write(&mut self, address: u32, data: &[u8]) -> PedalResult<()> {
        // whatever the caller meant: the table's `A5 5A` header is never written.
        if address < slot_address(0) {
            return Err(PedalError::Refused("escrita recusada: alcançaria o cabeçalho da tabela".into()));
        }
        self.transact(&frame::write(SPACE, address, data), frame::OP_ACK, None).map(|_| ())
    }

    // sends one frame and waits for the reply with `op` (and the same address, for reads). Returns the data of a
    // read, the text of the version, nothing useful for an ack.
    fn transact(&mut self, request: &[u8], op: u8, address: Option<u32>) -> PedalResult<Vec<u8>> {
        self.port.discard().map_err(lost)?;
        self.port.send(&frame::to_sysex(request)).map_err(lost)?;
        let deadline = Instant::now() + REPLY_TIMEOUT;
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            let Some(message) = self.port.receive(left).map_err(lost)? else { break };
            let Some((reply_op, payload)) = frame::parse(&frame::unpack(&message)) else { continue };
            if reply_op != op {
                continue;
            }
            if op == frame::OP_READ {
                match frame::parse_memory(&payload) {
                    Some(m) if Some(m.address) == address => return Ok(m.data),
                    _ => continue,
                }
            }
            return Ok(payload);
        }
        Err(lost("o pedal não respondeu".into()))
    }
}

fn check_slot(slot: usize) -> PedalResult<()> {
    if slot >= PRESET_COUNT {
        return Err(PedalError::Refused(format!("não há preset {slot}")));
    }
    Ok(())
}

//! The M-Vave frame, shared with the BlackBox: `00 59 op len[3] payload checksum`, sent as one SysEx with its bytes
//! packed base-128 (a continuous LSB-first bit stream). The map of the Tank-G is in tools/tank-g/README.md; `mv.py`
//! there is the reference for this file.

pub const OP_ACK: u8 = 0x00;
pub const OP_VERSION: u8 = 0x11;
pub const OP_WRITE: u8 = 0x22;
pub const OP_READ: u8 = 0x23;

pub fn pack(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len() * 8 / 7 + 1);
    let (mut acc, mut bits) = (0u32, 0);
    for &b in raw {
        acc |= (b as u32) << bits;
        bits += 8;
        while bits >= 7 {
            out.push((acc & 0x7F) as u8);
            acc >>= 7;
            bits -= 7;
        }
    }
    if bits > 0 {
        out.push((acc & 0x7F) as u8);
    }
    out
}

pub fn unpack(packed: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(packed.len() * 7 / 8);
    let (mut acc, mut bits) = (0u32, 0);
    for &b in packed {
        acc |= ((b & 0x7F) as u32) << bits;
        bits += 7;
        while bits >= 8 {
            out.push((acc & 0xFF) as u8);
            acc >>= 8;
            bits -= 8;
        }
    }
    out
}

pub fn checksum(payload: &[u8]) -> u8 {
    let sum = payload.iter().fold(0u32, |s, &b| s + b as u32);
    0xFF - (sum & 0xFF) as u8
}

pub fn build(op: u8, payload: &[u8]) -> Vec<u8> {
    let n = payload.len();
    let mut frame = vec![0x00, 0x59, op, n as u8, (n >> 8) as u8, (n >> 16) as u8];
    frame.extend_from_slice(payload);
    frame.push(checksum(payload));
    frame
}

pub fn to_sysex(frame: &[u8]) -> Vec<u8> {
    let mut out = vec![0xF0];
    out.extend(pack(frame));
    out.push(0xF7);
    out
}

pub fn version() -> Vec<u8> {
    build(OP_VERSION, &[])
}

pub fn read(space: u8, address: u32, size: usize) -> Vec<u8> {
    build(OP_READ, &memory_header(space, address, size))
}

pub fn write(space: u8, address: u32, data: &[u8]) -> Vec<u8> {
    let mut payload = memory_header(space, address, data.len()).to_vec();
    payload.extend_from_slice(data);
    build(OP_WRITE, &payload)
}

// space, 32-bit address and 24-bit size, all little endian: the head of every read and write.
pub fn memory_header(space: u8, address: u32, size: usize) -> [u8; 8] {
    let a = address.to_le_bytes();
    [space, a[0], a[1], a[2], a[3], size as u8, (size >> 8) as u8, (size >> 16) as u8]
}

// a raw frame with the right magic, length and checksum; anything else is noise.
pub fn parse(frame: &[u8]) -> Option<(u8, Vec<u8>)> {
    if frame.len() < 7 || frame[0] != 0x00 || frame[1] != 0x59 {
        return None;
    }
    let length = frame[3] as usize | (frame[4] as usize) << 8 | (frame[5] as usize) << 16;
    if frame.len() < 6 + length + 1 {
        return None;
    }
    let body = &frame[6..6 + length];
    if checksum(body) != frame[6 + length] {
        return None;
    }
    Some((frame[2], body.to_vec()))
}

pub struct Memory {
    pub space: u8,
    pub address: u32,
    pub size: usize,
    pub data: Vec<u8>,
}

pub fn parse_memory(payload: &[u8]) -> Option<Memory> {
    if payload.len() < 8 {
        return None;
    }
    let address = u32::from_le_bytes([payload[1], payload[2], payload[3], payload[4]]);
    let size = payload[5] as usize | (payload[6] as usize) << 8 | (payload[7] as usize) << 16;
    let data = &payload[8..];
    Some(Memory { space: payload[0], address, size, data: data[..data.len().min(size)].to_vec() })
}

pub fn hex(bytes: &[u8]) -> String {
    hex::encode_upper(bytes)
}

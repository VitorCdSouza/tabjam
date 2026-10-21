//! One Tank-G preset: the 21-byte block that sounds at 0x10000000 and that is stored 36 times in the preset table.
//! Bytes 18–20 are not understood yet and travel untouched.

pub const SIZE: usize = 21;
// the bytes written live in one frame: GATE through CAB IR.
pub const KNOBS_OFFSET: usize = 4;
pub const KNOBS_LENGTH: usize = 14;

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Preset(pub [u8; SIZE]);

impl Preset {
    pub fn from_slice(bytes: &[u8]) -> Result<Preset, String> {
        <[u8; SIZE]>::try_from(bytes)
            .map(Preset)
            .map_err(|_| format!("um preset tem {SIZE} bytes, vieram {}", bytes.len()))
    }
}

impl std::ops::Index<usize> for Preset {
    type Output = u8;
    fn index(&self, i: usize) -> &u8 {
        &self.0[i]
    }
}

impl std::ops::IndexMut<usize> for Preset {
    fn index_mut(&mut self, i: usize) -> &mut u8 {
        &mut self.0[i]
    }
}

// 1A = 0, 1B = 1 … 9D = 35, as the pedal counts them.
pub fn name(slot: usize) -> String {
    format!("{}{}", slot / 4 + 1, ['A', 'B', 'C', 'D'][slot % 4])
}

pub fn slot(bank: usize, letter: usize) -> usize {
    (bank - 1) * 4 + letter
}

/// A control of the block as the editor shows it: `shown` is the stored byte plus `shown_offset`.
#[derive(Debug, PartialEq)]
pub struct Control {
    pub label: &'static str,
    pub offset: usize,
    pub min: i32,
    pub max: i32,
    pub shown_offset: i32,
    pub names: Option<&'static [&'static str]>,
}

impl Control {
    const fn new(label: &'static str, offset: usize, min: i32, max: i32) -> Control {
        Control { label, offset, min, max, shown_offset: 0, names: None }
    }

    const fn shifted(self, shown_offset: i32) -> Control {
        Control { shown_offset, ..self }
    }

    pub fn shown(&self, p: &Preset) -> i32 {
        p[self.offset] as i32 + self.shown_offset
    }

    pub fn stored(&self, shown: i32) -> u8 {
        (shown - self.shown_offset).clamp(0, 255) as u8
    }
}

/// The six blocks of the panel. On/off lives in bytes 0–3 for AMP, MOD, DLY and REV; GATE is off when its threshold
/// is 0 and CAB IR when its slot is 0, as on the pedal's knobs.
pub struct Block {
    pub name: &'static str,
    pub switch_offset: Option<usize>,
    pub controls: &'static [Control],
}

// the editor's ranges were not captured: these come from the manual (9 amps, 3 MOD types, 8 IR slots plus off) and
// from the factory presets, where amp knobs reach 114.
pub static BLOCKS: [Block; 6] = [
    Block { name: "GATE", switch_offset: None, controls: &[Control::new("Limiar", 4, 1, 100)] },
    Block {
        name: "AMP",
        switch_offset: Some(0),
        controls: &[
            Control::new("Tipo", 5, 1, 9).shifted(1),
            Control::new("Gain", 6, 0, 127),
            Control::new("Treble", 7, 0, 127),
            Control::new("Middle", 8, 0, 127),
            Control::new("Bass", 9, 0, 127),
            Control::new("Volume", 10, 0, 127),
        ],
    },
    Block {
        name: "MOD",
        switch_offset: Some(1),
        controls: &[
            Control { names: Some(&["Chorus", "Phaser", "Tremolo"]), ..Control::new("FX", 11, 1, 3).shifted(1) },
            Control::new("Speed", 12, 0, 100),
        ],
    },
    Block {
        name: "DLY",
        switch_offset: Some(2),
        controls: &[Control::new("Mix", 13, 1, 100).shifted(1), Control::new("Time", 14, 0, 100)],
    },
    Block {
        name: "REV",
        switch_offset: Some(3),
        controls: &[Control::new("Decay", 15, 1, 100).shifted(1), Control::new("Mix", 16, 0, 100)],
    },
    Block { name: "CAB", switch_offset: None, controls: &[Control::new("IR", 17, 1, 8)] },
];

pub fn volume() -> &'static Control {
    &BLOCKS[1].controls[5]
}

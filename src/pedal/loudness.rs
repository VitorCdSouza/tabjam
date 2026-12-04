//! How loud a preset plays, from the level meter's blocks. Blocks under the gate are the gaps between notes and are
//! left out; the level is the 75th percentile, in dB, of the last 64 played blocks (about 6 s of playing), once 24
//! (about 2 s) are in, so one hard strum or a quiet passage does not decide it.

use std::collections::VecDeque;

// under this nothing is being played: the gaps between notes. It was the pitch tracker's silence before that one
// went down for the pedalboard's quiet USB input; the levels weighed here are the pedalboard's whole tone.
pub const GATE: f64 = 0.012;
// how far from the reference a preset may play and still count as matched.
pub const TOLERANCE: f64 = 1.5;
const KEEP: usize = 64;
const ENOUGH: usize = 24;

#[derive(Default)]
pub struct Loudness {
    db: VecDeque<f64>,
}

impl Loudness {
    pub fn push(&mut self, rms: f64) {
        if rms < GATE {
            return;
        }
        self.db.push_back(20.0 * rms.log10());
        if self.db.len() > KEEP {
            self.db.pop_front();
        }
    }

    pub fn level(&self) -> Option<f64> {
        if self.db.len() < ENOUGH {
            return None;
        }
        let mut sorted: Vec<f64> = self.db.iter().copied().collect();
        sorted.sort_by(f64::total_cmp);
        Some(sorted[(sorted.len() as f64 * 0.75) as usize])
    }

    pub fn clear(&mut self) {
        self.db.clear();
    }
}

// the AMP Volume that brings a preset playing `off` dB away from the reference back to it, taking the knob as linear
// in amplitude. It rises at most 3 dB a step, so a wrong guess about the knob never jumps loud, and falls as far as
// it takes.
pub fn next_volume(volume: i32, off: f64) -> i32 {
    let factor = 10f64.powf(-off / 20.0).min(10f64.powf(3.0 / 20.0));
    ((volume as f64 * factor).round() as i32).clamp(1, 127)
}

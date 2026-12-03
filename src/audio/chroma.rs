//! Chords. YIN finds one period, and a strummed chord has none it can read, so a Bm comes out as an A2 or as no
//! pitch at all. A chord is judged instead by how its energy falls on the twelve pitch classes (a chromagram),
//! taken from a window a few hops after the pick, where every string of the strum is sounding.
//!
//! The chromagram counts only the spectrum's peaks, each on the semitone its frequency is nearest to, so a loud
//! low string does not smear into the semitones beside it. A string's harmonics put its fifth and its major third
//! into the chromagram too, so the chord is compared with a template that has them: the expected notes with their
//! first six harmonics. The chord plays when it matches better than the same shape moved to any other root.

use crate::music::pitch_class;

/// The window the chromagram is taken over: 93 ms at 44.1 kHz. A power of two, for the FFT.
pub const LEN: usize = 4096;
/// Hops after a pick when the chromagram is taken: the window then holds almost nothing from before the strum.
pub const AFTER_PICK: i32 = 7;
/// Hops between two strums at the least (104 ms, under a sixteenth at 140 bpm): the starts closer than this are
/// the strings of one strum.
pub const STRUM_GAP: i32 = 9;
/// How much a strum lifts the level of the frame over the frame before its pick.
pub const STRUM_RISE: f64 = 1.25;
// the low E's fundamental and up to where a guitar's harmonics fade into noise.
const F_LOW: f64 = 75.0;
const F_HIGH: f64 = 4000.0;
// a peak this far under the strongest one is noise.
const PEAK_FLOOR: f32 = 0.03;
// how many bins a peak has to top on each side.
const SIDELOBE: usize = 3;
// a peak further than this from any semitone is neither a note nor its harmonic.
const OFF_PITCH: f64 = 0.35;
// the harmonics in a template, with their weight 1/h; their distance in semitones from the note.
const HARMONICS: [(i32, f32); 6] = [(0, 1.0), (12, 0.5), (19, 1.0 / 3.0), (24, 0.25), (28, 0.2), (31, 1.0 / 6.0)];
// how close the chromagram has to come to the chord's template (cosine), at the least.
const MIN_MATCH: f32 = 0.7;
// how far a chord one semitone away may match better and the beat still count: a bright string's fifth harmonic is
// the major third, so a minor chord comes close to its major one, and a chord played right must never miss.
const RIVAL_MARGIN: f32 = 0.02;
// a chord note is sounding when its pitch class reaches this share of the strongest one.
const PRESENT: f32 = 0.25;

pub type Chroma = [f32; 12];

/// The energy in each pitch class, C first, scaled so the strongest is 1. All zero for silence.
pub fn chroma(x: &[f32], rate: f64) -> Chroma {
    let n = x.len().min(LEN);
    let mut re = vec![0f32; LEN];
    let mut im = vec![0f32; LEN];
    for (i, &s) in x[x.len() - n..].iter().enumerate() {
        re[i] = s * (0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / n as f64).cos()) as f32;
    }
    fft(&mut re, &mut im);
    let mag: Vec<f32> = (0..LEN / 2).map(|k| (re[k] * re[k] + im[k] * im[k]).sqrt()).collect();
    let bin = rate / LEN as f64;
    let (lo, hi) = (((F_LOW / bin) as usize).max(SIDELOBE), ((F_HIGH / bin) as usize).min(LEN / 2 - 1 - SIDELOBE));
    let max = mag[lo..=hi].iter().copied().fold(0.0, f32::max);
    let mut c = [0f32; 12];
    if max <= 0.0 {
        return c;
    }
    for k in lo..=hi {
        let (a, b, d) = (mag[k - 1], mag[k], mag[k + 1]);
        // a peak tops the bins around it as far as a sidelobe sits from its main lobe, so a loud partial's
        // sidelobes, 2.5 bins out, are not taken for notes of their own.
        if b < max * PEAK_FLOOR || b <= a || b < d || (k - SIDELOBE..=k + SIDELOBE).any(|j| mag[j] > b) {
            continue;
        }
        // the true peak lies between bins: a parabola through the log magnitudes finds it.
        let (la, lb, ld) = ((a.max(1e-12)).ln() as f64, (b as f64).ln(), (d.max(1e-12)).ln() as f64);
        let denom = la - 2.0 * lb + ld;
        let shift = if denom == 0.0 { 0.0 } else { 0.5 * (la - ld) / denom };
        let midi = 69.0 + 12.0 * ((k as f64 + shift) * bin / 440.0).log2();
        if (midi - midi.round()).abs() > OFF_PITCH {
            continue;
        }
        // the strongest peak of each pitch class, not their sum, and its square root: a note doubled on three
        // strings, whose partials add up, would otherwise hide the one on a single string.
        let pc = &mut c[(midi.round() as i32).rem_euclid(12) as usize];
        *pc = pc.max(b.sqrt());
    }
    let top = c.iter().copied().fold(0.0, f32::max);
    if top > 0.0 {
        c.iter_mut().for_each(|v| *v /= top);
    }
    c
}

// in place, radix 2; the length is a power of two.
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let angle = -2.0 * std::f64::consts::PI / len as f64;
        for start in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (s, c) = (angle * k as f64).sin_cos();
                let (wr, wi) = (c as f32, s as f32);
                let (i, j) = (start + k, start + k + len / 2);
                let (xr, xi) = (re[j] * wr - im[j] * wi, re[j] * wi + im[j] * wr);
                re[j] = re[i] - xr;
                im[j] = im[i] - xi;
                re[i] += xr;
                im[i] += xi;
            }
        }
        len <<= 1;
    }
}

/// The distinct pitch classes of a beat's notes.
pub fn classes(midi: &[i32]) -> Vec<usize> {
    let mut pcs: Vec<usize> = midi.iter().map(|m| m.rem_euclid(12) as usize).collect();
    pcs.sort_unstable();
    pcs.dedup();
    pcs
}

/// Whether a beat is a chord, which is judged by its chromagram rather than by one pitch.
pub fn is_chord(midi: &[i32]) -> bool {
    classes(midi).len() >= 2
}

// the chromagram the notes would make with their harmonics.
fn template(midi: &[i32], shift: i32) -> Chroma {
    let mut t = [0f32; 12];
    for &m in midi {
        for (up, w) in HARMONICS {
            t[(m + shift + up).rem_euclid(12) as usize] += w;
        }
    }
    t
}

fn cosine(a: &Chroma, b: &Chroma) -> f32 {
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let na: f32 = a.iter().map(|x| x * x).sum::<f32>().sqrt();
    let nb: f32 = b.iter().map(|x| x * x).sum::<f32>().sqrt();
    if na == 0.0 || nb == 0.0 { 0.0 } else { dot / (na * nb) }
}

/// Whether the chromagram plays the beat: it matches the beat's template closely and better than the same shape on
/// any other root, and each of the beat's pitch classes sounds (one may be missing when there are four or more, as
/// a fifth often is).
pub fn plays(c: &Chroma, midi: &[i32]) -> bool {
    let pcs = classes(midi);
    if pcs.len() < 2 || c.iter().all(|&v| v == 0.0) {
        return false;
    }
    let missing = pcs.iter().filter(|&&p| c[p] < PRESENT).count();
    if missing > usize::from(pcs.len() >= 4) {
        return false;
    }
    let own = cosine(c, &template(midi, 0));
    own >= MIN_MATCH
        && (1..12).all(|shift| cosine(c, &template(midi, shift)) < own)
        && rivals(midi).iter().chain(&triads(midi)).all(|r| cosine(c, &template(r, 0)) < own + RIVAL_MARGIN)
}

// the major and minor triads that are not part of the beat, nor the beat part of them: an Am, which shares two
// notes with C, has to lose to the C it is not.
fn triads(midi: &[i32]) -> Vec<Vec<i32>> {
    let own = classes(midi);
    let mut out = vec![];
    for root in 48..60 {
        for third in [3, 4] {
            let triad = vec![root, root + third, root + 7];
            let pcs = classes(&triad);
            if !pcs.iter().all(|p| own.contains(p)) && !own.iter().all(|p| pcs.contains(p)) {
                out.push(triad);
            }
        }
    }
    out
}

// the chords one semitone away: each pitch class of the beat moved down or up, as Bm is to B, or A to Am. A
// string's harmonics put the other third into the chromagram too, so the template has to win against these.
fn rivals(midi: &[i32]) -> Vec<Vec<i32>> {
    let mut out = vec![];
    for p in classes(midi) {
        for step in [-1, 1] {
            let moved: Vec<i32> = midi.iter().map(|&m| if m.rem_euclid(12) as usize == p { m + step } else { m }).collect();
            if classes(&moved).len() == classes(midi).len() {
                out.push(moved);
            }
        }
    }
    out
}

/// The pitch classes sounding, strongest first, as "B D F♯", for the "Tocada" box.
pub fn label(c: &Chroma) -> String {
    let mut pcs: Vec<usize> = (0..12).filter(|&p| c[p] >= 0.35).collect();
    pcs.sort_by(|a, b| c[*b].total_cmp(&c[*a]));
    pcs.truncate(4);
    pcs.iter().map(|&p| pitch_class(p as i32)).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::pitch::HOP;
    use std::f64::consts::PI;

    // a strum: each string a plucked tone whose harmonics fall off as 1/h^rolloff (low for a bright pick near the
    // bridge, high for a dull one by the neck), the strings 15 ms apart from the low one up, a few cents out of tune
    // as a real guitar is, under some hiss, and the window taken AFTER_PICK hops after the first string.
    fn strum_with(midis: &[i32], rolloff: f64) -> Chroma {
        let rate = 44100usize;
        let mut x = vec![0f32; rate];
        let mut seed = 12345u32;
        for v in x.iter_mut() {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            *v = ((seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * 0.004;
        }
        for (k, &m) in midis.iter().enumerate() {
            let cents = [6.0, -8.0, 4.0, -5.0, 9.0, -3.0][k % 6];
            let freq = 440.0 * 2f64.powf((m - 69) as f64 / 12.0 + cents / 1200.0);
            let start = k * rate * 15 / 1000;
            for i in 0..rate - start {
                let t = i as f64 / rate as f64;
                let v: f64 = (1..=10).map(|h| (2.0 * PI * freq * h as f64 * t).sin() / (h as f64).powf(rolloff)).sum();
                x[start + i] += (0.15 * v * (-t * 3.0).exp()) as f32;
            }
        }
        let end = ((AFTER_PICK as usize + 1) * HOP).max(LEN);
        chroma(&x[end - LEN..end], rate as f64)
    }

    fn strum(midis: &[i32]) -> Chroma {
        strum_with(midis, 1.0)
    }

    // shapes from the low string up.
    const BM: [i32; 5] = [47, 54, 59, 62, 66]; // x24432
    const B: [i32; 5] = [47, 54, 59, 63, 66]; // x24442
    const A: [i32; 5] = [45, 52, 57, 61, 64]; // x02220
    const AM: [i32; 5] = [45, 52, 57, 60, 64]; // x02210
    const D: [i32; 4] = [50, 57, 62, 66]; // xx0232
    const G: [i32; 6] = [43, 47, 50, 55, 59, 67]; // 320003
    const C: [i32; 5] = [48, 52, 55, 60, 64]; // x32010
    const EM: [i32; 6] = [40, 47, 52, 55, 59, 64]; // 022000
    const E5: [i32; 3] = [40, 47, 52]; // 022xxx
    const A7: [i32; 5] = [45, 52, 55, 61, 64]; // x02020
    const CMAJ7: [i32; 5] = [48, 52, 55, 59, 64]; // x32000
    const ALL: [&[i32]; 11] = [&BM, &B, &A, &AM, &D, &G, &C, &EM, &E5, &A7, &CMAJ7];

    const ROLLOFFS: [f64; 3] = [0.7, 1.0, 1.6];

    #[test]
    fn a_chord_plays_itself() {
        for rolloff in ROLLOFFS {
            for chord in ALL {
                let c = strum_with(chord, rolloff);
                assert!(plays(&c, chord), "{chord:?} not heard at {rolloff}: {}", label(&c));
            }
        }
    }

    #[test]
    fn another_chord_does_not() {
        for (rolloff, played) in ROLLOFFS.iter().flat_map(|r| ALL.map(|p| (*r, p))) {
            let c = strum_with(played, rolloff);
            for expected in ALL {
                // a power chord's notes are in its full chord, and the full chord sounds like it. A chord of four
                // notes may be played with one left out, and the harmonics fill in a missing third, so a seventh
                // chord is judged leniently and only checked for being heard.
                let (e, p) = (classes(expected), classes(played));
                let contained = e.iter().all(|x| p.contains(x)) || e.len() >= 4;
                // a bright string's fifth harmonic is the major third, so on a bright tone a minor chord may pass
                // for its major one (RIVAL_MARGIN); never the other way, and never on a plain tone.
                let rival = rolloff < 1.0 && rivals(expected).iter().any(|r| r.as_slice() == played);
                if played != expected && !contained && !rival {
                    assert!(!plays(&c, expected), "{played:?} taken for {expected:?} at {rolloff}: {}", label(&c));
                }
            }
        }
    }

    #[test]
    fn one_note_is_not_a_chord() {
        assert!(!is_chord(&[47, 59]));
        assert!(is_chord(&BM));
        assert!(!plays(&strum(&[45]), &BM));
        assert!(!plays(&strum(&[47]), &BM));
    }

    #[test]
    fn silence_plays_nothing() {
        assert!(!plays(&chroma(&vec![0.0; LEN], 44100.0), &BM));
    }

    #[test]
    fn the_label_names_the_chord() {
        let l = label(&strum(&BM));
        for name in ["B", "D", "F♯"] {
            assert!(l.split(' ').any(|n| n == name), "{l}");
        }
    }
}


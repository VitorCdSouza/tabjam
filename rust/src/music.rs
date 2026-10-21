const NAMES: [&str; 12] = ["C", "C♯", "D", "D♯", "E", "F", "F♯", "G", "G♯", "A", "A♯", "B"];

pub fn mod12(n: i32) -> i32 {
    n.rem_euclid(12)
}

// middle C is C4, as a tuner shows it.
pub fn note_name(midi: i32) -> String {
    format!("{}{}", NAMES[mod12(midi) as usize], midi.div_euclid(12) - 1)
}

pub fn pitch_class(midi: i32) -> &'static str {
    NAMES[mod12(midi) as usize]
}

pub fn format_time(ms: f64) -> String {
    let total = (ms / 1000.0).max(0.0) as i64;
    format!("{}:{:02}", total / 60, total % 60)
}

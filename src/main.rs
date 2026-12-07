// on Windows the release opens only its window, without a console behind it.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod audio;
mod chords;
mod music;
mod pedal;
mod score;
mod selftest;
mod songsterr;
mod sound;
mod state;
mod theme;
mod timeline;
mod ui;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["--selftest", rest @ ..] => selftest::run(rest.first().copied().unwrap_or("selftest-out")),
        ["--pedal-selftest"] => pedal::selftest::run(),
        ["--pedal-hwtest"] => pedal::selftest::hardware_test(),
        ["--pedal-probe"] => pedal::selftest::probe(),
        ["--listen", name, seconds] => selftest::listen(name, seconds.parse().unwrap_or(10)),
        _ => ui::run(args),
    };
    std::process::exit(code);
}

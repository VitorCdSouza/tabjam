# TabJam

Practice guitar over Songsterr tabs, with the app listening to the pedalboard
and comparing what is played with the tab.

Rust, with egui/eframe for the window. The tab (and the drum staff) is drawn by
the app itself from Songsterr's JSON, the song's MIDI is built from the same
score and played in process by rustysynth with the system's General MIDI
SoundFont (`fluid-soundfont-gm` on Fedora; `TABJAM_SOUNDFONT` names another,
and the small Sonivox one built into the binary plays when there is none), and
audio goes through SDL3, which talks to PipeWire natively. TabJam began as a
web app (Go and React), became a .NET 10/Avalonia/alphaTab app, and was then
rewritten in Rust; the state and cache files keep the .NET version's shapes.

## Running

```sh
cargo run --release                             # reopens the song and track open at the last close
cargo run --release -- --play                   # and starts playing once ready
cargo run --release -- --following              # opens in the "following" view
cargo run --release -- 16530 --play --snapshot /tmp/shot.png   # saves the window 3x, then closes
cargo run --release -- --selftest /tmp/tabjam-selftest
cargo run --release -- --listen "USB Composite" 10
cargo run --release -- --pedal-sim              # the pedal panel on a simulated Tank-G
cargo run --release -- --pedal                  # opens with the pedal drawer open
cargo run --release -- --pedal-selftest
cargo run --release -- --pedal-probe            # reads (only) from the real pedal
cargo run --release -- --pedal-hwtest           # writes 2A and up, then puts them back
cargo test
```

`cargo clean` afterwards: `target/` grows to a few GB.

To install it for the desktop, with an entry in the menu that can be pinned
to the task bar, run `tools/install.sh`. It builds in release and puts the
binary in `~/.local/lib/tabjam/TabJam`; running it again updates that copy,
and an open TabJam keeps running until it is closed.

`--snapshot <png>` renders the window itself to `<png>-1..3.png`, 150 ms apart,
7 s after it opens, then closes it: a look at the UI that cannot catch other
windows the way a screen capture can.

`--selftest` loads a song from Songsterr and builds its score, timeline and
MIDI, checks the chord shapes, runs the pitch detector on synthetic strings and
lists the inputs SDL sees. `--listen` prints the notes the tracker hears on one
input. `--pedal-selftest` checks the Tank-G frames against `tools/tank-g/mv.py`
and the M-EFCS captures, then the client against the simulator, its guards
included. `--pedal-probe` prints the version, the active preset register, the
live block and the 36 stored presets, without writing anything.
`--pedal-hwtest` loads, edits, saves, saves to, swaps and bypasses on the real
pedal, never on 1A, and restores the presets it touched from a backup it takes
first (`~/.local/share/tabjam/tank-g/auto-hwtest-*.bin`), then loads 1A.

Needs `SDL3`, `pipewire` and `alsa-lib` from the system (`libSDL3.so.0`,
`libasound.so.2`), loaded at run time, so building needs no headers.

## Layout

```
src/
├── main.rs          command line: the window, or one of the self tests
├── songsterr.rs     client with disk cache and the JSON shapes
├── score.rs         the score built from songsterr's JSON
├── timeline.rs      repeats unrolled, tempo map, the song's MIDI
├── chords.rs        chord shapes for the chord names
├── state.rs         session, history, track per song
├── audio/           SDL3 interop, synth output, input and YIN pitch tracker
├── pedal/           Tank-G: frame codec, ALSA rawmidi port, client, simulator, tones
└── ui/              the window: top bar, sheet, highway, chord diagrams, pedal panel
assets/              icon and fallback SoundFont (built into the binary)
tools/tank-g/        M-Vave Tank-G USB protocol notes and probe scripts
```

- The look follows fretdeck (`fretdeck/internal/ui/styles.go`): its palette on
  a terminal background, a monospace font, flat controls, tabs with a bar under
  them, brass section heads. The bottom bar is a player bar in Spotify's layout
  (song, play/pause over the seek bar, pedal drawer). The top bar, folded away
  by the tab hanging from its line, has the view on the left ("normal" for the
  tab, "following" for the notes coming down) and the search in the middle as
  YouTube draws it: a pill whose list drops over the sheet. The palette and the
  widgets live in `src/ui/theme.rs`.
- The window icon is `assets/tabjam.png`, rendered from `assets/tabjam.svg`:
  `magick -background none -density 384 tabjam.svg -resize 256x256 -depth 8 tabjam.png`.
- `src/score.rs` began as a port of the .NET version's ScoreBuilder, itself a
  port of the web app's Songsterr converter.
- Songsterr numbers are read as double: drum notes carry half-step strings,
  which are their places on the drum staff.
- The cache lives in `~/.cache/tabjam` (or `$XDG_CACHE_HOME/tabjam`).
- `src/audio/pitch.rs` is a port of fretdeck's `pitch.py`, same constants.
- The window runs without vsync and repaints every 16 ms while something
  moves: on Wayland a window that is not shown gets no frame callbacks, and
  with vsync on it blocks in `eglSwapBuffers` (which stops `--snapshot`).
- The synth renders in SDL's playback callback, under one lock it shares with
  the UI; the listening play stops on the sample a waited beat starts at.
- `src/pedal/tankg.rs` writes the preset table one preset at a time and never
  its `A5 5A` header, and edits nothing while the sounding preset is unknown.
  Every preset is editable, 1A included (it was locked until the protocol had
  been checked on the pedal).
- In bypass the live block reads all zero: the panel keeps the preset's values
  on screen and edits nothing until the preset is loaded again, and the client
  never stores an all-zero block.
- The pedal port is the ALSA card named "USB Composite Device" with a `midi0`
  (`/proc/asound/cards`); `TABJAM_PEDAL_PORT=hw:N,0,0` overrides the search.
  The port is exclusive: while the app holds it, `--pedal-probe` and `amidi`
  get "Device or resource busy".
- The first write of a session to the stored presets is preceded by a copy of
  all 36 in `~/.local/share/tabjam/tank-g/auto-*.bin` (`$XDG_DATA_HOME`).
- "tuning automático", the first control of the pedal panel
  (`src/pedal/tone.rs`, flag kept in
  `~/.local/share/tabjam/tank-g/tone-slot.json`): while on, each song and
  track gets a tone from Claude through `claude -p --json-schema` (Sonnet, no
  tools, no settings, no MCP; the schema is built from `BLOCKS` in
  `src/pedal/preset.rs`), stored in 9D over 9D's own bytes 18–20, and 9D is
  loaded, with the pedal reached even while the drawer is closed. Answers are
  kept per song and track in `~/.cache/tabjam/tone`. It acts on a new tone, on
  the flag going on and on a connection, never on the poll, so a footswitch
  move away from 9D holds until the next song. Off loads the preset that
  sounded before, when 9D is still the one sounding. Drums and vocal tracks
  leave the pedal as it is. While on, the pedal's USB sound is metered
  (`LevelMeter` in `src/audio/input.rs`, `src/pedal/loudness.rs`): playing on
  the preset from before sets a reference level, a song's 9D starts 6 dB under
  Claude's AMP Volume, and playing on 9D moves that Volume (up 3 dB a step at
  most) until 9D plays within 1.5 dB of the reference; the volume found is
  saved in 9D and remembered per song in `tone-slot.json`. A Volume moved by
  hand stops it. The manual's list of the 9 preamp models is an image missing
  from its PDF, so Claude guesses the amp type. `TABJAM_CLAUDE` points at the
  CLI when it is not on the PATH or in `~/.local/bin`.

## Status (2026-10-21)

Working and verified on this machine:

- Songsterr search (the pill in the top bar), open by id or link, track
  picker, the tab drawn by the app (rhythm under the staff, sections, chords,
  tempo, repeats and endings, hammer-ons, slides, bends, vibrato, palm mute,
  let ring, harmonics, brushes) and drum tracks on a percussion staff. The search asks
  `/api/search` as songsterr.com does, with its difficulty filter (beginner 1-2,
  intermediate 3-5, advanced 6+ on a guitar part); each song shows its
  difficulty as songsterr's eight dots, and a filtered result opens on the part
  that matched.
- Playback through SDL3/PipeWire with a beat cursor that glides between
  beats and the current bar lit, click on a beat to seek. A picker left of
  the play slows the song down (25% to 100% of the written tempo) at the
  same pitch; the sheet, the lanes and the listening play follow it.
- Listening on the pedalboard input: YIN tracker, played note against the
  notes of the beat under the cursor, octave tolerant.
- "following" (`src/ui/highway.rs`), drawn over the sheet: one lane per string, low E
  on the left (E A D G B e), in Rocksmith's string colors; the track's notes
  come down in perspective with their fret on them, from the timeline
  (repeats unrolled, times from the tempo map), and cross a line as they
  sound. With listening on, a note heard within 200 ms of its gem (octave
  tolerant, one note of a chord plays the chord) lights the lane and counts;
  hits, misses and the streak show in its left corner. Points as Guitar Hero
  counts them in the right corner: "perfeito" within 60 ms (100), "ótimo"
  within 120 ms (70), "bom" up to 200 ms (40), times a multiplier that grows
  by one every 10 in a row up to x4; each judgement (and "errou" on a miss)
  shows right of the lanes. Play counts 5 s down on the lanes before the song
  starts; a press during the count calls it off. The listening play (pause on
  each note until it is played) is this view's only: "normal" has just play.
  The view is kept with the session.

- The pedal panel (a drawer over the right of the tab, opened by the pedal icon in the player bar): the sounding preset, bank 1–9
  and A–D to load one, the six blocks with on/off and knobs sent live, Save,
  Save to, Swap, Bypass, backup of the 36 presets to a file and restore of
  2A–9D from one. It polls the active preset register and the live block once
  a second, so footswitch changes and bypass show up. Checked on the Tank-G
  with `--pedal-probe` and `--pedal-hwtest`, and by hand in the panel.

The Rust version was checked with `--snapshot`, the self tests and the
simulator; its sound, the listening and the real pedal are still to be tried
by hand.

Not done yet: the rest of the web app's player UI (mixer, fretboard, section map,
loop and Shift+click, trainer, metronome, count-in, capo, transposition,
view and layout toggles, help), preferences, and packaging.

## Next: the pedal panel by hand

The panel works on the Tank-G. What is left to check by hand, on 2A and up:

1. The knob ranges, still guessed (in `src/pedal/preset.rs`, from the manual
   and the factory presets, as the editor's were not captured): turn each knob
   on the pedal to its ends in LIVE mode and read the live block with
   `--pedal-probe`, which also shows whether LIVE mode knobs reach that block.
2. Which register bank byte is the one that flashes while BANK± is pressed
   on the pedal (the two are equal otherwise); bytes 18–20 of a preset.

Later: amp capture and IR upload (the slot mapping is a hypothesis).

Rules for testing against the real pedal:

- Preset **1A** is the one in use. The app may edit it on the user's request;
  tests and experiments go on 2A and up (`--pedal-hwtest` never touches 1A).
- Never send Factory Restore.
- `tools/tank-g/backups/presets-20261009-before-import.bin` is a full backup of
  the 36 presets (758 bytes, the table at space 04 address 0).
- The pedal is unavailable to Linux while it is passed through to the Windows
  VM (`win11`); `amidi -l` lists it when it is back.

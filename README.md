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
cargo run --release -- 12 --sound               # opens with the sound popover open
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

`tools/release.sh` builds the release files into `dist/`, inside a podman
container: `tabjam-<version>-1.x86_64.rpm` for Fedora (it requires SDL3 and
alsa-lib, loaded at run time) and `TabJam-<version>.exe` for Windows. The .exe
carries SDL3.dll inside it and writes it to its cache on first use, so it runs
on its own; there it keeps its files in `%LOCALAPPDATA%\TabJam`. On Windows the
pedal panel finds no Tank-G (the MIDI port is ALSA's), the output latency is not
read from PipeWire, and the stem separation needs `TABJAM_PYTHON`.

`--snapshot <png>` renders the window itself to `<png>-1..3.png`, 150 ms apart,
7 s after it opens, then closes it: a look at the UI that cannot catch other
windows the way a screen capture can.
`TABJAM_SNAPSHOT_MS` moves the first shot, and `TABJAM_CLICKS="x,y@ms;…"`
clicks at those window points and times first, to see what a click does.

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

The "Original" sound source (the song's own recording: a file of the user's,
or the audio of a YouTube video picked from a search for the song, downloaded
with `yt-dlp` into `~/.cache/tabjam/youtube/<id>.<ext>`) reads the file with
`ffmpeg` and
separates its instruments with Demucs (`htdemucs_6s`: guitar, bass, drums,
vocals, piano, other). `tools/install-demucs.sh` puts Demucs and a CPU build of
PyTorch in `~/.local/share/tabjam/demucs` (about 1 GB), where TabJam looks for
it (`TABJAM_PYTHON` names another Python). The separation runs
`tools/separate.py`, built into the binary, takes about 0.7 s per second of
music on this machine's 28 threads, and is kept in `~/.cache/tabjam/stems/` by
the file's SHA-256. Without Demucs the recording plays whole. The same script
installs `yt-dlp` in that environment (`TABJAM_YTDLP` names another one; the
PATH's is the last resort); YouTube's player is read with `node` when it is on
the PATH.

A song opened without a recording has one looked for on its own, once: a
YouTube search for its artist and title, of which the video whose length is
within 25 s of the tab's (a concert, cover, lesson or remix never; an "official
audio" or "- Topic" upload a little ahead, a music video a little behind;
`youtube::best_match`) is downloaded and becomes the sound. A song with no such
video stays on the tab's MIDI, and the Sound popover lists the search to pick
from by hand.

The recording is synced with the tab on its own the first time a file is read
(`src/audio/align.rs`): its chromagram, ten times a second, is aligned with the
pitch classes the tab sounds by dynamic time warping, trusted only where it
tells lags apart (a riff whose chords sound alike at any lag takes the lag of
the trusted stretches around it), then every half second is placed to the
hundredth on the recording's onsets. The result is a map from tab time to
recording time (`syncMap` in `sound.json`), which the player follows through
the WSOLA stretch, so a band that speeds up and slows down stays under the
cursor; the sync stepper nudges the whole map.

## Layout

```
src/
├── main.rs          command line: the window, or one of the self tests
├── songsterr.rs     client with disk cache, saved songs and the JSON shapes
├── score.rs         the score built from songsterr's JSON
├── timeline.rs      repeats unrolled, tempo map, the song's MIDI
├── chords.rs        chord shapes for the chord names
├── state.rs         session, history, track per song
├── audio/           SDL3 interop, synth output, input and YIN pitch tracker
├── pedal/           Tank-G: frame codec, ALSA rawmidi port, client, simulator, tones
├── theme.rs         the redesign's tokens and fonts
└── ui/              the window: top bar and search, song tabs and strip, sheet, highway, transport, dock,
                     pedal panel (logic in pedal_panel.rs, drawing in pedal_view.rs, tests in pedal_tests.rs)
assets/              icon, fonts and fallback SoundFont (built into the binary)
tools/tank-g/        M-Vave Tank-G USB protocol notes and probe scripts
```

- The look is the redesign in `docs/ui-handoff.md`: its tokens (colours, spacing, sizes, type) live in
  `src/theme.rs`, with Barlow, Barlow Condensed and JetBrains Mono in `assets/fonts` (OFL). Brass marks the
  position, the main action and the selection; blue marks only the practice modes that are on. The window is a
  top bar (view, search, pedal chip), the song tabs (with two songs or more), the song strip (tracks, capo, key,
  mixer and fretboard docks), the tab or the highway, and the transport (seek bar split by section with the A–B
  loop, listening, play, speed, metronome, count-in); the pedal panel sits on the right and pushes the middle
  aside. Each region has its own file in `src/ui/`; shared controls are in `src/ui/widgets.rs`.
- The window icon is `assets/tabjam.png`, rendered from `assets/tabjam.svg`:
  `magick -background none -density 384 tabjam.svg -resize 256x256 -depth 8 tabjam.png`.
- `src/score.rs` began as a port of the .NET version's ScoreBuilder, itself a
  port of the web app's Songsterr converter.
- Songsterr numbers are read as double: drum notes carry half-step strings,
  which are their places on the drum staff.
- The cache lives in `~/.cache/tabjam` (or `$XDG_CACHE_HOME/tabjam`).
- A song opened once is saved whole (meta and every track) in
  `~/.local/share/tabjam/tabs/<songId>.json` (or `$XDG_DATA_HOME/tabjam/tabs`).
  Opening it again asks Songsterr only for the meta: the same revision opens
  from the saved file, a new one is downloaded and saved over it, and offline
  the saved file opens. The revision decides, not the track files' address
  ("image"), which Songsterr changes while the revision stays.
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
- "tuning automático" (the card in the pedal panel, `src/pedal/tone.rs`, flag
  kept in `~/.local/share/tabjam/tank-g/tone-slot.json`) follows the song tab in
  front: while on, each song and track gets a tone from Claude through
  `claude -p --json-schema` (Sonnet, no tools, no settings, no MCP; the schema
  is built from `BLOCKS` in `src/pedal/preset.rs`), kept per song and track in
  `~/.cache/tabjam/tone`, stored in 9D over 9D's own bytes 18–20, and 9D is
  loaded, with the pedal reached even while the panel is closed. A tone is
  written only for the tab in front and only while the song is stopped, so it
  never clicks mid-song nor lands on another song; a tone still being made
  shows a spinner on its tab and finishes into the cache if the tab goes to
  the back. Choosing 9D turns it on, choosing any other preset (in the grid or
  with a footswitch) turns it off; off, switching tabs leaves the pedal alone,
  and turning it off loads the preset that sounded before when 9D still sounds.
  9D is read-only in the panel: never a save or restore target, never
  "alterado"; "Copiar 9D para…" makes an editable copy. Drums and vocal tracks
  leave the pedal as it is. While on, the pedal's USB sound is metered
  (`LevelMeter` in `src/audio/input.rs`, `src/pedal/loudness.rs`): playing on
  the preset from before sets a reference level, a song's 9D starts 6 dB under
  Claude's AMP Volume, and playing on 9D moves that Volume (up 3 dB a step at
  most) until 9D plays within 1.5 dB of the reference; the volume found is
  saved in 9D and remembered per song and track in `tone-slot.json`. A Volume
  moved by hand stops it. The races that put a tone on the wrong song are
  covered by the simulator tests in `src/ui/pedal_tests.rs`. The manual's list
  of the 9 preamp models is an image missing
  from its PDF, so Claude guesses the amp type. `TABJAM_CLAUDE` points at the
  CLI when it is not on the PATH or in `~/.local/bin`.

## Status (2026-12-03)

The sound source (`docs/ui-handoff-som.md`) is in: the "Som" button and its
popover (S, Shift+S), with the tab's MIDI, the song's recording (a file of the
user's or a YouTube video's audio; whole at once, then separated; slowed down at
the same pitch by WSOLA; synced on its own along the whole song), or the click
alone on the tab's tempo map, with accent and eighth
subdivision; the part of the track picked to play taken out of the sound, the
music and click volumes, all kept per song in `sound.json`. Checked with unit
tests and `--snapshot`, and the separation end to end on a synthetic file;
the sound itself is still to be heard. The automatic sync was checked on Can't
Stop against its remastered recording on YouTube: the tab starts 1.24 s in, and
the lag drifts between 1.2 and 2.1 s over the song; by ear, not yet.

The redesign (`docs/ui-handoff.md`) is in: song tabs that all come back on the
next start, each with its place, speed, loop, capo and key; the A–B loop and
the metronome in the player; capo (the tab's frets) and key (the sound); the
mixer (mute and solo) and fretboard docks; the pedal panel's 36-preset grid
with one effect editor. Checked with unit tests, `--pedal-selftest` and
`--snapshot`; the metronome's click and the new panel on the real Tank-G are
still to be tried by hand. The handoff's pending items (§14) still stand: the
Tank-G's real knob names and ranges, and per-track volume in the mixer.

Earlier status (2026-10-21):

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

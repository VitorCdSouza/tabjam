# TabJam

Practice guitar over Songsterr tabs, with the app listening to the pedalboard
and comparing what is played with the tab.

.NET 10, Avalonia 12 and alphaTab 1.8.4 for .NET. The tab is drawn by
alphaTab's Skia renderer (every symbol), the synth plays in process, and audio
goes through SDL3, which talks to PipeWire natively. TabJam began as a web app
(Go and React); this native app replaced it.

## Running

```sh
dotnet run --project src/TabJam                 # reopens the song and track open at the last close
dotnet run --project src/TabJam -- --play       # and starts playing once ready
dotnet run --project src/TabJam -- --following  # opens in the "following" view
dotnet run --project src/TabJam -- 16530 --play --snapshot /tmp/shot.png   # saves the window 3x, then closes
dotnet run --project src/TabJam -- --selftest /tmp/tabjam-selftest
dotnet run --project src/TabJam -- --listen "USB Composite" 10
dotnet run --project src/TabJam -- --pedal-sim            # the pedal panel on a simulated Tank-G
dotnet run --project src/TabJam -- --pedal                # opens with the pedal drawer open
dotnet run --project src/TabJam -- --pedal-selftest
dotnet run --project src/TabJam -- --pedal-probe          # reads (only) from the real pedal
dotnet run --project src/TabJam -- --pedal-hwtest         # writes 2A and up, then puts them back
```

To install it for the desktop, with an entry in the menu that can be pinned
to the task bar, run `tools/install.sh`. It publishes a Release build to
`~/.local/lib/tabjam`; running it again updates that copy, and an open TabJam
keeps running until it is closed.

`--snapshot <png>` renders the window itself to `<png>-1..3.png`, 150 ms apart,
7 s after it opens, then closes it: a look at the UI that cannot catch other
windows the way a screen capture can.

`--selftest` loads a song from Songsterr, renders the popular track to
`render.png`, runs the pitch detector on synthetic strings and lists the
inputs SDL sees. `--listen` prints the notes the tracker hears on one input.
`--pedal-selftest` checks the Tank-G frames against `tools/tank-g/mv.py` and the
M-EFCS captures, then the client against the simulator, its guards included.
`--pedal-probe` prints the version, the active preset register, the live block
and the 36 stored presets, without writing anything. `--pedal-hwtest` loads,
edits, saves, saves to, swaps and bypasses on the real pedal, never on 1A, and
restores the presets it touched from a backup it takes first
(`~/.local/share/tabjam/tank-g/auto-hwtest-*.bin`), then loads 1A.

Needs `SDL3`, `pipewire` and `alsa-lib` from the system (`libSDL3.so.0`,
`libasound.so.2`).

## Layout

```
src/TabJam/
├── AlphaTabAvalonia/   alphaTab's UI facade for Avalonia (port of its WPF one)
├── Audio/              SDL3 interop, synth output, input and YIN pitch tracker
├── Pedal/              Tank-G: frame codec, ALSA rawmidi port, client, simulator
├── Songsterr/          client with disk cache, JSON shapes, Score builder
├── MainWindow.axaml    prototype window
├── Highway.cs          the "following" view: the track's notes coming down the strings
└── PedalPanel.axaml    the pedal panel, on the right of the window
tools/tank-g/           M-Vave Tank-G USB protocol notes and probe scripts
```

- The look follows fretdeck (`fretdeck/internal/ui/styles.go`): its palette on
  a terminal background, a monospace font, flat controls, tabs with a bar under
  them, brass section heads. The bottom bar is a player bar in Spotify's layout
  (song, play/pause over the seek bar, pedal drawer). The top bar, folded away
  by the tab hanging from its line, has the view on the left ("normal" for the
  tab, "following" for the notes coming down) and the search in the middle as
  YouTube draws it: a pill whose list drops over the sheet. The palette and the
  Fluent overrides live in `App.axaml`; code reads a brush with `App.Brush`.
- The window icon is `Assets/tabjam.png`, rendered from `Assets/tabjam.svg`:
  `magick -background none -density 384 tabjam.svg -resize 256x256 -depth 8 tabjam.png`.
- `Songsterr/ScoreBuilder.cs` began as a port of the web app's Songsterr to
  alphaTab converter.
- Songsterr numbers are read as double: drum notes carry half-step strings.
- The cache lives in `~/.cache/tabjam` (or `$XDG_CACHE_HOME/tabjam`).
- `Audio/PitchDetector.cs` is a port of fretdeck's `pitch.py`, same constants.
- alphaSkia hands out premultiplied RGBA; read as BGRA the colors swap.
- Container updates run inline on the UI thread: alphaTab appends the canvas
  and then looks for its parent in the same call.
- The synth's samples come back through the UI thread (alphaTab's worker
  design), so the output ring holds two buffer times.
- `Pedal/TankG.cs` writes the preset table one preset at a time and never its
  `A5 5A` header, and edits nothing while the sounding preset is unknown.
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
  (`Pedal/ToneAdvisor.cs`, flag kept in
  `~/.local/share/tabjam/tank-g/tone-slot.json`): while on, each song and
  track gets a tone from Claude through `claude -p --json-schema` (Sonnet, no
  tools, no settings, no MCP; the schema is built from `TankGBlock.All`),
  stored in 9D over 9D's own bytes 18–20, and 9D is loaded, with the pedal
  reached even while the drawer is closed. Answers are kept per song and track
  in `~/.cache/tabjam/tone`. It acts on a new tone, on the flag going on and on
  a connection, never on the poll, so a footswitch move away from 9D holds
  until the next song. Off loads the preset that sounded before, when 9D is
  still the one sounding. Drums and vocal tracks leave the pedal as it is.
  While on, the pedal's USB sound is metered (`Audio/LevelMeter.cs`,
  `Pedal/Loudness.cs`): playing on the preset from before sets a reference
  level, a song's 9D starts 6 dB under Claude's AMP Volume, and playing on 9D
  moves that Volume (up 3 dB a step at most) until 9D plays within 1.5 dB of
  the reference; the volume found is saved in 9D and remembered per song in
  `tone-slot.json`. A Volume moved by hand stops it. The
  manual's list of the 9 preamp models is an image missing from its PDF, so
  Claude guesses the amp type. `TABJAM_CLAUDE` points at the CLI when it is
  not on the PATH or in `~/.local/bin`.

## Status (2026-10-09)

Working and verified on this machine:

- Songsterr search (sidebar, as in the web app), open by id or link,
  track picker, the tab rendered by alphaTab with every symbol. The search asks
  `/api/search` as songsterr.com does, with its difficulty filter (beginner 1-2,
  intermediate 3-5, advanced 6+ on a guitar part); each song shows its
  difficulty as songsterr's eight dots, and a filtered result opens on the part
  that matched.
- Playback through SDL3/PipeWire with the animated beat cursor (driven frame by
  frame, see `AlphaTabAvalonia/ControlContainer.cs`), click on a beat to seek.
- Listening on the pedalboard input: YIN tracker, played note against the
  notes of the beat under the cursor, octave tolerant.
- "following" (`Highway.cs`), drawn over the sheet: one lane per string, low E
  on the left (E A D G B e), in Rocksmith's string colors; the track's notes
  come down in perspective with their fret on them, from alphaTab's tick cache
  (repeats unrolled, times from its tempo per bar), and cross a line as they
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

Not done yet: the rest of the web app's player UI (mixer, fretboard, section map,
loop and Shift+click, speed, trainer, metronome, count-in, capo, transposition,
view and layout toggles, help), the wait mode for listening, preferences, and
packaging.

## Next: the pedal panel by hand

The panel works on the Tank-G. What is left to check by hand, on 2A and up:

1. The knob ranges, still guessed (in `Pedal/TankGPreset.cs`, from the manual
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

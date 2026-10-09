# M-Vave Tank-G protocol notes

Goal: configure the pedalboard from TabJam over the same USB cable that carries
its audio, instead of the vendor's Bluetooth apps (M-EFCS on the PC, a phone app).

Everything below was learned by **reading** from the pedal on 2026-10-08. Nothing
has been written to it yet. The only preset in use is **1A**; the others are free
for experiments once writes are understood.

## What the pedal is

- USB `4c4a:c755`, "Jieli Technology USB Composite Device": class-compliant USB
  audio (stereo in and out, s24le 44.1 kHz) plus a USB MIDI port
  (`amidi -l` shows it as `USB Composite Device MIDI 1`).
- It answers the version query with the ASCII string `TANK-Gv2_097`.
- It sends nothing on its own: turning knobs or switching presets on the pedal
  produced no MIDI traffic in a three minute capture. The editor polls.
- It does not answer the standard MIDI Identity Request (`F0 7E 7F 06 01 F7`).

## Transport and frame: the same as the M-Vave BlackBox

The BlackBox protocol has been reverse engineered in the open
(github.com/mendong/blackboxctl, `docs/reverse-engineering/protocol-spec.md`), and
the Tank-G speaks the same framing:

```
F0 <base-128 packed raw frame> F7                 over USB MIDI

raw frame:
00 59        magic
op           00 ack, 11 name/version, 22 write memory, 23 read memory
len[3]       payload length, 24-bit little endian
payload      len bytes
checksum     0xFF - (sum(payload) & 0xFF)

read/write payload (op 22/23):
space        04 parameters/presets, 05 strings (BlackBox)
addr[4]      32-bit little endian
size[3]      24-bit little endian
data         absent on a read request
```

Base-128 packing is a continuous LSB-first bit stream, 8-bit bytes in, 7-bit
bytes out (`encode`/`decode` in `mv.py`).

## What the Tank-G answered

| Request | Reply |
| --- | --- |
| `00 59 11 00 00 00 FF` (version) | `TANK-Gv2_097`, NUL padded to 27 bytes |
| read `04` `0x20000000` size 4 (BlackBox: active preset id) | data `00 00 00 01` |
| read `04` `0x10000000` size 92 (BlackBox: live preset) | bytes of the previous replies: a reply buffer, not the patch |
| read `05` `0x90000000` / `0x80000000` size 280 (BlackBox: amp/cab names) | the same bytes as the last read: not implemented |
| read `04` any address, size 512 | the same 512-byte blob every time, except byte 0 (`A5`, `F7`, `F5` … `E9`) |

So the frame is shared but the **address map is not**: the Tank-G ignores the
address for space `04` and hands back one fixed structure. The blob starts with
`A5 5A`, then repeats a record that contains `06 23 05 01 nn` with `nn` counting
up (1, 2, 3 …) and five bytes that look like scrambled text. It is in
`samples/read-space04-addr0-512.bin`.

Do not probe addresses at random: the map has to come from watching the
official editor.

## Map, from the M-EFCS capture (2026-10-09)

Captured with `capture.sh` while M-EFCS v3.9.2313 (pedal firmware `v97`) drove
the pedal on preset 2A, decoded with `usbmon.py`. Every write is answered with
the 8-byte ack `00 59 00 01 00 00 00 FF`.

### The preset block: 21 bytes

The sounding preset lives at space `04`, address `0x10000000`, 21 bytes. Stored
preset `n` (0-based) is the same 21 bytes at `0x00000002 + 21 * n`. Presets are
four per bank: 1A = 0, 1B = 1, 1C = 2, 1D = 3, 2A = 4.

| Offset | Control | Stored as | Seen |
| ---: | --- | --- | --- |
| 0 | AMP on | 0/1 | |
| 1 | MOD on | 0/1 | |
| 2 | DLY on | 0/1 | |
| 3 | REV on | 0/1 | |
| 4 | GATE | 0 = off, else threshold | off, 30 |
| 5 | AMP Type | shown − 1 | type 2 = `01`, 3 = `02` |
| 6 | AMP Gain | as shown | 83, 60 |
| 7 | AMP Treble | as shown | 43 |
| 8 | AMP Middle | as shown | 87 |
| 9 | AMP Bass | as shown | 76 |
| 10 | AMP Volume | as shown | 92 |
| 11 | MOD FX (type) | shown − 1 | FX 1 = `00`, 3 = `02` |
| 12 | MOD Speed | as shown | 0, 5 |
| 13 | DLY Mix | shown − 1 | mix 7 = `06`, 20 = `13` |
| 14 | DLY Time | as shown | 35 |
| 15 | REV Decay | shown − 1 | decay 6 = `05`, 10 = `09` |
| 16 | REV Mix | as shown | 1, 15 |
| 17 | CAB IR | as shown | 1, 2, 3, 4 |
| 18–20 | unknown | | 2A `00 00 00`, 1A `FF 00 00` |

"Shown − 1" fields are knobs whose editor scale starts at 1.

### Commands

| What | Frame (raw, before packing) |
| --- | --- |
| version | `00 59 11 00 00 00 FF` |
| active preset register (polled every second) | read `04` `0x20000000` size 4: bank, bank, letter, `01` (below) |
| read the sounding preset | read `04` `0x10000000` size `0x15` |
| change knobs live | write `04` `0x10000004` size `0x0E`: bytes 4–17 at once |
| toggle AMP / MOD live | write `04` `0x10000000` / `0x10000001` size 1 |
| load preset n | write `04` `0xE0000000 + n` size 1, data `01` |
| save preset n | write `04` `0x00000002 + 21n` size `0x15` (the whole block), then write `04` `0xF0000000` size 0 (commit), then load preset n |
| unknown, sent before a reload | write `04` `0xE1000004` size 1, data `01` |
| unknown flag at connect and on "share" | read/write `04` `0xD0000000` size 1 (`01` at connect; share wrote `00` then `01`) |
| unknown, at connect | read `05` `0xD0000000` size `0x20` |

Example, save the 2A block after editing (`00 59 22`, length `0x1D`, space `04`,
address `0x56`, size `0x15`, 21 data bytes, checksum):

```
00 59 22 1D 00 00 04 56 00 00 00 15 00 00 01 01 01 01 00 02 53 2B 57 4C 5C 02 05 13 23 09 0F 02 00 00 00 B6
00 59 22 08 00 00 04 00 00 00 F0 00 00 00 0B
00 59 22 09 00 00 04 04 00 00 E0 01 00 00 01 15
```

The editor saves on every change ("Save" sends the same three frames).

### The rest of the editor (second capture)

| Action | Frames |
| --- | --- |
| DLY / REV on/off | write `04` `0x10000002` / `0x10000003` size 1, `00`/`01` |
| GATE threshold 30, 60 | byte 4 = `1E`, `3C` (raw value, 0 = off) |
| DLY Time 35, 80 | byte 14 = `23`, `50` |
| BYPASS on | write `04` `0xE1000000 + n` size 1, `01` (n = current preset) |
| BYPASS off | load preset n again (`0xE0000000 + n`) |
| Loopback off / on | write `04` `0xD0000000` size 1, `00` / `01` (it is `01` at connect) |
| refresh | read `0x10000000` size `0x15` |
| preset ids | 2B = 5, 3C = 10: `n = (bank - 1) * 4 + letter`, A = 0 … D = 3 |
| Save to 3A | save block to slot 8 (`0xAA` = 2 + 21 × 8), commit, load 8 |
| Swap 3A / 3B | read both slots, write each into the other, commit, load |
| Share all presets | read `04` address 0 size `0x2F6` (758 bytes = `A5 5A` + 36 × 21) |
| Import current preset | the save sequence for the current slot |
| Import all presets | write `04` address 0 size `0x2F6` (the whole table), commit, write the live block |

There are 36 presets (9 banks of A–D). The 758-byte table read at address 0
is the full backup; reads at other addresses do not page through it.

### Amp captures and IRs (space 05)

Downloaded community items are sent to a staging area and then loaded or
stored:

1. write `05` from address 0 in chunks of `0x3F7` (1015) bytes, each its own
   frame, until the file is done: an amp capture was 6272 bytes (`AM3\0`, a
   name such as `asato` or `20610`, then floats), a cab 6164 bytes (`CAB\0`,
   then 24-bit samples);
2. write `05` `0xA0000000` size 1: `01` loads the staged amp, `02` the staged
   cab (this is the preview when picking an item in the list);
3. to keep it, write `05` `0xF0000000 | slot << 8 | kind` size 1, data `00`.
   Seen: the amp went to slot 2 with `0xF0000001` (kind 1, slot byte 0), the
   cab to slot 3 with `0xF0000102` (kind 2, slot byte 1). The editor picks the
   slot itself, with no choice offered. Both fit `slot byte = shown slot - 2`
   (slot 1 being fixed); that is a hypothesis from two samples.

### The active preset register, read from the pedal (2026-10-09)

Read by TabJam's `--pedal-hwtest` after loading each preset:

| Preset | Register |
| --- | --- |
| 1A | `00 00 00 01` |
| 1B | `00 00 01 01` |
| 2A | `01 01 00 01` |
| 2B | `01 01 01 01` |
| 3B | `02 02 01 01` |
| 3C | `02 02 02 01` |
| 9D | `08 08 03 01` |
| bypass on 3B | `02 02 FF 01` |

So: bank − 1, bank − 1 again, letter (A = 0 … D = 3, `FF` in bypass), `01`.
The two bank bytes were always equal; one is probably the bank shown while
BANK± flashes on the pedal, not yet seen. In bypass the live block at
`0x10000000` reads as 21 zeros.

Bytes 18–20 of a preset are still unknown (`FF 00 00` on most factory presets,
`00 00 00` on 2A after editing).

Raw captures: `/var/tmp/tank-g/capture-*.usbmon` (large, not kept here);
decoded logs with their marks are in `samples/capture*-decoded.txt`.

**Never send Factory Restore**: it is the one action in the editor that wipes
every preset, 1A included.

## Next step: capture M-EFCS

1. Install M-EFCS (cuvave.com, "appdownload") in the Windows VM.
2. Pass the pedal through to the VM (virt-manager: Add hardware, USB host
   device, Jieli Technology USB Composite Device). Linux loses its audio while
   it is there.
3. On the host, before the VM starts: `sudo ./capture.sh start`. It records the
   pedal's USB bus as a system unit, so it keeps running when the desktop goes
   away for GPU passthrough. Files land in `/var/tmp/tank-g/` (raw usbmon binary stream).
4. In the editor, one action at a time: connect, read presets, switch preset,
   turn one knob, toggle one block, rename, save. Before each action, from an
   ssh session into the host: `./capture.sh mark "what comes next"`. Each burst
   of frames, decoded with `mv.py`, gets its name from the mark before it.
   `sudo ./capture.sh stop` at the end.
5. Only after that, try a write on a preset other than 1A, writing back the
   bytes that are already there first.

## Tools

```sh
python3 mv.py enc 00 59 11 00 00 00 FF        # raw frame -> sysex hex
python3 mv.py read 04 20000000 4              # read request -> sysex hex
amidi -p hw:4,0,0 -S "$(python3 mv.py enc 00 59 11 00 00 00 FF)" -d -t 2 | python3 mv.py dec
python3 dump.py hw:4,0,0 0 8192 512 out.bin   # chunked reads of space 04
```

The port number changes with what is plugged in; `amidi -l` shows it.

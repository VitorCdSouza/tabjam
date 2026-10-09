# Decodes a raw /dev/usbmonN stream into the M-Vave frames it carries.
#
#   python3 usbmon.py capture.usbmon marks.txt [device]
#
# Each read() of /dev/usbmonN returns one event: a 48-byte header (the legacy
# usbmon_packet layout) followed by the captured data. USB-MIDI bulk data comes
# in 4-byte event packets; SysEx bytes are reassembled per direction and each
# F0..F7 message is unpacked from base-128 into its 00 59 frame.
import struct
import sys

sys.path.insert(0, __import__("os").path.dirname(__file__))
import mv

HEADER = struct.Struct("<QBBBBHccqiiII8s")
# bytes carried by a USB-MIDI event, by code index number.
CIN_LEN = {0x4: 3, 0x5: 1, 0x6: 2, 0x7: 3, 0x8: 3, 0x9: 3, 0xA: 3, 0xB: 3, 0xC: 2, 0xD: 2, 0xE: 3, 0xF: 1}


def events(path):
    data = open(path, "rb").read()
    pos = 0
    while pos + HEADER.size <= len(data):
        (urb, typ, xfer, ep, dev, bus, setup, flag, sec, usec, status, length, cap, _) = HEADER.unpack_from(data, pos)
        pos += HEADER.size
        payload = data[pos:pos + cap]
        pos += cap
        yield dict(type=chr(typ), xfer=xfer, ep=ep, dev=dev, t=sec + usec / 1e6, data=payload)


def main():
    path, marks_path = sys.argv[1], sys.argv[2]
    want_dev = int(sys.argv[3]) if len(sys.argv) > 3 else None
    marks = []
    for line in open(marks_path):
        t, _, text = line.strip().partition(" ")
        marks.append((float(t), text))
    marks.sort()

    sysex = {}
    out = []
    for e in events(path):
        # bulk transfers only (xfer 3); a completed IN or a submitted OUT carries the data.
        if e["xfer"] != 3 or not e["data"]:
            continue
        if want_dev is not None and e["dev"] != want_dev:
            continue
        inbound = bool(e["ep"] & 0x80)
        if inbound and e["type"] != "C":
            continue
        if not inbound and e["type"] != "S":
            continue
        key = (e["dev"], inbound)
        buf = sysex.setdefault(key, [])
        d = e["data"]
        for i in range(0, len(d) - 3, 4):
            cin = d[i] & 0x0F
            for b in d[i + 1:i + 1 + CIN_LEN.get(cin, 0)]:
                if b == 0xF0:
                    buf.clear()
                    buf.append(b)
                elif b == 0xF7 and buf:
                    raw = mv.decode(buf[1:])
                    out.append((e["t"], "<-" if inbound else "->", e["dev"], raw))
                    buf.clear()
                elif buf:
                    buf.append(b)

    mi = 0
    for t, direction, dev, raw in out:
        while mi < len(marks) and marks[mi][0] <= t:
            print(f"\n### {marks[mi][1]}")
            mi += 1
        print(f"{t:.3f} dev{dev} {direction} {mv.hexs(raw)}")
    while mi < len(marks):
        print(f"\n### {marks[mi][1]}")
        mi += 1


if __name__ == "__main__":
    main()

# m-vave frame helpers: raw 00 59 frames <-> base-128 packed sysex, per the blackbox notes.
import sys

def encode(raw):
    out, acc, n = [], 0, 0
    for b in raw:
        acc |= b << n; n += 8
        while n >= 7:
            out.append(acc & 0x7F); acc >>= 7; n -= 7
    if n: out.append(acc & 0x7F)
    return out

def decode(packed):
    out, acc, n = [], 0, 0
    for b in packed:
        acc |= (b & 0x7F) << n; n += 7
        while n >= 8:
            out.append(acc & 0xFF); acc >>= 8; n -= 8
    return out

def frame(op, payload):
    ln = len(payload)
    cs = (0xFF - (sum(payload) & 0xFF)) & 0xFF
    return [0x00, 0x59, op, ln & 0xFF, (ln >> 8) & 0xFF, (ln >> 16) & 0xFF] + list(payload) + [cs]

def hexs(b): return " ".join(f"{x:02X}" for x in b)

if __name__ == "__main__":
    if sys.argv[1] == "enc":
        raw = [int(x, 16) for x in sys.argv[2:]]
        print(hexs([0xF0] + encode(raw) + [0xF7]))
    elif sys.argv[1] == "read":
        space, addr, size = int(sys.argv[2], 16), int(sys.argv[3], 16), int(sys.argv[4])
        p = [space] + list(addr.to_bytes(4, "little")) + list(size.to_bytes(3, "little"))
        print(hexs([0xF0] + encode(frame(0x23, p)) + [0xF7]))
    elif sys.argv[1] == "dec":
        # reads amidi -d output on stdin, prints each sysex decoded
        data = sys.stdin.read().split()
        msg = []
        for t in data:
            v = int(t, 16)
            if v == 0xF0: msg = []
            elif v == 0xF7: print(hexs(decode(msg))); msg = []
            else: msg.append(v)

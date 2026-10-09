# reads space 04 in chunks and writes the concatenated data; stops when a reply is missing or malformed.
import subprocess, sys
sys.path.insert(0, ".")
import mv
port, start, total, chunk, out = sys.argv[1], int(sys.argv[2], 16), int(sys.argv[3]), int(sys.argv[4]), sys.argv[5]
data = bytearray()
addr = start
while len(data) < total:
    req = mv.hexs([0xF0] + mv.encode(mv.frame(0x23, [4] + list(addr.to_bytes(4, "little")) + list(chunk.to_bytes(3, "little")))) + [0xF7])
    r = subprocess.run(["amidi", "-p", port, "-S", req, "-d", "-t", "1"], capture_output=True, text=True).stdout.split()
    msgs, cur = [], None
    for t in r:
        v = int(t, 16)
        if v == 0xF0: cur = []
        elif v == 0xF7 and cur is not None: msgs.append(mv.decode(cur)); cur = None
        elif cur is not None: cur.append(v)
    ok = [m for m in msgs if len(m) > 14 and m[2] == 0x23 and int.from_bytes(bytes(m[7:11]), "little") == addr]
    if not ok:
        print(f"no reply at {addr:#x}"); break
    m = ok[0]
    size = int.from_bytes(bytes(m[11:14]), "little")
    body = m[14:14 + size]
    cs = (0xFF - (sum(m[6:-1]) & 0xFF)) & 0xFF
    if cs != m[-1] or len(body) != chunk:
        print(f"bad reply at {addr:#x}: size {size} body {len(body)} cs {'ok' if cs == m[-1] else 'BAD'}"); break
    data += bytes(body)
    addr += chunk
open(out, "wb").write(data)
print(f"read {len(data)} bytes from {start:#x}")

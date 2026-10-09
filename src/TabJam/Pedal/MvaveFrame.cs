namespace TabJam.Pedal;

// the M-Vave frame, shared with the BlackBox: `00 59 op len[3] payload checksum`, sent as one
// SysEx with its bytes packed base-128 (a continuous LSB-first bit stream). The map of the
// Tank-G is in tools/tank-g/README.md; `mv.py` there is the reference for this file.
internal static class MvaveFrame
{
    public const byte OpAck = 0x00;
    public const byte OpVersion = 0x11;
    public const byte OpWrite = 0x22;
    public const byte OpRead = 0x23;

    public static byte[] Pack(ReadOnlySpan<byte> raw)
    {
        var output = new List<byte>(raw.Length * 8 / 7 + 1);
        int acc = 0, bits = 0;
        foreach (var b in raw)
        {
            acc |= b << bits;
            bits += 8;
            while (bits >= 7)
            {
                output.Add((byte)(acc & 0x7F));
                acc >>= 7;
                bits -= 7;
            }
        }
        if (bits > 0) output.Add((byte)(acc & 0x7F));
        return output.ToArray();
    }

    public static byte[] Unpack(ReadOnlySpan<byte> packed)
    {
        var output = new List<byte>(packed.Length * 7 / 8);
        int acc = 0, bits = 0;
        foreach (var b in packed)
        {
            acc |= (b & 0x7F) << bits;
            bits += 7;
            while (bits >= 8)
            {
                output.Add((byte)(acc & 0xFF));
                acc >>= 8;
                bits -= 8;
            }
        }
        return output.ToArray();
    }

    public static byte Checksum(ReadOnlySpan<byte> payload)
    {
        var sum = 0;
        foreach (var b in payload) sum += b;
        return (byte)(0xFF - (sum & 0xFF));
    }

    public static byte[] Build(byte op, ReadOnlySpan<byte> payload)
    {
        var frame = new byte[6 + payload.Length + 1];
        frame[0] = 0x00;
        frame[1] = 0x59;
        frame[2] = op;
        frame[3] = (byte)payload.Length;
        frame[4] = (byte)(payload.Length >> 8);
        frame[5] = (byte)(payload.Length >> 16);
        payload.CopyTo(frame.AsSpan(6));
        frame[^1] = Checksum(payload);
        return frame;
    }

    public static byte[] ToSysex(ReadOnlySpan<byte> frame) => [0xF0, .. Pack(frame), 0xF7];

    public static byte[] Version() => Build(OpVersion, []);

    public static byte[] Read(byte space, uint address, int size) => Build(OpRead, MemoryHeader(space, address, size));

    public static byte[] Write(byte space, uint address, ReadOnlySpan<byte> data) =>
        Build(OpWrite, [.. MemoryHeader(space, address, data.Length), .. data]);

    // space, 32-bit address and 24-bit size, all little endian: the head of every read and write.
    public static byte[] MemoryHeader(byte space, uint address, int size) =>
    [
        space, (byte)address, (byte)(address >> 8), (byte)(address >> 16), (byte)(address >> 24),
        (byte)size, (byte)(size >> 8), (byte)(size >> 16),
    ];

    // a raw frame with the right magic, length and checksum; anything else is noise.
    public static bool TryParse(ReadOnlySpan<byte> frame, out byte op, out byte[] payload)
    {
        op = 0;
        payload = [];
        if (frame.Length < 7 || frame[0] != 0x00 || frame[1] != 0x59) return false;
        var length = frame[3] | frame[4] << 8 | frame[5] << 16;
        if (frame.Length < 6 + length + 1) return false;
        var body = frame.Slice(6, length);
        if (Checksum(body) != frame[6 + length]) return false;
        op = frame[2];
        payload = body.ToArray();
        return true;
    }

    public readonly record struct Memory(byte Space, uint Address, int Size, byte[] Data);

    public static bool TryParseMemory(ReadOnlySpan<byte> payload, out Memory memory)
    {
        memory = default;
        if (payload.Length < 8) return false;
        var address = (uint)(payload[1] | payload[2] << 8 | payload[3] << 16 | payload[4] << 24);
        var size = payload[5] | payload[6] << 8 | payload[7] << 16;
        var data = payload[8..];
        memory = new Memory(payload[0], address, size, data.Length > size ? data[..size].ToArray() : data.ToArray());
        return true;
    }

    public static string Hex(ReadOnlySpan<byte> bytes) => Convert.ToHexString(bytes);
}

namespace TabJam.Pedal;

// one Tank-G preset: the 21-byte block that sounds at 0x10000000 and that is stored 36 times in
// the preset table. Bytes 18–20 are not understood yet and travel untouched.
internal sealed class TankGPreset
{
    public const int Size = 21;

    // the bytes written live in one frame: GATE through CAB IR.
    public const int KnobsOffset = 4;
    public const int KnobsLength = 14;

    public byte[] Bytes { get; }

    public TankGPreset(ReadOnlySpan<byte> bytes)
    {
        if (bytes.Length != Size) throw new ArgumentException($"um preset tem {Size} bytes, vieram {bytes.Length}");
        Bytes = bytes.ToArray();
    }

    public TankGPreset Clone() => new(Bytes);

    public bool SameAs(TankGPreset other) => Bytes.AsSpan().SequenceEqual(other.Bytes);

    public byte this[int offset]
    {
        get => Bytes[offset];
        set => Bytes[offset] = value;
    }

    // 1A = 0, 1B = 1 … 9D = 35, as the pedal counts them.
    public static string Name(int slot) => $"{slot / 4 + 1}{"ABCD"[slot % 4]}";

    public static int Slot(int bank, int letter) => (bank - 1) * 4 + letter;
}

// a control of the block as the editor shows it: `Shown` is the stored byte plus `ShownOffset`.
internal sealed record TankGControl(string Label, int Offset, int Min, int Max, int ShownOffset = 0, string[]? Names = null)
{
    public int Shown(TankGPreset p) => p[Offset] + ShownOffset;

    public byte Stored(int shown) => (byte)Math.Clamp(shown - ShownOffset, 0, 255);
}

// the six blocks of the panel. On/off lives in bytes 0–3 for AMP, MOD, DLY and REV; GATE is off
// when its threshold is 0 and CAB IR when its slot is 0, as on the pedal's knobs.
internal sealed record TankGBlock(string Name, int? SwitchOffset, TankGControl[] Controls)
{
    // the editor's ranges were not captured: these come from the manual (9 amps, 3 MOD types,
    // 8 IR slots plus off) and from the factory presets, where amp knobs reach 114.
    public static readonly TankGBlock[] All =
    [
        new("GATE", null, [new("Limiar", 4, 1, 100)]),
        new("AMP", 0,
        [
            new("Tipo", 5, 1, 9, 1), new("Gain", 6, 0, 127), new("Treble", 7, 0, 127), new("Middle", 8, 0, 127),
            new("Bass", 9, 0, 127), new("Volume", 10, 0, 127),
        ]),
        new("MOD", 1, [new("FX", 11, 1, 3, 1, ["Chorus", "Phaser", "Tremolo"]), new("Speed", 12, 0, 100)]),
        new("DLY", 2, [new("Mix", 13, 1, 100, 1), new("Time", 14, 0, 100)]),
        new("REV", 3, [new("Decay", 15, 1, 100, 1), new("Mix", 16, 0, 100)]),
        new("CAB", null, [new("IR", 17, 1, 8)]),
    ];
}

using System.Collections.Concurrent;

namespace TabJam.Pedal;

// a Tank-G in memory, answering the frames the real one answered in the M-EFCS captures. It lets
// the panel run without the pedal (`--pedal-sim`) and the self-test check what the client sends.
internal sealed class SimulatedTankG : IPedalPort
{
    private readonly ConcurrentQueue<byte[]> _replies = new();
    private readonly object _gate = new();

    public byte[] Table { get; }
    public byte[] Live { get; } = new byte[TankGPreset.Size];
    public int Sounding { get; private set; }
    public bool Bypassed { get; private set; }
    public int Commits { get; private set; }

    // every write frame the client sent, as (address, data).
    public List<(uint Address, byte[] Data)> Writes { get; } = [];

    public string Name => "simulador";

    public SimulatedTankG(byte[]? table = null)
    {
        Table = table?.ToArray() ?? FactoryLike();
        Load(0);
    }

    // presets shaped like the factory ones: amp on, delay and reverb on, a type and IR per bank.
    private static byte[] FactoryLike()
    {
        var table = new byte[TankG.TableSize];
        table[0] = 0xA5;
        table[1] = 0x5A;
        var rng = new Random(97);
        for (var slot = 0; slot < TankG.PresetCount; slot++)
        {
            byte[] p =
            [
                1, 0, 1, 1, (byte)(slot % 3 == 2 ? 20 + slot : 0), (byte)(slot % 9), (byte)rng.Next(40, 115),
                (byte)rng.Next(40, 100), (byte)rng.Next(40, 100), (byte)rng.Next(40, 100), (byte)rng.Next(50, 100),
                0, 0, 6, 35, 5, 1, (byte)(slot / 4 % 9), 0xFF, 0, 0,
            ];
            p.CopyTo(table, 2 + slot * TankGPreset.Size);
        }
        return table;
    }

    // what the pedal's footswitches do: no frame goes out, the editor finds out by polling.
    public void Footswitch(int slot)
    {
        lock (_gate) Load(slot);
    }

    // pressing the lit footswitch again: the pedal goes to bypass.
    public void FootswitchBypass()
    {
        lock (_gate) Bypassed = true;
    }

    private void Load(int slot)
    {
        Sounding = slot;
        Bypassed = false;
        Table.AsSpan(2 + slot * TankGPreset.Size, TankGPreset.Size).CopyTo(Live);
    }

    // bank, bank, letter, 01; the letter is FF in bypass (see TankG.DecodeRegister).
    private byte[] RegisterValue() => [(byte)(Sounding / 4), (byte)(Sounding / 4), Bypassed ? (byte)0xFF : (byte)(Sounding % 4), 1];

    public void Send(ReadOnlySpan<byte> sysex)
    {
        if (sysex.Length < 2 || sysex[0] != 0xF0 || sysex[^1] != 0xF7) return;
        var frame = MvaveFrame.Unpack(sysex[1..^1]);
        if (!MvaveFrame.TryParse(frame, out var op, out var payload)) return;
        lock (_gate)
        {
            var reply = Handle(op, payload);
            if (reply != null) _replies.Enqueue(MvaveFrame.Pack(reply));
        }
    }

    private byte[]? Handle(byte op, byte[] payload)
    {
        if (op == MvaveFrame.OpVersion)
        {
            var text = new byte[27];
            "TANK-Gv2_097"u8.CopyTo(text);
            return MvaveFrame.Build(MvaveFrame.OpVersion, text);
        }
        if (!MvaveFrame.TryParseMemory(payload, out var m)) return null;
        if (op == MvaveFrame.OpRead)
        {
            var data = m.Space != 4 ? new byte[m.Size] : m.Address switch
            {
                // in bypass the real pedal reads the live block as zeros.
                0x10000000 => Bypassed ? new byte[Math.Min(m.Size, Live.Length)] : Live[..Math.Min(m.Size, Live.Length)],
                0x20000000 => RegisterValue(),
                0xD0000000 => [1],
                0 => Table[..Math.Min(m.Size, Table.Length)],
                var a when a >= 2 && a + m.Size <= Table.Length => Table[(int)a..((int)a + m.Size)],
                _ => new byte[m.Size],
            };
            return MvaveFrame.Build(MvaveFrame.OpRead, [.. MvaveFrame.MemoryHeader(m.Space, m.Address, data.Length), .. data]);
        }
        if (op != MvaveFrame.OpWrite) return null;
        Writes.Add((m.Address, m.Data));
        if (m.Space == 4)
        {
            switch (m.Address)
            {
                case >= 0x10000000 and < 0x10000000 + TankGPreset.Size:
                    m.Data.CopyTo(Live, (int)(m.Address - 0x10000000));
                    break;
                case >= 0xE0000000 and < 0xE0000000 + TankG.PresetCount:
                    Load((int)(m.Address - 0xE0000000));
                    break;
                case >= 0xE1000000 and < 0xE1000000 + TankG.PresetCount:
                    Bypassed = true;
                    break;
                case 0xF0000000:
                    Commits++;
                    break;
                case var a when a + m.Data.Length <= Table.Length:
                    m.Data.CopyTo(Table, (int)a);
                    break;
            }
        }
        return [0x00, 0x59, 0x00, 0x01, 0x00, 0x00, 0x00, 0xFF];
    }

    public byte[]? Receive(TimeSpan timeout) => _replies.TryDequeue(out var reply) ? reply : null;

    public void Discard() => _replies.Clear();

    public void Dispose()
    {
    }
}

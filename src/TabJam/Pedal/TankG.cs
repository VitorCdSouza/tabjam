namespace TabJam.Pedal;

// the M-Vave Tank-G over its USB MIDI port: one request at a time, each answered by the pedal
// (a read by its data, a write by the 8-byte ack). Addresses are those of tools/tank-g/README.md.
//
// Live edits are refused in bypass and while the sounding preset is unknown, and the table is
// only ever written one preset at a time: its `A5 5A` header is never touched.
internal sealed class TankG : IDisposable
{
    public const int PresetCount = 36;
    public const int TableSize = 2 + PresetCount * TankGPreset.Size;

    private const byte Space = 0x04;
    private const uint Live = 0x10000000;
    private const uint Register = 0x20000000;
    private const uint LoadPreset = 0xE0000000;
    private const uint BypassPreset = 0xE1000000;
    private const uint Commit = 0xF0000000;

    private static readonly TimeSpan ReplyTimeout = TimeSpan.FromSeconds(1);

    private readonly IPedalPort _port;
    private readonly SemaphoreSlim _lock = new(1, 1);

    public string Version { get; private set; } = "";
    public string PortName => _port.Name;

    // the preset sounding now, when known; null means the client cannot tell, and then it edits nothing.
    public int? SoundingSlot { get; set; }

    // in bypass the live block reads all zero, so nothing is edited until a preset is loaded again.
    public bool Bypassed { get; set; }

    // the active preset register as read from the pedal: bank, bank, letter, 01, with letter FF in
    // bypass (1A = 00 00 00 01, 3C = 02 02 02 01, bypass on 3B = 02 02 FF 01). Which of the two
    // bank bytes is the one shown while BANK± flashes is not known, so they have to agree.
    public readonly record struct PresetRegister(int Bank, int? Slot, bool Bypassed);

    public static PresetRegister? DecodeRegister(ReadOnlySpan<byte> r)
    {
        if (r.Length != 4 || r[0] > 8 || r[0] != r[1]) return null;
        if (r[2] == 0xFF) return new PresetRegister(r[0], null, true);
        if (r[2] > 3) return null;
        return new PresetRegister(r[0], r[0] * 4 + r[2], false);
    }

    private TankG(IPedalPort port) => _port = port;

    public static async Task<TankG> ConnectAsync(IPedalPort port)
    {
        var pedal = new TankG(port);
        try
        {
            var reply = await pedal.TransactAsync(MvaveFrame.Version(), MvaveFrame.OpVersion, null);
            pedal.Version = System.Text.Encoding.ASCII.GetString(reply).TrimEnd('\0');
            if (!pedal.Version.StartsWith("TANK-G", StringComparison.Ordinal))
                throw new IOException($"{port.Name} não é uma Tank-G (respondeu “{pedal.Version}”)");
            return pedal;
        }
        catch
        {
            pedal.Dispose();
            throw;
        }
    }

    public static uint SlotAddress(int slot) => 2 + (uint)(slot * TankGPreset.Size);

    public async Task<byte[]> ReadRegisterAsync() => await ReadAsync(Register, 4);

    public async Task<TankGPreset> ReadLiveAsync() => new(await ReadAsync(Live, TankGPreset.Size));

    public async Task<TankGPreset> ReadSlotAsync(int slot) =>
        new(await ReadAsync(SlotAddress(slot), TankGPreset.Size));

    // `A5 5A` and the 36 presets: the same 758 bytes the editor's "share all" reads.
    public async Task<byte[]> ReadTableAsync()
    {
        var table = await ReadAsync(0, TableSize);
        if (table[0] != 0xA5 || table[1] != 0x5A) throw new IOException("a tabela de presets não começa com A5 5A");
        return table;
    }

    public static TankGPreset FromTable(byte[] table, int slot) =>
        new(table.AsSpan(2 + slot * TankGPreset.Size, TankGPreset.Size));

    public async Task LoadAsync(int slot)
    {
        CheckSlot(slot);
        await WriteAsync(LoadPreset + (uint)slot, [1]);
        SoundingSlot = slot;
        Bypassed = false;
    }

    public async Task BypassAsync()
    {
        if (SoundingSlot is not { } slot) throw new InvalidOperationException("não sei qual preset está tocando");
        await WriteAsync(BypassPreset + (uint)slot, [1]);
        Bypassed = true;
    }

    // AMP, MOD, DLY and REV on/off, bytes 0–3 of the sounding preset.
    public async Task SetSwitchAsync(int offset, bool on)
    {
        if (offset is < 0 or > 3) throw new ArgumentOutOfRangeException(nameof(offset));
        EditableSoundingSlot();
        await WriteAsync(Live + (uint)offset, [(byte)(on ? 1 : 0)]);
    }

    // GATE through CAB IR of the sounding preset in one frame, as the editor sends every knob turn.
    public async Task WriteKnobsAsync(TankGPreset preset)
    {
        EditableSoundingSlot();
        await WriteAsync(Live + TankGPreset.KnobsOffset,
            preset.Bytes.AsSpan(TankGPreset.KnobsOffset, TankGPreset.KnobsLength).ToArray());
    }

    // stores a block without committing; `CommitAsync` makes the stored presets stick.
    public async Task StoreAsync(int slot, TankGPreset preset)
    {
        CheckSlot(slot);
        // what the live block reads in bypass; never a preset anyone meant to keep.
        if (preset.Bytes.All(b => b == 0)) throw new InvalidOperationException("bloco todo zerado: não é gravado");
        await WriteAsync(SlotAddress(slot), preset.Bytes);
    }

    public Task CommitAsync() => WriteAsync(Commit, []);

    // the editor's save: store, commit, then load the slot so it sounds as stored.
    public async Task SaveAsync(int slot, TankGPreset preset)
    {
        await StoreAsync(slot, preset);
        await CommitAsync();
        await LoadAsync(slot);
    }

    private int EditableSoundingSlot()
    {
        if (SoundingSlot is not { } slot) throw new InvalidOperationException("não sei qual preset está tocando");
        if (Bypassed) throw new InvalidOperationException("em bypass: carregue o preset de novo para editar");
        return slot;
    }

    private static void CheckSlot(int slot)
    {
        if (slot is < 0 or >= PresetCount) throw new ArgumentOutOfRangeException(nameof(slot));
    }

    private async Task<byte[]> ReadAsync(uint address, int size)
    {
        var data = await TransactAsync(MvaveFrame.Read(Space, address, size), MvaveFrame.OpRead, address);
        if (data.Length != size) throw new IOException($"leitura de {address:X8}: vieram {data.Length} de {size} bytes");
        return data;
    }

    private async Task WriteAsync(uint address, byte[] data)
    {
        // whatever the caller meant: the table's `A5 5A` header is never written.
        if (address < SlotAddress(0)) throw new InvalidOperationException("escrita recusada: alcançaria o cabeçalho da tabela");
        await TransactAsync(MvaveFrame.Write(Space, address, data), MvaveFrame.OpAck, null);
    }

    // sends one frame and waits for the reply with `op` (and the same address, for reads).
    // Returns the data of a read, the text of the version, nothing useful for an ack.
    private async Task<byte[]> TransactAsync(byte[] frame, byte op, uint? address)
    {
        await _lock.WaitAsync();
        try
        {
            return await Task.Run(() =>
            {
                _port.Discard();
                _port.Send(MvaveFrame.ToSysex(frame));
                var deadline = DateTime.UtcNow + ReplyTimeout;
                while (DateTime.UtcNow < deadline)
                {
                    var message = _port.Receive(deadline - DateTime.UtcNow);
                    if (message == null) break;
                    if (!MvaveFrame.TryParse(MvaveFrame.Unpack(message), out var replyOp, out var payload)) continue;
                    if (replyOp != op) continue;
                    if (op == MvaveFrame.OpRead)
                    {
                        if (!MvaveFrame.TryParseMemory(payload, out var memory) || memory.Address != address) continue;
                        return memory.Data;
                    }
                    return payload;
                }
                throw new TimeoutException("o pedal não respondeu");
            });
        }
        finally
        {
            _lock.Release();
        }
    }

    public void Dispose() => _port.Dispose();
}

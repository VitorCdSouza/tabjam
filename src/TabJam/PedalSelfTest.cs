using TabJam.Pedal;

namespace TabJam;

// `TabJam --pedal-selftest` checks the Tank-G code without the pedal: the frames against mv.py
// and the M-EFCS captures, then the client against the simulator, its guards included.
// `TabJam --pedal-probe` only reads from the real pedal: version, register, live block, table.
internal static class PedalSelfTest
{
    private static int _failures;

    private static void Check(bool ok, string what)
    {
        if (!ok) _failures++;
        Console.WriteLine($"{(ok ? "ok  " : "FAIL")} {what}");
    }

    private static byte[] Hex(string hex) => Convert.FromHexString(hex.Replace(" ", ""));

    public static int Run()
    {
        _failures = 0;

        // sysex from `python3 mv.py enc …` and `mv.py read 04 20000000 4`.
        Check(MvaveFrame.ToSysex(MvaveFrame.Version()).SequenceEqual(Hex("F0 00 32 45 00 00 00 40 7F F7")), "version sysex");
        Check(MvaveFrame.ToSysex(MvaveFrame.Read(4, 0x20000000, 4))
            .SequenceEqual(Hex("F0 00 32 0D 41 00 00 00 02 00 00 00 00 42 00 00 00 57 01 F7")), "register read sysex");
        Check(MvaveFrame.ToSysex(MvaveFrame.Write(4, 0xE0000004, [1]))
            .SequenceEqual(Hex("F0 00 32 09 49 00 00 00 02 04 00 00 00 1E 00 00 00 01 2A 00 F7")), "load 2A sysex");

        // raw frames of the capture's save of 2A.
        var block = Hex("01 01 01 01 00 02 53 2B 57 4C 5C 02 05 13 23 09 0F 02 00 00 00");
        Check(MvaveFrame.Write(4, TankG.SlotAddress(4), block).SequenceEqual(
            Hex("00 59 22 1D 00 00 04 56 00 00 00 15 00 00 01 01 01 01 00 02 53 2B 57 4C 5C 02 05 13 23 09 0F 02 00 00 00 B6")),
            "store 2A frame");
        Check(MvaveFrame.Write(4, 0xF0000000, []).SequenceEqual(Hex("00 59 22 08 00 00 04 00 00 00 F0 00 00 00 0B")), "commit frame");
        Check(MvaveFrame.Write(4, 0x10000004, block.AsSpan(4, 14)).Length == 6 + 8 + 14 + 1, "knobs frame length");

        // a reply from the capture: the live block of 2A.
        var reply = Hex("00 59 23 1D 00 00 04 00 00 00 10 15 00 00 01 01 01 01 00 02 53 2B 57 4C 5C 02 05 13 23 09 0F 02 00 00 00 FC");
        Check(MvaveFrame.TryParse(MvaveFrame.Unpack(MvaveFrame.Pack(reply)), out var op, out var payload) && op == 0x23 &&
              MvaveFrame.TryParseMemory(payload, out var m) && m.Address == 0x10000000 && m.Data.SequenceEqual(block),
            "live reply parses");
        var bad = reply.ToArray();
        bad[^1] ^= 1;
        Check(!MvaveFrame.TryParse(bad, out _, out _), "bad checksum refused");

        var rng = new Random(1);
        var roundTrip = true;
        for (var n = 0; n < 800; n += 7)
        {
            var data = new byte[n];
            rng.NextBytes(data);
            var packed = MvaveFrame.Pack(data);
            roundTrip &= packed.All(b => b < 0x80) && MvaveFrame.Unpack(packed).SequenceEqual(data);
        }
        Check(roundTrip, "base-128 round trip, 0–800 bytes");

        // register values read from the pedal on 2026-10-09.
        foreach (var (hex, slot) in new[] { ("00000001", 0), ("01010001", 4), ("01010101", 5), ("02020201", 10), ("08080301", 35), ("00000101", 1) })
            Check(TankG.DecodeRegister(Hex(hex)) is { Slot: var s, Bypassed: false } && s == slot, $"register {hex} = {TankGPreset.Name(slot)}");
        Check(TankG.DecodeRegister(Hex("0202FF01")) is { Bank: 2, Slot: null, Bypassed: true }, "register 0202FF01 = bypass, bank 3");
        Check(TankG.DecodeRegister(Hex("01020001")) == null, "register with two different banks is unknown");

        // a suggested tone as Claude answers it, shaped by ToneAdvisor.Schema.
        using (var answer = System.Text.Json.JsonDocument.Parse("""
            {"GATE":{"on":false,"Limiar":20},"AMP":{"on":true,"Tipo":2,"Gain":40,"Treble":70,"Middle":60,"Bass":55,"Volume":80},
             "MOD":{"on":false,"FX":"Tremolo","Speed":30},"DLY":{"on":true,"Mix":10,"Time":30},"REV":{"on":true,"Decay":30,"Mix":20},
             "CAB":{"on":true,"IR":3},"summary":"limpo"}
            """))
        {
            var applied = ToneAdvice.Parse(answer.RootElement)?.ApplyTo(new TankGPreset(block));
            Check(applied != null && applied.Bytes.SequenceEqual(Hex("01 00 01 01 00 01 28 46 3C 37 50 02 1E 09 1E 1D 14 03 00 00 00")),
                "suggested tone: switches, offsets, GATE off at 0, bytes 18–20 kept");
        }
        using (var partial = System.Text.Json.JsonDocument.Parse("""{"summary":"x","AMP":{"on":true}}"""))
            Check(ToneAdvice.Parse(partial.RootElement) == null, "a tone missing blocks is refused");
        Check(System.Text.Json.JsonDocument.Parse(ToneAdvisor.Schema()).RootElement.GetProperty("required").GetArrayLength() == 7,
            "tone schema asks for the summary and six blocks");

        // 9D's level: gaps between notes are left out, and the volume rises 3 dB a step at most.
        var heard = new Loudness();
        for (var i = 0; i < 60; i++) heard.Push(i % 2 == 0 ? 0.1 : 0.001);
        Check(heard.Level is { } l20 && Math.Abs(l20 + 20) < 0.01, "level of 0.1 RMS playing with silent gaps is -20 dB");
        heard.Clear();
        for (var i = 0; i < 23; i++) heard.Push(0.1);
        Check(heard.Level == null, "no level before 24 played blocks");
        Check(Loudness.NextVolume(80, 6) == 40 && Loudness.NextVolume(40, -10) == 57 && Loudness.NextVolume(120, -6) == 127 &&
              Loudness.NextVolume(2, 40) == 1, "volume steps: 6 dB loud halves it, a quiet one rises 3 dB, within 1–127");
        var statePath = Path.Combine(Path.GetTempPath(), $"tabjam-tone-slot-{Environment.ProcessId}.json");
        File.WriteAllText(statePath, """{"Auto":true,"Back":0}""");
        Check(ToneSlotState.Load(statePath) is { Auto: true, Back: 0, Reference: null, Volumes: null }, "older tone-slot.json still loads");
        new ToneSlotState(true, 0, -18.5, new() { ["1-x"] = 70 }).Save(statePath);
        Check(ToneSlotState.Load(statePath) is { Reference: -18.5, Volumes: { } v } && v["1-x"] == 70, "reference and volumes saved");
        File.Delete(statePath);

        SimulatorChecks().GetAwaiter().GetResult();

        Console.WriteLine(_failures == 0 ? "pedal selftest ok" : $"pedal selftest: {_failures} failures");
        return _failures == 0 ? 0 : 1;
    }

    private static async Task SimulatorChecks()
    {
        var sim = new SimulatedTankG();
        using var pedal = await TankG.ConnectAsync(sim);
        Check(pedal.Version == "TANK-Gv2_097", $"version “{pedal.Version}”");
        Check((await pedal.ReadTableAsync()).SequenceEqual(sim.Table), "table read");

        // 1A is edited like any other preset.
        await pedal.LoadAsync(0);
        var live = await pedal.ReadLiveAsync();
        live[6] = 77;
        await pedal.SaveAsync(0, live);
        Check(TankG.FromTable(sim.Table, 0).SameAs(live) && sim.Table[0] == 0xA5 && sim.Table[1] == 0x5A, "save 1A, header kept");

        pedal.SoundingSlot = null;
        var unknown = false;
        try
        {
            await pedal.WriteKnobsAsync(live);
        }
        catch (InvalidOperationException)
        {
            unknown = true;
        }
        Check(unknown, "edits refused while the sounding preset is unknown");

        // 2A: live edit, save, save to, footswitch.
        await pedal.LoadAsync(4);
        live = await pedal.ReadLiveAsync();
        Check(live.SameAs(TankG.FromTable(sim.Table, 4)), "2A loads");
        live[6] = 60;
        live[4] = 30;
        await pedal.WriteKnobsAsync(live);
        await pedal.SetSwitchAsync(1, true);
        live[1] = 1;
        Check(new TankGPreset(sim.Live).SameAs(live), "live edits reach the live block");
        await pedal.SaveAsync(4, live);
        Check(TankG.FromTable(sim.Table, 4).SameAs(live) && sim.Commits == 2 && sim.Sounding == 4, "save 2A");
        await pedal.SaveAsync(9, live);
        Check(TankG.FromTable(sim.Table, 9).SameAs(live) && sim.Sounding == 9, "save to 3B");
        await pedal.BypassAsync();
        Check(sim.Bypassed, "bypass 3B");
        Check((await pedal.ReadLiveAsync()).Bytes.All(b => b == 0), "live block reads zeros in bypass");
        var inBypass = false;
        try
        {
            await pedal.WriteKnobsAsync(live);
        }
        catch (InvalidOperationException)
        {
            inBypass = true;
        }
        Check(inBypass, "edits refused in bypass");
        var zero = false;
        try
        {
            await pedal.StoreAsync(9, new TankGPreset(new byte[TankGPreset.Size]));
        }
        catch (InvalidOperationException)
        {
            zero = true;
        }
        Check(zero, "an all-zero block is not stored");
        await pedal.LoadAsync(9);

        var register = await pedal.ReadRegisterAsync();
        sim.Footswitch(2);
        Check(!(await pedal.ReadRegisterAsync()).SequenceEqual(register), "footswitch changes the register");

        Check(sim.Writes.All(w => w.Address >= TankG.SlotAddress(0)), "no write to the table header");
    }

    public static int Probe()
    {
        var port = AlsaRawMidi.FindPort();
        if (port == null)
        {
            Console.WriteLine("no Tank-G port (is the pedal passed through to the VM?)");
            return 1;
        }
        try
        {
            using var pedal = TankG.ConnectAsync(new AlsaRawMidi(port)).GetAwaiter().GetResult();
            Console.WriteLine($"{port}: {pedal.Version}");
            Console.WriteLine($"register {MvaveFrame.Hex(pedal.ReadRegisterAsync().GetAwaiter().GetResult())}");
            var live = pedal.ReadLiveAsync().GetAwaiter().GetResult();
            Console.WriteLine($"live     {MvaveFrame.Hex(live.Bytes)}");
            var table = pedal.ReadTableAsync().GetAwaiter().GetResult();
            for (var s = 0; s < TankG.PresetCount; s++)
            {
                var p = TankG.FromTable(table, s);
                Console.WriteLine($"{TankGPreset.Name(s)}       {MvaveFrame.Hex(p.Bytes)}{(p.SameAs(live) ? "  = live" : "")}");
            }
            return 0;
        }
        catch (Exception ex)
        {
            Console.WriteLine($"{port}: {ex.Message}");
            return 1;
        }
    }

    // `TabJam --pedal-hwtest` runs the panel's writes on the real pedal, on 2A and up only, and
    // puts everything back: the presets it touched from a backup it takes first, then 1A loaded.
    public static int HardwareTest()
    {
        _failures = 0;
        using var pedal = TankG.ConnectAsync(new AlsaRawMidi(AlsaRawMidi.FindPort()!)).GetAwaiter().GetResult();
        var backup = pedal.ReadTableAsync().GetAwaiter().GetResult();
        var dir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), ".local", "share", "tabjam", "tank-g");
        Directory.CreateDirectory(dir);
        var path = Path.Combine(dir, $"auto-hwtest-{DateTime.Now:yyyyMMdd-HHmmss}.bin");
        File.WriteAllBytes(path, backup);
        Console.WriteLine($"backup {path}");
        string H(byte[] b) => MvaveFrame.Hex(b);
        T Run<T>(Task<T> t) => t.GetAwaiter().GetResult();
        void Do(Task t) { t.GetAwaiter().GetResult(); Thread.Sleep(150); }
        var start1A = Run(pedal.ReadRegisterAsync());
        Console.WriteLine($"register 1A {H(start1A)}");
        try
        {
            foreach (var slot in new[] { 4, 5, 10, 35, 1 })
            {
                Do(pedal.LoadAsync(slot));
                var live = Run(pedal.ReadLiveAsync());
                var register = Run(pedal.ReadRegisterAsync());
                Check(TankG.DecodeRegister(register)?.Slot == slot, $"register {H(register)} = {TankGPreset.Name(slot)}");
                Check(live.SameAs(TankG.FromTable(backup, slot)), $"load {TankGPreset.Name(slot)}: live = stored");
            }

            Do(pedal.LoadAsync(4));
            var edit = Run(pedal.ReadLiveAsync());
            edit[6] = 60;
            Do(pedal.WriteKnobsAsync(edit));
            Check(Run(pedal.ReadLiveAsync())[6] == 60, "2A gain 83 -> 60 live");
            edit[1] = 0;
            Do(pedal.SetSwitchAsync(1, false));
            Check(Run(pedal.ReadLiveAsync()).SameAs(edit), "2A MOD off live, block as sent");
            Check(Run(pedal.ReadSlotAsync(4)).SameAs(TankG.FromTable(backup, 4)), "2A stored unchanged before save");

            Do(pedal.SaveAsync(4, edit));
            Check(Run(pedal.ReadSlotAsync(4)).SameAs(edit), "save 2A: stored");
            Check(Run(pedal.ReadLiveAsync()).SameAs(edit), "save 2A: sounding");

            Do(pedal.SaveAsync(9, edit));
            Check(Run(pedal.ReadSlotAsync(9)).SameAs(edit), "save to 3B: stored");
            Console.WriteLine($"register 3B {H(Run(pedal.ReadRegisterAsync()))}");

            var a = Run(pedal.ReadSlotAsync(8));
            var b = Run(pedal.ReadSlotAsync(9));
            Do(pedal.StoreAsync(9, a));
            Do(pedal.StoreAsync(8, b));
            Do(pedal.CommitAsync());
            Do(pedal.LoadAsync(9));
            Check(Run(pedal.ReadSlotAsync(8)).SameAs(b) && Run(pedal.ReadSlotAsync(9)).SameAs(a), "swap 3A/3B");
            Check(Run(pedal.ReadLiveAsync()).SameAs(a), "swap: 3B sounds old 3A");

            var regBefore = Run(pedal.ReadRegisterAsync());
            Do(pedal.BypassAsync());
            Check(TankG.DecodeRegister(Run(pedal.ReadRegisterAsync())) is { Bypassed: true, Bank: 2 }, "bypass 3B: register says bypass");
            Do(pedal.LoadAsync(9));
            Check(Run(pedal.ReadRegisterAsync()).SequenceEqual(regBefore), "bypass off: register back");
        }
        catch (Exception ex)
        {
            _failures++;
            Console.WriteLine($"FAIL {ex.GetType().Name}: {ex.Message}");
        }
        finally
        {
            var now = Run(pedal.ReadTableAsync());
            var changed = Enumerable.Range(1, TankG.PresetCount - 1)
                .Where(s => !TankG.FromTable(now, s).SameAs(TankG.FromTable(backup, s))).ToList();
            foreach (var s in changed) Do(pedal.StoreAsync(s, TankG.FromTable(backup, s)));
            if (changed.Count > 0) Do(pedal.CommitAsync());
            Do(pedal.LoadAsync(0));
            Console.WriteLine($"restored {string.Join(" ", changed.Select(TankGPreset.Name))}");
            Check(Run(pedal.ReadTableAsync()).SequenceEqual(backup), "table = backup");
            Check(Run(pedal.ReadRegisterAsync()).SequenceEqual(start1A), "register back to 1A");
            Check(Run(pedal.ReadLiveAsync()).SameAs(TankG.FromTable(backup, 0)), "1A sounding as stored");
        }
        Console.WriteLine(_failures == 0 ? "hwtest ok" : $"hwtest: {_failures} failures");
        return _failures == 0 ? 0 : 1;
    }
}

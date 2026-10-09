using System.Runtime.InteropServices;
using System.Text.RegularExpressions;

namespace TabJam.Pedal;

// what the pedal client needs from a MIDI port: whole SysEx messages out and in.
internal interface IPedalPort : IDisposable
{
    string Name { get; }

    void Send(ReadOnlySpan<byte> sysex);

    // the next complete SysEx message, without F0 and F7, or null when none arrives in time.
    byte[]? Receive(TimeSpan timeout);

    // drops whatever came in unasked, so the next reply is the one to the next request.
    void Discard();
}

// the pedal's USB MIDI port through ALSA rawmidi, opened non-blocking: the pedal only ever
// answers requests, so reads happen inline while a request waits for its reply.
internal sealed unsafe partial class AlsaRawMidi : IPedalPort
{
    private const string Lib = "libasound.so.2";
    private const int NonBlock = 0x0002;
    private const int EAgain = -11;

    [LibraryImport(Lib, EntryPoint = "snd_rawmidi_open", StringMarshalling = StringMarshalling.Utf8)]
    private static partial int Open(out nint input, out nint output, string name, int mode);

    [LibraryImport(Lib, EntryPoint = "snd_rawmidi_close")]
    private static partial int Close(nint rawmidi);

    [LibraryImport(Lib, EntryPoint = "snd_rawmidi_read")]
    private static partial nint Read(nint rawmidi, byte* buffer, nuint size);

    [LibraryImport(Lib, EntryPoint = "snd_rawmidi_write")]
    private static partial nint Write(nint rawmidi, byte* buffer, nuint size);

    [LibraryImport(Lib, EntryPoint = "snd_strerror")]
    private static partial nint StrError(int error);

    private static string Error(int code) => Marshal.PtrToStringUTF8(StrError(code)) ?? code.ToString();

    private nint _in, _out;
    private readonly List<byte> _pending = [];
    private readonly byte[] _buffer = new byte[1024];

    public string Name { get; }

    public AlsaRawMidi(string port)
    {
        var rc = Open(out _in, out _out, port, NonBlock);
        if (rc < 0) throw new IOException($"{port}: {Error(rc)}");
        Name = port;
    }

    // the card whose name has `namePart` and that carries a MIDI port, as `hw:N,0,0`.
    // TABJAM_PEDAL_PORT overrides the search.
    public static string? FindPort(string namePart = "USB Composite Device")
    {
        if (Environment.GetEnvironmentVariable("TABJAM_PEDAL_PORT") is { Length: > 0 } forced) return forced;
        const string cards = "/proc/asound/cards";
        if (!File.Exists(cards)) return null;
        // " 4 [Device         ]: USB-Audio - USB Composite Device", then a second line with the long name.
        int? card = null;
        foreach (var line in File.ReadLines(cards))
        {
            var head = Regex.Match(line, @"^\s*(\d+)\s+\[");
            if (head.Success) card = int.Parse(head.Groups[1].Value);
            if (card is { } n && line.Contains(namePart, StringComparison.OrdinalIgnoreCase) &&
                File.Exists($"/proc/asound/card{n}/midi0"))
                return $"hw:{n},0,0";
        }
        return null;
    }

    public void Send(ReadOnlySpan<byte> sysex)
    {
        fixed (byte* p = sysex)
        {
            var sent = 0;
            var deadline = Environment.TickCount64 + 2000;
            while (sent < sysex.Length)
            {
                var n = (int)Write(_out, p + sent, (nuint)(sysex.Length - sent));
                if (n == EAgain)
                {
                    if (Environment.TickCount64 > deadline) throw new TimeoutException("a porta MIDI não aceitou o envio");
                    Thread.Sleep(1);
                    continue;
                }
                if (n < 0) throw new IOException($"{Name}: {Error(n)}");
                sent += n;
            }
        }
    }

    public byte[]? Receive(TimeSpan timeout)
    {
        var deadline = Environment.TickCount64 + (long)timeout.TotalMilliseconds;
        while (true)
        {
            if (TakeMessage() is { } message) return message;
            if (!Fill())
            {
                if (Environment.TickCount64 >= deadline) return null;
                Thread.Sleep(1);
            }
        }
    }

    public void Discard()
    {
        while (Fill())
        {
        }
        _pending.Clear();
    }

    // reads what is waiting; false when nothing was.
    private bool Fill()
    {
        fixed (byte* p = _buffer)
        {
            var n = (int)Read(_in, p, (nuint)_buffer.Length);
            if (n == EAgain || n == 0) return false;
            if (n < 0) throw new IOException($"{Name}: {Error(n)}");
            for (var i = 0; i < n; i++)
            {
                // realtime bytes may sit anywhere, even inside a SysEx; they carry nothing here.
                if (_buffer[i] < 0xF8) _pending.Add(_buffer[i]);
            }
            return true;
        }
    }

    private byte[]? TakeMessage()
    {
        var start = _pending.IndexOf(0xF0);
        if (start < 0)
        {
            _pending.Clear();
            return null;
        }
        var end = _pending.IndexOf(0xF7, start + 1);
        if (end < 0)
        {
            if (start > 0) _pending.RemoveRange(0, start);
            return null;
        }
        // a message cut short is dropped: the last F0 before the F7 starts the whole one.
        start = _pending.LastIndexOf(0xF0, end);
        var message = _pending.GetRange(start + 1, end - start - 1).ToArray();
        _pending.RemoveRange(0, end + 1);
        return message;
    }

    public void Dispose()
    {
        if (_in != 0) Close(_in);
        if (_out != 0) Close(_out);
        _in = _out = 0;
    }
}

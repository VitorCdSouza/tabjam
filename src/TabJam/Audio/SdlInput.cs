using System.Collections.Concurrent;
using System.Diagnostics;
using System.Runtime.InteropServices;

namespace TabJam.Audio;

public enum InputChannel
{
    Mix,
    Left,
    Right,
}

// listens to one recording device and runs the pitch tracker on its own thread, off the audio callback.
public sealed unsafe class SdlInput : IDisposable
{
    private const int Rate = 44100;

    private readonly BlockingCollection<float[]> _chunks = new(boundedCapacity: 256);
    private readonly Thread _worker;
    private readonly Stopwatch _clock = Stopwatch.StartNew();
    private nint _stream;
    private GCHandle _self;
    private float[] _scratch = new float[4096];
    private volatile InputChannel _channel;

    // raised on the analysis thread.
    public event Action<PitchFrame>? Frame;
    public event Action<DetectedNote>? Note;
    // the pitch of a note just started, raised for each of its first frames once sure, as (start number, MIDI note):
    // sooner than Note, which waits for the pitch to hold.
    public event Action<int, int>? Struck;

    public SdlInput(uint device, InputChannel channel)
    {
        _channel = channel;
        Sdl.EnsureAudio();
        _self = GCHandle.Alloc(this);
        // SDL converts whatever the device runs at (the pedalboard is s24le 44.1 kHz) to float stereo.
        var spec = new Sdl.AudioSpec { Format = Sdl.AudioF32, Channels = 2, Freq = Rate };
        _stream = Sdl.OpenAudioDeviceStream(device, &spec, &OnAudio, GCHandle.ToIntPtr(_self));
        if (_stream == 0)
        {
            _self.Free();
            throw new InvalidOperationException("SDL recording: " + Sdl.Error);
        }

        _worker = new Thread(Analyze) { IsBackground = true, Name = "pitch" };
        _worker.Start();
        Sdl.ResumeAudioStreamDevice(_stream);
    }

    public InputChannel Channel
    {
        get => _channel;
        set => _channel = value;
    }

    [UnmanagedCallersOnly]
    private static void OnAudio(nint userdata, nint stream, int additionalAmount, int totalAmount)
    {
        var self = (SdlInput)GCHandle.FromIntPtr(userdata).Target!;
        self.Read(stream, additionalAmount);
    }

    private void Read(nint stream, int available)
    {
        if (available <= 0) return;
        if (_scratch.Length * sizeof(float) < available) _scratch = new float[available / sizeof(float)];
        int got;
        fixed (float* p = _scratch) got = Sdl.GetAudioStreamData(stream, p, available);
        if (got <= 0) return;

        var frames = got / sizeof(float) / 2;
        var mono = new float[frames];
        var channel = _channel;
        for (var i = 0; i < frames; i++)
        {
            float l = _scratch[2 * i], r = _scratch[2 * i + 1];
            mono[i] = channel switch
            {
                InputChannel.Left => l,
                InputChannel.Right => r,
                _ => (l + r) * 0.5f,
            };
        }
        // a stalled analysis thread drops audio rather than blocking the device.
        _chunks.TryAdd(mono);
    }

    private void Analyze()
    {
        var frame = new float[Yin.Frame];
        var diff = new float[Yin.TauMax];
        var filled = 0;
        var tracker = new NoteTracker();

        foreach (var chunk in _chunks.GetConsumingEnumerable())
        {
            var offset = 0;
            while (offset < chunk.Length)
            {
                var take = Math.Min(Yin.Frame - filled, chunk.Length - offset);
                Array.Copy(chunk, offset, frame, filled, take);
                filled += take;
                offset += take;
                if (filled < Yin.Frame) continue;

                var result = Yin.Detect(frame, Rate, diff);
                Frame?.Invoke(result);
                var note = tracker.Push(result, _clock.Elapsed);
                if (tracker.Struck is { } struck) Struck?.Invoke(tracker.Starts, struck);
                if (note is { } n) Note?.Invoke(n);

                // slide the window by one hop.
                Array.Copy(frame, Yin.Hop, frame, 0, Yin.Frame - Yin.Hop);
                filled = Yin.Frame - Yin.Hop;
            }
        }
    }

    public void Dispose()
    {
        if (_stream != 0) Sdl.DestroyAudioStream(_stream);
        _stream = 0;
        _chunks.CompleteAdding();
        if (_self.IsAllocated) _self.Free();
    }
}

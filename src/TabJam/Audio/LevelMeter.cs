using System.Runtime.InteropServices;

namespace TabJam.Audio;

// the level of one recording device in blocks of 4096 frames (93 ms at 44.1 kHz), with no pitch work: the pedal
// panel weighs with it how loud a preset plays on what the pedalboard sends over USB.
public sealed unsafe class LevelMeter : IDisposable
{
    private const int Rate = 44100;
    private const int BlockFrames = 4096;

    private nint _stream;
    private GCHandle _self;
    private float[] _scratch = new float[8192];
    private double _sum;
    private int _frames;

    // the RMS of both channels over one block, raised on SDL's audio thread.
    public event Action<double>? Block;

    public LevelMeter(uint device)
    {
        Sdl.EnsureAudio();
        _self = GCHandle.Alloc(this);
        var spec = new Sdl.AudioSpec { Format = Sdl.AudioF32, Channels = 2, Freq = Rate };
        _stream = Sdl.OpenAudioDeviceStream(device, &spec, &OnAudio, GCHandle.ToIntPtr(_self));
        if (_stream == 0)
        {
            _self.Free();
            throw new InvalidOperationException("SDL recording: " + Sdl.Error);
        }
        Sdl.ResumeAudioStreamDevice(_stream);
    }

    // the pedalboard shows up as a generic USB composite device, as the listening input picks it; null when it is
    // not there.
    public static LevelMeter? OpenPedal()
    {
        var device = Sdl.RecordingDevices()
            .FirstOrDefault(d => d.Name.Contains("USB Composite", StringComparison.OrdinalIgnoreCase));
        return device.Name == null ? null : new LevelMeter(device.Id);
    }

    [UnmanagedCallersOnly]
    private static void OnAudio(nint userdata, nint stream, int additionalAmount, int totalAmount)
    {
        var self = (LevelMeter)GCHandle.FromIntPtr(userdata).Target!;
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
        for (var i = 0; i < frames; i++)
        {
            float l = _scratch[2 * i], r = _scratch[2 * i + 1];
            _sum += l * l + r * r;
            if (++_frames < BlockFrames) continue;
            Block?.Invoke(Math.Sqrt(_sum / (2 * BlockFrames)));
            _sum = 0;
            _frames = 0;
        }
    }

    public void Dispose()
    {
        if (_stream != 0) Sdl.DestroyAudioStream(_stream);
        _stream = 0;
        if (_self.IsAllocated) _self.Free();
    }
}

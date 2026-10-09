using AlphaTab.Core.EcmaScript;
using System.Runtime.InteropServices;
using AlphaTab;
using AlphaTab.Synth;
using TabJam.AlphaTabAvalonia;

namespace TabJam.Audio;

// plays alphaSynth's samples through SDL3, following the buffering of alphaTab's NAudio output:
// keep half the ring filled by asking the synth worker for more whenever the device takes some.
internal sealed unsafe class SdlSynthOutput : ISynthOutput
{
    // floats per synth request (stereo interleaved), the same chunk alphaTab's NAudio output uses.
    private const int BufferSize = 4096;
    private const int Rate = 44100;

    private readonly Lock _lock = new();
    private float[] _ring = [];
    private int _readPos;
    private int _count;
    private int _bufferCount;
    private int _requested;
    private float[] _scratch = [];
    private nint _stream;
    private GCHandle _self;

    public double SampleRate => Rate;

    public IEventEmitter Ready { get; } = new Emitter();
    public IEventEmitterOfT<double> SamplesPlayed { get; } = new Emitter<double>();
    public IEventEmitter SampleRequest { get; } = new Emitter();

    public void Activate()
    {
    }

    public void Open(double bufferTimeInMilliseconds)
    {
        // two buffer times of headroom: the samples come back through the UI thread, which can stall on a render.
        _bufferCount = Math.Max(4, (int)(bufferTimeInMilliseconds * Rate / 1000 / BufferSize) * 2);
        _ring = new float[BufferSize * _bufferCount];

        Sdl.EnsureAudio();
        _self = GCHandle.Alloc(this);
        var spec = new Sdl.AudioSpec { Format = Sdl.AudioF32, Channels = 2, Freq = Rate };
        _stream = Sdl.OpenAudioDeviceStream(Sdl.DefaultPlayback, &spec, &OnAudio, GCHandle.ToIntPtr(_self));
        if (_stream == 0) throw new InvalidOperationException("SDL playback: " + Sdl.Error);

        ((Emitter)Ready).Trigger();
    }

    public void Play()
    {
        RequestBuffers();
        Sdl.ResumeAudioStreamDevice(_stream);
    }

    public void Pause() => Sdl.PauseAudioStreamDevice(_stream);

    public void Destroy()
    {
        if (_stream != 0) Sdl.DestroyAudioStream(_stream);
        _stream = 0;
        if (_self.IsAllocated) _self.Free();
    }

    public void AddSamples(Float32Array samples)
    {
        var length = (int)samples.Length;
        lock (_lock)
        {
            for (var i = 0; i < length && _count < _ring.Length; i++)
            {
                _ring[(_readPos + _count) % _ring.Length] = (float)samples[i];
                _count++;
            }
            _requested--;
        }
    }

    public void ResetSamples()
    {
        lock (_lock)
        {
            _readPos = 0;
            _count = 0;
        }
    }

    private void RequestBuffers()
    {
        var half = _bufferCount / 2;
        int toRequest;
        lock (_lock)
        {
            // requested chunks count as buffered, or a slow worker would be asked for the same data twice.
            var buffered = _count + _requested * BufferSize;
            if (buffered >= half * BufferSize) return;
            toRequest = half;
            _requested += half;
        }
        for (var i = 0; i < toRequest; i++) ((Emitter)SampleRequest).Trigger();
    }

    [UnmanagedCallersOnly]
    private static void OnAudio(nint userdata, nint stream, int additionalAmount, int totalAmount)
    {
        if (additionalAmount <= 0) return;
        var self = (SdlSynthOutput)GCHandle.FromIntPtr(userdata).Target!;
        self.Fill(stream, additionalAmount);
    }

    private void Fill(nint stream, int bytes)
    {
        var floats = bytes / sizeof(float);
        if (_scratch.Length < floats) _scratch = new float[floats];
        int read;
        lock (_lock)
        {
            read = Math.Min(floats, _count);
            for (var i = 0; i < read; i++) _scratch[i] = _ring[(_readPos + i) % _ring.Length];
            _readPos = (_readPos + read) % _ring.Length;
            _count -= read;
        }
        // an underrun plays silence instead of stale samples.
        Array.Clear(_scratch, read, floats - read);
        fixed (float* p = _scratch) Sdl.PutAudioStreamData(stream, p, floats * sizeof(float));

        ((Emitter<double>)SamplesPlayed).Trigger(read / 2.0);
        RequestBuffers();
    }

    public Task<IList<ISynthOutputDevice>> EnumerateOutputDevices() =>
        Task.FromResult<IList<ISynthOutputDevice>>([]);

    public Task SetOutputDevice(ISynthOutputDevice? device) => Task.CompletedTask;

    public Task<ISynthOutputDevice?> GetOutputDevice() => Task.FromResult<ISynthOutputDevice?>(null);
}

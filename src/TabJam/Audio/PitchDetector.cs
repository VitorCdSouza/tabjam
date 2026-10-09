using System.Numerics;

namespace TabJam.Audio;

// one analysis frame: the pitch found in it, how sure, and how loud, over the whole frame and over its newest hop,
// which a pick lifts at once while the frame's level takes the whole frame to follow.
public readonly record struct PitchFrame(double Freq, double Confidence, double Rms, double HopRms)
{
    public bool HasPitch => Freq > 0;
    public double Midi => 69.0 + 12.0 * Math.Log2(Freq / 440.0);
}

// a note start, announced once per attack.
public readonly record struct DetectedNote(int Midi, double Cents, double Freq, double Confidence, TimeSpan Time)
{
    public string Name => Music.NoteName(Midi);
}

// YIN, ported from fretdeck's pitch.py with the same constants, which were tuned against a real guitar.
public static class Yin
{
    public const int Frame = 2048;
    public const int Hop = 512;

    // tau_max sets the lowest note: 44100 / 640 is 68.9 Hz, under the low E of a guitar in standard tuning.
    public const int TauMax = 640;
    private const int Window = Frame - TauMax;

    // 1400 Hz is above the 22nd fret of the high E string.
    public const double FMax = 1400.0;

    private const double Threshold = 0.12;

    // below this the frame is silence; a decaying string would otherwise keep producing octave noise.
    public const double SilenceRms = 0.012;

    public static PitchFrame Detect(ReadOnlySpan<float> frame, double sampleRate, Span<float> diff)
    {
        double sum = 0;
        foreach (var s in frame) sum += s * s;
        var rms = Math.Sqrt(sum / frame.Length);
        double hopSum = 0;
        foreach (var s in frame[^Hop..]) hopSum += s * s;
        var hopRms = Math.Sqrt(hopSum / Hop);
        if (rms < SilenceRms) return new PitchFrame(0, 0, rms, hopRms);

        Difference(frame, diff);
        CumulativeMean(diff);

        var tauMin = Math.Max(2, (int)(sampleRate / FMax));
        var tau = 0;
        for (var candidate = tauMin; candidate < TauMax; candidate++)
        {
            if (diff[candidate] >= Threshold) continue;
            // walk to the bottom of the dip instead of taking its first sample, which is where octave errors come from.
            while (candidate + 1 < TauMax && diff[candidate + 1] < diff[candidate]) candidate++;
            tau = candidate;
            break;
        }

        if (tau == 0)
        {
            tau = tauMin;
            for (var t = tauMin; t < TauMax; t++)
                if (diff[t] < diff[tau]) tau = t;
        }

        var freq = sampleRate / Parabolic(diff, tau);
        var confidence = Math.Clamp(1.0 - diff[tau], 0, 1);
        if (freq <= 0 || freq > FMax) return new PitchFrame(0, 0, rms, hopRms);
        return new PitchFrame(freq, confidence, rms, hopRms);
    }

    // d(tau) = sum (x[j] - x[j+tau])^2 over the window, vectorized; ~0.9M multiply-adds a frame.
    private static void Difference(ReadOnlySpan<float> x, Span<float> diff)
    {
        var head = x[..Window];
        var width = Vector<float>.Count;
        diff[0] = 0;
        for (var tau = 1; tau < TauMax; tau++)
        {
            var shifted = x.Slice(tau, Window);
            var acc = Vector<float>.Zero;
            var j = 0;
            for (; j <= Window - width; j += width)
            {
                var d = new Vector<float>(head[j..]) - new Vector<float>(shifted[j..]);
                acc += d * d;
            }
            var total = Vector.Sum(acc);
            for (; j < Window; j++)
            {
                var d = head[j] - shifted[j];
                total += d * d;
            }
            diff[tau] = total;
        }
    }

    // the normalization that makes the threshold mean the same thing at every pitch; tau 0 can never win.
    private static void CumulativeMean(Span<float> diff)
    {
        double running = 0;
        diff[0] = 1;
        for (var tau = 1; tau < TauMax; tau++)
        {
            running += diff[tau];
            diff[tau] = (float)(diff[tau] * tau / Math.Max(running, 1e-12));
        }
    }

    // the true minimum sits between samples; without this the high strings read in steps of several cents.
    private static double Parabolic(ReadOnlySpan<float> v, int tau)
    {
        if (tau <= 0 || tau >= TauMax - 1) return tau;
        double a = v[tau - 1], b = v[tau], c = v[tau + 1];
        var denom = a + c - 2 * b;
        return denom == 0 ? tau : tau + 0.5 * (a - c) / denom;
    }
}

// turns frames into note starts, as fretdeck's Tracker: a pitch has to hold for a few frames, and a
// note has to begin with a rise in level, so room noise holding one pitch is never a note.
public sealed class NoteTracker
{
    private const int MinFrames = 3;
    private const double MinConfidence = 0.7;
    private const double AttackRise = 2.0;
    private const double FloorFall = 0.5;
    private const double FloorRise = 0.02;

    // the pitch settles a frame or two after the strike; eight frames is 93 ms.
    private const int AttackMemory = 8;

    // a pick lifts the newest hop's level this far over the lowest of the three hops before it, even on a string
    // still ringing; the floor above only sees a rise out of quiet. A low E's period is about a hop long, so its
    // hops differ by a fifth or so on a steady note, under the rise.
    private const int PickSpan = 3;
    private const double PickRise = 1.4;
    // a new start needs this many frames (46 ms) after the last.
    private const int PickGap = 4;

    private int? _current;
    private int? _pending;
    private int _pendingCount;
    private int _silence;
    private double? _floor;
    private int _sinceRise = AttackMemory;
    private readonly double[] _recent = new double[PickSpan];
    private int _recentAt;
    private bool _picking;
    private int _sinceStart = AttackMemory;

    // the notes started so far, counted: by a pick, or by a new pitch on a sounding string (a hammer-on or a slide).
    public int Starts { get; private set; }

    // the pitch of the note just started, once two sure frames after its start agree on it, until it has had time
    // to settle: the first frame after a pick still holds the note before it.
    public int? Struck => _sinceStart < AttackMemory && _struckCount >= 2 ? _struckMidi : null;
    private int _struckMidi;
    private int _struckCount;

    public DetectedNote? Push(PitchFrame frame, TimeSpan time)
    {
        Rose(frame.Rms);
        // a pick starts the note over, so the same note picked again with no gap counts again.
        if (Picked(frame.HopRms))
        {
            Starts++;
            _sinceStart = 0;
            _sinceRise = 0;
            _current = null;
            _pendingCount = 0;
            _struckCount = 0;
        }
        else _sinceStart++;

        if (!frame.HasPitch || frame.Confidence < MinConfidence)
        {
            // three silent frames is 35 ms, enough for the same note played twice to count twice.
            if (++_silence >= 3)
            {
                _current = null;
                _pending = null;
                _pendingCount = 0;
            }
            return null;
        }

        _silence = 0;
        var exact = frame.Midi;
        var midi = (int)Math.Round(exact);
        _struckCount = midi == _struckMidi ? _struckCount + 1 : 1;
        _struckMidi = midi;

        if (midi != _pending)
        {
            _pending = midi;
            _pendingCount = 1;
            return null;
        }

        _pendingCount++;
        // a new pitch held two frames on a string still sounding starts a note without a pick.
        if (_pendingCount == 2 && _current != null && midi != _current && _sinceStart >= PickGap)
        {
            Starts++;
            _sinceStart = 0;
            _struckCount = 2;
        }
        if (_pendingCount != MinFrames || midi == _current) return null;

        // a note right after another with no gap is a hammer-on or a slide and has no attack of its own.
        if (_current == null && _sinceRise >= AttackMemory) return null;

        _current = midi;
        return new DetectedNote(midi, (exact - midi) * 100, frame.Freq, frame.Confidence, time);
    }

    private bool Picked(double rms)
    {
        var low = _recent.Min();
        _recent[_recentAt] = rms;
        _recentAt = (_recentAt + 1) % PickSpan;
        var rising = rms > Yin.SilenceRms && rms > low * PickRise;
        var picked = rising && !_picking && _sinceStart >= PickGap;
        _picking = rising;
        return picked;
    }

    private void Rose(double rms)
    {
        // the first frame is the room, unless it is loud.
        _floor ??= Math.Min(rms, Yin.SilenceRms);
        var rose = rms > _floor * AttackRise;
        var rate = rms > _floor ? FloorRise : FloorFall;
        _floor += (rms - _floor) * rate;
        _sinceRise = rose ? 0 : _sinceRise + 1;
    }
}

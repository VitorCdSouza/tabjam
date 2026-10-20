namespace TabJam.Pedal;

// how loud a preset plays, from the level meter's blocks. Blocks under the gate are the gaps between notes and are
// left out; the level is the 75th percentile, in dB, of the last 64 played blocks (about 6 s of playing), once 24
// (about 2 s) are in, so one hard strum or a quiet passage does not decide it.
internal sealed class Loudness
{
    // the pitch tracker's silence (Yin.SilenceRms): under it nothing is being played.
    public const double Gate = Audio.Yin.SilenceRms;
    // how far from the reference a preset may play and still count as matched.
    public const double Tolerance = 1.5;
    private const int Keep = 64;
    private const int Enough = 24;

    private readonly Queue<double> _db = new();

    public void Push(double rms)
    {
        if (rms < Gate) return;
        _db.Enqueue(20 * Math.Log10(rms));
        if (_db.Count > Keep) _db.Dequeue();
    }

    public double? Level
    {
        get
        {
            if (_db.Count < Enough) return null;
            var sorted = _db.Order().ToArray();
            return sorted[(int)(sorted.Length * 0.75)];
        }
    }

    public void Clear() => _db.Clear();

    // the AMP Volume that brings a preset playing `off` dB away from the reference back to it, taking the knob as
    // linear in amplitude. It rises at most 3 dB a step, so a wrong guess about the knob never jumps loud, and falls
    // as far as it takes.
    public static int NextVolume(int volume, double off)
    {
        var factor = Math.Min(Math.Pow(10, -off / 20), Math.Pow(10, 3 / 20.0));
        return Math.Clamp((int)Math.Round(volume * factor), 1, 127);
    }
}

using AlphaSkia;
using AlphaTab;
using BridgeImage = AlphaTab.Platform.Skia.AlphaSkiaBridge.AlphaSkiaImage;
using AlphaTab.Rendering;
using TabJam.Audio;
using TabJam.Songsterr;

namespace TabJam;

// `TabJam --selftest <outdir>` checks the pieces without a window: songsterr to Score, the
// renderer on Linux, the pitch detector on synthetic strings and the SDL device list.
internal static class SelfTest
{
    public static async Task<int> RunAsync(string outDir)
    {
        Directory.CreateDirectory(outDir);
        var failures = 0;

        var song = await new SongsterrClient().LoadAsync(439171);
        var settings = Settings();
        var score = ScoreBuilder.Build(song, settings);
        Console.WriteLine($"score: {score.Title} / {score.Artist}, {score.Tracks.Count} tracks, {score.MasterBars.Count} bars");

        var track = song.Meta.PopularTrack;
        var png = Path.Combine(outDir, "render.png");
        var size = RenderPng(score, settings, track, png);
        Console.WriteLine($"render: track {track} '{score.Tracks[track].Name}' {size.w}x{size.h} -> {png}");
        if (size.h < 200) failures++;

        // chord shapes from their names, written from the low string up as chord books do; fingers after the slash.
        int[] standard = [64, 59, 55, 50, 45, 40];
        foreach (var (name, want) in new[]
                 {
                     ("C", "x32010/x32010"), ("G", "320003/210003"), ("D", "xx0232/xx0132"), ("A", "x02220/x01230"),
                     ("E", "022100/023100"), ("Am", "x02210/x02310"), ("Em", "022000/012000"),
                     ("Dm", "xx0231/xx0231"), ("F", "133211/134211"), ("Bm", "x24432/x13421"),
                     ("E7", "020100/020100"), ("Am7", "x02010/x02010"), ("B", "x24442/x12341"),
                     ("D/F#", "200232/100243"), ("E5", "022xxx/012xxx"),
                 })
        {
            var shape = Chords.Shape(name, standard);
            var got = shape == null ? "none" : string.Concat(shape.Frets.Reverse().Select(f => f < 0 ? "x" : f.ToString())) +
                                               "/" + string.Concat(shape.Fingers.Reverse().Zip(shape.Frets.Reverse(),
                                                   (g, f) => f < 0 ? "x" : g.ToString()));
            var ok = got == want;
            if (!ok) failures++;
            Console.WriteLine($"chord: {name} -> {got} {(ok ? "ok" : $"FAIL (want {want})")}");
        }

        // a plucked string: fundamental plus decaying harmonics, the shape YIN has to cope with.
        foreach (var (name, freq) in new[] { ("E2", 82.41), ("A2", 110.0), ("G3", 196.0), ("E4", 329.63), ("B4", 493.88) })
        {
            var frame = Pluck(freq, 44100, Yin.Frame);
            var r = Yin.Detect(frame, 44100, new float[Yin.TauMax]);
            var midi = (int)Math.Round(r.Midi);
            var ok = Music.NoteName(midi) == name;
            if (!ok) failures++;
            Console.WriteLine($"yin: {name} {freq} Hz -> {r.Freq:F2} Hz {Music.NoteName(midi)} conf {r.Confidence:F2} {(ok ? "ok" : "FAIL")}");
        }

        // the same string picked again before it stops, then another note on it: every pick has to count, with
        // its pitch sure within a few frames of the pick.
        var picks = new[] { (0.10, 329.63), (0.30, 329.63), (0.45, 392.0), (0.60, 392.0) };
        var (heard, started) = Strikes(Picked(picks, 44100, 0.8), 44100);
        foreach (var (at, freq) in picks)
        {
            var first = heard.FirstOrDefault(h => h.At >= at);
            var name = Music.NoteName((int)Math.Round(69 + 12 * Math.Log2(freq / 440)));
            var late = (first.At - at) * 1000;
            var ok = first.Midi != 0 && Music.NoteName(first.Midi) == name && late < 60;
            if (!ok) failures++;
            Console.WriteLine($"pick: {name} at {at:F2}s -> {(first.Midi == 0 ? "-" : Music.NoteName(first.Midi))} " +
                              $"{late:F0} ms later {(ok ? "ok" : "FAIL")}");
        }
        var count = heard.Select(h => h.Pick).Distinct().Count();
        if (count != picks.Length || started != picks.Length) failures++;
        Console.WriteLine($"picks: {count} of {picks.Length} {(count == picks.Length ? "ok" : "FAIL")}");

        // a low string left ringing is one note: its hops differ with its period, which must not read as picks.
        foreach (var (name, freq) in new[] { ("E2", 82.41), ("A2", 110.0) })
        {
            var starts = Strikes(Picked([(0.05, freq)], 44100, 1.5), 44100).Starts;
            if (starts != 1) failures++;
            Console.WriteLine($"ringing: {name} -> {starts} notes {(starts == 1 ? "ok" : "FAIL")}");
        }

        foreach (var (id, devName) in Sdl.RecordingDevices()) Console.WriteLine($"input {id}: {devName}");

        Console.WriteLine(failures == 0 ? "selftest ok" : $"selftest: {failures} failures");
        return failures == 0 ? 0 : 1;
    }

    // `TabJam --listen <device name part> <seconds>` prints what the tracker hears on one input.
    public static int Listen(string namePart, int seconds)
    {
        var device = Sdl.RecordingDevices().FirstOrDefault(d => d.Name.Contains(namePart, StringComparison.OrdinalIgnoreCase));
        if (device.Name == null)
        {
            Console.WriteLine($"no input matching '{namePart}'");
            return 1;
        }
        Console.WriteLine($"listening to {device.Name} for {seconds}s");
        double peak = 0;
        using var input = new SdlInput(device.Id, InputChannel.Mix);
        input.Frame += f => peak = Math.Max(peak, f.Rms);
        input.Note += n => Console.WriteLine($"{n.Time.TotalSeconds,7:F3}s {n.Name,-4} {n.Cents,+5:+0;-0}¢ conf {n.Confidence:F2}");
        Thread.Sleep(seconds * 1000);
        Console.WriteLine($"peak rms {peak:F4}");
        return 0;
    }

    public static Settings Settings()
    {
        var s = new Settings();
#pragma warning disable CS0618 // the web version picks the view through it too
        s.Display.StaveProfile = StaveProfile.Tab;
#pragma warning restore CS0618
        s.Display.Scale = 1.05;
        s.Core.UseWorkers = false;
        ScoreBuilder.ShowSections(s);
        return s;
    }

    private static (int w, int h) RenderPng(AlphaTab.Model.Score score, Settings settings, int track, string path)
    {
        var renderer = new ScoreRenderer(settings) { Width = 1200 };
        var parts = new List<RenderFinishedEventArgs>();
        double totalW = 0, totalH = 0;
        renderer.PartialLayoutFinished.On(r => renderer.RenderResult(r.Id));
        renderer.PartialRenderFinished.On(r => parts.Add(r));
        renderer.RenderFinished.On(r =>
        {
            totalW = r.TotalWidth;
            totalH = r.TotalHeight;
        });
        renderer.Error.On(e => Console.WriteLine("render error: " + e));
        renderer.RenderScore(score, [track]);

        // only the first systems: enough to look at, small enough to open.
        var h = (int)Math.Min(totalH, 1400);
        using var canvas = new AlphaSkiaCanvas();
        canvas.BeginRender((int)totalW, h, 1);
        canvas.Color = AlphaSkiaCanvas.RgbaToColor(21, 17, 13, 255);
        canvas.FillRect(0, 0, (float)totalW, h);
        foreach (var p in parts)
        {
            if (p.RenderResult is not BridgeImage img) continue;
            using (img)
                canvas.DrawImage(img.Image, (float)p.X, (float)p.Y, (float)p.Width, (float)p.Height);
        }
        using var result = canvas.EndRender()!;
        File.WriteAllBytes(path, result.ToPng()!);
        return ((int)totalW, (int)totalH);
    }

    // a string picked at each time, each pick cutting the one before as on the same string.
    private static float[] Picked((double At, double Freq)[] picks, int rate, double seconds)
    {
        var x = new float[(int)(seconds * rate)];
        for (var p = 0; p < picks.Length; p++)
        {
            var start = (int)(picks[p].At * rate);
            var end = p + 1 < picks.Length ? (int)(picks[p + 1].At * rate) : x.Length;
            var tone = Pluck(picks[p].Freq, rate, end - start);
            Array.Copy(tone, 0, x, start, tone.Length);
        }
        return x;
    }

    // the first sure pitch of every pick, as SdlInput raises Struck, with the time the frame ends at, and the
    // notes the tracker started in all.
    private static (List<(int Pick, int Midi, double At)> Heard, int Starts) Strikes(float[] x, int rate)
    {
        var tracker = new NoteTracker();
        var diff = new float[Yin.TauMax];
        var heard = new List<(int Pick, int Midi, double At)>();
        for (var end = Yin.Frame; end <= x.Length; end += Yin.Hop)
        {
            var frame = Yin.Detect(x.AsSpan(end - Yin.Frame, Yin.Frame), rate, diff);
            var time = TimeSpan.FromSeconds((double)end / rate);
            tracker.Push(frame, time);
            if (tracker.Struck is not { } struck || heard.Count > 0 && heard[^1].Pick == tracker.Starts) continue;
            heard.Add((tracker.Starts, struck, time.TotalSeconds));
        }
        return (heard, tracker.Starts);
    }

    private static float[] Pluck(double freq, int rate, int length)
    {
        var x = new float[length];
        for (var i = 0; i < length; i++)
        {
            var t = (double)i / rate;
            double v = 0;
            for (var h = 1; h <= 6; h++) v += Math.Sin(2 * Math.PI * freq * h * t) / (h * 1.5);
            x[i] = (float)(0.3 * v * Math.Exp(-t * 3));
        }
        return x;
    }
}

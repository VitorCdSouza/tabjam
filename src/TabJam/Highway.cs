using System.Diagnostics;
using AlphaTab.Midi;
using AlphaTab.Model;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Media;
using Avalonia.Media.Immutable;
using Avalonia.Threading;
using Color = Avalonia.Media.Color;
using FontWeight = Avalonia.Media.FontWeight;

namespace TabJam;

// the "following" view, as Guitar Hero and Rocksmith draw a part: one lane per string (the low one on the left,
// E A D G B e), the track's notes coming down them in perspective with their fret written on, and a line near the
// bottom they cross as they sound. It follows the player; with listening on, a note heard while its gem is on the
// line lights the lane and counts as a hit.
public sealed class Highway : Control
{
    // how far ahead the lanes reach, and how far a gem is drawn past the line before it goes.
    private const double AheadMs = 2600, PastMs = 260;
    // a note heard this close to its time counts as played on it.
    private const double HitWindowMs = 200;
    // the far end of the lanes is drawn at 1 / (1 + Depth) of the near end's width.
    private const double Depth = 1.3;
    private const double NoteHeight = 26;
    // alphaTab's ticks per quarter note (its MidiUtils.QuarterTime, internal to it).
    private const double QuarterTicks = 960;

    private static readonly Typeface Face = new("Noto Sans Mono, DejaVu Sans Mono, monospace");
    private static readonly Typeface Bold = new("Noto Sans Mono, DejaVu Sans Mono, monospace", weight: FontWeight.Bold);

    // Rocksmith's string colors (red, yellow, blue, orange, green, purple from the low E up), toned to the palette.
    private static readonly Color[] LaneColors =
    [
        Color.Parse("#D9603F"), Color.Parse("#D9A441"), Color.Parse("#6E9CC4"),
        Color.Parse("#CF8B4C"), Color.Parse("#8FBF6F"), Color.Parse("#A889C9"),
    ];

    private sealed class Gem
    {
        public double Ms;
        public double EndMs;
        public int Lane;
        public int Fret;
        public int Midi;
        public bool Dead;
        // the gems of one beat share it, so one note heard of a chord plays the chord, as the wait counts it.
        public int Group;
        public bool Hit;
        public bool Missed;
    }

    private readonly List<Gem> _gems = [];
    private readonly List<(double Ms, bool Bar)> _lines = [];
    // the player's tempo map in playback order: from each tick on, the ms it falls on and the tempo after it.
    private readonly List<(double Tick, double Ms, double Tempo)> _tempo = [];
    private string[] _labels = [];
    private string? _message = "▸ abra uma música para seguir a faixa";

    // the player's last reported place, and when it was reported; between reports the clock runs on its own.
    private double _reportedMs;
    private long _reportedAt;
    private double _shownMs;
    private long _lastFrame;
    private bool _playing;
    private bool _framing;
    private double _speed = 1;
    private readonly Dictionary<int, long> _flash = [];
    private int _hits, _passed, _streak;
    // points as Guitar Hero counts them: a hit is worth more the nearer its time, times a multiplier that grows by
    // one every 10 in a row up to 4.
    private long _points;
    private (string Text, Color Color, long At)? _judgement;
    private const double PerfectMs = 60, GreatMs = 120;

    private int Multiplier => 1 + Math.Min(3, _streak / 10);

    public bool Listening { get; set; }

    // the count before the song starts: when it ends, and what starts then.
    private long _countEnd;
    private DispatcherTimer? _countTimer;

    public bool CountingIn => _countTimer != null;

    public void CountIn(int seconds, Action then)
    {
        CancelCountIn();
        _countEnd = Stopwatch.GetTimestamp() + seconds * Stopwatch.Frequency;
        _countTimer = new DispatcherTimer { Interval = TimeSpan.FromSeconds(seconds) };
        _countTimer.Tick += (_, _) =>
        {
            CancelCountIn();
            then();
        };
        _countTimer.Start();
        Frame();
    }

    public void CancelCountIn()
    {
        if (_countTimer == null) return;
        _countTimer.Stop();
        _countTimer = null;
        InvalidateVisual();
    }

    public Highway()
    {
        ClipToBounds = true;
    }

    // every played note of `track` in the order the player plays them, repeats unrolled, from its tick cache.
    public void Load(MidiTickLookup? cache, Track? track, string? message = null)
    {
        _gems.Clear();
        _lines.Clear();
        _tempo.Clear();
        _hits = _passed = _streak = 0;
        _points = 0;
        _judgement = null;
        _message = message;
        if (cache == null || track == null || message != null)
        {
            _labels = [];
            InvalidateVisual();
            return;
        }

        var tunings = track.Staves[0].StringTuning.Tunings;
        var strings = tunings.Count;
        // tunings run from the high string down; the lanes run from the low one up.
        _labels = Enumerable.Range(0, strings).Select(lane => Music.PitchClass((int)tunings[strings - 1 - lane])).ToArray();
        if (strings > 1 && _labels[^1] == _labels[0]) _labels[^1] = _labels[^1].ToLowerInvariant();

        foreach (var bar in cache.MasterBars)
        {
            AddTempo(bar.Start, bar.Tempo);
            foreach (var change in bar.TempoChanges) AddTempo(change.Tick, change.Tempo);
        }

        var group = 0;
        foreach (var bar in cache.MasterBars)
        {
            _lines.Add((TickToMs(bar.Start), true));
            var master = bar.MasterBar;
            var beatTicks = QuarterTicks * 4 / Math.Max(1, master.TimeSignatureDenominator);
            for (var t = bar.Start + beatTicks; t < bar.End - 1; t += beatTicks) _lines.Add((TickToMs(t), false));

            // a beat shows up in every lookup it spans; the first one it appears in starts where it does.
            var seen = new HashSet<Beat>();
            for (var lookup = bar.FirstBeat; lookup != null; lookup = lookup.NextBeat)
            {
                foreach (var item in lookup.HighlightedBeats)
                {
                    var beat = item.Beat;
                    if (beat.Voice.Bar.Staff.Track != track || beat.Voice.Bar.Staff.Index != 0 || !seen.Add(beat)) continue;
                    // a lookup's ticks count from its bar's start.
                    var start = TickToMs(bar.Start + lookup.Start);
                    var end = TickToMs(bar.Start + lookup.Start + beat.PlaybackDuration);
                    var any = false;
                    foreach (var note in beat.Notes)
                    {
                        if (!note.IsStringed || note.String < 1 || note.String > strings) continue;
                        var lane = (int)note.String - 1;
                        // a tied note lengthens the one it carries on.
                        if (note.IsTieDestination)
                        {
                            if (_gems.FindLast(g => g.Lane == lane) is { } held) held.EndMs = Math.Max(held.EndMs, end);
                            continue;
                        }
                        _gems.Add(new Gem
                        {
                            Ms = start, EndMs = end, Lane = lane, Fret = (int)note.Fret, Midi = (int)note.RealValue,
                            Dead = note.IsDead, Group = group,
                        });
                        any = true;
                    }
                    if (any) group++;
                }
                if (lookup == bar.LastBeat) break;
            }
        }
        _gems.Sort((a, b) => a.Ms.CompareTo(b.Ms));
        if (_gems.Count == 0) _message = "essa faixa não tem notas para seguir";
        InvalidateVisual();
    }

    private void AddTempo(double tick, double tempo)
    {
        if (tempo <= 0) return;
        if (_tempo.Count == 0)
        {
            _tempo.Add((tick, 0, tempo));
            return;
        }
        var last = _tempo[^1];
        if (tick < last.Tick) return;
        if (tempo == last.Tempo) return;
        var ms = last.Ms + (tick - last.Tick) * 60000 / (last.Tempo * QuarterTicks);
        if (tick == last.Tick) _tempo[^1] = (tick, last.Ms, tempo);
        else _tempo.Add((tick, ms, tempo));
    }

    private double TickToMs(double tick)
    {
        if (_tempo.Count == 0) return tick * 60000 / (120 * QuarterTicks);
        int lo = 0, hi = _tempo.Count - 1;
        while (lo < hi)
        {
            var mid = (lo + hi + 1) / 2;
            if (_tempo[mid].Tick <= tick) lo = mid;
            else hi = mid - 1;
        }
        var seg = _tempo[lo];
        return seg.Ms + (tick - seg.Tick) * 60000 / (seg.Tempo * QuarterTicks);
    }

    // the player's place, from its position events; a seek (or a pause going back to a beat's start) jumps to it.
    public void SetPosition(double tick, double speed)
    {
        _speed = speed > 0 ? speed : 1;
        var ms = TickToMs(tick);
        var jumped = Math.Abs(ms - Now()) > 150;
        _reportedMs = ms;
        _reportedAt = Stopwatch.GetTimestamp();
        if (!_playing || jumped)
        {
            _shownMs = ms;
            if (jumped) Rewind();
        }
        if (!_playing) InvalidateVisual();
    }

    public bool Playing
    {
        get => _playing;
        set
        {
            if (_playing == value) return;
            _playing = value;
            _reportedMs = _shownMs;
            _reportedAt = _lastFrame = Stopwatch.GetTimestamp();
            Frame();
        }
    }

    // where the player is now: the last report run on by the time since, while playing.
    private double Now() =>
        _playing ? _reportedMs + Stopwatch.GetElapsedTime(_reportedAt).TotalMilliseconds * _speed : _reportedMs;

    // the gems ahead of a jump back are new again.
    private void Rewind()
    {
        foreach (var g in _gems)
            if (g.Ms >= _shownMs - HitWindowMs) g.Hit = g.Missed = false;
    }

    // a note heard on the input: the nearest unplayed beat within the window with a note of that pitch (an octave
    // either way, as the low strings sometimes read up one) is played.
    public void Heard(int midi)
    {
        var now = _shownMs;
        Gem? best = null;
        foreach (var g in _gems)
        {
            if (g.Ms > now + HitWindowMs) break;
            if (g.Hit || g.Dead || g.Ms < now - HitWindowMs) continue;
            if ((midi - g.Midi) % 12 != 0 || Math.Abs(midi - g.Midi) > 12) continue;
            if (best == null || Math.Abs(g.Ms - now) < Math.Abs(best.Ms - now)) best = g;
        }
        if (best == null) return;
        var at = Stopwatch.GetTimestamp();
        foreach (var g in _gems)
        {
            if (g.Group != best.Group) continue;
            g.Hit = true;
            _flash[g.Lane] = at;
        }
        _hits++;
        _passed++;
        _streak++;
        var off = Math.Abs(best.Ms - now);
        var (text, color, worth) = off <= PerfectMs ? ("perfeito", Color.Parse("#D9A441"), 100)
            : off <= GreatMs ? ("ótimo", Color.Parse("#8FBF6F"), 70)
            : ("bom", Color.Parse("#A2968A"), 40);
        _points += worth * Multiplier;
        _judgement = (text, color, at);
        Frame();
    }

    protected override void OnAttachedToVisualTree(VisualTreeAttachmentEventArgs e)
    {
        base.OnAttachedToVisualTree(e);
        Frame();
    }

    protected override void OnPropertyChanged(AvaloniaPropertyChangedEventArgs change)
    {
        base.OnPropertyChanged(change);
        if (change.Property == IsVisibleProperty) Frame();
    }

    // one redraw a frame while the song plays or a lane still glows.
    private void Frame()
    {
        if (_framing || !IsEffectivelyVisible || TopLevel.GetTopLevel(this) is not { } top) return;
        _framing = true;
        top.RequestAnimationFrame(_ =>
        {
            _framing = false;
            InvalidateVisual();
            if (_playing || _flash.Count > 0 || _countTimer != null || _judgement != null) Frame();
        });
    }

    // the drawn clock runs at the player's pace and eases toward each report, so uneven reports never jerk the
    // gems; it never runs backwards except on a jump.
    private void Advance()
    {
        var at = Stopwatch.GetTimestamp();
        var dt = Stopwatch.GetElapsedTime(_lastFrame, at).TotalMilliseconds;
        _lastFrame = at;
        if (!_playing)
        {
            _shownMs = _reportedMs;
            return;
        }
        var target = Now();
        var next = _shownMs + Math.Clamp(dt, 0, 100) * _speed;
        next += (target - next) * 0.12;
        _shownMs = Math.Abs(target - next) > 150 ? target : Math.Max(_shownMs, next);
    }

    public override void Render(DrawingContext context)
    {
        var w = Bounds.Width;
        var h = Bounds.Height;
        context.FillRectangle(App.Brush("Bg"), new Rect(Bounds.Size));
        Advance();
        var now = _shownMs;

        if (_message != null || _labels.Length == 0)
        {
            Text(context, _message ?? "", w / 2, h / 2, App.Brush("Faint"), 13, Face);
            return;
        }

        var lanes = _labels.Length;
        var laneW = Math.Clamp((w - 120) / lanes, 44, 92);
        var cx = w / 2;
        var hitY = h - 64;
        var topY = 18.0;
        var far = 1 / (1 + Depth);
        // the vanishing point sits above the top so the far end of the lanes lands on it.
        var span = (hitY - topY) / (1 - far);

        double Scale(double ms) => 1 / (1 + Depth * Math.Max(-0.4, (ms - now) / AheadMs));
        double Y(double ms) => hitY - span * (1 - Scale(ms));
        double X(double offset, double ms) => cx + offset * Scale(ms);
        double LaneX(int lane) => (lane - (lanes - 1) / 2.0) * laneW;

        var half = lanes * laneW / 2;
        var bottomMs = now - PastMs;
        var topMs = now + AheadMs;

        // the board: a trapezoid from the far end to a little past the line.
        var board = Quad(X(-half, topMs), X(half, topMs), Y(topMs), X(-half, bottomMs), X(half, bottomMs), Y(bottomMs));
        context.DrawGeometry(App.Brush("Row"), null, board);
        var faint = (ISolidColorBrush)App.Brush("Faint");
        var edge = new Pen(faint, 1);
        foreach (var off in new[] { -half, half })
            context.DrawLine(edge, new Point(X(off, topMs), Y(topMs)), new Point(X(off, bottomMs), Y(bottomMs)));
        // a thin string down the middle of each lane, in its color.
        for (var lane = 0; lane < lanes; lane++)
        {
            var pen = new Pen(new ImmutableSolidColorBrush(LaneColor(lane, lanes), 0.4), 2);
            context.DrawLine(pen, new Point(X(LaneX(lane), topMs), Y(topMs)), new Point(X(LaneX(lane), bottomMs), Y(bottomMs)));
        }

        // bar lines across the board, the beats fainter between them.
        var barPen = new Pen(new ImmutableSolidColorBrush(faint.Color, 0.9), 1.5);
        var beatPen = new Pen(new ImmutableSolidColorBrush(faint.Color, 0.35), 1);
        foreach (var (ms, isBar) in _lines)
        {
            if (ms < bottomMs || ms > topMs) continue;
            var y = Y(ms);
            context.DrawLine(isBar ? barPen : beatPen, new Point(X(-half, ms), y), new Point(X(half, ms), y));
        }

        // the line notes sound on, with a target per lane that lights when its note is played.
        var flashAt = Stopwatch.GetTimestamp();
        context.DrawLine(new Pen(App.Brush("Ink"), 2), new Point(cx - half, hitY), new Point(cx + half, hitY));
        for (var lane = 0; lane < lanes; lane++)
        {
            var color = LaneColor(lane, lanes);
            var x = cx + LaneX(lane);
            var glow = 0.0;
            if (_flash.TryGetValue(lane, out var lit))
            {
                glow = 1 - Stopwatch.GetElapsedTime(lit, flashAt).TotalMilliseconds / 350;
                if (glow <= 0) _flash.Remove(lane);
            }
            var target = new Rect(x - laneW * 0.4, hitY - NoteHeight / 2, laneW * 0.8, NoteHeight);
            if (glow > 0) context.DrawRectangle(new ImmutableSolidColorBrush(color, 0.7 * glow), null, target.Inflate(4 * glow), 8, 8);
            context.DrawRectangle(null, new Pen(new ImmutableSolidColorBrush(color, 0.8), 2), target, 6, 6);
            Text(context, _labels[lane], x, hitY + 30, new ImmutableSolidColorBrush(color), 15, Bold);
        }

        // gems far to near, so the nearer ones draw over the ones behind; sustains first, under every gem.
        var first = _gems.FindIndex(g => g.EndMs >= bottomMs);
        if (first < 0) first = _gems.Count;
        var last = first;
        while (last < _gems.Count && _gems[last].Ms <= topMs) last++;
        for (var i = first; i < last; i++)
        {
            var g = _gems[i];
            if (g.EndMs - g.Ms < 300 || g.Dead) continue;
            var from = Math.Max(g.Ms, now);
            var to = Math.Min(g.EndMs, topMs);
            if (to <= from) continue;
            var x = LaneX(g.Lane);
            var tw = laneW * 0.06;
            var tail = Quad(X(x - tw, to), X(x + tw, to), Y(to), X(x - tw, from), X(x + tw, from), Y(from));
            var alpha = g.Missed ? 0.18 : 0.5;
            context.DrawGeometry(new ImmutableSolidColorBrush(LaneColor(g.Lane, lanes), alpha), null, tail);
        }
        var bg = App.Brush("Bg");
        for (var i = last - 1; i >= first; i--)
        {
            var g = _gems[i];
            if (g.Ms < bottomMs) continue;
            // passing the line unplayed while listening is a miss.
            if (Listening && !g.Hit && !g.Missed && g.Ms < now - HitWindowMs) Miss(g);
            // a played gem flies off at the line instead of crossing it.
            if (g.Hit && g.Ms < now) continue;
            var s = Scale(g.Ms);
            var x = X(LaneX(g.Lane), g.Ms);
            var y = Y(g.Ms);
            var gw = laneW * 0.8 * s;
            var gh = NoteHeight * s;
            var color = LaneColor(g.Lane, lanes);
            var fill = g.Missed ? new ImmutableSolidColorBrush(faint.Color) : new ImmutableSolidColorBrush(color);
            context.DrawRectangle(fill, new Pen(bg, 1.5), new Rect(x - gw / 2, y - gh / 2, gw, gh), 6 * s, 6 * s);
            Text(context, g.Dead ? "x" : $"{g.Fret}", x, y, bg, Math.Max(9, 16 * s), Bold);
        }

        if (Listening || _passed > 0)
        {
            var score = _passed == 0 ? "—" : $"{_hits}/{_passed}  {Math.Round(100.0 * _hits / _passed)}%";
            TextLeft(context, $"acertos {score}", 16, 16, App.Brush("Subtle"), 13, Face);
            TextLeft(context, $"sequência {_streak}", 16, 36, _streak >= 10 ? App.Brush("Brass") : App.Brush("Subtle"), 13, Face);
        }

        // the points and the multiplier in the right corner, the last hit's judgement right of the line, rising
        // and fading.
        if (Listening || _passed > 0)
        {
            var points = $"{_points:N0}".Replace(',', '.');
            TextRight(context, points, w - 16, 12, App.Brush("Ink"), 22, Bold);
            TextRight(context, $"x{Multiplier}", w - 16, 42, Multiplier > 1 ? App.Brush("Brass") : App.Brush("Subtle"), 15, Bold);
        }
        if (_judgement is { } j)
        {
            var age = Stopwatch.GetElapsedTime(j.At, flashAt).TotalMilliseconds;
            if (age > 800) _judgement = null;
            else
            {
                var fade = age < 500 ? 1 : 1 - (age - 500) / 300;
                var jx = (cx + half + w) / 2;
                Text(context, j.Text, jx, hitY - 90 - age * 0.04, new ImmutableSolidColorBrush(j.Color, fade),
                    30 + 8 * Math.Max(0, 1 - age / 120), Bold);
            }
        }

        // the count in, big over the middle of the lanes, each second shrinking as it runs out.
        if (_countTimer != null)
        {
            var left = Math.Max(0, (double)(_countEnd - Stopwatch.GetTimestamp()) / Stopwatch.Frequency);
            var second = Math.Max(1, (int)Math.Ceiling(left));
            var fraction = left - Math.Floor(left);
            var my = hitY / 2;
            context.DrawEllipse(new ImmutableSolidColorBrush(((ISolidColorBrush)bg).Color, 0.85), new Pen(App.Brush("Brass"), 2),
                new Point(cx, my), 70, 70);
            Text(context, $"{second}", cx, my - 4, App.Brush("Brass"), 64 + 24 * fraction, Bold);
            Text(context, "prepare-se", cx, my + 46, App.Brush("Subtle"), 12, Face);
        }
    }

    private void Miss(Gem g)
    {
        var any = false;
        foreach (var o in _gems)
        {
            if (o.Group != g.Group || o.Hit || o.Missed) continue;
            o.Missed = true;
            any = true;
        }
        if (!any) return;
        _passed++;
        _streak = 0;
        _judgement = ("errou", Color.Parse("#D9603F"), Stopwatch.GetTimestamp());
    }

    // the gems of a 4-string bass take the four low colors, a 7-string's low B the high E's purple.
    private static Color LaneColor(int lane, int lanes) =>
        LaneColors[lanes <= LaneColors.Length ? lane : (lane - (lanes - LaneColors.Length) + LaneColors.Length) % LaneColors.Length];

    private static StreamGeometry Quad(double farLeft, double farRight, double farY, double nearLeft, double nearRight,
        double nearY)
    {
        var geometry = new StreamGeometry();
        using var g = geometry.Open();
        g.BeginFigure(new Point(farLeft, farY), true);
        g.LineTo(new Point(farRight, farY));
        g.LineTo(new Point(nearRight, nearY));
        g.LineTo(new Point(nearLeft, nearY));
        g.EndFigure(true);
        return geometry;
    }

    private static void Text(DrawingContext context, string text, double x, double y, IBrush brush, double size,
        Typeface face)
    {
        var formatted = new FormattedText(text, System.Globalization.CultureInfo.InvariantCulture,
            FlowDirection.LeftToRight, face, size, brush);
        context.DrawText(formatted, new Point(x - formatted.Width / 2, y - formatted.Height / 2));
    }

    private static void TextRight(DrawingContext context, string text, double x, double y, IBrush brush, double size,
        Typeface face)
    {
        var formatted = new FormattedText(text, System.Globalization.CultureInfo.InvariantCulture,
            FlowDirection.LeftToRight, face, size, brush);
        context.DrawText(formatted, new Point(x - formatted.Width, y));
    }

    private static void TextLeft(DrawingContext context, string text, double x, double y, IBrush brush, double size,
        Typeface face)
    {
        var formatted = new FormattedText(text, System.Globalization.CultureInfo.InvariantCulture,
            FlowDirection.LeftToRight, face, size, brush);
        context.DrawText(formatted, new Point(x, y));
    }
}

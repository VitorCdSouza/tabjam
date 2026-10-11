namespace TabJam;

/// <summary>
/// A way to hold a chord on the neck. Strings are in alphaTab's order, the highest first; a fret of -1 is a
/// muted string, 0 an open one. Fingers are 1 (index) to 4 (little), 0 where no finger presses.
/// </summary>
public sealed record ChordShape(int[] Frets, int[] Fingers, int BarreFret)
{
    public int LowestFretted => Frets.Where(f => f > 0).DefaultIfEmpty(0).Min();
    public int HighestFret => Frets.Max();
}

/// <summary>
/// Songsterr gives a chord only as its name, so the shape is worked out here: the name gives the notes, and a
/// search over the neck in the track's own tuning picks the voicing a guitarist would reach for first, open
/// chords before barres, low on the neck before high.
/// </summary>
public static class Chords
{
    private static readonly Dictionary<string, int[]> Qualities = new()
    {
        [""] = [0, 4, 7], ["M"] = [0, 4, 7], ["maj"] = [0, 4, 7],
        ["m"] = [0, 3, 7], ["min"] = [0, 3, 7], ["-"] = [0, 3, 7],
        ["5"] = [0, 7],
        ["6"] = [0, 4, 7, 9], ["m6"] = [0, 3, 7, 9], ["69"] = [0, 4, 7, 9, 2], ["6/9"] = [0, 4, 7, 9, 2],
        ["7"] = [0, 4, 7, 10],
        ["maj7"] = [0, 4, 7, 11], ["M7"] = [0, 4, 7, 11], ["Maj7"] = [0, 4, 7, 11], ["7M"] = [0, 4, 7, 11],
        ["Δ"] = [0, 4, 7, 11], ["Δ7"] = [0, 4, 7, 11],
        ["m7"] = [0, 3, 7, 10], ["min7"] = [0, 3, 7, 10], ["-7"] = [0, 3, 7, 10],
        ["mmaj7"] = [0, 3, 7, 11], ["mMaj7"] = [0, 3, 7, 11], ["mM7"] = [0, 3, 7, 11],
        ["9"] = [0, 4, 7, 10, 2], ["maj9"] = [0, 4, 7, 11, 2], ["M9"] = [0, 4, 7, 11, 2], ["m9"] = [0, 3, 7, 10, 2],
        ["add9"] = [0, 4, 7, 2], ["add2"] = [0, 4, 7, 2], ["2"] = [0, 4, 7, 2], ["madd9"] = [0, 3, 7, 2],
        ["add11"] = [0, 4, 7, 5], ["11"] = [0, 7, 10, 2, 5], ["m11"] = [0, 3, 7, 10, 5], ["13"] = [0, 4, 7, 10, 9],
        ["sus2"] = [0, 2, 7], ["sus4"] = [0, 5, 7], ["sus"] = [0, 5, 7],
        ["7sus4"] = [0, 5, 7, 10], ["7sus"] = [0, 5, 7, 10], ["7sus2"] = [0, 2, 7, 10],
        ["dim"] = [0, 3, 6], ["°"] = [0, 3, 6], ["o"] = [0, 3, 6],
        ["dim7"] = [0, 3, 6, 9], ["°7"] = [0, 3, 6, 9], ["o7"] = [0, 3, 6, 9],
        ["m7b5"] = [0, 3, 6, 10], ["m7-5"] = [0, 3, 6, 10], ["ø"] = [0, 3, 6, 10], ["ø7"] = [0, 3, 6, 10],
        ["aug"] = [0, 4, 8], ["+"] = [0, 4, 8], ["+5"] = [0, 4, 8], ["#5"] = [0, 4, 8],
        ["7#5"] = [0, 4, 8, 10], ["+7"] = [0, 4, 8, 10], ["aug7"] = [0, 4, 8, 10], ["7b5"] = [0, 4, 6, 10],
        ["7b9"] = [0, 4, 7, 10, 1], ["7#9"] = [0, 4, 7, 10, 3],
    };

    private static readonly Dictionary<char, int> Letters = new()
    {
        ['C'] = 0, ['D'] = 2, ['E'] = 4, ['F'] = 5, ['G'] = 7, ['A'] = 9, ['B'] = 11,
    };

    private static readonly Dictionary<string, ChordShape?> Cache = [];

    // where the search stands while it goes from the bass string up: before the lowest note, among the notes
    // that ring, or past the top one.
    private enum Strum { Before, Ringing, After }

    private static int Mod12(int n) => ((n % 12) + 12) % 12;

    /// <summary>The root's pitch class, the chord's pitch classes and the bass's, or null for a name it cannot read.</summary>
    public static (int Root, int[] Notes, int Bass)? Parse(string name)
    {
        var text = name.Trim().Replace("(", "").Replace(")", "").Replace(" ", "");
        if (text.Length == 0 || !Letters.TryGetValue(char.ToUpperInvariant(text[0]), out var root)) return null;
        var i = 1;
        root = Mod12(root + Accidental(text, ref i));

        var suffix = text[i..];
        var bass = root;
        // "6/9" is a quality; any other slash names the bass note.
        var slash = suffix.StartsWith("6/9", StringComparison.Ordinal) ? suffix.IndexOf('/', 3) : suffix.IndexOf('/');
        if (slash >= 0)
        {
            var over = suffix[(slash + 1)..];
            suffix = suffix[..slash];
            if (over.Length == 0 || !Letters.TryGetValue(char.ToUpperInvariant(over[0]), out var b)) return null;
            var j = 1;
            bass = Mod12(b + Accidental(over, ref j));
        }
        suffix = suffix.Replace('♯', '#').Replace('♭', 'b');
        if (!Qualities.TryGetValue(suffix, out var intervals)) return null;
        return (root, intervals.Select(n => Mod12(root + n)).ToArray(), bass);
    }

    private static int Accidental(string text, ref int i)
    {
        var shift = 0;
        while (i < text.Length && text[i] is '#' or '♯' or 'b' or '♭')
        {
            // a 'b' right after the letter is a flat; "Cb" never stands for anything else in a chord name.
            shift += text[i] is '#' or '♯' ? 1 : -1;
            i++;
        }
        return shift;
    }

    /// <summary>The shape for <paramref name="name"/> on strings tuned to <paramref name="tuning"/> (MIDI, highest
    /// string first), or null when the name is not understood or nothing playable holds it.</summary>
    public static ChordShape? Shape(string name, IReadOnlyList<int> tuning)
    {
        var key = name + "|" + string.Join(",", tuning);
        lock (Cache)
        {
            if (Cache.TryGetValue(key, out var known)) return known;
        }
        var shape = Parse(name) is { } chord ? Search(chord.Notes, chord.Bass, tuning) : null;
        lock (Cache) Cache[key] = shape;
        return shape;
    }

    private static ChordShape? Search(int[] notes, int bass, IReadOnlyList<int> tuning)
    {
        var count = tuning.Count;
        var power = notes.Length == 2;
        // the fifth can be left out of a chord of four notes or more, as guitarists do.
        var fifth = Mod12(notes[0] + 7);
        var required = notes.Where(n => !(notes.Length >= 4 && n == fifth)).Distinct().ToArray();
        var allowed = notes.Append(bass).ToHashSet();
        var minSounding = power ? 2 : Math.Min(4, count);

        ChordShape? best = null;
        var bestScore = double.MinValue;
        var frets = new int[count];

        // a hand spans four frets: the window starts at `low`, open strings ring under any window.
        for (var low = 1; low <= 12; low++)
        {
            Place(count - 1, Strum.Before);

            // strings are muted only below the lowest note, and above the top one of a power chord.
            void Place(int s, Strum strum)
            {
                if (s < 0)
                {
                    Consider();
                    return;
                }
                if (strum != Strum.Ringing || power)
                {
                    frets[s] = -1;
                    Place(s - 1, strum == Strum.Before ? Strum.Before : Strum.After);
                }
                if (strum == Strum.After) return;
                for (var f = 0; f <= low + 3; f++)
                {
                    if (f > 0 && f < low) continue;
                    var pc = Mod12(tuning[s] + f);
                    if (strum == Strum.Before ? pc != bass : !allowed.Contains(pc)) continue;
                    frets[s] = f;
                    Place(s - 1, Strum.Ringing);
                }
            }

            void Consider()
            {
                var playing = frets.Count(f => f >= 0);
                // a power chord is two or three strings; more is a riff, not a chord.
                if (playing < minSounding || (power && playing > 3)) return;
                var pcs = new HashSet<int>();
                for (var s = 0; s < count; s++)
                    if (frets[s] >= 0) pcs.Add(Mod12(tuning[s] + frets[s]));
                if (!required.All(pcs.Contains)) return;
                if (Fingering(frets) is not { } hand) return;

                var used = hand.Fingers.Where(f => f > 0).Distinct().Count();
                // open strings belong to chords held near the nut; with a stretch to the fourth fret they make
                // odd shapes nobody reaches for first.
                var stretched = frets.Contains(0) && frets.Max() >= 4;
                var score = 2.0 * playing - 1.5 * frets.Max() - 0.5 * used - (pcs.Contains(fifth) ? 0 : 1) -
                            (stretched ? 1.5 : 0);
                if (score > bestScore)
                {
                    bestScore = score;
                    best = new ChordShape((int[])frets.Clone(), hand.Fingers, hand.Barre);
                }
            }
        }
        return best;
    }

    // fingers by fret, then from the bass up, as chord books number them. When four fingers do not reach, the
    // index bars the lowest fret, which needs two notes there and no open string ringing above them. Null when
    // even that leaves a note without a finger.
    private static (int[] Fingers, int Barre)? Fingering(int[] frets)
    {
        var fingers = new int[frets.Length];
        var pressed = Enumerable.Range(0, frets.Length).Where(s => frets[s] > 0).ToList();
        if (pressed.Count == 0) return (fingers, 0);

        var lowest = pressed.Min(s => frets[s]);
        var atLowest = pressed.Where(s => frets[s] == lowest).ToList();
        var bassmost = atLowest.Max();
        var barre = pressed.Count > 4 && atLowest.Count >= 2 && !Enumerable.Range(0, bassmost).Any(s => frets[s] == 0)
            ? lowest
            : 0;

        var next = 1;
        if (barre > 0)
        {
            foreach (var s in atLowest) fingers[s] = 1;
            next = 2;
        }
        foreach (var s in pressed.Where(s => fingers[s] == 0).OrderBy(s => frets[s]).ThenByDescending(s => s))
        {
            if (next > 4) return null;
            fingers[s] = next++;
        }
        return (fingers, barre);
    }
}

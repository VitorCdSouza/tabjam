using System.Text.RegularExpressions;
using AlphaTab;
using AlphaTab.Model;

namespace TabJam.Songsterr;

// capo on guitar tracks makes tab numbers relative to it (null keeps the song's own, as songsterr shows it);
// transpose moves every note along its string.
public sealed record BuildOptions(int? Capo = null, int Transpose = 0);

// builds an alphaTab Score from songsterr's per-track JSON; a port of the web version's lib/songsterr.ts.
public static partial class ScoreBuilder
{
    // songsterr uses 1024 for drum kits; everything else is a General MIDI program.
    public const int DrumsInstrumentId = 1024;
    private const int PercussionChannel = 9;

    // articulation ids alphaTab knows (PercussionMapper.instrumentArticulations); songsterr writes the same GP7 ids.
    private static readonly HashSet<int> KnownPercussion =
    [
        29, 30, 31, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57,
        58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71, 72, 73, 74, 75, 76, 77, 78, 79, 80, 81, 82, 83, 84, 85,
        86, 87, 91, 92, 93, 94, 95, 96, 97, 98, 99, 100, 101, 102, 103, 104, 105, 106, 107, 108, 109, 110, 111, 112,
        113, 114, 115, 116, 117, 118, 119, 120, 122, 123, 124, 125, 126, 127,
    ];

    private static readonly Dictionary<string, DynamicValue> Dynamics = new()
    {
        ["ppp"] = DynamicValue.PPP, ["pp"] = DynamicValue.PP, ["p"] = DynamicValue.P, ["mp"] = DynamicValue.MP,
        ["mf"] = DynamicValue.MF, ["f"] = DynamicValue.F, ["ff"] = DynamicValue.FF, ["fff"] = DynamicValue.FFF,
    };

    // alphaTab tempo references: 1 = eighth, 2 = quarter, 4 = half.
    private static readonly Dictionary<int, double> TempoReference = new() { [8] = 1, [4] = 2, [2] = 4 };

    // frets that fall below the capo after shifting, drawn in rust like the rest of the app's warnings.
    private static readonly Color OutOfReach = Color.FromJson("#d0714a")!;

    // songsterr bend tones are in hundredths of a whole step, alphaTab's in quarter tones.
    private static double ToQuarterTones(double tone) => Math.Round(tone / 25);

    // a tuplet of n fits in the largest power of two below n (3:2, 5:4, 6:4, 7:4, 9:8).
    private static double TupletDenominator(int n) => Math.Pow(2, Math.Floor(Math.Log2(n - 1)));

    [GeneratedRegex("guitar", RegexOptions.IgnoreCase)]
    private static partial Regex GuitarWord();

    [GeneratedRegex("bass", RegexOptions.IgnoreCase)]
    private static partial Regex BassWord();

    public static bool IsGuitar(string instrument) => GuitarWord().IsMatch(instrument) && !BassWord().IsMatch(instrument);

    public static Score Build(LoadedSong song, Settings settings, BuildOptions? options = null)
    {
        options ??= new BuildOptions();
        var score = new Score { Title = song.Meta.Title, Artist = song.Meta.Artist };

        var reference = song.Parts.MaxBy(p => p.Measures.Count)!;
        AddMasterBars(score, reference);
        var keys = KeySignatures(reference);

        for (var i = 0; i < song.Parts.Count; i++)
        {
            var name = i < song.Meta.Tracks.Count ? song.Meta.Tracks[i].Name : null;
            score.AddTrack(BuildTrack(song.Parts[i], name, i, keys, options));
        }

        SectionsAsText(score);
        score.Finish(settings);
        return score;
    }

    // alphaTab 1.8.4 lets two shareable effect bands share a row when one ends on the beat where the other starts
    // (EffectBandSlot.canBeUsed: lastBeat === firstBeat), so a section name lands on top of the chord on the same
    // first beat. the section goes on the text band instead, which never shares its row; ShowSections hides the
    // marker band and gives the text band the marker's font.
    private static void SectionsAsText(Score score)
    {
        foreach (var staff in score.Tracks.SelectMany(t => t.Staves))
        foreach (var bar in staff.Bars)
        {
            if (bar.MasterBar.Section?.Text is not { Length: > 0 } section) continue;
            if (bar.Voices.FirstOrDefault()?.Beats.FirstOrDefault() is not { } beat) continue;
            beat.Text = string.IsNullOrEmpty(beat.Text) ? section : $"{section} · {beat.Text}";
        }
    }

    /// <summary>The display side of <see cref="SectionsAsText"/>, for every settings a built score renders with.</summary>
    public static void ShowSections(Settings settings)
    {
        settings.Notation.Elements.Set(NotationElement.EffectMarker, false);
        var fonts = settings.Display.Resources.ElementFonts;
        if (fonts.Get(NotationElement.EffectMarker) is { } marker) fonts.Set(NotationElement.EffectText, marker);
    }

    private static void AddMasterBars(Score score, SongsterrPart part)
    {
        (double num, double den) signature = (4, 4);
        var tempos = part.Automations?.Tempo ?? [];

        for (var index = 0; index < part.Measures.Count; index++)
        {
            var m = part.Measures[index];
            var mb = new MasterBar();
            if (m.Signature is [var n, var d]) signature = (n, d);
            mb.TimeSignatureNumerator = signature.num;
            mb.TimeSignatureDenominator = signature.den;

            if (!string.IsNullOrEmpty(m.Marker?.Text)) mb.Section = new Section { Text = m.Marker.Text };
            mb.IsRepeatStart = m.RepeatStart;
            if (m.Repeat is > 0) mb.RepeatCount = m.Repeat.Value;
            if (m.AlternateEnding is { Count: > 0 })
                mb.AlternateEndings = m.AlternateEnding.Aggregate(0, (flags, e) => flags | (1 << ((int)e - 1)));
            // the same deprecated flag the web version sets; the per-bar line styles need a side songsterr does not give.
#pragma warning disable CS0618
            mb.IsDoubleBar = m.DoubleBarline;
#pragma warning restore CS0618

            foreach (var t in tempos.Where(t => t.Measure == index))
            {
                mb.TempoAutomations.Add(Automation.BuildTempoAutomation(t.Linear, 0, t.Bpm,
                    TempoReference.GetValueOrDefault((int)t.Type, 2), true));
            }
            score.AddMasterBar(mb);
        }

        if (score.MasterBars.Count > 0 && score.MasterBars[0].TempoAutomations.Count == 0)
            score.MasterBars[0].TempoAutomations.Add(Automation.BuildTempoAutomation(false, 0, 120, 2, true));
    }

    private readonly record struct Key(KeySignature Signature, KeySignatureType Type);

    // key signatures live on each bar since alphaTab 1.8; songsterr only writes them when they change.
    private static List<Key> KeySignatures(SongsterrPart part)
    {
        var current = new Key(KeySignature.C, KeySignatureType.Major);
        var keys = new List<Key>(part.Measures.Count);
        foreach (var m in part.Measures)
        {
            if (m.KeySignature is { } k)
            {
                var count = (int)Math.Abs(k.AccidentalCount);
                current = new Key((KeySignature)(k.TransposeAs == "b" ? -count : count),
                    k.Mode == "minor" ? KeySignatureType.Minor : KeySignatureType.Major);
            }
            keys.Add(current);
        }
        return keys;
    }

    private static Track BuildTrack(SongsterrPart part, string? name, int index, List<Key> keys, BuildOptions options)
    {
        var track = new Track
        {
            Name = !string.IsNullOrEmpty(name) ? name : part.Name ?? part.Instrument,
            ShortName = part.Instrument.Length > 10 ? part.Instrument[..10] : part.Instrument,
        };

        var isDrums = part.InstrumentId == DrumsInstrumentId;
        var info = track.PlaybackInfo;
        info.Volume = Math.Round((part.Volume ?? 1) * 15);
        info.Balance = Math.Round(8 + (part.Balance ?? 0) * 8);
        if (isDrums)
        {
            info.PrimaryChannel = info.SecondaryChannel = PercussionChannel;
            info.Program = 0;
        }
        else
        {
            // one channel per track so muting a track never silences another; 9 is percussion.
            int[] free = [0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 11, 12, 13, 14, 15];
            info.PrimaryChannel = info.SecondaryChannel = free[index % free.Length];
            info.Program = part.InstrumentId;
        }

        var staff = new Staff();
        track.AddStaff(staff);
        if (isDrums)
        {
            staff.IsPercussion = true;
            staff.ShowTablature = false;
            staff.ShowStandardNotation = true;
        }
        else
        {
            staff.StringTuning.Tunings = part.Tuning?.ToList() ?? DefaultTuning(part.Strings);
            staff.Capo = IsGuitar(part.Instrument) ? options.Capo ?? (int)(part.Capo ?? 0) : 0;
            // both on; the view setting (StaveProfile) picks which ones are drawn.
            staff.ShowStandardNotation = true;
            staff.ShowTablature = true;
        }

        var clef = isDrums ? Clef.Neutral : BassWord().IsMatch(part.Instrument) ? Clef.F4 : Clef.G2;
        var stringCount = staff.StringTuning.Tunings.Count;
        // songsterr frets are already relative to the song's own capo; ours shifts them further.
        var fretShift = isDrums ? 0 : options.Transpose + (int)(part.Capo ?? 0) - (int)staff.Capo;

        // alphaTab chains each voice into the same voice of the next bar, so every bar needs as many voices as the
        // fullest one; songsterr leaves a second voice out of the bars that do not use it.
        var voiceCount = Math.Max(1, part.Measures.Max(m => m.Voices?.Count ?? 0));
        var dynamics = DynamicValue.F;
        for (var i = 0; i < keys.Count; i++)
        {
            var bar = new Bar { Clef = clef };
            if (!isDrums)
            {
                bar.KeySignature = keys[i].Signature;
                bar.KeySignatureType = keys[i].Type;
            }
            staff.AddBar(bar);

            var voices = i < part.Measures.Count ? part.Measures[i].Voices ?? [] : [];
            for (var v = 0; v < voiceCount; v++)
            {
                var sv = v < voices.Count ? voices[v] : null;
                var voice = new Voice();
                bar.AddVoice(voice);
                if (sv?.Beats is not { Count: > 0 })
                {
                    voice.AddBeat(EmptyBeat());
                    continue;
                }
                foreach (var sb in sv.Beats)
                    voice.AddBeat(BuildBeat(sb, staff, isDrums, stringCount, fretShift, ref dynamics));
            }
        }
        return track;
    }

    private static List<double> DefaultTuning(double strings) =>
        Tuning.GetDefaultTuningFor(strings)?.Tunings.ToList() ?? [64, 59, 55, 50, 45, 40];

    private static Beat EmptyBeat() => new() { IsEmpty = true, Duration = Duration.Whole };

    private static Duration ToDuration(double type) => (int)type switch
    {
        1 => Duration.Whole,
        2 => Duration.Half,
        4 => Duration.Quarter,
        8 => Duration.Eighth,
        16 => Duration.Sixteenth,
        32 => Duration.ThirtySecond,
        64 => Duration.SixtyFourth,
        128 => Duration.OneHundredTwentyEighth,
        _ => Duration.Quarter,
    };

    private static Beat BuildBeat(SBeat sb, Staff staff, bool isDrums, int stringCount, int fretShift,
        ref DynamicValue dynamics)
    {
        var notes = sb.Notes ?? [];
        var beat = new Beat
        {
            Duration = ToDuration(sb.Type),
            Dots = sb.Dots ?? (sb.Dotted ? 1 : 0),
        };
        if (sb.Tuplet is > 1)
        {
            beat.TupletNumerator = sb.Tuplet.Value;
            beat.TupletDenominator = TupletDenominator((int)sb.Tuplet.Value);
        }

        if (sb.Velocity != null && Dynamics.TryGetValue(sb.Velocity, out var dyn)) dynamics = dyn;
        beat.Dynamics = dynamics;

        if (sb.GraceNote != null) beat.GraceType = sb.GraceNote == "onBeat" ? GraceType.OnBeat : GraceType.BeforeBeat;
        if (sb.PickStroke != null) beat.PickStroke = sb.PickStroke == "up" ? PickStroke.Up : PickStroke.Down;
        if (sb.BrushStroke != null)
            beat.BrushType = sb.BrushStroke.Direction == "up" ? BrushType.BrushUp : BrushType.BrushDown;
        else if (sb.UpStroke is > 0) beat.BrushType = BrushType.BrushUp;
        if (sb.Arpeggio != null)
            beat.BrushType = sb.Arpeggio.Direction == "up" ? BrushType.ArpeggioUp : BrushType.ArpeggioDown;
        if (sb.Tremolo || notes.Any(n => n.Tremolo)) beat.TremoloSpeed = Duration.ThirtySecond;
        if (sb.GradualVelocity != null)
            beat.Crescendo = sb.GradualVelocity == "crescendo" ? CrescendoType.Crescendo : CrescendoType.Decrescendo;
        if (sb.VibratoWithTremoloBar != null)
            beat.Vibrato = sb.VibratoWithTremoloBar == "wide" ? VibratoType.Wide : VibratoType.Slight;
        if (sb.TremoloBar?.Points is { Count: > 0 } whammy)
        {
            beat.WhammyBarType = WhammyType.Custom;
            foreach (var p in whammy) beat.AddWhammyBarPoint(new BendPoint(p.Position, ToQuarterTones(p.Tone)));
        }
        if (!string.IsNullOrEmpty(sb.Text?.Text)) beat.Text = sb.Text.Text;
        if (!string.IsNullOrEmpty(sb.Chord?.Text) && !isDrums)
        {
            var id = sb.Chord.Text;
            if (staff.Chords?.Has(id) != true)
                staff.AddChord(id, new Chord { Name = id, ShowDiagram = false, ShowFingering = false });
            beat.ChordId = id;
        }

        if (sb.Rest) return beat;

        foreach (var sn in notes)
        {
            if (sn.Rest || sn.Fret == null) continue;
            var note = isDrums ? BuildDrumNote(sn) : BuildStringNote(sn, stringCount, fretShift);
            if (note == null) continue;
            note.IsLetRing = sb.LetRing;
            note.IsPalmMute = sb.PalmMute;
            beat.AddNote(note);
        }
        return beat;
    }

    private static Note? BuildDrumNote(SNote sn)
    {
        // songsterr's "fret" on drum tracks is the articulation (MIDI-like) number.
        if (sn.Fret is not { } articulation || !KnownPercussion.Contains((int)articulation)) return null;
        var note = new Note { PercussionArticulation = articulation, IsGhost = sn.Ghost };
        if (sn.Accentuated is > 0)
            note.Accentuated = sn.Accentuated >= 2 ? AccentuationType.Heavy : AccentuationType.Normal;
        return note;
    }

    private static Note? BuildStringNote(SNote sn, int stringCount, int fretShift)
    {
        if (sn.String is not { } s || s < 0 || s >= stringCount || sn.Fret is not { } fret) return null;
        var note = new Note { Fret = fret + fretShift };
        if (note.Fret < 0)
        {
            var style = new NoteStyle();
            style.Colors.Set(NoteSubElement.GuitarTabFretNumber, OutOfReach);
            note.Style = style;
        }
        // songsterr counts strings from the highest (0); alphaTab from the lowest (1).
        note.String = stringCount - s;
        note.IsTieDestination = sn.Tie;
        note.IsDead = sn.Dead;
        note.IsGhost = sn.Ghost;
        note.IsStaccato = sn.Staccato;
        note.IsHammerPullOrigin = sn.Hp;
        if (sn.Accentuated is > 0)
            note.Accentuated = sn.Accentuated >= 2 ? AccentuationType.Heavy : AccentuationType.Normal;
        if (sn.LeftHandVibrato != null)
            note.Vibrato = sn.LeftHandVibrato == "wide" ? VibratoType.Wide : VibratoType.Slight;

        switch (sn.Slide)
        {
            case "shift": note.SlideOutType = SlideOutType.Shift; break;
            case "legato": note.SlideOutType = SlideOutType.Legato; break;
            case "downwards": note.SlideOutType = SlideOutType.OutDown; break;
            case "upwards": note.SlideOutType = SlideOutType.OutUp; break;
            case "below": note.SlideInType = SlideInType.IntoFromBelow; break;
            case "above": note.SlideInType = SlideInType.IntoFromAbove; break;
        }

        if (sn.Harmonic != null)
        {
            note.HarmonicType = sn.Harmonic == "natural" ? HarmonicType.Natural : HarmonicType.Artificial;
            note.HarmonicValue = (sn.HarmonicFret ?? fret) + fretShift;
        }

        if (sn.Bend?.Points is { Count: > 0 } bend)
        {
            note.BendType = BendType.Custom;
            foreach (var p in bend) note.AddBendPoint(new BendPoint(p.Position, ToQuarterTones(p.Tone)));
        }
        return note;
    }
}

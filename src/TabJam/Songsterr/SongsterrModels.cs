using System.Text.Json;
using System.Text.Json.Serialization;

namespace TabJam.Songsterr;

// the fields of songsterr's JSON the app uses; the names were surveyed from real files by the web version.
// numbers are read as double: drum notes carry a half-step "string" (3.5) for their staff position.

public sealed record SongMeta(
    int SongId,
    int RevisionId,
    string Title,
    string Artist,
    string? Image,
    bool HasPlayer,
    int PopularTrack,
    List<MetaTrack> Tracks);

public sealed record MetaTrack(
    string Name,
    string Instrument,
    int InstrumentId,
    List<int>? Tuning,
    int Difficulty,
    bool IsVocalTrack,
    bool IsEmpty);

// `DefaultTrack` is the part songsterr's search points at: with a difficulty asked, the guitar part that has it.
public sealed record SearchSong(int SongId, string Title, string Artist, List<SearchTrack>? Tracks, int? DefaultTrack = null)
{
    // the dots songsterr draws beside a song: the difficulty of the part it points at when that is a guitar,
    // else of the most viewed guitar part that has one. 1 to 8; null when no guitar part is rated.
    public int? Difficulty
    {
        get
        {
            if (Tracks is not { } tracks) return null;
            if (DefaultTrack is { } d && d >= 0 && d < tracks.Count && tracks[d].IsGuitar && tracks[d].Difficulty is { } own)
                return own;
            return tracks.Where(t => t.IsGuitar && t.Difficulty != null).MaxBy(t => t.Views)?.Difficulty;
        }
    }
}

public sealed record SearchTrack(string Name, string Instrument, int InstrumentId = 0, int Views = 0, int? Difficulty = null)
{
    // songsterr numbers instruments as General MIDI programs, whose guitars are 24 to 31.
    public bool IsGuitar => InstrumentId is >= 24 and <= 31;
}

// songsterr's difficulty filter: beginner is a part rated 1 or 2, intermediate 3 to 5, advanced 6 and up.
public enum SearchDifficulty { Any, Beginner, Intermediate, Advanced }

public sealed record SearchPage(List<SearchSong> Records);

public sealed record SBendPoint(double Position, double Tone);

public sealed record SBend(double Tone, List<SBendPoint>? Points);

public sealed record SNote(
    double? Fret,
    double? String,
    bool Rest,
    bool Tie,
    bool Dead,
    bool Ghost,
    bool Staccato,
    double? Accentuated,
    bool Hp,
    string? Slide,
    SBend? Bend,
    string? Harmonic,
    double? HarmonicFret,
    string? LeftHandVibrato,
    [property: JsonConverter(typeof(Flag))] bool Tremolo);

public sealed record SText(string? Text);

public sealed record SDirection(string? Direction);

public sealed record SBeat(
    List<SNote>? Notes,
    double Type,
    double? Dots,
    bool Dotted,
    bool Rest,
    double? Tuplet,
    string? Velocity,
    bool LetRing,
    bool PalmMute,
    string? GraceNote,
    string? PickStroke,
    SDirection? BrushStroke,
    SDirection? Arpeggio,
    double? UpStroke,
    [property: JsonConverter(typeof(Flag))] bool Tremolo,
    SBend? TremoloBar,
    string? VibratoWithTremoloBar,
    string? GradualVelocity,
    SText? Text,
    SText? Chord);

public sealed record SVoice(List<SBeat>? Beats, bool Rest);

public sealed record SKeySignature(double AccidentalCount, string? Mode, string? TransposeAs);

public sealed record SMeasure(
    List<SVoice>? Voices,
    List<double>? Signature,
    SText? Marker,
    SKeySignature? KeySignature,
    bool RepeatStart,
    double? Repeat,
    List<double>? AlternateEnding,
    bool DoubleBarline);

public sealed record STempo(double Measure, double Bpm, double Type, bool Linear);

public sealed record SAutomations(List<STempo>? Tempo);

public sealed record SongsterrPart(
    string? Name,
    string Instrument,
    double InstrumentId,
    double Strings,
    List<double>? Tuning,
    double? Capo,
    double? Volume,
    double? Balance,
    List<SMeasure> Measures,
    SAutomations? Automations);

public sealed record LoadedSong(SongMeta Meta, List<SongsterrPart> Parts);

// a mark songsterr writes as true, or on some files as its details ("tremolo": [1, 32]); either way it is there.
public sealed class Flag : JsonConverter<bool>
{
    public override bool Read(ref Utf8JsonReader reader, Type typeToConvert, JsonSerializerOptions options)
    {
        switch (reader.TokenType)
        {
            case JsonTokenType.True: return true;
            case JsonTokenType.False or JsonTokenType.Null: return false;
            case JsonTokenType.Number: return reader.GetDouble() != 0;
            default:
                reader.Skip();
                return true;
        }
    }

    public override void Write(Utf8JsonWriter writer, bool value, JsonSerializerOptions options) =>
        writer.WriteBooleanValue(value);
}

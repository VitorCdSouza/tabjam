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

public sealed record SearchSong(int SongId, string Title, string Artist, List<SearchTrack>? Tracks);

public sealed record SearchTrack(string Name, string Instrument);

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
    bool Tremolo);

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
    bool Tremolo,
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

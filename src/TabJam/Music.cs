namespace TabJam;

public static class Music
{
    private static readonly string[] Names = ["C", "C♯", "D", "D♯", "E", "F", "F♯", "G", "G♯", "A", "A♯", "B"];

    private static int Mod12(int n) => ((n % 12) + 12) % 12;

    // middle C is C4, as a tuner shows it.
    public static string NoteName(int midi) => $"{Names[Mod12(midi)]}{midi / 12 - 1}";

    public static string PitchClass(int midi) => Names[Mod12(midi)];

    public static string FormatTime(double ms)
    {
        var total = Math.Max(0, (int)(ms / 1000));
        return $"{total / 60}:{total % 60:00}";
    }
}

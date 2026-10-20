using System.Text.Json;

namespace TabJam;

/// <summary>
/// The song, track and view ("following" or not) open when TabJam last ran, kept in $XDG_STATE_HOME/tabjam/session.json so the next start
/// opens them again.
/// </summary>
public sealed record Session(int SongId, int Track, bool Following = false)
{
    private static readonly JsonSerializerOptions Json = new(JsonSerializerDefaults.Web);

    // where TabJam keeps what it remembers between runs: this session and the recent songs.
    public static string StatePath(string file)
    {
        var state = Environment.GetEnvironmentVariable("XDG_STATE_HOME") is { Length: > 0 } x
            ? x
            : Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), ".local", "state");
        return Path.Combine(state, "tabjam", file);
    }

    private static string FilePath() => StatePath("session.json");

    // a missing or broken file means nothing to restore, never an error at startup.
    public static Session? Load()
    {
        try
        {
            return JsonSerializer.Deserialize<Session>(File.ReadAllText(FilePath()), Json);
        }
        catch (Exception)
        {
            return null;
        }
    }

    public void Save()
    {
        try
        {
            var path = FilePath();
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            // written beside and moved over, so a crash mid-write leaves the previous session intact.
            File.WriteAllText(path + ".tmp", JsonSerializer.Serialize(this, Json));
            File.Move(path + ".tmp", path, overwrite: true);
        }
        catch (Exception)
        {
            // losing the session is not worth interrupting the user over.
        }
    }
}

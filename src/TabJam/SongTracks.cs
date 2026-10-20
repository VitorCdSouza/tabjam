using System.Text.Json;

namespace TabJam;

/// <summary>
/// The track last picked for each song, kept in $XDG_STATE_HOME/tabjam/song-tracks.json so going back to a song
/// shows that track again instead of songsterr's most popular one.
/// </summary>
public static class SongTracks
{
    private static readonly JsonSerializerOptions Json = new(JsonSerializerDefaults.Web);
    private static readonly Dictionary<int, int> Picked = Load();

    public static int? For(int songId) => Picked.TryGetValue(songId, out var track) ? track : null;

    public static void Remember(int songId, int track)
    {
        if (For(songId) == track) return;
        Picked[songId] = track;
        try
        {
            var path = Session.StatePath("song-tracks.json");
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            // written beside and moved over, so a crash mid-write leaves the previous picks intact.
            File.WriteAllText(path + ".tmp", JsonSerializer.Serialize(Picked, Json));
            File.Move(path + ".tmp", path, overwrite: true);
        }
        catch (Exception)
        {
            // losing a pick is not worth interrupting the user over.
        }
    }

    // a missing or broken file means no picks yet, never an error at startup.
    private static Dictionary<int, int> Load()
    {
        try
        {
            return JsonSerializer.Deserialize<Dictionary<int, int>>(
                File.ReadAllText(Session.StatePath("song-tracks.json")), Json) ?? [];
        }
        catch (Exception)
        {
            return [];
        }
    }
}

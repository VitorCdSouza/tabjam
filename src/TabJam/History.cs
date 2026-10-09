using System.Text.Json;
using TabJam.Songsterr;

namespace TabJam;

/// <summary>
/// The songs opened lately, newest first, kept in $XDG_STATE_HOME/tabjam/history.json; the search lists them
/// while nothing is searched, as Spotify's recent searches.
/// </summary>
public static class History
{
    private const int Max = 30;
    private static readonly JsonSerializerOptions Json = new(JsonSerializerDefaults.Web);

    // a missing or broken file is an empty history, never an error at startup.
    public static List<SearchSong> Load()
    {
        try
        {
            return JsonSerializer.Deserialize<List<SearchSong>>(File.ReadAllText(Session.StatePath("history.json")), Json)
                   ?? [];
        }
        catch (Exception)
        {
            return [];
        }
    }

    // moves the song to the top, keeping the instruments a search gave it when this open has none.
    public static void Add(List<SearchSong> history, SearchSong song)
    {
        var old = history.FindIndex(h => h.SongId == song.SongId);
        if (old >= 0)
        {
            if (song.Tracks == null) song = song with { Tracks = history[old].Tracks };
            history.RemoveAt(old);
        }
        history.Insert(0, song);
        if (history.Count > Max) history.RemoveRange(Max, history.Count - Max);
        Save(history);
    }

    public static void Save(List<SearchSong> history)
    {
        try
        {
            var path = Session.StatePath("history.json");
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            // written beside and moved over, so a crash mid-write leaves the previous history intact.
            File.WriteAllText(path + ".tmp", JsonSerializer.Serialize(history, Json));
            File.Move(path + ".tmp", path, overwrite: true);
        }
        catch (Exception)
        {
            // losing the history is not worth interrupting the user over.
        }
    }
}

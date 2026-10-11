using System.Net;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.RegularExpressions;

namespace TabJam.Songsterr;

// talks to songsterr the way the Go backend of the web version does: rate limited, cached on disk.
public sealed partial class SongsterrClient
{
    private const string Api = "https://www.songsterr.com/api";
    // songsterr's player loads each track as a JSON file from this CloudFront distribution.
    private const string Cdn = "https://dqsljvtekg760.cloudfront.net";
    private const string UserAgent =
        "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130 Safari/537.36";

    private static readonly TimeSpan SearchTtl = TimeSpan.FromHours(6);
    private static readonly TimeSpan MetaTtl = TimeSpan.FromHours(12);
    private static readonly TimeSpan Interval = TimeSpan.FromMilliseconds(250);

    private static readonly JsonSerializerOptions Json = new(JsonSerializerDefaults.Web)
    {
        NumberHandling = System.Text.Json.Serialization.JsonNumberHandling.AllowReadingFromString,
    };

    private readonly HttpClient _http;
    private readonly string _cacheDir;
    private readonly SemaphoreSlim _gate = new(1, 1);
    private DateTime _last = DateTime.MinValue;

    public SongsterrClient(string? cacheDir = null)
    {
        _cacheDir = cacheDir ?? DefaultCacheDir();
        _http = new HttpClient(new HttpClientHandler { AutomaticDecompression = DecompressionMethods.All })
        {
            Timeout = TimeSpan.FromSeconds(20),
        };
        _http.DefaultRequestHeaders.UserAgent.ParseAdd(UserAgent);
        _http.DefaultRequestHeaders.Accept.ParseAdd("application/json");
    }

    internal static string DefaultCacheDir()
    {
        var root = Environment.GetEnvironmentVariable("XDG_CACHE_HOME");
        if (string.IsNullOrEmpty(root))
            root = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), ".cache");
        return Path.Combine(root, "tabjam");
    }

    // asks what songsterr's own search page asks; a difficulty narrows the songs to those with a guitar part at
    // that level, and each song then points at that part.
    public async Task<List<SearchSong>> SearchAsync(string text, SearchDifficulty difficulty = SearchDifficulty.Any,
        CancellationToken ct = default)
    {
        var filter = difficulty == SearchDifficulty.Any ? "" : $"&inst=guitar&difficulty={(int)difficulty - 1}";
        var key = $"search/{Hash($"{text.ToLowerInvariant()}\n{difficulty}")}.json";
        var body = await CachedAsync(key, SearchTtl,
            () => $"{Api}/search?pattern={Uri.EscapeDataString(text)}{filter}&size=50&from=0&more=true", ct);
        return JsonSerializer.Deserialize<SearchPage>(body, Json)?.Records ?? [];
    }

    public async Task<LoadedSong> LoadAsync(int songId, CancellationToken ct = default)
    {
        var metaBody = await CachedAsync($"meta/{songId}.json", MetaTtl, () => $"{Api}/meta/{songId}", ct);
        var meta = JsonSerializer.Deserialize<SongMeta>(metaBody, Json)
                   ?? throw new InvalidDataException("empty meta");
        if (!meta.HasPlayer || string.IsNullOrEmpty(meta.Image) || meta.Tracks.Count == 0)
            throw new InvalidDataException("esta música não tem tablatura tocável no Songsterr");

        var parts = new List<SongsterrPart>();
        for (var i = 0; i < meta.Tracks.Count; i++)
        {
            var key = $"parts/{meta.SongId}/{meta.RevisionId}/{meta.Image}/{i}.json";
            // track files are addressed by revision, so they never change once published.
            var body = await CachedAsync(key, null,
                () => $"{Cdn}/{meta.SongId}/{meta.RevisionId}/{meta.Image}/{i}.json", ct);
            parts.Add(JsonSerializer.Deserialize<SongsterrPart>(body, Json)
                      ?? throw new InvalidDataException($"empty track {i}"));
        }
        return new LoadedSong(meta, parts);
    }

    // a songsterr song URL ends in "-s<songId>", e.g. .../metallica-nothing-else-matters-tab-s439171
    [GeneratedRegex(@"-s(\d+)(?:t\d+)?/?$")]
    private static partial Regex SongUrl();

    public static int? ParseSongId(string text)
    {
        text = text.Trim();
        if (int.TryParse(text, out var id) && id > 0) return id;
        if (Uri.TryCreate(text, UriKind.Absolute, out var uri) && uri.Host.EndsWith("songsterr.com"))
        {
            var m = SongUrl().Match(uri.AbsolutePath);
            if (m.Success) return int.Parse(m.Groups[1].Value);
        }
        return null;
    }

    private async Task<byte[]> CachedAsync(string key, TimeSpan? ttl, Func<string> url, CancellationToken ct)
    {
        var path = Path.Combine(_cacheDir, key);
        var info = new FileInfo(path);
        if (info.Exists && (ttl == null || DateTime.UtcNow - info.LastWriteTimeUtc < ttl))
            return await File.ReadAllBytesAsync(path, ct);

        try
        {
            var body = await GetAsync(url(), ct);
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            var tmp = path + ".tmp";
            await File.WriteAllBytesAsync(tmp, body, ct);
            File.Move(tmp, path, overwrite: true);
            return body;
        }
        catch (HttpRequestException) when (info.Exists)
        {
            // offline: a stale copy beats no tab at all.
            return await File.ReadAllBytesAsync(path, ct);
        }
    }

    private async Task<byte[]> GetAsync(string url, CancellationToken ct)
    {
        await _gate.WaitAsync(ct);
        try
        {
            var wait = _last + Interval - DateTime.UtcNow;
            if (wait > TimeSpan.Zero) await Task.Delay(wait, ct);
            _last = DateTime.UtcNow;

            using var resp = await _http.GetAsync(url, ct);
            // cloudfront answers 403 for missing objects.
            if (resp.StatusCode is HttpStatusCode.NotFound or HttpStatusCode.Forbidden)
                throw new HttpRequestException("não encontrado no Songsterr", null, resp.StatusCode);
            resp.EnsureSuccessStatusCode();
            return await resp.Content.ReadAsByteArrayAsync(ct);
        }
        finally
        {
            _gate.Release();
        }
    }

    private static string Hash(string text) => Convert.ToHexStringLower(SHA256.HashData(Encoding.UTF8.GetBytes(text)));
}

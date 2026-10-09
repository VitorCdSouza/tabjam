using System.Diagnostics;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace TabJam.Pedal;

// the song and track a tone is asked for.
internal sealed record ToneRequest(int SongId, string Title, string Artist, string Track, string Instrument)
{
    public string Key => $"{SongId}-{string.Concat(Track.Select(c => char.IsLetterOrDigit(c) ? c : '_'))}";
}

// a Tank-G setting for one song: bytes 0–17 of a preset (switches and knobs) and a few words on
// the sound it aims for. Bytes 18–20 are not understood and stay as they are on the pedal.
internal sealed record ToneAdvice(string Summary, IReadOnlyDictionary<int, byte> Bytes)
{
    public TankGPreset ApplyTo(TankGPreset preset)
    {
        var result = preset.Clone();
        foreach (var (offset, value) in Bytes) result[offset] = value;
        return result;
    }

    // reads the answer shaped by `ToneAdvisor.Schema`; null when it does not fit the blocks.
    public static ToneAdvice? Parse(JsonElement answer)
    {
        try
        {
            var bytes = new Dictionary<int, byte>();
            foreach (var block in TankGBlock.All)
            {
                var values = answer.GetProperty(block.Name);
                var on = values.GetProperty("on").GetBoolean();
                if (block.SwitchOffset is { } offset) bytes[offset] = (byte)(on ? 1 : 0);
                foreach (var control in block.Controls)
                {
                    var value = values.GetProperty(control.Label);
                    var shown = control.Names is { } names
                        ? control.Min + Array.IndexOf(names, value.GetString())
                        : value.GetInt32();
                    if (shown < control.Min || shown > control.Max) return null;
                    bytes[control.Offset] = control.Stored(shown);
                }
                // GATE and CAB have no switch: they are off at 0, as on the pedal's knobs.
                if (block.SwitchOffset == null && !on) bytes[block.Controls[0].Offset] = 0;
            }
            return new ToneAdvice(answer.GetProperty("summary").GetString() ?? "", bytes);
        }
        catch (Exception ex) when (ex is KeyNotFoundException or InvalidOperationException or FormatException)
        {
            return null;
        }
    }
}

// asks Claude, through the `claude` CLI in print mode, how to set the Tank-G for a song, and keeps
// each answer on disk ($XDG_CACHE_HOME/tabjam/tone) so a song is asked about once per track.
// `TABJAM_CLAUDE` names the CLI when it is not on the PATH or in ~/.local/bin.
internal sealed class ToneAdvisor
{
    // bumped when the blocks or the prompt change, so older answers are asked again.
    private const string Version = "v2";
    private const string Model = "sonnet";
    private static readonly TimeSpan Timeout = TimeSpan.FromSeconds(120);

    private readonly string _cacheDir;

    public ToneAdvisor(string? cacheDir = null) =>
        _cacheDir = cacheDir ?? Path.Combine(Songsterr.SongsterrClient.DefaultCacheDir(), "tone");

    private string CachePath(ToneRequest request) => Path.Combine(_cacheDir, $"{Version}-{request.Key}.json");

    public ToneAdvice? Cached(ToneRequest request)
    {
        try
        {
            using var doc = JsonDocument.Parse(File.ReadAllText(CachePath(request)));
            return ToneAdvice.Parse(doc.RootElement);
        }
        catch (Exception)
        {
            return null;
        }
    }

    public async Task<ToneAdvice> AskAsync(ToneRequest request, CancellationToken cancel)
    {
        var answer = await RunClaudeAsync(Prompt(request), cancel);
        var advice = ToneAdvice.Parse(answer)
                     ?? throw new InvalidDataException("a resposta do Claude não cabe nos controles da Tank-G");
        Directory.CreateDirectory(_cacheDir);
        var path = CachePath(request);
        await File.WriteAllTextAsync(path + ".tmp", answer.GetRawText(), CancellationToken.None);
        File.Move(path + ".tmp", path, overwrite: true);
        return advice;
    }

    // one object per block, with `on` and the controls as the panel shows them.
    public static string Schema()
    {
        var blocks = new JsonObject();
        var properties = new JsonObject { ["summary"] = new JsonObject { ["type"] = "string" } };
        var required = new JsonArray("summary");
        foreach (var block in TankGBlock.All)
        {
            var controls = new JsonObject { ["on"] = new JsonObject { ["type"] = "boolean" } };
            var names = new JsonArray("on");
            foreach (var control in block.Controls)
            {
                controls[control.Label] = control.Names is { } options
                    ? new JsonObject { ["type"] = "string", ["enum"] = new JsonArray(options.Select(o => (JsonNode)o!).ToArray()) }
                    : new JsonObject { ["type"] = "integer", ["minimum"] = control.Min, ["maximum"] = control.Max };
                names.Add(control.Label);
            }
            properties[block.Name] = new JsonObject
            {
                ["type"] = "object", ["properties"] = controls, ["required"] = names, ["additionalProperties"] = false,
            };
            required.Add(block.Name);
        }
        return new JsonObject
        {
            ["type"] = "object", ["properties"] = properties, ["required"] = required, ["additionalProperties"] = false,
        }.ToJsonString();
    }

    private static string Prompt(ToneRequest r) => $"""
        Suggest how to set an M-Vave Tank-G multi-effects pedal so a guitarist practicing along gets close
        to the recorded tone of this part:

        Song: "{r.Title}" by {r.Artist}
        Part: {r.Track} ({r.Instrument})

        The Tank-G chain is GATE, AMP, MOD, DLY, REV, CAB, and the answer fills one object per block:
        - GATE: noise gate; `Limiar` is the threshold, 1–100. `on` false turns it off.
        - AMP: preamp. `Tipo` picks one of the pedal's 9 preamp models (1–9); the manual's list of them
          is not available here, so if you do not know which Tank-G model is which, keep the type you
          would guess and name in the summary the kind of amp you aimed for. Gain, Treble, Middle, Bass
          and Volume go 0–127 (factory presets sit between about 40 and 115). Keep Volume between 70 and
          95 so the level does not jump between songs.
        - MOD: Chorus, Phaser or Tremolo in `FX`, with `Speed` 0–100.
        - DLY: `Mix` 1–100 (wet amount) and `Time` 0–100 (repeat time).
        - REV: `Decay` 1–100 and `Mix` 0–100.

        The effect knobs are far stronger than their numbers suggest. The 36 factory presets set REV
        to Decay 4–10 with Mix 1–9 (Mix 1 in most), DLY to Mix 7 or 20 with Time 30–35, and MOD Speed
        to 0–5; a REV Mix of 20 is already a huge wash. Turn MOD, DLY and REV off unless that effect is
        clearly audible on the recording's guitar: a dry recording gets them off, not set low. When
        one is on, stay within the factory amounts above.
        - CAB: `IR` picks one of 8 cabinet impulse responses (1–8). `on` false bypasses the cabinet;
          keep it on, since the pedal goes to headphones or an interface.

        The guitarist plays one sound for the whole song, so pick the setting that serves the part
        best overall. Write `summary` in Brazilian Portuguese, two or three plain sentences without
        markdown: the tone you aimed for and the guitar's pickup and tone settings that help.
        """;

    private static string FindClaude()
    {
        if (Environment.GetEnvironmentVariable("TABJAM_CLAUDE") is { Length: > 0 } set) return set;
        var dirs = (Environment.GetEnvironmentVariable("PATH") ?? "").Split(Path.PathSeparator)
            .Append(Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), ".local", "bin"));
        return dirs.Select(d => Path.Combine(d, "claude")).FirstOrDefault(File.Exists)
               ?? throw new FileNotFoundException("o comando claude não foi encontrado (TABJAM_CLAUDE indica onde está)");
    }

    // no tools, no settings, no MCP and no saved session: one structured answer and nothing else.
    // It runs in the cache directory so no project CLAUDE.md is read along.
    private async Task<JsonElement> RunClaudeAsync(string prompt, CancellationToken cancel)
    {
        Directory.CreateDirectory(_cacheDir);
        var start = new ProcessStartInfo(FindClaude())
        {
            WorkingDirectory = _cacheDir,
            RedirectStandardInput = true,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
            UseShellExecute = false,
        };
        foreach (var arg in new[]
                 {
                     "-p", "--output-format", "json", "--model", Model, "--tools", "", "--setting-sources", "",
                     "--strict-mcp-config", "--no-session-persistence",
                     "--system-prompt", "You are a guitar tone expert. Answer only with the structured output asked for.",
                     "--json-schema", Schema(), prompt,
                 })
            start.ArgumentList.Add(arg);

        using var process = Process.Start(start) ?? throw new IOException("o claude não abriu");
        process.StandardInput.Close();
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(cancel);
        timeout.CancelAfter(Timeout);
        try
        {
            var output = process.StandardOutput.ReadToEndAsync(timeout.Token);
            var error = process.StandardError.ReadToEndAsync(timeout.Token);
            await process.WaitForExitAsync(timeout.Token);
            using var doc = JsonDocument.Parse(await output);
            var root = doc.RootElement;
            if (root.TryGetProperty("is_error", out var failed) && failed.GetBoolean() ||
                !root.TryGetProperty("structured_output", out var answer) || answer.ValueKind != JsonValueKind.Object)
            {
                var why = root.TryGetProperty("result", out var result) ? result.ToString() : await error;
                throw new IOException("o claude não respondeu: " + why.Trim());
            }
            return answer.Clone();
        }
        catch (JsonException)
        {
            throw new IOException($"o claude saiu com {process.ExitCode} sem resposta em JSON");
        }
        catch (OperationCanceledException) when (!cancel.IsCancellationRequested)
        {
            throw new TimeoutException("o claude não respondeu em 2 minutos");
        }
        finally
        {
            if (!process.HasExited) process.Kill(entireProcessTree: true);
        }
    }
}

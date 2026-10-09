using AlphaTab;
using AlphaTab.Model;
using AlphaTab.Synth;
using Avalonia.Controls;
using Avalonia.Interactivity;
using Avalonia.Media;
using Avalonia.Threading;
using Color = Avalonia.Media.Color;
using TabJam.AlphaTabAvalonia;
using TabJam.Audio;
using TabJam.Pedal;
using TabJam.Songsterr;

namespace TabJam;

public partial class MainWindow : Window
{
    private static IBrush Sage => App.Brush("Sage");
    private static IBrush Rust => App.Brush("Rust");
    private static IBrush Faint => App.Brush("Faint");

    private readonly SongsterrClient _songsterr = new();
    private readonly AlphaTabView _sheet;
    private Score? _score;
    private LoadedSong? _song;
    private SdlInput? _input;
    private int? _songId;
    // a newer pick wins over a song still loading.
    private int _loadVersion;
    private CancellationTokenSource? _searchCancel;
    private IReadOnlyList<(uint Id, string Name)> _devices = [];

    // the notes of the beat under the cursor, as MIDI numbers.
    private int[] _expected = [];

    // written by the analysis thread, drawn by a UI timer so pitch frames never flood the dispatcher.
    private volatile float _level;
    private PitchFrame _lastFrame;

    private PedalPanel? _pedal;
    private readonly List<SearchSong> _history = History.Load();
    // set while the search lists the recent songs instead of results.
    private bool _showingHistory;
    // typing searches once the keys rest this long, so a word typed in a row is one request to songsterr.
    private readonly DispatcherTimer _typing = new() { Interval = TimeSpan.FromMilliseconds(400) };
    private string? _searched;
    // set while the code moves the seek bar, so only the user's moves seek the player.
    private bool _movingSeekBar;
    private bool _seeking;

    public MainWindow()
    {
        InitializeComponent();

        _sheet = new AlphaTabView(CreateSettings());
        SheetHost.Content = _sheet;

        var api = _sheet.Api;
        api.PlayerStateChanged.On(e =>
        {
            PauseIcon.IsVisible = e.State == PlayerState.Playing;
            PlayIcon.IsVisible = !PauseIcon.IsVisible;
        });
        api.PlayerPositionChanged.On(e =>
        {
            TimeNow.Text = Music.FormatTime(e.CurrentTime);
            TimeEnd.Text = Music.FormatTime(e.EndTime);
            // the bar follows the player except while the user holds it.
            if (_seeking) return;
            _movingSeekBar = true;
            SeekBar.Maximum = Math.Max(1, e.EndTime);
            SeekBar.Value = e.CurrentTime;
            _movingSeekBar = false;
        });
        api.PlayedBeatChanged.On(OnBeat);
        api.Error.On(e => Status("erro do alphaTab: " + e.Message, error: true));

        SearchBox.KeyDown += async (_, e) =>
        {
            if (e.Key != Avalonia.Input.Key.Enter) return;
            _typing.Stop();
            await SearchAsync();
        };
        _typing.Tick += async (_, _) =>
        {
            _typing.Stop();
            await SearchAsync();
        };
        // with nothing searched the search lists the recent songs; clearing the box brings them back.
        SearchBox.TextChanged += (_, _) =>
        {
            _typing.Stop();
            if ((SearchBox.Text ?? "").Trim().Length >= 2) _typing.Start();
            if (!string.IsNullOrWhiteSpace(SearchBox.Text) || _showingHistory) return;
            _searchCancel?.Cancel();
            _searched = null;
            ShowHistory();
        };
        ShowHistory();
        SearchHandle.Click += (_, _) => SetSearch(!SearchDrawer.IsVisible);
        InfoHandle.Click += (_, _) =>
        {
            InfoDrawer.IsVisible = !InfoDrawer.IsVisible;
            // the arrow points where the next click moves the drawer.
            InfoArrow.Data = Avalonia.Media.Geometry.Parse(InfoDrawer.IsVisible ? "M 0 0 L 4 4 L 8 0" : "M 0 4 L 4 0 L 8 4");
        };
        TrackBox.SelectionChanged += (_, _) =>
        {
            ShowSelectedTrack();
            // the open song and track are saved as they change, so a crash keeps them as well as a close.
            if (_songId is { } song && TrackBox.SelectedIndex >= 0) new Session(song, TrackBox.SelectedIndex).Save();
        };
        PlayButton.Click += (_, _) => api.PlayPause();
        SeekBar.AddHandler(PointerPressedEvent, (_, _) => _seeking = true, RoutingStrategies.Tunnel, true);
        SeekBar.AddHandler(PointerReleasedEvent, (_, _) => _seeking = false, RoutingStrategies.Tunnel, true);
        SeekBar.ValueChanged += (_, e) =>
        {
            if (!_movingSeekBar) api.TimePosition = e.NewValue;
        };

        ChannelBox.ItemsSource = new[] { "Mistura L+R", "Esquerdo", "Direito" };
        ChannelBox.SelectedIndex = 0;
        ChannelBox.SelectionChanged += (_, _) =>
        {
            if (_input != null) _input.Channel = (InputChannel)ChannelBox.SelectedIndex;
        };
        ListenButton.IsCheckedChanged += (_, _) => ToggleListening();
        PedalButton.Click += (_, _) => ShowPedal(!PedalDrawer.IsVisible);
        LoadDevices();

        var timer = new DispatcherTimer(TimeSpan.FromMilliseconds(33), DispatcherPriority.Background, (_, _) => DrawLevel());
        timer.Start();

        KeyDown += (_, e) =>
        {
            if (e.Source is TextBox || e.KeyModifiers != Avalonia.Input.KeyModifiers.None) return;
            switch (e.Key)
            {
                case Avalonia.Input.Key.Space:
                    api.PlayPause();
                    break;
                case Avalonia.Input.Key.Oem2 or Avalonia.Input.Key.Divide:
                    SetSearch(true);
                    break;
                case Avalonia.Input.Key.P:
                    ShowPedal(!PedalDrawer.IsVisible);
                    break;
                default:
                    return;
            }
            e.Handled = true;
        };

        Opened += async (_, _) =>
        {
            // a song id or songsterr link on the command line opens it; `--play` also starts playback.
            var args = System.Environment.GetCommandLineArgs().Skip(1).ToList();
            // `--snapshot <png>` saves the window as drawn, three times 150 ms apart, 7 s in, then closes it:
            // a look at the UI without a screen capture that could catch other windows.
            if (args.IndexOf("--snapshot") is var at and >= 0 && at + 1 < args.Count)
            {
                Snapshot(args[at + 1]);
                args.RemoveRange(at, 2);
            }
            var id = args.Select(SongsterrClient.ParseSongId).FirstOrDefault(i => i != null);
            if (id == null)
            {
                // anything else is a search, so `TabJam metallica` opens with the results.
                var text = string.Join(" ", args.Where(a => !a.StartsWith("--")));
                SearchBox.Focus();
                if (text.Length == 0)
                {
                    // nothing asked for: reopen the song and track open when TabJam last closed.
                    if (Session.Load() is not { } last) return;
                    SetSearch(false);
                    await OpenAsync(last.SongId);
                    if (_score != null && last.Track < _score.Tracks.Count) TrackBox.SelectedIndex = last.Track;
                }
                else
                {
                    SearchBox.Text = text;
                    await SearchAsync();
                    return;
                }
            }
            else await OpenAsync(id.Value);
            if (!args.Contains("--play") || _score == null) return;
            if (api.IsReadyForPlayback) api.Play();
            else
            {
                Action? once = null;
                once = () =>
                {
                    api.PlayerReady.Off(once!);
                    api.Play();
                };
                api.PlayerReady.On(once);
            }
        };
        Closed += (_, _) =>
        {
            _input?.Dispose();
            _pedal?.Dispose();
        };
    }

    private void Snapshot(string path)
    {
        var shots = 0;
        var timer = new DispatcherTimer { Interval = TimeSpan.FromSeconds(7) };
        timer.Tick += (_, _) =>
        {
            timer.Interval = TimeSpan.FromMilliseconds(150);
            var size = new Avalonia.PixelSize((int)Bounds.Width, (int)Bounds.Height);
            using var bitmap = new Avalonia.Media.Imaging.RenderTargetBitmap(size);
            bitmap.Render(this);
            bitmap.Save(Path.ChangeExtension(path, null) + $"-{++shots}.png", new Avalonia.Media.Imaging.PngBitmapEncoderOptions());
            if (shots < 3) return;
            timer.Stop();
            Close();
        };
        timer.Start();
    }

    private static Settings CreateSettings()
    {
        var s = new Settings();
        s.Display.Scale = 1.05;
#pragma warning disable CS0618 // the web version picks the view through it too
        s.Display.StaveProfile = StaveProfile.Tab;
#pragma warning restore CS0618
        s.Display.LayoutMode = LayoutMode.Page;

        // fretdeck's palette: ink for the glyphs, faint lines, brass bar numbers.
        var r = s.Display.Resources;
        r.MainGlyphColor = AlphaTab.Model.Color.FromJson("#ede6d8")!;
        r.SecondaryGlyphColor = AlphaTab.Model.Color.FromJson("rgba(237, 230, 216, 0.55)")!;
        r.ScoreInfoColor = AlphaTab.Model.Color.FromJson("#ede6d8")!;
        r.StaffLineColor = AlphaTab.Model.Color.FromJson("#5c5348")!;
        r.BarSeparatorColor = AlphaTab.Model.Color.FromJson("#7d6c59")!;
        r.BarNumberColor = AlphaTab.Model.Color.FromJson("#d9a441")!;

        // title and artist already sit in the window title.
        foreach (var e in new[]
                 {
                     NotationElement.ScoreTitle, NotationElement.ScoreSubTitle, NotationElement.ScoreArtist,
                     NotationElement.ScoreWordsAndMusic,
                 })
            s.Notation.Elements.Set(e, false);
        ScoreBuilder.ShowSections(s);

        s.Player.PlayerMode = PlayerMode.EnabledSynthesizer;
        s.Player.EnableCursor = true;
        s.Player.EnableAnimatedBeatCursor = true;
        s.Player.EnableUserInteraction = true;
        return s;
    }

    // only loading and errors are worth a line; an empty text clears it.
    private void Status(string text, bool error = false)
    {
        StatusText.Text = text;
        StatusText.Foreground = error ? Rust : Faint;
    }

    private void SetSearch(bool open)
    {
        SearchDrawer.IsVisible = open;
        // the arrow points where the next click moves the drawer.
        SearchArrow.Data = Avalonia.Media.Geometry.Parse(open ? "M 4 0 L 0 4 L 4 8" : "M 0 0 L 4 4 L 0 8");
        if (open) SearchBox.Focus();
    }

    // runs on Enter and when typing pauses; the same text twice in a row is not asked again.
    private async Task SearchAsync()
    {
        var q = (SearchBox.Text ?? "").Trim();
        if (q.Length == 0 || q == _searched) return;
        _searched = q;

        if (q.Contains("songsterr.com/", StringComparison.OrdinalIgnoreCase))
        {
            if (SongsterrClient.ParseSongId(q) is { } linked) await OpenAsync(linked);
            else ShowSearchStatus("não achei o id da música (-s<número>) nesse link", error: true);
            return;
        }

        _searchCancel?.Cancel();
        var cancel = _searchCancel = new CancellationTokenSource();
        ShowSearchStatus("buscando…");
        try
        {
            var results = await Task.Run(() => _songsterr.SearchAsync(q, cancel.Token), cancel.Token);
            if (cancel.IsCancellationRequested) return;
            ShowResults(results);
            ResultsCount.Text = results.Count == 1 ? "1 música" : $"{results.Count} músicas";
            if (results.Count == 0) ShowSearchStatus($"nada encontrado para “{q}”");
            else SearchStatus.IsVisible = false;
        }
        catch (OperationCanceledException)
        {
        }
        catch (Exception ex)
        {
            // a failed search can be asked again with Enter.
            _searched = null;
            ShowSearchStatus(ex.Message, error: true);
        }
    }

    private void ShowSearchStatus(string text, bool error = false)
    {
        SearchStatus.Text = text;
        SearchStatus.Foreground = error ? Rust : Faint;
        SearchStatus.IsVisible = true;
        // a search under way keeps the previous results until its own arrive, so typing does not blink the list.
        if (error)
        {
            ResultsPanel.Children.Clear();
            ResultsCount.Text = "";
        }
    }

    private void ShowResults(List<SearchSong> results)
    {
        _showingHistory = false;
        ResultsPanel.Children.Clear();
        foreach (var r in results) ResultsPanel.Children.Add(ResultButton(r));
    }

    // the recent songs under a "Recent searches" label; each row shows an x under the pointer that forgets it.
    private void ShowHistory()
    {
        _showingHistory = true;
        ResultsPanel.Children.Clear();
        SearchStatus.IsVisible = false;
        ResultsCount.Text = "";
        if (_history.Count == 0) return;
        ResultsPanel.Children.Add(new TextBlock
        {
            Text = "Recent searches", FontWeight = Avalonia.Media.FontWeight.Bold, Margin = new Avalonia.Thickness(10, 4, 0, 8),
        });
        foreach (var r in _history.ToList())
        {
            var row = new Grid { Classes = { "recent" } };
            var button = ResultButton(r);
            button.Padding = new Avalonia.Thickness(10, 3, 34, 3);
            var forget = new Button
            {
                Classes = { "forget" },
                HorizontalAlignment = Avalonia.Layout.HorizontalAlignment.Right,
                VerticalAlignment = Avalonia.Layout.VerticalAlignment.Center,
                Margin = new Avalonia.Thickness(0, 0, 6, 0),
                Content = new Avalonia.Controls.Shapes.Path { Data = Geometry.Parse("M 0 0 L 8 8 M 8 0 L 0 8") },
            };
            ToolTip.SetTip(forget, "tirar do histórico");
            forget.Click += (_, _) =>
            {
                _history.Remove(r);
                History.Save(_history);
                ShowHistory();
            };
            row.Children.Add(button);
            row.Children.Add(forget);
            ResultsPanel.Children.Add(row);
        }
    }

    private Button ResultButton(SearchSong r)
    {
        var title = new TextBlock { Classes = { "title" }, Text = r.Title, TextTrimming = TextTrimming.CharacterEllipsis };
        var artist = new TextBlock
        {
            Classes = { "faint" }, Text = r.Artist, TextTrimming = TextTrimming.CharacterEllipsis,
        };
        // songs opened by id or link come into the history without their instruments.
        var instruments = r.Tracks is { } tracks ? InstrumentSummary(tracks) : default;
        var summary = new TextBlock
        {
            Classes = { "faint" }, Text = instruments.Short, Margin = new Avalonia.Thickness(8, 0, 0, 0),
        };
        var second = new Grid { ColumnDefinitions = new ColumnDefinitions("*,Auto") };
        second.Children.Add(artist);
        Grid.SetColumn(summary, 1);
        second.Children.Add(summary);

        var button = new Button
        {
            Classes = { "result" },
            Tag = r.SongId,
            Content = new StackPanel { Children = { title, second } },
        };
        if (r.Tracks != null) ToolTip.SetTip(button, $"{r.Artist} · {instruments.Long}");
        if (r.SongId == _songId) button.Classes.Add("selected");
        button.Click += async (_, _) => await OpenAsync(r.SongId, r);
        return button;
    }

    // "6g 1b bat", short as fretdeck's source tags so the artist keeps the room; the row's tooltip
    // spells it out.
    private static (string Short, string Long) InstrumentSummary(List<SearchTrack> tracks)
    {
        int guitars = 0, basses = 0, drums = 0;
        foreach (var t in tracks)
        {
            if (t.Instrument.Contains("drum", StringComparison.OrdinalIgnoreCase) ||
                t.Instrument.Contains("percussion", StringComparison.OrdinalIgnoreCase)) drums++;
            else if (t.Instrument.Contains("bass", StringComparison.OrdinalIgnoreCase)) basses++;
            else if (t.Instrument.Contains("guitar", StringComparison.OrdinalIgnoreCase)) guitars++;
        }
        List<string> brief = [], full = [];
        if (guitars > 0)
        {
            brief.Add($"{guitars}g");
            full.Add(guitars == 1 ? "1 guitarra" : $"{guitars} guitarras");
        }
        if (basses > 0)
        {
            brief.Add($"{basses}b");
            full.Add(basses == 1 ? "1 baixo" : $"{basses} baixos");
        }
        if (drums > 0)
        {
            brief.Add("bat");
            full.Add("bateria");
        }
        return (string.Join(" ", brief), string.Join(" · ", full));
    }

    private void MarkSelected()
    {
        // history rows wrap their button with the x beside it.
        foreach (var b in ResultsPanel.Children.Select(c => c as Button ?? (c as Grid)?.Children.OfType<Button>().FirstOrDefault()))
            b?.Classes.Set("selected", b.Tag is int id && id == _songId);
    }

    // `from` is the search row the song was picked from, whose instruments the history keeps.
    private async Task OpenAsync(int id, SearchSong? from = null)
    {
        var version = ++_loadVersion;
        _songId = id;
        MarkSelected();
        Status("carregando…");
        try
        {
            var song = await Task.Run(() => _songsterr.LoadAsync(id));
            if (version != _loadVersion) return;
            _sheet.Api.Stop();
            var score = ScoreBuilder.Build(song, _sheet.Api.Settings);
            _song = song;
            _score = score;
            Title = $"{score.Title} — {score.Artist} · TabJam";
            NowTitle.Text = score.Title;
            NowArtist.Text = score.Artist;
            History.Add(_history, from ?? new SearchSong(id, score.Title, score.Artist, null));
            if (_showingHistory) ShowHistory();

            TrackBox.ItemsSource = score.Tracks.Select(t => t.Name).ToList();
            var popular = Math.Clamp(song.Meta.PopularTrack, 0, score.Tracks.Count - 1);
            TrackBox.SelectedIndex = popular;
            ShowSelectedTrack();

            // vocal tracks come as sax or clarinet melodies; they start muted, as in the web version.
            var vocals = score.Tracks.Where((_, i) => i < song.Meta.Tracks.Count && song.Meta.Tracks[i].IsVocalTrack)
                .ToList();
            if (vocals.Count > 0) _sheet.Api.ChangeTrackMute(vocals, true);

            PlayButton.IsEnabled = SeekBar.IsEnabled = true;
            EmptyText.IsVisible = false;
            Status("");
        }
        catch (Exception ex)
        {
            if (version == _loadVersion) Status("não abriu: " + ex.Message, error: true);
        }
    }

    private void ShowSelectedTrack()
    {
        if (_score == null || TrackBox.SelectedIndex < 0) return;
        var index = TrackBox.SelectedIndex;
        var isDrums = _song != null && _song.Parts[index].InstrumentId == ScoreBuilder.DrumsInstrumentId;
#pragma warning disable CS0618
        // tab draws nothing for percussion, so drums always use the default profile.
        _sheet.Api.Settings.Display.StaveProfile = isDrums ? StaveProfile.Default : StaveProfile.Tab;
#pragma warning restore CS0618
        _sheet.Api.UpdateSettings();
        _sheet.Show(_score, [index]);
    }

    private void OnBeat(Beat beat)
    {
        _expected = beat.Notes.Where(n => !n.IsDead && !n.IsTieDestination && n.IsStringed)
            .Select(n => (int)n.RealValue).Distinct().OrderBy(m => m).ToArray();
        ExpectedText.Text = _expected.Length == 0 ? "—" : string.Join(" ", _expected.Select(Music.NoteName));
    }

    private void ShowPedal(bool show)
    {
        if (show && _pedal == null)
        {
            // the panel starts closed; `--pedal-sim` puts it on a simulated Tank-G when opened.
            if (System.Environment.GetCommandLineArgs().Contains("--pedal-sim"))
            {
                var sim = new SimulatedTankG();
                _pedal = new PedalPanel(() => sim, Path.Combine(Path.GetTempPath(), "tabjam-pedal-sim"));
            }
            else _pedal = new PedalPanel();
            PedalHost.Content = _pedal;
        }
        PedalDrawer.IsVisible = show;
        PedalButton.Classes.Set("on", show);
        _pedal?.SetActive(show);
    }

    private void LoadDevices()
    {
        try
        {
            _devices = Sdl.RecordingDevices();
        }
        catch (Exception ex)
        {
            Status("sem áudio: " + ex.Message, error: true);
            return;
        }
        InputBox.ItemsSource = _devices.Select(d => d.Name).ToList();
        // the pedalboard shows up as a generic USB composite device; prefer it over webcams and headsets.
        var preferred = _devices.ToList().FindIndex(d => d.Name.Contains("USB Composite", StringComparison.OrdinalIgnoreCase));
        InputBox.SelectedIndex = preferred >= 0 ? preferred : _devices.Count > 0 ? 0 : -1;
        InputBox.SelectionChanged += (_, _) =>
        {
            if (ListenButton.IsChecked == true)
            {
                StopListening();
                StartListening();
            }
        };
    }

    private void ToggleListening()
    {
        if (ListenButton.IsChecked == true) StartListening();
        else StopListening();
    }

    private void StartListening()
    {
        if (InputBox.SelectedIndex < 0) return;
        var device = _devices[InputBox.SelectedIndex];
        try
        {
            _input = new SdlInput(device.Id, (InputChannel)ChannelBox.SelectedIndex);
        }
        catch (Exception ex)
        {
            Status("não abriu a entrada: " + ex.Message, error: true);
            ListenButton.IsChecked = false;
            return;
        }
        _input.Frame += f =>
        {
            _level = (float)f.Rms;
            _lastFrame = f;
        };
        _input.Note += n => Dispatcher.UIThread.Post(() => OnNote(n));
    }

    private void StopListening()
    {
        _input?.Dispose();
        _input = null;
        _level = 0;
    }

    private void DrawLevel()
    {
        // rms of a guitar DI sits around 0.01–0.3; a square root spreads that over the bar.
        LevelBar.Value = Math.Min(1, Math.Sqrt(_level * 3));
        var f = _lastFrame;
        if (_input != null && f.HasPitch && f.Confidence > 0.7 && f.Rms > Yin.SilenceRms)
        {
            var midi = (int)Math.Round(f.Midi);
            var cents = (f.Midi - midi) * 100;
            HeardText.Text = $"{Music.NoteName(midi)} {cents:+0;-0}¢";
        }
    }

    private void OnNote(DetectedNote note)
    {
        if (_expected.Length == 0)
        {
            ResultText.Text = "";
            return;
        }
        // the low strings sometimes read an octave up, so the pitch class has to match within an octave.
        var hit = _expected.Any(e => (note.Midi - e) % 12 == 0 && Math.Abs(note.Midi - e) <= 12);
        ResultText.Text = hit ? "✓" : "✗";
        ResultText.Foreground = hit ? Sage : Rust;
    }
}

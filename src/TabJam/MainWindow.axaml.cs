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
    private static IBrush Subtle => App.Brush("Subtle");
    private static IBrush Ink => App.Brush("Ink");
    private static IBrush Brass => App.Brush("Brass");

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
    // the text and difficulty of the last search asked, so the same search twice in a row is asked once.
    private string? _searched;
    private SearchDifficulty _difficulty;
    // set while the code moves the seek bar, so only the user's moves seek the player.
    private bool _movingSeekBar;
    private bool _seeking;
    // set while the code picks the track of a song it opens, which renders once on its own.
    private bool _pickingTrack;
    // set from a song's first render until alphaTab finishes it; the loading cover stays up meanwhile.
    private bool _awaitingRender;
    // the beat the player stopped on to wait for its note, while it waits.
    private Beat? _waitingBeat;
    // the beat a played note (or the play button) let through, which plays on without stopping again.
    private Beat? _released;
    // set when the wait turned listening on, so turning the wait off turns it back off.
    private bool _waitListens;
    // the track the wait silenced, since the player plays it.
    private Track? _mutedForWait;
    // the note starts (picks, hammer-ons) heard lately with their pitch, newest last; a wait looks back at them, so
    // a note played a moment before the cursor gets to its beat still counts.
    private readonly List<(int Pick, int Midi, long At)> _strikes = [];
    private const int EarlyPickMs = 250;
    // the last start that let a beat through; one start lets one beat through.
    private int _usedPick;

    public MainWindow()
    {
        InitializeComponent();

        _sheet = new AlphaTabView(CreateSettings()) { ChordHint = ChordHint };
        SheetHost.Content = _sheet;

        var api = _sheet.Api;
        api.PlayerStateChanged.On(e =>
        {
            PauseIcon.IsVisible = e.State == PlayerState.Playing;
            PlayIcon.IsVisible = !PauseIcon.IsVisible;
            // playing again, by a note or by the user, lets the waited beat through.
            if (e.State != PlayerState.Playing || _waitingBeat == null) return;
            _released = _waitingBeat;
            _waitingBeat = null;
            Status("");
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
        api.Error.On(e => Dispatcher.UIThread.Post(() =>
        {
            ShowLoading(false);
            Status("erro do alphaTab: " + e.Message, error: true);
        }));
        // the sheet shows once alphaTab has drawn all of it.
        _sheet.Drawn += () =>
        {
            if (!_awaitingRender) return;
            _awaitingRender = false;
            ShowLoading(false);
        };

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
        DifficultyBox.ItemsSource = new[] { "qualquer dificuldade", "iniciante", "intermediário", "avançado" };
        DifficultyBox.SelectedIndex = 0;
        // a new level searches the text in the box again; with nothing typed the recent songs stay.
        DifficultyBox.SelectionChanged += async (_, _) =>
        {
            _difficulty = (SearchDifficulty)Math.Max(0, DifficultyBox.SelectedIndex);
            _typing.Stop();
            await SearchAsync();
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
            if (!_pickingTrack) ShowSelectedTrack();
            MuteForWait();
            // the open song and track are saved as they change, so a crash keeps them as well as a close.
            if (_songId is { } song && TrackBox.SelectedIndex >= 0) new Session(song, TrackBox.SelectedIndex).Save();
            Pedal().SetSong(ToneRequest());
        };
        PlayButton.Click += (_, _) => api.PlayPause();
        SeekBar.AddHandler(PointerPressedEvent, (_, _) => _seeking = true, RoutingStrategies.Tunnel, true);
        SeekBar.AddHandler(PointerReleasedEvent, (_, _) => _seeking = false, RoutingStrategies.Tunnel, true);
        SeekBar.ValueChanged += (_, e) =>
        {
            if (_movingSeekBar) return;
            _released = null;
            api.TimePosition = e.NewValue;
        };
        WaitBox.IsCheckedChanged += (_, _) => ToggleWait();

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

        // a song id or songsterr link on the command line opens it; `--play` also starts playback.
        var args = System.Environment.GetCommandLineArgs().Skip(1).ToList();
        // `--snapshot <png>` saves the window as drawn, three times 150 ms apart, 7 s in, then closes it:
        // a look at the UI without a screen capture that could catch other windows.
        string? snapshot = null;
        if (args.IndexOf("--snapshot") is var at and >= 0 && at + 1 < args.Count)
        {
            snapshot = args[at + 1];
            args.RemoveRange(at, 2);
        }
        var id = args.Select(SongsterrClient.ParseSongId).FirstOrDefault(i => i != null);
        // anything else is a search, so `TabJam metallica` opens with the results.
        var text = string.Join(" ", args.Where(a => !a.StartsWith("--")));
        // nothing asked for: reopen the song and track open when TabJam last closed.
        var last = id == null && text.Length == 0 ? Session.Load() : null;
        // decided before the first frame, so a song about to open never flashes the empty sheet or the search.
        if (last != null) SetSearch(false);
        if (id != null || last != null) ShowLoading(true);

        Opened += async (_, _) =>
        {
            if (snapshot != null) Snapshot(snapshot);
            // `--pedal` opens the pedal drawer at startup.
            if (args.Contains("--pedal")) ShowPedal(true);
            if (id == null) SearchBox.Focus();
            if (id != null) await OpenAsync(id.Value);
            else if (last != null) await OpenAsync(last.SongId, track: last.Track);
            else
            {
                if (text.Length == 0) return;
                SearchBox.Text = text;
                await SearchAsync();
                return;
            }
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
        NoTabClefCanvas.Register();
        s.Core.Engine = NoTabClefCanvas.Engine;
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
        var difficulty = _difficulty;
        if (q.Length == 0 || $"{q}\n{difficulty}" == _searched) return;
        _searched = $"{q}\n{difficulty}";

        if (q.Contains("songsterr.com/", StringComparison.OrdinalIgnoreCase))
        {
            if (SongsterrClient.ParseSongId(q) is { } linked)
            {
                SetSearch(false);
                await OpenAsync(linked);
            }
            else ShowSearchStatus("não achei o id da música (-s<número>) nesse link", error: true);
            return;
        }

        _searchCancel?.Cancel();
        var cancel = _searchCancel = new CancellationTokenSource();
        ShowSearchStatus("buscando…");
        try
        {
            var results = await Task.Run(() => _songsterr.SearchAsync(q, difficulty, cancel.Token), cancel.Token);
            if (cancel.IsCancellationRequested) return;
            ShowResults(results, difficulty != SearchDifficulty.Any);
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

    // `filtered` results open on the part that met the difficulty, as songsterr's do.
    private void ShowResults(List<SearchSong> results, bool filtered)
    {
        _showingHistory = false;
        ResultsPanel.Children.Clear();
        foreach (var r in results) ResultsPanel.Children.Add(ResultButton(r, filtered ? r.DefaultTrack : null));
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

    // `track` is the part the song opens on instead of songsterr's most popular one.
    private Button ResultButton(SearchSong r, int? track = null)
    {
        var title = new TextBlock { Classes = { "title" }, Text = r.Title, TextTrimming = TextTrimming.CharacterEllipsis };
        var first = new Grid { ColumnDefinitions = new ColumnDefinitions("*,Auto") };
        first.Children.Add(title);
        if (r.Difficulty is { } level)
        {
            var dots = DifficultyDots(level);
            Grid.SetColumn(dots, 1);
            first.Children.Add(dots);
        }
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
            Content = new StackPanel { Children = { first, second } },
        };
        if (r.Tracks != null) ToolTip.SetTip(button, $"{r.Artist} · {instruments.Long}");
        if (r.SongId == _songId) button.Classes.Add("selected");
        // picking a song closes the search, so the sheet it opens is in full view.
        button.Click += async (_, _) =>
        {
            SetSearch(false);
            await OpenAsync(r.SongId, r, track);
        };
        return button;
    }

    // eight dots with the first `level` filled, as songsterr marks a song's difficulty.
    private static Control DifficultyDots(int level)
    {
        var dots = new StackPanel
        {
            Orientation = Avalonia.Layout.Orientation.Horizontal, Spacing = 2,
            VerticalAlignment = Avalonia.Layout.VerticalAlignment.Center, Margin = new Avalonia.Thickness(8, 0, 0, 0),
        };
        for (var i = 1; i <= 8; i++)
            dots.Children.Add(new Avalonia.Controls.Shapes.Ellipse
            {
                Width = 4, Height = 4, Fill = i <= level ? Brass : Faint,
            });
        ToolTip.SetTip(dots, $"parte de guitarra com dificuldade {level} de 8");
        return dots;
    }

    // the chord under the pointer: its name, how to hold it in the track's tuning and which finger is which.
    private static Control ChordHint(AlphaTab.Model.Beat beat)
    {
        var name = beat.Chord!.Name;
        var tuning = beat.Voice.Bar.Staff.StringTuning.Tunings.Select(t => (int)t).ToList();
        var panel = new StackPanel { Spacing = 6 };
        panel.Children.Add(new TextBlock { Text = name, FontWeight = Avalonia.Media.FontWeight.Bold, Foreground = Ink });
        if (Chords.Shape(name, tuning) is { } shape)
        {
            panel.Children.Add(new ChordDiagram(shape) { HorizontalAlignment = Avalonia.Layout.HorizontalAlignment.Left });
            panel.Children.Add(new TextBlock
            {
                Text = "1 indicador · 2 médio\n3 anelar · 4 mínimo", Foreground = Subtle, FontSize = 11,
            });
        }
        else
        {
            panel.Children.Add(new TextBlock { Text = "não sei montar esse acorde", Foreground = Subtle, FontSize = 11 });
        }
        return panel;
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

    // `from` is the search row the song was picked from, whose instruments the history keeps; `track` is the one
    // to show instead of songsterr's most popular.
    private async Task OpenAsync(int id, SearchSong? from = null, int? track = null)
    {
        var version = ++_loadVersion;
        _songId = id;
        MarkSelected();
        _awaitingRender = false;
        ShowLoading(true, from?.Title);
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

            // the track is picked without the selection rendering it, so the song renders once.
            _pickingTrack = true;
            TrackBox.ItemsSource = score.Tracks.Select(t => t.Name).ToList();
            TrackBox.SelectedIndex = track is { } t && t >= 0 && t < score.Tracks.Count
                ? t
                : Math.Clamp(song.Meta.PopularTrack, 0, score.Tracks.Count - 1);
            _pickingTrack = false;
            _awaitingRender = true;
            ShowSelectedTrack();

            // vocal tracks come as sax or clarinet melodies; they start muted, as in the web version.
            var vocals = score.Tracks.Where((_, i) => i < song.Meta.Tracks.Count && song.Meta.Tracks[i].IsVocalTrack)
                .ToList();
            if (vocals.Count > 0) _sheet.Api.ChangeTrackMute(vocals, true);
            _mutedForWait = null;
            MuteForWait();

            PlayButton.IsEnabled = SeekBar.IsEnabled = true;
            EmptyText.IsVisible = false;
            Status("");
        }
        catch (Exception ex)
        {
            if (version != _loadVersion) return;
            ShowLoading(false);
            Status("não abriu: " + ex.Message, error: true);
        }
    }

    // `title` names the song while it downloads, when the search row it came from already knows it.
    private void ShowLoading(bool show, string? title = null)
    {
        LoadingText.Text = title is { Length: > 0 } ? $"carregando {title}…" : "carregando…";
        LoadingPanel.IsVisible = show;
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

        if (beat != _released) _released = null;
        var api = _sheet.Api;
        if (WaitBox.IsChecked != true || _expected.Length == 0 || _waitingBeat != null || beat == _released ||
            api.PlayerState != PlayerState.Playing) return;
        var now = System.Environment.TickCount64;
        if (_strikes.FindLast(s => s.Pick > _usedPick && now - s.At <= EarlyPickMs && Hits(s.Midi)) is { Pick: > 0 } early)
        {
            _usedPick = early.Pick;
            _released = beat;
            return;
        }
        _waitingBeat = beat;
        api.Pause();
        // the cursor reaches the beat with its note already started; going back to the beat's start in this pass
        // of the song lets the note sound once it is played.
        var tracks = new AlphaTab.Core.EcmaScript.Set<double>();
        tracks.Add(TrackBox.SelectedIndex);
        if (api.TickCache?.FindBeat(tracks, api.TickPosition, null) is { } found && found.Beat == beat)
            api.TickPosition = found.BeatLookup.Start;
        Status("esperando " + ExpectedText.Text);
    }

    // turning the wait on or off pauses the song; on, it listens to the chosen input and every played beat with
    // notes waits for one of them to be heard before it goes on.
    private void ToggleWait()
    {
        WaitBox.Content = (WaitBox.IsChecked == true ? "● " : "○ ") + "Esperar nota ser tocada em";
        _sheet.Api.Pause();
        _waitingBeat = _released = null;
        Status("");
        MuteForWait();
        if (WaitBox.IsChecked == true)
        {
            if (ListenButton.IsChecked == true) return;
            _waitListens = true;
            ListenButton.IsChecked = true;
            // the input did not open: the wait has nothing to listen to.
            if (_input == null) WaitBox.IsChecked = false;
        }
        else if (_waitListens)
        {
            _waitListens = false;
            ListenButton.IsChecked = false;
        }
    }

    // the wait leaves the shown track to the player: it is muted while the wait is on, and given back after,
    // unless it is a vocal track, which starts muted anyway.
    private void MuteForWait()
    {
        var api = _sheet.Api;
        if (_mutedForWait != null && !IsVocal(_mutedForWait)) api.ChangeTrackMute([_mutedForWait], false);
        _mutedForWait = null;
        if (WaitBox.IsChecked != true || _score == null || TrackBox.SelectedIndex < 0) return;
        _mutedForWait = _score.Tracks[TrackBox.SelectedIndex];
        api.ChangeTrackMute([_mutedForWait], true);
    }

    private bool IsVocal(Track track) =>
        _song != null && (int)track.Index is var i && i < _song.Meta.Tracks.Count && _song.Meta.Tracks[i].IsVocalTrack;

    // the panel is made with the first song, closed, so the suggested tone is ready when it opens;
    // it reaches for the pedal only once opened.
    private PedalPanel Pedal()
    {
        if (_pedal != null) return _pedal;
        // `--pedal-sim` puts it on a simulated Tank-G.
        if (System.Environment.GetCommandLineArgs().Contains("--pedal-sim"))
        {
            var sim = new SimulatedTankG();
            _pedal = new PedalPanel(() => sim, Path.Combine(Path.GetTempPath(), "tabjam-pedal-sim"));
        }
        else _pedal = new PedalPanel();
        PedalHost.Content = _pedal;
        return _pedal;
    }

    // the selected track as a tone request; drums and vocals get none.
    private ToneRequest? ToneRequest()
    {
        var index = TrackBox.SelectedIndex;
        if (_song == null || index < 0 || index >= _song.Meta.Tracks.Count) return null;
        var track = _song.Meta.Tracks[index];
        if (track.IsVocalTrack || _song.Parts[index].InstrumentId == ScoreBuilder.DrumsInstrumentId) return null;
        return new ToneRequest(_song.Meta.SongId, _song.Meta.Title, _song.Meta.Artist, track.Name, track.Instrument);
    }

    private void ShowPedal(bool show)
    {
        if (show) Pedal();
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
        InputBox.ItemsSource = WaitInputBox.ItemsSource = _devices.Select(d => d.Name).ToList();
        // the pedalboard shows up as a generic USB composite device; prefer it over webcams and headsets.
        var preferred = _devices.ToList().FindIndex(d => d.Name.Contains("USB Composite", StringComparison.OrdinalIgnoreCase));
        InputBox.SelectedIndex = WaitInputBox.SelectedIndex = preferred >= 0 ? preferred : _devices.Count > 0 ? 0 : -1;
        // the wait's input is the drawer's input under another face; picking either picks both.
        WaitInputBox.SelectionChanged += (_, _) => InputBox.SelectedIndex = WaitInputBox.SelectedIndex;
        InputBox.SelectionChanged += (_, _) =>
        {
            WaitInputBox.SelectedIndex = InputBox.SelectedIndex;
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
        _input.Struck += (pick, midi) => Dispatcher.UIThread.Post(() => OnStruck(pick, midi));
        // a new input counts its starts from zero.
        _usedPick = 0;
        _strikes.Clear();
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
        var hit = Hits(note.Midi);
        ResultText.Text = hit ? "✓" : "✗";
        ResultText.Foreground = hit ? Sage : Rust;
    }

    // the low strings sometimes read an octave up, so the pitch class has to match within an octave.
    private bool Hits(int midi) => _expected.Any(e => (midi - e) % 12 == 0 && Math.Abs(midi - e) <= 12);

    // a start's first sure pitch lets the waited beat through, without waiting for the note to hold.
    private void OnStruck(int pick, int midi)
    {
        var now = System.Environment.TickCount64;
        _strikes.Add((pick, midi, now));
        _strikes.RemoveAll(s => now - s.At > EarlyPickMs);
        if (_waitingBeat == null || pick <= _usedPick || !Hits(midi)) return;
        _usedPick = pick;
        _sheet.Api.Play();
    }
}

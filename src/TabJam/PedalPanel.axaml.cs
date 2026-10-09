using Avalonia.Controls;
using Avalonia.Controls.Primitives;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Platform.Storage;
using Avalonia.Threading;
using TabJam.Pedal;

namespace TabJam;

// the Tank-G panel: the sounding preset with its six blocks, edited live, and the preset
// operations of the vendor editor (save, save to, swap, bypass, backup and restore).
//
// The pedal sends nothing on its own, so while the panel is open it polls once a second: the
// active preset register for footswitch changes and bypass, and the live block for knobs turned
// in LIVE mode.
public partial class PedalPanel : UserControl, IDisposable
{
    private static IBrush Rust => App.Brush("Rust");
    private static IBrush Faint => App.Brush("Faint");

    // the threshold and IR a block gets when switched on without a remembered value.
    private static readonly Dictionary<int, byte> OnDefaults = new() { [4] = 30, [17] = 1 };

    private readonly Func<IPedalPort?> _openPort;
    private readonly string _backupDir;
    private readonly DispatcherTimer _poll;

    private TankG? _pedal;
    private byte[]? _table;
    private TankGPreset? _live;
    private byte[]? _register;
    private int _bank = 1;
    private bool _bypassed;
    private bool _busy;
    private bool _connecting;
    private bool _sending;
    private bool _knobsPending;
    private bool _backedUp;
    private bool _updating;
    private DateTime _lastEdit;
    private int _ticks;
    private Func<Task>? _confirmed;
    private readonly Dictionary<int, byte> _remembered = [];

    private readonly ToneAdvisor _advisor = new();
    private ToneRequest? _toneRequest;
    private ToneAdvice? _tone;
    private CancellationTokenSource? _toneCancel;

    // the "tuning automático" flag: each song's tone is stored in 9D and 9D sounds; `Back` is the preset
    // that sounded before, loaded again when the flag goes off. Kept beside the backups.
    private const int ToneSlot = TankG.PresetCount - 1;
    private ToneSlotState _toneSlot;
    private bool _toneSlotPending;

    private readonly List<(TankGBlock Block, TextBlock Name, ToggleButton Switch)> _blocks = [];
    private readonly List<(TankGControl Control, Control Input, TextBlock? Value)> _controls = [];
    private readonly Button[] _bankButtons = new Button[9];
    private readonly Button[] _letterButtons = new Button[4];

    public PedalPanel() : this(OpenRealPort, DefaultBackupDir())
    {
    }

    internal PedalPanel(Func<IPedalPort?> openPort, string backupDir)
    {
        _openPort = openPort;
        _backupDir = backupDir;
        _toneSlot = ToneSlotState.Load(ToneSlotPath);
        InitializeComponent();
        BuildPresetPicker();
        BuildBlocks();

        TargetBox.ItemsSource = Enumerable.Range(0, TankG.PresetCount).Select(TankGPreset.Name).ToList();
        TargetBox.SelectedIndex = 1;
        TargetBox.SelectionChanged += (_, _) => Render();

        ConnectButton.Click += async (_, _) => await ConnectAsync(quiet: false);
        SaveButton.Click += async (_, _) => await RunAsync(SaveAsync);
        SaveToButton.Click += (_, _) => AskSaveTo();
        SwapButton.Click += (_, _) => AskSwap();
        BypassButton.IsCheckedChanged += async (_, _) =>
        {
            if (!_updating) await RunAsync(() => SetBypassAsync(BypassButton.IsChecked == true));
        };
        BackupButton.Click += async (_, _) => await RunAsync(BackupAsync);
        RestoreButton.Click += async (_, _) => await RunAsync(PickRestoreAsync);
        ConfirmButton.Click += async (_, _) =>
        {
            var action = _confirmed;
            HideConfirm();
            if (action != null) await RunAsync(action);
        };
        CancelButton.Click += (_, _) => HideConfirm();
        ToneSlotButton.IsCheckedChanged += async (_, _) =>
        {
            if (!_updating) await SetToneSlotAsync(ToneSlotButton.IsChecked == true);
        };

        _poll = new DispatcherTimer(TimeSpan.FromSeconds(1), DispatcherPriority.Background, async (_, _) => await TickAsync());
        Render();
    }

    private static IPedalPort? OpenRealPort() =>
        AlsaRawMidi.FindPort() is { } port ? new AlsaRawMidi(port) : null;

    // the panel polls only while it is on screen.
    public void SetActive(bool active)
    {
        if (!active)
        {
            _poll.Stop();
            return;
        }
        _poll.Start();
        if (_pedal == null) _ = ConnectAsync(quiet: false);
    }

    private int? Sounding => _pedal?.SoundingSlot;

    private bool CanEdit => _pedal != null && !_busy && Sounding != null;

    // in bypass only Bypass and the preset buttons work: the pedal reads the live block as zeros.
    private bool CanEditPreset => CanEdit && !_bypassed;

    private int TargetSlot => TargetBox.SelectedIndex;

    private void Status(string text, bool error = false)
    {
        PedalStatus.Text = text;
        PedalStatus.Foreground = error ? Rust : Faint;
    }

    // ------------------------------------------------------------------ building

    private void BuildPresetPicker()
    {
        for (var b = 0; b < 9; b++)
        {
            var bank = b + 1;
            var button = new Button { Classes = { "slot" }, Content = bank.ToString() };
            button.Click += (_, _) =>
            {
                _bank = bank;
                Render();
            };
            _bankButtons[b] = button;
            BankGrid.Children.Add(button);
        }
        for (var l = 0; l < 4; l++)
        {
            var letter = l;
            var button = new Button { Classes = { "slot" }, Content = "ABCD"[l].ToString() };
            button.Click += async (_, _) => await RunAsync(() => LoadAsync(TankGPreset.Slot(_bank, letter)));
            _letterButtons[l] = button;
            LetterGrid.Children.Add(button);
        }
    }

    private void BuildBlocks()
    {
        foreach (var block in TankGBlock.All)
        {
            var name = new TextBlock { Classes = { "blockname" }, Text = block.Name };
            var toggle = new ToggleButton
            {
                Classes = { "flag" }, Content = "○ off", HorizontalAlignment = HorizontalAlignment.Right,
                VerticalAlignment = VerticalAlignment.Center,
            };
            toggle.IsCheckedChanged += async (_, _) =>
            {
                if (!_updating) await SwitchAsync(block, toggle.IsChecked == true);
            };
            var header = new Grid { ColumnDefinitions = new ColumnDefinitions("*,Auto"), Height = 24 };
            header.Children.Add(name);
            Grid.SetColumn(toggle, 1);
            header.Children.Add(toggle);

            var body = new StackPanel();
            body.Children.Add(header);
            foreach (var control in block.Controls) body.Children.Add(BuildControl(control));

            _blocks.Add((block, name, toggle));
            BlocksPanel.Children.Add(body);
        }
    }

    private Control BuildControl(TankGControl control)
    {
        var row = new Grid { ColumnDefinitions = new ColumnDefinitions("64,*,36"), Height = 26 };
        row.Children.Add(new TextBlock
        {
            Classes = { "subtle" }, Text = control.Label.ToLowerInvariant(), VerticalAlignment = VerticalAlignment.Center,
        });

        if (control.Names is { } names)
        {
            var box = new ComboBox
            {
                ItemsSource = names, HorizontalAlignment = HorizontalAlignment.Stretch,
                VerticalAlignment = VerticalAlignment.Center,
            };
            box.SelectionChanged += (_, _) =>
            {
                if (!_updating && box.SelectedIndex >= 0) SetControl(control, control.Min + box.SelectedIndex);
            };
            Grid.SetColumn(box, 1);
            Grid.SetColumnSpan(box, 2);
            row.Children.Add(box);
            _controls.Add((control, box, null));
            return row;
        }

        var slider = new Slider
        {
            Minimum = control.Min, Maximum = control.Max, TickFrequency = 1, IsSnapToTickEnabled = true,
            VerticalAlignment = VerticalAlignment.Center, Margin = new Avalonia.Thickness(0, -8, 8, -8),
        };
        var value = new TextBlock { Classes = { "value" } };
        slider.ValueChanged += (_, e) =>
        {
            value.Text = ((int)Math.Round(e.NewValue)).ToString();
            if (!_updating) SetControl(control, (int)Math.Round(e.NewValue));
        };
        Grid.SetColumn(slider, 1);
        Grid.SetColumn(value, 2);
        row.Children.Add(slider);
        row.Children.Add(value);
        _controls.Add((control, slider, value));
        return row;
    }

    // ------------------------------------------------------------------ drawing

    private void Render()
    {
        _updating = true;
        try
        {
            var connected = _pedal != null;
            DeviceText.Text = connected ? $"{_pedal!.Version} · {_pedal.PortName}" : "desconectada";
            ConnectButton.IsVisible = !connected;
            ConnectButton.IsEnabled = !_connecting;
            PresetArea.IsEnabled = connected && !_busy;
            BackupButton.IsEnabled = RestoreButton.IsEnabled = connected && !_busy;

            var sounding = Sounding;
            SoundingText.Text = sounding is { } s ? TankGPreset.Name(s) : "—";
            SoundingNote.Text = !connected ? "" :
                sounding == null ? "preset não identificado: escolha um abaixo" :
                _bypassed ? "em bypass" : "";
            var dirty = IsDirty();
            DirtyText.IsVisible = dirty;

            for (var b = 0; b < 9; b++)
            {
                _bankButtons[b].Classes.Set("picked", b + 1 == _bank);
                _bankButtons[b].Classes.Set("sounding", sounding is { } sb && sb / 4 == b);
            }
            for (var l = 0; l < 4; l++)
                _letterButtons[l].Classes.Set("sounding", sounding is { } sl && sl == TankGPreset.Slot(_bank, l));

            var editable = CanEditPreset;
            BypassButton.IsChecked = _bypassed;
            BypassButton.IsEnabled = CanEdit;
            SaveButton.IsEnabled = editable && dirty;
            SaveToButton.IsEnabled = editable && TargetSlot != sounding;
            SwapButton.IsEnabled = editable && TargetSlot != sounding;

            ToneSlotButton.IsChecked = _toneSlot.Auto;
            ToneSlotButton.Content = _toneSlot.Auto ? "● tuning automático" : "○ tuning automático";

            foreach (var (block, name, toggle) in _blocks)
            {
                var on = _live != null && IsOn(block, _live);
                name.Classes.Set("on", on);
                toggle.IsChecked = on;
                toggle.Content = on ? "● on" : "○ off";
                toggle.IsEnabled = editable;
            }
            foreach (var (control, input, value) in _controls)
            {
                input.IsEnabled = editable && (_live == null || ControlActive(control, _live));
                if (_live == null)
                {
                    if (value != null) value.Text = "";
                    continue;
                }
                var shown = control.Shown(_live);
                if (input is ComboBox box) box.SelectedIndex = Math.Clamp(shown - control.Min, -1, control.Names!.Length - 1);
                else if (input is Slider slider)
                {
                    // a zero-means-off control keeps showing the value it gets back when switched on.
                    if (shown == 0 && control.Min > 0) shown = _remembered.GetValueOrDefault(control.Offset, OnDefaults[control.Offset]);
                    slider.Maximum = Math.Max(control.Max, shown);
                    slider.Value = shown;
                    value!.Text = shown.ToString();
                }
            }
        }
        finally
        {
            _updating = false;
        }
    }

    private static bool IsOn(TankGBlock block, TankGPreset p) =>
        block.SwitchOffset is { } offset ? p[offset] != 0 : p[block.Controls[0].Offset] != 0;

    // GATE's threshold and the IR slot do nothing while their block is off.
    private static bool ControlActive(TankGControl control, TankGPreset p) =>
        !(OnDefaults.ContainsKey(control.Offset) && p[control.Offset] == 0);

    private bool IsDirty() =>
        _table != null && _live != null && Sounding is { } s && !TankG.FromTable(_table, s).SameAs(_live);

    // ------------------------------------------------------------------ connection and polling

    private async Task ConnectAsync(bool quiet)
    {
        if (_pedal != null || _connecting) return;
        _connecting = true;
        Render();
        IPedalPort? port = null;
        try
        {
            port = await Task.Run(_openPort);
            if (port == null)
            {
                if (!quiet) Status("Tank-G não encontrada. Se ela está passada para a VM win11, devolva-a ao Linux.", error: true);
                return;
            }
            var pedal = await TankG.ConnectAsync(port);
            _pedal = pedal;
            _backedUp = false;
            _table = await pedal.ReadTableAsync();
            _register = await pedal.ReadRegisterAsync();
            _bypassed = pedal.Bypassed = TankG.DecodeRegister(_register)?.Bypassed == true;
            // in bypass the letter is gone and the live block reads zeros: the preset is unknown
            // until one is loaded.
            _live = _bypassed ? null : await pedal.ReadLiveAsync();
            pedal.SoundingSlot = _live == null ? null : Identify(_live, _register, null);
            if (Sounding is { } s) _bank = s / 4 + 1;
            Status("conectada");
        }
        catch (Exception ex)
        {
            if (_pedal == null) port?.Dispose();
            Disconnect();
            if (!quiet) Status("não conectou: " + ex.Message, error: true);
        }
        finally
        {
            _connecting = false;
            Render();
        }
        await SyncToneSlotAsync();
    }

    private void Disconnect()
    {
        _pedal?.Dispose();
        _pedal = null;
        _live = null;
        _table = null;
        _register = null;
        _bypassed = false;
        HideConfirm();
    }

    private async Task TickAsync()
    {
        _ticks++;
        if (_pedal == null)
        {
            // comes back by itself when the pedal is plugged in or returned from the VM.
            if (_ticks % 3 == 0) await ConnectAsync(quiet: true);
            return;
        }
        if (_busy || _sending || DateTime.UtcNow - _lastEdit < TimeSpan.FromSeconds(1.5)) return;
        var pedal = _pedal;
        try
        {
            var register = await pedal.ReadRegisterAsync();
            var decoded = TankG.DecodeRegister(register);
            var bypassed = decoded?.Bypassed == true;
            // in bypass the live block reads zeros; the panel keeps showing the preset's values.
            var live = bypassed ? null : await pedal.ReadLiveAsync();
            if (pedal != _pedal || _busy || _sending || DateTime.UtcNow - _lastEdit < TimeSpan.FromSeconds(1.5)) return;
            if (_register == null || !register.AsSpan().SequenceEqual(_register))
            {
                // a footswitch changed the preset or went to bypass.
                _register = register;
                _bypassed = pedal.Bypassed = bypassed;
                if (!bypassed) pedal.SoundingSlot = Identify(live!, register, Sounding);
                else if (Sounding is { } b && b / 4 != decoded!.Value.Bank) pedal.SoundingSlot = null;
                if (Sounding is { } s) _bank = s / 4 + 1;
            }
            else if (live == null || (_live != null && _live.SameAs(live))) return;
            if (live != null) _live = live;
            Render();
        }
        catch (Exception ex)
        {
            if (pedal != _pedal) return;
            Disconnect();
            Status("perdeu a pedaleira: " + ex.Message, error: true);
            Render();
        }
    }

    // which stored preset is sounding: the register's bank and letter, else the one stored preset
    // equal to the live block (`previous` breaks a tie). Unknown is null.
    private int? Identify(TankGPreset live, byte[] register, int? previous)
    {
        if (TankG.DecodeRegister(register) is { Slot: { } slot }) return slot;
        if (_table == null) return null;
        var matches = Enumerable.Range(0, TankG.PresetCount).Where(s => TankG.FromTable(_table, s).SameAs(live)).ToList();
        if (matches.Count == 1) return matches[0];
        if (previous is { } p && matches.Contains(p)) return p;
        return null;
    }

    // runs one pedal operation with the panel locked; a lost pedal disconnects.
    private async Task RunAsync(Func<Task> action)
    {
        if (_pedal == null || _busy) return;
        _busy = true;
        Render();
        try
        {
            await action();
        }
        catch (Exception ex) when (ex is IOException or TimeoutException)
        {
            Disconnect();
            Status("perdeu a pedaleira: " + ex.Message, error: true);
        }
        catch (Exception ex)
        {
            Status(ex.Message, error: true);
        }
        finally
        {
            _busy = false;
            Render();
        }
        // a tone that arrived while the panel was busy goes to 9D now.
        if (_toneSlotPending) await SyncToneSlotAsync();
    }

    // ------------------------------------------------------------------ preset operations

    private async Task LoadAsync(int slot)
    {
        var pedal = _pedal!;
        await pedal.LoadAsync(slot);
        _bypassed = false;
        _live = await pedal.ReadLiveAsync();
        _register = await pedal.ReadRegisterAsync();
        _bank = slot / 4 + 1;
        Status($"{TankGPreset.Name(slot)} carregado");
    }

    private async Task SetBypassAsync(bool on)
    {
        var pedal = _pedal!;
        if (on) await pedal.BypassAsync();
        else
        {
            // the editor turns bypass off by loading the preset again, as stored.
            await pedal.LoadAsync(Sounding!.Value);
            _live = await pedal.ReadLiveAsync();
        }
        _bypassed = on;
        _register = await pedal.ReadRegisterAsync();
        Status(on ? "bypass ligado" : "bypass desligado");
    }

    private async Task SaveAsync()
    {
        var slot = Sounding!.Value;
        await BackupOnceAsync();
        await _pedal!.SaveAsync(slot, _live!);
        await AfterStoreAsync();
        Status($"{TankGPreset.Name(slot)} salvo");
    }

    private void AskSaveTo()
    {
        var target = TargetSlot;
        var from = Sounding!.Value;
        Ask($"Gravar o som atual de {TankGPreset.Name(from)} em {TankGPreset.Name(target)}? O que está em " +
            $"{TankGPreset.Name(target)} se perde (há backup automático).", async () =>
        {
            await BackupOnceAsync();
            await _pedal!.SaveAsync(target, _live!);
            await AfterStoreAsync();
            Status($"{TankGPreset.Name(from)} salvo em {TankGPreset.Name(target)}");
        });
    }

    private void AskSwap()
    {
        var a = Sounding!.Value;
        var b = TargetSlot;
        var lost = IsDirty() ? " As alterações não salvas se perdem." : "";
        Ask($"Trocar {TankGPreset.Name(a)} e {TankGPreset.Name(b)} de lugar?{lost}", async () =>
        {
            var pedal = _pedal!;
            await BackupOnceAsync();
            var first = await pedal.ReadSlotAsync(a);
            var second = await pedal.ReadSlotAsync(b);
            await pedal.StoreAsync(b, first);
            await pedal.StoreAsync(a, second);
            await pedal.CommitAsync();
            // the sound that was playing now lives in the other slot; follow it, as the editor does.
            await pedal.LoadAsync(b);
            await AfterStoreAsync();
            Status($"{TankGPreset.Name(a)} e {TankGPreset.Name(b)} trocados");
        });
    }

    // after a save the pedal sounds the stored slot: read back what it holds.
    private async Task AfterStoreAsync()
    {
        var pedal = _pedal!;
        _table = await pedal.ReadTableAsync();
        _live = await pedal.ReadLiveAsync();
        _register = await pedal.ReadRegisterAsync();
        _bypassed = false;
        if (Sounding is { } s) _bank = s / 4 + 1;
    }

    private void Ask(string text, Func<Task> action)
    {
        ConfirmText.Text = text;
        _confirmed = action;
        ConfirmBar.IsVisible = true;
    }

    private void HideConfirm()
    {
        _confirmed = null;
        ConfirmBar.IsVisible = false;
    }

    // ------------------------------------------------------------------ live edits

    private async Task SwitchAsync(TankGBlock block, bool on)
    {
        if (_live == null || !CanEditPreset) return;
        if (block.SwitchOffset is { } offset)
        {
            _live[offset] = (byte)(on ? 1 : 0);
            _lastEdit = DateTime.UtcNow;
            Render();
            try
            {
                await _pedal!.SetSwitchAsync(offset, on);
            }
            catch (Exception ex)
            {
                EditFailed(ex);
            }
            return;
        }
        // GATE and CAB are off at 0 and come back with the value they had.
        var control = block.Controls[0];
        if (on) _live[control.Offset] = _remembered.GetValueOrDefault(control.Offset, OnDefaults[control.Offset]);
        else
        {
            if (_live[control.Offset] != 0) _remembered[control.Offset] = _live[control.Offset];
            _live[control.Offset] = 0;
        }
        QueueKnobs();
    }

    private void SetControl(TankGControl control, int shown)
    {
        if (_live == null || !CanEditPreset) return;
        var stored = control.Stored(shown);
        if (_live[control.Offset] == stored) return;
        _live[control.Offset] = stored;
        if (OnDefaults.ContainsKey(control.Offset)) _remembered[control.Offset] = stored;
        QueueKnobs();
    }

    // knob frames go out one at a time with the latest values: a slider drag sends what the pedal
    // can take, never a backlog.
    private async void QueueKnobs()
    {
        _lastEdit = DateTime.UtcNow;
        _knobsPending = true;
        Render();
        if (_sending) return;
        _sending = true;
        try
        {
            while (_knobsPending && _pedal != null && _live != null)
            {
                _knobsPending = false;
                await _pedal.WriteKnobsAsync(_live.Clone());
            }
        }
        catch (Exception ex)
        {
            EditFailed(ex);
        }
        finally
        {
            _sending = false;
            _lastEdit = DateTime.UtcNow;
        }
    }

    private void EditFailed(Exception ex)
    {
        if (ex is IOException or TimeoutException)
        {
            Disconnect();
            Status("perdeu a pedaleira: " + ex.Message, error: true);
        }
        else Status(ex.Message, error: true);
        Render();
    }

    // ------------------------------------------------------------------ suggested tone

    // the open song or track changed. Null (no song, or a track the pedal does not play) leaves
    // the pedal as it is.
    internal void SetSong(ToneRequest? request)
    {
        if (request == _toneRequest) return;
        _toneCancel?.Cancel();
        _toneCancel = null;
        _toneRequest = request;
        _tone = null;
        if (_toneSlot.Auto) FetchTone();
    }

    // the tone saved for the song, else Claude's answer; either goes to 9D.
    private void FetchTone()
    {
        if (_toneRequest is not { } request || _tone != null || _toneCancel != null) return;
        _tone = _advisor.Cached(request);
        if (_tone == null) _ = AskToneAsync(request);
        else QueueToneSlot();
        // the pedal is reached even while the drawer stays closed.
        if (_pedal == null) _ = ConnectAsync(quiet: true);
    }

    private async Task AskToneAsync(ToneRequest request)
    {
        var cancel = _toneCancel = new CancellationTokenSource();
        Status("perguntando ao Claude o tom de " + request.Title + "…");
        try
        {
            var advice = await Task.Run(() => _advisor.AskAsync(request, cancel.Token));
            if (cancel.IsCancellationRequested) return;
            _tone = advice;
            Status("");
            QueueToneSlot();
        }
        catch (Exception ex)
        {
            if (!cancel.IsCancellationRequested) Status("sem tom do Claude: " + ex.Message, error: true);
        }
        finally
        {
            if (_toneCancel == cancel) _toneCancel = null;
        }
    }

    private async Task SetToneSlotAsync(bool on)
    {
        _toneSlot = _toneSlot with { Auto = on };
        _toneSlot.Save(ToneSlotPath);
        Render();
        if (on)
        {
            if (_tone != null) QueueToneSlot();
            else FetchTone();
            if (_pedal == null) await ConnectAsync(quiet: false);
            return;
        }
        _toneSlotPending = false;
        // off: back to the preset that sounded before 9D took over, if 9D is still the one sounding.
        if (_toneSlot.Back is { } back && Sounding == ToneSlot) await RunAsync(() => LoadAsync(back));
    }

    private string ToneSlotPath => Path.Combine(_backupDir, "tone-slot.json");

    // only on events (flag on, a new tone, a connection): a footswitch move away from 9D is kept
    // until the next song.
    private void QueueToneSlot()
    {
        if (!_toneSlot.Auto) return;
        _toneSlotPending = true;
        _ = SyncToneSlotAsync();
    }

    private async Task SyncToneSlotAsync()
    {
        if (!_toneSlotPending || !_toneSlot.Auto || _tone == null || _pedal == null || _table == null || _busy) return;
        _toneSlotPending = false;
        await RunAsync(ToneToSlotAsync);
    }

    // stores the tone in 9D over 9D's own bytes 18–20, then loads 9D.
    private async Task ToneToSlotAsync()
    {
        var pedal = _pedal!;
        var tone = _tone!;
        var song = _toneRequest?.Title ?? "";
        if (Sounding is { } sounding && sounding != ToneSlot && _toneSlot.Back != sounding)
        {
            _toneSlot = _toneSlot with { Back = sounding };
            _toneSlot.Save(ToneSlotPath);
        }
        var stored = TankG.FromTable(_table!, ToneSlot);
        var target = tone.ApplyTo(stored);
        if (!stored.SameAs(target))
        {
            await BackupOnceAsync();
            await pedal.SaveAsync(ToneSlot, target);
        }
        else if (Sounding != ToneSlot || _bypassed) await pedal.LoadAsync(ToneSlot);
        else return;
        await AfterStoreAsync();
        Status($"{TankGPreset.Name(ToneSlot)}: tom de {song}");
    }

    // ------------------------------------------------------------------ backup and restore

    private static string DefaultBackupDir()
    {
        var data = Environment.GetEnvironmentVariable("XDG_DATA_HOME") is { Length: > 0 } x
            ? x
            : Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), ".local", "share");
        return Path.Combine(data, "tabjam", "tank-g");
    }

    // the first write of a session to the stored presets goes after a copy of all 36.
    private async Task BackupOnceAsync()
    {
        if (_backedUp) return;
        var table = await _pedal!.ReadTableAsync();
        Directory.CreateDirectory(_backupDir);
        var path = Path.Combine(_backupDir, $"auto-{DateTime.Now:yyyyMMdd-HHmmss}.bin");
        await File.WriteAllBytesAsync(path, table);
        _backedUp = true;
    }

    private async Task BackupAsync()
    {
        var table = await _pedal!.ReadTableAsync();
        _table = table;
        var storage = TopLevel.GetTopLevel(this)?.StorageProvider;
        if (storage == null) return;
        Directory.CreateDirectory(_backupDir);
        var file = await storage.SaveFilePickerAsync(new FilePickerSaveOptions
        {
            Title = "Backup dos presets da Tank-G",
            SuggestedFileName = $"tank-g-presets-{DateTime.Now:yyyyMMdd-HHmmss}.bin",
            SuggestedStartLocation = await storage.TryGetFolderFromPathAsync(_backupDir),
            DefaultExtension = "bin",
        });
        if (file == null) return;
        await using (var stream = await file.OpenWriteAsync())
            await stream.WriteAsync(table);
        Status($"36 presets salvos em {file.Name}");
    }

    private async Task PickRestoreAsync()
    {
        var storage = TopLevel.GetTopLevel(this)?.StorageProvider;
        if (storage == null) return;
        var files = await storage.OpenFilePickerAsync(new FilePickerOpenOptions
        {
            Title = "Restaurar presets da Tank-G",
            AllowMultiple = false,
            SuggestedStartLocation = await storage.TryGetFolderFromPathAsync(_backupDir),
            FileTypeFilter = [new FilePickerFileType("Backup da Tank-G") { Patterns = ["*.bin"] }],
        });
        if (files.Count == 0) return;
        byte[] backup;
        await using (var stream = await files[0].OpenReadAsync())
        {
            using var memory = new MemoryStream();
            await stream.CopyToAsync(memory);
            backup = memory.ToArray();
        }
        if (backup.Length != TankG.TableSize || backup[0] != 0xA5 || backup[1] != 0x5A)
        {
            Status($"{files[0].Name} não é um backup da Tank-G ({TankG.TableSize} bytes começando com A5 5A)", error: true);
            return;
        }
        var changed = Enumerable.Range(0, TankG.PresetCount)
            .Where(s => !TankG.FromTable(backup, s).SameAs(TankG.FromTable(_table!, s)))
            .ToList();
        if (changed.Count == 0)
        {
            Status($"{files[0].Name} é igual ao que está na pedaleira");
            return;
        }
        var names = string.Join(" ", changed.Select(TankGPreset.Name));
        Ask($"Gravar {changed.Count} presets de {files[0].Name}: {names}?", () => RestoreAsync(backup, changed));
    }

    private async Task RestoreAsync(byte[] backup, List<int> slots)
    {
        var pedal = _pedal!;
        await BackupOnceAsync();
        for (var i = 0; i < slots.Count; i++)
        {
            Status($"restaurando {i + 1}/{slots.Count}…");
            await pedal.StoreAsync(slots[i], TankG.FromTable(backup, slots[i]));
        }
        await pedal.CommitAsync();
        // the sounding preset may have changed under it.
        if (Sounding is { } s) await pedal.LoadAsync(s);
        await AfterStoreAsync();
        Status($"{slots.Count} presets restaurados");
    }

    public void Dispose()
    {
        _toneCancel?.Cancel();
        _poll.Stop();
        Disconnect();
    }
}

// the "9D automático" flag and the preset to go back to; a missing or broken file means off.
internal sealed record ToneSlotState(bool Auto, int? Back)
{
    public static ToneSlotState Load(string path)
    {
        try
        {
            var state = System.Text.Json.JsonSerializer.Deserialize<ToneSlotState>(File.ReadAllText(path));
            if (state is { Back: { } b } && (b < 0 || b >= TankG.PresetCount)) state = state with { Back = null };
            return state ?? new ToneSlotState(false, null);
        }
        catch (Exception)
        {
            return new ToneSlotState(false, null);
        }
    }

    public void Save(string path)
    {
        try
        {
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            File.WriteAllText(path + ".tmp", System.Text.Json.JsonSerializer.Serialize(this));
            File.Move(path + ".tmp", path, overwrite: true);
        }
        catch (Exception)
        {
            // losing the flag is not worth interrupting the user over.
        }
    }
}

using System.Reflection;
using AlphaTab;
using AlphaTab.Platform;
using AlphaTab.Platform.CSharp;
using AlphaTab.Platform.Skia.AlphaSkiaBridge;
using AlphaTab.Rendering;
using AlphaTab.Rendering.Utils;
using AlphaTab.Synth;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Shapes;
using Avalonia.Media.Imaging;
using Avalonia.Platform;
using Avalonia.Threading;
using TabJam.Audio;

namespace TabJam.AlphaTabAvalonia;

// the Avalonia counterpart of alphaTab's WPF facade: partial renders become Images on a Canvas.
internal sealed class AvaloniaUiFacade : ManagedUiFacade<AlphaTabView>
{
    private readonly ScrollViewer _scrollViewer;
    private readonly Dictionary<string, Image> _resultIdToElement = [];
    // the partials of the render session under way still waiting for their image, and whether alphaTab has
    // laid them all out; the view says the sheet is drawn once both are done.
    private readonly HashSet<string> _undrawn = [];
    private bool _laidOut;
    private Action? _becameVisible;

    public override IContainer RootContainer { get; }
    public override IEventEmitter RootContainerBecameVisible { get; }

    public AvaloniaUiFacade(ScrollViewer scrollViewer)
    {
        _scrollViewer = scrollViewer;
        RootContainer = new ControlContainer(scrollViewer);
        RootContainerBecameVisible = new DelegatedEmitter(
            value =>
            {
                if (RootContainer.IsVisible)
                {
                    value();
                    return;
                }
                _becameVisible += value;
                _scrollViewer.SizeChanged += OnSizeChanged;
            },
            value => _becameVisible -= value);
    }

    private void OnSizeChanged(object? sender, SizeChangedEventArgs e)
    {
        if (!RootContainer.IsVisible) return;
        _scrollViewer.SizeChanged -= OnSizeChanged;
        var pending = _becameVisible;
        _becameVisible = null;
        pending?.Invoke();
    }

    public override void Initialize(AlphaTabApiBase<AlphaTabView> api, AlphaTabView view)
    {
        base.Initialize(api, view);
        api.Settings = view.Settings;
    }

    protected override Stream? OpenDefaultSoundFont() =>
        Assembly.GetExecutingAssembly().GetManifestResourceStream("TabJam.sonivox.sf2");

    protected override ISynthOutput CreateSynthOutput() => new SdlSynthOutput();

    public override IAlphaSynth? CreateBackingTrackPlayer() => null;

    protected override void PostToUIThread(Action action) => Dispatcher.UIThread.Post(action);

    protected override void RenderTracks() => SettingsContainer.RenderTracks();

    public override void Destroy() => CanvasPanel.Children.Clear();

    private Canvas CanvasPanel => (Canvas)((ControlContainer)Api.CanvasElement).Control;

    public override IContainer CreateCanvasElement() =>
        new ControlContainer(new Canvas
        {
            HorizontalAlignment = Avalonia.Layout.HorizontalAlignment.Left,
            VerticalAlignment = Avalonia.Layout.VerticalAlignment.Top,
            // without a background Avalonia lets clicks through, and alphaTab never sees a beat clicked.
            Background = Avalonia.Media.Brushes.Transparent,
        });

    public override void InitialRender()
    {
        Api.Renderer.PreRender.On(_ => _resultIdToElement.Clear());
        base.InitialRender();
    }

    // the browser dispatches DOM events here; the view exposes the api events directly instead.
    public override void TriggerEvent(IContainer container, string eventName, object? details = null,
        IMouseEventArgs? originalEvent = null)
    {
    }

    public override void BeginAppendRenderResults(RenderFinishedEventArgs? r) => Dispatcher.UIThread.Post(() =>
    {
        var panel = CanvasPanel;

        // a null result closes the render session: drop images left over from a longer previous one.
        if (r == null)
        {
            if (TotalResultCount.TryDequeue(out var done))
            {
                while (panel.Children.Count > done.Count) panel.Children.RemoveAt(panel.Children.Count - 1);
            }
            _laidOut = true;
            CheckDrawn();
            return;
        }

        if (!TotalResultCount.TryPeek(out var counter)) return;
        if (counter.Count == 0)
        {
            _undrawn.Clear();
            _laidOut = false;
        }

        Image placeholder;
        if (counter.Count < panel.Children.Count)
        {
            placeholder = (Image)panel.Children[counter.Count];
        }
        else
        {
            placeholder = new Image { Stretch = Avalonia.Media.Stretch.Fill, IsHitTestVisible = false };
            panel.Children.Add(placeholder);
        }

        Canvas.SetLeft(placeholder, r.X);
        Canvas.SetTop(placeholder, r.Y);
        placeholder.Width = r.Width;
        placeholder.Height = r.Height;
        _resultIdToElement[r.Id] = placeholder;
        _undrawn.Add(r.Id);
        Api.Renderer.RenderResult(r.Id);
        counter.Count++;
    });

    public override void BeginUpdateRenderResults(RenderFinishedEventArgs? r) => Dispatcher.UIThread.Post(() =>
    {
        if (r == null || !_resultIdToElement.TryGetValue(r.Id, out var placeholder)) return;
        if (r.RenderResult is AlphaSkiaImage skia)
        {
            using (skia)
            {
                var old = placeholder.Source as IDisposable;
                placeholder.Source = ToBitmap(skia);
                old?.Dispose();
            }
        }
        if (_undrawn.Remove(r.Id)) CheckDrawn();
    });

    private void CheckDrawn()
    {
        if (!_laidOut || _undrawn.Count > 0) return;
        _laidOut = false;
        SettingsContainer.RaiseDrawn();
    }

    // alphaSkia hands out premultiplied RGBA; reading it as BGRA turns the brass bar numbers blue.
    private static WriteableBitmap ToBitmap(AlphaSkiaImage bridge)
    {
        var image = bridge.Image;
        var bitmap = new WriteableBitmap(new PixelSize(image.Width, image.Height), new Vector(96, 96),
            PixelFormat.Rgba8888, AlphaFormat.Premul);
        using var fb = bitmap.Lock();
        image.ReadPixels(fb.Address, (ulong)fb.RowBytes);
        return bitmap;
    }

    public override AlphaTab.Platform.Cursors? CreateCursors()
    {
        var view = SettingsContainer;
        var cursorWrapper = new Canvas
        {
            HorizontalAlignment = Avalonia.Layout.HorizontalAlignment.Left,
            VerticalAlignment = Avalonia.Layout.VerticalAlignment.Top,
            IsHitTestVisible = false,
        };
        var selectionWrapper = new Canvas { IsHitTestVisible = false };
        var barCursor = new Rectangle { Fill = view.BarCursorFill, IsHitTestVisible = false };
        // the view outlines the played beat instead; alphaTab still moves this one, so it stays in the tree, unpainted.
        var beatCursor = new Rectangle { Fill = Avalonia.Media.Brushes.Transparent, IsHitTestVisible = false };
        view.FollowBeatCursor(beatCursor);

        cursorWrapper.Children.Add(selectionWrapper);
        cursorWrapper.Children.Add(barCursor);
        cursorWrapper.Children.Add(beatCursor);

        // behind the notation images, which are transparent, so the glyphs stay on top.
        var host = (Panel)CanvasPanel.Parent!;
        host.Children.Insert(0, cursorWrapper);

        return new AlphaTab.Platform.Cursors(
            new ControlContainer(cursorWrapper),
            new ControlContainer(barCursor),
            new ControlContainer(beatCursor),
            new ControlContainer(selectionWrapper));
    }

    public override void DestroyCursors()
    {
        var host = (Panel)CanvasPanel.Parent!;
        foreach (var c in host.Children.OfType<Canvas>().Where(c => c != CanvasPanel).ToList()) host.Children.Remove(c);
    }

    public override IContainer? CreateSelectionElement() =>
        new ControlContainer(new Rectangle { Fill = SettingsContainer.SelectionFill, IsHitTestVisible = false });

    // note highlighting works on SVG groups in the browser; bitmaps cannot be recolored per note.
    public override void RemoveHighlights()
    {
    }

    public override void HighlightElements(string groupId, double masterBarIndex)
    {
    }

    public override IContainer GetScrollContainer() => new ControlContainer(_scrollViewer);

    public override Bounds GetOffset(IContainer? relativeTo, IContainer container)
    {
        var control = ((ControlContainer)container).Control;
        var position = control.TranslatePoint(new Point(0, 0), CanvasPanel) ?? new Point();
        if (relativeTo is ControlContainer { Control: ScrollViewer sv })
        {
            position -= new Point(sv.Offset.X, sv.Offset.Y);
        }
        return new Bounds { X = position.X, Y = position.Y, W = control.Bounds.Width, H = control.Bounds.Height };
    }

    // alphaTab scrolls the cursor's system to the top, which on a song just opened hides the tempo and the space
    // above the first system; scrolling to the first system goes to the top of the sheet instead.
    public override void ScrollToY(IContainer scrollElement, double offset, double speed) =>
        Dispatcher.UIThread.Post(() =>
        {
            var first = Api.Renderer.BoundsLookup?.StaffSystems.FirstOrDefault();
            if (first != null && offset <= first.RealBounds.Y + 1) offset = 0;
            if (((ControlContainer)scrollElement).Control is ScrollViewer s) s.Offset = new Vector(s.Offset.X, offset);
        });

    public override void ScrollToX(IContainer scrollElement, double offset, double speed) =>
        Dispatcher.UIThread.Post(() =>
        {
            if (((ControlContainer)scrollElement).Control is ScrollViewer s) s.Offset = new Vector(offset, s.Offset.Y);
        });

    public override void StopScrolling(IContainer scrollElement)
    {
    }

    public override void SetCanvasOverflow(IContainer canvasElement, double overflow, bool isVertical) =>
        Dispatcher.UIThread.Post(() =>
        {
            if (((ControlContainer)canvasElement).Control is Canvas c)
            {
                c.Margin = isVertical ? new Thickness(0, 0, 0, overflow) : new Thickness(0, 0, overflow, 0);
            }
        });
}

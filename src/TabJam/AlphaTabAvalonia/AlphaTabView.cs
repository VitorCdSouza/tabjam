using AlphaTab;
using AlphaTab.Model;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Media;
using Color = Avalonia.Media.Color;

namespace TabJam.AlphaTabAvalonia;

// hosts alphaTab: a ScrollViewer around a Grid that holds the notation canvas and the cursor layer.
public sealed class AlphaTabView : UserControl
{
    private readonly ScrollViewer _scrollViewer;
    private Score? _score;
    private IList<double> _trackIndexes = [];

    public Settings Settings { get; }
    public AlphaTabApiBase<AlphaTabView> Api { get; }

    public IBrush BarCursorFill { get; set; } = new SolidColorBrush(Color.FromArgb(15, 217, 164, 65));
    public IBrush SelectionFill { get; set; } = new SolidColorBrush(Color.FromArgb(33, 147, 169, 140));

    // the beat playing, outlined over the notation as songsterr does: round on top, pointed at the bottom. it
    // glides with alphaTab's (unpainted) beat cursor; only its outline is drawn, so the strings show through.
    private readonly Avalonia.Controls.Shapes.Path _played = new()
    {
        // brass, the theme's accent, as the bar numbers.
        Stroke = new SolidColorBrush(Color.FromRgb(217, 164, 65)),
        StrokeThickness = 2,
        StrokeJoin = PenLineJoin.Round,
        HorizontalAlignment = Avalonia.Layout.HorizontalAlignment.Left,
        VerticalAlignment = Avalonia.Layout.VerticalAlignment.Top,
        IsHitTestVisible = false,
        IsVisible = false,
        ZIndex = 1,
    };
    private Control? _beatCursor;
    private Size _outlineSize;

    private readonly Grid _sheet;
    // the hint over a chord name, laid on the sheet like the outline; the pointer passes through it.
    private readonly Border _hint = new()
    {
        HorizontalAlignment = Avalonia.Layout.HorizontalAlignment.Left,
        VerticalAlignment = Avalonia.Layout.VerticalAlignment.Top,
        Padding = new Avalonia.Thickness(10, 8),
        // the theme's background and faint lines, as the app's tooltips.
        Background = new SolidColorBrush(Color.FromRgb(35, 38, 39)),
        BorderBrush = new SolidColorBrush(Color.FromRgb(92, 83, 72)),
        BorderThickness = new Avalonia.Thickness(1),
        IsHitTestVisible = false,
        IsVisible = false,
        ZIndex = 2,
    };
    private Beat? _hinted;

    // what to show while the pointer rests on a beat's chord name; null shows nothing.
    public Func<Beat, Control?>? ChordHint { get; set; }

    public ScrollViewer ScrollViewer => _scrollViewer;

    // raised on the UI thread once every part of a render is on screen, later than alphaTab's PostRenderFinished,
    // which comes before the parts' images.
    public event Action? Drawn;

    internal void RaiseDrawn() => Drawn?.Invoke();

    public AlphaTabView(Settings settings)
    {
        Settings = settings;
        var sheet = _sheet = new Grid
        {
            HorizontalAlignment = Avalonia.Layout.HorizontalAlignment.Left,
            VerticalAlignment = Avalonia.Layout.VerticalAlignment.Top,
            Children = { _played, _hint },
        };
        sheet.PointerMoved += (_, e) => HintAt(e.GetPosition(sheet));
        sheet.PointerExited += (_, _) => HintAt(null);
        _scrollViewer = new ScrollViewer
        {
            HorizontalScrollBarVisibility = Avalonia.Controls.Primitives.ScrollBarVisibility.Auto,
            VerticalScrollBarVisibility = Avalonia.Controls.Primitives.ScrollBarVisibility.Auto,
            Content = sheet,
        };
        Content = _scrollViewer;
        Api = new AlphaTabApiBase<AlphaTabView>(new AvaloniaUiFacade(_scrollViewer), this);

        Api.Renderer.PreRender.On(_ => Avalonia.Threading.Dispatcher.UIThread.Post(() =>
        {
            _played.IsVisible = false;
            HintAt(null);
        }));
        // alphaTab puts its cursor back after a new layout; the outline follows once it has.
        Api.PostRenderFinished.On(() => Avalonia.Threading.Dispatcher.UIThread.Post(PlaceAtBeatCursor));
    }

    // the outline goes wherever alphaTab puts its beat cursor: gliding while playing, jumping on a click or a
    // seek. the glide is the cursor's translate transform, moved every frame by ControlContainer.
    internal void FollowBeatCursor(Control cursor)
    {
        _beatCursor = cursor;
        cursor.PropertyChanged += (_, e) =>
        {
            if (e.Property == RenderTransformProperty && e.NewValue is TranslateTransform glide)
                glide.PropertyChanged += (_, g) =>
                {
                    if (g.Property == TranslateTransform.XProperty) PlaceAtBeatCursor();
                };
            if (e.Property == Canvas.LeftProperty || e.Property == Canvas.TopProperty || e.Property == HeightProperty)
                PlaceAtBeatCursor();
        };
    }

    private void PlaceAtBeatCursor()
    {
        var lookup = Api.Renderer.BoundsLookup;
        if (_beatCursor is not { } c || lookup?.IsFinished != true) return;
        var left = Canvas.GetLeft(c);
        var top = Canvas.GetTop(c);
        if (double.IsNaN(left) || double.IsNaN(top)) return;
        var x = left + ((c.RenderTransform as TranslateTransform)?.X ?? 0);

        // the cursor rests on the notes of the beat it glides from and spans its bar, so that point is in the beat.
        var beat = lookup.GetBeatAtPos(left + 0.5, top + (double.IsNaN(c.Height) ? 0 : c.Height / 2));
        if (beat == null || lookup.FindBeat(beat) is not { } from)
        {
            _played.IsVisible = false;
            return;
        }
        // the beat's visual bounds span the staff lines; the outline reaches 6 past them and is 24 wide, room for
        // two digits.
        var staff = from.VisualBounds;
        var w = Math.Max(staff.W + 8, 24);
        var h = staff.H + 12;
        if (_outlineSize != new Size(w, h))
        {
            // the stroke sits 1 inside the shape's box.
            _outlineSize = new Size(w, h);
            var r = w / 2 - 1;
            var tip = w * 0.45;
            _played.Data = Geometry.Parse(FormattableString.Invariant(
                $"M 1,{r + 1} A {r},{r} 0 0 1 {w - 1},{r + 1} L {w - 1},{h - 1 - tip} L {w / 2},{h - 1} L 1,{h - 1 - tip} Z"));
        }
        _played.Margin = new Avalonia.Thickness(x - w / 2, staff.Y - 6, 0, 0);
        _played.IsVisible = true;
    }

    // a chord name sits over its beat, between the top of its system and the staff lines; the hint opens under it
    // when the pointer is on it, and stays on the sheet's right edge.
    private void HintAt(Point? at)
    {
        var found = at is { } p ? ChordAt(p) : null;
        if (found?.Beat == _hinted) return;
        _hinted = found?.Beat;
        if (found is not { } f || ChordHint?.Invoke(f.Beat) is not { } content)
        {
            _hint.IsVisible = false;
            _hint.Child = null;
            return;
        }
        _hint.Child = content;
        _hint.Measure(Size.Infinity);
        var x = Math.Max(0, Math.Min(f.Left, _sheet.Bounds.Width - _hint.DesiredSize.Width - 4));
        _hint.Margin = new Avalonia.Thickness(x, f.Bottom + 2, 0, 0);
        _hint.IsVisible = true;
    }

    private (Beat Beat, double Left, double Bottom)? ChordAt(Point p)
    {
        var lookup = Api.Renderer.BoundsLookup;
        if (lookup?.IsFinished != true) return null;
        foreach (var system in lookup.StaffSystems)
        {
            var r = system.RealBounds;
            if (p.Y < r.Y || p.Y > r.Y + r.H) continue;
            foreach (var master in system.Bars)
            foreach (var bar in master.Bars)
            foreach (var beat in bar.Beats)
            {
                if (beat.Beat.Chord?.Name is not { Length: > 0 } name) continue;
                // the name is drawn from the beat's left in the effect font, about 7 wide a letter.
                var left = beat.VisualBounds.X - 4;
                var right = beat.VisualBounds.X + name.Length * 7 + 8;
                var lines = beat.VisualBounds.Y;
                if (p.X >= left && p.X <= right && p.Y < lines)
                    return (beat.Beat, left, lines);
            }
        }
        return null;
    }

    // shows the given tracks of a score; alphaTab keeps the score for playback.
    public void Show(Score score, IList<double> trackIndexes)
    {
        _score = score;
        _trackIndexes = trackIndexes;
        DropSelection();
        if (_rendererReady) RenderTracks();
    }

    // alphaTab keeps the beats of a dragged selection across renders and highlights them again after each one; a
    // beat of another score or track has no bounds there and the highlight throws, taking the app down. the range
    // played goes with it, its ticks meant nothing in the new sheet.
    private static readonly System.Reflection.FieldInfo?[] SelectionFields =
        new[] { "_selectionStart", "_selectionEnd" }.Select(n => typeof(AlphaTabApiBase<AlphaTabView>).GetField(n,
            System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)).ToArray();

    private void DropSelection()
    {
        foreach (var f in SelectionFields) f?.SetValue(Api, null);
        Api.PlaybackRange = null;
        Api.ClearPlaybackRangeHighlight();
    }

    // alphaTab asks for its first render once its renderer is up; a score shown before that waits for it
    // instead of rendering twice, the second time half a second later with the sheet jumping.
    private bool _rendererReady;

    internal void RenderTracks()
    {
        _rendererReady = true;
        if (_score != null) Api.RenderScore(_score, _trackIndexes);
    }
}

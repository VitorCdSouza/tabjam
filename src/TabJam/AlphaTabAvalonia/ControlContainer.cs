using System.Diagnostics;
using AlphaTab;
using AlphaTab.Platform;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Media;
using Avalonia.Threading;

namespace TabJam.AlphaTabAvalonia;

// alphaTab's view of an Avalonia control: sizes, scroll, children and pointer events.
internal sealed class ControlContainer : IContainer
{
    public Control Control { get; }

    // the beat cursor glides to the next beat. Avalonia transitions run at animation priority and
    // override the jump alphaTab makes on a new beat or system, so the glide is driven by hand:
    // Canvas.Left holds where the beat starts and a translate moves it, one frame at a time.
    private readonly TranslateTransform _glide = new();
    private double _glideFrom;
    private double _glideTo;
    private double _glideMs;
    private long _glideStart;
    private int _glideRun;

    public ControlContainer(Control control)
    {
        Control = control;

        Resize = new DelegatedEmitter(
            value => Control.SizeChanged += (_, _) => value(),
            _ => { });
        MouseDown = new DelegatedEmitter<IMouseEventArgs>(
            value => Control.PointerPressed += (_, e) => value(new PointerArgs(e, pressed: true)),
            _ => { });
        MouseMove = new DelegatedEmitter<IMouseEventArgs>(
            value => Control.PointerMoved += (_, e) => value(new PointerArgs(e, pressed: false)),
            _ => { });
        MouseUp = new DelegatedEmitter<IMouseEventArgs>(
            value => Control.PointerReleased += (_, e) => value(new PointerArgs(e, pressed: false)),
            _ => { });
    }

    // alphaTab reads sizes from its worker threads too; Avalonia properties only answer on the UI thread.
    private T Read<T>(Func<T> get) => Dispatcher.UIThread.CheckAccess() ? get() : Dispatcher.UIThread.Invoke(get);

    // inline on the UI thread, so alphaTab sees its own changes (a child it just appended) right away.
    private static void Post(Action action)
    {
        if (Dispatcher.UIThread.CheckAccess()) action();
        else Dispatcher.UIThread.Post(action);
    }

    public double Width
    {
        get => Read(() => Control.Bounds.Width);
        set => Post(() => Control.Width = value);
    }

    public double Height
    {
        get => Read(() => Control.Bounds.Height);
        set => Post(() => Control.Height = value);
    }

    public bool IsVisible => Read(() => Control.IsEffectivelyVisible && Control.Bounds.Width > 0);

    public double ScrollLeft
    {
        get => Read(() => Control is ScrollViewer s ? s.Offset.X : 0);
        set => Post(() =>
        {
            if (Control is ScrollViewer s) s.Offset = new Vector(value, s.Offset.Y);
        });
    }

    public double ScrollTop
    {
        get => Read(() => Control is ScrollViewer s ? s.Offset.Y : 0);
        set => Post(() =>
        {
            if (Control is ScrollViewer s) s.Offset = new Vector(s.Offset.X, value);
        });
    }

    public void AppendChild(IContainer child) => Post(() =>
    {
        var c = ((ControlContainer)child).Control;
        switch (Control)
        {
            case Panel p:
                p.Children.Add(c);
                break;
            case ScrollViewer { Content: Panel inner }:
                inner.Children.Add(c);
                break;
            case ContentControl cc:
                cc.Content = c;
                break;
        }
    });

    // as CSS does when the transition is removed: the element lands where it was headed.
    public void StopAnimation() => Post(() =>
    {
        if (_glideRun == 0) return;
        _glideRun++;
        _glide.X = _glideTo - Canvas.GetLeft(Control);
    });

    public void TransitionToX(double duration, double x) => Post(() =>
    {
        var left = Canvas.GetLeft(Control);
        if (double.IsNaN(left)) left = 0;
        Control.RenderTransform ??= _glide;

        var run = ++_glideRun;
        if (duration <= 0)
        {
            _glide.X = x - left;
            return;
        }
        _glideFrom = left + _glide.X;
        _glideTo = x;
        _glideMs = duration;
        _glideStart = Stopwatch.GetTimestamp();
        NextFrame(run);
    });

    private void NextFrame(int run)
    {
        var top = TopLevel.GetTopLevel(Control);
        if (top == null) return;
        top.RequestAnimationFrame(_ =>
        {
            // a newer glide, a jump or a stop took over.
            if (run != _glideRun) return;
            var t = Math.Min(1, Stopwatch.GetElapsedTime(_glideStart).TotalMilliseconds / _glideMs);
            _glide.X = _glideFrom + (_glideTo - _glideFrom) * t - Canvas.GetLeft(Control);
            if (t < 1) NextFrame(run);
        });
    }

    public void Clear() => Post(() =>
    {
        if (Control is Panel p) p.Children.Clear();
    });

    // a jump: whatever glide was running stops where the new bounds say.
    public void SetBounds(double x, double y, double w, double h) => Post(() =>
    {
        _glideRun++;
        _glide.X = 0;
        if (!double.IsNaN(x)) Canvas.SetLeft(Control, x);
        if (!double.IsNaN(y)) Canvas.SetTop(Control, y);
        if (!double.IsNaN(w)) Control.Width = Math.Max(0, w);
        if (!double.IsNaN(h)) Control.Height = Math.Max(0, h);
    });

    public IEventEmitter Resize { get; set; }
    public IEventEmitterOfT<IMouseEventArgs> MouseDown { get; set; }
    public IEventEmitterOfT<IMouseEventArgs> MouseMove { get; set; }
    public IEventEmitterOfT<IMouseEventArgs> MouseUp { get; set; }
}

internal sealed class PointerArgs(PointerEventArgs args, bool pressed) : IMouseEventArgs
{
    public PointerEventArgs Args { get; } = args;

    public bool IsLeftMouseButton =>
        pressed
            ? Args.GetCurrentPoint(null).Properties.IsLeftButtonPressed
            : Args is PointerReleasedEventArgs r ? r.InitialPressMouseButton == MouseButton.Left
            : Args.GetCurrentPoint(null).Properties.IsLeftButtonPressed;

    public double GetX(IContainer relativeTo) => Args.GetPosition(((ControlContainer)relativeTo).Control).X;

    public double GetY(IContainer relativeTo) => Args.GetPosition(((ControlContainer)relativeTo).Control).Y;

    public void PreventDefault() => Args.Handled = true;
}

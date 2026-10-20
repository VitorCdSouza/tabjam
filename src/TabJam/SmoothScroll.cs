using System;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.VisualTree;

namespace TabJam;

// the mouse wheel glides instead of jumping, as octo-hub's lists do: each notch moves a target and the offset
// eases toward it frame by frame, so notches in a row add up into one smooth run. Whoever else sets the offset
// (alphaTab following the cursor, a dragged scroll bar) wins, and the glide stops there.
public static class SmoothScroll
{
    private const double Notch = 72;  // pixels per wheel notch
    private const double Rate = 16;   // per second: 95% of the way in about 190 ms

    private static ScrollViewer? _viewer;
    private static double _target, _set;
    private static TimeSpan? _last;
    private static bool _running;

    public static void Attach(TopLevel top) =>
        top.AddHandler(InputElement.PointerWheelChangedEvent, (_, e) => OnWheel(top, e), RoutingStrategies.Tunnel);

    private static void OnWheel(TopLevel top, PointerWheelEventArgs e)
    {
        // sideways and modified wheels keep their own meaning.
        if (e.KeyModifiers != KeyModifiers.None || Math.Abs(e.Delta.X) > Math.Abs(e.Delta.Y)) return;

        // the innermost viewer under the pointer that has something to scroll takes the wheel.
        for (var v = e.Source as Visual; v != null && v != top; v = v.GetVisualParent())
        {
            if (v is not ScrollViewer sv) continue;
            var max = Math.Max(0, sv.Extent.Height - sv.Viewport.Height);
            if (max < 1) continue;

            e.Handled = true;
            if (sv != _viewer)
            {
                _viewer = sv;
                _target = _set = sv.Offset.Y;
                _last = null;
            }
            _target = Math.Clamp(_target - e.Delta.Y * Notch, 0, max);
            if (!_running)
            {
                _running = true;
                top.RequestAnimationFrame(t => Frame(top, t));
            }
            return;
        }
    }

    private static void Frame(TopLevel top, TimeSpan now)
    {
        var sv = _viewer;
        // someone else moved it since the last frame.
        if (sv == null || Math.Abs(sv.Offset.Y - _set) > 0.5)
        {
            Stop();
            return;
        }
        var dt = _last is { } last ? Math.Clamp((now - last).TotalSeconds, 0, 0.1) : 1 / 60.0;
        _last = now;
        var y = _set + (_target - _set) * (1 - Math.Exp(-Rate * dt));
        if (Math.Abs(_target - y) < 1) y = _target;
        sv.Offset = new Vector(sv.Offset.X, y);
        _set = sv.Offset.Y;
        if (y == _target) Stop();
        else top.RequestAnimationFrame(t => Frame(top, t));
    }

    private static void Stop()
    {
        _viewer = null;
        _running = false;
    }
}

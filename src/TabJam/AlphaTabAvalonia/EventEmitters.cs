using AlphaTab;

namespace TabJam.AlphaTabAvalonia;

// alphaTab's own EventEmitter is internal, so the platform layer brings its own.
internal sealed class Emitter : IEventEmitter
{
    private readonly List<Action> _listeners = [];

    public Action On(Action value)
    {
        lock (_listeners) _listeners.Add(value);
        return () => Off(value);
    }

    public void Off(Action value)
    {
        lock (_listeners) _listeners.Remove(value);
    }

    public void Trigger()
    {
        Action[] copy;
        lock (_listeners) copy = [.. _listeners];
        foreach (var l in copy) l();
    }
}

internal sealed class Emitter<T> : IEventEmitterOfT<T>
{
    private readonly List<Action<T>> _listeners = [];
    private readonly Dictionary<Action, Action<T>> _plain = [];

    public Action On(Action value)
    {
        Action<T> wrapped = _ => value();
        lock (_listeners)
        {
            _plain[value] = wrapped;
            _listeners.Add(wrapped);
        }
        return () => Off(value);
    }

    public void Off(Action value)
    {
        lock (_listeners)
        {
            if (_plain.Remove(value, out var wrapped)) _listeners.Remove(wrapped);
        }
    }

    public Action On(Action<T> value)
    {
        lock (_listeners) _listeners.Add(value);
        return () => Off(value);
    }

    public void Off(Action<T> value)
    {
        lock (_listeners) _listeners.Remove(value);
    }

    public void Trigger(T arg)
    {
        Action<T>[] copy;
        lock (_listeners) copy = [.. _listeners];
        foreach (var l in copy) l(arg);
    }
}

// wraps a control event: alphaTab subscribes once per container and never unsubscribes.
internal sealed class DelegatedEmitter(Action<Action> on, Action<Action> off) : IEventEmitter
{
    public Action On(Action value)
    {
        on(value);
        return () => off(value);
    }

    public void Off(Action value) => off(value);
}

internal sealed class DelegatedEmitter<T>(Action<Action<T>> on, Action<Action<T>> off) : IEventEmitterOfT<T>
{
    public Action On(Action value) => () => { };

    public void Off(Action value) { }

    public Action On(Action<T> value)
    {
        on(value);
        return () => off(value);
    }

    public void Off(Action<T> value) => off(value);
}

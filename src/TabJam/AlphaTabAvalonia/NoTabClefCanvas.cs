using AlphaTab;
using AlphaTab.Model;
using AlphaTab.Platform;

namespace TabJam.AlphaTabAvalonia;

// alphaTab draws the TAB clef at the start of every system and has no setting to leave it out (its
// GuitarTabsClef style is never read), so this canvas wraps alphaTab's skia one and drops that symbol.
// The sheet only ever shows tab, so the clef says nothing; the room it took stays as a small indent.
internal sealed class NoTabClefCanvas(ICanvas inner) : ICanvas
{
    public const string Engine = "tabjam";

    public static void Register()
    {
        var skia = AlphaTab.Environment.RenderEngines.Get("skia") ?? throw new InvalidOperationException("alphaTab sem skia");
        AlphaTab.Environment.RenderEngines.Set(Engine,
            new RenderEngineFactory(skia.SupportsWorkers, () => new NoTabClefCanvas(skia.CreateCanvas())));
    }

    private static bool IsTabClef(MusicFontSymbol symbol) =>
        symbol is MusicFontSymbol.SixStringTabClef or MusicFontSymbol.FourStringTabClef;

    public Settings Settings { get => inner.Settings; set => inner.Settings = value; }
    public Color Color { get => inner.Color; set => inner.Color = value; }
    public double LineWidth { get => inner.LineWidth; set => inner.LineWidth = value; }
    public Font Font { get => inner.Font; set => inner.Font = value; }
    public TextAlign TextAlign { get => inner.TextAlign; set => inner.TextAlign = value; }
    public TextBaseline TextBaseline { get => inner.TextBaseline; set => inner.TextBaseline = value; }

    public void FillMusicFontSymbol(double x, double y, double relativeScale, MusicFontSymbol symbol,
        bool? centerAtPosition = null)
    {
        if (!IsTabClef(symbol)) inner.FillMusicFontSymbol(x, y, relativeScale, symbol, centerAtPosition);
    }

    public void FillMusicFontSymbols(double x, double y, double relativeScale, IList<MusicFontSymbol> symbols,
        bool? centerAtPosition = null) =>
        inner.FillMusicFontSymbols(x, y, relativeScale, symbols, centerAtPosition);

    public void FillRect(double x, double y, double w, double h) => inner.FillRect(x, y, w, h);
    public void StrokeRect(double x, double y, double w, double h) => inner.StrokeRect(x, y, w, h);
    public void FillCircle(double x, double y, double radius) => inner.FillCircle(x, y, radius);
    public void StrokeCircle(double x, double y, double radius) => inner.StrokeCircle(x, y, radius);
    public void BeginGroup(string identifier) => inner.BeginGroup(identifier);
    public void EndGroup() => inner.EndGroup();
    public void FillText(string text, double x, double y) => inner.FillText(text, x, y);
    public MeasuredText MeasureText(string text) => inner.MeasureText(text);
    public void BeginRender(double width, double height) => inner.BeginRender(width, height);
    public object? EndRender() => inner.EndRender();
    public object? OnRenderFinished() => inner.OnRenderFinished();
    public void BeginRotate(double centerX, double centerY, double angle) => inner.BeginRotate(centerX, centerY, angle);
    public void EndRotate() => inner.EndRotate();
    public void BeginPath() => inner.BeginPath();
    public void ClosePath() => inner.ClosePath();
    public void Fill() => inner.Fill();
    public void Stroke() => inner.Stroke();
    public void MoveTo(double x, double y) => inner.MoveTo(x, y);
    public void LineTo(double x, double y) => inner.LineTo(x, y);
    public void BezierCurveTo(double cp1X, double cp1Y, double cp2X, double cp2Y, double x, double y) =>
        inner.BezierCurveTo(cp1X, cp1Y, cp2X, cp2Y, x, y);
    public void QuadraticCurveTo(double cpx, double cpy, double x, double y) => inner.QuadraticCurveTo(cpx, cpy, x, y);
    public void Destroy() => inner.Destroy();
}

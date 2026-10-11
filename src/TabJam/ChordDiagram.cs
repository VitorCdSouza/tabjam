using Avalonia;
using Avalonia.Controls;
using Avalonia.Media;

namespace TabJam;

// a chord box as chord books draw it: the low string on the left, the nut on top (or the first fret's number
// beside the box higher up the neck), x over a muted string, o over an open one, a dot with its finger on
// each pressed note and a bar across a barre.
public sealed class ChordDiagram(ChordShape shape) : Control
{
    private const double StringGap = 16, FretGap = 19, Top = 16, Left = 24, Dot = 6.5;

    private static IBrush Ink => App.Brush("Ink");
    private static IBrush Faint => App.Brush("Subtle");
    private static IBrush Brass => App.Brush("Brass");
    private static IBrush Bg => App.Brush("Bg");
    private static readonly Typeface Face = new("Noto Sans Mono, DejaVu Sans Mono, monospace");
    private static readonly Typeface Bold = new("Noto Sans Mono, DejaVu Sans Mono, monospace", weight: FontWeight.Bold);

    // a box starting at the nut when the shape fits under the fourth fret, else at its lowest pressed fret.
    private int FirstFret => shape.HighestFret <= 4 ? 1 : shape.LowestFretted;
    private int Rows => Math.Max(4, shape.HighestFret - FirstFret + 1);
    private int Strings => shape.Frets.Length;

    protected override Size MeasureOverride(Size availableSize) =>
        new(Left + (Strings - 1) * StringGap + 12, Top + Rows * FretGap + 4);

    // strings run high first in the shape, so the low one, last, is drawn on the left.
    private double X(int s) => Left + (Strings - 1 - s) * StringGap;
    private double Y(int fret) => Top + (fret - FirstFret + 0.5) * FretGap;

    public override void Render(DrawingContext context)
    {
        var line = new Pen(Faint, 1);
        var right = X(0);
        for (var s = 0; s < Strings; s++) context.DrawLine(line, new Point(X(s), Top), new Point(X(s), Top + Rows * FretGap));
        for (var r = 0; r <= Rows; r++)
            context.DrawLine(line, new Point(Left, Top + r * FretGap), new Point(right, Top + r * FretGap));
        if (FirstFret == 1)
            context.DrawLine(new Pen(Ink, 3), new Point(Left - 0.5, Top - 1), new Point(right + 0.5, Top - 1));
        else
            Text(context, $"{FirstFret}", Left - 14, Y(FirstFret), Faint, 11, Face);

        for (var s = 0; s < Strings; s++)
        {
            var fret = shape.Frets[s];
            if (fret <= 0) Text(context, fret < 0 ? "x" : "o", X(s), Top - 9, Faint, 11, Face);
        }

        if (shape.BarreFret > 0)
        {
            var barred = Enumerable.Range(0, Strings).Where(s => shape.Frets[s] == shape.BarreFret).ToList();
            var from = X(barred.Max());
            var to = X(barred.Min());
            var y = Y(shape.BarreFret);
            context.DrawRectangle(Brass, null, new Rect(from - Dot, y - Dot, to - from + 2 * Dot, 2 * Dot), Dot, Dot);
        }
        for (var s = 0; s < Strings; s++)
        {
            var fret = shape.Frets[s];
            if (fret <= 0) continue;
            var center = new Point(X(s), Y(fret));
            context.DrawEllipse(Brass, null, center, Dot, Dot);
            if (shape.Fingers[s] > 0) Text(context, $"{shape.Fingers[s]}", center.X, center.Y, Bg, 10, Bold);
        }
    }

    private static void Text(DrawingContext context, string text, double x, double y, IBrush brush, double size,
        Typeface face)
    {
        var formatted = new FormattedText(text, System.Globalization.CultureInfo.InvariantCulture,
            FlowDirection.LeftToRight, face, size, brush);
        context.DrawText(formatted, new Point(x - formatted.Width / 2, y - formatted.Height / 2));
    }
}

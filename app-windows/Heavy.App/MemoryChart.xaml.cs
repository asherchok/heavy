using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Windows.Foundation;

namespace HeavyApp;

/// <summary>Memory by owner over time, or a note while there is too little history.</summary>
public sealed partial class MemoryChart : UserControl
{
    private readonly TextBlock[] tipTexts = new TextBlock[12];
    private History? history;
    private Chart.Area area;
    private double? pointer;

    public MemoryChart()
    {
        InitializeComponent();
        AutomationProperties.SetName(this, "Memory over time by owner");
        string[] names = ["", Chart.Legend[2], Chart.Legend[1], Chart.Legend[0], "Available", "Swap"];
        for (var row = 0; row < 6; row++)
        {
            TipRows.RowDefinitions.Add(new() { Height = GridLength.Auto });
            for (var column = 0; column < (row == 0 ? 1 : 2); column++)
            {
                var text = tipTexts[row * 2 + column] = Ui.Text(column == 0 ? names[row] : "", "CaptionTextBlockStyle");
                if (row == 0) Grid.SetColumnSpan(text, 2);
                if (row == 0) text.FontWeight = Microsoft.UI.Text.FontWeights.SemiBold;
                if (column == 1) text.HorizontalAlignment = HorizontalAlignment.Right;
                if (row == 4) text.Margin = new(0, 6, 0, 0); // what is left, apart from what is used
                Grid.SetRow(text, row);
                Grid.SetColumn(text, column);
                TipRows.Children.Add(text);
            }
        }
        ActualThemeChanged += (_, _) => Draw();
    }

    protected override AutomationPeer OnCreateAutomationPeer() => new Peer(this);

    private sealed partial class Peer(FrameworkElement owner) : FrameworkElementAutomationPeer(owner)
    {
        protected override AutomationControlType GetAutomationControlTypeCore() => AutomationControlType.Image;
    }

    public void Show(History? now)
    {
        if (ReferenceEquals(now, history) && now is not null) return;
        history = now;
        var enough = now is { Samples.Count: > 1 };
        Full.Visibility = Ui.When(enough);
        Empty.Visibility = Ui.When(!enough);
        Draw();
    }

    private void Resized(object sender, SizeChangedEventArgs e) => Draw();

    private static Size SizeOf(TextBlock text)
    {
        text.Measure(new(double.PositiveInfinity, double.PositiveInfinity));
        return text.DesiredSize;
    }

    private void Draw()
    {
        var (w, h) = (Plot.ActualWidth, Plot.ActualHeight);
        if (history is not { Samples: { Count: > 1 } samples } || w < 80 || h < 50) return;
        Labels.Children.Clear();
        void Put(TextBlock text, double x, double y)
        {
            Canvas.SetLeft(text, x);
            Canvas.SetTop(text, y);
            Labels.Children.Add(text);
        }

        var amounts = Chart.AmountTicks(samples.Max(Chart.TotalGb)).Select(gb => (Gb: gb, Text: Ui.Text($"{gb}", "Dim"))).ToList();
        var axis = amounts.Max(a => SizeOf(a.Text).Width);
        var line = SizeOf(amounts[0].Text).Height;
        area = new(axis + 8, line / 2, w - 2, h - line - 6, samples[0].Time, samples[^1].Time, amounts[^1].Gb);

        foreach (var (path, part) in new[] { (AIPath, 0), (JobsPath, 1), (OtherPath, 2) })
        {
            var shape = new PathGeometry();
            foreach (var outline in Chart.Outlines(history, part, area))
            {
                var edge = new PolyLineSegment();
                foreach (var (x, y) in outline.Skip(1)) edge.Points.Add(new(x, y));
                shape.Figures.Add(new() { StartPoint = new(outline[0].X, outline[0].Y), IsClosed = true, Segments = { edge } });
            }
            path.Data = shape;
        }

        var lines = new GeometryGroup();
        foreach (var (gb, text) in amounts)
        {
            var y = Math.Round(area.Y(gb)) + 0.5;
            lines.Children.Add(new LineGeometry { StartPoint = new(area.Left, y), EndPoint = new(area.Right, y) });
            Put(text, axis - SizeOf(text).Width, y - line / 2);
        }
        AmountLines.Data = lines;

        var days = area.End - area.Start > 2 * 86400;
        var widest = SizeOf(Ui.Text(Wording.Local(area.End, "t"), "Dim")).Width;
        foreach (var time in Chart.TimeTicks(area.Start, area.End, (int)((area.Right - area.Left) / (widest * 1.6)), Chart.UtcOffset))
        {
            var text = Ui.Text(Wording.Local(time, days ? "ddd" : "t"), "Dim");
            var width = SizeOf(text).Width;
            Put(text, Math.Clamp(area.X(time) - width / 2, 0, Math.Max(0, w - width)), area.Bottom + 6);
        }
        ShowTip();
    }

    private void Pointed(object sender, PointerRoutedEventArgs e)
    {
        pointer = e.GetCurrentPoint(Plot).Position.X;
        ShowTip();
    }

    private void PointerLeft(object sender, PointerRoutedEventArgs e)
    {
        pointer = null;
        ShowTip();
    }

    /// <summary>The amounts at one moment, beside a line.</summary>
    private void ShowTip()
    {
        Cursor.Visibility = Tip.Visibility = Ui.When(pointer is not null && history is not null);
        if (pointer is not { } at || history is null) return;
        var s = history.Samples[Chart.Nearest(history.Samples, area.Time(at))];
        tipTexts[0].Text = Wording.Time(s.Time);
        foreach (var (row, mb) in new[] { (1, s.OtherMb), (2, s.JobsMb), (3, s.AiMb), (4, s.AvailableMb), (5, s.SwapMb) })
            tipTexts[row * 2 + 1].Text = Wording.Memory(mb);
        var x = area.X(s.Time);
        Canvas.SetLeft(Cursor, x);
        Canvas.SetTop(Cursor, area.Top);
        Cursor.Height = area.Bottom - area.Top;
        Tip.Measure(new(double.PositiveInfinity, double.PositiveInfinity));
        Canvas.SetLeft(Tip, Chart.TipLeft(x, Tip.DesiredSize.Width, Plot.ActualWidth));
        Canvas.SetTop(Tip, Math.Clamp((Plot.ActualHeight - Tip.DesiredSize.Height) / 2, 0, 8));
    }
}

using System.Collections.ObjectModel;
using System.Collections.Specialized;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Windows.Foundation;

namespace HeavyApp;

/// <summary>A screen of the window. It is told to read the monitor again only while it can be seen.</summary>
public interface IScreen
{
    void Show();
}

public static class Ui
{
    public static Visibility When(bool visible) => visible ? Visibility.Visible : Visibility.Collapsed;

    public static TextBlock Text(string text, string style) => new() { Text = text, Style = (Style)Application.Current.Resources[style] };

    /// <summary>Text that may be cut short, so the tooltip has all of it.</summary>
    public static void SetWithTip(TextBlock block, string text)
    {
        if (block.Text == text) return;
        block.Text = text;
        ToolTipService.SetToolTip(block, text.Length > 0 ? text : null);
    }

    // These are in Segoe Fluent Icons and in the older Segoe MDL2 Assets of Windows 10.
    public static string Glyph(JobIcon icon) => icon switch
    {
        JobIcon.Running => "\uE768", JobIcon.StayingOpen => "\uE8EE", JobIcon.Closing => "\uE916", JobIcon.Waiting => "\uE823",
        JobIcon.Warning => "\uE7BA", JobIcon.Decision => "\uE897", JobIcon.Done => "\uE73E", JobIcon.Failed => "\uEA39",
        JobIcon.Asleep => "\uE708", _ => "\uE711",
    };

    public static string Glyph(Notice.Sort sort) => sort switch { Notice.Sort.Off => "\uE7E8", Notice.Sort.Decision => "\uE897", _ => "\uE7BA" };
}

public interface IRow<T>
{
    bool IsFor(T item);
    void Show(T item);
}

/// <summary>The rows in a panel. What is still there keeps its row, and with it the focus and open details.</summary>
public sealed class Rows<TRow, T>(Panel panel, Func<T, TRow> make) where TRow : UIElement, IRow<T>
{
    private readonly ObservableCollection<TRow> rows = [];
    private bool connected;

    public IReadOnlyList<TRow> All => rows;

    public void Show(IReadOnlyList<T> items)
    {
        if (!connected)
        {
            connected = true;
            rows.CollectionChanged += (_, e) =>
            {
                if (e.Action is NotifyCollectionChangedAction.Remove or NotifyCollectionChangedAction.Move) panel.Children.RemoveAt(e.OldStartingIndex);
                if (e.Action is NotifyCollectionChangedAction.Add or NotifyCollectionChangedAction.Move) panel.Children.Insert(e.NewStartingIndex, rows[e.NewStartingIndex]);
            };
        }
        rows.Follow(items, (row, item) => row.IsFor(item), item => { var row = make(item); row.Show(item); return row; }, (row, item) => row.Show(item));
    }
}

/// <summary>A row that a screen reader announces as one thing, with its buttons inside.</summary>
public partial class RowControl : UserControl
{
    protected override AutomationPeer OnCreateAutomationPeer() => new Peer(this);

    private sealed partial class Peer(FrameworkElement owner) : FrameworkElementAutomationPeer(owner)
    {
        protected override AutomationControlType GetAutomationControlTypeCore() => AutomationControlType.Group;
        protected override bool IsControlElementCore() => true;
    }

    protected void Say(string text) => AutomationProperties.SetName(this, text);
}

/// <summary>Equal tiles, in as many columns as fit.</summary>
public sealed partial class TilePanel : Panel
{
    private const double Gap = 12;
    public double LeastWidth { get; set; } = 132;

    private int Columns(double width)
    {
        var count = Math.Max(1, Children.Count);
        if (double.IsInfinity(width)) return count;
        // Larger text needs wider tiles.
        var least = LeastWidth * (XamlRoot is null ? 1 : new Windows.UI.ViewManagement.UISettings().TextScaleFactor);
        var fit = Math.Clamp((int)((width + Gap) / (least + Gap)), Math.Min(count, width > 260 ? 2 : 1), count);
        return fit > 2 && count % fit == 1 ? fit - 1 : fit; // not one alone on the last line
    }

    protected override Size MeasureOverride(Size space)
    {
        var columns = Columns(space.Width);
        var width = double.IsInfinity(space.Width) ? LeastWidth : Math.Max(0, (space.Width - Gap * (columns - 1)) / columns);
        foreach (var c in Children) c.Measure(new(width, double.PositiveInfinity));
        var heights = Children.Chunk(columns).Select(row => row.Max(c => c.DesiredSize.Height)).ToList();
        return new(width * columns + Gap * (columns - 1), heights.Sum() + Gap * Math.Max(0, heights.Count - 1));
    }

    protected override Size ArrangeOverride(Size space)
    {
        var columns = Columns(space.Width);
        var width = Math.Max(0, (space.Width - Gap * (columns - 1)) / columns);
        double y = 0;
        foreach (var row in Children.Chunk(columns))
        {
            var height = row.Max(c => c.DesiredSize.Height);
            for (var i = 0; i < row.Length; i++) row[i].Arrange(new(i * (width + Gap), y, width, height));
            y += height + Gap;
        }
        return space;
    }
}

/// <summary>Things beside each other that go on to the next line when there is no room.</summary>
public sealed partial class FlowPanel : Panel
{
    public double Gap { get; set; } = 8;
    public double LineGap { get; set; } = 8;

    private Size Place(double width, bool arrange)
    {
        double x = 0, y = 0, line = 0, widest = 0;
        foreach (var c in Children)
        {
            var size = c.DesiredSize;
            if (size.Width == 0) continue;
            if (x > 0 && x + size.Width > width + 0.5) (x, y, line) = (0, y + line + LineGap, 0);
            if (arrange) c.Arrange(new(x, y, Math.Min(size.Width, width), size.Height));
            x += size.Width + Gap;
            (line, widest) = (Math.Max(line, size.Height), Math.Max(widest, x - Gap));
        }
        return new(Math.Min(widest, width), y + line);
    }

    protected override Size MeasureOverride(Size space)
    {
        foreach (var c in Children) c.Measure(new(space.Width, double.PositiveInfinity));
        return Place(space.Width, false);
    }

    protected override Size ArrangeOverride(Size space)
    {
        Place(space.Width, true);
        return space;
    }
}

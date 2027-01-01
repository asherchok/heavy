using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace HeavyApp;

/// <summary>The first screen: memory now, what needs the user, and who uses the most.</summary>
public sealed partial class OverviewScreen : UserControl, IScreen
{
    private readonly Monitor monitor = App.Current.Monitor;
    private readonly Rows<BarRow, BarShown> bars;
    private List<Notice> shown = [];

    public OverviewScreen()
    {
        InitializeComponent();
        bars = new(Top, _ => new BarRow());
    }

    public void Show()
    {
        var s = monitor.Snapshot;
        var level = Levels.Of(s.Pressure);
        Available.Text = Wording.Memory(s.AvailableMb);
        Total.Text = $"of {Wording.Memory(s.TotalMb)}";
        Pressure.Text = level.ToString();
        Normal.Visibility = Ui.When(level == Level.Normal);
        Tight.Visibility = Ui.When(level == Level.Tight);
        Critical.Visibility = Ui.When(level == Level.Critical);
        ByAI.Text = Wording.Memory(monitor.AiMb);
        Swap.Text = Wording.Memory(s.SwapMb);
        Waiting.Text = $"{monitor.WaitingCount}";

        var now = Notice.From(s, monitor.Loaded);
        if (!now.SequenceEqual(shown))
        {
            Notices.Children.Clear();
            foreach (var n in now) Notices.Children.Add(Line(Ui.Glyph(n.Is), n.Text));
            shown = now;
        }
        Notices.Visibility = Ui.When(now.Count > 0);
        var undecided = monitor.Agents.Where(a => a.IsUndecided).Select(a => a.Name).ToList();
        var text = $"These don’t use Heavy yet: {Wording.AndList(undecided)}";
        if (UndecidedText.Tag as string != text) (UndecidedText.Content, UndecidedText.Tag) = (Line("\uE710", text), text);
        Undecided.Visibility = Ui.When(undecided.Count > 0);
        Attention.Visibility = Ui.When(now.Count > 0 || undecided.Count > 0);

        Chart.Show(monitor.History);
        bars.Show(BarShown.From(s));
        TopCard.Visibility = Ui.When(s.Groups.Count > 0);
    }

    /// <summary>An icon and a sentence that wraps.</summary>
    private static Grid Line(string glyph, string text)
    {
        var line = new Grid { ColumnSpacing = 10, ColumnDefinitions = { new() { Width = GridLength.Auto }, new() } };
        line.Children.Add(new FontIcon { Glyph = glyph, FontSize = 16, VerticalAlignment = VerticalAlignment.Top, Margin = new(0, 2, 0, 0) });
        var words = Ui.Text(text, "Plain");
        Grid.SetColumn(words, 1);
        line.Children.Add(words);
        return line;
    }

    private void Choose(object sender, RoutedEventArgs e) => App.Current.Window.ShowInFront("settings");

    private async void NotNow(object sender, RoutedEventArgs e)
    {
        NotNowButton.IsEnabled = false;
        await monitor.Use(monitor.Agents.Where(a => a.IsUndecided).Select(a => a.Key).ToList(), on: false);
        NotNowButton.IsEnabled = true;
    }
}

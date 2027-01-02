using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace HeavyApp;

/// <summary>Memory over time, and what used the most.</summary>
public sealed partial class HistoryScreen : UserControl, IScreen
{
    private readonly Monitor monitor = App.Current.Monitor;
    private List<Peak>? shown;

    public HistoryScreen() => InitializeComponent();

    public void Show()
    {
        Chart.Show(monitor.History);
        var peaks = monitor.History?.Peaks ?? [];
        if (shown is not null && peaks.SequenceEqual(shown)) return;
        shown = peaks;
        Peaks.Children.Clear();
        Peaks.RowDefinitions.Clear();
        if (peaks.Count == 0) Peaks.Children.Add(Ui.Text("Nothing recorded yet", "DimBody"));
        for (var row = 0; row < peaks.Count; row++)
        {
            var p = peaks[row];
            Peaks.RowDefinitions.Add(new() { Height = GridLength.Auto });
            var name = Ui.Text("", "Plain");
            (name.TextWrapping, name.TextTrimming) = (TextWrapping.NoWrap, TextTrimming.CharacterEllipsis);
            Ui.SetWithTip(name, p.Name);
            var memory = Ui.Text(Wording.Memory(p.Mb), "Plain");
            memory.HorizontalAlignment = HorizontalAlignment.Right;
            TextBlock[] line = [name, Ui.Text(Wording.KindName(p.Kind), "DimBody"), Ui.Text(Wording.Time(p.Time), "DimBody"), memory];
            for (var column = 0; column < line.Length; column++)
            {
                Grid.SetRow(line[column], row);
                Grid.SetColumn(line[column], column);
                Peaks.Children.Add(line[column]);
            }
        }
    }

    private async void RangeChosen(SelectorBar sender, SelectorBarSelectionChangedEventArgs args)
    {
        if (sender.SelectedItem?.Tag is string hours && int.Parse(hours) is var chosen && chosen != monitor.RangeHours) await monitor.SetRange(chosen);
    }
}

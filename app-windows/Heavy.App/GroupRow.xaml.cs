using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;

namespace HeavyApp;

/// <summary>A session or program, which opens to show its processes.</summary>
public sealed partial class GroupRow : UserControl, IRow<GroupShown>
{
    private GroupShown? shown;

    public GroupRow() => InitializeComponent();

    public bool IsFor(GroupShown item) => item.Group.Id == shown?.Group.Id;

    public void Show(GroupShown item)
    {
        shown = item;
        Ui.SetWithTip(NameText, item.Name);
        (AboutText.Text, MemoryText.Text) = (item.About, item.Memory);
        Skipped.Visibility = Ui.When(item.SkippedHeavy);
        AutomationProperties.SetName(Box, item.Spoken);
        if (Box.IsExpanded) ShowLines();
    }

    private void Opens(Expander sender, ExpanderExpandingEventArgs args) => ShowLines();

    private void ShowLines()
    {
        var lines = shown?.Lines ?? [];
        while (Lines.Children.Count > lines.Count) Lines.Children.RemoveAt(Lines.Children.Count - 1);
        while (Lines.Children.Count < lines.Count)
        {
            var line = new Grid { ColumnSpacing = 12, ColumnDefinitions = { new(), new() { Width = GridLength.Auto } } };
            var memory = Ui.Text("", "DimBody");
            Grid.SetColumn(memory, 1);
            line.Children.Add(new StackPanel { Children = { Ui.Text("", "Plain"), Ui.Text("", "Dim") } });
            line.Children.Add(memory);
            Lines.Children.Add(line);
        }
        foreach (var (line, p) in Lines.Children.Cast<Grid>().Zip(lines))
        {
            var texts = ((StackPanel)line.Children[0]).Children;
            ((TextBlock)texts[0]).Text = p.Name;
            ((TextBlock)texts[1]).Text = p.Detail;
            texts[1].Visibility = Ui.When(p.Detail.Length > 0);
            ((TextBlock)line.Children[1]).Text = p.Memory;
        }
    }
}

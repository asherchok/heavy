using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;

namespace HeavyApp;

public sealed partial class SettingsScreen : UserControl, IScreen
{
    private readonly Monitor monitor = App.Current.Monitor;
    private readonly Rows<AgentRow, Agent> agents;
    private bool following, changing, saving;
    private int presses;

    public SettingsScreen()
    {
        InitializeComponent();
        agents = new(Agents, _ => new AgentRow(Change));
        following = true;
        WhenQuitting.SelectedIndex = (int)App.Current.Saved.WhenQuitting;
        Checks.IsOn = App.Current.Saved.CheckForUpdates;
        following = false;
        Loaded += async (_, _) =>
        {
            following = true;
            WhenQuitting.SelectedIndex = (int)App.Current.Saved.WhenQuitting; // the question when quitting may have changed it
            following = false;
            await monitor.ReadAgents();
        };
    }

    public void Show()
    {
        NoAgents.Visibility = Ui.When(monitor.Agents.Count == 0);
        if (!changing) agents.Show(monitor.Agents);
        foreach (var row in agents.All) row.SetEnabled(!changing && !monitor.IsMissing);

        Memory.Visibility = Ui.When(monitor.ReserveGb is not null);
        Keep.IsEnabled = !monitor.IsMissing;
        if (monitor.ReserveGb is not { } reserve) return;
        AboutMemory.Text = Wording.AboutKeepFree(monitor.TotalGb, reserve);
        if (saving || Keep.FocusState != FocusState.Unfocused && Keep.Text != $"{Keep.Value}") return; // the user is typing
        following = true;
        Keep.Maximum = monitor.MostToKeepGb;
        Keep.Value = reserve;
        KeepText.Text = Wording.KeepFree(reserve);
        following = false;
    }

    private async void Change(Agent agent, bool on)
    {
        changing = true;
        Show();
        await monitor.Use(new List<string> { agent.Key }, on);
        changing = false;
        Show();
    }

    /// <summary>Tells Heavy once, shortly after the last press.</summary>
    private async void KeepChanged(NumberBox sender, NumberBoxValueChangedEventArgs args)
    {
        if (following) return;
        if (double.IsNaN(args.NewValue)) // emptied
        {
            Show();
            return;
        }
        var gb = (int)Math.Round(args.NewValue);
        KeepText.Text = Wording.KeepFree(gb);
        var mine = ++presses;
        saving = true;
        await Task.Delay(700);
        if (mine != presses) return;
        if (monitor.ReserveGb != gb) await monitor.KeepFree(gb);
        if (mine != presses) return;
        saving = false;
        Show();
    }

    private void QuitChosen(object sender, SelectionChangedEventArgs e)
    {
        var choice = (QuitChoice)WhenQuitting.SelectedIndex;
        if (!following && WhenQuitting.SelectedIndex >= 0 && choice != App.Current.Saved.WhenQuitting) App.Current.Save(App.Current.Saved with { WhenQuitting = choice });
    }

    private void ChecksChanged(object sender, RoutedEventArgs e)
    {
        if (following || Checks.IsOn == App.Current.Saved.CheckForUpdates) return;
        if (App.Current.Save(App.Current.Saved with { CheckForUpdates = Checks.IsOn })) return;
        Checks.IsOn = App.Current.Saved.CheckForUpdates;
    }

    private async void Check(object sender, RoutedEventArgs e)
    {
        CheckButton.IsEnabled = false;
        await App.Current.CheckForUpdates();
        CheckButton.IsEnabled = true;
    }
}

/// <summary>An agent with its switch.</summary>
public sealed partial class AgentRow : UserControl, IRow<Agent>
{
    private readonly TextBlock name = Ui.Text("", "Plain"), about = Ui.Text("", "Dim");
    private readonly ToggleSwitch power = new() { MinWidth = 0, OnContent = "", OffContent = "", VerticalAlignment = VerticalAlignment.Center };
    private Agent? shown;
    private bool following;

    public AgentRow(Action<Agent, bool> change)
    {
        var line = new Grid { ColumnSpacing = 12, ColumnDefinitions = { new(), new() { Width = GridLength.Auto } } };
        line.Children.Add(new StackPanel { Spacing = 2, VerticalAlignment = VerticalAlignment.Center, Children = { name, about } });
        Grid.SetColumn(power, 1);
        line.Children.Add(power);
        Content = new Border { Style = (Style)Application.Current.Resources["Card"], Padding = new(16, 12, 16, 12), Child = line };
        power.Toggled += (_, _) => { if (!following && shown is not null) change(shown, power.IsOn); };
    }

    public bool IsFor(Agent item) => item.Key == shown?.Key;

    public void Show(Agent item)
    {
        shown = item;
        name.Text = item.Name;
        about.Text = Wording.About(item);
        about.Visibility = Ui.When(about.Text.Length > 0);
        AutomationProperties.SetName(power, item.Name);
        AutomationProperties.SetHelpText(power, about.Text);
        following = true; // matching Heavy isn't the user pressing it
        power.IsOn = item.On;
        following = false;
    }

    /// <summary>An agent with a problem can only be turned off.</summary>
    public void SetEnabled(bool enabled) => power.IsEnabled = enabled && shown is { } a && (a.On || a.Problem.Length == 0);
}

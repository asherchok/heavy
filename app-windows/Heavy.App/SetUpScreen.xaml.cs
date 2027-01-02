using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace HeavyApp;

/// <summary>Shown when the heavy command isn't installed yet: choose the coding agents and install it.</summary>
public sealed partial class SetUpScreen : UserControl, IScreen
{
    private readonly Monitor monitor = App.Current.Monitor;
    private readonly HashSet<string> unticked = [];
    private List<Agent>? shown;

    public SetUpScreen()
    {
        InitializeComponent();
        Loaded += async (_, _) => await monitor.ReadAgents();
    }

    public void Show()
    {
        var agents = monitor.Agents;
        SetUpButton.IsEnabled = !monitor.SettingUp && SetUpChoice.IsReady(agents, unticked);
        Working.IsActive = monitor.SettingUp;
        Working.Visibility = Ui.When(monitor.SettingUp);
        foreach (var tick in Agents.Children.OfType<CheckBox>()) tick.IsEnabled = !monitor.SettingUp && ((Agent)tick.Tag).Problem.Length == 0;
        if (shown is not null && agents.SequenceEqual(shown)) return;
        shown = [.. agents];
        Ask.Text = agents.Count == 0
            ? "Heavy found no coding agents on this computer. You can add them later in Settings."
            : "Which of these should ask Heavy before starting big jobs?";
        List.Visibility = Ui.When(agents.Count > 0);
        Agents.Children.Clear();
        foreach (var agent in agents)
        {
            var (usable, about) = (agent.Problem.Length == 0, Wording.About(agent));
            var words = new StackPanel { Children = { Ui.Text(agent.Name, "Plain") } };
            if (about.Length > 0) words.Children.Add(Ui.Text(about, "Dim"));
            var tick = new CheckBox { Content = words, Tag = agent, IsChecked = usable && !unticked.Contains(agent.Key), IsEnabled = usable };
            Microsoft.UI.Xaml.Automation.AutomationProperties.SetName(tick, agent.Name);
            Microsoft.UI.Xaml.Automation.AutomationProperties.SetHelpText(tick, about);
            tick.Checked += (_, _) => { unticked.Remove(agent.Key); Show(); };
            tick.Unchecked += (_, _) => { unticked.Add(agent.Key); Show(); };
            Agents.Children.Add(tick);
        }
    }

    private async void SetUp(object sender, RoutedEventArgs e) => await monitor.SetUp(SetUpChoice.Answer(monitor.Agents, unticked));
}

/// <summary>Shown when the command is there but can't be read, or is missing and can't be set up from here.</summary>
public sealed partial class ProblemScreen : UserControl, IScreen
{
    private readonly TextBlock why = Ui.Text("", "DimBody");

    public ProblemScreen()
    {
        why.TextAlignment = TextAlignment.Center;
        why.IsTextSelectionEnabled = true;
        var title = Ui.Text("Can’t read Heavy", "SubtitleTextBlockStyle");
        title.HorizontalAlignment = HorizontalAlignment.Center;
        Content = new StackPanel
        {
            Spacing = 12, MaxWidth = 508, Padding = new(24), VerticalAlignment = VerticalAlignment.Center,
            Children = { new FontIcon { Glyph = "\uE7BA", FontSize = 40 }, title, why },
        };
    }

    public void Show() => why.Text = App.Current.Monitor.Problem?.Message ?? "";
}

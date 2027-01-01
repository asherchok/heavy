using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace HeavyApp;

/// <summary>Who is using memory, down to single processes.</summary>
public sealed partial class ProcessesScreen : UserControl, IScreen
{
    private readonly List<Action<Snapshot>> sections = [];

    public ProcessesScreen(bool isAi)
    {
        InitializeComponent();
        if (isAi)
        {
            Add("Sessions", "No AI sessions are running.", g => g.Kind == Kind.Session);
            Add("AI apps", "No AI apps are running.", g => g.Kind == Kind.AiApp);
        }
        else Add("Programs", "Nothing over 50 MB.", g => g.Kind == Kind.Other && g.Mb >= 50);
    }

    public void Show() => sections.ForEach(show => show(App.Current.Monitor.Snapshot));

    private void Add(string title, string empty, Func<Group, bool> belongs)
    {
        var total = Ui.Text("", "DimBody");
        total.HorizontalAlignment = HorizontalAlignment.Right;
        var heading = new Grid();
        heading.Children.Add(Ui.Text(title, "Heading"));
        heading.Children.Add(total);
        var none = Ui.Text(empty, "DimBody");
        var panel = new StackPanel { Spacing = 4 };
        Sections.Children.Add(new StackPanel { Spacing = 8, Children = { heading, none, panel } });
        var rows = new Rows<GroupRow, GroupShown>(panel, _ => new GroupRow());
        sections.Add(s =>
        {
            var groups = s.Groups.Where(belongs).Select(g => new GroupShown(g)).ToList();
            total.Text = Wording.Memory(groups.Sum(g => g.Group.Mb));
            none.Visibility = Ui.When(groups.Count == 0);
            rows.Show(groups);
        });
    }
}

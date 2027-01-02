using Microsoft.UI.Composition.SystemBackdrops;
using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;

namespace HeavyApp;

/// <summary>A list of screens, and whichever one is chosen. Closing it leaves the cat beside the clock.</summary>
public sealed partial class MainWindow : Window
{
    private readonly Dictionary<string, UIElement> screens = [];
    private readonly Monitor monitor = App.Current.Monitor;
    private readonly nint handle;
    private string chosen = "overview";

    public MainWindow()
    {
        InitializeComponent();
        handle = WinRT.Interop.WindowNative.GetWindowHandle(this);
        ExtendsContentIntoTitleBar = true;
        SetTitleBar(Bar);
        AppWindow.SetIcon(Path.Combine(AppContext.BaseDirectory, "Assets", "Heavy.ico"));
        AppWindow.TitleBar.PreferredTheme = TitleBarTheme.UseDefaultAppMode;
        // Windows 10 has no Mica. A style follows the theme when it changes; a brush looked up here would not.
        if (MicaController.IsSupported()) SystemBackdrop = new MicaBackdrop();
        else Root.Style = (Style)Application.Current.Resources["PlainWindow"];
        // Room for "Report a problem" in larger text.
        Nav.OpenPaneLength *= 1 + (new Windows.UI.ViewManagement.UISettings().TextScaleFactor - 1) / 3;
        SetSize();
        AppWindow.Closing += (_, e) =>
        {
            e.Cancel = true;
            AppWindow.Hide();
            App.Current.WindowClosed();
        };
        VersionText.Text = $"Heavy {Wording.Version}";
        monitor.Changed += Follow;
        Choose(Environment.GetEnvironmentVariable("HEAVY_APP_SCREEN") ?? "overview");
        Follow();
    }

    private void SetSize()
    {
        var scale = Tray.GetDpiForWindow(handle) / 96.0;
        var room = DisplayArea.GetFromWindowId(AppWindow.Id, DisplayAreaFallback.Nearest).WorkArea;
        AppWindow.Resize(new(Math.Min((int)(1040 * scale), room.Width), Math.Min((int)(760 * scale), room.Height)));
        if (AppWindow.Presenter is OverlappedPresenter p) (p.PreferredMinimumWidth, p.PreferredMinimumHeight) = ((int)(376 * scale), (int)(400 * scale));
    }

    /// <summary>Only when the user asks for it.</summary>
    public void ShowInFront(string? screen = null)
    {
        if (screen is not null) Choose(screen);
        AppWindow.Show();
        if (AppWindow.Presenter is OverlappedPresenter { State: OverlappedPresenterState.Minimized } p) p.Restore();
        Activate();
        Tray.SetForegroundWindow(handle);
        Follow();
    }

    private void Choose(string tag) => Nav.SelectedItem =
        Nav.MenuItems.Concat(Nav.FooterMenuItems).OfType<NavigationViewItem>().FirstOrDefault(i => (string)i.Tag == tag) ?? Nav.MenuItems[0];

    private void ScreenChosen(NavigationView sender, NavigationViewSelectionChangedEventArgs args)
    {
        if (args.SelectedItem is not NavigationViewItem item) return;
        chosen = (string)item.Tag;
        Heading.Text = (string)item.Content;
        Follow();
    }

    /// <summary>The chosen screen, or what has to be said instead of it.</summary>
    private string Wanted => chosen is "settings" or "report" ? chosen
        : monitor.IsMissing && monitor.HasBundled ? "setup"
        : monitor.Problem is not null ? "problem"
        : monitor.Loaded ? chosen : "loading";

    private UIElement Make(string name) => name switch
    {
        "ai" => new ProcessesScreen(isAi: true),
        "other" => new ProcessesScreen(isAi: false),
        "jobs" => new JobsScreen(),
        "history" => new HistoryScreen(),
        "settings" => new SettingsScreen(),
        "report" => new ReportScreen(),
        "setup" => new SetUpScreen(),
        "problem" => new ProblemScreen(),
        "loading" => new ProgressRing { Width = 32, Height = 32 },
        _ => new OverviewScreen(),
    };

    private void Follow()
    {
        if (!AppWindow.IsVisible && Host.Content is not null) return; // it catches up when it is shown
        var wanted = Wanted;
        if (!screens.TryGetValue(wanted, out var screen)) screens[wanted] = screen = Make(wanted);
        Heading.Visibility = Ui.When(wanted is not ("setup" or "problem"));
        if (!ReferenceEquals(Host.Content, screen)) Host.Content = screen;
        (screen as IScreen)?.Show();

        var on = monitor.Snapshot.Enabled;
        Power.Visibility = Ui.When(!monitor.IsMissing);
        Power.IsEnabled = monitor.IsReady && !turning;
        if (!turning) Power.IsOn = on;
        Cat.Opacity = on || !monitor.Loaded ? 1 : 0.35;
        Mismatch.Visibility = Ui.When(monitor.OtherVersion is not null && !monitor.CanUpdateCommand);
        Mismatch.Text = $"The heavy command is {monitor.OtherVersion}. Install Heavy again so they match.";
        UpdateCommand.Visibility = Ui.When(monitor.CanUpdateCommand);
        UpdateCommand.IsEnabled = !monitor.SettingUp;
    }

    private bool turning;

    private async void PowerPressed(object sender, RoutedEventArgs e)
    {
        // It also fires when the window loads and when it follows Heavy; only the user makes it differ from Heavy.
        if (turning || !monitor.IsReady || Power.IsOn == monitor.Snapshot.Enabled) return;
        turning = true;
        Power.IsEnabled = false;
        await monitor.Turn(Power.IsOn);
        turning = false;
        Follow();
    }

    private async void UpdateCommandPressed(object sender, RoutedEventArgs e) => await monitor.SetUp();

    public void ShowUpdate(Release? release)
    {
        UpdateNote.Message = release is null ? "" : $"Heavy {release.Version} is available";
        UpdateNote.IsOpen = release is not null;
    }

    private async void SeeUpdate(object sender, RoutedEventArgs e) => await App.Current.CheckForUpdates();

    private void TogglePane(TitleBar sender, object args) => Nav.IsPaneOpen = !Nav.IsPaneOpen;
    private void PaneOpens(NavigationView sender, object args) => Footer.Visibility = Visibility.Visible;
    // The narrow strip has no room for the switch and the cat.
    private void PaneCloses(NavigationView sender, NavigationViewPaneClosingEventArgs args) => Footer.Visibility = Visibility.Collapsed;

    private void NavResized(object sender, SizeChangedEventArgs e)
    {
        Footer.Visibility = Ui.When(Nav.IsPaneOpen);
        Cat.Visibility = Ui.When(e.NewSize.Height >= 560);
    }
}

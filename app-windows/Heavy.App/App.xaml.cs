using Microsoft.UI.Dispatching;
using Microsoft.UI.Xaml;

namespace HeavyApp;

public static class Program
{
    [STAThread]
    public static void Main()
    {
        // One at a time: starting it again shows the window of the one that runs.
        using var only = new Mutex(true, @"Local\com.asherchok.Heavy", out var isFirst);
        if (!isFirst)
        {
            Tray.ShowRunningApp();
            return;
        }
        WinRT.ComWrappersSupport.InitializeComWrappers();
        Application.Start(start =>
        {
            SynchronizationContext.SetSynchronizationContext(new DispatcherQueueSynchronizationContext(DispatcherQueue.GetForCurrentThread()));
            new App();
        });
    }
}

public sealed partial class App : Application
{
    private Tray? tray;
    private Release? newer;
    private bool quitting;

    public static new App Current => (App)Application.Current;
    public Monitor Monitor { get; } = new(Command.Installed, Command.Bundled);
    public MainWindow Window { get; private set; } = null!;
    public Saved Saved { get; private set; } = Saved.Read(Saved.File);

    public App() => InitializeComponent();

    protected override async void OnLaunched(LaunchActivatedEventArgs args)
    {
        Window = new MainWindow();
        tray = new Tray(this);
        Monitor.Changed += tray.Refresh;
        Monitor.Told += text => _ = Dialogs.Tell("Heavy", text);
        Window.Activate();
        _ = KeepCheckingForUpdates();
        await Monitor.AppOpened();
        await Monitor.KeepReading();
    }

    /// <summary>False when the settings couldn't be saved; the user has been told.</summary>
    public bool Save(Saved changed)
    {
        try
        {
            changed.Write(Saved.File);
            Saved = changed;
            return true;
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException)
        {
            _ = Dialogs.Tell("Heavy", $"Couldn’t save this setting: {e.Message}");
            return false;
        }
    }

    /// <summary>The app stays beside the clock when its window closes, so that memory history keeps recording.</summary>
    public void WindowClosed()
    {
        if (Saved.ToldAboutTray) return;
        tray?.Say("Heavy is still here", "It keeps recording memory. To quit, right-click the cat.");
        Save(Saved with { ToldAboutTray = true });
    }

    /// <summary>Heavy itself works without the app, so the user says what should happen to it.</summary>
    public async Task Quit()
    {
        if (quitting) return;
        quitting = true;
        try
        {
            // Nothing to ask when Heavy is off or missing.
            if (Monitor.IsReady && Monitor.Snapshot.Enabled)
            {
                var choice = Saved.WhenQuitting;
                if (choice == QuitChoice.Ask)
                {
                    Window.ShowInFront();
                    if (await Dialogs.AskQuit(Monitor.WaitingCount) is not { } answer) return;
                    choice = answer.Choice;
                    if (answer.Remember) Save(Saved with { WhenQuitting = choice });
                }
                if (choice == QuitChoice.TurnOff && !await Monitor.TurnOffUntilOpened())
                {
                    Window.ShowInFront(); // it says why
                    return;
                }
            }
            tray?.Dispose();
            Exit();
        }
        finally
        {
            quitting = false;
        }
    }

    /// <summary>When the app opens and once a day, unless turned off in Settings. Only says so inside the window.</summary>
    private async Task KeepCheckingForUpdates()
    {
        while (true)
        {
            if (Saved.CheckForUpdates)
            {
                try { Found(await Updates.Check()); } catch (HeavyException) { } // tomorrow again
            }
            await Task.Delay(TimeSpan.FromDays(1));
        }
    }

    private void Found(Release? release)
    {
        newer = release;
        Window.ShowUpdate(release);
    }

    public string UpdateText => newer is { } r ? $"Update to Heavy {r.Version}…" : "Check for updates…";

    /// <summary>The user asked, so this always shows an answer.</summary>
    public async Task CheckForUpdates()
    {
        Window.ShowInFront();
        string title, text;
        Release? found = null;
        try
        {
            found = await Updates.Check();
            Found(found);
            (title, text) = found is null
                ? ("Heavy is up to date", $"You have {Wording.Version}.")
                : ($"Heavy {found.Version} is available", $"You have {Wording.Version}. The download page says what changed and how to update.");
        }
        catch (HeavyException e)
        {
            (title, text) = ("Couldn’t check for updates", e.Message);
        }
        if (found is null) await Dialogs.Tell(title, text);
        else if (await Dialogs.Ask(new(title, text, "Later", "Open the download page"), yesIsDefault: true))
            await Windows.System.Launcher.LaunchUriAsync(new Uri(found.Url));
    }
}

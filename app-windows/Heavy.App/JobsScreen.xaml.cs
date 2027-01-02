using Microsoft.UI.Xaml.Controls;

namespace HeavyApp;

/// <summary>Jobs that run, wait or have ended, and the open Android emulators.</summary>
public sealed partial class JobsScreen : UserControl, IScreen
{
    private readonly Monitor monitor = App.Current.Monitor;
    private readonly Rows<JobRow, JobShown> running, waiting, finished;
    private readonly Rows<EmulatorRow, SimulatorShown> emulators;

    public JobsScreen()
    {
        InitializeComponent();
        running = new(Running, _ => new JobRow());
        waiting = new(Waiting, _ => new JobRow());
        finished = new(Finished, _ => new JobRow());
        emulators = new(Emulators, _ => new EmulatorRow());
    }

    public void Show()
    {
        var s = monitor.Snapshot;
        void Fill(Rows<JobRow, JobShown> rows, TextBlock none, IEnumerable<Job> jobs)
        {
            var shown = JobShown.From(jobs, monitor.SessionNames);
            none.Visibility = Ui.When(shown.Count == 0);
            rows.Show(shown);
        }
        Fill(running, NoneRunning, s.Active.Where(j => !j.IsWaiting));
        Fill(waiting, NoneWaiting, s.Active.Where(j => j.IsWaiting));
        Fill(finished, NoneFinished, s.Recent);
        var open = (s.Simulators ?? []).Select(e => new SimulatorShown(e)).ToList();
        NoneOpen.Visibility = Ui.When(open.Count == 0);
        emulators.Show(open);
    }
}

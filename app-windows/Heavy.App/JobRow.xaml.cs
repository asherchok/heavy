using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;

namespace HeavyApp;

/// <summary>A job, and the buttons for the user's own decisions about it.</summary>
public sealed partial class JobRow : RowControl, IRow<JobShown>
{
    private readonly Monitor monitor = App.Current.Monitor;
    private JobShown? shown;

    public JobRow() => InitializeComponent();

    public bool IsFor(JobShown item) => item.Job.Id == shown?.Job.Id;

    public void Show(JobShown item)
    {
        if (item == shown) return;
        shown = item;
        Say(item.Spoken);
        Icon.Glyph = Ui.Glyph(item.Icon);
        Ui.SetWithTip(NameText, item.Name);
        Ui.SetWithTip(PlaceText, item.Place);
        Ui.SetWithTip(NoteText, item.Note);
        PlaceText.Visibility = Ui.When(item.Place.Length > 0);
        NoteText.Visibility = Ui.When(item.HasNote);
        (StateText.Text, MemoryText.Text, TimeText.Text) = (item.State, item.Memory, item.Time);
        Buttons.Visibility = Ui.When(item.HasButtons);
        ApproveButton.Visibility = Ui.When(item.CanApprove);
        Approved.Visibility = Ui.When(item.IsApproved);
        MoveUpButton.Visibility = Ui.When(item.CanMoveUp);
        CancelButton.Content = item.CancelText;
        foreach (var b in new[] { ApproveButton, MoveUpButton, CancelButton }) AutomationProperties.SetHelpText(b, item.Name);
    }

    /// <summary>In a narrow window the state, memory and time go under the name.</summary>
    private void Resized(object sender, SizeChangedEventArgs e)
    {
        var narrow = e.NewSize.Width < 560;
        Grid.SetRow(Right, narrow ? 1 : 0);
        Grid.SetColumn(Right, narrow ? 1 : 2);
        Grid.SetColumnSpan(Right, narrow ? 2 : 1);
        foreach (var t in new[] { StateText, MemoryText, TimeText }) t.TextAlignment = narrow ? TextAlignment.Left : TextAlignment.Right;
    }

    private async Task Work(Func<Task> action)
    {
        foreach (var b in new[] { ApproveButton, MoveUpButton, CancelButton }) b.IsEnabled = false;
        Working.IsActive = true;
        Working.Visibility = Visibility.Visible;
        await action();
        foreach (var b in new[] { ApproveButton, MoveUpButton, CancelButton }) b.IsEnabled = true;
        Working.IsActive = false;
        Working.Visibility = Visibility.Collapsed;
    }

    private async void MoveUp(object sender, RoutedEventArgs e)
    {
        if (shown?.Job is { } job) await Work(() => monitor.MoveUp(job));
    }

    private async void Approve(object sender, RoutedEventArgs e)
    {
        if (shown?.Job is not { } job || !await Dialogs.Ask(Question.Approve(job, monitor.Snapshot.AvailableMb))) return;
        await Work(() => monitor.Approve(Now(job)));
    }

    private async void Cancel(object sender, RoutedEventArgs e)
    {
        if (shown?.Job is not { } job) return;
        bool wasWaiting;
        do
        {
            if (!await Dialogs.Ask(Question.Cancel(job))) return;
            wasWaiting = job.IsWaiting;
            job = Now(job);
            // It started while the question was open: stopping it can lose work, so that is a new question.
        } while (job.IsWaiting != wasWaiting);
        await Work(() => monitor.Cancel(job));
    }

    /// <summary>The job that was asked about, as it is by now.</summary>
    private Job Now(Job job) => monitor.Snapshot.Active.Find(j => j.Id == job.Id) ?? job;
}

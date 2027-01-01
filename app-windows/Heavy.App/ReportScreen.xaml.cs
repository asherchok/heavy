using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.Windows.Storage.Pickers;
using Windows.ApplicationModel.DataTransfer;

namespace HeavyApp;

/// <summary>Makes a problem report the user can read, edit and save. It never sends anything.</summary>
public sealed partial class ReportScreen : UserControl
{
    public ReportScreen()
    {
        InitializeComponent();
        Time.Time = DateTime.Now.TimeOfDay;
    }

    private void WhenChosen(object sender, SelectionChangedEventArgs e)
    {
        if (Time is not null) Time.Visibility = Ui.When(When.SelectedIndex == 1);
    }

    private void Complain(string? why)
    {
        Problem.Message = why ?? "";
        Problem.IsOpen = why is not null;
    }

    private async void Make(object sender, RoutedEventArgs e)
    {
        MakeButton.IsEnabled = false;
        try
        {
            Report.Text = await App.Current.Monitor.Report(Note.Text, When.SelectedIndex == 1 ? Time.Time : null);
            Result.Visibility = Visibility.Visible;
            MakeButton.Content = "Make it again";
            Say("");
            Complain(null);
        }
        catch (HeavyException problem)
        {
            Complain(problem.Message);
        }
        MakeButton.IsEnabled = true;
    }

    private void Say(string text)
    {
        Done.Text = text;
        if (text.Length > 0) FrameworkElementAutomationPeer.CreatePeerForElement(Done).RaiseAutomationEvent(AutomationEvents.LiveRegionChanged);
    }

    private void Copy(object sender, RoutedEventArgs e)
    {
        var data = new DataPackage();
        data.SetText(Report.Text);
        Clipboard.SetContent(data);
        Say("Copied");
    }

    private async void Save(object sender, RoutedEventArgs e)
    {
        SaveButton.IsEnabled = false;
        try
        {
            var picker = new FileSavePicker(App.Current.Window.AppWindow.Id) { SuggestedFileName = "Heavy report", DefaultFileExtension = ".md" };
            picker.FileTypeChoices.Add("Markdown", [".md"]);
            if (await picker.PickSaveFileAsync() is { } chosen)
            {
                // A text box ends its lines with \r alone.
                await File.WriteAllTextAsync(chosen.Path, Report.Text.ReplaceLineEndings());
                Say("Saved");
                Complain(null);
            }
        }
        catch (Exception problem) when (problem is IOException or UnauthorizedAccessException or System.Runtime.InteropServices.COMException)
        {
            Complain($"Couldn’t save the report: {problem.Message}");
        }
        SaveButton.IsEnabled = true;
    }
}

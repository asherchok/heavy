using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;

namespace HeavyApp;

public sealed partial class EmulatorRow : RowControl, IRow<SimulatorShown>
{
    private SimulatorShown? shown;

    public EmulatorRow() => InitializeComponent();

    public bool IsFor(SimulatorShown item) => item.Simulator.Udid == shown?.Simulator.Udid;

    public void Show(SimulatorShown item)
    {
        if (item == shown) return;
        shown = item;
        Say(item.Spoken);
        Ui.SetWithTip(NameText, item.Name);
        (AboutText.Text, MemoryText.Text) = (item.Text, item.Memory);
        KeepButton.Visibility = Ui.When(item.CanKeep);
        AutomationProperties.SetHelpText(KeepButton, item.Name);
    }

    private async void Keep(object sender, RoutedEventArgs e)
    {
        if (shown is null) return;
        KeepButton.IsEnabled = false;
        await App.Current.Monitor.Keep(shown.Simulator.Udid);
        KeepButton.IsEnabled = true;
    }
}

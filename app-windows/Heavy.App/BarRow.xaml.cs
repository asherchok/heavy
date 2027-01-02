using Microsoft.UI.Xaml;

namespace HeavyApp;

public sealed partial class BarRow : RowControl, IRow<BarShown>
{
    private string id = "";

    public BarRow() => InitializeComponent();

    public bool IsFor(BarShown item) => item.Id == id;

    public void Show(BarShown item)
    {
        id = item.Id;
        Say(item.Spoken);
        Ui.SetWithTip(NameText, item.Name);
        (KindText.Text, MemoryText.Text) = (item.Kind, item.Memory);
        AIBar.Visibility = Ui.When(item.IsAi);
        OtherBar.Visibility = Ui.When(!item.IsAi);
        Used.Width = new(item.Share, GridUnitType.Star);
        Rest.Width = new(1 - item.Share, GridUnitType.Star);
    }
}

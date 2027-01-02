using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace HeavyApp;

/// <summary>Questions and notes over the window. Only one fits at a time, so the next waits for the one before.</summary>
public static class Dialogs
{
    private static readonly SemaphoreSlim One = new(1);

    private static async Task<ContentDialogResult> Show(ContentDialog dialog)
    {
        await One.WaitAsync();
        try
        {
            var root = (FrameworkElement)App.Current.Window.Content;
            if (!root.IsLoaded)
            {
                var loaded = new TaskCompletionSource();
                root.Loaded += (_, _) => loaded.TrySetResult();
                await loaded.Task;
            }
            dialog.XamlRoot = root.XamlRoot;
            dialog.Style = (Style)Application.Current.Resources["DefaultContentDialogStyle"];
            return await dialog.ShowAsync();
        }
        finally
        {
            One.Release();
        }
    }

    private static ContentDialog Make(string title, UIElement content) => new() { Title = title, Content = content };

    private static TextBlock Text(string text) => new() { Text = text, TextWrapping = TextWrapping.Wrap };

    public static Task Tell(string title, string text)
    {
        var dialog = Make(title, Text(text));
        dialog.CloseButtonText = "OK";
        dialog.DefaultButton = ContentDialogButton.Close;
        return Show(dialog);
    }

    /// <summary>Escape means no, and so does Enter unless the question is harmless.</summary>
    public static async Task<bool> Ask(Question question, bool yesIsDefault = false)
    {
        var dialog = Make(question.Title, Text(question.Text));
        dialog.PrimaryButtonText = question.Yes;
        dialog.CloseButtonText = question.No;
        dialog.DefaultButton = yesIsDefault ? ContentDialogButton.Primary : ContentDialogButton.Close;
        return await Show(dialog) == ContentDialogResult.Primary;
    }

    /// <summary>Null means don't quit.</summary>
    public static async Task<(QuitChoice Choice, bool Remember)?> AskQuit(int waiting)
    {
        var question = Question.Quit(waiting);
        var remember = new CheckBox { Content = "Remember my choice" };
        var content = new StackPanel { Spacing = 12 };
        content.Children.Add(Text(question.Text));
        content.Children.Add(remember);
        var dialog = Make(question.Title, content);
        dialog.PrimaryButtonText = question.Yes;
        dialog.SecondaryButtonText = question.No;
        dialog.CloseButtonText = "Cancel";
        dialog.DefaultButton = ContentDialogButton.Primary;
        return await Show(dialog) switch
        {
            ContentDialogResult.Primary => (QuitChoice.KeepOn, remember.IsChecked == true),
            ContentDialogResult.Secondary => (QuitChoice.TurnOff, remember.IsChecked == true),
            _ => null,
        };
    }
}

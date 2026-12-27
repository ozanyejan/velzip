using System.Windows;
using System.Windows.Media;

namespace VelZipGUI;

public enum DialogSeverity
{
    Info,
    Warning,
    Error,
}

public partial class ThemedDialog : Window
{
    public string InputValue => InputBox.Text.Trim();

    public ThemedDialog(
        string title,
        string message,
        DialogSeverity severity = DialogSeverity.Info,
        bool showCancel = false,
        string? okLabel = null,
        string? cancelLabel = null,
        string? initialInput = null,
        int selectLength = -1)
    {
        InitializeComponent();
        NativeChrome.ApplyDarkTitleBar(this);
        Title = title;
        HeaderText.Text = title;
        BodyBox.Text = message;

        OkBtn.Content = okLabel ?? LocalizationService.T("dialog.ok");
        CancelBtn.Content = cancelLabel ?? LocalizationService.T("dialog.cancel");
        CancelBtn.Visibility = showCancel ? Visibility.Visible : Visibility.Collapsed;
        OkBtn.IsCancel = !showCancel;

        if (initialInput != null)
        {
            InputBox.Visibility = Visibility.Visible;
            InputBox.Text = initialInput;
            Loaded += (_, _) =>
            {
                InputBox.Focus();
                if (selectLength >= 0 && selectLength <= InputBox.Text.Length)
                    InputBox.Select(0, selectLength);
                else
                    InputBox.SelectAll();
            };
        }

        switch (severity)
        {
            case DialogSeverity.Warning:
                IconGlyph.Text = "\uE7BA";
                IconGlyph.Foreground = new SolidColorBrush(Color.FromRgb(0xD9, 0x77, 0x06));
                break;
            case DialogSeverity.Error:
                IconGlyph.Text = "\uEA39";
                IconGlyph.Foreground = new SolidColorBrush(Color.FromRgb(0xDC, 0x4C, 0x4C));
                break;
            default:
                IconGlyph.Text = "\uE946";
                IconGlyph.Foreground = new SolidColorBrush(Color.FromRgb(0xA6, 0xA6, 0xA6));
                break;
        }
    }

    private void Ok_Click(object sender, RoutedEventArgs e) => DialogResult = true;
    private void Cancel_Click(object sender, RoutedEventArgs e) => DialogResult = false;

    public static void ShowInfo(Window? owner, string title, string message)
        => ShowModal(owner, new ThemedDialog(title, message, DialogSeverity.Info));

    public static void ShowWarning(Window? owner, string title, string message)
        => ShowModal(owner, new ThemedDialog(title, message, DialogSeverity.Warning));

    public static void ShowError(Window? owner, string title, string message)
        => ShowModal(owner, new ThemedDialog(title, message, DialogSeverity.Error));

    public static bool ShowConfirm(Window? owner, string title, string message)
    {
        var dlg = new ThemedDialog(
            title,
            message,
            DialogSeverity.Warning,
            showCancel: true,
            okLabel: LocalizationService.T("dialog.yes"),
            cancelLabel: LocalizationService.T("dialog.no"));
        return ShowModal(owner, dlg) == true;
    }

    public static string? ShowPrompt(Window? owner, string title, string message, string initialValue = "", int selectLength = -1)
    {
        var dlg = new ThemedDialog(
            title,
            message,
            DialogSeverity.Info,
            showCancel: true,
            okLabel: LocalizationService.T("dialog.ok"),
            cancelLabel: LocalizationService.T("dialog.cancel"),
            initialInput: initialValue,
            selectLength: selectLength);
        return ShowModal(owner, dlg) == true ? dlg.InputValue : null;
    }

    private static bool? ShowModal(Window? owner, ThemedDialog dlg)
    {
        if (owner != null && owner.IsLoaded)
            dlg.Owner = owner;
        else
            dlg.WindowStartupLocation = WindowStartupLocation.CenterScreen;
        return dlg.ShowDialog();
    }
}

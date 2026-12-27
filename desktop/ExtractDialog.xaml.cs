using System.IO;
using System.Windows;
using Microsoft.Win32;

namespace VelZipGUI;

public partial class ExtractDialog : Window
{
    public string DestinationDir => DestPathBox.Text.Trim();
    public bool Overwrite => OverwriteCheck.IsChecked == true;
    public bool FlatExtract => FlatCheck.IsChecked == true;
    public bool OpenAfterExtract => OpenAfterCheck.IsChecked == true;

    public ExtractDialog(string archivePath, string defaultDestDir)
    {
        InitializeComponent();
        NativeChrome.ApplyDarkTitleBar(this);
        ArchiveNameLabel.Text = archivePath;
        DestPathBox.Text = defaultDestDir;
    }

    private void Browse_Click(object sender, RoutedEventArgs e)
    {
        string initial = DestPathBox.Text.Trim();
        if (!Directory.Exists(initial))
        {
            string? parent = Path.GetDirectoryName(initial);
            initial = !string.IsNullOrEmpty(parent) && Directory.Exists(parent)
                ? parent
                : Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
        }
        var dlg = new OpenFolderDialog
        {
            Title = LocalizationService.T("picker.dest_folder"),
            InitialDirectory = initial,
        };
        if (dlg.ShowDialog(this) == true)
            DestPathBox.Text = dlg.FolderName;
    }

    private void Ok_Click(object sender, RoutedEventArgs e)
    {
        if (string.IsNullOrWhiteSpace(DestinationDir))
        {
            ThemedDialog.ShowWarning(
                this,
                LocalizationService.T("dialog.archive.missing_title"),
                LocalizationService.T("dialog.extract.missing_dest"));
            return;
        }
        DialogResult = true;
    }

    private void Cancel_Click(object sender, RoutedEventArgs e) => DialogResult = false;
}

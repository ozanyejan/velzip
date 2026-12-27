using System.IO;
using System.Windows;
using System.Windows.Controls;
using Microsoft.Win32;

namespace VelZipGUI;

public partial class ArchiveDialog : Window
{
    public List<string> InputPaths { get; } = new();
    public string OutputArchivePath => ArchivePathBox.Text.Trim();
    public string SelectedExtension => (FormatCombo.SelectedItem as ComboBoxItem)?.Tag?.ToString() ?? ".vzip";
    public string SelectedThreads => (ThreadsCombo.SelectedItem as ComboBoxItem)?.Tag?.ToString() ?? "auto";
    public bool SolidMode => SolidCheck.IsChecked == true;
    public bool SmartStore => SmartStoreCheck.IsChecked == true;
    public bool EnablePreprocess => PreprocCheck.IsChecked == true;

    public List<string> Excludes => ExcludesBox.Text
        .Split(new[] { ';', ',' }, StringSplitOptions.RemoveEmptyEntries)
        .Select(s => s.Trim())
        .Where(s => s.Length > 0)
        .ToList();

    private bool _isInitializing = true;
    private readonly bool _isConvertMode;

    public ArchiveDialog(string defaultOutputPath, string subtitle, List<string>? initialInputs = null, bool isConvertMode = false)
    {
        InitializeComponent();
        NativeChrome.ApplyDarkTitleBar(this);

        _isConvertMode = isConvertMode;
        if (initialInputs != null)
            InputPaths.AddRange(initialInputs);

        PopulateFormats();
        PopulateThreads();

        ArchivePathBox.Text = defaultOutputPath;
        SubtitleLabel.Text = subtitle;

        string low = defaultOutputPath.ToLowerInvariant();
        foreach (ComboBoxItem item in FormatCombo.Items)
        {
            string tag = item.Tag?.ToString() ?? "";
            if (low.EndsWith(tag, StringComparison.Ordinal))
            {
                FormatCombo.SelectedItem = item;
                break;
            }
        }
        if (FormatCombo.SelectedIndex < 0 && FormatCombo.Items.Count > 0)
            FormatCombo.SelectedIndex = 0;

        if (isConvertMode)
        {
            Title = LocalizationService.T("dialog.archive.convert_title");
            TitleLabel.Text = LocalizationService.T("dialog.archive.convert_title");
            OkBtn.Content = LocalizationService.T("dialog.archive.convert_btn");
            SourceCard.Visibility = Visibility.Collapsed;
            ExcludePanel.Visibility = Visibility.Collapsed;
        }
        else
        {
            RefreshSourcesSummary();
        }

        _isInitializing = false;
        UpdateVelZipPanelState();
    }

    private void PopulateFormats()
    {
        FormatCombo.Items.Clear();
        var allowed = VelZipBackend.Capabilities.CreateExtensions;
        var ordered = new (string Ext, string Key)[]
        {
            (".vzip", "fmt.vzip"),
            (".zip", "fmt.zip"),
            (".7z", "fmt.7z"),
            (".rar", "fmt.rar"),
            (".tar.zst", "fmt.tar.zst"),
            (".tar.xz", "fmt.tar.xz"),
            (".tar.gz", "fmt.tar.gz"),
            (".tar.bz2", "fmt.tar.bz2"),
            (".tar", "fmt.tar"),
        };

        foreach (var (ext, key) in ordered)
        {
            if (allowed.Contains(ext, StringComparer.OrdinalIgnoreCase))
            {
                FormatCombo.Items.Add(new ComboBoxItem
                {
                    Tag = ext,
                    Content = LocalizationService.T(key),
                });
            }
        }
    }

    private void PopulateThreads()
    {
        ThreadsCombo.Items.Clear();
        int maxCores = Math.Max(1, Environment.ProcessorCount);
        ThreadsCombo.Items.Add(new ComboBoxItem
        {
            Tag = "auto",
            Content = LocalizationService.F("dialog.archive.threads_auto", maxCores),
            IsSelected = true,
        });

        var steps = new SortedSet<int> { 1 };
        for (int c = 2; c < maxCores; c *= 2)
            steps.Add(c);
        if (maxCores > 1)
            steps.Add(maxCores);

        foreach (int c in steps)
        {
            ThreadsCombo.Items.Add(new ComboBoxItem
            {
                Tag = c.ToString(),
                Content = LocalizationService.F("dialog.archive.threads_n", c),
            });
        }
        ThreadsCombo.SelectedIndex = 0;
    }

    private void RefreshSourcesSummary()
    {
        if (InputPaths.Count == 0)
        {
            SourcesSummary.Text = LocalizationService.T("dialog.archive.no_items");
        }
        else if (InputPaths.Count == 1)
        {
            SourcesSummary.Text = LocalizationService.F(
                "dialog.archive.one_item",
                Path.GetFileName(InputPaths[0].TrimEnd('\\', '/')));
        }
        else
        {
            var names = InputPaths.Take(3).Select(p => Path.GetFileName(p.TrimEnd('\\', '/')));
            string extra = InputPaths.Count > 3 ? $" (+{InputPaths.Count - 3})" : "";
            SourcesSummary.Text = LocalizationService.F(
                "dialog.archive.multi_items",
                InputPaths.Count,
                string.Join(", ", names) + extra);
        }
    }

    private void AddMoreFiles_Click(object sender, RoutedEventArgs e)
    {
        var dlg = new OpenFileDialog
        {
            Title = LocalizationService.T("picker.add_files"),
            InitialDirectory = ResolveSafeDirectory(ArchivePathBox.Text),
            Multiselect = true,
        };
        if (dlg.ShowDialog(this) == true)
        {
            foreach (var f in dlg.FileNames)
            {
                if (!InputPaths.Contains(f, StringComparer.OrdinalIgnoreCase))
                    InputPaths.Add(f);
            }
            RefreshSourcesSummary();
        }
    }

    private void AddMoreFolder_Click(object sender, RoutedEventArgs e)
    {
        var dlg = new OpenFolderDialog
        {
            Title = LocalizationService.T("picker.add_folder"),
            InitialDirectory = ResolveSafeDirectory(ArchivePathBox.Text),
        };
        if (dlg.ShowDialog(this) == true)
        {
            if (!InputPaths.Contains(dlg.FolderName, StringComparer.OrdinalIgnoreCase))
                InputPaths.Add(dlg.FolderName);
            RefreshSourcesSummary();
        }
    }

    private void FormatCombo_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_isInitializing) return;
        string ext = SelectedExtension;
        string cur = ArchivePathBox.Text.Trim();
        if (!string.IsNullOrEmpty(cur))
        {
            ArchivePathBox.Text = VelZipBackend.StripArchiveExtension(cur) + ext;
        }
        UpdateVelZipPanelState();
    }

    private void UpdateVelZipPanelState()
    {
        if (VelZipOptionsCard == null) return;
        bool isVzip = SelectedExtension == ".vzip";
        VelZipOptionsCard.IsEnabled = isVzip;
        VelZipOptionsCard.Opacity = isVzip ? 1.0 : 0.42;
    }

    private static string ResolveSafeDirectory(string path)
    {
        string? dir = Path.GetDirectoryName(path);
        return !string.IsNullOrEmpty(dir) && Directory.Exists(dir)
            ? dir
            : Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
    }

    private string BuildSaveFilter()
    {
        var parts = new List<string>();
        foreach (ComboBoxItem item in FormatCombo.Items)
        {
            string ext = item.Tag?.ToString() ?? "";
            if (string.IsNullOrEmpty(ext)) continue;
            string label = ext.TrimStart('.').ToUpperInvariant();
            parts.Add($"{label} (*{ext})|*{ext}");
        }
        return parts.Count > 0 ? string.Join("|", parts) : "VelZip (*.vzip)|*.vzip";
    }

    private void Browse_Click(object sender, RoutedEventArgs e)
    {
        var dlg = new SaveFileDialog
        {
            Title = LocalizationService.T("picker.save_archive"),
            FileName = Path.GetFileName(ArchivePathBox.Text),
            InitialDirectory = ResolveSafeDirectory(ArchivePathBox.Text),
            Filter = BuildSaveFilter(),
        };
        if (dlg.ShowDialog(this) == true)
        {
            ArchivePathBox.Text = dlg.FileName;
            string low = dlg.FileName.ToLowerInvariant();
            foreach (ComboBoxItem item in FormatCombo.Items)
            {
                string tag = item.Tag?.ToString() ?? "";
                if (low.EndsWith(tag, StringComparison.Ordinal))
                {
                    _isInitializing = true;
                    FormatCombo.SelectedItem = item;
                    _isInitializing = false;
                    UpdateVelZipPanelState();
                    break;
                }
            }
        }
    }

    private void Ok_Click(object sender, RoutedEventArgs e)
    {
        if (!_isConvertMode && InputPaths.Count == 0)
        {
            ThemedDialog.ShowWarning(
                this,
                LocalizationService.T("dialog.archive.missing_title"),
                LocalizationService.T("dialog.archive.missing_input"));
            return;
        }
        if (string.IsNullOrWhiteSpace(OutputArchivePath))
        {
            ThemedDialog.ShowWarning(
                this,
                LocalizationService.T("dialog.archive.missing_title"),
                LocalizationService.T("dialog.archive.missing_output"));
            return;
        }
        DialogResult = true;
    }

    private void Cancel_Click(object sender, RoutedEventArgs e) => DialogResult = false;
}

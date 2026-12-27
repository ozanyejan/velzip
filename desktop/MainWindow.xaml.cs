using System.Collections.ObjectModel;
using System.Collections.Specialized;
using System.ComponentModel;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.IO.Compression;
using System.Security.Cryptography;
using System.Text;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Threading;
using Microsoft.Win32;

namespace VelZipGUI;

public sealed class BrowserRow : INotifyPropertyChanged
{
    public string IconGlyph { get; set; } = "\uE8A5";
    public Brush IconBrush { get; set; } = Brushes.Gray;
    public string Name { get; set; } = "";
    public string FullPath { get; set; } = "";
    public bool IsDir { get; set; }
    public bool IsArchive { get; set; }
    public bool IsParentLink { get; set; }
    public bool IsHidden { get; set; }
    public ulong RawSize { get; set; }
    public string SizeDisplay { get; set; } = "";
    public string TypeOrMethod { get; set; } = "";
    public string HashOrStatus { get; set; } = "";
    public string ModifiedDisplay { get; set; } = "";

    private bool _isCut;
    public bool IsCut
    {
        get => _isCut;
        set
        {
            if (_isCut == value) return;
            _isCut = value;
            PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(nameof(IsCut)));
            PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(nameof(RowOpacity)));
        }
    }

    public double RowOpacity => IsCut || IsHidden ? 0.52 : 1.0;

    public event PropertyChangedEventHandler? PropertyChanged;
}

public enum StatusTone
{
    Neutral,
    Success,
    Warning,
    Error,
}

public sealed class BulkObservableCollection<T> : ObservableCollection<T>
{
    public void ReplaceAll(IEnumerable<T> items)
    {
        CheckReentrancy();
        Items.Clear();
        foreach (var item in items)
            Items.Add(item);
        OnPropertyChanged(new PropertyChangedEventArgs(nameof(Count)));
        OnPropertyChanged(new PropertyChangedEventArgs("Item[]"));
        OnCollectionChanged(new NotifyCollectionChangedEventArgs(NotifyCollectionChangedAction.Reset));
    }
}

public partial class MainWindow : Window
{
    private readonly BulkObservableCollection<BrowserRow> _visibleRows = new();
    private List<BrowserRow> _allRows = new();

    private static readonly Brush _dirIconBrush = CreateFrozenBrush(0xD9, 0x9B, 0x4E);
    private static readonly Brush _archiveIconBrush = CreateFrozenBrush(0xD9, 0x77, 0x06);
    private static readonly Brush _fileIconBrush = CreateFrozenBrush(0x8C, 0x8C, 0x8C);
    private static readonly Brush _okBrush = CreateFrozenBrush(0x6B, 0xBF, 0x8A);
    private static readonly Brush _warnBrush = CreateFrozenBrush(0xD9, 0x77, 0x06);
    private static readonly Brush _errBrush = CreateFrozenBrush(0xDC, 0x4C, 0x4C);
    private static readonly Brush _dropHighlightBrush = CreateFrozenBrush(0x3D, 0x2F, 0x1B);

    private static Brush CreateFrozenBrush(byte r, byte g, byte b)
    {
        var br = new SolidColorBrush(Color.FromRgb(r, g, b));
        br.Freeze();
        return br;
    }

    private sealed record CachedDrive(string Glyph, string VolumeLabel, string Name, string RootPath, long FreeBytes, long TotalBytes);

    private readonly Stack<string> _backHistory = new();
    private readonly Stack<string> _forwardHistory = new();
    private readonly Dictionary<string, string> _lastSelectedByFolder = new(StringComparer.OrdinalIgnoreCase);
    private readonly HashSet<string> _cutPaths = new(StringComparer.OrdinalIgnoreCase);
    private readonly HashSet<string> _previewTempDirs = new(StringComparer.OrdinalIgnoreCase);
    private readonly string _previewSessionId = Guid.NewGuid().ToString("N")[..10];
    private List<CachedDrive> _cachedDrives = new();

    private readonly DispatcherTimer _statusTimer = new();
    private readonly DispatcherTimer _fsDebounceTimer = new();
    private readonly DispatcherTimer _searchDebounceTimer = new();
    private readonly CancellationTokenSource _windowCts = new();
    private CancellationTokenSource? _inspectCts;
    private CancellationTokenSource? _loadCts;
    private FileSystemWatcher? _watcher;
    private bool _isClosed = false;
    private bool _suppressSelectionChanged = false;
    private bool _suppressSearchChanged = false;

    private AppSettings _settings = new();
    private string _currentFolder = "";
    private string? _openArchivePath = null;
    private ArchiveInfoModel? _openArchiveInfo = null;
    private Dictionary<string, (List<string> Dirs, List<ArchiveEntryModel> Files)> _archiveIndex = new(StringComparer.Ordinal);
    private string _archiveSubDir = "";

    private string? _inspectedArchivePath = null;
    private ArchiveInfoModel? _inspectedArchiveInfo = null;
    private string? _inspectedIntegrity = null;
    private bool? _inspectedIntegrityOk = null;
    private string? _inspectedFilePath = null;
    private string _inspectedSha256 = "";
    private CancellationTokenSource? _hashCts;

    private string? _statusActionTarget = null;
    private string? _statusErrorDetail = null;
    private bool _statusTransientActive = false;

    private string _sortColumn = "Name";
    private ListSortDirection _sortDirection = ListSortDirection.Ascending;

    private string _typeAheadBuffer = "";
    private long _typeAheadLastTick = 0;

    private Point _dragStartPoint;
    private bool _dragCandidate = false;
    private bool _isInternalDrag = false;
    private DataGridRow? _dragHoveredRow = null;

    private CancellationTokenSource? _opCts;
    private bool _isBusy = false;

    public MainWindow(string? initialPath = null, string? initialAction = null)
    {
        InitializeComponent();
        NativeChrome.ApplyDarkTitleBar(this);
        FileGrid.ItemsSource = _visibleRows;

        _settings = AppSettings.Load();
        MenuShowHidden.IsChecked = _settings.ShowHiddenFiles;

        _statusTimer.Interval = TimeSpan.FromSeconds(6);
        _statusTimer.Tick += (_, _) =>
        {
            _statusTimer.Stop();
            ClearTransientStatus();
        };

        _fsDebounceTimer.Interval = TimeSpan.FromMilliseconds(250);
        _fsDebounceTimer.Tick += (_, _) =>
        {
            _fsDebounceTimer.Stop();
            if (!_isClosed && !_isBusy && _openArchivePath == null && Directory.Exists(_currentFolder))
                QuietRefreshCurrentFolder();
        };

        _searchDebounceTimer.Interval = TimeSpan.FromMilliseconds(150);
        _searchDebounceTimer.Tick += (_, _) =>
        {
            _searchDebounceTimer.Stop();
            if (!_isClosed)
                ApplyFilterAndSort();
        };

        Closed += OnWindowClosed;
        LocalizationService.Current.LanguageChanged += OnLanguageChangedHandler;
        BuildLanguageMenu();
        BuildSidebar();
        _ = Task.Run(SweepStalePreviewDirs);

        Loaded += async (_, _) =>
        {
            await Task.WhenAll(
                VelZipBackend.LoadCapabilitiesAsync(_windowCts.Token),
                RefreshDrivesAsync(_windowCts.Token));
            if (!_isClosed && _openArchivePath == null && Directory.Exists(_currentFolder))
                QuietRefreshCurrentFolder();

            if (!_isClosed && !string.IsNullOrWhiteSpace(initialAction) && !string.IsNullOrWhiteSpace(initialPath))
            {
                string fullTarget = Path.GetFullPath(initialPath);
                if (initialAction == "--add" && (File.Exists(fullTarget) || Directory.Exists(fullTarget)))
                {
                    await ShowAddDialogAndRunAsync(new List<string> { fullTarget });
                }
                else if (initialAction == "--extract" && File.Exists(fullTarget) && VelZipBackend.IsArchiveFile(fullTarget))
                {
                    string defDest = Path.Combine(
                        Path.GetDirectoryName(fullTarget) ?? _currentFolder,
                        Path.GetFileName(VelZipBackend.StripArchiveExtension(fullTarget)));
                    var dlg = new ExtractDialog(fullTarget, defDest) { Owner = this };
                    if (dlg.ShowDialog() == true)
                    {
                        var args = new List<string> { dlg.FlatExtract ? "e" : "x", "-o", dlg.DestinationDir };
                        if (dlg.Overwrite) args.Add("-y");
                        args.Add("--progress-json");
                        args.Add("--");
                        args.Add(fullTarget);
                        var res = await RunCliOpAsync(args, LocalizationService.F("status.extracting", Path.GetFileName(fullTarget)));
                        if (res is { Success: true })
                        {
                            ShowStatusFeedback(
                                LocalizationService.F("status.extracted", dlg.DestinationDir),
                                StatusTone.Success,
                                LocalizationService.T("status.action.open_folder"),
                                dlg.DestinationDir);
                            if (dlg.OpenAfterExtract && Directory.Exists(dlg.DestinationDir))
                                LoadFolder(dlg.DestinationDir);
                        }
                    }
                }
            }
        };

        string startDir = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
        if (!Directory.Exists(startDir))
            startDir = Environment.GetFolderPath(Environment.SpecialFolder.Desktop);

        if (!string.IsNullOrWhiteSpace(initialAction) && !string.IsNullOrWhiteSpace(initialPath))
        {
            string fullTarget = Path.GetFullPath(initialPath);
            string parentDir = Path.GetDirectoryName(fullTarget) ?? startDir;
            LoadFolder(Directory.Exists(parentDir) ? parentDir : startDir, recordHistory: false, selectTargetPath: fullTarget);
        }
        else if (!string.IsNullOrWhiteSpace(initialPath) && File.Exists(initialPath) && VelZipBackend.IsArchiveFile(initialPath))
        {
            _currentFolder = Path.GetDirectoryName(Path.GetFullPath(initialPath)) ?? startDir;
            _ = OpenArchiveAsync(Path.GetFullPath(initialPath));
        }
        else if (!string.IsNullOrWhiteSpace(initialPath) && Directory.Exists(initialPath))
        {
            LoadFolder(Path.GetFullPath(initialPath), recordHistory: false);
        }
        else
        {
            LoadFolder(startDir, recordHistory: false);
        }
    }

    private void OnLanguageChangedHandler(object? sender, EventArgs e) => OnLanguageChanged();

    private void OnWindowClosed(object? sender, EventArgs e)
    {
        _isClosed = true;
        _statusTimer.Stop();
        _fsDebounceTimer.Stop();
        _searchDebounceTimer.Stop();
        LocalizationService.Current.LanguageChanged -= OnLanguageChangedHandler;
        DisposeWatcher();
        _windowCts.Cancel();
        _windowCts.Dispose();
        _inspectCts?.Cancel();
        _inspectCts?.Dispose();
        _loadCts?.Cancel();
        _loadCts?.Dispose();
        _hashCts?.Cancel();
        _hashCts?.Dispose();
        _opCts?.Cancel();
        foreach (string dir in _previewTempDirs)
        {
            try { if (Directory.Exists(dir)) Directory.Delete(dir, recursive: true); } catch { }
        }
    }

    private static void SweepStalePreviewDirs()
    {
        try
        {
            string root = Path.Combine(Path.GetTempPath(), "VelZip", "preview");
            if (!Directory.Exists(root)) return;
            DateTime cutoff = DateTime.UtcNow.AddHours(-24);
            foreach (string dir in Directory.EnumerateDirectories(root))
            {
                if (Directory.GetLastWriteTimeUtc(dir) < cutoff)
                {
                    try { Directory.Delete(dir, recursive: true); } catch { }
                }
            }
        }
        catch
        {
        }
    }

    private void OnLanguageChanged()
    {
        BuildLanguageMenu();
        BuildSidebar();
        if (_openArchivePath != null && _openArchiveInfo != null)
            RenderArchiveVirtualDir();
        else if (Directory.Exists(_currentFolder))
            QuietRefreshCurrentFolder();

        if (InspectorPanel.Visibility == Visibility.Visible)
        {
            if (_inspectedArchivePath != null && _inspectedArchiveInfo != null)
                PopulateArchiveInspector(_inspectedArchivePath, _inspectedArchiveInfo, _inspectedIntegrity, _inspectedIntegrityOk);
            else if (_inspectedFilePath != null && File.Exists(_inspectedFilePath))
                ShowFileInspector(_inspectedFilePath);
        }
    }

    private void BuildLanguageMenu()
    {
        LanguageMenu.Items.Clear();
        string selected = LocalizationService.Current.SelectedSetting;

        var autoItem = new MenuItem
        {
            Header = LocalizationService.T("menu.options.language.auto"),
            IsCheckable = true,
            IsChecked = selected.Equals("auto", StringComparison.OrdinalIgnoreCase),
        };
        autoItem.Click += (_, _) => LocalizationService.Current.SetLanguage("auto");
        LanguageMenu.Items.Add(autoItem);
        LanguageMenu.Items.Add(new Separator());

        foreach (var opt in LocalizationService.SupportedLanguages)
        {
            string code = opt.Code;
            var item = new MenuItem
            {
                Header = opt.NativeName,
                IsCheckable = true,
                IsChecked = selected.Equals(code, StringComparison.OrdinalIgnoreCase),
            };
            item.Click += (_, _) => LocalizationService.Current.SetLanguage(code);
            LanguageMenu.Items.Add(item);
        }
    }

    private Button MakeNavButton(string glyph, string label, string targetPath, string? tooltip = null)
    {
        var icon = new TextBlock
        {
            Text = glyph,
            FontFamily = (FontFamily)FindResource("IconFont"),
            FontSize = 13,
            Foreground = (Brush)FindResource("TextSecondary"),
            VerticalAlignment = VerticalAlignment.Center,
            Margin = new Thickness(0, 0, 8, 0),
        };
        var txt = new TextBlock
        {
            Text = label,
            VerticalAlignment = VerticalAlignment.Center,
            TextTrimming = TextTrimming.CharacterEllipsis,
        };
        var sp = new StackPanel { Orientation = Orientation.Horizontal };
        sp.Children.Add(icon);
        sp.Children.Add(txt);

        bool isActive = _openArchivePath == null &&
            string.Equals(
                _currentFolder.TrimEnd('\\'),
                targetPath.TrimEnd('\\'),
                StringComparison.OrdinalIgnoreCase);

        var btn = new Button
        {
            Content = sp,
            Style = (Style)FindResource(isActive ? "ActiveNavBtn" : "NavBtn"),
            Tag = targetPath,
            ToolTip = tooltip ?? targetPath,
        };
        btn.Click += (_, _) => LoadFolder(targetPath);
        return btn;
    }

    private async Task RefreshDrivesAsync(CancellationToken ct)
    {
        try
        {
            var list = await Task.Run(() =>
            {
                var res = new List<CachedDrive>();
                foreach (var drive in DriveInfo.GetDrives())
                {
                    ct.ThrowIfCancellationRequested();
                    try
                    {
                        if (!drive.IsReady) continue;
                        string glyph = drive.DriveType switch
                        {
                            DriveType.Removable => "\uE88E",
                            DriveType.Network => "\uE8CE",
                            DriveType.CDRom => "\uE958",
                            _ => "\uEDA2",
                        };
                        res.Add(new CachedDrive(
                            glyph,
                            drive.VolumeLabel,
                            drive.Name,
                            drive.RootDirectory.FullName,
                            drive.AvailableFreeSpace,
                            drive.TotalSize));
                    }
                    catch
                    {
                    }
                }
                return res;
            }, ct);
            if (_isClosed || ct.IsCancellationRequested) return;
            _cachedDrives = list;
            BuildSidebar();
        }
        catch
        {
        }
    }

    private void BuildSidebar()
    {
        QuickLinksPanel.Children.Clear();
        var links = new List<(string Glyph, string Label, string? Path)>
        {
            ("\uE80F", LocalizationService.T("sidebar.home"), Environment.GetFolderPath(Environment.SpecialFolder.UserProfile)),
            ("\uE7F4", LocalizationService.T("sidebar.desktop"), Environment.GetFolderPath(Environment.SpecialFolder.Desktop)),
            ("\uE8A5", LocalizationService.T("sidebar.documents"), Environment.GetFolderPath(Environment.SpecialFolder.MyDocuments)),
            ("\uE896", LocalizationService.T("sidebar.downloads"), ShellFolders.GetDownloadsPath()),
            ("\uE91B", LocalizationService.T("sidebar.pictures"), Environment.GetFolderPath(Environment.SpecialFolder.MyPictures)),
        };

        var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        foreach (var (glyph, label, path) in links)
        {
            if (string.IsNullOrWhiteSpace(path) || !Directory.Exists(path)) continue;
            string full = Path.GetFullPath(path);
            if (!seen.Add(full)) continue;
            QuickLinksPanel.Children.Add(MakeNavButton(glyph, label, full));
        }

        DrivesPanel.Children.Clear();
        foreach (var drive in _cachedDrives)
        {
            string vol = string.IsNullOrWhiteSpace(drive.VolumeLabel)
                ? LocalizationService.T("sidebar.local_disk")
                : drive.VolumeLabel;
            string label = $"{vol} ({drive.Name.TrimEnd('\\')})";
            string tip = $"{drive.Name} — {VelZipBackend.FormatBytes((ulong)Math.Max(0, drive.FreeBytes))} / {VelZipBackend.FormatBytes((ulong)Math.Max(0, drive.TotalBytes))}";
            DrivesPanel.Children.Add(MakeNavButton(drive.Glyph, label, drive.RootPath, tip));
        }
    }

    private void UpdateBreadcrumbs()
    {
        BreadcrumbPanel.Children.Clear();
        var btnStyle = (Style)FindResource("BreadcrumbBtn");
        var iconFont = (FontFamily)FindResource("IconFont");
        var muted = (Brush)FindResource("TextMuted");

        void AddChevron()
        {
            BreadcrumbPanel.Children.Add(new TextBlock
            {
                Text = "\uE76C",
                FontFamily = iconFont,
                FontSize = 8.5,
                Foreground = muted,
                VerticalAlignment = VerticalAlignment.Center,
                Margin = new Thickness(1, 1, 1, 0),
                IsHitTestVisible = false,
            });
        }

        string baseFolder = _openArchivePath != null
            ? (Path.GetDirectoryName(_openArchivePath) ?? _currentFolder)
            : _currentFolder;

        var segments = new List<(string Label, string FullPath)>();
        if (!string.IsNullOrWhiteSpace(baseFolder))
        {
            string? root = Path.GetPathRoot(baseFolder);
            if (!string.IsNullOrEmpty(root))
            {
                segments.Add((root.TrimEnd('\\'), root));
                string rel = baseFolder.Substring(root.Length).Trim('\\');
                if (!string.IsNullOrEmpty(rel))
                {
                    string acc = root;
                    foreach (string part in rel.Split('\\', StringSplitOptions.RemoveEmptyEntries))
                    {
                        acc = Path.Combine(acc, part);
                        segments.Add((part, acc));
                    }
                }
            }
        }

        for (int i = 0; i < segments.Count; i++)
        {
            if (i > 0) AddChevron();
            string target = segments[i].FullPath;
            var btn = new Button
            {
                Content = segments[i].Label,
                Style = btnStyle,
            };
            btn.Click += (_, _) => LoadFolder(target);
            BreadcrumbPanel.Children.Add(btn);
        }

        if (_openArchivePath != null)
        {
            if (segments.Count > 0) AddChevron();
            var archBtn = new Button
            {
                Content = Path.GetFileName(_openArchivePath),
                Style = btnStyle,
                Foreground = (Brush)FindResource("AccentSoftText"),
            };
            archBtn.Click += (_, _) =>
            {
                _archiveSubDir = "";
                RenderArchiveVirtualDir();
            };
            BreadcrumbPanel.Children.Add(archBtn);

            if (!string.IsNullOrEmpty(_archiveSubDir))
            {
                string acc = "";
                foreach (string part in _archiveSubDir.Split('/', StringSplitOptions.RemoveEmptyEntries))
                {
                    AddChevron();
                    acc = string.IsNullOrEmpty(acc) ? part : $"{acc}/{part}";
                    string targetSub = acc;
                    var subBtn = new Button { Content = part, Style = btnStyle };
                    subBtn.Click += (_, _) =>
                    {
                        _archiveSubDir = targetSub;
                        RenderArchiveVirtualDir();
                    };
                    BreadcrumbPanel.Children.Add(subBtn);
                }
            }
        }

        Dispatcher.BeginInvoke(DispatcherPriority.Loaded, () => BreadcrumbScroll.ScrollToRightEnd());
    }

    private void BreadcrumbBorder_PreviewMouseLeftButtonDown(object sender, MouseButtonEventArgs e)
    {
        if (FindAncestor<Button>(e.OriginalSource as DependencyObject) != null) return;
        EnterAddressEditMode();
        e.Handled = true;
    }

    private void EnterAddressEditMode()
    {
        BreadcrumbBorder.Visibility = Visibility.Collapsed;
        AddressBox.ClearValue(Control.BorderBrushProperty);
        AddressBox.Visibility = Visibility.Visible;
        AddressBox.Text = _openArchivePath ?? _currentFolder;
        AddressBox.Focus();
        AddressBox.SelectAll();
    }

    private void ExitAddressEditMode()
    {
        AddressBox.ClearValue(Control.BorderBrushProperty);
        AddressBox.Visibility = Visibility.Collapsed;
        BreadcrumbBorder.Visibility = Visibility.Visible;
    }

    private void AddressBox_TextChanged(object sender, TextChangedEventArgs e)
    {
        AddressBox.ClearValue(Control.BorderBrushProperty);
    }

    private void AddressBox_LostKeyboardFocus(object sender, KeyboardFocusChangedEventArgs e)
    {
        ExitAddressEditMode();
    }

    private void ShowStatusFeedback(
        string text,
        StatusTone tone,
        string? actionLabel = null,
        string? actionTarget = null,
        string? errorDetail = null)
    {
        _statusTimer.Stop();
        _statusTransientActive = true;
        _statusActionTarget = actionTarget;
        _statusErrorDetail = errorDetail;

        StatusText.Text = text;
        StatusDot.Visibility = Visibility.Visible;
        StatusDot.Fill = tone switch
        {
            StatusTone.Success => _okBrush,
            StatusTone.Warning => _warnBrush,
            StatusTone.Error => _errBrush,
            _ => (Brush)FindResource("TextMuted"),
        };
        StatusText.Foreground = tone == StatusTone.Error
            ? _errBrush
            : (Brush)FindResource("TextPrimary");

        if (!string.IsNullOrEmpty(actionLabel) && (!string.IsNullOrEmpty(actionTarget) || !string.IsNullOrEmpty(errorDetail)))
        {
            StatusActionBtn.Content = actionLabel;
            StatusActionBtn.Visibility = Visibility.Visible;
        }
        else
        {
            StatusActionBtn.Visibility = Visibility.Collapsed;
        }

        if (tone != StatusTone.Error)
            _statusTimer.Start();
    }

    private void ClearTransientStatus()
    {
        if (!_statusTransientActive) return;
        _statusTimer.Stop();
        _statusTransientActive = false;
        _statusActionTarget = null;
        _statusErrorDetail = null;
        StatusDot.Visibility = Visibility.Collapsed;
        StatusActionBtn.Visibility = Visibility.Collapsed;
        StatusText.Foreground = (Brush)FindResource("TextSecondary");
        UpdateStatusBar();
    }

    private void StatusActionBtn_Click(object sender, RoutedEventArgs e)
    {
        if (!string.IsNullOrEmpty(_statusErrorDetail))
        {
            ThemedDialog.ShowError(this, LocalizationService.T("msg.error_details"), _statusErrorDetail);
            ClearTransientStatus();
            return;
        }
        if (string.IsNullOrEmpty(_statusActionTarget)) return;

        string target = _statusActionTarget;
        ClearTransientStatus();
        if (Directory.Exists(target))
        {
            LoadFolder(target);
        }
        else if (File.Exists(target) && VelZipBackend.IsArchiveFile(target))
        {
            _currentFolder = Path.GetDirectoryName(target) ?? _currentFolder;
            _ = OpenArchiveAsync(target);
        }
    }

    private void SetInspectorVisible(bool visible)
    {
        if (visible)
        {
            InspectorSplitterCol.Width = new GridLength(1);
            InspectorCol.Width = new GridLength(294);
            InspectorCol.MinWidth = 240;
            InspectorCol.MaxWidth = 420;
            InspectorSplitter.Visibility = Visibility.Visible;
            InspectorPanel.Visibility = Visibility.Visible;
        }
        else
        {
            _hashCts?.Cancel();
            InspectorSplitterCol.Width = new GridLength(0);
            InspectorCol.Width = new GridLength(0);
            InspectorCol.MinWidth = 0;
            InspectorSplitter.Visibility = Visibility.Collapsed;
            InspectorPanel.Visibility = Visibility.Collapsed;
        }
    }

    private void InspectorClose_Click(object sender, RoutedEventArgs e) => SetInspectorVisible(false);

    private async Task ShowArchiveInspectorAsync(string archivePath, string? integrityOverride = null, bool? integrityOk = null)
    {
        _inspectCts?.Cancel();
        _inspectCts?.Dispose();
        _inspectCts = CancellationTokenSource.CreateLinkedTokenSource(_windowCts.Token);
        var ct = _inspectCts.Token;
        try
        {
            var info = await VelZipBackend.InspectArchiveAsync(archivePath, ct);
            if (ct.IsCancellationRequested || _isClosed) return;
            _inspectedArchivePath = archivePath;
            _inspectedArchiveInfo = info;
            _inspectedIntegrity = integrityOverride;
            _inspectedIntegrityOk = integrityOk;
            _inspectedFilePath = archivePath;
            PopulateArchiveInspector(archivePath, info, integrityOverride, integrityOk);
            SetInspectorVisible(true);
            _ = ComputeInspectorHashAsync(archivePath);
        }
        catch (OperationCanceledException)
        {
        }
        catch (Exception ex)
        {
            if (!ct.IsCancellationRequested && !_isClosed)
            {
                ShowStatusFeedback(
                    LocalizationService.F("msg.inspect_failed", ex.Message.Split('\n')[0]),
                    StatusTone.Error,
                    LocalizationService.T("status.action.details"),
                    errorDetail: ex.Message);
            }
        }
    }

    private void PopulateArchiveInspector(string archivePath, ArchiveInfoModel info, string? integrityOverride = null, bool? integrityOk = null)
    {
        InspHeaderLabel.Text = LocalizationService.T("inspector.title");
        InspArchiveSection.Visibility = Visibility.Visible;
        InspFileSection.Visibility = Visibility.Collapsed;
        InspHashCard.Visibility = Visibility.Visible;

        InspName.Text = Path.GetFileName(archivePath);
        InspPath.Text = Path.GetDirectoryName(archivePath) ?? "";

        double ratio = info.TotalOrigSize > 0 ? 100.0 * info.ArchiveSize / info.TotalOrigSize : 0.0;
        double clamped = Math.Clamp(ratio, 2.0, 100.0);
        double savedPct = Math.Max(0.0, 100.0 - ratio);
        ulong savedBytes = info.TotalOrigSize > info.ArchiveSize ? info.TotalOrigSize - info.ArchiveSize : 0;

        InspRatioPct.Text = $"{ratio:F1}%";
        InspRatioFillCol.Width = new GridLength(clamped, GridUnitType.Star);
        InspRatioRestCol.Width = new GridLength(Math.Max(0.0, 100.0 - clamped), GridUnitType.Star);
        InspSavedLabel.Text = LocalizationService.F("inspector.saved", VelZipBackend.FormatBytes(savedBytes), $"{savedPct:F1}");

        InspFormat.Text = info.Format;
        InspMethod.Text = info.Method;
        InspCounts.Text = LocalizationService.F("inspector.counts", info.NumFiles, info.NumDirs);
        InspOrig.Text = VelZipBackend.FormatBytes(info.TotalOrigSize);
        InspPacked.Text = VelZipBackend.FormatBytes(info.ArchiveSize);

        if (integrityOverride != null)
        {
            InspIntegrity.Text = integrityOverride;
            InspIntegrity.Foreground = integrityOk == true
                ? _okBrush
                : (integrityOk == false ? _errBrush : (Brush)FindResource("TextSecondary"));
        }
        else
        {
            InspIntegrity.Text = LocalizationService.T("inspector.unverified");
            InspIntegrity.Foreground = (Brush)FindResource("TextSecondary");
        }
    }

    private void ShowFileInspector(string filePath)
    {
        if (!File.Exists(filePath)) return;
        _inspectedArchivePath = null;
        _inspectedArchiveInfo = null;
        _inspectedFilePath = filePath;

        var fi = new FileInfo(filePath);
        InspHeaderLabel.Text = LocalizationService.T("inspector.file_title");
        InspArchiveSection.Visibility = Visibility.Collapsed;
        InspFileSection.Visibility = Visibility.Visible;
        InspHashCard.Visibility = Visibility.Visible;

        InspName.Text = fi.Name;
        InspPath.Text = fi.DirectoryName ?? "";
        InspFileSize.Text = $"{VelZipBackend.FormatBytes((ulong)Math.Max(0, fi.Length))} ({fi.Length:N0} B)";
        InspFileMod.Text = fi.LastWriteTime.ToString("yyyy-MM-dd HH:mm");
        string ext = fi.Extension.TrimStart('.').ToUpperInvariant();
        InspFileType.Text = string.IsNullOrEmpty(ext)
            ? LocalizationService.T("grid.type.generic")
            : LocalizationService.F("grid.type.file", ext);

        SetInspectorVisible(true);
        _ = ComputeInspectorHashAsync(filePath);
    }

    private async Task ComputeInspectorHashAsync(string filePath)
    {
        _hashCts?.Cancel();
        _hashCts?.Dispose();
        _hashCts = new CancellationTokenSource();
        var ct = _hashCts.Token;

        _inspectedSha256 = "";
        InspSha256Box.Text = LocalizationService.T("inspector.hash.computing");
        InspCopyHashBtn.IsEnabled = false;
        InspVerifyBox.Text = "";
        InspVerifyStatus.Visibility = Visibility.Collapsed;

        try
        {
            string hex = await ShellOps.ComputeSha256Async(filePath, ct);
            if (ct.IsCancellationRequested) return;
            _inspectedSha256 = hex;
            InspSha256Box.Text = hex;
            InspCopyHashBtn.IsEnabled = true;
            UpdateVerifyBadge();
        }
        catch (OperationCanceledException)
        {
        }
        catch (Exception ex)
        {
            if (!ct.IsCancellationRequested)
                InspSha256Box.Text = ex.Message;
        }
    }

    private void InspCopyHashBtn_Click(object sender, RoutedEventArgs e)
    {
        if (string.IsNullOrEmpty(_inspectedSha256)) return;
        if (ShellOps.ClipboardSetTextSafe(_inspectedSha256))
            ShowStatusFeedback(LocalizationService.T("status.sha256_copied"), StatusTone.Success);
    }

    private void InspVerifyBox_TextChanged(object sender, TextChangedEventArgs e) => UpdateVerifyBadge();

    private void UpdateVerifyBadge()
    {
        string expected = new string(InspVerifyBox.Text.Where(c => !char.IsWhiteSpace(c)).ToArray());
        if (string.IsNullOrEmpty(expected) || string.IsNullOrEmpty(_inspectedSha256))
        {
            InspVerifyStatus.Visibility = Visibility.Collapsed;
            return;
        }
        bool match = string.Equals(expected, _inspectedSha256, StringComparison.OrdinalIgnoreCase);
        InspVerifyStatus.Visibility = Visibility.Visible;
        InspVerifyStatus.Text = LocalizationService.T(match ? "inspector.hash.match" : "inspector.hash.mismatch");
        InspVerifyStatus.Foreground = match ? _okBrush : _errBrush;
    }

    private void SaveCurrentSelectionMemory()
    {
        if (_openArchivePath != null || string.IsNullOrEmpty(_currentFolder)) return;
        var sel = FileGrid.SelectedItem as BrowserRow;
        if (sel != null && !sel.IsParentLink && !string.IsNullOrEmpty(sel.FullPath))
            _lastSelectedByFolder[_currentFolder] = sel.FullPath;
    }

    private void SetupWatcher(string folderPath)
    {
        DisposeWatcher();
        try
        {
            _watcher = new FileSystemWatcher(folderPath)
            {
                NotifyFilter = NotifyFilters.FileName | NotifyFilters.DirectoryName | NotifyFilters.Size | NotifyFilters.LastWrite,
                InternalBufferSize = 65536,
                IncludeSubdirectories = false,
                EnableRaisingEvents = true,
            };
            FileSystemEventHandler onFs = (_, _) => ScheduleFsRefresh();
            RenamedEventHandler onRen = (_, _) => ScheduleFsRefresh();
            _watcher.Created += onFs;
            _watcher.Deleted += onFs;
            _watcher.Changed += onFs;
            _watcher.Renamed += onRen;
            _watcher.Error += (_, _) => ScheduleFsRefresh();
        }
        catch
        {
            DisposeWatcher();
        }
    }

    private void DisposeWatcher()
    {
        if (_watcher == null) return;
        try
        {
            _watcher.EnableRaisingEvents = false;
            _watcher.Dispose();
        }
        catch
        {
        }
        _watcher = null;
    }

    private void ScheduleFsRefresh()
    {
        if (_isClosed || _isBusy || _openArchivePath != null || Dispatcher.HasShutdownStarted) return;
        Dispatcher.BeginInvoke(() =>
        {
            if (_isClosed) return;
            _fsDebounceTimer.Stop();
            _fsDebounceTimer.Start();
        });
    }

    private void QuietRefreshCurrentFolder()
    {
        var selectedPaths = FileGrid.SelectedItems.Cast<BrowserRow>()
            .Where(r => !r.IsParentLink)
            .Select(r => r.FullPath)
            .ToHashSet(StringComparer.OrdinalIgnoreCase);
        string? primarySel = (FileGrid.SelectedItem as BrowserRow)?.FullPath;
        string savedFilter = SearchBox.Text;

        LoadFolder(_currentFolder, recordHistory: false, selectTargetPath: primarySel, preserveFilter: savedFilter, preserveMultiSelection: selectedPaths, stealFocus: false);
    }

    private void LoadFolder(
        string folderPath,
        bool recordHistory = true,
        string? selectTargetPath = null,
        string? preserveFilter = null,
        HashSet<string>? preserveMultiSelection = null,
        bool stealFocus = true)
    {
        if (!Directory.Exists(folderPath))
        {
            ShowStatusFeedback(LocalizationService.F("msg.folder_not_found", folderPath), StatusTone.Warning);
            return;
        }

        string fullPath = Path.GetFullPath(folderPath);
        if (recordHistory && !string.IsNullOrEmpty(_currentFolder) &&
            !string.Equals(_currentFolder, fullPath, StringComparison.OrdinalIgnoreCase))
        {
            SaveCurrentSelectionMemory();
            _backHistory.Push(_currentFolder);
            _forwardHistory.Clear();
        }

        _loadCts?.Cancel();
        _loadCts?.Dispose();
        _loadCts = CancellationTokenSource.CreateLinkedTokenSource(_windowCts.Token);
        var ct = _loadCts.Token;

        _typeAheadBuffer = "";
        _openArchivePath = null;
        _openArchiveInfo = null;
        _archiveIndex.Clear();
        _archiveSubDir = "";
        _currentFolder = fullPath;

        string leaf = Path.GetFileName(_currentFolder.TrimEnd('\\'));
        Title = string.IsNullOrEmpty(leaf)
            ? $"{_currentFolder} — {LocalizationService.T("app.title")}"
            : $"{leaf} — {LocalizationService.T("app.title")}";
        ArchiveIndicator.Visibility = Visibility.Collapsed;
        ExitAddressEditMode();
        UpdateBreadcrumbs();
        BuildSidebar();
        SetupWatcher(_currentFolder);

        bool showHidden = _settings.ShowHiddenFiles;
        var cutSnapshot = new HashSet<string>(_cutPaths, StringComparer.OrdinalIgnoreCase);
        string parentLabel = LocalizationService.T("grid.type.parent");
        string folderLabel = LocalizationService.T("grid.type.folder");
        string genericLabel = LocalizationService.T("grid.type.generic");
        string archiveFmt = LocalizationService.T("grid.type.archive");
        string fileFmt = LocalizationService.T("grid.type.file");

        _ = LoadFolderAsync(
            fullPath,
            ct,
            showHidden,
            cutSnapshot,
            parentLabel,
            folderLabel,
            genericLabel,
            archiveFmt,
            fileFmt,
            selectTargetPath,
            preserveFilter,
            preserveMultiSelection,
            stealFocus);
    }

    private static string SafeFormatLabel(string template, string arg)
    {
        try { return string.Format(CultureInfo.CurrentCulture, template, arg); }
        catch { return arg; }
    }

    private async Task LoadFolderAsync(
        string fullPath,
        CancellationToken ct,
        bool showHidden,
        HashSet<string> cutSnapshot,
        string parentLabel,
        string folderLabel,
        string genericLabel,
        string archiveFmt,
        string fileFmt,
        string? selectTargetPath,
        string? preserveFilter,
        HashSet<string>? preserveMultiSelection,
        bool stealFocus)
    {
        string? scanError = null;
        List<BrowserRow> rows;
        try
        {
            rows = await Task.Run(() =>
            {
                var list = new List<BrowserRow>();
                var parent = Directory.GetParent(fullPath);
                if (parent != null)
                {
                    list.Add(new BrowserRow
                    {
                        IconGlyph = "\uE74A",
                        IconBrush = _dirIconBrush,
                        Name = "..",
                        FullPath = parent.FullName,
                        IsDir = true,
                        IsParentLink = true,
                        TypeOrMethod = parentLabel,
                    });
                }

                try
                {
                    var di = new DirectoryInfo(fullPath);
                    foreach (var dir in di.EnumerateDirectories())
                    {
                        ct.ThrowIfCancellationRequested();
                        bool isSuperHidden = (dir.Attributes & (FileAttributes.System | FileAttributes.Hidden)) == (FileAttributes.System | FileAttributes.Hidden);
                        bool isHidden = (dir.Attributes & FileAttributes.Hidden) != 0;
                        if (isSuperHidden || (isHidden && !showHidden)) continue;

                        list.Add(new BrowserRow
                        {
                            IconGlyph = "\uE8B7",
                            IconBrush = _dirIconBrush,
                            Name = dir.Name,
                            FullPath = dir.FullName,
                            IsDir = true,
                            IsHidden = isHidden,
                            IsCut = cutSnapshot.Contains(dir.FullName),
                            TypeOrMethod = folderLabel,
                            ModifiedDisplay = dir.LastWriteTime.ToString("yyyy-MM-dd HH:mm"),
                        });
                    }

                    foreach (var f in di.EnumerateFiles())
                    {
                        ct.ThrowIfCancellationRequested();
                        bool isSuperHidden = (f.Attributes & (FileAttributes.System | FileAttributes.Hidden)) == (FileAttributes.System | FileAttributes.Hidden);
                        bool isHidden = (f.Attributes & FileAttributes.Hidden) != 0;
                        if (isSuperHidden || (isHidden && !showHidden)) continue;

                        bool isArch = VelZipBackend.IsArchiveFile(f.FullName);
                        string ext = f.Extension.TrimStart('.').ToUpperInvariant();
                        string typeText = isArch
                            ? SafeFormatLabel(archiveFmt, ext)
                            : (string.IsNullOrEmpty(ext)
                                ? genericLabel
                                : SafeFormatLabel(fileFmt, ext));

                        long len = Math.Max(0, f.Length);
                        list.Add(new BrowserRow
                        {
                            IconGlyph = isArch ? "\uF012" : "\uE8A5",
                            IconBrush = isArch ? _archiveIconBrush : _fileIconBrush,
                            Name = f.Name,
                            FullPath = f.FullName,
                            IsArchive = isArch,
                            IsHidden = isHidden,
                            IsCut = cutSnapshot.Contains(f.FullName),
                            RawSize = (ulong)len,
                            SizeDisplay = VelZipBackend.FormatBytes((ulong)len),
                            TypeOrMethod = typeText,
                            ModifiedDisplay = f.LastWriteTime.ToString("yyyy-MM-dd HH:mm"),
                        });
                    }
                }
                catch (OperationCanceledException)
                {
                    throw;
                }
                catch (Exception ex)
                {
                    scanError = ex.Message;
                }

                return list;
            }, ct);
        }
        catch (OperationCanceledException)
        {
            return;
        }

        if (ct.IsCancellationRequested || _isClosed || _openArchivePath != null ||
            !string.Equals(_currentFolder, fullPath, StringComparison.OrdinalIgnoreCase))
            return;

        if (!string.IsNullOrEmpty(scanError))
            ShowStatusFeedback(scanError, StatusTone.Warning);

        _allRows = rows;
        _suppressSearchChanged = true;
        try
        {
            if (preserveFilter == null)
                SearchBox.Text = "";
            else if (SearchBox.Text != preserveFilter)
                SearchBox.Text = preserveFilter;
        }
        finally
        {
            _suppressSearchChanged = false;
        }

        ApplyFilterAndSort();

        if (preserveMultiSelection is { Count: > 0 })
        {
            _suppressSelectionChanged = true;
            try
            {
                foreach (var r in _visibleRows.Where(x => preserveMultiSelection.Contains(x.FullPath)))
                    FileGrid.SelectedItems.Add(r);
            }
            finally
            {
                _suppressSelectionChanged = false;
            }
            UpdateStatusBar();
        }
        else
        {
            string? desired = selectTargetPath;
            if (desired == null && _lastSelectedByFolder.TryGetValue(_currentFolder, out string? remembered))
                desired = remembered;

            BrowserRow? match = desired != null
                ? _visibleRows.FirstOrDefault(r => string.Equals(r.FullPath, desired, StringComparison.OrdinalIgnoreCase))
                : null;
            match ??= _visibleRows.FirstOrDefault(r => !r.IsParentLink) ?? _visibleRows.FirstOrDefault();

            if (match != null)
            {
                FileGrid.SelectedItem = match;
                FileGrid.ScrollIntoView(match);
                if (stealFocus) FocusSelectedGridRow(match);
            }
        }

        UpdateCommandStates();
    }

    private void FocusSelectedGridRow(BrowserRow row)
    {
        Dispatcher.BeginInvoke(DispatcherPriority.Input, () =>
        {
            FileGrid.UpdateLayout();
            FileGrid.ScrollIntoView(row);
            FileGrid.CurrentCell = new DataGridCellInfo(row, FileGrid.Columns[0]);
            if (FileGrid.ItemContainerGenerator.ContainerFromItem(row) is DataGridRow container)
                container.Focus();
            else
                FileGrid.Focus();
        });
    }

    private async Task OpenArchiveAsync(string archivePath)
    {
        if (_isBusy) return;
        _loadCts?.Cancel();
        SaveCurrentSelectionMemory();
        DisposeWatcher();
        SetBusy(true, LocalizationService.F("status.opening", Path.GetFileName(archivePath)));
        try
        {
            var info = await VelZipBackend.InspectArchiveAsync(archivePath, _windowCts.Token);
            var index = await Task.Run(() => BuildArchiveIndex(info.Entries), _windowCts.Token);
            _typeAheadBuffer = "";
            _openArchivePath = archivePath;
            _openArchiveInfo = info;
            _archiveIndex = index;
            _archiveSubDir = "";
            Title = $"{Path.GetFileName(archivePath)} [{info.Format}] — {LocalizationService.T("app.title")}";
            ArchiveIndicator.Visibility = Visibility.Visible;
            ArchiveIndicatorText.Text = info.Format;

            _inspectedArchivePath = archivePath;
            _inspectedArchiveInfo = info;
            _inspectedIntegrity = null;
            _inspectedIntegrityOk = null;
            _inspectedFilePath = archivePath;
            PopulateArchiveInspector(archivePath, info);
            SetInspectorVisible(true);
            _ = ComputeInspectorHashAsync(archivePath);

            RenderArchiveVirtualDir();
            BuildSidebar();
        }
        catch (Exception ex)
        {
            ShowStatusFeedback(
                LocalizationService.F("msg.open_failed", ex.Message.Split('\n')[0]),
                StatusTone.Error,
                LocalizationService.T("status.action.details"),
                errorDetail: ex.Message);
        }
        finally
        {
            SetBusy(false);
        }
    }

    private static Dictionary<string, (List<string> Dirs, List<ArchiveEntryModel> Files)> BuildArchiveIndex(List<ArchiveEntryModel> entries)
    {
        var dirSets = new Dictionary<string, HashSet<string>>(StringComparer.Ordinal);
        var fileLists = new Dictionary<string, List<ArchiveEntryModel>>(StringComparer.Ordinal);

        void EnsureDir(string parent, string child)
        {
            if (!dirSets.TryGetValue(parent, out var set))
            {
                set = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                dirSets[parent] = set;
            }
            set.Add(child);
        }

        foreach (var e in entries)
        {
            string p = e.Path.Trim('/');
            if (string.IsNullOrEmpty(p)) continue;

            string[] parts = p.Split('/', StringSplitOptions.RemoveEmptyEntries);
            if (parts.Length == 0) continue;

            string parent = "";
            int dirCount = e.IsDir ? parts.Length : parts.Length - 1;
            for (int i = 0; i < dirCount; i++)
            {
                EnsureDir(parent, parts[i]);
                parent = string.IsNullOrEmpty(parent) ? parts[i] : parent + "/" + parts[i];
            }

            if (!e.IsDir)
            {
                if (!fileLists.TryGetValue(parent, out var list))
                {
                    list = new List<ArchiveEntryModel>();
                    fileLists[parent] = list;
                }
                list.Add(e);
            }
        }

        var result = new Dictionary<string, (List<string> Dirs, List<ArchiveEntryModel> Files)>(StringComparer.Ordinal);
        var allKeys = new HashSet<string>(dirSets.Keys, StringComparer.Ordinal);
        allKeys.UnionWith(fileLists.Keys);
        foreach (string key in allKeys)
        {
            var dirs = dirSets.TryGetValue(key, out var ds)
                ? ds.OrderBy(d => d, StringComparer.OrdinalIgnoreCase).ToList()
                : new List<string>();
            var files = fileLists.TryGetValue(key, out var fl)
                ? fl
                : new List<ArchiveEntryModel>();
            result[key] = (dirs, files);
        }
        return result;
    }

    private void RenderArchiveVirtualDir(string? selectEntryName = null)
    {
        if (_openArchiveInfo == null || _openArchivePath == null) return;
        _typeAheadBuffer = "";
        ExitAddressEditMode();
        UpdateBreadcrumbs();

        var rows = new List<BrowserRow>
        {
            new()
            {
                IconGlyph = "\uE74A",
                IconBrush = _dirIconBrush,
                Name = "..",
                FullPath = "",
                IsDir = true,
                IsParentLink = true,
                TypeOrMethod = LocalizationService.T("grid.type.parent"),
            }
        };

        string prefix = string.IsNullOrEmpty(_archiveSubDir) ? "" : _archiveSubDir + "/";
        if (_archiveIndex.TryGetValue(_archiveSubDir, out var bucket))
        {
            foreach (string d in bucket.Dirs)
            {
                rows.Add(new BrowserRow
                {
                    IconGlyph = "\uE8B7",
                    IconBrush = _dirIconBrush,
                    Name = d,
                    FullPath = prefix + d,
                    IsDir = true,
                    TypeOrMethod = LocalizationService.T("grid.type.folder"),
                });
            }

            foreach (var f in bucket.Files)
            {
                string trimmed = f.Path.Trim('/');
                int lastSlash = trimmed.LastIndexOf('/');
                string name = lastSlash >= 0 ? trimmed.Substring(lastSlash + 1) : trimmed;
                string mtime = f.Mtime > 0 && f.Mtime <= 253402300799UL
                    ? DateTimeOffset.FromUnixTimeSeconds((long)f.Mtime).LocalDateTime.ToString("yyyy-MM-dd HH:mm")
                    : "-";
                rows.Add(new BrowserRow
                {
                    IconGlyph = "\uE8A5",
                    IconBrush = _fileIconBrush,
                    Name = name,
                    FullPath = f.Path,
                    IsDir = false,
                    RawSize = f.OrigSize,
                    SizeDisplay = VelZipBackend.FormatBytes(f.OrigSize),
                    TypeOrMethod = f.Method,
                    HashOrStatus = f.Sha256,
                    ModifiedDisplay = mtime,
                });
            }
        }

        _allRows = rows;
        SearchBox.Text = "";
        ApplyFilterAndSort();

        BrowserRow? match = selectEntryName != null
            ? _visibleRows.FirstOrDefault(r => string.Equals(r.Name, selectEntryName, StringComparison.OrdinalIgnoreCase))
            : null;
        match ??= _visibleRows.FirstOrDefault(r => !r.IsParentLink) ?? _visibleRows.FirstOrDefault();
        if (match != null)
        {
            FileGrid.SelectedItem = match;
            FocusSelectedGridRow(match);
        }
        UpdateCommandStates();
    }

    private void FileGrid_Sorting(object sender, DataGridSortingEventArgs e)
    {
        e.Handled = true;
        string col = e.Column.SortMemberPath;
        if (string.IsNullOrEmpty(col)) return;

        if (_sortColumn == col)
        {
            _sortDirection = _sortDirection == ListSortDirection.Ascending
                ? ListSortDirection.Descending
                : ListSortDirection.Ascending;
        }
        else
        {
            _sortColumn = col;
            _sortDirection = ListSortDirection.Ascending;
        }

        foreach (var c in FileGrid.Columns)
            c.SortDirection = null;
        e.Column.SortDirection = _sortDirection;
        ApplyFilterAndSort();
    }

    private void ApplyFilterAndSort()
    {
        string q = SearchBox.Text.Trim();
        SearchPlaceholder.Visibility = string.IsNullOrEmpty(q) ? Visibility.Visible : Visibility.Collapsed;

        var parentRow = _allRows.FirstOrDefault(r => r.IsParentLink);
        IEnumerable<BrowserRow> body = _allRows.Where(r => !r.IsParentLink);

        if (!string.IsNullOrEmpty(q))
            body = body.Where(r => r.Name.Contains(q, StringComparison.OrdinalIgnoreCase));

        bool asc = _sortDirection == ListSortDirection.Ascending;
        IOrderedEnumerable<BrowserRow> ordered = _sortColumn switch
        {
            "RawSize" => asc
                ? body.OrderByDescending(r => r.IsDir).ThenBy(r => r.RawSize).ThenBy(r => r.Name, StringComparer.OrdinalIgnoreCase)
                : body.OrderByDescending(r => r.IsDir).ThenByDescending(r => r.RawSize).ThenBy(r => r.Name, StringComparer.OrdinalIgnoreCase),
            "TypeOrMethod" => asc
                ? body.OrderByDescending(r => r.IsDir).ThenBy(r => r.TypeOrMethod, StringComparer.OrdinalIgnoreCase).ThenBy(r => r.Name, StringComparer.OrdinalIgnoreCase)
                : body.OrderByDescending(r => r.IsDir).ThenByDescending(r => r.TypeOrMethod, StringComparer.OrdinalIgnoreCase).ThenBy(r => r.Name, StringComparer.OrdinalIgnoreCase),
            "ModifiedDisplay" => asc
                ? body.OrderByDescending(r => r.IsDir).ThenBy(r => r.ModifiedDisplay, StringComparer.OrdinalIgnoreCase).ThenBy(r => r.Name, StringComparer.OrdinalIgnoreCase)
                : body.OrderByDescending(r => r.IsDir).ThenByDescending(r => r.ModifiedDisplay, StringComparer.OrdinalIgnoreCase).ThenBy(r => r.Name, StringComparer.OrdinalIgnoreCase),
            _ => asc
                ? body.OrderByDescending(r => r.IsDir).ThenBy(r => r.Name, StringComparer.OrdinalIgnoreCase)
                : body.OrderByDescending(r => r.IsDir).ThenByDescending(r => r.Name, StringComparer.OrdinalIgnoreCase),
        };

        var nextRows = new List<BrowserRow>(_allRows.Count);
        if (parentRow != null)
            nextRows.Add(parentRow);
        nextRows.AddRange(ordered);
        _visibleRows.ReplaceAll(nextRows);

        UpdateStatusBar();
    }

    private void UpdateStatusBar()
    {
        if (_isBusy || _statusTransientActive) return;

        int itemCount = _visibleRows.Count(r => !r.IsParentLink);
        if (_openArchivePath != null && _openArchiveInfo != null)
        {
            StatusText.Text = LocalizationService.F(
                "status.archive_bar",
                _openArchiveInfo.Method,
                itemCount);
            return;
        }

        var selected = FileGrid.SelectedItems.Cast<BrowserRow>().Where(r => !r.IsParentLink).ToList();
        if (selected.Count > 0)
        {
            ulong selBytes = selected.Aggregate(0UL, (acc, r) => acc + r.RawSize);
            StatusText.Text = LocalizationService.F(
                "status.selected",
                itemCount,
                selected.Count,
                VelZipBackend.FormatBytes(selBytes));
        }
        else
        {
            StatusText.Text = LocalizationService.F("status.items", itemCount);
        }
    }

    private void UpdateCommandStates()
    {
        bool inArchive = _openArchivePath != null;
        bool hasArchiveTarget = GetTargetArchivePath() != null;
        var selected = FileGrid.SelectedItems.Cast<BrowserRow>().Where(r => !r.IsParentLink).ToList();
        bool hasSingleFile = !inArchive && selected.Count == 1 && !selected[0].IsDir;

        BtnAdd.IsEnabled = !_isBusy && !inArchive;
        BtnExtract.IsEnabled = !_isBusy && hasArchiveTarget;
        BtnTest.IsEnabled = !_isBusy && hasArchiveTarget;
        BtnConvert.IsEnabled = !_isBusy && hasArchiveTarget;
        BtnInfo.IsEnabled = !_isBusy && (hasArchiveTarget || hasSingleFile || InspectorPanel.Visibility == Visibility.Visible);
        BtnBack.IsEnabled = !_isBusy && _backHistory.Count > 0;
        BtnForward.IsEnabled = !_isBusy && _forwardHistory.Count > 0;

        MenuCmdAdd.IsEnabled = BtnAdd.IsEnabled;
        MenuCmdExtract.IsEnabled = BtnExtract.IsEnabled;
        MenuCmdExtractHere.IsEnabled = BtnExtract.IsEnabled;
        MenuCmdTest.IsEnabled = BtnTest.IsEnabled;
        MenuCmdConvert.IsEnabled = BtnConvert.IsEnabled;
        MenuCmdInfo.IsEnabled = BtnInfo.IsEnabled;

        MenuNewFolder.IsEnabled = !_isBusy && !inArchive;
        MenuOpenTerminal.IsEnabled = !_isBusy && !inArchive;
        MenuProperties.IsEnabled = !_isBusy && !inArchive;
        MenuCut.IsEnabled = !_isBusy && !inArchive && selected.Count > 0;
        MenuCopy.IsEnabled = !_isBusy && !inArchive && selected.Count > 0;
        MenuPaste.IsEnabled = !_isBusy && !inArchive;
        MenuDuplicate.IsEnabled = !_isBusy && !inArchive && selected.Count > 0;
        MenuRename.IsEnabled = !_isBusy && !inArchive && selected.Count == 1;
        MenuDelete.IsEnabled = !_isBusy && !inArchive && selected.Count > 0;
        MenuViewBack.IsEnabled = BtnBack.IsEnabled;
        MenuViewForward.IsEnabled = BtnForward.IsEnabled;
    }

    private void SetBusy(bool busy, string? status = null)
    {
        _isBusy = busy;
        ProgressPanel.Visibility = busy ? Visibility.Visible : Visibility.Collapsed;
        if (busy)
        {
            _statusTimer.Stop();
            _statusTransientActive = false;
            StatusDot.Visibility = Visibility.Collapsed;
            StatusActionBtn.Visibility = Visibility.Collapsed;
            StatusText.Foreground = (Brush)FindResource("TextSecondary");
            OpProgressBar.IsIndeterminate = true;
            ProgressLabel.Text = "";
            if (status != null) StatusText.Text = status;
        }
        else
        {
            OpProgressBar.IsIndeterminate = false;
            OpProgressBar.Value = 0;
            UpdateStatusBar();
        }
        UpdateCommandStates();
    }

    private string? GetTargetArchivePath()
    {
        if (_openArchivePath != null) return _openArchivePath;
        var sel = FileGrid.SelectedItems.Cast<BrowserRow>().FirstOrDefault(r => r.IsArchive);
        return sel?.FullPath;
    }

    private async void BtnAdd_Click(object sender, RoutedEventArgs e)
    {
        if (_isBusy) return;
        if (_openArchivePath != null)
        {
            ShowStatusFeedback(LocalizationService.T("msg.return_to_folder"), StatusTone.Warning);
            return;
        }

        var selectedPaths = FileGrid.SelectedItems.Cast<BrowserRow>()
            .Where(r => !r.IsParentLink)
            .Select(r => r.FullPath)
            .ToList();

        if (selectedPaths.Count == 0)
        {
            var dlg = new OpenFileDialog
            {
                Title = LocalizationService.T("picker.add_files"),
                InitialDirectory = _currentFolder,
                Multiselect = true,
            };
            if (dlg.ShowDialog(this) != true || dlg.FileNames.Length == 0) return;
            selectedPaths.AddRange(dlg.FileNames);
        }

        await ShowAddDialogAndRunAsync(selectedPaths);
    }

    private async Task ShowAddDialogAndRunAsync(List<string> inputPaths)
    {
        string first = inputPaths[0].TrimEnd('\\', '/');
        string baseName = inputPaths.Count == 1
            ? (Directory.Exists(first) ? Path.GetFileName(first) : Path.GetFileNameWithoutExtension(first))
            : Path.GetFileName(_currentFolder.TrimEnd('\\', '/'));
        if (string.IsNullOrWhiteSpace(baseName)) baseName = "archive";
        string dir = Path.GetDirectoryName(first) ?? _currentFolder;
        string defaultOut = Path.Combine(dir, baseName + ".vzip");
        string sub = inputPaths.Count == 1
            ? first
            : LocalizationService.F("dialog.archive.multi_items", inputPaths.Count, Path.GetFileName(first));

        var dlg = new ArchiveDialog(defaultOut, sub, inputPaths) { Owner = this };
        if (dlg.ShowDialog() != true) return;

        var args = new List<string> { "a", dlg.OutputArchivePath };
        args.AddRange(dlg.InputPaths);
        if (dlg.SelectedExtension == ".vzip")
        {
            args.Add("--threads"); args.Add(dlg.SelectedThreads);
            if (!dlg.SolidMode) args.Add("--no-solid");
            if (!dlg.SmartStore) args.Add("--no-smart-store");
            if (!dlg.EnablePreprocess) args.Add("--no-preprocess");
        }
        foreach (string ex in dlg.Excludes)
        {
            args.Add("-x"); args.Add(ex);
        }
        args.Add("--progress-json");

        var res = await RunCliOpAsync(args, LocalizationService.F("status.archiving", Path.GetFileName(dlg.OutputArchivePath)));
        if (res is { Success: true })
        {
            if (_openArchivePath == null)
                LoadFolder(_currentFolder, recordHistory: false, selectTargetPath: dlg.OutputArchivePath);

            ShowStatusFeedback(
                LocalizationService.F("status.created", Path.GetFileName(dlg.OutputArchivePath)),
                StatusTone.Success,
                LocalizationService.T("status.action.open_archive"),
                dlg.OutputArchivePath);
            await ShowArchiveInspectorAsync(dlg.OutputArchivePath);
        }
    }

    private async void BtnExtract_Click(object sender, RoutedEventArgs e)
    {
        if (_isBusy) return;
        string? arch = GetTargetArchivePath();
        if (arch == null)
        {
            ShowStatusFeedback(LocalizationService.T("msg.select_archive"), StatusTone.Warning);
            return;
        }

        string parentDir = Path.GetDirectoryName(arch) ?? _currentFolder;
        string folderName = Path.GetFileName(VelZipBackend.StripArchiveExtension(arch));
        string defaultDest = Path.Combine(parentDir, folderName);

        var dlg = new ExtractDialog(arch, defaultDest) { Owner = this };
        if (dlg.ShowDialog() != true) return;

        var args = new List<string>
        {
            dlg.FlatExtract ? "e" : "x",
            arch,
            "-o", dlg.DestinationDir,
            "--progress-json",
        };
        if (dlg.Overwrite) args.Add("-y");

        var res = await RunCliOpAsync(args, LocalizationService.F("status.extracting", Path.GetFileName(arch)));
        if (res is { Success: true })
        {
            if (_openArchivePath == null) LoadFolder(_currentFolder, recordHistory: false);
            ShowStatusFeedback(
                LocalizationService.F("status.extracted", dlg.DestinationDir),
                StatusTone.Success,
                LocalizationService.T("status.action.open_folder"),
                dlg.DestinationDir);
            if (dlg.OpenAfterExtract && Directory.Exists(dlg.DestinationDir))
                LoadFolder(dlg.DestinationDir);
        }
    }

    private async void BtnExtractHere_Click(object sender, RoutedEventArgs e)
    {
        if (_isBusy) return;
        string? arch = GetTargetArchivePath();
        if (arch == null)
        {
            ShowStatusFeedback(LocalizationService.T("msg.select_archive"), StatusTone.Warning);
            return;
        }

        string destDir = Path.GetDirectoryName(arch) ?? _currentFolder;
        var args = new List<string> { "x", arch, "-o", destDir, "-y", "--progress-json" };
        var res = await RunCliOpAsync(args, LocalizationService.F("status.extracting", Path.GetFileName(arch)));
        if (res is { Success: true })
        {
            if (_openArchivePath == null) LoadFolder(_currentFolder, recordHistory: false);
            ShowStatusFeedback(
                LocalizationService.F("status.extracted", destDir),
                StatusTone.Success,
                LocalizationService.T("status.action.open_folder"),
                destDir);
        }
    }

    private async void BtnTest_Click(object sender, RoutedEventArgs e)
    {
        if (_isBusy) return;
        string? arch = GetTargetArchivePath();
        if (arch == null)
        {
            ShowStatusFeedback(LocalizationService.T("msg.select_archive"), StatusTone.Warning);
            return;
        }
        var args = new List<string> { "t", arch, "--progress-json" };
        var res = await RunCliOpAsync(args, LocalizationService.F("status.testing", Path.GetFileName(arch)));
        if (res != null)
        {
            if (res.Success)
            {
                ShowStatusFeedback(
                    LocalizationService.F("status.verified", Path.GetFileName(arch)),
                    StatusTone.Success);
                await ShowArchiveInspectorAsync(arch, LocalizationService.T("inspector.ok"), true);
            }
            else
            {
                await ShowArchiveInspectorAsync(arch, LocalizationService.T("inspector.failed"), false);
            }
        }
    }

    private async void BtnConvert_Click(object sender, RoutedEventArgs e)
    {
        if (_isBusy) return;
        string? arch = GetTargetArchivePath();
        if (arch == null)
        {
            ShowStatusFeedback(LocalizationService.T("msg.select_archive"), StatusTone.Warning);
            return;
        }

        bool srcIsVelZip = arch.EndsWith(".vzip", StringComparison.OrdinalIgnoreCase);
        string targetExt = srcIsVelZip
            ? (VelZipBackend.Capabilities.CreateExtensions.FirstOrDefault(x => x != ".vzip") ?? ".vzip")
            : ".vzip";
        string stem = VelZipBackend.StripArchiveExtension(arch);
        string defaultOut = stem + targetExt;
        if (string.Equals(defaultOut, arch, StringComparison.OrdinalIgnoreCase))
            defaultOut = stem + "_out" + targetExt;

        var dlg = new ArchiveDialog(
            defaultOut,
            LocalizationService.F("dialog.archive.source_prefix", Path.GetFileName(arch)),
            null,
            isConvertMode: true)
        { Owner = this };
        if (dlg.ShowDialog() != true) return;

        var args = new List<string> { "convert", arch, dlg.OutputArchivePath, "--progress-json" };
        if (dlg.SelectedExtension == ".vzip")
        {
            args.Add("--threads"); args.Add(dlg.SelectedThreads);
            if (!dlg.SolidMode) args.Add("--no-solid");
            if (!dlg.SmartStore) args.Add("--no-smart-store");
            if (!dlg.EnablePreprocess) args.Add("--no-preprocess");
        }

        var res = await RunCliOpAsync(args, LocalizationService.F("status.converting", Path.GetFileName(arch)));
        if (res is { Success: true })
        {
            if (_openArchivePath == null)
                LoadFolder(_currentFolder, recordHistory: false, selectTargetPath: dlg.OutputArchivePath);

            ShowStatusFeedback(
                LocalizationService.F("status.converted", Path.GetFileName(dlg.OutputArchivePath)),
                StatusTone.Success,
                LocalizationService.T("status.action.open_archive"),
                dlg.OutputArchivePath);
            await ShowArchiveInspectorAsync(dlg.OutputArchivePath);
        }
    }

    private async void BtnInfo_Click(object sender, RoutedEventArgs e)
    {
        string? arch = GetTargetArchivePath();
        if (arch != null)
        {
            if (InspectorPanel.Visibility == Visibility.Visible &&
                string.Equals(_inspectedArchivePath, arch, StringComparison.OrdinalIgnoreCase))
            {
                SetInspectorVisible(false);
                return;
            }
            await ShowArchiveInspectorAsync(arch);
            return;
        }

        var selFile = _openArchivePath == null
            ? FileGrid.SelectedItems.Cast<BrowserRow>().FirstOrDefault(r => !r.IsParentLink && !r.IsDir)
            : null;
        if (selFile != null)
        {
            if (InspectorPanel.Visibility == Visibility.Visible &&
                string.Equals(_inspectedFilePath, selFile.FullPath, StringComparison.OrdinalIgnoreCase))
            {
                SetInspectorVisible(false);
                return;
            }
            ShowFileInspector(selFile.FullPath);
            return;
        }

        if (InspectorPanel.Visibility == Visibility.Visible)
            SetInspectorVisible(false);
        else
            ShowStatusFeedback(LocalizationService.T("msg.select_archive"), StatusTone.Warning);
    }

    private async Task<CommandResult?> RunCliOpAsync(List<string> args, string startStatus)
    {
        _opCts = new CancellationTokenSource();
        SetBusy(true, startStatus);
        var prog = new Progress<(int Pct, int Done, int Total, double Elapsed)>(p =>
        {
            OpProgressBar.IsIndeterminate = false;
            OpProgressBar.Value = p.Pct;
            ProgressLabel.Text = LocalizationService.F("status.progress", p.Pct, p.Done, p.Total, $"{p.Elapsed:F1}");
        });

        try
        {
            var res = await VelZipBackend.RunAsync(args, prog, _opCts.Token);
            if (!res.Success)
            {
                string err = string.IsNullOrWhiteSpace(res.StdErr) ? res.StdOut : res.StdErr;
                string firstLine = err.Split('\n')[0].Trim();
                ShowStatusFeedback(
                    string.IsNullOrEmpty(firstLine) ? LocalizationService.T("status.failed") : firstLine,
                    StatusTone.Error,
                    LocalizationService.T("status.action.details"),
                    errorDetail: err);
            }
            return res;
        }
        catch (OperationCanceledException)
        {
            ShowStatusFeedback(LocalizationService.T("status.cancelled"), StatusTone.Warning);
            return null;
        }
        catch (Exception ex)
        {
            ShowStatusFeedback(
                ex.Message.Split('\n')[0],
                StatusTone.Error,
                LocalizationService.T("status.action.details"),
                errorDetail: ex.Message);
            return null;
        }
        finally
        {
            _opCts?.Dispose();
            _opCts = null;
            SetBusy(false);
        }
    }

    private void BtnCancelOp_Click(object sender, RoutedEventArgs e) => _opCts?.Cancel();

    private void MenuNewFolder_Click(object sender, RoutedEventArgs e)
    {
        if (_isBusy || _openArchivePath != null) return;
        string? name = ThemedDialog.ShowPrompt(
            this,
            LocalizationService.T("dialog.prompt.new_folder_title"),
            LocalizationService.T("dialog.prompt.new_folder_msg"),
            "");
        if (string.IsNullOrWhiteSpace(name)) return;
        string trimmedName = name.Trim();
        if (trimmedName == "." || trimmedName == ".." || name.EndsWith('.') || name.EndsWith(' ') || name.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0)
        {
            ShowStatusFeedback(LocalizationService.T("msg.invalid_name"), StatusTone.Warning);
            return;
        }
        try
        {
            string full = Path.Combine(_currentFolder, trimmedName);
            if (Directory.Exists(full) || File.Exists(full))
            {
                ShowStatusFeedback(LocalizationService.T("msg.invalid_name"), StatusTone.Warning);
                return;
            }
            Directory.CreateDirectory(full);
            LoadFolder(_currentFolder, recordHistory: false, selectTargetPath: full);
            ShowStatusFeedback(LocalizationService.F("status.folder_created", trimmedName), StatusTone.Success);
        }
        catch (Exception ex)
        {
            ShowStatusFeedback(ex.Message, StatusTone.Error, LocalizationService.T("status.action.details"), errorDetail: ex.Message);
        }
    }

    private void MenuOpenInExplorer_Click(object sender, RoutedEventArgs e)
    {
        string target = _openArchivePath ?? _currentFolder;
        if (string.IsNullOrWhiteSpace(target)) return;
        try
        {
            string explorerExe = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Windows), "explorer.exe");
            if (File.Exists(target))
                using (Process.Start(new ProcessStartInfo(explorerExe, $"/select,\"{target}\"") { UseShellExecute = false })) { }
            else if (Directory.Exists(target))
                using (Process.Start(new ProcessStartInfo(explorerExe, $"\"{target}\"") { UseShellExecute = false })) { }
        }
        catch
        {
        }
    }

    private void MenuOpenTerminal_Click(object sender, RoutedEventArgs e)
    {
        if (_openArchivePath != null) return;
        string targetDir = _currentFolder;
        var selDir = FileGrid.SelectedItems.Cast<BrowserRow>().FirstOrDefault(r => !r.IsParentLink && r.IsDir);
        if (selDir != null && Directory.Exists(selDir.FullPath))
            targetDir = selDir.FullPath;
        try
        {
            ShellOps.OpenTerminalHere(targetDir);
        }
        catch (Exception ex)
        {
            ShowStatusFeedback(ex.Message, StatusTone.Error, LocalizationService.T("status.action.details"), errorDetail: ex.Message);
        }
    }

    private void MenuProperties_Click(object sender, RoutedEventArgs e)
    {
        if (_openArchivePath != null) return;
        var sel = FileGrid.SelectedItems.Cast<BrowserRow>().FirstOrDefault(r => !r.IsParentLink);
        string target = sel?.FullPath ?? _currentFolder;
        if (!string.IsNullOrEmpty(target))
            ShellOps.ShowProperties(this, target);
    }

    private void MenuShowHidden_Click(object sender, RoutedEventArgs e)
    {
        _settings.ShowHiddenFiles = MenuShowHidden.IsChecked;
        _settings.Save();
        if (_openArchivePath == null && Directory.Exists(_currentFolder))
            QuietRefreshCurrentFolder();
    }

    private void ClearCutVisuals()
    {
        if (_cutPaths.Count == 0) return;
        _cutPaths.Clear();
        foreach (var r in _allRows) r.IsCut = false;
    }

    private void MenuCut_Click(object sender, RoutedEventArgs e) => CopyOrCutSelection(isCut: true);
    private void MenuCopy_Click(object sender, RoutedEventArgs e) => CopyOrCutSelection(isCut: false);

    private void CopyOrCutSelection(bool isCut)
    {
        if (_isBusy || _openArchivePath != null) return;
        var paths = FileGrid.SelectedItems.Cast<BrowserRow>()
            .Where(r => !r.IsParentLink)
            .Select(r => r.FullPath)
            .ToList();
        if (paths.Count == 0) return;

        ClearCutVisuals();
        ShellOps.ClipboardSetFiles(paths, isCut);
        if (isCut)
        {
            foreach (string p in paths) _cutPaths.Add(p);
            foreach (var r in _allRows)
                if (_cutPaths.Contains(r.FullPath)) r.IsCut = true;
        }
        ShowStatusFeedback(
            LocalizationService.F(isCut ? "status.cut_items" : "status.copied_items", paths.Count),
            StatusTone.Neutral);
    }

    private async void MenuPaste_Click(object sender, RoutedEventArgs e)
    {
        if (_isBusy || _openArchivePath != null) return;
        var sources = ShellOps.ClipboardGetFiles(out bool isMove);
        if (sources.Count == 0) return;

        bool allSameFolder = sources.All(s =>
            string.Equals(Path.GetDirectoryName(s.TrimEnd('\\')) ?? "", _currentFolder.TrimEnd('\\'), StringComparison.OrdinalIgnoreCase));

        if (allSameFolder && isMove)
        {
            ClearCutVisuals();
            return;
        }

        if (allSameFolder && !isMove)
        {
            string? lastCreated = null;
            try
            {
                foreach (string src in sources)
                    lastCreated = await ShellOps.DuplicatePathAsync(src);
                LoadFolder(_currentFolder, recordHistory: false, selectTargetPath: lastCreated);
                ShowStatusFeedback(LocalizationService.F("status.duplicated", sources.Count), StatusTone.Success);
            }
            catch (Exception ex)
            {
                ShowStatusFeedback(ex.Message, StatusTone.Error, LocalizationService.T("status.action.details"), errorDetail: ex.Message);
            }
            return;
        }

        bool ok = ShellOps.CopyOrMovePaths(this, sources, _currentFolder, isMove);
        if (ok)
        {
            if (isMove)
            {
                ClearCutVisuals();
                try { Clipboard.Clear(); } catch { }
            }
            string? firstDest = Path.Combine(_currentFolder, Path.GetFileName(sources[0].TrimEnd('\\')));
            LoadFolder(_currentFolder, recordHistory: false, selectTargetPath: firstDest);
            ShowStatusFeedback(
                LocalizationService.F(isMove ? "status.moved_items" : "status.pasted_items", sources.Count),
                StatusTone.Success);
        }
    }

    private async void MenuDuplicate_Click(object sender, RoutedEventArgs e)
    {
        if (_isBusy || _openArchivePath != null) return;
        var selected = FileGrid.SelectedItems.Cast<BrowserRow>()
            .Where(r => !r.IsParentLink)
            .Select(r => r.FullPath)
            .ToList();
        if (selected.Count == 0) return;

        try
        {
            string? last = null;
            foreach (string src in selected)
                last = await ShellOps.DuplicatePathAsync(src);
            LoadFolder(_currentFolder, recordHistory: false, selectTargetPath: last);
            ShowStatusFeedback(LocalizationService.F("status.duplicated", selected.Count), StatusTone.Success);
        }
        catch (Exception ex)
        {
            ShowStatusFeedback(ex.Message, StatusTone.Error, LocalizationService.T("status.action.details"), errorDetail: ex.Message);
        }
    }

    private async void CtxCopySha256_Click(object sender, RoutedEventArgs e)
    {
        if (_openArchivePath != null) return;
        var row = FileGrid.SelectedItems.Cast<BrowserRow>().FirstOrDefault(r => !r.IsParentLink && !r.IsDir);
        if (row == null || !File.Exists(row.FullPath)) return;

        ShowStatusFeedback(LocalizationService.T("inspector.hash.computing"), StatusTone.Neutral);
        try
        {
            string hex = await ShellOps.ComputeSha256Async(row.FullPath, _windowCts.Token);
            if (ShellOps.ClipboardSetTextSafe(hex))
                ShowStatusFeedback(LocalizationService.T("status.sha256_copied"), StatusTone.Success);
        }
        catch (Exception ex)
        {
            ShowStatusFeedback(ex.Message, StatusTone.Error, LocalizationService.T("status.action.details"), errorDetail: ex.Message);
        }
    }

    private void MenuSelectAll_Click(object sender, RoutedEventArgs e)
    {
        _suppressSelectionChanged = true;
        try
        {
            FileGrid.SelectAll();
            var parentRow = _visibleRows.FirstOrDefault(x => x.IsParentLink);
            if (parentRow != null)
                FileGrid.SelectedItems.Remove(parentRow);
        }
        finally
        {
            _suppressSelectionChanged = false;
        }
        UpdateStatusBar();
        UpdateCommandStates();
    }

    private void MenuInvertSelection_Click(object sender, RoutedEventArgs e)
    {
        var cur = FileGrid.SelectedItems.Cast<BrowserRow>().ToHashSet();
        _suppressSelectionChanged = true;
        try
        {
            FileGrid.SelectedItems.Clear();
            foreach (var r in _visibleRows.Where(x => !x.IsParentLink && !cur.Contains(x)))
                FileGrid.SelectedItems.Add(r);
        }
        finally
        {
            _suppressSelectionChanged = false;
        }
        UpdateStatusBar();
        UpdateCommandStates();
    }

    private void MenuCopyPath_Click(object sender, RoutedEventArgs e)
    {
        var selected = FileGrid.SelectedItems.Cast<BrowserRow>().Where(r => !r.IsParentLink).ToList();
        string text = selected.Count > 0
            ? string.Join(Environment.NewLine, selected.Select(r => r.FullPath))
            : (_openArchivePath ?? _currentFolder);
        if (string.IsNullOrEmpty(text)) return;
        if (ShellOps.ClipboardSetTextSafe(text))
            ShowStatusFeedback(LocalizationService.T("status.copied_path"), StatusTone.Neutral);
    }

    private void MenuRename_Click(object sender, RoutedEventArgs e)
    {
        if (_isBusy || _openArchivePath != null) return;
        var row = FileGrid.SelectedItems.Cast<BrowserRow>().FirstOrDefault(r => !r.IsParentLink);
        if (row == null) return;

        int selectLen = -1;
        if (!row.IsDir)
        {
            string stripped = VelZipBackend.StripArchiveExtension(row.Name);
            if (stripped.Length < row.Name.Length && stripped.Length > 0)
            {
                selectLen = stripped.Length;
            }
            else
            {
                int dot = row.Name.LastIndexOf('.');
                if (dot > 0) selectLen = dot;
            }
        }

        string? newName = ThemedDialog.ShowPrompt(
            this,
            LocalizationService.T("dialog.prompt.rename_title"),
            LocalizationService.T("dialog.prompt.rename_msg"),
            row.Name,
            selectLen);
        if (string.IsNullOrWhiteSpace(newName) || string.Equals(newName, row.Name, StringComparison.Ordinal))
            return;

        string trimmedRename = newName.Trim();
        if (trimmedRename == "." || trimmedRename == ".." || newName.EndsWith('.') || newName.EndsWith(' ') || newName.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0)
        {
            ShowStatusFeedback(LocalizationService.T("msg.invalid_name"), StatusTone.Warning);
            return;
        }

        try
        {
            string dst = Path.Combine(Path.GetDirectoryName(row.FullPath) ?? _currentFolder, newName);
            if (row.IsDir) Directory.Move(row.FullPath, dst);
            else File.Move(row.FullPath, dst);
            LoadFolder(_currentFolder, recordHistory: false, selectTargetPath: dst);
            ShowStatusFeedback(LocalizationService.F("status.renamed", newName), StatusTone.Success);
        }
        catch (Exception ex)
        {
            ShowStatusFeedback(ex.Message, StatusTone.Error, LocalizationService.T("status.action.details"), errorDetail: ex.Message);
        }
    }

    private void MenuDelete_Click(object sender, RoutedEventArgs e) => DeleteSelection(permanent: false);

    private void DeleteSelection(bool permanent)
    {
        if (_isBusy || _openArchivePath != null) return;
        var selected = FileGrid.SelectedItems.Cast<BrowserRow>().Where(r => !r.IsParentLink).ToList();
        if (selected.Count == 0) return;

        if (permanent)
        {
            if (!ThemedDialog.ShowConfirm(
                this,
                LocalizationService.T("dialog.confirm.delete_title"),
                LocalizationService.F("dialog.confirm.delete_msg", selected.Count)))
                return;
        }

        int firstIdx = _visibleRows.IndexOf(selected[0]);
        var paths = selected.Select(r => r.FullPath).ToList();
        bool ok = ShellOps.RecycleOrDelete(this, paths, permanent);
        if (!ok)
        {
            ShowStatusFeedback(LocalizationService.T("status.failed"), StatusTone.Error);
            return;
        }

        string? nextTarget = null;
        var delSet = paths.ToHashSet(StringComparer.OrdinalIgnoreCase);
        for (int i = firstIdx + 1; i < _visibleRows.Count; i++)
        {
            if (!_visibleRows[i].IsParentLink && !delSet.Contains(_visibleRows[i].FullPath))
            {
                nextTarget = _visibleRows[i].FullPath;
                break;
            }
        }
        if (nextTarget == null)
        {
            for (int i = Math.Min(firstIdx - 1, _visibleRows.Count - 1); i >= 0; i--)
            {
                if (!_visibleRows[i].IsParentLink && !delSet.Contains(_visibleRows[i].FullPath))
                {
                    nextTarget = _visibleRows[i].FullPath;
                    break;
                }
            }
        }

        LoadFolder(_currentFolder, recordHistory: false, selectTargetPath: nextTarget);
        ShowStatusFeedback(
            LocalizationService.F(permanent ? "status.deleted" : "status.recycled", selected.Count),
            StatusTone.Success);
    }

    private void FileGridContextMenu_Opened(object sender, RoutedEventArgs e)
    {
        bool inArchive = _openArchivePath != null;
        bool hasArchive = GetTargetArchivePath() != null;
        var selected = FileGrid.SelectedItems.Cast<BrowserRow>().Where(r => !r.IsParentLink).ToList();
        bool hasSingleFile = !inArchive && selected.Count == 1 && !selected[0].IsDir;

        CtxAdd.Visibility = inArchive ? Visibility.Collapsed : Visibility.Visible;
        CtxExtract.Visibility = hasArchive ? Visibility.Visible : Visibility.Collapsed;
        CtxExtractHere.Visibility = hasArchive ? Visibility.Visible : Visibility.Collapsed;
        CtxConvert.Visibility = hasArchive ? Visibility.Visible : Visibility.Collapsed;
        CtxTest.Visibility = hasArchive ? Visibility.Visible : Visibility.Collapsed;
        CtxInfo.Visibility = (hasArchive || hasSingleFile) ? Visibility.Visible : Visibility.Collapsed;

        CtxFileSep.Visibility = inArchive ? Visibility.Collapsed : Visibility.Visible;
        CtxCut.Visibility = !inArchive && selected.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
        CtxCopy.Visibility = !inArchive && selected.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
        CtxPaste.Visibility = !inArchive ? Visibility.Visible : Visibility.Collapsed;
        CtxDuplicate.Visibility = !inArchive && selected.Count > 0 ? Visibility.Visible : Visibility.Collapsed;

        CtxUtilSep.Visibility = Visibility.Visible;
        CtxCopySha256.Visibility = hasSingleFile ? Visibility.Visible : Visibility.Collapsed;
        CtxOpenTerminal.Visibility = !inArchive ? Visibility.Visible : Visibility.Collapsed;
        CtxRename.Visibility = !inArchive && selected.Count == 1 ? Visibility.Visible : Visibility.Collapsed;
        CtxDelete.Visibility = !inArchive && selected.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
        CtxPropSep.Visibility = !inArchive ? Visibility.Visible : Visibility.Collapsed;
        CtxProperties.Visibility = !inArchive ? Visibility.Visible : Visibility.Collapsed;
    }

    private void FileGrid_PreviewTextInput(object sender, TextCompositionEventArgs e)
    {
        if (Keyboard.FocusedElement is TextBox) return;
        if ((Keyboard.Modifiers & (ModifierKeys.Control | ModifierKeys.Alt)) != 0) return;
        if (string.IsNullOrEmpty(e.Text) || char.IsControl(e.Text[0])) return;
        if (_visibleRows.Count == 0) return;

        long now = Environment.TickCount64;
        if (now - _typeAheadLastTick > 700)
            _typeAheadBuffer = "";
        _typeAheadLastTick = now;

        char ch = e.Text[0];
        bool cycleSameChar = _typeAheadBuffer.Length == 1 &&
            char.ToUpperInvariant(_typeAheadBuffer[0]) == char.ToUpperInvariant(ch);

        if (!cycleSameChar)
            _typeAheadBuffer += ch;

        int curIdx = FileGrid.SelectedItem is BrowserRow cur ? _visibleRows.IndexOf(cur) : -1;
        int startIdx = cycleSameChar ? (curIdx + 1) % _visibleRows.Count : Math.Max(0, curIdx);

        BrowserRow? found = FindTypeAheadMatch(_typeAheadBuffer, startIdx);
        if (found == null && _typeAheadBuffer.Length > 1)
        {
            _typeAheadBuffer = ch.ToString();
            found = FindTypeAheadMatch(_typeAheadBuffer, (curIdx + 1) % _visibleRows.Count);
        }

        if (found != null)
        {
            FileGrid.SelectedItems.Clear();
            FileGrid.SelectedItem = found;
            FileGrid.ScrollIntoView(found);
            FocusSelectedGridRow(found);
            e.Handled = true;
        }
    }

    private BrowserRow? FindTypeAheadMatch(string prefix, int startIdx)
    {
        int n = _visibleRows.Count;
        for (int offset = 0; offset < n; offset++)
        {
            var row = _visibleRows[(startIdx + offset) % n];
            if (row.IsParentLink) continue;
            if (row.Name.StartsWith(prefix, StringComparison.OrdinalIgnoreCase))
                return row;
        }
        return null;
    }

    private void FileGrid_PreviewKeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key is Key.Up or Key.Down or Key.PageUp or Key.PageDown or Key.Home or Key.End)
        {
            _typeAheadBuffer = "";
            return;
        }
        if (e.Key == Key.Enter && Keyboard.Modifiers == ModifierKeys.None)
        {
            OpenSelectedItem();
            e.Handled = true;
        }
        else if (e.Key == Key.Back && Keyboard.Modifiers == ModifierKeys.None)
        {
            BtnUp_Click(this, new RoutedEventArgs());
            e.Handled = true;
        }
    }

    private void Window_PreviewMouseDown(object sender, MouseButtonEventArgs e)
    {
        if (e.ChangedButton == MouseButton.XButton1)
        {
            BtnBack_Click(this, new RoutedEventArgs());
            e.Handled = true;
        }
        else if (e.ChangedButton == MouseButton.XButton2)
        {
            BtnForward_Click(this, new RoutedEventArgs());
            e.Handled = true;
        }
    }

    private void Window_PreviewKeyDown(object sender, KeyEventArgs e)
    {
        bool typingInTextBox = Keyboard.FocusedElement is TextBox;

        if (e.Key == Key.Escape)
        {
            _typeAheadBuffer = "";
            if (AddressBox.Visibility == Visibility.Visible)
            {
                ExitAddressEditMode();
                FileGrid.Focus();
                e.Handled = true;
            }
            else if (!string.IsNullOrEmpty(SearchBox.Text))
            {
                SearchBox.Text = "";
                FileGrid.Focus();
                e.Handled = true;
            }
            else if (_cutPaths.Count > 0)
            {
                ClearCutVisuals();
                e.Handled = true;
            }
            else if (InspectorPanel.Visibility == Visibility.Visible)
            {
                SetInspectorVisible(false);
                e.Handled = true;
            }
        }
        else if (e.Key == Key.F4 && !typingInTextBox)
        {
            EnterAddressEditMode();
            e.Handled = true;
        }
        else if (e.Key == Key.F5)
        {
            BtnRefresh_Click(this, new RoutedEventArgs());
            e.Handled = true;
        }
        else if (e.Key == Key.F2 && !typingInTextBox)
        {
            MenuRename_Click(this, new RoutedEventArgs());
            e.Handled = true;
        }
        else if (e.Key == Key.Delete && !typingInTextBox)
        {
            bool permanent = (Keyboard.Modifiers & ModifierKeys.Shift) != 0;
            DeleteSelection(permanent);
            e.Handled = true;
        }
        else if (Keyboard.Modifiers == ModifierKeys.Control && e.Key == Key.C && !typingInTextBox)
        {
            MenuCopy_Click(this, new RoutedEventArgs());
            e.Handled = true;
        }
        else if (Keyboard.Modifiers == ModifierKeys.Control && e.Key == Key.X && !typingInTextBox)
        {
            MenuCut_Click(this, new RoutedEventArgs());
            e.Handled = true;
        }
        else if (Keyboard.Modifiers == ModifierKeys.Control && e.Key == Key.V && !typingInTextBox)
        {
            MenuPaste_Click(this, new RoutedEventArgs());
            e.Handled = true;
        }
        else if (Keyboard.Modifiers == ModifierKeys.Control && e.Key == Key.D && !typingInTextBox)
        {
            MenuDuplicate_Click(this, new RoutedEventArgs());
            e.Handled = true;
        }
        else if (Keyboard.Modifiers == ModifierKeys.Control && e.Key == Key.H && !typingInTextBox)
        {
            MenuShowHidden.IsChecked = !MenuShowHidden.IsChecked;
            MenuShowHidden_Click(this, new RoutedEventArgs());
            e.Handled = true;
        }
        else if (Keyboard.Modifiers == ModifierKeys.Control && e.Key == Key.O)
        {
            BtnOpenArchive_Click(this, new RoutedEventArgs());
            e.Handled = true;
        }
        else if (Keyboard.Modifiers == ModifierKeys.Control && e.Key == Key.F)
        {
            SearchBox.Focus();
            SearchBox.SelectAll();
            e.Handled = true;
        }
        else if (Keyboard.Modifiers == ModifierKeys.Control && e.Key == Key.L)
        {
            EnterAddressEditMode();
            e.Handled = true;
        }
        else if (Keyboard.Modifiers == (ModifierKeys.Control | ModifierKeys.Shift) && e.Key == Key.N)
        {
            MenuNewFolder_Click(this, new RoutedEventArgs());
            e.Handled = true;
        }
        else if (Keyboard.Modifiers == (ModifierKeys.Control | ModifierKeys.Shift) && e.Key == Key.C)
        {
            MenuCopyPath_Click(this, new RoutedEventArgs());
            e.Handled = true;
        }
        else if (Keyboard.Modifiers == (ModifierKeys.Control | ModifierKeys.Shift) && e.Key == Key.T)
        {
            MenuOpenTerminal_Click(this, new RoutedEventArgs());
            e.Handled = true;
        }
        else if (Keyboard.Modifiers == ModifierKeys.Alt && e.SystemKey == Key.Enter && !typingInTextBox)
        {
            MenuProperties_Click(this, new RoutedEventArgs());
            e.Handled = true;
        }
        else if (Keyboard.Modifiers == ModifierKeys.Alt && e.SystemKey == Key.Left)
        {
            BtnBack_Click(this, new RoutedEventArgs());
            e.Handled = true;
        }
        else if (Keyboard.Modifiers == ModifierKeys.Alt && e.SystemKey == Key.Right)
        {
            BtnForward_Click(this, new RoutedEventArgs());
            e.Handled = true;
        }
        else if (Keyboard.Modifiers == ModifierKeys.Alt && e.SystemKey == Key.Up)
        {
            BtnUp_Click(this, new RoutedEventArgs());
            e.Handled = true;
        }
        else if (Keyboard.Modifiers == (ModifierKeys.Control | ModifierKeys.Shift) && e.Key == Key.A)
        {
            BtnAdd_Click(this, new RoutedEventArgs());
            e.Handled = true;
        }
        else if (Keyboard.Modifiers == (ModifierKeys.Control | ModifierKeys.Shift) && e.Key == Key.E)
        {
            BtnExtract_Click(this, new RoutedEventArgs());
            e.Handled = true;
        }
        else if (Keyboard.Modifiers == ModifierKeys.Control && e.Key == Key.T && !typingInTextBox)
        {
            BtnTest_Click(this, new RoutedEventArgs());
            e.Handled = true;
        }
        else if (Keyboard.Modifiers == ModifierKeys.Control && e.Key == Key.I && !typingInTextBox)
        {
            BtnInfo_Click(this, new RoutedEventArgs());
            e.Handled = true;
        }
    }

    private void MenuExit_Click(object sender, RoutedEventArgs e) => Close();

    private void MenuFocusSearch_Click(object sender, RoutedEventArgs e)
    {
        SearchBox.Focus();
        SearchBox.SelectAll();
    }

    private void MenuFormats_Click(object sender, RoutedEventArgs e)
    {
        var caps = VelZipBackend.Capabilities;
        string body = LocalizationService.F(
            "dialog.formats.body",
            string.Join(", ", caps.CreateExtensions),
            string.Join(", ", caps.OpenExtensions),
            caps.LibarchiveVersion);
        ThemedDialog.ShowInfo(this, LocalizationService.T("dialog.formats.title"), body);
    }

    private void MenuAbout_Click(object sender, RoutedEventArgs e)
    {
        ThemedDialog.ShowInfo(
            this,
            LocalizationService.T("dialog.about.title"),
            LocalizationService.T("dialog.about.body"));
    }

    private void BtnBack_Click(object sender, RoutedEventArgs e)
    {
        if (_backHistory.Count == 0) return;
        SaveCurrentSelectionMemory();
        if (!string.IsNullOrEmpty(_currentFolder))
            _forwardHistory.Push(_currentFolder);
        LoadFolder(_backHistory.Pop(), recordHistory: false);
    }

    private void BtnForward_Click(object sender, RoutedEventArgs e)
    {
        if (_forwardHistory.Count == 0) return;
        SaveCurrentSelectionMemory();
        if (!string.IsNullOrEmpty(_currentFolder))
            _backHistory.Push(_currentFolder);
        LoadFolder(_forwardHistory.Pop(), recordHistory: false);
    }

    private void BtnUp_Click(object sender, RoutedEventArgs e)
    {
        if (_openArchivePath != null)
        {
            if (string.IsNullOrEmpty(_archiveSubDir))
            {
                string exitedArchive = _openArchivePath;
                LoadFolder(_currentFolder, recordHistory: false, selectTargetPath: exitedArchive);
            }
            else
            {
                int idx = _archiveSubDir.LastIndexOf('/');
                string exitedLeaf = idx >= 0 ? _archiveSubDir.Substring(idx + 1) : _archiveSubDir;
                _archiveSubDir = idx > 0 ? _archiveSubDir.Substring(0, idx) : "";
                RenderArchiveVirtualDir(selectEntryName: exitedLeaf);
            }
            return;
        }
        var parent = Directory.GetParent(_currentFolder);
        if (parent != null)
        {
            string exitedDir = _currentFolder;
            LoadFolder(parent.FullName, recordHistory: true, selectTargetPath: exitedDir);
        }
    }

    private void BtnOpenArchive_Click(object sender, RoutedEventArgs e)
    {
        string patterns = string.Join(";", VelZipBackend.Capabilities.OpenExtensions.Select(ext => "*" + ext));
        var dlg = new OpenFileDialog
        {
            Title = LocalizationService.T("picker.open_archive"),
            InitialDirectory = _currentFolder,
            Filter = $"{LocalizationService.T("filter.all_archives")}|{patterns}|VelZip (*.vzip)|*.vzip|{LocalizationService.T("filter.all_files")} (*.*)|*.*",
        };
        if (dlg.ShowDialog(this) == true)
        {
            _currentFolder = Path.GetDirectoryName(dlg.FileName) ?? _currentFolder;
            _ = OpenArchiveAsync(dlg.FileName);
        }
    }

    private void BtnRefresh_Click(object sender, RoutedEventArgs e)
    {
        if (_openArchivePath != null)
            _ = OpenArchiveAsync(_openArchivePath);
        else
            QuietRefreshCurrentFolder();
    }

    private void AddressBox_KeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key == Key.Escape)
        {
            ExitAddressEditMode();
            FileGrid.Focus();
            e.Handled = true;
            return;
        }
        if (e.Key != Key.Enter) return;
        e.Handled = true;

        string resolved = ShellOps.NormalizeAddressInput(AddressBox.Text);
        if (string.IsNullOrEmpty(resolved))
        {
            ExitAddressEditMode();
            FileGrid.Focus();
            return;
        }

        if (Directory.Exists(resolved))
        {
            ExitAddressEditMode();
            LoadFolder(resolved);
            return;
        }

        if (File.Exists(resolved))
        {
            string fullFile = Path.GetFullPath(resolved);
            string? parentDir = Path.GetDirectoryName(fullFile);
            ExitAddressEditMode();
            if (VelZipBackend.IsArchiveFile(fullFile))
            {
                _currentFolder = parentDir ?? _currentFolder;
                _ = OpenArchiveAsync(fullFile);
            }
            else if (!string.IsNullOrEmpty(parentDir) && Directory.Exists(parentDir))
            {
                LoadFolder(parentDir, selectTargetPath: fullFile);
            }
            return;
        }

        AddressBox.BorderBrush = _errBrush;
        AddressBox.Focus();
        AddressBox.SelectAll();
        string? nearest = ShellOps.FindNearestExistingDirectory(resolved);
        ShowStatusFeedback(
            LocalizationService.F("msg.invalid_path", resolved),
            StatusTone.Error,
            actionLabel: nearest != null ? LocalizationService.T("status.action.open_folder") : null,
            actionTarget: nearest);
    }

    private void SearchBox_TextChanged(object sender, TextChangedEventArgs e)
    {
        if (_suppressSearchChanged) return;
        _searchDebounceTimer.Stop();
        _searchDebounceTimer.Start();
    }

    private void FileGrid_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_suppressSelectionChanged) return;
        UpdateStatusBar();
        UpdateCommandStates();
        if (InspectorPanel.Visibility == Visibility.Visible && _openArchivePath == null)
        {
            var sel = FileGrid.SelectedItems.Cast<BrowserRow>().FirstOrDefault(r => !r.IsParentLink);
            if (sel == null) return;
            if (sel.IsArchive && !string.Equals(_inspectedArchivePath, sel.FullPath, StringComparison.OrdinalIgnoreCase))
            {
                _ = ShowArchiveInspectorAsync(sel.FullPath);
            }
            else if (!sel.IsDir && !sel.IsArchive && !string.Equals(_inspectedFilePath, sel.FullPath, StringComparison.OrdinalIgnoreCase))
            {
                ShowFileInspector(sel.FullPath);
            }
        }
    }

    private void DataGridRow_PreviewMouseRightButtonDown(object sender, MouseButtonEventArgs e)
    {
        if (sender is DataGridRow row && !row.IsSelected)
        {
            FileGrid.SelectedItems.Clear();
            row.IsSelected = true;
            row.Focus();
        }
    }

    private void FileGrid_MouseDoubleClick(object sender, MouseButtonEventArgs e)
    {
        if (FindAncestor<DataGridRow>(e.OriginalSource as DependencyObject) == null) return;
        OpenSelectedItem();
    }

    private void CtxOpen_Click(object sender, RoutedEventArgs e) => OpenSelectedItem();

    private async void OpenSelectedItem()
    {
        if (FileGrid.SelectedItem is not BrowserRow row) return;
        if (row.IsParentLink)
        {
            BtnUp_Click(this, new RoutedEventArgs());
            return;
        }
        if (_openArchivePath != null)
        {
            if (row.IsDir)
            {
                _archiveSubDir = row.FullPath;
                RenderArchiveVirtualDir();
            }
            else
            {
                await OpenArchiveEntryPreviewAsync(_openArchivePath, row.FullPath);
            }
            return;
        }
        if (row.IsDir)
        {
            LoadFolder(row.FullPath);
        }
        else if (row.IsArchive)
        {
            await OpenArchiveAsync(row.FullPath);
        }
        else if (File.Exists(row.FullPath))
        {
            try
            {
                ShellOps.OpenWithDefaultApp(row.FullPath);
            }
            catch (Exception ex)
            {
                ShowStatusFeedback(ex.Message, StatusTone.Warning);
            }
        }
    }

    private async Task OpenArchiveEntryPreviewAsync(string archivePath, string entryRelPath)
    {
        if (_isBusy) return;
        if (ShellOps.IsExecutableExtension(entryRelPath))
        {
            if (!ThemedDialog.ShowConfirm(
                this,
                LocalizationService.T("dialog.confirm.exec_title"),
                LocalizationService.F("dialog.confirm.exec_msg", Path.GetFileName(entryRelPath))))
                return;
        }

        try
        {
            if (entryRelPath.Contains(':') || entryRelPath.Contains(".."))
                return;

            var fi = new FileInfo(archivePath);
            byte[] keyBytes = SHA256.HashData(Encoding.UTF8.GetBytes($"{archivePath}|{fi.LastWriteTimeUtc.Ticks}"));
            string cacheKey = Convert.ToHexString(keyBytes)[..12].ToLowerInvariant();
            string cacheDir = Path.Combine(Path.GetTempPath(), "VelZip", "preview", $"{_previewSessionId}_{cacheKey}");
            Directory.CreateDirectory(cacheDir);
            _previewTempDirs.Add(cacheDir);

            string fullBase = Path.GetFullPath(cacheDir).TrimEnd(Path.DirectorySeparatorChar) + Path.DirectorySeparatorChar;
            string targetFile = Path.GetFullPath(Path.Combine(cacheDir, entryRelPath.Replace('/', Path.DirectorySeparatorChar)));
            if (!targetFile.StartsWith(fullBase, StringComparison.OrdinalIgnoreCase))
                return;

            if (!File.Exists(targetFile))
            {
                if (archivePath.EndsWith(".zip", StringComparison.OrdinalIgnoreCase))
                {
                    await Task.Run(() =>
                    {
                        using var zip = ZipFile.OpenRead(archivePath);
                        var entry = zip.GetEntry(entryRelPath) ?? zip.GetEntry(entryRelPath.Replace('/', '\\'));
                        if (entry == null)
                            throw new FileNotFoundException(entryRelPath);
                        string? dir = Path.GetDirectoryName(targetFile);
                        if (!string.IsNullOrEmpty(dir)) Directory.CreateDirectory(dir);
                        entry.ExtractToFile(targetFile, overwrite: true);
                    }, _windowCts.Token);
                }
                else
                {
                    var args = new List<string> { "x", "-o", cacheDir, "--only", entryRelPath, "-y", "--progress-json", "--", archivePath };
                    var res = await RunCliOpAsync(args, LocalizationService.F("status.extracting", Path.GetFileName(archivePath)));
                    if (res is not { Success: true }) return;
                }
            }

            if (File.Exists(targetFile))
            {
                ShellOps.PropagateMarkOfTheWeb(archivePath, targetFile);
                ShellOps.OpenWithDefaultApp(targetFile);
            }
        }
        catch (Exception ex)
        {
            ShowStatusFeedback(ex.Message, StatusTone.Error, LocalizationService.T("status.action.details"), errorDetail: ex.Message);
        }
    }

    private void FileGrid_PreviewMouseLeftButtonDown(object sender, MouseButtonEventArgs e)
    {
        _dragCandidate = false;
        if (_openArchivePath != null || _isBusy) return;
        var row = FindAncestor<DataGridRow>(e.OriginalSource as DependencyObject);
        if (row?.Item is BrowserRow br && !br.IsParentLink && row.IsSelected)
        {
            _dragStartPoint = e.GetPosition(null);
            _dragCandidate = true;
        }
    }

    private void FileGrid_PreviewMouseMove(object sender, MouseEventArgs e)
    {
        if (!_dragCandidate || e.LeftButton != MouseButtonState.Pressed) return;
        Point cur = e.GetPosition(null);
        if (Math.Abs(cur.X - _dragStartPoint.X) < SystemParameters.MinimumHorizontalDragDistance &&
            Math.Abs(cur.Y - _dragStartPoint.Y) < SystemParameters.MinimumVerticalDragDistance)
            return;

        _dragCandidate = false;
        var paths = FileGrid.SelectedItems.Cast<BrowserRow>()
            .Where(r => !r.IsParentLink)
            .Select(r => r.FullPath)
            .ToArray();
        if (paths.Length == 0) return;

        _isInternalDrag = true;
        try
        {
            var data = new DataObject(DataFormats.FileDrop, paths);
            DragDrop.DoDragDrop(FileGrid, data, DragDropEffects.Copy | DragDropEffects.Move);
        }
        finally
        {
            _isInternalDrag = false;
            ClearDragHover();
        }
    }

    private void ClearDragHover()
    {
        if (_dragHoveredRow != null)
        {
            _dragHoveredRow.ClearValue(Control.BackgroundProperty);
            _dragHoveredRow = null;
        }
    }

    private void FileGrid_DragOver(object sender, DragEventArgs e)
    {
        ClearDragHover();
        if (_isBusy || _openArchivePath != null || !e.Data.GetDataPresent(DataFormats.FileDrop))
            return;

        var row = FindAncestor<DataGridRow>(e.OriginalSource as DependencyObject);
        if (row?.Item is BrowserRow br && br.IsDir && Directory.Exists(br.FullPath))
        {
            if (e.Data.GetData(DataFormats.FileDrop) is string[] dropped && dropped.Length > 0)
            {
                string destFull = Path.GetFullPath(br.FullPath).TrimEnd('\\') + "\\";
                bool invalid = dropped.Any(p =>
                {
                    string srcFull = Path.GetFullPath(p).TrimEnd('\\') + "\\";
                    return string.Equals(srcFull, destFull, StringComparison.OrdinalIgnoreCase)
                        || destFull.StartsWith(srcFull, StringComparison.OrdinalIgnoreCase);
                });
                if (invalid)
                {
                    e.Effects = DragDropEffects.None;
                    e.Handled = true;
                    return;
                }

                bool sameDrive = string.Equals(
                    Path.GetPathRoot(dropped[0]),
                    Path.GetPathRoot(br.FullPath),
                    StringComparison.OrdinalIgnoreCase);
                bool ctrl = (e.KeyStates & DragDropKeyStates.ControlKey) != 0;
                e.Effects = sameDrive && !ctrl ? DragDropEffects.Move : DragDropEffects.Copy;
                _dragHoveredRow = row;
                row.Background = _dropHighlightBrush;
                e.Handled = true;
                return;
            }
        }

        if (_isInternalDrag)
        {
            e.Effects = DragDropEffects.None;
            e.Handled = true;
        }
    }

    private void FileGrid_DragLeave(object sender, DragEventArgs e) => ClearDragHover();

    private void FileGrid_Drop(object sender, DragEventArgs e)
    {
        ClearDragHover();
        if (_isBusy || _openArchivePath != null || !e.Data.GetDataPresent(DataFormats.FileDrop))
            return;

        var row = FindAncestor<DataGridRow>(e.OriginalSource as DependencyObject);
        if (row?.Item is BrowserRow br && br.IsDir && Directory.Exists(br.FullPath))
        {
            if (e.Data.GetData(DataFormats.FileDrop) is string[] dropped && dropped.Length > 0)
            {
                string destFull = Path.GetFullPath(br.FullPath).TrimEnd('\\') + "\\";
                bool invalid = dropped.Any(p =>
                {
                    string srcFull = Path.GetFullPath(p).TrimEnd('\\') + "\\";
                    return string.Equals(srcFull, destFull, StringComparison.OrdinalIgnoreCase)
                        || destFull.StartsWith(srcFull, StringComparison.OrdinalIgnoreCase);
                });
                if (invalid)
                {
                    e.Handled = true;
                    return;
                }

                string[] droppedCopy = (string[])dropped.Clone();
                string destDir = br.FullPath;
                bool sameDrive = string.Equals(
                    Path.GetPathRoot(droppedCopy[0]),
                    Path.GetPathRoot(destDir),
                    StringComparison.OrdinalIgnoreCase);
                bool ctrl = (e.KeyStates & DragDropKeyStates.ControlKey) != 0;
                bool isMove = sameDrive && !ctrl;
                e.Handled = true;
                Dispatcher.BeginInvoke(DispatcherPriority.Normal, () =>
                {
                    if (_isClosed) return;
                    if (ShellOps.CopyOrMovePaths(this, droppedCopy, destDir, isMove))
                    {
                        LoadFolder(_currentFolder, recordHistory: false);
                        ShowStatusFeedback(
                            LocalizationService.F(isMove ? "status.moved_items" : "status.pasted_items", droppedCopy.Length),
                            StatusTone.Success);
                    }
                });
                return;
            }
        }

        if (_isInternalDrag)
            e.Handled = true;
    }

    private void Window_DragOver(object sender, DragEventArgs e)
    {
        if (_isInternalDrag)
        {
            e.Effects = DragDropEffects.None;
            e.Handled = true;
            return;
        }
        e.Effects = e.Data.GetDataPresent(DataFormats.FileDrop) ? DragDropEffects.Copy : DragDropEffects.None;
        e.Handled = true;
    }

    private async void Window_Drop(object sender, DragEventArgs e)
    {
        if (_isBusy || _isInternalDrag || !e.Data.GetDataPresent(DataFormats.FileDrop)) return;
        if (e.Data.GetData(DataFormats.FileDrop) is not string[] dropped || dropped.Length == 0) return;

        if (dropped.Length == 1 && File.Exists(dropped[0]) && VelZipBackend.IsArchiveFile(dropped[0]))
        {
            _currentFolder = Path.GetDirectoryName(dropped[0]) ?? _currentFolder;
            await OpenArchiveAsync(dropped[0]);
        }
        else
        {
            if (_openArchivePath != null) LoadFolder(Path.GetDirectoryName(dropped[0]) ?? _currentFolder, recordHistory: false);
            await ShowAddDialogAndRunAsync(dropped.ToList());
        }
    }

    private static T? FindAncestor<T>(DependencyObject? current) where T : DependencyObject
    {
        while (current != null)
        {
            if (current is T match) return match;
            current = VisualTreeHelper.GetParent(current);
        }
        return null;
    }
}

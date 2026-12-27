# VelZip Windows Desktop Client (`desktop/`)

`VelZipGUI` is a native Windows 10/11 file manager and archive explorer written in C# and WPF on .NET 8 with zero external NuGet dependencies.

## Architecture

- **Process isolation**: All compression, extraction, integrity testing, format conversion, and archive listing run in background `velzip.exe` child processes attached to a `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` Win32 Job Object via UTF-8 JSON (`l --json`, `capabilities --json`) and structured stderr progress events (`PROGRESS {...}`).
- **Dynamic format availability**: On startup, `VelZipBackend.LoadCapabilitiesAsync()` probes `velzip capabilities --json` so creation dialogs and file pickers expose only formats supported on the host machine.
- **Native shell integration & preview safety**: Uses narrow Win32/COM interop (`dwmapi.dll` for dark titlebars, `shell32.dll` for Known Folders, COM `IFileOperation` with `FOFX_RECYCLEONDELETE` / `FOF_WANTNUKEWARNING` and long-path support falling back to `SHFileOperationW`, and `ShellExecuteExW` Properties), `PerMonitorV2` DPI awareness (`app.manifest`), async folder loading with single-reset `BulkObservableCollection` updates, `O(1)` indexed archive navigation, single-entry preview extraction (`--only`), and Mark-of-the-Web (`:Zone.Identifier`) propagation.
- **Embedded localization**: All 8 locale dictionaries in `Locales/*.json` are compiled as embedded resources and switched live at runtime through `LocalizationService` (`INotifyPropertyChanged`), persisting user preferences (`language`, `showHiddenFiles`) atomically to `%APPDATA%\VelZip\settings.json`.

## Keyboard Shortcuts

| Shortcut | Action |
| :--- | :--- |
| Type letters / digits | Incremental type-ahead jump (700 ms buffer; repeat single letter cycles matches) |
| `Enter` / Double-click | Open folder, archive, OS default file app, or preview file inside an archive |
| `Backspace` / `Alt+Up` | Go to parent folder (restores selection onto exited folder or archive) |
| `Alt+Left` / `Alt+Right` | Back / Forward history (also mouse `XButton1` / `XButton2`) |
| `Ctrl+L` / `F4` / Click empty address bar | Switch breadcrumb bar to editable address bar (supports `%ENV%`, `~`, quoted paths, direct file selection, and nearest-parent recovery on typos) |
| `Ctrl+F` | Focus live folder filter (`Esc` clears filter) |
| `Ctrl+X` / `Ctrl+C` / `Ctrl+V` | Cut / Copy / Paste files (bidirectional with Windows File Explorer) |
| `Ctrl+D` | Duplicate selected file(s) or folder(s) |
| `F2` | Smart rename (selects filename stem excluding extension) |
| `Del` / `Shift+Del` | Move to Windows Recycle Bin / Permanently delete |
| `Ctrl+Shift+N` | Create new folder |
| `Ctrl+Shift+C` | Copy selected path(s) to clipboard |
| `Ctrl+Shift+T` | Open terminal here (`wt.exe` -> `pwsh.exe` -> `powershell.exe`) |
| `Ctrl+H` | Toggle hidden files (persisted) |
| `Alt+Enter` | Open native Windows Properties dialog |
| `Ctrl+Shift+A` / `Ctrl+Shift+E` / `Ctrl+T` | Add to archive / Extract / Test integrity |
| `Ctrl+I` | Toggle Inspector panel (Archive info or File info with live SHA-256 copy & verify) |
| `Ctrl+O` / `F5` | Open archive / Refresh |

## Localization

Supported languages: `en` (canonical fallback), `tr`, `de`, `es`, `fr`, `zh-CN`, `ja`, `ru`.

To add a new language:
1. Copy `Locales/en.json` to `Locales/<code>.json` and translate all values while preserving `{0}`/`{1}` placeholders.
2. Register the language option in `LocalizationService.SupportedLanguages`.
3. Validate key parity and placeholder consistency:

```powershell
..\scripts\verify-locales.ps1
```

## Building

Requires the .NET 8 SDK (and the .NET 8 Desktop Runtime when running portable builds):

```powershell
cd desktop
dotnet build VelZipGUI.csproj -c Release
dotnet run --project tests/VelZipGUI.Tests.csproj -c Release
```

The project enables `<Nullable>enable</Nullable>`, `<TreatWarningsAsErrors>true</TreatWarningsAsErrors>`, and `PerMonitorV2` DPI awareness via `app.manifest`.

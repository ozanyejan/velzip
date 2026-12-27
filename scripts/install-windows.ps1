param(
    [switch]$ContextMenu,
    [switch]$NoDesktopShortcut
)

$ErrorActionPreference = "Stop"
$ScriptDir = $PSScriptRoot
$Root = Split-Path -Parent $ScriptDir

$VelZipCandidates = @(
    (Join-Path $Root "velzip.exe"),
    (Join-Path $Root "target\release\velzip.exe")
)
$GuiCandidates = @(
    (Join-Path $Root "VelZipGUI.exe"),
    (Join-Path $Root "desktop\bin\Release\net8.0-windows\VelZipGUI.exe")
)

$VelZipExe = $VelZipCandidates | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
if (-not $VelZipExe) {
    throw "velzip.exe not found. Download a release bundle or build with 'cargo build --release' first."
}
$GuiExe = $GuiCandidates | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
$BinDir = (Split-Path -Parent $VelZipExe).TrimEnd('\')

function Set-HkcuValues {
    param(
        [string]$SubKey,
        [hashtable]$Values
    )
    $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey($SubKey)
    try {
        foreach ($entry in $Values.GetEnumerator()) {
            $key.SetValue($entry.Key, $entry.Value, [Microsoft.Win32.RegistryValueKind]::String)
        }
    } finally {
        $key.Close()
    }
}

function Remove-HkcuTree {
    param([string]$SubKey)
    [Microsoft.Win32.Registry]::CurrentUser.DeleteSubKeyTree($SubKey, $false)
}

$envKey = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey("Environment", $true)
if ($envKey) {
    try {
        $rawPath = [string]$envKey.GetValue("Path", "", [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
        $parts = @($rawPath -split ";" | Where-Object { $_ -ne "" })
        $normParts = @($parts | ForEach-Object { $_.TrimEnd('\') })
        if ($normParts -notcontains $BinDir) {
            $newPath = ($parts + $BinDir) -join ";"
            $kind = if ($newPath -like "*%*") {
                [Microsoft.Win32.RegistryValueKind]::ExpandString
            } else {
                [Microsoft.Win32.RegistryValueKind]::String
            }
            $envKey.SetValue("Path", $newPath, $kind)
            Write-Host "[OK] Added to user PATH: $BinDir" -ForegroundColor Green
        } else {
            Write-Host "[OK] Already in user PATH: $BinDir" -ForegroundColor Green
        }
    } finally {
        $envKey.Close()
    }
}

if (-not $NoDesktopShortcut -and $GuiExe) {
    $desktop = [Environment]::GetFolderPath("Desktop")
    $lnkPath = Join-Path $desktop "VelZip.lnk"
    $wsh = New-Object -ComObject WScript.Shell
    try {
        $sc = $wsh.CreateShortcut($lnkPath)
        $sc.TargetPath = $GuiExe
        $sc.WorkingDirectory = Split-Path -Parent $GuiExe
        $sc.IconLocation = "$GuiExe,0"
        $sc.Description = "VelZip Archiver"
        $sc.Save()
    } finally {
        [void][System.Runtime.InteropServices.Marshal]::ReleaseComObject($wsh)
    }
    Write-Host "[OK] Created Desktop shortcut: $lnkPath" -ForegroundColor Green
}

if ($ContextMenu) {
    $iconSpec = if ($GuiExe) { "`"$GuiExe`",0" } else { $null }

    foreach ($legacy in @(
        "Software\Classes\*\shell\VelZipCompress",
        "Software\Classes\*\shell\VelZip",
        "Software\Classes\Directory\shell\VelZipCompress",
        "Software\Classes\Directory\shell\VelZip"
    )) {
        Remove-HkcuTree $legacy
    }

    if ($GuiExe) {
        Set-HkcuValues "Software\Classes\.vzip" @{ "" = "VelZip.Archive" }
        Set-HkcuValues "Software\Classes\VelZip.Archive" @{ "" = "VelZip Archive" }
        Set-HkcuValues "Software\Classes\VelZip.Archive\DefaultIcon" @{ "" = $iconSpec }
        Set-HkcuValues "Software\Classes\VelZip.Archive\shell\open\command" @{ "" = "`"$GuiExe`" `"%1`"" }
    }

    foreach ($scope in @("*", "Directory")) {
        $menuKey = "Software\Classes\$scope\shell\VelZip"
        $menuProps = @{
            "MUIVerb" = "VelZip"
            "SubCommands" = ""
        }
        if ($iconSpec) { $menuProps["Icon"] = $iconSpec }
        Set-HkcuValues $menuKey $menuProps

        if ($GuiExe) {
            $addProps = @{ "MUIVerb" = "Add to archive..." }
            if ($iconSpec) { $addProps["Icon"] = $iconSpec }
            Set-HkcuValues "$menuKey\shell\01_Add" $addProps
            Set-HkcuValues "$menuKey\shell\01_Add\command" @{ "" = "`"$GuiExe`" --add `"%1`"" }
        }

        $compProps = @{ "MUIVerb" = "Compress to .vzip" }
        if ($iconSpec) { $compProps["Icon"] = $iconSpec }
        Set-HkcuValues "$menuKey\shell\02_Compress" $compProps
        Set-HkcuValues "$menuKey\shell\02_Compress\command" @{ "" = "`"$VelZipExe`" a --auto -- `"%1`"" }
    }

    $exts = @(".vzip", ".zip", ".7z", ".rar", ".tar", ".tgz", ".tbz2", ".txz", ".tzst", ".gz", ".bz2", ".xz", ".zst")
    foreach ($ext in $exts) {
        $base = "Software\Classes\SystemFileAssociations\$ext\shell"
        Remove-HkcuTree "$base\VelZipOpen"
        Remove-HkcuTree "$base\VelZipExtractHere"
        Remove-HkcuTree "$base\VelZip"

        $archMenu = "$base\VelZip"
        $archProps = @{
            "MUIVerb" = "VelZip"
            "SubCommands" = ""
        }
        if ($iconSpec) { $archProps["Icon"] = $iconSpec }
        Set-HkcuValues $archMenu $archProps

        if ($GuiExe) {
            $openProps = @{ "MUIVerb" = "Open archive" }
            if ($iconSpec) { $openProps["Icon"] = $iconSpec }
            Set-HkcuValues "$archMenu\shell\01_Open" $openProps
            Set-HkcuValues "$archMenu\shell\01_Open\command" @{ "" = "`"$GuiExe`" `"%1`"" }
        }

        $extHereProps = @{ "MUIVerb" = "Extract here" }
        if ($iconSpec) { $extHereProps["Icon"] = $iconSpec }
        Set-HkcuValues "$archMenu\shell\02_ExtractHere" $extHereProps
        Set-HkcuValues "$archMenu\shell\02_ExtractHere\command" @{ "" = "`"$VelZipExe`" x --here -y -- `"%1`"" }

        if ($GuiExe) {
            $extToProps = @{ "MUIVerb" = "Extract to..." }
            if ($iconSpec) { $extToProps["Icon"] = $iconSpec }
            Set-HkcuValues "$archMenu\shell\03_ExtractTo" $extToProps
            Set-HkcuValues "$archMenu\shell\03_ExtractTo\command" @{ "" = "`"$GuiExe`" --extract `"%1`"" }
        }

        $reCompProps = @{ "MUIVerb" = "Compress to .vzip" }
        if ($iconSpec) { $reCompProps["Icon"] = $iconSpec }
        Set-HkcuValues "$archMenu\shell\04_Compress" $reCompProps
        Set-HkcuValues "$archMenu\shell\04_Compress\command" @{ "" = "`"$VelZipExe`" a --auto -- `"%1`"" }
    }

    try {
        Add-Type -Namespace VelZipInstall -Name ShellNotify -MemberDefinition '[System.Runtime.InteropServices.DllImport("shell32.dll")] public static extern void SHChangeNotify(int wEventId, uint uFlags, System.IntPtr dwItem1, System.IntPtr dwItem2);' -ErrorAction SilentlyContinue
        [VelZipInstall.ShellNotify]::SHChangeNotify(0x08000000, 0, [System.IntPtr]::Zero, [System.IntPtr]::Zero)
    } catch {
    }
    Write-Host "[OK] Registered Windows Explorer integration." -ForegroundColor Green
}

Write-Host "Installation complete." -ForegroundColor Cyan

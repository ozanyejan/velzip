$ErrorActionPreference = "Stop"
$ScriptDir = $PSScriptRoot
$Root = Split-Path -Parent $ScriptDir

$Candidates = @(
    $Root.TrimEnd('\'),
    (Join-Path $Root "target\release").TrimEnd('\')
)

$envKey = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey("Environment", $true)
if ($envKey) {
    try {
        $rawPath = [string]$envKey.GetValue("Path", "", [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
        if ($rawPath) {
            $parts = @($rawPath -split ";" | Where-Object { $_ -ne "" -and ($Candidates -notcontains $_.TrimEnd('\')) })
            $newPath = $parts -join ";"
            $kind = if ($newPath -like "*%*") {
                [Microsoft.Win32.RegistryValueKind]::ExpandString
            } else {
                [Microsoft.Win32.RegistryValueKind]::String
            }
            $envKey.SetValue("Path", $newPath, $kind)
            Write-Host "[OK] Cleaned user PATH." -ForegroundColor Green
        }
    } finally {
        $envKey.Close()
    }
}

$lnkPath = Join-Path ([Environment]::GetFolderPath("Desktop")) "VelZip.lnk"
if (Test-Path -LiteralPath $lnkPath) {
    Remove-Item -LiteralPath $lnkPath -Force
    Write-Host "[OK] Removed Desktop shortcut." -ForegroundColor Green
}

$regKeys = @(
    "Software\Classes\.vzip",
    "Software\Classes\VelZip.Archive",
    "Software\Classes\*\shell\VelZip",
    "Software\Classes\*\shell\VelZipCompress",
    "Software\Classes\Directory\shell\VelZip",
    "Software\Classes\Directory\shell\VelZipCompress"
)
$exts = @(".vzip", ".zip", ".7z", ".rar", ".tar", ".tgz", ".tbz2", ".txz", ".tzst", ".gz", ".bz2", ".xz", ".zst")
foreach ($ext in $exts) {
    $regKeys += "Software\Classes\SystemFileAssociations\$ext\shell\VelZip"
    $regKeys += "Software\Classes\SystemFileAssociations\$ext\shell\VelZipOpen"
    $regKeys += "Software\Classes\SystemFileAssociations\$ext\shell\VelZipExtractHere"
}

foreach ($key in $regKeys) {
    [Microsoft.Win32.Registry]::CurrentUser.DeleteSubKeyTree($key, $false)
}

try {
    Add-Type -Namespace VelZipUninstall -Name ShellNotify -MemberDefinition '[System.Runtime.InteropServices.DllImport("shell32.dll")] public static extern void SHChangeNotify(int wEventId, uint uFlags, System.IntPtr dwItem1, System.IntPtr dwItem2);' -ErrorAction SilentlyContinue
    [VelZipUninstall.ShellNotify]::SHChangeNotify(0x08000000, 0, [System.IntPtr]::Zero, [System.IntPtr]::Zero)
} catch {
}

Write-Host "[OK] Removed Windows Explorer integration." -ForegroundColor Green

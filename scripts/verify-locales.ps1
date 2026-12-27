$ErrorActionPreference = "Stop"
$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$Root = Split-Path -Parent $ScriptDir
$LocalesDir = Join-Path $Root "desktop\Locales"

$EnPath = Join-Path $LocalesDir "en.json"
if (-not (Test-Path $EnPath)) {
    throw "Canonical locale file not found: $EnPath"
}

$enObj = Get-Content $EnPath -Raw -Encoding UTF8 | ConvertFrom-Json
$enKeys = @($enObj.PSObject.Properties | ForEach-Object { $_.Name }) | Sort-Object

function Get-Placeholders([string]$s) {
    $m = [regex]::Matches($s, '\{\d+\}')
    return ($m | ForEach-Object { $_.Value } | Sort-Object -Unique) -join ','
}

$files = Get-ChildItem $LocalesDir -Filter "*.json"
$errors = 0

foreach ($f in $files) {
    $obj = Get-Content $f.FullName -Raw -Encoding UTF8 | ConvertFrom-Json
    $keys = @($obj.PSObject.Properties | ForEach-Object { $_.Name }) | Sort-Object
    $missing = $enKeys | Where-Object { $keys -notcontains $_ }
    $extra = $keys | Where-Object { $enKeys -notcontains $_ }
    if ($missing.Count -gt 0) {
        Write-Error "$($f.Name): missing keys: $($missing -join ', ')"
        $errors++
    }
    if ($extra.Count -gt 0) {
        Write-Error "$($f.Name): extra keys: $($extra -join ', ')"
        $errors++
    }
    foreach ($k in $enKeys) {
        if ($keys -contains $k) {
            $pEn = Get-Placeholders $enObj.$k
            $pCur = Get-Placeholders $obj.$k
            if ($pEn -ne $pCur) {
                Write-Error "$($f.Name) [$k]: placeholder mismatch (expected '$pEn', got '$pCur')"
                $errors++
            }
        }
    }
}

if ($errors -gt 0) {
    exit 1
}
Write-Host "[OK] Verified $($files.Count) locale files ($($enKeys.Count) keys each)." -ForegroundColor Green

using System.IO;
using System.Reflection;
using System.Text.Json;
using System.Text.RegularExpressions;
using VelZipGUI;

int passed = 0;
int failed = 0;

void Assert(bool cond, string name)
{
    if (cond)
    {
        passed++;
        Console.WriteLine($"  [PASS] {name}");
    }
    else
    {
        failed++;
        Console.Error.WriteLine($"  [FAIL] {name}");
    }
}

Console.WriteLine("Running VelZipGUI zero-dependency unit tests...");

string[] dangerous =
{
    "setup.exe", "script.ps1", "shortcut.lnk", "macro.docm", "payload.jar",
    "invoice.exe ", "invoice.exe.", "run.bat  ", "link.url.", "disk.iso",
    "installer.msix", "sheet.xlsm", "help.chm", "app.hta", "lib.dll"
};
foreach (string d in dangerous)
    Assert(ShellOps.IsExecutableExtension(d), $"IsExecutableExtension blocks '{d}'");

string[] safe = { "readme.txt", "data.json", "photo.png", "archive.vzip", "source.rs" };
foreach (string s in safe)
    Assert(!ShellOps.IsExecutableExtension(s), $"IsExecutableExtension allows '{s}'");

Assert(VelZipBackend.IsArchiveFile("backup.vzip"), "IsArchiveFile .vzip");
Assert(VelZipBackend.IsArchiveFile("bundle.tar.zst"), "IsArchiveFile .tar.zst");
Assert(!VelZipBackend.IsArchiveFile("notes.txt"), "IsArchiveFile rejects .txt");
Assert(VelZipBackend.StripArchiveExtension("release.tar.gz") == "release", "StripArchiveExtension .tar.gz");
Assert(VelZipBackend.StripArchiveExtension("data.vzip") == "data", "StripArchiveExtension .vzip");
Assert(VelZipBackend.FormatBytes(512) == "512 B", "FormatBytes B");
Assert(VelZipBackend.FormatBytes(1024UL * 1024 * 1024 * 1024).EndsWith("TB"), "FormatBytes TB");

Assert(ShellOps.NormalizeAddressInput("  \"C:/Windows/System32\"  ") == @"C:\Windows\System32", "NormalizeAddressInput trims quotes and normalizes slashes");
Assert(ShellOps.NormalizeAddressInput("C:") == @"C:\", "NormalizeAddressInput appends backslash to bare drive");
Assert(ShellOps.NormalizeAddressInput("%TEMP%") == Environment.ExpandEnvironmentVariables("%TEMP%"), "NormalizeAddressInput expands environment variables");
Assert(ShellOps.NormalizeAddressInput("~") == Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), "NormalizeAddressInput expands tilde");
Assert(
    string.Equals(
        ShellOps.FindNearestExistingDirectory(Path.Combine(Path.GetTempPath(), "velzip_missing_a", "missing_b")),
        Path.GetTempPath().TrimEnd('\\'),
        StringComparison.OrdinalIgnoreCase),
    "FindNearestExistingDirectory walks up to existing ancestor");
Assert(ShellOps.FindNearestExistingDirectory("not::a::real::path::???") == null, "FindNearestExistingDirectory returns null for invalid root");

string tmpDir = Path.Combine(Path.GetTempPath(), $"velzip_gui_tests_{Environment.ProcessId}_{Guid.NewGuid():N}");
Directory.CreateDirectory(tmpDir);
try
{
    string abcPath = Path.Combine(tmpDir, "abc.txt");
    File.WriteAllText(abcPath, "abc");
    string sha = await ShellOps.ComputeSha256Async(abcPath, CancellationToken.None);
    Assert(
        sha == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        "ComputeSha256Async matches NIST SHA-256('abc')");

    string dup = await ShellOps.DuplicatePathAsync(abcPath, CancellationToken.None);
    Assert(File.Exists(dup) && File.ReadAllText(dup) == "abc", "DuplicatePathAsync creates exact copy");
    string dup2 = ShellOps.GetUniqueCopyPath(abcPath);
    Assert(dup2.Contains("Copy (2)"), "GetUniqueCopyPath increments copy suffix");
}
finally
{
    try { Directory.Delete(tmpDir, recursive: true); } catch { }
}

Assembly guiAsm = typeof(LocalizationService).Assembly;
string[] localeNames = guiAsm.GetManifestResourceNames()
    .Where(n => n.EndsWith(".json", StringComparison.OrdinalIgnoreCase))
    .OrderBy(n => n, StringComparer.Ordinal)
    .ToArray();
Assert(localeNames.Length == 8, $"All 8 embedded locales present (found {localeNames.Length})");

Dictionary<string, string>? enDict = null;
var placeholderRx = new Regex(@"\{\d+\}");
string[] topMenuKeys = { "menu.file", "menu.edit", "menu.commands", "menu.view", "menu.options", "menu.help" };

foreach (string resName in localeNames)
{
    using Stream s = guiAsm.GetManifestResourceStream(resName)!;
    var dict = JsonSerializer.Deserialize<Dictionary<string, string>>(s)!;
    if (resName.EndsWith(".en.json", StringComparison.OrdinalIgnoreCase))
        enDict = dict;

    var mnemonics = new HashSet<char>();
    bool mnemonicCollision = false;
    foreach (string mk in topMenuKeys)
    {
        if (dict.TryGetValue(mk, out string? val))
        {
            int idx = val.IndexOf('_');
            if (idx >= 0 && idx + 1 < val.Length)
            {
                char ch = char.ToUpperInvariant(val[idx + 1]);
                if (!mnemonics.Add(ch))
                    mnemonicCollision = true;
            }
        }
    }
    Assert(!mnemonicCollision, $"No duplicate top-level menu access keys in {resName}");
}

Assert(enDict != null && enDict.Count >= 200, "English canonical locale loaded");
foreach (string resName in localeNames)
{
    using Stream s = guiAsm.GetManifestResourceStream(resName)!;
    var dict = JsonSerializer.Deserialize<Dictionary<string, string>>(s)!;
    bool sameKeys = enDict!.Keys.All(dict.ContainsKey) && dict.Count == enDict.Count;
    bool samePlaceholders = enDict.All(kv =>
    {
        var a = placeholderRx.Matches(kv.Value).Select(m => m.Value).OrderBy(x => x).ToArray();
        var b = placeholderRx.Matches(dict[kv.Key]).Select(m => m.Value).OrderBy(x => x).ToArray();
        return a.SequenceEqual(b);
    });
    Assert(sameKeys && samePlaceholders, $"Locale key & placeholder parity for {resName}");
}

Console.WriteLine($"VelZipGUI.Tests summary: {passed} passed, {failed} failed.");
return failed == 0 ? 0 : 1;

using System.Diagnostics;
using System.IO;
using System.Text;
using System.Text.Json;

namespace VelZipGUI;

public sealed class ArchiveEntryModel
{
    public string Path { get; set; } = "";
    public bool IsDir { get; set; }
    public ulong OrigSize { get; set; }
    public ulong Mtime { get; set; }
    public string Method { get; set; } = "";
    public string Sha256 { get; set; } = "-";
}

public sealed class ArchiveInfoModel
{
    public string Format { get; set; } = "";
    public string Method { get; set; } = "";
    public ulong ArchiveSize { get; set; }
    public ulong TotalOrigSize { get; set; }
    public int NumFiles { get; set; }
    public int NumDirs { get; set; }
    public List<ArchiveEntryModel> Entries { get; set; } = new();
}

public sealed class CapabilitiesModel
{
    public string LibarchiveVersion { get; set; } = "0.0";
    public List<string> CreateExtensions { get; set; } = new() { ".vzip" };
    public List<string> OpenExtensions { get; set; } = new() { ".vzip" };
}

public sealed class CommandResult
{
    public int ExitCode { get; init; }
    public string StdOut { get; init; } = "";
    public string StdErr { get; init; } = "";
    public bool Success => ExitCode == 0;
}

public static class VelZipBackend
{
    public static CapabilitiesModel Capabilities { get; private set; } = new()
    {
        CreateExtensions = new() { ".vzip", ".zip", ".7z", ".tar.zst", ".tar.xz", ".tar.gz", ".tar.bz2", ".tar" },
        OpenExtensions = new() { ".vzip", ".zip", ".7z", ".rar", ".tar.gz", ".tgz", ".tar.bz2", ".tbz2", ".tar.xz", ".txz", ".tar.zst", ".tzst", ".tar" },
    };

    public static bool IsArchiveFile(string path)
    {
        string lower = path.ToLowerInvariant();
        foreach (string ext in Capabilities.OpenExtensions)
        {
            if (lower.EndsWith(ext, StringComparison.Ordinal))
                return true;
        }
        return false;
    }

    public static string StripArchiveExtension(string path)
    {
        string lower = path.ToLowerInvariant();
        foreach (string ext in Capabilities.OpenExtensions.OrderByDescending(e => e.Length))
        {
            if (lower.EndsWith(ext, StringComparison.Ordinal))
                return path.Substring(0, path.Length - ext.Length);
        }
        return path;
    }

    public static string FindVelZipExe()
    {
        string baseDir = AppContext.BaseDirectory;
        string[] candidates =
        {
            Path.Combine(baseDir, "velzip.exe"),
            Path.GetFullPath(Path.Combine(baseDir, "..", "..", "..", "..", "target", "release", "velzip.exe")),
            Path.GetFullPath(Path.Combine(baseDir, "..", "..", "..", "target", "release", "velzip.exe")),
            Path.GetFullPath(Path.Combine(baseDir, "..", "target", "release", "velzip.exe")),
        };
        foreach (string c in candidates)
        {
            if (File.Exists(c))
                return c;
        }
        string? onPath = ShellOps.FindOnPath("velzip.exe");
        if (onPath != null)
            return onPath;
        throw new FileNotFoundException("velzip.exe not found alongside application or on PATH.");
    }

    public static async Task LoadCapabilitiesAsync(CancellationToken ct = default)
    {
        try
        {
            var res = await RunAsync(new[] { "capabilities", "--json" }, null, ct).ConfigureAwait(false);
            if (!res.Success || string.IsNullOrWhiteSpace(res.StdOut)) return;

            using var doc = JsonDocument.Parse(res.StdOut);
            var root = doc.RootElement;
            var caps = new CapabilitiesModel
            {
                LibarchiveVersion = root.GetProperty("libarchive_version").GetString() ?? "0.0",
                CreateExtensions = root.GetProperty("create_extensions").EnumerateArray()
                    .Select(e => e.GetString() ?? "")
                    .Where(s => s.Length > 0)
                    .ToList(),
                OpenExtensions = root.GetProperty("open_extensions").EnumerateArray()
                    .Select(e => e.GetString() ?? "")
                    .Where(s => s.Length > 0)
                    .ToList(),
            };
            if (caps.CreateExtensions.Count > 0)
                Capabilities = caps;
        }
        catch
        {
        }
    }

    public static string FormatBytes(ulong bytes)
    {
        if (bytes < 1024) return $"{bytes} B";
        if (bytes < 1024 * 1024) return $"{bytes / 1024.0:F1} KB";
        if (bytes < 1024UL * 1024 * 1024) return $"{bytes / (1024.0 * 1024.0):F2} MB";
        if (bytes < 1024UL * 1024 * 1024 * 1024) return $"{bytes / (1024.0 * 1024.0 * 1024.0):F2} GB";
        return $"{bytes / (1024.0 * 1024.0 * 1024.0 * 1024.0):F2} TB";
    }

    public static async Task<CommandResult> RunAsync(
        IEnumerable<string> args,
        IProgress<(int Pct, int Done, int Total, double Elapsed)>? progress = null,
        CancellationToken ct = default)
    {
        string exe = FindVelZipExe();
        var psi = new ProcessStartInfo
        {
            FileName = exe,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
            UseShellExecute = false,
            CreateNoWindow = true,
            StandardOutputEncoding = Encoding.UTF8,
            StandardErrorEncoding = Encoding.UTF8,
        };
        foreach (string a in args)
        {
            psi.ArgumentList.Add(a);
        }

        using var proc = new Process { StartInfo = psi, EnableRaisingEvents = true };
        var stdout = new StringBuilder();
        var stderr = new StringBuilder();
        var outDone = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
        var errDone = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);

        proc.OutputDataReceived += (_, e) =>
        {
            if (e.Data == null)
            {
                outDone.TrySetResult(true);
                return;
            }
            stdout.AppendLine(e.Data);
        };
        proc.ErrorDataReceived += (_, e) =>
        {
            if (e.Data == null)
            {
                errDone.TrySetResult(true);
                return;
            }
            if (e.Data.StartsWith("PROGRESS ", StringComparison.Ordinal))
            {
                try
                {
                    using var doc = JsonDocument.Parse(e.Data.Substring(9));
                    var root = doc.RootElement;
                    progress?.Report((
                        root.GetProperty("pct").GetInt32(),
                        root.GetProperty("done").GetInt32(),
                        root.GetProperty("total").GetInt32(),
                        root.GetProperty("elapsed").GetDouble()));
                }
                catch
                {
                }
            }
            else
            {
                stderr.AppendLine(e.Data);
            }
        };

        proc.Start();
        ShellOps.AttachChildProcess(proc);
        proc.BeginOutputReadLine();
        proc.BeginErrorReadLine();

        using var reg = ct.Register(() =>
        {
            try { if (!proc.HasExited) proc.Kill(entireProcessTree: true); } catch { }
        });

        await proc.WaitForExitAsync(ct).ConfigureAwait(false);
        await Task.WhenAny(Task.WhenAll(outDone.Task, errDone.Task), Task.Delay(2000, CancellationToken.None)).ConfigureAwait(false);

        return new CommandResult
        {
            ExitCode = proc.ExitCode,
            StdOut = stdout.ToString().Trim(),
            StdErr = stderr.ToString().Trim(),
        };
    }

    public static async Task<ArchiveInfoModel> InspectArchiveAsync(string archivePath, CancellationToken ct = default)
    {
        var res = await RunAsync(new[] { "l", "--json", "--", archivePath }, null, ct).ConfigureAwait(false);
        if (!res.Success)
            throw new InvalidOperationException(string.IsNullOrWhiteSpace(res.StdErr) ? res.StdOut : res.StdErr);

        using var doc = JsonDocument.Parse(res.StdOut);
        var root = doc.RootElement;
        var info = new ArchiveInfoModel
        {
            Format = root.GetProperty("format").GetString() ?? "",
            Method = root.GetProperty("method").GetString() ?? "",
            ArchiveSize = root.GetProperty("archive_size").GetUInt64(),
            TotalOrigSize = root.GetProperty("total_orig_size").GetUInt64(),
            NumFiles = root.GetProperty("num_files").GetInt32(),
            NumDirs = root.GetProperty("num_dirs").GetInt32(),
        };
        foreach (var el in root.GetProperty("entries").EnumerateArray())
        {
            info.Entries.Add(new ArchiveEntryModel
            {
                Path = el.GetProperty("path").GetString() ?? "",
                IsDir = el.GetProperty("is_dir").GetBoolean(),
                OrigSize = el.GetProperty("orig_size").GetUInt64(),
                Mtime = el.GetProperty("mtime").GetUInt64(),
                Method = el.GetProperty("method").GetString() ?? "",
                Sha256 = el.GetProperty("sha256").GetString() ?? "-",
            });
        }
        return info;
    }
}

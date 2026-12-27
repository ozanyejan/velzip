using System.Collections.Specialized;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Windows;
using System.Windows.Interop;

namespace VelZipGUI;

public static class ShellOps
{
    private const uint FoMove = 1;
    private const uint FoCopy = 2;
    private const uint FoDelete = 3;

    private const ushort FofRenameOnCollision = 0x0008;
    private const ushort FofNoConfirmation = 0x0010;
    private const ushort FofAllowUndo = 0x0040;
    private const ushort FofSilent = 0x0004;
    private const ushort FofNoErrorUi = 0x0400;
    private const ushort FofWantNukeWarning = 0x4000;

    private const uint SeeMaskInvokeIdList = 0x0000000C;
    private const int SwShow = 5;

    private const uint FofxRecycleOnDelete = 0x00080000;
    private static readonly Guid ClsidFileOperation = new("3ad05575-8857-4850-9277-11b85bdb8e09");
    private static readonly Guid IidIShellItem = new("43826d1e-e718-42ee-bc55-a1e261c37bfe");

    private const int JobObjectExtendedLimitInformation = 9;
    private const uint JobObjectLimitKillOnJobClose = 0x00002000;

    private static readonly IntPtr _childJobHandle = CreateChildProcessJob();

    private static readonly HashSet<string> ExecutableExts = new(StringComparer.OrdinalIgnoreCase)
    {
        ".exe", ".msi", ".msp", ".mst", ".msix", ".msixbundle", ".appx", ".appxbundle", ".appinstaller",
        ".bat", ".cmd", ".ps1", ".ps2", ".psm1", ".psd1", ".ps1xml", ".vbs", ".vbe", ".js", ".jse",
        ".wsf", ".wsh", ".wsc", ".scr", ".com", ".reg", ".hta", ".pif", ".cpl", ".lnk", ".url",
        ".jar", ".jnlp", ".msc", ".chm", ".iso", ".img", ".vhd", ".vhdx", ".py", ".pyw", ".inf",
        ".sct", ".scf", ".library-ms", ".search-ms", ".searchConnector-ms", ".settingcontent-ms",
        ".diagcab", ".xll", ".xlam", ".docm", ".xlsm", ".pptm", ".ade", ".adp", ".mdb", ".accde",
        ".dll", ".ocx"
    };

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct ShFileOpStruct64
    {
        public IntPtr hwnd;
        public uint wFunc;
        [MarshalAs(UnmanagedType.LPWStr)]
        public string pFrom;
        [MarshalAs(UnmanagedType.LPWStr)]
        public string? pTo;
        public ushort fFlags;
        [MarshalAs(UnmanagedType.Bool)]
        public bool fAnyOperationsAborted;
        public IntPtr hNameMappings;
        [MarshalAs(UnmanagedType.LPWStr)]
        public string? lpszProgressTitle;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1, CharSet = CharSet.Unicode)]
    private struct ShFileOpStruct32
    {
        public IntPtr hwnd;
        public uint wFunc;
        [MarshalAs(UnmanagedType.LPWStr)]
        public string pFrom;
        [MarshalAs(UnmanagedType.LPWStr)]
        public string? pTo;
        public ushort fFlags;
        [MarshalAs(UnmanagedType.Bool)]
        public bool fAnyOperationsAborted;
        public IntPtr hNameMappings;
        [MarshalAs(UnmanagedType.LPWStr)]
        public string? lpszProgressTitle;
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct ShellExecuteInfoW
    {
        public int cbSize;
        public uint fMask;
        public IntPtr hwnd;
        [MarshalAs(UnmanagedType.LPWStr)]
        public string? lpVerb;
        [MarshalAs(UnmanagedType.LPWStr)]
        public string? lpFile;
        [MarshalAs(UnmanagedType.LPWStr)]
        public string? lpParameters;
        [MarshalAs(UnmanagedType.LPWStr)]
        public string? lpDirectory;
        public int nShow;
        public IntPtr hInstApp;
        public IntPtr lpIDList;
        [MarshalAs(UnmanagedType.LPWStr)]
        public string? lpClass;
        public IntPtr hkeyClass;
        public uint dwHotKey;
        public IntPtr hIconOrMonitor;
        public IntPtr hProcess;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct JobObjectBasicLimitInformation
    {
        public long PerProcessUserTimeLimit;
        public long PerJobUserTimeLimit;
        public uint LimitFlags;
        public UIntPtr MinimumWorkingSetSize;
        public UIntPtr MaximumWorkingSetSize;
        public uint ActiveProcessLimit;
        public UIntPtr Affinity;
        public uint PriorityClass;
        public uint SchedulingClass;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct IoCounters
    {
        public ulong ReadOperationCount;
        public ulong WriteOperationCount;
        public ulong OtherOperationCount;
        public ulong ReadTransferCount;
        public ulong WriteTransferCount;
        public ulong OtherTransferCount;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct JobObjectExtendedLimitInformationStruct
    {
        public JobObjectBasicLimitInformation BasicLimitInformation;
        public IoCounters IoInfo;
        public UIntPtr ProcessMemoryLimit;
        public UIntPtr JobMemoryLimit;
        public UIntPtr PeakProcessMemoryUsed;
        public UIntPtr PeakJobMemoryUsed;
    }

    [ComImport]
    [Guid("43826d1e-e718-42ee-bc55-a1e261c37bfe")]
    [InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IShellItem
    {
    }

    [ComImport]
    [Guid("947aab5f-0a5c-4c13-b4d6-4bf7836fc9f6")]
    [InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IFileOperation
    {
        uint Advise(IntPtr pfops, out uint pdwCookie);
        uint Unadvise(uint dwCookie);
        uint SetOperationFlags(uint dwOperationFlags);
        uint SetProgressMessage([MarshalAs(UnmanagedType.LPWStr)] string pszMessage);
        uint SetProgressDialog(IntPtr popd);
        uint SetProperties(IntPtr pproparray);
        uint SetOwnerWindow(IntPtr hwndOwner);
        uint ApplyPropertiesToItem(IShellItem psiItem);
        uint ApplyPropertiesToItems(IntPtr punkItems);
        uint RenameItem(IShellItem psiItem, [MarshalAs(UnmanagedType.LPWStr)] string pszNewName, IntPtr pfopsItem);
        uint RenameItems(IntPtr pUnkItems, [MarshalAs(UnmanagedType.LPWStr)] string pszNewName);
        uint MoveItem(IShellItem psiItem, IShellItem psiDestinationFolder, [MarshalAs(UnmanagedType.LPWStr)] string? pszNewName, IntPtr pfopsItem);
        uint MoveItems(IntPtr punkItems, IShellItem psiDestinationFolder);
        uint CopyItem(IShellItem psiItem, IShellItem psiDestinationFolder, [MarshalAs(UnmanagedType.LPWStr)] string? pszCopyName, IntPtr pfopsItem);
        uint CopyItems(IntPtr punkItems, IShellItem psiDestinationFolder);
        uint DeleteItem(IShellItem psiItem, IntPtr pfopsItem);
        uint DeleteItems(IntPtr punkItems);
        uint NewItem(IShellItem psiDestinationFolder, uint dwFileAttributes, [MarshalAs(UnmanagedType.LPWStr)] string pszName, [MarshalAs(UnmanagedType.LPWStr)] string? pszTemplateName, IntPtr pfopsItem);
        uint PerformOperations();
        uint GetAnyOperationsAborted([MarshalAs(UnmanagedType.Bool)] out bool pfAnyOperationsAborted);
    }

    [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
    private static extern int SHCreateItemFromParsingName(
        [MarshalAs(UnmanagedType.LPWStr)] string pszPath,
        IntPtr pbc,
        in Guid riid,
        [MarshalAs(UnmanagedType.Interface)] out IShellItem ppv);

    [DllImport("shell32.dll", EntryPoint = "SHFileOperationW", CharSet = CharSet.Unicode)]
    private static extern int SHFileOperation64(ref ShFileOpStruct64 lpFileOp);

    [DllImport("shell32.dll", EntryPoint = "SHFileOperationW", CharSet = CharSet.Unicode)]
    private static extern int SHFileOperation32(ref ShFileOpStruct32 lpFileOp);

    [DllImport("shell32.dll", EntryPoint = "ShellExecuteExW", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool ShellExecuteEx(ref ShellExecuteInfoW lpExecInfo);

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern IntPtr CreateJobObjectW(IntPtr lpJobAttributes, string? lpName);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetInformationJobObject(
        IntPtr hJob,
        int jobObjectInformationClass,
        ref JobObjectExtendedLimitInformationStruct lpJobObjectInformation,
        uint cbJobObjectInformationLength);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool AssignProcessToJobObject(IntPtr hJob, IntPtr hProcess);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CloseHandle(IntPtr hObject);

    private static IntPtr CreateChildProcessJob()
    {
        try
        {
            IntPtr hJob = CreateJobObjectW(IntPtr.Zero, null);
            if (hJob == IntPtr.Zero) return IntPtr.Zero;
            var info = new JobObjectExtendedLimitInformationStruct
            {
                BasicLimitInformation = new JobObjectBasicLimitInformation
                {
                    LimitFlags = JobObjectLimitKillOnJobClose,
                },
            };
            if (!SetInformationJobObject(
                    hJob,
                    JobObjectExtendedLimitInformation,
                    ref info,
                    (uint)Marshal.SizeOf<JobObjectExtendedLimitInformationStruct>()))
            {
                CloseHandle(hJob);
                return IntPtr.Zero;
            }
            return hJob;
        }
        catch
        {
            return IntPtr.Zero;
        }
    }

    public static void AttachChildProcess(Process proc)
    {
        if (_childJobHandle == IntPtr.Zero) return;
        try
        {
            AssignProcessToJobObject(_childJobHandle, proc.Handle);
        }
        catch
        {
        }
    }

    private static bool ExecuteFileOp(IntPtr hwnd, uint func, string from, string? to, ushort flags)
    {
        if (IntPtr.Size == 8)
        {
            var op = new ShFileOpStruct64
            {
                hwnd = hwnd,
                wFunc = func,
                pFrom = from,
                pTo = to,
                fFlags = flags,
            };
            int rc = SHFileOperation64(ref op);
            return rc == 0 && !op.fAnyOperationsAborted;
        }
        else
        {
            var op = new ShFileOpStruct32
            {
                hwnd = hwnd,
                wFunc = func,
                pFrom = from,
                pTo = to,
                fFlags = flags,
            };
            int rc = SHFileOperation32(ref op);
            return rc == 0 && !op.fAnyOperationsAborted;
        }
    }

    private static string NormalizeShellPath(string path)
    {
        string full = Path.GetFullPath(path);
        if (full.Length == 3 && full[1] == ':' && full[2] == '\\')
            return full;
        return full.TrimEnd('\\');
    }

    private static bool TryModernFileOperation(IntPtr hwnd, uint func, IReadOnlyList<string> paths, string? destDir, uint flags, out bool ok)
    {
        ok = false;
        IFileOperation? fop = null;
        IShellItem? dstItem = null;
        var srcItems = new List<IShellItem>(paths.Count);
        try
        {
            Type? comType = Type.GetTypeFromCLSID(ClsidFileOperation);
            if (comType == null) return false;
            fop = (IFileOperation?)Activator.CreateInstance(comType);
            if (fop == null) return false;

            fop.SetOwnerWindow(hwnd);
            fop.SetOperationFlags(flags);

            if (destDir != null)
            {
                if (SHCreateItemFromParsingName(NormalizeShellPath(destDir), IntPtr.Zero, in IidIShellItem, out dstItem) != 0)
                    return false;
            }

            foreach (string raw in paths)
            {
                if (SHCreateItemFromParsingName(NormalizeShellPath(raw), IntPtr.Zero, in IidIShellItem, out IShellItem item) != 0)
                    return false;
                srcItems.Add(item);
                if (func == FoDelete)
                    fop.DeleteItem(item, IntPtr.Zero);
                else if (func == FoMove && dstItem != null)
                    fop.MoveItem(item, dstItem, null, IntPtr.Zero);
                else if (func == FoCopy && dstItem != null)
                    fop.CopyItem(item, dstItem, null, IntPtr.Zero);
            }

            uint hr = fop.PerformOperations();
            fop.GetAnyOperationsAborted(out bool aborted);
            ok = hr == 0 && !aborted;
            return true;
        }
        catch
        {
            return false;
        }
        finally
        {
            foreach (var it in srcItems)
                try { Marshal.ReleaseComObject(it); } catch { }
            if (dstItem != null)
                try { Marshal.ReleaseComObject(dstItem); } catch { }
            if (fop != null)
                try { Marshal.ReleaseComObject(fop); } catch { }
        }
    }

    public static bool RecycleOrDelete(Window owner, IReadOnlyList<string> paths, bool permanent)
    {
        if (paths.Count == 0) return false;
        IntPtr hwnd = new WindowInteropHelper(owner).Handle;
        uint modernFlags = permanent
            ? (uint)(FofNoConfirmation | FofSilent | FofNoErrorUi)
            : (uint)(FofAllowUndo | FofxRecycleOnDelete | FofNoConfirmation | FofSilent | FofNoErrorUi | FofWantNukeWarning);
        if (TryModernFileOperation(hwnd, FoDelete, paths, null, modernFlags, out bool modernOk))
            return modernOk;

        string from = string.Join('\0', paths.Select(NormalizeShellPath)) + "\0\0";
        ushort flags = permanent
            ? (ushort)(FofNoConfirmation | FofSilent | FofNoErrorUi)
            : (ushort)(FofAllowUndo | FofNoConfirmation | FofSilent | FofNoErrorUi | FofWantNukeWarning);
        return ExecuteFileOp(hwnd, FoDelete, from, null, flags);
    }

    public static bool CopyOrMovePaths(Window owner, IReadOnlyList<string> sources, string destDir, bool isMove)
    {
        if (sources.Count == 0 || !Directory.Exists(destDir)) return false;
        IntPtr hwnd = new WindowInteropHelper(owner).Handle;
        uint modernFlags = (uint)(FofAllowUndo | FofRenameOnCollision);
        if (TryModernFileOperation(hwnd, isMove ? FoMove : FoCopy, sources, destDir, modernFlags, out bool modernOk))
            return modernOk;

        string from = string.Join('\0', sources.Select(NormalizeShellPath)) + "\0\0";
        string to = NormalizeShellPath(destDir) + "\0\0";
        ushort flags = (ushort)(FofAllowUndo | FofRenameOnCollision);
        return ExecuteFileOp(hwnd, isMove ? FoMove : FoCopy, from, to, flags);
    }

    public static bool ShowProperties(Window owner, string path)
    {
        var info = new ShellExecuteInfoW
        {
            cbSize = Marshal.SizeOf<ShellExecuteInfoW>(),
            fMask = SeeMaskInvokeIdList,
            hwnd = new WindowInteropHelper(owner).Handle,
            lpVerb = "properties",
            lpFile = path,
            nShow = SwShow,
        };
        return ShellExecuteEx(ref info);
    }

    public static void OpenWithDefaultApp(string path)
    {
        if (File.Exists(path) && (File.GetAttributes(path) & FileAttributes.ReparsePoint) != 0)
            throw new InvalidOperationException("Refusing to launch symbolic link or reparse point.");
        using var proc = Process.Start(new ProcessStartInfo(path)
        {
            UseShellExecute = true,
            WorkingDirectory = Path.GetTempPath(),
        });
    }

    public static void PropagateMarkOfTheWeb(string sourceArchivePath, string extractedFilePath)
    {
        try
        {
            string srcZone = sourceArchivePath + ":Zone.Identifier";
            if (!File.Exists(srcZone)) return;
            byte[] zoneData = File.ReadAllBytes(srcZone);
            File.WriteAllBytes(extractedFilePath + ":Zone.Identifier", zoneData);
        }
        catch
        {
        }
    }

    public static void OpenTerminalHere(string dir)
    {
        if (!Directory.Exists(dir)) return;
        string fullDir = Path.GetFullPath(dir);
        string? wt = FindWindowsTerminal();
        if (wt != null)
        {
            string normalized = fullDir.Length == 3 && fullDir.EndsWith('\\')
                ? fullDir + "."
                : fullDir.TrimEnd('\\');
            string escaped = normalized.Replace(";", @"\;");
            var psi = new ProcessStartInfo(wt) { UseShellExecute = false };
            psi.ArgumentList.Add("-d");
            psi.ArgumentList.Add(escaped);
            using var p = Process.Start(psi);
            return;
        }

        string? pwsh = FindOnPath("pwsh.exe");
        string shell = pwsh ?? Path.Combine(
            Environment.SystemDirectory,
            "WindowsPowerShell",
            "v1.0",
            "powershell.exe");
        using var sp = Process.Start(new ProcessStartInfo(shell)
        {
            UseShellExecute = false,
            WorkingDirectory = fullDir,
        });
    }

    private static string? FindWindowsTerminal()
    {
        string localApp = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
        string storeWt = Path.Combine(localApp, "Microsoft", "WindowsApps", "wt.exe");
        if (File.Exists(storeWt)) return storeWt;
        return FindOnPath("wt.exe");
    }

    public static string? FindOnPath(string exe)
    {
        string? pathEnv = Environment.GetEnvironmentVariable("PATH");
        if (string.IsNullOrEmpty(pathEnv)) return null;
        foreach (string dir in pathEnv.Split(';', StringSplitOptions.RemoveEmptyEntries))
        {
            try
            {
                string candidate = Path.Combine(dir.Trim(), exe);
                if (File.Exists(candidate)) return candidate;
            }
            catch
            {
            }
        }
        return null;
    }

    public static bool ClipboardSetTextSafe(string text)
    {
        for (int i = 0; i < 4; i++)
        {
            try
            {
                Clipboard.SetText(text);
                return true;
            }
            catch (COMException)
            {
                Thread.Sleep(25);
            }
            catch
            {
                return false;
            }
        }
        return false;
    }

    public static bool ClipboardSetFiles(IReadOnlyList<string> paths, bool isCut)
    {
        var data = new DataObject();
        var list = new StringCollection();
        foreach (string p in paths) list.Add(p);
        data.SetFileDropList(list);
        int effect = isCut ? 2 : 5;
        data.SetData("Preferred DropEffect", new MemoryStream(BitConverter.GetBytes(effect)));
        for (int i = 0; i < 4; i++)
        {
            try
            {
                Clipboard.SetDataObject(data, copy: true);
                return true;
            }
            catch (COMException)
            {
                Thread.Sleep(25);
            }
            catch
            {
                return false;
            }
        }
        return false;
    }

    public static List<string> ClipboardGetFiles(out bool isMove)
    {
        isMove = false;
        var result = new List<string>();
        try
        {
            IDataObject? dobj = Clipboard.GetDataObject();
            if (dobj == null || !dobj.GetDataPresent(DataFormats.FileDrop)) return result;
            if (dobj.GetData(DataFormats.FileDrop) is string[] files)
                result.AddRange(files.Where(p => File.Exists(p) || Directory.Exists(p)));

            if (dobj.GetDataPresent("Preferred DropEffect") &&
                dobj.GetData("Preferred DropEffect") is Stream stream)
            {
                using (stream)
                {
                    byte[] bytes = new byte[4];
                    if (stream.Read(bytes, 0, 4) == 4)
                        isMove = (BitConverter.ToInt32(bytes, 0) & 2) != 0;
                }
            }
        }
        catch
        {
        }
        return result;
    }

    public static string GetUniqueCopyPath(string fullPath)
    {
        string dir = Path.GetDirectoryName(fullPath) ?? "";
        bool isDir = Directory.Exists(fullPath);
        string name = Path.GetFileName(fullPath.TrimEnd('\\', '/'));
        string stem = isDir ? name : Path.GetFileNameWithoutExtension(name);
        string ext = isDir ? "" : Path.GetExtension(name);

        string candidate = Path.Combine(dir, $"{stem} - Copy{ext}");
        int idx = 2;
        while (File.Exists(candidate) || Directory.Exists(candidate))
        {
            candidate = Path.Combine(dir, $"{stem} - Copy ({idx}){ext}");
            idx++;
        }
        return candidate;
    }

    public static Task<string> DuplicatePathAsync(string srcPath, CancellationToken ct = default)
    {
        return Task.Run(() =>
        {
            ct.ThrowIfCancellationRequested();
            string srcFull = Path.GetFullPath(srcPath);
            string dst = GetUniqueCopyPath(srcFull);
            if (Directory.Exists(srcFull))
                CopyDirectoryRecursive(srcFull, dst, ct);
            else
                File.Copy(srcFull, dst, overwrite: false);
            return dst;
        }, ct);
    }

    private static void CopyDirectoryRecursive(string srcDir, string dstDir, CancellationToken ct)
    {
        ct.ThrowIfCancellationRequested();
        string fullSrc = Path.GetFullPath(srcDir).TrimEnd('\\') + "\\";
        string fullDst = Path.GetFullPath(dstDir).TrimEnd('\\') + "\\";
        if (fullDst.StartsWith(fullSrc, StringComparison.OrdinalIgnoreCase))
            throw new InvalidOperationException("Cannot copy a directory into itself.");
        if ((File.GetAttributes(srcDir) & FileAttributes.ReparsePoint) != 0)
            return;

        Directory.CreateDirectory(dstDir);
        foreach (string file in Directory.EnumerateFiles(srcDir))
        {
            ct.ThrowIfCancellationRequested();
            if ((File.GetAttributes(file) & FileAttributes.ReparsePoint) != 0)
                continue;
            File.Copy(file, Path.Combine(dstDir, Path.GetFileName(file)), overwrite: false);
        }
        foreach (string sub in Directory.EnumerateDirectories(srcDir))
        {
            ct.ThrowIfCancellationRequested();
            if ((File.GetAttributes(sub) & FileAttributes.ReparsePoint) != 0)
                continue;
            CopyDirectoryRecursive(sub, Path.Combine(dstDir, Path.GetFileName(sub)), ct);
        }
    }

    public static async Task<string> ComputeSha256Async(string filePath, CancellationToken ct)
    {
        await using var fs = new FileStream(
            filePath,
            FileMode.Open,
            FileAccess.Read,
            FileShare.ReadWrite,
            bufferSize: 1024 * 1024,
            FileOptions.Asynchronous | FileOptions.SequentialScan);
        byte[] hash = await SHA256.HashDataAsync(fs, ct).ConfigureAwait(false);
        return Convert.ToHexString(hash).ToLowerInvariant();
    }

    public static string NormalizeAddressInput(string? raw)
    {
        if (string.IsNullOrWhiteSpace(raw)) return "";
        string s = raw.Trim().Trim('"').Trim();
        if (s.Length == 0) return "";

        if (s.StartsWith("file://", StringComparison.OrdinalIgnoreCase) &&
            Uri.TryCreate(s, UriKind.Absolute, out Uri? uri) && uri.IsFile)
        {
            s = uri.LocalPath;
        }

        s = Environment.ExpandEnvironmentVariables(s).Trim();
        if (s == "~" || s.StartsWith("~\\", StringComparison.Ordinal) || s.StartsWith("~/", StringComparison.Ordinal))
        {
            string home = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
            s = s.Length == 1 ? home : Path.Combine(home, s.Substring(2));
        }

        s = s.Replace('/', '\\');
        if (s.Length == 2 && char.IsLetter(s[0]) && s[1] == ':')
            s += "\\";
        return s;
    }

    public static string? FindNearestExistingDirectory(string? path)
    {
        if (string.IsNullOrWhiteSpace(path)) return null;
        if (!Path.IsPathRooted(path)) return null;
        if (path.IndexOfAny(Path.GetInvalidPathChars()) >= 0) return null;
        string? cur;
        try
        {
            cur = Path.GetFullPath(path);
        }
        catch
        {
            cur = path.TrimEnd('\\');
        }

        int guard = 0;
        while (!string.IsNullOrEmpty(cur) && guard++ < 64)
        {
            try
            {
                if (Directory.Exists(cur))
                    return cur;
                string? parent = Path.GetDirectoryName(cur);
                if (string.Equals(parent, cur, StringComparison.OrdinalIgnoreCase))
                    break;
                cur = parent;
            }
            catch
            {
                if (string.IsNullOrEmpty(cur)) break;
                int idx = cur.LastIndexOf('\\');
                if (idx <= 0) break;
                cur = cur.Substring(0, idx);
                if (cur.Length == 2 && cur[1] == ':') cur += "\\";
            }
        }
        return null;
    }

    public static bool IsExecutableExtension(string path)
    {
        string trimmed = path.TrimEnd(' ', '.');
        return ExecutableExts.Contains(Path.GetExtension(trimmed));
    }
}

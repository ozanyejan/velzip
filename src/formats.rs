use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::archive::{
    create_velzip_archive, detect_velzip_version, extract_or_test_velzip_archive_filtered,
    inspect_velzip_archive, sanitize_rel_path, ArchiveCreateOptions, ARCHIVE_FLAG_SOLID,
    STORE_MODE_RAW_STORE,
};
use crate::sha256::hex_encode;
use crate::ProgressCallback;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveFormat {
    VelZip,
    Zip,
    SevenZ,
    Tar,
    TarGz,
    TarBz2,
    TarXz,
    TarZst,
    Rar,
}

#[derive(Debug, Clone)]
pub struct FormatCapabilities {
    pub bsdtar_available: bool,
    pub gnu_tar_available: bool,
    pub libarchive_major: u32,
    pub libarchive_minor: u32,
    pub rar_create: bool,
    pub rar_extract: bool,
    pub create_extensions: Vec<&'static str>,
    pub open_extensions: Vec<&'static str>,
}

impl ArchiveFormat {
    pub fn name(&self) -> &'static str {
        match self {
            ArchiveFormat::VelZip => "VZIP",
            ArchiveFormat::Zip => "ZIP",
            ArchiveFormat::SevenZ => "7Z",
            ArchiveFormat::Tar => "TAR",
            ArchiveFormat::TarGz => "TAR.GZ",
            ArchiveFormat::TarBz2 => "TAR.BZ2",
            ArchiveFormat::TarXz => "TAR.XZ",
            ArchiveFormat::TarZst => "TAR.ZST",
            ArchiveFormat::Rar => "RAR",
        }
    }

    pub fn can_create(&self) -> bool {
        let caps = detect_capabilities();
        match self {
            ArchiveFormat::VelZip => true,
            ArchiveFormat::Zip => caps.bsdtar_available,
            ArchiveFormat::Tar | ArchiveFormat::TarGz => {
                caps.bsdtar_available || caps.gnu_tar_available
            }
            ArchiveFormat::SevenZ => caps.supports_modern_libarchive(),
            ArchiveFormat::TarBz2 | ArchiveFormat::TarXz => {
                caps.supports_modern_libarchive() || caps.gnu_tar_available
            }
            ArchiveFormat::TarZst => {
                caps.supports_modern_libarchive()
                    || (caps.gnu_tar_available && search_in_path("zstd").is_some())
            }
            ArchiveFormat::Rar => caps.rar_create,
        }
    }

    pub fn from_path(path: &Path) -> Option<Self> {
        let lower = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if lower.ends_with(".vzip") {
            Some(ArchiveFormat::VelZip)
        } else if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
            Some(ArchiveFormat::TarGz)
        } else if lower.ends_with(".tar.bz2") || lower.ends_with(".tbz2") {
            Some(ArchiveFormat::TarBz2)
        } else if lower.ends_with(".tar.xz") || lower.ends_with(".txz") {
            Some(ArchiveFormat::TarXz)
        } else if lower.ends_with(".tar.zst") || lower.ends_with(".tzst") {
            Some(ArchiveFormat::TarZst)
        } else if lower.ends_with(".tar") {
            Some(ArchiveFormat::Tar)
        } else if lower.ends_with(".zip") {
            Some(ArchiveFormat::Zip)
        } else if lower.ends_with(".7z") {
            Some(ArchiveFormat::SevenZ)
        } else if lower.ends_with(".rar") {
            Some(ArchiveFormat::Rar)
        } else {
            None
        }
    }

    pub fn detect_existing(path: &Path) -> Result<Self, String> {
        if let Ok(Some(_)) = detect_velzip_version(path) {
            return Ok(ArchiveFormat::VelZip);
        }
        Self::from_path(path).ok_or_else(|| {
            format!(
                "Unsupported archive format for '{}'. Supported: .vzip, .zip, .7z, .rar, .tar, .tar.gz, .tar.bz2, .tar.xz, .tar.zst",
                path.display()
            )
        })
    }
}

impl FormatCapabilities {
    pub fn supports_modern_libarchive(&self) -> bool {
        self.bsdtar_available
            && (self.libarchive_major > 3
                || (self.libarchive_major == 3 && self.libarchive_minor >= 6))
    }
}

#[derive(Debug, Clone)]
pub struct UniversalEntry {
    pub path: String,
    pub is_dir: bool,
    pub orig_size: u64,
    pub mtime_secs: u64,
    pub method: String,
    pub sha256_short: String,
}

#[derive(Debug, Clone)]
pub struct UniversalArchiveInfo {
    pub format: String,
    pub version: u8,
    pub method_summary: String,
    pub archive_size: u64,
    pub total_orig_size: u64,
    pub num_files: usize,
    pub num_dirs: usize,
    pub entries: Vec<UniversalEntry>,
}

#[derive(Debug, Clone)]
pub struct UniversalOpSummary {
    pub format: String,
    pub num_files: usize,
    pub num_dirs: usize,
    pub total_orig_bytes: u64,
    pub archive_bytes: u64,
    pub elapsed_secs: f64,
    pub details: String,
}

fn find_tar_exe() -> String {
    if cfg!(windows) {
        if let Ok(sys_root) = env::var("SystemRoot") {
            let p = PathBuf::from(sys_root).join("System32").join("tar.exe");
            if p.exists() {
                return p.to_string_lossy().to_string();
            }
        }
    }
    "tar".to_string()
}

fn search_in_path(exe_name: &str) -> Option<String> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(exe_name);
        if candidate.is_file() {
            return Some(candidate.to_string_lossy().to_string());
        }
    }
    None
}

fn query_winrar_registry_dir() -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    for (key, value) in [
        (r"HKLM\SOFTWARE\WinRAR", "exe64"),
        (r"HKLM\SOFTWARE\WinRAR", "exe32"),
        (r"HKLM\SOFTWARE\WOW6432Node\WinRAR", "exe32"),
    ] {
        if let Ok(out) = Command::new("reg")
            .args(["query", key, "/v", value])
            .stdin(Stdio::null())
            .output()
        {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                for line in text.lines() {
                    if let Some(pos) = line.find("REG_SZ") {
                        let raw = line[pos + 6..].trim().trim_matches('"');
                        let p = PathBuf::from(raw);
                        if let Some(dir) = p.parent() {
                            if dir.is_dir() {
                                return Some(dir.to_path_buf());
                            }
                        }
                    }
                }
            }
        }
    }
    None
}

fn winrar_candidate_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(reg_dir) = query_winrar_registry_dir() {
        dirs.push(reg_dir);
    }
    for env_key in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Ok(base) = env::var(env_key) {
            let d = PathBuf::from(base).join("WinRAR");
            if d.is_dir() && !dirs.contains(&d) {
                dirs.push(d);
            }
        }
    }
    dirs
}

pub fn find_rar_exe() -> Option<String> {
    let exe = if cfg!(windows) { "Rar.exe" } else { "rar" };
    for dir in winrar_candidate_dirs() {
        let p = dir.join(exe);
        if p.is_file() {
            return Some(p.to_string_lossy().to_string());
        }
    }
    search_in_path(exe)
}

pub fn find_unrar_exe() -> Option<String> {
    let names: &[&str] = if cfg!(windows) {
        &["UnRAR.exe", "Rar.exe"]
    } else {
        &["unrar", "rar"]
    };
    for dir in winrar_candidate_dirs() {
        for name in names {
            let p = dir.join(name);
            if p.is_file() {
                return Some(p.to_string_lossy().to_string());
            }
        }
    }
    for name in names {
        if let Some(found) = search_in_path(name) {
            return Some(found);
        }
    }
    None
}

fn parse_tar_version(text: &str) -> (bool, bool, u32, u32) {
    let is_bsdtar = text.contains("bsdtar") || text.contains("libarchive");
    let is_gnu = !is_bsdtar && text.contains("GNU tar");
    if let Some(idx) = text.find("libarchive") {
        let rest = text[idx + "libarchive".len()..].trim_start();
        let ver_tok = rest.split_whitespace().next().unwrap_or("");
        let mut parts = ver_tok.split('.');
        let maj = parts
            .next()
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(0);
        let min = parts
            .next()
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(0);
        return (is_bsdtar, is_gnu, maj, min);
    }
    (is_bsdtar, is_gnu, 0, 0)
}

pub fn detect_capabilities() -> FormatCapabilities {
    let tar_bin = find_tar_exe();
    let (bsdtar_available, gnu_tar_available, libarchive_major, libarchive_minor) =
        Command::new(&tar_bin)
            .arg("--version")
            .stdin(Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| {
                let combined = format!(
                    "{} {}",
                    String::from_utf8_lossy(&o.stdout),
                    String::from_utf8_lossy(&o.stderr)
                );
                parse_tar_version(&combined)
            })
            .unwrap_or((false, false, 0, 0));

    let rar_create = find_rar_exe().is_some();
    let modern = bsdtar_available
        && (libarchive_major > 3 || (libarchive_major == 3 && libarchive_minor >= 6));
    let gnu_zstd = gnu_tar_available && search_in_path("zstd").is_some();
    let rar_extract = find_unrar_exe().is_some() || modern;

    let mut create_extensions = vec![".vzip"];
    let mut open_extensions = vec![".vzip"];

    if bsdtar_available {
        create_extensions.push(".zip");
        open_extensions.push(".zip");
    }
    if modern {
        create_extensions.push(".7z");
        open_extensions.push(".7z");
    }
    if rar_create {
        create_extensions.push(".rar");
    }
    if rar_extract {
        open_extensions.push(".rar");
    }
    if modern || gnu_zstd {
        create_extensions.push(".tar.zst");
        open_extensions.extend_from_slice(&[".tar.zst", ".tzst"]);
    }
    if modern || gnu_tar_available {
        create_extensions.extend_from_slice(&[".tar.xz", ".tar.bz2"]);
        open_extensions.extend_from_slice(&[".tar.xz", ".txz", ".tar.bz2", ".tbz2"]);
    }
    if bsdtar_available || gnu_tar_available {
        create_extensions.extend_from_slice(&[".tar.gz", ".tar"]);
        open_extensions.extend_from_slice(&[".tar.gz", ".tgz", ".tar"]);
    }

    FormatCapabilities {
        bsdtar_available,
        gnu_tar_available,
        libarchive_major,
        libarchive_minor,
        rar_create,
        rar_extract,
        create_extensions,
        open_extensions,
    }
}

pub fn capabilities_to_json(caps: &FormatCapabilities) -> String {
    let fmt_list = |items: &[&str]| -> String {
        let joined: Vec<String> = items.iter().map(|s| json_escape(s)).collect();
        format!("[{}]", joined.join(","))
    };
    format!(
        "{{\n  \"bsdtar\": {},\n  \"gnu_tar\": {},\n  \"libarchive_version\": \"{}.{}\",\n  \"rar_create\": {},\n  \"rar_extract\": {},\n  \"create_extensions\": {},\n  \"open_extensions\": {}\n}}",
        caps.bsdtar_available,
        caps.gnu_tar_available,
        caps.libarchive_major,
        caps.libarchive_minor,
        caps.rar_create,
        caps.rar_extract,
        fmt_list(&caps.create_extensions),
        fmt_list(&caps.open_extensions)
    )
}

fn make_temp_dir(prefix: &str) -> Result<PathBuf, String> {
    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);
    let pid = std::process::id();
    for attempt in 0..64u64 {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let mix = (nanos as u64)
            .wrapping_mul(0x9E37_79B9_7F4A_7C15)
            .wrapping_add(seq.wrapping_mul(0xBF58_476D_1CE4_E5B9))
            .wrapping_add(attempt);
        let dir = env::temp_dir().join(format!("{}_{}_{:016x}", prefix, pid, mix));
        match fs::create_dir(&dir) {
            Ok(()) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
                }
                return Ok(dir);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(format!(
                    "Failed to create temp dir '{}': {}",
                    dir.display(),
                    e
                ))
            }
        }
    }
    Err("Failed to allocate unique temporary directory".to_string())
}

fn copy_filtered_to_stage(
    inputs: &[PathBuf],
    stage: &Path,
    excludes: &[String],
) -> Result<(usize, usize, u64), String> {
    let mut files = 0usize;
    let mut dirs = 0usize;
    let mut bytes = 0u64;

    fn excluded(rel: &str, name: &str, excludes: &[String]) -> bool {
        let rl = rel.to_ascii_lowercase();
        let nl = name.to_ascii_lowercase();
        for pat in excludes {
            let p = pat.trim().to_ascii_lowercase();
            if p.is_empty() {
                continue;
            }
            if let Some(suf) = p.strip_prefix('*') {
                if nl.ends_with(suf) || rl.ends_with(suf) {
                    return true;
                }
            } else if nl == p
                || rl == p
                || rl.starts_with(&format!("{}/", p))
                || rl.contains(&format!("/{}/", p))
                || rl.ends_with(&format!("/{}", p))
            {
                return true;
            }
        }
        false
    }

    fn rec(
        src: &Path,
        dst: &Path,
        rel_prefix: &str,
        excludes: &[String],
        files: &mut usize,
        dirs: &mut usize,
        bytes: &mut u64,
    ) -> Result<(), String> {
        let mut list: Vec<fs::DirEntry> = fs::read_dir(src)
            .map_err(|e| format!("Failed to read '{}': {}", src.display(), e))?
            .filter_map(|r| r.ok())
            .collect();
        list.sort_by_key(|a| a.file_name());
        for e in list {
            let sp = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            let rel = if rel_prefix.is_empty() {
                name.clone()
            } else {
                format!("{}/{}", rel_prefix, name)
            };
            if excluded(&rel, &name, excludes) {
                continue;
            }
            let meta = fs::symlink_metadata(&sp)
                .map_err(|err| format!("Failed to stat '{}': {}", sp.display(), err))?;
            let dp = dst.join(&name);
            if meta.is_dir() {
                fs::create_dir_all(&dp).map_err(|err| format!("Create dir failed: {}", err))?;
                *dirs += 1;
                rec(&sp, &dp, &rel, excludes, files, dirs, bytes)?;
            } else if meta.is_file() {
                fs::copy(&sp, &dp)
                    .map_err(|err| format!("Copy failed '{}': {}", sp.display(), err))?;
                *files += 1;
                *bytes += meta.len();
            }
        }
        Ok(())
    }

    for inp in inputs {
        if !inp.exists() {
            return Err(format!("Input path not found: '{}'", inp.display()));
        }
        let meta =
            fs::metadata(inp).map_err(|e| format!("Failed to stat '{}': {}", inp.display(), e))?;
        let name = inp
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("root")
            .to_string();
        if excluded(&name, &name, excludes) {
            continue;
        }
        if meta.is_dir() {
            if inp == Path::new(".") {
                rec(inp, stage, "", excludes, &mut files, &mut dirs, &mut bytes)?;
            } else {
                let dp = stage.join(&name);
                fs::create_dir_all(&dp).map_err(|e| format!("Create dir failed: {}", e))?;
                dirs += 1;
                rec(inp, &dp, &name, excludes, &mut files, &mut dirs, &mut bytes)?;
            }
        } else if meta.is_file() {
            fs::copy(inp, stage.join(&name))
                .map_err(|e| format!("Copy failed '{}': {}", inp.display(), e))?;
            files += 1;
            bytes += meta.len();
        }
    }
    Ok((files, dirs, bytes))
}

pub fn create_universal_archive(
    archive_path: &Path,
    inputs: &[PathBuf],
    opts: &ArchiveCreateOptions,
    progress: Option<&ProgressCallback>,
) -> Result<UniversalOpSummary, String> {
    let fmt = ArchiveFormat::from_path(archive_path).ok_or_else(|| {
        format!(
            "Unknown archive extension '{}'. Use .vzip, .zip, .7z, .rar, .tar, .tar.gz, .tar.bz2, .tar.xz, or .tar.zst",
            archive_path.display()
        )
    })?;
    if !fmt.can_create() {
        return Err(format!(
            "Creating '{}' archives is unavailable on this system.",
            fmt.name()
        ));
    }

    if fmt == ArchiveFormat::VelZip {
        let sum = create_velzip_archive(archive_path, inputs, opts, progress)?;
        return Ok(UniversalOpSummary {
            format: fmt.name().to_string(),
            num_files: sum.num_files,
            num_dirs: sum.num_dirs,
            total_orig_bytes: sum.total_orig_bytes,
            archive_bytes: sum.archive_bytes,
            elapsed_secs: sum.elapsed_secs,
            details: format!(
                "VelZip | solid={}, stored={}",
                sum.solid_files, sum.smart_stored_files
            ),
        });
    }

    let t0 = Instant::now();
    if let Some(cb) = progress {
        cb(1, 4);
    }
    let stage = make_temp_dir("velzip_stage")?;
    let res = (|| -> Result<UniversalOpSummary, String> {
        let (num_files, num_dirs, total_orig_bytes) =
            copy_filtered_to_stage(inputs, &stage, &opts.excludes)?;
        if num_files == 0 && num_dirs == 0 {
            return Err("No files or directories matched to archive".to_string());
        }
        if let Some(cb) = progress {
            cb(2, 4);
        }

        let abs_archive = if archive_path.is_absolute() {
            archive_path.to_path_buf()
        } else {
            env::current_dir()
                .map_err(|e| format!("cwd error: {}", e))?
                .join(archive_path)
        };
        if let Some(parent) = abs_archive.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("Failed to create parent dir: {}", e))?;
            }
        }

        let mut top_names: Vec<String> = fs::read_dir(&stage)
            .map_err(|e| format!("Stage read error: {}", e))?
            .filter_map(|r| r.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        top_names.sort();

        if fmt == ArchiveFormat::Rar {
            let rar_bin = find_rar_exe().ok_or_else(|| {
                "WinRAR (Rar.exe) not found. Install WinRAR to create .rar archives.".to_string()
            })?;
            if abs_archive.exists() {
                let _ = fs::remove_file(&abs_archive);
            }
            let mut cmd = Command::new(&rar_bin);
            cmd.current_dir(&stage)
                .stdin(Stdio::null())
                .args(["a", "-m5", "-ma5", "-s", "-r", "-idq", "-y", "--"])
                .arg(&abs_archive);
            for name in &top_names {
                if name.starts_with('-') || name.starts_with('@') {
                    cmd.arg(format!("./{}", name));
                } else {
                    cmd.arg(name);
                }
            }
            let output = cmd
                .output()
                .map_err(|e| format!("Failed to execute '{}': {}", rar_bin, e))?;
            if !output.status.success() {
                let err_s = String::from_utf8_lossy(&output.stderr);
                let out_s = String::from_utf8_lossy(&output.stdout);
                return Err(format!(
                    "WinRAR failed creating .rar: {} {}",
                    err_s.trim(),
                    out_s.trim()
                ));
            }
            if let Some(cb) = progress {
                cb(4, 4);
            }
            let archive_bytes = fs::metadata(&abs_archive).map(|m| m.len()).unwrap_or(0);
            return Ok(UniversalOpSummary {
                format: fmt.name().to_string(),
                num_files,
                num_dirs,
                total_orig_bytes,
                archive_bytes,
                elapsed_secs: t0.elapsed().as_secs_f64(),
                details: "RAR5".to_string(),
            });
        }

        let tar_bin = find_tar_exe();
        let is_gnu_tar = detect_capabilities().gnu_tar_available;
        let mut cmd = Command::new(&tar_bin);
        cmd.current_dir(&stage).stdin(Stdio::null());
        if is_gnu_tar {
            cmd.arg("--force-local");
        }
        match fmt {
            ArchiveFormat::Zip => {
                cmd.args(["-a", "-cf"]).arg(&abs_archive);
            }
            ArchiveFormat::SevenZ => {
                cmd.args(["-a", "-cf"]).arg(&abs_archive);
            }
            ArchiveFormat::Tar => {
                cmd.arg("-cf").arg(&abs_archive);
            }
            ArchiveFormat::TarGz => {
                cmd.arg("-czf").arg(&abs_archive);
            }
            ArchiveFormat::TarBz2 => {
                cmd.arg("-cjf").arg(&abs_archive);
            }
            ArchiveFormat::TarXz => {
                cmd.arg("-cJf").arg(&abs_archive);
            }
            ArchiveFormat::TarZst => {
                cmd.args(["--zstd", "-cf"]).arg(&abs_archive);
            }
            _ => unreachable!(),
        }
        cmd.arg("--");
        for name in &top_names {
            if name.starts_with('-') || name.starts_with('@') {
                cmd.arg(format!("./{}", name));
            } else {
                cmd.arg(name);
            }
        }
        let output = cmd
            .output()
            .map_err(|e| format!("Failed to execute '{}': {}", tar_bin, e))?;
        if !output.status.success() {
            let err_s = String::from_utf8_lossy(&output.stderr);
            return Err(format!(
                "tar failed creating {}: {}",
                fmt.name(),
                err_s.trim()
            ));
        }
        if let Some(cb) = progress {
            cb(4, 4);
        }

        let archive_bytes = fs::metadata(&abs_archive).map(|m| m.len()).unwrap_or(0);
        Ok(UniversalOpSummary {
            format: fmt.name().to_string(),
            num_files,
            num_dirs,
            total_orig_bytes,
            archive_bytes,
            elapsed_secs: t0.elapsed().as_secs_f64(),
            details: "libarchive".to_string(),
        })
    })();
    let _ = fs::remove_dir_all(&stage);
    res
}

fn is_day_token(s: &str) -> bool {
    s.parse::<u32>()
        .map(|d| (1..=31).contains(&d))
        .unwrap_or(false)
}

fn is_time_or_year_token(s: &str) -> bool {
    if s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit()) {
        return true;
    }
    if let Some((hh, mm)) = s.split_once(':') {
        return hh.len() <= 2
            && mm.len() == 2
            && hh.bytes().all(|b| b.is_ascii_digit())
            && mm.bytes().all(|b| b.is_ascii_digit());
    }
    false
}

fn is_iso_date_token(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b[0..4].iter().all(|c| c.is_ascii_digit())
        && b[5..7].iter().all(|c| c.is_ascii_digit())
        && b[8..10].iter().all(|c| c.is_ascii_digit())
}

fn parse_bsdtar_tvf_line(line: &str) -> Option<(char, u64, String)> {
    let mut tokens: Vec<(usize, usize, &str)> = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        tokens.push((start, i, &line[start..i]));
    }
    if tokens.len() < 5 {
        return None;
    }
    let perm_first = tokens[0].2.chars().next()?;

    for idx in 1..tokens.len().saturating_sub(2) {
        let size_tok = tokens[idx].2;
        if !size_tok.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        if idx + 2 < tokens.len()
            && is_iso_date_token(tokens[idx + 1].2)
            && is_time_or_year_token(tokens[idx + 2].2)
        {
            let size = size_tok.parse::<u64>().unwrap_or(0);
            let after_ty = tokens[idx + 2].1;
            if after_ty + 1 >= line.len() {
                return None;
            }
            let raw_name = line[after_ty + 1..].trim_end();
            let clean_name = raw_name.trim_end_matches('/').replace('\\', "/");
            if clean_name.is_empty() {
                return None;
            }
            return Some((perm_first, size, clean_name));
        }
        if idx + 3 < tokens.len() {
            let t1 = tokens[idx + 1].2;
            let t2 = tokens[idx + 2].2;
            let ty_tok = tokens[idx + 3].2;
            let date_pair_ok = (is_day_token(t1) && !t2.bytes().all(|b| b.is_ascii_digit()))
                || (!t1.bytes().all(|b| b.is_ascii_digit()) && is_day_token(t2));
            if date_pair_ok && is_time_or_year_token(ty_tok) {
                let size = size_tok.parse::<u64>().unwrap_or(0);
                let after_ty = tokens[idx + 3].1;
                if after_ty + 1 >= line.len() {
                    return None;
                }
                let raw_name = line[after_ty + 1..].trim_end();
                let clean_name = raw_name.trim_end_matches('/').replace('\\', "/");
                if clean_name.is_empty() {
                    return None;
                }
                return Some((perm_first, size, clean_name));
            }
        }
    }
    None
}

pub fn inspect_universal_archive(archive_path: &Path) -> Result<UniversalArchiveInfo, String> {
    let fmt = ArchiveFormat::detect_existing(archive_path)?;
    if fmt == ArchiveFormat::VelZip {
        let info = inspect_velzip_archive(archive_path)?;
        let mut num_files = 0usize;
        let mut num_dirs = 0usize;
        let mut entries = Vec::with_capacity(info.entries.len());
        for e in &info.entries {
            if e.is_dir {
                num_dirs += 1;
            } else {
                num_files += 1;
            }
            let method = if e.is_dir {
                "DIR".to_string()
            } else if e.store_mode == STORE_MODE_RAW_STORE {
                "Store".to_string()
            } else {
                "VZIP".to_string()
            };
            entries.push(UniversalEntry {
                path: e.rel_path.clone(),
                is_dir: e.is_dir,
                orig_size: e.orig_size,
                mtime_secs: e.mtime_secs,
                method,
                sha256_short: if e.is_dir {
                    "-".to_string()
                } else {
                    hex_encode(&e.sha256)[..12].to_string()
                },
            });
        }
        let summary = if (info.flags & ARCHIVE_FLAG_SOLID) != 0 {
            "VelZip (Solid · SHA-256)".to_string()
        } else {
            "VelZip (SHA-256)".to_string()
        };
        return Ok(UniversalArchiveInfo {
            format: fmt.name().to_string(),
            version: info.version,
            method_summary: summary,
            archive_size: info.archive_size,
            total_orig_size: info.total_orig_size,
            num_files,
            num_dirs,
            entries,
        });
    }

    let archive_size = fs::metadata(archive_path).map(|m| m.len()).unwrap_or(0);
    let tar_bin = find_tar_exe();
    let out = Command::new(&tar_bin)
        .arg("-tvf")
        .arg(archive_path)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Failed to execute '{}': {}", tar_bin, e))?;
    if !out.status.success() {
        if fmt == ArchiveFormat::Rar {
            if let Some(unrar_bin) = find_unrar_exe() {
                let uout = Command::new(&unrar_bin)
                    .args(["lb", "-c-", "-p-", "--"])
                    .arg(archive_path)
                    .stdin(Stdio::null())
                    .output()
                    .map_err(|e| format!("Failed to execute '{}': {}", unrar_bin, e))?;
                if uout.status.success() {
                    let stdout = String::from_utf8_lossy(&uout.stdout);
                    let mut entries = Vec::new();
                    let mut num_files = 0usize;
                    let mut num_dirs = 0usize;
                    for raw_line in stdout.lines() {
                        let clean = raw_line.trim().replace('\\', "/");
                        if clean.is_empty() {
                            continue;
                        }
                        let is_dir = clean.ends_with('/');
                        let p = clean.trim_end_matches('/').to_string();
                        if p.is_empty() {
                            continue;
                        }
                        if is_dir {
                            num_dirs += 1;
                        } else {
                            num_files += 1;
                        }
                        entries.push(UniversalEntry {
                            path: p,
                            is_dir,
                            orig_size: 0,
                            mtime_secs: 0,
                            method: if is_dir {
                                "DIR".to_string()
                            } else {
                                "RAR5".to_string()
                            },
                            sha256_short: "-".to_string(),
                        });
                    }
                    return Ok(UniversalArchiveInfo {
                        format: fmt.name().to_string(),
                        version: 5,
                        method_summary: "RAR (UnRAR)".to_string(),
                        archive_size,
                        total_orig_size: 0,
                        num_files,
                        num_dirs,
                        entries,
                    });
                }
            }
        }
        let err_s = String::from_utf8_lossy(&out.stderr);
        return Err(format!(
            "Failed to list '{}': {}",
            archive_path.display(),
            err_s.trim()
        ));
    }

    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut entries = Vec::new();
    let mut total_orig = 0u64;
    let mut num_files = 0usize;
    let mut num_dirs = 0usize;

    for raw_line in stdout.lines() {
        let line = raw_line.trim_end();
        if line.is_empty() {
            continue;
        }
        let Some((perm_first, size, clean_name)) = parse_bsdtar_tvf_line(line) else {
            return Err(format!(
                "Unsupported or unparseable archive entry: '{}'",
                line
            ));
        };
        if matches!(perm_first, 'l' | 'h' | 'b' | 'c' | 'p' | 's') {
            return Err(format!(
                "Unsafe special/link archive entry blocked: '{}'",
                clean_name
            ));
        }
        let is_dir = perm_first == 'd' || line.ends_with('/');
        if is_dir {
            num_dirs += 1;
        } else {
            num_files += 1;
            total_orig += size;
        }
        entries.push(UniversalEntry {
            path: clean_name,
            is_dir,
            orig_size: if is_dir { 0 } else { size },
            mtime_secs: 0,
            method: if is_dir {
                "DIR".to_string()
            } else {
                fmt.name().to_string()
            },
            sha256_short: "-".to_string(),
        });
    }

    Ok(UniversalArchiveInfo {
        format: fmt.name().to_string(),
        version: 0,
        method_summary: format!("{} (libarchive)", fmt.name()),
        archive_size,
        total_orig_size: total_orig,
        num_files,
        num_dirs,
        entries,
    })
}

pub fn extract_or_test_universal(
    archive_path: &Path,
    dest_dir: Option<&Path>,
    flat: bool,
    overwrite: bool,
    threads: usize,
    progress: Option<&ProgressCallback>,
) -> Result<(UniversalArchiveInfo, usize, f64), String> {
    extract_or_test_universal_filtered(
        archive_path,
        dest_dir,
        flat,
        overwrite,
        threads,
        None,
        progress,
    )
}

pub fn extract_or_test_universal_filtered(
    archive_path: &Path,
    dest_dir: Option<&Path>,
    flat: bool,
    overwrite: bool,
    threads: usize,
    only_entry: Option<&str>,
    progress: Option<&ProgressCallback>,
) -> Result<(UniversalArchiveInfo, usize, f64), String> {
    let only_clean = match only_entry {
        Some(raw) => Some(sanitize_rel_path(raw)?),
        None => None,
    };
    let fmt = ArchiveFormat::detect_existing(archive_path)?;
    if fmt == ArchiveFormat::VelZip {
        let (_, verified, elapsed) = extract_or_test_velzip_archive_filtered(
            archive_path,
            dest_dir,
            flat,
            overwrite,
            threads,
            only_clean.as_deref(),
            progress,
        )?;
        let info = inspect_universal_archive(archive_path)?;
        return Ok((info, verified, elapsed));
    }

    let t0 = Instant::now();
    if let Some(cb) = progress {
        cb(1, 4);
    }
    let info = inspect_universal_archive(archive_path)?;
    for e in &info.entries {
        sanitize_rel_path(&e.path)?;
    }
    if let Some(ref wanted) = only_clean {
        if !info.entries.iter().any(|e| !e.is_dir && &e.path == wanted) {
            return Err(format!("Entry '{}' not found in archive", wanted));
        }
    }

    if fmt == ArchiveFormat::Rar {
        if let Some(unrar_bin) = find_unrar_exe() {
            if let Some(dir) = dest_dir {
                fs::create_dir_all(dir).map_err(|e| {
                    format!("Failed to create output dir '{}': {}", dir.display(), e)
                })?;
                let mode = if flat { "e" } else { "x" };
                let ov = if overwrite { "-o+" } else { "-o-" };
                let mut dest_s = dir.to_string_lossy().to_string();
                if !dest_s.ends_with('\\') && !dest_s.ends_with('/') {
                    dest_s.push(std::path::MAIN_SEPARATOR);
                }
                let mut cmd = Command::new(&unrar_bin);
                cmd.args([mode, ov, "-y", "-idq", "-p-", "--"])
                    .arg(archive_path);
                if let Some(ref wanted) = only_clean {
                    cmd.arg(wanted);
                }
                cmd.arg(&dest_s).stdin(Stdio::null());
                let out = cmd
                    .output()
                    .map_err(|e| format!("Failed to execute '{}': {}", unrar_bin, e))?;
                if !out.status.success() {
                    return Err(format!(
                        "UnRAR extraction failed: {} {}",
                        String::from_utf8_lossy(&out.stderr).trim(),
                        String::from_utf8_lossy(&out.stdout).trim()
                    ));
                }
                if let Some(cb) = progress {
                    cb(4, 4);
                }
                let n = if only_clean.is_some() {
                    1
                } else {
                    info.num_files
                };
                return Ok((info, n, t0.elapsed().as_secs_f64()));
            } else {
                let out = Command::new(&unrar_bin)
                    .args(["t", "-idq", "-p-", "--"])
                    .arg(archive_path)
                    .stdin(Stdio::null())
                    .output()
                    .map_err(|e| format!("Failed to execute '{}': {}", unrar_bin, e))?;
                if !out.status.success() {
                    return Err(format!(
                        "RAR integrity test FAILED: {} {}",
                        String::from_utf8_lossy(&out.stderr).trim(),
                        String::from_utf8_lossy(&out.stdout).trim()
                    ));
                }
                if let Some(cb) = progress {
                    cb(4, 4);
                }
                let n = info.num_files;
                return Ok((info, n, t0.elapsed().as_secs_f64()));
            }
        }
    }

    let tar_bin = find_tar_exe();
    if let Some(dir) = dest_dir {
        fs::create_dir_all(dir)
            .map_err(|e| format!("Failed to create output dir '{}': {}", dir.display(), e))?;
        if flat {
            let stage = make_temp_dir("velzip_flat")?;
            let mut cmd = Command::new(&tar_bin);
            cmd.arg("-xf")
                .arg(archive_path)
                .arg("-C")
                .arg(&stage)
                .stdin(Stdio::null());
            if let Some(ref wanted) = only_clean {
                cmd.arg("--").arg(wanted);
            }
            let out = cmd
                .output()
                .map_err(|e| format!("Failed to execute tar: {}", e))?;
            if !out.status.success() {
                let _ = fs::remove_dir_all(&stage);
                return Err(format!(
                    "Extraction failed: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ));
            }
            let mut count = 0usize;
            fn collect_files(d: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
                if let Ok(rd) = fs::read_dir(d) {
                    for e in rd.flatten() {
                        let p = e.path();
                        let meta = fs::symlink_metadata(&p)
                            .map_err(|err| format!("Failed to stat '{}': {}", p.display(), err))?;
                        if meta.file_type().is_symlink() {
                            return Err(format!(
                                "Refusing to extract symlink entry: '{}'",
                                p.display()
                            ));
                        }
                        if meta.is_dir() {
                            collect_files(&p, out)?;
                        } else if meta.is_file() {
                            out.push(p);
                        }
                    }
                }
                Ok(())
            }
            let mut leaves = Vec::new();
            if let Err(err) = collect_files(&stage, &mut leaves) {
                let _ = fs::remove_dir_all(&stage);
                return Err(err);
            }
            for lf in leaves {
                if let Some(fname) = lf.file_name() {
                    let target = dir.join(fname);
                    if !overwrite && target.exists() {
                        let _ = fs::remove_dir_all(&stage);
                        return Err(format!(
                            "File already exists (use -y to overwrite): '{}'",
                            target.display()
                        ));
                    }
                    fs::copy(&lf, &target).map_err(|e| format!("Copy error: {}", e))?;
                    count += 1;
                }
            }
            let _ = fs::remove_dir_all(&stage);
            if let Some(cb) = progress {
                cb(4, 4);
            }
            Ok((info, count, t0.elapsed().as_secs_f64()))
        } else {
            let mut cmd = Command::new(&tar_bin);
            cmd.arg("-xf")
                .arg(archive_path)
                .arg("-C")
                .arg(dir)
                .stdin(Stdio::null());
            if !overwrite {
                cmd.arg("-k");
            }
            if let Some(ref wanted) = only_clean {
                cmd.arg("--").arg(wanted);
            }
            let out = cmd
                .output()
                .map_err(|e| format!("Failed to execute tar: {}", e))?;
            if !out.status.success() {
                return Err(format!(
                    "Extraction failed: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ));
            }
            if let Some(cb) = progress {
                cb(4, 4);
            }
            let n = if only_clean.is_some() {
                1
            } else {
                info.num_files
            };
            Ok((info, n, t0.elapsed().as_secs_f64()))
        }
    } else {
        let status = Command::new(&tar_bin)
            .arg("-xOf")
            .arg(archive_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| format!("Failed to execute tar: {}", e))?;
        if !status.status.success() {
            return Err(format!(
                "Archive integrity test FAILED: {}",
                String::from_utf8_lossy(&status.stderr).trim()
            ));
        }
        if let Some(cb) = progress {
            cb(4, 4);
        }
        let n = info.num_files;
        Ok((info, n, t0.elapsed().as_secs_f64()))
    }
}

pub fn convert_archive(
    src_archive: &Path,
    dst_archive: &Path,
    opts: &ArchiveCreateOptions,
    progress: Option<&ProgressCallback>,
) -> Result<(u64, UniversalOpSummary), String> {
    let src_bytes = fs::metadata(src_archive)
        .map_err(|e| format!("Failed to stat '{}': {}", src_archive.display(), e))?
        .len();
    let stage = make_temp_dir("velzip_conv")?;
    let res = (|| -> Result<(u64, UniversalOpSummary), String> {
        extract_or_test_universal(src_archive, Some(&stage), false, true, opts.threads, None)?;
        let mut top_inputs: Vec<PathBuf> = fs::read_dir(&stage)
            .map_err(|e| format!("Stage read error: {}", e))?
            .filter_map(|r| r.ok())
            .map(|e| e.path())
            .collect();
        top_inputs.sort();
        if top_inputs.is_empty() {
            return Err("Source archive is empty".to_string());
        }
        let sum = create_universal_archive(dst_archive, &top_inputs, opts, progress)?;
        Ok((src_bytes, sum))
    })();
    let _ = fs::remove_dir_all(&stage);
    res
}

pub fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn archive_info_to_json(info: &UniversalArchiveInfo) -> String {
    let mut s = String::with_capacity(512 + info.entries.len() * 128);
    s.push_str("{\n");
    s.push_str(&format!("  \"format\": {},\n", json_escape(&info.format)));
    s.push_str(&format!("  \"version\": {},\n", info.version));
    s.push_str(&format!(
        "  \"method\": {},\n",
        json_escape(&info.method_summary)
    ));
    s.push_str(&format!("  \"archive_size\": {},\n", info.archive_size));
    s.push_str(&format!(
        "  \"total_orig_size\": {},\n",
        info.total_orig_size
    ));
    s.push_str(&format!("  \"num_files\": {},\n", info.num_files));
    s.push_str(&format!("  \"num_dirs\": {},\n", info.num_dirs));
    s.push_str("  \"entries\": [\n");
    for (i, e) in info.entries.iter().enumerate() {
        let comma = if i + 1 < info.entries.len() { "," } else { "" };
        s.push_str(&format!(
            "    {{\"path\":{},\"is_dir\":{},\"orig_size\":{},\"mtime\":{},\"method\":{},\"sha256\":{}}}{}\n",
            json_escape(&e.path),
            e.is_dir,
            e.orig_size,
            e.mtime_secs,
            json_escape(&e.method),
            json_escape(&e.sha256_short),
            comma
        ));
    }
    s.push_str("  ]\n}");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_bsdtar_tvf_with_spaces_in_owner_and_filename() {
        let line =
            "-rw-r--r--  0 John Doe NT AUTHORITY 12345 Dec 26 14:20 my folder/report 2026.pdf";
        let (kind, size, name) = parse_bsdtar_tvf_line(line).unwrap();
        assert_eq!(kind, '-');
        assert_eq!(size, 12345);
        assert_eq!(name, "my folder/report 2026.pdf");
    }

    #[test]
    fn test_rar5_create_list_test_extract_if_winrar_present() {
        if find_rar_exe().is_none() {
            return;
        }
        let work = make_temp_dir("velzip_rar_test").unwrap();
        let src_file = work.join("hello_rar.txt");
        let payload = b"VelZip RAR5 roundtrip verification! 0123456789\n".repeat(400);
        fs::write(&src_file, &payload).unwrap();

        let rar_path = work.join("out.rar");
        let opts = ArchiveCreateOptions {
            model: "velzip".into(),
            seed: 42,
            block_size: 262_144,
            threads: 4,
            enable_preprocess: true,
            solid: true,
            smart_store: true,
            excludes: Vec::new(),
        };
        let sum = create_universal_archive(&rar_path, std::slice::from_ref(&src_file), &opts, None)
            .unwrap();
        assert_eq!(sum.num_files, 1);
        assert!(sum.archive_bytes > 0 && sum.archive_bytes < payload.len() as u64);

        let info = inspect_universal_archive(&rar_path).unwrap();
        assert_eq!(info.num_files, 1);
        assert!(info.entries.iter().any(|e| e.path == "hello_rar.txt"));

        let (_, verified, _) =
            extract_or_test_universal(&rar_path, None, false, true, 4, None).unwrap();
        assert_eq!(verified, 1);

        let ext_dir = work.join("ext");
        extract_or_test_universal(&rar_path, Some(&ext_dir), false, true, 4, None).unwrap();
        assert_eq!(fs::read(ext_dir.join("hello_rar.txt")).unwrap(), payload);

        let _ = fs::remove_dir_all(&work);
    }
}

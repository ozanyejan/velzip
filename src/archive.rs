use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

use crate::format::{FORMAT_VERSION_V5, MAGIC};
use crate::models::model_name_from_id;
use crate::sha256::{hex_encode, sha256};
use crate::{decompress_bytes_with_progress, decompress_bytes_with_threads, ProgressCallback};

pub const ARCHIVE_HEADER_SIZE_V5: usize = 115;

pub const ARCHIVE_FLAG_PREPROCESS: u8 = 0x01;
pub const ARCHIVE_FLAG_SOLID: u8 = 0x02;
pub const ARCHIVE_FLAG_SMART_STORE: u8 = 0x04;
pub const ARCHIVE_FLAG_PREFLATE: u8 = 0x08;

pub const STORE_MODE_SOLID_AI: u8 = 0;
pub const STORE_MODE_RAW_STORE: u8 = 2;
pub const STORE_MODE_CONTAINER_PREFLATE: u8 = 3;

#[derive(Debug, Clone)]
pub struct ArchiveEntry {
    pub rel_path: String,
    pub is_dir: bool,
    pub is_executable: bool,
    pub store_mode: u8,
    pub orig_size: u64,
    pub mtime_secs: u64,
    pub stream_offset: u64,
    pub sha256: [u8; 32],
}

#[derive(Debug, Clone)]
pub struct ArchiveHeaderV5 {
    pub model_id: u8,
    pub flags: u8,
    pub seed: u32,
    pub block_size: u32,
    pub num_entries: u32,
    pub manifest_orig_len: u32,
    pub manifest_comp_len: u32,
    pub solid_orig_len: u64,
    pub solid_comp_len: u64,
    pub raw_store_len: u64,
    pub manifest_sha256: [u8; 32],
    pub solid_sha256: [u8; 32],
}

#[derive(Debug, Clone)]
pub struct ArchiveCreateOptions {
    pub model: String,
    pub seed: u32,
    pub block_size: usize,
    pub threads: usize,
    pub enable_preprocess: bool,
    pub solid: bool,
    pub smart_store: bool,
    pub excludes: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ArchiveSummary {
    pub num_files: usize,
    pub num_dirs: usize,
    pub total_orig_bytes: u64,
    pub archive_bytes: u64,
    pub solid_files: usize,
    pub smart_stored_files: usize,
    pub elapsed_secs: f64,
}

#[derive(Debug, Clone)]
pub struct ArchiveInfo {
    pub version: u8,
    pub model_name: String,
    pub flags: u8,
    pub seed: u32,
    pub block_size: u32,
    pub archive_size: u64,
    pub total_orig_size: u64,
    pub solid_orig_len: u64,
    pub solid_comp_len: u64,
    pub raw_store_len: u64,
    pub entries: Vec<ArchiveEntry>,
}

pub fn is_already_compressed_ext(path: &str) -> bool {
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    matches!(
        ext.as_str(),
        "webp"
            | "gif"
            | "avif"
            | "heic"
            | "heif"
            | "jxl"
            | "mp4"
            | "mkv"
            | "avi"
            | "mov"
            | "webm"
            | "m4v"
            | "wmv"
            | "flv"
            | "3gp"
            | "mp3"
            | "aac"
            | "m4a"
            | "ogg"
            | "opus"
            | "flac"
            | "wma"
            | "7z"
            | "rar"
            | "bz2"
            | "tbz2"
            | "xz"
            | "txz"
            | "zst"
            | "tzst"
            | "lz4"
            | "lzma"
            | "cab"
            | "br"
            | "woff2"
            | "vzip"
    )
}

fn is_windows_reserved_device_name(component: &str) -> bool {
    let stem = component.split('.').next().unwrap_or(component);
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

pub fn sanitize_rel_path(raw: &str) -> Result<String, String> {
    let cleaned = raw.replace('\\', "/");
    if cleaned.contains('\0') {
        return Err(format!("Unsafe archive path containing NUL: {:?}", raw));
    }
    let mut parts: Vec<&str> = Vec::new();
    for comp in Path::new(&cleaned).components() {
        match comp {
            Component::Normal(os) => {
                let s = os
                    .to_str()
                    .ok_or_else(|| format!("Non-UTF8 archive path component: {:?}", raw))?;
                if s.is_empty()
                    || s == "."
                    || s == ".."
                    || s.contains(':')
                    || s.ends_with('.')
                    || s.ends_with(' ')
                    || is_windows_reserved_device_name(s)
                {
                    return Err(format!("Unsafe path component '{}' in '{}'", s, raw));
                }
                parts.push(s);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("Zip-Slip blocked unsafe path: '{}'", raw));
            }
        }
    }
    if parts.is_empty() {
        return Err(format!("Empty archive path: '{}'", raw));
    }
    Ok(parts.join("/"))
}

fn ensure_no_symlink_components(base: &Path, target: &Path) -> Result<(), String> {
    let rel = target.strip_prefix(base).map_err(|_| {
        format!(
            "Target escapes destination directory: '{}'",
            target.display()
        )
    })?;
    let mut cur = base.to_path_buf();
    for comp in rel.components() {
        cur.push(comp);
        if let Ok(meta) = fs::symlink_metadata(&cur) {
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "Refusing to traverse or overwrite symlink: '{}'",
                    cur.display()
                ));
            }
        }
    }
    Ok(())
}

fn should_exclude(rel_path: &str, name: &str, excludes: &[String]) -> bool {
    let rel_l = rel_path.to_ascii_lowercase();
    let name_l = name.to_ascii_lowercase();
    for pat in excludes {
        let p = pat.trim().to_ascii_lowercase();
        if p.is_empty() {
            continue;
        }
        if let Some(suffix) = p.strip_prefix('*') {
            if name_l.ends_with(suffix) || rel_l.ends_with(suffix) {
                return true;
            }
        } else if name_l == p
            || rel_l == p
            || rel_l.starts_with(&format!("{}/", p))
            || rel_l.contains(&format!("/{}/", p))
            || rel_l.ends_with(&format!("/{}", p))
        {
            return true;
        }
    }
    false
}

struct CollectedItem {
    abs_path: PathBuf,
    rel_path: String,
    is_dir: bool,
    is_executable: bool,
    mtime_secs: u64,
}

fn file_mtime_secs(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(unix)]
fn file_is_executable(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    (meta.permissions().mode() & 0o111) != 0
}

#[cfg(not(unix))]
fn file_is_executable(_meta: &fs::Metadata) -> bool {
    false
}

fn hash_file_streaming(path: &Path) -> Result<(u64, [u8; 32]), String> {
    let mut f =
        File::open(path).map_err(|e| format!("Failed to open '{}': {}", path.display(), e))?;
    let mut hasher = crate::sha256::Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    let mut total = 0u64;
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| format!("Failed to read '{}': {}", path.display(), e))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    Ok((total, hasher.finalize()))
}

enum RawSource {
    FilePath(PathBuf),
    Memory(Vec<u8>),
}

fn walk_dir_recursive(
    root: &Path,
    prefix: &str,
    excludes: &[String],
    out: &mut Vec<CollectedItem>,
) -> Result<(), String> {
    let mut entries: Vec<fs::DirEntry> = fs::read_dir(root)
        .map_err(|e| format!("Failed to read dir '{}': {}", root.display(), e))?
        .filter_map(|r| r.ok())
        .collect();
    entries.sort_by_key(|a| a.file_name());

    for entry in entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        let rel = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{}/{}", prefix, name)
        };
        if should_exclude(&rel, &name, excludes) {
            continue;
        }
        let meta = fs::symlink_metadata(&path)
            .map_err(|e| format!("Failed to stat '{}': {}", path.display(), e))?;
        let mtime = file_mtime_secs(&meta);
        if meta.is_dir() {
            out.push(CollectedItem {
                abs_path: path.clone(),
                rel_path: rel.clone(),
                is_dir: true,
                is_executable: false,
                mtime_secs: mtime,
            });
            walk_dir_recursive(&path, &rel, excludes, out)?;
        } else if meta.is_file() {
            out.push(CollectedItem {
                abs_path: path,
                rel_path: rel,
                is_dir: false,
                is_executable: file_is_executable(&meta),
                mtime_secs: mtime,
            });
        }
    }
    Ok(())
}

fn collect_inputs(inputs: &[PathBuf], excludes: &[String]) -> Result<Vec<CollectedItem>, String> {
    let mut items = Vec::new();
    for inp in inputs {
        if !inp.exists() {
            return Err(format!("Input path not found: '{}'", inp.display()));
        }
        let meta =
            fs::metadata(inp).map_err(|e| format!("Failed to stat '{}': {}", inp.display(), e))?;
        let base_name = inp
            .file_name()
            .and_then(|s| s.to_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| "root".to_string());
        if should_exclude(&base_name, &base_name, excludes) {
            continue;
        }
        let mtime = file_mtime_secs(&meta);
        if meta.is_dir() {
            let prefix = if inp == Path::new(".") {
                String::new()
            } else {
                items.push(CollectedItem {
                    abs_path: inp.clone(),
                    rel_path: base_name.clone(),
                    is_dir: true,
                    is_executable: false,
                    mtime_secs: mtime,
                });
                base_name
            };
            walk_dir_recursive(inp, &prefix, excludes, &mut items)?;
        } else if meta.is_file() {
            items.push(CollectedItem {
                abs_path: inp.clone(),
                rel_path: base_name,
                is_dir: false,
                is_executable: file_is_executable(&meta),
                mtime_secs: mtime,
            });
        }
    }
    Ok(items)
}

impl ArchiveHeaderV5 {
    pub fn to_bytes(&self) -> [u8; ARCHIVE_HEADER_SIZE_V5] {
        let mut buf = [0u8; ARCHIVE_HEADER_SIZE_V5];
        buf[0..4].copy_from_slice(MAGIC);
        buf[4] = FORMAT_VERSION_V5;
        buf[5] = self.model_id;
        buf[6] = self.flags;
        buf[7..11].copy_from_slice(&self.seed.to_be_bytes());
        buf[11..15].copy_from_slice(&self.block_size.to_be_bytes());
        buf[15..19].copy_from_slice(&self.num_entries.to_be_bytes());
        buf[19..23].copy_from_slice(&self.manifest_orig_len.to_be_bytes());
        buf[23..27].copy_from_slice(&self.manifest_comp_len.to_be_bytes());
        buf[27..35].copy_from_slice(&self.solid_orig_len.to_be_bytes());
        buf[35..43].copy_from_slice(&self.solid_comp_len.to_be_bytes());
        buf[43..51].copy_from_slice(&self.raw_store_len.to_be_bytes());
        buf[51..83].copy_from_slice(&self.manifest_sha256);
        buf[83..115].copy_from_slice(&self.solid_sha256);
        buf
    }

    pub fn from_bytes(buf: &[u8]) -> Result<Self, String> {
        if buf.len() < ARCHIVE_HEADER_SIZE_V5 {
            return Err("Archive truncated (header < 115 bytes)".to_string());
        }
        if &buf[0..4] != MAGIC {
            return Err("Invalid VZIP magic bytes".to_string());
        }
        if buf[4] != FORMAT_VERSION_V5 {
            return Err(format!("Expected VZIP v5 archive, got version {}", buf[4]));
        }
        let mut manifest_sha256 = [0u8; 32];
        let mut solid_sha256 = [0u8; 32];
        manifest_sha256.copy_from_slice(&buf[51..83]);
        solid_sha256.copy_from_slice(&buf[83..115]);
        Ok(Self {
            model_id: buf[5],
            flags: buf[6],
            seed: u32::from_be_bytes([buf[7], buf[8], buf[9], buf[10]]),
            block_size: u32::from_be_bytes([buf[11], buf[12], buf[13], buf[14]]),
            num_entries: u32::from_be_bytes([buf[15], buf[16], buf[17], buf[18]]),
            manifest_orig_len: u32::from_be_bytes([buf[19], buf[20], buf[21], buf[22]]),
            manifest_comp_len: u32::from_be_bytes([buf[23], buf[24], buf[25], buf[26]]),
            solid_orig_len: u64::from_be_bytes(buf[27..35].try_into().unwrap()),
            solid_comp_len: u64::from_be_bytes(buf[35..43].try_into().unwrap()),
            raw_store_len: u64::from_be_bytes(buf[43..51].try_into().unwrap()),
            manifest_sha256,
            solid_sha256,
        })
    }
}

fn serialize_manifest(entries: &[ArchiveEntry]) -> Vec<u8> {
    let mut out = Vec::with_capacity(entries.len() * 64);
    for e in entries {
        let pb = e.rel_path.as_bytes();
        out.extend_from_slice(&(pb.len() as u16).to_be_bytes());
        out.extend_from_slice(pb);
        let entry_flags = (if e.is_dir { 1u8 } else { 0u8 })
            | (if !e.is_dir && e.is_executable {
                2u8
            } else {
                0u8
            });
        out.push(entry_flags);
        out.push(e.store_mode);
        out.extend_from_slice(&e.orig_size.to_be_bytes());
        out.extend_from_slice(&e.mtime_secs.to_be_bytes());
        out.extend_from_slice(&e.stream_offset.to_be_bytes());
        out.extend_from_slice(&e.sha256);
    }
    out
}

fn deserialize_manifest(data: &[u8], num_entries: u32) -> Result<Vec<ArchiveEntry>, String> {
    let max_possible = data.len() / 60;
    if (num_entries as usize) > max_possible {
        return Err(format!(
            "Corrupted manifest: num_entries {} exceeds data capacity {}",
            num_entries, max_possible
        ));
    }
    let mut entries = Vec::with_capacity(num_entries as usize);
    let mut pos = 0usize;
    for _ in 0..num_entries {
        if pos + 2 > data.len() {
            return Err("Corrupted manifest: truncated path_len".to_string());
        }
        let plen = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
        pos += 2;
        if pos
            .checked_add(plen)
            .and_then(|v| v.checked_add(58))
            .map_or(true, |e| e > data.len())
        {
            return Err("Corrupted manifest: truncated entry".to_string());
        }
        let raw_path = std::str::from_utf8(&data[pos..pos + plen])
            .map_err(|_| "Invalid UTF-8 path in manifest".to_string())?;
        let rel_path = sanitize_rel_path(raw_path)?;
        pos += plen;
        let entry_flags = data[pos];
        let is_dir = (entry_flags & 0x01) != 0;
        let is_executable = !is_dir && (entry_flags & 0x02) != 0;
        let store_mode = data[pos + 1];
        pos += 2;
        let orig_size = u64::from_be_bytes(data[pos..pos + 8].try_into().unwrap());
        pos += 8;
        let mtime_secs = u64::from_be_bytes(data[pos..pos + 8].try_into().unwrap());
        pos += 8;
        let stream_offset = u64::from_be_bytes(data[pos..pos + 8].try_into().unwrap());
        pos += 8;
        let mut h = [0u8; 32];
        h.copy_from_slice(&data[pos..pos + 32]);
        pos += 32;
        entries.push(ArchiveEntry {
            rel_path,
            is_dir,
            is_executable,
            store_mode,
            orig_size,
            mtime_secs,
            stream_offset,
            sha256: h,
        });
    }
    Ok(entries)
}

pub fn detect_velzip_version(path: &Path) -> Result<Option<u8>, String> {
    let mut f =
        File::open(path).map_err(|e| format!("Failed to open '{}': {}", path.display(), e))?;
    let mut hdr = [0u8; 5];
    let n = f.read(&mut hdr).map_err(|e| format!("Read error: {}", e))?;
    if n < 5 || &hdr[0..4] != MAGIC {
        return Ok(None);
    }
    Ok(Some(hdr[4]))
}

pub fn create_velzip_archive(
    archive_path: &Path,
    inputs: &[PathBuf],
    opts: &ArchiveCreateOptions,
    progress: Option<&ProgressCallback>,
) -> Result<ArchiveSummary, String> {
    let t0 = Instant::now();
    let mut items = collect_inputs(inputs, &opts.excludes)?;
    if items.is_empty() {
        return Err("No files or directories matched to archive".to_string());
    }

    if opts.solid {
        items.sort_by(|a, b| {
            b.is_dir.cmp(&a.is_dir).then_with(|| {
                let ext_a = Path::new(&a.rel_path)
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let ext_b = Path::new(&b.rel_path)
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                ext_a.cmp(&ext_b).then_with(|| {
                    a.rel_path
                        .to_ascii_lowercase()
                        .cmp(&b.rel_path.to_ascii_lowercase())
                })
            })
        });
    } else {
        items.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| a.rel_path.cmp(&b.rel_path))
        });
    }

    let mut entries: Vec<ArchiveEntry> = Vec::with_capacity(items.len());
    let mut solid_buf: Vec<u8> = Vec::new();
    let mut solid_hasher = crate::sha256::Sha256::new();
    let mut last_solid_digest = [0u8; 32];
    let mut any_preflated = false;
    let mut single_solid_orig_backup: Option<Vec<u8>> = None;
    let mut raw_sources: Vec<RawSource> = Vec::new();
    let mut raw_store_len = 0u64;
    let mut num_files = 0usize;
    let mut num_dirs = 0usize;
    let mut solid_files = 0usize;
    let mut smart_stored_files = 0usize;
    let mut total_orig_bytes = 0u64;

    for item in &items {
        let rel = sanitize_rel_path(&item.rel_path)?;
        if item.is_dir {
            num_dirs += 1;
            entries.push(ArchiveEntry {
                rel_path: rel,
                is_dir: true,
                is_executable: false,
                store_mode: STORE_MODE_RAW_STORE,
                orig_size: 0,
                mtime_secs: item.mtime_secs,
                stream_offset: 0,
                sha256: [0u8; 32],
            });
            continue;
        }

        let file_meta_len = fs::metadata(&item.abs_path)
            .map_err(|e| format!("Failed to stat '{}': {}", item.abs_path.display(), e))?
            .len();
        let use_raw = opts.smart_store && (file_meta_len == 0 || is_already_compressed_ext(&rel));
        if use_raw {
            let (sz, digest) = hash_file_streaming(&item.abs_path)?;
            num_files += 1;
            total_orig_bytes += sz;
            let off = raw_store_len;
            raw_store_len += sz;
            if sz > 0 {
                smart_stored_files += 1;
                raw_sources.push(RawSource::FilePath(item.abs_path.clone()));
            }
            entries.push(ArchiveEntry {
                rel_path: rel,
                is_dir: false,
                is_executable: item.is_executable,
                store_mode: STORE_MODE_RAW_STORE,
                orig_size: sz,
                mtime_secs: item.mtime_secs,
                stream_offset: off,
                sha256: digest,
            });
        } else {
            let data = fs::read(&item.abs_path)
                .map_err(|e| format!("Failed to read '{}': {}", item.abs_path.display(), e))?;
            let digest = sha256(&data);
            let sz = data.len() as u64;
            num_files += 1;
            total_orig_bytes += sz;

            let off = solid_buf.len() as u64;
            let preflated = if opts.enable_preprocess {
                crate::container::try_preflate_container_mt(&data, opts.threads)
            } else {
                None
            };
            let (entry_mode, chunk_data) = match preflated {
                Some(blob) => {
                    any_preflated = true;
                    if solid_files == 0 && items.len() == 1 {
                        single_solid_orig_backup = Some(data);
                    }
                    (STORE_MODE_CONTAINER_PREFLATE, blob)
                }
                None => (STORE_MODE_SOLID_AI, data),
            };
            if solid_files == 0 {
                solid_buf = chunk_data;
            } else {
                if solid_files == 1 {
                    solid_hasher.update(&solid_buf);
                }
                solid_buf.extend_from_slice(&chunk_data);
                solid_hasher.update(&chunk_data);
            }
            last_solid_digest = digest;
            solid_files += 1;
            entries.push(ArchiveEntry {
                rel_path: rel,
                is_dir: false,
                is_executable: item.is_executable,
                store_mode: entry_mode,
                orig_size: sz,
                mtime_secs: item.mtime_secs,
                stream_offset: off,
                sha256: digest,
            });
        }
    }

    let mut solid_digest = if solid_files == 1 && !any_preflated {
        last_solid_digest
    } else if solid_files == 1 {
        sha256(&solid_buf)
    } else {
        solid_hasher.finalize()
    };
    let mut solid_comp = if solid_buf.is_empty() {
        if let Some(cb) = progress {
            cb(1, 1);
        }
        Vec::new()
    } else {
        crate::compress_bytes_v4_with_digest(
            &solid_buf,
            &opts.model,
            opts.seed,
            opts.block_size,
            opts.threads,
            opts.enable_preprocess,
            progress,
            Some(solid_digest),
        )?
    };

    if solid_files == 1 && raw_store_len == 0 {
        if let Some(entry) = entries
            .iter_mut()
            .find(|e| !e.is_dir && e.store_mode != STORE_MODE_RAW_STORE)
        {
            if solid_comp.len() as u64 >= entry.orig_size {
                let fallback_bytes = if let Some(orig_bytes) = single_solid_orig_backup.take() {
                    orig_bytes
                } else if !any_preflated {
                    std::mem::take(&mut solid_buf)
                } else {
                    Vec::new()
                };
                if !fallback_bytes.is_empty() {
                    raw_store_len = fallback_bytes.len() as u64;
                    raw_sources.push(RawSource::Memory(fallback_bytes));
                    entry.store_mode = STORE_MODE_RAW_STORE;
                    entry.stream_offset = 0;
                    solid_buf.clear();
                    solid_comp.clear();
                    solid_digest = sha256(&[]);
                    any_preflated = false;
                    solid_files = 0;
                    smart_stored_files += 1;
                }
            }
        }
    }

    let manifest_raw = serialize_manifest(&entries);
    let manifest_digest = sha256(&manifest_raw);
    let manifest_comp = if manifest_raw.len() > 512 {
        let c = crate::compress_bytes_v4_with_digest(
            &manifest_raw,
            "velzip",
            opts.seed,
            131_072,
            1,
            false,
            None,
            Some(manifest_digest),
        )?;
        if c.len() < manifest_raw.len() {
            c
        } else {
            manifest_raw.clone()
        }
    } else {
        manifest_raw.clone()
    };

    let model_id = crate::models::model_id_from_name(&opts.model)?;
    let mut flags = 0u8;
    if opts.enable_preprocess {
        flags |= ARCHIVE_FLAG_PREPROCESS;
    }
    if opts.solid {
        flags |= ARCHIVE_FLAG_SOLID;
    }
    if opts.smart_store {
        flags |= ARCHIVE_FLAG_SMART_STORE;
    }
    if any_preflated {
        flags |= ARCHIVE_FLAG_PREFLATE;
    }

    let header = ArchiveHeaderV5 {
        model_id,
        flags,
        seed: opts.seed,
        block_size: opts.block_size.min(u32::MAX as usize) as u32,
        num_entries: entries.len() as u32,
        manifest_orig_len: manifest_raw.len() as u32,
        manifest_comp_len: manifest_comp.len() as u32,
        solid_orig_len: solid_buf.len() as u64,
        solid_comp_len: solid_comp.len() as u64,
        raw_store_len,
        manifest_sha256: manifest_digest,
        solid_sha256: solid_digest,
    };

    if let Some(parent) = archive_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| {
                format!("Failed to create output dir '{}': {}", parent.display(), e)
            })?;
        }
    }
    let mut f = File::create(archive_path)
        .map_err(|e| format!("Failed to create '{}': {}", archive_path.display(), e))?;
    f.write_all(&header.to_bytes())
        .map_err(|e| format!("Write header failed: {}", e))?;
    f.write_all(&manifest_comp)
        .map_err(|e| format!("Write manifest failed: {}", e))?;
    f.write_all(&solid_comp)
        .map_err(|e| format!("Write solid payload failed: {}", e))?;
    let mut copy_buf = vec![0u8; 1024 * 1024];
    for src in raw_sources {
        match src {
            RawSource::FilePath(path) => {
                let mut rf = File::open(&path)
                    .map_err(|e| format!("Failed to open '{}': {}", path.display(), e))?;
                loop {
                    let n = rf.read(&mut copy_buf).map_err(|e| {
                        format!("Read raw store '{}' failed: {}", path.display(), e)
                    })?;
                    if n == 0 {
                        break;
                    }
                    f.write_all(&copy_buf[..n])
                        .map_err(|e| format!("Write raw store failed: {}", e))?;
                }
            }
            RawSource::Memory(bytes) => {
                f.write_all(&bytes)
                    .map_err(|e| format!("Write raw store failed: {}", e))?;
            }
        }
    }
    f.flush().map_err(|e| format!("Flush failed: {}", e))?;

    let archive_bytes = ARCHIVE_HEADER_SIZE_V5 as u64
        + manifest_comp.len() as u64
        + solid_comp.len() as u64
        + raw_store_len;

    Ok(ArchiveSummary {
        num_files,
        num_dirs,
        total_orig_bytes,
        archive_bytes,
        solid_files,
        smart_stored_files,
        elapsed_secs: t0.elapsed().as_secs_f64(),
    })
}

pub fn inspect_velzip_archive(archive_path: &Path) -> Result<ArchiveInfo, String> {
    let meta = fs::metadata(archive_path)
        .map_err(|e| format!("Failed to stat '{}': {}", archive_path.display(), e))?;
    let archive_size = meta.len();
    let mut f = File::open(archive_path)
        .map_err(|e| format!("Failed to open '{}': {}", archive_path.display(), e))?;
    let mut peek = [0u8; 5];
    f.read_exact(&mut peek)
        .map_err(|e| format!("Failed to read header: {}", e))?;
    if &peek[0..4] != MAGIC {
        return Err("Not a valid .vzip archive".to_string());
    }
    f.seek(SeekFrom::Start(0))
        .map_err(|e| format!("Seek failed: {}", e))?;

    let ver = peek[4];
    if ver == FORMAT_VERSION_V5 {
        let mut hbuf = [0u8; ARCHIVE_HEADER_SIZE_V5];
        f.read_exact(&mut hbuf)
            .map_err(|e| format!("Failed to read v5 header: {}", e))?;
        let hdr = ArchiveHeaderV5::from_bytes(&hbuf)?;
        let expected_total = (ARCHIVE_HEADER_SIZE_V5 as u64)
            .checked_add(hdr.manifest_comp_len as u64)
            .and_then(|v| v.checked_add(hdr.solid_comp_len))
            .and_then(|v| v.checked_add(hdr.raw_store_len))
            .ok_or_else(|| "Corrupted v5 header: section length overflow".to_string())?;
        if expected_total > archive_size {
            return Err(format!(
                "Corrupted v5 header: declared size {} exceeds archive size {}",
                expected_total, archive_size
            ));
        }

        let mcomp_len = usize::try_from(hdr.manifest_comp_len)
            .map_err(|_| "Manifest length overflow".to_string())?;
        let mut mcomp = vec![0u8; mcomp_len];
        f.read_exact(&mut mcomp)
            .map_err(|e| format!("Failed to read v5 manifest: {}", e))?;

        let mraw = if hdr.manifest_comp_len < hdr.manifest_orig_len {
            let (raw, _) = decompress_bytes_with_threads(&mcomp, 1)?;
            raw
        } else {
            mcomp
        };
        if mraw.len() != hdr.manifest_orig_len as usize {
            return Err("Corrupted v5 manifest: length mismatch".to_string());
        }
        if sha256(&mraw) != hdr.manifest_sha256 {
            return Err("Corrupted v5 manifest: SHA-256 mismatch!".to_string());
        }
        let entries = deserialize_manifest(&mraw, hdr.num_entries)?;
        let total_orig_size: u64 = entries.iter().map(|e| e.orig_size).sum();

        Ok(ArchiveInfo {
            version: FORMAT_VERSION_V5,
            model_name: model_name_from_id(hdr.model_id).to_string(),
            flags: hdr.flags,
            seed: hdr.seed,
            block_size: hdr.block_size,
            archive_size,
            total_orig_size,
            solid_orig_len: hdr.solid_orig_len,
            solid_comp_len: hdr.solid_comp_len,
            raw_store_len: hdr.raw_store_len,
            entries,
        })
    } else {
        let mut hdr_bytes = [0u8; 64];
        let n = f
            .read(&mut hdr_bytes)
            .map_err(|e| format!("Read error: {}", e))?;
        let (hdr, rem) = crate::format::VelZipHeader::from_bytes(&hdr_bytes[..n])?;
        let hdr_sz = n.saturating_sub(rem.len());
        let stem = archive_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("output.bin")
            .to_string();
        let entry = ArchiveEntry {
            rel_path: stem,
            is_dir: false,
            is_executable: false,
            store_mode: STORE_MODE_SOLID_AI,
            orig_size: hdr.original_size,
            mtime_secs: file_mtime_secs(&meta),
            stream_offset: 0,
            sha256: hdr.sha256,
        };
        Ok(ArchiveInfo {
            version: hdr.version,
            model_name: model_name_from_id(hdr.model_id).to_string(),
            flags: hdr.flags,
            seed: hdr.seed,
            block_size: hdr.block_size,
            archive_size,
            total_orig_size: hdr.original_size,
            solid_orig_len: hdr.original_size,
            solid_comp_len: archive_size.saturating_sub(hdr_sz as u64),
            raw_store_len: 0,
            entries: vec![entry],
        })
    }
}

pub fn extract_or_test_velzip_archive(
    archive_path: &Path,
    dest_dir: Option<&Path>,
    flat: bool,
    overwrite: bool,
    threads: usize,
    progress: Option<&ProgressCallback>,
) -> Result<(ArchiveInfo, usize, f64), String> {
    extract_or_test_velzip_archive_filtered(
        archive_path,
        dest_dir,
        flat,
        overwrite,
        threads,
        None,
        progress,
    )
}

pub fn extract_or_test_velzip_archive_filtered(
    archive_path: &Path,
    dest_dir: Option<&Path>,
    flat: bool,
    overwrite: bool,
    threads: usize,
    only_entry: Option<&str>,
    progress: Option<&ProgressCallback>,
) -> Result<(ArchiveInfo, usize, f64), String> {
    let only_clean = match only_entry {
        Some(raw) => Some(sanitize_rel_path(raw)?),
        None => None,
    };
    let t0 = Instant::now();
    let info = inspect_velzip_archive(archive_path)?;

    if info.version != FORMAT_VERSION_V5 {
        let data = fs::read(archive_path)
            .map_err(|e| format!("Failed to read '{}': {}", archive_path.display(), e))?;
        let (restored, _) = decompress_bytes_with_progress(&data, threads, progress)?;
        if let Some(dir) = dest_dir {
            fs::create_dir_all(dir)
                .map_err(|e| format!("Failed to create dir '{}': {}", dir.display(), e))?;
            let safe_name = sanitize_rel_path(&info.entries[0].rel_path)?;
            if let Some(ref wanted) = only_clean {
                if wanted != &safe_name {
                    return Err(format!("Entry '{}' not found in archive", wanted));
                }
            }
            let out_path = dir.join(&safe_name);
            ensure_no_symlink_components(dir, &out_path)?;
            if !overwrite && out_path.exists() {
                return Err(format!(
                    "File already exists (use -y to overwrite): '{}'",
                    out_path.display()
                ));
            }
            fs::write(&out_path, &restored)
                .map_err(|e| format!("Failed to write '{}': {}", out_path.display(), e))?;
        }
        return Ok((info, 1, t0.elapsed().as_secs_f64()));
    }

    let mut f = File::open(archive_path)
        .map_err(|e| format!("Failed to open '{}': {}", archive_path.display(), e))?;
    let mut hbuf = [0u8; ARCHIVE_HEADER_SIZE_V5];
    f.read_exact(&mut hbuf)
        .map_err(|e| format!("Read v5 header failed: {}", e))?;
    let hdr = ArchiveHeaderV5::from_bytes(&hbuf)?;

    let solid_start = ARCHIVE_HEADER_SIZE_V5 as u64 + hdr.manifest_comp_len as u64;
    f.seek(SeekFrom::Start(solid_start))
        .map_err(|e| format!("Seek failed: {}", e))?;

    let mut solid_v4_digest: Option<[u8; 32]> = None;
    let solid_raw = if hdr.solid_comp_len > 0 {
        let scomp_len = usize::try_from(hdr.solid_comp_len)
            .map_err(|_| "Solid payload length overflow".to_string())?;
        if solid_start
            .checked_add(hdr.solid_comp_len)
            .map_or(true, |e| e > info.archive_size)
        {
            return Err("Corrupted v5 header: solid payload exceeds archive size".to_string());
        }
        let mut scomp = vec![0u8; scomp_len];
        f.read_exact(&mut scomp)
            .map_err(|e| format!("Failed to read solid payload: {}", e))?;

        let (dec, v4_hdr) = decompress_bytes_with_progress(&scomp, threads, progress)?;
        if dec.len() as u64 != hdr.solid_orig_len {
            return Err(format!(
                "Solid stream length mismatch: expected {}, got {}",
                hdr.solid_orig_len,
                dec.len()
            ));
        }
        if v4_hdr.sha256 != hdr.solid_sha256 {
            return Err("Corrupted v5 solid stream: SHA-256 mismatch!".to_string());
        }
        solid_v4_digest = Some(v4_hdr.sha256);
        dec
    } else {
        if let Some(cb) = progress {
            cb(1, 1);
        }
        Vec::new()
    };

    let raw_base = solid_start
        .checked_add(hdr.solid_comp_len)
        .ok_or_else(|| "Corrupted v5 header: raw section offset overflow".to_string())?;
    let mut raw_stream_buf = vec![0u8; 1024 * 1024];

    if let Some(dir) = dest_dir {
        fs::create_dir_all(dir)
            .map_err(|e| format!("Failed to create output dir '{}': {}", dir.display(), e))?;
    }

    let mut verified_files = 0usize;
    let mut matched_only = false;
    for entry in &info.entries {
        if let Some(ref wanted) = only_clean {
            if entry.is_dir || &entry.rel_path != wanted {
                continue;
            }
            matched_only = true;
        }
        if entry.is_dir {
            if let Some(dir) = dest_dir {
                if !flat {
                    let dpath = dir.join(&entry.rel_path);
                    ensure_no_symlink_components(dir, &dpath)?;
                    fs::create_dir_all(&dpath).map_err(|e| {
                        format!("Failed to create dir '{}': {}", dpath.display(), e)
                    })?;
                }
            }
            continue;
        }

        if entry.store_mode == STORE_MODE_RAW_STORE {
            let end_rel = entry
                .stream_offset
                .checked_add(entry.orig_size)
                .ok_or_else(|| format!("Raw entry offset overflow for '{}'", entry.rel_path))?;
            if end_rel > hdr.raw_store_len {
                return Err(format!("Corrupted raw offset for '{}'", entry.rel_path));
            }
            let seek_pos = raw_base
                .checked_add(entry.stream_offset)
                .ok_or_else(|| format!("Raw entry seek overflow for '{}'", entry.rel_path))?;
            f.seek(SeekFrom::Start(seek_pos))
                .map_err(|e| format!("Seek failed for '{}': {}", entry.rel_path, e))?;

            let mut out_file_opt: Option<(File, PathBuf)> = if let Some(dir) = dest_dir {
                let target = if flat {
                    let fname = Path::new(&entry.rel_path)
                        .file_name()
                        .ok_or_else(|| format!("Invalid filename '{}'", entry.rel_path))?;
                    dir.join(fname)
                } else {
                    dir.join(&entry.rel_path)
                };
                ensure_no_symlink_components(dir, &target)?;
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent).map_err(|e| {
                        format!("Failed to create dir '{}': {}", parent.display(), e)
                    })?;
                }
                if !overwrite && target.exists() {
                    return Err(format!(
                        "File already exists (use -y to overwrite): '{}'",
                        target.display()
                    ));
                }
                let out_f = File::create(&target)
                    .map_err(|e| format!("Failed to write '{}': {}", target.display(), e))?;
                Some((out_f, target))
            } else {
                None
            };

            let mut hasher = crate::sha256::Sha256::new();
            let mut rem = entry.orig_size;
            while rem > 0 {
                let to_read = (rem as usize).min(raw_stream_buf.len());
                f.read_exact(&mut raw_stream_buf[..to_read])
                    .map_err(|e| format!("Failed to read raw entry '{}': {}", entry.rel_path, e))?;
                hasher.update(&raw_stream_buf[..to_read]);
                if let Some((ref mut out_f, ref target)) = out_file_opt {
                    out_f
                        .write_all(&raw_stream_buf[..to_read])
                        .map_err(|e| format!("Failed to write '{}': {}", target.display(), e))?;
                }
                rem -= to_read as u64;
            }
            let actual_sha = hasher.finalize();
            if actual_sha != entry.sha256 {
                if let Some((_, ref target)) = out_file_opt {
                    let _ = fs::remove_file(target);
                }
                return Err(format!(
                    "SHA-256 mismatch for '{}': expected {}, got {}",
                    entry.rel_path,
                    hex_encode(&entry.sha256),
                    hex_encode(&actual_sha)
                ));
            }
            if let Some((out_f, ref target)) = out_file_opt {
                if entry.mtime_secs > 0 {
                    let _ = out_f.set_modified(UNIX_EPOCH + Duration::from_secs(entry.mtime_secs));
                }
                #[cfg(unix)]
                if entry.is_executable {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = fs::set_permissions(target, fs::Permissions::from_mode(0o755));
                }
                #[cfg(not(unix))]
                let _ = target;
            }
            verified_files += 1;
            continue;
        }

        let off = usize::try_from(entry.stream_offset)
            .map_err(|_| format!("Stream offset overflow for '{}'", entry.rel_path))?;
        let len = usize::try_from(entry.orig_size)
            .map_err(|_| format!("Entry size overflow for '{}'", entry.rel_path))?;
        let owned_preflate: Vec<u8>;
        let slice: &[u8] = if entry.store_mode == STORE_MODE_CONTAINER_PREFLATE {
            let hdr_end = off
                .checked_add(12)
                .ok_or_else(|| format!("VZPF offset overflow for '{}'", entry.rel_path))?;
            let hdr_slice = solid_raw
                .get(off..hdr_end)
                .ok_or_else(|| format!("Corrupted VZPF header offset for '{}'", entry.rel_path))?;
            if &hdr_slice[0..4] != crate::container::CONTAINER_MAGIC {
                return Err(format!("Invalid VZPF magic for '{}'", entry.rel_path));
            }
            let blob_len_u64 = u64::from_le_bytes(hdr_slice[4..12].try_into().unwrap());
            let blob_len = usize::try_from(blob_len_u64)
                .map_err(|_| format!("VZPF blob_len overflow for '{}'", entry.rel_path))?;
            let blob_end = off
                .checked_add(blob_len)
                .ok_or_else(|| format!("VZPF blob end overflow for '{}'", entry.rel_path))?;
            let blob = solid_raw
                .get(off..blob_end)
                .ok_or_else(|| format!("Truncated VZPF blob for '{}'", entry.rel_path))?;
            owned_preflate = crate::container::reconstruct_container_mt(blob, threads)?;
            &owned_preflate
        } else if entry.store_mode == STORE_MODE_SOLID_AI {
            let end = off
                .checked_add(len)
                .ok_or_else(|| format!("Entry offset overflow for '{}'", entry.rel_path))?;
            solid_raw
                .get(off..end)
                .ok_or_else(|| format!("Corrupted offset for '{}'", entry.rel_path))?
        } else {
            return Err(format!(
                "Unsupported store_mode {} for '{}'",
                entry.store_mode, entry.rel_path
            ));
        };

        let actual_sha = match solid_v4_digest {
            Some(d)
                if entry.store_mode == STORE_MODE_SOLID_AI
                    && off == 0
                    && len as u64 == hdr.solid_orig_len =>
            {
                d
            }
            _ => sha256(slice),
        };
        if actual_sha != entry.sha256 {
            return Err(format!(
                "SHA-256 mismatch for '{}': expected {}, got {}",
                entry.rel_path,
                hex_encode(&entry.sha256),
                hex_encode(&actual_sha)
            ));
        }
        verified_files += 1;

        if let Some(dir) = dest_dir {
            let target = if flat {
                let fname = Path::new(&entry.rel_path)
                    .file_name()
                    .ok_or_else(|| format!("Invalid filename '{}'", entry.rel_path))?;
                dir.join(fname)
            } else {
                dir.join(&entry.rel_path)
            };
            ensure_no_symlink_components(dir, &target)?;
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("Failed to create dir '{}': {}", parent.display(), e))?;
            }
            if !overwrite && target.exists() {
                return Err(format!(
                    "File already exists (use -y to overwrite): '{}'",
                    target.display()
                ));
            }
            let mut out_f = File::create(&target)
                .map_err(|e| format!("Failed to write '{}': {}", target.display(), e))?;
            out_f
                .write_all(slice)
                .map_err(|e| format!("Failed to write '{}': {}", target.display(), e))?;
            if entry.mtime_secs > 0 {
                let _ = out_f.set_modified(UNIX_EPOCH + Duration::from_secs(entry.mtime_secs));
            }
            #[cfg(unix)]
            if entry.is_executable {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&target, fs::Permissions::from_mode(0o755));
            }
        }
    }

    if let Some(ref wanted) = only_clean {
        if !matched_only {
            return Err(format!("Entry '{}' not found in archive", wanted));
        }
    }

    Ok((info, verified_files, t0.elapsed().as_secs_f64()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::{
        convert_archive, create_universal_archive, extract_or_test_universal,
        inspect_universal_archive,
    };

    #[test]
    fn test_sanitize_zip_slip_blocked() {
        assert!(sanitize_rel_path("../evil.txt").is_err());
        assert!(sanitize_rel_path("a/../../evil.txt").is_err());
        assert!(sanitize_rel_path("/etc/passwd").is_err());
        assert!(sanitize_rel_path("C:\\Windows\\system.ini").is_err());
        assert_eq!(sanitize_rel_path("a\\b/c.txt").unwrap(), "a/b/c.txt");
    }

    #[test]
    fn test_velzip_v5_solid_multifile_and_multiformat_roundtrip() {
        let base = std::env::temp_dir().join(format!("velzip_v5_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let src = base.join("src_proj");
        fs::create_dir_all(src.join("sub").join("empty_dir")).unwrap();

        let py1 = "def hello(x):\n    return x * 2 + 1\n".repeat(120);
        let py2 = "def hello_world(x):\n    return x * 2 + 3\n".repeat(120);
        let fake_jpg: Vec<u8> = (0..4096u32).map(|i| ((i * 73 + 19) & 0xFF) as u8).collect();

        fs::write(src.join("a.py"), py1.as_bytes()).unwrap();
        fs::write(src.join("sub").join("b.py"), py2.as_bytes()).unwrap();
        fs::write(src.join("photo.jpg"), &fake_jpg).unwrap();

        let opts = ArchiveCreateOptions {
            model: "velzip".to_string(),
            seed: 42,
            block_size: 131_072,
            threads: 2,
            enable_preprocess: true,
            solid: true,
            smart_store: true,
            excludes: vec!["*.tmp".to_string()],
        };

        let velzip_file = base.join("bundle.vzip");
        let sum = create_universal_archive(&velzip_file, std::slice::from_ref(&src), &opts, None)
            .unwrap();
        assert_eq!(sum.num_files, 3);
        assert!(sum.archive_bytes < sum.total_orig_bytes);

        let info = inspect_universal_archive(&velzip_file).unwrap();
        assert_eq!(info.version, FORMAT_VERSION_V5);
        assert_eq!(info.num_files, 3);

        let (_, verified, _) =
            extract_or_test_universal(&velzip_file, None, false, true, 2, None).unwrap();
        assert_eq!(verified, 3);

        let out_velzip = base.join("out_velzip");
        extract_or_test_universal(&velzip_file, Some(&out_velzip), false, true, 2, None).unwrap();
        assert_eq!(
            fs::read(out_velzip.join("src_proj").join("a.py")).unwrap(),
            py1.as_bytes()
        );
        assert_eq!(
            fs::read(out_velzip.join("src_proj").join("sub").join("b.py")).unwrap(),
            py2.as_bytes()
        );
        assert_eq!(
            fs::read(out_velzip.join("src_proj").join("photo.jpg")).unwrap(),
            fake_jpg
        );
        assert!(out_velzip
            .join("src_proj")
            .join("sub")
            .join("empty_dir")
            .is_dir());

        let caps = crate::formats::detect_capabilities();

        if caps.create_extensions.contains(&".tar.gz") {
            let tgz_file = base.join("bundle.tar.gz");
            create_universal_archive(&tgz_file, std::slice::from_ref(&src), &opts, None).unwrap();
            let tgz_info = inspect_universal_archive(&tgz_file).unwrap();
            assert_eq!(tgz_info.num_files, 3);
            let (_, tgz_ok, _) =
                extract_or_test_universal(&tgz_file, None, false, true, 2, None).unwrap();
            assert_eq!(tgz_ok, 3);

            let conv_tgz = base.join("converted_tgz.vzip");
            let (_, conv_sum) = convert_archive(&tgz_file, &conv_tgz, &opts, None).unwrap();
            assert_eq!(conv_sum.num_files, 3);
        }

        if caps.create_extensions.contains(&".zip") {
            let zip_file = base.join("bundle.zip");
            create_universal_archive(&zip_file, std::slice::from_ref(&src), &opts, None).unwrap();
            let zip_info = inspect_universal_archive(&zip_file).unwrap();
            assert_eq!(zip_info.num_files, 3);
            let (_, z_ok, _) =
                extract_or_test_universal(&zip_file, None, false, true, 2, None).unwrap();
            assert_eq!(z_ok, 3);

            let conv_velzip = base.join("converted.vzip");
            let (_, conv_sum) = convert_archive(&zip_file, &conv_velzip, &opts, None).unwrap();
            assert_eq!(conv_sum.num_files, 3);
        }

        if caps.create_extensions.contains(&".7z") {
            let sz_file = base.join("bundle.7z");
            create_universal_archive(&sz_file, std::slice::from_ref(&src), &opts, None).unwrap();
            let sz_info = inspect_universal_archive(&sz_file).unwrap();
            assert_eq!(sz_info.num_files, 3);
        }

        let _ = fs::remove_dir_all(&base);
    }
}

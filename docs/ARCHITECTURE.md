# Architecture

VelZip is split into two zero-dependency components communicating over a strict process boundary:

1. **Core Library and CLI (`src/`)**: Pure Rust (`edition = 2021`, zero external crates). Implements the `.vzip` compression engine, container codecs, SHA-256 verification, and universal archive interoperability.
2. **Windows Desktop Client (`desktop/`)**: Native .NET 8 WPF application (zero NuGet dependencies). Provides a full Windows file manager and archive explorer that invokes `velzip.exe` out-of-process with UTF-8 JSON metadata and progress streams.

---

## Compression Pipeline

```mermaid
flowchart LR
    A["Input Files / Folders"] --> B["Solid Grouping & Smart Store"]
    B --> C["Container Preflate (VZPF)"]
    C --> D["128 MiB Long-Range Deduplicator (VZLR)"]
    D --> E["Deterministic Parallel Blocks (256 KiB / 512 KiB)"]
    E --> F["Block Fingerprinter & Structural Preprocessor"]
    F --> G["VelZipEngine (LZ / BWT / BWT-LZP / O1-rANS)"]
    G --> H["SHA-256 Sealed .vzip v5 Archive"]
```

### Design Principles

- **Bit-Exact Determinism**: Each block receives an independent worker state and deterministic seed (`base_seed + block_index`). Block boundaries depend only on input length, never on core count, so `--threads 1` and `--threads N` emit identical bytes.
- **No Expansion Guarantee**: Every stage enforces an incompressibility guard. High-entropy media files bypass the solid stream via Smart Store; incompressible blocks bypass entropy coding via `BLOCK_FLAG_RAW_STORE`; preflated streams fall back to raw bytes if the result does not shrink.
- **Bounded Memory and Streaming I/O**: Each worker thread allocates a single reusable `VelZipEngine` instance inside `std::thread::scope` rather than reallocating scratch buffers per block. Files larger than 64 MiB stream through bounded-memory `compress_reader_to_writer` / `decompress_reader_to_writer` paths, and `STORE_MODE_RAW_STORE` archive entries stream directly between disk files in 1 MiB chunks.
- **Typed Error Surface & Narrow Public API**: The public crate boundary exposes `archive`, `error` (`VelZipError` / `VelZipResult`), `format`, `formats`, and `sha256`, keeping internal codec stages `pub(crate)`.
- **Portable SIMD & Low-Level `unsafe` Scope**: Release builds target baseline `x86-64` without `-C target-cpu=native`. `unsafe` code is confined to runtime-checked SHA-NI/AVX2 intrinsics (`sha256.rs`, `tensor_codec.rs`, `models/engine.rs`) and hot-path SWAR/table indexing (`models/engine.rs`, `models/bwt.rs`, `preflate.rs`, `lrm.rs`, `container.rs`, `text_struct.rs`) guarded by explicit input bounds, recursion limits, adversarial unit tests (`tests/security_hardening.rs`), and standalone `cargo-fuzz` harnesses (`fuzz/`).

---

## Multi-Format Interoperability

```mermaid
flowchart TD
    CLI["velzip CLI / formats.rs"] --> VZIP["Native Rust .vzip Engine"]
    CLI --> TAR["System tar (bsdtar / libarchive)"]
    CLI --> RAR["Optional User-Installed Rar / UnRAR"]
    GUI["desktop/ WPF Client"] -- "UTF-8 JSON & PROGRESS" --> CLI
```

- **Capability Probing (`velzip capabilities --json`)**: On startup, the desktop client queries `velzip` to determine the exact set of readable and writable formats available on the host OS (`libarchive` version and optional WinRAR presence). Unavailable extensions are hidden in creation dialogs and file pickers.
- **Locale-Independent Listing & Link Safety**: `tar -tvf` output varies across `bsdtar` locales (`Dec 26` vs `26 Ara`), GNU `tar` (`YYYY-MM-DD HH:MM`), and Windows usernames with spaces (`NT AUTHORITY`). The parser anchors on `<digits> <date> <time-or-year>` and rejects symlinks, hardlinks, device nodes, or unparseable entries during extraction.
- **Non-Interactive Safety**: External commands execute with `Stdio::null()` stdin, `--` argument terminators, `./` prefixing for `-`/`@` filenames, and non-interactive flags (`-p-` for `UnRAR`).

---

## Desktop Client Design (`desktop/`)

- **Process Isolation**: Long-running compression, extraction, and verification tasks execute in a cancellable background `velzip.exe` child process streaming structured `PROGRESS {...}` lines on stderr. The WPF UI thread remains responsive and never links native compression DLLs.
- **Zero-Dependency Localization**: All 8 UI locales (`desktop/Locales/*.json`) are compiled as embedded resources and served through `LocalizationService` (`INotifyPropertyChanged` indexer) with key-by-key English fallback and instant runtime switching persisted atomically to `%APPDATA%\VelZip\settings.json`.
- **Native Windows Integration**: Uses narrow Win32/COM interop (`dwmapi.dll` for dark titlebars on Windows 10/11, `shell32.dll` for Known Folders, COM `IFileOperation` with `FOFX_RECYCLEONDELETE` / `FOF_WANTNUKEWARNING` and long-path support falling back to `SHFileOperationW`, `ShellExecuteExW` Properties, and `kernel32.dll` Job Objects with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`), async background folder enumeration with `BulkObservableCollection` single-reset updates, pre-indexed `O(1)` archive directory navigation, and Mark-of-the-Web (`:Zone.Identifier`) propagation for archive previews.

---

## Module Map

| Path | Responsibility |
| :--- | :--- |
| `src/lib.rs` | Parallel block scheduler, streaming reader/writer framing, SHA-256 verification |
| `src/error.rs` | Typed `VelZipError` enum and `VelZipResult<T>` alias |
| `src/archive.rs` | `.vzip` v5 solid archive manifest, Zip-Slip sanitization, streaming Smart Store, Unix `+x` metadata |
| `src/format.rs` | v4 stream header serialization and validation |
| `src/formats.rs` | Universal format dispatch, capability detection, `bsdtar`/`UnRAR` adapters |
| `src/lrm.rs` | 128 MiB cross-block long-range match deduplicator (`VZLR`) |
| `src/container.rs` | `VZPF` format router and parallel container preflate/reconstruct |
| `src/preflate.rs` | Bit-exact Deflate / Zlib stream unpacking and verification |
| `src/exec_codec.rs` | PE/ELF/Mach-O/DEX/WASM/JVM/TAR structural codecs and BCJ2 |
| `src/image2d.rs`, `src/jpeg_codec.rs` | 2D MED lifting image codec and zero-IDCT baseline JPEG codec |
| `src/audio_pcm.rs` | 16/24-bit WAV/AIFF/AU Mid/Side + 8-tap Sign-LMS codec |
| `src/tensor_codec.rs`, `src/mesh_db_codec.rs` | ML tensor (Safetensors/NPY/GGUF/FITS) and 3D/DB/PCAP codecs |
| `src/preprocess.rs`, `src/text_struct.rs` | Block fingerprinter and reversible text/binary transforms |
| `src/models/engine.rs`, `src/models/bwt.rs` | `VelZipEngine` (LZ, SA-IS BWT, Order-8 LZP, 12-bit 4-way rANS) |
| `src/sha256.rs` | Scalar and runtime SHA-NI hardware-accelerated SHA-256 |
| `desktop/MainWindow.xaml(.cs)` | File explorer, breadcrumb bar, type-ahead jump, unified inspector |
| `desktop/ShellOps.cs` | Recycle Bin, clipboard `CF_HDROP`, terminal launcher, async SHA-256 |
| `desktop/LocalizationService.cs` | Embedded JSON i18n engine and OS culture resolution |

# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.0.0] - 2026-12-27

### Added
- **Core Engine (`src/`)**: Pure zero-dependency Rust compression engine (`VelZipEngine`) and `velzip` CLI supporting `.vzip` v5 solid archives with per-file SHA-256 verification, bounded-memory streaming I/O, typed `VelZipError` / `VelZipResult`, Unix `+x` permission preservation, and bit-exact multi-core determinism.
- **Structural Codecs**: Reversible format-aware preprocessors for executables (PE/ELF/Mach-O/DEX/WASM/JVM/TAR), containers (ZIP/APK/DOCX/PDF/PNG/JPEG), 2D images (BMP/TGA/PPM/TIFF/PNG), PCM audio (WAV/AIFF/AU), structured text (JSON/CSV/XML/logs), 3D/database binaries (STL/OBJ/PLY/GLB/LAS/SQLite/PCAP/DBF), and ML tensors (Safetensors/NPY/GGUF/FITS), plus a 128 MiB long-range deduplicator (`VZLR`).
- **Multi-Format Interoperability**: Unified create, list, test, extract, and convert workflows for `.vzip`, `.zip`, `.7z`, `.tar`, `.tar.gz`, `.tar.bz2`, `.tar.xz`, `.tar.zst`, and optional user-installed `.rar`, with runtime capability detection (`velzip capabilities --json`), GNU `tar` support on Linux, and locale-independent `bsdtar` parsing.
- **Windows Desktop Client (`desktop/`)**: Zero-dependency .NET 8 WPF file manager and archiver featuring dark titlebar chrome, Known Folders navigation, Explorer-style clickable breadcrumbs and editable address bar (with `%ENV%`/`~` expansion and nearest-parent recovery), incremental type-ahead navigation, async folder scanning, `O(1)` indexed archive browsing, COM `IFileOperation` Recycle Bin / long-path deletion, bidirectional Windows Explorer clipboard (`Ctrl+X/C/V`), drag-and-drop, live directory watching, unified archive/file inspector with async SHA-256 verification, 54 zero-dependency C# unit tests, and 8 built-in languages (`en`, `tr`, `de`, `es`, `fr`, `zh-CN`, `ja`, `ru`).
- **Documentation, Fuzzing & Automation**: Binary format specification (`docs/FORMAT.md`), architecture overview (`docs/ARCHITECTURE.md`), reproducible benchmarks (`docs/BENCHMARKS.md`), 8-language READMEs (`docs/readme/`), standalone `cargo-fuzz` targets (`fuzz/`), dual `MIT OR Apache-2.0` licensing with `NOTICE`, and GitHub Actions CI/Release workflows with `SHA256SUMS.txt` and build provenance attestations.

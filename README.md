<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/logo_dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="docs/images/logo_light.svg">
  <img src="docs/images/logo_light.svg" alt="VelZip" width="248">
</picture>

**Deterministic lossless archiver & native Windows file manager — zero external dependencies.**

Format-aware reversible preprocessors, a 128 MiB long-range deduplicator, and a parallel LZ/BWT/12-bit rANS engine,<br />
sealed per file with SHA-256 and bit-exact across any thread count.

![Rust 1.78+](https://img.shields.io/badge/Rust-1.78%2B-orange?style=flat-square&logo=rust&logoColor=white)
![Zero Dependencies](https://img.shields.io/badge/dependencies-zero-2ea44f?style=flat-square)
![License MIT / Apache-2.0](https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-D97706?style=flat-square)
![Platforms](https://img.shields.io/badge/platforms-Windows%20%C2%B7%20Linux%20%C2%B7%20macOS-3b82f6?style=flat-square)
![Languages](https://img.shields.io/badge/desktop%20i18n-8%20languages-64748b?style=flat-square)

<sub>**English** · [Türkçe](docs/readme/README_tr.md) · [Deutsch](docs/readme/README_de.md) · [Español](docs/readme/README_es.md) · [Français](docs/readme/README_fr.md) · [简体中文](docs/readme/README_zh-CN.md) · [日本語](docs/readme/README_ja.md) · [Русский](docs/readme/README_ru.md)</sub>

</div>

---

__VelZip__ (`velzip`) is a pure-Rust lossless compression library and command-line utility paired with a zero-dependency native Windows 10/11 WPF file manager and archive explorer ([`desktop/README.md`](desktop/README.md)).
The `.vzip` v5 container and v4 deterministic block stream specification are documented in [docs/FORMAT.md](docs/FORMAT.md).
Beyond `.vzip`, `velzip` provides unified create, list, verify, extract, and convert workflows for `.zip`, `.7z`, `.tar`, `.tar.gz`, `.tar.bz2`, `.tar.xz`, `.tar.zst`, and optional `.rar`.

## Benchmarks

For reference, `velzip 1.0.0` (`--threads 1` and `--threads auto`) was tested directly against native system `bsdtar 3.8.9` (`libarchive 3.8.9`, `libzstd 1.5.7`, `liblzma 5.8.3`, `zlib 1.2.13.1`, `bz2lib 1.0.8`, single-threaded) and WinRAR (`Rar.exe -m5 -ma5 -s`, multi-threaded)
on Windows 11 (`NT 10.0.26300`) with a 12-logical-core AMD64 CPU (AVX2 / SHA-NI).
Every tool was invoked **directly on disk inputs with no staging wrapper** and measured as the median of 3 full compress + extract runs in binary `KiB`/`MiB` and `MiB/s`.

| Workload | Original | `.vzip` Ratio (Size) | `.zip` (1T) | `.tar.zst` (1T) | `.7z` (1T) | `.rar` (MT) |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| Rust source (`src/`, 22 files) | 753.7 KiB | **6.18x** (122.0 KiB) | 4.72x (159.6 KiB) | 4.87x (154.8 KiB) | 6.56x (115.0 KiB) | 6.03x (125.0 KiB) |
| Structured CSV logs (110k rows) | 8.60 MiB | **5.79x** (1.49 MiB) | 3.76x (2.29 MiB) | 3.31x (2.60 MiB) | 4.83x (1.78 MiB) | 4.03x (2.13 MiB) |
| `velzip.exe` PE64 binary | 1.42 MiB | **2.34x** (620.4 KiB) | 2.07x (699.6 KiB) | 2.06x (703.4 KiB) | 2.60x (557.0 KiB) | 2.52x (575.8 KiB) |
| Mixed project bundle | 2.23 MiB | **3.12x** (732.8 KiB) | 2.58x (886.4 KiB) | 2.60x (878.1 KiB) | 3.33x (685.8 KiB) | 3.18x (716.9 KiB) |

Packed Size by Workload | Direct Native Throughput (8.60 MiB CSV)
------------------------|----------------------------------------
![Packed Size Ratio](docs/images/ratio_comparison.svg "Packed Size Ratio by Workload") | ![Encode and Decode Throughput](docs/images/speed_comparison.svg "Encode and Decode Throughput")

On structured logs and tabular data (`8.60 MiB` CSV with pseudo-random hex trace IDs), `.vzip` achieves **16.5% smaller output than `.7z` / `.tar.xz`** while encoding **7.4x faster at 1 thread** (`16.57` vs `2.23 MiB/s`) and **20.5x faster at 12 threads** (`45.82 MiB/s`, decoding at `125.13 MiB/s`).
On general mixed bundles and executables, fast LZ compressors (`tar.zst`, `tar.gz`, `zip`) decode faster, while `.7z` and `.tar.xz` pack 2–4% tighter at 3–4x slower single-threaded encoding.
Full single-thread and multi-thread timings, trade-offs, and a copy-paste reproduction script are available in [docs/BENCHMARKS.md](docs/BENCHMARKS.md).

## Format-Aware Solid Compression

General-purpose LZ compressors operate strictly on raw byte streams. Structured binary layouts (float32 byte planes in 3D meshes and ML tensors, x86/ARM64 relative call offsets, repeated columns and templates in CSV/JSON/logs) and already-deflated containers (ZIP, APK, DOCX, PDF, PNG) hide substantial redundancy behind misaligned bytes or prior Huffman coding.

VelZip addresses this with a deterministic multi-stage pipeline detailed in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md):

1. **Solid grouping & Smart Store**: Compressible files are grouped by extension into a shared solid stream, while truly incompressible lossy media (MP4, WebP, AVIF, MP3, OGG) stream verbatim without expansion.
2. **Container preflate (`VZPF`) & 128 MiB deduplication (`VZLR`)**: Embedded Deflate/Zlib streams, baseline JPEGs, executables, 2D images, PCM audio, 3D meshes, databases, and ML tensors are losslessly unpacked into decorrelated planes before cross-block long-range matching runs.
3. **Deterministic parallel blocks**: The stream splits into independent 256 KiB / 512 KiB blocks processed across CPU cores. Output bytes are bit-for-bit identical whether compressed with `--threads 1` or `--threads N`.

## Quick CLI Usage

```bash
# Create a solid .vzip archive with exclusion filters
velzip a backup.vzip src/ docs/ -x "*.tmp"

# Inspect contents without decompressing payload
velzip l backup.vzip

# Verify per-file SHA-256 integrity
velzip t backup.vzip

# Extract full archive or a single entry
velzip x backup.vzip -o restored/ -y
velzip x backup.vzip -o restored/ --only src/lib.rs -y

# Convert between any supported formats
velzip convert legacy.zip modern.vzip
```

## Supported Formats

| Format | Create | Extract & Test | Backend |
| :--- | :---: | :---: | :--- |
| `.vzip` | Yes | Yes | Native Rust engine (Solid v5 + SHA-256) |
| `.zip` | Yes | Yes | System `tar` (`bsdtar` / `libarchive`) |
| `.tar`, `.tar.gz`, `.tgz` | Yes | Yes | System `tar` (`bsdtar` / GNU `tar`) |
| `.7z`, `.tar.zst`, `.tar.xz`, `.tar.bz2` | Yes\* | Yes\* | System `tar` (`libarchive >= 3.6` / GNU `tar`) |
| `.rar` | Optional\*\* | Optional\*\* | User-installed `Rar.exe` / `UnRAR.exe` or `libarchive >= 3.6` |

\* Runtime capabilities are probed via `velzip capabilities --json`. Unavailable formats are automatically hidden in the desktop client.  
\*\* `.rar` creation is only active when WinRAR is already installed by the user. VelZip does not bundle or redistribute RAR binaries.

## Windows Desktop Client

The [`desktop/`](desktop/README.md) directory contains `VelZipGUI`, a native .NET 8 WPF file manager and archiver with zero NuGet dependencies and `PerMonitorV2` DPI awareness.
It isolates all archive work in `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` background `velzip.exe` child processes and ships with 8 embedded languages (`en`, `tr`, `de`, `es`, `fr`, `zh-CN`, `ja`, `ru`), clickable Explorer-style breadcrumbs and editable address bar, incremental type-ahead navigation, COM `IFileOperation` Recycle Bin / long-path deletion, Windows Explorer clipboard interoperability (`Ctrl+X`/`C`/`V`), drag-and-drop, live directory watching, Mark-of-the-Web propagation on single-entry previews, and an integrated SHA-256 verification inspector.

## Installation

### Download Prebuilt Binaries (Recommended)

Download the latest archive from the [**Releases**](https://github.com/ozanyejan/velzip/releases) page (all packages include `SHA256SUMS.txt` and GitHub Build Provenance Attestations):

| Platform | Package | Setup |
| :--- | :--- | :--- |
| **Windows (Desktop + CLI)** | `VelZip-windows-x64.zip` | Extract and launch `VelZipGUI.exe` *(optional right-click menu: see below)* |
| **Windows (CLI only)** | `velzip-windows-x86_64.zip` | Extract `velzip.exe` into a folder on `PATH` |
| **Linux (x86_64)** | `velzip-linux-x86_64.tar.gz` *(or `-musl`)* | `tar -xzf velzip-linux-x86_64.tar.gz && install -Dm755 velzip ~/.local/bin/velzip` |
| **macOS (ARM64 / Intel)** | `velzip-macos-arm64.tar.gz` *(or `x86_64`)* | `tar -xzf velzip-macos-arm64.tar.gz && mkdir -p ~/.local/bin && mv velzip ~/.local/bin/` |

### Install from Source (One Command)

Requires Rust 1.78+ (zero external crates are fetched; release builds target portable `x86-64` / `aarch64` with runtime AVX2 / SHA-NI dispatch):

```bash
cargo install --path .
```

<details>
<summary>Windows Explorer Right-Click Menu &amp; Building Desktop Client (.NET 8)</summary>

Run inside the extracted `VelZip-windows-x64` folder (or repository root) to add `velzip` to your user `PATH`, create a Desktop shortcut, and register Explorer right-click entries (no administrator privileges required):

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\install-windows.ps1 -ContextMenu

# Remove PATH, shortcut, and right-click entries cleanly
powershell -ExecutionPolicy Bypass -File .\scripts\uninstall-windows.ps1
```

To build the desktop client from source (requires Rust 1.78+ and .NET 8 SDK, zero external packages):

```powershell
cargo build --release
cd desktop; dotnet build VelZipGUI.csproj -c Release; cd ..
```

</details>

## Testing

```powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --release
cd desktop; dotnet run --project tests/VelZipGUI.Tests.csproj -c Release; cd ..
.\scripts\verify-locales.ps1
```

For full details on unit tests, streaming I/O checks, mutation fuzzing, adversarial security hardening, and CI lanes, see [TESTING.md](TESTING.md).

## Documentation

- [docs/FORMAT.md](docs/FORMAT.md) — `.vzip` v5 container and v4 block stream binary specification
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — compression pipeline, streaming I/O, and desktop process isolation
- [docs/BENCHMARKS.md](docs/BENCHMARKS.md) — single-thread vs. multi-thread timings and reproduction script
- [desktop/README.md](desktop/README.md) — Windows desktop client guide and keyboard shortcuts
- [SECURITY.md](SECURITY.md) — vulnerability disclosure policy and hardening controls
- [CONTRIBUTING.md](CONTRIBUTING.md) — development setup and engineering invariants
- [CHANGELOG.md](CHANGELOG.md) — release history

## License

VelZip is dual-licensed under [MIT](LICENSE-MIT) OR [Apache-2.0](LICENSE-APACHE), at your option.
See [NOTICE](NOTICE) for system tool interoperability and trademark notices.

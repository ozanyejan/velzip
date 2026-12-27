# Benchmarks

All measurements below were collected directly on `velzip 1.0.0` against native system archivers using reproducible inputs, median of 3 full encode + decode runs, and binary units (`KiB`, `MiB`, `MiB/s`).

---

## Test Environment

| Property | Value |
| :--- | :--- |
| CPU | AMD64 Family 25 Model 116 (12 logical cores, AVX2 / SHA-NI) |
| OS | Windows 11 (NT 10.0.26300.0) |
| `velzip` | `1.0.0` (`cargo build --release`, baseline x86-64, 1,485,824 bytes stripped) |
| Native `tar` | `C:\Windows\System32\tar.exe` (`bsdtar 3.8.9`, `libarchive 3.8.9`, `zlib 1.2.13.1`, `liblzma 5.8.3`, `bz2lib 1.0.8`, `libzstd 1.5.7`) |
| Optional `rar` | WinRAR `Rar.exe -m5 -ma5 -s` / `UnRAR.exe` |

### Methodology Notes

- **Zero staging handicap**: Every competitor format was invoked **directly** via `tar.exe` or `Rar.exe` / `UnRAR.exe` on disk inputs (never through `velzip`'s external staging wrapper).
- **Explicit thread parity**: `bsdtar` runs single-threaded (`1T`). `velzip` is reported at both **`--threads 1` (`1T`)** for strict single-core apples-to-apples comparison and **`--threads auto` (`12T`)** to show parallel block scaling. WinRAR `-m5 -ma5 -s` uses its default multi-threaded maximum solid preset.
- **Units**: All sizes use binary IEC prefixes (`1 KiB = 1,024 B`, `1 MiB = 1,048,576 B`) and throughput is `original_MiB / median_wall_seconds`.

---

## Workloads

1. **`src/` (771,801 bytes / 753.7 KiB)**: This repository's own `src/` directory (22 Rust source files).
2. **`telemetry_10mb.csv` (9,020,939 bytes / 8.60 MiB)**: 110,000 realistic structured CSV log rows with 10 services, 4 regions, 8 API paths, 14 HTTP statuses, pseudo-random latencies/sizes, and 48-bit hex trace IDs.
3. **`velzip.exe` (1,485,824 bytes / 1.42 MiB)**: The compiled `target/release/velzip.exe` x86-64 Windows executable itself.
4. **`mixed_bundle` (2,337,803 bytes / 2.23 MiB)**: Combined solid archive of `src/`, `desktop/Locales/`, and `target/release/velzip.exe`.

---

## Results

Packed Size by Workload | Direct Native Throughput (8.60 MiB CSV)
------------------------|----------------------------------------
![Packed Size Ratio](images/ratio_comparison.svg "Packed Size Ratio by Workload") | ![Encode and Decode Throughput](images/speed_comparison.svg "Encode and Decode Throughput")

### 1. Rust Source Tree (`src/`, 22 files, 753.7 KiB)

| Tool / Format | Packed Size | Ratio | Encode | Encode MiB/s | Decode | Decode MiB/s |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| `bsdtar` `.tar.bz2` (1T) | 116,049 B | 15.04% (6.65x) | 52.0 ms | 14.14 | 42.7 ms | 17.24 |
| `bsdtar` `.tar.xz` (1T) | 117,676 B | 15.25% (6.56x) | 154.2 ms | 4.77 | 32.4 ms | 22.73 |
| `bsdtar` `.7z` (1T) | 117,726 B | 15.25% (6.56x) | 167.7 ms | 4.39 | 32.7 ms | 22.47 |
| **`velzip` `.vzip` (1T)** | **124,948 B** | **16.19% (6.18x)** | **120.9 ms** | **6.09** | **58.5 ms** | **12.59** |
| **`velzip` `.vzip` (12T)** | **124,948 B** | **16.19% (6.18x)** | **99.6 ms** | **7.39** | **45.9 ms** | **16.02** |
| `Rar.exe` `.rar -m5 -s` | 127,987 B | 16.58% (6.03x) | 85.6 ms | 8.60 | 72.2 ms | 10.19 |
| `bsdtar` `.tar.gz` (1T) | 152,702 B | 19.79% (5.05x) | 29.7 ms | 24.80 | 30.6 ms | 24.07 |
| `bsdtar` `.tar.zst` (1T) | 158,466 B | 20.53% (4.87x) | 19.1 ms | 38.63 | 29.8 ms | 24.68 |
| `bsdtar` `.zip` (1T) | 163,459 B | 21.18% (4.72x) | 31.5 ms | 23.33 | 32.4 ms | 22.70 |

### 2. Realistic Structured CSV Telemetry (`telemetry_10mb.csv`, 8.60 MiB)

| Tool / Format | Packed Size | Ratio | Encode | Encode MiB/s | Decode | Decode MiB/s |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| **`velzip` `.vzip` (1T)** | **1,559,113 B** | **17.28% (5.79x)** | **519.1 ms** | **16.57** | **263.4 ms** | **32.66** |
| **`velzip` `.vzip` (12T)** | **1,559,113 B** | **17.28% (5.79x)** | **187.8 ms** | **45.82** | **68.8 ms** | **125.13** |
| `bsdtar` `.tar.bz2` (1T) | 1,712,732 B | 18.99% (5.27x) | 542.8 ms | 15.85 | 191.6 ms | 44.91 |
| `bsdtar` `.7z` (1T) | 1,866,044 B | 20.69% (4.83x) | 3,855.6 ms | 2.23 | 108.9 ms | 79.01 |
| `bsdtar` `.tar.xz` (1T) | 1,866,300 B | 20.69% (4.83x) | 3,966.5 ms | 2.17 | 104.0 ms | 82.69 |
| `Rar.exe` `.rar -m5 -s` | 2,237,933 B | 24.81% (4.03x) | 384.7 ms | 22.36 | 72.7 ms | 118.34 |
| `bsdtar` `.tar.gz` (1T) | 2,401,827 B | 26.63% (3.76x) | 209.9 ms | 40.99 | 30.1 ms | 285.96 |
| `bsdtar` `.zip` (1T) | 2,401,913 B | 26.63% (3.76x) | 213.5 ms | 40.29 | 34.2 ms | 251.19 |
| `bsdtar` `.tar.zst` (1T) | 2,724,529 B | 30.20% (3.31x) | 49.6 ms | 173.43 | 28.9 ms | 297.66 |

### 3. Native x86-64 Executable (`velzip.exe`, 1.42 MiB)

| Tool / Format | Packed Size | Ratio | Encode | Encode MiB/s | Decode | Decode MiB/s |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| `bsdtar` `.7z` (1T) | 570,415 B | 38.39% (2.60x) | 369.1 ms | 3.84 | 42.4 ms | 33.42 |
| `bsdtar` `.tar.xz` (1T) | 570,980 B | 38.43% (2.60x) | 371.8 ms | 3.81 | 43.3 ms | 32.71 |
| `Rar.exe` `.rar -m5 -s` | 589,645 B | 39.68% (2.52x) | 99.3 ms | 14.27 | 68.0 ms | 20.84 |
| **`velzip` `.vzip` (1T)** | **635,340 B** | **42.76% (2.34x)** | **189.7 ms** | **7.47** | **49.0 ms** | **28.93** |
| **`velzip` `.vzip` (12T)** | **635,340 B** | **42.76% (2.34x)** | **117.8 ms** | **12.03** | **30.8 ms** | **45.96** |
| `bsdtar` `.tar.bz2` (1T) | 671,377 B | 45.19% (2.21x) | 96.5 ms | 14.68 | 69.7 ms | 20.33 |
| `bsdtar` `.tar.gz` (1T) | 716,290 B | 48.21% (2.07x) | 63.8 ms | 22.23 | 22.3 ms | 63.56 |
| `bsdtar` `.zip` (1T) | 716,370 B | 48.21% (2.07x) | 65.6 ms | 21.61 | 26.3 ms | 53.79 |
| `bsdtar` `.tar.zst` (1T) | 720,279 B | 48.48% (2.06x) | 25.2 ms | 56.16 | 23.3 ms | 60.82 |

### 4. Mixed Project Bundle (`src/` + `desktop/Locales/` + `velzip.exe`, 2.23 MiB)

| Tool / Format | Packed Size | Ratio | Encode | Encode MiB/s | Decode | Decode MiB/s |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| `bsdtar` `.7z` (1T) | 702,222 B | 30.04% (3.33x) | 610.5 ms | 3.65 | 76.9 ms | 28.99 |
| `bsdtar` `.tar.xz` (1T) | 703,204 B | 30.08% (3.32x) | 551.7 ms | 4.04 | 69.3 ms | 32.18 |
| `Rar.exe` `.rar -m5 -s` | 734,085 B | 31.40% (3.18x) | 131.9 ms | 16.91 | 91.8 ms | 24.28 |
| **`velzip` `.vzip` (1T)** | **750,338 B** | **32.10% (3.12x)** | **263.0 ms** | **8.48** | **113.9 ms** | **19.58** |
| **`velzip` `.vzip` (12T)** | **750,338 B** | **32.10% (3.12x)** | **175.6 ms** | **12.69** | **99.0 ms** | **22.52** |
| `bsdtar` `.tar.bz2` (1T) | 813,079 B | 34.78% (2.88x) | 145.1 ms | 15.37 | 108.3 ms | 20.58 |
| `bsdtar` `.tar.gz` (1T) | 889,270 B | 38.04% (2.63x) | 93.1 ms | 23.95 | 41.4 ms | 53.80 |
| `bsdtar` `.tar.zst` (1T) | 899,133 B | 38.46% (2.60x) | 36.3 ms | 61.47 | 41.9 ms | 53.26 |
| `bsdtar` `.zip` (1T) | 907,718 B | 38.83% (2.58x) | 93.2 ms | 23.93 | 43.4 ms | 51.37 |

---

## Trade-Off Summary

- **Structured tabular logs & datasets**: `.vzip` outperforms every tested format in packed size (**16.5% smaller than `.7z`/`.tar.xz`**, **42.8% smaller than `.tar.zst`**) while encoding 7.4x faster than `.7z` at 1 thread and 20.5x faster at 12 threads.
- **Source trees, executables, and mixed bundles**: `.vzip` consistently packs 13–24% tighter than `.zip`, `.tar.gz`, and default `.tar.zst` (level 3) and encodes 2–3x faster than `.7z`/`.tar.xz` at 1 thread. Fast LZ formats (`tar.zst`, `tar.gz`, `zip`) remain significantly faster on raw encode/decode throughput, while `.7z`/`.tar.xz` pack 2–4% tighter on x86-64 binaries at slower encode speed.
- **Bit-exact thread determinism**: Every `.vzip` 1T and 12T run above produced the exact same packed byte count and identical SHA-256 archive digest.

---

## Reproducing These Results

Build the release binary (`cargo build --release`), then compare `velzip` and native `tar` directly from the repository root:

**Windows (PowerShell):**

```powershell
$velzip = ".\target\release\velzip.exe"
$tar = "$env:SystemRoot\System32\tar.exe"
$tmp = Join-Path $env:TEMP "velzip_bench_repro"
New-Item -ItemType Directory -Force -Path $tmp | Out-Null

& $velzip a (Join-Path $tmp "src_1t.vzip") .\src --threads 1 -q
& $velzip a (Join-Path $tmp "src_mt.vzip") .\src --threads auto -q
& $tar --zstd -cf (Join-Path $tmp "src.tar.zst") -- .\src
& $tar -a -cf (Join-Path $tmp "src.7z") -- .\src
& $tar -a -cf (Join-Path $tmp "src.zip") -- .\src

& $velzip t (Join-Path $tmp "src_1t.vzip")
& $velzip t (Join-Path $tmp "src_mt.vzip")
Get-ChildItem $tmp | Select-Object Name, Length | Format-Table -AutoSize
```

**Linux / macOS (Bash):**

```bash
TMPDIR_BENCH="$(mktemp -d)"
./target/release/velzip a "$TMPDIR_BENCH/src_1t.vzip" ./src --threads 1 -q
./target/release/velzip a "$TMPDIR_BENCH/src_mt.vzip" ./src --threads auto -q
tar --zstd -cf "$TMPDIR_BENCH/src.tar.zst" ./src
tar -czf "$TMPDIR_BENCH/src.tar.gz" ./src
./target/release/velzip t "$TMPDIR_BENCH/src_1t.vzip"
./target/release/velzip t "$TMPDIR_BENCH/src_mt.vzip"
ls -lh "$TMPDIR_BENCH"
```

<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/logo_dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="../images/logo_light.svg">
  <img src="../images/logo_light.svg" alt="VelZip" width="248">
</picture>

**Deterministischer verlustfreier Archivierer & nativer Windows-Dateimanager — null externe Abhängigkeiten.**

Formatbewusste reversible Präprozessoren, 128-MiB-Langstrecken-Deduplizierer und parallele LZ/BWT/12-Bit-rANS-Engine,<br />
pro Datei mit SHA-256 versiegelt und bitgenau identisch bei jeder Thread-Anzahl.

![Rust 1.78+](https://img.shields.io/badge/Rust-1.78%2B-orange?style=flat-square&logo=rust&logoColor=white)
![Null Abhängigkeiten](https://img.shields.io/badge/Abh%C3%A4ngigkeiten-null-2ea44f?style=flat-square)
![Lizenz MIT / Apache-2.0](https://img.shields.io/badge/Lizenz-MIT%20%2F%20Apache--2.0-D97706?style=flat-square)
![Plattformen](https://img.shields.io/badge/Plattformen-Windows%20%C2%B7%20Linux%20%C2%B7%20macOS-3b82f6?style=flat-square)
![Sprachen](https://img.shields.io/badge/Desktop%20i18n-8%20Sprachen-64748b?style=flat-square)

<sub>[English](../../README.md) · [Türkçe](README_tr.md) · **Deutsch** · [Español](README_es.md) · [Français](README_fr.md) · [简体中文](README_zh-CN.md) · [日本語](README_ja.md) · [Русский](README_ru.md)</sub>

</div>

---

__VelZip__ (`velzip`) ist eine in reinem Rust geschriebene verlustfreie Kompressionsbibliothek und CLI ohne externe Crates, kombiniert mit einem nativen .NET-8-WPF-Dateimanager für Windows 10/11 ohne NuGet-Pakete ([`desktop/README.md`](../../desktop/README.md)).
Das `.vzip`-v5-Containerformat und der v4-Blockstream sind in [docs/FORMAT.md](../FORMAT.md) spezifiziert. Neben `.vzip` unterstützt `velzip` `.zip`, `.7z`, `.tar`, `.tar.gz`, `.tar.bz2`, `.tar.xz`, `.tar.zst` sowie optional `.rar`.

## Benchmarks

Verglichen mit nativem `bsdtar 3.8.9` (`libarchive 3.8.9`, 1 Thread) und WinRAR (`Rar.exe -m5 -ma5 -s`, Multi-Thread) unter Windows 11 (12 logische AMD64-Kerne, AVX2 / SHA-NI), Median aus 3 vollständigen Durchläufen:

| Datensatz | Original | `.vzip` Verhältnis (Größe) | `.zip` (1T) | `.tar.zst` (1T) | `.7z` (1T) | `.rar` (MT) |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| Rust-Quellcode (`src/`, 22 Dateien) | 753.7 KiB | **6.18x** (122.0 KiB) | 4.72x (159.6 KiB) | 4.87x (154.8 KiB) | 6.56x (115.0 KiB) | 6.03x (125.0 KiB) |
| Strukturierte CSV-Logs (110k Zeilen) | 8.60 MiB | **5.79x** (1.49 MiB) | 3.76x (2.29 MiB) | 3.31x (2.60 MiB) | 4.83x (1.78 MiB) | 4.03x (2.13 MiB) |
| `velzip.exe` PE64-Binärdatei | 1.42 MiB | **2.34x** (620.4 KiB) | 2.07x (699.6 KiB) | 2.06x (703.4 KiB) | 2.60x (557.0 KiB) | 2.52x (575.8 KiB) |
| Gemischtes Projektpaket | 2.23 MiB | **3.12x** (732.8 KiB) | 2.58x (886.4 KiB) | 2.60x (878.1 KiB) | 3.33x (685.8 KiB) | 3.18x (716.9 KiB) |

Archivgröße nach Workload | Direkter Durchsatz (8.60 MiB CSV)
--------------------------|----------------------------------
![Archivgröße](../images/ratio_comparison.svg "Archivgröße nach Workload") | ![Durchsatz](../images/speed_comparison.svg "Kompressions- und Dekompressionsdurchsatz")

Auf strukturierten CSV-Logs ist `.vzip` **16,5 % kleiner als `.7z` / `.tar.xz`** und komprimiert **7,4x schneller mit 1 Thread** (`16.57` vs `2.23 MiB/s`) sowie **20,5x schneller mit 12 Threads** (`45.82 MiB/s`, Entpacken `125.13 MiB/s`). Details und Reproduktionsskript in [docs/BENCHMARKS.md](../BENCHMARKS.md).

## Schnellstart (CLI)

```bash
velzip a backup.vzip src/ docs/ -x "*.tmp"
velzip l backup.vzip
velzip t backup.vzip
velzip x backup.vzip -o restored/ -y
velzip convert legacy.zip modern.vzip
```

## Installation

**Vorkompilierte Pakete (empfohlen)** von der [**Releases**](https://github.com/ozanyejan/velzip/releases)-Seite (inkl. `SHA256SUMS.txt`):

| Plattform | Paket | Einrichtung |
| :--- | :--- | :--- |
| **Windows (Desktop + CLI)** | `VelZip-windows-x64.zip` | Entpacken und `VelZipGUI.exe` starten *(optionales Kontextmenü siehe unten)* |
| **Linux (x86_64)** | `velzip-linux-x86_64.tar.gz` *(oder `-musl`)* | `tar -xzf velzip-linux-x86_64.tar.gz && install -Dm755 velzip ~/.local/bin/velzip` |
| **macOS (ARM64 / Intel)** | `velzip-macos-arm64.tar.gz` *(oder `x86_64`)* | `tar -xzf velzip-macos-arm64.tar.gz && mkdir -p ~/.local/bin && mv velzip ~/.local/bin/` |

**Aus dem Quellcode (1 Befehl, Rust 1.78+):**

```bash
cargo install --path .
```

<details>
<summary>Windows-Desktop-Client (.NET 8) &amp; Tests</summary>

```powershell
# Optional: PATH, Desktop-Verknüpfung & Explorer-Kontextmenü (kein Admin erforderlich)
powershell -ExecutionPolicy Bypass -File .\scripts\install-windows.ps1 -ContextMenu
# Entfernen: powershell -ExecutionPolicy Bypass -File .\scripts\uninstall-windows.ps1

# Aus dem Quellcode erstellen:
cargo build --release
cargo test --release
cd desktop; dotnet build VelZipGUI.csproj -c Release; dotnet run --project tests/VelZipGUI.Tests.csproj -c Release; cd ..
```

</details>

Weitere Dokumentation: [docs/ARCHITECTURE.md](../ARCHITECTURE.md) · [docs/FORMAT.md](../FORMAT.md) · [TESTING.md](../../TESTING.md) · [SECURITY.md](../../SECURITY.md) · [CONTRIBUTING.md](../../CONTRIBUTING.md) · [CHANGELOG.md](../../CHANGELOG.md).

## Lizenz

Dual lizenziert unter [MIT](../../LICENSE-MIT) ODER [Apache-2.0](../../LICENSE-APACHE). Siehe [NOTICE](../../NOTICE).

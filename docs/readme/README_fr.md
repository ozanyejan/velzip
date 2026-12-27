<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/logo_dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="../images/logo_light.svg">
  <img src="../images/logo_light.svg" alt="VelZip" width="248">
</picture>

**Archiveur déterministe sans perte et gestionnaire de fichiers natif Windows — zéro dépendance externe.**

Préprocesseurs réversibles adaptés aux formats, déduplicateur longue portée de 128 Mio et moteur parallèle LZ/BWT/rANS 12 bits,<br />
scellé par fichier en SHA-256 et identique bit à bit quel que soit le nombre de threads.

![Rust 1.78+](https://img.shields.io/badge/Rust-1.78%2B-orange?style=flat-square&logo=rust&logoColor=white)
![Zéro Dépendance](https://img.shields.io/badge/d%C3%A9pendances-z%C3%A9ro-2ea44f?style=flat-square)
![Licence MIT / Apache-2.0](https://img.shields.io/badge/licence-MIT%20%2F%20Apache--2.0-D97706?style=flat-square)
![Plateformes](https://img.shields.io/badge/plateformes-Windows%20%C2%B7%20Linux%20%C2%B7%20macOS-3b82f6?style=flat-square)
![Langues](https://img.shields.io/badge/i18n%20bureau-8%20langues-64748b?style=flat-square)

<sub>[English](../../README.md) · [Türkçe](README_tr.md) · [Deutsch](README_de.md) · [Español](README_es.md) · **Français** · [简体中文](README_zh-CN.md) · [日本語](README_ja.md) · [Русский](README_ru.md)</sub>

</div>

---

__VelZip__ (`velzip`) est une bibliothèque et un outil en ligne de commande de compression sans perte en Rust pur sans aucune dépendance externe, accompagné d'un gestionnaire de fichiers natif .NET 8 WPF pour Windows 10/11 sans package NuGet ([`desktop/README.md`](../../desktop/README.md)).
Le format binaire `.vzip` v5 et le flux déterministe v4 sont décrits dans [docs/FORMAT.md](../FORMAT.md). En plus de `.vzip`, il prend en charge `.zip`, `.7z`, `.tar`, `.tar.gz`, `.tar.bz2`, `.tar.xz`, `.tar.zst` et `.rar` en option.

## Performances

Comparé directement à `bsdtar 3.8.9` (`libarchive 3.8.9`, 1 thread) et WinRAR (`Rar.exe -m5 -ma5 -s`, multithread) sous Windows 11 (CPU AMD64 12 threads, AVX2 / SHA-NI), médiane de 3 exécutions complètes :

| Jeu de données | Original | `.vzip` Ratio (Taille) | `.zip` (1T) | `.tar.zst` (1T) | `.7z` (1T) | `.rar` (MT) |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| Code source Rust (`src/`, 22 fichiers) | 753.7 KiB | **6.18x** (122.0 KiB) | 4.72x (159.6 KiB) | 4.87x (154.8 KiB) | 6.56x (115.0 KiB) | 6.03x (125.0 KiB) |
| Journaux CSV structurés (110k lignes) | 8.60 MiB | **5.79x** (1.49 MiB) | 3.76x (2.29 MiB) | 3.31x (2.60 MiB) | 4.83x (1.78 MiB) | 4.03x (2.13 MiB) |
| Binaire PE64 `velzip.exe` | 1.42 MiB | **2.34x** (620.4 KiB) | 2.07x (699.6 KiB) | 2.06x (703.4 KiB) | 2.60x (557.0 KiB) | 2.52x (575.8 KiB) |
| Bundle de projet mixte | 2.23 MiB | **3.12x** (732.8 KiB) | 2.58x (886.4 KiB) | 2.60x (878.1 KiB) | 3.33x (685.8 KiB) | 3.18x (716.9 KiB) |

Taille compressée par charge | Débit natif direct (8.60 MiB CSV)
-----------------------------|----------------------------------
![Rapport de taille](../images/ratio_comparison.svg "Taille compressée par charge") | ![Débit](../images/speed_comparison.svg "Débit d'encodage et de décodage")

Sur les journaux CSV structurés, `.vzip` produit des archives **16,5 % plus petites que `.7z` / `.tar.xz`** tout en encodant **7,4x plus vite sur 1 thread** (`16.57` contre `2.23 MiB/s`) et **20,5x plus vite sur 12 threads** (`45.82 MiB/s`, décodage `125.13 MiB/s`). Détails et script de reproduction dans [docs/BENCHMARKS.md](../BENCHMARKS.md).

## Utilisation rapide (CLI)

```bash
velzip a sauvegarde.vzip src/ docs/ -x "*.tmp"
velzip l sauvegarde.vzip
velzip t sauvegarde.vzip
velzip x sauvegarde.vzip -o restaure/ -y
velzip convert ancien.zip moderne.vzip
```

## Installation

**Binaires précompilés (recommandé)** depuis [**Releases**](https://github.com/ozanyejan/velzip/releases) (avec `SHA256SUMS.txt`) :

| Plateforme | Archive | Mise en place |
| :--- | :--- | :--- |
| **Windows (Bureau + CLI)** | `VelZip-windows-x64.zip` | Extraire et lancer `VelZipGUI.exe` *(menu contextuel optionnel ci-dessous)* |
| **Linux (x86_64)** | `velzip-linux-x86_64.tar.gz` *(ou `-musl`)* | `tar -xzf velzip-linux-x86_64.tar.gz && install -Dm755 velzip ~/.local/bin/velzip` |
| **macOS (ARM64 / Intel)** | `velzip-macos-arm64.tar.gz` *(ou `x86_64`)* | `tar -xzf velzip-macos-arm64.tar.gz && mkdir -p ~/.local/bin && mv velzip ~/.local/bin/` |

**Depuis les sources (1 commande, Rust 1.78+) :**

```bash
cargo install --path .
```

<details>
<summary>Client de bureau Windows (.NET 8) et tests</summary>

```powershell
# Optionnel : PATH, raccourci bureau et menu contextuel Explorer (sans droits admin)
powershell -ExecutionPolicy Bypass -File .\scripts\install-windows.ps1 -ContextMenu
# Désinstaller : powershell -ExecutionPolicy Bypass -File .\scripts\uninstall-windows.ps1

# Compiler depuis les sources :
cargo build --release
cargo test --release
cd desktop; dotnet build VelZipGUI.csproj -c Release; dotnet run --project tests/VelZipGUI.Tests.csproj -c Release; cd ..
```

</details>

Documentation : [docs/ARCHITECTURE.md](../ARCHITECTURE.md) · [docs/FORMAT.md](../FORMAT.md) · [TESTING.md](../../TESTING.md) · [SECURITY.md](../../SECURITY.md) · [CONTRIBUTING.md](../../CONTRIBUTING.md) · [CHANGELOG.md](../../CHANGELOG.md).

## Licence

Double licence [MIT](../../LICENSE-MIT) OU [Apache-2.0](../../LICENSE-APACHE). Voir [NOTICE](../../NOTICE).

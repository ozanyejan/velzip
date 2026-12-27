<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/logo_dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="../images/logo_light.svg">
  <img src="../images/logo_light.svg" alt="VelZip" width="248">
</picture>

**Archivador determinista sin pérdida y gestor de archivos nativo para Windows — cero dependencias externas.**

Preprocesadores reversibles conscientes del formato, deduplicador de largo alcance de 128 MiB y motor paralelo LZ/BWT/rANS de 12 bits,<br />
sellado por archivo con SHA-256 y bit a bit idéntico con cualquier número de hilos.

![Rust 1.78+](https://img.shields.io/badge/Rust-1.78%2B-orange?style=flat-square&logo=rust&logoColor=white)
![Cero Dependencias](https://img.shields.io/badge/dependencias-cero-2ea44f?style=flat-square)
![Licencia MIT / Apache-2.0](https://img.shields.io/badge/licencia-MIT%20%2F%20Apache--2.0-D97706?style=flat-square)
![Plataformas](https://img.shields.io/badge/plataformas-Windows%20%C2%B7%20Linux%20%C2%B7%20macOS-3b82f6?style=flat-square)
![Idiomas](https://img.shields.io/badge/i18n%20escritorio-8%20idiomas-64748b?style=flat-square)

<sub>[English](../../README.md) · [Türkçe](README_tr.md) · [Deutsch](README_de.md) · **Español** · [Français](README_fr.md) · [简体中文](README_zh-CN.md) · [日本語](README_ja.md) · [Русский](README_ru.md)</sub>

</div>

---

__VelZip__ (`velzip`) es una biblioteca y herramienta CLI de compresión sin pérdida escrita en Rust puro sin dependencias externas, acompañada de un gestor de archivos nativo .NET 8 WPF para Windows 10/11 sin paquetes NuGet ([`desktop/README.md`](../../desktop/README.md)).
El formato binario `.vzip` v5 y el flujo determinista v4 están documentados en [docs/FORMAT.md](../FORMAT.md). Además de `.vzip`, soporta `.zip`, `.7z`, `.tar`, `.tar.gz`, `.tar.bz2`, `.tar.xz`, `.tar.zst` y opcionalmente `.rar`.

## Benchmarks

Probado frente a `bsdtar 3.8.9` (`libarchive 3.8.9`, 1 hilo) y WinRAR (`Rar.exe -m5 -ma5 -s`, multihilo) en Windows 11 (CPU AMD64 de 12 hilos, AVX2 / SHA-NI), mediana de 3 ejecuciones completas:

| Carga de trabajo | Original | `.vzip` Ratio (Tamaño) | `.zip` (1T) | `.tar.zst` (1T) | `.7z` (1T) | `.rar` (MT) |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| Código Rust (`src/`, 22 archivos) | 753.7 KiB | **6.18x** (122.0 KiB) | 4.72x (159.6 KiB) | 4.87x (154.8 KiB) | 6.56x (115.0 KiB) | 6.03x (125.0 KiB) |
| Registros CSV (110k filas) | 8.60 MiB | **5.79x** (1.49 MiB) | 3.76x (2.29 MiB) | 3.31x (2.60 MiB) | 4.83x (1.78 MiB) | 4.03x (2.13 MiB) |
| Binario PE64 `velzip.exe` | 1.42 MiB | **2.34x** (620.4 KiB) | 2.07x (699.6 KiB) | 2.06x (703.4 KiB) | 2.60x (557.0 KiB) | 2.52x (575.8 KiB) |
| Paquete mixto de proyecto | 2.23 MiB | **3.12x** (732.8 KiB) | 2.58x (886.4 KiB) | 2.60x (878.1 KiB) | 3.33x (685.8 KiB) | 3.18x (716.9 KiB) |

Tamaño comprimido por carga | Rendimiento nativo directo (8.60 MiB CSV)
----------------------------|------------------------------------------
![Relación de tamaño](../images/ratio_comparison.svg "Tamaño comprimido por carga") | ![Velocidad](../images/speed_comparison.svg "Velocidad de compresión y extracción")

En registros CSV estructurados, `.vzip` produce archivos **16.5% más pequeños que `.7z` / `.tar.xz`** comprimiendo **7.4x más rápido en 1 hilo** (`16.57` vs `2.23 MiB/s`) y **20.5x más rápido en 12 hilos** (`45.82 MiB/s`, descompresión `125.13 MiB/s`). Metodología y script reproducible en [docs/BENCHMARKS.md](../BENCHMARKS.md).

## Uso rápido (CLI)

```bash
velzip a respaldo.vzip src/ docs/ -x "*.tmp"
velzip l respaldo.vzip
velzip t respaldo.vzip
velzip x respaldo.vzip -o restaurado/ -y
velzip convert antiguo.zip moderno.vzip
```

## Instalación

**Binarios precompilados (recomendado)** desde [**Releases**](https://github.com/ozanyejan/velzip/releases) (con `SHA256SUMS.txt`):

| Plataforma | Paquete | Uso |
| :--- | :--- | :--- |
| **Windows (Escritorio + CLI)** | `VelZip-windows-x64.zip` | Descomprimir y abrir `VelZipGUI.exe` *(menú contextual opcional abajo)* |
| **Linux (x86_64)** | `velzip-linux-x86_64.tar.gz` *(o `-musl`)* | `tar -xzf velzip-linux-x86_64.tar.gz && install -Dm755 velzip ~/.local/bin/velzip` |
| **macOS (ARM64 / Intel)** | `velzip-macos-arm64.tar.gz` *(o `x86_64`)* | `tar -xzf velzip-macos-arm64.tar.gz && mkdir -p ~/.local/bin && mv velzip ~/.local/bin/` |

**Desde código fuente (1 comando, Rust 1.78+):**

```bash
cargo install --path .
```

<details>
<summary>Cliente de escritorio Windows (.NET 8) y pruebas</summary>

```powershell
# Opcional: PATH, acceso directo y menú contextual de Explorer (sin administrador)
powershell -ExecutionPolicy Bypass -File .\scripts\install-windows.ps1 -ContextMenu
# Desinstalar: powershell -ExecutionPolicy Bypass -File .\scripts\uninstall-windows.ps1

# Compilar desde el código fuente:
cargo build --release
cargo test --release
cd desktop; dotnet build VelZipGUI.csproj -c Release; dotnet run --project tests/VelZipGUI.Tests.csproj -c Release; cd ..
```

</details>

Documentación técnica: [docs/ARCHITECTURE.md](../ARCHITECTURE.md) · [docs/FORMAT.md](../FORMAT.md) · [TESTING.md](../../TESTING.md) · [SECURITY.md](../../SECURITY.md) · [CONTRIBUTING.md](../../CONTRIBUTING.md) · [CHANGELOG.md](../../CHANGELOG.md).

## Licencia

Doble licencia [MIT](../../LICENSE-MIT) O [Apache-2.0](../../LICENSE-APACHE). Ver [NOTICE](../../NOTICE).

<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/logo_dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="../images/logo_light.svg">
  <img src="../images/logo_light.svg" alt="VelZip" width="248">
</picture>

**Детерминированный архиватор без потерь и нативный файловый менеджер Windows — ноль внешних зависимостей.**

Обратимые препроцессоры с учётом формата, дедупликатор с окном 128 МиБ и параллельный движок LZ/BWT/12-bit rANS,<br />
проверка SHA-256 для каждого файла и побитовая идентичность при любом числе потоков.

![Rust 1.78+](https://img.shields.io/badge/Rust-1.78%2B-orange?style=flat-square&logo=rust&logoColor=white)
![Ноль зависимостей](https://img.shields.io/badge/%D0%B7%D0%B0%D0%B2%D0%B8%D1%81%D0%B8%D0%BC%D0%BE%D1%81%D1%82%D0%B8-%D0%BD%D0%BE%D0%BB%D1%8C-2ea44f?style=flat-square)
![Лицензия MIT / Apache-2.0](https://img.shields.io/badge/%D0%BB%D0%B8%D1%86%D0%B5%D0%BD%D0%B7%D0%B8%D1%8F-MIT%20%2F%20Apache--2.0-D97706?style=flat-square)
![Платформы](https://img.shields.io/badge/%D0%BF%D0%BB%D0%B0%D1%82%D1%84%D0%BE%D1%80%D0%BC%D1%8B-Windows%20%C2%B7%20Linux%20%C2%B7%20macOS-3b82f6?style=flat-square)
![Языки](https://img.shields.io/badge/%D0%BB%D0%BE%D0%BA%D0%B0%D0%BB%D0%B8%D0%B7%D0%B0%D1%86%D0%B8%D1%8F-8%20%D1%8F%D0%B7%D1%8B%D0%BA%D0%BE%D0%B2-64748b?style=flat-square)

<sub>[English](../../README.md) · [Türkçe](README_tr.md) · [Deutsch](README_de.md) · [Español](README_es.md) · [Français](README_fr.md) · [简体中文](README_zh-CN.md) · [日本語](README_ja.md) · **Русский**</sub>

</div>

---

__VelZip__ (`velzip`) — библиотека и консольный архиватор без потерь на чистом Rust без внешних зависимостей, дополненный нативным файловым менеджером Windows 10/11 на .NET 8 WPF без NuGet-пакетов ([`desktop/README.md`](../../desktop/README.md)).
Спецификация контейнера `.vzip` v5 и детерминированного блочного потока v4 приведена в [docs/FORMAT.md](../FORMAT.md). Помимо `.vzip`, поддерживаются `.zip`, `.7z`, `.tar`, `.tar.gz`, `.tar.bz2`, `.tar.xz`, `.tar.zst` и опционально `.rar`.

## Тесты производительности

Сравнение с системным `bsdtar 3.8.9` (`libarchive 3.8.9`, 1 поток) и WinRAR (`Rar.exe -m5 -ma5 -s`, многопоточный) на Windows 11 (12 логических ядер AMD64, AVX2 / SHA-NI), медиана 3 полных запусков:

| Набор данных | Исходный | `.vzip` Коэфф. (Размер) | `.zip` (1T) | `.tar.zst` (1T) | `.7z` (1T) | `.rar` (MT) |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| Исходный код Rust (`src/`, 22 файла) | 753.7 KiB | **6.18x** (122.0 KiB) | 4.72x (159.6 KiB) | 4.87x (154.8 KiB) | 6.56x (115.0 KiB) | 6.03x (125.0 KiB) |
| Структурированные CSV-логи (110 тыс.) | 8.60 MiB | **5.79x** (1.49 MiB) | 3.76x (2.29 MiB) | 3.31x (2.60 MiB) | 4.83x (1.78 MiB) | 4.03x (2.13 MiB) |
| Бинарный файл PE64 `velzip.exe` | 1.42 MiB | **2.34x** (620.4 KiB) | 2.07x (699.6 KiB) | 2.06x (703.4 KiB) | 2.60x (557.0 KiB) | 2.52x (575.8 KiB) |
| Смешанный проект | 2.23 MiB | **3.12x** (732.8 KiB) | 2.58x (886.4 KiB) | 2.60x (878.1 KiB) | 3.33x (685.8 KiB) | 3.18x (716.9 KiB) |

Размер архива по нагрузке | Прямая пропускная способность (8.60 MiB CSV)
---------------------------|---------------------------------------------
![Отношение размера](../images/ratio_comparison.svg "Размер архива по нагрузке") | ![Скорость](../images/speed_comparison.svg "Скорость сжатия и распаковки")

На структурированных CSV-логах `.vzip` даёт результат **на 16.5% меньше, чем `.7z` / `.tar.xz`**, при скорости сжатия в **7.4 раза выше в 1 поток** (`16.57` против `2.23 MiB/s`) и в **20.5 раза выше на 12 потоках** (`45.82 MiB/s`, распаковка `125.13 MiB/s`). Подробности и скрипт воспроизведения в [docs/BENCHMARKS.md](../BENCHMARKS.md).

## Быстрый старт (CLI)

```bash
velzip a backup.vzip src/ docs/ -x "*.tmp"
velzip l backup.vzip
velzip t backup.vzip
velzip x backup.vzip -o restored/ -y
velzip convert legacy.zip modern.vzip
```

## Установка

**Готовые сборки (рекомендуется)** со страницы [**Releases**](https://github.com/ozanyejan/velzip/releases) (с `SHA256SUMS.txt`):

| Платформа | Архив | Запуск |
| :--- | :--- | :--- |
| **Windows (GUI + CLI)** | `VelZip-windows-x64.zip` | Распакуйте и запустите `VelZipGUI.exe` *(контекстное меню ниже)* |
| **Linux (x86_64)** | `velzip-linux-x86_64.tar.gz` *(или `-musl`)* | `tar -xzf velzip-linux-x86_64.tar.gz && install -Dm755 velzip ~/.local/bin/velzip` |
| **macOS (ARM64 / Intel)** | `velzip-macos-arm64.tar.gz` *(или `x86_64`)* | `tar -xzf velzip-macos-arm64.tar.gz && mkdir -p ~/.local/bin && mv velzip ~/.local/bin/` |

**Установка из исходников одной командой (Rust 1.78+):**

```bash
cargo install --path .
```

<details>
<summary>Сборка настольного клиента Windows (.NET 8) и тесты</summary>

```powershell
# Опционально: PATH, ярлык и контекстное меню Проводника (без прав администратора)
powershell -ExecutionPolicy Bypass -File .\scripts\install-windows.ps1 -ContextMenu
# Удаление: powershell -ExecutionPolicy Bypass -File .\scripts\uninstall-windows.ps1

# Сборка из исходников:
cargo build --release
cargo test --release
cd desktop; dotnet build VelZipGUI.csproj -c Release; dotnet run --project tests/VelZipGUI.Tests.csproj -c Release; cd ..
```

</details>

Документация: [docs/ARCHITECTURE.md](../ARCHITECTURE.md) · [docs/FORMAT.md](../FORMAT.md) · [TESTING.md](../../TESTING.md) · [SECURITY.md](../../SECURITY.md) · [CONTRIBUTING.md](../../CONTRIBUTING.md) · [CHANGELOG.md](../../CHANGELOG.md).

## Лицензия

Двойная лицензия [MIT](../../LICENSE-MIT) ИЛИ [Apache-2.0](../../LICENSE-APACHE). См. [NOTICE](../../NOTICE).

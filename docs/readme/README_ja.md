<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/logo_dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="../images/logo_light.svg">
  <img src="../images/logo_light.svg" alt="VelZip" width="248">
</picture>

**決定論的ロスレスアーカイバ & ネイティブ Windows ファイルマネージャ — 外部依存ゼロ。**

フォーマット対応可逆プリプロセッサ、128 MiB 長距離重複排除、並列 LZ/BWT/12-bit rANS エンジンを搭載し、<br />
ファイル単位の SHA-256 検証とスレッド数に依存しないビット完全一致を保証します。

![Rust 1.78+](https://img.shields.io/badge/Rust-1.78%2B-orange?style=flat-square&logo=rust&logoColor=white)
![依存ゼロ](https://img.shields.io/badge/%E4%BE%9D%E5%AD%98-%E3%82%BC%E3%83%AD-2ea44f?style=flat-square)
![ライセンス MIT / Apache-2.0](https://img.shields.io/badge/%E3%83%A9%E3%82%A4%E3%82%BB%E3%83%B3%E3%82%B9-MIT%20%2F%20Apache--2.0-D97706?style=flat-square)
![プラットフォーム](https://img.shields.io/badge/OS-Windows%20%C2%B7%20Linux%20%C2%B7%20macOS-3b82f6?style=flat-square)
![多言語](https://img.shields.io/badge/%E3%83%87%E3%82%B9%E3%82%AF%E3%83%88%E3%83%83%E3%83%97-8%E8%A8%80%E8%AA%9E-64748b?style=flat-square)

<sub>[English](../../README.md) · [Türkçe](README_tr.md) · [Deutsch](README_de.md) · [Español](README_es.md) · [Français](README_fr.md) · [简体中文](README_zh-CN.md) · **日本語** · [Русский](README_ru.md)</sub>

</div>

---

__VelZip__ (`velzip`) は外部クレート依存ゼロの純粋 Rust 製ロスレス圧縮ライブラリ・CLI と、NuGet パッケージ依存ゼロのネイティブ Windows 10/11 WPF ファイルマネージャ（[`desktop/README.md`](../../desktop/README.md)）で構成されています。
`.vzip` v5 コンテナおよび v4 決定論的ブロックストリーム仕様は [docs/FORMAT.md](../FORMAT.md) を参照してください。`.vzip` に加え `.zip`、`.7z`、`.tar`、`.tar.gz`、`.tar.bz2`、`.tar.xz`、`.tar.zst`、および任意の `.rar` に対応します。

## ベンチマーク

Windows 11（12 論理コア AMD64、AVX2 / SHA-NI）上で `bsdtar 3.8.9`（`libarchive 3.8.9`、1 スレッド）および WinRAR（`Rar.exe -m5 -ma5 -s`、マルチスレッド）と直接比較（3 回の中央値）：

| ワークロード | 元サイズ | `.vzip` 圧縮比 (サイズ) | `.zip` (1T) | `.tar.zst` (1T) | `.7z` (1T) | `.rar` (MT) |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| Rust ソース (`src/`, 22 ファイル) | 753.7 KiB | **6.18x** (122.0 KiB) | 4.72x (159.6 KiB) | 4.87x (154.8 KiB) | 6.56x (115.0 KiB) | 6.03x (125.0 KiB) |
| 構造化 CSV ログ (11万行) | 8.60 MiB | **5.79x** (1.49 MiB) | 3.76x (2.29 MiB) | 3.31x (2.60 MiB) | 4.83x (1.78 MiB) | 4.03x (2.13 MiB) |
| `velzip.exe` PE64 バイナリ | 1.42 MiB | **2.34x** (620.4 KiB) | 2.07x (699.6 KiB) | 2.06x (703.4 KiB) | 2.60x (557.0 KiB) | 2.52x (575.8 KiB) |
| 混合プロジェクトバンドル | 2.23 MiB | **3.12x** (732.8 KiB) | 2.58x (886.4 KiB) | 2.60x (878.1 KiB) | 3.33x (685.8 KiB) | 3.18x (716.9 KiB) |

ワークロード別圧縮サイズ | 直接ネイティブスループット (8.60 MiB CSV)
------------------------|------------------------------------------
![圧縮サイズ比](../images/ratio_comparison.svg "ワークロード別圧縮サイズ") | ![スループット](../images/speed_comparison.svg "エンコード・デコード速度")

構造化 CSV ログでは `.vzip` が `.7z` / `.tar.xz` より **16.5% 小さく**、1 スレッドで **7.4 倍高速**（`16.57` vs `2.23 MiB/s`）、12 スレッドで **20.5 倍高速**（`45.82 MiB/s`、展開 `125.13 MiB/s`）です。詳細と再現スクリプトは [docs/BENCHMARKS.md](../BENCHMARKS.md) にあります。

## クイック CLI 使用例

```bash
velzip a backup.vzip src/ docs/ -x "*.tmp"
velzip l backup.vzip
velzip t backup.vzip
velzip x backup.vzip -o restored/ -y
velzip convert legacy.zip modern.vzip
```

## インストール

**ビルド済みパッケージ（推奨）** — [**Releases**](https://github.com/ozanyejan/velzip/releases) ページからダウンロード（`SHA256SUMS.txt` 同梱）：

| プラットフォーム | パッケージ | セットアップ |
| :--- | :--- | :--- |
| **Windows（デスクトップ + CLI）** | `VelZip-windows-x64.zip` | 展開して `VelZipGUI.exe` を起動 *（任意の右クリックメニュー登録は下記）* |
| **Linux (x86_64)** | `velzip-linux-x86_64.tar.gz` *（または `-musl`）* | `tar -xzf velzip-linux-x86_64.tar.gz && install -Dm755 velzip ~/.local/bin/velzip` |
| **macOS (ARM64 / Intel)** | `velzip-macos-arm64.tar.gz` *（または `x86_64`）* | `tar -xzf velzip-macos-arm64.tar.gz && mkdir -p ~/.local/bin && mv velzip ~/.local/bin/` |

**ソースからワンコマンド導入（Rust 1.78+）：**

```bash
cargo install --path .
```

<details>
<summary>Windows デスクトップクライアント (.NET 8) ビルドとテスト</summary>

```powershell
# 任意: ユーザー PATH・デスクトップショートカット・右クリックメニュー登録（管理者権限不要）
powershell -ExecutionPolicy Bypass -File .\scripts\install-windows.ps1 -ContextMenu
# 解除: powershell -ExecutionPolicy Bypass -File .\scripts\uninstall-windows.ps1

# ソースからビルド:
cargo build --release
cargo test --release
cd desktop; dotnet build VelZipGUI.csproj -c Release; dotnet run --project tests/VelZipGUI.Tests.csproj -c Release; cd ..
```

</details>

関連ドキュメント: [docs/ARCHITECTURE.md](../ARCHITECTURE.md) · [docs/FORMAT.md](../FORMAT.md) · [TESTING.md](../../TESTING.md) · [SECURITY.md](../../SECURITY.md) · [CONTRIBUTING.md](../../CONTRIBUTING.md) · [CHANGELOG.md](../../CHANGELOG.md)。

## ライセンス

[MIT](../../LICENSE-MIT) または [Apache-2.0](../../LICENSE-APACHE) のデュアルライセンスで提供されます。詳細は [NOTICE](../../NOTICE) をご覧ください。

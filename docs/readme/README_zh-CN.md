<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/logo_dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="../images/logo_light.svg">
  <img src="../images/logo_light.svg" alt="VelZip" width="248">
</picture>

**确定性无损压缩归档工具与原生 Windows 文件管理器 — 零外部依赖。**

结合格式感知可逆预处理器、128 MiB 长距离去重引擎与并行 LZ/BWT/12-bit rANS 压缩核心，<br />
按文件进行 SHA-256 校验，在任意线程数下保证逐比特完全一致。

![Rust 1.78+](https://img.shields.io/badge/Rust-1.78%2B-orange?style=flat-square&logo=rust&logoColor=white)
![零依赖](https://img.shields.io/badge/%E4%BE%9D%E8%B5%96-%E9%9B%B6-2ea44f?style=flat-square)
![许可 MIT / Apache-2.0](https://img.shields.io/badge/%E8%AE%B8%E5%8F%AF-MIT%20%2F%20Apache--2.0-D97706?style=flat-square)
![平台](https://img.shields.io/badge/%E5%B9%B3%E5%8F%B0-Windows%20%C2%B7%20Linux%20%C2%B7%20macOS-3b82f6?style=flat-square)
![语言](https://img.shields.io/badge/%E6%A1%8C%E9%9D%A2%E7%AB%AF-8%20%E7%A7%8D%E8%AF%AD%E8%A8%80-64748b?style=flat-square)

<sub>[English](../../README.md) · [Türkçe](README_tr.md) · [Deutsch](README_de.md) · [Español](README_es.md) · [Français](README_fr.md) · **简体中文** · [日本語](README_ja.md) · [Русский](README_ru.md)</sub>

</div>

---

__VelZip__ (`velzip`) 是一款零外部 crate 依赖的纯 Rust 无损压缩库与命令行工具，并附带零 NuGet 依赖的原生 Windows 10/11 WPF 文件管理器与归档浏览器（[`desktop/README.md`](../../desktop/README.md)）。
`.vzip` v5 容器与 v4 确定性分块流规范详见 [docs/FORMAT.md](../FORMAT.md)。除 `.vzip` 外，还统一支持 `.zip`、`.7z`、`.tar`、`.tar.gz`、`.tar.bz2`、`.tar.xz`、`.tar.zst` 以及可选 `.rar`。

## 基准测试

在 Windows 11（12 逻辑核心 AMD64，支持 AVX2 / SHA-NI）上与原生 `bsdtar 3.8.9`（`libarchive 3.8.9`，单线程）及 WinRAR（`Rar.exe -m5 -ma5 -s`，多线程）直接对比，取 3 次完整压缩与解压中位数：

| 测试数据集 | 原始大小 | `.vzip` 压缩比（大小） | `.zip` (1T) | `.tar.zst` (1T) | `.7z` (1T) | `.rar` (MT) |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| Rust 源码 (`src/`，22 个文件) | 753.7 KiB | **6.18x** (122.0 KiB) | 4.72x (159.6 KiB) | 4.87x (154.8 KiB) | 6.56x (115.0 KiB) | 6.03x (125.0 KiB) |
| 结构化 CSV 日志 (11 万行) | 8.60 MiB | **5.79x** (1.49 MiB) | 3.76x (2.29 MiB) | 3.31x (2.60 MiB) | 4.83x (1.78 MiB) | 4.03x (2.13 MiB) |
| `velzip.exe` PE64 可执行文件 | 1.42 MiB | **2.34x** (620.4 KiB) | 2.07x (699.6 KiB) | 2.06x (703.4 KiB) | 2.60x (557.0 KiB) | 2.52x (575.8 KiB) |
| 混合项目包 | 2.23 MiB | **3.12x** (732.8 KiB) | 2.58x (886.4 KiB) | 2.60x (878.1 KiB) | 3.33x (685.8 KiB) | 3.18x (716.9 KiB) |

按负载压缩后体积 | 原生直接吞吐量 (8.60 MiB CSV)
----------------|------------------------------
![体积对比](../images/ratio_comparison.svg "按负载压缩后体积") | ![吞吐对比](../images/speed_comparison.svg "编码与解码速度")

在结构化 CSV 日志上，`.vzip` 体积比 `.7z` / `.tar.xz` **小 16.5%**，单线程编码快 **7.4 倍**（`16.57` vs `2.23 MiB/s`），12 线程编码快 **20.5 倍**（`45.82 MiB/s`，解码 `125.13 MiB/s`）。完整数据与复现脚本见 [docs/BENCHMARKS.md](../BENCHMARKS.md)。

## 快速命令示例

```bash
velzip a backup.vzip src/ docs/ -x "*.tmp"
velzip l backup.vzip
velzip t backup.vzip
velzip x backup.vzip -o restored/ -y
velzip convert legacy.zip modern.vzip
```

## 安装

**预编译包（推荐）** — 从 [**Releases**](https://github.com/ozanyejan/velzip/releases) 页面下载（附 `SHA256SUMS.txt` 校验文件）：

| 平台 | 发布包 | 使用方式 |
| :--- | :--- | :--- |
| **Windows（桌面端 + CLI）** | `VelZip-windows-x64.zip` | 解压后直接运行 `VelZipGUI.exe` *（可选右键菜单见下方）* |
| **Linux (x86_64)** | `velzip-linux-x86_64.tar.gz` *（或 `-musl`）* | `tar -xzf velzip-linux-x86_64.tar.gz && install -Dm755 velzip ~/.local/bin/velzip` |
| **macOS (ARM64 / Intel)** | `velzip-macos-arm64.tar.gz` *（或 `x86_64`）* | `tar -xzf velzip-macos-arm64.tar.gz && mkdir -p ~/.local/bin && mv velzip ~/.local/bin/` |

**源码一键安装（Rust 1.78+）：**

```bash
cargo install --path .
```

<details>
<summary>构建 Windows 桌面客户端 (.NET 8) 与测试</summary>

```powershell
# 可选：添加到用户 PATH、创建桌面快捷方式与资源管理器右键菜单（无需管理员权限）
powershell -ExecutionPolicy Bypass -File .\scripts\install-windows.ps1 -ContextMenu
# 卸载: powershell -ExecutionPolicy Bypass -File .\scripts\uninstall-windows.ps1

# 从源码构建：
cargo build --release
cargo test --release
cd desktop; dotnet build VelZipGUI.csproj -c Release; dotnet run --project tests/VelZipGUI.Tests.csproj -c Release; cd ..
```

</details>

更多文档：[docs/ARCHITECTURE.md](../ARCHITECTURE.md) · [docs/FORMAT.md](../FORMAT.md) · [TESTING.md](../../TESTING.md) · [SECURITY.md](../../SECURITY.md) · [CONTRIBUTING.md](../../CONTRIBUTING.md) · [CHANGELOG.md](../../CHANGELOG.md)。

## 许可证

采用 [MIT](../../LICENSE-MIT) 或 [Apache-2.0](../../LICENSE-APACHE) 双重许可。第三方声明详见 [NOTICE](../../NOTICE)。

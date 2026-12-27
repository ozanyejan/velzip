<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/logo_dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="../images/logo_light.svg">
  <img src="../images/logo_light.svg" alt="VelZip" width="248">
</picture>

**Deterministik kayıpsız arşivleyici ve yerel Windows dosya yöneticisi — sıfır harici bağımlılık.**

Format farkındalıklı geri döndürülebilir ön işlemciler, 128 MiB uzun menzilli tekilleştirici ve paralel LZ/BWT/12-bit rANS motoru;<br />
her dosya SHA-256 ile mühürlenir ve tüm çekirdek sayılarında bit-birebir aynı çıktıyı üretir.

![Rust 1.78+](https://img.shields.io/badge/Rust-1.78%2B-orange?style=flat-square&logo=rust&logoColor=white)
![Sıfır Bağımlılık](https://img.shields.io/badge/ba%C4%9F%C4%B1ml%C4%B1l%C4%B1k-s%C4%B1f%C4%B1r-2ea44f?style=flat-square)
![Lisans MIT / Apache-2.0](https://img.shields.io/badge/lisans-MIT%20%2F%20Apache--2.0-D97706?style=flat-square)
![Platformlar](https://img.shields.io/badge/platformlar-Windows%20%C2%B7%20Linux%20%C2%B7%20macOS-3b82f6?style=flat-square)
![Diller](https://img.shields.io/badge/masa%C3%BCst%C3%BC%20dil-8%20dil-64748b?style=flat-square)

<sub>[English](../../README.md) · **Türkçe** · [Deutsch](README_de.md) · [Español](README_es.md) · [Français](README_fr.md) · [简体中文](README_zh-CN.md) · [日本語](README_ja.md) · [Русский](README_ru.md)</sub>

</div>

---

__VelZip__ (`velzip`), sıfır harici bağımlılığa sahip saf Rust kayıpsız sıkıştırma kütüphanesi ve komut satırı aracıdır; Windows 10/11 için yine sıfır NuGet bağımlılıklı yerel bir WPF dosya yöneticisi ve arşiv gezgini ile birlikte gelir ([`desktop/README.md`](../../desktop/README.md)).
`.vzip` v5 kap ve v4 deterministik blok akış biçimi [docs/FORMAT.md](../FORMAT.md) belgesinde ayrıntılı olarak tanımlanmıştır.
`.vzip` yanında `.zip`, `.7z`, `.tar`, `.tar.gz`, `.tar.bz2`, `.tar.xz`, `.tar.zst` ve isteğe bağlı `.rar` biçimleri için birleşik oluşturma, listeleme, doğrulama, çıkarma ve dönüştürme desteği sunar.

## Kıyaslama Sonuçları

`velzip 1.0.0` (`--threads 1` ve `--threads auto`), Windows 11 (`NT 10.0.26300`) ve 12 mantıksal çekirdekli AMD64 (AVX2 / SHA-NI) üzerinde yerel `bsdtar 3.8.9` (`libarchive 3.8.9`, `libzstd 1.5.7`, `liblzma 5.8.3`, `zlib 1.2.13.1`, `bz2lib 1.0.8`, tek iş parçacığı) ve WinRAR (`Rar.exe -m5 -ma5 -s`, çok çekirdekli) ile doğrudan disk dosyaları üzerinde karşılaştırıldı (3 tam sıkıştırma + açma medyanı, ikili `KiB`/`MiB`).

| Veri Seti | Orijinal | `.vzip` Oran (Boyut) | `.zip` (1T) | `.tar.zst` (1T) | `.7z` (1T) | `.rar` (MT) |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| Rust kaynak kodu (`src/`, 22 dosya) | 753.7 KiB | **6.18x** (122.0 KiB) | 4.72x (159.6 KiB) | 4.87x (154.8 KiB) | 6.56x (115.0 KiB) | 6.03x (125.0 KiB) |
| Yapısal CSV günlükleri (110k satır) | 8.60 MiB | **5.79x** (1.49 MiB) | 3.76x (2.29 MiB) | 3.31x (2.60 MiB) | 4.83x (1.78 MiB) | 4.03x (2.13 MiB) |
| `velzip.exe` PE64 çalıştırılabilir | 1.42 MiB | **2.34x** (620.4 KiB) | 2.07x (699.6 KiB) | 2.06x (703.4 KiB) | 2.60x (557.0 KiB) | 2.52x (575.8 KiB) |
| Karışık proje paketi | 2.23 MiB | **3.12x** (732.8 KiB) | 2.58x (886.4 KiB) | 2.60x (878.1 KiB) | 3.33x (685.8 KiB) | 3.18x (716.9 KiB) |

İş Yüküne Göre Paket Boyutu | Doğrudan Yerel İşleme Hızı (8.60 MiB CSV)
----------------------------|------------------------------------------
![Paket Boyut Oranı](../images/ratio_comparison.svg "İş Yüküne Göre Paket Boyutu") | ![Sıkıştırma ve Açma Hızı](../images/speed_comparison.svg "Sıkıştırma ve Açma Hızı")

Yapısal CSV günlüklerinde `.vzip`, `.7z` / `.tar.xz`'den **%16.5 daha küçük** çıktı üretirken tek çekirdekte **7.4x** (`16.57` vs `2.23 MiB/s`), 12 çekirdekte **20.5x daha hızlı** sıkıştırır (`45.82 MiB/s`, açma `125.13 MiB/s`). Ayrıntılı ölçümler ve tekrarlama betiği [docs/BENCHMARKS.md](../BENCHMARKS.md) içindedir.

## Format Farkındalıklı Katı (Solid) Sıkıştırma

1. **Katı Gruplama ve Akıllı Depolama**: Sıkıştırılabilir dosyalar uzantıya göre ortak akışta toplanır; halihazırda sıkıştırılmış medya dosyaları (MP4, WebP, AVIF, MP3, OGG) büyüme olmadan doğrudan akışla depolanır.
2. **Kap Preflate (`VZPF`) ve 128 MiB Tekilleştirme (`VZLR`)**: ZIP/APK/DOCX/PDF/PNG içindeki Deflate akışları, JPEG, PE/ELF/Mach-O/DEX/WASM/JVM, 2D görüntüler, PCM ses, 3D ağlar, SQLite/PCAP ve ML tensörleri kayıpsız ayrıştırılır.
3. **Deterministik Paralel Bloklar**: `--threads 1` ile `--threads N` her zaman bit-birebir aynı baytları üretir; tüm mimari [docs/ARCHITECTURE.md](../ARCHITECTURE.md) belgesindedir.

## Hızlı CLI Kullanımı

```bash
# Hariç tutma desenleriyle katı .vzip arşivi oluştur
velzip a yedek.vzip src/ docs/ -x "*.tmp"

# İçeriği açmadan listele
velzip l yedek.vzip

# Dosya bazlı SHA-256 bütünlüğünü doğrula
velzip t yedek.vzip

# Tamamını veya tek bir dosyayı çıkar
velzip x yedek.vzip -o cikarilan/ -y
velzip x yedek.vzip -o cikarilan/ --only src/lib.rs -y

# Desteklenen biçimler arasında dönüştür
velzip convert eski.zip yeni.vzip
```

## Desteklenen Biçimler

| Biçim | Oluşturma | Açma ve Doğrulama | Arka Uç |
| :--- | :---: | :---: | :--- |
| `.vzip` | Evet | Evet | Yerel Rust motoru (Solid v5 + SHA-256) |
| `.zip` | Evet | Evet | Sistem `tar` (`bsdtar` / `libarchive`) |
| `.tar`, `.tar.gz`, `.tgz` | Evet | Evet | Sistem `tar` (`bsdtar` / GNU `tar`) |
| `.7z`, `.tar.zst`, `.tar.xz`, `.tar.bz2` | Evet\* | Evet\* | Sistem `tar` (`libarchive >= 3.6` / GNU `tar`) |
| `.rar` | İsteğe bağlı\*\* | İsteğe bağlı\*\* | Kullanıcıda kurulu `Rar.exe` / `UnRAR.exe` veya `libarchive >= 3.6` |

\* Çalışma anı desteği `velzip capabilities --json` ile otomatik algılanır.  
\*\* `.rar` oluşturma yalnızca kullanıcıda WinRAR kuruluysa aktiftir; VelZip RAR ikilileri dağıtmaz.

## Windows Masaüstü Uygulaması

[`desktop/`](../../desktop/README.md) klasöründeki `VelZipGUI`, sıfır NuGet bağımlılıklı yerel bir .NET 8 WPF dosya yöneticisi ve arşiv gezginidir. Tüm arşiv işlemlerini `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` korumasındaki arka plan `velzip.exe` süreçlerinde yürütür; 8 gömülü dil, Windows Gezgini tarzı tıklanabilir/düzenlenebilir adres çubuğu, harf yazarak hızlı geçiş, COM `IFileOperation` Geri Dönüşüm Kutusu / uzun yol desteği, Windows Gezgini pano uyumluluğu (`Ctrl+X`/`C`/`V`), sürükle-bırak, canlı klasör izleme, Mark-of-the-Web korumalı önizleme ve dahili SHA-256 denetçisi içerir.

## Kurulum

### Hazır Paketler (Önerilen)

[**Releases**](https://github.com/ozanyejan/velzip/releases) sayfasından platformunuza uygun paketi indirin (tüm paketler `SHA256SUMS.txt` ve GitHub Build Attestation ile doğrulanır):

| Platform | Paket | Kurulum |
| :--- | :--- | :--- |
| **Windows (Masaüstü + CLI)** | `VelZip-windows-x64.zip` | Arşivi açıp `VelZipGUI.exe`'yi çalıştırın *(isteğe bağlı sağ tık menüsü aşağıda)* |
| **Windows (Sadece CLI)** | `velzip-windows-x86_64.zip` | `velzip.exe`'yi `PATH` içindeki bir klasöre çıkarın |
| **Linux (x86_64)** | `velzip-linux-x86_64.tar.gz` *(veya `-musl`)* | `tar -xzf velzip-linux-x86_64.tar.gz && install -Dm755 velzip ~/.local/bin/velzip` |
| **macOS (ARM64 / Intel)** | `velzip-macos-arm64.tar.gz` *(veya `x86_64`)* | `tar -xzf velzip-macos-arm64.tar.gz && mkdir -p ~/.local/bin && mv velzip ~/.local/bin/` |

### Kaynaktan Tek Komutla Kurulum (Rust 1.78+)

```bash
cargo install --path .
```

<details>
<summary>Windows Sağ Tık Menüsü ve Masaüstü Uygulaması Derleme (.NET 8)</summary>

Çıkardığınız `VelZip-windows-x64` klasöründe (veya repo kökünde) PowerShell açıp çalıştırın *(yönetici gerekmez)*:

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\install-windows.ps1 -ContextMenu

# Kaldırmak için:
powershell -ExecutionPolicy Bypass -File .\scripts\uninstall-windows.ps1
```

Kaynaktan derlemek için (Rust 1.78+ ve .NET 8 SDK):

```powershell
cargo build --release
cd desktop; dotnet build VelZipGUI.csproj -c Release; cd ..
```

</details>

Testler ve doğrulama için [TESTING.md](../../TESTING.md), güvenlik politikası için [SECURITY.md](../../SECURITY.md), katkı kuralları için [CONTRIBUTING.md](../../CONTRIBUTING.md) ve sürüm notları için [CHANGELOG.md](../../CHANGELOG.md) belgelerine bakın.

## Lisans

VelZip, tercihinize göre [MIT](../../LICENSE-MIT) veya [Apache-2.0](../../LICENSE-APACHE) çift lisansı altındadır. Üçüncü taraf bildirimleri için [NOTICE](../../NOTICE) dosyasına bakın.

# Contributing to VelZip

Thank you for your interest in contributing. This document covers setup, verification checks, and engineering invariants for the repository.

---

## Development Environment

- **Rust**: 1.78 or later (stable toolchain with `clippy` and `rustfmt`)
- **.NET 8 SDK**: Required on Windows to build `desktop/VelZipGUI.csproj`
- **PowerShell**: 5.1 or 7+ on Windows to run `scripts/verify-locales.ps1`

## Repository Layout

- `src/`: Zero-dependency Rust compression engine, container codecs, and `velzip` CLI
- `desktop/`: Zero-dependency .NET 8 WPF client, embedded `Locales/*.json`, and zero-dependency C# tests (`desktop/tests/`)
- `docs/`: Format specification, architecture overview, benchmark methodology, and localized READMEs (`docs/readme/`)
- `fuzz/`: Standalone `cargo-fuzz` targets (`fuzz_decompress`, `fuzz_archive`)
- `scripts/`: Windows installation and CI validation scripts

---

## Verification Checklist

Run all applicable checks before opening a pull request:

```powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --release
cargo run --release --example basic
cargo build --release
cd desktop; dotnet build VelZipGUI.csproj -c Release; dotnet run --project tests/VelZipGUI.Tests.csproj -c Release; cd ..
.\scripts\verify-locales.ps1
```

Participation in this project is governed by the [Code of Conduct](CODE_OF_CONDUCT.md).

---

## Engineering Invariants

1. **Zero external dependencies**: Do not add crates to `Cargo.toml` or NuGet packages to `desktop/VelZipGUI.csproj`.
2. **Bit-exact determinism**: Any change to encoders or preprocessors must produce identical output across `--threads 1` and `--threads N` and pass SHA-256 roundtrip verification.
3. **Wire compatibility**: Changes affecting `.vzip` container or block framing must be documented in [docs/FORMAT.md](docs/FORMAT.md) and covered by roundtrip and corruption-detection unit tests.
4. **Portable builds**: Do not introduce host-specific CPU flags (such as `-C target-cpu=native`) into repository configuration. Use runtime feature detection (`is_x86_feature_detected!`) for SIMD paths.
5. **Localization parity**: Any new UI string key must be added to `desktop/Locales/en.json` and mirrored across all 8 files in `desktop/Locales/` with matching `{0}`/`{1}` format placeholders, verified by `scripts/verify-locales.ps1`.
6. **Clean source hygiene**: Prefer descriptive identifiers and small functions over comment clutter. Never commit personal paths, build outputs (`target/`, `bin/`, `obj/`, `dist/`), or third-party binaries.
7. **No bundled third-party archivers**: Never commit or distribute `Rar.exe`, `UnRAR.exe`, or third-party DLLs.

---

## Pull Request Process

- Keep pull requests focused on a single bug fix or cohesive feature.
- Include reproduction steps or unit tests for bug fixes.
- Update relevant documentation (`README.md`, `docs/`, `CHANGELOG.md`) when behavior changes.

## Licensing of Contributions

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this repository is dual-licensed under the MIT License and the Apache License, Version 2.0, as defined in the Apache-2.0 license, without any additional terms or conditions.

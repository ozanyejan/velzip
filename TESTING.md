# Testing

This document describes how VelZip is verified locally and in Continuous Integration.

## Rust Core, CLI Integration, Fuzzing, and Example Suite

Run all 38 unit tests (including streaming I/O and the 2,000-iteration deterministic mutation fuzzer), end-to-end CLI integration tests (`tests/cli_integration.rs`), adversarial security hardening tests (`tests/security_hardening.rs`), clippy lints, and the library example (`examples/basic.rs`):

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --release
cargo run --release --example basic
```

Coverage across `src/`:
- **Determinism & streaming I/O (`src/lib.rs`)**: Verifies bit-for-bit identical output across repeated runs, between `--threads 1` and `--threads 4`, and through bounded-memory `compress_reader_to_writer` / `decompress_reader_to_writer` streams.
- **Integrity & corruption detection (`src/lib.rs`, `src/sha256.rs`)**: Verifies NIST SHA-256 vectors, SHA-NI vs. scalar parity, and rejection of single-bit corrupted bitstreams.
- **Adversarial input, fuzzing & security hardening (`src/lib.rs`, `tests/security_hardening.rs`, `fuzz/`)**: Verifies rejection of v4/v5 allocation bombs (`u32::MAX`/`u64::MAX` headers), recursive `VZPF` depth bombs, malformed `VZLR`/BWT/LZP8/Preflate/GGUF/Audio codecs without panicking, 2,000-iteration SplitMix64 mutation fuzzing, Windows reserved device names (`CON`, `NUL`, `LPT1`), trailing dot/space paths, and CLI `--auto` / `--here` / `--only` / `--` handling with quotes and leading hyphens. Standalone `cargo-fuzz` targets live in `fuzz/fuzz_targets/` (`fuzz_decompress.rs`, `fuzz_archive.rs`).
- **Engine & entropy coders (`src/models/engine.rs`, `src/models/bwt.rs`, `src/binary_range_coder.rs`)**: Verifies SA-IS BWT edge cases, 4-way 12-bit rANS KL-optimal tables, 64-bit binary range coder stress roundtrips, and all `VelZipEngine` sub-modes.
- **Structural preprocessors & container codecs (`src/container.rs`, `src/preflate.rs`, `src/lrm.rs`, `src/exec_codec.rs`, `src/image2d.rs`, `src/jpeg_codec.rs`, `src/audio_pcm.rs`, `src/tensor_codec.rs`, `src/mesh_db_codec.rs`, `src/preprocess.rs`, `src/text_struct.rs`)**: Verifies bit-exact roundtrips for 128 MiB LRM, Deflate/Zlib preflate, PDF/PNG/JPEG containers, BCJ2 x64/ARM64, DEX/JVM `.class`, BMP/PPM/PNG v2, 16/24-bit WAV LMS-8, Safetensors/NPY/GGUF Q4_0/Q8_0, OBJ/LAS/SQLite/PCAP, UTF-8/CSV/JSON/XML/Log/WRT-Lite transforms.

## Windows Desktop Client and Localization

```powershell
cd desktop; dotnet build VelZipGUI.csproj -c Release; dotnet run --project tests/VelZipGUI.Tests.csproj -c Release; cd ..
.\scripts\verify-locales.ps1
```

- `VelZipGUI.csproj` compiles with `<TreatWarningsAsErrors>true</TreatWarningsAsErrors>` and `<Nullable>enable</Nullable>`.
- `desktop/tests/VelZipGUI.Tests.csproj` is a zero-dependency C# test harness (54 tests) covering executable-extension checks (including trailing space/dot bypasses), address-bar path normalization and nearest-ancestor recovery, `VelZipBackend`, NIST SHA-256 verification, duplicate path naming, and all 8 embedded locales (key parity, placeholder parity, and unique menu mnemonics).
- `scripts/verify-locales.ps1` parses every JSON file in `desktop/Locales/` and fails if any key is missing, extra, or has mismatched `{0}`/`{1}` format placeholders relative to `en.json`.

## Continuous Integration

`.github/workflows/ci.yml` executes automatically on every push and pull request to `main`:
- Rust matrix (`windows-latest`, `ubuntu-latest`, `macos-latest`): `cargo fmt --check`, `cargo clippy --all-targets --locked -- -D warnings`, debug and release `cargo test --locked`, `examples/basic.rs`, and `cargo build --release --locked`.
- Rust MSRV job (`ubuntu-latest`, Rust `1.78.0`): `cargo check --all-targets --locked`.
- Windows Desktop job (`windows-latest`): `dotnet build VelZipGUI.csproj -c Release`, `dotnet run --project tests/VelZipGUI.Tests.csproj -c Release`, and `./scripts/verify-locales.ps1`.

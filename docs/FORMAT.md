# VZIP Binary Format Specification

This document specifies the binary wire format produced and parsed by `velzip` (`velzip` 1.0.0).

All multi-byte integers in archive container headers and block headers are **big-endian** unless explicitly noted as little-endian (container preflate `VZPF` and long-range deduplication `VZLR` sub-streams use little-endian).

---

## 1. Archive Container (`.vzip` v5 Solid Multi-File Format)

Multi-file archives created with `velzip a` use format version `5`. Listing (`velzip l`) reads only the fixed 115-byte header and the compressed manifest without decompressing archive payload data.

### 1.1 Fixed Header (115 bytes)

| Offset | Size | Type | Field | Description |
| ---: | ---: | :--- | :--- | :--- |
| `0` | 4 | `[u8; 4]` | `magic` | ASCII `VZIP` (`0x56 0x5A 0x49 0x50`) |
| `4` | 1 | `u8` | `version` | `5` (Solid Multi-File Container) |
| `5` | 1 | `u8` | `model_id` | `15` (Standard VZIP engine) |
| `6` | 1 | `u8` | `flags` | Archive feature bitmask (see §1.2) |
| `7` | 4 | `u32 BE` | `seed` | Deterministic block seed (default `42`) |
| `11` | 4 | `u32 BE` | `block_size` | Target block size in bytes (default `262144`) |
| `15` | 4 | `u32 BE` | `num_entries` | Total file and directory entries in manifest |
| `19` | 4 | `u32 BE` | `manifest_orig_len` | Uncompressed manifest length in bytes |
| `23` | 4 | `u32 BE` | `manifest_comp_len` | Stored manifest length in bytes |
| `27` | 8 | `u64 BE` | `solid_orig_len` | Uncompressed concatenated solid stream length |
| `35` | 8 | `u64 BE` | `solid_comp_len` | Compressed solid stream length |
| `43` | 8 | `u64 BE` | `raw_store_len` | Total byte length of raw-stored media entries |
| `51` | 32 | `[u8; 32]` | `manifest_sha256` | SHA-256 digest of uncompressed manifest |
| `83` | 32 | `[u8; 32]` | `solid_sha256` | SHA-256 digest of uncompressed solid stream |

### 1.2 Archive Flag Bitmask (`flags`)

| Bit | Value | Name | Meaning |
| :--- | :---: | :--- | :--- |
| 0 | `0x01` | `ARCHIVE_FLAG_PREPROCESS` | Structural preprocessors enabled |
| 1 | `0x02` | `ARCHIVE_FLAG_SOLID` | Compressible files grouped into solid stream |
| 2 | `0x04` | `ARCHIVE_FLAG_SMART_STORE` | High-entropy media stored verbatim |
| 3 | `0x08` | `ARCHIVE_FLAG_PREFLATE` | Container-level preflate applied to solid entries |

### 1.3 Archive Body Layout

Immediately following the 115-byte header:

```text
[ Manifest Payload  : manifest_comp_len bytes ]
[ Solid Stream      : solid_comp_len bytes    ]  (v4 Block Stream, see §2)
[ Raw Store Region  : raw_store_len bytes     ]  (concatenated verbatim files)
```

If `manifest_comp_len < manifest_orig_len`, the manifest payload is a v4 block stream (§2). Otherwise, it is stored verbatim.

### 1.4 Manifest Entry Record

Each of the `num_entries` records in the uncompressed manifest has the layout:

| Size | Type | Field | Description |
| ---: | :--- | :--- | :--- |
| 2 | `u16 BE` | `path_len` | UTF-8 relative path byte length |
| `path_len` | `[u8]` | `rel_path` | POSIX-style relative path (sanitized against `..` and root prefixes) |
| 1 | `u8` | `entry_flags` | Bit `0x01` = directory, Bit `0x02` = Unix executable (`+x`) on regular files |
| 1 | `u8` | `store_mode` | `0` = Solid stream, `2` = Raw store, `3` = Container-preflated solid entry |
| 8 | `u64 BE` | `orig_size` | Original uncompressed file size in bytes |
| 8 | `u64 BE` | `mtime_secs` | Modification timestamp (Unix epoch seconds) |
| 8 | `u64 BE` | `stream_offset` | Byte offset within Solid Stream or Raw Store Region |
| 32 | `[u8; 32]` | `sha256` | Per-file SHA-256 digest verified on extraction and test |

---

## 2. Deterministic Block Stream (v4 Stream Format)

Used both as the payload of a v5 solid archive and for standalone single-file streams (`velzip compress`).

### 2.1 Stream Header (59 bytes)

| Offset | Size | Type | Field | Description |
| ---: | ---: | :--- | :--- | :--- |
| `0` | 4 | `[u8; 4]` | `magic` | ASCII `VZIP` (`0x56 0x5A 0x49 0x50`) |
| `4` | 1 | `u8` | `version` | `4` |
| `5` | 1 | `u8` | `model_id` | `15` |
| `6` | 1 | `u8` | `flags` | `0x01` = `CONTAINER_PREFLATE` (`VZPF`), `0x02` = `LRM` (`VZLR`) |
| `7` | 4 | `u32 BE` | `seed` | Reserved deterministic stream seed field (default `42`) |
| `11` | 8 | `u64 BE` | `original_size` | Original byte length prior to stream transforms |
| `19` | 32 | `[u8; 32]` | `sha256` | SHA-256 digest of reconstructed output |
| `51` | 4 | `u32 BE` | `block_size` | Effective chunk size in bytes |
| `55` | 4 | `u32 BE` | `num_blocks` | Number of independent deterministic blocks |

For `original_size == 0`, `num_blocks == 0` and no block records follow.

### 2.2 Per-Block Descriptor (10 bytes + Payload)

Each block is compressed and decompressed independently across worker threads. For any input and seed, single-threaded (`--threads 1`) and multi-threaded (`--threads N`) runs produce bit-for-bit identical output.

| Offset | Size | Type | Field | Description |
| ---: | ---: | :--- | :--- | :--- |
| `0` | 1 | `u8` | `block_flags` | `0x01` = `BLOCK_FLAG_RAW_STORE` (payload stored uncompressed) |
| `1` | 1 | `u8` | `transform_id` | Reversible block preprocessor identifier (see §3) |
| `2` | 4 | `u32 BE` | `transformed_len` | Byte length entering the entropy engine |
| `6` | 4 | `u32 BE` | `comp_len` | Byte length of following block payload |
| `10` | `comp_len` | `[u8]` | `payload` | Raw bytes (if `RAW_STORE`) or Engine Block Frame (§4) |

---

## 3. Reversible Block Preprocessor Identifiers (`transform_id`)

| ID | Identifier | Target Data Class |
| ---: | :--- | :--- |
| `0` | `TRANSFORM_NONE` | Unmodified bytes |
| `1` | `TRANSFORM_UTF8_ALIAS` | Non-ASCII UTF-8 text (multi-byte codepoint compaction) |
| `2` | `TRANSFORM_CSV_COL` | Delimited tabular text (column transposition) |
| `3` | `TRANSFORM_JSON_COL` | NDJSON / structured line-oriented JSON |
| `4` | `TRANSFORM_WORD_ALIAS` | Legacy decoder compatibility |
| `5` | `TRANSFORM_BCJ_X86` | x86 / x86-64 relative branch/call conversion |
| `6` | `TRANSFORM_BCJ_ARM64` | AArch64 `BL` / `B` branch conversion |
| `7` | `TRANSFORM_DELTA_STRIDE` | Strided integer / PCM delta filtering |
| `8` | `TRANSFORM_STRUCT_SHUFFLE` | Fixed-stride binary record byte-plane transposition |
| `9` | `TRANSFORM_XML_STRUCT` | XML / HTML tag dictionary transform |
| `10` | `TRANSFORM_LOG_TMPL` | Structured server log template extraction |
| `11` | `TRANSFORM_WRT_LITE` | Source code and prose word-replacement transform |
| `12` | `TRANSFORM_JSON_V2` | Pretty-printed JSON structural tokenization |

---

## 4. Block Engine Sub-Modes (`VelZipEngine`)

Each non-`RAW_STORE` block payload begins with a 1-byte `sub_mode`:

| `sub_mode` | Name | Description |
| ---: | :--- | :--- |
| `0` | `SUB_RAW` | Uncompressed fallback |
| `1` | `SUB_LZ_APEX` | Lazy/DP LZ match parser with multi-mode literal coding (`RAW`, `SUB_REP0`, `LAM_SUB`, `SUB_AND4`, `O1_TRUE`, `O1_SUB`) and 4-way interleaved 12-bit rANS |
| `2` | `SUB_BWT_APEX` | SA-IS Burrows-Wheeler Transform with 8-way checkpointed inverse BWT and adaptive rANS/binary range coding |
| `3` | `SUB_O1_RANS` | Clustered Order-1 12-bit rANS for structured binary and high-skew streams |
| `4` | `SUB_BWT_LZP` | Order-8 LZP-128 pre-pass followed by `SUB_BWT_APEX` |

---

## 5. Stream-Level Pre-Pass Formats

### 5.1 Container Preflate (`VZPF`)

When `VZIP_V4_FLAG_CONTAINER_PREFLATE` (`0x01`) is set, the stream wraps a `VZPF` container blob (`magic = "VZPF"`, `total_len: u64 LE`, `kind: u8`, `flags: u8`, followed by kind-specific lossless reconstruction data). Nested container recursion is bounded to a maximum depth of `4`.

| `kind` | Constant | Target Container / Format |
| ---: | :--- | :--- |
| `1` | `KIND_ZIP` | ZIP / APK / DOCX / JAR / XLSX / PPTX |
| `2` | `KIND_PDF` | PDF embedded Zlib / Deflate / JPEG streams |
| `3` | `KIND_PNG` | PNG legacy IDAT preflate |
| `4` | `KIND_GZIP` | GZIP Deflate stream |
| `5` | `KIND_WOFF` | WOFF web font tables |
| `6` | `KIND_STL` | Binary STL v1 mesh |
| `7` | `KIND_STL_V2` | Binary STL v2 mesh (normal prediction + vertex dedup) |
| `8` | `KIND_SAFETENSORS` | Safetensors ML weight files |
| `9` | `KIND_NPY` | NumPy `.npy` arrays |
| `10` | `KIND_GGUF` | GGUF quantized LLM weight files |
| `11` | `KIND_FITS` | FITS scientific / astronomy imagery |
| `12` | `KIND_EXE_SECTIONS` | PE / ELF / Mach-O executables (section-aware BCJ2) |
| `13` | `KIND_DEX` | Android Dalvik `.dex` bytecode |
| `14` | `KIND_WASM` | WebAssembly `.wasm` modules |
| `15` | `KIND_CLASS` | JVM `.class` bytecode |
| `16` | `KIND_TAR` | POSIX TAR containers |
| `17` | `KIND_IMAGE2D` | Uncompressed 2D images (BMP / TGA / PPM / TIFF) |
| `18` | `KIND_PNG_V2` | PNG v2 MED-lifted 2D pixel planes |
| `19` | `KIND_AUDIO_PCM` | 16/24-bit PCM audio (WAV / AIFF / AU) |
| `20` | `KIND_OBJ` | Wavefront `.obj` 3D meshes |
| `21` | `KIND_PLY` | PLY point clouds and meshes |
| `22` | `KIND_GLB` | glTF 2.0 binary `.glb` scenes |
| `23` | `KIND_LAS` | LiDAR `.las` point clouds |
| `24` | *(reserved)* | Unassigned |
| `25` | `KIND_SQLITE` | SQLite 3 database pages |
| `26` | `KIND_PCAP` | Network packet captures (`.pcap`) |
| `27` | `KIND_DBF` | dBASE `.dbf` record tables |
| `28` | `KIND_JPEG` | Baseline JPEG zero-IDCT DCT plane coding |

### 5.2 Long-Range Deduplicator (`VZLR`)

When `VZIP_V4_FLAG_LRM` (`0x02`) is set, a 128 MiB sliding-window deduplicator (`magic = "VZLR"`, `version = 2`, `MIN_MATCH = 32`, 1-in-8 anchor stride) eliminates cross-block repetitions before parallel block partitioning.

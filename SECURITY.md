# Security Policy

## Supported Versions

| Version | Supported |
| :--- | :---: |
| `1.0.x` | Yes |
| `< 1.0.0` | No |

---

## Reporting a Vulnerability

Do not open public GitHub issues for security vulnerabilities.

Report vulnerabilities privately via GitHub Security Advisories on this repository. Include:

- Affected version, operating system, and architecture
- Minimal proof-of-concept archive or reproduction steps
- Observed behavior versus expected behavior

### Disclosure Process

- **Acknowledgement**: Initial response within 72 hours.
- **Triage & Fix**: Confirmed vulnerabilities are patched on a private branch prior to public disclosure.
- **Advisory**: A coordinated security advisory is published once a fixed release is available.

---

## Security Scope

### In Scope
- Path traversal (Zip-Slip) or arbitrary file overwrite during archive extraction
- Memory safety bugs, out-of-bounds reads/writes, or panics triggered by malformed `.vzip` archives or preprocessors
- SHA-256 verification bypasses or silent corruption acceptance
- Command injection or unexpected argument interpretation when invoking external archive tools

### Out of Scope
- Vulnerabilities inside OS-provided `tar` (`libarchive`) or user-installed `WinRAR` / `UnRAR` binaries (report those to the respective upstream vendors)
- Intentional execution of untrusted executables opened by the user from inside an archive after acknowledging the confirmation prompt

---

## Hardening Controls

- **Path & Link Sanitization**: `sanitize_rel_path` rejects `..`, absolute paths, Windows drive prefixes, Alternate Data Streams (`:`), NUL bytes, trailing dots/spaces, and Windows reserved device names (`CON`, `NUL`, `PRN`, `AUX`, `COM1`–`COM9`, `LPT1`–`LPT9`). Extraction blocks pre-existing symlinks in the destination tree and rejects symlink, hardlink, device, or unparseable entries in external archives.
- **Bounded Decoding & Recursion Limits**: `.vzip` v4/v5 headers, `VZPF` containers, `VZLR` streams, and block codecs validate declared lengths against actual input bounds before allocating and cap nested container recursion at depth `4`.
- **Cryptographic Integrity**: Every `.vzip` manifest, solid stream, and individual file entry is verified with SHA-256.
- **Process & Shell Isolation**: External commands (`tar`, optional `Rar`/`UnRAR`) execute out-of-process with closed stdin (`Stdio::null()`), `--` argument terminators, `./` guards for `-`/`@` filenames, and `-p-` for `UnRAR`. The Windows Explorer installer registers direct `velzip.exe` verbs (`--auto`, `--here`) with zero PowerShell `-Command` interpolation.
- **Desktop Preview Safety**: Archive previews extract only the requested entry (`--only`), validate canonical base paths with trailing directory separators, propagate Mark-of-the-Web (`:Zone.Identifier`) streams, launch viewers from a neutral working directory, and attach `velzip.exe` child processes to a `KILL_ON_JOB_CLOSE` Win32 Job Object.
- **Zero External Dependency Supply Chain**: Both the Rust core and Windows WPF client compile with zero third-party packages.

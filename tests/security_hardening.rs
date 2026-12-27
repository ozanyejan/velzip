use std::fs;
use std::io::Cursor;
use std::process::Command;

use velzip::archive::{
    create_velzip_archive, extract_or_test_velzip_archive, inspect_velzip_archive,
    sanitize_rel_path, ArchiveCreateOptions, ARCHIVE_HEADER_SIZE_V5,
};
use velzip::format::{VelZipHeader, FORMAT_VERSION_V5, MAGIC};
use velzip::{
    compress_reader_to_writer, decompress_bytes, decompress_reader_to_writer, try_compress_bytes,
    try_decompress_bytes, VelZipError, DEFAULT_BLOCK_SIZE,
};

fn velzip_bin() -> &'static str {
    env!("CARGO_BIN_EXE_velzip")
}

#[test]
fn rejects_v4_allocation_bomb_headers() {
    let hdr = VelZipHeader::new_v4(15, 0, 42, u64::MAX, [0u8; 32], 262_144, u32::MAX);
    let mut blob = hdr.to_vec();
    blob.extend_from_slice(&[0u8; 20]);
    assert!(decompress_bytes(&blob).is_err());
    assert!(matches!(
        try_decompress_bytes(&blob, 1),
        Err(VelZipError::LimitExceeded(_)) | Err(VelZipError::InvalidFormat(_))
    ));
}

#[test]
fn rejects_v5_allocation_bomb_headers() {
    let tmp = std::env::temp_dir().join(format!("velzip_oom_v5_{}.vzip", std::process::id()));
    let mut hdr = vec![0u8; ARCHIVE_HEADER_SIZE_V5];
    hdr[0..4].copy_from_slice(MAGIC);
    hdr[4] = FORMAT_VERSION_V5;
    hdr[5] = 15;
    hdr[15..19].copy_from_slice(&u32::MAX.to_be_bytes());
    hdr[19..23].copy_from_slice(&u32::MAX.to_be_bytes());
    hdr[23..27].copy_from_slice(&u32::MAX.to_be_bytes());
    hdr[27..35].copy_from_slice(&u64::MAX.to_be_bytes());
    hdr[35..43].copy_from_slice(&u64::MAX.to_be_bytes());
    fs::write(&tmp, &hdr).unwrap();
    assert!(inspect_velzip_archive(&tmp).is_err());
    let _ = fs::remove_file(&tmp);
}

#[test]
fn typed_error_and_streaming_api_roundtrip() {
    let input = b"Typed VelZipError and streaming reader/writer verification data.\n".repeat(256);
    let comp = try_compress_bytes(&input, "velzip", 42, DEFAULT_BLOCK_SIZE, 2, true).unwrap();
    let (dec, _) = try_decompress_bytes(&comp, 2).unwrap();
    assert_eq!(dec, input);

    let mut corrupted = comp.clone();
    let mid = corrupted.len() / 2;
    corrupted[mid] ^= 0xFF;
    let err = try_decompress_bytes(&corrupted, 1).unwrap_err();
    assert!(!err.to_string().is_empty());

    let mut reader = Cursor::new(&input);
    let mut sink = Cursor::new(Vec::new());
    let hdr =
        compress_reader_to_writer(&mut reader, &mut sink, "velzip", 42, 4096, 2, true).unwrap();
    let mut out = Vec::new();
    let dec_hdr =
        decompress_reader_to_writer(&mut Cursor::new(sink.into_inner()), &mut out, 2).unwrap();
    assert_eq!(dec_hdr.sha256, hdr.sha256);
    assert_eq!(out, input);
}

#[test]
fn raw_store_streaming_archive_roundtrip() {
    let base = std::env::temp_dir().join(format!("velzip_raw_stream_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    let media_file = base.join("clip.mp4");
    let media_bytes: Vec<u8> = (0..131_072u32)
        .map(|i| ((i * 131 + 17) & 0xFF) as u8)
        .collect();
    fs::write(&media_file, &media_bytes).unwrap();
    let arch = base.join("media.vzip");
    let opts = ArchiveCreateOptions {
        model: "velzip".to_string(),
        seed: 42,
        block_size: DEFAULT_BLOCK_SIZE,
        threads: 2,
        enable_preprocess: true,
        solid: true,
        smart_store: true,
        excludes: Vec::new(),
    };
    let sum = create_velzip_archive(&arch, std::slice::from_ref(&media_file), &opts, None).unwrap();
    assert_eq!(sum.smart_stored_files, 1);

    let out_dir = base.join("restored");
    let (_, verified, _) =
        extract_or_test_velzip_archive(&arch, Some(&out_dir), false, true, 2, None).unwrap();
    assert_eq!(verified, 1);
    assert_eq!(fs::read(out_dir.join("clip.mp4")).unwrap(), media_bytes);
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn sanitize_rel_path_blocks_windows_devices_and_trailing_dots() {
    for bad in [
        "../evil.txt",
        "a/../../evil.txt",
        "/etc/passwd",
        "C:\\Windows\\win.ini",
        "file.txt:ads",
        "CON",
        "sub/NUL.txt",
        "LPT1.log",
        "com9",
        "invoice.exe ",
        "invoice.exe.",
        "bad\0name.txt",
    ] {
        assert!(
            sanitize_rel_path(bad).is_err(),
            "expected error for {:?}",
            bad
        );
    }
    assert_eq!(
        sanitize_rel_path("docs/O'Reilly; report.txt").unwrap(),
        "docs/O'Reilly; report.txt"
    );
}

#[test]
fn cli_auto_here_only_and_double_dash_roundtrip() {
    let base = std::env::temp_dir().join(format!("velzip_cli_hardening_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let src_dir = base.join("O'Reilly; bundle");
    fs::create_dir_all(&src_dir).unwrap();
    let f1 = src_dir.join("alpha.txt");
    let f2 = src_dir.join("-dash-name.txt");
    fs::write(&f1, b"alpha payload content ".repeat(100)).unwrap();
    fs::write(&f2, b"dash payload content ".repeat(100)).unwrap();

    let st_auto = Command::new(velzip_bin())
        .args(["a", "--auto", "-q", "--"])
        .arg(&src_dir)
        .status()
        .unwrap();
    assert!(st_auto.success());
    let auto_archive = base.join("O'Reilly; bundle.vzip");
    assert!(auto_archive.is_file());

    let only_dir = base.join("only_out");
    let st_only = Command::new(velzip_bin())
        .args(["x", "-o"])
        .arg(&only_dir)
        .args(["--only", "O'Reilly; bundle/alpha.txt", "-y", "-q", "--"])
        .arg(&auto_archive)
        .status()
        .unwrap();
    assert!(st_only.success());
    assert!(only_dir.join("O'Reilly; bundle/alpha.txt").is_file());
    assert!(!only_dir.join("O'Reilly; bundle/-dash-name.txt").exists());

    let here_dir = base.join("here_box");
    fs::create_dir_all(&here_dir).unwrap();
    let here_archive = here_dir.join("sample.vzip");
    fs::copy(&auto_archive, &here_archive).unwrap();
    let st_here = Command::new(velzip_bin())
        .args(["x", "--here", "-y", "-q", "--"])
        .arg(&here_archive)
        .status()
        .unwrap();
    assert!(st_here.success());
    assert_eq!(
        fs::read(here_dir.join("O'Reilly; bundle/-dash-name.txt")).unwrap(),
        b"dash payload content ".repeat(100)
    );

    let _ = fs::remove_dir_all(&base);
}

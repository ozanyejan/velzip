use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn velzip_bin() -> &'static str {
    env!("CARGO_BIN_EXE_velzip")
}

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "velzip_int_{}_{}_{}",
        tag,
        std::process::id(),
        nanos
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_velzip(args: &[&str]) -> std::process::Output {
    Command::new(velzip_bin()).args(args).output().unwrap()
}

fn run_velzip_paths(args: &[&Path]) -> std::process::Output {
    Command::new(velzip_bin()).args(args).output().unwrap()
}

#[test]
fn cli_version_help_and_capabilities() {
    let ver = run_velzip(&["--version"]);
    assert!(ver.status.success());
    let ver_out = String::from_utf8_lossy(&ver.stdout);
    assert!(ver_out.contains("velzip 1.0.0"));

    let help = run_velzip(&["--help"]);
    assert!(help.status.success());

    let caps = run_velzip(&["capabilities", "--json"]);
    assert!(caps.status.success());
    let caps_out = String::from_utf8_lossy(&caps.stdout);
    assert!(caps_out.contains("\"create_extensions\""));
    assert!(caps_out.contains("\".vzip\""));
}

#[test]
fn cli_archive_list_test_extract_and_convert_roundtrip() {
    let work = temp_dir("roundtrip");
    let src = work.join("project");
    fs::create_dir_all(src.join("nested").join("empty")).unwrap();

    let txt = "Deterministic lossless verification line 0123456789\n".repeat(300);
    let json = "{\"svc\":\"api\",\"ok\":true,\"lat\":12}\n".repeat(400);
    fs::write(src.join("notes.txt"), txt.as_bytes()).unwrap();
    fs::write(src.join("nested").join("events.jsonl"), json.as_bytes()).unwrap();

    let velzip_path = work.join("bundle.vzip");
    let add = Command::new(velzip_bin())
        .arg("a")
        .arg(&velzip_path)
        .arg(&src)
        .arg("-q")
        .output()
        .unwrap();
    assert!(
        add.status.success(),
        "{}",
        String::from_utf8_lossy(&add.stderr)
    );

    let list = Command::new(velzip_bin())
        .arg("l")
        .arg(&velzip_path)
        .arg("--json")
        .output()
        .unwrap();
    assert!(list.status.success());
    let list_json = String::from_utf8_lossy(&list.stdout);
    assert!(list_json.contains("notes.txt"));
    assert!(list_json.contains("events.jsonl"));

    let test = Command::new(velzip_bin())
        .arg("t")
        .arg(&velzip_path)
        .arg("-q")
        .output()
        .unwrap();
    assert!(test.status.success());

    let ext = work.join("restored");
    let extract = Command::new(velzip_bin())
        .arg("x")
        .arg(&velzip_path)
        .arg("-o")
        .arg(&ext)
        .arg("-y")
        .arg("-q")
        .output()
        .unwrap();
    assert!(extract.status.success());

    assert_eq!(
        fs::read(ext.join("project").join("notes.txt")).unwrap(),
        txt.as_bytes()
    );
    assert_eq!(
        fs::read(ext.join("project").join("nested").join("events.jsonl")).unwrap(),
        json.as_bytes()
    );
    assert!(ext.join("project").join("nested").join("empty").is_dir());

    let mut corrupted = fs::read(&velzip_path).unwrap();
    let idx = corrupted.len() / 2;
    corrupted[idx] ^= 0xFF;
    let bad_path = work.join("bad.vzip");
    fs::write(&bad_path, &corrupted).unwrap();
    let bad_test = Command::new(velzip_bin())
        .arg("t")
        .arg(&bad_path)
        .arg("-q")
        .output()
        .unwrap();
    assert!(!bad_test.status.success());

    let _ = fs::remove_dir_all(&work);
}

#[test]
fn cli_single_file_compress_decompress_roundtrip() {
    let work = temp_dir("single");
    let raw_path = work.join("payload.bin");
    let comp_path = work.join("payload.vzip");
    let out_path = work.join("payload.out");

    let data: Vec<u8> = (0..16384u32)
        .map(|i| ((i * 13 + (i >> 5)) & 0xFF) as u8)
        .collect();
    fs::write(&raw_path, &data).unwrap();

    let enc = run_velzip_paths(&[Path::new("compress"), &raw_path, &comp_path]);
    assert!(enc.status.success());

    let dec = run_velzip_paths(&[Path::new("decompress"), &comp_path, &out_path]);
    assert!(dec.status.success());
    assert_eq!(fs::read(&out_path).unwrap(), data);

    let _ = fs::remove_dir_all(&work);
}

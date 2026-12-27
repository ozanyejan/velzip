#![no_main]

use std::io::Cursor;

use libfuzzer_sys::fuzz_target;
use velzip::archive::sanitize_rel_path;
use velzip::decompress_reader_to_writer;

fuzz_target!(|data: &[u8]| {
    if let Ok(s) = std::str::from_utf8(data) {
        let _ = sanitize_rel_path(s);
    }
    let mut out = Vec::new();
    let _ = decompress_reader_to_writer(&mut Cursor::new(data), &mut out, 1);
});

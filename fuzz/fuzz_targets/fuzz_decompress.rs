#![no_main]

use libfuzzer_sys::fuzz_target;
use velzip::decompress_bytes_with_threads;

fuzz_target!(|data: &[u8]| {
    let _ = decompress_bytes_with_threads(data, 1);
});

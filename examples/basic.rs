use velzip::{compress_bytes_v4, decompress_bytes, default_threads, DEFAULT_BLOCK_SIZE};

fn main() -> Result<(), String> {
    let input = b"VelZip deterministic lossless compression example payload.\n".repeat(512);
    let threads = default_threads();

    let compressed = compress_bytes_v4(&input, "velzip", 42, DEFAULT_BLOCK_SIZE, threads, true)?;
    let (restored, header) = decompress_bytes(&compressed)?;

    assert_eq!(restored, input);
    println!(
        "Original: {} B -> Compressed: {} B ({:.2}%), blocks: {}",
        input.len(),
        compressed.len(),
        100.0 * (compressed.len() as f64) / (input.len() as f64),
        header.num_blocks
    );
    Ok(())
}

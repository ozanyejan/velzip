#![allow(clippy::needless_range_loop)]

pub mod archive;
pub mod error;
pub mod format;
pub mod formats;
pub mod sha256;

pub(crate) mod audio_pcm;
pub(crate) mod binary_range_coder;
pub(crate) mod container;
pub(crate) mod exec_codec;
pub(crate) mod fxhash;
pub(crate) mod image2d;
pub(crate) mod jpeg_codec;
pub(crate) mod lrm;
pub(crate) mod mesh_db_codec;
pub(crate) mod models;
pub(crate) mod preflate;
pub(crate) mod preprocess;
pub(crate) mod tensor_codec;
pub(crate) mod text_struct;

pub use error::{VelZipError, VelZipResult};

pub type ProgressCallback = dyn Fn(usize, usize) + Send + Sync;

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Instant;

const STREAMING_THRESHOLD_BYTES: u64 = 64 * 1024 * 1024;

use crate::format::{
    VelZipHeader, BLOCK_FLAG_RAW_STORE, HEADER_SIZE_V4, VZIP_V4_FLAG_CONTAINER_PREFLATE,
    VZIP_V4_FLAG_LRM,
};
use crate::models::{
    engine::VelZipEngine, model_id_from_name, model_name_from_id, MODEL_ID_STANDARD,
};
use crate::preprocess::{
    auto_preprocess, invert_transform, is_incompressible_block, TRANSFORM_NONE,
};
use crate::sha256::{hex_encode, sha256};

pub const DEFAULT_BLOCK_SIZE: usize = 262_144;

#[derive(Debug, Clone)]
pub struct CompressionStats {
    pub model_name: String,
    pub seed: u32,
    pub original_size: usize,
    pub compressed_size: usize,
    pub ratio: f64,
    pub bits_per_byte: f64,
    pub elapsed_seconds: f64,
    pub sha256_hex: String,
    pub num_blocks: u32,
    pub threads_used: usize,
}

#[derive(Debug, Clone)]
pub struct DecompressionStats {
    pub model_name: String,
    pub seed: u32,
    pub compressed_size: usize,
    pub decompressed_size: usize,
    pub elapsed_seconds: f64,
    pub sha256_hex: String,
    pub sha256_verified: bool,
    pub num_blocks: u32,
    pub threads_used: usize,
}

pub fn default_threads() -> usize {
    thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
}

struct EncodedBlockV4 {
    block_flags: u8,
    transform_id: u8,
    transformed_len: u32,
    payload: Vec<u8>,
}

fn compress_block_v4(
    engine: &mut VelZipEngine,
    block: &[u8],
    block_seed: u32,
    enable_preprocess: bool,
    skip_bcj: bool,
) -> Result<EncodedBlockV4, String> {
    let (transform_id, transformed_buf) = if enable_preprocess {
        if is_incompressible_block(block) {
            return Ok(EncodedBlockV4 {
                block_flags: BLOCK_FLAG_RAW_STORE,
                transform_id: TRANSFORM_NONE,
                transformed_len: block.len() as u32,
                payload: block.to_vec(),
            });
        }
        auto_preprocess(block, true, !skip_bcj)
    } else {
        (TRANSFORM_NONE, Vec::new())
    };

    let input_slice: &[u8] = if transform_id != TRANSFORM_NONE {
        &transformed_buf
    } else {
        block
    };

    engine.reset(block_seed);
    let encoded = engine.encode_stream_with_transform(input_slice, transform_id);

    if encoded.len() >= block.len() {
        Ok(EncodedBlockV4 {
            block_flags: BLOCK_FLAG_RAW_STORE,
            transform_id: TRANSFORM_NONE,
            transformed_len: block.len() as u32,
            payload: block.to_vec(),
        })
    } else {
        Ok(EncodedBlockV4 {
            block_flags: 0,
            transform_id,
            transformed_len: input_slice.len() as u32,
            payload: encoded,
        })
    }
}

fn decompress_block_v4(
    engine: &mut VelZipEngine,
    block_flags: u8,
    transform_id: u8,
    transformed_len: usize,
    payload: &[u8],
    block_seed: u32,
) -> Result<Vec<u8>, String> {
    if (block_flags & BLOCK_FLAG_RAW_STORE) != 0 {
        return Ok(payload.to_vec());
    }
    engine.reset(block_seed);
    let decoded = engine.decode_stream(payload, transformed_len)?;
    if transform_id == TRANSFORM_NONE {
        Ok(decoded)
    } else {
        invert_transform(transform_id, &decoded)
    }
}

pub fn compress_bytes_v4(
    data: &[u8],
    model_name: &str,
    seed: u32,
    block_size: usize,
    threads: usize,
    enable_preprocess: bool,
) -> Result<Vec<u8>, String> {
    compress_bytes_v4_with_progress(
        data,
        model_name,
        seed,
        block_size,
        threads,
        enable_preprocess,
        None,
    )
}

pub fn compress_bytes_v4_with_progress(
    data: &[u8],
    model_name: &str,
    seed: u32,
    block_size: usize,
    threads: usize,
    enable_preprocess: bool,
    progress: Option<&ProgressCallback>,
) -> Result<Vec<u8>, String> {
    compress_bytes_v4_with_digest(
        data,
        model_name,
        seed,
        block_size,
        threads,
        enable_preprocess,
        progress,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn compress_bytes_v4_with_digest(
    data: &[u8],
    model_name: &str,
    seed: u32,
    block_size: usize,
    threads: usize,
    enable_preprocess: bool,
    progress: Option<&ProgressCallback>,
    precomputed_sha256: Option<[u8; 32]>,
) -> Result<Vec<u8>, String> {
    if block_size == 0 {
        return Err("block_size must be > 0".to_string());
    }
    let model_id = model_id_from_name(model_name)?;
    let digest = precomputed_sha256.unwrap_or_else(|| sha256(data));

    if data.is_empty() {
        if let Some(cb) = progress {
            cb(1, 1);
        }
        let header = VelZipHeader::new_v4(model_id, 0, seed, 0, digest, 0, 0);
        return Ok(header.to_vec());
    }

    let preflated_buf = if enable_preprocess {
        crate::container::try_preflate_container_mt(data, threads)
    } else {
        None
    };
    let (mut v4_flags, stage1_slice): (u8, &[u8]) = match &preflated_buf {
        Some(blob) => (VZIP_V4_FLAG_CONTAINER_PREFLATE, blob.as_slice()),
        None => (0u8, data),
    };

    let skip_lrm = crate::container::is_stl_container_blob(stage1_slice)
        || crate::container::is_known_incompressible_magic(stage1_slice);
    let lrm_buf = if enable_preprocess && !skip_lrm {
        crate::lrm::try_lrm_encode(stage1_slice)
    } else {
        None
    };
    let payload_data: &[u8] = match &lrm_buf {
        Some(buf) => {
            v4_flags |= VZIP_V4_FLAG_LRM;
            buf.as_slice()
        }
        None => stage1_slice,
    };

    let eff_chunk_size = if block_size == 262_144 && payload_data.len() >= 2 * 1024 * 1024 {
        524_288
    } else {
        block_size
    };
    let skip_bcj = crate::container::is_exe_container_blob(stage1_slice);
    let blocks: Vec<&[u8]> = payload_data.chunks(eff_chunk_size).collect();
    let num_blocks = blocks.len();
    let n_threads = threads.max(1).min(num_blocks);
    let done_cnt = AtomicUsize::new(0);

    let results: Vec<Result<EncodedBlockV4, String>> = if n_threads == 1 {
        let mut eng = VelZipEngine::new(0);
        blocks
            .iter()
            .enumerate()
            .map(|(idx, blk)| {
                let res = compress_block_v4(
                    &mut eng,
                    blk,
                    seed.wrapping_add(idx as u32),
                    enable_preprocess,
                    skip_bcj,
                );
                let d = done_cnt.fetch_add(1, Ordering::Relaxed) + 1;
                if let Some(cb) = progress {
                    cb(d, num_blocks);
                }
                res
            })
            .collect()
    } else {
        let next_idx = AtomicUsize::new(0);
        let mut slots: Vec<Option<Result<EncodedBlockV4, String>>> =
            (0..num_blocks).map(|_| None).collect();
        let slots_mutex = std::sync::Mutex::new(&mut slots);

        thread::scope(|s| {
            let run_worker = || {
                let mut eng = VelZipEngine::new(0);
                loop {
                    let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                    if idx >= blocks.len() {
                        break;
                    }
                    let res = compress_block_v4(
                        &mut eng,
                        blocks[idx],
                        seed.wrapping_add(idx as u32),
                        enable_preprocess,
                        skip_bcj,
                    );
                    {
                        let mut guard = slots_mutex.lock().unwrap();
                        guard[idx] = Some(res);
                    }
                    let d = done_cnt.fetch_add(1, Ordering::Relaxed) + 1;
                    if let Some(cb) = progress {
                        cb(d, num_blocks);
                    }
                }
            };
            for _ in 1..n_threads {
                s.spawn(run_worker);
            }
            run_worker();
        });

        slots.into_iter().map(|opt| opt.unwrap()).collect()
    };

    let mut encoded_blocks = Vec::with_capacity(num_blocks);
    let mut total_payload = 0usize;
    for res in results {
        let eb = res?;
        total_payload += 10 + eb.payload.len();
        encoded_blocks.push(eb);
    }

    if v4_flags != 0 && HEADER_SIZE_V4 + total_payload >= data.len() {
        let raw_chunk = block_size.clamp(65_536, 16 * 1024 * 1024);
        let raw_chunks: Vec<&[u8]> = data.chunks(raw_chunk).collect();
        let header = VelZipHeader::new_v4(
            model_id,
            0,
            seed,
            data.len() as u64,
            digest,
            data.len().min(raw_chunk) as u32,
            raw_chunks.len() as u32,
        );
        let mut out = Vec::with_capacity(HEADER_SIZE_V4 + raw_chunks.len() * 10 + data.len());
        out.extend_from_slice(&header.to_vec());
        for ch in raw_chunks {
            out.push(BLOCK_FLAG_RAW_STORE);
            out.push(TRANSFORM_NONE);
            out.extend_from_slice(&(ch.len() as u32).to_be_bytes());
            out.extend_from_slice(&(ch.len() as u32).to_be_bytes());
            out.extend_from_slice(ch);
        }
        return Ok(out);
    }

    let eff_blk_size = payload_data.len().min(eff_chunk_size) as u32;
    let header = VelZipHeader::new_v4(
        model_id,
        v4_flags,
        seed,
        data.len() as u64,
        digest,
        eff_blk_size,
        num_blocks as u32,
    );
    let mut out = Vec::with_capacity(HEADER_SIZE_V4 + total_payload);
    out.extend_from_slice(&header.to_vec());
    for eb in &encoded_blocks {
        out.push(eb.block_flags);
        out.push(eb.transform_id);
        out.extend_from_slice(&eb.transformed_len.to_be_bytes());
        out.extend_from_slice(&(eb.payload.len() as u32).to_be_bytes());
        out.extend_from_slice(&eb.payload);
    }
    Ok(out)
}

pub fn compress_bytes_with_options(
    data: &[u8],
    model_name: &str,
    seed: u32,
    block_size: usize,
    threads: usize,
) -> Result<Vec<u8>, String> {
    compress_bytes_v4(data, model_name, seed, block_size, threads, true)
}

pub fn compress_bytes(data: &[u8], model_name: &str, seed: u32) -> Result<Vec<u8>, String> {
    compress_bytes_v4(data, model_name, seed, DEFAULT_BLOCK_SIZE, 1, true)
}

pub fn decompress_bytes_with_threads(
    compressed: &[u8],
    threads: usize,
) -> Result<(Vec<u8>, VelZipHeader), String> {
    decompress_bytes_with_progress(compressed, threads, None)
}

pub fn decompress_bytes_with_progress(
    compressed: &[u8],
    threads: usize,
    progress: Option<&ProgressCallback>,
) -> Result<(Vec<u8>, VelZipHeader), String> {
    let (header, payload) = VelZipHeader::from_bytes(compressed)?;
    if header.model_id != MODEL_ID_STANDARD {
        return Err(format!(
            "Unsupported compression engine id {} in .vzip header",
            header.model_id
        ));
    }
    let orig_size = usize::try_from(header.original_size)
        .map_err(|_| "Corrupted .vzip header: original_size overflow".to_string())?;

    let out = if orig_size == 0 {
        if let Some(cb) = progress {
            cb(1, 1);
        }
        Vec::new()
    } else {
        let num_blocks = header.num_blocks as usize;
        if num_blocks == 0 {
            return Err("Corrupted .vzip header: zero num_blocks".to_string());
        }
        let max_possible_blocks = payload.len() / 10;
        if num_blocks > max_possible_blocks {
            return Err(format!(
                "Corrupted .vzip header: num_blocks {} exceeds payload capacity {}",
                num_blocks, max_possible_blocks
            ));
        }

        let mut specs: Vec<(u8, u8, usize, &[u8])> = Vec::with_capacity(num_blocks);
        let mut offset = 0usize;
        for b_idx in 0..num_blocks {
            if offset + 10 > payload.len() {
                return Err(format!("Truncated .vzip block {} header", b_idx));
            }
            let b_flags = payload[offset];
            let tr_id = payload[offset + 1];
            let tr_len =
                u32::from_be_bytes(payload[offset + 2..offset + 6].try_into().unwrap()) as usize;
            let comp_len =
                u32::from_be_bytes(payload[offset + 6..offset + 10].try_into().unwrap()) as usize;
            offset += 10;
            if offset
                .checked_add(comp_len)
                .map_or(true, |e| e > payload.len())
            {
                return Err(format!("Truncated .vzip block {} payload", b_idx));
            }
            if (b_flags & BLOCK_FLAG_RAW_STORE) == 0 && tr_len > 64 * 1024 * 1024 {
                return Err(format!(
                    "Corrupted .vzip block {}: transformed_len {} exceeds limit",
                    b_idx, tr_len
                ));
            }
            specs.push((b_flags, tr_id, tr_len, &payload[offset..offset + comp_len]));
            offset += comp_len;
        }

        let n_threads = threads.max(1).min(num_blocks);
        let seed = header.seed;
        let done_cnt = AtomicUsize::new(0);

        let decoded_blocks: Vec<Result<Vec<u8>, String>> = if n_threads == 1 {
            let mut eng = VelZipEngine::new(0);
            specs
                .iter()
                .enumerate()
                .map(|(idx, &(bf, tid, tlen, bs))| {
                    let res = decompress_block_v4(
                        &mut eng,
                        bf,
                        tid,
                        tlen,
                        bs,
                        seed.wrapping_add(idx as u32),
                    );
                    let d = done_cnt.fetch_add(1, Ordering::Relaxed) + 1;
                    if let Some(cb) = progress {
                        cb(d, num_blocks);
                    }
                    res
                })
                .collect()
        } else {
            let next_idx = AtomicUsize::new(0);
            let mut slots: Vec<Option<Result<Vec<u8>, String>>> =
                (0..num_blocks).map(|_| None).collect();
            let slots_mutex = std::sync::Mutex::new(&mut slots);

            thread::scope(|s| {
                let run_worker = || {
                    let mut eng = VelZipEngine::new(0);
                    loop {
                        let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                        if idx >= specs.len() {
                            break;
                        }
                        let (bf, tid, tlen, bs) = specs[idx];
                        let res = decompress_block_v4(
                            &mut eng,
                            bf,
                            tid,
                            tlen,
                            bs,
                            seed.wrapping_add(idx as u32),
                        );
                        {
                            let mut guard = slots_mutex.lock().unwrap();
                            guard[idx] = Some(res);
                        }
                        let d = done_cnt.fetch_add(1, Ordering::Relaxed) + 1;
                        if let Some(cb) = progress {
                            cb(d, num_blocks);
                        }
                    }
                };
                for _ in 1..n_threads {
                    s.spawn(run_worker);
                }
                run_worker();
            });

            slots.into_iter().map(|opt| opt.unwrap()).collect()
        };

        let mut full =
            Vec::with_capacity(orig_size.min(payload.len().saturating_mul(8).max(65536)));
        for res in decoded_blocks {
            full.extend_from_slice(&res?);
        }
        if (header.flags & VZIP_V4_FLAG_LRM) != 0 {
            full = crate::lrm::lrm_decode(&full)?;
        }
        if (header.flags & VZIP_V4_FLAG_CONTAINER_PREFLATE) != 0 {
            crate::container::reconstruct_container_mt(&full, threads)?
        } else {
            full
        }
    };

    let actual_digest = sha256(&out);
    if actual_digest != header.sha256 {
        return Err(format!(
            "Lossless verification failed: SHA-256 mismatch (expected {}, got {})",
            hex_encode(&header.sha256),
            hex_encode(&actual_digest)
        ));
    }

    Ok((out, header))
}

pub fn decompress_bytes(compressed: &[u8]) -> Result<(Vec<u8>, VelZipHeader), String> {
    decompress_bytes_with_threads(compressed, default_threads())
}

pub fn try_compress_bytes(
    data: &[u8],
    model_name: &str,
    seed: u32,
    block_size: usize,
    threads: usize,
    enable_preprocess: bool,
) -> VelZipResult<Vec<u8>> {
    compress_bytes_v4(
        data,
        model_name,
        seed,
        block_size,
        threads,
        enable_preprocess,
    )
    .map_err(VelZipError::from)
}

pub fn try_decompress_bytes(
    compressed: &[u8],
    threads: usize,
) -> VelZipResult<(Vec<u8>, VelZipHeader)> {
    decompress_bytes_with_threads(compressed, threads).map_err(VelZipError::from)
}

fn read_chunk_exact_or_eof<R: Read>(reader: &mut R, max_len: usize) -> VelZipResult<Vec<u8>> {
    let mut buf = vec![0u8; max_len];
    let mut filled = 0usize;
    while filled < max_len {
        let n = reader.read(&mut buf[filled..])?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    buf.truncate(filled);
    Ok(buf)
}

pub fn compress_reader_to_writer<R: Read, W: Write + Seek>(
    reader: &mut R,
    writer: &mut W,
    model_name: &str,
    seed: u32,
    block_size: usize,
    threads: usize,
    enable_preprocess: bool,
) -> VelZipResult<VelZipHeader> {
    if block_size == 0 || block_size > 16 * 1024 * 1024 {
        return Err(VelZipError::InvalidFormat(
            "block_size must be in 1..=16 MiB".to_string(),
        ));
    }
    let model_id = model_id_from_name(model_name).map_err(VelZipError::from)?;
    let start_pos = writer.stream_position()?;
    let placeholder = VelZipHeader::new_v4(model_id, 0, seed, 0, [0u8; 32], block_size as u32, 0);
    writer.write_all(&placeholder.to_vec())?;

    let n_threads = threads.max(1);
    let batch_blocks = (n_threads * 2).min(16);
    let mut hasher = crate::sha256::Sha256::new();
    let mut total_orig = 0u64;
    let mut block_idx = 0u32;

    loop {
        let mut batch: Vec<Vec<u8>> = Vec::with_capacity(batch_blocks);
        for _ in 0..batch_blocks {
            let chunk = read_chunk_exact_or_eof(reader, block_size)?;
            if chunk.is_empty() {
                break;
            }
            hasher.update(&chunk);
            total_orig += chunk.len() as u64;
            batch.push(chunk);
        }
        if batch.is_empty() {
            break;
        }

        let bcount = batch.len();
        let workers = n_threads.min(bcount);
        let base_idx = block_idx;
        let results: Vec<Result<EncodedBlockV4, String>> = if workers == 1 {
            let mut eng = VelZipEngine::new(0);
            batch
                .iter()
                .enumerate()
                .map(|(i, blk)| {
                    compress_block_v4(
                        &mut eng,
                        blk,
                        seed.wrapping_add(base_idx.wrapping_add(i as u32)),
                        enable_preprocess,
                        false,
                    )
                })
                .collect()
        } else {
            let next_i = AtomicUsize::new(0);
            let mut slots: Vec<Option<Result<EncodedBlockV4, String>>> =
                (0..bcount).map(|_| None).collect();
            let slots_mtx = std::sync::Mutex::new(&mut slots);
            thread::scope(|s| {
                let run_worker = || {
                    let mut eng = VelZipEngine::new(0);
                    loop {
                        let i = next_i.fetch_add(1, Ordering::Relaxed);
                        if i >= batch.len() {
                            break;
                        }
                        let res = compress_block_v4(
                            &mut eng,
                            &batch[i],
                            seed.wrapping_add(base_idx.wrapping_add(i as u32)),
                            enable_preprocess,
                            false,
                        );
                        slots_mtx.lock().unwrap()[i] = Some(res);
                    }
                };
                for _ in 1..workers {
                    s.spawn(run_worker);
                }
                run_worker();
            });
            slots.into_iter().map(|o| o.unwrap()).collect()
        };

        for res in results {
            let eb = res.map_err(VelZipError::from)?;
            writer.write_all(&[eb.block_flags, eb.transform_id])?;
            writer.write_all(&eb.transformed_len.to_be_bytes())?;
            writer.write_all(&(eb.payload.len() as u32).to_be_bytes())?;
            writer.write_all(&eb.payload)?;
            block_idx = block_idx
                .checked_add(1)
                .ok_or_else(|| VelZipError::LimitExceeded("block count overflow".to_string()))?;
        }
    }

    let end_pos = writer.stream_position()?;
    let final_hdr = VelZipHeader::new_v4(
        model_id,
        0,
        seed,
        total_orig,
        hasher.finalize(),
        total_orig.min(block_size as u64) as u32,
        block_idx,
    );
    writer.seek(SeekFrom::Start(start_pos))?;
    writer.write_all(&final_hdr.to_vec())?;
    writer.seek(SeekFrom::Start(end_pos))?;
    writer.flush()?;
    Ok(final_hdr)
}

pub fn decompress_reader_to_writer<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    threads: usize,
) -> VelZipResult<VelZipHeader> {
    let mut hbuf = [0u8; HEADER_SIZE_V4];
    reader.read_exact(&mut hbuf)?;
    let (header, _) = VelZipHeader::from_bytes(&hbuf).map_err(VelZipError::from)?;
    if header.model_id != MODEL_ID_STANDARD {
        return Err(VelZipError::Unsupported(format!(
            "Unsupported compression engine id {}",
            header.model_id
        )));
    }
    if header.flags != 0 {
        let mut all = Vec::from(hbuf);
        reader.read_to_end(&mut all)?;
        let (dec, hdr) = decompress_bytes_with_threads(&all, threads).map_err(VelZipError::from)?;
        writer.write_all(&dec)?;
        writer.flush()?;
        return Ok(hdr);
    }

    let mut hasher = crate::sha256::Sha256::new();
    let mut total_written = 0u64;
    let n_threads = threads.max(1);
    let batch_blocks = (n_threads * 2).min(16);
    let mut processed = 0u32;

    while processed < header.num_blocks {
        let take = ((header.num_blocks - processed) as usize).min(batch_blocks);
        let mut specs: Vec<(u8, u8, usize, Vec<u8>)> = Vec::with_capacity(take);
        for _ in 0..take {
            let mut bh = [0u8; 10];
            reader.read_exact(&mut bh)?;
            let b_flags = bh[0];
            let tr_id = bh[1];
            let tr_len = u32::from_be_bytes(bh[2..6].try_into().unwrap()) as usize;
            let comp_len = u32::from_be_bytes(bh[6..10].try_into().unwrap()) as usize;
            if comp_len > 64 * 1024 * 1024 || tr_len > 64 * 1024 * 1024 {
                return Err(VelZipError::LimitExceeded(
                    "Streaming block exceeds 64 MiB safety limit".to_string(),
                ));
            }
            let mut payload = vec![0u8; comp_len];
            reader.read_exact(&mut payload)?;
            specs.push((b_flags, tr_id, tr_len, payload));
        }

        let base_idx = processed;
        let workers = n_threads.min(specs.len());
        let decoded: Vec<Result<Vec<u8>, String>> = if workers == 1 {
            let mut eng = VelZipEngine::new(0);
            specs
                .iter()
                .enumerate()
                .map(|(i, (bf, tid, tlen, pay))| {
                    decompress_block_v4(
                        &mut eng,
                        *bf,
                        *tid,
                        *tlen,
                        pay,
                        header.seed.wrapping_add(base_idx.wrapping_add(i as u32)),
                    )
                })
                .collect()
        } else {
            let next_i = AtomicUsize::new(0);
            let mut slots: Vec<Option<Result<Vec<u8>, String>>> =
                (0..specs.len()).map(|_| None).collect();
            let slots_mtx = std::sync::Mutex::new(&mut slots);
            thread::scope(|s| {
                let run_worker = || {
                    let mut eng = VelZipEngine::new(0);
                    loop {
                        let i = next_i.fetch_add(1, Ordering::Relaxed);
                        if i >= specs.len() {
                            break;
                        }
                        let (bf, tid, tlen, ref pay) = specs[i];
                        let res = decompress_block_v4(
                            &mut eng,
                            bf,
                            tid,
                            tlen,
                            pay,
                            header.seed.wrapping_add(base_idx.wrapping_add(i as u32)),
                        );
                        slots_mtx.lock().unwrap()[i] = Some(res);
                    }
                };
                for _ in 1..workers {
                    s.spawn(run_worker);
                }
                run_worker();
            });
            slots.into_iter().map(|o| o.unwrap()).collect()
        };

        for res in decoded {
            let plain = res.map_err(VelZipError::from)?;
            hasher.update(&plain);
            writer.write_all(&plain)?;
            total_written += plain.len() as u64;
        }
        processed += take as u32;
    }

    writer.flush()?;
    let actual_digest = hasher.finalize();
    if total_written != header.original_size || actual_digest != header.sha256 {
        return Err(VelZipError::IntegrityMismatch(format!(
            "Streaming SHA-256 mismatch (expected {}, got {})",
            hex_encode(&header.sha256),
            hex_encode(&actual_digest)
        )));
    }
    Ok(header)
}

pub fn compress_file_with_options(
    input_path: &Path,
    output_path: &Path,
    model_name: &str,
    seed: u32,
    block_size: usize,
    threads: usize,
    enable_preprocess: bool,
) -> Result<CompressionStats, String> {
    if let Some(parent) = output_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create dir '{}': {}", parent.display(), e))?;
        }
    }
    let meta_len = fs::metadata(input_path)
        .map_err(|e| format!("Failed to stat '{}': {}", input_path.display(), e))?
        .len();
    let t0 = Instant::now();
    if meta_len > STREAMING_THRESHOLD_BYTES {
        let mut inp = File::open(input_path)
            .map_err(|e| format!("Failed to open '{}': {}", input_path.display(), e))?;
        let mut out = File::create(output_path)
            .map_err(|e| format!("Failed to create '{}': {}", output_path.display(), e))?;
        let header = compress_reader_to_writer(
            &mut inp,
            &mut out,
            model_name,
            seed,
            block_size,
            threads,
            enable_preprocess,
        )
        .map_err(|e| e.to_string())?;
        let elapsed = t0.elapsed().as_secs_f64();
        let orig_size = header.original_size as usize;
        let comp_size = fs::metadata(output_path).map(|m| m.len()).unwrap_or(0) as usize;
        let ratio = if orig_size > 0 {
            comp_size as f64 / orig_size as f64
        } else {
            1.0
        };
        let bpb = if orig_size > 0 {
            8.0 * comp_size as f64 / orig_size as f64
        } else {
            0.0
        };
        let used_threads = threads.max(1).min(header.num_blocks.max(1) as usize);
        return Ok(CompressionStats {
            model_name: model_name_from_id(header.model_id).to_string(),
            seed,
            original_size: orig_size,
            compressed_size: comp_size,
            ratio,
            bits_per_byte: bpb,
            elapsed_seconds: elapsed,
            sha256_hex: hex_encode(&header.sha256),
            num_blocks: header.num_blocks,
            threads_used: used_threads,
        });
    }

    let data = fs::read(input_path)
        .map_err(|e| format!("Failed to read '{}': {}", input_path.display(), e))?;
    let compressed = compress_bytes_v4(
        &data,
        model_name,
        seed,
        block_size,
        threads,
        enable_preprocess,
    )?;
    let elapsed = t0.elapsed().as_secs_f64();

    fs::write(output_path, &compressed)
        .map_err(|e| format!("Failed to write '{}': {}", output_path.display(), e))?;

    let (header, _) = VelZipHeader::from_bytes(&compressed)?;
    let orig_size = data.len();
    let comp_size = compressed.len();
    let ratio = if orig_size > 0 {
        comp_size as f64 / orig_size as f64
    } else {
        1.0
    };
    let bpb = if orig_size > 0 {
        8.0 * comp_size as f64 / orig_size as f64
    } else {
        0.0
    };
    let used_threads = threads.max(1).min(header.num_blocks.max(1) as usize);

    Ok(CompressionStats {
        model_name: model_name_from_id(header.model_id).to_string(),
        seed,
        original_size: orig_size,
        compressed_size: comp_size,
        ratio,
        bits_per_byte: bpb,
        elapsed_seconds: elapsed,
        sha256_hex: hex_encode(&header.sha256),
        num_blocks: header.num_blocks,
        threads_used: used_threads,
    })
}

pub fn decompress_file_with_threads(
    input_path: &Path,
    output_path: &Path,
    threads: usize,
) -> Result<DecompressionStats, String> {
    if let Some(parent) = output_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create dir '{}': {}", parent.display(), e))?;
        }
    }
    let comp_len = fs::metadata(input_path)
        .map_err(|e| format!("Failed to stat '{}': {}", input_path.display(), e))?
        .len();
    let t0 = Instant::now();
    if comp_len > STREAMING_THRESHOLD_BYTES {
        let mut inp = File::open(input_path)
            .map_err(|e| format!("Failed to open '{}': {}", input_path.display(), e))?;
        let mut out = File::create(output_path)
            .map_err(|e| format!("Failed to create '{}': {}", output_path.display(), e))?;
        let header =
            decompress_reader_to_writer(&mut inp, &mut out, threads).map_err(|e| e.to_string())?;
        let elapsed = t0.elapsed().as_secs_f64();
        let used_threads = threads.max(1).min(header.num_blocks.max(1) as usize);
        return Ok(DecompressionStats {
            model_name: model_name_from_id(header.model_id).to_string(),
            seed: header.seed,
            compressed_size: comp_len as usize,
            decompressed_size: header.original_size as usize,
            elapsed_seconds: elapsed,
            sha256_hex: hex_encode(&header.sha256),
            sha256_verified: true,
            num_blocks: header.num_blocks,
            threads_used: used_threads,
        });
    }

    let compressed = fs::read(input_path)
        .map_err(|e| format!("Failed to read '{}': {}", input_path.display(), e))?;
    let (decompressed, header) = decompress_bytes_with_threads(&compressed, threads)?;
    let elapsed = t0.elapsed().as_secs_f64();

    fs::write(output_path, &decompressed)
        .map_err(|e| format!("Failed to write '{}': {}", output_path.display(), e))?;

    let used_threads = threads.max(1).min(header.num_blocks.max(1) as usize);
    Ok(DecompressionStats {
        model_name: model_name_from_id(header.model_id).to_string(),
        seed: header.seed,
        compressed_size: compressed.len(),
        decompressed_size: decompressed.len(),
        elapsed_seconds: elapsed,
        sha256_hex: hex_encode(&header.sha256),
        sha256_verified: true,
        num_blocks: header.num_blocks,
        threads_used: used_threads,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::FORMAT_VERSION_V4;
    use crate::fxhash::SplitMix64;

    #[test]
    fn test_empty_and_single_byte_roundtrip() {
        for payload in [&b""[..], &b"\x00"[..], &b"\xff"[..], &b"A"[..]] {
            let comp = compress_bytes(payload, "velzip", 42).unwrap();
            let (restored, hdr) = decompress_bytes(&comp).unwrap();
            assert_eq!(restored, payload);
            assert_eq!(hdr.sha256, sha256(payload));
        }
    }

    #[test]
    fn test_random_and_repetitive_roundtrip() {
        let mut rng = SplitMix64::new(777);
        let random_data: Vec<u8> = (0..1024).map(|_| (rng.next_u64() & 0xFF) as u8).collect();
        let rep_data: Vec<u8> =
            b"VelZip deterministic lossless compression verification stream! ".repeat(64);

        for payload in [&random_data[..], &rep_data[..]] {
            let comp = compress_bytes(payload, "velzip", 99).unwrap();
            let (restored, hdr) = decompress_bytes(&comp).unwrap();
            assert_eq!(restored, payload);
            assert_eq!(hdr.sha256, sha256(payload));
        }
    }

    #[test]
    fn test_strict_determinism() {
        let payload = b"Deterministic lossless compression across repeated runs.\n".repeat(32);
        let a = compress_bytes(&payload, "velzip", 2026).unwrap();
        let b = compress_bytes(&payload, "velzip", 2026).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn test_multicore_parallel_blocks_bit_exact_determinism() {
        let payload: Vec<u8> =
            b"Parallel multi-block deterministic compression test line 0123456789!\n".repeat(120);
        let single_t = compress_bytes_with_options(&payload, "velzip", 42, 2048, 1).unwrap();
        let multi_t = compress_bytes_with_options(&payload, "velzip", 42, 2048, 4).unwrap();
        assert_eq!(single_t, multi_t);

        let (dec_1, hdr) = decompress_bytes_with_threads(&multi_t, 1).unwrap();
        let (dec_4, _) = decompress_bytes_with_threads(&multi_t, 4).unwrap();
        assert_eq!(hdr.version, FORMAT_VERSION_V4);
        assert_eq!(hdr.num_blocks, 5);
        assert_eq!(dec_1, payload);
        assert_eq!(dec_4, payload);
    }

    #[test]
    fn test_corrupted_bitstream_detected() {
        let payload = b"Integrity check must detect single-bit payload corruption.".repeat(24);
        let mut comp = compress_bytes(&payload, "velzip", 42).unwrap();
        let last = comp.len() - 1;
        comp[last] ^= 0x80;
        assert!(decompress_bytes(&comp).is_err());
    }

    #[test]
    fn test_streaming_reader_writer_roundtrip() {
        let payload = b"Streaming bounded-memory v4 block roundtrip line 0123456789!\n".repeat(400);
        let mut reader = std::io::Cursor::new(&payload);
        let mut comp_buf = std::io::Cursor::new(Vec::new());
        let hdr =
            compress_reader_to_writer(&mut reader, &mut comp_buf, "velzip", 42, 4096, 2, true)
                .unwrap();
        assert_eq!(hdr.original_size, payload.len() as u64);
        assert!(hdr.num_blocks >= 5);

        let mut comp_reader = std::io::Cursor::new(comp_buf.into_inner());
        let mut restored = Vec::new();
        let dec_hdr = decompress_reader_to_writer(&mut comp_reader, &mut restored, 2).unwrap();
        assert_eq!(dec_hdr.sha256, hdr.sha256);
        assert_eq!(restored, payload);
    }

    #[test]
    fn test_internal_adversarial_codecs_and_mutation_fuzzer() {
        let mut inner = Vec::new();
        inner.extend_from_slice(crate::container::CONTAINER_MAGIC);
        inner.extend_from_slice(&22u64.to_le_bytes());
        inner.push(1);
        inner.push(0);
        inner.extend_from_slice(&0u64.to_le_bytes());

        for _ in 0..8 {
            let mut st = vec![5, 0, 0, 0];
            let mut len = inner.len();
            while len >= 0x80 {
                st.push(((len & 0x7F) as u8) | 0x80);
                len >>= 7;
            }
            st.push(len as u8);
            st.extend_from_slice(&[0, 0, 0]);
            let mut body = vec![1, 0];
            body.extend_from_slice(&0u64.to_le_bytes());
            body.push(1);
            body.push(st.len() as u8);
            body.extend_from_slice(&st);
            body.push(0);
            let mut il = inner.len();
            while il >= 0x80 {
                body.push(((il & 0x7F) as u8) | 0x80);
                il >>= 7;
            }
            body.push(il as u8);
            body.extend_from_slice(&inner);
            body.push(0);
            let total = (12 + body.len()) as u64;
            let mut outer = Vec::with_capacity(total as usize);
            outer.extend_from_slice(crate::container::CONTAINER_MAGIC);
            outer.extend_from_slice(&total.to_le_bytes());
            outer.extend_from_slice(&body);
            inner = outer;
        }
        assert!(crate::container::reconstruct_container_mt(&inner, 1).is_err());

        let mut lrm_bad = Vec::new();
        lrm_bad.extend_from_slice(crate::lrm::LRM_MAGIC);
        lrm_bad.push(2);
        lrm_bad.extend_from_slice(&u64::MAX.to_le_bytes());
        lrm_bad.extend_from_slice(&[0u8; 16]);
        assert!(crate::lrm::lrm_decode(&lrm_bad).is_err());

        let mut scratch = crate::models::bwt::BwtScratch::new();
        let mut out = Vec::new();
        assert!(crate::models::bwt::lzp8_decode(
            &[0, 1, 2, 3, 4, 5, 6, 7, 99, 255, 0],
            99,
            64,
            &mut scratch,
            &mut out
        )
        .is_err());
        assert!(crate::models::bwt::bwt_inverse(&[1, 2, 3, 4], 0, &mut scratch, &mut out).is_err());
        assert!(crate::preflate::reconstruct_deflate(
            b"A",
            &[0, 0, 0, 1, 2, 1, 8, 0, 0, 0, 0, 0, 0, 0, 0]
        )
        .is_err());

        let mut gguf = Vec::new();
        gguf.extend_from_slice(crate::container::CONTAINER_MAGIC);
        gguf.extend_from_slice(&0u64.to_le_bytes());
        gguf.push(crate::tensor_codec::KIND_GGUF);
        gguf.push(0);
        gguf.extend_from_slice(&16u64.to_le_bytes());
        gguf.extend_from_slice(&[0, 5, 1, 8, 7, 0, 0, 0, 0]);
        let glen = gguf.len() as u64;
        gguf[4..12].copy_from_slice(&glen.to_le_bytes());
        assert!(crate::tensor_codec::reconstruct_gguf(&gguf).is_err());

        let mut pcm = Vec::new();
        pcm.extend_from_slice(crate::container::CONTAINER_MAGIC);
        pcm.extend_from_slice(&0u64.to_le_bytes());
        pcm.push(crate::audio_pcm::KIND_AUDIO_PCM);
        pcm.push(0);
        pcm.extend_from_slice(&16u64.to_le_bytes());
        pcm.extend_from_slice(&[4, 0, 0, 0, 0]);
        let plen = pcm.len() as u64;
        pcm[4..12].copy_from_slice(&plen.to_le_bytes());
        assert!(crate::audio_pcm::reconstruct_audio_pcm(&pcm).is_err());

        let seed_payload =
            b"Fuzz seed payload with JSON {\"a\":1,\"b\":\"text\"} 12345!\n".repeat(40);
        let valid_v4 = compress_bytes(&seed_payload, "velzip", 42).unwrap();
        let mut rng = SplitMix64::new(0xF022_2026);
        for iter in 0..2000usize {
            let mut mutated = valid_v4.clone();
            let mode = (rng.next_u64() % 4) as usize;
            match mode {
                0 => {
                    let pos = (rng.next_u64() as usize) % mutated.len();
                    mutated[pos] ^= ((rng.next_u64() & 0xFF) as u8).max(1);
                }
                1 => {
                    let trunc = (rng.next_u64() as usize) % mutated.len();
                    mutated.truncate(trunc);
                }
                2 => {
                    let n = 1 + ((rng.next_u64() as usize) % 64);
                    mutated = (0..n).map(|_| (rng.next_u64() & 0xFF) as u8).collect();
                }
                _ => {
                    for _ in 0..4 {
                        let pos = (rng.next_u64() as usize) % mutated.len();
                        mutated[pos] = (rng.next_u64() & 0xFF) as u8;
                    }
                }
            }
            let _ = decompress_bytes_with_threads(&mutated, 1);
            if iter % 4 == 0 {
                let _ = crate::container::reconstruct_container_mt(&mutated, 1);
                let _ = crate::lrm::lrm_decode(&mutated);
            }
        }
    }
}

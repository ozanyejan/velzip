use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::thread;

use crate::audio_pcm::{
    reconstruct_audio_pcm, try_scan_aiff, try_scan_au, try_scan_wav, KIND_AUDIO_PCM,
};
use crate::exec_codec::{
    reconstruct_section_blob_depth, try_scan_dex, try_scan_elf, try_scan_java_class,
    try_scan_macho64, try_scan_pe, try_scan_pe_mt, try_scan_tar, try_scan_wasm, KIND_CLASS,
    KIND_DEX, KIND_EXE_SECTIONS, KIND_TAR, KIND_WASM,
};
use crate::image2d::{
    reconstruct_image2d, reconstruct_png_v2, try_scan_bmp, try_scan_png_v2, try_scan_pnm,
    try_scan_tga, try_scan_tiff, KIND_IMAGE2D, KIND_PNG_V2,
};
use crate::jpeg_codec::{reconstruct_jpeg, try_scan_jpeg, KIND_JPEG};
use crate::mesh_db_codec::{
    reconstruct_glb, reconstruct_obj, reconstruct_pcap, reconstruct_record_table,
    reconstruct_sqlite, try_scan_dbf, try_scan_glb, try_scan_las, try_scan_obj, try_scan_pcap,
    try_scan_ply, try_scan_sqlite, KIND_DBF, KIND_GLB, KIND_LAS, KIND_OBJ, KIND_PCAP, KIND_PLY,
    KIND_SQLITE,
};
use crate::preflate::{
    crc32, preflate_deflate, preflate_zlib, reconstruct_deflate, reconstruct_zlib,
};
use crate::tensor_codec::{
    reconstruct_fits, reconstruct_gguf, reconstruct_npy, reconstruct_safetensors, try_scan_fits,
    try_scan_gguf, try_scan_npy, try_scan_safetensors, KIND_FITS, KIND_GGUF, KIND_NPY,
    KIND_SAFETENSORS,
};

pub const CONTAINER_MAGIC: &[u8; 4] = b"VZPF";

const KIND_ZIP: u8 = 1;
const KIND_PDF: u8 = 2;
const KIND_PNG: u8 = 3;
const KIND_GZIP: u8 = 4;
const KIND_WOFF: u8 = 5;
const KIND_STL: u8 = 6;
const KIND_STL_V2: u8 = 7;

const SPAN_DEFLATE: u8 = 1;
const SPAN_ZLIB: u8 = 2;
const SPAN_STORED: u8 = 3;
const SPAN_PNG_IDAT: u8 = 4;
const SPAN_RECURSIVE_BLOB: u8 = 5;

#[inline]
fn write_varint(out: &mut Vec<u8>, mut v: usize) {
    while v >= 0x80 {
        out.push(((v & 0x7F) as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

#[inline]
fn read_varint(data: &[u8], pos: &mut usize) -> Result<usize, String> {
    let mut res = 0usize;
    let mut shift = 0u32;
    loop {
        if *pos >= data.len() {
            return Err("Container varint EOF".into());
        }
        let b = data[*pos];
        *pos += 1;
        res |= ((b & 0x7F) as usize) << shift;
        if (b & 0x80) == 0 {
            return Ok(res);
        }
        shift += 7;
        if shift > 56 {
            return Err("Container varint overflow".into());
        }
    }
}

struct ExtractedSpan {
    orig_offset: usize,
    orig_len: usize,
    span_kind: u8,
    group_id: u8,
    raw_bytes: Vec<u8>,
    meta_bytes: Vec<u8>,
    aux_bytes: Vec<u8>,
}

fn inner_ext_group(name: &[u8]) -> u8 {
    let dot = name.iter().rposition(|&b| b == b'.');
    let ext = match dot {
        Some(i) => &name[i + 1..],
        None => b"",
    };
    let mut low = [0u8; 8];
    let n = ext.len().min(8);
    for i in 0..n {
        low[i] = ext[i].to_ascii_lowercase();
    }
    match &low[..n] {
        b"xml" | b"rels" | b"svg" | b"html" | b"xhtml" | b"htm" => 1,
        b"json" | b"txt" | b"md" | b"csv" | b"css" | b"js" | b"mf" | b"sf" => 2,
        b"dex" | b"class" => 3,
        b"arsc" => 4,
        b"so" | b"dll" | b"exe" => 5,
        b"png" => 6,
        _ => 7,
    }
}

fn build_container_blob(
    container_kind: u8,
    orig: &[u8],
    mut spans: Vec<ExtractedSpan>,
) -> Option<Vec<u8>> {
    if spans.is_empty() {
        return None;
    }
    spans.sort_by_key(|s| s.orig_offset);

    let mut cursor = 0usize;
    let mut skeleton = Vec::new();
    for s in &spans {
        if s.orig_offset < cursor || s.orig_offset + s.orig_len > orig.len() {
            return None;
        }
        skeleton.extend_from_slice(&orig[cursor..s.orig_offset]);
        cursor = s.orig_offset + s.orig_len;
    }
    skeleton.extend_from_slice(&orig[cursor..]);

    let mut order: Vec<usize> = (0..spans.len()).collect();
    order.sort_by_key(|&i| (spans[i].group_id, spans[i].orig_offset));

    let mut unpacked_grouped = Vec::new();
    let mut meta_concat = Vec::new();
    let mut span_table = Vec::new();

    let mut raw_offs = vec![0usize; spans.len()];
    let mut meta_offs = vec![0usize; spans.len()];
    for &idx in &order {
        raw_offs[idx] = unpacked_grouped.len();
        unpacked_grouped.extend_from_slice(&spans[idx].raw_bytes);
        meta_offs[idx] = meta_concat.len();
        meta_concat.extend_from_slice(&spans[idx].meta_bytes);
    }

    for (idx, s) in spans.iter().enumerate() {
        span_table.push(s.span_kind);
        write_varint(&mut span_table, s.orig_offset);
        write_varint(&mut span_table, s.orig_len);
        write_varint(&mut span_table, raw_offs[idx]);
        write_varint(&mut span_table, s.raw_bytes.len());
        write_varint(&mut span_table, meta_offs[idx]);
        write_varint(&mut span_table, s.meta_bytes.len());
        write_varint(&mut span_table, s.aux_bytes.len());
        span_table.extend_from_slice(&s.aux_bytes);
    }

    let mut body = Vec::with_capacity(
        32 + span_table.len() + skeleton.len() + unpacked_grouped.len() + meta_concat.len(),
    );
    body.push(container_kind);
    body.push(0u8);
    body.extend_from_slice(&(orig.len() as u64).to_le_bytes());
    write_varint(&mut body, spans.len());
    write_varint(&mut body, span_table.len());
    body.extend_from_slice(&span_table);
    write_varint(&mut body, skeleton.len());
    body.extend_from_slice(&skeleton);
    write_varint(&mut body, unpacked_grouped.len());
    body.extend_from_slice(&unpacked_grouped);
    write_varint(&mut body, meta_concat.len());
    body.extend_from_slice(&meta_concat);

    let total_len = (12 + body.len()) as u64;
    let mut blob = Vec::with_capacity(total_len as usize);
    blob.extend_from_slice(CONTAINER_MAGIC);
    blob.extend_from_slice(&total_len.to_le_bytes());
    blob.extend_from_slice(&body);
    Some(blob)
}

const MAX_CONTAINER_DEPTH: usize = 4;

#[cfg(test)]
pub fn reconstruct_container(blob: &[u8]) -> Result<Vec<u8>, String> {
    reconstruct_container_mt(blob, 1)
}

pub fn reconstruct_container_mt(blob: &[u8], threads: usize) -> Result<Vec<u8>, String> {
    reconstruct_container_mt_depth(blob, threads, 0)
}

pub(crate) fn reconstruct_container_mt_depth(
    blob: &[u8],
    threads: usize,
    depth: usize,
) -> Result<Vec<u8>, String> {
    if depth > MAX_CONTAINER_DEPTH {
        return Err("VZPF recursion depth limit exceeded".into());
    }
    if blob.len() < 22 || &blob[0..4] != CONTAINER_MAGIC {
        return Err("Invalid VZPF container magic".into());
    }
    let total_len_u64 = u64::from_le_bytes(blob[4..12].try_into().unwrap());
    let total_len = usize::try_from(total_len_u64).map_err(|_| "VZPF length overflow")?;
    if total_len != blob.len() {
        return Err(format!(
            "VZPF container length mismatch: hdr {} vs slice {}",
            total_len,
            blob.len()
        ));
    }
    let kind = blob[12];
    match kind {
        KIND_STL => return reconstruct_stl_mesh(blob),
        KIND_STL_V2 => return reconstruct_stl_mesh_v2(blob),
        KIND_SAFETENSORS => return reconstruct_safetensors(blob),
        KIND_NPY => return reconstruct_npy(blob),
        KIND_GGUF => return reconstruct_gguf(blob),
        KIND_FITS => return reconstruct_fits(blob),
        KIND_EXE_SECTIONS | KIND_DEX | KIND_WASM | KIND_CLASS | KIND_TAR => {
            return reconstruct_section_blob_depth(blob, depth);
        }
        KIND_IMAGE2D => return reconstruct_image2d(blob),
        KIND_PNG_V2 => return reconstruct_png_v2(blob),
        KIND_AUDIO_PCM => return reconstruct_audio_pcm(blob),
        KIND_OBJ => return reconstruct_obj(blob),
        KIND_PLY | KIND_LAS | KIND_DBF => return reconstruct_record_table(blob),
        KIND_GLB => return reconstruct_glb(blob),
        KIND_SQLITE => return reconstruct_sqlite(blob),
        KIND_PCAP => return reconstruct_pcap(blob),
        KIND_JPEG => return reconstruct_jpeg(blob),
        KIND_ZIP | KIND_GZIP | KIND_PNG | KIND_PDF | KIND_WOFF => {}
        other => return Err(format!("Unknown VZPF container kind {}", other)),
    }
    let _flags = blob[13];
    let orig_len_u64 = u64::from_le_bytes(blob[14..22].try_into().unwrap());
    let orig_len = usize::try_from(orig_len_u64).map_err(|_| "VZPF orig_len overflow")?;
    let mut pos = 22usize;

    let num_spans = read_varint(blob, &mut pos)?;
    let st_len = read_varint(blob, &mut pos)?;
    if pos.checked_add(st_len).map_or(true, |e| e > blob.len()) {
        return Err("Truncated VZPF span table".into());
    }
    let st_slice = &blob[pos..pos + st_len];
    pos += st_len;

    let skel_len = read_varint(blob, &mut pos)?;
    if pos.checked_add(skel_len).map_or(true, |e| e > blob.len()) {
        return Err("Truncated VZPF skeleton".into());
    }
    let skeleton = &blob[pos..pos + skel_len];
    pos += skel_len;

    let unp_len = read_varint(blob, &mut pos)?;
    if pos.checked_add(unp_len).map_or(true, |e| e > blob.len()) {
        return Err("Truncated VZPF unpacked payload".into());
    }
    let unpacked = &blob[pos..pos + unp_len];
    pos += unp_len;

    let meta_len = read_varint(blob, &mut pos)?;
    if pos.checked_add(meta_len).map_or(true, |e| e > blob.len()) {
        return Err("Truncated VZPF meta".into());
    }
    let meta_buf = &blob[pos..pos + meta_len];

    struct SpanSpec<'a> {
        span_kind: u8,
        orig_offset: usize,
        span_orig_len: usize,
        raw_slice: &'a [u8],
        meta_slice: &'a [u8],
        aux: &'a [u8],
    }

    let mut specs = Vec::with_capacity(num_spans.min(st_slice.len()));
    let mut sp = 0usize;
    let mut heavy_spans = 0usize;
    for _ in 0..num_spans {
        if sp >= st_slice.len() {
            return Err("Truncated span entry".into());
        }
        let span_kind = st_slice[sp];
        sp += 1;
        let orig_offset = read_varint(st_slice, &mut sp)?;
        let span_orig_len = read_varint(st_slice, &mut sp)?;
        let raw_off = read_varint(st_slice, &mut sp)?;
        let raw_len = read_varint(st_slice, &mut sp)?;
        let meta_off = read_varint(st_slice, &mut sp)?;
        let m_len = read_varint(st_slice, &mut sp)?;
        let aux_len = read_varint(st_slice, &mut sp)?;
        if sp.checked_add(aux_len).map_or(true, |e| e > st_slice.len()) {
            return Err("Truncated span aux".into());
        }
        let aux = &st_slice[sp..sp + aux_len];
        sp += aux_len;
        if raw_off
            .checked_add(raw_len)
            .map_or(true, |e| e > unpacked.len())
            || meta_off
                .checked_add(m_len)
                .map_or(true, |e| e > meta_buf.len())
        {
            return Err("Span payload bounds overflow".into());
        }
        if span_kind != SPAN_STORED {
            heavy_spans += 1;
        }
        specs.push(SpanSpec {
            span_kind,
            orig_offset,
            span_orig_len,
            raw_slice: &unpacked[raw_off..raw_off + raw_len],
            meta_slice: &meta_buf[meta_off..meta_off + m_len],
            aux,
        });
    }

    let rebuild_one = |s: &SpanSpec| -> Result<Vec<u8>, String> {
        match s.span_kind {
            SPAN_DEFLATE => {
                let rec = reconstruct_deflate(s.raw_slice, s.meta_slice)?;
                if rec.len() != s.span_orig_len {
                    return Err("Reconstructed Deflate length mismatch".into());
                }
                Ok(rec)
            }
            SPAN_ZLIB => {
                let rec = reconstruct_zlib(s.raw_slice, s.meta_slice)?;
                if rec.len() != s.span_orig_len {
                    return Err("Reconstructed Zlib length mismatch".into());
                }
                Ok(rec)
            }
            SPAN_STORED => {
                if s.raw_slice.len() != s.span_orig_len {
                    return Err("Stored span length mismatch".into());
                }
                Ok(s.raw_slice.to_vec())
            }
            SPAN_PNG_IDAT => {
                let zlib = reconstruct_zlib(s.raw_slice, s.meta_slice)?;
                let mut ap = 0usize;
                let n_chunks = read_varint(s.aux, &mut ap)?;
                let mut zpos = 0usize;
                let mut chunk_out =
                    Vec::with_capacity(s.span_orig_len.min(zlib.len().saturating_mul(2).max(4096)));
                for _ in 0..n_chunks {
                    let clen = read_varint(s.aux, &mut ap)?;
                    if zpos.checked_add(clen).map_or(true, |e| e > zlib.len()) {
                        return Err("PNG IDAT reassembly overflow".into());
                    }
                    chunk_out.extend_from_slice(&(clen as u32).to_be_bytes());
                    chunk_out.extend_from_slice(b"IDAT");
                    let payload = &zlib[zpos..zpos + clen];
                    chunk_out.extend_from_slice(payload);
                    let mut crc_in = Vec::with_capacity(4 + clen);
                    crc_in.extend_from_slice(b"IDAT");
                    crc_in.extend_from_slice(payload);
                    chunk_out.extend_from_slice(&crc32(&crc_in).to_be_bytes());
                    zpos += clen;
                }
                if zpos != zlib.len() {
                    return Err("PNG IDAT zlib length mismatch".into());
                }
                Ok(chunk_out)
            }
            SPAN_RECURSIVE_BLOB => {
                let rec = reconstruct_container_mt_depth(s.raw_slice, 1, depth + 1)?;
                if rec.len() != s.span_orig_len {
                    return Err("Recursive container length mismatch".into());
                }
                Ok(rec)
            }
            other => Err(format!("Unknown VZPF span kind {}", other)),
        }
    };

    let n_threads = threads.max(1).min(heavy_spans.max(1));
    let rebuilt: Vec<Result<Vec<u8>, String>> =
        if n_threads <= 1 || heavy_spans < 2 || orig_len < 32768 {
            specs.iter().map(rebuild_one).collect()
        } else {
            let next_idx = AtomicUsize::new(0);
            let mut slots: Vec<Option<Result<Vec<u8>, String>>> =
                (0..specs.len()).map(|_| None).collect();
            let slots_mtx = Mutex::new(&mut slots);
            thread::scope(|sc| {
                let worker = || loop {
                    let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                    if idx >= specs.len() {
                        break;
                    }
                    let res = rebuild_one(&specs[idx]);
                    slots_mtx.lock().unwrap()[idx] = Some(res);
                };
                for _ in 1..n_threads {
                    sc.spawn(worker);
                }
                worker();
            });
            slots.into_iter().map(|o| o.unwrap()).collect()
        };

    let mut out = Vec::with_capacity(orig_len.min(blob.len().saturating_mul(4).max(65536)));
    let mut skel_cursor = 0usize;
    let mut orig_cursor = 0usize;
    for (s, rec_res) in specs.iter().zip(rebuilt) {
        if s.orig_offset < orig_cursor {
            return Err("Overlapping span offset".into());
        }
        let gap = s.orig_offset - orig_cursor;
        if skel_cursor
            .checked_add(gap)
            .map_or(true, |e| e > skeleton.len())
        {
            return Err("Skeleton underflow".into());
        }
        out.extend_from_slice(&skeleton[skel_cursor..skel_cursor + gap]);
        skel_cursor += gap;
        orig_cursor = s.orig_offset;

        let rec = rec_res?;
        out.extend_from_slice(&rec);
        orig_cursor = orig_cursor
            .checked_add(s.span_orig_len)
            .ok_or("VZPF orig cursor overflow")?;
    }

    out.extend_from_slice(&skeleton[skel_cursor..]);
    if out.len() != orig_len {
        return Err(format!(
            "VZPF reconstructed file length mismatch: expected {}, got {}",
            orig_len,
            out.len()
        ));
    }
    Ok(out)
}

pub fn try_scan_zip_slice(data: &[u8], threads: usize) -> Option<Vec<u8>> {
    try_scan_zip(data, true, threads)
}

fn try_scan_zip(data: &[u8], allow_recursive: bool, threads: usize) -> Option<Vec<u8>> {
    if data.len() < 22 || &data[0..2] != b"PK" {
        return None;
    }

    let search_start = data.len().saturating_sub(65557);
    let mut eocd_pos = None;
    for i in (search_start..=data.len() - 22).rev() {
        if &data[i..i + 4] == b"PK\x05\x06" {
            let comment_len = u16::from_le_bytes([data[i + 20], data[i + 21]]) as usize;
            if i + 22 + comment_len == data.len() {
                eocd_pos = Some(i);
                break;
            }
        }
    }
    let eocd = eocd_pos?;
    let mut cd_entries = u16::from_le_bytes([data[eocd + 10], data[eocd + 11]]) as usize;
    let mut cd_size = u32::from_le_bytes(data[eocd + 12..eocd + 16].try_into().ok()?) as usize;
    let mut cd_off = u32::from_le_bytes(data[eocd + 16..eocd + 20].try_into().ok()?) as usize;

    if eocd >= 20 && &data[eocd - 20..eocd - 16] == b"PK\x06\x07" {
        let z64_off = u64::from_le_bytes(data[eocd - 12..eocd - 4].try_into().ok()?) as usize;
        if z64_off + 56 <= data.len() && &data[z64_off..z64_off + 4] == b"PK\x06\x06" {
            cd_entries =
                u64::from_le_bytes(data[z64_off + 32..z64_off + 40].try_into().ok()?) as usize;
            cd_size =
                u64::from_le_bytes(data[z64_off + 40..z64_off + 48].try_into().ok()?) as usize;
            cd_off = u64::from_le_bytes(data[z64_off + 48..z64_off + 56].try_into().ok()?) as usize;
        }
    }
    if cd_off + cd_size > data.len() {
        return None;
    }

    struct ZipTask {
        data_start: usize,
        c_len: usize,
        uncomp_sz: u64,
        entry_crc: u32,
        method: u16,
        gid: u8,
    }

    let mut tasks: Vec<ZipTask> = Vec::with_capacity(cd_entries);
    let mut pos = cd_off;
    let cd_end = cd_off + cd_size;

    for _ in 0..cd_entries {
        if pos + 46 > cd_end || &data[pos..pos + 4] != b"PK\x01\x02" {
            break;
        }
        let gp_flags = u16::from_le_bytes([data[pos + 8], data[pos + 9]]);
        let method = u16::from_le_bytes([data[pos + 10], data[pos + 11]]);
        let entry_crc = u32::from_le_bytes(data[pos + 16..pos + 20].try_into().ok()?);
        let mut comp_sz = u32::from_le_bytes(data[pos + 20..pos + 24].try_into().ok()?) as u64;
        let mut uncomp_sz = u32::from_le_bytes(data[pos + 24..pos + 28].try_into().ok()?) as u64;
        let fname_len = u16::from_le_bytes([data[pos + 28], data[pos + 29]]) as usize;
        let extra_len = u16::from_le_bytes([data[pos + 30], data[pos + 31]]) as usize;
        let comm_len = u16::from_le_bytes([data[pos + 32], data[pos + 33]]) as usize;
        let mut lfh_off = u32::from_le_bytes(data[pos + 42..pos + 46].try_into().ok()?) as u64;

        let next_pos = pos + 46 + fname_len + extra_len + comm_len;
        if next_pos > cd_end {
            break;
        }
        let fname = &data[pos + 46..pos + 46 + fname_len];
        if comp_sz == 0xFFFF_FFFF || uncomp_sz == 0xFFFF_FFFF || lfh_off == 0xFFFF_FFFF {
            let extra = &data[pos + 46 + fname_len..pos + 46 + fname_len + extra_len];
            let mut ep = 0usize;
            while ep + 4 <= extra.len() {
                let tag = u16::from_le_bytes([extra[ep], extra[ep + 1]]);
                let sz = u16::from_le_bytes([extra[ep + 2], extra[ep + 3]]) as usize;
                ep += 4;
                if ep + sz > extra.len() {
                    break;
                }
                if tag == 0x0001 {
                    let mut zp = ep;
                    if uncomp_sz == 0xFFFF_FFFF && zp + 8 <= ep + sz {
                        uncomp_sz = u64::from_le_bytes(extra[zp..zp + 8].try_into().unwrap());
                        zp += 8;
                    }
                    if comp_sz == 0xFFFF_FFFF && zp + 8 <= ep + sz {
                        comp_sz = u64::from_le_bytes(extra[zp..zp + 8].try_into().unwrap());
                        zp += 8;
                    }
                    if lfh_off == 0xFFFF_FFFF && zp + 8 <= ep + sz {
                        lfh_off = u64::from_le_bytes(extra[zp..zp + 8].try_into().unwrap());
                    }
                    break;
                }
                ep += sz;
            }
        }
        pos = next_pos;

        if (gp_flags & 1) != 0 {
            continue;
        }
        let lfh = lfh_off as usize;
        if lfh + 30 > data.len() || &data[lfh..lfh + 4] != b"PK\x03\x04" {
            continue;
        }
        let l_fn = u16::from_le_bytes([data[lfh + 26], data[lfh + 27]]) as usize;
        let l_ex = u16::from_le_bytes([data[lfh + 28], data[lfh + 29]]) as usize;
        let data_start = lfh + 30 + l_fn + l_ex;
        let c_len = comp_sz as usize;
        if data_start + c_len > data.len() {
            continue;
        }
        let gid = inner_ext_group(fname);
        if (method == 8 && c_len >= 64) || (method == 0 && c_len >= 256) {
            tasks.push(ZipTask {
                data_start,
                c_len,
                uncomp_sz,
                entry_crc,
                method,
                gid,
            });
        }
    }

    if tasks.is_empty() {
        return None;
    }

    let process_task = |t: &ZipTask| -> Option<ExtractedSpan> {
        let payload = &data[t.data_start..t.data_start + t.c_len];
        if t.method == 8 {
            if let Ok(pr) = preflate_deflate(payload, t.uncomp_sz as usize) {
                if pr.consumed == t.c_len
                    && pr.raw.len() as u64 == t.uncomp_sz
                    && crc32(&pr.raw) == t.entry_crc
                {
                    return Some(ExtractedSpan {
                        orig_offset: t.data_start,
                        orig_len: t.c_len,
                        span_kind: SPAN_DEFLATE,
                        group_id: t.gid,
                        raw_bytes: pr.raw,
                        meta_bytes: pr.meta,
                        aux_bytes: Vec::new(),
                    });
                }
            }
        } else if t.method == 0 {
            if allow_recursive && payload.len() >= 64 {
                let rec_opt = match payload[0] {
                    0x89 if payload.len() >= 8 && &payload[0..8] == b"\x89PNG\r\n\x1a\n" => {
                        try_scan_png_v2(payload).or_else(|| try_scan_png(payload))
                    }
                    0xFF if payload[1] == 0xD8 => try_scan_jpeg(payload),
                    0x64 if &payload[0..4] == b"dex\n" => try_scan_dex(payload),
                    0x7F if &payload[0..4] == b"\x7FELF" => try_scan_elf(payload),
                    0x4D if &payload[0..2] == b"MZ" => try_scan_pe(payload),
                    0xCA if &payload[0..4] == b"\xCA\xFE\xBA\xBE" => try_scan_java_class(payload),
                    0x93 if payload.len() >= 6 && &payload[0..6] == b"\x93NUMPY" => {
                        try_scan_npy(payload)
                    }
                    0x42 if &payload[0..2] == b"BM" => try_scan_bmp(payload),
                    0x52 if payload.len() >= 12
                        && &payload[0..4] == b"RIFF"
                        && &payload[8..12] == b"WAVE" =>
                    {
                        try_scan_wav(payload)
                    }
                    _ => None,
                };
                if let Some(rec_blob) = rec_opt {
                    return Some(ExtractedSpan {
                        orig_offset: t.data_start,
                        orig_len: t.c_len,
                        span_kind: SPAN_RECURSIVE_BLOB,
                        group_id: t.gid,
                        raw_bytes: rec_blob,
                        meta_bytes: Vec::new(),
                        aux_bytes: Vec::new(),
                    });
                }
            }

            if t.gid <= 5 || (t.gid == 7 && payload.len() >= 4096) {
                return Some(ExtractedSpan {
                    orig_offset: t.data_start,
                    orig_len: t.c_len,
                    span_kind: SPAN_STORED,
                    group_id: t.gid,
                    raw_bytes: payload.to_vec(),
                    meta_bytes: Vec::new(),
                    aux_bytes: Vec::new(),
                });
            }
        }
        None
    };

    let n_threads = threads.max(1).min(tasks.len());
    let spans: Vec<ExtractedSpan> = if n_threads <= 1 || tasks.len() < 4 || data.len() < 32768 {
        tasks.iter().filter_map(process_task).collect()
    } else {
        let next_idx = AtomicUsize::new(0);
        let mut results: Vec<Option<ExtractedSpan>> = (0..tasks.len()).map(|_| None).collect();
        let res_mtx = Mutex::new(&mut results);
        thread::scope(|sc| {
            let worker = || loop {
                let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                if idx >= tasks.len() {
                    break;
                }
                let sp = process_task(&tasks[idx]);
                if sp.is_some() {
                    res_mtx.lock().unwrap()[idx] = sp;
                }
            };
            for _ in 1..n_threads {
                sc.spawn(worker);
            }
            worker();
        });
        results.into_iter().flatten().collect()
    };

    if spans.is_empty() {
        return None;
    }
    build_container_blob(KIND_ZIP, data, spans)
}

fn try_scan_pdf(data: &[u8], threads: usize) -> Option<Vec<u8>> {
    let head = &data[..data.len().min(1024)];
    if !head.windows(5).any(|w| w == b"%PDF-") {
        return None;
    }

    let mut starts: Vec<(usize, u8)> = Vec::new();
    let mut i = 0usize;
    let n = data.len();
    const BROADCAST_S: u64 = 0x7373_7373_7373_7373;
    const LO_ONES: u64 = 0x0101_0101_0101_0101;
    const HI_BITS: u64 = 0x8080_8080_8080_8080;

    while i + 14 < n {
        if i + 22 < n {
            let w = u64::from_le_bytes(data[i..i + 8].try_into().unwrap());
            let x = w ^ BROADCAST_S;
            let has_s = (x.wrapping_sub(LO_ONES)) & !x & HI_BITS;
            if has_s == 0 {
                i += 8;
                continue;
            }
            i += (has_s.trailing_zeros() >> 3) as usize;
            if i + 14 >= n {
                break;
            }
        }
        if data[i] == b's' && data[i + 5] == b'm' && &data[i..i + 6] == b"stream" {
            let is_endstream = i >= 3 && &data[i - 3..i] == b"end";
            if !is_endstream {
                let s_start = if data[i + 6] == b'\r' && i + 7 < n && data[i + 7] == b'\n' {
                    Some(i + 8)
                } else if data[i + 6] == b'\n' {
                    Some(i + 7)
                } else {
                    None
                };
                if let Some(st) = s_start {
                    if st + 8 < n {
                        let b0 = data[st];
                        let b1 = data[st + 1];
                        if (b0 & 0x0F) == 8
                            && (b0 >> 4) <= 7
                            && (b1 & 0x20) == 0
                            && ((((b0 as u16) << 8) | (b1 as u16)) % 31) == 0
                        {
                            starts.push((st, 0));
                            i = st + 2;
                            continue;
                        } else if b0 == 0xFF && b1 == 0xD8 {
                            starts.push((st, 1));
                            i = st + 2;
                            continue;
                        }
                    }
                }
            }
        }
        i += 1;
    }
    if starts.is_empty() {
        return None;
    }

    let process_st = |(st, kind): (usize, u8)| -> Option<ExtractedSpan> {
        if kind == 1 {
            let max_end = (st + 16 * 1024 * 1024).min(n);
            let sub = &data[st..max_end];

            let mut j_end = None;
            let mut k = 2usize;
            while k + 10 < sub.len() {
                if sub[k] == 0xFF && sub[k + 1] == 0xD9 {
                    let after = k + 2;
                    if sub[after..].starts_with(b"endstream")
                        || sub[after..].starts_with(b"\nendstream")
                        || sub[after..].starts_with(b"\r\nendstream")
                    {
                        j_end = Some(after);
                        break;
                    }
                }
                k += 1;
            }
            let jl = j_end?;
            let jblob = try_scan_jpeg(&sub[..jl])?;
            return Some(ExtractedSpan {
                orig_offset: st,
                orig_len: jl,
                span_kind: SPAN_RECURSIVE_BLOB,
                group_id: 3,
                raw_bytes: jblob,
                meta_bytes: Vec::new(),
                aux_bytes: Vec::new(),
            });
        }
        let zr = preflate_zlib(&data[st..]).ok()?;
        if zr.raw.len() < 64 || zr.consumed < 32 {
            return None;
        }
        let sample = &zr.raw[..zr.raw.len().min(512)];
        let ascii = sample
            .iter()
            .filter(|&&b| b == b'\n' || b == b'\r' || b == b'\t' || (32..=126).contains(&b))
            .count();
        let gid = if ascii * 10 >= sample.len() * 8 { 1 } else { 2 };
        let consumed = zr.consumed;
        Some(ExtractedSpan {
            orig_offset: st,
            orig_len: consumed,
            span_kind: SPAN_ZLIB,
            group_id: gid,
            raw_bytes: zr.raw,
            meta_bytes: zr.meta,
            aux_bytes: Vec::new(),
        })
    };

    let n_threads = threads.max(1).min(starts.len());
    let mut raw_spans: Vec<ExtractedSpan> = if n_threads <= 1 || starts.len() < 4 || n < 32768 {
        starts.iter().filter_map(|&st| process_st(st)).collect()
    } else {
        let next_idx = AtomicUsize::new(0);
        let mut results: Vec<Option<ExtractedSpan>> = (0..starts.len()).map(|_| None).collect();
        let res_mtx = Mutex::new(&mut results);
        thread::scope(|sc| {
            let worker = || loop {
                let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                if idx >= starts.len() {
                    break;
                }
                let sp = process_st(starts[idx]);
                if sp.is_some() {
                    res_mtx.lock().unwrap()[idx] = sp;
                }
            };
            for _ in 1..n_threads {
                sc.spawn(worker);
            }
            worker();
        });
        results.into_iter().flatten().collect()
    };

    raw_spans.sort_by_key(|s| s.orig_offset);
    let mut spans = Vec::with_capacity(raw_spans.len());
    let mut end_cursor = 0usize;
    for s in raw_spans {
        if s.orig_offset >= end_cursor {
            end_cursor = s.orig_offset + s.orig_len;
            spans.push(s);
        }
    }
    if spans.is_empty() {
        return None;
    }
    build_container_blob(KIND_PDF, data, spans)
}

fn try_scan_png(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 48 || &data[0..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let mut pos = 8usize;
    let mut idat_start = None;
    let mut idat_end = 0usize;
    let mut idat_lens: Vec<usize> = Vec::new();
    let mut idat_zlib = Vec::new();

    while pos + 12 <= data.len() {
        let clen = u32::from_be_bytes(data[pos..pos + 4].try_into().ok()?) as usize;
        let ctype = &data[pos + 4..pos + 8];
        let next = pos + 12 + clen;
        if next > data.len() {
            return None;
        }
        if ctype == b"IDAT" {
            if idat_start.is_none() {
                idat_start = Some(pos);
            } else if pos != idat_end {
                return None;
            }
            idat_end = next;
            idat_lens.push(clen);
            idat_zlib.extend_from_slice(&data[pos + 8..pos + 8 + clen]);
        } else if ctype == b"IEND" {
            break;
        }
        pos = next;
    }

    let start = idat_start?;
    if idat_zlib.len() < 64 {
        return None;
    }
    let zr = preflate_zlib(&idat_zlib).ok()?;
    if zr.consumed != idat_zlib.len() || zr.raw.len() < 64 {
        return None;
    }
    let mut aux = Vec::with_capacity(idat_lens.len() * 4 + 4);
    write_varint(&mut aux, idat_lens.len());
    for &l in &idat_lens {
        write_varint(&mut aux, l);
    }
    let spans = vec![ExtractedSpan {
        orig_offset: start,
        orig_len: idat_end - start,
        span_kind: SPAN_PNG_IDAT,
        group_id: 1,
        raw_bytes: zr.raw,
        meta_bytes: zr.meta,
        aux_bytes: aux,
    }];
    build_container_blob(KIND_PNG, data, spans)
}

fn try_scan_gzip(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 24 || data[0] != 0x1F || data[1] != 0x8B || data[2] != 0x08 {
        return None;
    }
    let mut spans = Vec::new();
    let mut pos = 0usize;
    while pos + 18 <= data.len()
        && data[pos] == 0x1F
        && data[pos + 1] == 0x8B
        && data[pos + 2] == 0x08
    {
        let flg = data[pos + 3];
        if (flg & 0xE0) != 0 {
            break;
        }
        let mut h = pos + 10;
        if (flg & 0x04) != 0 {
            if h + 2 > data.len() {
                break;
            }
            let xlen = u16::from_le_bytes([data[h], data[h + 1]]) as usize;
            h += 2 + xlen;
        }
        if (flg & 0x08) != 0 {
            while h < data.len() && data[h] != 0 {
                h += 1;
            }
            h += 1;
        }
        if (flg & 0x10) != 0 {
            while h < data.len() && data[h] != 0 {
                h += 1;
            }
            h += 1;
        }
        if (flg & 0x02) != 0 {
            h += 2;
        }
        if h + 8 > data.len() {
            break;
        }
        let pr = match preflate_deflate(&data[h..], (data.len() - h) * 3) {
            Ok(r) => r,
            Err(_) => break,
        };
        let tr_off = h + pr.consumed;
        if tr_off + 8 > data.len() {
            break;
        }
        let stored_crc = u32::from_le_bytes(data[tr_off..tr_off + 4].try_into().ok()?);
        let stored_isize = u32::from_le_bytes(data[tr_off + 4..tr_off + 8].try_into().ok()?);
        if crc32(&pr.raw) != stored_crc || (pr.raw.len() as u32) != stored_isize {
            break;
        }
        let consumed = pr.consumed;
        spans.push(ExtractedSpan {
            orig_offset: h,
            orig_len: consumed,
            span_kind: SPAN_DEFLATE,
            group_id: 1,
            raw_bytes: pr.raw,
            meta_bytes: pr.meta,
            aux_bytes: Vec::new(),
        });
        pos = tr_off + 8;
    }
    if spans.is_empty() {
        return None;
    }
    build_container_blob(KIND_GZIP, data, spans)
}

fn try_scan_woff(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 44 || &data[0..4] != b"wOFF" {
        return None;
    }
    let num_tables = u16::from_be_bytes([data[12], data[13]]) as usize;
    if 44 + num_tables * 20 > data.len() {
        return None;
    }
    let mut spans = Vec::new();
    for i in 0..num_tables {
        let e = 44 + i * 20;
        let off = u32::from_be_bytes(data[e + 4..e + 8].try_into().ok()?) as usize;
        let comp_len = u32::from_be_bytes(data[e + 8..e + 12].try_into().ok()?) as usize;
        let orig_len = u32::from_be_bytes(data[e + 12..e + 16].try_into().ok()?) as usize;
        if comp_len < orig_len && comp_len >= 64 && off + comp_len <= data.len() {
            if let Ok(zr) = preflate_zlib(&data[off..off + comp_len]) {
                if zr.consumed == comp_len && zr.raw.len() == orig_len {
                    spans.push(ExtractedSpan {
                        orig_offset: off,
                        orig_len: comp_len,
                        span_kind: SPAN_ZLIB,
                        group_id: 1,
                        raw_bytes: zr.raw,
                        meta_bytes: zr.meta,
                        aux_bytes: Vec::new(),
                    });
                }
            }
        }
    }
    if spans.is_empty() {
        return None;
    }
    build_container_blob(KIND_WOFF, data, spans)
}

#[inline(always)]
fn zigzag_i64(v: i64) -> usize {
    ((v << 1) ^ (v >> 63)) as usize
}

#[inline(always)]
fn unzigzag_i64(u: usize) -> i64 {
    ((u >> 1) as i64) ^ (-((u & 1) as i64))
}

fn reconstruct_stl_mesh(blob: &[u8]) -> Result<Vec<u8>, String> {
    if blob.len() < 114 {
        return Err("Truncated VZPF STL header".into());
    }
    let orig_len = u64::from_le_bytes(blob[14..22].try_into().unwrap()) as usize;
    let hdr80 = &blob[22..102];
    let n_tris = u32::from_le_bytes(blob[102..106].try_into().unwrap()) as usize;
    let n_verts = u32::from_le_bytes(blob[106..110].try_into().unwrap()) as usize;
    let idx_len = u32::from_le_bytes(blob[110..114].try_into().unwrap()) as usize;

    let need = 114 + n_tris * 2 + idx_len + n_verts * 12 + n_tris * 12;
    if need != blob.len() || 84 + n_tris * 50 != orig_len {
        return Err("Corrupted VZPF STL blob size".into());
    }

    let mut p = 114usize;
    let attr_p1 = &blob[p..p + n_tris];
    p += n_tris;
    let attr_p0 = &blob[p..p + n_tris];
    p += n_tris;
    let idx_stream = &blob[p..p + idx_len];
    p += idx_len;

    let vl = n_verts * 3;
    let vp3 = &blob[p..p + vl];
    let vp2 = &blob[p + vl..p + 2 * vl];
    let vp1 = &blob[p + 2 * vl..p + 3 * vl];
    let vp0 = &blob[p + 3 * vl..p + 4 * vl];
    p += 4 * vl;

    let nl = n_tris * 3;
    let np3 = &blob[p..p + nl];
    let np2 = &blob[p + nl..p + 2 * nl];
    let np1 = &blob[p + 2 * nl..p + 3 * nl];
    let np0 = &blob[p + 3 * nl..p + 4 * nl];

    let mut verts: Vec<[u8; 12]> = Vec::with_capacity(n_verts);
    for i in 0..n_verts {
        let b = i * 3;
        verts.push([
            vp0[b],
            vp1[b],
            vp2[b],
            vp3[b],
            vp0[b + 1],
            vp1[b + 1],
            vp2[b + 1],
            vp3[b + 1],
            vp0[b + 2],
            vp1[b + 2],
            vp2[b + 2],
            vp3[b + 2],
        ]);
    }

    let mut out = Vec::with_capacity(orig_len);
    out.extend_from_slice(hdr80);
    out.extend_from_slice(&(n_tris as u32).to_le_bytes());

    let mut ip = 0usize;
    let mut prev_id: i64 = 0;
    for t in 0..n_tris {
        let nb = t * 3;
        for f in 0..3 {
            out.push(np0[nb + f]);
            out.push(np1[nb + f]);
            out.push(np2[nb + f]);
            out.push(np3[nb + f]);
        }
        for _ in 0..3 {
            let zz = read_varint(idx_stream, &mut ip)?;
            let id = prev_id + unzigzag_i64(zz);
            if id < 0 || (id as usize) >= n_verts {
                return Err("VZPF STL vertex index out of bounds".into());
            }
            prev_id = id;
            out.extend_from_slice(&verts[id as usize]);
        }
        out.push(attr_p0[t]);
        out.push(attr_p1[t]);
    }
    Ok(out)
}

#[inline(always)]
fn f32_to_ord(u: u32) -> u32 {
    u ^ ((((u as i32) >> 31) as u32) | 0x8000_0000)
}

#[inline(always)]
fn ord_to_f32(o: u32) -> u32 {
    o ^ ((o >> 31).wrapping_sub(1) | 0x8000_0000)
}

#[inline(always)]
fn zigzag_i32_to_u32(v: i32) -> u32 {
    ((v << 1) ^ (v >> 31)) as u32
}

#[inline(always)]
fn unzigzag_u32_to_i32(u: u32) -> i32 {
    ((u >> 1) as i32) ^ (-((u & 1) as i32))
}

#[inline(always)]
fn split_by_3(x: u32) -> u64 {
    let mut v = (x as u64) & 0x001F_FFFF;
    v = (v | (v << 32)) & 0x001F_0000_0000_FFFF;
    v = (v | (v << 16)) & 0x001F_0000_FF00_00FF;
    v = (v | (v << 8)) & 0x100F_00F0_0F00_F00F;
    v = (v | (v << 4)) & 0x10C3_0C30_C30C_30C3;
    v = (v | (v << 2)) & 0x1249_2492_4924_9249;
    v
}

#[inline(always)]
fn morton3d(v: &[u8; 12]) -> u64 {
    let x = f32_to_ord(u32::from_le_bytes([v[0], v[1], v[2], v[3]])) >> 11;
    let y = f32_to_ord(u32::from_le_bytes([v[4], v[5], v[6], v[7]])) >> 11;
    let z = f32_to_ord(u32::from_le_bytes([v[8], v[9], v[10], v[11]])) >> 11;
    split_by_3(x) | (split_by_3(y) << 1) | (split_by_3(z) << 2)
}

#[inline(always)]
fn isqrt_u128(n: u128) -> u128 {
    if n < 2 {
        return n;
    }
    let shift = (128 - n.leading_zeros()).div_ceil(2);
    let mut x = 1u128 << shift;
    loop {
        let y = (x + n / x) >> 1;
        if y >= x {
            return x;
        }
        x = y;
    }
}

#[inline(always)]
fn det_sqrt_f64(val: f64) -> f64 {
    let bits = val.to_bits();
    let exp = ((bits >> 52) & 0x7FF) as i32;
    let frac = bits & 0x000F_FFFF_FFFF_FFFF;
    if exp == 0 || exp == 0x7FF {
        return 0.0;
    }
    let mut unbiased = exp - 1023;
    let mut sig = (1u128 << 52) | (frac as u128);
    if (unbiased & 1) != 0 {
        sig <<= 1;
        unbiased -= 1;
    }
    let root = isqrt_u128(sig << 54);
    let mut out_mant = (root >> 1) as u64;
    if (root & 1) != 0 && (out_mant & 1) != 0 {
        out_mant += 1;
    }
    let mut out_exp = (unbiased >> 1) + 1023;
    if out_mant >= (1u64 << 53) {
        out_mant >>= 1;
        out_exp += 1;
    }
    f64::from_bits(((out_exp as u64) << 52) | (out_mant & 0x000F_FFFF_FFFF_FFFF))
}

#[inline(always)]
fn predict_normal_bits(va: &[u8; 12], vb: &[u8; 12], vc: &[u8; 12], sign: f64) -> [u32; 3] {
    let ax = f32::from_le_bytes([va[0], va[1], va[2], va[3]]) as f64;
    let ay = f32::from_le_bytes([va[4], va[5], va[6], va[7]]) as f64;
    let az = f32::from_le_bytes([va[8], va[9], va[10], va[11]]) as f64;
    let bx = f32::from_le_bytes([vb[0], vb[1], vb[2], vb[3]]) as f64;
    let by = f32::from_le_bytes([vb[4], vb[5], vb[6], vb[7]]) as f64;
    let bz = f32::from_le_bytes([vb[8], vb[9], vb[10], vb[11]]) as f64;
    let cx = f32::from_le_bytes([vc[0], vc[1], vc[2], vc[3]]) as f64;
    let cy = f32::from_le_bytes([vc[4], vc[5], vc[6], vc[7]]) as f64;
    let cz = f32::from_le_bytes([vc[8], vc[9], vc[10], vc[11]]) as f64;

    let ux = bx - ax;
    let uy = by - ay;
    let uz = bz - az;
    let wx = cx - ax;
    let wy = cy - ay;
    let wz = cz - az;
    let nx = uy * wz - uz * wy;
    let ny = uz * wx - ux * wz;
    let nz = ux * wy - uy * wx;
    let len2 = nx * nx + ny * ny + nz * nz;
    if len2 > 0.0 && len2.is_finite() {
        let rt = det_sqrt_f64(len2);
        if rt > 0.0 {
            let inv = sign / rt;
            [
                ((nx * inv) as f32).to_bits(),
                ((ny * inv) as f32).to_bits(),
                ((nz * inv) as f32).to_bits(),
            ]
        } else {
            [0u32; 3]
        }
    } else {
        [0u32; 3]
    }
}

fn try_scan_stl_v2(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 84 + 50 * 32 {
        return None;
    }
    let n_tris = u32::from_le_bytes(data[80..84].try_into().ok()?) as usize;
    if n_tris < 32 || n_tris.saturating_mul(50).saturating_add(84) != data.len() {
        return None;
    }

    #[inline(always)]
    fn hash_v12(k: &[u8; 12]) -> usize {
        let a = u64::from_le_bytes([k[0], k[1], k[2], k[3], k[4], k[5], k[6], k[7]]);
        let b = u32::from_le_bytes([k[8], k[9], k[10], k[11]]) as u64;
        let h = a.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ b.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        (h ^ (h >> 29)) as usize
    }

    let mut unique_verts: Vec<[u8; 12]> = Vec::with_capacity((n_tris / 2).max(64));
    let mut ht_len = (n_tris * 2).next_power_of_two().max(1024);
    let mut ht_mask = ht_len - 1;
    let mut ht: Vec<u32> = vec![0u32; ht_len];
    let mut ht_limit = (ht_len * 7) / 10;

    let mut tri_ids: Vec<[u32; 3]> = Vec::with_capacity(n_tris);
    for t in 0..n_tris {
        let base = 84 + t * 50;
        let mut ids = [0u32; 3];
        for v in 0..3 {
            let o = base + 12 + v * 12;
            let key: [u8; 12] = data[o..o + 12].try_into().unwrap();
            let mut slot = hash_v12(&key) & ht_mask;
            ids[v] = loop {
                let entry = unsafe { *ht.get_unchecked(slot) };
                if entry == 0 {
                    let nid = unique_verts.len() as u32;
                    unique_verts.push(key);
                    unsafe { *ht.get_unchecked_mut(slot) = nid + 1 };
                    if unique_verts.len() >= ht_limit {
                        ht_len <<= 1;
                        ht_mask = ht_len - 1;
                        ht_limit = (ht_len * 7) / 10;
                        ht = vec![0u32; ht_len];
                        for (vid, vk) in unique_verts.iter().enumerate() {
                            let mut s2 = hash_v12(vk) & ht_mask;
                            while ht[s2] != 0 {
                                s2 = (s2 + 1) & ht_mask;
                            }
                            ht[s2] = (vid as u32) + 1;
                        }
                    }
                    break nid;
                }
                let vid = (entry - 1) as usize;
                if unsafe { *unique_verts.get_unchecked(vid) } == key {
                    break vid as u32;
                }
                slot = (slot + 1) & ht_mask;
            };
        }
        tri_ids.push(ids);
    }

    let n_verts = unique_verts.len();

    let probe_t = n_tris.min(2048);
    let mut raw_span: u64 = 0;
    for t in 0..probe_t {
        let [a, b, c] = tri_ids[t];
        raw_span += (b as i64 - a as i64).unsigned_abs() + (c as i64 - a as i64).unsigned_abs();
    }
    if raw_span > (probe_t as u64) * 64 && n_verts >= 64 {
        let mut order: Vec<(u64, u32)> = unique_verts
            .iter()
            .enumerate()
            .map(|(i, v)| (morton3d(v), i as u32))
            .collect();
        order.sort_unstable();
        let mut new_verts = Vec::with_capacity(n_verts);
        let mut remap = vec![0u32; n_verts];
        for (new_id, &(_, old_id)) in order.iter().enumerate() {
            new_verts.push(unique_verts[old_id as usize]);
            remap[old_id as usize] = new_id as u32;
        }
        unique_verts = new_verts;
        for ids in &mut tri_ids {
            ids[0] = remap[ids[0] as usize];
            ids[1] = remap[ids[1] as usize];
            ids[2] = remap[ids[2] as usize];
        }
    }

    let norm_probe = n_tris.min(256);
    let mut mag_sum = [0u64; 3];
    for t in 0..norm_probe {
        let base = 84 + t * 50;
        let [ia, ib, ic] = tri_ids[t];
        let p_plus = predict_normal_bits(
            &unique_verts[ia as usize],
            &unique_verts[ib as usize],
            &unique_verts[ic as usize],
            1.0,
        );
        let p_minus = predict_normal_bits(
            &unique_verts[ia as usize],
            &unique_verts[ib as usize],
            &unique_verts[ic as usize],
            -1.0,
        );
        for f in 0..3 {
            let o = base + f * 4;
            let raw_u = u32::from_le_bytes([data[o], data[o + 1], data[o + 2], data[o + 3]]);
            let ord_r = f32_to_ord(raw_u);
            mag_sum[0] += (32 - raw_u.leading_zeros()) as u64;
            let dp = zigzag_i32_to_u32(ord_r.wrapping_sub(f32_to_ord(p_plus[f])) as i32);
            let dm = zigzag_i32_to_u32(ord_r.wrapping_sub(f32_to_ord(p_minus[f])) as i32);
            mag_sum[1] += (32 - dp.leading_zeros()) as u64;
            mag_sum[2] += (32 - dm.leading_zeros()) as u64;
        }
    }
    let norm_mode: u8 = if mag_sum[1] <= mag_sum[2] && mag_sum[1] * 10 < mag_sum[0] * 9 {
        1
    } else if mag_sum[2] * 10 < mag_sum[0] * 9 {
        2
    } else {
        0
    };

    let mut v_planes: Vec<Vec<u8>> = (0..12).map(|_| Vec::with_capacity(n_verts)).collect();
    let mut prev_ord = [0u32; 3];
    for v in &unique_verts {
        for axis in 0..3 {
            let o = axis * 4;
            let u = u32::from_le_bytes([v[o], v[o + 1], v[o + 2], v[o + 3]]);
            let cur = f32_to_ord(u);
            let zz = zigzag_i32_to_u32(cur.wrapping_sub(prev_ord[axis]) as i32);
            prev_ord[axis] = cur;
            v_planes[axis * 4].push((zz >> 24) as u8);
            v_planes[axis * 4 + 1].push((zz >> 16) as u8);
            v_planes[axis * 4 + 2].push((zz >> 8) as u8);
            v_planes[axis * 4 + 3].push(zz as u8);
        }
    }

    let mut idx_codes = Vec::with_capacity(n_tris * 3);
    let mut idx_deltas = Vec::with_capacity(n_tris * 4);
    let mut n_planes: Vec<Vec<u8>> = (0..12).map(|_| Vec::with_capacity(n_tris)).collect();
    let mut attr_p1 = Vec::with_capacity(n_tris);
    let mut attr_p0 = Vec::with_capacity(n_tris);

    let mut lru = [u32::MAX; 16];
    let mut prev_v0: i64 = 0;

    for t in 0..n_tris {
        let base = 84 + t * 50;
        let ids = tri_ids[t];

        let pred_n = match norm_mode {
            1 => predict_normal_bits(
                &unique_verts[ids[0] as usize],
                &unique_verts[ids[1] as usize],
                &unique_verts[ids[2] as usize],
                1.0,
            ),
            2 => predict_normal_bits(
                &unique_verts[ids[0] as usize],
                &unique_verts[ids[1] as usize],
                &unique_verts[ids[2] as usize],
                -1.0,
            ),
            _ => [0u32; 3],
        };
        for axis in 0..3 {
            let o = base + axis * 4;
            let raw_u = u32::from_le_bytes([data[o], data[o + 1], data[o + 2], data[o + 3]]);
            let enc_u = if norm_mode != 0 {
                zigzag_i32_to_u32(f32_to_ord(raw_u).wrapping_sub(f32_to_ord(pred_n[axis])) as i32)
            } else {
                raw_u
            };
            n_planes[axis * 4].push((enc_u >> 24) as u8);
            n_planes[axis * 4 + 1].push((enc_u >> 16) as u8);
            n_planes[axis * 4 + 2].push((enc_u >> 8) as u8);
            n_planes[axis * 4 + 3].push(enc_u as u8);
        }

        for v in 0..3 {
            let id = ids[v];
            let mut hit = None;
            for s in 0..16 {
                if lru[s] == id {
                    hit = Some(s);
                    break;
                }
            }
            if let Some(s) = hit {
                idx_codes.push(s as u8);
                if s > 0 {
                    lru.copy_within(0..s, 1);
                    lru[0] = id;
                }
            } else {
                idx_codes.push(16u8);
                let ref_id = if v == 0 { prev_v0 } else { ids[0] as i64 };
                write_varint(&mut idx_deltas, zigzag_i64((id as i64) - ref_id));
                lru.copy_within(0..15, 1);
                lru[0] = id;
            }
        }
        prev_v0 = ids[0] as i64;
        attr_p0.push(data[base + 48]);
        attr_p1.push(data[base + 49]);
    }

    let body_len = 2
        + 8
        + 80
        + 12
        + n_tris * 2
        + idx_codes.len()
        + idx_deltas.len()
        + n_verts * 12
        + n_tris * 12;
    let total_len = (12 + body_len) as u64;
    let mut blob = Vec::with_capacity(total_len as usize);
    blob.extend_from_slice(CONTAINER_MAGIC);
    blob.extend_from_slice(&total_len.to_le_bytes());
    blob.push(KIND_STL_V2);
    blob.push(norm_mode);
    blob.extend_from_slice(&(data.len() as u64).to_le_bytes());
    blob.extend_from_slice(&data[0..80]);
    blob.extend_from_slice(&(n_tris as u32).to_le_bytes());
    blob.extend_from_slice(&(n_verts as u32).to_le_bytes());
    blob.extend_from_slice(&(idx_deltas.len() as u32).to_le_bytes());
    blob.extend_from_slice(&attr_p1);
    blob.extend_from_slice(&attr_p0);
    blob.extend_from_slice(&idx_codes);
    blob.extend_from_slice(&idx_deltas);
    for pl in &v_planes {
        blob.extend_from_slice(pl);
    }
    for pl in &n_planes {
        blob.extend_from_slice(pl);
    }
    Some(blob)
}

fn reconstruct_stl_mesh_v2(blob: &[u8]) -> Result<Vec<u8>, String> {
    if blob.len() < 114 {
        return Err("Truncated VZPF STL_V2 header".into());
    }
    let norm_mode = blob[13];
    let orig_len = u64::from_le_bytes(blob[14..22].try_into().unwrap()) as usize;
    let hdr80 = &blob[22..102];
    let n_tris = u32::from_le_bytes(blob[102..106].try_into().unwrap()) as usize;
    let n_verts = u32::from_le_bytes(blob[106..110].try_into().unwrap()) as usize;
    let idx_dlen = u32::from_le_bytes(blob[110..114].try_into().unwrap()) as usize;

    let need = 114 + n_tris * 2 + n_tris * 3 + idx_dlen + n_verts * 12 + n_tris * 12;
    if need != blob.len() || 84 + n_tris * 50 != orig_len {
        return Err("Corrupted VZPF STL_V2 blob size".into());
    }

    let mut p = 114usize;
    let attr_p1 = &blob[p..p + n_tris];
    p += n_tris;
    let attr_p0 = &blob[p..p + n_tris];
    p += n_tris;
    let idx_codes = &blob[p..p + n_tris * 3];
    p += n_tris * 3;
    let idx_deltas = &blob[p..p + idx_dlen];
    p += idx_dlen;

    let mut vp = [&blob[0..0]; 12];
    for i in 0..12 {
        vp[i] = &blob[p..p + n_verts];
        p += n_verts;
    }
    let mut np = [&blob[0..0]; 12];
    for i in 0..12 {
        np[i] = &blob[p..p + n_tris];
        p += n_tris;
    }

    let mut verts: Vec<[u8; 12]> = Vec::with_capacity(n_verts);
    let mut prev_ord = [0u32; 3];
    for i in 0..n_verts {
        let mut v = [0u8; 12];
        for axis in 0..3 {
            let zz = ((vp[axis * 4][i] as u32) << 24)
                | ((vp[axis * 4 + 1][i] as u32) << 16)
                | ((vp[axis * 4 + 2][i] as u32) << 8)
                | (vp[axis * 4 + 3][i] as u32);
            let cur = prev_ord[axis].wrapping_add(unzigzag_u32_to_i32(zz) as u32);
            prev_ord[axis] = cur;
            let bytes = ord_to_f32(cur).to_le_bytes();
            v[axis * 4..axis * 4 + 4].copy_from_slice(&bytes);
        }
        verts.push(v);
    }

    let mut out = Vec::with_capacity(orig_len);
    out.extend_from_slice(hdr80);
    out.extend_from_slice(&(n_tris as u32).to_le_bytes());

    let mut lru = [u32::MAX; 16];
    let mut prev_v0: i64 = 0;
    let mut dp = 0usize;

    for t in 0..n_tris {
        let mut ids = [0usize; 3];
        for v in 0..3 {
            let code = idx_codes[t * 3 + v] as usize;
            let id = if code < 16 {
                let found = lru[code];
                if found == u32::MAX {
                    return Err("STL_V2 invalid LRU ref".into());
                }
                if code > 0 {
                    lru.copy_within(0..code, 1);
                    lru[0] = found;
                }
                found as usize
            } else if code == 16 {
                let zz = read_varint(idx_deltas, &mut dp)?;
                let ref_id = if v == 0 { prev_v0 } else { ids[0] as i64 };
                let id_i64 = ref_id + unzigzag_i64(zz);
                if id_i64 < 0 || (id_i64 as usize) >= n_verts {
                    return Err("STL_V2 vertex index out of bounds".into());
                }
                let id_u = id_i64 as u32;
                lru.copy_within(0..15, 1);
                lru[0] = id_u;
                id_u as usize
            } else {
                return Err("STL_V2 invalid index code".into());
            };
            ids[v] = id;
        }
        prev_v0 = ids[0] as i64;

        let pred_n = match norm_mode {
            1 => predict_normal_bits(&verts[ids[0]], &verts[ids[1]], &verts[ids[2]], 1.0),
            2 => predict_normal_bits(&verts[ids[0]], &verts[ids[1]], &verts[ids[2]], -1.0),
            _ => [0u32; 3],
        };
        for axis in 0..3 {
            let enc_u = ((np[axis * 4][t] as u32) << 24)
                | ((np[axis * 4 + 1][t] as u32) << 16)
                | ((np[axis * 4 + 2][t] as u32) << 8)
                | (np[axis * 4 + 3][t] as u32);
            let raw_u = if norm_mode != 0 {
                let ord_r =
                    f32_to_ord(pred_n[axis]).wrapping_add(unzigzag_u32_to_i32(enc_u) as u32);
                ord_to_f32(ord_r)
            } else {
                enc_u
            };
            out.extend_from_slice(&raw_u.to_le_bytes());
        }
        out.extend_from_slice(&verts[ids[0]]);
        out.extend_from_slice(&verts[ids[1]]);
        out.extend_from_slice(&verts[ids[2]]);
        out.push(attr_p0[t]);
        out.push(attr_p1[t]);
    }
    Ok(out)
}

#[inline]
pub fn is_exe_container_blob(blob: &[u8]) -> bool {
    blob.len() >= 14 && &blob[0..4] == CONTAINER_MAGIC && blob[12] == KIND_EXE_SECTIONS
}

#[inline]
pub fn is_stl_container_blob(blob: &[u8]) -> bool {
    blob.len() >= 14
        && &blob[0..4] == CONTAINER_MAGIC
        && matches!(
            blob[12],
            KIND_STL
                | KIND_STL_V2
                | KIND_SAFETENSORS
                | KIND_NPY
                | KIND_GGUF
                | KIND_FITS
                | KIND_IMAGE2D
                | KIND_PNG_V2
                | KIND_AUDIO_PCM
                | KIND_JPEG
                | KIND_PLY
                | KIND_LAS
                | KIND_GLB
        )
}

#[inline]
pub fn is_known_incompressible_magic(data: &[u8]) -> bool {
    if data.len() < 12 {
        return false;
    }
    match data[0] {
        0x00 if &data[4..8] == b"ftyp" => true,
        0x1A if &data[0..4] == b"\x1A\x45\xDF\xA3" => true,
        0x52 if &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" => true,
        0x52 if &data[0..4] == b"Rar!" => true,
        0x66 if &data[0..4] == b"fLaC" => true,
        0x4F if &data[0..4] == b"OggS" => true,
        0x37 if &data[0..6] == b"7z\xBC\xAF\x27\x1C" => true,
        0x28 if &data[0..4] == b"\x28\xB5\x2F\xFD" => true,
        0xFD if &data[0..6] == b"\xFD7zXZ\x00" => true,
        0x42 if &data[0..3] == b"BZh" => true,
        0x04 if &data[0..4] == b"\x04\x22\x4D\x18" => true,
        _ => false,
    }
}

#[cfg(test)]
pub fn try_preflate_container(data: &[u8]) -> Option<Vec<u8>> {
    try_preflate_container_mt(data, 1)
}

pub fn try_preflate_container_mt(data: &[u8], threads: usize) -> Option<Vec<u8>> {
    if data.len() < 64 || is_known_incompressible_magic(data) {
        return None;
    }

    let direct = match data[0] {
        0x50 => {
            if data[1] == b'K' {
                try_scan_zip(data, true, threads)
            } else if data[1] == b'5' || data[1] == b'6' {
                try_scan_pnm(data)
            } else {
                None
            }
        }
        0x89 if data.len() >= 8 && &data[0..8] == b"\x89PNG\r\n\x1a\n" => {
            try_scan_png_v2(data).or_else(|| try_scan_png(data))
        }
        0xFF if data[1] == 0xD8 => try_scan_jpeg(data),
        0x1F if data[1] == 0x8B && data[2] == 0x08 => try_scan_gzip(data),
        0x77 if &data[0..4] == b"wOFF" => try_scan_woff(data),
        0x25 if data.starts_with(b"%PDF-") => try_scan_pdf(data, threads),
        0x4D => {
            if data[1] == b'Z' {
                try_scan_pe_mt(data, threads)
            } else if &data[0..4] == b"MM\x00\x2A" {
                try_scan_tiff(data)
            } else if data[1] == 0x3C && data[2] == 0xB2 && data[3] == 0xA1 {
                try_scan_pcap(data)
            } else {
                None
            }
        }
        0x7F if &data[0..4] == b"\x7FELF" => try_scan_elf(data),
        0xCF if &data[0..4] == b"\xCF\xFA\xED\xFE" => try_scan_macho64(data),
        0xCA if &data[0..4] == b"\xCA\xFE\xBA\xBE" => try_scan_java_class(data),
        0x64 if &data[0..4] == b"dex\n" => try_scan_dex(data),
        0x00 if data.len() >= 8 && &data[0..8] == b"\x00asm\x01\x00\x00\x00" => try_scan_wasm(data),
        0x42 if data[1] == b'M' => try_scan_bmp(data),
        0x49 if &data[0..4] == b"II\x2A\x00" => try_scan_tiff(data),
        0x52 if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WAVE" => {
            try_scan_wav(data)
        }
        0x46 if data.len() >= 12 && &data[0..4] == b"FORM" && &data[8..12] == b"AIFF" => {
            try_scan_aiff(data)
        }
        0x2E if &data[0..4] == b".snd" => try_scan_au(data),
        0x47 if &data[0..4] == b"GGUF" => try_scan_gguf(data),
        0x93 if data.len() >= 6 && &data[0..6] == b"\x93NUMPY" => try_scan_npy(data),
        0x53 => {
            if data.len() >= 16 && &data[0..16] == b"SQLite format 3\0" {
                try_scan_sqlite(data)
            } else if data.starts_with(b"SIMPLE  =") {
                try_scan_fits(data)
            } else {
                None
            }
        }
        0x67 if &data[0..4] == b"glTF" => try_scan_glb(data),
        0x70 if data.starts_with(b"ply\n") || data.starts_with(b"ply\r\n") => try_scan_ply(data),
        0x4C if &data[0..4] == b"LASF" => try_scan_las(data),
        0xD4 if &data[0..4] == b"\xD4\xC3\xB2\xA1" => try_scan_pcap(data),
        _ => None,
    };
    if direct.is_some() {
        return direct;
    }

    if data.len() >= 64 && data[8] == b'{' {
        if let Some(b) = try_scan_safetensors(data) {
            return Some(b);
        }
    }

    if data.len() >= 1536 && &data[257..262] == b"ustar" {
        if let Some(b) = try_scan_tar(data) {
            return Some(b);
        }
    }

    if let Some(b) = try_scan_stl_v2(data) {
        return Some(b);
    }

    if matches!(data[0], 0x03 | 0x04 | 0x05 | 0x30 | 0x83 | 0x8B) {
        if let Some(b) = try_scan_dbf(data) {
            return Some(b);
        }
    }

    if data[1] == 0 && (data[2] == 2 || data[2] == 3) {
        if let Some(b) = try_scan_tga(data) {
            return Some(b);
        }
    }

    if data.len() >= 256
        && data[..data.len().min(1024)]
            .windows(5)
            .any(|w| w == b"%PDF-")
    {
        if let Some(b) = try_scan_pdf(data, threads) {
            return Some(b);
        }
    }

    if matches!(
        data[0],
        b'#' | b'v' | b'o' | b'g' | b'm' | b's' | b'\r' | b'\n'
    ) {
        if let Some(b) = try_scan_obj(data) {
            return Some(b);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preflate::adler32;

    #[test]
    fn test_pdf_and_png_container_roundtrip() {
        let raw_page = b"BT /F1 12 Tf 72 720 Td (Hello VelZip PDF!) Tj ET\n".repeat(4);
        let mut z = vec![0x78u8, 0x01];
        z.push(0x01);
        let l16 = raw_page.len() as u16;
        z.extend_from_slice(&l16.to_le_bytes());
        z.extend_from_slice(&(!l16).to_le_bytes());
        z.extend_from_slice(&raw_page);
        z.extend_from_slice(&adler32(&raw_page).to_be_bytes());

        let mut pdf = Vec::new();
        pdf.extend_from_slice(b"%PDF-1.4\n1 0 obj\n<< /Filter /FlateDecode /Length ");
        pdf.extend_from_slice(z.len().to_string().as_bytes());
        pdf.extend_from_slice(b" >>\nstream\n");
        pdf.extend_from_slice(&z);
        pdf.extend_from_slice(b"\nendstream\nendobj\n%%EOF\n");

        let blob = try_preflate_container(&pdf).expect("PDF should preflate");
        assert_eq!(&blob[0..4], CONTAINER_MAGIC);
        let restored = reconstruct_container(&blob).unwrap();
        assert_eq!(restored, pdf);

        let mut png = Vec::new();
        png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        let mid = z.len() / 2;
        for part in [&z[..mid], &z[mid..]] {
            png.extend_from_slice(&(part.len() as u32).to_be_bytes());
            let mut body = Vec::from(&b"IDAT"[..]);
            body.extend_from_slice(part);
            png.extend_from_slice(&body);
            png.extend_from_slice(&crc32(&body).to_be_bytes());
        }
        png.extend_from_slice(&0u32.to_be_bytes());
        png.extend_from_slice(b"IEND");
        png.extend_from_slice(&crc32(b"IEND").to_be_bytes());

        let pblob = try_preflate_container(&png).expect("PNG should preflate");
        assert_eq!(reconstruct_container(&pblob).unwrap(), png);
    }
}

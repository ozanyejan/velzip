use crate::container::CONTAINER_MAGIC;

pub const KIND_EXE_SECTIONS: u8 = 12;
pub const KIND_DEX: u8 = 13;
pub const KIND_WASM: u8 = 14;
pub const KIND_CLASS: u8 = 15;
pub const KIND_TAR: u8 = 16;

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
            return Err("exec_codec varint EOF".into());
        }
        let b = data[*pos];
        *pos += 1;
        res |= ((b & 0x7F) as usize) << shift;
        if (b & 0x80) == 0 {
            return Ok(res);
        }
        shift += 7;
        if shift > 56 {
            return Err("exec_codec varint overflow".into());
        }
    }
}

#[inline]
fn read_u16_le(d: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([d[o], d[o + 1]])
}
#[inline]
fn read_u32_le(d: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]])
}
#[inline]
fn read_u64_le(d: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(d[o..o + 8].try_into().unwrap())
}

#[inline(always)]
fn is_rip_opcode(op: u8) -> bool {
    matches!(op, 0x8B | 0x8D | 0x89 | 0x3B | 0x39 | 0x03 | 0x2B | 0x85)
}

pub fn bcj2_x86_encode(code: &[u8], is_x64: bool) -> Vec<u8> {
    let n = code.len();
    let mut main = Vec::with_capacity(n);
    let mut calls = Vec::with_capacity(n / 16);
    let mut jmps = Vec::with_capacity(n / 20);
    let mut rips = Vec::with_capacity(n / 20);

    let mut p = 0usize;
    while p < n {
        let b = code[p];
        if b == 0xE8 && p + 5 <= n {
            main.push(b);
            let rel = read_u32_le(code, p + 1);
            let abs = rel.wrapping_add((p + 5) as u32);
            calls.extend_from_slice(&abs.to_be_bytes());
            p += 5;
            continue;
        }
        if b == 0xE9 && p + 5 <= n {
            main.push(b);
            let rel = read_u32_le(code, p + 1);
            let abs = rel.wrapping_add((p + 5) as u32);
            jmps.extend_from_slice(&abs.to_be_bytes());
            p += 5;
            continue;
        }
        if b == 0x0F && p + 6 <= n && (0x80..=0x8F).contains(&code[p + 1]) {
            main.push(b);
            main.push(code[p + 1]);
            let rel = read_u32_le(code, p + 2);
            let abs = rel.wrapping_add((p + 6) as u32);
            jmps.extend_from_slice(&abs.to_be_bytes());
            p += 6;
            continue;
        }
        if is_x64 && b == 0xFF && p + 6 <= n && (code[p + 1] == 0x15 || code[p + 1] == 0x25) {
            main.push(b);
            main.push(code[p + 1]);
            let rel = read_u32_le(code, p + 2);
            let abs = rel.wrapping_add((p + 6) as u32);
            rips.extend_from_slice(&abs.to_be_bytes());
            p += 6;
            continue;
        }
        if is_x64
            && (b == 0x48 || b == 0x4C)
            && p + 7 <= n
            && is_rip_opcode(code[p + 1])
            && (code[p + 2] & 0xC7) == 0x05
        {
            main.push(b);
            main.push(code[p + 1]);
            main.push(code[p + 2]);
            let rel = read_u32_le(code, p + 3);
            let abs = rel.wrapping_add((p + 7) as u32);
            rips.extend_from_slice(&abs.to_be_bytes());
            p += 7;
            continue;
        }
        main.push(b);
        p += 1;
    }

    let transpose4 = |src: &[u8]| -> Vec<u8> {
        let m = src.len() / 4;
        let mut out = vec![0u8; m * 4];
        for i in 0..m {
            out[i] = src[i * 4];
            out[m + i] = src[i * 4 + 1];
            out[2 * m + i] = src[i * 4 + 2];
            out[3 * m + i] = src[i * 4 + 3];
        }
        out
    };
    let calls_p = transpose4(&calls);
    let jmps_p = transpose4(&jmps);
    let rips_p = transpose4(&rips);

    let mut out = Vec::with_capacity(n + 24);
    out.push(is_x64 as u8);
    write_varint(&mut out, n);
    write_varint(&mut out, main.len());
    out.extend_from_slice(&main);
    write_varint(&mut out, calls_p.len());
    out.extend_from_slice(&calls_p);
    write_varint(&mut out, jmps_p.len());
    out.extend_from_slice(&jmps_p);
    write_varint(&mut out, rips_p.len());
    out.extend_from_slice(&rips_p);
    out
}

pub fn bcj2_x86_decode(buf: &[u8]) -> Result<Vec<u8>, String> {
    if buf.is_empty() {
        return Err("Truncated BCJ2-x86".into());
    }
    let is_x64 = buf[0] != 0;
    let mut pos = 1usize;
    let orig_len = read_varint(buf, &mut pos)?;
    fn take<'a>(buf: &'a [u8], pos: &mut usize) -> Result<&'a [u8], String> {
        let l = read_varint(buf, pos)?;
        if *pos + l > buf.len() {
            return Err("BCJ2-x86 stream truncated".into());
        }
        let s = &buf[*pos..*pos + l];
        *pos += l;
        Ok(s)
    }
    let main = take(buf, &mut pos)?;
    let calls_p = take(buf, &mut pos)?;
    let jmps_p = take(buf, &mut pos)?;
    let rips_p = take(buf, &mut pos)?;

    let untranspose4 = |src: &[u8]| -> Vec<u8> {
        let m = src.len() / 4;
        let mut out = vec![0u8; m * 4];
        for i in 0..m {
            out[i * 4] = src[i];
            out[i * 4 + 1] = src[m + i];
            out[i * 4 + 2] = src[2 * m + i];
            out[i * 4 + 3] = src[3 * m + i];
        }
        out
    };
    let calls = untranspose4(calls_p);
    let jmps = untranspose4(jmps_p);
    let rips = untranspose4(rips_p);

    let mut out = Vec::with_capacity(orig_len);
    let mut mp = 0usize;
    let mut cp = 0usize;
    let mut jp = 0usize;
    let mut rp = 0usize;

    while mp < main.len() {
        let p = out.len();
        let b = main[mp];
        if b == 0xE8 && p + 5 <= orig_len {
            if cp + 4 > calls.len() {
                return Err("BCJ2 call underflow".into());
            }
            let abs = u32::from_be_bytes(calls[cp..cp + 4].try_into().unwrap());
            cp += 4;
            out.push(b);
            out.extend_from_slice(&abs.wrapping_sub((p + 5) as u32).to_le_bytes());
            mp += 1;
            continue;
        }
        if b == 0xE9 && p + 5 <= orig_len {
            if jp + 4 > jmps.len() {
                return Err("BCJ2 jmp underflow".into());
            }
            let abs = u32::from_be_bytes(jmps[jp..jp + 4].try_into().unwrap());
            jp += 4;
            out.push(b);
            out.extend_from_slice(&abs.wrapping_sub((p + 5) as u32).to_le_bytes());
            mp += 1;
            continue;
        }
        if b == 0x0F
            && p + 6 <= orig_len
            && mp + 1 < main.len()
            && (0x80..=0x8F).contains(&main[mp + 1])
        {
            if jp + 4 > jmps.len() {
                return Err("BCJ2 jcc underflow".into());
            }
            let abs = u32::from_be_bytes(jmps[jp..jp + 4].try_into().unwrap());
            jp += 4;
            out.push(b);
            out.push(main[mp + 1]);
            out.extend_from_slice(&abs.wrapping_sub((p + 6) as u32).to_le_bytes());
            mp += 2;
            continue;
        }
        if is_x64
            && b == 0xFF
            && p + 6 <= orig_len
            && mp + 1 < main.len()
            && (main[mp + 1] == 0x15 || main[mp + 1] == 0x25)
        {
            if rp + 4 > rips.len() {
                return Err("BCJ2 ff rip underflow".into());
            }
            let abs = u32::from_be_bytes(rips[rp..rp + 4].try_into().unwrap());
            rp += 4;
            out.push(b);
            out.push(main[mp + 1]);
            out.extend_from_slice(&abs.wrapping_sub((p + 6) as u32).to_le_bytes());
            mp += 2;
            continue;
        }
        if is_x64
            && (b == 0x48 || b == 0x4C)
            && p + 7 <= orig_len
            && mp + 2 < main.len()
            && is_rip_opcode(main[mp + 1])
            && (main[mp + 2] & 0xC7) == 0x05
        {
            if rp + 4 > rips.len() {
                return Err("BCJ2 rex rip underflow".into());
            }
            let abs = u32::from_be_bytes(rips[rp..rp + 4].try_into().unwrap());
            rp += 4;
            out.push(b);
            out.push(main[mp + 1]);
            out.push(main[mp + 2]);
            out.extend_from_slice(&abs.wrapping_sub((p + 7) as u32).to_le_bytes());
            mp += 3;
            continue;
        }
        out.push(b);
        mp += 1;
    }
    if out.len() != orig_len {
        return Err("BCJ2-x86 length mismatch".into());
    }
    Ok(out)
}

pub fn bcj2_arm64_encode(code: &[u8]) -> Vec<u8> {
    let mut out = code.to_vec();
    let n_words = out.len() / 4;
    for i in 0..n_words {
        let o = i * 4;
        let w = read_u32_le(&out, o);
        if (w & 0x7C00_0000) == 0x1400_0000 {
            let imm26 = w & 0x03FF_FFFF;
            let abs = imm26.wrapping_add(i as u32) & 0x03FF_FFFF;
            let nw = (w & 0xFC00_0000) | abs;
            out[o..o + 4].copy_from_slice(&nw.to_le_bytes());
        } else if (w & 0x9F00_0000) == 0x9000_0000 {
            let immhi = (w >> 5) & 0x0007_FFFF;
            let immlo = (w >> 29) & 0x3;
            let imm21 = (immhi << 2) | immlo;
            let page = (o >> 12) as u32;
            let abs21 = imm21.wrapping_add(page) & 0x001F_FFFF;
            let nw = (w & 0x9F00_001F) | ((abs21 & 3) << 29) | (((abs21 >> 2) & 0x0007_FFFF) << 5);
            out[o..o + 4].copy_from_slice(&nw.to_le_bytes());
        }
    }
    out
}

pub fn bcj2_arm64_decode(code: &[u8]) -> Vec<u8> {
    let mut out = code.to_vec();
    let n_words = out.len() / 4;
    for i in 0..n_words {
        let o = i * 4;
        let w = read_u32_le(&out, o);
        if (w & 0x7C00_0000) == 0x1400_0000 {
            let abs = w & 0x03FF_FFFF;
            let imm26 = abs.wrapping_sub(i as u32) & 0x03FF_FFFF;
            let nw = (w & 0xFC00_0000) | imm26;
            out[o..o + 4].copy_from_slice(&nw.to_le_bytes());
        } else if (w & 0x9F00_0000) == 0x9000_0000 {
            let immhi = (w >> 5) & 0x0007_FFFF;
            let immlo = (w >> 29) & 0x3;
            let abs21 = (immhi << 2) | immlo;
            let page = (o >> 12) as u32;
            let imm21 = abs21.wrapping_sub(page) & 0x001F_FFFF;
            let nw = (w & 0x9F00_001F) | ((imm21 & 3) << 29) | (((imm21 >> 2) & 0x0007_FFFF) << 5);
            out[o..o + 4].copy_from_slice(&nw.to_le_bytes());
        }
    }
    out
}

fn encode_pdata_12(raw: &[u8]) -> Vec<u8> {
    let n = raw.len() / 12;
    let rem = n * 12;
    let mut planes: Vec<Vec<u8>> = (0..12).map(|_| Vec::with_capacity(n)).collect();
    let mut prev_b = 0u32;
    let mut prev_u = 0u32;
    for i in 0..n {
        let o = i * 12;
        let b = read_u32_le(raw, o);
        let e = read_u32_le(raw, o + 4);
        let u = read_u32_le(raw, o + 8);
        let db = b.wrapping_sub(prev_b);
        let len = e.wrapping_sub(b);
        let du = u.wrapping_sub(prev_u);
        prev_b = b;
        prev_u = u;
        let vals = [db, len, du];
        for (vi, &val) in vals.iter().enumerate() {
            let bs = val.to_be_bytes();
            for k in 0..4 {
                planes[vi * 4 + k].push(bs[k]);
            }
        }
    }
    let mut out = Vec::with_capacity(raw.len());
    for p in &planes {
        out.extend_from_slice(p);
    }
    out.extend_from_slice(&raw[rem..]);
    out
}

fn decode_pdata_12(enc: &[u8]) -> Vec<u8> {
    let n = enc.len() / 12;
    let rem = n * 12;
    let mut out = Vec::with_capacity(enc.len());
    let mut prev_b = 0u32;
    let mut prev_u = 0u32;
    for i in 0..n {
        let mut vals = [0u32; 3];
        for vi in 0..3 {
            let b0 = enc[(vi * 4) * n + i];
            let b1 = enc[(vi * 4 + 1) * n + i];
            let b2 = enc[(vi * 4 + 2) * n + i];
            let b3 = enc[(vi * 4 + 3) * n + i];
            vals[vi] = u32::from_be_bytes([b0, b1, b2, b3]);
        }
        let b = prev_b.wrapping_add(vals[0]);
        let e = b.wrapping_add(vals[1]);
        let u = prev_u.wrapping_add(vals[2]);
        prev_b = b;
        prev_u = u;
        out.extend_from_slice(&b.to_le_bytes());
        out.extend_from_slice(&e.to_le_bytes());
        out.extend_from_slice(&u.to_le_bytes());
    }
    out.extend_from_slice(&enc[rem..]);
    out
}

fn encode_u32_table_delta(raw: &[u8], stride_u32: usize, delta_mask: u8) -> Vec<u8> {
    let rec_b = stride_u32 * 4;
    let n = raw.len() / rec_b;
    let rem = n * rec_b;
    let mut planes = vec![Vec::with_capacity(n); rec_b];
    let mut prev = vec![0u32; stride_u32];
    for i in 0..n {
        let base = i * rec_b;
        for f in 0..stride_u32 {
            let v = read_u32_le(raw, base + f * 4);
            let out_v = if (delta_mask & (1u8 << f)) != 0 {
                let d = v.wrapping_sub(prev[f]);
                prev[f] = v;
                d
            } else {
                v
            };
            let bs = out_v.to_be_bytes();
            for k in 0..4 {
                planes[f * 4 + k].push(bs[k]);
            }
        }
    }
    let mut out = Vec::with_capacity(raw.len());
    for p in &planes {
        out.extend_from_slice(p);
    }
    out.extend_from_slice(&raw[rem..]);
    out
}

fn decode_u32_table_delta(enc: &[u8], stride_u32: usize, delta_mask: u8) -> Vec<u8> {
    let rec_b = stride_u32 * 4;
    let n = enc.len() / rec_b;
    let rem = n * rec_b;
    let mut out = Vec::with_capacity(enc.len());
    let mut prev = vec![0u32; stride_u32];
    for i in 0..n {
        for f in 0..stride_u32 {
            let v = u32::from_be_bytes([
                enc[(f * 4) * n + i],
                enc[(f * 4 + 1) * n + i],
                enc[(f * 4 + 2) * n + i],
                enc[(f * 4 + 3) * n + i],
            ]);
            let orig = if (delta_mask & (1u8 << f)) != 0 {
                let c = prev[f].wrapping_add(v);
                prev[f] = c;
                c
            } else {
                v
            };
            out.extend_from_slice(&orig.to_le_bytes());
        }
    }
    out.extend_from_slice(&enc[rem..]);
    out
}

const SEC_RAW: u8 = 0;
const SEC_BCJ2_X64: u8 = 1;
const SEC_BCJ2_X86: u8 = 2;
const SEC_BCJ2_ARM64: u8 = 3;
const SEC_PDATA_12: u8 = 4;
const SEC_U32_DELTA_1: u8 = 5;
const SEC_U32_DELTA_2: u8 = 6;
const SEC_U32_DELTA_3: u8 = 7;
const SEC_RECURSIVE_CONTAINER: u8 = 8;

struct ExeSpan {
    orig_off: usize,
    orig_len: usize,
    sec_mode: u8,
    group_id: u8,
    precomputed: Option<Vec<u8>>,
}

fn pack_section_blob(kind: u8, orig: &[u8], mut spans: Vec<ExeSpan>) -> Option<Vec<u8>> {
    if spans.is_empty() {
        return None;
    }
    spans.sort_by_key(|s| s.orig_off);
    let mut cursor = 0usize;
    let mut skeleton = Vec::new();
    for s in &spans {
        if s.orig_len == 0 || s.orig_off < cursor || s.orig_off + s.orig_len > orig.len() {
            return None;
        }
        skeleton.extend_from_slice(&orig[cursor..s.orig_off]);
        cursor = s.orig_off + s.orig_len;
    }
    skeleton.extend_from_slice(&orig[cursor..]);

    let mut order: Vec<usize> = (0..spans.len()).collect();
    order.sort_by_key(|&i| (spans[i].group_id, spans[i].orig_off));

    let mut payload = Vec::with_capacity(orig.len());
    let mut pay_offs = vec![0usize; spans.len()];
    let mut pay_lens = vec![0usize; spans.len()];

    for &idx in &order {
        let s = &spans[idx];
        let raw = &orig[s.orig_off..s.orig_off + s.orig_len];
        let enc = if let Some(ref pre) = s.precomputed {
            pre.clone()
        } else {
            match s.sec_mode {
                SEC_RAW => raw.to_vec(),
                SEC_BCJ2_X64 => bcj2_x86_encode(raw, true),
                SEC_BCJ2_X86 => bcj2_x86_encode(raw, false),
                SEC_BCJ2_ARM64 => bcj2_arm64_encode(raw),
                SEC_PDATA_12 => encode_pdata_12(raw),
                SEC_U32_DELTA_1 => encode_u32_table_delta(raw, 1, 0b001),
                SEC_U32_DELTA_2 => encode_u32_table_delta(raw, 2, 0b011),
                SEC_U32_DELTA_3 => encode_u32_table_delta(raw, 3, 0b111),
                _ => raw.to_vec(),
            }
        };
        pay_offs[idx] = payload.len();
        pay_lens[idx] = enc.len();
        payload.extend_from_slice(&enc);
    }

    let mut tab = Vec::with_capacity(spans.len() * 16);
    write_varint(&mut tab, spans.len());
    for (idx, s) in spans.iter().enumerate() {
        tab.push(s.sec_mode);
        write_varint(&mut tab, s.orig_off);
        write_varint(&mut tab, s.orig_len);
        write_varint(&mut tab, pay_offs[idx]);
        write_varint(&mut tab, pay_lens[idx]);
    }

    let mut out = Vec::with_capacity(32 + tab.len() + skeleton.len() + payload.len());
    out.extend_from_slice(CONTAINER_MAGIC);
    out.extend_from_slice(&0u64.to_le_bytes());
    out.push(kind);
    out.push(0u8);
    out.extend_from_slice(&(orig.len() as u64).to_le_bytes());
    write_varint(&mut out, tab.len());
    out.extend_from_slice(&tab);
    write_varint(&mut out, skeleton.len());
    out.extend_from_slice(&skeleton);
    write_varint(&mut out, payload.len());
    out.extend_from_slice(&payload);
    let total = out.len() as u64;
    out[4..12].copy_from_slice(&total.to_le_bytes());
    Some(out)
}

#[cfg(test)]
pub fn reconstruct_section_blob(blob: &[u8]) -> Result<Vec<u8>, String> {
    reconstruct_section_blob_depth(blob, 0)
}

pub(crate) fn reconstruct_section_blob_depth(blob: &[u8], depth: usize) -> Result<Vec<u8>, String> {
    if depth > 4 {
        return Err("Section container recursion limit exceeded".into());
    }
    if blob.len() < 24 || &blob[0..4] != CONTAINER_MAGIC {
        return Err("Invalid section container magic".into());
    }
    let orig_len_u64 = u64::from_le_bytes(blob[14..22].try_into().unwrap());
    let orig_len = usize::try_from(orig_len_u64).map_err(|_| "Section orig_len overflow")?;
    let mut pos = 22usize;
    let tab_len = read_varint(blob, &mut pos)?;
    if pos.checked_add(tab_len).map_or(true, |e| e > blob.len()) {
        return Err("Truncated section table".into());
    }
    let tab = &blob[pos..pos + tab_len];
    pos += tab_len;

    let skel_len = read_varint(blob, &mut pos)?;
    if pos.checked_add(skel_len).map_or(true, |e| e > blob.len()) {
        return Err("Truncated section skeleton".into());
    }
    let skeleton = &blob[pos..pos + skel_len];
    pos += skel_len;

    let pay_len = read_varint(blob, &mut pos)?;
    if pos.checked_add(pay_len).map_or(true, |e| e > blob.len()) {
        return Err("Truncated section payload".into());
    }
    let payload = &blob[pos..pos + pay_len];

    let mut tp = 0usize;
    let n_spans = read_varint(tab, &mut tp)?;
    let mut out = Vec::with_capacity(orig_len.min(blob.len().saturating_mul(4).max(65536)));
    let mut skel_cur = 0usize;
    let mut orig_cur = 0usize;

    for _ in 0..n_spans {
        if tp >= tab.len() {
            return Err("Truncated section entry".into());
        }
        let mode = tab[tp];
        tp += 1;
        let orig_off = read_varint(tab, &mut tp)?;
        let span_len = read_varint(tab, &mut tp)?;
        let p_off = read_varint(tab, &mut tp)?;
        let p_len = read_varint(tab, &mut tp)?;
        if orig_off < orig_cur || p_off.checked_add(p_len).map_or(true, |e| e > payload.len()) {
            return Err("Section span bounds error".into());
        }
        let gap = orig_off - orig_cur;
        if skel_cur
            .checked_add(gap)
            .map_or(true, |e| e > skeleton.len())
        {
            return Err("Section skeleton underflow".into());
        }
        out.extend_from_slice(&skeleton[skel_cur..skel_cur + gap]);
        skel_cur += gap;
        orig_cur = orig_off;

        let enc = &payload[p_off..p_off + p_len];
        let dec = match mode {
            SEC_RAW => enc.to_vec(),
            SEC_BCJ2_X64 | SEC_BCJ2_X86 => bcj2_x86_decode(enc)?,
            SEC_BCJ2_ARM64 => bcj2_arm64_decode(enc),
            SEC_PDATA_12 => decode_pdata_12(enc),
            SEC_U32_DELTA_1 => decode_u32_table_delta(enc, 1, 0b001),
            SEC_U32_DELTA_2 => decode_u32_table_delta(enc, 2, 0b011),
            SEC_U32_DELTA_3 => decode_u32_table_delta(enc, 3, 0b111),
            SEC_RECURSIVE_CONTAINER => {
                crate::container::reconstruct_container_mt_depth(enc, 1, depth + 1)?
            }
            other => return Err(format!("Unknown section mode {}", other)),
        };
        if dec.len() != span_len {
            return Err("Section decoded length mismatch".into());
        }
        out.extend_from_slice(&dec);
        orig_cur = orig_cur
            .checked_add(span_len)
            .ok_or("Section orig_cur overflow")?;
    }
    out.extend_from_slice(&skeleton[skel_cur..]);
    if out.len() != orig_len {
        return Err("Section blob reconstructed length mismatch".into());
    }
    Ok(out)
}

pub fn try_scan_pe(data: &[u8]) -> Option<Vec<u8>> {
    try_scan_pe_mt(data, 1)
}

pub fn try_scan_pe_mt(data: &[u8], threads: usize) -> Option<Vec<u8>> {
    if data.len() < 4096 || &data[0..2] != b"MZ" {
        return None;
    }
    let pe_off = read_u32_le(data, 0x3C) as usize;
    if pe_off < 0x40 || pe_off + 24 > data.len() || &data[pe_off..pe_off + 4] != b"PE\0\0" {
        return None;
    }
    let machine = read_u16_le(data, pe_off + 4);
    let n_sec = read_u16_le(data, pe_off + 6) as usize;
    let opt_sz = read_u16_le(data, pe_off + 20) as usize;
    let sec_tbl = pe_off + 24 + opt_sz;
    if n_sec == 0 || n_sec > 96 || sec_tbl + n_sec * 40 > data.len() {
        return None;
    }

    let code_mode = match machine {
        0x8664 => SEC_BCJ2_X64,
        0x014C => SEC_BCJ2_X86,
        0xAA64 => SEC_BCJ2_ARM64,
        _ => SEC_RAW,
    };

    let mut spans = Vec::new();
    let mut has_transform = false;
    let mut max_sec_end = 0usize;
    for i in 0..n_sec {
        let so = sec_tbl + i * 40;
        let name = &data[so..so + 8];
        let raw_sz = read_u32_le(data, so + 16) as usize;
        let raw_ptr = read_u32_le(data, so + 20) as usize;
        let chars = read_u32_le(data, so + 36);
        if raw_sz < 256 || raw_ptr == 0 || raw_ptr + raw_sz > data.len() {
            continue;
        }
        if raw_ptr + raw_sz > max_sec_end {
            max_sec_end = raw_ptr + raw_sz;
        }
        let is_code = (chars & 0x2000_0020) != 0;
        let (mode, gid) = if is_code && code_mode != SEC_RAW {
            has_transform = true;
            (code_mode, 1u8)
        } else if name.starts_with(b".pdata") && raw_sz >= 120 {
            has_transform = true;
            (SEC_PDATA_12, 2u8)
        } else if name.starts_with(b".rdata") || name.starts_with(b".rodata") {
            (SEC_RAW, 3u8)
        } else if name.starts_with(b".reloc") {
            (SEC_RAW, 4u8)
        } else if name.starts_with(b".rsrc") && raw_sz >= 4096 {
            let sec_data = &data[raw_ptr..raw_ptr + raw_sz];
            let mut rp = 0usize;
            let mut png_found = false;
            while rp + 64 < sec_data.len() {
                if sec_data[rp] == 0x89 && &sec_data[rp..rp + 8] == b"\x89PNG\r\n\x1a\n" {
                    let mut cp = rp + 8;
                    let mut end_p = None;
                    while cp + 12 <= sec_data.len() {
                        let clen =
                            u32::from_be_bytes(sec_data[cp..cp + 4].try_into().unwrap()) as usize;
                        let ctype = &sec_data[cp + 4..cp + 8];
                        let nxt = cp.saturating_add(12).saturating_add(clen);
                        if nxt > sec_data.len() {
                            break;
                        }
                        cp = nxt;
                        if ctype == b"IEND" {
                            end_p = Some(cp);
                            break;
                        }
                    }
                    if let Some(ep) = end_p {
                        let plen = ep - rp;
                        if plen >= 1024 {
                            if let Some(pblob) = crate::image2d::try_scan_png_v2(&sec_data[rp..ep])
                            {
                                has_transform = true;
                                png_found = true;
                                spans.push(ExeSpan {
                                    orig_off: raw_ptr + rp,
                                    orig_len: plen,
                                    sec_mode: SEC_RECURSIVE_CONTAINER,
                                    group_id: 6,
                                    precomputed: Some(pblob),
                                });
                                rp = ep;
                                continue;
                            }
                        }
                    }
                }
                rp += 1;
            }
            if png_found {
                continue;
            }
            (SEC_RAW, 5u8)
        } else {
            (SEC_RAW, 5u8)
        };
        spans.push(ExeSpan {
            orig_off: raw_ptr,
            orig_len: raw_sz,
            sec_mode: mode,
            group_id: gid,
            precomputed: None,
        });
    }

    if max_sec_end > 0 && data.len().saturating_sub(max_sec_end) >= 4096 {
        let overlay = &data[max_sec_end..];
        if overlay.starts_with(b"PK\x03\x04") {
            if let Some(zblob) = crate::container::try_scan_zip_slice(overlay, threads) {
                has_transform = true;
                spans.push(ExeSpan {
                    orig_off: max_sec_end,
                    orig_len: overlay.len(),
                    sec_mode: SEC_RECURSIVE_CONTAINER,
                    group_id: 6,
                    precomputed: Some(zblob),
                });
            }
        }
    }

    if !has_transform || spans.is_empty() {
        return None;
    }

    spans.sort_by_key(|s| s.orig_off);
    for k in 1..spans.len() {
        if spans[k].orig_off < spans[k - 1].orig_off + spans[k - 1].orig_len {
            return None;
        }
    }
    pack_section_blob(KIND_EXE_SECTIONS, data, spans)
}

pub fn try_scan_elf(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 4096 || &data[0..4] != b"\x7FELF" || data[5] != 1 {
        return None;
    }
    let class = data[4];
    let e_machine = read_u16_le(data, 18);
    let code_mode = match e_machine {
        62 => SEC_BCJ2_X64,
        3 => SEC_BCJ2_X86,
        183 => SEC_BCJ2_ARM64,
        _ => SEC_RAW,
    };
    if code_mode == SEC_RAW {
        return None;
    }

    let mut spans = Vec::new();
    let mut has_code = false;
    if class == 2 && data.len() >= 64 {
        let shoff = read_u64_le(data, 40) as usize;
        let shent = read_u16_le(data, 58) as usize;
        let shnum = read_u16_le(data, 60) as usize;
        if shoff == 0
            || shent < 64
            || shnum == 0
            || shnum > 512
            || shoff + shnum * shent > data.len()
        {
            return None;
        }
        for i in 0..shnum {
            let so = shoff + i * shent;
            let sh_type = read_u32_le(data, so + 4);
            let sh_flags = read_u64_le(data, so + 8);
            let sh_off = read_u64_le(data, so + 24) as usize;
            let sh_sz = read_u64_le(data, so + 32) as usize;
            if sh_type == 8 || sh_sz < 256 || sh_off + sh_sz > data.len() {
                continue;
            }
            let is_exec = (sh_flags & 0x4) != 0;
            let (mode, gid) = if is_exec {
                has_code = true;
                (code_mode, 1u8)
            } else if sh_type == 3 {
                (SEC_RAW, 2u8)
            } else if sh_type == 4 || sh_type == 9 {
                (SEC_RAW, 3u8)
            } else {
                (SEC_RAW, 4u8)
            };
            spans.push(ExeSpan {
                orig_off: sh_off,
                orig_len: sh_sz,
                sec_mode: mode,
                group_id: gid,
                precomputed: None,
            });
        }
    } else if class == 1 && data.len() >= 52 {
        let shoff = read_u32_le(data, 32) as usize;
        let shent = read_u16_le(data, 46) as usize;
        let shnum = read_u16_le(data, 48) as usize;
        if shoff == 0
            || shent < 40
            || shnum == 0
            || shnum > 512
            || shoff + shnum * shent > data.len()
        {
            return None;
        }
        for i in 0..shnum {
            let so = shoff + i * shent;
            let sh_type = read_u32_le(data, so + 4);
            let sh_flags = read_u32_le(data, so + 8);
            let sh_off = read_u32_le(data, so + 16) as usize;
            let sh_sz = read_u32_le(data, so + 20) as usize;
            if sh_type == 8 || sh_sz < 256 || sh_off + sh_sz > data.len() {
                continue;
            }
            let is_exec = (sh_flags & 0x4) != 0;
            let (mode, gid) = if is_exec {
                has_code = true;
                (code_mode, 1u8)
            } else {
                (SEC_RAW, 3u8)
            };
            spans.push(ExeSpan {
                orig_off: sh_off,
                orig_len: sh_sz,
                sec_mode: mode,
                group_id: gid,
                precomputed: None,
            });
        }
    } else {
        return None;
    }

    if !has_code {
        return None;
    }
    spans.sort_by_key(|s| s.orig_off);
    for k in 1..spans.len() {
        if spans[k].orig_off < spans[k - 1].orig_off + spans[k - 1].orig_len {
            return None;
        }
    }
    pack_section_blob(KIND_EXE_SECTIONS, data, spans)
}

pub fn try_scan_macho64(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 4096 || &data[0..4] != b"\xCF\xFA\xED\xFE" {
        return None;
    }
    let cputype = read_u32_le(data, 4);
    let ncmds = read_u32_le(data, 16) as usize;
    let code_mode = match cputype {
        0x0100_0007 => SEC_BCJ2_X64,
        0x0100_000C => SEC_BCJ2_ARM64,
        _ => return None,
    };
    let mut pos = 32usize;
    let mut spans = Vec::new();
    let mut has_code = false;
    for _ in 0..ncmds.min(256) {
        if pos + 8 > data.len() {
            break;
        }
        let cmd = read_u32_le(data, pos);
        let cmdsize = read_u32_le(data, pos + 4) as usize;
        if cmdsize < 8 || pos + cmdsize > data.len() {
            break;
        }
        if cmd == 0x19 && cmdsize >= 72 {
            let nsects = read_u32_le(data, pos + 64) as usize;
            let mut sp = pos + 72;
            for _ in 0..nsects.min(128) {
                if sp + 80 > pos + cmdsize {
                    break;
                }
                let sectname = &data[sp..sp + 16];
                let sz = read_u64_le(data, sp + 40) as usize;
                let off = read_u32_le(data, sp + 48) as usize;
                let flags = read_u32_le(data, sp + 64);
                if sz >= 256 && off > 0 && off + sz <= data.len() {
                    let is_code = (flags & 0x8000_0400) != 0 || sectname.starts_with(b"__text\0");
                    if is_code {
                        has_code = true;
                        spans.push(ExeSpan {
                            orig_off: off,
                            orig_len: sz,
                            sec_mode: code_mode,
                            group_id: 1,
                            precomputed: None,
                        });
                    }
                }
                sp += 80;
            }
        }
        pos += cmdsize;
    }
    if !has_code {
        return None;
    }
    spans.sort_by_key(|s| s.orig_off);
    for k in 1..spans.len() {
        if spans[k].orig_off < spans[k - 1].orig_off + spans[k - 1].orig_len {
            return None;
        }
    }
    pack_section_blob(KIND_EXE_SECTIONS, data, spans)
}

pub fn try_scan_dex(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 2048 || &data[0..4] != b"dex\n" || data[7] != 0 {
        return None;
    }
    let file_size = read_u32_le(data, 32) as usize;
    let hdr_size = read_u32_le(data, 36) as usize;
    if file_size != data.len() || hdr_size != 0x70 {
        return None;
    }

    let str_sz = read_u32_le(data, 56) as usize;
    let str_off = read_u32_le(data, 60) as usize;
    let typ_sz = read_u32_le(data, 64) as usize;
    let typ_off = read_u32_le(data, 68) as usize;
    let pro_sz = read_u32_le(data, 72) as usize;
    let pro_off = read_u32_le(data, 76) as usize;
    let fld_sz = read_u32_le(data, 80) as usize;
    let fld_off = read_u32_le(data, 84) as usize;
    let mth_sz = read_u32_le(data, 88) as usize;
    let mth_off = read_u32_le(data, 92) as usize;

    let mut spans = Vec::new();
    let mut add = |off: usize, len: usize, mode: u8, gid: u8| {
        if len >= 64 && off >= 0x70 && off + len <= data.len() {
            spans.push(ExeSpan {
                orig_off: off,
                orig_len: len,
                sec_mode: mode,
                group_id: gid,
                precomputed: None,
            });
        }
    };
    add(str_off, str_sz.saturating_mul(4), SEC_U32_DELTA_1, 1);
    add(typ_off, typ_sz.saturating_mul(4), SEC_U32_DELTA_1, 2);
    add(pro_off, pro_sz.saturating_mul(12), SEC_U32_DELTA_3, 3);
    add(fld_off, fld_sz.saturating_mul(8), SEC_U32_DELTA_2, 4);
    add(mth_off, mth_sz.saturating_mul(8), SEC_U32_DELTA_2, 5);

    if spans.is_empty() {
        return None;
    }
    spans.sort_by_key(|s| s.orig_off);
    for k in 1..spans.len() {
        if spans[k].orig_off < spans[k - 1].orig_off + spans[k - 1].orig_len {
            return None;
        }
    }
    pack_section_blob(KIND_DEX, data, spans)
}

pub fn try_scan_wasm(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 1024 || &data[0..8] != b"\x00asm\x01\x00\x00\x00" {
        return None;
    }
    let mut pos = 8usize;
    let mut spans = Vec::new();
    while pos < data.len() {
        let sec_id = data[pos];
        pos += 1;
        let sec_len = read_varint(data, &mut pos).ok()?;
        if pos + sec_len > data.len() {
            return None;
        }
        if sec_len >= 128 {
            let gid = match sec_id {
                10 => 1,
                11 => 2,
                0 => 3,
                _ => 4,
            };
            spans.push(ExeSpan {
                orig_off: pos,
                orig_len: sec_len,
                sec_mode: SEC_RAW,
                group_id: gid,
                precomputed: None,
            });
        }
        pos += sec_len;
    }
    if spans.len() < 2 {
        return None;
    }
    pack_section_blob(KIND_WASM, data, spans)
}

pub fn try_scan_java_class(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 512 || &data[0..4] != b"\xCA\xFE\xBA\xBE" {
        return None;
    }
    let major = u16::from_be_bytes([data[6], data[7]]);
    if !(45..=76).contains(&major) {
        return None;
    }
    let cp_count = u16::from_be_bytes([data[8], data[9]]) as usize;
    if cp_count < 8 {
        return None;
    }
    let mut pos = 10usize;
    let mut spans = Vec::new();
    let mut idx = 1usize;
    while idx < cp_count && pos < data.len() {
        let tag = data[pos];
        pos += 1;
        match tag {
            1 => {
                if pos + 2 > data.len() {
                    return None;
                }
                let len = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
                pos += 2;
                if pos + len > data.len() {
                    return None;
                }
                if len >= 4 {
                    spans.push(ExeSpan {
                        orig_off: pos,
                        orig_len: len,
                        sec_mode: SEC_RAW,
                        group_id: 1,
                        precomputed: None,
                    });
                }
                pos += len;
            }
            3 | 4 | 9 | 10 | 11 | 12 | 17 | 18 => pos += 4,
            5 | 6 => {
                pos += 8;
                idx += 1;
            }
            7 | 8 | 16 | 19 | 20 => pos += 2,
            15 => pos += 3,
            _ => return None,
        }
        idx += 1;
    }
    if spans.len() < 8 {
        return None;
    }
    pack_section_blob(KIND_CLASS, data, spans)
}

pub fn try_scan_tar(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 1536 || (&data[257..263] != b"ustar\0" && &data[257..263] != b"ustar ") {
        return None;
    }
    let mut pos = 0usize;
    let mut spans = Vec::new();
    while pos + 512 <= data.len() {
        let hdr = &data[pos..pos + 512];
        if hdr.iter().all(|&b| b == 0) {
            break;
        }
        if &hdr[257..262] != b"ustar" {
            return None;
        }

        let sz_str = std::str::from_utf8(&hdr[124..136])
            .ok()?
            .trim_matches(|c: char| c == '\0' || c == ' ');
        let sz = usize::from_str_radix(sz_str, 8).unwrap_or(0);
        let typeflag = hdr[156];
        let name_end = hdr[0..100].iter().position(|&b| b == 0).unwrap_or(100);
        let name = &hdr[0..name_end];
        let data_off = pos + 512;
        let padded = (sz + 511) & !511;
        if data_off + padded > data.len() {
            return None;
        }
        if (typeflag == b'0' || typeflag == 0) && sz >= 64 {
            let gid = tar_ext_group(name);
            spans.push(ExeSpan {
                orig_off: data_off,
                orig_len: sz,
                sec_mode: SEC_RAW,
                group_id: gid,
                precomputed: None,
            });
        }
        pos = data_off + padded;
    }
    if spans.len() < 2 {
        return None;
    }
    pack_section_blob(KIND_TAR, data, spans)
}

fn tar_ext_group(name: &[u8]) -> u8 {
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
        b"c" | b"h" | b"cpp" | b"rs" | b"py" | b"js" | b"ts" | b"java" | b"cs" | b"go" => 1,
        b"txt" | b"md" | b"json" | b"xml" | b"html" | b"css" | b"csv" | b"yaml" | b"toml" => 2,
        b"exe" | b"dll" | b"so" | b"dylib" | b"wasm" => 3,
        b"png" | b"bmp" | b"tga" | b"tif" | b"tiff" => 4,
        _ => 5,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fxhash::SplitMix64;

    #[test]
    fn test_bcj2_x64_and_arm64_unconditional_bijection() {
        let mut rng = SplitMix64::new(0xBC12);
        let mut code = Vec::with_capacity(8192);
        for i in 0..400u32 {
            code.push(0xE8);
            code.extend_from_slice(&(0x0010_0000i32 - (i as i32 * 20)).to_le_bytes());
            code.extend_from_slice(&[0x48, 0x8B, 0x05]);
            code.extend_from_slice(&(0x0020_0000i32 - (i as i32 * 20)).to_le_bytes());
            code.extend_from_slice(&[0x0F, 0x84]);
            code.extend_from_slice(&0x0000_0120u32.to_le_bytes());
            code.extend_from_slice(&[0xFF, 0x15]);
            code.extend_from_slice(&0x0004_0000u32.to_le_bytes());
        }

        for _ in 0..2048 {
            code.push((rng.next_u64() & 0xFF) as u8);
        }

        code.extend_from_slice(&[
            0x48, 0x8B, 0xE8, 0x05, 0x0F, 0x0F, 0x80, 0xFF, 0x15, 0x48, 0x8B, 0x05,
        ]);

        let enc64 = bcj2_x86_encode(&code, true);
        assert_eq!(bcj2_x86_decode(&enc64).unwrap(), code);
        let enc32 = bcj2_x86_encode(&code, false);
        assert_eq!(bcj2_x86_decode(&enc32).unwrap(), code);

        let mut arm = Vec::with_capacity(4096);
        for _ in 0..1024 {
            arm.extend_from_slice(&(rng.next_u64() as u32).to_le_bytes());
        }
        let e_arm = bcj2_arm64_encode(&arm);
        assert_eq!(bcj2_arm64_decode(&e_arm), arm);

        let mut pdata = Vec::new();
        for i in 0..200u32 {
            pdata.extend_from_slice(&(0x1000 + i * 64).to_le_bytes());
            pdata.extend_from_slice(&(0x1000 + i * 64 + 48).to_le_bytes());
            pdata.extend_from_slice(&(0x80000 + i * 16).to_le_bytes());
        }
        let ep = encode_pdata_12(&pdata);
        assert_eq!(decode_pdata_12(&ep), pdata);
    }

    #[test]
    fn test_dex_and_java_class_roundtrip() {
        let mut dex = vec![0u8; 4096];
        dex[0..8].copy_from_slice(b"dex\n039\0");
        dex[32..36].copy_from_slice(&(4096u32).to_le_bytes());
        dex[36..40].copy_from_slice(&(0x70u32).to_le_bytes());
        dex[56..60].copy_from_slice(&(128u32).to_le_bytes());
        dex[60..64].copy_from_slice(&(0x70u32).to_le_bytes());
        for i in 0..128u32 {
            let off = 0x70 + (i as usize) * 4;
            dex[off..off + 4].copy_from_slice(&(1024 + i * 12).to_le_bytes());
        }
        let blob = try_scan_dex(&dex).expect("DEX detect");
        assert_eq!(reconstruct_section_blob(&blob).unwrap(), dex);

        let mut cls = Vec::new();
        cls.extend_from_slice(b"\xCA\xFE\xBA\xBE\x00\x00\x00\x3D");
        cls.extend_from_slice(&21u16.to_be_bytes());
        for i in 0..20 {
            let s = format!("com/velzip/ai/TestClassMethod_{}", i);
            cls.push(1u8);
            cls.extend_from_slice(&(s.len() as u16).to_be_bytes());
            cls.extend_from_slice(s.as_bytes());
        }
        cls.extend_from_slice(&[0u8; 128]);
        let cblob = try_scan_java_class(&cls).expect("Java .class detect");
        assert_eq!(reconstruct_section_blob(&cblob).unwrap(), cls);
    }
}

use crate::container::CONTAINER_MAGIC;

pub const KIND_SAFETENSORS: u8 = 8;
pub const KIND_NPY: u8 = 9;
pub const KIND_GGUF: u8 = 10;
pub const KIND_FITS: u8 = 11;

pub const TMODE_RAW: u8 = 0;
pub const TMODE_SHUF: u8 = 1;
pub const TMODE_ROTL1_SHUF: u8 = 2;
pub const TMODE_ORD_DELTA_SHUF: u8 = 3;
pub const TMODE_INT_DELTA_SHUF: u8 = 4;
pub const TMODE_ORD_DELTA_BE: u8 = 6;
pub const TMODE_GGUF_SB: u8 = 7;

#[inline(always)]
pub fn f32_to_ord(bits: u32) -> u32 {
    if (bits & 0x8000_0000) != 0 {
        !bits
    } else {
        bits ^ 0x8000_0000
    }
}

#[inline(always)]
pub fn ord_to_f32(ord: u32) -> u32 {
    if (ord & 0x8000_0000) != 0 {
        ord ^ 0x8000_0000
    } else {
        !ord
    }
}

#[inline(always)]
pub fn zigzag_i32(d: i32) -> u32 {
    ((d << 1) ^ (d >> 31)) as u32
}

#[inline(always)]
pub fn unzigzag_u32(u: u32) -> i32 {
    ((u >> 1) as i32) ^ (-((u & 1) as i32))
}

#[inline(always)]
pub fn zigzag_i16(d: i16) -> u16 {
    ((d << 1) ^ (d >> 15)) as u16
}

#[inline(always)]
pub fn unzigzag_u16(u: u16) -> i16 {
    ((u >> 1) as i16) ^ (-((u & 1) as i16))
}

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
            return Err("Tensor varint EOF".into());
        }
        let b = data[*pos];
        *pos += 1;
        res |= ((b & 0x7F) as usize) << shift;
        if (b & 0x80) == 0 {
            return Ok(res);
        }
        shift += 7;
        if shift > 56 {
            return Err("Tensor varint overflow".into());
        }
    }
}

pub fn transpose_4b_msb(src: &[u8], p3: &mut [u8], p2: &mut [u8], p1: &mut [u8], p0: &mut [u8]) {
    let n = src.len() / 4;
    assert!(p0.len() >= n && p1.len() >= n && p2.len() >= n && p3.len() >= n);
    let mut i = 0usize;

    #[cfg(all(target_arch = "x86_64", target_feature = "avx2"))]
    unsafe {
        use std::arch::x86_64::*;

        let shuf = _mm256_setr_epi8(
            0, 4, 8, 12, 1, 5, 9, 13, 2, 6, 10, 14, 3, 7, 11, 15, 0, 4, 8, 12, 1, 5, 9, 13, 2, 6,
            10, 14, 3, 7, 11, 15,
        );
        let perm = _mm256_setr_epi32(0, 4, 1, 5, 2, 6, 3, 7);
        let mut tmp = [0u8; 32];
        while i + 8 <= n {
            let v = _mm256_loadu_si256(src.as_ptr().add(i * 4) as *const __m256i);
            let s = _mm256_shuffle_epi8(v, shuf);
            let p = _mm256_permutevar8x32_epi32(s, perm);
            _mm256_storeu_si256(tmp.as_mut_ptr() as *mut __m256i, p);
            p0[i..i + 8].copy_from_slice(&tmp[0..8]);
            p1[i..i + 8].copy_from_slice(&tmp[8..16]);
            p2[i..i + 8].copy_from_slice(&tmp[16..24]);
            p3[i..i + 8].copy_from_slice(&tmp[24..32]);
            i += 8;
        }
    }

    while i < n {
        let base = i * 4;
        p0[i] = src[base];
        p1[i] = src[base + 1];
        p2[i] = src[base + 2];
        p3[i] = src[base + 3];
        i += 1;
    }
}

pub fn untranspose_4b_msb(p3: &[u8], p2: &[u8], p1: &[u8], p0: &[u8], dst: &mut [u8]) {
    let n = p0.len();
    assert!(p1.len() >= n && p2.len() >= n && p3.len() >= n && dst.len() >= n.saturating_mul(4));
    let mut i = 0usize;

    #[cfg(all(target_arch = "x86_64", target_feature = "avx2"))]
    unsafe {
        use std::arch::x86_64::*;
        while i + 8 <= n {
            let b0 = _mm_loadl_epi64(p0.as_ptr().add(i) as *const __m128i);
            let b1 = _mm_loadl_epi64(p1.as_ptr().add(i) as *const __m128i);
            let b2 = _mm_loadl_epi64(p2.as_ptr().add(i) as *const __m128i);
            let b3 = _mm_loadl_epi64(p3.as_ptr().add(i) as *const __m128i);
            let lo01 = _mm_unpacklo_epi8(b0, b1);
            let lo23 = _mm_unpacklo_epi8(b2, b3);
            let r0 = _mm_unpacklo_epi16(lo01, lo23);
            let r1 = _mm_unpackhi_epi16(lo01, lo23);
            _mm_storeu_si128(dst.as_mut_ptr().add(i * 4) as *mut __m128i, r0);
            _mm_storeu_si128(dst.as_mut_ptr().add(i * 4 + 16) as *mut __m128i, r1);
            i += 8;
        }
    }

    while i < n {
        let base = i * 4;
        dst[base] = p0[i];
        dst[base + 1] = p1[i];
        dst[base + 2] = p2[i];
        dst[base + 3] = p3[i];
        i += 1;
    }
}

pub fn rotl1_transpose_4b(src: &[u8], p3: &mut [u8], p2: &mut [u8], p1: &mut [u8], p0: &mut [u8]) {
    let n = src.len() / 4;
    assert!(p0.len() >= n && p1.len() >= n && p2.len() >= n && p3.len() >= n);
    let mut i = 0usize;

    #[cfg(all(target_arch = "x86_64", target_feature = "avx2"))]
    unsafe {
        use std::arch::x86_64::*;
        let shuf = _mm256_setr_epi8(
            0, 4, 8, 12, 1, 5, 9, 13, 2, 6, 10, 14, 3, 7, 11, 15, 0, 4, 8, 12, 1, 5, 9, 13, 2, 6,
            10, 14, 3, 7, 11, 15,
        );
        let perm = _mm256_setr_epi32(0, 4, 1, 5, 2, 6, 3, 7);
        let mut tmp = [0u8; 32];
        while i + 8 <= n {
            let v = _mm256_loadu_si256(src.as_ptr().add(i * 4) as *const __m256i);
            let rot = _mm256_or_si256(_mm256_slli_epi32(v, 1), _mm256_srli_epi32(v, 31));
            let s = _mm256_shuffle_epi8(rot, shuf);
            let p = _mm256_permutevar8x32_epi32(s, perm);
            _mm256_storeu_si256(tmp.as_mut_ptr() as *mut __m256i, p);
            p0[i..i + 8].copy_from_slice(&tmp[0..8]);
            p1[i..i + 8].copy_from_slice(&tmp[8..16]);
            p2[i..i + 8].copy_from_slice(&tmp[16..24]);
            p3[i..i + 8].copy_from_slice(&tmp[24..32]);
            i += 8;
        }
    }

    while i < n {
        let u = u32::from_le_bytes([src[i * 4], src[i * 4 + 1], src[i * 4 + 2], src[i * 4 + 3]])
            .rotate_left(1);
        let b = u.to_le_bytes();
        p0[i] = b[0];
        p1[i] = b[1];
        p2[i] = b[2];
        p3[i] = b[3];
        i += 1;
    }
}

pub fn rotl1_untranspose_4b(p3: &[u8], p2: &[u8], p1: &[u8], p0: &[u8], dst: &mut [u8]) {
    let n = p0.len();
    for i in 0..n {
        let u = u32::from_le_bytes([p0[i], p1[i], p2[i], p3[i]]).rotate_right(1);
        dst[i * 4..i * 4 + 4].copy_from_slice(&u.to_le_bytes());
    }
}

pub fn rotl1_transpose_2b(src: &[u8], hi: &mut [u8], lo: &mut [u8]) {
    let n = src.len() / 2;
    for i in 0..n {
        let u = u16::from_le_bytes([src[i * 2], src[i * 2 + 1]]).rotate_left(1);
        let b = u.to_le_bytes();
        lo[i] = b[0];
        hi[i] = b[1];
    }
}

pub fn rotl1_untranspose_2b(hi: &[u8], lo: &[u8], dst: &mut [u8]) {
    let n = lo.len();
    for i in 0..n {
        let u = u16::from_le_bytes([lo[i], hi[i]]).rotate_right(1);
        dst[i * 2..i * 2 + 2].copy_from_slice(&u.to_le_bytes());
    }
}

#[inline]
fn quick_plane_score(slice: &[u8]) -> u64 {
    let n = slice.len().min(4096);
    if n < 32 {
        return u64::MAX;
    }
    let mut cnt = [0u32; 256];
    for &b in &slice[..n] {
        cnt[b as usize] += 1;
    }

    let mut sum_sq = 0u64;
    for &c in &cnt {
        sum_sq += (c as u64) * (c as u64);
    }
    sum_sq
}

pub fn choose_f32_mode(raw: &[u8]) -> u8 {
    let n_elems = (raw.len() / 4).min(2048);
    if n_elems < 64 {
        return TMODE_ROTL1_SHUF;
    }
    let mut r3 = vec![0u8; n_elems];
    let mut r2 = vec![0u8; n_elems];
    let mut d3 = vec![0u8; n_elems];
    let mut d2 = vec![0u8; n_elems];
    let mut prev = 0u32;
    for i in 0..n_elems {
        let u = u32::from_le_bytes([raw[i * 4], raw[i * 4 + 1], raw[i * 4 + 2], raw[i * 4 + 3]]);
        let rot = u.rotate_left(1);
        r3[i] = (rot >> 24) as u8;
        r2[i] = (rot >> 16) as u8;

        let ord = f32_to_ord(u);
        let diff = ord.wrapping_sub(prev) as i32;
        prev = ord;
        let zz = zigzag_i32(diff);
        d3[i] = (zz >> 24) as u8;
        d2[i] = (zz >> 16) as u8;
    }
    let score_rot = quick_plane_score(&r3) + quick_plane_score(&r2);
    let score_ord = quick_plane_score(&d3) + quick_plane_score(&d2);
    if score_ord > score_rot + (score_rot >> 3) {
        TMODE_ORD_DELTA_SHUF
    } else {
        TMODE_ROTL1_SHUF
    }
}

fn encode_tensor_split(
    raw: &[u8],
    mode: u8,
    elem_size: usize,
    hi_out: &mut Vec<u8>,
    lo_out: &mut Vec<u8>,
) {
    match mode {
        TMODE_RAW => {
            lo_out.extend_from_slice(raw);
        }
        TMODE_ROTL1_SHUF if elem_size == 4 => {
            let n = raw.len() / 4;
            let mut p3 = vec![0u8; n];
            let mut p2 = vec![0u8; n];
            let mut p1 = vec![0u8; n];
            let mut p0 = vec![0u8; n];
            rotl1_transpose_4b(raw, &mut p3, &mut p2, &mut p1, &mut p0);
            hi_out.extend_from_slice(&p3);
            lo_out.extend_from_slice(&p2);
            lo_out.extend_from_slice(&p1);
            lo_out.extend_from_slice(&p0);
            lo_out.extend_from_slice(&raw[n * 4..]);
        }
        TMODE_ROTL1_SHUF if elem_size == 2 => {
            let n = raw.len() / 2;
            let mut hi = vec![0u8; n];
            let mut lo = vec![0u8; n];
            rotl1_transpose_2b(raw, &mut hi, &mut lo);
            hi_out.extend_from_slice(&hi);
            lo_out.extend_from_slice(&lo);
            lo_out.extend_from_slice(&raw[n * 2..]);
        }
        TMODE_ORD_DELTA_SHUF if elem_size == 4 => {
            let n = raw.len() / 4;
            let mut p3 = vec![0u8; n];
            let mut p2 = vec![0u8; n];
            let mut p1 = vec![0u8; n];
            let mut p0 = vec![0u8; n];
            let mut prev = 0u32;
            for i in 0..n {
                let u = u32::from_le_bytes([
                    raw[i * 4],
                    raw[i * 4 + 1],
                    raw[i * 4 + 2],
                    raw[i * 4 + 3],
                ]);
                let ord = f32_to_ord(u);
                let zz = zigzag_i32(ord.wrapping_sub(prev) as i32);
                prev = ord;
                p3[i] = (zz >> 24) as u8;
                p2[i] = (zz >> 16) as u8;
                p1[i] = (zz >> 8) as u8;
                p0[i] = zz as u8;
            }
            hi_out.extend_from_slice(&p3);
            hi_out.extend_from_slice(&p2);
            lo_out.extend_from_slice(&p1);
            lo_out.extend_from_slice(&p0);
            lo_out.extend_from_slice(&raw[n * 4..]);
        }
        TMODE_ORD_DELTA_BE if elem_size == 4 => {
            let n = raw.len() / 4;
            let mut p3 = vec![0u8; n];
            let mut p2 = vec![0u8; n];
            let mut p1 = vec![0u8; n];
            let mut p0 = vec![0u8; n];
            let mut prev = 0u32;
            for i in 0..n {
                let u = u32::from_be_bytes([
                    raw[i * 4],
                    raw[i * 4 + 1],
                    raw[i * 4 + 2],
                    raw[i * 4 + 3],
                ]);
                let ord = f32_to_ord(u);
                let zz = zigzag_i32(ord.wrapping_sub(prev) as i32);
                prev = ord;
                p3[i] = (zz >> 24) as u8;
                p2[i] = (zz >> 16) as u8;
                p1[i] = (zz >> 8) as u8;
                p0[i] = zz as u8;
            }
            hi_out.extend_from_slice(&p3);
            hi_out.extend_from_slice(&p2);
            lo_out.extend_from_slice(&p1);
            lo_out.extend_from_slice(&p0);
            lo_out.extend_from_slice(&raw[n * 4..]);
        }
        TMODE_SHUF if elem_size == 2 => {
            let n = raw.len() / 2;
            let h_start = hi_out.len();
            let l_start = lo_out.len();
            hi_out.resize(h_start + n, 0);
            lo_out.resize(l_start + n, 0);
            for i in 0..n {
                lo_out[l_start + i] = raw[i * 2];
                hi_out[h_start + i] = raw[i * 2 + 1];
            }
            lo_out.extend_from_slice(&raw[n * 2..]);
        }
        TMODE_SHUF if elem_size == 4 => {
            let n = raw.len() / 4;
            let mut p3 = vec![0u8; n];
            let mut p2 = vec![0u8; n];
            let mut p1 = vec![0u8; n];
            let mut p0 = vec![0u8; n];
            transpose_4b_msb(raw, &mut p3, &mut p2, &mut p1, &mut p0);
            hi_out.extend_from_slice(&p3);
            lo_out.extend_from_slice(&p2);
            lo_out.extend_from_slice(&p1);
            lo_out.extend_from_slice(&p0);
            lo_out.extend_from_slice(&raw[n * 4..]);
        }
        TMODE_SHUF if elem_size == 8 => {
            let n = raw.len() / 8;
            for p in [7usize, 6] {
                for i in 0..n {
                    hi_out.push(raw[i * 8 + p]);
                }
            }
            for p in (0..6usize).rev() {
                for i in 0..n {
                    lo_out.push(raw[i * 8 + p]);
                }
            }
            lo_out.extend_from_slice(&raw[n * 8..]);
        }
        TMODE_INT_DELTA_SHUF if elem_size == 2 => {
            let n = raw.len() / 2;
            let mut hi = vec![0u8; n];
            let mut lo = vec![0u8; n];
            let mut prev = 0i16;
            for i in 0..n {
                let v = i16::from_le_bytes([raw[i * 2], raw[i * 2 + 1]]);
                let zz = zigzag_i16(v.wrapping_sub(prev));
                prev = v;
                hi[i] = (zz >> 8) as u8;
                lo[i] = zz as u8;
            }
            hi_out.extend_from_slice(&hi);
            lo_out.extend_from_slice(&lo);
            lo_out.extend_from_slice(&raw[n * 2..]);
        }
        TMODE_INT_DELTA_SHUF if elem_size == 4 => {
            let n = raw.len() / 4;
            let mut p3 = vec![0u8; n];
            let mut p2 = vec![0u8; n];
            let mut p1 = vec![0u8; n];
            let mut p0 = vec![0u8; n];
            let mut prev = 0i32;
            for i in 0..n {
                let v = i32::from_le_bytes([
                    raw[i * 4],
                    raw[i * 4 + 1],
                    raw[i * 4 + 2],
                    raw[i * 4 + 3],
                ]);
                let zz = zigzag_i32(v.wrapping_sub(prev));
                prev = v;
                p3[i] = (zz >> 24) as u8;
                p2[i] = (zz >> 16) as u8;
                p1[i] = (zz >> 8) as u8;
                p0[i] = zz as u8;
            }
            hi_out.extend_from_slice(&p3);
            hi_out.extend_from_slice(&p2);
            lo_out.extend_from_slice(&p1);
            lo_out.extend_from_slice(&p0);
            lo_out.extend_from_slice(&raw[n * 4..]);
        }
        _ => {
            lo_out.extend_from_slice(raw);
        }
    }
}

fn decode_tensor_split(
    orig_len: usize,
    mode: u8,
    elem_size: usize,
    hi_buf: &[u8],
    hi_pos: &mut usize,
    lo_buf: &[u8],
    lo_pos: &mut usize,
) -> Result<Vec<u8>, String> {
    fn take<'a>(buf: &'a [u8], pos: &mut usize, len: usize) -> Result<&'a [u8], String> {
        if *pos + len > buf.len() {
            return Err("Tensor plane underflow".into());
        }
        let s = &buf[*pos..*pos + len];
        *pos += len;
        Ok(s)
    }

    match mode {
        TMODE_RAW => Ok(take(lo_buf, lo_pos, orig_len)?.to_vec()),
        TMODE_ROTL1_SHUF if elem_size == 4 => {
            let n = orig_len / 4;
            let rem = orig_len - n * 4;
            let p3 = take(hi_buf, hi_pos, n)?;
            let p2 = take(lo_buf, lo_pos, n)?;
            let p1 = take(lo_buf, lo_pos, n)?;
            let p0 = take(lo_buf, lo_pos, n)?;
            let tail = take(lo_buf, lo_pos, rem)?;
            let mut out = vec![0u8; orig_len];
            rotl1_untranspose_4b(p3, p2, p1, p0, &mut out[..n * 4]);
            out[n * 4..].copy_from_slice(tail);
            Ok(out)
        }
        TMODE_ROTL1_SHUF if elem_size == 2 => {
            let n = orig_len / 2;
            let rem = orig_len - n * 2;
            let hi = take(hi_buf, hi_pos, n)?;
            let lo = take(lo_buf, lo_pos, n)?;
            let tail = take(lo_buf, lo_pos, rem)?;
            let mut out = vec![0u8; orig_len];
            rotl1_untranspose_2b(hi, lo, &mut out[..n * 2]);
            out[n * 2..].copy_from_slice(tail);
            Ok(out)
        }
        TMODE_ORD_DELTA_SHUF if elem_size == 4 => {
            let n = orig_len / 4;
            let rem = orig_len - n * 4;
            let p3 = take(hi_buf, hi_pos, n)?;
            let p2 = take(hi_buf, hi_pos, n)?;
            let p1 = take(lo_buf, lo_pos, n)?;
            let p0 = take(lo_buf, lo_pos, n)?;
            let tail = take(lo_buf, lo_pos, rem)?;
            let mut out = vec![0u8; orig_len];
            let mut prev = 0u32;
            for i in 0..n {
                let zz = ((p3[i] as u32) << 24)
                    | ((p2[i] as u32) << 16)
                    | ((p1[i] as u32) << 8)
                    | (p0[i] as u32);
                let ord = prev.wrapping_add(unzigzag_u32(zz) as u32);
                prev = ord;
                out[i * 4..i * 4 + 4].copy_from_slice(&ord_to_f32(ord).to_le_bytes());
            }
            out[n * 4..].copy_from_slice(tail);
            Ok(out)
        }
        TMODE_ORD_DELTA_BE if elem_size == 4 => {
            let n = orig_len / 4;
            let rem = orig_len - n * 4;
            let p3 = take(hi_buf, hi_pos, n)?;
            let p2 = take(hi_buf, hi_pos, n)?;
            let p1 = take(lo_buf, lo_pos, n)?;
            let p0 = take(lo_buf, lo_pos, n)?;
            let tail = take(lo_buf, lo_pos, rem)?;
            let mut out = vec![0u8; orig_len];
            let mut prev = 0u32;
            for i in 0..n {
                let zz = ((p3[i] as u32) << 24)
                    | ((p2[i] as u32) << 16)
                    | ((p1[i] as u32) << 8)
                    | (p0[i] as u32);
                let ord = prev.wrapping_add(unzigzag_u32(zz) as u32);
                prev = ord;
                out[i * 4..i * 4 + 4].copy_from_slice(&ord_to_f32(ord).to_be_bytes());
            }
            out[n * 4..].copy_from_slice(tail);
            Ok(out)
        }
        TMODE_SHUF if elem_size == 2 => {
            let n = orig_len / 2;
            let rem = orig_len - n * 2;
            let hi = take(hi_buf, hi_pos, n)?;
            let lo = take(lo_buf, lo_pos, n)?;
            let tail = take(lo_buf, lo_pos, rem)?;
            let mut out = vec![0u8; orig_len];
            for i in 0..n {
                out[i * 2] = lo[i];
                out[i * 2 + 1] = hi[i];
            }
            out[n * 2..].copy_from_slice(tail);
            Ok(out)
        }
        TMODE_SHUF if elem_size == 4 => {
            let n = orig_len / 4;
            let rem = orig_len - n * 4;
            let p3 = take(hi_buf, hi_pos, n)?;
            let p2 = take(lo_buf, lo_pos, n)?;
            let p1 = take(lo_buf, lo_pos, n)?;
            let p0 = take(lo_buf, lo_pos, n)?;
            let tail = take(lo_buf, lo_pos, rem)?;
            let mut out = vec![0u8; orig_len];
            untranspose_4b_msb(p3, p2, p1, p0, &mut out[..n * 4]);
            out[n * 4..].copy_from_slice(tail);
            Ok(out)
        }
        TMODE_SHUF if elem_size == 8 => {
            let n = orig_len / 8;
            let rem = orig_len - n * 8;
            let p7 = take(hi_buf, hi_pos, n)?;
            let p6 = take(hi_buf, hi_pos, n)?;
            let mut lo_planes = [&lo_buf[0..0]; 6];
            for k in 0..6 {
                lo_planes[k] = take(lo_buf, lo_pos, n)?;
            }
            let tail = take(lo_buf, lo_pos, rem)?;
            let mut out = vec![0u8; orig_len];
            for i in 0..n {
                let b = i * 8;
                out[b + 7] = p7[i];
                out[b + 6] = p6[i];
                out[b + 5] = lo_planes[0][i];
                out[b + 4] = lo_planes[1][i];
                out[b + 3] = lo_planes[2][i];
                out[b + 2] = lo_planes[3][i];
                out[b + 1] = lo_planes[4][i];
                out[b] = lo_planes[5][i];
            }
            out[n * 8..].copy_from_slice(tail);
            Ok(out)
        }
        TMODE_INT_DELTA_SHUF if elem_size == 2 => {
            let n = orig_len / 2;
            let rem = orig_len - n * 2;
            let hi = take(hi_buf, hi_pos, n)?;
            let lo = take(lo_buf, lo_pos, n)?;
            let tail = take(lo_buf, lo_pos, rem)?;
            let mut out = vec![0u8; orig_len];
            let mut prev = 0i16;
            for i in 0..n {
                let zz = ((hi[i] as u16) << 8) | (lo[i] as u16);
                let v = prev.wrapping_add(unzigzag_u16(zz));
                prev = v;
                out[i * 2..i * 2 + 2].copy_from_slice(&v.to_le_bytes());
            }
            out[n * 2..].copy_from_slice(tail);
            Ok(out)
        }
        TMODE_INT_DELTA_SHUF if elem_size == 4 => {
            let n = orig_len / 4;
            let rem = orig_len - n * 4;
            let p3 = take(hi_buf, hi_pos, n)?;
            let p2 = take(hi_buf, hi_pos, n)?;
            let p1 = take(lo_buf, lo_pos, n)?;
            let p0 = take(lo_buf, lo_pos, n)?;
            let tail = take(lo_buf, lo_pos, rem)?;
            let mut out = vec![0u8; orig_len];
            let mut prev = 0i32;
            for i in 0..n {
                let zz = ((p3[i] as u32) << 24)
                    | ((p2[i] as u32) << 16)
                    | ((p1[i] as u32) << 8)
                    | (p0[i] as u32);
                let v = prev.wrapping_add(unzigzag_u32(zz));
                prev = v;
                out[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
            out[n * 4..].copy_from_slice(tail);
            Ok(out)
        }
        _ => Ok(take(lo_buf, lo_pos, orig_len)?.to_vec()),
    }
}

struct SafeSpan {
    start: usize,
    end: usize,
    mode: u8,
    elem_size: u8,
}

fn parse_safetensors_spans(hdr_json: &[u8], body_len: usize) -> Option<Vec<SafeSpan>> {
    let s = std::str::from_utf8(hdr_json).ok()?;
    let b = s.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0usize;
    while i + 12 < b.len() {
        if &b[i..i + 7] == b"\"dtype\"" {
            let mut j = i + 7;
            while j < b.len() && b[j] != b'"' {
                j += 1;
            }
            if j >= b.len() {
                break;
            }
            let dt_start = j + 1;
            j = dt_start;
            while j < b.len() && b[j] != b'"' {
                j += 1;
            }
            if j >= b.len() {
                break;
            }
            let dtype = &b[dt_start..j];

            let mut obj_end = j;
            while obj_end < b.len() && b[obj_end] != b'}' {
                obj_end += 1;
            }
            let sub = &s[j..obj_end];
            if let Some(do_idx) = sub.find("\"data_offsets\"") {
                let rest = &sub[do_idx + 14..];
                if let (Some(lb), Some(rb)) = (rest.find('['), rest.find(']')) {
                    if lb < rb {
                        let inner = &rest[lb + 1..rb];
                        let mut parts = inner.split(',');
                        if let (Some(p0), Some(p1)) = (parts.next(), parts.next()) {
                            if let (Ok(st), Ok(en)) =
                                (p0.trim().parse::<usize>(), p1.trim().parse::<usize>())
                            {
                                if st < en && en <= body_len {
                                    let (mode, es) = match dtype {
                                        b"F32" => (TMODE_ROTL1_SHUF, 4u8),
                                        b"BF16" => (TMODE_ROTL1_SHUF, 2u8),
                                        b"F16" => (TMODE_SHUF, 2u8),
                                        b"F64" => (TMODE_SHUF, 8u8),
                                        b"I32" | b"U32" => (TMODE_INT_DELTA_SHUF, 4u8),
                                        b"I16" | b"U16" => (TMODE_INT_DELTA_SHUF, 2u8),
                                        _ => (TMODE_RAW, 1u8),
                                    };
                                    spans.push(SafeSpan {
                                        start: st,
                                        end: en,
                                        mode,
                                        elem_size: es,
                                    });
                                }
                            }
                        }
                    }
                }
            }
            i = obj_end + 1;
            continue;
        }
        i += 1;
    }
    if spans.is_empty() {
        return None;
    }
    spans.sort_by_key(|sp| sp.start);

    for k in 1..spans.len() {
        if spans[k].start < spans[k - 1].end {
            return None;
        }
    }
    Some(spans)
}

pub fn try_scan_safetensors(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 64 {
        return None;
    }
    let hdr_len = u64::from_le_bytes(data[0..8].try_into().ok()?) as usize;
    if !(16..=16 * 1024 * 1024).contains(&hdr_len) || 8 + hdr_len >= data.len() {
        return None;
    }
    let hdr = &data[8..8 + hdr_len];

    if hdr[0] != b'{' || !hdr.windows(14).any(|w| w == b"\"data_offsets\"") {
        return None;
    }
    let body = &data[8 + hdr_len..];
    let mut spans = parse_safetensors_spans(hdr, body.len())?;

    let mut any_structured = false;
    for sp in &mut spans {
        if sp.mode == TMODE_ROTL1_SHUF && sp.elem_size == 4 && sp.end - sp.start >= 256 {
            sp.mode = choose_f32_mode(&body[sp.start..sp.end]);
        }
        if sp.mode != TMODE_RAW {
            any_structured = true;
        }
    }
    if !any_structured {
        return None;
    }

    let mut hi_planes = Vec::with_capacity(body.len() / 3);
    let mut lo_planes = Vec::with_capacity(body.len());
    let mut table = Vec::with_capacity(spans.len() * 12);

    let mut cursor = 0usize;
    let mut full_spans: Vec<(usize, u8, u8)> = Vec::with_capacity(spans.len() * 2 + 1);
    for sp in &spans {
        if sp.start > cursor {
            full_spans.push((sp.start - cursor, TMODE_RAW, 1));
            lo_planes.extend_from_slice(&body[cursor..sp.start]);
        }
        let len = sp.end - sp.start;
        full_spans.push((len, sp.mode, sp.elem_size));
        encode_tensor_split(
            &body[sp.start..sp.end],
            sp.mode,
            sp.elem_size as usize,
            &mut hi_planes,
            &mut lo_planes,
        );
        cursor = sp.end;
    }
    if cursor < body.len() {
        full_spans.push((body.len() - cursor, TMODE_RAW, 1));
        lo_planes.extend_from_slice(&body[cursor..]);
    }

    write_varint(&mut table, full_spans.len());
    for &(len, mode, es) in &full_spans {
        write_varint(&mut table, len);
        table.push(mode);
        table.push(es);
    }

    let mut out =
        Vec::with_capacity(32 + hdr_len + table.len() + hi_planes.len() + lo_planes.len());
    out.extend_from_slice(CONTAINER_MAGIC);
    out.extend_from_slice(&0u64.to_le_bytes());
    out.push(KIND_SAFETENSORS);
    out.push(0u8);
    out.extend_from_slice(&(data.len() as u64).to_le_bytes());
    write_varint(&mut out, hdr_len);
    out.extend_from_slice(hdr);
    write_varint(&mut out, table.len());
    out.extend_from_slice(&table);
    write_varint(&mut out, hi_planes.len());
    out.extend_from_slice(&hi_planes);
    write_varint(&mut out, lo_planes.len());
    out.extend_from_slice(&lo_planes);

    let total = out.len() as u64;
    out[4..12].copy_from_slice(&total.to_le_bytes());
    Some(out)
}

pub fn reconstruct_safetensors(blob: &[u8]) -> Result<Vec<u8>, String> {
    if blob.len() < 24 || blob[12] != KIND_SAFETENSORS {
        return Err("Invalid KIND_SAFETENSORS blob".into());
    }
    let orig_len = u64::from_le_bytes(blob[14..22].try_into().unwrap()) as usize;
    let mut pos = 22usize;
    let hdr_len = read_varint(blob, &mut pos)?;
    if pos + hdr_len > blob.len() {
        return Err("Truncated safetensors hdr".into());
    }
    let hdr = &blob[pos..pos + hdr_len];
    pos += hdr_len;

    let tab_len = read_varint(blob, &mut pos)?;
    if pos + tab_len > blob.len() {
        return Err("Truncated safetensors table".into());
    }
    let tab = &blob[pos..pos + tab_len];
    pos += tab_len;

    let hi_len = read_varint(blob, &mut pos)?;
    if pos + hi_len > blob.len() {
        return Err("Truncated safetensors hi".into());
    }
    let hi_buf = &blob[pos..pos + hi_len];
    pos += hi_len;

    let lo_len = read_varint(blob, &mut pos)?;
    if pos + lo_len > blob.len() {
        return Err("Truncated safetensors lo".into());
    }
    let lo_buf = &blob[pos..pos + lo_len];

    let mut out = Vec::with_capacity(orig_len.min(blob.len().saturating_mul(2).max(65536)));
    out.extend_from_slice(&(hdr_len as u64).to_le_bytes());
    out.extend_from_slice(hdr);

    let mut tp = 0usize;
    let n_spans = read_varint(tab, &mut tp)?;
    let mut hi_p = 0usize;
    let mut lo_p = 0usize;
    for _ in 0..n_spans {
        let len = read_varint(tab, &mut tp)?;
        if tp + 2 > tab.len() {
            return Err("Truncated safetensors span entry".into());
        }
        let mode = tab[tp];
        let es = tab[tp + 1] as usize;
        tp += 2;
        let dec = decode_tensor_split(len, mode, es, hi_buf, &mut hi_p, lo_buf, &mut lo_p)?;
        out.extend_from_slice(&dec);
    }
    if out.len() != orig_len {
        return Err(format!(
            "SafeTensors length mismatch: {} vs {}",
            out.len(),
            orig_len
        ));
    }
    Ok(out)
}

pub fn try_scan_npy(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 128 || &data[0..6] != b"\x93NUMPY" {
        return None;
    }
    let major = data[6];
    let (hdr_off, hdr_len) = match major {
        1 => (10usize, u16::from_le_bytes([data[8], data[9]]) as usize),
        2 | 3 => {
            if data.len() < 16 {
                return None;
            }
            (
                12usize,
                u32::from_le_bytes(data[8..12].try_into().ok()?) as usize,
            )
        }
        _ => return None,
    };
    let body_off = hdr_off.checked_add(hdr_len)?;
    if body_off >= data.len() || data.len() - body_off < 256 {
        return None;
    }
    let hdr_str = std::str::from_utf8(&data[hdr_off..body_off]).ok()?;
    let body = &data[body_off..];

    let (mode, es) = if hdr_str.contains("'<f4'") || hdr_str.contains("\"<f4\"") {
        (choose_f32_mode(body), 4u8)
    } else if hdr_str.contains("'<f8'") || hdr_str.contains("\"<f8\"") {
        (TMODE_SHUF, 8u8)
    } else if hdr_str.contains("'<f2'") || hdr_str.contains("\"<f2\"") {
        (TMODE_SHUF, 2u8)
    } else if hdr_str.contains("'<i4'")
        || hdr_str.contains("\"<i4\"")
        || hdr_str.contains("'<u4'")
        || hdr_str.contains("\"<u4\"")
    {
        (TMODE_INT_DELTA_SHUF, 4u8)
    } else if hdr_str.contains("'<i2'")
        || hdr_str.contains("\"<i2\"")
        || hdr_str.contains("'<u2'")
        || hdr_str.contains("\"<u2\"")
    {
        (TMODE_INT_DELTA_SHUF, 2u8)
    } else {
        return None;
    };

    let mut hi_planes = Vec::with_capacity(body.len() / 3);
    let mut lo_planes = Vec::with_capacity(body.len());
    encode_tensor_split(body, mode, es as usize, &mut hi_planes, &mut lo_planes);

    let mut out = Vec::with_capacity(32 + body_off + hi_planes.len() + lo_planes.len());
    out.extend_from_slice(CONTAINER_MAGIC);
    out.extend_from_slice(&0u64.to_le_bytes());
    out.push(KIND_NPY);
    out.push(mode);
    out.extend_from_slice(&(data.len() as u64).to_le_bytes());
    out.push(es);
    write_varint(&mut out, body_off);
    out.extend_from_slice(&data[..body_off]);
    write_varint(&mut out, hi_planes.len());
    out.extend_from_slice(&hi_planes);
    write_varint(&mut out, lo_planes.len());
    out.extend_from_slice(&lo_planes);

    let total = out.len() as u64;
    out[4..12].copy_from_slice(&total.to_le_bytes());
    Some(out)
}

pub fn reconstruct_npy(blob: &[u8]) -> Result<Vec<u8>, String> {
    if blob.len() < 25 || blob[12] != KIND_NPY {
        return Err("Invalid KIND_NPY blob".into());
    }
    let mode = blob[13];
    let orig_len = u64::from_le_bytes(blob[14..22].try_into().unwrap()) as usize;
    let es = blob[22] as usize;
    let mut pos = 23usize;
    let body_off = read_varint(blob, &mut pos)?;
    if pos + body_off > blob.len() || body_off > orig_len {
        return Err("Truncated NPY header".into());
    }
    let hdr = &blob[pos..pos + body_off];
    pos += body_off;
    let hi_len = read_varint(blob, &mut pos)?;
    if pos + hi_len > blob.len() {
        return Err("Truncated NPY hi".into());
    }
    let hi = &blob[pos..pos + hi_len];
    pos += hi_len;
    let lo_len = read_varint(blob, &mut pos)?;
    if pos + lo_len > blob.len() {
        return Err("Truncated NPY lo".into());
    }
    let lo = &blob[pos..pos + lo_len];

    let mut hp = 0usize;
    let mut lp = 0usize;
    let body = decode_tensor_split(orig_len - body_off, mode, es, hi, &mut hp, lo, &mut lp)?;
    let mut out = Vec::with_capacity(orig_len.min(hdr.len().saturating_add(body.len())));
    out.extend_from_slice(hdr);
    out.extend_from_slice(&body);
    if out.len() != orig_len {
        return Err("NPY reconstructed length mismatch".into());
    }
    Ok(out)
}

fn ggml_type_layout(t: u32) -> Option<(usize, usize, usize, u8)> {
    match t {
        0 => Some((1, 4, 1, TMODE_ROTL1_SHUF)),
        1 => Some((1, 2, 1, TMODE_SHUF)),
        30 => Some((1, 2, 1, TMODE_ROTL1_SHUF)),
        2 => Some((32, 18, 2, TMODE_GGUF_SB)),
        3 => Some((32, 20, 4, TMODE_GGUF_SB)),
        8 => Some((32, 34, 2, TMODE_GGUF_SB)),
        12 => Some((256, 144, 16, TMODE_GGUF_SB)),
        13 => Some((256, 176, 16, TMODE_GGUF_SB)),
        14 => Some((256, 210, 18, TMODE_GGUF_SB)),
        _ => None,
    }
}

fn skip_gguf_val(data: &[u8], pos: &mut usize, vtype: u32, depth: usize) -> Option<()> {
    if depth > 16 {
        return None;
    }
    let skip_bytes = |pos: &mut usize, n: usize| -> Option<()> {
        *pos = pos.checked_add(n)?;
        if *pos <= data.len() {
            Some(())
        } else {
            None
        }
    };
    match vtype {
        0 | 1 | 7 => skip_bytes(pos, 1),
        2 | 3 => skip_bytes(pos, 2),
        4..=6 => skip_bytes(pos, 4),
        10..=12 => skip_bytes(pos, 8),
        8 => {
            if *pos + 8 > data.len() {
                return None;
            }
            let len = u64::from_le_bytes(data[*pos..*pos + 8].try_into().ok()?) as usize;
            *pos += 8;
            skip_bytes(pos, len)
        }
        9 => {
            if *pos + 12 > data.len() {
                return None;
            }
            let elem_t = u32::from_le_bytes(data[*pos..*pos + 4].try_into().ok()?);
            let count = u64::from_le_bytes(data[*pos + 4..*pos + 12].try_into().ok()?) as usize;
            *pos += 12;
            if count > 4_000_000 {
                return None;
            }
            for _ in 0..count {
                skip_gguf_val(data, pos, elem_t, depth + 1)?;
            }
            Some(())
        }
        _ => None,
    }
}

pub fn try_scan_gguf(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 64 || &data[0..4] != b"GGUF" {
        return None;
    }
    let version = u32::from_le_bytes(data[4..8].try_into().ok()?);
    if !(2..=3).contains(&version) {
        return None;
    }
    let n_tensors = u64::from_le_bytes(data[8..16].try_into().ok()?) as usize;
    let n_kv = u64::from_le_bytes(data[16..24].try_into().ok()?) as usize;
    if n_tensors == 0 || n_tensors > 200_000 || n_kv > 200_000 {
        return None;
    }

    let mut pos = 24usize;
    let mut alignment = 32usize;
    for _ in 0..n_kv {
        if pos + 8 > data.len() {
            return None;
        }
        let klen = u64::from_le_bytes(data[pos..pos + 8].try_into().ok()?) as usize;
        pos += 8;
        if pos + klen + 4 > data.len() {
            return None;
        }
        let key = &data[pos..pos + klen];
        pos += klen;
        let vtype = u32::from_le_bytes(data[pos..pos + 4].try_into().ok()?);
        pos += 4;
        if key == b"general.alignment" && vtype == 4 && pos + 4 <= data.len() {
            let a = u32::from_le_bytes(data[pos..pos + 4].try_into().ok()?) as usize;
            if a.is_power_of_two() && (1..=4096).contains(&a) {
                alignment = a;
            }
        }
        skip_gguf_val(data, &mut pos, vtype, 0)?;
    }

    struct GgufTensor {
        offset: usize,
        byte_len: usize,
        ggml_type: u32,
    }
    let mut tensors = Vec::with_capacity(n_tensors);
    for _ in 0..n_tensors {
        if pos + 8 > data.len() {
            return None;
        }
        let nlen = u64::from_le_bytes(data[pos..pos + 8].try_into().ok()?) as usize;
        pos += 8;
        if pos + nlen + 4 > data.len() {
            return None;
        }
        pos += nlen;
        let n_dims = u32::from_le_bytes(data[pos..pos + 4].try_into().ok()?) as usize;
        pos += 4;
        if n_dims > 8 || pos + n_dims * 8 + 12 > data.len() {
            return None;
        }
        let mut nelems = 1usize;
        for _ in 0..n_dims {
            let d = u64::from_le_bytes(data[pos..pos + 8].try_into().ok()?) as usize;
            nelems = nelems.checked_mul(d)?;
            pos += 8;
        }
        let gtype = u32::from_le_bytes(data[pos..pos + 4].try_into().ok()?);
        let rel_off = u64::from_le_bytes(data[pos + 4..pos + 12].try_into().ok()?) as usize;
        pos += 12;

        if let Some((epb, bpb, _, _)) = ggml_type_layout(gtype) {
            if nelems % epb == 0 {
                let blen = (nelems / epb).checked_mul(bpb)?;
                tensors.push(GgufTensor {
                    offset: rel_off,
                    byte_len: blen,
                    ggml_type: gtype,
                });
            }
        }
    }
    if tensors.is_empty() {
        return None;
    }

    let data_base = (pos + alignment - 1) & !(alignment - 1);
    if data_base >= data.len() {
        return None;
    }
    let body = &data[data_base..];
    tensors.sort_by_key(|t| t.offset);
    for k in 0..tensors.len() {
        if tensors[k].offset + tensors[k].byte_len > body.len() {
            return None;
        }
        if k > 0 && tensors[k].offset < tensors[k - 1].offset + tensors[k - 1].byte_len {
            return None;
        }
    }

    let mut hi_planes = Vec::with_capacity(body.len() / 6);
    let mut lo_planes = Vec::with_capacity(body.len());
    let mut spans_meta: Vec<(usize, u8, u16, u16)> = Vec::with_capacity(tensors.len() * 2 + 1);

    let mut cursor = 0usize;

    for t in &tensors {
        if t.offset > cursor {
            let gap = t.offset - cursor;
            spans_meta.push((gap, TMODE_RAW, 1, 0));
            lo_planes.extend_from_slice(&body[cursor..t.offset]);
        }
        let slice = &body[t.offset..t.offset + t.byte_len];
        let (_, bpb, hib, mode) = ggml_type_layout(t.ggml_type)?;
        if mode == TMODE_GGUF_SB {
            let n_sb = slice.len() / bpb;
            if t.ggml_type == 14 {
                for p in 0..18usize {
                    for s in 0..n_sb {
                        hi_planes.push(slice[s * 210 + 192 + p]);
                    }
                }
                for s in 0..n_sb {
                    lo_planes.extend_from_slice(&slice[s * 210..s * 210 + 192]);
                }
                spans_meta.push((t.byte_len, 8u8, 210, 18));
            } else {
                for p in 0..hib {
                    for s in 0..n_sb {
                        hi_planes.push(slice[s * bpb + p]);
                    }
                }
                for s in 0..n_sb {
                    lo_planes.extend_from_slice(&slice[s * bpb + hib..s * bpb + bpb]);
                }
                spans_meta.push((t.byte_len, TMODE_GGUF_SB, bpb as u16, hib as u16));
            }
        } else {
            encode_tensor_split(slice, mode, bpb, &mut hi_planes, &mut lo_planes);
            spans_meta.push((t.byte_len, mode, bpb as u16, hib as u16));
        }
        cursor = t.offset + t.byte_len;
    }
    if cursor < body.len() {
        spans_meta.push((body.len() - cursor, TMODE_RAW, 1, 0));
        lo_planes.extend_from_slice(&body[cursor..]);
    }

    let mut tab = Vec::with_capacity(spans_meta.len() * 12);
    write_varint(&mut tab, spans_meta.len());
    for &(blen, mode, bpb, hib) in &spans_meta {
        write_varint(&mut tab, blen);
        tab.push(mode);
        write_varint(&mut tab, bpb as usize);
        write_varint(&mut tab, hib as usize);
    }

    let mut out =
        Vec::with_capacity(32 + data_base + tab.len() + hi_planes.len() + lo_planes.len());
    out.extend_from_slice(CONTAINER_MAGIC);
    out.extend_from_slice(&0u64.to_le_bytes());
    out.push(KIND_GGUF);
    out.push(0u8);
    out.extend_from_slice(&(data.len() as u64).to_le_bytes());
    write_varint(&mut out, data_base);
    out.extend_from_slice(&data[..data_base]);
    write_varint(&mut out, tab.len());
    out.extend_from_slice(&tab);
    write_varint(&mut out, hi_planes.len());
    out.extend_from_slice(&hi_planes);
    write_varint(&mut out, lo_planes.len());
    out.extend_from_slice(&lo_planes);

    let total = out.len() as u64;
    out[4..12].copy_from_slice(&total.to_le_bytes());
    Some(out)
}

pub fn reconstruct_gguf(blob: &[u8]) -> Result<Vec<u8>, String> {
    if blob.len() < 24 || blob[12] != KIND_GGUF {
        return Err("Invalid KIND_GGUF blob".into());
    }
    let orig_len = u64::from_le_bytes(blob[14..22].try_into().unwrap()) as usize;
    let mut pos = 22usize;
    let data_base = read_varint(blob, &mut pos)?;
    if pos + data_base > blob.len() {
        return Err("Truncated GGUF hdr".into());
    }
    let hdr = &blob[pos..pos + data_base];
    pos += data_base;
    let tab_len = read_varint(blob, &mut pos)?;
    if pos + tab_len > blob.len() {
        return Err("Truncated GGUF tab".into());
    }
    let tab = &blob[pos..pos + tab_len];
    pos += tab_len;
    let hi_len = read_varint(blob, &mut pos)?;
    if pos + hi_len > blob.len() {
        return Err("Truncated GGUF hi".into());
    }
    let hi = &blob[pos..pos + hi_len];
    pos += hi_len;
    let lo_len = read_varint(blob, &mut pos)?;
    if pos + lo_len > blob.len() {
        return Err("Truncated GGUF lo".into());
    }
    let lo = &blob[pos..pos + lo_len];

    let mut out = Vec::with_capacity(orig_len.min(blob.len().saturating_mul(2).max(65536)));
    out.extend_from_slice(hdr);

    let mut tp = 0usize;
    let n_spans = read_varint(tab, &mut tp)?;
    let mut hp = 0usize;
    let mut lp = 0usize;
    for _ in 0..n_spans {
        let blen = read_varint(tab, &mut tp)?;
        if tp >= tab.len() {
            return Err("Truncated GGUF span".into());
        }
        let mode = tab[tp];
        tp += 1;
        let bpb = read_varint(tab, &mut tp)?;
        let hib = read_varint(tab, &mut tp)?;
        if mode == TMODE_GGUF_SB {
            if bpb == 0 || hib > bpb || blen % bpb != 0 {
                return Err("Invalid GGUF SB parameters".into());
            }
            let n_sb = blen / bpb;
            let q_len = bpb - hib;
            let hi_need = n_sb.checked_mul(hib).ok_or("GGUF SB overflow")?;
            let lo_need = n_sb.checked_mul(q_len).ok_or("GGUF SB overflow")?;
            if hp.checked_add(hi_need).map_or(true, |end| end > hi.len())
                || lp.checked_add(lo_need).map_or(true, |end| end > lo.len())
            {
                return Err("GGUF SB underflow".into());
            }
            let base = out.len();
            let new_len = base.checked_add(blen).ok_or("GGUF size overflow")?;
            if new_len > orig_len {
                return Err("GGUF output exceeds orig_len".into());
            }
            out.resize(new_len, 0);
            for p in 0..hib {
                for s in 0..n_sb {
                    out[base + s * bpb + p] = hi[hp + p * n_sb + s];
                }
            }
            hp += hi_need;
            for s in 0..n_sb {
                out[base + s * bpb + hib..base + s * bpb + bpb]
                    .copy_from_slice(&lo[lp + s * q_len..lp + (s + 1) * q_len]);
            }
            lp += lo_need;
        } else if mode == 8 {
            if blen % 210 != 0 {
                return Err("Invalid GGUF Q6_K block length".into());
            }
            let n_sb = blen / 210;
            let hi_need = n_sb.checked_mul(18).ok_or("GGUF Q6_K overflow")?;
            let lo_need = n_sb.checked_mul(192).ok_or("GGUF Q6_K overflow")?;
            if hp.checked_add(hi_need).map_or(true, |end| end > hi.len())
                || lp.checked_add(lo_need).map_or(true, |end| end > lo.len())
            {
                return Err("GGUF Q6_K underflow".into());
            }
            let base = out.len();
            let new_len = base.checked_add(blen).ok_or("GGUF size overflow")?;
            if new_len > orig_len {
                return Err("GGUF output exceeds orig_len".into());
            }
            out.resize(new_len, 0);
            for p in 0..18 {
                for s in 0..n_sb {
                    out[base + s * 210 + 192 + p] = hi[hp + p * n_sb + s];
                }
            }
            hp += hi_need;
            for s in 0..n_sb {
                out[base + s * 210..base + s * 210 + 192]
                    .copy_from_slice(&lo[lp + s * 192..lp + (s + 1) * 192]);
            }
            lp += lo_need;
        } else {
            let dec = decode_tensor_split(blen, mode, bpb, hi, &mut hp, lo, &mut lp)?;
            out.extend_from_slice(&dec);
        }
    }
    if out.len() != orig_len {
        return Err("GGUF reconstructed length mismatch".into());
    }
    Ok(out)
}

pub fn try_scan_fits(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 5760 || !data.starts_with(b"SIMPLE  =") {
        return None;
    }

    let mut bitpix = 0i32;
    let mut hdr_end = 0usize;
    let max_hdr = data.len().min(2880 * 32);
    let mut off = 0usize;
    while off + 80 <= max_hdr {
        let card = &data[off..off + 80];
        if card.starts_with(b"BITPIX  =") {
            if let Ok(s) = std::str::from_utf8(&card[9..30]) {
                bitpix = s.trim().parse::<i32>().unwrap_or(0);
            }
        } else if card.starts_with(b"END     ") {
            hdr_end = (off + 80).div_ceil(2880) * 2880;
            break;
        }
        off += 80;
    }
    if hdr_end == 0 || hdr_end >= data.len() || data.len() - hdr_end < 512 {
        return None;
    }
    let (mode, es) = match bitpix {
        -32 => (TMODE_ORD_DELTA_BE, 4u8),
        16 => (TMODE_SHUF, 2u8),
        32 => (TMODE_SHUF, 4u8),
        -64 => (TMODE_SHUF, 8u8),
        _ => return None,
    };

    let body = &data[hdr_end..];
    let mut hi_planes = Vec::with_capacity(body.len() / 2);
    let mut lo_planes = Vec::with_capacity(body.len());
    encode_tensor_split(body, mode, es as usize, &mut hi_planes, &mut lo_planes);

    let mut out = Vec::with_capacity(32 + hdr_end + hi_planes.len() + lo_planes.len());
    out.extend_from_slice(CONTAINER_MAGIC);
    out.extend_from_slice(&0u64.to_le_bytes());
    out.push(KIND_FITS);
    out.push(mode);
    out.extend_from_slice(&(data.len() as u64).to_le_bytes());
    out.push(es);
    write_varint(&mut out, hdr_end);
    out.extend_from_slice(&data[..hdr_end]);
    write_varint(&mut out, hi_planes.len());
    out.extend_from_slice(&hi_planes);
    write_varint(&mut out, lo_planes.len());
    out.extend_from_slice(&lo_planes);
    let total = out.len() as u64;
    out[4..12].copy_from_slice(&total.to_le_bytes());
    Some(out)
}

pub fn reconstruct_fits(blob: &[u8]) -> Result<Vec<u8>, String> {
    if blob.len() < 25 || blob[12] != KIND_FITS {
        return Err("Invalid KIND_FITS blob".into());
    }
    let mode = blob[13];
    let orig_len = u64::from_le_bytes(blob[14..22].try_into().unwrap()) as usize;
    let es = blob[22] as usize;
    let mut pos = 23usize;
    let hdr_end = read_varint(blob, &mut pos)?;
    if pos + hdr_end > blob.len() || hdr_end > orig_len {
        return Err("Truncated FITS header".into());
    }
    let hdr = &blob[pos..pos + hdr_end];
    pos += hdr_end;
    let hi_len = read_varint(blob, &mut pos)?;
    if pos + hi_len > blob.len() {
        return Err("Truncated FITS hi".into());
    }
    let hi = &blob[pos..pos + hi_len];
    pos += hi_len;
    let lo_len = read_varint(blob, &mut pos)?;
    if pos + lo_len > blob.len() {
        return Err("Truncated FITS lo".into());
    }
    let lo = &blob[pos..pos + lo_len];

    let mut hp = 0usize;
    let mut lp = 0usize;
    let body = decode_tensor_split(orig_len - hdr_end, mode, es, hi, &mut hp, lo, &mut lp)?;
    let mut out = Vec::with_capacity(orig_len.min(hdr.len().saturating_add(body.len())));
    out.extend_from_slice(hdr);
    out.extend_from_slice(&body);
    if out.len() != orig_len {
        return Err("FITS reconstructed length mismatch".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fxhash::SplitMix64;

    #[test]
    fn test_safetensors_and_npy_roundtrip() {
        let mut rng = SplitMix64::new(0x5AFE);

        let mut body = Vec::new();
        for _ in 0..512 {
            let v: f32 = ((rng.next_u64() as i64 % 10000) as f32) * 0.0001;
            body.extend_from_slice(&v.to_le_bytes());
        }
        let off1 = body.len();
        for _ in 0..512 {
            let v: f32 = ((rng.next_u64() as i64 % 10000) as f32) * 0.0002;
            let bf16 = (v.to_bits() >> 16) as u16;
            body.extend_from_slice(&bf16.to_le_bytes());
        }
        let off2 = body.len();
        for i in 0..256 {
            let v: f64 = 0.01 * (i as f64) + 0.000123456;
            body.extend_from_slice(&v.to_le_bytes());
        }
        let off3 = body.len();
        let hdr = format!(
            "{{\"w0\":{{\"dtype\":\"F32\",\"shape\":[512],\"data_offsets\":[0,{}]}},\"w1\":{{\"dtype\":\"BF16\",\"shape\":[512],\"data_offsets\":[{},{}]}},\"w2\":{{\"dtype\":\"F64\",\"shape\":[256],\"data_offsets\":[{},{}]}}}}",
            off1, off1, off2, off2, off3
        );
        let mut st = Vec::new();
        st.extend_from_slice(&(hdr.len() as u64).to_le_bytes());
        st.extend_from_slice(hdr.as_bytes());
        st.extend_from_slice(&body);

        let blob = try_scan_safetensors(&st).expect("SafeTensors detect");
        assert_eq!(reconstruct_safetensors(&blob).unwrap(), st);

        let mut npy = Vec::new();
        let nhdr = "{'descr': '<f4', 'fortran_order': False, 'shape': (512,), }   \n";
        npy.extend_from_slice(b"\x93NUMPY\x01\x00");
        npy.extend_from_slice(&(nhdr.len() as u16).to_le_bytes());
        npy.extend_from_slice(nhdr.as_bytes());
        for i in 0..512 {
            let v: f32 = 1.0 + (i as f32) * 0.0025;
            npy.extend_from_slice(&v.to_le_bytes());
        }
        let nblob = try_scan_npy(&npy).expect("NPY detect");
        assert_eq!(reconstruct_npy(&nblob).unwrap(), npy);
    }

    #[test]
    fn test_gguf_q4_0_and_q8_0_roundtrip() {
        let mut gguf = Vec::new();
        gguf.extend_from_slice(b"GGUF");
        gguf.extend_from_slice(&3u32.to_le_bytes());
        gguf.extend_from_slice(&2u64.to_le_bytes());
        gguf.extend_from_slice(&0u64.to_le_bytes());

        gguf.extend_from_slice(&2u64.to_le_bytes());
        gguf.extend_from_slice(b"t0");
        gguf.extend_from_slice(&1u32.to_le_bytes());
        gguf.extend_from_slice(&1024u64.to_le_bytes());
        gguf.extend_from_slice(&2u32.to_le_bytes());
        gguf.extend_from_slice(&0u64.to_le_bytes());

        gguf.extend_from_slice(&2u64.to_le_bytes());
        gguf.extend_from_slice(b"t1");
        gguf.extend_from_slice(&1u32.to_le_bytes());
        gguf.extend_from_slice(&512u64.to_le_bytes());
        gguf.extend_from_slice(&8u32.to_le_bytes());
        gguf.extend_from_slice(&576u64.to_le_bytes());
        while gguf.len() % 32 != 0 {
            gguf.push(0);
        }
        let mut rng = SplitMix64::new(0x660F);
        for _ in 0..(576 + 544) {
            gguf.push((rng.next_u64() & 0xFF) as u8);
        }
        let blob = try_scan_gguf(&gguf).expect("GGUF detect");
        assert_eq!(reconstruct_gguf(&blob).unwrap(), gguf);
    }
}

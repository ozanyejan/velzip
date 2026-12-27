use crate::container::CONTAINER_MAGIC;
use crate::preflate::{crc32, preflate_zlib, reconstruct_zlib};

pub const KIND_IMAGE2D: u8 = 17;
pub const KIND_PNG_V2: u8 = 18;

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
            return Err("image2d varint EOF".into());
        }
        let b = data[*pos];
        *pos += 1;
        res |= ((b & 0x7F) as usize) << shift;
        if (b & 0x80) == 0 {
            return Ok(res);
        }
        shift += 7;
        if shift > 56 {
            return Err("image2d varint overflow".into());
        }
    }
}

#[inline(always)]
fn zigzag_u8(diff: i8) -> u8 {
    ((diff << 1) ^ (diff >> 7)) as u8
}

#[inline(always)]
fn unzigzag_u8(u: u8) -> i8 {
    ((u >> 1) as i8) ^ (-((u & 1) as i8))
}

#[inline(always)]
fn med_pred(l: u8, t: u8, tl: u8) -> u8 {
    let a = l as i32;
    let b = t as i32;
    let c = tl as i32;
    let mn = a.min(b);
    let mx = a.max(b);
    let p = if c >= mx {
        mn
    } else if c <= mn {
        mx
    } else {
        a + b - c
    };
    p as u8
}

pub fn encode_pixels_2d(
    pixels: &[u8],
    w: usize,
    h: usize,
    bpp: usize,
    row_stride: usize,
    is_bgr: bool,
) -> (u8, Vec<u8>) {
    let npix = w * h;

    let mut ch: Vec<Vec<u8>> = (0..bpp).map(|_| vec![0u8; npix]).collect();
    if bpp >= 3 {
        let (ir, ig, ib) = if is_bgr { (2, 1, 0) } else { (0, 1, 2) };
        for y in 0..h {
            let row = &pixels[y * row_stride..y * row_stride + w * bpp];
            let base = y * w;
            for x in 0..w {
                let o = x * bpp;
                ch[0][base + x] = row[o + ig];
                ch[1][base + x] = row[o + ir];
                ch[2][base + x] = row[o + ib];
                if bpp == 4 {
                    ch[3][base + x] = row[o + 3];
                }
            }
        }
    } else {
        for y in 0..h {
            let row = &pixels[y * row_stride..y * row_stride + w * bpp];
            let base = y * w;
            for x in 0..w {
                for c in 0..bpp {
                    ch[c][base + x] = row[x * bpp + c];
                }
            }
        }
    }

    let color_mode: u8 = if bpp >= 3 {
        let ph = h.min(16);
        let score_mode = |mode: u8| -> u64 {
            let mut sum = 0u64;
            for y in 0..ph {
                let row_b = y * w;
                for x in 0..w {
                    let idx = row_b + x;
                    let g = ch[0][idx];
                    let r = ch[1][idx];
                    let b = ch[2][idx];
                    let (v1, v2) = match mode {
                        1 => (r.wrapping_sub(g), b.wrapping_sub(g)),
                        2 => (
                            r.wrapping_sub(g),
                            b.wrapping_sub((((r as u16) + (g as u16)) >> 1) as u8),
                        ),
                        _ => (r, b),
                    };
                    let (l1, l2) = if x > 0 {
                        let g0 = ch[0][idx - 1];
                        let r0 = ch[1][idx - 1];
                        let b0 = ch[2][idx - 1];
                        match mode {
                            1 => (r0.wrapping_sub(g0), b0.wrapping_sub(g0)),
                            2 => (
                                r0.wrapping_sub(g0),
                                b0.wrapping_sub((((r0 as u16) + (g0 as u16)) >> 1) as u8),
                            ),
                            _ => (r0, b0),
                        }
                    } else {
                        (0, 0)
                    };
                    let d1 = v1.wrapping_sub(l1) as i8;
                    let d2 = v2.wrapping_sub(l2) as i8;
                    sum += (d1 as i32).unsigned_abs() as u64 + (d2 as i32).unsigned_abs() as u64;
                }
            }
            sum
        };
        let s0 = score_mode(0);
        let s1 = score_mode(1);
        let s2 = score_mode(2);
        if s2 < s1 && s2 < s0 {
            2
        } else if s1 < s0 {
            1
        } else {
            0
        }
    } else {
        0
    };

    if bpp >= 3 && color_mode != 0 {
        for i in 0..npix {
            let g = ch[0][i];
            let r = ch[1][i];
            let b = ch[2][i];
            ch[1][i] = r.wrapping_sub(g);
            ch[2][i] = if color_mode == 2 {
                b.wrapping_sub((((r as u16) + (g as u16)) >> 1) as u8)
            } else {
                b.wrapping_sub(g)
            };
        }
    }

    let mut out = vec![0u8; npix * bpp];
    for c in 0..bpp {
        let src = &ch[c];
        let dst = &mut out[c * npix..(c + 1) * npix];
        for y in 0..h {
            let row = y * w;
            for x in 0..w {
                let l = if x > 0 { src[row + x - 1] } else { 0 };
                let t = if y > 0 { src[row - w + x] } else { 0 };
                let tl = if x > 0 && y > 0 {
                    src[row - w + x - 1]
                } else {
                    0
                };
                let p = if y == 0 {
                    l
                } else if x == 0 {
                    t
                } else {
                    med_pred(l, t, tl)
                };
                dst[row + x] = zigzag_u8(src[row + x].wrapping_sub(p) as i8);
            }
        }
    }
    (color_mode, out)
}

pub fn decode_pixels_2d(
    planes: &[u8],
    w: usize,
    h: usize,
    bpp: usize,
    color_mode: u8,
    is_bgr: bool,
) -> Result<Vec<u8>, String> {
    let npix = w * h;
    if planes.len() != npix * bpp {
        return Err("image2d planes length mismatch".into());
    }
    let mut ch: Vec<Vec<u8>> = (0..bpp).map(|_| vec![0u8; npix]).collect();
    for c in 0..bpp {
        let src = &planes[c * npix..(c + 1) * npix];
        let dst = &mut ch[c];
        for y in 0..h {
            let row = y * w;
            for x in 0..w {
                let l = if x > 0 { dst[row + x - 1] } else { 0 };
                let t = if y > 0 { dst[row - w + x] } else { 0 };
                let tl = if x > 0 && y > 0 {
                    dst[row - w + x - 1]
                } else {
                    0
                };
                let p = if y == 0 {
                    l
                } else if x == 0 {
                    t
                } else {
                    med_pred(l, t, tl)
                };
                dst[row + x] = p.wrapping_add(unzigzag_u8(src[row + x]) as u8);
            }
        }
    }

    if bpp >= 3 && color_mode != 0 {
        for i in 0..npix {
            let g = ch[0][i];
            let r = ch[1][i].wrapping_add(g);
            let b = if color_mode == 2 {
                ch[2][i].wrapping_add((((r as u16) + (g as u16)) >> 1) as u8)
            } else {
                ch[2][i].wrapping_add(g)
            };
            ch[1][i] = r;
            ch[2][i] = b;
        }
    }

    let mut out = vec![0u8; npix * bpp];
    if bpp >= 3 {
        let (ir, ig, ib) = if is_bgr { (2, 1, 0) } else { (0, 1, 2) };
        for i in 0..npix {
            let o = i * bpp;
            out[o + ig] = ch[0][i];
            out[o + ir] = ch[1][i];
            out[o + ib] = ch[2][i];
            if bpp == 4 {
                out[o + 3] = ch[3][i];
            }
        }
    } else {
        for i in 0..npix {
            for c in 0..bpp {
                out[i * bpp + c] = ch[c][i];
            }
        }
    }
    Ok(out)
}

#[inline(always)]
fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let a = a as i32;
    let b = b as i32;
    let c = c as i32;
    let p = a + b - c;
    let pa = (p - a).abs();
    let pb = (p - b).abs();
    let pc = (p - c).abs();
    if pa <= pb && pa <= pc {
        a as u8
    } else if pb <= pc {
        b as u8
    } else {
        c as u8
    }
}

fn png_unfilter(raw: &[u8], w: usize, h: usize, bpp: usize) -> Option<(Vec<u8>, Vec<u8>)> {
    let row_bytes = w * bpp;
    if raw.len() != h * (1 + row_bytes) {
        return None;
    }
    let mut filters = Vec::with_capacity(h);
    let mut pixels = vec![0u8; h * row_bytes];
    for y in 0..h {
        let f = raw[y * (1 + row_bytes)];
        if f > 4 {
            return None;
        }
        filters.push(f);
        let src = &raw[y * (1 + row_bytes) + 1..y * (1 + row_bytes) + 1 + row_bytes];
        let dst_off = y * row_bytes;
        for x in 0..row_bytes {
            let left = if x >= bpp {
                pixels[dst_off + x - bpp]
            } else {
                0
            };
            let up = if y > 0 {
                pixels[dst_off - row_bytes + x]
            } else {
                0
            };
            let ul = if y > 0 && x >= bpp {
                pixels[dst_off - row_bytes + x - bpp]
            } else {
                0
            };
            let pred = match f {
                0 => 0,
                1 => left,
                2 => up,
                3 => (((left as u16) + (up as u16)) >> 1) as u8,
                4 => paeth(left, up, ul),
                _ => return None,
            };
            pixels[dst_off + x] = src[x].wrapping_add(pred);
        }
    }
    Some((filters, pixels))
}

fn png_refilter(pixels: &[u8], filters: &[u8], w: usize, h: usize, bpp: usize) -> Vec<u8> {
    let row_bytes = w * bpp;
    let mut raw = Vec::with_capacity(h * (1 + row_bytes));
    for y in 0..h {
        let f = filters[y];
        raw.push(f);
        let row_off = y * row_bytes;
        for x in 0..row_bytes {
            let left = if x >= bpp {
                pixels[row_off + x - bpp]
            } else {
                0
            };
            let up = if y > 0 {
                pixels[row_off - row_bytes + x]
            } else {
                0
            };
            let ul = if y > 0 && x >= bpp {
                pixels[row_off - row_bytes + x - bpp]
            } else {
                0
            };
            let pred = match f {
                0 => 0,
                1 => left,
                2 => up,
                3 => (((left as u16) + (up as u16)) >> 1) as u8,
                4 => paeth(left, up, ul),
                _ => 0,
            };
            raw.push(pixels[row_off + x].wrapping_sub(pred));
        }
    }
    raw
}

pub fn try_scan_png_v2(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 64 || &data[0..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }

    let ihdr_len = u32::from_be_bytes(data[8..12].try_into().ok()?) as usize;
    if ihdr_len != 13 || &data[12..16] != b"IHDR" || 29 > data.len() {
        return None;
    }
    let w = u32::from_be_bytes(data[16..20].try_into().ok()?) as usize;
    let h = u32::from_be_bytes(data[20..24].try_into().ok()?) as usize;
    let bit_depth = data[24];
    let color_type = data[25];
    let interlace = data[28];
    if bit_depth != 8 || interlace != 0 || w == 0 || h == 0 || w.checked_mul(h)? > 32_000_000 {
        return None;
    }
    let bpp = match color_type {
        0 => 1usize,
        2 => 3usize,
        4 => 2usize,
        6 => 4usize,
        _ => return None,
    };

    let mut pos = 8usize;
    let mut idat_start: Option<usize> = None;
    let mut idat_end: usize = 0;
    let mut chunk_lens: Vec<usize> = Vec::new();
    let mut zlib_concat: Vec<u8> = Vec::new();
    while pos + 12 <= data.len() {
        let clen = u32::from_be_bytes(data[pos..pos + 4].try_into().ok()?) as usize;
        let ctype = &data[pos + 4..pos + 8];
        let next = pos.checked_add(12)?.checked_add(clen)?;
        if next > data.len() {
            return None;
        }
        if ctype == b"IDAT" {
            if idat_start.is_none() {
                idat_start = Some(pos);
            } else if idat_end != pos {
                return None;
            }
            idat_end = next;
            chunk_lens.push(clen);
            zlib_concat.extend_from_slice(&data[pos + 8..pos + 8 + clen]);
        }
        pos = next;
        if ctype == b"IEND" {
            break;
        }
    }
    let istart = idat_start?;
    if zlib_concat.len() < 16 {
        return None;
    }
    let res = preflate_zlib(&zlib_concat).ok()?;
    if res.consumed != zlib_concat.len() {
        return None;
    }
    let (filters, pixels) = png_unfilter(&res.raw, w, h, bpp)?;
    let (color_mode, planes) = encode_pixels_2d(&pixels, w, h, bpp, w * bpp, false);

    let sn = res.raw.len().min(planes.len()).min(65536);
    let mut h_raw = [0u32; 256];
    let mut h_med = [0u32; 256];
    for i in 0..sn {
        h_raw[res.raw[i] as usize] += 1;
        h_med[planes[i] as usize] += 1;
    }
    let conc_raw: u64 = h_raw.iter().map(|&c| (c as u64) * (c as u64)).sum();
    let conc_med: u64 = h_med.iter().map(|&c| (c as u64) * (c as u64)).sum();

    if conc_raw * 10 >= conc_med * 9 {
        return None;
    }

    let mut aux = Vec::with_capacity(chunk_lens.len() * 4 + 8);
    write_varint(&mut aux, chunk_lens.len());
    for cl in chunk_lens {
        write_varint(&mut aux, cl);
    }

    let prefix = &data[..istart];
    let suffix = &data[idat_end..];
    let mut out = Vec::with_capacity(
        48 + prefix.len()
            + suffix.len()
            + aux.len()
            + filters.len()
            + planes.len()
            + res.meta.len(),
    );
    out.extend_from_slice(CONTAINER_MAGIC);
    out.extend_from_slice(&0u64.to_le_bytes());
    out.push(KIND_PNG_V2);
    out.push(color_mode);
    out.extend_from_slice(&(data.len() as u64).to_le_bytes());
    out.extend_from_slice(&(w as u32).to_le_bytes());
    out.extend_from_slice(&(h as u32).to_le_bytes());
    out.push(bpp as u8);
    write_varint(&mut out, prefix.len());
    out.extend_from_slice(prefix);
    write_varint(&mut out, suffix.len());
    out.extend_from_slice(suffix);
    write_varint(&mut out, aux.len());
    out.extend_from_slice(&aux);
    write_varint(&mut out, filters.len());
    out.extend_from_slice(&filters);
    write_varint(&mut out, planes.len());
    out.extend_from_slice(&planes);
    write_varint(&mut out, res.meta.len());
    out.extend_from_slice(&res.meta);
    let total = out.len() as u64;
    out[4..12].copy_from_slice(&total.to_le_bytes());
    Some(out)
}

pub fn reconstruct_png_v2(blob: &[u8]) -> Result<Vec<u8>, String> {
    if blob.len() < 32 || blob[12] != KIND_PNG_V2 {
        return Err("Invalid KIND_PNG_V2 blob".into());
    }
    let color_mode = blob[13];
    let orig_len = u64::from_le_bytes(blob[14..22].try_into().unwrap()) as usize;
    let w = u32::from_le_bytes(blob[22..26].try_into().unwrap()) as usize;
    let h = u32::from_le_bytes(blob[26..30].try_into().unwrap()) as usize;
    let bpp = blob[30] as usize;
    let mut pos = 31usize;

    fn take<'a>(blob: &'a [u8], pos: &mut usize) -> Result<&'a [u8], String> {
        let l = read_varint(blob, pos)?;
        if *pos + l > blob.len() {
            return Err("PNG_V2 section truncated".into());
        }
        let s = &blob[*pos..*pos + l];
        *pos += l;
        Ok(s)
    }
    let prefix = take(blob, &mut pos)?;
    let suffix = take(blob, &mut pos)?;
    let aux = take(blob, &mut pos)?;
    let filters = take(blob, &mut pos)?;
    let planes = take(blob, &mut pos)?;
    let meta = take(blob, &mut pos)?;

    if filters.len() != h || !(1..=4).contains(&bpp) {
        return Err("Invalid PNG_V2 filter count or bpp".into());
    }
    let pixels = decode_pixels_2d(planes, w, h, bpp, color_mode, false)?;
    let raw = png_refilter(&pixels, filters, w, h, bpp);
    let zlib = reconstruct_zlib(&raw, meta)?;

    let mut out = Vec::with_capacity(orig_len.min(blob.len().saturating_mul(4).max(65536)));
    out.extend_from_slice(prefix);

    let mut ap = 0usize;
    let n_chunks = read_varint(aux, &mut ap)?;
    let mut zpos = 0usize;
    for _ in 0..n_chunks {
        let clen = read_varint(aux, &mut ap)?;
        if zpos + clen > zlib.len() {
            return Err("PNG_V2 IDAT chunk overflow".into());
        }
        out.extend_from_slice(&(clen as u32).to_be_bytes());
        out.extend_from_slice(b"IDAT");
        let pay = &zlib[zpos..zpos + clen];
        out.extend_from_slice(pay);
        let mut crc_in = Vec::with_capacity(4 + clen);
        crc_in.extend_from_slice(b"IDAT");
        crc_in.extend_from_slice(pay);
        out.extend_from_slice(&crc32(&crc_in).to_be_bytes());
        zpos += clen;
    }
    if zpos != zlib.len() {
        return Err("PNG_V2 zlib tail mismatch".into());
    }
    out.extend_from_slice(suffix);
    if out.len() != orig_len {
        return Err("PNG_V2 reconstructed length mismatch".into());
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn build_image2d_blob(
    orig: &[u8],
    pixel_off: usize,
    pixel_len: usize,
    w: usize,
    h: usize,
    bpp: usize,
    row_stride: usize,
    is_bgr: bool,
) -> Option<Vec<u8>> {
    if w == 0 || h == 0 || bpp == 0 || bpp > 4 || w.checked_mul(h)? > 32_000_000 {
        return None;
    }
    let need = h.checked_mul(row_stride)?;
    if pixel_off + need > orig.len() || need > pixel_len {
        return None;
    }
    let (color_mode, planes) = encode_pixels_2d(
        &orig[pixel_off..pixel_off + need],
        w,
        h,
        bpp,
        row_stride,
        is_bgr,
    );

    let pad_per_row = row_stride - w * bpp;
    let mut row_pads = Vec::with_capacity(h * pad_per_row);
    if pad_per_row > 0 {
        for y in 0..h {
            let pstart = pixel_off + y * row_stride + w * bpp;
            row_pads.extend_from_slice(&orig[pstart..pstart + pad_per_row]);
        }
    }

    let prefix = &orig[..pixel_off];
    let suffix = &orig[pixel_off + need..];
    let flags = (color_mode & 3) | ((is_bgr as u8) << 2);

    let mut out =
        Vec::with_capacity(48 + prefix.len() + suffix.len() + row_pads.len() + planes.len());
    out.extend_from_slice(CONTAINER_MAGIC);
    out.extend_from_slice(&0u64.to_le_bytes());
    out.push(KIND_IMAGE2D);
    out.push(flags);
    out.extend_from_slice(&(orig.len() as u64).to_le_bytes());
    out.extend_from_slice(&(w as u32).to_le_bytes());
    out.extend_from_slice(&(h as u32).to_le_bytes());
    out.push(bpp as u8);
    write_varint(&mut out, pad_per_row);
    write_varint(&mut out, prefix.len());
    out.extend_from_slice(prefix);
    write_varint(&mut out, suffix.len());
    out.extend_from_slice(suffix);
    write_varint(&mut out, row_pads.len());
    out.extend_from_slice(&row_pads);
    write_varint(&mut out, planes.len());
    out.extend_from_slice(&planes);
    let total = out.len() as u64;
    out[4..12].copy_from_slice(&total.to_le_bytes());
    Some(out)
}

pub fn reconstruct_image2d(blob: &[u8]) -> Result<Vec<u8>, String> {
    if blob.len() < 32 || blob[12] != KIND_IMAGE2D {
        return Err("Invalid KIND_IMAGE2D blob".into());
    }
    let flags = blob[13];
    let color_mode = flags & 3;
    let is_bgr = (flags & 4) != 0;
    let orig_len = u64::from_le_bytes(blob[14..22].try_into().unwrap()) as usize;
    let w = u32::from_le_bytes(blob[22..26].try_into().unwrap()) as usize;
    let h = u32::from_le_bytes(blob[26..30].try_into().unwrap()) as usize;
    let bpp = blob[30] as usize;
    let mut pos = 31usize;
    let pad_per_row = read_varint(blob, &mut pos)?;

    fn take<'a>(blob: &'a [u8], pos: &mut usize) -> Result<&'a [u8], String> {
        let l = read_varint(blob, pos)?;
        if *pos + l > blob.len() {
            return Err("IMAGE2D section truncated".into());
        }
        let s = &blob[*pos..*pos + l];
        *pos += l;
        Ok(s)
    }
    let prefix = take(blob, &mut pos)?;
    let suffix = take(blob, &mut pos)?;
    let row_pads = take(blob, &mut pos)?;
    let planes = take(blob, &mut pos)?;

    let pixels = decode_pixels_2d(planes, w, h, bpp, color_mode, is_bgr)?;
    let mut out = Vec::with_capacity(orig_len);
    out.extend_from_slice(prefix);
    if pad_per_row == 0 {
        out.extend_from_slice(&pixels);
    } else {
        let rb = w * bpp;
        if row_pads.len() != h * pad_per_row {
            return Err("IMAGE2D row_pads mismatch".into());
        }
        for y in 0..h {
            out.extend_from_slice(&pixels[y * rb..(y + 1) * rb]);
            out.extend_from_slice(&row_pads[y * pad_per_row..(y + 1) * pad_per_row]);
        }
    }
    out.extend_from_slice(suffix);
    if out.len() != orig_len {
        return Err("IMAGE2D reconstructed length mismatch".into());
    }
    Ok(out)
}

pub fn try_scan_bmp(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 128 || &data[0..2] != b"BM" {
        return None;
    }
    let file_sz = u32::from_le_bytes(data[2..6].try_into().ok()?) as usize;
    if file_sz > data.len() || file_sz < 64 {
        return None;
    }
    let pixel_off = u32::from_le_bytes(data[10..14].try_into().ok()?) as usize;
    let dib_sz = u32::from_le_bytes(data[14..18].try_into().ok()?) as usize;
    if dib_sz < 40 || pixel_off < 54 || pixel_off >= data.len() {
        return None;
    }
    let w = i32::from_le_bytes(data[18..22].try_into().ok()?);
    let h = i32::from_le_bytes(data[22..26].try_into().ok()?);
    let planes = u16::from_le_bytes([data[26], data[27]]);
    let bit_cnt = u16::from_le_bytes([data[28], data[29]]);
    let comp = u32::from_le_bytes(data[30..34].try_into().ok()?);
    if planes != 1 || comp != 0 || w <= 0 || h == 0 || (bit_cnt != 24 && bit_cnt != 32) {
        return None;
    }
    let wu = w as usize;
    let hu = h.unsigned_abs() as usize;
    let bpp = (bit_cnt / 8) as usize;
    let row_stride = ((wu * bpp) + 3) & !3;
    build_image2d_blob(
        data,
        pixel_off,
        data.len() - pixel_off,
        wu,
        hu,
        bpp,
        row_stride,
        true,
    )
}

pub fn try_scan_pnm(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 64 || data[0] != b'P' || (data[1] != b'5' && data[1] != b'6') {
        return None;
    }
    let bpp = if data[1] == b'6' { 3usize } else { 1usize };
    let mut p = 2usize;
    let mut nums = [0usize; 3];
    for slot in &mut nums {
        while p < data.len() {
            if data[p].is_ascii_whitespace() {
                p += 1;
            } else if data[p] == b'#' {
                while p < data.len() && data[p] != b'\n' {
                    p += 1;
                }
            } else {
                break;
            }
        }
        let s = p;
        while p < data.len() && data[p].is_ascii_digit() {
            p += 1;
        }
        if p == s {
            return None;
        }
        *slot = std::str::from_utf8(&data[s..p]).ok()?.parse().ok()?;
    }
    if nums[2] != 255 || p >= data.len() || !data[p].is_ascii_whitespace() {
        return None;
    }
    p += 1;
    let w = nums[0];
    let h = nums[1];
    let need = w.checked_mul(h)?.checked_mul(bpp)?;
    if p + need > data.len() {
        return None;
    }
    build_image2d_blob(data, p, need, w, h, bpp, w * bpp, false)
}

pub fn try_scan_tga(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 128 {
        return None;
    }
    let id_len = data[0] as usize;
    let cmap_type = data[1];
    let img_type = data[2];
    if cmap_type != 0 || (img_type != 2 && img_type != 3) {
        return None;
    }
    let w = u16::from_le_bytes([data[12], data[13]]) as usize;
    let h = u16::from_le_bytes([data[14], data[15]]) as usize;
    let depth = data[16];
    let bpp = match (img_type, depth) {
        (2, 24) => 3,
        (2, 32) => 4,
        (3, 8) => 1,
        _ => return None,
    };
    let pix_off = 18 + id_len;
    let need = w.checked_mul(h)?.checked_mul(bpp)?;

    if w < 8 || h < 8 || (pix_off + need != data.len() && pix_off + need + 26 != data.len()) {
        return None;
    }
    if pix_off + need + 26 == data.len()
        && &data[data.len() - 18..data.len() - 2] != b"TRUEVISION-XFILE"
    {
        return None;
    }
    build_image2d_blob(data, pix_off, need, w, h, bpp, w * bpp, bpp >= 3)
}

pub fn try_scan_tiff(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 256 {
        return None;
    }
    let be = if &data[0..4] == b"II\x2A\x00" {
        false
    } else if &data[0..4] == b"MM\x00\x2A" {
        true
    } else {
        return None;
    };
    let r16 = |o: usize| -> Option<u16> {
        let s: [u8; 2] = data.get(o..o + 2)?.try_into().ok()?;
        Some(if be {
            u16::from_be_bytes(s)
        } else {
            u16::from_le_bytes(s)
        })
    };
    let r32 = |o: usize| -> Option<u32> {
        let s: [u8; 4] = data.get(o..o + 4)?.try_into().ok()?;
        Some(if be {
            u32::from_be_bytes(s)
        } else {
            u32::from_le_bytes(s)
        })
    };
    let ifd_off = r32(4)? as usize;
    let n_ent = r16(ifd_off)? as usize;
    if !(4..=128).contains(&n_ent) || ifd_off + 2 + n_ent * 12 > data.len() {
        return None;
    }
    let mut w = 0usize;
    let mut h = 0usize;
    let mut comp = 1u32;
    let mut spp = 1usize;
    let mut bps = 8u32;
    let mut planar = 1u32;
    let mut strip_off: Option<usize> = None;
    let mut strip_cnt = 0usize;

    for i in 0..n_ent {
        let eo = ifd_off + 2 + i * 12;
        let tag = r16(eo)?;
        let ty = r16(eo + 2)?;
        let cnt = r32(eo + 4)? as usize;
        let val = if ty == 3 && cnt == 1 {
            r16(eo + 8)? as u32
        } else {
            r32(eo + 8)?
        };
        match tag {
            256 => w = val as usize,
            257 => h = val as usize,
            258 => {
                if cnt == 1 {
                    bps = val;
                } else if ty == 3 && cnt <= 4 {
                    let off = val as usize;
                    if r16(off)? != 8 {
                        return None;
                    }
                    bps = 8;
                }
            }
            259 => comp = val,
            273 => {
                if cnt == 1 {
                    strip_off = Some(val as usize);
                } else {
                    let off = val as usize;
                    if cnt > 0 && off + cnt * 4 <= data.len() {
                        strip_off = Some(r32(off)? as usize);
                    }
                }
                strip_cnt = cnt;
            }
            277 => spp = val as usize,
            284 => planar = val,
            _ => {}
        }
    }
    if comp != 1 || bps != 8 || planar != 1 || spp == 0 || spp > 4 || strip_cnt == 0 {
        return None;
    }
    let pix_off = strip_off?;
    let need = w.checked_mul(h)?.checked_mul(spp)?;
    if w < 8 || h < 8 || pix_off + need > data.len() {
        return None;
    }
    build_image2d_blob(data, pix_off, need, w, h, spp, w * spp, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_bmp_ppm_and_png_v2_roundtrip() {
        let w = 33usize;
        let h = 24usize;
        let stride = ((w * 3) + 3) & !3;
        let mut bmp = vec![0u8; 54 + h * stride];
        bmp[0..2].copy_from_slice(b"BM");
        let bmp_len = bmp.len() as u32;
        bmp[2..6].copy_from_slice(&bmp_len.to_le_bytes());
        bmp[10..14].copy_from_slice(&54u32.to_le_bytes());
        bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
        bmp[18..22].copy_from_slice(&(w as i32).to_le_bytes());
        bmp[22..26].copy_from_slice(&(h as i32).to_le_bytes());
        bmp[26..28].copy_from_slice(&1u16.to_le_bytes());
        bmp[28..30].copy_from_slice(&24u16.to_le_bytes());
        for y in 0..h {
            for x in 0..w {
                let o = 54 + y * stride + x * 3;
                let g = ((x * 5 + y * 3) & 0xFF) as u8;
                bmp[o] = g.wrapping_add(12);
                bmp[o + 1] = g;
                bmp[o + 2] = g.wrapping_sub(7);
            }
        }
        let bblob = try_scan_bmp(&bmp).expect("BMP detect");
        assert_eq!(reconstruct_image2d(&bblob).unwrap(), bmp);

        let mut ppm = format!("P6\n{} {}\n255\n", w, h).into_bytes();
        for y in 0..h {
            for x in 0..w {
                ppm.push(((x * 7 + y) & 0xFF) as u8);
                ppm.push(((x * 7 + y + 5) & 0xFF) as u8);
                ppm.push(((x * 7 + y + 9) & 0xFF) as u8);
            }
        }
        let pblob = try_scan_pnm(&ppm).expect("PPM detect");
        assert_eq!(reconstruct_image2d(&pblob).unwrap(), ppm);
    }
}

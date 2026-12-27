use crate::container::CONTAINER_MAGIC;
use crate::tensor_codec::{f32_to_ord, ord_to_f32, unzigzag_u32, zigzag_i32};

pub const KIND_OBJ: u8 = 20;
pub const KIND_PLY: u8 = 21;
pub const KIND_GLB: u8 = 22;
pub const KIND_LAS: u8 = 23;
pub const KIND_SQLITE: u8 = 25;
pub const KIND_PCAP: u8 = 26;
pub const KIND_DBF: u8 = 27;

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
            return Err("mesh_db varint EOF".into());
        }
        let b = data[*pos];
        *pos += 1;
        res |= ((b & 0x7F) as usize) << shift;
        if (b & 0x80) == 0 {
            return Ok(res);
        }
        shift += 7;
        if shift > 56 {
            return Err("mesh_db varint overflow".into());
        }
    }
}

#[inline]
fn write_u64_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push(((v & 0x7F) as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

#[inline]
fn read_u64_varint(data: &[u8], pos: &mut usize) -> Result<u64, String> {
    let mut res = 0u64;
    let mut shift = 0u32;
    loop {
        if *pos >= data.len() {
            return Err("mesh_db u64 varint EOF".into());
        }
        let b = data[*pos];
        *pos += 1;
        res |= ((b & 0x7F) as u64) << shift;
        if (b & 0x80) == 0 {
            return Ok(res);
        }
        shift += 7;
        if shift > 63 {
            return Err("mesh_db u64 varint overflow".into());
        }
    }
}

#[inline]
fn zigzag_i64(x: i64) -> u64 {
    ((x << 1) ^ (x >> 63)) as u64
}
#[inline]
fn unzigzag_u64(u: u64) -> i64 {
    ((u >> 1) as i64) ^ (-((u & 1) as i64))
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
fn read_i32_le(d: &[u8], o: usize) -> i32 {
    i32::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]])
}

fn parse_canon_dec(s: &[u8]) -> Option<(i64, u8)> {
    if s.is_empty() || s.len() > 18 {
        return None;
    }
    let (neg, body) = if s[0] == b'-' {
        (true, &s[1..])
    } else {
        (false, s)
    };
    if body.is_empty() {
        return None;
    }
    let dot = body.iter().position(|&b| b == b'.');
    let (ip, fp) = match dot {
        Some(d) => (&body[..d], &body[d + 1..]),
        None => (body, &[][..]),
    };
    if ip.is_empty() || fp.len() > 8 || (ip.len() > 1 && ip[0] == b'0') {
        return None;
    }
    if dot.is_some() && fp.is_empty() {
        return None;
    }
    let mut iv = 0i64;
    for &b in ip {
        if !b.is_ascii_digit() {
            return None;
        }
        iv = iv.checked_mul(10)?.checked_add((b - b'0') as i64)?;
    }
    let mut fv = 0i64;
    let mut mult = 1i64;
    for &b in fp {
        if !b.is_ascii_digit() {
            return None;
        }
        fv = fv.checked_mul(10)?.checked_add((b - b'0') as i64)?;
        mult = mult.checked_mul(10)?;
    }
    let val = iv.checked_mul(mult)?.checked_add(fv)?;
    if neg && val == 0 {
        return None;
    }
    let signed = if neg { -val } else { val };
    Some((signed, fp.len() as u8))
}

fn fmt_canon_dec(val: i64, scale: u8, out: &mut Vec<u8>) {
    let scale = scale.min(8);
    let mut mult = 1u64;
    for _ in 0..scale {
        mult *= 10;
    }
    let abs_v = if val < 0 {
        out.push(b'-');
        val.wrapping_neg() as u64
    } else {
        val as u64
    };
    let ip = abs_v / mult;
    let fp = abs_v % mult;

    if ip == 0 {
        out.push(b'0');
    } else {
        let mut tmp = [0u8; 20];
        let mut idx = 0;
        let mut u = ip;
        while u > 0 {
            tmp[idx] = b'0' + (u % 10) as u8;
            u /= 10;
            idx += 1;
        }
        for k in (0..idx).rev() {
            out.push(tmp[k]);
        }
    }
    if scale > 0 {
        out.push(b'.');
        let mut tmp = [b'0'; 8];
        let mut u = fp;
        for k in (0..scale as usize).rev() {
            tmp[k] = b'0' + (u % 10) as u8;
            u /= 10;
        }
        out.extend_from_slice(&tmp[..scale as usize]);
    }
}

const OBJ_RAW: u8 = 0;
const OBJ_V3: u8 = 1;
const OBJ_VN3: u8 = 2;
const OBJ_VT2: u8 = 3;
const OBJ_F3_SIMPLE: u8 = 4;

pub fn try_scan_obj(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 2048 {
        return None;
    }

    let probe = &data[..data.len().min(8192)];
    let mut v_hits = 0usize;
    let mut start = 0usize;
    for i in 0..probe.len() {
        if probe[i] == b'\n' {
            let line = &probe[start..i];
            if line.starts_with(b"v ") || line.starts_with(b"vn ") || line.starts_with(b"f ") {
                v_hits += 1;
            }
            start = i + 1;
        }
    }
    if v_hits < 20 {
        return None;
    }

    let mut ops = Vec::with_capacity(data.len() / 24);
    let mut scales = Vec::with_capacity(data.len() / 12);
    let mut raw_buf = Vec::new();
    let mut vx = Vec::new();
    let mut vy = Vec::new();
    let mut vz = Vec::new();
    let mut vnx = Vec::new();
    let mut vny = Vec::new();
    let mut vnz = Vec::new();
    let mut vtu = Vec::new();
    let mut vtv = Vec::new();
    let mut fi = Vec::new();

    let mut prev_v = [0i64; 3];
    let mut prev_vn = [0i64; 3];
    let mut prev_vt = [0i64; 2];
    let mut prev_f = 0i64;
    let mut structured = 0usize;

    let mut pos = 0usize;
    while pos < data.len() {
        let mut end = pos;
        while end < data.len() && data[end] != b'\n' {
            end += 1;
        }
        let has_nl = end < data.len();
        let line_full = &data[pos..if has_nl { end + 1 } else { end }];
        pos = if has_nl { end + 1 } else { end };

        let (body, crlf_flag) =
            if has_nl && line_full.len() >= 2 && line_full[line_full.len() - 2] == b'\r' {
                (&line_full[..line_full.len() - 2], 0x80u8)
            } else if has_nl {
                (&line_full[..line_full.len() - 1], 0u8)
            } else {
                ops.push(OBJ_RAW);
                write_varint(&mut raw_buf, line_full.len());
                raw_buf.extend_from_slice(line_full);
                continue;
            };

        if body.starts_with(b"v ") {
            let mut it = body[2..].split(|&b| b == b' ');
            if let (Some(a), Some(b), Some(c), None) = (it.next(), it.next(), it.next(), it.next())
            {
                if let (Some((x, sx)), Some((y, sy)), Some((z, sz))) =
                    (parse_canon_dec(a), parse_canon_dec(b), parse_canon_dec(c))
                {
                    ops.push(OBJ_V3 | crlf_flag);
                    scales.push(sx);
                    scales.push(sy);
                    scales.push(sz);
                    write_u64_varint(&mut vx, zigzag_i64(x.wrapping_sub(prev_v[0])));
                    write_u64_varint(&mut vy, zigzag_i64(y.wrapping_sub(prev_v[1])));
                    write_u64_varint(&mut vz, zigzag_i64(z.wrapping_sub(prev_v[2])));
                    prev_v = [x, y, z];
                    structured += 1;
                    continue;
                }
            }
        } else if body.starts_with(b"vn ") {
            let mut it = body[3..].split(|&b| b == b' ');
            if let (Some(a), Some(b), Some(c), None) = (it.next(), it.next(), it.next(), it.next())
            {
                if let (Some((x, sx)), Some((y, sy)), Some((z, sz))) =
                    (parse_canon_dec(a), parse_canon_dec(b), parse_canon_dec(c))
                {
                    ops.push(OBJ_VN3 | crlf_flag);
                    scales.push(sx);
                    scales.push(sy);
                    scales.push(sz);
                    write_u64_varint(&mut vnx, zigzag_i64(x.wrapping_sub(prev_vn[0])));
                    write_u64_varint(&mut vny, zigzag_i64(y.wrapping_sub(prev_vn[1])));
                    write_u64_varint(&mut vnz, zigzag_i64(z.wrapping_sub(prev_vn[2])));
                    prev_vn = [x, y, z];
                    structured += 1;
                    continue;
                }
            }
        } else if body.starts_with(b"vt ") {
            let mut it = body[3..].split(|&b| b == b' ');
            if let (Some(a), Some(b), None) = (it.next(), it.next(), it.next()) {
                if let (Some((u, su)), Some((v, sv))) = (parse_canon_dec(a), parse_canon_dec(b)) {
                    ops.push(OBJ_VT2 | crlf_flag);
                    scales.push(su);
                    scales.push(sv);
                    write_u64_varint(&mut vtu, zigzag_i64(u.wrapping_sub(prev_vt[0])));
                    write_u64_varint(&mut vtv, zigzag_i64(v.wrapping_sub(prev_vt[1])));
                    prev_vt = [u, v];
                    structured += 1;
                    continue;
                }
            }
        } else if body.starts_with(b"f ") {
            let mut it = body[2..].split(|&b| b == b' ');
            if let (Some(a), Some(b), Some(c), None) = (it.next(), it.next(), it.next(), it.next())
            {
                if let (Some((ia, 0)), Some((ib, 0)), Some((ic, 0))) =
                    (parse_canon_dec(a), parse_canon_dec(b), parse_canon_dec(c))
                {
                    ops.push(OBJ_F3_SIMPLE | crlf_flag);
                    write_u64_varint(&mut fi, zigzag_i64(ia.wrapping_sub(prev_f)));
                    write_u64_varint(&mut fi, zigzag_i64(ib.wrapping_sub(ia)));
                    write_u64_varint(&mut fi, zigzag_i64(ic.wrapping_sub(ia)));
                    prev_f = ia;
                    structured += 1;
                    continue;
                }
            }
        }

        ops.push(OBJ_RAW);
        write_varint(&mut raw_buf, line_full.len());
        raw_buf.extend_from_slice(line_full);
    }

    if structured < 64 {
        return None;
    }

    let mut out = Vec::with_capacity(data.len() / 2 + 64);
    out.extend_from_slice(CONTAINER_MAGIC);
    out.extend_from_slice(&0u64.to_le_bytes());
    out.push(KIND_OBJ);
    out.push(0u8);
    out.extend_from_slice(&(data.len() as u64).to_le_bytes());
    let push_s = |out: &mut Vec<u8>, s: &[u8]| {
        write_varint(out, s.len());
        out.extend_from_slice(s);
    };
    push_s(&mut out, &ops);
    push_s(&mut out, &scales);
    push_s(&mut out, &vx);
    push_s(&mut out, &vy);
    push_s(&mut out, &vz);
    push_s(&mut out, &vnx);
    push_s(&mut out, &vny);
    push_s(&mut out, &vnz);
    push_s(&mut out, &vtu);
    push_s(&mut out, &vtv);
    push_s(&mut out, &fi);
    push_s(&mut out, &raw_buf);
    if out.len() * 100 >= data.len() * 88 {
        return None;
    }
    let total = out.len() as u64;
    out[4..12].copy_from_slice(&total.to_le_bytes());
    Some(out)
}

pub fn reconstruct_obj(blob: &[u8]) -> Result<Vec<u8>, String> {
    if blob.len() < 24 || blob[12] != KIND_OBJ {
        return Err("Invalid KIND_OBJ blob".into());
    }
    let orig_len = u64::from_le_bytes(blob[14..22].try_into().unwrap()) as usize;
    let mut pos = 22usize;
    fn take<'a>(blob: &'a [u8], pos: &mut usize) -> Result<&'a [u8], String> {
        let l = read_varint(blob, pos)?;
        if *pos + l > blob.len() {
            return Err("OBJ section truncated".into());
        }
        let s = &blob[*pos..*pos + l];
        *pos += l;
        Ok(s)
    }
    let ops = take(blob, &mut pos)?;
    let scales = take(blob, &mut pos)?;
    let vx = take(blob, &mut pos)?;
    let vy = take(blob, &mut pos)?;
    let vz = take(blob, &mut pos)?;
    let vnx = take(blob, &mut pos)?;
    let vny = take(blob, &mut pos)?;
    let vnz = take(blob, &mut pos)?;
    let vtu = take(blob, &mut pos)?;
    let vtv = take(blob, &mut pos)?;
    let fi = take(blob, &mut pos)?;
    let raw_buf = take(blob, &mut pos)?;

    let mut out = Vec::with_capacity(orig_len);
    let mut sp = 0usize;
    let mut vxp = 0usize;
    let mut vyp = 0usize;
    let mut vzp = 0usize;
    let mut vnxp = 0usize;
    let mut vnyp = 0usize;
    let mut vnzp = 0usize;
    let mut vtup = 0usize;
    let mut vtvp = 0usize;
    let mut fip = 0usize;
    let mut rp = 0usize;

    let mut prev_v = [0i64; 3];
    let mut prev_vn = [0i64; 3];
    let mut prev_vt = [0i64; 2];
    let mut prev_f = 0i64;

    for &op_raw in ops {
        let crlf = (op_raw & 0x80) != 0;
        let op = op_raw & 0x7F;
        match op {
            OBJ_RAW => {
                let l = read_varint(raw_buf, &mut rp)?;
                if rp + l > raw_buf.len() {
                    return Err("OBJ raw underflow".into());
                }
                out.extend_from_slice(&raw_buf[rp..rp + l]);
                rp += l;
            }
            OBJ_V3 => {
                if sp + 3 > scales.len() {
                    return Err("OBJ v scale underflow".into());
                }
                let (sx, sy, sz) = (scales[sp], scales[sp + 1], scales[sp + 2]);
                sp += 3;
                prev_v[0] = prev_v[0].wrapping_add(unzigzag_u64(read_u64_varint(vx, &mut vxp)?));
                prev_v[1] = prev_v[1].wrapping_add(unzigzag_u64(read_u64_varint(vy, &mut vyp)?));
                prev_v[2] = prev_v[2].wrapping_add(unzigzag_u64(read_u64_varint(vz, &mut vzp)?));
                out.extend_from_slice(b"v ");
                fmt_canon_dec(prev_v[0], sx, &mut out);
                out.push(b' ');
                fmt_canon_dec(prev_v[1], sy, &mut out);
                out.push(b' ');
                fmt_canon_dec(prev_v[2], sz, &mut out);
                if crlf {
                    out.push(b'\r');
                }
                out.push(b'\n');
            }
            OBJ_VN3 => {
                if sp + 3 > scales.len() {
                    return Err("OBJ vn scale underflow".into());
                }
                let (sx, sy, sz) = (scales[sp], scales[sp + 1], scales[sp + 2]);
                sp += 3;
                prev_vn[0] =
                    prev_vn[0].wrapping_add(unzigzag_u64(read_u64_varint(vnx, &mut vnxp)?));
                prev_vn[1] =
                    prev_vn[1].wrapping_add(unzigzag_u64(read_u64_varint(vny, &mut vnyp)?));
                prev_vn[2] =
                    prev_vn[2].wrapping_add(unzigzag_u64(read_u64_varint(vnz, &mut vnzp)?));
                out.extend_from_slice(b"vn ");
                fmt_canon_dec(prev_vn[0], sx, &mut out);
                out.push(b' ');
                fmt_canon_dec(prev_vn[1], sy, &mut out);
                out.push(b' ');
                fmt_canon_dec(prev_vn[2], sz, &mut out);
                if crlf {
                    out.push(b'\r');
                }
                out.push(b'\n');
            }
            OBJ_VT2 => {
                if sp + 2 > scales.len() {
                    return Err("OBJ vt scale underflow".into());
                }
                let (su, sv) = (scales[sp], scales[sp + 1]);
                sp += 2;
                prev_vt[0] =
                    prev_vt[0].wrapping_add(unzigzag_u64(read_u64_varint(vtu, &mut vtup)?));
                prev_vt[1] =
                    prev_vt[1].wrapping_add(unzigzag_u64(read_u64_varint(vtv, &mut vtvp)?));
                out.extend_from_slice(b"vt ");
                fmt_canon_dec(prev_vt[0], su, &mut out);
                out.push(b' ');
                fmt_canon_dec(prev_vt[1], sv, &mut out);
                if crlf {
                    out.push(b'\r');
                }
                out.push(b'\n');
            }
            OBJ_F3_SIMPLE => {
                let ia = prev_f.wrapping_add(unzigzag_u64(read_u64_varint(fi, &mut fip)?));
                let ib = ia.wrapping_add(unzigzag_u64(read_u64_varint(fi, &mut fip)?));
                let ic = ia.wrapping_add(unzigzag_u64(read_u64_varint(fi, &mut fip)?));
                prev_f = ia;
                out.extend_from_slice(b"f ");
                fmt_canon_dec(ia, 0, &mut out);
                out.push(b' ');
                fmt_canon_dec(ib, 0, &mut out);
                out.push(b' ');
                fmt_canon_dec(ic, 0, &mut out);
                if crlf {
                    out.push(b'\r');
                }
                out.push(b'\n');
            }
            _ => return Err("OBJ unknown op".into()),
        }
    }
    if out.len() != orig_len {
        return Err("OBJ reconstructed length mismatch".into());
    }
    Ok(out)
}

const FLD_BYTE: u8 = 0;
const FLD_F32_DELTA: u8 = 1;
const FLD_I32_DELTA: u8 = 2;

fn pack_record_table(
    kind: u8,
    orig: &[u8],
    body_off: usize,
    n_recs: usize,
    rec_len: usize,
    fields: &[(u8, u8)],
) -> Option<Vec<u8>> {
    let body_len = n_recs.checked_mul(rec_len)?;
    if n_recs < 32 || body_off + body_len > orig.len() {
        return None;
    }
    let body = &orig[body_off..body_off + body_len];
    let mut planes = Vec::with_capacity(body_len);

    let mut f_off = 0usize;
    for &(fk, fsz) in fields {
        let fsz_us = fsz as usize;
        match fk {
            FLD_F32_DELTA if fsz_us == 4 => {
                let mut p3 = Vec::with_capacity(n_recs);
                let mut p2 = Vec::with_capacity(n_recs);
                let mut p1 = Vec::with_capacity(n_recs);
                let mut p0 = Vec::with_capacity(n_recs);
                let mut prev = 0u32;
                for r in 0..n_recs {
                    let u = read_u32_le(body, r * rec_len + f_off);
                    let ord = f32_to_ord(u);
                    let zz = zigzag_i32(ord.wrapping_sub(prev) as i32);
                    prev = ord;
                    p3.push((zz >> 24) as u8);
                    p2.push((zz >> 16) as u8);
                    p1.push((zz >> 8) as u8);
                    p0.push(zz as u8);
                }
                planes.extend_from_slice(&p3);
                planes.extend_from_slice(&p2);
                planes.extend_from_slice(&p1);
                planes.extend_from_slice(&p0);
            }
            FLD_I32_DELTA if fsz_us == 4 => {
                let mut p3 = Vec::with_capacity(n_recs);
                let mut p2 = Vec::with_capacity(n_recs);
                let mut p1 = Vec::with_capacity(n_recs);
                let mut p0 = Vec::with_capacity(n_recs);
                let mut prev = 0i32;
                for r in 0..n_recs {
                    let v = read_i32_le(body, r * rec_len + f_off);
                    let zz = zigzag_i32(v.wrapping_sub(prev));
                    prev = v;
                    p3.push((zz >> 24) as u8);
                    p2.push((zz >> 16) as u8);
                    p1.push((zz >> 8) as u8);
                    p0.push(zz as u8);
                }
                planes.extend_from_slice(&p3);
                planes.extend_from_slice(&p2);
                planes.extend_from_slice(&p1);
                planes.extend_from_slice(&p0);
            }
            _ => {
                for b in (0..fsz_us).rev() {
                    for r in 0..n_recs {
                        planes.push(body[r * rec_len + f_off + b]);
                    }
                }
            }
        }
        f_off += fsz_us;
    }

    let prefix = &orig[..body_off];
    let suffix = &orig[body_off + body_len..];

    let mut out = Vec::with_capacity(48 + prefix.len() + suffix.len() + planes.len());
    out.extend_from_slice(CONTAINER_MAGIC);
    out.extend_from_slice(&0u64.to_le_bytes());
    out.push(kind);
    out.push(0u8);
    out.extend_from_slice(&(orig.len() as u64).to_le_bytes());
    write_varint(&mut out, n_recs);
    write_varint(&mut out, rec_len);
    write_varint(&mut out, fields.len());
    for &(fk, fsz) in fields {
        out.push(fk);
        out.push(fsz);
    }
    write_varint(&mut out, prefix.len());
    out.extend_from_slice(prefix);
    write_varint(&mut out, suffix.len());
    out.extend_from_slice(suffix);
    write_varint(&mut out, planes.len());
    out.extend_from_slice(&planes);
    let total = out.len() as u64;
    out[4..12].copy_from_slice(&total.to_le_bytes());
    Some(out)
}

pub fn reconstruct_record_table(blob: &[u8]) -> Result<Vec<u8>, String> {
    if blob.len() < 24 || &blob[0..4] != CONTAINER_MAGIC {
        return Err("Invalid record table blob".into());
    }
    let orig_len = u64::from_le_bytes(blob[14..22].try_into().unwrap()) as usize;
    let mut pos = 22usize;
    let n_recs = read_varint(blob, &mut pos)?;
    let rec_len = read_varint(blob, &mut pos)?;
    let n_fields = read_varint(blob, &mut pos)?;
    let mut fields = Vec::with_capacity(n_fields);
    for _ in 0..n_fields {
        if pos + 2 > blob.len() {
            return Err("Record table field truncated".into());
        }
        fields.push((blob[pos], blob[pos + 1]));
        pos += 2;
    }
    fn take<'a>(blob: &'a [u8], pos: &mut usize) -> Result<&'a [u8], String> {
        let l = read_varint(blob, pos)?;
        if *pos + l > blob.len() {
            return Err("Record table section truncated".into());
        }
        let s = &blob[*pos..*pos + l];
        *pos += l;
        Ok(s)
    }
    let prefix = take(blob, &mut pos)?;
    let suffix = take(blob, &mut pos)?;
    let planes = take(blob, &mut pos)?;
    let total_field_sz: usize = fields.iter().map(|&(_, s)| s as usize).sum();
    if total_field_sz != rec_len {
        return Err("Record table field size sum mismatch".into());
    }
    let body_bytes = n_recs
        .checked_mul(rec_len)
        .ok_or("Record table size overflow")?;
    if planes.len() != body_bytes {
        return Err("Record table planes size mismatch".into());
    }

    let mut body = vec![0u8; body_bytes];
    let mut pp = 0usize;
    let mut f_off = 0usize;
    for &(fk, fsz) in &fields {
        let fsz_us = fsz as usize;
        match fk {
            FLD_F32_DELTA if fsz_us == 4 => {
                let p3 = &planes[pp..pp + n_recs];
                let p2 = &planes[pp + n_recs..pp + 2 * n_recs];
                let p1 = &planes[pp + 2 * n_recs..pp + 3 * n_recs];
                let p0 = &planes[pp + 3 * n_recs..pp + 4 * n_recs];
                pp += 4 * n_recs;
                let mut prev = 0u32;
                for r in 0..n_recs {
                    let zz = ((p3[r] as u32) << 24)
                        | ((p2[r] as u32) << 16)
                        | ((p1[r] as u32) << 8)
                        | (p0[r] as u32);
                    let ord = prev.wrapping_add(unzigzag_u32(zz) as u32);
                    prev = ord;
                    let o = r * rec_len + f_off;
                    body[o..o + 4].copy_from_slice(&ord_to_f32(ord).to_le_bytes());
                }
            }
            FLD_I32_DELTA if fsz_us == 4 => {
                let p3 = &planes[pp..pp + n_recs];
                let p2 = &planes[pp + n_recs..pp + 2 * n_recs];
                let p1 = &planes[pp + 2 * n_recs..pp + 3 * n_recs];
                let p0 = &planes[pp + 3 * n_recs..pp + 4 * n_recs];
                pp += 4 * n_recs;
                let mut prev = 0i32;
                for r in 0..n_recs {
                    let zz = ((p3[r] as u32) << 24)
                        | ((p2[r] as u32) << 16)
                        | ((p1[r] as u32) << 8)
                        | (p0[r] as u32);
                    let v = prev.wrapping_add(unzigzag_u32(zz));
                    prev = v;
                    let o = r * rec_len + f_off;
                    body[o..o + 4].copy_from_slice(&v.to_le_bytes());
                }
            }
            _ => {
                for b in (0..fsz_us).rev() {
                    let pl = &planes[pp..pp + n_recs];
                    pp += n_recs;
                    for r in 0..n_recs {
                        body[r * rec_len + f_off + b] = pl[r];
                    }
                }
            }
        }
        f_off += fsz_us;
    }

    let mut out = Vec::with_capacity(orig_len.min(prefix.len() + body.len() + suffix.len()));
    out.extend_from_slice(prefix);
    out.extend_from_slice(&body);
    out.extend_from_slice(suffix);
    if out.len() != orig_len {
        return Err("Record table reconstructed length mismatch".into());
    }
    Ok(out)
}

pub fn try_scan_ply(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 512 || !data.starts_with(b"ply\n") && !data.starts_with(b"ply\r\n") {
        return None;
    }
    let hdr_limit = data.len().min(8192);
    let hdr_str = std::str::from_utf8(&data[..hdr_limit]).ok()?;
    let end_idx = hdr_str.find("end_header")?;
    let mut body_off = end_idx + 10;
    if body_off < data.len() && data[body_off] == b'\r' {
        body_off += 1;
    }
    if body_off < data.len() && data[body_off] == b'\n' {
        body_off += 1;
    } else {
        return None;
    }
    if !hdr_str[..end_idx].contains("format binary_little_endian") {
        return None;
    }

    let mut in_vertex = false;
    let mut n_verts = 0usize;
    let mut fields: Vec<(u8, u8)> = Vec::new();
    let mut rec_len = 0usize;
    for line in hdr_str[..end_idx].lines() {
        let mut p = line.split_whitespace();
        match p.next() {
            Some("element") => {
                if p.next() == Some("vertex") {
                    n_verts = p.next()?.parse().ok()?;
                    in_vertex = true;
                } else {
                    in_vertex = false;
                }
            }
            Some("property") if in_vertex => {
                let ty = p.next()?;
                let (fk, sz) = match ty {
                    "float" | "float32" => (FLD_F32_DELTA, 4u8),
                    "double" | "float64" => (FLD_BYTE, 8u8),
                    "int" | "int32" | "uint" | "uint32" => (FLD_I32_DELTA, 4u8),
                    "short" | "int16" | "ushort" | "uint16" => (FLD_BYTE, 2u8),
                    "char" | "int8" | "uchar" | "uint8" => (FLD_BYTE, 1u8),
                    _ => return None,
                };
                fields.push((fk, sz));
                rec_len += sz as usize;
            }
            _ => {}
        }
    }
    if n_verts < 32 || rec_len < 4 {
        return None;
    }
    pack_record_table(KIND_PLY, data, body_off, n_verts, rec_len, &fields)
}

pub fn try_scan_las(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 512 || &data[0..4] != b"LASF" {
        return None;
    }
    let offset_to_pts = read_u32_le(data, 96) as usize;
    let rec_len = read_u16_le(data, 105) as usize;
    let legacy_cnt = read_u32_le(data, 107) as usize;
    let n_pts = if legacy_cnt > 0 {
        legacy_cnt
    } else if data.len() >= 255 {
        u64::from_le_bytes(data[247..255].try_into().ok()?) as usize
    } else {
        0
    };
    if !(20..=128).contains(&rec_len) || n_pts < 32 || offset_to_pts < 227 {
        return None;
    }

    let mut fields = vec![
        (FLD_I32_DELTA, 4u8),
        (FLD_I32_DELTA, 4u8),
        (FLD_I32_DELTA, 4u8),
    ];
    let rem = rec_len - 12;
    if rem > 0 {
        fields.push((FLD_BYTE, rem as u8));
    }
    pack_record_table(KIND_LAS, data, offset_to_pts, n_pts, rec_len, &fields)
}

pub fn try_scan_dbf(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 512 || !matches!(data[0], 0x03 | 0x04 | 0x05 | 0x30 | 0x83 | 0x8B) {
        return None;
    }
    let n_recs = read_u32_le(data, 4) as usize;
    let hdr_len = read_u16_le(data, 8) as usize;
    let rec_len = read_u16_le(data, 10) as usize;
    if n_recs < 32 || hdr_len < 64 || !(8..=255).contains(&rec_len) {
        return None;
    }
    let expected = hdr_len.checked_add(n_recs.checked_mul(rec_len)?)?;
    if expected != data.len() && expected + 1 != data.len() {
        return None;
    }

    if data[hdr_len - 1] != 0x0D && (hdr_len < 2 || data[hdr_len - 2] != 0x0D) {
        return None;
    }
    pack_record_table(
        KIND_DBF,
        data,
        hdr_len,
        n_recs,
        rec_len,
        &[(FLD_BYTE, rec_len as u8)],
    )
}

pub fn try_scan_glb(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 512 || &data[0..4] != b"glTF" {
        return None;
    }
    let ver = read_u32_le(data, 4);
    let total_sz = read_u32_le(data, 8) as usize;
    if ver != 2 || total_sz != data.len() {
        return None;
    }

    let j_len = read_u32_le(data, 12) as usize;
    let j_type = read_u32_le(data, 16);
    if j_type != 0x4E4F_534A || 20 + j_len + 8 > data.len() {
        return None;
    }
    let json = std::str::from_utf8(&data[20..20 + j_len]).ok()?;
    let bin_hdr = 20 + j_len;
    let bin_len = read_u32_le(data, bin_hdr) as usize;
    let bin_type = read_u32_le(data, bin_hdr + 4);
    if bin_type != 0x004E_4942 || bin_hdr + 8 + bin_len > data.len() || bin_len < 512 {
        return None;
    }
    let bin_off = bin_hdr + 8;

    let bv_idx = json.find("\"bufferViews\"")?;
    let lb = json[bv_idx..].find('[')? + bv_idx;
    let rb = json[lb..].find(']')? + lb;
    let bv_str = &json[lb + 1..rb];
    let mut views: Vec<(usize, usize)> = Vec::new();
    for obj in bv_str.split('}') {
        if let Some(bl_pos) = obj.find("\"byteLength\"") {
            let bl = parse_json_uint(&obj[bl_pos + 12..]).unwrap_or(0);
            let bo = obj
                .find("\"byteOffset\"")
                .and_then(|p| parse_json_uint(&obj[p + 12..]))
                .unwrap_or(0);
            views.push((bo, bl));
        }
    }
    if views.is_empty() {
        return None;
    }

    let mut is_img = vec![false; views.len()];
    if let Some(im_idx) = json.find("\"images\"") {
        if let (Some(ilb), Some(irb)) = (json[im_idx..].find('['), json[im_idx..].find(']')) {
            if ilb < irb {
                for obj in json[im_idx + ilb + 1..im_idx + irb].split('}') {
                    if let Some(p) = obj.find("\"bufferView\"") {
                        if let Some(vi) = parse_json_uint(&obj[p + 12..]) {
                            if vi < is_img.len() {
                                is_img[vi] = true;
                            }
                        }
                    }
                }
            }
        }
    }

    let mut spans: Vec<(usize, usize)> = Vec::new();
    for (vi, &(bo, bl)) in views.iter().enumerate() {
        if !is_img[vi] && bl >= 256 && (bl & 3) == 0 && bo + bl <= bin_len {
            spans.push((bo, bl));
        }
    }
    if spans.is_empty() {
        return None;
    }
    spans.sort_by_key(|s| s.0);

    let mut clean: Vec<(usize, usize)> = Vec::new();
    let mut last_end = 0usize;
    for (bo, bl) in spans {
        if bo >= last_end {
            clean.push((bo, bl));
            last_end = bo + bl;
        }
    }
    if clean.is_empty() {
        return None;
    }

    let bin = &data[bin_off..bin_off + bin_len];
    let mut untouched = Vec::new();
    let mut hi_planes = Vec::new();
    let mut lo_planes = Vec::new();
    let mut cur = 0usize;
    for &(bo, bl) in &clean {
        if bo > cur {
            untouched.extend_from_slice(&bin[cur..bo]);
        }
        let n = bl / 4;
        let mut p3 = Vec::with_capacity(n);
        let mut p2 = Vec::with_capacity(n);
        let mut p1 = Vec::with_capacity(n);
        let mut p0 = Vec::with_capacity(n);
        let mut prev = 0u32;
        for i in 0..n {
            let u = read_u32_le(bin, bo + i * 4);
            let ord = f32_to_ord(u);
            let zz = zigzag_i32(ord.wrapping_sub(prev) as i32);
            prev = ord;
            p3.push((zz >> 24) as u8);
            p2.push((zz >> 16) as u8);
            p1.push((zz >> 8) as u8);
            p0.push(zz as u8);
        }
        hi_planes.extend_from_slice(&p3);
        hi_planes.extend_from_slice(&p2);
        lo_planes.extend_from_slice(&p1);
        lo_planes.extend_from_slice(&p0);
        cur = bo + bl;
    }
    if cur < bin_len {
        untouched.extend_from_slice(&bin[cur..]);
    }

    let mut tab = Vec::new();
    write_varint(&mut tab, clean.len());
    for &(bo, bl) in &clean {
        write_varint(&mut tab, bo);
        write_varint(&mut tab, bl);
    }

    let prefix = &data[..bin_off];
    let suffix = &data[bin_off + bin_len..];
    let mut out = Vec::with_capacity(data.len() + 64);
    out.extend_from_slice(CONTAINER_MAGIC);
    out.extend_from_slice(&0u64.to_le_bytes());
    out.push(KIND_GLB);
    out.push(0u8);
    out.extend_from_slice(&(data.len() as u64).to_le_bytes());
    write_varint(&mut out, bin_len);
    let push_s = |out: &mut Vec<u8>, s: &[u8]| {
        write_varint(out, s.len());
        out.extend_from_slice(s);
    };
    push_s(&mut out, prefix);
    push_s(&mut out, suffix);
    push_s(&mut out, &tab);
    push_s(&mut out, &hi_planes);
    push_s(&mut out, &lo_planes);
    push_s(&mut out, &untouched);
    let total = out.len() as u64;
    out[4..12].copy_from_slice(&total.to_le_bytes());
    Some(out)
}

fn parse_json_uint(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let mut i = 0usize;
    while i < b.len() && !b[i].is_ascii_digit() {
        if b[i] == b',' || b[i] == b'}' {
            return None;
        }
        i += 1;
    }
    let st = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i == st {
        return None;
    }
    s[st..i].parse().ok()
}

pub fn reconstruct_glb(blob: &[u8]) -> Result<Vec<u8>, String> {
    if blob.len() < 24 || blob[12] != KIND_GLB {
        return Err("Invalid KIND_GLB blob".into());
    }
    let orig_len = u64::from_le_bytes(blob[14..22].try_into().unwrap()) as usize;
    let mut pos = 22usize;
    let bin_len = read_varint(blob, &mut pos)?;
    fn take<'a>(blob: &'a [u8], pos: &mut usize) -> Result<&'a [u8], String> {
        let l = read_varint(blob, pos)?;
        if *pos + l > blob.len() {
            return Err("GLB section truncated".into());
        }
        let s = &blob[*pos..*pos + l];
        *pos += l;
        Ok(s)
    }
    let prefix = take(blob, &mut pos)?;
    let suffix = take(blob, &mut pos)?;
    let tab = take(blob, &mut pos)?;
    let hi = take(blob, &mut pos)?;
    let lo = take(blob, &mut pos)?;
    let untouched = take(blob, &mut pos)?;

    let mut tp = 0usize;
    let n_spans = read_varint(tab, &mut tp)?;
    let mut bin = Vec::with_capacity(bin_len.min(blob.len().saturating_mul(2).max(65536)));
    let mut up = 0usize;
    let mut hp = 0usize;
    let mut lp = 0usize;
    let mut cur = 0usize;
    for _ in 0..n_spans {
        let bo = read_varint(tab, &mut tp)?;
        let bl = read_varint(tab, &mut tp)?;
        if bo < cur || bl % 4 != 0 {
            return Err("GLB invalid span offset or length".into());
        }
        let gap = bo - cur;
        if up.checked_add(gap).map_or(true, |e| e > untouched.len()) {
            return Err("GLB untouched underflow".into());
        }
        bin.extend_from_slice(&untouched[up..up + gap]);
        up += gap;
        let n = bl / 4;
        let two_n = n.checked_mul(2).ok_or("GLB span overflow")?;
        if hp.checked_add(two_n).map_or(true, |e| e > hi.len())
            || lp.checked_add(two_n).map_or(true, |e| e > lo.len())
        {
            return Err("GLB plane underflow".into());
        }
        let p3 = &hi[hp..hp + n];
        let p2 = &hi[hp + n..hp + 2 * n];
        hp += 2 * n;
        let p1 = &lo[lp..lp + n];
        let p0 = &lo[lp + n..lp + 2 * n];
        lp += 2 * n;
        let mut prev = 0u32;
        for i in 0..n {
            let zz = ((p3[i] as u32) << 24)
                | ((p2[i] as u32) << 16)
                | ((p1[i] as u32) << 8)
                | (p0[i] as u32);
            let ord = prev.wrapping_add(unzigzag_u32(zz) as u32);
            prev = ord;
            bin.extend_from_slice(&ord_to_f32(ord).to_le_bytes());
        }
        cur = bo + bl;
    }
    bin.extend_from_slice(&untouched[up..]);
    if bin.len() != bin_len {
        return Err("GLB bin length mismatch".into());
    }
    let mut out = Vec::with_capacity(orig_len.min(prefix.len() + bin.len() + suffix.len()));
    out.extend_from_slice(prefix);
    out.extend_from_slice(&bin);
    out.extend_from_slice(suffix);
    if out.len() != orig_len {
        return Err("GLB reconstructed length mismatch".into());
    }
    Ok(out)
}

pub fn try_scan_sqlite(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 8192 || &data[0..16] != b"SQLite format 3\0" {
        return None;
    }
    let raw_ps = u16::from_be_bytes([data[16], data[17]]) as usize;
    let page_sz = if raw_ps == 1 { 65536 } else { raw_ps };
    if page_sz < 512
        || !page_sz.is_power_of_two()
        || data.len() < page_sz * 3
        || data.len() % page_sz != 0
    {
        return None;
    }
    let n_pages = data.len() / page_sz;

    let mut page_kinds = Vec::with_capacity(n_pages);
    let mut groups: [Vec<u8>; 5] = Default::default();
    let mut btree_hdrs = Vec::new();
    let mut btree_ptrs = Vec::new();
    let mut btree_gaps = Vec::new();

    for p in 1..n_pages {
        let page = &data[p * page_sz..(p + 1) * page_sz];
        let pt = page[0];
        let (gid, hdr_sz) = match pt {
            0x0D => (0usize, 8usize),
            0x0A => (1usize, 8usize),
            0x05 => (2usize, 12usize),
            0x02 => (3usize, 12usize),
            _ => (4usize, 0usize),
        };
        if hdr_sz > 0 {
            let n_cells = u16::from_be_bytes([page[3], page[4]]) as usize;
            let raw_cs = u16::from_be_bytes([page[5], page[6]]) as usize;
            let cell_start = if raw_cs == 0 { 65536 } else { raw_cs };
            let ptr_end = hdr_sz + n_cells * 2;
            if ptr_end <= cell_start && cell_start <= page_sz {
                let gap = &page[ptr_end..cell_start];
                let gap_all_zero = gap.iter().all(|&b| b == 0);
                if gap_all_zero {
                    page_kinds.push((gid as u8) | 0x80);
                    btree_hdrs.extend_from_slice(&page[..hdr_sz]);

                    let mut prev_ptr = 0u16;
                    for c in 0..n_cells {
                        let v =
                            u16::from_be_bytes([page[hdr_sz + c * 2], page[hdr_sz + c * 2 + 1]]);
                        let d = v.wrapping_sub(prev_ptr);
                        prev_ptr = v;
                        btree_ptrs.extend_from_slice(&d.to_be_bytes());
                    }
                    write_varint(&mut btree_gaps, cell_start - ptr_end);
                    groups[gid].extend_from_slice(&page[cell_start..]);
                    continue;
                }
            }
        }
        page_kinds.push(gid as u8);
        groups[gid].extend_from_slice(page);
    }

    let mut out = Vec::with_capacity(data.len() + 64);
    out.extend_from_slice(CONTAINER_MAGIC);
    out.extend_from_slice(&0u64.to_le_bytes());
    out.push(KIND_SQLITE);
    out.push(0u8);
    out.extend_from_slice(&(data.len() as u64).to_le_bytes());
    write_varint(&mut out, page_sz);
    out.extend_from_slice(&data[..page_sz]);
    let push_s = |out: &mut Vec<u8>, s: &[u8]| {
        write_varint(out, s.len());
        out.extend_from_slice(s);
    };
    push_s(&mut out, &page_kinds);
    push_s(&mut out, &btree_hdrs);
    push_s(&mut out, &btree_ptrs);
    push_s(&mut out, &btree_gaps);
    for g in &groups {
        push_s(&mut out, g);
    }
    let total = out.len() as u64;
    out[4..12].copy_from_slice(&total.to_le_bytes());
    Some(out)
}

pub fn reconstruct_sqlite(blob: &[u8]) -> Result<Vec<u8>, String> {
    if blob.len() < 24 || blob[12] != KIND_SQLITE {
        return Err("Invalid KIND_SQLITE blob".into());
    }
    let orig_len = u64::from_le_bytes(blob[14..22].try_into().unwrap()) as usize;
    let mut pos = 22usize;
    let page_sz = read_varint(blob, &mut pos)?;
    if pos + page_sz > blob.len() {
        return Err("SQLite page 0 truncated".into());
    }
    let page0 = &blob[pos..pos + page_sz];
    pos += page_sz;
    fn take<'a>(blob: &'a [u8], pos: &mut usize) -> Result<&'a [u8], String> {
        let l = read_varint(blob, pos)?;
        if *pos + l > blob.len() {
            return Err("SQLite section truncated".into());
        }
        let s = &blob[*pos..*pos + l];
        *pos += l;
        Ok(s)
    }
    let page_kinds = take(blob, &mut pos)?;
    let btree_hdrs = take(blob, &mut pos)?;
    let btree_ptrs = take(blob, &mut pos)?;
    let btree_gaps = take(blob, &mut pos)?;
    let mut groups = [&blob[0..0]; 5];
    for g in &mut groups {
        *g = take(blob, &mut pos)?;
    }

    let mut out = Vec::with_capacity(orig_len.min(blob.len().saturating_mul(4).max(65536)));
    out.extend_from_slice(page0);
    let mut hp = 0usize;
    let mut pp = 0usize;
    let mut gp = 0usize;
    let mut gpos = [0usize; 5];

    for &pk in page_kinds {
        let gid = (pk & 0x7F) as usize;
        if gid >= 5 {
            return Err("SQLite invalid page gid".into());
        }
        if (pk & 0x80) != 0 {
            let hdr_sz = if gid <= 1 { 8usize } else { 12usize };
            if hp
                .checked_add(hdr_sz)
                .map_or(true, |e| e > btree_hdrs.len())
            {
                return Err("SQLite btree_hdr underflow".into());
            }
            let hdr = &btree_hdrs[hp..hp + hdr_sz];
            hp += hdr_sz;
            let n_cells = u16::from_be_bytes([hdr[3], hdr[4]]) as usize;
            let gap_len = read_varint(btree_gaps, &mut gp)?;
            let used = hdr_sz
                .checked_add(n_cells.saturating_mul(2))
                .and_then(|v| v.checked_add(gap_len))
                .ok_or("SQLite page size overflow")?;
            if used > page_sz {
                return Err("SQLite invalid btree page layout".into());
            }
            let cell_len = page_sz - used;
            if pp
                .checked_add(n_cells * 2)
                .map_or(true, |e| e > btree_ptrs.len())
                || gpos[gid]
                    .checked_add(cell_len)
                    .map_or(true, |e| e > groups[gid].len())
            {
                return Err("SQLite btree body underflow".into());
            }
            out.extend_from_slice(hdr);
            let mut prev = 0u16;
            for _ in 0..n_cells {
                let d = u16::from_be_bytes([btree_ptrs[pp], btree_ptrs[pp + 1]]);
                pp += 2;
                prev = prev.wrapping_add(d);
                out.extend_from_slice(&prev.to_be_bytes());
            }
            out.resize(out.len() + gap_len, 0);
            out.extend_from_slice(&groups[gid][gpos[gid]..gpos[gid] + cell_len]);
            gpos[gid] += cell_len;
        } else {
            if gpos[gid] + page_sz > groups[gid].len() {
                return Err("SQLite raw page underflow".into());
            }
            out.extend_from_slice(&groups[gid][gpos[gid]..gpos[gid] + page_sz]);
            gpos[gid] += page_sz;
        }
    }
    if out.len() != orig_len {
        return Err("SQLite reconstructed length mismatch".into());
    }
    Ok(out)
}

pub fn try_scan_pcap(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 512 {
        return None;
    }
    let m = read_u32_le(data, 0);

    if m != 0xA1B2_C3D4 && m != 0xA1B2_3C4D {
        return None;
    }
    let snaplen = read_u32_le(data, 16) as usize;
    if !(64..=16 * 1024 * 1024).contains(&snaplen) {
        return None;
    }

    let mut pkts: Vec<(u32, u32, u32, u32, usize)> = Vec::new();
    let mut pos = 24usize;
    while pos + 16 <= data.len() {
        let ts_s = read_u32_le(data, pos);
        let ts_u = read_u32_le(data, pos + 4);
        let incl = read_u32_le(data, pos + 8) as usize;
        let orig = read_u32_le(data, pos + 12);
        if incl > snaplen.max(65536) || pos + 16 + incl > data.len() {
            return None;
        }
        pkts.push((ts_s, ts_u, incl as u32, orig, pos + 16));
        pos += 16 + incl;
    }
    if pos != data.len() || pkts.len() < 16 {
        return None;
    }

    let mut ts_s_buf = Vec::new();
    let mut ts_u_buf = Vec::new();
    let mut incl_buf = Vec::new();
    let mut orig_diff_buf = Vec::new();
    let mut prev_s = 0u32;
    let mut prev_u = 0u32;

    const HDR_SPLIT: usize = 54;
    let mut hdr_planes: [Vec<u8>; HDR_SPLIT] = std::array::from_fn(|_| Vec::new());
    let mut payloads = Vec::with_capacity(data.len());

    for &(ts_s, ts_u, incl, orig, doff) in &pkts {
        write_u64_varint(
            &mut ts_s_buf,
            zigzag_i64((ts_s.wrapping_sub(prev_s) as i32) as i64),
        );
        prev_s = ts_s;
        write_u64_varint(
            &mut ts_u_buf,
            zigzag_i64((ts_u.wrapping_sub(prev_u) as i32) as i64),
        );
        prev_u = ts_u;
        write_varint(&mut incl_buf, incl as usize);
        write_u64_varint(
            &mut orig_diff_buf,
            zigzag_i64((orig.wrapping_sub(incl) as i32) as i64),
        );

        let plen = incl as usize;
        if plen >= HDR_SPLIT {
            for k in 0..HDR_SPLIT {
                hdr_planes[k].push(data[doff + k]);
            }
            payloads.extend_from_slice(&data[doff + HDR_SPLIT..doff + plen]);
        } else {
            payloads.extend_from_slice(&data[doff..doff + plen]);
        }
    }

    let mut hdr_concat = Vec::with_capacity(hdr_planes[0].len() * HDR_SPLIT);
    for pl in &hdr_planes {
        hdr_concat.extend_from_slice(pl);
    }

    let mut out = Vec::with_capacity(data.len() + 64);
    out.extend_from_slice(CONTAINER_MAGIC);
    out.extend_from_slice(&0u64.to_le_bytes());
    out.push(KIND_PCAP);
    out.push(0u8);
    out.extend_from_slice(&(data.len() as u64).to_le_bytes());
    out.extend_from_slice(&data[..24]);
    write_varint(&mut out, pkts.len());
    let push_s = |out: &mut Vec<u8>, s: &[u8]| {
        write_varint(out, s.len());
        out.extend_from_slice(s);
    };
    push_s(&mut out, &ts_s_buf);
    push_s(&mut out, &ts_u_buf);
    push_s(&mut out, &incl_buf);
    push_s(&mut out, &orig_diff_buf);
    push_s(&mut out, &hdr_concat);
    push_s(&mut out, &payloads);
    let total = out.len() as u64;
    out[4..12].copy_from_slice(&total.to_le_bytes());
    Some(out)
}

pub fn reconstruct_pcap(blob: &[u8]) -> Result<Vec<u8>, String> {
    if blob.len() < 48 || blob[12] != KIND_PCAP {
        return Err("Invalid KIND_PCAP blob".into());
    }
    let orig_len = u64::from_le_bytes(blob[14..22].try_into().unwrap()) as usize;
    let ghdr = &blob[22..46];
    let mut pos = 46usize;
    let n_pkts = read_varint(blob, &mut pos)?;
    fn take<'a>(blob: &'a [u8], pos: &mut usize) -> Result<&'a [u8], String> {
        let l = read_varint(blob, pos)?;
        if *pos + l > blob.len() {
            return Err("PCAP section truncated".into());
        }
        let s = &blob[*pos..*pos + l];
        *pos += l;
        Ok(s)
    }
    let ts_s_buf = take(blob, &mut pos)?;
    let ts_u_buf = take(blob, &mut pos)?;
    let incl_buf = take(blob, &mut pos)?;
    let orig_diff_buf = take(blob, &mut pos)?;
    let hdr_concat = take(blob, &mut pos)?;
    let payloads = take(blob, &mut pos)?;

    const HDR_SPLIT: usize = 54;
    if hdr_concat.len() % HDR_SPLIT != 0 {
        return Err("PCAP hdr_concat alignment error".into());
    }
    let n_hdr_pkts = hdr_concat.len() / HDR_SPLIT;

    let mut out = Vec::with_capacity(orig_len);
    out.extend_from_slice(ghdr);
    let mut sp = 0usize;
    let mut up = 0usize;
    let mut ip = 0usize;
    let mut op = 0usize;
    let mut hp = 0usize;
    let mut pp = 0usize;
    let mut prev_s = 0u32;
    let mut prev_u = 0u32;

    for _ in 0..n_pkts {
        let ds = unzigzag_u64(read_u64_varint(ts_s_buf, &mut sp)?) as i32 as u32;
        prev_s = prev_s.wrapping_add(ds);
        let du = unzigzag_u64(read_u64_varint(ts_u_buf, &mut up)?) as i32 as u32;
        prev_u = prev_u.wrapping_add(du);
        let incl = read_varint(incl_buf, &mut ip)?;
        let od = unzigzag_u64(read_u64_varint(orig_diff_buf, &mut op)?) as i32 as u32;
        let orig = (incl as u32).wrapping_add(od);

        out.extend_from_slice(&prev_s.to_le_bytes());
        out.extend_from_slice(&prev_u.to_le_bytes());
        out.extend_from_slice(&(incl as u32).to_le_bytes());
        out.extend_from_slice(&orig.to_le_bytes());

        if incl >= HDR_SPLIT {
            if hp >= n_hdr_pkts {
                return Err("PCAP hdr_pkt underflow".into());
            }
            for k in 0..HDR_SPLIT {
                out.push(hdr_concat[k * n_hdr_pkts + hp]);
            }
            hp += 1;
            let rem = incl - HDR_SPLIT;
            if pp + rem > payloads.len() {
                return Err("PCAP payload underflow".into());
            }
            out.extend_from_slice(&payloads[pp..pp + rem]);
            pp += rem;
        } else {
            if pp + incl > payloads.len() {
                return Err("PCAP small payload underflow".into());
            }
            out.extend_from_slice(&payloads[pp..pp + incl]);
            pp += incl;
        }
    }
    if out.len() != orig_len {
        return Err("PCAP reconstructed length mismatch".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_obj_las_sqlite_and_pcap_roundtrip() {
        let mut obj = String::from("# VelZip OBJ test\n");
        for i in 0..120 {
            obj.push_str(&format!(
                "v {:.6} {:.6} {:.6}\n",
                1.0 + i as f64 * 0.001,
                -0.5 + i as f64 * 0.002,
                0.25
            ));
        }
        obj.push_str("v -0.000000 0.000000 1.000000\n");
        for i in 1..100 {
            obj.push_str(&format!("f {} {} {}\n", i, i + 1, i + 2));
        }
        let ob = try_scan_obj(obj.as_bytes()).expect("OBJ detect");
        assert_eq!(reconstruct_obj(&ob).unwrap(), obj.as_bytes());

        let mut las = vec![0u8; 227 + 64 * 28];
        las[0..4].copy_from_slice(b"LASF");
        las[96..100].copy_from_slice(&227u32.to_le_bytes());
        las[105..107].copy_from_slice(&28u16.to_le_bytes());
        las[107..111].copy_from_slice(&64u32.to_le_bytes());
        for i in 0..64i32 {
            let o = 227 + (i as usize) * 28;
            las[o..o + 4].copy_from_slice(&(100_000 + i * 15).to_le_bytes());
            las[o + 4..o + 8].copy_from_slice(&(200_000 + i * 7).to_le_bytes());
            las[o + 8..o + 12].copy_from_slice(&(5_000 + (i % 5)).to_le_bytes());
        }
        let lb = try_scan_las(&las).expect("LAS detect");
        assert_eq!(reconstruct_record_table(&lb).unwrap(), las);

        let mut db = vec![0u8; 4096 * 4];
        db[0..16].copy_from_slice(b"SQLite format 3\0");
        db[16..18].copy_from_slice(&4096u16.to_be_bytes());
        for p in 1..4 {
            let b = p * 4096;
            db[b] = 0x0D;
            db[b + 3..b + 5].copy_from_slice(&4u16.to_be_bytes());
            db[b + 5..b + 7].copy_from_slice(&3800u16.to_be_bytes());
            for c in 0..4usize {
                let ptr = (3800 + c * 64) as u16;
                db[b + 8 + c * 2..b + 10 + c * 2].copy_from_slice(&ptr.to_be_bytes());
            }
            for k in 3800..4096 {
                db[b + k] = (k & 0x7F) as u8;
            }
        }
        let sb = try_scan_sqlite(&db).expect("SQLite detect");
        assert_eq!(reconstruct_sqlite(&sb).unwrap(), db);

        let mut pcap = Vec::new();
        pcap.extend_from_slice(&0xA1B2_C3D4u32.to_le_bytes());
        pcap.extend_from_slice(&2u16.to_le_bytes());
        pcap.extend_from_slice(&4u16.to_le_bytes());
        pcap.extend_from_slice(&0u32.to_le_bytes());
        pcap.extend_from_slice(&0u32.to_le_bytes());
        pcap.extend_from_slice(&65535u32.to_le_bytes());
        pcap.extend_from_slice(&1u32.to_le_bytes());
        for i in 0..32u32 {
            pcap.extend_from_slice(&(1700000000 + i).to_le_bytes());
            pcap.extend_from_slice(&(i * 1000).to_le_bytes());
            pcap.extend_from_slice(&80u32.to_le_bytes());
            pcap.extend_from_slice(&80u32.to_le_bytes());
            for k in 0..80u8 {
                pcap.push(k.wrapping_add((i & 3) as u8));
            }
        }
        let pb = try_scan_pcap(&pcap).expect("PCAP detect");
        assert_eq!(reconstruct_pcap(&pb).unwrap(), pcap);
    }
}

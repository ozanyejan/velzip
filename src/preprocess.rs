#[cfg(test)]
use crate::fxhash::new_fx_map_with_cap;
use crate::fxhash::{new_fx_map, FxHashMap};
use crate::tensor_codec::{
    choose_f32_mode, f32_to_ord, ord_to_f32, rotl1_transpose_2b, rotl1_transpose_4b,
    rotl1_untranspose_2b, rotl1_untranspose_4b, transpose_4b_msb, untranspose_4b_msb, unzigzag_u32,
    zigzag_i32, TMODE_ORD_DELTA_SHUF, TMODE_ROTL1_SHUF,
};
use crate::text_struct::{
    apply_json_v2, apply_log_tmpl, apply_wrt_lite, apply_xml_struct, invert_json_v2,
    invert_log_tmpl, invert_wrt_lite, invert_xml_struct, TRANSFORM_JSON_V2, TRANSFORM_LOG_TMPL,
    TRANSFORM_WRT_LITE, TRANSFORM_XML_STRUCT,
};

pub const TRANSFORM_NONE: u8 = 0;
pub const TRANSFORM_UTF8_ALIAS: u8 = 1;
pub const TRANSFORM_CSV_COL: u8 = 2;
pub const TRANSFORM_JSON_COL: u8 = 3;
pub const TRANSFORM_WORD_ALIAS: u8 = 4;
pub const TRANSFORM_BCJ_X86: u8 = 5;
pub const TRANSFORM_BCJ_ARM64: u8 = 6;
pub const TRANSFORM_DELTA_STRIDE: u8 = 7;
pub const TRANSFORM_STRUCT_SHUFFLE: u8 = 8;

struct BlockFingerprint {
    ascii_pct: usize,
    nl_cnt: usize,
    lt_cnt: usize,
    quote_cnt: usize,
    colon_cnt: usize,
    comma_cnt: usize,
    zero_cnt: usize,
    unique: usize,
    h0_q8: u32,
    adj_same: usize,
}

#[inline(always)]
fn int_log2_q8(x: u32) -> u32 {
    if x <= 1 {
        return 0;
    }
    let e = 31 - x.leading_zeros();
    let frac = if e >= 8 {
        (x >> (e - 8)) & 0xFF
    } else {
        (x << (8 - e)) & 0xFF
    };

    let f = frac;
    let corr = (f * (256 - f)) >> 10;
    (e << 8) + f + corr
}

#[inline]
fn fingerprint_4k(data: &[u8]) -> BlockFingerprint {
    let n = data.len().min(4096);
    let mut cnt = [0u32; 256];
    let mut ascii = 0usize;
    let mut nl_cnt = 0usize;
    let mut lt_cnt = 0usize;
    let mut quote_cnt = 0usize;
    let mut colon_cnt = 0usize;
    let mut comma_cnt = 0usize;
    let mut adj_same = 0usize;
    let mut prev = if n > 0 { data[0] } else { 0 };
    for (i, &b) in data[..n].iter().enumerate() {
        cnt[b as usize] += 1;
        if b == b'\n' {
            nl_cnt += 1;
            ascii += 1;
        } else if b == b'\r' || b == b'\t' || (32..=126).contains(&b) {
            ascii += 1;
            match b {
                b'<' => lt_cnt += 1,
                b'"' => quote_cnt += 1,
                b':' => colon_cnt += 1,
                b',' | b'\t' | b';' => comma_cnt += 1,
                _ => {}
            }
        }
        if i > 0 && b == prev {
            adj_same += 1;
        }
        prev = b;
    }
    let log_n = int_log2_q8(n as u32) as u64;
    let mut sum_cl = 0u64;
    let mut unique = 0usize;
    for &c in &cnt {
        if c > 0 {
            unique += 1;
            sum_cl += (c as u64) * (int_log2_q8(c) as u64);
        }
    }
    let total_bits_q8 = (n as u64) * log_n - sum_cl;
    let h0_q8 = (total_bits_q8 / (n.max(1) as u64)) as u32;
    BlockFingerprint {
        ascii_pct: (ascii * 100) / n.max(1),
        nl_cnt,
        lt_cnt,
        quote_cnt,
        colon_cnt,
        comma_cnt,
        zero_cnt: cnt[0] as usize,
        unique,
        h0_q8,
        adj_same,
    }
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
            return Err("Unexpected EOF reading varint".to_string());
        }
        let b = data[*pos];
        *pos += 1;
        res |= ((b & 0x7F) as usize) << shift;
        if (b & 0x80) == 0 {
            return Ok(res);
        }
        shift += 7;
        if shift > 56 {
            return Err("Varint overflow".to_string());
        }
    }
}

pub fn apply_utf8_alias(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 512 {
        return None;
    }
    let mut used = [false; 256];
    let mut pair_counts: FxHashMap<u16, u32> = new_fx_map();
    let mut total_pairs = 0usize;

    let mut i = 0usize;
    while i < data.len() {
        let b0 = data[i];
        used[b0 as usize] = true;
        if (0xC2..=0xDF).contains(&b0) && i + 1 < data.len() {
            let b1 = data[i + 1];
            if (0x80..=0xBF).contains(&b1) {
                used[b1 as usize] = true;
                let pair = ((b0 as u16) << 8) | (b1 as u16);
                *pair_counts.entry(pair).or_insert(0) += 1;
                total_pairs += 1;
                i += 2;
                continue;
            }
        }
        i += 1;
    }

    if total_pairs * 2 * 100 < data.len() * 3 / 2 || pair_counts.is_empty() {
        return None;
    }

    let mut free_slots: Vec<u8> = Vec::new();
    for b in 0x80u16..=0xFF {
        if !used[b as usize] {
            free_slots.push(b as u8);
        }
    }
    for b in 1u8..32 {
        if b != 9 && b != 10 && b != 13 && !used[b as usize] {
            free_slots.push(b);
        }
    }
    if free_slots.is_empty() {
        return None;
    }

    let mut pairs: Vec<(u16, u32)> = pair_counts.into_iter().filter(|&(_, c)| c >= 4).collect();
    pairs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let k = pairs.len().min(free_slots.len()).min(128);
    if k == 0 {
        return None;
    }

    let mut pair_to_alias: FxHashMap<u16, u8> = new_fx_map();
    let mut out = Vec::with_capacity(1 + 3 * k + data.len());
    out.push(k as u8);
    for idx in 0..k {
        let (pair, _) = pairs[idx];
        let alias = free_slots[idx];
        pair_to_alias.insert(pair, alias);
        out.push(alias);
        out.push((pair >> 8) as u8);
        out.push((pair & 0xFF) as u8);
    }

    let mut j = 0usize;
    while j < data.len() {
        let b0 = data[j];
        if (0xC2..=0xDF).contains(&b0) && j + 1 < data.len() {
            let pair = ((b0 as u16) << 8) | (data[j + 1] as u16);
            if let Some(&alias) = pair_to_alias.get(&pair) {
                out.push(alias);
                j += 2;
                continue;
            }
        }
        out.push(b0);
        j += 1;
    }

    if out.len() + 32 < data.len() {
        Some(out)
    } else {
        None
    }
}

pub fn invert_utf8_alias(data: &[u8]) -> Result<Vec<u8>, String> {
    if data.is_empty() {
        return Err("Truncated UTF8-ALIAS header".to_string());
    }
    let k = data[0] as usize;
    let hdr_end = 1 + 3 * k;
    if data.len() < hdr_end {
        return Err("Corrupted UTF8-ALIAS header".to_string());
    }
    let mut alias_map: [Option<(u8, u8)>; 256] = [None; 256];
    for idx in 0..k {
        let base = 1 + 3 * idx;
        alias_map[data[base] as usize] = Some((data[base + 1], data[base + 2]));
    }
    let mut out = Vec::with_capacity(data.len() + data.len() / 8);
    for &b in &data[hdr_end..] {
        if let Some((b0, b1)) = alias_map[b as usize] {
            out.push(b0);
            out.push(b1);
        } else {
            out.push(b);
        }
    }
    Ok(out)
}

const COL_RAW: u8 = 0;
const COL_HEX_LOWER: u8 = 1;
const COL_IPV4_PLANES: u8 = 2;
const COL_INT_DELTA: u8 = 3;
const COL_FIXED_DEC_DELTA: u8 = 4;

fn parse_lower_hex(cell: &[u8]) -> Option<Vec<u8>> {
    if cell.len() < 8 || (cell.len() & 1) != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(cell.len() / 2);
    for chunk in cell.chunks_exact(2) {
        let hi = match chunk[0] {
            b'0'..=b'9' => chunk[0] - b'0',
            b'a'..=b'f' => chunk[0] - b'a' + 10,
            _ => return None,
        };
        let lo = match chunk[1] {
            b'0'..=b'9' => chunk[1] - b'0',
            b'a'..=b'f' => chunk[1] - b'a' + 10,
            _ => return None,
        };
        out.push((hi << 4) | lo);
    }
    Some(out)
}

fn parse_canonical_ipv4(cell: &[u8]) -> Option<[u8; 4]> {
    let s = std::str::from_utf8(cell).ok()?;
    let mut parts = s.split('.');
    let mut octs = [0u8; 4];
    for slot in &mut octs {
        let p = parts.next()?;
        if p.is_empty() || (p.len() > 1 && p.starts_with('0')) {
            return None;
        }
        *slot = p.parse::<u8>().ok()?;
    }
    if parts.next().is_some() {
        return None;
    }

    Some(octs)
}

fn parse_canonical_i64(cell: &[u8]) -> Option<i64> {
    if cell.is_empty() {
        return None;
    }
    let s = std::str::from_utf8(cell).ok()?;
    if s.starts_with('+') || (s.len() > 1 && s.starts_with('0')) || s.starts_with("-0") {
        return None;
    }
    let v = s.parse::<i64>().ok()?;
    if v.to_string().as_bytes() == cell {
        Some(v)
    } else {
        None
    }
}

fn parse_fixed_dec(cell: &[u8], expected_scale: usize) -> Option<i64> {
    let dot = cell.iter().position(|&b| b == b'.')?;
    let int_part = &cell[..dot];
    let frac_part = &cell[dot + 1..];
    if frac_part.len() != expected_scale || int_part.is_empty() {
        return None;
    }
    if int_part.len() > 1 && int_part[0] == b'0' {
        return None;
    }
    let ip: i64 = std::str::from_utf8(int_part).ok()?.parse().ok()?;
    if ip < 0 {
        return None;
    }
    let fp: i64 = std::str::from_utf8(frac_part).ok()?.parse().ok()?;
    if !frac_part.iter().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mult = 10i64.checked_pow(expected_scale as u32)?;
    let val = ip.checked_mul(mult)?.checked_add(fp)?;

    let check = format!(
        "{}.{:0width$}",
        val / mult,
        val % mult,
        width = expected_scale
    );
    if check.as_bytes() == cell {
        Some(val)
    } else {
        None
    }
}

#[inline]
fn zigzag_encode(x: i64) -> u64 {
    ((x << 1) ^ (x >> 63)) as u64
}

#[inline]
fn zigzag_decode(u: u64) -> i64 {
    ((u >> 1) as i64) ^ (-((u & 1) as i64))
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
            return Err("Unexpected EOF reading u64 varint".to_string());
        }
        let b = data[*pos];
        *pos += 1;
        res |= ((b & 0x7F) as u64) << shift;
        if (b & 0x80) == 0 {
            return Ok(res);
        }
        shift += 7;
        if shift > 63 {
            return Err("u64 varint overflow".to_string());
        }
    }
}

fn encode_column(cells: &[&[u8]], out: &mut Vec<u8>) {
    let n = cells.len();
    if n < 8 {
        out.push(COL_RAW);
        for &c in cells {
            write_varint(out, c.len());
            out.extend_from_slice(c);
        }
        return;
    }

    let sample_n = n.min(32);

    let first_len = cells[0].len();
    if first_len >= 8
        && (first_len & 1) == 0
        && cells[..sample_n]
            .iter()
            .all(|c| c.len() == first_len && parse_lower_hex(c).is_some())
    {
        let mut all_ok = true;
        let half = first_len / 2;
        let mut packed = Vec::with_capacity(n * half);
        for &c in cells {
            if c.len() == first_len {
                if let Some(p) = parse_lower_hex(c) {
                    packed.extend_from_slice(&p);
                    continue;
                }
            }
            all_ok = false;
            break;
        }
        if all_ok {
            out.push(COL_HEX_LOWER);
            write_varint(out, half);
            out.extend_from_slice(&packed);
            return;
        }
    }

    if cells[..sample_n]
        .iter()
        .all(|c| parse_canonical_ipv4(c).is_some())
    {
        let mut p0 = Vec::with_capacity(n);
        let mut p1 = Vec::with_capacity(n);
        let mut p2 = Vec::with_capacity(n);
        let mut p3 = Vec::with_capacity(n);
        let mut all_ok = true;
        for &c in cells {
            if let Some([a, b, d, e]) = parse_canonical_ipv4(c) {
                p0.push(a);
                p1.push(b);
                p2.push(d);
                p3.push(e);
            } else {
                all_ok = false;
                break;
            }
        }
        if all_ok {
            out.push(COL_IPV4_PLANES);
            out.extend_from_slice(&p0);
            out.extend_from_slice(&p1);
            out.extend_from_slice(&p2);
            out.extend_from_slice(&p3);
            return;
        }
    }

    if let Some(dot) = cells[0].iter().position(|&b| b == b'.') {
        let scale = cells[0].len().saturating_sub(dot + 1);
        if (1..=6).contains(&scale)
            && cells[..sample_n]
                .iter()
                .all(|c| parse_fixed_dec(c, scale).is_some())
        {
            let mut vals = Vec::with_capacity(n);
            let mut all_ok = true;
            for &c in cells {
                if let Some(v) = parse_fixed_dec(c, scale) {
                    vals.push(v);
                } else {
                    all_ok = false;
                    break;
                }
            }
            if all_ok {
                let mut prev = 0i64;
                let mut delta_bytes = Vec::with_capacity(n * 3);
                for &v in &vals {
                    let d = v.wrapping_sub(prev);
                    prev = v;
                    write_u64_varint(&mut delta_bytes, zigzag_encode(d));
                }
                let raw_total: usize = cells.iter().map(|c| c.len()).sum();
                if delta_bytes.len() * 10 < raw_total * 7 {
                    out.push(COL_FIXED_DEC_DELTA);
                    out.push(scale as u8);
                    out.extend_from_slice(&delta_bytes);
                    return;
                }
            }
        }
    }

    if cells[..sample_n]
        .iter()
        .all(|c| parse_canonical_i64(c).is_some())
    {
        let mut vals = Vec::with_capacity(n);
        let mut all_ok = true;
        for &c in cells {
            if let Some(v) = parse_canonical_i64(c) {
                vals.push(v);
            } else {
                all_ok = false;
                break;
            }
        }
        if all_ok {
            let mut prev = 0i64;
            let mut delta_bytes = Vec::with_capacity(n * 2);
            for &v in &vals {
                let d = v.wrapping_sub(prev);
                prev = v;
                write_u64_varint(&mut delta_bytes, zigzag_encode(d));
            }
            let raw_total: usize = cells.iter().map(|c| c.len()).sum();
            if delta_bytes.len() * 10 < raw_total * 7 {
                out.push(COL_INT_DELTA);
                out.extend_from_slice(&delta_bytes);
                return;
            }
        }
    }

    let has_nl = cells.iter().any(|c| c.contains(&b'\n'));
    if !has_nl {
        out.push(COL_RAW | 0x80);
        for (i, &c) in cells.iter().enumerate() {
            out.extend_from_slice(c);
            if i + 1 < n {
                out.push(b'\n');
            }
        }
        out.push(0);

        out.pop();
        let start =
            out.len() - (cells.iter().map(|c| c.len()).sum::<usize>() + n.saturating_sub(1));
        let body = out.split_off(start);
        write_varint(out, body.len());
        out.extend_from_slice(&body);
    } else {
        out.push(COL_RAW);
        for &c in cells {
            write_varint(out, c.len());
            out.extend_from_slice(c);
        }
    }
}

fn decode_column(data: &[u8], pos: &mut usize, n: usize) -> Result<Vec<Vec<u8>>, String> {
    if *pos >= data.len() {
        return Err("Unexpected EOF reading column tag".to_string());
    }
    let tag = data[*pos];
    *pos += 1;

    match tag {
        COL_RAW => {
            let mut cols = Vec::with_capacity(n);
            for _ in 0..n {
                let len = read_varint(data, pos)?;
                if *pos + len > data.len() {
                    return Err("Truncated COL_RAW cell".to_string());
                }
                cols.push(data[*pos..*pos + len].to_vec());
                *pos += len;
            }
            Ok(cols)
        }
        t if t == (COL_RAW | 0x80) => {
            let body_len = read_varint(data, pos)?;
            if *pos + body_len > data.len() {
                return Err("Truncated COL_RAW_NL body".to_string());
            }
            let body = &data[*pos..*pos + body_len];
            *pos += body_len;
            if n == 0 {
                return Ok(Vec::new());
            }
            let cols: Vec<Vec<u8>> = body.split(|&b| b == b'\n').map(|s| s.to_vec()).collect();
            if cols.len() != n {
                return Err(format!(
                    "COL_RAW_NL row count mismatch: {} vs {}",
                    cols.len(),
                    n
                ));
            }
            Ok(cols)
        }
        COL_HEX_LOWER => {
            const HEX: &[u8; 16] = b"0123456789abcdef";
            let half = read_varint(data, pos)?;
            if half == 0 {
                return Err("Invalid COL_HEX_LOWER width 0".to_string());
            }
            let need = n.checked_mul(half).ok_or("COL_HEX_LOWER overflow")?;
            if pos.checked_add(need).map_or(true, |e| e > data.len()) {
                return Err("Truncated COL_HEX_LOWER".to_string());
            }
            let raw = &data[*pos..*pos + need];
            *pos += need;
            let mut cols = Vec::with_capacity(n);
            for row in raw.chunks_exact(half) {
                let mut cell = Vec::with_capacity(half * 2);
                for &b in row {
                    cell.push(HEX[(b >> 4) as usize]);
                    cell.push(HEX[(b & 0x0F) as usize]);
                }
                cols.push(cell);
            }
            Ok(cols)
        }
        COL_IPV4_PLANES => {
            let need = n * 4;
            if *pos + need > data.len() {
                return Err("Truncated COL_IPV4_PLANES".to_string());
            }
            let p0 = &data[*pos..*pos + n];
            let p1 = &data[*pos + n..*pos + 2 * n];
            let p2 = &data[*pos + 2 * n..*pos + 3 * n];
            let p3 = &data[*pos + 3 * n..*pos + 4 * n];
            *pos += need;
            let mut cols = Vec::with_capacity(n);
            for i in 0..n {
                cols.push(format!("{}.{}.{}.{}", p0[i], p1[i], p2[i], p3[i]).into_bytes());
            }
            Ok(cols)
        }
        COL_INT_DELTA => {
            let mut cols = Vec::with_capacity(n);
            let mut prev = 0i64;
            for _ in 0..n {
                let d = zigzag_decode(read_u64_varint(data, pos)?);
                prev = prev.wrapping_add(d);
                cols.push(prev.to_string().into_bytes());
            }
            Ok(cols)
        }
        COL_FIXED_DEC_DELTA => {
            if *pos >= data.len() {
                return Err("Truncated COL_FIXED_DEC_DELTA scale".to_string());
            }
            let scale = data[*pos] as usize;
            *pos += 1;
            let mult = 10i64
                .checked_pow(scale as u32)
                .ok_or("Invalid decimal scale")?;
            let mut cols = Vec::with_capacity(n);
            let mut prev = 0i64;
            for _ in 0..n {
                let d = zigzag_decode(read_u64_varint(data, pos)?);
                prev = prev.wrapping_add(d);
                cols.push(
                    format!("{}.{:0width$}", prev / mult, prev % mult, width = scale).into_bytes(),
                );
            }
            Ok(cols)
        }
        other => Err(format!("Unknown column encoding tag {}", other)),
    }
}

pub fn apply_csv_col(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 1024 {
        return None;
    }

    let mut lines: Vec<&[u8]> = Vec::new();
    let mut crlf_mask: Vec<bool> = Vec::new();
    let mut start = 0usize;
    let mut tail: &[u8] = b"";
    for (i, &b) in data.iter().enumerate() {
        if b == b'\n' {
            if i > start && data[i - 1] == b'\r' {
                lines.push(&data[start..i - 1]);
                crlf_mask.push(true);
            } else {
                lines.push(&data[start..i]);
                crlf_mask.push(false);
            }
            start = i + 1;
        }
    }
    if start < data.len() {
        tail = &data[start..];
    }
    if lines.len() < 16 {
        return None;
    }

    let mut chosen_delim = None;
    let mut num_cols = 0usize;
    let sample_start = if lines.len() > 2 { 1 } else { 0 };
    let check_end = lines.len().min(sample_start + 32);
    let check_n = check_end - sample_start;
    for &delim in b",\t;" {
        let c0 = lines[sample_start].iter().filter(|&&b| b == delim).count() + 1;
        if !(3..=64).contains(&c0) {
            continue;
        }

        let mut matches = 0usize;
        for &ln in &lines[sample_start..check_end] {
            if !ln.contains(&b'"') && ln.iter().filter(|&&b| b == delim).count() + 1 == c0 {
                matches += 1;
            }
        }
        if matches * 10 >= check_n * 9 {
            chosen_delim = Some(delim);
            num_cols = c0;
            break;
        }
    }
    let delim = chosen_delim?;

    let is_crlf = crlf_mask[sample_start];
    if crlf_mask.iter().any(|&f| f != is_crlf) {
        return None;
    }

    let mut header_line: &[u8] = b"";
    let r0_cols = lines[0].iter().filter(|&&b| b == delim).count() + 1;
    let body_start = if r0_cols != num_cols || lines[0].contains(&b'"') {
        header_line = lines[0];
        1
    } else if lines.len() > 20 {
        let mut r0_digits = 0usize;
        let mut r1_digits = 0usize;
        for &b in lines[0] {
            if b.is_ascii_digit() {
                r0_digits += 1;
            }
        }
        for &b in lines[1] {
            if b.is_ascii_digit() {
                r1_digits += 1;
            }
        }
        if r0_digits == 0 && r1_digits >= 4 {
            header_line = lines[0];
            1
        } else {
            0
        }
    } else {
        0
    };

    let body_lines = &lines[body_start..];
    let num_rows = body_lines.len();
    if num_rows < 12 {
        return None;
    }

    let mut columns: Vec<Vec<&[u8]>> = (0..num_cols)
        .map(|_| Vec::with_capacity(num_rows))
        .collect();
    for &ln in body_lines {
        let mut col_idx = 0usize;
        let mut c_start = 0usize;
        for (i, &b) in ln.iter().enumerate() {
            if b == delim {
                if col_idx >= num_cols {
                    return None;
                }
                columns[col_idx].push(&ln[c_start..i]);
                col_idx += 1;
                c_start = i + 1;
            }
        }
        if col_idx + 1 != num_cols {
            return None;
        }
        columns[col_idx].push(&ln[c_start..]);
    }

    let mut out = Vec::with_capacity(data.len());
    out.push(delim);
    let flags = (is_crlf as u8) | (((!header_line.is_empty()) as u8) << 1);
    out.push(flags);
    write_varint(&mut out, num_cols);
    write_varint(&mut out, num_rows);
    if !header_line.is_empty() {
        write_varint(&mut out, header_line.len());
        out.extend_from_slice(header_line);
    }
    write_varint(&mut out, tail.len());
    out.extend_from_slice(tail);

    for col in &columns {
        encode_column(col, &mut out);
    }
    Some(out)
}

pub fn invert_csv_col(data: &[u8]) -> Result<Vec<u8>, String> {
    if data.len() < 4 {
        return Err("Truncated CSV-COL header".to_string());
    }
    let delim = data[0];
    let flags = data[1];
    let is_crlf = (flags & 1) != 0;
    let has_header = (flags & 2) != 0;
    let mut pos = 2usize;

    let num_cols = read_varint(data, &mut pos)?;
    let num_rows = read_varint(data, &mut pos)?;
    let header_line = if has_header {
        let hlen = read_varint(data, &mut pos)?;
        if pos + hlen > data.len() {
            return Err("Truncated CSV-COL header line".to_string());
        }
        let s = &data[pos..pos + hlen];
        pos += hlen;
        s
    } else {
        b""
    };
    let tail_len = read_varint(data, &mut pos)?;
    if pos + tail_len > data.len() {
        return Err("Truncated CSV-COL tail".to_string());
    }
    let tail = &data[pos..pos + tail_len];
    pos += tail_len;

    let mut columns: Vec<Vec<Vec<u8>>> = Vec::with_capacity(num_cols);
    for _ in 0..num_cols {
        columns.push(decode_column(data, &mut pos, num_rows)?);
    }

    let mut out = Vec::with_capacity(data.len() + data.len() / 4);
    if has_header {
        out.extend_from_slice(header_line);
        if is_crlf {
            out.push(b'\r');
        }
        out.push(b'\n');
    }
    for r in 0..num_rows {
        for c in 0..num_cols {
            if c > 0 {
                out.push(delim);
            }
            out.extend_from_slice(&columns[c][r]);
        }
        if is_crlf {
            out.push(b'\r');
        }
        out.push(b'\n');
    }
    out.extend_from_slice(tail);
    Ok(out)
}

fn extract_json_skeleton<'a>(line: &'a [u8]) -> Option<(Vec<u8>, Vec<&'a [u8]>)> {
    if line.len() < 4 || line[0] != b'{' {
        return None;
    }
    let mut skel = Vec::with_capacity(line.len() / 2);
    let mut vals: Vec<&'a [u8]> = Vec::new();
    let mut i = 0usize;
    let n = line.len();

    let mut stack: Vec<u8> = Vec::with_capacity(16);
    let mut expect_value = false;

    while i < n {
        let b = line[i];
        match b {
            b' ' | b'\t' => {
                skel.push(b);
                i += 1;
            }
            b'{' => {
                skel.push(b);
                stack.push(b'{');
                expect_value = false;
                i += 1;
            }
            b'[' => {
                skel.push(b);
                stack.push(b'[');
                expect_value = true;
                i += 1;
            }
            b'}' | b']' => {
                skel.push(b);
                stack.pop()?;
                expect_value = false;
                i += 1;
            }
            b':' => {
                skel.push(b);
                expect_value = true;
                i += 1;
            }
            b',' => {
                skel.push(b);
                expect_value = matches!(stack.last(), Some(b'['));
                i += 1;
            }
            b'"' => {
                let start = i;
                i += 1;
                let mut closed = false;
                while i < n {
                    if line[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if line[i] == b'"' {
                        i += 1;
                        closed = true;
                        break;
                    }
                    i += 1;
                }
                if !closed {
                    return None;
                }
                let tok = &line[start..i];
                if expect_value {
                    skel.push(b'"');
                    skel.push(0x00);
                    skel.push(b'"');
                    vals.push(&line[start + 1..i - 1]);
                    expect_value = false;
                } else {
                    if tok.contains(&0x00) {
                        return None;
                    }
                    skel.extend_from_slice(tok);
                }
            }
            b'-' | b'0'..=b'9' | b't' | b'f' | b'n' => {
                if !expect_value {
                    return None;
                }
                let start = i;
                while i < n && !matches!(line[i], b',' | b'}' | b']' | b' ' | b'\t') {
                    i += 1;
                }
                skel.push(0x00);
                vals.push(&line[start..i]);
                expect_value = false;
            }
            _ => return None,
        }
    }

    if !stack.is_empty() || vals.is_empty() {
        return None;
    }
    Some((skel, vals))
}

pub fn apply_json_col(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 1024 {
        return None;
    }

    let probe_end = data.len().min(4096);
    if !data[..probe_end].windows(2).any(|w| w == b"{\"") {
        return None;
    }
    let mut lines: Vec<&[u8]> = Vec::new();
    let mut crlf_mask: Vec<bool> = Vec::new();
    let mut start = 0usize;
    let mut tail: &[u8] = b"";
    for (i, &b) in data.iter().enumerate() {
        if b == b'\n' {
            if i > start && data[i - 1] == b'\r' {
                lines.push(&data[start..i - 1]);
                crlf_mask.push(true);
            } else {
                lines.push(&data[start..i]);
                crlf_mask.push(false);
            }
            start = i + 1;
        }
    }
    if start < data.len() {
        tail = &data[start..];
    }
    if lines.len() < 12 {
        return None;
    }
    let is_crlf = crlf_mask[0];
    if crlf_mask.iter().any(|&f| f != is_crlf) {
        return None;
    }

    let mut skel_to_id: FxHashMap<Vec<u8>, usize> = new_fx_map();
    let mut skeletons: Vec<Vec<u8>> = Vec::new();
    let mut skel_num_vals: Vec<usize> = Vec::new();
    let mut skel_cols: Vec<Vec<Vec<&[u8]>>> = Vec::new();
    let mut line_skel_ids: Vec<usize> = Vec::with_capacity(lines.len());
    let mut raw_escape_lines: Vec<&[u8]> = Vec::new();

    for &ln in &lines {
        if let Some((skel, vals)) = extract_json_skeleton(ln) {
            let sid = if let Some(&id) = skel_to_id.get(&skel) {
                id
            } else {
                if skeletons.len() >= 64 {
                    return None;
                }
                let id = skeletons.len();
                let nv = vals.len();
                skel_to_id.insert(skel.clone(), id);
                skeletons.push(skel);
                skel_num_vals.push(nv);
                skel_cols.push((0..nv).map(|_| Vec::new()).collect());
                id
            };
            let cols = &mut skel_cols[sid];
            for (j, &v) in vals.iter().enumerate() {
                cols[j].push(v);
            }
            line_skel_ids.push(sid);
        } else {
            line_skel_ids.push(usize::MAX);
            raw_escape_lines.push(ln);
        }
    }

    let matched = lines.len() - raw_escape_lines.len();
    if matched * 10 < lines.len() * 8 || skeletons.is_empty() || matched < skeletons.len() * 3 {
        return None;
    }

    let mut out = Vec::with_capacity(data.len());
    out.push(is_crlf as u8);
    write_varint(&mut out, lines.len());
    write_varint(&mut out, skeletons.len());
    for &sid in &line_skel_ids {
        out.push(if sid == usize::MAX { 0xFF } else { sid as u8 });
    }
    write_varint(&mut out, raw_escape_lines.len());
    for &rl in &raw_escape_lines {
        write_varint(&mut out, rl.len());
        out.extend_from_slice(rl);
    }
    write_varint(&mut out, tail.len());
    out.extend_from_slice(tail);

    for sid in 0..skeletons.len() {
        write_varint(&mut out, skeletons[sid].len());
        out.extend_from_slice(&skeletons[sid]);
        let nv = skel_num_vals[sid];
        let nrows = skel_cols[sid][0].len();
        write_varint(&mut out, nrows);
        write_varint(&mut out, nv);
        for j in 0..nv {
            encode_column(&skel_cols[sid][j], &mut out);
        }
    }

    if out.len() < data.len() {
        Some(out)
    } else {
        None
    }
}

pub fn invert_json_col(data: &[u8]) -> Result<Vec<u8>, String> {
    if data.len() < 4 {
        return Err("Truncated JSON-COL header".to_string());
    }
    let is_crlf = (data[0] & 1) != 0;
    let mut pos = 1usize;

    let num_lines = read_varint(data, &mut pos)?;
    let num_skels = read_varint(data, &mut pos)?;
    if pos + num_lines > data.len() {
        return Err("Truncated JSON-COL skeleton IDs".to_string());
    }
    let skel_ids = &data[pos..pos + num_lines];
    pos += num_lines;

    let num_escapes = read_varint(data, &mut pos)?;
    let mut escapes: Vec<&[u8]> = Vec::with_capacity(num_escapes);
    for _ in 0..num_escapes {
        let len = read_varint(data, &mut pos)?;
        if pos + len > data.len() {
            return Err("Truncated JSON-COL escape line".to_string());
        }
        escapes.push(&data[pos..pos + len]);
        pos += len;
    }

    let tail_len = read_varint(data, &mut pos)?;
    if pos + tail_len > data.len() {
        return Err("Truncated JSON-COL tail".to_string());
    }
    let tail = &data[pos..pos + tail_len];
    pos += tail_len;

    let mut skeletons: Vec<&[u8]> = Vec::with_capacity(num_skels);
    let mut skel_cols: Vec<Vec<Vec<Vec<u8>>>> = Vec::with_capacity(num_skels);
    let mut skel_cursors: Vec<usize> = vec![0; num_skels];

    for _ in 0..num_skels {
        let slen = read_varint(data, &mut pos)?;
        if pos + slen > data.len() {
            return Err("Truncated JSON-COL skeleton bytes".to_string());
        }
        skeletons.push(&data[pos..pos + slen]);
        pos += slen;

        let nrows = read_varint(data, &mut pos)?;
        let nv = read_varint(data, &mut pos)?;
        let mut cols = Vec::with_capacity(nv);
        for _ in 0..nv {
            cols.push(decode_column(data, &mut pos, nrows)?);
        }
        skel_cols.push(cols);
    }

    let mut out = Vec::with_capacity(data.len() * 2);
    let mut esc_cursor = 0usize;
    for &sid_u8 in skel_ids {
        if sid_u8 == 0xFF {
            if esc_cursor >= escapes.len() {
                return Err("JSON-COL escape cursor overflow".to_string());
            }
            out.extend_from_slice(escapes[esc_cursor]);
            esc_cursor += 1;
        } else {
            let sid = sid_u8 as usize;
            if sid >= num_skels {
                return Err("Invalid JSON-COL skeleton id".to_string());
            }
            let r = skel_cursors[sid];
            skel_cursors[sid] += 1;
            let skel = skeletons[sid];
            let cols = &skel_cols[sid];
            let mut v_idx = 0usize;
            for &b in skel {
                if b == 0x00 {
                    let col = cols
                        .get(v_idx)
                        .ok_or_else(|| "JSON-COL column index out of bounds".to_string())?;
                    let cell = col
                        .get(r)
                        .ok_or_else(|| "JSON-COL row index out of bounds".to_string())?;
                    out.extend_from_slice(cell);
                    v_idx += 1;
                } else {
                    out.push(b);
                }
            }
        }
        if is_crlf {
            out.push(b'\r');
        }
        out.push(b'\n');
    }
    out.extend_from_slice(tail);
    Ok(out)
}

#[cfg(test)]
#[inline(always)]
fn is_word_tok_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

#[cfg(test)]
#[inline]
fn next_word_token(data: &[u8], i: usize) -> Option<(usize, usize)> {
    let n = data.len();
    let b = data[i];
    if b == b' ' && i + 4 <= n && &data[i..i + 4] == b"    " {
        let mut end = i + 4;
        while end + 4 <= n && end - i < 28 && &data[end..end + 4] == b"    " {
            end += 4;
        }
        return Some((i, end));
    }
    if b.is_ascii_alphabetic() || b == b'_' || b >= 0x80 {
        let mut end = i + 1;
        while end < n && end - i < 27 && is_word_tok_byte(data[end]) {
            end += 1;
        }
        if end < n && data[end] == b' ' {
            end += 1;
        }
        if end - i >= 3 {
            return Some((i, end));
        }
    }
    None
}

#[cfg(test)]
pub fn apply_word_alias(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 2048 {
        return None;
    }
    let mut used = [false; 256];
    let mut text_bytes = 0usize;
    for &b in data {
        used[b as usize] = true;
        if b == b'\n' || b == b'\r' || b == b'\t' || (32..=126).contains(&b) || b >= 0x80 {
            text_bytes += 1;
        }
    }
    if text_bytes * 10 < data.len() * 8 {
        return None;
    }

    let mut free_slots: Vec<u8> = Vec::with_capacity(156);
    for b in 0x80u16..=0xFF {
        if !used[b as usize] {
            free_slots.push(b as u8);
        }
    }
    for b in 1u8..32 {
        if b != 9 && b != 10 && b != 13 && !used[b as usize] {
            free_slots.push(b);
        }
    }
    if free_slots.len() < 16 {
        return None;
    }

    let mut counts: FxHashMap<&[u8], u32> = new_fx_map_with_cap(4096);
    let mut i = 0usize;
    while i < data.len() {
        if let Some((s, e)) = next_word_token(data, i) {
            *counts.entry(&data[s..e]).or_insert(0) += 1;
            i = e;
        } else {
            i += 1;
        }
    }

    let eff_max_k = free_slots.len().min(96).min((data.len() / 1200).max(16));
    let mut ranked: Vec<(&[u8], i64)> = counts
        .into_iter()
        .filter_map(|(tok, cnt)| {
            let gain = (cnt as i64) * (tok.len() as i64 - 1) - 4 * (tok.len() as i64 + 1);
            if gain >= 48 {
                Some((tok, gain))
            } else {
                None
            }
        })
        .collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    let wk = ranked.len().min(eff_max_k);
    if wk == 0 {
        return None;
    }

    let mut chosen: Vec<&[u8]> = ranked[..wk].iter().map(|&(t, _)| t).collect();
    chosen.sort_by(|a, b| {
        let ka = (a[0] != b' ', *a.last().unwrap() != b' ', *a);
        let kb = (b[0] != b' ', *b.last().unwrap() != b' ', *b);
        ka.cmp(&kb)
    });

    let mut tok_to_alias: FxHashMap<&[u8], u8> = new_fx_map_with_cap(wk * 2);
    let mut is_word_alias = [false; 256];
    for (idx, &tok) in chosen.iter().enumerate() {
        let alias = free_slots[idx];
        tok_to_alias.insert(tok, alias);
        is_word_alias[alias as usize] = true;
    }

    let mut body = Vec::with_capacity(data.len());
    let mut j = 0usize;
    while j < data.len() {
        if let Some((s, e)) = next_word_token(data, j) {
            let tok = &data[s..e];
            if let Some(&alias) = tok_to_alias.get(tok) {
                body.push(alias);
            } else {
                body.extend_from_slice(tok);
            }
            j = e;
        } else {
            body.push(data[j]);
            j += 1;
        }
    }

    let mut utf8_entries: Vec<(u8, [u8; 2])> = Vec::new();
    if wk < free_slots.len() {
        let mut pcounts: FxHashMap<u16, u32> = new_fx_map();
        let mut u = 0usize;
        while u + 1 < body.len() {
            let b0 = body[u];
            let b1 = body[u + 1];
            if !is_word_alias[b0 as usize]
                && !is_word_alias[b1 as usize]
                && (0xC2..=0xDF).contains(&b0)
                && (0x80..=0xBF).contains(&b1)
            {
                let pair = ((b0 as u16) << 8) | (b1 as u16);
                *pcounts.entry(pair).or_insert(0) += 1;
                u += 2;
                continue;
            }
            u += 1;
        }
        let mut upairs: Vec<(u16, u32)> = pcounts.into_iter().filter(|&(_, c)| c >= 6).collect();
        upairs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let uk = upairs.len().min(free_slots.len() - wk).min(32);
        if uk > 0 {
            let mut umap: FxHashMap<u16, u8> = new_fx_map();
            for idx in 0..uk {
                let alias = free_slots[wk + idx];
                let p = upairs[idx].0;
                umap.insert(p, alias);
                utf8_entries.push((alias, [(p >> 8) as u8, (p & 0xFF) as u8]));
            }
            let mut body2 = Vec::with_capacity(body.len());
            let mut k = 0usize;
            while k < body.len() {
                if k + 1 < body.len()
                    && !is_word_alias[body[k] as usize]
                    && !is_word_alias[body[k + 1] as usize]
                    && (0xC2..=0xDF).contains(&body[k])
                    && (0x80..=0xBF).contains(&body[k + 1])
                {
                    let p = ((body[k] as u16) << 8) | (body[k + 1] as u16);
                    if let Some(&a) = umap.get(&p) {
                        body2.push(a);
                        k += 2;
                        continue;
                    }
                }
                body2.push(body[k]);
                k += 1;
            }
            body = body2;
        }
    }

    let total_k = wk + utf8_entries.len();
    let dict_bytes_len: usize =
        chosen.iter().map(|t| t.len()).sum::<usize>() + utf8_entries.len() * 2;
    let hdr_len = 2 + total_k * 2 + dict_bytes_len;
    if hdr_len > u16::MAX as usize || (hdr_len + body.len()) * 100 > data.len() * 82 {
        return None;
    }

    let mut out = Vec::with_capacity(hdr_len + body.len());
    out.push(0u8);
    out.push(total_k as u8);
    for idx in 0..wk {
        out.push(free_slots[idx]);
    }
    for &(a, _) in &utf8_entries {
        out.push(a);
    }
    for &t in &chosen {
        out.push(t.len() as u8);
    }
    out.resize(out.len() + utf8_entries.len(), 2u8);
    for &t in &chosen {
        out.extend_from_slice(t);
    }
    for &(_, p) in &utf8_entries {
        out.extend_from_slice(&p);
    }
    out.extend_from_slice(&body);
    Some(out)
}

pub fn invert_word_alias(data: &[u8]) -> Result<Vec<u8>, String> {
    if data.len() < 2 {
        return Err("Truncated WORD-ALIAS header".to_string());
    }
    if data[0] != 0 {
        return Err(format!("Unsupported WORD-ALIAS mode {}", data[0]));
    }
    let k = data[1] as usize;
    let aliases_start = 2;
    let lens_start = aliases_start + k;
    let dict_start = lens_start + k;
    if data.len() < dict_start {
        return Err("Corrupted WORD-ALIAS header".to_string());
    }
    let mut lut_off = [0u16; 256];
    let mut lut_len = [0u8; 256];
    let mut pos = dict_start;
    for idx in 0..k {
        let alias = data[aliases_start + idx] as usize;
        let len = data[lens_start + idx] as usize;
        if pos + len > data.len() || pos > u16::MAX as usize {
            return Err("Corrupted WORD-ALIAS dictionary".to_string());
        }
        lut_off[alias] = pos as u16;
        lut_len[alias] = len as u8;
        pos += len;
    }
    let body = &data[pos..];
    let mut out = Vec::with_capacity(body.len() * 2);
    for &b in body {
        let len = lut_len[b as usize] as usize;
        if len == 0 {
            out.push(b);
        } else {
            let off = lut_off[b as usize] as usize;
            out.extend_from_slice(&data[off..off + len]);
        }
    }
    Ok(out)
}

#[inline(always)]
fn sign_ext_25(v25: u32) -> u32 {
    if (v25 & 0x0100_0000) != 0 {
        v25 | 0xFF00_0000
    } else {
        v25 & 0x00FF_FFFF
    }
}

fn bcj_x86_inplace(buf: &mut [u8], encode: bool) {
    let mut i = 0usize;
    let end = buf.len().saturating_sub(5);
    let mut last_skipped_op = usize::MAX;
    while i <= end {
        let op = buf[i];
        if op == 0xE8 || op == 0xE9 {
            let msb = buf[i + 4];
            let safe = last_skipped_op == usize::MAX || i - last_skipped_op >= 5;
            if safe && (msb == 0x00 || msb == 0xFF) {
                let rel = u32::from_le_bytes([buf[i + 1], buf[i + 2], buf[i + 3], msb]);
                let ip = (i as u32).wrapping_add(5);
                let out25 = if encode {
                    rel.wrapping_add(ip)
                } else {
                    rel.wrapping_sub(ip)
                } & 0x01FF_FFFF;
                let out = sign_ext_25(out25);
                buf[i + 1..i + 5].copy_from_slice(&out.to_le_bytes());
                i += 5;
                continue;
            }
            last_skipped_op = i;
        }
        i += 1;
    }
}

pub fn apply_bcj_x86(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 1024 {
        return None;
    }
    let mut hits = 0usize;
    let mut total_e8e9 = 0usize;
    let mut i = 0usize;
    let end = data.len().saturating_sub(5);
    while i <= end {
        let op = data[i];
        if op == 0xE8 || op == 0xE9 {
            total_e8e9 += 1;
            let msb = data[i + 4];
            if msb == 0x00 || msb == 0xFF {
                hits += 1;
                i += 5;
                continue;
            }
        }
        i += 1;
    }

    if hits < 24 || hits * 100 < total_e8e9 * 18 {
        return None;
    }
    let mut out = data.to_vec();
    bcj_x86_inplace(&mut out, true);
    Some(out)
}

pub fn invert_bcj_x86(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = data.to_vec();
    bcj_x86_inplace(&mut out, false);
    Ok(out)
}

fn bcj_arm64_inplace(buf: &mut [u8], phase: usize, encode: bool) {
    let mut i = phase;
    while i + 4 <= buf.len() {
        let mut w = u32::from_le_bytes([buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]);
        if (w & 0xFC00_0000) == 0x9400_0000 {
            let pc = (i >> 2) as u32;
            let imm = w & 0x03FF_FFFF;
            let dst = if encode {
                imm.wrapping_add(pc)
            } else {
                imm.wrapping_sub(pc)
            } & 0x03FF_FFFF;
            w = 0x9400_0000 | dst;
            buf[i..i + 4].copy_from_slice(&w.to_le_bytes());
        } else if (w & 0x9F00_0000) == 0x9000_0000 {
            let page = (i >> 12) as u32;
            let imm = ((w >> 29) & 3) | ((w >> 3) & 0x1F_FFFC);
            let dst = if encode {
                imm.wrapping_add(page)
            } else {
                imm.wrapping_sub(page)
            } & 0x1F_FFFF;
            w = (w & 0x9F00_001F) | ((dst & 3) << 29) | ((dst & 0x1F_FFFC) << 3);
            buf[i..i + 4].copy_from_slice(&w.to_le_bytes());
        }
        i += 4;
    }
}

pub fn apply_bcj_arm64(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 2048 {
        return None;
    }
    let probe = &data[..data.len().min(32768)];
    let mut best_phase = None;
    let mut best_score = 0usize;
    for phase in 0..4usize {
        let mut bl_tot = 0usize;
        let mut bl_small = 0usize;
        let mut adrp_small = 0usize;
        let mut i = phase;
        while i + 4 <= probe.len() {
            let w = u32::from_le_bytes([probe[i], probe[i + 1], probe[i + 2], probe[i + 3]]);
            if (w & 0xFC00_0000) == 0x9400_0000 {
                bl_tot += 1;
                let imm = w & 0x03FF_FFFF;
                if !(0x0080_0000..0x0380_0000).contains(&imm) {
                    bl_small += 1;
                }
            } else if (w & 0x9F00_0000) == 0x9000_0000 && w != 0x9090_9090 {
                let imm = ((w >> 29) & 3) | ((w >> 3) & 0x1F_FFFC);
                if !(8192..(0x20_0000 - 8192)).contains(&imm) {
                    adrp_small += 1;
                }
            }
            i += 4;
        }
        let words = probe.len() / 4;
        let score = bl_small + adrp_small;
        if bl_tot >= 16
            && score >= 24.max(words / 128)
            && bl_small * 100 >= bl_tot * 55
            && score > best_score
        {
            best_score = score;
            best_phase = Some(phase);
        }
    }
    let phase = best_phase?;
    let mut out = Vec::with_capacity(1 + data.len());
    out.push(phase as u8);
    out.extend_from_slice(data);
    bcj_arm64_inplace(&mut out[1..], phase, true);
    Some(out)
}

pub fn invert_bcj_arm64(data: &[u8]) -> Result<Vec<u8>, String> {
    if data.is_empty() || data[0] > 3 {
        return Err("Corrupted BCJ_ARM64 header".into());
    }
    let phase = data[0] as usize;
    let mut out = data[1..].to_vec();
    bcj_arm64_inplace(&mut out, phase, false);
    Ok(out)
}

#[inline]
fn entropy_h0(slice: &[u8]) -> f64 {
    if slice.is_empty() {
        return 8.0;
    }
    let mut c = [0u32; 256];
    for &b in slice {
        c[b as usize] += 1;
    }
    let nf = slice.len() as f64;
    let mut h = 0.0f64;
    for &cnt in &c {
        if cnt > 0 {
            let p = cnt as f64 / nf;
            h -= p * p.log2();
        }
    }
    h
}

fn detect_wav_pcm16(data: &[u8]) -> Option<(usize, usize)> {
    if data.len() < 44 || &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return None;
    }
    let mut pos = 12usize;
    let mut channels = 0usize;
    let mut pcm16 = false;
    while pos + 8 <= data.len() {
        let id = &data[pos..pos + 4];
        let sz = u32::from_le_bytes(data[pos + 4..pos + 8].try_into().ok()?) as usize;
        let body = pos + 8;
        if id == b"fmt " && sz >= 16 && body + 16 <= data.len() {
            let fmt_tag = u16::from_le_bytes([data[body], data[body + 1]]);
            let ch = u16::from_le_bytes([data[body + 2], data[body + 3]]) as usize;
            let bps = u16::from_le_bytes([data[body + 14], data[body + 15]]);
            if fmt_tag == 1 && bps == 16 && (ch == 1 || ch == 2) {
                channels = ch;
                pcm16 = true;
            }
        } else if id == b"data" && pcm16 && body < data.len() {
            return Some((body, channels));
        }
        pos = body.saturating_add(sz + (sz & 1));
    }
    None
}

fn encode_pcm16_delta2(body: &[u8], channels: usize, out: &mut Vec<u8>) {
    let frame_sz = channels * 2;
    let frames = body.len() / frame_sz;
    let mut planes_hi: Vec<Vec<u8>> = (0..channels).map(|_| Vec::with_capacity(frames)).collect();
    let mut planes_lo: Vec<Vec<u8>> = (0..channels).map(|_| Vec::with_capacity(frames)).collect();
    let mut p1 = [0i16; 2];
    let mut p2 = [0i16; 2];

    for f in 0..frames {
        let base = f * frame_sz;
        let mut s = [0i16; 2];
        for c in 0..channels {
            s[c] = i16::from_le_bytes([body[base + c * 2], body[base + c * 2 + 1]]);
        }

        let vals = if channels == 2 {
            let side = s[0].wrapping_sub(s[1]);
            let mid = s[1].wrapping_add(side >> 1);
            [mid, side]
        } else {
            [s[0], 0]
        };
        for c in 0..channels {
            let cur = vals[c];

            let pred = p1[c].wrapping_shl(1).wrapping_sub(p2[c]);
            let res = cur.wrapping_sub(pred);
            p2[c] = p1[c];
            p1[c] = cur;
            let [lo, hi] = res.to_le_bytes();
            planes_hi[c].push(hi);
            planes_lo[c].push(lo);
        }
    }
    for c in 0..channels {
        out.extend_from_slice(&planes_hi[c]);
    }
    for c in 0..channels {
        out.extend_from_slice(&planes_lo[c]);
    }
    let rem = frames * frame_sz;
    if rem < body.len() {
        out.extend_from_slice(&body[rem..]);
    }
}

fn decode_pcm16_delta2(body: &[u8], channels: usize, out: &mut Vec<u8>) {
    let frame_sz = channels * 2;
    let frames = body.len() / frame_sz;
    let rem = frames * frame_sz;
    let mut p1 = [0i16; 2];
    let mut p2 = [0i16; 2];
    out.reserve(body.len());

    for f in 0..frames {
        let mut vals = [0i16; 2];
        for c in 0..channels {
            let hi = body[c * frames + f];
            let lo = body[(channels + c) * frames + f];
            let res = i16::from_le_bytes([lo, hi]);
            let pred = p1[c].wrapping_shl(1).wrapping_sub(p2[c]);
            let cur = res.wrapping_add(pred);
            p2[c] = p1[c];
            p1[c] = cur;
            vals[c] = cur;
        }
        if channels == 2 {
            let mid = vals[0];
            let side = vals[1];
            let r = mid.wrapping_sub(side >> 1);
            let l = r.wrapping_add(side);
            out.extend_from_slice(&l.to_le_bytes());
            out.extend_from_slice(&r.to_le_bytes());
        } else {
            out.extend_from_slice(&vals[0].to_le_bytes());
        }
    }
    if rem < body.len() {
        out.extend_from_slice(&body[rem..]);
    }
}

pub fn apply_delta_stride(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 2048 {
        return None;
    }

    if let Some((hdr_skip, ch)) = detect_wav_pcm16(data) {
        if data.len() > hdr_skip + 512 {
            let mut out = Vec::with_capacity(data.len() + 8);
            out.push(1u8);
            out.push(ch as u8);
            write_varint(&mut out, hdr_skip);
            out.extend_from_slice(&data[..hdr_skip]);
            encode_pcm16_delta2(&data[hdr_skip..], ch, &mut out);
            return Some(out);
        }
    }

    let probe_len = data.len().min(8192);
    let probe = &data[..probe_len];
    let h_raw = entropy_h0(probe);

    let mut best_gain = 0.45f64;
    let mut best_choice: Option<(u8, u8)> = None;

    for ch in [2usize, 1usize] {
        let mut tmp = Vec::with_capacity(probe_len);
        encode_pcm16_delta2(probe, ch, &mut tmp);
        let gain = h_raw - entropy_h0(&tmp);
        if gain > best_gain {
            best_gain = gain;
            best_choice = Some((1, ch as u8));
        }
    }

    for stride in [4usize, 3, 2, 8] {
        let mut tmp = Vec::with_capacity(probe_len);
        let frames = probe_len / stride;
        for c in 0..stride {
            let mut prev = 0u8;
            for f in 0..frames {
                let b = probe[f * stride + c];
                tmp.push(b.wrapping_sub(prev));
                prev = b;
            }
        }
        let gain = h_raw - entropy_h0(&tmp);
        if gain > best_gain {
            best_gain = gain;
            best_choice = Some((0, stride as u8));
        }
    }

    let (mode, param) = best_choice?;
    let mut out = Vec::with_capacity(data.len() + 8);
    out.push(mode);
    out.push(param);
    write_varint(&mut out, 0);
    if mode == 1 {
        encode_pcm16_delta2(data, param as usize, &mut out);
    } else {
        let stride = param as usize;
        let frames = data.len() / stride;
        for c in 0..stride {
            let mut prev = 0u8;
            for f in 0..frames {
                let b = data[f * stride + c];
                out.push(b.wrapping_sub(prev));
                prev = b;
            }
        }
        out.extend_from_slice(&data[frames * stride..]);
    }
    Some(out)
}

pub fn invert_delta_stride(data: &[u8]) -> Result<Vec<u8>, String> {
    if data.len() < 3 {
        return Err("Truncated DELTA_STRIDE header".into());
    }
    let mode = data[0];
    let param = data[1] as usize;
    let mut pos = 2usize;
    let hdr_skip = read_varint(data, &mut pos)?;
    if pos + hdr_skip > data.len() {
        return Err("Truncated DELTA_STRIDE skip header".into());
    }
    let mut out = Vec::with_capacity(data.len());
    out.extend_from_slice(&data[pos..pos + hdr_skip]);
    let body = &data[pos + hdr_skip..];

    match mode {
        1 => {
            if param != 1 && param != 2 {
                return Err("Invalid PCM16 channels".into());
            }
            decode_pcm16_delta2(body, param, &mut out);
            Ok(out)
        }
        0 => {
            if param == 0 || param > 16 {
                return Err("Invalid stride".into());
            }
            let frames = body.len() / param;
            let rem = frames * param;
            let base_out = out.len();
            out.resize(base_out + body.len(), 0);
            for c in 0..param {
                let mut prev = 0u8;
                for f in 0..frames {
                    let v = prev.wrapping_add(body[c * frames + f]);
                    out[base_out + f * param + c] = v;
                    prev = v;
                }
            }
            out[base_out + rem..].copy_from_slice(&body[rem..]);
            Ok(out)
        }
        other => Err(format!("Unknown DELTA_STRIDE mode {}", other)),
    }
}

#[inline]
fn shuffled_plane_entropy(slice: &[u8], w: usize) -> f64 {
    let recs = slice.len() / w;
    if recs < 16 {
        return 8.0;
    }
    let nf = recs as f64;
    let mut sum_h = 0.0f64;
    for p in 0..w {
        let mut c = [0u32; 256];
        for r in 0..recs {
            c[slice[r * w + p] as usize] += 1;
        }
        let mut h = 0.0f64;
        for &cnt in &c {
            if cnt > 0 {
                let pr = cnt as f64 / nf;
                h -= pr * pr.log2();
            }
        }
        sum_h += h;
    }
    sum_h / (w as f64)
}

pub fn apply_struct_shuffle(data: &[u8]) -> Option<Vec<u8>> {
    let n = data.len();
    if n < 2048 {
        return None;
    }

    if n >= 84 + 50 * 16 {
        let n_tris = u32::from_le_bytes(data[80..84].try_into().unwrap()) as usize;
        if n_tris >= 16 && n_tris.saturating_mul(50).saturating_add(84) == n {
            return Some(encode_struct_shuffle(data, 84, 50, 4, true));
        }
    }
    if n >= 50 * 64 {
        let probe_recs = (n.min(16384) / 50).saturating_sub(1);
        if probe_recs >= 32 {
            for phase in 0..50usize {
                let mut zero_attr = 0usize;
                for r in 0..probe_recs {
                    let o = phase + r * 50 + 48;
                    if data[o] == 0 && data[o + 1] == 0 {
                        zero_attr += 1;
                    }
                }
                if zero_attr * 100 >= probe_recs * 95 {
                    let h_raw = entropy_h0(&data[phase..phase + probe_recs * 50]);
                    let mut c3 = [0u32; 256];
                    for r in 0..probe_recs {
                        for f in 0..12 {
                            c3[data[phase + r * 50 + f * 4 + 3] as usize] += 1;
                        }
                    }
                    let nf = (probe_recs * 12) as f64;
                    let mut h3 = 0.0f64;
                    for &cnt in &c3 {
                        if cnt > 0 {
                            let p = cnt as f64 / nf;
                            h3 -= p * p.log2();
                        }
                    }
                    if h3 + 1.5 < h_raw {
                        return Some(encode_struct_shuffle(data, phase, 50, 4, true));
                    }
                }
            }
        }
    }

    let probe_n = n.min(32768);
    let h_raw = entropy_h0(&data[..probe_n]);
    if h_raw < 6.0 {
        return None;
    }
    let mut best_gain = 0.50f64;
    let mut best_cfg: Option<(usize, usize, u8)> = None;

    for &(off, w) in &[
        (0usize, 2usize),
        (0, 4),
        (1, 4),
        (2, 4),
        (3, 4),
        (0, 8),
        (0, 12),
        (0, 16),
        (0, 20),
        (0, 24),
        (0, 32),
        (0, 48),
        (0, 64),
    ] {
        if probe_n < off + w * 32 {
            continue;
        }
        let gain = h_raw - shuffled_plane_entropy(&data[off..probe_n], w);
        if gain > best_gain {
            best_gain = gain;
            best_cfg = Some((off, w, 0u8));
        }
    }

    let (offset, width, mut flags) = best_cfg?;

    if width == 4 && probe_n >= offset + 1024 {
        let m = choose_f32_mode(&data[offset..probe_n]);
        if m == TMODE_ORD_DELTA_SHUF {
            flags = 8;
        } else if m == TMODE_ROTL1_SHUF {
            let recs = (probe_n - offset) / 4;
            let mut p3_raw = vec![0u8; recs];
            let mut p3_rot = vec![0u8; recs];
            for r in 0..recs {
                let o = offset + r * 4;
                p3_raw[r] = data[o + 3];
                let u = u32::from_le_bytes([data[o], data[o + 1], data[o + 2], data[o + 3]])
                    .rotate_left(1);
                p3_rot[r] = (u >> 24) as u8;
            }
            if entropy_h0(&p3_rot) + 0.08 < entropy_h0(&p3_raw) {
                flags = 4;
            }
        }
    } else if width == 2 && probe_n >= offset + 1024 {
        let recs = (probe_n - offset) / 2;
        let mut p1_raw = vec![0u8; recs];
        let mut p1_rot = vec![0u8; recs];
        for r in 0..recs {
            let o = offset + r * 2;
            p1_raw[r] = data[o + 1];
            let u = u16::from_le_bytes([data[o], data[o + 1]]).rotate_left(1);
            p1_rot[r] = (u >> 8) as u8;
        }
        if entropy_h0(&p1_rot) + 0.12 < entropy_h0(&p1_raw) {
            flags = 4;
        }
    }
    Some(encode_struct_shuffle_v2(data, offset, width, width, flags))
}

fn encode_struct_shuffle(
    data: &[u8],
    offset: usize,
    stride: usize,
    width: usize,
    stl_mode: bool,
) -> Vec<u8> {
    encode_struct_shuffle_v2(data, offset, stride, width, if stl_mode { 2 } else { 0 })
}

fn encode_struct_shuffle_v2(
    data: &[u8],
    offset: usize,
    stride: usize,
    width: usize,
    flags: u8,
) -> Vec<u8> {
    let n = data.len();
    let body = &data[offset..];
    let mut out = Vec::with_capacity(5 + n);
    out.push(flags);
    out.extend_from_slice(&(offset as u16).to_le_bytes());
    out.push(stride as u8);
    out.push(width as u8);
    out.extend_from_slice(&data[..offset]);

    if (flags & 2) != 0 {
        let recs = body.len() / 50;
        let rem = recs * 50;
        let mut p3 = Vec::with_capacity(recs * 12);
        let mut p2 = Vec::with_capacity(recs * 12);
        let mut p1 = Vec::with_capacity(recs * 12);
        let mut p0 = Vec::with_capacity(recs * 12);
        let mut a1 = Vec::with_capacity(recs);
        let mut a0 = Vec::with_capacity(recs);
        for r in 0..recs {
            let base = r * 50;
            for f in 0..12 {
                let o = base + f * 4;
                p0.push(body[o]);
                p1.push(body[o + 1]);
                p2.push(body[o + 2]);
                p3.push(body[o + 3]);
            }
            a0.push(body[base + 48]);
            a1.push(body[base + 49]);
        }
        out.extend_from_slice(&p3);
        out.extend_from_slice(&p2);
        out.extend_from_slice(&p1);
        out.extend_from_slice(&p0);
        out.extend_from_slice(&a1);
        out.extend_from_slice(&a0);
        out.extend_from_slice(&body[rem..]);
    } else if (flags & 4) != 0 && width == 4 {
        let recs = body.len() / 4;
        let rem = recs * 4;
        let mut p3 = vec![0u8; recs];
        let mut p2 = vec![0u8; recs];
        let mut p1 = vec![0u8; recs];
        let mut p0 = vec![0u8; recs];
        rotl1_transpose_4b(&body[..rem], &mut p3, &mut p2, &mut p1, &mut p0);
        out.extend_from_slice(&p3);
        out.extend_from_slice(&p2);
        out.extend_from_slice(&p1);
        out.extend_from_slice(&p0);
        out.extend_from_slice(&body[rem..]);
    } else if (flags & 4) != 0 && width == 2 {
        let recs = body.len() / 2;
        let rem = recs * 2;
        let mut hi = vec![0u8; recs];
        let mut lo = vec![0u8; recs];
        rotl1_transpose_2b(&body[..rem], &mut hi, &mut lo);
        out.extend_from_slice(&hi);
        out.extend_from_slice(&lo);
        out.extend_from_slice(&body[rem..]);
    } else if (flags & 8) != 0 && width == 4 {
        let recs = body.len() / 4;
        let rem = recs * 4;
        let mut p3 = vec![0u8; recs];
        let mut p2 = vec![0u8; recs];
        let mut p1 = vec![0u8; recs];
        let mut p0 = vec![0u8; recs];
        let mut prev = 0u32;
        for i in 0..recs {
            let u = u32::from_le_bytes([
                body[i * 4],
                body[i * 4 + 1],
                body[i * 4 + 2],
                body[i * 4 + 3],
            ]);
            let ord = f32_to_ord(u);
            let zz = zigzag_i32(ord.wrapping_sub(prev) as i32);
            prev = ord;
            p3[i] = (zz >> 24) as u8;
            p2[i] = (zz >> 16) as u8;
            p1[i] = (zz >> 8) as u8;
            p0[i] = zz as u8;
        }
        out.extend_from_slice(&p3);
        out.extend_from_slice(&p2);
        out.extend_from_slice(&p1);
        out.extend_from_slice(&p0);
        out.extend_from_slice(&body[rem..]);
    } else if width == 4 {
        let recs = body.len() / 4;
        let rem = recs * 4;
        let mut p3 = vec![0u8; recs];
        let mut p2 = vec![0u8; recs];
        let mut p1 = vec![0u8; recs];
        let mut p0 = vec![0u8; recs];
        transpose_4b_msb(&body[..rem], &mut p3, &mut p2, &mut p1, &mut p0);
        out.extend_from_slice(&p3);
        out.extend_from_slice(&p2);
        out.extend_from_slice(&p1);
        out.extend_from_slice(&p0);
        out.extend_from_slice(&body[rem..]);
    } else {
        let recs = body.len() / width;
        let rem = recs * width;
        for p in (0..width).rev() {
            for r in 0..recs {
                out.push(body[r * width + p]);
            }
        }
        out.extend_from_slice(&body[rem..]);
    }
    out
}

pub fn invert_struct_shuffle(data: &[u8]) -> Result<Vec<u8>, String> {
    if data.len() < 5 {
        return Err("Truncated STRUCT_SHUFFLE header".into());
    }
    let flags = data[0];
    let offset = u16::from_le_bytes([data[1], data[2]]) as usize;
    let _stride = data[3] as usize;
    let width = data[4] as usize;
    if 5 + offset > data.len() || width == 0 {
        return Err("Corrupted STRUCT_SHUFFLE header".into());
    }
    let mut out = Vec::with_capacity(data.len() - 5);
    out.extend_from_slice(&data[5..5 + offset]);
    let body = &data[5 + offset..];

    if (flags & 2) != 0 {
        let recs = body.len() / 50;
        let rem = recs * 50;
        let f_len = recs * 12;
        let p3 = &body[0..f_len];
        let p2 = &body[f_len..2 * f_len];
        let p1 = &body[2 * f_len..3 * f_len];
        let p0 = &body[3 * f_len..4 * f_len];
        let a1 = &body[4 * f_len..4 * f_len + recs];
        let a0 = &body[4 * f_len + recs..4 * f_len + 2 * recs];
        for r in 0..recs {
            for f in 0..12 {
                let idx = r * 12 + f;
                out.push(p0[idx]);
                out.push(p1[idx]);
                out.push(p2[idx]);
                out.push(p3[idx]);
            }
            out.push(a0[r]);
            out.push(a1[r]);
        }
        out.extend_from_slice(&body[rem..]);
    } else if (flags & 4) != 0 && width == 4 {
        let recs = body.len() / 4;
        let rem = recs * 4;
        let base_out = out.len();
        out.resize(base_out + body.len(), 0);
        rotl1_untranspose_4b(
            &body[0..recs],
            &body[recs..2 * recs],
            &body[2 * recs..3 * recs],
            &body[3 * recs..4 * recs],
            &mut out[base_out..base_out + rem],
        );
        out[base_out + rem..].copy_from_slice(&body[rem..]);
    } else if (flags & 4) != 0 && width == 2 {
        let recs = body.len() / 2;
        let rem = recs * 2;
        let base_out = out.len();
        out.resize(base_out + body.len(), 0);
        rotl1_untranspose_2b(
            &body[0..recs],
            &body[recs..2 * recs],
            &mut out[base_out..base_out + rem],
        );
        out[base_out + rem..].copy_from_slice(&body[rem..]);
    } else if (flags & 8) != 0 && width == 4 {
        let recs = body.len() / 4;
        let rem = recs * 4;
        let p3 = &body[0..recs];
        let p2 = &body[recs..2 * recs];
        let p1 = &body[2 * recs..3 * recs];
        let p0 = &body[3 * recs..4 * recs];
        let mut prev = 0u32;
        for i in 0..recs {
            let zz = ((p3[i] as u32) << 24)
                | ((p2[i] as u32) << 16)
                | ((p1[i] as u32) << 8)
                | (p0[i] as u32);
            let ord = prev.wrapping_add(unzigzag_u32(zz) as u32);
            prev = ord;
            out.extend_from_slice(&ord_to_f32(ord).to_le_bytes());
        }
        out.extend_from_slice(&body[rem..]);
    } else if width == 4 {
        let recs = body.len() / 4;
        let rem = recs * 4;
        let base_out = out.len();
        out.resize(base_out + body.len(), 0);
        untranspose_4b_msb(
            &body[0..recs],
            &body[recs..2 * recs],
            &body[2 * recs..3 * recs],
            &body[3 * recs..4 * recs],
            &mut out[base_out..base_out + rem],
        );
        out[base_out + rem..].copy_from_slice(&body[rem..]);
    } else {
        let recs = body.len() / width;
        let rem = recs * width;
        let base_out = out.len();
        out.resize(base_out + body.len(), 0);
        for (pi, p) in (0..width).rev().enumerate() {
            let plane = &body[pi * recs..(pi + 1) * recs];
            for r in 0..recs {
                out[base_out + r * width + p] = plane[r];
            }
        }
        out[base_out + rem..].copy_from_slice(&body[rem..]);
    }
    Ok(out)
}

pub fn is_incompressible_block(data: &[u8]) -> bool {
    if data.len() < 4096 {
        return false;
    }
    let fp = fingerprint_4k(data);

    if fp.h0_q8 < 2022 || fp.unique < 252 || fp.adj_same > 64 {
        return false;
    }

    let mut cnt = [0u32; 256];
    for &b in data {
        cnt[b as usize] += 1;
    }
    let n = data.len() as u64;
    let log_n = int_log2_q8(data.len() as u32) as u64;
    let mut sum_cl = 0u64;
    for &c in &cnt {
        if c > 0 {
            sum_cl += (c as u64) * (int_log2_q8(c) as u64);
        }
    }
    let h0_full_q8 = (n * log_n - sum_cl) / n;

    h0_full_q8 > 2034
}

pub fn auto_preprocess(data: &[u8], use_wrt_lite: bool, allow_bcj: bool) -> (u8, Vec<u8>) {
    if data.len() < 256 {
        return (TRANSFORM_NONE, Vec::new());
    }
    let fp = fingerprint_4k(data);
    if fp.h0_q8 > 2038 {
        return (TRANSFORM_NONE, Vec::new());
    }

    if fp.ascii_pct < 80 {
        if !allow_bcj {
            return (TRANSFORM_NONE, Vec::new());
        }
        if detect_wav_pcm16(data).is_some() {
            if let Some(tr) = apply_delta_stride(data) {
                return (TRANSFORM_DELTA_STRIDE, tr);
            }
        }
        if let Some(tr) = apply_bcj_x86(data) {
            return (TRANSFORM_BCJ_X86, tr);
        }
        if let Some(tr) = apply_bcj_arm64(data) {
            return (TRANSFORM_BCJ_ARM64, tr);
        }
        if let Some(tr) = apply_struct_shuffle(data) {
            return (TRANSFORM_STRUCT_SHUFFLE, tr);
        }
        if let Some(tr) = apply_delta_stride(data) {
            return (TRANSFORM_DELTA_STRIDE, tr);
        }
        return (TRANSFORM_NONE, Vec::new());
    }

    if fp.h0_q8 > 1984 {
        return (TRANSFORM_NONE, Vec::new());
    }

    if fp.lt_cnt >= 10 {
        if let Some(tr) = apply_xml_struct(data) {
            return (TRANSFORM_XML_STRUCT, tr);
        }
    }

    if fp.quote_cnt >= 16 && fp.colon_cnt >= 10 {
        if let Some(tr) = apply_json_col(data) {
            return (TRANSFORM_JSON_COL, tr);
        }
        if let Some(tr) = apply_json_v2(data) {
            return (TRANSFORM_JSON_V2, tr);
        }
    }

    if fp.nl_cnt >= 12 && fp.comma_cnt >= 24 {
        if let Some(tr) = apply_csv_col(data) {
            return (TRANSFORM_CSV_COL, tr);
        }
    }

    if fp.nl_cnt >= 12 && (fp.colon_cnt >= 12 || fp.zero_cnt == 0) {
        if let Some(tr) = apply_log_tmpl(data) {
            return (TRANSFORM_LOG_TMPL, tr);
        }
    }

    if use_wrt_lite && fp.zero_cnt == 0 {
        if let Some(tr) = apply_wrt_lite(data) {
            return (TRANSFORM_WRT_LITE, tr);
        }
    }

    if let Some(tr) = apply_utf8_alias(data) {
        return (TRANSFORM_UTF8_ALIAS, tr);
    }

    (TRANSFORM_NONE, Vec::new())
}

pub fn invert_transform(transform_id: u8, data: &[u8]) -> Result<Vec<u8>, String> {
    match transform_id {
        TRANSFORM_NONE => Ok(data.to_vec()),
        TRANSFORM_UTF8_ALIAS => invert_utf8_alias(data),
        TRANSFORM_CSV_COL => invert_csv_col(data),
        TRANSFORM_JSON_COL => invert_json_col(data),
        TRANSFORM_WORD_ALIAS => invert_word_alias(data),
        TRANSFORM_BCJ_X86 => invert_bcj_x86(data),
        TRANSFORM_BCJ_ARM64 => invert_bcj_arm64(data),
        TRANSFORM_DELTA_STRIDE => invert_delta_stride(data),
        TRANSFORM_STRUCT_SHUFFLE => invert_struct_shuffle(data),
        TRANSFORM_XML_STRUCT => invert_xml_struct(data),
        TRANSFORM_LOG_TMPL => invert_log_tmpl(data),
        TRANSFORM_WRT_LITE => invert_wrt_lite(data),
        TRANSFORM_JSON_V2 => invert_json_v2(data),
        other => Err(format!("Unknown preprocessor transform_id {}", other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_utf8_alias_roundtrip_turkish() {
        let text = "Çevrimiçi uyarlamalı sinir ağları Türkçe metin sıkıştırmada ğ, ü, ş, ı, İ, ö, ç karakterlerini eksiksiz işler!\n"
            .repeat(40);
        let raw = text.as_bytes();
        let tr = apply_utf8_alias(raw).expect("should detect Turkish UTF-8");
        assert!(tr.len() < raw.len());
        let restored = invert_utf8_alias(&tr).unwrap();
        assert_eq!(restored, raw);
    }

    #[test]
    fn test_csv_col_roundtrip() {
        let mut s = String::from("ts,trace,svc,ip,status,note\n");
        for i in 0..100 {
            s.push_str(&format!(
                "{}.{:03},{:016x},auth-gw,10.0.{}.{},200,ok_{}\n",
                1798190400 + i,
                (i * 37) % 1000,
                0xdeadbeef00000000u64 + i as u64,
                i % 4,
                (i % 250) + 1,
                i
            ));
        }
        s.push_str("partial_tail_without_newline");
        let raw = s.as_bytes();
        let tr = apply_csv_col(raw).expect("should detect CSV");
        let restored = invert_csv_col(&tr).unwrap();
        assert_eq!(restored, raw);
    }

    #[test]
    fn test_json_col_roundtrip() {
        let mut s = String::new();
        for i in 0..80 {
            s.push_str(&format!(
                "{{\"id\":\"evt_{}\",\"ts\":{},\"city\":\"İstanbul\",\"items\":[{{\"qty\":{},\"price\":{:.2}}}]}}\n",
                1000 + i,
                1798190400 + i * 3,
                (i % 3) + 1,
                99.5 + (i as f64)
            ));
        }
        s.push_str("{\"truncated\":tru");
        let raw = s.as_bytes();
        let tr = apply_json_col(raw).expect("should detect NDJSON");
        let restored = invert_json_col(&tr).unwrap();
        assert_eq!(restored, raw);
    }

    #[test]
    fn test_word_alias_roundtrip_code_and_turkish() {
        let mut py = String::new();
        for i in 0..80 {
            py.push_str(&format!(
                "    def calculate_metrics_{}(self, data_frame, weights):\n        if data_frame is not None:\n            return self.normalize_vector(data_frame, weights) + {}\n",
                i % 6, i
            ));
        }
        let tr = apply_word_alias(py.as_bytes()).expect("python word alias");
        assert_eq!(invert_word_alias(&tr).unwrap(), py.as_bytes());

        let turkish = "Çevrimiçi uyarlamalı sinir ağları Türkçe metin sıkıştırma performansını ve hızını artırır, ğüşıİöç karakterlerini eksiksiz işler!\n"
            .repeat(60);
        let tr2 = apply_word_alias(turkish.as_bytes()).expect("turkish word alias");
        assert!(tr2.len() < turkish.len() * 7 / 10);
        assert_eq!(invert_word_alias(&tr2).unwrap(), turkish.as_bytes());
    }

    #[test]
    fn test_bcj_x86_arm64_and_wav_delta_roundtrip() {
        let mut x86 = vec![0x90u8; 4096];
        for k in 0..80 {
            let p = k * 40 + 3;
            x86[p] = if k % 2 == 0 { 0xE8 } else { 0xE9 };
            let rel: i32 = if k % 3 == 0 {
                -((p as i32) + 5)
            } else {
                0x0012_3400 - (p as i32)
            };
            x86[p + 1..p + 5].copy_from_slice(&rel.to_le_bytes());
        }

        x86[100..106].copy_from_slice(&[0xE8, 0xE8, 0x10, 0x20, 0xFF ^ 0x05, 0x00]);
        let tr = apply_bcj_x86(&x86).expect("x86 BCJ detect");
        assert_eq!(invert_bcj_x86(&tr).unwrap(), x86);

        let mut arm = vec![0u8; 4098];
        for k in 0..120 {
            let p = 2 + k * 28;
            let imm = ((k as i32) * 16 - 500) as u32 & 0x03FF_FFFF;
            let w = 0x9400_0000 | imm;
            arm[p..p + 4].copy_from_slice(&w.to_le_bytes());
        }
        let tra = apply_bcj_arm64(&arm).expect("ARM64 BCJ detect");
        assert_eq!(invert_bcj_arm64(&tra).unwrap(), arm);

        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF\x00\x00\x00\x00WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&44100u32.to_le_bytes());
        wav.extend_from_slice(&176400u32.to_le_bytes());
        wav.extend_from_slice(&4u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&8000u32.to_le_bytes());
        for i in 0..2000usize {
            let l = (((i as f64) * 0.08).sin() * 14000.0) as i16;
            let r = l.wrapping_add(((i as f64) * 0.03).cos() as i16 * 120);
            wav.extend_from_slice(&l.to_le_bytes());
            wav.extend_from_slice(&r.to_le_bytes());
        }
        let trw = apply_delta_stride(&wav).expect("WAV delta detect");
        assert_eq!(invert_delta_stride(&trw).unwrap(), wav);

        let mut floats = Vec::with_capacity(8192);
        for i in 0..2048u32 {
            let v: f32 = 1.0 + (i as f32) * 0.0005;
            floats.extend_from_slice(&v.to_le_bytes());
        }
        let trf = apply_struct_shuffle(&floats).expect("f32 shuffle detect");
        assert_eq!(invert_struct_shuffle(&trf).unwrap(), floats);
    }
}

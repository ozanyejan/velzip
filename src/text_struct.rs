use crate::fxhash::{new_fx_map_with_cap, FxHashMap};

pub const TRANSFORM_XML_STRUCT: u8 = 9;
pub const TRANSFORM_LOG_TMPL: u8 = 10;
pub const TRANSFORM_WRT_LITE: u8 = 11;
pub const TRANSFORM_JSON_V2: u8 = 12;

#[inline(always)]
fn write_varint(out: &mut Vec<u8>, mut v: usize) {
    while v >= 0x80 {
        out.push(((v & 0x7F) as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

#[inline(always)]
fn read_varint(data: &[u8], pos: &mut usize) -> Result<usize, String> {
    let mut res = 0usize;
    let mut shift = 0u32;
    loop {
        if *pos >= data.len() {
            return Err("text_struct varint EOF".into());
        }
        let b = data[*pos];
        *pos += 1;
        res |= ((b & 0x7F) as usize) << shift;
        if (b & 0x80) == 0 {
            return Ok(res);
        }
        shift += 7;
        if shift > 56 {
            return Err("text_struct varint overflow".into());
        }
    }
}

#[inline(always)]
fn write_u64_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push(((v & 0x7F) as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

#[inline(always)]
fn read_u64_varint(data: &[u8], pos: &mut usize) -> Result<u64, String> {
    let mut res = 0u64;
    let mut shift = 0u32;
    loop {
        if *pos >= data.len() {
            return Err("text_struct u64 varint EOF".into());
        }
        let b = data[*pos];
        *pos += 1;
        res |= ((b & 0x7F) as u64) << shift;
        if (b & 0x80) == 0 {
            return Ok(res);
        }
        shift += 7;
        if shift > 63 {
            return Err("text_struct u64 varint overflow".into());
        }
    }
}

#[inline(always)]
fn zigzag_i64(x: i64) -> u64 {
    ((x << 1) ^ (x >> 63)) as u64
}

#[inline(always)]
fn unzigzag_u64(u: u64) -> i64 {
    ((u >> 1) as i64) ^ (-((u & 1) as i64))
}

#[inline(always)]
fn parse_i64_fast(s: &[u8]) -> Option<i64> {
    if s.is_empty() || s.len() > 19 {
        return None;
    }
    let (neg, digits) = if s[0] == b'-' {
        if s.len() < 2 || s[1] == b'0' {
            return None;
        }
        (true, &s[1..])
    } else {
        if s.len() > 1 && s[0] == b'0' {
            return None;
        }
        (false, s)
    };
    let mut v: i64 = 0;
    for &b in digits {
        if !b.is_ascii_digit() {
            return None;
        }
        v = v.checked_mul(10)?.checked_add((b - b'0') as i64)?;
    }
    Some(if neg { -v } else { v })
}

#[inline]
fn fmt_i64_into(v: i64, out: &mut Vec<u8>) {
    if v == 0 {
        out.push(b'0');
        return;
    }
    let mut tmp = [0u8; 24];
    let mut idx = 0usize;
    let mut u: u64 = if v < 0 {
        out.push(b'-');
        v.wrapping_neg() as u64
    } else {
        v as u64
    };
    while u > 0 {
        tmp[idx] = b'0' + (u % 10) as u8;
        u /= 10;
        idx += 1;
    }
    for k in (0..idx).rev() {
        out.push(tmp[k]);
    }
}

#[inline]
fn parse_ipv4_fast(s: &[u8]) -> Option<[u8; 4]> {
    if s.len() < 7 || s.len() > 15 {
        return None;
    }
    let mut octs = [0u8; 4];
    let mut oi = 0usize;
    let mut i = 0usize;
    while i < s.len() && oi < 4 {
        let start = i;
        let mut v = 0u32;
        while i < s.len() && s[i] != b'.' {
            let b = s[i];
            if !b.is_ascii_digit() {
                return None;
            }
            v = v * 10 + (b - b'0') as u32;
            if v > 255 {
                return None;
            }
            i += 1;
        }
        let dlen = i - start;
        if dlen == 0 || (dlen > 1 && s[start] == b'0') {
            return None;
        }
        octs[oi] = v as u8;
        oi += 1;
        if i < s.len() {
            if s[i] != b'.' || oi == 4 {
                return None;
            }
            i += 1;
            if i == s.len() {
                return None;
            }
        }
    }
    if oi == 4 && i == s.len() {
        Some(octs)
    } else {
        None
    }
}

#[inline]
fn fmt_ipv4_into(o: [u8; 4], out: &mut Vec<u8>) {
    for k in 0..4 {
        if k > 0 {
            out.push(b'.');
        }
        fmt_i64_into(o[k] as i64, out);
    }
}

#[inline]
fn parse_uuid_lower(s: &[u8]) -> Option<[u8; 16]> {
    if s.len() != 36 || s[8] != b'-' || s[13] != b'-' || s[18] != b'-' || s[23] != b'-' {
        return None;
    }
    let hex_n = |b: u8| -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            _ => None,
        }
    };
    let mut out = [0u8; 16];
    let mut oi = 0usize;
    let mut i = 0usize;
    while i < 36 {
        if i == 8 || i == 13 || i == 18 || i == 23 {
            i += 1;
            continue;
        }
        out[oi] = (hex_n(s[i])? << 4) | hex_n(s[i + 1])?;
        oi += 1;
        i += 2;
    }
    Some(out)
}

#[inline]
fn fmt_uuid_lower_into(u: &[u8; 16], out: &mut Vec<u8>) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for (i, &b) in u.iter().enumerate() {
        if i == 4 || i == 6 || i == 8 || i == 10 {
            out.push(b'-');
        }
        out.push(HEX[(b >> 4) as usize]);
        out.push(HEX[(b & 0xF) as usize]);
    }
}

#[inline(always)]
fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

#[inline]
fn token_bwt_class(tok: &[u8]) -> (u8, u8, u8, u8) {
    let first = tok[0];
    let last = tok[tok.len() - 1];
    let is_utf8 = (0xC2..=0xDF).contains(&first) as u8;
    let is_space = (first == b' ' || first == b'\t') as u8;
    let last_cls = if last == b' ' {
        0
    } else if last.is_ascii_lowercase() {
        1
    } else if last.is_ascii_uppercase() {
        2
    } else if last.is_ascii_digit() {
        3
    } else {
        4
    };
    let first_cls = if first.is_ascii_lowercase() {
        1
    } else if first.is_ascii_uppercase() {
        2
    } else {
        3
    };
    (is_space, is_utf8, last_cls, first_cls)
}

pub fn apply_wrt_lite(data: &[u8]) -> Option<Vec<u8>> {
    let n = data.len();
    if n < 2048 {
        return None;
    }

    let mut used = [false; 256];
    let mut tok_counts: FxHashMap<&[u8], u32> = new_fx_map_with_cap(2048);

    let mut i = 0usize;
    while i < n {
        let b = data[i];
        used[b as usize] = true;

        if b == b' ' && i + 4 <= n && &data[i..i + 4] == b"    " {
            let mut j = i + 4;
            while j < n && j - i < 16 && data[j] == b' ' {
                j += 1;
            }
            let rlen = ((j - i) / 4) * 4;
            if rlen >= 4 {
                *tok_counts.entry(&data[i..i + rlen]).or_insert(0) += 1;
                i += rlen;
                continue;
            }
        }

        if (0xC2..=0xDF).contains(&b) && i + 1 < n {
            let b1 = data[i + 1];
            if (0x80..=0xBF).contains(&b1) {
                used[b1 as usize] = true;
                *tok_counts.entry(&data[i..i + 2]).or_insert(0) += 1;
                i += 2;
                continue;
            }
        }

        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < n && is_word_byte(data[i]) && i - start < 24 {
                used[data[i] as usize] = true;
                i += 1;
            }
            let wlen = i - start;
            if wlen >= 3 {
                if i < n && data[i] == b' ' && wlen <= 16 {
                    used[b' ' as usize] = true;
                    *tok_counts.entry(&data[start..i + 1]).or_insert(0) += 1;
                    i += 1;
                } else {
                    *tok_counts.entry(&data[start..i]).or_insert(0) += 1;
                }
            }
            continue;
        }

        i += 1;
    }

    let mut free_slots: Vec<u8> = Vec::with_capacity(128);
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

    let mut ranked: Vec<(&[u8], usize)> = Vec::new();
    for (tok, cnt) in tok_counts {
        let len = tok.len();
        let gross = (cnt as usize).saturating_mul(len - 1);
        let cost = len + 2;
        if gross > cost + 12 {
            ranked.push((tok, gross - cost));
        }
    }
    if ranked.is_empty() {
        return None;
    }
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));

    let k = ranked.len().min(free_slots.len()).min(112);
    if k < 4 {
        return None;
    }

    let mut chosen: Vec<&[u8]> = ranked[..k].iter().map(|&(t, _)| t).collect();
    chosen.sort_by(|a, b| {
        token_bwt_class(a)
            .cmp(&token_bwt_class(b))
            .then_with(|| a.cmp(b))
    });

    let mut dict: FxHashMap<&[u8], u8> = new_fx_map_with_cap(k * 2);
    let mut out = Vec::with_capacity(n);
    out.push(k as u8);
    for idx in 0..k {
        let alias = free_slots[idx];
        let tok = chosen[idx];
        dict.insert(tok, alias);
        out.push(alias);
        out.push(tok.len() as u8);
        out.extend_from_slice(tok);
    }

    let mut p = 0usize;
    while p < n {
        let b = data[p];
        if b == b' ' && p + 4 <= n && &data[p..p + 4] == b"    " {
            let mut j = p + 4;
            while j < n && j - p < 16 && data[j] == b' ' {
                j += 1;
            }
            let rlen = ((j - p) / 4) * 4;
            if rlen >= 4 {
                if let Some(&al) = dict.get(&data[p..p + rlen]) {
                    out.push(al);
                    p += rlen;
                    continue;
                }
            }
        }
        if (0xC2..=0xDF).contains(&b) && p + 1 < n {
            if let Some(&al) = dict.get(&data[p..p + 2]) {
                out.push(al);
                p += 2;
                continue;
            }
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = p;
            let mut end = p + 1;
            while end < n && is_word_byte(data[end]) && end - start < 24 {
                end += 1;
            }
            let wlen = end - start;
            if wlen >= 3 {
                if end < n && data[end] == b' ' && wlen <= 16 {
                    if let Some(&al) = dict.get(&data[start..end + 1]) {
                        out.push(al);
                        p = end + 1;
                        continue;
                    }
                }
                if let Some(&al) = dict.get(&data[start..end]) {
                    out.push(al);
                    p = end;
                    continue;
                }
            }
            out.extend_from_slice(&data[start..end]);
            p = end;
            continue;
        }
        out.push(b);
        p += 1;
    }

    if out.len() * 100 <= n * 90 {
        Some(out)
    } else {
        None
    }
}

pub fn invert_wrt_lite(data: &[u8]) -> Result<Vec<u8>, String> {
    if data.is_empty() {
        return Err("Truncated WRT_LITE header".into());
    }
    let k = data[0] as usize;
    let mut pos = 1usize;
    let mut table: [Option<&[u8]>; 256] = [None; 256];
    for _ in 0..k {
        if pos + 2 > data.len() {
            return Err("Truncated WRT_LITE dict entry".into());
        }
        let alias = data[pos] as usize;
        let tlen = data[pos + 1] as usize;
        pos += 2;
        if pos + tlen > data.len() {
            return Err("Truncated WRT_LITE dict token".into());
        }
        table[alias] = Some(&data[pos..pos + tlen]);
        pos += tlen;
    }
    let mut out = Vec::with_capacity((data.len() - pos) * 3 / 2);
    for &b in &data[pos..] {
        if let Some(tok) = unsafe { *table.get_unchecked(b as usize) } {
            out.extend_from_slice(tok);
        } else {
            out.push(b);
        }
    }
    Ok(out)
}

const XML_OP_RAW: u8 = 0;
const XML_OP_OPEN: u8 = 1;
const XML_OP_OPEN_SELF: u8 = 2;
const XML_OP_CLOSE_MATCH: u8 = 3;
const XML_OP_CLOSE_ANY: u8 = 4;

#[inline]
fn is_xml_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b':' || b == b'.'
}

pub fn apply_xml_struct(data: &[u8]) -> Option<Vec<u8>> {
    let n = data.len();
    if n < 1024 {
        return None;
    }

    let probe = &data[..n.min(4096)];
    let mut close_cnt = 0usize;
    let mut lt_cnt = 0usize;
    for i in 0..probe.len() {
        if probe[i] == b'<' {
            lt_cnt += 1;
            if i + 1 < probe.len() && probe[i + 1] == b'/' {
                close_cnt += 1;
            }
        }
    }
    if close_cnt < 5 || lt_cnt < 10 {
        return None;
    }

    let mut tag_map: FxHashMap<&[u8], u16> = new_fx_map_with_cap(128);
    let mut tag_list: Vec<&[u8]> = Vec::new();
    fn get_tag<'a>(
        name: &'a [u8],
        tag_map: &mut FxHashMap<&'a [u8], u16>,
        tag_list: &mut Vec<&'a [u8]>,
    ) -> Option<u16> {
        if let Some(&id) = tag_map.get(name) {
            return Some(id);
        }
        if tag_list.len() >= 1024 {
            return None;
        }
        let id = tag_list.len() as u16;
        tag_list.push(name);
        tag_map.insert(name, id);
        Some(id)
    }

    let mut ops: Vec<u8> = Vec::with_capacity(n / 8);
    let mut tag_ids: Vec<u8> = Vec::with_capacity(n / 8);
    let mut attr_lens: Vec<u8> = Vec::with_capacity(n / 12);
    let mut attr_buf: Vec<u8> = Vec::with_capacity(n / 3);
    let mut raw_lens: Vec<u8> = Vec::with_capacity(n / 12);
    let mut raw_buf: Vec<u8> = Vec::with_capacity(n / 2);
    let mut stack: Vec<u16> = Vec::with_capacity(64);
    let mut close_matches = 0usize;

    let mut i = 0usize;
    let mut raw_start = 0usize;
    let flush_raw = |raw_start: &mut usize,
                     end: usize,
                     ops: &mut Vec<u8>,
                     raw_lens: &mut Vec<u8>,
                     raw_buf: &mut Vec<u8>| {
        if end > *raw_start {
            ops.push(XML_OP_RAW);
            write_varint(raw_lens, end - *raw_start);
            raw_buf.extend_from_slice(&data[*raw_start..end]);
            *raw_start = end;
        }
    };

    while i < n {
        if data[i] != b'<' {
            i += 1;
            continue;
        }

        if i + 1 >= n || data[i + 1] == b'!' || data[i + 1] == b'?' {
            i += 1;
            continue;
        }
        if data[i + 1] == b'/' {
            let name_start = i + 2;
            let mut j = name_start;
            while j < n && is_xml_name_byte(data[j]) && j - name_start < 64 {
                j += 1;
            }
            if j > name_start && j < n && data[j] == b'>' {
                let name = &data[name_start..j];
                if let Some(tid) = get_tag(name, &mut tag_map, &mut tag_list) {
                    flush_raw(&mut raw_start, i, &mut ops, &mut raw_lens, &mut raw_buf);
                    if stack.last().copied() == Some(tid) {
                        stack.pop();
                        ops.push(XML_OP_CLOSE_MATCH);
                        close_matches += 1;
                    } else {
                        ops.push(XML_OP_CLOSE_ANY);
                        write_varint(&mut tag_ids, tid as usize);
                    }
                    i = j + 1;
                    raw_start = i;
                    continue;
                }
            }
            i += 1;
            continue;
        }

        let name_start = i + 1;
        if !data[name_start].is_ascii_alphabetic() && data[name_start] != b'_' {
            i += 1;
            continue;
        }
        let mut j = name_start + 1;
        while j < n && is_xml_name_byte(data[j]) && j - name_start < 64 {
            j += 1;
        }
        let name = &data[name_start..j];

        let mut k = j;
        let mut quote: u8 = 0;
        let mut found_gt = false;
        while k < n && k - i < 4096 {
            let c = data[k];
            if quote != 0 {
                if c == quote {
                    quote = 0;
                }
            } else if c == b'"' || c == b'\'' {
                quote = c;
            } else if c == b'>' {
                found_gt = true;
                break;
            } else if c == b'<' {
                break;
            }
            k += 1;
        }
        if !found_gt {
            i += 1;
            continue;
        }
        let self_close = k > j && data[k - 1] == b'/';
        let attr_end = if self_close { k - 1 } else { k };
        if let Some(tid) = get_tag(name, &mut tag_map, &mut tag_list) {
            flush_raw(&mut raw_start, i, &mut ops, &mut raw_lens, &mut raw_buf);
            ops.push(if self_close {
                XML_OP_OPEN_SELF
            } else {
                XML_OP_OPEN
            });
            write_varint(&mut tag_ids, tid as usize);
            let attrs = &data[j..attr_end];
            write_varint(&mut attr_lens, attrs.len());
            attr_buf.extend_from_slice(attrs);
            if !self_close && stack.len() < 128 {
                stack.push(tid);
            }
            i = k + 1;
            raw_start = i;
            continue;
        }
        i += 1;
    }
    flush_raw(&mut raw_start, n, &mut ops, &mut raw_lens, &mut raw_buf);

    if close_matches < 6 && tag_list.len() < 2 {
        return None;
    }

    let mut dict_buf = Vec::new();
    write_varint(&mut dict_buf, tag_list.len());
    for t in &tag_list {
        write_varint(&mut dict_buf, t.len());
        dict_buf.extend_from_slice(t);
    }

    let total_est = dict_buf.len()
        + ops.len()
        + tag_ids.len()
        + attr_lens.len()
        + attr_buf.len()
        + raw_lens.len()
        + raw_buf.len()
        + 32;

    if total_est * 100 >= n * 94 {
        return None;
    }

    let mut out = Vec::with_capacity(total_est);
    write_varint(&mut out, dict_buf.len());
    out.extend_from_slice(&dict_buf);
    write_varint(&mut out, ops.len());
    out.extend_from_slice(&ops);
    write_varint(&mut out, tag_ids.len());
    out.extend_from_slice(&tag_ids);
    write_varint(&mut out, attr_lens.len());
    out.extend_from_slice(&attr_lens);
    write_varint(&mut out, attr_buf.len());
    out.extend_from_slice(&attr_buf);
    write_varint(&mut out, raw_lens.len());
    out.extend_from_slice(&raw_lens);
    write_varint(&mut out, raw_buf.len());
    out.extend_from_slice(&raw_buf);
    Some(out)
}

pub fn invert_xml_struct(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut pos = 0usize;
    fn take_sec<'a>(data: &'a [u8], pos: &mut usize) -> Result<&'a [u8], String> {
        let len = read_varint(data, pos)?;
        if *pos + len > data.len() {
            return Err("XML_STRUCT section truncated".into());
        }
        let s = &data[*pos..*pos + len];
        *pos += len;
        Ok(s)
    }
    let dict_buf = take_sec(data, &mut pos)?;
    let ops = take_sec(data, &mut pos)?;
    let tag_ids = take_sec(data, &mut pos)?;
    let attr_lens = take_sec(data, &mut pos)?;
    let attr_buf = take_sec(data, &mut pos)?;
    let raw_lens = take_sec(data, &mut pos)?;
    let raw_buf = take_sec(data, &mut pos)?;

    let mut dp = 0usize;
    let n_tags = read_varint(dict_buf, &mut dp)?;
    let mut tags: Vec<&[u8]> = Vec::with_capacity(n_tags);
    for _ in 0..n_tags {
        let tl = read_varint(dict_buf, &mut dp)?;
        if dp + tl > dict_buf.len() {
            return Err("XML_STRUCT dict truncated".into());
        }
        tags.push(&dict_buf[dp..dp + tl]);
        dp += tl;
    }

    let mut out = Vec::with_capacity(data.len() * 3 / 2);
    let mut stack: Vec<usize> = Vec::with_capacity(64);
    let mut tp = 0usize;
    let mut alp = 0usize;
    let mut abp = 0usize;
    let mut rlp = 0usize;
    let mut rbp = 0usize;

    for &op in ops {
        match op {
            XML_OP_RAW => {
                let l = read_varint(raw_lens, &mut rlp)?;
                if rbp + l > raw_buf.len() {
                    return Err("XML_STRUCT raw underflow".into());
                }
                out.extend_from_slice(&raw_buf[rbp..rbp + l]);
                rbp += l;
            }
            XML_OP_OPEN | XML_OP_OPEN_SELF => {
                let tid = read_varint(tag_ids, &mut tp)?;
                let tname = *tags.get(tid).ok_or("XML_STRUCT bad tag id")?;
                let alen = read_varint(attr_lens, &mut alp)?;
                if abp + alen > attr_buf.len() {
                    return Err("XML_STRUCT attr underflow".into());
                }
                out.push(b'<');
                out.extend_from_slice(tname);
                out.extend_from_slice(&attr_buf[abp..abp + alen]);
                abp += alen;
                if op == XML_OP_OPEN_SELF {
                    out.extend_from_slice(b"/>");
                } else {
                    out.push(b'>');
                    if stack.len() < 128 {
                        stack.push(tid);
                    }
                }
            }
            XML_OP_CLOSE_MATCH => {
                let tid = stack.pop().ok_or("XML_STRUCT stack underflow")?;
                out.extend_from_slice(b"</");
                out.extend_from_slice(tags[tid]);
                out.push(b'>');
            }
            XML_OP_CLOSE_ANY => {
                let tid = read_varint(tag_ids, &mut tp)?;
                let tname = *tags.get(tid).ok_or("XML_STRUCT bad close tag id")?;
                out.extend_from_slice(b"</");
                out.extend_from_slice(tname);
                out.push(b'>');
            }
            _ => return Err("XML_STRUCT unknown opcode".into()),
        }
    }
    Ok(out)
}

const LOG_MK_TS: u8 = 0x01;
const LOG_MK_IP: u8 = 0x02;
const LOG_MK_UUID: u8 = 0x03;
const LOG_MK_INT: u8 = 0x04;
const LOG_MK_RAW_LINE: u8 = 0xFF;

#[inline]
fn parse_iso_ts(s: &[u8]) -> Option<(i64, u8)> {
    if s.len() < 19
        || s[4] != b'-'
        || s[7] != b'-'
        || (s[10] != b'T' && s[10] != b' ')
        || s[13] != b':'
        || s[16] != b':'
    {
        return None;
    }
    let d2 = |a: u8, b: u8| -> Option<i64> {
        if a.is_ascii_digit() && b.is_ascii_digit() {
            Some(((a - b'0') * 10 + (b - b'0')) as i64)
        } else {
            None
        }
    };
    let y = d2(s[0], s[1])? * 100 + d2(s[2], s[3])?;
    let m = d2(s[5], s[6])?;
    let d = d2(s[8], s[9])?;
    let hh = d2(s[11], s[12])?;
    let mm = d2(s[14], s[15])?;
    let ss = d2(s[17], s[18])?;
    if !(1970..=2099).contains(&y)
        || !(1..=12).contains(&m)
        || !(1..=31).contains(&d)
        || hh > 23
        || mm > 59
        || ss > 59
    {
        return None;
    }

    let yr = if m <= 2 { y - 1 } else { y };
    let era = yr / 400;
    let yoe = yr - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;

    let check = days_to_ymd(days);
    if check != (y, m, d) {
        return None;
    }
    Some((days * 86400 + hh * 3600 + mm * 60 + ss, s[10]))
}

#[inline]
fn days_to_ymd(days: i64) -> (i64, i64, i64) {
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[inline]
fn fmt_iso_ts_into(secs: i64, sep: u8, out: &mut Vec<u8>) {
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let (y, m, d) = days_to_ymd(days);
    let hh = rem / 3600;
    let mm = (rem % 3600) / 60;
    let ss = rem % 60;
    let p2 = |v: i64, out: &mut Vec<u8>| {
        out.push(b'0' + (v / 10) as u8);
        out.push(b'0' + (v % 10) as u8);
    };
    p2(y / 100, out);
    p2(y % 100, out);
    out.push(b'-');
    p2(m, out);
    out.push(b'-');
    p2(d, out);
    out.push(sep);
    p2(hh, out);
    out.push(b':');
    p2(mm, out);
    out.push(b':');
    p2(ss, out);
}

#[inline]
fn is_log_sep(b: u8) -> bool {
    matches!(
        b,
        b' ' | b'\t'
            | b'='
            | b','
            | b';'
            | b'['
            | b']'
            | b'('
            | b')'
            | b'"'
            | b'\''
            | b'\r'
            | b'\n'
    )
}

pub fn apply_log_tmpl(data: &[u8]) -> Option<Vec<u8>> {
    let n = data.len();
    if n < 2048 {
        return None;
    }

    if data.iter().any(|&b| (1..=4).contains(&b)) {
        return None;
    }

    let mut lines: Vec<&[u8]> = Vec::new();
    let mut start = 0usize;
    for (idx, &b) in data.iter().enumerate() {
        if b == b'\n' {
            lines.push(&data[start..=idx]);
            start = idx + 1;
        }
    }
    if lines.len() < 16 {
        return None;
    }
    let tail = &data[start..];

    let mut tmpl_map: FxHashMap<Vec<u8>, u8> = new_fx_map_with_cap(128);
    let mut tmpl_list: Vec<Vec<u8>> = Vec::new();
    let mut line_tids: Vec<u8> = Vec::with_capacity(lines.len());
    let mut raw_lines: Vec<u8> = Vec::new();

    let mut ts_deltas: Vec<u8> = Vec::new();
    let mut ts_seps: Vec<u8> = Vec::new();
    let mut prev_ts: i64 = 0;

    let mut ip_p0: Vec<u8> = Vec::new();
    let mut ip_p1: Vec<u8> = Vec::new();
    let mut ip_p2: Vec<u8> = Vec::new();
    let mut ip_p3: Vec<u8> = Vec::new();

    let mut uuid_buf: Vec<u8> = Vec::new();
    let mut int_deltas: Vec<u8> = Vec::new();
    let mut prev_int: i64 = 0;

    let mut skel = Vec::with_capacity(256);
    let mut matched_lines = 0usize;
    let mut typed_hits = 0usize;

    for &line in &lines {
        skel.clear();
        let mut p = 0usize;
        let ln = line.len();
        let mut l_ts = Vec::new();
        let mut l_ip = Vec::new();
        let mut l_uuid = Vec::new();
        let mut l_int = Vec::new();

        while p < ln {
            if is_log_sep(line[p]) {
                skel.push(line[p]);
                p += 1;
                continue;
            }

            if p + 19 <= ln && line[p].is_ascii_digit() {
                if let Some((sec, sep)) = parse_iso_ts(&line[p..p + 19]) {
                    skel.push(LOG_MK_TS);
                    l_ts.push((sec, sep));
                    p += 19;
                    continue;
                }
            }

            let tstart = p;
            while p < ln && !is_log_sep(line[p]) {
                p += 1;
            }
            let tok = &line[tstart..p];
            if tok.len() == 36 {
                if let Some(u) = parse_uuid_lower(tok) {
                    skel.push(LOG_MK_UUID);
                    l_uuid.push(u);
                    continue;
                }
            }
            if tok.len() >= 7 && tok.len() <= 15 && tok[0].is_ascii_digit() {
                if let Some(octs) = parse_ipv4_fast(tok) {
                    skel.push(LOG_MK_IP);
                    l_ip.push(octs);
                    continue;
                }
            }
            if tok.len() >= 2 && tok.len() <= 14 && (tok[0].is_ascii_digit() || tok[0] == b'-') {
                if let Some(iv) = parse_i64_fast(tok) {
                    skel.push(LOG_MK_INT);
                    l_int.push(iv);
                    continue;
                }
            }
            skel.extend_from_slice(tok);
        }

        let has_typed =
            !l_ts.is_empty() || !l_ip.is_empty() || !l_uuid.is_empty() || !l_int.is_empty();
        let tid = if let Some(&id) = tmpl_map.get(&skel) {
            Some(id)
        } else if has_typed && tmpl_list.len() < 250 {
            let id = tmpl_list.len() as u8;
            tmpl_list.push(skel.clone());
            tmpl_map.insert(skel.clone(), id);
            Some(id)
        } else {
            None
        };

        if let Some(id) = tid {
            line_tids.push(id);
            matched_lines += 1;
            typed_hits += l_ts.len() + l_ip.len() + l_uuid.len() + l_int.len();
            for (sec, sep) in l_ts {
                write_u64_varint(&mut ts_deltas, zigzag_i64(sec.wrapping_sub(prev_ts)));
                prev_ts = sec;
                ts_seps.push(sep);
            }
            for o in l_ip {
                ip_p0.push(o[0]);
                ip_p1.push(o[1]);
                ip_p2.push(o[2]);
                ip_p3.push(o[3]);
            }
            for u in l_uuid {
                uuid_buf.extend_from_slice(&u);
            }
            for iv in l_int {
                write_u64_varint(&mut int_deltas, zigzag_i64(iv.wrapping_sub(prev_int)));
                prev_int = iv;
            }
        } else {
            line_tids.push(LOG_MK_RAW_LINE);
            write_varint(&mut raw_lines, line.len());
            raw_lines.extend_from_slice(line);
        }
    }

    if matched_lines * 10 < lines.len() * 6
        || typed_hits < lines.len() / 2
        || tmpl_list.len() * 3 > matched_lines
    {
        return None;
    }

    let mut dict_buf = Vec::new();
    write_varint(&mut dict_buf, tmpl_list.len());
    for t in &tmpl_list {
        write_varint(&mut dict_buf, t.len());
        dict_buf.extend_from_slice(t);
    }

    let est = dict_buf.len()
        + line_tids.len()
        + raw_lines.len()
        + ts_deltas.len()
        + ts_seps.len()
        + ip_p0.len() * 4
        + uuid_buf.len()
        + int_deltas.len()
        + tail.len()
        + 40;
    if est * 100 >= n * 86 {
        return None;
    }

    let mut out = Vec::with_capacity(est);
    let push_sec = |out: &mut Vec<u8>, s: &[u8]| {
        write_varint(out, s.len());
        out.extend_from_slice(s);
    };
    push_sec(&mut out, &dict_buf);
    push_sec(&mut out, &line_tids);
    push_sec(&mut out, &raw_lines);
    push_sec(&mut out, &ts_deltas);
    push_sec(&mut out, &ts_seps);
    push_sec(&mut out, &ip_p0);
    push_sec(&mut out, &ip_p1);
    push_sec(&mut out, &ip_p2);
    push_sec(&mut out, &ip_p3);
    push_sec(&mut out, &uuid_buf);
    push_sec(&mut out, &int_deltas);
    push_sec(&mut out, tail);
    Some(out)
}

pub fn invert_log_tmpl(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut pos = 0usize;
    fn take_sec<'a>(data: &'a [u8], pos: &mut usize) -> Result<&'a [u8], String> {
        let len = read_varint(data, pos)?;
        if *pos + len > data.len() {
            return Err("LOG_TMPL section truncated".into());
        }
        let s = &data[*pos..*pos + len];
        *pos += len;
        Ok(s)
    }
    let dict_buf = take_sec(data, &mut pos)?;
    let line_tids = take_sec(data, &mut pos)?;
    let raw_lines = take_sec(data, &mut pos)?;
    let ts_deltas = take_sec(data, &mut pos)?;
    let ts_seps = take_sec(data, &mut pos)?;
    let ip_p0 = take_sec(data, &mut pos)?;
    let ip_p1 = take_sec(data, &mut pos)?;
    let ip_p2 = take_sec(data, &mut pos)?;
    let ip_p3 = take_sec(data, &mut pos)?;
    let uuid_buf = take_sec(data, &mut pos)?;
    let int_deltas = take_sec(data, &mut pos)?;
    let tail = take_sec(data, &mut pos)?;

    let mut dp = 0usize;
    let n_tmpls = read_varint(dict_buf, &mut dp)?;
    let mut tmpls: Vec<&[u8]> = Vec::with_capacity(n_tmpls);
    for _ in 0..n_tmpls {
        let l = read_varint(dict_buf, &mut dp)?;
        if dp + l > dict_buf.len() {
            return Err("LOG_TMPL dict truncated".into());
        }
        tmpls.push(&dict_buf[dp..dp + l]);
        dp += l;
    }

    let mut out = Vec::with_capacity(data.len() * 2);
    let mut rlp = 0usize;
    let mut tsp = 0usize;
    let mut tss_p = 0usize;
    let mut prev_ts = 0i64;
    let mut ipp = 0usize;
    let mut up = 0usize;
    let mut intp = 0usize;
    let mut prev_int = 0i64;

    for &tid in line_tids {
        if tid == LOG_MK_RAW_LINE {
            let l = read_varint(raw_lines, &mut rlp)?;
            if rlp + l > raw_lines.len() {
                return Err("LOG_TMPL raw line underflow".into());
            }
            out.extend_from_slice(&raw_lines[rlp..rlp + l]);
            rlp += l;
            continue;
        }
        let tmpl = *tmpls.get(tid as usize).ok_or("LOG_TMPL bad template id")?;
        for &b in tmpl {
            match b {
                LOG_MK_TS => {
                    let zz = read_u64_varint(ts_deltas, &mut tsp)?;
                    prev_ts = prev_ts.wrapping_add(unzigzag_u64(zz));
                    if tss_p >= ts_seps.len() {
                        return Err("LOG_TMPL ts_sep underflow".into());
                    }
                    let sep = ts_seps[tss_p];
                    tss_p += 1;
                    fmt_iso_ts_into(prev_ts, sep, &mut out);
                }
                LOG_MK_IP => {
                    if ipp >= ip_p0.len()
                        || ipp >= ip_p1.len()
                        || ipp >= ip_p2.len()
                        || ipp >= ip_p3.len()
                    {
                        return Err("LOG_TMPL ip underflow".into());
                    }
                    fmt_ipv4_into([ip_p0[ipp], ip_p1[ipp], ip_p2[ipp], ip_p3[ipp]], &mut out);
                    ipp += 1;
                }
                LOG_MK_UUID => {
                    if up + 16 > uuid_buf.len() {
                        return Err("LOG_TMPL uuid underflow".into());
                    }
                    let mut u = [0u8; 16];
                    u.copy_from_slice(&uuid_buf[up..up + 16]);
                    up += 16;
                    fmt_uuid_lower_into(&u, &mut out);
                }
                LOG_MK_INT => {
                    let zz = read_u64_varint(int_deltas, &mut intp)?;
                    prev_int = prev_int.wrapping_add(unzigzag_u64(zz));
                    fmt_i64_into(prev_int, &mut out);
                }
                _ => out.push(b),
            }
        }
    }
    out.extend_from_slice(tail);
    Ok(out)
}

const KV_COL_RAW: u8 = 0;
const KV_COL_DICT_U8: u8 = 1;
const KV_COL_INT_DELTA: u8 = 2;
const KV_COL_UUID: u8 = 3;

const KV_OP_RAW: u8 = 0;
const KV_OP_PAIR: u8 = 1;

fn encode_kv_col(vals: &[&[u8]], out: &mut Vec<u8>) {
    let n = vals.len();
    if n < 8 {
        out.push(KV_COL_RAW);
        for &v in vals {
            write_varint(out, v.len());
            out.extend_from_slice(v);
        }
        return;
    }

    let sample = n.min(24);
    let quoted_uuid = vals[0].len() == 38 && vals[0][0] == b'"' && vals[0][37] == b'"';
    if quoted_uuid
        && vals[..sample].iter().all(|v| {
            v.len() == 38 && v[0] == b'"' && v[37] == b'"' && parse_uuid_lower(&v[1..37]).is_some()
        })
    {
        let mut buf = Vec::with_capacity(n * 16);
        let mut ok = true;
        for &v in vals {
            if v.len() == 38 && v[0] == b'"' && v[37] == b'"' {
                if let Some(u) = parse_uuid_lower(&v[1..37]) {
                    buf.extend_from_slice(&u);
                    continue;
                }
            }
            ok = false;
            break;
        }
        if ok {
            out.push(KV_COL_UUID);
            out.extend_from_slice(&buf);
            return;
        }
    }

    if vals[..sample].iter().all(|v| parse_i64_fast(v).is_some()) {
        let mut ivals = Vec::with_capacity(n);
        let mut ok = true;
        for &v in vals {
            if let Some(iv) = parse_i64_fast(v) {
                ivals.push(iv);
            } else {
                ok = false;
                break;
            }
        }
        if ok {
            out.push(KV_COL_INT_DELTA);
            let mut prev = 0i64;
            for iv in ivals {
                write_u64_varint(out, zigzag_i64(iv.wrapping_sub(prev)));
                prev = iv;
            }
            return;
        }
    }

    let mut dict_map: FxHashMap<&[u8], u8> = new_fx_map_with_cap(64);
    let mut dict_list: Vec<&[u8]> = Vec::new();
    let mut ids = Vec::with_capacity(n);
    let mut dict_ok = true;
    for &v in vals {
        if let Some(&id) = dict_map.get(v) {
            ids.push(id);
        } else if dict_list.len() < 128 && dict_list.len() * 3 < n {
            let id = dict_list.len() as u8;
            dict_list.push(v);
            dict_map.insert(v, id);
            ids.push(id);
        } else {
            dict_ok = false;
            break;
        }
    }
    if dict_ok && !dict_list.is_empty() && dict_list.len() * 3 < n {
        out.push(KV_COL_DICT_U8);
        out.push(dict_list.len() as u8);
        for &d in &dict_list {
            write_varint(out, d.len());
            out.extend_from_slice(d);
        }
        out.extend_from_slice(&ids);
        return;
    }

    out.push(KV_COL_RAW);
    for &v in vals {
        write_varint(out, v.len());
        out.extend_from_slice(v);
    }
}

fn decode_kv_col(data: &[u8], pos: &mut usize, n: usize) -> Result<Vec<Vec<u8>>, String> {
    if *pos >= data.len() {
        return Err("KV col EOF".into());
    }
    let mode = data[*pos];
    *pos += 1;
    let mut out = Vec::with_capacity(n);
    match mode {
        KV_COL_RAW => {
            for _ in 0..n {
                let l = read_varint(data, pos)?;
                if *pos + l > data.len() {
                    return Err("KV raw col truncated".into());
                }
                out.push(data[*pos..*pos + l].to_vec());
                *pos += l;
            }
        }
        KV_COL_UUID => {
            if *pos + n * 16 > data.len() {
                return Err("KV uuid col truncated".into());
            }
            for _ in 0..n {
                let mut u = [0u8; 16];
                u.copy_from_slice(&data[*pos..*pos + 16]);
                *pos += 16;
                let mut s = Vec::with_capacity(38);
                s.push(b'"');
                fmt_uuid_lower_into(&u, &mut s);
                s.push(b'"');
                out.push(s);
            }
        }
        KV_COL_INT_DELTA => {
            let mut prev = 0i64;
            for _ in 0..n {
                let zz = read_u64_varint(data, pos)?;
                prev = prev.wrapping_add(unzigzag_u64(zz));
                let mut s = Vec::with_capacity(16);
                fmt_i64_into(prev, &mut s);
                out.push(s);
            }
        }
        KV_COL_DICT_U8 => {
            if *pos >= data.len() {
                return Err("KV dict len EOF".into());
            }
            let k = data[*pos] as usize;
            *pos += 1;
            let mut dict = Vec::with_capacity(k);
            for _ in 0..k {
                let l = read_varint(data, pos)?;
                if *pos + l > data.len() {
                    return Err("KV dict entry truncated".into());
                }
                dict.push(&data[*pos..*pos + l]);
                *pos += l;
            }
            if *pos + n > data.len() {
                return Err("KV dict ids truncated".into());
            }
            for i in 0..n {
                let id = data[*pos + i] as usize;
                let entry = *dict.get(id).ok_or("KV dict id OOB")?;
                out.push(entry.to_vec());
            }
            *pos += n;
        }
        _ => return Err("KV unknown col mode".into()),
    }
    Ok(out)
}

pub fn apply_json_v2(data: &[u8]) -> Option<Vec<u8>> {
    let n = data.len();
    if n < 2048 {
        return None;
    }

    let probe = &data[..n.min(4096)];
    let mut colon_quotes = 0usize;
    for i in 1..probe.len() {
        if probe[i] == b':' && probe[i - 1] == b'"' {
            colon_quotes += 1;
        }
    }
    if colon_quotes < 10 {
        return None;
    }

    let mut key_map: FxHashMap<&[u8], usize> = new_fx_map_with_cap(128);
    let mut key_list: Vec<&[u8]> = Vec::new();
    let mut cols: Vec<Vec<&[u8]>> = Vec::new();

    let mut ops: Vec<u8> = Vec::with_capacity(n / 16);
    let mut kids: Vec<u8> = Vec::with_capacity(n / 16);
    let mut raw_lens: Vec<u8> = Vec::with_capacity(n / 16);
    let mut raw_buf: Vec<u8> = Vec::with_capacity(n / 3);

    let mut i = 0usize;
    let mut raw_start = 0usize;
    let mut total_pairs = 0usize;

    while i < n {
        if data[i] != b'"' {
            i += 1;
            continue;
        }

        let k_start = i;
        let mut j = i + 1;
        let mut key_ok = false;
        while j < n && j - k_start <= 50 {
            let b = data[j];
            if b == b'"' {
                key_ok = j > k_start + 1;
                j += 1;
                break;
            }
            if b == b'\\' || b == b'\n' || b == b'\r' {
                break;
            }
            j += 1;
        }
        if !key_ok || j >= n || data[j] != b':' {
            i += 1;
            continue;
        }
        j += 1;
        while j < n && (data[j] == b' ' || data[j] == b'\t') {
            j += 1;
        }
        if j >= n {
            break;
        }
        let key_prefix = &data[k_start..j];

        let v_start = j;
        let v_end = if data[j] == b'"' {
            let mut k = j + 1;
            let mut found = None;
            while k < n && k - j <= 256 {
                if data[k] == b'\\' {
                    k += 2;
                    continue;
                }
                if data[k] == b'"' {
                    found = Some(k + 1);
                    break;
                }
                k += 1;
            }
            match found {
                Some(e) => e,
                None => {
                    i += 1;
                    continue;
                }
            }
        } else if data[j].is_ascii_digit()
            || data[j] == b'-'
            || data[j] == b't'
            || data[j] == b'f'
            || data[j] == b'n'
        {
            let mut k = j;
            while k < n
                && k - j < 40
                && !matches!(data[k], b',' | b'}' | b']' | b' ' | b'\t' | b'\r' | b'\n')
            {
                k += 1;
            }
            if k > j {
                k
            } else {
                i += 1;
                continue;
            }
        } else {
            i += 1;
            continue;
        };

        let kid = if let Some(&id) = key_map.get(key_prefix) {
            id
        } else if key_list.len() < 256 {
            let id = key_list.len();
            key_list.push(key_prefix);
            key_map.insert(key_prefix, id);
            cols.push(Vec::new());
            id
        } else {
            i = v_end;
            continue;
        };

        if k_start > raw_start {
            ops.push(KV_OP_RAW);
            write_varint(&mut raw_lens, k_start - raw_start);
            raw_buf.extend_from_slice(&data[raw_start..k_start]);
        }
        ops.push(KV_OP_PAIR);
        write_varint(&mut kids, kid);
        cols[kid].push(&data[v_start..v_end]);
        total_pairs += 1;
        i = v_end;
        raw_start = v_end;
    }

    if raw_start < n {
        ops.push(KV_OP_RAW);
        write_varint(&mut raw_lens, n - raw_start);
        raw_buf.extend_from_slice(&data[raw_start..n]);
    }

    if total_pairs < 32 || key_list.len() * 3 > total_pairs {
        return None;
    }

    let mut keys_buf = Vec::new();
    write_varint(&mut keys_buf, key_list.len());
    for (idx, k) in key_list.iter().enumerate() {
        write_varint(&mut keys_buf, k.len());
        keys_buf.extend_from_slice(k);
        write_varint(&mut keys_buf, cols[idx].len());
    }
    let mut cols_buf = Vec::with_capacity(n / 2);
    for col in &cols {
        encode_kv_col(col, &mut cols_buf);
    }

    let est = keys_buf.len()
        + ops.len()
        + kids.len()
        + raw_lens.len()
        + raw_buf.len()
        + cols_buf.len()
        + 32;
    if est * 100 >= n * 92 {
        return None;
    }

    let mut out = Vec::with_capacity(est);
    let push_sec = |out: &mut Vec<u8>, s: &[u8]| {
        write_varint(out, s.len());
        out.extend_from_slice(s);
    };
    push_sec(&mut out, &keys_buf);
    push_sec(&mut out, &ops);
    push_sec(&mut out, &kids);
    push_sec(&mut out, &raw_lens);
    push_sec(&mut out, &raw_buf);
    push_sec(&mut out, &cols_buf);
    Some(out)
}

pub fn invert_json_v2(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut pos = 0usize;
    fn take_sec<'a>(data: &'a [u8], pos: &mut usize) -> Result<&'a [u8], String> {
        let len = read_varint(data, pos)?;
        if *pos + len > data.len() {
            return Err("JSON_V2 section truncated".into());
        }
        let s = &data[*pos..*pos + len];
        *pos += len;
        Ok(s)
    }
    let keys_buf = take_sec(data, &mut pos)?;
    let ops = take_sec(data, &mut pos)?;
    let kids = take_sec(data, &mut pos)?;
    let raw_lens = take_sec(data, &mut pos)?;
    let raw_buf = take_sec(data, &mut pos)?;
    let cols_buf = take_sec(data, &mut pos)?;

    let mut kp = 0usize;
    let n_keys = read_varint(keys_buf, &mut kp)?;
    let mut key_prefixes: Vec<&[u8]> = Vec::with_capacity(n_keys);
    let mut col_counts: Vec<usize> = Vec::with_capacity(n_keys);
    for _ in 0..n_keys {
        let kl = read_varint(keys_buf, &mut kp)?;
        if kp + kl > keys_buf.len() {
            return Err("JSON_V2 key truncated".into());
        }
        key_prefixes.push(&keys_buf[kp..kp + kl]);
        kp += kl;
        col_counts.push(read_varint(keys_buf, &mut kp)?);
    }

    let mut cp = 0usize;
    let mut decoded_cols: Vec<Vec<Vec<u8>>> = Vec::with_capacity(n_keys);
    for &cnt in &col_counts {
        decoded_cols.push(decode_kv_col(cols_buf, &mut cp, cnt)?);
    }
    let mut col_pos = vec![0usize; n_keys];

    let mut out = Vec::with_capacity(data.len() * 2);
    let mut kid_p = 0usize;
    let mut rlp = 0usize;
    let mut rbp = 0usize;
    for &op in ops {
        match op {
            KV_OP_RAW => {
                let l = read_varint(raw_lens, &mut rlp)?;
                if rbp + l > raw_buf.len() {
                    return Err("JSON_V2 raw underflow".into());
                }
                out.extend_from_slice(&raw_buf[rbp..rbp + l]);
                rbp += l;
            }
            KV_OP_PAIR => {
                let kid = read_varint(kids, &mut kid_p)?;
                if kid >= n_keys || col_pos[kid] >= decoded_cols[kid].len() {
                    return Err("JSON_V2 col underflow".into());
                }
                out.extend_from_slice(key_prefixes[kid]);
                out.extend_from_slice(&decoded_cols[kid][col_pos[kid]]);
                col_pos[kid] += 1;
            }
            _ => return Err("JSON_V2 unknown op".into()),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_wrt_lite_code_and_turkish_roundtrip() {
        let mut src = String::new();
        for i in 0..80 {
            src.push_str(&format!(
                "    pub fn compute_neural_weight_{}(state: &mut ModelState, input_byte: u8) -> u32 {{\n        if state.counter > {} {{ return state.normalize_prediction(input_byte); }}\n        state.update_context(input_byte)\n    }}\n",
                i % 5, i
            ));
        }
        let tr = apply_wrt_lite(src.as_bytes()).expect("WRT_LITE should fire on Rust code");
        assert!(tr.len() < src.len() * 80 / 100);
        assert_eq!(invert_wrt_lite(&tr).unwrap(), src.as_bytes());

        let tr_text = "Çevrimiçi uyarlamalı sıkıştırma motoru Türkçe metinlerde ğüşıİöç harflerini kayıpsız sıkıştırır.\n".repeat(60);
        let tr2 = apply_wrt_lite(tr_text.as_bytes()).expect("WRT_LITE Turkish");
        assert_eq!(invert_wrt_lite(&tr2).unwrap(), tr_text.as_bytes());
    }

    #[test]
    fn test_xml_struct_roundtrip() {
        let mut xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<catalog>\n");
        for i in 0..60 {
            xml.push_str(&format!(
                "  <product id=\"{}\" category=\"electronics\"><title>Item #{}</title><price currency=\"TRY\">{}.99</price><active/></product>\n",
                1000 + i, i, 199 + i
            ));
        }
        xml.push_str("</catalog>\n");
        let tr = apply_xml_struct(xml.as_bytes()).expect("XML_STRUCT should fire");
        assert!(tr.len() < xml.len() * 85 / 100);
        assert_eq!(invert_xml_struct(&tr).unwrap(), xml.as_bytes());
    }

    #[test]
    fn test_log_tmpl_roundtrip() {
        let mut log = String::new();
        for i in 0..80 {
            log.push_str(&format!(
                "2026-12-26T17:{:02}:{:02} INFO req_id=550e8400-e29b-41d4-a716-44665544{:04x} client=10.20.{}.{} status=200 latency_ms={}\n",
                (i / 60) % 60,
                i % 60,
                i,
                i % 4,
                (i % 200) + 1,
                12 + (i % 7)
            ));
        }
        log.push_str("2026-12-26T17:59:59 WARN partial tail");
        let tr = apply_log_tmpl(log.as_bytes()).expect("LOG_TMPL should fire");
        assert!(tr.len() < log.len() * 60 / 100);
        assert_eq!(invert_log_tmpl(&tr).unwrap(), log.as_bytes());
    }

    #[test]
    fn test_pretty_json_v2_roundtrip() {
        let mut j = String::from("{\n  \"events\": [\n");
        for i in 0..60 {
            j.push_str(&format!(
                "    {{\n      \"event_id\": \"550e8400-e29b-41d4-a716-44665544{:04x}\",\n      \"service\": \"{}\",\n      \"timestamp\": {},\n      \"status\": 200\n    }}{}\n",
                i,
                if i % 2 == 0 { "auth-gateway" } else { "billing-api" },
                1798200000 + i * 5,
                if i < 59 { "," } else { "" }
            ));
        }
        j.push_str("  ]\n}\n");
        let tr = apply_json_v2(j.as_bytes()).expect("JSON_V2 should fire on pretty JSON");
        assert!(tr.len() < j.len() * 60 / 100);
        assert_eq!(invert_json_v2(&tr).unwrap(), j.as_bytes());
    }
}

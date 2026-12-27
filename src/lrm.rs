pub const LRM_MAGIC: &[u8; 4] = b"VZLR";
const LRM_VERSION_V1: u8 = 1;
const LRM_VERSION_V2: u8 = 2;
const MIN_INPUT_LEN: usize = 384 * 1024;
const WINDOW: usize = 128 * 1024 * 1024;
const MIN_MATCH_V1: usize = 64;
const MIN_MATCH_V2: usize = 32;
const MIN_CROSS_DIST: usize = 32_768;
const MIN_SAME_DIST: usize = 262_144;
const MAX_MATCH: usize = 65_547;
const HT_MAX_BITS: u32 = 21;
const SCAN_STEP: usize = 8;

#[inline(always)]
fn extend_fwd(data: &[u8], p1: usize, p2: usize, start: usize, max_len: usize) -> usize {
    let mut len = start;
    while len + 8 <= max_len {
        let a = u64::from_le_bytes(unsafe { *(data.as_ptr().add(p1 + len) as *const [u8; 8]) });
        let b = u64::from_le_bytes(unsafe { *(data.as_ptr().add(p2 + len) as *const [u8; 8]) });
        let diff = a ^ b;
        if diff != 0 {
            return len + ((diff.trailing_zeros() >> 3) as usize);
        }
        len += 8;
    }
    while len < max_len && unsafe { *data.get_unchecked(p1 + len) == *data.get_unchecked(p2 + len) }
    {
        len += 1;
    }
    len
}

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
            return Err("VZLR varint EOF".into());
        }
        let b = data[*pos];
        *pos += 1;
        res |= ((b & 0x7F) as usize) << shift;
        if (b & 0x80) == 0 {
            return Ok(res);
        }
        shift += 7;
        if shift > 56 {
            return Err("VZLR varint overflow".into());
        }
    }
}

pub fn try_lrm_encode(data: &[u8]) -> Option<Vec<u8>> {
    try_lrm_encode_with_min(data, MIN_INPUT_LEN)
}

pub fn try_lrm_encode_with_min(data: &[u8], min_input_len: usize) -> Option<Vec<u8>> {
    let n = data.len();
    if n < min_input_len || n <= MIN_MATCH_V2 + 16 {
        return None;
    }

    let ht_len = (n / SCAN_STEP)
        .next_power_of_two()
        .clamp(1usize << 16, 1usize << HT_MAX_BITS);
    let ht_mask = ht_len - 1;
    let mut tab = vec![0u32; ht_len];

    let mut lits: Vec<u8> = Vec::with_capacity(n / 2);
    let mut runs: Vec<u8> = Vec::with_capacity(n / 128);
    let mut mlens: Vec<u8> = Vec::with_capacity(n / 128);
    let mut d3: Vec<u8> = Vec::with_capacity(n / 128);
    let mut d2: Vec<u8> = Vec::with_capacity(n / 128);
    let mut d1: Vec<u8> = Vec::with_capacity(n / 128);
    let mut d0: Vec<u8> = Vec::with_capacity(n / 128);

    let mut n_tokens: u32 = 0;
    let mut anchor = 0usize;
    let mut i = 0usize;
    let limit = n - MIN_MATCH_V2;
    let ptr = data.as_ptr();

    while i <= limit {
        let a = u64::from_le_bytes(unsafe { *(ptr.add(i) as *const [u8; 8]) });
        let b = u32::from_le_bytes(unsafe { *(ptr.add(i + 8) as *const [u8; 4]) }) as u64;
        let h_raw = a.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ b.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        if (h_raw >> 61) != 0 {
            i += 1;
            continue;
        }
        let h = ((h_raw ^ (h_raw >> 29)) as usize) & ht_mask;
        let prev = unsafe { *tab.get_unchecked(h) };
        unsafe { *tab.get_unchecked_mut(h) = (i + 1) as u32 };

        if prev != 0 {
            let mut cand = (prev as usize) - 1;
            let dist = i - cand;
            if (MIN_CROSS_DIST..=WINDOW).contains(&dist)
                && (dist >= MIN_SAME_DIST || (cand >> 18) != (i >> 18))
                && u64::from_le_bytes(unsafe { *(ptr.add(cand) as *const [u8; 8]) }) == a
                && u32::from_le_bytes(unsafe { *(ptr.add(cand + 8) as *const [u8; 4]) }) as u64 == b
            {
                let mut m_start = i;
                while m_start > anchor
                    && cand > 0
                    && unsafe { *ptr.add(cand - 1) == *ptr.add(m_start - 1) }
                {
                    m_start -= 1;
                    cand -= 1;
                }
                let max_l = (n - m_start).min(MAX_MATCH);
                let init_l = (i - m_start) + 12;
                let mlen = extend_fwd(data, cand, m_start, init_l.min(max_l), max_l);
                if mlen < MIN_MATCH_V2 {
                    i += 1;
                    continue;
                }

                let lit_run = m_start - anchor;
                lits.extend_from_slice(&data[anchor..m_start]);
                write_varint(&mut runs, lit_run);
                write_varint(&mut mlens, mlen - MIN_MATCH_V2);
                let du = dist as u32;
                d3.push((du >> 24) as u8);
                d2.push((du >> 16) as u8);
                d1.push((du >> 8) as u8);
                d0.push(du as u8);
                n_tokens += 1;

                let end = m_start + mlen;
                let mut p = i + 4;
                while p + MIN_MATCH_V2 <= end {
                    let pa = u64::from_le_bytes(unsafe { *(ptr.add(p) as *const [u8; 8]) });
                    let pb =
                        u32::from_le_bytes(unsafe { *(ptr.add(p + 8) as *const [u8; 4]) }) as u64;
                    let ph = pa.wrapping_mul(0x9E37_79B9_7F4A_7C15)
                        ^ pb.wrapping_mul(0xBF58_476D_1CE4_E5B9);
                    if (ph >> 61) == 0 {
                        let hh = ((ph ^ (ph >> 29)) as usize) & ht_mask;
                        unsafe { *tab.get_unchecked_mut(hh) = (p + 1) as u32 };
                    }
                    p += 4;
                }
                anchor = end;
                i = end;
                continue;
            }
        }
        i += 1;
    }

    if n_tokens == 0 {
        return None;
    }
    lits.extend_from_slice(&data[anchor..]);

    if lits.len() > u32::MAX as usize
        || runs.len() > u32::MAX as usize
        || mlens.len() > u32::MAX as usize
    {
        return None;
    }

    let total_out = 29 + lits.len() + runs.len() + mlens.len() + (n_tokens as usize) * 4;

    if total_out * 100 > n * 92 {
        return None;
    }

    let mut out = Vec::with_capacity(total_out);
    out.extend_from_slice(LRM_MAGIC);
    out.push(LRM_VERSION_V2);
    out.extend_from_slice(&(n as u64).to_le_bytes());
    out.extend_from_slice(&n_tokens.to_le_bytes());
    out.extend_from_slice(&(lits.len() as u32).to_le_bytes());
    out.extend_from_slice(&(runs.len() as u32).to_le_bytes());
    out.extend_from_slice(&(mlens.len() as u32).to_le_bytes());
    out.extend_from_slice(&lits);
    out.extend_from_slice(&runs);
    out.extend_from_slice(&mlens);
    out.extend_from_slice(&d3);
    out.extend_from_slice(&d2);
    out.extend_from_slice(&d1);
    out.extend_from_slice(&d0);
    Some(out)
}

pub fn lrm_decode(encoded: &[u8]) -> Result<Vec<u8>, String> {
    if encoded.len() < 29 || &encoded[0..4] != LRM_MAGIC {
        return Err("Invalid VZLR magic".into());
    }
    let min_match = match encoded[4] {
        LRM_VERSION_V1 => MIN_MATCH_V1,
        LRM_VERSION_V2 => MIN_MATCH_V2,
        other => return Err(format!("Unsupported VZLR version {}", other)),
    };
    let orig_len_u64 = u64::from_le_bytes(encoded[5..13].try_into().unwrap());
    let orig_len = usize::try_from(orig_len_u64).map_err(|_| "VZLR orig_len overflow")?;
    let n_tokens = u32::from_le_bytes(encoded[13..17].try_into().unwrap()) as usize;
    let lit_len = u32::from_le_bytes(encoded[17..21].try_into().unwrap()) as usize;
    let run_len = u32::from_le_bytes(encoded[21..25].try_into().unwrap()) as usize;
    let mlen_len = u32::from_le_bytes(encoded[25..29].try_into().unwrap()) as usize;

    let need = 29usize
        .checked_add(lit_len)
        .and_then(|v| v.checked_add(run_len))
        .and_then(|v| v.checked_add(mlen_len))
        .and_then(|v| v.checked_add(n_tokens.checked_mul(4)?))
        .ok_or("VZLR header overflow")?;
    if need != encoded.len() {
        return Err("VZLR stream length mismatch".into());
    }

    let lit_start = 29;
    let run_start = lit_start + lit_len;
    let mlen_start = run_start + run_len;
    let d3_start = mlen_start + mlen_len;
    let d2_start = d3_start + n_tokens;
    let d1_start = d2_start + n_tokens;
    let d0_start = d1_start + n_tokens;

    let lits = &encoded[lit_start..run_start];
    let runs = &encoded[run_start..mlen_start];
    let mlens = &encoded[mlen_start..d3_start];
    let d3 = &encoded[d3_start..d2_start];
    let d2 = &encoded[d2_start..d1_start];
    let d1 = &encoded[d1_start..d0_start];
    let d0 = &encoded[d0_start..];

    let mut out = Vec::with_capacity(orig_len.min(encoded.len().saturating_mul(4).max(65536)));
    let mut lit_pos = 0usize;
    let mut rp = 0usize;
    let mut mp = 0usize;

    for k in 0..n_tokens {
        let r = read_varint(runs, &mut rp)?;
        let lit_end = lit_pos.checked_add(r).ok_or("VZLR literal overflow")?;
        if lit_end > lits.len() || out.len().checked_add(r).map_or(true, |e| e > orig_len) {
            return Err("VZLR literal underflow".into());
        }
        out.extend_from_slice(&lits[lit_pos..lit_end]);
        lit_pos = lit_end;

        let mlen = read_varint(mlens, &mut mp)?
            .checked_add(min_match)
            .ok_or("VZLR match length overflow")?;
        let dist = ((d3[k] as usize) << 24)
            | ((d2[k] as usize) << 16)
            | ((d1[k] as usize) << 8)
            | (d0[k] as usize);
        if dist == 0
            || dist > out.len()
            || out.len().checked_add(mlen).map_or(true, |e| e > orig_len)
        {
            return Err("VZLR invalid match back-reference".into());
        }
        let src = out.len() - dist;
        if dist >= mlen {
            let old_len = out.len();
            out.resize(old_len + mlen, 0);
            out.copy_within(src..src + mlen, old_len);
        } else {
            for _ in 0..mlen {
                let b = out[out.len() - dist];
                out.push(b);
            }
        }
    }

    out.extend_from_slice(&lits[lit_pos..]);
    if out.len() != orig_len {
        return Err(format!(
            "VZLR output length mismatch: expected {}, got {}",
            orig_len,
            out.len()
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lrm_long_range_cross_block_roundtrip() {
        let mut data = Vec::with_capacity(1_048_576);
        let mut state = 0x1234_5678_9ABC_DEF0u64;
        for _ in 0..524_288 {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            data.push((state >> 56) as u8);
        }

        for k in 0..512 {
            let off = (k * 997) % 480_000;
            let start = data.len();
            data.resize(start + 1024, 0);
            data.copy_within(off..off + 1024, start);
        }
        let enc = try_lrm_encode(&data).expect("LRM should trigger on 50% long-range repeat");
        assert!(
            enc.len() < data.len() * 60 / 100,
            "enc={} vs orig={}",
            enc.len(),
            data.len()
        );
        let dec = lrm_decode(&enc).unwrap();
        assert_eq!(dec, data);
    }
}

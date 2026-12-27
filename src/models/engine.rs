use crate::binary_range_coder::{BinaryRangeDecoder64, BinaryRangeEncoder64};
use crate::fxhash::byte_class;
use crate::models::bwt::{
    bwt_forward_ckpt, bwt_inverse_8way, lzp8_decode, lzp8_encode, BwtScratch,
};
use crate::preprocess::{
    TRANSFORM_BCJ_ARM64, TRANSFORM_BCJ_X86, TRANSFORM_CSV_COL, TRANSFORM_DELTA_STRIDE,
    TRANSFORM_JSON_COL, TRANSFORM_STRUCT_SHUFFLE, TRANSFORM_UTF8_ALIAS,
};
use crate::text_struct::{
    TRANSFORM_JSON_V2, TRANSFORM_LOG_TMPL, TRANSFORM_WRT_LITE, TRANSFORM_XML_STRUCT,
};

const SUB_RAW: u8 = 0;
const SUB_LZ_APEX: u8 = 1;
const SUB_BWT_APEX: u8 = 2;
const SUB_O1_RANS: u8 = 3;
const SUB_BWT_LZP: u8 = 4;

const RANS_BITS: u32 = 12;
const RANS_M: usize = 1 << RANS_BITS;
const RANS_L: u32 = 1 << 16;

const STRM_RAW: u8 = 0;
const STRM_RANS: u8 = 1;
const STRM_RLE: u8 = 2;

const LIT_MODE_RAW: u8 = 0;
const LIT_MODE_SUB_REP0: u8 = 1;
const LIT_MODE_LAM_SUB: u8 = 2;
const LIT_MODE_SUB_AND4: u8 = 3;
const LIT_MODE_O1_TRUE: u8 = 4;
const LIT_MODE_O1_SUB: u8 = 5;

const HT4_BITS: u32 = 15;
const HT4_SIZE: usize = 1 << HT4_BITS;
const HT3_BITS: u32 = 14;
const HT3_SIZE: usize = 1 << HT3_BITS;
const MAX_SHORT3_DIST: usize = 16384;
const DP_CHUNK: usize = 2048;

const fn build_o1_inv() -> [u64; 1216] {
    let mut t = [0u64; 1216];
    let mut tot = 0usize;
    while tot < 1216 {
        let d = (tot + 4) as u64;
        t[tot] = (1u64 << 32).div_ceil(d);
        tot += 1;
    }
    t
}
static O1_INV: [u64; 1216] = build_o1_inv();

static LOG2_Q8_MANT: [u16; 256] = [
    0, 1, 3, 4, 6, 7, 9, 10, 11, 13, 14, 16, 17, 18, 20, 21, 22, 24, 25, 26, 28, 29, 30, 32, 33,
    34, 36, 37, 38, 40, 41, 42, 44, 45, 46, 47, 49, 50, 51, 52, 54, 55, 56, 57, 59, 60, 61, 62, 63,
    65, 66, 67, 68, 69, 71, 72, 73, 74, 75, 77, 78, 79, 80, 81, 82, 84, 85, 86, 87, 88, 89, 90, 92,
    93, 94, 95, 96, 97, 98, 99, 100, 102, 103, 104, 105, 106, 107, 108, 109, 110, 111, 112, 113,
    114, 116, 117, 118, 119, 120, 121, 122, 123, 124, 125, 126, 127, 128, 129, 130, 131, 132, 133,
    134, 135, 136, 137, 138, 139, 140, 141, 142, 143, 144, 145, 146, 147, 148, 149, 150, 151, 152,
    153, 154, 155, 155, 156, 157, 158, 159, 160, 161, 162, 163, 164, 165, 166, 167, 168, 169, 169,
    170, 171, 172, 173, 174, 175, 176, 177, 178, 178, 179, 180, 181, 182, 183, 184, 185, 185, 186,
    187, 188, 189, 190, 191, 192, 192, 193, 194, 195, 196, 197, 198, 198, 199, 200, 201, 202, 203,
    203, 204, 205, 206, 207, 208, 208, 209, 210, 211, 212, 212, 213, 214, 215, 216, 216, 217, 218,
    219, 220, 220, 221, 222, 223, 224, 224, 225, 226, 227, 228, 228, 229, 230, 231, 231, 232, 233,
    234, 234, 235, 236, 237, 238, 238, 239, 240, 241, 241, 242, 243, 244, 244, 245, 246, 247, 247,
    248, 249, 249, 250, 251, 252, 252, 253, 254, 255, 255,
];

#[inline(always)]
fn fast_log2_q8(x: u32) -> u32 {
    if x <= 1 {
        return 0;
    }
    let lz = x.leading_zeros();
    let e = 31 - lz;

    let mant = if e >= 8 {
        ((x >> (e - 8)) & 0xFF) as usize
    } else {
        ((x << (8 - e)) & 0xFF) as usize
    };
    (e << 8) + (LOG2_Q8_MANT[mant] as u32)
}

#[inline]
fn hist_cost_q8(h: &[u32; 256], tot: u32) -> u64 {
    if tot <= 1 {
        return 0;
    }
    let log_t = fast_log2_q8(tot) as u64;
    let mut sum_cl = 0u64;
    for &c in h {
        if c > 0 {
            sum_cl += (c as u64) * (fast_log2_q8(c) as u64);
        }
    }
    (tot as u64) * log_t - sum_cl
}

fn normalize_kl12(counts: &[u32; 256], total: usize) -> ([u16; 256], u16) {
    let mut norm = [0u16; 256];
    let mut n_syms = 0u16;
    let mut sum = 0u32;
    let tot64 = total.max(1) as u64;

    for s in 0..256 {
        let c = counts[s];
        if c == 0 {
            continue;
        }
        n_syms += 1;
        let mut sc = (((c as u64) * (RANS_M as u64) + (tot64 >> 1)) / tot64) as u32;
        if sc == 0 {
            sc = 1;
        }
        norm[s] = sc as u16;
        sum += sc;
    }
    if n_syms == 0 {
        norm[0] = RANS_M as u16;
        return (norm, 1);
    }

    if sum > RANS_M as u32 {
        let mut excess = sum - RANS_M as u32;

        let mut avail: u64 = 0;
        for s in 0..256 {
            if norm[s] > 1 {
                avail += (norm[s] - 1) as u64;
            }
        }
        if avail > 0 && excess > 1 {
            let ex64 = excess as u64;
            for s in 0..256 {
                if norm[s] > 2 && excess > 0 {
                    let take = (((norm[s] as u64 - 1) * ex64) / avail) as u32;
                    let take = take.min((norm[s] as u32) - 1).min(excess);
                    norm[s] -= take as u16;
                    excess -= take;
                }
            }
        }
        while excess > 0 {
            let mut best_s = 0usize;
            let mut best_v = 1u16;
            for s in 0..256 {
                if norm[s] > best_v {
                    best_v = norm[s];
                    best_s = s;
                }
            }
            norm[best_s] -= 1;
            excess -= 1;
        }
    } else if sum < RANS_M as u32 {
        let mut deficit = RANS_M as u32 - sum;

        let mut order: Vec<(u32, usize)> = (0..256)
            .filter(|&s| counts[s] > 0)
            .map(|s| (counts[s], s))
            .collect();
        order.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let mut idx = 0usize;
        while deficit > 0 {
            let s = order[idx % order.len()].1;
            norm[s] += 1;
            deficit -= 1;
            idx += 1;
        }
    }
    (norm, n_syms)
}

#[derive(Clone, Copy)]
struct RansEncSym {
    freq: u16,
    start: u16,
    x_max: u32,
    rcp: u64,
}

fn build_rans_enc(norm: &[u16; 256]) -> [RansEncSym; 256] {
    let mut tab = [RansEncSym {
        freq: 0,
        start: 0,
        x_max: 0,
        rcp: 0,
    }; 256];
    let mut acc = 0u16;
    for s in 0..256 {
        let f = norm[s];
        if f > 0 {
            let f64u = f as u64;
            tab[s] = RansEncSym {
                freq: f,
                start: acc,
                x_max: (f as u32) << 20,
                rcp: (1u64 << 44).div_ceil(f64u),
            };
            acc += f;
        }
    }
    tab
}

fn build_rans_dec(norm: &[u16; 256]) -> [u32; RANS_M] {
    let mut lut = [0u32; RANS_M];
    let mut start = 0usize;
    for s in 0..256 {
        let f = norm[s] as usize;
        if f == 0 {
            continue;
        }
        let base = (s as u32) | ((f as u32) << 8);
        for bias in 0..f {
            lut[start + bias] = base | ((bias as u32) << 20);
        }
        start += f;
    }
    lut
}

fn write_norm12(out: &mut Vec<u8>, norm: &[u16; 256], n_syms: u16) {
    if n_syms <= 96 {
        out.push(1u8);
        out.push(n_syms as u8);
        for s in 0..256 {
            let f = norm[s];
            if f > 0 {
                out.push(s as u8);
                if f < 128 {
                    out.push(f as u8);
                } else {
                    out.push(((f & 0x7F) as u8) | 0x80);
                    out.push((f >> 7) as u8);
                }
            }
        }
    } else {
        out.push(0u8);
        for &f in norm {
            if f < 128 {
                out.push(f as u8);
            } else {
                out.push(((f & 0x7F) as u8) | 0x80);
                out.push((f >> 7) as u8);
            }
        }
    }
}

fn read_norm12(data: &[u8], pos: &mut usize) -> Result<[u16; 256], String> {
    if *pos >= data.len() {
        return Err("Truncated rANS12 norm".into());
    }
    let kind = data[*pos];
    *pos += 1;
    let mut norm = [0u16; 256];
    let mut sum = 0u32;
    if kind == 1 {
        if *pos >= data.len() {
            return Err("Truncated rANS12 sparse count".into());
        }
        let n_syms = data[*pos] as usize;
        *pos += 1;
        for _ in 0..n_syms {
            if *pos + 2 > data.len() {
                return Err("Truncated rANS12 sparse entry".into());
            }
            let s = data[*pos] as usize;
            *pos += 1;
            let b0 = data[*pos];
            *pos += 1;
            let f = if (b0 & 0x80) == 0 {
                b0 as u16
            } else {
                if *pos >= data.len() {
                    return Err("Truncated rANS12 varint".into());
                }
                let b1 = data[*pos];
                *pos += 1;
                ((b0 & 0x7F) as u16) | ((b1 as u16) << 7)
            };
            if f == 0 || f >= RANS_M as u16 || norm[s] != 0 {
                return Err("Invalid or duplicate rANS12 sparse frequency".into());
            }
            norm[s] = f;
            sum += f as u32;
        }
    } else if kind == 0 {
        for s in 0..256 {
            if *pos >= data.len() {
                return Err("Truncated rANS12 dense entry".into());
            }
            let b0 = data[*pos];
            *pos += 1;
            let f = if (b0 & 0x80) == 0 {
                b0 as u16
            } else {
                if *pos >= data.len() {
                    return Err("Truncated rANS12 dense varint".into());
                }
                let b1 = data[*pos];
                *pos += 1;
                ((b0 & 0x7F) as u16) | ((b1 as u16) << 7)
            };
            if f >= RANS_M as u16 {
                return Err("Invalid rANS12 dense frequency".into());
            }
            norm[s] = f;
            sum += f as u32;
        }
    } else {
        return Err("Unknown rANS12 norm kind".into());
    }
    if sum != RANS_M as u32 {
        return Err(format!("Corrupted rANS12 norm sum {}", sum));
    }
    Ok(norm)
}

#[inline(always)]
fn rans_enc_put(st: &mut u32, sym: u8, tab: &[RansEncSym; 256], words: &mut Vec<u16>) {
    let e = unsafe { *tab.get_unchecked(sym as usize) };
    let mut x = *st;
    if x >= e.x_max {
        words.push((x & 0xFFFF) as u16);
        x >>= 16;
    }
    let q = (((x as u128) * (e.rcp as u128)) >> 44) as u32;
    let r = x - q * (e.freq as u32);
    *st = (q << RANS_BITS) + r + (e.start as u32);
}

pub fn encode_rans12_o0(src: &[u8], out: &mut Vec<u8>) {
    let n = src.len();
    if n < 32 {
        out.push(STRM_RAW);
        out.extend_from_slice(&(n as u32).to_le_bytes());
        out.extend_from_slice(src);
        return;
    }
    let mut counts = [0u32; 256];
    for &b in src {
        counts[b as usize] += 1;
    }
    let (norm, n_syms) = normalize_kl12(&counts, n);
    if n_syms == 1 {
        out.push(STRM_RLE);
        out.extend_from_slice(&1u32.to_le_bytes());
        out.push(src[0]);
        return;
    }

    let tab = build_rans_enc(&norm);
    let mut words: Vec<u16> = Vec::with_capacity(n / 2 + 16);
    let mut st = [RANS_L; 4];

    let mut i = n;
    while (i & 3) != 0 {
        i -= 1;
        rans_enc_put(&mut st[i & 3], src[i], &tab, &mut words);
    }
    while i >= 4 {
        i -= 4;
        rans_enc_put(
            &mut st[3],
            unsafe { *src.get_unchecked(i + 3) },
            &tab,
            &mut words,
        );
        rans_enc_put(
            &mut st[2],
            unsafe { *src.get_unchecked(i + 2) },
            &tab,
            &mut words,
        );
        rans_enc_put(
            &mut st[1],
            unsafe { *src.get_unchecked(i + 1) },
            &tab,
            &mut words,
        );
        rans_enc_put(
            &mut st[0],
            unsafe { *src.get_unchecked(i) },
            &tab,
            &mut words,
        );
    }

    let mut hdr = Vec::with_capacity(300);
    write_norm12(&mut hdr, &norm, n_syms);
    let payload_len = hdr.len() + 16 + words.len() * 2;
    if payload_len >= n {
        out.push(STRM_RAW);
        out.extend_from_slice(&(n as u32).to_le_bytes());
        out.extend_from_slice(src);
        return;
    }
    out.push(STRM_RANS);
    out.extend_from_slice(&(payload_len as u32).to_le_bytes());
    out.extend_from_slice(&hdr);
    for lane in 0..4 {
        out.extend_from_slice(&st[lane].to_le_bytes());
    }

    for &w in words.iter().rev() {
        out.extend_from_slice(&w.to_le_bytes());
    }
}

pub fn decode_rans12_o0(
    src: &[u8],
    pos: &mut usize,
    out_len: usize,
    out: &mut Vec<u8>,
) -> Result<(), String> {
    let max_out = 64 * 1024 * 1024usize;
    if out_len > max_out {
        return Err("rANS12 decoded length exceeds block safety limit".into());
    }
    if *pos + 5 > src.len() {
        return Err("Truncated rANS12 stream header".into());
    }
    let mode = src[*pos];
    let plen = u32::from_le_bytes(src[*pos + 1..*pos + 5].try_into().unwrap()) as usize;
    *pos += 5;
    if pos.checked_add(plen).map_or(true, |end| end > src.len()) {
        return Err("Truncated rANS12 stream payload".into());
    }
    let payload = &src[*pos..*pos + plen];
    *pos += plen;

    out.clear();
    if out_len == 0 {
        return Ok(());
    }
    match mode {
        STRM_RAW => {
            if plen != out_len {
                return Err("rANS12 RAW length mismatch".into());
            }
            out.extend_from_slice(payload);
            Ok(())
        }
        STRM_RLE => {
            if plen != 1 {
                return Err("rANS12 RLE length mismatch".into());
            }
            out.resize(out_len, payload[0]);
            Ok(())
        }
        STRM_RANS => {
            let mut p = 0usize;
            let norm = read_norm12(payload, &mut p)?;
            if p + 16 > payload.len() {
                return Err("Truncated rANS12 initial states".into());
            }
            let mut s0 = u32::from_le_bytes(payload[p..p + 4].try_into().unwrap());
            let mut s1 = u32::from_le_bytes(payload[p + 4..p + 8].try_into().unwrap());
            let mut s2 = u32::from_le_bytes(payload[p + 8..p + 12].try_into().unwrap());
            let mut s3 = u32::from_le_bytes(payload[p + 12..p + 16].try_into().unwrap());
            p += 16;

            let lut = build_rans_dec(&norm);
            let wbuf = &payload[p..];
            let mut wp = 0usize;

            #[inline(always)]
            fn read_u16(buf: &[u8], wp: &mut usize) -> u32 {
                if *wp + 2 <= buf.len() {
                    let v =
                        u16::from_le_bytes(unsafe { *(buf.as_ptr().add(*wp) as *const [u8; 2]) })
                            as u32;
                    *wp += 2;
                    v
                } else {
                    0
                }
            }

            out.resize(out_len, 0);
            let main_end = out_len & !3;
            let mut i = 0usize;
            while i < main_end {
                let e0 = unsafe { *lut.get_unchecked((s0 & 4095) as usize) };
                let e1 = unsafe { *lut.get_unchecked((s1 & 4095) as usize) };
                let e2 = unsafe { *lut.get_unchecked((s2 & 4095) as usize) };
                let e3 = unsafe { *lut.get_unchecked((s3 & 4095) as usize) };
                unsafe {
                    *out.get_unchecked_mut(i) = e0 as u8;
                    *out.get_unchecked_mut(i + 1) = e1 as u8;
                    *out.get_unchecked_mut(i + 2) = e2 as u8;
                    *out.get_unchecked_mut(i + 3) = e3 as u8;
                }
                s0 = ((e0 >> 8) & 4095) * (s0 >> 12) + (e0 >> 20);
                s1 = ((e1 >> 8) & 4095) * (s1 >> 12) + (e1 >> 20);
                s2 = ((e2 >> 8) & 4095) * (s2 >> 12) + (e2 >> 20);
                s3 = ((e3 >> 8) & 4095) * (s3 >> 12) + (e3 >> 20);
                if s0 < RANS_L {
                    s0 = (s0 << 16) | read_u16(wbuf, &mut wp);
                }
                if s1 < RANS_L {
                    s1 = (s1 << 16) | read_u16(wbuf, &mut wp);
                }
                if s2 < RANS_L {
                    s2 = (s2 << 16) | read_u16(wbuf, &mut wp);
                }
                if s3 < RANS_L {
                    s3 = (s3 << 16) | read_u16(wbuf, &mut wp);
                }
                i += 4;
            }
            let mut tails = [s0, s1, s2, s3];
            for lane in 0..(out_len - main_end) {
                let e = unsafe { *lut.get_unchecked((tails[lane] & 4095) as usize) };
                out[main_end + lane] = e as u8;
                tails[lane] = ((e >> 8) & 4095) * (tails[lane] >> 12) + (e >> 20);
                if tails[lane] < RANS_L {
                    tails[lane] = (tails[lane] << 16) | read_u16(wbuf, &mut wp);
                }
            }
            Ok(())
        }
        other => Err(format!("Unknown rANS12 stream mode {}", other)),
    }
}

fn cluster_16_fast(
    hists: &[[u32; 256]; 16],
    tots: &[u32; 16],
    max_k: usize,
) -> (usize, [u8; 16], u64) {
    struct Cl {
        members: u16,
        h: [u32; 256],
        tot: u32,
        cost_q8: u64,
        alive: bool,
    }

    let mut cls: Vec<Cl> = Vec::with_capacity(16);
    for rc in 0..16 {
        if tots[rc] > 0 {
            cls.push(Cl {
                members: 1u16 << rc,
                h: hists[rc],
                tot: tots[rc],
                cost_q8: hist_cost_q8(&hists[rc], tots[rc]),
                alive: true,
            });
        }
    }
    let m = cls.len();
    if m <= 1 {
        let mut map = [0u8; 16];
        map.fill(0);
        let bits = if m == 1 { cls[0].cost_q8 >> 8 } else { 0 };
        return (1, map, bits);
    }

    let mut pen = [[u64::MAX; 16]; 16];
    let mut comb = [0u32; 256];
    for i in 0..m {
        for j in (i + 1)..m {
            let ct = cls[i].tot + cls[j].tot;
            for s in 0..256 {
                comb[s] = cls[i].h[s] + cls[j].h[s];
            }
            pen[i][j] = hist_cost_q8(&comb, ct).saturating_sub(cls[i].cost_q8 + cls[j].cost_q8);
        }
    }

    let header_pen_q8: u64 = 1100 << 8;
    let mut n_alive = m;
    while n_alive > 1 {
        let mut best_p = u64::MAX;
        let mut bi = 0usize;
        let mut bj = 1usize;
        for i in 0..m {
            if !cls[i].alive {
                continue;
            }
            for j in (i + 1)..m {
                if cls[j].alive && pen[i][j] < best_p {
                    best_p = pen[i][j];
                    bi = i;
                    bj = j;
                }
            }
        }
        if n_alive <= max_k && best_p > header_pen_q8 {
            break;
        }

        cls[bi].members |= cls[bj].members;
        cls[bi].tot += cls[bj].tot;
        for s in 0..256 {
            cls[bi].h[s] += cls[bj].h[s];
        }
        cls[bi].cost_q8 = hist_cost_q8(&cls[bi].h, cls[bi].tot);
        cls[bj].alive = false;
        n_alive -= 1;

        for k in 0..m {
            if k == bi || !cls[k].alive {
                continue;
            }
            let (a, b) = if k < bi { (k, bi) } else { (bi, k) };
            let ct = cls[a].tot + cls[b].tot;
            for s in 0..256 {
                comb[s] = cls[a].h[s] + cls[b].h[s];
            }
            pen[a][b] = hist_cost_q8(&comb, ct).saturating_sub(cls[a].cost_q8 + cls[b].cost_q8);
        }
    }

    let mut raw_to_c = [0u8; 16];
    let mut ci = 0u8;
    let mut total_bits_q8: u64 = 0;
    for c in &cls {
        if c.alive {
            total_bits_q8 += c.cost_q8;
            for rc in 0..16 {
                if (c.members & (1u16 << rc)) != 0 {
                    raw_to_c[rc] = ci;
                }
            }
            ci += 1;
        }
    }
    let n_c = (ci as usize).max(1);
    let est_bits = (total_bits_q8 >> 8) + ((n_c.saturating_sub(1)) as u64) * 1100;
    (n_c, raw_to_c, est_bits)
}

struct FwdBitsW {
    acc: u64,
    cnt: u32,
    out: Vec<u8>,
}

impl FwdBitsW {
    fn with_capacity(cap: usize) -> Self {
        Self {
            acc: 0,
            cnt: 0,
            out: Vec::with_capacity(cap),
        }
    }

    #[inline(always)]
    fn push(&mut self, val: u32, nb: u32) {
        if nb == 0 {
            return;
        }
        self.acc |= (val as u64) << self.cnt;
        self.cnt += nb;
        if self.cnt >= 32 {
            self.out.extend_from_slice(&(self.acc as u32).to_le_bytes());
            self.acc >>= 32;
            self.cnt -= 32;
        }
    }

    fn finish(mut self) -> Vec<u8> {
        while self.cnt > 0 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.cnt = self.cnt.saturating_sub(8);
        }
        self.out
    }
}

struct FwdBitsR<'a> {
    data: &'a [u8],
    pos: usize,
    acc: u64,
    cnt: u32,
}

impl<'a> FwdBitsR<'a> {
    fn new(data: &'a [u8]) -> Self {
        let mut r = Self {
            data,
            pos: 0,
            acc: 0,
            cnt: 0,
        };
        r.refill();
        r
    }

    #[inline(always)]
    fn refill(&mut self) {
        if self.cnt <= 32 {
            if self.pos + 4 <= self.data.len() {
                let w = u32::from_le_bytes(unsafe {
                    *(self.data.as_ptr().add(self.pos) as *const [u8; 4])
                });
                self.acc |= (w as u64) << self.cnt;
                self.cnt += 32;
                self.pos += 4;
            } else {
                while self.pos < self.data.len() && self.cnt <= 56 {
                    self.acc |= (self.data[self.pos] as u64) << self.cnt;
                    self.cnt += 8;
                    self.pos += 1;
                }
            }
        }
    }

    #[inline(always)]
    fn read(&mut self, nb: u32) -> Result<u32, String> {
        if nb == 0 {
            return Ok(0);
        }
        if nb > 32 {
            return Err("Invalid bit read width".into());
        }
        if self.cnt < nb {
            self.refill();
        }
        if self.cnt < nb {
            return Err("Truncated offset extra bitstream".into());
        }
        let mask = if nb == 32 {
            u32::MAX as u64
        } else {
            (1u64 << nb) - 1
        };
        let v = (self.acc & mask) as u32;
        self.acc >>= nb;
        self.cnt -= nb;
        Ok(v)
    }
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
    let mut sh = 0u32;
    loop {
        if *pos >= data.len() {
            return Err("velzip varint EOF".into());
        }
        let b = data[*pos];
        *pos += 1;
        res |= ((b & 0x7F) as usize) << sh;
        if (b & 0x80) == 0 {
            return Ok(res);
        }
        sh += 7;
        if sh >= usize::BITS || sh > 35 {
            return Err("velzip varint overflow".into());
        }
    }
}

#[inline(always)]
fn read_u32_le(data: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(unsafe { *(data.as_ptr().add(i) as *const [u8; 4]) })
}

#[inline(always)]
fn hash4(v: u32) -> usize {
    ((v.wrapping_mul(0x9E37_79B1)) >> (32 - HT4_BITS)) as usize
}

#[inline(always)]
fn hash3(v: u32) -> usize {
    (((v & 0x00FF_FFFF).wrapping_mul(0x1E35_A7BD)) >> (32 - HT3_BITS)) as usize
}

#[inline(always)]
fn extend_swar(data: &[u8], p1: usize, p2: usize, start: usize, max_len: usize) -> usize {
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
fn encode_off_slot(off: usize) -> (u8, u32, u32) {
    let o = off as u32;
    if o <= 4 {
        ((2 + o) as u8, 0, 0)
    } else {
        let log2_o = 31 - o.leading_zeros();
        let sub = (o >> (log2_o - 1)) & 1;
        let slot = (3 + 2 * log2_o + sub) as u8;
        let nb = log2_o - 1;
        let extra = o & ((1u32 << nb) - 1);
        (slot, extra, nb)
    }
}

#[inline(always)]
fn decode_off_slot(slot: usize) -> Result<(u32, u32), String> {
    if !(3..=66).contains(&slot) {
        return Err("Invalid velzip offset slot".into());
    }
    let adj = slot - 3;
    if adj < 4 {
        Ok(((adj + 1) as u32, 0))
    } else {
        let log2_o = (adj >> 1) as u32;
        let sub = (adj & 1) as u32;
        let nb = log2_o - 1;
        Ok((((2 + sub) << nb), nb))
    }
}

#[inline(always)]
fn find_mtf_rank_from3(mtf: &[u8; 256], k: usize, sym: u8) -> usize {
    #[cfg(all(target_arch = "x86_64", target_feature = "avx2"))]
    unsafe {
        use std::arch::x86_64::*;
        let needle = _mm256_set1_epi8(sym as i8);
        let mut r = 0usize;
        while r < k {
            let chunk = _mm256_loadu_si256(mtf.as_ptr().add(r) as *const __m256i);
            let mut mask = _mm256_movemask_epi8(_mm256_cmpeq_epi8(chunk, needle)) as u32;
            if r == 0 {
                mask &= !0x07u32;
            }
            if mask != 0 {
                let idx = r + (mask.trailing_zeros() as usize);
                if idx < k {
                    return idx;
                }
            }
            r += 32;
        }
        3
    }
    #[cfg(not(all(target_arch = "x86_64", target_feature = "avx2")))]
    {
        for r in 3..k {
            if mtf[r] == sym {
                return r;
            }
        }
        3
    }
}

#[derive(Clone, Copy)]
struct FP(u16);

impl FP {
    const HALF: FP = FP(32768);

    #[inline(always)]
    fn p12(self) -> u32 {
        ((self.0 >> 4) as u32).clamp(1, 4095)
    }

    #[inline(always)]
    fn upd(&mut self, bit: u8, shift: u32) {
        let p = self.0 as i32;
        let t = if bit != 0 { 65535i32 } else { 0i32 };
        self.0 = (p + ((t - p) >> shift)).clamp(16, 65520) as u16;
    }
}

trait BCoder {
    fn code(&mut self, p1: u32, bit: u8) -> u8;
}
struct BEnc(BinaryRangeEncoder64);
impl BCoder for BEnc {
    #[inline(always)]
    fn code(&mut self, p1: u32, bit: u8) -> u8 {
        self.0.encode_bit(p1, bit);
        bit
    }
}
struct BDec<'a>(BinaryRangeDecoder64<'a>);
impl<'a> BCoder for BDec<'a> {
    #[inline(always)]
    fn code(&mut self, p1: u32, _bit: u8) -> u8 {
        self.0.decode_bit(p1)
    }
}

const BWT_BUCKETS: [(usize, usize); 8] = [
    (3, 3),
    (4, 5),
    (6, 9),
    (10, 17),
    (18, 33),
    (34, 65),
    (66, 129),
    (130, 255),
];

#[inline(always)]
fn rank_bkt8(r: usize) -> usize {
    match r {
        0 => 0,
        1 => 1,
        2 => 2,
        3 => 3,
        4..=5 => 4,
        6..=11 => 5,
        12..=31 => 6,
        _ => 7,
    }
}

#[inline(always)]
fn ent_bkt8(ema_q8: u32) -> usize {
    match ema_q8 {
        0..=120 => 0,
        121..=260 => 1,
        261..=512 => 2,
        513..=1024 => 3,
        1025..=2048 => 4,
        2049..=4096 => 5,
        4097..=9216 => 6,
        _ => 7,
    }
}

struct FastBwtModel {
    dirty: bool,

    r_prev: Vec<FP>,
    r_ent: [FP; 128],
    r_hist: [FP; 256],
    run_u: Vec<FP>,
    run_exp: [FP; 256],
    run_man: [FP; 256],

    o1_cnt: Vec<u8>,
    o1_tot: [u16; 256],

    m1_prev: Vec<FP>,
    m1_ent: [FP; 64],
    m2_prev: Vec<FP>,
    m2_ent: [FP; 64],

    bkt_ent: [FP; 64],
    bkt_pr: [FP; 64],
    bkt_pb: Vec<FP>,
    man_pos: [FP; 256],
}

impl FastBwtModel {
    fn new() -> Self {
        Self {
            dirty: false,
            r_prev: vec![FP::HALF; 256 * 8],
            r_ent: [FP::HALF; 128],
            r_hist: [FP::HALF; 256],
            run_u: vec![FP::HALF; 256 * 3],
            run_exp: [FP::HALF; 256],
            run_man: [FP::HALF; 256],
            o1_cnt: vec![0u8; 65536],
            o1_tot: [0u16; 256],
            m1_prev: vec![FP(16384); 256 * 4],
            m1_ent: [FP(16384); 64],
            m2_prev: vec![FP(12288); 256 * 4],
            m2_ent: [FP(12288); 64],
            bkt_ent: [FP::HALF; 64],
            bkt_pr: [FP::HALF; 64],
            bkt_pb: vec![FP::HALF; 256 * 8],
            man_pos: [FP::HALF; 256],
        }
    }

    fn reset(&mut self) {
        if !self.dirty {
            return;
        }
        self.r_prev.fill(FP::HALF);
        self.r_ent.fill(FP::HALF);
        self.r_hist.fill(FP::HALF);
        self.run_u.fill(FP::HALF);
        self.run_exp.fill(FP::HALF);
        self.run_man.fill(FP::HALF);
        self.o1_cnt.fill(0);
        self.o1_tot.fill(0);
        self.m1_prev.fill(FP(16384));
        self.m1_ent.fill(FP(16384));
        self.m2_prev.fill(FP(12288));
        self.m2_ent.fill(FP(12288));
        self.bkt_ent.fill(FP::HALF);
        self.bkt_pr.fill(FP::HALF);
        self.bkt_pb.fill(FP::HALF);
        self.man_pos.fill(FP::HALF);
        self.dirty = false;
    }

    #[inline(always)]
    fn o1_p12(&self, pv: usize, sym: usize) -> u32 {
        let tot = self.o1_tot[pv] as usize;
        if tot == 0 {
            return 1024;
        }
        let c = unsafe { *self.o1_cnt.get_unchecked((pv << 8) | sym) } as u64;
        let num = (c << 12) + 2048;
        let q = if tot < O1_INV.len() {
            ((num * unsafe { *O1_INV.get_unchecked(tot) }) >> 32) as u32
        } else {
            (num as u32) / (tot as u32 + 4)
        };
        q.clamp(1, 4095)
    }

    #[inline(always)]
    fn update_o1(&mut self, pv: usize, sym: usize) {
        let idx = (pv << 8) | sym;
        let c = unsafe { *self.o1_cnt.get_unchecked(idx) };
        if c >= 250 || self.o1_tot[pv] >= 1200 {
            let base = pv << 8;
            let mut sum = 0u16;
            for s in 0..256usize {
                let nv = unsafe { *self.o1_cnt.get_unchecked(base | s) } >> 1;
                unsafe { *self.o1_cnt.get_unchecked_mut(base | s) = nv };
                sum += nv as u16;
            }
            self.o1_tot[pv] = sum;
        }
        unsafe { *self.o1_cnt.get_unchecked_mut(idx) += 1 };
        self.o1_tot[pv] += 1;
    }

    #[inline(always)]
    fn code_run_len<C: BCoder>(
        &mut self,
        c: &mut C,
        prev: u8,
        actual_len: usize,
        max_r: usize,
    ) -> usize {
        if max_r <= 1 {
            return 1;
        }
        let pv = prev as usize;
        let base = pv * 3;
        for step in 0..3usize {
            let need = step + 2;
            if max_r < need {
                return step + 1;
            }
            let p = self.run_u[base + step].p12();
            let bit = c.code(p, (actual_len >= need) as u8);
            self.run_u[base + step].upd(bit, 4);
            if bit == 0 {
                return step + 1;
            }
        }

        let max_adj = max_r - 4;
        if max_adj == 0 {
            return 4;
        }
        let adj_in = actual_len.saturating_sub(4);
        let cls = byte_class(prev) & 15;
        let mut exp = 0usize;
        let mut lo = 0usize;
        while exp < 24 {
            let span = 1usize << exp;
            let hi = lo + span - 1;
            if hi >= max_adj {
                break;
            }
            let e_idx = (cls << 4) | exp.min(15);
            let bit = c.code(self.run_exp[e_idx].p12(), (adj_in > hi) as u8);
            self.run_exp[e_idx].upd(bit, 4);
            if bit == 0 {
                break;
            }
            lo = hi + 1;
            exp += 1;
        }
        let mut val = 0usize;
        if exp > 0 {
            let max_rem = max_adj - lo;
            for b in (0..exp).rev() {
                let cand = val | (1usize << b);
                if cand > max_rem {
                    continue;
                }
                let m_idx = (exp.min(15) << 4) | (b & 15);
                let bit = c.code(
                    self.run_man[m_idx].p12(),
                    ((adj_in.saturating_sub(lo) >> b) & 1) as u8,
                );
                self.run_man[m_idx].upd(bit, 5);
                if bit != 0 {
                    val = cand;
                }
            }
        }
        4 + lo + val
    }

    fn code_bwt_stream<C: BCoder>(
        &mut self,
        c: &mut C,
        alpha_mask: &[u8; 32],
        input: Option<&[u8]>,
        n: usize,
        out: &mut Vec<u8>,
    ) {
        self.dirty = true;
        let mut mtf = [0u8; 256];
        let mut k = 0usize;
        for s in 0..256usize {
            if (alpha_mask[s >> 3] & (1u8 << (s & 7))) != 0 {
                mtf[k] = s as u8;
                k += 1;
            }
        }
        if k == 0 || n == 0 {
            return;
        }
        if k == 1 {
            out.resize(n, mtf[0]);
            return;
        }
        if input.is_none() {
            out.clear();
            out.reserve(n);
        }

        let mut prev = mtf[0];
        let mut prev_rb = 0usize;
        let mut rank_ema_q8: u32 = 512;
        let mut fhist = 0usize;
        let mut idx = 0usize;

        while idx < n {
            let pv = prev as usize;
            let mut run_len = 0usize;

            if idx > 0 {
                let ent_b = ent_bkt8(rank_ema_q8);
                let ir0 = (pv << 3) | prev_rb;
                let ir1 = ((byte_class(prev) & 15) << 3) | ent_b;
                let ir2 = fhist & 255;
                let p_run =
                    ((self.r_prev[ir0].p12() * 2 + self.r_ent[ir1].p12() + self.r_hist[ir2].p12())
                        >> 2)
                        .clamp(1, 4095);
                let is_run_in = match input {
                    Some(d) => (unsafe { *d.get_unchecked(idx) } == prev) as u8,
                    None => 0,
                };
                let is_run = c.code(p_run, is_run_in);
                self.r_prev[ir0].upd(is_run, 4);
                self.r_ent[ir1].upd(is_run, 4);
                self.r_hist[ir2].upd(is_run, 4);
                fhist = (fhist << 1) | (is_run as usize);

                if is_run != 0 {
                    let max_r = n - idx;
                    let actual_r = if let Some(d) = input {
                        let mut l = 1usize;
                        while l < max_r && unsafe { *d.get_unchecked(idx + l) } == prev {
                            l += 1;
                        }
                        l
                    } else {
                        0
                    };
                    let l = self.code_run_len(c, prev, actual_r, max_r);
                    if input.is_none() {
                        out.resize(out.len() + l, prev);
                    }
                    let dec_steps = l.min(8);
                    for _ in 0..dec_steps {
                        rank_ema_q8 = (rank_ema_q8 * 15) >> 4;
                    }
                    run_len = l;
                    idx += l;
                    if idx >= n {
                        break;
                    }
                }
            }

            let run_eb = match run_len {
                0 => 0,
                1 => 1,
                2..=4 => 2,
                _ => 3,
            };
            let ent_b2 = ent_bkt8(rank_ema_q8);
            let sym_in = match input {
                Some(d) => unsafe { *d.get_unchecked(idx) },
                None => 0,
            };

            let rank = if idx == 0 {
                let mut lo = 0usize;
                let mut hi = k - 1;
                let target_r = if input.is_some() {
                    mtf[..k].iter().position(|&x| x == sym_in).unwrap()
                } else {
                    0
                };
                while lo < hi {
                    let mid = (lo + hi) >> 1;
                    let bit = c.code(2048, (target_r > mid) as u8);
                    if bit != 0 {
                        lo = mid + 1;
                    } else {
                        hi = mid;
                    }
                }
                lo
            } else if k == 2 {
                1
            } else {
                let cand1 = mtf[1];
                let ip = (pv << 2) | run_eb;
                let ie = (prev_rb << 3) | ent_b2;
                let p1 = ((self.m1_prev[ip].p12()
                    + self.m1_ent[ie].p12()
                    + self.o1_p12(pv, cand1 as usize) * 2)
                    >> 2)
                    .clamp(1, 4095);
                let is_m1 = c.code(p1, (sym_in == cand1) as u8);
                self.m1_prev[ip].upd(is_m1, 4);
                self.m1_ent[ie].upd(is_m1, 4);
                if is_m1 != 0 {
                    1
                } else if k == 3 {
                    2
                } else {
                    let cand2 = mtf[2];
                    let p2 = ((self.m2_prev[ip].p12()
                        + self.m2_ent[ie].p12()
                        + self.o1_p12(pv, cand2 as usize) * 2)
                        >> 2)
                        .clamp(1, 4095);
                    let is_m2 = c.code(p2, (sym_in == cand2) as u8);
                    self.m2_prev[ip].upd(is_m2, 4);
                    self.m2_ent[ie].upd(is_m2, 4);
                    if is_m2 != 0 {
                        2
                    } else if k == 4 {
                        3
                    } else {
                        let target_r = if input.is_some() {
                            find_mtf_rank_from3(&mtf, k, sym_in)
                        } else {
                            0
                        };
                        let mut bkt_id = 0usize;
                        while bkt_id < 7 && BWT_BUCKETS[bkt_id].1 < k - 1 {
                            let hi = BWT_BUCKETS[bkt_id].1;
                            let ibe = (ent_b2 << 3) | bkt_id;
                            let ibp = (prev_rb << 3) | bkt_id;
                            let ipb = (pv << 3) | bkt_id;
                            let pb = ((self.bkt_ent[ibe].p12() * 2
                                + self.bkt_pr[ibp].p12()
                                + self.bkt_pb[ipb].p12())
                                >> 2)
                                .clamp(1, 4095);
                            let go_hi = c.code(pb, (target_r > hi) as u8);
                            self.bkt_ent[ibe].upd(go_hi, 4);
                            self.bkt_pr[ibp].upd(go_hi, 4);
                            self.bkt_pb[ipb].upd(go_hi, 4);
                            if go_hi == 0 {
                                break;
                            }
                            bkt_id += 1;
                        }
                        let mut lo = BWT_BUCKETS[bkt_id].0;
                        let mut hi = BWT_BUCKETS[bkt_id].1.min(k - 1);
                        let mut node = 1usize;
                        while lo < hi {
                            let mid = (lo + hi) >> 1;
                            let ps = (bkt_id << 5) | (node & 31);
                            let bit = c.code(self.man_pos[ps].p12(), (target_r > mid) as u8);
                            self.man_pos[ps].upd(bit, 5);
                            if bit != 0 {
                                lo = mid + 1;
                                node = (node << 1) | 1;
                            } else {
                                hi = mid;
                                node <<= 1;
                            }
                        }
                        lo
                    }
                }
            };

            let b = mtf[rank];
            if input.is_none() {
                out.push(b);
            }
            if idx > 0 {
                self.update_o1(pv, b as usize);
            }
            if rank > 0 {
                if rank == 1 {
                    mtf[1] = mtf[0];
                    mtf[0] = b;
                } else if run_len == 0 && prev_rb >= 2 {
                    let old0 = mtf[0];
                    mtf.copy_within(2..rank, 3);
                    mtf[2] = old0;
                    mtf[0] = b;
                } else {
                    mtf.copy_within(0..rank, 1);
                    mtf[0] = b;
                }
            }
            rank_ema_q8 = ((rank_ema_q8 * 15) + ((rank as u32) << 8)) >> 4;
            prev_rb = rank_bkt8(rank);
            prev = b;
            idx += 1;
        }
    }
}

#[derive(Clone, Copy)]
struct DpNode {
    cost: u32,
    prev: u16,
    mlen: u16,
    off: u32,
    rep_idx: i8,
    rep0: u32,
    rep1: u32,
    rep2: u32,
}

impl DpNode {
    const INF: Self = Self {
        cost: u32::MAX / 2,
        prev: 0,
        mlen: 0,
        off: 0,
        rep_idx: -1,
        rep0: 1,
        rep1: 4,
        rep2: 8,
    };
}

pub struct VelZipEngine {
    ht4: Vec<[u32; 12]>,
    gen4: Vec<u8>,
    ht3: Vec<[u32; 4]>,
    gen3: Vec<u8>,
    cur_gen: u8,

    bwt_scratch: BwtScratch,
    bwt_buf: Vec<u8>,
    bwt_model: FastBwtModel,

    dp: Vec<DpNode>,
    raw_lits: Vec<u8>,
    sub_lits: Vec<u8>,
    lit_pos_mod4: Vec<u8>,
    lit_prev_byte: Vec<u8>,
    lit_is_lam: Vec<u8>,
    ll_codes: Vec<u8>,
    ml_codes: Vec<u8>,
    off_codes: Vec<u8>,
    align_codes: Vec<u8>,
    len_extra: Vec<u8>,
}

impl VelZipEngine {
    pub fn new(_seed: u32) -> Self {
        Self {
            ht4: vec![[0u32; 12]; HT4_SIZE],
            gen4: vec![0u8; HT4_SIZE],
            ht3: vec![[0u32; 4]; HT3_SIZE],
            gen3: vec![0u8; HT3_SIZE],
            cur_gen: 1,
            bwt_scratch: BwtScratch::new(),
            bwt_buf: Vec::new(),
            bwt_model: FastBwtModel::new(),
            dp: vec![DpNode::INF; DP_CHUNK + 1],
            raw_lits: Vec::with_capacity(262_144),
            sub_lits: Vec::with_capacity(262_144),
            lit_pos_mod4: Vec::with_capacity(262_144),
            lit_prev_byte: Vec::with_capacity(262_144),
            lit_is_lam: Vec::with_capacity(262_144),
            ll_codes: Vec::with_capacity(65_536),
            ml_codes: Vec::with_capacity(65_536),
            off_codes: Vec::with_capacity(65_536),
            align_codes: Vec::with_capacity(65_536),
            len_extra: Vec::with_capacity(8_192),
        }
    }

    #[inline]
    pub fn reset(&mut self, _seed: u32) {
        if self.cur_gen < 255 {
            self.cur_gen += 1;
        } else {
            self.gen4.fill(0);
            self.gen3.fill(0);
            self.cur_gen = 1;
        }
        self.bwt_model.reset();
    }

    #[inline(always)]
    fn ht4_get(&self, h: usize) -> [u32; 12] {
        if unsafe { *self.gen4.get_unchecked(h) } == self.cur_gen {
            unsafe { *self.ht4.get_unchecked(h) }
        } else {
            [0; 12]
        }
    }

    #[inline(always)]
    fn ht4_put(&mut self, h: usize, pos1: u32) {
        let g = unsafe { self.gen4.get_unchecked_mut(h) };
        let s = unsafe { self.ht4.get_unchecked_mut(h) };
        if *g != self.cur_gen {
            *g = self.cur_gen;
            *s = [pos1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        } else {
            s.copy_within(0..11, 1);
            s[0] = pos1;
        }
    }

    #[inline(always)]
    fn ht3_get(&self, h: usize) -> [u32; 4] {
        if unsafe { *self.gen3.get_unchecked(h) } == self.cur_gen {
            unsafe { *self.ht3.get_unchecked(h) }
        } else {
            [0; 4]
        }
    }

    #[inline(always)]
    fn ht3_put(&mut self, h: usize, pos1: u32) {
        let g = unsafe { self.gen3.get_unchecked_mut(h) };
        let s = unsafe { self.ht3.get_unchecked_mut(h) };
        if *g != self.cur_gen {
            *g = self.cur_gen;
            *s = [pos1, 0, 0, 0];
        } else {
            s[3] = s[2];
            s[2] = s[1];
            s[1] = s[0];
            s[0] = pos1;
        }
    }

    fn choose_route(&self, data: &[u8], transform_id: u8) -> u8 {
        let n = data.len();
        if n < 2048 {
            return SUB_LZ_APEX;
        }

        match transform_id {
            TRANSFORM_CSV_COL
            | TRANSFORM_JSON_COL
            | TRANSFORM_JSON_V2
            | TRANSFORM_XML_STRUCT
            | TRANSFORM_LOG_TMPL
            | TRANSFORM_WRT_LITE
            | TRANSFORM_UTF8_ALIAS
            | TRANSFORM_DELTA_STRIDE => return SUB_BWT_APEX,
            TRANSFORM_BCJ_X86 | TRANSFORM_BCJ_ARM64 => return SUB_LZ_APEX,
            _ => {}
        }

        let seg = (n / 4).min(2048);
        let offs = [0usize, n / 4, n / 2, (n * 3) / 4];
        let mut cnt = [0u32; 256];
        let mut ascii = 0usize;
        let mut runs = 0usize;
        let mut total_s = 0usize;

        let mut mini_ht = [0u32; 2048];
        let mut hits = 0usize;
        let mut probes = 0usize;

        for &base in &offs {
            let end = (base + seg).min(n);
            let sl = &data[base..end];
            if sl.len() < 8 {
                continue;
            }
            let mut prev = sl[0];
            for (idx, &b) in sl.iter().enumerate() {
                cnt[b as usize] += 1;
                if b == b'\n' || b == b'\r' || b == b'\t' || (32..=126).contains(&b) {
                    ascii += 1;
                }
                if idx > 0 && b == prev {
                    runs += 1;
                }
                prev = b;
            }
            total_s += sl.len();

            let p_end = end.saturating_sub(4);
            let mut i = base;
            while i < p_end {
                let v = read_u32_le(data, i);
                let h = ((v.wrapping_mul(0x9E37_79B1)) >> 21) as usize;
                let prev_p = mini_ht[h] as usize;
                mini_ht[h] = (i + 1) as u32;
                probes += 1;
                if prev_p > 0 && read_u32_le(data, prev_p - 1) == v {
                    hits += 1;
                    i += 4;
                    continue;
                }
                i += 2;
            }
        }

        let mut unique = 0usize;
        for &c in &cnt {
            if c > 0 {
                unique += 1;
            }
        }
        let h0_q8 = hist_cost_q8(&cnt, total_s as u32) / (total_s.max(1) as u64);
        let run_pct = (runs * 100) / total_s.max(1);
        let hit_pct = (hits * 100) / probes.max(1);

        if transform_id == TRANSFORM_STRUCT_SHUFFLE {
            return if run_pct >= 6 || h0_q8 < 1650 {
                SUB_BWT_APEX
            } else {
                SUB_O1_RANS
            };
        }

        if ascii * 10 >= total_s * 6 || unique <= 150 || run_pct >= 14 || h0_q8 < 1350 {
            return SUB_BWT_APEX;
        }

        if hit_pct >= 14 {
            return SUB_LZ_APEX;
        }

        if run_pct < 6 && unique >= 180 && hit_pct < 10 {
            return SUB_O1_RANS;
        }
        if h0_q8 < 1740 || run_pct >= 9 {
            return SUB_BWT_APEX;
        }
        SUB_LZ_APEX
    }

    fn encode_o1_rans(&self, data: &[u8]) -> Vec<u8> {
        let n = data.len();

        let mut h0 = [0u32; 256];

        let mut h_o1 = [[0u32; 256]; 16];
        let mut t_o1 = [0u32; 16];

        let mut h_s4 = [[0u32; 256]; 4];
        let mut t_s4 = [0u32; 4];

        let mut prev = 0u8;
        for (i, &b) in data.iter().enumerate() {
            h0[b as usize] += 1;
            let rc = (prev >> 4) as usize;
            h_o1[rc][b as usize] += 1;
            t_o1[rc] += 1;
            let s4 = i & 3;
            h_s4[s4][b as usize] += 1;
            t_s4[s4] += 1;
            prev = b;
        }

        let cost_o0 = hist_cost_q8(&h0, n as u32) >> 8;
        let (n_o1, map_o1, cost_o1) = cluster_16_fast(&h_o1, &t_o1, 8);
        let cost_s4: u64 = (0..4)
            .map(|c| hist_cost_q8(&h_s4[c], t_s4[c]) >> 8)
            .sum::<u64>()
            + 3 * 900;

        let mut out = Vec::with_capacity(n / 2 + 128);
        out.push(SUB_O1_RANS);

        if cost_s4 < cost_o0.min(cost_o1) && cost_s4 * 100 < cost_o0 * 98 {
            out.push(2u8);
            let mut planes = [
                Vec::with_capacity(n / 4 + 1),
                Vec::with_capacity(n / 4 + 1),
                Vec::with_capacity(n / 4 + 1),
                Vec::with_capacity(n / 4 + 1),
            ];
            for (i, &b) in data.iter().enumerate() {
                planes[i & 3].push(b);
            }
            for c in 0..4 {
                encode_rans12_o0(&planes[c], &mut out);
            }
        } else if n_o1 > 1 && cost_o1 * 100 < cost_o0 * 98 {
            out.push(1u8);
            out.push(n_o1 as u8);
            for i in 0..8 {
                out.push((map_o1[2 * i] & 0x0F) | ((map_o1[2 * i + 1] & 0x0F) << 4));
            }
            let mut buckets: Vec<Vec<u8>> = (0..n_o1)
                .map(|_| Vec::with_capacity(n / n_o1 + 64))
                .collect();
            let mut pr = 0u8;
            for &b in data {
                let ci = map_o1[(pr >> 4) as usize] as usize;
                buckets[ci].push(b);
                pr = b;
            }
            for bk in &buckets {
                out.extend_from_slice(&(bk.len() as u32).to_le_bytes());
            }
            for bk in &buckets {
                encode_rans12_o0(bk, &mut out);
            }
        } else {
            out.push(0u8);
            encode_rans12_o0(data, &mut out);
        }
        out
    }

    fn decode_o1_rans(&self, payload: &[u8], out_len: usize) -> Result<Vec<u8>, String> {
        if payload.len() < 2 {
            return Err("Truncated velzip O1-rANS".into());
        }
        let kind = payload[1];
        let mut pos = 2usize;
        match kind {
            0 => {
                let mut out = Vec::new();
                decode_rans12_o0(payload, &mut pos, out_len, &mut out)?;
                Ok(out)
            }
            2 => {
                let mut planes: [Vec<u8>; 4] = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
                for c in 0..4 {
                    let plen = (out_len + (3 - c)) / 4;
                    decode_rans12_o0(payload, &mut pos, plen, &mut planes[c])?;
                }
                let mut out = vec![0u8; out_len];
                for i in 0..out_len {
                    out[i] = planes[i & 3][i >> 2];
                }
                Ok(out)
            }
            1 => {
                if payload.len() < pos + 9 {
                    return Err("Truncated velzip O1-rANS map".into());
                }
                let n_c = payload[pos] as usize;
                pos += 1;
                if n_c == 0 || n_c > 8 {
                    return Err("Invalid velzip O1-rANS n_c".into());
                }
                let mut map_o1 = [0u8; 16];
                for i in 0..8 {
                    let pk = payload[pos + i];
                    map_o1[2 * i] = (pk & 0x0F).min((n_c - 1) as u8);
                    map_o1[2 * i + 1] = ((pk >> 4) & 0x0F).min((n_c - 1) as u8);
                }
                pos += 8;
                if payload.len() < pos + n_c * 4 {
                    return Err("Truncated velzip O1-rANS bucket lens".into());
                }
                let mut blens = Vec::with_capacity(n_c);
                for _ in 0..n_c {
                    blens.push(
                        u32::from_le_bytes(payload[pos..pos + 4].try_into().unwrap()) as usize,
                    );
                    pos += 4;
                }
                let mut buckets: Vec<Vec<u8>> = Vec::with_capacity(n_c);
                for &bl in &blens {
                    let mut bk = Vec::new();
                    decode_rans12_o0(payload, &mut pos, bl, &mut bk)?;
                    buckets.push(bk);
                }
                let mut bpos = [0usize; 8];
                let mut out = Vec::with_capacity(out_len);
                let mut pr = 0u8;
                for _ in 0..out_len {
                    let ci = map_o1[(pr >> 4) as usize] as usize;
                    let bp = bpos[ci];
                    if bp >= buckets[ci].len() {
                        return Err("velzip O1-rANS bucket underflow".into());
                    }
                    let b = unsafe { *buckets[ci].get_unchecked(bp) };
                    bpos[ci] = bp + 1;
                    out.push(b);
                    pr = b;
                }
                Ok(out)
            }
            other => Err(format!("Unknown velzip O1-rANS kind {}", other)),
        }
    }

    fn encode_bwt_apex(&mut self, data: &[u8]) -> Vec<u8> {
        let mut scratch = std::mem::take(&mut self.bwt_scratch);
        let lzp_opt = if data.len() >= 4096 {
            lzp8_encode(data, &mut scratch).filter(|(_, buf)| buf.len() * 100 <= data.len() * 90)
        } else {
            None
        };
        let (use_lzp, lzp_esc, src): (bool, u8, &[u8]) = match &lzp_opt {
            Some((esc, buf)) => (true, *esc, buf.as_slice()),
            None => (false, 0, data),
        };

        let mut bwt = std::mem::take(&mut self.bwt_buf);
        let (primary, counts, ckpts) = bwt_forward_ckpt(src, &mut scratch, &mut bwt);
        self.bwt_scratch = scratch;

        let mut alpha_mask = [0u8; 32];
        for s in 0..256usize {
            if counts[s] > 0 {
                alpha_mask[s >> 3] |= 1u8 << (s & 7);
            }
        }

        let mut out = Vec::with_capacity(src.len() / 2 + 128);
        if use_lzp {
            out.push(SUB_BWT_LZP);
            out.push(lzp_esc);
            out.extend_from_slice(&(src.len() as u32).to_le_bytes());
        } else {
            out.push(SUB_BWT_APEX);
        }
        out.extend_from_slice(&primary.to_le_bytes());
        for &c in &ckpts {
            out.extend_from_slice(&c.to_le_bytes());
        }
        out.extend_from_slice(&alpha_mask);

        self.bwt_model.reset();
        let mut enc = BEnc(BinaryRangeEncoder64::with_capacity(bwt.len() / 3 + 64));
        let mut sink = Vec::new();
        self.bwt_model
            .code_bwt_stream(&mut enc, &alpha_mask, Some(&bwt), bwt.len(), &mut sink);
        self.bwt_buf = bwt;
        let body = enc.0.finish();
        out.extend_from_slice(&body);
        out
    }

    fn decode_bwt_apex_raw(
        &mut self,
        body_with_hdr: &[u8],
        out_len: usize,
    ) -> Result<Vec<u8>, String> {
        if body_with_hdr.len() < 64 {
            return Err("Truncated velzip BWT-APEX header".into());
        }
        let primary = u32::from_le_bytes(body_with_hdr[0..4].try_into().unwrap());
        let mut ckpts = [0u32; 7];
        for k in 0..7 {
            let o = 4 + k * 4;
            ckpts[k] = u32::from_le_bytes(body_with_hdr[o..o + 4].try_into().unwrap());
        }
        let mut alpha_mask = [0u8; 32];
        alpha_mask.copy_from_slice(&body_with_hdr[32..64]);

        self.bwt_model.reset();
        let mut dec = BDec(BinaryRangeDecoder64::new(&body_with_hdr[64..]));
        let mut bwt = std::mem::take(&mut self.bwt_buf);
        bwt.clear();
        self.bwt_model
            .code_bwt_stream(&mut dec, &alpha_mask, None, out_len, &mut bwt);

        let mut scratch = std::mem::take(&mut self.bwt_scratch);
        let mut out = Vec::new();
        let res = bwt_inverse_8way(&bwt, primary, &ckpts, &mut scratch, &mut out);
        self.bwt_scratch = scratch;
        self.bwt_buf = bwt;
        res?;
        Ok(out)
    }

    fn decode_bwt_apex(&mut self, payload: &[u8], out_len: usize) -> Result<Vec<u8>, String> {
        if payload.len() < 65 {
            return Err("Truncated velzip BWT-APEX header".into());
        }
        self.decode_bwt_apex_raw(&payload[1..], out_len)
    }

    fn decode_bwt_lzp(&mut self, payload: &[u8], out_len: usize) -> Result<Vec<u8>, String> {
        if payload.len() < 70 {
            return Err("Truncated velzip BWT-LZP header".into());
        }
        let esc = payload[1];
        let lzp_len = u32::from_le_bytes(payload[2..6].try_into().unwrap()) as usize;
        if lzp_len > out_len.saturating_add(64 * 1024) || lzp_len > 64 * 1024 * 1024 {
            return Err("Invalid velzip BWT-LZP length".into());
        }
        let lzp = self.decode_bwt_apex_raw(&payload[6..], lzp_len)?;
        let mut scratch = std::mem::take(&mut self.bwt_scratch);
        let mut out = Vec::with_capacity(out_len.min(64 * 1024 * 1024));
        let res = lzp8_decode(&lzp, esc, out_len, &mut scratch, &mut out);
        self.bwt_scratch = scratch;
        res?;
        Ok(out)
    }

    fn encode_lz_apex(&mut self, data: &[u8]) -> Vec<u8> {
        let n = data.len();
        self.raw_lits.clear();
        self.sub_lits.clear();
        self.lit_pos_mod4.clear();
        self.lit_prev_byte.clear();
        self.lit_is_lam.clear();
        self.ll_codes.clear();
        self.ml_codes.clear();
        self.off_codes.clear();
        self.align_codes.clear();
        self.len_extra.clear();

        let mut off_bits = FwdBitsW::with_capacity(n / 8);

        let mut sample_h = [0u32; 256];
        let sn = n.min(4096);
        for &b in &data[..sn] {
            sample_h[b as usize] += 1;
        }
        let lit_cost_q4 =
            ((hist_cost_q8(&sample_h, sn as u32) / (sn.max(1) as u64)) >> 4).clamp(40, 128) as u32;

        #[inline(always)]
        fn match_cost_q4(ml: usize, off: usize, rep_idx: i32) -> u32 {
            let ml_c = if ml < 16 {
                48u32
            } else if ml < 64 {
                64
            } else {
                96
            };
            let off_c = if rep_idx >= 0 {
                (2 + rep_idx as u32) << 4
            } else {
                let (_, _, nb) = encode_off_slot(off);
                let align_save = if (off & 3) == 0 { 16 } else { 0 };
                ((5 + nb) << 4).saturating_sub(align_save)
            };
            ml_c + off_c
        }

        let mut rep = [1usize, 4, 8];
        let mut pos = 0usize;
        let mut anchor = 0usize;
        let mut after_match = false;
        let limit = n.saturating_sub(8);

        #[inline(always)]
        #[allow(clippy::too_many_arguments)]
        fn push_lit(
            data: &[u8],
            p: usize,
            rep0: usize,
            is_lam: bool,
            raw_lits: &mut Vec<u8>,
            sub_lits: &mut Vec<u8>,
            lit_pos_mod4: &mut Vec<u8>,
            lit_prev_byte: &mut Vec<u8>,
            lit_is_lam: &mut Vec<u8>,
        ) {
            let b = unsafe { *data.get_unchecked(p) };
            let mb = if rep0 <= p {
                unsafe { *data.get_unchecked(p - rep0) }
            } else {
                0
            };
            let prev = if p > 0 {
                unsafe { *data.get_unchecked(p - 1) }
            } else {
                0
            };
            raw_lits.push(b);
            sub_lits.push(b.wrapping_sub(mb));
            lit_pos_mod4.push((p & 3) as u8);
            lit_prev_byte.push(prev);
            lit_is_lam.push(is_lam as u8);
        }

        let mut dp = std::mem::take(&mut self.dp);
        let mut seq_tmp: Vec<(usize, usize, usize, i8)> = Vec::with_capacity(512);

        while pos < limit {
            let chunk_end = (pos + DP_CHUNK).min(limit);
            let clen = chunk_end - pos;

            let v0 = read_u32_le(data, pos);
            let h4_0 = hash4(v0);
            let c4_0 = self.ht4_get(h4_0);
            let mut fast_ml = 0usize;
            let mut fast_off = 0usize;
            let mut fast_rep = -1i8;
            let max_l0 = n - pos;
            for r in 0..3 {
                let ro = rep[r];
                if ro <= pos && read_u32_le(data, pos - ro) == v0 {
                    let ml = extend_swar(data, pos - ro, pos, 4, max_l0);
                    if ml > fast_ml {
                        fast_ml = ml;
                        fast_off = ro;
                        fast_rep = r as i8;
                    }
                }
            }
            if fast_ml < 48 {
                for &p1 in &c4_0 {
                    if p1 == 0 {
                        break;
                    }
                    let cand = (p1 as usize) - 1;
                    if cand < pos && read_u32_le(data, cand) == v0 {
                        let ml = extend_swar(data, cand, pos, 4, max_l0);
                        if ml > fast_ml {
                            fast_ml = ml;
                            fast_off = pos - cand;
                            fast_rep = -1;
                        }
                    }
                }
            }
            if fast_ml >= 48 {
                let ll = pos - anchor;
                for lp in anchor..pos {
                    push_lit(
                        data,
                        lp,
                        rep[0],
                        after_match && lp == anchor,
                        &mut self.raw_lits,
                        &mut self.sub_lits,
                        &mut self.lit_pos_mod4,
                        &mut self.lit_prev_byte,
                        &mut self.lit_is_lam,
                    );
                }
                if ll < 31 {
                    self.ll_codes.push(ll as u8);
                } else {
                    self.ll_codes.push(31);
                    write_varint(&mut self.len_extra, ll - 31);
                }
                let ml_adj = fast_ml - 2;
                if ml_adj < 63 {
                    self.ml_codes.push(ml_adj as u8);
                } else {
                    self.ml_codes.push(63);
                    write_varint(&mut self.len_extra, ml_adj - 63);
                }
                if fast_rep >= 0 {
                    let r = fast_rep as usize;
                    self.off_codes.push(r as u8);
                    if r == 1 {
                        rep.swap(0, 1);
                    } else if r == 2 {
                        let t = rep[2];
                        rep[2] = rep[1];
                        rep[1] = rep[0];
                        rep[0] = t;
                    }
                } else {
                    let (slot, extra, nb) = encode_off_slot(fast_off);
                    self.off_codes.push(slot);
                    if fast_off >= 16 && nb >= 4 {
                        self.align_codes.push((extra & 15) as u8);
                        if nb > 4 {
                            off_bits.push(extra >> 4, nb - 4);
                        }
                    } else if nb > 0 {
                        off_bits.push(extra, nb);
                    }
                    rep[2] = rep[1];
                    rep[1] = rep[0];
                    rep[0] = fast_off;
                }

                let end = pos + fast_ml;
                let step = if fast_ml <= 96 { 2 } else { 4 };
                let mut ip = pos;
                while ip < end && ip < limit {
                    let vp = read_u32_le(data, ip);
                    self.ht4_put(hash4(vp), (ip + 1) as u32);
                    ip += step;
                }
                anchor = end;
                pos = end;
                after_match = true;
                continue;
            }

            for k in 0..=clen {
                dp[k].cost = u32::MAX / 2;
            }
            dp[0] = DpNode {
                cost: 0,
                prev: 0,
                mlen: 0,
                off: 0,
                rep_idx: -1,
                rep0: rep[0] as u32,
                rep1: rep[1] as u32,
                rep2: rep[2] as u32,
            };

            let mut cur_end = clen;
            for rel in 0..clen {
                let cur = dp[rel];
                if cur.cost >= u32::MAX / 4 {
                    continue;
                }
                let p = pos + rel;
                let v = read_u32_le(data, p);
                let h4 = hash4(v);
                let h3 = hash3(v);
                let c4 = self.ht4_get(h4);
                let c3 = self.ht3_get(h3);
                self.ht4_put(h4, (p + 1) as u32);
                self.ht3_put(h3, (p + 1) as u32);

                let lit_c = cur.cost + lit_cost_q4;
                if lit_c < dp[rel + 1].cost {
                    dp[rel + 1] = DpNode {
                        cost: lit_c,
                        prev: rel as u16,
                        mlen: 0,
                        off: 0,
                        rep_idx: -1,
                        rep0: cur.rep0,
                        rep1: cur.rep1,
                        rep2: cur.rep2,
                    };
                }

                let max_l = (clen - rel).min(256);
                if max_l < 2 {
                    continue;
                }

                let reps = [cur.rep0 as usize, cur.rep1 as usize, cur.rep2 as usize];
                let mut best_rep_ml = 0usize;
                for r in 0..3 {
                    let ro = reps[r];
                    if ro > p {
                        continue;
                    }
                    let src_p = p - ro;
                    let min_m = if r == 0 { 2 } else { 3 };
                    if max_l < min_m {
                        continue;
                    }
                    if unsafe {
                        *data.get_unchecked(src_p) == *data.get_unchecked(p)
                            && *data.get_unchecked(src_p + 1) == *data.get_unchecked(p + 1)
                            && (min_m == 2
                                || *data.get_unchecked(src_p + 2) == *data.get_unchecked(p + 2))
                    } {
                        let ml = extend_swar(data, src_p, p, min_m, max_l);
                        let (nr0, nr1, nr2) = match r {
                            0 => (cur.rep0, cur.rep1, cur.rep2),
                            1 => (cur.rep1, cur.rep0, cur.rep2),
                            _ => (cur.rep2, cur.rep0, cur.rep1),
                        };
                        let mc = cur.cost + match_cost_q4(ml, ro, r as i32);
                        if mc < dp[rel + ml].cost {
                            dp[rel + ml] = DpNode {
                                cost: mc,
                                prev: rel as u16,
                                mlen: ml as u16,
                                off: ro as u32,
                                rep_idx: r as i8,
                                rep0: nr0,
                                rep1: nr1,
                                rep2: nr2,
                            };
                        }
                        if ml > best_rep_ml {
                            best_rep_ml = ml;
                        }
                    }
                }
                if best_rep_ml >= 48 {
                    cur_end = rel + best_rep_ml;
                    break;
                }

                let mut best_ml = best_rep_ml.max(3);
                if max_l >= 4 {
                    for &p1 in &c4 {
                        if p1 == 0 {
                            break;
                        }
                        let cand = (p1 as usize) - 1;
                        if cand < p && read_u32_le(data, cand) == v {
                            let ml = extend_swar(data, cand, p, 4, max_l);
                            if ml > best_ml {
                                best_ml = ml;
                                let off = p - cand;
                                let mc = cur.cost + match_cost_q4(ml, off, -1);
                                if mc < dp[rel + ml].cost {
                                    dp[rel + ml] = DpNode {
                                        cost: mc,
                                        prev: rel as u16,
                                        mlen: ml as u16,
                                        off: off as u32,
                                        rep_idx: -1,
                                        rep0: off as u32,
                                        rep1: cur.rep0,
                                        rep2: cur.rep1,
                                    };
                                }
                                if ml >= 48 {
                                    break;
                                }
                            }
                        }
                    }
                }
                if best_ml >= 48 {
                    cur_end = rel + best_ml;
                    break;
                }

                if best_ml < 4 && max_l >= 3 {
                    let v3 = v & 0x00FF_FFFF;
                    for &p1 in &c3 {
                        if p1 == 0 {
                            break;
                        }
                        let cand = (p1 as usize) - 1;
                        if cand < p {
                            let off = p - cand;
                            if off <= MAX_SHORT3_DIST
                                && (read_u32_le(data, cand) & 0x00FF_FFFF) == v3
                            {
                                let ml = extend_swar(data, cand, p, 3, max_l);
                                let mc = cur.cost + match_cost_q4(ml, off, -1);
                                if mc < dp[rel + ml].cost {
                                    dp[rel + ml] = DpNode {
                                        cost: mc,
                                        prev: rel as u16,
                                        mlen: ml as u16,
                                        off: off as u32,
                                        rep_idx: -1,
                                        rep0: off as u32,
                                        rep1: cur.rep0,
                                        rep2: cur.rep1,
                                    };
                                }
                                break;
                            }
                        }
                    }
                }
            }

            seq_tmp.clear();
            let mut cur_r = cur_end;
            while cur_r > 0 {
                let nd = dp[cur_r];
                if nd.mlen > 0 {
                    seq_tmp.push((
                        pos + nd.prev as usize,
                        nd.mlen as usize,
                        nd.off as usize,
                        nd.rep_idx,
                    ));
                }
                cur_r = nd.prev as usize;
            }
            seq_tmp.reverse();

            for &(m_start, mlen, off, ridx) in &seq_tmp {
                let ll = m_start - anchor;
                for lp in anchor..m_start {
                    push_lit(
                        data,
                        lp,
                        rep[0],
                        after_match && lp == anchor,
                        &mut self.raw_lits,
                        &mut self.sub_lits,
                        &mut self.lit_pos_mod4,
                        &mut self.lit_prev_byte,
                        &mut self.lit_is_lam,
                    );
                }
                if ll < 31 {
                    self.ll_codes.push(ll as u8);
                } else {
                    self.ll_codes.push(31);
                    write_varint(&mut self.len_extra, ll - 31);
                }
                let ml_adj = mlen - 2;
                if ml_adj < 63 {
                    self.ml_codes.push(ml_adj as u8);
                } else {
                    self.ml_codes.push(63);
                    write_varint(&mut self.len_extra, ml_adj - 63);
                }
                if ridx >= 0 {
                    let r = ridx as usize;
                    self.off_codes.push(r as u8);
                    if r == 1 {
                        rep.swap(0, 1);
                    } else if r == 2 {
                        let t = rep[2];
                        rep[2] = rep[1];
                        rep[1] = rep[0];
                        rep[0] = t;
                    }
                } else {
                    let (slot, extra, nb) = encode_off_slot(off);
                    self.off_codes.push(slot);
                    if off >= 16 && nb >= 4 {
                        self.align_codes.push((extra & 15) as u8);
                        if nb > 4 {
                            off_bits.push(extra >> 4, nb - 4);
                        }
                    } else if nb > 0 {
                        off_bits.push(extra, nb);
                    }
                    rep[2] = rep[1];
                    rep[1] = rep[0];
                    rep[0] = off;
                }
                anchor = m_start + mlen;
                after_match = true;
            }
            pos += cur_end;
        }
        self.dp = dp;

        for lp in anchor..n {
            push_lit(
                data,
                lp,
                rep[0],
                after_match && lp == anchor,
                &mut self.raw_lits,
                &mut self.sub_lits,
                &mut self.lit_pos_mod4,
                &mut self.lit_prev_byte,
                &mut self.lit_is_lam,
            );
        }

        let n_lits = self.raw_lits.len();
        let mut h_raw = [0u32; 256];
        let mut h_sub = [0u32; 256];
        let mut h_lam = [[0u32; 256]; 2];
        let mut t_lam = [0u32; 2];
        let mut h_s4 = [[0u32; 256]; 4];
        let mut t_s4 = [0u32; 4];
        let mut h_o1 = [[0u32; 256]; 16];
        let mut h_o1_sub = [[0u32; 256]; 16];
        let mut t_o1 = [0u32; 16];

        for k in 0..n_lits {
            let r = unsafe { *self.raw_lits.get_unchecked(k) } as usize;
            let s = unsafe { *self.sub_lits.get_unchecked(k) } as usize;
            let m4 = unsafe { *self.lit_pos_mod4.get_unchecked(k) } as usize;
            let pr = unsafe { *self.lit_prev_byte.get_unchecked(k) } as usize;
            let lam = unsafe { *self.lit_is_lam.get_unchecked(k) } as usize;
            h_raw[r] += 1;
            h_sub[s] += 1;
            if lam != 0 {
                h_lam[0][s] += 1;
                t_lam[0] += 1;
            } else {
                h_lam[1][r] += 1;
                t_lam[1] += 1;
            }
            h_s4[m4][s] += 1;
            t_s4[m4] += 1;
            h_o1[pr >> 4][r] += 1;
            h_o1_sub[pr >> 4][s] += 1;
            t_o1[pr >> 4] += 1;
        }

        let c_raw = hist_cost_q8(&h_raw, n_lits as u32) >> 8;
        let c_sub = hist_cost_q8(&h_sub, n_lits as u32) >> 8;
        let c_lam = (hist_cost_q8(&h_lam[0], t_lam[0]) >> 8)
            + (hist_cost_q8(&h_lam[1], t_lam[1]) >> 8)
            + 900;
        let c_s4: u64 = (0..4)
            .map(|c| hist_cost_q8(&h_s4[c], t_s4[c]) >> 8)
            .sum::<u64>()
            + 3 * 900;
        let (n_o1, map_o1, c_o1) = if n_lits >= 2048 {
            cluster_16_fast(&h_o1, &t_o1, 8)
        } else {
            (1, [0u8; 16], u64::MAX)
        };
        let (n_o1s, map_o1s, c_o1s) = if n_lits >= 2048 {
            cluster_16_fast(&h_o1_sub, &t_o1, 8)
        } else {
            (1, [0u8; 16], u64::MAX)
        };

        let mut best_mode = LIT_MODE_RAW;
        let mut best_c = c_raw;
        if c_sub < best_c {
            best_c = c_sub;
            best_mode = LIT_MODE_SUB_REP0;
        }
        if c_lam < best_c && t_lam[0] > 0 && t_lam[1] > 0 {
            best_c = c_lam;
            best_mode = LIT_MODE_LAM_SUB;
        }
        if c_s4 < best_c && n_lits >= 1024 {
            best_c = c_s4;
            best_mode = LIT_MODE_SUB_AND4;
        }
        if n_o1 > 1 && c_o1 < best_c {
            best_c = c_o1;
            best_mode = LIT_MODE_O1_TRUE;
        }
        if n_o1s > 1 && c_o1s < best_c {
            best_mode = LIT_MODE_O1_SUB;
        }

        let n_seq = self.ll_codes.len();
        let n_align = self.align_codes.len();
        let off_ex = off_bits.finish();

        let mut out = Vec::with_capacity(n / 2 + 256);
        out.push(SUB_LZ_APEX);
        out.push(best_mode);
        out.extend_from_slice(&(n_seq as u32).to_le_bytes());
        out.extend_from_slice(&(n_lits as u32).to_le_bytes());
        out.extend_from_slice(&(n_align as u32).to_le_bytes());
        out.extend_from_slice(&(self.len_extra.len() as u32).to_le_bytes());
        out.extend_from_slice(&(off_ex.len() as u32).to_le_bytes());

        match best_mode {
            LIT_MODE_RAW => encode_rans12_o0(&self.raw_lits, &mut out),
            LIT_MODE_SUB_REP0 => encode_rans12_o0(&self.sub_lits, &mut out),
            LIT_MODE_LAM_SUB => {
                let mut lam_s = Vec::with_capacity(t_lam[0] as usize);
                let mut rest_r = Vec::with_capacity(t_lam[1] as usize);
                for k in 0..n_lits {
                    if self.lit_is_lam[k] != 0 {
                        lam_s.push(self.sub_lits[k]);
                    } else {
                        rest_r.push(self.raw_lits[k]);
                    }
                }
                out.extend_from_slice(&(lam_s.len() as u32).to_le_bytes());
                encode_rans12_o0(&lam_s, &mut out);
                encode_rans12_o0(&rest_r, &mut out);
            }
            LIT_MODE_SUB_AND4 => {
                let mut p4 = [
                    Vec::with_capacity(t_s4[0] as usize),
                    Vec::with_capacity(t_s4[1] as usize),
                    Vec::with_capacity(t_s4[2] as usize),
                    Vec::with_capacity(t_s4[3] as usize),
                ];
                for k in 0..n_lits {
                    p4[self.lit_pos_mod4[k] as usize].push(self.sub_lits[k]);
                }
                for c in 0..4 {
                    out.extend_from_slice(&(p4[c].len() as u32).to_le_bytes());
                }
                for c in 0..4 {
                    encode_rans12_o0(&p4[c], &mut out);
                }
            }
            LIT_MODE_O1_TRUE | LIT_MODE_O1_SUB => {
                let (nc, mp, src_arr) = if best_mode == LIT_MODE_O1_SUB {
                    (n_o1s, &map_o1s, &self.sub_lits)
                } else {
                    (n_o1, &map_o1, &self.raw_lits)
                };
                out.push(nc as u8);
                for i in 0..8 {
                    out.push((mp[2 * i] & 0x0F) | ((mp[2 * i + 1] & 0x0F) << 4));
                }
                let mut bks: Vec<Vec<u8>> = (0..nc)
                    .map(|_| Vec::with_capacity(n_lits / nc + 64))
                    .collect();
                for k in 0..n_lits {
                    let ci = mp[(self.lit_prev_byte[k] >> 4) as usize] as usize;
                    bks[ci].push(src_arr[k]);
                }
                for bk in &bks {
                    out.extend_from_slice(&(bk.len() as u32).to_le_bytes());
                }
                for bk in &bks {
                    encode_rans12_o0(bk, &mut out);
                }
            }
            _ => unreachable!(),
        }

        encode_rans12_o0(&self.ll_codes, &mut out);
        encode_rans12_o0(&self.ml_codes, &mut out);
        encode_rans12_o0(&self.off_codes, &mut out);
        encode_rans12_o0(&self.align_codes, &mut out);
        out.extend_from_slice(&self.len_extra);
        out.extend_from_slice(&off_ex);
        out
    }

    fn decode_lz_apex(&mut self, payload: &[u8], out_len: usize) -> Result<Vec<u8>, String> {
        if payload.len() < 22 {
            return Err("Truncated velzip LZ-APEX header".into());
        }
        let lit_mode = payload[1];
        let n_seq = u32::from_le_bytes(payload[2..6].try_into().unwrap()) as usize;
        let n_lits = u32::from_le_bytes(payload[6..10].try_into().unwrap()) as usize;
        let n_align = u32::from_le_bytes(payload[10..14].try_into().unwrap()) as usize;
        let len_ex_len = u32::from_le_bytes(payload[14..18].try_into().unwrap()) as usize;
        let off_ex_len = u32::from_le_bytes(payload[18..22].try_into().unwrap()) as usize;

        let mut pos = 22usize;

        let mut lits_single = Vec::new();
        let mut lits_multi: Vec<Vec<u8>> = Vec::new();
        let mut map_o1 = [0u8; 16];

        match lit_mode {
            LIT_MODE_RAW | LIT_MODE_SUB_REP0 => {
                decode_rans12_o0(payload, &mut pos, n_lits, &mut lits_single)?;
            }
            LIT_MODE_LAM_SUB => {
                if pos + 4 > payload.len() {
                    return Err("Truncated velzip LAM len".into());
                }
                let lam_n = u32::from_le_bytes(payload[pos..pos + 4].try_into().unwrap()) as usize;
                pos += 4;
                if lam_n > n_lits {
                    return Err("Invalid velzip LAM len".into());
                }
                let mut a = Vec::new();
                let mut b = Vec::new();
                decode_rans12_o0(payload, &mut pos, lam_n, &mut a)?;
                decode_rans12_o0(payload, &mut pos, n_lits - lam_n, &mut b)?;
                lits_multi.push(a);
                lits_multi.push(b);
            }
            LIT_MODE_SUB_AND4 => {
                if pos + 16 > payload.len() {
                    return Err("Truncated velzip SUB4 lens".into());
                }
                let mut lens4 = [0usize; 4];
                for c in 0..4 {
                    lens4[c] =
                        u32::from_le_bytes(payload[pos..pos + 4].try_into().unwrap()) as usize;
                    pos += 4;
                }
                for c in 0..4 {
                    let mut v = Vec::new();
                    decode_rans12_o0(payload, &mut pos, lens4[c], &mut v)?;
                    lits_multi.push(v);
                }
            }
            LIT_MODE_O1_TRUE | LIT_MODE_O1_SUB => {
                if pos + 9 > payload.len() {
                    return Err("Truncated velzip O1_TRUE map".into());
                }
                let n_c = payload[pos] as usize;
                pos += 1;
                if n_c == 0 || n_c > 8 {
                    return Err("Invalid velzip O1_TRUE n_c".into());
                }
                for i in 0..8 {
                    let pk = payload[pos + i];
                    map_o1[2 * i] = (pk & 0x0F).min((n_c - 1) as u8);
                    map_o1[2 * i + 1] = ((pk >> 4) & 0x0F).min((n_c - 1) as u8);
                }
                pos += 8;
                if pos + n_c * 4 > payload.len() {
                    return Err("Truncated velzip O1_TRUE lens".into());
                }
                let mut blens = Vec::with_capacity(n_c);
                for _ in 0..n_c {
                    blens.push(
                        u32::from_le_bytes(payload[pos..pos + 4].try_into().unwrap()) as usize,
                    );
                    pos += 4;
                }
                for &bl in &blens {
                    let mut v = Vec::new();
                    decode_rans12_o0(payload, &mut pos, bl, &mut v)?;
                    lits_multi.push(v);
                }
            }
            other => return Err(format!("Unknown velzip lit_mode {}", other)),
        }

        decode_rans12_o0(payload, &mut pos, n_seq, &mut self.ll_codes)?;
        decode_rans12_o0(payload, &mut pos, n_seq, &mut self.ml_codes)?;
        decode_rans12_o0(payload, &mut pos, n_seq, &mut self.off_codes)?;
        decode_rans12_o0(payload, &mut pos, n_align, &mut self.align_codes)?;

        if pos + len_ex_len + off_ex_len != payload.len() {
            return Err("Corrupted velzip LZ-APEX trailing sizes".into());
        }
        let len_ex = &payload[pos..pos + len_ex_len];
        let off_ex = &payload[pos + len_ex_len..];

        let mut br_off = FwdBitsR::new(off_ex);
        let mut lex_p = 0usize;
        let mut align_p = 0usize;
        let mut lp_single = 0usize;
        let mut lp_multi = [0usize; 8];
        let mut rep = [1usize, 4, 8];
        let mut after_match = false;
        let mut out = Vec::with_capacity(out_len.min(64 * 1024 * 1024));

        #[inline(always)]
        #[allow(clippy::too_many_arguments)]
        fn emit_lits(
            count: usize,
            lit_mode: u8,
            rep0: usize,
            after_match: bool,
            lits_single: &[u8],
            lits_multi: &[Vec<u8>],
            map_o1: &[u8; 16],
            lp_single: &mut usize,
            lp_multi: &mut [usize; 8],
            out: &mut Vec<u8>,
        ) -> Result<(), String> {
            if count == 0 {
                return Ok(());
            }
            match lit_mode {
                LIT_MODE_RAW => {
                    let end = lp_single
                        .checked_add(count)
                        .ok_or("velzip RAW lit overflow")?;
                    if end > lits_single.len() {
                        return Err("velzip RAW lit underflow".into());
                    }
                    out.extend_from_slice(&lits_single[*lp_single..end]);
                    *lp_single = end;
                }
                LIT_MODE_SUB_REP0 => {
                    let end = lp_single
                        .checked_add(count)
                        .ok_or("velzip SUB lit overflow")?;
                    if end > lits_single.len() {
                        return Err("velzip SUB lit underflow".into());
                    }
                    for j in 0..count {
                        let s = unsafe { *lits_single.get_unchecked(*lp_single + j) };
                        let mb = if rep0 > 0 && rep0 <= out.len() {
                            unsafe { *out.get_unchecked(out.len() - rep0) }
                        } else {
                            0
                        };
                        out.push(s.wrapping_add(mb));
                    }
                    *lp_single = end;
                }
                LIT_MODE_LAM_SUB => {
                    let mut rem = count;
                    if after_match {
                        let p0 = lp_multi[0];
                        if p0 >= lits_multi[0].len() {
                            return Err("velzip LAM0 underflow".into());
                        }
                        let s = lits_multi[0][p0];
                        lp_multi[0] = p0 + 1;
                        let mb = if rep0 > 0 && rep0 <= out.len() {
                            out[out.len() - rep0]
                        } else {
                            0
                        };
                        out.push(s.wrapping_add(mb));
                        rem -= 1;
                    }
                    if rem > 0 {
                        let p1 = lp_multi[1];
                        let end1 = p1.checked_add(rem).ok_or("velzip LAM1 overflow")?;
                        if end1 > lits_multi[1].len() {
                            return Err("velzip LAM1 underflow".into());
                        }
                        out.extend_from_slice(&lits_multi[1][p1..end1]);
                        lp_multi[1] = end1;
                    }
                }
                LIT_MODE_SUB_AND4 => {
                    for _ in 0..count {
                        let c = out.len() & 3;
                        let pc = lp_multi[c];
                        if pc >= lits_multi[c].len() {
                            return Err("velzip SUB4 underflow".into());
                        }
                        let s = unsafe { *lits_multi[c].get_unchecked(pc) };
                        lp_multi[c] = pc + 1;
                        let mb = if rep0 > 0 && rep0 <= out.len() {
                            unsafe { *out.get_unchecked(out.len() - rep0) }
                        } else {
                            0
                        };
                        out.push(s.wrapping_add(mb));
                    }
                }
                LIT_MODE_O1_TRUE => {
                    for _ in 0..count {
                        let pr = if out.is_empty() {
                            0
                        } else {
                            unsafe { *out.get_unchecked(out.len() - 1) }
                        };
                        let ci = unsafe { *map_o1.get_unchecked((pr >> 4) as usize) } as usize;
                        let pc = lp_multi[ci];
                        if pc >= lits_multi[ci].len() {
                            return Err("velzip O1_TRUE underflow".into());
                        }
                        out.push(unsafe { *lits_multi[ci].get_unchecked(pc) });
                        lp_multi[ci] = pc + 1;
                    }
                }
                LIT_MODE_O1_SUB => {
                    for _ in 0..count {
                        let pr = if out.is_empty() {
                            0
                        } else {
                            unsafe { *out.get_unchecked(out.len() - 1) }
                        };
                        let ci = unsafe { *map_o1.get_unchecked((pr >> 4) as usize) } as usize;
                        let pc = lp_multi[ci];
                        if pc >= lits_multi[ci].len() {
                            return Err("velzip O1_SUB underflow".into());
                        }
                        let s = unsafe { *lits_multi[ci].get_unchecked(pc) };
                        lp_multi[ci] = pc + 1;
                        let mb = if rep0 > 0 && rep0 <= out.len() {
                            unsafe { *out.get_unchecked(out.len() - rep0) }
                        } else {
                            0
                        };
                        out.push(s.wrapping_add(mb));
                    }
                }
                _ => return Err("Invalid velzip lit_mode".into()),
            }
            Ok(())
        }

        for k in 0..n_seq {
            let ll_c = unsafe { *self.ll_codes.get_unchecked(k) } as usize;
            let ll = if ll_c < 31 {
                ll_c
            } else {
                31 + read_varint(len_ex, &mut lex_p)?
            };
            emit_lits(
                ll,
                lit_mode,
                rep[0],
                after_match,
                &lits_single,
                &lits_multi,
                &map_o1,
                &mut lp_single,
                &mut lp_multi,
                &mut out,
            )?;

            let ml_c = unsafe { *self.ml_codes.get_unchecked(k) } as usize;
            let ml = 2 + if ml_c < 63 {
                ml_c
            } else {
                63 + read_varint(len_ex, &mut lex_p)?
            };

            let oc = unsafe { *self.off_codes.get_unchecked(k) } as usize;
            let off = if oc < 3 {
                let o = rep[oc];
                if oc == 1 {
                    rep.swap(0, 1);
                } else if oc == 2 {
                    let t = rep[2];
                    rep[2] = rep[1];
                    rep[1] = rep[0];
                    rep[0] = t;
                }
                o
            } else {
                let (base, nb) = decode_off_slot(oc)?;
                let extra = if base >= 16 && nb >= 4 {
                    if align_p >= self.align_codes.len() {
                        return Err("velzip align_codes underflow".into());
                    }
                    let lo4 = unsafe { *self.align_codes.get_unchecked(align_p) } as u32;
                    align_p += 1;
                    let hi = if nb > 4 { br_off.read(nb - 4)? } else { 0 };
                    (hi << 4) | (lo4 & 15)
                } else if nb > 0 {
                    br_off.read(nb)?
                } else {
                    0
                };
                let o = base.checked_add(extra).ok_or("velzip offset overflow")? as usize;
                rep[2] = rep[1];
                rep[1] = rep[0];
                rep[0] = o;
                o
            };

            if off == 0
                || off > out.len()
                || out.len().checked_add(ml).map_or(true, |end| end > out_len)
            {
                return Err("velzip LZ-APEX match out of bounds".into());
            }
            let src_start = out.len() - off;
            if off >= ml {
                let cur = out.len();
                out.resize(cur + ml, 0);
                out.copy_within(src_start..src_start + ml, cur);
            } else if off == 1 {
                let b = out[src_start];
                out.resize(out.len() + ml, b);
            } else {
                for _ in 0..ml {
                    let b = out[out.len() - off];
                    out.push(b);
                }
            }
            after_match = true;
        }

        let rem_lits = out_len.saturating_sub(out.len());
        emit_lits(
            rem_lits,
            lit_mode,
            rep[0],
            after_match,
            &lits_single,
            &lits_multi,
            &map_o1,
            &mut lp_single,
            &mut lp_multi,
            &mut out,
        )?;

        if out.len() != out_len {
            return Err("velzip LZ-APEX output length mismatch".into());
        }
        Ok(out)
    }

    pub fn encode_stream_with_transform(&mut self, data: &[u8], transform_id: u8) -> Vec<u8> {
        let n = data.len();
        if n < 32 {
            let mut out = Vec::with_capacity(1 + n);
            out.push(SUB_RAW);
            out.extend_from_slice(data);
            return out;
        }
        match self.choose_route(data, transform_id) {
            SUB_BWT_APEX => self.encode_bwt_apex(data),
            SUB_O1_RANS => self.encode_o1_rans(data),
            _ => self.encode_lz_apex(data),
        }
    }

    #[cfg(test)]
    pub fn encode_stream(&mut self, data: &[u8]) -> Vec<u8> {
        self.encode_stream_with_transform(data, 0)
    }

    pub fn decode_stream(&mut self, payload: &[u8], out_len: usize) -> Result<Vec<u8>, String> {
        if out_len == 0 {
            return Ok(Vec::new());
        }
        if payload.is_empty() {
            return Err("Empty velzip payload".into());
        }
        match payload[0] {
            SUB_RAW => {
                if payload.len() != 1 + out_len {
                    return Err("Corrupted velzip RAW".into());
                }
                Ok(payload[1..].to_vec())
            }
            SUB_LZ_APEX => self.decode_lz_apex(payload, out_len),
            SUB_BWT_APEX => self.decode_bwt_apex(payload, out_len),
            SUB_O1_RANS => self.decode_o1_rans(payload, out_len),
            SUB_BWT_LZP => self.decode_bwt_lzp(payload, out_len),
            other => Err(format!("Unknown velzip sub_mode {}", other)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fxhash::SplitMix64;

    #[test]
    fn test_rans12_4way_kl_roundtrip() {
        let text = b"VelZip 12-bit KL-Optimal 4-Way Interleaved rANS! 0123456789\n".repeat(400);
        let mut enc = Vec::new();
        encode_rans12_o0(&text, &mut enc);
        assert!(enc.len() < text.len() * 68 / 100);
        let mut pos = 0;
        let mut dec = Vec::new();
        decode_rans12_o0(&enc, &mut pos, text.len(), &mut dec).unwrap();
        assert_eq!(dec, text);
        assert_eq!(pos, enc.len());

        let mut rng = SplitMix64::new(0x1337);
        let mut bin = Vec::with_capacity(32768);
        for i in 0..32768 {
            if (i & 3) == 0 {
                bin.push(0);
            } else {
                bin.push((rng.next_u64() & 0xFF) as u8);
            }
        }
        enc.clear();
        encode_rans12_o0(&bin, &mut enc);
        pos = 0;
        decode_rans12_o0(&enc, &mut pos, bin.len(), &mut dec).unwrap();
        assert_eq!(dec, bin);
    }

    #[test]
    fn test_engine_all_3_paths_and_determinism() {
        let mut e = VelZipEngine::new(42);
        let mut d = VelZipEngine::new(42);

        let mut text = Vec::new();
        for i in 0..450u32 {
            text.extend_from_slice(
                format!(
                    "{{\"id\":{},\"city\":\"İstanbul\",\"val\":{}}}\n",
                    i,
                    i.wrapping_mul(2654435761u32)
                )
                .as_bytes(),
            );
        }
        let c_bwt = e.encode_stream_with_transform(&text, 0);
        assert!(c_bwt[0] == SUB_BWT_APEX || c_bwt[0] == SUB_BWT_LZP);
        assert_eq!(d.decode_stream(&c_bwt, text.len()).unwrap(), text);
        e.reset(42);
        assert_eq!(e.encode_stream_with_transform(&text, 0), c_bwt);

        let mut rng = SplitMix64::new(0xBEEF);
        let mut bin = Vec::with_capacity(40000);
        for _ in 0..4096 {
            bin.push((rng.next_u64() & 0xFF) as u8);
        }
        for k in 0..400 {
            let off = (k * 36) % 3900;
            let mut blk = bin[off..off + 64].to_vec();
            blk[4] = blk[4].wrapping_add(1);
            blk[20] = blk[20].wrapping_add(2);
            bin.extend_from_slice(&blk);
        }
        e.reset(7);
        let c_lz = e.encode_stream_with_transform(&bin, TRANSFORM_BCJ_X86);
        assert_eq!(c_lz[0], SUB_LZ_APEX);
        d.reset(7);
        assert_eq!(d.decode_stream(&c_lz, bin.len()).unwrap(), bin);

        let mut noisy = Vec::with_capacity(32768);
        for i in 0..32768 {
            let r = (rng.next_u64() & 0xFF) as u8;
            let b = if (i & 3) == 3 { 0x3C + (r & 3) } else { r };
            noisy.push(b);
        }
        e.reset(9);
        let c_o1 = e.encode_stream_with_transform(&noisy, 0);
        assert_eq!(c_o1[0], SUB_O1_RANS);
        d.reset(9);
        assert_eq!(d.decode_stream(&c_o1, noisy.len()).unwrap(), noisy);
    }
}

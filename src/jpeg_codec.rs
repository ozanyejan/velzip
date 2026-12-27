use crate::binary_range_coder::{BinaryRangeDecoder64, BinaryRangeEncoder64};
use crate::container::CONTAINER_MAGIC;

pub const KIND_JPEG: u8 = 28;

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
            return Err("jpeg varint EOF".into());
        }
        let b = data[*pos];
        *pos += 1;
        res |= ((b & 0x7F) as usize) << shift;
        if (b & 0x80) == 0 {
            return Ok(res);
        }
        shift += 7;
        if shift > 56 {
            return Err("jpeg varint overflow".into());
        }
    }
}

#[derive(Clone)]
struct JpegHuffDec {
    fast: [u16; 1024],
    max_code: [i32; 17],
    val_ptr: [usize; 17],
    min_code: [i32; 17],
    vals: Vec<u8>,
    valid: bool,
}

impl JpegHuffDec {
    fn empty() -> Self {
        Self {
            fast: [0; 1024],
            max_code: [-1; 17],
            val_ptr: [0; 17],
            min_code: [0; 17],
            vals: Vec::new(),
            valid: false,
        }
    }

    fn build(bits: &[u8; 16], vals: &[u8]) -> Result<Self, String> {
        let mut dec = Self::empty();
        dec.vals = vals.to_vec();
        let mut code = 0i32;
        let mut k = 0usize;
        for l in 1..=16usize {
            let cnt = bits[l - 1] as usize;
            if cnt > 0 {
                dec.val_ptr[l] = k;
                dec.min_code[l] = code;
                for _ in 0..cnt {
                    if k >= vals.len() {
                        return Err("DHT val overflow".into());
                    }
                    let sym = vals[k];
                    if l <= 10 {
                        let shift = 10 - l;
                        let base = (code as usize) << shift;
                        let fill = 1usize << shift;
                        let entry = ((sym as u16) << 8) | (l as u16);
                        for j in 0..fill {
                            if base + j < 1024 {
                                dec.fast[base + j] = entry;
                            }
                        }
                    }
                    code += 1;
                    k += 1;
                }
                dec.max_code[l] = code - 1;
            } else {
                dec.max_code[l] = -1;
            }
            code <<= 1;
        }
        dec.valid = true;
        Ok(dec)
    }
}

#[derive(Clone)]
struct JpegHuffEnc {
    codes: [u16; 256],
    lens: [u8; 256],
    valid: bool,
}

impl JpegHuffEnc {
    fn empty() -> Self {
        Self {
            codes: [0; 256],
            lens: [0; 256],
            valid: false,
        }
    }

    fn build(bits: &[u8; 16], vals: &[u8]) -> Result<Self, String> {
        let mut enc = Self::empty();
        let mut code = 0u32;
        let mut k = 0usize;
        for l in 1..=16usize {
            let cnt = bits[l - 1] as usize;
            for _ in 0..cnt {
                if k >= vals.len() {
                    return Err("DHT enc val overflow".into());
                }
                let sym = vals[k] as usize;
                enc.codes[sym] = code as u16;
                enc.lens[sym] = l as u8;
                code += 1;
                k += 1;
            }
            code <<= 1;
        }
        enc.valid = true;
        Ok(enc)
    }
}

struct JpegBitReader<'a> {
    data: &'a [u8],
    pos: usize,
    buf: u64,
    nbits: u32,
    hit_marker: Option<u8>,
}

impl<'a> JpegBitReader<'a> {
    fn new(data: &'a [u8], start: usize) -> Self {
        Self {
            data,
            pos: start,
            buf: 0,
            nbits: 0,
            hit_marker: None,
        }
    }

    #[inline(always)]
    fn refill(&mut self) {
        while self.nbits <= 48 && self.hit_marker.is_none() {
            if self.pos >= self.data.len() {
                break;
            }
            let b = self.data[self.pos];
            if b == 0xFF {
                if self.pos + 1 < self.data.len() {
                    let b2 = self.data[self.pos + 1];
                    if b2 == 0x00 {
                        self.pos += 2;
                        self.buf = (self.buf << 8) | 0xFF;
                        self.nbits += 8;
                    } else if b2 == 0xFF {
                        self.hit_marker = Some(0xFF);
                        break;
                    } else {
                        self.hit_marker = Some(b2);
                        break;
                    }
                } else {
                    break;
                }
            } else {
                self.pos += 1;
                self.buf = (self.buf << 8) | (b as u64);
                self.nbits += 8;
            }
        }
    }

    #[inline(always)]
    fn decode_huff(&mut self, h: &JpegHuffDec) -> Result<u8, String> {
        if self.nbits < 16 {
            self.refill();
        }
        if self.nbits >= 10 {
            let peek10 = ((self.buf >> (self.nbits - 10)) & 1023) as usize;
            let entry = h.fast[peek10];
            if entry != 0 {
                let l = (entry & 0x0F) as u32;
                self.nbits -= l;
                return Ok((entry >> 8) as u8);
            }
        }
        let mut code = 0i32;
        for l in 1..=16usize {
            if self.nbits == 0 {
                self.refill();
                if self.nbits == 0 {
                    return Err("JPEG Huff EOF".into());
                }
            }
            self.nbits -= 1;
            code = (code << 1) | (((self.buf >> self.nbits) & 1) as i32);
            if h.max_code[l] >= 0 && code <= h.max_code[l] {
                let idx = h.val_ptr[l] + (code - h.min_code[l]) as usize;
                return Ok(h.vals[idx]);
            }
        }
        Err("Invalid JPEG Huffman code".into())
    }

    #[inline(always)]
    fn read_bits(&mut self, n: u32) -> Result<u32, String> {
        if n == 0 {
            return Ok(0);
        }
        if self.nbits < n {
            self.refill();
            if self.nbits < n {
                return Err("JPEG bits EOF".into());
            }
        }
        self.nbits -= n;
        Ok(((self.buf >> self.nbits) & ((1u64 << n) - 1)) as u32)
    }

    fn finish_segment(&mut self) -> Result<(u8, u8), String> {
        let extra_bytes = (self.nbits / 8) as usize;
        if extra_bytes > 0 {
            let mut rem = extra_bytes;
            while rem > 0 {
                if self.pos >= 2
                    && self.data[self.pos - 2] == 0xFF
                    && self.data[self.pos - 1] == 0x00
                {
                    self.pos -= 2;
                } else if self.pos >= 1 {
                    self.pos -= 1;
                } else {
                    return Err("JPEG rewind underflow".into());
                }
                rem -= 1;
            }
            self.nbits -= (extra_bytes as u32) * 8;
        }
        let pad_cnt = self.nbits as u8;
        let pad_val = if pad_cnt > 0 {
            let v = (self.buf & ((1u64 << pad_cnt) - 1)) as u8;
            self.nbits = 0;
            v
        } else {
            0
        };
        self.buf = 0;
        self.hit_marker = None;
        Ok((pad_cnt, pad_val))
    }
}

struct JpegBitWriter {
    out: Vec<u8>,
    buf: u64,
    nbits: u32,
}

impl JpegBitWriter {
    fn with_capacity(cap: usize) -> Self {
        Self {
            out: Vec::with_capacity(cap),
            buf: 0,
            nbits: 0,
        }
    }

    #[inline(always)]
    fn write_bits(&mut self, val: u32, n: u32) {
        if n == 0 {
            return;
        }
        self.buf = (self.buf << n) | ((val as u64) & ((1u64 << n) - 1));
        self.nbits += n;
        while self.nbits >= 8 {
            self.nbits -= 8;
            let b = ((self.buf >> self.nbits) & 0xFF) as u8;
            self.out.push(b);
            if b == 0xFF {
                self.out.push(0x00);
            }
        }
    }

    #[inline(always)]
    fn write_huff(&mut self, h: &JpegHuffEnc, sym: u8) -> Result<(), String> {
        let l = h.lens[sym as usize];
        if l == 0 {
            return Err(format!("JPEG Huff sym {} missing", sym));
        }
        self.write_bits(h.codes[sym as usize] as u32, l as u32);
        Ok(())
    }

    fn flush_pad(&mut self, pad_val: u8) {
        if self.nbits > 0 {
            let pad = 8 - self.nbits;
            self.write_bits(pad_val as u32, pad);
        }
    }
}

#[inline(always)]
fn jpeg_extend(val: u32, cat: u8) -> i16 {
    if cat == 0 {
        return 0;
    }
    let half = 1u32 << (cat - 1);
    if val < half {
        (val as i32 - ((1i32 << cat) - 1)) as i16
    } else {
        val as i16
    }
}

#[inline(always)]
fn jpeg_encode_val(v: i16) -> (u8, u32) {
    if v == 0 {
        return (0, 0);
    }
    let abs_v = (v as i32).unsigned_abs();
    let cat = (32 - abs_v.leading_zeros()) as u8;
    let bits = if v > 0 {
        abs_v
    } else {
        ((1u32 << cat) - 1).wrapping_sub(abs_v)
    };
    (cat, bits)
}

#[derive(Clone, Copy)]
struct CompInfo {
    id: u8,
    h_samp: u8,
    v_samp: u8,
    dc_tbl: u8,
    ac_tbl: u8,
}

struct ParsedJpeg {
    width: usize,
    height: usize,
    comps: Vec<CompInfo>,
    h_max: usize,
    v_max: usize,
    restart_interval: usize,
    dc_dec: [JpegHuffDec; 4],
    ac_dec: [JpegHuffDec; 4],
    dc_enc: [JpegHuffEnc; 4],
    ac_enc: [JpegHuffEnc; 4],
    scan_start: usize,
}

fn parse_baseline_headers(data: &[u8]) -> Option<ParsedJpeg> {
    if data.len() < 128 || data[0] != 0xFF || data[1] != 0xD8 {
        return None;
    }
    let mut pos = 2usize;
    let mut width = 0usize;
    let mut height = 0usize;
    let mut comps: Vec<CompInfo> = Vec::new();
    let mut restart_interval = 0usize;
    let mut dc_dec = std::array::from_fn(|_| JpegHuffDec::empty());
    let mut ac_dec = std::array::from_fn(|_| JpegHuffDec::empty());
    let mut dc_enc = std::array::from_fn(|_| JpegHuffEnc::empty());
    let mut ac_enc = std::array::from_fn(|_| JpegHuffEnc::empty());
    let mut sof_seen = false;

    while pos + 4 <= data.len() {
        if data[pos] != 0xFF {
            return None;
        }
        while pos < data.len() && data[pos] == 0xFF {
            pos += 1;
        }
        if pos >= data.len() {
            return None;
        }
        let marker = data[pos];
        pos += 1;
        if marker == 0xD9 {
            return None;
        }
        if marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            continue;
        }
        if pos + 2 > data.len() {
            return None;
        }
        let seg_len = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > data.len() {
            return None;
        }
        let seg = &data[pos + 2..pos + seg_len];
        pos += seg_len;

        match marker {
            0xC0 | 0xC1 => {
                if sof_seen || seg.len() < 6 || seg[0] != 8 {
                    return None;
                }
                height = u16::from_be_bytes([seg[1], seg[2]]) as usize;
                width = u16::from_be_bytes([seg[3], seg[4]]) as usize;
                let n_comp = seg[5] as usize;
                if width == 0
                    || height == 0
                    || width * height > 24_000_000
                    || n_comp == 0
                    || n_comp > 4
                    || seg.len() != 6 + n_comp * 3
                {
                    return None;
                }
                for c in 0..n_comp {
                    let id = seg[6 + c * 3];
                    let hv = seg[7 + c * 3];
                    let h = hv >> 4;
                    let v = hv & 0xF;
                    if h == 0 || h > 4 || v == 0 || v > 4 {
                        return None;
                    }
                    comps.push(CompInfo {
                        id,
                        h_samp: h,
                        v_samp: v,
                        dc_tbl: 0,
                        ac_tbl: 0,
                    });
                }
                sof_seen = true;
            }
            0xC2..=0xCF if marker != 0xC4 && marker != 0xC8 && marker != 0xCC => {
                return None;
            }
            0xC4 => {
                let mut dp = 0usize;
                while dp < seg.len() {
                    if dp + 17 > seg.len() {
                        return None;
                    }
                    let tc_th = seg[dp];
                    let tc = tc_th >> 4;
                    let th = (tc_th & 0x0F) as usize;
                    if tc > 1 || th >= 4 {
                        return None;
                    }
                    let mut bits = [0u8; 16];
                    bits.copy_from_slice(&seg[dp + 1..dp + 17]);
                    dp += 17;
                    let total_v: usize = bits.iter().map(|&b| b as usize).sum();
                    if dp + total_v > seg.len() {
                        return None;
                    }
                    let vals = &seg[dp..dp + total_v];
                    dp += total_v;
                    if tc == 0 {
                        dc_dec[th] = JpegHuffDec::build(&bits, vals).ok()?;
                        dc_enc[th] = JpegHuffEnc::build(&bits, vals).ok()?;
                    } else {
                        ac_dec[th] = JpegHuffDec::build(&bits, vals).ok()?;
                        ac_enc[th] = JpegHuffEnc::build(&bits, vals).ok()?;
                    }
                }
            }
            0xDD => {
                if seg.len() != 2 {
                    return None;
                }
                restart_interval = u16::from_be_bytes([seg[0], seg[1]]) as usize;
            }
            0xDA => {
                if !sof_seen || seg.len() < 4 {
                    return None;
                }
                let ns = seg[0] as usize;
                if ns != comps.len() || seg.len() != 4 + ns * 2 {
                    return None;
                }
                let mut ordered = Vec::with_capacity(ns);
                for s in 0..ns {
                    let cid = seg[1 + s * 2];
                    let td_ta = seg[2 + s * 2];
                    let td = td_ta >> 4;
                    let ta = td_ta & 0xF;
                    if td >= 4
                        || ta >= 4
                        || !dc_dec[td as usize].valid
                        || !ac_dec[ta as usize].valid
                    {
                        return None;
                    }
                    let mut ci = *comps.iter().find(|c| c.id == cid)?;
                    ci.dc_tbl = td;
                    ci.ac_tbl = ta;
                    ordered.push(ci);
                }

                let ss = seg[1 + ns * 2];
                let se = seg[2 + ns * 2];
                let ah_al = seg[3 + ns * 2];
                if ss != 0 || se != 63 || ah_al != 0 {
                    return None;
                }
                let h_max = ordered.iter().map(|c| c.h_samp as usize).max()?;
                let v_max = ordered.iter().map(|c| c.v_samp as usize).max()?;
                return Some(ParsedJpeg {
                    width,
                    height,
                    comps: ordered,
                    h_max,
                    v_max,
                    restart_interval,
                    dc_dec,
                    ac_dec,
                    dc_enc,
                    ac_enc,
                    scan_start: pos,
                });
            }
            _ => {}
        }
    }
    None
}

#[inline(always)]
fn med_i32(l: i32, t: i32, tl: i32) -> i32 {
    let mn = l.min(t);
    let mx = l.max(t);
    if tl >= mx {
        mn
    } else if tl <= mn {
        mx
    } else {
        l + t - tl
    }
}

#[inline(always)]
fn freq_band(k: usize) -> usize {
    match k {
        1..=2 => 0,
        3..=5 => 1,
        6..=14 => 2,
        15..=31 => 3,
        _ => 4,
    }
}

#[derive(Clone, Copy)]
struct BP(u16);
impl BP {
    const HALF: BP = BP(32768);
    #[inline(always)]
    fn p12(self) -> u32 {
        ((self.0 >> 4) as u32).clamp(1, 4095)
    }
    #[inline(always)]
    fn upd(&mut self, bit: u8) {
        let p = self.0 as i32;
        let t = if bit != 0 { 65535 } else { 0 };
        self.0 = (p + ((t - p) >> 4)).clamp(16, 65520) as u16;
    }
}

fn encode_dct_brunsli(grids: &[Vec<[i16; 64]>], dims: &[(usize, usize)]) -> Vec<u8> {
    let n_comp = grids.len();
    let mut dc_cats: Vec<Vec<u8>> = (0..n_comp).map(|_| Vec::new()).collect();
    let mut nz_streams: Vec<Vec<u8>> = (0..n_comp).map(|_| Vec::new()).collect();

    let mut ac_toks: [Vec<u8>; 10] = std::array::from_fn(|_| Vec::new());

    let mut bc = BinaryRangeEncoder64::with_capacity(grids[0].len() * 8);
    let mut sign_p = [BP::HALF; 16];
    let mut mag_p = [BP::HALF; 32];

    for c in 0..n_comp {
        let (bw, bh) = dims[c];
        let g = &grids[c];
        let c_cls = if c == 0 { 0usize } else { 1usize };

        for by in 0..bh {
            for bx in 0..bw {
                let idx = by * bw + bx;
                let dc = g[idx][0] as i32;
                let pred = if by == 0 && bx == 0 {
                    0
                } else if by == 0 {
                    g[idx - 1][0] as i32
                } else if bx == 0 {
                    g[idx - bw][0] as i32
                } else {
                    med_i32(
                        g[idx - 1][0] as i32,
                        g[idx - bw][0] as i32,
                        g[idx - bw - 1][0] as i32,
                    )
                };
                let diff = dc - pred;
                let abs_d = diff.unsigned_abs();
                let cat = if abs_d == 0 {
                    0u8
                } else {
                    (32 - abs_d.leading_zeros()) as u8
                };
                dc_cats[c].push(cat);
                if cat > 0 {
                    let sbit = (diff < 0) as u8;
                    bc.encode_bit(sign_p[c_cls].p12(), sbit);
                    sign_p[c_cls].upd(sbit);
                    let extra_bits = cat - 1;
                    let rem = abs_d - (1u32 << extra_bits);
                    for b in (0..extra_bits).rev() {
                        let bit = ((rem >> b) & 1) as u8;
                        let ctx = (c_cls * 12 + (b as usize).min(11)).min(31);
                        bc.encode_bit(mag_p[ctx].p12(), bit);
                        mag_p[ctx].upd(bit);
                    }
                }
            }
        }

        for by in 0..bh {
            for bx in 0..bw {
                let idx = by * bw + bx;
                let blk = &g[idx];
                let mut nz = 0u8;
                for k in 1..64 {
                    if blk[k] != 0 {
                        nz += 1;
                    }
                }
                nz_streams[c].push(nz);
                if nz == 0 {
                    continue;
                }

                let dc_l = if bx > 0 {
                    g[idx - 1][0] as i32
                } else {
                    blk[0] as i32
                };
                let dc_r = if bx + 1 < bw {
                    g[idx + 1][0] as i32
                } else {
                    blk[0] as i32
                };
                let dc_t = if by > 0 {
                    g[idx - bw][0] as i32
                } else {
                    blk[0] as i32
                };
                let dc_b = if by + 1 < bh {
                    g[idx + bw][0] as i32
                } else {
                    blk[0] as i32
                };
                let grad_h = dc_l - dc_r;
                let grad_v = dc_t - dc_b;

                let mut run = 0usize;
                let mut k_start = 1usize;
                let mut rem_nz = nz;
                for k in 1..64 {
                    let v = blk[k];
                    if v == 0 {
                        run += 1;
                        continue;
                    }
                    let abs_v = (v as i32).unsigned_abs();
                    let cat = (32 - abs_v.leading_zeros()).min(15) as u8;
                    while run >= 15 {
                        let sid = c_cls * 5 + freq_band(k_start);
                        ac_toks[sid].push(0xF0);
                        run -= 15;
                        k_start += 15;
                    }
                    let sid = c_cls * 5 + freq_band(k_start);
                    ac_toks[sid].push(((run as u8) << 4) | cat);
                    run = 0;
                    k_start = k + 1;

                    let sctx = if k == 1 {
                        if grad_h > 16 {
                            4
                        } else if grad_h < -16 {
                            5
                        } else {
                            6
                        }
                    } else if k == 2 {
                        if grad_v > 16 {
                            7
                        } else if grad_v < -16 {
                            8
                        } else {
                            9
                        }
                    } else {
                        10 + (c_cls * 2 + (freq_band(k) >= 2) as usize)
                    };
                    let sbit = (v < 0) as u8;
                    bc.encode_bit(sign_p[sctx].p12(), sbit);
                    sign_p[sctx].upd(sbit);

                    let extra_bits = cat - 1;
                    let rem = abs_v - (1u32 << extra_bits);
                    for b in (0..extra_bits).rev() {
                        let bit = ((rem >> b) & 1) as u8;
                        let ctx = (16 + freq_band(k) * 3 + (b as usize).min(2)).min(31);
                        bc.encode_bit(mag_p[ctx].p12(), bit);
                        mag_p[ctx].upd(bit);
                    }
                    rem_nz -= 1;
                    if rem_nz == 0 {
                        break;
                    }
                }
            }
        }
    }

    let bc_bytes = bc.finish();
    let mut out = Vec::with_capacity(bc_bytes.len() * 3 + 256);

    for c in 0..n_comp {
        out.extend_from_slice(&dc_cats[c]);
        out.extend_from_slice(&nz_streams[c]);
    }
    for s in 0..10 {
        write_varint(&mut out, ac_toks[s].len());
        out.extend_from_slice(&ac_toks[s]);
    }
    write_varint(&mut out, bc_bytes.len());
    out.extend_from_slice(&bc_bytes);
    out
}

fn decode_dct_brunsli(
    payload: &[u8],
    dims: &[(usize, usize)],
) -> Result<Vec<Vec<[i16; 64]>>, String> {
    let n_comp = dims.len();
    let mut pos = 0usize;
    let mut dc_cats: Vec<Vec<u8>> = Vec::with_capacity(n_comp);
    let mut nz_streams: Vec<Vec<u8>> = Vec::with_capacity(n_comp);
    for &(bw, bh) in dims {
        let nb = bw * bh;
        if pos + 2 * nb > payload.len() {
            return Err("JPEG Brunsli dc/nz truncated".into());
        }
        dc_cats.push(payload[pos..pos + nb].to_vec());
        pos += nb;
        nz_streams.push(payload[pos..pos + nb].to_vec());
        pos += nb;
    }
    let mut ac_toks: [Vec<u8>; 10] = std::array::from_fn(|_| Vec::new());
    for s in 0..10 {
        let len = read_varint(payload, &mut pos)?;
        if pos + len > payload.len() {
            return Err("JPEG Brunsli ac_toks truncated".into());
        }
        ac_toks[s] = payload[pos..pos + len].to_vec();
        pos += len;
    }
    let bc_len = read_varint(payload, &mut pos)?;
    if pos + bc_len > payload.len() {
        return Err("JPEG Brunsli bc truncated".into());
    }
    let mut bc = BinaryRangeDecoder64::new(&payload[pos..pos + bc_len]);
    let mut sign_p = [BP::HALF; 16];
    let mut mag_p = [BP::HALF; 32];
    let mut tok_pos = [0usize; 10];

    let mut grids: Vec<Vec<[i16; 64]>> = dims
        .iter()
        .map(|&(bw, bh)| vec![[0i16; 64]; bw * bh])
        .collect();

    for c in 0..n_comp {
        let (bw, bh) = dims[c];
        let c_cls = if c == 0 { 0usize } else { 1usize };

        for by in 0..bh {
            for bx in 0..bw {
                let idx = by * bw + bx;
                let pred = if by == 0 && bx == 0 {
                    0
                } else if by == 0 {
                    grids[c][idx - 1][0] as i32
                } else if bx == 0 {
                    grids[c][idx - bw][0] as i32
                } else {
                    med_i32(
                        grids[c][idx - 1][0] as i32,
                        grids[c][idx - bw][0] as i32,
                        grids[c][idx - bw - 1][0] as i32,
                    )
                };
                let cat = dc_cats[c][idx];
                if cat > 15 {
                    return Err("Invalid JPEG DC category".into());
                }
                let diff = if cat == 0 {
                    0i32
                } else {
                    let sbit = bc.decode_bit(sign_p[c_cls].p12());
                    sign_p[c_cls].upd(sbit);
                    let extra_bits = cat - 1;
                    let mut rem = 0u32;
                    for b in (0..extra_bits).rev() {
                        let ctx = (c_cls * 12 + (b as usize).min(11)).min(31);
                        let bit = bc.decode_bit(mag_p[ctx].p12());
                        mag_p[ctx].upd(bit);
                        rem |= (bit as u32) << b;
                    }
                    let abs_d = ((1u32 << extra_bits) + rem) as i32;
                    if sbit != 0 {
                        abs_d.wrapping_neg()
                    } else {
                        abs_d
                    }
                };
                grids[c][idx][0] = pred.wrapping_add(diff) as i16;
            }
        }

        for by in 0..bh {
            for bx in 0..bw {
                let idx = by * bw + bx;
                let nz = nz_streams[c][idx];
                if nz == 0 {
                    continue;
                }
                let dc_l = if bx > 0 {
                    grids[c][idx - 1][0] as i32
                } else {
                    grids[c][idx][0] as i32
                };
                let dc_r = if bx + 1 < bw {
                    grids[c][idx + 1][0] as i32
                } else {
                    grids[c][idx][0] as i32
                };
                let dc_t = if by > 0 {
                    grids[c][idx - bw][0] as i32
                } else {
                    grids[c][idx][0] as i32
                };
                let dc_b = if by + 1 < bh {
                    grids[c][idx + bw][0] as i32
                } else {
                    grids[c][idx][0] as i32
                };
                let grad_h = dc_l - dc_r;
                let grad_v = dc_t - dc_b;

                let mut k = 1usize;
                let mut rem_nz = nz;
                while rem_nz > 0 && k < 64 {
                    let mut run = 0usize;
                    let cat: u8;
                    loop {
                        let sid = c_cls * 5 + freq_band(k + run);
                        let tp = tok_pos[sid];
                        if tp >= ac_toks[sid].len() {
                            return Err("JPEG AC tok underflow".into());
                        }
                        let tok = ac_toks[sid][tp];
                        tok_pos[sid] = tp + 1;
                        if tok == 0xF0 {
                            run += 15;
                            if k + run >= 64 {
                                return Err("JPEG AC run overflow".into());
                            }
                        } else {
                            run += (tok >> 4) as usize;
                            cat = tok & 0x0F;
                            break;
                        }
                    }
                    k += run;
                    if k >= 64 || cat == 0 {
                        return Err("JPEG AC index/cat invalid".into());
                    }
                    let sctx = if k == 1 {
                        if grad_h > 16 {
                            4
                        } else if grad_h < -16 {
                            5
                        } else {
                            6
                        }
                    } else if k == 2 {
                        if grad_v > 16 {
                            7
                        } else if grad_v < -16 {
                            8
                        } else {
                            9
                        }
                    } else {
                        10 + (c_cls * 2 + (freq_band(k) >= 2) as usize)
                    };
                    let sbit = bc.decode_bit(sign_p[sctx].p12());
                    sign_p[sctx].upd(sbit);
                    let extra_bits = cat - 1;
                    let mut rem = 0u32;
                    for b in (0..extra_bits).rev() {
                        let ctx = (16 + freq_band(k) * 3 + (b as usize).min(2)).min(31);
                        let bit = bc.decode_bit(mag_p[ctx].p12());
                        mag_p[ctx].upd(bit);
                        rem |= (bit as u32) << b;
                    }
                    let abs_v = ((1u32 << extra_bits) + rem) as i16;
                    grids[c][idx][k] = if sbit != 0 { -abs_v } else { abs_v };
                    k += 1;
                    rem_nz -= 1;
                }
            }
        }
    }
    Ok(grids)
}

fn reencode_baseline_scan(
    pj: &ParsedJpeg,
    grids: &[Vec<[i16; 64]>],
    dims: &[(usize, usize)],
    pads: &[(u8, u8)],
) -> Result<Vec<u8>, String> {
    let mcu_w = pj.width.div_ceil(pj.h_max * 8);
    let mcu_h = pj.height.div_ceil(pj.v_max * 8);
    let total_mcus = mcu_w * mcu_h;
    let mut bw = JpegBitWriter::with_capacity(total_mcus * 48);
    let mut prev_dc = [0i16; 4];
    let mut mcu_idx = 0usize;
    let mut rst_seq = 0u8;
    let mut pad_idx = 0usize;

    for my in 0..mcu_h {
        for mx in 0..mcu_w {
            for (ci, comp) in pj.comps.iter().enumerate() {
                let dce = &pj.dc_enc[comp.dc_tbl as usize];
                let ace = &pj.ac_enc[comp.ac_tbl as usize];
                let (gw, _) = dims[ci];
                for v in 0..comp.v_samp as usize {
                    for h in 0..comp.h_samp as usize {
                        let bx = mx * (comp.h_samp as usize) + h;
                        let by = my * (comp.v_samp as usize) + v;
                        let blk = &grids[ci][by * gw + bx];

                        let diff = blk[0].wrapping_sub(prev_dc[ci]);
                        prev_dc[ci] = blk[0];
                        let (dcat, dbits) = jpeg_encode_val(diff);
                        bw.write_huff(dce, dcat)?;
                        bw.write_bits(dbits, dcat as u32);

                        let mut last_nz = 0usize;
                        for k in (1..64).rev() {
                            if blk[k] != 0 {
                                last_nz = k;
                                break;
                            }
                        }
                        let mut run = 0u8;
                        for k in 1..=last_nz {
                            let val = blk[k];
                            if val == 0 {
                                run += 1;
                                if run == 16 {
                                    bw.write_huff(ace, 0xF0)?;
                                    run = 0;
                                }
                            } else {
                                let (acat, abits) = jpeg_encode_val(val);
                                bw.write_huff(ace, (run << 4) | acat)?;
                                bw.write_bits(abits, acat as u32);
                                run = 0;
                            }
                        }
                        if last_nz < 63 {
                            bw.write_huff(ace, 0x00)?;
                        }
                    }
                }
            }
            mcu_idx += 1;
            if pj.restart_interval > 0 && mcu_idx < total_mcus && mcu_idx % pj.restart_interval == 0
            {
                let pval = pads.get(pad_idx).map(|x| x.1).unwrap_or(0xFF);
                pad_idx += 1;
                bw.flush_pad(pval);
                bw.out.push(0xFF);
                bw.out.push(0xD0 + (rst_seq & 7));
                rst_seq = rst_seq.wrapping_add(1);
                prev_dc = [0; 4];
            }
        }
    }
    let final_pad = pads.get(pad_idx).map(|x| x.1).unwrap_or(0xFF);
    bw.flush_pad(final_pad);
    Ok(bw.out)
}

pub fn try_scan_jpeg(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 1024 || data[0] != 0xFF || data[1] != 0xD8 {
        return None;
    }
    let pj = parse_baseline_headers(data)?;
    let mcu_w = pj.width.div_ceil(pj.h_max * 8);
    let mcu_h = pj.height.div_ceil(pj.v_max * 8);
    let total_mcus = mcu_w * mcu_h;
    if total_mcus == 0 || total_mcus > 2_000_000 {
        return None;
    }

    let dims: Vec<(usize, usize)> = pj
        .comps
        .iter()
        .map(|c| (mcu_w * c.h_samp as usize, mcu_h * c.v_samp as usize))
        .collect();
    let mut grids: Vec<Vec<[i16; 64]>> = dims
        .iter()
        .map(|&(bw, bh)| vec![[0i16; 64]; bw * bh])
        .collect();

    let mut br = JpegBitReader::new(data, pj.scan_start);
    let mut prev_dc = [0i16; 4];
    let mut mcu_idx = 0usize;
    let mut rst_seq = 0u8;
    let mut pads: Vec<(u8, u8)> = Vec::new();

    for my in 0..mcu_h {
        for mx in 0..mcu_w {
            for (ci, comp) in pj.comps.iter().enumerate() {
                let dcd = &pj.dc_dec[comp.dc_tbl as usize];
                let acd = &pj.ac_dec[comp.ac_tbl as usize];
                let (gw, _) = dims[ci];
                for v in 0..comp.v_samp as usize {
                    for h in 0..comp.h_samp as usize {
                        let bx = mx * (comp.h_samp as usize) + h;
                        let by = my * (comp.v_samp as usize) + v;
                        let blk = &mut grids[ci][by * gw + bx];

                        let dcat = br.decode_huff(dcd).ok()?;
                        if dcat > 11 {
                            return None;
                        }
                        let dbits = br.read_bits(dcat as u32).ok()?;
                        let dc = prev_dc[ci].wrapping_add(jpeg_extend(dbits, dcat));
                        prev_dc[ci] = dc;
                        blk[0] = dc;

                        let mut k = 1usize;
                        while k < 64 {
                            let sym = br.decode_huff(acd).ok()?;
                            if sym == 0x00 {
                                break;
                            }
                            let run = (sym >> 4) as usize;
                            let acat = sym & 0x0F;
                            if acat == 0 {
                                if run == 15 {
                                    k += 16;
                                    continue;
                                } else {
                                    return None;
                                }
                            }
                            if acat > 11 {
                                return None;
                            }
                            k += run;
                            if k >= 64 {
                                return None;
                            }
                            let abits = br.read_bits(acat as u32).ok()?;
                            blk[k] = jpeg_extend(abits, acat);
                            k += 1;
                        }
                    }
                }
            }
            mcu_idx += 1;
            if pj.restart_interval > 0 && mcu_idx < total_mcus && mcu_idx % pj.restart_interval == 0
            {
                let pad = br.finish_segment().ok()?;
                pads.push(pad);
                if br.pos + 2 > data.len()
                    || data[br.pos] != 0xFF
                    || data[br.pos + 1] != 0xD0 + (rst_seq & 7)
                {
                    return None;
                }
                br.pos += 2;
                rst_seq = rst_seq.wrapping_add(1);
                prev_dc = [0; 4];
            }
        }
    }

    let final_pad = br.finish_segment().ok()?;
    pads.push(final_pad);
    let scan_end = br.pos;
    if scan_end + 2 > data.len() || data[scan_end] != 0xFF || data[scan_end + 1] != 0xD9 {
        return None;
    }

    let verify_scan = reencode_baseline_scan(&pj, &grids, &dims, &pads).ok()?;
    if verify_scan != data[pj.scan_start..scan_end] {
        return None;
    }

    let dct_payload = encode_dct_brunsli(&grids, &dims);
    let orig_scan_len = scan_end - pj.scan_start;

    if dct_payload.len() > orig_scan_len * 3 + 1024 {
        return None;
    }

    let prefix = &data[..pj.scan_start];
    let suffix = &data[scan_end..];
    let mut pad_vals = Vec::with_capacity(pads.len());
    for &(_, pv) in &pads {
        pad_vals.push(pv);
    }

    let mut out =
        Vec::with_capacity(48 + prefix.len() + suffix.len() + pad_vals.len() + dct_payload.len());
    out.extend_from_slice(CONTAINER_MAGIC);
    out.extend_from_slice(&0u64.to_le_bytes());
    out.push(KIND_JPEG);
    out.push(0u8);
    out.extend_from_slice(&(data.len() as u64).to_le_bytes());
    write_varint(&mut out, prefix.len());
    out.extend_from_slice(prefix);
    write_varint(&mut out, suffix.len());
    out.extend_from_slice(suffix);
    write_varint(&mut out, pad_vals.len());
    out.extend_from_slice(&pad_vals);
    write_varint(&mut out, dct_payload.len());
    out.extend_from_slice(&dct_payload);
    let total = out.len() as u64;
    out[4..12].copy_from_slice(&total.to_le_bytes());
    Some(out)
}

pub fn reconstruct_jpeg(blob: &[u8]) -> Result<Vec<u8>, String> {
    if blob.len() < 24 || blob[12] != KIND_JPEG {
        return Err("Invalid KIND_JPEG blob".into());
    }
    let orig_len = u64::from_le_bytes(blob[14..22].try_into().unwrap()) as usize;
    let mut pos = 22usize;
    fn take<'a>(blob: &'a [u8], pos: &mut usize) -> Result<&'a [u8], String> {
        let l = read_varint(blob, pos)?;
        if *pos + l > blob.len() {
            return Err("JPEG section truncated".into());
        }
        let s = &blob[*pos..*pos + l];
        *pos += l;
        Ok(s)
    }
    let prefix = take(blob, &mut pos)?;
    let suffix = take(blob, &mut pos)?;
    let pad_vals = take(blob, &mut pos)?;
    let dct_payload = take(blob, &mut pos)?;

    let pj = parse_baseline_headers(prefix).ok_or("JPEG header re-parse failed")?;
    let mcu_w = pj.width.div_ceil(pj.h_max * 8);
    let mcu_h = pj.height.div_ceil(pj.v_max * 8);
    let dims: Vec<(usize, usize)> = pj
        .comps
        .iter()
        .map(|c| (mcu_w * c.h_samp as usize, mcu_h * c.v_samp as usize))
        .collect();
    let grids = decode_dct_brunsli(dct_payload, &dims)?;
    let pads: Vec<(u8, u8)> = pad_vals.iter().map(|&pv| (0, pv)).collect();
    let scan = reencode_baseline_scan(&pj, &grids, &dims, &pads)?;

    let mut out = Vec::with_capacity(orig_len);
    out.extend_from_slice(prefix);
    out.extend_from_slice(&scan);
    out.extend_from_slice(suffix);
    if out.len() != orig_len {
        return Err(format!(
            "JPEG reconstructed length mismatch: {} vs {}",
            out.len(),
            orig_len
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_jpeg_brunsli_rans_bit_exact_and_gain() {
        let dc_bits: [u8; 16] = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
        let dc_vals: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
        let ac_bits: [u8; 16] = [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 125];
        let mut ac_vals: Vec<u8> = vec![
            0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51,
            0x61, 0x07, 0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xA1, 0x08, 0x23, 0x42, 0xB1, 0xC1,
            0x15, 0x52, 0xD1, 0xF0, 0x24, 0x33, 0x62, 0x72, 0x82,
        ];

        for sym in 0x09u8..=0xFF {
            if ac_vals.len() >= 162 {
                break;
            }
            if !ac_vals.contains(&sym) && ((sym & 0x0F) != 0 || sym == 0xF0) {
                ac_vals.push(sym);
            }
        }
        while ac_vals.len() < 162 {
            ac_vals.push(0xFA);
        }

        let mut jpg = Vec::new();
        jpg.extend_from_slice(&[0xFF, 0xD8]);

        jpg.extend_from_slice(&[0xFF, 0xC0, 0x00, 11, 8, 0, 128, 0, 128, 1, 1, 0x11, 0]);

        jpg.extend_from_slice(&[0xFF, 0xC4, 0x00, (2 + 1 + 16 + dc_vals.len()) as u8, 0x00]);
        jpg.extend_from_slice(&dc_bits);
        jpg.extend_from_slice(&dc_vals);

        let ac_seg_len = (2 + 1 + 16 + ac_vals.len()) as u16;
        jpg.extend_from_slice(&[0xFF, 0xC4]);
        jpg.extend_from_slice(&ac_seg_len.to_be_bytes());
        jpg.push(0x10);
        jpg.extend_from_slice(&ac_bits);
        jpg.extend_from_slice(&ac_vals);

        jpg.extend_from_slice(&[0xFF, 0xDD, 0x00, 0x04, 0x00, 16]);

        jpg.extend_from_slice(&[0xFF, 0xDA, 0x00, 8, 1, 1, 0x00, 0, 63, 0]);

        let pj = parse_baseline_headers(&jpg).expect("parse synthetic JPEG header");
        let mut grid = vec![[0i16; 64]; 16 * 16];
        for by in 0..16 {
            for bx in 0..16 {
                let idx = by * 16 + bx;
                grid[idx][0] = (bx as i16) * 8 + (by as i16) * 6 - 100;
                grid[idx][1] = if bx % 2 == 0 { 12 } else { -11 };
                grid[idx][2] = 7 - (by as i16 % 3);
                grid[idx][3] = 3;
                grid[idx][5] = -2;
                grid[idx][9] = 1;
                grid[idx][15] = if (bx + by) % 3 == 0 { 1 } else { 0 };
            }
        }
        let pads = vec![(0u8, 0xFFu8); 17];
        let scan = reencode_baseline_scan(&pj, &[grid], &[(16, 16)], &pads).unwrap();
        jpg.extend_from_slice(&scan);
        jpg.extend_from_slice(&[0xFF, 0xD9]);

        let blob = try_scan_jpeg(&jpg).expect("JPEG Brunsli should parse & self-verify!");
        assert_eq!(reconstruct_jpeg(&blob).unwrap(), jpg);

        let mut eng = crate::models::engine::VelZipEngine::new(42);
        let comp = eng.encode_stream(&blob);
        assert!(
            comp.len() < jpg.len() * 85 / 100,
            "Expected >=15% JPEG compression, got {} vs {}",
            comp.len(),
            jpg.len()
        );
    }
}

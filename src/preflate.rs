use crate::binary_range_coder::{BinaryRangeDecoder64, BinaryRangeEncoder64};

const fn build_crc32_tables() -> [[u32; 256]; 8] {
    let mut tables = [[0u32; 256]; 8];
    let mut i = 0u32;
    while i < 256 {
        let mut c = i;
        let mut j = 0;
        while j < 8 {
            if (c & 1) != 0 {
                c = 0xEDB8_8320 ^ (c >> 1);
            } else {
                c >>= 1;
            }
            j += 1;
        }
        tables[0][i as usize] = c;
        i += 1;
    }
    let mut t = 1usize;
    while t < 8 {
        let mut k = 0usize;
        while k < 256 {
            let prev = tables[t - 1][k];
            tables[t][k] = tables[0][(prev & 0xFF) as usize] ^ (prev >> 8);
            k += 1;
        }
        t += 1;
    }
    tables
}

static CRC32_TABLES: [[u32; 256]; 8] = build_crc32_tables();

pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    let mut chunks = data.chunks_exact(8);
    for c in &mut chunks {
        let lo = u32::from_le_bytes([c[0], c[1], c[2], c[3]]) ^ crc;
        let hi = u32::from_le_bytes([c[4], c[5], c[6], c[7]]);
        crc = CRC32_TABLES[7][(lo & 0xFF) as usize]
            ^ CRC32_TABLES[6][((lo >> 8) & 0xFF) as usize]
            ^ CRC32_TABLES[5][((lo >> 16) & 0xFF) as usize]
            ^ CRC32_TABLES[4][(lo >> 24) as usize]
            ^ CRC32_TABLES[3][(hi & 0xFF) as usize]
            ^ CRC32_TABLES[2][((hi >> 8) & 0xFF) as usize]
            ^ CRC32_TABLES[1][((hi >> 16) & 0xFF) as usize]
            ^ CRC32_TABLES[0][(hi >> 24) as usize];
    }
    for &b in chunks.remainder() {
        crc = CRC32_TABLES[0][((crc ^ b as u32) & 0xFF) as usize] ^ (crc >> 8);
    }
    !crc
}

pub fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65521;
    let mut s1 = 1u32;
    let mut s2 = 0u32;
    for chunk in data.chunks(5552) {
        for &b in chunk {
            s1 += b as u32;
            s2 += s1;
        }
        s1 %= MOD;
        s2 %= MOD;
    }
    (s2 << 16) | s1
}

struct BitReader<'a> {
    data: &'a [u8],
    bit_pos: usize,
    total_bits: usize,
}

impl<'a> BitReader<'a> {
    #[inline]
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            bit_pos: 0,
            total_bits: data.len() * 8,
        }
    }

    #[inline(always)]
    fn bits_left(&self) -> usize {
        self.total_bits.saturating_sub(self.bit_pos)
    }

    #[inline(always)]
    fn read_bits(&mut self, n: u32) -> Result<u32, String> {
        let n_us = n as usize;
        if n_us == 0 {
            return Ok(0);
        }
        if self.bit_pos + n_us > self.total_bits {
            return Err("Deflate EOF".into());
        }
        let byte_i = self.bit_pos >> 3;
        let bit_o = (self.bit_pos & 7) as u32;
        let val = if byte_i + 8 <= self.data.len() {
            let w =
                u64::from_le_bytes(unsafe { *(self.data.as_ptr().add(byte_i) as *const [u8; 8]) });
            ((w >> bit_o) & ((1u64 << n) - 1)) as u32
        } else {
            let mut w = 0u64;
            let rem = self.data.len() - byte_i;
            for k in 0..rem {
                w |= (self.data[byte_i + k] as u64) << (k * 8);
            }
            ((w >> bit_o) & ((1u64 << n) - 1)) as u32
        };
        self.bit_pos += n_us;
        Ok(val)
    }

    #[inline(always)]
    fn peek_16(&self) -> u32 {
        let byte_i = self.bit_pos >> 3;
        let bit_o = (self.bit_pos & 7) as u32;
        if byte_i + 4 <= self.data.len() {
            let w =
                u32::from_le_bytes(unsafe { *(self.data.as_ptr().add(byte_i) as *const [u8; 4]) });
            (w >> bit_o) & 0xFFFF
        } else {
            let b0 = *self.data.get(byte_i).unwrap_or(&0) as u32;
            let b1 = *self.data.get(byte_i + 1).unwrap_or(&0) as u32;
            let b2 = *self.data.get(byte_i + 2).unwrap_or(&0) as u32;
            ((b0 | (b1 << 8) | (b2 << 16)) >> bit_o) & 0xFFFF
        }
    }

    #[inline(always)]
    fn consume(&mut self, n: usize) {
        self.bit_pos += n;
    }

    #[inline]
    fn extract_bit_slice(&self, start_bit: usize, bit_len: usize) -> Vec<u8> {
        let mut out = vec![0u8; (bit_len + 7) >> 3];
        for k in 0..bit_len {
            let src = start_bit + k;
            let bit = (self.data[src >> 3] >> (src & 7)) & 1;
            out[k >> 3] |= bit << (k & 7);
        }
        out
    }
}

struct BitWriter {
    out: Vec<u8>,
    buf: u64,
    nbits: u32,
}

impl BitWriter {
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
        self.buf |= ((val as u64) & ((1u64 << n) - 1)) << self.nbits;
        self.nbits += n;
        while self.nbits >= 8 {
            self.out.push((self.buf & 0xFF) as u8);
            self.buf >>= 8;
            self.nbits -= 8;
        }
    }

    fn write_bit_slice(&mut self, slice: &[u8], bit_len: usize) {
        let full_bytes = bit_len >> 3;
        let rem_bits = (bit_len & 7) as u32;
        for &b in &slice[..full_bytes] {
            self.write_bits(b as u32, 8);
        }
        if rem_bits > 0 {
            self.write_bits(slice[full_bytes] as u32, rem_bits);
        }
    }

    #[inline]
    fn pad_to_byte(&mut self, pad_bits_val: u8) -> u32 {
        let pad = (8 - (self.nbits & 7)) & 7;
        if pad > 0 {
            self.write_bits(pad_bits_val as u32, pad);
        }
        pad
    }

    fn finish(mut self, trail_val: u8) -> Vec<u8> {
        self.pad_to_byte(trail_val);
        self.out
    }
}

const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
const CL_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

#[inline(always)]
fn rev_bits(mut v: u32, len: u8) -> u32 {
    let mut r = 0u32;
    for _ in 0..len {
        r = (r << 1) | (v & 1);
        v >>= 1;
    }
    r
}

struct HuffDec {
    fast: [u16; 1024],
    max_len: u8,
    counts: [u16; 16],
    first_code: [u32; 16],
    first_sym: [u16; 16],
    syms: Vec<u16>,
}

impl HuffDec {
    fn from_lengths(lengths: &[u8]) -> Result<Self, String> {
        let mut counts = [0u16; 16];
        let mut max_len = 0u8;
        let mut total_syms = 0usize;
        for &l in lengths {
            if l > 15 {
                return Err("Huffman len > 15".into());
            }
            if l > 0 {
                counts[l as usize] += 1;
                if l > max_len {
                    max_len = l;
                }
                total_syms += 1;
            }
        }

        if total_syms == 0 {
            return Ok(Self {
                fast: [0; 1024],
                max_len: 0,
                counts,
                first_code: [0; 16],
                first_sym: [0; 16],
                syms: Vec::new(),
            });
        }
        let mut code = 0u32;
        let mut first_code = [0u32; 16];
        let mut first_sym = [0u16; 16];
        let mut offsets = [0u16; 16];
        let mut sym_idx = 0u16;
        for bits in 1..=15usize {
            code <<= 1;
            first_code[bits] = code;
            first_sym[bits] = sym_idx;
            offsets[bits] = sym_idx;
            code += counts[bits] as u32;
            sym_idx += counts[bits];
            if code > (1u32 << bits) {
                return Err("Over-subscribed Huffman tree".into());
            }
        }
        let mut syms = vec![0u16; total_syms];
        let mut fast = [0u16; 1024];
        let mut next_code = first_code;
        for (s, &l) in lengths.iter().enumerate() {
            if l > 0 {
                let lu = l as usize;
                let idx = offsets[lu] as usize;
                syms[idx] = s as u16;
                offsets[lu] += 1;
                let c = next_code[lu];
                next_code[lu] += 1;
                if l <= 10 {
                    let rev = rev_bits(c, l) as usize;
                    let step = 1usize << l;
                    let entry = ((s as u16) << 4) | (l as u16);
                    let mut k = rev;
                    while k < 1024 {
                        fast[k] = entry;
                        k += step;
                    }
                }
            }
        }
        Ok(Self {
            fast,
            max_len,
            counts,
            first_code,
            first_sym,
            syms,
        })
    }

    #[inline(always)]
    fn decode(&self, br: &mut BitReader) -> Result<u16, String> {
        if self.max_len == 0 {
            return Err("Decode on empty Huffman tree".into());
        }
        let peek = br.peek_16();
        let entry = self.fast[(peek & 1023) as usize];
        if entry != 0 {
            let l = (entry & 15) as usize;
            if br.bits_left() < l {
                return Err("Deflate EOF in fast huff".into());
            }
            br.consume(l);
            return Ok(entry >> 4);
        }
        let mut code = 0u32;
        for bits in 1..=(self.max_len as usize) {
            if br.bits_left() == 0 {
                return Err("Deflate EOF in slow huff".into());
            }
            let b = br.read_bits(1)?;
            code = (code << 1) | b;
            let cnt = self.counts[bits] as u32;
            if cnt > 0 && code >= self.first_code[bits] && code - self.first_code[bits] < cnt {
                let idx = self.first_sym[bits] as usize + (code - self.first_code[bits]) as usize;
                return Ok(self.syms[idx]);
            }
        }
        Err("Invalid Huffman code".into())
    }
}

struct HuffEnc {
    codes: Vec<u16>,
    lens: Vec<u8>,
}

impl HuffEnc {
    fn from_lengths(lengths: &[u8]) -> Result<Self, String> {
        let mut counts = [0u16; 16];
        for &l in lengths {
            if l > 15 {
                return Err("Enc Huffman len > 15".into());
            }
            if l > 0 {
                counts[l as usize] += 1;
            }
        }
        let mut next_code = [0u32; 16];
        let mut code = 0u32;
        for bits in 1..=15usize {
            code = (code + counts[bits - 1] as u32) << 1;
            next_code[bits] = code;
        }
        let mut codes = vec![0u16; lengths.len()];
        let mut lens = vec![0u8; lengths.len()];
        for (s, &l) in lengths.iter().enumerate() {
            if l > 0 {
                let c = next_code[l as usize];
                next_code[l as usize] += 1;
                codes[s] = rev_bits(c, l) as u16;
                lens[s] = l;
            }
        }
        Ok(Self { codes, lens })
    }

    #[inline(always)]
    fn write(&self, bw: &mut BitWriter, sym: usize) -> Result<(), String> {
        let l = *self.lens.get(sym).unwrap_or(&0);
        if l == 0 {
            return Err(format!("Symbol {} has zero Huffman length", sym));
        }
        bw.write_bits(self.codes[sym] as u32, l as u32);
        Ok(())
    }
}

fn fixed_lengths() -> ([u8; 288], [u8; 32]) {
    let mut lit = [0u8; 288];
    for i in 0..=143 {
        lit[i] = 8;
    }
    for i in 144..=255 {
        lit[i] = 9;
    }
    for i in 256..=279 {
        lit[i] = 7;
    }
    for i in 280..=287 {
        lit[i] = 8;
    }
    let dist = [5u8; 32];
    (lit, dist)
}

fn parse_dynamic_lengths(br: &mut BitReader) -> Result<(Vec<u8>, Vec<u8>), String> {
    let hlit = br.read_bits(5)? as usize + 257;
    let hdist = br.read_bits(5)? as usize + 1;
    let hclen = br.read_bits(4)? as usize + 4;
    if hlit > 286 || hdist > 30 {
        return Err("Invalid HLIT/HDIST".into());
    }
    let mut cl_lens = [0u8; 19];
    for i in 0..hclen {
        cl_lens[CL_ORDER[i]] = br.read_bits(3)? as u8;
    }
    let cl_dec = HuffDec::from_lengths(&cl_lens)?;
    let total = hlit + hdist;
    let mut all = Vec::with_capacity(total);
    while all.len() < total {
        let sym = cl_dec.decode(br)?;
        match sym {
            0..=15 => all.push(sym as u8),
            16 => {
                let prev = *all.last().ok_or("RLE16 without prev")?;
                let rep = br.read_bits(2)? as usize + 3;
                if all.len() + rep > total {
                    return Err("RLE16 overflow".into());
                }
                for _ in 0..rep {
                    all.push(prev);
                }
            }
            17 => {
                let rep = br.read_bits(3)? as usize + 3;
                if all.len() + rep > total {
                    return Err("RLE17 overflow".into());
                }
                all.resize(all.len() + rep, 0);
            }
            18 => {
                let rep = br.read_bits(7)? as usize + 11;
                if all.len() + rep > total {
                    return Err("RLE18 overflow".into());
                }
                all.resize(all.len() + rep, 0);
            }
            _ => return Err("Invalid CL sym".into()),
        }
    }
    let dist_lens = all.split_off(hlit);
    Ok((all, dist_lens))
}

const fn build_len_sym_lut() -> [u8; 259] {
    let mut lut = [0u8; 259];
    let mut i = 0usize;
    while i < 28 {
        let base = LEN_BASE[i] as usize;
        let eb = LEN_EXTRA[i];
        let span = 1usize << eb;
        let mut k = 0usize;
        while k < span && base + k < 259 {
            lut[base + k] = i as u8;
            k += 1;
        }
        i += 1;
    }
    lut
}
static LEN_SYM_LUT: [u8; 259] = build_len_sym_lut();

#[inline(always)]
fn encode_len_sym(len: u16, is_sym284: bool) -> (usize, u32, u32) {
    if len == 258 {
        if is_sym284 {
            return (284, 31, 5);
        } else {
            return (285, 0, 0);
        }
    }
    let i = LEN_SYM_LUT[len.min(258) as usize] as usize;
    (257 + i, (len - LEN_BASE[i]) as u32, LEN_EXTRA[i] as u32)
}

#[inline(always)]
fn encode_dist_sym(dist: u16) -> (usize, u32, u32) {
    let d = dist.saturating_sub(1) as u32;
    let i = if d < 4 {
        d as usize
    } else {
        let msb = 31 - d.leading_zeros();
        let sub = (d >> (msb - 1)) & 1;
        ((msb << 1) + sub) as usize
    };
    (i, (dist - DIST_BASE[i]) as u32, DIST_EXTRA[i] as u32)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tok {
    Lit,
    Match {
        len: u16,
        dist: u16,
        len258_284: bool,
    },
}

struct BlockRec {
    bfinal: bool,
    btype: u8,
    raw_len: usize,
    pad_cnt: u8,
    pad_val: u8,
    dyn_hdr_bits: usize,
    dyn_hdr_bytes: Vec<u8>,
    tokens: Vec<Tok>,
}

#[derive(Clone, Copy)]
struct Preset {
    lazy: bool,
    insert_all: bool,
    max_chain: usize,
    max_lazy: usize,
    good_len: usize,
    nice_len: usize,
}

const PRESETS: [Preset; 8] = [
    Preset {
        lazy: false,
        insert_all: false,
        max_chain: 8,
        max_lazy: 0,
        good_len: 4,
        nice_len: 16,
    },
    Preset {
        lazy: true,
        insert_all: true,
        max_chain: 96,
        max_lazy: 16,
        good_len: 8,
        nice_len: 128,
    },
    Preset {
        lazy: true,
        insert_all: true,
        max_chain: 256,
        max_lazy: 258,
        good_len: 32,
        nice_len: 258,
    },
    Preset {
        lazy: false,
        insert_all: true,
        max_chain: 48,
        max_lazy: 0,
        good_len: 32,
        nice_len: 258,
    },
    Preset {
        lazy: false,
        insert_all: false,
        max_chain: 0,
        max_lazy: 0,
        good_len: 0,
        nice_len: 0,
    },
    Preset {
        lazy: true,
        insert_all: true,
        max_chain: 64,
        max_lazy: 64,
        good_len: 16,
        nice_len: 128,
    },
    Preset {
        lazy: true,
        insert_all: true,
        max_chain: 16,
        max_lazy: 8,
        good_len: 4,
        nice_len: 32,
    },
    Preset {
        lazy: false,
        insert_all: true,
        max_chain: 8,
        max_lazy: 0,
        good_len: 4,
        nice_len: 16,
    },
];

struct HashChain {
    head: Vec<i32>,
    prev: Vec<i32>,
}

impl HashChain {
    fn new() -> Self {
        Self {
            head: vec![-1i32; 32768],
            prev: vec![-1i32; 32768],
        }
    }

    #[inline]
    fn reset(&mut self) {
        self.head.fill(-1);
        self.prev.fill(-1);
    }

    #[inline(always)]
    fn hash3(raw: &[u8], pos: usize) -> usize {
        unsafe {
            (((*raw.get_unchecked(pos) as usize) << 10)
                ^ ((*raw.get_unchecked(pos + 1) as usize) << 5)
                ^ (*raw.get_unchecked(pos + 2) as usize))
                & 0x7FFF
        }
    }

    #[inline(always)]
    fn insert(&mut self, raw: &[u8], pos: usize) {
        if pos + 2 < raw.len() {
            let h = Self::hash3(raw, pos);
            self.prev[pos & 0x7FFF] = self.head[h];
            self.head[h] = pos as i32;
        }
    }

    #[inline]
    fn best_match(
        &self,
        raw: &[u8],
        pos: usize,
        limit_end: usize,
        max_dist: usize,
        max_chain: usize,
        nice_len: usize,
    ) -> (usize, usize) {
        if max_chain == 0 || pos + 3 > limit_end {
            return (0, 0);
        }
        let max_len = (limit_end - pos).min(258);
        let h = Self::hash3(raw, pos);
        let mut cur = unsafe { *self.head.get_unchecked(h) };
        let min_pos = pos.saturating_sub(max_dist) as i32;
        let mut best_len = 2usize;
        let mut best_dist = 0usize;
        let mut steps = 0usize;
        let p0 = unsafe { *raw.get_unchecked(pos) };
        let p1 = unsafe { *raw.get_unchecked(pos + 1) };
        let p2 = unsafe { *raw.get_unchecked(pos + 2) };
        let mut p_end2 = u16::from_le_bytes(unsafe {
            *(raw.as_ptr().add(pos + best_len - 1) as *const [u8; 2])
        });

        while cur >= min_pos && cur < (pos as i32) && steps < max_chain {
            let p = cur as usize;
            let c_end2 = u16::from_le_bytes(unsafe {
                *(raw.as_ptr().add(p + best_len - 1) as *const [u8; 2])
            });
            if c_end2 == p_end2
                && unsafe {
                    *raw.get_unchecked(p) == p0
                        && *raw.get_unchecked(p + 1) == p1
                        && *raw.get_unchecked(p + 2) == p2
                }
            {
                let mut l = 3usize;
                while l + 8 <= max_len {
                    let a =
                        u64::from_le_bytes(unsafe { *(raw.as_ptr().add(p + l) as *const [u8; 8]) });
                    let b = u64::from_le_bytes(unsafe {
                        *(raw.as_ptr().add(pos + l) as *const [u8; 8])
                    });
                    let diff = a ^ b;
                    if diff != 0 {
                        l += (diff.trailing_zeros() >> 3) as usize;
                        break;
                    }
                    l += 8;
                }
                while l < max_len
                    && unsafe { *raw.get_unchecked(p + l) == *raw.get_unchecked(pos + l) }
                {
                    l += 1;
                }
                if l > best_len {
                    best_len = l;
                    best_dist = pos - p;
                    if best_len >= nice_len || best_len == max_len {
                        break;
                    }
                    p_end2 = u16::from_le_bytes(unsafe {
                        *(raw.as_ptr().add(pos + best_len - 1) as *const [u8; 2])
                    });
                }
            }
            let next = unsafe { *self.prev.get_unchecked(p & 0x7FFF) };
            if next >= cur {
                break;
            }
            cur = next;
            steps += 1;
        }
        if best_len >= 3 {
            (best_len, best_dist)
        } else {
            (0, 0)
        }
    }

    #[inline]
    fn predict(
        &self,
        raw: &[u8],
        pos: usize,
        block_end: usize,
        max_dist: usize,
        pr: Preset,
    ) -> (usize, usize) {
        if pr.max_chain == 0 || pos + 3 > block_end {
            return (0, 0);
        }
        let (bl, bd) = self.best_match(raw, pos, block_end, max_dist, pr.max_chain, pr.nice_len);
        if bl < 3 {
            return (0, 0);
        }
        if pr.lazy && bl < pr.max_lazy && pos + 4 <= block_end {
            let chain2 = if bl >= pr.good_len {
                (pr.max_chain >> 2).max(1)
            } else {
                pr.max_chain
            };
            let (nl, _) = self.best_match(raw, pos + 1, block_end, max_dist, chain2, pr.nice_len);
            if nl > bl {
                return (0, 0);
            }
        }
        (bl, bd)
    }

    #[inline]
    fn find_dist_hop(
        &self,
        raw: &[u8],
        pos: usize,
        min_len: usize,
        max_dist: usize,
        target_dist: usize,
    ) -> Option<usize> {
        if pos + min_len > raw.len() {
            return None;
        }
        let h = Self::hash3(raw, pos);
        let mut cur = self.head[h];
        let min_pos = pos.saturating_sub(max_dist) as i32;
        let mut hop = 0usize;
        let mut steps = 0usize;
        while cur >= min_pos && cur < (pos as i32) && steps < 4096 {
            let p = cur as usize;
            if raw[p] == raw[pos]
                && raw[p + 1] == raw[pos + 1]
                && raw[p + 2] == raw[pos + 2]
                && raw[p + min_len - 1] == raw[pos + min_len - 1]
            {
                let mut ok = true;
                for k in 3..min_len {
                    if raw[p + k] != raw[pos + k] {
                        ok = false;
                        break;
                    }
                }
                if ok {
                    if pos - p == target_dist {
                        return if hop < 64 { Some(hop) } else { None };
                    }
                    hop += 1;
                    if hop >= 64 {
                        return None;
                    }
                }
            }
            let next = self.prev[p & 0x7FFF];
            if next >= cur {
                break;
            }
            cur = next;
            steps += 1;
        }
        None
    }

    #[inline]
    fn resolve_dist_hop(
        &self,
        raw: &[u8],
        pos: usize,
        min_len: usize,
        max_dist: usize,
        target_hop: usize,
    ) -> Result<usize, String> {
        if min_len < 3 || pos.checked_add(min_len).map_or(true, |end| end > raw.len()) {
            return Err("Invalid preflate match bounds".into());
        }
        let h = Self::hash3(raw, pos);
        let mut cur = self.head[h];
        let min_pos = pos.saturating_sub(max_dist) as i32;
        let mut hop = 0usize;
        let mut steps = 0usize;
        while cur >= min_pos && cur < (pos as i32) && steps < 4096 {
            let p = cur as usize;
            if p.checked_add(min_len).map_or(true, |end| end > raw.len()) {
                break;
            }
            if raw[p] == raw[pos]
                && raw[p + 1] == raw[pos + 1]
                && raw[p + 2] == raw[pos + 2]
                && raw[p + min_len - 1] == raw[pos + min_len - 1]
            {
                let mut ok = true;
                for k in 3..min_len {
                    if raw[p + k] != raw[pos + k] {
                        ok = false;
                        break;
                    }
                }
                if ok {
                    if hop == target_hop {
                        return Ok(pos - p);
                    }
                    hop += 1;
                }
            }
            let next = self.prev[p & 0x7FFF];
            if next >= cur {
                break;
            }
            cur = next;
            steps += 1;
        }
        Err("Preflate dist_hop resolution failed".into())
    }

    #[inline]
    fn advance(&mut self, raw: &[u8], pos: usize, consumed: usize, pr: Preset) {
        if consumed == 1 {
            self.insert(raw, pos);
        } else if pr.insert_all || consumed <= 4 {
            for k in 0..consumed {
                self.insert(raw, pos + k);
            }
        } else {
            self.insert(raw, pos);
        }
    }
}

#[derive(Clone, Copy)]
struct AP(u16);

impl AP {
    #[inline(always)]
    fn p12(self) -> u32 {
        ((self.0 >> 4) as u32).clamp(1, 4095)
    }

    #[inline(always)]
    fn upd(&mut self, bit: u8, rate: u32) {
        let p = self.0 as i32;
        let t = if bit != 0 { 65535i32 } else { 0i32 };
        self.0 = (p + ((t - p) >> rate)).clamp(16, 65520) as u16;
    }
}

struct ResModel {
    mis: [AP; 4],
    act_lit: [AP; 2],
    len_same: [AP; 2],
    dist_same: [AP; 2],
    hop_ok: [AP; 2],
    len258_284: AP,
    unary: [AP; 32],
    raw_bit: AP,
}

impl ResModel {
    fn new() -> Self {
        Self {
            mis: [AP(8192); 4],
            act_lit: [AP(32768); 2],
            len_same: [AP(40960); 2],
            dist_same: [AP(40960); 2],
            hop_ok: [AP(52000); 2],
            len258_284: AP(256),
            unary: [AP(24576); 32],
            raw_bit: AP(32768),
        }
    }

    fn enc_exp_golomb(&mut self, enc: &mut BinaryRangeEncoder64, val: u32) {
        let v = val + 1;
        let bits = 31 - v.leading_zeros();
        for k in 0..bits {
            let idx = (k as usize).min(31);
            enc.encode_bit(self.unary[idx].p12(), 1);
            self.unary[idx].upd(1, 4);
        }
        let idx = (bits as usize).min(31);
        enc.encode_bit(self.unary[idx].p12(), 0);
        self.unary[idx].upd(0, 4);
        for b in (0..bits).rev() {
            let bit = ((v >> b) & 1) as u8;
            enc.encode_bit(self.raw_bit.p12(), bit);
        }
    }

    fn dec_exp_golomb(&mut self, dec: &mut BinaryRangeDecoder64) -> u32 {
        let mut bits = 0u32;
        loop {
            let idx = (bits as usize).min(31);
            let b = dec.decode_bit(self.unary[idx].p12());
            self.unary[idx].upd(b, 4);
            if b == 0 || bits >= 20 {
                break;
            }
            bits += 1;
        }
        let mut v = 1u32 << bits;
        for b in (0..bits).rev() {
            let bit = dec.decode_bit(self.raw_bit.p12()) as u32;
            v |= bit << b;
        }
        v - 1
    }

    fn enc_fixed(&mut self, enc: &mut BinaryRangeEncoder64, val: u32, nbits: u32) {
        for b in (0..nbits).rev() {
            enc.encode_bit(2048, ((val >> b) & 1) as u8);
        }
    }

    fn dec_fixed(&mut self, dec: &mut BinaryRangeDecoder64, nbits: u32) -> u32 {
        let mut v = 0u32;
        for _ in 0..nbits {
            v = (v << 1) | (dec.decode_bit(2048) as u32);
        }
        v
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
            return Err("Preflate varint EOF".into());
        }
        let b = data[*pos];
        *pos += 1;
        res |= ((b & 0x7F) as usize) << shift;
        if (b & 0x80) == 0 {
            return Ok(res);
        }
        shift += 7;
        if shift > 56 {
            return Err("Preflate varint overflow".into());
        }
    }
}

pub struct PreflateResult {
    pub raw: Vec<u8>,
    pub meta: Vec<u8>,
    pub consumed: usize,
}

const MAX_INFLATE_BYTES: usize = 64 * 1024 * 1024;

pub fn preflate_deflate(deflate: &[u8], expected_raw_cap: usize) -> Result<PreflateResult, String> {
    let mut br = BitReader::new(deflate);
    let mut raw = Vec::with_capacity(expected_raw_cap.min(1 << 20));
    let mut blocks: Vec<BlockRec> = Vec::new();
    let mut max_dist_seen: u16 = 1;
    let (fix_lit_lens, fix_dist_lens) = fixed_lengths();
    let fix_lit_dec = HuffDec::from_lengths(&fix_lit_lens)?;
    let fix_dist_dec = HuffDec::from_lengths(&fix_dist_lens)?;

    loop {
        let bfinal = br.read_bits(1)? != 0;
        let btype = br.read_bits(2)? as u8;
        match btype {
            0 => {
                let pad_cnt = ((8 - (br.bit_pos & 7)) & 7) as u8;
                let pad_val = br.read_bits(pad_cnt as u32)? as u8;
                let len = br.read_bits(16)? as u16;
                let nlen = br.read_bits(16)? as u16;
                if len != !nlen {
                    return Err("Stored block LEN/NLEN mismatch".into());
                }
                let byte_pos = br.bit_pos >> 3;
                let len_us = len as usize;
                if byte_pos + len_us > deflate.len() {
                    return Err("Stored block truncated".into());
                }
                if raw.len() + len_us > MAX_INFLATE_BYTES {
                    return Err("Inflate size guard exceeded".into());
                }
                raw.extend_from_slice(&deflate[byte_pos..byte_pos + len_us]);
                br.bit_pos += len_us * 8;
                blocks.push(BlockRec {
                    bfinal,
                    btype: 0,
                    raw_len: len_us,
                    pad_cnt,
                    pad_val,
                    dyn_hdr_bits: 0,
                    dyn_hdr_bytes: Vec::new(),
                    tokens: Vec::new(),
                });
            }
            1 | 2 => {
                let mut dyn_hdr_bits = 0usize;
                let mut dyn_hdr_bytes = Vec::new();
                let dyn_trees = if btype == 2 {
                    let hdr_start = br.bit_pos;
                    let (ll, dl) = parse_dynamic_lengths(&mut br)?;
                    dyn_hdr_bits = br.bit_pos - hdr_start;
                    dyn_hdr_bytes = br.extract_bit_slice(hdr_start, dyn_hdr_bits);
                    Some((HuffDec::from_lengths(&ll)?, HuffDec::from_lengths(&dl)?))
                } else {
                    None
                };
                let (lit_dec, dist_dec) = match &dyn_trees {
                    Some((l, d)) => (l, d),
                    None => (&fix_lit_dec, &fix_dist_dec),
                };

                let raw_start = raw.len();
                let mut tokens = Vec::new();
                loop {
                    let sym = lit_dec.decode(&mut br)?;
                    if sym < 256 {
                        if raw.len() + 1 > MAX_INFLATE_BYTES {
                            return Err("Inflate size guard exceeded".into());
                        }
                        raw.push(sym as u8);
                        tokens.push(Tok::Lit);
                    } else if sym == 256 {
                        break;
                    } else if sym <= 285 {
                        let li = (sym - 257) as usize;
                        let eb = LEN_EXTRA[li] as u32;
                        let extra = br.read_bits(eb)? as u16;
                        let len = LEN_BASE[li] + extra;
                        let len258_284 = sym == 284 && extra == 31;

                        let dsym = dist_dec.decode(&mut br)? as usize;
                        if dsym >= 30 {
                            return Err("Invalid distance symbol".into());
                        }
                        let deb = DIST_EXTRA[dsym] as u32;
                        let dextra = br.read_bits(deb)? as u16;
                        let dist = DIST_BASE[dsym] + dextra;
                        if dist == 0 || (dist as usize) > raw.len() {
                            return Err("Invalid back-reference distance".into());
                        }
                        if dist > max_dist_seen {
                            max_dist_seen = dist;
                        }
                        if raw.len() + (len as usize) > MAX_INFLATE_BYTES {
                            return Err("Inflate size guard exceeded".into());
                        }
                        let du = dist as usize;
                        let lu = len as usize;
                        if du >= lu {
                            let cur = raw.len();
                            raw.resize(cur + lu, 0);
                            raw.copy_within(cur - du..cur - du + lu, cur);
                        } else if du == 1 {
                            let b = raw[raw.len() - 1];
                            raw.resize(raw.len() + lu, b);
                        } else {
                            for _ in 0..lu {
                                let b = raw[raw.len() - du];
                                raw.push(b);
                            }
                        }
                        tokens.push(Tok::Match {
                            len,
                            dist,
                            len258_284,
                        });
                    } else {
                        return Err("Invalid litlen symbol".into());
                    }
                }
                blocks.push(BlockRec {
                    bfinal,
                    btype,
                    raw_len: raw.len() - raw_start,
                    pad_cnt: 0,
                    pad_val: 0,
                    dyn_hdr_bits,
                    dyn_hdr_bytes,
                    tokens,
                });
            }
            _ => return Err("Invalid Deflate BTYPE=3".into()),
        }
        if bfinal {
            break;
        }
    }

    let trail_cnt = ((8 - (br.bit_pos & 7)) & 7) as u8;
    let trail_val = if trail_cnt > 0 {
        br.read_bits(trail_cnt as u32)? as u8
    } else {
        0
    };
    let consumed = br.bit_pos >> 3;

    let max_dist_us = (max_dist_seen as usize).max(1);
    let mut best_preset = 1usize;
    let mut best_mis = usize::MAX;
    let mut hc = HashChain::new();
    for &pid in &[1usize, 6, 0, 5, 7, 3, 4] {
        if pid >= PRESETS.len() {
            continue;
        }
        let pr = PRESETS[pid];
        hc.reset();
        let mut pos = 0usize;
        let mut checked = 0usize;
        let mut mis = 0usize;
        'probe: for blk in &blocks {
            let blk_end = pos + blk.raw_len;
            if blk.btype == 0 {
                for k in 0..blk.raw_len {
                    hc.insert(&raw, pos + k);
                }
                pos = blk_end;
                continue;
            }
            for &tok in &blk.tokens {
                let (pl, pd) = hc.predict(&raw, pos, blk_end, max_dist_us, pr);
                let matched = match tok {
                    Tok::Lit => pl == 0,
                    Tok::Match { len, dist, .. } => pl == len as usize && pd == dist as usize,
                };
                if !matched {
                    mis += 1;
                }
                let step = match tok {
                    Tok::Lit => 1,
                    Tok::Match { len, .. } => len as usize,
                };
                hc.advance(&raw, pos, step, pr);
                pos += step;
                checked += 1;
                if checked >= 768 {
                    break 'probe;
                }
            }
        }
        if mis < best_mis {
            best_mis = mis;
            best_preset = pid;
            if checked > 0 && mis * 100 <= checked * 2 {
                break;
            }
        }
    }

    let pr = PRESETS[best_preset];
    hc.reset();
    let mut rm = ResModel::new();
    let mut enc = BinaryRangeEncoder64::with_capacity(consumed / 8 + 64);
    let mut pos = 0usize;
    let mut prev_mis = 0usize;

    for blk in &blocks {
        let blk_end = pos + blk.raw_len;
        if blk.btype == 0 {
            for k in 0..blk.raw_len {
                hc.insert(&raw, pos + k);
            }
            pos = blk_end;
            continue;
        }
        for &tok in &blk.tokens {
            let (pl, pd) = hc.predict(&raw, pos, blk_end, max_dist_us, pr);
            let pred_m = (pl >= 3) as usize;
            let exact = match tok {
                Tok::Lit => pl == 0,
                Tok::Match { len, dist, .. } => pl == len as usize && pd == dist as usize,
            };
            let mctx = (pred_m << 1) | prev_mis;
            let mis_bit = (!exact) as u8;
            enc.encode_bit(rm.mis[mctx].p12(), mis_bit);
            rm.mis[mctx].upd(mis_bit, 4);

            if !exact {
                match tok {
                    Tok::Lit => {
                        enc.encode_bit(rm.act_lit[prev_mis].p12(), 1);
                        rm.act_lit[prev_mis].upd(1, 4);
                    }
                    Tok::Match { len, dist, .. } => {
                        if pred_m != 0 {
                            enc.encode_bit(rm.act_lit[prev_mis].p12(), 0);
                            rm.act_lit[prev_mis].upd(0, 4);
                            let ls = (len as usize == pl) as u8;
                            enc.encode_bit(rm.len_same[prev_mis].p12(), ls);
                            rm.len_same[prev_mis].upd(ls, 4);
                            if ls == 0 {
                                let diff = (pl as i32) - (len as i32);
                                let zz = ((diff << 1) ^ (diff >> 31)) as u32;
                                rm.enc_exp_golomb(&mut enc, zz);
                            }
                            let ds = (dist as usize == pd) as u8;
                            enc.encode_bit(rm.dist_same[prev_mis].p12(), ds);
                            rm.dist_same[prev_mis].upd(ds, 4);
                            if ds == 0 {
                                if let Some(hop) = hc.find_dist_hop(
                                    &raw,
                                    pos,
                                    len as usize,
                                    max_dist_us,
                                    dist as usize,
                                ) {
                                    enc.encode_bit(rm.hop_ok[1].p12(), 1);
                                    rm.hop_ok[1].upd(1, 4);
                                    rm.enc_exp_golomb(&mut enc, hop as u32);
                                } else {
                                    enc.encode_bit(rm.hop_ok[1].p12(), 0);
                                    rm.hop_ok[1].upd(0, 4);
                                    rm.enc_fixed(&mut enc, (dist - 1) as u32, 15);
                                }
                            }
                        } else {
                            rm.enc_exp_golomb(&mut enc, (len - 3) as u32);
                            if let Some(hop) = hc.find_dist_hop(
                                &raw,
                                pos,
                                len as usize,
                                max_dist_us,
                                dist as usize,
                            ) {
                                enc.encode_bit(rm.hop_ok[0].p12(), 1);
                                rm.hop_ok[0].upd(1, 4);
                                rm.enc_exp_golomb(&mut enc, hop as u32);
                            } else {
                                enc.encode_bit(rm.hop_ok[0].p12(), 0);
                                rm.hop_ok[0].upd(0, 4);
                                rm.enc_fixed(&mut enc, (dist - 1) as u32, 15);
                            }
                        }
                    }
                }
            }
            if let Tok::Match {
                len: 258,
                len258_284,
                ..
            } = tok
            {
                let b = len258_284 as u8;
                enc.encode_bit(rm.len258_284.p12(), b);
                rm.len258_284.upd(b, 4);
            }
            let step = match tok {
                Tok::Lit => 1,
                Tok::Match { len, .. } => len as usize,
            };
            hc.advance(&raw, pos, step, pr);
            pos += step;
            prev_mis = mis_bit as usize;
        }
    }
    let res_bytes = enc.finish();

    let mut meta = Vec::with_capacity(res_bytes.len() + blocks.len() * 80 + 16);
    let has_nz_trail = trail_val != 0;
    let flags = (best_preset as u8) | ((has_nz_trail as u8) << 3) | ((trail_cnt & 7) << 4);
    meta.push(flags);
    if has_nz_trail {
        meta.push(trail_val);
    }
    meta.extend_from_slice(&max_dist_seen.to_le_bytes());
    write_varint(&mut meta, blocks.len());
    for blk in &blocks {
        let has_nz_pad = blk.btype == 0 && blk.pad_val != 0;
        let bh = (blk.bfinal as u8)
            | ((blk.btype & 3) << 1)
            | ((has_nz_pad as u8) << 3)
            | ((blk.pad_cnt & 7) << 4);
        meta.push(bh);
        write_varint(&mut meta, blk.raw_len);
        if has_nz_pad {
            meta.push(blk.pad_val);
        }
        if blk.btype == 2 {
            write_varint(&mut meta, blk.dyn_hdr_bits);
            meta.extend_from_slice(&blk.dyn_hdr_bytes);
        }
    }
    write_varint(&mut meta, res_bytes.len());
    meta.extend_from_slice(&res_bytes);

    {
        let (fix_ll, fix_dl) = fixed_lengths();
        let fix_lenc = HuffEnc::from_lengths(&fix_ll)?;
        let fix_denc = HuffEnc::from_lengths(&fix_dl)?;
        let mut bw = BitWriter::with_capacity(consumed + 8);
        let mut vpos = 0usize;
        for blk in &blocks {
            bw.write_bits(blk.bfinal as u32, 1);
            bw.write_bits(blk.btype as u32, 2);
            match blk.btype {
                0 => {
                    bw.pad_to_byte(blk.pad_val);
                    let l16 = blk.raw_len as u16;
                    bw.write_bits(l16 as u32, 16);
                    bw.write_bits((!l16) as u32, 16);
                    for k in 0..blk.raw_len {
                        bw.write_bits(raw[vpos + k] as u32, 8);
                    }
                    vpos += blk.raw_len;
                }
                1 | 2 => {
                    let dyn_encs = if blk.btype == 2 {
                        bw.write_bit_slice(&blk.dyn_hdr_bytes, blk.dyn_hdr_bits);
                        let mut hbr = BitReader::new(&blk.dyn_hdr_bytes);
                        let (ll, dl) = parse_dynamic_lengths(&mut hbr)?;
                        Some((HuffEnc::from_lengths(&ll)?, HuffEnc::from_lengths(&dl)?))
                    } else {
                        None
                    };
                    let (le, de) = match &dyn_encs {
                        Some((l, d)) => (l, d),
                        None => (&fix_lenc, &fix_denc),
                    };
                    for &tok in &blk.tokens {
                        match tok {
                            Tok::Lit => {
                                le.write(&mut bw, raw[vpos] as usize)?;
                                vpos += 1;
                            }
                            Tok::Match {
                                len,
                                dist,
                                len258_284,
                            } => {
                                let (ls, lx, lb) = encode_len_sym(len, len258_284);
                                le.write(&mut bw, ls)?;
                                bw.write_bits(lx, lb);
                                let (ds, dx, db) = encode_dist_sym(dist);
                                de.write(&mut bw, ds)?;
                                bw.write_bits(dx, db);
                                vpos += len as usize;
                            }
                        }
                    }
                    le.write(&mut bw, 256)?;
                }
                _ => return Err("Invalid block btype in self-verify".into()),
            }
        }
        let check = bw.finish(trail_val);
        if check != deflate[..consumed] {
            return Err("Preflate bitstream self-verification mismatch".into());
        }
    }

    Ok(PreflateResult {
        raw,
        meta,
        consumed,
    })
}

pub fn reconstruct_deflate(raw: &[u8], meta: &[u8]) -> Result<Vec<u8>, String> {
    if meta.len() < 4 {
        return Err("Truncated PreflateMeta".into());
    }
    let flags = meta[0];
    let preset_id = (flags & 7) as usize;
    if preset_id >= PRESETS.len() {
        return Err("Invalid Preflate preset".into());
    }
    let has_nz_trail = (flags & 8) != 0;
    let mut mp = 1usize;
    let trail_val = if has_nz_trail {
        let v = *meta.get(mp).ok_or("Truncated trail_val")?;
        mp += 1;
        v
    } else {
        0
    };
    if mp + 2 > meta.len() {
        return Err("Truncated max_dist".into());
    }
    let max_dist = u16::from_le_bytes([meta[mp], meta[mp + 1]]) as usize;
    mp += 2;
    let num_blocks = read_varint(meta, &mut mp)?;

    struct DecBlk<'a> {
        bfinal: bool,
        btype: u8,
        raw_len: usize,
        pad_val: u8,
        dyn_hdr_bits: usize,
        dyn_hdr_bytes: &'a [u8],
    }

    let mut blks = Vec::with_capacity(num_blocks.min(meta.len().saturating_sub(mp)));
    for _ in 0..num_blocks {
        if mp >= meta.len() {
            return Err("Truncated block hdr".into());
        }
        let bh = meta[mp];
        mp += 1;
        let bfinal = (bh & 1) != 0;
        let btype = (bh >> 1) & 3;
        let has_nz_pad = (bh & 8) != 0;
        let raw_len = read_varint(meta, &mut mp)?;
        let pad_val = if has_nz_pad {
            let v = *meta.get(mp).ok_or("Truncated pad_val")?;
            mp += 1;
            v
        } else {
            0
        };
        let (dyn_hdr_bits, dyn_hdr_bytes) = if btype == 2 {
            let bl = read_varint(meta, &mut mp)?;
            let nb = bl.checked_add(7).ok_or("Overflow dyn_hdr")? >> 3;
            if mp.checked_add(nb).map_or(true, |end| end > meta.len()) {
                return Err("Truncated dyn_hdr".into());
            }
            let sl = &meta[mp..mp + nb];
            mp += nb;
            (bl, sl)
        } else {
            (0, &[][..])
        };
        blks.push(DecBlk {
            bfinal,
            btype,
            raw_len,
            pad_val,
            dyn_hdr_bits,
            dyn_hdr_bytes,
        });
    }

    let res_len = read_varint(meta, &mut mp)?;
    if mp.checked_add(res_len).map_or(true, |end| end > meta.len()) {
        return Err("Truncated residual stream".into());
    }
    let mut dec = BinaryRangeDecoder64::new(&meta[mp..mp + res_len]);

    let (fix_ll, fix_dl) = fixed_lengths();
    let fix_lit_enc = HuffEnc::from_lengths(&fix_ll)?;
    let fix_dist_enc = HuffEnc::from_lengths(&fix_dl)?;

    let pr = PRESETS[preset_id];
    let mut hc = HashChain::new();
    let mut rm = ResModel::new();
    let mut bw = BitWriter::with_capacity(raw.len() / 2 + 64);
    let mut pos = 0usize;
    let mut prev_mis = 0usize;

    for blk in &blks {
        bw.write_bits(blk.bfinal as u32, 1);
        bw.write_bits(blk.btype as u32, 2);
        let blk_end = pos
            .checked_add(blk.raw_len)
            .ok_or("Block raw_len overflow")?;
        if blk_end > raw.len() {
            return Err("Block raw_len exceeds raw buffer".into());
        }
        match blk.btype {
            0 => {
                bw.pad_to_byte(blk.pad_val);
                let len16 = blk.raw_len as u16;
                bw.write_bits(len16 as u32, 16);
                bw.write_bits((!len16) as u32, 16);
                for k in 0..blk.raw_len {
                    bw.write_bits(raw[pos + k] as u32, 8);
                    hc.insert(raw, pos + k);
                }
                pos = blk_end;
            }
            1 | 2 => {
                let dyn_encs = if blk.btype == 2 {
                    bw.write_bit_slice(blk.dyn_hdr_bytes, blk.dyn_hdr_bits);
                    let mut hbr = BitReader::new(blk.dyn_hdr_bytes);
                    let (ll, dl) = parse_dynamic_lengths(&mut hbr)?;
                    Some((HuffEnc::from_lengths(&ll)?, HuffEnc::from_lengths(&dl)?))
                } else {
                    None
                };
                let (lit_enc, dist_enc) = match &dyn_encs {
                    Some((l, d)) => (l, d),
                    None => (&fix_lit_enc, &fix_dist_enc),
                };

                while pos < blk_end {
                    let (pl, pd) = hc.predict(raw, pos, blk_end, max_dist.max(1), pr);
                    let pred_m = (pl >= 3) as usize;
                    let mctx = (pred_m << 1) | prev_mis;
                    let mis_bit = dec.decode_bit(rm.mis[mctx].p12());
                    rm.mis[mctx].upd(mis_bit, 4);

                    let (is_match, a_len, a_dist) = if mis_bit == 0 {
                        (pred_m != 0, pl, pd)
                    } else if pred_m != 0 {
                        let is_lit = dec.decode_bit(rm.act_lit[prev_mis].p12());
                        rm.act_lit[prev_mis].upd(is_lit, 4);
                        if is_lit != 0 {
                            (false, 0, 0)
                        } else {
                            let ls = dec.decode_bit(rm.len_same[prev_mis].p12());
                            rm.len_same[prev_mis].upd(ls, 4);
                            let len = if ls != 0 {
                                pl
                            } else {
                                let zz = rm.dec_exp_golomb(&mut dec);
                                let diff = ((zz >> 1) as i32) ^ (-((zz & 1) as i32));
                                let signed_len = (pl as i64) - (diff as i64);
                                if !(3..=258).contains(&signed_len) {
                                    return Err("Invalid preflate decoded match length".into());
                                }
                                signed_len as usize
                            };
                            let ds = dec.decode_bit(rm.dist_same[prev_mis].p12());
                            rm.dist_same[prev_mis].upd(ds, 4);
                            let dist = if ds != 0 {
                                pd
                            } else {
                                let hok = dec.decode_bit(rm.hop_ok[1].p12());
                                rm.hop_ok[1].upd(hok, 4);
                                if hok != 0 {
                                    let hop = rm.dec_exp_golomb(&mut dec) as usize;
                                    hc.resolve_dist_hop(raw, pos, len, max_dist.max(1), hop)?
                                } else {
                                    (rm.dec_fixed(&mut dec, 15) + 1) as usize
                                }
                            };
                            (true, len, dist)
                        }
                    } else {
                        let len = rm.dec_exp_golomb(&mut dec) as usize + 3;
                        let hok = dec.decode_bit(rm.hop_ok[0].p12());
                        rm.hop_ok[0].upd(hok, 4);
                        let dist = if hok != 0 {
                            let hop = rm.dec_exp_golomb(&mut dec) as usize;
                            hc.resolve_dist_hop(raw, pos, len, max_dist.max(1), hop)?
                        } else {
                            (rm.dec_fixed(&mut dec, 15) + 1) as usize
                        };
                        (true, len, dist)
                    };

                    if is_match {
                        if !(3..=258).contains(&a_len)
                            || !(1..=32768).contains(&a_dist)
                            || pos.checked_add(a_len).map_or(true, |end| end > blk_end)
                        {
                            return Err("Invalid preflate match parameters".into());
                        }
                        let is_284 = if a_len == 258 {
                            let b = dec.decode_bit(rm.len258_284.p12());
                            rm.len258_284.upd(b, 4);
                            b != 0
                        } else {
                            false
                        };
                        let (lsym, lex, leb) = encode_len_sym(a_len as u16, is_284);
                        lit_enc.write(&mut bw, lsym)?;
                        bw.write_bits(lex, leb);
                        let (dsym, dex, deb) = encode_dist_sym(a_dist as u16);
                        dist_enc.write(&mut bw, dsym)?;
                        bw.write_bits(dex, deb);
                        hc.advance(raw, pos, a_len, pr);
                        pos += a_len;
                    } else {
                        lit_enc.write(&mut bw, raw[pos] as usize)?;
                        hc.advance(raw, pos, 1, pr);
                        pos += 1;
                    }
                    prev_mis = mis_bit as usize;
                }
                lit_enc.write(&mut bw, 256)?;
            }
            _ => return Err("Invalid DecBlk btype".into()),
        }
    }

    Ok(bw.finish(trail_val))
}

pub fn preflate_zlib(zlib_slice: &[u8]) -> Result<PreflateResult, String> {
    if zlib_slice.len() < 7 {
        return Err("Too short for zlib".into());
    }
    let cmf = zlib_slice[0];
    let flg = zlib_slice[1];
    if (cmf & 0x0F) != 8 || (cmf >> 4) > 7 || (flg & 0x20) != 0 {
        return Err("Not standard zlib header".into());
    }
    if ((((cmf as u16) << 8) | (flg as u16)) % 31) != 0 {
        return Err("Zlib FCHECK failed".into());
    }
    let res = preflate_deflate(&zlib_slice[2..], zlib_slice.len() * 3)?;
    let adler_off = 2 + res.consumed;
    if adler_off + 4 > zlib_slice.len() {
        return Err("Truncated zlib adler32".into());
    }
    let stored_adler = u32::from_be_bytes(zlib_slice[adler_off..adler_off + 4].try_into().unwrap());
    if adler32(&res.raw) != stored_adler {
        return Err("Zlib Adler-32 mismatch".into());
    }
    let mut meta = Vec::with_capacity(2 + res.meta.len());
    meta.push(cmf);
    meta.push(flg);
    meta.extend_from_slice(&res.meta);
    Ok(PreflateResult {
        raw: res.raw,
        meta,
        consumed: adler_off + 4,
    })
}

pub fn reconstruct_zlib(raw: &[u8], meta: &[u8]) -> Result<Vec<u8>, String> {
    if meta.len() < 3 {
        return Err("Truncated zlib preflate meta".into());
    }
    let cmf = meta[0];
    let flg = meta[1];
    let deflate = reconstruct_deflate(raw, &meta[2..])?;
    let a = adler32(raw);
    let mut out = Vec::with_capacity(2 + deflate.len() + 4);
    out.push(cmf);
    out.push(flg);
    out.extend_from_slice(&deflate);
    out.extend_from_slice(&a.to_be_bytes());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_fixed_deflate(raw: &[u8]) -> Vec<u8> {
        let (ll, dl) = fixed_lengths();
        let lenc = HuffEnc::from_lengths(&ll).unwrap();
        let denc = HuffEnc::from_lengths(&dl).unwrap();
        let mut bw = BitWriter::with_capacity(raw.len());
        bw.write_bits(1, 1);
        bw.write_bits(1, 2);
        let mut i = 0usize;
        while i < raw.len() {
            let mut bl = 0usize;
            let mut bd = 0usize;
            let start = i.saturating_sub(4096);
            for p in start..i {
                let mut l = 0usize;
                while i + l < raw.len() && l < 258 && raw[p + l] == raw[i + l] {
                    l += 1;
                }
                if l > bl {
                    bl = l;
                    bd = i - p;
                }
            }
            if bl >= 4 {
                let (ls, lx, lb) = encode_len_sym(bl as u16, false);
                lenc.write(&mut bw, ls).unwrap();
                bw.write_bits(lx, lb);
                let (ds, dx, db) = encode_dist_sym(bd as u16);
                denc.write(&mut bw, ds).unwrap();
                bw.write_bits(dx, db);
                i += bl;
            } else {
                lenc.write(&mut bw, raw[i] as usize).unwrap();
                i += 1;
            }
        }
        lenc.write(&mut bw, 256).unwrap();
        bw.finish(0)
    }

    #[test]
    fn test_crc32_and_adler32_vectors() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
    }

    #[test]
    fn test_preflate_deflate_and_zlib_bit_exact() {
        let raw =
            b"BT /F1 12 Tf 72 720 Td (VelZip Preflate lossless test 12345!) Tj ET\n".repeat(80);
        let defl = make_fixed_deflate(&raw);
        let res = preflate_deflate(&defl, raw.len()).unwrap();
        assert_eq!(res.raw, raw);
        assert_eq!(res.consumed, defl.len());

        assert!(
            res.meta.len() < defl.len(),
            "meta={} vs defl={}",
            res.meta.len(),
            defl.len()
        );
        assert_eq!(reconstruct_deflate(&res.raw, &res.meta).unwrap(), defl);

        let mut z = vec![0x78, 0x9C];
        z.extend_from_slice(&defl);
        z.extend_from_slice(&adler32(&raw).to_be_bytes());
        let zres = preflate_zlib(&z).unwrap();
        assert_eq!(zres.raw, raw);
        assert_eq!(zres.consumed, z.len());
        assert_eq!(reconstruct_zlib(&zres.raw, &zres.meta).unwrap(), z);
    }
}

pub const BIT_PROB_BITS: u32 = 12;
pub const BIT_PROB_SCALE: u32 = 1 << BIT_PROB_BITS;
const RC_TOP: u64 = 1u64 << 56;
const LOW_MASK: u64 = 0x00FF_FFFF_FFFF_FFFF;

pub struct BinaryRangeEncoder64 {
    low: u64,
    range: u64,
    cache: u8,
    cache_size: u64,
    has_cache: bool,
    out: Vec<u8>,
}

impl BinaryRangeEncoder64 {
    pub fn with_capacity(cap: usize) -> Self {
        Self {
            low: 0,
            range: u64::MAX,
            cache: 0,
            cache_size: 0,
            has_cache: false,
            out: Vec::with_capacity(cap),
        }
    }

    #[inline(always)]
    pub fn encode_bit(&mut self, p1: u32, bit: u8) {
        let p = p1.clamp(1, BIT_PROB_SCALE - 1) as u64;
        let mid = (self.range >> BIT_PROB_BITS) * p;
        if bit != 0 {
            self.range = mid;
        } else {
            let (new_low, carry) = self.low.overflowing_add(mid);
            self.low = new_low;
            if carry {
                if self.has_cache {
                    self.out.push(self.cache.wrapping_add(1));
                    for _ in 1..self.cache_size {
                        self.out.push(0x00);
                    }
                    self.cache_size = 0;
                    self.has_cache = false;
                } else {
                    self.out.push(1);
                }
            }
            self.range -= mid;
        }
        while self.range < RC_TOP {
            let top = (self.low >> 56) as u8;
            if !self.has_cache {
                self.cache = top;
                self.cache_size = 1;
                self.has_cache = true;
            } else if top != 0xFF {
                self.out.push(self.cache);
                for _ in 1..self.cache_size {
                    self.out.push(0xFF);
                }
                self.cache = top;
                self.cache_size = 1;
            } else {
                self.cache_size += 1;
            }
            self.low = (self.low & LOW_MASK) << 8;
            self.range <<= 8;
        }
    }

    pub fn finish(mut self) -> Vec<u8> {
        for _ in 0..8 {
            let top = (self.low >> 56) as u8;
            if !self.has_cache {
                self.cache = top;
                self.cache_size = 1;
                self.has_cache = true;
            } else if top != 0xFF {
                self.out.push(self.cache);
                for _ in 1..self.cache_size {
                    self.out.push(0xFF);
                }
                self.cache = top;
                self.cache_size = 1;
            } else {
                self.cache_size += 1;
            }
            self.low = (self.low & LOW_MASK) << 8;
        }
        if self.has_cache {
            self.out.push(self.cache);
            for _ in 1..self.cache_size {
                self.out.push(0xFF);
            }
        }
        self.out
    }
}

pub struct BinaryRangeDecoder64<'a> {
    data: &'a [u8],
    pos: usize,
    code: u64,
    range: u64,
}

impl<'a> BinaryRangeDecoder64<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        let mut dec = Self {
            data,
            pos: 0,
            code: 0,
            range: u64::MAX,
        };
        for _ in 0..8 {
            dec.code = (dec.code << 8) | (dec.read_byte() as u64);
        }
        dec
    }

    #[inline(always)]
    fn read_byte(&mut self) -> u8 {
        if self.pos < self.data.len() {
            let b = self.data[self.pos];
            self.pos += 1;
            b
        } else {
            0
        }
    }

    #[inline(always)]
    pub fn decode_bit(&mut self, p1: u32) -> u8 {
        let p = p1.clamp(1, BIT_PROB_SCALE - 1) as u64;
        let mid = (self.range >> BIT_PROB_BITS) * p;
        let bit = if self.code < mid {
            self.range = mid;
            1u8
        } else {
            self.code -= mid;
            self.range -= mid;
            0u8
        };
        while self.range < RC_TOP {
            self.code = (self.code << 8) | (self.read_byte() as u64);
            self.range <<= 8;
        }
        bit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_binary_range_coder_stress_roundtrip() {
        let mut bits = Vec::with_capacity(50_000);
        let mut probs = Vec::with_capacity(50_000);
        let mut s: u64 = 0x1234_5678_9ABC_DEF0;
        for i in 0..50_000usize {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;

            let (p, b) = match i % 7 {
                0 => (4095u32, if (s & 1023) == 0 { 0 } else { 1 }),
                1 => (1u32, if (s & 1023) == 0 { 1 } else { 0 }),
                2 => (3900u32, if (s & 15) == 0 { 0 } else { 1 }),
                3 => (200u32, if (s & 15) == 0 { 1 } else { 0 }),
                4 => (2048u32, (s & 1) as u8),
                5 => (1u32 + ((s as u32) % 4095), ((s >> 8) & 1) as u8),
                _ => (4090u32, 1u8),
            };
            probs.push(p);
            bits.push(b);
        }

        let mut enc = BinaryRangeEncoder64::with_capacity(8192);
        for (&p, &b) in probs.iter().zip(bits.iter()) {
            enc.encode_bit(p, b);
        }
        let stream = enc.finish();

        let mut dec = BinaryRangeDecoder64::new(&stream);
        for (idx, (&p, &expected)) in probs.iter().zip(bits.iter()).enumerate() {
            let got = dec.decode_bit(p);
            assert_eq!(got, expected, "bit mismatch at {}", idx);
        }
    }
}

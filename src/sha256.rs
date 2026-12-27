const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

const H0: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];

#[inline]
fn compress_block_scalar(state: &mut [u32; 8], block: &[u8; 64]) {
    let mut w = [0u32; 64];
    for i in 0..16 {
        let j = i * 4;
        w[i] = u32::from_be_bytes([block[j], block[j + 1], block[j + 2], block[j + 3]]);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16]
            .wrapping_add(s0)
            .wrapping_add(w[i - 7])
            .wrapping_add(s1);
    }

    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;

    for i in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ ((!e) & g);
        let temp1 = h
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(K[i])
            .wrapping_add(w[i]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let temp2 = s0.wrapping_add(maj);

        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(temp1);
        d = c;
        c = b;
        b = a;
        a = temp1.wrapping_add(temp2);
    }

    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
    state[4] = state[4].wrapping_add(e);
    state[5] = state[5].wrapping_add(f);
    state[6] = state[6].wrapping_add(g);
    state[7] = state[7].wrapping_add(h);
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "sha,sse4.1,ssse3")]
unsafe fn compress_blocks_shani(state: &mut [u32; 8], blocks: &[u8]) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let shuf_mask = _mm_set_epi64x(
        0x0c0d_0e0f_0809_0a0b_u64 as i64,
        0x0405_0607_0001_0203_u64 as i64,
    );

    let mut state0 = _mm_set_epi32(
        state[0] as i32,
        state[1] as i32,
        state[4] as i32,
        state[5] as i32,
    );
    let mut state1 = _mm_set_epi32(
        state[2] as i32,
        state[3] as i32,
        state[6] as i32,
        state[7] as i32,
    );

    macro_rules! k_vec {
        ($i:expr) => {
            _mm_setr_epi32(
                K[$i] as i32,
                K[$i + 1] as i32,
                K[$i + 2] as i32,
                K[$i + 3] as i32,
            )
        };
    }

    macro_rules! rounds4 {
        ($msg:expr, $k_idx:expr) => {{
            let mut wk = _mm_add_epi32($msg, k_vec!($k_idx));
            state1 = _mm_sha256rnds2_epu32(state1, state0, wk);
            wk = _mm_shuffle_epi32(wk, 0x0E);
            state0 = _mm_sha256rnds2_epu32(state0, state1, wk);
        }};
    }

    macro_rules! schedule_next {
        ($m0:expr, $m1:expr, $m2:expr, $m3:expr) => {{
            $m0 = _mm_sha256msg1_epu32($m0, $m1);
            let tmp = _mm_alignr_epi8($m3, $m2, 4);
            $m0 = _mm_add_epi32($m0, tmp);
            $m0 = _mm_sha256msg2_epu32($m0, $m3);
        }};
    }

    let mut ptr = blocks.as_ptr();
    let end = ptr.add(blocks.len());
    while ptr < end {
        let abef_save = state0;
        let cdgh_save = state1;

        let mut msg0 = _mm_shuffle_epi8(_mm_loadu_si128(ptr as *const __m128i), shuf_mask);
        let mut msg1 = _mm_shuffle_epi8(_mm_loadu_si128(ptr.add(16) as *const __m128i), shuf_mask);
        let mut msg2 = _mm_shuffle_epi8(_mm_loadu_si128(ptr.add(32) as *const __m128i), shuf_mask);
        let mut msg3 = _mm_shuffle_epi8(_mm_loadu_si128(ptr.add(48) as *const __m128i), shuf_mask);
        ptr = ptr.add(64);

        rounds4!(msg0, 0);
        schedule_next!(msg0, msg1, msg2, msg3);
        rounds4!(msg1, 4);
        schedule_next!(msg1, msg2, msg3, msg0);
        rounds4!(msg2, 8);
        schedule_next!(msg2, msg3, msg0, msg1);
        rounds4!(msg3, 12);
        schedule_next!(msg3, msg0, msg1, msg2);

        rounds4!(msg0, 16);
        schedule_next!(msg0, msg1, msg2, msg3);
        rounds4!(msg1, 20);
        schedule_next!(msg1, msg2, msg3, msg0);
        rounds4!(msg2, 24);
        schedule_next!(msg2, msg3, msg0, msg1);
        rounds4!(msg3, 28);
        schedule_next!(msg3, msg0, msg1, msg2);

        rounds4!(msg0, 32);
        schedule_next!(msg0, msg1, msg2, msg3);
        rounds4!(msg1, 36);
        schedule_next!(msg1, msg2, msg3, msg0);
        rounds4!(msg2, 40);
        schedule_next!(msg2, msg3, msg0, msg1);
        rounds4!(msg3, 44);
        schedule_next!(msg3, msg0, msg1, msg2);

        rounds4!(msg0, 48);
        rounds4!(msg1, 52);
        rounds4!(msg2, 56);
        rounds4!(msg3, 60);

        state0 = _mm_add_epi32(state0, abef_save);
        state1 = _mm_add_epi32(state1, cdgh_save);
    }

    let s0_rev = _mm_shuffle_epi32(state0, 0x1B);
    let s1_rev = _mm_shuffle_epi32(state1, 0x1B);
    _mm_storeu_si128(
        state.as_mut_ptr() as *mut __m128i,
        _mm_unpacklo_epi64(s0_rev, s1_rev),
    );
    _mm_storeu_si128(
        state.as_mut_ptr().add(4) as *mut __m128i,
        _mm_unpackhi_epi64(s0_rev, s1_rev),
    );
}

#[inline]
#[allow(unreachable_code)]
fn compress_blocks(state: &mut [u32; 8], blocks: &[u8]) {
    debug_assert_eq!(blocks.len() % 64, 0);
    #[cfg(all(
        any(target_arch = "x86", target_arch = "x86_64"),
        target_feature = "sha",
        target_feature = "sse4.1",
        target_feature = "ssse3"
    ))]
    {
        unsafe {
            compress_blocks_shani(state, blocks);
        }
        return;
    }
    #[cfg(all(
        any(target_arch = "x86", target_arch = "x86_64"),
        not(all(
            target_feature = "sha",
            target_feature = "sse4.1",
            target_feature = "ssse3"
        ))
    ))]
    {
        if std::is_x86_feature_detected!("sha")
            && std::is_x86_feature_detected!("sse4.1")
            && std::is_x86_feature_detected!("ssse3")
        {
            unsafe {
                compress_blocks_shani(state, blocks);
            }
            return;
        }
    }
    for chunk in blocks.chunks_exact(64) {
        compress_block_scalar(state, chunk.try_into().unwrap());
    }
}

pub struct Sha256 {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_len: u64,
}

impl Default for Sha256 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256 {
    #[inline]
    pub fn new() -> Self {
        Self {
            state: H0,
            buf: [0u8; 64],
            buf_len: 0,
            total_len: 0,
        }
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                compress_blocks(&mut self.state, &self.buf);
                self.buf_len = 0;
            }
        }
        let full = data.len() & !63;
        if full > 0 {
            compress_blocks(&mut self.state, &data[..full]);
            data = &data[full..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    pub fn finalize(mut self) -> [u8; 32] {
        let bit_len = self.total_len.wrapping_mul(8);
        self.buf[self.buf_len] = 0x80;
        self.buf[self.buf_len + 1..].fill(0);
        if self.buf_len >= 56 {
            compress_blocks(&mut self.state, &self.buf);
            self.buf.fill(0);
        }
        self.buf[56..64].copy_from_slice(&bit_len.to_be_bytes());
        compress_blocks(&mut self.state, &self.buf);
        let mut out = [0u8; 32];
        for i in 0..8 {
            out[i * 4..i * 4 + 4].copy_from_slice(&self.state[i].to_be_bytes());
        }
        out
    }
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(data);
    h.finalize()
}

pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fxhash::SplitMix64;

    fn sha256_scalar_ref(data: &[u8]) -> [u8; 32] {
        let mut state = H0;
        let bit_len = (data.len() as u64).wrapping_mul(8);
        let mut chunks = data.chunks_exact(64);
        for chunk in &mut chunks {
            compress_block_scalar(&mut state, chunk.try_into().unwrap());
        }
        let rem = chunks.remainder();
        let mut pad = [0u8; 64];
        pad[..rem.len()].copy_from_slice(rem);
        pad[rem.len()] = 0x80;
        if rem.len() >= 56 {
            compress_block_scalar(&mut state, &pad);
            pad = [0u8; 64];
        }
        pad[56..64].copy_from_slice(&bit_len.to_be_bytes());
        compress_block_scalar(&mut state, &pad);
        let mut out = [0u8; 32];
        for i in 0..8 {
            out[i * 4..i * 4 + 4].copy_from_slice(&state[i].to_be_bytes());
        }
        out
    }

    #[test]
    fn test_nist_vectors() {
        assert_eq!(
            hex_encode(&sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex_encode(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex_encode(&sha256(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            )),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn test_shani_matches_scalar_and_streaming() {
        let mut rng = SplitMix64::new(0x2026_1225);
        for &len in &[0usize, 1, 55, 56, 63, 64, 65, 127, 128, 129, 4097, 65536] {
            let buf: Vec<u8> = (0..len).map(|_| (rng.next_u64() & 0xFF) as u8).collect();
            let expected = sha256_scalar_ref(&buf);
            assert_eq!(sha256(&buf), expected, "Mismatch at len={}", len);

            let mut h = Sha256::new();
            let mut pos = 0;
            let mut step = 7;
            while pos < buf.len() {
                let end = (pos + step).min(buf.len());
                h.update(&buf[pos..end]);
                pos = end;
                step = (step * 3 + 5) % 193 + 1;
            }
            assert_eq!(h.finalize(), expected, "Streaming mismatch at len={}", len);
        }
    }
}

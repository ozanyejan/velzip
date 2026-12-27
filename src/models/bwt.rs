const EMPTY_SA: u32 = u32::MAX;

trait Sym: Copy + Ord {
    fn idx(self) -> usize;
}

impl Sym for u8 {
    #[inline(always)]
    fn idx(self) -> usize {
        self as usize
    }
}

impl Sym for u32 {
    #[inline(always)]
    fn idx(self) -> usize {
        self as usize
    }
}

#[inline(always)]
fn get_bit(bits: &[u64], i: usize) -> bool {
    ((bits[i >> 6] >> (i & 63)) & 1) != 0
}

#[inline(always)]
fn set_bit(bits: &mut [u64], i: usize, val: bool) {
    let w = i >> 6;
    let m = 1u64 << (i & 63);
    if val {
        bits[w] |= m;
    } else {
        bits[w] &= !m;
    }
}

#[inline(always)]
fn is_lms(bits: &[u64], i: usize) -> bool {
    i > 0 && get_bit(bits, i) && !get_bit(bits, i - 1)
}

fn sais_impl<T: Sym>(s: &[T], sa: &mut [u32], k: usize) {
    let n = s.len();
    debug_assert_eq!(sa.len(), n + 1);

    if n == 0 {
        sa[0] = 0;
        return;
    }
    if n == 1 {
        sa[0] = 1;
        sa[1] = 0;
        return;
    }

    let mut t_bits = vec![0u64; (n + 65) >> 6];
    set_bit(&mut t_bits, n, true);
    set_bit(&mut t_bits, n - 1, false);
    let mut prev_is_s = false;
    for i in (0..n - 1).rev() {
        let cur_is_s = s[i] < s[i + 1] || (s[i] == s[i + 1] && prev_is_s);
        if cur_is_s {
            set_bit(&mut t_bits, i, true);
        }
        prev_is_s = cur_is_s;
    }

    let mut counts = vec![0u32; k];
    for &ch in s {
        counts[ch.idx()] += 1;
    }
    let mut heads = vec![0u32; k];
    let mut tails = vec![0u32; k];
    let mut sum = 1u32;
    for c in 0..k {
        heads[c] = sum;
        sum += counts[c];
        tails[c] = sum;
    }

    let induce = |sa: &mut [u32], bkt: &mut [u32]| {
        bkt.copy_from_slice(&heads);
        for i in 0..=n {
            let j = sa[i];
            if j != EMPTY_SA && j > 0 {
                let p = (j - 1) as usize;
                if !get_bit(&t_bits, p) {
                    let c = s[p].idx();
                    let dst = bkt[c] as usize;
                    sa[dst] = p as u32;
                    bkt[c] = (dst + 1) as u32;
                }
            }
        }

        bkt.copy_from_slice(&tails);
        for i in (1..=n).rev() {
            let j = sa[i];
            if j != EMPTY_SA && j > 0 {
                let p = (j - 1) as usize;
                if get_bit(&t_bits, p) {
                    let c = s[p].idx();
                    let dst = (bkt[c] - 1) as usize;
                    bkt[c] = dst as u32;
                    sa[dst] = p as u32;
                }
            }
        }
    };

    sa.fill(EMPTY_SA);
    sa[0] = n as u32;
    let mut bkt = tails.clone();
    for i in 1..n {
        if is_lms(&t_bits, i) {
            let c = s[i].idx();
            let dst = (bkt[c] - 1) as usize;
            bkt[c] = dst as u32;
            sa[dst] = i as u32;
        }
    }
    induce(sa, &mut bkt);

    let mut m = 0usize;
    for i in 1..=n {
        let p = sa[i] as usize;
        if p < n && is_lms(&t_bits, p) {
            sa[m] = p as u32;
            m += 1;
        }
    }

    if m > 0 {
        sa[m..=n].fill(EMPTY_SA);
        let mut name_cnt = 0u32;
        let mut prev_lms: Option<usize> = None;

        for i in 0..m {
            let cur = sa[i] as usize;
            let diff = match prev_lms {
                None => true,
                Some(prev) => {
                    let mut d = 0usize;
                    let is_diff;
                    loop {
                        let a_end = prev + d == n;
                        let b_end = cur + d == n;
                        if a_end || b_end {
                            is_diff = a_end != b_end;
                            break;
                        }
                        if s[prev + d] != s[cur + d]
                            || get_bit(&t_bits, prev + d) != get_bit(&t_bits, cur + d)
                        {
                            is_diff = true;
                            break;
                        }
                        if d > 0 && (is_lms(&t_bits, prev + d) || is_lms(&t_bits, cur + d)) {
                            is_diff = is_lms(&t_bits, prev + d) != is_lms(&t_bits, cur + d);
                            break;
                        }
                        d += 1;
                    }
                    is_diff
                }
            };
            if diff && prev_lms.is_some() {
                name_cnt += 1;
            }
            prev_lms = Some(cur);

            sa[m + (cur >> 1)] = name_cnt;
        }
        let alpha1 = (name_cnt + 1) as usize;

        let mut s1 = Vec::with_capacity(m);
        for &val in &sa[m..=n] {
            if val != EMPTY_SA {
                s1.push(val);
            }
        }
        debug_assert_eq!(s1.len(), m);

        let mut sa1 = vec![0u32; m + 1];
        if alpha1 < m {
            sais_impl::<u32>(&s1, &mut sa1, alpha1);
        } else {
            sa1[0] = m as u32;
            for i in 0..m {
                sa1[1 + s1[i] as usize] = i as u32;
            }
        }

        let mut lms_pos = Vec::with_capacity(m);
        for i in 1..n {
            if is_lms(&t_bits, i) {
                lms_pos.push(i as u32);
            }
        }
        debug_assert_eq!(lms_pos.len(), m);

        sa.fill(EMPTY_SA);
        sa[0] = n as u32;
        bkt.copy_from_slice(&tails);
        for idx in (1..=m).rev() {
            let p = lms_pos[sa1[idx] as usize] as usize;
            let c = s[p].idx();
            let dst = (bkt[c] - 1) as usize;
            bkt[c] = dst as u32;
            sa[dst] = p as u32;
        }
        induce(sa, &mut bkt);
    } else {
        sa.fill(EMPTY_SA);
        sa[0] = n as u32;
        induce(sa, &mut bkt);
    }
}

fn sais_u8_fast(s: &[u8], sa: &mut [u32], counts: &[u32; 256], scratch: &mut BwtScratch) {
    let n = s.len();
    assert!(n < (u32::MAX as usize) - 1);
    debug_assert_eq!(sa.len(), n + 1);
    if n == 0 {
        sa[0] = 0;
        return;
    }
    if n == 1 {
        sa[0] = 1;
        sa[1] = 0;
        return;
    }

    scratch.is_s.resize(n + 1, 0);
    let is_s = &mut scratch.is_s[..=n];
    is_s[n] = 1;
    is_s[n - 1] = 0;
    let mut prev_s = 0u8;
    for i in (0..n - 1).rev() {
        let a = unsafe { *s.get_unchecked(i) };
        let b = unsafe { *s.get_unchecked(i + 1) };
        let cur_s = if a < b || (a == b && prev_s != 0) {
            1u8
        } else {
            0u8
        };
        unsafe { *is_s.get_unchecked_mut(i) = cur_s };
        prev_s = cur_s;
    }

    let mut heads = [0u32; 256];
    let mut tails = [0u32; 256];
    let mut sum = 1u32;
    for c in 0..256 {
        heads[c] = sum;
        sum += counts[c];
        tails[c] = sum;
    }

    let induce = |sa: &mut [u32], bkt: &mut [u32; 256]| {
        *bkt = heads;
        for i in 0..=n {
            let j = unsafe { *sa.get_unchecked(i) };
            if j != EMPTY_SA && j > 0 {
                let p = (j - 1) as usize;
                if unsafe { *is_s.get_unchecked(p) } == 0 {
                    let c = unsafe { *s.get_unchecked(p) } as usize;
                    let dst = bkt[c] as usize;
                    unsafe { *sa.get_unchecked_mut(dst) = p as u32 };
                    bkt[c] = (dst + 1) as u32;
                }
            }
        }
        *bkt = tails;
        for i in (1..=n).rev() {
            let j = unsafe { *sa.get_unchecked(i) };
            if j != EMPTY_SA && j > 0 {
                let p = (j - 1) as usize;
                if unsafe { *is_s.get_unchecked(p) } != 0 {
                    let c = unsafe { *s.get_unchecked(p) } as usize;
                    let dst = (bkt[c] - 1) as usize;
                    bkt[c] = dst as u32;
                    unsafe { *sa.get_unchecked_mut(dst) = p as u32 };
                }
            }
        }
    };

    sa.fill(EMPTY_SA);
    sa[0] = n as u32;
    let mut bkt = tails;
    scratch.lms_pos.clear();
    for i in 1..n {
        if unsafe { *is_s.get_unchecked(i) != 0 && *is_s.get_unchecked(i - 1) == 0 } {
            let c = unsafe { *s.get_unchecked(i) } as usize;
            let dst = (bkt[c] - 1) as usize;
            bkt[c] = dst as u32;
            unsafe { *sa.get_unchecked_mut(dst) = i as u32 };
            scratch.lms_pos.push(i as u32);
        }
    }
    induce(sa, &mut bkt);

    let mut m = 0usize;
    for i in 1..=n {
        let p = unsafe { *sa.get_unchecked(i) } as usize;
        if p > 0
            && p < n
            && unsafe { *is_s.get_unchecked(p) != 0 && *is_s.get_unchecked(p - 1) == 0 }
        {
            unsafe { *sa.get_unchecked_mut(m) = p as u32 };
            m += 1;
        }
    }

    if m > 0 {
        sa[m..=n].fill(EMPTY_SA);
        let mut name_cnt = 0u32;
        let mut prev_lms: Option<usize> = None;

        for i in 0..m {
            let cur = unsafe { *sa.get_unchecked(i) } as usize;
            let diff = match prev_lms {
                None => true,
                Some(prev) => {
                    let mut d = 0usize;
                    let is_diff;
                    loop {
                        let a_end = prev + d == n;
                        let b_end = cur + d == n;
                        if a_end || b_end {
                            is_diff = a_end != b_end;
                            break;
                        }
                        let pa = prev + d;
                        let cb = cur + d;
                        if unsafe {
                            *s.get_unchecked(pa) != *s.get_unchecked(cb)
                                || *is_s.get_unchecked(pa) != *is_s.get_unchecked(cb)
                        } {
                            is_diff = true;
                            break;
                        }
                        if d > 0 {
                            let lms_a = unsafe {
                                *is_s.get_unchecked(pa) != 0 && *is_s.get_unchecked(pa - 1) == 0
                            };
                            let lms_b = unsafe {
                                *is_s.get_unchecked(cb) != 0 && *is_s.get_unchecked(cb - 1) == 0
                            };
                            if lms_a || lms_b {
                                is_diff = lms_a != lms_b;
                                break;
                            }
                        }
                        d += 1;
                    }
                    is_diff
                }
            };
            if diff && prev_lms.is_some() {
                name_cnt += 1;
            }
            prev_lms = Some(cur);
            unsafe { *sa.get_unchecked_mut(m + (cur >> 1)) = name_cnt };
        }
        let alpha1 = (name_cnt + 1) as usize;

        scratch.s1.clear();
        for &val in &sa[m..=n] {
            if val != EMPTY_SA {
                scratch.s1.push(val);
            }
        }
        scratch.sa1.resize(m + 1, 0);
        if alpha1 < m {
            sais_impl::<u32>(&scratch.s1, &mut scratch.sa1[..=m], alpha1);
        } else {
            scratch.sa1[0] = m as u32;
            for i in 0..m {
                scratch.sa1[1 + scratch.s1[i] as usize] = i as u32;
            }
        }

        sa.fill(EMPTY_SA);
        sa[0] = n as u32;
        bkt = tails;
        for idx in (1..=m).rev() {
            let p = unsafe {
                *scratch
                    .lms_pos
                    .get_unchecked(*scratch.sa1.get_unchecked(idx) as usize)
            } as usize;
            let c = unsafe { *s.get_unchecked(p) } as usize;
            let dst = (bkt[c] - 1) as usize;
            bkt[c] = dst as u32;
            unsafe { *sa.get_unchecked_mut(dst) = p as u32 };
        }
        induce(sa, &mut bkt);
    } else {
        sa.fill(EMPTY_SA);
        sa[0] = n as u32;
        induce(sa, &mut bkt);
    }
}

pub struct BwtScratch {
    sa: Vec<u32>,
    lf: Vec<u32>,
    lzp_ht: Vec<u32>,
    is_s: Vec<u8>,
    lms_pos: Vec<u32>,
    s1: Vec<u32>,
    sa1: Vec<u32>,
}

impl BwtScratch {
    pub fn new() -> Self {
        Self {
            sa: Vec::new(),
            lf: Vec::new(),
            lzp_ht: Vec::new(),
            is_s: Vec::new(),
            lms_pos: Vec::new(),
            s1: Vec::new(),
            sa1: Vec::new(),
        }
    }
}

impl Default for BwtScratch {
    fn default() -> Self {
        Self::new()
    }
}

pub fn bwt_forward_ckpt(
    input: &[u8],
    scratch: &mut BwtScratch,
    out: &mut Vec<u8>,
) -> (u32, [u32; 256], [u32; 7]) {
    let n = input.len();
    let mut counts = [0u32; 256];
    let mut ckpts = [0u32; 7];
    out.clear();
    if n == 0 {
        return (0, counts, ckpts);
    }
    for &b in input {
        counts[b as usize] += 1;
    }

    let mut sa = std::mem::take(&mut scratch.sa);
    sa.resize(n + 1, 0);
    sais_u8_fast(input, &mut sa[..=n], &counts, scratch);

    let step = n >> 3;
    let mut targets = [usize::MAX; 7];
    if step >= 64 {
        for k in 0..7 {
            targets[k] = (k + 1) * step;
        }
    }

    out.reserve(n);
    let mut primary_idx = 0u32;
    for i in 0..=n {
        let s = unsafe { *sa.get_unchecked(i) } as usize;
        if s == 0 {
            primary_idx = i as u32;
        } else {
            out.push(unsafe { *input.get_unchecked(s - 1) });
            if step >= 64 && s % step == 0 {
                let k = (s / step) - 1;
                if k < 7 && s == targets[k] {
                    ckpts[k] = i as u32;
                }
            }
        }
    }
    scratch.sa = sa;
    debug_assert_eq!(out.len(), n);
    (primary_idx, counts, ckpts)
}

pub fn bwt_inverse_8way(
    bwt: &[u8],
    primary_idx: u32,
    ckpts: &[u32; 7],
    scratch: &mut BwtScratch,
    out: &mut Vec<u8>,
) -> Result<(), String> {
    let n = bwt.len();
    let step = n >> 3;
    if step < 64 || n >= (1 << 24) {
        return bwt_inverse(bwt, primary_idx, scratch, out);
    }
    let p = primary_idx as usize;
    if p == 0 || p > n {
        return Err(format!("Invalid BWT primary_idx {} for len {}", p, n));
    }
    for &c in ckpts {
        if (c as usize) > n {
            return Err("Invalid BWT 8-way checkpoint row".into());
        }
    }

    let mut counts = [0u32; 256];
    for &b in bwt {
        counts[b as usize] += 1;
    }
    let mut base = [0u32; 256];
    let mut sum = 1u32;
    for c in 0..256 {
        base[c] = sum;
        sum += counts[c];
    }

    scratch.lf.resize(n + 1, 0);
    let lf = &mut scratch.lf[..=n];
    for r in 0..p {
        let b = unsafe { *bwt.get_unchecked(r) };
        let nxt = base[b as usize];
        base[b as usize] = nxt + 1;
        unsafe { *lf.get_unchecked_mut(r) = (nxt << 8) | (b as u32) };
    }
    lf[p] = 0;
    for r in p..n {
        let b = unsafe { *bwt.get_unchecked(r) };
        let nxt = base[b as usize];
        base[b as usize] = nxt + 1;
        unsafe { *lf.get_unchecked_mut(r + 1) = (nxt << 8) | (b as u32) };
    }

    out.clear();
    out.resize(n, 0);

    let mut r7 = 0usize;
    for k in (8 * step..n).rev() {
        let e = unsafe { *lf.get_unchecked(r7) };
        unsafe { *out.get_unchecked_mut(k) = e as u8 };
        r7 = (e >> 8) as usize;
    }

    let mut rows = [
        ckpts[0] as usize,
        ckpts[1] as usize,
        ckpts[2] as usize,
        ckpts[3] as usize,
        ckpts[4] as usize,
        ckpts[5] as usize,
        ckpts[6] as usize,
        r7,
    ];
    let mut pos = [
        step,
        2 * step,
        3 * step,
        4 * step,
        5 * step,
        6 * step,
        7 * step,
        8 * step,
    ];

    for _ in 0..step {
        let e0 = unsafe { *lf.get_unchecked(rows[0]) };
        let e1 = unsafe { *lf.get_unchecked(rows[1]) };
        let e2 = unsafe { *lf.get_unchecked(rows[2]) };
        let e3 = unsafe { *lf.get_unchecked(rows[3]) };
        let e4 = unsafe { *lf.get_unchecked(rows[4]) };
        let e5 = unsafe { *lf.get_unchecked(rows[5]) };
        let e6 = unsafe { *lf.get_unchecked(rows[6]) };
        let e7 = unsafe { *lf.get_unchecked(rows[7]) };

        pos[0] -= 1;
        pos[1] -= 1;
        pos[2] -= 1;
        pos[3] -= 1;
        pos[4] -= 1;
        pos[5] -= 1;
        pos[6] -= 1;
        pos[7] -= 1;

        unsafe {
            *out.get_unchecked_mut(pos[0]) = e0 as u8;
            *out.get_unchecked_mut(pos[1]) = e1 as u8;
            *out.get_unchecked_mut(pos[2]) = e2 as u8;
            *out.get_unchecked_mut(pos[3]) = e3 as u8;
            *out.get_unchecked_mut(pos[4]) = e4 as u8;
            *out.get_unchecked_mut(pos[5]) = e5 as u8;
            *out.get_unchecked_mut(pos[6]) = e6 as u8;
            *out.get_unchecked_mut(pos[7]) = e7 as u8;
        }

        rows[0] = (e0 >> 8) as usize;
        rows[1] = (e1 >> 8) as usize;
        rows[2] = (e2 >> 8) as usize;
        rows[3] = (e3 >> 8) as usize;
        rows[4] = (e4 >> 8) as usize;
        rows[5] = (e5 >> 8) as usize;
        rows[6] = (e6 >> 8) as usize;
        rows[7] = (e7 >> 8) as usize;
    }
    Ok(())
}

#[cfg(test)]
pub fn bwt_forward(input: &[u8], scratch: &mut BwtScratch, out: &mut Vec<u8>) -> (u32, [u32; 256]) {
    let n = input.len();
    let mut counts = [0u32; 256];
    out.clear();
    if n == 0 {
        return (0, counts);
    }
    for &b in input {
        counts[b as usize] += 1;
    }

    let mut sa = std::mem::take(&mut scratch.sa);
    sa.resize(n + 1, 0);
    sais_u8_fast(input, &mut sa[..=n], &counts, scratch);

    out.reserve(n);
    let mut primary_idx = 0u32;
    for i in 0..=n {
        let s = unsafe { *sa.get_unchecked(i) } as usize;
        if s == 0 {
            primary_idx = i as u32;
        } else {
            out.push(unsafe { *input.get_unchecked(s - 1) });
        }
    }
    scratch.sa = sa;
    debug_assert_eq!(out.len(), n);
    (primary_idx, counts)
}

pub fn bwt_inverse(
    bwt: &[u8],
    primary_idx: u32,
    scratch: &mut BwtScratch,
    out: &mut Vec<u8>,
) -> Result<(), String> {
    let n = bwt.len();
    let p = primary_idx as usize;
    out.clear();
    if n == 0 {
        return Ok(());
    }
    if p == 0 || p > n {
        return Err(format!("Invalid BWT primary_idx {} for len {}", p, n));
    }

    let mut counts = [0u32; 256];
    for &b in bwt {
        counts[b as usize] += 1;
    }
    let mut base = [0u32; 256];
    let mut sum = 1u32;
    for c in 0..256 {
        base[c] = sum;
        sum += counts[c];
    }

    out.resize(n, 0);
    if n < (1 << 24) {
        scratch.lf.resize(n + 1, 0);
        let lf = &mut scratch.lf[..=n];
        for r in 0..p {
            let b = bwt[r];
            let nxt = base[b as usize];
            base[b as usize] = nxt + 1;
            lf[r] = (nxt << 8) | (b as u32);
        }
        lf[p] = 0;
        for r in p..n {
            let b = bwt[r];
            let nxt = base[b as usize];
            base[b as usize] = nxt + 1;
            lf[r + 1] = (nxt << 8) | (b as u32);
        }

        let mut row = 0usize;
        for k in (0..n).rev() {
            let entry = unsafe { *lf.get_unchecked(row) };
            out[k] = entry as u8;
            row = (entry >> 8) as usize;
        }
    } else {
        scratch.lf.resize(n + 1, 0);
        let lf = &mut scratch.lf[..=n];
        for r in 0..p {
            let b = bwt[r];
            let nxt = base[b as usize];
            base[b as usize] = nxt + 1;
            lf[r] = nxt;
        }
        lf[p] = 0;
        for r in p..n {
            let b = bwt[r];
            let nxt = base[b as usize];
            base[b as usize] = nxt + 1;
            lf[r + 1] = nxt;
        }
        let mut row = 0usize;
        for k in (0..n).rev() {
            if row == p || row > n {
                return Err("Corrupted BWT primary index".into());
            }
            let b = if row < p { bwt[row] } else { bwt[row - 1] };
            out[k] = b;
            row = lf[row] as usize;
        }
    }
    Ok(())
}

const LZP_HT_SIZE: usize = 65536;

#[inline(always)]
fn extend_swar(data: &[u8], p1: usize, p2: usize, max_len: usize) -> usize {
    let mut len = 0usize;
    while len + 8 <= max_len {
        let a = u64::from_le_bytes(data[p1 + len..p1 + len + 8].try_into().unwrap());
        let b = u64::from_le_bytes(data[p2 + len..p2 + len + 8].try_into().unwrap());
        let diff = a ^ b;
        if diff != 0 {
            return len + ((diff.trailing_zeros() >> 3) as usize);
        }
        len += 8;
    }
    while len < max_len && data[p1 + len] == data[p2 + len] {
        len += 1;
    }
    len
}

const LZP8_MIN_MATCH: usize = 128;

#[inline(always)]
fn lzp_hash8(slice: &[u8]) -> usize {
    let v = u64::from_le_bytes(slice.try_into().unwrap());
    ((v.wrapping_mul(0x9E37_79B9_7F4A_7C15)) >> 48) as usize
}

pub fn lzp8_encode(input: &[u8], scratch: &mut BwtScratch) -> Option<(u8, Vec<u8>)> {
    let n = input.len();
    if n < 512 {
        return None;
    }
    let mut counts = [0u32; 256];
    for &b in input {
        counts[b as usize] += 1;
    }
    let mut esc = 0u8;
    let mut min_c = u32::MAX;
    for b in 0..256usize {
        if counts[b] < min_c {
            min_c = counts[b];
            esc = b as u8;
            if min_c == 0 {
                break;
            }
        }
    }
    if scratch.lzp_ht.len() != LZP_HT_SIZE {
        scratch.lzp_ht = vec![0u32; LZP_HT_SIZE];
    } else {
        scratch.lzp_ht.fill(0);
    }
    let ht = &mut scratch.lzp_ht;
    let mut out = Vec::with_capacity(n);
    let mut i = 0usize;
    while i < 8 {
        let b = input[i];
        out.push(b);
        if b == esc {
            out.push(0);
        }
        i += 1;
    }
    while i < n {
        let h = lzp_hash8(&input[i - 8..i]);
        let pred = ht[h] as usize;
        ht[h] = i as u32;
        if pred >= 8
            && i + LZP8_MIN_MATCH <= n
            && u64::from_le_bytes(input[pred - 8..pred].try_into().unwrap())
                == u64::from_le_bytes(input[i - 8..i].try_into().unwrap())
        {
            let ml = extend_swar(input, pred, i, n - i);
            if ml >= LZP8_MIN_MATCH {
                out.push(esc);
                let mut rem = ml - LZP8_MIN_MATCH;
                while rem >= 254 {
                    out.push(255);
                    rem -= 254;
                }
                out.push((rem + 1) as u8);
                i += ml;
                continue;
            }
        }
        let b = input[i];
        out.push(b);
        if b == esc {
            out.push(0);
        }
        i += 1;
    }

    if out.len() * 100 < n * 85 {
        Some((esc, out))
    } else {
        None
    }
}

pub fn lzp8_decode(
    encoded: &[u8],
    esc: u8,
    expected_len: usize,
    scratch: &mut BwtScratch,
    out: &mut Vec<u8>,
) -> Result<(), String> {
    if scratch.lzp_ht.len() != LZP_HT_SIZE {
        scratch.lzp_ht = vec![0u32; LZP_HT_SIZE];
    } else {
        scratch.lzp_ht.fill(0);
    }
    let ht = &mut scratch.lzp_ht;
    out.clear();
    out.reserve(expected_len.min(64 * 1024 * 1024));
    let mut pos = 0usize;
    let elen = encoded.len();
    while out.len() < 8 && pos < elen {
        if out.len() >= expected_len {
            return Err("LZP8 prefix exceeds expected length".into());
        }
        let b = encoded[pos];
        pos += 1;
        if b == esc {
            if pos >= elen || encoded[pos] != 0 {
                return Err("Corrupted LZP8 prefix escape".into());
            }
            pos += 1;
        }
        out.push(b);
    }
    while pos < elen {
        let n = out.len();
        if n < 8 {
            return Err("Corrupted LZP8 prefix".into());
        }
        let h = lzp_hash8(&out[n - 8..n]);
        let pred = ht[h] as usize;
        ht[h] = n as u32;
        let b = encoded[pos];
        pos += 1;
        if b == esc {
            if pos >= elen {
                return Err("Truncated LZP8 escape".into());
            }
            let code = encoded[pos];
            pos += 1;
            if code == 0 {
                if out.len() >= expected_len {
                    return Err("LZP8 output overflow".into());
                }
                out.push(esc);
            } else {
                let mut ml = LZP8_MIN_MATCH;
                let mut c = code;
                while c == 255 {
                    ml = ml.checked_add(254).ok_or("LZP8 length overflow")?;
                    if ml > expected_len {
                        return Err("LZP8 match exceeds expected length".into());
                    }
                    if pos >= elen {
                        return Err("Truncated LZP8 len".into());
                    }
                    c = encoded[pos];
                    pos += 1;
                }
                if c == 0 {
                    return Err("Corrupted LZP8 zero continuation".into());
                }
                ml = ml
                    .checked_add((c - 1) as usize)
                    .ok_or("LZP8 length overflow")?;
                if pred == 0
                    || pred >= out.len()
                    || out
                        .len()
                        .checked_add(ml)
                        .map_or(true, |end| end > expected_len)
                {
                    return Err("Corrupted LZP8 pointer or length".into());
                }
                for k in 0..ml {
                    let byte = out[pred + k];
                    out.push(byte);
                }
            }
        } else {
            if out.len() >= expected_len {
                return Err("LZP8 literal exceeds expected length".into());
            }
            out.push(b);
        }
    }
    if out.len() != expected_len {
        return Err(format!(
            "LZP8 length mismatch: expected {}, got {}",
            expected_len,
            out.len()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fxhash::SplitMix64;

    #[test]
    fn test_sais_bwt_roundtrip_edge_cases() {
        let mut sc = BwtScratch::new();
        let mut bwt = Vec::new();
        let mut dec = Vec::new();

        let cases: Vec<Vec<u8>> = vec![
            vec![],
            vec![0],
            vec![255],
            b"bab".to_vec(),
            b"banana".to_vec(),
            b"mississippi".to_vec(),
            vec![0u8; 512],
            vec![255u8; 513],
            (0u8..=255).collect(),
            (0u8..=255).rev().collect(),
            b"abracadabra! abracadabra!".repeat(20),
            "Çevrimiçi uyarlamalı BWT testi: ğüşıİöç!\n"
                .repeat(40)
                .into_bytes(),
        ];

        for orig in &cases {
            let (pidx, _) = bwt_forward(orig, &mut sc, &mut bwt);
            assert_eq!(bwt.len(), orig.len());
            bwt_inverse(&bwt, pidx, &mut sc, &mut dec).unwrap();
            assert_eq!(&dec, orig);
        }

        let mut rng = SplitMix64::new(0xB17_5A15);
        let rand_buf: Vec<u8> = (0..16384).map(|_| (rng.next_u64() & 0xFF) as u8).collect();
        let (pidx, _) = bwt_forward(&rand_buf, &mut sc, &mut bwt);
        bwt_inverse(&bwt, pidx, &mut sc, &mut dec).unwrap();
        assert_eq!(dec, rand_buf);
    }
}

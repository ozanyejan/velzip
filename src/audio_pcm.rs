use crate::container::CONTAINER_MAGIC;

pub const KIND_AUDIO_PCM: u8 = 19;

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
            return Err("audio_pcm varint EOF".into());
        }
        let b = data[*pos];
        *pos += 1;
        res |= ((b & 0x7F) as usize) << shift;
        if (b & 0x80) == 0 {
            return Ok(res);
        }
        shift += 7;
        if shift > 56 {
            return Err("audio_pcm varint overflow".into());
        }
    }
}

#[inline(always)]
fn zigzag_i32(x: i32) -> u32 {
    ((x << 1) ^ (x >> 31)) as u32
}

#[inline(always)]
fn unzigzag_u32(u: u32) -> i32 {
    ((u >> 1) as i32) ^ (-((u & 1) as i32))
}

#[inline(always)]
fn sign_i32(x: i32) -> i32 {
    if x > 0 {
        1
    } else if x < 0 {
        -1
    } else {
        0
    }
}

struct Lms8 {
    w: [i32; 8],
    hist: [i32; 8],
    prev: i32,
}

impl Lms8 {
    fn new() -> Self {
        Self {
            w: [0; 8],
            hist: [0; 8],
            prev: 0,
        }
    }

    #[inline(always)]
    fn predict_delta(&self) -> i32 {
        let mut acc = 0i64;
        for k in 0..8 {
            acc += (self.w[k] as i64) * (self.hist[k] as i64);
        }
        (acc >> 10) as i32
    }

    #[inline(always)]
    fn update(&mut self, actual_delta: i32, err: i32) {
        let s_err = sign_i32(err);
        if s_err != 0 {
            for k in 0..8 {
                let s_h = sign_i32(self.hist[k]);
                if s_h != 0 {
                    let nw = self.w[k] + (s_err * s_h * 4);
                    self.w[k] = nw.clamp(-2048, 2048);
                }
            }
        }

        for k in (1..8).rev() {
            self.hist[k] = self.hist[k - 1];
        }
        self.hist[0] = actual_delta.clamp(-1_048_576, 1_048_576);
    }

    #[inline(always)]
    fn encode_sample(&mut self, sample: i32) -> i32 {
        let d = sample - self.prev;
        let pred = self.predict_delta();
        let err = d - pred;
        self.update(d, err);
        self.prev = sample;
        err
    }

    #[inline(always)]
    fn decode_sample(&mut self, err: i32) -> i32 {
        let pred = self.predict_delta();
        let d = pred.wrapping_add(err);
        self.update(d, err);
        let sample = self.prev.wrapping_add(d);
        self.prev = sample;
        sample
    }
}

fn encode_pcm_stream(
    raw: &[u8],
    n_frames: usize,
    channels: usize,
    bytes_per_sample: usize,
    big_endian: bool,
) -> (Vec<u8>, Vec<u8>) {
    let read_s = |off: usize| -> i32 {
        match (bytes_per_sample, big_endian) {
            (2, false) => i16::from_le_bytes([raw[off], raw[off + 1]]) as i32,
            (2, true) => i16::from_be_bytes([raw[off], raw[off + 1]]) as i32,
            (3, false) => {
                let u = (raw[off] as u32)
                    | ((raw[off + 1] as u32) << 8)
                    | ((raw[off + 2] as u32) << 16);
                ((u << 8) as i32) >> 8
            }
            (3, true) => {
                let u = ((raw[off] as u32) << 16)
                    | ((raw[off + 1] as u32) << 8)
                    | (raw[off + 2] as u32);
                ((u << 8) as i32) >> 8
            }
            _ => 0,
        }
    };

    let mut ch_errs: Vec<Vec<i32>> = (0..channels)
        .map(|_| Vec::with_capacity(n_frames))
        .collect();
    if channels == 2 {
        let mut lms_m = Lms8::new();
        let mut lms_s = Lms8::new();
        let frame_b = 2 * bytes_per_sample;
        for i in 0..n_frames {
            let l = read_s(i * frame_b);
            let r = read_s(i * frame_b + bytes_per_sample);

            let side = l - r;
            let mid = r + (side >> 1);
            ch_errs[0].push(lms_m.encode_sample(mid));
            ch_errs[1].push(lms_s.encode_sample(side));
        }
    } else {
        let mut lms = Lms8::new();
        for i in 0..n_frames {
            let s = read_s(i * bytes_per_sample);
            ch_errs[0].push(lms.encode_sample(s));
        }
    }

    let mut planes = Vec::with_capacity(n_frames * channels * bytes_per_sample);
    let mut overflow = Vec::new();
    let max_fit: u32 = if bytes_per_sample == 2 {
        0xFFFE
    } else {
        0xFF_FFFE
    };
    let esc_val: u32 = max_fit + 1;

    for c in 0..channels {
        let errs = &ch_errs[c];
        let mut p2 = if bytes_per_sample == 3 {
            Vec::with_capacity(n_frames)
        } else {
            Vec::new()
        };
        let mut p1 = Vec::with_capacity(n_frames);
        let mut p0 = Vec::with_capacity(n_frames);

        for &e in errs {
            let zz = zigzag_i32(e);
            let v = if zz <= max_fit {
                zz
            } else {
                write_varint(&mut overflow, zz as usize);
                esc_val
            };
            if bytes_per_sample == 3 {
                p2.push((v >> 16) as u8);
            }
            p1.push((v >> 8) as u8);
            p0.push(v as u8);
        }
        if bytes_per_sample == 3 {
            planes.extend_from_slice(&p2);
        }
        planes.extend_from_slice(&p1);
        planes.extend_from_slice(&p0);
    }

    (planes, overflow)
}

fn decode_pcm_stream(
    planes: &[u8],
    overflow: &[u8],
    n_frames: usize,
    channels: usize,
    bytes_per_sample: usize,
    big_endian: bool,
) -> Result<Vec<u8>, String> {
    if !(1..=2).contains(&channels) || !(2..=3).contains(&bytes_per_sample) {
        return Err("audio_pcm invalid channels or sample width".into());
    }
    let ch_bytes = n_frames
        .checked_mul(bytes_per_sample)
        .ok_or("audio_pcm frame size overflow")?;
    let total_bytes = ch_bytes
        .checked_mul(channels)
        .ok_or("audio_pcm total size overflow")?;
    if planes.len() != total_bytes {
        return Err("audio_pcm planes length mismatch".into());
    }
    let esc_val: u32 = if bytes_per_sample == 2 {
        0xFFFF
    } else {
        0xFF_FFFF
    };
    let mut ov_pos = 0usize;
    let mut ch_vals: Vec<Vec<i32>> = (0..channels)
        .map(|_| Vec::with_capacity(n_frames))
        .collect();

    for c in 0..channels {
        let base = c * ch_bytes;
        let mut lms = Lms8::new();
        for i in 0..n_frames {
            let v = if bytes_per_sample == 3 {
                ((planes[base + i] as u32) << 16)
                    | ((planes[base + n_frames + i] as u32) << 8)
                    | (planes[base + 2 * n_frames + i] as u32)
            } else {
                ((planes[base + i] as u32) << 8) | (planes[base + n_frames + i] as u32)
            };
            let zz = if v == esc_val {
                read_varint(overflow, &mut ov_pos)? as u32
            } else {
                v
            };
            ch_vals[c].push(lms.decode_sample(unzigzag_u32(zz)));
        }
    }

    let mut out = Vec::with_capacity(n_frames * channels * bytes_per_sample);
    let push_s = |out: &mut Vec<u8>, s: i32| match (bytes_per_sample, big_endian) {
        (2, false) => out.extend_from_slice(&(s as i16).to_le_bytes()),
        (2, true) => out.extend_from_slice(&(s as i16).to_be_bytes()),
        (3, false) => {
            let b = s.to_le_bytes();
            out.extend_from_slice(&b[0..3]);
        }
        (3, true) => {
            let b = s.to_be_bytes();
            out.extend_from_slice(&b[1..4]);
        }
        _ => {}
    };

    if channels == 2 {
        for i in 0..n_frames {
            let mid = ch_vals[0][i];
            let side = ch_vals[1][i];
            let r = mid - (side >> 1);
            let l = r + side;
            push_s(&mut out, l);
            push_s(&mut out, r);
        }
    } else {
        for i in 0..n_frames {
            push_s(&mut out, ch_vals[0][i]);
        }
    }
    Ok(out)
}

fn build_audio_blob(
    orig: &[u8],
    data_off: usize,
    data_len: usize,
    channels: usize,
    bps: usize,
    big_endian: bool,
) -> Option<Vec<u8>> {
    let frame_b = channels * bps;
    let n_frames = data_len / frame_b;
    let used_len = n_frames * frame_b;
    if n_frames < 256 || data_off + used_len > orig.len() {
        return None;
    }
    let (planes, overflow) = encode_pcm_stream(
        &orig[data_off..data_off + used_len],
        n_frames,
        channels,
        bps,
        big_endian,
    );
    let prefix = &orig[..data_off];
    let suffix = &orig[data_off + used_len..];
    let flags = ((channels as u8) & 3) | (((bps as u8) & 3) << 2) | ((big_endian as u8) << 4);

    let mut out =
        Vec::with_capacity(40 + prefix.len() + suffix.len() + overflow.len() + planes.len());
    out.extend_from_slice(CONTAINER_MAGIC);
    out.extend_from_slice(&0u64.to_le_bytes());
    out.push(KIND_AUDIO_PCM);
    out.push(flags);
    out.extend_from_slice(&(orig.len() as u64).to_le_bytes());
    write_varint(&mut out, n_frames);
    write_varint(&mut out, prefix.len());
    out.extend_from_slice(prefix);
    write_varint(&mut out, suffix.len());
    out.extend_from_slice(suffix);
    write_varint(&mut out, overflow.len());
    out.extend_from_slice(&overflow);
    write_varint(&mut out, planes.len());
    out.extend_from_slice(&planes);
    let total = out.len() as u64;
    out[4..12].copy_from_slice(&total.to_le_bytes());
    Some(out)
}

pub fn reconstruct_audio_pcm(blob: &[u8]) -> Result<Vec<u8>, String> {
    if blob.len() < 24 || blob[12] != KIND_AUDIO_PCM {
        return Err("Invalid KIND_AUDIO_PCM blob".into());
    }
    let flags = blob[13];
    let channels = (flags & 3) as usize;
    let bps = ((flags >> 2) & 3) as usize;
    let big_endian = (flags & 16) != 0;
    let orig_len = u64::from_le_bytes(blob[14..22].try_into().unwrap()) as usize;
    let mut pos = 22usize;
    let n_frames = read_varint(blob, &mut pos)?;

    fn take<'a>(blob: &'a [u8], pos: &mut usize) -> Result<&'a [u8], String> {
        let l = read_varint(blob, pos)?;
        if *pos + l > blob.len() {
            return Err("AUDIO_PCM section truncated".into());
        }
        let s = &blob[*pos..*pos + l];
        *pos += l;
        Ok(s)
    }
    let prefix = take(blob, &mut pos)?;
    let suffix = take(blob, &mut pos)?;
    let overflow = take(blob, &mut pos)?;
    let planes = take(blob, &mut pos)?;

    let pcm = decode_pcm_stream(planes, overflow, n_frames, channels, bps, big_endian)?;
    let mut out = Vec::with_capacity(orig_len.min(prefix.len() + pcm.len() + suffix.len()));
    out.extend_from_slice(prefix);
    out.extend_from_slice(&pcm);
    out.extend_from_slice(suffix);
    if out.len() != orig_len {
        return Err("AUDIO_PCM reconstructed length mismatch".into());
    }
    Ok(out)
}

pub fn try_scan_wav(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 128 || &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return None;
    }
    let mut pos = 12usize;
    let mut channels = 0usize;
    let mut bps = 0usize;
    let mut is_pcm = false;
    while pos + 8 <= data.len() {
        let cid = &data[pos..pos + 4];
        let csz = u32::from_le_bytes(data[pos + 4..pos + 8].try_into().ok()?) as usize;
        let body = pos + 8;
        if cid == b"fmt " && csz >= 16 && body + csz <= data.len() {
            let tag = u16::from_le_bytes([data[body], data[body + 1]]);
            channels = u16::from_le_bytes([data[body + 2], data[body + 3]]) as usize;
            let bits = u16::from_le_bytes([data[body + 14], data[body + 15]]);
            if tag == 1
                || (tag == 0xFFFE && csz >= 40 && data[body + 24] == 1 && data[body + 25] == 0)
            {
                is_pcm = true;
            }
            bps = match bits {
                16 => 2,
                24 => 3,
                _ => 0,
            };
        } else if cid == b"data"
            && is_pcm
            && (channels == 1 || channels == 2)
            && (bps == 2 || bps == 3)
        {
            let avail = csz.min(data.len() - body);
            return build_audio_blob(data, body, avail, channels, bps, false);
        }
        let step = csz + (csz & 1);
        pos = body.checked_add(step)?;
    }
    None
}

pub fn try_scan_aiff(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 128 || &data[0..4] != b"FORM" || &data[8..12] != b"AIFF" {
        return None;
    }
    let mut pos = 12usize;
    let mut channels = 0usize;
    let mut bps = 0usize;
    while pos + 8 <= data.len() {
        let cid = &data[pos..pos + 4];
        let csz = u32::from_be_bytes(data[pos + 4..pos + 8].try_into().ok()?) as usize;
        let body = pos + 8;
        if cid == b"COMM" && csz >= 18 && body + csz <= data.len() {
            channels = u16::from_be_bytes([data[body], data[body + 1]]) as usize;
            let bits = u16::from_be_bytes([data[body + 6], data[body + 7]]);
            bps = match bits {
                16 => 2,
                24 => 3,
                _ => 0,
            };
        } else if cid == b"SSND"
            && csz > 8
            && (channels == 1 || channels == 2)
            && (bps == 2 || bps == 3)
        {
            let ssnd_off = u32::from_be_bytes(data[body..body + 4].try_into().ok()?) as usize;
            let data_off = body.checked_add(8)?.checked_add(ssnd_off)?;
            if data_off < data.len() {
                let avail = (csz.saturating_sub(8 + ssnd_off)).min(data.len() - data_off);
                return build_audio_blob(data, data_off, avail, channels, bps, true);
            }
        }
        let step = csz + (csz & 1);
        pos = body.checked_add(step)?;
    }
    None
}

pub fn try_scan_au(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 128 || &data[0..4] != b".snd" {
        return None;
    }
    let data_off = u32::from_be_bytes(data[4..8].try_into().ok()?) as usize;
    let data_sz = u32::from_be_bytes(data[8..12].try_into().ok()?) as usize;
    let encoding = u32::from_be_bytes(data[12..16].try_into().ok()?);
    let channels = u32::from_be_bytes(data[20..24].try_into().ok()?) as usize;
    let bps = match encoding {
        3 => 2usize,
        4 => 3usize,
        _ => return None,
    };
    if data_off < 24 || data_off >= data.len() || (channels != 1 && channels != 2) {
        return None;
    }
    let avail = if data_sz == 0xFFFF_FFFF {
        data.len() - data_off
    } else {
        data_sz.min(data.len() - data_off)
    };
    build_audio_blob(data, data_off, avail, channels, bps, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_wav_16bit_and_24bit_lms8_roundtrip() {
        let mut wav16 = Vec::new();
        wav16.extend_from_slice(b"RIFF\x00\x00\x00\x00WAVEfmt ");
        wav16.extend_from_slice(&16u32.to_le_bytes());
        wav16.extend_from_slice(&1u16.to_le_bytes());
        wav16.extend_from_slice(&2u16.to_le_bytes());
        wav16.extend_from_slice(&44100u32.to_le_bytes());
        wav16.extend_from_slice(&176400u32.to_le_bytes());
        wav16.extend_from_slice(&4u16.to_le_bytes());
        wav16.extend_from_slice(&16u16.to_le_bytes());
        wav16.extend_from_slice(b"data");
        wav16.extend_from_slice(&(2000u32 * 4).to_le_bytes());
        for i in 0..2000usize {
            let l = if i == 100 {
                i16::MIN
            } else if i == 101 {
                i16::MAX
            } else {
                (((i as f64) * 0.05).sin() * 22000.0) as i16
            };
            let r = l.wrapping_add(((i as f64) * 0.02).cos() as i16 * 150);
            wav16.extend_from_slice(&l.to_le_bytes());
            wav16.extend_from_slice(&r.to_le_bytes());
        }
        let b16 = try_scan_wav(&wav16).expect("WAV16 detect");
        assert_eq!(reconstruct_audio_pcm(&b16).unwrap(), wav16);

        let mut wav24 = Vec::new();
        wav24.extend_from_slice(b"RIFF\x00\x00\x00\x00WAVEfmt ");
        wav24.extend_from_slice(&16u32.to_le_bytes());
        wav24.extend_from_slice(&1u16.to_le_bytes());
        wav24.extend_from_slice(&2u16.to_le_bytes());
        wav24.extend_from_slice(&96000u32.to_le_bytes());
        wav24.extend_from_slice(&576000u32.to_le_bytes());
        wav24.extend_from_slice(&6u16.to_le_bytes());
        wav24.extend_from_slice(&24u16.to_le_bytes());
        wav24.extend_from_slice(b"data");
        wav24.extend_from_slice(&(1000u32 * 6).to_le_bytes());
        for i in 0..1000usize {
            let l = (((i as f64) * 0.04).sin() * 5_000_000.0) as i32;
            let r = l + 12345;
            wav24.extend_from_slice(&l.to_le_bytes()[0..3]);
            wav24.extend_from_slice(&r.to_le_bytes()[0..3]);
        }
        let b24 = try_scan_wav(&wav24).expect("WAV24 detect");
        assert_eq!(reconstruct_audio_pcm(&b24).unwrap(), wav24);
    }
}

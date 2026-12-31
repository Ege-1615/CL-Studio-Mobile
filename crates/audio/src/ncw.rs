//! Native Instruments' NCW, the lossless samples of Kontakt libraries (WL Studio): 512-frame blocks, each found through a
//! table, so one streams from disk as a WAV does ([`crate::stream`]). And the plain PCM of an AIFF, which older libraries
//! have. The layout is ConvertWithMoss's (LGPL-3.0, Jürgen Moßgraber: `NcwFile.java`). Input is hostile: every length is
//! checked and nothing panics.

use crate::sample::{DecodeError, SampleData, float_sample};

/// The frames a block holds.
pub const BLOCK: usize = 512;
pub const MAGIC: [u8; 4] = [0x01, 0xA8, 0x9E, 0xD6];
const BLOCK_MAGIC: u32 = 0x3E9A_0C16;
/// The bytes before the block table.
pub const HEADER: usize = 120;

/// An NCW's header and its table: where each block starts from `data` on, and where the last one ends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ncw {
    pub channels: usize,
    pub bits: u16,
    pub rate: u32,
    pub frames: usize,
    pub table: Vec<u32>,
    pub data: u64,
}

fn word<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
    bytes.get(at..at.checked_add(N)?)?.try_into().ok()
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    word(bytes, at).map(u32::from_le_bytes)
}

impl Ncw {
    /// The table's place in the file whose first [`HEADER`] bytes are `head`; `None` when it is no NCW.
    pub fn table_at(head: &[u8]) -> Option<(u64, usize)> {
        let (from, to) = (u32_at(head, 20)?, u32_at(head, 24)?);
        (head.starts_with(&MAGIC) && to >= from).then(|| (u64::from(from), (to - from) as usize))
    }

    /// The header `head` and the `table` bytes it names ([`Self::table_at`]).
    pub fn read(head: &[u8], table: &[u8]) -> Option<Self> {
        let channels = usize::from(u16::from_le_bytes(word(head, 8)?));
        let bits = u16::from_le_bytes(word(head, 10)?);
        let rate = u32_at(head, 12)?;
        let table: Vec<u32> = (table.as_chunks::<4>().0.iter())
            .map(|b| u32::from_le_bytes(*b))
            .collect();
        let blocks = table.len().checked_sub(1)?;
        let frames = (u32_at(head, 16)? as usize).min(blocks.saturating_mul(BLOCK));
        let good = (1..=8).contains(&channels) && matches!(bits, 8 | 16 | 24 | 32) && rate > 0;
        (good && frames > 0).then_some(Self {
            channels,
            bits,
            rate,
            frames,
            table,
            data: u64::from(u32_at(head, 24)?),
        })
    }

    /// The bytes of block `index` from [`Self::data`] on.
    pub fn block(&self, index: usize) -> Option<(u64, usize)> {
        let (from, to) = (*self.table.get(index)?, *self.table.get(index + 1)?);
        Some((u64::from(from), to.checked_sub(from)? as usize))
    }

    /// A block's `bytes`: the first two channels' 512 frames each (the right one a mono file's left). A broken block is
    /// `None`.
    pub fn decode_block(&self, mut bytes: &[u8]) -> Option<[Vec<f32>; 2]> {
        let (mut read, mut mid_side, mut float) = (Vec::new(), false, false);
        for _ in 0..self.channels.min(2) {
            let base = u32_at(bytes, 4)? as i32;
            let width = i16::from_le_bytes(word(bytes, 8)?);
            let flags = u16::from_le_bytes(word(bytes, 10)?);
            if u32_at(bytes, 0)? != BLOCK_MAGIC || width.unsigned_abs() > 32 {
                return None;
            }
            (mid_side, float) = (mid_side | (flags & 1 != 0), float | (flags & 2 != 0));
            let bits = match width {
                0 => u32::from(self.bits),
                width => u32::from(width.unsigned_abs()),
            };
            let len = 64 * bits as usize;
            let packed = bytes.get(16..16 + len)?;
            let mut values = unpack(packed, bits);
            if width > 0 {
                // Differences from the frame before, the first frame the base.
                let mut now = base;
                for value in &mut values {
                    now = now.wrapping_add(std::mem::replace(value, now));
                }
            }
            read.push(values);
            bytes = &bytes[16 + len..];
        }
        let right = read.get(1).cloned();
        let left = read.swap_remove(0);
        let scale = 1.0 / (1u64 << (self.bits - 1)) as f32;
        let value = |v: i32| match float {
            true => float_sample(f32::from_bits(v as u32)),
            false => v as f32 * scale,
        };
        let plain = |v: &[i32]| v.iter().map(|&v| value(v)).collect::<Vec<_>>();
        let Some(right) = right else {
            let left = plain(&left);
            return Some([left.clone(), left]);
        };
        let (left, right) = (plain(&left), plain(&right));
        if !mid_side {
            return Some([left, right]);
        }
        let sides = left.iter().zip(&right);
        Some([
            sides.clone().map(|(m, s)| m + s).collect(),
            sides.map(|(m, s)| m - s).collect(),
        ])
    }
}

/// The 512 signed `bits`-bit values packed in `bytes`, lowest bits first.
fn unpack(bytes: &[u8], bits: u32) -> Vec<i32> {
    let (mut held, mut count, mut out) = (0u64, 0, Vec::with_capacity(BLOCK));
    for &byte in bytes {
        held |= u64::from(byte) << count;
        count += 8;
        while count >= bits {
            // The sign of its highest bit.
            out.push(((held << (64 - bits)) as i64 >> (64 - bits)) as i32);
            held >>= bits;
            count -= bits;
        }
    }
    out.resize(BLOCK, 0);
    out
}

pub fn decode(bytes: &[u8], max_frames: usize) -> Result<SampleData, DecodeError> {
    let broken = DecodeError::Malformed("broken NCW");
    let table = Ncw::table_at(bytes).and_then(|(at, len)| {
        let at = usize::try_from(at).ok()?;
        bytes.get(at..at.checked_add(len)?)
    });
    let Some(ncw) = table.and_then(|table| Ncw::read(bytes, table)) else {
        return Err(broken);
    };
    if ncw.frames > max_frames {
        return Err(DecodeError::TooLarge);
    }
    let (mut left, mut right) = (Vec::new(), Vec::new());
    for index in 0..ncw.frames.div_ceil(BLOCK) {
        let block = ncw.block(index).and_then(|(at, len)| {
            let at = usize::try_from(ncw.data + at).ok()?;
            ncw.decode_block(bytes.get(at..at.checked_add(len)?)?)
        });
        // A broken block is silence.
        let [l, r] = block.unwrap_or_else(|| [vec![0.0; BLOCK], vec![0.0; BLOCK]]);
        left.extend(l);
        if ncw.channels > 1 {
            right.extend(r);
        }
    }
    left.truncate(ncw.frames);
    right.truncate(ncw.frames);
    Ok(SampleData {
        sample_rate: ncw.rate,
        left: left.into(),
        right: (ncw.channels > 1).then(|| right.into()),
        meta: Default::default(),
    })
}

/// An AIFF or AIFF-C of plain PCM (8 to 32 bits, either byte order, or `fl32`).
pub fn decode_aiff(bytes: &[u8], max_frames: usize) -> Result<SampleData, DecodeError> {
    let broken = || DecodeError::Malformed("broken AIFF");
    let (mut at, mut comm, mut data) = (12usize, None, None);
    while let (Some(id), Some(size)) = (word::<4>(bytes, at), word::<4>(bytes, at + 4)) {
        let size = u32::from_be_bytes(size) as usize;
        let body = &bytes[at + 8..];
        let body = &body[..size.min(body.len())];
        match &id {
            b"COMM" => comm = Some(body),
            b"SSND" => data = body.get(8..),
            _ => {}
        }
        at = at
            .saturating_add(8)
            .saturating_add(size)
            .saturating_add(size & 1);
    }
    let (comm, data) = comm.zip(data).ok_or_else(broken)?;
    let short = |at| word(comm, at).map(u16::from_be_bytes).ok_or_else(broken);
    let (channels, bits) = (usize::from(short(0)?), short(6)?);
    // The rate, an 80-bit float.
    let exponent = i32::from(short(8)? & 0x7FFF) - 16_383 - 63;
    let mantissa = word(comm, 10).map(u64::from_be_bytes).ok_or_else(broken)?;
    let rate = (mantissa as f64 * f64::from(exponent.clamp(-200, 100)).exp2()).round();
    let kind = word::<4>(comm, 18).unwrap_or(*b"NONE");
    let float = matches!(&kind, b"fl32" | b"FL32");
    let little = &kind == b"sowt";
    let width = usize::from(bits.div_ceil(8));
    let known = float || matches!(&kind, b"NONE" | b"sowt" | b"twos" | b"in24" | b"in32");
    if !known || !(1..=8).contains(&channels) || !(1..=4).contains(&width) {
        return Err(DecodeError::Unsupported);
    }
    if !(1.0..=1e7).contains(&rate) {
        return Err(broken());
    }
    let frames = data.len() / (width * channels);
    if frames > max_frames {
        return Err(DecodeError::TooLarge);
    }
    if frames == 0 {
        return Err(broken());
    }
    let value = |b: &[u8]| {
        let mut word = [0u8; 4];
        word[..width].copy_from_slice(b);
        if little {
            word[..width].reverse();
        }
        match float {
            true => float_sample(f32::from_be_bytes(word)),
            false => i32::from_be_bytes(word) as f32 / 2_147_483_648.0,
        }
    };
    let channel = |c: usize| -> std::sync::Arc<[f32]> {
        let frames = data.chunks_exact(width * channels);
        frames
            .map(|f| value(&f[c * width..(c + 1) * width]))
            .collect()
    };
    Ok(SampleData {
        sample_rate: rate as u32,
        left: channel(0),
        right: (channels > 1).then(|| channel(1)),
        meta: Default::default(),
    })
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// An NCW of `blocks`, each the bits a value takes (> 0: differences) and its channels' values.
    pub fn ncw(bits: u16, frames: u32, blocks: &[(i16, u16, [&[i32]; 2])]) -> Vec<u8> {
        let mut data = Vec::new();
        let mut table = vec![0u32];
        for (width, flags, channels) in blocks {
            for values in channels {
                data.extend(BLOCK_MAGIC.to_le_bytes());
                data.extend(values[0].to_le_bytes());
                data.extend(width.to_le_bytes());
                data.extend(flags.to_le_bytes());
                data.extend([0; 4]);
                let packed: Vec<i32> = (0..BLOCK)
                    .map(|i| match width {
                        1.. => values.get(i + 1).map_or(0, |next| next - values[i]),
                        _ => values.get(i).copied().unwrap_or(0),
                    })
                    .collect();
                let n = if *width == 0 {
                    u32::from(bits)
                } else {
                    u32::from(width.unsigned_abs())
                };
                let (mut held, mut count) = (0u64, 0);
                for v in packed {
                    held |= (v as u64 & ((1u64 << n) - 1)) << count;
                    count += n;
                    while count >= 8 {
                        data.push(held as u8);
                        held >>= 8;
                        count -= 8;
                    }
                }
            }
            table.push(data.len() as u32);
        }
        let end = HEADER + 4 * table.len();
        let mut out = MAGIC.to_vec();
        out.extend(0x131u32.to_le_bytes());
        out.extend(2u16.to_le_bytes());
        out.extend(bits.to_le_bytes());
        for v in [44_100, frames, HEADER as u32, end as u32, data.len() as u32] {
            out.extend(v.to_le_bytes());
        }
        out.resize(HEADER, 0);
        table.iter().for_each(|t| out.extend(t.to_le_bytes()));
        out.extend(data);
        out
    }

    #[test]
    fn differences_plain_values_and_mid_side_decode() {
        let up: Vec<i32> = (0..512).map(|i| i * 3 - 700).collect();
        let down: Vec<i32> = up.iter().map(|v| -v).collect();
        let few = [5, -6, 7];
        let bytes = ncw(
            16,
            1027,
            &[
                (6, 0, [&up, &down]),
                (-12, 0, [&down, &up]),
                (0, 1, [&few, &few]),
            ],
        );
        let sample = decode(&bytes, 2000).unwrap();
        let left: Vec<i32> = sample.left.iter().map(|v| (v * 32_768.0) as i32).collect();
        let right = sample.right.unwrap();
        let right: Vec<i32> = right.iter().map(|v| (v * 32_768.0) as i32).collect();
        assert_eq!((left.len(), right.len()), (1027, 1027));
        assert_eq!(left[..512], up[..]);
        assert_eq!(right[..512], down[..]);
        assert_eq!(left[512..1024], down[..]);
        assert_eq!(
            (&left[1024..], &right[1024..]),
            (&[10, -12, 14][..], &[0, 0, 0][..])
        );
        assert!(matches!(decode(&bytes, 1000), Err(DecodeError::TooLarge)));
        for cut in 0..bytes.len().min(400) {
            let _ = decode(&bytes[..cut], 2000);
        }
    }

    #[test]
    fn an_aiff_decodes() {
        let mut bytes = b"FORM\0\0\0\0AIFFCOMM\0\0\0\x12".to_vec();
        bytes.extend([0, 1, 0, 0, 0, 2, 0, 16]);
        bytes.extend([0x40, 0x0E, 0xAC, 0x44, 0, 0, 0, 0, 0, 0]);
        bytes.extend(b"SSND\0\0\0\x0C\0\0\0\0\0\0\0\0");
        bytes.extend([0x40, 0, 0xC0, 0]);
        let sample = decode_aiff(&bytes, 10).unwrap();
        assert_eq!(
            (sample.sample_rate, &sample.left[..]),
            (44_100, &[0.5, -0.5][..])
        );
    }
}

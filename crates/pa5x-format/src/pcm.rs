//! PCM sample chunks (`12020010`, uncompressed) inside `PCM/RAMnn.PCM`, and the keyboard's
//! memory accounting for them.
//!
//! Chunk payload = 82-byte header + audio:
//! ```text
//! +0x00 u32 8          +0x04 u32 0x42 (66)
//! +0x08 8-byte sample ID
//! +0x10 u8 channels (1/2)   +0x11 u8 format (0x10 = 16-bit little-endian, 0x80 = Korg-compressed,
//!                                             1 byte per frame per channel)
//! +0x14 u16 sample rate     +0x16 u32 frames      (loop points follow)
//! ```
//! Older Pa5X sets (sample map format 5) store audio in chunks `12000018` with a 66-byte header:
//! ```text
//! +0x00 8-byte sample ID   +0x08 u8 channels   +0x09 u8 format (0x10 = 16-bit big-endian, 0x80 = compressed)
//! +0x0C u16 sample rate    +0x0E u32 frames    (loop points follow)
//! ```
//! Memory formulas mirror `pcm_chunk_sizes` / `pcm_memory` in `kst/kstlib.py`; they reproduce the
//! keyboard's MEMORY INFO page.

use crate::util::{be16, be32, take};
use crate::{FormatError, Result};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

pub const HEADER_LEN: usize = 82;
pub const CHUNK_ID: u32 = 0x1202_0010;
/// Audio chunk of the older format (sample map format 5).
pub const CHUNK_ID_V5: u32 = 0x1200_0018;
pub const HEADER_LEN_V5: usize = 66;
pub const FORMAT_PCM16_LE: u8 = 0x10;
pub const FORMAT_COMPRESSED: u8 = 0x80;
/// Sample size = each PCM chunk payload rounded up to this block.
pub const ALLOC_BLOCK: u64 = 8192;
/// Preload = the first this-many bytes of each PCM chunk payload (the whole payload if shorter).
pub const PRELOAD_BYTES: u64 = 10240;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PcmHeader {
    pub sample_id: [u8; 8],
    pub channels: u8,
    pub format: u8,
    pub sample_rate: u16,
    pub frames: u32,
    /// Header bytes before the audio: [`HEADER_LEN`], or [`HEADER_LEN_V5`] in the older format.
    pub header_len: usize,
}

impl PcmHeader {
    /// Read the header at the start of a PCM chunk payload.
    pub fn parse(payload: &[u8]) -> Result<Self> {
        let h = take(payload, 0, HEADER_LEN)?;
        Ok(PcmHeader {
            sample_id: h[8..16].try_into().expect("8 bytes"),
            channels: h[0x10],
            format: h[0x11],
            sample_rate: be16(h, 0x14)?,
            frames: be32(h, 0x16)?,
            header_len: HEADER_LEN,
        })
    }

    /// Read the header of an older-format chunk (`12000018`).
    pub fn parse_v5(payload: &[u8]) -> Result<Self> {
        let h = take(payload, 0, HEADER_LEN_V5)?;
        Ok(PcmHeader {
            sample_id: h[..8].try_into().expect("8 bytes"),
            channels: h[8],
            format: h[9],
            sample_rate: be16(h, 0x0C)?,
            frames: be32(h, 0x0E)?,
            header_len: HEADER_LEN_V5,
        })
    }

    /// The header of a sample chunk of either format, by its chunk id.
    pub fn parse_chunk(chunk_id: u32, payload: &[u8]) -> Result<Self> {
        if chunk_id == CHUNK_ID_V5 {
            Self::parse_v5(payload)
        } else {
            Self::parse(payload)
        }
    }

    /// Bytes one frame of one channel takes, if the format is known.
    pub fn bytes_per_sample(&self) -> Option<u64> {
        match self.format {
            FORMAT_PCM16_LE => Some(2),
            FORMAT_COMPRESSED => Some(1),
            _ => None,
        }
    }

    /// Audio bytes the header promises.
    pub fn audio_len(&self) -> Option<u64> {
        Some(self.frames as u64 * self.channels as u64 * self.bytes_per_sample()?)
    }

    /// Check the header against the real payload size. A sample whose header claims an absurd
    /// frame count makes the Pa5X abandon the whole set load, so every write validates this.
    pub fn validate(&self, payload_len: usize) -> Result<()> {
        let bad = |m: String| Err(FormatError::Invalid(m));
        if !matches!(self.channels, 1 | 2) {
            return bad(format!("PCM header has {} channels", self.channels));
        }
        let Some(want) = self.audio_len() else {
            return bad(format!("unknown PCM format {:#04x}", self.format));
        };
        let have = (payload_len as u64).saturating_sub(self.header_len as u64);
        if want != have {
            return bad(format!("PCM header promises {want} audio bytes, the chunk holds {have}"));
        }
        Ok(())
    }
}

/// The audio bytes of a PCM chunk payload.
pub fn audio(payload: &[u8]) -> Result<&[u8]> {
    payload.get(HEADER_LEN..).ok_or(FormatError::Truncated { offset: payload.len() })
}

/// A 16-bit PCM chunk as a canonical 44-byte-header WAV file. Korg-compressed samples are not
/// decoded yet (milestone M6).
pub fn to_wav(payload: &[u8]) -> Result<Vec<u8>> {
    let h = PcmHeader::parse(payload)?;
    if h.format != FORMAT_PCM16_LE || h.header_len != HEADER_LEN {
        return Err(FormatError::Invalid(format!("WAV export of PCM format {:#04x} is not supported", h.format)));
    }
    h.validate(payload.len())?;
    let data = audio(payload)?;
    let len = u32::try_from(data.len()).ok().filter(|&n| n <= u32::MAX - 36);
    let len = len.ok_or_else(|| FormatError::Invalid("sample too large for a WAV file".into()))?;
    let block = h.channels as u16 * 2;
    let mut out = Vec::with_capacity(44 + data.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&(h.channels as u16).to_le_bytes());
    out.extend_from_slice(&(h.sample_rate as u32).to_le_bytes());
    out.extend_from_slice(&(h.sample_rate as u32 * block as u32).to_le_bytes());
    out.extend_from_slice(&block.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(data);
    Ok(out)
}

/// Payload size of every PCM sample chunk in one `RAMnn.PCM` file. Reads chunk headers only, so
/// scanning a 1.6 GB sample library touches a few hundred kilobytes.
pub fn chunk_sizes(path: &Path) -> std::io::Result<Vec<u64>> {
    let mut f = File::open(path)?;
    let mut head = [0u8; 8];
    f.read_exact(&mut head)?;
    let end = 8 + u32::from_be_bytes([head[4], head[5], head[6], head[7]]) as u64;
    let mut sizes = Vec::new();
    let mut pos = 8u64;
    while pos + 8 <= end {
        f.seek(SeekFrom::Start(pos))?;
        f.read_exact(&mut head)?;
        let id = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
        let len = u32::from_be_bytes([head[4], head[5], head[6], head[7]]) as u64;
        if id == CHUNK_ID || id == CHUNK_ID_V5 {
            sizes.push(len);
        }
        pos += 8 + len;
    }
    Ok(sizes)
}

/// `(sample bytes, preload bytes)` the keyboard reports for these PCM payload sizes.
pub fn memory(sizes: impl IntoIterator<Item = u64>) -> (u64, u64) {
    sizes.into_iter().fold((0, 0), |(alloc, pre), n| {
        (alloc + n.div_ceil(ALLOC_BLOCK) * ALLOC_BLOCK, pre + n.min(PRELOAD_BYTES))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(channels: u8, format: u8, frames: u32, audio_len: usize) -> Vec<u8> {
        let mut p = vec![0u8; HEADER_LEN + audio_len];
        p[3] = 8;
        p[7] = 0x42;
        p[8..16].copy_from_slice(b"SAMPLEID");
        p[0x10] = channels;
        p[0x11] = format;
        p[0x14..0x16].copy_from_slice(&44100u16.to_be_bytes());
        p[0x16..0x1A].copy_from_slice(&frames.to_be_bytes());
        p
    }

    #[test]
    fn header_fields_and_validation() {
        let p = payload(2, FORMAT_PCM16_LE, 100, 400);
        let h = PcmHeader::parse(&p).unwrap();
        assert_eq!((h.sample_id, h.channels, h.sample_rate, h.frames), (*b"SAMPLEID", 2, 44100, 100));
        h.validate(p.len()).unwrap();
        assert!(h.validate(p.len() - 2).is_err());
        let c = payload(1, FORMAT_COMPRESSED, 100, 100);
        PcmHeader::parse(&c).unwrap().validate(c.len()).unwrap();
        assert!(PcmHeader::parse(&p[..81]).is_err());
    }

    #[test]
    fn wav_has_the_canonical_header() {
        let w = to_wav(&payload(1, FORMAT_PCM16_LE, 3, 6)).unwrap();
        assert_eq!(w.len(), 50);
        assert_eq!(&w[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(w[4..8].try_into().unwrap()), 42);
        assert_eq!(u32::from_le_bytes(w[24..28].try_into().unwrap()), 44100);
        assert_eq!(u32::from_le_bytes(w[40..44].try_into().unwrap()), 6);
        assert!(to_wav(&payload(1, FORMAT_COMPRESSED, 3, 3)).is_err());
    }

    #[test]
    fn memory_rounds_to_blocks_and_caps_preload() {
        assert_eq!(memory([1, 8192, 8193, 20000]), (8192 + 8192 + 16384 + 24576, 1 + 8192 + 8193 + 10240));
        assert_eq!(memory([]), (0, 0));
    }
}

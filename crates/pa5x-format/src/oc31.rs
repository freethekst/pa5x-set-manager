//! Korg OC31 compression (an LZO1Z-derived LZ77 codec), as used by compressed KORF chunks.
//!
//! Payload: `"OC31"` (or `"OC32"`, same codec), u32 **little-endian** uncompressed size, stream.
//! Opcode `t`:
//!
//! | `t`         | Meaning |
//! |-------------|---------|
//! | `00`        | literal run, length 18 + next byte |
//! | `01`        | literal run, length = next u16 BE; length 0 (`01 00 00`) ends the stream |
//! | `02..=0F`   | literal run, length t + 2 |
//! | `40..=FF`   | M2: length (t>>5)+1, dist 1 + ((t&31)<<6) + (b>>2) |
//! | `20..=3F`   | M3: L=t&31 (0 → 34+byte, 1 → u16 BE, else L+2), dist 1 + (b0<<6) + (b1>>2) |
//! | `10..=1F`   | M4: L=t&7 (0 → 10+byte, 1 → u16 BE, else L+2), dist 0x4001 + ((t&8)<<11) + (b0<<6) + (b1>>2) |
//!
//! After every match the low 2 bits of its last byte give 0–3 literals that follow directly.
//! After the end marker comes one byte: the XOR of all decompressed bytes.
//!
//! [`compress`] is a line-for-line port of `oc31_compress` in `kst/kstlib.py` and must stay
//! byte-identical to it: the keyboard is picky about which op sequences it accepts (a stream that
//! starts with a 3-byte literal is skipped), and that encoder's output is proven on a real Pa5X.

use crate::{FormatError, Result};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

fn err<T>(msg: impl Into<String>) -> Result<T> {
    Err(FormatError::Invalid(msg.into()))
}

struct Reader<'a> {
    src: &'a [u8],
    ip: usize,
}

impl<'a> Reader<'a> {
    fn byte(&mut self) -> Result<u8> {
        let b = *self.src.get(self.ip).ok_or(FormatError::Truncated { offset: self.ip })?;
        self.ip += 1;
        Ok(b)
    }

    fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        let s = crate::util::take(self.src, self.ip, n)?;
        self.ip += n;
        Ok(s)
    }

    /// Length field: L==0 → base+byte; L==1 → raw big-endian u16; else L+2.
    fn len(&mut self, l: u8, base: usize) -> Result<usize> {
        Ok(match l {
            0 => base + self.byte()? as usize,
            1 => {
                let b = self.bytes(2)?;
                ((b[0] as usize) << 8) | b[1] as usize
            }
            _ => l as usize + 2,
        })
    }
}

fn copy_match(out: &mut Vec<u8>, dist: usize, n: usize) -> Result<()> {
    if dist == 0 || dist > out.len() {
        return err(format!("OC31: bad distance {dist} at out={}", out.len()));
    }
    let s = out.len() - dist;
    if dist >= n {
        out.extend_from_within(s..s + n);
    } else {
        out.reserve(n);
        for i in 0..n {
            let b = out[s + i];
            out.push(b);
        }
    }
    Ok(())
}

fn decode(src: &[u8], size_hint: usize) -> Result<(Vec<u8>, usize)> {
    let mut r = Reader { src, ip: 0 };
    let mut out = Vec::with_capacity(size_hint);
    loop {
        let t = r.byte()?;
        let last = if t < 16 {
            // literal run / end marker
            let n = r.len(t, 18)?;
            if n == 0 {
                let want = r.byte()?;
                if out.iter().fold(0u8, |a, &c| a ^ c) != want {
                    return err("OC31: checksum mismatch");
                }
                return Ok((out, r.ip));
            }
            out.extend_from_slice(r.bytes(n)?);
            continue;
        } else if t >= 64 {
            // M2: 3..8 bytes, dist <= 2048
            let b = r.byte()?;
            copy_match(&mut out, 1 + (((t & 0x1f) as usize) << 6) + (b >> 2) as usize, (t >> 5) as usize + 1)?;
            b
        } else if t >= 32 {
            // M3: dist <= 16384
            let n = r.len(t & 31, 34)?;
            let b = r.bytes(2)?;
            copy_match(&mut out, 1 + ((b[0] as usize) << 6) + (b[1] >> 2) as usize, n)?;
            b[1]
        } else {
            // M4: dist 16385..
            let n = r.len(t & 7, 10)?;
            let b = r.bytes(2)?;
            let d = (((t & 8) as usize) << 11) + ((b[0] as usize) << 6) + (b[1] >> 2) as usize + 0x4001;
            copy_match(&mut out, d, n)?;
            b[1]
        };
        let trailing = (last & 3) as usize; // 0-3 literals riding on the match
        if trailing != 0 {
            out.extend_from_slice(r.bytes(trailing)?);
        }
    }
}

/// Decode a bare stream (no magic or size). Returns the data and the number of source bytes
/// consumed, including the checksum byte.
pub fn decompress_stream(src: &[u8]) -> Result<(Vec<u8>, usize)> {
    decode(src, 0)
}

/// Uncompressed size announced by an OC31 payload header.
pub fn announced_size(payload: &[u8]) -> Result<usize> {
    match payload.get(..8) {
        Some(h) if &h[..4] == b"OC31" || &h[..4] == b"OC32" => {
            Ok(u32::from_le_bytes([h[4], h[5], h[6], h[7]]) as usize)
        }
        _ => Err(FormatError::WrongMagic { expected: "OC31" }),
    }
}

/// Decode a whole payload (`"OC31"`/`"OC32"` + size + stream), verifying size and checksum.
pub fn decompress(payload: &[u8]) -> Result<Vec<u8>> {
    let size = announced_size(payload)?;
    // The announced size is only a capacity hint here; never trust it for a huge allocation.
    let (out, _) = decode(&payload[8..], size.min(payload.len().saturating_mul(64)))?;
    if out.len() != size {
        return err("OC31: size mismatch");
    }
    Ok(out)
}

const MAXLIT: usize = 273;
const MAXM2D: usize = 2048;
const MAXD: usize = 16384;
const MAXLEN: usize = 289;
const NONE: u32 = u32::MAX;

/// Cheap hasher for the 24-bit match keys (the default SipHash dominates the encoder otherwise).
#[derive(Default)]
struct KeyHasher(u64);

impl Hasher for KeyHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 ^ b as u64).wrapping_mul(0x0000_0100_0000_01B3);
        }
    }
    fn write_u32(&mut self, v: u32) {
        self.0 = (v as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
}

struct Matcher<'a> {
    data: &'a [u8],
    head: HashMap<u32, u32, BuildHasherDefault<KeyHasher>>,
    prev: Vec<u32>,
}

impl Matcher<'_> {
    fn key(&self, i: usize) -> u32 {
        let d = self.data;
        ((d[i] as u32) << 16) | ((d[i + 1] as u32) << 8) | d[i + 2] as u32
    }

    fn insert(&mut self, i: usize) {
        if i + 3 <= self.data.len() {
            let k = self.key(i);
            self.prev[i] = self.head.insert(k, i as u32).unwrap_or(NONE);
        }
    }

    /// Longest earlier match for position `i`: (length, distance), (0, 0) if none.
    fn longest(&self, i: usize) -> (usize, usize) {
        let (d, n) = (self.data, self.data.len());
        if i + 3 > n {
            return (0, 0);
        }
        let (mut best_len, mut best_d) = (0, 0);
        let lim = MAXLEN.min(n - i);
        let mut j = self.head.get(&self.key(i)).copied().unwrap_or(NONE);
        let mut tries = 64;
        while j != NONE && i - j as usize <= MAXD && tries > 0 {
            let ju = j as usize;
            let mut l = 3;
            while l < lim && d[ju + l] == d[i + l] {
                l += 1;
            }
            if l > best_len && (l >= 4 || i - ju <= MAXM2D) {
                best_len = l;
                best_d = i - ju;
                if l == lim {
                    break;
                }
            }
            j = self.prev[ju];
            tries -= 1;
        }
        (best_len, best_d)
    }
}

/// OC31 payload that only uses the op sequences seen in Korg's own files:
/// - the stream starts with a literal run (4..=273 bytes)
/// - literal runs of 4..=273 bytes only after a match with 0 trailing literals
/// - 1..=3 literals ride on the previous match as trailing literals
/// - never two literal runs in a row, no M1/M4 ops, no 16-bit lengths
/// - the last match is an M3; end marker `01 00 00` + XOR checksum
///
/// Greedy LZ with a hash chain, window 16384. Fails (like the reference) on data it cannot
/// express with those ops, e.g. more than 273 bytes with no repeat.
pub fn compress(data: &[u8]) -> Result<Vec<u8>> {
    let n = data.len();
    if n < 4 {
        return err("OC31 data must be at least 4 bytes");
    }
    let size = u32::try_from(n).map_err(|_| FormatError::Invalid("OC31 data larger than 4 GiB".into()))?;
    let mut m = Matcher { data, head: HashMap::default(), prev: vec![NONE; n] };

    // 1) parse into matches (pos, len, dist); everything between them is literals
    for i in 0..4 {
        m.insert(i);
    }
    let mut matches: Vec<(usize, usize, usize)> = Vec::new();
    let mut i = 4;
    while i < n {
        let (l, d) = m.longest(i);
        if l >= 3 {
            matches.push((i, l, d));
            for k in i..i + l {
                m.insert(k);
            }
            i += l;
        } else {
            let run = i - matches.last().map_or(0, |&(p, l, _)| p + l);
            if run >= MAXLIT {
                // the run must be broken by a match
                return err(format!("incompressible run at {i}; cannot encode with Korg-safe ops"));
            }
            m.insert(i);
            i += 1;
        }
    }
    // the final match must be M3-encodable (len >= 4)
    while matches.last().is_some_and(|m| m.1 < 4) {
        matches.pop();
    }

    // 2) encode
    let mut out = Vec::with_capacity(n / 2 + 16);
    out.extend_from_slice(b"OC31");
    out.extend_from_slice(&size.to_le_bytes());
    let lit_run = |out: &mut Vec<u8>, a: usize, b: usize| -> Result<()> {
        let l = b - a;
        if !(4..=MAXLIT).contains(&l) {
            return err(format!("literal run {l} out of range"));
        }
        if l <= 17 {
            out.push((l - 2) as u8);
        } else {
            out.extend_from_slice(&[0, (l - 18) as u8]);
        }
        out.extend_from_slice(&data[a..b]);
        Ok(())
    };

    let first = matches.first().map_or(n, |m| m.0);
    if first > MAXLIT {
        return err("leading literal run too long");
    }
    lit_run(&mut out, 0, first)?;
    for (k, &(pos, l, d)) in matches.iter().enumerate() {
        let last = k + 1 == matches.len();
        let next = if last { n } else { matches[k + 1].0 };
        let gap = next - (pos + l);
        let state = if gap <= 3 { gap } else { 0 };
        let tail = ((((d - 1) & 63) << 2) | state) as u8;
        if l <= 8 && d <= MAXM2D && !last {
            out.extend_from_slice(&[(((l - 1) << 5) | ((d - 1) >> 6)) as u8, tail]);
        } else {
            if l <= 33 {
                out.push((32 | (l - 2)) as u8);
            } else {
                out.extend_from_slice(&[32, (l - 34) as u8]);
            }
            out.extend_from_slice(&[((d - 1) >> 6) as u8, tail]);
        }
        if state != 0 {
            out.extend_from_slice(&data[pos + l..pos + l + state]);
        } else if gap != 0 {
            lit_run(&mut out, pos + l, next)?;
        }
    }
    out.extend_from_slice(&[1, 0, 0, data.iter().fold(0, |a, &c| a ^ c)]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_only_stream_decodes() {
        // 02 = literal run of 4, then the end marker and the XOR checksum
        let mut p = b"OC31\x04\x00\x00\x00\x02abcd\x01\x00\x00".to_vec();
        p.push(b'a' ^ b'b' ^ b'c' ^ b'd');
        assert_eq!(decompress(&p).unwrap(), b"abcd");
        *p.last_mut().unwrap() ^= 1;
        assert!(decompress(&p).is_err());
    }

    #[test]
    fn compress_round_trips_and_starts_with_a_long_literal() {
        let mut data = Vec::new();
        for i in 0..4000u32 {
            data.extend_from_slice(format!("track {} sound {} ", i % 37, i % 11).as_bytes());
        }
        let c = compress(&data).unwrap();
        assert!(c.len() < data.len() / 4);
        assert!(c[8] == 0 || (2..16).contains(&c[8]), "must open with a literal run of 4 or more");
        assert_eq!(decompress(&c).unwrap(), data);
    }

    #[test]
    fn overlapping_match_is_copied_byte_by_byte() {
        let data = vec![7u8; 1000];
        assert_eq!(decompress(&compress(&data).unwrap()).unwrap(), data);
    }

    #[test]
    fn refuses_what_the_reference_refuses() {
        assert!(compress(b"abc").is_err());
        let noise: Vec<u8> = (0..400u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8 ^ (i >> 8) as u8).collect();
        // No repeats to break the literal run: not expressible with Korg-safe ops.
        if let Ok(c) = compress(&noise) {
            assert_eq!(decompress(&c).unwrap(), noise);
        }
    }

    #[test]
    fn truncated_streams_are_errors() {
        let data: Vec<u8> = (0..600u32).map(|i| (i % 23) as u8).collect();
        let c = compress(&data).unwrap();
        for cut in 0..c.len() {
            assert!(decompress(&c[..cut]).is_err(), "cut at {cut}");
        }
    }
}

//! Small bounds-checked readers and the Latin-1 text helpers shared by every format module.
//! All multi-byte integers in Pa5X files are big-endian unless a module says otherwise.

use crate::{FormatError, Result};

pub(crate) fn take(b: &[u8], o: usize, n: usize) -> Result<&[u8]> {
    o.checked_add(n)
        .and_then(|e| b.get(o..e))
        .ok_or(FormatError::Truncated { offset: o })
}

pub(crate) fn be16(b: &[u8], o: usize) -> Result<u16> {
    let s = take(b, o, 2)?;
    Ok(u16::from_be_bytes([s[0], s[1]]))
}

pub(crate) fn be32(b: &[u8], o: usize) -> Result<u32> {
    let s = take(b, o, 4)?;
    Ok(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

/// The bytes of a 0-padded name field up to (not including) the first NUL.
pub fn trim_nul(b: &[u8]) -> &[u8] {
    match b.iter().position(|&c| c == 0) {
        Some(e) => &b[..e],
        None => b,
    }
}

/// Names in Pa5X files are single-byte; like the Python reference we map byte N to U+00NN.
pub fn latin1_decode(b: &[u8]) -> String {
    b.iter().map(|&c| c as char).collect()
}

/// Inverse of [`latin1_decode`]. Fails on characters above U+00FF.
pub fn latin1_encode(s: &str) -> Result<Vec<u8>> {
    s.chars()
        .map(|c| {
            u8::try_from(c as u32)
                .map_err(|_| FormatError::Invalid(format!("name {s:?} has a character outside Latin-1")))
        })
        .collect()
}

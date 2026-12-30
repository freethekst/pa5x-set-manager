//! Directory entry check value.
//!
//! Every KORF directory entry ends with 4 bytes the keyboard verifies:
//! a CRC over `[u16 len][u16 nfields][fields...]` (the entry without its last 4 bytes),
//! fed most-significant bit first with polynomial 0xEDB88320, init 0, no final xor.
//! Verified on 42,333 entries of a real set (see `kst/PA5X_SET_FORMAT.md`).

const POLY: u32 = 0xEDB8_8320;

const fn make_table() -> [u32; 256] {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = (i as u32) << 24;
        let mut k = 0;
        while k < 8 {
            c = if c & 0x8000_0000 != 0 { (c << 1) ^ POLY } else { c << 1 };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
}

static TABLE: [u32; 256] = make_table();

/// Check value for the given entry bytes (everything before the 4 check bytes).
pub fn entry_check(entry_without_check: &[u8]) -> [u8; 4] {
    let mut c: u32 = 0;
    for &b in entry_without_check {
        c = TABLE[(((c >> 24) as u8) ^ b) as usize] ^ (c << 8);
    }
    c.to_be_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn low_five_bits_are_always_zero() {
        // The polynomial's 5 low bits are zero and init is 0, so every check ends in 5 zero bits,
        // exactly like every entry the keyboard writes.
        for n in 0..64u8 {
            let data: Vec<u8> = (0..n).map(|i| i.wrapping_mul(37).wrapping_add(n)).collect();
            assert_eq!(entry_check(&data)[3] & 0x1F, 0);
        }
    }

    #[test]
    fn empty_input_is_zero() {
        assert_eq!(entry_check(&[]), [0, 0, 0, 0]);
    }
}

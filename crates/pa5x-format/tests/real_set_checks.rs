//! Parity test against a real keyboard-saved set. Set PA5X_TEST_SET to a .KST folder;
//! skipped without it.

use pa5x_format::check::entry_check;
use std::path::PathBuf;

fn be16(b: &[u8], o: usize) -> usize {
    u16::from_be_bytes([b[o], b[o + 1]]) as usize
}
fn be32(b: &[u8], o: usize) -> usize {
    u32::from_be_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]) as usize
}

/// Raw directory entries of a KORF file: each is `[u16 len][body incl. 4-byte check]`.
fn directory_entries(file: &[u8]) -> Vec<&[u8]> {
    assert_eq!(&file[..4], &[1, 0, 1, 0x14], "not a KORF file");
    let mut o = 8;
    let hdr = be32(file, o + 4);
    o += 8 + hdr; // header chunk
    let dir_len = be32(file, o + 4);
    let dir = &file[o + 8..o + 8 + dir_len];
    let mut out = Vec::new();
    let mut p = 0;
    while p < dir.len() {
        let n = be16(dir, p);
        out.push(&dir[p..p + 2 + n]);
        p += 2 + n;
    }
    out
}

#[test]
fn every_entry_check_matches_the_keyboard() {
    let Ok(set) = std::env::var("PA5X_TEST_SET") else {
        eprintln!("skipped: PA5X_TEST_SET is not set");
        return;
    };
    let root = PathBuf::from(&set);
    if !root.exists() {
        eprintln!("skipped: {set} not found");
        return;
    }
    let mut checked = 0;
    for rel in ["SOUND/USER08.PCG", "SOUND/USER01.PCG", "PCM/RAM01.PCM", "MULTISMP/RAM.KMP"] {
        let path = root.join(rel);
        let Ok(bytes) = std::fs::read(&path) else { continue };
        for e in directory_entries(&bytes) {
            let (body, check) = e.split_at(e.len() - 4);
            assert_eq!(entry_check(body), check, "{rel}: check mismatch");
            checked += 1;
        }
    }
    assert!(checked > 0, "no entries found under {set}");
    eprintln!("verified {checked} directory entries");
}

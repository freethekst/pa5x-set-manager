//! User sound bank numbering: MIDI Bank Select ↔ `SOUND/<bank>.PCG`, and the internal bank code
//! in directory tag 0. Mirrors the helpers at the end of `kst/kstlib.py`.

use crate::korf::{tag, Entry};
use crate::{FormatError, Result};

/// Byte 1 of directory tag 0 inside `SOUND/<bank>.PCG` (verified on every entry of a real set).
/// The keyboard uses it, not the file name, as the default destination when loading.
pub const SOUND_BANK_CODES: [(&str, u8); 18] = [
    ("USER01", 0x09),
    ("USER02", 0x0A),
    ("USER03", 0x0C),
    ("USER04", 0x0D),
    ("USER05", 0x18),
    ("USER06", 0x19),
    ("USER07", 0x1B),
    ("USER08", 0x1C),
    ("USER09", 0x1D),
    ("USER10", 0x1E),
    ("USER11", 0x1F),
    ("USER12", 0x20),
    ("USERDK01", 0x0B),
    ("USERDK02", 0x14),
    ("USERDK03", 0x1A),
    ("USERDK04", 0x21),
    ("USERDK05", 0x22),
    ("USERDK06", 0x23),
];

pub fn sound_bank_code(bank: &str) -> Option<u8> {
    SOUND_BANK_CODES.iter().find(|(n, _)| *n == bank).map(|&(_, c)| c)
}

pub fn sound_bank_from_code(code: u8) -> Option<&'static str> {
    SOUND_BANK_CODES.iter().find(|&&(_, c)| c == code).map(|&(n, _)| n)
}

/// Bank Select → user bank file name; `None` means a factory/ROM sound.
pub fn user_bank_from_midi(msb: u8, lsb: u8) -> Option<String> {
    match (msb, lsb) {
        (121, 64..=75) => Some(format!("USER{:02}", lsb - 63)),
        (120, 64..=69) => Some(format!("USERDK{:02}", lsb - 63)),
        _ => None,
    }
}

/// User bank file name → Bank Select `(MSB, LSB)`.
pub fn midi_from_user_bank(name: &str) -> Result<(u8, u8)> {
    let bad = || FormatError::Invalid(format!("not a user sound bank: {name:?}"));
    let (msb, digits) = if let Some(d) = name.strip_prefix("USERDK") {
        (120, d)
    } else if let Some(d) = name.strip_prefix("USER") {
        (121, d)
    } else {
        return Err(bad());
    };
    let n: u8 = digits.parse().map_err(|_| bad())?;
    n.checked_add(63).map(|lsb| (msb, lsb)).ok_or_else(bad)
}

/// Point a sound's directory entry at `bank` (e.g. `"USERDK04"`) and `slot` 0–127. Bank and slot
/// always move together; the check value is recomputed when the file is built.
pub fn place_sound(entry: &mut Entry<'_>, bank: &str, slot: u8) -> Result<()> {
    let code = sound_bank_code(bank).ok_or_else(|| FormatError::Invalid(format!("not a user sound bank: {bank:?}")))?;
    let mut f0 = entry
        .field(tag::ADDRESS)
        .filter(|f| f.len() >= 3)
        .ok_or_else(|| FormatError::Invalid("entry has no [type, bank, slot] field".into()))?
        .to_vec();
    f0[1] = code;
    f0[2] = slot;
    entry.set_field(tag::ADDRESS, f0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn midi_mapping_round_trips() {
        for (name, _) in SOUND_BANK_CODES {
            let (msb, lsb) = midi_from_user_bank(name).unwrap();
            assert_eq!(user_bank_from_midi(msb, lsb).as_deref(), Some(name));
        }
        assert_eq!(midi_from_user_bank("USER01").unwrap(), (121, 64));
        assert_eq!(midi_from_user_bank("USERDK06").unwrap(), (120, 69));
        assert_eq!(user_bank_from_midi(121, 0), None);
        assert_eq!(user_bank_from_midi(120, 70), None);
        assert!(midi_from_user_bank("FACTORY").is_err());
    }

    #[test]
    fn codes_are_unique() {
        for (name, code) in SOUND_BANK_CODES {
            assert_eq!(sound_bank_from_code(code), Some(name));
        }
    }
}

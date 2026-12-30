//! The `KeyboardModel` trait: everything that differs between instruments (limits, memory
//! accounting, bank layout, folder layout, build stamp). The engine only talks to a model through
//! this trait, so adding the Pa4X, older Pa5X formats or the Pa5X MG means adding an
//! implementation here, not touching the engine.

use std::path::Path;

/// Memory limits and how the keyboard counts sample memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub samples: u32,
    pub sample_bytes: u64,
    pub preload_bytes: u64,
    pub multisamples: u32,
    pub pcm_files: u32,
    /// Sample size = each PCM chunk payload rounded up to this block.
    pub pcm_alloc_block: u64,
    /// Preload = the first this-many bytes of each PCM chunk payload.
    pub pcm_preload_bytes: u64,
}

/// One user sound bank: a file in `SOUND/`, its directory bank code and its MIDI Bank Select.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SoundBank {
    /// File stem, e.g. `USER01` or `USERDK03`.
    pub name: &'static str,
    /// Byte 1 of directory tag 0; the keyboard's default load target.
    pub code: u8,
    pub msb: u8,
    pub lsb: u8,
    pub drum_kit: bool,
    pub slots: u16,
}

pub trait KeyboardModel: Send + Sync {
    /// Display name, e.g. `Pa5X`.
    fn name(&self) -> &'static str;
    fn limits(&self) -> &Limits;
    /// User sound banks in keyboard order.
    fn sound_banks(&self) -> &[SoundBank];
    /// Folders every set must contain, even when empty (a missing one makes Load All fail).
    fn standard_folders(&self) -> &[&'static str];
    /// Model code that opens this instrument's build stamps in directory tag 6 (`Z105A ORT v1.4.3`).
    fn build_code(&self) -> &'static str;

    /// Index into [`KeyboardModel::sound_banks`] for a Bank Select pair; `None` = factory sound.
    fn bank_from_midi(&self, msb: u8, lsb: u8) -> Option<usize> {
        self.sound_banks().iter().position(|b| b.msb == msb && b.lsb == lsb)
    }

    /// Index of the bank stored in `SOUND/<name>.PCG` (case-insensitive).
    fn bank_by_name(&self, name: &str) -> Option<usize> {
        self.sound_banks().iter().position(|b| b.name.eq_ignore_ascii_case(name))
    }

    /// `(sample bytes, preload bytes)` one PCM chunk payload of this size costs.
    fn pcm_cost(&self, payload_len: u64) -> (u64, u64) {
        let l = self.limits();
        (payload_len.div_ceil(l.pcm_alloc_block) * l.pcm_alloc_block, payload_len.min(l.pcm_preload_bytes))
    }
}

/// The standard Korg Pa5X (not MG). Limits are from SAMPLING MAIN > MEMORY INFO; "GB"/"MB" there
/// are binary units.
pub struct Pa5x;

pub static PA5X: Pa5x = Pa5x;

const PA5X_LIMITS: Limits = Limits {
    samples: 53_130,
    sample_bytes: 4 << 30,
    preload_bytes: 420 << 20,
    multisamples: 7_590,
    pcm_files: 256,
    pcm_alloc_block: crate::pcm::ALLOC_BLOCK,
    pcm_preload_bytes: crate::pcm::PRELOAD_BYTES,
};

const fn pa5x_banks() -> [SoundBank; 18] {
    let codes = crate::bank::SOUND_BANK_CODES;
    let mut out = [SoundBank { name: "", code: 0, msb: 0, lsb: 0, drum_kit: false, slots: 128 }; 18];
    let mut i = 0;
    while i < 18 {
        let drum_kit = i >= 12;
        let n = if drum_kit { i - 12 } else { i } as u8;
        out[i] = SoundBank {
            name: codes[i].0,
            code: codes[i].1,
            msb: if drum_kit { 120 } else { 121 },
            lsb: 64 + n,
            drum_kit,
            slots: 128,
        };
        i += 1;
    }
    out
}

static PA5X_BANKS: [SoundBank; 18] = pa5x_banks();

impl KeyboardModel for Pa5x {
    fn name(&self) -> &'static str {
        "Pa5X"
    }
    fn limits(&self) -> &Limits {
        &PA5X_LIMITS
    }
    fn sound_banks(&self) -> &[SoundBank] {
        &PA5X_BANKS
    }
    fn standard_folders(&self) -> &[&'static str] {
        &[
            "CHORDSEQUENCE",
            "GUITARPRESET",
            "KEYBOARDSET",
            "MATRIXPRESET",
            "MAXXAUDIOPRESET",
            "MIDIPRESET",
            "MULTISMP",
            "PAD",
            "PCM",
            "QTPRESET",
            "SETTINGS",
            "SONGBOOK",
            "SOUND",
            "STYLE",
            "VOICEPRESET",
        ]
    }
    fn build_code(&self) -> &'static str {
        "Z105A"
    }
}

/// Every model this build knows.
pub fn models() -> &'static [&'static dyn KeyboardModel] {
    static ALL: [&dyn KeyboardModel; 1] = [&PA5X];
    &ALL
}

pub fn model_by_name(name: &str) -> Option<&'static dyn KeyboardModel> {
    models().iter().copied().find(|m| m.name().eq_ignore_ascii_case(name))
}

/// Which model wrote the set in this folder. Only the Pa5X exists so far; older formats will be
/// told apart here (format-5 sample maps, 24-byte sound directories).
pub fn detect(_set_root: &Path) -> &'static dyn KeyboardModel {
    &PA5X
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bank;

    #[test]
    fn pa5x_banks_agree_with_the_reference_tables() {
        let m: &dyn KeyboardModel = &PA5X;
        assert_eq!(m.sound_banks().len(), 18);
        for (i, b) in m.sound_banks().iter().enumerate() {
            assert_eq!(bank::sound_bank_code(b.name), Some(b.code));
            assert_eq!(bank::midi_from_user_bank(b.name).unwrap(), (b.msb, b.lsb));
            assert_eq!(m.bank_from_midi(b.msb, b.lsb), Some(i));
            assert_eq!(b.drum_kit, b.name.starts_with("USERDK"));
        }
        assert_eq!(m.bank_from_midi(121, 0), None);
        assert_eq!(m.bank_by_name("userdk02"), Some(13));
    }

    #[test]
    fn pcm_cost_matches_the_memory_formulas() {
        let sizes = [1u64, 8192, 8193, 20000];
        let total = sizes.iter().fold((0, 0), |a, &n| {
            let c = PA5X.pcm_cost(n);
            (a.0 + c.0, a.1 + c.1)
        });
        assert_eq!(total, crate::pcm::memory(sizes));
    }
}

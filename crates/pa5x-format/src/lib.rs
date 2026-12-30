//! Readers and writers for every file type in a Korg Pa5X `.KST` set.
//!
//! The authoritative description of the formats is `kst/PA5X_SET_FORMAT.md`.
//! The Python modules in `kst/` (`kstlib.py`, `sampledb.py`, `kbd2style.py`) were
//! verified on a real Pa5X and are the reference implementation: every module here
//! must produce byte-identical output to them (see `tests/parity.rs`).
//!
//! Modules:
//! - [`tree`]  — Root/Branch/Leaf container (.stg, .ksc, .pdc, .csc)
//! - [`korf`]  — KORF chunk container + directory + KBEG/KEND index (.PCG, .PCM, .KMP, ...)
//! - [`check`] — directory entry check value (CRC, MSB-first, poly 0xEDB88320, init 0)
//! - [`oc31`]  — Korg OC31 (LZO1Z-derived) compression, restricted to Korg-observed ops
//! - [`kmp`]   — RAM.KMP sample map (samples, drum samples, zones, multisamples)
//! - [`pcm`]   — PCM sample chunks and the keyboard's memory accounting
//! - [`bank`]  — user sound bank numbering (MIDI Bank Select, directory bank codes)
//! - [`midi`]  — sound selections and note counts from Standard MIDI Files
//! - [`model`] — the `KeyboardModel` trait (Pa5X now; Pa4X / older Pa5X formats later)

pub mod bank;
pub mod check;
pub mod kmp;
pub mod korf;
pub mod midi;
pub mod model;
pub mod oc31;
pub mod pcm;
pub mod tree;
mod util;

pub use util::{latin1_decode, latin1_encode, trim_nul};

/// Errors produced while reading or writing Pa5X files.
#[derive(Debug, thiserror::Error)]
pub enum FormatError {
    #[error("not a {expected} file")]
    WrongMagic { expected: &'static str },
    #[error("file is truncated at offset {offset}")]
    Truncated { offset: usize },
    #[error("{0}")]
    Invalid(String),
}

pub type Result<T> = std::result::Result<T, FormatError>;

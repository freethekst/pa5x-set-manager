//! Engine for the PA5X Set Manager.
//!
//! Structure (see `kst/APP_BRIEF.md`, section 4b):
//! - [`scan`]     — what one file contributes to the index; parallel and cacheable per file
//! - [`index`]    — opening a set: scan or cache, items, the reference graph (uses / used by),
//!   memory figures
//! - [`problems`] — the list of checks behind the problems panel; a new rule is one function
//! - [`view`]     — the narrow, typed API the UI and the command line read a set through
//! - [`edit`]     — commands (validate / preview / do / undo), the edit state and the workspace
//! - [`import`]   — the sample side of importing from another set: minimal copy into RAM.KMP and new PCM files
//! - [`write`]    — the plan and Save As New Set: minimal rewrites, atomic write, verification
//! - [`session`]  — the single call entry point the desktop shell and the preview bridge share

pub mod edit;
pub mod import;
pub mod index;
pub mod problems;
pub mod scan;
pub mod session;
pub mod view;
pub mod write;

pub use edit::{Command, Workspace};
pub use index::{create_empty_set, new_scratch_set, open_set, EngineError, NodeRef, OpenOptions, SetIndex, Timings};
pub use pa5x_format as format;

/// Pa5X memory limits (SAMPLING MAIN > MEMORY INFO, standard Pa5X). Kept for callers that have
/// no set open; an open set's limits come from its `KeyboardModel`.
pub mod limits {
    pub const MAX_SAMPLES: u32 = 53_130;
    pub const MAX_SAMPLE_BYTES: u64 = 4 * 1024 * 1024 * 1024;
    pub const MAX_PRELOAD_BYTES: u64 = 420 * 1024 * 1024;
    pub const MAX_MULTISAMPLES: u32 = 7_590;
    pub const MAX_PCM_FILES: u32 = 256;
    /// Sample size = each PCM payload rounded up to this block.
    pub const PCM_ALLOC_BLOCK: u64 = 8_192;
    /// Preload = the first this-many bytes of each PCM payload.
    pub const PCM_PRELOAD_BYTES: u64 = 10_240;
}

//! Editing a set: commands, undo/redo and the plan.
//!
//! The source set is never changed. All edits live in a small [`EditState`]: where every style,
//! keyboard set and pad file sits (bank, name, position) and which sound is in which slot. A
//! [`Command`] is validated and applied to a copy of that state; if it is accepted, the copy
//! becomes the current state and the previous one goes on the undo stack. The view of the set
//! (`Workspace::current`) is derived from source + state after every step, so the lists, the
//! reference graph, the memory figures and the problems always show the set as it would be
//! written. [`Workspace::plan`] is the difference between the source and the current state.
//!
//! Items can also come from other open sets ("donors"): an imported style, keyboard set or pad
//! brings the user sounds it selects, and those bring their multisamples and samples (see
//! [`crate::import`]). The state only records what was imported and where it was put; everything
//! else is derived.
//!
//! References follow the sound, not the slot: when a sound moves, every style track, style
//! keyboard set, style pad, keyboard set and pad that selected it selects its new address.

use crate::import;
use crate::index::{percent_decode, NodeRef, SetIndex, SoundItem, TreeItem};
use crate::scan::{classify, FileClass, FileSig, TreeKind};
use crate::view::Category;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

/// Slots in a sound bank.
pub const SLOTS: usize = 128;
/// Longest name the keyboard's own files use (40 characters before the extension).
pub const MAX_NAME: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Separator {
    Space,
    Dash,
    Dot,
}

/// "Number names by position": `001 Name`, `01- Name`, `01.Name`…
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Numbering {
    /// Digits: 2 or 3.
    pub width: u8,
    pub separator: Separator,
}

impl Numbering {
    fn prefix(&self, position: usize) -> String {
        let sep = match self.separator {
            Separator::Space => " ",
            Separator::Dash => "- ",
            Separator::Dot => ".",
        };
        format!("{:0width$}{sep}", position, width = self.width as usize)
    }
}

/// Where a tree file sits: folder relative to the set and on-disk name without extension.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub folder: String,
    pub stem: String,
}

/// One bank folder and its files in display order (pool tree numbers, see [`Pool`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bank {
    pub kind: TreeKind,
    pub folder: String,
    /// The folder this bank has in the source set; `None` for a bank made here.
    pub origin: Option<String>,
    pub items: Vec<usize>,
    pub numbering: Option<Numbering>,
    /// The numbering was recognised from the names on disk, which may have gaps or strays. Such a bank is
    /// renumbered when items arrive or are reordered, but not just because one left.
    pub detected: bool,
    /// Deleted banks stay in the list, so bank numbers never shift.
    pub deleted: bool,
}

/// What a sound slot holds: a sound of the pool, or a copy of one. References follow the sound
/// itself, never a copy, so the two are told apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slot {
    pub sound: usize,
    pub copy: bool,
}

/// A style, keyboard set or pad added to the set: a copy of one of its own (`set` 0) or an
/// import from another set (`set` ≥ 1). `tree` is the index in that set as it is on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Extra {
    pub set: usize,
    pub tree: usize,
}

/// A sound imported from another set (`set` ≥ 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ForeignSound {
    pub set: usize,
    pub sound: usize,
}

/// What Save As tidies up. The first two are the keyboard's own delete options.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cleanup {
    /// *Not assigned to any Sound (+Samples/Drum Samples)*: multisamples and drum samples no
    /// sound uses, with the samples only they used.
    pub unlinked: bool,
    /// *Not assigned to any Multisample/DrumKit*: samples nothing plays, and audio no sample
    /// record names.
    pub unassigned: bool,
    /// Repair: give every directory entry its right check value.
    pub check_values: bool,
    /// Repair: make each sample record name the PCM file and slot its audio is really in.
    pub sample_addresses: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditState {
    /// Per pool tree: the source set's trees, then `extras`.
    pub places: Vec<Place>,
    pub extras: Vec<Extra>,
    pub banks: Vec<Bank>,
    /// Per sound bank of the model: what is in each slot (pool sound numbers).
    pub slots: Vec<Vec<Option<Slot>>>,
    /// Imported sounds; pool sound number = source sounds + position here.
    pub foreign: Vec<ForeignSound>,
    /// Which pool sound stands for a sound of another set: `(set, sound, pool sound)`. It is the
    /// imported sound, or an identical one that was already here. Imported styles, keyboard
    /// sets and pads are repointed through this.
    pub links: Vec<(usize, usize, usize)>,
    /// Deleted styles, keyboard sets and pads (pool tree numbers). They are in no bank.
    pub trash: Vec<usize>,
    /// Source sounds deleted together with what only they used: their multisamples and drum
    /// samples go too, if no other sound uses them.
    pub freed: Vec<usize>,
    pub cleanup: Cleanup,
    /// Pool trees that are encrypted MG content: never renamed, moved or deleted.
    pub locked: Vec<usize>,
}

/// The sets an edit state draws on: the source set (number 0) and the sets items were imported
/// from (1, 2…). Pool tree and pool sound numbers run over the source set's items first.
#[derive(Clone, Copy)]
pub struct Pool<'a> {
    pub src: &'a SetIndex,
    pub donors: &'a [Arc<SetIndex>],
    pub(crate) comparisons: &'a import::Comparisons,
}

impl<'a> Pool<'a> {
    pub fn set(&self, n: usize) -> &'a SetIndex {
        if n == 0 {
            self.src
        } else {
            &self.donors[n - 1]
        }
    }

    /// `(set, index in that set)` of a pool tree.
    pub fn tree_home(&self, st: &EditState, t: usize) -> (usize, usize) {
        match t.checked_sub(self.src.trees.len()) {
            Some(k) => (st.extras[k].set, st.extras[k].tree),
            None => (0, t),
        }
    }

    pub fn tree(&self, st: &EditState, t: usize) -> &'a TreeItem {
        let (set, i) = self.tree_home(st, t);
        &self.set(set).trees[i]
    }

    pub fn sound_home(&self, st: &EditState, i: usize) -> (usize, usize) {
        match i.checked_sub(self.src.sounds.len()) {
            Some(k) => (st.foreign[k].set, st.foreign[k].sound),
            None => (0, i),
        }
    }

    pub fn sound(&self, st: &EditState, i: usize) -> &'a SoundItem {
        let (set, i) = self.sound_home(st, i);
        &self.set(set).sounds[i]
    }

    /// Where the sounds of set `n` (≥ 1) are in the edited set, for the ones that are not at the
    /// address they had there: old address → new address.
    pub fn donor_addresses(&self, st: &EditState, n: usize) -> HashMap<(usize, u8), (usize, u8)> {
        let homes = st.homes();
        let mut out = HashMap::new();
        for (&old, &d) in &self.set(n).sound_by_slot {
            let now = st.resolve(n, d).and_then(|p| homes.get(&p)).copied();
            if let Some(now) = now.filter(|x| *x != old) {
                out.insert(old, now);
            }
        }
        out
    }
}

pub fn set_name(set: &SetIndex) -> String {
    set.root.file_name().map_or_else(|| set.root.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned())
}

/// Why a change to the samples of a set in the older sample-map format is refused, and the way out.
pub fn older_format_message(set: &SetIndex) -> String {
    format!(
        "{} keeps its samples in the older Pa5X format, which this program reads but doesn't write yet. \
         Styles, keyboard sets, pads and sounds can still be organised; to add, copy or remove samples, \
         load the set on the Pa5X, save it again (Save All) and open that copy",
        set_name(set)
    )
}

/// An edit. Items are named by their stable IDs (`file:…`, `sound:…`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    /// Rename a style, keyboard set or pad (its file name is its display name).
    Rename { item: String, name: String },
    /// Move items to a position in a bank: reorders within the bank, moves between banks.
    /// `index` counts the bank's items as shown before the move; `None` = at the end.
    MoveItems { items: Vec<String>, bank: String, index: Option<usize> },
    /// Put sounds (or drum kits) at `slot` and the slots after it. A single sound dropped on an
    /// occupied slot swaps with it. With `copy`, the originals stay and the targets must be empty.
    PlaceSounds { items: Vec<String>, bank: String, slot: u8, copy: bool },
    /// Swap two sounds; every reference to either follows.
    SwapSounds { a: String, b: String },
    /// Turn "number names by position" on for a bank (`Some`) or strip the numbers (`None`).
    NumberBank { bank: String, numbering: Option<Numbering> },
    /// A new, empty style, keyboard-set or pad bank.
    NewBank { category: Category, name: String },
    RenameBank { bank: String, name: String },
    /// Remove a bank that holds nothing.
    DeleteBank { bank: String },
    /// Copy items into this set. `set` 0: copies of this set's own styles, keyboard sets or pads.
    /// `set` ≥ 1: items of another open set (see [`Workspace::add_donor`]), with everything they
    /// need. Styles, keyboard sets and pads go to `bank` (a folder) at `index`; sounds and drum
    /// kits go to `bank` (a sound bank) from `slot`, or to its first truly free slots.
    Import { set: usize, items: Vec<String>, bank: String, index: Option<usize>, slot: Option<u8> },
    /// Delete styles, keyboard sets, pads, sounds or drum kits. With `dependents`, what only they
    /// used goes too: the sounds only the deleted files select, and the multisamples, drum
    /// samples and samples only the deleted sounds use.
    Delete { items: Vec<String>, dependents: bool },
    /// Choose what Save As removes from the sample side (the keyboard's two delete options).
    Cleanup { unlinked: bool, unassigned: bool },
    /// Choose the repairs Save As makes.
    Repair { check_values: bool, sample_addresses: bool },
}

/// One line of a preview or plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Change {
    /// `rename`, `move`, `order`, `sound`, `copy`, `import`, `bank`, `repoint`, `samples`,
    /// `delete`, `cleanup`, `repair`.
    pub kind: &'static str,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Preview {
    pub label: String,
    pub changes: Vec<Change>,
}

// ---------------------------------------------------------------- names

/// Display name → file name. The keyboard escapes what FAT cannot hold as `%XX`.
pub fn percent_encode(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        if matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '%') {
            out.push_str(&format!("%{:02X}", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

/// A name without its position prefix: `024 Bolero` → `Bolero`, `01- Tango` → `Tango`,
/// `02.Oud` → `Oud`. Names that only look numeric (`6/8 Slow`, `80s Disco`) are left alone.
pub fn strip_number(name: &str) -> &str {
    let digits = name.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 || digits > 4 {
        return name;
    }
    let rest = &name[digits..];
    let after_spaces = rest.trim_start_matches(' ');
    let had_space = after_spaces.len() < rest.len();
    let body = match after_spaces.strip_prefix(['-', '.']) {
        Some(b) => b.trim_start_matches(' '),
        None if had_space => after_spaces,
        None => return name,
    };
    if body.is_empty() {
        name
    } else {
        body
    }
}

/// The position prefix of a name, if it has one: digits, separator and number.
fn number_of(name: &str) -> Option<(u8, Separator, u32)> {
    if strip_number(name).len() == name.len() {
        return None;
    }
    let digits = name.bytes().take_while(u8::is_ascii_digit).count();
    let rest = name[digits..].trim_start_matches(' ');
    let separator = if rest.starts_with('-') {
        Separator::Dash
    } else if rest.starts_with('.') {
        Separator::Dot
    } else {
        Separator::Space
    };
    Some((digits as u8, separator, name[..digits].parse().ok()?))
}

/// Is this bank a numbered one? True when at least four in five of its names carry a position
/// prefix of one form (2 or 3 digits, one separator). Real banks are untidy: numbers have gaps
/// where styles were deleted, a late addition sits out of order, a new item has no number yet.
pub fn detect_numbering<S: AsRef<str>>(names: &[S]) -> Option<Numbering> {
    let mut forms: Vec<((u8, Separator), usize)> = Vec::new();
    for name in names {
        let Some((width, separator, _)) = number_of(name.as_ref()).filter(|n| (2..=3).contains(&n.0)) else { continue };
        match forms.iter_mut().find(|f| f.0 == (width, separator)) {
            Some(f) => f.1 += 1,
            None => forms.push(((width, separator), 1)),
        }
    }
    let ((width, separator), count) = forms.into_iter().max_by_key(|f| f.1)?;
    (count >= 2 && count * 5 >= names.len() * 4).then_some(Numbering { width, separator })
}

fn truncate_chars(s: &str, max: usize) -> &str {
    match s.char_indices().nth(max) {
        Some((i, _)) => s[..i].trim_end(),
        None => s,
    }
}

fn check_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty() {
        return Err("A name cannot be empty".into());
    }
    if name.chars().count() > MAX_NAME {
        return Err(format!("A name can have at most {MAX_NAME} characters"));
    }
    if name.chars().any(char::is_control) {
        return Err("A name cannot contain control characters".into());
    }
    if name != name.trim() || name.ends_with('.') {
        return Err("A name cannot start or end with a space, or end with a dot".into());
    }
    Ok(())
}

pub(crate) fn kind_top(kind: TreeKind) -> &'static str {
    match kind {
        TreeKind::Style => "STYLE",
        TreeKind::KeyboardSet => "KEYBOARDSET",
        TreeKind::Pad => "PAD",
        TreeKind::ChordSequence => "CHORDSEQUENCE",
    }
}

/// Bank folders the organiser may change: `STYLE/<bank>`, `KEYBOARDSET/<bank>`, `PAD/<bank>`.
pub(crate) fn editable(kind: TreeKind, folder: &str) -> bool {
    kind != TreeKind::ChordSequence
        && folder.split_once('/').is_some_and(|(top, bank)| top.eq_ignore_ascii_case(kind_top(kind)) && !bank.is_empty() && !bank.contains('/'))
}

fn bank_label(folder: &str) -> String {
    percent_decode(folder.split_once('/').map_or(folder, |(_, b)| b))
}

/// Two sounds with the same name and the same stored data.
fn same_sound(a: &SoundItem, b: &SoundItem) -> bool {
    let (a, b) = (&a.scan, &b.scan);
    a.name == b.name && a.chunk_id == b.chunk_id && a.payload_len == b.payload_len && a.raw_len == b.raw_len && a.payload_hash == b.payload_hash
}

impl EditState {
    pub fn from_source(src: &SetIndex) -> Self {
        let mut banks: Vec<Bank> = Vec::new();
        let mut at: HashMap<(u8, String), usize> = HashMap::new();
        for (t, tree) in src.trees.iter().enumerate() {
            let i = *at.entry((tree.kind as u8, tree.folder.clone())).or_insert_with(|| {
                banks.push(Bank { kind: tree.kind, folder: tree.folder.clone(), origin: Some(tree.folder.clone()), items: Vec::new(), numbering: None, detected: false, deleted: false });
                banks.len() - 1
            });
            banks[i].items.push(t);
        }
        for bank in banks.iter_mut().filter(|b| editable(b.kind, &b.folder)) {
            let names: Vec<&str> = bank.items.iter().map(|&t| src.trees[t].name.as_str()).collect();
            bank.numbering = detect_numbering(&names);
            bank.detected = bank.numbering.is_some();
        }
        let mut slots = vec![vec![None; SLOTS]; src.model.sound_banks().len()];
        for (&(bank, slot), &sound) in &src.sound_by_slot {
            slots[bank][slot as usize] = Some(Slot { sound, copy: false });
        }
        EditState {
            places: src.trees.iter().map(|t| Place { folder: t.folder.clone(), stem: t.stem.clone() }).collect(),
            extras: Vec::new(),
            banks,
            slots,
            foreign: Vec::new(),
            links: Vec::new(),
            trash: Vec::new(),
            freed: Vec::new(),
            cleanup: Cleanup::default(),
            locked: src.trees.iter().enumerate().filter(|(_, t)| t.scan.encrypted).map(|(i, _)| i).collect(),
        }
    }

    fn bank_of(&self, tree: usize) -> usize {
        self.banks.iter().position(|b| b.items.contains(&tree)).expect("every tree is in a bank")
    }

    /// A bank that exists, by its folder.
    fn bank_at(&self, folder: &str) -> Result<usize, String> {
        self.banks.iter().position(|b| !b.deleted && b.folder == folder).ok_or_else(|| format!("There is no bank {}", bank_label(folder)))
    }

    fn name(&self, tree: usize) -> String {
        percent_decode(&self.places[tree].stem)
    }

    /// Is `stem` free in this bank (case-insensitively, as on FAT), ignoring `except`?
    fn stem_free(&self, bank: usize, stem: &str, except: &[usize]) -> bool {
        !self.banks[bank].items.iter().any(|t| !except.contains(t) && self.places[*t].stem.eq_ignore_ascii_case(stem))
    }

    /// `Name`, or `Name(1)`, `Name(2)`… if taken, as the keyboard names duplicates.
    fn unique_stem(&self, bank: usize, name: &str, except: &[usize]) -> String {
        let mut candidate = percent_encode(name);
        let mut n = 0;
        while !self.stem_free(bank, &candidate, except) {
            n += 1;
            let suffix = format!("({n})");
            candidate = percent_encode(&format!("{}{suffix}", truncate_chars(name, MAX_NAME - suffix.len())));
        }
        candidate
    }

    /// Rewrite the position prefixes of one numbered bank.
    fn renumber(&mut self, b: usize) {
        let Some(numbering) = self.banks[b].numbering else { return };
        self.banks[b].detected = false; // from here on its numbers are exactly its positions
        for (pos, t) in self.banks[b].items.clone().into_iter().enumerate() {
            if self.locked.contains(&t) {
                continue; // encrypted MG content keeps its name
            }
            let prefix = numbering.prefix(pos + 1);
            let name = self.name(t);
            let body = truncate_chars(strip_number(&name), MAX_NAME.saturating_sub(prefix.len()));
            self.places[t].stem = percent_encode(&format!("{prefix}{body}"));
        }
    }

    /// After a change to which items banks hold: `arrived` banks got items or a new order,
    /// `left` banks lost some.
    fn renumber_touched(&mut self, arrived: &[usize], left: &[usize]) {
        for b in 0..self.banks.len() {
            if arrived.contains(&b) || (left.contains(&b) && !self.banks[b].detected) {
                self.renumber(b);
            }
        }
    }

    /// Every (bank, slot, is a copy) a pool sound is in.
    fn locations(&self) -> HashMap<usize, Vec<(usize, u8, bool)>> {
        let mut out: HashMap<usize, Vec<(usize, u8, bool)>> = HashMap::new();
        for (b, slots) in self.slots.iter().enumerate() {
            for (s, slot) in slots.iter().enumerate() {
                if let Some(x) = slot {
                    out.entry(x.sound).or_default().push((b, s as u8, x.copy));
                }
            }
        }
        out
    }

    /// Where each pool sound itself (not a copy) is.
    pub fn homes(&self) -> HashMap<usize, (usize, u8)> {
        let mut out = HashMap::new();
        for (b, slots) in self.slots.iter().enumerate() {
            for (s, slot) in slots.iter().enumerate() {
                if let Some(x) = slot.filter(|x| !x.copy) {
                    out.insert(x.sound, (b, s as u8));
                }
            }
        }
        out
    }

    /// The pool sound that stands for sound `sound` of set `set`.
    pub fn resolve(&self, set: usize, sound: usize) -> Option<usize> {
        self.links.iter().find(|l| (l.0, l.1) == (set, sound)).map(|l| l.2)
    }

    fn link(&mut self, set: usize, sound: usize, pool_sound: usize) {
        self.links.retain(|l| (l.0, l.1) != (set, sound));
        self.links.push((set, sound, pool_sound));
    }

    /// Old address → new address of every source sound that is no longer where the source has
    /// it. A copy never counts: references stay with the sound they were made for.
    pub fn address_map(&self, src: &SetIndex) -> HashMap<(usize, u8), (usize, u8)> {
        let homes = self.homes();
        let mut out = HashMap::new();
        for (&old, &sound) in &src.sound_by_slot {
            if let Some(&now) = homes.get(&sound).filter(|n| **n != old) {
                out.insert(old, now);
            }
        }
        out
    }
}

// ---------------------------------------------------------------- applying commands

/// Pool tree number of an item of the edited set.
fn tree_of(cur: &SetIndex, id: &str) -> Result<usize, String> {
    match cur.parse_id(id) {
        Some(NodeRef::File(i)) if cur.trees[i].scan.encrypted => Err(locked_message(&cur.trees[i].name)),
        Some(NodeRef::File(i)) => Ok(cur.trees[i].source),
        _ => Err(format!("{id} is not a style, keyboard set or pad of this set")),
    }
}

fn locked_message(name: &str) -> String {
    format!("\"{}\" is encrypted MG content. It is kept exactly as it is: it can't be moved, renamed, deleted or copied", name.trim())
}

/// Is this pool sound encrypted MG content?
fn sound_locked(pool: &Pool<'_>, st: &EditState, sound: usize) -> bool {
    pool.sound(st, sound).scan.encrypted
}



/// `(what the slot holds, bank, slot)` of a sound that sits in a slot the organiser manages.
fn sound_of(cur: &SetIndex, st: &EditState, id: &str) -> Result<(Slot, usize, u8), String> {
    let Some(NodeRef::Sound(i)) = cur.parse_id(id) else { return Err(format!("{id} is not a sound of this set")) };
    let s = &cur.sounds[i];
    if s.scan.encrypted {
        return Err(locked_message(&s.scan.name));
    }
    let held = match (s.bank, s.scan.slot) {
        (Some(bank), Some(slot)) if !s.shadowed => st.slots[bank][slot as usize].filter(|x| x.sound == s.source).map(|x| (x, bank, slot)),
        _ => None,
    };
    held.ok_or_else(|| format!("\"{}\" is not in a regular slot and cannot be moved", s.scan.name))
}

fn sound_label(pool: &Pool<'_>, st: &EditState, sound: usize) -> String {
    pool.sound(st, sound).scan.name.trim().to_string()
}

fn slot_label(src: &SetIndex, bank: usize, slot: u8) -> String {
    format!("{} #{slot}", src.model.sound_banks()[bank].name)
}

fn category_kind(category: Category) -> Result<TreeKind, String> {
    match category {
        Category::Styles => Ok(TreeKind::Style),
        Category::KeyboardSets => Ok(TreeKind::KeyboardSet),
        Category::Pads => Ok(TreeKind::Pad),
        _ => Err("Only styles, keyboard sets and pads are kept in banks you can make".into()),
    }
}

/// A slot that is empty and that nothing points at, nearest to where the sound was: its own
/// bank and slot, then its bank from the start, then the other banks of its kind.
fn free_slot(src: &SetIndex, st: &EditState, pointed_at: &HashSet<(usize, u8)>, bank: usize, slot: u8, only_bank: bool) -> Option<(usize, u8)> {
    let banks = src.model.sound_banks();
    let free = |b: usize, s: usize| st.slots[b][s].is_none() && !pointed_at.contains(&(b, s as u8));
    if free(bank, slot as usize) {
        return Some((bank, slot));
    }
    let others = (0..banks.len()).filter(|&b| b != bank && !only_bank && banks[b].drum_kit == banks[bank].drum_kit);
    std::iter::once(bank).chain(others).find_map(|b| (0..SLOTS).find(|&s| free(b, s)).map(|s| (b, s as u8)))
}

/// Make sure sound `d` of set `set` has a stand-in here: an identical sound that is already in
/// the set, or a new import in a truly free slot.
fn ensure_sound(pool: &Pool<'_>, st: &mut EditState, set: usize, d: usize, pointed_at: &HashSet<(usize, u8)>) -> Result<(), String> {
    let item = &pool.set(set).sounds[d];
    let (Some(bank), Some(slot), false) = (item.bank, item.scan.slot, item.shadowed) else { return Ok(()) };
    let homes = st.homes();
    if st.resolve(set, d).is_some_and(|p| homes.contains_key(&p)) {
        return Ok(());
    }
    // anything identical already here is reused; the one at the same address first
    let mut twin = None;
    for (&p, &home) in &homes {
        if same_sound(pool.sound(st, p), item) && (twin.is_none() || home == (bank, slot)) {
            twin = Some(p);
        }
    }
    if let Some(p) = twin {
        st.link(set, d, p);
        return Ok(());
    }
    let (b, s) = free_slot(pool.src, st, pointed_at, bank, slot, false).ok_or_else(|| {
        let what = if pool.src.model.sound_banks()[bank].drum_kit { "drum kit" } else { "sound" };
        format!("There is no free {what} slot left for \"{}\"", item.scan.name.trim())
    })?;
    let p = pool.src.sounds.len() + st.foreign.len();
    st.foreign.push(ForeignSound { set, sound: d });
    st.slots[b][s as usize] = Some(Slot { sound: p, copy: false });
    st.link(set, d, p);
    Ok(())
}

/// Slots of the edited set that files select although they are empty, plus the ones the given
/// trees of set `set` would select.
fn pointed_at(pool: &Pool<'_>, cur: &SetIndex, set: usize, trees: &[usize]) -> HashSet<(usize, u8)> {
    let mut out: HashSet<(usize, u8)> = cur.empty_refs.iter().map(|e| (e.bank, e.slot)).collect();
    if set > 0 {
        out.extend(pool.set(set).empty_refs.iter().filter(|e| trees.contains(&e.tree)).map(|e| (e.bank, e.slot)));
    }
    out
}

fn files_equal(a: &Path, b: &Path) -> bool {
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(x), Ok(y)) if x.len() == y.len() => matches!((std::fs::read(a), std::fs::read(b)), (Ok(p), Ok(q)) if p == q),
        _ => false,
    }
}

fn import_trees(pool: &Pool<'_>, cur: &SetIndex, st: &mut EditState, set: usize, trees: &[usize], bank: &str, index: Option<usize>) -> Result<String, String> {
    let target = st.bank_at(bank)?;
    let kind = st.banks[target].kind;
    if !editable(kind, bank) {
        return Err("Items cannot be put into this folder".into());
    }
    let pointed = pointed_at(pool, cur, set, trees);
    let (mut added, mut skipped): (Vec<usize>, usize) = (Vec::new(), 0);
    let mut from_numbered: HashMap<String, Option<Numbering>> = HashMap::new();
    // an empty bank takes on the numbering of what is put into it first, names as they are
    let adopt = st.banks[target].items.is_empty() && st.banks[target].numbering.is_none();
    let mut adopted = false;
    for &i in trees {
        // where the item really comes from: a copy of a copy is a copy of the original
        let (home, at) = if set == 0 { pool.tree_home(st, cur.trees[i].source) } else { (set, i) };
        let donor = pool.set(home);
        let item = &donor.trees[at];
        if item.kind != kind {
            return Err(format!("\"{}\" is not the same type of item as the ones in {}", item.name, bank_label(bank)));
        }
        if item.scan.encrypted {
            return Err(locked_message(&item.name));
        }
        let name = if set == 0 { cur.trees[i].name.clone() } else { item.name.clone() };
        if set > 0 {
            let mg: Vec<&str> = donor
                .uses_of(NodeRef::File(at))
                .iter()
                .filter_map(|e| match donor.node_ref(e.node) {
                    NodeRef::Sound(d) if donor.sounds[d].scan.encrypted => Some(donor.sounds[d].scan.name.trim()),
                    _ => None,
                })
                .collect();
            if !mg.is_empty() {
                return Err(format!(
                    "\"{}\" plays encrypted MG sound(s) ({}{}). Their samples can't be identified, so they can only be used in their own set",
                    item.name,
                    mg.iter().take(3).copied().collect::<Vec<_>>().join(", "),
                    if mg.len() > 3 { ", …" } else { "" }
                ));
            }
            let used: Vec<usize> = donor
                .uses_of(NodeRef::File(at))
                .iter()
                .filter_map(|e| match donor.node_ref(e.node) {
                    NodeRef::Sound(d) => Some(d),
                    _ => None,
                })
                .collect();
            // already here? the same file under the same name, playing the same sounds
            let homes = st.homes();
            let here = st.banks[target].items.iter().copied().find(|&t| st.places[t].stem.eq_ignore_ascii_case(&item.stem));
            let same_file = here.is_some_and(|t| {
                let (other_set, other) = pool.tree_home(st, t);
                let other_set = pool.set(other_set);
                other_set.trees[other].ext.eq_ignore_ascii_case(&item.ext) && files_equal(&other_set.root.join(&other_set.trees[other].origin), &donor.root.join(&item.origin))
            });
            let same_sounds = || {
                used.iter().all(|&d| {
                    let s = &donor.sounds[d];
                    let address = s.bank.zip(s.scan.slot);
                    homes.iter().any(|(&p, &home)| Some(home) == address && same_sound(pool.sound(st, p), s))
                })
            };
            // or this very file, imported into this bank before
            let imported_before = st.banks[target].items.iter().any(|&t| t >= pool.src.trees.len() && pool.tree_home(st, t) == (home, at));
            if imported_before || (same_file && same_sounds()) {
                skipped += 1;
                continue;
            }
            for d in used {
                ensure_sound(pool, st, home, d, &pointed)?;
            }
        }
        // a name loses its number when it leaves a numbered bank for one that is not numbered
        let numbered = *from_numbered.entry(format!("{set}:{}", if set == 0 { cur.trees[i].folder.clone() } else { item.folder.clone() })).or_insert_with(|| {
            if set == 0 {
                st.banks[st.bank_of(cur.trees[i].source)].numbering
            } else {
                let names: Vec<&str> = donor.trees.iter().filter(|t| t.kind == kind && t.folder == item.folder).map(|t| t.name.as_str()).collect();
                detect_numbering(&names)
            }
        });
        if let Some(n) = numbered.filter(|_| adopt && !adopted) {
            st.banks[target].numbering = Some(n);
            st.banks[target].detected = true;
            adopted = true;
        }
        // (and in a numbered bank it gets a new one, so the old one says nothing about a clash)
        let name = if !adopted && (numbered.is_some() || st.banks[target].numbering.is_some()) { strip_number(&name).to_string() } else { name };
        let t = pool.src.trees.len() + st.extras.len();
        st.extras.push(Extra { set: home, tree: at });
        let stem = st.unique_stem(target, truncate_chars(&name, MAX_NAME), &[]);
        st.places.push(Place { folder: bank.to_string(), stem });
        let shown = st.banks[target].items.len() - added.len();
        let position = index.map_or(shown, |x| x.min(shown)) + added.len();
        st.banks[target].items.insert(position, t);
        added.push(t);
    }
    if added.is_empty() {
        return Err(if skipped > 0 { format!("{} already has {}", bank_label(bank), if skipped == 1 { "this item".to_string() } else { format!("these {skipped} items") }) } else { "Nothing to copy".into() });
    }
    if !adopted {
        st.renumber_touched(&[target], &[]);
    }
    let what = if added.len() == 1 { format!("\"{}\"", st.name(added[0])) } else { format!("{} items", added.len()) };
    Ok(if set == 0 {
        format!("Copy {what} to {}", bank_label(bank))
    } else {
        format!("Import {what} from {} into {}", set_name(pool.set(set)), bank_label(bank))
    })
}

fn import_sounds(pool: &Pool<'_>, cur: &SetIndex, st: &mut EditState, set: usize, sounds: &[usize], bank: &str, slot: Option<u8>) -> Result<String, String> {
    let src = pool.src;
    let banks = src.model.sound_banks();
    if set == 0 {
        return Err("Sounds of this set are copied with Ctrl while dragging".into());
    }
    let donor = pool.set(set);
    let target = src.model.bank_by_name(bank).ok_or_else(|| format!("There is no sound bank {bank}"))?;
    let pointed = pointed_at(pool, cur, 0, &[]);
    let mut first = None;
    for (k, &d) in sounds.iter().enumerate() {
        let item = &donor.sounds[d];
        if item.scan.encrypted {
            return Err(format!("\"{}\" is encrypted MG content. Its samples can't be identified, so it can only be used in its own set", item.scan.name.trim()));
        }
        let (Some(from), Some(_), false) = (item.bank, item.scan.slot, item.shadowed) else {
            return Err(format!("\"{}\" is not in a regular slot and cannot be imported", item.scan.name.trim()));
        };
        if banks[from].drum_kit != banks[target].drum_kit {
            let (what, place) = if banks[from].drum_kit { ("Drum kits", "drum kit") } else { ("Sounds", "sound") };
            return Err(format!("{what} can only go into {place} banks"));
        }
        let at = match slot {
            Some(s) => {
                let s = s as usize + k;
                if s >= SLOTS {
                    return Err(format!("{} sounds do not fit from slot {}: a bank has {SLOTS} slots", sounds.len(), slot.unwrap_or(0)));
                }
                if st.slots[target][s].is_some() {
                    return Err(format!("{} is not empty; sounds can only be placed in empty slots (shown as ---)", slot_label(src, target, s as u8)));
                }
                s as u8
            }
            None => free_slot(src, st, &pointed, target, 0, true).map(|x| x.1).ok_or_else(|| format!("{} has no free slot left", banks[target].name))?,
        };
        let p = src.sounds.len() + st.foreign.len();
        st.foreign.push(ForeignSound { set, sound: d });
        st.slots[target][at as usize] = Some(Slot { sound: p, copy: false });
        let homes = st.homes();
        if !st.resolve(set, d).is_some_and(|x| homes.contains_key(&x)) {
            st.link(set, d, p);
        }
        first.get_or_insert(at);
    }
    let first = first.ok_or("Nothing to import")?;
    let what = if sounds.len() == 1 { format!("\"{}\"", donor.sounds[sounds[0]].scan.name.trim()) } else { format!("{} sounds", sounds.len()) };
    Ok(format!("Import {what} from {} to {}", set_name(donor), slot_label(src, target, first)))
}

/// Apply a command to `st`. On `Err` the state may be half-changed and must be discarded; callers
/// always work on a copy. Returns the label for the undo history.
pub fn apply(cmd: &Command, pool: &Pool<'_>, cur: &SetIndex, st: &mut EditState) -> Result<String, String> {
    let src = pool.src;
    let label = match cmd {
        Command::Rename { item, name } => {
            let t = tree_of(cur, item)?;
            let b = st.bank_of(t);
            if !editable(st.banks[b].kind, &st.banks[b].folder) {
                return Err("Items in this folder cannot be renamed".into());
            }
            check_name(name)?;
            let old = st.name(t);
            // in a numbered bank the item keeps its number
            let mut name = name.clone();
            if st.banks[b].numbering.is_some() {
                let prefix = &old[..old.len() - strip_number(&old).len()];
                name = format!("{prefix}{}", truncate_chars(strip_number(&name), MAX_NAME.saturating_sub(prefix.len())));
            }
            let stem = percent_encode(&name);
            if !st.stem_free(b, &stem, &[t]) {
                return Err(format!("{} already has an item named \"{name}\"", bank_label(&st.banks[b].folder)));
            }
            st.places[t].stem = stem;
            format!("Rename \"{old}\" to \"{name}\"")
        }
        Command::MoveItems { items, bank, index } => {
            let target = st.bank_at(bank)?;
            let kind = st.banks[target].kind;
            if !editable(kind, bank) {
                return Err("Items cannot be moved into this folder".into());
            }
            let mut moved: Vec<usize> = Vec::new();
            let mut left: Vec<usize> = Vec::new();
            for id in items {
                let t = tree_of(cur, id)?;
                let from = st.bank_of(t);
                if st.banks[from].kind != kind {
                    return Err(format!("\"{}\" is not the same type of item as the ones in {}", st.name(t), bank_label(bank)));
                }
                if !editable(kind, &st.banks[from].folder) {
                    return Err(format!("\"{}\" cannot be moved out of its folder", st.name(t)));
                }
                if !moved.contains(&t) {
                    moved.push(t);
                }
                if from != target && !left.contains(&from) {
                    left.push(from);
                }
            }
            if moved.is_empty() {
                return Err("Nothing to move".into());
            }
            // the drop position counts items as shown; items being moved disappear from before it
            let shown = &st.banks[target].items;
            let at = index.unwrap_or(shown.len()).min(shown.len());
            let at = at - shown[..at].iter().filter(|t| moved.contains(t)).count();
            let arriving: Vec<usize> = moved.iter().copied().filter(|t| !st.banks[target].items.contains(t)).collect();
            let before = st.banks[target].items.clone();
            // an empty bank takes on the numbering of what is moved into it, names as they are
            let adopted = before.is_empty() && st.banks[target].numbering.is_none() && arriving.first().and_then(|&t| st.banks[st.bank_of(t)].numbering).is_some();
            if adopted {
                st.banks[target].numbering = st.banks[st.bank_of(arriving[0])].numbering;
                st.banks[target].detected = true;
            }
            // a name loses its number when it leaves a numbered bank for one that is not numbered
            // (and in a numbered bank it gets a new one)
            let strip: Vec<usize> = arriving.iter().copied().filter(|&t| !adopted && (st.banks[target].numbering.is_some() || st.banks[st.bank_of(t)].numbering.is_some())).collect();
            for b in &mut st.banks {
                b.items.retain(|t| !moved.contains(t));
            }
            let at = at.min(st.banks[target].items.len());
            st.banks[target].items.splice(at..at, moved.iter().copied());
            // an arrival whose name is taken becomes "Name(1)", as on the keyboard
            let mut unnamed = arriving.clone();
            for &t in &arriving {
                let name = st.name(t);
                let name = if strip.contains(&t) { strip_number(&name).to_string() } else { name };
                st.places[t] = Place { folder: bank.clone(), stem: st.unique_stem(target, &name, &unnamed) };
                unnamed.retain(|x| *x != t);
            }
            let reordered = st.banks[target].items != before;
            st.renumber_touched(if reordered && !adopted { std::slice::from_ref(&target) } else { &[] }, &left);
            let what = if moved.len() == 1 { format!("\"{}\"", st.name(moved[0])) } else { format!("{} items", moved.len()) };
            if arriving.is_empty() {
                format!("Reorder {what} in {}", bank_label(bank))
            } else {
                format!("Move {what} to {}", bank_label(bank))
            }
        }
        Command::PlaceSounds { items, bank, slot, copy } => {
            let banks = src.model.sound_banks();
            let target = src.model.bank_by_name(bank).ok_or_else(|| format!("There is no sound bank {bank}"))?;
            let mut moving: Vec<(Slot, usize, u8)> = Vec::new();
            for id in items {
                let found = sound_of(cur, st, id)?;
                if banks[found.1].drum_kit != banks[target].drum_kit {
                    let (what, place) = if banks[found.1].drum_kit { ("Drum kits", "drum kit") } else { ("Sounds", "sound") };
                    return Err(format!("{what} can only go into {place} banks"));
                }
                if !moving.contains(&found) {
                    moving.push(found);
                }
            }
            if moving.is_empty() {
                return Err("Nothing to place".into());
            }
            if *slot as usize + moving.len() > SLOTS {
                return Err(format!("{} sounds do not fit from slot {slot}: a bank has {SLOTS} slots", moving.len()));
            }
            let first = moving[0];
            let occupant = st.slots[target][*slot as usize];
            let elsewhere = (first.1, first.2) != (target, *slot);
            if let Some(o) = occupant.filter(|o| sound_locked(pool, st, o.sound)) {
                if moving.len() == 1 && !copy && elsewhere {
                    return Err(locked_message(&pool.sound(st, o.sound).scan.name));
                }
            }
            if moving.len() == 1 && !copy && occupant.is_some() && elsewhere {
                // dropped on an occupied slot: swap
                st.slots[first.1][first.2 as usize] = occupant;
                st.slots[target][*slot as usize] = Some(first.0);
                format!("Swap \"{}\" and \"{}\"", sound_label(pool, st, first.0.sound), sound_label(pool, st, occupant.expect("occupied").sound))
            } else {
                for (k, _) in moving.iter().enumerate() {
                    let s = *slot as usize + k;
                    let free = match st.slots[target][s] {
                        None => true,
                        Some(_) if *copy => false,
                        Some(_) => moving.iter().any(|m| (m.1, m.2 as usize) == (target, s)),
                    };
                    if !free {
                        return Err(format!("{} is not empty; sounds can only be placed in empty slots (shown as ---)", slot_label(src, target, s as u8)));
                    }
                }
                if !copy {
                    for m in &moving {
                        st.slots[m.1][m.2 as usize] = None;
                    }
                }
                for (k, m) in moving.iter().enumerate() {
                    st.slots[target][*slot as usize + k] = Some(Slot { sound: m.0.sound, copy: *copy || m.0.copy });
                }
                let what = if moving.len() == 1 { format!("\"{}\"", sound_label(pool, st, first.0.sound)) } else { format!("{} sounds", moving.len()) };
                format!("{} {what} to {}", if *copy { "Copy" } else { "Move" }, slot_label(src, target, *slot))
            }
        }
        Command::SwapSounds { a, b } => {
            let (x, y) = (sound_of(cur, st, a)?, sound_of(cur, st, b)?);
            let banks = src.model.sound_banks();
            if banks[x.1].drum_kit != banks[y.1].drum_kit {
                return Err("A sound and a drum kit cannot swap places".into());
            }
            if (x.1, x.2) == (y.1, y.2) {
                return Err("Pick two different sounds to swap".into());
            }
            st.slots[x.1][x.2 as usize] = Some(y.0);
            st.slots[y.1][y.2 as usize] = Some(x.0);
            format!("Swap \"{}\" and \"{}\"", sound_label(pool, st, x.0.sound), sound_label(pool, st, y.0.sound))
        }
        Command::NumberBank { bank, numbering } => {
            let b = st.bank_at(bank)?;
            if !editable(st.banks[b].kind, bank) {
                return Err("This folder cannot be numbered".into());
            }
            match numbering {
                Some(n) => {
                    if !(2..=3).contains(&n.width) {
                        return Err("Numbers can have 2 or 3 digits".into());
                    }
                    if n.width == 2 && st.banks[b].items.len() > 99 {
                        return Err("This bank has more than 99 items; use 3 digits".into());
                    }
                    st.banks[b].numbering = Some(*n);
                    st.renumber(b);
                    format!("Number names in {}", bank_label(bank))
                }
                None => {
                    st.banks[b].numbering = None;
                    st.banks[b].detected = false;
                    for t in st.banks[b].items.clone() {
                        let name = st.name(t);
                        let bare = strip_number(&name).to_string();
                        if bare != name && !st.locked.contains(&t) {
                            st.places[t].stem = st.unique_stem(b, &bare, &[t]);
                        }
                    }
                    format!("Remove numbers in {}", bank_label(bank))
                }
            }
        }
        Command::NewBank { category, name } => {
            let kind = category_kind(*category)?;
            check_name(name)?;
            let folder = format!("{}/{}", st.banks.iter().find(|b| b.kind == kind && editable(kind, &b.folder)).and_then(|b| b.folder.split_once('/')).map_or(kind_top(kind), |(top, _)| top), percent_encode(name));
            match st.banks.iter().position(|b| b.kind == kind && b.folder.eq_ignore_ascii_case(&folder)) {
                Some(b) if !st.banks[b].deleted => return Err(format!("There is already a bank named \"{}\"", bank_label(&st.banks[b].folder))),
                // a bank deleted earlier in this session comes back as it was
                Some(b) => {
                    st.banks[b].deleted = false;
                    st.banks[b].folder = folder;
                }
                None => st.banks.push(Bank { kind, folder, origin: None, items: Vec::new(), numbering: None, detected: false, deleted: false }),
            }
            format!("New bank \"{name}\"")
        }
        Command::RenameBank { bank, name } => {
            let b = st.bank_at(bank)?;
            let kind = st.banks[b].kind;
            if !editable(kind, bank) {
                return Err("This folder cannot be renamed".into());
            }
            if st.banks[b].items.iter().any(|t| st.locked.contains(t)) {
                return Err(format!("{} holds encrypted MG content, so its folder keeps its name", bank_label(bank)));
            }
            check_name(name)?;
            let folder = format!("{}/{}", bank.split_once('/').map_or(kind_top(kind), |(top, _)| top), percent_encode(name));
            if st.banks.iter().enumerate().any(|(i, x)| i != b && !x.deleted && x.kind == kind && x.folder.eq_ignore_ascii_case(&folder)) {
                return Err(format!("There is already a bank named \"{name}\""));
            }
            for t in st.banks[b].items.clone() {
                st.places[t].folder = folder.clone();
            }
            let old = bank_label(bank);
            st.banks[b].folder = folder;
            format!("Rename bank \"{old}\" to \"{name}\"")
        }
        Command::DeleteBank { bank } => {
            let b = st.bank_at(bank)?;
            if !editable(st.banks[b].kind, bank) {
                return Err("This folder cannot be deleted".into());
            }
            if !st.banks[b].items.is_empty() {
                return Err(format!("{} is not empty; only an empty bank can be deleted", bank_label(bank)));
            }
            st.banks[b].deleted = true;
            format!("Delete bank \"{}\"", bank_label(bank))
        }
        Command::Delete { items, dependents } => {
            let mut trees: Vec<usize> = Vec::new(); // in the edited set
            let mut sounds: Vec<(Slot, usize, u8)> = Vec::new();
            for id in items {
                match cur.parse_id(id) {
                    Some(NodeRef::File(i)) if cur.trees[i].scan.encrypted => return Err(locked_message(&cur.trees[i].name)),
                    Some(NodeRef::File(i)) if !trees.contains(&i) => trees.push(i),
                    Some(NodeRef::Sound(_)) => {
                        let found = sound_of(cur, st, id)?;
                        if !sounds.contains(&found) {
                            sounds.push(found);
                        }
                    }
                    Some(NodeRef::File(_)) => {}
                    _ => return Err(format!("{id} cannot be deleted here: only styles, keyboard sets, pads, sounds and drum kits can")),
                }
            }
            if trees.is_empty() && sounds.is_empty() {
                return Err("Nothing to delete".into());
            }
            let chosen = (trees.len(), sounds.len());
            for &i in &trees {
                let b = st.bank_of(cur.trees[i].source);
                if !editable(st.banks[b].kind, &st.banks[b].folder) {
                    return Err(format!("\"{}\" cannot be deleted from its folder", cur.trees[i].name));
                }
            }
            if *dependents {
                import::check_zone_order(src)?;
            }
            if *dependents && !trees.is_empty() {
                for (file, _) in &src.unreadable {
                    let rel = &src.files[*file].rel;
                    if matches!(classify(rel), FileClass::Tree(TreeKind::Style | TreeKind::KeyboardSet | TreeKind::Pad)) {
                        return Err(format!("{rel} could not be read. Repair it or delete without dependents so its sounds are kept."));
                    }
                }
                // the sounds only the deleted files select
                for &i in &trees {
                    for e in cur.uses_of(NodeRef::File(i)) {
                        let NodeRef::Sound(s) = cur.node_ref(e.node) else { continue };
                        let only_ours = cur.users_of(NodeRef::Sound(s)).iter().all(|u| matches!(cur.node_ref(u.node), NodeRef::File(f) if trees.contains(&f)));
                        if let Some(found) = sound_of(cur, st, &cur.sounds[s].id).ok().filter(|_| only_ours) {
                            if !sounds.contains(&found) {
                                sounds.push(found);
                            }
                        }
                    }
                }
            }
            let gone: Vec<usize> = trees.iter().map(|&i| cur.trees[i].source).collect();
            let left: Vec<usize> = (0..st.banks.len()).filter(|&b| st.banks[b].items.iter().any(|t| gone.contains(t))).collect();
            for b in &mut st.banks {
                b.items.retain(|t| !gone.contains(t));
            }
            st.trash.extend(gone.iter().copied());
            st.renumber_touched(&[], &left);
            for &(held, bank, slot) in &sounds {
                st.slots[bank][slot as usize] = None;
                if *dependents && !held.copy && held.sound < src.sounds.len() && !st.freed.contains(&held.sound) {
                    st.freed.push(held.sound);
                }
            }
            let what = match chosen {
                (1, 0) => format!("\"{}\"", cur.trees[trees[0]].name),
                (0, 1) => format!("\"{}\"", sound_label(pool, st, sounds[0].0.sound)),
                (t, 0) => format!("{t} items"),
                (0, s) => format!("{s} sounds"),
                (t, s) => format!("{} items", t + s),
            };
            let extra = sounds.len() - chosen.1;
            match (*dependents, extra) {
                (true, 0) => format!("Delete {what} and the samples only {} used", if chosen.0 + chosen.1 == 1 { "it" } else { "they" }),
                (true, n) => format!("Delete {what} with {n} sound(s) and the samples only {} used", if chosen.0 + chosen.1 == 1 { "it" } else { "they" }),
                _ => format!("Delete {what}"),
            }
        }
        Command::Cleanup { unlinked, unassigned } => {
            if *unlinked || *unassigned {
                import::check_pruning(pool)?;
            }
            if (*unlinked || *unassigned) && src.has_encrypted() {
                return Err("This set holds encrypted MG content. What encrypted sounds use can't be read, so removing samples that look unused could break them: sample cleanup is off for this set".into());
            }
            st.cleanup.unlinked = *unlinked;
            st.cleanup.unassigned = *unassigned;
            if *unlinked || *unassigned { "Clean up unused samples".to_string() } else { "No sample cleanup".to_string() }
        }
        Command::Repair { check_values, sample_addresses } => {
            st.cleanup.check_values = *check_values;
            st.cleanup.sample_addresses = *sample_addresses;
            if *check_values || *sample_addresses { "Repair the set".to_string() } else { "No repairs".to_string() }
        }
        Command::Import { set, items, bank, index, slot } => {
            if *set > pool.donors.len() {
                return Err("The set these items come from is not open".into());
            }
            let from = if *set == 0 { cur } else { pool.set(*set) };
            if *set != 0 {
                import::check_donor(from, items)?;
            }
            let (mut trees, mut sounds) = (Vec::new(), Vec::new());
            for id in items {
                match from.parse_id(id) {
                    Some(NodeRef::File(i)) if !trees.contains(&i) => trees.push(i),
                    Some(NodeRef::Sound(i)) if !sounds.contains(&i) => sounds.push(i),
                    Some(NodeRef::File(_) | NodeRef::Sound(_)) => {}
                    _ => return Err(format!("{id} cannot be copied: only styles, keyboard sets, pads, sounds and drum kits can")),
                }
            }
            match (trees.is_empty(), sounds.is_empty()) {
                (false, true) => import_trees(pool, cur, st, *set, &trees, bank, *index)?,
                (true, false) => import_sounds(pool, cur, st, *set, &sounds, bank, *slot)?,
                (true, true) => return Err("Nothing to copy".into()),
                (false, false) => return Err("Copy sounds and files separately".into()),
            }
        }
    };
    Ok(label)
}

// ---------------------------------------------------------------- the set as edited

/// The set as it would be after writing `st`: items in their new places, references repointed,
/// imported items and the samples they bring included.
pub fn derive(pool: &Pool<'_>, st: &EditState) -> SetIndex {
    let src = pool.src;
    let model = src.model;
    let banks = model.sound_banks();
    let mut files = src.files.clone();
    let own_addresses = st.address_map(src);
    let mut donor_addresses: HashMap<usize, HashMap<(usize, u8), (usize, u8)>> = HashMap::new();

    let mut trees = Vec::with_capacity(st.places.len());
    for bank in st.banks.iter().filter(|b| !b.deleted) {
        for (pos, &t) in bank.items.iter().enumerate() {
            let (set, home) = pool.tree_home(st, t);
            let donor = pool.set(set);
            let mut item = donor.trees[home].clone();
            let place = &st.places[t];
            item.source = t;
            item.folder = place.folder.clone();
            item.stem = place.stem.clone();
            item.name = percent_decode(&place.stem);
            item.bank = percent_decode(place.folder.split_once('/').map_or("", |(_, b)| b));
            item.order = pos as u32 + 1;
            let rel = format!("{}/{}{}", item.folder, item.stem, item.ext);
            match t.checked_sub(src.trees.len()) {
                None => files[item.file].rel = rel,
                Some(k) => {
                    let sig = &donor.files[item.file];
                    files.push(FileSig { rel, size: sig.size, mtime: sig.mtime });
                    item.file = files.len() - 1;
                    item.origin = format!("+{k}/{}", item.origin);
                }
            }
            let addresses = if set == 0 { &own_addresses } else { donor_addresses.entry(set).or_insert_with(|| pool.donor_addresses(st, set)) };
            if !addresses.is_empty() {
                for program in item.scan.parts.iter_mut().flat_map(|p| p.programs.iter_mut()) {
                    let Some(b) = model.bank_from_midi(program[0], program[1]) else { continue };
                    if let Some(&(nb, ns)) = addresses.get(&(b, program[2])) {
                        *program = [banks[nb].msb, banks[nb].lsb, ns];
                    }
                }
            }
            trees.push(item);
        }
    }

    // the sample tables: what cleanup removes, what imported sounds bring
    let layout = import::layout(pool, st);
    let merge = &layout.merge;
    let mut kmp = Arc::clone(&src.kmp);
    let mut pcm_files = Arc::clone(&src.pcm_files);
    let mut pcm_by_id = Arc::clone(&src.pcm_by_id);
    let mut kmp_file = src.kmp_file;
    if !layout.is_noop() {
        let (k, p) = import::view(&layout, pool, &mut kmp_file, &mut files);
        pcm_by_id = Arc::new(import::pcm_lookup_for_samples(&p, &k.samples));
        (kmp, pcm_files) = (Arc::new(k), Arc::new(p));
    }
    // a sound's multisamples and drum samples, by their new numbers
    let renumber = |scan: &mut crate::scan::SoundScan| {
        if !layout.identity {
            scan.multisamples = scan.multisamples.iter().filter_map(|&j| layout.multisample(src, j)).collect();
            scan.drum_samples = scan.drum_samples.iter().filter_map(|&d| layout.drum_sample(src, d)).collect();
        }
    };
    // a drum kit layer that named a drum sample its set did not have finds it if this set has it
    let mut drum_by_id: Option<HashMap<[u8; 8], u32>> = None;
    let mut resolve_missing = |scan: &mut crate::scan::SoundScan, kmp: &crate::scan::KmpScan| {
        if scan.missing_drum_samples.is_empty() {
            return;
        }
        let ids = drum_by_id.get_or_insert_with(|| kmp.drum_samples.iter().enumerate().map(|(i, d)| (d.id, i as u32)).collect());
        let found: Vec<u32> = scan.missing_drum_samples.iter().filter_map(|id| ids.get(id).copied()).collect();
        if !found.is_empty() {
            scan.missing_drum_samples.retain(|id| !ids.contains_key(id));
            scan.drum_samples.extend(found);
            scan.drum_samples.sort_unstable();
            scan.drum_samples.dedup();
        }
    };

    // which file holds each bank, for display; a bank that gets its first sound gets a file
    let mut bank_file: HashMap<usize, usize> = HashMap::new();
    for s in &src.sounds {
        if let Some(b) = s.bank {
            bank_file.entry(b).or_insert(s.file);
        }
    }
    let mut sounds: Vec<SoundItem> = Vec::with_capacity(src.sounds.len() + st.foreign.len());
    for (b, slots) in st.slots.iter().enumerate() {
        for (s, slot) in slots.iter().enumerate() {
            let Some(Slot { sound: i, copy }) = *slot else { continue };
            let (set, home) = pool.sound_home(st, i);
            let mut item = pool.set(set).sounds[home].clone();
            if let Some(k) = i.checked_sub(src.sounds.len()) {
                item.id = format!("sound:+{k}");
                item.scan.multisamples = item.scan.multisamples.iter().filter_map(|&j| merge.ms_map.get(&(set, j)).and_then(|&pre| layout.multisample(src, pre))).collect();
                item.scan.drum_samples = item.scan.drum_samples.iter().filter_map(|&d| merge.drum_map.get(&(set, d)).and_then(|&pre| layout.drum_sample(src, pre))).collect();
                item.scan.multisamples.sort_unstable();
                item.scan.drum_samples.sort_unstable();
            } else {
                renumber(&mut item.scan);
            }
            if copy {
                item.id = format!("{}+{}/{s}", item.id, banks[b].name);
            }
            if !layout.is_noop() {
                resolve_missing(&mut item.scan, &kmp);
            }
            item.source = i;
            item.bank = Some(b);
            item.bank_name = banks[b].name.to_string();
            item.file = *bank_file.entry(b).or_insert_with(|| {
                files.push(FileSig { rel: format!("SOUND/{}.PCG", banks[b].name), size: 0, mtime: 0 });
                files.len() - 1
            });
            item.scan.slot = Some(s as u8);
            item.scan.bank_code = Some(banks[b].code);
            sounds.push(item);
        }
    }
    // entries the organiser does not manage (duplicate slots, files that are not a model bank)
    sounds.extend(src.sounds.iter().filter(|s| s.shadowed || s.bank.is_none() || s.scan.slot.is_none()).cloned().map(|mut s| {
        renumber(&mut s.scan);
        s
    }));
    // a repair that reseals check values leaves none wrong
    let mut korf = src.korf.clone();
    if st.cleanup.check_values {
        korf.iter_mut().for_each(|(_, info)| info.bad_checks.clear());
    }

    let mut index = SetIndex {
        root: src.root.clone(),
        model,
        files,
        trees,
        sounds,
        kmp,
        kmp_file,
        pcm_files,
        songs: src.songs.clone(),
        unreadable: src.unreadable.clone(),
        korf,
        top_folders: src.top_folders.clone(),
        bank_folders: st.banks.iter().filter(|b| !b.deleted && editable(b.kind, &b.folder)).map(|b| (b.kind, b.folder.clone())).collect(),
        pcm_by_id,
        sound_by_slot: HashMap::new(),
        tree_by_rel: HashMap::new(),
        tree_by_origin: HashMap::new(),
        uses: Vec::new(),
        used_by: Vec::new(),
        empty_refs: Vec::new(),
        memory: src.memory,
        own_stamp: None,
        problems: Vec::new(),
    };
    index.finish();
    index
}

/// What changed between two states, in words.
pub fn diff(pool: &Pool<'_>, a: &EditState, b: &EditState) -> Vec<Change> {
    let src = pool.src;
    let mut out = Vec::new();
    for t in 0..b.places.len() {
        let pb = &b.places[t];
        let nb = percent_decode(&pb.stem);
        let (set, item) = (pool.tree_home(b, t).0, pool.tree(b, t));
        if b.trash.contains(&t) {
            if let Some(pa) = a.places.get(t).filter(|_| !a.trash.contains(&t)) {
                out.push(Change { kind: "delete", text: format!("{} \"{}\" deleted from {}", kind_name(item.kind), percent_decode(&pa.stem), bank_label(&pa.folder)) });
            }
            continue;
        }
        let Some(pa) = a.places.get(t) else {
            let named = if nb != item.name { format!(", named \"{nb}\"") } else { String::new() };
            out.push(if set == 0 {
                Change { kind: "copy", text: format!("{} \"{}\": copy in {}{named}", kind_name(item.kind), item.name, bank_label(&pb.folder)) }
            } else {
                Change { kind: "import", text: format!("{} \"{}\" from {} → {}{named}", kind_name(item.kind), item.name, set_name(pool.set(set)), bank_label(&pb.folder)) }
            });
            continue;
        };
        let na = percent_decode(&pa.stem);
        let bank_renamed = a.banks.iter().zip(&b.banks).any(|(x, y)| x.folder == pa.folder && y.folder == pb.folder && x.items.contains(&t) && y.items.contains(&t));
        if pa.folder != pb.folder && !bank_renamed {
            out.push(Change { kind: "move", text: format!("{} \"{na}\": {} → {}{}", kind_name(item.kind), bank_label(&pa.folder), bank_label(&pb.folder), if na != nb { format!(", renamed \"{nb}\"") } else { String::new() }) });
        } else if pa.stem != pb.stem {
            out.push(Change { kind: "rename", text: format!("{} in {}: \"{na}\" → \"{nb}\"", kind_name(item.kind), bank_label(&pb.folder)) });
        }
    }
    for (i, bb) in b.banks.iter().enumerate() {
        let kind = kind_name(bb.kind);
        match a.banks.get(i) {
            None if bb.deleted => {}
            None => out.push(Change { kind: "bank", text: format!("New {} bank \"{}\"", kind.to_lowercase(), bank_label(&bb.folder)) }),
            Some(ba) => {
                if ba.deleted != bb.deleted {
                    let what = if bb.deleted { "deleted" } else { "restored" };
                    out.push(Change { kind: "bank", text: format!("{kind} bank \"{}\" {what}", bank_label(&ba.folder)) });
                } else if ba.folder != bb.folder {
                    out.push(Change { kind: "bank", text: format!("{kind} bank \"{}\" renamed \"{}\"", bank_label(&ba.folder), bank_label(&bb.folder)) });
                }
                if ba.items != bb.items && !bb.deleted {
                    out.push(Change { kind: "order", text: format!("{kind} bank {}: new order ({} items)", bank_label(&bb.folder), bb.items.len()) });
                }
            }
        }
    }
    let (la, lb) = (a.locations(), b.locations());
    let mut sounds: Vec<&usize> = lb.keys().filter(|i| la.get(i) != lb.get(i)).collect();
    sounds.sort();
    let place = |l: &(usize, u8)| slot_label(src, l.0, l.1);
    for &i in sounds {
        let (was, now) = (la.get(&i).cloned().unwrap_or_default(), &lb[&i]);
        let name = sound_label(pool, b, i);
        let from_set = pool.sound_home(b, i).0;
        for copy in [false, true] {
            let gone: Vec<_> = was.iter().filter(|l| l.2 == copy && !now.contains(l)).collect();
            let new: Vec<_> = now.iter().filter(|l| l.2 == copy && !was.contains(l)).collect();
            for (k, to) in new.iter().enumerate() {
                let to = place(&(to.0, to.1));
                out.push(match (gone.get(k), copy) {
                    (Some(from), false) => Change { kind: "sound", text: format!("\"{name}\": {} → {to}", place(&(from.0, from.1))) },
                    (Some(from), true) => Change { kind: "copy", text: format!("\"{name}\": copy moved {} → {to}", place(&(from.0, from.1))) },
                    (None, false) if from_set > 0 => Change { kind: "import", text: format!("\"{name}\" from {} → {to}", set_name(pool.set(from_set))) },
                    (None, _) => Change { kind: "copy", text: format!("\"{name}\": copy at {to}") },
                });
            }
        }
    }
    let mut deleted: Vec<&usize> = la.keys().filter(|i| !lb.contains_key(i)).collect();
    deleted.sort();
    for &i in deleted {
        let from: Vec<String> = la[&i].iter().map(|l| place(&(l.0, l.1))).collect();
        let with = if b.freed.contains(&i) && !a.freed.contains(&i) { ", with the samples only it used" } else { "" };
        out.push(Change { kind: "delete", text: format!("\"{}\" deleted from {}{with}", sound_label(pool, a, i), from.join(", ")) });
    }
    let (ma, mb) = (a.address_map(src), b.address_map(src));
    let mut moved: Vec<_> = mb.iter().filter(|(k, v)| ma.get(k) != Some(v)).collect();
    moved.sort();
    for (old, new) in moved {
        let sound = src.sound_by_slot[old];
        let users = src.users_of(NodeRef::Sound(sound));
        if !users.is_empty() {
            let parts: usize = users.iter().map(|e| e.via.len()).sum();
            out.push(Change { kind: "repoint", text: format!("{} file(s), {parts} part(s) that select \"{}\" are repointed: {} → {}", users.len(), src.sounds[sound].scan.name.trim(), place(old), place(new)) });
        }
    }
    // what the imported sounds bring, and what they found already here
    let (ya, yb) = (import::layout(pool, a), import::layout(pool, b));
    if (ya.removed(src), ya.dead_audio.len()) != (yb.removed(src), yb.dead_audio.len()) {
        let (ms, ds, smp) = yb.removed(src);
        let (size, preload) = import::freed_memory(src, &yb);
        let mut text = format!("Removed: {ms} multisample(s), {ds} drum sample(s), {smp} sample(s)");
        if yb.orphan_audio > 0 {
            text.push_str(&format!(", {} audio entr{} no sample names", yb.orphan_audio, if yb.orphan_audio == 1 { "y" } else { "ies" }));
        }
        text.push_str(&format!("; frees {} of sample memory and {} of preload", amount(size, true), amount(preload, true)));
        out.push(Change { kind: "cleanup", text });
    }
    if ya.address_fixes.len() != yb.address_fixes.len() {
        out.push(Change { kind: "repair", text: format!("{} sample record(s) get the PCM file and slot their audio is really in", yb.address_fixes.len()) });
    }
    if a.cleanup.check_values != b.cleanup.check_values {
        let (files, entries) = src.korf.iter().filter(|k| !k.1.bad_checks.is_empty()).fold((0, 0), |x, k| (x.0 + 1, x.1 + k.1.bad_checks.len()));
        let text = if b.cleanup.check_values { format!("{entries} wrong check value(s) in {files} file(s) are corrected") } else { "Check values are left as they are".to_string() };
        out.push(Change { kind: "repair", text });
    }
    let (xa, xb) = (ya.merge, yb.merge);
    let count = |m: &import::Merge| (m.multisamples.len(), m.drum_samples.len(), m.samples.len());
    if count(&xa) != count(&xb) || xa.reused != xb.reused {
        let bytes: u64 = xb.files.iter().flat_map(|(_, list)| list).filter_map(|&i| {
            let (set, s) = xb.samples[i];
            pool.set(set).sample_payload(s as usize)
        }).sum();
        let mut text = format!(
            "Samples to copy: {} multisample(s), {} drum sample(s), {} sample(s) ({:.1} MB) into {} new PCM file(s)",
            xb.multisamples.len(),
            xb.drum_samples.len(),
            xb.samples.len(),
            bytes as f64 / 1_048_576.0,
            xb.files.len()
        );
        if xb.reused != (0, 0, 0) {
            text.push_str(&format!("; already in this set and reused: {} multisample(s), {} drum sample(s), {} sample(s)", xb.reused.0, xb.reused.1, xb.reused.2));
        }
        out.push(Change { kind: "samples", text });
    }
    out
}

fn kind_name(kind: TreeKind) -> &'static str {
    match kind {
        TreeKind::Style => "Style",
        TreeKind::KeyboardSet => "Keyboard set",
        TreeKind::Pad => "Pad",
        TreeKind::ChordSequence => "Chord sequence",
    }
}

// ---------------------------------------------------------------- the limit guard

/// The keyboard's limits the set would break: `(what, used, max, is a byte count)`.
pub fn over_limits(index: &SetIndex) -> Vec<(&'static str, u64, u64, bool)> {
    let (m, l) = (&index.memory, index.model.limits());
    [
        ("Samples", m.samples, l.samples as u64, false),
        ("Sample size", m.sample_bytes, l.sample_bytes, true),
        ("Preload", m.preload_bytes, l.preload_bytes, true),
        ("Multisamples", m.multisamples, l.multisamples as u64, false),
        ("PCM files", m.pcm_files, l.pcm_files as u64, false),
    ]
    .into_iter()
    .filter(|x| x.1 > x.2)
    .collect()
}

fn amount(n: u64, bytes: bool) -> String {
    if bytes {
        format!("{:.1} MB", n as f64 / 1_048_576.0)
    } else {
        n.to_string()
    }
}

/// Refuse a step that takes the set over a limit (or further over one), and say what weighs most.
fn guard(pool: &Pool<'_>, before: &SetIndex, after: &SetIndex, st: &EditState) -> Result<(), String> {
    let was = [before.memory.samples, before.memory.sample_bytes, before.memory.preload_bytes, before.memory.multisamples, before.memory.pcm_files];
    let names = ["Samples", "Sample size", "Preload", "Multisamples", "PCM files"];
    let broken: Vec<String> = over_limits(after)
        .into_iter()
        .filter(|x| names.iter().position(|n| *n == x.0).is_some_and(|i| x.1 > was[i]))
        .map(|(what, used, max, bytes)| format!("{what} would be {} of {}", amount(used, bytes), amount(max, bytes)))
        .collect();
    if broken.is_empty() {
        return Ok(());
    }
    // the imported sounds that cost the most preload, which is what fills up first
    let mut seen = HashSet::new();
    let mut heavy: Vec<(u64, String)> = st
        .foreign
        .iter()
        .filter(|f| seen.insert((f.set, f.sound)))
        .map(|f| {
            let donor = pool.set(f.set);
            (donor.memory_cost(NodeRef::Sound(f.sound)).2, donor.sounds[f.sound].scan.name.trim().to_string())
        })
        .filter(|x| x.0 > 0)
        .collect();
    heavy.sort_by(|a, b| b.cmp(a));
    let hint = if heavy.is_empty() {
        String::new()
    } else {
        let top: Vec<String> = heavy.iter().take(3).map(|(n, name)| format!("\"{name}\" ({} preload)", amount(*n, true))).collect();
        format!(" The imported sounds that need the most: {}. Leave some out, or free memory first.", top.join(", "))
    };
    Err(format!("This would go over the keyboard's limits: {}.{hint}", broken.join("; ")))
}

// ---------------------------------------------------------------- workspace: history and plan

struct Step {
    label: String,
    /// The command as it was given, so the work can be saved and done again later.
    command: Command,
    before: EditState,
    after: EditState,
}

#[derive(Debug, Clone, Serialize)]
pub struct History {
    pub undo: Option<String>,
    pub redo: Option<String>,
    pub dirty: bool,
    pub steps: usize,
}

/// An open set with its pending edits.
pub struct Workspace {
    /// The set as it is on disk. Never changes.
    pub source: Arc<SetIndex>,
    /// The set as it would be written.
    pub current: Arc<SetIndex>,
    /// Other sets items were imported from, as they are on disk. Set number = position + 1.
    donors: Vec<Arc<SetIndex>>,
    comparisons: import::Comparisons,
    initial: EditState,
    state: EditState,
    undo: Vec<Step>,
    redo: Vec<Step>,
}

impl Workspace {
    pub fn new(source: SetIndex) -> Self {
        let source = Arc::new(source);
        let initial = EditState::from_source(&source);
        Workspace { current: Arc::clone(&source), source, donors: Vec::new(), comparisons: Default::default(), state: initial.clone(), initial, undo: Vec::new(), redo: Vec::new() }
    }

    pub fn state(&self) -> &EditState {
        &self.state
    }

    pub fn initial(&self) -> &EditState {
        &self.initial
    }

    pub fn pool(&self) -> Pool<'_> {
        Pool { src: &self.source, donors: &self.donors, comparisons: &self.comparisons }
    }

    /// Make another set (as it is on disk) available to import from. Returns its set number for
    /// [`Command::Import`].
    pub fn add_donor(&mut self, donor: Arc<SetIndex>) -> Result<usize, String> {
        if donor.model.name() != self.source.model.name() {
            return Err(format!("{} is a {} set; importing into a {} set arrives with conversion", set_name(&donor), donor.model.name(), self.source.model.name()));
        }
        if let Some(i) = self.donors.iter().position(|d| Arc::ptr_eq(d, &donor)) {
            return Ok(i + 1);
        }
        self.donors.push(donor);
        Ok(self.donors.len())
    }

    /// The next state and the set it gives, or why the command is refused.
    fn attempt(&self, cmd: &Command) -> Result<(String, EditState, SetIndex), String> {
        let pool = self.pool();
        let mut next = self.state.clone();
        let label = apply(cmd, &pool, &self.current, &mut next)?;
        let layout = import::layout(&pool, &next);
        if let Some(e) = layout.merge.errors.first() {
            return Err(e.clone());
        }
        if !layout.is_noop() {
            // the older sample map is read, never written: no command may change its tables
            let m = &layout.merge;
            let sets = m.samples.iter().chain(&m.multisamples).chain(&m.drum_samples).map(|x| pool.set(x.0));
            if let Some(set) = std::iter::once(pool.src).chain(sets).find(|s| s.kmp.older_format) {
                return Err(older_format_message(set));
            }
        }
        let after = derive(&pool, &next);
        guard(&pool, &self.current, &after, &next)?;
        Ok((label, next, after))
    }

    /// Validate a command and say what it would change, without doing it.
    pub fn preview(&self, cmd: &Command) -> Result<Preview, String> {
        let (label, next, _) = self.attempt(cmd)?;
        Ok(Preview { label, changes: diff(&self.pool(), &self.state, &next) })
    }

    /// Validate and do a command. The step can be undone.
    pub fn apply(&mut self, cmd: &Command) -> Result<Preview, String> {
        let (label, next, after) = self.attempt(cmd)?;
        if next == self.state {
            return Err("That changes nothing".into());
        }
        let changes = diff(&self.pool(), &self.state, &next);
        self.undo.push(Step { label: label.clone(), command: cmd.clone(), before: std::mem::replace(&mut self.state, next.clone()), after: next });
        self.redo.clear();
        self.current = if self.is_dirty() { Arc::new(after) } else { Arc::clone(&self.source) };
        Ok(Preview { label, changes })
    }

    pub fn undo(&mut self) -> Option<String> {
        let step = self.undo.pop()?;
        self.state = step.before.clone();
        let label = step.label.clone();
        self.redo.push(step);
        self.refresh();
        Some(label)
    }

    pub fn redo(&mut self) -> Option<String> {
        let step = self.redo.pop()?;
        self.state = step.after.clone();
        let label = step.label.clone();
        self.undo.push(step);
        self.refresh();
        Some(label)
    }

    pub fn history(&self) -> History {
        History {
            undo: self.undo.last().map(|s| s.label.clone()),
            redo: self.redo.last().map(|s| s.label.clone()),
            dirty: self.is_dirty(),
            steps: self.undo.len(),
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.state != self.initial
    }

    /// The commands done so far (not the undone ones), in order.
    pub fn commands(&self) -> Vec<Command> {
        self.undo.iter().map(|s| s.command.clone()).collect()
    }

    /// The sets items were copied from, in the order their numbers were given out.
    pub fn donors(&self) -> &[Arc<SetIndex>] {
        &self.donors
    }

    /// Every pending change against the set on disk.
    pub fn changes(&self) -> Vec<Change> {
        diff(&self.pool(), &self.initial, &self.state)
    }

    fn refresh(&mut self) {
        self.current = if self.is_dirty() { Arc::new(derive(&self.pool(), &self.state)) } else { Arc::clone(&self.source) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_prefixes_are_recognised_not_stacked() {
        for (name, bare) in [
            ("024 Bolero", "Bolero"),
            ("01- Tango", "Tango"),
            ("02.Oud_Solo", "Oud_Solo"),
            ("003 6/8 Slow 2", "6/8 Slow 2"),
            ("7 - Seven", "Seven"),
            ("6/8 Irish Country", "6/8 Irish Country"),
            ("80s Disco", "80s Disco"),
            ("2017,LIVE", "2017,LIVE"),
            ("12345 long number", "12345 long number"),
            ("007", "007"),
            ("007 ", "007 "),
            ("Plain", "Plain"),
        ] {
            assert_eq!(strip_number(name), bare, "{name}");
        }
        let n = Numbering { width: 3, separator: Separator::Space };
        assert_eq!(format!("{}{}", n.prefix(4), strip_number("024 Bolero")), "004 Bolero");
        assert_eq!(Numbering { width: 2, separator: Separator::Dash }.prefix(7), "07- ");
        assert_eq!(Numbering { width: 2, separator: Separator::Dot }.prefix(12), "12.");
    }

    #[test]
    fn numbered_banks_are_recognised() {
        let n = |names: &[&str]| detect_numbering(names);
        assert_eq!(n(&["001 Hip hop", "002 Pop", "003 6/8 Slow 2", "010 Waltz", "012 Rumba"]), Some(Numbering { width: 3, separator: Separator::Space }));
        assert_eq!(n(&["01- Tango", "02- Swing"]), Some(Numbering { width: 2, separator: Separator::Dash }));
        assert_eq!(n(&["01.A", "02.B"]), Some(Numbering { width: 2, separator: Separator::Dot }));
        assert_eq!(n(&["001 A", "Plain"]), None);
        assert_eq!(n(&["002 B", "001 A"]), Some(Numbering { width: 3, separator: Separator::Space }), "out of order is still numbered");
        assert_eq!(n(&["001 A", "002 B", "003 C", "004 D", "New Style"]), Some(Numbering { width: 3, separator: Separator::Space }), "one stray name does not matter");
        assert_eq!(n(&["001 A", "002 B", "New", "Other"]), None);
        assert_eq!(n(&["001 A", "02- B"]), None, "mixed forms");
        assert_eq!(n(&["001 A"]), None, "one item is not a pattern");
        assert_eq!(n(&["6/8 Slow", "80s Disco"]), None);
    }

    #[test]
    fn names_are_escaped_like_the_keyboard_does() {
        assert_eq!(percent_encode("Grand Piano Ped*"), "Grand Piano Ped%2A");
        assert_eq!(percent_encode("6/8 Irish: 100%"), "6%2F8 Irish%3A 100%25");
        assert_eq!(percent_decode(&percent_encode(r#"a\b/c:d*e?f"g<h>i|j%k"#)), r#"a\b/c:d*e?f"g<h>i|j%k"#);
        assert_eq!(percent_encode("Plain & simple + more"), "Plain & simple + more");
    }

    #[test]
    fn names_are_checked() {
        assert!(check_name("Good name").is_ok());
        assert!(check_name("").is_err());
        assert!(check_name(" lead").is_err());
        assert!(check_name("trail.").is_err());
        assert!(check_name(&"x".repeat(MAX_NAME)).is_ok());
        assert!(check_name(&"x".repeat(MAX_NAME + 1)).is_err());
        assert_eq!(truncate_chars("abcdef", 3), "abc");
        assert_eq!(truncate_chars("ab cdef", 3), "ab");
    }
}

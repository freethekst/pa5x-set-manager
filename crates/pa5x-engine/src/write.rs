//! Save As New Set: turn a workspace's pending edits into a new set folder.
//!
//! Rules (see `kst/APP_BRIEF.md` §6 and `kst/PA5X_CONVENTIONS.md` §5):
//! - the source set is only ever read;
//! - a file no edit touches is copied byte for byte;
//! - a touched file changes only where it must: a repointed style has three bytes patched per
//!   sound selection (bank select and program are single data bytes, so nothing shifts), a sound
//!   bank gets new directory entries for the sounds that moved, a bank's `metadir.json` is
//!   rewritten when its order or a name in it changed;
//! - the write is atomic, like the keyboard's own save: everything goes into a temporary folder
//!   next to the destination, which is renamed only after verification;
//! - the staged result is opened again and compared with what the plan promised.

use crate::edit::{editable, kind_top, set_name, Change, EditState, Pool, Workspace};
use crate::import;
use crate::index::{open_set, percent_decode, OpenOptions, SetIndex};
use crate::problems::Severity;
use crate::scan::{classify, FileClass, TreeKind};
use crate::view::Meter;
use pa5x_format::korf::{tag, Entry, KorfFile};
use pa5x_format::model::KeyboardModel;
use pa5x_format::{bank, midi, tree};
use rayon::prelude::*;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// One file of the output set.
pub enum Task {
    /// Copy a file unchanged (possibly under a new name) from the source set (`set` 0) or from
    /// a set items were imported from.
    Copy { set: usize, from: String, to: String },
    /// Write new contents; `from` is the source file they were made from, if any.
    Write { from: Option<String>, to: String, bytes: Vec<u8> },
    /// `RAM.KMP` with the imported records appended. Built while the set is written.
    Kmp { from: Option<String>, to: String },
    /// A new PCM file holding imported audio (appended samples, by slot). Built while the set
    /// is written, so a plan never reads audio.
    Pcm { to: String, number: u32, samples: Vec<usize> },
    /// A PCM file of the source set without the audio cleanup removes.
    PcmPrune { to: String },
    /// A KORF file rebuilt as it is, to correct its check values.
    Reseal { to: String },
}

impl Task {
    pub fn to(&self) -> &str {
        match self {
            Task::Copy { to, .. } | Task::Write { to, .. } | Task::Kmp { to, .. } | Task::Pcm { to, .. } | Task::PcmPrune { to } | Task::Reseal { to } => to,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub changes: Vec<Change>,
    pub warnings: Vec<String>,
    /// Problems that stop the write.
    pub errors: Vec<String>,
    pub memory_before: Vec<Meter>,
    pub memory_after: Vec<Meter>,
    pub files_total: usize,
    pub files_copied: usize,
    pub files_renamed: usize,
    /// Files copied in from other sets.
    pub files_imported: usize,
    /// Files whose contents change or that are new, by their path in the new set.
    pub files_rewritten: Vec<String>,
    /// How the new set is meant to be loaded.
    pub load_note: String,
}

#[derive(Debug, Clone, Default)]
pub struct SaveOptions {
    /// Write only files whose path in the new set starts with one of these (for small test sets
    /// loaded bank by bank). `None` = the complete set.
    pub only: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SaveReport {
    pub dest: String,
    pub files_copied: usize,
    pub files_rewritten: usize,
    pub bytes: u64,
    pub write_ms: f64,
    pub verify_ms: f64,
}

const LOAD_NOTE: &str = "This is a complete set, meant for Load All. Loading a set that contains a PCM folder replaces all User Samples on the keyboard.";
const LOAD_NOTE_SAMPLES: &str = " This set has new samples: they are only in the keyboard after a Load All of this set (keep your own backup to go back).";

// ---------------------------------------------------------------- touched files

/// Patch every sound selection in a tree file that points at a moved sound. Only the bank select
/// and program data bytes change; the result has the same length as the input.
pub fn repoint_tree(bytes: &[u8], addresses: &HashMap<(usize, u8), (usize, u8)>, model: &dyn KeyboardModel) -> Result<(Vec<u8>, usize), String> {
    let root = tree::parse(bytes).map_err(|e| e.to_string())?;
    let banks = model.sound_banks();
    // offset → value; selections we leave alone are recorded too, so a bank select shared by two
    // program changes can never be changed for one and silently drag the other along
    let mut wanted: HashMap<usize, u8> = HashMap::new();
    let mut changed = 0;
    let mut clash = false;
    root.walk(&mut |_, node| {
        let Some(data) = node.data().filter(|_| node.name().to_ascii_lowercase().ends_with(".mid")) else { return };
        let base = data.as_ptr() as usize - bytes.as_ptr() as usize;
        for p in midi::scan(data).programs {
            let (Some(msb), Some(lsb), Some(msb_at), Some(lsb_at)) = (p.msb, p.lsb, p.msb_at, p.lsb_at) else { continue };
            let mut target = (msb, lsb, p.program);
            if let Some(&(nb, ns)) = model.bank_from_midi(msb, lsb).and_then(|b| addresses.get(&(b, p.program))) {
                target = (banks[nb].msb, banks[nb].lsb, ns);
                changed += 1;
            }
            for (at, value) in [(msb_at, target.0), (lsb_at, target.1), (p.program_at, target.2)] {
                clash |= wanted.insert(base + at, value).is_some_and(|old| old != value);
            }
        }
    });
    if clash {
        return Err("two sound selections share one bank select and need different banks".into());
    }
    let mut out = bytes.to_vec();
    for (at, value) in wanted {
        out[at] = value;
    }
    Ok((out, changed))
}

/// A `metadir.json` in the keyboard's own layout: `list` is `files` (items are `file`) or
/// `subdirs` (items are `dir`). Extra keys of an entry (an icon) are carried over from the
/// metadir it was listed in before.
fn metadir_json(list: &str, key: &str, items: &[(String, Option<String>)]) -> Vec<u8> {
    let mut out = format!("{{\n  \"{list}\":\n  [\n");
    for (i, (name, extra)) in items.iter().enumerate() {
        let name = serde_json::to_string(name).expect("a string serialises");
        let comma = if i + 1 < items.len() { "," } else { "" };
        out.push_str(&format!("    {{ \"{key}\":{name}{} }}{comma}\n", extra.as_deref().unwrap_or("")));
    }
    out.push_str("  ]\n}\n");
    out.into_bytes()
}

/// The entries of a `metadir.json` list in order: name, and its extra keys ready to append
/// after the name.
fn metadir_entries(bytes: &[u8], list: &str, key: &str) -> Vec<(String, Option<String>)> {
    let mut out = Vec::new();
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(bytes) else { return out };
    for entry in v.get(list).and_then(|f| f.as_array()).into_iter().flatten() {
        let (Some(name), Some(map)) = (entry.get(key).and_then(|f| f.as_str()), entry.as_object()) else { continue };
        let extra: String = map.iter().filter(|(k, _)| *k != key).map(|(k, v)| format!(", {}:{v}", serde_json::to_string(k).expect("key"))).collect();
        out.push((name.to_string(), (!extra.is_empty()).then_some(extra)));
    }
    out
}

fn place_entry(entry: &mut Entry<'_>, bank_name: &str, code: u8, slot: u8) -> Result<(), String> {
    bank::place_sound(entry, bank_name, slot).map_err(|e| e.to_string())?;
    // some sets keep a copy of the address at the end of the name field: 03, type, bank, slot
    if let Some(name) = entry.field(tag::NAME).filter(|n| n.len() >= 28 && n[24] == 3) {
        let mut name = name.to_vec();
        name[26] = code;
        name[27] = slot;
        entry.set_field(tag::NAME, name);
    }
    Ok(())
}

/// Rebuild the sound bank files whose slots changed.
fn sound_bank_tasks(pool: &Pool<'_>, st: &EditState, initial: &EditState, handled: &mut HashSet<usize>, tasks: &mut Vec<Task>) -> Result<(), String> {
    let src = pool.src;
    let banks = src.model.sound_banks();
    let changed: Vec<usize> = (0..banks.len()).filter(|&b| st.slots[b] != initial.slots[b]).collect();
    if changed.is_empty() {
        return Ok(());
    }
    // every sound bank file of the set, and the files imported sounds come from (they are small)
    let pcg: Vec<usize> = (0..src.files.len()).filter(|&i| classify(&src.files[i].rel) == FileClass::Sounds).collect();
    let mut wanted: Vec<(usize, usize)> = pcg.iter().map(|&i| (0, i)).collect();
    for held in changed.iter().flat_map(|&b| st.slots[b].iter().flatten()) {
        let (set, home) = pool.sound_home(st, held.sound);
        let key = (set, pool.set(set).sounds[home].file);
        if !wanted.contains(&key) {
            wanted.push(key);
        }
    }
    let mut bytes: HashMap<(usize, usize), Vec<u8>> = HashMap::new();
    for &(set, i) in &wanted {
        let path = pool.set(set).root.join(&pool.set(set).files[i].rel);
        bytes.insert((set, i), std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?);
    }
    let parsed: HashMap<(usize, usize), KorfFile<'_>> =
        bytes.iter().map(|(&k, b)| KorfFile::parse(b).map(|f| (k, f)).map_err(|e| format!("{}: {e}", pool.set(k.0).files[k.1].rel))).collect::<Result<_, _>>()?;
    let file_of_bank = |b: usize| pcg.iter().copied().find(|&i| file_stem(&src.files[i].rel).eq_ignore_ascii_case(banks[b].name));
    let entry_of = |sound: usize| -> Result<Entry<'_>, String> {
        let (set, home) = pool.sound_home(st, sound);
        let s = &pool.set(set).sounds[home];
        parsed.get(&(set, s.file)).and_then(|k| k.entries.get(s.entry as usize)).cloned().ok_or_else(|| format!("sound \"{}\" has no entry in its bank file", s.scan.name))
    };

    for b in changed {
        let home = file_of_bank(b);
        let mut remaining: BTreeMap<u8, crate::edit::Slot> = st.slots[b].iter().enumerate().filter_map(|(s, x)| x.map(|i| (s as u8, i))).collect();
        let mut entries: Vec<Entry<'_>> = Vec::new();
        // entries that stay keep their place in the file; unmanaged ones are left exactly as they are
        if let Some(file) = home {
            for (e, original) in parsed[&(0, file)].entries.iter().enumerate() {
                let Some(sound) = src.sounds.iter().position(|s| s.file == file && s.entry as usize == e) else { continue };
                let s = &src.sounds[sound];
                if s.shadowed || s.scan.slot.is_none() || s.bank.is_none() {
                    entries.push(original.clone());
                    continue;
                }
                // the sound itself (not a copy of it) keeps this entry's place if it is still in the bank
                let own = s.scan.slot.expect("checked");
                let slot = remaining.iter().find(|(_, x)| x.sound == sound && !x.copy).map(|(&s, _)| s);
                if let Some(slot) = slot {
                    remaining.remove(&slot);
                    let mut entry = original.clone();
                    if slot != own {
                        place_entry(&mut entry, banks[b].name, banks[b].code, slot)?;
                    }
                    entries.push(entry);
                }
            }
        }
        // arrivals (moved in, copied, imported) follow, in slot order
        for (slot, held) in remaining {
            let mut entry = entry_of(held.sound)?;
            place_entry(&mut entry, banks[b].name, banks[b].code, slot)?;
            entries.push(entry);
        }
        if let Some(file) = home {
            handled.insert(file);
        }
        if entries.is_empty() {
            continue; // an empty bank has no file
        }
        let template = home.map(|i| (0, i)).or(wanted.first().copied()).map(|k| &parsed[&k]).ok_or("there is no sound bank file to model a new bank on")?;
        let file = KorfFile {
            header_id: template.header_id,
            header_payload: template.header_payload.clone(),
            dir_chunk_id: template.dir_chunk_id,
            entries,
            kbeg_present: template.kbeg_present,
        };
        let to = home.map_or_else(|| format!("SOUND/{}.PCG", banks[b].name), |i| src.files[i].rel.clone());
        tasks.push(Task::Write { from: home.map(|i| src.files[i].rel.clone()), to, bytes: file.build().map_err(|e| e.to_string())? });
    }
    Ok(())
}

fn file_stem(rel: &str) -> &str {
    let file = rel.rsplit('/').next().unwrap_or(rel);
    file.rsplit_once('.').map_or(file, |(s, _)| s)
}

/// Every file of the new set and where it comes from.
pub fn tasks(ws: &Workspace) -> Result<Vec<Task>, String> {
    let pool = ws.pool();
    let (src, st, initial) = (pool.src, ws.state(), ws.initial());
    let mut handled: HashSet<usize> = HashSet::new();
    let mut tasks: Vec<Task> = Vec::new();

    // styles, keyboard sets, pads: new place, and patched where they select a sound that is
    // at another address in the new set
    let mut addresses: HashMap<usize, HashMap<(usize, u8), (usize, u8)>> = HashMap::new();
    addresses.insert(0, st.address_map(src));
    for extra in &st.extras {
        addresses.entry(extra.set).or_insert_with(|| pool.donor_addresses(st, extra.set));
    }
    let made: Vec<Result<Option<Task>, String>> = (0..st.places.len())
        .into_par_iter()
        .map(|t| {
            if st.trash.contains(&t) {
                return Ok(None); // deleted
            }
            let (set, home) = pool.tree_home(st, t);
            let donor = pool.set(set);
            let item = &donor.trees[home];
            let from = donor.files[item.file].rel.clone();
            let to = format!("{}/{}{}", st.places[t].folder, st.places[t].stem, item.ext);
            let map = &addresses[&set];
            let selects_moved = item.scan.parts.iter().flat_map(|p| &p.programs).any(|&[m, l, pc]| src.model.bank_from_midi(m, l).is_some_and(|b| map.contains_key(&(b, pc))));
            if !selects_moved {
                return Ok(Some(Task::Copy { set, from, to }));
            }
            let path = donor.root.join(&from);
            let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let (bytes, _) = repoint_tree(&bytes, map, src.model).map_err(|e| format!("{from}: {e}"))?;
            Ok(Some(Task::Write { from: (set == 0).then_some(from), to, bytes }))
        })
        .collect();
    for (t, task) in made.into_iter().enumerate() {
        if t < src.trees.len() {
            handled.insert(src.trees[t].file);
        }
        tasks.extend(task?);
    }

    // metadir.json of every bank whose folder, order or names changed
    let by_rel: HashMap<&str, usize> = src.files.iter().enumerate().map(|(i, f)| (f.rel.as_str(), i)).collect();
    let mut extras: HashMap<(usize, String), HashMap<String, String>> = HashMap::new(); // (set, folder) → file → extra keys
    for (i, bank) in st.banks.iter().enumerate() {
        let origin_meta = bank.origin.as_ref().and_then(|o| by_rel.get(format!("{o}/metadir.json").as_str())).copied();
        if bank.deleted {
            handled.extend(origin_meta); // the order file goes with the bank
            continue;
        }
        let moved = bank.origin.as_deref() != Some(bank.folder.as_str());
        let same_items = initial.banks.get(i).is_some_and(|b| b.items == bank.items) && bank.items.iter().all(|&t| initial.places.get(t).is_some_and(|p| p.stem == st.places[t].stem));
        let to = format!("{}/metadir.json", bank.folder);
        if bank.items.is_empty() && bank.origin.is_none() {
            continue; // a new bank with nothing in it is just a folder
        }
        if same_items {
            // a renamed bank takes its order file along as it is
            if let Some(m) = origin_meta.filter(|_| moved) {
                handled.insert(m);
                tasks.push(Task::Copy { set: 0, from: src.files[m].rel.clone(), to });
            }
            continue;
        }
        // a bank without metadir.json is shown alphabetically; leave it without one while its
        // new order is still alphabetical
        let file_name = |t: usize| format!("{}{}", st.places[t].stem, pool.tree(st, t).ext).to_lowercase();
        // (a bank made here always gets one: it also carries the icons of what was put in it)
        if origin_meta.is_none() && bank.origin.is_some() && bank.items.windows(2).all(|w| file_name(w[0]) <= file_name(w[1])) {
            continue;
        }
        let mut listed = Vec::with_capacity(bank.items.len());
        for &t in &bank.items {
            let (set, home) = pool.tree_home(st, t);
            let donor = pool.set(set);
            let item = &donor.trees[home];
            let known = extras.entry((set, item.folder.clone())).or_insert_with(|| {
                let read = std::fs::read(donor.root.join(&item.folder).join("metadir.json")).ok();
                read.map(|b| metadir_entries(&b, "files", "file").into_iter().filter_map(|(name, extra)| Some((name, extra?))).collect()).unwrap_or_default()
            });
            listed.push((format!("{}{}", st.places[t].stem, item.ext), known.get(&format!("{}{}", item.stem, item.ext)).cloned()));
        }
        handled.extend(origin_meta);
        tasks.push(Task::Write { from: origin_meta.map(|m| src.files[m].rel.clone()), to, bytes: metadir_json("files", "file", &listed) });
    }

    // the list of banks of each type, when a bank was added, renamed or deleted
    for kind in [TreeKind::Style, TreeKind::KeyboardSet, TreeKind::Pad] {
        let banks: Vec<&crate::edit::Bank> = st.banks.iter().filter(|b| b.kind == kind && editable(kind, &b.folder)).collect();
        if banks.iter().all(|b| !b.deleted && b.origin.as_deref() == Some(b.folder.as_str())) {
            continue;
        }
        let top = banks.iter().find_map(|b| b.origin.as_deref().or(Some(b.folder.as_str()))?.split_once('/')).map_or(kind_top(kind), |(top, _)| top);
        let rel = format!("{top}/metadir.json");
        // no list on disk: the keyboard shows the banks alphabetically, and still will
        let Some(&m) = by_rel.get(rel.as_str()) else { continue };
        let old = std::fs::read(src.root.join(&rel)).map_err(|e| format!("{rel}: {e}"))?;
        let bank_part = |folder: &str| folder.split_once('/').map_or(folder, |(_, b)| b).to_string();
        let mut list: Vec<(String, Option<String>)> = Vec::new();
        for (name, extra) in metadir_entries(&old, "subdirs", "dir") {
            match banks.iter().find(|b| b.origin.as_deref().is_some_and(|o| bank_part(o) == name)) {
                Some(b) if b.deleted => {}
                Some(b) => list.push((bank_part(&b.folder), extra)),
                None => list.push((name, extra)),
            }
        }
        for b in banks.iter().filter(|b| !b.deleted && b.origin.is_none()) {
            list.push((bank_part(&b.folder), None));
        }
        handled.insert(m);
        tasks.push(Task::Write { from: Some(rel.clone()), to: rel, bytes: metadir_json("subdirs", "dir", &list) });
    }

    sound_bank_tasks(&pool, st, initial, &mut handled, &mut tasks)?;

    // samples the imported sounds bring: RAM.KMP grows, the audio goes into new PCM files
    // (and the other way: cleanup removes records, and audio from the PCM files that hold it)
    let layout = import::layout(&pool, st);
    if let Some(e) = layout.merge.errors.first() {
        return Err(e.clone());
    }
    if layout.touches_kmp() {
        let from = src.kmp_file.map(|f| {
            handled.insert(f);
            src.files[f].rel.clone()
        });
        tasks.push(Task::Kmp { to: from.clone().unwrap_or_else(|| "MULTISMP/RAM.KMP".into()), from });
    }
    for (number, samples) in &layout.merge.files {
        tasks.push(Task::Pcm { to: import::pcm_rel(*number), number: *number, samples: samples.clone() });
    }
    if !layout.dead_audio.is_empty() {
        for pcm in src.pcm_files.iter() {
            let dead = pcm.scan.entries.iter().filter(|e| layout.drops(e)).count();
            if dead > 0 {
                handled.insert(pcm.file);
                if dead < pcm.scan.entries.len() {
                    tasks.push(Task::PcmPrune { to: src.files[pcm.file].rel.clone() }); // a file left empty is not written
                }
            }
        }
    }
    // repair: files with a wrong check value that nothing above rewrites anyway
    if st.cleanup.check_values {
        let encrypted: HashSet<usize> = src
            .pcm_files
            .iter()
            .filter(|p| p.scan.entries.iter().any(|e| e.encrypted))
            .map(|p| p.file)
            .chain(src.sounds.iter().filter(|s| s.scan.encrypted).map(|s| s.file))
            .collect();
        for (file, info) in &src.korf {
            if !info.bad_checks.is_empty() && !encrypted.contains(file) && handled.insert(*file) {
                tasks.push(Task::Reseal { to: src.files[*file].rel.clone() });
            }
        }
    }

    // everything else is copied as it is; what else sits in a renamed bank's folder moves with it
    let renamed: Vec<(String, &str)> = st.banks.iter().filter(|b| !b.deleted).filter_map(|b| Some((format!("{}/", b.origin.as_deref().filter(|o| *o != b.folder)?), b.folder.as_str()))).collect();
    for (i, f) in src.files.iter().enumerate() {
        if !handled.contains(&i) {
            let to = renamed.iter().find_map(|(old, new)| f.rel.strip_prefix(old.as_str()).map(|rest| format!("{new}/{rest}"))).unwrap_or_else(|| f.rel.clone());
            tasks.push(Task::Copy { set: 0, from: f.rel.clone(), to });
        }
    }
    let mut seen = HashSet::new();
    for task in &tasks {
        if !seen.insert(task.to().to_lowercase()) {
            return Err(format!("two files would be written to {}", task.to()));
        }
    }
    Ok(tasks)
}

// ---------------------------------------------------------------- plan

/// Paths the global settings mention (Favorite Keyboard Sets, the startup style): they are
/// stored as keyboard paths such as `C:\STARTUP\ALL\KEYBOARDSET\USER\<bank>\<file>.ksc`.
fn settings_paths(src: &SetIndex) -> Vec<String> {
    let mut out = Vec::new();
    for f in src.files.iter().filter(|f| f.rel.to_ascii_lowercase().ends_with(".gbl")) {
        let Ok(bytes) = std::fs::read(src.root.join(&f.rel)) else { continue };
        let Ok(korf) = KorfFile::parse(&bytes) else { continue };
        for data in korf.entries.iter().filter_map(|e| e.data().ok()) {
            // 8-bit text, and UTF-16BE text folded down to its low bytes
            let wide: Vec<u8> = data.chunks_exact(2).filter(|c| c[0] == 0).map(|c| c[1]).collect();
            let wide_odd: Vec<u8> = data.get(1..).unwrap_or(&[]).chunks_exact(2).filter(|c| c[0] == 0).map(|c| c[1]).collect();
            for text in [&data[..], &wide[..], &wide_odd[..]] {
                for run in text.split(|&c| !(0x20..0x7f).contains(&c)) {
                    let s = String::from_utf8_lossy(run);
                    if let Some(at) = s.find("\\STARTUP\\") {
                        out.push(s[at..].to_string());
                    }
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

fn keyboard_path(folder: &str, file: &str) -> String {
    let (top, bank) = folder.split_once('/').unwrap_or((folder, ""));
    format!("\\STARTUP\\ALL\\{top}\\USER\\{bank}\\{file}").to_lowercase()
}

fn warnings(ws: &Workspace) -> Vec<String> {
    let pool = ws.pool();
    let (src, st, initial) = (pool.src, ws.state(), ws.initial());
    let mut out = Vec::new();
    let renamed: Vec<usize> = (0..src.trees.len()).filter(|&t| st.places[t] != initial.places[t]).collect();
    if !renamed.is_empty() {
        let paths: Vec<String> = settings_paths(src).iter().map(|p| p.to_lowercase()).collect();
        for &t in &renamed {
            let item = &src.trees[t];
            let old = keyboard_path(&item.folder, &format!("{}{}", item.stem, item.ext));
            if paths.iter().any(|p| p.ends_with(&old)) {
                out.push(format!(
                    "The keyboard's settings (Favorite Keyboard Sets or the startup style) point at \"{}\" by its path. They are not updated yet, so that button will lose it after the rename or move.",
                    item.name
                ));
            }
        }
    }
    // a slot that used to be empty but selected by some file now holds a sound
    for e in &src.empty_refs {
        if let Some(sound) = st.slots[e.bank][e.slot as usize].map(|x| x.sound) {
            let parts = e.parts.len();
            out.push(format!(
                "{} #{} was empty but {} part(s) of \"{}\" select it; they will now play \"{}\".",
                src.model.sound_banks()[e.bank].name,
                e.slot,
                parts,
                src.trees[e.tree].name,
                pool.sound(st, sound).scan.name.trim()
            ));
        }
    }
    // an imported file that selected an empty slot in its own set: here the slot may hold a sound
    for (k, extra) in st.extras.iter().enumerate().filter(|(_, x)| x.set > 0) {
        let donor = pool.set(extra.set);
        for e in donor.empty_refs.iter().filter(|e| e.tree == extra.tree) {
            if let Some(held) = st.slots[e.bank][e.slot as usize] {
                out.push(format!(
                    "\"{}\" selects {} #{}, which is empty in {}; in this set that slot holds \"{}\", so {} part(s) will play it.",
                    percent_decode(&st.places[src.trees.len() + k].stem),
                    src.model.sound_banks()[e.bank].name,
                    e.slot,
                    set_name(donor),
                    pool.sound(st, held.sound).scan.name.trim(),
                    e.parts.len()
                ));
            }
        }
    }
    // a deleted sound that files still select
    let homes = st.homes();
    let mut still_used = 0;
    for (i, s) in src.sounds.iter().enumerate().filter(|(i, s)| !s.shadowed && s.bank.is_some() && s.scan.slot.is_some() && !homes.contains_key(i)) {
        let users: Vec<&str> = src
            .users_of(crate::index::NodeRef::Sound(i))
            .iter()
            .filter_map(|e| match src.node_ref(e.node) {
                crate::index::NodeRef::File(t) if !st.trash.contains(&t) => Some(src.trees[t].name.as_str()),
                _ => None,
            })
            .collect();
        if !users.is_empty() && still_used < 20 {
            still_used += 1;
            let shown = users.iter().take(3).copied().collect::<Vec<_>>().join(", ");
            let more = if users.len() > 3 { format!(" and {} more", users.len() - 3) } else { String::new() };
            out.push(format!("\"{}\" is deleted, but {} file(s) still select it and will be silent there: {shown}{more}.", s.scan.name.trim(), users.len()));
        }
    }
    let deleted_sounds = src.sounds.iter().enumerate().any(|(i, s)| !s.shadowed && s.bank.is_some() && s.scan.slot.is_some() && !homes.contains_key(&i));
    if !src.songs.is_empty() && (deleted_sounds || !st.trash.is_empty()) {
        out.push("SongBook entries are not checked yet: an entry that uses a deleted style or sound is not updated.".into());
    }
    if ws.source.own_stamp.is_none() && !st.foreign.is_empty() {
        out.push("This set has no samples of its own, so the imported samples keep the build stamp of the set they come from.".into());
    }
    let sounds_moved = !st.address_map(src).is_empty();
    if !src.songs.is_empty() && (sounds_moved || renamed.iter().any(|&t| src.trees[t].kind == TreeKind::Style)) {
        out.push("SongBook entries are not followed yet: an entry that uses a moved sound or a renamed style is not updated.".into());
    }
    out
}

/// Error-level problems the edits would introduce.
fn new_errors(ws: &Workspace) -> Vec<String> {
    let before: HashSet<(&str, &str)> = ws.source.problems.iter().filter(|p| p.severity == Severity::Error).map(|p| (p.kind, p.message.as_str())).collect();
    ws.current.problems.iter().filter(|p| p.severity == Severity::Error && !before.contains(&(p.kind, p.message.as_str()))).map(|p| p.message.clone()).collect()
}

pub fn plan(ws: &Workspace) -> Plan {
    let mut errors = new_errors(ws);
    let (mut copied, mut renamed, mut imported, mut rewritten, mut total) = (0, 0, 0, Vec::new(), 0);
    let mut new_samples = false;
    match tasks(ws) {
        Ok(list) => {
            total = list.len();
            for task in &list {
                match task {
                    Task::Copy { set: 0, from, to } if from == to => copied += 1,
                    Task::Copy { set: 0, .. } => renamed += 1,
                    Task::Copy { .. } => imported += 1,
                    Task::Write { to, .. } | Task::Kmp { to, .. } | Task::PcmPrune { to } | Task::Reseal { to } => rewritten.push(to.clone()),
                    Task::Pcm { to, .. } => {
                        new_samples = true;
                        rewritten.push(to.clone());
                    }
                }
            }
        }
        Err(e) => errors.push(e),
    }
    rewritten.sort();
    Plan {
        changes: ws.changes(),
        warnings: warnings(ws),
        errors,
        memory_before: ws.source.summary().memory,
        memory_after: ws.current.summary().memory,
        files_total: total,
        files_copied: copied,
        files_renamed: renamed,
        files_imported: imported,
        files_rewritten: rewritten,
        load_note: format!("{LOAD_NOTE}{}", if new_samples { LOAD_NOTE_SAMPLES } else { "" }),
    }
}

// ---------------------------------------------------------------- write and verify

/// What the written set must look like: compare the re-opened set with the edited view.
/// With `subset`, the written set only has to agree on the files it contains.
pub fn compare(expected: &SetIndex, actual: &SetIndex, subset: bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut note = |s: String| {
        if out.len() < 20 {
            out.push(s);
        }
    };
    let programs = |i: &SetIndex, t: usize| -> Vec<(String, Vec<[u8; 3]>)> { i.trees[t].scan.parts.iter().map(|p| (p.label(), p.programs.clone())).collect() };
    for (t, item) in actual.trees.iter().enumerate() {
        let rel = actual.tree_rel(t);
        match expected.tree_by_rel.get(rel) {
            None => note(format!("{rel} was written but is not in the plan")),
            Some(&e) => {
                if programs(expected, e) != programs(actual, t) {
                    note(format!("{rel}: sound selections differ from the plan"));
                }
                if expected.trees[e].kind != item.kind {
                    note(format!("{rel}: wrong type"));
                }
            }
        }
    }
    // order inside each bank
    let order = |i: &SetIndex, keep: &dyn Fn(&str) -> bool| -> BTreeMap<String, Vec<String>> {
        let mut m: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for t in 0..i.trees.len() {
            if keep(i.tree_rel(t)) {
                m.entry(i.trees[t].folder.to_lowercase()).or_default().push(i.tree_rel(t).to_string());
            }
        }
        m
    };
    let actual_order = order(actual, &|_| true);
    let expected_order = order(expected, &|rel| !subset || actual.tree_by_rel.contains_key(rel));
    for (folder, list) in &actual_order {
        // a partial set may lack the bank's order file; then its order is not being written
        let has_order_file = list.first().and_then(|rel| actual.root.join(rel).parent().map(|d| d.join("metadir.json").is_file())).unwrap_or(false);
        if expected_order.get(folder) != Some(list) && (!subset || has_order_file) {
            note(format!("{folder}: the order differs from the plan"));
        }
    }
    // a partial set has no RAM.KMP to match multisample IDs against, so those lists are left out
    let links = |v: &Vec<u32>| if subset { Vec::new() } else { v.clone() };
    // A written sound may find more multisamples or drum samples than planned, never fewer: its
    // data is copied untouched, and an ID it names that its own set lacked can be in this set
    // (brought by another import). The plan cannot see such IDs; the written file shows them.
    let sound_key = |s: &crate::index::SoundItem| (s.bank_name.clone(), s.scan.slot, s.scan.name.clone(), s.scan.payload_len, s.shadowed);
    let mut expected_sounds: HashMap<_, Vec<(Vec<u32>, Vec<u32>)>> = HashMap::new();
    for s in &expected.sounds {
        expected_sounds.entry(sound_key(s)).or_default().push((links(&s.scan.multisamples), links(&s.scan.drum_samples)));
    }
    for s in &actual.sounds {
        let (ms, ds) = (links(&s.scan.multisamples), links(&s.scan.drum_samples));
        let planned = expected_sounds.get(&sound_key(s)).is_some_and(|list| list.iter().any(|(m, d)| m.iter().all(|j| ms.contains(j)) && d.iter().all(|i| ds.contains(i))));
        if !planned {
            note(format!("{} #{} \"{}\" is not what the plan put there", s.bank_name, s.scan.slot.map_or("?".to_string(), |x| x.to_string()), s.scan.name.trim()));
        }
    }
    if !subset {
        if actual.trees.len() != expected.trees.len() {
            note(format!("{} styles, keyboard sets and pads written, {} planned", actual.trees.len(), expected.trees.len()));
        }
        if actual.sounds.len() != expected.sounds.len() {
            note(format!("{} sounds written, {} planned", actual.sounds.len(), expected.sounds.len()));
        }
        if actual.memory != expected.memory {
            note("memory figures differ from the plan".into());
        }
        // a missing standard folder is an error the writer repairs, so it is not held against it
        let errors = |i: &SetIndex| i.problems.iter().filter(|p| p.severity == Severity::Error && p.kind != "missing-folder").count();
        if errors(actual) != errors(expected) {
            note(format!("{} errors in the written set, {} expected", errors(actual), errors(expected)));
        }
    }
    let broken: Vec<&str> = actual.problems.iter().filter(|p| matches!(p.kind, "check-value" | "unreadable" | "sound-data")).map(|p| p.message.as_str()).collect();
    let known = expected.problems.iter().filter(|p| matches!(p.kind, "check-value" | "unreadable" | "sound-data")).count();
    if broken.len() > known {
        note(format!("the written set has damaged files: {}", broken[0]));
    }
    out
}

/// Write one new file. `RAM.KMP` gets the System attribute the keyboard gives it.
fn put(root: &Path, rel: &str, bytes: &[u8]) -> Result<(bool, u64), String> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(windows)]
    if rel.eq_ignore_ascii_case("MULTISMP/RAM.KMP") {
        use std::os::windows::fs::OpenOptionsExt;
        options.attributes(0x4); // FILE_ATTRIBUTE_SYSTEM
    }
    let mut file = options.open(root.join(rel)).map_err(|e| format!("{rel}: {e}"))?;
    file.write_all(bytes).map_err(|e| format!("{rel}: {e}"))?;
    Ok((true, bytes.len() as u64))
}

fn sibling(dest: &Path, suffix: &str) -> PathBuf {
    let mut name = dest.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(suffix);
    dest.with_file_name(name)
}

fn create_staging(dest: &Path) -> Result<PathBuf, String> {
    for n in 0u64.. {
        let path = sibling(dest, &format!(".writing-{}-{n}", std::process::id()));
        match std::fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    }
    unreachable!()
}

/// Deleted imports can still be in the undo history. Only live items supply export data.
fn check_inputs(pool: &Pool<'_>, st: &EditState) -> Result<(), String> {
    pool.src.check_unchanged()?;
    let mut used = HashSet::from([0]);
    let trees = st.banks.iter().flat_map(|b| &b.items).map(|&t| pool.tree_home(st, t).0);
    let sounds = st.slots.iter().flatten().flatten().map(|s| pool.sound_home(st, s.sound).0);
    for set in trees.chain(sounds) {
        if used.insert(set) {
            pool.set(set).check_unchanged()?;
        }
    }
    Ok(())
}

/// Write the edited set to `dest`, which must not exist yet.
pub fn save_as(ws: &Workspace, dest: &Path, opts: &SaveOptions) -> Result<SaveReport, String> {
    let src = &*ws.source;
    let started = Instant::now();
    if dest.exists() {
        return Err(format!("{} already exists; choose a new folder name", dest.display()));
    }
    let parent = dest.parent().filter(|p| !p.as_os_str().is_empty()).ok_or("choose a folder to save into")?;
    if !parent.is_dir() {
        return Err(format!("{} is not a folder", parent.display()));
    }
    let canonical = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let (source_root, parent_root) = (canonical(&src.root), canonical(parent));
    let pool = ws.pool();
    if parent_root.starts_with(&source_root) {
        return Err("the new set cannot be saved inside the source set".into());
    }
    if pool.donors.iter().any(|d| parent_root.starts_with(canonical(&d.root))) {
        return Err("the new set cannot be saved inside a set it imports from".into());
    }
    check_inputs(&pool, ws.state())?;
    let errors = new_errors(ws);
    if let Some(first) = errors.first() {
        return Err(format!("the edits would create {} error(s); first: {first}", errors.len()));
    }
    // A changed input can also cause a read or parse failure before verification.
    let input_error = |e| check_inputs(&pool, ws.state()).err().unwrap_or(e);
    let mut list = tasks(ws).map_err(input_error)?;
    let layout = import::layout(&pool, ws.state());
    if let Some(only) = &opts.only {
        list.retain(|t| only.iter().any(|prefix| t.to().starts_with(prefix.as_str())));
        if list.is_empty() {
            return Err("nothing matches the files asked for".into());
        }
    }

    let tmp = create_staging(dest)?;
    let reject = |why: String| format!("{why} The folder was kept as {} for inspection; do not load it.", tmp.display());
    let result = (|| -> Result<(usize, usize, u64), String> {
        let io = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
        let mut dirs: HashSet<PathBuf> = list.iter().filter_map(|t| tmp.join(t.to()).parent().map(Path::to_path_buf)).collect();
        if opts.only.is_none() {
            // every standard folder exists, even when empty; so does every folder the source has
            dirs.extend(src.model.standard_folders().iter().map(|f| tmp.join(f)));
            dirs.extend(src.top_folders.iter().map(|f| tmp.join(f)));
        }
        if opts.only.is_none() {
            dirs.extend(ws.state().banks.iter().filter(|b| !b.deleted).map(|b| tmp.join(&b.folder)));
        }
        for d in &dirs {
            std::fs::create_dir_all(d).map_err(|e| io(d, e))?;
        }
        let done: Vec<Result<(bool, u64), String>> = list
            .par_iter()
            .map(|task| match task {
                Task::Copy { set, from, to } => std::fs::copy(pool.set(*set).root.join(from), tmp.join(to)).map(|n| (false, n)).map_err(|e| format!("{to}: {e}")),
                Task::Write { to, bytes, .. } => put(&tmp, to, bytes),
                Task::Kmp { to, .. } => put(&tmp, to, &import::kmp_bytes(&pool, &layout)?),
                Task::Pcm { to, number, samples } => put(&tmp, to, &import::pcm_bytes(&pool, &layout.merge, *number, samples)?),
                Task::PcmPrune { to } => put(&tmp, to, &import::pruned_pcm_bytes(src, to, &layout.dead_audio)?),
                Task::Reseal { to } => put(&tmp, to, &import::resealed_bytes(src, to)?),
            })
            .collect();
        let (mut copied, mut written, mut total) = (0, 0, 0);
        for r in done {
            let (wrote, n) = r?;
            total += n;
            if wrote {
                written += 1;
            } else {
                copied += 1;
            }
        }
        Ok((copied, written, total))
    })();
    let (files_copied, files_rewritten, bytes) = result.map_err(|mut cause| {
        if let Err(e) = std::fs::remove_dir_all(&tmp) {
            cause.push_str(&format!(". Could not remove the partial copy at {}: {e}", tmp.display()));
        }
        if let Err(e) = check_inputs(&pool, ws.state()) {
            cause.push_str(&format!(". {e}"));
        }
        cause
    })?;
    let write_ms = started.elapsed().as_secs_f64() * 1000.0;

    // open what was written and hold it against the plan
    let verify = Instant::now();
    let (written, _) = open_set(&tmp, &OpenOptions { use_cache: false, cache_dir: None })
        .map_err(|e| reject(input_error(format!("The new set could not be opened again: {e}."))))?;
    let mut differences = compare(&ws.current, &written, opts.only.is_some());
    if written.files.len() != list.len() {
        differences.push(format!("{} files are in the new set, {} were planned", written.files.len(), list.len()));
    }
    check_inputs(&pool, ws.state()).map_err(&reject)?;
    if !differences.is_empty() {
        return Err(reject(format!("The new set does not match the plan ({} difference(s)); first: {}.", differences.len(), differences[0])));
    }
    // Explorer and virus scanners may briefly hold a handle without FILE_SHARE_DELETE.
    let verified = |cause| format!("The set was written and verified at {}. Could not rename it to {} ({cause}). You can rename it by hand.", tmp.display(), dest.display());
    for attempt in 0..=10 {
        match std::fs::symlink_metadata(dest) {
            Ok(_) => return Err(verified("destination already exists".to_string())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(verified(e.to_string())),
        }
        match std::fs::rename(&tmp, dest) {
            Ok(()) => break,
            Err(e) if attempt == 10 => return Err(verified(e.to_string())),
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(100)),
        }
    }
    Ok(SaveReport { dest: dest.to_string_lossy().into_owned(), files_copied, files_rewritten, bytes, write_ms, verify_ms: verify.elapsed().as_secs_f64() * 1000.0 })
}

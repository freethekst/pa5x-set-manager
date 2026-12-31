//! The sample side of importing: which multisamples, drum samples and samples the imported sounds
//! bring along, where their audio goes, and the `RAM.KMP` / `RAMnn.PCM` files that hold them.
//!
//! **Minimal copy.** IDs are the identity of sample data (they are what sounds and multisamples
//! find each other by). A matching 8-byte ID can be reused only if the content agrees.
//! Only what the imported sounds reach is copied; nothing already in the set moves:
//! records are appended to the tables of `RAM.KMP`, and the audio goes into new `RAMnn.PCM` files.
//! Existing PCM files are never rewritten.
//!
//! **Cleanup** is the other direction: [`layout`] also works out which records of the set itself
//! go (unused multisamples, drum samples and samples) and renumbers what stays.
//!
//! The merge is computed from the edit state alone, in a fixed order, so the edited view
//! ([`crate::edit::derive`]) and the writer agree on every index.

use crate::edit::{EditState, ForeignSound, Pool};
use crate::index::{NodeRef, PcmFile, PcmLoc, SetIndex};
use crate::scan::{classify, DrumSampleScan, FileClass, FileSig, KmpScan, KorfInfo, MultisampleScan, PcmEntryScan, PcmFileScan};
use pa5x_format::kmp::{self, Kmp};
use pa5x_format::korf::{tag, Entry, KorfFile};
use pa5x_format::latin1_encode;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Mutex;

pub use crate::edit::set_name;

/// Samples per new PCM file. The keyboard's own files in the reference set hold up to 170.
pub const PCM_PER_FILE: usize = 170;
/// Table sizes `RAM.KMP` can express (16-bit counts and zone numbers).
const MAX_RECORDS: usize = u16::MAX as usize;

/// A record of another set: `(set number in the pool, index in that set's table)`.
pub type Foreign = (usize, u32);

#[derive(Debug, Default, Clone)]
pub struct Merge {
    /// Records to append, in order.
    pub multisamples: Vec<Foreign>,
    pub drum_samples: Vec<Foreign>,
    pub samples: Vec<Foreign>,
    /// Foreign record → its index in the merged tables (appended, or the one already there).
    pub ms_map: HashMap<Foreign, u32>,
    pub drum_map: HashMap<Foreign, u32>,
    pub sample_map: HashMap<Foreign, u32>,
    /// Multisamples, drum samples and samples that were found in the set and are reused.
    pub reused: (usize, usize, usize),
    /// New PCM files: file number and the appended samples (indices into `samples`) by slot.
    pub files: Vec<(u32, Vec<usize>)>,
    /// PCM address `(file number − 1, slot)` of each appended sample.
    pub addresses: Vec<(u8, u8)>,
    /// Why this import cannot be written.
    pub errors: Vec<String>,
}

impl Merge {
    pub fn is_empty(&self) -> bool {
        self.multisamples.is_empty() && self.drum_samples.is_empty() && self.samples.is_empty()
    }
}

pub fn pcm_rel(number: u32) -> String {
    format!("PCM/RAM{number:02}.PCM")
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Record {
    Multi,
    Drum,
    Sample,
    OrphanAudio,
}

// Set numbers are stable within a workspace, even across undo and redo. Only
// completed comparisons survive this call. An I/O failure can always be retried.
type Pair = (Record, Foreign, Foreign);
type Results = HashMap<Pair, Result<(), String>>;

#[derive(Default)]
pub(crate) struct Comparisons {
    results: Mutex<Results>,
    // Set number → multisamples whose keymaps reach outside their own zones.
    bad_keymaps: Mutex<HashMap<usize, Vec<u32>>>,
}

enum SampleMap {
    Current(Kmp),
    Older(kmp::KmpV5),
}

fn read_map(set: &SetIndex) -> Result<SampleMap, String> {
    let (bytes, rel) = kmp_of(set)?.ok_or("Missing RAM.KMP")?;
    let file = KorfFile::parse(&bytes).map_err(|e| format!("{rel}: {e}"))?;
    let entry = file.entries.first().ok_or("RAM.KMP: missing map")?;
    let raw = entry.data().map_err(|e| format!("{rel}: {e}"))?;
    match entry.chunk_id[1] {
        5 => kmp::KmpV5::parse(&raw).map(SampleMap::Older),
        _ => Kmp::parse(&raw).map(SampleMap::Current),
    }.map_err(|e| format!("{rel}: {e}"))
}

/// The scan lacks keymaps. Keep only the invalid indices, sharing the first
/// read with collision checks. Failed reads leave no cache entry.
fn check_keymaps(pool: &Pool<'_>, n: usize, maps: &mut HashMap<usize, SampleMap>, needed: impl Fn(u32) -> bool) -> Result<(), String> {
    let set = pool.set(n);
    let ms = &set.kmp.multisamples;
    if ms.is_empty() {
        return Ok(());
    }
    let mut cache = pool.comparisons.bad_keymaps.lock().unwrap_or_else(|e| e.into_inner());
    if let std::collections::hash_map::Entry::Vacant(entry) = cache.entry(n) {
        let map = read_map(set)?;
        let count = match &map {
            SampleMap::Current(k) => k.multisamples.len(),
            SampleMap::Older(k) => k.multisamples.len(),
        };
        if count != ms.len() {
            return Err(format!("RAM.KMP in {} changed. Save your work and reopen the set.", set_name(set)));
        }
        let mut bad = Vec::new();
        for i in 0..count {
            let (range, required) = match &map {
                SampleMap::Current(k) => (k.ms_zone_range(i), k.ms_keymap_zone_count(i)),
                SampleMap::Older(k) => {
                    let keys = &k.multisamples[i][28..156];
                    let required = keys.iter().filter(|&&x| x != 0xff).max().map_or(0, |&x| x as usize + 1);
                    (k.ms_zone_range(i), required)
                }
            };
            if range.end > set.kmp.zones.len() || required > range.len() {
                bad.push(i as u32);
            }
        }
        maps.insert(n, map);
        entry.insert(bad);
    }
    if let Some(&i) = cache[&n].iter().find(|&&i| needed(i)) {
        return Err(format!("RAM.KMP in {}: the keymap of multisample \"{}\" (#{i}) reaches outside its zones. Repair the map before using or removing samples.", set_name(set), ms[i as usize].name.trim()));
    }
    Ok(())
}

/// Compare playback parameters and resolve local indices to IDs. The scan omits
/// keymaps, zone parameters and most of the sample record.
fn mapping(k: &SampleMap, kind: Record, i: usize) -> Result<(Vec<u8>, Vec<Option<[u8; 8]>>), String> {
    let sample = |s: Option<u32>| s.map(|s| {
        let s = s as usize;
        match k {
            SampleMap::Current(k) => k.samples.get(s).map(|_| k.sample_pcm_id(s)),
            SampleMap::Older(k) => k.samples.get(s).map(|_| k.sample_pcm_id(s)),
        }.ok_or("RAM.KMP: missing sample in mapping")
    }).transpose();
    let mut ids = Vec::new();
    let mut params = Vec::new();
    match (kind, k) {
        (Record::Multi, SampleMap::Current(k)) => {
            let rec = k.multisamples.get(i).ok_or("RAM.KMP: missing multisample")?;
            params.extend_from_slice(&rec[24..34]); // omit the name and absolute first zone
            params.extend_from_slice(&rec[36..]);
            let range = k.ms_zone_range(i);
            k.zones.get(range.clone()).ok_or("RAM.KMP: invalid zone range")?;
            for z in range {
                ids.push(sample(k.zone_sample(z))?);
                params.extend_from_slice(&k.zones[z][4..]);
            }
        }
        (Record::Multi, SampleMap::Older(k)) => {
            let rec = k.multisamples.get(i).ok_or("RAM.KMP: missing multisample")?;
            params.extend_from_slice(&rec[..2]);
            params.extend_from_slice(&rec[28..]);
            let range = k.ms_zone_range(i);
            k.zones.get(range.clone()).ok_or("RAM.KMP: invalid zone range")?;
            for z in range {
                ids.push(sample(k.zone_sample(z))?);
                params.extend_from_slice(&k.zones[z][2..]);
            }
        }
        (Record::Drum, SampleMap::Current(k)) => {
            params.extend_from_slice(k.drums.get(i).ok_or("RAM.KMP: missing drum sample")?);
            params[..24].fill(0);
            params[112] = 0; // keyboard marker, not the drum family at 113
            for (offset, s) in kmp::DRUM_REFS.into_iter().zip(k.drum_sample_refs(i)) {
                ids.push(sample(s)?);
                params[offset..offset + 4].fill(0);
            }
        }
        (Record::Drum, SampleMap::Older(k)) => {
            let d = k.drums.get(i).ok_or("RAM.KMP: missing drum sample")?;
            params.extend_from_slice(&d[4..8]);
            params.extend_from_slice(&d[24..40]);
            for s in k.drum_sample_refs(i) {
                ids.push(sample(s)?);
            }
        }
        (Record::Sample, SampleMap::Current(k)) => {
            let s = k.samples.get(i).ok_or("RAM.KMP: missing sample")?;
            params.extend_from_slice(&s[..67]);
            params.extend_from_slice(&s[117..]);
            params[4] &= !0x08; // Play from Preload Buffer is a memory setting
        }
        (Record::Sample, SampleMap::Older(k)) => {
            let s = k.samples.get(i).ok_or("RAM.KMP: missing sample")?;
            params.extend_from_slice(&s[..80]);
            params.extend_from_slice(&s[106..]);
        }
        (Record::OrphanAudio, _) => unreachable!(),
    }
    Ok((params, ids))
}

/// Map and parse each required PCM file once. Payloads borrow these local maps,
/// so neither the audio nor an open file handle is retained by the workspace.
fn check_audio(pool: &Pool<'_>, pairs: &[Pair], cache: &mut Results) -> Result<(), String> {
    let mut maps = BTreeMap::new();
    for &(_, a, b) in pairs {
        let id = pool.set(b.0).kmp.samples[b.1 as usize].pcm_id;
        for n in [a.0, b.0] {
            let set = pool.set(n);
            let Some(loc) = set.pcm_by_id.get(&id) else {
                // A failed scan is not evidence that this sample is silent.
                if let Some((i, _)) = set.unreadable.iter().find(|(i, _)| classify(&set.files[*i].rel) == FileClass::Pcm) {
                    return Err(format!("Cannot compare audio: {} in {} was unreadable.", set.files[*i].rel, set_name(set)));
                }
                continue;
            };
            let pcm = &set.pcm_files[loc.file as usize];
            let rel = &set.files[pcm.file].rel;
            let scan = &pcm.scan.entries[loc.entry as usize];
            if scan.encrypted || !scan.is_sample || scan.header_error.is_some() {
                return Err(format!("{rel}: cannot compare encrypted or invalid audio"));
            }
            if let std::collections::btree_map::Entry::Vacant(entry) = maps.entry((n, loc.file)) {
                let file = std::fs::File::open(set.root.join(rel)).map_err(|e| format!("{rel}: {e}"))?;
                // SAFETY: read-only mapping of a source file, dropped before returning.
                let map = unsafe { memmap2::Mmap::map(&file) }.map_err(|e| format!("{rel}: {e}"))?;
                entry.insert((rel, map));
            }
        }
    }
    let parsed: HashMap<_, _> = maps.iter().map(|(&key, (rel, map))| {
        KorfFile::parse(map).map(|f| (key, f)).map_err(|e| format!("{rel}: {e}"))
    }).collect::<Result<_, _>>()?;
    let audio = |n: usize, id: &[u8; 8]| -> Result<Option<&[u8]>, String> {
        let set = pool.set(n);
        let Some(loc) = set.pcm_by_id.get(id) else { return Ok(None) };
        let pcm = &set.pcm_files[loc.file as usize];
        let len = pcm.scan.entries[loc.entry as usize].payload_len;
        let entry = parsed[&(n, loc.file)].entries.get(loc.entry as usize)
            .filter(|e| !e.encrypted() && e.field(tag::SAMPLE_ID) == Some(&id[..]) && e.payload.len() == len as usize)
            .ok_or_else(|| format!("{}: cannot find the expected audio. Reopen the set.", set.files[pcm.file].rel))?;
        Ok(Some(entry.payload.as_ref()))
    };
    for &pair @ (_, a, b) in pairs {
        let rec = &pool.set(b.0).kmp.samples[b.1 as usize];
        let same = audio(a.0, &rec.pcm_id)? == audio(b.0, &rec.pcm_id)?;
        let result = if same { Ok(()) } else {
            Err(format!("Sample \"{}\" has the same ID in {} and {} but different audio.", rec.name.trim(), set_name(pool.set(a.0)), set_name(pool.set(b.0))))
        };
        cache.insert(pair, result.clone());
        result?;
    }
    Ok(())
}

fn check_collisions(pool: &Pool<'_>, m: &Merge) -> Result<(), String> {
    let mut maps = HashMap::new();
    for n in m.ms_map.keys().map(|&(n, _)| n).collect::<BTreeSet<_>>() {
        check_keymaps(pool, n, &mut maps, |i| m.ms_map.contains_key(&(n, i)))?;
    }
    let mut get = |kind, (set, i): Foreign| {
        if let std::collections::hash_map::Entry::Vacant(entry) = maps.entry(set) {
            entry.insert(read_map(pool.set(set))?);
        }
        mapping(&maps[&set], kind, i as usize)
    };
    let mut pairs = Vec::new();
    let src = &pool.src.kmp;
    for (kind, indices, own, added) in [
        (Record::Multi, &m.ms_map, src.multisamples.len(), &m.multisamples),
        (Record::Drum, &m.drum_map, src.drum_samples.len(), &m.drum_samples),
        (Record::Sample, &m.sample_map, src.samples.len(), &m.samples),
    ] {
        for (&from, &to) in indices {
            let existing = (to as usize).checked_sub(own).map_or((0, to), |i| added[i]);
            if existing != from {
                // Slot order can change which donor contributes the record.
                pairs.push((kind, existing.min(from), existing.max(from)));
            } else if kind == Record::Sample {
                let id = pool.set(from.0).kmp.samples[from.1 as usize].pcm_id;
                if let Some(loc) = pool.src.pcm_by_id.get(&id) {
                    pairs.push((Record::OrphanAudio, (0, loc.file), from));
                }
            }
        }
    }
    pairs.sort_unstable();
    let mut cache = pool.comparisons.results.lock().unwrap_or_else(|e| e.into_inner());
    let mut audio = Vec::new();
    for pair @ (kind, a, b) in pairs {
        if let Some(result) = cache.get(&pair) {
            result.clone()?;
            continue;
        }
        if kind != Record::OrphanAudio && get(kind, a)? != get(kind, b)? {
            let right = pool.set(b.0);
            let (what, difference) = match kind {
                Record::Multi => (format!("Multisample \"{}\"", right.kmp.multisamples[b.1 as usize].name.trim()), "mappings"),
                Record::Drum => (format!("Drum sample #{}", b.1), "mappings"),
                Record::Sample => (format!("Sample \"{}\"", right.kmp.samples[b.1 as usize].name.trim()), "parameters"),
                Record::OrphanAudio => unreachable!(),
            };
            let error = format!("{what} has the same ID in {} and {} but incompatible {difference} in RAM.KMP.", set_name(pool.set(a.0)), set_name(right));
            cache.insert(pair, Err(error.clone()));
            return Err(error);
        }
        if matches!(kind, Record::Sample | Record::OrphanAudio) {
            audio.push(pair);
        } else {
            cache.insert(pair, Ok(()));
        }
    }
    check_audio(pool, &audio, &mut cache)
}

fn plain_address(src: &SetIndex, id: &[u8; 8]) -> Option<(u8, u8)> {
    let loc = src.pcm_by_id.get(id)?;
    let entry = &src.pcm_files[loc.file as usize].scan.entries[loc.entry as usize];
    if entry.encrypted { None } else { entry.address }
}

/// What the imported sounds of `st` need copied into the set.
pub fn merge(pool: &Pool<'_>, st: &EditState) -> Merge {
    let src = pool.src;
    let mut m = Merge::default();
    if st.links.is_empty() && st.foreign.is_empty() {
        return m;
    }
    // later records win on a duplicate ID, as when sounds are matched to them
    let own_ms: HashMap<[u8; 8], u32> = src.kmp.multisamples.iter().enumerate().map(|(j, x)| (x.id, j as u32)).collect();
    let own_ds: HashMap<[u8; 8], u32> = src.kmp.drum_samples.iter().enumerate().map(|(i, x)| (x.id, i as u32)).collect();
    let own_smp: HashMap<[u8; 8], u32> = src.kmp.samples.iter().enumerate().map(|(i, x)| (x.pcm_id, i as u32)).collect();
    let (mut new_ms, mut new_ds, mut new_smp): (HashMap<[u8; 8], u32>, HashMap<[u8; 8], u32>, HashMap<[u8; 8], u32>) = Default::default();
    let mut errors: Vec<String> = Vec::new();

    let mut sample = |m: &mut Merge, set: usize, s: u32, errors: &mut Vec<String>| -> Option<u32> {
        let donor = pool.set(set);
        let rec = donor.kmp.samples.get(s as usize)?;
        if let Some(&i) = m.sample_map.get(&(set, s)) {
            return Some(i);
        }
        let i = if let Some(&own) = own_smp.get(&rec.pcm_id) {
            m.reused.2 += 1;
            own
        } else if let Some(&i) = new_smp.get(&rec.pcm_id) {
            i
        } else {
            if donor.sample_payload(s as usize).is_none() {
                errors.push(format!("Sample \"{}\" has no audio in {}; the sound that uses it cannot be imported", rec.name.trim(), set_name(donor)));
            }
            let i = (src.kmp.samples.len() + m.samples.len()) as u32;
            m.samples.push((set, s));
            new_smp.insert(rec.pcm_id, i);
            i
        };
        m.sample_map.insert((set, s), i);
        Some(i)
    };

    let held = st.slots.iter().flatten().flatten();
    let imported = held.clone().filter_map(|s| s.sound.checked_sub(src.sounds.len()).map(|k| st.foreign[k]));
    // A style may reuse an identical sound without allocating a foreign slot. Its
    // sample IDs still have to agree with the sound that will play here.
    let live: HashSet<_> = held.map(|s| s.sound).collect();
    let twins: HashSet<_> = st.links.iter().filter(|&&(set, d, p)| live.contains(&p) && pool.sound_home(st, p) != (set, d))
        .map(|&(set, d, _)| (set, d)).collect();
    let mut linked = Vec::new();
    if !twins.is_empty() {
        for &t in st.banks.iter().flat_map(|b| &b.items) {
            let (set, tree) = pool.tree_home(st, t);
            if set == 0 { continue; }
            let donor = pool.set(set);
            for edge in donor.uses_of(NodeRef::File(tree)) {
                if let NodeRef::Sound(sound) = donor.node_ref(edge.node) {
                    if twins.contains(&(set, sound)) {
                        linked.push(ForeignSound { set, sound });
                    }
                }
            }
        }
    }
    let mut checked = HashSet::new();
    let mut seen: HashSet<(usize, usize)> = HashSet::new();
    for f in imported.chain(linked) {
        if !seen.insert((f.set, f.sound)) {
            continue;
        }
        let donor = pool.set(f.set);
        let scan = &donor.sounds[f.sound].scan;
        if scan.multisamples.is_empty() && scan.drum_samples.is_empty() {
            continue;
        }
        if checked.insert(f.set) {
            if let Err(e) = check_zone_order(donor) {
                return Merge { errors: vec![e], ..Default::default() };
            }
            if src.kmp.older_format != donor.kmp.older_format {
                let older = if src.kmp.older_format { src } else { donor };
                return Merge { errors: vec![crate::edit::older_format_message(older)], ..Default::default() };
            }
        }
        for &j in &scan.multisamples {
            if m.ms_map.contains_key(&(f.set, j)) {
                continue;
            }
            let Some(rec) = donor.kmp.multisamples.get(j as usize) else { continue };
            let i = if let Some(&own) = own_ms.get(&rec.id) {
                m.reused.0 += 1;
                own
            } else if let Some(&i) = new_ms.get(&rec.id) {
                i
            } else {
                let i = (src.kmp.multisamples.len() + m.multisamples.len()) as u32;
                m.multisamples.push((f.set, j));
                new_ms.insert(rec.id, i);
                i
            };
            for z in rec.first_zone..rec.end_zone.min(donor.kmp.zones.len() as u32) {
                sample(&mut m, f.set, donor.kmp.zones[z as usize], &mut errors);
            }
            m.ms_map.insert((f.set, j), i);
        }
        for &d in &scan.drum_samples {
            if m.drum_map.contains_key(&(f.set, d)) {
                continue;
            }
            let Some(rec) = donor.kmp.drum_samples.get(d as usize) else { continue };
            let i = if let Some(&own) = own_ds.get(&rec.id) {
                m.reused.1 += 1;
                own
            } else if let Some(&i) = new_ds.get(&rec.id) {
                i
            } else {
                let i = (src.kmp.drum_samples.len() + m.drum_samples.len()) as u32;
                m.drum_samples.push((f.set, d));
                new_ds.insert(rec.id, i);
                i
            };
            for &s in &rec.samples {
                sample(&mut m, f.set, s, &mut errors);
            }
            m.drum_map.insert((f.set, d), i);
        }
    }

    if !m.is_empty() && src.kmp.older_format {
        return Merge { errors: vec![crate::edit::older_format_message(src)], ..Default::default() };
    }
    if !m.is_empty() || !m.ms_map.is_empty() {
        if let Err(e) = check_zone_order(src) {
            return Merge { errors: vec![e], ..Default::default() };
        }
    }
    if let Err(e) = check_collisions(pool, &m) {
        errors.push(e);
    }

    // Reuse matching orphan audio only at a free address. Otherwise copy the
    // donor entry to a new slot, accounting for repairs and earlier imports.
    m.addresses.resize(m.samples.len(), (0, 0));
    let mut copy = Vec::new();
    let mut claimed = None;
    for (i, &(set, s)) in m.samples.iter().enumerate() {
        let rec = &pool.set(set).kmp.samples[s as usize];
        if let Some(address) = plain_address(src, &rec.pcm_id) {
            let slots = claimed.get_or_insert_with(|| src.kmp.samples.iter().map(|s| {
                if st.cleanup.sample_addresses { plain_address(src, &s.pcm_id).unwrap_or(s.address) } else { s.address }
            }).collect::<HashSet<_>>());
            if slots.insert(address) {
                m.addresses[i] = address;
                continue;
            }
        }
        copy.push(i);
    }

    // audio: new files only, after the highest number in use, then in the gaps below it. A number
    // is in use when a PCM file has it or when a sample record names it (a record can point at a
    // file that is missing; a new file under that number would make two samples claim one slot)
    let used: HashSet<u32> = src
        .pcm_files
        .iter()
        .filter_map(|p| p.scan.number)
        .chain(src.kmp.samples.iter().map(|s| s.address.0 as u32 + 1))
        .chain(src.pcm_files.iter().flat_map(|p| p.scan.entries.iter().filter_map(|e| e.address.map(|a| a.0 as u32 + 1))))
        .collect();
    let top = used.iter().copied().max().unwrap_or(0);
    let limit = src.model.limits().pcm_files;
    let mut numbers = (top + 1..=limit).chain(1..top).filter(|n| !used.contains(n));
    for (k, chunk) in copy.chunks(PCM_PER_FILE).enumerate() {
        match numbers.next() {
            Some(n) => {
                for (slot, &i) in chunk.iter().enumerate() {
                    m.addresses[i] = ((n - 1) as u8, slot as u8);
                }
                m.files.push((n, chunk.to_vec()));
            }
            None => {
                let needed = copy.len().div_ceil(PCM_PER_FILE);
                errors.push(format!("The new samples need {needed} more PCM file(s), but only {k} of the keyboard's {limit} file numbers are free"));
                break;
            }
        }
    }
    let zones: usize = m.multisamples.iter().map(|&(set, j)| pool.set(set).kmp.multisamples[j as usize].zones()).sum();
    for (what, n) in [
        ("samples", src.kmp.samples.len() + m.samples.len()),
        ("drum samples", src.kmp.drum_samples.len() + m.drum_samples.len()),
        ("multisample zones", src.kmp.zones.len() + zones),
    ] {
        if n > MAX_RECORDS {
            errors.push(format!("The set would have {n} {what}; RAM.KMP can hold {MAX_RECORDS}"));
        }
    }
    errors.dedup();
    m.errors = errors;
    m
}

impl MultisampleScan {
    fn zones(&self) -> usize {
        self.end_zone.saturating_sub(self.first_zone) as usize
    }
}

// ---------------------------------------------------------------- the sample tables as they will be

/// The sample tables of the edited set: which records of the source set stay (and their new
/// numbers), what cleanup removes, and what imports append after them.
///
/// Removal follows the keyboard's own two options (Sample Edit > Delete):
/// - *Not assigned to any Sound (+Samples/Drum Samples)*: multisamples and drum samples no sound
///   uses, and the samples only they used;
/// - *Not assigned to any Multisample/DrumKit*: samples nothing plays, and audio no sample record
///   names.
///
/// Deleting an item "with what only it used" removes just the multisamples and drum samples of
/// those sounds that nothing else uses. Removing a record shifts every later index, so zones,
/// drum-sample layers and first-zone numbers are renumbered, as `sampledb.delete_multisamples`
/// does in the reference.
#[derive(Debug, Default, Clone)]
pub struct Layout {
    pub merge: Merge,
    /// Nothing is removed: every source record keeps its index (the maps below are empty).
    pub identity: bool,
    /// Source record → its index in the new tables, `None` when it is removed.
    pub samples: Vec<Option<u32>>,
    pub multisamples: Vec<Option<u32>>,
    pub drum_samples: Vec<Option<u32>>,
    /// Source records that stay: samples, multisamples, drum samples.
    pub kept: (usize, usize, usize),
    /// IDs of audio that leaves the PCM files.
    pub dead_audio: HashSet<[u8; 8]>,
    /// Audio entries removed that no sample record named.
    pub orphan_audio: usize,
    /// Source samples whose record gets the address its audio entry really has.
    pub address_fixes: HashMap<u32, (u8, u8)>,
}

impl Layout {
    fn map(list: &[Option<u32>], kept: usize, identity: bool, source: usize, pre: u32) -> Option<u32> {
        match (pre as usize).checked_sub(source) {
            Some(k) => Some((kept + k) as u32),
            None if identity => Some(pre),
            None => list.get(pre as usize).copied().flatten(),
        }
    }

    /// New index of a record numbered as [`Merge`] numbers them (source records, then appended).
    pub fn sample(&self, src: &SetIndex, pre: u32) -> Option<u32> {
        Self::map(&self.samples, self.kept.0, self.identity, src.kmp.samples.len(), pre)
    }
    pub fn multisample(&self, src: &SetIndex, pre: u32) -> Option<u32> {
        Self::map(&self.multisamples, self.kept.1, self.identity, src.kmp.multisamples.len(), pre)
    }
    pub fn drum_sample(&self, src: &SetIndex, pre: u32) -> Option<u32> {
        Self::map(&self.drum_samples, self.kept.2, self.identity, src.kmp.drum_samples.len(), pre)
    }

    /// `(multisamples, drum samples, samples)` removed from the source tables.
    pub fn removed(&self, src: &SetIndex) -> (usize, usize, usize) {
        if self.identity {
            return (0, 0, 0);
        }
        (src.kmp.multisamples.len() - self.kept.1, src.kmp.drum_samples.len() - self.kept.2, src.kmp.samples.len() - self.kept.0)
    }

    /// `RAM.KMP` has to be written anew.
    pub fn touches_kmp(&self) -> bool {
        !self.identity || !self.merge.is_empty() || !self.address_fixes.is_empty()
    }

    pub fn is_noop(&self) -> bool {
        !self.touches_kmp() && self.dead_audio.is_empty()
    }

    /// Whether an entry of a PCM file of this set is audio that goes. Encrypted MG audio always
    /// stays, also when a plain entry with the same ID goes.
    pub(crate) fn drops(&self, e: &PcmEntryScan) -> bool {
        !e.encrypted && e.sample_id.is_some_and(|id| self.dead_audio.contains(&id))
    }
}

// Format 5 has explicit counts. For current maps the scanner retains each start
// but clamps backwards ends, so a range check alone cannot establish ownership.
pub(crate) fn check_zone_order(set: &SetIndex) -> Result<(), String> {
    let ms = &set.kmp.multisamples;
    if let Some(m) = ms.iter().find(|m| m.first_zone as usize > set.kmp.zones.len()) {
        return Err(format!("RAM.KMP in {}: multisample \"{}\" starts past the end of the zone table. Repair the map before using or removing samples.", set_name(set), m.name.trim()));
    }
    if !set.kmp.older_format && (ms.first().is_some_and(|m| m.first_zone != 0) || ms.windows(2).any(|w| w[0].first_zone > w[1].first_zone)) {
        return Err(format!("RAM.KMP in {} keeps its zones in an order the app cannot read safely yet. You can still organise the set without changing its samples.", set_name(set)));
    }
    Ok(())
}

fn check_map(src: &SetIndex) -> Result<(), String> {
    for (i, reason) in &src.unreadable {
        let rel = &src.files[*i].rel;
        if classify(rel) == FileClass::Kmp {
            return Err(format!("{rel} in {} could not be read ({reason}). Repair the file and reopen the set.", set_name(src)));
        }
    }
    if src.kmp_file.is_none() && src.files.iter().any(|f| classify(&f.rel) == FileClass::Pcm) {
        return Err(format!("{} has PCM files but MULTISMP/RAM.KMP is missing. Restore it and reopen the set.", set_name(src)));
    }
    Ok(())
}

/// An unreadable bank leaves an empty slot in the graph. Check those slots too,
/// while allowing unrelated broken banks and genuinely empty slots.
pub(crate) fn check_donor(set: &SetIndex, items: &[String]) -> Result<(), String> {
    let check_bank = |bank: &str| {
        for (i, _) in &set.unreadable {
            let rel = &set.files[*i].rel;
            let stem = std::path::Path::new(rel).file_stem().and_then(|s| s.to_str());
            if classify(rel) == FileClass::Sounds && stem.is_some_and(|s| s.eq_ignore_ascii_case(bank)) {
                return Err(format!("{rel} in {} could not be read. Repair the bank and reopen the set.", set_name(set)));
            }
        }
        Ok(())
    };
    let mut needed = Vec::new();
    for id in items {
        match set.parse_id(id) {
            Some(NodeRef::Sound(i)) => needed.push(i),
            Some(NodeRef::File(t)) => {
                for e in set.empty_refs.iter().filter(|e| e.tree == t) {
                    check_bank(set.model.sound_banks()[e.bank].name)?;
                }
                for e in set.uses_of(NodeRef::File(t)) {
                    if let NodeRef::Sound(i) = set.node_ref(e.node) {
                        needed.push(i);
                    }
                }
            }
            _ => {
                if let Some((bank, _)) = id.strip_prefix("sound:").and_then(|s| s.split_once('/')) {
                    check_bank(bank)?;
                }
            }
        }
    }
    if !needed.is_empty() {
        check_map(set)?;
    }
    for i in needed {
        let sound = &set.sounds[i];
        if sound.scan.error.is_some() {
            return Err(format!("A sound in {} in {} could not be read. Repair the bank and reopen the set.", set.files[sound.file].rel, set_name(set)));
        }
    }
    Ok(())
}

/// A failed scan looks like an empty dependency list. Never use it to decide what can go.
pub(crate) fn check_pruning(pool: &Pool<'_>) -> Result<(), String> {
    let src = pool.src;
    check_map(src)?;
    check_zone_order(src)?;
    check_keymaps(pool, 0, &mut HashMap::new(), |_| true)?;
    for (i, reason) in &src.unreadable {
        let rel = &src.files[*i].rel;
        if classify(rel) == FileClass::Sounds {
            return Err(format!("Cannot remove samples because {rel} could not be read ({reason}). Repair the file and reopen the set."));
        }
    }
    if let Some(sound) = src.sounds.iter().find(|s| s.scan.error.is_some()) {
        return Err(format!("Cannot remove samples because a sound in {} could not be read. Repair the bank and reopen the set.", src.files[sound.file].rel));
    }
    Ok(())
}

/// Work out the sample tables for an edit state.
pub fn layout(pool: &Pool<'_>, st: &EditState) -> Layout {
    let src = pool.src;
    let merge = merge(pool, st);
    let mut out = Layout { merge, identity: true, ..Default::default() };
    let kmp = &src.kmp;
    out.kept = (kmp.samples.len(), kmp.multisamples.len(), kmp.drum_samples.len());
    let c = st.cleanup;

    if c.sample_addresses {
        for (i, s) in kmp.samples.iter().enumerate() {
            let real = plain_address(src, &s.pcm_id);
            if let Some(a) = real.filter(|a| *a != s.address) {
                out.address_fixes.insert(i as u32, a);
            }
        }
    }
    if !(c.unlinked || c.unassigned || !st.freed.is_empty()) {
        return out;
    }
    if let Err(e) = check_pruning(pool) {
        out.merge.errors.push(e);
        return out;
    }
    // What encrypted MG sounds use can't be read, so in a set with MG content the two cleanup
    // options stay off, and deleting plain sounds with their samples removes only records that
    // are plain through and through: every sample they play has its audio in the set, unencrypted.
    // (MG multisamples play only MG samples: 735 of 735 in a real merged set, none mixed.) A PCM
    // file that loses plain audio keeps its encrypted entries byte for byte.
    let mg = src.has_encrypted();
    let (unlinked, unassigned) = if mg { (false, false) } else { (c.unlinked, c.unassigned) };
    let plain_smp: Vec<bool> = kmp
        .samples
        .iter()
        .map(|s| {
            !mg || src.pcm_by_id.get(&s.pcm_id).is_some_and(|loc| !src.pcm_files[loc.file as usize].scan.entries[loc.entry as usize].encrypted)
        })
        .collect();
    let plain = |s: u32| s == u32::MAX || plain_smp.get(s as usize).copied().unwrap_or(false);

    // what the sounds of the edited set use (numbers as in the source tables)
    let (mut used_ms, mut used_ds) = (vec![false; kmp.multisamples.len()], vec![false; kmp.drum_samples.len()]);
    let mut mark = |ms: &mut dyn Iterator<Item = u32>, ds: &mut dyn Iterator<Item = u32>| {
        ms.for_each(|j| used_ms.get_mut(j as usize).into_iter().for_each(|x| *x = true));
        ds.for_each(|d| used_ds.get_mut(d as usize).into_iter().for_each(|x| *x = true));
    };
    for held in st.slots.iter().flatten().flatten() {
        let (set, home) = pool.sound_home(st, held.sound);
        let scan = &pool.set(set).sounds[home].scan;
        if set == 0 {
            mark(&mut scan.multisamples.iter().copied(), &mut scan.drum_samples.iter().copied());
        } else {
            // an imported sound uses the records its IDs found here
            mark(&mut scan.multisamples.iter().filter_map(|&j| out.merge.ms_map.get(&(set, j)).copied()), &mut scan.drum_samples.iter().filter_map(|&d| out.merge.drum_map.get(&(set, d)).copied()));
        }
    }
    // entries the organiser does not manage stay in their files, so what they use stays too
    for s in src.sounds.iter().filter(|s| s.shadowed || s.bank.is_none() || s.scan.slot.is_none()) {
        mark(&mut s.scan.multisamples.iter().copied(), &mut s.scan.drum_samples.iter().copied());
    }
    // which unused ones may go: all of them, or only those of sounds deleted with what they used
    let (mut may_ms, mut may_ds) = (vec![unlinked; kmp.multisamples.len()], vec![unlinked; kmp.drum_samples.len()]);
    for &sound in &st.freed {
        let scan = &src.sounds[sound].scan;
        for &j in &scan.multisamples {
            may_ms[j as usize] = true;
        }
        for &d in &scan.drum_samples {
            may_ds[d as usize] |= kmp.drum_samples[d as usize].samples.iter().all(|&s| plain(s));
        }
    }
    let mut keep_ms = Vec::with_capacity(kmp.multisamples.len());
    let keep_ds: Vec<bool> = (0..kmp.drum_samples.len()).map(|d| used_ds[d] || !may_ds[d]).collect();

    // samples: played before, played after
    let n = kmp.samples.len();
    let (mut before, mut after) = (vec![false; n], vec![false; n]);
    for (j, m) in kmp.multisamples.iter().enumerate() {
        let Some(zones) = kmp.zones.get(m.first_zone as usize..m.end_zone as usize) else {
            out.merge.errors.push(format!(
                "RAM.KMP: multisample \"{}\" has an invalid zone range ({}..{} of {}). Repair the map or delete without dependent samples.",
                m.name.trim(), m.first_zone, m.end_zone, kmp.zones.len()
            ));
            return out;
        };
        keep_ms.push(used_ms[j] || !may_ms[j] || (!unlinked && !zones.iter().all(|&s| plain(s))));
        for &s in zones {
            let s = s as usize;
            if s < n {
                before[s] = true;
                after[s] |= keep_ms[j];
            }
        }
    }
    for (d, rec) in kmp.drum_samples.iter().enumerate() {
        for &s in rec.samples.iter().filter(|&&s| (s as usize) < n) {
            before[s as usize] = true;
            after[s as usize] |= keep_ds[d];
        }
    }
    // an imported multisample or drum sample may play a sample that was already here
    for &i in out.merge.sample_map.values() {
        if let Some(x) = after.get_mut(i as usize) {
            *x = true;
        }
    }
    let keep_smp: Vec<bool> = (0..n).map(|s| after[s] || (!before[s] && !unassigned) || !plain_smp[s]).collect();

    let number = |keep: &[bool]| -> (Vec<Option<u32>>, usize) {
        let mut next = 0u32;
        let map = keep.iter().map(|&k| k.then(|| { next += 1; next - 1 })).collect();
        (map, next as usize)
    };
    let (samples, ks) = number(&keep_smp);
    let (multisamples, km) = number(&keep_ms);
    let (drum_samples, kd) = number(&keep_ds);
    let nothing_removed = (ks, km, kd) == out.kept;

    // audio: of removed samples (unless another record that stays has the same ID), and, with
    // "not assigned", entries no sample record names
    let staying: HashSet<[u8; 8]> = kmp.samples.iter().zip(&keep_smp).filter(|x| *x.1).map(|x| x.0.pcm_id).collect();
    out.dead_audio = kmp.samples.iter().zip(&keep_smp).filter(|x| !*x.1 && !staying.contains(&x.0.pcm_id)).map(|x| x.0.pcm_id).collect();
    if unassigned {
        let mut named: HashSet<[u8; 8]> = kmp.samples.iter().map(|s| s.pcm_id).collect();
        named.extend(out.merge.samples.iter().map(|&(set, s)| pool.set(set).kmp.samples[s as usize].pcm_id));
        for id in src.pcm_files.iter().flat_map(|f| &f.scan.entries).filter(|e| e.is_sample).filter_map(|e| e.sample_id) {
            if !named.contains(&id) && out.dead_audio.insert(id) {
                out.orphan_audio += 1;
            }
        }
    }
    if !nothing_removed {
        out.identity = false;
        out.kept = (ks, km, kd);
        (out.samples, out.multisamples, out.drum_samples) = (samples, multisamples, drum_samples);
        out.address_fixes.retain(|s, _| keep_smp[*s as usize]);
    }
    out
}

/// Bytes of sample memory the removed audio takes: `(sample size, preload)` as the keyboard counts.
pub fn freed_memory(src: &SetIndex, l: &Layout) -> (u64, u64) {
    src.pcm_files.iter().flat_map(|f| &f.scan.entries).filter(|e| e.is_sample && l.drops(e)).fold((0, 0), |a, e| {
        let (size, preload) = src.model.pcm_cost(e.payload_len as u64);
        (a.0 + size, a.1 + preload)
    })
}

// ---------------------------------------------------------------- the edited view

/// The tables the index is built from, as the layout leaves them. `files` gets an entry for
/// every file an import creates.
pub fn view(l: &Layout, pool: &Pool<'_>, kmp_file: &mut Option<usize>, files: &mut Vec<FileSig>) -> (KmpScan, Vec<PcmFile>) {
    let src = pool.src;
    let m = &l.merge;
    let old = &src.kmp;
    let mut kmp = KmpScan { korf: old.korf.clone(), stamp: old.stamp.clone(), inconsistency: old.inconsistency.clone(), older_format: old.older_format, ..Default::default() };
    let fixed = |i: usize| {
        let mut rec = old.samples[i].clone();
        if let Some(&a) = l.address_fixes.get(&(i as u32)) {
            rec.address = a;
        }
        rec
    };
    if l.identity {
        kmp.samples = (0..old.samples.len()).map(fixed).collect();
        kmp.zones = old.zones.clone();
        kmp.multisamples = old.multisamples.clone();
        kmp.drum_samples = old.drum_samples.clone();
    } else {
        let sample = |s: u32| l.samples.get(s as usize).copied().flatten().unwrap_or(u32::MAX);
        kmp.samples = (0..old.samples.len()).filter(|&i| l.samples[i].is_some()).map(fixed).collect();
        for (j, rec) in old.multisamples.iter().enumerate().filter(|(j, _)| l.multisamples[*j].is_some()) {
            let _ = j;
            let first = kmp.zones.len() as u32;
            kmp.zones.extend((rec.first_zone..rec.end_zone.min(old.zones.len() as u32)).map(|z| sample(old.zones[z as usize])));
            kmp.multisamples.push(MultisampleScan { name: rec.name.clone(), id: rec.id, first_zone: first, end_zone: kmp.zones.len() as u32 });
        }
        kmp.drum_samples = old.drum_samples.iter().enumerate().filter(|(d, _)| l.drum_samples[*d].is_some()).map(|(_, rec)| DrumSampleScan { id: rec.id, samples: rec.samples.map(|s| if s == u32::MAX { s } else { sample(s) }) }).collect();
    }
    // audio that leaves; a file left with nothing is gone
    let mut pcm_files: Vec<PcmFile> = (*src.pcm_files).clone();
    if !l.dead_audio.is_empty() {
        for file in &mut pcm_files {
            let before = file.scan.entries.len();
            file.scan.entries.retain(|e| !l.drops(e));
            file.scan.korf.entries = file.scan.entries.len() as u32;
            if file.scan.entries.len() != before {
                file.scan.korf.bad_checks.clear(); // rebuilt when written
            }
        }
        pcm_files.retain(|f| !f.scan.entries.is_empty() || src.pcm_files.iter().any(|o| o.file == f.file && o.scan.entries.is_empty()));
    }

    // imports: appended after everything that stays
    let sample_of = |set: usize, s: u32| m.sample_map.get(&(set, s)).and_then(|&pre| l.sample(src, pre)).unwrap_or(u32::MAX);
    for (k, &(set, s)) in m.samples.iter().enumerate() {
        let mut rec = pool.set(set).kmp.samples[s as usize].clone();
        rec.address = m.addresses[k];
        kmp.samples.push(rec);
    }
    for &(set, j) in &m.multisamples {
        let donor = pool.set(set);
        let rec = &donor.kmp.multisamples[j as usize];
        let first = kmp.zones.len() as u32;
        for z in rec.first_zone..rec.end_zone.min(donor.kmp.zones.len() as u32) {
            kmp.zones.push(sample_of(set, donor.kmp.zones[z as usize]));
        }
        kmp.multisamples.push(MultisampleScan { name: rec.name.clone(), id: rec.id, first_zone: first, end_zone: kmp.zones.len() as u32 });
    }
    for &(set, d) in &m.drum_samples {
        let rec = &pool.set(set).kmp.drum_samples[d as usize];
        kmp.drum_samples.push(DrumSampleScan { id: rec.id, samples: rec.samples.map(|s| if s == u32::MAX { s } else { sample_of(set, s) }) });
    }
    if kmp_file.is_none() && !m.is_empty() {
        files.push(FileSig { rel: "MULTISMP/RAM.KMP".into(), size: 0, mtime: 0 });
        *kmp_file = Some(files.len() - 1);
        kmp.stamp = m.multisamples.first().or(m.drum_samples.first()).and_then(|&(set, _)| pool.set(set).kmp.stamp.clone());
    }
    for (number, list) in &m.files {
        let mut entries = Vec::with_capacity(list.len());
        for &k in list {
            let (set, s) = m.samples[k];
            let donor = pool.set(set);
            let Some(loc) = donor.pcm_by_id.get(&donor.kmp.samples[s as usize].pcm_id) else { continue };
            let mut e = donor.pcm_files[loc.file as usize].scan.entries[loc.entry as usize].clone();
            e.address = Some(m.addresses[k]);
            if src.own_stamp.is_some() {
                e.stamp = src.own_stamp.clone(); // restamped with this set's build when written
            }
            entries.push(e);
        }
        let size = entries.iter().map(|e| e.payload_len as u64).sum();
        files.push(FileSig { rel: pcm_rel(*number), size, mtime: 0 });
        pcm_files.push(PcmFile { file: files.len() - 1, scan: PcmFileScan { number: Some(*number), korf: KorfInfo { entries: entries.len() as u32, bad_checks: Vec::new() }, entries } });
    }
    pcm_files.sort_by_key(|p| p.scan.number.unwrap_or(u32::MAX));
    // a clash of PCM addresses that the edits resolved (Correct sample addresses) is gone
    if kmp.inconsistency.as_deref().is_some_and(|w| w.contains("claim PCM file")) {
        let mut seen = HashSet::with_capacity(kmp.samples.len());
        if kmp.samples.iter().all(|s| seen.insert(s.address)) {
            kmp.inconsistency = None;
        }
    }
    (kmp, pcm_files)
}

pub fn pcm_lookup(pcm_files: &[PcmFile]) -> HashMap<[u8; 8], PcmLoc> {
    pcm_lookup_for_samples(pcm_files, &[])
}

/// When a copy occupies a lower-numbered file than the original, prefer the
/// entry at the record's address. Otherwise keep the usual last entry per ID.
pub(crate) fn pcm_lookup_for_samples(pcm_files: &[PcmFile], samples: &[crate::scan::SampleScan]) -> HashMap<[u8; 8], PcmLoc> {
    let mut out = HashMap::<_, PcmLoc>::with_capacity(samples.len());
    let mut addresses = None;
    for (f, file) in pcm_files.iter().enumerate() {
        for (e, entry) in file.scan.entries.iter().enumerate() {
            if let Some(id) = entry.sample_id {
                if let Some(old) = out.get(&id) {
                    let wanted = addresses.get_or_insert_with(|| samples.iter().map(|s| (s.pcm_id, s.address)).collect::<HashMap<_, _>>());
                    let previous = &pcm_files[old.file as usize].scan.entries[old.entry as usize];
                    if wanted.get(&id).is_some_and(|&a| previous.address == Some(a) && entry.address != Some(a)) {
                        continue;
                    }
                }
                out.insert(id, PcmLoc { file: f as u32, entry: e as u32 });
            }
        }
    }
    out
}

// ---------------------------------------------------------------- the files

fn read(set: &SetIndex, rel: &str) -> Result<Vec<u8>, String> {
    std::fs::read(set.root.join(rel)).map_err(|e| format!("{}: {e}", set.root.join(rel).display()))
}

fn kmp_of(set: &SetIndex) -> Result<Option<(Vec<u8>, String)>, String> {
    match set.kmp_file {
        Some(f) => Ok(Some((read(set, &set.files[f].rel)?, set.files[f].rel.clone()))),
        None => Ok(None),
    }
}

fn parse_kmp(bytes: &[u8], what: &str) -> Result<(KorfFile<'static>, Kmp), String> {
    let file = KorfFile::parse(bytes).map_err(|e| format!("{what}: {e}"))?.into_owned();
    let entry = file.entries.first().ok_or_else(|| format!("{what}: no multisample table"))?;
    let kmp = Kmp::parse(&entry.data().map_err(|e| format!("{what}: {e}"))?).map_err(|e| format!("{what}: {e}"))?;
    Ok((file, kmp))
}

/// `RAM.KMP` as the layout leaves it: the records that stay, renumbered if any were removed, and
/// the imported records appended. A record that stays changes only in the indices it holds.
pub fn kmp_bytes(pool: &Pool<'_>, l: &Layout) -> Result<Vec<u8>, String> {
    let m = &l.merge;
    let src = pool.src;
    let sets: Vec<usize> = {
        let mut s: Vec<usize> = m.multisamples.iter().chain(&m.drum_samples).chain(&m.samples).map(|x| x.0).collect();
        s.sort_unstable();
        s.dedup();
        s
    };
    let mut donors: HashMap<usize, (KorfFile<'static>, Kmp)> = HashMap::new();
    for &set in &sets {
        let (bytes, rel) = kmp_of(pool.set(set))?.ok_or_else(|| format!("{} has no RAM.KMP", set_name(pool.set(set))))?;
        donors.insert(set, parse_kmp(&bytes, &rel)?);
    }
    let (mut file, own) = match kmp_of(src)? {
        Some((bytes, rel)) => parse_kmp(&bytes, &rel)?,
        None => {
            // a set without samples: start from the first donor's file, with empty tables
            let (file, kmp) = sets.first().and_then(|s| donors.get(s)).ok_or("nothing to build RAM.KMP from")?.clone();
            (file, Kmp { header: kmp.header, pad: kmp.pad, samples: Vec::new(), drums: Vec::new(), zones: Vec::new(), multisamples: Vec::new() })
        }
    };
    let mut out = if l.identity {
        own
    } else {
        // the reference's delete_multisamples: drop, then renumber every index
        let sample = |s: u32| l.samples.get(s as usize).copied().flatten().unwrap_or(kmp::NONE);
        let mut out = Kmp { header: own.header, pad: own.pad, samples: Vec::new(), drums: Vec::new(), zones: Vec::new(), multisamples: Vec::new() };
        out.samples = own.samples.iter().enumerate().filter(|(i, _)| l.samples.get(*i).copied().flatten().is_some()).map(|(_, r)| *r).collect();
        for j in (0..own.multisamples.len()).filter(|&j| l.multisamples.get(j).copied().flatten().is_some()) {
            let mut rec = own.multisamples[j];
            let first = u16::try_from(out.zones.len()).map_err(|_| "too many zones for RAM.KMP")?;
            rec[34..36].copy_from_slice(&first.to_be_bytes());
            for z in own.ms_zone_range(j) {
                let mut zone = *own.zones.get(z).ok_or("RAM.KMP: a multisample's zones are missing")?;
                if let Some(s) = own.zone_sample(z) {
                    zone[..4].copy_from_slice(&sample(s).to_be_bytes());
                }
                out.zones.push(zone);
            }
            out.multisamples.push(rec);
        }
        for d in (0..own.drums.len()).filter(|&d| l.drum_samples.get(d).copied().flatten().is_some()) {
            let mut rec = own.drums[d];
            for (o, old) in kmp::DRUM_REFS.into_iter().zip(own.drum_sample_refs(d)) {
                if let Some(s) = old {
                    rec[o..o + 4].copy_from_slice(&sample(s).to_be_bytes());
                }
            }
            out.drums.push(rec);
        }
        out
    };
    for (&s, &address) in &l.address_fixes {
        if let Some(rec) = l.sample(src, s).and_then(|i| out.samples.get_mut(i as usize)) {
            (rec[115], rec[116]) = address;
        }
    }
    let sample_of = |set: usize, s: u32| m.sample_map.get(&(set, s)).and_then(|&pre| l.sample(src, pre)).unwrap_or(kmp::NONE);
    for (k, &(set, s)) in m.samples.iter().enumerate() {
        let mut rec = *donors[&set].1.samples.get(s as usize).ok_or("a sample to import is missing from its RAM.KMP")?;
        (rec[115], rec[116]) = m.addresses[k];
        out.samples.push(rec);
    }
    for &(set, j) in &m.multisamples {
        let donor = &donors[&set].1;
        let mut rec = *donor.multisamples.get(j as usize).ok_or("a multisample to import is missing from its RAM.KMP")?;
        let first = u16::try_from(out.zones.len()).map_err(|_| "too many zones for RAM.KMP")?;
        for z in donor.ms_zone_range(j as usize) {
            let mut zone = *donor.zones.get(z).ok_or("a multisample to import has zones missing from its RAM.KMP")?;
            if let Some(s) = donor.zone_sample(z) {
                zone[..4].copy_from_slice(&sample_of(set, s).to_be_bytes());
            }
            out.zones.push(zone);
        }
        rec[34..36].copy_from_slice(&first.to_be_bytes());
        out.multisamples.push(rec);
    }
    for &(set, d) in &m.drum_samples {
        let donor = &donors[&set].1;
        let mut rec = *donor.drums.get(d as usize).ok_or("a drum sample to import is missing from its RAM.KMP")?;
        for (o, old) in kmp::DRUM_REFS.into_iter().zip(donor.drum_sample_refs(d as usize)) {
            if let Some(s) = old {
                rec[o..o + 4].copy_from_slice(&sample_of(set, s).to_be_bytes());
            }
        }
        out.drums.push(rec);
    }
    // every link must hold; addresses only have to be no worse than they were: a set that came
    // with two samples claiming one PCM slot can still be added to (Correct sample addresses fixes it)
    out.validate_links().map_err(|e| format!("the new RAM.KMP is not consistent: {e}"))?;
    let before = match kmp_of(src)? {
        Some((bytes, rel)) => parse_kmp(&bytes, &rel)?.1.address_clashes(),
        None => Vec::new(),
    };
    if let Some(&(f, slot)) = out.address_clashes().iter().find(|a| !before.contains(a)) {
        return Err(format!("the new RAM.KMP would have two samples claiming PCM file {} slot {slot}", f as u32 + 1));
    }
    let raw = out.build().map_err(|e| e.to_string())?;
    file.entries[0].set_data(raw, Some(false)).map_err(|e| e.to_string())?;
    file.build().map_err(|e| e.to_string())
}

/// A PCM file of the source set without the audio that is removed. The entries that stay keep
/// their addresses (gaps in slot numbers are normal in keyboard-written files).
pub fn pruned_pcm_bytes(src: &SetIndex, rel: &str, dead: &HashSet<[u8; 8]>) -> Result<Vec<u8>, String> {
    let path = src.root.join(rel);
    let file = std::fs::File::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    // SAFETY: read-only mapping of a file of the source set, which is never written; dropped
    // before this function returns.
    let map = unsafe { memmap2::Mmap::map(&file) }.map_err(|e| format!("{}: {e}", path.display()))?;
    let mut parsed = KorfFile::parse(&map).map_err(|e| format!("{rel}: {e}"))?;
    // encrypted MG entries always stay, exactly as they are
    parsed.entries.retain(|e| e.encrypted() || !e.field(tag::SAMPLE_ID).and_then(|f| <[u8; 8]>::try_from(f).ok()).is_some_and(|id| dead.contains(&id)));
    parsed.build().map_err(|e| format!("{rel}: {e}"))
}

/// A KORF file rebuilt as it is, which gives every directory entry its right check value.
pub fn resealed_bytes(src: &SetIndex, rel: &str) -> Result<Vec<u8>, String> {
    let bytes = read(src, rel)?;
    KorfFile::parse(&bytes).map_err(|e| format!("{rel}: {e}"))?.build().map_err(|e| format!("{rel}: {e}"))
}

/// One new `RAMnn.PCM`: the audio of the appended samples in `list`, each at its new address and
/// stamped with this set's build.
pub fn pcm_bytes(pool: &Pool<'_>, m: &Merge, number: u32, list: &[usize]) -> Result<Vec<u8>, String> {
    // every donor PCM file that holds one of these samples, mapped once
    let mut wanted: BTreeMap<(usize, u32), Vec<(usize, u32)>> = BTreeMap::new(); // (set, pcm file) → (appended sample, entry)
    for &k in list {
        let (set, s) = m.samples[k];
        let donor = pool.set(set);
        let rec = &donor.kmp.samples[s as usize];
        let loc = donor.pcm_by_id.get(&rec.pcm_id).ok_or_else(|| format!("sample \"{}\" has no audio", rec.name.trim()))?;
        wanted.entry((set, loc.file)).or_default().push((k, loc.entry));
    }
    let mut maps = Vec::with_capacity(wanted.len());
    for &(set, f) in wanted.keys() {
        let donor = pool.set(set);
        let path = donor.root.join(&donor.files[donor.pcm_files[f as usize].file].rel);
        let file = std::fs::File::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        // SAFETY: read-only mapping of a file in a set that is open for reading only; dropped
        // before this function returns.
        maps.push(unsafe { memmap2::Mmap::map(&file) }.map_err(|e| format!("{}: {e}", path.display()))?);
    }
    let parsed: Vec<KorfFile<'_>> = maps.iter().map(|b| KorfFile::parse(b).map_err(|e| e.to_string())).collect::<Result<_, _>>()?;
    let own = pool.src.own_stamp.as_deref().and_then(|s| latin1_encode(s).ok());
    let mut entries: Vec<Option<Entry<'_>>> = vec![None; list.len()];
    let place: HashMap<usize, usize> = list.iter().enumerate().map(|(i, &k)| (k, i)).collect();
    for (file, hits) in parsed.iter().zip(wanted.values()) {
        for &(k, e) in hits {
            let mut entry = file.entries.get(e as usize).cloned().ok_or("a sample to import is missing from its PCM file")?;
            let kind = entry.kind().unwrap_or(6);
            let (pcm_file, slot) = m.addresses[k];
            entry.set_field(tag::ADDRESS, vec![kind, pcm_file, slot]);
            if let Some(stamp) = own.as_ref().filter(|s| entry.field(tag::HISTORY).is_some_and(|h| h != s.as_slice())) {
                entry.set_field(tag::HISTORY, stamp.clone());
            }
            entries[place[&k]] = Some(entry);
        }
    }
    let template = parsed.first().ok_or("no samples to write")?;
    debug_assert_eq!(pcm_rel(number), pcm_rel(m.addresses[list[0]].0 as u32 + 1));
    KorfFile {
        header_id: template.header_id,
        header_payload: template.header_payload.clone(),
        dir_chunk_id: template.dir_chunk_id,
        entries: entries.into_iter().collect::<Option<Vec<_>>>().ok_or("a sample to import was not found")?,
        kbeg_present: template.kbeg_present,
    }
    .build()
    .map_err(|e| e.to_string())
}

//! The set index: a parallel scan of a `.KST` folder (cached per file by size + modification
//! time), turned into items, a reference graph in both directions, memory figures and a problems
//! list. Read-only: opening a set never writes inside it. The cache lives in the user's local
//! application data folder.

use crate::problems::{self, Problem};
use crate::scan::{self, FileClass, FileScan, FileSig, KmpIds, KmpScan, KorfInfo, MetaDir, PcmFileScan, SoundScan, TreeKind, TreeScan};
use pa5x_format::model::{self, KeyboardModel};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

/// Bump when any scan structure or scanning rule changes, so old caches are ignored.
const CACHE_VERSION: u32 = 9;

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("{0} is not a folder")]
    NotAFolder(PathBuf),
    #[error("{0} does not look like a set (no SOUND, STYLE, PCM or MULTISMP folder)")]
    NotASet(PathBuf),
    #[error("{path}: {source}")]
    Io { path: PathBuf, source: std::io::Error },
}

#[derive(Debug, Clone)]
pub struct OpenOptions {
    pub use_cache: bool,
    /// Where cache files go; `None` = the default per-user folder.
    pub cache_dir: Option<PathBuf>,
}

impl Default for OpenOptions {
    fn default() -> Self {
        OpenOptions { use_cache: true, cache_dir: None }
    }
}

/// Where the time went when opening a set, in milliseconds.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Timings {
    pub walk_ms: f64,
    pub cache_load_ms: f64,
    pub scan_ms: f64,
    pub cache_save_ms: f64,
    pub build_ms: f64,
    pub total_ms: f64,
    pub files: usize,
    pub scanned: usize,
    pub from_cache: usize,
    /// Bytes of the files that had to be scanned.
    pub scanned_bytes: u64,
    /// Scan work per kind of file: `(kind, files, summed thread time in ms)`.
    pub scan_by_kind: Vec<(&'static str, usize, f64)>,
}

#[derive(Clone)]
pub struct TreeItem {
    pub file: usize,
    /// This item's index in the set as it is on disk (`Workspace::source`). Edits never change it.
    pub source: usize,
    /// Path on disk in the source set; the stable part of the item's ID.
    pub origin: String,
    /// Folder the file is in, relative to the set, as on disk (`STYLE/ARMANI`).
    pub folder: String,
    /// File name without extension, as on disk (percent-escaped).
    pub stem: String,
    /// Extension including the dot (`.stg`).
    pub ext: String,
    pub kind: TreeKind,
    /// Bank folder relative to the category folder (`ARMANI`), in display form.
    pub bank: String,
    /// Display name: the file name without extension, percent-escapes decoded.
    pub name: String,
    /// 1-based position in the bank (`metadir.json` order, then alphabetical).
    pub order: u32,
    pub scan: TreeScan,
}

#[derive(Clone)]
pub struct SoundItem {
    pub file: usize,
    /// This sound's index in the set as it is on disk. A copy shares it with its original.
    pub source: usize,
    /// Stable ID: where the sound is in the source set (`sound:USER03/12`); copies add a suffix.
    pub id: String,
    /// Index into the model's sound banks, if the file is one of them.
    pub bank: Option<usize>,
    pub bank_name: String,
    /// Position of the entry inside the bank file.
    pub entry: u32,
    /// Another entry later in the same bank claims the same slot; this one cannot be selected.
    pub shadowed: bool,
    pub scan: SoundScan,
}

#[derive(Clone)]
pub struct PcmFile {
    pub file: usize,
    pub scan: PcmFileScan,
}

#[derive(Clone)]
pub struct SongItem {
    pub file: usize,
    pub bank: String,
    pub name: String,
    pub pos: u32,
}

/// Where a sample's audio is: PCM file (index into [`SetIndex::pcm_files`]) and entry.
#[derive(Debug, Clone, Copy)]
pub struct PcmLoc {
    pub file: u32,
    pub entry: u32,
}

/// One item of a set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NodeRef {
    /// Style, keyboard set, pad or chord sequence file (index into [`SetIndex::trees`]).
    File(usize),
    Sound(usize),
    Multisample(usize),
    DrumSample(usize),
    Sample(usize),
    Song(usize),
}

/// A reference between two items. In `uses` lists `node` is the target, in `used_by` lists the
/// source.
#[derive(Debug, Clone)]
pub struct Edge {
    pub node: u32,
    /// At least one of the referring parts can make a sound.
    pub sounding: bool,
    /// File → sound: indices of the file's parts that select it. Multisample → sample: zones.
    pub via: Vec<u32>,
}

/// Parts of a file that select a user slot holding no sound.
#[derive(Debug, Clone)]
pub struct EmptyRef {
    pub tree: usize,
    pub bank: usize,
    pub slot: u8,
    pub parts: Vec<u32>,
    pub sounding: bool,
}

#[derive(Debug, Clone, Copy, Default, Serialize, PartialEq, Eq)]
pub struct Memory {
    pub samples: u64,
    pub sample_bytes: u64,
    pub preload_bytes: u64,
    pub multisamples: u64,
    pub drum_samples: u64,
    pub pcm_files: u64,
    pub pcm_chunks: u64,
}

pub struct SetIndex {
    pub root: PathBuf,
    pub model: &'static dyn KeyboardModel,
    pub files: Vec<FileSig>,
    /// Styles, keyboard sets, pads and chord sequences, in display order.
    pub trees: Vec<TreeItem>,
    /// User sounds and drum kits, in bank then entry order.
    pub sounds: Vec<SoundItem>,
    pub kmp: Arc<KmpScan>,
    pub kmp_file: Option<usize>,
    pub pcm_files: Arc<Vec<PcmFile>>,
    pub songs: Vec<SongItem>,
    /// Files that could not be read or parsed.
    pub unreadable: Vec<(usize, String)>,
    /// Directory check values of every KORF file.
    pub korf: Vec<(usize, KorfInfo)>,
    pub top_folders: Vec<String>,
    /// Every style, keyboard-set and pad bank folder in display order, including empty ones.
    /// Only filled for an edited view; a set on disk has no bank without files.
    pub bank_folders: Vec<(TreeKind, String)>,
    pub pcm_by_id: Arc<HashMap<[u8; 8], PcmLoc>>,
    pub sound_by_slot: HashMap<(usize, u8), usize>,
    /// Current path → tree index.
    pub tree_by_rel: HashMap<String, usize>,
    /// Source path → tree index (IDs are built from source paths).
    pub tree_by_origin: HashMap<String, usize>,
    pub uses: Vec<Vec<Edge>>,
    pub used_by: Vec<Vec<Edge>>,
    pub empty_refs: Vec<EmptyRef>,
    pub memory: Memory,
    /// The build stamp most PCM samples of this set carry.
    pub own_stamp: Option<String>,
    pub problems: Vec<Problem>,
}

#[derive(Serialize)]
struct CacheOut<'a> {
    version: u32,
    kmp: &'a Option<FileSig>,
    files: Vec<(&'a FileSig, &'a FileScan)>,
}

#[derive(Deserialize)]
struct CacheIn {
    version: u32,
    kmp: Option<FileSig>,
    files: Vec<(FileSig, FileScan)>,
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

fn io_err(path: &Path) -> impl FnOnce(std::io::Error) -> EngineError + '_ {
    move |source| EngineError::Io { path: path.to_path_buf(), source }
}

fn walk(root: &Path) -> Result<Vec<FileSig>, EngineError> {
    fn go(dir: &Path, rel: &str, out: &mut Vec<FileSig>) -> Result<(), EngineError> {
        for entry in std::fs::read_dir(dir).map_err(io_err(dir))? {
            let entry = entry.map_err(io_err(dir))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let child = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            let meta = entry.metadata().map_err(io_err(&entry.path()))?;
            if meta.is_dir() {
                go(&entry.path(), &child, out)?;
            } else {
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_nanos() as u64);
                out.push(FileSig { rel: child, size: meta.len(), mtime });
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    go(root, "", &mut out)?;
    out.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok(out)
}

fn default_cache_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("PA5X Set Manager")
        .join("cache")
}

fn cache_path(dir: &Path, root: &Path) -> PathBuf {
    let canonical = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let key = canonical.to_string_lossy().to_lowercase();
    // FNV-1a: stable across builds, unlike the standard library's hasher
    let hash = key.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3));
    dir.join(format!("{hash:016x}.idx"))
}

/// Create an empty set at `path` (which must not exist): a folder with every standard folder of
/// the keyboard, as a set must have them.
pub fn create_empty_set(path: &Path) -> Result<(), EngineError> {
    if path.exists() {
        return Err(EngineError::Io { path: path.to_path_buf(), source: std::io::Error::new(std::io::ErrorKind::AlreadyExists, "already exists") });
    }
    for folder in model::PA5X.standard_folders() {
        let dir = path.join(folder);
        std::fs::create_dir_all(&dir).map_err(io_err(&dir))?;
    }
    Ok(())
}

/// An empty set to start a new one from. It lives in the app's own data folder, never among the
/// user's sets: what the user builds in it only becomes a set with Save As New Set. Scratch sets
/// of earlier sessions are removed.
pub fn new_scratch_set(name: &str) -> Result<PathBuf, EngineError> {
    let base = default_cache_dir().with_file_name("new");
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    if let Ok(old) = std::fs::read_dir(&base) {
        for entry in old.filter_map(|e| e.ok()) {
            let age = entry.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok());
            if age.is_some_and(|a| a.as_secs() > 7 * 24 * 3600) {
                let _ = std::fs::remove_dir_all(entry.path()); // only empty folder trees we made
            }
        }
    }
    let clean: String = name.chars().map(|c| if matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c }).collect();
    let path = base.join(stamp.to_string()).join(format!("{}.KST", clean.trim().trim_end_matches('.')));
    create_empty_set(&path)?;
    Ok(path)
}

/// File name → display name: `%2A` becomes `*`.
pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())).flatten();
        match hex {
            Some(v) => {
                out.push(v);
                i += 3;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

/// Open a set: scan it (or load the cached scan) and build the index.
pub fn open_set(root: &Path, opts: &OpenOptions) -> Result<(SetIndex, Timings), EngineError> {
    let start = Instant::now();
    let mut timings = Timings::default();
    if !root.is_dir() {
        return Err(EngineError::NotAFolder(root.to_path_buf()));
    }
    let t = Instant::now();
    let files = walk(root)?;
    timings.walk_ms = ms(t);
    timings.files = files.len();
    let top_folders: Vec<String> = std::fs::read_dir(root)
        .map_err(io_err(root))?
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    if !["SOUND", "STYLE", "PCM", "MULTISMP"].iter().any(|f| top_folders.iter().any(|t| t.eq_ignore_ascii_case(f))) {
        return Err(EngineError::NotASet(root.to_path_buf()));
    }

    // ---- cached scans for unchanged files
    let t = Instant::now();
    let cache_file = opts.use_cache.then(|| cache_path(&opts.cache_dir.clone().unwrap_or_else(default_cache_dir), root));
    let kmp_sig = files.iter().find(|f| scan::classify(&f.rel) == FileClass::Kmp).cloned();
    let mut cached: HashMap<String, (FileSig, FileScan)> = HashMap::new();
    if let Some(bytes) = cache_file.as_ref().and_then(|p| std::fs::read(p).ok()) {
        if let Ok(c) = bincode::deserialize::<CacheIn>(&bytes) {
            if c.version == CACHE_VERSION {
                let kmp_same = c.kmp == kmp_sig;
                cached = c
                    .files
                    .into_iter()
                    // sound scans hold indices into RAM.KMP, so they are only good for the same KMP
                    .filter(|(sig, _)| kmp_same || scan::classify(&sig.rel) != FileClass::Sounds)
                    .map(|(sig, scan)| (sig.rel.clone(), (sig, scan)))
                    .collect();
            }
        }
    }
    let mut scans: Vec<Option<FileScan>> = files
        .iter()
        .map(|sig| match cached.remove(&sig.rel) {
            Some((old, scan)) if old == *sig => Some(scan),
            _ => None,
        })
        .collect();
    timings.cache_load_ms = ms(t);
    timings.from_cache = scans.iter().filter(|s| s.is_some()).count();

    // ---- scan what is new or changed; sound banks last, they need the KMP's IDs
    let t = Instant::now();
    let todo = |scans: &[Option<FileScan>], sounds: bool| -> Vec<usize> {
        (0..files.len())
            .filter(|&i| scans[i].is_none() && (scan::classify(&files[i].rel) == FileClass::Sounds) == sounds)
            .collect()
    };
    let mut by_kind: BTreeMap<&'static str, (usize, f64)> = BTreeMap::new();
    let mut run = |scans: &mut Vec<Option<FileScan>>, list: Vec<usize>, ids: &KmpIds| {
        let done: Vec<(usize, FileScan, f64)> = list
            .par_iter()
            .map(|&i| {
                let t = Instant::now();
                let s = scan::scan_file(root, &files[i], ids);
                (i, s, ms(t))
            })
            .collect();
        for (i, s, took) in done {
            let kind = match scan::classify(&files[i].rel) {
                FileClass::Tree(_) => "styles, keyboard sets, pads",
                FileClass::Sounds => "sound banks",
                FileClass::Pcm => "PCM files",
                FileClass::Kmp => "RAM.KMP",
                FileClass::Korf => "other KORF files",
                FileClass::Meta | FileClass::Other => "other files",
            };
            let e = by_kind.entry(kind).or_default();
            *e = (e.0 + 1, e.1 + took);
            scans[i] = Some(s);
        }
    };
    let first = todo(&scans, false);
    let second = todo(&scans, true);
    timings.scanned = first.len() + second.len();
    timings.scanned_bytes = first.iter().chain(&second).map(|&i| files[i].size).sum();
    run(&mut scans, first, &KmpIds::default());
    if !second.is_empty() {
        let ids = scans
            .iter()
            .find_map(|s| match s {
                Some(FileScan::Kmp(k)) => Some(KmpIds::new(k)),
                _ => None,
            })
            .unwrap_or_default();
        run(&mut scans, second, &ids);
    }
    let scans: Vec<FileScan> = scans.into_iter().map(|s| s.expect("every file scanned")).collect();
    timings.scan_ms = ms(t);
    timings.scan_by_kind = by_kind.into_iter().map(|(k, (n, t))| (k, n, t)).collect();

    // ---- save the cache when something was scanned (never inside the set)
    let t = Instant::now();
    if let (Some(path), true) = (&cache_file, timings.scanned > 0) {
        let out = CacheOut { version: CACHE_VERSION, kmp: &kmp_sig, files: files.iter().zip(&scans).collect() };
        if let (Ok(bytes), Some(dir)) = (bincode::serialize(&out), path.parent()) {
            let tmp = path.with_extension("tmp");
            // a failed cache write only costs time on the next open
            let _ = std::fs::create_dir_all(dir)
                .and_then(|_| std::fs::write(&tmp, bytes))
                .and_then(|_| std::fs::rename(&tmp, path));
        }
    }
    timings.cache_save_ms = ms(t);

    let t = Instant::now();
    let index = build(root, model::detect(root), files, scans, top_folders);
    timings.build_ms = ms(t);
    timings.total_ms = ms(start);
    Ok((index, timings))
}

fn build(root: &Path, model: &'static dyn KeyboardModel, files: Vec<FileSig>, scans: Vec<FileScan>, top_folders: Vec<String>) -> SetIndex {
    let mut metas: HashMap<String, MetaDir> = HashMap::new();
    let mut trees = Vec::new();
    let mut sounds: Vec<SoundItem> = Vec::new();
    let mut pcm_files = Vec::new();
    let mut songs = Vec::new();
    let mut unreadable = Vec::new();
    let mut korf = Vec::new();
    let (mut kmp, mut kmp_file) = (KmpScan::default(), None);

    for (i, scan) in scans.into_iter().enumerate() {
        let rel = &files[i].rel;
        let (dir, file) = rel.rsplit_once('/').unwrap_or(("", rel));
        let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
        match scan {
            FileScan::Tree(scan) => {
                let bank = dir.split_once('/').map_or("", |(_, b)| b);
                trees.push(TreeItem {
                    file: i,
                    source: 0,
                    origin: rel.clone(),
                    folder: dir.to_string(),
                    stem: stem.to_string(),
                    ext: file[stem.len()..].to_string(),
                    kind: scan.kind,
                    bank: percent_decode(bank),
                    name: percent_decode(stem),
                    order: 0,
                    scan,
                });
            }
            FileScan::Sounds(bank) => {
                korf.push((i, bank.korf));
                let index = model.bank_by_name(stem);
                for (entry, scan) in bank.sounds.into_iter().enumerate() {
                    sounds.push(SoundItem { file: i, source: 0, id: String::new(), bank: index, bank_name: stem.to_ascii_uppercase(), entry: entry as u32, shadowed: false, scan });
                }
            }
            FileScan::Pcm(scan) => {
                korf.push((i, scan.korf.clone()));
                pcm_files.push(PcmFile { file: i, scan });
            }
            FileScan::Kmp(scan) => {
                korf.push((i, scan.korf.clone()));
                kmp = scan;
                kmp_file = Some(i);
            }
            FileScan::Korf(scan) => {
                korf.push((i, scan.korf));
                for (pos, name) in scan.songs.into_iter().enumerate() {
                    songs.push(SongItem { file: i, bank: stem.to_string(), name, pos: pos as u32 });
                }
            }
            FileScan::Meta(m) => {
                metas.insert(dir.to_string(), m);
            }
            FileScan::Other => {}
            FileScan::Error(e) => unreadable.push((i, e)),
        }
    }

    // ---- display order: banks as the category's metadir lists them, files as the bank's does
    let position = |list: Option<&Vec<String>>, name: &str| list.and_then(|l| l.iter().position(|x| x == name)).unwrap_or(usize::MAX);
    let mut keyed: Vec<((u8, usize, String, usize, String), TreeItem)> = trees
        .into_iter()
        .map(|t| {
            let rel = &files[t.file].rel;
            let (dir, file) = rel.rsplit_once('/').unwrap_or(("", rel));
            let (top, bank) = dir.split_once('/').unwrap_or((dir, ""));
            let bank_pos = position(metas.get(top).map(|m| &m.subdirs), bank);
            let file_pos = position(metas.get(dir).map(|m| &m.files), file);
            ((t.kind as u8, bank_pos, dir.to_lowercase(), file_pos, file.to_lowercase()), t)
        })
        .collect();
    keyed.sort_by(|a, b| a.0.cmp(&b.0));
    let mut trees: Vec<TreeItem> = Vec::with_capacity(keyed.len());
    for (key, mut t) in keyed {
        let same_bank = trees.last().is_some_and(|p: &TreeItem| p.kind == t.kind && files[p.file].rel.rsplit_once('/').map(|x| x.0.to_lowercase()) == Some(key.2.clone()));
        t.order = if same_bank { trees.last().map_or(0, |p| p.order) + 1 } else { 1 };
        trees.push(t);
    }
    let bank_rank = |s: &SoundItem| (s.bank.unwrap_or(usize::MAX), s.bank_name.clone(), s.entry);
    sounds.sort_by_key(bank_rank);
    pcm_files.sort_by_key(|p| (p.scan.number.unwrap_or(u32::MAX), files[p.file].rel.clone()));

    // ---- identity: a sound's ID is its place in the source set
    let mut by_file_slot: HashMap<(usize, u8), usize> = HashMap::new();
    for i in 0..sounds.len() {
        let Some(slot) = sounds[i].scan.slot else { continue };
        if let Some(prev) = by_file_slot.insert((sounds[i].file, slot), i) {
            sounds[prev].shadowed = true; // the later entry wins, as in the reference tools
        }
    }
    for (i, s) in sounds.iter_mut().enumerate() {
        s.source = i;
        s.id = match s.scan.slot {
            Some(slot) if !s.shadowed => format!("sound:{}/{slot}", s.bank_name),
            _ => format!("sound:{}/@{}", s.bank_name, s.entry),
        };
    }
    for (i, t) in trees.iter_mut().enumerate() {
        t.source = i;
    }
    let pcm_by_id = crate::import::pcm_lookup_for_samples(&pcm_files, &kmp.samples);
    let mut index = SetIndex {
        root: root.to_path_buf(),
        model,
        files,
        trees,
        sounds,
        kmp: Arc::new(kmp),
        kmp_file,
        pcm_files: Arc::new(pcm_files),
        songs,
        unreadable,
        korf,
        top_folders,
        bank_folders: Vec::new(),
        pcm_by_id: Arc::new(pcm_by_id),
        sound_by_slot: HashMap::new(),
        tree_by_rel: HashMap::new(),
        tree_by_origin: HashMap::new(),
        uses: Vec::new(),
        used_by: Vec::new(),
        empty_refs: Vec::new(),
        memory: Memory::default(),
        own_stamp: None,
        problems: Vec::new(),
    };
    index.finish();
    index
}

impl SetIndex {
    /// Both lists are in walk order. At the first mismatch the earlier path is the
    /// added or removed file, or both paths agree and its size or mtime changed.
    pub(crate) fn check_unchanged(&self) -> Result<(), String> {
        let advice = "Save your work first. Reopen the set before exporting.";
        let now = walk(&self.root).map_err(|e| format!("{e}. {advice}"))?;
        let shell_file = |f: &FileSig| {
            let name = f.rel.rsplit('/').next().unwrap_or_default();
            name.eq_ignore_ascii_case("Thumbs.db") || name.eq_ignore_ascii_case("desktop.ini")
        };
        // Newly created shell files are irrelevant. Originals are still in the copy
        // plan, so they may change contents but must still exist.
        let mut before = self.files.iter();
        let mut after = now.iter().filter(|f| !shell_file(f) || self.files.binary_search_by(|old| old.rel.cmp(&f.rel)).is_ok());
        loop {
            match (before.next(), after.next()) {
                (None, None) => return Ok(()),
                (Some(a), Some(b)) if a == b || (a.rel == b.rel && shell_file(a)) => continue,
                (a, b) => {
                    let file = a.into_iter().chain(b).min_by_key(|f| &f.rel).unwrap();
                    return Err(format!("{} changed, was added or was removed on disk. {advice}", self.root.join(&file.rel).display()));
                }
            }
        }
    }

    /// Rebuild everything derived from the item lists: lookups, graph, memory, problems.
    /// Called after scanning, and again whenever edits produce a new view of the set.
    pub fn finish(&mut self) {
        self.sound_by_slot = self
            .sounds
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.shadowed)
            .filter_map(|(i, s)| Some(((s.bank?, s.scan.slot?), i)))
            .collect();
        self.tree_by_rel = self.trees.iter().enumerate().map(|(i, t)| (self.files[t.file].rel.clone(), i)).collect();
        self.tree_by_origin = self.trees.iter().enumerate().map(|(i, t)| (t.origin.clone(), i)).collect();
        self.build_graph();
        self.memory = self.compute_memory();
        self.own_stamp = problems::own_stamp(self);
        self.problems = problems::find(self);
    }

    /// Current path of a tree file, relative to the set.
    /// The set holds encrypted MG content (sounds, audio or files). What encrypted sounds use is
    /// unknown, so nothing on the sample side may be judged unused.
    pub fn has_encrypted(&self) -> bool {
        self.sounds.iter().any(|s| s.scan.encrypted)
            || self.trees.iter().any(|t| t.scan.encrypted)
            || self.pcm_files.iter().any(|f| f.scan.entries.iter().any(|e| e.encrypted))
    }

    pub fn tree_rel(&self, tree: usize) -> &str {
        &self.files[self.trees[tree].file].rel
    }

    pub fn node_count(&self) -> usize {
        self.trees.len() + self.sounds.len() + self.kmp.multisamples.len() + self.kmp.drum_samples.len() + self.kmp.samples.len() + self.songs.len()
    }

    /// Dense node number of an item (index into [`SetIndex::uses`] / [`SetIndex::used_by`]).
    pub fn node(&self, r: NodeRef) -> u32 {
        let (t, s, m, d, p) = (self.trees.len(), self.sounds.len(), self.kmp.multisamples.len(), self.kmp.drum_samples.len(), self.kmp.samples.len());
        (match r {
            NodeRef::File(i) => i,
            NodeRef::Sound(i) => t + i,
            NodeRef::Multisample(i) => t + s + i,
            NodeRef::DrumSample(i) => t + s + m + i,
            NodeRef::Sample(i) => t + s + m + d + i,
            NodeRef::Song(i) => t + s + m + d + p + i,
        }) as u32
    }

    pub fn node_ref(&self, node: u32) -> NodeRef {
        let mut n = node as usize;
        let sizes = [self.trees.len(), self.sounds.len(), self.kmp.multisamples.len(), self.kmp.drum_samples.len(), self.kmp.samples.len()];
        let kinds: [fn(usize) -> NodeRef; 5] = [NodeRef::File, NodeRef::Sound, NodeRef::Multisample, NodeRef::DrumSample, NodeRef::Sample];
        for (size, kind) in sizes.into_iter().zip(kinds) {
            if n < size {
                return kind(n);
            }
            n -= size;
        }
        NodeRef::Song(n)
    }

    pub fn uses_of(&self, r: NodeRef) -> &[Edge] {
        &self.uses[self.node(r) as usize]
    }

    pub fn users_of(&self, r: NodeRef) -> &[Edge] {
        &self.used_by[self.node(r) as usize]
    }

    /// The samples a multisample's zones play: `(sample index, zone numbers)`, by sample.
    pub fn multisample_samples(&self, j: usize) -> BTreeMap<u32, Vec<u32>> {
        let m = &self.kmp.multisamples[j];
        let mut out: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for z in m.first_zone..m.end_zone.min(self.kmp.zones.len() as u32) {
            let s = self.kmp.zones[z as usize];
            if (s as usize) < self.kmp.samples.len() {
                out.entry(s).or_default().push(z - m.first_zone);
            }
        }
        out
    }

    fn build_graph(&mut self) {
        let n = self.node_count();
        let mut uses: Vec<Vec<Edge>> = vec![Vec::new(); n];
        let mut empty_refs = Vec::new();

        // styles, keyboard sets and pads -> sounds, by bank and program number
        for (t, tree) in self.trees.iter().enumerate() {
            let mut found: BTreeMap<usize, (Vec<u32>, bool)> = BTreeMap::new();
            let mut empty: BTreeMap<(usize, u8), (Vec<u32>, bool)> = BTreeMap::new();
            for (p, part) in tree.scan.parts.iter().enumerate() {
                for &[msb, lsb, program] in &part.programs {
                    let Some(bank) = self.model.bank_from_midi(msb, lsb) else { continue }; // factory sound
                    let slot = match self.sound_by_slot.get(&(bank, program)) {
                        Some(&s) => found.entry(s).or_default(),
                        None => empty.entry((bank, program)).or_default(),
                    };
                    if slot.0.last() != Some(&(p as u32)) {
                        slot.0.push(p as u32);
                    }
                    slot.1 |= part.sounding();
                }
            }
            let from = self.node(NodeRef::File(t)) as usize;
            uses[from] = found.into_iter().map(|(s, (via, sounding))| Edge { node: self.node(NodeRef::Sound(s)), sounding, via }).collect();
            empty_refs.extend(empty.into_iter().map(|((bank, slot), (parts, sounding))| EmptyRef { tree: t, bank, slot, parts, sounding }));
        }
        // sounds -> multisamples and drum samples, by ID
        for (s, sound) in self.sounds.iter().enumerate() {
            let ms = sound.scan.multisamples.iter().map(|&j| NodeRef::Multisample(j as usize));
            let ds = sound.scan.drum_samples.iter().map(|&i| NodeRef::DrumSample(i as usize));
            uses[self.node(NodeRef::Sound(s)) as usize] = ms.chain(ds).map(|r| Edge { node: self.node(r), sounding: true, via: Vec::new() }).collect();
        }
        // multisamples -> zones -> samples
        for j in 0..self.kmp.multisamples.len() {
            uses[self.node(NodeRef::Multisample(j)) as usize] = self
                .multisample_samples(j)
                .into_iter()
                .map(|(s, zones)| Edge { node: self.node(NodeRef::Sample(s as usize)), sounding: true, via: zones })
                .collect();
        }
        // drum samples -> samples (4 layers, L/R)
        for (i, d) in self.kmp.drum_samples.iter().enumerate() {
            let mut samples: Vec<u32> = d.samples.iter().copied().filter(|&s| (s as usize) < self.kmp.samples.len()).collect();
            samples.sort_unstable();
            samples.dedup();
            uses[self.node(NodeRef::DrumSample(i)) as usize] =
                samples.into_iter().map(|s| Edge { node: self.node(NodeRef::Sample(s as usize)), sounding: true, via: Vec::new() }).collect();
        }

        let mut used_by: Vec<Vec<Edge>> = vec![Vec::new(); n];
        for (from, edges) in uses.iter().enumerate() {
            for e in edges {
                used_by[e.node as usize].push(Edge { node: from as u32, sounding: e.sounding, via: e.via.clone() });
            }
        }
        self.uses = uses;
        self.used_by = used_by;
        self.empty_refs = empty_refs;
    }

    /// Payload size of a sample's audio chunk, if the audio exists.
    pub fn sample_payload(&self, sample: usize) -> Option<u64> {
        let loc = self.pcm_by_id.get(&self.kmp.samples[sample].pcm_id)?;
        Some(self.pcm_files[loc.file as usize].scan.entries[loc.entry as usize].payload_len as u64)
    }

    fn compute_memory(&self) -> Memory {
        let mut m = Memory {
            samples: self.kmp.samples.len() as u64,
            multisamples: self.kmp.multisamples.len() as u64,
            drum_samples: self.kmp.drum_samples.len() as u64,
            pcm_files: self.pcm_files.len() as u64,
            ..Default::default()
        };
        for e in self.pcm_files.iter().flat_map(|f| &f.scan.entries).filter(|e| e.is_sample) {
            let (alloc, preload) = self.model.pcm_cost(e.payload_len as u64);
            m.sample_bytes += alloc;
            m.preload_bytes += preload;
            m.pcm_chunks += 1;
        }
        m
    }

    /// Every sample an item needs, directly or through sounds, multisamples and drum samples.
    pub fn samples_needed(&self, r: NodeRef) -> Vec<u32> {
        let first_sample = self.node(NodeRef::Sample(0));
        let last_sample = first_sample + self.kmp.samples.len() as u32;
        let mut seen = std::collections::HashSet::new();
        let mut stack = vec![self.node(r)];
        let mut out = Vec::new();
        while let Some(n) = stack.pop() {
            if !seen.insert(n) {
                continue;
            }
            if (first_sample..last_sample).contains(&n) {
                out.push(n - first_sample);
            }
            stack.extend(self.uses[n as usize].iter().map(|e| e.node));
        }
        out.sort_unstable();
        out
    }

    /// `(samples, sample bytes, preload bytes)` an item costs in keyboard memory.
    pub fn memory_cost(&self, r: NodeRef) -> (u64, u64, u64) {
        self.samples_needed(r).into_iter().fold((0, 0, 0), |a, s| {
            let (alloc, preload) = self.sample_payload(s as usize).map_or((0, 0), |n| self.model.pcm_cost(n));
            (a.0 + 1, a.1 + alloc, a.2 + preload)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_escapes_decode() {
        assert_eq!(percent_decode("Grand Piano Ped%2A"), "Grand Piano Ped*");
        assert_eq!(percent_decode("6%2F8 Irish"), "6/8 Irish");
        assert_eq!(percent_decode("100% live"), "100% live");
        assert_eq!(percent_decode("50%"), "50%");
    }

    #[test]
    fn cache_path_is_stable_and_outside_the_set() {
        let dir = Path::new("C:/cache");
        let a = cache_path(dir, Path::new("D:/Some/Set.KST"));
        assert_eq!(a, cache_path(dir, Path::new("D:/Some/Set.KST")));
        assert_ne!(a, cache_path(dir, Path::new("D:/Some/Other.KST")));
        assert!(a.starts_with(dir));
    }
}

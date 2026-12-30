//! Per-file scanning: what one file of a set contributes to the index.
//!
//! A [`FileScan`] depends only on the file's own bytes (sound banks also on `RAM.KMP`, whose IDs
//! they are matched against), so it can be cached by the file's size and modification time and
//! computed for many files in parallel. Nothing here keeps audio in memory: PCM files are
//! memory-mapped and only their directory and the 82-byte sample headers are read.

use pa5x_format::kmp::Kmp;
use pa5x_format::korf::{tag, KorfFile};
use pa5x_format::tree::Node;
use pa5x_format::{latin1_decode, midi, pcm, tree};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

/// Identity of a file for caching: path relative to the set (forward slashes), size, mtime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileSig {
    pub rel: String,
    pub size: u64,
    /// Modification time in nanoseconds since the Unix epoch.
    pub mtime: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum FileScan {
    Tree(TreeScan),
    Sounds(SoundBankScan),
    Pcm(PcmFileScan),
    Kmp(KmpScan),
    Korf(KorfScan),
    Meta(MetaDir),
    Other,
    Error(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TreeKind {
    Style,
    KeyboardSet,
    Pad,
    ChordSequence,
}

/// What a MIDI clip inside a tree file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Role {
    /// A track of a style element (`<Style>.stc/Main.ssn/<Element>.scn/<Track>.pdc`).
    StyleTrack,
    /// A part of one of a style's built-in keyboard sets.
    StyleKbdSet,
    /// One of the pads stored with a style.
    StylePad,
    /// A part of a keyboard set file.
    KbdSetPart,
    /// The clip of a pad file.
    PadTrack,
    /// `MFX.mid`: effect setup, selects no sound.
    Fx,
    Other,
}

/// One MIDI clip and the sounds it selects.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Part {
    pub role: Role,
    /// Element (`Var1`), keyboard set (`Keyboard Set 2: Name`) or pad (`Pad 3`).
    pub group: String,
    /// Track or part name (`Acc1`, `Upper1`), or the pad's name.
    pub name: String,
    pub notes: u32,
    pub muted: bool,
    /// Every sound selection with a full Bank Select: `[MSB, LSB, program]`, in file order.
    pub programs: Vec<[u8; 3]>,
}

impl Part {
    /// Can this part make a sound? A muted keyboard-set part and a style or pad track without
    /// notes cannot, so a reference from it to an empty slot is not a problem.
    pub fn sounding(&self) -> bool {
        match self.role {
            Role::StyleTrack | Role::StylePad | Role::PadTrack => self.notes > 0,
            Role::StyleKbdSet | Role::KbdSetPart => !self.muted,
            Role::Fx | Role::Other => true,
        }
    }

    pub fn label(&self) -> String {
        if self.group.is_empty() {
            self.name.clone()
        } else {
            format!("{} / {}", self.group, self.name)
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TreeScan {
    pub kind: TreeKind,
    /// `flat` / `nested` for keyboard sets; `ksa` / `scenes` / `none` for a style's keyboard sets.
    pub layout: String,
    pub tempo: Option<u16>,
    pub parts: Vec<Part>,
    /// MIDI clips that ended in the middle of an event.
    pub damaged_clips: u32,
    /// Not a readable tree file (encrypted MG content): listed and kept exactly as it is.
    #[serde(default)]
    pub encrypted: bool,
}

/// Check values of a KORF file's directory.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KorfInfo {
    pub entries: u32,
    /// Indices of entries whose stored check value is wrong.
    pub bad_checks: Vec<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SoundScan {
    pub slot: Option<u8>,
    pub bank_code: Option<u8>,
    pub name: String,
    pub chunk_id: [u8; 4],
    pub payload_len: u32,
    /// FNV-1a of the stored (compressed) data: two sounds with the same name, sizes and hash
    /// are the same sound.
    pub payload_hash: u64,
    pub raw_len: u32,
    pub stamp: Option<String>,
    /// RAM multisamples whose 8-byte ID occurs in the sound data (indices into the KMP table).
    pub multisamples: Vec<u32>,
    /// Drum samples whose 8-byte ID occurs in the sound data.
    pub drum_samples: Vec<u32>,
    /// Encrypted MG content: the data cannot be read, so what it uses is unknown. It is kept
    /// exactly as it is.
    pub encrypted: bool,
    /// IDs of drum samples that layers of a drum kit name although no `RAM.KMP` record has
    /// them. Loading such a kit on its own, the keyboard says some items were not found.
    pub missing_drum_samples: Vec<[u8; 8]>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SoundBankScan {
    pub korf: KorfInfo,
    pub sounds: Vec<SoundScan>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PcmEntryScan {
    /// Chunk id is `12020010`, a sample the keyboard counts in its memory figures.
    pub is_sample: bool,
    pub sample_id: Option<[u8; 8]>,
    /// Bytes 1 and 2 of tag 0: (file number − 1, slot).
    pub address: Option<(u8, u8)>,
    pub payload_len: u32,
    pub channels: u8,
    pub format: u8,
    pub rate: u16,
    pub frames: u32,
    pub header_error: Option<String>,
    pub stamp: Option<String>,
    /// Encrypted MG audio: counted in memory, never read or changed.
    pub encrypted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PcmFileScan {
    /// `nn` of `RAMnn.PCM`.
    pub number: Option<u32>,
    pub korf: KorfInfo,
    pub entries: Vec<PcmEntryScan>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SampleScan {
    pub name: String,
    pub pcm_id: [u8; 8],
    pub address: (u8, u8),
    pub rate: u16,
    pub root_key: u8,
    pub stereo: bool,
    pub compressed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MultisampleScan {
    pub name: String,
    pub id: [u8; 8],
    pub first_zone: u32,
    /// One past this multisample's last zone.
    pub end_zone: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DrumSampleScan {
    pub id: [u8; 8],
    /// 4 layers × (L, R) sample indices; `u32::MAX` = none.
    pub samples: [u32; 8],
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KmpScan {
    pub korf: KorfInfo,
    pub stamp: Option<String>,
    pub samples: Vec<SampleScan>,
    /// Sample index per zone; `u32::MAX` = empty zone.
    pub zones: Vec<u32>,
    pub multisamples: Vec<MultisampleScan>,
    pub drum_samples: Vec<DrumSampleScan>,
    /// What `Kmp::validate` found wrong, if anything.
    pub inconsistency: Option<String>,
    /// The older sample map (format 5, chunk `11050018`): readable, but the app doesn't write it.
    #[serde(default)]
    pub older_format: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KorfScan {
    pub korf: KorfInfo,
    /// Names of SongBook entries (`.SBD` files only).
    pub songs: Vec<String>,
}

/// `metadir.json`: display order of a folder's subfolders or files.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MetaDir {
    pub subdirs: Vec<String>,
    pub files: Vec<String>,
}

/// What kind of scan a path gets, decided from the path alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileClass {
    Tree(TreeKind),
    Sounds,
    Pcm,
    Kmp,
    Korf,
    Meta,
    Other,
}

pub fn classify(rel: &str) -> FileClass {
    let (dir, file) = rel.rsplit_once('/').unwrap_or(("", rel));
    let top = dir.split('/').next().unwrap_or("");
    let ext = file.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "stg" => FileClass::Tree(TreeKind::Style),
        "ksc" => FileClass::Tree(TreeKind::KeyboardSet),
        "pdc" => FileClass::Tree(TreeKind::Pad),
        "csc" => FileClass::Tree(TreeKind::ChordSequence),
        "pcg" if top.eq_ignore_ascii_case("SOUND") => FileClass::Sounds,
        "pcm" if top.eq_ignore_ascii_case("PCM") => FileClass::Pcm,
        "kmp" if rel.eq_ignore_ascii_case("MULTISMP/RAM.KMP") => FileClass::Kmp,
        "pcg" | "pcm" | "kmp" | "sbd" | "sbl" | "gbl" | "mpr" | "mtp" | "mxp" | "qtp" => FileClass::Korf,
        "json" if file.eq_ignore_ascii_case("metadir.json") => FileClass::Meta,
        _ => FileClass::Other,
    }
}

/// The multisample and drum-sample IDs of a set, for matching against sound data.
#[derive(Default)]
pub struct KmpIds {
    multisamples: HashMap<[u8; 8], u32>,
    drum_samples: HashMap<[u8; 8], u32>,
    /// Which first-two-byte prefixes any ID has; skips most hash lookups.
    prefix: Vec<bool>,
}

impl KmpIds {
    pub fn new(kmp: &KmpScan) -> Self {
        let mut ids = KmpIds { prefix: vec![false; 65536], ..Default::default() };
        // later records win on a duplicate ID, like the reference's dictionaries
        for (j, m) in kmp.multisamples.iter().enumerate() {
            ids.multisamples.insert(m.id, j as u32);
        }
        for (i, d) in kmp.drum_samples.iter().enumerate() {
            ids.drum_samples.insert(d.id, i as u32);
        }
        for id in ids.multisamples.keys().chain(ids.drum_samples.keys()) {
            ids.prefix[u16::from_be_bytes([id[0], id[1]]) as usize] = true;
        }
        ids
    }

    /// Indices of every multisample and drum sample whose ID occurs anywhere in `data`.
    fn find(&self, data: &[u8]) -> (Vec<u32>, Vec<u32>) {
        let (mut ms, mut ds) = (Vec::new(), Vec::new());
        if self.prefix.is_empty() {
            return (ms, ds);
        }
        for w in data.windows(8) {
            if !self.prefix[u16::from_be_bytes([w[0], w[1]]) as usize] {
                continue;
            }
            let key: [u8; 8] = w.try_into().expect("window of 8");
            if let Some(&j) = self.multisamples.get(&key) {
                ms.push(j);
            }
            if let Some(&i) = self.drum_samples.get(&key) {
                ds.push(i);
            }
        }
        ms.sort_unstable();
        ms.dedup();
        ds.sort_unstable();
        ds.dedup();
        (ms, ds)
    }
}

impl KmpIds {
    /// Drum samples a drum kit's layers name that are not in `RAM.KMP`.
    ///
    /// A kit's layer records sit in one table, 32 or 33 bytes each depending on the sound format,
    /// each ending with the 8-byte drum sample ID; byte 0 is 1 for a layer that is on. The table
    /// is found from the layers whose ID is known, so a kit needs two of those to be checked, and
    /// only the records between the first and the last known one are looked at.
    pub fn missing_drum_samples(&self, data: &[u8]) -> Vec<[u8; 8]> {
        let mut out: Vec<[u8; 8]> = Vec::new();
        if self.prefix.is_empty() {
            return out;
        }
        let known = |at: usize| data.get(at..at + 8).and_then(|w| <[u8; 8]>::try_from(w).ok()).filter(|k| self.drum_samples.contains_key(k));
        let hits: Vec<usize> = (0..data.len().saturating_sub(7)).filter(|&i| self.prefix[u16::from_be_bytes([data[i], data[i + 1]]) as usize] && known(i).is_some()).collect();
        // the record size is the one the distances between known layers are multiples of
        let fits = |stride: usize| hits.windows(2).filter(|w| (w[1] - w[0]) % stride == 0).count();
        let closest = hits.windows(2).map(|w| w[1] - w[0]).min();
        let stride = match (fits(32), fits(33)) {
            (0, 0) => return out,
            (a, b) if a > b => 32,
            (a, b) if b > a => 33,
            _ => match closest {
                Some(32) => 32,
                Some(33) => 33,
                _ => return out, // cannot tell
            },
        };
        if fits(stride) * 2 < hits.len() - 1 {
            return out; // the IDs are not in one regular table
        }
        let (first, last) = (hits[0], hits[hits.len() - 1]);
        for at in (first..=last).step_by(stride) {
            let Some(id) = data.get(at..at + 8).and_then(|w| <[u8; 8]>::try_from(w).ok()) else { break };
            let on = at + 8 >= stride && data[at + 8 - stride] == 1;
            if on && id != [0; 8] && id != [0xFF; 8] && !self.drum_samples.contains_key(&id) && !out.contains(&id) {
                out.push(id);
            }
        }
        out
    }
}

enum Data {
    Owned(Vec<u8>),
    Mapped(memmap2::Mmap),
}

impl std::ops::Deref for Data {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            Data::Owned(v) => v,
            Data::Mapped(m) => m,
        }
    }
}

fn load(path: &Path, size: u64) -> std::io::Result<Data> {
    if size >= 256 * 1024 {
        let file = std::fs::File::open(path)?;
        // SAFETY: the mapping is read-only and dropped before this function's caller returns.
        // A set being rewritten underneath us would at worst yield a parse error for this file.
        Ok(Data::Mapped(unsafe { memmap2::Mmap::map(&file)? }))
    } else {
        std::fs::read(path).map(Data::Owned)
    }
}

/// Scan one file. `ids` is needed for sound banks only.
pub fn scan_file(root: &Path, sig: &FileSig, ids: &KmpIds) -> FileScan {
    let class = classify(&sig.rel);
    if class == FileClass::Other {
        return FileScan::Other;
    }
    let data = match load(&root.join(&sig.rel), sig.size) {
        Ok(d) => d,
        Err(e) => return FileScan::Error(e.to_string()),
    };
    let result = match class {
        // a tree file that is not even a tree (no "Root" at the start) is encrypted MG content
        FileClass::Tree(kind) if !data.starts_with(b"Root") && data.len() >= 4 => Ok(FileScan::Tree(TreeScan {
            kind,
            layout: "encrypted".into(),
            tempo: None,
            parts: Vec::new(),
            damaged_clips: 0,
            encrypted: true,
        })),
        FileClass::Tree(kind) => scan_tree(&sig.rel, &data, kind).map(FileScan::Tree),
        FileClass::Sounds => scan_sounds(&data, ids).map(FileScan::Sounds),
        FileClass::Pcm => scan_pcm(&sig.rel, &data).map(FileScan::Pcm),
        FileClass::Kmp => scan_kmp(&data).map(FileScan::Kmp),
        FileClass::Korf => scan_korf(&sig.rel, &data).map(FileScan::Korf),
        FileClass::Meta => Ok(FileScan::Meta(scan_meta(&data))),
        FileClass::Other => Ok(FileScan::Other),
    };
    result.unwrap_or_else(|e| FileScan::Error(e.to_string()))
}

// ---------------------------------------------------------------- tree files

/// `(tag name, attribute text)` of every opening tag. The descriptors are machine-written and
/// flat, so this is all the XML reading the index needs.
fn xml_tags(xml: &str) -> impl Iterator<Item = (&str, &str)> {
    xml.split('<').skip(1).filter_map(|t| {
        let t = t.split('>').next()?;
        if t.starts_with(['/', '?', '!']) {
            return None;
        }
        let t = t.trim_end_matches('/');
        Some(t.split_once(char::is_whitespace).unwrap_or((t, "")))
    })
}

fn xml_attr<'a>(attrs: &'a str, key: &str) -> Option<&'a str> {
    let mut rest = attrs;
    loop {
        let at = rest.find(key)?;
        let before_ok = at == 0 || rest[..at].ends_with(char::is_whitespace);
        let after = &rest[at + key.len()..];
        if before_ok && after.starts_with("=\"") {
            return after[2..].split('"').next();
        }
        rest = &rest[at + key.len()..];
    }
}

fn leaf_text<'s>(children: &'s [Node<'_>], name: &str) -> Option<&'s str> {
    let data = children.iter().find(|c| c.name() == name)?.data()?;
    std::str::from_utf8(data).ok()
}

/// Mute state of a keyboard set's parts, by part name. Both layouts keep it in
/// `ClipDescription.xml` as `<TrackNParams mute="…">`; the track numbers come from the RESOURCE
/// list (flat: `trackN="Upper1.mid"`, nested: `name="Upper1.plc" track="N"`).
fn keyboard_set_mutes(children: &[Node<'_>]) -> Vec<(String, bool)> {
    let mut tracks: Vec<(String, u32)> =
        [("Lower", 1), ("Upper1", 2), ("Upper2", 3), ("Upper3", 4)].map(|(n, t)| (n.to_string(), t)).to_vec();
    let clip = leaf_text(children, "ClipDescription.xml").unwrap_or("");
    let mut listed = Vec::new();
    if let Some((_, attrs)) = xml_tags(clip).find(|(t, _)| *t == "RESOURCE") {
        for n in 1..=8u32 {
            if let Some(file) = xml_attr(attrs, &format!("track{n}")) {
                listed.push((file.trim_end_matches(".mid").to_string(), n));
            }
        }
    }
    if listed.is_empty() {
        let scene = children
            .iter()
            .find(|c| c.name() == "Main.ssn")
            .and_then(|s| s.children().iter().find(|c| c.name().ends_with(".scn")))
            .and_then(|s| leaf_text(s.children(), "SceneDescription.xml"))
            .unwrap_or("");
        for (_, attrs) in xml_tags(scene).filter(|(t, _)| *t == "RESOURCE") {
            if let (Some(name), Some(n)) = (xml_attr(attrs, "name"), xml_attr(attrs, "track").and_then(|n| n.parse().ok())) {
                listed.push((name.trim_end_matches(".plc").to_string(), n));
            }
        }
    }
    if !listed.is_empty() {
        tracks = listed;
    }
    tracks
        .into_iter()
        .map(|(name, n)| {
            let params = format!("Track{n}Params");
            let muted = xml_tags(clip).find(|(t, _)| *t == params).and_then(|(_, a)| xml_attr(a, "mute")) == Some("1");
            (name, muted)
        })
        .collect()
}

#[derive(Clone, Default)]
struct Ctx<'s> {
    in_style_clip: bool,
    element: Option<&'s str>,
    track: Option<&'s str>,
    pad: Option<(u32, &'s str)>,
    /// (number, name, mutes) of the keyboard set we are inside.
    kbd: Option<(u32, &'s str, std::rc::Rc<Vec<(String, bool)>>)>,
    plc: Option<&'s str>,
}

struct TreeWalk<'s> {
    kind: TreeKind,
    out: TreeScan,
    kbd_sets: u32,
    pads: u32,
    path: Vec<&'s str>,
}

fn stem<'s>(name: &'s str, ext: &str) -> Option<&'s str> {
    let cut = name.len().checked_sub(ext.len())?;
    (name.is_char_boundary(cut) && name[cut..].eq_ignore_ascii_case(ext)).then(|| &name[..cut])
}

impl<'s> TreeWalk<'s> {
    fn visit(&mut self, node: &'s Node<'_>, mut ctx: Ctx<'s>) {
        let name = node.name();
        match node {
            Node::Leaf { data, .. } => {
                if stem(name, ".mid").is_some() {
                    self.clip(name, data, &ctx);
                }
            }
            Node::Root { .. } | Node::Branch { .. } => {
                if stem(name, ".stc").is_some() {
                    ctx.in_style_clip = true;
                    if let Some(clip) = leaf_text(node.children(), "ClipDescription.xml") {
                        let bpm = xml_tags(clip).find(|(t, _)| *t == "Tempo").and_then(|(_, a)| xml_attr(a, "bpm"));
                        self.out.tempo = self.out.tempo.or(bpm.and_then(|b| b.parse().ok()));
                    }
                } else if let Some(s) = stem(name, ".ksc") {
                    self.kbd_sets += 1;
                    ctx.kbd = Some((self.kbd_sets, s, keyboard_set_mutes(node.children()).into()));
                    if self.kind == TreeKind::Style && self.out.layout == "none" {
                        self.out.layout = "scenes".into();
                    }
                } else if stem(name, ".ksa").is_some() {
                    self.out.layout = "ksa".into();
                } else if let Some(s) = stem(name, ".pdc") {
                    if ctx.in_style_clip {
                        ctx.track = Some(s);
                    } else {
                        self.pads += 1;
                        ctx.pad = Some((self.pads, s));
                    }
                } else if let Some(s) = stem(name, ".plc") {
                    ctx.plc = Some(s);
                } else if let Some(s) = stem(name, ".scn") {
                    if ctx.in_style_clip && ctx.element.is_none() {
                        ctx.element = Some(s);
                    }
                }
                for c in node.children() {
                    self.path.push(c.name());
                    self.visit(c, ctx.clone());
                    self.path.pop();
                }
            }
        }
    }

    fn clip(&mut self, leaf: &'s str, data: &[u8], ctx: &Ctx<'s>) {
        let scan = midi::scan(data);
        self.out.damaged_clips += !scan.complete as u32;
        let in_style = self.kind == TreeKind::Style;
        let (role, group, name, muted) = if leaf == "MFX.mid" {
            (Role::Fx, String::new(), self.path.join("/"), false)
        } else if let Some((n, set, mutes)) = &ctx.kbd {
            let part = ctx.plc.unwrap_or_else(|| stem(leaf, ".mid").unwrap_or(leaf));
            let muted = mutes.iter().any(|(p, m)| p == part && *m);
            if in_style {
                (Role::StyleKbdSet, format!("Keyboard Set {n}: {set}"), part.to_string(), muted)
            } else {
                (Role::KbdSetPart, String::new(), part.to_string(), muted)
            }
        } else if let (true, Some(track)) = (ctx.in_style_clip, ctx.track) {
            (Role::StyleTrack, ctx.element.unwrap_or("?").to_string(), track.to_string(), false)
        } else if let Some((n, pad)) = ctx.pad {
            if in_style {
                (Role::StylePad, format!("Pad {n}"), pad.to_string(), false)
            } else {
                (Role::PadTrack, String::new(), pad.to_string(), false)
            }
        } else if self.path.iter().any(|p| stem(p, ".csc").is_some()) {
            // a chord sequence stored with a style element: chords only, selects no sound
            (Role::Other, ctx.element.unwrap_or("").to_string(), "Chords".to_string(), false)
        } else {
            (Role::Other, String::new(), self.path.join("/"), false)
        };
        let programs = scan.programs.iter().filter_map(|p| Some([p.msb?, p.lsb?, p.program])).collect();
        self.out.parts.push(Part { role, group, name, notes: scan.notes, muted, programs });
    }
}

fn file_stem(rel: &str) -> &str {
    let file = rel.rsplit('/').next().unwrap_or(rel);
    file.rsplit_once('.').map_or(file, |(s, _)| s)
}

fn scan_tree(rel: &str, data: &[u8], kind: TreeKind) -> pa5x_format::Result<TreeScan> {
    let root = tree::parse(data)?;
    let mut ctx = Ctx::default();
    let mut layout = "none".to_string();
    match kind {
        TreeKind::KeyboardSet => {
            ctx.kbd = Some((1, file_stem(rel), keyboard_set_mutes(root.children()).into()));
            layout = if root.find("Upper1.mid").is_some() { "flat" } else { "nested" }.into();
        }
        TreeKind::Pad => ctx.pad = Some((1, file_stem(rel))),
        TreeKind::Style | TreeKind::ChordSequence => {}
    }
    let mut walk = TreeWalk {
        kind,
        out: TreeScan { kind, layout, tempo: None, parts: Vec::new(), damaged_clips: 0, encrypted: false },
        kbd_sets: 0,
        pads: 0,
        path: Vec::new(),
    };
    walk.visit(&root, ctx);
    Ok(walk.out)
}

// ---------------------------------------------------------------- KORF files

fn korf_info(kf: &KorfFile<'_>) -> pa5x_format::Result<KorfInfo> {
    Ok(KorfInfo { entries: kf.entries.len() as u32, bad_checks: kf.bad_checks()?.into_iter().map(|i| i as u32).collect() })
}

fn stamp(e: &pa5x_format::korf::Entry<'_>) -> Option<String> {
    e.field(tag::HISTORY).map(latin1_decode)
}

fn scan_sounds(data: &[u8], ids: &KmpIds) -> pa5x_format::Result<SoundBankScan> {
    use rayon::prelude::*;
    let kf = KorfFile::parse(data)?;
    let sounds = kf
        .entries
        .par_iter()
        .map(|e| {
            let (raw_len, found, missing, error) = match e.data() {
                _ if e.encrypted() => (0, Default::default(), Vec::new(), None),
                Ok(d) => (d.len() as u32, ids.find(&d), ids.missing_drum_samples(&d), None),
                Err(x) => (0, Default::default(), Vec::new(), Some(x.to_string())),
            };
            SoundScan {
                slot: e.slot(),
                bank_code: e.bank(),
                name: e.name(),
                chunk_id: e.chunk_id,
                payload_len: e.payload.len() as u32,
                payload_hash: e.payload.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3)),
                raw_len,
                stamp: stamp(e),
                multisamples: found.0,
                drum_samples: found.1,
                encrypted: e.encrypted(),
                missing_drum_samples: missing,
                error,
            }
        })
        .collect();
    Ok(SoundBankScan { korf: korf_info(&kf)?, sounds })
}

fn scan_pcm(rel: &str, data: &[u8]) -> pa5x_format::Result<PcmFileScan> {
    let kf = KorfFile::parse(data)?;
    let name = file_stem(rel);
    let number = name.get(..3).filter(|p| p.eq_ignore_ascii_case("RAM")).and_then(|_| name[3..].parse().ok());
    let entries = kf
        .entries
        .iter()
        .map(|e| {
            let mut plain_id = e.chunk_id;
            plain_id[3] &= !pa5x_format::korf::ENCRYPTED_FLAG;
            let chunk = u32::from_be_bytes(plain_id);
            let is_sample = chunk == pcm::CHUNK_ID || chunk == pcm::CHUNK_ID_V5;
            let mut out = PcmEntryScan {
                is_sample,
                sample_id: e.field(tag::SAMPLE_ID).and_then(|f| f.try_into().ok()),
                address: e.field(tag::ADDRESS).filter(|f| f.len() >= 3).map(|f| (f[1], f[2])),
                payload_len: e.payload.len() as u32,
                channels: 0,
                format: 0,
                rate: 0,
                frames: 0,
                header_error: None,
                stamp: stamp(e),
                encrypted: e.encrypted(),
            };
            if is_sample && !e.encrypted() {
                match pcm::PcmHeader::parse_chunk(chunk, &e.payload) {
                    Ok(h) => {
                        (out.channels, out.format, out.rate, out.frames) = (h.channels, h.format, h.sample_rate, h.frames);
                        out.header_error = h.validate(e.payload.len()).err().map(|x| x.to_string()).or_else(|| {
                            (Some(h.sample_id) != out.sample_id).then(|| "sample ID in the header differs from the directory".into())
                        });
                    }
                    Err(x) => out.header_error = Some(x.to_string()),
                }
            }
            out
        })
        .collect();
    Ok(PcmFileScan { number, korf: korf_info(&kf)?, entries })
}

fn scan_kmp(data: &[u8]) -> pa5x_format::Result<KmpScan> {
    let kf = KorfFile::parse(data)?;
    let entry = kf.entries.first().ok_or_else(|| pa5x_format::FormatError::Invalid("RAM.KMP has no data chunk".into()))?;
    let raw = entry.data()?;
    if entry.chunk_id[1] == 5 {
        return scan_kmp_v5(korf_info(&kf)?, &raw, stamp(entry));
    }
    let k = Kmp::parse(&raw)?;
    Ok(KmpScan {
        korf: korf_info(&kf)?,
        stamp: stamp(entry),
        samples: (0..k.samples.len())
            .map(|i| SampleScan {
                name: latin1_decode(k.sample_name(i)),
                pcm_id: k.sample_pcm_id(i),
                address: k.sample_pcm_address(i),
                rate: k.sample_rate(i),
                root_key: k.sample_root_key(i),
                stereo: k.sample_is_stereo(i),
                compressed: k.sample_is_compressed(i),
            })
            .collect(),
        zones: (0..k.zones.len()).map(|z| k.zone_sample(z).unwrap_or(u32::MAX)).collect(),
        multisamples: (0..k.multisamples.len())
            .map(|j| {
                let r = k.ms_zone_range(j);
                MultisampleScan {
                    name: latin1_decode(k.ms_name(j)),
                    id: k.ms_id(j),
                    first_zone: r.start as u32,
                    end_zone: r.end.max(r.start) as u32,
                }
            })
            .collect(),
        drum_samples: (0..k.drums.len())
            .map(|i| DrumSampleScan { id: k.drum_id(i), samples: k.drum_sample_refs(i).map(|s| s.unwrap_or(u32::MAX)) })
            .collect(),
        inconsistency: k.validate().err().map(|e| e.to_string()),
        older_format: false,
    })
}

/// The older sample map: the same summary, read with its own layout.
fn scan_kmp_v5(korf: KorfInfo, raw: &[u8], stamp: Option<String>) -> pa5x_format::Result<KmpScan> {
    let k = pa5x_format::kmp::KmpV5::parse(raw)?;
    Ok(KmpScan {
        korf,
        stamp,
        samples: (0..k.samples.len())
            .map(|i| SampleScan {
                name: latin1_decode(k.sample_name(i)),
                pcm_id: k.sample_pcm_id(i),
                address: k.sample_pcm_address(i),
                rate: k.sample_rate(i),
                root_key: k.sample_root_key(i),
                stereo: k.sample_is_stereo(i),
                compressed: k.sample_is_compressed(i),
            })
            .collect(),
        zones: (0..k.zones.len()).map(|z| k.zone_sample(z).unwrap_or(u32::MAX)).collect(),
        multisamples: (0..k.multisamples.len())
            .map(|j| {
                let r = k.ms_zone_range(j);
                MultisampleScan { name: latin1_decode(k.ms_name(j)), id: k.ms_id(j), first_zone: r.start as u32, end_zone: r.end as u32 }
            })
            .collect(),
        drum_samples: (0..k.drums.len())
            .map(|i| DrumSampleScan { id: k.drum_id(i), samples: k.drum_sample_refs(i).map(|s| s.unwrap_or(u32::MAX)) })
            .collect(),
        inconsistency: k.validate().err().map(|e| e.to_string()),
        older_format: true,
    })
}

fn scan_korf(rel: &str, data: &[u8]) -> pa5x_format::Result<KorfScan> {
    let kf = KorfFile::parse(data)?;
    let songs = if rel.to_ascii_lowercase().ends_with(".sbd") {
        // type 0x0b entries are the SongBook entries; 0x1a ones hold their embedded resources
        kf.entries.iter().filter(|e| e.kind() == Some(0x0B)).map(|e| e.name()).collect()
    } else {
        Vec::new()
    };
    Ok(KorfScan { korf: korf_info(&kf)?, songs })
}

fn scan_meta(data: &[u8]) -> MetaDir {
    let list = |v: &serde_json::Value, list: &str, key: &str| -> Vec<String> {
        v.get(list)
            .and_then(|l| l.as_array())
            .map(|l| l.iter().filter_map(|e| e.get(key)?.as_str().map(str::to_string)).collect())
            .unwrap_or_default()
    };
    match serde_json::from_slice::<serde_json::Value>(data) {
        Ok(v) => MetaDir { subdirs: list(&v, "subdirs", "dir"), files: list(&v, "files", "file") },
        Err(_) => MetaDir::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::borrow::Cow;

    fn leaf(name: &str, data: &[u8]) -> Node<'static> {
        Node::Leaf { name: name.into(), data: Cow::Owned(data.to_vec()) }
    }
    fn branch(name: &str, children: Vec<Node<'static>>) -> Node<'static> {
        Node::Branch { name: name.into(), children }
    }
    /// A clip that selects `program` of bank 121/`lsb`, with or without one note.
    fn clip(lsb: u8, program: u8, note: bool) -> Vec<u8> {
        let mut t = vec![0, 0xB0, 0, 121, 0, 0xB0, 32, lsb, 0, 0xC0, program];
        if note {
            t.extend_from_slice(&[0, 0x90, 60, 100, 10, 0x80, 60, 0]);
        }
        t.extend_from_slice(&[0, 0xFF, 0x2F, 0]);
        let mut out = b"MThd\0\0\0\x06\0\0\0\x01\x01\x80MTrk".to_vec();
        out.extend_from_slice(&(t.len() as u32).to_be_bytes());
        out.extend_from_slice(&t);
        out
    }

    #[test]
    fn classifies_paths() {
        assert_eq!(classify("STYLE/Bank/A.stg"), FileClass::Tree(TreeKind::Style));
        assert_eq!(classify("SETTINGS/My Setting.ksc"), FileClass::Tree(TreeKind::KeyboardSet));
        assert_eq!(classify("SOUND/USER01.PCG"), FileClass::Sounds);
        assert_eq!(classify("PCM/RAM12.PCM"), FileClass::Pcm);
        assert_eq!(classify("MULTISMP/RAM.KMP"), FileClass::Kmp);
        assert_eq!(classify("SONGBOOK/SONGDB.SBD/BANK01.SBD"), FileClass::Korf);
        assert_eq!(classify("STYLE/Bank/metadir.json"), FileClass::Meta);
        assert_eq!(classify("STYLE/Bank/notes.txt"), FileClass::Other);
    }

    #[test]
    fn xml_helpers_read_attributes() {
        let x = r#"<?xml version="1.0"?><CLIP><RESOURCE track1="Lower.mid" track2="Upper1.mid"/><Track1Params mute="1" trackroute="3"/></CLIP>"#;
        let tags: Vec<_> = xml_tags(x).map(|(t, _)| t).collect();
        assert_eq!(tags, ["CLIP", "RESOURCE", "Track1Params"]);
        let (_, a) = xml_tags(x).find(|(t, _)| *t == "Track1Params").unwrap();
        assert_eq!(xml_attr(a, "mute"), Some("1"));
        assert_eq!(xml_attr(a, "route"), None, "must not match inside 'trackroute'");
    }

    #[test]
    fn style_parts_are_classified_and_flagged() {
        let flat_kbd = branch(
            "Lead.ksc",
            vec![
                leaf("Lower.mid", &clip(64, 1, false)),
                leaf("Upper1.mid", &clip(64, 2, false)),
                leaf("MFX.mid", b"MThd"),
                leaf(
                    "ClipDescription.xml",
                    br#"<CLIP><RESOURCE track1="Lower.mid" track2="Upper1.mid"/><PARAMS><Track1Params mute="1"/><Track2Params mute="0"/></PARAMS></CLIP>"#,
                ),
            ],
        );
        let style = Node::Root {
            version: 0x100,
            children: vec![branch(
                "Main.ssn",
                vec![branch(
                    "SongStyle1.scn",
                    vec![
                        branch(
                            "My.stc",
                            vec![
                                branch(
                                    "Main.ssn",
                                    vec![branch(
                                        "Var1.scn",
                                        vec![
                                            branch("Bass.pdc", vec![leaf("Main.mid", &clip(64, 3, true))]),
                                            branch("Acc1.pdc", vec![leaf("Main.mid", &clip(64, 4, false))]),
                                        ],
                                    )],
                                ),
                                leaf("MFX.mid", b"MThd"),
                                leaf("ClipDescription.xml", br#"<CLIP><PARAMS><Tempo bpm="107"/></PARAMS></CLIP>"#),
                            ],
                        ),
                        branch("Hit.pdc", vec![leaf("Main.mid", &clip(65, 5, true))]),
                        branch("Sets.ksa", vec![branch("ks1", vec![flat_kbd])]),
                    ],
                )],
            )],
        };
        let bytes = style.build().unwrap();
        let s = scan_tree("STYLE/B/My.stg", &bytes, TreeKind::Style).unwrap();
        assert_eq!((s.tempo, s.layout.as_str()), (Some(107), "ksa"));
        let got: Vec<_> = s.parts.iter().filter(|p| p.role != Role::Fx).map(|p| (p.role, p.label(), p.sounding(), p.programs[0][2])).collect();
        assert_eq!(
            got,
            [
                (Role::StyleTrack, "Var1 / Bass".to_string(), true, 3),
                (Role::StyleTrack, "Var1 / Acc1".to_string(), false, 4),
                (Role::StylePad, "Pad 1 / Hit".to_string(), true, 5),
                (Role::StyleKbdSet, "Keyboard Set 1: Lead / Lower".to_string(), false, 1),
                (Role::StyleKbdSet, "Keyboard Set 1: Lead / Upper1".to_string(), true, 2),
            ]
        );
    }

    #[test]
    fn nested_keyboard_set_takes_mutes_from_track_numbers() {
        let part = |n: &str, p: u8| branch(n, vec![leaf("Main.mid", &clip(64, p, false))]);
        let ksc = Node::Root {
            version: 0x100,
            children: vec![
                branch(
                    "Main.ssn",
                    vec![branch(
                        "RTTracks.scn",
                        vec![
                            part("Lower.plc", 1),
                            part("Upper1.plc", 2),
                            leaf(
                                "SceneDescription.xml",
                                br#"<SCENE><RESOURCE name="Lower.plc" type="PlainClip" track="1"/><RESOURCE name="Upper1.plc" type="PlainClip" track="2"/></SCENE>"#,
                            ),
                        ],
                    )],
                ),
                leaf("ClipDescription.xml", br#"<CLIP><RESOURCE name="Main.ssn"/><PARAMS><Track1Params actuator="1" mute="0"/><Track2Params actuator="1" mute="1"/></PARAMS></CLIP>"#),
            ],
        };
        let s = scan_tree("KEYBOARDSET/B/Set.ksc", &ksc.build().unwrap(), TreeKind::KeyboardSet).unwrap();
        assert_eq!(s.layout, "nested");
        let got: Vec<_> = s.parts.iter().map(|p| (p.role, p.name.as_str(), p.muted)).collect();
        assert_eq!(got, [(Role::KbdSetPart, "Lower", false), (Role::KbdSetPart, "Upper1", true)]);
    }

    #[test]
    fn ids_are_found_at_any_offset() {
        let kmp = KmpScan {
            multisamples: vec![MultisampleScan { name: "a".into(), id: *b"MSMSMSMS", first_zone: 0, end_zone: 0 }],
            drum_samples: vec![DrumSampleScan { id: *b"DRUMDRUM", samples: [u32::MAX; 8] }],
            ..Default::default()
        };
        let ids = KmpIds::new(&kmp);
        assert_eq!(ids.find(b"xxxMSMSMSMSyDRUMDRUMzMSMSMSMS"), (vec![0], vec![0]));
        assert_eq!(ids.find(b"short"), (vec![], vec![]));
        assert_eq!(KmpIds::default().find(b"xxxMSMSMSMS"), (vec![], vec![]));
    }

    #[test]
    fn drum_kit_layers_that_name_a_missing_drum_sample_are_found() {
        let kmp = KmpScan {
            drum_samples: vec![DrumSampleScan { id: *b"DRUM0001", samples: [u32::MAX; 8] }, DrumSampleScan { id: *b"DRUM0002", samples: [u32::MAX; 8] }],
            ..Default::default()
        };
        let ids = KmpIds::new(&kmp);
        // a layer record: on/off, 24 bytes of settings, the drum sample ID
        let layer = |on: u8, id: &[u8; 8]| [&[on][..], &[7u8; 24][..], &id[..]].concat();
        let kit = |layers: &[(u8, &[u8; 8])]| [&b"key table"[..], &layers.iter().flat_map(|&(on, id)| layer(on, id)).collect::<Vec<u8>>()[..]].concat();
        let gone = b"GONE0009";
        assert_eq!(ids.missing_drum_samples(&kit(&[(1, b"DRUM0001"), (1, gone), (0, &[0; 8]), (1, b"DRUM0002")])), vec![*gone]);
        assert_eq!(ids.missing_drum_samples(&kit(&[(1, b"DRUM0001"), (1, gone), (1, gone), (1, b"DRUM0002")])), vec![*gone], "each ID once");
        assert!(ids.missing_drum_samples(&kit(&[(1, b"DRUM0001"), (0, gone), (1, b"DRUM0002")])).is_empty(), "a layer that is off does not count");
        assert!(ids.missing_drum_samples(&kit(&[(1, b"DRUM0001"), (1, &[0; 8]), (1, &[0xFF; 8]), (1, b"DRUM0002")])).is_empty(), "empty layers");
        assert!(ids.missing_drum_samples(&kit(&[(1, b"DRUM0001"), (1, gone)])).is_empty(), "one known layer is not enough to find the table");
        assert!(ids.missing_drum_samples(b"a sound, not a kit: DRUM0001 ...... DRUM0002").is_empty(), "IDs that are not 32 or 33 bytes apart are no layer table");
        assert!(KmpIds::default().missing_drum_samples(&kit(&[(1, gone), (1, gone)])).is_empty());
    }
}

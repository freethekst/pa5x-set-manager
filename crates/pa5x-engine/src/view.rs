//! The narrow, typed API the UI and the command line read a set through: a summary, item lists
//! per category and bank, and per-item details with "uses" / "used by" links. Everything here is
//! plain serialisable data; nothing exposes engine internals.

use crate::index::{Edge, NodeRef, SetIndex};
use crate::problems::{self, Severity};
use crate::scan::{Role, TreeKind};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Styles,
    KeyboardSets,
    Pads,
    Sounds,
    DrumKits,
    Multisamples,
    DrumSamples,
    Samples,
    Songbook,
}

impl Category {
    pub const ALL: [Category; 9] = [
        Category::Styles,
        Category::KeyboardSets,
        Category::Pads,
        Category::Sounds,
        Category::DrumKits,
        Category::Multisamples,
        Category::DrumSamples,
        Category::Samples,
        Category::Songbook,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Category::Styles => "Styles",
            Category::KeyboardSets => "Keyboard Sets",
            Category::Pads => "Pads",
            Category::Sounds => "Sounds",
            Category::DrumKits => "Drum Kits",
            Category::Multisamples => "Multisamples",
            Category::DrumSamples => "Drum Samples",
            Category::Samples => "Samples",
            Category::Songbook => "SongBook",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct BankInfo {
    pub name: String,
    pub count: usize,
    /// Styles, keyboard sets, pads: the bank's folder in the set (`STYLE/ARMANI`), which is how
    /// commands name it. Empty for other categories.
    pub folder: String,
    /// Sound banks: Bank Select MSB and LSB.
    pub midi: Option<(u8, u8)>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CategoryInfo {
    pub key: Category,
    pub label: &'static str,
    pub count: usize,
    pub banks: Vec<BankInfo>,
}

/// One line of the memory meter.
#[derive(Debug, Clone, Serialize)]
pub struct Meter {
    pub key: &'static str,
    pub label: &'static str,
    pub used: u64,
    /// `None` when the keyboard shows no maximum.
    pub max: Option<u64>,
    pub bytes: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Summary {
    pub root: String,
    pub name: String,
    pub model: &'static str,
    pub files: usize,
    pub categories: Vec<CategoryInfo>,
    pub memory: Vec<Meter>,
    pub errors: usize,
    pub warnings: usize,
    pub infos: usize,
    /// References to empty slots from parts that cannot sound (not problems).
    pub silent_empty_refs: usize,
    pub build_stamp: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Row {
    pub id: String,
    pub name: String,
    pub bank: String,
    /// Slot, position in the bank, or index.
    pub pos: Option<u32>,
    pub size: u64,
    pub info: String,
    pub uses: usize,
    pub used_by: usize,
    /// `""`, `"unused"`, `"problem"` or `"locked"` (encrypted MG content).
    pub status: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct Prop {
    pub label: &'static str,
    pub value: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Link {
    /// Item to jump to; `None` for a slot that holds nothing.
    pub id: Option<String>,
    pub kind: &'static str,
    pub label: String,
    pub note: String,
    /// False when every referring part is muted or has no notes.
    pub sounding: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PartRow {
    pub group: String,
    pub name: String,
    pub sound: String,
    pub sound_id: Option<String>,
    pub notes: u32,
    pub muted: bool,
    pub sounding: bool,
    /// `"user"`, `"factory"`, `"empty"` (user slot with no sound) or `"none"`.
    pub target: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct Cost {
    pub samples: u64,
    pub sample_bytes: u64,
    pub preload_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProblemView {
    pub severity: &'static str,
    pub kind: &'static str,
    pub item: Option<String>,
    pub item_label: Option<String>,
    pub file: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Details {
    pub id: String,
    pub kind: &'static str,
    pub category: Category,
    pub bank: String,
    pub title: String,
    pub props: Vec<Prop>,
    pub memory: Option<Cost>,
    pub uses: Vec<Link>,
    pub used_by: Vec<Link>,
    pub parts: Vec<PartRow>,
    pub problems: Vec<ProblemView>,
}

/// One search result.
#[derive(Debug, Clone, Serialize)]
pub struct Found {
    pub id: String,
    pub name: String,
    pub kind: &'static str,
    pub category: Category,
    pub bank: String,
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|c| format!("{c:02X}")).collect()
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn first_few(items: impl Iterator<Item = String>, total: usize, max: usize) -> String {
    let shown: Vec<String> = items.take(max).collect();
    let more = total.saturating_sub(shown.len());
    if more > 0 {
        format!("{} (+{more} more)", shown.join(", "))
    } else {
        shown.join(", ")
    }
}

impl SetIndex {
    // ---------------------------------------------------------------- identity

    /// Stable text ID of an item: `file:<path>`, `sound:<BANK>/<slot>`, `ms:<n>`, `ds:<n>`,
    /// `smp:<n>`, `song:<n>`.
    pub fn id(&self, r: NodeRef) -> String {
        match r {
            NodeRef::File(i) => format!("file:{}", self.trees[i].origin),
            NodeRef::Sound(i) => self.sounds[i].id.clone(),
            NodeRef::Multisample(i) => format!("ms:{i}"),
            NodeRef::DrumSample(i) => format!("ds:{i}"),
            NodeRef::Sample(i) => format!("smp:{i}"),
            NodeRef::Song(i) => format!("song:{i}"),
        }
    }

    pub fn parse_id(&self, id: &str) -> Option<NodeRef> {
        let (kind, rest) = id.split_once(':')?;
        let number = |max: usize| rest.parse::<usize>().ok().filter(|&n| n < max);
        match kind {
            "file" => self.tree_by_origin.get(rest).copied().map(NodeRef::File),
            "sound" => self.sounds.iter().position(|s| s.id.eq_ignore_ascii_case(id)).map(NodeRef::Sound),
            "ms" => number(self.kmp.multisamples.len()).map(NodeRef::Multisample),
            "ds" => number(self.kmp.drum_samples.len()).map(NodeRef::DrumSample),
            "smp" => number(self.kmp.samples.len()).map(NodeRef::Sample),
            "song" => number(self.songs.len()).map(NodeRef::Song),
            _ => None,
        }
    }

    pub fn title(&self, r: NodeRef) -> String {
        match r {
            NodeRef::File(i) => self.trees[i].name.clone(),
            NodeRef::Sound(i) => self.sounds[i].scan.name.clone(),
            NodeRef::Multisample(i) => self.kmp.multisamples[i].name.clone(),
            NodeRef::DrumSample(i) => format!("Drum sample {i}"),
            NodeRef::Sample(i) => self.kmp.samples[i].name.clone(),
            NodeRef::Song(i) => self.songs[i].name.clone(),
        }
    }

    fn is_drum_kit(&self, sound: usize) -> bool {
        match self.sounds[sound].bank {
            Some(b) => self.model.sound_banks()[b].drum_kit,
            None => self.sounds[sound].bank_name.starts_with("USERDK"),
        }
    }

    pub fn category(&self, r: NodeRef) -> Category {
        match r {
            NodeRef::File(i) => match self.trees[i].kind {
                TreeKind::Style | TreeKind::ChordSequence => Category::Styles,
                TreeKind::KeyboardSet => Category::KeyboardSets,
                TreeKind::Pad => Category::Pads,
            },
            NodeRef::Sound(i) if self.is_drum_kit(i) => Category::DrumKits,
            NodeRef::Sound(_) => Category::Sounds,
            NodeRef::Multisample(_) => Category::Multisamples,
            NodeRef::DrumSample(_) => Category::DrumSamples,
            NodeRef::Sample(_) => Category::Samples,
            NodeRef::Song(_) => Category::Songbook,
        }
    }

    pub fn kind_label(&self, r: NodeRef) -> &'static str {
        match r {
            NodeRef::File(i) => match self.trees[i].kind {
                TreeKind::Style => "Style",
                TreeKind::KeyboardSet => "Keyboard Set",
                TreeKind::Pad => "Pad",
                TreeKind::ChordSequence => "Chord Sequence",
            },
            NodeRef::Sound(i) if self.is_drum_kit(i) => "Drum Kit",
            NodeRef::Sound(_) => "Sound",
            NodeRef::Multisample(_) => "Multisample",
            NodeRef::DrumSample(_) => "Drum Sample",
            NodeRef::Sample(_) => "Sample",
            NodeRef::Song(_) => "SongBook Entry",
        }
    }

    /// The bank an item is listed under in its category.
    pub fn bank_of(&self, r: NodeRef) -> String {
        match r {
            NodeRef::File(i) => self.trees[i].bank.clone(),
            NodeRef::Sound(i) => self.sounds[i].bank_name.clone(),
            NodeRef::Sample(i) => self.sample_pcm_name(i).unwrap_or_else(|| "(no audio)".into()),
            NodeRef::Song(i) => self.songs[i].bank.clone(),
            NodeRef::Multisample(_) | NodeRef::DrumSample(_) => String::new(),
        }
    }

    fn sample_pcm_name(&self, sample: usize) -> Option<String> {
        let loc = self.pcm_by_id.get(&self.kmp.samples[sample].pcm_id)?;
        let rel = &self.files[self.pcm_files[loc.file as usize].file].rel;
        let file = rel.rsplit('/').next().unwrap_or(rel);
        Some(file.rsplit_once('.').map_or(file, |(s, _)| s).to_string())
    }

    /// Label for a link to an item, e.g. `USER03 #12 Strings`.
    pub fn link_label(&self, r: NodeRef) -> String {
        match r {
            NodeRef::Sound(i) => {
                let s = &self.sounds[i];
                format!("{} #{} {}", s.bank_name, s.scan.slot.map_or("?".into(), |x| x.to_string()), s.scan.name)
            }
            NodeRef::File(i) if !self.trees[i].bank.is_empty() => format!("{} / {}", self.trees[i].bank, self.trees[i].name),
            _ => self.title(r),
        }
    }

    // ---------------------------------------------------------------- summary

    fn items(&self, category: Category) -> Vec<NodeRef> {
        match category {
            Category::Styles => self.trees_of(TreeKind::Style),
            Category::KeyboardSets => self.trees_of(TreeKind::KeyboardSet),
            Category::Pads => self.trees_of(TreeKind::Pad),
            Category::Sounds => (0..self.sounds.len()).filter(|&i| !self.is_drum_kit(i)).map(NodeRef::Sound).collect(),
            Category::DrumKits => (0..self.sounds.len()).filter(|&i| self.is_drum_kit(i)).map(NodeRef::Sound).collect(),
            Category::Multisamples => (0..self.kmp.multisamples.len()).map(NodeRef::Multisample).collect(),
            Category::DrumSamples => (0..self.kmp.drum_samples.len()).map(NodeRef::DrumSample).collect(),
            Category::Samples => (0..self.kmp.samples.len()).map(NodeRef::Sample).collect(),
            Category::Songbook => (0..self.songs.len()).map(NodeRef::Song).collect(),
        }
    }

    fn trees_of(&self, kind: TreeKind) -> Vec<NodeRef> {
        (0..self.trees.len()).filter(|&i| self.trees[i].kind == kind).map(NodeRef::File).collect()
    }

    pub fn summary(&self) -> Summary {
        let categories = Category::ALL
            .into_iter()
            .map(|key| {
                let items = self.items(key);
                let mut banks: Vec<BankInfo> = Vec::new();
                let mut at: BTreeMap<String, usize> = BTreeMap::new();
                // sound banks are listed even when empty, in keyboard order
                if matches!(key, Category::Sounds | Category::DrumKits) {
                    for b in self.model.sound_banks().iter().filter(|b| b.drum_kit == (key == Category::DrumKits)) {
                        at.insert(b.name.to_string(), banks.len());
                        banks.push(BankInfo { name: b.name.to_string(), count: 0, folder: String::new(), midi: Some((b.msb, b.lsb)) });
                    }
                }
                // an edited set lists every bank, also the ones that hold nothing (yet)
                for (kind, folder) in &self.bank_folders {
                    let mine = match kind {
                        TreeKind::Style => key == Category::Styles,
                        TreeKind::KeyboardSet => key == Category::KeyboardSets,
                        TreeKind::Pad => key == Category::Pads,
                        TreeKind::ChordSequence => false,
                    };
                    if mine {
                        let name = crate::index::percent_decode(folder.split_once('/').map_or("", |(_, b)| b));
                        at.insert(name.clone(), banks.len());
                        banks.push(BankInfo { name, count: 0, folder: folder.clone(), midi: None });
                    }
                }
                for &r in &items {
                    let bank = self.bank_of(r);
                    if bank.is_empty() && matches!(key, Category::Multisamples | Category::DrumSamples) {
                        continue;
                    }
                    let i = *at.entry(bank.clone()).or_insert_with(|| {
                        let folder = match r {
                            NodeRef::File(t) => self.trees[t].folder.clone(),
                            _ => String::new(),
                        };
                        banks.push(BankInfo { name: bank, count: 0, folder, midi: None });
                        banks.len() - 1
                    });
                    banks[i].count += 1;
                }
                CategoryInfo { key, label: key.label(), count: items.len(), banks }
            })
            .collect();
        let (m, l) = (&self.memory, self.model.limits());
        let meter = |key, label, used, max: Option<u64>, bytes| Meter { key, label, used, max, bytes };
        let (errors, warnings, infos) = problems::counts(&self.problems);
        Summary {
            root: self.root.to_string_lossy().into_owned(),
            name: self.root.file_name().map_or_else(|| self.root.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned()),
            model: self.model.name(),
            files: self.files.len(),
            categories,
            memory: vec![
                meter("samples", "Samples", m.samples, Some(l.samples as u64), false),
                meter("sample_bytes", "Sample size", m.sample_bytes, Some(l.sample_bytes), true),
                meter("preload_bytes", "Preload", m.preload_bytes, Some(l.preload_bytes), true),
                meter("multisamples", "Multisamples", m.multisamples, Some(l.multisamples as u64), false),
                meter("pcm_files", "PCM files", m.pcm_files, Some(l.pcm_files as u64), false),
                meter("drum_samples", "Drum samples", m.drum_samples, None, false),
            ],
            errors,
            warnings,
            infos,
            silent_empty_refs: problems::silent_empty_refs(self),
            build_stamp: self.own_stamp.clone(),
        }
    }

    // ---------------------------------------------------------------- lists

    fn problem_items(&self) -> HashSet<NodeRef> {
        self.problems.iter().filter(|p| p.severity != Severity::Info).filter_map(|p| p.item).collect()
    }

    fn sample_bytes(&self, r: NodeRef) -> u64 {
        self.samples_needed(r).into_iter().filter_map(|s| self.sample_payload(s as usize)).map(|n| self.model.pcm_cost(n).0).sum()
    }

    fn row(&self, r: NodeRef, flagged: &HashSet<NodeRef>) -> Row {
        let (uses, used_by) = (self.uses_of(r).len(), self.users_of(r).len());
        let (pos, size, info, can_be_unused) = match r {
            NodeRef::File(i) => {
                let t = &self.trees[i];
                let info = match t.kind {
                    TreeKind::Style => {
                        let elements: HashSet<&str> = t.scan.parts.iter().filter(|p| p.role == Role::StyleTrack).map(|p| p.group.as_str()).collect();
                        let tempo = t.scan.tempo.map_or(String::new(), |b| format!(" · {b} BPM"));
                        format!("{}{tempo}", plural(elements.len(), "element", "elements"))
                    }
                    TreeKind::KeyboardSet => {
                        let on = t.scan.parts.iter().filter(|p| p.role == Role::KbdSetPart && !p.muted).count();
                        format!("{} on · {}", plural(on, "part", "parts"), t.scan.layout)
                    }
                    TreeKind::Pad => plural(t.scan.parts.iter().map(|p| p.notes as usize).sum(), "note", "notes"),
                    TreeKind::ChordSequence => String::new(),
                };
                (Some(t.order), self.files[t.file].size, info, false)
            }
            NodeRef::Sound(i) => {
                let s = &self.sounds[i].scan;
                let info = match (s.multisamples.len(), s.drum_samples.len()) {
                    (0, 0) => "ROM only".to_string(),
                    (m, 0) => plural(m, "multisample", "multisamples"),
                    (0, d) => plural(d, "drum sample", "drum samples"),
                    (m, d) => format!("{}, {}", plural(m, "multisample", "multisamples"), plural(d, "drum sample", "drum samples")),
                };
                (s.slot.map(u32::from), s.payload_len as u64, info, true)
            }
            NodeRef::Multisample(i) => {
                let m = &self.kmp.multisamples[i];
                let info = format!("{} · {}", plural((m.end_zone - m.first_zone) as usize, "zone", "zones"), plural(uses, "sample", "samples"));
                (Some(i as u32), self.sample_bytes(r), info, true)
            }
            NodeRef::DrumSample(i) => (Some(i as u32), self.sample_bytes(r), plural(uses, "sample", "samples"), true),
            NodeRef::Sample(i) => {
                let s = &self.kmp.samples[i];
                let info = format!(
                    "{} Hz · {} · {}",
                    s.rate,
                    if s.stereo { "stereo" } else { "mono" },
                    if s.compressed { "compressed" } else { "16-bit" }
                );
                (Some(s.address.1 as u32), self.sample_payload(i).unwrap_or(0), info, true)
            }
            NodeRef::Song(i) => (Some(self.songs[i].pos + 1), 0, String::new(), false),
        };
        let locked = match r {
            NodeRef::File(i) => self.trees[i].scan.encrypted,
            NodeRef::Sound(i) => self.sounds[i].scan.encrypted,
            _ => false,
        };
        // encrypted sounds do not show what they use, so a sample-side item may well be in use
        let hidden_users = !matches!(r, NodeRef::File(_) | NodeRef::Sound(_) | NodeRef::Song(_)) && self.sounds.iter().any(|s| s.scan.encrypted);
        let status = if flagged.contains(&r) {
            "problem"
        } else if locked {
            "locked"
        } else if can_be_unused && used_by == 0 && !hidden_users {
            "unused"
        } else {
            ""
        };
        Row { id: self.id(r), name: self.title(r), bank: self.bank_of(r), pos, size, info, uses, used_by, status }
    }

    /// The items of a category, optionally only one bank's, in display order.
    pub fn list(&self, category: Category, bank: Option<&str>) -> Vec<Row> {
        let flagged = self.problem_items();
        self.items(category)
            .into_iter()
            .filter(|&r| bank.is_none_or(|b| self.bank_of(r) == b))
            .map(|r| self.row(r, &flagged))
            .collect()
    }

    // ---------------------------------------------------------------- details

    fn link(&self, r: NodeRef, note: String, sounding: bool) -> Link {
        Link { id: Some(self.id(r)), kind: self.kind_label(r), label: self.link_label(r), note, sounding }
    }

    fn edge_note(&self, owner_tree: Option<usize>, target: NodeRef, e: &Edge) -> String {
        match (owner_tree, target) {
            (Some(t), _) => {
                let parts = &self.trees[t].scan.parts;
                let labels = e.via.iter().map(|&p| parts[p as usize].label());
                let text = first_few(labels, e.via.len(), 4);
                if e.sounding {
                    text
                } else {
                    format!("{text} · cannot sound (muted or no notes)")
                }
            }
            (None, NodeRef::Sample(_)) if !e.via.is_empty() => {
                format!("{} {}", if e.via.len() == 1 { "zone" } else { "zones" }, first_few(e.via.iter().map(|z| z.to_string()), e.via.len(), 8))
            }
            _ => String::new(),
        }
    }

    pub fn uses_links(&self, r: NodeRef) -> Vec<Link> {
        let tree = match r {
            NodeRef::File(t) => Some(t),
            _ => None,
        };
        let mut out: Vec<Link> = self
            .uses_of(r)
            .iter()
            .map(|e| {
                let target = self.node_ref(e.node);
                self.link(target, self.edge_note(tree, target, e), e.sounding)
            })
            .collect();
        if let Some(t) = tree {
            let parts = &self.trees[t].scan.parts;
            for e in self.empty_refs.iter().filter(|e| e.tree == t) {
                let labels = e.parts.iter().map(|&p| parts[p as usize].label());
                let mut note = first_few(labels, e.parts.len(), 4);
                if !e.sounding {
                    note.push_str(" · cannot sound (muted or no notes)");
                }
                out.push(Link {
                    id: None,
                    kind: "Empty slot",
                    label: format!("{} #{} (empty slot)", self.model.sound_banks()[e.bank].name, e.slot),
                    note,
                    sounding: e.sounding,
                });
            }
        }
        out
    }

    pub fn used_by_links(&self, r: NodeRef) -> Vec<Link> {
        self.users_of(r)
            .iter()
            .map(|e| {
                let from = self.node_ref(e.node);
                let tree = match from {
                    NodeRef::File(t) => Some(t),
                    _ => None,
                };
                // the note describes the edge from the user's side: its parts, or its zones
                let note = if tree.is_some() || matches!(r, NodeRef::Sample(_)) { self.edge_note(tree, r, e) } else { String::new() };
                self.link(from, note, e.sounding)
            })
            .collect()
    }

    fn part_rows(&self, tree: usize) -> Vec<PartRow> {
        self.trees[tree]
            .scan
            .parts
            .iter()
            .filter(|p| p.role != Role::Fx)
            .map(|p| {
                let mut labels = Vec::new();
                let (mut sound_id, mut target) = (None, "none");
                for &[msb, lsb, program] in &p.programs {
                    match self.model.bank_from_midi(msb, lsb) {
                        None => {
                            labels.push(format!("Factory {msb}/{lsb}/{program}"));
                            if target == "none" {
                                target = "factory";
                            }
                        }
                        Some(bank) => match self.sound_by_slot.get(&(bank, program)) {
                            Some(&s) => {
                                labels.push(self.link_label(NodeRef::Sound(s)));
                                sound_id.get_or_insert_with(|| self.id(NodeRef::Sound(s)));
                                if target != "empty" {
                                    target = "user";
                                }
                            }
                            None => {
                                labels.push(format!("{} #{program} (empty slot)", self.model.sound_banks()[bank].name));
                                target = "empty";
                            }
                        },
                    }
                }
                labels.dedup();
                PartRow { group: p.group.clone(), name: p.name.clone(), sound: labels.join(", "), sound_id, notes: p.notes, muted: p.muted, sounding: p.sounding(), target }
            })
            .collect()
    }

    fn props(&self, r: NodeRef) -> Vec<Prop> {
        let mut out = Vec::new();
        let mut add = |label, value: String| out.push(Prop { label, value });
        match r {
            NodeRef::File(i) => {
                let t = &self.trees[i];
                let sig = &self.files[t.file];
                add("Bank", t.bank.clone());
                add("Position", t.order.to_string());
                add("File", sig.rel.clone());
                add("File size", sig.size.to_string());
                if let Some(bpm) = t.scan.tempo {
                    add("Tempo", format!("{bpm} BPM"));
                }
                if t.kind == TreeKind::Style {
                    add("Keyboard sets", match t.scan.layout.as_str() {
                        "ksa" => "4 in a keyboard-set array".into(),
                        "scenes" => "separate scenes (older layout)".into(),
                        _ => "none".into(),
                    });
                } else if t.kind == TreeKind::KeyboardSet {
                    add("Layout", t.scan.layout.clone());
                }
                let parts: Vec<_> = t.scan.parts.iter().filter(|p| p.role != Role::Fx).collect();
                add("Parts", format!("{} ({} can sound)", parts.len(), parts.iter().filter(|p| p.sounding()).count()));
                let factory = parts.iter().filter(|p| p.programs.iter().any(|&[m, l, _]| self.model.bank_from_midi(m, l).is_none())).count();
                add("Parts on factory sounds", factory.to_string());
            }
            NodeRef::Sound(i) => {
                let s = &self.sounds[i];
                add("Bank", s.bank_name.clone());
                add("Slot", s.scan.slot.map_or("-".into(), |x| x.to_string()));
                if let (Some(b), Some(slot)) = (s.bank, s.scan.slot) {
                    let bank = &self.model.sound_banks()[b];
                    add("MIDI", format!("MSB {} · LSB {} · Program {slot}", bank.msb, bank.lsb));
                }
                add("File", self.files[s.file].rel.clone());
                add("Data format", format!("{} (chunk {})", s.scan.chunk_id[1], hex(&s.scan.chunk_id)));
                add("Stored size", s.scan.payload_len.to_string());
                add("Data size", s.scan.raw_len.to_string());
                add("History", s.scan.stamp.clone().unwrap_or_else(|| "-".into()));
            }
            NodeRef::Multisample(i) => {
                let m = &self.kmp.multisamples[i];
                add("Index", i.to_string());
                add("ID", hex(&m.id));
                add("Zones", format!("{} (from zone {})", m.end_zone - m.first_zone, m.first_zone));
            }
            NodeRef::DrumSample(i) => {
                let d = &self.kmp.drum_samples[i];
                add("Index", i.to_string());
                add("ID", hex(&d.id));
                add("Layers", d.samples.chunks(2).filter(|l| l.iter().any(|&s| s != u32::MAX)).count().to_string());
            }
            NodeRef::Sample(i) => {
                let s = &self.kmp.samples[i];
                add("Index", i.to_string());
                add("ID", hex(&s.pcm_id));
                add("Sample rate", format!("{} Hz", s.rate));
                add("Root key", s.root_key.to_string());
                add("Channels", if s.stereo { "Stereo" } else { "Mono" }.into());
                add("Audio format", if s.compressed { "Korg compressed (1 byte per frame)" } else { "16-bit PCM" }.into());
                add("PCM address", format!("file {} · slot {}", s.address.0 as u32 + 1, s.address.1));
                match self.pcm_by_id.get(&s.pcm_id) {
                    Some(loc) => {
                        let pcm = &self.pcm_files[loc.file as usize];
                        let e = &pcm.scan.entries[loc.entry as usize];
                        add("Audio file", self.files[pcm.file].rel.clone());
                        add("Audio size", e.payload_len.to_string());
                        add("Frames", e.frames.to_string());
                        if e.rate > 0 {
                            add("Length", format!("{:.2} s", e.frames as f64 / e.rate as f64));
                        }
                        add("Build stamp", e.stamp.clone().unwrap_or_else(|| "-".into()));
                    }
                    None => add("Audio file", "missing".into()),
                }
            }
            NodeRef::Song(i) => {
                let s = &self.songs[i];
                add("Bank", s.bank.clone());
                add("Position", (s.pos + 1).to_string());
                add("File", self.files[s.file].rel.clone());
            }
        }
        out
    }

    pub fn problem_view(&self, p: &problems::Problem) -> ProblemView {
        ProblemView {
            severity: p.severity.as_str(),
            kind: p.kind,
            item: p.item.map(|r| self.id(r)),
            item_label: p.item.map(|r| self.link_label(r)),
            file: p.file.clone(),
            message: p.message.clone(),
        }
    }

    pub fn problem_views(&self) -> Vec<ProblemView> {
        self.problems.iter().map(|p| self.problem_view(p)).collect()
    }

    pub fn details(&self, r: NodeRef) -> Details {
        let memory = (!matches!(r, NodeRef::Song(_))).then(|| {
            let (samples, sample_bytes, preload_bytes) = self.memory_cost(r);
            Cost { samples, sample_bytes, preload_bytes }
        });
        Details {
            id: self.id(r),
            kind: self.kind_label(r),
            category: self.category(r),
            bank: self.bank_of(r),
            title: self.title(r),
            props: self.props(r),
            memory,
            uses: self.uses_links(r),
            used_by: self.used_by_links(r),
            parts: match r {
                NodeRef::File(t) => self.part_rows(t),
                _ => Vec::new(),
            },
            problems: self.problems.iter().filter(|p| p.item == Some(r)).map(|p| self.problem_view(p)).collect(),
        }
    }

    // ---------------------------------------------------------------- search

    /// Find items from user input: an ID (`sound:USER03/12`), a set-relative file path, or a
    /// name. Exact name matches win over partial ones. At most `max` results.
    pub fn resolve(&self, query: &str, max: usize) -> Vec<NodeRef> {
        if let Some(r) = self.parse_id(query) {
            return vec![r];
        }
        if let Some(&t) = self.tree_by_rel.get(&query.replace('\\', "/")) {
            return vec![NodeRef::File(t)];
        }
        let q = query.to_lowercase();
        let all = Category::ALL.into_iter().flat_map(|c| self.items(c));
        let (mut exact, mut partial) = (Vec::new(), Vec::new());
        for r in all.chain((0..self.trees.len()).filter(|&i| self.trees[i].kind == TreeKind::ChordSequence).map(NodeRef::File)) {
            let name = self.title(r).to_lowercase();
            if name == q {
                exact.push(r);
            } else if name.contains(&q) && partial.len() < max {
                partial.push(r);
            }
        }
        let mut out = if exact.is_empty() { partial } else { exact };
        out.truncate(max);
        out
    }
}

// ---------------------------------------------------------------- one entry point for front ends

/// Run a read-only query by name with JSON arguments. The desktop shell and the browser-preview
/// bridge both go through this, so they cannot drift apart.
///
/// - `summary` `{}`
/// - `list` `{ "category": "styles", "bank": "ARMANI" | null }`
/// - `details` `{ "id": "sound:USER03/12" }`
/// - `problems` `{}`
/// - `search` `{ "query": "piano" }`
pub fn query(index: &SetIndex, name: &str, args: &serde_json::Value) -> Result<serde_json::Value, String> {
    fn json<T: Serialize>(v: T) -> Result<serde_json::Value, String> {
        serde_json::to_value(v).map_err(|e| e.to_string())
    }
    match name {
        "summary" => json(index.summary()),
        "list" => {
            let category: Category = serde_json::from_value(args["category"].clone()).map_err(|e| format!("category: {e}"))?;
            json(index.list(category, args["bank"].as_str()))
        }
        "details" => {
            let id = args["id"].as_str().ok_or("details needs an id")?;
            let item = index.parse_id(id).ok_or_else(|| format!("no item {id:?} in this set"))?;
            json(index.details(item))
        }
        "problems" => json(index.problem_views()),
        // items by name, across every type: `{ "query": "piano" }`
        "search" => {
            let text = args["query"].as_str().unwrap_or("").trim();
            if text.is_empty() {
                return json(Vec::<Found>::new());
            }
            json(index.resolve(text, 60).into_iter().map(|r| Found { id: index.id(r), name: index.title(r), kind: index.kind_label(r), category: index.category(r), bank: index.bank_of(r) }).collect::<Vec<_>>())
        }
        other => Err(format!("unknown query {other:?}")),
    }
}

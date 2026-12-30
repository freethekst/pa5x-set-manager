//! The problems list: one function per rule, each adding what it finds.
//!
//! Severity follows what the keyboard does: an **error** breaks loading or loses data (wrong
//! check value, missing audio, absurd PCM header, missing folder, over a limit); a **warning**
//! is something that plays wrong or may be refused (a sounding part selecting an empty slot, a
//! foreign build stamp, near a limit); **info** is worth knowing but harmless.

use crate::index::{NodeRef, SetIndex};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
    Info,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Info => "info",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Problem {
    pub severity: Severity,
    /// Stable rule code, e.g. `empty-slot`.
    pub kind: &'static str,
    /// The item to jump to, if the problem belongs to one.
    pub item: Option<NodeRef>,
    /// File the problem is in, relative to the set.
    pub file: Option<String>,
    pub message: String,
}

type Rule = fn(&SetIndex, &mut Vec<Problem>);

/// Every check, in the order problems are listed within a severity.
const RULES: &[Rule] = &[
    missing_folders,
    unreadable_files,
    check_values,
    kmp_consistency,
    sample_audio,
    pcm_headers,
    limits,
    empty_slots,
    sound_entries,
    missing_drum_samples,
    foreign_builds,
    damaged_clips,
    orphan_audio,
    encrypted_content,
    older_format,
];

pub fn find(index: &SetIndex) -> Vec<Problem> {
    let mut out = Vec::new();
    for rule in RULES {
        rule(index, &mut out);
    }
    out.sort_by_key(|p| p.severity); // stable: rule order is kept within a severity
    out
}

/// The build stamp most PCM samples carry: the keyboard this set was last saved on.
///
/// Only the set's own (plain) audio counts: encrypted MG content carries the stamp of whoever
/// made it, which says nothing about the keyboard. A set whose audio is all encrypted has no own
/// stamp, so audio copied into it keeps the stamp it came with.
pub fn own_stamp(index: &SetIndex) -> Option<String> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    let mut encrypted = false;
    for e in index.pcm_files.iter().flat_map(|f| &f.scan.entries).filter(|e| e.is_sample) {
        if e.encrypted {
            encrypted = true;
        } else if let Some(s) = &e.stamp {
            *counts.entry(s).or_default() += 1;
        }
    }
    let plain = counts.into_iter().max_by_key(|&(s, n)| (n, std::cmp::Reverse(s))).map(|(s, _)| s.to_string());
    if encrypted {
        plain
    } else {
        plain.or_else(|| index.kmp.stamp.clone())
    }
}

fn rel(index: &SetIndex, file: usize) -> String {
    index.files[file].rel.clone()
}

fn list(items: &[String], max: usize) -> String {
    let shown = items.iter().take(max).cloned().collect::<Vec<_>>().join(", ");
    if items.len() > max {
        format!("{shown} (+{} more)", items.len() - max)
    } else {
        shown
    }
}

/// One warning for all of them: the keyboard loads some sets without them (older ones lack the
/// newer folders), but a set written without them has failed Load All, so every write adds them.
fn missing_folders(index: &SetIndex, out: &mut Vec<Problem>) {
    let missing: Vec<&str> =
        index.model.standard_folders().iter().copied().filter(|f| !index.top_folders.iter().any(|t| t.eq_ignore_ascii_case(f))).collect();
    let Some(first) = missing.first() else { return };
    let (what, list) = if missing.len() == 1 { ("folder", first.to_string()) } else { ("folders", missing.join(", ")) };
    out.push(Problem {
        severity: Severity::Warning,
        kind: "missing-folder",
        item: None,
        file: Some(first.to_string()),
        message: format!("Standard {what} missing: {list}. A set saved by this program always gets them, as an empty folder can still matter to Load All"),
    });
}

fn unreadable_files(index: &SetIndex, out: &mut Vec<Problem>) {
    for (file, error) in &index.unreadable {
        out.push(Problem {
            severity: Severity::Error,
            kind: "unreadable",
            item: None,
            file: Some(rel(index, *file)),
            message: format!("Cannot be read: {error}"),
        });
    }
}

fn check_values(index: &SetIndex, out: &mut Vec<Problem>) {
    for (file, info) in index.korf.iter().filter(|(_, i)| !i.bad_checks.is_empty()) {
        let first = info.bad_checks[0];
        out.push(Problem {
            severity: Severity::Error,
            kind: "check-value",
            item: None,
            file: Some(rel(index, *file)),
            message: format!(
                "{} of {} directory entries have a wrong check value (first: entry {first}); the keyboard drops such an entry and every entry after it",
                info.bad_checks.len(),
                info.entries
            ),
        });
    }
}

fn kmp_consistency(index: &SetIndex, out: &mut Vec<Problem>) {
    if let Some(what) = &index.kmp.inconsistency {
        if index.kmp.older_format && what.contains("claim PCM file") {
            // the app can't repair this format; say it only if samples that have audio clash
            let mut seen = HashSet::new();
            let heard = index.kmp.samples.iter().filter(|s| index.pcm_by_id.contains_key(&s.pcm_id));
            if heard.into_iter().all(|s| seen.insert(s.address)) {
                return; // only samples without audio share an address; each is reported as such
            }
            out.push(Problem {
                severity: Severity::Error,
                kind: "kmp",
                item: None,
                file: index.kmp_file.map(|f| rel(index, f)),
                message: format!("RAM.KMP is inconsistent: {what}"),
            });
            return;
        }
        out.push(Problem {
            severity: Severity::Error,
            kind: "kmp",
            item: None,
            file: index.kmp_file.map(|f| rel(index, f)),
            message: if what.contains("claim PCM file") {
                format!("RAM.KMP is inconsistent: {what}. Clean up, Correct sample addresses, gives each sample the address its audio really has")
            } else {
                format!("RAM.KMP is inconsistent: {what}")
            },
        });
    }
}

fn sample_audio(index: &SetIndex, out: &mut Vec<Problem>) {
    for (i, s) in index.kmp.samples.iter().enumerate() {
        let item = Some(NodeRef::Sample(i));
        match index.pcm_by_id.get(&s.pcm_id) {
            None => out.push(Problem {
                severity: Severity::Error,
                kind: "missing-audio",
                item,
                file: None,
                message: format!("Sample \"{}\" has no audio: no PCM file holds its ID", s.name),
            }),
            Some(loc) => {
                let pcm = &index.pcm_files[loc.file as usize];
                let entry = &pcm.scan.entries[loc.entry as usize];
                if entry.address != Some(s.address) {
                    let (f, slot) = entry.address.unwrap_or((0, 0));
                    out.push(Problem {
                        severity: Severity::Error,
                        kind: "pcm-address",
                        item,
                        file: Some(rel(index, pcm.file)),
                        message: format!(
                            "Sample \"{}\" is recorded at PCM file {} slot {}, but its audio entry says file {} slot {slot}; Load All reports unlinked samples",
                            s.name,
                            s.address.0 as u32 + 1,
                            s.address.1,
                            f as u32 + 1
                        ),
                    });
                }
            }
        }
    }
}

fn pcm_headers(index: &SetIndex, out: &mut Vec<Problem>) {
    let sample_of: HashMap<[u8; 8], usize> = index.kmp.samples.iter().enumerate().map(|(i, s)| (s.pcm_id, i)).collect();
    for pcm in index.pcm_files.iter() {
        for (n, e) in pcm.scan.entries.iter().enumerate() {
            if let Some(what) = &e.header_error {
                let sample = e.sample_id.and_then(|id| sample_of.get(&id).copied());
                out.push(Problem {
                    severity: Severity::Error,
                    kind: "pcm-header",
                    item: sample.map(NodeRef::Sample),
                    file: Some(rel(index, pcm.file)),
                    message: format!("Audio entry {n} has a bad header: {what}; a bad frame count can make the keyboard abandon the whole load"),
                });
            }
        }
    }
}

fn limits(index: &SetIndex, out: &mut Vec<Problem>) {
    let (m, l) = (&index.memory, index.model.limits());
    let rows = [
        ("Samples", m.samples, l.samples as u64),
        ("Sample size", m.sample_bytes, l.sample_bytes),
        ("Preload buffer", m.preload_bytes, l.preload_bytes),
        ("Multisamples", m.multisamples, l.multisamples as u64),
        ("PCM files", m.pcm_files, l.pcm_files as u64),
    ];
    for (label, used, max) in rows {
        let percent = used as f64 * 100.0 / max as f64;
        let (severity, text) = if used > max {
            (Severity::Error, "is over the limit")
        } else if percent >= 90.0 {
            (Severity::Warning, "is nearly full")
        } else {
            continue;
        };
        out.push(Problem { severity, kind: "limit", item: None, file: None, message: format!("{label} {text}: {percent:.1}% of what the {} holds", index.model.name()) });
    }
}

fn empty_slots(index: &SetIndex, out: &mut Vec<Problem>) {
    for e in index.empty_refs.iter().filter(|e| e.sounding) {
        let tree = &index.trees[e.tree];
        let parts: Vec<String> = e.parts.iter().map(|&p| &tree.scan.parts[p as usize]).filter(|p| p.sounding()).map(|p| p.label()).collect();
        out.push(Problem {
            severity: Severity::Warning,
            kind: "empty-slot",
            item: Some(NodeRef::File(e.tree)),
            file: Some(rel(index, tree.file)),
            message: format!("{} selects {} #{}, which holds no sound; it will be silent", list(&parts, 3), index.model.sound_banks()[e.bank].name, e.slot),
        });
    }
}

fn sound_entries(index: &SetIndex, out: &mut Vec<Problem>) {
    for (i, s) in index.sounds.iter().enumerate() {
        let mut add = |severity, kind, message: String| {
            out.push(Problem { severity, kind, item: Some(NodeRef::Sound(i)), file: Some(rel(index, s.file)), message })
        };
        if let Some(e) = &s.scan.error {
            add(Severity::Error, "sound-data", format!("Sound \"{}\" cannot be decoded: {e}", s.scan.name));
        }
        if s.shadowed {
            add(Severity::Warning, "duplicate-slot", format!("Sound \"{}\" shares its slot with a later entry of {}", s.scan.name, s.bank_name));
        }
        if let (Some(bank), Some(code)) = (s.bank, s.scan.bank_code) {
            let own = &index.model.sound_banks()[bank];
            if own.code != code {
                let target = index.model.sound_banks().iter().find(|b| b.code == code).map_or("another bank", |b| b.name);
                add(Severity::Warning, "bank-byte", format!("Sound \"{}\" is in {} but its entry names {target}, which the keyboard offers as the load target", s.scan.name, own.name));
            }
        }
    }
}

/// A drum kit layer that is on and names a drum sample no `RAM.KMP` record has. The kit loads
/// and plays without that layer; loading it on its own, the keyboard says some items were not
/// found (confirmed on the keyboard).
fn missing_drum_samples(index: &SetIndex, out: &mut Vec<Problem>) {
    for (i, s) in index.sounds.iter().enumerate() {
        let missing = &s.scan.missing_drum_samples;
        if missing.is_empty() {
            continue;
        }
        let ids: Vec<String> = missing.iter().map(|id| id.iter().map(|b| format!("{b:02X}")).collect()).collect();
        let (count, them) = if missing.len() == 1 { ("a drum sample".to_string(), "It is") } else { (format!("{} drum samples", missing.len()), "They are") };
        out.push(Problem {
            severity: Severity::Warning,
            kind: "missing-drum-sample",
            item: Some(NodeRef::Sound(i)),
            file: None,
            message: format!(
                "\"{}\" has layers that play {count} this set does not have (ID {}). {them} silent, and the keyboard says some items were not found when the kit is loaded on its own",
                s.scan.name.trim(),
                list(&ids, 3)
            ),
        });
    }
}

/// The keyboard build of a stamp: its first part. Tag 6 is a history (`Z105A STD v1.4.2 //
/// KPM v5.2`): every tool that touched the entry appends itself, which says nothing about the build.
fn build_of(stamp: &str) -> &str {
    stamp.split(" // ").next().unwrap_or(stamp).trim()
}

/// One warning per foreign build, for the whole set.
fn foreign_builds(index: &SetIndex, out: &mut Vec<Problem>) {
    let Some(own) = index.own_stamp.as_deref().map(build_of) else { return };
    let mut foreign: HashMap<&str, (usize, Vec<usize>)> = HashMap::new();
    for pcm in index.pcm_files.iter() {
        for e in pcm.scan.entries.iter().filter(|e| e.is_sample && !e.encrypted) {
            if let Some(b) = e.stamp.as_deref().map(build_of).filter(|b| *b != own) {
                let f = foreign.entry(b).or_default();
                f.0 += 1;
                if f.1.last() != Some(&pcm.file) {
                    f.1.push(pcm.file);
                }
            }
        }
    }
    let mut foreign: Vec<_> = foreign.into_iter().collect();
    foreign.sort_by(|a, b| b.1 .0.cmp(&a.1 .0).then(a.0.cmp(b.0)));
    for (build, (n, files)) in foreign {
        out.push(Problem {
            severity: Severity::Warning,
            kind: "foreign-build",
            item: None,
            file: Some(rel(index, files[0])),
            message: format!(
                "{n} sample(s) in {} PCM file(s) are stamped \"{build}\", not this set's \"{own}\"; the keyboard may refuse them as unlinked",
                files.len()
            ),
        });
    }
    let mg = index.pcm_files.iter().any(|f| f.scan.entries.iter().any(|e| e.encrypted));
    if let Some(stamp) = index.kmp.stamp.as_deref().filter(|s| build_of(s) != own && !mg) {
        out.push(Problem {
            severity: Severity::Warning,
            kind: "foreign-build",
            item: None,
            file: index.kmp_file.map(|f| rel(index, f)),
            message: format!("RAM.KMP is stamped \"{stamp}\", not \"{own}\" like the samples"),
        });
    }
}

fn damaged_clips(index: &SetIndex, out: &mut Vec<Problem>) {
    for (t, tree) in index.trees.iter().enumerate().filter(|(_, t)| t.scan.damaged_clips > 0) {
        out.push(Problem {
            severity: Severity::Warning,
            kind: "midi",
            item: Some(NodeRef::File(t)),
            file: Some(rel(index, tree.file)),
            message: format!("{} MIDI clip(s) end in the middle of an event", tree.scan.damaged_clips),
        });
    }
}

fn orphan_audio(index: &SetIndex, out: &mut Vec<Problem>) {
    let known: std::collections::HashSet<[u8; 8]> = index.kmp.samples.iter().map(|s| s.pcm_id).collect();
    for pcm in index.pcm_files.iter() {
        let n = pcm.scan.entries.iter().filter(|e| e.is_sample && !e.sample_id.is_some_and(|id| known.contains(&id))).count();
        if n > 0 {
            out.push(Problem {
                severity: Severity::Info,
                kind: "orphan-audio",
                item: None,
                file: Some(rel(index, pcm.file)),
                message: format!("{n} audio entr{} no sample record points at; they still count against memory", if n == 1 { "y" } else { "ies" }),
            });
        }
    }
}

/// Encrypted MG content: kept exactly as it is. Said once, so the rest of the list stays readable.
fn older_format(index: &SetIndex, out: &mut Vec<Problem>) {
    if index.kmp.older_format {
        out.push(Problem {
            severity: Severity::Info,
            kind: "older-format",
            item: None,
            file: index.kmp_file.map(|f| rel(index, f)),
            message: crate::edit::older_format_message(index),
        });
    }
}

fn encrypted_content(index: &SetIndex, out: &mut Vec<Problem>) {
    let sounds = index.sounds.iter().filter(|s| s.scan.encrypted).count();
    let files = index.trees.iter().filter(|t| t.scan.encrypted).count();
    let audio: usize = index.pcm_files.iter().map(|f| f.scan.entries.iter().filter(|e| e.encrypted).count()).sum();
    if sounds + files + audio == 0 {
        return;
    }
    let mut what = Vec::new();
    if sounds > 0 {
        what.push(format!("{sounds} sound(s) and drum kit(s)"));
    }
    if files > 0 {
        what.push(format!("{files} style(s), keyboard set(s) or pad(s)"));
    }
    if audio > 0 {
        what.push(format!("{audio} audio entr{}", if audio == 1 { "y" } else { "ies" }));
    }
    out.push(Problem {
        severity: Severity::Info,
        kind: "encrypted",
        item: None,
        file: None,
        message: format!(
            "This set holds encrypted MG content ({}). It is kept exactly as it is: it cannot be moved, renamed, deleted or copied to another set, and Clean up leaves the sample side alone. Normal content can be added and organised around it",
            what.join(", ")
        ),
    });
}

/// Counts for the summary: `(errors, warnings, infos)`.
pub fn counts(problems: &[Problem]) -> (usize, usize, usize) {
    let n = |s| problems.iter().filter(|p| p.severity == s).count();
    (n(Severity::Error), n(Severity::Warning), n(Severity::Info))
}

/// References to empty slots that are *not* problems because the part cannot sound.
pub fn silent_empty_refs(index: &SetIndex) -> usize {
    index.empty_refs.iter().filter(|e| !e.sounding).count()
}

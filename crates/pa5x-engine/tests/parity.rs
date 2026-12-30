//! Parity of the index and reference graph with the Python reference (`kst/analyze_set.py`,
//! `kstlib.set_capacity`): which multisamples and drum samples every user sound needs, which
//! files select each user sound, which selections point at an empty slot, and the memory figures.
//!
//! `kst/tests/parity_dump.py analysis` writes the reference manifest; this test builds the same
//! lines from a `SetIndex` and requires them to be identical. Skipped with a message when the
//! keyboard-saved set named by `PA5X_TEST_SET` or Python is missing.

use pa5x_engine::{open_set, NodeRef, OpenOptions, SetIndex};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

fn hex(b: &[u8]) -> String {
    b.iter().map(|c| format!("{c:02x}")).collect()
}

fn kst_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../kst")
}

fn test_set() -> Option<PathBuf> {
    let Ok(set) = std::env::var("PA5X_TEST_SET") else {
        eprintln!("skipped: PA5X_TEST_SET is not set");
        return None;
    };
    let root = PathBuf::from(&set);
    if !root.is_dir() {
        eprintln!("skipped: {set} not found");
        return None;
    }
    Some(root)
}

fn reference_manifest(name: &str, args: &[&str]) -> Option<String> {
    let script = kst_dir().join("tests/parity_dump.py");
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let mtime = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let newest = ["kstlib.py", "analyze_set.py", "tests/parity_dump.py"].iter().filter_map(|f| mtime(&kst_dir().join(f))).max();
    let fresh = matches!((mtime(&out), newest), (Some(o), Some(s)) if o > s) && std::env::var_os("PA5X_PARITY_REFRESH").is_none();
    if !fresh {
        let python = std::env::var("PA5X_PYTHON").unwrap_or_else(|_| "python".into());
        match Command::new(&python).arg(&script).args(args).arg(&out).status() {
            Err(e) => {
                eprintln!("skipped: cannot run {python}: {e}");
                return None;
            }
            Ok(s) => assert!(s.success(), "parity_dump.py failed: {s}"),
        }
    }
    Some(std::fs::read_to_string(&out).expect("read reference manifest"))
}

fn assert_same(ours: &str, reference: &str) {
    let (a, b): (Vec<_>, Vec<_>) = (ours.lines().collect(), reference.lines().collect());
    let diffs: Vec<String> = (0..a.len().max(b.len()))
        .filter(|&i| a.get(i) != b.get(i))
        .take(10)
        .map(|i| format!("line {}:\n  rust:   {}\n  python: {}", i + 1, a.get(i).unwrap_or(&"<none>"), b.get(i).unwrap_or(&"<none>")))
        .collect();
    assert!(diffs.is_empty(), "Rust and the Python reference disagree ({} vs {} lines). First differences:\n{}", a.len(), b.len(), diffs.join("\n"));
}

fn csv(v: &[u32]) -> String {
    v.iter().map(u32::to_string).collect::<Vec<_>>().join(",")
}

fn manifest(index: &SetIndex) -> String {
    let mut out = String::new();
    // the sound in each slot: the last entry wins, as in the reference's dictionary
    let mut sounds: BTreeMap<(String, u8), usize> = BTreeMap::new();
    for (i, s) in index.sounds.iter().enumerate() {
        if let (Some(slot), false) = (s.scan.slot, s.shadowed) {
            sounds.insert((s.bank_name.clone(), slot), i);
        }
    }
    let mut used_ms = BTreeSet::new();
    for ((bank, slot), &i) in &sounds {
        let s = &index.sounds[i].scan;
        used_ms.extend(s.multisamples.iter().copied());
        let name = pa5x_format::latin1_encode(&s.name).expect("names are Latin-1");
        writeln!(out, "sound\t{bank}\t{slot}\t{}\t{}\t{}", hex(&name), csv(&s.multisamples), csv(&s.drum_samples)).unwrap();
    }

    // every sound selection in every tree file, split into filled and empty slots
    let mut refs: BTreeMap<(String, u8), BTreeSet<&str>> = BTreeMap::new();
    let mut dangling: BTreeMap<(String, u8), BTreeSet<&str>> = BTreeMap::new();
    for tree in &index.trees {
        let rel = index.files[tree.file].rel.as_str();
        for &[msb, lsb, program] in tree.scan.parts.iter().flat_map(|p| &p.programs) {
            let Some(bank) = index.model.bank_from_midi(msb, lsb) else { continue };
            let name = index.model.sound_banks()[bank].name.to_string();
            let table = if sounds.contains_key(&(name.clone(), program)) { &mut refs } else { &mut dangling };
            table.entry((name, program)).or_default().insert(rel);
        }
    }
    for (label, table) in [("ref", &refs), ("dangling", &dangling)] {
        for ((bank, pc), files) in table {
            let joined = files.iter().copied().collect::<Vec<_>>().join("\n");
            writeln!(out, "{label}\t{bank}\t{pc}\t{}\t{}", files.len(), hex(&Sha256::digest(joined.as_bytes())[..16])).unwrap();
        }
    }
    let dangling_files: usize = dangling.values().map(BTreeSet::len).sum();
    writeln!(out, "summary\t{}\t{}\t{}\t{dangling_files}\t{}", sounds.len(), refs.len(), dangling.len(), used_ms.len()).unwrap();
    let unused: Vec<u32> = (0..index.kmp.multisamples.len() as u32).filter(|j| !used_ms.contains(j)).collect();
    writeln!(out, "unused_ms\t{}", csv(&unused)).unwrap();
    let m = &index.memory;
    writeln!(out, "cap\tdrum_samples\t{}\ncap\tmultisamples\t{}\ncap\tpcm_chunks\t{}", m.drum_samples, m.multisamples, m.pcm_chunks).unwrap();
    writeln!(out, "cap\tpreload_bytes\t{}\ncap\tsample_bytes\t{}\ncap\tsamples\t{}", m.preload_bytes, m.sample_bytes, m.samples).unwrap();
    out
}

#[test]
fn analysis_matches_the_reference_with_and_without_cache() {
    let Some(root) = test_set() else { return };
    let Some(reference) = reference_manifest("parity_analysis.tsv", &["analysis", &root.to_string_lossy()]) else { return };
    let cache = Path::new(env!("CARGO_TARGET_TMPDIR")).join("index-cache");
    let _ = std::fs::remove_dir_all(&cache);
    let opts = OpenOptions { use_cache: true, cache_dir: Some(cache) };

    let (fresh, t1) = open_set(&root, &opts).expect("open set");
    assert_eq!((t1.from_cache, t1.scanned), (0, t1.files), "first open scans everything");
    let ours = manifest(&fresh);
    assert_same(&ours, &reference);

    // the same answers must come back from the cache, without reading any file again
    let (cached, t2) = open_set(&root, &opts).expect("open cached set");
    assert_eq!((t2.from_cache, t2.scanned), (t2.files, 0), "second open reuses every file");
    assert!(manifest(&cached) == ours, "cached index differs from a fresh scan");
    assert_eq!(cached.problems.len(), fresh.problems.len());
    assert_eq!(cached.memory, fresh.memory);

    // the graph is the same data seen from the other side
    let (mut uses, mut used_by) = (0, 0);
    for n in 0..fresh.node_count() as u32 {
        for e in &fresh.uses[n as usize] {
            assert!(fresh.used_by[e.node as usize].iter().any(|b| b.node == n), "edge without its mirror");
            uses += 1;
        }
        used_by += fresh.used_by[n as usize].len();
        assert_eq!(fresh.node(fresh.node_ref(n)), n);
        assert_eq!(fresh.parse_id(&fresh.id(fresh.node_ref(n))), Some(fresh.node_ref(n)), "ID does not round-trip");
    }
    assert_eq!(uses, used_by);
    // empty-slot references are exactly the reference's dangling ones, split by whether they sound
    let dangling_lines = reference.lines().filter(|l| l.starts_with("dangling\t")).count();
    let slots: BTreeSet<(usize, u8)> = fresh.empty_refs.iter().map(|e| (e.bank, e.slot)).collect();
    assert_eq!(slots.len(), dangling_lines);
    let _ = NodeRef::File(0);
    eprintln!(
        "identical to analyze_set.py: {} lines; {uses} references; fresh open {:.0} ms, cached {:.0} ms",
        ours.lines().count(),
        t1.total_ms,
        t2.total_ms
    );
}

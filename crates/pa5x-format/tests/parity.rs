//! Parity with the Python reference (`kst/kstlib.py`, `kst/sampledb.py`).
//!
//! `kst/tests/parity_dump.py` writes a manifest of what the reference produces: for every file of
//! a set, the hash of the rebuilt file, every directory entry, every decompressed chunk and every
//! chunk re-compressed by the reference encoder, plus the KMP tables and the memory figures.
//! These tests build the same manifest with `pa5x-format` and require the two to be identical.
//!
//! - `synthetic_parity` needs only Python.
//! - `real_set_parity` also needs a keyboard-saved set, named by `PA5X_TEST_SET`.
//!
//! Each is skipped with a message when its inputs are missing. `PA5X_PYTHON` picks the
//! interpreter. Nothing is ever written to the set.

use pa5x_format::korf::{tag, KorfFile};
use pa5x_format::{check::entry_check, kmp::Kmp, korf, latin1_encode, oc31, pcm, tree};
use rayon::prelude::*;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

fn hex(b: &[u8]) -> String {
    b.iter().fold(String::with_capacity(b.len() * 2), |mut s, c| {
        write!(s, "{c:02x}").unwrap();
        s
    })
}

fn sha(b: &[u8]) -> String {
    hex(&Sha256::digest(b)[..16])
}

fn finish(h: Sha256) -> String {
    hex(&h.finalize()[..16])
}

fn compressed_sha(raw: &[u8]) -> String {
    match oc31::compress(raw) {
        Ok(c) => {
            assert!(c[8] == 0 || (2..16).contains(&c[8]), "stream must open with a literal run of 4 or more");
            assert_eq!(oc31::decompress(&c).expect("our own stream decodes"), raw, "OC31 round trip");
            sha(&c)
        }
        Err(_) => "ERR".into(),
    }
}

fn kst_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../kst")
}

/// Run the reference dump (or reuse a manifest newer than the Python sources).
fn reference_manifest(name: &str, args: &[&str]) -> Option<String> {
    let script = kst_dir().join("tests/parity_dump.py");
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let mtime = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let newest_source = ["kstlib.py", "sampledb.py", "tests/parity_dump.py"]
        .iter()
        .filter_map(|f| mtime(&kst_dir().join(f)))
        .max();
    let fresh = matches!((mtime(&out), newest_source), (Some(o), Some(s)) if o > s)
        && std::env::var_os("PA5X_PARITY_REFRESH").is_none();
    if !fresh {
        let python = std::env::var("PA5X_PYTHON").unwrap_or_else(|_| "python".into());
        let status = Command::new(&python).arg(&script).args(args).arg(&out).status();
        match status {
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
    assert!(
        diffs.is_empty(),
        "Rust and the Python reference disagree ({} vs {} lines). First differences:\n{}",
        a.len(),
        b.len(),
        diffs.join("\n")
    );
}

// ---------------------------------------------------------------- synthetic data

struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> usize {
        self.0 = (self.0 * 1103515245 + 12345) & 0x7FFF_FFFF;
        (self.0 >> 16) as usize
    }
}

/// Same generator as `gen` in parity_dump.py.
fn gen(seed: u64, n: usize, alphabet: usize, max_dist: usize, max_len: usize) -> Vec<u8> {
    let mut r = Lcg(seed & 0x7FFF_FFFF);
    let mut out = Vec::with_capacity(n);
    while out.len() < n {
        if out.len() > 8 && r.next() % 4 == 0 {
            let ln = 3 + r.next() % max_len;
            let dist = 1 + r.next() % out.len().min(max_dist);
            for _ in 0..ln {
                if out.len() >= n {
                    break;
                }
                out.push(out[out.len() - dist]);
            }
        } else {
            out.push((r.next() % alphabet) as u8);
        }
    }
    out
}

const SIZES: [usize; 17] = [0, 1, 3, 4, 5, 8, 17, 18, 19, 100, 273, 274, 275, 300, 1000, 5000, 40000];
const PARAMS: [(usize, usize, usize); 8] = [
    (256, 100, 6),
    (256, 3000, 40),
    (16, 20000, 400),
    (2, 50, 6),
    (4, 20000, 40),
    (256, 20000, 400),
    (1, 1, 3),
    (64, 2048, 8),
];

#[test]
fn synthetic_parity() {
    let Some(reference) = reference_manifest("parity_synthetic.tsv", &["synthetic"]) else { return };
    let mut ours = String::new();
    let (mut case, mut encoded) = (0u64, 0);
    for n in SIZES {
        for (a, d, l) in PARAMS {
            let data = gen(case * 7919 + 1, n, a, d, l);
            let c = compressed_sha(&data);
            encoded += (c != "ERR") as usize;
            writeln!(ours, "syn\t{case}\t{n}\t{}\t{c}\t{}", sha(&data), hex(&entry_check(&data))).unwrap();
            case += 1;
        }
    }
    assert_same(&ours, &reference);
    assert!(encoded > 60, "only {encoded} cases were encodable; the test data is too weak");
    eprintln!("{case} synthetic cases identical ({encoded} encoded, {} refused by both)", case as usize - encoded);
}

// ---------------------------------------------------------------- a real set

fn files_under(root: &Path) -> Vec<String> {
    fn go(dir: &Path, root: &Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).expect("read set folder") {
            let p = e.expect("dir entry").path();
            if p.is_dir() {
                go(&p, root, out);
            } else {
                out.push(p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let mut out = Vec::new();
    go(root, root, &mut out);
    out.sort();
    out
}

#[derive(Default)]
struct FileReport {
    lines: String,
    /// For `PCM/RAMnn.PCM`: file number and each entry's (sample id, tag 0).
    pcm: Option<(u32, Vec<(Vec<u8>, Vec<u8>)>)>,
    trees: usize,
    korfs: usize,
    entries: usize,
    streams: usize,
    reencoded: usize,
    samples: usize,
}

fn tree_report(rel: &str, b: &[u8], r: &mut FileReport) -> pa5x_format::Result<()> {
    let root = tree::parse(b)?;
    let built = root.build()?;
    let mut h = Sha256::new();
    let mut count = 0;
    root.walk(&mut |path, node| {
        let size = node.data().map_or(node.children().len(), <[u8]>::len);
        h.update(node.kind());
        h.update([0]);
        h.update(latin1_encode(&path.join("/")).expect("latin-1 path"));
        h.update(format!("\0{size}\n"));
        count += 1;
    });
    writeln!(r.lines, "tree\t{rel}\t{}\t{}\t{}\t{count}\t{}", b.len(), sha(&built), (built == b) as u8, finish(h)).unwrap();
    assert!(built == b, "{rel}: tree does not rebuild byte-for-byte");
    r.trees += 1;
    Ok(())
}

fn korf_report(rel: &str, b: &[u8], r: &mut FileReport) -> pa5x_format::Result<()> {
    let kf = KorfFile::parse(b)?;
    let built = kf.build()?;
    writeln!(
        r.lines,
        "korf\t{rel}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
        b.len(),
        sha(&built),
        (built == b) as u8,
        kf.entries.len(),
        kf.kbeg_present as u8,
        hex(&kf.header_id),
        sha(&kf.header_payload),
        hex(&kf.dir_chunk_id)
    )
    .unwrap();
    let is_pcm = rel
        .strip_prefix("PCM/RAM")
        .and_then(|s| s.strip_suffix(".PCM"))
        .filter(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()))
        .and_then(|s| s.parse::<u32>().ok());
    let mut addresses = Vec::new();
    for (i, e) in kf.entries.iter().enumerate() {
        let head = e.directory_head()?;
        let slot = e.slot().map_or("-".to_string(), |s| s.to_string());
        writeln!(
            r.lines,
            "entry\t{rel}\t{i}\t{}\t{}\t{slot}\t{}\t{}\t{}\t{}\t{}",
            hex(&e.chunk_id),
            hex(e.name_bytes()),
            hex(&e.stored_check),
            hex(&entry_check(&head)),
            sha(&head[2..]),
            e.payload.len(),
            sha(&e.payload)
        )
        .unwrap();
        if e.compressed() {
            let raw = e.data()?;
            let c = compressed_sha(&raw);
            r.reencoded += (c != "ERR") as usize;
            r.streams += 1;
            writeln!(r.lines, "oc31\t{rel}\t{i}\t{}\t{}\t{c}", raw.len(), sha(&raw)).unwrap();
        }
        if is_pcm.is_some() {
            if let (Some(id), Some(f0)) = (e.field(tag::SAMPLE_ID), e.field(tag::ADDRESS)) {
                addresses.push((id.to_vec(), f0.to_vec()));
            }
            if u32::from_be_bytes(e.chunk_id) == pcm::CHUNK_ID {
                let h = pcm::PcmHeader::parse(&e.payload)?;
                h.validate(e.payload.len()).unwrap_or_else(|x| panic!("{rel} entry {i}: {x}"));
                assert_eq!(Some(&h.sample_id[..]), e.field(tag::SAMPLE_ID), "{rel} entry {i}: header id != tag 4");
                r.samples += 1;
            }
        }
    }
    assert!(built == b, "{rel}: KORF file does not rebuild byte-for-byte");
    assert!(kf.bad_checks()?.is_empty(), "{rel}: stored check values differ from ours");
    r.pcm = is_pcm.map(|n| (n, addresses));
    r.korfs += 1;
    r.entries += kf.entries.len();
    Ok(())
}

fn file_report(root: &Path, rel: &str) -> FileReport {
    let b = std::fs::read(root.join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"));
    let mut r = FileReport::default();
    let result = if b.starts_with(b"Root\0") {
        tree_report(rel, &b, &mut r)
    } else if b.starts_with(&korf::MAGIC) {
        korf_report(rel, &b, &mut r)
    } else {
        writeln!(r.lines, "other\t{rel}\t{}", b.len()).unwrap();
        Ok(())
    };
    if let Err(e) = result {
        eprintln!("{rel}: {e}");
        r = FileReport { lines: format!("error\t{rel}\n"), ..Default::default() };
    }
    r
}

fn kmp_report(root: &Path, pcm_addr: &HashMap<Vec<u8>, Vec<u8>>, out: &mut String) {
    let b = std::fs::read(root.join("MULTISMP/RAM.KMP")).expect("read RAM.KMP");
    let kf = KorfFile::parse(&b).expect("parse RAM.KMP");
    let raw = kf.entries[0].data().expect("KMP data");
    let k = Kmp::parse(&raw).expect("parse KMP body");
    writeln!(out, "kmp\tcounts\t{}\t{}\t{}\t{}", k.samples.len(), k.drums.len(), k.zones.len(), k.multisamples.len()).unwrap();

    let mut h = Sha256::new();
    for i in 0..k.samples.len() {
        h.update(k.sample_name(i));
        h.update(format!("|{}|{}|{}\n", hex(&k.sample_pcm_id(i)), k.sample_rate(i), k.sample_root_key(i)));
    }
    writeln!(out, "kmp\tsamples\t{}", finish(h)).unwrap();

    let mut h = Sha256::new();
    for z in 0..k.zones.len() {
        let s = k.zone_sample(z).map_or("-".to_string(), |s| s.to_string());
        h.update(format!("{s}|{}|{}\n", k.zone_top_key(z), k.zone_root_key(z)));
    }
    writeln!(out, "kmp\tzones\t{}", finish(h)).unwrap();

    let mut h = Sha256::new();
    for j in 0..k.multisamples.len() {
        h.update(k.ms_name(j));
        h.update(format!("|{}|{}|{}|{}\n", k.ms_first_zone(j), k.ms_keymap_zone_count(j), hex(k.ms_keymap(j)), hex(&k.ms_id(j))));
    }
    writeln!(out, "kmp\tmultisamples\t{}", finish(h)).unwrap();

    let mut ids: Vec<_> = k.drum_index_by_id().into_iter().collect();
    ids.sort();
    let mut h = Sha256::new();
    for (id, n) in &ids {
        h.update(format!("{}|{n}\n", hex(id)));
    }
    writeln!(out, "kmp\tdrums\t{}\t{}", ids.len(), finish(h)).unwrap();

    k.validate().expect("KMP cross-references are consistent");
    let rebuilt = k.build().expect("build KMP body");
    assert!(rebuilt == *raw, "KMP record model does not round-trip");
    let mut file = kf.clone();
    file.entries[0].set_data(rebuilt.clone(), Some(false)).unwrap();
    let file_bytes = file.build().unwrap();
    writeln!(out, "kmp\tmodel\t{}\t{}\t{}", sha(&rebuilt), sha(&file_bytes), (file_bytes == b) as u8).unwrap();

    let mut h = Sha256::new();
    for j in 0..k.multisamples.len() {
        let r = k.ms_zone_range(j);
        h.update(format!("{}|{}\n", r.start, r.end));
    }
    writeln!(out, "kmp\tranges\t{}", finish(h)).unwrap();

    let bad = (0..k.samples.len())
        .filter(|&i| {
            let (file, slot) = k.sample_pcm_address(i);
            pcm_addr.get(&k.sample_pcm_id(i)[..]).is_none_or(|f0| (f0[1], f0[2]) != (file, slot))
        })
        .count();
    writeln!(out, "kmp\tbad_addresses\t{bad}").unwrap();
}

fn capacity_report(root: &Path, files: &[String], kmp: Option<&Kmp>, out: &mut String) {
    let sizes: Vec<u64> = files
        .iter()
        .filter(|f| f.starts_with("PCM/") && !f[4..].contains('/') && f.to_ascii_uppercase().ends_with(".PCM"))
        .flat_map(|f| pcm::chunk_sizes(&root.join(f)).expect("scan PCM chunk headers"))
        .collect();
    let (alloc, preload) = pcm::memory(sizes.iter().copied());
    let (ns, nd, nm) = kmp.map_or((0, 0, 0), |k| (k.samples.len(), k.drums.len(), k.multisamples.len()));
    // keys in sorted order, as the reference prints them
    writeln!(out, "cap\tdrum_samples\t{nd}\ncap\tmultisamples\t{nm}\ncap\tpcm_chunks\t{}", sizes.len()).unwrap();
    writeln!(out, "cap\tpreload_bytes\t{preload}\ncap\tsample_bytes\t{alloc}\ncap\tsamples\t{ns}").unwrap();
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

#[test]
fn real_set_parity() {
    let Some(root) = test_set() else { return };
    let Some(reference) = reference_manifest("parity_set.tsv", &["set", &root.to_string_lossy()]) else { return };

    let started = std::time::Instant::now();
    let files = files_under(&root);
    let reports: Vec<FileReport> = files.par_iter().map(|rel| file_report(&root, rel)).collect();

    let mut ours = String::new();
    let mut pcm_files: Vec<&(u32, Vec<(Vec<u8>, Vec<u8>)>)> = Vec::new();
    let mut total = FileReport::default();
    for r in &reports {
        ours.push_str(&r.lines);
        pcm_files.extend(&r.pcm);
        total.trees += r.trees;
        total.korfs += r.korfs;
        total.entries += r.entries;
        total.streams += r.streams;
        total.reencoded += r.reencoded;
        total.samples += r.samples;
    }
    let kmp_path = root.join("MULTISMP/RAM.KMP");
    let mut kmp = None;
    if kmp_path.is_file() {
        // later files win, in numeric file order, like SampleDB.pcm_index
        pcm_files.sort_by_key(|(n, _)| *n);
        let pcm_addr: HashMap<Vec<u8>, Vec<u8>> = pcm_files.iter().flat_map(|(_, v)| v.iter().cloned()).collect();
        kmp_report(&root, &pcm_addr, &mut ours);
        let b = std::fs::read(&kmp_path).unwrap();
        kmp = Some(Kmp::parse(&KorfFile::parse(&b).unwrap().entries[0].data().unwrap()).unwrap());
    }
    capacity_report(&root, &files, kmp.as_ref(), &mut ours);
    let rust_time = started.elapsed();

    assert_same(&ours, &reference);
    assert!(!ours.contains("\nerror\t") && !ours.starts_with("error\t"), "some files failed to parse");
    assert!(ours.contains("kmp\tbad_addresses\t0\n") || kmp.is_none(), "sample records and PCM entries disagree");
    eprintln!(
        "identical to the Python reference: {} tree files, {} KORF files, {} directory entries, \
         {} OC31 streams decoded ({} re-encoded byte-identically, {} refused by both encoders), \
         {} PCM headers checked; {} manifest lines in {:.1?}",
        total.trees,
        total.korfs,
        total.entries,
        total.streams,
        total.reencoded,
        total.streams - total.reencoded,
        total.samples,
        ours.lines().count(),
        rust_time
    );
}

/// `PA5X_TEST_WAV` names a WAV the reference tools exported from the test set's RAM01.PCM.
#[test]
fn wav_export_matches_the_reference_file() {
    let Some(root) = test_set() else { return };
    let Some(want) = std::env::var_os("PA5X_TEST_WAV").and_then(|p| std::fs::read(p).ok()) else {
        eprintln!("skipped: no reference WAV (PA5X_TEST_WAV)");
        return;
    };
    let b = std::fs::read(root.join("PCM/RAM01.PCM")).expect("read RAM01.PCM");
    let kf = KorfFile::parse(&b).unwrap();
    assert!(kf.entries.iter().any(|e| pcm::to_wav(&e.payload).is_ok_and(|w| w == want)), "no sample exports to the reference WAV");
}

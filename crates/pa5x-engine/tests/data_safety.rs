//! Synthetic regressions for sample pruning, import collisions and export safety.
use pa5x_engine::edit::{self, Command, Workspace};
use pa5x_engine::import::layout;
use pa5x_engine::write::{save_as, SaveOptions};
use pa5x_engine::{open_set, OpenOptions};
use pa5x_format::kmp::{Kmp, DRUM_REC, DRUM_REFS, MS_REC, NONE, SAMPLE_REC, ZONE_REC};
use pa5x_format::korf::{tag, Entry, Field, KorfFile};
use pa5x_format::tree::Node;
use std::borrow::Cow;
use std::fs;
use std::path::{Path, PathBuf};

const MAP: &str = "MULTISMP/RAM.KMP";
const PCM: &str = "PCM/RAM01.PCM";
const BANK: &str = "SOUND/USER01.PCG";
const SOUND: &str = "sound:USER01/0";
const KIT: &str = "sound:USERDK01/0";

// Small synthetic KORF fixtures from the import tests.
fn korf(entries: Vec<Entry<'static>>) -> Vec<u8> {
    KorfFile { header_id: [2, 0, 0, 0x18], header_payload: b"\x0b\0\0\0\0\0\0KORF\0".to_vec(), dir_chunk_id: [5, 1, 0, 0x18], entries, kbeg_present: true }.build().unwrap()
}
fn name_field(name: &str) -> Field {
    let mut n = name.as_bytes().to_vec();
    n.resize(28, 0);
    Field { tag: tag::NAME, data: n }
}
/// A sound bank; each sound's data is its name followed by the IDs it uses.
fn sound_bank(code: u8, sounds: &[(u8, &str, &[[u8; 8]])]) -> Vec<u8> {
    korf(
        sounds
            .iter()
            .map(|&(slot, name, ids)| Entry {
                fields: vec![name_field(name), Field { tag: tag::ADDRESS, data: vec![4, code, slot] }, Field { tag: tag::FORMAT, data: vec![8, 0] }, Field { tag: tag::HISTORY, data: b"Z105A ORT v1.4.3".to_vec() }],
                stored_check: [0; 4],
                chunk_id: [0x10, 0x08, 0x00, 0x18],
                payload: Cow::Owned([format!("data of {name} ").as_bytes(), ids.as_flattened()].concat()),
            })
            .collect(),
    )
}
fn id(kind: u8, n: u8) -> [u8; 8] {
    [kind, 0x5A, 0xC3, 0x11, 0x22, 0x33, 0x44, n]
}

/// The sample side of a set: samples (ID number, audio length), multisamples (ID number, the
/// samples of its zones) and drum samples (ID number, its sample).
struct Samples<'a> {
    stamp: &'a str,
    samples: &'a [(u8, usize)],
    multisamples: &'a [(u8, &'a [u32])],
    drums: &'a [(u8, u32)],
    /// Samples per PCM file.
    per_file: usize,
}

impl Samples<'_> {
    fn write(&self, set: &Path) {
        let put = |rel: String, bytes: Vec<u8>| {
            std::fs::create_dir_all(set.join(&rel).parent().unwrap()).unwrap();
            std::fs::write(set.join(rel), bytes).unwrap();
        };
        let mut kmp = Kmp { header: [0x0103, 0, 0, 0, 0, 0, 0, 0], pad: [0, 0], samples: vec![], drums: vec![], zones: vec![], multisamples: vec![] };
        let mut files: Vec<Vec<Entry<'static>>> = Vec::new();
        for (i, &(n, len)) in self.samples.iter().enumerate() {
            let (file, slot) = (i / self.per_file, i % self.per_file);
            let mut rec = [0xFFu8; SAMPLE_REC];
            rec[..6].copy_from_slice(&[0, 0, 0, 0, 0x02, 0x10]);
            rec[59..107].fill(0);
            let name = format!("Sample {n}");
            rec[75..75 + name.len()].copy_from_slice(name.as_bytes());
            rec[107..115].copy_from_slice(&id(0xA0, n));
            (rec[115], rec[116]) = (file as u8, slot as u8);
            rec[117..119].fill(0);
            rec[119..121].copy_from_slice(&48000u16.to_be_bytes());
            rec[121] = 60;
            kmp.samples.push(rec);
            // 82-byte header, then 16-bit mono audio
            let mut payload = vec![0u8; 82 + len];
            payload[8..16].copy_from_slice(&id(0xA0, n));
            (payload[0x10], payload[0x11]) = (1, 0x10);
            payload[0x14..0x16].copy_from_slice(&48000u16.to_be_bytes());
            payload[0x16..0x1A].copy_from_slice(&((len / 2) as u32).to_be_bytes());
            payload[82..].iter_mut().enumerate().for_each(|(k, b)| *b = (k as u8).wrapping_mul(n));
            if files.len() <= file {
                files.push(Vec::new());
            }
            files[file].push(Entry {
                fields: vec![
                    name_field(&name),
                    Field { tag: tag::ADDRESS, data: vec![6, file as u8, slot as u8] },
                    Field { tag: tag::FORMAT, data: vec![2, 0] },
                    Field { tag: tag::SAMPLE_ID, data: id(0xA0, n).to_vec() },
                    Field { tag: tag::HISTORY, data: self.stamp.as_bytes().to_vec() },
                ],
                stored_check: [0; 4],
                chunk_id: [0x12, 0x02, 0x00, 0x10],
                payload: Cow::Owned(payload),
            });
        }
        for &(n, zones) in self.multisamples {
            let mut rec = [0u8; MS_REC];
            let name = format!("Multi {n}");
            rec[..name.len()].copy_from_slice(name.as_bytes());
            rec[34..36].copy_from_slice(&(kmp.zones.len() as u16).to_be_bytes());
            rec[36..164].fill(0xFF);
            for (z, &s) in zones.iter().enumerate() {
                rec[36 + 48 + z] = z as u8;
                let mut zone = [0u8; ZONE_REC];
                zone[..4].copy_from_slice(&s.to_be_bytes());
                (zone[10], zone[11]) = (127, 60);
                kmp.zones.push(zone);
            }
            rec[168..176].copy_from_slice(&id(0xB0, n));
            kmp.multisamples.push(rec);
        }
        for &(n, s) in self.drums {
            let mut rec = [0u8; DRUM_REC];
            for o in DRUM_REFS {
                rec[o..o + 4].copy_from_slice(&NONE.to_be_bytes());
            }
            rec[32..36].copy_from_slice(&s.to_be_bytes());
            rec[118..126].copy_from_slice(&id(0xC0, n));
            kmp.drums.push(rec);
        }
        kmp.validate().unwrap();
        let entry = Entry {
            fields: vec![name_field(""), Field { tag: tag::ADDRESS, data: vec![5, 1, 0] }, Field { tag: tag::FORMAT, data: vec![8, 0] }, Field { tag: tag::HISTORY, data: self.stamp.as_bytes().to_vec() }],
            stored_check: [0; 4],
            chunk_id: [0x11, 0x08, 0x00, 0x18],
            payload: Cow::Owned(kmp.build().unwrap()),
        };
        put("MULTISMP/RAM.KMP".into(), korf(vec![entry]));
        for (f, entries) in files.into_iter().enumerate() {
            put(format!("PCM/RAM{:02}.PCM", f + 1), korf(entries));
        }
    }
}

fn rewrite_korf(path: &Path, change: impl FnOnce(&mut KorfFile<'static>)) {
    let bytes = std::fs::read(path).unwrap();
    let mut file = KorfFile::parse(&bytes).unwrap().into_owned();
    change(&mut file);
    std::fs::write(path, file.build().unwrap()).unwrap();
}

fn rewrite_kmp(set: &Path, change: impl FnOnce(&mut Kmp)) {
    rewrite_korf(&set.join("MULTISMP/RAM.KMP"), |file| {
        let mut kmp = Kmp::parse(&file.entries[0].data().unwrap()).unwrap();
        change(&mut kmp);
        file.entries[0].set_data(kmp.build().unwrap(), Some(false)).unwrap();
    });
}

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let name = std::thread::current().name().unwrap().to_owned();
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("safety-{name}-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn set(&self, name: &str, multi: u8) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(path.join("SOUND")).unwrap();
        fs::write(path.join(BANK), sound_bank(9, &[(0, "Pad", &[id(0xB0, multi)])])).unwrap();
        fs::write(path.join("SOUND/USERDK01.PCG"), sound_bank(11, &[(0, "Kit", &[id(0xC0, 1)])])).unwrap();
        Samples {
            stamp: if name == "Source" { "Z105A ORT v1.4.3" } else { "Z105A STD v1.4.3" },
            samples: &[(1, 400), (2, 400)],
            multisamples: &[(multi, &[0])],
            drums: &[(1, 1)],
            per_file: 170,
        }.write(&path);
        path
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn open(path: &Path) -> Workspace {
    Workspace::new(open_set(path, &OpenOptions { use_cache: false, cache_dir: None }).unwrap().0)
}

fn import(set: usize, sound: &str) -> Command {
    let bank = if sound == KIT { "USERDK01" } else { "USER01" };
    Command::Import { set, items: vec![sound.into()], bank: bank.into(), index: None, slot: None }
}

fn delete(dependents: bool) -> Command {
    Command::Delete { items: vec![SOUND.into()], dependents }
}

fn refused(ws: &mut Workspace, cmd: Command, reason: &str) {
    let before = ws.state().clone();
    let steps = ws.history().steps;
    let error = ws.apply(&cmd).unwrap_err();
    assert!(error.contains(reason), "{error}");
    assert_eq!(ws.state(), &before);
    assert_eq!(ws.history().steps, steps);
    assert_eq!(ws.preview(&cmd).unwrap_err(), error);
}

fn check_cleanup_refused(path: &Path, file: &str) {
    let mut ws = open(path);
    for (unlinked, unassigned) in [(false, true), (true, false)] {
        refused(&mut ws, Command::Cleanup { unlinked, unassigned }, file);
    }
    refused(&mut ws, delete(true), file);
    let mut stale = ws.state().clone();
    stale.cleanup.unassigned = true;
    let l = layout(&ws.pool(), &stale);
    assert!(l.merge.errors.iter().any(|e| e.contains(file)));
    assert!(l.dead_audio.is_empty() && l.identity);
    let off = Command::Cleanup { unlinked: false, unassigned: false };
    edit::apply(&off, &ws.pool(), &ws.current, &mut stale).unwrap();
    assert_eq!(&stale, ws.initial());
}

#[test]
fn damaged_map_blocks_cleanup() {
    let f = Fixture::new();
    let src = f.set("Source", 1);
    fs::write(src.join(MAP), b"invalid").unwrap();
    check_cleanup_refused(&src, MAP);
}

#[test]
fn missing_map_with_audio_blocks_cleanup() {
    let f = Fixture::new();
    let src = f.set("Source", 1);
    fs::remove_file(src.join(MAP)).unwrap();
    check_cleanup_refused(&src, MAP);
}

#[test]
fn unreadable_sound_bank_blocks_cleanup() {
    let f = Fixture::new();
    let src = f.set("Source", 1);
    fs::write(src.join(BANK), b"invalid").unwrap();
    // Delete a readable sound while another bank is unreadable.
    let mut ws = open(&src);
    refused(&mut ws, Command::Cleanup { unlinked: true, unassigned: false }, BANK);
    refused(&mut ws, Command::Delete { items: vec![KIT.into()], dependents: true }, BANK);
}

#[test]
fn cleanup_works_with_and_without_samples() {
    let f = Fixture::new();
    let src = f.set("Source", 1);
    for empty in [false, true] {
        if empty {
            fs::remove_file(src.join(MAP)).unwrap();
            fs::remove_file(src.join(PCM)).unwrap();
        }
        let mut ws = open(&src);
        ws.apply(&Command::Cleanup { unlinked: true, unassigned: true }).unwrap();
        ws.apply(&Command::Cleanup { unlinked: false, unassigned: false }).unwrap();
        assert_eq!(ws.state(), ws.initial());
    }
}

#[test]
fn invalid_zone_range_refuses_delete_and_leaves_workspace_usable() {
    let f = Fixture::new();
    let src = f.set("Source", 1);
    rewrite_kmp(&src, |k| k.multisamples[0][34..36].copy_from_slice(&9u16.to_be_bytes()));
    let mut ws = open(&src);
    refused(&mut ws, delete(true), "zone");
    ws.apply(&delete(false)).unwrap();
    ws.undo().unwrap();
    assert_eq!(ws.state(), ws.initial());
}

#[test]
fn invalid_zone_end_blocks_pruning() {
    let f = Fixture::new();
    let src = f.set("Source", 1);
    rewrite_kmp(&src, |k| {
        let mut next = k.multisamples[0];
        next[34..36].copy_from_slice(&9u16.to_be_bytes());
        next[168..176].copy_from_slice(&id(0xB0, 2));
        k.multisamples.push(next);
    });
    let mut ws = open(&src);
    refused(&mut ws, delete(true), "zone");
    refused(&mut ws, Command::Cleanup { unlinked: true, unassigned: true }, "zone");
}

fn change_audio(set: &Path) {
    rewrite_korf(&set.join(PCM), |k| k.entries[0].payload.to_mut()[82] ^= 1);
}

fn leaf(name: &str, data: &[u8]) -> Node<'static> {
    Node::Leaf { name: name.into(), data: Cow::Owned(data.to_vec()) }
}
fn branch(name: &str, children: Vec<Node<'static>>) -> Node<'static> {
    Node::Branch { name: name.into(), children }
}
fn clip(msb: u8, lsb: u8, program: u8) -> Vec<u8> {
    let mut t = vec![0, 0xB0, 0, msb, 0, 0xB0, 32, lsb, 0, 0xC0, program, 0, 0x90, 60, 100, 10, 0x80, 60, 0, 0, 0xFF, 0x2F, 0];
    let mut out = b"MThd\0\0\0\x06\0\0\0\x01\x01\x80MTrk".to_vec();
    out.extend_from_slice(&(t.len() as u32).to_be_bytes());
    out.append(&mut t);
    out
}
/// A style whose Bass track plays sound bank `bank` (0 = USER01) slot `bass` and whose Drum
/// track plays USERDK01 `kit`.
fn style(bank: u8, bass: u8, kit: u8) -> Vec<u8> {
    let track = |name: &str, c: Vec<u8>| branch(name, vec![leaf("Main.mid", &c)]);
    let var = branch("Var1.scn", vec![track("Bass.pdc", clip(121, 64 + bank, bass)), track("Drum.pdc", clip(120, 64, kit))]);
    Node::Root { version: 0x100, children: vec![branch("Main.ssn", vec![branch("SongStyle1.scn", vec![branch("S.stc", vec![branch("Main.ssn", vec![var])])])])] }.build().unwrap()
}

#[test]
fn identical_sound_selected_by_style_still_checks_audio() {
    let f = Fixture::new();
    let mut ws = open(&f.set("Source", 1));
    let donor = f.set("Donor", 1);
    fs::create_dir_all(donor.join("STYLE/Songs")).unwrap();
    fs::write(donor.join("STYLE/Songs/Test.stg"), style(0, 0, 0)).unwrap();
    change_audio(&donor);
    ws.add_donor(open(&donor).source).unwrap();
    ws.apply(&Command::NewBank { category: pa5x_engine::view::Category::Styles, name: "Songs".into() }).unwrap();
    let cmd = Command::Import { set: 1, items: vec!["file:STYLE/Songs/Test.stg".into()], bank: "STYLE/Songs".into(), index: None, slot: None };
    refused(&mut ws, cmd, "different audio");
}

#[test]
fn same_length_different_audio_is_refused() {
    let f = Fixture::new();
    let mut ws = open(&f.set("Source", 1));
    let donor = f.set("Donor", 2);
    change_audio(&donor);
    ws.add_donor(open(&donor).source).unwrap();
    refused(&mut ws, import(1, SOUND), "different audio");
}

#[test]
fn reused_multisample_checks_audio_between_donors() {
    let f = Fixture::new();
    fs::create_dir_all(f.0.join("Source/SOUND")).unwrap();
    let mut ws = open(&f.0.join("Source"));
    let a = f.set("First", 1);
    let b = f.set("Second", 1);
    change_audio(&b);
    ws.add_donor(open(&a).source).unwrap();
    ws.add_donor(open(&b).source).unwrap();
    ws.apply(&import(1, SOUND)).unwrap();
    refused(&mut ws, import(2, SOUND), "different audio");
}

#[test]
fn reused_drum_checks_underlying_audio() {
    let f = Fixture::new();
    let mut ws = open(&f.set("Source", 1));
    let donor = f.set("Donor", 1);
    rewrite_korf(&donor.join(PCM), |k| k.entries[1].payload.to_mut()[82] ^= 1);
    ws.add_donor(open(&donor).source).unwrap();
    refused(&mut ws, import(1, KIT), "different audio");
}

#[test]
fn donor_collisions_check_samples_and_drums() {
    let f = Fixture::new();
    fs::create_dir_all(f.0.join("Source/SOUND")).unwrap();
    let mut ws = open(&f.0.join("Source"));
    let a = f.set("First", 1);
    let b = f.set("Second", 2);
    change_audio(&b);
    rewrite_kmp(&b, |k| k.drums[0][32..36].copy_from_slice(&0u32.to_be_bytes()));
    ws.add_donor(open(&a).source).unwrap();
    ws.add_donor(open(&b).source).unwrap();
    ws.apply(&import(1, SOUND)).unwrap();
    ws.apply(&import(1, KIT)).unwrap();
    refused(&mut ws, import(2, KIT), "mapping");
    refused(&mut ws, import(2, SOUND), "different audio");
}

#[test]
fn same_id_incompatible_mappings_are_refused() {
    let f = Fixture::new();
    let mut ws = open(&f.set("Source", 1));
    let donor = f.set("Donor", 1);
    rewrite_kmp(&donor, |k| {
        k.zones[0][..4].copy_from_slice(&1u32.to_be_bytes());
        k.drums[0][32..36].copy_from_slice(&0u32.to_be_bytes());
    });
    ws.add_donor(open(&donor).source).unwrap();
    refused(&mut ws, import(1, SOUND), "mapping");
    refused(&mut ws, import(1, KIT), "mapping");
}

#[test]
fn keymap_change_is_refused_even_with_the_same_sample_ids() {
    let f = Fixture::new();
    let mut ws = open(&f.set("Source", 1));
    let donor = f.set("Donor", 1);
    rewrite_kmp(&donor, |k| k.multisamples[0].swap(84, 85));
    ws.add_donor(open(&donor).source).unwrap();
    refused(&mut ws, import(1, SOUND), "mapping");
}

#[test]
fn unavailable_audio_cannot_be_assumed_equal() {
    let f = Fixture::new();
    let mut ws = open(&f.set("Source", 1));
    let donor = f.set("Donor", 2);
    ws.add_donor(open(&donor).source).unwrap();
    fs::remove_file(donor.join(PCM)).unwrap();
    refused(&mut ws, import(1, SOUND), "RAM01.PCM");
}

#[test]
fn identical_audio_reused_across_different_addresses_and_stamps() {
    let f = Fixture::new();
    let mut ws = open(&f.set("Source", 1));
    let donor = f.set("Donor", 1);
    rewrite_kmp(&donor, |k| {
        k.samples.swap(0, 1);
        k.samples[0][116] = 0;
        k.samples[1][116] = 1;
        k.zones[0][..4].copy_from_slice(&1u32.to_be_bytes());
        k.drums[0][32..36].copy_from_slice(&0u32.to_be_bytes());
    });
    rewrite_korf(&donor.join(PCM), |k| {
        k.entries.swap(0, 1);
        for (i, e) in k.entries.iter_mut().enumerate() {
            e.set_field(tag::ADDRESS, vec![6, 0, i as u8]);
        }
    });
    ws.add_donor(open(&donor).source).unwrap();
    ws.apply(&import(1, SOUND)).unwrap();
    ws.apply(&import(1, KIT)).unwrap();
    assert!(layout(&ws.pool(), ws.state()).merge.is_empty());
    save_as(&ws, &f.0.join("Out.KST"), &SaveOptions::default()).unwrap();
    // Revisiting an accepted edit uses the cached comparison. Export still checks the files.
    fs::remove_file(donor.join(PCM)).unwrap();
    assert!(layout(&ws.pool(), ws.state()).merge.errors.is_empty());
    ws.undo().unwrap();
    ws.redo().unwrap();
    assert!(layout(&ws.pool(), ws.state()).merge.errors.is_empty());
}

fn marked_siblings(dir: &Path) -> [PathBuf; 2] {
    ["Out.KST.writing", "Out.KST.failed"].map(|name| {
        let path = dir.join(name);
        fs::create_dir(&path).unwrap();
        fs::write(path.join("keep.txt"), b"keep").unwrap();
        path.join("keep.txt")
    })
}

#[test]
fn export_preserves_existing_siblings_and_bytes() {
    let f = Fixture::new();
    let src = f.set("Source", 1);
    let ws = open(&src);
    let marked = marked_siblings(&f.0);
    let collision = f.0.join(format!("Out.KST.writing-{}-0", std::process::id()));
    fs::create_dir(&collision).unwrap();
    let dest = f.0.join("Out.KST");
    save_as(&ws, &dest, &SaveOptions::default()).unwrap();
    assert_eq!(fs::read_dir(collision).unwrap().count(), 0);
    for file in marked {
        assert_eq!(fs::read(file).unwrap(), b"keep");
    }
    for file in &ws.source.files {
        assert_eq!(fs::read(src.join(&file.rel)).unwrap(), fs::read(dest.join(&file.rel)).unwrap());
    }
}

#[test]
fn rejected_output_is_preserved_separately() {
    let f = Fixture::new();
    let src = f.set("Source", 1);
    fs::write(src.join("only.txt"), b"inspect").unwrap();
    let ws = open(&src);
    let marked = marked_siblings(&f.0);
    let dest = f.0.join("Out.KST");
    // A subset with no set folders cannot be verified.
    let err = save_as(&ws, &dest, &SaveOptions { only: Some(vec!["only.txt".into()]) }).unwrap_err();
    assert!(!dest.exists());
    for file in marked {
        assert_eq!(fs::read(file).unwrap(), b"keep");
    }
    let kept = fs::read_dir(&f.0).unwrap().map(|e| e.unwrap().path())
        .find(|p| p != &src && p.join("only.txt").is_file()).unwrap();
    assert!(err.contains(&*kept.to_string_lossy()), "{err}");
    assert_eq!(fs::read(kept.join("only.txt")).unwrap(), b"inspect");
}

fn check_changed(ws: &Workspace, dir: &Path, file: &str) {
    let dest = dir.join("Out.KST");
    let err = save_as(ws, &dest, &SaveOptions::default()).unwrap_err();
    assert!(err.contains(file) && err.to_lowercase().contains("reopen"), "{err}");
    assert!(!dest.exists());
}

#[test]
fn added_removed_or_modified_source_blocks_export() {
    let f = Fixture::new();
    let src = f.set("Source", 1);
    let ws = open(&src);
    fs::write(src.join("added.txt"), b"new").unwrap();
    check_changed(&ws, &f.0, "added.txt");
    fs::remove_file(src.join("added.txt")).unwrap();
    fs::remove_file(src.join(PCM)).unwrap();
    check_changed(&ws, &f.0, PCM);
    let ws = open(&src);
    fs::File::options().write(true).open(src.join(BANK)).unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();
    check_changed(&ws, &f.0, BANK);
}

#[test]
fn only_active_donors_block_export() {
    let f = Fixture::new();
    let mut ws = open(&f.set("Source", 1));
    let donor = f.set("Donor", 2);
    ws.add_donor(open(&donor).source).unwrap();
    ws.apply(&import(1, SOUND)).unwrap();
    fs::write(donor.join("added.txt"), b"new").unwrap();
    check_changed(&ws, &f.0, "added.txt");
    ws.undo().unwrap();
    save_as(&ws, &f.0.join("Out.KST"), &SaveOptions::default()).unwrap();
}

#[test]
fn change_while_staging_prevents_publication() {
    let f = Fixture::new();
    let src = f.set("Source", 1);
    // Give the observer time to see staging, even on a fast parallel build.
    for i in 0..256 {
        fs::write(src.join(format!("{i}.txt")), b"copy").unwrap();
    }
    let ws = open(&src);
    let dest = f.0.join("Out.KST");
    let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
    let err = std::thread::scope(|scope| {
        let writer = scope.spawn(|| pool.install(|| save_as(&ws, &dest, &SaveOptions::default())));
        while !writer.is_finished() {
            if fs::read_dir(&f.0).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().starts_with("Out.KST.writing")) {
                fs::write(src.join("late.txt"), b"new").unwrap();
                break;
            }
            std::thread::yield_now();
        }
        writer.join().unwrap().unwrap_err()
    });
    assert!(err.contains("late.txt") && err.contains("Reopen") && err.contains("inspection"), "{err}");
    assert!(!dest.exists());
}

// Review regressions: exercise edits through the same entry points as work replay.
fn put_style(set: &Path) {
    fs::create_dir_all(set.join("STYLE/Songs")).unwrap();
    fs::write(set.join("STYLE/Songs/Test.stg"), style(0, 0, 0)).unwrap();
}

fn copy_style(ws: &mut Workspace, set: usize) -> Command {
    ws.apply(&Command::NewBank { category: pa5x_engine::view::Category::Styles, name: "Target".into() }).unwrap();
    Command::Import { set, items: vec!["file:STYLE/Songs/Test.stg".into()], bank: "STYLE/Target".into(), index: None, slot: None }
}

#[test]
fn donor_map_is_required_when_depended_on() {
    let f = Fixture::new();
    let mut ws = open(&f.set("Source", 1));
    let donor = f.set("Donor", 1);
    put_style(&donor);
    fs::write(donor.join(MAP), b"broken").unwrap();
    ws.add_donor(open(&donor).source).unwrap();
    refused(&mut ws, import(1, SOUND), MAP);
    let cmd = copy_style(&mut ws, 1);
    refused(&mut ws, cmd, "Donor");
    fs::remove_file(donor.join(MAP)).unwrap();
    ws.add_donor(open(&donor).source).unwrap();
    refused(&mut ws, import(2, KIT), MAP);
    let mut local = open(&donor);
    let copy = copy_style(&mut local, 0);
    local.apply(&copy).unwrap();
    fs::remove_file(donor.join(PCM)).unwrap();
    ws.add_donor(open(&donor).source).unwrap();
    ws.apply(&import(3, SOUND)).unwrap();
}

#[test]
fn failed_donor_bank_blocks_only_items_that_need_it() {
    let f = Fixture::new();
    let mut ws = open(&f.set("Source", 1));
    let donor = f.set("Donor", 1);
    put_style(&donor);
    fs::write(donor.join(BANK), b"broken").unwrap();
    ws.add_donor(open(&donor).source).unwrap();
    let cmd = copy_style(&mut ws, 1);
    refused(&mut ws, cmd, BANK);
    refused(&mut ws, import(1, SOUND), "Donor");
    ws.apply(&import(1, KIT)).unwrap();
}

#[test]
fn failed_donor_sound_blocks_direct_and_style_import() {
    let f = Fixture::new();
    let mut ws = open(&f.set("Source", 1));
    let donor = f.set("Donor", 1);
    put_style(&donor);
    rewrite_korf(&donor.join(BANK), |k| k.entries[0].chunk_id[3] |= pa5x_format::korf::COMPRESSED_FLAG);
    let from = open(&donor);
    assert!(from.source.sounds[0].scan.error.is_some());
    ws.add_donor(from.source).unwrap();
    refused(&mut ws, import(1, SOUND), BANK);
    let cmd = copy_style(&mut ws, 1);
    refused(&mut ws, cmd, "Donor");
}

fn unordered(set: &Path) {
    rewrite_kmp(set, |k| {
        let mut m = k.multisamples[0];
        for (n, first) in [(2, 1u16), (3, 0)] {
            m[34..36].copy_from_slice(&first.to_be_bytes());
            m[168..].copy_from_slice(&id(0xB0, n));
            k.multisamples.push(m);
        }
    });
}

#[test]
fn unordered_donor_cannot_supply_multisamples_or_drums() {
    let f = Fixture::new();
    let src = f.set("Source", 4);
    let donor = f.set("Donor", 1);
    unordered(&donor);
    let mut ws = open(&src);
    ws.add_donor(open(&donor).source).unwrap();
    for item in [SOUND, KIT] {
        refused(&mut ws, import(1, item), "order");
    }
    rewrite_kmp(&donor, |k| {
        k.multisamples.truncate(1);
        k.multisamples[0][35] = 1;
    });
    ws.add_donor(open(&donor).source).unwrap();
    refused(&mut ws, import(2, SOUND), "order");
}

#[test]
fn unordered_source_allows_organising_but_no_sample_changes() {
    let f = Fixture::new();
    let src = f.set("Source", 1);
    unordered(&src);
    let mut ws = open(&src);
    ws.add_donor(open(&f.set("Donor", 4)).source).unwrap();
    refused(&mut ws, Command::Cleanup { unlinked: true, unassigned: true }, "order");
    refused(&mut ws, delete(true), "order");
    refused(&mut ws, import(1, SOUND), "order");
    let first = f.0.join("Unchanged.KST");
    save_as(&ws, &first, &SaveOptions::default()).unwrap();
    ws.apply(&delete(false)).unwrap();
    ws.undo().unwrap();
    ws.apply(&Command::PlaceSounds { items: vec![SOUND.into()], bank: "USER01".into(), slot: 7, copy: false }).unwrap();
    let other = f.0.join("Organised.KST");
    save_as(&ws, &other, &SaveOptions::default()).unwrap();
    for dest in [first, other] {
        for rel in [MAP, PCM] {
            assert_eq!(fs::read(dest.join(rel)).unwrap(), fs::read(src.join(rel)).unwrap());
        }
    }
}

fn older_map(path: &Path) {
    use pa5x_format::kmp::{V5_DRUM, V5_MS, V5_SAMPLE, V5_ZONE};
    let mut raw = vec![1, 3, 0, 2, 0, 1, 0, 2, 0, 2];
    for slot in 0..2 {
        let mut s = [0; V5_SAMPLE];
        s[96..104].copy_from_slice(&id(0xA0, slot + 1));
        s[105] = slot;
        s[108..110].copy_from_slice(&48000u16.to_be_bytes());
        s[110] = 60;
        raw.extend_from_slice(&s);
    }
    let mut d = [0; V5_DRUM];
    d[..4].copy_from_slice(&[0, 1, 255, 255]);
    d[40..].copy_from_slice(&id(0xC0, 1));
    raw.extend_from_slice(&d);
    for slot in [1, 0] {
        let mut z = [0; V5_ZONE];
        z[1] = slot;
        raw.extend_from_slice(&z);
    }
    for slot in [0, 1] {
        let mut m = [0; V5_MS];
        m[27] = 1 - slot; // explicit counts allow nonascending zones
        m[156] = 1;
        m[158..].copy_from_slice(&id(0xB0, slot + 1));
        raw.extend_from_slice(&m);
    }
    rewrite_korf(&path.join(MAP), |file| {
        file.entries[0].chunk_id[1] = 5;
        file.entries[0].set_data(raw, Some(false)).unwrap();
    });
}

#[test]
fn older_maps_can_reuse_all_samples_including_drums() {
    let f = Fixture::new();
    let src = f.set("Source", 1);
    let donor = f.set("Donor", 1);
    older_map(&src);
    older_map(&donor);
    let mut ws = open(&src);
    ws.add_donor(open(&donor).source).unwrap();
    ws.apply(&import(1, SOUND)).unwrap();
    ws.apply(&import(1, KIT)).unwrap();
    let dest = f.0.join("Out.KST");
    save_as(&ws, &dest, &SaveOptions::default()).unwrap();
    assert_eq!(fs::read(src.join(MAP)).unwrap(), fs::read(dest.join(MAP)).unwrap());
    change_audio(&donor);
    ws.add_donor(open(&donor).source).unwrap();
    refused(&mut ws, import(2, SOUND), "different audio");
}

#[test]
fn mixed_formats_explain_how_to_upgrade() {
    let f = Fixture::new();
    let src = f.set("Source", 1);
    let donor = f.set("Donor", 1);
    older_map(&donor);
    for (a, b) in [(&src, &donor), (&donor, &src)] {
        let mut ws = open(a);
        ws.add_donor(open(b).source).unwrap();
        refused(&mut ws, import(1, SOUND), "Save All");
    }
}

#[test]
fn drum_name_and_marker_can_differ_but_family_must_match() {
    let f = Fixture::new();
    let mut ws = open(&f.set("Source", 1));
    let donor = f.set("Donor", 1);
    rewrite_kmp(&donor, |k| {
        k.drums[0][..24].fill(b'D');
        k.drums[0][112] = 1;
    });
    ws.add_donor(open(&donor).source).unwrap();
    ws.apply(&import(1, KIT)).unwrap();
    rewrite_kmp(&donor, |k| k.drums[0][113] = 1);
    ws.add_donor(open(&donor).source).unwrap();
    refused(&mut ws, import(2, KIT), "mapping");
}

#[test]
fn sample_parameters_must_match_except_preload_name_and_address() {
    let f = Fixture::new();
    let mut ws = open(&f.set("Source", 1));
    let donor = f.set("Donor", 2);
    rewrite_kmp(&donor, |k| {
        k.samples[0][4] ^= 8;
        k.samples[0][75] = b'X';
    });
    ws.add_donor(open(&donor).source).unwrap();
    ws.apply(&import(1, SOUND)).unwrap();
    for offset in [0, 4, 66, 117, 121] {
        rewrite_kmp(&donor, |k| k.samples[0][offset] ^= 1);
        let set = ws.add_donor(open(&donor).source).unwrap();
        refused(&mut ws, import(set, SOUND), "parameters");
        rewrite_kmp(&donor, |k| k.samples[0][offset] ^= 1);
    }
}

#[test]
fn transient_pcm_read_failure_can_be_retried() {
    let f = Fixture::new();
    let mut ws = open(&f.set("Source", 1));
    let donor = f.set("Donor", 2);
    ws.add_donor(open(&donor).source).unwrap();
    let moved = f.0.join("moved");
    fs::rename(donor.join(PCM), &moved).unwrap();
    refused(&mut ws, import(1, SOUND), "RAM01.PCM");
    fs::rename(moved, donor.join(PCM)).unwrap();
    ws.apply(&import(1, SOUND)).unwrap();
}

#[test]
fn unreadable_tree_prevents_dependent_delete() {
    let f = Fixture::new();
    let src = f.set("Source", 1);
    put_style(&src);
    for rel in ["STYLE/Songs/Bad.stg", "KEYBOARDSET/Bad.ksc", "PAD/Bad.pdc"] {
        let path = src.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"Root").unwrap();
        let mut ws = open(&src);
        assert!(!ws.source.unreadable.is_empty());
        let mut cmd = Command::Delete { items: vec!["file:STYLE/Songs/Test.stg".into()], dependents: true };
        refused(&mut ws, cmd.clone(), rel);
        if let Command::Delete { dependents, .. } = &mut cmd { *dependents = false; }
        ws.apply(&cmd).unwrap();
        fs::remove_file(path).unwrap();
    }
}

#[test]
fn encrypted_style_has_no_known_uses_and_stays_locked() {
    let f = Fixture::new();
    let src = f.set("Source", 1);
    put_style(&src);
    fs::write(src.join("STYLE/Songs/Opaque.stg"), b"opaque").unwrap();
    let mut ws = open(&src);
    let opaque = ws.source.parse_id("file:STYLE/Songs/Opaque.stg").unwrap();
    assert!(ws.source.uses_of(opaque).is_empty());
    refused(&mut ws, Command::Delete { items: vec!["file:STYLE/Songs/Opaque.stg".into()], dependents: false }, "encrypted");
    ws.apply(&Command::Delete { items: vec!["file:STYLE/Songs/Test.stg".into()], dependents: true }).unwrap();
    assert!(ws.current.sounds.is_empty() && ws.current.kmp.samples.is_empty());
    assert!(ws.current.parse_id("file:STYLE/Songs/Opaque.stg").is_some());
}

#[test]
fn unnamed_source_audio_must_match_and_is_reused() {
    let f = Fixture::new();
    let src = f.set("Source", 1);
    rewrite_kmp(&src, |k| {
        k.samples.clear();
        k.drums.clear();
        k.zones.clear();
        k.multisamples.clear();
    });
    let mut ws = open(&src);
    let donor = f.set("Donor", 2);
    change_audio(&donor);
    ws.add_donor(open(&donor).source).unwrap();
    refused(&mut ws, import(1, SOUND), "different audio");
    change_audio(&donor);
    ws.add_donor(open(&donor).source).unwrap();
    ws.apply(&import(2, SOUND)).unwrap();
    ws.apply(&Command::Cleanup { unlinked: false, unassigned: true }).unwrap();
    assert_eq!(ws.current.pcm_files.len(), 1);
    assert_eq!(ws.current.pcm_files[0].scan.entries[0].sample_id, Some(id(0xA0, 1)));
    save_as(&ws, &f.0.join("Out.KST"), &SaveOptions::default()).unwrap();
}

#[test]
fn both_missing_audio_is_silent_but_one_missing_is_a_conflict() {
    let f = Fixture::new();
    let src = f.set("Source", 1);
    let donor = f.set("Donor", 1);
    fs::remove_file(src.join(PCM)).unwrap();
    let mut ws = open(&src);
    ws.add_donor(open(&donor).source).unwrap();
    refused(&mut ws, import(1, SOUND), "audio");
    fs::remove_file(donor.join(PCM)).unwrap();
    ws.add_donor(open(&donor).source).unwrap();
    ws.apply(&import(2, SOUND)).unwrap();
}

#[test]
fn shell_metadata_does_not_invalidate_the_scan() {
    let f = Fixture::new();
    let src = f.set("Source", 1);
    let ws = open(&src);
    fs::write(src.join("PCM/THUMBS.Db"), b"cache").unwrap();
    fs::write(src.join("DeskTop.iNi"), b"shell").unwrap();
    save_as(&ws, &f.0.join("Out.KST"), &SaveOptions::default()).unwrap();
    fs::write(src.join("new.txt"), b"changed").unwrap();
    let e = save_as(&ws, &f.0.join("Changed.KST"), &SaveOptions::default()).unwrap_err();
    assert!(e.contains("new.txt") && e.to_lowercase().contains("save") && e.contains("Reopen"), "{e}");
}

#[cfg(windows)]
#[test]
fn failed_copy_removes_only_our_partial_staging_directory() {
    use std::os::windows::fs::OpenOptionsExt;
    let f = Fixture::new();
    let src = f.set("Source", 1);
    let ws = open(&src);
    let marked = marked_siblings(&f.0);
    let lock = fs::File::options().read(true).share_mode(0).open(src.join(PCM)).unwrap();
    let err = save_as(&ws, &f.0.join("Out.KST"), &SaveOptions::default()).unwrap_err();
    drop(lock);
    assert!(err.contains("RAM01.PCM"), "{err}");
    assert_eq!(fs::read_dir(&f.0).unwrap().count(), 3, "{err}");
    assert!(marked.iter().all(|p| p.is_file()));
}

#[cfg(windows)]
#[test]
fn final_rename_retries_and_identifies_verified_output() {
    use std::os::windows::fs::OpenOptionsExt;
    use std::time::{Duration, Instant};
    let f = Fixture::new();
    let src = f.set("Source", 1);
    for i in 0..256 {
        fs::write(src.join(format!("{i}.txt")), b"copy").unwrap();
    }
    let ws = open(&src);
    let dest = f.0.join("Out.KST");
    let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
    std::thread::scope(|scope| {
        let writer = scope.spawn(|| pool.install(|| save_as(&ws, &dest, &SaveOptions::default())));
        let staging = loop {
            assert!(!writer.is_finished(), "missed staging");
            if let Some(p) = fs::read_dir(&f.0).unwrap().map(|e| e.unwrap().path())
                .find(|p| p.file_name().unwrap().to_string_lossy().starts_with("Out.KST.writing")) {
                break p;
            }
            std::thread::yield_now();
        };
        // Hold the directory open without FILE_SHARE_DELETE.
        let lock = fs::File::options().read(true).share_mode(3).custom_flags(0x02000000).open(&staging).unwrap();
        let start = Instant::now();
        let err = writer.join().unwrap().unwrap_err();
        drop(lock);
        assert!(err.contains("verified") && err.contains("rename") && err.contains(&*staging.to_string_lossy()) && !err.contains("do not load"), "{err}");
        assert!(start.elapsed() >= Duration::from_millis(800));
        assert!(staging.join(PCM).is_file() && !dest.exists());
    });
}

#[test]
fn zone_start_past_end_is_refused_but_empty_last_multisample_is_valid() {
    let f = Fixture::new();
    let mut ws = open(&f.set("Source", 3));
    let donor = f.set("Donor", 1);
    rewrite_kmp(&donor, |k| {
        let mut last = k.multisamples[0];
        last[34..36].copy_from_slice(&9u16.to_be_bytes());
        last[36..164].fill(0xff);
        last[168..].copy_from_slice(&id(0xB0, 2));
        k.multisamples.push(last);
    });
    fs::write(donor.join(BANK), sound_bank(9, &[(0, "Empty", &[id(0xB0, 2)])])).unwrap();
    ws.add_donor(open(&donor).source).unwrap();
    refused(&mut ws, import(1, SOUND), "zone");
    rewrite_kmp(&donor, |k| k.multisamples[1][35] = 1);
    ws.add_donor(open(&donor).source).unwrap();
    ws.apply(&import(2, SOUND)).unwrap();
    save_as(&ws, &f.0.join("Out.KST"), &SaveOptions::default()).unwrap();
}

fn claimed_slot(f: &Fixture, file: u8) -> PathBuf {
    let src = f.set("Source", 1);
    rewrite_kmp(&src, |k| {
        k.samples.remove(0); // sample 1 has audio only; sample 2 wrongly claims its slot
        k.samples[0][115..117].copy_from_slice(&[file, 0]);
        k.drums[0][32..36].copy_from_slice(&0u32.to_be_bytes());
    });
    src
}

fn repair(sample_addresses: bool) -> Command {
    Command::Repair { check_values: false, sample_addresses }
}

// Follow the record to the selected audio after export, then repair, clean, reimport
// and export again. No step may repoint the record at the occupied slot.
fn check_fallback(f: &Fixture, ws: &Workspace, sample: u8, address: (u8, u8)) {
    let donor = &ws.donors()[0];
    let check = |set: &pa5x_engine::SetIndex| {
        let pcm_id = id(0xA0, sample);
        let record = set.kmp.samples.iter().find(|s| s.pcm_id == pcm_id).unwrap();
        assert_eq!(record.address, address);
        let loc = set.pcm_by_id[&pcm_id];
        let pcm = &set.pcm_files[loc.file as usize];
        assert_eq!(pcm.scan.entries[loc.entry as usize].address, Some(address));
        assert_eq!(pcm.scan.number, Some(address.0 as u32 + 1));
        assert!(set.kmp.inconsistency.is_none());
    };
    check(&ws.current);
    let dest = f.0.join("Out.KST");
    save_as(ws, &dest, &SaveOptions::default()).unwrap();
    let mut saved = open(&dest);
    check(&saved.source);
    let bytes = fs::read(dest.join(pa5x_engine::import::pcm_rel(address.0 as u32 + 1))).unwrap();
    let original = fs::read(donor.root.join(PCM)).unwrap();
    assert_eq!(KorfFile::parse(&bytes).unwrap().entries[address.1 as usize].payload,
        KorfFile::parse(&original).unwrap().entries[sample as usize - 1].payload);
    saved.apply(&repair(true)).unwrap();
    let cleanup = Command::Cleanup { unlinked: true, unassigned: true };
    if saved.source.has_encrypted() {
        refused(&mut saved, cleanup, "encrypted");
    } else {
        saved.apply(&cleanup).unwrap();
    }
    saved.add_donor(donor.clone()).unwrap();
    saved.apply(&import(1, SOUND)).unwrap();
    assert!(layout(&saved.pool(), saved.state()).merge.files.is_empty());
    check(&saved.current);
    let again = f.0.join("Again.KST");
    save_as(&saved, &again, &SaveOptions::default()).unwrap();
    check(&open(&again).source);
}

#[test]
fn fallback_tracks_address_repair_switched_after_import() {
    let f = Fixture::new();
    let src = claimed_slot(&f, 0);
    let mut ws = open(&src);
    ws.add_donor(open(&f.set("Donor", 2)).source).unwrap();
    ws.apply(&import(1, SOUND)).unwrap();
    assert_eq!(ws.current.memory.pcm_files, 2);
    ws.apply(&repair(true)).unwrap();
    let fixed = f.0.join("Fixed.KST");
    save_as(&ws, &fixed, &SaveOptions::default()).unwrap();
    let saved = open(&fixed);
    assert_eq!(saved.source.memory.pcm_files, 1);
    assert_eq!(saved.source.kmp.samples[0].address, (0, 1));
    assert_eq!(saved.source.kmp.samples[1].address, (0, 0));
    assert_eq!(fs::read(src.join(PCM)).unwrap(), fs::read(fixed.join(PCM)).unwrap());
    ws.apply(&repair(false)).unwrap();
    check_fallback(&f, &ws, 1, (1, 0));
}

#[test]
fn fallback_with_missing_claimant_uses_lower_file_even_after_reopen() {
    let f = Fixture::new();
    let src = claimed_slot(&f, 255);
    rewrite_korf(&src.join(PCM), |k| {
        k.entries.truncate(1);
        k.entries[0].set_field(tag::ADDRESS, vec![6, 255, 0]);
    });
    fs::rename(src.join(PCM), src.join("PCM/RAM256.PCM")).unwrap();
    let mut ws = open(&src);
    ws.add_donor(open(&f.set("Donor", 2)).source).unwrap();
    ws.apply(&repair(true)).unwrap();
    ws.apply(&import(1, SOUND)).unwrap();
    check_fallback(&f, &ws, 1, (0, 0));
}

#[test]
fn fallback_with_encrypted_claimant_preserves_the_original_pcm() {
    let f = Fixture::new();
    let src = claimed_slot(&f, 0);
    rewrite_korf(&src.join(PCM), |k| k.entries[1].chunk_id[3] |= pa5x_format::korf::ENCRYPTED_FLAG);
    let mut ws = open(&src);
    ws.add_donor(open(&f.set("Donor", 2)).source).unwrap();
    ws.apply(&repair(true)).unwrap();
    ws.apply(&import(1, SOUND)).unwrap();
    check_fallback(&f, &ws, 1, (1, 0));
    assert_eq!(fs::read(src.join(PCM)).unwrap(), fs::read(f.0.join("Again.KST").join(PCM)).unwrap());
}

#[test]
fn fallback_when_two_imported_samples_want_one_slot_counts_the_copy() {
    let f = Fixture::new();
    let src = f.set("Source", 1);
    let donor = f.set("Donor", 2);
    for set in [&src, &donor] {
        Samples { stamp: "Z105A STD v1.4.3", samples: &[(1, 400), (2, 100_000)], multisamples: &[(2, &[0, 1])], drums: &[], per_file: 170 }.write(set);
    }
    rewrite_kmp(&src, |k| {
        k.samples.clear();
        k.zones.clear();
        k.multisamples.clear();
    });
    rewrite_korf(&src.join(PCM), |k| k.entries[1].set_field(tag::ADDRESS, vec![6, 0, 0]));
    let mut ws = open(&src);
    ws.add_donor(open(&donor).source).unwrap();
    ws.apply(&import(1, SOUND)).unwrap();
    assert_eq!(ws.current.kmp.samples[0].address, (0, 0));
    let plan = pa5x_engine::write::plan(&ws);
    assert!(plan.changes.iter().any(|c| c.text.contains("(0.1 MB) into 1 new PCM file")));
    let (size, preload) = ws.source.model.pcm_cost(100_082);
    for (key, extra) in [("sample_bytes", size), ("preload_bytes", preload)] {
        let before = plan.memory_before.iter().find(|m| m.key == key).unwrap().used;
        assert_eq!(plan.memory_after.iter().find(|m| m.key == key).unwrap().used, before + extra);
    }
    check_fallback(&f, &ws, 2, (1, 0));
}

#[test]
fn fallback_without_a_directory_address_still_checks_content() {
    let f = Fixture::new();
    let src = claimed_slot(&f, 0);
    rewrite_korf(&src.join(PCM), |k| k.entries[0].fields.retain(|e| e.tag != tag::ADDRESS));
    let mut ws = open(&src);
    let donor = f.set("Donor", 2);
    ws.add_donor(open(&donor).source).unwrap();
    let other = f.set("Different", 2);
    change_audio(&other);
    ws.add_donor(open(&other).source).unwrap();
    refused(&mut ws, import(2, SOUND), "different audio");
    ws.apply(&import(1, SOUND)).unwrap();
    check_fallback(&f, &ws, 1, (1, 0));
}

#[test]
fn fallback_requires_a_free_pcm_file_number() {
    let f = Fixture::new();
    let src = claimed_slot(&f, 0);
    rewrite_kmp(&src, |k| {
        for file in 1..=255u8 {
            let mut s = k.samples[0];
            s[107..115].copy_from_slice(&id(0xD0, file));
            s[115] = file;
            k.samples.push(s);
        }
    });
    let mut ws = open(&src);
    ws.add_donor(open(&f.set("Donor", 2)).source).unwrap();
    refused(&mut ws, import(1, SOUND), "PCM file(s)");
}

fn shared_start(set: &Path) {
    rewrite_kmp(set, |k| {
        let mut next = k.multisamples[0];
        next[..7].copy_from_slice(b"Multi 2");
        next[168..].copy_from_slice(&id(0xB0, 2));
        k.multisamples.push(next);
    });
}

#[test]
fn keymap_overrun_blocks_only_referenced_donor_multisamples() {
    let f = Fixture::new();
    let mut ws = open(&f.set("Source", 3));
    let donor = f.set("Donor", 1);
    shared_start(&donor);
    fs::write(donor.join(BANK), sound_bank(9, &[(0, "Bad", &[id(0xB0, 1)]), (1, "Good", &[id(0xB0, 2)])])).unwrap();
    ws.add_donor(open(&donor).source).unwrap();
    refused(&mut ws, import(1, SOUND), "Multi 1");
    assert!(ws.preview(&import(1, SOUND)).unwrap_err().contains("Donor"));
    ws.apply(&import(1, "sound:USER01/1")).unwrap();
    save_as(&ws, &f.0.join("Out.KST"), &SaveOptions::default()).unwrap();
}

#[test]
fn keymap_overrun_blocks_pruning_but_not_unrelated_imports() {
    let f = Fixture::new();
    let src = f.set("Source", 1);
    shared_start(&src);
    let mut ws = open(&src);
    refused(&mut ws, Command::Cleanup { unlinked: true, unassigned: false }, "Multi 1");
    refused(&mut ws, Command::Delete { items: vec![KIT.into()], dependents: true }, "Multi 1");
    ws.add_donor(open(&f.set("Donor", 3)).source).unwrap();
    ws.apply(&import(1, SOUND)).unwrap();
    save_as(&ws, &f.0.join("Out.KST"), &SaveOptions::default()).unwrap();
}

#[test]
fn keymap_read_can_be_retried_and_success_is_cached() {
    let f = Fixture::new();
    fs::create_dir_all(f.0.join("Source/SOUND")).unwrap();
    let mut ws = open(&f.0.join("Source"));
    let donor = f.set("Donor", 2);
    ws.add_donor(open(&donor).source).unwrap();
    let away = f.0.join("away");
    fs::rename(donor.join(MAP), &away).unwrap();
    refused(&mut ws, import(1, SOUND), "RAM.KMP");
    fs::rename(&away, donor.join(MAP)).unwrap();
    ws.apply(&import(1, SOUND)).unwrap();
    fs::rename(donor.join(MAP), &away).unwrap();
    ws.undo().unwrap();
    ws.redo().unwrap();
    assert!(layout(&ws.pool(), ws.state()).merge.errors.is_empty());
}

#[test]
fn swapping_donors_reuses_the_same_comparison_offline() {
    let f = Fixture::new();
    fs::create_dir_all(f.0.join("Source/SOUND")).unwrap();
    let mut ws = open(&f.0.join("Source"));
    let first = f.set("First", 1);
    ws.add_donor(open(&first).source).unwrap();
    ws.add_donor(open(&f.set("Second", 1)).source).unwrap();
    ws.apply(&import(1, SOUND)).unwrap();
    ws.apply(&import(2, SOUND)).unwrap();
    fs::rename(first, f.0.join("Offline")).unwrap();
    ws.apply(&Command::SwapSounds { a: "sound:+0".into(), b: "sound:+1".into() }).unwrap();
    ws.undo().unwrap();
    ws.redo().unwrap();
    assert!(layout(&ws.pool(), ws.state()).merge.errors.is_empty());
}

#[test]
fn unreadable_style_allows_sound_only_delete_and_keeps_shared_samples() {
    let f = Fixture::new();
    let src = f.set("Source", 1);
    put_style(&src);
    fs::write(src.join("STYLE/Songs/Bad.stg"), b"Root").unwrap();
    let ms = [id(0xB0, 1)];
    fs::write(src.join(BANK), sound_bank(9, &[(0, "Remove", &ms), (1, "Keep", &ms)])).unwrap();
    let mut ws = open(&src);
    ws.apply(&delete(true)).unwrap();
    assert!(ws.current.parse_id(SOUND).is_none());
    assert!(ws.current.parse_id("sound:USER01/1").is_some());
    assert!(ws.current.parse_id(KIT).is_some());
    assert_eq!(ws.current.kmp.samples.len(), 2);
    assert!(layout(&ws.pool(), ws.state()).dead_audio.is_empty());
}

#[test]
fn deleted_shell_metadata_gets_reopen_advice() {
    let f = Fixture::new();
    let src = f.set("Source", 1);
    for rel in ["PCM/Thumbs.DB", "Desktop.INI"] {
        fs::write(src.join(rel), b"cache").unwrap();
        let ws = open(&src);
        fs::write(src.join(rel), b"changed").unwrap();
        save_as(&ws, &f.0.join(format!("Copy-{}.KST", rel.len())), &SaveOptions::default()).unwrap();
        fs::remove_file(src.join(rel)).unwrap();
        let msg = save_as(&ws, &f.0.join("Out.KST"), &SaveOptions::default()).unwrap_err();
        assert!(msg.contains(rel) && msg.contains("Save your work") && msg.contains("Reopen"), "{msg}");
    }
}

fn toggle_old_byte(set: &Path, offset: usize, mask: u8) {
    rewrite_korf(&set.join(MAP), |k| k.entries[0].payload.to_mut()[offset] ^= mask);
}

#[test]
fn older_drum_tail_and_undocumented_sample_flags_must_match() {
    use pa5x_format::kmp::V5_SAMPLE;
    let f = Fixture::new();
    let src = f.set("Source", 1);
    let donor = f.set("Donor", 1);
    older_map(&src);
    older_map(&donor);
    let mut ws = open(&src);
    for byte in [24, 39] {
        let pos = 10 + 2 * V5_SAMPLE + byte;
        toggle_old_byte(&donor, pos, 1);
        let n = ws.add_donor(open(&donor).source).unwrap();
        refused(&mut ws, import(n, KIT), "mapping");
        toggle_old_byte(&donor, pos, 1);
    }
    toggle_old_byte(&donor, 10 + 4, 8);
    let n = ws.add_donor(open(&donor).source).unwrap();
    refused(&mut ws, import(n, SOUND), "parameters");
}

#[test]
fn older_keymap_must_fit_explicit_zone_count() {
    use pa5x_format::kmp::{V5_DRUM, V5_SAMPLE, V5_ZONE};
    let f = Fixture::new();
    let src = f.set("Source", 1);
    let donor = f.set("Donor", 1);
    for set in [&src, &donor] {
        older_map(set);
        toggle_old_byte(set, 10 + 2 * V5_SAMPLE + V5_DRUM + 2 * V5_ZONE + 28, 1);
    }
    let mut ws = open(&src);
    ws.add_donor(open(&donor).source).unwrap();
    refused(&mut ws, import(1, SOUND), "keymap");
}

/// Sample 1 is in the set twice: plain at its record's address, and encrypted. `change` puts the
/// encrypted entry somewhere: it gets the entries of RAM01.PCM and RAM02.PCM.
fn check_encrypted_copy_stays(change: impl FnOnce(&mut Vec<Entry<'static>>, &mut Vec<Entry<'static>>, Entry<'static>), address: (u8, u8), kept: &str) {
    let f = Fixture::new();
    let src = f.set("Source", 1);
    rewrite_kmp(&src, |k| (k.samples[0][115], k.samples[0][116]) = address);
    rewrite_korf(&src.join(PCM), |k| {
        let mut encrypted = k.entries[0].clone();
        encrypted.chunk_id[3] |= pa5x_format::korf::ENCRYPTED_FLAG;
        let mut second = Vec::new();
        change(&mut k.entries, &mut second, encrypted);
        for (file, entries) in [&mut k.entries, &mut second].into_iter().enumerate() {
            for (slot, e) in entries.iter_mut().enumerate() {
                e.set_field(tag::ADDRESS, vec![6, file as u8, slot as u8]);
            }
        }
        if !second.is_empty() {
            fs::write(src.join("PCM/RAM02.PCM"), korf(second)).unwrap();
        }
    });
    let encrypted = |set: &Path| -> Vec<Vec<u8>> {
        let bytes = fs::read(set.join(kept)).unwrap();
        KorfFile::parse(&bytes).unwrap().entries.iter().filter(|e| e.encrypted()).map(|e| e.payload.to_vec()).collect()
    };
    let before = encrypted(&src);
    assert_eq!(before.len(), 1);

    let mut ws = open(&src);
    ws.apply(&delete(true)).unwrap();
    assert_eq!(ws.current.kmp.samples.len(), 1, "the plain sample goes");
    let dest = f.0.join("Out.KST");
    save_as(&ws, &dest, &SaveOptions::default()).unwrap();
    assert_eq!(encrypted(&dest), before);
    let plain = open(&dest).source.pcm_files.iter().flat_map(|p| &p.scan.entries).filter(|e| !e.encrypted && e.sample_id == Some(id(0xA0, 1))).count();
    assert_eq!(plain, 0, "the plain audio goes");
}

#[test]
fn delete_keeps_an_encrypted_copy_alone_in_a_later_file() {
    check_encrypted_copy_stays(|_, second, e| second.push(e), (0, 0), "PCM/RAM02.PCM");
}

#[test]
fn delete_keeps_an_encrypted_copy_beside_other_samples() {
    check_encrypted_copy_stays(|first, second, e| second.extend([e, first.pop().unwrap()]), (0, 0), "PCM/RAM02.PCM");
}

#[test]
fn delete_keeps_an_encrypted_copy_in_the_same_file() {
    check_encrypted_copy_stays(|first, _, e| first.push(e), (0, 0), PCM);
}

#[test]
fn delete_keeps_an_encrypted_copy_in_an_earlier_file() {
    check_encrypted_copy_stays(|first, second, e| second.push(std::mem::replace(&mut first[0], e)), (1, 0), PCM);
}

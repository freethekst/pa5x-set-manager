//! Milestone M4 on small sets built here: bank management, numbering when items change banks,
//! copies inside a set, and importing from another set with everything an item needs (sounds,
//! multisamples, drum samples, samples and their audio), minimal and verified after writing.
//! `real_set_*` at the end imports from the keyboard backup when it is present.

use pa5x_engine::edit::{Command, Workspace};
use pa5x_engine::view::Category;
use pa5x_engine::write::{plan, save_as, SaveOptions};
use pa5x_engine::{open_set, OpenOptions};
use pa5x_format::kmp::{Kmp, DRUM_REC, DRUM_REFS, MS_REC, NONE, SAMPLE_REC, ZONE_REC};
use pa5x_format::korf::{tag, Entry, Field, KorfFile};
use pa5x_format::tree::Node;
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::Arc;

// ---------------------------------------------------------------- building small sets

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

struct Sets {
    dir: PathBuf,
    mine: PathBuf,
    other: PathBuf,
}

/// Two sets: "Mine" (the set being edited) and "Other" (the one items come from).
///
/// Mine: USER01 holds Piano #0, Strings #1; USERDK01 holds Kit A #2. `Bank A` is numbered
/// (`001 Alpha`, `002 Beta`, `004 Delta`: a gap), `Bank B` is not and its `Loose` selects the empty
/// slot USER01 #9. With `own_samples`, Mine has sample 1 and multisample 9 of its own.
///
/// Other: USER01 holds Piano #0 (identical to Mine's) and Nine #9; USER02 holds Pad #3 (uses
/// multisample 1 = samples 1 and 2); USERDK01 holds Kit X #2 (drum sample 1 = sample 3). Bank
/// `Songs` is numbered: `01- Ballad` (Pad + Kit X), `02- Twin` (Piano + Kit X), `03- Ninth` (Nine
/// + Kit X), `04- Hole` (the empty USER02 #7 + Kit X). Multisample 2 / sample 4 are used by no
/// sound, and nothing plays sample 5.
fn sets(name: &str, own_samples: bool) -> Sets {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("import-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    let (mine, other) = (dir.join("Mine.KST"), dir.join("Other.KST"));
    let put = |set: &Path, rel: &str, bytes: &[u8]| {
        let p = set.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    };
    put(&mine, "SOUND/USER01.PCG", &sound_bank(0x09, &[(0, "Piano", &[]), (1, "Strings", &[])]));
    put(&mine, "SOUND/USERDK01.PCG", &sound_bank(0x0B, &[(2, "Kit A", &[])]));
    put(&mine, "STYLE/Bank A/001 Alpha.stg", &style(0, 0, 2));
    put(&mine, "STYLE/Bank A/002 Beta.stg", &style(0, 1, 2));
    put(&mine, "STYLE/Bank A/004 Delta.stg", &style(0, 1, 2));
    put(&mine, "STYLE/Bank A/metadir.json", b"{\n  \"files\":\n  [\n    { \"file\":\"001 Alpha.stg\", \"icon\":\"sknIcoStyle_Dance3\" },\n    { \"file\":\"002 Beta.stg\" },\n    { \"file\":\"004 Delta.stg\" }\n  ]\n}\n");
    put(&mine, "STYLE/Bank B/Loose.stg", &style(0, 9, 2));
    put(&mine, "STYLE/Bank B/Plain.stg", &style(0, 0, 2));
    put(&mine, "STYLE/metadir.json", b"{\n  \"subdirs\":\n  [\n    { \"dir\":\"Bank A\" },\n    { \"dir\":\"Bank B\" }\n  ]\n}\n");
    for folder in ["PCM", "MULTISMP", "KEYBOARDSET", "PAD"] {
        std::fs::create_dir_all(mine.join(folder)).unwrap();
    }
    if own_samples {
        Samples { stamp: "Z105A ORT v1.4.3", samples: &[(1, 400)], multisamples: &[(9, &[0])], drums: &[(7, 0)], per_file: 170 }.write(&mine);
    }

    put(&other, "SOUND/USER01.PCG", &sound_bank(0x09, &[(0, "Piano", &[]), (9, "Nine", &[])]));
    put(&other, "SOUND/USER02.PCG", &sound_bank(0x0A, &[(3, "Pad", &[id(0xB0, 1)])]));
    // Kit X also names drum sample 7, which Other does not have (Mine, with samples, does)
    put(&other, "SOUND/USERDK01.PCG", &sound_bank(0x0B, &[(2, "Kit X", &[id(0xC0, 1), id(0xC0, 7)])]));
    put(&other, "STYLE/Songs/01- Ballad.stg", &style(1, 3, 2));
    put(&other, "STYLE/Songs/02- Twin.stg", &style(0, 0, 2));
    put(&other, "STYLE/Songs/03- Ninth.stg", &style(0, 9, 2));
    put(&other, "STYLE/Songs/04- Hole.stg", &style(1, 7, 2));
    put(&other, "STYLE/Songs/metadir.json", b"{\n  \"files\":\n  [\n    { \"file\":\"01- Ballad.stg\", \"icon\":\"sknIcoStyle_Pop1\" },\n    { \"file\":\"02- Twin.stg\" },\n    { \"file\":\"03- Ninth.stg\" },\n    { \"file\":\"04- Hole.stg\" }\n  ]\n}\n");
    Samples { stamp: "Z105A STD v1.4.3", samples: &[(1, 400), (2, 20000), (3, 600), (4, 800), (5, 300)], multisamples: &[(1, &[0, 1]), (2, &[3])], drums: &[(1, 2)], per_file: 3 }.write(&other);
    Sets { dir, mine, other }
}

fn open(set: &Path) -> Workspace {
    let (index, _) = open_set(set, &OpenOptions { use_cache: false, cache_dir: None }).expect("open the set");
    Workspace::new(index)
}

/// Mine, with Other attached as set 1.
fn pair(s: &Sets) -> Workspace {
    let mut ws = open(&s.mine);
    let donor = Arc::clone(&open(&s.other).source);
    assert_eq!(ws.add_donor(Arc::clone(&donor)).unwrap(), 1);
    assert_eq!(ws.add_donor(donor).unwrap(), 1, "the same set is attached once");
    ws
}

fn names(ws: &Workspace, bank: &str) -> Vec<String> {
    ws.current.list(Category::Styles, Some(bank)).into_iter().map(|r| r.name).collect()
}
fn slots(ws: &Workspace, category: Category, bank: &str) -> Vec<(u32, String)> {
    ws.current.list(category, Some(bank)).into_iter().map(|r| (r.pos.unwrap(), r.name)).collect()
}
fn banks(ws: &Workspace) -> Vec<(String, usize)> {
    ws.current.summary().categories.into_iter().find(|c| c.key == Category::Styles).unwrap().banks.into_iter().map(|b| (b.name, b.count)).collect()
}
/// The sounds an item of the edited set selects, sorted.
fn uses(ws: &Workspace, bank: &str, name: &str) -> Vec<String> {
    let row = ws.current.list(Category::Styles, Some(bank)).into_iter().find(|r| r.name == name).unwrap_or_else(|| panic!("no {name} in {bank}"));
    let mut labels: Vec<String> = ws.current.uses_links(ws.current.parse_id(&row.id).unwrap()).into_iter().map(|l| l.label).collect();
    labels.sort();
    labels
}
fn import(items: &[&str], bank: &str) -> Command {
    Command::Import { set: 1, items: items.iter().map(|s| s.to_string()).collect(), bank: bank.into(), index: None, slot: None }
}
fn move_items(items: &[&str], bank: &str, index: Option<usize>) -> Command {
    Command::MoveItems { items: items.iter().map(|s| s.to_string()).collect(), bank: bank.into(), index }
}
fn read(root: &Path, rel: &str) -> Vec<u8> {
    std::fs::read(root.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}
fn exists(root: &Path, rel: &str) -> bool {
    root.join(rel).exists()
}

const BALLAD: &str = "file:STYLE/Songs/01- Ballad.stg";
const TWIN: &str = "file:STYLE/Songs/02- Twin.stg";
const NINTH: &str = "file:STYLE/Songs/03- Ninth.stg";
const HOLE: &str = "file:STYLE/Songs/04- Hole.stg";
const ALPHA: &str = "file:STYLE/Bank A/001 Alpha.stg";
const PLAIN: &str = "file:STYLE/Bank B/Plain.stg";

// ---------------------------------------------------------------- banks

#[test]
fn banks_can_be_made_renamed_and_deleted() {
    let s = sets("banks", false);
    let mut ws = open(&s.mine);
    let new = |name: &str| Command::NewBank { category: Category::Styles, name: name.into() };
    let rename = |bank: &str, name: &str| Command::RenameBank { bank: bank.into(), name: name.into() };
    let delete = |bank: &str| Command::DeleteBank { bank: bank.into() };

    ws.apply(&new("Live: 2026")).unwrap();
    assert_eq!(banks(&ws), [("Bank A".to_string(), 3), ("Bank B".to_string(), 2), ("Live: 2026".to_string(), 0)], "an empty bank is listed");
    ws.apply(&move_items(&[PLAIN], "STYLE/Live%3A 2026", None)).unwrap();
    ws.apply(&rename("STYLE/Bank A", "Main")).unwrap();
    assert_eq!(banks(&ws), [("Main".to_string(), 3), ("Bank B".to_string(), 1), ("Live: 2026".to_string(), 1)]);
    assert_eq!(names(&ws, "Main"), ["001 Alpha", "002 Beta", "004 Delta"], "renaming a bank renames nothing in it");

    // validate
    assert!(ws.apply(&new("main")).unwrap_err().contains("already"), "names clash without regard to case");
    assert!(ws.apply(&new("")).is_err());
    assert!(ws.apply(&rename("STYLE/Bank B", "Main")).unwrap_err().contains("already"));
    assert!(ws.apply(&rename("STYLE/Nowhere", "X")).is_err());
    assert!(ws.apply(&delete("STYLE/Bank B")).unwrap_err().contains("not empty"));
    assert!(ws.apply(&Command::NewBank { category: Category::Sounds, name: "X".into() }).is_err(), "sound banks are fixed");

    // an emptied bank can go, and its name can be used again
    ws.apply(&move_items(&["file:STYLE/Bank B/Loose.stg"], "STYLE/Main", None)).unwrap();
    ws.apply(&delete("STYLE/Bank B")).unwrap();
    assert_eq!(banks(&ws).iter().map(|b| b.0.as_str()).collect::<Vec<_>>(), ["Main", "Live: 2026"]);
    assert!(ws.apply(&move_items(&[ALPHA], "STYLE/Bank B", None)).is_err(), "a deleted bank takes nothing");
    assert_eq!(names(&ws, "Main").last().unwrap(), "004 Loose", "an arrival is numbered into a numbered bank");

    let p = plan(&ws);
    assert!(p.errors.is_empty(), "{:?}", p.errors);
    let text: Vec<&str> = p.changes.iter().map(|c| c.text.as_str()).collect();
    assert!(text.contains(&"New style bank \"Live: 2026\""), "{text:?}");
    assert!(text.contains(&"Style bank \"Bank A\" renamed \"Main\""), "{text:?}");
    assert!(text.contains(&"Style bank \"Bank B\" deleted"), "{text:?}");

    let out = s.dir.join("Out.KST");
    save_as(&ws, &out, &SaveOptions::default()).unwrap();
    assert!(!exists(&out, "STYLE/Bank A") && !exists(&out, "STYLE/Bank B"), "old folders are gone");
    assert_eq!(read(&out, "STYLE/Main/001 Alpha.stg"), read(&s.mine, "STYLE/Bank A/001 Alpha.stg"));
    assert_eq!(read(&out, "STYLE/Live%3A 2026/Plain.stg"), read(&s.mine, "STYLE/Bank B/Plain.stg"));
    assert_eq!(
        String::from_utf8(read(&out, "STYLE/metadir.json")).unwrap(),
        "{\n  \"subdirs\":\n  [\n    { \"dir\":\"Main\" },\n    { \"dir\":\"Live%3A 2026\" }\n  ]\n}\n",
        "the list of banks follows: renamed in place, deleted removed, new at the end"
    );
    assert_eq!(
        String::from_utf8(read(&out, "STYLE/Main/metadir.json")).unwrap(),
        "{\n  \"files\":\n  [\n    { \"file\":\"001 Alpha.stg\", \"icon\":\"sknIcoStyle_Dance3\" },\n    { \"file\":\"002 Beta.stg\" },\n    { \"file\":\"003 Delta.stg\" },\n    { \"file\":\"004 Loose.stg\" }\n  ]\n}\n"
    );

    // a bank that is only renamed takes its order file along untouched; an empty new bank gets its folder
    while ws.undo().is_some() {}
    ws.apply(&rename("STYLE/Bank A", "Main")).unwrap();
    ws.apply(&new("Empty")).unwrap();
    let out = s.dir.join("Out2.KST");
    save_as(&ws, &out, &SaveOptions::default()).unwrap();
    assert_eq!(read(&out, "STYLE/Main/metadir.json"), read(&s.mine, "STYLE/Bank A/metadir.json"));
    assert!(out.join("STYLE/Empty").is_dir() && !exists(&out, "STYLE/Bank A"));
    assert!(String::from_utf8(read(&out, "STYLE/metadir.json")).unwrap().contains("{ \"dir\":\"Empty\" }"));

    // deleting and making the bank again within a session is no change at all
    while ws.undo().is_some() {}
    ws.apply(&move_items(&[PLAIN, "file:STYLE/Bank B/Loose.stg"], "STYLE/Bank A", None)).unwrap();
    ws.apply(&delete("STYLE/Bank B")).unwrap();
    ws.apply(&new("Bank B")).unwrap();
    assert_eq!(banks(&ws), [("Bank A".to_string(), 5), ("Bank B".to_string(), 0)]);
    let _ = std::fs::remove_dir_all(&s.dir);
}

// ---------------------------------------------------------------- numbering across banks

#[test]
fn numbers_follow_the_bank_an_item_moves_into() {
    let s = sets("numbers", false);
    let mut ws = open(&s.mine);
    assert_eq!(names(&ws, "Bank A"), ["001 Alpha", "002 Beta", "004 Delta"]);

    // into a numbered bank: the arrival gets the number of its position, the rest follow
    ws.apply(&move_items(&[PLAIN], "STYLE/Bank A", Some(1))).unwrap();
    assert_eq!(names(&ws, "Bank A"), ["001 Alpha", "002 Plain", "003 Beta", "004 Delta"]);
    // out of a numbered bank into one that is not: the number is stripped
    ws.apply(&move_items(&[ALPHA], "STYLE/Bank B", None)).unwrap();
    assert_eq!(names(&ws, "Bank B"), ["Loose", "Alpha"]);
    ws.undo();
    ws.undo();

    // a bank whose numbers have gaps is left alone when an item only leaves it
    ws.apply(&move_items(&["file:STYLE/Bank A/002 Beta.stg"], "STYLE/Bank B", None)).unwrap();
    assert_eq!(names(&ws, "Bank A"), ["001 Alpha", "004 Delta"], "no renames in the bank it left");
    assert_eq!(names(&ws, "Bank B"), ["Loose", "Plain", "Beta"]);
    // reordering it numbers it by position
    ws.apply(&move_items(&["file:STYLE/Bank A/004 Delta.stg"], "STYLE/Bank A", Some(0))).unwrap();
    assert_eq!(names(&ws, "Bank A"), ["001 Delta", "002 Alpha"]);
    // a rename keeps the number
    ws.apply(&Command::Rename { item: ALPHA.into(), name: "Omega".into() }).unwrap();
    assert_eq!(names(&ws, "Bank A"), ["001 Delta", "002 Omega"]);
    // with numbering turned off, numbers are stripped and arrivals keep their names
    ws.apply(&Command::NumberBank { bank: "STYLE/Bank A".into(), numbering: None }).unwrap();
    ws.apply(&move_items(&[PLAIN], "STYLE/Bank A", None)).unwrap();
    assert_eq!(names(&ws, "Bank A"), ["Delta", "Omega", "Plain"]);
    let _ = std::fs::remove_dir_all(&s.dir);
}

// ---------------------------------------------------------------- copies inside a set

#[test]
fn styles_are_copied_inside_a_set() {
    let s = sets("copy", false);
    let mut ws = open(&s.mine);
    let copy = |items: &[&str], bank: &str, index: Option<usize>| Command::Import { set: 0, items: items.iter().map(|x| x.to_string()).collect(), bank: bank.into(), index, slot: None };

    ws.apply(&copy(&[ALPHA], "STYLE/Bank B", Some(0))).unwrap();
    assert_eq!(names(&ws, "Bank B"), ["Alpha", "Loose", "Plain"], "the copy loses its number in a bank without numbers");
    assert_eq!(names(&ws, "Bank A"), ["001 Alpha", "002 Beta", "004 Delta"], "the original stays");
    // a copy in the same bank gets a free name and its own number
    ws.apply(&copy(&[ALPHA], "STYLE/Bank A", None)).unwrap();
    assert_eq!(names(&ws, "Bank A"), ["001 Alpha", "002 Beta", "003 Delta", "004 Alpha"]);
    // a copy of a copy; and copies follow a moved sound like any other file
    let first_copy = ws.current.list(Category::Styles, Some("Bank B")).remove(0).id;
    ws.apply(&copy(&[&first_copy], "STYLE/Bank B", None)).unwrap();
    assert_eq!(names(&ws, "Bank B"), ["Alpha", "Loose", "Plain", "Alpha(1)"]);
    ws.apply(&Command::PlaceSounds { items: vec!["sound:USER01/0".into()], bank: "USER02".into(), slot: 5, copy: false }).unwrap();
    assert_eq!(uses(&ws, "Bank B", "Alpha(1)"), ["USER02 #5 Piano", "USERDK01 #2 Kit A"]);
    assert!(ws.apply(&copy(&["sound:USER01/1"], "USER02", None)).is_err(), "sounds are copied with Place");

    let out = s.dir.join("Out.KST");
    save_as(&ws, &out, &SaveOptions::default()).unwrap();
    let moved = read(&out, "STYLE/Bank B/Alpha.stg");
    assert_eq!(moved, read(&out, "STYLE/Bank B/Alpha(1).stg"));
    assert_eq!(moved, read(&out, "STYLE/Bank A/004 Alpha.stg"));
    assert_eq!(moved, style(1, 5, 2), "the copies select the sound where it is now");
    assert!(String::from_utf8(read(&out, "STYLE/Bank A/metadir.json")).unwrap().contains("{ \"file\":\"004 Alpha.stg\", \"icon\":\"sknIcoStyle_Dance3\" }"), "a copy keeps the icon");

    ws.undo();
    ws.undo();
    ws.undo();
    assert_eq!(names(&ws, "Bank A"), ["001 Alpha", "002 Beta", "004 Delta"]);
    assert_eq!(names(&ws, "Bank B"), ["Alpha", "Loose", "Plain"]);
    let _ = std::fs::remove_dir_all(&s.dir);
}

// ---------------------------------------------------------------- importing

#[test]
fn an_imported_style_brings_its_sounds_and_samples() {
    let s = sets("style", false);
    let mut ws = pair(&s);

    let done = ws.apply(&import(&[BALLAD], "STYLE/Bank B")).unwrap();
    assert_eq!(done.label, "Import \"Ballad\" from Other.KST into Bank B");
    assert_eq!(names(&ws, "Bank B"), ["Loose", "Plain", "Ballad"], "the number is stripped in a bank without numbers");
    // Pad keeps its bank and slot (truly free here); Kit X cannot (Kit A is there) and takes the first free slot
    assert_eq!(slots(&ws, Category::Sounds, "USER02"), [(3, "Pad".to_string())]);
    assert_eq!(slots(&ws, Category::DrumKits, "USERDK01"), [(0, "Kit X".to_string()), (2, "Kit A".to_string())]);
    assert_eq!(uses(&ws, "Bank B", "Ballad"), ["USER02 #3 Pad", "USERDK01 #0 Kit X"], "the style is repointed to where they landed");
    // only what they need: multisample 1 with samples 1 and 2, drum sample 1 with sample 3; not multisample 2 / sample 4
    let m = &ws.current.memory;
    assert_eq!((m.samples, m.multisamples, m.drum_samples, m.pcm_files), (3, 1, 1, 1));
    let text: Vec<String> = done.changes.iter().map(|c| format!("{}: {}", c.kind, c.text)).collect();
    assert!(text.iter().any(|t| t.starts_with("samples: Samples to copy: 1 multisample(s), 1 drum sample(s), 3 sample(s)")), "{text:?}");
    assert!(text.contains(&"import: \"Pad\" from Other.KST → USER02 #3".to_string()), "{text:?}");
    assert!(ws.current.problems.iter().all(|p| p.kind != "missing-audio" && p.kind != "pcm-address"), "the edited view is consistent");

    // a sound that is already here, identical, is reused; nothing is copied for it
    ws.apply(&import(&[TWIN], "STYLE/Bank B")).unwrap();
    assert_eq!(slots(&ws, Category::Sounds, "USER01"), [(0, "Piano".to_string()), (1, "Strings".to_string())]);
    assert_eq!(uses(&ws, "Bank B", "Twin"), ["USER01 #0 Piano", "USERDK01 #0 Kit X"], "and Kit X is not imported twice");
    // the slot Loose points at (USER01 #9) is empty but not truly free: Nine goes to the first free slot instead
    ws.apply(&import(&[NINTH], "STYLE/Bank A")).unwrap();
    assert_eq!(slots(&ws, Category::Sounds, "USER01"), [(0, "Piano".to_string()), (1, "Strings".to_string()), (2, "Nine".to_string())]);
    assert_eq!(names(&ws, "Bank A"), ["001 Alpha", "002 Beta", "003 Delta", "004 Ninth"], "numbered into a numbered bank");
    assert_eq!(uses(&ws, "Bank A", "004 Ninth"), ["USER01 #2 Nine", "USERDK01 #0 Kit X"]);
    // an imported file that selected an empty slot keeps selecting it; the plan says so when it now holds a sound
    ws.apply(&import(&[HOLE], "STYLE/Bank B")).unwrap();
    assert!(plan(&ws).warnings.iter().all(|w| !w.contains("Hole")));
    ws.apply(&Command::PlaceSounds { items: vec!["sound:USER01/1".into()], bank: "USER02".into(), slot: 7, copy: false }).unwrap();
    let p = plan(&ws);
    assert!(p.warnings.iter().any(|w| w.contains("\"Hole\" selects USER02 #7") && w.contains("Strings")), "{:?}", p.warnings);
    assert!(p.warnings.iter().any(|w| w.contains("no samples of its own")), "{:?}", p.warnings);
    assert!(p.errors.is_empty(), "{:?}", p.errors);
    assert!(p.load_note.contains("new samples"));
    assert_eq!(p.files_imported, 0, "all four select Kit X, which is at another slot here, so all four are written repointed");
    ws.undo();

    // importing the same thing again changes nothing
    assert!(ws.apply(&import(&[TWIN], "STYLE/Bank B")).unwrap_err().contains("already has"));
    // validate
    assert!(ws.apply(&import(&[BALLAD], "STYLE/Nowhere")).is_err());
    assert!(ws.apply(&import(&["sound:USER02/3", BALLAD], "STYLE/Bank B")).is_err());
    assert!(ws.apply(&Command::Import { set: 4, items: vec![BALLAD.into()], bank: "STYLE/Bank B".into(), index: None, slot: None }).is_err());

    let before = (read(&s.other, "MULTISMP/RAM.KMP"), read(&s.other, "PCM/RAM01.PCM"), read(&s.mine, "SOUND/USER01.PCG"));
    let out = s.dir.join("Out.KST");
    save_as(&ws, &out, &SaveOptions::default()).expect("written and verified against the plan");
    assert_eq!(before, (read(&s.other, "MULTISMP/RAM.KMP"), read(&s.other, "PCM/RAM01.PCM"), read(&s.mine, "SOUND/USER01.PCG")), "neither set is touched");

    // the files: the style with only its selections patched, copies byte for byte
    assert_eq!(read(&out, "STYLE/Bank B/Ballad.stg"), style(1, 3, 0));
    assert_eq!(read(&out, "STYLE/Bank B/Twin.stg"), style(0, 0, 0));
    assert_eq!(read(&out, "STYLE/Bank A/004 Ninth.stg"), style(0, 2, 0));
    assert_eq!(read(&out, "STYLE/Bank B/Hole.stg"), style(1, 7, 0));
    assert!(String::from_utf8(read(&out, "STYLE/Bank B/metadir.json")).unwrap().contains("{ \"file\":\"Ballad.stg\", \"icon\":\"sknIcoStyle_Pop1\" }"), "the icon comes along");
    // the sample side, read back
    let written = open(&out);
    let w = &written.source;
    assert_eq!((w.memory.samples, w.memory.multisamples, w.memory.drum_samples, w.memory.pcm_files), (3, 1, 1, 1));
    assert!(w.problems.iter().all(|p| p.severity != pa5x_engine::problems::Severity::Error), "{:?}", w.problems.iter().map(|p| &p.message).collect::<Vec<_>>());
    let kmp_file = read(&out, "MULTISMP/RAM.KMP");
    let kmp = Kmp::parse(&KorfFile::parse(&kmp_file).unwrap().entries[0].data().unwrap()).unwrap();
    kmp.validate().unwrap();
    assert_eq!((0..3).map(|i| (kmp.sample_pcm_id(i), kmp.sample_pcm_address(i))).collect::<Vec<_>>(), [(id(0xA0, 1), (0, 0)), (id(0xA0, 2), (0, 1)), (id(0xA0, 3), (0, 2))]);
    assert_eq!((kmp.ms_id(0), kmp.ms_zone_range(0), kmp.zone_sample(0), kmp.zone_sample(1)), (id(0xB0, 1), 0..2, Some(0), Some(1)));
    assert_eq!((kmp.drum_id(0), kmp.drum_sample_refs(0)[0]), (id(0xC0, 1), Some(2)));
    let pcm_file = read(&out, "PCM/RAM01.PCM");
    let pcm = KorfFile::parse(&pcm_file).unwrap();
    assert!(pcm.bad_checks().unwrap().is_empty());
    let theirs_file = read(&s.other, "PCM/RAM01.PCM");
    let theirs = KorfFile::parse(&theirs_file).unwrap();
    for (k, e) in pcm.entries.iter().enumerate() {
        assert_eq!(e.field(tag::ADDRESS).unwrap(), [6, 0, k as u8]);
        assert_eq!(e.payload, theirs.entries[k].payload, "audio is copied byte for byte");
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        assert_ne!(std::fs::metadata(out.join("MULTISMP/RAM.KMP")).unwrap().file_attributes() & 0x4, 0, "RAM.KMP has the System attribute");
    }
    let _ = std::fs::remove_dir_all(&s.dir);
}

#[test]
fn what_is_already_in_the_set_is_reused_and_nothing_moves() {
    let s = sets("reuse", true);
    let mut ws = pair(&s);
    // sounds dropped on a sound bank: first truly free slots; a drum kit cannot go there
    ws.apply(&Command::Import { set: 1, items: vec!["sound:USER02/3".into(), "sound:USER01/9".into()], bank: "USER01".into(), index: None, slot: None }).unwrap();
    assert_eq!(slots(&ws, Category::Sounds, "USER01"), [(0, "Piano".to_string()), (1, "Strings".to_string()), (2, "Pad".to_string()), (3, "Nine".to_string())]);
    assert!(ws.apply(&Command::Import { set: 1, items: vec!["sound:USERDK01/2".into()], bank: "USER01".into(), index: None, slot: None }).unwrap_err().contains("drum kit banks"));
    // onto a chosen slot: it must be empty
    assert!(ws.apply(&Command::Import { set: 1, items: vec!["sound:USERDK01/2".into()], bank: "USERDK01".into(), index: None, slot: Some(2) }).unwrap_err().contains("not empty"));
    ws.apply(&Command::Import { set: 1, items: vec!["sound:USERDK01/2".into()], bank: "USERDK02".into(), index: None, slot: Some(100) }).unwrap();
    assert_eq!(slots(&ws, Category::DrumKits, "USERDK02"), [(100, "Kit X".to_string())]);
    // a style that uses them finds them where they are
    ws.apply(&import(&[BALLAD], "STYLE/Bank B")).unwrap();
    assert_eq!(uses(&ws, "Bank B", "Ballad"), ["USER01 #2 Pad", "USERDK02 #100 Kit X"]);

    // sample 1 is already here (same ID): reused. Samples 2 and 3 are new, in a new PCM file.
    let m = &ws.current.memory;
    assert_eq!((m.samples, m.multisamples, m.drum_samples, m.pcm_files), (3, 2, 2, 2));
    let p = plan(&ws);
    assert!(p.changes.iter().any(|c| c.text.contains("2 sample(s)") && c.text.contains("reused: 0 multisample(s), 0 drum sample(s), 1 sample(s)")), "{:?}", p.changes);
    assert!(p.errors.is_empty() && p.files_rewritten.contains(&"PCM/RAM02.PCM".to_string()) && p.files_rewritten.contains(&"MULTISMP/RAM.KMP".to_string()), "{:?}", p.files_rewritten);

    let out = s.dir.join("Out.KST");
    save_as(&ws, &out, &SaveOptions::default()).unwrap();
    assert_eq!(read(&out, "PCM/RAM01.PCM"), read(&s.mine, "PCM/RAM01.PCM"), "existing audio files are never rewritten");
    let kmp_file = read(&out, "MULTISMP/RAM.KMP");
    let kmp = Kmp::parse(&KorfFile::parse(&kmp_file).unwrap().entries[0].data().unwrap()).unwrap();
    let old_file = read(&s.mine, "MULTISMP/RAM.KMP");
    let old = Kmp::parse(&KorfFile::parse(&old_file).unwrap().entries[0].data().unwrap()).unwrap();
    assert_eq!((&kmp.samples[..1], &kmp.zones[..1], &kmp.multisamples[..1]), (&old.samples[..], &old.zones[..], &old.multisamples[..]), "what was there is unchanged, at the same index");
    assert_eq!((kmp.samples.len(), kmp.sample_pcm_address(1), kmp.sample_pcm_address(2)), (3, (1, 0), (1, 1)));
    assert_eq!((kmp.ms_id(1), kmp.ms_zone_range(1), kmp.zone_sample(1), kmp.zone_sample(2)), (id(0xB0, 1), 1..3, Some(0), Some(1)), "the imported multisample's first zone plays the sample that was already here");
    // imported audio carries this set's build stamp
    let pcm_file = read(&out, "PCM/RAM02.PCM");
    for e in &KorfFile::parse(&pcm_file).unwrap().entries {
        assert_eq!(e.field(tag::HISTORY).unwrap(), b"Z105A ORT v1.4.3");
    }
    let written = open(&out);
    assert!(written.source.problems.iter().all(|p| p.kind != "foreign-build"));
    // Kit X named a drum sample its own set lacked; this set has one with that ID, so here the
    // kit finds it. The plan could not know, and the save is still accepted as matching it.
    let kit = written.current.list(Category::DrumKits, Some("USERDK02")).remove(0);
    assert_eq!((kit.name.as_str(), kit.uses), ("Kit X", 2));

    // undo takes the samples out of the plan again
    while ws.undo().is_some() {}
    assert_eq!(ws.current.memory.samples, 1);
    assert!(!ws.is_dirty());
    let _ = std::fs::remove_dir_all(&s.dir);
}

#[test]
fn an_import_that_would_break_a_limit_is_refused() {
    let s = sets("limit", false);
    // Mine already holds every multisample the keyboard allows
    let full: Vec<(u8, &[u32])> = Vec::new();
    Samples { stamp: "Z105A ORT v1.4.3", samples: &[(9, 100)], multisamples: &full, drums: &[], per_file: 170 }.write(&s.mine);
    {
        let path = s.mine.join("MULTISMP/RAM.KMP");
        let bytes = std::fs::read(&path).unwrap();
        let mut file = KorfFile::parse(&bytes).unwrap().into_owned();
        let mut kmp = Kmp::parse(&file.entries[0].data().unwrap()).unwrap();
        for n in 0..7590u32 {
            let mut rec = [0u8; MS_REC];
            rec[36..164].fill(0xFF);
            rec[168..176].copy_from_slice(&[0xBB, 0, 0, 0, (n >> 24) as u8, (n >> 16) as u8, (n >> 8) as u8, n as u8]);
            kmp.multisamples.push(rec);
        }
        file.entries[0].set_data(kmp.build().unwrap(), Some(false)).unwrap();
        std::fs::write(&path, file.build().unwrap()).unwrap();
    }
    let mut ws = pair(&s);
    assert_eq!(ws.current.memory.multisamples, 7590);
    let refused = ws.apply(&import(&[BALLAD], "STYLE/Bank B")).unwrap_err();
    assert!(refused.contains("Multisamples would be 7591 of 7590"), "{refused}");
    assert!(refused.contains("\"Pad\""), "it names what weighs most: {refused}");
    assert!(!ws.is_dirty(), "nothing was changed");
    // what needs no multisample still goes in
    ws.apply(&import(&[TWIN], "STYLE/Bank B")).unwrap();
    let _ = std::fs::remove_dir_all(&s.dir);
}

// ---------------------------------------------------------------- the real set, when present

fn real_set() -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var_os("PA5X_TEST_SET")?);
    path.join("MULTISMP/RAM.KMP").is_file().then_some(path)
}

/// Import one style from the keyboard backup into the small set: its sounds, and exactly the
/// samples they need, arrive; the result opens with no errors and its audio matches the backup's.
#[test]
fn real_set_style_imports_with_exactly_what_it_needs() {
    let Some(real) = real_set() else {
        eprintln!("skipped: no real set");
        return;
    };
    let s = sets("real", false);
    let mut ws = open(&s.mine);
    let (donor, _) = open_set(&real, &OpenOptions::default()).unwrap();
    let donor = Arc::new(donor);
    ws.add_donor(Arc::clone(&donor)).unwrap();
    let style = donor.list(Category::Styles, None).into_iter().max_by_key(|r| r.uses).expect("the set has styles");
    let item = donor.parse_id(&style.id).unwrap();
    let needed = donor.samples_needed(item).len() as u64;
    ws.apply(&import(&[&style.id], "STYLE/Bank B")).unwrap();
    assert_eq!(ws.current.memory.samples, needed, "exactly the samples \"{}\" needs", style.name);
    assert!(needed > 0, "pick a style with sampled sounds");
    let out = s.dir.join("Out.KST");
    let report = save_as(&ws, &out, &SaveOptions::default()).expect("written and verified");
    eprintln!("imported \"{}\": {} sounds, {needed} samples, {:.1} MB written in {:.0} ms, verified in {:.0} ms", style.name, style.uses, report.bytes as f64 / 1_048_576.0, report.write_ms, report.verify_ms);

    let written = open(&out);
    let w = &written.source;
    assert_eq!(w.memory.samples, needed);
    let errors: Vec<&str> = w.problems.iter().filter(|p| p.severity == pa5x_engine::problems::Severity::Error).map(|p| p.message.as_str()).collect();
    assert!(errors.is_empty(), "{errors:?}");
    assert!(w.problems.iter().all(|p| !matches!(p.kind, "missing-audio" | "pcm-address" | "pcm-header" | "kmp" | "check-value")));
    // every sound the style selects is there, and none of its parts points at an empty slot
    let row = written.current.list(Category::Styles, Some("Bank B")).into_iter().find(|r| r.name == pa5x_engine::edit::strip_number(&style.name) || r.name == style.name).expect("the style is in Bank B");
    assert_eq!(row.uses, style.uses);
    let t = match w.parse_id(&row.id) {
        Some(pa5x_engine::NodeRef::File(t)) => t,
        _ => unreachable!(),
    };
    let donor_t = match item {
        pa5x_engine::NodeRef::File(t) => t,
        _ => unreachable!(),
    };
    assert_eq!(w.empty_refs.iter().filter(|e| e.tree == t).count(), donor.empty_refs.iter().filter(|e| e.tree == donor_t).count());
    // same memory cost as in the backup
    assert_eq!(w.memory_cost(pa5x_engine::NodeRef::File(t)), donor.memory_cost(item));
    let _ = std::fs::remove_dir_all(&s.dir);
}

// ---------------------------------------------------------------- M5: delete, cleanup, repairs
// These edit "Other", the set with samples: sample records 1, 2, 3 (audio in RAM01), 4 and 5
// (RAM02). Multisample 1 plays samples 1 and 2 (sound Pad), drum sample 1 plays sample 3 (Kit X),
// multisample 2 plays sample 4 and no sound uses it, and nothing plays sample 5.

fn kmp_of(set: &Path) -> Kmp {
    let file = read(set, "MULTISMP/RAM.KMP");
    let kmp = Kmp::parse(&KorfFile::parse(&file).unwrap().entries[0].data().unwrap()).unwrap();
    kmp.validate().unwrap();
    kmp
}
fn counts(ws: &Workspace) -> (u64, u64, u64, u64) {
    let m = &ws.current.memory;
    (m.samples, m.multisamples, m.drum_samples, m.pcm_files)
}
fn delete(items: &[&str], dependents: bool) -> Command {
    Command::Delete { items: items.iter().map(|s| s.to_string()).collect(), dependents }
}

#[test]
fn cleanup_removes_what_nothing_uses_and_renumbers_the_rest() {
    let s = sets("cleanup", false);
    let mut ws = open(&s.other);
    assert_eq!(counts(&ws), (5, 2, 1, 2));

    // "Not assigned to any Sound (+Samples/Drum Samples)": multisample 2 and its sample 4
    let done = ws.apply(&Command::Cleanup { unlinked: true, unassigned: false }).unwrap();
    assert_eq!(counts(&ws), (4, 1, 1, 2));
    assert!(done.changes.iter().any(|c| c.kind == "cleanup" && c.text.starts_with("Removed: 1 multisample(s), 0 drum sample(s), 1 sample(s);")), "{:?}", done.changes);
    // "Not assigned to any Multisample/DrumKit": sample 5, which nothing plays
    ws.apply(&Command::Cleanup { unlinked: false, unassigned: true }).unwrap();
    assert_eq!(counts(&ws), (4, 2, 1, 2), "only sample 5 goes; multisample 2 and its sample stay");
    ws.apply(&Command::Cleanup { unlinked: true, unassigned: true }).unwrap();
    assert_eq!(counts(&ws), (3, 1, 1, 1), "RAM02 held only removed audio, so the file goes too");
    assert!(ws.apply(&Command::Cleanup { unlinked: true, unassigned: true }).is_err(), "nothing changes the second time");
    assert!(ws.current.problems.iter().all(|p| !matches!(p.kind, "missing-audio" | "pcm-address" | "kmp")));
    assert_eq!(uses(&ws, "Songs", "01- Ballad"), ["USER02 #3 Pad", "USERDK01 #2 Kit X"], "what sounds use is untouched");

    let p = plan(&ws);
    assert!(p.errors.is_empty(), "{:?}", p.errors);
    assert_eq!(p.files_rewritten, ["MULTISMP/RAM.KMP"], "RAM01 loses nothing and is copied; RAM02 is not written at all");
    let out = s.dir.join("Out.KST");
    save_as(&ws, &out, &SaveOptions::default()).expect("written and verified");
    assert_eq!(read(&out, "PCM/RAM01.PCM"), read(&s.other, "PCM/RAM01.PCM"));
    assert!(!exists(&out, "PCM/RAM02.PCM"));
    assert_eq!(read(&out, "SOUND/USER02.PCG"), read(&s.other, "SOUND/USER02.PCG"), "sounds are not touched");
    let (new, old) = (kmp_of(&out), kmp_of(&s.other));
    assert_eq!((&new.samples[..], &new.zones[..], &new.multisamples[..], &new.drums[..]), (&old.samples[..3], &old.zones[..2], &old.multisamples[..1], &old.drums[..]), "the records that stay are byte for byte the old ones");

    while ws.undo().is_some() {}
    assert_eq!(counts(&ws), (5, 2, 1, 2));
    let _ = std::fs::remove_dir_all(&s.dir);
}

#[test]
fn deleting_an_item_can_take_what_only_it_used() {
    let s = sets("delete", false);
    let mut ws = open(&s.other);

    // Ballad alone uses Pad; Kit X is used by the other styles too
    let done = ws.apply(&delete(&[BALLAD], true)).unwrap();
    assert_eq!(done.label, "Delete \"01- Ballad\" with 1 sound(s) and the samples only it used");
    assert_eq!(names(&ws, "Songs"), ["02- Twin", "03- Ninth", "04- Hole"], "a bank with gaps in its numbers is not renamed when an item leaves");
    assert!(slots(&ws, Category::Sounds, "USER02").is_empty(), "Pad went with it");
    assert_eq!(slots(&ws, Category::DrumKits, "USERDK01"), [(2, "Kit X".to_string())]);
    assert_eq!(counts(&ws), (3, 1, 1, 2), "multisample 1 and samples 1 and 2 are freed; the unused multisample 2 is not, cleanup was not asked for");
    let text: Vec<String> = done.changes.iter().map(|c| format!("{}: {}", c.kind, c.text)).collect();
    assert!(text.contains(&"delete: Style \"01- Ballad\" deleted from Songs".to_string()), "{text:?}");
    assert!(text.contains(&"delete: \"Pad\" deleted from USER02 #3, with the samples only it used".to_string()), "{text:?}");
    assert!(text.iter().any(|t| t.starts_with("cleanup: Removed: 1 multisample(s), 0 drum sample(s), 2 sample(s)")), "{text:?}");

    let out = s.dir.join("Out.KST");
    save_as(&ws, &out, &SaveOptions::default()).expect("written and verified");
    assert!(!exists(&out, "STYLE/Songs/01- Ballad.stg") && !exists(&out, "SOUND/USER02.PCG"), "an emptied sound bank has no file");
    assert_eq!(read(&out, "STYLE/Songs/02- Twin.stg"), read(&s.other, "STYLE/Songs/02- Twin.stg"));
    assert!(!String::from_utf8(read(&out, "STYLE/Songs/metadir.json")).unwrap().contains("Ballad"));
    // every index after the removed records moved down, and still means the same sample
    let (new, old) = (kmp_of(&out), kmp_of(&s.other));
    assert_eq!(new.samples[..], old.samples[2..], "samples 3, 4, 5 are now 0, 1, 2; their records and PCM addresses are unchanged");
    assert_eq!((new.ms_id(0), new.ms_zone_range(0), new.zone_sample(0)), (id(0xB0, 2), 0..1, Some(1)), "multisample 2 still plays sample 4");
    assert_eq!((new.drum_id(0), new.drum_sample_refs(0)[0]), (id(0xC0, 1), Some(0)), "the drum sample still plays sample 3");
    // RAM01 keeps only sample 3, at the address it had
    let pcm_file = read(&out, "PCM/RAM01.PCM");
    let pcm = KorfFile::parse(&pcm_file).unwrap();
    assert!(pcm.bad_checks().unwrap().is_empty());
    assert_eq!(pcm.entries.iter().map(|e| e.field(tag::ADDRESS).unwrap().to_vec()).collect::<Vec<_>>(), [vec![6, 0, 2]]);
    assert_eq!(read(&out, "PCM/RAM02.PCM"), read(&s.other, "PCM/RAM02.PCM"));
    let written = open(&out);
    assert_eq!(counts(&written), (3, 1, 1, 2));
    assert!(written.source.problems.iter().all(|p| p.severity != pa5x_engine::problems::Severity::Error));

    // without "what only it used", only the item goes
    ws.undo();
    ws.apply(&delete(&[BALLAD], false)).unwrap();
    assert_eq!((slots(&ws, Category::Sounds, "USER02").len(), counts(&ws)), (1, (5, 2, 1, 2)));
    // a sound that files still select: allowed, and the plan says who goes silent
    ws.apply(&delete(&["sound:USERDK01/2"], true)).unwrap();
    assert_eq!(counts(&ws), (4, 2, 0, 2), "its drum sample and sample 3 are freed");
    let p = plan(&ws);
    assert!(p.warnings.iter().any(|w| w.contains("\"Kit X\" is deleted, but 3 file(s) still select it")), "{:?}", p.warnings);
    // deleting several things at once; validate
    ws.apply(&delete(&[TWIN, NINTH, "sound:USER01/9"], false)).unwrap();
    assert_eq!(names(&ws, "Songs"), ["04- Hole"]);
    assert!(ws.apply(&delete(&[TWIN], false)).is_err(), "it is already gone");
    assert!(ws.apply(&delete(&["ms:0"], false)).is_err());
    assert!(ws.apply(&delete(&[], false)).is_err());
    while ws.undo().is_some() {}
    assert_eq!(names(&ws, "Songs").len(), 4);
    let _ = std::fs::remove_dir_all(&s.dir);
}

#[test]
fn cleanup_and_import_work_in_one_plan() {
    // Mine has sample 1 and multisample 9 (unused by any sound); import brings multisample 1,
    // which plays sample 1 (already here, reused) and sample 2 (new)
    let s = sets("both", true);
    let mut ws = pair(&s);
    ws.apply(&Command::Cleanup { unlinked: true, unassigned: true }).unwrap();
    assert_eq!(counts(&ws), (0, 0, 0, 0), "multisample 9 and its sample go, and RAM01 with them");
    ws.apply(&import(&[BALLAD], "STYLE/Bank B")).unwrap();
    assert_eq!(counts(&ws), (3, 1, 1, 2), "sample 1 stays after all: the imported multisample plays it");
    let out = s.dir.join("Out.KST");
    save_as(&ws, &out, &SaveOptions::default()).expect("written and verified");
    let kmp = kmp_of(&out);
    assert_eq!((0..3).map(|i| kmp.sample_pcm_id(i)).collect::<Vec<_>>(), [id(0xA0, 1), id(0xA0, 2), id(0xA0, 3)]);
    assert_eq!((kmp.multisamples.len(), kmp.ms_id(0), kmp.zone_sample(0), kmp.zone_sample(1)), (1, id(0xB0, 1), Some(0), Some(1)));
    assert_eq!(read(&out, "PCM/RAM01.PCM"), read(&s.mine, "PCM/RAM01.PCM"));
    let _ = std::fs::remove_dir_all(&s.dir);
}

#[test]
fn repairs_fix_check_values_and_sample_addresses() {
    let s = sets("repair", false);
    // damage: a name changed in a sound bank's directory without its check value, and a sample
    // record that names the wrong PCM slot
    let bank = s.other.join("SOUND/USER01.PCG");
    let mut bytes = std::fs::read(&bank).unwrap();
    let at = bytes.windows(4).position(|w| w == b"Nine").unwrap();
    bytes[at + 1] = b'o';
    std::fs::write(&bank, &bytes).unwrap();
    let path = s.other.join("MULTISMP/RAM.KMP");
    let kmp_bytes = std::fs::read(&path).unwrap();
    let mut file = KorfFile::parse(&kmp_bytes).unwrap().into_owned();
    let mut kmp = Kmp::parse(&file.entries[0].data().unwrap()).unwrap();
    kmp.samples[1][116] = 77;
    file.entries[0].set_data(kmp.build().unwrap(), Some(false)).unwrap();
    std::fs::write(&path, file.build().unwrap()).unwrap();

    let mut ws = open(&s.other);
    let kinds = |ws: &Workspace| -> Vec<&'static str> { ws.current.problems.iter().map(|p| p.kind).filter(|k| matches!(*k, "check-value" | "pcm-address")).collect() };
    assert_eq!(kinds(&ws), ["check-value", "pcm-address"]);
    let done = ws.apply(&Command::Repair { check_values: true, sample_addresses: true }).unwrap();
    assert!(kinds(&ws).is_empty(), "the edited view shows the set as repaired");
    let text: Vec<&str> = done.changes.iter().map(|c| c.text.as_str()).collect();
    assert!(text.contains(&"1 wrong check value(s) in 1 file(s) are corrected") && text.contains(&"1 sample record(s) get the PCM file and slot their audio is really in"), "{text:?}");

    let out = s.dir.join("Out.KST");
    save_as(&ws, &out, &SaveOptions::default()).expect("written and verified");
    let written = open(&out);
    assert!(kinds(&written).is_empty());
    let fixed = read(&out, "SOUND/USER01.PCG");
    assert_eq!(fixed.len(), bytes.len());
    assert!(fixed.iter().zip(&bytes).filter(|(a, b)| a != b).count() <= 4, "only the check value changed");
    assert_eq!(kmp_of(&out).sample_pcm_address(1), (0, 1));
    // one repair without the other
    ws.undo();
    ws.apply(&Command::Repair { check_values: false, sample_addresses: true }).unwrap();
    assert_eq!(kinds(&ws), ["check-value"]);
    let _ = std::fs::remove_dir_all(&s.dir);
}

/// The backup with everything unused removed: the counts the test plan expects, and `RAM.KMP`
/// left in `target/tmp` for `kst/tests/verify_m5.py` to compare with the Python reference.
#[test]
fn real_set_cleanup_removes_the_unused_multisamples() {
    let Some(real) = real_set() else {
        eprintln!("skipped: no real set");
        return;
    };
    let (index, _) = open_set(&real, &OpenOptions::default()).unwrap();
    let mut ws = Workspace::new(index);
    let before = ws.current.memory;
    let unused = ws.current.list(Category::Multisamples, None).into_iter().filter(|r| r.status == "unused").count() as u64;
    let done = ws.apply(&Command::Cleanup { unlinked: true, unassigned: true }).unwrap();
    let after = ws.current.memory;
    eprintln!("{}", done.changes.iter().map(|c| c.text.clone()).collect::<Vec<_>>().join("\n"));
    assert_eq!(after.multisamples, before.multisamples - unused);
    assert!(after.samples < before.samples && after.preload_bytes < before.preload_bytes);
    assert!(ws.current.problems.iter().all(|p| !matches!(p.kind, "missing-audio" | "pcm-address" | "kmp" | "orphan-audio")));
    // no sound lost anything
    let after_by_id: std::collections::HashMap<&str, &pa5x_engine::index::SoundItem> = ws.current.sounds.iter().map(|s| (s.id.as_str(), s)).collect();
    for a in &ws.source.sounds {
        let b = after_by_id[a.id.as_str()];
        assert_eq!((a.scan.multisamples.len(), a.scan.drum_samples.len()), (b.scan.multisamples.len(), b.scan.drum_samples.len()), "{}", a.scan.name);
        // and each still names the same multisamples, by ID
        let ids = |i: &pa5x_engine::SetIndex, s: &pa5x_engine::index::SoundItem| -> Vec<[u8; 8]> { s.scan.multisamples.iter().map(|&j| i.kmp.multisamples[j as usize].id).chain(s.scan.drum_samples.iter().map(|&d| i.kmp.drum_samples[d as usize].id)).collect() };
        assert_eq!(ids(&ws.source, a), ids(&ws.current, b), "{}", a.scan.name);
    }
    let layout = pa5x_engine::import::layout(&ws.pool(), ws.state());
    let bytes = pa5x_engine::import::kmp_bytes(&ws.pool(), &layout).unwrap();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("cleanup-real");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("RAM.KMP"), bytes).unwrap();
    let mut dead: Vec<String> = layout.dead_audio.iter().map(|id| id.iter().map(|b| format!("{b:02x}")).collect()).collect();
    dead.sort();
    std::fs::write(dir.join("dead_audio.txt"), dead.join("\n")).unwrap();
}

// ---------------------------------------------------------------- a new set

#[test]
fn a_new_set_is_filled_from_another_and_saved() {
    let s = sets("new", false);
    let empty = s.dir.join("scratch").join("New Set.KST");
    pa5x_engine::create_empty_set(&empty).unwrap();
    assert!(pa5x_engine::create_empty_set(&empty).is_err(), "never over something that exists");
    let mut ws = open(&empty);
    assert!(ws.current.problems.iter().all(|p| p.kind != "missing-folder"), "an empty set has every standard folder");
    assert!(banks(&ws).is_empty());
    ws.add_donor(Arc::clone(&open(&s.other).source)).unwrap();

    // a whole bank into a new bank of the same name: the names stay as they are, numbers and all
    ws.apply(&Command::NewBank { category: Category::Styles, name: "Songs".into() }).unwrap();
    ws.apply(&import(&[BALLAD, TWIN, NINTH, HOLE], "STYLE/Songs")).unwrap();
    assert_eq!(names(&ws, "Songs"), ["01- Ballad", "02- Twin", "03- Ninth", "04- Hole"]);
    // and from then on the bank is a numbered one
    ws.apply(&Command::Import { set: 0, items: vec![ws.current.list(Category::Styles, Some("Songs")).remove(0).id], bank: "STYLE/Songs".into(), index: None, slot: None }).unwrap();
    assert_eq!(names(&ws, "Songs").last().unwrap(), "05- Ballad");
    ws.undo();
    // the sounds keep the banks and slots they had: nothing was in the way
    assert_eq!(slots(&ws, Category::Sounds, "USER01"), [(0, "Piano".to_string()), (9, "Nine".to_string())]);
    assert_eq!(slots(&ws, Category::Sounds, "USER02"), [(3, "Pad".to_string())]);
    assert_eq!(slots(&ws, Category::DrumKits, "USERDK01"), [(2, "Kit X".to_string())]);

    // search finds items by name across types
    let found = pa5x_engine::view::query(&ws.current, "search", &serde_json::json!({ "query": "ba" })).unwrap();
    let hits: Vec<(String, String)> = found.as_array().unwrap().iter().map(|f| (f["kind"].as_str().unwrap().to_string(), f["name"].as_str().unwrap().to_string())).collect();
    assert!(hits.contains(&("Style".to_string(), "01- Ballad".to_string())), "{hits:?}");
    assert!(pa5x_engine::view::query(&ws.current, "search", &serde_json::json!({ "query": " " })).unwrap().as_array().unwrap().is_empty());

    let out = s.dir.join("Made.KST");
    save_as(&ws, &out, &SaveOptions::default()).expect("written and verified");
    // nothing needed repointing, so every style is the other set's file, byte for byte
    for name in ["01- Ballad", "02- Twin", "03- Ninth", "04- Hole"] {
        assert_eq!(read(&out, &format!("STYLE/Songs/{name}.stg")), read(&s.other, &format!("STYLE/Songs/{name}.stg")));
    }
    assert_eq!(read(&out, "STYLE/Songs/metadir.json"), read(&s.other, "STYLE/Songs/metadir.json"), "order and icons as in the set they came from");
    assert_eq!(read(&out, "SOUND/USER02.PCG"), read(&s.other, "SOUND/USER02.PCG"));
    let made = open(&out);
    assert_eq!(counts(&made), (3, 1, 1, 1), "only the samples that are used came along");
    assert!(made.source.problems.iter().all(|p| p.severity != pa5x_engine::problems::Severity::Error));
    assert!(std::fs::read_dir(&empty).unwrap().all(|e| std::fs::read_dir(e.unwrap().path()).unwrap().next().is_none()), "the scratch set is still empty");
    let _ = std::fs::remove_dir_all(&s.dir);
}

// ---------------------------------------------------------------- saving work in progress

#[test]
fn work_is_saved_and_comes_back_step_by_step() {
    use pa5x_engine::session::{open_work, save_work};
    let s = sets("work", false);
    let mut ws = pair(&s);
    ws.apply(&import(&[BALLAD, TWIN], "STYLE/Bank B")).unwrap();
    ws.apply(&Command::Rename { item: ALPHA.into(), name: "First".into() }).unwrap();
    ws.apply(&move_items(&[PLAIN], "STYLE/Bank A", Some(0))).unwrap();
    ws.apply(&Command::Cleanup { unlinked: true, unassigned: false }).unwrap();
    ws.apply(&delete(&[PLAIN], false)).unwrap();
    ws.undo(); // an undone step is not part of the work

    let file = s.dir.join("my work.pa5xwork");
    save_work(&ws, &file, false).unwrap();
    assert!(save_work(&ws, &s.mine.join("STYLE/x.pa5xwork"), false).unwrap_err().contains("inside a set"), "never inside a set");
    assert!(save_work(&ws, &s.other.join("x.pa5xwork"), false).unwrap_err().contains("inside a set"));

    let back = open_work(&file).unwrap();
    assert!(back.notes.is_empty(), "{:?}", back.notes);
    assert!(!back.new);
    assert_eq!(back.donors.len(), 1);
    let again = back.workspace;
    assert_eq!(again.history().steps, 4);
    assert_eq!(again.history().undo.as_deref(), Some("Clean up unused samples"));
    for bank in ["Bank A", "Bank B"] {
        assert_eq!(names(&again, bank), names(&ws, bank));
    }
    assert_eq!(counts(&again), counts(&ws));
    assert_eq!(plan(&again).changes, plan(&ws).changes, "the same plan as before it was saved");
    // and it can be exported like any other work
    save_as(&again, &s.dir.join("Out.KST"), &SaveOptions::default()).expect("written and verified");

    // a set that changed since: the work comes back up to the step that no longer fits
    std::fs::remove_file(s.mine.join("STYLE/Bank B/Plain.stg")).unwrap();
    let partly = open_work(&file).unwrap();
    assert_eq!(partly.workspace.history().steps, 2);
    assert!(partly.notes[0].starts_with("Step 3 of 4 could not be done again"), "{:?}", partly.notes);
    // a set that is gone: said plainly
    std::fs::rename(&s.other, s.dir.join("Moved.KST")).unwrap();
    assert!(open_work(&file).err().unwrap().contains("The work needs the set"));
    assert!(open_work(&s.dir.join("nothing.pa5xwork")).is_err());

    // work on a new set carries no source path
    let empty = s.dir.join("scratch").join("New Set.KST");
    pa5x_engine::create_empty_set(&empty).unwrap();
    let mut fresh = open(&empty);
    fresh.apply(&Command::NewBank { category: Category::Styles, name: "Mine".into() }).unwrap();
    let file = s.dir.join("new.pa5xwork");
    save_work(&fresh, &file, true).unwrap();
    assert!(!std::fs::read_to_string(&file).unwrap().contains("scratch"), "the scratch folder is not what the work is on");
    let back = open_work(&file).unwrap();
    assert!(back.new && back.notes.is_empty());
    assert_eq!(banks(&back.workspace), [("Mine".to_string(), 0)]);
    let _ = std::fs::remove_dir_all(back.workspace.source.root.parent().unwrap());
    let _ = std::fs::remove_dir_all(&s.dir);
}

// ---------------------------------------------------------------- MG content (encrypted) and PCM address clashes

/// Bytes that look like an encrypted payload: no structure the app could read.
fn noise(n: usize, seed: u8) -> Vec<u8> {
    let mut x = seed as u32 | 0x5A00;
    (0..n).map(|_| { x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345); (x >> 16) as u8 }).collect()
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

/// A set as an MG keyboard has it: an encrypted sound (USER03 #5) whose encrypted audio is in
/// RAM01.PCM, a plain sound (USER03 #6), a plain style that plays the encrypted sound, and an
/// encrypted style file.
fn mg_set(dir: &Path) -> PathBuf {
    let set = dir.join("MG.KST");
    for folder in ["CHORDSEQUENCE", "GUITARPRESET", "KEYBOARDSET", "MATRIXPRESET", "MAXXAUDIOPRESET", "MIDIPRESET", "MULTISMP", "PAD", "PCM", "QTPRESET", "SETTINGS", "SONGBOOK", "SOUND", "STYLE/MG", "VOICEPRESET"] {
        std::fs::create_dir_all(set.join(folder)).unwrap();
    }
    Samples { stamp: "Z105A LEB v10.4.2", samples: &[(11, 4000)], multisamples: &[(11, &[0])], drums: &[], per_file: 170 }.write(&set);
    rewrite_korf(&set.join("PCM/RAM01.PCM"), |f| {
        let e = &mut f.entries[0];
        e.chunk_id = [0x12, 0x02, 0x00, 0x50];
        e.payload = Cow::Owned(noise(4000, 1));
    });
    let mut bank = KorfFile::parse(&sound_bank(0x0C, &[(6, "Plain Pad", &[])])).unwrap().into_owned();
    bank.entries.insert(0, Entry {
        fields: vec![name_field("MG Oud"), Field { tag: tag::ADDRESS, data: vec![4, 0x0C, 5] }, Field { tag: tag::FORMAT, data: vec![5, 0] }, Field { tag: 3, data: vec![0, 3, 0, 2, 0, 1] }],
        stored_check: [0; 4],
        chunk_id: [0x10, 0x05, 0x00, 0x78],
        payload: Cow::Owned(noise(600, 2)),
    });
    std::fs::write(set.join("SOUND/USER03.PCG"), bank.build().unwrap()).unwrap();
    std::fs::write(set.join("STYLE/MG/Saidi.stg"), style(2, 5, 9)).unwrap();
    std::fs::write(set.join("STYLE/MG/Locked.stg"), noise(900, 3)).unwrap();
    set
}

const MG_OUD: &str = "sound:USER03/5";
const PLAIN_PAD: &str = "sound:USER03/6";
const SAIDI: &str = "file:STYLE/MG/Saidi.stg";
const LOCKED: &str = "file:STYLE/MG/Locked.stg";

#[test]
fn mg_content_is_kept_exactly_and_normal_content_goes_around_it() {
    let s = sets("mg", false);
    let mg = mg_set(&s.dir);
    let mut ws = open(&mg);

    // it reads as a normal set with encrypted parts, not as a damaged one
    let kinds: Vec<&str> = ws.current.problems.iter().map(|p| p.kind).collect();
    assert!(!kinds.contains(&"sound-data") && !kinds.contains(&"pcm-header") && !kinds.contains(&"foreign-build"), "{kinds:?}");
    assert_eq!(kinds.iter().filter(|k| **k == "encrypted").count(), 1);
    assert!(ws.current.memory.sample_bytes > 0, "encrypted audio counts in memory");
    let status = |ws: &Workspace, c: Category, id: &str| ws.current.list(c, None).into_iter().find(|r| r.id == id).unwrap().status;
    assert_eq!(status(&ws, Category::Sounds, MG_OUD), "locked");
    assert_eq!(status(&ws, Category::Styles, LOCKED), "locked");
    assert_eq!(uses(&ws, "MG", "Saidi").first().map(String::as_str), Some("USER03 #5 MG Oud"), "a plain style that plays it still shows the link");
    assert!(ws.current.list(Category::Multisamples, None).iter().all(|r| r.status != "unused"), "nothing on the sample side is called unused");

    // encrypted items can't be touched
    let refused = |ws: &mut Workspace, cmd: Command| ws.apply(&cmd).unwrap_err();
    assert!(refused(&mut ws, Command::PlaceSounds { items: vec![MG_OUD.into()], bank: "USER04".into(), slot: 0, copy: false }).contains("encrypted MG content"));
    assert!(refused(&mut ws, Command::PlaceSounds { items: vec![MG_OUD.into()], bank: "USER04".into(), slot: 0, copy: true }).contains("encrypted MG content"));
    assert!(refused(&mut ws, Command::PlaceSounds { items: vec![PLAIN_PAD.into()], bank: "USER03".into(), slot: 5, copy: false }).contains("encrypted MG content"), "a swap would move it");
    assert!(refused(&mut ws, Command::SwapSounds { a: PLAIN_PAD.into(), b: MG_OUD.into() }).contains("encrypted MG content"));
    assert!(refused(&mut ws, delete(&[MG_OUD], false)).contains("encrypted MG content"));
    assert!(refused(&mut ws, Command::Rename { item: LOCKED.into(), name: "X".into() }).contains("encrypted MG content"));
    assert!(refused(&mut ws, delete(&[LOCKED], false)).contains("encrypted MG content"));
    assert!(refused(&mut ws, move_items(&[LOCKED], "STYLE/MG", Some(0))).contains("encrypted MG content"));
    assert!(refused(&mut ws, Command::RenameBank { bank: "STYLE/MG".into(), name: "Other".into() }).contains("keeps its name"));
    assert!(refused(&mut ws, Command::Cleanup { unlinked: true, unassigned: false }).contains("sample cleanup is off"));
    assert!(!ws.is_dirty());

    // normal content is organised and added around it
    ws.apply(&Command::PlaceSounds { items: vec![PLAIN_PAD.into()], bank: "USER03".into(), slot: 7, copy: false }).unwrap();
    ws.apply(&Command::Rename { item: SAIDI.into(), name: "Saidi 2".into() }).unwrap();
    ws.apply(&Command::NumberBank { bank: "STYLE/MG".into(), numbering: Some(pa5x_engine::edit::Numbering { width: 2, separator: pa5x_engine::edit::Separator::Dash }) }).unwrap();
    assert!(names(&ws, "MG").contains(&"Locked".to_string()), "numbering leaves the encrypted file's name alone: {:?}", names(&ws, "MG"));
    let other = Arc::clone(&open(&s.other).source);
    let n = ws.add_donor(other).unwrap();
    ws.apply(&Command::Import { set: n, items: vec![BALLAD.into()], bank: "STYLE/MG".into(), index: None, slot: None }).unwrap();
    let p = plan(&ws);
    assert!(p.errors.is_empty(), "{:?}", p.errors);
    let out = s.dir.join("Out.KST");
    save_as(&ws, &out, &SaveOptions::default()).expect("written and verified");

    // every encrypted byte is where it was
    assert_eq!(read(&out, "PCM/RAM01.PCM"), read(&mg, "PCM/RAM01.PCM"));
    assert_eq!(read(&out, "STYLE/MG/Locked.stg"), read(&mg, "STYLE/MG/Locked.stg"));
    let (was, now) = (read(&mg, "SOUND/USER03.PCG"), read(&out, "SOUND/USER03.PCG"));
    let entry = |b: &[u8]| { let f = KorfFile::parse(b).unwrap().into_owned(); f.entries.into_iter().find(|e| e.name() == "MG Oud").unwrap() };
    assert_eq!(entry(&was), entry(&now), "the encrypted sound's entry is unchanged: fields, check value and data");
    let (old, new) = (kmp_of(&mg), kmp_of(&out));
    assert_eq!((&new.samples[..1], &new.zones[..1], &new.multisamples[..1]), (&old.samples[..], &old.zones[..], &old.multisamples[..]), "its sample records too");
    // the audio that came in keeps its own build stamp: an MG set's stamp says nothing about the keyboard
    let pcm = read(&out, "PCM/RAM02.PCM");
    for e in &KorfFile::parse(&pcm).unwrap().entries {
        assert_eq!(e.field(tag::HISTORY).unwrap(), b"Z105A STD v1.4.3");
    }
    let written = open(&out);
    assert!(written.source.problems.iter().all(|p| p.severity != pa5x_engine::problems::Severity::Error), "{:?}", written.source.problems.iter().map(|p| &p.message).collect::<Vec<_>>());

    // the normal content can go again with its samples; MG records and audio are never removed
    let mut again = written;
    let ballad = again.current.list(Category::Styles, None).into_iter().find(|r| r.name.contains("Ballad")).unwrap().id;
    let before = kmp_of(&out);
    assert!(before.samples.len() > 1 && before.multisamples.len() > 1, "the import brought samples");
    again.apply(&delete(&[&ballad], true)).unwrap();
    assert!(again.apply(&Command::Cleanup { unlinked: true, unassigned: false }).unwrap_err().contains("sample cleanup is off"), "cleanup stays off");
    let out2 = s.dir.join("Out2.KST");
    save_as(&again, &out2, &SaveOptions::default()).expect("written and verified");
    let after = kmp_of(&out2);
    assert_eq!((&after.samples[..], &after.zones[..], &after.multisamples[..]), (&old.samples[..], &old.zones[..], &old.multisamples[..]), "exactly the MG records are left");
    assert_eq!(read(&out2, "PCM/RAM01.PCM"), read(&mg, "PCM/RAM01.PCM"), "MG audio untouched");
    assert!(!exists(&out2, "PCM/RAM02.PCM") || KorfFile::parse(&read(&out2, "PCM/RAM02.PCM")).unwrap().entries.is_empty(), "the added audio is gone");
    assert_eq!(entry(&read(&out2, "SOUND/USER03.PCG")), entry(&was), "the MG sound is unchanged");

    // a plain sound that plays MG samples is deleted, but those samples stay
    let ms_id = old.ms_id(0);
    rewrite_korf(&mg.join("SOUND/USER03.PCG"), |f| {
        let pad = f.entries.iter_mut().find(|e| e.name() == "Plain Pad").unwrap();
        pad.payload = Cow::Owned([&b"data of Plain Pad "[..], &ms_id].concat());
    });
    let mut third = open(&mg);
    assert!(!third.current.sounds.iter().find(|x| x.scan.name == "Plain Pad").unwrap().scan.multisamples.is_empty(), "it plays the MG multisample");
    third.apply(&delete(&[PLAIN_PAD], true)).unwrap();
    let out3 = s.dir.join("Out3.KST");
    save_as(&third, &out3, &SaveOptions::default()).expect("written and verified");
    assert_eq!(read(&out3, "MULTISMP/RAM.KMP"), read(&mg, "MULTISMP/RAM.KMP"));

    // the other way: encrypted content stays in its own set
    let mut mine = open(&s.mine);
    let n = mine.add_donor(Arc::clone(&open(&mg).source)).unwrap();
    let copy = |items: &[&str], bank: &str| Command::Import { set: n, items: items.iter().map(|x| x.to_string()).collect(), bank: bank.into(), index: None, slot: None };
    assert!(mine.apply(&copy(&[MG_OUD], "USER05")).unwrap_err().contains("can only be used in its own set"));
    assert!(mine.apply(&copy(&[SAIDI], "STYLE/Bank B")).unwrap_err().contains("plays encrypted MG sound"));
    assert!(mine.apply(&copy(&[LOCKED], "STYLE/Bank B")).unwrap_err().contains("encrypted MG content"));
    mine.apply(&copy(&[PLAIN_PAD], "USER05")).unwrap();
    let _ = std::fs::remove_dir_all(&s.dir);
}

#[test]
fn a_set_with_clashing_or_dangling_pcm_addresses_can_still_be_added_to() {
    // two sample records claim one PCM slot (seen in a real set)
    let s = sets("clash", true);
    Samples { stamp: "Z105A ORT v1.4.3", samples: &[(1, 400), (5, 300)], multisamples: &[(9, &[0, 1])], drums: &[], per_file: 170 }.write(&s.mine);
    rewrite_kmp(&s.mine, |k| (k.samples[1][115], k.samples[1][116]) = (0, 0));
    let mut ws = pair(&s);
    assert!(ws.current.problems.iter().any(|p| p.kind == "kmp" && p.message.contains("Correct sample addresses")));
    ws.apply(&import(&[BALLAD], "STYLE/Bank B")).unwrap();
    let out = s.dir.join("Out.KST");
    save_as(&ws, &out, &SaveOptions::default()).expect("adding to it works; the clash is no worse");
    // and the repair removes the clash
    ws.apply(&Command::Repair { check_values: false, sample_addresses: true }).unwrap();
    let out2 = s.dir.join("Out2.KST");
    save_as(&ws, &out2, &SaveOptions::default()).unwrap();
    assert!(kmp_of(&out2).address_clashes().is_empty());
    assert!(open(&out2).source.problems.iter().all(|p| p.kind != "kmp"));
    let _ = std::fs::remove_dir_all(&s.dir);

    // a record names a PCM file that is not there: new audio must not go into a file of that number
    let s = sets("dangling", true);
    Samples { stamp: "Z105A ORT v1.4.3", samples: &[(1, 400), (5, 300)], multisamples: &[(9, &[0, 1])], drums: &[], per_file: 170 }.write(&s.mine);
    rewrite_kmp(&s.mine, |k| (k.samples[1][115], k.samples[1][116]) = (1, 0)); // RAM02 slot 0, which does not exist
    let mut ws = pair(&s);
    ws.apply(&import(&[BALLAD], "STYLE/Bank B")).unwrap();
    let out = s.dir.join("Out.KST");
    save_as(&ws, &out, &SaveOptions::default()).expect("written and verified");
    assert!(!exists(&out, "PCM/RAM02.PCM") && exists(&out, "PCM/RAM03.PCM"), "the new audio skips the number a record already names");
    let _ = std::fs::remove_dir_all(&s.dir);
}

/// Real MG sets, when `PA5X_TEST_SET_MG` names some (separated by `;`): they open without false errors and something can be
/// added to them without changing a single encrypted byte.
#[test]
fn real_mg_sets_open_and_take_normal_content() {
    let Ok(sets) = std::env::var("PA5X_TEST_SET_MG") else {
        eprintln!("skipped: PA5X_TEST_SET_MG is not set");
        return;
    };
    let Some(donor) = real_set() else { return };
    for path in sets.split(';').map(PathBuf::from).filter(|p| p.join("MULTISMP/RAM.KMP").is_file()) {
        let (index, _) = open_set(&path, &OpenOptions::default()).unwrap();
        assert!(index.problems.iter().all(|p| p.kind != "sound-data" && p.kind != "pcm-header"), "{}", path.display());
        let mut ws = Workspace::new(index);
        let encrypted_files: Vec<String> = ws.source.pcm_files.iter().filter(|p| p.scan.entries.iter().any(|e| e.encrypted)).map(|p| ws.source.files[p.file].rel.clone()).collect();
        let (backup, _) = open_set(&donor, &OpenOptions::default()).unwrap();
        let n = ws.add_donor(Arc::new(backup)).unwrap();
        ws.apply(&Command::NewBank { category: Category::Styles, name: "Added".into() }).unwrap();
        ws.apply(&Command::Import { set: n, items: vec!["file:STYLE/Factory 2025/001 Hip hop.stg".into()], bank: "STYLE/Added".into(), index: None, slot: None }).unwrap();
        let p = plan(&ws);
        assert!(p.errors.is_empty(), "{}: {:?}", path.display(), p.errors);
        let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("mg-real-{}", path.file_name().unwrap().len()));
        let _ = std::fs::remove_dir_all(&out);
        let report = save_as(&ws, &out, &SaveOptions::default()).expect("written and verified");
        eprintln!("{}: {} files, {:.0} MB, {:.1} s", path.display(), report.files_copied + report.files_rewritten, report.bytes as f64 / 1_048_576.0, (report.write_ms + report.verify_ms) / 1000.0);
        for rel in &encrypted_files {
            assert_eq!(std::fs::read(out.join(rel)).unwrap(), std::fs::read(path.join(rel)).unwrap(), "{rel} must be copied byte for byte");
        }
        // and the added style goes again with what only it brought
        let mut again = open(&out);
        let kmp_before = kmp_of(&path);
        again.apply(&delete(&["file:STYLE/Added/001 Hip hop.stg"], true)).unwrap();
        let out2 = out.with_extension("2");
        let _ = std::fs::remove_dir_all(&out2);
        save_as(&again, &out2, &SaveOptions::default()).expect("written and verified");
        let kmp_after = kmp_of(&out2);
        assert_eq!((kmp_after.samples.len(), kmp_after.multisamples.len(), kmp_after.drums.len()), (kmp_before.samples.len(), kmp_before.multisamples.len(), kmp_before.drums.len()), "{}: back to the MG records", path.display());
        for rel in &encrypted_files {
            assert_eq!(std::fs::read(out2.join(rel)).unwrap(), std::fs::read(path.join(rel)).unwrap(), "{rel} must still be byte for byte");
        }
        let _ = std::fs::remove_dir_all(&out2);
        let _ = std::fs::remove_dir_all(&out);
    }
}

// ---------------------------------------------------------------- the older sample-map format

/// A set in the older Pa5X format (sample map format 5, 66-byte audio headers, a sound bank with
/// the fixed 24-byte directory). It opens fully; its styles and sounds can be organised; nothing
/// may change its sample tables.
#[test]
fn real_older_format_set_opens_and_can_be_organised() {
    let path = PathBuf::from(std::env::var_os("PA5X_TEST_SET_OLD").unwrap_or_default());
    if !path.join("MULTISMP/ram.kmp").is_file() {
        eprintln!("skipped: no older-format set (PA5X_TEST_SET_OLD)");
        return;
    }
    let (index, _) = open_set(&path, &OpenOptions::default()).unwrap();
    assert!(index.kmp.older_format);
    assert!(index.unreadable.is_empty(), "{:?}", index.unreadable);
    assert_eq!((index.kmp.samples.len(), index.kmp.multisamples.len(), index.kmp.drum_samples.len()), (15417, 433, 4378));
    assert!(index.problems.iter().any(|p| p.kind == "older-format"));
    assert!(index.problems.iter().all(|p| p.kind != "kmp" && p.kind != "pcm-header" && p.kind != "sound-data"), "{:?}", index.problems.iter().filter(|p| p.kind == "kmp" || p.kind == "pcm-header").collect::<Vec<_>>());
    let sounds_with_ms = index.sounds.iter().filter(|s| !s.scan.multisamples.is_empty() || !s.scan.drum_samples.is_empty()).count();
    assert!(sounds_with_ms > 450, "sounds find their multisamples and drum samples: {sounds_with_ms}");

    let mut ws = Workspace::new(index);
    let older = |e: Result<pa5x_engine::edit::Preview, String>| assert!(e.as_ref().is_err_and(|m| m.contains("older Pa5X format")), "{:?}", e.map(|p| p.label));
    older(ws.apply(&Command::Cleanup { unlinked: true, unassigned: true }));
    if let Some(donor) = real_set() {
        let (backup, _) = open_set(&donor, &OpenOptions::default()).unwrap();
        let n = ws.add_donor(Arc::new(backup)).unwrap();
        older(ws.apply(&Command::Import { set: n, items: vec!["sound:USER03/12".into()], bank: "USER02".into(), index: None, slot: None }));
    }

    // the drum kit in the fixed-directory bank moves; the bank is written in its own layout
    ws.apply(&Command::PlaceSounds { items: vec!["sound:USERDK02/0".into()], bank: "USERDK02".into(), slot: 5, copy: false }).unwrap();
    let p = plan(&ws);
    assert!(p.errors.is_empty(), "{:?}", p.errors);
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("older-format-real");
    let _ = std::fs::remove_dir_all(&out);
    save_as(&ws, &out, &SaveOptions::default()).expect("written and verified");
    let bank = std::fs::read(out.join("SOUND/userdk02.pcg")).unwrap();
    let kf = KorfFile::parse(&bank).unwrap();
    assert!(kf.fixed_directory());
    assert_eq!((kf.entries[0].name(), kf.entries[0].slot()), ("Bos".into(), Some(5)));
    for rel in ["MULTISMP/ram.kmp", "PCM/ram01.pcm", "SOUND/user01.pcg"] {
        assert_eq!(std::fs::read(out.join(rel)).unwrap(), std::fs::read(path.join(rel)).unwrap(), "{rel} is copied byte for byte");
    }
    let _ = std::fs::remove_dir_all(&out);
}

/// A set that merges MG content with normal content in the same PCM files (231 files, each with
/// both). Normal styles can be deleted with what only they used; every encrypted entry stays.
#[test]
fn real_merged_mg_set_lets_normal_content_go_with_its_samples() {
    let path = PathBuf::from(std::env::var_os("PA5X_TEST_SET_MERGED").unwrap_or_default());
    if !path.join("MULTISMP/RAM.KMP").is_file() {
        eprintln!("skipped: no merged MG set (PA5X_TEST_SET_MERGED)");
        return;
    }
    let mut ws = open(&path);
    assert!(ws.current.problems.iter().all(|p| p.severity != pa5x_engine::problems::Severity::Error), "{:?}", ws.current.problems.iter().filter(|p| p.severity == pa5x_engine::problems::Severity::Error).map(|p| &p.message).collect::<Vec<_>>());
    // the first plain style or sound whose deletion takes samples with it
    let mut candidates: Vec<String> = ws.current.list(Category::Styles, None).into_iter().filter(|r| r.status != "locked").map(|r| r.id).take(40).collect();
    candidates.extend(ws.current.list(Category::Sounds, None).into_iter().filter(|r| r.status != "locked").map(|r| r.id).take(300));
    let mut chosen = None;
    // styles here mostly play MG sounds or sounds other styles share, so sounds are tried too
    for id in candidates {
        if let Ok(p) = ws.preview(&delete(&[&id], true)) {
            if p.changes.iter().any(|c| c.kind == "cleanup" && c.text.starts_with("Removed") && !c.text.contains(" 0 sample(s)")) {
                chosen = Some(id);
                break;
            }
        }
    }
    let chosen = chosen.expect("some plain style takes samples with it");
    eprintln!("deleting {chosen}");
    ws.apply(&delete(&[&chosen], true)).unwrap();
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("merged-mg-real");
    let _ = std::fs::remove_dir_all(&out);
    let report = save_as(&ws, &out, &SaveOptions::default()).expect("written and verified");
    eprintln!("{} files, {:.0} MB, {:.1} s", report.files_copied + report.files_rewritten, report.bytes as f64 / 1_048_576.0, (report.write_ms + report.verify_ms) / 1000.0);

    // every encrypted entry of every PCM file and sound bank is still there, unchanged
    let encrypted = |root: &Path| -> std::collections::HashSet<(Vec<u8>, [u8; 4], Vec<u8>)> {
        let mut all = std::collections::HashSet::new();
        for dir in ["PCM", "SOUND"] {
            for f in std::fs::read_dir(root.join(dir)).unwrap() {
                let bytes = std::fs::read(f.unwrap().path()).unwrap();
                for e in KorfFile::parse(&bytes).unwrap().entries.iter().filter(|e| e.encrypted()) {
                    let fields: Vec<u8> = e.fields.iter().flat_map(|f| [&f.tag.to_be_bytes()[..], &f.data].concat()).collect();
                    all.insert((fields, e.stored_check, [&e.chunk_id[..], &e.payload].concat()));
                }
            }
        }
        all
    };
    let (was, now) = (encrypted(&path), encrypted(&out));
    assert_eq!(was.len(), 21343 + 739);
    assert!(was == now, "{} encrypted entries changed or went missing", was.symmetric_difference(&now).count());
    let (old, new) = (kmp_of(&path), kmp_of(&out));
    assert!(new.samples.len() < old.samples.len(), "samples were removed");
    let kept: std::collections::HashSet<[u8; 8]> = (0..new.multisamples.len()).map(|j| new.ms_id(j)).collect();
    let enc_ids: std::collections::HashSet<[u8; 8]> = ws.source.pcm_files.iter().flat_map(|f| &f.scan.entries).filter(|e| e.encrypted).filter_map(|e| e.sample_id).collect();
    for j in 0..old.multisamples.len() {
        let mg = old.ms_zone_range(j).filter_map(|z| old.zone_sample(z)).any(|s| enc_ids.contains(&old.sample_pcm_id(s as usize)));
        assert!(!mg || kept.contains(&old.ms_id(j)), "MG multisample {} was removed", String::from_utf8_lossy(old.ms_name(j)));
    }
    let _ = std::fs::remove_dir_all(&out);
}

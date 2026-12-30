//! The organiser, end to end on a small set built here: every command's do / undo / validate,
//! and Save As New Set (minimal rewrites, atomic write, source untouched, result verified).
//! `real_set_*` tests at the end repeat the important ones on the keyboard backup when present.

use pa5x_engine::edit::{Command, Numbering, Separator, Workspace};
use pa5x_engine::view::Category;
use pa5x_engine::write::{plan, save_as, SaveOptions};
use pa5x_engine::{open_set, NodeRef, OpenOptions};
use pa5x_format::korf::{tag, Entry, Field, KorfFile};
use pa5x_format::tree::Node;
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------- a small set on disk

fn leaf(name: &str, data: &[u8]) -> Node<'static> {
    Node::Leaf { name: name.into(), data: Cow::Owned(data.to_vec()) }
}
fn branch(name: &str, children: Vec<Node<'static>>) -> Node<'static> {
    Node::Branch { name: name.into(), children }
}
/// A clip selecting `program` of bank `msb`/`lsb`, with one note if `note`.
fn clip(msb: u8, lsb: u8, program: u8, note: bool) -> Vec<u8> {
    let mut t = vec![0, 0xB0, 0, msb, 0, 0xB0, 32, lsb, 0, 0xC0, program];
    if note {
        t.extend_from_slice(&[0, 0x90, 60, 100, 10, 0x80, 60, 0]);
    }
    t.extend_from_slice(&[0, 0xFF, 0x2F, 0]);
    let mut out = b"MThd\0\0\0\x06\0\0\0\x01\x01\x80MTrk".to_vec();
    out.extend_from_slice(&(t.len() as u32).to_be_bytes());
    out.extend_from_slice(&t);
    out
}
/// A style whose Bass track plays USER01 `bass` and whose Drum track plays USERDK01 `kit`.
fn style(bass: u8, kit: u8) -> Vec<u8> {
    let track = |name: &str, c: Vec<u8>| branch(name, vec![leaf("Main.mid", &c)]);
    Node::Root {
        version: 0x100,
        children: vec![branch(
            "Main.ssn",
            vec![branch(
                "SongStyle1.scn",
                vec![branch("S.stc", vec![branch("Main.ssn", vec![branch("Var1.scn", vec![track("Bass.pdc", clip(121, 64, bass, true)), track("Drum.pdc", clip(120, 64, kit, true))])])])],
            )],
        )],
    }
    .build()
    .unwrap()
}
/// A flat keyboard set: Upper1 plays USER01 `a`, Upper2 plays USER01 `b`.
fn keyboard_set(a: u8, b: u8) -> Vec<u8> {
    Node::Root {
        version: 0x100,
        children: vec![
            leaf("Upper1.mid", &clip(121, 64, a, false)),
            leaf("Upper2.mid", &clip(121, 64, b, false)),
            leaf("ClipDescription.xml", br#"<CLIP><RESOURCE track1="Upper1.mid" track2="Upper2.mid"/><PARAMS><Track1Params mute="0"/><Track2Params mute="0"/></PARAMS></CLIP>"#),
        ],
    }
    .build()
    .unwrap()
}
fn sound_bank(code: u8, sounds: &[(u8, &str)]) -> Vec<u8> {
    let entries = sounds
        .iter()
        .map(|&(slot, name)| {
            let mut n = name.as_bytes().to_vec();
            n.resize(28, 0);
            Entry {
                fields: vec![
                    Field { tag: tag::NAME, data: n },
                    Field { tag: tag::ADDRESS, data: vec![4, code, slot] },
                    Field { tag: tag::FORMAT, data: vec![8, 0] },
                    Field { tag: tag::HISTORY, data: b"Z105A ORT v1.4.3".to_vec() },
                ],
                stored_check: [0; 4],
                chunk_id: [0x10, 0x08, 0x00, 0x18],
                payload: Cow::Owned(format!("data of {name}").into_bytes()),
            }
        })
        .collect();
    KorfFile { header_id: [2, 0, 0, 0x18], header_payload: b"\x0b\0\0\0\0\0\0KORF\0".to_vec(), dir_chunk_id: [5, 1, 0, 0x18], entries, kbeg_present: true }.build().unwrap()
}

struct Fixture {
    dir: PathBuf,
    set: PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("organiser-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        let set = dir.join("Source.KST");
        let put = |rel: &str, bytes: &[u8]| {
            let p = set.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, bytes).unwrap();
        };
        put("SOUND/USER01.PCG", &sound_bank(0x09, &[(0, "Piano"), (1, "Strings"), (5, "Brass")]));
        put("SOUND/USERDK01.PCG", &sound_bank(0x0B, &[(2, "Kit A"), (3, "Kit B")]));
        put("STYLE/Bank A/024 Alpha.stg", &style(0, 2));
        put("STYLE/Bank A/002 Beta.stg", &style(1, 2));
        put("STYLE/Bank A/Gamma 6%2F8.stg", &style(5, 3));
        put("STYLE/Bank A/metadir.json", b"{\n  \"files\":\n  [\n    { \"file\":\"024 Alpha.stg\", \"icon\":\"sknIcoStyle_Dance3\" },\n    { \"file\":\"002 Beta.stg\" }\n  ]\n}\n");
        put("STYLE/Bank B/Beta.stg", &style(9, 2)); // selects the empty slot USER01 #9
        put("STYLE/Bank B/Delta.stg", &style(0, 2));
        put("STYLE/metadir.json", b"{\n  \"subdirs\":\n  [\n    { \"dir\":\"Bank A\" },\n    { \"dir\":\"Bank B\" }\n  ]\n}\n");
        put("KEYBOARDSET/Leads/Lead 1.ksc", &keyboard_set(1, 5));
        put("PAD/User01/Hit.pdc", &Node::Root { version: 0x100, children: vec![leaf("Main.mid", &clip(120, 64, 3, true))] }.build().unwrap());
        put("MIDIPRESET/other.bin", b"not a set file, copied as it is");
        for folder in ["PCM", "MULTISMP", "SETTINGS"] {
            std::fs::create_dir_all(set.join(folder)).unwrap();
        }
        Fixture { dir, set }
    }

    fn open(&self) -> Workspace {
        let (index, _) = open_set(&self.set, &OpenOptions { use_cache: false, cache_dir: None }).expect("open the fixture set");
        Workspace::new(index)
    }
}

fn files(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn go(dir: &Path, root: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                go(&p, root, out);
            } else {
                out.insert(p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"), std::fs::read(&p).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    go(root, root, &mut out);
    out
}

/// Names of a style bank in display order.
fn bank(ws: &Workspace, name: &str) -> Vec<String> {
    ws.current.list(Category::Styles, Some(name)).into_iter().map(|r| r.name).collect()
}
/// Slot → name of a sound bank.
fn slots(ws: &Workspace, category: Category, name: &str) -> Vec<(u32, String)> {
    ws.current.list(category, Some(name)).into_iter().map(|r| (r.pos.unwrap(), r.name)).collect()
}
/// The sounds a file selects, as link labels, sorted.
fn uses(ws: &Workspace, id: &str) -> Vec<String> {
    let item = ws.current.parse_id(id).unwrap_or_else(|| panic!("no item {id}"));
    let mut labels: Vec<String> = ws.current.uses_links(item).into_iter().map(|l| l.label).collect();
    labels.sort();
    labels
}
fn rename(item: &str, name: &str) -> Command {
    Command::Rename { item: item.into(), name: name.into() }
}
fn place(items: &[&str], bank: &str, slot: u8, copy: bool) -> Command {
    Command::PlaceSounds { items: items.iter().map(|s| s.to_string()).collect(), bank: bank.into(), slot, copy }
}
fn move_items(items: &[&str], bank: &str, index: Option<usize>) -> Command {
    Command::MoveItems { items: items.iter().map(|s| s.to_string()).collect(), bank: bank.into(), index }
}

const ALPHA: &str = "file:STYLE/Bank A/024 Alpha.stg";
const BETA: &str = "file:STYLE/Bank A/002 Beta.stg";
const GAMMA: &str = "file:STYLE/Bank A/Gamma 6%2F8.stg";
const DELTA: &str = "file:STYLE/Bank B/Delta.stg";
const LEAD: &str = "file:KEYBOARDSET/Leads/Lead 1.ksc";

// ---------------------------------------------------------------- commands

#[test]
fn the_fixture_reads_as_expected() {
    let ws = Fixture::new("reads").open();
    assert_eq!(bank(&ws, "Bank A"), ["024 Alpha", "002 Beta", "Gamma 6/8"], "metadir order, then unlisted files");
    assert_eq!(bank(&ws, "Bank B"), ["Beta", "Delta"], "no metadir: alphabetical");
    assert_eq!(slots(&ws, Category::Sounds, "USER01"), [(0, "Piano".to_string()), (1, "Strings".to_string()), (5, "Brass".to_string())]);
    assert_eq!(uses(&ws, ALPHA), ["USER01 #0 Piano", "USERDK01 #2 Kit A"]);
    assert_eq!(uses(&ws, LEAD), ["USER01 #1 Strings", "USER01 #5 Brass"]);
    assert!(!ws.is_dirty() && ws.changes().is_empty());
}

#[test]
fn rename_do_undo_validate() {
    let mut ws = Fixture::new("rename").open();
    // validate: nothing changes on a refused command
    for (item, name, why) in [
        (ALPHA, "", "empty"),
        (ALPHA, "002 Beta", "taken"),
        (ALPHA, "002 BETA", "taken, FAT is case-insensitive"),
        (ALPHA, " padded", "leading space"),
        (ALPHA, &"x".repeat(41), "too long"),
        ("file:STYLE/Bank A/Nope.stg", "X", "no such item"),
        ("sound:USER01/0", "X", "not a file"),
    ] {
        assert!(ws.preview(&rename(item, name)).is_err(), "{why}");
        assert!(ws.apply(&rename(item, name)).is_err(), "{why}");
    }
    assert!(!ws.is_dirty());

    // preview says what would happen and does nothing
    let p = ws.preview(&rename(ALPHA, "Alpha: new*")).unwrap();
    assert_eq!(p.label, "Rename \"024 Alpha\" to \"Alpha: new*\"");
    assert_eq!(p.changes.len(), 1);
    assert_eq!(p.changes[0].kind, "rename");
    assert!(!ws.is_dirty());

    ws.apply(&rename(ALPHA, "Alpha: new*")).unwrap();
    assert_eq!(bank(&ws, "Bank A"), ["Alpha: new*", "002 Beta", "Gamma 6/8"], "same position, new name");
    let item = ws.current.parse_id(ALPHA).expect("the ID survives the rename");
    let NodeRef::File(t) = item else { panic!() };
    assert_eq!(ws.current.tree_rel(t), "STYLE/Bank A/Alpha%3A new%2A.stg", "characters FAT cannot hold are escaped");
    assert_eq!(uses(&ws, ALPHA), ["USER01 #0 Piano", "USERDK01 #2 Kit A"]);
    assert!(ws.apply(&rename(ALPHA, "Alpha: new*")).is_err(), "a command that changes nothing is refused");

    assert_eq!(ws.history().undo.as_deref(), Some("Rename \"024 Alpha\" to \"Alpha: new*\""));
    ws.undo().unwrap();
    assert_eq!(bank(&ws, "Bank A"), ["024 Alpha", "002 Beta", "Gamma 6/8"]);
    assert!(!ws.is_dirty() && ws.undo().is_none());
    ws.redo().unwrap();
    assert_eq!(bank(&ws, "Bank A")[0], "Alpha: new*");
    assert!(ws.redo().is_none());
}

#[test]
fn reorder_and_move_do_undo_validate() {
    let mut ws = Fixture::new("move").open();
    // reorder inside a bank: Gamma to the top; the position counts items as shown
    ws.apply(&move_items(&[GAMMA], "STYLE/Bank A", Some(0))).unwrap();
    assert_eq!(bank(&ws, "Bank A"), ["Gamma 6/8", "024 Alpha", "002 Beta"]);
    // moving an item down: dropping Gamma on position 2 puts it before what is shown there
    ws.apply(&move_items(&[GAMMA], "STYLE/Bank A", Some(2))).unwrap();
    assert_eq!(bank(&ws, "Bank A"), ["024 Alpha", "Gamma 6/8", "002 Beta"]);
    ws.apply(&move_items(&[ALPHA, GAMMA], "STYLE/Bank A", None)).unwrap();
    assert_eq!(bank(&ws, "Bank A"), ["002 Beta", "024 Alpha", "Gamma 6/8"]);

    // move to another bank; a taken name becomes Name(1), as on the keyboard
    ws.apply(&rename(BETA, "Beta")).unwrap();
    ws.apply(&move_items(&[BETA, ALPHA], "STYLE/Bank B", Some(1))).unwrap();
    assert_eq!(bank(&ws, "Bank A"), ["Gamma 6/8"]);
    assert_eq!(bank(&ws, "Bank B"), ["Beta", "Beta(1)", "024 Alpha", "Delta"]);
    assert_eq!(uses(&ws, BETA), ["USER01 #1 Strings", "USERDK01 #2 Kit A"], "the moved style is the same style");

    // validate
    assert!(ws.apply(&move_items(&[LEAD], "STYLE/Bank B", None)).is_err(), "a keyboard set cannot go into a style bank");
    assert!(ws.apply(&move_items(&[ALPHA], "STYLE/Nowhere", None)).is_err(), "unknown bank");
    assert!(ws.apply(&move_items(&[], "STYLE/Bank B", None)).is_err(), "nothing to move");
    assert!(ws.apply(&move_items(&["sound:USER01/0"], "STYLE/Bank B", None)).is_err());

    for _ in 0..5 {
        ws.undo().unwrap();
    }
    assert!(!ws.is_dirty());
    assert_eq!(bank(&ws, "Bank A"), ["024 Alpha", "002 Beta", "Gamma 6/8"]);
    assert_eq!(bank(&ws, "Bank B"), ["Beta", "Delta"]);
}

#[test]
fn numbering_replaces_prefixes_and_follows_the_order() {
    let mut ws = Fixture::new("number").open();
    let three = Numbering { width: 3, separator: Separator::Space };
    let number = |bank: &str, n: Option<Numbering>| Command::NumberBank { bank: bank.into(), numbering: n };

    ws.apply(&number("STYLE/Bank A", Some(three))).unwrap();
    assert_eq!(bank(&ws, "Bank A"), ["001 Alpha", "002 Beta", "003 Gamma 6/8"], "024 is replaced, not stacked");
    // any reorder renumbers
    ws.apply(&move_items(&[GAMMA], "STYLE/Bank A", Some(0))).unwrap();
    assert_eq!(bank(&ws, "Bank A"), ["001 Gamma 6/8", "002 Alpha", "003 Beta"]);
    // an arrival is numbered in, and the bank it left is not touched
    ws.apply(&move_items(&[DELTA], "STYLE/Bank A", Some(1))).unwrap();
    assert_eq!(bank(&ws, "Bank A"), ["001 Gamma 6/8", "002 Delta", "003 Alpha", "004 Beta"]);
    assert_eq!(bank(&ws, "Bank B"), ["Beta"]);
    // renaming keeps the number
    ws.apply(&rename(ALPHA, "Omega")).unwrap();
    assert_eq!(bank(&ws, "Bank A")[2], "003 Omega");
    // another format
    ws.apply(&number("STYLE/Bank A", Some(Numbering { width: 2, separator: Separator::Dash }))).unwrap();
    assert_eq!(bank(&ws, "Bank A"), ["01- Gamma 6/8", "02- Delta", "03- Omega", "04- Beta"]);
    // remove numbers; a name that would clash gets (1)
    ws.apply(&move_items(&["file:STYLE/Bank B/Beta.stg"], "STYLE/Bank A", None)).unwrap();
    assert_eq!(bank(&ws, "Bank A")[4], "05- Beta", "the numbers keep the two Betas apart");
    ws.apply(&number("STYLE/Bank A", None)).unwrap();
    assert_eq!(bank(&ws, "Bank A"), ["Gamma 6/8", "Delta", "Omega", "Beta", "Beta(1)"]);
    assert!(ws.apply(&number("STYLE/Bank A", None)).is_err(), "nothing left to remove");

    // validate
    assert!(ws.apply(&number("STYLE/Bank A", Some(Numbering { width: 5, separator: Separator::Space }))).is_err());
    assert!(ws.apply(&number("STYLE/Nowhere", Some(three))).is_err());
    assert!(ws.apply(&number("SOUND", Some(three))).is_err());

    while ws.undo().is_some() {}
    assert_eq!(bank(&ws, "Bank A"), ["024 Alpha", "002 Beta", "Gamma 6/8"]);

    // a long name is shortened to fit the keyboard's 40 characters
    ws.apply(&rename(ALPHA, &"L".repeat(40))).unwrap();
    ws.apply(&number("STYLE/Bank A", Some(three))).unwrap();
    assert_eq!(bank(&ws, "Bank A")[0], format!("001 {}", "L".repeat(36)));
}

#[test]
fn sounds_move_copy_swap_with_repointing() {
    let mut ws = Fixture::new("sounds").open();
    let user01 = |ws: &Workspace| slots(ws, Category::Sounds, "USER01").into_iter().map(|(s, n)| format!("{s}:{n}")).collect::<Vec<_>>().join(" ");

    // move to an empty slot: every file that selected it follows
    let p = ws.preview(&place(&["sound:USER01/0"], "USER01", 7, false)).unwrap();
    assert_eq!(p.label, "Move \"Piano\" to USER01 #7");
    assert!(p.changes.iter().any(|c| c.kind == "repoint" && c.text.starts_with("2 file(s), 2 part(s)")), "{:?}", p.changes);
    ws.apply(&place(&["sound:USER01/0"], "USER01", 7, false)).unwrap();
    assert_eq!(user01(&ws), "1:Strings 5:Brass 7:Piano");
    assert_eq!(uses(&ws, ALPHA), ["USER01 #7 Piano", "USERDK01 #2 Kit A"]);
    assert_eq!(uses(&ws, DELTA), ["USER01 #7 Piano", "USERDK01 #2 Kit A"]);
    assert!(ws.current.parse_id("sound:USER01/0").is_some(), "the ID stays the sound's original place");

    // dropping on an occupied slot swaps, and both sets of references follow
    ws.apply(&place(&["sound:USER01/1"], "USER01", 5, false)).unwrap();
    assert_eq!(user01(&ws), "1:Brass 5:Strings 7:Piano");
    assert_eq!(uses(&ws, LEAD), ["USER01 #1 Brass", "USER01 #5 Strings"]);
    assert_eq!(uses(&ws, BETA), ["USER01 #5 Strings", "USERDK01 #2 Kit A"]);
    ws.apply(&Command::SwapSounds { a: "sound:USERDK01/2".into(), b: "sound:USERDK01/3".into() }).unwrap();
    assert_eq!(uses(&ws, ALPHA), ["USER01 #7 Piano", "USERDK01 #3 Kit A"]);

    // a copy goes to an empty slot only, and references stay with the original
    assert!(ws.apply(&place(&["sound:USER01/0"], "USER01", 5, true)).is_err(), "copy onto an occupied slot");
    ws.apply(&place(&["sound:USER01/0"], "USER01", 100, true)).unwrap();
    assert_eq!(user01(&ws), "1:Brass 5:Strings 7:Piano 100:Piano");
    assert_eq!(uses(&ws, ALPHA)[0], "USER01 #7 Piano");
    let copy = ws.current.list(Category::Sounds, Some("USER01")).pop().unwrap();
    assert_eq!((copy.used_by, copy.status), (0, "unused"), "nothing uses the copy");

    // several at once go to consecutive slots, which must be free
    assert!(ws.apply(&place(&["sound:USER01/1", "sound:USER01/5"], "USER01", 99, false)).is_err(), "slot 100 is taken");
    ws.apply(&place(&["sound:USER01/1", "sound:USER01/5"], "USER01", 20, false)).unwrap();
    assert_eq!(user01(&ws), "7:Piano 20:Strings 21:Brass 100:Piano");

    // validate
    assert!(ws.apply(&place(&["sound:USER01/0"], "USERDK01", 9, false)).is_err(), "a sound cannot go into a drum kit bank");
    assert!(ws.apply(&place(&["sound:USERDK01/2"], "USER01", 9, false)).is_err(), "nor a drum kit into a sound bank");
    assert!(ws.apply(&place(&["sound:USER01/0", "sound:USER01/1"], "USER01", 127, false)).is_err(), "past the last slot");
    assert!(ws.apply(&place(&["sound:USER01/0"], "USER99", 0, false)).is_err());
    assert!(ws.apply(&place(&[ALPHA], "USER01", 0, false)).is_err());
    assert!(ws.apply(&Command::SwapSounds { a: "sound:USER01/0".into(), b: "sound:USERDK01/2".into() }).is_err());
    assert!(ws.apply(&Command::SwapSounds { a: "sound:USER01/0".into(), b: "sound:USER01/0".into() }).is_err());

    // moving into another bank changes the bank select too
    ws.apply(&place(&["sound:USER01/0"], "USER02", 3, false)).unwrap();
    assert_eq!(uses(&ws, ALPHA)[0], "USER02 #3 Piano");

    while ws.undo().is_some() {}
    assert_eq!(user01(&ws), "0:Piano 1:Strings 5:Brass");
    assert_eq!(uses(&ws, ALPHA), ["USER01 #0 Piano", "USERDK01 #2 Kit A"]);
    assert!(!ws.is_dirty());
}

// ---------------------------------------------------------------- Save As New Set

#[test]
fn saving_without_changes_copies_every_file_byte_for_byte() {
    let fx = Fixture::new("identity");
    let ws = fx.open();
    let p = plan(&ws);
    assert!(p.changes.is_empty() && p.errors.is_empty() && p.files_rewritten.is_empty());
    let dest = fx.dir.join("Copy.KST");
    let report = save_as(&ws, &dest, &SaveOptions::default()).unwrap();
    assert_eq!(report.files_rewritten, 0);
    assert_eq!(files(&dest), files(&fx.set));
    for folder in ws.source.model.standard_folders() {
        assert!(dest.join(folder).is_dir(), "{folder} must exist even when empty");
    }
}

#[test]
fn save_as_writes_the_plan_and_nothing_else() {
    let fx = Fixture::new("save");
    let before = files(&fx.set);
    let mut ws = fx.open();
    ws.apply(&place(&["sound:USER01/0"], "USER01", 7, false)).unwrap(); // Piano 0 → 7
    ws.apply(&place(&["sound:USER01/1"], "USER01", 5, false)).unwrap(); // Strings ↔ Brass
    ws.apply(&place(&["sound:USERDK01/3"], "USER01", 0, false)).unwrap_err(); // refused: wrong kind of bank
    ws.apply(&rename(BETA, "Beta: renamed")).unwrap();
    ws.apply(&move_items(&[GAMMA], "STYLE/Bank A", Some(0))).unwrap();
    ws.apply(&move_items(&[DELTA], "STYLE/Bank A", None)).unwrap();

    let p = plan(&ws);
    assert!(p.errors.is_empty(), "{:?}", p.errors);
    assert_eq!(p.memory_before.iter().map(|m| m.used).collect::<Vec<_>>(), p.memory_after.iter().map(|m| m.used).collect::<Vec<_>>());
    let kinds: Vec<&str> = p.changes.iter().map(|c| c.kind).collect();
    for kind in ["rename", "move", "order", "sound", "repoint"] {
        assert!(kinds.contains(&kind), "plan lists a {kind}: {kinds:?}");
    }
    assert_eq!(
        p.files_rewritten,
        [
            "KEYBOARDSET/Leads/Lead 1.ksc",
            "SOUND/USER01.PCG",
            "STYLE/Bank A/024 Alpha.stg",
            "STYLE/Bank A/Beta%3A renamed.stg",
            "STYLE/Bank A/Delta.stg",
            "STYLE/Bank A/Gamma 6%2F8.stg",
            "STYLE/Bank A/metadir.json",
        ]
    );

    let dest = fx.dir.join("Edited.KST");
    let report = save_as(&ws, &dest, &SaveOptions::default()).expect("save and verify");
    assert_eq!(report.files_rewritten, 7);
    assert!(!fx.dir.join("Edited.KST.writing").exists(), "no temporary folder is left");
    assert_eq!(files(&fx.set), before, "the source set is untouched");

    let after = files(&dest);
    // untouched files are byte-identical
    for rel in ["SOUND/USERDK01.PCG", "PAD/User01/Hit.pdc", "MIDIPRESET/other.bin", "STYLE/metadir.json", "STYLE/Bank B/Beta.stg"] {
        assert_eq!(after[rel], before[rel], "{rel}");
    }
    assert!(!after.contains_key("STYLE/Bank B/Delta.stg") && !after.contains_key("STYLE/Bank A/002 Beta.stg"));
    // a repointed style differs from its source only in the program byte it had to change
    let (old, new) = (&before["STYLE/Bank A/024 Alpha.stg"], &after["STYLE/Bank A/024 Alpha.stg"]);
    assert_eq!(old.len(), new.len());
    let changed: Vec<(u8, u8)> = old.iter().zip(new).filter(|(a, b)| a != b).map(|(a, b)| (*a, *b)).collect();
    assert_eq!(changed, [(0, 7)], "Piano's program number 0 → 7, nothing else");
    // the order file lists the bank as planned and keeps the icon
    assert_eq!(
        String::from_utf8_lossy(&after["STYLE/Bank A/metadir.json"]),
        "{\n  \"files\":\n  [\n    { \"file\":\"Gamma 6%2F8.stg\" },\n    { \"file\":\"024 Alpha.stg\", \"icon\":\"sknIcoStyle_Dance3\" },\n    { \"file\":\"Beta%3A renamed.stg\" },\n    { \"file\":\"Delta.stg\" }\n  ]\n}\n"
    );

    // the sound bank: same payloads, new slots, valid check values, original entry order kept
    let bank = KorfFile::parse(&after["SOUND/USER01.PCG"]).unwrap();
    assert!(bank.bad_checks().unwrap().is_empty());
    let entries: Vec<(String, u8, u8)> = bank.entries.iter().map(|e| (e.name(), e.bank().unwrap(), e.slot().unwrap())).collect();
    assert_eq!(entries, [("Piano".to_string(), 0x09, 7), ("Strings".to_string(), 0x09, 5), ("Brass".to_string(), 0x09, 1)]);
    assert_eq!(&bank.entries[0].payload[..], b"data of Piano");

    // what was written reads back as the edited view
    let reopened = Workspace::new(open_set(&dest, &OpenOptions { use_cache: false, cache_dir: None }).unwrap().0);
    assert_eq!(self::bank(&reopened, "Bank A"), ["Gamma 6/8", "024 Alpha", "Beta: renamed", "Delta"]);
    assert_eq!(uses(&reopened, "file:KEYBOARDSET/Leads/Lead 1.ksc"), ["USER01 #1 Brass", "USER01 #5 Strings"]);
    assert_eq!(uses(&reopened, "file:STYLE/Bank A/Delta.stg"), ["USER01 #7 Piano", "USERDK01 #2 Kit A"]);

    // refusals
    assert!(save_as(&ws, &dest, &SaveOptions::default()).unwrap_err().contains("already exists"));
    assert!(save_as(&ws, &fx.set.join("Inside.KST"), &SaveOptions::default()).unwrap_err().contains("inside the source"));
    assert!(save_as(&ws, &fx.dir.join("no-such-folder").join("X.KST"), &SaveOptions::default()).is_err());
}

#[test]
fn copies_and_cross_bank_moves_are_written() {
    let fx = Fixture::new("copies");
    let mut ws = fx.open();
    ws.apply(&place(&["sound:USER01/5"], "USER03", 10, false)).unwrap(); // Brass into a bank with no file yet
    ws.apply(&place(&["sound:USER01/0"], "USER01", 64, true)).unwrap(); // a copy of Piano
    ws.apply(&place(&["sound:USER01/1"], "USER03", 11, false)).unwrap();
    ws.apply(&place(&["sound:USERDK01/2", "sound:USERDK01/3"], "USERDK02", 0, false)).unwrap(); // empties USERDK01
    let p = plan(&ws);
    assert!(p.warnings.is_empty(), "{:?}", p.warnings);
    let dest = fx.dir.join("Edited.KST");
    save_as(&ws, &dest, &SaveOptions::default()).expect("save and verify");
    let after = files(&dest);
    assert!(!after.contains_key("SOUND/USERDK01.PCG"), "an emptied bank has no file");
    let read = |rel: &str| KorfFile::parse(&after[rel]).unwrap().entries.iter().map(|e| (e.name(), e.bank().unwrap(), e.slot().unwrap())).collect::<Vec<_>>();
    assert_eq!(read("SOUND/USER01.PCG"), [("Piano".to_string(), 0x09, 0), ("Piano".to_string(), 0x09, 64)]);
    assert_eq!(read("SOUND/USER03.PCG"), [("Brass".to_string(), 0x0C, 10), ("Strings".to_string(), 0x0C, 11)], "the entry names the bank it is in");
    assert_eq!(read("SOUND/USERDK02.PCG"), [("Kit A".to_string(), 0x14, 0), ("Kit B".to_string(), 0x14, 1)]);
    let reopened = Workspace::new(open_set(&dest, &OpenOptions { use_cache: false, cache_dir: None }).unwrap().0);
    assert_eq!(uses(&reopened, LEAD), ["USER03 #10 Brass", "USER03 #11 Strings"]);
    assert_eq!(uses(&reopened, ALPHA), ["USER01 #0 Piano", "USERDK02 #0 Kit A"]);
    assert!(reopened.source.problems.iter().all(|p| p.kind != "bank-byte"), "no entry names the wrong bank");
}

#[test]
fn the_plan_warns_when_an_empty_slot_gets_a_sound() {
    let fx = Fixture::new("warn");
    let mut ws = fx.open();
    assert!(plan(&ws).warnings.is_empty());
    ws.apply(&place(&["sound:USER01/5"], "USER01", 9, false)).unwrap(); // Bank B/Beta selects the empty #9
    let p = plan(&ws);
    assert_eq!(p.warnings.len(), 1, "{:?}", p.warnings);
    assert!(p.warnings[0].contains("USER01 #9 was empty") && p.warnings[0].contains("Brass"));
}

#[test]
fn a_subset_can_be_saved_for_bank_by_bank_loading() {
    let fx = Fixture::new("subset");
    let mut ws = fx.open();
    ws.apply(&place(&["sound:USER01/0"], "USER01", 7, false)).unwrap();
    let dest = fx.dir.join("Small.KST");
    let only = Some(vec!["SOUND/USER01.PCG".to_string(), "STYLE/Bank A/".to_string()]);
    save_as(&ws, &dest, &SaveOptions { only }).expect("save and verify the subset");
    let written: Vec<String> = files(&dest).into_keys().collect();
    assert_eq!(written, ["SOUND/USER01.PCG", "STYLE/Bank A/002 Beta.stg", "STYLE/Bank A/024 Alpha.stg", "STYLE/Bank A/Gamma 6%2F8.stg", "STYLE/Bank A/metadir.json"]);
}

// ---------------------------------------------------------------- the keyboard backup

fn real_set() -> Option<PathBuf> {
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

fn real_out(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("organiser-real-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Rewriting the whole real set with no changes gives byte-identical files (1.7 GB is copied
/// and read back, so this takes a while), and RAM.KMP keeps its System attribute.
#[test]
fn real_set_rewrites_byte_for_byte_when_nothing_changed() {
    let Some(root) = real_set() else { return };
    let ws = Workspace::new(open_set(&root, &OpenOptions { use_cache: false, cache_dir: None }).unwrap().0);
    let out = real_out("identity");
    let dest = out.join("Copy.KST");
    let report = save_as(&ws, &dest, &SaveOptions::default()).expect("save and verify");
    assert_eq!(report.files_rewritten, 0);
    let mut compared = 0u64;
    for sig in &ws.source.files {
        let (a, b) = (std::fs::read(root.join(&sig.rel)).unwrap(), std::fs::read(dest.join(&sig.rel)).unwrap());
        assert!(a == b, "{} differs", sig.rel);
        compared += a.len() as u64;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let system = |p: PathBuf| std::fs::metadata(p).unwrap().file_attributes() & 0x4 != 0;
        assert_eq!(system(dest.join("MULTISMP/RAM.KMP")), system(root.join("MULTISMP/RAM.KMP")), "RAM.KMP keeps its System attribute");
    }
    eprintln!("{} files, {:.2} GB identical; written in {:.1} s, verified in {:.1} s", ws.source.files.len(), compared as f64 / (1u64 << 30) as f64, report.write_ms / 1000.0, report.verify_ms / 1000.0);
    std::fs::remove_dir_all(&out).unwrap();
}

/// Swap two sounds that many files use, rename and number a bank, and save only the files that
/// change: the written files must read back exactly as the edited view (save_as verifies that),
/// and every repointed file must differ from its source in selection bytes only.
#[test]
fn real_set_swap_repoints_every_user_and_changes_nothing_else() {
    let Some(root) = real_set() else { return };
    let mut ws = Workspace::new(open_set(&root, &OpenOptions::default()).unwrap().0);
    // the two most-used sounds of one bank
    let mut rows = ws.current.list(Category::Sounds, Some("USER01"));
    rows.sort_by_key(|r| std::cmp::Reverse(r.used_by));
    let (a, b) = (rows[0].clone(), rows[1].clone());
    assert!(a.used_by > 0 && b.used_by > 0);
    let users_before = |ws: &Workspace, id: &str| -> Vec<String> { ws.current.used_by_links(ws.current.parse_id(id).unwrap()).into_iter().filter_map(|l| l.id).collect() };
    let (users_a, users_b) = (users_before(&ws, &a.id), users_before(&ws, &b.id));
    let errors_before = ws.current.summary().errors;

    ws.apply(&Command::SwapSounds { a: a.id.clone(), b: b.id.clone() }).unwrap();
    assert_eq!(users_before(&ws, &a.id), users_a, "the same files use the sound after the swap");
    assert_eq!(users_before(&ws, &b.id), users_b);
    assert_eq!(ws.current.summary().errors, errors_before);
    let style_bank = ws.source.trees.iter().find(|t| t.folder == "STYLE/ARMANI").map(|t| t.folder.clone()).unwrap_or_else(|| ws.source.trees[0].folder.clone());
    ws.apply(&Command::NumberBank { bank: style_bank.clone(), numbering: Some(Numbering { width: 3, separator: Separator::Space }) }).unwrap();

    let p = plan(&ws);
    assert!(p.errors.is_empty(), "{:?}", p.errors);
    assert_eq!(p.files_copied + p.files_renamed + p.files_rewritten.len(), p.files_total);
    let out = real_out("swap");
    let dest = out.join("Edited.KST");
    let report = save_as(&ws, &dest, &SaveOptions { only: Some(p.files_rewritten.clone()) }).expect("save and verify");
    assert_eq!(report.files_rewritten, p.files_rewritten.len());

    // each rewritten tree file: same length as its source, and only a handful of bytes differ
    let mut patched = 0;
    for t in 0..ws.current.trees.len() {
        let item = &ws.current.trees[t];
        let written = dest.join(ws.current.tree_rel(t));
        if !written.is_file() {
            continue;
        }
        let (old, new) = (std::fs::read(root.join(&item.origin)).unwrap(), std::fs::read(&written).unwrap());
        assert_eq!(old.len(), new.len(), "{}", item.origin);
        let differing = old.iter().zip(&new).filter(|(x, y)| x != y).count();
        let selections: usize = item.scan.parts.iter().map(|p| p.programs.len()).sum();
        assert!(differing > 0 && differing <= selections, "{}: {differing} bytes differ for {selections} selections", item.origin);
        pa5x_format::tree::parse(&new).expect("still a valid tree file");
        patched += 1;
    }
    assert!(patched >= users_a.len().max(users_b.len()), "{patched} files patched");
    eprintln!("swapped \"{}\" and \"{}\": {patched} files repointed, {} files written, verified against the plan", a.name, b.name, report.files_rewritten);
    std::fs::remove_dir_all(&out).unwrap();
}

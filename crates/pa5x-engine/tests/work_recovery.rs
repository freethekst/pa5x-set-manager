//! Work in progress is not lost: a work file that only partly comes back is never saved over, a
//! save touches no file but its own, and an edit that breaks off inside the program leaves the
//! work as it was. What the window decides (what counts as unsaved, late replies) is tested in
//! `app/tests/work.test.ts`.

use pa5x_engine::edit::{Command, Workspace};
use pa5x_engine::session::{call, open_work, save_work};
use pa5x_engine::view::Category;
use pa5x_engine::{create_empty_set, open_set, OpenOptions, SetIndex};
use pa5x_format::tree::Node;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;

struct Fixture {
    dir: PathBuf,
    set: PathBuf,
    /// Where the work is saved.
    work: PathBuf,
}

impl Fixture {
    /// Two styles in one bank, holding nothing: enough for every edit here.
    fn new(name: &str) -> Self {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("recovery-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        let set = dir.join("Source.KST");
        create_empty_set(&set).unwrap();
        let style = Node::Root { version: 0x100, children: vec![] }.build().unwrap();
        std::fs::create_dir_all(set.join("STYLE/Bank A")).unwrap();
        for file in ["Alpha.stg", "Beta.stg"] {
            std::fs::write(set.join("STYLE/Bank A").join(file), &style).unwrap();
        }
        Fixture { work: dir.join("My work.pa5xwork"), dir, set }
    }

    fn index(&self, set: &Path) -> SetIndex {
        open_set(set, &OpenOptions { use_cache: false, cache_dir: None }).expect("open the fixture set").0
    }

    fn open(&self) -> Workspace {
        Workspace::new(self.index(&self.set))
    }

    /// Four steps saved, of which the second no longer fits the set.
    fn broken_work(&self) -> Vec<u8> {
        let mut ws = self.open();
        for command in [rename(ALPHA, "First"), rename(BETA, "Second"), new_bank("Third"), rename(ALPHA, "Fourth")] {
            ws.apply(&command).unwrap();
        }
        save_work(&ws, &self.work, false).unwrap();
        std::fs::remove_file(self.set.join("STYLE/Bank A/Beta.stg")).unwrap();
        std::fs::read(&self.work).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

const ALPHA: &str = "file:STYLE/Bank A/Alpha.stg";
const BETA: &str = "file:STYLE/Bank A/Beta.stg";

fn rename(item: &str, name: &str) -> Command {
    Command::Rename { item: item.into(), name: name.into() }
}
fn new_bank(name: &str) -> Command {
    Command::NewBank { category: Category::Styles, name: name.into() }
}
fn names(ws: &Workspace) -> Vec<String> {
    ws.current.list(Category::Styles, None).into_iter().map(|r| r.name).collect()
}

// ---------------------------------------------------------------- work that only partly comes back

#[test]
fn partial_work_says_what_was_left_out() {
    let f = Fixture::new("says");
    f.broken_work();
    let work = open_work(&f.work).unwrap();
    assert_eq!(names(&work.workspace), ["First"]);
    let partial = work.partial.expect("steps were left out, so the result says so itself");
    assert_eq!((partial.steps, partial.done), (4, 1));
    assert_eq!(partial.left_out, ["rename Beta to Second", "make the bank Third", "rename Alpha to Fourth"]);
    assert!(partial.reason.contains("Beta"), "{}", partial.reason);
}

#[test]
fn work_that_comes_back_whole_is_not_partial() {
    let f = Fixture::new("whole");
    let mut ws = f.open();
    ws.apply(&rename(ALPHA, "First")).unwrap();
    save_work(&ws, &f.work, false).unwrap();
    assert_eq!(open_work(&f.work).unwrap().partial, None);
}

#[test]
fn partial_work_is_never_saved_over_its_file() {
    let f = Fixture::new("keep");
    let original = f.broken_work();
    let mut ws = open_work(&f.work).unwrap().workspace;
    call(&mut ws, "apply", &json!({ "command": rename(ALPHA, "Later") })).unwrap();

    // the same file, however its path is written
    let shouted = f.dir.join("MY WORK.PA5XWORK");
    let around = f.dir.join("Source.KST").join("..").join("My work.pa5xwork");
    let mut same = vec![f.work.clone(), around];
    if cfg!(windows) {
        same.push(shouted);
    }
    for path in same {
        let refused = call(&mut ws, "save_work", &json!({ "path": path, "new": false, "keep": f.work }));
        assert!(std::fs::read(&f.work).unwrap() == original, "{} was written over", path.display());
        assert!(refused.unwrap_err().contains("another name"));
    }

    // any other file is fine, and holds what came back plus what was done since
    let other = f.dir.join("My work (recovered).pa5xwork");
    call(&mut ws, "save_work", &json!({ "path": other, "new": false, "keep": f.work })).unwrap();
    assert!(std::fs::read(&f.work).unwrap() == original, "still byte for byte what it was");
    let again = open_work(&other).unwrap();
    assert_eq!(again.partial, None);
    assert_eq!(names(&again.workspace), ["Later"]);
}

// ---------------------------------------------------------------- how a work file is written

fn files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

/// A file that is already there under a temporary name can be a link to the original.
#[test]
fn saving_never_writes_through_a_temporary_file_it_did_not_make() {
    let f = Fixture::new("temporary");
    let original = f.broken_work();
    let mut ws = open_work(&f.work).unwrap().workspace;
    let other = f.dir.join("Other.pa5xwork");
    // the name used before, and the first ones used now
    let mut taken = vec![f.dir.join("Other.pa5xwork.tmp")];
    taken.extend((0..3).map(|n| f.dir.join(format!("{:x}-{n}.tmp", std::process::id()))));
    for name in &taken {
        std::fs::hard_link(&f.work, name).unwrap();
    }
    call(&mut ws, "save_work", &json!({ "path": other, "new": false, "keep": f.work })).unwrap();
    assert!(std::fs::read(&f.work).unwrap() == original, "the original was written through a link");
    assert!(taken.iter().all(|name| name.is_file()), "a temporary file of someone else was used up");
    assert_eq!(open_work(&other).unwrap().partial, None);
}

/// 255 characters is what a name can have; nothing may be added to it on the way.
#[test]
fn work_can_be_saved_under_the_longest_name() {
    let f = Fixture::new("long");
    let dest = f.dir.join(format!("{}.pa5xwork", "x".repeat(255 - ".pa5xwork".len())));
    save_work(&f.open(), &dest, false).unwrap();
    assert!(open_work(&dest).unwrap().partial.is_none());
}

#[test]
fn a_save_that_fails_leaves_nothing_behind() {
    let f = Fixture::new("leftover");
    let ws = f.open();
    std::fs::create_dir_all(f.work.join("in the way")).unwrap(); // a folder cannot be replaced by a file
    let before = files(&f.dir);
    assert!(save_work(&ws, &f.work, false).is_err());
    assert_eq!(files(&f.dir), before);
}

/// How the engine behaves, which the window relies on: a failed save keeps the file, and work with
/// no steps left can be saved. Not a regression test for issue #6: that fault was in the window,
/// and its test is in `app/tests/work.test.ts`.
#[test]
fn engine_behaviour_work_with_every_step_undone_can_be_saved() {
    let f = Fixture::new("undone");
    let (folder, away) = (f.dir.join("Work"), f.dir.join("Away"));
    std::fs::create_dir(&folder).unwrap();
    let file = folder.join("x.pa5xwork");
    let mut ws = f.open();
    let save = json!({ "path": file, "new": false });
    call(&mut ws, "apply", &json!({ "command": rename(ALPHA, "First") })).unwrap();
    call(&mut ws, "save_work", &save).unwrap();
    call(&mut ws, "undo", &Value::Null).unwrap();

    std::fs::rename(&folder, &away).unwrap();
    assert!(call(&mut ws, "save_work", &save).is_err());
    std::fs::rename(&away, &folder).unwrap();
    assert_eq!(names(&open_work(&file).unwrap().workspace), ["First", "Beta"]);

    call(&mut ws, "save_work", &save).unwrap();
    assert_eq!(names(&open_work(&file).unwrap().workspace), ["Alpha", "Beta"]);
}

// ---------------------------------------------------------------- an edit that breaks off

/// Run `name` on a workspace whose next derivation panics; the work must be as it was before.
fn breaks_off(name: &str, ws: &mut Workspace, empty: SetIndex, args: Value) {
    let (whole, current) = (Arc::clone(&ws.source), Arc::clone(&ws.current));
    let (steps, state) = (ws.commands().len(), ws.state().clone());
    // the edits point at styles this set does not have
    ws.source = Arc::new(empty);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| call(ws, name, &args)));
    ws.source = whole;
    assert_eq!(ws.commands().len(), steps, "{name}: the step count");
    assert!(*ws.state() == state, "{name}: the state");
    assert!(Arc::ptr_eq(&ws.current, &current), "{name}: the set shown is the one the state gives");
    let error = result.expect("the panic is answered as an error").unwrap_err();
    assert!(error.contains("nothing was changed"), "{error}");
}

#[test]
fn a_panic_in_undo_or_redo_leaves_the_work_as_it_was() {
    let f = Fixture::new("panic");
    let empty = f.dir.join("Empty.KST");
    create_empty_set(&empty).unwrap();
    let mut ws = f.open();
    ws.apply(&rename(ALPHA, "First")).unwrap();
    ws.apply(&rename(BETA, "Second")).unwrap();
    breaks_off("undo", &mut ws, f.index(&empty), Value::Null);
    assert_eq!(names(&ws), ["First", "Second"]);

    // it still works, and so does the rest
    call(&mut ws, "undo", &Value::Null).unwrap();
    assert_eq!(names(&ws), ["First", "Beta"]);
    breaks_off("redo", &mut ws, f.index(&empty), Value::Null);
    call(&mut ws, "redo", &Value::Null).unwrap();
    assert_eq!(names(&ws), ["First", "Second"]);
    breaks_off("apply", &mut ws, f.index(&empty), json!({ "command": rename(ALPHA, "Third") }));
    call(&mut ws, "save_work", &json!({ "path": f.work, "new": false })).unwrap();
    assert_eq!(names(&open_work(&f.work).unwrap().workspace), ["First", "Second"]);
}

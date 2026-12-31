//! Desktop app shell. The UI talks to the engine only through the three commands below
//! (a narrow, typed API — see kst/APP_BRIEF.md section 4b): open a set, close it, and make a
//! named call on it. The calls themselves are defined once, in `pa5x_engine::session`.

use pa5x_engine::{open_set as engine_open, session, OpenOptions, Timings, Workspace};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// The sets open in the window, by handle, each with its pending edits.
#[derive(Default)]
struct Sets {
    next: u32,
    open: HashMap<u32, Arc<Mutex<Workspace>>>,
}

type State<'a> = tauri::State<'a, Mutex<Sets>>;

/// Lock, also after a call panicked while it held the lock: one failed call must not make every
/// later one fail, Save Work above all. What the lock guards stays usable: the list of sets only
/// changes in single steps, and `session::call` puts a set's work back when an edit breaks off.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Run a command so that a panic in it reaches the UI as an error. Tauri runs these commands in a
/// task of their own; a panic would end the task unanswered and leave the UI waiting for good.
fn answered<T>(command: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(command)).unwrap_or_else(|panic| Err(session::panic_message(&*panic)))
}

fn keep_open(sets: &Mutex<Sets>, workspace: Workspace) -> u32 {
    let mut sets = lock(sets);
    sets.next += 1;
    let handle = sets.next;
    sets.open.insert(handle, Arc::new(Mutex::new(workspace)));
    handle
}

#[derive(Serialize)]
struct Opened {
    handle: u32,
    summary: Value,
    timings: Timings,
}

/// Scan a set folder (or load its cached scan) and keep it open under a new handle.
#[tauri::command(async)]
fn open_set(state: State<'_>, path: String) -> Result<Opened, String> {
    answered(|| {
        let (index, timings) = engine_open(Path::new(&path), &OpenOptions::default()).map_err(|e| e.to_string())?;
        let mut workspace = Workspace::new(index);
        let summary = session::call(&mut workspace, "summary", &Value::Null)?;
        Ok(Opened { handle: keep_open(&state, workspace), summary, timings })
    })
}

/// Start a new, empty set. It is a scratch folder in the app's own data; the user's set is made
/// by Save As New Set.
#[tauri::command(async)]
fn new_set(state: State<'_>, name: String) -> Result<Opened, String> {
    answered(|| {
        let path = pa5x_engine::new_scratch_set(&name).map_err(|e| e.to_string())?;
        let (index, timings) = engine_open(&path, &OpenOptions { use_cache: false, cache_dir: None }).map_err(|e| e.to_string())?;
        let mut workspace = Workspace::new(index);
        let summary = session::call(&mut workspace, "summary", &Value::Null)?;
        Ok(Opened { handle: keep_open(&state, workspace), summary, timings })
    })
}

/// Open saved work: its sets are opened and its steps done again.
#[tauri::command(async)]
fn open_work(state: State<'_>, path: String) -> Result<Value, String> {
    answered(|| {
        let mut work = session::open_work(Path::new(&path))?;
        let summary = session::call(&mut work.workspace, "summary", &Value::Null)?;
        let handle = keep_open(&state, work.workspace);
        Ok(serde_json::json!({ "handle": handle, "summary": summary, "timings": work.timings, "new": work.new, "donors": work.donors, "notes": work.notes, "partial": work.partial }))
    })
}

#[tauri::command]
fn close_set(state: State<'_>, handle: u32) {
    lock(&state).open.remove(&handle);
}

/// A call on an open set: a query (`list`, `details`, `problems`, `plan`…) or an edit
/// (`apply`, `undo`, `redo`, `save_as`).
#[tauri::command(async)]
fn call_set(state: State<'_>, handle: u32, name: String, args: Value) -> Result<Value, String> {
    answered(|| call_open(&state, handle, &name, args))
}

fn call_open(sets: &Mutex<Sets>, handle: u32, name: &str, mut args: Value) -> Result<Value, String> {
    let (workspace, other) = {
        let sets = lock(sets);
        let other = match session::donor_handle(&args) {
            Some(from) => Some(sets.open.get(&(from as u32)).cloned().ok_or("the set to import from is no longer open")?),
            None => None,
        };
        (sets.open.get(&handle).cloned().ok_or("that set is no longer open")?, other)
    };
    // an import reads the other set as it is on disk; take that before locking this one
    let donor = match &other {
        Some(o) if !Arc::ptr_eq(o, &workspace) => Some(Arc::clone(&lock(o).source)),
        _ => None,
    };
    let mut workspace = lock(&workspace);
    if other.is_some() {
        let donor = donor.unwrap_or_else(|| Arc::clone(&workspace.source));
        session::attach_donor(&mut workspace, donor, &mut args)?;
    }
    session::call(&mut workspace, name, &args)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(Mutex::new(Sets::default()))
        .invoke_handler(tauri::generate_handler![open_set, new_set, open_work, close_set, call_set])
        .run(tauri::generate_context!())
        .expect("error while running the PA5X Set Manager");
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;

    /// Two open, empty sets, in a temporary folder of this test's own.
    fn two_sets(name: &str) -> (PathBuf, Mutex<Sets>) {
        let dir = std::env::temp_dir().join(format!("pa5x-app-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sets = Mutex::new(Sets::default());
        for set in ["Mine.KST", "Other.KST"] {
            pa5x_engine::index::create_empty_set(&dir.join(set)).unwrap();
            let (index, _) = engine_open(&dir.join(set), &OpenOptions { use_cache: false, cache_dir: None }).unwrap();
            keep_open(&sets, Workspace::new(index));
        }
        (dir, sets)
    }

    /// Panic while holding the lock, as a call that breaks off does.
    fn poison<T: Send>(mutex: &Mutex<T>) {
        std::thread::scope(|s| {
            let broke = s.spawn(|| {
                let _held = mutex.lock().unwrap();
                panic!("a call that breaks off");
            });
            assert!(broke.join().is_err());
        });
        assert!(mutex.is_poisoned());
    }

    fn new_bank(name: &str) -> Value {
        json!({ "command": { "type": "new_bank", "category": "styles", "name": name } })
    }

    #[test]
    fn work_can_still_be_saved_after_a_call_panicked() {
        let (dir, sets) = two_sets("save");
        call_open(&sets, 1, "apply", new_bank("Mine")).unwrap();
        let workspace = Arc::clone(&sets.lock().unwrap().open[&1]);
        poison(&workspace);
        let work = dir.join("x.pa5xwork");
        let saved = call_open(&sets, 1, "save_work", json!({ "path": work, "new": false }));
        assert_eq!(saved.expect("the work is still saved")["steps"], 1);
        assert!(work.is_file());
        call_open(&sets, 1, "undo", Value::Null).expect("and still edited");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn every_set_still_answers_after_a_panic_with_the_list_or_the_donor_locked() {
        let (dir, sets) = two_sets("donor");
        let donor = Arc::clone(&sets.lock().unwrap().open[&2]);
        poison(&donor);
        let from = |name: &str| {
            let mut args = new_bank(name);
            args["from"] = json!(2);
            args
        };
        call_open(&sets, 1, "apply", from("One")).expect("the donor's lock is recovered");
        poison(&sets);
        call_open(&sets, 1, "apply", from("Two")).expect("the list's lock is recovered");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_panic_is_answered_with_an_error() {
        let answer: Result<(), String> = answered(|| panic!("index out of bounds"));
        let error = answer.unwrap_err();
        assert!(error.contains("index out of bounds"), "{error}");
        assert_eq!(answered(|| Ok(7)), Ok(7));
    }
}

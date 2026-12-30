//! Desktop app shell. The UI talks to the engine only through the three commands below
//! (a narrow, typed API — see kst/APP_BRIEF.md section 4b): open a set, close it, and make a
//! named call on it. The calls themselves are defined once, in `pa5x_engine::session`.

use pa5x_engine::{open_set as engine_open, session, OpenOptions, Timings, Workspace};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

/// The sets open in the window, by handle, each with its pending edits.
#[derive(Default)]
struct Sets {
    next: u32,
    open: HashMap<u32, Arc<Mutex<Workspace>>>,
}

type State<'a> = tauri::State<'a, Mutex<Sets>>;

#[derive(Serialize)]
struct Opened {
    handle: u32,
    summary: Value,
    timings: Timings,
}

/// Scan a set folder (or load its cached scan) and keep it open under a new handle.
#[tauri::command(async)]
fn open_set(state: State<'_>, path: String) -> Result<Opened, String> {
    let (index, timings) = engine_open(Path::new(&path), &OpenOptions::default()).map_err(|e| e.to_string())?;
    let mut workspace = Workspace::new(index);
    let summary = session::call(&mut workspace, "summary", &Value::Null)?;
    let mut sets = state.lock().map_err(|e| e.to_string())?;
    sets.next += 1;
    let handle = sets.next;
    sets.open.insert(handle, Arc::new(Mutex::new(workspace)));
    Ok(Opened { handle, summary, timings })
}

/// Start a new, empty set. It is a scratch folder in the app's own data; the user's set is made
/// by Save As New Set.
#[tauri::command(async)]
fn new_set(state: State<'_>, name: String) -> Result<Opened, String> {
    let path = pa5x_engine::new_scratch_set(&name).map_err(|e| e.to_string())?;
    let (index, timings) = engine_open(&path, &OpenOptions { use_cache: false, cache_dir: None }).map_err(|e| e.to_string())?;
    let mut workspace = Workspace::new(index);
    let summary = session::call(&mut workspace, "summary", &Value::Null)?;
    let mut sets = state.lock().map_err(|e| e.to_string())?;
    sets.next += 1;
    let handle = sets.next;
    sets.open.insert(handle, Arc::new(Mutex::new(workspace)));
    Ok(Opened { handle, summary, timings })
}

/// Open saved work: its sets are opened and its steps done again.
#[tauri::command(async)]
fn open_work(state: State<'_>, path: String) -> Result<Value, String> {
    let mut work = session::open_work(Path::new(&path))?;
    let summary = session::call(&mut work.workspace, "summary", &Value::Null)?;
    let mut sets = state.lock().map_err(|e| e.to_string())?;
    sets.next += 1;
    let handle = sets.next;
    sets.open.insert(handle, Arc::new(Mutex::new(work.workspace)));
    Ok(serde_json::json!({ "handle": handle, "summary": summary, "timings": work.timings, "new": work.new, "donors": work.donors, "notes": work.notes }))
}

#[tauri::command]
fn close_set(state: State<'_>, handle: u32) {
    if let Ok(mut sets) = state.lock() {
        sets.open.remove(&handle);
    }
}

/// A call on an open set: a query (`list`, `details`, `problems`, `plan`…) or an edit
/// (`apply`, `undo`, `redo`, `save_as`).
#[tauri::command(async)]
fn call_set(state: State<'_>, handle: u32, name: String, mut args: Value) -> Result<Value, String> {
    let (workspace, other) = {
        let sets = state.lock().map_err(|e| e.to_string())?;
        let other = match session::donor_handle(&args) {
            Some(from) => Some(sets.open.get(&(from as u32)).cloned().ok_or("the set to import from is no longer open")?),
            None => None,
        };
        (sets.open.get(&handle).cloned().ok_or("that set is no longer open")?, other)
    };
    // an import reads the other set as it is on disk; take that before locking this one
    let donor = match &other {
        Some(o) if !Arc::ptr_eq(o, &workspace) => Some(Arc::clone(&o.lock().map_err(|e| e.to_string())?.source)),
        _ => None,
    };
    let mut workspace = workspace.lock().map_err(|e| e.to_string())?;
    if other.is_some() {
        let donor = donor.unwrap_or_else(|| Arc::clone(&workspace.source));
        session::attach_donor(&mut workspace, donor, &mut args)?;
    }
    session::call(&mut workspace, &name, &args)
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

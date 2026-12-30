//! One entry point for front ends: every call the desktop shell and the browser-preview bridge
//! make on an open set goes through [`call`], so the two cannot drift apart.
//!
//! Read-only calls answer from the set as edited (`Workspace::current`):
//! `summary`, `list`, `details`, `problems`, `history`, `plan`.
//! Editing calls: `preview` and `apply` (`{ "command": … }`), `undo`, `redo`,
//! `save_as` (`{ "dest": "D:/New.KST" }`), `save_work` (`{ "path": "D:/x.pa5xwork", "new": false }`).
//!
//! Importing from another open set: the front end sends an `import` command together with
//! `"from": <handle of the other set>`. The shell looks that set up and passes it to
//! [`attach_donor`], which fills in the command's `set` number, before making the call.

use crate::edit::{Command, Workspace};
use crate::index::{new_scratch_set, open_set, OpenOptions, SetIndex, Timings};
use serde::Deserialize;
use std::sync::Arc;
use crate::view;
use crate::write::{plan, save_as, SaveOptions};
use serde::Serialize;
use serde_json::{json, Value};
use std::path::Path;

fn to_json<T: Serialize>(v: T) -> Result<Value, String> {
    serde_json::to_value(v).map_err(|e| e.to_string())
}

/// The summary plus what only the workspace knows: which banks have numbering on, and which
/// cleanup and repair options are chosen.
fn summary(ws: &Workspace) -> Result<Value, String> {
    let mut v = to_json(ws.current.summary())?;
    let numbering: serde_json::Map<String, Value> =
        ws.state().banks.iter().filter_map(|b| Some((b.folder.clone(), to_json(b.numbering?).ok()?))).collect();
    v["numbering"] = Value::Object(numbering);
    v["cleanup"] = to_json(ws.state().cleanup)?;
    v["history"] = to_json(ws.history())?;
    Ok(v)
}

fn command(args: &Value) -> Result<Command, String> {
    serde_json::from_value(args["command"].clone()).map_err(|e| format!("command: {e}"))
}

/// The handle of the set an `apply` / `preview` call imports from, if it names one.
pub fn donor_handle(args: &Value) -> Option<u64> {
    args.get("from").and_then(Value::as_u64)
}

/// Make `donor` (another open set, as it is on disk) available to `ws` and point the import
/// command in `args` at it.
pub fn attach_donor(ws: &mut Workspace, donor: Arc<SetIndex>, args: &mut Value) -> Result<(), String> {
    let set = ws.add_donor(donor)?;
    if let Some(command) = args.get_mut("command").filter(|c| c["type"] == "import") {
        command["set"] = json!(set);
    }
    Ok(())
}

/// Work in progress, saved: which set it is on, which sets items were copied from, and the
/// commands done so far. Opening it opens those sets again and does the commands again, so a
/// work file is small and never holds a copy of anything.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkFile {
    pub version: u32,
    /// The set being edited; `None` for a new set that starts empty.
    pub source: Option<String>,
    /// Sets items were copied from, in the order the commands number them (1, 2…).
    pub donors: Vec<String>,
    pub commands: Vec<Command>,
}

const WORK_VERSION: u32 = 1;

fn work_file(ws: &Workspace, new: bool) -> WorkFile {
    let path = |i: &SetIndex| i.root.to_string_lossy().into_owned();
    WorkFile { version: WORK_VERSION, source: (!new).then(|| path(&ws.source)), donors: ws.donors().iter().map(|d| path(d)).collect(), commands: ws.commands() }
}

/// Save the work in progress to `dest` (a file outside every open set).
pub fn save_work(ws: &Workspace, dest: &Path, new: bool) -> Result<(), String> {
    let canonical = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let folder = dest.parent().filter(|p| p.is_dir()).ok_or("choose a folder that exists to save the work in")?;
    let folder = canonical(folder);
    if std::iter::once(&ws.source).chain(ws.donors()).any(|s| folder.starts_with(canonical(&s.root))) {
        return Err("a work file cannot be saved inside a set".into());
    }
    let text = serde_json::to_string_pretty(&work_file(ws, new)).map_err(|e| e.to_string())?;
    let tmp = dest.with_extension("pa5xwork.tmp");
    std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, dest)).map_err(|e| format!("{}: {e}", dest.display()))
}

/// What opening a work file gave.
pub struct OpenedWork {
    pub workspace: Workspace,
    pub timings: Timings,
    /// The work is on a new set, not on one on disk.
    pub new: bool,
    /// Sets items were copied from.
    pub donors: Vec<String>,
    /// Steps that could not be done again, and why. Empty when everything came back.
    pub notes: Vec<String>,
}

/// Open a work file: open its sets and do its commands again. If a command no longer applies
/// (a set changed on disk since), the work is restored up to that point and the rest is dropped.
pub fn open_work(path: &Path) -> Result<OpenedWork, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let work: WorkFile = serde_json::from_str(&text).map_err(|e| format!("{} is not a work file: {e}", path.display()))?;
    if work.version > WORK_VERSION {
        return Err(format!("{} was saved by a newer version of the app", path.display()));
    }
    let open = |p: &str, cache: bool| open_set(Path::new(p), &OpenOptions { use_cache: cache, cache_dir: None }).map_err(|e| format!("The work needs the set {p}: {e}"));
    let (index, timings) = match &work.source {
        Some(p) => open(p, true)?,
        None => open(&new_scratch_set("New Set").map_err(|e| e.to_string())?.to_string_lossy(), false)?,
    };
    let mut workspace = Workspace::new(index);
    for donor in &work.donors {
        workspace.add_donor(Arc::new(open(donor, true)?.0))?;
    }
    let mut notes = Vec::new();
    for (i, command) in work.commands.iter().enumerate() {
        if let Err(e) = workspace.apply(command) {
            notes.push(format!("Step {} of {} could not be done again ({e}); it and the {} after it were left out.", i + 1, work.commands.len(), work.commands.len() - i - 1));
            break;
        }
    }
    Ok(OpenedWork { workspace, timings, new: work.source.is_none(), donors: work.donors, notes })
}

pub fn call(ws: &mut Workspace, name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "summary" => summary(ws),
        "history" => to_json(ws.history()),
        "plan" => to_json(plan(ws)),
        "preview" => to_json(ws.preview(&command(args)?)?),
        "apply" => {
            let done = ws.apply(&command(args)?)?;
            Ok(json!({ "label": done.label, "changes": done.changes, "summary": summary(ws)? }))
        }
        "undo" | "redo" => {
            let label = if name == "undo" { ws.undo() } else { ws.redo() }.ok_or_else(|| format!("Nothing to {name}"))?;
            Ok(json!({ "label": label, "summary": summary(ws)? }))
        }
        "save_work" => {
            let dest = args["path"].as_str().ok_or("save_work needs a file to save to")?;
            save_work(ws, Path::new(dest), args["new"].as_bool().unwrap_or(false))?;
            Ok(json!({ "path": dest, "steps": ws.commands().len() }))
        }
        "save_as" => {
            let dest = args["dest"].as_str().ok_or("save_as needs a destination folder")?;
            to_json(save_as(ws, Path::new(dest), &SaveOptions::default())?)
        }
        _ => view::query(&ws.current, name, args),
    }
}

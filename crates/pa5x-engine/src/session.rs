//! One entry point for front ends: every call the desktop shell and the browser-preview bridge
//! make on an open set goes through [`call`], so the two cannot drift apart.
//!
//! Read-only calls answer from the set as edited (`Workspace::current`):
//! `summary`, `list`, `details`, `problems`, `history`, `plan`.
//! Editing calls: `preview` and `apply` (`{ "command": … }`), `undo`, `redo`,
//! `save_as` (`{ "dest": "D:/New.KST" }`), `save_work` (`{ "path": "D:/x.pa5xwork", "new": false }`,
//! and `"keep": <work file>` for work that only partly came back from that file: it is refused as
//! the place to save to).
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
use std::any::Any;
use std::io::Write;
use std::panic::{catch_unwind, AssertUnwindSafe};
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

/// What to tell the user about a panic: a fault in the program, not something they did.
pub fn panic_message(panic: &(dyn Any + Send)) -> String {
    let what = panic.downcast_ref::<String>().map(String::as_str).or_else(|| panic.downcast_ref::<&str>().copied()).unwrap_or("no details");
    format!("the program ran into a fault of its own ({what})")
}

/// Do one step (an edit, undo or redo) and read the summary that goes with it. If either fails,
/// or panics, the work is put back as it was: undo and redo change the state before they derive
/// the set it gives, so breaking off between the two would leave them out of step, and the front
/// end would count work as saved that is not. Known limit: when an edit was done and only its
/// summary failed, the earlier redo steps are gone and Redo offers the failed edit. No work is lost.
fn step<T>(ws: &mut Workspace, act: impl FnOnce(&mut Workspace) -> Result<T, String>) -> Result<(T, Value), String> {
    let (steps, current) = (ws.history().steps, Arc::clone(&ws.current));
    let done = catch_unwind(AssertUnwindSafe(|| {
        let done = act(ws)?;
        Ok((done, summary(ws)?))
    }))
    .unwrap_or_else(|panic| Err(format!("That could not be done, and nothing was changed: {}", panic_message(&*panic))));
    let now = ws.history().steps;
    if done.is_err() && now != steps {
        // this puts the state back first; deriving it again may break off too, but that set is at hand
        let _ = catch_unwind(AssertUnwindSafe(|| if now > steps { ws.undo() } else { ws.redo() }));
        ws.current = current;
    }
    done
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
    write_beside(dest, text.as_bytes()).map_err(|e| format!("{}: {e}", dest.display()))
}

/// Write `dest` whole or not at all: a temporary file beside it, then a rename. The temporary file
/// is always one made here: whatever else has such a name may be a link to a file that matters.
/// Its name is short and not made from `dest`, so any name that fits for `dest` can be saved.
fn write_beside(dest: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut n = 0;
    let (tmp, mut file) = loop {
        let tmp = dest.with_file_name(format!("{:x}-{n}.tmp", std::process::id()));
        match std::fs::File::options().write(true).create_new(true).open(&tmp) {
            Ok(file) => break (tmp, file),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 1000 => n += 1,
            Err(e) => return Err(e),
        }
    };
    let written = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    written.and_then(|_| std::fs::rename(&tmp, dest)).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Work that only partly came back: what is missing from it. The file it was opened from is then
/// the only place that still has every step, so nothing may be saved over it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PartialWork {
    /// Steps in the work file, and how many of them (from the first on) were done again.
    pub steps: usize,
    pub done: usize,
    /// Why step `done + 1` could not be done again.
    pub reason: String,
    /// The steps left out, in words, in order. The first one is the step that failed.
    pub left_out: Vec<String>,
}

/// The item an ID names, as short as the user knows it: `Alpha`, `USER01 #3`.
fn item_name(id: &str) -> String {
    match id.split_once(':') {
        Some(("file", path)) => {
            let file = path.rsplit('/').next().unwrap_or(path);
            file.rsplit_once('.').map_or(file, |(stem, _)| stem).to_string()
        }
        Some((_, rest)) => rest.replace('/', " #"),
        None => id.to_string(),
    }
}

/// A step of a work file in words, for a step that was not done (a step that is done has a label).
fn describe(command: &Command) -> String {
    let some = |items: &[String]| match items {
        [one] => item_name(one),
        [first, rest @ ..] => format!("{} and {} more", item_name(first), rest.len()),
        [] => "nothing".into(),
    };
    let bank = |folder: &str| folder.rsplit('/').next().unwrap_or(folder).to_string();
    match command {
        Command::Rename { item, name } => format!("rename {} to {name}", item_name(item)),
        Command::MoveItems { items, bank: to, .. } => format!("move {} in {}", some(items), bank(to)),
        Command::PlaceSounds { items, bank: to, copy, .. } => format!("{} {} to {}", if *copy { "copy" } else { "move" }, some(items), bank(to)),
        Command::SwapSounds { a, b } => format!("swap {} and {}", item_name(a), item_name(b)),
        Command::NumberBank { bank: of, .. } => format!("change the numbering of {}", bank(of)),
        Command::NewBank { name, .. } => format!("make the bank {name}"),
        Command::RenameBank { bank: of, name } => format!("rename the bank {} to {name}", bank(of)),
        Command::DeleteBank { bank: of } => format!("delete the bank {}", bank(of)),
        Command::Import { items, bank: to, .. } => format!("copy {} to {}", some(items), bank(to)),
        Command::Delete { items, .. } => format!("delete {}", some(items)),
        Command::Cleanup { .. } => "choose the clean-up options".into(),
        Command::Repair { .. } => "choose the repairs".into(),
    }
}

/// Whether two paths name the same file, however they are written.
fn same_file(a: &Path, b: &Path) -> bool {
    let canonical = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    canonical(a) == canonical(b)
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
    /// Set when steps were left out: do not save this work to the file it was opened from.
    pub partial: Option<PartialWork>,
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
    let mut partial = None;
    for (i, command) in work.commands.iter().enumerate() {
        if let Err(e) = workspace.apply(command) {
            notes.push(format!("Step {} of {} could not be done again ({e}); it and the {} after it were left out.", i + 1, work.commands.len(), work.commands.len() - i - 1));
            partial = Some(PartialWork { steps: work.commands.len(), done: i, reason: e, left_out: work.commands[i..].iter().map(describe).collect() });
            break;
        }
    }
    Ok(OpenedWork { workspace, timings, new: work.source.is_none(), donors: work.donors, notes, partial })
}

pub fn call(ws: &mut Workspace, name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "summary" => summary(ws),
        "history" => to_json(ws.history()),
        "plan" => to_json(plan(ws)),
        "preview" => to_json(ws.preview(&command(args)?)?),
        "apply" => {
            let command = command(args)?;
            let (done, summary) = step(ws, |ws| ws.apply(&command))?;
            Ok(json!({ "label": done.label, "changes": done.changes, "summary": summary }))
        }
        "undo" | "redo" => {
            let (label, summary) = step(ws, |ws| if name == "undo" { ws.undo() } else { ws.redo() }.ok_or_else(|| format!("Nothing to {name}")))?;
            Ok(json!({ "label": label, "summary": summary }))
        }
        "save_work" => {
            let dest = args["path"].as_str().ok_or("save_work needs a file to save to")?;
            if args["keep"].as_str().is_some_and(|keep| same_file(Path::new(dest), Path::new(keep))) {
                return Err("that file still has the steps that were left out, so it is kept as it is; save under another name".into());
            }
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

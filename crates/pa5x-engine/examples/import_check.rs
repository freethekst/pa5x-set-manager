//! Import whole sound banks from one or more sets into a new, empty set and save it, to check
//! that the result is written and verified:
//!
//! ```text
//! target\release\examples\import_check.exe <output folder> <set> [<set>...]
//! ```
//!
//! From each set, every drum kit and the first 40 sounds are imported. Nothing is written
//! anywhere but the output folder.

use pa5x_engine::edit::{Command, Workspace};
use pa5x_engine::view::Category;
use pa5x_engine::write::{plan, save_as, SaveOptions};
use pa5x_engine::{create_empty_set, open_set, OpenOptions};
use std::path::PathBuf;
use std::sync::Arc;

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let out = PathBuf::from(args.next().ok_or("usage: import_check <output folder> <set> [<set>...]")?);
    let _ = std::fs::remove_dir_all(&out);
    let empty = out.join("empty").join("New Set.KST");
    create_empty_set(&empty).map_err(|e| e.to_string())?;
    let (index, _) = open_set(&empty, &OpenOptions { use_cache: false, cache_dir: None }).map_err(|e| e.to_string())?;
    let mut ws = Workspace::new(index);
    for path in args {
        let (donor, _) = open_set(std::path::Path::new(&path), &OpenOptions::default()).map_err(|e| e.to_string())?;
        let donor = Arc::new(donor);
        let set = ws.add_donor(Arc::clone(&donor))?;
        for (category, take) in [(Category::DrumKits, usize::MAX), (Category::Sounds, 40)] {
            let mut by_bank: std::collections::BTreeMap<String, Vec<String>> = Default::default();
            for r in donor.list(category, None).into_iter().take(take) {
                by_bank.entry(r.bank).or_default().push(r.id);
            }
            for (bank, items) in by_bank {
                let n = items.len();
                match ws.apply(&Command::Import { set, items, bank: bank.clone(), index: None, slot: None }) {
                    Ok(done) => println!("  {} ({n})", done.label),
                    Err(e) => println!("  {bank}: {n} not imported: {e}"),
                }
            }
        }
    }
    let p = plan(&ws);
    for c in p.changes.iter().filter(|c| c.kind == "samples") {
        println!("  {}", c.text);
    }
    println!("  plan errors: {:?}", p.errors);
    let report = save_as(&ws, &out.join("Checked.KST"), &SaveOptions::default())?;
    println!("written and verified: {} files, {:.1} MB, {:.1} s", report.files_copied + report.files_rewritten, report.bytes as f64 / 1_048_576.0, (report.write_ms + report.verify_ms) / 1000.0);
    Ok(())
}

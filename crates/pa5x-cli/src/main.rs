use anyhow::{bail, Context};
use clap::{Parser, Subcommand};
use pa5x_engine::view::Link;
use pa5x_engine::{open_set, NodeRef, OpenOptions, SetIndex, Timings};
use std::path::{Path, PathBuf};

/// PA5X Set Manager — command line.
#[derive(Parser)]
#[command(name = "pa5x", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show the Pa5X memory limits the engine enforces.
    Limits,
    /// Scan a set: summary, memory, problems and timings.
    Scan {
        /// The .KST set folder.
        set: PathBuf,
        /// Ignore and do not write the scan cache.
        #[arg(long)]
        no_cache: bool,
        /// List every problem instead of the first few of each kind.
        #[arg(long)]
        problems: bool,
    },
    /// What an item needs: the sounds, multisamples and samples it points at.
    Uses {
        set: PathBuf,
        /// An ID (sound:USER03/12, ms:4, smp:100, file:STYLE/Bank/Name.stg), a file path inside
        /// the set, or a name.
        item: String,
    },
    /// Who needs an item: the styles, keyboard sets, pads, sounds and multisamples pointing at it.
    Usedby { set: PathBuf, item: String },
    /// Development aid: serve the UI's queries over local HTTP so the interface can be previewed
    /// in a browser (`npm run dev` in app/) without the desktop shell. Read-only.
    #[command(hide = true)]
    Serve {
        #[arg(long, default_value_t = 1430)]
        port: u16,
    },
}

fn bytes(n: u64) -> String {
    if n >= 1 << 30 {
        format!("{:.2} GB", n as f64 / (1u64 << 30) as f64)
    } else {
        format!("{:.2} MB", n as f64 / (1u64 << 20) as f64)
    }
}

fn print_timings(t: &Timings) {
    println!("Timings");
    println!("  list files       {:8.1} ms   {} files", t.walk_ms, t.files);
    println!("  load cache       {:8.1} ms   {} files reused", t.cache_load_ms, t.from_cache);
    println!("  scan             {:8.1} ms   {} files, {}", t.scan_ms, t.scanned, bytes(t.scanned_bytes));
    for (kind, n, cpu) in &t.scan_by_kind {
        println!("    {kind:<28} {n:>5} files {cpu:9.1} ms of thread time");
    }
    println!("  save cache       {:8.1} ms", t.cache_save_ms);
    println!("  index and graph  {:8.1} ms", t.build_ms);
    println!("  total            {:8.1} ms", t.total_ms);
}

fn scan(set: &Path, no_cache: bool, all_problems: bool) -> anyhow::Result<()> {
    let (index, timings) = open_set(set, &OpenOptions { use_cache: !no_cache, cache_dir: None })?;
    let s = index.summary();
    println!("{}  ({}, {} files)", s.root, s.model, s.files);
    if let Some(stamp) = &s.build_stamp {
        println!("Build stamp: {stamp}");
    }
    println!();
    for c in &s.categories {
        let banks = if c.banks.len() > 1 { format!("   {} banks", c.banks.iter().filter(|b| b.count > 0).count()) } else { String::new() };
        println!("  {:14} {:>7}{banks}", c.label, c.count);
    }
    let edges: usize = index.uses.iter().map(Vec::len).sum();
    println!("  {:14} {:>7}", "References", edges);
    println!();
    println!("Memory{:>22}{:>12}  FULL", "USED", "MAX");
    for m in &s.memory {
        let show = |v: u64| if m.bytes { bytes(v) } else { v.to_string() };
        match m.max {
            Some(max) => println!("  {:14}{:>12}{:>12}  {:5.1}%", m.label, show(m.used), show(max), m.used as f64 * 100.0 / max as f64),
            None => println!("  {:14}{:>12}{:>12}", m.label, show(m.used), "-"),
        }
    }
    println!();
    println!("Problems: {} errors, {} warnings, {} notes", s.errors, s.warnings, s.infos);
    println!("  ({} references to empty slots come from muted or note-less parts and are not counted)", s.silent_empty_refs);
    let mut shown: std::collections::HashMap<&str, usize> = Default::default();
    for p in &index.problems {
        let n = shown.entry(p.kind).or_default();
        *n += 1;
        if all_problems || *n <= 3 {
            println!("  [{}] {}{}", p.severity.as_str(), p.file.as_ref().map_or(String::new(), |f| format!("{f}: ")), p.message);
        }
    }
    if !all_problems {
        let mut hidden: Vec<_> = shown.iter().filter(|(_, &n)| n > 3).collect();
        hidden.sort();
        for (kind, n) in hidden {
            println!("  ... {} more of kind '{kind}' (--problems lists all)", n - 3);
        }
    }
    println!();
    print_timings(&timings);
    Ok(())
}

fn pick(index: &SetIndex, query: &str) -> anyhow::Result<NodeRef> {
    let found = index.resolve(query, 20);
    match found.as_slice() {
        [] => bail!("nothing in this set matches {query:?}"),
        [one] => Ok(*one),
        many => {
            eprintln!("{query:?} matches several items; use one of these IDs:");
            for &r in many {
                eprintln!("  {:<44} {} {}", index.id(r), index.kind_label(r), index.link_label(r));
            }
            bail!("ambiguous item");
        }
    }
}

fn print_links(heading: &str, links: &[Link]) {
    println!("{heading} ({})", links.len());
    for l in links {
        let id = l.id.as_deref().unwrap_or("-");
        let note = if l.note.is_empty() { String::new() } else { format!("   [{}]", l.note) };
        println!("  {:<13} {:<40} {id}{note}", l.kind, l.label);
    }
}

fn relations(set: &Path, item: &str, used_by: bool) -> anyhow::Result<()> {
    let (index, _) = open_set(set, &OpenOptions::default())?;
    let r = pick(&index, item)?;
    println!("{} {}   {}", index.kind_label(r), index.link_label(r), index.id(r));
    if used_by {
        print_links("Used by", &index.used_by_links(r));
    } else {
        print_links("Uses", &index.uses_links(r));
        let (samples, alloc, preload) = index.memory_cost(r);
        if samples > 0 {
            println!("Memory: {samples} samples, {} sample size, {} preload", bytes(alloc), bytes(preload));
        }
    }
    Ok(())
}

mod serve;

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Limits => {
            use pa5x_engine::limits::*;
            println!("samples        {MAX_SAMPLES}");
            println!("sample bytes   {MAX_SAMPLE_BYTES}");
            println!("preload bytes  {MAX_PRELOAD_BYTES}");
            println!("multisamples   {MAX_MULTISAMPLES}");
            println!("pcm files      {MAX_PCM_FILES}");
        }
        Command::Scan { set, no_cache, problems } => scan(&set, no_cache, problems).with_context(|| format!("scanning {}", set.display()))?,
        Command::Uses { set, item } => relations(&set, &item, false)?,
        Command::Usedby { set, item } => relations(&set, &item, true)?,
        Command::Serve { port } => serve::run(port)?,
    }
    Ok(())
}

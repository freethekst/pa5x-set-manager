# PA5X Set Manager — working notes

Desktop replacement for Korg PA Manager for the Korg Pa5X: organise, clean up, merge, convert `.KST` sets.

## Read first
- `kst/APP_BRIEF.md` — the approved brief: features, UI rules, architecture, milestones (M1…M8). Work in milestone order.
- `kst/PA5X_SET_FORMAT.md` — the format spec. Single source of truth; update it when you learn something.
- `CONTRIBUTING.md` — building, the test sets (environment variables) and the ground rules.
- `kst/TEST_PLAN.md` — what still needs confirming on the real keyboard.
- `kst/PA5X_CONVENTIONS.md` — how the keyboard itself presents and treats data (Select windows, ordering,
  Load/Save semantics, cleanup wording, limits), from the Pa5X manual. Match these conventions in the UI and behaviour.

## Reference implementation (verified on a real Pa5X)
`kst/kstlib.py`, `kst/sampledb.py`, `kst/kbd2style.py` (Python 3.13, stdlib only). Rust output must be
**byte-identical** to them on the same input; add parity tests. Real data: the set named by `PA5X_TEST_SET`
(never write to it).

## Layout
- `crates/pa5x-format` — file formats, plus `model` (the `KeyboardModel` trait; Pa5X is the only one so far).
- `crates/pa5x-engine` — `scan` (per file, cached), `index` (items + uses/used-by graph + memory),
  `problems` (one function per rule), `view` (read-only queries), `edit` (commands, `EditState`, `Workspace`
  with undo/redo; the edited view is derived from source + state; items can come from other open sets),
  `import` (the sample tables as they will be: what imports append to RAM.KMP and new PCM files, what cleanup
  removes and how the rest is renumbered),
  `write` (plan, Save As New Set, verification),
  `session` (the one call entry point the desktop shell and the preview bridge share).
- `crates/pa5x-cli` — `pa5x` CLI. `app/` — Tauri 2 + React/TS UI (`app/src-tauri` is the Rust side).

## Build (Windows, MSVC)
- On some PCs plain `cargo` can't find the MSVC linker (vswhere lists no VS instance). Build through the
  wrappers, which load vcvars64 first:
- `.\cargo.cmd test --workspace` · `.\cargo.cmd run -p pa5x-cli -- limits` (write the `.\`: cmd here won't
  run programs from the current folder without it).
- Parity: `.\cargo.cmd test -p pa5x-format --test parity -- --nocapture` runs `kst/tests/parity_dump.py`
  (the Python reference) over `PA5X_TEST_SET` and requires the Rust manifest to match line for line.
  The Python manifest is cached in `target/tmp`; it is redone when `kst/*.py` changes or with
  `PA5X_PARITY_REFRESH=1`. A new format feature needs its lines added on both sides.
- The engine has the same kind of test: `.\cargo.cmd test -p pa5x-engine --test parity -- --nocapture`
  compares the index and reference graph with `kst/analyze_set.py` (fresh and from cache).
- CLI: `pa5x scan <set>` (summary, memory, problems, timings; `--no-cache`, `--problems`),
  `pa5x uses <set> <item>`, `pa5x usedby <set> <item>` (item = ID like `sound:USER03/12`, a path, or a name).
- UI in a browser, without the desktop shell: run `target\release\pa5x.exe serve` (local bridge on
  127.0.0.1:1430; it answers the same calls as the desktop shell, edits and saves included) and `npm run dev` in `app/`, then open http://localhost:1420. `.claude/launch.json` has both.
- Organiser tests: `.\cargo.cmd test -p pa5x-engine --test organiser` (a synthetic set for every command and
  for Save As; on the real set, a no-change rewrite that must be byte-identical and a swap that must patch only
  selection bytes). They write under `target/tmp` and clean up.
- Import tests: `.\cargo.cmd test -p pa5x-engine --test import` (two small sets with samples: banks, numbering,
  copies, import with minimal sample copy, the limit guard; on the real set, one style imported into a small set).
- Cleanup tests are in the same file (delete, the two cleanup options, repairs). The real-set one leaves the
  cleaned RAM.KMP in `target/tmp/cleanup-real`; `python kst/tests/verify_m5.py target/tmp/cleanup-real/RAM.KMP
  <that set>` requires it to be byte-identical to the Python reference's cleanup.
- Nothing personal goes into the repo: no sets, samples, screenshots of real sets, names, serial numbers or local
  paths. Such material lives in `private/` and local settings in `.cargo/config.toml`, both git-ignored.
- In-app drag and drop uses mouse events, not HTML5 drag and drop: Tauri's file-drop handling (needed for
  dropping set folders from Explorer) disables HTML5 drag and drop inside the window on Windows.
- New Set opens an empty scratch set (just the standard folders) under `%LOCALAPPDATA%\PA5X Set Manager\new`;
  it only becomes the user's set with Export as New Set. Scratch sets older than a week are removed.
- The scan cache is in `%LOCALAPPDATA%\PA5X Set Manager\cache` (never inside a set). Bump `CACHE_VERSION`
  in `crates/pa5x-engine/src/index.rs` whenever a scan structure or scanning rule changes.
- UI: `.\dev.cmd` (= vcvars + `npm run tauri dev` in `app/`). Installer: `.\build.cmd` (= `npm run tauri build`),
  which writes `target\release\bundle\nsis\PA5X Set Manager_<version>_x64-setup.exe` (unsigned).
- Work files (`.pa5xwork`, JSON): the source set, the sets items were copied from and the list of commands.
  Opening one opens those sets and replays the commands (`session::open_work`). Never written inside a set.

## Hard rules
1. Never modify a source set; always write a new set folder.
2. Every edit is a command (do/undo/preview/validate); plan → review → write.
3. Minimal changes: unchanged files copied byte-for-byte.
4. Validate before and after writing: entry check values, PCM addresses (KMP sample +115/+116),
   cross-references, limits (incl. preload), PCM headers, all standard folders present.
5. MG (encrypted) content is never touched: chunk-id flag `0x40`; copied byte for byte, never moved, renamed,
   deleted or copied to another set, and sample cleanup is off where it exists (see the format spec, section 12).
6. Proven keyboard facts (don't "fix" these): entry check = CRC MSB-first poly 0xEDB88320 init 0;
   OC31 streams start with a ≥4-byte literal and use only Korg-observed ops; sound bank byte in tag 0
   is the load target; style display name = file name; RAM.KMP keeps the System attribute.
7. UI: professional and conventional (Explorer/DAW-browser style). No gradients, neon, glow or
   decorative animation. It should look like a standard Windows program (decided 2026-11-15): Segoe UI, menu bar, toolbar, Windows blue for selection only,
   green progress bars; amber/red keep their meaning.

# PA5X Set Manager: app brief

*The request: a Pa5X set manager with everything Korg PA Manager (KPM) does, but faster, safer and more conventional to use. Written in the fastest practical language, using all cores. A library organiser, samples, set cleanup (including optional unused-sound removal), merging and importing selected items with drag and drop, the limits respected, minimal changes, sounds, styles and keyboard sets repointed whenever something moves, and conversion from older keyboards soon.*

Decisions so far: Rust, the recommended options in section 9 (changeable later).

---

## 1. Goal

One program that opens any number of `.KST` sets side by side and lets you **organise, clean up, merge, convert and inspect** them. It writes a **new** set the keyboard loads without errors. Every change is planned first, shown, checked and kept as small as possible.

## 2. Language and architecture (decided)

- **Rust.** Native machine code, no runtime or garbage collector, and the fastest practical choice. Parallelism uses `rayon` (all 12 cores), memory-mapped files and zero-copy parsing.
- **Layers:**
  1. `pa5x-format`: readers and writers for every file type.
  2. `pa5x-engine`: the index, reference graph, planner, validator and writer.
  3. The app UI.
  4. A command-line tool. The UI and the command line share the same engine.
- **The verified Python code is the reference.** `kstlib`, `sampledb` and `kbd2style` are proven on a real keyboard. The Rust engine must produce **byte-identical** output on the same inputs, and an automatic test suite compares them across a whole real set.
- **Prerequisite:** install the Rust toolchain (rustup) plus Microsoft's C++ build tools (or the smaller GNU toolchain).

## 3. Speed targets (a 1.7 GB, 39k-sample set)

| Operation | Target |
|---|---|
| First full scan (index, reference graph, memory, problems) | under 1 s |
| Re-open an unchanged set (cached) | under 0.2 s |
| Plan any merge, cleanup or move | under 0.2 s, with no disk writes |
| Write a set | disk speed. Unchanged files are copied as-is, in parallel; only touched files are rebuilt |
| Interface | never freezes. Long jobs show progress and can be cancelled |

## 4. Interface: conventional, like a file manager

- **Two-pane layout**, like Windows Explorer or Total Commander. Your set on the left, any other set on the right, or several sets as tabs.
  - Each pane has a **tree of categories and banks**: Styles, Keyboard Sets, Pads, Sounds, Drum Kits, Multisamples, Samples, SongBook.
  - Next to the tree is a **list of the bank's items**: sortable columns, icons, multi-select.
- **Drag and drop everywhere:**
  - Drag items from the right set onto a bank or slot on the left to import them, with everything they need.
  - Drag within a set to move or reorder.
  - Hold Ctrl while dragging to copy instead of move.
  - Drop `.KST` folders, `.stg` / `.ksc` / `.pcg` files and `.wav` files from Windows Explorer onto the app.
- **Standard controls:** menus, a toolbar, right-click menus, Cut / Copy / Paste, Delete, Rename (F2), Select All, keyboard shortcuts, and **Undo / Redo** for every edit before saving.
- **Properties panel** for the selected item:
  - Details, plus **what it uses** and **who uses it**, as clickable links.
  - Memory cost and a preview.
- **Status bar memory meter** with a live bar for each limit (samples, sample size, preload, multisamples, PCM files). It goes amber at 90% and red when over.
- **Pending changes:** edits are staged, not written. **Save As New Set** shows the full plan, validates it, and writes it.
- **Search and filters** across all open sets (name, type, bank, unused, broken, duplicate).
- Dark and light themes, remembered window layout, and dual-monitor friendly.

### 4.1 Keyboard-style browser (the main view)

Each pane mirrors the Pa5X's own **Select** screens, so what you see is where things will be on the keyboard. Use the keyboard's own terms and behaviour from `kst/PA5X_CONVENTIONS.md`:
- **Tile View** / **List View** (the keyboard has both, via "Show as List").
- Groups **Factory / Local / User / Drives** (Sounds: Factory / Legacy / GM/XG / Local / User).
- A **Locate** button that jumps back to the selected item's folder.
- Empty sound slots shown as **`---`**.
- Alphabetical order when a bank has no custom order.
- The **No / Yes / Yes to All / Cancel** overwrite prompt.

- **Type tabs** across the top: Style · Keyboard Set · Pad · Sound (plus Drum Kit). Each tab remembers its own position.
- **Group buttons**: Factory / User (Sounds also show Legacy and GM/XG). Factory is shown read-only, for reference and for remapping.
- **Left column: folders (banks / categories)** as a 2-column grid of buttons, 12 per page, with up / down paging. This matches the keyboard's upper level.
- **Right area: items** as a **2-column × 6-row grid = 12 per page**, in keyboard order. Pages 1, 2, 3… are buttons along the bottom.
  - The order comes from `metadir.json` for styles, keyboard sets and pads, and from the **slot number** for sounds and drum kits. Empty sound slots show as empty cells.
- **Current path** at the bottom (for example `User › My Styles › page 2`). Empty states have no Root / Up clutter.
- **Drag and drop in this grid:**
  - **Into a cell:** place the item exactly there.
    - Styles, keyboard sets and pads: reorder (rewrites `metadir.json`).
    - Sounds: move to that slot. Dropping onto an occupied slot **swaps**, and every reference is repointed automatically.
  - **Onto a folder button:** move it into that bank.
  - **Onto a page button:** hover to flip pages while dragging.
  - **From the other pane:** import, with everything the item needs.
  - Hold Ctrl to copy. Multi-select with Ctrl / Shift.
- **A List view toggle** switches the same pane to the sortable details table (size, uses, used-by, status) for power-user work. The grid and the list are two views of the same data and selection.
- **Look:** the keyboard's *layout*, rendered in this app's own neutral style (section 4a).
  - Not the Korg skin: no red bars, no photo tiles, no copied Korg artwork.
  - Tiles are big: an icon square (our own monochrome line icon) and the name in large type. Sound tiles also carry the small bank and program number in the corner (for example `121.66.123`). Nothing else: no type badges, no technical lines. Counts, tempo, unused and problem marks belong in the details panel and List View.
  - Tiles and text scale with the window.
- **New Set** starts an empty set (the standard folders only) to fill from another set; it is written by Save As New Set like any other. Dragging a whole bank button to the other set's browser copies the bank: into the bank of the same name, made if it is missing, with names, order and icons as they were.
- **Conveniences:** recent sets (start page and toolbar), Find in the active set (Ctrl+F, across all types), the set's name and an unsaved-work mark in the title bar, a question before the window closes with unsaved work, and after a save: Open the Saved Set / Show in Explorer.
- **Windows-program layout** (2026-11-15, replacing the keyboard-skin look): menu bar (File, Edit, View, Tools, Help), a toolbar of icon buttons, a left panel with the five type buttons (Styles, Keyboard sets, Pads, Sounds, Drum kits) and the banks of the chosen type, the items on the right as Tiles (12 per page in keyboard order, position number and name only) or Details (columns), memory as progress bars, a status bar. Windows light and dark colours; blue for selection only. **Copy from set** on the toolbar opens a quick menu of recent sets plus Browse, and the chosen set opens in its own window beside yours.
- **Your set and the set you copy from** (2026-11-14; replaces the symmetric "second set"). The main browser is your set, the only one that is ever edited. **Copy from Another Set…** opens a second set beside it under an amber "Copy from" band: select items there and press **Copy Selected**, or **Copy Bank**, or drag them across. Copying goes one way; nothing in the other set can be changed.
- **Save Work / Open Work.** Work in progress is saved to a small `.pa5xwork` file (which sets, which steps) and reopened later; once it has a file, every change is saved as it is made. **Export as New Set** is what writes a set folder for the keyboard.
- **Colour** (2026-11-14; replaces "neutral greys, one accent" in 4a): each type has its own colour for its button, icons and selection; the toolbar is a dark bar with the export button filled; amber marks the set being copied from. Still no gradients, glow or animation.
- **One browser fills the window.** The second set opens as a side pane only when there is one (or with the toggle). The details / problems panel is collapsible and starts collapsed.

## 4a. Visual design: a professional tool, not a showcase

The model is a serious desktop tool: Windows Explorer, Visual Studio, Reaper, a DAW's browser. It is **not** a landing page.

- **No** gradients, neon, glow, glassmorphism, animated backgrounds, oversized rounded cards, or emoji in the interface.
- **Palette:** calm surfaces, with **a colour per type** (style, keyboard set, pad, sound, drum kit…) used for that type's button, icons and selection, so the eye knows where it is. (Changed 2026-11-14: the all-grey version was hard to look at.) Amber = warning or "copying from", red = error / over limit, green = OK.
- **System UI font** (Segoe UI on Windows) at normal desktop sizes (9–10 pt), plus a monospace font for hex, IDs and sizes.
- **Dense and readable:** compact rows (22–24 px), aligned columns, right-aligned numbers, clear headers. Fits a lot on screen without clutter.
- **Standard widgets** behaving the standard way: menu bar, toolbar with plain monochrome icons and tooltips, splitters, tree + list views, tabs, status bar, modal dialogs only for confirm and plan.
- **Light and dark themes** from the same neutral token set. Follows the Windows setting by default.
- **Accessible:** full keyboard navigation, visible focus, sufficient contrast, every icon labelled.
- **Motion:** none, except progress indicators.

## 4b. Extensibility: built to grow

- **Format layer is pluggable:**
  - A `KeyboardModel` trait (Pa5X now; Pa4X, older Pa5X formats and Pa5X MG later), each supplying its readers, writers, limits and bank layout.
  - Adding a model doesn't touch the engine.
- **Item types are modules:**
  - Each type (style, keyboard set, pad, sound, drum kit, multisample, sample, SongBook entry) implements one `Item` interface: identity, references out, references in, size and memory cost, copy and serialise.
  - New types plug in without changing the organiser, merge or cleanup code.
- **Every edit is a command** (`MoveSound`, `ImportItems`, `RemoveUnused` and so on) with do, undo, preview and validate.
  - The UI, command line, undo history and batch scripts all use the same commands.
  - A new feature means a new command.
- **Validation rules are a list of checks** (check values, addresses, references, limits, headers, folders). A new rule is one function.
- **The UI talks to the engine through a narrow, typed API.** The UI toolkit could be replaced later without rewriting the engine.
- **Tests:**
  - Every format module has round-trip tests against the real backup and parity tests against the Python reference.
  - Every command has plan / undo tests.
  - The test suite runs in CI on each change.
- **Project layout:** a Cargo workspace (`pa5x-format`, `pa5x-engine`, `pa5x-cli`, `pa5x-app`), documented module boundaries, and the format spec kept in the repo as the single source of truth.

## 5. Features: KPM parity, then better

✅ = parity with KPM. ⭐ = better than KPM or not in KPM at all.

### 5.1 Sets, merging and importing
- ✅ Open, edit, mix and combine sets; multi-select; Select All; cut / copy / paste / swap / delete / rename.
- ✅ Importing an item brings in its sounds, multisamples and samples automatically.
- ✅ Copy options: skip missing user sounds, mute parts whose sound is missing, skip silent parts, remap to factory sounds.
- ✅ Bank operations: swap and reorder banks, group copy of whole banks.
- ⭐ **Minimal merge:**
  - Anything already present (identical bytes or the same sample ID) is reused, never duplicated.
  - Only the samples actually needed are copied.
- ⭐ **Safe placement:**
  - The original bank and slot are kept when **truly free**: empty **and** not pointed at by any style or keyboard set.
  - Otherwise the first truly free slot. Every reference is rewritten to the final slot.
- ⭐ **Limit guard:**
  - Every plan shows memory before and after (samples, size, **preload**, multisamples, PCM files, slots).
  - It refuses to exceed any limit and suggests what to drop.
- ⭐ Foreign items are restamped with your keyboard's build (`Z105A ORT v1.4.3`), which avoids "unlinked" errors.
- ⭐ The source set is never modified, and every write is validated twice (before writing and after re-opening).

### 5.2 Library organiser
- ✅ Manage styles, keyboard sets, pads, sounds and drum kits in one place; global Sound ReMap.
- ⭐ **Automatic repointing:**
  - Move, swap or copy a sound or drum kit, and every style track, the style's 4 built-in keyboard sets and pads, every keyboard set and every pad that uses it is updated.
  - One undoable step.
- ⭐ Rename, reorder and move styles, keyboard sets and pads with correct `metadir.json` and file-name handling. (Tested on the keyboard: the display name is the file name.)
- ⭐ **Auto-numbering** for styles, keyboard sets and pads (not sounds, which have slots). People prefix names like `001 Adani` to control the order.
  - **Per bank, optional:** "Number names by position". After any reorder, move or import, the prefixes are rewritten to match the order (`001 `, `002 `…).
  - The width (2 or 3 digits) and separator (space, `-`, `.`) are configurable.
  - Existing prefixes are recognised and replaced (e.g. `024 galbi` → `004 galbi`), not stacked (`004 024 galbi`).
  - **"Remove numbers"** strips them again.
  - Numbering is a normal command: previewed, undoable, written as file renames + `metadir.json`.
  - Respects the keyboard's name length and keeps names unique within the bank.
- ⭐ "Where used" works both ways for every item, and the jump between them is one click.

### 5.3 Styles
- ✅ Style properties: sounds per track, settings, size, reports; check for empty tracks.
- ✅ Copy, delete or move a variation or a track between styles and pads.
- ✅ MIDI export (style, variation, track) and MIDI import into tracks.
- ✅ A preview player for styles and pads, using the set's own sounds where possible.
- ⭐ **Element flow:** loop any element, choose what plays next, edit sync settings. (Tested: Loop −1/−1 makes endings loop.)
- ⭐ **Keyboard Set → Style converter:** for playing Acc tracks from an external keyboard, with correct per-track insert FX.

### 5.4 Sounds and drum kits
- ✅ Sound browser, duplicates, unused sounds, where-used, memory per bank, drum kit key view with unreferenced keys flagged.
- ✅ Create a new empty sound, keyboard set or pad.
- ⭐ Content-based duplicate detection: the same sound under different names or slots.

### 5.5 Samples and multisamples
- ✅ Sample manager: list, sort (mono/stereo, preload, rate, compressed), filters (normal, compressed, unreferenced), auto-play, WAV export, reports (TXT / CSV).
- ✅ Import WAV / AIFF (16- and 24-bit, mono and stereo) and KMP / KSF; trim silence; convert the sample rate; stereo ↔ L/R split.
- ✅ Multisample editor: zones, root keys, add, delete, replace; drag zones; build a multisample from WAVs automatically.
- ✅ Drum kit from WAVs, with round-robin layers.
- ⭐ Stereo L/R pairs are shown and handled as one sound.
- ⭐ Preload cost shown per sample and per multisample, which is the limit you hit first.

### 5.6 Cleanup
Each option is a checkbox with a full preview (what goes, what it frees) before anything is written.
- ✅ **Unused samples, multisamples and drum samples:** nothing references them. *On by default.* Use the keyboard's own wording ("Not assigned to any Sound (+Samples/Drum Samples)", "Not assigned to any Multisample/DrumKit").
- **Output semantics, from the manual:**
  - Loading a whole KST that contains a PCM folder **replaces all User Samples** on the keyboard.
  - So a cleaned or merged set is a complete set, meant for **Load All**. The plan dialog says so, and recommends **Replace All**.
  - Writes are atomic: build in a temporary folder and rename at the end, as the keyboard does when saving.
- ✅ **Unused sounds and drum kits (optional, off by default).** These are user sounds that **no** style track, style built-in keyboard set, style pad, keyboard set, pad, or SongBook entry points at. They're shown as a list you can untick individually. Their samples are freed only if nothing else uses them.
- ✅ Delete an item together with the sounds and samples only it used.
- ⭐ **Duplicate samples** merged into one, with all zones repointed.
- ⭐ **Repairs:** fix sample addresses, re-seal check values, clear or report references to empty slots, flag damaged sample headers.

### 5.7 Conversion (soon)
- ✅ Older sets → Pa5X: Pa4X `.SET`, then older Pa5X formats (format-5 sample maps, 24-byte sound directories). The readers are designed in from day one.
- ⭐ Batch conversion with a report of what couldn't be converted.

### 5.8 Reports and inspection
- ✅ HTML / TXT / CSV reports for a set, styles, drum kits and samples.
- ⭐ **Problems panel** (live): broken references, empty-slot references, check-value errors, address mismatches, missing audio, foreign build stamps, over-limit warnings.
- ⭐ **Set compare:** what's in A but not in B, and what differs.

### 5.9 Explicitly better than KPM overall
Speed (multi-core, cached), never touching the source, plan-then-write with undo, double validation, automatic repointing everywhere, preload-aware limits, and a conventional two-pane drag-and-drop interface.

## 6. Rules every write follows

1. **Never modify a source set.** Output always goes to a new set folder.
2. **Plan → review → write**, with undo/redo until saved.
3. **Minimal changes:** untouched files are copied byte-for-byte; touched files change only the entries involved.
4. **Validate twice:**
   - check values, sample addresses, every cross-reference, limits and PCM headers;
   - every standard folder exists, even when empty.
5. **Keep keyboard conventions:** the System flag on `RAM.KMP`, bank bytes matching their bank, file names as display names, and dates restamped on copied items.

## 7. Build order (milestones)

| # | Milestone | You can |
|---|---|---|
| M1 | Format engine in Rust + parity tests against the Python code | (internal) |
| M2 | **Library viewer**: two panes, tree and lists, properties, where-used, memory meter, problems | browse and inspect sets faster than KPM |
| M3 | **Organiser**: drag and drop within a set, rename / move / reorder, sound moves with automatic repointing, undo, Save As | reorganise a set |
| M4 | **Merge / import** from other sets with drag and drop, minimal copy, limit guard | combine sets |
| M5 | **Cleanup** (including optional unused sounds) and repairs | slim and fix sets |
| M6 | **Samples**: manager, WAV export and import, multisample and drum kit builders | work with samples |
| M7 | Styles extras: element flow, track and variation copy, MIDI import / export, preview player | edit styles |
| M8 | **Conversion** from older keyboards | bring in old sets |

Each milestone ends with small tests on a real keyboard (see TEST_PLAN.md) before the next one starts.

**Deferred to the end of the project** (decided 2026-11-12, after the M3 keyboard test passed):
- **Everything SongBook-related:** following SongBook entries in the uses / used-by graph, repointing them when a sound moves or a style is renamed, and SongBook in cleanup's "unused" rule. Until then SongBook is listed read-only and the Save As plan says it is not followed.
- **Everything global-settings-related (`SETTINGS/SETUP.GBL`):** Favorite Keyboard Sets, the startup style, rewriting their paths after a rename or move, and the Save As plan warning for them (written in M3, never seen firing in a test).
- Dropping set folders from Explorer onto the window is low priority; opening through the dialog is enough.

## 8. Not in scope (yet)

Full sound parameter editing (filters, envelopes, effects), a style event editor, MG-encrypted style contents, Kronos import.

---

## 9. Open options to choose

### 9.1 UI toolkit (Rust)

| Option | Feel | Notes |
|---|---|---|
| **A. Tauri 2** *(recommended)* | Conventional desktop window built with web tech: trees, tables, drag and drop, context menus | Fast, small `.exe` (~10 MB). Uses Windows' built-in WebView2. Easiest way to get a polished, conventional UI. |
| B. Slint | Native-looking widgets (Fluent style) | Fully native rendering. Fewer ready-made complex widgets (tree tables, drag and drop take more work). |
| C. egui | Tool-style UI | Very fast to build and very fast to run, but looks less conventional. |

### 9.2 Platforms
- **A. Windows only** *(recommended to start)*. Tauri also allows macOS later.
- B. Windows + macOS from day one.

### 9.3 Placement when merging
- **A. Keep the original slot if truly free, else the first truly free slot** *(recommended)*
- B. Always pack into the first free slots.
- C. Ask every time.

### 9.4 Same name, different content
- **A. Keep both and name the new one "Name(1)"**, as the keyboard does *(recommended)*
- B. Ask each time.
- C. Replace the existing one.

### 9.5 Output location for Save As New Set
- **A. Next to the source: `<set> (edited YYYY-MM-DD).KST`** *(recommended)*
- B. Always ask.
- C. A fixed output folder.

### 9.6 Interface language
- **A. English first, translation-ready** *(recommended)*. KPM offers 30 languages; ours can add them later.
- B. English + Arabic at launch.

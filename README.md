<img src="assets/freethekst.png" alt="Free the KST" width="96">

# PA5X Set Manager

A fast, careful set manager for the **Korg Pa5X**: open, organise, merge and clean up `.KST` sets on a PC. Written in Rust.

> **Status: early.** It works and has been tested on a real Pa5X, but it isn't finished. Always keep a backup of your set.

This is an independent community project. It is not affiliated with, endorsed by or supported by Korg.

![The main window with a made-up demo set](docs/img/home.png)

## What it does today

- Opens full `.KST` sets (developed against one with 39,000+ samples)
- Shows styles, keyboard sets, pads, sounds and drum kits, and what uses what
- Moves, renames, renumbers, copies and deletes items, and repoints every style, keyboard set and pad that used them
- Copies items from another set, with exactly the sounds and samples they need
- Finds problems and removes samples nothing uses
- Shows sample memory and preload against the keyboard's limits
- Undo and redo for every edit, and work files to continue later

**It never changes your original set.** Every save writes a new set folder, which is checked before it counts as done.

## Not done yet

- SongBook entries and global settings (favourites, startup style) are not updated when an item they point to moves
- Conversion from older keyboards
- Sound editing; the format notes cover part of the sound and drum kit parameters

## What it will not do

- Open, decrypt or convert protected (MG) content. Encrypted items are kept exactly as they are and can't be copied out.
- Include Korg's factory sounds or samples, or anyone else's.

## Download

**[Download page](https://freethekst.github.io/pa5x-set-manager/)** with the Windows installer and photos, or go straight to the [releases](https://github.com/freethekst/pa5x-set-manager/releases). Test builds of the latest code are under [Actions](https://github.com/freethekst/pa5x-set-manager/actions/workflows/installer.yml) (you need to be signed in to GitHub).

The installer isn't code-signed, so Windows SmartScreen may warn about it. `SHA256SUMS.txt` lets you check that the download is intact.

## Build

You need Windows, Rust (stable, MSVC), the Visual Studio 2022 C++ Build Tools, Node.js and WebView2.

```powershell
cd app
npm install
npm run tauri dev
```

The command-line tool, on a set of your own:

```powershell
cargo run --release -p pa5x-cli -- scan "D:\MySet.KST"
```

See [CONTRIBUTING.md](CONTRIBUTING.md) for tests, and for what to do if `cargo` can't find the linker.

## Layout

| Path | What it is |
|---|---|
| `crates/pa5x-format` | Readers and writers for the file formats |
| `crates/pa5x-engine` | Index, reference graph, edits, validation, writer |
| `crates/pa5x-cli` | Command-line tool (`pa5x`) |
| `app/` | Desktop app (Tauri 2 and React) |
| `kst/PA5X_SET_FORMAT.md` | **The `.KST` format, as far as it is known** |
| `kst/*.py` | Python reference tools; the Rust output must match them byte for byte |
| `kst/demo_set.py` | Makes two small made-up sets, for trying the app without a Pa5X |
| `docs/` | The download page |
| `kst/TEST_PLAN.md` | What has been confirmed on a real keyboard, and what hasn't |

## Helping

Useful right now: Rust developers, people who know Korg's file formats, and Pa5X owners willing to test with a backup at hand. Start with [CONTRIBUTING.md](CONTRIBUTING.md).

AI tools (mostly Claude) are used heavily in this project, for the code and the format research. The rule that keeps it honest: a claim about the format is checked against real sets or a real keyboard, or it is marked as a guess.

## Licence

[GPL-3.0-or-later](LICENSE). Korg and Pa5X are trademarks of Korg Inc.; the names are used only to say what this software works with.

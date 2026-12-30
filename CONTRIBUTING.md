# Contributing

## Ground rules

1. **Never post sets, styles, sounds or samples** in issues or pull requests. Most of them belong to someone. Describe the problem, or build a small synthetic example like the ones in `crates/pa5x-engine/tests`.
2. **No personal data:** no serial numbers, names, local paths, or screenshots that show someone's library.
3. **No help with protected content.** Issues and code for decrypting or unlocking MG or copy-protected material will be closed.
4. **Only contribute what you may.** Don't paste code or text from other tools unless its licence allows it.
5. **A source set is never modified.** Every write goes to a new folder and is verified.
6. **Say how you know.** In the format notes, mark each claim as checked on real files, confirmed on a keyboard, or a guess.

## Building

Windows, Rust (stable, MSVC), Visual Studio 2022 C++ Build Tools, Node.js, WebView2.

If plain `cargo` can't find `link.exe`, use the wrappers in the root folder, which load the build environment first: `.\cargo.cmd test --workspace`, `.\dev.cmd` (app in development mode) and `.\build.cmd` (installer).

## Tests

```powershell
cargo test --workspace
```

Most tests build small synthetic sets, so they run anywhere. The parity tests also need Python 3 (`PA5X_PYTHON` picks the interpreter). Tests on real sets are skipped unless these are set:

| Variable | Points to |
|---|---|
| `PA5X_TEST_SET` | A full backup of your own Pa5X (`.KST` folder) |
| `PA5X_TEST_SET_MG` | Sets with encrypted content, separated by `;` |
| `PA5X_TEST_SET_OLD` | A set in the older Pa5X format |
| `PA5X_TEST_SET_MERGED` | A set that mixes encrypted and normal content |
| `PA5X_TEST_WAV` | A WAV the Python tools exported from the first PCM file of `PA5X_TEST_SET` |

You can set them in `.cargo/config.toml` under `[env]`; that file is git-ignored. The sets are only read. **Some of these tests name items or counts from the original development sets**, so on another set a failure may only mean the set is different. Making them general is a welcome first contribution.

GitHub runs the tests on every pull request.

## Releasing (maintainers)

1. Set the new version in `app/src-tauri/tauri.conf.json`, `Cargo.toml` and `app/package.json`, and commit it (with the updated lock files).
2. Push a tag with the same version, for example `v0.2.0`.
3. GitHub builds the installer and puts it on a **draft** release. Install it, try it, edit the notes, then publish.

## Testing on a keyboard

- Back up first: Save All to a USB drive, and keep a second copy.
- Load All replaces the samples in the keyboard. Load single sounds if you only want to add something.
- Report the OS version, what you loaded, what you expected and the exact message.

`kst/TEST_PLAN.md` lists what is still open.

## Licence

Contributions are accepted under GPL-3.0-or-later, the licence of the project.

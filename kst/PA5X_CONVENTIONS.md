# Pa5X conventions the app must follow

From the **Pa5X User Manual v1.4 (English)**. Page numbers are the manual's printed numbers. This complements `PA5X_SET_FORMAT.md`, which describes how files are stored, while this describes how the keyboard presents and treats them. Where the manual and a keyboard test disagree, the test wins.

## 1. Select windows (the model for our main view)

- Every Select window has **Groups** (Factory / Local / User / Drives), **Type**, an **upper level of folders** (categories / banks) on the left, the **current directory** of items on the right, **pages**, a **current path**, and a **Locate** button that jumps back to the selected item's folder (pp. 65–67, 92).
- **Two view modes:** *Tile View* (default; big tiles) and *List View*, toggled by "Show as List" in the page menu (pp. 66–67, 108). Our grid + list toggle mirrors this; use the same names.
- **Sound groups:** Factory, Legacy, GM/XG, Local, User (p. 108).
  - Factory = modern Pa5X sounds. Legacy = older Pa-series compatibility. GM/XG = MIDI-song compatibility. Local = country / add-on data. User = editable.
- **Groups and protection** (p. 93):
  - Factory and Local can't be overwritten or modified, so SongBook Entries always find their linked resources.
  - User can be saved, modified and overwritten. User Keyboard Set and Pad **categories can be renamed**.
  - Drives = user elements accessed as ordinary files.
- **Type labels** on the keyboard: KBDSET, STYLE, SONG, PAD, CHSEQ, MIC PSET… (p. 67).

## 2. Order, rearranging, icons, names

- **Default order is alphabetical.** The user can **rearrange** User Styles, Pads, Keyboard Sets and Chord Sequences freely; Factory and Drive elements can't be rearranged (p. 773).
  - The free order is what `metadir.json` stores. A bank without `metadir.json` is shown alphabetically.
- **Renaming a bank or creating one may re-sort the banks alphabetically**, depending on the type of data (pp. 777, 780).
- **Element icons:** a User element's icon can be replaced from a fixed list (pp. 774–775). The icon is stored in the bank's `metadir.json`, as an `"icon"` key on the file's entry (e.g. `"icon":"sknIcoStyle_Dance3"`); 4 banks of the backup have some. The organiser carries it along when a file is renamed or moved.
- **Rename** works on User files and folders only (p. 776). Renaming a Style or Keyboard Set changes the file name (confirmed on the keyboard: the display name = the file name).
- **Characters:** the language setting changes which characters the virtual keyboard offers; some characters are only allowed in SongBook Entry names (p. 490). Unicode names are possible (KPM supports Unicode renaming on Pa5X).

## 3. Capacities and limits

| What | Limit | Page |
|---|---|---|
| User Sounds | 1,536 (12 banks × 128) | 1935 |
| User Drum Kits | 768 (6 banks × 128) | 1935 |
| User Sample memory | 4 GB stored (≈ 8 GB of linear audio when compressed) | 1174, 1936 |
| Insert effects | **Keyboard tracks: 3** · **Style / Song: 10** · Master FX: 3 | 1935 |
| Per style | 8 tracks, 4 Keyboard Sets, 4 Pads; elements: 3 Intros, 4 Variations, 4 Fills, 1 Break, 3 Endings | 1936 |
| Pads playing at once | 4 per Player | 194 |
| SongBook Entry number | up to 9,999 | 306 |
| Sample length when recording | 21.8 s | 1164 |
| Sound oscillators | up to 24 | 1070 |

The memory page shows Samples, Samples Size, Preload Buffer Size, Drum Samples and Multisamples (p. 1174). Our meters use the same names.

## 4. Samples

- The **sample list columns** are #, Name, **Comp** (compressed), **Prot** (copy-protected: needs the protection key at power-on) and **Prel** ("Play from Preload Buffer": loaded entirely into RAM, can't be compressed) (p. 1159).
  - The app must never strip or alter protection. Treat protected samples as opaque.
  - *Open question: how Prel samples count towards the preload figure (our formula matches the reference set to 0.02 MB, so it probably has none or few).*
- **Compression** is chosen when saving a sample (p. 1175).
- **The keyboard's own cleanup** (Sample Edit > Multisample > Delete, pp. 1190–1191). Our cleanup options should use the same wording:
  - *Selected [n]* (plus *Delete Unassigned Samples*);
  - **Not assigned to any Sound (+Samples/Drum Samples)**: removes "unlinked" multisamples, samples and drum samples;
  - **Not assigned to any Multisample/DrumKit** (from the Sample Delete dialog): samples only;
  - *All Multisamples*; *All Samples, Multisamples, Drum Samples*.
- **Freeing memory:** the manual recommends importing single multisamples to avoid filling memory (p. 1160).

## 5. Load and Save semantics (critical for what our output sets do)

- **Load / Save scope:** a whole KST, one type of data, one bank, or single files (multi-select with Shift) (pp. 731–735, 747–755).
- **Merge vs Replace All:**
  - **Replace All** deletes all existing User files of that type before loading.
  - **Merge** (the default) keeps them. Only **files with the same name** are replaced.
  - The same rule applies when saving into an existing KST (pp. 734, 744, 755).
- **Loading a KST folder that contains a PCM folder deletes ALL User Samples in memory.** To add samples without losing the existing ones, load **individual Sounds** instead (p. 736).
  - Merging samples from several sources is officially done by: Load All of one set → load single Sounds from others → Save All (p. 736).
  - So: a set produced by our app's merge is a **complete** set meant for Load All, and the plan dialog must say so.
- **Interrupted sample load** (memory or sample-count limit reached): everything just loaded is removed; what was already in memory stays (p. 736).
- **Interrupted save** (disk full): a new KST is removed, and an overwritten KST is restored. **Saving is atomic.** Our writer must be too: write to a temporary folder and rename at the end.
- **Overwrite prompt** when pasting duplicates: **No / Yes / Yes to All / Cancel** (p. 765). Use the same choices.
- **Rigid banks** (Sounds, Mic / Guitar presets, MIDI presets) can be pasted only into **empty locations, shown as `---`** (p. 761). Show empty sound slots as `---`.
- **Cut** is allowed only on User data, and is restricted inside KST folders to protect their structure (pp. 756–762).
- **Creating folders vs banks** (p. 779): folders are generic; banks are typed containers for Pa5X data.
- **Copy / Swap KbdSet** between Styles and SongBook Entries (pp. 766–772): copy one or all of the 4 Keyboard Sets, or swap two positions. A candidate organiser feature.

## 6. Pa4X → Pa5X conversion (the keyboard's own; the model for our conversion feature)

pp. 737–746.
- **Converted:**
  - User Sounds, Drum Kits and Samples; Keyboard Sets; Styles and Pads, including Chord Sequences saved in Styles;
  - the SongBook, with Sounds, Styles and Mic / Voice presets remapped to equivalents;
  - SongBook links to MID / MP3 / TXT, which are relinked by path.
- **Not converted:** Global / Settings, MIDI Presets, QT Scale Presets, Maxx Presets, User Voice Presets.
- Localised (Musikant / **Oriental**) sounds may be missing when converting on an International model.
- The output is a **new KST** plus **`ConvertReport.txt`** listing problems. Missing SongBook resources show a **`#`** before the entry name.
- **Our conversion must:** write a new KST, write a report, mark missing links, and never touch the source.

## 7. SongBook and links

- SongBook Entries link Styles, Keyboard Sets, Pads and so on, plus MID / MP3 / TXT **files by path**. Renaming a drive or moving files breaks those links (pp. 738, 782).
  - This is why Factory / Local can't be changed.
  - For our app: renaming or moving a **User** style or keyboard set may break SongBook entries that point at it. Until a keyboard test settles how entries refer to styles, **treat SongBook as a "used by" source and repoint it**.
- **Favorite Keyboard Sets** (11 buttons) are assigned in *Settings > Controllers > Keyboard Set Favorites* (pp. 116–117), so a global setting references keyboard sets. They are stored **by path** in `SETTINGS/SETUP.GBL` (`C:\STARTUP\ALL\KEYBOARDSET\USER\<bank>\<file>.ksc`), and so is the startup style; see `PA5X_SET_FORMAT.md` §9. Renaming or moving such a file breaks the link; the app warns in the Save As plan and does not rewrite the setting yet.
- **Style to Keyboard Set (STS):** each Style and SongBook Entry carries 4 Keyboard Sets, recalled when the function is on (p. 84).

## 8. Small things

- The internal drive is named `KORG DISK` and can't be renamed (p. 782).
- Disks are FAT32 (p. 781). Mind path lengths and FAT-invalid characters in names (`\ / : * ? " < > |`).
- Object Info shows size, path, modification date and **protection status** (p. 783). Our properties panel should too.
- The keyboard can check drives for damaged data (Device Info, p. 784).

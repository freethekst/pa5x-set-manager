# Korg Pa5X `.KST` set format: reverse-engineering notes

These notes come from studying sets saved by a real Pa5X, mostly one large keyboard backup (1.7 GB, 39,192 samples), called **the reference set** or "this backup" below. The set itself is not part of this repository. "Verified" means checked against every file in that set, not just a few samples.

This is an independent project, not affiliated with or endorsed by Korg. Nothing here describes how to open encrypted content.

**Status:**
- Every binary file in the set (1,436 files) is parsed and rebuilt byte-for-byte. This is verified.
- Every compressed chunk (2,441) decodes, with the size and checksum checked. This is verified.
- The full chain style → sound → multisample → sample → PCM audio is mapped and cross-checked.

Code lives next to this file: `kstlib.py` (library), `test_roundtrip.py`, `analyze_set.py`.

---

## 1. The set is a folder, not a file

A `.KST` set is a directory. Each subfolder holds one resource type:

| Folder | Files | Format | What it is |
|---|---|---|---|
| `STYLE/<bank>/` | 480 × `.stg` | Tree | Styles |
| `KEYBOARDSET/<bank>/` | 438 × `.ksc` | Tree | Keyboard sets (the former "performances") |
| `PAD/<bank>/` | 245 × `.pdc` | Tree | Pads |
| `CHORDSEQUENCE/` | `.csc` | Tree | Chord sequences |
| `SOUND/` | `USER01..12.PCG`, `USERDK01..06.PCG` | KORF | User sounds and user drum kits (one file per bank) |
| `MULTISMP/RAM.KMP` | 1 | KORF | Every user multisample, drum sample and zone, plus the sample table |
| `PCM/RAMnn.PCM` | 231 | KORF | Raw sample audio (39,192 samples, 1.6 GB) |
| `SONGBOOK/` | `SONGDB.SBD/BANKnn.SBD`, `LISTDB.SBL` | KORF | SongBook entries and lists |
| `SETTINGS/` | `SETUP.GBL`, `My Setting.ksc` | KORF / Tree | Global settings |
| `MIDIPRESET`, `MATRIXPRESET`, `QTPRESET`, `MAXXAUDIOPRESET` | 1 each | KORF | Presets |

**Bank folders and ordering.** Each bank folder (and each type root) has a `metadir.json` that lists its subfolders or files in display order:

```json
{ "files": [ { "file": "01- My Style.stg" }, ... ] }
{ "subdirs": [ { "dir": "My Styles" }, ... ] }
```

- Reordering styles means rewriting this JSON.
- `FAVORITE01` has no `metadir.json`, so the keyboard must fall back to a default order.
- Illegal filename characters are percent-escaped (`Grand Piano Ped%2A.ksc` is `*`).

---

## 2. Tree format (styles, keyboard sets, pads, chord sequences)

This is a simple nested container. All integers are big-endian.

```
Root   "Root\0"  u16 version(0x0100)  u32 size   <children...>
Branch "Branch\0" name "\0"           u32 size   <children...>
Leaf   "Leaf\0"   name "\0"           u32 size   <raw bytes>
```

Leaves are always one of two things:
- A Standard MIDI File (`*.mid`).
- A UTF-8 XML descriptor (`StageDescription.xml`, `SessionDescription.xml`, `SceneDescription.xml`, `ClipDescription.xml`).

You can edit the MIDI and XML with normal tools and then rebuild. **Tree files have no checksums.**

### 2.1 Style (`.stg`) layout

```
Root
├─ Main.ssn/                       (Session: the style "stage")
│  ├─ SongStyle1.scn/              (Scene that holds the style itself)
│  │  ├─ <StyleName>.stc/          (StyleClip: the actual style)
│  │  │  ├─ Main.ssn/
│  │  │  │  ├─ Intro1.scn/ Intro2.scn/ CountIn.scn/ Var1..4.scn/ Fill1..4.scn/
│  │  │  │  │  Break.scn/ End1..3.scn/      (style elements, only those that exist)
│  │  │  │  │   └─ Bass.pdc/ Drum.pdc/ Perc.pdc/ Acc1..5.pdc/   (one per track)
│  │  │  │  │        ├─ Main.mid           (the pattern; track 0 = sound setup)
│  │  │  │  │        └─ ClipDescription.xml (NTT/NTR, key range, chord table, guitar mode...)
│  │  │  │  │   └─ SceneDescription.xml   (track list + time signature)
│  │  │  │  └─ SessionDescription.xml     (element → role number, track roles)
│  │  │  ├─ MFX.mid                       (style FX setup as Korg SysEx)
│  │  │  └─ ClipDescription.xml           (tempo, initial element, track routing, chord follow)
│  │  ├─ <pad>.pdc/ ×4                    (the 4 pads stored with the style)
│  │  ├─ <name>.ksa/                      (KeybSetArray: the 4 Style Keyboard Sets)
│  │  │   └─ ks1..ks4/<KbdSet>.ksc/  Lower.mid Upper1..3.mid MFX.mid ClipDescription.xml
│  │  └─ SceneDescription.xml
│  └─ SessionDescription.xml
└─ StageDescription.xml             (global tempo in µs/quarter, track mutes, pad routing)
```

Older styles (converted ones) store the four keyboard sets as `KbdSet1..4.scn` scenes plus a `PadSet1.scn`, instead of using a `.ksa`. Support both layouts.

**Element role numbers** (`SessionDescription.xml` `role=`):

| Role | Element | Role | Element |
|---|---|---|---|
| 0–3 | Var1–Var4 | 8, 9, 12 | End1, End2, End3 |
| 4, 5 | Intro1, Intro2 | 10 | Break |
| 6, 7 | Fill1, Fill2 | 11 | Count-In |
| 13, 14 | Fill3, Fill4 | | |

Track roles 0–9 are Bass, Drum, Perc, Acc1–Acc5, and the last two are Pad/extra.

Some useful XML facts:
- `StageDescription/Tempo value` is in microseconds per quarter note (560747 ≈ 107 BPM).
- `StyleClip/Tempo bpm` holds the same tempo as a plain BPM number.
- `ChordFollow value="262143"` is an 18-bit mask.

### 2.2 How a style track picks its sound (the key link)

Track 0 of every pattern `Main.mid` is a **setup track**. At tick 24 it carries:

```
F0 42 7F 78 06 01 00 01 F7        (Korg setup marker)
Bn 00 <MSB>   Bn 20 <LSB>   Cn <Program>    ← sound selection
Bn 07 vol, 0A pan, 0B expr, 47-4E sound edit, 5B/5D/5E FX sends, RPN pitch-bend range ...
```

Keyboard-set parts (`Lower.mid`, `Upper1..3.mid`) use exactly the same scheme.

**Bank numbers (verified: 24,013 references resolve, names match):**

| Bank Select | Meaning |
|---|---|
| MSB 121, LSB 64–75 | `SOUND/USER01.PCG` … `USER12.PCG`, program = slot 0–127 |
| MSB 120, LSB 64–69 | `SOUND/USERDK01.PCG` … `USERDK06.PCG` |
| MSB 121, LSB 0–63 · MSB 120 LSB 0 · MSB 99/100 … | Factory/ROM sounds (inside the keyboard, not in the set) |

So a style does **not** embed its sounds. It only stores bank/program numbers. Moving a user sound to another slot breaks every style that points at it, unless you also rewrite those CC0/CC32/PC events. `analyze_set.py` already finds such broken references: the reference set has 17 empty slots referenced by 60 files. On the keyboard, a track whose sound slot is empty is simply silent: no error, the rest of the style plays (confirmed on a Pa5X).

Inside the pattern MIDI (track 1) there are also in-line Korg SysEx messages, `F0 42 3F 78 01 ...`. They look like real-time DNC/articulation switches. Copy them through unchanged.

---

## 3. KORF format (sounds, samples, multisamples, songbook, globals)

All integers are big-endian unless noted.

```
u32 0x01000114   u32 size       (outer container)
  chunk: u32 id   u32 size   payload      ← repeated
```

| Chunk id | Contents |
|---|---|
| `02000018` | Header: `0b 00 00 00 00 00 00 "KORF" 00` |
| `05010018` / `05010118` | Directory: one entry per data chunk, in the same order |
| `10vv00ff` | Sound / drum kit |
| `11080018` | KMP body |
| `12020010` | PCM sample |
| `08…` | Songbook list |
| `1e…` / `1f…` | Songbook entries |
| `0a0c…` | Global settings |
| `1b`, `1c`, `1d`, `16` | QT, MIDI, Matrix and MaxxAudio presets |
| `fe000018` | Index: `"KBEG"` + u32 offset of the directory chunk and of every data chunk + `"KEND"` + u32 count |

**Flags in the last byte of a chunk id:**
- `0x20` means the payload is compressed (`OC31`, see §4).
- Byte 1 is a data-format version. For sounds it ranges 00–08, reflecting the OS version that saved them.

**Directory entry:**

```
u16 entryLen, u16 fieldCount, then fieldCount × (u16 tag, u16 len, bytes), then 4 bytes "uid"
 tag 0 : [type, bank, slot]     type 04=sound 06=PCM 05=KMP 0b/1a=songbook 0c=list
 tag 1 : [format, 0]            (matches chunk id byte 1)
 tag 2 : name (24 bytes for sounds, 0-padded)
 tag 4 : 8-byte sample ID (PCM only), the key multisamples use to find audio
 tag 5 : timestamp  [year-2000, month, day, hour, min, sec]
 tag 6 : free-text history ("KPM v5.2 // DecompRes v1.7"); Korg's own tools append here
```

**Bank codes in tag 0** (internal; not the MIDI LSB):

| Bank | Code | Bank | Code |
|---|---|---|---|
| USER01 | 09 | USERDK01 | 0b |
| USER02 | 0a | USERDK02 | 14 |
| USER03 | 0c | USERDK03 | 1a |
| USER04 | 0d | USERDK04 | 21 |
| USER05 | 18 | USERDK05 | 22 |
| USER06 | 19 | USERDK06 | 23 |
| USER07–12 | 1b–20 | | |

**The 4-byte entry "uid":**
- It is 27 bits followed by 5 zero bits.
- It is unique per item (41,680 unique out of 41,686).
- It is **not** a hash of the content: identical data carries different uids.
- Treat it as an assigned ID. **Keep it unchanged when editing.**
- For brand-new items, generate a random value with the low 5 bits zero. *This is the one thing to confirm on the real keyboard.*

---

## 4. OC31 compression (fully decoded)

Payload: `"OC31"` (one chunk uses `"OC32"`, which is the same codec), then u32 **little-endian** uncompressed size, then a stream.

It is an LZO1Z-style LZ77 codec with Korg changes. Opcode `t`:

| `t` | Meaning |
|---|---|
| `0x00` | Literal run, length = 18 + next byte |
| `0x01` | Literal run, length = next **u16 BE**. Length 0 (`01 00 00`) = **end of stream** |
| `0x02–0x0F` | Literal run, length = t + 2 |
| `0x40–0xFF` (M2) | Length = (t>>5)+1; next byte b; dist = 1 + ((t&31)<<6) + (b>>2) |
| `0x20–0x3F` (M3) | L=t&31: 0 → 34+byte, 1 → u16 BE, else L+2. Then b0,b1; dist = 1 + (b0<<6) + (b1>>2) |
| `0x10–0x1F` (M4) | L=t&7: 0 → 10+byte, 1 → u16 BE, else L+2. Then b0,b1; dist = 0x4001 + ((t&8)<<11) + (b0<<6) + (b1>>2) |

- After every match, `b & 3` (low bits of the last byte read) = 0–3 extra literal bytes that follow directly.
- After the end marker comes **1 checksum byte = XOR of all decompressed bytes**.

Unlike LZO there is no M1 short-match and no "reuse last offset". These were found by testing against the data.

`kstlib.oc31_compress` writes a valid stream that uses only literals. Files get bigger but decode identically. A real matcher can be added later.

---

## 5. Sounds → multisamples → samples → PCM

```
Style track ──(MSB/LSB/PC)──► USERxx.PCG slot ──(8-byte multisample ID in sound data)──► RAM.KMP multisample
   ──(key→zone map)──► zone ──(u32 sample index)──► KMP sample record ──(8-byte sample ID)──► RAMnn.PCM entry ──► audio
Drum kits: USERDKxx.PCG ──(8-byte drum-sample ID per key)──► RAM.KMP drum-sample record ──► sample
```

### 5.1 Sound data (decompressed)

The data is 650–9,000 bytes, one block per oscillator. The parts understood so far:
- The name sits near the start.
- Each oscillator block contains the **8-byte multisample ID**, usually at offset ~313/325/513….
- Stereo sounds reference L and R multisamples.

If an ID isn't found in `RAM.KMP`, it points to a factory ROM multisample. In the reference set:
- 741 sounds use RAM multisamples.
- 368 drum kits use drum samples.
- 172 sounds are ROM-only.

The full sound parameter map (filters, envelopes, effects) is **not decoded yet**. It isn't needed for library management, only for a sound *editor*.

### 5.2 `RAM.KMP` layout

One chunk, `11080018` (uncompressed).

| Offset | Size | Contents |
|---|---|---|
| 0 | 16 | Header, big-endian u16 ×8: `0x0103, 0, nSamples(39192), 0, nDrumSamples(14481), 0, nZones(23103), 0` |
| 18 | nSamples × 122 | **Sample records**: `[59 params][8][8 zero][name 32][PCM sample ID 8][4][rate u16][root key u8]` |
| … | nDrumSamples × 126 | **Drum-sample records**; 8-byte drum-sample ID in the last 8 bytes |
| … | nZones × 16 | **Zones**: `u32 sampleIndex (FFFFFFFF = empty), u16, u16 level, u16, u8 topKey, u8 rootKey, 4×0` |
| … to EOF | nMultisamples × 176 | **Multisamples**: `[name 24][10][u16 firstZone][keymap 128: key→zone (FF = none)][4][multisample ID 8]` |

The reference set has 915 multisamples. Zones are allocated contiguously in order: multisample *n*'s zones start where *n−1*'s end. That is verified.

### 5.3 PCM sample chunk (`12020010`, uncompressed)

82-byte header, then raw audio:
- `+0x08` 8-byte sample ID
- `+0x10` u8 channels (1/2), u8 format (`0x10` = 16-bit **little-endian**, `0x80` = 8-bit)
- `+0x14` u16 sample rate
- `+0x16` u32 frames
- Loop points follow

All 39,192 samples check out. A sample exported to WAV confirmed the audio is correct.

---

### 5.5 Cross-references inside RAM.KMP (verified on all records)

| From | To | How |
|---|---|---|
| Zone | Sample | u32 sample **index** at zone+0 (`FFFFFFFF` = empty) |
| Drum sample | Sample | u32 sample **index** at +32+20k and +36+20k, for k = 0..3 (4 layers, L/R) |
| Multisample | Zones | u16 first zone at +34. Zones are contiguous, in multisample order |
| Sample record | PCM audio | 8-byte ID at +107, which equals PCM header +8 and PCM directory tag 4 |
| Sample record | PCM address | **+115 = PCM file number − 1, +116 = slot** (verified 39,192/39,192; was misread earlier as a "unique sample number") |
| Sound | Multisample / drum sample | 8-byte **ID** inside the sound data |

- Deleting a sample shifts every later index, so zones and drum samples must be renumbered. `sampledb.py` does this.
- PCM files hold up to 170 samples each. Gaps in slot numbers occur in keyboard-written files.
- Only some sound formats (format 02) store the name inside the data, at +2: 15 bytes of name + `00` padded with spaces. All formats store it in the bank index (tag 2).
- The keyboard sets the Windows **System** attribute on `RAM.KMP` (no other file has it). Windows will not overwrite a System file in place, so delete it and rewrite it, then reapply the attribute.
- A style bank may have no `metadir.json` at all. The keyboard itself saved the "Sounds" bank that way.

### 5.6 The 59 "params" bytes at the start of each sample record

Analysed across all 39,192 samples, there are only 176 distinct 59-byte blocks:

| Bytes | Meaning | Evidence |
|---|---|---|
| 6–58 | unused, always `FF` | constant in every sample |
| 4 | flags; bit `0x10` = **stereo**, bit `0x08` = **Play from Preload Buffer** (§15) | stereo matches the PCM channel count in every sample; other low bits 1/2 seen, meaning unknown |
| 5 | **audio format**: low nibble `2` = compressed (`0x32`, `0x42`, `0x52`; 1 byte per frame per channel, 2nd-order predictor, §15); low nibble `0` = 16-bit (`0x10`, `0x20`, `0x30`). The high nibble (1–5) is unknown | Recounted 2026-11-25 on all 39,192: low nibble `2` ⇔ PCM format byte `0x80` (18,156 samples: `0x52` 17,829, `0x42` 221, `0x32` 106), low nibble `0` ⇔ `0x10` (21,036). Compressed payloads are exactly 82 + frames × channels bytes, so there is no per-block side data |
| 0–1 | **sample-rate pitch offset**, s16 = `1536 · log2(rate / 48000)` cut towards zero (128 per semitone): 48,000 → 0, 44,100 → −187 (`ff 45`), 32,000 → −898 (`fc 7e`) | exact on 39,189 of 39,192 samples (2026-12-25) |
| 2–3 | almost always 0 | 9 exceptions |

Copying, moving and deleting samples keeps these bytes unchanged, which is safe and proven (KPMN2). For a brand-new WAV: use bytes 0–1 = the pitch offset for its rate (0 only at 48 kHz; with 0 a 44.1 kHz sample would sound about 1.5 semitones sharp), bytes 2–3 = 0, byte 4 = `0x02` (mono) / `0x12` (stereo), byte 5 = `0x10` (16-bit), and the rest `FF`.

### 5.4 Keyboard memory limits (standard Pa5X)

From **SAMPLING MAIN > MEMORY INFO**. "GB" and "MB" there are binary units (GiB/MiB).

| Metric | Max | How the keyboard counts it | This set |
|---|---|---|---|
| Samples | 53,130 | `nSamples` in the `RAM.KMP` header | 39,192 (73.8%) |
| Samples size | 4.00 GB | Each PCM chunk payload (82-byte header + audio), rounded up to 8 KiB, summed | 1.71 GB (42.6%) |
| Preload buffer | 420.00 MB | First 10 KiB of each PCM chunk payload, or the whole payload if shorter, summed | 347.7 MB (82.8%) |
| Drum samples | none shown | `nDrum` in the `RAM.KMP` header | 14,481 |
| Multisamples | 7,590 | Multisample records in `RAM.KMP` | 915 (12.1%) |

The formulas reproduce the keyboard readout for this set: 1.71 GB exactly, and the preload to within 0.02 MB (the keyboard shows 347.72). **They are not exact in general:** for the small M4 test set the keyboard showed a preload of 16.89 MB where the formula gives 18.26, and a size of 96.73 MB against 96.97 (see TEST_PLAN, M4). Treat both as estimates until that is explained.

The **PCM file limit (256)** is not a Memory Info figure. It follows from the format: a sample record names its PCM file in one byte (+115 = file number − 1), so files `RAM01`–`RAM256` are all that can be addressed.

The preload buffer fills up first. Every sample costs up to 10 KiB of it however short it is, so at this set's average (about 9 KiB each) roughly 8,000 more samples will fill it, well before the 53,130 sample-count limit. A manager should refuse an import that would push any metric over its max. `kstlib.set_capacity()` and `format_capacity()` compute all of this.

### Keyboard test results (2026-11-05)

The keyboard numbers sound slots from **0**, exactly the slot byte in KORF tag 0 (and the MIDI Program Change value). It does not add 1.

| Test | Result |
|---|---|
| Style bank written by our code, with a reordered `metadir.json` | **Works.** The keyboard follows `metadir.json` order. |
| Style renamed by renaming the `.stg` file only (internal `.stc` name unchanged) | **Works.** The keyboard shows the **file name**, so renaming a style is just a file rename plus a `metadir.json` update. |
| USER08 sound bank with every sound re-compressed by our OC31 encoder, one rename, one copy | **Fails.** Every sound gives "generic device error" on load. The list itself shows. |
| Mini set: one-sound banks + our own RAM.KMP / RAM01.PCM | **Fails.** The banks show as empty. |

Diagnostic round 2 (each set is the real USER08 with one change):

| Set | Change | Result |
|---|---|---|
| A | none | loads |
| B | one sound re-compressed with our OC31 encoder | **plays**, so the encoder is good |
| C | one sound's name changed in the index (tag 2) only | the list **stops before that entry** (only the 3 entries before it show) |
| D | copy appended with a new name and a random uid | the copy is missing |
| E | bank with a single, original entry | loads and plays |
| F | original bank + our RAM.KMP/RAM01.PCM in the set | all 14 sounds listed |

**Conclusion:** the 4-byte directory **uid is a check value that covers at least the name**. It doesn't cover the compressed payload. The keyboard drops an entry whose uid doesn't match, along with every entry after it. The function is unknown: CRC-32 (6 polynomials, both bit orders, inits, xorouts), Adler, FNV, djb2, sdbm, Java hash, MD5, SHA-1/256/512 and BLAKE2 were tried over the entry, name, fields, data and payload, with no match. Until it's known, **never change a name, and keep the original uid**. Round 3:

| Set | Change (name and uid kept) | Result |
|---|---|---|
| H | entry moved from slot 10 to slot 1 | list stops before it, so **the uid covers the slot** |
| I | exact duplicate appended at slot 1 | duplicate missing; the original at slot 10 plays |
| J | copied into USER12 (bank byte 1c→20, slot 14), appended | the copy is missing **and other USER12 sounds error on load**, so one bad entry can break the whole bank load |
| K | renamed **on the keyboard** to "TEST RENAMED" and saved | only tag 2 (name) and the uid change. Same slot, date, payload and order. `3715bea0` → `a2277f80` |

The uid is a deterministic check value over at least {name, slot}, probably the whole tag-0/tag-2 entry. The K pair rules out every standard CRC-32 polynomial (normal and reflected) with any fixed surrounding data up to 20 kB: XOR of the two uids ≠ CRC_lin(name1 ⊕ name2 ‖ 0^k).

**SOLVED (round 4, from a keyboard-made bank of identical init sounds):** the directory check value is

```
check = CRC over [u16 entryLen][u16 nfields][fields...]  (the entry minus its last 4 bytes)
        MSB-first, polynomial 0xEDB88320, init 0, no final xor
```

That's the reflected CRC-32 constant used in a non-reflected (left-shifting) CRC. Its 5 low zero bits are why every check ends in 5 zero bits. How it was found: across slots 0–8, flipping slot bit *n* XORs the check with a fixed value, each one the previous shifted left by one, and the bit-3 overflow folds in 0xEDB88320. Verified on **42,333 / 42,333** entries in every KORF file type (PCG, PCM, KMP, SBD, SBL, GBL, MPR, MTP, MXP, QTP). Re-doing the KPMK rename in code gives a file byte-identical to the keyboard's own save. `kstlib.entry_check()`; `KorfFile.build()` now always recomputes it.


**Round 4 keyboard results:** KPMN1 (rename, move, copy, everything re-encoded) all correct. KPMN2 (import a sound and a drum kit with 20 samples) plays correctly. One bug: the drum kit's tag-0 bank byte still said USERDK01 (`0b`) inside USERDK04.PCG, and the keyboard offered DK 1 as the load destination. **The bank byte in tag 0 is the default load target**, so it must match the bank. `kstlib.place_sound()` / `SOUND_BANK_CODE` now set bank and slot together.

## 7. More facts, and how sure they are

**Checked on every record of the reference set:**
- Sample record **+115/+116 = PCM (file − 1, slot)**, matching on 39,192/39,192 samples. It must equal the PCM entry's tag 0; a mismatch reportedly makes Load All say "Some unlinked samples have been found". `sampledb` writes real addresses, and `check_pcm_addresses()` verifies them. (An early test set had all 20 wrong; it still worked only because a single-bank load re-imports.)
- Sounds hold a **BE16 position hint** right after each multisample ID. It is often **stale** in keyboard-saved sets, yet they play, so the keyboard resolves by ID. `sampledb.set_position_hints()` can rewrite it.
- Drum-sample layers are 4 × 20 bytes from +32, with L/R fields.

**Reported by others in the Pa community, not all verified here:**
- An OC31 stream that starts with a 3-byte literal is skipped by the Pa5X (our encoder always starts with 4 or more).
- Zone record: bytes 6–7 and 8–9 = level (u16, `0x8000` ≈ unity), 10 = top key, 11 = root. Drum sample: byte 112 = `0x01` on keyboard-written maps, **byte 113 = drum family** (for the drum mixer).
- Older Pa5X sound banks use a **fixed 24-byte directory record** (name 18, type, bank, slot, `03 00 00`). `kstlib` doesn't read that layout; the Rust side does (section 13).
- Samples whose directory tag 6 comes from a different build (e.g. `Z105A STD v1.4.3` on a `Z105A ORT v1.4.3` keyboard) are said to be refused. Section 13 has evidence against it. The app restamps samples it imports.
- The name field (28 bytes) may end with a copy of the address (`03, type, bank, slot` at 24–27). It's all zero in the reference set's 1,281 sounds; if present, update it when moving.
- PCM files are numbered 1–256 with slots 0–255. The keyboard's own sets are said to hold up to 67 samples per file; the reference set holds up to 170.
- Writing a set **without the standard (empty) folders** can cause "Device Generic Error" on Load All, so always write every standard folder.
- A sample whose header claims an absurd frame count makes the Pa5X abandon the whole set load, so validate PCM headers.
- Sample limits: Pa5X 53,130 samples / 4 GB; Pa4X 15,048 samples / 1.5 GB.
- Pa5X quarter-tone SysEx: `F0 42 00 78 06 08 00 0F 3F 7C 00 0E` + 12 notes. Sent with byte 3 = `3n` (n = MIDI channel) it retunes that track.

## 6. What this means for building your own manager

**Safe now:** the library reads and rebuilds everything exactly.
- Renaming, reordering (`metadir.json`), copying styles between banks.
- Swapping a style track's sound by rewriting its CC0/CC32/PC.
- Editing XML parameters such as tempo and key ranges.
- Exporting samples to WAV.
- Finding broken references and unused multisamples or samples.

**Rules for writing:**
1. When you move a user sound, rewrite every MIDI bank/program that points at it. The style itself has no other link to the sound.
2. Keep the multisample / drum-sample / sample IDs. They are the glue between files.
3. Keep directory uids and timestamps for unchanged items.
4. Rebuild the KBEG/KEND index (`KorfFile.build()` does this).
5. Keep `RAM.KMP` counts, zone contiguity and PCM files consistent when adding or removing samples.

**Still open (needs a test on the keyboard):**
1. Does the Pa5X accept new items with a random directory uid, or literal-only OC31 streams? Both are structurally valid.
2. The sound parameter map (§5.1), needed only for sound editing.
3. The meaning of the remaining KMP sample/zone fields: loop, tune, level.

## 8. Findings from building the index (M2, 2026-11-11)

All checked against every file of the reference set by the Rust engine; the reference graph matches `analyze_set.py` line for line.

**Keyboard set mute.** Both layouts keep it in the keyboard set's own `ClipDescription.xml` as `<TrackNParams mute="0|1" …>`. The part behind track *N* comes from the RESOURCE list:
- flat: `<RESOURCE track1="Lower.mid" track2="Upper1.mid" …/>`
- nested: `Main.ssn/RTTracks.scn/SceneDescription.xml` has `<RESOURCE name="Lower.plc" type="PlainClip" track="1"/>`

In this backup the order is always Lower = 1, Upper1–3 = 2–4. A muted part still carries a full sound selection.

**Where a style keeps its keyboard sets and pads** (480 styles, three generations):

| Layout | Keyboard sets | Pads | Scene name |
|---|---|---|---|
| Current | `<name>.ksa/ks1..ks4/<set>.ksc` (flat sets) | `<pad>.pdc` beside the `.stc` | `SongStyle1.scn`, `SongStyle.scn` or `Scene1.scn` |
| Older | `KbdSet1..4.scn/<set>.ksc` (nested sets) | `PadSet1.scn` or `PadSet01.scn` | `SongStyle1.scn` or `SongStyle.scn` |
| Minimal | none | `PadSet1.scn` or none | `SongStyle1.scn` |

So find things by extension (`.stc`, `.ksa`, `.ksc`, `.pdc`, `.plc`), never by scene name. A style element can also hold a `Chords.csc` (chords only, no sound selection), and a scene may hold a `.csc` chord sequence.

**Parts that cannot sound.** A style track or pad whose MIDI has no note-on, and a muted keyboard-set part. This backup has 17 empty user slots selected by 60 files; 3 of those selections come only from such parts, leaving 57 real "silent track" warnings.

**Directory tag 6 is a history, not one stamp.** Sounds carry text like `Z110A LB2 v3.1.0 // KPM v5.2 // DecompRes v1.7`: every tool that touched the entry appended itself, and other model codes (`Z110A`, `Z111A`, `Z112A`, `Z113A`) appear in 200+ sounds that load fine on this Pa5X. SongBook entries say `Z105A STD v1.3.1` and load too. All 39,192 PCM samples and `RAM.KMP` say exactly `Z105A ORT v1.4.3`. The app therefore treats the stamp as a *sample* matter: it flags PCM/KMP entries whose stamp differs from the set's majority, and does not flag sounds. (Still unverified on the keyboard: whether a sample with another stamp is really refused.)

**SongBook.** In `BANKnn.SBD`, type `0b` entries (chunk `1f…`) are the SongBook entries (name in tag 2; the data holds UTF-16 text such as the style path). Type `1a` entries (chunk `1e…`) hold an embedded tree file (`Root…` after an 8-byte prefix) with pads and keyboard sets, so **SongBook entries select sounds too**. The index lists the entries but does not follow those references yet.

**PCM files.** This backup uses 231 of the 256 possible `RAMnn.PCM` files (90%), the closest of all limits after preload.

## 9. Findings from building the organiser (M3, 2026-11-11)

**Build stamps.** `Z105A ORT` is the Oriental Pa5X, `Z105A STD` the standard (International) one. This backup's samples and `RAM.KMP` are all `ORT`.

**Favorite Keyboard Sets and the startup style are stored as keyboard paths** in `SETTINGS/SETUP.GBL` (found by decoding every entry of the file; nothing here is guessed):
- Entry `GlobalGM`, tag 0 = `03 00 0a` (chunk `0a0c0030`, OC31-compressed): the 11 Favorites. After a 13-byte header comes a `u32` length, then that many bytes of records: `u8 button number (0-10)`, then an 8-bit path ending in `00`, e.g. `C:\STARTUP\ALL\KEYBOARDSET\USER\My Bank\My Set.ksc`. The records are not in button order.
- Entry `GlobalGM`, tag 0 = `03 00 09`: UTF-16BE strings, each prefixed with `08` + `u32` byte length, e.g. `RES:file=C:\STARTUP\ALL\STYLE\USER\My Bank\My Style.stg` (the startup style) and `RES:file=C2:\…mp3`.
- So a path is `C:\STARTUP\ALL\<TYPE>\USER\<bank folder>\<file name>`: **bank folder name and file name**, not a slot or an ID. Renaming or moving a keyboard set or style that is a Favorite or the startup style leaves the setting pointing at a path that no longer exists.
- The app does not rewrite these yet. The Save As plan warns when a renamed or moved file is named by one of these paths. Rewriting is mechanical (replace the string, fix the two lengths, re-compress), but what the keyboard does with a re-compressed `SETUP.GBL` entry and with a dangling path is untested: see TEST_PLAN.
- SongBook entries (`BANKnn.SBD`, type `0b`) hold the same kind of path in UTF-16 (`C:\STARTUP\ALL\STYLE\FACTORY\Latin Dance\Lambada.STG`). SongBook is deliberately not followed yet.

**`metadir.json`, exactly as the keyboard writes it** (the writer reproduces this layout byte for byte):

```
{
  "files":
  [
    { "file":"01- My Style.stg" },
    { "file":"My Set.ksc", "icon":"sknIcoSND_SynthLead1" }
  ]
}
```

- LF line ends, two-space indents, no space after the colons, a final newline.
- **The icon of an element is stored here**, as an `"icon"` key next to `"file"` (seen in 2 style banks and 2 keyboard-set banks). When a file is renamed or moved, its icon entry must travel with it.
- **A bank can hold files its `metadir.json` does not list** (8 banks in this backup, 1 to 3 files each). The index shows them after the listed ones, alphabetically. *Unverified: where the keyboard shows them.* When the app rewrites a bank's `metadir.json` it lists every file.
- 10 style banks and 5 keyboard-set banks have no `metadir.json`; no pad bank has one. Such a bank is alphabetical. The writer leaves a bank without one as long as its new order is still alphabetical.

**File names.** The display name is the file name with `%XX` escapes. Seen in this backup: `%2F` `/`, `%25` `%`, `%2A` `*`, `%3A` `:`, `%5C` `\`. The writer also escapes `? " < > |`. Names with `& + ` # ! = $ @` and non-ASCII letters are stored as they are. The longest name is 40 characters before the extension, which the app uses as the limit.

**Sound bank files are not sorted by slot** (11 of the 18 `.PCG` files have their entries out of slot order), so entry order carries no meaning. The writer keeps every remaining entry where it was and appends arrivals.

**What moving a sound changes in a file that selects it:** only the data bytes of `Bn 00 <MSB>`, `Bn 20 <LSB>` and `Cn <program>`. Each is one byte, so the file keeps its length and every other byte. Checked on the real set: swapping two sounds used by 108 files changed between 1 and (number of selections) bytes per file and nothing else.

## 10. Findings and rules from building import (M4, 2026-11-13)

**The list of banks.** `STYLE/metadir.json`, `KEYBOARDSET/metadir.json` and `PAD/metadir.json` list the bank folders in display order, in the same layout as a bank's file list (the writer reproduces it byte for byte):

```
{
  "subdirs":
  [
    { "dir":"My Styles" },
    { "dir":"Intros" }
  ]
}
```

A new bank is added at the end, a renamed bank keeps its place, a deleted bank is removed. A type folder without this file gets none (the keyboard then lists alphabetically). *Unverified on the keyboard: a bank folder that is not in the list, and an empty bank folder.*

**How the app imports (what `crates/pa5x-engine/src/import.rs` does).** Each rule follows from facts in §5 and §7; the open points are in TEST_PLAN.
- **An ID is the identity.** A multisample, drum sample or sample whose 8-byte ID is already in the set is reused and nothing is copied for it. A sample with a known ID but a different audio length is refused (it would need a new ID patched into the sound data).
- **Nothing that is there moves.** New sample records, zones, multisamples and drum samples are appended to the tables of `RAM.KMP`, so no existing index changes. A new multisample's zones go after all existing zones; its first-zone word and its zones' sample indices are the only bytes of the copied records that change, plus +115/+116 of each sample record (its new PCM address).
- **Audio goes into new PCM files** numbered after the highest in use (then into gaps), 170 samples per file (the most a keyboard-written file of the backup holds). Existing `RAMnn.PCM` files are never rewritten. Each copied entry keeps its payload, name, ID and timestamp; tag 0 gets the new address and tag 6 this set's build stamp.
- **Sound data is not touched** (no re-compression). The position hint after each multisample ID is therefore stale, as it already is in keyboard-saved sets (§7).
- **A sound that is already in the set, identical** (same name, same stored bytes), is not imported again; the imported file is pointed at the one that is there.
- **Placement:** a sound keeps its bank and slot when that slot is *truly free* (empty, and no style, keyboard set or pad selects it); otherwise the first truly free slot of its bank, then of the other banks of its kind.
- `RAM.KMP` is written with the System attribute.

**A numbered bank is recognised from its names:** at least four in five names have a prefix of one form (2 or 3 digits, then space, `- ` or `.`). Real banks are untidy, so nothing stricter works: one bank of the backup skips `011` and has two unnumbered styles, another has `024` before `007`. Such a bank is renumbered by position when an item arrives or is reordered, not when one only leaves.

**Drum kit layers that name a drum sample which is not there (found after the M4 keyboard test, 2026-11-14).** A drum kit's layer records (32 or 33 bytes each, depending on the sound format) end with the 8-byte drum sample ID; byte 0 is `01` for a layer that is on, bytes 1-3 are the drum sample number, which is the `RAM.KMP` index **plus 1** (a hint: it is stale after any import or cleanup, and the keyboard resolves by ID). In this backup 4 of 375 kits have a layer that is on and whose ID is in no drum sample record: three name the same missing one, the fourth names two others. **Keyboard behaviour, confirmed:** loading such a kit on its own says some items were not found and the kit still loads and plays; Load All says nothing. The app copies sound data untouched, so an imported kit keeps the gap it had. The index flags them as a warning on the kit (`missing-drum-sample`, with the missing IDs). It finds the layer table from the layers whose ID is known, so a kit with fewer than two known layers is not checked, and neither are layers before the first or after the last known one.

## 11. Cleanup rules (M5, 2026-11-14)

What `crates/pa5x-engine/src/import.rs` (`layout`) does when records are removed. It is the reference's `sampledb.delete_multisamples`, extended to drum samples, and the result is **byte-identical to the reference** on the backup (`kst/tests/verify_m5.py`).

- **What counts as used.** A multisample or drum sample is used when its 8-byte ID occurs in the data of a sound or drum kit of the set. A sample is used when a zone of a multisample that stays, or a layer of a drum sample that stays, holds its index.
- **The keyboard's two options** (Sample Edit > Delete): *Not assigned to any Sound (+Samples/Drum Samples)* removes unused multisamples and drum samples and the samples only they used; *Not assigned to any Multisample/DrumKit* removes samples nothing plays, and audio entries no sample record names.
- **Renumbering.** Sample records keep their order; every later index moves down. Zones are rebuilt in multisample order (each multisample's first-zone word is rewritten), zone and drum-layer sample indices are remapped. Nothing else in a record changes, and a sample keeps its PCM address.
- **Audio.** The removed samples' entries leave their PCM files; the entries that stay keep their file and slot (gaps are normal). A PCM file left with nothing is not written. Sound data is never touched, so the multisample position hints and drum sample numbers inside sounds go stale, which the keyboard tolerates (it resolves by ID; confirmed by the M4 Load All).
- **This backup:** 36 multisamples, 708 drum samples and 942 samples are unused (54.9 MB of sample memory, 8.8 MB of preload); 40 sounds and drum kits are selected by no style, keyboard set or pad.
- **Repairs.** *Check values*: a KORF file with a wrong directory check value is rebuilt as it is, which recomputes them. *Sample addresses*: a sample record whose +115/+116 disagree with its audio entry's tag 0 gets the entry's address.

## 12. MG content (encrypted), 2026-11-15

An MG keyboard is a normal Pa5X that can also load MG (encrypted) content; normal content works on it as on any Pa5X. Looked at in one set with encrypted content; only its outer structure was read, never the encrypted data.

- **The flag.** Encrypted KORF entries have bit `0x40` set in the last byte of the chunk id: sounds `10050078` (`0x40 | 0x20 | 0x18`), audio `12020050` (`0x40 | 0x10`). Plain ones are `10xx0038` and `12020010`. Encrypted sound entries also carry a directory field with tag 3 (`00 03 00 02 00 01` in every sound seen).
- **What stays readable.** The directory (names, bank, slot, check values: all correct, the files rebuild byte for byte), `RAM.KMP` (plain, `11080018`, every sample, zone, multisample and drum sample record), and the styles, keyboard sets and pads (plain trees). So the app still sees which slot a style selects and every sample's ID and address.
- **What doesn't.** The data of encrypted sounds, so which multisamples or drum samples a sound uses is unknown, and the audio itself. Encrypted audio keeps a normal directory (tag 0 address, tag 4 sample ID), and its payload length is used for the memory figures. That's an estimate: whether encryption changes the length is unknown.
- **Stamps.** The encrypted set's audio and `RAM.KMP` say `Z105A LEB v10.4.2`. That is the maker's stamp, not this keyboard's, so the app doesn't call it foreign and doesn't restamp imported audio with it.
- **Encrypted style files** (none seen): a `.stg` / `.ksc` / `.pdc` that doesn't start with `Root` is taken as encrypted and kept as it is.

**The app's rule: encrypted content is never touched.** It is copied byte for byte and can't be moved, renamed, deleted, swapped or copied to another set. Copying is refused because its samples can't be identified. A bank holding encrypted files keeps its folder name, and numbering leaves their names alone. Sample cleanup is off for a set with encrypted content, since what encrypted sounds use is unknown and anything could look unused. Deleting normal sounds (or styles, with the sounds only they select) *with their samples* does work there, but only removes multisamples and drum samples that are plain through and through: every sample they play has its audio in the set, unencrypted. A PCM file that loses plain audio is rewritten with its encrypted entries byte for byte. A plain sound that plays MG samples can be deleted; those samples stay. So content added to an MG set can be taken out again completely, and MG records never are (they may move down in RAM.KMP when records before them go; sounds find them by ID). A sound bank that gets a new normal sound is rewritten with the encrypted entries unchanged (same fields, check value and data); new audio goes into new PCM files.

**PCM addresses ("two samples claim one slot").** Two causes, both handled now. (1) A set whose `RAM.KMP` already has two sample records with one PCM address: before, any import into it failed with "the new RAM.KMP is not consistent". Now an edit only has to make the clashes no worse, and Clean up, Correct sample addresses, gives each record the address its audio entry really has. (2) A sample record that names a PCM file that isn't there: new audio would have gone into a new file of that number. Now a number is in use if a file has it *or* a record names it.

## 13. The older Pa5X format (sample map format 5), 2026-11-16

Seen in one set (stamped `Z110A STD v3.0.1`, lowercase file names, saved 2022). The Pa5X loads it as it is. Its standard folders stop at the older set (no CHORDSEQUENCE, GUITARPRESET, MATRIXPRESET, MAXXAUDIOPRESET, MIDIPRESET, QTPRESET, SETTINGS, SONGBOOK, VOICEPRESET) and it still loads, so a missing standard folder is now one warning, not an error per folder. The app still writes all of them.

**Sample map** (`ram.kmp`, chunk `11050018`, uncompressed). The field map was checked on every record of this set: all 10,107 zones and 8,756 drum layers point at a sample, zones are contiguous by first zone + count, and 14,976 of 15,417 samples have their audio at exactly the address they name.

| Table | Record | Fields |
|---|---|---|
| header | 10 | u16 `0x0103`, then u16 counts: samples, drum samples, zones, multisamples |
| samples | 111 | 60 params (byte 4 `& 0x10` stereo, byte 5 `0x52` compressed, as in format 8); name 16 @80; PCM sample ID 8 @96; file − 1 @104; slot @105; rate u16 @108; root key @110 |
| drum samples | 48 | u16 sample index L @0, R @2 (`FFFF` = none; one layer); name @8; ID 8 @40 |
| zones | 20 | u16 sample index @0 (`FFFF` = none); top key @3; root key @4 |
| multisamples | 166 | name 24 @2; u16 first zone @26; keymap 128 @28; zone count @156; ID 8 @158 |

A sample whose audio was left out of the set has address `FF FF` (404 here); 37 more name `RAM100.PCM`, which isn't there. Those are reported as missing audio, and their shared address is not called a clash.

**Audio** (`ramNN.pcm`): entries `12000018`, directory as in format 8 (tag 0 = `[06, file − 1, slot]`, tag 4 = sample ID). The payload starts with a 66-byte header: sample ID 8 @0, channels @8, format @9 (`0x10` = 16-bit big-endian, `0x80` = compressed), rate u16 @0x0C, frames u32 @0x0E. Header + frames × channels × bytes per sample = payload, for every entry. Memory figures use the payload sizes as in format 8 (unverified on the keyboard for this format).

**Sounds** reference multisamples and drum samples by the same 8-byte IDs as in format 8. One bank, `userdk02.pcg`, has the **fixed 24-byte directory** (directory chunk `05000018`): `name 18, type, bank, slot, format, 2 bytes`, no check value. The other banks of this set use the normal directory.

**What the app does.** It reads all of it (sounds, styles, samples, memory, problems, uses / used by). Styles, keyboard sets, pads, sounds and drum kits can be moved, renamed, copied and deleted, and a fixed-directory bank is written back in its own layout (a name longer than 18 characters is refused there). Anything that would change the sample tables (importing sounds that bring samples, copying this set's sounds into another set, deleting with samples, sample cleanup) is refused with a way out: load the set on the Pa5X, Save All, and open that copy, which is in the current format.

**A merged MG set** (2026-11-18: MG content plus normal packs, merged by KPM v5.2):
- Every one of its 231 PCM files holds both encrypted (21,343) and plain (25,294) audio, and 739 sounds are encrypted. Its multisamples never mix: 735 play only MG samples, 510 only plain ones. That is why "plays only unencrypted samples" is the test for what may be removed, not "lives in a file without MG audio" (which would block every deletion here).
- 20 pairs of sample records share one PCM address, and in every pair both records name the same audio (same sample ID). That is sharing, not a clash; only records with *different* audio on one address are reported.
- Tag 6 carries tool history (`Z105A STD v1.4.2 // KPM v5.2`). Stamps are now compared by their first part (the build), and reported once per foreign build for the whole set: here 9 builds (MUS, STD 1.3.1/1.4.1/1.2.1, ORT 1.3.1, Pa4X-family `Z110A`/`Z112A`), 10,768 samples, instead of ~1,390 per-file warnings. If this set loads and plays on the keyboard, that is evidence that other builds' samples are *not* refused (as §7 reports).

## 14. Track setup, mix and effects: findings from style and sound work (2026-11-24/25)

Found while re-mixing styles and building keyboard sets. Each line says how sure it is:
**measured** = played on the Pa5X over USB MIDI and recorded; **files** = holds in every file looked at
(the reference set, some other styles, two keyboard sets) but never tested by writing;
**guess** = a likely reading, still to test.

**The setup bar.** All setup events of a style clip sit before bar 1 (tick < one bar). A 5/8 clip at ppq 384
has a 960-tick bar; the setup events of a 4/4 clip fit inside it, so a whole setup can be copied between
clips of different time signatures (files).

**`F0 42 7F 78 06 01 00 xx F7`** (the "setup marker" of §2.2) carries a per-track value (files):
`00` on every drum-kit track (Drum, Perc, and Acc tracks that play a kit), `01` on chord/poly tracks, `02` on
every Bass track and on the Upper1 lead of two lead keyboard sets. *Guess:* drum / poly / mono.

**Track volume CC7** (measured, Bass track): 81 → 100 = +3.3 dB, → 115 = +5.5 dB, → 127 = +6.9 dB.

**Track EQ by NRPN MSB 3** (sent in every setup as CC99 3, CC98 n, CC6 value):

| LSB | Default | Meaning | Sure? |
|---|---|---|---|
| 0 | 0 | ? | unknown |
| 1 | 99 | trim / gain | measured |
| 2 | 64 | low gain, 64 = flat, about 0.4 dB per step at the sub end | measured |
| 3 | 64 | mid gain, 64 = flat, fixed band around 1–2.5 kHz | measured |
| 4 | 64 | high gain | measured (direction), size not measured |
| 5 | 90 | no measurable effect on the bass track (perhaps mid frequency) | measured, meaning unknown |

The same values appear as `EQSetting trim="99" highGain= midGain= lowGain= midFreq=` in each clip's
`ClipDescription.xml`; which of the two the keyboard uses when they differ is unknown. NRPN MSB 4, LSB 0 = 1
and LSB 1 = 0 in every setup: unknown.

**Drum families: NRPN MSB 64–71** on drum-kit tracks (files): 8 families × LSB 20–28 and 32–37. Defaults:
64, except LSB 27 = 127 and LSB 35–37 = 0. User-edited styles change LSB 27 (115, 100), 32, 33 and 34 (65–72).
*Guess:* 27 = family volume, 32–34 = family EQ or pan/sends. Map them with the Drum Mixer on the keyboard.

**Insert FX per track** (files): `F0 57 42 7F 78 02 20 tt nn …` (≈150 bytes), `nn` = insert slot 0–2,
`tt` = the track: styles Bass `08`, Drum `09`, Perc `0A`, Acc1–5 `0B`–`0F`; nested keyboard sets
(`Upper1.plc`…) Lower..Upper3 = `00`–`03`; a flat keyboard set had `15` on Upper1. A track with no insert
FX has no block, or a block of zeros. When a block is copied to another track, `tt` must be rewritten. The
effect type and parameter layout inside are unknown.

**Master FX** (`MFX.mid` of a style or keyboard set, files): `F0 57 42 7F 78 02 10 0p 0q …` blocks (the
FX processors), and in some styles one more `F0 54 42 7F 78 02 30 …` block. *Guess:* master EQ or
dynamics. Copying a whole `MFX.mid` between styles is structurally safe (both are plain SMFs with their
own 4/4 time signature).

**Keyboard-set parts** use the same setup as style tracks, plus (files):
- RPN 0/2 (coarse tune) = 52 = −12 semitones on every part of one keyboard set; RPN 0/0 = 1 or 2.
- NRPN MSB 2, LSB 0–20 = 0 on parts of flat (version 1) keyboard sets: unknown.
- Flat (`version="1"`, `subtype="4"`) keyboard sets keep the scale in the set's `ClipDescription.xml`:
  `<OctaveTuning root="0" C="0" … Fs="-50" … B="-50" keys="2112" tracks="15"/>`, cents per note,
  `keys` a 12-bit mask of the retuned notes (2112 = bits 6 and 11 = F#, B), `tracks` a mask of the parts.
  Nested (version 0) sets had `<OctaveTuning tracks="14"/>` only.
- `MidiEffect type` 5 and 11 were seen on lead Upper1 parts (with `repetitions="2"`); the meaning of the
  type numbers is unknown.

**Style track routing.** `<BassParams trackroute="1"/>` in one style where all other tracks (and other
styles) have 3: unknown.

## 15. Compressed sample audio (decoded 2026-11-25)

Found with a keyboard test: `CMPTEST.KST` (23 uncompressed 16-bit mono samples: 10 generated test tones
and 13 real zorna / mey samples) was loaded, every sample was compressed in Sample Edit, and the keyboard
saved `CMPTESTEXPORT.KST`. The originals were known, so the codec could be fitted. The decoder and fitting scripts named below are not in this repository yet.

**What compression changes in the sample record** (`RAM.KMP`, format 8, keyboard-made, certain):
- byte 5: `0x10`/`0x30` → `0x52`; byte 4 unchanged.
- bytes **59–66** (the 8 bytes after the 59 params, all zero in an uncompressed sample) become the codec
  parameters: **s16 c1 @59, s16 c2 @61** (predictor coefficients, Q14) and **u32 gain @63** (Q21:
  `0x00200000` = 1.0). Test tones all got gain 1.0; the real samples 1.13–1.28.
- The keyboard gives the compressed sample **a new 8-byte sample ID** (in the record, the PCM header and
  the PCM directory). Name, rate, root key and PCM address stay.
- **Byte 4 bit `0x08` = Play from Preload Buffer.** The one sample with it set was left uncompressed, and
  the keyboard said it won't compress samples marked Play from Preload (seen on the keyboard). (Proven.)

**PCM header** (82 bytes, format 8; offsets of big-endian fields, confirmed on these samples):
`+0x16` u32 frames · `+0x3a` u32 loop start · `+0x3e` u32 loop end (= frames) · `+0x46` u32 the
uncompressed loop end (kept as it was) · `+0x4a` u16 `0x0100` · `+0x4c` u16 8 · `+0x4e` u32 data bytes.

**Length changes when compressing** (keyboard behaviour, seen):
- Frames after the loop end are dropped (the mey samples lost 3 frames).
- A loop start below 200 is moved to 200: the loop's first frames are appended once more at the end, so
  the loop length is unchanged (zorna: loop start 9 → 200, frames +191).

**The codec** (fitted; decodes every sample at 27–69 dB SNR, real instrument samples at 42–51 dB, median
44 dB, which is what an 8-bit code allows. Not proven bit-exact, since the keyboard's own decoded output
can't be read):
- One byte per frame per channel, no block headers (payload = 82 + frames × channels bytes).
- `y[n] = ((c1·y[n-1] + c2·y[n-2]) >> 14) + TABLE[code]`, with the state kept at 1/16 of a 16-bit
  step; `output = y · gain / 2^21 / 16`, clipped to 16 bits.
- `TABLE` is a fixed, smooth, log-like curve (not G.711 segments): about 6 steps per code near 0, growing
  about 4.6 % per code at the top (code 123 ≈ 26,100). Symmetric: `TABLE[256-k] = −TABLE[k]`. Codes
  124–132 never occurred; their values are extrapolated. The fitted values are in `kcomp_table.json`.
- The encoder evidently chooses c1, c2 per sample by linear prediction (sines get c1 ≈ 1.9, c2 ≈ −0.9;
  noise ≈ 0, 0; clicks exactly 0, 0), and the gain from the sample's level.

**Round 4 (2026-11-25), certain:** the decoder table is the μ-law curve rounded **up** to whole numbers:
`TABLE(k) = sign(k) · ceil(32768/255 · (2^(|k|/16) − 1))` (16 steps per octave, code 0 = 0: 0, 6, 12, 18, 25, 32 …;
round 3's unrounded version was close but drifted). It replaces the fitted table in `kcomp_table.json`. With predictor 0,0 the
encoder is reproduced byte for byte: `s = 0.5 + sign(x)·128·log256(1 + 255|x|/32768)`, `code = floor(s + q)`,
`q = s + q − code` (error diffusion in the code-index domain), except for float32-level drift on some samples. The
predictor is autocorrelation LPC (exact on AR(2) noise). With a predictor the same loop holds (prediction from the decoded
state, residual = x/gain − prediction, same index error diffusion): it reproduces 20–200 frames at a time and every miss is
within 0.01 of a code boundary, so only the exact arithmetic is still open (work continues).

**Toward a byte-identical compressor** (round 2, 2026-11-25; detailed notes not in this repository yet):
the table is mid-rise (no zero level; code 0 = −a, code 1 = +a, `T[c] = −T[(1−c) & 255]`), so silence encodes as
0,1,0,1…; the predictor is order-2 autocorrelation LPC with the pole radius clamped (`c2 ≥ −14785/16384`), exact on
sines, noise and impulses, while square/saw and some real samples get a searched, stronger predictor; the gain looks
like the smallest value that lets the largest residual fit the table; the code choice uses noise-shaped error feedback
with long memory, not yet reproduced exactly (98 % of frames).

**Still open:** bit-exactness (a sample compressed by our own encoder, loaded and re-saved, would show
whether the keyboard decodes it as we do); the meaning of byte 5's high nibble (`0x32`, `0x42` vs `0x52`
in older sets: none occurred here); stereo compressed samples; the record-byte-4 low bits.
The keyboard-saved `RAM.KMP` also failed the reference's zone-order check (`sampledb.validate`:
multisample first zones not ascending), so keyboard-written maps don't always keep zones in
multisample order: readers must not rely on it.

## 16. Sound parameters (format `08 00`), decoded 2026-12-12

From one-change test sounds (t01, t02 …) made and saved on the keyboard, each diffed against the init-based `t00`. All offsets are into the
decompressed sound data. **Format `08 00` only**: other formats move the oscillator blocks and probably the common fields too. "Confirmed" = the stored value equals
the value set on the keyboard; "likely" = one test, the meaning follows from the change but isn't proven.

**Layout:** common part 0–449, then one **202-byte block per oscillator** from 450 (the 2-oscillator test
is 854 bytes, and its second block is a byte-for-byte copy of the first). Keys: C4 = 60.

### Common part
| Offset | Meaning | Evidence |
|---|---|---|
| 2 | flags: `0x04` Mono, `0x08` set with Legato (not with Legato Offset), `0x30` = note priority (`0x20` Last, `0x10` High; Low = `0x00`, untested), `0x40` Single Trigger, `0x80` Hold | t02–t07 |
| 8 / 9 | Transpose Range bottom / top key | top F6 = 89 (t10) |
| 217–282 | Insert FX 1 (type at 217? values at 220–223, 281–282): **not understood**, needs more tests | t5x |
| 423 | Oscillators Count | 1 → 2 (t01) |
| 431 | Legato type: 0 Off, 1 Legato, 2 Legato Offset | t03, t04 |
| 433–438 | Pitch EG: start level, attack time, attack level, decay time, release time, release level | t4x PEG (each set to 33) |
| 448 | Legato detect Max Time (ms) | 37 (t08) |
| 449 | Legato detect Max Range (semitones) | 9 (t09) |

### Oscillator block (block offset; + 450 for oscillator 1)
| Block | Meaning | Evidence |
|---|---|---|
| 0–7 | High multisample ID (user, §5.2); all zero = factory | |
| 8–9 | factory multisample internal number, u16 (not the display number: 278 = FTY 521) | the keyboard's own page |
| 11–12 | High level, linear u16, 0x8000 = 0 dB (`0x7fff` is also shown as 0.0) | −13.7 dB = `0x1a70` (t14) |
| 15 | High Stereo/Mono: 2 Stereo, 0 Left (1 = Right, likely) | t18 |
| 16–31 | Low layer, same layout as 0–15 | |
| 33 | Vel SW L→H | 77 (t15) |
| 34 / 35 | velocity range bottom / top | 33 / 99 (t22) |
| 36 / 37 | key range bottom / top | C3 48 / G5 79 (t21) |
| 39 | Trigger Mode (1 = Note Off VOn) | t20 |
| 40, 41 | set to 1 / 1 by the legato trigger test: second trigger pop-up and/or the legato trigger | t19, likely |
| 69 | Octave, signed | −1 (t11) |
| 70 | Transpose, signed | +5 (t12) |
| 71–72 | Tune, s16 cents | +37 (t13) |
| 81 | Portamento mode: 1 Rate, 9 Time (or on/off flags + mode) | t4x porta |
| 82 | Portamento time/rate | 37 |
| 85 / 86 | Pitch bend up / down, signed semitones | +7 / −13 |
| 155–156 | Amp level, linear u16 like 11–12 | −7.3 dB = `0x373c` (t24) |
| 157 | Amp velocity intensity | 41 (base 80) |
| 168 / 169 | velocity range scaling bottom / top ("scaled velocity") | 33 / 99 (t23) |
| 170–177 | Amp EG: start level, attack time, attack level, decay time, break level, slope time, sustain level, release time (0–99) | t2x (each set to 33) |
| 188 / 189 | Amp keyboard track: low key / low intensity (signed) | D1 26, −33 |
| 190 / 191 | Amp keyboard track: high key / high intensity | C3 48, +13 |
| 199 | Pan, 64 = centre | L23 = 41 (t25) |
| 95 | Filter type: 0 Low Pass Resonance (t00's type: a test set to it changed nothing), 1 Low + High Pass | round 2 |
| 96 | Filter Trim (0–99) | 93 ("tfilter lazy values 2") |
| 97 | Filter A Resonance (0–99) | 45 |
| 103 | Filter A Frequency (0–99) | 28 |
| 124 | Filter B Frequency (0–99), **likely**: left at 99 in the test, so not seen to change; block 103–107 (`63 32 12 00 11`) repeats at 124–128, which looks like the filter B copy | |
| 133–141 | Filter EG: start level, attack time, attack level, decay time, break level, slope time, sustain level, release time, release level. Levels signed (−99…+99), times 0–99 | screen of "tfilter lazy values": +63, 13, +82, 18, +41, 15, +99, 19, +27, all stored exactly |

Not tested yet: filter B frequency (confirm), filter EG intensity and the filter Mod page, LFOs, pitch EG intensity, amp LFO/modulation, damper, EQ, drum kits; the
mapping of the factory internal number to the display number; what the 0–99 EG values are in seconds.

### 16.1 Keyboard-set Track Controls override the sound (found 2026-12-12)

A keyboard set (and a style's keyboard tracks) changes the sound it selects with ordinary MIDI controllers at
tick 24 of the track (`Upper1.mid` etc.; §14 for the layout). Checked on one keyboard set's Upper 1 against its TRACK CONTROL page: every value matches.

| Track Control | Stored as | Display = value − 64 | Upper 1 example |
|---|---|---|---|
| Attack | CC73 | relative | 50 → −14 |
| Decay | CC75 | relative | 53 → −11 |
| Release | CC72 | relative | 62 → −2 |
| Cutoff | CC74 | relative | 85 → +21 |
| Resonance | CC71 | relative | 44 → −20 |
| LFO depth / speed / delay | CC77 / CC76 / CC78 (standard Korg; not present here, all 0) | relative | — |
| Portamento On | CC65 (127 = on) | — | on |
| Portamento Time | CC5 | absolute; **replaces** the sound's portamento time while on | 55 |
| Volume, reverb send, chorus/delay send | CC7, CC91, CC93 | absolute | 127, 13, 127 |
| Fine tune / coarse tune | RPN 0x0001 / RPN 0x0002 | 64 = 0 | 63 (−1), 52 (−12) |
| ? | NRPN 3/2–5 = 56, 66, 69, 90; NRPN 4/0 = 1, 4/1 = 0 | not decoded | |

So a sound converted for another sampler must be converted **per keyboard-set track**, not only from the sound: take
the sound's own values (§16), then apply these offsets and overrides. How far one relative step moves an EG
time or the cutoff (in sound units or in seconds/Hz) is still to be measured.

### 16.2 Drum kit data (format `08 00`), 2026-12-25

Offsets and layer order checked on all 152 format-8 kits of the backup. Kits built from these notes
**have not been loaded on the keyboard yet**.

- **0–652** common part and one oscillator-like block (same offsets as a sound's effects and common part).
- **653** 128 key entries of 29 bytes: u16 first layer @0, level u16 @2 (`7fff`), layer count @4, pan @5 (64 = centre, likely),
  `00` @6, sends @7–9 (*guess*; most common `28 60 60`), **exclusive group @10** (42/44/46 share group 1 in 50 kits),
  `00 00` @11, flags @13 (`05` in 89 %), layer velocity tops @14 (one byte per layer; `7f` = up to 127).
- **4365** `80` (128 keys; `81` in 2 kits), then the low byte of the number of layers.
- **4367** layers of 33 bytes, in key order: on/off @0, drum sample number (index + 1) u24 @1, level u16 @4 (`8000` = 0 dB),
  transpose s8 @6 and tune s8 @7 (*likely*), signed envelope offsets, probably attack @8 and decay @9 (`3f` = +63 is the most common), `1f 52 0a 01 63 00 5a 00 00 00 04 0f 00` @12
  (usual values), drum sample ID @25.

Drum sample record (126 bytes): name @0 (24), four layers @32 of 20 bytes (L index, R index, `ff`×8, two levels),
`01` @112, **family @113**, ID @118. A mono sample uses L only, a stereo sample names the same index in L and R.
Families by the names found: 0 kick, 1 snare/clap, 2 hi-hat, 3 tom, 4 cymbal, 5–7 percussion, `ff` none.
One-shot sample: record byte 4 = `02` (mono) / `12` (stereo); PCM loop start 0, end and +0x46 = frames − 1.

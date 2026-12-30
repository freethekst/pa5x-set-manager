# Keyboard tests: what is confirmed and what is open

Everything the app writes should be confirmed on a real Pa5X. File checks alone are not enough.

## Confirmed on a Pa5X

| Area | What works |
|---|---|
| Styles | Editing the XML (loop endings), renaming by file name, bank order from `metadir.json` |
| Sounds | Data re-compressed by our encoder; rename, move and copy within a bank |
| Moving sounds | Sounds moved and swapped by the app load into the right slots; styles and keyboard sets repointed by changing only the selection bytes play the right sounds |
| Import | Styles and a keyboard set imported into an empty set with their 30 sounds, 13 drum kits and 1,953 samples: loads with Load All, no messages, everything plays |
| Small sets | A set without SongBook and settings files loads |
| Banks | New banks show; a numbered, reordered style bank shows in the written order |
| Empty slots | A track whose sound slot is empty is silent; there is no error |
| Default target | The bank byte in a sound's directory entry is the bank the keyboard offers when loading |
| Missing drum sample | A kit that names one says so when loaded on its own, and still plays; Load All says nothing |

**Memory Info.** On the full reference set the app's figures match the keyboard's. On the small import set, the sample and drum sample counts match, but the preload figure was 7.5 % too high and the size 0.2 % too high. The app's size and preload figures are estimates until this is understood.

## Open

| Test | Why |
|---|---|
| Load All after a cleanup that removed records | Every later sample, zone and drum sample index has moved. File checks agree with the reference byte for byte |
| Add a sound with new samples to a full set, then Load All | New records at the end of `RAM.KMP`, new PCM files after the last |
| A sample stamped by another build, as it is and restamped | Is a foreign stamp really refused? |
| A brand-new WAV as a sample, and a drum kit built from the format notes | Right pitch and length, no clicks? |
| Names of 41 characters and more | Is 40 the real limit? |
| A bank whose `metadir.json` leaves out a file | Where does the keyboard show it? |
| A sound bank file with no entries, compared with no file | Which one does the keyboard write? |
| A set close to 420 MB of preload | Does the app's warning match the keyboard? |
| An MG set with normal content added, and removed again | Do the encrypted sounds still find their samples? |
| An older-format set after moving a drum kit | Is the rewritten fixed-size directory accepted? |
| Rename a favourite keyboard set or a style a SongBook entry uses | Does the keyboard follow, or does the link break? |

## For every test

- Back up the keyboard first. Load All replaces what is in it.
- The app writes a new set folder and re-reads it before the save counts as done.
- Every sample record's PCM address must match its audio entry, all standard folders must exist, and `RAM.KMP` keeps the System attribute.

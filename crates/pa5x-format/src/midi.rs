//! Just enough Standard MIDI File reading to see which sounds a clip selects and whether it plays
//! any notes.
//!
//! Track 0 of every Pa5X pattern, pad and keyboard-set part is a setup track that selects the
//! sound with `Bn 00 <MSB>`, `Bn 20 <LSB>`, `Cn <program>` (see `kst/PA5X_SET_FORMAT.md` §2.2).
//! Program changes follow `midi_programs` in `kst/analyze_set.py` (bank state is per channel and
//! carries across tracks); the note count follows `midi_summary` in `kst/style_tool.py`.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProgramChange {
    pub channel: u8,
    /// Bank Select MSB (CC 0) last seen on this channel, if any.
    pub msb: Option<u8>,
    /// Bank Select LSB (CC 32) last seen on this channel, if any.
    pub lsb: Option<u8>,
    pub program: u8,
    /// Byte offsets of the three values inside the file, for rewriting a selection in place
    /// (each is a single data byte, so repointing never changes the file's length).
    pub msb_at: Option<usize>,
    pub lsb_at: Option<usize>,
    pub program_at: usize,
}

impl ProgramChange {
    /// The same selection without positions, for comparing.
    pub fn selection(&self) -> (u8, Option<u8>, Option<u8>, u8) {
        (self.channel, self.msb, self.lsb, self.program)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MidiScan {
    pub programs: Vec<ProgramChange>,
    /// Note-on events with a velocity above zero.
    pub notes: u32,
    /// False if the data ended in the middle of an event (what was read before that is kept).
    pub complete: bool,
}

struct Cursor<'a> {
    b: &'a [u8],
    o: usize,
}

impl Cursor<'_> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.o).copied()
    }
    fn next(&mut self) -> Option<u8> {
        let v = self.peek()?;
        self.o += 1;
        Some(v)
    }
    fn vlq(&mut self) -> Option<usize> {
        let mut v = 0usize;
        loop {
            let c = self.next()?;
            v = (v << 7) | (c & 0x7F) as usize;
            if c < 0x80 {
                return Some(v);
            }
        }
    }
}

fn scan_tracks(c: &mut Cursor<'_>, out: &mut MidiScan) -> Option<()> {
    let mut bank = [[None::<(u8, usize)>; 2]; 16]; // (value, offset) of the last CC 0 / CC 32
    c.o = 14;
    while c.o + 8 <= c.b.len() {
        let len = u32::from_be_bytes(c.b[c.o + 4..c.o + 8].try_into().ok()?) as usize;
        c.o += 8;
        let end = c.o.checked_add(len)?;
        let mut running = 0u8;
        while c.o < end {
            c.vlq()?; // delta time
            let s = c.peek()?;
            if s == 0xFF {
                c.o += 2;
                let l = c.vlq()?;
                c.o = c.o.checked_add(l)?;
                continue;
            }
            if s == 0xF0 || s == 0xF7 {
                c.o += 1;
                let l = c.vlq()?;
                c.o = c.o.checked_add(l)?;
                continue;
            }
            if s & 0x80 != 0 {
                running = s;
                c.o += 1;
            }
            let ch = (running & 0x0F) as usize;
            match running & 0xF0 {
                0xC0 => {
                    let program_at = c.o;
                    let program = c.next()?;
                    let [msb, lsb] = bank[ch];
                    out.programs.push(ProgramChange {
                        channel: ch as u8,
                        msb: msb.map(|v| v.0),
                        lsb: lsb.map(|v| v.0),
                        program,
                        msb_at: msb.map(|v| v.1),
                        lsb_at: lsb.map(|v| v.1),
                        program_at,
                    });
                }
                0xD0 => c.o += 1,
                kind => {
                    let (d0, d1) = (c.next()?, c.next()?);
                    if kind == 0xB0 && d0 == 0 {
                        bank[ch][0] = Some((d1, c.o - 1));
                    } else if kind == 0xB0 && d0 == 32 {
                        bank[ch][1] = Some((d1, c.o - 1));
                    } else if kind == 0x90 && d1 > 0 {
                        out.notes += 1;
                    }
                }
            }
        }
        c.o = end;
    }
    Some(())
}

/// Scan a Standard MIDI File. Anything that isn't one gives an empty, complete result.
pub fn scan(smf: &[u8]) -> MidiScan {
    let mut out = MidiScan { complete: true, ..Default::default() };
    if smf.starts_with(b"MThd") {
        out.complete = scan_tracks(&mut Cursor { b: smf, o: 0 }, &mut out).is_some();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn smf(tracks: &[&[u8]]) -> Vec<u8> {
        let mut out = b"MThd\0\0\0\x06\0\x01".to_vec();
        out.extend_from_slice(&(tracks.len() as u16).to_be_bytes());
        out.extend_from_slice(&[0x01, 0x80]);
        for t in tracks {
            out.extend_from_slice(b"MTrk");
            out.extend_from_slice(&(t.len() as u32).to_be_bytes());
            out.extend_from_slice(t);
        }
        out
    }

    #[test]
    fn finds_the_sound_selection_and_counts_notes() {
        let setup: &[u8] = &[
            0x00, 0xFF, 0x58, 0x04, 4, 2, 24, 8, // time signature
            0x18, 0xF0, 0x08, 0x42, 0x7F, 0x78, 0x06, 0x01, 0x00, 0x01, 0xF7, // Korg setup marker
            0x00, 0xB3, 0x00, 121, // bank MSB
            0x00, 0x20, 64, // bank LSB, running status
            0x00, 0xC3, 5, // program
            0x00, 0xD3, 0, // channel pressure: one data byte
            0x00, 0xFF, 0x2F, 0x00,
        ];
        let pattern: &[u8] = &[
            0x8C, 0x00, 0x93, 60, 100, // note on (two-byte delta)
            0x60, 60, 0, // running status, velocity 0 = note off
            0x00, 0x93, 62, 1, 0x00, 0x83, 62, 64, 0x00, 0xFF, 0x2F, 0x00,
        ];
        let file = smf(&[setup, pattern]);
        let s = scan(&file);
        assert!(s.complete);
        assert_eq!(s.programs.len(), 1);
        let p = s.programs[0];
        assert_eq!(p.selection(), (3, Some(121), Some(64), 5));
        // the offsets point at exactly those three bytes
        assert_eq!((file[p.msb_at.unwrap()], file[p.lsb_at.unwrap()], file[p.program_at]), (121, 64, 5));
        assert_eq!(s.notes, 2);
    }

    #[test]
    fn program_without_bank_select_has_no_bank() {
        let s = scan(&smf(&[&[0x00, 0xC0, 9, 0x00, 0xFF, 0x2F, 0x00]]));
        assert_eq!(s.programs[0].selection(), (0, None, None, 9));
        assert_eq!((s.programs[0].msb_at, s.programs[0].lsb_at), (None, None));
    }

    #[test]
    fn truncated_or_foreign_data_never_panics() {
        let full = smf(&[&[0x00, 0xB0, 0x00, 121, 0x00, 0xB0, 0x20, 64, 0x00, 0xC0, 5, 0x00, 0x90, 60, 100]]);
        for cut in 0..full.len() {
            let _ = scan(&full[..cut]);
        }
        assert!(!scan(&full[..full.len() - 1]).complete);
        assert_eq!(scan(b"<xml/>"), MidiScan { complete: true, ..Default::default() });
    }
}

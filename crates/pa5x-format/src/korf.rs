//! KORF chunk container: sounds (`.PCG`), samples (`.PCM`), multisamples (`.KMP`), SongBook
//! (`.SBD`/`.SBL`), globals (`.GBL`) and presets (`.MPR`, `.MTP`, `.MXP`, `.QTP`).
//!
//! ```text
//! u32 0x01000114   u32 size                       (outer container)
//!   02000018  header   "0b 00 00 00 00 00 00 KORF 00"
//!   0501xx18  directory: one entry per data chunk, in the same order
//!   ........  data chunks (last id byte & 0x20 = OC31-compressed)
//!   fe000018  "KBEG" u32 offset of the directory and of every data chunk, "KEND" u32 count
//! ```
//! Directory entry: `u16 len, u16 nfields, nfields × (u16 tag, u16 len, bytes), 4-byte check`.
//! Older Pa5X sound banks have a directory chunk `0500xx18` of fixed 24-byte records instead:
//! `name 18, type, bank, slot, format, 2 bytes`, no check value. Such entries are read into the
//! same fields (name, address, format, and [`tag::FIXED_REST`]) and written back the same way.
//! Mirrors `KorfFile` / `KorfEntry` in `kst/kstlib.py`. Parsing borrows chunk payloads from the
//! input, so a 7 MB PCM file is indexed without copying its audio.

use crate::check::entry_check;
use crate::util::{be16, be32, latin1_decode, take, trim_nul};
use crate::{oc31, FormatError, Result};
use std::borrow::Cow;

pub const MAGIC: [u8; 4] = [0x01, 0x00, 0x01, 0x14];
pub const INDEX_CHUNK_ID: [u8; 4] = [0xFE, 0x00, 0x00, 0x18];
/// Bit in the last chunk-id byte that marks an OC31-compressed payload.
pub const COMPRESSED_FLAG: u8 = 0x20;
/// Bit in the last chunk-id byte of encrypted MG content (sounds `10..78`, audio `12020050`).
/// Such a payload can be copied, never read or changed.
pub const ENCRYPTED_FLAG: u8 = 0x40;

/// Directory field tags.
pub mod tag {
    /// `[type, bank, slot]`
    pub const ADDRESS: u16 = 0;
    /// `[format, 0]`, matches chunk-id byte 1
    pub const FORMAT: u16 = 1;
    pub const NAME: u16 = 2;
    /// 8-byte sample ID (PCM entries)
    pub const SAMPLE_ID: u16 = 4;
    pub const TIMESTAMP: u16 = 5;
    /// Free-text history / build stamp, e.g. `Z105A ORT v1.4.3`
    pub const HISTORY: u16 = 6;
    /// Not in the file: the last byte of a fixed 24-byte directory record, kept so it is written back.
    pub const FIXED_REST: u16 = 0xFFFF;
}

/// Size of one record in a fixed (older) directory, and of the name in it.
pub const FIXED_RECORD: usize = 24;
pub const FIXED_NAME: usize = 18;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub tag: u16,
    pub data: Vec<u8>,
}

/// One directory entry together with its data chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry<'a> {
    /// Fields in file order.
    pub fields: Vec<Field>,
    /// The check value as stored in the file. [`KorfFile::build`] never writes this; it always
    /// recomputes the value so renames, moves and copies stay valid.
    pub stored_check: [u8; 4],
    pub chunk_id: [u8; 4],
    /// Chunk payload exactly as stored (still compressed if [`Entry::compressed`]).
    pub payload: Cow<'a, [u8]>,
}

impl<'a> Entry<'a> {
    pub fn field(&self, tag: u16) -> Option<&[u8]> {
        self.fields.iter().find(|f| f.tag == tag).map(|f| f.data.as_slice())
    }

    /// Replace a field's bytes, or append the field if the entry doesn't have it yet.
    pub fn set_field(&mut self, tag: u16, data: Vec<u8>) {
        match self.fields.iter_mut().find(|f| f.tag == tag) {
            Some(f) => f.data = data,
            None => self.fields.push(Field { tag, data }),
        }
    }

    /// Name bytes up to the first NUL (tag 2).
    pub fn name_bytes(&self) -> &[u8] {
        trim_nul(self.field(tag::NAME).unwrap_or(&[]))
    }

    pub fn name(&self) -> String {
        latin1_decode(self.name_bytes())
    }

    pub fn kind(&self) -> Option<u8> {
        self.field(tag::ADDRESS)?.first().copied()
    }

    pub fn bank(&self) -> Option<u8> {
        self.field(tag::ADDRESS)?.get(1).copied()
    }

    pub fn slot(&self) -> Option<u8> {
        self.field(tag::ADDRESS)?.get(2).copied()
    }

    pub fn compressed(&self) -> bool {
        self.chunk_id[3] & COMPRESSED_FLAG != 0
    }

    /// Encrypted MG content: its payload cannot be read.
    pub fn encrypted(&self) -> bool {
        self.chunk_id[3] & ENCRYPTED_FLAG != 0
    }

    /// The chunk's data, decompressed if needed.
    pub fn data(&self) -> Result<Cow<'_, [u8]>> {
        if self.encrypted() {
            return Err(FormatError::Invalid("encrypted MG content".into()));
        }
        if self.compressed() {
            oc31::decompress(&self.payload).map(Cow::Owned)
        } else {
            Ok(Cow::Borrowed(&self.payload))
        }
    }

    /// Store new data. `compress: None` keeps the chunk's current compression state.
    pub fn set_data(&mut self, raw: Vec<u8>, compress: Option<bool>) -> Result<()> {
        let compress = compress.unwrap_or(self.compressed());
        self.payload = Cow::Owned(if compress { oc31::compress(&raw)? } else { raw });
        if compress {
            self.chunk_id[3] |= COMPRESSED_FLAG;
        } else {
            self.chunk_id[3] &= !COMPRESSED_FLAG;
        }
        Ok(())
    }

    /// The directory bytes the check value covers: `[u16 len][u16 nfields][fields...]`.
    pub fn directory_head(&self) -> Result<Vec<u8>> {
        let too_big = || FormatError::Invalid("directory entry does not fit 16-bit lengths".into());
        let mut out = vec![0, 0];
        out.extend_from_slice(&u16::try_from(self.fields.len()).map_err(|_| too_big())?.to_be_bytes());
        for f in &self.fields {
            out.extend_from_slice(&f.tag.to_be_bytes());
            out.extend_from_slice(&u16::try_from(f.data.len()).map_err(|_| too_big())?.to_be_bytes());
            out.extend_from_slice(&f.data);
        }
        // the length counts the field block plus the 4 check bytes, not itself
        let len = u16::try_from(out.len() - 2 + 4).map_err(|_| too_big())?;
        out[..2].copy_from_slice(&len.to_be_bytes());
        Ok(out)
    }

    /// The check value this entry must carry (see [`crate::check`]).
    pub fn computed_check(&self) -> Result<[u8; 4]> {
        Ok(entry_check(&self.directory_head()?))
    }

    /// This entry as a record of the older fixed directory: `name 18, type, bank, slot, format, 2 bytes`.
    pub fn fixed_record(&self) -> Result<[u8; FIXED_RECORD]> {
        let name = self.name_bytes();
        if name.len() > FIXED_NAME {
            return Err(FormatError::Invalid(format!(
                "\"{}\" is longer than the {FIXED_NAME} characters this older sound bank can hold",
                latin1_decode(name)
            )));
        }
        let mut r = [0u8; FIXED_RECORD];
        r[..name.len()].copy_from_slice(name);
        let mut put = |at: usize, tag: u16, len: usize| -> Result<()> {
            let f = self.field(tag).filter(|f| f.len() == len);
            let f = f.ok_or_else(|| FormatError::Invalid(format!("entry has no {len}-byte field {tag} for an older sound bank")))?;
            r[at..at + len].copy_from_slice(f);
            Ok(())
        };
        put(18, tag::ADDRESS, 3)?;
        put(21, tag::FORMAT, 2)?;
        put(23, tag::FIXED_REST, 1)?;
        Ok(r)
    }

    pub fn into_owned(self) -> Entry<'static> {
        Entry {
            fields: self.fields,
            stored_check: self.stored_check,
            chunk_id: self.chunk_id,
            payload: Cow::Owned(self.payload.into_owned()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KorfFile<'a> {
    pub header_id: [u8; 4],
    pub header_payload: Vec<u8>,
    pub dir_chunk_id: [u8; 4],
    pub entries: Vec<Entry<'a>>,
    /// Whether the file ends with a KBEG/KEND index chunk.
    pub kbeg_present: bool,
}

/// Position of one chunk inside a KORF file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkRef {
    pub id: [u8; 4],
    /// Offset of the payload (the 8-byte chunk header sits just before it).
    pub offset: usize,
    pub len: usize,
}

/// List the chunks of a KORF file without copying or decoding anything.
pub fn chunks(b: &[u8]) -> Result<Vec<ChunkRef>> {
    if b.get(..4) != Some(&MAGIC[..]) {
        return Err(FormatError::WrongMagic { expected: "KORF" });
    }
    let end = 8usize
        .checked_add(be32(b, 4)? as usize)
        .filter(|&e| e <= b.len())
        .ok_or(FormatError::Truncated { offset: b.len() })?;
    let mut out = Vec::new();
    let mut o = 8;
    while o < end {
        let id = take(b, o, 4)?.try_into().expect("4 bytes");
        let len = be32(b, o + 4)? as usize;
        if len > end - o - 8 {
            return Err(FormatError::Truncated { offset: o });
        }
        out.push(ChunkRef { id, offset: o + 8, len });
        o += 8 + len;
    }
    Ok(out)
}

impl<'a> KorfFile<'a> {
    pub fn parse(b: &'a [u8]) -> Result<Self> {
        let all = chunks(b)?;
        if all.len() < 2 {
            return Err(FormatError::Invalid("KORF file has no header or directory chunk".into()));
        }
        let payload = |c: &ChunkRef| &b[c.offset..c.offset + c.len];
        let dir = payload(&all[1]);
        let kbeg_present = all.iter().any(|c| c.id[0] == 0xFE);
        let mut entries = Vec::new();
        if all[1].id[1] == 0 {
            // older layout: fixed 24-byte records, no check values
            let data: Vec<&ChunkRef> = all[2..].iter().filter(|c| c.id[0] != 0xFE).collect();
            if dir.len() != data.len() * FIXED_RECORD {
                return Err(FormatError::Invalid(format!(
                    "fixed directory is {} bytes for {} entries of {FIXED_RECORD}",
                    dir.len(),
                    data.len()
                )));
            }
            for (r, c) in dir.chunks_exact(FIXED_RECORD).zip(data) {
                let fields = vec![
                    Field { tag: tag::NAME, data: r[..FIXED_NAME].to_vec() },
                    Field { tag: tag::ADDRESS, data: r[18..21].to_vec() },
                    Field { tag: tag::FORMAT, data: r[21..23].to_vec() },
                    Field { tag: tag::FIXED_REST, data: r[23..24].to_vec() },
                ];
                let mut e = Entry { fields, stored_check: [0; 4], chunk_id: c.id, payload: Cow::Borrowed(payload(c)) };
                e.stored_check = e.computed_check()?; // there is none in the file
                entries.push(e);
            }
            return Ok(KorfFile {
                header_id: all[0].id,
                header_payload: payload(&all[0]).to_vec(),
                dir_chunk_id: all[1].id,
                entries,
                kbeg_present,
            });
        }
        let mut p = 0;
        for c in all[2..].iter().filter(|c| c.id[0] != 0xFE) {
            let len = be16(dir, p)? as usize;
            let e = take(dir, p + 2, len)?;
            p += 2 + len;
            let n = be16(e, 0)?;
            let mut q = 2;
            let mut fields = Vec::with_capacity(n as usize);
            for _ in 0..n {
                let tag = be16(e, q)?;
                let l = be16(e, q + 2)? as usize;
                fields.push(Field { tag, data: take(e, q + 4, l)?.to_vec() });
                q += 4 + l;
            }
            let stored_check = <[u8; 4]>::try_from(&e[q..]).map_err(|_| {
                FormatError::Invalid(format!("directory entry ends with {} bytes, expected a 4-byte check", e.len() - q))
            })?;
            entries.push(Entry { fields, stored_check, chunk_id: c.id, payload: Cow::Borrowed(payload(c)) });
        }
        if p != dir.len() {
            return Err(FormatError::Invalid("directory not fully consumed".into()));
        }
        Ok(KorfFile {
            header_id: all[0].id,
            header_payload: payload(&all[0]).to_vec(),
            dir_chunk_id: all[1].id,
            entries,
            kbeg_present,
        })
    }

    /// Serialise: directory with freshly computed check values, data chunks, and a rebuilt
    /// KBEG/KEND index. A keyboard-written file rebuilds to the identical bytes.
    pub fn build(&self) -> Result<Vec<u8>> {
        let too_big = || FormatError::Invalid("KORF chunk larger than 4 GiB".into());
        let mut dir = Vec::new();
        for e in &self.entries {
            if self.fixed_directory() {
                dir.extend_from_slice(&e.fixed_record()?);
                continue;
            }
            let head = e.directory_head()?;
            let check = entry_check(&head);
            dir.extend_from_slice(&head);
            dir.extend_from_slice(&check);
        }
        let total: usize = self.entries.iter().map(|e| 8 + e.payload.len()).sum();
        let mut out = Vec::with_capacity(8 + 8 + self.header_payload.len() + 8 + dir.len() + total + 24 + 4 * self.entries.len());
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(&[0; 4]);
        let mut offsets: Vec<u32> = Vec::with_capacity(self.entries.len() + 1);
        let mut chunk = |out: &mut Vec<u8>, id: &[u8; 4], payload: &[u8], indexed: bool| -> Result<()> {
            if indexed {
                offsets.push(u32::try_from(out.len()).map_err(|_| too_big())?);
            }
            out.extend_from_slice(id);
            out.extend_from_slice(&u32::try_from(payload.len()).map_err(|_| too_big())?.to_be_bytes());
            out.extend_from_slice(payload);
            Ok(())
        };
        chunk(&mut out, &self.header_id, &self.header_payload, false)?;
        chunk(&mut out, &self.dir_chunk_id, &dir, true)?;
        for e in &self.entries {
            chunk(&mut out, &e.chunk_id, &e.payload, true)?;
        }
        if self.kbeg_present {
            let mut kb = Vec::with_capacity(12 + 4 * offsets.len());
            kb.extend_from_slice(b"KBEG");
            for o in &offsets {
                kb.extend_from_slice(&o.to_be_bytes());
            }
            kb.extend_from_slice(b"KEND");
            kb.extend_from_slice(&(offsets.len() as u32).to_be_bytes());
            out.extend_from_slice(&INDEX_CHUNK_ID);
            out.extend_from_slice(&(kb.len() as u32).to_be_bytes());
            out.extend_from_slice(&kb);
        }
        let inner = u32::try_from(out.len() - 8).map_err(|_| too_big())?;
        out[4..8].copy_from_slice(&inner.to_be_bytes());
        Ok(out)
    }

    /// The older directory layout of fixed 24-byte records (directory chunk `0500xx18`).
    pub fn fixed_directory(&self) -> bool {
        self.dir_chunk_id[1] == 0
    }

    /// Entries whose stored check value is wrong (the keyboard drops such an entry and every
    /// entry after it). Returns their indices.
    pub fn bad_checks(&self) -> Result<Vec<usize>> {
        let mut bad = Vec::new();
        if self.fixed_directory() {
            return Ok(bad); // no check values in this layout
        }
        for (i, e) in self.entries.iter().enumerate() {
            if e.computed_check()? != e.stored_check {
                bad.push(i);
            }
        }
        Ok(bad)
    }

    pub fn into_owned(self) -> KorfFile<'static> {
        KorfFile {
            header_id: self.header_id,
            header_payload: self.header_payload,
            dir_chunk_id: self.dir_chunk_id,
            entries: self.entries.into_iter().map(Entry::into_owned).collect(),
            kbeg_present: self.kbeg_present,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> KorfFile<'static> {
        let entry = |slot: u8, name: &[u8], payload: &'static [u8]| {
            let mut n = name.to_vec();
            n.resize(24, 0);
            Entry {
                fields: vec![
                    Field { tag: tag::NAME, data: n },
                    Field { tag: tag::ADDRESS, data: vec![4, 0x1C, slot] },
                    Field { tag: tag::FORMAT, data: vec![8, 0] },
                ],
                stored_check: [0; 4],
                chunk_id: [0x10, 0x08, 0x00, 0x18],
                payload: Cow::Borrowed(payload),
            }
        };
        KorfFile {
            header_id: [2, 0, 0, 0x18],
            header_payload: b"\x0b\0\0\0\0\0\0KORF\0".to_vec(),
            dir_chunk_id: [5, 1, 0, 0x18],
            entries: vec![entry(0, b"Piano", b"first payload"), entry(1, b"Strings", b"second")],
            kbeg_present: true,
        }
    }

    #[test]
    fn build_then_parse_round_trips() {
        let f = sample();
        let b = f.build().unwrap();
        let p = KorfFile::parse(&b).unwrap();
        assert_eq!(p.entries.len(), 2);
        assert_eq!(p.entries[1].name(), "Strings");
        assert_eq!(p.entries[1].slot(), Some(1));
        assert!(p.bad_checks().unwrap().is_empty(), "build writes valid check values");
        assert_eq!(p.build().unwrap(), b);
        // the index lists the directory and both data chunks
        let idx = chunks(&b).unwrap().pop().unwrap();
        assert_eq!(idx.id, INDEX_CHUNK_ID);
        assert_eq!(&b[idx.offset..idx.offset + 4], b"KBEG");
        assert_eq!(&b[idx.offset + idx.len - 4..idx.offset + idx.len], &[0, 0, 0, 3]);
    }

    #[test]
    fn older_fixed_directory_reads_and_rebuilds_byte_for_byte() {
        let mut f = sample();
        f.dir_chunk_id = [5, 0, 0, 0x18];
        for e in &mut f.entries {
            e.fields = vec![
                Field { tag: tag::NAME, data: { let mut n = e.name_bytes().to_vec(); n.resize(FIXED_NAME, 0); n } },
                Field { tag: tag::ADDRESS, data: e.field(tag::ADDRESS).unwrap().to_vec() },
                Field { tag: tag::FORMAT, data: vec![5, 0] },
                Field { tag: tag::FIXED_REST, data: vec![0] },
            ];
        }
        let b = f.build().unwrap();
        let dir = chunks(&b).unwrap()[1];
        assert_eq!(dir.len, 2 * FIXED_RECORD);
        assert_eq!(&b[dir.offset..dir.offset + 24], b"Piano\0\0\0\0\0\0\0\0\0\0\0\0\0\x04\x1c\x00\x05\x00\x00");
        let p = KorfFile::parse(&b).unwrap();
        assert!(p.fixed_directory());
        assert_eq!((p.entries[1].name(), p.entries[1].slot(), p.entries[1].kind()), ("Strings".into(), Some(1), Some(4)));
        assert!(p.bad_checks().unwrap().is_empty());
        assert_eq!(p.build().unwrap(), b);
        let mut long = p.clone();
        long.entries[0].set_field(tag::NAME, b"A name of nineteen!".to_vec());
        assert!(long.build().is_err(), "a name that doesn't fit 18 bytes is refused, not cut");
    }

    #[test]
    fn set_data_toggles_the_compressed_flag() {
        let mut f = sample();
        let raw: Vec<u8> = b"abcdabcdabcdabcdabcdabcdabcdabcd".repeat(8);
        f.entries[0].set_data(raw.clone(), Some(true)).unwrap();
        assert!(f.entries[0].compressed());
        assert_eq!(&f.entries[0].payload[..4], b"OC31");
        assert_eq!(f.entries[0].data().unwrap(), raw);
        f.entries[0].set_data(raw.clone(), Some(false)).unwrap();
        assert!(!f.entries[0].compressed());
        assert_eq!(f.entries[0].payload, raw);
    }

    #[test]
    fn damaged_input_is_an_error_not_a_panic() {
        let b = sample().build().unwrap();
        for cut in 0..b.len() {
            assert!(KorfFile::parse(&b[..cut]).is_err(), "cut at {cut}");
        }
    }
}

//! `MULTISMP/RAM.KMP` body (chunk `11080018`): every user sample record, drum sample, zone and
//! multisample of a set.
//!
//! | Offset | Size | Contents |
//! |---|---|---|
//! | 0 | 16 | u16 ×8: `0x0103, 0, nSamples, 0, nDrumSamples, 0, nZones, 0` |
//! | 16 | 2 | padding |
//! | 18 | nSamples × 122 | sample records |
//! | … | nDrumSamples × 126 | drum-sample records |
//! | … | nZones × 16 | zones |
//! | … to end | n × 176 | multisamples |
//!
//! Cross-references (verified on every record of a real set):
//! - zone → sample: u32 index at +0 (`FFFFFFFF` = empty)
//! - drum sample → sample: u32 index at +32+20k and +36+20k, k = 0..3 (4 layers, L/R)
//! - multisample → zones: u16 first zone at +34; zones are contiguous in multisample order
//! - sample → PCM audio: 8-byte ID at +107; PCM address at +115 (file number − 1) and +116 (slot)
//!
//! Mirrors `KMP` in `kst/kstlib.py` and the record model of `SampleDB` in `kst/sampledb.py`.
//! Records are kept as raw bytes so unknown fields survive every edit untouched.

use crate::util::trim_nul;
use crate::{FormatError, Result};
use std::collections::HashMap;
use std::ops::Range;

pub const SAMPLE_REC: usize = 122;
pub const DRUM_REC: usize = 126;
pub const ZONE_REC: usize = 16;
pub const MS_REC: usize = 176;
pub const SAMPLE_BASE: usize = 18;
/// "No sample" in a zone or drum-sample layer.
pub const NONE: u32 = 0xFFFF_FFFF;
/// Offsets of the 8 sample indices inside a drum-sample record.
pub const DRUM_REFS: [usize; 8] = [32, 36, 52, 56, 72, 76, 92, 96];

pub type SampleRec = [u8; SAMPLE_REC];
pub type DrumRec = [u8; DRUM_REC];
pub type ZoneRec = [u8; ZONE_REC];
pub type MsRec = [u8; MS_REC];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kmp {
    /// The 8 header words as read. The three counts are rewritten from the tables on build.
    pub header: [u16; 8],
    pub pad: [u8; 2],
    pub samples: Vec<SampleRec>,
    pub drums: Vec<DrumRec>,
    pub zones: Vec<ZoneRec>,
    pub multisamples: Vec<MsRec>,
}

fn u32_at(r: &[u8], o: usize) -> u32 {
    u32::from_be_bytes([r[o], r[o + 1], r[o + 2], r[o + 3]])
}

fn index(v: u32) -> Option<u32> {
    (v != NONE).then_some(v)
}

fn table<const N: usize>(raw: &[u8], at: usize, count: usize) -> Result<Vec<[u8; N]>> {
    let bytes = crate::util::take(raw, at, count * N)?;
    Ok(bytes.chunks_exact(N).map(|c| c.try_into().expect("exact chunk")).collect())
}

impl Kmp {
    /// Parse the (uncompressed) data of the KMP chunk.
    pub fn parse(raw: &[u8]) -> Result<Self> {
        let h = crate::util::take(raw, 0, SAMPLE_BASE)?;
        let mut header = [0u16; 8];
        for (i, w) in header.iter_mut().enumerate() {
            *w = u16::from_be_bytes([h[2 * i], h[2 * i + 1]]);
        }
        let (ns, nd, nz) = (header[2] as usize, header[4] as usize, header[6] as usize);
        let d0 = SAMPLE_BASE + ns * SAMPLE_REC;
        let z0 = d0 + nd * DRUM_REC;
        let m0 = z0 + nz * ZONE_REC;
        let rest = raw.len().checked_sub(m0).ok_or(FormatError::Truncated { offset: raw.len() })?;
        if rest % MS_REC != 0 {
            return Err(FormatError::Invalid(format!(
                "KMP multisample table is {rest} bytes, not a multiple of {MS_REC}"
            )));
        }
        Ok(Kmp {
            header,
            pad: [h[16], h[17]],
            samples: table(raw, SAMPLE_BASE, ns)?,
            drums: table(raw, d0, nd)?,
            zones: table(raw, z0, nz)?,
            multisamples: table(raw, m0, rest / MS_REC)?,
        })
    }

    /// Serialise, with the header counts taken from the tables.
    pub fn build(&self) -> Result<Vec<u8>> {
        let count = |n: usize, what: &str| {
            u16::try_from(n).map_err(|_| FormatError::Invalid(format!("too many {what} for a KMP header: {n}")))
        };
        let mut h = self.header;
        h[2] = count(self.samples.len(), "samples")?;
        h[4] = count(self.drums.len(), "drum samples")?;
        h[6] = count(self.zones.len(), "zones")?;
        let mut out = Vec::with_capacity(
            SAMPLE_BASE
                + self.samples.len() * SAMPLE_REC
                + self.drums.len() * DRUM_REC
                + self.zones.len() * ZONE_REC
                + self.multisamples.len() * MS_REC,
        );
        for w in h {
            out.extend_from_slice(&w.to_be_bytes());
        }
        out.extend_from_slice(&self.pad);
        out.extend_from_slice(self.samples.as_flattened());
        out.extend_from_slice(self.drums.as_flattened());
        out.extend_from_slice(self.zones.as_flattened());
        out.extend_from_slice(self.multisamples.as_flattened());
        Ok(out)
    }

    // ---- samples: [59 params][8][8 zero][name 32][PCM id 8][file-1][slot][2][rate u16][root key]

    pub fn sample_name(&self, i: usize) -> &[u8] {
        trim_nul(&self.samples[i][75..107])
    }

    /// 8-byte ID shared with the PCM chunk header (+8) and the PCM directory entry (tag 4).
    pub fn sample_pcm_id(&self, i: usize) -> [u8; 8] {
        self.samples[i][107..115].try_into().expect("8 bytes")
    }

    /// `(PCM file number − 1, slot)`; must equal bytes 1 and 2 of the PCM entry's tag 0, or the
    /// keyboard reports "unlinked samples" on Load All.
    pub fn sample_pcm_address(&self, i: usize) -> (u8, u8) {
        (self.samples[i][115], self.samples[i][116])
    }

    pub fn sample_rate(&self, i: usize) -> u16 {
        u16::from_be_bytes([self.samples[i][119], self.samples[i][120]])
    }

    pub fn sample_root_key(&self, i: usize) -> u8 {
        self.samples[i][121]
    }

    pub fn sample_is_stereo(&self, i: usize) -> bool {
        self.samples[i][4] & 0x10 != 0
    }

    /// Korg-compressed audio (1 byte per frame per channel); PCM format byte `0x80`.
    pub fn sample_is_compressed(&self, i: usize) -> bool {
        self.samples[i][5] == 0x52
    }

    // ---- zones: u32 sample, u16, u16 level, u16, top key, root key, 4×0

    pub fn zone_sample(&self, z: usize) -> Option<u32> {
        index(u32_at(&self.zones[z], 0))
    }

    pub fn zone_top_key(&self, z: usize) -> u8 {
        self.zones[z][10]
    }

    pub fn zone_root_key(&self, z: usize) -> u8 {
        self.zones[z][11]
    }

    // ---- multisamples: [name 24][10][u16 first zone][keymap 128][4][id 8]

    pub fn ms_name(&self, j: usize) -> &[u8] {
        trim_nul(&self.multisamples[j][..24])
    }

    pub fn ms_first_zone(&self, j: usize) -> u16 {
        u16::from_be_bytes([self.multisamples[j][34], self.multisamples[j][35]])
    }

    /// Key → zone number relative to the multisample's first zone (`FF` = no zone).
    pub fn ms_keymap(&self, j: usize) -> &[u8; 128] {
        self.multisamples[j][36..164].try_into().expect("128 bytes")
    }

    pub fn ms_id(&self, j: usize) -> [u8; 8] {
        self.multisamples[j][168..176].try_into().expect("8 bytes")
    }

    /// Number of zones the keymap reaches (highest mapped zone + 1).
    pub fn ms_keymap_zone_count(&self, j: usize) -> usize {
        self.ms_keymap(j).iter().filter(|&&k| k != 0xFF).max().map_or(0, |&m| m as usize + 1)
    }

    /// The zones a multisample owns: from its first zone up to the next multisample's.
    pub fn ms_zone_range(&self, j: usize) -> Range<usize> {
        let next = if j + 1 < self.multisamples.len() { self.ms_first_zone(j + 1) as usize } else { self.zones.len() };
        self.ms_first_zone(j) as usize..next
    }

    pub fn ms_index_by_id(&self) -> HashMap<[u8; 8], usize> {
        (0..self.multisamples.len()).map(|j| (self.ms_id(j), j)).collect()
    }

    // ---- drum samples: 4 layers × (L, R) sample indices; 8-byte id in the last 8 bytes

    pub fn drum_id(&self, i: usize) -> [u8; 8] {
        self.drums[i][118..126].try_into().expect("8 bytes")
    }

    /// The 8 sample references of a drum sample: layer k is `[2k]` (L) and `[2k + 1]` (R).
    pub fn drum_sample_refs(&self, i: usize) -> [Option<u32>; 8] {
        DRUM_REFS.map(|o| index(u32_at(&self.drums[i], o)))
    }

    pub fn drum_index_by_id(&self) -> HashMap<[u8; 8], usize> {
        (0..self.drums.len()).map(|i| (self.drum_id(i), i)).collect()
    }

    /// Internal consistency, the same checks `SampleDB.validate` makes: every zone and drum layer
    /// points at an existing sample, first zones start at 0 and never go backwards, and no two
    /// samples claim the same PCM file/slot.
    pub fn validate(&self) -> Result<()> {
        let bad = |m: String| Err(FormatError::Invalid(m));
        let ns = self.samples.len() as u32;
        for z in 0..self.zones.len() {
            if let Some(s) = self.zone_sample(z).filter(|&s| s >= ns) {
                return bad(format!("zone {z} points at sample {s} of {ns}"));
            }
        }
        for i in 0..self.drums.len() {
            if let Some(s) = self.drum_sample_refs(i).into_iter().flatten().find(|&s| s >= ns) {
                return bad(format!("drum sample {i} points at sample {s} of {ns}"));
            }
        }
        let mut last = 0;
        for j in 0..self.multisamples.len() {
            let f = self.ms_first_zone(j);
            if j == 0 && f != 0 {
                return bad(format!("first multisample starts at zone {f}, not 0"));
            }
            if f < last {
                return bad(format!("multisample {j} starts at zone {f}, before the previous one ({last})"));
            }
            last = f;
        }
        if let Some(&(f, s)) = self.address_clashes().first() {
            return bad(format!("two samples claim PCM file {} slot {s}", f as u32 + 1));
        }
        Ok(())
    }

    /// Everything [`Kmp::validate`] checks except that PCM addresses are unique: what an edit
    /// must keep right even in a table that came with clashing addresses.
    pub fn validate_links(&self) -> Result<()> {
        let mut copy = self.clone();
        for (i, rec) in copy.samples.iter_mut().enumerate() {
            (rec[115], rec[116]) = ((i >> 8) as u8, i as u8); // unique, so only the links are judged
        }
        copy.validate()
    }

    /// `(PCM file number − 1, slot)` addresses that sample records with different audio claim.
    /// Records naming the same audio (same sample ID) may share its address: sets merged by
    /// other tools do this, and both records then play the one entry.
    pub fn address_clashes(&self) -> Vec<(u8, u8)> {
        let mut seen: HashMap<(u8, u8), [u8; 8]> = HashMap::with_capacity(self.samples.len());
        let mut out = Vec::new();
        for i in 0..self.samples.len() {
            let a = self.sample_pcm_address(i);
            let id = self.sample_pcm_id(i);
            if seen.insert(a, id).is_some_and(|was| was != id) && !out.contains(&a) {
                out.push(a);
            }
        }
        out
    }
}

/// The older sample map (chunk `11050018`, "format 5"), read only. The Pa5X loads it; saving the
/// set on the keyboard (Save All) writes the current format. Layout (checked
/// on a real set: every cross-reference resolves and every sample's address matches its audio):
///
/// | Table | Record | Fields |
/// |---|---|---|
/// | header | 10 | u16 `0x0103`, then u16 counts: samples, drum samples, zones, multisamples |
/// | samples | 111 | `[60 params]…[name 16 @80][PCM id 8 @96][file−1 @104][slot @105]…[rate u16 @108][root key @110]` |
/// | drum samples | 48 | u16 sample indices L @0, R @2 (`FFFF` = none); `[name @8]`; id 8 @40 |
/// | zones | 20 | u16 sample index @0 (`FFFF` = none), top key @3, root key @4 |
/// | multisamples | 166 | `[2][name 24 @2][u16 first zone @26][keymap 128 @28]`, zone count @156, id 8 @158 |
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KmpV5 {
    pub samples: Vec<[u8; V5_SAMPLE]>,
    pub drums: Vec<[u8; V5_DRUM]>,
    pub zones: Vec<[u8; V5_ZONE]>,
    pub multisamples: Vec<[u8; V5_MS]>,
}

pub const V5_SAMPLE: usize = 111;
pub const V5_DRUM: usize = 48;
pub const V5_ZONE: usize = 20;
pub const V5_MS: usize = 166;
const V5_HEADER: usize = 10;
const NONE16: u16 = 0xFFFF;

fn index16(r: &[u8], o: usize) -> Option<u32> {
    let v = u16::from_be_bytes([r[o], r[o + 1]]);
    (v != NONE16).then_some(v as u32)
}

impl KmpV5 {
    pub fn parse(raw: &[u8]) -> Result<Self> {
        let h = crate::util::take(raw, 0, V5_HEADER)?;
        let n: Vec<usize> = (0..4).map(|i| u16::from_be_bytes([h[2 + 2 * i], h[3 + 2 * i]]) as usize).collect();
        let size = V5_HEADER + n[0] * V5_SAMPLE + n[1] * V5_DRUM + n[2] * V5_ZONE + n[3] * V5_MS;
        if size != raw.len() {
            return Err(FormatError::Invalid(format!("older-format sample map is {} bytes, its counts make {size}", raw.len())));
        }
        let d0 = V5_HEADER + n[0] * V5_SAMPLE;
        let z0 = d0 + n[1] * V5_DRUM;
        let m0 = z0 + n[2] * V5_ZONE;
        Ok(KmpV5 { samples: table(raw, V5_HEADER, n[0])?, drums: table(raw, d0, n[1])?, zones: table(raw, z0, n[2])?, multisamples: table(raw, m0, n[3])? })
    }

    pub fn sample_name(&self, i: usize) -> &[u8] {
        trim_nul(&self.samples[i][80..96])
    }
    pub fn sample_pcm_id(&self, i: usize) -> [u8; 8] {
        self.samples[i][96..104].try_into().expect("8 bytes")
    }
    pub fn sample_pcm_address(&self, i: usize) -> (u8, u8) {
        (self.samples[i][104], self.samples[i][105])
    }
    pub fn sample_rate(&self, i: usize) -> u16 {
        u16::from_be_bytes([self.samples[i][108], self.samples[i][109]])
    }
    pub fn sample_root_key(&self, i: usize) -> u8 {
        self.samples[i][110]
    }
    pub fn sample_is_stereo(&self, i: usize) -> bool {
        self.samples[i][4] & 0x10 != 0
    }
    pub fn sample_is_compressed(&self, i: usize) -> bool {
        self.samples[i][5] == 0x52
    }
    pub fn zone_sample(&self, z: usize) -> Option<u32> {
        index16(&self.zones[z], 0)
    }
    pub fn ms_name(&self, j: usize) -> &[u8] {
        trim_nul(&self.multisamples[j][2..26])
    }
    pub fn ms_first_zone(&self, j: usize) -> u16 {
        u16::from_be_bytes([self.multisamples[j][26], self.multisamples[j][27]])
    }
    /// The zones a multisample owns: its first zone and its zone count.
    pub fn ms_zone_range(&self, j: usize) -> Range<usize> {
        let f = self.ms_first_zone(j) as usize;
        f..f + self.multisamples[j][156] as usize
    }
    pub fn ms_id(&self, j: usize) -> [u8; 8] {
        self.multisamples[j][158..166].try_into().expect("8 bytes")
    }
    pub fn drum_id(&self, i: usize) -> [u8; 8] {
        self.drums[i][40..48].try_into().expect("8 bytes")
    }
    /// The same 8 slots as [`Kmp::drum_sample_refs`]; this format has one layer (L, R).
    pub fn drum_sample_refs(&self, i: usize) -> [Option<u32>; 8] {
        let mut out = [None; 8];
        (out[0], out[1]) = (index16(&self.drums[i], 0), index16(&self.drums[i], 2));
        out
    }

    /// The same checks as [`Kmp::validate`].
    pub fn validate(&self) -> Result<()> {
        let bad = |m: String| Err(FormatError::Invalid(m));
        let ns = self.samples.len() as u32;
        if let Some(z) = (0..self.zones.len()).find(|&z| self.zone_sample(z).is_some_and(|s| s >= ns)) {
            return bad(format!("zone {z} points at a sample past the {ns} there are"));
        }
        if let Some(i) = (0..self.drums.len()).find(|&i| self.drum_sample_refs(i).into_iter().flatten().any(|s| s >= ns)) {
            return bad(format!("drum sample {i} points at a sample past the {ns} there are"));
        }
        if let Some(j) = (0..self.multisamples.len()).find(|&j| self.ms_zone_range(j).end > self.zones.len()) {
            return bad(format!("multisample {j} reaches past the {} zones", self.zones.len()));
        }
        // FF FF is "no address": the record's audio was left out of the set (reported as missing audio)
        let mut seen: HashMap<(u8, u8), [u8; 8]> = HashMap::with_capacity(self.samples.len());
        let clash = |i: &usize| {
            let a = self.sample_pcm_address(*i);
            a != (0xFF, 0xFF) && seen.insert(a, self.sample_pcm_id(*i)).is_some_and(|was| was != self.sample_pcm_id(*i))
        };
        if let Some(i) = (0..self.samples.len()).find(clash) {
            let (f, s) = self.sample_pcm_address(i);
            return bad(format!("two samples claim PCM file {} slot {s}", f as u32 + 1));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_format_reads_its_own_layout() {
        let mut raw = vec![0x01, 0x03, 0, 1, 0, 1, 0, 1, 0, 1];
        let mut s = [0u8; V5_SAMPLE];
        s[5] = 0x52;
        s[80..84].copy_from_slice(b"Kick");
        s[96..104].copy_from_slice(b"SAMPLEID");
        (s[104], s[105]) = (2, 7);
        s[108..110].copy_from_slice(&48000u16.to_be_bytes());
        s[110] = 36;
        let mut d = [0u8; V5_DRUM];
        d[0..4].copy_from_slice(&[0, 0, 0xFF, 0xFF]);
        d[40..48].copy_from_slice(b"DRUMSMID");
        let mut z = [0u8; V5_ZONE];
        z[3] = 127;
        let mut m = [0u8; V5_MS];
        m[2..7].copy_from_slice(b"Kicks");
        m[156] = 1;
        m[158..166].copy_from_slice(b"MULTIID!");
        for r in [&s[..], &d[..], &z[..], &m[..]] {
            raw.extend_from_slice(r);
        }
        let k = KmpV5::parse(&raw).unwrap();
        assert_eq!((k.sample_name(0), k.sample_pcm_id(0), k.sample_pcm_address(0)), (&b"Kick"[..], *b"SAMPLEID", (2, 7)));
        assert_eq!((k.sample_rate(0), k.sample_root_key(0), k.sample_is_compressed(0)), (48000, 36, true));
        assert_eq!((k.zone_sample(0), k.ms_name(0), k.ms_id(0), k.ms_zone_range(0)), (Some(0), &b"Kicks"[..], *b"MULTIID!", 0..1));
        assert_eq!((k.drum_id(0), k.drum_sample_refs(0)[..2].to_vec()), (*b"DRUMSMID", vec![Some(0), None]));
        k.validate().unwrap();
        raw.pop();
        assert!(KmpV5::parse(&raw).is_err());
    }

    fn sample() -> Kmp {
        let mut s0 = [0xFFu8; SAMPLE_REC];
        s0[75..107].fill(0);
        s0[75..79].copy_from_slice(b"Kick");
        s0[107..115].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        s0[115] = 0;
        s0[116] = 0;
        s0[119..121].copy_from_slice(&48000u16.to_be_bytes());
        s0[121] = 60;
        let mut s1 = s0;
        s1[116] = 1;
        let mut d = [0u8; DRUM_REC];
        for o in DRUM_REFS {
            d[o..o + 4].copy_from_slice(&NONE.to_be_bytes());
        }
        d[32..36].copy_from_slice(&1u32.to_be_bytes());
        let mut z = [0u8; ZONE_REC];
        z[10] = 127;
        z[11] = 60;
        let mut m = [0u8; MS_REC];
        m[..5].copy_from_slice(b"Kicks");
        m[36..164].fill(0xFF);
        m[36 + 60] = 0;
        Kmp {
            header: [0x0103, 0, 0, 0, 0, 0, 0, 0],
            pad: [0, 0],
            samples: vec![s0, s1],
            drums: vec![d],
            zones: vec![z],
            multisamples: vec![m],
        }
    }

    #[test]
    fn build_then_parse_round_trips() {
        let k = sample();
        let raw = k.build().unwrap();
        assert_eq!(raw.len(), 18 + 2 * 122 + 126 + 16 + 176);
        let p = Kmp::parse(&raw).unwrap();
        assert_eq!(p.header, [0x0103, 0, 2, 0, 1, 0, 1, 0]);
        assert_eq!(p.build().unwrap(), raw);
        assert_eq!(p.sample_name(0), b"Kick");
        assert_eq!(p.sample_rate(1), 48000);
        assert_eq!(p.zone_sample(0), Some(0));
        assert_eq!(p.drum_sample_refs(0)[0], Some(1));
        assert_eq!(p.drum_sample_refs(0)[1], None);
        assert_eq!(p.ms_zone_range(0), 0..1);
        assert_eq!(p.ms_keymap_zone_count(0), 1);
        p.validate().unwrap();
    }

    #[test]
    fn validate_catches_broken_references() {
        let mut k = sample();
        k.zones[0][..4].copy_from_slice(&9u32.to_be_bytes());
        assert!(k.validate().is_err());
        let mut k = sample();
        k.samples[1][116] = 0; // same PCM address and same audio as sample 0: shared, allowed
        k.validate().unwrap();
        k.samples[1][107] = 9; // different audio on that address: a clash
        assert!(k.validate().is_err());
        let mut raw = sample().build().unwrap();
        raw.pop();
        assert!(Kmp::parse(&raw).is_err());
    }
}

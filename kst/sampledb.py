"""sampledb - edit the sample side of a Pa5X set: RAM.KMP (samples, drum samples, zones,
multisamples) + PCM/RAMnn.PCM audio files, keeping every cross-reference consistent.

References (all verified on a real set):
  zone            -> sample        u32 index at zone+0            (FFFFFFFF = empty)
  drum sample     -> sample        u32 index at +32+20k and +36+20k, k = 0..3 (4 layers, L/R)
  multisample     -> zones         u16 first zone at +34, zones contiguous in multisample order
  sample record   -> PCM audio     8-byte id at +107 (= PCM chunk header +8 = PCM dir tag 4)
  sample record   -> PCM address  +115 = PCM file number - 1 (RAMnn.PCM), +116 = slot in that file
                                  (verified 39,192/39,192; must agree with the PCM entry's tag 0, or the
                                  keyboard reports 'unlinked samples' on Load All)
  sound           -> multisample   also a BE16 position hint right after the 8-byte ID (often stale in
                                  keyboard-saved sets: the keyboard finds samples by ID)
  sound           -> multisample   8-byte multisample id at multisample+168, inside sound data
  sound           -> drum sample   8-byte drum sample id at drum+118, inside sound data
"""
import os, glob, struct, random, datetime
from kstlib import KorfFile, KorfEntry

S_REC, D_REC, Z_REC, M_REC = 122, 126, 16, 176
NONE = 0xFFFFFFFF
PCM_PER_FILE = 170
DRUM_REFS = [32 + 20 * k + h for k in range(4) for h in (0, 4)]


def now7():
    t = datetime.datetime.now()
    return bytes([t.year // 100, t.year % 100, t.month, t.day, t.hour, t.minute, t.second])


def u32(b, o):
    return struct.unpack('>I', b[o:o + 4])[0]


class SampleDB:
    def __init__(self, set_root):
        self.root = set_root
        self.kmp_file = KorfFile.parse(open(os.path.join(set_root, 'MULTISMP', 'RAM.KMP'), 'rb').read())
        raw = self.kmp_file.entries[0].data()
        self.hdr = list(struct.unpack('>8H', raw[:16]))
        self.pad = raw[16:18]
        ns, nd, nz = self.hdr[2], self.hdr[4], self.hdr[6]
        o = 18
        self.samples = [bytearray(raw[o + i * S_REC:o + (i + 1) * S_REC]) for i in range(ns)]; o += ns * S_REC
        self.drums = [bytearray(raw[o + i * D_REC:o + (i + 1) * D_REC]) for i in range(nd)]; o += nd * D_REC
        self.zones = [bytearray(raw[o + i * Z_REC:o + (i + 1) * Z_REC]) for i in range(nz)]; o += nz * Z_REC
        nm = (len(raw) - o) // M_REC
        self.mss = [bytearray(raw[o + i * M_REC:o + (i + 1) * M_REC]) for i in range(nm)]
        assert o + nm * M_REC == len(raw)
        assert self.build_kmp_raw() == raw, 'KMP model does not round-trip'
        self.validate()
        self.pcm = {}

    # ---------------------------------------------------------------- KMP model
    def first_zone(self, j):
        return struct.unpack('>H', self.mss[j][34:36])[0]

    def ms_zone_range(self, j):
        nxt = self.first_zone(j + 1) if j + 1 < len(self.mss) else len(self.zones)
        return range(self.first_zone(j), nxt)

    def zone_sample(self, z):
        v = u32(self.zones[z], 0)
        return None if v == NONE else v

    def validate(self):
        ns = len(self.samples)
        for z in range(len(self.zones)):
            s = self.zone_sample(z)
            assert s is None or s < ns, f'zone {z} -> {s}'
        for i, r in enumerate(self.drums):
            for o in DRUM_REFS:
                v = u32(r, o)
                assert v == NONE or v < ns, f'drum {i} -> {v}'
        last = 0
        for j in range(len(self.mss)):
            assert self.first_zone(j) >= last; last = self.first_zone(j)
        assert self.first_zone(0) == 0
        addr = [bytes(r[115:117]) for r in self.samples]
        assert len(set(addr)) == len(addr), 'two samples claim the same PCM file/slot'

    def build_kmp_raw(self):
        h = list(self.hdr)
        h[2], h[4], h[6] = len(self.samples), len(self.drums), len(self.zones)
        return (struct.pack('>8H', *h) + self.pad + b''.join(self.samples) + b''.join(self.drums)
                + b''.join(self.zones) + b''.join(self.mss))

    def ms_by_id(self):
        return {bytes(m[168:176]): j for j, m in enumerate(self.mss)}

    def used_ids(self):
        ids = {bytes(r[107:115]) for r in self.samples} | {bytes(m[168:176]) for m in self.mss}
        return ids | {bytes(r[118:126]) for r in self.drums}

    @staticmethod
    def new_id(used):
        while True:
            b = random.getrandbits(64).to_bytes(8, 'big')
            if b not in used:
                used.add(b); return b

    # ---------------------------------------------------------------- PCM files
    def pcm_files(self):
        return sorted(glob.glob(os.path.join(self.root, 'PCM', 'RAM*.PCM')),
                      key=lambda f: int(os.path.basename(f)[3:-4]))

    def load_pcm(self, f):
        if f not in self.pcm:
            self.pcm[f] = KorfFile.parse(open(f, 'rb').read())
        return self.pcm[f]

    def pcm_index(self):
        out = {}
        for f in self.pcm_files():
            for e in self.load_pcm(f).entries:
                out[e.fields[4]] = (f, e)
        return out

    def check_pcm_addresses(self):
        """every sample record's (file, slot) must equal its PCM entry's tag 0 -> list of problems"""
        bad = []; pidx = self.pcm_index()
        for i, r in enumerate(self.samples):
            hit = pidx.get(bytes(r[107:115]))
            if hit is None: bad.append((i, 'no PCM audio for this ID')); continue
            f0 = hit[1].fields[0]
            if (r[115], r[116]) != (f0[1], f0[2]): bad.append((i, f'record says {r[115]}/{r[116]}, PCM entry says {f0[1]}/{f0[2]}'))
        return bad

    # ---------------------------------------------------------------- operations
    def duplicate_multisample(self, j, new_name):
        """Append a full copy of multisample j (zones, samples, audio) under new ids, with the
        audio in a new RAMnn.PCM after the last one. Existing indices do not move.
        Returns (new multisample id, new PCM path, KorfFile for it)."""
        used = self.used_ids(); pidx = self.pcm_index()
        zr = list(self.ms_zone_range(j))
        n_new = int(os.path.basename(self.pcm_files()[-1])[3:-4]) + 1
        src_samples = sorted({self.zone_sample(z) for z in zr} - {None})
        remap = {}; new_pcm = []
        for slot_k, s in enumerate(src_samples):
            rec = bytearray(self.samples[s]); old_id = bytes(rec[107:115]); nid = self.new_id(used)
            rec[107:115] = nid
            rec[115] = n_new - 1; rec[116] = slot_k              # its real PCM address
            remap[s] = len(self.samples); self.samples.append(rec)
            f, e = pidx[old_id]
            pay = bytearray(e.payload); assert bytes(pay[8:16]) == old_id
            pay[8:16] = nid
            new_pcm.append((e, nid, bytes(pay)))
        first = len(self.zones)
        for z in zr:
            zz = bytearray(self.zones[z]); s = self.zone_sample(z)
            if s is not None:
                zz[:4] = struct.pack('>I', remap[s])
            self.zones.append(zz)
        m = bytearray(self.mss[j]); nm = new_name.encode('latin1')[:24]
        m[:24] = nm + bytes(24 - len(nm)); m[34:36] = struct.pack('>H', first)
        mid = self.new_id(used); m[168:176] = mid; self.mss.append(m)

        files = self.pcm_files(); last = files[-1]
        tmpl = self.load_pcm(last)
        uids = {e.tag for f in files for e in self.load_pcm(f).entries}
        ents = []
        for slot, (src, nid, pay) in enumerate(new_pcm):
            fields = dict(src.fields); fields[0] = bytes([6, n_new - 1, slot]); fields[4] = nid
            if 5 in fields:
                fields[5] = now7()
            while True:
                u = (random.getrandbits(27) << 5).to_bytes(4, 'big')
                if u not in uids:
                    uids.add(u); break
            ents.append(KorfEntry(fields, list(src.order), u, src.chunk_id, pay))
        assert len(ents) <= PCM_PER_FILE
        path = os.path.join(self.root, 'PCM', 'RAM%02d.PCM' % n_new)
        self.validate()
        return mid, path, KorfFile(tmpl.header_chunk, tmpl.dir_chunk_id, ents, tmpl.kbeg_present)

    def delete_multisamples(self, js):
        """Remove multisamples js and their zones, plus every sample no longer used by any
        remaining zone or drum sample, and that sample's audio. Renumbers all indices.
        Returns (deleted sample count, {pcm path: KorfFile, or None if it became empty})."""
        js = set(js)
        dead_z = {z for j in js for z in self.ms_zone_range(j)}
        still = {self.zone_sample(z) for z in range(len(self.zones)) if z not in dead_z}
        for r in self.drums:
            for o in DRUM_REFS:
                if u32(r, o) != NONE:
                    still.add(u32(r, o))
        still.discard(None)
        dead_ids = {bytes(r[107:115]) for s, r in enumerate(self.samples) if s not in still}
        remap = {}; ns = []
        for s, r in enumerate(self.samples):
            if s in still:
                remap[s] = len(ns); ns.append(r)
        nz = []; nm = []
        for j in range(len(self.mss)):
            if j in js:
                continue
            m = bytearray(self.mss[j]); m[34:36] = struct.pack('>H', len(nz)); nm.append(m)
            for z in self.ms_zone_range(j):
                zz = bytearray(self.zones[z]); s = self.zone_sample(z)
                if s is not None:
                    zz[:4] = struct.pack('>I', remap[s])
                nz.append(zz)
        for r in self.drums:
            for o in DRUM_REFS:
                v = u32(r, o)
                if v != NONE:
                    r[o:o + 4] = struct.pack('>I', remap[v])
        self.samples, self.zones, self.mss = ns, nz, nm
        self.validate()
        changed = {}
        for f in self.pcm_files():
            kf = self.load_pcm(f)
            keep = [e for e in kf.entries if e.fields[4] not in dead_ids]
            if len(keep) != len(kf.entries):
                kf.entries = keep
                changed[f] = kf if keep else None
        return len(dead_ids), changed

    def kmp_bytes(self):
        self.kmp_file.entries[0].set_data(self.build_kmp_raw(), compress=False)
        return self.kmp_file.build()


def extract(db, ms_js, drum_is):
    """Self-contained sample library holding only multisamples ms_js and drum samples drum_is
    (plus the samples they use). Indices renumbered from 0; every id (sample, multisample,
    drum sample) replaced with a fresh one, like a set coming from another keyboard.
    Returns (RAM.KMP bytes, RAM01.PCM bytes, {old id: new id} to patch into sound data)."""
    used = db.used_ids(); idmap = {}
    ms_js = sorted(ms_js); drum_is = sorted(drum_is)
    need = set()
    for j in ms_js:
        need |= {db.zone_sample(z) for z in db.ms_zone_range(j)}
    for i in drum_is:
        need |= {u32(db.drums[i], o) for o in DRUM_REFS}
    need -= {None, NONE}
    order = sorted(need); remap = {s: k for k, s in enumerate(order)}
    pidx = db.pcm_index()
    samples = []; pcm_ents = []; uids = set()
    for k, s in enumerate(order):
        r = bytearray(db.samples[s]); old = bytes(r[107:115]); new = db.new_id(used)
        r[107:115] = new; r[115] = 0; r[116] = k; idmap[old] = new; samples.append(r)
        f, e = pidx[old]; pay = bytearray(e.payload); pay[8:16] = new
        fields = dict(e.fields); fields[0] = bytes([6, 0, k]); fields[4] = new
        while True:
            u = (random.getrandbits(27) << 5).to_bytes(4, 'big')
            if u not in uids: uids.add(u); break
        pcm_ents.append(KorfEntry(fields, list(e.order), u, e.chunk_id, bytes(pay)))
    assert len(pcm_ents) <= PCM_PER_FILE
    drums = []
    for i in drum_is:
        r = bytearray(db.drums[i])
        for o in DRUM_REFS:
            v = u32(r, o)
            if v != NONE: r[o:o + 4] = struct.pack('>I', remap[v])
        old = bytes(r[118:126]); new = db.new_id(used); r[118:126] = new; idmap[old] = new
        drums.append(r)
    zones = []; mss = []
    for j in ms_js:
        m = bytearray(db.mss[j]); m[34:36] = struct.pack('>H', len(zones))
        old = bytes(m[168:176]); new = db.new_id(used); m[168:176] = new; idmap[old] = new
        mss.append(m)
        for z in db.ms_zone_range(j):
            zz = bytearray(db.zones[z]); s = db.zone_sample(z)
            if s is not None: zz[:4] = struct.pack('>I', remap[s])
            zones.append(zz)
    h = list(db.hdr); h[2], h[4], h[6] = len(samples), len(drums), len(zones)
    raw = struct.pack('>8H', *h) + db.pad + b''.join(samples) + b''.join(drums) + b''.join(zones) + b''.join(mss)
    kf = KorfFile.parse(db.kmp_file.build()); kf.entries[0].set_data(raw, compress=False)
    p0 = db.load_pcm(db.pcm_files()[0])
    pcm = KorfFile(p0.header_chunk, p0.dir_chunk_id, pcm_ents, p0.kbeg_present)
    return kf.build(), pcm.build(), idmap


def set_position_hints(sound_data, ms_index_by_id):
    """Rewrite the BE16 position hint after every multisample ID inside a sound's (decompressed)
    data to the multisample's position in the target set (harmless either way: the keyboard finds multisamples by ID)."""
    d = bytearray(sound_data); n = 0
    for i in range(len(d) - 9):
        j = ms_index_by_id.get(bytes(d[i:i + 8]))
        if j is not None and j <= 0xFFFF:
            d[i + 8:i + 10] = struct.pack('>H', j); n += 1
    return bytes(d), n

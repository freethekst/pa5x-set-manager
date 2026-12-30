"""
kstlib - reader/writer for Korg Pa5X ".KST" set folders (reverse engineered).

Two binary container families live in a set:

  1. "Tree" files  (.stg styles, .ksc keyboard sets, .pdc pads, .csc chord seqs)
     Nested Root/Branch/Leaf nodes. Leaves hold Standard MIDI Files and XML.

  2. "KORF" files  (.PCG sounds, .PCM samples, .KMP multisamples, .SBD/.SBL songbook,
     .GBL global, .MPR, .MTP, .MXP, .QTP presets)
     Chunk list: header, directory, data chunks, KBEG/KEND offset index.
     Many data chunks are compressed with Korg "OC31" (an LZO1Z-derived codec).

Everything here was verified against a real Pa5X backup: all files round-trip
byte-for-byte and all 2,440 OC31 streams decode with matching size and checksum.
"""
import struct
from functools import reduce

# ---------------------------------------------------------------- tree format
class Node:
    """kind: 'Root' | 'Branch' | 'Leaf'.  Branch/Root have children, Leaf has data."""
    __slots__ = ('kind', 'name', 'version', 'children', 'data')

    def __init__(self, kind, name='', version=0x0100, children=None, data=b''):
        self.kind, self.name, self.version = kind, name, version
        self.children = children if children is not None else []
        self.data = data

    def find(self, name):
        for c in self.children:
            if c.name == name:
                return c
        return None

    def walk(self, path=()):
        p = path + ((self.name,) if self.kind != 'Root' else ())
        yield p, self
        for c in self.children:
            yield from c.walk(p)

    def __repr__(self):
        return f'<{self.kind} {self.name!r} {len(self.children) if self.kind != "Leaf" else len(self.data)}>'


def _cstr(b, o):
    e = b.index(b'\0', o)
    return b[o:e].decode('latin1'), e + 1


def tree_parse(b):
    def parse_list(o, end):
        out = []
        while o < end:
            tag, o = _cstr(b, o)
            if tag == 'Root':
                ver, size = struct.unpack('>HI', b[o:o + 6]); o += 6
                n = Node('Root', version=ver, children=parse_list(o, o + size)); o += size
            elif tag in ('Branch', 'Leaf'):
                name, o = _cstr(b, o)
                size = struct.unpack('>I', b[o:o + 4])[0]; o += 4
                if tag == 'Branch':
                    n = Node('Branch', name, children=parse_list(o, o + size))
                else:
                    n = Node('Leaf', name, data=bytes(b[o:o + size]))
                o += size
            else:
                raise ValueError(f'bad tree tag {tag!r} at {o:#x}')
            out.append(n)
        if o != end:
            raise ValueError('tree size mismatch')
        return out
    nodes = parse_list(0, len(b))
    if len(nodes) != 1 or nodes[0].kind != 'Root':
        raise ValueError('expected a single Root node')
    return nodes[0]


def tree_build(node):
    if node.kind == 'Leaf':
        return b'Leaf\0' + node.name.encode('latin1') + b'\0' + struct.pack('>I', len(node.data)) + node.data
    body = b''.join(tree_build(c) for c in node.children)
    if node.kind == 'Root':
        return b'Root\0' + struct.pack('>HI', node.version, len(body)) + body
    return b'Branch\0' + node.name.encode('latin1') + b'\0' + struct.pack('>I', len(body)) + body


# ---------------------------------------------------------------- OC31 codec
class OC31Error(Exception):
    pass


def _xor(bs):
    return reduce(lambda a, c: a ^ c, bs, 0)


def _ln(src, ip, L, base):
    """length field: L==0 -> base+byte ; L==1 -> raw big-endian u16 ; else L+2"""
    if L == 0:
        return base + src[ip], ip + 1
    if L == 1:
        return (src[ip] << 8) | src[ip + 1], ip + 2
    return L + 2, ip


def oc31_decompress_stream(src):
    """returns (data, bytes_consumed_including_checksum)"""
    ip = 0; op = bytearray(); state = 0

    def copy(d, n):
        s = len(op) - d
        if d <= 0 or s < 0:
            raise OC31Error(f'bad distance {d} at out={len(op)}')
        if d >= n:
            op.extend(op[s:s + n])
        else:
            for i in range(n):
                op.append(op[s + i])

    while True:
        t = src[ip]; ip += 1
        if t < 16:                                   # literal run / end marker
            n, ip = _ln(src, ip, t, 18)
            if n == 0:                               # 01 00 00 = end of stream
                if src[ip] != _xor(op):
                    raise OC31Error('checksum mismatch')
                return bytes(op), ip + 1
            op += src[ip:ip + n]; ip += n
            continue
        if t >= 64:                                  # M2: 3..8 bytes, dist <= 2048
            b = src[ip]; ip += 1
            copy(1 + ((t & 0x1f) << 6) + (b >> 2), (t >> 5) + 1)
        elif t >= 32:                                # M3: dist <= 16384
            n, ip = _ln(src, ip, t & 31, 34)
            b = src[ip + 1]; d = 1 + (src[ip] << 6) + (b >> 2); ip += 2
            copy(d, n)
        else:                                        # M4: dist 16385..
            n, ip = _ln(src, ip, t & 7, 10)
            b = src[ip + 1]; d = ((t & 8) << 11) + (src[ip] << 6) + (b >> 2) + 0x4001; ip += 2
            copy(d, n)
        state = b & 3                                # 0-3 trailing literals
        if state:
            op += src[ip:ip + state]; ip += state


def oc31_decompress(payload):
    if payload[:4] not in (b'OC31', b'OC32'):   # OC32 seen once; same codec
        raise OC31Error('missing OC31/OC32 magic')
    size = struct.unpack('<I', payload[4:8])[0]
    out, _ = oc31_decompress_stream(payload[8:])
    if len(out) != size:
        raise OC31Error('size mismatch')
    return out


def oc31_compress(data):
    """OC31 payload that only uses the op sequences seen in Korg's own files:
      - stream starts with a literal run (4..273 bytes)
      - literal runs of 4..273 bytes only after a match with 0 trailing literals
      - 1..3 literals ride on the previous match as trailing literals
      - never two literal runs in a row, no M1/M4 ops, no 16-bit lengths
      - the last match is an M3; end marker 01 00 00 + XOR checksum
    Greedy LZ with a hash chain, window 16384 (Korg's streams never go further either)."""
    n = len(data)
    if n < 4:
        raise ValueError('OC31 data must be at least 4 bytes')
    MAXLIT, MAXM2D, MAXD, MAXLEN = 273, 2048, 16384, 289
    head = {}; prev = [-1] * n

    def insert(i):
        if i + 3 <= n:
            k = data[i:i + 3]; prev[i] = head.get(k, -1); head[k] = i

    def longest(i):
        best_len = best_d = 0
        if i + 3 > n: return 0, 0
        j = head.get(data[i:i + 3], -1); tries = 64
        while j >= 0 and i - j <= MAXD and tries:
            l = 3; lim = min(MAXLEN, n - i)
            while l < lim and data[j + l] == data[i + l]: l += 1
            if l > best_len and (l >= 4 or i - j <= MAXM2D):
                best_len, best_d = l, i - j
                if l == lim: break
            j = prev[j]; tries -= 1
        return best_len, best_d

    # 1) parse into tokens: [lits0, (len, dist, lits_after), ...]
    for i in range(4): insert(i)
    i = 4; lit_start = 0; matches = []      # (pos, len, dist)
    while i < n:
        L, d = longest(i)
        run = i - (matches[-1][0] + matches[-1][1] if matches else 0)
        if L >= 3:
            matches.append((i, L, d))
            for k in range(i, i + L): insert(k)
            i += L
        else:
            if run >= MAXLIT:                       # must break the run with a match
                raise ValueError(f'incompressible run at {i}; cannot encode with Korg-safe ops')
            insert(i); i += 1
    # the final match must be M3-encodable (len >= 4) and nothing before it may need splitting
    while matches and matches[-1][1] < 4:
        matches.pop()
    # 2) encode
    out = bytearray()

    def lit_run(a, b):
        L = b - a
        if not 4 <= L <= MAXLIT: raise ValueError(f'literal run {L} out of range')
        out.extend(bytes([L - 2]) if L <= 17 else bytes([0, L - 18]))
        out.extend(data[a:b])

    first = matches[0][0] if matches else n
    if first > MAXLIT:
        raise ValueError('leading literal run too long')
    lit_run(0, first)
    for k, (pos, L, d) in enumerate(matches):
        nxt = matches[k + 1][0] if k + 1 < len(matches) else n
        gap = nxt - (pos + L)
        state = gap if gap <= 3 else 0
        last = k + 1 == len(matches)
        if L <= 8 and d <= MAXM2D and not last:
            out.extend([((L - 1) << 5) | ((d - 1) >> 6), (((d - 1) & 63) << 2) | state])
        else:
            if L <= 33: out.append(32 | (L - 2))
            else: out.extend([32, L - 34])
            out.extend([(d - 1) >> 6, (((d - 1) & 63) << 2) | state])
        if state:
            out.extend(data[pos + L:pos + L + state])
        elif gap:
            lit_run(pos + L, nxt)
    out += bytes([1, 0, 0]) + bytes([_xor(data)])
    return b'OC31' + struct.pack('<I', n) + bytes(out)


# ---------------------------------------------------------------- KORF format
KORF_MAGIC = b'\x01\x00\x01\x14'


class KorfEntry:
    """One directory entry + its data chunk."""
    __slots__ = ('fields', 'order', 'tag', 'chunk_id', 'payload')

    def __init__(self, fields, order, tag, chunk_id, payload):
        self.fields, self.order, self.tag = fields, order, tag
        self.chunk_id, self.payload = chunk_id, payload

    # field 0 = (type, bank, slot), 1 = format, 2 = name, 4 = sample id, 5 = date, 6 = comment
    @property
    def name(self):
        return self.fields.get(2, b'').split(b'\0')[0].decode('latin1')

    @property
    def slot(self):
        return self.fields[0][2] if 0 in self.fields else None

    @property
    def compressed(self):
        return bool(self.chunk_id[3] & 0x20)

    def data(self):
        return oc31_decompress(self.payload) if self.compressed else self.payload

    def set_data(self, raw, compress=None):
        if compress is None:
            compress = self.compressed
        self.payload = oc31_compress(raw) if compress else raw
        cid = bytearray(self.chunk_id)
        cid[3] = (cid[3] | 0x20) if compress else (cid[3] & ~0x20)
        self.chunk_id = bytes(cid)


# Directory entry check value (the 4 bytes after an entry's fields).
# CRC, MSB-first, polynomial 0xEDB88320 (the reflected CRC-32 constant used unreflected),
# init 0, no final xor, over the entry bytes [u16 len][u16 nfields][fields...] excluding the
# check itself. Verified on all 42,333 entries of a real set; the keyboard drops an entry with a
# wrong value (and every entry after it in the file).
_ECRC = []
for _i in range(256):
    _c = _i << 24
    for _ in range(8):
        _c = ((_c << 1) ^ 0xEDB88320) & 0xFFFFFFFF if _c & 0x80000000 else (_c << 1) & 0xFFFFFFFF
    _ECRC.append(_c)


def entry_check(entry_bytes):
    c = 0
    for v in entry_bytes:
        c = _ECRC[((c >> 24) ^ v) & 0xFF] ^ ((c << 8) & 0xFFFFFFFF)
    return c.to_bytes(4, 'big')


class KorfFile:
    def __init__(self, header_chunk, dir_chunk_id, entries, kbeg_present=True):
        self.header_chunk = header_chunk     # (id, payload) of 02000018
        self.dir_chunk_id = dir_chunk_id
        self.entries = entries
        self.kbeg_present = kbeg_present

    @classmethod
    def parse(cls, b):
        if b[:4] != KORF_MAGIC:
            raise ValueError('not a KORF file')
        end = 8 + struct.unpack('>I', b[4:8])[0]
        chunks = []; o = 8
        while o < end:
            cid = bytes(b[o:o + 4]); sz = struct.unpack('>I', b[o + 4:o + 8])[0]
            chunks.append((cid, bytes(b[o + 8:o + 8 + sz]))); o += 8 + sz
        header = chunks[0]
        dir_id, dpay = chunks[1]
        data = [c for c in chunks[2:] if c[0][0] != 0xFE]
        kbeg = any(c[0][0] == 0xFE for c in chunks)
        ents = []; p = 0
        for cid, pay in data:
            ln = struct.unpack('>H', dpay[p:p + 2])[0]; e = dpay[p + 2:p + 2 + ln]; p += 2 + ln
            n = struct.unpack('>H', e[:2])[0]; q = 2; fields = {}; order = []
            for _ in range(n):
                t, l = struct.unpack('>HH', e[q:q + 4]); fields[t] = e[q + 4:q + 4 + l]; order.append(t); q += 4 + l
            ents.append(KorfEntry(fields, order, e[q:], cid, pay))
        if p != len(dpay):
            raise ValueError('directory not fully consumed')
        return cls(header, dir_id, ents, kbeg)

    def build(self):
        dirb = bytearray()
        for e in self.entries:
            body = struct.pack('>H', len(e.order))
            for t in e.order:
                body += struct.pack('>HH', t, len(e.fields[t])) + e.fields[t]
            head = struct.pack('>H', len(body) + 4) + body
            e.tag = entry_check(head)          # always recompute: renames/moves/copies stay valid
            dirb += head + e.tag
        parts = [self.header_chunk, (self.dir_chunk_id, bytes(dirb))]
        parts += [(e.chunk_id, e.payload) for e in self.entries]
        # KBEG <u32 offset of directory chunk, then of every data chunk> KEND <u32 count>
        offs = []; o = 8
        for i, (cid, pay) in enumerate(parts):
            if i >= 1:
                offs.append(o)
            o += 8 + len(pay)
        if self.kbeg_present:
            kb = b'KBEG' + b''.join(struct.pack('>I', x) for x in offs) + b'KEND' + struct.pack('>I', len(offs))
            parts.append((b'\xfe\x00\x00\x18', kb))
        inner = b''.join(cid + struct.pack('>I', len(pay)) + pay for cid, pay in parts)
        return KORF_MAGIC + struct.pack('>I', len(inner)) + inner


# ---------------------------------------------------------------- KMP (multisamples)
class KMP:
    """RAM.KMP: header + sample table + drum-sample table + zone table + multisample table."""
    SAMPLE_REC, DRUM_REC, ZONE_REC, MS_REC = 122, 126, 16, 176
    SAMPLE_BASE = 18

    def __init__(self, raw):
        self.raw = raw
        _ver, _z0, self.n_samples, _z1, self.n_drum, _z2, self.n_zones, _z3 = struct.unpack('>8H', raw[:16])
        self.s0 = self.SAMPLE_BASE
        self.d0 = self.s0 + self.n_samples * self.SAMPLE_REC
        self.z0 = self.d0 + self.n_drum * self.DRUM_REC
        self.m0 = self.z0 + self.n_zones * self.ZONE_REC
        self.n_ms = (len(raw) - self.m0) // self.MS_REC

    def sample(self, i):
        p = self.s0 + i * self.SAMPLE_REC
        r = self.raw[p:p + self.SAMPLE_REC]
        # record order: [59 params][8 ?][8 zero][name 32][pcm id 8][4][rate u16][root key u8]
        return dict(name=r[75:107].split(b'\0')[0].decode('latin1'), pcm_id=r[107:115],
                    rate=struct.unpack('>H', r[119:121])[0], root=r[121])

    def zone(self, i):
        r = self.raw[self.z0 + i * 16:self.z0 + i * 16 + 16]
        idx = struct.unpack('>I', r[:4])[0]
        return dict(sample=None if idx == 0xFFFFFFFF else idx, top_key=r[10], root_key=r[11], raw=r)

    def multisample(self, j):
        p = self.m0 + j * self.MS_REC
        r = self.raw[p:p + self.MS_REC]
        first = struct.unpack('>H', r[34:36])[0]
        keymap = r[36:164]
        used = [x for x in keymap if x != 0xFF]
        return dict(name=r[:24].split(b'\0')[0].decode('latin1'), first_zone=first,
                    n_zones=(max(used) + 1) if used else 0, keymap=keymap, id=r[168:176])

    def drum_sample_ids(self):
        out = {}
        for i in range(self.n_drum):
            p = self.d0 + i * self.DRUM_REC
            out[self.raw[p + 118:p + 126]] = i
        return out


# ---------------------------------------------------------------- bank numbering
def user_bank_from_midi(msb, lsb):
    """Bank Select -> user bank file name (None = factory/ROM sound)."""
    if msb == 121 and 64 <= lsb <= 75:
        return 'USER%02d' % (lsb - 63)
    if msb == 120 and 64 <= lsb <= 69:
        return 'USERDK%02d' % (lsb - 63)
    return None


def midi_from_user_bank(name):
    if name.startswith('USERDK'):
        return 120, 63 + int(name[6:])
    if name.startswith('USER'):
        return 121, 63 + int(name[4:])
    raise ValueError(name)


# ---------------------------------------------------------------- Pa5X capacity limits
# From the keyboard's SAMPLING MAIN > MEMORY INFO page (standard Pa5X, not MG).
# "GB"/"MB" on that page are binary units (GiB/MiB).
PA5X_LIMITS = {
    'samples':      53130,
    'sample_bytes': 4 * 2**30,      # 4.00 GB
    'preload_bytes': 420 * 2**20,   # 420.00 MB
    'multisamples': 7590,
    'drum_samples': None,           # the keyboard shows no maximum
}

# How the keyboard counts memory, worked out from a real set (matches the readout:
# 1.71 GB / 347.72 MB for 39,192 samples):
#   sample size = each PCM chunk payload (82-byte header + audio) rounded up to 8 KiB
#   preload     = the first 10 KiB of each PCM chunk payload (whole sample if shorter)
PCM_ALLOC_BLOCK = 8192
PCM_PRELOAD_BYTES = 10240
PCM_CHUNK_ID = 0x12020010


def pcm_chunk_sizes(path):
    """Payload size of every PCM sample chunk in one RAMnn.PCM file. Reads chunk headers only."""
    sizes = []
    with open(path, 'rb') as fh:
        magic, total = struct.unpack('>II', fh.read(8))
        end = 8 + total
        pos = 8
        while pos + 8 <= end:
            fh.seek(pos)
            cid, ln = struct.unpack('>II', fh.read(8))
            if cid == PCM_CHUNK_ID:
                sizes.append(ln)
            pos += 8 + ln
    return sizes


def pcm_memory(sizes):
    """(sample_bytes, preload_bytes) the keyboard will report for these PCM payload sizes."""
    alloc = sum(-(-n // PCM_ALLOC_BLOCK) * PCM_ALLOC_BLOCK for n in sizes)
    pre = sum(min(n, PCM_PRELOAD_BYTES) for n in sizes)
    return alloc, pre


def set_capacity(set_root):
    """Usage vs Pa5X limits for a set folder. Returns {metric: (used, max)}."""
    import glob, os
    sizes = []
    for f in sorted(glob.glob(os.path.join(set_root, 'PCM', '*.PCM'))):
        sizes += pcm_chunk_sizes(f)
    alloc, pre = pcm_memory(sizes)
    kmp_path = os.path.join(set_root, 'MULTISMP', 'RAM.KMP')
    n_s = n_d = n_m = 0
    if os.path.isfile(kmp_path):
        kmp = KMP(KorfFile.parse(open(kmp_path, 'rb').read()).entries[0].data())
        n_s, n_d, n_m = kmp.n_samples, kmp.n_drum, kmp.n_ms
    L = PA5X_LIMITS
    return {
        'samples':       (n_s, L['samples']),
        'sample_bytes':  (alloc, L['sample_bytes']),
        'preload_bytes': (pre, L['preload_bytes']),
        'drum_samples':  (n_d, L['drum_samples']),
        'multisamples':  (n_m, L['multisamples']),
        'pcm_chunks':    (len(sizes), None),
    }


def format_capacity(cap):
    """Text table laid out like the keyboard's MEMORY INFO page."""
    def fmt(k, v):
        if v is None: return '-'
        if k == 'sample_bytes': return f'{v / 2**30:.2f} GB'
        if k == 'preload_bytes': return f'{v / 2**20:.2f} MB'
        return f'{v:,}'
    labels = [('samples', 'Samples'), ('sample_bytes', 'Samples size'), ('preload_bytes', 'Preload buffer'),
              ('drum_samples', 'Drum samples'), ('multisamples', 'Multisamples')]
    out = [f'{"":16s}{"USED":>12s}{"MAX":>12s}{"FREE":>12s}  FULL']
    for k, lab in labels:
        used, mx = cap[k]
        free = fmt(k, mx - used) if mx else '-'
        pct = f'{100 * used / mx:5.1f}%' if mx else ''
        warn = '  << NEARLY FULL' if mx and used / mx >= 0.9 else ''
        out.append(f'{lab:16s}{fmt(k, used):>12s}{fmt(k, mx):>12s}{free:>12s}  {pct}{warn}')
    return '\n'.join(out)


# ---------------------------------------------------------------- sound bank placement
# Byte 1 of directory tag 0 inside SOUND/<bank>.PCG (verified on every entry of a real set).
# The keyboard uses it (not the file name) as the default destination when loading.
SOUND_BANK_CODE = {
    'USER01': 0x09, 'USER02': 0x0A, 'USER03': 0x0C, 'USER04': 0x0D, 'USER05': 0x18, 'USER06': 0x19,
    'USER07': 0x1B, 'USER08': 0x1C, 'USER09': 0x1D, 'USER10': 0x1E, 'USER11': 0x1F, 'USER12': 0x20,
    'USERDK01': 0x0B, 'USERDK02': 0x14, 'USERDK03': 0x1A, 'USERDK04': 0x21, 'USERDK05': 0x22, 'USERDK06': 0x23,
}


def place_sound(entry, bank, slot):
    """Point a sound's directory entry at <bank> (e.g. 'USERDK04') and slot 0-127.
    Always use this when renaming/moving/copying between banks; the check value is redone by build()."""
    f0 = bytearray(entry.fields[0]); f0[1] = SOUND_BANK_CODE[bank]; f0[2] = slot
    entry.fields[0] = bytes(f0)
    return entry

"""parity_dump - write a manifest of what the Python reference (kstlib / sampledb) produces, for the
Rust parity tests in crates/pa5x-format/tests/parity.rs. The Rust side builds the same manifest
with pa5x-format and the two must be identical, line for line.

    python parity_dump.py synthetic <out.tsv>
    python parity_dump.py set <set folder> <out.tsv>
    python parity_dump.py analysis <set folder> <out.tsv>      (for crates/pa5x-engine/tests/parity.rs)

Never writes to the set. Any change to the line formats must be mirrored in parity.rs.
"""
import os, re, sys, struct, hashlib

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..'))
from kstlib import (KORF_MAGIC, KMP, KorfFile, entry_check, oc31_compress, oc31_decompress,
                    set_capacity, tree_build, tree_parse)


def sha(b):
    return hashlib.sha256(b).hexdigest()[:32]


def compressed_sha(raw):
    try:
        return sha(oc31_compress(raw))
    except ValueError:
        return 'ERR'


# ---------------------------------------------------------------- synthetic data
class LCG:
    def __init__(self, seed):
        self.x = seed & 0x7FFFFFFF

    def next(self):
        self.x = (self.x * 1103515245 + 12345) & 0x7FFFFFFF
        return self.x >> 16


def gen(seed, n, alphabet, max_dist, max_len):
    """n bytes of LZ-friendly data: random symbols mixed with copies of earlier output."""
    r = LCG(seed); out = bytearray()
    while len(out) < n:
        if len(out) > 8 and r.next() % 4 == 0:
            ln = 3 + r.next() % max_len
            dist = 1 + r.next() % min(len(out), max_dist)
            for _ in range(ln):
                if len(out) >= n:
                    break
                out.append(out[-dist])
        else:
            out.append(r.next() % alphabet)
    return bytes(out)


SIZES = [0, 1, 3, 4, 5, 8, 17, 18, 19, 100, 273, 274, 275, 300, 1000, 5000, 40000]
PARAMS = [(256, 100, 6), (256, 3000, 40), (16, 20000, 400), (2, 50, 6), (4, 20000, 40),
          (256, 20000, 400), (1, 1, 3), (64, 2048, 8)]


def synthetic():
    lines = []; case = 0
    for n in SIZES:
        for a, d, l in PARAMS:
            data = gen(case * 7919 + 1, n, a, d, l)
            lines.append(f'syn\t{case}\t{n}\t{sha(data)}\t{compressed_sha(data)}\t{entry_check(data).hex()}')
            case += 1
    return lines


# ---------------------------------------------------------------- a real set
def tree_lines(rel, b):
    root = tree_parse(b); built = tree_build(root)
    h = hashlib.sha256(); count = 0
    for path, node in root.walk():
        size = len(node.data) if node.kind == 'Leaf' else len(node.children)
        h.update(f'{node.kind}\0{"/".join(path)}\0{size}\n'.encode('latin1')); count += 1
    return [f'tree\t{rel}\t{len(b)}\t{sha(built)}\t{int(built == b)}\t{count}\t{h.hexdigest()[:32]}']


def korf_lines(rel, b):
    kf = KorfFile.parse(b); built = kf.build()
    hid, hpay = kf.header_chunk
    out = [f'korf\t{rel}\t{len(b)}\t{sha(built)}\t{int(built == b)}\t{len(kf.entries)}'
           f'\t{int(kf.kbeg_present)}\t{hid.hex()}\t{sha(hpay)}\t{kf.dir_chunk_id.hex()}']
    for i, e in enumerate(kf.entries):
        body = struct.pack('>H', len(e.order))
        for t in e.order:
            body += struct.pack('>HH', t, len(e.fields[t])) + e.fields[t]
        check = entry_check(struct.pack('>H', len(body) + 4) + body)
        name = e.fields.get(2, b'').split(b'\0')[0]
        slot = e.slot if e.slot is not None else '-'
        out.append(f'entry\t{rel}\t{i}\t{e.chunk_id.hex()}\t{name.hex()}\t{slot}\t{e.tag.hex()}\t{check.hex()}'
                   f'\t{sha(body)}\t{len(e.payload)}\t{sha(e.payload)}')
        if e.compressed:
            raw = e.data()
            out.append(f'oc31\t{rel}\t{i}\t{len(raw)}\t{sha(raw)}\t{compressed_sha(raw)}')
    return out, kf


def kmp_lines(set_root, pcm_addr):
    from sampledb import SampleDB
    b = open(os.path.join(set_root, 'MULTISMP', 'RAM.KMP'), 'rb').read()
    raw = KorfFile.parse(b).entries[0].data()
    k = KMP(raw)
    out = [f'kmp\tcounts\t{k.n_samples}\t{k.n_drum}\t{k.n_zones}\t{k.n_ms}']

    def digest(lines):
        h = hashlib.sha256()
        for ln in lines:
            h.update(ln.encode('latin1'))
        return h.hexdigest()[:32]

    def sample_line(i):
        s = k.sample(i)
        return f'{s["name"]}|{s["pcm_id"].hex()}|{s["rate"]}|{s["root"]}\n'

    def zone_line(i):
        z = k.zone(i)
        return f'{"-" if z["sample"] is None else z["sample"]}|{z["top_key"]}|{z["root_key"]}\n'

    def ms_line(j):
        m = k.multisample(j)
        return f'{m["name"]}|{m["first_zone"]}|{m["n_zones"]}|{m["keymap"].hex()}|{m["id"].hex()}\n'

    out.append(f'kmp\tsamples\t{digest(sample_line(i) for i in range(k.n_samples))}')
    out.append(f'kmp\tzones\t{digest(zone_line(i) for i in range(k.n_zones))}')
    out.append(f'kmp\tmultisamples\t{digest(ms_line(j) for j in range(k.n_ms))}')
    ids = k.drum_sample_ids()
    out.append(f'kmp\tdrums\t{len(ids)}\t{digest(f"{i.hex()}|{n}\n" for i, n in sorted(ids.items()))}')

    db = SampleDB(set_root)                      # asserts the record model round-trips + validate()
    out.append(f'kmp\tmodel\t{sha(db.build_kmp_raw())}\t{sha(db.kmp_bytes())}\t{int(db.kmp_bytes() == b)}')
    out.append(f'kmp\tranges\t{digest(f"{r.start}|{r.stop}\n" for r in map(db.ms_zone_range, range(len(db.mss))))}')
    # same rule as SampleDB.check_pcm_addresses, without loading 1.6 GB of audio a second time
    bad = 0
    for r in db.samples:
        f0 = pcm_addr.get(bytes(r[107:115]))
        if f0 is None or (r[115], r[116]) != (f0[1], f0[2]):
            bad += 1
    out.append(f'kmp\tbad_addresses\t{bad}')
    return out


def dump_set(set_root):
    rels = []
    for d, _dirs, files in os.walk(set_root):
        for f in files:
            rels.append(os.path.relpath(os.path.join(d, f), set_root).replace('\\', '/'))
    rels.sort()
    lines = []; pcm = {}                         # PCM file number -> [(sample id, tag 0)]
    for rel in rels:
        b = open(os.path.join(set_root, rel), 'rb').read()
        try:
            if b[:5] == b'Root\0':
                lines += tree_lines(rel, b)
            elif b[:4] == KORF_MAGIC:
                out, kf = korf_lines(rel, b)
                lines += out
                m = re.fullmatch(r'PCM/RAM(\d+)\.PCM', rel)
                if m:
                    pcm[int(m.group(1))] = [(e.fields[4], e.fields[0]) for e in kf.entries
                                            if 4 in e.fields and 0 in e.fields]
            else:
                lines.append(f'other\t{rel}\t{len(b)}')
        except Exception:
            lines.append(f'error\t{rel}')
    if os.path.isfile(os.path.join(set_root, 'MULTISMP', 'RAM.KMP')):
        pcm_addr = {}
        for n in sorted(pcm):
            pcm_addr.update(pcm[n])
        lines += kmp_lines(set_root, pcm_addr)
    cap = set_capacity(set_root)
    for key in sorted(cap):
        lines.append(f'cap\t{key}\t{cap[key][0]}')
    return lines


# ---------------------------------------------------------------- dependency analysis
def analysis(set_root):
    """What analyze_set.py works out: which multisamples and drum samples every user sound needs,
    which files select each user sound, and which selections point at an empty slot."""
    argv = sys.argv
    sys.argv = ['analyze_set.py', set_root, os.devnull]      # the script runs on import
    try:
        import analyze_set as a
    finally:
        sys.argv = argv
    a.OUT.close()
    lines = []
    for bank, slot in sorted(a.sounds):
        e = a.sounds[(bank, slot)]
        name = e.fields.get(2, b'').split(b'\0')[0].hex()
        ms = ','.join(map(str, sorted(a.sound_ms[(bank, slot)])))
        ds = ','.join(map(str, sorted(a.sound_ds[(bank, slot)])))
        lines.append(f'sound\t{bank}\t{slot}\t{name}\t{ms}\t{ds}')
    for label, table in (('ref', a.refs), ('dangling', a.dangling)):
        for bank, pc in sorted(table):
            files = sorted(f.replace('\\', '/') for f in table[(bank, pc)])
            lines.append(f'{label}\t{bank}\t{pc}\t{len(files)}\t{sha(chr(10).join(files).encode("utf-8"))}')
    unused = [j for j in range(a.kmp.n_ms) if j not in a.used_ms]
    lines.append(f'summary\t{len(a.sounds)}\t{len(a.refs)}\t{len(a.dangling)}'
                 f'\t{sum(len(v) for v in a.dangling.values())}\t{len(a.used_ms)}')
    lines.append('unused_ms\t' + ','.join(map(str, unused)))
    cap = set_capacity(set_root)
    for key in sorted(cap):
        lines.append(f'cap\t{key}\t{cap[key][0]}')
    return lines


if __name__ == '__main__':
    mode, out_path = sys.argv[1], sys.argv[-1]
    lines = synthetic() if mode == 'synthetic' else analysis(sys.argv[2]) if mode == 'analysis' else dump_set(sys.argv[2])
    with open(out_path, 'w', encoding='utf-8', newline='\n') as fh:
        fh.write('\n'.join(lines) + '\n')

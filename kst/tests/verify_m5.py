"""Independent check of a cleanup with the Python reference (kstlib / sampledb).

  python kst/tests/verify_m5.py <cleaned set folder | cleaned RAM.KMP> <source set>

Does the same cleanup with the reference code (drop every multisample and drum sample no sound
names, then every sample nothing plays, renumbering all indices) and requires the app's
RAM.KMP to be byte-identical to it. Given a set folder, the PCM files are compared too.
"""
import sys, os, glob
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, '..'))
from kstlib import KorfFile
from sampledb import SampleDB

OUT, SRC = sys.argv[1], sys.argv[2]
db = SampleDB(SRC)
before = (len(db.samples), len(db.mss), len(db.drums))

# what the sounds of the cleaned result (or, for a bare RAM.KMP, of the source) name
sounds_from = OUT if os.path.isdir(OUT) else SRC
ms_ids = db.ms_by_id()
dr_ids = {bytes(r[118:126]): i for i, r in enumerate(db.drums)}
used_ms, used_dr = set(), set()
for f in glob.glob(sounds_from + '/SOUND/*.PCG'):
    for e in KorfFile.parse(open(f, 'rb').read()).entries:
        d = e.data()
        for i in range(len(d) - 7):
            w = d[i:i + 8]
            if w in ms_ids: used_ms.add(ms_ids[w])
            if w in dr_ids: used_dr.add(dr_ids[w])

# the reference cleanup: unused drum samples out (sounds find them by ID, so nothing else
# depends on their position), then delete_multisamples drops what no zone or drum layer plays
db.drums = [r for i, r in enumerate(db.drums) if i in used_dr]
n_dead, changed = db.delete_multisamples(sorted(set(range(len(db.mss))) - used_ms))
want = db.kmp_bytes()
after = (len(db.samples), len(db.mss), len(db.drums))
print('reference cleanup: samples %d -> %d, multisamples %d -> %d, drum samples %d -> %d; %d PCM files change'
      % (before[0], after[0], before[1], after[1], before[2], after[2], len(changed)))

kmp_path = os.path.join(OUT, 'MULTISMP', 'RAM.KMP') if os.path.isdir(OUT) else OUT
have = open(kmp_path, 'rb').read()
assert have == want, 'RAM.KMP differs from the reference (%d vs %d bytes)' % (len(have), len(want))
print('RAM.KMP is byte-identical to the reference')

if os.path.isdir(OUT):
    same = 0
    for f in db.pcm_files():
        rel = os.path.relpath(f, SRC); mine = os.path.join(OUT, rel)
        if f in changed:
            kf = changed[f]
            if kf is None:
                assert not os.path.exists(mine), rel + ' should be gone'
            else:
                assert open(mine, 'rb').read() == kf.build(), rel + ' differs from the reference'
        else:
            assert os.path.getsize(mine) == os.path.getsize(f), rel
            same += 1
    gone = sum(1 for kf in changed.values() if kf is None)
    print('PCM: %d files rewritten exactly as the reference does, %d removed, %d untouched' % (len(changed) - gone, gone, same))
    out = SampleDB(OUT)
    assert out.check_pcm_addresses() == []
    print('the cleaned set opens, validates, and every PCM address agrees')

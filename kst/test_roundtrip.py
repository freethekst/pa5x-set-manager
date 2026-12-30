"""Round-trip + link verification over a whole Pa5X .KST set folder.
Usage: python test_roundtrip.py D:/MySet.KST"""
import os, sys, glob, collections, time
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from kstlib import *

SET = sys.argv[1] if len(sys.argv) > 1 else sys.exit(__doc__)
t0 = time.time(); stats = collections.Counter(); fails = []
for f in glob.glob(SET + '/**/*', recursive=True):
    if not os.path.isfile(f): continue
    b = open(f, 'rb').read()
    try:
        if b[:5] == b'Root\0':
            stats['tree'] += 1
            if tree_build(tree_parse(b)) != b: fails.append(('tree', f))
        elif b[:4] == KORF_MAGIC:
            stats['korf'] += 1
            kf = KorfFile.parse(b)
            if kf.build() != b: fails.append(('korf-build', f))
            for e in kf.entries:
                if e.compressed:
                    raw = e.data(); stats['oc31'] += 1
                    if oc31_decompress(oc31_compress(raw)) != raw: fails.append(('oc31-recompress', f, e.name))
    except Exception as ex:
        fails.append(('error', f, repr(ex)))
print(dict(stats), 'failures:', len(fails), fails[:5], f'{time.time()-t0:.0f}s')

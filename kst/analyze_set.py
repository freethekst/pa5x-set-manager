"""Dependency report for a Pa5X .KST set: style/keyboard-set -> sound -> multisample -> sample -> PCM.
Usage: python analyze_set.py D:/MySet.KST  [report.txt]"""
import os, sys, glob, struct, collections
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from kstlib import *

SET = sys.argv[1] if len(sys.argv) > 1 else sys.exit(__doc__)
OUT = open(sys.argv[2], 'w', encoding='utf-8') if len(sys.argv) > 2 else sys.stdout
P = lambda *a: print(*a, file=OUT)


def midi_programs(smf):
    """yield (channel, msb, lsb, program) for each Program Change in a Standard MIDI File."""
    if smf[:4] != b'MThd': return
    o = 14; st = {}
    while o + 8 <= len(smf):
        ln = struct.unpack('>I', smf[o + 4:o + 8])[0]; o += 8; end = o + ln; rs = 0
        while o < end:
            while smf[o] & 0x80: o += 1
            o += 1
            s = smf[o]
            if s == 0xFF:
                o += 2; l = 0
                while True:
                    c = smf[o]; o += 1; l = (l << 7) | (c & 0x7F)
                    if c < 0x80: break
                o += l - 0; continue
            if s in (0xF0, 0xF7):
                o += 1; l = 0
                while True:
                    c = smf[o]; o += 1; l = (l << 7) | (c & 0x7F)
                    if c < 0x80: break
                o += l; continue
            if s & 0x80: rs = s; o += 1
            ch = rs & 0x0F; kind = rs & 0xF0
            if kind in (0xC0, 0xD0):
                if kind == 0xC0:
                    d = st.get(ch, {}); yield ch, d.get(0), d.get(32), smf[o]
                o += 1
            else:
                if kind == 0xB0 and smf[o] in (0, 32): st.setdefault(ch, {})[smf[o]] = smf[o + 1]
                o += 2
        o = end


# ---- user sounds
sounds = {}            # (bank, slot) -> (name, entry)
for f in sorted(glob.glob(SET + '/SOUND/*.PCG')):
    bank = os.path.basename(f)[:-4]
    for e in KorfFile.parse(open(f, 'rb').read()).entries:
        sounds[(bank, e.slot)] = e

# ---- multisamples
kmp_path = SET + '/MULTISMP/RAM.KMP'
kmp = KMP(KorfFile.parse(open(kmp_path, 'rb').read()).entries[0].data())
ms_by_id = {}
for j in range(kmp.n_ms):
    m = kmp.multisample(j); ms_by_id[m['id']] = (j, m)
ds_by_id = kmp.drum_sample_ids()

# ---- which multisamples / drum samples each user sound uses
sound_ms = {}; sound_ds = {}
for key, e in sounds.items():
    d = e.data()
    sound_ms[key] = {ms_by_id[d[i:i + 8]][0] for i in range(len(d) - 7) if d[i:i + 8] in ms_by_id}
    sound_ds[key] = {ds_by_id[d[i:i + 8]] for i in range(len(d) - 7) if d[i:i + 8] in ds_by_id}

# ---- references from styles, keyboard sets, pads
refs = collections.defaultdict(set); dangling = collections.defaultdict(set)
for f in glob.glob(SET + '/**/*', recursive=True):
    if not f.lower().endswith(('.stg', '.ksc', '.pdc', '.csc')): continue
    rel = os.path.relpath(f, SET)
    for path, n in tree_parse(open(f, 'rb').read()).walk():
        if n.kind == 'Leaf' and n.name.endswith('.mid'):
            for ch, msb, lsb, pc in midi_programs(n.data):
                bank = user_bank_from_midi(msb, lsb) if msb is not None and lsb is not None else None
                if not bank: continue
                (refs if (bank, pc) in sounds else dangling)[(bank, pc)].add(rel)

used_ms = set().union(*[sound_ms[k] for k in sounds])
used_zone_samples = set()
for j in used_ms:
    m = kmp.multisample(j)
    for z in range(m['first_zone'], m['first_zone'] + m['n_zones']):
        s = kmp.zone(z)['sample']
        if s is not None: used_zone_samples.add(s)

P('=== PA5X MEMORY (vs keyboard limits, SAMPLING MAIN > MEMORY INFO) ===')
P(format_capacity(set_capacity(SET)))

P('\n=== SUMMARY ===')
P(f'user sounds: {len(sounds)}   referenced by styles/kbd sets/pads: {len(refs)}   unreferenced: {len(sounds) - len(refs)}')
P(f'dangling references (bank/program has no sound): {len(dangling)} slots, '
  f'{sum(len(v) for v in dangling.values())} files')
P(f'RAM multisamples: {kmp.n_ms}   used by some user sound: {len(used_ms)}   unused: {kmp.n_ms - len(used_ms)}')
P(f'samples: {kmp.n_samples}   drum samples: {kmp.n_drum}   zones: {kmp.n_zones}')
P(f'user sounds using RAM multisamples: {sum(1 for k in sounds if sound_ms[k])}, using drum samples: '
  f'{sum(1 for k in sounds if sound_ds[k])}, ROM-only: {sum(1 for k in sounds if not sound_ms[k] and not sound_ds[k])}')

P('\n=== DANGLING REFERENCES (style/kbd set points at an empty user slot) ===')
for (bank, pc), files in sorted(dangling.items()):
    msb, lsb = midi_from_user_bank(bank)
    P(f'{bank} #{pc:3d} (MSB {msb} LSB {lsb} PC {pc}) <- {len(files)} file(s): {", ".join(sorted(files)[:4])}')

P('\n=== USER SOUNDS: who uses them, and which multisamples they need ===')
for key in sorted(sounds, key=lambda k: (k[0], k[1])):
    e = sounds[key]
    mss = ', '.join(sorted({kmp.multisample(j)['name'] for j in sound_ms[key]})) or ('drum samples' if sound_ds[key] else 'ROM only')
    users = refs.get(key, set())
    P(f'{key[0]} #{key[1]:3d} {e.name:24s} used by {len(users):3d} file(s) | {mss}')

P('\n=== UNUSED RAM MULTISAMPLES (no user sound points at them) ===')
for j in range(kmp.n_ms):
    if j not in used_ms: P('  ', kmp.multisample(j)['name'])

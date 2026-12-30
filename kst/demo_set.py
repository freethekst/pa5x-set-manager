"""
demo_set.py - write two made-up .KST sets for trying the app and taking screenshots.

  python demo_set.py <new folder>

Every name is invented and the audio is silence. The sets open in the app like real ones, but the
sounds hold no real sound data: don't load them on a keyboard.
"""
import os, struct, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from kstlib import KorfEntry, KorfFile, Node, tree_build

STAMP = b'Z105A ORT v1.4.3'
CODES = {'USER01': 0x09, 'USER02': 0x0A, 'USER03': 0x0C, 'USERDK01': 0x0B, 'USERDK02': 0x14}
ZONE = 16
NONE = b'\xff\xff\xff\xff'

leaf = lambda n, d: Node('Leaf', n, data=d)
branch = lambda n, c: Node('Branch', n, children=c)
root = lambda c: tree_build(Node('Root', children=c))
uid = lambda kind, n: bytes([kind, 0x5A, 0xC3, 0x11, 0x22, 0x33]) + struct.pack('>H', n)


def clip(bank, program):
    dk = bank.startswith('USERDK')
    msb, lsb = (120, 63 + int(bank[6:])) if dk else (121, 63 + int(bank[4:]))
    t = bytes([0, 0xB0, 0, msb, 0, 0xB0, 32, lsb, 0, 0xC0, program, 0, 0x90, 60, 100, 10, 0x80, 60, 0, 0, 0xFF, 0x2F, 0])
    return b'MThd\0\0\0\x06\0\0\0\x01\x01\x80MTrk' + struct.pack('>I', len(t)) + t


def style(tracks):
    var = branch('Var1.scn', [branch(t + '.pdc', [leaf('Main.mid', clip(*s))]) for t, s in tracks.items()])
    return root([branch('Main.ssn', [branch('SongStyle1.scn', [branch('S.stc', [branch('Main.ssn', [var])])])])])


def keyboard_set(sounds):
    parts = ['Upper1', 'Upper2', 'Upper3', 'Lower'][:len(sounds)]
    res = ' '.join(f'track{i + 1}="{p}.mid"' for i, p in enumerate(parts))
    par = ''.join(f'<Track{i + 1}Params mute="0"/>' for i in range(len(parts)))
    xml = f'<CLIP><RESOURCE {res}/><PARAMS>{par}</PARAMS></CLIP>'
    return root([leaf(p + '.mid', clip(*s)) for p, s in zip(parts, sounds)] + [leaf('ClipDescription.xml', xml.encode())])


def korf(entries):
    return KorfFile((b'\x02\0\0\x18', b'\x0b\0\0\0\0\0\0KORF\0'), b'\x05\x01\0\x18', entries).build()


def entry(name, address, fmt, chunk, payload, sample_id=None):
    f = {2: name.encode('latin1').ljust(28, b'\0'), 0: bytes(address), 1: bytes(fmt)}
    if sample_id: f[4] = sample_id
    f[6] = STAMP
    return KorfEntry(f, list(f), b'\0' * 4, bytes(chunk), payload)


def put(base, rel, data):
    p = os.path.join(base, rel); os.makedirs(os.path.dirname(p), exist_ok=True)
    with open(p, 'xb') as f: f.write(data)


def listing(kind, key, names):
    rows = ',\n'.join(f'    {{ "{key}":"{n}" }}' for n in names)
    return f'{{\n  "{kind}":\n  [\n{rows}\n  ]\n}}\n'.encode()


def samples(base, sounds, first, frames):
    """Two samples per multisample or drum sample; returns the IDs each sound uses."""
    recs, drums, zones, mss, pcm, uses = [], [], [], [], [], {}
    for k, (bank, slot, name) in enumerate(sounds):
        n = first + k; dk = bank.startswith('USERDK'); at = len(recs)
        for j, side in enumerate(('Low', 'High')):
            i = len(recs); sid = uid(0xA0, n * 2 + j); r = bytearray(b'\xff' * 122); label = f'{name[:18]} {side}'.encode()
            r[:6] = b'\0\0\0\0\x02\x10'; r[59:107] = bytes(48); r[75:75 + len(label)] = label; r[107:115] = sid
            r[115], r[116] = i // 60, i % 60; r[117:119] = b'\0\0'; r[119:121] = struct.pack('>H', 48000); r[121] = 60
            recs.append(bytes(r))
            head = bytearray(82); head[8:16] = sid; head[0x10], head[0x11] = 1, 0x10
            head[0x14:0x16] = struct.pack('>H', 48000); head[0x16:0x1A] = struct.pack('>I', frames)
            pcm.append(entry(label.decode(), [6, i // 60, i % 60], [2, 0], [0x12, 2, 0, 0x10], bytes(head) + bytes(frames * 2), sid))
        if dk:
            r = bytearray(126); r[:len(name)] = name.encode()
            for o in range(32, 112, 20): r[o:o + 8] = NONE * 2
            r[32:36] = struct.pack('>I', at); r[52:56] = struct.pack('>I', at + 1); r[118:126] = uid(0xC0, n); drums.append(bytes(r))
        else:
            r = bytearray(176); r[:len(name)] = name.encode(); r[34:36] = struct.pack('>H', len(zones)); r[36:164] = b'\xff' * 128
            for j in range(2):
                z = bytearray(ZONE); z[:4] = struct.pack('>I', at + j); z[10], z[11] = (59, 48) if j == 0 else (127, 72); zones.append(bytes(z))
                r[36 + 60 * j:36 + (60 if j == 0 else 128)] = bytes([j]) * (60 if j == 0 else 68)
            r[168:176] = uid(0xB0, n); mss.append(bytes(r))
        uses[bank, slot] = uid(0xC0 if dk else 0xB0, n)
    raw = struct.pack('>8H', 0x0103, 0, len(recs), 0, len(drums), 0, len(zones), len(mss)) + b'\0\0' + b''.join(recs + drums + zones + mss)
    put(base, 'MULTISMP/RAM.KMP', korf([entry('', [5, 1, 0], [8, 0], [0x11, 8, 0, 0x18], raw)]))
    for f in range(0, len(pcm), 60):
        put(base, f'PCM/RAM{f // 60 + 1:02d}.PCM', korf(pcm[f:f + 60]))
    return uses


def write_set(base, banks, styles, ksets, pads, first, frames=240000):
    sounds = [(b, i, n) for b, names in banks.items() for i, n in enumerate(names)]
    uses = samples(base, sounds, first, frames)
    for b, names in banks.items():
        put(base, f'SOUND/{b}.PCG', korf([entry(n, [4, CODES[b], i], [8, 0], [0x10, 8, 0, 0x18], b'demo ' + n.encode() + b' ' + uses[b, i]) for i, n in enumerate(names)]))
    pick = lambda pre, k: (lambda s: s[k % len(s)][:2])([s for s in sounds if s[0].startswith('USERDK') == pre])
    k = 0
    for folder, ext, groups in (('STYLE', 'stg', styles), ('KEYBOARDSET', 'ksc', ksets), ('PAD', 'pdc', pads)):
        for bank, names in groups.items():
            for n in names:
                k += 1
                if ext == 'stg':
                    data = style({'Drum': pick(True, k), 'Perc': pick(True, k * 3 + 1), 'Bass': pick(False, k % 4), 'Acc1': pick(False, k * 5 + 3), 'Acc2': pick(False, k * 7 + 5)})
                elif ext == 'ksc':
                    data = keyboard_set([pick(False, k * 3), pick(False, k * 5 + 2), pick(False, k * 7 + 4)])
                else:
                    data = root([leaf('Main.mid', clip(*pick(k % 2 == 0, k)))])
                put(base, f'{folder}/{bank}/{n}.{ext}', data)
            if ext != 'pdc': put(base, f'{folder}/{bank}/metadir.json', listing('files', 'file', [f'{n}.{ext}' for n in names]))
        put(base, f'{folder}/metadir.json', listing('subdirs', 'dir', list(groups)))
    for d in 'CHORDSEQUENCE GUITARPRESET MATRIXPRESET MAXXAUDIOPRESET MIDIPRESET QTPRESET SETTINGS SONGBOOK VOICEPRESET'.split():
        os.makedirs(os.path.join(base, d), exist_ok=True)


def number(names):
    return [f'{i + 1:03d} {n}' for i, n in enumerate(names)]


def main(out):
    write_set(os.path.join(out, 'My Set.KST'), {
        'USER01': ['Finger Bass', 'Round Bass', 'Pick Bass', 'Synth Bass', 'Warm Strings', 'Slow Strings', 'Violin Solo', 'Cello Solo', 'Oud Clean', 'Oud Soft', 'Qanun', 'Ney Breath', 'Clarinet Folk', 'Accordion 1', 'Accordion 2', 'Grand Piano'],
        'USER02': ['Bright Lead', 'Square Lead', 'Soft Lead', 'Air Pad', 'Glass Pad', 'Choir Ahh', 'Brass Stabs', 'Trumpet Live', 'Nylon Guitar', 'Steel Guitar', 'Muted Guitar', 'Organ Full'],
        'USERDK01': ['Studio Kit', 'Live Kit', 'Darbuka Kit', 'Daf Kit', 'Club Kit', 'Brush Kit'],
    }, {
        'Party': number(['Wedding Entrance', 'Fast 4-4', 'Slow 6-8', 'Line Dance', 'Halay', 'Dabke', 'Hand Claps', 'Late Night', 'Circle Dance', 'Big Finish', 'Drum Solo', 'Encore']),
        'Ballads': number(['Candlelight', 'Slow Rumba', 'Piano Waltz', 'Evening Walk', 'Old Letters', 'Rainy Day']),
        'Pop': number(['Radio Hit', 'Summer Drive', 'Club 128', 'Acoustic Pop', 'Disco Lights']),
        'Traditional': number(['Village Road', 'Harvest', 'Maqsum', 'Baladi', 'Ayoub', 'Malfuf', 'Karsilama']),
    }, {'Leads': ['Solo Violin', 'Solo Oud', 'Synth Lead', 'Clarinet + Strings'], 'Layers': ['Piano + Pad', 'Strings Wide', 'Brass + Organ']},
       {'Percussion': ['Clap Loop', 'Darbuka Fill', 'Shaker']}, 1)
    write_set(os.path.join(out, 'Guest Set.KST'), {
        'USER01': ['Fretless Bass', 'Slap Bass', 'Deep Bass', 'Upright Bass', 'Kaval', 'Zither', 'Santur', 'Flute Folk'],
        'USER03': ['Wide Strings', 'Octave Strings', 'Vintage Keys'],
        'USERDK02': ['Percussion Mix', 'Room Kit', 'Electro Kit'],
    }, {
        'Festival': number(['Opening', 'Street Parade', 'Fast Darbuka', 'Mountain Dance', 'Sunset', 'Fireworks', 'Last Train', 'Crowd Clap', 'River Song']),
        'Lounge': number(['Blue Room', 'Soft Bossa', 'Midnight Jazz', 'Velvet']),
    }, {'Guest Leads': ['Kaval Solo', 'Santur Solo']}, {'Guest Pads': ['Crowd']}, 200)


if __name__ == '__main__':
    if len(sys.argv) != 2: sys.exit(__doc__)
    main(sys.argv[1])

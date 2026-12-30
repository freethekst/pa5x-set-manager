"""
kbd2style.py - turn a Pa5X Keyboard Set (.ksc) into a Style (.stg) whose Acc tracks carry the
keyboard set's sounds, so an external keyboard on a MIDI channel can play them
("Player 2" -> Acc tracks).

  python kbd2style.py <keyboard set.ksc> <out folder> --template <style.stg>
  (the template: any style saved on the keyboard with one variation)

Mapping:  Upper1 -> Acc1   Upper2 -> Acc2   Upper3 -> Acc3   Lower -> Acc4
Per track it copies the keyboard set's setup bar (sound select, volume, pan, expression,
filter/EG offsets, FX sends, insert FX, NRPN edits) plus MIDI Effect / EQ / Octave settings.
The keyboard set's FX A and B go into the style's FX A and B.
The style has a single element (Var1): 1 bar holding one zero-velocity note per Acc track.
The style is named after the keyboard set (the keyboard shows the file name).

Both keyboard set layouts are handled:
  flat    Lower.mid / Upper1-3.mid / MFX.mid / ClipDescription.xml (Track1-4Params)
  nested  Main.ssn/RTTracks.scn/<Track>.plc/{Main.mid, ClipDescription.xml} + MFX.mid
"""
import os, re, sys, struct, copy
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from kstlib import Node, tree_parse, tree_build

MAP = {'Upper1': 'Acc1', 'Upper2': 'Acc2', 'Upper3': 'Acc3', 'Lower': 'Acc4'}
BAR = 1536                                                    # 4/4 at 384 ticks per quarter
# Insert-FX owner IDs in  F0 42 7F 78 02 20 <owner> <slot> 00 <kbd-flag> ...
#   style tracks: Bass 08, Drum 09, Perc 0A, Acc1 0B .. Acc5 0F           (kbd-flag 00)
#   keyboard set: flat Lower..Upper3 14..17, nested 00..03                  (kbd-flag 01)
# Copying a keyboard owner ID into a style makes the style track use the KEYBOARD's insert-FX
# slots (and the keyboard set's limit of 3), so it must be rewritten to the Acc track's own ID.
STYLE_TRACK_ID = {'Bass': 0x08, 'Drum': 0x09, 'Perc': 0x0A, 'Acc1': 0x0B, 'Acc2': 0x0C,
                  'Acc3': 0x0D, 'Acc4': 0x0E, 'Acc5': 0x0F}


# ------------------------------------------------------------------ minimal SMF read/write
def _vlq(b, o):
    v = 0
    while True:
        c = b[o]; o += 1; v = (v << 7) | (c & 0x7F)
        if c < 0x80: return v, o


def _wvlq(v):
    out = [v & 0x7F]; v >>= 7
    while v: out.append(0x80 | (v & 0x7F)); v >>= 7
    return bytes(reversed(out))


def smf_read(b):
    """-> (format, division, [[(tick, raw_event_bytes), ...] per track]); raw events are
    complete (status byte included, running status expanded); meta = FF.., sysex = F0 len.."""
    fmt, ntr, div = struct.unpack('>HHH', b[8:14]); o = 14; tracks = []
    for _ in range(ntr):
        assert b[o:o + 4] == b'MTrk'
        ln = struct.unpack('>I', b[o + 4:o + 8])[0]; o += 8; end = o + ln; t = 0; rs = 0; ev = []
        while o < end:
            d, o = _vlq(b, o); t += d; s = b[o]
            if s == 0xFF:
                l, p = _vlq(b, o + 2); ev.append((t, b[o:p + l])); o = p + l
            elif s in (0xF0, 0xF7):
                l, p = _vlq(b, o + 1); ev.append((t, b[o:p + l])); o = p + l
            else:
                if s & 0x80: rs = s; o += 1
                n = 1 if rs & 0xF0 in (0xC0, 0xD0) else 2
                ev.append((t, bytes([rs]) + b[o:o + n])); o += n
        tracks.append(ev); o = end
    return fmt, div, tracks


def smf_write(fmt, div, tracks):
    out = b'MThd' + struct.pack('>IHHH', 6, fmt, len(tracks), div)
    for ev in tracks:
        body = b''; last = 0
        for t, raw in ev:
            body += _wvlq(t - last) + raw; last = t
        out += b'MTrk' + struct.pack('>I', len(body)) + body
    return out


def is_meta(raw, kind=None):
    return raw[0] == 0xFF and (kind is None or raw[1] == kind)


# ------------------------------------------------------------------ keyboard set reading
def read_kbdset(path):
    """-> name, {track: (midi bytes, [xml param elements])}, MFX midi bytes"""
    root = tree_parse(open(path, 'rb').read())
    name = os.path.splitext(os.path.basename(path))[0]
    tracks = {}
    keep = ('MidiEffect', 'EQSetting', 'OctaveTuning')
    names = {c.name: c for c in root.children}
    if 'Upper1.mid' in names:                                   # flat layout
        xml = names['ClipDescription.xml'].data.decode('utf-8')
        res = dict(re.findall(r'track(\d)="(\w+)\.mid"', xml))
        for num, trk in res.items():
            m = re.search(rf'<Track{num}Params[^>]*>(.*?)</Track{num}Params>', xml, re.S)
            parts = [re.search(rf'<{k}\b[^>]*/>', m.group(1)).group(0) for k in keep
                     if m and re.search(rf'<{k}\b[^>]*/>', m.group(1))]
            tracks[trk] = (names[trk + '.mid'].data, parts)
    else:                                                       # nested layout
        rt = names['Main.ssn'].find('RTTracks.scn')
        for c in rt.children:
            if c.name.endswith('.plc'):
                xml = c.find('ClipDescription.xml').data.decode('utf-8')
                parts = [m.group(0) for k in keep for m in [re.search(rf'<{k}\b[^>]*/>', xml)] if m]
                tracks[c.name[:-4]] = (c.find('Main.mid').data, parts)
    return name, tracks, names['MFX.mid'].data


# ------------------------------------------------------------------ building the style
def retarget_ifx(raw, track):
    """rewrite one insert-FX sysex so it belongs to style track <track> (e.g. 'Acc1')"""
    if raw[0] != 0xF0: return raw
    l, p = _vlq(raw, 1); b = bytearray(raw[p:])
    if b[:5] != b'Bx ' or len(b) < 9: return raw
    b[5] = STYLE_TRACK_ID[track]; b[8] = 0
    return raw[:p] + bytes(b)


def acc_midi(template_mid, kbd_mid, track):
    """setup track = template's meta header + the keyboard track's setup events;
    pattern track = one zero-velocity note (on + off) in the single bar."""
    _, div, ttr = smf_read(template_mid)
    _, kdiv, ktr = smf_read(kbd_mid)
    assert div == kdiv == 384, (div, kdiv)
    head = [(0, raw) for t, raw in ttr[0] if t == 0 and is_meta(raw) and not is_meta(raw, 0x2F)]
    setup = [(t, retarget_ifx(raw, track)) for t, raw in ktr[0] if not is_meta(raw) and t < BAR]
    end1 = max(t for t, raw in ttr[0] if is_meta(raw, 0x2F))
    t1 = head + setup + [(max(end1, setup[-1][0] if setup else 0), b'\xff\x2f\x00')]
    note = 60
    t2 = [(BAR, bytes([0x90, note, 0])), (BAR + 96, bytes([0x80, note, 0])), (2 * BAR, b'\xff\x2f\x00')]
    return smf_write(1, div, [t1, t2])


def acc_clip_xml(template_xml, parts):
    x = template_xml
    for p in parts:
        tag = re.match(r'<(\w+)', p).group(1)
        x = re.sub(rf'<{tag}\b[^>]*/>', lambda m: p, x, count=1)
    return x


def merge_mfx(style_mfx, kbd_mfx):
    """copy keyboard FX blocks 0/1 (group 01) over the style's FX blocks 0/1 (group 00)"""
    _, div, st = smf_read(style_mfx); _, _, kt = smf_read(kbd_mfx)
    kfx = {}
    for t, raw in kt[0]:
        if raw[0] == 0xF0:
            l, p = _vlq(raw, 1); body = raw[p:]
            if body[:5] == b'\x42\x7f\x78\x02\x10' and body[5] == 0x01:
                kfx[body[6]] = (raw[:p], body)
    out = []; n = 0
    for t, raw in st[0]:
        if raw[0] == 0xF0:
            l, p = _vlq(raw, 1); body = raw[p:]
            if body[:5] == b'\x42\x7f\x78\x02\x10' and body[5] == 0x00 and body[6] in kfx \
                    and len(kfx[body[6]][1]) == len(body):
                nb = bytearray(kfx[body[6]][1]); nb[5] = 0x00
                raw = raw[:p] + bytes(nb); n += 1
        out.append((t, raw))
    return smf_write(1 if len(st) > 1 else 0, div, [out] + st[1:]), n


def fix_style_ifx(stg_in, stg_out):
    """repair a style made by the first converter version: retarget every insert-FX message
    in its Acc/Bass/Drum/Perc tracks to that track's own ID. Returns number of messages fixed."""
    root = tree_parse(open(stg_in, 'rb').read()); n = 0
    for path, node in root.walk():
        if node.kind == 'Leaf' and node.name == 'Main.mid' and len(path) > 1 and path[-2].endswith('.pdc')                 and path[-2][:-4] in STYLE_TRACK_ID and '.ksa' not in '/'.join(path):
            fmt, div, trs = smf_read(node.data); new = []
            for tr in trs:
                nt = []
                for t, raw in tr:
                    r2 = retarget_ifx(raw, path[-2][:-4]); n += r2 != raw; nt.append((t, r2))
                new.append(nt)
            node.data = smf_write(fmt, div, new)
    open(stg_out, 'wb').write(tree_build(root))
    return n


def convert(ksc, out_dir, template):
    name, ktracks, kmfx = read_kbdset(ksc)
    root = tree_parse(open(template, 'rb').read())
    song = root.find('Main.ssn').find('SongStyle1.scn')
    stc = next(c for c in song.children if c.name.endswith('.stc'))
    old = stc.name[:-4]
    stc.name = name + '.stc'
    sd = song.find('SceneDescription.xml')
    sd.data = sd.data.replace(f'name="{old}.stc"'.encode(), f'name="{name}.stc"'.encode())
    var1 = stc.find('Main.ssn').find('Var1.scn')
    tmpl_trk = var1.find('Acc1.pdc')
    new_children = []; resources = []
    for src, acc in MAP.items():
        if src not in ktracks: continue
        mid, parts = ktracks[src]
        trk = copy.deepcopy(tmpl_trk); trk.name = acc + '.pdc'
        trk.find('Main.mid').data = acc_midi(tmpl_trk.find('Main.mid').data, mid, acc)
        cx = trk.find('ClipDescription.xml')
        cx.data = acc_clip_xml(cx.data.decode('utf-8'), parts).encode('utf-8')
        new_children.append(trk)
        resources.append(f'  <RESOURCE name="{acc}.pdc" type="PadClip" track="{int(acc[3]) + 3}"/>')
    scene = var1.find('SceneDescription.xml')
    xml = scene.data.decode('utf-8')
    xml = re.sub(r'(  <RESOURCE [^>]*/>\r?\n)+', lambda m: '\r\n'.join(resources) + ('\r\n' if '\r\n' in xml else '\n'), xml, count=1)
    if '\r\n' not in scene.data.decode('utf-8'):
        xml = xml.replace('\r\n', '\n')
    scene.data = xml.encode('utf-8')
    var1.children = new_children + [scene]
    mfx = stc.find('MFX.mid'); mfx.data, nfx = merge_mfx(mfx.data, kmfx)
    data = tree_build(root)
    os.makedirs(out_dir, exist_ok=True)
    path = os.path.join(out_dir, name + '.stg')
    open(path, 'wb').write(data)
    return path, sorted(k for k in ktracks if k in MAP), nfx


if __name__ == '__main__':
    args = sys.argv[1:]
    tpl = None
    if '--template' in args:
        i = args.index('--template'); tpl = args[i + 1]; del args[i:i + 2]
    if tpl is None or len(args) < 2: sys.exit(__doc__)
    path, used, nfx = convert(args[0], args[1], tpl)
    print(f'wrote {path}: tracks {used} -> {[MAP[u] for u in used]}, FX blocks copied: {nfx}')

#!/usr/bin/env python3
# Bake Montserrat's `tnum` (tabular digits) into the default cmap as a separate family, "Montserrat Tnum".
# Slint can't turn on OpenType features, and the kiosk uses font-variant-numeric:tabular-nums for the
# clock, times, toast meta and track numbers. Run once: python3 fonts/tnum.py (needs fontTools), then
# subset to ASCII (only numbers use it): pyftsubset F --unicodes=U+20-7E --layout-features='*' --name-IDs='*'
# DejaVuSansMono.ttf (the Pi's `ui-monospace`, for the album's "N TRACKS") is subset the same way.
from fontTools.ttLib import TTFont
import os
os.chdir(os.path.dirname(os.path.abspath(__file__)))
for w in ('Medium', 'Bold'):
    f = TTFont(f'Montserrat-{w}.ttf')
    g = f['GSUB'].table
    sub = {}
    for fr in g.FeatureList.FeatureRecord:
        if fr.FeatureTag == 'tnum':
            for i in fr.Feature.LookupListIndex:
                for st in g.LookupList.Lookup[i].SubTable:
                    sub.update(st.mapping)
    for t in f['cmap'].tables:
        if t.isUnicode():
            for cp, name in list(t.cmap.items()):
                if name in sub:
                    t.cmap[cp] = sub[name]
    for r in f['name'].names:
        if r.nameID in (1, 4, 16):
            r.string = r.toUnicode().replace('Montserrat', 'Montserrat Tnum')
        elif r.nameID == 6:
            r.string = r.toUnicode().replace('Montserrat', 'MontserratTnum')
    f.save(f'MontserratTnum-{w}.ttf')
    print(w, len(sub), 'digits remapped')

"""Draws the iPhone app's icon from the Android launcher icon's vectors, no design of its own.

Android's adaptive icon is a 108dp canvas of which a launcher shows the middle 72dp; the iPhone gets
that middle, full bleed (iOS rounds the corners itself), as one 1024 px PNG in the asset catalogue.

Run: python3 apple/appicon.py   (needs rsvg-convert; run again when the Android icon changes)
"""
import subprocess
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RES = ROOT / 'android/app/src/main/res/drawable'
OUT = ROOT / 'apple/App/Assets.xcassets/AppIcon.appiconset/icon.png'
A = '{http://schemas.android.com/apk/res/android}'
# The attributes of an Android vector path and their SVG names.
SVG = {'pathData': 'd', 'fillColor': 'fill', 'strokeColor': 'stroke', 'strokeWidth': 'stroke-width',
       'strokeLineCap': 'stroke-linecap', 'strokeLineJoin': 'stroke-linejoin'}


def paths(name):
    for path in ET.parse(RES / f'{name}.xml').getroot().iter('path'):
        attrs = {SVG[k[len(A):]]: v for k, v in path.attrib.items() if k[len(A):] in SVG}
        attrs.setdefault('fill', 'none')
        yield '<path ' + ' '.join(f'{k}="{v}"' for k, v in attrs.items()) + '/>'


svg = ('<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="18 18 72 72">'
       + ''.join(paths('ic_launcher_background')) + ''.join(paths('ic_launcher_foreground')) + '</svg>')
subprocess.run(['rsvg-convert', '--background-color', '#1E2530', '-o', str(OUT)], input=svg.encode(),
               check=True)
print(OUT)

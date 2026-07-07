#!/usr/bin/env python3
"""Cleanup: fix double blank line in AGENTS.md and update TODO.md header date."""
from pathlib import Path
import re

# 1. AGENTS.md: collapse double blank lines that came from insertion
ap = Path('/home/bmo/bmo-ai/AGENTS.md')
s = ap.read_text()
# In the area we modified, there should be exactly one blank line before
# "### ReSpeaker". Replace any "\n\n\n### ReSpeaker" with "\n\n### ReSpeaker".
before = s.count('\n\n\n### ReSpeaker')
s = s.replace('\n\n\n### ReSpeaker', '\n\n### ReSpeaker')
after = s.count('\n\n\n### ReSpeaker')
ap.write_text(s)
print(f'AGENTS.md: collapsed {before - after} double blank line(s) before ReSpeaker')

# 2. TODO.md: update header date
tp = Path('/home/bmo/bmo-ai/TODO.md')
t = tp.read_text()
old_header = '> Última actualización: 2026-07-07 (resuelto bloque build audio)'
new_header = '> Última actualización: 2026-07-07 18:25 (Piper path persistente — fix aplicado)'
if old_header not in t:
    print('TODO header anchor not found — leaving as-is')
else:
    t = t.replace(old_header, new_header, 1)
    tp.write_text(t)
    print('TODO.md header updated')
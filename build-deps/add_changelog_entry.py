#!/usr/bin/env python3
"""Add 2026-07-07 Piper fix entry to CHANGELOG.md."""
from pathlib import Path

p = Path('/home/bmo/bmo-ai/CHANGELOG.md')
s = p.read_text()

# Find the last top-level "## " header to insert the new entry after it
# (CHANGELOG convention: most recent at top).
# Look for the first H2 and insert before it.
import re

# The current first H2 is "## 2026-07-07 (continuación 3) — systemd units"
# We insert our new section BEFORE it.
new_section = """## 2026-07-07 (continuación 4) — Piper path persistente (bug resuelto)

### Síntoma
- `bmo-tts` (Flask sidecar) respondía 200 a `/health` pero `/tts` devolvía 500.
- Log: `Piper binary not found: /tmp/piper/piper/piper`.
- El campo `model_loaded` en `/health` era `false`. Bot respondía solo en texto.

### Causa raíz
- El binario Piper 1.2.0 se había extraído originalmente a `/tmp/piper/piper/piper`.
- `/tmp` se borra en cada reboot físico del BMO → tras el reboot original (pre-2026-07-07),
  el binario desapareció.
- El sidecar tenía el path hardcoded como default (`/tmp/piper/piper/piper`).
- El modelo `es_AR-daniela-high.onnx` (109 MB) sí sobrevivía porque vivía en
  `~/bmo-ai/models/piper/`.

### Fix aplicado
1. Descargado Piper 1.2.0 prebuilt (aarch64) desde
   `https://github.com/rhasspy/piper/releases/download/2023.11.14-2/piper_linux_aarch64.tar.gz`.
   Tarball conservado en `build-deps/piper_linux_aarch64-1.2.0.tar.gz` por si
   toca reinstalar.
2. Extraído a `~/bmo-ai/tools/piper/` (PERSISTENTE, análogo a `tools/llama-cli`).
3. `scripts/tts_server.py`: defaults cambiados a
   `PIPER_BIN=/home/bmo/bmo-ai/tools/piper/piper/piper` y
   `PIPER_MODEL=/home/bmo/bmo-ai/models/piper/es_AR-daniela-high.onnx`.
   Comentario explicativo añadido ("Do NOT move these to /tmp again").
4. `~/.config/systemd/user/bmo-tts.service`: añadidas `Environment=` explícitas
   para `PIPER_BIN`, `PIPER_MODEL`, `TTS_PORT` → el proceso ve los paths correctos
   aunque los defaults del código cambien.
5. `daemon-reload` + `restart`. Smoke test: `POST /tts` → WAV 184 KB válido, RTF 0.81.

### Lección arquitectural (registrada en AGENTS.md)
- **Nada del runtime debe vivir en `/tmp`.** Si toca caché grande, va en
  `data/cache/`. Si toca binario externo, va en `tools/<nombre>/`. `/tmp` es
  scratch efímero de procesos.
- **Los unit files deben exportar paths críticos como `Environment=`**, no solo
  confiar en defaults del código. Así un cambio de default no tumba el servicio.
- **El sidecar Flask (`scripts/tts_server.py`) está documentado** como pieza
  externa al binario Rust. Los paths que el sidecar necesita deben vivir en
  `data/`, `models/` o `tools/`.

### Estado al cierre (2026-07-07 18:25)
- `bmo-tts.service`: active, `model_loaded: true`.
- `POST /tts` responde 200 con WAV válido.
- `/tmp` limpio de artefactos piper/tts.
- `build-deps/bmo-tts.service.proposed` movido a papelera (era un unit viejo
  no adoptado; su contenido útil ya está en el unit activo).

"""

# Find first H2 and insert before it
m = re.search(r'^## ', s, re.MULTILINE)
if not m:
    print('NO H2 found in CHANGELOG')
    raise SystemExit(1)

# Avoid duplicating if already added
if 'continuación 4) — Piper path persistente' in s:
    print('Already present, no change')
    raise SystemExit(0)

new_s = s[:m.start()] + new_section + s[m.start():]
p.write_text(new_s)
print(f'OK — inserted {len(new_section)} chars at offset {m.start()}')
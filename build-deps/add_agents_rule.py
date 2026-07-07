#!/usr/bin/env python3
"""Add filesystem layout rule to AGENTS.md."""
from pathlib import Path

p = Path('/home/bmo/bmo-ai/AGENTS.md')
s = p.read_text()

# Insert after "### Python sidecar mandatory for TTS" block.
# Anchor: end of that block — line that ends with "Do NOT attempt pure-Rust TTS. It will fail."
new_rule = """### Filesystem layout: nada de runtime en `/tmp`
- `/tmp` se borra en **cada reboot físico** del BMO. Si un binario, modelo, configuración
  o asset vive ahí, desaparecerá sin aviso la próxima vez que se corte la luz.
- **Regla**: nada del runtime debe vivir en `/tmp`. Casos y dónde van:
  - **Binarios externos** (Piper, llama-cli, futuros motores): `tools/<nombre>/`
  - **Modelos / pesos** (`.onnx`, `.gguf`, `.bin`): `models/<motor>/`
  - **Cachés grandes o state efímero**: `data/cache/<componente>/` (persiste)
  - **Logs, pids, sockets efímeros**: sí pueden ir en `data/logs/`, `data/run/`,
    `/run/<componente>/` — pero no en `/tmp`.
- **Unit files**: cualquier path crítico para el servicio debe exportarse como
  `Environment=PIPER_BIN=...`, `Environment=PIPER_MODEL=...`, etc. **No** confiar
  solo en defaults del código: un cambio de default tumba el servicio silenciosamente.
- **Historia**: el 2026-07-07 el bot quedó mudo tras reboot porque el binario Piper
  vivía en `/tmp/piper/piper/piper` (ver CHANGELOG "continuación 4 — Piper path persistente").
  No queremos repetir eso.

"""

# Anchor: the line that ends the Python sidecar section.
anchor = "Do NOT attempt pure-Rust TTS. It will fail."
if anchor not in s:
    print('ANCHOR NOT FOUND')
    raise SystemExit(1)
if 'nada de runtime en `/tmp`' in s:
    print('Already present, no change')
    raise SystemExit(0)

# Insert new rule after the anchor line + its trailing blank line(s).
# We want the new H3 to be a sibling of the other "### ..." subsections.
# Replace anchor + 1 newline (end of section line) with anchor + new_rule
# but keep one blank line between sections.
new_s = s.replace(
    anchor + '\n',
    anchor + '\n\n' + new_rule,
    1,
)
p.write_text(new_s)
print(f'OK — inserted filesystem layout rule')
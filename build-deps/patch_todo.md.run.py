#!/usr/bin/env python3
"""Patch TODO.md: mark Piper bug as resolved."""
from pathlib import Path

p = Path('/home/bmo/bmo-ai/TODO.md')
s = p.read_text()

old = """## Bug conocido: Piper binary perdido en `/tmp`

- **Síntoma**: `scripts/tts_server.py` responde 200 a `/health` pero
  `/tts` devuelve 500: `Piper binary not found: /tmp/piper/piper/piper`.
  El campo `model_loaded` en `/health` es `false`. Descubierto
  2026-07-07.
- **Causa**: tras el reboot original del Pi (pre-2026-07-07), el
  binario Piper y posiblemente el modelo `es_AR-daniela-high.onnx`
  que vivían en `/tmp/` desaparecieron. El sidecar los busca
  hardcoded como path por defecto.
- **Impacto actual**: el bot responde por Telegram solo en texto.
  Las notas de voz (que era una de las claves del proyecto) están
  desactivadas hasta recuperar Piper.
- **Pasos de recuperación** (cuando se aborde):
  1. Descargar Piper prebuilt desde
     <https://github.com/rhasspy/piper/releases> (asset
     `piper_<version>_linux_aarch64.tar.gz` para esta Pi).
  2. Extraer a `~/bmo-ai/tools/piper/` (persistente; NO en `/tmp`).
  3. Confirmar modelo `es_AR-daniela-high.onnx` + `.json`
     en `~/bmo-ai/models/piper/`.
  4. Cambiar el path por defecto en `tts_server.py` (variable env o
     flag `--piper-bin`) para que apunte al nuevo path.
  5. Restart: `systemctl --user restart bmo-tts.service` y verificar
     `/health` → `model_loaded: true`."""

new = """## Bug resuelto: Piper binary perdido en `/tmp`

- **Síntoma**: `scripts/tts_server.py` respondía 200 a `/health` pero
  `/tts` devolvía 500: `Piper binary not found: /tmp/piper/piper/piper`.
  El campo `model_loaded` en `/health` era `false`. Descubierto
  2026-07-07.
- **Causa**: tras el reboot original del Pi (pre-2026-07-07), el
  binario Piper que vivía en `/tmp/piper/piper/piper` desapareció.
  El sidecar lo buscaba hardcoded como path por defecto. El modelo
  `es_AR-daniela-high.onnx` (114 MB) sí sobrevivía porque estaba en
  `~/bmo-ai/models/piper/`.
- **Solución aplicada** (2026-07-07 18:22 CEST):
  1. Descargado Piper 1.2.0 prebuilt (aarch64) desde
     `https://github.com/rhasspy/piper/releases/download/2023.11.14-2/piper_linux_aarch64.tar.gz`
     (~25 MB, tarball conservado en `build-deps/piper_linux_aarch64-1.2.0.tar.gz`).
  2. Extraído a `~/bmo-ai/tools/piper/` (PERSISTENTE, no `/tmp`).
  3. `scripts/tts_server.py`: defaults cambiados a
     `PIPER_BIN=/home/bmo/bmo-ai/tools/piper/piper/piper` y
     `PIPER_MODEL=/home/bmo/bmo-ai/models/piper/es_AR-daniela-high.onnx`.
     Comentario añadido para que el siguiente yo no vuelva a `/tmp`.
  4. `~/.config/systemd/user/bmo-tts.service`: añadidas `Environment=`
     explícitas para `PIPER_BIN`, `PIPER_MODEL`, `TTS_PORT` → el
     proceso ve los paths correctos aunque los defaults del código
     cambien. Misma advertencia en comentario.
- **Verificación post-fix**:
  - `/health` → `model_loaded: true`, `model: es_AR-daniela-high.onnx`
  - `POST /tts "Hola..."` → 200, WAV 188 KB válido (22050 Hz mono PCM)
  - RTF ~0.81 (más rápido que realtime en la Pi 5)
- **Lección (para futuras migraciones)**: nada del runtime debe
  vivir en `/tmp`. Si toca cachés grandes, va en `data/cache/` o
  similar con persistencia. Si toca binarios externos, van en
  `tools/<nombre>/`. El `/tmp` es solo scratch efímero de procesos."""

if old not in s:
    print('ANCHOR NOT FOUND — TODO.md not modified')
    raise SystemExit(1)

p.write_text(s.replace(old, new, 1))
print('OK TODO.md updated')
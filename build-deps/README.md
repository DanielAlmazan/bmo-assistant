# build-deps/

Material pesado y shots puntuales que aún no van en `tools/` ni en `scripts/`.

## Layout

| Tipo                                     | ¿Commiteado?    | Convención                                                                              |
| ---------------------------------------- | --------------- | --------------------------------------------------------------------------------------- |
| `*.tar.gz` (upstream downloads)          | No (gitignored) | Re-descargable; se conserva aquí solo mientras está en uso durante la sesión actual     |
| Fuentes extraídas (e.g. `llama.cpp-b4500/`) | No (gitignored) | Vive aquí mientras el build las referencia; luego a `tools/` o se borra                  |
| `_archive_*/`                            | No (gitignored) | One-shots ya aplicados o scratch de sesión — referencia histórica, no fuente            |
| `README.md`, scripts reproducibles       | Sí              | Lo único que tiene valor de repo                                                        |

## Reproducir dependencias

- **Piper 1.2.0** — CHANGELOG "continuación 4 — Piper path persistente" + AGENTS.md sección "Python sidecar mandatory for TTS".
- **llama.cpp b4500** (commit upstream b131bd1) — CHANGELOG "Build del LLM" (refactor 2026-07-07 LLM). Receta: clone + `cmake -B build && cmake --build build --config Release -j4`.

## Histórico

La limpieza del 2026-07-07 (entrada 5 del CHANGELOG) dejó este directorio
prácticamente vacío de tracked: solo este README.

- **One-shots Python** que documentaban la aplicación de patches a AGENTS.md,
  TODO.md y CHANGELOG.md → `build-deps/_archive_patches/`.
- **Scratch de sesión** (incluyendo stale copies de `tg_*.rs`, outputs de
  pruebas del LLM, y el `telegram/mod.rs` monolítico pre-refactor 3c de
  277 líneas) → `build-deps/_archive_2026-07-07/`.

Por convención, **nada de runtime vive aquí** — los binarios externos
compilados van a `tools/<nombre>/` (ver AGENTS.md, sección "Filesystem
layout: nada de runtime en `/tmp`").

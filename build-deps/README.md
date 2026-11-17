# build-deps/

Heavy material and one-off shots that don't belong in `tools/` or `scripts/` yet.

## Layout

| Kind                                        | Committed?      | Convention                                                                          |
| ------------------------------------------- | --------------- | ----------------------------------------------------------------------------------- |
| `*.tar.gz` (upstream downloads)             | No (gitignored) | Re-downloadable; kept here only while the current session uses it                   |
| Extracted sources (e.g. `llama.cpp-b4500/`) | No (gitignored) | Lives here while the build references it; then moves to `tools/` or is deleted      |
| `_archive_*/`                               | No (gitignored) | One-shots already applied or session scratch: historical reference, not source      |
| `README.md`, reproducible scripts           | Yes             | The only things worth keeping in the repo                                           |

## Reproducing the dependencies

- **Piper 1.2.0**: `scripts/download-models.sh piper`. History in the CHANGELOG, "continuación 4 — Piper path persistente", and AGENTS.md, "Python sidecar mandatory for TTS".
- **llama.cpp b4500** (upstream commit b131bd1): CHANGELOG "Build del LLM" (2026-07-07 LLM refactor). Recipe: clone + `cmake -B build && cmake --build build --config Release -j4`.

## History

The 2026-07-07 cleanup (CHANGELOG entry 5) left this folder with almost
nothing tracked: only this README.

- **Python one-shots** that documented applying patches to AGENTS.md,
  TODO.md and CHANGELOG.md → `build-deps/_archive_patches/`.
- **Session scratch** (including stale copies of `tg_*.rs`, LLM test
  outputs, and the monolithic 277-line `telegram/mod.rs` from before
  refactor 3c) → `build-deps/_archive_2026-07-07/`.

By convention, **nothing runtime lives here**: compiled external binaries go
to `tools/<name>/` (see AGENTS.md, section "Filesystem layout: no runtime in
`/tmp`").

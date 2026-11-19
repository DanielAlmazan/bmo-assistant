# AGENTS.md — BMO Home AI Assistant

## Agent roles

### Senior Rust architect (auditor)
Before any significant PR or architectural change, run a senior architect audit that checks:
- **Safety**: no `.unwrap()` in production paths (use `?` or `.context()`), no `unsafe` without SAFETY comment, all `unsafe` blocks have a safety proof, no silent drops of error values (e.g., `let _ = ...` without at minimum `tracing::warn!`), no unbounded allocations
- **Modularity**: trait-based APIs for swappable engines (STT, TTS, wake-word, LLM), `Arc<AppState>` shared state, no cross-module `pub` fields that should be `pub(crate)`, each module has one clear responsibility
- **Concurrency**: synchronous primitives (`std::sync::Mutex`) in OS threads (cpal callbacks, FFI), async primitives (`tokio::sync::Mutex`) only in async contexts, no `.block_on()` in async code, no shared mutable state without synchronization
- **Error handling**: all fallible operations return `Result`, error types use `thiserror`, `#[from]` for transparent propagation, `anyhow::ensure!` for validation, no `panic!` outside unreachable branches
- **Documentation**: every `pub` item has a doc comment, non-obvious behavior is explained, wake-word pronunciation (Spanish phonetics) is referenced where relevant
- **Testing**: logic-dense modules (VAD, config, pipeline state machine) must have unit tests, hardware-dependent tests gated behind `#[cfg(feature = "hw-tests")]`, `cargo test` passes without hardware
- **Rust idioms**: prefer `&[T]` over `&Vec<T>` in function parameters, use `impl Trait` for trait-object arguments where monomorphization is acceptable, derive `Clone + Debug` on data types, prefer `anyhow::Result<T>` for application-level and `thiserror` for library-level errors
- **Release profile**: `lto = true`, `codegen-units = 1`, `strip = true` for RPi binary size

## Hardware (non-negotiable)

| Component | Role | Interface |
|-----------|------|-----------|
| Raspberry Pi 5, 8GB | Host | aarch64, Debian 12 (bookworm) |
| AI HAT+2 (Hailo-10H, 40 TOPS) | Vision NPU | M.2 / GPIO HAT |
| Seeed ReSpeaker Mic Array V3.0 + ESP32 | Audio I/O + LED ring | USB (audio class) + UART for ESP32 |
| Display + speakers | Output | HDMI / 3.5mm |
| Sonoff ZB Bridge-U (Zigbee 3.0 Matter) | Domotics bridge | WiFi/Ethernet |
| Camera (CSI) | Vision input | `/dev/video0` — reconocimiento de objetos, caras, mascotas |

## Language & toolchain

- **Rust** (stable, aarch64-unknown-linux-gnu)
- Build on RPi directly or cross-compile from x86_64. If cross-compiling, set `CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER` and install `gcc-aarch64-linux-gnu`.
- Run `cargo check` and `cargo test` before every commit. No CI yet.
- Async runtime: `tokio` (multi-threaded). All I/O must be async.

## Architecture boundaries

```
src/audio/      — Mic capture (cpal), VAD (Silero via ONNX), wake-word (Porcupine or custom)
src/stt/        — Whisper.cpp via whisper-rs
src/llm/        — LLM inference (candle or llama-cpp-rs)
src/tts/        — TTS client → calls Python sidecar (XTTS/RVC for BMO voice cloning)
src/vision/     — Camera + Hailo NPU (HailoRT C FFI → .hef models)
src/domotics/   — Zigbee2MQTT over MQTT, Sonoff bridge control
src/server/     — Axum HTTP + WebSocket server
src/telegram/   — Teloxide bot
web/            — Static frontend (HTML/CSS/JS/WASM), BMO animated face, WebRTC mic
```

## Critical constraints

### Hailo NPU
- **NPU is Hailo-10H (ID 1e60:45c4), NOT Hailo-8L.** 40 TOPS via PCIe Gen 3 on M.2.
- HailoRT SDK (C API only). No Rust crate exists — you must write FFI bindings.
- Models must be compiled to `.hef` format with Hailo Dataflow Compiler (DFC).
- **Primary use: vision** (object detection, face recognition, image classification).
- **Experimental LLM path** (Hailo-10H NPU): `Qwen2-1.5B-Instruct-Function-Calling-v1` HEF via subprocess shim `tools/hailo-bmo-bridge/`. **~4.2 s/turn** with LLMGenerator reuse (commit a895f98). Off by default; enable with `--features hailo-llm` build flag + `LLM_ENGINE=hailo` + `HAILO_LLM_HEF=.../Qwen2-1.5B-Instruct-Function-Calling-v1.hef`. See `docs/hailo-llm-session-2026-07-09.md` for production tuning details.
- **What production runs (2026-11)**: `LLM_ENGINE=hailo` with FC-v1. With streaming, intents and pre-warm, the first audio for free chat arrives in 1.8–3.7 s (see CHANGELOG 2026-11-12). The CPU `Qwen 2.5-3B Q4_K M` engine (llama-cli subprocess) is still available as the higher-quality, slower option. Historical note: Hailo LLM kept as `--features hailo-llm` opt-in. See `docs/hailo-llm-plan.md` for the production decision path (FC-v1 was triaged and its chitchat-quality ceiling was documented; CPU 3B is recommended unless latency < 4 s matters more than conversation coherence).
- TTS runs on CPU (Python sidecar).
- **Sharing the NPU between processes**: vision (`hailonet` in GStreamer) and the LLM bridge run in different processes. Without the HailoRT service this only works if every process opens the VDevice with the same `group_id` (`"SHARED"`, constants `config::HAILO_VDEVICE_GROUP` and `vision::hailo::VDEVICE_GROUP`, passed to the bridge as `HAILO_BMO_VDEVICE_GROUP`) and ROUND_ROBIN scheduling. The default "UNIQUE" group is exclusive: the second process fails with `HAILO_OUT_OF_PHYSICAL_DEVICES`. Any new NPU consumer must join the same group.
- **Current status**: HailoRT 5.3.0 installed. Module `hailo1x_pci`, device `/dev/h1x-0`, firmware 5.3.0. Python bindings in `scripts/tts_venv` (Python 3.13 venv). Model Zoo GenAI 5.3.0 installed. Firmware path: `/lib/firmware/hailo/hailo10h/`.

### Python sidecar mandatory for TTS
- Rust has no mature Spanish TTS crate, let alone voice cloning (RVC/XTTS).
- Run a Python process (`scripts/tts_server.py`) exposing a simple HTTP/gRPC endpoint.
- The Rust `src/tts/` module is a **client** to this sidecar.
- Do NOT attempt pure-Rust TTS. It will fail.

### Filesystem layout: no runtime in `/tmp`
- `/tmp` is wiped on **every physical reboot** of BMO. If a binary, model, configuration
  or asset lives there, it disappears without warning the next time the power goes out.
- **Rule**: nothing runtime may live in `/tmp`. Cases and where they go:
  - **External binaries** (Piper, llama-cli, future engines): `tools/<name>/`
  - **Models / weights** (`.onnx`, `.gguf`, `.bin`): `models/<engine>/`
  - **Large caches or ephemeral state**: `data/cache/<component>/` (persists)
  - **Logs, pids, ephemeral sockets**: may go in `data/logs/`, `data/run/`,
    `/run/<component>/`, but not in `/tmp`.
- **Unit files**: every path critical to a service must be exported explicitly, e.g.
  `Environment=PIPER_BIN=...`, `Environment=PIPER_MODEL=...`. **Don't** rely only on
  code defaults: a changed default silently takes the service down.
- **History**: on 2026-07-07 the bot went mute after a reboot because the Piper binary
  lived in `/tmp/piper/piper/piper` (see CHANGELOG "continuación 4 — Piper path persistente").
  We don't want that again.

### Wake words
- Three wake words: `BMO`, `Hey, BMO`, `Oye, BMO`.
- **Pronunciation**: Spanish phonetics: "BMO" sounds like "Bimo" [ˈbi.mo], NOT "Be Eme O" (spelled out) nor "Bi Em Ou" (English). "Hey" is pronounced as in Spanish.
- Porcupine (Picovoice) supports custom wake words but requires a license for commercial use (free dev account works for local). When creating custom wake words in Picovoice Console, use Spanish phonetics.
- Alternative: OpenWakeWord (free, ONNX-based, trainable locally).
- Wake word detection runs on CPU continuously. Must be lightweight.

### Domotics
- Sonoff ZB Bridge-U speaks Zigbee 3.0 + Matter over WiFi.
- Recommended backend: Zigbee2MQTT (MQTT broker). The Rust app subscribes/publishes to MQTT topics.
- Devices: Sonoff Zigbee sensors/relays + WiFi devices (Alexa-compatible).
- Use `rumqttc` crate for MQTT.

### TTS voice: BMO (Spanish, Adventure Time)
- Voice cloning requires audio samples of BMO's Spanish dub voice actress (María José Mestre? verify).
- Pipiline: extract clean voice clips → train RVC or fine-tune XTTS → export to `.onnx` or keep as Python service.
- This lives entirely in the Python sidecar.

### Web UI
- Frontend served as static files from `web/` via Axum.
- BMO face: `web/face.js` paints, into one inline SVG, the scenes computed by `web/bmo-face.wasm` (the shared Rust face model, `crates/bmo-face`, also used by the Pi's native screen). The loop stops when nothing moves. It covers states (idle, listening, thinking, speaking, offline), reactions, and lip-sync: the server sends a `speak` event with 12 Spanish visemes and the loudness envelope of the real Piper WAV (`src/lipsync.rs`), plus the sentence for subtitles. `web/app.js` and `web/faces/Rosto-*.svg` are the old image-swap face and are no longer loaded.
- Web chat replies play on the device that sent the message (`"audio":"client"` → `speak_audio` + binary WAV frames + `speak_end`, acknowledged with `spoken`); `?audio=bmo` keeps them on the Pi's HDMI speaker. Static files are served with `Cache-Control: no-cache` so phones don't keep an old client.
- Web mic: WebRTC or MediaRecorder API → stream audio to backend via WebSocket.
- Telegram bot: teloxide, separate Tokio task.

## Build & run

```bash
# On Raspberry Pi directly
cargo build --release --features llama
./target/release/bmo-ai

# Cross-compile from dev machine
CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc \
  cargo build --release --target aarch64-unknown-linux-gnu
```

## Testing

- Hardware-dependent tests (audio, GPIO, NPU) must be gated behind `#[cfg(feature = "hw-tests")]`.
- Without hardware, only unit tests and mock-based integration tests run.
- `cargo test` must pass without hardware connected.

## Files not to touch without explicit instruction

- `models/` — large binary files, gitignored
- `secrets.env` — API keys, tokens. gitignored. Use `dotenvy` crate to load.
- ESP32 firmware (check `firmware/respeaker/`) — separate PlatformIO/Arduino project.

## Package manager

- **Always use `pnpm`**. Never use `npm` or `yarn`.
- Install with: `npm install -g pnpm` (only place `npm` is allowed)
- Then use `pnpm install`, `pnpm add <pkg>`, `pnpm run <script>`
- Never commit `package-lock.json` or `yarn.lock` — only `pnpm-lock.yaml`
- If you accidentally create a `package-lock.json`, delete it: `rm package-lock.json`

## Naming conventions

- Code and comments in **English**.
- READMEs, config comments, templates and other code-facing docs in **English**.
- `CHANGELOG.md` in **English**; the other project docs (`docs/`) in **Spanish**.
- Git commits in **English** (since 2026-11-19; older ones are in Spanish).
- Rust modules: snake_case. Types: CamelCase. Follow standard Rust conventions.

# Plan: Acelerar BMO con la AI HAT (Hailo-10H, 40 TOPS)

> **Estado**: pendiente de aprobación. No se ha tocado código todavía.
> **Fecha**: 2026-07-08
> **Autor**: Mavis (en pair con el dueño)
> **Alcance**: Mover la inferencia del LLM de CPU (Qwen 2.5-3B Q4_K_M vía `llama-cli` subprocess) a Hailo-10H (HEF de un modelo 1.5–1.7B del Model Zoo, vía `libhailort-genai`). El path CPU se mantiene como fallback opt-in durante todo el proyecto.

## TL;DR

Estrategia "**6 fases con criterio de salida en cada una**", donde la fase 1 es el momento de la verdad: si la latencia no mejora al menos 2× respecto a CPU, abortamos sin sunk-cost. Cero cambios al path actual hasta que el alternativo esté probado. Subprocess pattern (mismo que `LlamaCppEngine` ya usa) para evitar complejidad de FFI. Cada fase termina con un artefacto funcional verificable.

---

## 0. Por qué este plan existe y qué NO es

Esto **no** es:
- Una migración a `hailo-ollama` (paquete `hailo-gen-ai-model-zoo` está roto: el binario aborta con "manifest directory not found" y no hemos localizado la ruta que busca).
- Una integración con Ollama estándar.
- Un proyecto de bindgen / FFI Rust ↔ C++.

Esto **sí** es:
- Un binario C++ pequeño (shim) que envuelve `libhailort-genai` con una CLI stdin→stdout.
- Llamado desde Rust como subprocess (idéntico al patrón actual de `LlamaCppEngine`).
- Detrás de un feature flag `--features hailo-llm` (off por defecto) y una variable `LLM_ENGINE=hailo` (también opt-in).

## 1. Hardware verificado (no es problema)

| Item | Valor | Fuente |
|---|---|---|
| Chip | **HAILO10H** | `hailortcli monitor` |
| TOPS | 40 | docs Hailo |
| RAM interna del chip | 8 GB | `hailortcli monitor` (7221 MB total) |
| Conexión | PCIe Gen 3 x1 | `lspci -vvv` |
| Driver cargado | `hailo1x_pci` | `lsmod` |
| Firmware | `/lib/firmware/hailo/hailo10h/` | `dpkg -L hailort-pcie-driver` |
| Runtime | HailoRT 5.3.0 | `hailortcli --version` |
| Model Zoo | `hailo-gen-ai-model-zoo 5.3.0` (paquete con binario pero sin HEFs) | `dpkg -l` |

**Aclaración importante sobre el device ID 45c4**: NO es Hailo-8. El driver `hailo1x_pci` cubre toda la familia "Gen 1" (Hailo-8/8L/10). La identidad real la da `hailortcli monitor Architecture: HAILO10H`. Mi confusión inicial con "45c4 = Hailo-8" es una lectura ingenua del ID; la realidad es otra.

## 2. Bloqueos posibles (analizados antes de empezar)

| # | Bloqueo | Probabilidad | Impacto | Mitigación |
|---|---|---|---|---|
| **B1** | No encuentro la URL pública de los HEFs del zoo | Media | Alto (bloquea todo) | Fase 0 dedicada. Hailo publica en `hailo-ai.github.io` o `hailo.ai/developer-zone`. Si no, contacto Hailo community. |
| **B2** | HEFs del zoo son solo para Hailo-8/8L, no para Hailo-10 | Media | Alto | Verifico en Fase 0 mirando compatibilidad del HEF parseado. Hailo 5.3.0 es reciente, debería incluir soporte 10H. |
| **B3** | Qwen 2.5-1.5B / Qwen 3-1.7B no sigue directivas `[[TOOL ...]]` | **Alta** (ya nos mordió con 1.5B) | Medio | Salvaguardia: `user_facing_summary` short-circuit (commits 9e86179, d3a201e) hace que el bot sea correcto aunque el LLM no siga directivas. Re-valido en Fase 4. |
| **B4** | Memoria: 8 GB del Pi 5 ya consume 5.2 GB; cargar HEF puede causar OOM | Media | Medio | Mido memoria en Fase 1 antes de comprometer arquitectura. Tengo swap 511 MB (lento, pero buffer). |
| **B5** | Throughput real peor de lo esperado (Hailo-10 40 TOPS pero no necesariamente 5× de CPU en LLM) | Baja-Media | Alto | **Fase 1 es el momento de la verdad**. Mido tokens/s con `hailortcli run` antes de gastar tiempo en C++/Rust. Si <2× CPU, abort. |
| **B6** | ABI inestable de `libhailort-genai` entre versiones | Baja | Bajo | **Subprocess, no FFI**. El binario C++ es el único punto de contacto con la API C++; Rust nunca ve la ABI. Si rompe, recompilamos el shim, no Rust. |
| **B7** | Licencia del HEF / modelo subyacente incompatible con uso personal | Baja | Bajo | Verifico en Fase 0. Qwen es Apache 2.0 con restricciones de uso. DeepSeek R1 es MIT. Para uso personal, OK. |
| **B8** | Plantilla de prompt distinta para Qwen 3 vs Qwen 2.5 (ChatML varía) | Media | Bajo | Detecto `model_family` y cargo la plantilla correcta. Re-valido en Fase 5. |
| **B9** | Subprocess startup cost añadido a cada inferencia | Baja | Bajo (100-500 ms) | Subprocess long-lived (mismo patrón que `LlamaCppEngine` ya usa), no se relanza por inferencia. |
| **B10** | El paquete `hailo-gen-ai-model-zoo` no incluye headers ni libs para programar contra `genai` | Media | Alto | Verifico en Fase 0. Si faltan, pueden venir con `hailo-tappas-core` (sí instalado) o requerir descargar el SDK completo. |

## 3. Estrategia general: 6 fases con go/no-go explícito

Cada fase termina con un artefacto verificable. Si el criterio de salida no se cumple, **paramos** y reportamos; no pasamos a la siguiente.

| Fase | Duración | Entregable | Criterio de salida |
|---|---|---|---|
| **0. Research** | 1-2 h | `docs/hailo-llm-research.md` con URL del HEF, modelo elegido, headers disponibles | Tenemos URL concreta del HEF a bajar y sabemos qué header include en el shim C++ |
| **1. HEF + benchmark standalone** | 1-2 h | HEF descargado, `hailortcli run` con un prompt en español devuelve tokens | **≥2× tokens/s vs CPU actual**. Si no, abortamos |
| **2. C++ shim** | 1-2 h | Binario `tools/hailo-bmo-bridge/hailo_bmo_bridge` con interfaz stdin→stdout | `echo "Hola" \| shim /path/to/model.hef` devuelve respuesta coherente |
| **3. Integración Rust** | 2-3 h | `HailoLlmEngine` con `--features hailo-llm`, opt-in, default sigue siendo CPU | Build de release arranca con `LLM_ENGINE=hailo`, contesta una pregunta |
| **4. Re-validar tool-calling** | 1-2 h | 121 tests pasando con Hailo, o nota documentada de los que fallan y por qué | Bot contesta "qué hora es" correctamente vía Telegram; los tests no regresan |
| **5. Switch producción + benchmark A/B** | 1 h | Bot en producción con Hailo, `docs/hailo-bench.md` con números | Medimos latencia real end-to-end (Telegram + LLM) y comparamos con CPU |

**Total estimado**: 7-12 horas, repartidas en varias sesiones. Sin prisa.

**Criterios de aborto**:
- Fase 0: URL del HEF no localizable en 2 h → abort. Documento el intento en `docs/hailo-attempted.md`.
- Fase 1: <2× speedup vs CPU → abort. Re-evaluar si vale la pena si el modelo 3B en HEF compensa.
- Fase 4: tests de tool-calling fallan dramáticamente → revertimos en CPU y documentamos.
- Cualquier fase: "esto va a llevar 2× más de lo estimado" → paramos y reportamos, no quemamos tiempo.

## 4. Plan detallado por fase

### Fase 0 — Research (1-2 h)
- Buscar URL pública de HEFs: `hailo-ai/hailo_model_zoo_genai` en GitHub, `hailo.ai/developer-zone`, paquetes `hailo-dataflow-compiler`.
- Verificar headers disponibles: ¿está `hailort/genai/text_generation/hailo_llm.hpp` en el sistema? ¿O hay que descargar el SDK?
- Decidir modelo: Qwen 2.5-1.5B vs Qwen 3-1.7B vs DeepSeek R1-1.5B según disponibilidad HEF.
- Verificar licencia.
- Documentar todo en `docs/hailo-llm-research.md`.

### Fase 1 — HEF + benchmark standalone (1-2 h)
- Descargar HEF a `~/bmo-ai/models/hailo/qwen2.5-1.5b.hef`.
- `sha256sum` y comparar con oficial.
- `hailortcli parse-hef` para confirmar validez.
- `hailortcli run` con prompt `"Di hola en español"` → medir tokens/s.
- Medir memoria antes/durante/después con `free -m`.
- Repetir con un prompt de 50 tokens para latencia realista.
- Comparar con Qwen 2.5-3B en CPU (medición actual: ~10-15 tok/s).
- **Si ≥20 tok/s** (≥2× CPU), procedemos. Si no, documentamos y abortamos.

### Fase 2 — C++ shim (1-2 h)
- Crear `tools/hailo-bmo-bridge/CMakeLists.txt` y `hailo_bmo_bridge.cpp`.
- API:
  - `argv[1]`: ruta al HEF.
  - stdin: prompt (terminado en EOF).
  - stdout: respuesta completa.
  - stderr: logs de HailoRT + errores.
  - SIGTERM: cleanup graceful.
- Vinculación con `pkg-config --cflags --libs hailo_genai` (o manual si pkg-config no encuentra).
- Build: `cmake -B build && cmake --build build`.
- Test: `echo "Di hola" | ./build/hailo_bmo_bridge ~/bmo-ai/models/hailo/qwen2.5-1.5b.hef`.
- Profiling: ¿arranque <1s? ¿generación como en Fase 1?

### Fase 3 — Integración Rust (2-3 h)
- `Cargo.toml`: añadir feature `hailo-llm = []` (off por defecto). NO tocar el default.
- `src/llm/hailo.rs`: nuevo, gated por `#[cfg(feature = "hailo-llm")]`.
  - `HailoLlmEngine` struct con `bridge_path: PathBuf`, `hef_path: PathBuf`, `child: Option<Child>`, lock para serializar.
  - `LlmEngine::complete(&mut self, prompt: &str)` → invoca el shim vía subprocess (idéntico al patrón de `LlamaCppEngine::complete`).
  - `LlmEngine::chat(...)` → construye prompt ChatML, llama a `complete`.
  - `LlmEngine::name()` → `"hailo-bridge"`.
- `main.rs`: `tools_builder.register(Arc::new(HailoLlmEngine::new(...)))` cuando `LLM_ENGINE=hailo` y el feature está activo.
- `src/state.rs`: si `LLM_ENGINE=hailo` no está seteado, usa CPU (default). Cero cambios al path actual.
- Test smoke: `cargo build --release --features hailo-llm`, arrancar bot, mandar un mensaje de texto plano, verificar que contesta con el shim.

### Fase 4 — Re-validar tool-calling (1-2 h)
- `cargo test --release --features hailo-llm` → todos los 121 tests deben seguir pasando.
- Si fallan, opciones:
  a) Probar siguiente modelo del zoo (Qwen 3-1.7B / DeepSeek R1-1.5B).
  b) Reforzar la directiva en el system prompt (Qwen 3 sigue directivas mejor que 2.5).
  c) Si todo falla, mantener CPU y abortar — los commits `9e86179`/`d3a201e` ya protegen al usuario de alucinaciones aunque el LLM sea desobediente, así que el bot sigue siendo **correcto** en CPU.

### Fase 5 — Switch producción + benchmark A/B (1 h)
- Aislar producción: rama git `feature/hailo-llm` (la master sigue en CPU).
- Mismo prompt exacto (10 preguntas distintas) por ambos engines, medir latencia de respuesta Telegram end-to-end.
- Documentar en `docs/hailo-bench.md` con:
  - Modelo y throughput medido.
  - Latencia P50/P95 por pregunta.
  - Calidad de respuestas (BMO character intacto, tool-calling funciona).
- Decisión basada en datos: mergear a master o cerrar el branch y archivar.

## 5. Lo que el bot hace hoy (no cambia hasta Fase 5)

Sigue exactamente igual:
- `LlamaCppEngine` invoca `llama-cli` con `qwen2.5-3b-q4km.gguf`.
- Latencia CPU Qwen 3B ~10-15 tok/s.
- Path por defecto: `LLM_ENGINE=cpu` (o lo que sea el default; no rompo nada).

## 6. Estrategia de seguridad (lo que pediste explícitamente)

1. **Path por defecto intacto durante todo el proyecto**. Hailo es opt-in vía feature flag + env var. El usuario no se queda sin bot en ningún momento.
2. **Cada fase termina con un artefacto verificable**. Si algo no funciona, abortamos sin arrastrar trabajo.
3. **Rollback en 30 segundos**: `git checkout master` y reinicio systemd. El CPU path sigue siendo el de producción todo el tiempo hasta Fase 5.
4. **Rama dedicada**: trabajar en `feature/hailo-llm`, master nunca se toca con código a medio hacer.
5. **Backup de modelos**: `qwen2.5-3b-q4km.gguf` se mueve a `models/legacy/` (no se borra) cuando empecemos a usar Hailo. Si algo va mal, swap de vuelta en 10 segundos cambiando `.env`.
6. **Benchmark antes de afirmar ganancia**: Fase 1 mide. Si no mejora 2×, abortamos. La velocidad por TOPS no es lineal con tokens/s en LLMs.
7. **Tests de tool-calling como red de seguridad**: aunque el LLM en Hailo no siga directivas, el `user_facing_summary` short-circuit hace que el bot dé datos correctos. Re-validamos tests en Fase 4.
8. **Cron self-reminder en esperas**: si cualquier fase implica esperar (descarga larga, compilación), programo un recordatorio. No asumo que el usuario está mirando.
9. **Doble check antes de Fase 5**: la única fase que toca el bot de producción. Antes de mergear a master, todo verde en el branch.
10. **No quemamos el fin de semana**: si en una sesión avanzo dos fases, paramos. El usuario debe ver y validar cada paso. No sprint de 8 horas.

## 7. Trabajo en paralelo / desconexión

El bot actual **no se apaga nunca** durante este proyecto. La única excepción es la Fase 5, que es cuando conectamos Hailo en producción. Hasta entonces:
- CPU 3B sigue activo en PID actual.
- Cualquier cambio se valida en binarios locales o con `cargo check`.
- Si necesito probar el build de Hailo, lo arranco en un puerto distinto (8081) sin tocar el 8080 que está en producción.

## 8. Lo que NO voy a hacer

- ❌ No migro a `hailo-ollama` (está roto, perdido el tiempo ahí antes).
- ❌ No uso bindgen para hacer FFI C++→Rust.
- ❌ No desinstalo nada del sistema.
- ❌ No toco el default path hasta que todo esté verificado.
- ❌ No asumo que 40 TOPS = 5× CPU. Mido primero.

## 9. Estructura de archivos nueva

```
~/bmo-ai/
├── models/
│   ├── qwen2.5-3b-q4km.gguf          # CPU actual, se mueve a legacy/ en Fase 3
│   ├── legacy/                        # backup
│   └── hailo/
│       └── qwen2.5-1.5b.hef          # descargado en Fase 1
├── tools/
│   ├── llama-cli                      # ya existe
│   └── hailo-bmo-bridge/              # nuevo, Fase 2
│       ├── CMakeLists.txt
│       ├── hailo_bmo_bridge.cpp
│       └── build/
├── src/
│   ├── llm/
│   │   ├── mod.rs
│   │   ├── llama_cpp.rs               # CPU, default
│   │   ├── hailo.rs                   # nuevo, Fase 3, gated por feature
│   │   └── noop.rs                    # ya existe
│   └── ...
├── docs/
│   ├── hailo-llm-research.md          # Fase 0
│   └── hailo-bench.md                 # Fase 5
├── Cargo.toml                         # añade feature hailo-llm
└── .env                                # añade LLM_ENGINE=...
```

## 10. Próximo paso (cuando apruebes este plan)

**Fase 0**. Investigar la URL pública de los HEFs del zoo y verificar headers. Sin tocar código del bot.

Tiempo esperado Fase 0: 1-2 h. Reporto con hallazgos antes de pasar a Fase 1.

---

**Aprobación requerida**: revisa, dime si algo no encaja (sobre todo los criterios de aborto o el "no usar `hailo-ollama`") y arranco Fase 0.

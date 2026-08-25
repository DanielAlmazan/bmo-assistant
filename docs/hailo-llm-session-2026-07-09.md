# BMO Hailo LLM — Sesión 2026-07-09

> **Nota de vigencia (2026-08-25):** este documento conserva los logs y
> benchmarks de la sesión. El cap `BMO_MAX_HISTORY` descrito abajo fue
> reemplazado por contexto externo sin historial, y FunctionGemma se añadió
> como router opcional para `get_time`. Consultar
> [`estado-funcional-2026-08-25.md`](estado-funcional-2026-08-25.md) para el
> estado operativo actual.

> Resumen consolidado para volver con cabeza fría. Cubre el día completo de trabajo (sesión de ~30 horas en el agent Mavis).

## TL;DR

| Pregunta | Respuesta |
|---|---|
| ¿Cuál es el mejor path LLM para BMO hoy? | **CPU Pi + Qwen 2.5-3B Q4_K_M** (legacy `[[TOOL]]` prompt). Hailo FC-v1 es experimental, sólo bueno para tool-call puro. |
| ¿Latencia con Hailo FC-v1 tras fixes? | **4,2 s / turno** (vs 7,3 s baseline) — reuse LLMGenerator + max_tokens=128. |
| ¿Botón de "enciende la luz" usable? | Sí en tool-call (4,2 s), **no en chitchat** — el FC-v1 1.5B degenera en frase repetida y respuestas delirantes. |
| ¿El arch consume mucho como AI server 24/7? | **~80 W idle, ~300 W carga, ~95 W promedio, ~125 €/año**. 10× más que Pi+Hailo pero calidad superior. |
| ¿Inversión recomendada? | Si ya tienes el arch encendido, sí. Si compras uno nuevo, **Beelink N100** (~25 €/año en luz) o **Mac Mini M2** (~8 €/año) son mucho más eficientes que el arch. |

## Cambios commiteados (4 commits)

### 1. `a895f98` — perf(hailo-bmo-bridge): reuse LLMGenerator + tighter max_tokens + per-call trace
- Problema: shim destruía+recreaba LLMGenerator cada turno (~5 s de warmup).
- Fix: `HAILO_BMO_REBUILD_PER_TURN=0` (default nuevo) reusa el generator con `clear_context()` entre requests.
- `HAILO_BMO_MAX_TOKENS` 256 → 128 (safety contra generaciones run-away; no afecta tool_call corto).
- `HAILO_BMO_TRACE=1` muestra breakdown per-call en stderr.
- **Resultado medido: 7,3 s → 4,2 s** (-43%).
- Breakdown típico: `clear=8ms write=0 gen_call=0 decode=4174 total=4180ms`.

### 2. `ab995cb` — fix(tools): extract tool calls wrapped in markdown XXXjson fences
- Problema: FC-v1 envuelve tool_call en ` ```json ... ``` `. Extractor `try_extract_bare_json` requería empezar por `{` → fallback a passthrough → user veía JSON crudo.
- Fix: helper `strip_markdown_fence()` que desenvuelve ` ```json`, ` ```JSON`, ` ``` ` cuando body empieza por `{` o `[`. Respeta chitchat (no false positives) y bloques Rust.
- 5 tests nuevos (incluye el payload exacto de producción del 12:57:35Z).

### 3. (Pendiente de commit ahora) — limpieza y estabilización
- `clean_user_visible()` en `bot.rs` y `orchestrator.rs`: strip `<|im_end|>`, `<|endoftext|>` antes de enviar a Telegram/usuario.
- `prompt_block_hailo_minimal()` en `tools/mod.rs`: lista tools por nombre+descripción sin instrucciones verbose (las verbose hacían invocar `get_time` hasta para "Hola!").
- `ConversationManager::from_env()` en `llm/mod.rs`: cap `BMO_MAX_HISTORY` (default 8, prod 6). Soluciona degeneración por prefill largo en conversaciones > 4 turnos.
- `HAILO_LLM_MINIMAL_PROMPT=1` activa la nueva variante.
- 6 tests nuevos, **144 totales pasando**.

## Bench — datos reales (Pi 5 + Hailo-10H + FC-v1 HEF)

| Escenario | Latencia | Notas |
|---|---|---|
| **tool_call corto** (12 tokens) | **4,18 s / turno** | 30 muestras, std ≈ 5 ms (reuse-mode) |
| **chitchat corto** (~12 tokens) | **3,50 s / turno** | misma curva |
| **chitchat medio** (~37 tokens) | **10,0 s / turno** | con max_tokens=256; con 128 habría cortado |

Interpretación: el **decode (4,2 s)** está saturado por overhead interno del Hailo runtime (LLMGeneratorCompletion::read() parece tener poll/timeout por token; sospecho 12 reads × ~250 ms = 3 s de overhead vs 1,8 s de cómputo real). El clear_context() cuesta 8 ms. La generación en sí (prefill + 12 tokens) es ~2 s; el resto es un gap arquitectural del runtime.

**Lo que SÍ arreglamos:**
- Rebuild generator (-3-5 s/turno)
- Markdown fence en tool_call (extractor)
- `<|im_end|>` filtrado
- FC-v1 invocando tools en chitchat (verbose prompt → minimal prompt)
- Contexto degenerando en frase repetida (history cap)

**Lo que NO arreglamos y es fundamental:**
- **Chitchat de calidad BMO** — FC-v1 1.5B no puede. Tendría que aceptar:
  - Latencia 7-10 s con CPU Qwen 2.5-3B en el Pi (ya implementado y probado) — chitchat coherente.
  - O AI server 24/7 (arch o Beelink N100 o Mac Mini M2) con un modelo 3B+.

## Medición consumo arch (bmo@arch, RTX 3070 Ti + Ryzen 5 3600, MSI X470, 32GB DDR4)

### Datos reales
- **GPU idle: 22,4 W** (`nvidia-smi`, 30 muestras, max 22,76 W).
- **CPU 98,7 % del tiempo en C2** (Zen 2 deep idle) — powertop HTML.
- **GPU/CPU 0 %** de carga durante captura.
- Sin `kill-a-watt` ni smart plug para watt-meter wall.

### Powertop falló al calibrar (esperado en desktops)
- `modprobe cpufreq_stats failed` (módulo no cargado).
- `RAPL Using PowerCap Sysfs : Domain Mask 5` (Mask 5 = sólo PP0 + DRAM, sin PKG; en Zen 2 + kernel 6.18 LTS el RAPL viene incompleto en esta placa).
- `"File will be loaded after taking minimum number of measurement(s) with battery only"` — powertop **requiere batería** para calibrar; en un desktop siempre enchufado nunca lo hace.
- Resumen con `-nan` wakeups/GPU/CPU → se queda colgado hasta Ctrl-C.

### Estimación wall power (no medida)
Combina componentes con benchmarks públicos de X470/Ryzen 3600/RTX 3070 Ti (TechPowerUp, AnandTech, GamersNexus):

| Estado | Componentes | Wall estimado |
|---|---|---|
| Idle 24/7 | 22,4 W GPU + 14 W CPU + 35 W resto / PSU 85 % | **70-90 W** |
| Carga LLM (Qwen 3B 4-bit) | ~165 W GPU + 30 W CPU + 50 W resto | **~290 W** |
| Uso mixto AI server 24/7 (~10 % carga) | — | **~95 W promedio** |

Coste anual arch 24/7 (€0,15/kWh): **125 €/año** (830 kWh).
Coste Pi 5 + Hailo: **~12 €/año** (80 kWh).

Ratio: arch = **10× más caro**.

## Estado actual del repositorio (Pi, branch `feature/hailo-fc-v1-toolformat`)

```
a895f98 perf(hailo-bmo-bridge): reuse LLMGenerator + tighter max_tokens + per-call trace
ab995cb fix(tools): extract tool calls wrapped in markdown XXXjson fences
9b7b8cb feat(hailo): structured-prompt mode for Qwen2-1.5B-Function-Calling-v1
caf1e2b feat(hailo): Qwen2-1.5B-Function-Calling-v1 tool marker format
2fdc97f fix(hailo-bmo-bridge): clear LLM context between requests
8382d95 feat(hailo-llm): production shim + HailoLlmEngine wiring
```

Modificaciones pendientes de commit (cambios de hoy, todavía sin commitear):
- `src/llm/mod.rs` (+38) — `ConversationManager::from_env()` + cap `BMO_MAX_HISTORY`.
- `src/main.rs` (+1/-1) — usa `from_env` en lugar de hardcoded 20.
- `src/orchestrator.rs` (+5) — usa `from_env`, llama `clean_user_visible()`.
- `src/telegram/bot.rs` (+21) — helper `clean_user_visible()`, aplicado en `reply_text`.
- `src/tools/mod.rs` (+114) — `prompt_block_hailo_minimal()`, flag `HAILO_LLM_MINIMAL_PROMPT`.

**144 tests pasando** (4 nuevos + 140 del estado anterior).

`.env` activo en `/home/bmo/bmo-ai/.env`:
```
LLM_ENGINE=hailo
HAILO_LLM_HEF=/home/bmo/bmo-ai/models/hailo/Qwen2-1.5B-Instruct-Function-Calling-v1.hef
HAILO_LLM_MINIMAL_PROMPT=1
BMO_MAX_HISTORY=6
```

Bot arrancado (PID 461282), escucha `@bmo_ejemplo_bot`. Telegram polling log muestra timeouts intermitentes a `api.telegram.org` (problema de red conocido del Pi, no de código).

## Decisiones tomadas esta sesión

1. **Default HAILO_BMO_REBUILD_PER_TURN=0** (reuse generator). El HEF se cargó una vez, se mantiene en memoria, sólo `clear_context` + `write` entre turnos. Cuesta 3-5 s/turno menos.

2. **Default HAILO_BMO_MAX_TOKENS=128** (en lugar de 256). En tool_call corto termina por EOS y no afecta. En chitchat largo evita generaciones run-away que cuelgan el shim.

3. **Default HAILO_LLM_MINIMAL_PROMPT=1** activo en producción. Soluciona FC-v1 invocando `get_time` para todo. Verbose prompt queda como legacy/default para QA/debug.

4. **Default BMO_MAX_HISTORY=8** (en código, prod usa `6`). ConversationManager cap configurable por env var. Reduce degeneración por prefill largo.

5. **Clean user-visible** centralizado en helper `clean_user_visible()`. Aplicado en bot.rs y orchestrator.rs para evitar que `<|im_end|>` y similares lleguen al usuario.

## Decisiones pendientes (cabecera fría, próxima sesión)

- **¿Qué modo de operación va a producción?** Mi voto técnico: **CPU Pi + Qwen 2.5-3B legacy** (ya funcionaba, ~7-10 s/turno, chitchat y tool_call coherentes, 6 €/año en luz). Hailo queda como bonus experimental.
- **¿Arch como AI server?** Sólo si ya está encendido por otros usos. No compensa dedicado.
- **¿Beelink N100 / Mac Mini M2?** Decisión de compra aparte, no dependiente de esta sesión.

## Riesgos abiertos

1. **Telegram getUpdates timeouts** — `api.telegram.org` a veces no responde desde el Pi. Trabajo conocido (anotado en user profile). No es de código.
2. **eWeLink login fallando** — el cloud de eWeLink cambió APIs en 2024-2025; el código del bot usa una versión vieja. Migración pendiente (no bloqueante para BMO core).
3. **DFC 5.3.0 / Qwen 2.5-3B / Hailo compile** — Hailo no soporta custom-LLM compile (Hailo staff confirmó en community forum, 2026-03/05). Esto es hard-bloqueado por el fabricante.
4. **Hailo HEF fuera del catálogo** — el sub-set disponible (Qwen2, Qwen2.5 1.5B, Qwen3 1.7B, DeepSeek-R1, Llama3.2 1B) **no incluye un modelo 3B+** apto para BMO conversacional. Tiene que venir de Hailo decidir soportarlo.

## Artifacts efímeros (preservados en `/home/bmo/bmo-ai/.dev-scratch/`)

A partir de hoy todo scratch va a `/home/bmo/bmo-ai/.dev-scratch/<nombre-fecha>/` para sobrevivir reboots. Nada en `/tmp/` (los `/tmp/` del Pi se borran al reiniciar):

```
/home/bmo/bmo-ai/.dev-scratch/bench-2026-07-09/          # scripts+logs de los benches
/home/bmo/bmo-ai/.dev-scratch/edit-2026-07-09-b/         # ediciones intermedias antes de subir
```

## Notas técnicas reutilizables (también en memory.md del agent)

- **`powertop --time` no calibra en desktops sin batería** — es comportamiento upstream. Usar kill-a-watt o smart plug para watt-meter wall en PC always-on.
- **`RAPL Domain Mask 5` en Ryzen Zen 2** indica que el driver expone sólo PP0 + DRAM pero no el package completo; mediciones RAPL wall son incompletas en esta configuración.
- **FC-v1 1.5B para BMO conversacional NO es viable** — su única fortaleza es tool-call. Para chitchat coherente hay que ir a CPU 3B+ (Qwen 2.5-3B Q4_K_M, Phi-3-mini, etc).

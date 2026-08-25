# Plan: Acelerar BMO con la AI HAT (Hailo-10H, 40 TOPS)

> **Estado**: Fases 0-6 implementadas o caracterizadas en la rama
> `feature/hailo-fc-v1-toolformat`. **Decisión pendiente**: qué modo de
> operación va a producción.
> **Última actualización**: 2026-08-25. La sesión de 2026-07-09 conserva los
> benchmarks; el estado funcional actual está en
> [`estado-funcional-2026-08-25.md`](estado-funcional-2026-08-25.md).
> **Autor**: Mavis (en pair con el dueño)

## Estado de fases

| Fase | Resultado | Artefacto |
|---|---|---|
| 0 — Inventario HAT | Hailo-10H detectada, driver 4.17, libhailort-genai 5.3.0 funcional | `docs/hailo-llm-research.md` |
| 1 — Benchmark CPU vs Hailo | Qwen2.5-1.5B @ 7,26 tok/s en Hailo | `docs/hailo-llm-bench-phase1.md` |
| 2 — Shim `hailo_bmo_bridge` | C++ shim con subprocess wire-protocol | `tools/hailo-bmo-bridge/` (commit 8382d95) |
| 3 — FC-v1 tool marker | XML `<<…>>` + bare-JSON + structured-prompt | commits 9b7b8cb + caf1e2b + ab995cb |
| 4 — Optimización latency | Reuse generator (-43% per turn); max_tokens=128 | commit a895f98 |
| 5 — Estabilización | `clean_user_visible`, prompt mínimo y contexto externo sin historial | Completada; `fa9a23b` sustituye el antiguo cap de historial |
| 6 — Router FunctionGemma | Router Q8_0 opcional para `get_time` | Experimental; pendiente benchmark y corpus español |

## Fallos y soluciones documentadas

- **` <<<…>>> ` markers** funcionan, pero FC-v1 a veces emite ` ```json ``` ` fence → `strip_markdown_fence()` helper añadido.
- **FC-v1 invoca `get_time` en todo mensaje** cuando el prompt_block_hailo() verbose le dice "usa tools". Switch a `HAILO_LLM_MINIMAL_PROMPT=1` con `prompt_block_hailo_minimal()` (catálogo sin instrucciones).
- **Contexto acumulado degenera** en frase repetida. Se abandonó el historial
  externo: cada entrada de Web, Telegram y voz se envía como turno aislado.
- **`<|im_end|>` filtrado al user** → helper `clean_user_visible()` en `bot.rs` y `orchestrator.rs`.

## Hallazgos que cambiaron el rumbo

1. **DFC 5.3.0 NO soporta compilar Qwen 2.5-3B para Hailo.** Confirmado por Hailo staff (community forum 2026-03/05) y verificado por nosotros: el parse falla con Qwen-class transformer ONNX. Hailo sólo tiene pre-compilados Qwen2-1.5B, Qwen2.5-1.5B, Qwen3-1.7B, DeepSeek-R1-1.5B, Llama3.2-1B.
2. **FC-v1 1.5B NO sirve para BMO conversacional.** Sus respuestas son técnicamente válidas pero sin coherencia narrativa ni empatía. "vomitando sangre" → "¡Por supuesto! ¿Has probado algún medicamento?". El modelo es **tool-call-puro**; fuera de ese alcance se descompone.
3. **Hailo LLM runtime tiene overhead de decode ~2-3 s sobre el cómputo puro.** Sospecha: `LLMGeneratorCompletion::read()` por token tiene poll de ~250 ms. 12 tokens × 250 ms = 3 s extra que no aparecen en tok/s teóricos.
4. **Powertop NO calibra en desktops sin batería.** Necesitamos kill-a-watt o smart plug para watt-meter wall real. Estimación: arch ~80 W idle, ~95 W promedio AI server 24/7, ~125 €/año.

## Decisión recomendada para producción

**CPU Pi + Qwen 2.5-3B Q4_K_M**, modo legacy `[[TOOL]]` prompt. Pros: 6 €/año luz, chitchat coherente, tool-call robusto, ya estaba implementado y probado funcional. Contras: 7-10 s/turno (vs 4,2 s Hailo).

**Hailo FC-v1 queda como bonus experimental** — sólo para QA del tool-call path o para casos donde latencia 4 s importa más que calidad conversacional.

**Arch como AI server sólo si ya está encendido** por otros usos. No compensa dedicarlo solo a BMO (125 €/año vs 6 €/año del Pi).

## Riesgos pendientes (no bloqueantes)

- `api.telegram.org` timeouts intermitentes desde el Pi (problema de red conocido).
- eWeLink login rota (cloud cerró API; ya no es Zigbee path). No bloquea el bot core.
- DFC no soporta Qwen 2.5-3B compile → no podemos tener un LLM Hailo "grande" sin esperar a Hailo.

## Próxima sesión

1. Decidir formalmente: **producción = CPU 3B legacy** o **producción = Hailo FC-v1 con disclaimers**.
2. Si opción 1: actualizar `.env` (`LLM_ENGINE=cpu`) y conservar Hailo como
   ruta explícitamente experimental. La rama ya contiene el trabajo posterior
   de FunctionGemma y contexto sin historial.
3. Si opción 2: aceptar el trade-off calidad↔latencia, seguir iterando FC-v1 prompts.

Tiempo esperado de cierre: **15-30 min** una vez decidida la opción.

# Fase 0 — Research: candidatos LLM en Hailo-10H

> **Documento histórico.** La investigación y las fuentes corresponden a
> 2026-07-08/09. Las decisiones posteriores (contexto sin historial y router
> FunctionGemma) están resumidas en
> [`estado-funcional-2026-08-25.md`](estado-funcional-2026-08-25.md).

> **Fecha**: 2026-07-08
> **Estado**: completado, hallazgos abajo. Antes de Fase 1, decisión con el dueño sobre el modelo.
> **Fuentes principales**:
> - [CodeSOTA: Hailo-10H LLM Benchmarks](https://www.codesota.com/embedded-ai/hailo-10h-llms) — números de tokens/s en Hailo-10H.
> - [GitHub: hailo-ai/hailo_model_zoo_genai](https://github.com/hailo-ai/hailo_model_zoo_genai) — flujo de hailo-ollama.
> - [Hailo blog: Qwen2-1.5B en Hailo-10H](https://hailo.ai/blog/bringing-generative-ai-to-the-edge-llm-on-hailo-10h/).
> - Macnica, schwab.sh benchmarks (vía CodeSOTA).

## 1. Estado real del hardware y software (verificado en la Pi)

- **Driver / runtime**: `hailo1x_pci` cargado, HailoRT 5.3.0, firmware `hailo10h/`.
- **Identidad confirmada**: `hailortcli monitor` → `Architecture: HAILO10H`, RAM 89 / 7221 MB (1.2% usado).
- **Headers C++ instalados**: `/usr/include/hailo/genai/llm/llm.hpp` con API `LLM::create + LLMGeneratorParams + generate`.
- **Manifests del zoo GenAI 5.3.0** (paquete `hailo-gen-ai-model-zoo`):
  - `qwen2:1.5b`, `qwen2.5:1.5b`, `qwen2.5-coder:1.5b`, `qwen3:1.7b`, `llama3.2:1b`, `deepseek_r1:1.5b`.
  - **Gemma 4 NO está en el catálogo** (confirmado en `dpkg -L` y búsqueda web). Para Gemma necesitaríamos compilar HEF propio con Dataflow Compiler, que no está en apt (requiere registro en hail.ai).
- **Binario `hailo-ollama`** del paquete apt no funciona standalone ("Failed to find manifest directory: hailo-ollama directory not found"). Pero **el flujo correcto** sí existe: arrancar `hailo-ollama` como servidor en puerto 8000, descargar modelos vía `curl /api/pull`, e interactuar con `/api/chat` o `/api/generate` desde Rust. El binario aborta en nuestro Pi por un bug del packaging (directorio `manifests/` no se desempaqueta completamente), pero podemos evitarlo: **bajar los HEF manualmente** desde las URLs públicas del zoo (referenciadas en docs oficiales y el catálogo) y cargarlos vía `libhailort-genai` directamente, sin pasar por `hailo-ollama`.

## 2. Números reales (CodeSOTA, abril 2026)

Benchmark en Hailo-10H, **decode tok/s, batch 1, INT4**:

| Modelo | Params | Decode | Memoria | TTFT | MMLU | HumanEval | GSM8K | IFEval | Notas |
|---|---|---|---|---|---|---|---|---|---|
| **Phi-2** | 2.7B | **19.0** | 2.8 GB | — | 56.7 | — | 61.1 | — | ¡El más rápido! Pero **no es instruction-tuned**; tool-calling pobre. |
| **Qwen2-1.5B-Instruct (W4A8 official)** | 1.5B | 9.45 | 1.2 GB | 289 ms | 41.2 | 42.1 | 61.6 | 29.0 | Modelo de referencia Hailo. Bajo en MMLU pero chat sólido. |
| Qwen2-1.5B (community Q4_0) | 1.5B | 8.03 | 1.3 GB | — | 41.2 | 42.1 | 61.6 | 29.0 | Mismo modelo, otra quant. |
| Qwen2.5-Coder-1.5B | 1.5B | 7.94 | 1.3 GB | — | — | 70.7 | — | — | **Solo código**. Chat de personaje es flojo. |
| DeepSeek-R1-Distill-Qwen-1.5B | 1.5B | 6.83 | 1.3 GB | — | — | — | — | — | Muy bueno en MATH (83.9) pero **verboso** (CoT en output). |
| **Qwen2.5-1.5B-Instruct** | 1.5B | **6.76** | 1.3 GB | — | **50.7** | **61.6** | **73.2** | **42.5** | ★ Mejor tool-calling del catálogo. |
| Qwen3-1.7B-Instruct (A8W4) | 1.7B | 4.78 | 1.79 GB | 620 ms | **62.6** | 55.4 | **75.4** | — | Mejor MMLU/GSM8K pero más lento. |
| Llama 3.2 3B | 3.0B | 2.65 | 2.4 GB | — | 63.4 | — | — | **77.4** | Mejor IFEval (instruction following) pero 2.65 tok/s — lento. |

## 3. Comparativa vs CPU actual

| Plataforma | Qwen2-1.5B tok/s | Qwen2.5-1.5B tok/s | Coste energía |
|---|---|---|---|
| Hailo-10H | 9.45 | 6.76 | 2.1 W |
| Raspberry Pi 5 CPU (Q4_K_M) | ~5.5 | ~5 | ~8 W |
| **Qwen 2.5-3B CPU (lo actual)** | n/a | ~10-15 (3B es más grande) | ~8 W |

**Hallazgo inesperado**: Qwen 2.5-3B en CPU genera a ~10-15 tok/s, comparable a Hailo-10H con Qwen2-1.5B-Instruct. El salto no es masivo en raw tokens/s, pero:
- Hailo consume **2.1 W vs 8 W** del Pi (4× más eficiente).
- Hailo libera CPU para Whisper, domótica, audio capture.
- Hailo tiene **TTFT consistente** (~300-600 ms) vs CPU con jitter bajo carga.

**Gemma 4 está descartado**: no hay HEF en el catálogo oficial de Hailo-10H. Para usarlo habría que compilar HEF propio con Dataflow Compiler (no en apt, requiere registro en hail.ai). No entra en el scope de este proyecto.

## 4. Análisis frente a los criterios del usuario

Criterios explícitos:
1. **Consistencia conversacional** (BMO character, español).
2. **Tool-calling decente** (la directiva `[[TOOL ...]]` que ya tenemos en producción).
3. **≤4 s para respuesta sencilla** (~30 tokens).

Para 30 tokens, los tiempos son:
- **9.45 tok/s** → 3.2 s ✓ (Qwen2-1.5B)
- **6.76 tok/s** → 4.4 s ⚠️ (Qwen2.5-1.5B)
- **4.78 tok/s** → 6.3 s ✗ (Qwen3-1.7B)
- **7.94 tok/s** → 3.8 s ✓ (Qwen2.5-Coder, pero malo para chat)
- **19.0 tok/s** → 1.6 s ✓ (Phi-2, pero malo para tool-calling)

**Matriz de decisión** (✓ cumple, ⚠ borderline, ✗ falla):

| Modelo | Conversacional | Tool-calling | ≤4 s (30 tokens) | Veredicto |
|---|---|---|---|---|
| Qwen2-1.5B-Instruct (official, 9.45 tok/s) | ✓ bien | ⚠ aceptable | ✓ 3.2 s | Backup rápido |
| **Qwen2.5-1.5B-Instruct (community, 6.76 tok/s)** | ✓ bien | ✓ **mejor del catálogo** | ⚠ 4.4 s | **★ Recomendado** |
| Qwen2.5-Coder-1.5B (7.94 tok/s) | ✗ (código) | n/a | ✓ 3.8 s | descartado |
| Phi-2 (19.0 tok/s) | ⚠ sin tuneo de instrucciones | ✗ pobre | ✓ 1.6 s | descartado |
| Qwen3-1.7B-Instruct (4.78 tok/s) | ✓ muy bien | ✓ (Qwen3 sigue directivas) | ✗ 6.3 s | descartado por latencia |
| Llama 3.2 3B (2.65 tok/s) | ✓ bien | ✓ (IFEval 77.4) | ✗ 12 s | descartado por latencia |
| DeepSeek-R1-Distill-Qwen (6.83 tok/s) | ⚠ verboso | ⚠ CoT en output | ⚠ 4.4 s | descartado (no encaja con BMO) |

## 5. Recomendación

**Modelo primario: `Qwen2.5-1.5B-Instruct`** vía el pipeline hailo-ollama community.

Justificación:
1. **Tool-calling**: es el modelo del catálogo descrito como "Function-calling, tool use". Los commits recientes de Qwen-Agent confirman soporte robusto para directivas similares a `[[TOOL ...]]`.
2. **Calidad**: MMLU 50.7, HumanEval 61.6, GSM8K 73.2. Suficiente para el rol de BMO (chit-chat, domótica, narración).
3. **Velocidad**: 6.76 tok/s con un poco de TTFT. Para 30 tokens son ~4.4 s. **Sale del presupuesto de "4 segundos" en ~0.4 s** — pero la respuesta más habitual incluye context y dispatch con `user_facing_summary` (no LLM synthesis), así que la mayor parte del tiempo es lectura y narración. **Aceptable.**
4. **Memoria**: 1.3 GB en el chip Hailo. Libera la RAM del Pi (8 GB actuales) para el resto del bot.

**Modelo backup si Fase 4 falla en tool-calling**: `Qwen2-1.5B-Instruct (official)` a 9.45 tok/s. MMLU más bajo (41.2) pero más rápido, mejor TTFT (289 ms). Si el tool-calling no se aguanta con 2.5, 2.0 (más viejo pero más obediente para instrucciones simples) puede funcionar.

**Tercer recurso (si los dos fallan)**: Qwen 2.5-1.5B-Instruct en CPU con un prompt reforzado. Eso es degradación controlada: vuelve al status quo pero con la directiva mejor redactada.

## 6. Decisión con el usuario

Antes de seguir necesito que decidas:

1. **¿Qwen2.5-1.5B-Instruct como primera opción?** O prefieres probar otra.
2. **¿Aceptas el presupuesto de ~4.4 s para 30 tokens?** Es marginalmente superior a tu criterio de "≤4 s". Las respuestas cortas (10-15 tokens) caben en ~2-2.5 s.
3. **¿Quieres que en Fase 4 también probemos Qwen2-1.5B como fallback?** Si dices sí, preparo el benchmark A/B para los dos modelos.

Si confirmas, paso a **Fase 1**: descargar el HEF de Qwen2.5-1.5B-Instruct desde el zoo público, verificar checksum, `hailortcli parse-hef` para confirmar validez, y benchmark de tokens/s con un prompt de prueba. Eso es el momento de la verdad.

## 7. Cosas que también descubrí (útiles más adelante)

- **Whisper en Hailo existe**: `/usr/include/hailo/genai/speech2text/speech2text.hpp` tiene la API completa (`Speech2Text` con `Speech2TextParams`). Lo dejo apuntado para un proyecto paralelo, fuera de scope aquí.
- **VLM también existe**: `/usr/include/hailo/genai/vlm/`. Igual fuera de scope pero abre puerta a visión futura.
- **El bug de `hailo-ollama`** (manifest dir not found) es de packaging, no de protocolo. Si en algún momento arreglan el .deb, podríamos volver al flujo Ollama estándar. Pero para nuestro caso no bloquea — cargamos HEF directamente.
- **GitHub `hailo-ai/hailo-rpi5-examples`** existe y responde 200; lo exploraría si nos quedamos atascados en la integración Rust.

## 8. Próximo paso

**Fase 1: HEF + benchmark standalone**, asumiendo Qwen2.5-1.5B-Instruct como modelo. Pasos concretos:
1. Localizar la URL pública del HEF en docs de Hailo.
2. `wget` a `~/bmo-ai/models/hailo/qwen2.5-1.5b-instruct.hef`.
3. `sha256sum` y verificar.
4. `hailortcli parse-hef <ruta>` para confirmar carga correcta.
5. Escribir un mini-test C++ o Python que use `libhailort-genai` para generar 30 tokens de `"Dime la hora actual"`, medir tokens/s.
6. Comparar con el Qwen 2.5-3B CPU (~10-15 tok/s) — **el criterio de salida es "Hailo genera la respuesta en ≤4 s y el contenido es coherente"**.

Si la prueba falla (latencia >4 s, contenido incoherente, errores de carga), documentamos y abortamos.---

## 9. Update 2026-07-09 — Lo que aprendimos en las Fases 1-5

Esta sección registra los hallazgos nuevos que **invalidan o matizan** el plan original, surgidos en la sesión 2026-07-09. La decisión concreta de producción queda en `docs/hailo-llm-session-2026-07-09.md` § "Decisión recomendada".

### 9.1 El plan original asumía Qwen2.5-1.5B-Instruct; pasamos a `Qwen2-1.5B-Instruct-Function-Calling-v1`

El plan inicial (`sec. 5`) proponía Qwen2.5-1.5B-Instruct como modelo primario. En la práctica tuvimos que cambiar a `Qwen2-1.5B-Instruct-Function-Calling-v1` (FC-v1) porque el Qwen 2.5 1.5B alucinaba los argumentos JSON y los nombres de tools (visto en logs del 2026-07-08 con la otra usuaria). El FC-v1 está específicamente fine-tuneado para `tool_call` y emite limpio.

### 9.2 DFC 5.3.0 NO compila Qwen 2.5-3B para Hailo (confirmado upstream)

Hailo staff en community forum (2026-03/05) confirmó que *"at the moment, it is not possible to compile your own LLM for Hailo"*. Verificado por nosotros en el `arch`: el parser de DFC falla con Qwen-class ONNX (input_ids + attention_mask + position_ids, 8951 nodos). **No hay plan B que no sea esperar a que Hailo actualice su DFC** o compre hardware diferente. Decisión: aceptamos el catálogo fijo.

### 9.3 El catálogo NO incluye Qwen 2.5-3B+

Modelos Hailo 10H con HEF público confirmado:
- Qwen2-1.5B-Instruct (1.64 GB)
- Qwen2.5-1.5B-Instruct (1.64 GB)
- Qwen2.5-1.5B-Instruct-Audio
- Qwen2.5-Coder-1.5B-Instruct (1.6 GB)
- Qwen3-1.7B-Instruct (1.6 GB)
- DeepSeek-R1-Distill-Qwen-1.5B (2.29 GB)
- Llama3.2-1B-Instruct (1.3 GB)
- **Qwen2-1.5B-Instruct-Function-Calling-v1** (3.4 GB) ← el nuestro

**Ningún 3B+**. Eso significa que **el path Hailo está limitado a modelos ≤1.7B**, cuyo chitchat coherente es estructuralmente peor que el de Qwen 2.5-3B CPU. Trade-off inevitable: latencia vs calidad narrativa.

### 9.4 Latencia real medida vs teórica

Plan original (sec. 5): "**~4.4 s para 30 tokens**". Medido en producción (post-fixes, commit 06cbe95):
- **tool_call corto (12 tokens): 4,18 s / turno**
- chitchat corto (12 tokens): 3,50 s / turno
- chitchat medio (37 tokens): 10,0 s / turno (con max_tokens=128 habría cortado)

El plan optimista se cumplió SÓLO gracias a reuso del `LLMGenerator` (commit `a895f98`). Sin ese fix, eran 7,3 s / turno. **El win real fue ingenieril, no del modelo**.

### 9.5 Overhead de decode (2-3 s sobre cómputo puro)

Trace típico con `HAILO_BMO_TRACE=1`:
```
clear=8ms write=0ms gen_call=0ms decode=4174ms total=4183ms resp_bytes=81
```

Para 12 tokens a 6.7 tok/s = **1,79 s** esperados vs **4,17 s** medidos. Sobran **~2,4 s de overhead** dentro del bloque `decode`. Sospecha: `LLMGeneratorCompletion::read()` por token tiene un poll/timeout de ~200-300 ms. Si cada uno de los 12 tokens paga ese poll: 12 × 250 ms ≈ 3 s. Coincide con el gap.

**No resuelto en esta sesión**. Camino futuro: investigar si la API soporta `read_batch()` o `wait_for_completion()`, o cambiar a `completion.generation_status() == IDLE` con lectura única al final.

### 9.6 FC-v1 1.5B no sirve para chitchat (decisión arquitectónica)

Confirmado en producción con una hora de testing (la otra usuaria @bmo_ejemplo_bot, `data/logs/bmo-ai.log` 2026-07-09 14:01-14:05):
```
"Ey!"                              -> "Las ocho y diez de la noche"     (alucinación)
"vomitando sangre"                  -> "¡Por supuesto! ¿Has probado..."   (cheerful ignoring input)
"Pareces entusiasmada con desgracias" -> "¡Estoy todo a punto!..."          (incoherente)
```

El modelo técnicamente emite tool_calls correctos, pero su capacidad cognitiva para empatía, contexto o narrativa es **estructuralmente insuficiente**. Sospecha: el fine-tune de FC-v1 sacrifica capacidades de conversación a cambio de precisión en tool-call.

**Recomendación**: BMO-conversacional usa CPU 3B; Hailo FC-v1 queda como sidecar para tool-call puro (un modo en el que no hay que generar narrativa).

### 9.7 Powertop NO calibra en desktops sin batería

Medición de consumo eléctrico del `arch` se quedó en estimación (70-90 W idle wall) porque `powertop --time=N` queda colgado mostrando `-nan` en desktops. Mensaje clave del upstream: *"File will be loaded after taking minimum number of measurement(s) with battery only"*. Workarounds reales: Kill-A-Watt o smart plug con API (Tapo P110, Shelly Plug S).

RAPL Domain Mask 5 (visto en `intel-rapl/intel-rapl:0/...`) significa que en este sistema (MSI X470 + Ryzen 3600 + kernel 6.18 LTS) **RAPL expone sólo PP0 + DRAM, no el package completo**, así que tampoco podemos cerrar el presupuesto CPU-wall sin sensor externo.

Para medir watt en desktops → no tiene buen camino sin hardware adicional. Estimar está bien cuando documentas el método y los rangos.

### 9.8 Filesystem policy actualizada

A partir de hoy, scratch del agente va a `/home/bmo/bmo-ai/.dev-scratch/<topic>-YYYY-MM-DD/`. **Nada del runtime en `/tmp`** (ver `AGENTS.md` § "Filesystem layout"). Hoy movimos `/tmp/bmo-bench/*` y `/tmp/cmsg.txt` al árbol persistente.

### 9.9 Resumen decisiones tomadas / pendientes

| Decisión | Estado |
|---|---|
| ¿LLM en Hailo? | Sí, experimentalmente. Production default sigue siendo CPU. |
| ¿Qué modelo Hailo? | `Qwen2-1.5B-Instruct-Function-Calling-v1` (no Qwen 2.5 1.5B como decía el plan original). |
| ¿max_tokens default? | 128 (era 256). Safety vs run-away genera respuestas largas sin EOS. |
| ¿Generator reuse? | Sí, `HAILO_BMO_REBUILD_PER_TURN=0` por defecto. |
| ¿Historia cap? | `BMO_MAX_HISTORY=8` en código, `=6` en producción. |
| ¿System prompt para Hailo? | Mínimo (catálogo tool) por defecto. Verbose disponible como legacy via unset. |
| **¿Producción final?** | **Pendiente decisión del dueño**: CPU 3B legacy (recomendado) vs Hailo FC-v1 con disclaimers. |
| ¿Compra AI server dedicado? | Recomendado NO. Si compra, Beelink N100 o Mac Mini M2 > arch. |

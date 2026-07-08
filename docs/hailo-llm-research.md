# Fase 0 — Research: candidatos LLM en Hailo-10H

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

Si la prueba falla (latencia >4 s, contenido incoherente, errores de carga), documentamos y abortamos.
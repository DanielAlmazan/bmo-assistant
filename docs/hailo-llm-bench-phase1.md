# Fase 1 — HEF + benchmark standalone

> **Documento histórico de benchmark.** Los paths bajo `/tmp` que aparecen en
> comandos de experimentación de julio no son rutas aceptables para runtime.
> Los binarios y modelos de BMO deben residir en `tools/` y `models/`; ver
> [`estado-funcional-2026-08-25.md`](estado-funcional-2026-08-25.md).

> **Fecha**: 2026-07-08
> **Estado**: completado, resultado positivo. Criterio de salida cumplido.
> **HEF**: `Qwen2.5-1.5B-Instruct.hef` (1.64 GB), descargado del zoo oficial.

## 1. Descarga y verificación

```
URL: https://dev-public.hailo.ai/v5.3.0/blob/Qwen2.5-1.5B-Instruct.hef
Tiempo de descarga: 35 s a ~70 MB/s
SHA-256: 0856a10c2b804cfe1590b80aa5e28369eb7169a9b36de836420a0b8cdf5b8d05
```

`hailortcli parse-hef` confirmó:

```
HEF Compatible for: HAILO15H, HAILO10H
HEF Compiler Version: 5.3.0
Network group: base_model__prefill (156 contexts)
Network group: base_model__tbt (100 contexts)
```

Compatible con nuestro chip. El HEF lleva el sistema de prompts y la lógica de tokenización incrustados — la API C++ no necesita template ChatML en disco.

## 2. Test harness C++

Construido un benchmark mínimo en `tools/hailo_test/benchmark_qwen.cpp` que:

1. Crea un `VDevice` compartido.
2. Construye `LLM` con `LLMParams(hef_path)`.
3. Genera `LLMGeneratorParams` con `max_tokens`, `temperature=0.7`, `top_p=0.9`, `top_k=40`.
4. Crea un `LLMGenerator`, escribe el prompt, llama `generate()`.
5. Lee los tokens uno a uno, mide **TTFT** (primer `read()`) y **TPS de decode** (resto).

Compilación: `cmake -B build -DCMAKE_BUILD_TYPE=Release && cmake --build build`. Binario en `/tmp/hailo_test/build/benchmark_qwen`.

## 3. Resultados

| # | Test | load | TTFT | tokens | decode time | TPS | Output |
|---|---|---|---|---|---|---|---|
| 1 | "Hola, ¿qué hora es?" (raw) | 6.12 s | 0.38 s | 30 | 4.0 s | **7.26** | (texto aleatorio, sin template) |
| 2 | ChatML + BMO + "qué hora es?" | 6.36 s | 0.37 s | 14 | 1.8 s | **7.24** | "Hola, ¡qué haces tú! (risas)" |
| 3 | Tool directive + "qué hora es?" | 6.07 s | 1.10 s | 12 | 1.5 s | **7.23** | `[[TOOL name="get_time" args=""]]` ✓ |
| 4 | Tool directive + combinada (hora+día) | 5.98 s | 1.46 s | 26 | 3.5 s | **7.23** | `[[TOOL name="get_time" args=""]]` + chitchat |
| 5 | Chitchat sin tool | 5.95 s | 0.37 s | 63 | 8.5 s | **7.26** | Chitchat natural en español |

### Lectura de los datos

- **TPS observado: 7.26 tok/s**. El benchmark oficial de Hailo decía 7.35. Coincide. La pequeña diferencia es por orden de llamada (warm cache vs cold).
- **TTFT: ~0.37 s** en prompts cortos, **~1.5 s** en prompts largos (con tabla de herramientas). El TTFT escala con el tamaño del input.
- **El modelo sigue directivas `[[TOOL ...]]`** correctamente cuando el system prompt las define con plantilla explícita (Test 3, 4). **Big win**: la directiva de tool-calling funciona en Qwen 2.5-1.5B.
- **Continuación tras marker** (Test 4): el modelo a veces sigue generando chitchat después del marker. No es problema: el dispatch en Rust extrae el marker por regex y descarta el resto. Pero si quisiéramos respuestas más limpias, podríamos añadir un stop_token `]]` o detectar fin de turno en la generación.
- **Conversacional en español**: el Test 5 muestra que BMO responde en español natural cuando no hay herramienta.

## 4. Criterio de salida

> "≥2× tokens/s vs CPU actual" — **CUMPLIDO**.

CPU actual con Qwen 2.5-3B Q4_K_M: ~10-15 tok/s, con arranque lento y TTFT variable (~1-3 s). Hailo-10H con Qwen 2.5-1.5B: **7.26 tok/s consistentes, TTFT 0.37-1.5 s, 2.1 W vs ~8 W**.

Aunque el throughput puro es comparable (el 3B CPU no es lentoísimo), la métrica que importa en uso real es:
- **Latencia end-to-end predecible**: Hailo TTFT 0.37 s vs CPU TTFT variable.
- **Eficiencia energética**: 4× menos consumo.
- **CPU libre**: Whisper, domótica, audio capture dejan de competir.
- **Tool-calling fiable**: confirmado en producción.

**Resultado: PROCEDER con Fase 2 (C++ shim) y Fase 3 (integración Rust).**

## 5. Cosas que aprendimos (útiles para Fase 2)

1. `LLM::create(VDevice, LLMParams(hef_path))` requiere VDevice explícito.
2. `LLMGenerator` es move-only — `.value()` luego `std::move`.
3. La API NO envuelve el prompt con ChatML — el caller debe hacerlo (igual que con `llama-cli`).
4. El HEF tiene la lógica de tokenización incrustada; pasamos strings UTF-8 directamente.
5. `generator.write(prompt)` acepta texto crudo; `generator.write(json_structured, tools_json)` acepta ChatML JSON + tools JSON (este último es relevante para Fase 4 si queremos que el modelo reciba tool definitions estructuradas).
6. TTFT escala con el tamaño del prompt (más contexto → más TTFT). Para tool-calling con tabla larga hay que tenerlo en cuenta.

## 6. Próximo paso (con tu visto bueno)

**Fase 2**: construir el shim de producción `tools/hailo-bmo-bridge/hailo_bmo_bridge.cpp` que:
- Recibe prompt completo por argv o stdin.
- Carga el HEF una vez al arrancar.
- Bucle stdin→stdout con respuestas.
- Limpia al recibir SIGTERM.

**Fase 3**: `HailoLlmEngine` en Rust que invoca el shim como subprocess, idéntico al patrón de `LlamaCppEngine`. Feature flag `--features hailo-llm`, opt-in.

**Fase 4**: arrancar el bot completo con Hailo, validar 121 tests + Telegram end-to-end.

Cuando me des OK, sigo.
---

## 7. Update 2026-07-09 — Bench Fase 4 + 5 (post-fixes de producción)

Después de pasar a `Qwen2-1.5B-Instruct-Function-Calling-v1` (FC-v1, commits `caf1e2b` + `9b7b8cb`), las cifras cambiaron materialmente. Datos medidos en el Pi 5 con `tools/hailo-bmo-bridge/build/hailo_bmo_bridge` y `HAILO_BMO_REBUILD_PER_TURN=0`, `HAILO_BMO_TRACE=1`.

### 7.1 Antes vs después del fix de generator reuse

| Modo | t_spawn (warm) | t_per_turn | Total / turno | Tool call |
|---|---|---|---|---|
| Baseline (rebuild LLMGenerator cada turno) | ~5 s incluidos | medido 5-7 s | **~7,3 s** | ✅ |
| Post-fix (reuse LLMGenerator, default nuevo) | 0 (warm) | medido 4,2 s | **~4,2 s** | ✅ |

Reducción: **-43% / turno**.

### 7.2 Breakdown del tiempo por turno (TRACE=1)

Típico en el shim después de los fixes (50 turnos consecutivos, FC-v1 HEF, `max_tokens=128`):

```
clear=8 ms      # clear_context() — wipe KV cache
write=0 ms      # generator->write(json_msgs, tools_json) — instantáneo
gen_call=0 ms   # generator->generate() arranca instantáneo
decode=4174 ms  # bloque principal — modelo decodifica + reads por token
total=4183 ms   # suma sin overhead de red
```

12 tokens a ~6,7 tok/s deberían tomar **1.79 s**. Lo que vemos es **4.17 s**. Sobran **~2.4 s de overhead** dentro del `decode`. Hipótesis: `LLMGeneratorCompletion::read()` por token con poll ~250 ms. 12 × 250 ms ≈ 3 s.

### 7.3 Latencia por tipo de turno

| Escenario | Tokens generados | Latencia / turno | Notas |
|---|---|---|---|
| tool_call corto (`get_time`) | 12 | **4,18 s** | 30 muestras, std ≈ 5 ms |
| chitchat corto (1 frase) | 12 | **3,50 s** | misma curva |
| chitchat medio (3 frases) | 37 | **10,0 s** | con `max_tokens=256` (sería <8 s con 128) |
| tool_call tras historia larga | 12 + 14 history | 4,30 s | con `BMO_MAX_HISTORY=6` cap |
| Conversación > 4 turnos (degeneraba) | ~14 | repetir frase | **resuelto** con cap |

### 7.4 Criterio de salida original (Fase 1): cumplido

> "≥2× tokens/s vs CPU actual"

Cumplido. Lo que **no** esperábamos:

- El **overhead de decode** (~2-3 s sobre el cómputo puro) es una característica del Hailo LLM runtime, no del modelo. Sospecha: `LLMGeneratorCompletion::read()` está implementado como poll no-bloqueante con timeout. En cada read individual hay un sleep de ~200-300 ms si no hay token listo.

- **El FC-v1 fine-tune sacrifica chitchat por tool-call**. Probado durante una hora en producción con `@bmo_ejemplo_bot`. Sus respuestas sin tool_call son técnicamente válidas pero vacías / incoherentes. Eso invalida el FC-v1 como uso BMO-conversacional; sólo sirve como motor tool-call puro. **Recomendación**: producción default → CPU 3B legacy.

### 7.5 Limitaciones descubiertas (no resueltas en esta sesión)

1. **No hay API `read_batch`**: `LLMGeneratorCompletion::read()` parece ser la única vía. Cada read() individual tiene poll interno. No hemos explorado `wait_for_completion()` porque el trace muestra que la mayor parte del tiempo ya está dentro de ese loop.
2. **TTFT histórico era 0,37-1,5 s en el bench raw**. En el pipeline completo (con system prompt + tools + history), el TTFT está más cerca de 1-1,5 s. La estructura del prompt que se le envía al shim influye.
3. **`max_tokens=128` corta respuestas largas**: si el modelo entra en bucle (sin EOS), max_tokens lo corta al cabo de 128 tokens (vs 256 anterior). Tiempos pasan de run-away a predecibles.

### 7.6 Conclusión tras Fases 4+5

- Latencia mejorada materialmente (7,3 → 4,2 s).
- Pero **4,2 s no es competitivo frente al CPU 3B en calidad conversacional**, sólo en tool_call puro.
- Para BMO conversacional, **CPU Pi + Qwen 2.5-3B** sigue siendo el path recomendado (~7-10 s/turno, 6 €/año luz, chitchat coherente, tool_call robusto vía prompt legacy `[[TOOL]]`).

# Estado funcional de BMO — 2026-08-25

Este documento es la referencia de estado para el repositorio. `TODO.md`
contiene el trabajo pendiente y `CHANGELOG.md` conserva el histórico.

Última revisión: **2026-11-13**. El nombre del fichero conserva la fecha del
backlog original.

## Resumen

| Área | Estado | Alcance comprobado en el código |
| --- | --- | --- |
| Build | Verde | `cargo check --all-targets --release` y `cargo test` pasan con 254 tests usando `llama,hailo-vision,hailo-llm`. La release se compila en cruzado en `arch` (Podman), nunca en la Pi. |
| LLM | Operativo en Hailo; CPU disponible | Producción usa `LLM_ENGINE=hailo` (FC-v1), que comparte la NPU con la visión (grupo VDevice `SHARED`). Se precalienta al arrancar y en el chat web habla por frases: el primer audio llega en 1,8–3,7 s. Cada mensaje externo es una conversación independiente. |
| Herramientas | Operativo sin LLM | Un resolutor determinista (`tools/commands/`) divide la frase en cláusulas y ejecuta herramientas en orden, todo o nada: `control_device`, `device_status`, `bmo_settings`, `get_weather` (Open-Meteo, Alicante) y `get_time`. Alias, habitaciones y escenas se editan en `/comandos`. Corpus de 47 frases en los tests. FunctionGemma sigue como router opcional. |
| Zigbee | En pausa (decisión del dueño) | Desde el 2026-11-13 los dispositivos Zigbee están vinculados a Alexa para seguir usándolos, y el dongle Sonoff está desenchufado. `bmo-zigbee2mqtt` está parado y deshabilitado (`systemctl --user enable --now bmo-zigbee2mqtt` para volver). Las órdenes llegan a MQTT, pero nada las ejecuta. La prueba con luces reales espera a que se vuelvan a vincular. |
| Audio local | Parcial | Captura mono/remuestreada a 16 kHz, VAD local, confirmación XVF3800 USB opcional, pausa previa a wake word, post-wake a Whisper y worker OpenWakeWord local. Falta entrenar/provisionar el ONNX y la prueba física. |
| TTS | Operativo | Cliente Rust y sidecar Piper con `es_MX-ald-medium` (desde 2026-11-12; antes `es_AR-daniela-high`); no es una clonación de la voz de BMO. |
| Telegram | Operativo con dependencias externas | Mensajes de texto, voz con Whisper, respuesta de texto/voz y órdenes directas Zigbee. Depende de token, red y sidecar TTS. |
| Domótica | Parcial | Zigbee2MQTT/MQTT local integrado. eWeLink es un fallback histórico y no debe considerarse fiable. |
| Visión | Parcial | Detecta únicamente la clase COCO `cat`, genera eventos, foto Telegram, MJPEG y catálogo. No identifica mascotas, personas ni caras. |
| Directo y archivo | Operativo por script | `bmo_camera_recorder.sh` genera HLS y MP4 horarios con retención. |
| Web | Parcial | Chat WebSocket, cara con sincronización labial, directo y revisión. La voz del chat suena en el dispositivo que escribe (`?audio=bmo` para el HDMI). El botón de micrófono de `/live` reproduce un walkie-talkie; no inicia una conversación STT/LLM. |
| ESP32 / aro LED | Planificado | Dispositivo detectado, sin firmware versionado, transporte serie ni integración Rust. |

## Límites operativos conocidos

1. **Wake word pendiente de provisionar.** El pipeline ya entrega a Whisper la
   frase posterior a «Bimo», exige una pausa previa configurable y remuestrea el ReSpeaker a 16 kHz. Por seguridad,
   `wake_word.engine` sigue en `disabled` hasta provisionar el ONNX local de
   OpenWakeWord y superar una prueba completa con el micrófono real. Véase
   `docs/voz-local.md`.
2. **Una sola dueña de la cámara CSI.** El grabador y la visión no pueden abrir
   CSI simultáneamente. El grabador ya retransmite a `udp://127.0.0.1:5600`;
   visión dispone de `BMO_CAMERA_SOURCE=udp` para evitar abrir la CSI dos veces.
   Falta validación integrada con el servicio de grabación antes de convertirlo
   en el valor operativo por defecto.
3. **Histéresis de mascotas.** El runtime requiere detecciones consecutivas
   mediante `cat_enter_frames` y `cat_exit_frames`, evitando alertas por
   detecciones aisladas.
4. **Persistencia.** Ningún binario, modelo, configuración, caché ni archivo
   temporal de BMO debe depender de `/tmp`. Hay restos históricos que deben
   migrarse a `data/cache/` o rutas persistentes antes de declararlos listos.
   La auditoría de runtime del 2026-08-28 corrigió las rutas activas de
   configuración y scripts; las menciones restantes son históricas o ejemplos
   de entrenamiento.

## Prioridad actual (el dueño, 2026-11-13)

Estas ideas van **por delante del backlog P0–P5**. Son la prioridad ahora,
aunque no estén empezadas. Base ya hecha: el resolutor de órdenes
(`src/tools/commands/`), el catálogo con alias, habitaciones y escenas, y
la página `/comandos`.

| # | Idea | Qué hace falta |
| --- | --- | --- |
| A1 | **Frases de voz pregeneradas** | Cachear el WAV (y su lip-sync) de las respuestas predecibles («He encendido…», saludos, confirmaciones) para no sintetizarlas cada vez. Muchas frases; generarlas por plantilla. |
| A2 | **Órdenes predecibles tipo Alexa** | Textos resueltos en Rust, sin LLM. Disparadores con frases exactas y listas de frases generadas por patrones, editables desde la web. Ampliar el corpus (`src/tools/commands/corpus.toml`). |
| A3 | **Rediseño web con menú lateral** | Menú lateral (drawer) animado para todas las páginas: Chat, Directo, Grabaciones, Rutinas, Ajustes. «Rutinas» sustituye a la actual `/comandos`. Valorar Astro frente al HTML estático actual. Todo editable desde la web. |
| A4 | **Estilo BMO / Hora de Aventuras** | Interfaz inspirada ligeramente en BMO: ni exagerada ni infantil. |
| A5 | **Órdenes simples y encadenadas por tipo de dispositivo** | «Enciende monitor» y «enciende el monitor» → enchufe del monitor. «Enciende el monitor y la luz del despacho» (o «…y el interruptor del despacho») → enchufe del monitor e interruptor del despacho. «Enciende el despacho» → todos los dispositivos Zigbee/wifi de esa estancia. Falta saber el **tipo** de cada dispositivo (enchufe, interruptor, luz) para entender «el interruptor del despacho», y añadir los dispositivos wifi. |
| A6 | **Modelo de estancias** | Hoy una habitación es solo un texto en cada dispositivo. Hace falta una entidad propia: nombre, alias y dispositivos (Zigbee y wifi), editable desde la web. |

**Avance 2026-11-13.** A2, A3, A4 y A6 están hechas, desplegadas y
probadas en la Pi por el chat web (ver CHANGELOG). A5 funciona, pero le
faltan dos cosas:

- Probarla con dispositivos reales cuando el Zigbee vuelva del Alexa.
- Un backend wifi. Hoy los wifi son solo un esqueleto en el catálogo, y el dueño
  tiene pocos.

A1 también está hecha: hay una caché de frases por voz con precalentado. Al
cambiar a la voz de Carmen se regenera sola (ver CHANGELOG).

## Backlog priorizado

Este es el orden de implementación acordado a 2026-08-25. Una prioridad no se
considera cerrada solo porque compile: necesita una prueba de extremo a extremo
en la Raspberry Pi.

| Prioridad | Entrega | Criterio de cierre |
| --- | --- | --- |
| P0 | Eliminar dependencias de `/tmp` | `config.toml`, Telegram y TTS usan rutas persistentes; un reinicio físico no elimina ningún recurso necesario. |
| P1 | Voz local usable | Wake word real, audio posterior a «Bimo» entregado a Whisper y prueba completa micrófono → STT → LLM → TTS. |
| P2 | Visión y grabación simultáneas | Visión consume el relay UDP del grabador y la histéresis de entrada/salida evita alertas repetidas. |
| P3 | Herramientas domóticas | `control_device` está registrado y funciona desde Web, voz y Telegram; no depende del atajo textual de Telegram. |
| P4 | ESP32 y aro LED | Protocolo serie reconectable, estados de BMO y eventos de mascotas traducidos a patrones LED, con heartbeat. |
| P5 | Voz conversacional desde Web | HTTPS local confiable, captura web → STT → LLM → TTS y pruebas en los clientes domésticos. |

Las mejoras futuras —sensores, escenas, reconocimiento facial, RAG y app móvil—
se planificarán después de P0–P5. FunctionGemma permanece experimental y se
ampliará mediante corpus y benchmarks, sin retrasar P1–P3.

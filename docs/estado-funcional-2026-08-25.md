# Estado funcional de BMO — 2026-08-25

Este documento es la referencia de estado para el repositorio. `TODO.md`
contiene el trabajo pendiente y `CHANGELOG.md` conserva el histórico.

## Resumen

| Área | Estado | Alcance comprobado en el código |
| --- | --- | --- |
| Build | Verde | `cargo check --all-targets --release` y `cargo test` pasan con 168 tests usando `llama,hailo-vision,hailo-llm`. |
| LLM | Experimental en Hailo; CPU disponible | Hailo FC-v1 es rápido para herramientas pero no para chitchat. Cada mensaje externo es ahora una conversación independiente. |
| Herramientas | Parcial | Solo `get_time` está registrado. FunctionGemma Q8_0 es un router opcional y probado para consultas de fecha/hora en español. |
| Audio local | Parcial | Captura mono/remuestreada a 16 kHz, VAD local, confirmación XVF3800 USB opcional, pausa previa a wake word, post-wake a Whisper y worker OpenWakeWord local. Falta entrenar/provisionar el ONNX y la prueba física. |
| TTS | Operativo | Cliente Rust y sidecar Piper con `es_AR-daniela-high`; no es una clonación de la voz de BMO. |
| Telegram | Operativo con dependencias externas | Mensajes de texto, voz con Whisper, respuesta de texto/voz y órdenes directas Zigbee. Depende de token, red y sidecar TTS. |
| Domótica | Parcial | Zigbee2MQTT/MQTT local integrado. eWeLink es un fallback histórico y no debe considerarse fiable. |
| Visión | Parcial | Detecta únicamente la clase COCO `cat`, genera eventos, foto Telegram, MJPEG y catálogo. No identifica mascotas, personas ni caras. |
| Directo y archivo | Operativo por script | `bmo_camera_recorder.sh` genera HLS y MP4 horarios con retención. |
| Web | Parcial | Chat WebSocket, cara, directo y revisión. El botón de micrófono de `/live` reproduce un walkie-talkie; no inicia una conversación STT/LLM. |
| ESP32 / aro LED | Planificado | Dispositivo detectado, sin firmware versionado, transporte serie ni integración Rust. |

## Límites operativos conocidos

1. **Wake word pendiente de provisionar.** El pipeline ya entrega a Whisper la
   frase posterior a «Bimo», exige una pausa previa configurable y remuestrea el ReSpeaker a 16 kHz. Por seguridad,
   `wake_word.engine` sigue en `disabled` hasta provisionar el ONNX local de
   OpenWakeWord y superar una prueba completa con el micrófono real. Véase
   `docs/voz-local.md`.
2. **Una sola dueña de la cámara CSI.** El grabador y la visión no pueden abrir
   CSI simultáneamente. El grabador ya retransmite a `udp://127.0.0.1:5600`;
   visión debe consumir esa fuente con `BMO_CAMERA_SOURCE=udp` cuando el
   grabador esté activo. El perfil `data/config.functiongemma-test.toml`
   desactiva visión deliberadamente durante las pruebas de LLM.
3. **Histéresis de mascotas pendiente.** La configuración declara
   `cat_enter_frames` y `cat_exit_frames`, pero el runtime cambia presencia por
   un solo frame. Hay que aplicarla antes de confiar en alertas anti-spam.
4. **Persistencia.** Ningún binario, modelo, configuración, caché ni archivo
   temporal de BMO debe depender de `/tmp`. Hay restos históricos que deben
   migrarse a `data/cache/` o rutas persistentes antes de declararlos listos.
   La auditoría de runtime del 2026-08-28 corrigió las rutas activas de
   configuración y scripts; las menciones restantes son históricas o ejemplos
   de entrenamiento.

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

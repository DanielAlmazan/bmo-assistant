# Estado funcional de BMO — 2026-08-25

Este documento es la referencia de estado para el repositorio. `TODO.md`
contiene el trabajo pendiente y `CHANGELOG.md` conserva el histórico.

## Resumen

| Área | Estado | Alcance comprobado en el código |
| --- | --- | --- |
| Build | Verde | `cargo check --all-targets --release` y `cargo test` pasan con 165 tests usando `llama,hailo-vision,hailo-llm`. |
| LLM | Experimental en Hailo; CPU disponible | Hailo FC-v1 es rápido para herramientas pero no para chitchat. Cada mensaje externo es ahora una conversación independiente. |
| Herramientas | Parcial | Solo `get_time` está registrado. FunctionGemma Q8_0 es un router opcional y probado para consultas de fecha/hora en español. |
| Audio local | Parcial | Captura, VAD y Whisper existen; no hay un detector de wake word real habilitado fuera del modo de prueba. |
| TTS | Operativo | Cliente Rust y sidecar Piper con `es_AR-daniela-high`; no es una clonación de la voz de BMO. |
| Telegram | Operativo con dependencias externas | Mensajes de texto, voz con Whisper, respuesta de texto/voz y órdenes directas Zigbee. Depende de token, red y sidecar TTS. |
| Domótica | Parcial | Zigbee2MQTT/MQTT local integrado. eWeLink es un fallback histórico y no debe considerarse fiable. |
| Visión | Parcial | Detecta únicamente la clase COCO `cat`, genera eventos, foto Telegram, MJPEG y catálogo. No identifica mascotas, personas ni caras. |
| Directo y archivo | Operativo por script | `bmo_camera_recorder.sh` genera HLS y MP4 horarios con retención. |
| Web | Parcial | Chat WebSocket, cara, directo y revisión. El botón de micrófono de `/live` reproduce un walkie-talkie; no inicia una conversación STT/LLM. |
| ESP32 / aro LED | Planificado | Dispositivo detectado, sin firmware versionado, transporte serie ni integración Rust. |

## Límites operativos conocidos

1. **Wake word y frase posterior.** El arranque normal usa `NoopEngine`.
   Además, el pipeline entrega el pre-roll al detectar la palabra de activación
   y no entrega todavía la frase posterior acumulada a Whisper. La voz local
   no debe anunciarse como funcional hasta resolver ambos puntos.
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

## Prioridad recomendada

1. Corregir captura post-wake y activar un `WakeWordEngine` real, con pruebas
   de micrófono y falsos positivos.
2. Unificar grabación y visión a través del relay UDP, y aplicar la histéresis
   configurada a eventos de gato.
3. Convertir control domótico, cámara/grabaciones y eventos de mascotas en
   herramientas registradas, no solo en atajos de Telegram.
4. Implementar el protocolo serie del ESP32 para VAD/DoA y aro LED.
5. Hacer HTTPS local antes de convertir el micrófono web en entrada de voz.

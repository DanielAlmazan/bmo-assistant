# Continuación de sesión — cara con lip-sync, NPU compartida y voz en el móvil

Sesión del 2026-11-11 al 2026-11-13, en la rama `feature/filtro-falsos-positivos`
(sin subir). El detalle de cada cambio está en `CHANGELOG.md`.

## Qué funciona ahora (verificado en la Pi)

- **Cara de BMO** (`web/face.js`): un único SVG paramétrico. La cara de
  «pensando» ya no saca la lengua. La boca se sincroniza con 12 visemas del
  español y la envolvente real del audio de Piper (`src/lipsync.rs`).
- **NPU compartida**: la visión y el LLM Hailo usan el grupo VDevice
  `SHARED` con ROUND_ROBIN. Antes, el LLM fallaba con
  `HAILO_OUT_OF_PHYSICAL_DEVICES` si la detección de gatos estaba activa.
- **Latencia del chat** (hecho en una sesión paralela):
  - Intenciones deterministas: saludos y hora en menos de 1,5 s.
  - Voz `es_MX-ald-medium`, unas 6 veces más rápida, con Piper persistente.
  - Habla por frases mientras Hailo genera.
  - Precalentamiento al arrancar: el primer audio de la charla libre llega en
    1,8–3,7 s.
- **Voz del chat web en el dispositivo que escribe**: el servidor envía el
  WAV de cada frase por el WebSocket y el navegador lo reproduce con un
  `<audio>` que se desbloquea al pulsar Enviar. `?audio=bmo` mantiene el HDMI
  de la Pi. Probado en un móvil: el log muestra `output=Client` y `played=1`.

- **Órdenes sin LLM** (`src/tools/commands/`): el resolutor divide la frase
  en cláusulas y ejecuta herramientas en orden, todo o nada.
  - Herramientas: dispositivos, estado, ajustes de BMO, tiempo de Alicante y
    hora.
  - Alias, habitaciones y escenas se editan en `/comandos`, que también deja
    probar una frase.
  - Probado en la Pi: las órdenes llegan a MQTT, el tiempo responde en 0,06 s
    desde la caché y la hora y el tiempo se encadenan.

## Despliegue

- El binario se compila en `arch` dentro de Podman (receta en `CLAUDE.md`,
  «Cross-build recipe»). Se copia a `target/release/bmo-ai` y solo se
  reinicia `bmo-ai.service`.
- Copias anteriores, por si hay que volver atrás:
  - Binario: `target/release/bmo-ai.prev-2026-11-11` y `.prev-2026-11-13`.
  - Bridge: `tools/hailo-bmo-bridge/build/hailo_bmo_bridge.prev-2026-11-11` y
    `.prev-2026-11-12`, ignoradas por git.
- Para diagnosticar el audio en el móvil, busca en `data/logs/bmo-ai.log`
  las líneas `web chat message output=…` y
  `web client played the reply` / `could not play the reply audio`.

## Pendiente

**Prioridad del dueño** (ideas A1–A6 en `docs/estado-funcional-2026-08-25.md`):
frases pregeneradas, órdenes tipo Alexa, rediseño web con menú lateral y
estilo BMO, tipos de dispositivo y modelo de estancias.

**Zigbee**: en pausa a propósito. Los dispositivos están vinculados a Alexa y
el dongle está desenchufado; `bmo-zigbee2mqtt` está parado y deshabilitado. No
hay que diagnosticarlo: la prueba con luces reales espera a que el dueño los
vuelva a vincular.

**Otros:**


- Probar el audio del chat en la otra plataforma móvil (iOS o Android).
- Medir la latencia en Telegram y en la voz local; solo el chat web habla
  por frases.
- Voz local: la wake word sigue en `disabled` porque falta el modelo ONNX
  (P1).
- Borrar la cara antigua sin uso (`web/app.js`, `web/faces/Rosto-*.svg`).
- Chromium headless en la Pi no carga páginas http desde el 2026-11-13, y
  así no hay pruebas automáticas del navegador.
- Notas de investigación nuevas, sin implementar:
  `docs/reflexion-arduino-nano-33-ble-sense-rev2.md` y
  `docs/reflexion-camara-yi-home-rtsp.md`.

# Reflexión: ¿para qué usar un Arduino Nano 33 BLE Sense Rev2 en BMO?

Fecha: 2026-11-11. Es una reflexión, no un plan: no hay nada comprometido ni implementado.

## Contexto

El Nano 33 BLE Sense Rev2 se compró (43 €) para las prácticas del máster, con la idea
inicial de revenderlo al terminar. Esta nota recoge si merece la pena aprovecharlo en el proyecto.

## Hardware que ya forma parte del proyecto

No existe un inventario único; esta tabla se reconstruyó de `TODO.md` y
`docs/estado-funcional-2026-08-25.md`, que son más fiables que `AGENTS.md`.

| Componente | Detalle |
|---|---|
| Raspberry Pi 5, 8 GB | aarch64, Bluetooth integrado |
| AI HAT+2 | Hailo-10H: visión (YOLOv8s para gatos) y LLM experimental |
| ReSpeaker XVF3800 4-Mic Array | audio USB (`2886:001a`), VAD por USB |
| XIAO ESP32-S3 (en el ReSpeaker) | `/dev/ttyACM0`, sin firmware versionado; aro LED planificado (Fase 14) |
| Cámara CSI OV5647 | solo la abre `bmo-camera.service` |
| Sonoff Dongle-E (Z-Stack) | coordinador Zigbee real, vía Zigbee2MQTT |
| Sonoff ZBMINIL2 | "luz pasillo", emparejado |
| Sonoff ZB Bridge-U | opcional, sin vincular |

Incoherencias detectadas:
- `AGENTS.md` describe un ReSpeaker V3.0 con UART y el Bridge-U como backend. La realidad
  es el XVF3800 con ESP32-S3 por USB CDC y el Dongle-E.
- No hay documentación clara de pantalla ni altavoces (`AGENTS.md` menciona "HDMI / 3.5 mm"
  sin confirmarlo).
- No hay ningún sensor ambiental. El TODO tiene pendiente "Lectura de sensores
  (temperatura, humedad, movimiento, puertas)".

## Qué aporta el Nano 33 BLE Sense Rev2

nRF52840 (Cortex-M4F a 64 MHz, 256 KB de RAM), BLE 5, **sin WiFi**. Sensores:
IMU de 9 ejes (BMI270 + BMM150), temperatura y humedad (HS3003), presión (LPS22HB),
gestos/proximidad/luz/color (APDS-9960) y micrófono digital (MP34DT06JT).

## Ideas, de más a menos útil

1. **Nodo de sensores por BLE hacia la Pi.** Cubre el hueco del TODO y encaja con el
   objetivo de latencia: una consulta como "¿qué temperatura hay?" se resolvería con un
   comando determinista, sin pasar por el LLM.
   - La temperatura de la placa se ve afectada por el calor del propio microcontrolador:
     hay que alejarla o calibrarla.
   - Un sensor Zigbee suelto (unos 10 €) haría lo mismo sin código nuevo, porque ya existe
     Zigbee2MQTT. El Nano solo compensa si interesa programarlo.
2. **Gestos con el APDS-9960** como control físico silencioso de BMO (por ejemplo, agitar
   la mano para cortar la respuesta de voz o silenciar una alerta). Determinista y de
   latencia casi nula; complementa un wake word que hoy está deshabilitado.
3. **Sensor de visitas de los gatos con el IMU**, pegado al comedero, al arenero o a la
   gatera. Detectaría vibración o movimiento y lo cruzaría con la detección de la cámara
   para alertas por Telegram o registro de eventos. Es la idea más original y la más
   especulativa: habría que probar si la señal es fiable. Como collar no es viable por
   tamaño y batería.
4. **Wake word "Bimo" con TinyML** (Edge Impulse). Útil para aprender, y probablemente
   la asignatura toque algo parecido. Como producto no mejora lo existente: el micro del
   Nano es peor que el del XVF3800 y el TODO ya planea el wake word en el ESP32-S3
   (Fase 14). Tratarlo como experimento.

## Valoración

Empezar por 1 y 2 juntas, como un "módulo de sensores de BMO", y dejar la 3 como
experimento. Nada de esto modifica la placa, así que sigue siendo revendible.

## Decisiones pendientes (si se sigue adelante)

- Ubicación del firmware: haría falta un directorio propio (por ejemplo `firmware/nano33/`).
  `firmware/` es un proyecto separado y no se toca sin indicación expresa.
- Lado Pi: leer BLE desde Rust (crates como `btleplug` o `bluer`) y definir el formato
  de los datos.
- Según las reglas del proyecto, la función solo cuenta como terminada tras una prueba
  de extremo a extremo en la Pi.

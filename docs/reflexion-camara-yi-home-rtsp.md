# Reflexión: usar una cámara YI Home 1080p con BMO

Fecha: 2026-11-13. Estado: **implementada el 2026-11-18** como segunda cámara junto a la CSI (ver «Implementación» al final). Lo de abajo es la investigación original.

## Contexto

Se quiere aprovechar una cámara YI/Kami que ya está en casa como segunda fuente de vídeo (o sustituta de la CSI) para la monitorización de gatos.

Identificación de la cámara (por fotos y app YI Home):

- Modelo: **YI Home Camera 1080p** (carcasa blanca ovalada, LEDs infrarrojos).
- Prefijo del número de serie: **BFUS**.
- Firmware instalado: **12.2.0.6_202607201743** (la app indica "es la última versión").
- Ajustes visibles en la app: rotación 180°, micrófono, IR nocturno, modo de llamada. No hay ninguna opción de RTSP, ONVIF ni acceso LAN.

## Conclusión corta

Con el firmware oficial **no se puede** usar con BMO: solo habla con la app y la nube de YI. Para obtener RTSP hay que cargar un firmware alternativo de la comunidad (yi-hack) o cambiar de cámara.

## Cómo encajaría en BMO

Todo el sistema asume la cámara CSI:

- `bmo-camera.service` (`scripts/bmo_camera_recorder.sh`) es el único que abre la CSI. Produce HLS (`data/live/`), MP4 por horas (`data/recordings/`, 72 h) y un relay UDP MPEG-TS en `127.0.0.1:5600`.
- La visión (`src/vision/runtime.rs`) y las alertas de Telegram leen ese relay (`BMO_CAMERA_SOURCE=udp`). `pipeline_description` solo conoce las fuentes `udp`, `v4l2` y `csi`; no hay `rtsp`.

Opciones de integración una vez exista una URL RTSP:

1. **Variante del recorder con ffmpeg** (recomendada): lee `rtsp://...` y sigue produciendo las mismas salidas (HLS, MP4 y UDP al puerto 5600). `/live`, `/review`, detección y alertas funcionarían sin tocar el código Rust.
2. **Nueva fuente `rtsp` en `pipeline_description`** (`rtspsrc ! rtph264depay ! ...`): más simple, pero solo serviría a la detección, sin directo ni grabaciones.

Puntos abiertos:

- Audio: el recorder actual mezcla el ReSpeaker con el vídeo. Con la YI habría que elegir audio de la cámara, del ReSpeaker o ninguno.
- Latencia: RTSP por Wi-Fi añadirá retraso respecto a la CSI; las alertas de gato llegarían algo más tarde.
- Decidir si la YI sustituye a la CSI o conviven (convivir obliga a tocar bastante más).
- Posible ventaja: la YI tiene LEDs IR; la CSI OV5647 con filtro IR ve mal de noche.

## Vía yi-hack (firmware alternativo)

Proyectos de roleoroleo que añaden RTSP, cargados desde una microSD:

- [yi-hack-Allwinner](https://github.com/roleoroleo/yi-hack-Allwinner): lista la "Yi 1080p Home BFUS" con firmware 8.2.0 y 12.2.0 (prefijo de archivo `y20ga`).
- [yi-hack-Allwinner-v2](https://github.com/home409ca/yi-hack-Allwinner-v2): lista BFUS/IFUS/RFUS con firmware 9.0.19 y 12.1.19 (prefijo `y21ga`).
- [Notas 0.2.6 de Allwinner-v2](https://newreleases.io/project/github/roleoroleo/yi-hack-Allwinner-v2/release/0.2.6): añaden soporte de firmware 12.x.
- [yi-hack-MStar](https://github.com/roleoroleo/yi-hack-MStar) menciona RTSP, pero es para otro chipset; no aplica.

Riesgos y cosas sin confirmar:

- El firmware de la cámara (julio de 2026) es más nuevo que las tablas consultadas; no está confirmado que el hack funcione con esta versión. Hay que leer la sección "Supported cameras" del README actual antes de nada.
- No se ha confirmado el soporte RTSP concreto del build Allwinner-v2.
- El README advierte de no usar archivos de otro modelo ni renombrarlos para forzar la carga.
- Algunas opciones del hack pueden dejar la app oficial de YI sin funcionar.
- Las tablas de los README difieren entre espejos; usar el repositorio original.

## Alternativa: cámara con RTSP de fábrica

Una cámara con RTSP activable en la app (p. ej. TP-Link Tapo C100/C200, unos 20-30 €) evita el hack. El trabajo en BMO sería el mismo: la variante del recorder.

## Prueba cuando haya URL RTSP

Desde la Pi, sustituyendo los datos por los reales:

```bash
ffprobe -rtsp_transport tcp rtsp://USUARIO:CLAVE@IP_CAMARA:554/ch0_0.h264
```

La ruta exacta depende del firmware; `ch0_0.h264` es la habitual de yi-hack para el stream de alta calidad.

## Siguientes pasos

1. Decidir: probar yi-hack en la YI o comprar una cámara con RTSP.
2. Si yi-hack: verificar en el README actual que BFUS + 12.2.0.6 está soportado y seguir sus pasos de instalación.
3. Con una URL RTSP funcionando, escribir la variante del recorder y probarla de extremo a extremo en la Pi (según CLAUDE.md, no cuenta como hecho hasta entonces).

## Implementación (2026-11-18)

La cámara se flasheó el 2026-11-17 con **yi-hack-Allwinner 0.4.1** (`y20ga_0.4.1.tgz`), así que el hack sí funciona con BFUS + 12.2.0.6. RTSP sin credenciales; alta `ch0_0.h264` = H.264 1920×1080 a 20 fps + AAC, keyframe cada ~2 s. La baja (`ch0_1.h264`) está desactivada en el panel de yi-hack (404). La IP está reservada por DHCP y solo vive fuera del repo.

Se eligió la **opción 1** (variante del recorder) y que **convivan** las dos cámaras:

- `scripts/bmo_camera_recorder_rtsp.sh` + `bmo-camera-yi.service` (`scripts/install-units.sh --with camera-yi`): un ffmpeg copia el H.264 sin recodificar a `data/live_yi/` (HLS), `data/recordings_yi/` (MP4 por horas, 72 h) y el relay UDP `127.0.0.1:5601`. El audio es el AAC de la cámara (`BMO_CAMERA_AUDIO_MODE=rtsp`, copiado).
- `bmo-ai` (`src/cameras.rs`): con `BMO_CAMERA2_ENABLED=1` la Yi aparece en `/live` y `/review` (selector de cámara), en `/api/cameras/cam2/...` y, si `BMO_CAMERA2_VISION` no está apagado, con su propio detector de gatos. Cada cámara tiene su catálogo de eventos (`data/recordings_yi/cat-events.json` para la Yi) y las alertas de Telegram dicen en qué cámara se vio el gato.
- La cara de la Pi (deslizar a la izquierda) lista todas las cámaras con botones abajo; tocar uno cambia de cámara. Caben más cámaras: `BMO_CAMERA3_ENABLED=1`, etc. (cada una con su propio recorder; puertos y carpetas por defecto en `src/cameras.rs`).
- Proporción: el detector necesita 640×640, y antes ese mismo cuadrado iba al MJPEG y a las fotos de alerta, que salían aplastadas (4:3 o 16:9 metidos en un cuadrado). Ahora el pipeline se divide: 640×640 para el detector y 640 de ancho con la proporción real (640×480 la CSI, 640×360 la Yi) para la vista y las fotos.
- Coste: decodificar la Yi a 2 fps de análisis cuesta ~23 % de un núcleo (medido con `gst-launch`, 15 s).
- Pendiente: medir si el cooldown de alertas compartido entre cámaras es lo que se quiere (hoy, un gato que pasa de una cámara a otra solo avisa una vez por periodo de cooldown).

# Reflexión: usar una cámara YI Home 1080p con BMO

Fecha: 2026-11-13. Estado: **solo investigación, nada implementado**.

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

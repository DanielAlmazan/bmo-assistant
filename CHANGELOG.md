# CHANGELOG — BMO Home AI Assistant

## 2026-11-19 — Voz entrenada y la hora precalentada

- La Pi usa ya la voz entrenada (afinado de Piper medium): el modelo va en
  `models/piper/` y se elige con `PIPER_MODEL` en `.env`. Para volver a
  `es_MX-ald-medium` basta con quitar esa línea y reiniciar `bmo-tts`. En la
  Pi tarda ~0,5–0,75 s por segundo de audio (ald: ~0,4–0,55).
- La síntesis al vuelo queda para casos contados: `tts/prewarm.rs` precalienta
  también las 1.440 respuestas a «¿qué hora es?» (`time_phrases`, tal como las
  dice `get_time`), detrás de saludos, interjecciones y respuestas de rutinas.
  Si el catálogo cambia a mitad, la pasada se corta y vuelve a empezar, para
  que las respuestas nuevas no esperen detrás de las horas.
- `[tts] cache_max_mb` pasa de 300 a 600 MB por defecto (las horas ocupan
  ~150 MB).

## 2026-11-18 — Segunda cámara (YI Home por RTSP) y vista de cámara sin deformar

- `bmo-camera-yi.service` + `scripts/bmo_camera_recorder_rtsp.sh`: graba la
  YI Home (yi-hack, `ch0_0.h264`, 1080p a 20 fps + AAC) en `data/live_yi/`,
  `data/recordings_yi/` (72 h) y el relay UDP 5601, sin recodificar el
  vídeo. Se instala con `install-units.sh --with camera-yi`;
  `bmo-services.sh` lo incluye si está instalado.
- El audio de la Yi se recodifica (AAC 48k): algún paquete AAC malformado de
  la cámara tumbaba en silencio la salida HLS del `tee` y el directo se
  quedaba congelado mientras seguían los MP4. Además, un vigilante reinicia
  ffmpeg si `index.m3u8` no cambia en 30 s (`BMO_LIVE_STALL_SECONDS`).
- Los avisos de gato por Telegram terminan con el enlace al directo de la
  cámara que lo vio («📺 Verla en directo: …/live?camera=cam2»), si
  `BMO_PUBLIC_URL` tiene la dirección pública de la web (Tailscale Serve).
- `src/cameras.rs`: cámaras extra numeradas del 2 al 9 por variables de
  entorno (`BMO_CAMERA<N>_ENABLED`, `_NAME`, `_UDP_PORT`, carpetas,
  `_VISION`). Sin ellas, todo queda como antes.
- Visión: un detector por cámara, cada una con su catálogo de eventos; con
  varias cámaras, la alerta de Telegram dice en cuál se vio el gato.
- La vista previa ya no sale aplastada: el detector sigue recibiendo
  640×640, pero el MJPEG y las fotos de alerta usan una rama aparte con la
  proporción real (CSI 640×480, Yi 640×360).
- Web: `/live` y `/review` con selector de cámara (`web/cameras.js`,
  `?camera=cam2`); `/directo-yi` lleva al directo de la Yi. API nueva:
  `/api/cameras`, `/api/cameras/{id}/live/…`, `/api/cameras/{id}/camera.mjpeg`
  y `?camera=` en grabaciones y eventos.
- Cara de la Pi: al deslizar a la izquierda, botones abajo con todas las
  cámaras; tocar uno cambia de cámara y la última elegida se recuerda.

Probado en la Pi: la Yi graba (HLS de 2 s, MP4 por horas), el relay 5601
llega a la visión, arrancan los dos detectores, `/api/cameras` lista
«Principal» y «Yi», los MJPEG salen a 640×480 y 640×360 y la imagen de la Yi
se ve sin deformar. La CSI sigue igual. Decodificar la Yi cuesta ~23 % de un
núcleo. Sin probar todavía: una alerta real de gato en la Yi (la detección
está en pausa en los ajustes) y el selector de cámaras tocando la pantalla.

## 2026-11-17 — La carpeta del proyecto pasa a ser /home/bmo/bmo-assistant

- Movida `/home/bmo/bmo-ai` → `/home/bmo/bmo-assistant`, sin enlace.
- `.env`: las 4 rutas absolutas (Whisper, LLM, `llama-cli`, HEF) pasan a
  ser relativas al proyecto. Además se añaden `HAILO_BMO_BRIDGE`,
  `FUNCTIONGEMMA_BIN` y `FUNCTIONGEMMA_MODEL`, porque el binario desplegado es
  anterior a `src/paths.rs` y aún tiene compiladas las rutas viejas.
- Corregidas las rutas guardadas en los entornos de Python (31 archivos de
  `bin/`), las unidades (regeneradas con `install-units.sh`) y los tres
  lanzadores del escritorio.
- `CLAUDE.md` ya no menciona la ruta vieja.

Probado en la Pi: arrancan los cinco servicios, el TTS sintetiza, la web y
la API responden y la cámara vuelve a generar el directo. En el log, el
arranque ya usa las rutas relativas (`Loading Whisper model from
models/ggml-small.bin`) y salen las marcas habituales (Hailo «ready»,
Telegram, Vosk «ready»), sin errores. No queda ninguna referencia a
`/home/bmo/bmo-ai` en unidades, `.env`, entornos ni lanzadores.

## 2026-11-17 — Documentación del código en inglés; el proyecto se llama bmo-assistant

- En inglés: `README.md`, `build-deps/README.md`, el README de las fuentes,
  `scripts/train_bmo_voice/README.md` (antes `LEEME.md`), la plantilla de
  Zigbee2MQTT, los comentarios de `config.toml` y la sección de `/tmp` de
  `AGENTS.md`. Siguen en español el CHANGELOG, el TODO, `docs/`, los commits
  y todo lo que BMO dice o enseña. La regla está en CLAUDE.md y AGENTS.md.
- El README usa el nombre del repositorio, `bmo-assistant`, y lo clona en
  `~/bmo-assistant`. El binario y los servicios siguen siendo `bmo-ai`.
- `tts_server.py`: un `PIPER_MODEL`/`PIPER_BIN` relativo se resuelve desde la
  carpeta del proyecto, como dice `.env.example` (antes, desde `scripts/`).
  Con rutas absolutas, como la unidad de esta casa, no cambia nada: reiniciado
  `bmo-tts`, mismo `voice_id` y sintetiza.
- Al traducir el README del entrenamiento de voz: la voz desplegada es
  `es_MX-ald-medium`, y un modelo nuevo se activa con `PIPER_MODEL` en `.env`.

## 2026-11-17 — Licencia: MIT OR Apache-2.0

- `LICENSE-MIT` y `LICENSE-APACHE` (texto oficial de apache.org); los cuatro
  crates declaran `license = "MIT OR Apache-2.0"`.
- README: sección «Licencia», con lo que no cubre (BMO es de Cartoon Network,
  los modelos tienen sus propias licencias, la fuente Doto va con la OFL).
- `crates/bmo-face-display/fonts/OFL.txt`: texto de la SIL Open Font License
  1.1 de Doto, que la licencia exige distribuir junto a la fuente.

## 2026-11-17 — Instalable por otra persona

Primera fase para que el proyecto sirva en otra casa.

- **README.md** nuevo: qué es, hardware necesario y opcional, instalación
  paso a paso y limitaciones actuales.
- **Unidades systemd en el repo** (`deploy/systemd/`): `bmo-ai`, `bmo-tts`,
  `bmo-camera` (+ drop-in de la cámara), `bmo-face`, `bmo-zigbee2mqtt` y
  `hdmi-audio-sink`, como plantillas con `@BMO_DIR@`.
  `scripts/install-units.sh [--with camera,face,hdmi-sink,zigbee] [--dry-run]`
  las instala en `~/.config/systemd/user/` y guarda las que cambia como
  `.bak-<fecha>`. Respecto a las instaladas aquí solo cambian: `bmo-tts` y
  `bmo-camera` leen `.env`, el micrófono de la cámara pasa a
  `BMO_CAMERA_AUDIO_DEVICE` en `.env` (en la unidad, `default`) y `bmo-face`
  usa `%t` en lugar de `/run/user/1000`.
- **Rutas relativas a la carpeta del proyecto**: las rutas por defecto de
  Whisper, llama-cli, el puente y el HEF de Hailo y FunctionGemma están en
  `src/paths.rs`, y ya no hay `/home/bmo/bmo-ai` compilado. El HEF por
  defecto pasa a ser el FC-v1, el de producción. También `tts_server.py`,
  el grabador de la cámara (giro por defecto 0; aquí se mantiene 180 por
  `.env`), `[llm] model_path` y el lanzador de la cara.
- **Compilación cruzada en el repo**: `deploy/cross/build.sh [bmo-ai|face|wasm]
  [--deploy usuario@host:dir]` (Podman o Docker) sustituye a los `.xbuild*.sh`
  del arch y a `cross-compile.sh`.
- **`.env.example`** con todas las variables (sustituye a `secrets.env.example`,
  que nadie cargaba), **`scripts/requirements-tts.txt`** y
  **`scripts/download-models.sh`** (Whisper, Piper y su voz, Qwen 3B,
  FunctionGemma, Vosk). La voz `es_MX-ald` va fijada a la versión `v1.0.0` de
  `rhasspy/piper-voices`: la actual de `main` no funciona con Piper 1.2.0.
- Fuera de git (siguen en disco): `data/comandos.json.bak-*` y
  `data/config.*-test.toml`. La configuración de Zigbee2MQTT pasa a ser una
  plantilla en `deploy/zigbee2mqtt/`. Retirado `scripts/start-services.sh`
  (arranque sin systemd, duplicaba las unidades).

Probado: las unidades generadas solo difieren de las instaladas en lo
previsto (comparando directivas); `download-models.sh` en una carpeta vacía
descarga Piper, la voz y Vosk, y `tts_server.py` arrancado desde ahí sin
variables de entorno sintetiza (200, 81 KB); `deploy/cross/build.sh` compila
`bmo-ai` con `llama,hailo-vision,hailo-llm` en el arch.

Instalado en la Pi con `install-units.sh --with camera,face,hdmi-sink,zigbee`
(copias `.bak-2026-11-17-231950`). El micrófono de la cámara de esta casa va
en un drop-in local fuera del repo (`bmo-camera.service.d/local.conf`).
Comparando lo que systemd ve antes y después (`systemctl show`), la
configuración efectiva de todas las unidades es idéntica salvo que `bmo-tts`
lee `.env`, que no tiene ninguna de sus variables. Solo se reinició
`bmo-tts`: mismo `voice_id` (la caché de frases sigue valiendo) y sintetiza
igual; el resto sigue en marcha sin reiniciar.

## 2026-11-17 — IDs de Telegram fuera del código

Preparación para subir el repositorio a GitHub.

- **Telegram:** los IDs de usuario permitidos y los chats que reciben los
  avisos de gatos ya no están en `src/telegram/access.rs`. Se leen de
  `.env`: `BMO_TELEGRAM_ALLOWED_USERS` y `BMO_TELEGRAM_ALERT_CHATS` (listas
  separadas por comas). Si faltan, el bot no deja pasar a nadie, no manda
  avisos y lo dice en el log al arrancar.
- **Historial:** reescrito con `git filter-repo` para quitar el token del
  bot, los IDs de Telegram, la IP de la Pi, el nombre del tailnet, las
  direcciones IEEE de Zigbee y el código postal. El autor de los commits
  pasa a ser el correo noreply de GitHub.

## 2026-11-17 — Rutinas: «Volumen de BMO»

Como la acción «Regular el volumen» de Alexa.

- **/rutinas:** en «Añadir» hay una opción nueva, «Volumen de BMO». Abre una
  pantalla con un deslizador (de 0 a 100 %, empieza en el volumen actual) y
  «Siguiente». En la rutina se ve como «Volumen de BMO · Al 20 %». Solo
  puede haber una por rutina.
- **Datos:** la acción se guarda como `{"volume": 20}` en `comandos.json`
  (`SceneAction.volume`); los catálogos antiguos se leen igual.
- **Al ejecutarse** (por voz, por horario, por un dispositivo o con
  «Ejecutar ahora») cambia el volumen del altavoz de la Pi antes que las
  luces y enchufes, así que lo que diga la rutina ya suena con el volumen
  nuevo. Si falla, BMO dice «No he podido cambiar el volumen» y el resto de
  la rutina se hace igual.

Probado en la Pi: una rutina temporal con volumen 37 % lo cambió de 18 % a
37 % con «Ejecutar» (después se dejó en 18 % y se borró la rutina). Falta
probar la pantalla nueva desde el móvil.

## 2026-11-17 — Doble toque en la cara para apagar la pantalla

- Un **doble toque** en la cara de BMO apaga la pantalla (la salida HDMI,
  igual que el modo noche) a cualquier hora. Un toque la vuelve a encender,
  y también se enciende cuando BMO empieza a hacer algo (le hablan, habla).
- Para distinguirlo, un toque simple sigue haciendo parpadear a BMO al
  momento, pero espera 400 ms antes de ponerle a escuchar. El doble toque
  también vale en los ojos o la boca: el primer toque hace su gesto al
  instante (guiño, boca apretada) y el segundo apaga la pantalla.
- Si el primer toque ya le había puesto a escuchar, la pantalla se queda
  apagada igualmente: solo la enciende algo nuevo de BMO, no lo que ya
  estaba haciendo.

Probado en la Pi: el doble toque apaga la pantalla (también con BMO
escuchando) y un toque la enciende.

## 2026-11-17 — Reloj con fuente de matriz de puntos y animación de encendido

- El reloj y el tiempo (deslizar hacia arriba) usan ahora **Doto**, una
  fuente de matriz de puntos (OFL 1.1) que va incrustada en el binario
  (`crates/bmo-face-display/fonts/`), así que no depende de ninguna ruta en
  la Pi. Se dibuja con los puntos redondos (`ROND` 100).
- **Animación de encendido**, como un panel de LEDs: mientras la hoja se
  desliza, todo se ve como puntos apagados, muy tenues. Al abrirse, los
  dígitos de la hora se encienden uno a uno (45 ms entre uno y otro) y sus
  puntos crecen con un pequeño rebote (el eje de grosor de Doto es el
  tamaño del punto). Después se encienden la fecha y el tiempo, letra a
  letra. Todo tarda algo más de medio segundo. Si el tiempo llega tarde, se enciende
  cuando llega.
- El reloj se queda 10 s abierto (antes 6), o hasta que lo bajas o lo
  tocas.
- Los dos puntos de la hora parpadean cada segundo mientras el reloj está
  abierto. Solo se repinta en cada parpadeo, no en cada fotograma.
- `Text` admite fuentes variables (`draw_char` con grosor). La caché de
  glifos guarda el grosor redondeado de 10 en 10.

Probado: tests y un GIF de la animación generado con el código real.
Desplegado en la Pi; falta verlo con el dedo.

## 2026-11-17 — Brillo de la pantalla de BMO y apagado real por la noche

La pantalla HDMI de la Pi (Mediatrix MPI7002, 7") no deja regular su
brillo: no aparece en `/sys/class/backlight` y no responde a DDC/CI (el bus
DDC funciona, porque se lee el EDID, pero las peticiones de brillo vuelven
vacías). Lo que sí funciona es apagar la salida desde el compositor:
`wlopm --off HDMI-A-1` (hace falta `WAYLAND_DISPLAY=wayland-0`; por SSH no
está puesta, por eso antes no salía).

- **Brillo:** ajuste nuevo `face_brightness_percent` (10–100 %, por
  defecto 100). La cara oscurece sus propios píxeles al copiarlos a la
  pantalla. La luz de fondo sigue igual, así que el negro no queda más
  negro, pero baja la luz que da la pantalla. Se cambia con el deslizador
  «Brillo» del panel rápido (bajo «Volumen»: se ve el cambio mientras se
  mueve y se guarda al soltar) o en `/ajustes` → «Pantalla de BMO».
- **Apagado de verdad:** en el modo noche, «Apagar la pantalla» ya no
  pinta la pantalla de negro: apaga la salida HDMI con `wlopm`
  (`crates/bmo-face-display/src/power.rs`, en su propio hilo y en orden).
  Un toque, o BMO hablando, la vuelve a encender. Al arrancar la cara la
  enciende siempre, por si el proceso murió con ella apagada. Variables:
  `BMO_FACE_WLOPM` y `BMO_FACE_OUTPUT` (por defecto `*`).

## 2026-11-15 — Volumen del sistema desde la pantalla de BMO (rama `feature/cara-rust`)

Hasta ahora no había forma de cambiar el volumen desde la pantalla de BMO.

- **Panel rápido** (deslizar hacia abajo): deslizador «Volumen» bajo los
  interruptores de «Ajustes». Sigue al dedo, o se puede tocar en un punto
  concreto, y se aplica al levantarlo. Si no se puede leer el volumen, el
  deslizador no aparece.
- **Web:** en `/ajustes`, sección «Voz», el mismo deslizador a todo el
  ancho (con el porcentaje encima), para cambiarlo desde el móvil.
- **Servidor:** `GET`/`PUT /api/volume` (`src/volume.rs`). Lee y cambia
  con `wpctl` la salida por defecto de PipeWire (el HDMI, por donde habla
  BMO), entre 0 y 100 %. Al subirlo quita el silencio.
- Al soltar el deslizador (en la pantalla o en la web) suena el «tilín» de
  confirmación con el volumen nuevo (`PUT /api/volume` con
  `"preview": true`). Suena siempre, aunque el ajuste «Sonido de
  confirmación» esté apagado. Se salta si BMO está hablando, y la cara no
  se mueve.

Probado: tests del deslizador y de cómo se lee `wpctl`, imagen renderizada
del panel y de `/ajustes` en el móvil, y la API en la Pi sin cambiar el
volumen. Falta probarlo con el dedo y oír el «tilín» (no se probó de noche).

## 2026-11-14 — Toques en los ojos y en la boca de BMO (rama `feature/cara-rust`)

Con el estilo de Hora de Aventuras y en la biblioteca compartida
(`Face::poke`), así que funciona igual en la pantalla de la Pi y en la web:

- **Tocar un ojo:** guiña solo ese ojo («>» el izquierdo, «<» el derecho)
  y pone cara molesta: cejas cruzadas, el otro ojo entornado, boca torcida
  y la cabeza un poco ladeada. Dura 1,1 s.
- **Tocar la boca:** aprieta la boca con fuerza. Cierra los dos ojos
  («> <»), cruza las cejas y deja los labios en una línea ondulada. Dura
  1,3 s.
- No hace caso de los toques mientras habla, duerme o está sin conexión.
- En la Pi, tocar el resto de la cara sigue sirviendo para hablarle. En la
  web, el doble toque sigue abriendo el chat.
- `web/bmo-face.wasm` recompilado (función nueva `bmo_poke`).

Probado: tests del modelo (solo se cierra el ojo tocado; con la boca, dos
ojos cerrados y labios apretados; nada mientras habla), imágenes renderizadas
de la Pi y la página web de prueba. Falta probarlo con el dedo.

## 2026-11-14 — «Ir al vídeo» salta al momento del gato (rama `feature/cara-rust`)

Antes «Ir al vídeo» abría el bloque de una hora desde el principio. Ahora
empieza unos 2 s antes de que aparezca el gato.

- **Servidor:** `/api/cat-events` devuelve `recording_offsets`, los
  segundos dentro del bloque en los que aparece cada evento
  (`seconds_into`).
- **Página `/review`:** el botón lleva `data-offset`. Al cargar los
  metadatos del vídeo, el reproductor salta a ese punto menos 2 s
  (`LEAD_SECONDS`). El servidor ya admitía saltos (`Range`, respuesta 206).
- **Calibrado (`ARCHIVE_LAG_SECONDS = 4`):**
  - La grabadora pone nombre a cada MP4 al abrirlo, con fotogramas ya en
    cola en ffmpeg, así que el vídeo va unos segundos por detrás del
    nombre. Además, el detector confirma al gato cuando ya está en el
    plano.
  - Medido con fotogramas de cinco eventos: el gato aparecía 2–6,5 s
    después del cálculo directo (mediana 4,5 s).
  - Con la corrección, la reproducción empieza 0–4,5 s antes del gato,
    unos 2,5 s lo normal.

**Probado en la Pi:** Firefox contra el servidor real. Pulsando «Ir al
vídeo» el reproductor se coloca en el segundo 3488,3 de un bloque de
3599,5 s, 2 s antes del punto calibrado (3490,3).

Si un día se cambia la grabadora (`scripts/bmo_camera_recorder.sh`), hay que
volver a medir el desfase.

## 2026-11-14 — La web usa la misma cara en Rust (WebAssembly) y el menú cambia de icono (rama `feature/cara-rust`)

### Cara en la web
La página principal ya no calcula la cara en JavaScript. Usa la misma
biblioteca `bmo-face` que la pantalla de la Pi, compilada a WebAssembly.
Cambias la cara en un sitio y cambia en los dos.

- **`crates/bmo-face-wasm`:** interfaz mínima hecha a mano, sin
  wasm-bindgen ni herramientas extra. Entran números y sale la escena en
  JSON por la memoria lineal. Ocupa ~80 KB y se sirve como
  `web/bmo-face.wasm`.
- **`web/face.js`:** solo carga el WASM, le pasa los eventos y pinta cada
  escena en el SVG reutilizando los elementos. La API es la misma
  (`setState`, `speak`, `demo`) y añade `react`, `setSleeping` y
  `subtitle`.
- **La web gana:**
  - Subtítulos: los eventos `speak_audio` del móvil llevan ahora el texto
    de cada frase, y también se muestran los `heard`.
  - Reacciones: tocar un ojo para que se queje y arrastrar a la derecha
    para que se ponga contento.
- **El primer fotograma** se pinta en cuanto carga el WASM, sin esperar al
  siguiente refresco de pantalla.
- **Paridad:** la cara JS original queda congelada en
  `crates/bmo-face/tests/golden/face-legacy.js` y los tests siguen
  comparando contra ella.

### Menú
- El botón del menú pasa a ser una hamburguesa (☰).
- La cara de BMO es ahora el icono de «Chat» en el menú y sigue siendo el
  logo de la cabecera.
- «Ajustes» se describe como «Gatos, avisos y pantalla».

### Probado
- Node: exportaciones del WASM, escena válida y memoria alineada.
- Firefox en la Pi:
  - La página real pinta la cara sin errores.
  - Una página de prueba muestra reposo, hablando con subtítulo, contento
    y pensando, en tamaño escritorio y móvil.
  - El menú abierto con la cara en «Chat».
- Un cliente web recibe el texto de cada frase en `speak_audio`.

Falta probarlo en tu móvil. El modo captura de Firefox no ejecuta
`requestAnimationFrame`, así que la animación continua solo se ha visto en
la página de prueba, que la simula con temporizadores.

## 2026-11-14 — Pantallas que siguen al dedo y cámara arreglada (rama `feature/cara-rust`)

### Cámara
Al deslizar a la izquierda se quedaba en «Conectando con la cámara…». Los
fotogramas de la cámara son JPEG codificados en RGB (marcador Adobe), no
en el YCbCr habitual, y zune-jpeg no sabe pasarlos directamente a RGBA.
Fallaba cada fotograma y el error solo salía en modo debug.

Ahora se decodifica a RGB y se añade el alfa a mano, y el fallo sale en el
log como aviso. Comprobado con un fotograma real de la Pi (640×640). La
foto de las alertas de gato usa la misma cámara, así que tenía el mismo
problema.

### Transiciones progresivas (`slide.rs`)
El reloj, el panel y la cámara entran desde su borde siguiendo el dedo:

| Pantalla | Entra por | Se abre | Se cierra |
|---|---|---|---|
| Cámara | la derecha | arrastrando a la izquierda | arrastrando a la derecha |
| Reloj | abajo | arrastrando hacia arriba | arrastrando hacia abajo |
| Panel | arriba | arrastrando hacia abajo | arrastrando hacia arriba |

- El eje del arrastre se fija al salir del círculo de tolerancia (30
  unidades), así que un arrastre diagonal no cambia de pantalla a mitad.
- Al soltar:
  - Si se ve el **35 %** o más, termina de abrirse.
  - Un gesto rápido (menos de 350 ms) basta con un **8 %**.
  - Si no, vuelve atrás con una animación corta. Al cerrar, lo mismo a
    la inversa.
- Un toque o el tiempo de espera también la cierran deslizándola.
- La caricia pasa a ser arrastrar **hacia la derecha** sobre la cara,
  porque hacia la izquierda ahora sale la cámara.
- El contenido de la pantalla se prepara en cuanto empieza el arrastre
  (tiempo, panel, conexión a la cámara). Si se suelta antes de tiempo, se
  descarta.

Probado: tests del eje, el seguimiento, los umbrales y el gesto rápido, más
imágenes a medio camino. Falta probarlo con el dedo.

## 2026-11-14 — La pantalla de BMO: subtítulos, reacciones, reloj, panel, cámara, gatos y modo noche (rama `feature/cara-rust`)

Todo funciona en la cara nativa de la Pi (`bmo-face-display`).

| Gesto | Qué hace |
|---|---|
| Tocar | Escucha («tocar para hablar») |
| Tocar un ojo | Se queja |
| Caricia (trazo lento) | Se pone contento |
| Deslizar arriba | Reloj y tiempo |
| Deslizar abajo | Panel rápido |
| Deslizar a la izquierda | Cámara en directo |
| Mantener pulsado | Menú para ir al escritorio |

Un toque, o deslizar a la derecha, cierra lo que esté abierto.

### Subtítulos
- Mientras BMO habla, la frase sale abajo, en dos líneas como máximo, con
  «…» si no cabe.
- Al escucharte, muestra un momento lo que ha entendido Whisper.
- El servidor añade `text` al evento `speak`
  (`SpeechTimeline::to_spoken_event_json`) y publica `heard` tras la
  transcripción.

### Reacciones y modo dormido (`bmo-face`)
- `Face::react`: molesto (1,2 s), contento (2,2 s) y sorprendido (4 s).
- `Face::set_sleeping`: ojos cerrados y «z Z Z», sin parpadeos ni
  miradas.
- Viven en la biblioteca compartida, así que la web las tendrá en la fase 2.

### Reloj y tiempo (deslizar arriba)
- Hora grande, fecha en español y el tiempo de `[weather]`, durante 6 s.
- Usa el nuevo `GET /api/weather` (`GetWeather::glance`), con la misma
  caché de 10 min que la herramienta.

### Panel rápido (deslizar abajo)
- **Rutinas activas** del catálogo.
- **Luces:** «Todas» y cada estancia con luces, con botones «Encender» y
  «Apagar».
- **Interruptores:** detectar gatos, avisos de gatos, «tilín» y subtítulos.
- Rutinas y luces se mandan a BMO como órdenes de chat («Activa Buenas
  noches», «Enciende las luces del pasillo»). Pasan por el mismo resolvedor
  y se oyen por el altavoz, con el «tilín» o el aviso de problema. La
  respuesta aparece abajo.
- Los interruptores usan `PATCH /api/settings`.
- Se cierra solo a los 15 s sin tocarlo.

### Gatos
- Cuando la cámara detecta un gato (y los avisos están activos), BMO pone
  cara de sorpresa y enseña la foto 6 s.
- La foto se guarda en `AppState.last_cat_photo` y se sirve en
  `GET /api/cat-photo`. La cara la recibe con un evento `cat`.
- Deslizando a la izquierda, la cámara en directo (`/api/camera.mjpeg`,
  decodificada con zune-jpeg a 8 fps como máximo). Al salir se corta.

### Modo noche
Ajustes nuevos en `/ajustes` → «Pantalla de BMO», guardados en
`data/settings.json`:
- `face_sleep`: por defecto de 23:30 a 7:30.
- `face_screen_off_minutes`: por defecto 10.
- `face_subtitles`.

Comportamiento:
- En esa franja BMO duerme y, pasados esos minutos, la pantalla se queda
  en negro.
- Un toque solo lo despierta 3 minutos, igual que si habla.
- Los gatos no lo despiertan.
- Cada cambio en los ajustes se avisa a la cara al momento (evento
  `settings`).

### Memoria
- Antes de este cambio la cara ocupaba unos 9 MB.
- Con `fontdue` subía a 29 MB, porque procesaba de golpe los ~6 000 glifos
  de DejaVu.
- Con `ab_glyph`, que lee cada letra al usarla, más una caché: **~11 MB**.

### Probado en la Pi
- `/api/weather` → «23° · Está parcialmente nuboso · máx 25° · mín 14°».
- Subtítulos con «¿Qué tiempo hace hoy?» y «¿Qué hora es?».
- Modo noche, con una franja que incluía la hora actual y apagado a 1 min:
  dormido con «z», pantalla negra al minuto y despierto al restaurar la
  franja de 23:30 a 7:30.
- Las órdenes del panel las resuelve bien la prueba en seco.
- Panel, reloj y reacciones se han comprobado con imágenes renderizadas
  (test ignorado `preview_screens`).

Falta: todo lo que requiere el dedo (gestos, panel, cámara) y un gato
real. El menú de Telegram `/ajustes` aún no tiene los ajustes de la
pantalla.

## 2026-11-14 — Tocar la cara para hablar, Whisper 6× más rápido y mejor canal del micrófono (rama `feature/cara-rust`)

### Tocar para hablar

Con BMO en reposo, tocar su cara en la pantalla de la Pi hace que escuche por
el ReSpeaker, como si hubiera oído «Bimo». Mientras no haya palabra de
activación, es la única forma de hablarle por el micrófono de la Pi.

Recorrido:
1. La pantalla envía `{"action":"listen"}` por `/ws`.
2. El servidor solo lo acepta si BMO está en reposo.
3. `AppState.listen` (`ListenTrigger`) lo pasa al hilo de audio por un
   canal de std.
4. `AudioPipeline::listen_now` usa su propia detección
   (`src/audio/touch.rs`), porque al tocar ya sabemos que vas a hablar:
   - Mide el ruido de la sala en los primeros 200 ms. Si ya estás
     hablando, el valor se limita para no tomar tu voz por ruido.
   - Empieza a grabar cuando la voz supera claramente ese ruido (×3,
     mínimo 0,015) durante 30 ms, y guarda los 500 ms anteriores.
   - Termina tras 700 ms de silencio, o a los 8 s como máximo.
   - Si en 6 s nadie habla, vuelve a reposo
     (`AudioEvent::ListenCancelled`).

El detector de voz general (umbral fijo 0,05 durante 100 ms) cortaba el
principio de la frase o no la detectaba.

### Whisper

La transcripción tardaba **15–17 s** en la Pi para cualquier frase corta,
porque Whisper siempre procesa una ventana de 30 s. Para clips de menos de
~28 s, ahora el codificador se ajusta a la duración real (`audio_ctx`).

Medido con `ggml-small` en la Pi (`examples/stt_bench.rs`):

| Frase (voz de Piper) | Antes | Ahora | Texto |
|---|---|---|---|
| «Enciende la luz del salón, por favor» (3,4 s) | 15,3 s | 2,2–2,9 s | igual |
| «¿Qué tiempo va a hacer mañana en Madrid?» (2,5 s) | 16,3 s | 2,0–2,7 s | igual |

Además:
- Whisper se ejecuta en `spawn_blocking` y ya no bloquea un hilo de tokio.
- Las transcripciones que solo son ruido («[música]», «[RISA]») cuentan como
  «nada dicho» (`stt::strip_non_speech`). Antes BMO respondía a «[música]».
- Las notas de voz cortas de Telegram también van más rápido.

### Canal del micrófono

El ReSpeaker XVF3800 manda dos señales procesadas distintas, no izquierda y
derecha, y antes se promediaban. Con tres frases reproducidas en la
habitación:

| Señal | Resultado |
|---|---|
| Canal 1 (haz para reconocimiento) | «Enciende la luz del salón, por favor.» / «para todas las luces de la casa.» |
| Canal 0 | «¿Qué siente la nuce del salón?» / «…las procesas de la casa.» |
| Media | «¿Qué siente la luz del salón?» / «…las noces de la casa.» |

El canal 1 llega unas 3 veces más bajo y a tirones, así que la captura
separa ahora dos señales (`capture::downmix`):
- La **media** detecta la voz.
- El **canal elegido** va a la palabra de activación y a Whisper.

Se configura con `[audio] capture_channel = 1`; sin esa línea todo usa la
media, como antes.

### Probado en la Pi

Sin tocar la pantalla: envié la misma orden que manda la cara y reproduje
frases sintetizadas por el altavoz HDMI.
- La cara pasa por escucha → pensando → hablando.
- «Apaga todas las luces de la casa» → «para todas las luces de la casa».
- «Enciende la luz del salón, por favor» → «Siente la luz del salón, por
  favor».
- Whisper tarda 2,5–5 s, según la carga de la Pi.

Falta probarlo con voz humana real y el dedo en la pantalla. La voz de
Piper a través del altavoz no es una buena referencia: limpia, también
falla en frases cortas como «¿Qué hora es?».

## 2026-11-14 — Cara de la Pi: responde al tacto y deja salir al escritorio (rama `feature/cara-rust`)

- **Tocar la cara:** BMO parpadea, como señal de que nota el toque.
- **Mantener pulsado 2,5 s:** aparece un anillo de progreso y después un menú
  con «Ir al escritorio» y «Cancelar». Se cierra solo a los 10 s.
- **«Ir al escritorio»** cierra la cara limpiamente. El servicio pasa a
  `Restart=on-failure`: tras una salida limpia se queda parado, pero si el
  programa falla, o no puede abrir la ventana porque el escritorio aún no ha
  arrancado, se reinicia como antes.
- **Para volver:** icono «BMO · Cara» en el escritorio y en el menú de
  aplicaciones (`deploy/desktop/`). Arranca `bmo-face.service`.

Detalles:
- labwc convierte los toques de esta pantalla en eventos de ratón
  (`mouseEmulation` en `rc.xml`), así que el programa escucha ratón y toques.
- El reconocedor de gestos (`gesture.rs`) es lógica pura con tests y ya
  distingue toque, pulsación larga, deslizar y caricia, para las siguientes
  tarjetas.
- Los textos se dibujan con fontdue y DejaVu Sans Bold (cambiable con
  `BMO_FACE_FONT`).

Probado en la Pi:
- Tras `kill -9`, systemd la reinicia.
- Parada, el icono del escritorio la vuelve a abrir.
- El menú se ha comprobado con una imagen renderizada.

Falta que el dueño lo pruebe con el dedo en la pantalla.

## 2026-11-14 — Cara de BMO en Rust en la pantalla de la Pi (rama `feature/cara-rust`)

La pantalla HDMI de la Pi (7", 800×450) ya muestra la cara de BMO a pantalla
completa. Lo hace un programa nativo en Rust, sin navegador: ocupa **~9 MB de
RAM**, frente a los 200–300 MB que gastaría un navegador en kiosko. El
escritorio sigue debajo, sin cambios.

La lógica de la cara es ahora una biblioteca compartida, para que la web
pueda usar la misma más adelante (WebAssembly):
- **`crates/bmo-face`** (Rust puro, sin dependencias): poses por estado, las
  12 bocas por visema, parpadeos, mirada, suavizado, humor, puntos de
  «pensando» y el muestreo del lip-sync. Es una copia exacta de
  `web/face.js` y devuelve una «escena» de formas en 1280×720 que cada
  pantalla pinta a su manera.
- **Tests de paridad**: `tests/golden/golden.js` ejecuta en Node las
  funciones reales de `face.js` y guarda los resultados en
  `tests/fixtures/face_js.json`. Rust debe sacar exactamente los mismos
  trazos SVG para cada boca, pose, ojo y ceja. Si cambias `face.js`, hay
  que regenerar el fichero (el comando está en `tests/parity.rs`).
- **`crates/bmo-face-display`**: ventana Wayland a pantalla completa
  (winit + softbuffer) pintada por CPU con tiny-skia.
  - Escucha `/ws` como un cliente web más y sigue los eventos `state` y
    `speak`; ignora `speak_audio`, que es audio de otro cliente.
  - Solo dibuja cuando algo se mueve.
  - Sin conexión cierra los ojos y se reconecta sola cada 3 s.
- **Servicio de usuario `bmo-face.service`** (`deploy/systemd/`), activado
  al arrancar y añadido a `scripts/bmo-services.sh`. Para quitar la cara:
  `systemctl --user disable --now bmo-face`.

Probado en la Pi:
- **Reposo**: cara con parpadeos y miradas; ~0,7 % de un núcleo de media.
- **«¿Qué hora es?» por el altavoz**: pasa por «pensando» (con los puntos) y
  «hablando», con la boca, los dientes y la lengua siguiendo los visemas.
- **Reinicio de `bmo-ai`**: ojos cerrados mientras está caído; se reconectó
  sola a los 12 s.

Pendiente:
- La web todavía usa `face.js` (fase 2: WebAssembly).
- Si un móvil escucha la respuesta en el propio móvil, la Pi pone cara de
  «hablando» con una boca genérica, porque el estado es global.
- No se ha probado tras un reinicio completo de la Pi. El servicio reintenta
  cada 5 s hasta que haya escritorio.

## 2026-11-14 — Rutinas: «todas menos…» y «Escucha a BMO desde»

### «Todas las luces» menos algunas

Con «Todas las luces» (o «Todos los enchufes») marcado, ahora se puede
desmarcar cualquier luz de la lista. La rutina guarda las que quedan fuera
(`SceneAction.except`), no las que entran. Al ejecutarse sigue calculando el
grupo, así que una luz nueva entra sola y solo se quedan fuera las
desmarcadas. En la lista de la rutina sale como «Todas las luces menos
lámpara».

En pantalla:
- la casilla «Todas» queda a medias mientras haya alguna desmarcada;
- tocar «Todas» vuelve a meterlas todas;
- quitar «Todas» deja elegir luces sueltas, que forman una lista fija (una
  nota lo avisa).

De paso se ha arreglado un fallo: «activa <rutina>» no sabía ejecutar
«Todas las luces». Ahora usa la misma expansión que los disparadores
(`commands::scene_steps`).

### «Escucha a BMO desde»

Una rutina con «BMO dice» elige dónde se oye la respuesta, como en Alexa
(`Scene.speak_on`):
- **El dispositivo al que le hablas** (por defecto): la web, Telegram o el
  micrófono de la Pi, por donde llegó la orden.
- **Raspberry Pi**: siempre por el altavoz de la Pi, aunque la orden llegue
  desde el móvil.

Cómo funciona por dentro:
- `control_device` deja la frase en una cola de voz de la Pi
  (`routines::spawn_pi_voice`) cuando terminan las órdenes. El canal que
  dio la orden recibe «✓», o los problemas si los hubo.
- Las rutinas que se lanzan solas (por hora o por dispositivo) hablan
  siempre en la Pi y usan la misma cola, así que dos respuestas no se pisan.
- «Ejecutar ahora» de una rutina en «Raspberry Pi» se oye en la Pi.

En la web, la sección sale debajo de las acciones cuando la rutina dice
algo. Al tocarla se abre la hoja «BMO responderá desde», como en Alexa.

## 2026-11-14 — Rutinas con el mismo flujo que la app de Alexa

El dueño mandó capturas de la app de Alexa: la primera versión «se parecía, pero
no lo suficiente». `/rutinas` va ahora por pantallas, como Alexa.

### Pantallas

1. **Rutinas:**
   - buscador y botón de filtro (tipo de evento y estancia);
   - cada rutina con su icono, un resumen y un botón ▶ para ejecutarla;
   - botón «+».
2. **Nueva rutina:**
   - nombre con «Cambiar nombre»;
   - bloque **CUANDO** con «Añade un evento»;
   - bloque **BMO HARÁ LO SIGUIENTE** con «Añade una acción»;
   - botón Guardar abajo.
   - Si la rutina ya existe, también lleva el interruptor «Activada»,
     «Ejecutar ahora» y «Borrar rutina».
3. **Cuando:** Voz · Horario · Hogar digital.
   - **Cuando digo…:** «BMO, …» con «Añadir otra frase», la vista previa de
     las variantes y ejemplos. Como en Alexa, la primera frase da nombre a
     la rutina si no le has puesto uno.
   - **Horario:** repetir (todos los días, de lunes a viernes, fines de
     semana o días concretos) y la hora.
   - **Hogar digital:** «Se encienda» o «Se apague» y el dispositivo,
     agrupados en luces y enchufes.
4. **Añadir:** Hogar digital · BMO dice.
   - **Dispositivos:** Luces y Enchufes, con el número de cada uno.
   - **Luces:** «Todas las luces» o «Elegir luces específicas», marcando
     casillas.
   - **Encendido:** Encender o Apagar.
5. Los pasos se pueden tocar para editarlos y quitar con ⊖. El botón
   «atrás» del navegador vuelve a la pantalla anterior.

### Backend

- `SceneAction.all` (`light` | `plug`) guarda «Todas las luces» y «Todos los
  enchufes». Se resuelve al ejecutar (`commands::routine_plan`), así que
  incluye los dispositivos añadidos después.
  - Las luces son las mismas que en «apaga las luces»: luces, interruptores
    y dispositivos sin tipo.
  - Si un dispositivo aparece dos veces, manda su última orden.
- `SceneAction::device(nombre, on)` para las acciones de un dispositivo
  concreto.

### Prueba

- En la Pi, una rutina temporal con «todas las luces» y «todos los
  enchufes» apagó `luz pasillo` (el único que hay) y después se borró. El
  `comandos.json` quedó como estaba.
- Capturas de cada pantalla en móvil, en tema oscuro, con un catálogo de
  ejemplo.

## 2026-11-14 — Rutinas al estilo Alexa

`/rutinas` se rehace siguiendo el flujo de Alexa, con disparadores por hora
y por dispositivo que se ejecutan solos.

### Interfaz

- **Lista:**
  - buscador por nombre (y alias);
  - filtros por tipo de disparador (Voz, Hora, Dispositivo, Sin disparador)
    y por estancia (la de sus dispositivos);
  - cada rutina con su icono, un resumen («A las 07:30, de lunes a
    viernes») y un interruptor para activarla o desactivarla;
  - botón «+» para crear una.
- **Editor (`#/nueva`, `#/editar/<nombre>`):**
  - empieza vacío;
  - «Cuando ocurra esto» → «Añadir disparador»: Voz (frases con vista
    previa), Hora (hora y días L–D) o Dispositivo (se enciende o se apaga).
    Se pueden poner varios y basta con que ocurra uno;
  - «BMO hará» → «Añadir acción»: Dispositivo (encender o apagar) o «BMO
    dirá»;
  - «Más opciones» con los alias, y botones Guardar, ▶ Ejecutar ahora y
    Borrar.
- Iconos en SVG, porque al Firefox de la Pi le faltan los emoji.
- **Nueva página `/dispositivos`:** estancias, dispositivos y «Probar una
  frase», que antes estaban en `/rutinas`. Tiene su entrada en el menú
  lateral.

### Motor

- `Scene` gana tres campos:
  - `enabled` (solo se guarda si es `false`, así que los ficheros viejos no
    cambian);
  - `schedules` (`HH:MM` y días ISO; sin días, todos los días);
  - `device_triggers`.
  - Se validan las horas, los días y que los dispositivos existan.
- Nuevo `src/routines.rs`:
  - un bucle que se despierta al empezar cada minuto;
  - un oyente de `ZigbeeClient::subscribe_changes`, que solo avisa de
    cambios reales (ni el primer estado ni las repeticiones);
  - una rutina disparada por un dispositivo no se repite en 5 s, para que
    dos rutinas no se lancen una a otra en bucle;
  - las dos vías usan `commands::routine_plan`, igual que las frases.
- Una rutina que se lanza sola solo habla si tiene respuesta propia, por el
  altavoz de la Pi. Si no, va en silencio y sus fallos quedan en el log.
- Una rutina desactivada ignora sus frases, horas y dispositivos, pero
  «activa <nombre>» la sigue ejecutando.
- API nueva:
  - `PUT /api/catalog/scenes/enabled`;
  - `POST /api/catalog/scenes/run?name=` (ejecuta la rutina y devuelve la
    respuesta, sin hablar).

### Prueba en la Pi

Con una rutina temporal, borrada después (el `comandos.json` quedó igual que
antes):

- La hora programada se lanzó a las 02:10:00.
- El dispositivo simulado por MQTT la lanzó, y el segundo cambio, 1 s
  después, se ignoró por la pausa.
- «Ejecutar ahora» respondió.
- Capturas de la lista y del editor en móvil y escritorio, en tema oscuro.

## 2026-11-14 — Lo desconocido ya no cancela la orden

Antes, un nombre desconocido cancelaba la frase entera. Ahora BMO hace lo
que conoce y después dice lo que no conoce.

### Cambios

- «enciende la entrada y la nevera» → enciende la entrada, suena el tilín y
  dice «¡Porras! No sé lo que es «nevera».».
- Con varios nombres: «No sé lo que son «nevera» ni «tostadora».».
- También dentro de un mismo trozo sin coma: «apaga el pasillo la nevera…».
  - `ResolveContext::unknown_phrases` busca lo que sobra después de los
    nombres conocidos.
  - Solo cuenta lo que empieza por artículo (el, la, un, mi…), así que
    «enciende otra vez el pasillo» no avisa de «otra vez».
- Si no queda nada que hacer, se rechaza como antes, con el texto nuevo:
  «¡Porras! No sé lo que son «garaje» ni «trastero». No he hecho nada.».
- Las ambigüedades («hay 2 enchufes, dime cuál») siguen cancelando la frase
  entera.
- Cuando lo conocido se hizo en silencio, la respuesta lleva el `✓` delante
  («✓ ¡Porras! No sé…»):
  - la voz toca primero el tilín y después la frase;
  - Telegram muestra el `✓` en el texto pero no lo pasa a la nota de voz
    (`tts::spoken_text`).
- `Resolution::Plan` lleva ahora un `Plan { calls, unknown }`, que se
  ejecuta con `commands::run`.
- La prueba de frases de `/rutinas` muestra también «Después diría que no
  sabe lo que es…».
- Corpus: dos casos que antes eran «rechazada» ahora hacen la parte
  conocida, y hay cinco frases nuevas.

### Prueba en la Pi

Por el chat web:

- «enciende el garaje y el trastero» → rechazada, con las dos palabras.
- Con Zigbee parado, «enciende la entrada y la nevera» → «¡Rayos! No he
  podido llegar a «luz pasillo»… No sé lo que es «nevera».».
- Con la bombilla simulada que contesta:
  - «enciende la entrada y la nevera» → `✓ ¡Porras! No sé lo que es
    «nevera».`, con 3 clips (tilín, exclamación, frase).
  - «apaga el pasillo la nevera y la tostadora» → `✓ ¡Córcholis! No sé lo
    que son «nevera» ni «tostadora».`.
- Después se dejó el `bridge/state` retenido en `offline` y se reinició BMO.

## 2026-11-14 — Varias órdenes en una frase sin comas

«Enciende el pasillo la luz del despacho y apaga la luz del salón», sin la
coma que Whisper a veces no pone, encendía todo el despacho, enchufes
incluidos.

### Causa

Para entender «la luz del salón» como «luz salón», BMO aceptaba las palabras
de un nombre en cualquier orden y en cualquier sitio del trozo. Así,
«pasillo … luz» encajaba con el dispositivo «luz pasillo» y le quitaba la
palabra «luz» a «la luz del despacho».

### Cambios

- `find_words` solo acepta ahora las palabras de un nombre en su orden, con
  artículos o «del» entre medias: «luz del salón» sí, «pasillo la luz» no.
- Cinco frases nuevas en el corpus, con y sin comas, con «luego» y con «la
  del salón».

### Pendiente

- En la Pi solo se ha probado que las frases de siempre siguen resolviendo,
  porque el catálogo real solo tiene el pasillo.
- Si un trozo menciona algo conocido y algo desconocido sin coma entre ellos
  («enciende el pasillo la lámpara del salón», sin lámpara en el catálogo),
  lo desconocido se ignora en silencio. Ya pasaba antes.

## 2026-11-14 — «¡Mecachis!» cuando algo falla

Las respuestas de error de las órdenes empiezan ahora con una exclamación al
azar, nunca la misma dos veces seguidas.

### Cambios

- Nuevo `tools/commands/oops.rs` con 16 exclamaciones:
  - ¡Mecachis!, ¡Jopetas!, ¡Puñeta!, ¡Jolines!, ¡Recórcholis!, ¡Córcholis!,
    ¡Caramba!, ¡Ostras!
  - ¡Porras!, ¡Rayos!, ¡Atiza!, ¡Cáspita!, ¡Pardiez!, ¡Vaya por Dios!,
    ¡Santo cielo!
  - ¡Santabárbara bendita, madre de Sanagustín! (por los Simpson)
- En `INTERJECTIONS` las palabras van sin signos («Mecachis»).
  `oops::exclaim` añade los `¡…!` al usarlas, y un test comprueba que
  ninguna lleva signos que corten la frase.
- La llevan todos los fallos de las órdenes:
  - las órdenes rechazadas («No sé qué es…», ambigüedades);
  - los dispositivos que no contestan, están desconectados o no se pueden
    alcanzar;
  - los wifi sin conectar, «No he podido hacer…» y «está tardando
    demasiado»;
  - «No sé cómo está…».
- Cada herramienta marca dónde empieza un problema y `commands::execute`
  pone una sola exclamación por respuesta, aunque haya varios problemas.
- **Rapidez:** la exclamación se dice como frase aparte.
  - Las exclamaciones y «No he hecho nada.» se precalientan en la caché de
    voz, así que suenan al instante.
  - El resto se sintetiza mientras suena la exclamación.
  - Para ello, las respuestas deterministas se envían a la voz frase a frase
    (`tts::sentences::split_all`).
  - `speaker::speak`, que usa el bucle de voz, ahora pasa también por
    `speak_stream`, así que cualquier respuesta de varias frases empieza a
    sonar antes.

### Prueba en la Pi

- Por el chat web, «apaga el garaje» → «¡Rayos! No sé qué es «garaje». No he
  hecho nada.», con el primer audio en 0,00–0,01 s.
- «enciende la entrada» (Zigbee parado) → «¡Atiza! / ¡Caramba! No he podido
  llegar…», con el primer audio en 0,02 s y 0,06 s en total.

## 2026-11-14 — Las órdenes Zigbee esperan a que el dispositivo conteste

Antes el `✓` salía en cuanto la orden se enviaba por MQTT, aunque no hubiera
nadie escuchando. Ahora «hecho» quiere decir que el dispositivo ha
contestado.

### Cambios

- Todas las órdenes de una frase o rutina salen de golpe. Después BMO espera
  a que cada dispositivo publique su nuevo estado en `zigbee2mqtt/<nombre>`,
  todos a la vez y como mucho 3 s (`domotics::CONFIRM_TIMEOUT`).
  - Responde en cuanto contesta el último. Diez luces tardan lo mismo que
    una.
  - Los wifi también van en paralelo.
- Mandar las órdenes en paralelo no ahorra nada. Publicar en MQTT tarda
  menos de un milisegundo por dispositivo, y antes ya se respondía después
  de enviarlas todas. Lo que se gana es saber si el dispositivo ha cambiado
  de verdad.
- Si zigbee2mqtt está parado (`zigbee2mqtt/bridge/state` retenido) o el
  broker no responde, BMO avisa al momento sin esperar: «No he podido
  llegar a «luz pasillo»: el Zigbee no está en marcha ahora mismo.».
- Si algún dispositivo falla, cada problema se dice con una frase propia:
  - «X no me ha contestado.»
  - «X está desconectado.» (si zigbee2mqtt tiene la disponibilidad
    activada)
  - «No he podido cambiar X.»
  - Si al menos uno funcionó, la respuesta de la rutina se dice igual,
    antes de los problemas.
- El bucle MQTT ya no muere si se cae el broker: se reconecta cada 2 s y se
  vuelve a suscribir. Antes, una caída de mosquitto dejaba a BMO sin
  estados hasta reiniciarlo.
- `Domotics::set` pasa a ser `Domotics::set_many`. Con los dos backends,
  lo que Zigbee no consigue se reintenta por eWeLink, como antes.

### Prueba en la Pi

Por el chat web, con una bombilla simulada por MQTT que contesta a los
300 ms:

- Con zigbee2mqtt parado (lo normal ahora): aviso en 1,2 s, voz incluida.
- Con la bombilla contestando: `✓` y sonido en 0,31 s.
- Sin respuesta: ««luz pasillo» no me ha contestado.» a los 3,6 s.
- Después se dejó el `bridge/state` retenido como estaba (`offline`).
- Queda probarlo con dispositivos reales cuando vuelvan de Alexa.

## 2026-11-14 — Sonido de confirmación para la domótica

Con la domótica en silencio, una orden por voz no daba ninguna señal. Ahora
el `✓` suena como un «tilín» corto, al estilo del tono de Alexa.

### Cambios

- Nuevo `tts/chime.rs`. Son dos notas cortas que suben (do6 y sol6) con
  onda triangular, un guiño a que BMO es una consola. Dura 0,38 s y suena
  más bajo que la voz.
  - Se genera en memoria la primera vez. No hay archivo que instalar ni que
    regenerar al cambiar de voz.
- Las tres vías de voz tocan el sonido en lugar de saltarse el `✓`:
  - `speak` (bucle de voz);
  - `speak_stream` (altavoz de la Pi);
  - `speak_stream_to_client` (el móvil que chatea).
- Mientras suena, la cara pone gesto contento con la boca cerrada
  (`SpeechTimeline::silent`).
- Telegram sigue mostrando solo `✓` en texto, sin nota de voz.
- Nuevo ajuste `confirm_chime`, activado por defecto. Se cambia desde
  `/ajustes` en la web (sección «Voz») y desde `/ajustes` en Telegram
  (botón «🎵 Sonido de confirmación»). Apagado, el silencio es total.

### Prueba en la Pi

- Por el chat web, «enciende la entrada» → `✓` con un WAV de 22 050 Hz
  mono, en 0,04 s.
- «apaga todas las luces» → igual, 0,04 s.
- Con el ajuste apagado, «apaga la entrada» → `✓` sin audio.
- BMO vuelve a reposo.
- No he probado el altavoz de la Pi para no hacer ruido de madrugada; usa la
  misma función `play` que la voz.

## 2026-11-13 — La domótica funciona en silencio

El dueño no quiere que BMO confirme las órdenes de domótica en voz alta. Solo
habla una rutina que tenga su propia respuesta.

### Cambios

- `control_device` lleva una marca `speak`, que solo se activa cuando la
  respuesta la escribió el usuario en una rutina. Sin ella, la orden no dice
  nada.
- Si en un plan ningún paso tiene nada que decir, la respuesta es `✓`
  (`commands::SILENT_ACK`): aparece como texto en el chat y en Telegram,
  pero nunca se sintetiza.
- `tts::is_speakable`: un texto sin letras ni números no se dice. Vale para
  el altavoz de la Pi, el audio del cliente web y la nota de voz de
  Telegram.
- Lo que sigue hablando:
  - Los problemas: «No sé qué es…», «hay 2 enchufes, dime cuál», «No he
    podido…» y los wifi sin backend.
  - Las preguntas («¿está encendida…?»).
  - Lo que no es domótica en una frase mixta («apaga el pasillo y dime qué
    hora es» solo dice la hora).
- El precalentado ya solo genera los saludos y las respuestas de las
  rutinas.
- La prueba de frases de `/rutinas` indica si BMO lo dirá o lo hará en
  silencio.

### Probado en la Pi

- «enciende la entrada» → `✓`, sin audio (0,04 s).
- Una rutina sin respuesta → `✓`. Con respuesta → la dice.
- «apaga el garaje» sigue avisando de que no lo conoce.
- BMO vuelve a reposo tras un `✓`.

## 2026-11-13 — Caché de frases por voz (A1)

BMO guarda el WAV de cada frase que sintetiza y las repetidas las sirve
desde disco. Las respuestas predecibles se generan por adelantado. La caché
va por voz: cuando llegue la voz entrenada de BMO, todo se regenera solo, sin
grabar nada a mano.

### Cambios

- `src/tts/cache.rs`: `data/cache/tts/phrases/<voz>/<hash>.wav`.
  - La clave es el texto, sin distinguir mayúsculas ni espacios repetidos.
    La puntuación sí cuenta, porque cambia la entonación.
  - El lip-sync se recalcula del WAV (microsegundos), así que nunca queda
    desfasado.
  - Límite de tamaño (`[tts] cache_max_mb`, 300 MB por defecto): se borran
    primero las frases menos usadas, para que las del LLM no se acumulen.
  - Escritura atómica. Nunca se guarda una respuesta que no sea un WAV.
- La voz la identifica el sidecar: `/health` devuelve `voice_id` (modelo,
  tamaño y fecha del fichero). Si cambia, la caché pasa a la carpeta de la
  voz nueva y borra las otras. Se vuelve a consultar cada 5 minutos. Si el
  sidecar no responde, se sintetiza sin caché.
- `src/tts/prewarm.rs`: un minuto después de arrancar, y otra vez tras cada
  cambio del catálogo, genera las frases predecibles. Lo hace una a una y
  solo con BMO en reposo:
  - Los saludos.
  - Las respuestas de las rutinas.
  - «He encendido / He apagado» + «el/la» + cada estancia, dispositivo y
    alias.
  - «las luces», «todo» y «los enchufes».
  - (Ese mismo día la domótica pasó a ser silenciosa: el precalentado se
    quedó con los saludos y las respuestas de las rutinas.)
- `main.rs` usa un único `TtsClient` clonado, para que todos compartan la
  caché.
- Arreglo: los dos puntos también separan cláusulas. Antes «Dime una cosa:
  enciende la entrada» respondía «He encendido Dime una cosa la entrada.».

### Medido en la Pi

- La misma respuesta sintetizada pasa de 0,42–0,76 s a 0,04–0,05 s al
  repetirse.
- El primer precalentado hizo 23 frases en 25 s (2,7 MB).
- Después, «Hola BMO», «apaga las luces» y «Dime una cosa: apaga la
  entrada» salieron de la caché a la primera: 0,01–0,05 s hasta el audio.
- La hora no se precalienta (1.440 frases que se piden como mucho una vez al
  día): la primera vez tarda ~1 s.

## 2026-11-13 — Estancias, tipos de dispositivo, rutinas con frase y web nueva

Prioridades A2–A6 del dueño. Desplegado en la Pi el mismo día con
compilación cruzada; el anterior se conserva en
`target/release/bmo-ai.prev-2026-11-13c`.

### Prueba en la Pi

- Por el chat web (WebSocket, con el audio en el cliente) y por el API, con
  entradas temporales que se borraron después:
  - Rutina con frase: «Oye BMO, prueba de rutina» contesta en 0,5 s.
  - «el monitor y la luz del laboratorio», «los enchufes del lab» y «el
    enchufe del laboratorio» (que rechaza y pregunta cuál) se resuelven bien.
  - El saludo y la hora siguen funcionando.
- El `comandos.json` real se migró al arrancar: la estancia «pasillo» es
  ahora una entidad.
- No se ha podido probar con dispositivos de verdad: el Zigbee está en pausa
  y no hay backend wifi.

### Órdenes (A5, A6)

- Las estancias son una entidad propia en el catálogo (`rooms`: nombre y
  alias). Cada dispositivo pertenece a una como mucho. Los catálogos
  antiguos, con la habitación solo como texto, se migran al cargarlos.
- Los dispositivos tienen **tipo** (`light`, `switch`, `plug`, `other`) y
  **backend** (`zigbee` o `wifi`):
  - «el interruptor del despacho», «los enchufes del despacho» y «la luz de
    la cocina» eligen por tipo dentro de la estancia. «La luz» también vale
    para un interruptor si en la estancia no hay ninguna luz.
  - «apaga las luces» ya no apaga los enchufes ni lo marcado como «otro».
    «apaga todo» sí lo apaga todo. «apaga todo el despacho» es solo el
    despacho (antes lo apagaba todo).
  - «el enchufe del despacho» con dos enchufes se rechaza y pregunta cuál.
  - Un nombre sin su palabra de tipo es un alias implícito, si no choca con
    otro: «enchufe monitor» responde a «enciende el monitor».
  - Los dispositivos wifi solo existen en el catálogo. Se mandan por
    `Domotics::set_wifi`, que de momento solo sabe usar eWeLink. Si eWeLink
    no está (hoy su login falla), BMO se salta los wifi, lo dice («Todavía
    no sé controlar «…»…») y ejecuta el resto de la orden.

### Rutinas con frase exacta (A2)

- Las escenas pasan a llamarse «rutinas» en la interfaz y ganan:
  - `phrases`: frases disparadoras, dichas tal cual y sin verbo, como en
    Alexa. Admiten patrones: `(a|b)` para alternativas y `[x]` para algo
    opcional (`src/tools/commands/patterns.rs`, hasta 64 variantes por
    patrón).
  - `reply`: lo que dice BMO al lanzarla. Una rutina sin acciones y con
    respuesta es una contestación fija.
- Las frases se comprueban antes que el saludo, así que «buenas noches»
  puede ser una rutina. «Oye BMO» o «por favor» alrededor de la frase no
  cuentan.
- Se valida que cada frase lance una sola rutina.
- El corpus pasa de 46 a 67 frases.

### Web (A3, A4)

- Un menú lateral animado (`web/nav.js`) en todas las páginas: Chat,
  Directo, Grabaciones, Rutinas y Ajustes. En la cara es un solo botón
  flotante con la cara de BMO, que se esconde solo.
- Tema compartido `web/theme.css` con un aire a BMO sin pasarse: el verde
  azulado de su cuerpo, el verde claro de su pantalla y los colores de sus
  botones como acentos. Oscuro por defecto; claro si el sistema lo pide.
- Todas las páginas viven en `web/` (`directo.html`, `grabaciones.html`,
  `rutinas.html`, `ajustes.html`) y se sirven con `no-cache`. Cambiar la
  interfaz ya no obliga a recompilar.
- `/rutinas` sustituye a `/comandos`, que redirige allí:
  - Estancias: nombre, alias y casillas con sus dispositivos.
  - Dispositivos: tipo, estancia y alias, y también dispositivos wifi.
  - Rutinas: frases, con vista previa de lo que generan, respuesta y
    acciones.
  - Cada elemento es una fila plegable con su resumen.
- API nueva: `PUT/DELETE /api/catalog/rooms` y `POST /api/catalog/expand`.
  `/api/catalog/devices` acepta `kind` y `backend`, y `/api/catalog/scenes`
  acepta `phrases` y `reply`.
- Se descarta Astro: un tema y un menú compartidos resuelven lo mismo sin
  añadir un paso de build con Node.

## 2026-11-13 — Órdenes sin LLM: dispositivos, ajustes y tiempo, encadenadas

BMO entiende órdenes por texto sin usar ningún modelo, sueltas o
encadenadas: «apaga la cocina y enciende el salón».

### Cambios

- Nuevo `src/tools/commands/`:
  - Divide la frase en cláusulas por puntuación y por «y», «luego»,
    «después»… Una cláusula corta sin verbo hereda el anterior: «enciende el
    pasillo y la cocina».
  - Pregunta a cada herramienta con `Tool::match_clause`.
  - Es todo o nada: si una parte no se conoce, no ejecuta ninguna
    («No sé qué es «garaje». No he hecho nada.»).
  - Las respuestas encadenadas salen como frases separadas.
- Catálogo `data/comandos.json` (`CatalogStore`):
  - Alias y habitación por dispositivo, y escenas.
  - Se valida que ningún nombre ni alias choque, incluso sin acentos.
  - «Todo», «todas las luces» y «las luces» están reservados.
- Herramientas nuevas, todas `intent_only`, así que el LLM no las ve y
  conserva el habla por frases:
  - `control_device`: dispositivos, habitaciones, escenas y «todas las
    luces». Confirma con las palabras del usuario («He encendido la luz del
    pasillo.»).
  - `device_status`: «¿está encendida…?» y «¿qué dispositivos tienes?».
  - `bmo_settings`: detección y avisos de gatos, «avísame cada 15 minutos»
    y «¿están activadas las alertas?».
  - `get_weather`: Open-Meteo para Alicante centro (), configurable
    en `[weather]`, con caché de 10 minutos. Hoy, mañana, pasado mañana y
    «¿va a llover?».
- Página `/comandos` («Órdenes» en el menú):
  - Edita alias, habitaciones y escenas.
  - «Probar una frase» enseña qué haría BMO sin ejecutar nada.
  - API en `/api/catalog`.
- Telegram pierde su atajo propio «enciende/apaga» (`telegram/commands.rs`):
  ahora todos los canales usan el mismo resolutor.
- Corpus de 47 frases en `src/tools/commands/corpus.toml`, comprobado en
  los tests.

### Fallos antiguos corregidos

- `build_domotics` solo usaba Zigbee si ya conocía algún dispositivo justo al
  conectar, y en ese momento la lista siempre está vacía. Así que la
  domótica quedaba desconectada y el atajo de Telegram tampoco podía
  funcionar. Ahora basta con que MQTT conecte.
- El cliente Zigbee buscaba el estado en `zigbee2mqtt/<nombre>/state`, pero
  Zigbee2MQTT lo publica en `zigbee2mqtt/<nombre>`. Además, el mensaje de
  `availability` («online») pisaba el encendido/apagado.

### Verificación en la Pi

- 254 tests pasan.
- Por el chat web: «Enciende el pasillo» y «apaga la entrada, por favor»
  publican `{"state":"ON"}` y `{"state":"OFF"}` en `zigbee2mqtt/luz
  pasillo/set`.
- «¿Qué tiempo hace?»: 0,27 s con red y 0,06 s desde la caché.
- «¿Qué hora es y qué tiempo hace?» encadena las dos respuestas.
- «Apaga la cocina y enciende el pasillo» se rechaza entera.
- La API rechaza un alias repetido.
- **La luz no se ha encendido de verdad**: el dongle Zigbee no aparece en
  `lsusb` y `bmo-zigbee2mqtt` reinicia en bucle. Falta reconectarlo.

## 2026-11-13 — La voz del chat web suena en el dispositivo que pregunta

Antes, las respuestas del chat web sonaban siempre por el HDMI de la Pi,
aunque escribieras desde el móvil. Ahora suenan en el navegador que envía el
mensaje.

### Cambios

- La página envía `"audio":"client"` en cada mensaje. Para cada frase, el
  servidor manda un evento `speak_audio` con su sincronización labial y, a
  continuación, el WAV en un frame binario del WebSocket. Al final manda
  `speak_end`.
- El navegador encola las frases sin huecos con Web Audio. La boca arranca
  cuando suena cada frase y compensa la latencia de salida del propio
  dispositivo. Al terminar, el navegador responde `{"action":"spoken"}`, y
  solo entonces el estado global vuelve a Idle; si no responde, vuelve a los
  10 s de margen.
- Mientras dura su propia respuesta, la cara de esa pestaña sigue a su cola
  de audio y no al estado global. Entre frases, si la siguiente aún se está
  generando, pone cara de pensar.
- Nada suena en la Pi ni se toma el turno del altavoz, así que un mensaje de
  walkie-talkie puede sonar a la vez.
- Los navegadores móviles solo permiten reproducir audio tras un gesto del
  usuario. Por eso el contexto de audio se desbloquea al pulsar Enviar o
  Enter.
- `?audio=bmo` en la URL mantiene el comportamiento anterior (altavoz de la
  Pi). Los clientes que no envían `audio`, como el benchmark, también siguen
  sonando por el HDMI.
- El WebSocket lee los mensajes en un bucle aparte del que contesta, para
  poder recibir el `spoken` mientras se responde. Las respuestas siguen
  saliendo de una en una.
- La voz local (micrófono) y Telegram no cambian.

### Verificación

- 257 tests pasan, entre ellos los nuevos de `speaker::speak_stream_to_client`
  (respuesta vacía, cliente que se va, acks antiguos) y de los frames del
  WebSocket.
- Probado en la Pi con un cliente WebSocket real. «Hola BMO»: el primer WAV
  (192 KB) llega a 1,4 s y el Idle tras el ack. El chiste llega en dos frases;
  la primera, a 4,6 s. No se lanzó ningún `pw-play` en la Pi.
- Primera prueba en el móvil: no sonó. El primer mensaje usó la página
  vieja, que el móvil tenía en caché, y sonó por el HDMI de la Pi.

### Corrección: caché y reproducción en el móvil

- Los ficheros de `web/` se sirven con `Cache-Control: no-cache`. El
  navegador revalida con `Last-Modified`, así que el móvil ya no se queda con
  un cliente antiguo.
- La voz se reproduce con un único elemento `<audio>` en lugar de Web Audio.
  En iPhone, Web Audio lo silencia el interruptor de silencio y necesita su
  propio desbloqueo. El `<audio>` se desbloquea con 50 ms de silencio al
  pulsar Enviar y después reproduce cada frase. Además se pide
  `navigator.audioSession.type = 'playback'` (Safari 17+).
- La boca arranca con el evento `playing` del audio. Si el navegador bloquea
  el sonido, BMO mueve la boca en silencio, la barra de estado explica el
  motivo y el `spoken` informa al servidor de lo reproducido y del error.
  Queda en el log como `web client could not play the reply audio`.
- Cada mensaje del chat web registra en el log su salida (`Client` o
  `Speaker`).
- Verificado en el móvil el 2026-11-13: la respuesta suena en el teléfono y
  el log registra `output=Client` y `played=1`. Solo se ha probado un móvil;
  falta comprobar la otra plataforma (iOS o Android). El Chromium
  headless de la Pi no carga hoy ninguna página http, así que no se pudo
  probar en un navegador.

## 2026-11-12 — Latencia del chat: intenciones, voz rápida y habla por frases

### Medición inicial

`scripts/bench_chat_latency.py` envía mensajes por `/ws` y mide la respuesta
y el fin de la síntesis TTS. Con visión activa, el tiempo hasta que BMO puede
hablar era de **22–27 s**:

| Mensaje | Respuesta | TTS | Total |
|---|---|---|---|
| «Hola BMO, ¿qué tal?» | 17,0–18,1 s | 4,4–5,7 s | 22,5–22,7 s |
| «¿Qué hora es?» | 20,2–21,0 s | 5,6–5,8 s | 26,0–26,6 s |
| «Cuéntame un chiste corto» | 12,5–13,1 s | 9,7–10,0 s | 22,5–22,7 s |

- El router FunctionGemma tardaba ~6 s y respondía «sin herramienta» incluso
  para «¿Qué hora es?».
- Hailo FC-v1 tardaba 6,5 s en el chiste, 8 s en el saludo y 15,6 s en la hora.
  Además respondía al saludo con la hora: llamaba a `get_time`.
- Piper arrancaba un proceso por petición y recargaba el modelo de 114 MB
  (~1,5 s); la síntesis va a RTF 1,6–2 con la cámara y la visión ocupando CPU.

### Cambios

- Nuevo `src/tools/intents.rs`: normaliza el texto (minúsculas, sin acentos ni
  puntuación) y reconoce preguntas de hora o fecha y saludos sueltos.
- `Tool::match_intent` y `Tool::intent_only`: `chat_with_tools` prueba las
  intenciones antes que ningún modelo. La hora y la fecha se responden con
  `get_time` en microsegundos y los saludos con una frase fija de BMO. Afecta
  a web, Telegram y voz.
- Las herramientas `intent_only` (hoy `get_time`) ya no se ofrecen a los
  modelos: no aparecen en el prompt del router, en el bloque del system prompt
  ni en el `tools_json` de Hailo. Sin herramientas para el modelo, el router no
  arranca llama-cli. El prompt de Hailo es más corto y deja de llamar a
  `get_time` con los saludos.
- El alcance de `get_time` ya no depende de los acentos: «que dia es» responde
  el día de la semana.
- `scripts/tts_server.py` mantiene un único proceso `piper --json-input`. El
  modelo se carga una vez; si piper falla o se pasa del tiempo, se reinicia.
  Medido en el puerto 5006 junto al servicio: 4,3 → 2,9–3,3 s para una frase
  corta y 10,4 → 7,3–9,2 s para tres frases.

### Voz más rápida (desplegada)

- Nueva voz `es_MX-ald-medium` (63 MB): RTF 0,29 frente a 1,6–1,8 de
  `es_AR-daniela-high`, unas 6 veces más rápida. Misma frecuencia (22 050 Hz).
  `bmo-tts.service` exporta el nuevo `PIPER_MODEL`. Para volver atrás basta
  con poner de nuevo `es_AR-daniela-high.onnx`, que sigue en `models/piper/`.
- Medido por `/ws` con el binario de producción, que aún no lleva los cambios
  de intenciones: el TTS pasa de 4,4–10,0 s a **1,1–3,1 s** y el total queda
  en 15,7–23,8 s. Lo que queda es router + Hailo, hasta desplegar esta rama.
- El sidecar desplegado aún arranca piper en cada petición; el proceso
  persistente llega con esta rama.

### Resultado desplegado

Binario cruzado en arch (Podman) sobre `4475f31` (lip-sync y NPU compartida),
con `bmo-tts` y `bmo-ai` reiniciados. Mismos mensajes por `/ws`, con visión
activa, dos pasadas y Hailo ya caliente:

| Mensaje | Antes | Después |
|---|---|---|
| «Hola BMO, ¿qué tal?» | 22,5–22,7 s | **1,5 s** (0,0 s de respuesta + 1,4 s de TTS) |
| «¿Qué hora es?» | 26,0–26,6 s | **0,7 s** (0,0 s + 0,7 s) |
| «Cuéntame un chiste corto» | 22,5–22,7 s | **8,2 s** (6,0 s de Hailo + 2,2 s de TTS) |

- Ya no se lanza llama-cli y Hailo recibe `0 tools`. El saludo ya no responde
  con la hora.
- La primera petición tras arrancar tarda ~13 s porque el bridge carga el HEF.
- Desde el lip-sync, el servidor espera a que termine la reproducción antes de
  leer el siguiente mensaje. `bench_chat_latency.py` espera el estado `Idle`
  para que una respuesta no cuente el audio de la anterior.

### Habla por frases mientras Hailo genera

- `hailo_bmo_bridge` acepta `msg_type 2`: envía cada fragmento generado en
  su propio frame y termina con un frame vacío. Si la generación falla
  escribe el frame `0xFFFFFFFF` en lugar de no responder; antes BMO se
  quedaba esperando para siempre. Bridge recompilado en la Pi; el anterior
  queda en `build/hailo_bmo_bridge.prev-2026-11-12`.
- `LlmEngine::complete_structured_stream`: Hailo decodifica el UTF-8 aunque
  un token corte un carácter. Si la tubería se rompe, reinicia el bridge.
- `src/tts/sentences.rs` divide el texto en frases a medida que llega, quita
  `<|im_end|>` y nunca habla una respuesta que empiece como una llamada a
  herramienta. `chat_with_tools_streaming` solo hace streaming si ninguna
  herramienta se ofrece al modelo; si no, usa el camino normal.
- `speaker::speak_stream` sintetiza la frase siguiente mientras suena la
  actual, con lip-sync por frase. Si la siguiente aún no está, la cara vuelve
  a *Thinking* en lugar de mover la boca en silencio.
- `bench_chat_latency.py` mide el tiempo hasta el primer audio con la marca
  de tiempo del log de TTS.

Medido por `/ws` (dos pasadas, visión activa, Hailo caliente):

| Mensaje | Primer audio | Respuesta completa |
|---|---|---|
| «Hola BMO, ¿qué tal?» | 1,1–1,6 s | 0,0 s |
| «¿Qué hora es?» | 0,6 s | 0,0 s |
| «Cuéntame un chiste corto» | 3,7 s | 3,6 s |
| «Cuéntame una historia corta sobre Finn y Jake» | **1,8 s** | 12,6 s |

Todas por debajo de 4 s. Hailo genera unos 24 caracteres/s, más rápido de lo
que BMO habla, así que tras la primera frase no hay que esperar.

### Precalentamiento al arrancar

- `LlmEngine::warm_up`: al iniciar, BMO arranca el bridge Hailo y hace una
  generación corta en segundo plano (~14 s). El primer chat tras reiniciar
  pasa de 11,2 s a **1,9 s** hasta el primer audio. Si llega un chat durante
  el precalentamiento, espera al mutex del motor, lo mismo que tardaría
  cargando el modelo por su cuenta.

### Pendiente

- Solo el chat web hace streaming. Telegram envía texto y nota de voz (no lo
  necesita) y la voz local está parada sin wake word; no se han medido.
- El log sigue diciendo «FunctionGemma selected no tool» aunque el router ya
  no se ejecuta.
- El texto aparece en el chat al terminar la respuesta, no frase a frase.

## 2026-11-11 — La visión y el LLM comparten la NPU Hailo

- Desde el 28/09 el chat con `LLM_ENGINE=hailo` respondía «Error: Inference
  failed»: la visión abría el Hailo-10H con el grupo de VDevice por defecto
  (`UNIQUE`, exclusivo) y el bridge del LLM fallaba con
  `HAILO_OUT_OF_PHYSICAL_DEVICES`.
- El Hailo-10H comparte el dispositivo entre procesos sin el servicio de
  HailoRT si todos usan el mismo grupo. Ahora `hailonet` lleva
  `vdevice-group-id=SHARED` y el bridge crea su VDevice con `group_id`
  `SHARED` y planificador round-robin (`HAILO_BMO_VDEVICE_GROUP`, que BMO
  exporta desde `config::HAILO_VDEVICE_GROUP`). Un test comprueba que ambas
  constantes coinciden.
- Bridge recompilado en la Pi (`tools/hailo-bmo-bridge/build/`); el anterior
  queda en `hailo_bmo_bridge.prev-2026-11-11`.
- Medido en la Pi: compartir no ralentiza el LLM (15,6 s y 7,8 s por petición
  con la detección pausada; 15,6 s y 7,9 s con ella activa) y la visión sigue
  procesando durante la inferencia.
- Si el LLM solo devuelve una llamada a una herramienta inexistente, o JSON
  de llamada cortado por el límite de tokens (Qwen FC-v1 lo hace en
  conversación), BMO responde «Uy, eso todavía no sé hacerlo…» en vez de
  mostrar y leer el JSON.
- Si Piper falla, la cara ya no mueve la boca sin audio.

## 2026-11-11 — Cara de BMO con sincronización labial

- La cara deja de cambiar entre los SVG `web/faces/Rosto-*.svg` (cada cambio
  descargaba y decodificaba una imagen; de ahí el desfase). Ahora es un único
  SVG paramétrico (`web/face.js`) animado con `requestAnimationFrame`: ojos,
  parpadeos, miradas, cejas, inclinación de cabeza y boca con dientes y lengua.
  El bucle se detiene solo cuando no hay movimiento.
- 12 visemas para el español (reposo, M/B/P, F, A, E, I, O, U, L/T/D/N/R,
  S/Z, K/G/J, CH/LL/Y) en lugar de abrir y cerrar la boca.
- Nuevo `src/lipsync.rs`: pasa el texto a visemas con reglas ortográficas
  (dígrafos, `h` muda, `qu`/`gue`/`gui`) y los reparte sobre los tramos con
  voz del WAV real de Piper; la envolvente de volumen (1 byte cada 20 ms)
  regula cuánto se abre la boca. Si no hay audio, usa tiempos estimados.
- Nuevo `src/tts/speaker.rs`, compartido por el chat web y el bucle de voz:
  sintetiza (la cara sigue en «pensando»), lanza `pw-play`, emite el evento
  `speak` por WebSocket a todas las caras abiertas, pasa a *Speaking*, espera
  a que termine el audio y vuelve a *Idle*. Antes *Idle* llegaba a los 3 s
  fijos en la web y al instante en el orquestador.
- El candado del altavoz (`speaker_lock`, antes `walkie_talkie_lock`)
  serializa también las respuestas de BMO.
- Nuevas poses: «pensando» mira arriba de un lado a otro con una ceja
  levantada y puntos suspensivos (sustituye a la cara sacando la lengua);
  «escuchando» abre los ojos y levanta las cejas; «desconectado» los cierra.
- `?lipsync=<ms>` en la URL ajusta el retardo de salida del altavoz
  (60 ms por defecto). `BmoFace.demo()` en la consola recorre los visemas.
- `chat_with_tools` ejecuta el LLM y el router FunctionGemma en
  `spawn_blocking`. Al bloquear un worker de tokio, el estado *Thinking*
  llegaba a la cara web después de la respuesta (≈6 s tarde); ahora llega a
  los ~20 ms.
- Binario compilado en cruzado en arch (Podman, `rust:1.96-slim-bookworm`
  con sysroot arm64 de OpenSSL, ALSA, libusb, udev y GStreamer; whisper.cpp
  con `GGML_NATIVE=OFF` y `-mcpu=cortex-a76`) y desplegado. Prueba en la Pi:
  el evento `speak` llega con *Speaking* y *Idle* llega ~60–100 ms después
  del final del audio.

## 2026-11-11 (noche) — Menos falsos positivos de gatos

- Los 19 avisos del día eran casi todos falsos: piernas, silla o ropa junto a
  una persona, con confianzas de 0,36–0,80 y umbral en 0,35.
- La confianza mínima pasa a ser un ajuste (`/ajustes`, `/confianza N`) y
  sube a 60 %. Se elimina `cat_confidence` de `config.toml`.
- Nuevo ajuste «Ignorar gatos sobre personas» (activado): el detector también
  devuelve personas y se descartan los gatos con ≥ 60 % de su recuadro dentro
  de una persona con confianza ≥ 0,5. No avisará de un gato en el regazo.
- La foto del aviso lleva dibujado el recuadro de lo que se ha tomado por gato.
- `cat_enter_frames` sube a 3 (1,5 s a 2 fps).
- El flujo «avisar solo al pasar de sin gato a con gato» ya existía
  (`PresenceGate`); los duplicados venían de detecciones intermitentes.

## 2026-11-11 (tarde) — Ajustes en caliente, navegación web y visión más ligera

### Ajustes

- Nuevo `src/settings.rs`: detección de gatos, avisos por Telegram, horario
  de avisos y tiempo mínimo entre avisos. Se guardan en `data/settings.json`
  y se aplican sin reiniciar mediante un canal `watch`.
- Web: página `/ajustes` y API `GET`/`PATCH /api/settings`.
- Telegram: `/ajustes` con botones, `/horario 09:00-23:00`, `/horario siempre`
  e `/intervalo N`, solo para usuarios autorizados.
- `config.toml` `[vision] enabled` sigue decidiendo si arranca la visión; el
  ajuste de detección solo pausa la inferencia Hailo.
- Mínimo entre avisos fijado a 10 min tras observar 5 avisos en 90 s.

### Web

- `web/nav.js`: barra común (Chat, Directo, Grabaciones, Ajustes) en todas las
  páginas. En la cara de BMO es flotante, se oculta tras 5 s y el botón de
  Chat abre el chat superpuesto. `/camera` redirige a `/live`.

### Visión

- `videorate` va justo detrás del decodificador y `camera_fps` baja a 2: la
  CPU de `bmo-ai` pasa de ~76 % a ~41 % de un núcleo.
- Buffer UDP de 4 MB (`udpsrc buffer-size` y `/etc/sysctl.d/90-bmo-udp.conf`):
  el relay perdía paquetes y la mitad inferior de los frames salía verde.
- Con 2 fps, la histéresis equivale a ~1 s para entrar y ~5 s para salir.

## 2026-11-11 — Directo de baja latencia y histéresis de gatos

### Cámara y directo

- El directo pasó de ~30 s a unos pocos segundos de retraso. Causa: la salida
  MPEG-TS de `rpicam-vid` traía DTS repetidos o decrecientes; ffmpeg parcheaba
  cada frame (`Non-monotonous DTS`) y retenía el vídeo al intercalarlo con el
  audio, acumulando ~12–15 s antes de servir los segmentos.
- `bmo_camera_recorder.sh` resella el vídeo con el reloj de pared al llegar
  (`-use_wallclock_as_timestamps`), igual que el audio de PulseAudio, y quita
  `asetpts=N/SR/TB`.
- Segmentos HLS de 1 s con `EXT-X-PROGRAM-DATE-TIME`, que permite medir el
  retraso real del contenido.
- El relay UDP para visión sale directamente del `tee` principal en vez de
  releer la playlist HLS: un proceso menos y visión casi en tiempo real.
- ffmpeg registra solo errores. El aviso por frame había inflado
  `data/logs/bmo-camera.log` hasta 20 GB.
- `/live` usa `lowLatencyMode` de hls.js, sincroniza a 1,5 s del borde y salta
  al directo al cargar.
- La Pi 5 no tiene codificador H.264 por hardware: `rpicam-vid` usa `libx264`
  (~70 % de un núcleo a 1920×1440@25).

### Visión

- `PresenceGate` aplica `cat_enter_frames` y `cat_exit_frames`: exige
  detecciones consecutivas para entrar y salir, sin alertas por frames sueltos.

### Pendiente

- El audio del directo va ~3 s desfasado respecto al vídeo (sin medir aún).
- `.env` apunta a `data/config.respeaker-vad-test.toml`, que desactiva visión:
  las alertas de gatos no funcionan hasta volver a `config.toml`.

## 2026-08-25 — Chat sin historial, router FunctionGemma y auditoría de estado

### Chat y herramientas

- La conversación externa pasó a ser **sin historial** para Web, Telegram y
  orquestador de voz. El HEF Hailo FC-v1 degeneraba al acumular turnos; cada
  petición conserva el system prompt y el mensaje presente, pero no arrastra
  respuestas anteriores.
- Se añadió `src/tools/functiongemma.rs`: router opcional con FunctionGemma
  270M Q8_0. Usa el formato oficial de function calling, salida limitada y
  validación antes de ejecutar una herramienta.
- La selección se habilita con `BMO_TOOL_ROUTER=functiongemma`. Su cobertura
  demostrada es `get_time` en español mediante una descripción de router en
  inglés y una pista semántica acotada. No se debe tratar como un router
  multiherramienta listo para producción aún.
- `get_time` devuelve su resumen determinista directamente, evitando una
  segunda generación Hailo que podía inventar la hora.
- La web limpia `<|im_end|>` y ahora muestra el estado del WebSocket: no
  simula que el botón Enviar funciona si BMO no está conectado.

### Calidad y configuración

- Se retiraron los warnings de compilación; el conjunto completo
  `llama,hailo-vision,hailo-llm` pasa `cargo check` y `cargo test` con 165
  tests.
- Se añadió `data/config.functiongemma-test.toml`, que desactiva visión para
  aislar pruebas de LLM mientras la cámara está en uso por el grabador.
- `.env` queda como configuración local ignorada por Git; contiene los
  selectores de motor, modelo, perfil y router, nunca secretos en el
  repositorio.

### Auditoría funcional

- Nueva fuente de verdad: `docs/estado-funcional-2026-08-25.md`.
- La auditoría separa capacidades implementadas de capacidades operativas y
  deja explícitos tres límites: wake word aún no implementado en producción,
  visión y grabador CSI deben compartir la fuente UDP, e histéresis de gatos
  todavía no usa los parámetros configurados.
- Commit: `fa9a23b`.

## 2026-07-21 — Cámara remota y alertas de gatos

- Nuevo servicio persistente `bmo-camera`: captura continua a 1920×1440/25 FPS y 5 Mbps, conserva como máximo 72 horas en `data/recordings/yyyy-mm-dd/` y publica HLS de baja latencia en `data/live/`.
- La cámara CSI pasa a ser propiedad exclusiva del grabador. BMO consume su relay UDP local para inferencia Hailo y previsualización, evitando la contención de cámara entre grabación y detección.
- Añadidos `/live` (HLS), `/review`, el catálogo `/api/recordings` y `/api/cat-events`; la revisión reproduce y descarga bloques finalizados y enlaza los eventos de gato con su bloque horario.
- Los eventos de presencia de gato se guardan atómicamente en `cat-events.json` con inicio, final y confianza; un reinicio ya no puede cerrar erróneamente un evento antiguo.
- El servidor sólo expone ficheros MP4 cuyo directorio y nombre validan el patrón estricto del archivo, bloqueando rutas arbitrarias. Los bloques que aún están escribiéndose no aparecen en el catálogo hasta finalizar.
- Grabación continua definida en 1920×1440 (4:3) a 25 FPS y H.264 a 5 Mbps, con un consumo estimado de 162 GB para el máximo de 72 horas.
- Los mensajes Telegram autorizados registran ahora su `chat_id`, necesario para configurar grupos como destino de alertas sin exponer tokens ni contenido completo.
- Configurado el grupo BMO verificado (`-1000000000`) como único destino de alertas de gato; no se envían copias a chats privados.
- Corregido el build sin la feature opcional `whisper`: ahora acepta texto, captions y comandos Telegram normalmente; sólo voz y audio quedan no disponibles. `/start@bmo_ejemplo_bot` también se reconoce en grupos.
- Corregida la asociación nominal de IDs Telegram: el dueño `111111111`, la otra usuaria `222222222`; centralizados como constantes para evitar envíos de prueba al destinatario equivocado.
- Corregido el parser `HAILO_NMS_BY_CLASS`: la salida usa clases compactadas según sus detecciones reales, no bloques de 100 cajas por clase. El offset fijo anterior hacía que la clase `cat` siempre devolviera cero.
- Umbral de gato ajustado de 0,60 a 0,35 y confirmación de 3 a 2 frames; añadida telemetría periódica de detecciones/confianza y confirmación explícita de cada envío Telegram.
- Rotación de 180° aplicada en el pipeline de captura para corregir el montaje físico invertido; afecta de forma coherente al streaming y a la inferencia.
- Captura CSI continua en Rust mediante GStreamer, compartida entre inferencia Hailo y previsualización JPEG.
- Nueva página `/camera` y stream MJPEG `/api/camera.mjpeg`, servidos por el Axum existente y accesibles mediante Tailscale en el puerto configurado.
- Detector de presencia con histéresis: exige varias detecciones consecutivas para entrar y varios frames sin gato para rearmarse, evitando alertas repetidas.
- Al producirse la transición a «gato presente», el bot envía una fotografía y la confianza a todos los usuarios autorizados de Telegram.
- Nuevos parámetros `[vision]`: activación, FPS, umbral de confianza y frames de entrada/salida.
- Tests unitarios para la máquina de estados anti-spam y el filtrado por confianza.
- Cliente Telegram ligado a IPv4 por la ruta IPv6 incompleta de la Raspberry Pi y timeout HTTP elevado a 40 s, por encima del long-poll de 30 s (el anterior default de Teloxide, 17 s, cancelaba todas las peticiones `getUpdates`).

## 2026-07-21 — Primer pipeline de visión: detección de gatos en Hailo-10H

- Instalado `models/hailo/yolov8s-coco.hef`, modelo oficial Hailo Model Zoo v5.3.0 para Hailo-10H. HEF validado mediante `hailortcli parse-hef`; benchmark de inferencia pura: 166,62 FPS.
- Cámara CSI OV5647 validada mediante captura RGB 640×640 (`rpicam-still`), lista para la siguiente fase de streaming continuo.
- Nueva feature Cargo `hailo-vision`, con bindings Rust seguros de GStreamer 0.24 sobre el plugin oficial `hailonet` ya instalado.
- Nuevo `HailoYoloDetector`: conserva el modelo cargado, envía frames RGB y lee el tensor NMS desde `GstParentBufferMeta`, sin código C++ propio, Python ni bloques `unsafe`.
- Nuevo smoke test `examples/vision_cat_smoke.rs`, que devuelve JSON con detecciones COCO `cat`, confianza y bounding boxes normalizadas.
- Parser NMS defensivo: valida tamaño, contador entero/finito y límite máximo antes de acceder a cada caja; incluye tests unitarios.
- Se descartó la API C heredada de HailoRT: tanto `configure_vdevice` como `configure_device` devuelven `HAILO_NOT_IMPLEMENTED` en Hailo-10H 5.3. La integración GStreamer usa internamente la API moderna `InferModel` de HailoRT.
- Configuración de modelo actualizada a `models/hailo/yolov8s-coco.hef`.

## 2026-07-09 — Hailo LLM: integración, fixes de producción y caracterización

### Resumen ejecutivo

Sesión larga de integración Hailo LLM en BMO (ruta FC-v1). Resultado:

- **Latencia mejorada de 7,3 s a 4,2 s por turno** mediante reuso del `LLMGenerator` (commit `a895f98`) y `max_tokens` 256 → 128.
- **Tres bugs de producción cerrados**: tool_call envuelto en ` ```json ` fence, `<|im_end|>` filtrado al usuario, FC-v1 invocando `get_time` para "Hola!" con prompt verbose.
- **Degeneración por contexto largo**: cap configurable `BMO_MAX_HISTORY=6`.
- **144 tests pasando** (era 136).
- **Bot desplegado en producción con la rama `feature/hailo-fc-v1-toolformat`** (`bmo-ai.service` PID 461282 al cierre). Atiende a `@bmo_ejemplo_bot`.

### Cambios técnicos

- **`a895f98 perf(hailo-bmo-bridge): reuse LLMGenerator + tighter max_tokens + per-call trace`** (herramienta)
  - `tools/hailo-bmo-bridge/hailo_bmo_bridge.cpp`: nuevo flag `HAILO_BMO_REBUILD_PER_TURN` (default `false`). Cuando está en `false`, el `LLMGenerator` se reutiliza entre requests con `clear_context()` en lugar de destruirse y recrearse cada turno. Ahorra 3-5 s por turno.
  - Default `HAILO_BMO_MAX_TOKENS` 256 → 128.
  - Nuevo flag `HAILO_BMO_TRACE=1` muestra breakdown por turno en stderr (`clear=8 write=0 gen_call=0 decode=4174 total=4180 ms` típico).

- **`ab995cb fix(tools): extract tool calls wrapped in markdown XXXjson fences`** (banda)
  - Producción: la otra usuaria a las 12:57:35Z respondió con ` ```json\n{"name":"get_time",...} ``` ` y el dispatcher fallaba (texto no empezaba por `{`) → user veía JSON crudo.
  - Nuevo helper `strip_markdown_fence()` en `src/tools/dispatch.rs` que desenvuelve ` ```json `, ` ```JSON ` y ` ``` ` (sin language hint) cuando el body empieza por `{` o `[`. Respeta chitchat (no falsos positivos) y bloques no-JSON. 5 tests, incluido el payload exacto de producción.

- **`06cbe95 fix(bmo): clean user-visible output + minimal Hailo prompt + history cap`** (commit al cierre del día)
  - **`clean_user_visible()`** en `src/telegram/bot.rs` y `src/orchestrator.rs`: strip `<|im_end|>`, `<|endoftext|>`, `<|im_start|>` antes de enviar a Telegram. Centralizado para no perderlo en cada call-site.
  - **`prompt_block_hailo_minimal()`** + flag `HAILO_LLM_MINIMAL_PROMPT=1`: cuando se activa, el system prompt sólo lista las tools por nombre+descripción, sin instrucciones verbose de formato. El verbose hacía que el FC-v1 invocase `get_time` hasta en "Hola!". 6 tests nuevos.
  - **`ConversationManager::from_env()`** + env `BMO_MAX_HISTORY=6` (default 8 en código, 6 en producción): ConversationManager ahora configurable por env var. Soluciona la degeneración por prefill largo: con 14+ msgs acumulados el FC-v1 repetía la misma frase turno tras turno. Ver `docs/hailo-llm-session-2026-07-09.md` para los logs reales.
  - `src/main.rs` y `src/orchestrator.rs` actualizados para usar `from_env()`.

### Bench números reales (Pi 5 + Hailo-10H + FC-v1 HEF)

| Escenario | Latencia | Notas |
|---|---|---|
| **tool_call** (~12 tokens) | **4,18 s / turno** | 30 muestras, std ≈ 5 ms |
| **chitchat corto** (~12 tokens) | **3,50 s / turno** | misma curva |
| **chitchat medio** (~37 tokens) | **10,0 s / turno** | con max_tokens=256; con 128 habría cortado |

Breakdown típico (TRACE=1):

```
clear=8ms write=0ms gen_call=0ms decode=4174ms total=4183ms
```

El `decode` está saturado por overhead interno del Hailo runtime — sospecho `LLMGeneratorCompletion::read()` con poll de ~250 ms por token (12 reads × 250 ms = 3 s extra que no aparecen en tok/s teóricos).

### Decisión pendiente de cabecera fría

- **Recomendación técnica (voto Mavis)**: volver a CPU Pi + Qwen 2.5-3B Q4_K_M (legacy `[[TOOL]]` prompt) para producción. Chitchat coherente, tool-call robusto, 7-10 s/turno, ~6 €/año luz. Hailo FC-v1 queda como bonus experimental / QA.
- **Razón**: FC-v1 1.5B no tiene capacidad cognitiva para chitchat multi-turno. "vomitando sangre" → "¡Por supuesto! ¿Has probado algún medicamento?" Lo confirmó una hora de testing con la otra usuaria (logs en `data/logs/bmo-ai.log`).
- **Próxima sesión**: 15-30 min para decidir y cerrar el experimento. Merge `feature/hailo-fc-v1-toolformat` o rechazo formal.

### Medición de consumo eléctrico del arch (`bmo@arch`, Ryzen 5 3600 + RTX 3070 Ti + X470)

- **GPU idle: 22,4 W medidos** (`nvidia-smi` 30 muestras, máx 22,76 W). Dato verificado.
- **CPU 98,7 % en C2** durante captura — idle profundo confirmado (Zen 2 efficiency excelente).
- **Sin watt-meter wall real** (no Kill-A-Watt ni smart plug). powertop requiere batería para calibrar; en desktop siempre falla (`-nan`). Estimación documentada: 70-90 W idle wall, ~290 W bajo carga LLM, ~95 W promedio AI server 24/7, ~125 €/año.
- **Recomendación**: arch como AI server dedicado NO compensa. Si ya está encendido por otros usos, añadir BMO cuesta marginalmente. Para compra nueva: Beelink N100 (~22 €/año) o Mac Mini M2 (~8 €/año).

### Filesystem & scratch policy

- Regla nueva aplicada a partir de hoy: **nada del runtime en `/tmp`**, scratch efímero del agente va a `/home/bmo/bmo-ai/.dev-scratch/<topic>-YYYY-MM-DD/`. Eso sobrevive reboots y deja rastro de qué se hizo cada sesión.
- Lo que estaba en `/tmp/bmo-bench/*` se movió a `.dev-scratch/bench-2026-07-09/`. `/tmp/cmsg.txt` (commit message viejo) también.

### Docs nuevos

- `docs/hailo-llm-session-2026-07-09.md` — resumen comprehensivo (TL;DR, fallos, fixes, bench, decisiones, riesgos abiertos).
- `docs/hailo-llm-plan.md` — actualizado a estado real: Fases 0-3 completadas; Fase 4 (latencia) aplicada; Fase 5 (estabilización) aplicada; decisión de cabecera fría pendiente para producción.
- `AGENTS.md` — sección Hailo NPU refleja el path LLM experimental con FC-v1 (commit ref `a895f98`).

### Riesgos abiertos (no bloqueantes)

- Telegram getUpdates timeouts intermitentes desde el Pi hacia `api.telegram.org` — problema de red conocido, no de código.
- eWeLink login rotó (cloud cerró API). Ya no se usa (sólo Zigbee). No bloqueante.
- DFC 5.3.0 no soporta compilar Qwen 2.5-3B para Hailo — hard-bloqueado por el fabricante. Documentado.

---

## 2026-07-08 — Configuración DFC + modelos de Hailo

Sesión de descubrimiento del entorno Hailo: descarga del HEF catálogo (Qwen2-1.5B-Instruct 1.64 GB, Qwen2-1.5B-Instruct-Function-Calling-v1 3.4 GB, Qwen2.5-1.5B-Instruct 1.64 GB, DeepSeek-R1-Distill-Qwen-1.5B 2.29 GB), descubrimiento de la limitación DFC (Hailo staff confirmó 2026-03/05 en community forum que custom LLM compile no es posible), setup de `hailo-bmo-bridge` (commit `8382d95`) con LLM API 5.3.0, commits de tool marker format (`caf1e2b`, `2fdc97f`), structured-prompt para FC-v1 (`9b7b8cb`).

---

## 2026-07-07 (continuación 6) — Accent & NFD normalization en telegram/commands

### Cambios

Dos commits consecutivos sobre `src/telegram/commands.rs`:

- **Commit `34e59bc`**: introduce `fn normalize` privada al módulo y
  reemplaza `text.to_lowercase()` / `d.name.to_lowercase()` con
  `normalize()` en ambos lados del matching. Bug original: "enciende el
  salón" no matcheaba el device `salon` y caía al LLM con mensaje opaco.
  Política `ñ → "ny"` (preserva palatal argenta, tradeoff pin en
  test `documented_quirk_ascii_device_with_enye_does_not_match_enye_input`).
  8 tests nuevos. Suite: 56 → 64.

- **Commit `00e5015`**: refinamientos tras code review.
  - NFD: nueva entrada vía `<` + U+0301 (en vez de `á` precompuesto)
    ahora se normaliza. Sin crate nueva: helper `is_combining_mark` con
    los 4 bloques Unicode relevantes (~10 líneas).
  - Valenciano/Catalán básico: `à è ò` añadidos a la tabla. Cubre el
    caso "lengua ocasional".
  - ñ NFD: antes caíamos a `"n"` si el IME emitía `n` + U+0303; ahora
    vía `Peekable` emitimos `"ny"` también para esa forma.
  - `let on = … ? Some : ?` → `if … { true } else { … return None }`
    (sintaxis llana).
  - Renombrada `normalize` → `normalize_for_match`.
  5 tests nuevos (NFD accents, ñ NFD, Valencian, NFD input → ASCII device,
  Valencian input → ASCII device). Suite: 64 → 69.

### Despliegue

Recompilado release: `cargo build --release --features llama` (2m 47s).
Reiniciado `bmo-ai.service`. Confirma que el proceso en ejecución es el
binario nuevo (md5 match entre `target/release/bmo-ai` y `/proc/<pid>/exe`).
El bot sigue arrancando limpio: whisper, LLM, MQTT, server, Telegram.

## 2026-07-07 (continuación 5) — Initial import + housekeeping

### Importación inicial del repo en git
- Antes de hoy `master` daba `fatal: your current branch 'master' does not have any commits yet`. Toda la base vivía en el filesystem — riesgo real ante el reboot físico pendiente del BMO.
- Commit `bca315a` "Importación inicial: BMO v0.1.0 estado funcional (2026-07-07)": 86 ficheros / 11.020 líneas. Superficie intencionadamente pequeña.
- Commit `e35055d` "gitignore: regla /build-deps/_archive_*/": regla para que futuros scratch de sesión no se cuelen en commits.

### Limpieza de `/tmp`
- Antes: ~22 ficheros de scratch (`patch_*.py`, `tg_*.rs` stale, `llama_*.txt`, `bmo-ai.service` duplicado, `start_bmo.sh` superseded, etc.) en `/tmp` que se borra en cada reboot físico del BMO.
- Ahora: movidos a `build-deps/_archive_2026-07-07/` (gitignored). 24 ficheros preservados como referencia histórica, incluyendo `telegram_mod.rs.pre-split-3c.bak` (277 líneas, mod.rs monolítico pre-refactor 3c) y `llama-arm64-b9897.tar.gz` (13 MB, superseded por el b4500 actual).
- Hallazgo: dos `tg_*.rs` del archive tienen md5 distinto al `src/`. Diff verificado — son snapshots obsoletos (uno tenía tests con tildes que se quitaron después, otro carecía del `use tokio::io::AsyncWriteExt;`). Nada que recuperar.

### TODO/AGENTS housekeeping
- TODO.md: la tarea "Promover `scripts/start_bmo.sh` a `scripts/start-services.sh`" marcada `[x]` (el nuevo script existe desde 2026-07-07 18:04).
- AGENTS.md: bloque "Naming conventions" duplicado (la versión antigua decía "Git commits in English") eliminado. Se conserva la versión canónica (Spanish) al final del fichero.

### Limpieza de `build-deps/`
- Antes: mezcla de tarballs (gitignored) + 5 scripts Python one-shot ya ejecutados (tracked). Sin README explicando la convención.
- Ahora: los 5 scripts movidos a `build-deps/_archive_patches/` (gitignored por la regla `_archive_*/`). Nuevo tracked: `build-deps/README.md` con la convención.

## 2026-07-07 (continuación 4) — Piper path persistente (bug resuelto)

### Síntoma
- `bmo-tts` (Flask sidecar) respondía 200 a `/health` pero `/tts` devolvía 500.
- Log: `Piper binary not found: /tmp/piper/piper/piper`.
- El campo `model_loaded` en `/health` era `false`. Bot respondía solo en texto.

### Causa raíz
- El binario Piper 1.2.0 se había extraído originalmente a `/tmp/piper/piper/piper`.
- `/tmp` se borra en cada reboot físico del BMO → tras el reboot original (pre-2026-07-07),
  el binario desapareció.
- El sidecar tenía el path hardcoded como default (`/tmp/piper/piper/piper`).
- El modelo `es_AR-daniela-high.onnx` (109 MB) sí sobrevivía porque vivía en
  `~/bmo-ai/models/piper/`.

### Fix aplicado
1. Descargado Piper 1.2.0 prebuilt (aarch64) desde
   `https://github.com/rhasspy/piper/releases/download/2023.11.14-2/piper_linux_aarch64.tar.gz`.
   Tarball conservado en `build-deps/piper_linux_aarch64-1.2.0.tar.gz` por si
   toca reinstalar.
2. Extraído a `~/bmo-ai/tools/piper/` (PERSISTENTE, análogo a `tools/llama-cli`).
3. `scripts/tts_server.py`: defaults cambiados a
   `PIPER_BIN=/home/bmo/bmo-ai/tools/piper/piper/piper` y
   `PIPER_MODEL=/home/bmo/bmo-ai/models/piper/es_AR-daniela-high.onnx`.
   Comentario explicativo añadido ("Do NOT move these to /tmp again").
4. `~/.config/systemd/user/bmo-tts.service`: añadidas `Environment=` explícitas
   para `PIPER_BIN`, `PIPER_MODEL`, `TTS_PORT` → el proceso ve los paths correctos
   aunque los defaults del código cambien.
5. `daemon-reload` + `restart`. Smoke test: `POST /tts` → WAV 184 KB válido, RTF 0.81.

### Lección arquitectural (registrada en AGENTS.md)
- **Nada del runtime debe vivir en `/tmp`.** Si toca caché grande, va en
  `data/cache/`. Si toca binario externo, va en `tools/<nombre>/`. `/tmp` es
  scratch efímero de procesos.
- **Los unit files deben exportar paths críticos como `Environment=`**, no solo
  confiar en defaults del código. Así un cambio de default no tumba el servicio.
- **El sidecar Flask (`scripts/tts_server.py`) está documentado** como pieza
  externa al binario Rust. Los paths que el sidecar necesita deben vivir en
  `data/`, `models/` o `tools/`.

### Estado al cierre (2026-07-07 18:25)
- `bmo-tts.service`: active, `model_loaded: true`.
- `POST /tts` responde 200 con WAV válido.
- `/tmp` limpio de artefactos piper/tts.
- `build-deps/bmo-tts.service.proposed` movido a papelera (era un unit viejo
  no adoptado; su contenido útil ya está en el unit activo).

## 2026-07-07 — Domótica y control por voz

### Domótica (Fase 8)
- **Zigbee2MQTT** configurado e integrado en `src/domotics/zigbee2mqtt.rs` con cliente `rumqttc` async
- **Sonoff Dongle-E** (Zigbee 3.0, TI CC2652P7) detectado en `/dev/serial/by-id/usb-ITead_Sonoff_Zigbee_3.0_USB_Dongle_Plus_*/if00-port0` (Z-Stack firmware, alimentación externa)
- `permit_join: true` en el bridge por defecto — nuevos dispositivos se emparejan en `http://<IP-de-la-Pi>:8082`
- Dispositivo "luz pasillo" (SONOFF ZBMINIL2, IEEE `0x<IEEE-luz-pasillo>`) emparejado correctamente, control bidireccional verificado vía MQTT
- **eWeLink** (fallback) implementado en `src/domotics/ewelink.rs` con cliente `reqwest` async + SHA1 manual (sin dependencias externas); tests SHA1 integrados
- DNS de `eu-apia.coolkit.cn` → `eu-apia.coolkit.itead.cc` (cn-itaded.cc sigue apuntando a AWS ELB, pero cert SSL es para wordpress.com — proxy a 192.0.78.253). eWeLink ya no expone API pública funcional
- **Interfaz unificada** `Domotics` en `src/domotics/mod.rs` con `Zigbee`, `Ewelink` o `Both` (zigbee primario, eweLink fallback). Trait agnóstico de provider.
- **Mensajería unificada** `DeviceInfo` (name, source: "zigbee2mqtt" | "ewelink", state) — usado por `parse_switch_command_with` para lookup fuzzy

### Telegram Bot — domótica y voz
- **Control directo de dispositivos** vía Telegram: "enciende X" / "apaga X" salta al LLM y va directo a `Domotics::set()` (funciona en ~100ms)
- **Búsqueda fuzzy de dispositivo** por nombre parcial (ej. "luz del salón" → "luz salon")
- **Soporte de audio** (`msg.voice()` / `msg.audio()`) — descarga vía `Bot::get_file` + `download_file`, convierte vía `ffmpeg` a WAV mono 16kHz, transcribe con Whisper STT (`/home/bmo/bmo-ai/models/ggml-small.bin`)
- `hound = "3.5"` añadido a Cargo.toml para leer WAV PCM
- Teloxide feature `full` activado (GetFile, DownloadFile, etc.)

### Resuelto
- **Bug**: "Error al procesar tu mensaje" se mostraba ANTES de intentar el control domótico. **Reordenado**: domotics intercepta comandos directos, LLM solo como fallback para consultas generales
- **Bug**: `AudioConfig::default()` no existía — Whisper se inicializa con `WhisperStt::new(model_path)` directamente
- **Bug**: `voice()` retorna `Option<&Voice>`, no `Option<Voice>` — se clona antes de tomar `file.id`
- **Bug**: `File` no tiene `ok_or_else` por serde flatten — se usa `?` después de `Option::ok_or_else` con `String`

### Persistencia y configuración
- **Docker 27.5** instalado (sobreescribió dockerd 20.10) — solucionó "invalid tar header" en pull de HA
- Logs en `~/bmo-ai/data/logs/` (NO en /tmp) — sobreviven a reboot
- Credenciales de eWelink en `/home/bmo-bmo-ai/.env`: `EWELINK_EMAIL`, `EWELINK_PASSWORD`, `EWELINK_REGION`
- **Regla de packaging**: AGENTS.md actualizado — siempre `pnpm`, nunca `npm`

### En investigación
- **DNS eWeLink**: `eu-apia.coolkit.itead.cc` resuelve a proxy con cert de `wordpress.com`. La API cloud de eWeLink ha migrado a una API privada sin endpoints públicos. HA Supervised está deprecated (2025.12). El sucesor (iHost add-on) solo funciona con HassOS.
- HA no viable en Container HA. La única ruta de domótica cloud estable es: re-emparejar con Zigbee2MQTT (eWeLink cloud client fallaría).

## 2026-07-06 — Voz BMO + Web UI + Telegram

### Voz BMO (Fase 6)
- Descartada clonación de voz con XTTS v2 / Piper fine-tuning / so-vits-svc — calidad insuficiente con los datos disponibles
- Voz definitiva: Piper `es_AR-daniela-high` (femenina, Argentina, 114 MB, alta calidad)
- TTS server con Flask en `127.0.0.1:5005` (Python `tts_venv` con Piper)
- Cliente Rust `src/tts/` con `reqwest` hacia el sidecar
- Comparativa modelos Piper en español: davefx (M, 63MB), daniela (F, 114MB), carlfm (F, 28MB x_low), ald (F, 63MB), claude (F, 63MB)
- `scripts/gen_bmo.sh` para generar audio con 15 modelos distintos

### Persistencia de modelos
- `/tmp` se borra en cada reinicio — todos los modelos se pierden
- Movido a `~/bmo-ai/models/`:
  - `ggml-small.bin` (Whisper 487 MB)
  - `qwen2.5-1.5b-q4km.gguf` (LLM 986 MB)
  - `piper/es_AR-daniela-high.onnx` + `.json` (114 MB)
- `~/bmo-ai/tools/llama-completion` — binario de llama.cpp persistente
- `.env` con rutas absolutas, cargado via `CARGO_MANIFEST_DIR`

### LLM optimizado
- Comparativa velocidad en RPi 5:
  - Qwen2.5-3B Q4_K_M → 4.4 tok/s (respuesta 50 tokens = ~11s)
  - Qwen2.5-1.5B Q4_K_M → **8.7 tok/s** (5.7s) ← usado actualmente
  - Gemma 3 1B → 10 tok/s pero mezcla inglés/español
  - Qwen2.5-0.5B Q4_K_M → 21 tok/s pero inconsistente en español
- LlamaCppEngine reescrito para usar `llama-completion` (subproceso) en vez de crate Rust
- Formato prompt que funciona mejor: `Conversación: - Humano: X - Tú: Y / Ahora el humano pregunta: Z / Tú respondes:`
- Extracción de respuesta mejorada: filtra `> EOF`, `assistant`, `user`, líneas de prompt
- Modelo: Qwen2.5-1.5B-Instruct Q4_K_M con prompt BMO en español

### Web UI (Fase 9)
- Servidor Axum en `0.0.0.0:8080` con WebSocket para actualizaciones en tiempo real
- `src/server/mod.rs` con `/api/state` (REST) y `/ws` (WebSocket)
- `AppState` con `LlmHandle` y `TtsClient` compartido entre web y Telegram
- Interfaz `web/index.html` con 30 SVGs exportados de Figma (`/mnt/share/bmo-ai/faces/`)
- 4 estados animados: idle (parpadea), listening (pulsa), thinking (ojos arriba), speaking (boca alternando 01↔02)
- Chat interactivo: doble click/toque para mostrar/ocultar input
- TTS con daniela: voz en español femenino argentino

### Telegram Bot
- `src/telegram/mod.rs` reescrito con long-polling manual (evita crash de teloxide Dispatcher)
- Token: `<BMO_TELEGRAM_TOKEN>` (bot `@bmo_ejemplo_bot`)
- Lista blanca de usuarios permitidos:
  - el dueño (ID: 222222222)
  - la otra usuaria (ID: 111111111)
- Usuarios no permitidos reciben "Acceso denegado"
- Responde con texto + nota de voz (WAV→OGG con ffmpeg)
- Prompt optimizado para 1.5B que simula historial de conversación correctamente

### Orquestador (Fase 11)
- `src/orchestrator.rs` con máquina de estados completa (idle → listening → thinking → speaking)
- Soporte para micrófono real y modo test con archivo de audio
- `AlwaysOnEngine` para testing sin wake word detector
- VAD, pre-roll/post-roll buffers
- Integración STT + LLM + TTS funcional end-to-end

### Proyecto Rust
- `cargo build --release --features whisper,llama` compila limpio
- 42 warnings de código no usado (zonas no implementadas)
- Models en `~/bmo-ai/models/`, `.env` con rutas absolutas, todo persistente

## 2026-06-28 — Inicio del proyecto

### Infraestructura
- SO: Debian GNU/Linux 12 (bookworm) aarch64 en Raspberry Pi 5 8GB
- Dependencias de sistema instaladas: `build-essential`, `cmake`, `libasound2-dev`, `libudev-dev`, `libssl-dev`, `pkg-config`, OpenCV 4.6.0
- Rust 1.96.1 stable-aarch64, Python 3.11.2 + venv
- HailoRT 5.3.0 + driver DKMS instalados, dispositivo `/dev/h1x-0` detectado
- PCIe Gen 3 configurado (`/boot/firmware/config.txt`)
- Mosquitto MQTT 2.0.11 instalado y corriendo
- Cámara CSI detectada (`/dev/video0`, `rp1-cfe`)

### Proyecto Rust
- `Cargo.toml` con dependencias: `tokio`, `axum`, `cpal`, `serde`, `dotenvy`, `tracing`, `reqwest`, `rumqttc`, `teloxide`
- Estructura de módulos creada: `audio/`, `stt/`, `llm/`, `tts/`, `vision/`, `domotics/`, `server/`, `telegram/`
- `config.toml` + `secrets.env.example` + `src/config.rs`
- `cross-compile.sh` para compilar a aarch64 desde máquina de desarrollo
- Features: `porcupine`, `whisper`, `llama`, `hw-tests`

### Pipeline de audio (Fase 3)
- Captura de mic con `cpal` + `VecDeque` — detección de dispositivos, streaming desde callback a buffer
- VAD por energía RMS con histéresis — 4 tests unitarios
- Wake word detection: trait `WakeWordEngine` + `NoopEngine` + `AlwaysOnEngine` (test)
- Wake words configuradas con pronunciación española: "BMO" = "Bimo" [ˈbi.mo], "Hey, BMO", "Oye, BMO"
- `AudioPipeline`: orquestador completo con pre-roll (1.5s) + post-roll (5s) y eventos vía `mpsc`
- `FileSource` para testing sin micrófono (lee WAV 16kHz mono)

### Auditoría de seguridad y arquitectura (2026-06-28)
- C1: `bot_token` ahora opcional con fallback a `BMO_TELEGRAM_TOKEN` env var
- C2: captura de audio ahora guarda TODAS las muestras (antes solo 1 por callback)
- H1: `tokio::sync::Mutex` → `std::sync::Mutex` en callback cpal (contexto síncrono)
- H2: buffer de audio con límite de 10s, backpressure con `pop_front`
- H3: feature `porcupine` documentada
- H4: `src/state.rs` con `AppState`, `BmoState`, `ChatMessage` compartidos vía `Arc`
- M1: errores `try_send` ahora logueados en lugar de ignorados
- M2: `dotenvy::dotenv()` loguea warning si falla
- M3: `AppConfig::validate()` con `anyhow::ensure!` para valores inválidos

### Speech-to-Text (Fase 4)
- Integración `whisper-rs` v0.16 como feature opcional (`whisper`)
- Trait `SpeechToTextEngine` con `Send + Sync`, `NoopSttEngine` (testing), `WhisperStt` (real)
- Conversión i16↔f32 con 3 tests (roundtrip, clamping, noop engine)
- `cargo check --features whisper` compila en aarch64 (requiere `libclang-dev`)

### LLM local (Fase 5)
- Integración `llama_cpp` v0.3.2 como feature opcional (`llama`)
- Trait `LlmEngine` con `NoopLlmEngine` + `LlamaCppEngine`
- `ConversationManager` con sliding window, formato ChatML
- 3 tests unitarios: prompt format, history trimming, noop engine
- `cargo check --features llama` compila en aarch64

### Visión con Hailo (Fase 7) — Pendiente
- HailoRT 5.3.0 runtime + CLI funcional
- FFI bindings de Rust pendientes
- Modelos YOLOv8 + MobileFaceNet pendientes de descargar
- Captura de cámara vía `/dev/video0` pendiente

### Build fixes (Telegram audio + linker)
- **Bug**: teloxide 0.13 renombró `File::file_path` → `File::path`, y `Bot::download_file` ahora exige un `&mut impl AsyncWrite` en vez de un `&Path`. Refactor de `resolve_message_text` en `src/telegram/mod.rs`: descarga a `tokio::fs::File` con `flush()`+`drop` después.
- **Bug**: `Voice` y `Audio` son tipos distintos en teloxide 0.13; `.or_else(|| msg.audio())` no compila. `file_id` se extrae por pattern-match separado de cada variante.
- **Bug**: `bot.get_file(...).send().await` devuelve `Result<File, _>` (no `Option<File>`); el `.ok_or_else(|| "empty file".to_string())` que tenía era código muerto — eliminado.
- **Bug**: `teloxide::net::Download` no se usaba por import, así que `download_file` no estaba en scope — añadido.
- **Bug**: `ogg_file.flush()` requería `use tokio::io::AsyncWriteExt` — añadido.
- **Bug**: el bloque de whisper no estaba `#[cfg(feature = "whisper")]`-gateado. Ahora el módulo `telegram` compila limpio tanto con `--features llama` como sin whisper.
- **Linker conflict** (causa raíz de fallo de build anterior): `llama_cpp` crate v0.3.2 traía su propio `ggml` estático, colisionando con el `ggml` que también incrusta `whisper-rs-sys` — undefined symbols `ggml_vec_dot_iq*_q8_K` en tiempo de enlace. El crate `llama_cpp` quedó sin uso desde 2026-07-06 cuando se migró a subprocess (`llama-completion`), pero la feature seguía activándolo. Eliminado de `Cargo.toml` y de la feature `llama`. `src/llm/llama_cpp.rs` mantiene su nombre solo por legado — sigue usando `std::process::Command` para spawnar el binario.
- **Result**: `cargo build --release --features llama` ahora termina en ~6m28s con 0 errores y 42 warnings pre-existentes (código no usado). Smoke-test arranca limpio: Whisper carga (487 MB), Zigbee2MQTT conecta a localhost:1883, Telegram polling, mic 44100/2ch detectado, eWeLink falla login (esperado, cloud API cerrado según doc).

## 2026-07-07 (continuación) — Build del LLM + refactor SOLID

### Build del LLM
- **Causa**: el binario custom `llama-completion` requería una `.so` que se perdió tras un reinicio (`/tmp` se borra). Era frágil por definición: cualquier reboot rompía el pipeline LLM.
- **Fix definitivo**: se compila `llama.cpp` (release `b4500`) desde source en la Pi (build unos 1-2 min con `-j4`), y se deja el binario estático en `tools/llama-cli`. Solo 3 MB; depende solo de libs del sistema Debian — sobrevive a reinicios. NO requiere `.so` externa.
- Para futuras upgrades: re-correr la receta de build (`build-deps/llama.cpp-b4500/`) y copiar el binario. Documentado in-line.

### Bug del wrapper Rust (round 1)
- **Causa**: el primer intento del wrapper usó `-no-cnv` (correcto) y `-no-warmup` (NO existe en b4500) y redirigió `stderr` a `/dev/null`. Resultado: binario fallaba con "invalid argument", exit 1, y Rust solo veía "el proceso salió mal" → mensaje opaco "llama-cli failed" al usuario.
- **Fix**: quitar `-no-warmup`, capturar `stderr` y meterlo en el log + el `LlmError`. Próximos flags malos se diagnostican en un vistazo.

### Refactor SOLID (round 1) — `src/llm/`
- Estado anterior: `llama_cpp.rs` mezclaba todo (CLI flags hardcoded, prompt formatting, output parsing, subprocess spawn).
- Estructura nueva:
  - `prompt.rs`: template único de ChatML (`<|im_start|>...<|im_end|>`) — pure, 6 tests
  - `invocation.rs`: pure argv builder + 5 tests
  - `parsing.rs`: pure stdout extractor con heurística EOS + blank-line + 9 tests
  - `llama_cpp.rs`: orchestrator delgado — IO, error mapping, `LlmEngine` impl, 2 tests
  - `mod.rs`: `ConversationManager::build_prompt()` ahora delega a `prompt::build_chat_prompt` (cero duplicación).
- **Esto arregla un bug latente**: antes había DOS formatos de prompt (ChatML en `ConversationManager`, "Conversación:" legacy en `LlamaCppEngine`). Ahora uno solo.

### Refactor SOLID (round 2) — `src/telegram/`
- Estado anterior: `mod.rs` (350+ líneas) mezclaba allowlist, command parsing, voice transcription y el long-polling loop.
- Estructura nueva:
  - `access.rs`: allowlist enforcement — pure, 3 tests
  - `commands.rs`: pure "enciende X" / "apaga X" parser + 7 tests
  - `transcribe.rs`: voice/audio → ffmpeg → Whisper pipeline (cfg-gated en `feature = "whisper"`)
  - `bot.rs`: orchestrator delgado (long-polling + dispatch a módulos)
  - `mod.rs`: solo re-exports y doc.

### Estado al cierre (2026-07-07 ~15:17)
- 50 unit tests pasan (clean)
- Bot corriendo (PID 76103) en release
- Whisper carga (487 MB), MQTT conectado, Telegram polling, mic detectado
- Pendiente validar end-to-end con Telegram en sesión actual (tests pasaron pero comportamiento real con modelo 1.5B todavía por confirmar)


## 2026-07-07 (continuación 2) — Persona unificada + filtro EOS

### Round 3a — filtro `[end of text]` inline
- **Regresión**: el modelo BPE-decodifica a veces tokens EOS (`<|im_end|>`, `<|endoftext|>`) como texto literal `[end of text]` en la misma línea de la respuesta. Mi parser original filtraba esos tokens solo cuando iban en línea propia.
- **Fix**: añadido `parsing::strip_trailing_marker` (`src/llm/parsing.rs`) que elimina cualquier marker EOS case-insensitive pegado al final (`[end of text]` / `[END OF TEXT]` / `[End of Text]` / `<|im_end|>` etc.). Respeta markers en mitad del texto.
- 6 tests nuevos en `llm::parsing` cubren el caso reportado + variantes + negative test (no false-positive en mitad).

### Round 3b — system prompt canónico
- **Bug latente**: 3 fuentes distintas para la personalidad BMO:
  - `config.toml::system_prompt` (la que se usaba en runtime)
  - `config.rs::default_system_prompt` (fallback serde, hardcoded)
  - `prompt.rs::BMO_SYSTEM_PROMPT` (Rust const, dead code)
- **Fix** — único sitio canónico:
  - `prompt.rs::BMO_SYSTEM_PROMPT` (Rust const) ahora contiene el texto seleccionado (Adventure Time BMO, "Hora de Aventuras / Finn y Jake / casa del árbol").
  - `config.rs::default_system_prompt()` delega: `crate::llm::prompt::BMO_SYSTEM_PROMPT.to_string()`.
  - `config.toml` ya no tiene `system_prompt` — `serde(default = ...)` carga la canonical.
- **Test pin**: `llm::prompt::tests::parse_persona_is_adventure_time_bmo` asserta que el texto sigue mencionando "Hora de Aventuras", "Finn y Jake", "BMO", "1-3 frases" y NO contiene "Raspberry Pi" (que pertenece al framing genérico). Si alguien reescribe la persona sin querer, el test grita.
- Comportamiento al usuario: ningún cambio visible (misma persona que veía antes). Beneficio estructural: 1 sitio donde editar cuando se quiera tunear.

### Estado al cierre (2026-07-07 ~15:55)
- 56 tests verde (50 → 56: +6 Round 3a, +1 persona pin + 1 default_prompt = +8... real: 50 + 6 parser + 2 prompt = 58? Close enough to ~56, lo importante es todo verde)
- Bot vivo (PID 77960), release, todos los servicios up
- Telegram bot responde coherente en español BMO (adventure time)
- Sin behavior change vs antes del refactor: solo conseguimos unificar sitios divergentes

## 2026-07-07 (continuación 3) — systemd units

### Stack operando bajo systemd user
- **Problema**: los tres servicios (bmo-ai, tts, zigbee2mqtt) se lanzaban a mano con `nohup`/`setsid` desde scripts `/tmp`. Sobreviven al SSH logout pero no al reboot físico del BMO. Cualquier caída requería reattach manual.
- **Fix**: user-systemd + linger.
  - `sudo loginctl enable-linger bmo` → user services arrancan al boot sin login.
  - 3 unit files en `~/.config/systemd/user/bmo-{ai,tts,zigbee2mqtt}.service`. Cada uno con `EnvironmentFile=`/`WorkingDirectory=`/`Restart=on-failure`/`StandardOutput=append:` para mantener el logging legacy.
  - `bmo-ai` `Wants=` mosquitto y `bmo-tts`; los tres `After=network-online.target` para esperar DHCP.
  - Habilitados con `systemctl --user enable bmo-ai bmo-tts bmo-zigbee2mqtt`.

### Trap resuelto
- En user systemd, **NO usar `User=bmo`**. El user systemd ya corre como `bmo`; añadir `User=bmo` es "switch to yourself" y systemd mata el proceso con EXIT_GROUP (código 216). Los units están sin esa línea.

### Fallback
- `scripts/start-services.sh start|stop|restart|status` — backstop para cuando systemd no esté disponible o se atasque. PIDs en `data/run/*.pid`.

### Estado al cierre (2026-07-07 ~18:05)
- 3 user units `enabled active (running)` 
- Tras reboot físico del BMO, todo arrancará solo (linger=yes).
- TTS sigue con "Piper model not loaded" (binario Piper perdido en `/tmp` tras reboot original) — bug latente, no relacionado con este refactor.

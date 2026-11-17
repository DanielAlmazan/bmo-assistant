# BMO · asistente de casa

BMO es un asistente para casa que corre entero en una Raspberry Pi 5, sin
nube para lo importante:

- **Voz**: le hablas («Bimo, enciende la luz del salón»), entiende las
  órdenes de forma determinista y deja la conversación libre a un LLM local.
  Responde con voz (Piper) y con una cara animada en la pantalla.
- **Domótica**: luces, enchufes e interruptores por Zigbee2MQTT, estancias,
  rutinas con horarios y disparadores, todo editable desde la web.
- **Cámara**: directo, 72 h de grabaciones y avisos por Telegram cuando
  aparece un gato (detección en el NPU Hailo).
- **Telegram**: el mismo asistente por texto y notas de voz.

Es un único binario en Rust (`bmo-ai`) con unos cuantos procesos auxiliares.
La arquitectura está descrita en [CLAUDE.md](CLAUDE.md).

> **Estado:** funciona a diario en una casa, pero hoy está pensado para esa
> casa: solo habla **español**, la palabra de activación es «Bimo» y parte
> del hardware se da por hecho. Se está haciendo genérico y traducible poco a
> poco; las limitaciones actuales están al final.

## Hardware

| Pieza | ¿Hace falta? | Para qué |
|---|---|---|
| Raspberry Pi 5 (8 GB) con Raspberry Pi OS (bookworm) | Sí | Todo |
| Micrófono USB | Sí, para la voz | Probado con ReSpeaker XVF3800 (canal 1 = haz ASR) |
| Altavoz | Sí, para la voz | HDMI o cualquier salida de PipeWire |
| Raspberry Pi AI HAT+2 (Hailo-10H) | No | LLM rápido y detección de gatos |
| Cámara CSI (p. ej. OV5647) | No | Directo, grabaciones y avisos |
| Pantalla HDMI táctil con labwc | No | La cara a pantalla completa |
| Adaptador Zigbee (p. ej. Sonoff ZBDongle-P/E) | No | Domótica |

Sin Hailo, el LLM va en la CPU (más lento: varios segundos por respuesta).
Las órdenes de domótica no usan el LLM, así que siguen siendo inmediatas.

## Instalación

Los pasos dan por hecho que el proyecto vive en `~/bmo-ai`; puede estar en
cualquier carpeta.

### 1. Paquetes del sistema

```bash
sudo apt install ffmpeg pipewire-bin wireplumber pulseaudio-utils \
  python3-venv curl unzip mosquitto fonts-dejavu-core
# Cámara y visión:
sudo apt install rpicam-apps gstreamer1.0-libcamera gstreamer1.0-plugins-base gstreamer1.0-plugins-good
# Cara en la pantalla:
sudo apt install labwc wlopm
```

Para el Hailo, instala HailoRT 5.3 y el driver del AI HAT+2 según la
documentación de Raspberry Pi y Hailo.

### 2. Código

```bash
git clone https://github.com/DanielAlmazan/bmo-assistant.git ~/bmo-ai
cd ~/bmo-ai
```

### 3. Compilar

Compilar en modo release en la Pi es muy lento; lo práctico es hacerlo en un
PC Linux x86_64 con Podman o Docker y copiar el binario:

```bash
# En el PC, con una copia del repositorio:
deploy/cross/build.sh --deploy usuario@raspberrypi:~/bmo-ai          # bmo-ai
deploy/cross/build.sh face --deploy usuario@raspberrypi:~/bmo-ai     # la cara
```

Por defecto compila con `llama,hailo-vision,hailo-llm`. Sin Hailo:
`BMO_FEATURES=llama deploy/cross/build.sh …`. Las features están descritas
en [CLAUDE.md](CLAUDE.md#build-test-deploy).

### 4. Modelos y binarios externos

```bash
scripts/download-models.sh            # Whisper y Piper (imprescindibles)
scripts/download-models.sh llm        # LLM para la CPU (~2 GB)
scripts/download-models.sh all        # todo, también FunctionGemma y Vosk
```

Aparte:

- **llama.cpp** (motor de la CPU): compila `llama-cli` (probado con la
  versión b4500) y déjalo en `tools/llama-cli`.
- **Hailo**: los modelos `.hef` (Qwen2-1.5B-Instruct-Function-Calling-v1 y
  yolov8s) se descargan del Hailo Developer Zone a `models/hailo/`, y el
  puente se compila con CMake en `tools/hailo-bmo-bridge/`. Detalles en
  [docs/hailo-llm-plan.md](docs/hailo-llm-plan.md).

Nada de esto puede vivir en `/tmp`: se borra en cada reinicio.

### 5. Entornos de Python

```bash
python3 -m venv scripts/venv_tts
scripts/venv_tts/bin/pip install -r scripts/requirements-tts.txt
```

La palabra de activación con OpenWakeWord necesita Python 3.11
(`scripts/requirements-wakeword.txt`); ver [docs/voz-local.md](docs/voz-local.md).

### 6. Configuración

```bash
cp .env.example .env && chmod 600 .env   # secretos y valores de tu casa
```

- **`.env`**: token del bot de Telegram y quién puede usarlo, motor del LLM,
  micrófono que graba la cámara… Cada variable está explicada en el archivo.
- **`config.toml`**: tu ubicación en `[weather]` (por defecto Alicante),
  el micrófono en `[audio]` y la palabra de activación en `[wake_word]`.

### 7. Servicios

```bash
scripts/install-units.sh --with camera,face,hdmi-sink   # quita lo que no tengas
systemctl --user daemon-reload
systemctl --user enable --now bmo-ai bmo-tts            # y los que hayas instalado
loginctl enable-linger "$USER"                          # que arranquen sin iniciar sesión
```

`install-units.sh --dry-run` enseña qué cambiaría sin tocar nada.
`scripts/bmo-services.sh {start|stop|restart|status}` controla los servicios de
BMO de una vez, y los logs quedan en `data/logs/`.

### 8. Zigbee (opcional)

Instala [Zigbee2MQTT](https://www.zigbee2mqtt.io) aparte (por defecto en
`~/zigbee2mqtt`), parte de la plantilla
[deploy/zigbee2mqtt/configuration.yaml](deploy/zigbee2mqtt/configuration.yaml)
y añade su servicio con `scripts/install-units.sh --with zigbee` (usa la
carpeta de `Z2M_DIR`).

### 9. Primer uso

Abre `http://<la-pi>:8080` desde la propia Pi o a través de un túnel:

- **/dispositivos**: estancias y dispositivos, con sus nombres y alias.
- **/rutinas**: rutinas al estilo de la app de Alexa.
- **/ajustes**: detección y avisos de gatos, pantalla, voz.

El servidor solo escucha en `127.0.0.1` y **no tiene usuarios ni contraseña**.
Para usarlo desde fuera, publícalo con algo que ponga autenticación delante,
como [Tailscale Serve](https://tailscale.com/kb/1312/serve).

## Limitaciones actuales

- Solo en español: respuestas, órdenes, web y cara.
- La palabra de activación solo puede ser «Bimo» (y «Hey/Oye Bimo»).
- La cámara tiene que ser CSI (`rpicam`) y la detección de gatos necesita el Hailo.
- Si falta el modelo de Whisper o del LLM configurado, `bmo-ai` no arranca.
- La salida de audio da por hecho el sink `hdmi_stereo` en algunos sitios.

## Licencia

El código de este repositorio se distribuye bajo cualquiera de estas dos
licencias, a tu elección:

- MIT ([LICENSE-MIT](LICENSE-MIT))
- Apache 2.0 ([LICENSE-APACHE](LICENSE-APACHE))

Salvo que digas lo contrario, cualquier contribución que envíes para
incluirla en el proyecto se acepta bajo esas mismas dos licencias, sin
condiciones adicionales.

No cubre lo que no es de este proyecto:

- **BMO** y Hora de Aventuras son marcas y personajes de Cartoon Network. Este
  es un proyecto de aficionados sin relación con sus dueños.
- **Los modelos** (Whisper, Piper y sus voces, Qwen, FunctionGemma, Vosk,
  Hailo) no están en el repositorio: cada uno tiene su propia licencia, que
  aceptas al descargarlo. Algunos no permiten uso comercial.
- **La fuente Doto** (`crates/bmo-face-display/fonts/`) es de The Doto Project
  Authors, bajo SIL Open Font License 1.1 ([OFL.txt](crates/bmo-face-display/fonts/OFL.txt)).

## Documentación

- [CLAUDE.md](CLAUDE.md): arquitectura y reglas del código.
- [AGENTS.md](AGENTS.md): hardware y restricciones (en parte desactualizado).
- [CHANGELOG.md](CHANGELOG.md): historia de cambios.
- [docs/](docs/): notas de diseño y sesiones.

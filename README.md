# bmo-assistant

**BMO** is a home assistant that runs entirely on a Raspberry Pi 5, with no cloud
for anything that matters:

- **Voice**: you talk to it («Bimo, enciende la luz del salón»). Commands are
  understood deterministically; free conversation goes to a local LLM. It
  answers with a voice (Piper) and an animated face on the screen.
- **Home automation**: lights, plugs and switches through Zigbee2MQTT or a
  Matter bridge (which can stay shared with Alexa), rooms, and routines with schedules and triggers, all editable from the web UI.
- **Camera**: live view, 72 h of recordings and Telegram alerts when a cat
  shows up (detection on the Hailo NPU).
- **Telegram**: the same assistant by text and voice notes.

It is a single Rust binary (`bmo-ai`) plus a few helper processes. The
architecture is described in [docs/architecture.md](docs/architecture.md).

> **Status:** it runs every day in one home, but today it is built for that
> home: it only speaks **Spanish**, the wake word is «Bimo», and some of the
> hardware is assumed. It is being made generic and translatable step by
> step; the current limitations are listed at the end.

## Hardware

| Part | Required? | What for |
|---|---|---|
| Raspberry Pi 5 (8 GB) with Raspberry Pi OS (bookworm) | Yes | Everything |
| USB microphone | Yes, for voice | Tested with a ReSpeaker XVF3800 (channel 1 = ASR beam) |
| Speaker | Yes, for voice | HDMI or any PipeWire output |
| Raspberry Pi AI HAT+2 (Hailo-10H) | No | Fast LLM and cat detection |
| CSI camera (e.g. OV5647) | No | Live view, recordings and alerts |
| HDMI touch screen with labwc | No | The full-screen face |
| Zigbee adapter (e.g. Sonoff ZBDongle-P/E) | No | Home automation |
| Matter bridge (e.g. Sonoff ZBBridge-U) | No | Home automation, shared with Alexa |

Without the Hailo, the LLM runs on the CPU (slower: several seconds per
answer). Home automation commands don't use the LLM, so they stay instant.

## Installation

The steps assume the project lives in `~/bmo-assistant`; any folder works.

### 1. System packages

```bash
sudo apt install ffmpeg pipewire-bin wireplumber pulseaudio-utils \
  python3-venv curl unzip mosquitto fonts-dejavu-core
# Camera and vision:
sudo apt install rpicam-apps gstreamer1.0-libcamera gstreamer1.0-plugins-base gstreamer1.0-plugins-good
# Face on the screen:
sudo apt install labwc wlopm
```

For the Hailo, install HailoRT 5.3 and the AI HAT+2 driver following the
Raspberry Pi and Hailo documentation.

### 2. Code

```bash
git clone https://github.com/DanielAlmazan/bmo-assistant.git ~/bmo-assistant
cd ~/bmo-assistant
```

### 3. Build

Release builds on the Pi are very slow; the practical way is to build on an
x86_64 Linux PC with Podman or Docker and copy the binary over:

```bash
# On the PC, in a copy of the repository:
deploy/cross/build.sh --deploy user@raspberrypi:~/bmo-assistant          # bmo-ai
deploy/cross/build.sh face --deploy user@raspberrypi:~/bmo-assistant     # the face
```

It builds with `llama,hailo-vision,hailo-llm` by default. Without a Hailo:
`BMO_FEATURES=llama deploy/cross/build.sh …`. The features are described in
[docs/architecture.md](docs/architecture.md#build-test-deploy).

### 4. Models and external binaries

```bash
scripts/download-models.sh            # Whisper and Piper (required)
scripts/download-models.sh llm        # LLM for the CPU (~2 GB)
scripts/download-models.sh all        # everything, including FunctionGemma and Vosk
```

Separately:

- **llama.cpp** (CPU engine): build `llama-cli` (tested with release b4500)
  and put it in `tools/llama-cli`.
- **Hailo**: the `.hef` models (Qwen2-1.5B-Instruct-Function-Calling-v1 and
  yolov8s) come from the Hailo Developer Zone into `models/hailo/`, and the
  bridge is built with CMake in `tools/hailo-bmo-bridge/`. Details in
  [docs/hailo-llm-plan.md](docs/hailo-llm-plan.md).

None of this may live in `/tmp`: it is wiped on every reboot.

### 5. Python environments

```bash
python3 -m venv scripts/venv_tts
scripts/venv_tts/bin/pip install -r scripts/requirements-tts.txt
```

The OpenWakeWord wake word needs Python 3.11
(`scripts/requirements-wakeword.txt`); see [docs/voz-local.md](docs/voz-local.md).

### 6. Configuration

```bash
cp .env.example .env && chmod 600 .env   # secrets and your home's values
```

- **`.env`**: Telegram bot token and who may use it, your location for the
  weather (`BMO_WEATHER_*`), LLM engine, the microphone the camera records…
  Every variable is explained in the file.
- **`config.toml`**: shared defaults (tracked in git), the microphone in
  `[audio]` and the wake word in `[wake_word]`. Anything personal goes in
  `.env`, which overrides it.

### 7. Services

```bash
scripts/install-units.sh --with camera,face,hdmi-sink   # drop what you don't have
systemctl --user daemon-reload
systemctl --user enable --now bmo-ai bmo-tts            # plus the ones you installed
loginctl enable-linger "$USER"                          # start them without logging in
```

`install-units.sh --dry-run` shows what would change without touching
anything. `scripts/bmo-services.sh {start|stop|restart|status}` controls all
of BMO's services at once, and the logs go to `data/logs/`.

### 8. Zigbee (optional)

Install [Zigbee2MQTT](https://www.zigbee2mqtt.io) separately (`~/zigbee2mqtt`
by default), start from the template
[deploy/zigbee2mqtt/configuration.yaml](deploy/zigbee2mqtt/configuration.yaml)
and add its service with `scripts/install-units.sh --with zigbee` (it uses
the folder in `Z2M_DIR`).

### 9. Matter (optional)

BMO can be one more controller of a Matter device or bridge, next to Alexa
or any other: Matter lets several controllers share it, and both see every
change. The controller is
[python-matter-server](https://github.com/home-assistant-libs/python-matter-server),
run in a container (podman or docker):

```bash
scripts/install-units.sh --with matter --enable   # bmo-matter.service
```

Open a Matter pairing window in the device's app (for the ZBBridge-U:
eWeLink → the bridge → «Matter») and pair it with the code it shows:

```bash
docker exec -i bmo-matter python3 - commission <code> < scripts/matter_ctl.py
docker exec -i bmo-matter python3 - nodes < scripts/matter_ctl.py   # list
```

Its devices then show up in Casa (`/dispositivos`), named by the bridge's
labels; give them your own names on each device's page. `[matter] url` in `config.toml` points BMO at the
controller; set `BMO_MATTER_INTERFACE` in `.env` if the LAN is not `eth0`.

### 10. First steps

Open `http://<the-pi>:8080` on the Pi itself or through a tunnel:

- **BMO** (`/`): his face and the chat.
- **Casa** (`/dispositivos`): devices by room; tap to switch, «⋯» for names, kind and room.
- **Rutinas** (`/rutinas`): routines in the style of the Alexa app.
- **Cámaras** (`/live`, `/review`, `/camaras`): live view, recordings, cat alerts.
- **Ajustes** (`/ajustes`): theme, voice, BMO's screen.

The web app lives in `web-app/` (Svelte). It is committed already built in
`web/app/`; after changing it, run `pnpm install && pnpm build` there.

The server only listens on `127.0.0.1` and **has no users or password**. To
use it from outside, publish it through something that puts authentication
in front, such as [Tailscale Serve](https://tailscale.com/kb/1312/serve).

## Current limitations

- Spanish only: replies, commands, web UI and face.
- The wake word can only be «Bimo» (and «Hey/Oye Bimo»).
- The camera has to be CSI (`rpicam`), and cat detection needs the Hailo.
- If the configured Whisper or LLM model is missing, `bmo-ai` won't start.
- Some places assume the audio output is the `hdmi_stereo` sink.

## License

The code in this repository is licensed under either of these, at your option:

- MIT ([LICENSE-MIT](LICENSE-MIT))
- Apache 2.0 ([LICENSE-APACHE](LICENSE-APACHE))

Unless you explicitly state otherwise, any contribution you submit for
inclusion in the project is licensed under both, without any additional
terms or conditions.

It does not cover what isn't this project's:

- **BMO** and Adventure Time are trademarks and characters of Cartoon
  Network. This is a fan project with no affiliation with their owners.
- **The models** (Whisper, Piper and its voices, Qwen, FunctionGemma, Vosk,
  Hailo) are not in the repository: each has its own license, which you
  accept when you download it. Some don't allow commercial use.
- **The Doto font** (`crates/bmo-face-display/fonts/`) belongs to The Doto
  Project Authors, under the SIL Open Font License 1.1
  ([OFL.txt](crates/bmo-face-display/fonts/OFL.txt)).

## Documentation

- [docs/introduccion.md](docs/introduccion.md): why BMO exists and how it is built, with photos (in Spanish).
- [docs/architecture.md](docs/architecture.md): architecture and code rules.
- [AGENTS.md](AGENTS.md): hardware and constraints (partly out of date).
- [CHANGELOG.md](CHANGELOG.md): change history.
- [docs/](docs/): design and session notes (in Spanish).

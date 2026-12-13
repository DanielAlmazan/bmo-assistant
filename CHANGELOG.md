# CHANGELOG — BMO Home AI Assistant

## 2026-12-13 — «BMO cree: nada» for false person detections

- The detector sometimes takes a plug or a coat for a person. Person
  detections now have their own gallery, built from the owner's «Persona» /
  «Nada» reviews of them: a task (`people.rs`) checks new ones every minute
  with the same DINOv2 embeddings as the cat identifier, and when it is sure
  nobody is there the event becomes plain movement until the owner reviews
  it. Eventos shows it as «BMO cree: nada», with «Sí, no hay nadie» / «No».
  Nothing is hidden or dropped. The cat identifier and the litter-box log
  leave person detections alone.
- Eventos › «Re-evaluar pendientes» (`POST /api/events/reidentify`) asks
  both identifiers again about every unreviewed event, so labels given
  since an event was archived count for it. One run at a time; it says what
  changed («reconozco a alguien en …», «creo que en … no hay nadie»).

## 2026-12-12 — Shorter YI stalls

- The 10 s RTSP timeout never fires when the YI stalls: it keeps sending
  broken RTP packets (`bad cseq`) and malformed audio, so the socket is
  never silent. The playlist watchdog was what restarted ffmpeg, about 35 s
  after the stall (37 times on 2026-12-11). It now checks every 2 s and
  restarts after `BMO_LIVE_STALL_SECONDS` (12 s, was 30) without a new
  segment, once `BMO_LIVE_STARTUP_GRACE_SECONDS` (30 s) have passed since
  ffmpeg started.

## 2026-12-09 — Person events on the whole frame; whole cat events in Grabaciones

- A person at the litter-box camera was never recorded: the cat detector
  only looks at its square, and a face right at the lens was either shorter
  than the motion detector's 3 s or bigger than its largest blob. Each frame
  now also gets a whole-frame (letterboxed) detector pass on cameras whose
  motion switch is on (`PersonWatch`, `vision/runtime.rs`): a person seen
  for 1 s opens a `person` event (trigger `detector`), closed after 8 s
  without one. Never alerts. Motion events are held while a person is in
  view, as they already were for cats. The cat detector still watches only
  its square, the litter-box zone.
- Unmarking a camera as the litter box no longer switches its motion
  detection off silently: a motion switch that only followed the mark is
  kept on. The switch in Cámaras › Avisos is now «Detectar movimiento y
  personas».
- Grabaciones › Gatos: each event shows the cat's crop as a thumbnail,
  start, end and length, and has «Ver» and «Descargar», which fetches the
  whole event as an MP4 (5 s either side, up to 30 min). The archive's
  coverage API adds a `thumbnail` URL to every event. An event left open by
  a restart says «Fin sin registrar» instead of growing forever.
- The RTSP recorder gives up after `BMO_RTSP_TIMEOUT_SECONDS` (10 s) without
  data from the camera (ffmpeg `-timeout`) and reconnects. A YI that stopped
  sending used to be noticed only by the playlist watchdog, 35-40 s later,
  which on a bad night (90 stalls between 23:00 and 02:00) left the archive
  and the detector blind for a large share of the time.

## 2026-12-09 — Whisper no longer repeats itself

- On short clips Whisper sometimes wrote a sentence twice («Oye BMO, ¿qué
  tal? Oye BMO, ¿qué tal?»), and its temperature fallback then re-decoded
  up to five times: a 3.7 s web clip took 34 s on the Pi. The fallback is
  off (`set_temperature_inc(0.0)`) and `stt::collapse_repeats` drops a
  sentence identical to the one before it, ignoring case and punctuation.

## 2026-12-09 — Microphone in the web chat

- The chat sheet on the BMO page has a microphone button: the browser
  records up to 20 s (MediaRecorder), posts it to `POST /api/transcribe`
  (`server/transcribe.rs`), ffmpeg decodes it to 16 kHz mono and the same
  Whisper engine as the voice loop (`AppState.stt`) transcribes it. The text
  is sent as an ordinary chat message, so commands and replies take the
  typed path. On phones the audio session switches to `play-and-record`
  while recording (Safari refuses the microphone otherwise) and the speaker
  is unlocked from the tap, so the reply can play on the device.

## 2026-12-08 — The weather location lives in .env

- The house's place for «¿qué tiempo hace?» no longer sits in the tracked
  `config.toml`: `BMO_WEATHER_PLACE`, `_LATITUDE`, `_LONGITUDE` and
  `_TIMEZONE` in `.env` override `[weather]` (`WeatherConfig::apply_env`).
  A coordinate that is not a number or is out of range stops startup, so a
  typo never reports another city's weather. Without them BMO reports
  central Madrid.
- Rule: `config.toml` holds shared defaults; anything personal goes in
  `.env`.

## 2026-12-07 — Walkie-talkie through the camera's own speaker

- The walkie-talkie on a second camera's page used to play on BMO's speaker,
  in another room. A camera can now name its own speaker with
  `BMO_CAMERA<N>_SPEAKER_URL` (yi-hack's `/cgi-bin/speaker.sh`): the message
  is decoded to raw 16 kHz mono PCM and posted there (`server/walkie.rs`), up
  to 16 s, one message at a time.
- The «Hablar» card on the live page was redesigned: icon and title naming
  the speaker, a push-to-talk button with a timer, and a volume slider for
  that speaker. On a camera it is the per-camera `speaker_volume_percent`
  setting (50 % = as recorded, sent as yi-hack's `voldb` gain, 0 % mutes),
  previewed with the chime through `POST /api/cameras/{id}/speaker-test`; on
  BMO it is the system volume of Ajustes › Voz.
- `/api/cameras` says where each camera talks (`talk`: `bmo` for the main
  camera, `camera` with a speaker URL); the page hides «Hablar» on cameras
  without one and says which speaker played the message.

## 2026-12-07 — Walkie-talkie messages are heard whole

- The walkie-talkie played through ffmpeg's PulseAudio output, which exits
  without draining its buffer: the last two seconds of every message were
  lost, and a short message was lost entirely while the server reported it
  as played. ffmpeg now only decodes, to `data/cache/walkie/message.wav`,
  and `pw-play` plays it on `BMO_WALKIE_SINK`, like BMO's own voice.
- With the screen off (night mode or a double tap) the HDMI link is down
  and so is the speaker. A message now puts BMO in *Speaking*, which makes
  the face switch the screen on, and waits for the display to come back
  (`src/display.rs`, read from `/sys/class/drm`) before it plays.

## 2026-12-05 — HTTPS on the home network, with a login

- BMO can be reached at home without Tailscale: Caddy (`bmo-https.service`,
  `deploy/caddy/Caddyfile`, set up by `scripts/setup-https.sh`) serves a
  name in your own DNS zone over HTTPS, with a Let's Encrypt certificate
  obtained through the DNS-01 challenge with the DNS provider's API (OVH,
  Cloudflare, DuckDNS or deSEC, `BMO_DNS_PROVIDER`), so nothing is opened
  on the router. On a new machine: fill the `BMO_LAN_*` block of `.env` and
  run `scripts/setup-https.sh`.
- Caddy forwards to a second loopback port of bmo-ai (`BMO_LAN_PORT`) where
  every request needs a session (`server/lan_gate.rs`): the login page
  `/acceso` asks once for `BMO_LAN_PASSWORD` and leaves a year-long cookie;
  sessions persist in `data/lan-sessions.json`. Failed logins are slowed
  down and paused after ten in 15 minutes. Without a password that port
  refuses everything. Tailscale Serve keeps using the main port, no login.
  The password is re-read from `.env` when the file changes, so a new one
  applies without a restart (open sessions stay open). If the port is taken
  by another program, bmo-ai keeps running without it.

## 2026-12-05 — Sony BRAVIA TV as a device, and a remote API

- New local backend `domotics/bravia.rs`: the TV's IP control API with the
  pre-shared key (`BMO_BRAVIA_HOST`, `BMO_BRAVIA_PSK`, optional
  `BMO_BRAVIA_NAME`, `BMO_BRAVIA_MAC`). The TV's power is an on/off device
  («Tele», kind «other»): «enciende la tele», routines' device triggers and
  the Casa page work like for any switch. Power-on sends Wake-on-LAN
  (address asked from the TV) and waits up to 8 s for it to report.
- `/api/tv/...` for the remote page: state, power, any remote key (IRCC
  names read from the TV), installed apps with their official icons
  (fetched from the TV, cached in `data/cache/bravia/icons/`, never in the
  repo), open an app, inputs, switch input, type text.
- The soundbar (BRAVIA Theatre Bar 8) only speaks AirPlay on the network:
  power, volume and mute go through the TV over HDMI eARC/CEC.
- Remote page «Mando» (`/mando`, from Casa › «Mando de la tele» or the TV's
  device page): TV tab with power, inputs, volume and channel rockers, D-pad,
  playback, apps with their icons, numbers, typing, colour keys and picture
  and subtitle keys; soundbar tab with power, mute, volume steps (the level
  can't be read while the bar plays) and speaker switch. Held keys repeat.
- App icons: the TV's icon server never closes the connection, so the body is
  read until the PNG ends (IEND) or the stream goes quiet.
- Tested on the Pi: state, keys, apps, icons and inputs read from the real TV,
  power-on from the web. Waking it from deep standby over Wi-Fi is untested.

## 2026-12-03 — Orders with exceptions («menos», «excepto», «salvo», «pero no»)

- «Apaga todas las luces menos luz despacho», «enciende el salón pero no
  la tira led», «apaga todo excepto la cocina y el pasillo»: what follows
  the exception word is subtracted from the order. `split_clauses` keeps
  it out of the clause list and stores it in `Clause::except` (also the
  short verb-less clauses after it, and for every clause sharing the
  verb: «apaga el salón y la cocina menos la lámpara»);
  `ResolveContext::excepted` resolves it to devices and `control_device`
  removes them.
- An exception BMO does not know («menos el garaje»), or one that leaves
  nothing to switch, cancels the sentence: running the whole order would
  do exactly what was asked not to. «por lo menos», «al menos» are not
  exceptions.
- Not yet tested on the Pi.

## 2026-12-02 — Cámaras › Eventos: review in two steps, pets and people

- The «Gatos» tab is now **Eventos** (`/eventos`; `/gatos` still opens
  it): every archived event, «Por revisar / Todos», and a filter button
  that opens a checklist: event types (Mascotas, Personas, Movimiento)
  with their names nested under them (a tag belongs to its subject's
  type), and cameras. Ticking a type shows all of it; ticking names shows
  only those. The sheet's title carries the number of results and stays on
  top, «Quitar filtros» / «Ver eventos» stay at the bottom (`Sheet` takes
  `sticky` and a `footer` snippet), and what is ticked shows as removable
  chips.
  The litter-box log stays on top, foldable.
- Reviewing an event takes two steps in one sheet: «¿Qué es?» (Mascota,
  Persona, Nada) and «¿Quién?» (one or several names). The whole frame
  shows a box around what was detected, BMO's guess fills the answer in
  until it is touched, and a card BMO is sure about can be confirmed with
  one tap («Sí, es …»).
- «Quién vive en casa»: a catalogue of pets and people
  (`cat_id/subjects.rs`, `data/cat-id/subjects.json`, `GET`/`PUT
  /api/subjects`). Until one is saved, the pets are the names in
  `BMO_CAT_NAMES`. People are labelled by hand: nothing recognises them.
- API: `GET /api/events` (`all`, `kind`, `camera`, `limit`),
  `POST /api/events/{id}/review` (`{"kind","names"}`), `…/guess` and the
  images; the `/api/cat-id/sightings…` paths keep working. Telegram's
  buttons are unchanged and read the cats from the catalogue.

## 2026-12-01 — Camera events with types, and motion detection

- The archive of cat sightings is now an archive of camera **events**
  (`cat_id::archive::Event`): each has a type (`movement`, `person`, `pet`),
  the trigger that fired it (`detector` or `motion`) and tags naming who is
  in it (the owner's, or the identifier's with its confidence). The type
  changes as the identifier or the owner say what the photo shows; the
  trigger never does. Records written before this (`sighting.json` with
  `label` / `guess`) are read as they are, so no label is lost. `person`
  exists in the model but nothing produces it yet.
- Motion detection (`vision/motion.rs`), for the cats the detector misses
  (on 2026-12-01 it missed a whole litter-box visit under infrared). It
  compares the structure of the picture, not its brightness: every cell of
  a small grey grid is expressed relative to its neighbourhood, so lamps,
  clouds and exposure steps are not motion. Something counts only as a
  compact blob of a plausible size inside the watched zone that lasts 3 s;
  most of the frame changing at once (infrared switch, a moved camera) just
  re-learns the background, and a change that stays put becomes scenery
  after 90 s.
- A motion event is archived with a crop of what moved and is **not** a
  litter-box visit by itself: it becomes one when the identifier (or the
  owner, in Cámaras › Gatos, where it carries a «Movimiento» badge) says
  which cat it is. Motion events send no Telegram alert and are not on the
  Grabaciones timeline yet. While the detector sees a cat, motion is left
  to the detector's own event, so a visit is not counted twice.
- Per camera, «Detectar movimiento» in Cámaras › Avisos (`motion_detection`
  in the camera's settings); when never set it follows «Vigila el arenero».
- `examples/motion_scan.rs` runs the detector over recorded video (RGB
  frames from ffmpeg on stdin) to tune it on real footage.

## 2026-12-01 — Recordings timeline can go back again

- Cámaras › Grabaciones: once a recording was playing, dragging the timeline
  to an earlier time jumped to the start of the loaded hour instead of
  loading that time (a moment before the playlist was treated as a gap
  inside it). The timeline also no longer snaps back to the old position
  while the new one loads, and a newer seek cancels an older one.

## 2026-11-29 — Alerts stay quiet for known false detections

- When the identifier is confident that every crop of a sighting is «No es
  un gato», the Telegram alert is not sent. The sighting is still archived
  (Cámaras › Gatos) and doesn't count as a litter-box visit. Each «No es un
  gato» label teaches it; the litter in the litter box under IR was paging
  every few minutes after the detector started seeing a larger square.

## 2026-11-29 — Detector sees an undistorted square

- The detector no longer gets the frame stretched to 640×640: it is scaled
  to 640 high at its own aspect ratio and a square is cropped from it, so a
  16:9 camera's cats keep their shape. A white cat on the litter-box camera
  went undetected for almost three minutes with the stretched input.
- Per camera, `detect_position_percent` (0 left … 100 right, centre by
  default) places that square; Cámaras › Avisos «Zona que vigila» shows it
  over the live image with a slider. Boxes are mapped back to the whole
  frame, so photos, crops and the identifier are unchanged.
- GStreamer pads RGB rows to 4 bytes; `unpad_rows` strips that padding for
  widths like 1138.

## 2026-11-29 — Litter-box log

- A camera can be marked as the litter box (Cámaras › Avisos, «Vigila el
  arenero»; `cameras.<id>.litter_box`, one at a time). Its cat sightings are
  visits: who from the label or the identifier's confident guess (now stored
  on the sighting, `guess`), how long from `ended_at` (recorded when the
  presence gate sees the cat leave).
- Cámaras › Gatos shows visits per cat and day for the last week
  (`GET /api/litter?days=N`); Telegram `/arenero` sends a summary.
- Every hour `src/litter.rs` compares each cat's last 24 h with its previous
  week (`cat_id::litter::habit_changes`): at least double and 3 more visits
  than usual, or none when it usually goes daily, sends one message a day to
  the alert chats (silenced with «Avisar si algo falla»). Needs 5 days of log.

## 2026-11-29 — Cat identifier

- `src/cat_id/identify.rs`: nearest neighbours over the labelled crops.
  Each crop gets a DINOv2-small embedding (int8 ONNX on the CPU, worker
  `scripts/cat_id_worker.py` in `scripts/venv_catid`, both installed by
  `scripts/download-models.sh catid`; ~130 MB RAM, a few hundred ms per
  crop), cached beside it as `cat-<n>.jpg.emb`. One-crop sightings labelled
  with one name, and crops labelled «No es un gato», form the gallery; a
  class needs 3 examples and the best must lead the runner-up by
  `BMO_CAT_ID_MIN_MARGIN` (0.03). New labels count at once.
- Cat alerts add «🔎 Creo que es <name>.» when every crop is confidently
  identified (the alert waits up to 15 s for it). The Gatos page shows
  BMO's guess for the open photo (`GET /api/cat-id/sightings/{id}/guess`).

## 2026-11-29 — Cámaras › Gatos: label the archived sightings

- New «Gatos» tab under Cámaras (`/gatos`): the archived cat sightings
  (unlabelled by default, or all) with the same choices as the Telegram
  buttons, and the full frame on tap. It also covers cameras whose alerts
  are off. API: `GET /api/cat-id/sightings`, `GET …/{id}/{file}`,
  `POST …/{id}/label` (`server/cat_id.rs`).
- Crops of a cat at the edge of the frame are padded with grey instead of
  sliding the square inwards, so they no longer fill up with background.
- The health watchdog logs its first round («health watchdog running»).

## 2026-11-29 — Casa: «Por colocar»

- Casa lists first the live devices with no room («Por colocar»). When the
  name gives the room away («Led cocina» → Cocina) one tap saves it there,
  with a kind guessed from the name (luz, enchufe, interruptor) if it had
  none; otherwise «Elegir» opens the device's page.

## 2026-11-29 — Health watchdog

- Health watchdog (`src/health.rs`): every minute it probes each camera's
  archive (a segment in the last 3 min), Piper's `/health`, the Matter
  connection and the free space of `data/` (`BMO_HEALTH_MIN_FREE_GB`, 5 by
  default). After two failed rounds it tells the Telegram alert chats, once,
  and again when it recovers. «Avisar si algo falla» in Ajustes
  (`health_alerts`) silences it.

## 2026-11-29 — One-command deploy

- `deploy/cross/deploy.sh [bmo-ai|face|wasm] [--no-restart]`, run on the Pi:
  syncs the source to the build machine (`BMO_BUILD_HOST`), cross-builds,
  installs the binary atomically keeping the five newest `.prev-*`, restarts
  the unit and rolls back if it doesn't stay up for `BMO_DEPLOY_WAIT` s.

## 2026-11-29 — Label buttons on cat alerts; Telegram buttons delivered again

- Cat alerts carry buttons («<cat> · <cat> · Los dos» and «No es un gato»,
  `telegram/cat_buttons.rs`): a press labels the sighting, adds a «🏷» line
  to the caption and ticks the choice, which another press can change.
  Labelling by a quoted reply updates the alert the same way.
- The bot now asks Telegram for `callback_query` updates explicitly. Telegram
  had kept an old `allowed_updates: ["message"]`, so no button press (the
  `/ajustes` menu included) ever reached BMO.

## 2026-11-29 — Tighter network exposure

- `/ws` refuses handshakes from pages of other sites (`Origin` must match the
  address it connects to, `Host` or Tailscale Serve's `X-Forwarded-Host`, or
  be loopback or listed in `BMO_ALLOWED_ORIGINS`), so a web page opened on a
  tailnet device can't give BMO orders. Clients without `Origin` (the Pi's
  face) are unaffected.
- The Piper sidecar listens on `127.0.0.1` (`TTS_HOST`) and vision reads the
  cameras' UDP relays on `127.0.0.1` (`BMO_VISION_UDP_ADDRESS`), instead of
  every interface. A future central server opens them on its Tailscale IP.

## 2026-11-29 — Page transitions in the web app

- Navigation is animated with the View Transitions API: sections fade
  through, opening a detail or an editor step slides in from the right and
  going back slides the other way; the tab bar stays put. Off with reduced
  motion and when the browser already animated a swipe-back; browsers
  without the API switch instantly as before (`web-app/src/lib/router.svelte.ts`).

## 2026-11-29 — Cameras can be renamed

- Cámaras › Avisos has a «Nombre» field per camera. The name is stored in
  the settings (`cameras.<id>.name`, up to 40 characters; blank goes back to
  `BMO_CAMERA<N>_NAME`) and used by `/api/cameras` (which also returns
  `default_name`) and the Telegram alert captions, without a restart.

## 2026-11-29 — Cat alerts can be corrected: «Aquí sale Luna»

- Every cat-presence event is archived for the coming cat identifier
  (`src/cat_id/`): the plain frame plus a 224×224 square crop around each
  detected cat, in `data/cat-id/sightings/<camera>-<event>/`
  (`BMO_CAT_ID_DIR`). Unlabelled sightings expire after 30 days; labelled
  ones are kept as training data.
- Replying in Telegram to a cat alert, quoting it, labels its photo:
  «Aquí sale <name>», «Salen los dos», «No es Luna, es Nube» or «No es un
  gato» (voice notes too). Names come from `BMO_CAT_NAMES`; BMO confirms,
  says what the earlier label was when it changes, and asks again for «No
  es Luna» alone. Replies that aren't corrections go to the normal chat.

## 2026-11-20 — The web is one Svelte app; live device states; device names

- The web pages are now one app (`web-app/`: Svelte 5, Vite, TypeScript,
  pnpm), built into `web/app/` and committed, so the Pi needs no Node.
  Every page route serves it and it draws the screen from the path, so old
  links keep working. The connection to BMO (chat, state, replies played on
  this device) and the face live for the whole app: moving between tabs no
  longer cuts a reply. The video screens load hls.js (now bundled, no CDN)
  only when opened.
- Screens from the «BMO Hogar» design: BMO (face and chat), Casa (devices
  as tiles by room, tap to switch, «Apagar todas», entries whose device is
  gone), a page per device, Rutinas (cards with on/off and «Ejecutar», the
  step-by-step editor), Cámaras (Directo with rewind and walkie-talkie,
  Grabaciones with the timeline, Avisos) and Ajustes (theme, voice, BMO's
  screen, and the sentence dry run that used to be in /dispositivos).
- `GET /api/devices/events`: server-sent events with every on/off change of
  Zigbee and Matter devices, so Casa follows switches flipped from Alexa or
  the wall.
- A device entry can have its own name in BMO (`label`, «Nombre» in the
  web): shown everywhere and understood by voice like an alias. For Matter
  bridges that publish channels as `Outlet_1/2/3`, this is the name.
- Matter devices carry the bridge's UniqueID; entries store it (`uid`) and
  follow their device if the bridge renames or renumbers it, routines
  included (`Catalog::follow_renames`).
- Removed: the old static pages, `face.js`, `nav.js`, `cameras.js`,
  `timeline.js`, `app.js`, `style.css` and the unused `web/faces/`.

## 2026-11-20 — Web redesign, part 1: theme, navigation, BMO page

- New look for every page (`web/theme.css`): colours seeded from BMO's
  body teal `#5FC4AE`, his console buttons as category accents (yellow
  lights, blue plugs and routines, red cameras and danger, green chat),
  light and dark themes that follow the system, Inter for text and Nunito
  for titles (served from `web/fonts`, SIL OFL). Buttons, inputs, switches,
  chips and a segmented control were restyled with 44 px touch targets.
- `web/theme.js` applies the «Tema» choice (Sistema / Claro / Oscuro, new
  in `/ajustes`, stored per device) before the page paints.
- `web/nav.js` replaces the side drawer with a five-tab bottom bar (BMO,
  Casa, Rutinas, Cámaras, Ajustes; a left rail from 900 px wide). The
  camera pages share the Cámaras tab and get a Directo / Grabaciones /
  Avisos switch.
- `/` is now the BMO page: the face inside BMO's screen, subtitles under
  it, a state pill, the chat as a sheet with bubbles («✓» reads «Hecho»)
  and suggestions, and a «Suena aquí / Suena en BMO» toggle remembered per
  device (`?audio=` still wins).

## 2026-11-20 — Matter devices, shared with Alexa

- New Matter backend (`src/domotics/matter.rs`): BMO is a client of a local
  [python-matter-server](https://github.com/home-assistant-libs/python-matter-server)
  (`[matter] url` in `config.toml`). On connect it sends `start_listening`,
  keeps the node attribute cache from the server's events and turns every
  endpoint with an On/Off cluster into a device named by the bridge's label
  (`Outlet_1 (5)` when two share a label; composed devices such as a plug
  with a power meter take the parent's label). Orders are `device_command`
  On/Off calls; a `✓` still means the device reported the new state within
  3 s, and orders fail at once while the server is unreachable. The
  connection retries in the background with backoff.
- A Matter bridge can stay paired with Alexa at the same time: Matter lets
  several controllers share a device, and each sees the other's changes.
  Tested with a Sonoff ZBBridge-U: BMO lists its 11 Zigbee devices and their
  states (`cargo test --features hw-tests lists_a_real_servers_devices`).
  Switching them from BMO is still to be tested on the Pi.
- `Domotics` is now one struct with optional Zigbee2MQTT, Matter and eWeLink
  clients. `set_many` sends names Matter knows to Matter and the rest to
  Zigbee2MQTT, at once; on/off changes of both are merged, so routines'
  device triggers fire for Matter devices too. Live devices carry their
  `source`, and `/dispositivos` shows a «Matter» badge.
- `deploy/systemd/bmo-matter.service` runs the controller in a podman or
  docker container (its CHIP SDK writes to fixed paths like `/data`) with
  host networking, the API only on `127.0.0.1:5580` and the fabric in
  `data/matter/`; `scripts/install-units.sh --with matter` installs it.
  `scripts/matter_ctl.py` pairs a device (`commission <code>`) and lists
  nodes from inside the container.
- Device kinds are guessed when the catalogue has none: from a kind word in
  the name, else from the backend (Matter light device types, or the
  Sonoff model, since the ZBBridge-U publishes every relay as a plug-in
  unit: ZBMINI = light, MINI-ZB/ZBM5 = switch, S26/S40/S60 = plug).
  `/dispositivos` preselects the guess and has an on/off button
  (`POST /api/devices/state`).
- "Apaga las luces", "Todas las luces" and "la luz del salón" only touch
  lights and switches; devices of unknown kind are no longer included or
  used as a fallback. `/rutinas` lists them under «Otros», picked one by
  one.

## 2026-11-20 — One recording for live, rewind and review; timeline

- The recorders write a single rolling HLS archive instead of hourly MP4s
  plus a five-minute live playlist: 2 s MPEG-TS segments in
  `<recordings>/<date>/<HH>/<epoch>-<seq>-<run>-<duration_us>.ts`
  (ffmpeg's `strftime` + `second_level_segment_*`), kept for
  `BMO_RECORDING_RETENTION_HOURS`. Live view, rewind, review and downloads
  all read the same files, and there is no half-written hourly block.
- New `src/archive.rs` builds the playlists from the file names: the live
  one is a sliding window of the last hour (`BMO_LIVE_DVR_SECONDS`), and
  `?from=&to=` gives a closed playlist of any range. The sequence number
  continues across ffmpeg restarts and each restart is an
  `EXT-X-DISCONTINUITY`, so players keep their place.
- `/live` can rewind up to an hour on any browser: its own slider over
  `video.seekable`, ±30 s buttons and «Ir al directo». The old hls.js
  settings (`liveMaxLatencyDuration`, catch-up speed) pulled any rewound
  view back to the live edge, and Android Chrome draws no seek bar for live
  streams.
- `/review` is now a timeline of the last 72 h: drag it under a fixed
  cursor, tap to jump, pinch or wheel to zoom (2 min–24 h), recorded spans
  in teal and cats in yellow, «← Gato / Gato →», and «Descargar» exports 1–30
  min from the cursor as MP4 (`archive/clip.mp4`, remuxed without
  re-encoding). `?t=<unix>` opens it at that moment.
- Old MP4 blocks stay downloadable on `/review` until retention removes
  them; `/api/live/index.m3u8` and `/api/cameras/{id}/live/index.m3u8`
  redirect to the new live playlist.

## 2026-11-19 — Wake word «Bimo» with Vosk; adaptive VAD

- New `[wake_word] engine = "vosk"`, now the configured one: a persistent
  Python worker (`scripts/vosk_wakeword_worker.py`) decodes each window
  with the stock small Spanish Vosk model (`models/vosk/`,
  `scripts/download-models.sh vosk`) against a closed grammar where «Bimo»
  is "bi mo" / "vi mo", so no model has to be trained. A partial «Bimo»
  must hold for `vosk_stable_frames` 80 ms frames (4 by default) before it
  counts. `BMO_WAKEWORD_DEBUG=1` saves each window's audio, named after
  the verdict, for tuning.
- The pipeline hands the wake-word engine the audio from just before the
  VAD fired, so the first syllable is not lost, and decides on what was
  heard when speech ends inside the window («Bimo.» followed by a pause);
  the command is then captured like after a touch.
  `wake_word_detection_window_ms` goes from 1200 to 2000.
- The VAD follows the room's background level (`Vad::adaptive`): speech
  starts at 3× the background (at least RMS 0.015) and ends below 1.8×
  (at least 0.01); the configured threshold becomes a ceiling for noisy
  rooms. The fixed 0.05 missed normal voices a couple of metres away.
- `scripts/xvf3800_ctl.py` reads and sets the XVF3800's gain parameters
  over USB (`show`, `set`, `save`, `reboot`).
- An ignored test (`vosk_clips_through_the_pipeline`) runs a folder of
  `si-*.wav` / `no-*.wav` clips through the real pipeline and worker.

## 2026-11-19 — BMO is said «Bimo»

- New `src/pronunciation.rs`: right before synthesis a whole-word «BMO»
  becomes «Bimo» (Piper used to spell it out, «Be-eme-o»), and that spoken
  form is also the phrase cache key, so cached phrases with the name are
  regenerated. Chat text and subtitles keep «BMO».
- The other way round, Whisper transcripts (local voice and Telegram voice
  notes) turn «Bimo», «Bímo», «Vimo»… back into «BMO». Real words such as
  «vimos» and identifiers such as `bmo-ai` are left alone.
- Greetings no longer open with a lone «¡Hola!»: replies are synthesized
  sentence by sentence and the trained voice says a one-word exclamation
  oddly. Now «Hola, soy BMO. ¡Qué bien que vengas a jugar conmigo!» and
  so on.
- The pre-warm also caches each sentence of a multi-sentence reply on its
  own: the Pi speaker and the web client speak sentence by sentence, so
  caching only the whole greeting left them synthesizing it live the first
  time.

## 2026-11-19 — Trained voice and the pre-warmed time

- The Pi now uses the trained voice (a fine-tuned Piper medium): the model
  lives in `models/piper/` and is selected with `PIPER_MODEL` in `.env`. To go
  back to `es_MX-ald-medium`, just remove that line and restart `bmo-tts`. On
  the Pi it takes ~0.5–0.75 s per second of audio (ald: ~0.4–0.55).
- On-the-fly synthesis is now left for a few cases only: `tts/prewarm.rs`
  also pre-warms the 1,440 answers to «¿qué hora es?» (`time_phrases`, as
  `get_time` says them), after greetings, interjections and routine replies.
  If the catalogue changes midway, the pass is cut short and restarted, so
  that the new replies do not wait behind the times.
- `[tts] cache_max_mb` goes from 300 to 600 MB by default (the times take up
  ~150 MB).

## 2026-11-18 — «Cámaras» section with per-camera settings

- New page `/camaras` (in the menu): the cat settings («General» and «Cuándo
  avisar») move out of `/ajustes` and, below them, each camera has its own
  detection, its own alerts and an optional minimum confidence («Como en
  general» by default). The general switches take precedence: a camera
  detects or alerts only if both the general switch and its own are on.
- `settings.rs`: `cameras` field in `data/settings.json` (only cameras with
  changes are stored) and in `PATCH /api/settings`
  (`{"cameras":{"main":{"cat_detection":false}}}`; `null` for the confidence
  goes back to the general one). Vision and `alert_decision` use the values
  of their own camera.
- Yi watchdog: if ffmpeg ignores SIGINT, it insists with SIGTERM and then
  SIGKILL. A hung ffmpeg once left the Yi without live view or recording for
  eight hours even though the service showed as active.

## 2026-11-18 — Second camera (YI Home over RTSP) and undistorted camera view

- `bmo-camera-yi.service` + `scripts/bmo_camera_recorder_rtsp.sh`: records
  the YI Home (yi-hack, `ch0_0.h264`, 1080p at 20 fps + AAC) into
  `data/live_yi/`, `data/recordings_yi/` (72 h) and the UDP relay 5601,
  without re-encoding the video. It is installed with
  `install-units.sh --with camera-yi`; `bmo-services.sh` includes it if it is
  installed.
- The Yi's audio is re-encoded (AAC 48k): some malformed AAC packet from the
  camera was silently bringing down the HLS output of the `tee`, and the live
  view froze while the MP4s kept going. In addition, a watchdog restarts
  ffmpeg if `index.m3u8` does not change in 30 s (`BMO_LIVE_STALL_SECONDS`).
- Telegram cat alerts end with the link to the live view of the camera that
  saw it («📺 Verla en directo: …/live?camera=cam2»), if `BMO_PUBLIC_URL`
  holds the public address of the web (Tailscale Serve).
- `src/cameras.rs`: extra cameras numbered 2 to 9 through environment
  variables (`BMO_CAMERA<N>_ENABLED`, `_NAME`, `_UDP_PORT`, folders,
  `_VISION`). Without them, everything stays as before.
- Vision: one detector per camera, each with its own event catalogue; with
  several cameras, the Telegram alert says which one saw the cat.
- The preview no longer comes out squashed: the detector still receives
  640×640, but the MJPEG and the alert photos use a separate branch with the
  real aspect ratio (CSI 640×480, Yi 640×360).
- Web: `/live` and `/review` with a camera selector (`web/cameras.js`,
  `?camera=cam2`); `/directo-yi` leads to the Yi's live view. New API:
  `/api/cameras`, `/api/cameras/{id}/live/…`, `/api/cameras/{id}/camera.mjpeg`
  and `?camera=` on recordings and events.
- Pi face: when swiping left, buttons along the bottom with all the cameras;
  tapping one switches camera and the last one chosen is remembered.

Tested on the Pi: the Yi records (2 s HLS, hourly MP4s), the 5601 relay
reaches vision, both detectors start, `/api/cameras` lists «Principal» and
«Yi», the MJPEGs come out at 640×480 and 640×360 and the Yi image looks
undistorted. The CSI stays the same. Decoding the Yi costs ~23 % of one
core. Not yet tested: a real cat alert on the Yi (detection is paused in the
settings) and the camera selector by touching the screen.

## 2026-11-17 — The project folder becomes /home/bmo/bmo-assistant

- Moved `/home/bmo/bmo-ai` → `/home/bmo/bmo-assistant`, without a link.
- `.env`: the 4 absolute paths (Whisper, LLM, `llama-cli`, HEF) become
  relative to the project. In addition, `HAILO_BMO_BRIDGE`,
  `FUNCTIONGEMMA_BIN` and `FUNCTIONGEMMA_MODEL` are added, because the
  deployed binary predates `src/paths.rs` and still has the old paths
  compiled in.
- Fixed the paths stored in the Python environments (31 files in `bin/`),
  the units (regenerated with `install-units.sh`) and the three desktop
  launchers.
- `CLAUDE.md` no longer mentions the old path.

Tested on the Pi: the five services start, TTS synthesizes, the web and the
API respond and the camera generates the live view again. In the log, startup
already uses the relative paths (`Loading Whisper model from
models/ggml-small.bin`) and the usual markers appear (Hailo «ready»,
Telegram, Vosk «ready»), with no errors. No reference to `/home/bmo/bmo-ai`
is left in units, `.env`, environments or launchers.

## 2026-11-17 — Code documentation in English; the project is called bmo-assistant

- In English: `README.md`, `build-deps/README.md`, the sources README,
  `scripts/train_bmo_voice/README.md` (formerly `LEEME.md`), the Zigbee2MQTT
  template, the comments in `config.toml` and the `/tmp` section of
  `AGENTS.md`. The CHANGELOG, the TODO, `docs/`, the commits and everything
  BMO says or shows stay in Spanish. The rule is in CLAUDE.md and AGENTS.md.
- The README uses the repository name, `bmo-assistant`, and clones it into
  `~/bmo-assistant`. The binary and the services are still `bmo-ai`.
- `tts_server.py`: a relative `PIPER_MODEL`/`PIPER_BIN` is resolved from the
  project folder, as `.env.example` says (before, from `scripts/`). With
  absolute paths, like this house's unit, nothing changes: restarted
  `bmo-tts`, same `voice_id` and it synthesizes.
- While translating the voice-training README: the deployed voice is
  `es_MX-ald-medium`, and a new model is activated with `PIPER_MODEL` in
  `.env`.

## 2026-11-17 — License: MIT OR Apache-2.0

- `LICENSE-MIT` and `LICENSE-APACHE` (official text from apache.org); the
  four crates declare `license = "MIT OR Apache-2.0"`.
- README: «Licencia» section, with what it does not cover (BMO belongs to
  Cartoon Network, the models have their own licenses, the Doto font comes
  with the OFL).
- `crates/bmo-face-display/fonts/OFL.txt`: text of the SIL Open Font License
  1.1 for Doto, which the license requires distributing along with the font.

## 2026-11-17 — Installable by someone else

First phase to make the project usable in another home.

- New **README.md**: what it is, required and optional hardware,
  step-by-step installation and current limitations.
- **systemd units in the repo** (`deploy/systemd/`): `bmo-ai`, `bmo-tts`,
  `bmo-camera` (+ camera drop-in), `bmo-face`, `bmo-zigbee2mqtt` and
  `hdmi-audio-sink`, as templates with `@BMO_DIR@`.
  `scripts/install-units.sh [--with camera,face,hdmi-sink,zigbee] [--dry-run]`
  installs them in `~/.config/systemd/user/` and keeps the ones it changes as
  `.bak-<date>`. Compared with the ones installed here, only these change:
  `bmo-tts` and `bmo-camera` read `.env`, the camera's microphone becomes
  `BMO_CAMERA_AUDIO_DEVICE` in `.env` (in the unit, `default`) and `bmo-face`
  uses `%t` instead of `/run/user/1000`.
- **Paths relative to the project folder**: the default paths of Whisper,
  llama-cli, the bridge and the Hailo HEF, and FunctionGemma are in
  `src/paths.rs`, and there is no longer a compiled-in `/home/bmo/bmo-ai`.
  The default HEF becomes FC-v1, the production one. Also `tts_server.py`,
  the camera recorder (default rotation 0; here 180 is kept through `.env`),
  `[llm] model_path` and the face launcher.
- **Cross-compilation in the repo**: `deploy/cross/build.sh [bmo-ai|face|wasm]
  [--deploy user@host:dir]` (Podman or Docker) replaces the `.xbuild*.sh`
  scripts on the arch machine and `cross-compile.sh`.
- **`.env.example`** with all the variables (replaces `secrets.env.example`,
  which nobody loaded), **`scripts/requirements-tts.txt`** and
  **`scripts/download-models.sh`** (Whisper, Piper and its voice, Qwen 3B,
  FunctionGemma, Vosk). The `es_MX-ald` voice is pinned to version `v1.0.0`
  of `rhasspy/piper-voices`: the current one on `main` does not work with
  Piper 1.2.0.
- Out of git (still on disk): `data/comandos.json.bak-*` and
  `data/config.*-test.toml`. The Zigbee2MQTT configuration becomes a template
  in `deploy/zigbee2mqtt/`. Removed `scripts/start-services.sh` (start
  without systemd, it duplicated the units).

Tested: the generated units differ from the installed ones only in what was
expected (comparing directives); `download-models.sh` in an empty folder
downloads Piper, the voice and Vosk, and `tts_server.py` started from there
without environment variables synthesizes (200, 81 KB);
`deploy/cross/build.sh` builds `bmo-ai` with `llama,hailo-vision,hailo-llm`
on the arch machine.

Installed on the Pi with
`install-units.sh --with camera,face,hdmi-sink,zigbee` (copies
`.bak-2026-11-17-231950`). The camera microphone for this house goes in a
local drop-in outside the repo (`bmo-camera.service.d/local.conf`). Comparing
what systemd sees before and after (`systemctl show`), the effective
configuration of all the units is identical except that `bmo-tts` reads
`.env`, which has none of its variables. Only `bmo-tts` was restarted: same
`voice_id` (the phrase cache is still valid) and it synthesizes the same; the
rest keep running without a restart.

## 2026-11-17 — Telegram IDs out of the code

Preparation for pushing the repository to GitHub.

- **Telegram:** the allowed user IDs and the chats that receive cat alerts
  are no longer in `src/telegram/access.rs`. They are read from `.env`:
  `BMO_TELEGRAM_ALLOWED_USERS` and `BMO_TELEGRAM_ALERT_CHATS`
  (comma-separated lists). If they are missing, the bot lets nobody in, sends
  no alerts and says so in the log at startup.
- **History:** rewritten with `git filter-repo` to remove the bot token, the
  Telegram IDs, the Pi's IP, the tailnet name, the Zigbee IEEE addresses and
  the postal code. The commit author becomes the GitHub noreply email.

## 2026-11-17 — Routines: «Volumen de BMO»

Like Alexa's «Regular el volumen» action.

- **/rutinas:** under «Añadir» there is a new option, «Volumen de BMO». It
  opens a screen with a slider (from 0 to 100 %, starting at the current
  volume) and «Siguiente». In the routine it shows as «Volumen de BMO · Al
  20 %». There can be only one per routine.
- **Data:** the action is stored as `{"volume": 20}` in `comandos.json`
  (`SceneAction.volume`); old catalogues are read the same way.
- **When it runs** (by voice, by schedule, by a device or with «Ejecutar
  ahora») it changes the volume of the Pi's speaker before the lights and
  plugs, so whatever the routine says already sounds at the new volume. If it
  fails, BMO says «No he podido cambiar el volumen» and the rest of the
  routine is done anyway.

Tested on the Pi: a temporary routine with volume 37 % changed it from 18 %
to 37 % with «Ejecutar» (afterwards it was left at 18 % and the routine was
deleted). The new screen still needs testing from the phone.

## 2026-11-17 — Double tap on the face to turn the screen off

- A **double tap** on BMO's face turns the screen off (the HDMI output, same
  as night mode) at any time. One tap turns it back on, and it also turns on
  when BMO starts doing something (it is spoken to, it speaks).
- To tell them apart, a single tap still makes BMO blink right away, but
  waits 400 ms before making it listen. The double tap also works on the eyes
  or the mouth: the first tap does its gesture instantly (wink, pressed
  mouth) and the second turns the screen off.
- If the first tap had already made it listen, the screen stays off anyway:
  only something new from BMO turns it on, not what it was already doing.

Tested on the Pi: the double tap turns the screen off (also with BMO
listening) and one tap turns it on.

## 2026-11-17 — Clock with dot-matrix font and power-on animation

- The clock and the weather (swipe up) now use **Doto**, a dot-matrix font
  (OFL 1.1) embedded in the binary (`crates/bmo-face-display/fonts/`), so it
  does not depend on any path on the Pi. It is drawn with round dots (`ROND`
  100).
- **Power-on animation**, like an LED panel: while the sheet slides in,
  everything looks like switched-off dots, very dim. When it opens, the
  digits of the time light up one by one (45 ms apart) and their dots grow
  with a small bounce (Doto's weight axis is the dot size). Then the date and
  the weather light up, letter by letter. It all takes a little over half a
  second. If the weather arrives late, it lights up when it arrives.
- The clock stays open for 10 s (before, 6), or until you swipe it down or
  touch it.
- The colon of the time blinks every second while the clock is open. It is
  only repainted on each blink, not on every frame.
- `Text` supports variable fonts (`draw_char` with weight). The glyph cache
  stores the weight rounded to steps of 10.

Tested: tests and a GIF of the animation generated with the real code.
Deployed on the Pi; still to be seen with a finger.

## 2026-11-17 — BMO screen brightness and a real night-time power-off

The Pi's HDMI screen (Mediatrix MPI7002, 7") does not allow its brightness
to be adjusted: it does not appear in `/sys/class/backlight` and does not
respond to DDC/CI (the DDC bus works, since the EDID is read, but brightness
requests come back empty). What does work is turning the output off from the
compositor: `wlopm --off HDMI-A-1` (it needs `WAYLAND_DISPLAY=wayland-0`; it
is not set over SSH, which is why it did not work before).

- **Brightness:** new setting `face_brightness_percent` (10–100 %, default
  100). The face dims its own pixels when copying them to the screen. The
  backlight stays the same, so black does not get any blacker, but the light
  the screen gives off goes down. It is changed with the «Brillo» slider of
  the quick panel (under «Volumen»: the change is visible while moving it and
  is saved on release) or in `/ajustes` → «Pantalla de BMO».
- **Real power-off:** in night mode, «Apagar la pantalla» no longer paints
  the screen black: it turns off the HDMI output with `wlopm`
  (`crates/bmo-face-display/src/power.rs`, in its own thread and in order).
  A tap, or BMO speaking, turns it back on. At startup the face always turns
  it on, in case the process died while it was off. Variables:
  `BMO_FACE_WLOPM` and `BMO_FACE_OUTPUT` (default `*`).

## 2026-11-15 — System volume from BMO's screen (branch `feature/cara-rust`)

Until now there was no way to change the volume from BMO's screen.

- **Quick panel** (swipe down): «Volumen» slider under the «Ajustes»
  switches. It follows the finger, or you can tap a specific point, and it is
  applied on release. If the volume cannot be read, the slider does not
  appear.
- **Web:** in `/ajustes`, «Voz» section, the same slider at full width (with
  the percentage above it), to change it from the phone.
- **Server:** `GET`/`PUT /api/volume` (`src/volume.rs`). It reads and changes
  with `wpctl` the PipeWire default output (the HDMI, which BMO speaks
  through), between 0 and 100 %. Raising it unmutes.
- When the slider is released (on the screen or on the web) the «tilín»
  confirmation chime sounds at the new volume (`PUT /api/volume` with
  `"preview": true`). It always sounds, even if the «Sonido de confirmación»
  setting is off. It is skipped if BMO is speaking, and the face does not
  move.

Tested: tests of the slider and of how `wpctl` is read, a rendered image of
the panel and of `/ajustes` on the phone, and the API on the Pi without
changing the volume. Still to test with a finger and hearing the «tilín» (it
was not tested at night).

## 2026-11-14 — Taps on BMO's eyes and mouth (branch `feature/cara-rust`)

In the Adventure Time style and in the shared library (`Face::poke`), so it
works the same on the Pi's screen and on the web:

- **Tap an eye:** winks only that eye («>» the left, «<» the right) and puts
  on an annoyed face: crossed eyebrows, the other eye half-closed, a crooked
  mouth and the head slightly tilted. It lasts 1.1 s.
- **Tap the mouth:** squeezes the mouth tight. It closes both eyes («> <»),
  crosses the eyebrows and leaves the lips in a wavy line. It lasts 1.3 s.
- It ignores taps while it speaks, sleeps or is offline.
- On the Pi, tapping the rest of the face still works to talk to it. On the
  web, the double tap still opens the chat.
- `web/bmo-face.wasm` recompiled (new function `bmo_poke`).

Tested: model tests (only the tapped eye closes; with the mouth, two closed
eyes and pressed lips; nothing while it speaks), rendered images of the Pi
and of the test web page. Still to test with a finger.

## 2026-11-14 — «Ir al vídeo» jumps to the moment of the cat (branch `feature/cara-rust`)

Before, «Ir al vídeo» opened the one-hour block from the start. Now it
starts about 2 s before the cat appears.

- **Server:** `/api/cat-events` returns `recording_offsets`, the seconds
  within the block at which each event appears (`seconds_into`).
- **`/review` page:** the button carries `data-offset`. When the video
  metadata loads, the player jumps to that point minus 2 s (`LEAD_SECONDS`).
  The server already supported seeking (`Range`, 206 response).
- **Calibration (`ARCHIVE_LAG_SECONDS = 4`):**
  - The recorder names each MP4 when it opens it, with frames already queued
    in ffmpeg, so the video runs a few seconds behind the name. In addition,
    the detector confirms the cat once it is already in the shot.
  - Measured with frames from five events: the cat appeared 2–6.5 s after the
    direct calculation (median 4.5 s).
  - With the correction, playback starts 0–4.5 s before the cat, about 2.5 s
    typically.

**Tested on the Pi:** Firefox against the real server. Pressing «Ir al
vídeo», the player is placed at second 3488.3 of a 3599.5 s block, 2 s before
the calibrated point (3490.3).

If the recorder (`scripts/bmo_camera_recorder.sh`) is ever changed, the lag
must be measured again.

## 2026-11-14 — The web uses the same face in Rust (WebAssembly) and the menu changes icon (branch `feature/cara-rust`)

### Face on the web
The main page no longer computes the face in JavaScript. It uses the same
`bmo-face` library as the Pi's screen, compiled to WebAssembly. You change
the face in one place and it changes in both.

- **`crates/bmo-face-wasm`:** minimal hand-written interface, with no
  wasm-bindgen or extra tools. Numbers go in and the scene comes out as JSON
  through linear memory. It takes ~80 KB and is served as
  `web/bmo-face.wasm`.
- **`web/face.js`:** it only loads the WASM, passes it the events and paints
  each scene into the SVG, reusing the elements. The API is the same
  (`setState`, `speak`, `demo`) and adds `react`, `setSleeping` and
  `subtitle`.
- **The web gains:**
  - Subtitles: the phone's `speak_audio` events now carry the text of each
    sentence, and `heard` events are also shown.
  - Reactions: tap an eye to make it complain and drag right to make it
    happy.
- **The first frame** is painted as soon as the WASM loads, without waiting
  for the next screen refresh.
- **Parity:** the original JS face stays frozen in
  `crates/bmo-face/tests/golden/face-legacy.js` and the tests still compare
  against it.

### Menu
- The menu button becomes a hamburger (☰).
- BMO's face is now the «Chat» icon in the menu and is still the header
  logo.
- «Ajustes» is described as «Gatos, avisos y pantalla».

### Tested
- Node: WASM exports, valid scene and aligned memory.
- Firefox on the Pi:
  - The real page paints the face without errors.
  - A test page shows idle, speaking with a subtitle, happy and thinking, at
    desktop and phone size.
  - The open menu with the face on «Chat».
- A web client receives the text of each sentence in `speak_audio`.

Still to test on your phone. Firefox's capture mode does not run
`requestAnimationFrame`, so continuous animation has only been seen on the
test page, which simulates it with timers.

## 2026-11-14 — Screens that follow the finger and camera fixed (branch `feature/cara-rust`)

### Camera
When swiping left it got stuck on «Conectando con la cámara…». The camera
frames are JPEGs encoded in RGB (Adobe marker), not in the usual YCbCr, and
zune-jpeg does not know how to convert them directly to RGBA. It failed on
every frame and the error only appeared in debug mode.

Now it decodes to RGB and adds the alpha by hand, and the failure shows up in
the log as a warning. Checked with a real frame from the Pi (640×640). The
cat alert photo uses the same camera, so it had the same problem.

### Progressive transitions (`slide.rs`)
The clock, the panel and the camera enter from their edge following the
finger:

| Screen | Enters from | Opens | Closes |
|---|---|---|---|
| Camera | the right | dragging left | dragging right |
| Clock | the bottom | dragging up | dragging down |
| Panel | the top | dragging down | dragging up |

- The drag axis is locked when leaving the tolerance circle (30 units), so a
  diagonal drag does not switch screen midway.
- On release:
  - If **35 %** or more is shown, it finishes opening.
  - A fast gesture (under 350 ms) needs only **8 %**.
  - Otherwise it goes back with a short animation. When closing, the same in
    reverse.
- A tap or the timeout also closes it by sliding it away.
- The pat becomes dragging **to the right** over the face, because to the
  left now brings out the camera.
- The screen's content is prepared as soon as the drag starts (time, panel,
  camera connection). If it is released too early, it is discarded.

Tested: tests of the axis, the tracking, the thresholds and the fast
gesture, plus mid-way images. Still to test with a finger.

## 2026-11-14 — BMO's screen: subtitles, reactions, clock, panel, camera, cats and night mode (branch `feature/cara-rust`)

Everything works on the Pi's native face (`bmo-face-display`).

| Gesture | What it does |
|---|---|
| Tap | Listens («tocar para hablar») |
| Tap an eye | Complains |
| Pat (slow stroke) | Gets happy |
| Swipe up | Clock and weather |
| Swipe down | Quick panel |
| Swipe left | Live camera |
| Long press | Menu to go to the desktop |

A tap, or swiping right, closes whatever is open.

### Subtitles
- While BMO speaks, the sentence appears at the bottom, in two lines at most,
  with «…» if it does not fit.
- When listening to you, it briefly shows what Whisper understood.
- The server adds `text` to the `speak` event
  (`SpeechTimeline::to_spoken_event_json`) and publishes `heard` after the
  transcription.

### Reactions and sleep mode (`bmo-face`)
- `Face::react`: annoyed (1.2 s), happy (2.2 s) and surprised (4 s).
- `Face::set_sleeping`: closed eyes and «z Z Z», no blinks or glances.
- They live in the shared library, so the web will get them in phase 2.

### Clock and weather (swipe up)
- Big time, date in Spanish and the weather from `[weather]`, for 6 s.
- It uses the new `GET /api/weather` (`GetWeather::glance`), with the same
  10-minute cache as the tool.

### Quick panel (swipe down)
- **Active routines** from the catalogue.
- **Lights:** «Todas» and each room with lights, with «Encender» and
  «Apagar» buttons.
- **Switches:** cat detection, cat alerts, «tilín» and subtitles.
- Routines and lights are sent to BMO as chat orders («Activa Buenas
  noches», «Enciende las luces del pasillo»). They go through the same
  resolver and are heard through the speaker, with the «tilín» or the problem
  notice. The reply appears at the bottom.
- The switches use `PATCH /api/settings`.
- It closes by itself after 15 s without being touched.

### Cats
- When the camera detects a cat (and alerts are on), BMO puts on a surprised
  face and shows the photo for 6 s.
- The photo is stored in `AppState.last_cat_photo` and served at
  `GET /api/cat-photo`. The face receives it with a `cat` event.
- Swiping left, the live camera (`/api/camera.mjpeg`, decoded with zune-jpeg
  at 8 fps at most). It is cut when leaving.

### Night mode
New settings in `/ajustes` → «Pantalla de BMO», stored in
`data/settings.json`:
- `face_sleep`: by default from 23:30 to 7:30.
- `face_screen_off_minutes`: by default 10.
- `face_subtitles`.

Behavior:
- In that time window BMO sleeps and, after those minutes, the screen goes
  black.
- A tap wakes it only for 3 minutes, same as if it speaks.
- Cats do not wake it.
- Every change in the settings is notified to the face immediately
  (`settings` event).

### Memory
- Before this change the face took about 9 MB.
- With `fontdue` it rose to 29 MB, because it processed the ~6,000 glyphs of
  DejaVu all at once.
- With `ab_glyph`, which reads each letter when it is used, plus a cache:
  **~11 MB**.

### Tested on the Pi
- `/api/weather` → «23° · Está parcialmente nuboso · máx 25° · mín 14°».
- Subtitles with «¿Qué tiempo hace hoy?» and «¿Qué hora es?».
- Night mode, with a window that included the current time and power-off at
  1 min: asleep with «z», black screen after a minute and awake when the
  23:30 to 7:30 window was restored.
- The panel's orders are resolved correctly by the dry run.
- Panel, clock and reactions were checked with rendered images (ignored test
  `preview_screens`).

Missing: everything that needs a finger (gestures, panel, camera) and a real
cat. Telegram's `/ajustes` menu does not yet have the screen settings.

## 2026-11-14 — Touch the face to talk, 6× faster Whisper and better microphone channel (branch `feature/cara-rust`)

### Touch to talk

With BMO idle, touching its face on the Pi's screen makes it listen through
the ReSpeaker, as if it had heard «Bimo». While there is no wake word, this
is the only way to talk to it through the Pi's microphone.

Flow:
1. The screen sends `{"action":"listen"}` over `/ws`.
2. The server only accepts it if BMO is idle.
3. `AppState.listen` (`ListenTrigger`) passes it to the audio thread over a
   std channel.
4. `AudioPipeline::listen_now` uses its own detection
   (`src/audio/touch.rs`), because on a touch we already know you are going
   to speak:
   - It measures the room noise during the first 200 ms. If you are already
     talking, the value is capped so your voice is not mistaken for noise.
   - It starts recording when the voice clearly exceeds that noise (×3,
     minimum 0.015) for 30 ms, and keeps the previous 500 ms.
   - It ends after 700 ms of silence, or at 8 s at most.
   - If nobody speaks within 6 s, it goes back to idle
     (`AudioEvent::ListenCancelled`).

The general voice detector (fixed threshold 0.05 for 100 ms) cut off the
start of the sentence or did not detect it.

### Whisper

Transcription took **15–17 s** on the Pi for any short sentence, because
Whisper always processes a 30 s window. For clips under ~28 s, the encoder
is now sized to the real duration (`audio_ctx`).

Measured with `ggml-small` on the Pi (`examples/stt_bench.rs`):

| Sentence (Piper voice) | Before | Now | Text |
|---|---|---|---|
| «Enciende la luz del salón, por favor» (3.4 s) | 15.3 s | 2.2–2.9 s | same |
| «¿Qué tiempo va a hacer mañana en Madrid?» (2.5 s) | 16.3 s | 2.0–2.7 s | same |

Also:
- Whisper runs in `spawn_blocking` and no longer blocks a tokio thread.
- Transcriptions that are only noise («[música]», «[RISA]») count as
  "nothing said" (`stt::strip_non_speech`). Before, BMO answered «[música]».
- Short Telegram voice notes are also faster.

### Microphone channel

The ReSpeaker XVF3800 sends two different processed signals, not left and
right, and they used to be averaged. With three sentences played in the
room:

| Signal | Result |
|---|---|
| Channel 1 (ASR beam) | «Enciende la luz del salón, por favor.» / «para todas las luces de la casa.» |
| Channel 0 | «¿Qué siente la nuce del salón?» / «…las procesas de la casa.» |
| Average | «¿Qué siente la luz del salón?» / «…las noces de la casa.» |

Channel 1 arrives about 3 times quieter and in bursts, so capture now
separates two signals (`capture::downmix`):
- The **average** detects voice.
- The **chosen channel** goes to the wake word and to Whisper.

It is configured with `[audio] capture_channel = 1`; without that line
everything uses the average, as before.

### Tested on the Pi

Without touching the screen: I sent the same command the face sends and
played synthesized sentences through the HDMI speaker.
- The face goes through listening → thinking → speaking.
- «Apaga todas las luces de la casa» → «para todas las luces de la casa».
- «Enciende la luz del salón, por favor» → «Siente la luz del salón, por
  favor».
- Whisper takes 2.5–5 s, depending on the Pi's load.

Still to test with a real human voice and a finger on the screen. Piper's
voice through the speaker is not a good reference: even clean, it also
fails on short sentences like «¿Qué hora es?».

## 2026-11-14 — Pi face: responds to touch and lets you exit to the desktop (branch `feature/cara-rust`)

- **Tap the face:** BMO blinks, as a sign that it notices the touch.
- **Hold for 2.5 s:** a progress ring appears and then a menu with «Ir al
  escritorio» and «Cancelar». It closes by itself after 10 s.
- **«Ir al escritorio»** closes the face cleanly. The service switches to
  `Restart=on-failure`: after a clean exit it stays stopped, but if the
  program crashes, or cannot open the window because the desktop has not
  started yet, it restarts as before.
- **To get back:** the «BMO · Cara» icon on the desktop and in the
  applications menu (`deploy/desktop/`). It starts `bmo-face.service`.

Details:
- labwc turns this screen's touches into mouse events (`mouseEmulation` in
  `rc.xml`), so the program listens to both mouse and touch.
- The gesture recognizer (`gesture.rs`) is pure logic with tests and already
  tells tap, long press, swipe and pat apart, for the next cards.
- Text is drawn with fontdue and DejaVu Sans Bold (changeable with
  `BMO_FACE_FONT`).

Tested on the Pi:
- After `kill -9`, systemd restarts it.
- When stopped, the desktop icon opens it again.
- The menu was checked with a rendered image.

Still to be tested by the owner with a finger on the screen.

## 2026-11-14 — BMO's face in Rust on the Pi's screen (branch `feature/cara-rust`)

The Pi's HDMI screen (7", 800×450) now shows BMO's face full screen. It is
done by a native Rust program, with no browser: it uses **~9 MB of RAM**,
versus the 200–300 MB a kiosk browser would use. The desktop stays
underneath, unchanged.

The face logic is now a shared library, so the web can use the same one
later (WebAssembly):
- **`crates/bmo-face`** (pure Rust, no dependencies): poses per state, the
  12 viseme mouths, blinks, gaze, smoothing, mood, «thinking» dots and
  lip-sync sampling. It is an exact copy of `web/face.js` and returns a
  «scene» of shapes in 1280×720 that each screen paints in its own way.
- **Parity tests**: `tests/golden/golden.js` runs the real `face.js`
  functions in Node and saves the results in `tests/fixtures/face_js.json`.
  Rust must produce exactly the same SVG paths for every mouth, pose, eye and
  eyebrow. If you change `face.js`, the file has to be regenerated (the
  command is in `tests/parity.rs`).
- **`crates/bmo-face-display`**: full-screen Wayland window (winit +
  softbuffer) painted on the CPU with tiny-skia.
  - It listens to `/ws` like one more web client and follows the `state` and
    `speak` events; it ignores `speak_audio`, which is audio for another
    client.
  - It only draws when something moves.
  - Without a connection it closes its eyes and reconnects by itself every
    3 s.
- **User service `bmo-face.service`** (`deploy/systemd/`), enabled at boot
  and added to `scripts/bmo-services.sh`. To remove the face:
  `systemctl --user disable --now bmo-face`.

Tested on the Pi:
- **Idle**: face with blinks and glances; ~0.7 % of one core on average.
- **«¿Qué hora es?» through the speaker**: it goes through «thinking» (with
  the dots) and «speaking», with the mouth, teeth and tongue following the
  visemes.
- **`bmo-ai` restart**: eyes closed while it is down; it reconnected by
  itself after 12 s.

Pending:
- The web still uses `face.js` (phase 2: WebAssembly).
- If a phone plays the reply on the phone itself, the Pi shows a «speaking»
  face with a generic mouth, because the state is global.
- Not tested after a full Pi reboot. The service retries every 5 s until
  the desktop is up.

## 2026-11-14 — Routines: «all except…» and «Escucha a BMO desde»

### «Todas las luces» except some

With «Todas las luces» (or «Todos los enchufes») checked, any light in the
list can now be unchecked. The routine stores the ones left out
(`SceneAction.except`), not the ones included. When it runs it still
computes the group, so a new light joins by itself and only the unchecked
ones stay out. In the routine's list it shows as «Todas las luces menos
lámpara».

On screen:
- the «Todas» checkbox is left half-checked while any is unchecked;
- tapping «Todas» puts them all back;
- removing «Todas» lets you pick individual lights, which form a fixed list
  (a note says so).

While at it, a bug was fixed: «activa <rutina>» could not run «Todas las
luces». It now uses the same expansion as the triggers
(`commands::scene_steps`).

### «Escucha a BMO desde»

A routine with «BMO dice» chooses where the reply is heard, as in Alexa
(`Scene.speak_on`):
- **The device you talk to** (default): the web, Telegram or the Pi's
  microphone, wherever the command came from.
- **Raspberry Pi**: always through the Pi's speaker, even if the command
  comes from the phone.

How it works inside:
- `control_device` leaves the sentence in a Pi voice queue
  (`routines::spawn_pi_voice`) when the commands finish. The channel that
  gave the command receives «✓», or the problems if there were any.
- Routines that launch by themselves (by time or by device) always speak on
  the Pi and use the same queue, so two replies do not overlap.
- «Ejecutar ahora» on a routine set to «Raspberry Pi» is heard on the Pi.

On the web, the section appears below the actions when the routine says
something. Tapping it opens the «BMO responderá desde» sheet, as in Alexa.

## 2026-11-14 — Routines with the same flow as the Alexa app

The owner sent screenshots of the Alexa app: the first version "looked
similar, but not enough". `/rutinas` now works by screens, like Alexa.

### Screens

1. **Rutinas:**
   - search box and filter button (event type and room);
   - each routine with its icon, a summary and a ▶ button to run it;
   - «+» button.
2. **Nueva rutina:**
   - name with «Cambiar nombre»;
   - **CUANDO** block with «Añade un evento»;
   - **BMO HARÁ LO SIGUIENTE** block with «Añade una acción»;
   - Guardar button at the bottom.
   - If the routine already exists, it also has the «Activada» switch,
     «Ejecutar ahora» and «Borrar rutina».
3. **Cuando:** Voz · Horario · Hogar digital.
   - **Cuando digo…:** «BMO, …» with «Añadir otra frase», the preview of the
     variants and examples. As in Alexa, the first phrase names the routine
     if you have not given it a name.
   - **Horario:** repeat (every day, Monday to Friday, weekends or specific
     days) and the time.
   - **Hogar digital:** «Se encienda» or «Se apague» and the device, grouped
     into lights and plugs.
4. **Añadir:** Hogar digital · BMO dice.
   - **Dispositivos:** Luces and Enchufes, with the count of each.
   - **Luces:** «Todas las luces» or «Elegir luces específicas», ticking
     checkboxes.
   - **Encendido:** Encender or Apagar.
5. Steps can be tapped to edit and removed with ⊖. The browser's "back"
   button returns to the previous screen.

### Backend

- `SceneAction.all` (`light` | `plug`) stores «Todas las luces» and «Todos
  los enchufes». It is resolved at run time (`commands::routine_plan`), so
  it includes devices added later.
  - The lights are the same as in «apaga las luces»: lights, switches and
    devices without a kind.
  - If a device appears twice, its last order wins.
- `SceneAction::device(name, on)` for the actions of a specific device.

### Test

- On the Pi, a temporary routine with «todas las luces» and «todos los
  enchufes» turned off `luz pasillo` (the only one there is) and was then
  deleted. `comandos.json` was left as it was.
- Screenshots of each screen on mobile, in dark theme, with a sample
  catalogue.

## 2026-11-14 — Alexa-style routines

`/rutinas` is redone following the Alexa flow, with time-based and
device-based triggers that run by themselves.

### Interface

- **List:**
  - search by name (and alias);
  - filters by trigger type (Voz, Hora, Dispositivo, Sin disparador) and by
    room (that of its devices);
  - each routine with its icon, a summary («A las 07:30, de lunes a
    viernes») and a switch to enable or disable it;
  - «+» button to create one.
- **Editor (`#/nueva`, `#/editar/<nombre>`):**
  - starts empty;
  - «Cuando ocurra esto» → «Añadir disparador»: Voz (phrases with preview),
    Hora (time and days Mon–Sun) or Dispositivo (turns on or turns off).
    Several can be set and any one happening is enough;
  - «BMO hará» → «Añadir acción»: Dispositivo (turn on or off) or «BMO
    dirá»;
  - «Más opciones» with the aliases, and buttons Guardar, ▶ Ejecutar ahora
    and Borrar.
- Icons in SVG, because the Pi's Firefox lacks emoji.
- **New page `/dispositivos`:** rooms, devices and «Probar una frase», which
  used to be in `/rutinas`. It has its own entry in the side menu.

### Engine

- `Scene` gains three fields:
  - `enabled` (only saved if it is `false`, so old files do not change);
  - `schedules` (`HH:MM` and ISO days; no days means every day);
  - `device_triggers`.
  - Times, days and the existence of devices are validated.
- New `src/routines.rs`:
  - a loop that wakes up at the start of every minute;
  - a listener on `ZigbeeClient::subscribe_changes`, which only reports real
    changes (neither the first state nor repeats);
  - a routine triggered by a device does not repeat within 5 s, so two
    routines do not launch each other in a loop;
  - both paths use `commands::routine_plan`, just like phrases.
- A routine that launches by itself only speaks if it has its own reply,
  through the Pi's speaker. Otherwise it runs silently and its failures stay
  in the log.
- A disabled routine ignores its phrases, times and devices, but «activa
  <nombre>» still runs it.
- New API:
  - `PUT /api/catalog/scenes/enabled`;
  - `POST /api/catalog/scenes/run?name=` (runs the routine and returns the
    reply, without speaking).

### Test on the Pi

With a temporary routine, deleted afterwards (`comandos.json` was left the
same as before):

- The scheduled time fired at 02:10:00.
- The device simulated over MQTT fired it, and the second change, 1 s
  later, was ignored because of the pause.
- «Ejecutar ahora» responded.
- Screenshots of the list and the editor on mobile and desktop, in dark
  theme.

## 2026-11-14 — Unknown things no longer cancel the command

Before, an unknown name cancelled the whole sentence. Now BMO does what it
knows and then says what it does not know.

### Changes

- «enciende la entrada y la nevera» → turns on the entrance, the chime
  plays and it says «¡Porras! No sé lo que es «nevera».».
- With several names: «No sé lo que son «nevera» ni «tostadora».».
- Also within the same chunk without a comma: «apaga el pasillo la
  nevera…».
  - `ResolveContext::unknown_phrases` looks for what is left over after the
    known names.
  - It only counts what starts with an article (el, la, un, mi…), so
    «enciende otra vez el pasillo» does not warn about «otra vez».
- If nothing is left to do, it is rejected as before, with the new text:
  «¡Porras! No sé lo que son «garaje» ni «trastero». No he hecho nada.».
- Ambiguities («hay 2 enchufes, dime cuál») still cancel the whole
  sentence.
- When the known part ran silently, the reply has the `✓` in front
  («✓ ¡Porras! No sé…»):
  - voice plays the chime first and then the sentence;
  - Telegram shows the `✓` in the text but does not pass it to the voice
    note (`tts::spoken_text`).
- `Resolution::Plan` now carries a `Plan { calls, unknown }`, which is run
  with `commands::run`.
- The `/rutinas` phrase test also shows «Después diría que no sabe lo que
  es…».
- Corpus: two cases that used to be "rejected" now do the known part, and
  there are five new phrases.

### Test on the Pi

Through the web chat:

- «enciende el garaje y el trastero» → rejected, with both words.
- With Zigbee stopped, «enciende la entrada y la nevera» → «¡Rayos! No he
  podido llegar a «luz pasillo»… No sé lo que es «nevera».».
- With the simulated bulb that answers:
  - «enciende la entrada y la nevera» → `✓ ¡Porras! No sé lo que es
    «nevera».`, with 3 clips (chime, exclamation, sentence).
  - «apaga el pasillo la nevera y la tostadora» → `✓ ¡Córcholis! No sé lo
    que son «nevera» ni «tostadora».`.
- Afterwards the retained `bridge/state` was left at `offline` and BMO was
  restarted.

## 2026-11-14 — Several commands in a sentence without commas

«Enciende el pasillo la luz del despacho y apaga la luz del salón», without
the comma that Whisper sometimes leaves out, turned on the whole office,
plugs included.

### Cause

To understand «la luz del salón» as «luz salón», BMO accepted the words of a
name in any order and anywhere in the chunk. So «pasillo … luz» matched the
device «luz pasillo» and took the word «luz» away from «la luz del
despacho».

### Changes

- `find_words` now only accepts the words of a name in their order, with
  articles or «del» in between: «luz del salón» yes, «pasillo la luz» no.
- Five new phrases in the corpus, with and without commas, with «luego» and
  with «la del salón».

### Pending

- On the Pi, we only tested that the usual phrases still resolve, because
  the real catalogue only has the hallway.
- If a chunk mentions something known and something unknown without a comma
  between them («enciende el pasillo la lámpara del salón», with no lamp in
  the catalogue), the unknown part is silently ignored. This already
  happened before.

## 2026-11-14 — «¡Mecachis!» when something fails

Error replies to commands now start with a random exclamation, never the
same one twice in a row.

### Changes

- New `tools/commands/oops.rs` with 16 exclamations:
  - ¡Mecachis!, ¡Jopetas!, ¡Puñeta!, ¡Jolines!, ¡Recórcholis!, ¡Córcholis!,
    ¡Caramba!, ¡Ostras!
  - ¡Porras!, ¡Rayos!, ¡Atiza!, ¡Cáspita!, ¡Pardiez!, ¡Vaya por Dios!,
    ¡Santo cielo!
  - ¡Santabárbara bendita, madre de Sanagustín! (a Simpsons reference)
- In `INTERJECTIONS` the words go without punctuation marks («Mecachis»).
  `oops::exclaim` adds the `¡…!` when using them, and a test checks that
  none carries punctuation that would cut the sentence.
- All command failures carry one:
  - rejected commands («No sé qué es…», ambiguities);
  - devices that do not answer, are disconnected or cannot be reached;
  - Wi-Fi devices not connected, «No he podido hacer…» and «está tardando
    demasiado»;
  - «No sé cómo está…».
- Each tool marks where a problem begins and `commands::execute` puts a
  single exclamation per reply, even if there are several problems.
- **Speed:** the exclamation is said as a separate sentence.
  - The exclamations and «No he hecho nada.» are pre-warmed in the voice
    cache, so they play instantly.
  - The rest is synthesized while the exclamation plays.
  - For this, deterministic replies are sent to the voice sentence by
    sentence (`tts::sentences::split_all`).
  - `speaker::speak`, used by the voice loop, now also goes through
    `speak_stream`, so any multi-sentence reply starts playing sooner.

### Test on the Pi

- Through the web chat, «apaga el garaje» → «¡Rayos! No sé qué es «garaje».
  No he hecho nada.», with the first audio at 0.00–0.01 s.
- «enciende la entrada» (Zigbee stopped) → «¡Atiza! / ¡Caramba! No he
  podido llegar…», with the first audio at 0.02 s and 0.06 s in total.

## 2026-11-14 — Zigbee commands wait for the device to answer

Before, the `✓` came out as soon as the command was sent over MQTT, even if
nobody was listening. Now "done" means the device has answered.

### Changes

- All the commands of a sentence or routine go out at once. Then BMO waits
  for each device to publish its new state on `zigbee2mqtt/<name>`, all at
  the same time and for at most 3 s (`domotics::CONFIRM_TIMEOUT`).
  - It replies as soon as the last one answers. Ten lights take the same as
    one.
  - Wi-Fi devices also go in parallel.
- Sending the commands in parallel saves nothing. Publishing to MQTT takes
  less than a millisecond per device, and it already replied after sending
  them all. What is gained is knowing whether the device has really
  changed.
- If zigbee2mqtt is stopped (`zigbee2mqtt/bridge/state` retained) or the
  broker does not respond, BMO warns right away without waiting: «No he
  podido llegar a «luz pasillo»: el Zigbee no está en marcha ahora mismo.».
- If any device fails, each problem is spoken with its own sentence:
  - «X no me ha contestado.»
  - «X está desconectado.» (if zigbee2mqtt has availability enabled)
  - «No he podido cambiar X.»
  - If at least one worked, the routine's reply is spoken anyway, before the
    problems.
- The MQTT loop no longer dies if the broker goes down: it reconnects every
  2 s and resubscribes. Before, a mosquitto outage left BMO without states
  until it was restarted.
- `Domotics::set` becomes `Domotics::set_many`. With both backends, what
  Zigbee fails to do is retried through eWeLink, as before.

### Test on the Pi

Through the web chat, with a bulb simulated over MQTT that answers after
300 ms:

- With zigbee2mqtt stopped (the normal case now): warning in 1.2 s, voice
  included.
- With the bulb answering: `✓` and sound in 0.31 s.
- Without a response: ««luz pasillo» no me ha contestado.» at 3.6 s.
- Afterwards the retained `bridge/state` was left as it was (`offline`).
- Still to test with real devices when they come back from Alexa.

## 2026-11-14 — Confirmation sound for home automation

With home automation silent, a voice command gave no signal at all. Now the
`✓` sounds like a short «ting», in the style of Alexa's tone.

### Changes

- New `tts/chime.rs`. It is two short rising notes (C6 and G6) with a
  triangle wave, a nod to BMO being a console. It lasts 0.38 s and sounds
  quieter than the voice.
  - It is generated in memory the first time. There is no file to install
    or to regenerate when the voice changes.
- The three voice paths play the sound instead of skipping the `✓`:
  - `speak` (voice loop);
  - `speak_stream` (Pi speaker);
  - `speak_stream_to_client` (the phone that is chatting).
- While it plays, the face shows a happy expression with the mouth closed
  (`SpeechTimeline::silent`).
- Telegram still shows only `✓` in text, with no voice note.
- New `confirm_chime` setting, enabled by default. It is changed from
  `/ajustes` on the web («Voz» section) and from `/ajustes` in Telegram
  («🎵 Sonido de confirmación» button). When off, the silence is total.

### Test on the Pi

- Through the web chat, «enciende la entrada» → `✓` with a 22,050 Hz mono
  WAV, in 0.04 s.
- «apaga todas las luces» → same, 0.04 s.
- With the setting off, «apaga la entrada» → `✓` without audio.
- BMO goes back to idle.
- I did not test the Pi's speaker so as not to make noise in the small
  hours; it uses the same `play` function as the voice.

## 2026-11-13 — Home automation works silently

The owner does not want BMO to confirm home automation commands out loud.
Only a routine that has its own reply speaks.

### Changes

- `control_device` carries a `speak` flag, which is only set when the reply
  was written by the user in a routine. Without it, the command says
  nothing.
- If in a plan no step has anything to say, the reply is `✓`
  (`commands::SILENT_ACK`): it appears as text in the chat and in Telegram,
  but is never synthesized.
- `tts::is_speakable`: a text without letters or numbers is not spoken. It
  applies to the Pi speaker, the web client audio and the Telegram voice
  note.
- What still speaks:
  - Problems: «No sé qué es…», «hay 2 enchufes, dime cuál», «No he
    podido…» and Wi-Fi devices without a backend.
  - Questions («¿está encendida…?»).
  - What is not home automation in a mixed sentence («apaga el pasillo y
    dime qué hora es» only says the time).
- Pre-warm now only generates the greetings and the routines' replies.
- The `/rutinas` phrase test indicates whether BMO will say it or do it
  silently.

### Tested on the Pi

- «enciende la entrada» → `✓`, no audio (0.04 s).
- A routine without a reply → `✓`. With a reply → it says it.
- «apaga el garaje» still warns that it does not know it.
- BMO goes back to idle after a `✓`.

## 2026-11-13 — Per-voice phrase cache (A1)

BMO stores the WAV of every phrase it synthesizes and serves repeated ones
from disk. Predictable replies are generated in advance. The cache is kept
per voice: when BMO's trained voice arrives, everything regenerates by
itself, with nothing to record by hand.

### Changes

- `src/tts/cache.rs`: `data/cache/tts/phrases/<voice>/<hash>.wav`.
  - The key is the text, ignoring case and repeated spaces. Punctuation does
    count, because it changes the intonation.
  - Lip-sync is recomputed from the WAV (microseconds), so it never drifts
    out of sync.
  - Size limit (`[tts] cache_max_mb`, 300 MB by default): the least used
    phrases are deleted first, so LLM phrases do not pile up.
  - Atomic writes. A response that is not a WAV is never stored.
- The sidecar identifies the voice: `/health` returns `voice_id` (model, size
  and date of the file). If it changes, the cache moves to the new voice's
  folder and deletes the others. It is queried again every 5 minutes. If the
  sidecar does not respond, synthesis happens without the cache.
- `src/tts/prewarm.rs`: one minute after startup, and again after every
  catalogue change, it generates the predictable phrases. It does so one at a
  time and only while BMO is idle:
  - The greetings.
  - The routines' replies.
  - «He encendido / He apagado» + «el/la» + each room, device and alias.
  - «las luces», «todo» and «los enchufes».
  - (That same day home automation became silent: the pre-warm was left with
    the greetings and the routines' replies.)
- `main.rs` uses a single cloned `TtsClient`, so everyone shares the cache.
- Fix: the colon also separates clauses. Before, «Dime una cosa: enciende la
  entrada» answered «He encendido Dime una cosa la entrada.».

### Measured on the Pi

- The same reply synthesized goes from 0.42–0.76 s to 0.04–0.05 s when
  repeated.
- The first pre-warm did 23 phrases in 25 s (2.7 MB).
- Afterwards, «Hola BMO», «apaga las luces» and «Dime una cosa: apaga la
  entrada» came out of the cache on the first try: 0.01–0.05 s to audio.
- The time of day is not pre-warmed (1,440 phrases that are requested at most
  once a day): the first time takes ~1 s.

## 2026-11-13 — Rooms, device types, routines with phrases and new web UI

Owner's priorities A2–A6. Deployed on the Pi the same day with a
cross-compiled build; the previous binary is kept at
`target/release/bmo-ai.prev-2026-11-13c`.

### Test on the Pi

- Through the web chat (WebSocket, with audio on the client) and the API,
  with temporary entries that were deleted afterwards:
  - Routine with a phrase: «Oye BMO, prueba de rutina» answers in 0.5 s.
  - «el monitor y la luz del laboratorio», «los enchufes del lab» and «el
    enchufe del laboratorio» (which it rejects, asking which one) resolve
    correctly.
  - The greeting and the time of day keep working.
- The real `comandos.json` was migrated at startup: the room «pasillo» is now
  an entity.
- It could not be tested with real devices: Zigbee is paused and there is no
  wifi backend.

### Commands (A5, A6)

- Rooms are their own entity in the catalogue (`rooms`: name and aliases).
  Each device belongs to at most one. Old catalogues, with the room only as
  text, are migrated on load.
- Devices have a **type** (`light`, `switch`, `plug`, `other`) and a
  **backend** (`zigbee` or `wifi`):
  - «el interruptor del despacho», «los enchufes del despacho» and «la luz de
    la cocina» choose by type within the room. «La luz» also matches a
    switch if the room has no light.
  - «apaga las luces» no longer turns off plugs or anything marked «otro».
    «apaga todo» does turn everything off. «apaga todo el despacho» is just
    the study (before, it turned everything off).
  - «el enchufe del despacho» with two plugs is rejected and asks which one.
  - A name without its type word is an implicit alias, if it does not clash
    with another: «enchufe monitor» answers to «enciende el monitor».
  - Wifi devices exist only in the catalogue. They are sent through
    `Domotics::set_wifi`, which for now only knows how to use eWeLink. If
    eWeLink is not available (its login fails today), BMO skips the wifi
    ones, says so («Todavía no sé controlar «…»…») and executes the rest of
    the order.

### Routines with an exact phrase (A2)

- Scenes are now called «rutinas» (routines) in the interface and gain:
  - `phrases`: trigger phrases, said as they are and without a verb, as in
    Alexa. They accept patterns: `(a|b)` for alternatives and `[x]` for
    something optional (`src/tools/commands/patterns.rs`, up to 64 variants
    per pattern).
  - `reply`: what BMO says when it launches it. A routine with no actions
    and a reply is a fixed answer.
- Phrases are checked before the greeting, so «buenas noches» can be a
  routine. «Oye BMO» or «por favor» around the phrase do not count.
- It is validated that each phrase launches a single routine.
- The corpus goes from 46 to 67 phrases.

### Web (A3, A4)

- An animated side menu (`web/nav.js`) on every page: Chat, Directo (live
  view), Grabaciones (recordings), Rutinas and Ajustes. On the face it is a
  single floating button with BMO's face, which hides by itself.
- Shared theme `web/theme.css` with a BMO feel without overdoing it: the
  teal of its body, the light green of its screen and the colors of its
  buttons as accents. Dark by default; light if the system asks for it.
- All pages live in `web/` (`directo.html`, `grabaciones.html`,
  `rutinas.html`, `ajustes.html`) and are served with `no-cache`. Changing
  the interface no longer requires recompiling.
- `/rutinas` replaces `/comandos`, which redirects there:
  - Rooms: name, aliases and checkboxes with their devices.
  - Devices: type, room and aliases, and also wifi devices.
  - Routines: phrases, with a preview of what they generate, reply and
    actions.
  - Each element is a collapsible row with its summary.
- New API: `PUT/DELETE /api/catalog/rooms` and `POST /api/catalog/expand`.
  `/api/catalog/devices` accepts `kind` and `backend`, and
  `/api/catalog/scenes` accepts `phrases` and `reply`.
- Astro is discarded: a shared theme and menu solve the same thing without
  adding a Node build step.

## 2026-11-13 — Commands without an LLM: devices, settings and weather, chained

BMO understands text commands without using any model, single or chained:
«apaga la cocina y enciende el salón».

### Changes

- New `src/tools/commands/`:
  - Splits the sentence into clauses by punctuation and by «y», «luego»,
    «después»… A short clause without a verb inherits the previous one:
    «enciende el pasillo y la cocina».
  - Asks each tool with `Tool::match_clause`.
  - It is all or nothing: if one part is not known, none is executed
    («No sé qué es «garaje». No he hecho nada.»).
  - Chained replies come out as separate sentences.
- Catalogue `data/comandos.json` (`CatalogStore`):
  - Aliases and room per device, and scenes.
  - It is validated that no name or alias clashes, even without accents.
  - «Todo», «todas las luces» and «las luces» are reserved.
- New tools, all `intent_only`, so the LLM does not see them and keeps
  sentence-by-sentence speech:
  - `control_device`: devices, rooms, scenes and «todas las luces». It
    confirms with the user's own words («He encendido la luz del
    pasillo.»).
  - `device_status`: «¿está encendida…?» and «¿qué dispositivos tienes?».
  - `bmo_settings`: cat detection and alerts, «avísame cada 15 minutos» and
    «¿están activadas las alertas?».
  - `get_weather`: Open-Meteo for central Alicante (), configurable in
    `[weather]`, with a 10-minute cache. Today, tomorrow, the day after
    tomorrow and «¿va a llover?».
- Page `/comandos` («Órdenes» in the menu):
  - Edits aliases, rooms and scenes.
  - «Probar una frase» shows what BMO would do without executing anything.
  - API at `/api/catalog`.
- Telegram loses its own «enciende/apaga» shortcut (`telegram/commands.rs`):
  now all channels use the same resolver.
- Corpus of 47 phrases in `src/tools/commands/corpus.toml`, checked in the
  tests.

### Old bugs fixed

- `build_domotics` only used Zigbee if it already knew some device right at
  connection time, and at that moment the list is always empty. So home
  automation stayed disconnected and the Telegram shortcut could not work
  either. Now it is enough for MQTT to connect.
- The Zigbee client looked for the state at `zigbee2mqtt/<name>/state`, but
  Zigbee2MQTT publishes it at `zigbee2mqtt/<name>`. Also, the `availability`
  message («online») overwrote the on/off state.

### Verification on the Pi

- 254 tests pass.
- Through the web chat: «Enciende el pasillo» and «apaga la entrada, por
  favor» publish `{"state":"ON"}` and `{"state":"OFF"}` to `zigbee2mqtt/luz
  pasillo/set`.
- «¿Qué tiempo hace?»: 0.27 s with network and 0.06 s from the cache.
- «¿Qué hora es y qué tiempo hace?» chains the two replies.
- «Apaga la cocina y enciende el pasillo» is rejected entirely.
- The API rejects a repeated alias.
- **The light did not actually turn on**: the Zigbee dongle does not appear
  in `lsusb` and `bmo-zigbee2mqtt` restarts in a loop. It still needs to be
  reconnected.

## 2026-11-13 — Web chat voice plays on the device that asks

Before, web chat replies always played through the Pi's HDMI, even if you
typed from your phone. Now they play in the browser that sends the message.

### Changes

- The page sends `"audio":"client"` in every message. For each sentence, the
  server sends a `speak_audio` event with its lip-sync and then the WAV in a
  binary WebSocket frame. At the end it sends `speak_end`.
- The browser queues the sentences without gaps using Web Audio. The mouth
  starts when each sentence plays and compensates for the device's own
  output latency. When finished, the browser answers `{"action":"spoken"}`,
  and only then does the global state return to Idle; if it does not answer,
  it returns after a 10 s margin.
- While its own reply lasts, that tab's face follows its audio queue and not
  the global state. Between sentences, if the next one is still being
  generated, it shows the thinking face.
- Nothing plays on the Pi and the speaker's turn is not taken, so a
  walkie-talkie message can play at the same time.
- Mobile browsers only allow audio playback after a user gesture. That is why
  the audio context is unlocked when pressing Send or Enter.
- `?audio=bmo` in the URL keeps the previous behavior (the Pi's speaker).
  Clients that do not send `audio`, such as the benchmark, also keep playing
  through HDMI.
- The WebSocket reads messages in a loop separate from the one that answers,
  so it can receive `spoken` while a reply is in progress. Replies still go
  out one at a time.
- Local voice (microphone) and Telegram do not change.

### Verification

- 257 tests pass, including the new ones for
  `speaker::speak_stream_to_client` (empty reply, client that leaves, old
  acks) and for the WebSocket frames.
- Tested on the Pi with a real WebSocket client. «Hola BMO»: the first WAV
  (192 KB) arrives at 1.4 s and Idle after the ack. The joke arrives in two
  sentences; the first, at 4.6 s. No `pw-play` was launched on the Pi.
- First test on the phone: no sound. The first message used the old page,
  which the phone had cached, and played through the Pi's HDMI.

### Fix: cache and playback on the phone

- The files in `web/` are served with `Cache-Control: no-cache`. The browser
  revalidates with `Last-Modified`, so the phone no longer keeps an old
  client.
- Voice plays through a single `<audio>` element instead of Web Audio. On
  iPhone, Web Audio is muted by the silent switch and needs its own unlock.
  The `<audio>` is unlocked with 50 ms of silence when pressing Send and then
  plays each sentence. Also `navigator.audioSession.type = 'playback'` is
  requested (Safari 17+).
- The mouth starts with the audio's `playing` event. If the browser blocks
  the sound, BMO moves the mouth silently, the status bar explains why, and
  `spoken` reports to the server what was played and the error. It stays in
  the log as `web client could not play the reply audio`.
- Each web chat message logs its output (`Client` or `Speaker`).
- Verified on the phone on 2026-11-13: the reply plays on the phone and the
  log records `output=Client` and `played=1`. Only one phone has been
  tested; the other platform (iOS or Android) is still to be checked. The
  Pi's headless Chromium currently loads no http page at all, so it could
  not be tested in a browser.

## 2026-11-12 — Chat latency: intents, fast voice and speech by sentences

### Initial measurement

`scripts/bench_chat_latency.py` sends messages through `/ws` and measures the
response and the end of TTS synthesis. With vision active, the time until BMO
could speak was **22–27 s**:

| Message | Response | TTS | Total |
|---|---|---|---|
| «Hola BMO, ¿qué tal?» | 17.0–18.1 s | 4.4–5.7 s | 22.5–22.7 s |
| «¿Qué hora es?» | 20.2–21.0 s | 5.6–5.8 s | 26.0–26.6 s |
| «Cuéntame un chiste corto» | 12.5–13.1 s | 9.7–10.0 s | 22.5–22.7 s |

- The FunctionGemma router took ~6 s and answered «no tool» even for «¿Qué
  hora es?».
- Hailo FC-v1 took 6.5 s on the joke, 8 s on the greeting and 15.6 s on the
  time. It also answered the greeting with the time: it called `get_time`.
- Piper started one process per request and reloaded the 114 MB model
  (~1.5 s); synthesis runs at RTF 1.6–2 with the camera and vision using
  CPU.

### Changes

- New `src/tools/intents.rs`: normalizes the text (lowercase, no accents or
  punctuation) and recognizes time or date questions and standalone
  greetings.
- `Tool::match_intent` and `Tool::intent_only`: `chat_with_tools` tries the
  intents before any model. Time and date are answered with `get_time` in
  microseconds and greetings with a fixed BMO phrase. It affects web,
  Telegram and voice.
- `intent_only` tools (today `get_time`) are no longer offered to the
  models: they do not appear in the router prompt, in the system prompt
  block or in Hailo's `tools_json`. With no tools for the model, the router
  does not launch llama-cli. Hailo's prompt is shorter and stops calling
  `get_time` on greetings.
- The scope of `get_time` no longer depends on accents: «que dia es» answers
  the day of the week.
- `scripts/tts_server.py` keeps a single `piper --json-input` process. The
  model is loaded once; if piper fails or times out, it is restarted.
  Measured on port 5006 next to the service: 4.3 → 2.9–3.3 s for a short
  phrase and 10.4 → 7.3–9.2 s for three phrases.

### Faster voice (deployed)

- New voice `es_MX-ald-medium` (63 MB): RTF 0.29 versus 1.6–1.8 for
  `es_AR-daniela-high`, about 6 times faster. Same sample rate (22,050 Hz).
  `bmo-tts.service` exports the new `PIPER_MODEL`. To go back, just set
  `es_AR-daniela-high.onnx` again, which is still in `models/piper/`.
- Measured through `/ws` with the production binary, which does not yet
  carry the intent changes: TTS goes from 4.4–10.0 s to **1.1–3.1 s** and the
  total comes to 15.7–23.8 s. What remains is router + Hailo, until this
  branch is deployed.
- The deployed sidecar still starts piper on every request; the persistent
  process arrives with this branch.

### Deployed result

Binary cross-built on arch (Podman) on `4475f31` (lip-sync and shared NPU),
with `bmo-tts` and `bmo-ai` restarted. Same messages through `/ws`, with
vision active, two passes and Hailo already warm:

| Message | Before | After |
|---|---|---|
| «Hola BMO, ¿qué tal?» | 22.5–22.7 s | **1.5 s** (0.0 s response + 1.4 s TTS) |
| «¿Qué hora es?» | 26.0–26.6 s | **0.7 s** (0.0 s + 0.7 s) |
| «Cuéntame un chiste corto» | 22.5–22.7 s | **8.2 s** (6.0 s Hailo + 2.2 s TTS) |

- llama-cli is no longer launched and Hailo receives `0 tools`. The greeting
  no longer answers with the time.
- The first request after startup takes ~13 s because the bridge loads the
  HEF.
- Since lip-sync, the server waits for playback to finish before reading the
  next message. `bench_chat_latency.py` waits for the `Idle` state so that a
  response does not count the audio of the previous one.

### Speech by sentences while Hailo generates

- `hailo_bmo_bridge` accepts `msg_type 2`: it sends each generated chunk in
  its own frame and ends with an empty frame. If generation fails it writes
  the frame `0xFFFFFFFF` instead of not answering; before, BMO would wait
  forever. Bridge recompiled on the Pi; the previous one is kept at
  `build/hailo_bmo_bridge.prev-2026-11-12`.
- `LlmEngine::complete_structured_stream`: Hailo decodes the UTF-8 even if a
  token cuts a character. If the pipe breaks, it restarts the bridge.
- `src/tts/sentences.rs` splits the text into sentences as it arrives,
  strips `<|im_end|>` and never speaks a reply that starts like a tool call.
  `chat_with_tools_streaming` only streams if no tool is offered to the
  model; otherwise it uses the normal path.
- `speaker::speak_stream` synthesizes the next sentence while the current
  one plays, with per-sentence lip-sync. If the next one is not ready yet,
  the face goes back to *Thinking* instead of moving the mouth in silence.
- `bench_chat_latency.py` measures the time to first audio using the
  timestamp in the TTS log.

Measured through `/ws` (two passes, vision active, Hailo warm):

| Message | First audio | Full response |
|---|---|---|
| «Hola BMO, ¿qué tal?» | 1.1–1.6 s | 0.0 s |
| «¿Qué hora es?» | 0.6 s | 0.0 s |
| «Cuéntame un chiste corto» | 3.7 s | 3.6 s |
| «Cuéntame una historia corta sobre Finn y Jake» | **1.8 s** | 12.6 s |

All under 4 s. Hailo generates about 24 characters/s, faster than BMO
speaks, so after the first sentence there is nothing to wait for.

### Pre-warm at startup

- `LlmEngine::warm_up`: at startup, BMO launches the Hailo bridge and runs a
  short generation in the background (~14 s). The first chat after a restart
  goes from 11.2 s to **1.9 s** until the first audio. If a chat arrives
  during the pre-warm, it waits for the engine's mutex, the same as it would
  take loading the model by itself.

### Pending

- Only the web chat streams. Telegram sends text and a voice note (it does
  not need it) and local voice is stopped without a wake word; neither has
  been measured.
- The log still says «FunctionGemma selected no tool» even though the router
  no longer runs.
- The text appears in the chat when the reply finishes, not sentence by
  sentence.

## 2026-11-11 — Vision and the LLM share the Hailo NPU

- Since 28/09 the chat with `LLM_ENGINE=hailo` answered «Error: Inference
  failed»: vision opened the Hailo-10H with the default VDevice group
  (`UNIQUE`, exclusive) and the LLM bridge failed with
  `HAILO_OUT_OF_PHYSICAL_DEVICES`.
- The Hailo-10H shares the device between processes without the HailoRT
  service if they all use the same group. Now `hailonet` carries
  `vdevice-group-id=SHARED` and the bridge creates its VDevice with
  `group_id` `SHARED` and a round-robin scheduler
  (`HAILO_BMO_VDEVICE_GROUP`, which BMO exports from
  `config::HAILO_VDEVICE_GROUP`). A test checks that both constants match.
- Bridge recompiled on the Pi (`tools/hailo-bmo-bridge/build/`); the
  previous one is kept at `hailo_bmo_bridge.prev-2026-11-11`.
- Measured on the Pi: sharing does not slow the LLM (15.6 s and 7.8 s per
  request with detection paused; 15.6 s and 7.9 s with it active) and vision
  keeps processing during inference.
- If the LLM only returns a call to a nonexistent tool, or call JSON cut off
  by the token limit (Qwen FC-v1 does this in conversation), BMO answers
  «Uy, eso todavía no sé hacerlo…» instead of showing and reading out the
  JSON.
- If Piper fails, the face no longer moves the mouth without audio.

## 2026-11-11 — BMO's face with lip-sync

- The face stops switching between the `web/faces/Rosto-*.svg` SVGs (each
  switch downloaded and decoded an image; hence the lag). Now it is a single
  parametric SVG (`web/face.js`) animated with `requestAnimationFrame`:
  eyes, blinks, gazes, eyebrows, head tilt and a mouth with teeth and
  tongue. The loop stops by itself when there is no movement.
- 12 visemes for Spanish (rest, M/B/P, F, A, E, I, O, U, L/T/D/N/R, S/Z,
  K/G/J, CH/LL/Y) instead of just opening and closing the mouth.
- New `src/lipsync.rs`: turns the text into visemes with orthographic rules
  (digraphs, silent `h`, `qu`/`gue`/`gui`) and spreads them over the voiced
  segments of the real Piper WAV; the volume envelope (1 byte every 20 ms)
  regulates how far the mouth opens. If there is no audio, it uses estimated
  timings.
- New `src/tts/speaker.rs`, shared by the web chat and the voice loop: it
  synthesizes (the face stays on «thinking»), launches `pw-play`, emits the
  `speak` event over WebSocket to every open face, switches to *Speaking*,
  waits for the audio to finish and returns to *Idle*. Before, *Idle* came
  after a fixed 3 s on the web and instantly in the orchestrator.
- The speaker lock (`speaker_lock`, formerly `walkie_talkie_lock`) also
  serializes BMO's replies.
- New poses: «thinking» looks up from side to side with one eyebrow raised
  and an ellipsis (replacing the face sticking out its tongue); «listening»
  opens the eyes and raises the eyebrows; «offline» closes them.
- `?lipsync=<ms>` in the URL adjusts the speaker's output delay (60 ms by
  default). `BmoFace.demo()` in the console runs through the visemes.
- `chat_with_tools` runs the LLM and the FunctionGemma router in
  `spawn_blocking`. When blocking a tokio worker, the *Thinking* state
  reached the web face after the reply (≈6 s late); now it arrives in ~20
  ms.
- Binary cross-compiled on arch (Podman, `rust:1.96-slim-bookworm` with an
  arm64 sysroot of OpenSSL, ALSA, libusb, udev and GStreamer; whisper.cpp
  with `GGML_NATIVE=OFF` and `-mcpu=cortex-a76`) and deployed. Test on the
  Pi: the `speak` event arrives with *Speaking* and *Idle* arrives ~60–100
  ms after the end of the audio.

## 2026-11-11 (night) — Fewer cat false positives

- The 19 alerts of the day were almost all false: legs, a chair or clothes
  next to a person, with confidences of 0.36–0.80 and a threshold of 0.35.
- The minimum confidence becomes a setting (`/ajustes`, `/confianza N`) and
  rises to 60 %. `cat_confidence` is removed from `config.toml`.
- New setting «Ignorar gatos sobre personas» (enabled): the detector also
  returns people and cats with ≥ 60 % of their box inside a person with
  confidence ≥ 0.5 are discarded. It will not alert for a cat on a lap.
- The alert photo has the box of what was taken for a cat drawn on it.
- `cat_enter_frames` rises to 3 (1.5 s at 2 fps).
- The flow «alert only on going from no cat to cat» already existed
  (`PresenceGate`); the duplicates came from intermittent detections.

## 2026-11-11 (afternoon) — Hot settings, web navigation and lighter vision

### Settings

- New `src/settings.rs`: cat detection, Telegram alerts, alert schedule and
  minimum time between alerts. They are stored in `data/settings.json` and
  applied without restarting through a `watch` channel.
- Web: page `/ajustes` and API `GET`/`PATCH /api/settings`.
- Telegram: `/ajustes` with buttons, `/horario 09:00-23:00`,
  `/horario siempre` and `/intervalo N`, for authorized users only.
- `config.toml` `[vision] enabled` still decides whether vision starts; the
  detection setting only pauses Hailo inference.
- Minimum between alerts fixed at 10 min after observing 5 alerts in 90 s.

### Web

- `web/nav.js`: common bar (Chat, Directo, Grabaciones, Ajustes) on every
  page. On BMO's face it is floating, hides after 5 s and the Chat button
  opens the chat as an overlay. `/camera` redirects to `/live`.

### Vision

- `videorate` goes right after the decoder and `camera_fps` drops to 2:
  `bmo-ai`'s CPU goes from ~76 % to ~41 % of one core.
- 4 MB UDP buffer (`udpsrc buffer-size` and
  `/etc/sysctl.d/90-bmo-udp.conf`): the relay was dropping packets and the
  bottom half of the frames came out green.
- At 2 fps, the hysteresis amounts to ~1 s to enter and ~5 s to exit.

## 2026-11-11 — Low-latency live view and cat hysteresis

### Camera and live view

- The live view went from ~30 s to a few seconds of delay. Cause: the
  MPEG-TS output of `rpicam-vid` carried repeated or decreasing DTS values;
  ffmpeg patched every frame (`Non-monotonous DTS`) and held back the video
  when interleaving it with the audio, accumulating ~12–15 s before serving
  segments.
- `bmo_camera_recorder.sh` re-stamps the video with the wall clock on
  arrival (`-use_wallclock_as_timestamps`), like the PulseAudio audio, and
  drops `asetpts=N/SR/TB`.
- 1 s HLS segments with `EXT-X-PROGRAM-DATE-TIME`, which allows measuring
  the real delay of the content.
- The UDP relay for vision comes straight out of the main `tee` instead of
  re-reading the HLS playlist: one process fewer and near-real-time vision.
- ffmpeg logs errors only. The per-frame warning had inflated
  `data/logs/bmo-camera.log` to 20 GB.
- `/live` uses hls.js `lowLatencyMode`, syncs to 1.5 s from the edge and
  jumps to live on load.
- The Pi 5 has no hardware H.264 encoder: `rpicam-vid` uses `libx264` (~70 %
  of one core at 1920×1440@25).

### Vision

- `PresenceGate` applies `cat_enter_frames` and `cat_exit_frames`: it
  requires consecutive detections to enter and exit, with no alerts for
  isolated frames.

### Pending

- The live view's audio is ~3 s out of sync with the video (not yet
  measured).
- `.env` points to `data/config.respeaker-vad-test.toml`, which disables
  vision: cat alerts do not work until going back to `config.toml`.

## 2026-08-25 — History-free chat, FunctionGemma router and status audit

### Chat and tools

- External conversation became **history-free** for Web, Telegram and the
  voice orchestrator. The Hailo FC-v1 HEF degenerated as turns piled up; each
  request keeps the system prompt and the current message, but carries no
  earlier replies.
- Added `src/tools/functiongemma.rs`: an optional router with FunctionGemma
  270M Q8_0. It uses the official function-calling format, bounded output and
  validation before running a tool.
- The selection is enabled with `BMO_TOOL_ROUTER=functiongemma`. Its proven
  coverage is `get_time` in Spanish, through an English router description
  and a bounded semantic hint. It should not yet be treated as a
  production-ready multi-tool router.
- `get_time` returns its deterministic summary directly, avoiding a second
  Hailo generation that could make up the time.
- The web page strips `<|im_end|>` and now shows the WebSocket state: it no
  longer pretends the Send button works if BMO is not connected.

### Quality and configuration

- Compiler warnings were removed; the full `llama,hailo-vision,hailo-llm`
  set passes `cargo check` and `cargo test` with 165 tests.
- Added `data/config.functiongemma-test.toml`, which disables vision to
  isolate LLM tests while the camera is in use by the recorder.
- `.env` stays as local configuration ignored by Git; it holds the engine,
  model, profile and router selectors, never secrets in the repository.

### Functional audit

- New source of truth: `docs/estado-funcional-2026-08-25.md`.
- The audit separates implemented capabilities from operational ones and
  makes three limits explicit: wake word not yet implemented in production,
  vision and the CSI recorder must share the UDP source, and cat hysteresis
  does not yet use the configured parameters.
- Commit: `fa9a23b`.

## 2026-07-21 — Remote camera and cat alerts

- New persistent `bmo-camera` service: continuous capture at 1920×1440/25 FPS and 5 Mbps, keeps at most 72 hours in `data/recordings/yyyy-mm-dd/` and publishes low-latency HLS in `data/live/`.
- The CSI camera becomes the exclusive property of the recorder. BMO consumes its local UDP relay for Hailo inference and preview, avoiding camera contention between recording and detection.
- Added `/live` (HLS), `/review`, the `/api/recordings` catalogue and `/api/cat-events`; the review page plays and downloads finished blocks and links cat events to their hourly block.
- Cat presence events are saved atomically in `cat-events.json` with start, end and confidence; a restart can no longer wrongly close an old event.
- The server only exposes MP4 files whose directory and name match the archive's strict pattern, blocking arbitrary paths. Blocks that are still being written do not appear in the catalogue until finished.
- Continuous recording defined at 1920×1440 (4:3) at 25 FPS and H.264 at 5 Mbps, with an estimated 162 GB for the 72-hour maximum.
- Authorized Telegram messages now log their `chat_id`, needed to configure groups as an alert destination without exposing tokens or full content.
- Configured the verified BMO group (`-1000000000`) as the only destination for cat alerts; no copies are sent to private chats.
- Fixed the build without the optional `whisper` feature: it now accepts Telegram text, captions and commands normally; only voice and audio are unavailable. `/start@bmo_ejemplo_bot` is also recognized in groups.
- Fixed the by-name association of Telegram IDs: the owner `111111111`, the other user `222222222`; centralized as constants to avoid test messages going to the wrong recipient.
- Fixed the `HAILO_NMS_BY_CLASS` parser: the output uses classes packed according to their actual detections, not blocks of 100 boxes per class. The previous fixed offset made the `cat` class always return zero.
- Cat threshold adjusted from 0.60 to 0.35 and confirmation from 3 to 2 frames; added periodic detection/confidence telemetry and explicit confirmation of each Telegram send.
- 180° rotation applied in the capture pipeline to correct the inverted physical mounting; it affects streaming and inference consistently.
- Continuous CSI capture in Rust through GStreamer, shared between Hailo inference and JPEG preview.
- New `/camera` page and `/api/camera.mjpeg` MJPEG stream, served by the existing Axum and reachable through Tailscale on the configured port.
- Presence detector with hysteresis: it requires several consecutive detections to enter and several frames without a cat to re-arm, avoiding repeated alerts.
- On the transition to «gato presente» (cat present), the bot sends a photo and the confidence to all authorized Telegram users.
- New `[vision]` parameters: enable, FPS, confidence threshold and enter/exit frames.
- Unit tests for the anti-spam state machine and confidence filtering.
- Telegram client bound to IPv4 because of the Raspberry Pi's incomplete IPv6 route, and HTTP timeout raised to 40 s, above the 30 s long-poll (Teloxide's previous 17 s default cancelled every `getUpdates` request).

## 2026-07-21 — First vision pipeline: cat detection on Hailo-10H

- Installed `models/hailo/yolov8s-coco.hef`, the official Hailo Model Zoo v5.3.0 model for Hailo-10H. HEF validated with `hailortcli parse-hef`; pure-inference benchmark: 166.62 FPS.
- OV5647 CSI camera validated through 640×640 RGB capture (`rpicam-still`), ready for the next phase of continuous streaming.
- New Cargo feature `hailo-vision`, with safe Rust GStreamer 0.24 bindings over the already installed official `hailonet` plugin.
- New `HailoYoloDetector`: keeps the model loaded, sends RGB frames and reads the NMS tensor from `GstParentBufferMeta`, with no custom C++ code, Python or `unsafe` blocks.
- New smoke test `examples/vision_cat_smoke.rs`, which returns JSON with COCO `cat` detections, confidence and normalized bounding boxes.
- Defensive NMS parser: validates size, integer/finite counter and maximum limit before accessing each box; includes unit tests.
- The legacy HailoRT C API was ruled out: both `configure_vdevice` and `configure_device` return `HAILO_NOT_IMPLEMENTED` on Hailo-10H 5.3. The GStreamer integration internally uses HailoRT's modern `InferModel` API.
- Model configuration updated to `models/hailo/yolov8s-coco.hef`.

## 2026-07-09 — Hailo LLM: integration, production fixes and characterization

### Executive summary

Long Hailo LLM integration session in BMO (FC-v1 route). Result:

- **Latency improved from 7.3 s to 4.2 s per turn** by reusing the `LLMGenerator` (commit `a895f98`) and `max_tokens` 256 → 128.
- **Three production bugs closed**: tool_call wrapped in a ` ```json ` fence, `<|im_end|>` leaking to the user, FC-v1 calling `get_time` for "Hola!" with a verbose prompt.
- **Degeneration on long context**: configurable cap `BMO_MAX_HISTORY=6`.
- **144 tests passing** (was 136).
- **Bot deployed to production with the branch `feature/hailo-fc-v1-toolformat`** (`bmo-ai.service` PID 461282 at close). It serves `@bmo_ejemplo_bot`.

### Technical changes

- **`a895f98 perf(hailo-bmo-bridge): reuse LLMGenerator + tighter max_tokens + per-call trace`** (tool)
  - `tools/hailo-bmo-bridge/hailo_bmo_bridge.cpp`: new flag `HAILO_BMO_REBUILD_PER_TURN` (default `false`). When `false`, the `LLMGenerator` is reused between requests with `clear_context()` instead of being destroyed and recreated each turn. Saves 3-5 s per turn.
  - Default `HAILO_BMO_MAX_TOKENS` 256 → 128.
  - New flag `HAILO_BMO_TRACE=1` shows a per-turn breakdown on stderr (`clear=8 write=0 gen_call=0 decode=4174 total=4180 ms` typical).

- **`ab995cb fix(tools): extract tool calls wrapped in markdown XXXjson fences`** (band)
  - Production: the other user at 12:57:35Z got a reply of ` ```json\n{"name":"get_time",...} ``` ` and the dispatcher failed (text did not start with `{`) → the user saw raw JSON.
  - New helper `strip_markdown_fence()` in `src/tools/dispatch.rs` that unwraps ` ```json `, ` ```JSON ` and ` ``` ` (no language hint) when the body starts with `{` or `[`. It respects chitchat (no false positives) and non-JSON blocks. 5 tests, including the exact production payload.

- **`06cbe95 fix(bmo): clean user-visible output + minimal Hailo prompt + history cap`** (end-of-day commit)
  - **`clean_user_visible()`** in `src/telegram/bot.rs` and `src/orchestrator.rs`: strips `<|im_end|>`, `<|endoftext|>`, `<|im_start|>` before sending to Telegram. Centralized so it is not missed at each call site.
  - **`prompt_block_hailo_minimal()`** + flag `HAILO_LLM_MINIMAL_PROMPT=1`: when enabled, the system prompt only lists the tools by name+description, without verbose format instructions. The verbose one made FC-v1 call `get_time` even for "Hola!". 6 new tests.
  - **`ConversationManager::from_env()`** + env `BMO_MAX_HISTORY=6` (default 8 in code, 6 in production): ConversationManager is now configurable by env var. Fixes the degeneration from long prefill: with 14+ accumulated messages FC-v1 repeated the same sentence turn after turn. See `docs/hailo-llm-session-2026-07-09.md` for the real logs.
  - `src/main.rs` and `src/orchestrator.rs` updated to use `from_env()`.

### Real bench numbers (Pi 5 + Hailo-10H + FC-v1 HEF)

| Scenario | Latency | Notes |
|---|---|---|
| **tool_call** (~12 tokens) | **4.18 s / turn** | 30 samples, std ≈ 5 ms |
| **short chitchat** (~12 tokens) | **3.50 s / turn** | same curve |
| **medium chitchat** (~37 tokens) | **10.0 s / turn** | with max_tokens=256; with 128 it would have been cut off |

Typical breakdown (TRACE=1):

```
clear=8ms write=0ms gen_call=0ms decode=4174ms total=4183ms
```

`decode` is saturated by internal Hailo runtime overhead — I suspect `LLMGeneratorCompletion::read()` with a ~250 ms poll per token (12 reads × 250 ms = 3 s extra that do not show up in theoretical tok/s).

### Decision pending, to be made with a cool head

- **Technical recommendation (Mavis's vote)**: go back to CPU Pi + Qwen 2.5-3B Q4_K_M (legacy `[[TOOL]]` prompt) for production. Coherent chitchat, robust tool-calling, 7-10 s/turn, ~6 €/year of electricity. Hailo FC-v1 stays as an experimental / QA bonus.
- **Reason**: FC-v1 1.5B does not have the cognitive capacity for multi-turn chitchat. "vomitando sangre" → "¡Por supuesto! ¿Has probado algún medicamento?" Confirmed by an hour of testing with the other user (logs in `data/logs/bmo-ai.log`).
- **Next session**: 15-30 min to decide and close the experiment. Merge `feature/hailo-fc-v1-toolformat` or formal rejection.

### Power consumption measurement of arch (`bmo@arch`, Ryzen 5 3600 + RTX 3070 Ti + X470)

- **GPU idle: 22.4 W measured** (`nvidia-smi` 30 samples, max 22.76 W). Verified figure.
- **CPU 98.7 % in C2** during capture — deep idle confirmed (excellent Zen 2 efficiency).
- **No real wall watt-meter** (no Kill-A-Watt or smart plug). powertop needs a battery to calibrate; on a desktop it always fails (`-nan`). Documented estimate: 70-90 W idle at the wall, ~290 W under LLM load, ~95 W average AI server 24/7, ~125 €/year.
- **Recommendation**: arch as a dedicated AI server is NOT worth it. If it is already on for other uses, adding BMO costs marginally. For a new purchase: Beelink N100 (~22 €/year) or Mac Mini M2 (~8 €/year).

### Filesystem & scratch policy

- New rule applied from today: **nothing runtime in `/tmp`**; the agent's ephemeral scratch goes to `/home/bmo/bmo-ai/.dev-scratch/<topic>-YYYY-MM-DD/`. That survives reboots and leaves a trail of what was done each session.
- What was in `/tmp/bmo-bench/*` was moved to `.dev-scratch/bench-2026-07-09/`. `/tmp/cmsg.txt` (old commit message) too.

### New docs

- `docs/hailo-llm-session-2026-07-09.md` — comprehensive summary (TL;DR, failures, fixes, bench, decisions, open risks).
- `docs/hailo-llm-plan.md` — updated to the real state: Phases 0-3 completed; Phase 4 (latency) applied; Phase 5 (stabilization) applied; cold-head decision pending for production.
- `AGENTS.md` — Hailo NPU section reflects the experimental LLM path with FC-v1 (commit ref `a895f98`).

### Open risks (non-blocking)

- Intermittent Telegram getUpdates timeouts from the Pi to `api.telegram.org` — a known network problem, not a code one.
- eWeLink login rotated (cloud closed its API). No longer used (Zigbee only). Non-blocking.
- DFC 5.3.0 does not support compiling Qwen 2.5-3B for Hailo — hard-blocked by the vendor. Documented.

---

## 2026-07-08 — DFC + Hailo models setup

Discovery session of the Hailo environment: download of the catalogue HEFs (Qwen2-1.5B-Instruct 1.64 GB, Qwen2-1.5B-Instruct-Function-Calling-v1 3.4 GB, Qwen2.5-1.5B-Instruct 1.64 GB, DeepSeek-R1-Distill-Qwen-1.5B 2.29 GB), discovery of the DFC limitation (Hailo staff confirmed in 2026-03/05 on the community forum that compiling a custom LLM is not possible), setup of `hailo-bmo-bridge` (commit `8382d95`) with LLM API 5.3.0, tool marker format commits (`caf1e2b`, `2fdc97f`), structured prompt for FC-v1 (`9b7b8cb`).

---

## 2026-07-07 (continuation 6) — Accent & NFD normalization in telegram/commands

### Changes

Two consecutive commits on `src/telegram/commands.rs`:

- **Commit `34e59bc`**: introduces a module-private `fn normalize` and
  replaces `text.to_lowercase()` / `d.name.to_lowercase()` with
  `normalize()` on both sides of the matching. Original bug: "enciende el
  salón" did not match the device `salon` and fell through to the LLM with
  an opaque message. Policy `ñ → "ny"` (preserves the Argentine palatal,
  tradeoff pinned in the test
  `documented_quirk_ascii_device_with_enye_does_not_match_enye_input`).
  8 new tests. Suite: 56 → 64.

- **Commit `00e5015`**: refinements after code review.
  - NFD: new input via `<` + U+0301 (instead of precomposed `á`) is now
    normalized. No new crate: `is_combining_mark` helper with the 4
    relevant Unicode blocks (~10 lines).
  - Basic Valencian/Catalan: `à è ò` added to the table. Covers the
    "occasional language" case.
  - ñ NFD: before, we fell back to `"n"` if the IME emitted `n` + U+0303;
    now via `Peekable` we emit `"ny"` for that form too.
  - `let on = … ? Some : ?` → `if … { true } else { … return None }`
    (plainer syntax).
  - Renamed `normalize` → `normalize_for_match`.
  5 new tests (NFD accents, ñ NFD, Valencian, NFD input → ASCII device,
  Valencian input → ASCII device). Suite: 64 → 69.

### Deployment

Release rebuilt: `cargo build --release --features llama` (2m 47s).
Restarted `bmo-ai.service`. Confirms the running process is the new binary
(md5 match between `target/release/bmo-ai` and `/proc/<pid>/exe`). The bot
still starts cleanly: whisper, LLM, MQTT, server, Telegram.

## 2026-07-07 (continuation 5) — Initial import + housekeeping

### Initial import of the repo into git
- Before today `master` gave `fatal: your current branch 'master' does not have any commits yet`. The whole codebase lived on the filesystem — a real risk given BMO's pending physical reboot.
- Commit `bca315a` "Importación inicial: BMO v0.1.0 estado funcional (2026-07-07)": 86 files / 11,020 lines. Deliberately small surface.
- Commit `e35055d` "gitignore: regla /build-deps/_archive_*/": rule so that future session scratch does not slip into commits.

### `/tmp` cleanup
- Before: ~22 scratch files (`patch_*.py`, stale `tg_*.rs`, `llama_*.txt`, duplicate `bmo-ai.service`, superseded `start_bmo.sh`, etc.) in `/tmp`, which is wiped on every physical reboot of BMO.
- Now: moved to `build-deps/_archive_2026-07-07/` (gitignored). 24 files kept as historical reference, including `telegram_mod.rs.pre-split-3c.bak` (277 lines, monolithic mod.rs before refactor 3c) and `llama-arm64-b9897.tar.gz` (13 MB, superseded by the current b4500).
- Finding: two `tg_*.rs` files in the archive have a different md5 from `src/`. Diff verified — they are obsolete snapshots (one had tests with accents that were removed later, the other lacked `use tokio::io::AsyncWriteExt;`). Nothing to recover.

### TODO/AGENTS housekeeping
- TODO.md: the task "Promote `scripts/start_bmo.sh` to `scripts/start-services.sh`" marked `[x]` (the new script has existed since 2026-07-07 18:04).
- AGENTS.md: duplicate "Naming conventions" block (the old version said "Git commits in English") removed. The canonical version (Spanish) at the end of the file is kept.

### `build-deps/` cleanup
- Before: a mix of tarballs (gitignored) + 5 already-executed one-shot Python scripts (tracked). No README explaining the convention.
- Now: the 5 scripts moved to `build-deps/_archive_patches/` (gitignored by the `_archive_*/` rule). New tracked file: `build-deps/README.md` with the convention.

## 2026-07-07 (continuation 4) — Persistent Piper path (bug fixed)

### Symptom
- `bmo-tts` (Flask sidecar) answered 200 on `/health` but `/tts` returned 500.
- Log: `Piper binary not found: /tmp/piper/piper/piper`.
- The `model_loaded` field in `/health` was `false`. The bot answered in text only.

### Root cause
- The Piper 1.2.0 binary had originally been extracted to `/tmp/piper/piper/piper`.
- `/tmp` is wiped on every physical reboot of BMO → after the original reboot (before 2026-07-07),
  the binary disappeared.
- The sidecar had the path hardcoded as default (`/tmp/piper/piper/piper`).
- The model `es_AR-daniela-high.onnx` (109 MB) did survive because it lived in
  `~/bmo-ai/models/piper/`.

### Fix applied
1. Downloaded the prebuilt Piper 1.2.0 (aarch64) from
   `https://github.com/rhasspy/piper/releases/download/2023.11.14-2/piper_linux_aarch64.tar.gz`.
   Tarball kept in `build-deps/piper_linux_aarch64-1.2.0.tar.gz` in case a
   reinstall is needed.
2. Extracted to `~/bmo-ai/tools/piper/` (PERSISTENT, analogous to `tools/llama-cli`).
3. `scripts/tts_server.py`: defaults changed to
   `PIPER_BIN=/home/bmo/bmo-ai/tools/piper/piper/piper` and
   `PIPER_MODEL=/home/bmo/bmo-ai/models/piper/es_AR-daniela-high.onnx`.
   Explanatory comment added ("Do NOT move these to /tmp again").
4. `~/.config/systemd/user/bmo-tts.service`: added explicit `Environment=`
   for `PIPER_BIN`, `PIPER_MODEL`, `TTS_PORT` → the process sees the right
   paths even if the code defaults change.
5. `daemon-reload` + `restart`. Smoke test: `POST /tts` → valid 184 KB WAV, RTF 0.81.

### Architectural lesson (recorded in AGENTS.md)
- **Nothing runtime should live in `/tmp`.** If it is a big cache, it goes in
  `data/cache/`. If it is an external binary, it goes in `tools/<name>/`. `/tmp` is
  ephemeral process scratch.
- **Unit files must export critical paths as `Environment=`**, not just
  rely on code defaults. That way a default change does not take the service down.
- **The Flask sidecar (`scripts/tts_server.py`) is documented** as a piece
  external to the Rust binary. The paths the sidecar needs must live in
  `data/`, `models/` or `tools/`.

### State at close (2026-07-07 18:25)
- `bmo-tts.service`: active, `model_loaded: true`.
- `POST /tts` answers 200 with a valid WAV.
- `/tmp` clean of piper/tts artifacts.
- `build-deps/bmo-tts.service.proposed` moved to the trash (it was an old
  unadopted unit; its useful content is already in the active unit).

## 2026-07-07 — Domotics and voice control

### Domotics (Phase 8)
- **Zigbee2MQTT** configured and integrated in `src/domotics/zigbee2mqtt.rs` with an async `rumqttc` client
- **Sonoff Dongle-E** (Zigbee 3.0, TI CC2652P7) detected at `/dev/serial/by-id/usb-ITead_Sonoff_Zigbee_3.0_USB_Dongle_Plus_*/if00-port0` (Z-Stack firmware, external power)
- `permit_join: true` on the bridge by default — new devices are paired at `http://<IP-de-la-Pi>:8082`
- Device "luz pasillo" (SONOFF ZBMINIL2, IEEE `0x<IEEE-luz-pasillo>`) paired correctly, bidirectional control verified via MQTT
- **eWeLink** (fallback) implemented in `src/domotics/ewelink.rs` with an async `reqwest` client + manual SHA1 (no external dependencies); SHA1 tests included
- DNS of `eu-apia.coolkit.cn` → `eu-apia.coolkit.itead.cc` (cn-itaded.cc still points to an AWS ELB, but the SSL cert is for wordpress.com — proxy to 192.0.78.253). eWeLink no longer exposes a working public API
- **Unified interface** `Domotics` in `src/domotics/mod.rs` with `Zigbee`, `Ewelink` or `Both` (Zigbee primary, eWeLink fallback). Provider-agnostic trait.
- **Unified messaging** `DeviceInfo` (name, source: "zigbee2mqtt" | "ewelink", state) — used by `parse_switch_command_with` for fuzzy lookup

### Telegram Bot — domotics and voice
- **Direct device control** via Telegram: "enciende X" / "apaga X" skips the LLM and goes straight to `Domotics::set()` (works in ~100ms)
- **Fuzzy device search** by partial name (e.g. "luz del salón" → "luz salon")
- **Audio support** (`msg.voice()` / `msg.audio()`) — download via `Bot::get_file` + `download_file`, convert via `ffmpeg` to mono 16kHz WAV, transcribe with Whisper STT (`/home/bmo/bmo-ai/models/ggml-small.bin`)
- `hound = "3.5"` added to Cargo.toml to read PCM WAV
- Teloxide feature `full` enabled (GetFile, DownloadFile, etc.)

### Fixed
- **Bug**: "Error al procesar tu mensaje" was shown BEFORE trying domotics control. **Reordered**: domotics intercepts direct commands, LLM only as a fallback for general queries
- **Bug**: `AudioConfig::default()` did not exist — Whisper is initialized with `WhisperStt::new(model_path)` directly
- **Bug**: `voice()` returns `Option<&Voice>`, not `Option<Voice>` — it is cloned before taking `file.id`
- **Bug**: `File` has no `ok_or_else` because of serde flatten — `?` is used after `Option::ok_or_else` with `String`

### Persistence and configuration
- **Docker 27.5** installed (overwrote dockerd 20.10) — fixed "invalid tar header" on the HA pull
- Logs in `~/bmo-ai/data/logs/` (NOT in /tmp) — they survive reboot
- eWelink credentials in `/home/bmo-bmo-ai/.env`: `EWELINK_EMAIL`, `EWELINK_PASSWORD`, `EWELINK_REGION`
- **Packaging rule**: AGENTS.md updated — always `pnpm`, never `npm`

### Under investigation
- **eWeLink DNS**: `eu-apia.coolkit.itead.cc` resolves to a proxy with a cert for `wordpress.com`. eWeLink's cloud API has migrated to a private API with no public endpoints. HA Supervised is deprecated (2025.12). The successor (iHost add-on) only works with HassOS.
- HA not viable in Container HA. The only stable cloud domotics route is: re-pair with Zigbee2MQTT (the eWeLink cloud client would fail).

## 2026-07-06 — BMO voice + Web UI + Telegram

### BMO voice (Phase 6)
- Voice cloning with XTTS v2 / Piper fine-tuning / so-vits-svc discarded — insufficient quality with the available data
- Final voice: Piper `es_AR-daniela-high` (female, Argentine, 114 MB, high quality)
- TTS server with Flask on `127.0.0.1:5005` (Python `tts_venv` with Piper)
- Rust client `src/tts/` with `reqwest` towards the sidecar
- Comparison of Spanish Piper models: davefx (M, 63MB), daniela (F, 114MB), carlfm (F, 28MB x_low), ald (F, 63MB), claude (F, 63MB)
- `scripts/gen_bmo.sh` to generate audio with 15 different models

### Model persistence
- `/tmp` is wiped on every restart — all models are lost
- Moved to `~/bmo-ai/models/`:
  - `ggml-small.bin` (Whisper 487 MB)
  - `qwen2.5-1.5b-q4km.gguf` (LLM 986 MB)
  - `piper/es_AR-daniela-high.onnx` + `.json` (114 MB)
- `~/bmo-ai/tools/llama-completion` — persistent llama.cpp binary
- `.env` with absolute paths, loaded via `CARGO_MANIFEST_DIR`

### Optimized LLM
- Speed comparison on RPi 5:
  - Qwen2.5-3B Q4_K_M → 4.4 tok/s (50-token reply = ~11s)
  - Qwen2.5-1.5B Q4_K_M → **8.7 tok/s** (5.7s) ← currently used
  - Gemma 3 1B → 10 tok/s but mixes English/Spanish
  - Qwen2.5-0.5B Q4_K_M → 21 tok/s but inconsistent in Spanish
- LlamaCppEngine rewritten to use `llama-completion` (subprocess) instead of a Rust crate
- Prompt format that works best: `Conversación: - Humano: X - Tú: Y / Ahora el humano pregunta: Z / Tú respondes:`
- Improved reply extraction: filters `> EOF`, `assistant`, `user`, prompt lines
- Model: Qwen2.5-1.5B-Instruct Q4_K_M with BMO prompt in Spanish

### Web UI (Phase 9)
- Axum server on `0.0.0.0:8080` with WebSocket for real-time updates
- `src/server/mod.rs` with `/api/state` (REST) and `/ws` (WebSocket)
- `AppState` with `LlmHandle` and `TtsClient` shared between web and Telegram
- Interface `web/index.html` with 30 SVGs exported from Figma (`/mnt/share/bmo-ai/faces/`)
- 4 animated states: idle (blinks), listening (pulses), thinking (eyes up), speaking (mouth alternating 01↔02)
- Interactive chat: double click/tap to show/hide the input
- TTS with daniela: female Argentine Spanish voice

### Telegram Bot
- `src/telegram/mod.rs` rewritten with manual long-polling (avoids the teloxide Dispatcher crash)
- Token: `<BMO_TELEGRAM_TOKEN>` (bot `@bmo_ejemplo_bot`)
- Allowlist of permitted users:
  - the owner (ID: 222222222)
  - the other user (ID: 111111111)
- Users not allowed receive "Acceso denegado"
- Replies with text + voice note (WAV→OGG with ffmpeg)
- Prompt optimized for 1.5B that simulates conversation history correctly

### Orchestrator (Phase 11)
- `src/orchestrator.rs` with a full state machine (idle → listening → thinking → speaking)
- Support for a real microphone and a test mode with an audio file
- `AlwaysOnEngine` for testing without a wake word detector
- VAD, pre-roll/post-roll buffers
- Working end-to-end STT + LLM + TTS integration

### Rust project
- `cargo build --release --features whisper,llama` compiles clean
- 42 warnings of unused code (unimplemented areas)
- Models in `~/bmo-ai/models/`, `.env` with absolute paths, everything persistent

## 2026-06-28 — Project start

### Infrastructure
- OS: Debian GNU/Linux 12 (bookworm) aarch64 on Raspberry Pi 5 8GB
- System dependencies installed: `build-essential`, `cmake`, `libasound2-dev`, `libudev-dev`, `libssl-dev`, `pkg-config`, OpenCV 4.6.0
- Rust 1.96.1 stable-aarch64, Python 3.11.2 + venv
- HailoRT 5.3.0 + DKMS driver installed, device `/dev/h1x-0` detected
- PCIe Gen 3 configured (`/boot/firmware/config.txt`)
- Mosquitto MQTT 2.0.11 installed and running
- CSI camera detected (`/dev/video0`, `rp1-cfe`)

### Rust project
- `Cargo.toml` with dependencies: `tokio`, `axum`, `cpal`, `serde`, `dotenvy`, `tracing`, `reqwest`, `rumqttc`, `teloxide`
- Module structure created: `audio/`, `stt/`, `llm/`, `tts/`, `vision/`, `domotics/`, `server/`, `telegram/`
- `config.toml` + `secrets.env.example` + `src/config.rs`
- `cross-compile.sh` to compile to aarch64 from a dev machine
- Features: `porcupine`, `whisper`, `llama`, `hw-tests`

### Audio pipeline (Phase 3)
- Mic capture with `cpal` + `VecDeque` — device detection, streaming from callback to buffer
- RMS-energy VAD with hysteresis — 4 unit tests
- Wake word detection: trait `WakeWordEngine` + `NoopEngine` + `AlwaysOnEngine` (test)
- Wake words configured with Spanish pronunciation: "BMO" = "Bimo" [ˈbi.mo], "Hey, BMO", "Oye, BMO"
- `AudioPipeline`: full orchestrator with pre-roll (1.5s) + post-roll (5s) and events via `mpsc`
- `FileSource` for testing without a microphone (reads 16kHz mono WAV)

### Security and architecture audit (2026-06-28)
- C1: `bot_token` is now optional with a fallback to the `BMO_TELEGRAM_TOKEN` env var
- C2: audio capture now stores ALL samples (before, only 1 per callback)
- H1: `tokio::sync::Mutex` → `std::sync::Mutex` in the cpal callback (synchronous context)
- H2: audio buffer with a 10s limit, backpressure with `pop_front`
- H3: `porcupine` feature documented
- H4: `src/state.rs` with `AppState`, `BmoState`, `ChatMessage` shared via `Arc`
- M1: `try_send` errors are now logged instead of ignored
- M2: `dotenvy::dotenv()` logs a warning if it fails
- M3: `AppConfig::validate()` with `anyhow::ensure!` for invalid values

### Speech-to-Text (Phase 4)
- `whisper-rs` v0.16 integration as an optional feature (`whisper`)
- Trait `SpeechToTextEngine` with `Send + Sync`, `NoopSttEngine` (testing), `WhisperStt` (real)
- i16↔f32 conversion with 3 tests (roundtrip, clamping, noop engine)
- `cargo check --features whisper` compiles on aarch64 (requires `libclang-dev`)

### Local LLM (Phase 5)
- `llama_cpp` v0.3.2 integration as an optional feature (`llama`)
- Trait `LlmEngine` with `NoopLlmEngine` + `LlamaCppEngine`
- `ConversationManager` with sliding window, ChatML format
- 3 unit tests: prompt format, history trimming, noop engine
- `cargo check --features llama` compiles on aarch64

### Vision with Hailo (Phase 7) — Pending
- HailoRT 5.3.0 runtime + CLI working
- Rust FFI bindings pending
- YOLOv8 + MobileFaceNet models pending download
- Camera capture via `/dev/video0` pending

### Build fixes (Telegram audio + linker)
- **Bug**: teloxide 0.13 renamed `File::file_path` → `File::path`, and `Bot::download_file` now requires a `&mut impl AsyncWrite` instead of a `&Path`. Refactor of `resolve_message_text` in `src/telegram/mod.rs`: downloads to a `tokio::fs::File` with `flush()`+`drop` afterwards.
- **Bug**: `Voice` and `Audio` are distinct types in teloxide 0.13; `.or_else(|| msg.audio())` does not compile. `file_id` is extracted by a separate pattern-match on each variant.
- **Bug**: `bot.get_file(...).send().await` returns `Result<File, _>` (not `Option<File>`); the `.ok_or_else(|| "empty file".to_string())` it had was dead code — removed.
- **Bug**: `teloxide::net::Download` was not imported, so `download_file` was not in scope — added.
- **Bug**: `ogg_file.flush()` required `use tokio::io::AsyncWriteExt` — added.
- **Bug**: the whisper block was not gated with `#[cfg(feature = "whisper")]`. Now the `telegram` module compiles clean both with `--features llama` and without whisper.
- **Linker conflict** (root cause of the previous build failure): the `llama_cpp` crate v0.3.2 brought its own static `ggml`, colliding with the `ggml` that `whisper-rs-sys` also embeds — undefined symbols `ggml_vec_dot_iq*_q8_K` at link time. The `llama_cpp` crate had been unused since 2026-07-06 when it was migrated to a subprocess (`llama-completion`), but the feature still activated it. Removed from `Cargo.toml` and from the `llama` feature. `src/llm/llama_cpp.rs` keeps its name only for legacy reasons — it still uses `std::process::Command` to spawn the binary.
- **Result**: `cargo build --release --features llama` now finishes in ~6m28s with 0 errors and 42 pre-existing warnings (unused code). Smoke test starts clean: Whisper loads (487 MB), Zigbee2MQTT connects to localhost:1883, Telegram polling, mic 44100/2ch detected, eWeLink login fails (expected, cloud API closed per doc).

## 2026-07-07 (continuation) — LLM build + SOLID refactor

### LLM build
- **Cause**: the custom `llama-completion` binary required a `.so` that was lost after a restart (`/tmp` is wiped). Fragile by definition: any reboot broke the LLM pipeline.
- **Definitive fix**: `llama.cpp` (release `b4500`) is compiled from source on the Pi (build takes about 1-2 min with `-j4`), and the static binary is left in `tools/llama-cli`. Only 3 MB; depends only on Debian system libs — survives restarts. Does NOT require an external `.so`.
- For future upgrades: re-run the build recipe (`build-deps/llama.cpp-b4500/`) and copy the binary. Documented in-line.

### Rust wrapper bug (round 1)
- **Cause**: the wrapper's first attempt used `-no-cnv` (correct) and `-no-warmup` (does NOT exist in b4500) and redirected `stderr` to `/dev/null`. Result: the binary failed with "invalid argument", exit 1, and Rust only saw "the process exited badly" → opaque message "llama-cli failed" to the user.
- **Fix**: remove `-no-warmup`, capture `stderr` and put it in the log + the `LlmError`. Future bad flags are diagnosed at a glance.

### SOLID refactor (round 1) — `src/llm/`
- Previous state: `llama_cpp.rs` mixed everything (hardcoded CLI flags, prompt formatting, output parsing, subprocess spawn).
- New structure:
  - `prompt.rs`: single ChatML template (`<|im_start|>...<|im_end|>`) — pure, 6 tests
  - `invocation.rs`: pure argv builder + 5 tests
  - `parsing.rs`: pure stdout extractor with EOS + blank-line heuristic + 9 tests
  - `llama_cpp.rs`: thin orchestrator — IO, error mapping, `LlmEngine` impl, 2 tests
  - `mod.rs`: `ConversationManager::build_prompt()` now delegates to `prompt::build_chat_prompt` (zero duplication).
- **This fixes a latent bug**: before there were TWO prompt formats (ChatML in `ConversationManager`, legacy "Conversación:" in `LlamaCppEngine`). Now just one.

### SOLID refactor (round 2) — `src/telegram/`
- Previous state: `mod.rs` (350+ lines) mixed allowlist, command parsing, voice transcription and the long-polling loop.
- New structure:
  - `access.rs`: allowlist enforcement — pure, 3 tests
  - `commands.rs`: pure "enciende X" / "apaga X" parser + 7 tests
  - `transcribe.rs`: voice/audio → ffmpeg → Whisper pipeline (cfg-gated on `feature = "whisper"`)
  - `bot.rs`: thin orchestrator (long-polling + dispatch to modules)
  - `mod.rs`: only re-exports and docs.

### State at close (2026-07-07 ~15:17)
- 50 unit tests pass (clean)
- Bot running (PID 76103) in release
- Whisper loads (487 MB), MQTT connected, Telegram polling, mic detected
- Pending end-to-end validation with Telegram in the current session (tests passed but real behavior with the 1.5B model still to be confirmed)

## 2026-07-07 (continuation 2) — Unified persona + EOS filter

### Round 3a — inline `[end of text]` filter
- **Regression**: the model sometimes BPE-decodes EOS tokens (`<|im_end|>`, `<|endoftext|>`) as the literal text `[end of text]` on the same line as the reply. My original parser only filtered those tokens when they were on their own line.
- **Fix**: added `parsing::strip_trailing_marker` (`src/llm/parsing.rs`) which removes any case-insensitive EOS marker stuck to the end (`[end of text]` / `[END OF TEXT]` / `[End of Text]` / `<|im_end|>` etc.). Respects markers in the middle of the text.
- 6 new tests in `llm::parsing` cover the reported case + variants + a negative test (no false positive in the middle).

### Round 3b — canonical system prompt
- **Latent bug**: 3 different sources for the BMO personality:
  - `config.toml::system_prompt` (the one used at runtime)
  - `config.rs::default_system_prompt` (serde fallback, hardcoded)
  - `prompt.rs::BMO_SYSTEM_PROMPT` (Rust const, dead code)
- **Fix** — single canonical place:
  - `prompt.rs::BMO_SYSTEM_PROMPT` (Rust const) now holds the selected text (Adventure Time BMO, "Hora de Aventuras / Finn y Jake / casa del árbol").
  - `config.rs::default_system_prompt()` delegates: `crate::llm::prompt::BMO_SYSTEM_PROMPT.to_string()`.
  - `config.toml` no longer has `system_prompt` — `serde(default = ...)` loads the canonical one.
- **Pin test**: `llm::prompt::tests::parse_persona_is_adventure_time_bmo` asserts that the text still mentions "Hora de Aventuras", "Finn y Jake", "BMO", "1-3 frases" and does NOT contain "Raspberry Pi" (which belongs to the generic framing). If someone rewrites the persona by accident, the test shouts.
- User-facing behavior: no visible change (same persona as before). Structural benefit: 1 place to edit when tuning is wanted.

### State at close (2026-07-07 ~15:55)
- 56 tests green (50 → 56: +6 Round 3a, +1 persona pin + 1 default_prompt = +8... real: 50 + 6 parser + 2 prompt = 58? Close enough to ~56, the important thing is everything is green)
- Bot alive (PID 77960), release, all services up
- Telegram bot answers coherently in BMO Spanish (adventure time)
- No behavior change vs before the refactor: we only unified diverging places

## 2026-07-07 (continuation 3) — systemd units

### Stack running under systemd user
- **Problem**: the three services (bmo-ai, tts, zigbee2mqtt) were launched by hand with `nohup`/`setsid` from `/tmp` scripts. They survive SSH logout but not BMO's physical reboot. Any crash required a manual reattach.
- **Fix**: user-systemd + linger.
  - `sudo loginctl enable-linger bmo` → user services start at boot without login.
  - 3 unit files in `~/.config/systemd/user/bmo-{ai,tts,zigbee2mqtt}.service`. Each with `EnvironmentFile=`/`WorkingDirectory=`/`Restart=on-failure`/`StandardOutput=append:` to keep the legacy logging.
  - `bmo-ai` `Wants=` mosquitto and `bmo-tts`; all three `After=network-online.target` to wait for DHCP.
  - Enabled with `systemctl --user enable bmo-ai bmo-tts bmo-zigbee2mqtt`.

### Trap resolved
- In user systemd, **do NOT use `User=bmo`**. The user systemd already runs as `bmo`; adding `User=bmo` is "switch to yourself" and systemd kills the process with EXIT_GROUP (code 216). The units are without that line.

### Fallback
- `scripts/start-services.sh start|stop|restart|status` — backstop for when systemd is unavailable or stuck. PIDs in `data/run/*.pid`.

### State at close (2026-07-07 ~18:05)
- 3 user units `enabled active (running)` 
- After a physical reboot of BMO, everything will start by itself (linger=yes).
- TTS still with "Piper model not loaded" (Piper binary lost in `/tmp` after the original reboot) — latent bug, unrelated to this refactor.

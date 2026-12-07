<!-- Cámaras › Directo: the live view with rewind, sound and walkie-talkie.
     The playlist is a sliding window over the archive (one hour by
     default), so any browser can go back through it. Native controls only
     draw a seek bar for live streams on some browsers (none on Android
     Chrome), hence our own slider over `video.seekable`. -->
<script lang="ts">
  import Hls from 'hls.js';
  import { cameras } from '../lib/cameras.svelte';
  import { settings } from '../lib/settings.svelte';
  import { api, get } from '../lib/api';
  import { toast } from '../lib/toast.svelte';
  import { router } from '../lib/router.svelte';
  import CamerasHeader from '../components/CamerasHeader.svelte';
  import Icon from '../components/Icon.svelte';

  const LIVE_LAG = 5; // seconds behind the newest segment we call «live»
  let video: HTMLVideoElement;
  let hls: Hls | null = null;
  let status = $state('Conectando al directo…');
  let label = $state('Conectando…');
  let live = $state(false);
  let max = $state(1);
  let value = $state(1);
  let dragging = false;
  let muted = $state(true);

  const clock = (ms: number) => new Date(ms).toLocaleTimeString('es-ES', { hour: '2-digit', minute: '2-digit', second: '2-digit' });
  const behindText = (seconds: number) => {
    const s = Math.round(seconds), m = Math.floor(s / 60);
    return m ? `−${m} min ${String(s % 60).padStart(2, '0')} s` : `−${s} s`;
  };
  function windowRange() {
    const s = video?.seekable;
    return s && s.length ? { start: s.start(0), end: s.end(s.length - 1) } : null;
  }
  function liveEdge(range: { start: number; end: number }) {
    const sync = hls && Number.isFinite(hls.liveSyncPosition) ? (hls.liveSyncPosition as number) : range.end - LIVE_LAG;
    return Math.max(range.start, Math.min(sync, range.end));
  }
  function playingDate() {
    if (hls?.playingDate) return hls.playingDate.getTime();
    const v = video as HTMLVideoElement & { getStartDate?: () => Date };
    if (v.getStartDate) { const start = v.getStartDate().getTime(); if (Number.isFinite(start)) return start + video.currentTime * 1000; }
    const range = windowRange();
    return range ? Date.now() - (liveEdge(range) - video.currentTime + LIVE_LAG) * 1000 : Date.now();
  }
  function seekTo(time: number) {
    const range = windowRange();
    if (range) video.currentTime = Math.max(range.start, Math.min(time, liveEdge(range)));
    video.play().catch(() => {});
  }
  function seekToLive() { const range = windowRange(); if (range) seekTo(liveEdge(range)); }
  function render() {
    const range = windowRange();
    if (!range) return;
    const edge = liveEdge(range);
    max = Math.max(1, Math.round(edge - range.start));
    if (!dragging) value = Math.round(video.currentTime - range.start);
    const behind = edge - (dragging ? range.start + value : video.currentTime);
    live = behind < 3 && !video.paused;
    label = behind < 3 ? 'En directo' : `${behindText(behind)} · ${clock(dragging ? Date.now() - (behind + LIVE_LAG) * 1000 : playingDate())}`;
  }

  // (Re)start the player for the chosen camera.
  $effect(() => {
    const url = cameras.api('archive.m3u8');
    const startAt = Number(router.query.get('t')) || 0;
    let started = false;
    status = 'Conectando al directo…';
    const onReady = () => {
      if (started) return;
      started = true;
      status = 'Puedes retroceder hasta una hora.';
      if (startAt) video.addEventListener('playing', () => seekTo(video.currentTime - (playingDate() - startAt * 1000) / 1000), { once: true });
      else seekToLive();
      video.play().catch(() => {});
    };
    if (Hls.isSupported()) {
      // No catch-up speed or max latency: either would drag a rewound view
      // back to the live edge.
      const player = new Hls({ liveSyncDuration: LIVE_LAG, maxBufferLength: 10, backBufferLength: 90 });
      hls = player;
      player.loadSource(url);
      player.attachMedia(video);
      player.on(Hls.Events.LEVEL_LOADED, onReady);
      player.on(Hls.Events.ERROR, (_, data) => {
        if (!data.fatal) return;
        if (data.type === Hls.ErrorTypes.NETWORK_ERROR) { status = 'Reconectando con el directo…'; setTimeout(() => player.startLoad(), 3000); }
        else if (data.type === Hls.ErrorTypes.MEDIA_ERROR) player.recoverMediaError();
        else status = 'No se pudo conectar al directo.';
      });
    } else if (video.canPlayType('application/vnd.apple.mpegurl')) {
      video.src = url;
      video.addEventListener('loadedmetadata', onReady, { once: true });
    } else {
      status = 'Este navegador no soporta HLS.';
    }
    const timer = setInterval(render, 1000);
    return () => {
      clearInterval(timer);
      hls?.destroy();
      hls = null;
      video.removeAttribute('src');
    };
  });

  function toggleSound() {
    muted = !muted;
    video.muted = muted;
    video.play().catch(() => {});
  }

  // ---- Walkie-talkie: hold to talk through BMO's speaker -------------------
  let recorder: MediaRecorder | null = null;
  let stream: MediaStream | null = null;
  let chunks: Blob[] = [];
  let pressed = false;
  let wasMuted = true;
  let limit = 0;
  let talking = $state(false);
  let sending = $state(false);
  let sent = $state(false);
  let elapsed = $state(0);
  let ticker = 0;
  const onCamera = $derived(cameras.current?.talk === 'camera');
  /** Longest message: the camera speaker takes 16 s, BMO's 20 s. */
  const maxSeconds = $derived(onCamera ? 16 : 20);
  const idleStatus = $derived(onCamera
    ? `El directo se silencia mientras hablas. Hasta ${maxSeconds} s por mensaje.`
    : 'El directo se silencia mientras hablas.');
  let pttStatus = $state('');
  const seconds = (s: number) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`;

  async function startTalking(event: Event) {
    event.preventDefault();
    if (recorder || sending) return;
    pressed = true;
    wasMuted = video.muted;
    video.muted = true;
    talking = true;
    sent = false;
    pttStatus = 'Grabando; suelta para enviar.';
    try {
      stream = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: true, noiseSuppression: true }, video: false });
      const preferred = ['audio/webm;codecs=opus', 'audio/mp4', 'audio/ogg;codecs=opus'].find((t) => MediaRecorder.isTypeSupported(t));
      recorder = preferred ? new MediaRecorder(stream, { mimeType: preferred }) : new MediaRecorder(stream);
      chunks = [];
      recorder.ondataavailable = (e) => { if (e.data.size) chunks.push(e.data); };
      recorder.onstop = sendRecording;
      recorder.start(250);
      const started = Date.now();
      elapsed = 0;
      ticker = window.setInterval(() => { elapsed = (Date.now() - started) / 1000; }, 250);
      limit = window.setTimeout(stopTalking, maxSeconds * 1000);
      if (!pressed) stopTalking();
    } catch {
      resetTalking();
      pttStatus = window.isSecureContext ? 'No se pudo acceder al micrófono.' : 'El micrófono web requiere HTTPS.';
    }
  }
  function stopTalking(event?: Event) {
    event?.preventDefault();
    pressed = false;
    if (recorder && recorder.state === 'recording') recorder.stop();
    else if (!recorder) resetTalking();
  }
  function resetTalking() {
    clearTimeout(limit);
    clearInterval(ticker);
    stream?.getTracks().forEach((track) => track.stop());
    stream = null;
    recorder = null;
    video.muted = wasMuted;
    talking = false;
  }
  async function sendRecording() {
    const mime = recorder?.mimeType || 'audio/webm';
    const blob = new Blob(chunks, { type: mime });
    resetTalking();
    sending = true;
    pttStatus = 'Enviando a BMO…';
    try {
      const response = await fetch(`/api/walkie-talkie${cameras.query()}`, { method: 'POST', headers: { 'Content-Type': mime }, body: blob });
      if (response.status === 409) throw new Error('Ya se está reproduciendo otro mensaje; prueba en un momento.');
      if (!response.ok) throw new Error(onCamera ? 'La cámara no ha podido reproducir el mensaje.' : '');
      pttStatus = onCamera ? 'Mensaje reproducido en el altavoz de la cámara.' : 'Mensaje reproducido en el altavoz de BMO.';
      sent = true;
    } catch (error) {
      pttStatus = (error instanceof Error && error.message) || 'No se pudo reproducir el mensaje.';
    } finally {
      sending = false;
    }
  }

  // ---- Volume of the speaker the walkie-talkie plays on -------------------
  // The camera's own speaker is a per-camera setting (50 % = as recorded);
  // BMO's is the system volume of Ajustes › Voz. Releasing the slider (or
  // a ± tap, after a short pause) saves it and plays a test chime there.
  let volume = $state<number | null>(null);
  let volumeTimer = 0;
  $effect(() => {
    const talk = cameras.current?.talk;
    const id = cameras.id;
    if (talk === 'camera') {
      if (!settings.value) void settings.load();
      volume = settings.value?.cameras[id]?.speaker_volume_percent ?? 50;
    } else if (talk === 'bmo') {
      volume = null;
      get<{ volume: number }>('/api/volume').then((r) => { volume = Math.round(r.volume * 100); }).catch(() => { volume = null; });
    }
  });
  async function saveVolume() {
    clearTimeout(volumeTimer);
    if (volume === null) return;
    const id = cameras.id;
    try {
      if (onCamera) {
        await settings.save({ cameras: { [id]: { speaker_volume_percent: volume } } });
        const test = await fetch(`/api/cameras/${encodeURIComponent(id)}/speaker-test`, { method: 'POST' });
        if (!test.ok && test.status !== 409) toast.show('La cámara no ha podido hacer la prueba de sonido.', true);
      } else {
        const result = await api<{ volume: number }>('PUT', '/api/volume', { volume: volume / 100, preview: true });
        volume = Math.round(result.volume * 100);
        toast.show('Volumen guardado ✓');
      }
    } catch (error) {
      toast.show(`No se pudo cambiar el volumen: ${(error as Error).message}`, true);
    }
  }
  function stepVolume(delta: number) {
    if (volume === null) return;
    volume = Math.max(0, Math.min(100, volume + delta));
    clearTimeout(volumeTimer);
    volumeTimer = window.setTimeout(saveVolume, 600);
  }
</script>

<svelte:window onpointerup={(e) => { if (pressed) stopTalking(e); }} onpointercancel={(e) => { if (pressed) stopTalking(e); }} />

<main class="page wide">
  <CamerasHeader />
  <div class="tv">
    <!-- svelte-ignore a11y_media_has_caption -->
    <video bind:this={video} controls autoplay muted playsinline ontimeupdate={render}></video>
    <span class="badge-live" class:on={live}>{label}</span>
  </div>
  <div class="dvr">
    <button type="button" class="icon" aria-label="Retroceder 30 segundos" onclick={() => seekTo(video.currentTime - 30)}><Icon name="rewind" /></button>
    <input type="range" min="0" {max} step="1" bind:value aria-label="Retroceder en el directo"
      oninput={() => { dragging = true; render(); }}
      onchange={() => { const range = windowRange(); dragging = false; if (range) seekTo(range.start + value); }}>
    <button type="button" class="icon" aria-label="Avanzar 30 segundos" onclick={() => seekTo(video.currentTime + 30)}><Icon name="forward" /></button>
  </div>
  <div class="controls">
    <button type="button" onclick={toggleSound}><Icon name={muted ? 'mute' : 'sound'} />{muted ? 'Activar sonido' : 'Silenciar'}</button>
    <button type="button" disabled={live} onclick={seekToLive}>Ir al directo</button>
  </div>
  {#if cameras.current?.talk}
  <section class="card talk" aria-labelledby="talk">
    <div class="talk-head">
      <span class="talk-icon" class:camera={onCamera}><Icon name="mic" /></span>
      <div>
        <h2 id="talk">{onCamera ? 'Hablar por la cámara' : 'Hablar por BMO'}</h2>
        <p class="detail">{onCamera ? `Suena en el altavoz de ${cameras.current.name}, no en BMO.` : 'Suena en el altavoz de BMO.'}</p>
      </div>
    </div>
    <button type="button" class="ptt" class:talking disabled={sending}
      onpointerdown={startTalking} oncontextmenu={(e) => e.preventDefault()}
      onkeydown={(e) => { if ((e.key === ' ' || e.key === 'Enter') && !e.repeat) startTalking(e); }}
      onkeyup={(e) => { if (e.key === ' ' || e.key === 'Enter') stopTalking(e); }}>
      <span class="ptt-label"><Icon name="mic" />{talking ? 'Suelta para enviar' : sending ? 'Enviando…' : 'Mantén para hablar'}</span>
      {#if talking}<span class="ptt-time">{seconds(elapsed)} de {seconds(maxSeconds)}</span>{/if}
    </button>
    <p class="status" class:sent aria-live="polite">{pttStatus || idleStatus}</p>
    <hr>
    <div class="slider-head">
      <label for="talk-volume">{onCamera ? 'Volumen del altavoz' : 'Volumen de BMO'}</label>
      <output for="talk-volume">{volume === null ? 'No disponible' : `${volume} %`}</output>
    </div>
    <div class="volume">
      <button type="button" class="step" aria-label="Bajar el volumen" disabled={volume === null} onclick={() => stepVolume(-5)}><Icon name="minus" size={18} /></button>
      <input id="talk-volume" type="range" min="0" max="100" step="1" disabled={volume === null} bind:value={volume} onchange={saveVolume}>
      <button type="button" class="step" aria-label="Subir el volumen" disabled={volume === null} onclick={() => stepVolume(5)}><Icon name="plus" size={18} /></button>
    </div>
    <small class="detail">{onCamera ? '50 % es el volumen original de la cámara. Al soltar suena un pitido de prueba allí.' : 'El mismo volumen que en Ajustes › Voz. Al soltar suena el «tilín».'}</small>
  </section>
  {/if}
  <p class="muted">{status}</p>
</main>

<style>
  .tv { position: relative; border-radius: 20px; overflow: hidden; background: #000; }
  video { display: block; width: 100%; aspect-ratio: 16 / 9; background: #000; }
  .badge-live { position: absolute; top: 12px; left: 12px; min-height: 26px; padding: 0 10px; border-radius: 13px; background: rgba(0, 0, 0, .6);
    color: #fff; font-size: .75rem; font-weight: 700; display: inline-flex; align-items: center; gap: 6px; font-variant-numeric: tabular-nums; }
  .badge-live::before { content: ''; width: 6px; height: 6px; border-radius: 50%; background: #9bb7af; }
  .badge-live.on { background: #c8372d; }
  .badge-live.on::before { background: #fff; }
  .dvr { display: flex; gap: 8px; align-items: center; }
  .dvr input { flex: 1; min-width: 0; height: 32px; }
  .controls { display: flex; gap: 8px; flex-wrap: wrap; }
  .talk { display: flex; flex-direction: column; gap: 14px; margin: 0; }
  .talk h2 { margin: 0; font-size: 1.06rem; }
  .talk-head { display: flex; gap: 12px; align-items: center; }
  .talk-icon { width: 44px; height: 44px; flex: none; border-radius: 14px; display: grid; place-items: center; background: var(--bmo-container); color: var(--bmo-on-container, var(--bmo-text)); }
  .talk-icon.camera { background: var(--bmo-blue-bg); color: var(--bmo-blue-icon); }
  .detail { margin: 2px 0 0; color: var(--bmo-muted); font-size: .8rem; }
  .ptt { min-height: 64px; border: 0; border-radius: 18px; padding: 0 18px; display: flex; align-items: center; justify-content: center; gap: 10px;
    background: var(--bmo-red-bg); color: var(--bmo-red-ink); font: 600 1rem var(--bmo-font); touch-action: none; user-select: none; -webkit-user-select: none; }
  .ptt.talking { background: var(--bmo-red); color: #fff; justify-content: space-between; }
  .ptt-label { display: inline-flex; align-items: center; gap: 10px; }
  .ptt-time { font-size: .85rem; font-variant-numeric: tabular-nums; }
  .status { margin: 0; color: var(--bmo-muted); font-size: .8rem; }
  .status.sent { color: var(--bmo-green-ink); }
  .talk hr { border: 0; border-top: 1px solid var(--bmo-line); margin: 0; width: 100%; }
  .slider-head { display: flex; justify-content: space-between; align-items: baseline; font-size: .95rem; }
  .slider-head output { color: var(--bmo-primary); font-weight: 600; font-variant-numeric: tabular-nums; }
  .volume { display: flex; align-items: center; gap: 10px; }
  .volume input { flex: 1; min-width: 0; height: 32px; }
  .step { width: 36px; height: 36px; flex: none; border: 0; border-radius: 50%; padding: 0; display: grid; place-items: center; background: var(--bmo-surface-2); color: var(--bmo-text); }
  .muted { margin: 0; color: var(--bmo-muted); font-size: .875rem; }
</style>

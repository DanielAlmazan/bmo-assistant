<!-- Cámaras › Directo: the live view with rewind, sound and walkie-talkie.
     The playlist is a sliding window over the archive (one hour by
     default), so any browser can go back through it. Native controls only
     draw a seek bar for live streams on some browsers (none on Android
     Chrome), hence our own slider over `video.seekable`. -->
<script lang="ts">
  import Hls from 'hls.js';
  import { cameras } from '../lib/cameras.svelte';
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
  let pttStatus = $state('El directo se silencia mientras hablas.');

  async function startTalking(event: Event) {
    event.preventDefault();
    if (recorder || sending) return;
    pressed = true;
    wasMuted = video.muted;
    video.muted = true;
    talking = true;
    pttStatus = 'Grabando; suelta para enviar.';
    try {
      stream = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: true, noiseSuppression: true }, video: false });
      const preferred = ['audio/webm;codecs=opus', 'audio/mp4', 'audio/ogg;codecs=opus'].find((t) => MediaRecorder.isTypeSupported(t));
      recorder = preferred ? new MediaRecorder(stream, { mimeType: preferred }) : new MediaRecorder(stream);
      chunks = [];
      recorder.ondataavailable = (e) => { if (e.data.size) chunks.push(e.data); };
      recorder.onstop = sendRecording;
      recorder.start(250);
      limit = window.setTimeout(stopTalking, 20000);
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
      const response = await fetch('/api/walkie-talkie', { method: 'POST', headers: { 'Content-Type': mime }, body: blob });
      if (!response.ok) throw new Error();
      pttStatus = 'Mensaje reproducido en el altavoz de BMO.';
    } catch {
      pttStatus = 'No se pudo reproducir el mensaje.';
    } finally {
      sending = false;
    }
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
  <section class="talk" aria-labelledby="talk">
    <h2 id="talk">Hablar por BMO</h2>
    <button type="button" class="ptt" class:talking disabled={sending}
      onpointerdown={startTalking} oncontextmenu={(e) => e.preventDefault()}
      onkeydown={(e) => { if ((e.key === ' ' || e.key === 'Enter') && !e.repeat) startTalking(e); }}
      onkeyup={(e) => { if (e.key === ' ' || e.key === 'Enter') stopTalking(e); }}>
      <Icon name="mic" />{talking ? 'Hablando… suelta para enviar' : 'Mantén para hablar'}
    </button>
    <p class="muted">{pttStatus}</p>
  </section>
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
  .talk { display: flex; flex-direction: column; gap: 10px; }
  .talk h2 { margin: 0; }
  .ptt { min-height: 56px; border: 0; background: var(--bmo-red-bg); color: var(--bmo-red-ink); font-size: 1rem; touch-action: none; user-select: none; -webkit-user-select: none; }
  .ptt.talking { background: #c8372d; color: #fff; }
  .muted { margin: 0; color: var(--bmo-muted); font-size: .875rem; }
</style>

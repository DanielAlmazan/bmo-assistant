<!-- Cámaras › Grabaciones: the archive on a timeline, cat events, clips. -->
<script lang="ts">
  import Hls from 'hls.js';
  import { onMount } from 'svelte';
  import { cameras } from '../lib/cameras.svelte';
  import { router } from '../lib/router.svelte';
  import { BmoTimeline } from '../lib/timeline.js';
  import CamerasHeader from '../components/CamerasHeader.svelte';
  import Icon from '../components/Icon.svelte';

  // «Ver» on a cat starts this long before it was detected.
  const LEAD_MS = 3000;
  // A downloaded event keeps this much before its start and after its end,
  // and is cut at the server's longest clip.
  const CLIP_LEAD_S = 5, CLIP_TAIL_S = 5, CLIP_MAX_S = 30 * 60;
  // An event with no end older than this was left open by a restart; its
  // clip then covers this much after the start.
  const STALE_OPEN_MS = 3600e3, UNKNOWN_END_MS = 60e3;
  // A recorded playlist covers this much time around the requested moment.
  const VOD_BEFORE_S = 120, VOD_AFTER_S = 3600;
  // Closer than this to «now» plays the live playlist instead.
  const LIVE_THRESHOLD_MS = 30e3;
  const fmt = (d: number) => new Date(d).toLocaleString('es-ES', { weekday: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit', second: '2-digit' });
  const hms = (d: number) => new Date(d).toLocaleTimeString('es-ES', { hour: '2-digit', minute: '2-digit', second: '2-digit' });
  /** «2 min 05 s», «40 s». */
  function span(ms: number) {
    const s = Math.max(1, Math.round(ms / 1000)), m = Math.floor(s / 60);
    return m ? `${m} min ${String(s % 60).padStart(2, '0')} s` : `${s} s`;
  }

  interface Coverage { spans: [number, number][]; events: [number, number, number][]; now: number }
  /** A cat event as the list shows it. `ongoing`: the cat is still there. */
  interface CatItem { start: number; end: number; ongoing: boolean; unknownEnd?: boolean; confidence: number; thumbnail?: string }
  interface Row { media: number; wall: number; duration: number }
  let player: HTMLVideoElement;
  let canvas: HTMLCanvasElement;
  let timeline: BmoTimeline;
  let hls: Hls | null = null;
  let coverage = $state<Coverage>({ spans: [], events: [], now: Date.now() });
  let items = $state<CatItem[]>([]);
  let mode: 'live' | 'vod' | null = null;
  let table: Row[] = [];
  let vodEnd = 0;
  // While a seek is loading, the player still reports the old position:
  // the timeline must not jump back to it.
  let settling = false;
  let requested = 0;
  let status = $state('Cargando…');
  let clipLength = $state(300);
  let center = $state(Date.now());
  let shown = $state(10);
  let legacy = $state<{ started_at: string; path: string }[]>([]);
  const download = $derived.by(() => {
    const from = Math.floor(center / 1000), to = Math.min(from + clipLength, Math.floor(Date.now() / 1000));
    return `${cameras.api('archive/clip.mp4')}?from=${from}&to=${Math.max(to, from + 1)}`;
  });
  const events = $derived(items.slice().reverse());
  /** The whole event as an MP4, a few seconds either side. */
  function eventClip(item: CatItem) {
    const from = Math.floor(item.start / 1000) - CLIP_LEAD_S;
    const end = Math.min(Math.ceil(item.end / 1000) + CLIP_TAIL_S, Math.floor(coverage.now / 1000));
    const to = Math.min(Math.max(end, from + 1), from + CLIP_MAX_S);
    return `${cameras.api('archive/clip.mp4')}?from=${from}&to=${to}`;
  }

  function parsePlaylist(text: string) {
    const rows: Row[] = [];
    let media = 0, date: number | null = null, duration = 0;
    for (const line of text.split('\n')) {
      if (line.startsWith('#EXT-X-PROGRAM-DATE-TIME:')) date = Date.parse(line.slice(25));
      else if (line.startsWith('#EXTINF:')) duration = parseFloat(line.slice(8));
      else if (line && !line.startsWith('#')) {
        const last = rows[rows.length - 1];
        const wall = date ?? (last ? last.wall + last.duration * 1000 : 0);
        rows.push({ media, wall, duration });
        media += duration;
        date = null;
      }
    }
    return rows;
  }
  // Position of a moment in the loaded playlist; `null` when the playlist
  // doesn't reach it (before its first segment or after its last one).
  function mediaFor(ms: number) {
    if (!table.length || ms < table[0].wall) return null;
    for (const row of table) {
      if (ms < row.wall) return row.media; // in a gap: the next recording
      if (ms < row.wall + row.duration * 1000) return row.media + (ms - row.wall) / 1000;
    }
    return null;
  }
  function wallFor(media: number) {
    let found = table[0];
    for (const row of table) { if (row.media > media) break; found = row; }
    return found ? found.wall + (media - found.media) * 1000 : null;
  }
  function wallNow() {
    if (mode === 'vod') return wallFor(player.currentTime);
    if (hls?.playingDate) return hls.playingDate.getTime();
    return Date.now();
  }
  function load(src: string, start?: number) {
    hls?.destroy();
    hls = null;
    if (Hls.isSupported()) {
      hls = new Hls(mode === 'live' ? { liveSyncDuration: 5, maxBufferLength: 10 } : { startPosition: start ?? -1, maxBufferLength: 20, backBufferLength: 60 });
      hls.loadSource(src);
      hls.attachMedia(player);
      hls.on(Hls.Events.ERROR, (_, data) => {
        if (!data.fatal) return;
        if (data.type === Hls.ErrorTypes.MEDIA_ERROR) hls?.recoverMediaError();
        else status = 'No se pudo cargar el vídeo.';
      });
    } else if (player.canPlayType('application/vnd.apple.mpegurl')) {
      player.src = src;
      if (start != null) player.addEventListener('loadedmetadata', () => { player.currentTime = start; }, { once: true });
    } else {
      status = 'Este navegador no soporta HLS.';
      return;
    }
    player.play().catch(() => {});
  }
  function playLive() {
    settling = true;
    mode = 'live';
    table = [];
    load(cameras.api('archive.m3u8'));
    timeline.setCursor(coverage.now);
    status = 'En directo.';
  }
  async function playAt(ms: number) {
    if (ms >= Date.now() - LIVE_THRESHOLD_MS) return playLive();
    const request = ++requested;
    settling = true;
    if (mode === 'vod') {
      const media = mediaFor(ms);
      if (media != null && ms < vodEnd - 2000) { player.currentTime = media; player.play().catch(() => {}); describe(ms); return; }
    }
    const from = Math.floor(ms / 1000) - VOD_BEFORE_S, to = Math.min(from + VOD_BEFORE_S + VOD_AFTER_S, Math.floor(Date.now() / 1000));
    const src = `${cameras.api('archive.m3u8')}?from=${from}&to=${to}`;
    try {
      const response = await fetch(src);
      if (request !== requested) return; // a newer seek took over
      if (response.status === 404) { settling = false; status = 'No hay grabación en ese momento.'; return; }
      if (!response.ok) throw new Error();
      const rows = parsePlaylist(await response.text());
      if (request !== requested) return;
      if (!rows.length) { settling = false; status = 'No hay grabación en ese momento.'; return; }
      table = rows;
    } catch { if (request === requested) { settling = false; status = 'No se pudo cargar la grabación.'; } return; }
    const last = table[table.length - 1];
    vodEnd = last.wall + last.duration * 1000;
    mode = 'vod';
    load(src, mediaFor(ms) ?? 0);
    describe(ms);
  }
  function describe(ms: number) {
    const inside = coverage.spans.some(([s, e]) => ms >= s && ms <= e);
    status = `${inside ? 'Viendo' : 'Sin grabación justo ahí; siguiente tramo tras'} ${fmt(ms)}`;
  }
  function jumpCat(direction: number) {
    const at = timeline.center, starts = coverage.events.map(([s]) => s);
    const target = direction < 0 ? starts.filter((s) => s < at - LEAD_MS - 5000).pop() : starts.find((s) => s > at + 1000);
    if (target == null) { status = direction < 0 ? 'No hay gatos antes.' : 'No hay gatos después.'; return; }
    seeCat(target);
  }
  function seeCat(start: number) {
    timeline.setCursor(start - LEAD_MS);
    void playAt(start - LEAD_MS);
    window.scrollTo({ top: 0, behavior: 'smooth' });
  }
  async function loadCoverage() {
    const now = Math.floor(Date.now() / 1000);
    const response = await fetch(`${cameras.api('archive/coverage')}?from=${now - 72 * 3600}&to=${now}`);
    if (!response.ok) throw new Error();
    const data = await response.json();
    const serverNow = Date.parse(data.now);
    items = data.events.map((e: { started_at: string; ended_at?: string; confidence: number; thumbnail?: string }) => {
      const start = Date.parse(e.started_at);
      if (e.ended_at) return { start, end: Date.parse(e.ended_at), ongoing: false, confidence: e.confidence, thumbnail: e.thumbnail };
      // No end: the cat is still there, unless a restart left the event open.
      const ongoing = serverNow - start < STALE_OPEN_MS;
      return { start, end: ongoing ? serverNow : start + UNKNOWN_END_MS, ongoing, unknownEnd: !ongoing, confidence: e.confidence, thumbnail: e.thumbnail };
    });
    coverage = {
      spans: data.spans.map((s: { start: string; end: string }) => [Date.parse(s.start), Date.parse(s.end)]),
      events: items.map((i) => [i.start, i.ongoing ? i.start + 5000 : i.end, i.confidence]),
      now: serverNow,
    };
    const oldest = coverage.spans.length ? coverage.spans[0][0] : coverage.now - 24 * 3600e3;
    timeline.setData({ spans: coverage.spans, events: coverage.events, now: coverage.now, oldest });
  }
  async function loadLegacy() {
    const response = await fetch(`/api/recordings${cameras.query()}`);
    if (!response.ok) return;
    legacy = (await response.json()).recordings ?? [];
  }
  const legacyUrl = (path: string) => {
    const [date, file] = path.split('/');
    return `/api/recordings/${encodeURIComponent(date)}/${encodeURIComponent(file)}${cameras.query()}`;
  };

  function ensureTimeline() {
    timeline ??= new BmoTimeline(canvas, {
      onScrub: (ms: number) => { status = `Suelta para ver ${fmt(ms)}`; center = ms; },
      onSeek: (ms: number) => { center = ms; void playAt(ms); },
    });
  }

  onMount(() => {
    ensureTimeline();
    const ended = () => { if (mode === 'vod') void playAt(vodEnd + 500); };
    const update = () => { if (settling) return; const ms = wallNow(); if (ms != null) { timeline.setCursor(ms); center = timeline.center; } };
    const settled = () => { settling = false; };
    player.addEventListener('playing', settled);
    player.addEventListener('seeked', settled);
    player.addEventListener('ended', ended);
    player.addEventListener('timeupdate', update);
    const refresh = setInterval(() => loadCoverage().catch(() => {}), 60e3);
    const follow = setInterval(() => {
      if (mode === 'live' && !timeline.interacting) {
        timeline.setData({ spans: coverage.spans, events: coverage.events, now: Date.now(), oldest: coverage.spans.length ? coverage.spans[0][0] : Date.now() - 24 * 3600e3 });
      }
    }, 5e3);
    return () => { clearInterval(refresh); clearInterval(follow); hls?.destroy(); };
  });

  // Reload when the camera changes.
  $effect(() => {
    void cameras.id;
    ensureTimeline();
    mode = null;
    status = 'Cargando…';
    loadCoverage().then(() => {
      const t = Number(router.query.get('t'));
      if (t) seeCat(t * 1000); else playLive();
    }).catch(() => { status = 'No se pudo cargar el archivo.'; });
    loadLegacy().catch(() => {});
  });
</script>

<main class="page wide">
  <CamerasHeader />
  <div class="tv">
    <!-- svelte-ignore a11y_media_has_caption -->
    <video bind:this={player} controls muted playsinline></video>
  </div>
  <canvas bind:this={canvas} class="timeline" aria-label="Línea de tiempo: arrastra para moverte, pellizca para acercar"></canvas>
  <div class="bar">
    <button type="button" class="icon" aria-label="Alejar" onclick={() => timeline.zoom(2)}>−</button>
    <button type="button" class="icon" aria-label="Acercar" onclick={() => timeline.zoom(1 / 2)}>+</button>
    <button type="button" class="small" onclick={() => jumpCat(-1)}>← Gato</button>
    <button type="button" class="small" onclick={() => jumpCat(1)}>Gato →</button>
    <span class="grow"></span>
    <button type="button" class="small" onclick={playLive}>Directo</button>
  </div>
  <div class="bar">
    <span class="legend"><i class="rec"></i>grabado</span>
    <span class="legend"><i class="cat"></i>gato</span>
    <span class="grow"></span>
    <label for="clip-length" class="sr-only">Duración del clip</label>
    <select id="clip-length" bind:value={clipLength}>
      <option value={60}>1 min</option><option value={300}>5 min</option><option value={900}>15 min</option><option value={1800}>30 min</option>
    </select>
    <a class="button small" href={download} download><Icon name="download" size={18} />Descargar</a>
  </div>
  <p class="muted">{status}</p>

  <section class="group" aria-labelledby="cats">
    <h2 id="cats">Gatos</h2>
    {#if events.length}
      <div class="list">
        {#each events.slice(0, shown) as item (item.start)}
          <div class="item cat">
            <button type="button" class="thumb" onclick={() => seeCat(item.start)} aria-label={`Ver el gato de ${fmt(item.start)}`}>
              {#if item.thumbnail}
                <img src={item.thumbnail} alt="" loading="lazy" width="64" height="64">
              {:else}
                <span class="tile-icon c-red"><Icon name="camera" /></span>
              {/if}
            </button>
            <span class="grow">
              <span class="title">{fmt(item.start)}</span>
              <small>{item.ongoing ? 'Sigue ahí' : item.unknownEnd ? 'Fin sin registrar' : `hasta las ${hms(item.end)} · ${span(item.end - item.start)}`} · {Math.round(item.confidence * 100)} %</small>
            </span>
            <button type="button" class="icon" aria-label={`Ver el gato de ${fmt(item.start)}`} onclick={() => seeCat(item.start)}><Icon name="play" size={20} /></button>
            <a class="button icon" href={eventClip(item)} download aria-label={`Descargar el gato de ${fmt(item.start)}`}><Icon name="download" size={20} /></a>
          </div>
        {/each}
      </div>
      {#if events.length > shown}<button type="button" onclick={() => (shown += 20)}>Mostrar más</button>{/if}
    {:else}
      <p class="muted">No hay gatos en el archivo.</p>
    {/if}
  </section>

  {#if legacy.length}
    <section class="group" aria-labelledby="legacy">
      <h2 id="legacy">Bloques antiguos de una hora</h2>
      <p class="muted">Grabados antes del archivo continuo; se borran solos al cumplir el periodo de conservación.</p>
      <div class="list">
        {#each legacy as block (block.path)}
          <div class="item"><span class="grow">{fmt(Date.parse(block.started_at))}</span><a class="button small" href={legacyUrl(block.path)} download>MP4</a></div>
        {/each}
      </div>
    </section>
  {/if}
</main>

<style>
  .tv { border-radius: 20px; overflow: hidden; background: #000; }
  video { display: block; width: 100%; max-height: 65vh; aspect-ratio: 16 / 9; background: #000; }
  .timeline { display: block; width: 100%; height: 84px; cursor: grab; user-select: none; -webkit-user-select: none; }
  .timeline:active { cursor: grabbing; }
  .bar { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; font-variant-numeric: tabular-nums; }
  .bar .grow { flex: 1; }
  .bar select { min-height: 36px; }
  .legend { display: inline-flex; align-items: center; gap: 6px; font-size: .875rem; color: var(--bmo-muted); }
  .legend i { display: inline-block; width: 14px; height: 8px; border-radius: 2px; }
  .legend .rec { background: var(--bmo-primary); }
  .legend .cat { background: var(--bmo-yellow); }
  .muted { margin: 0; color: var(--bmo-muted); font-size: .875rem; }
  .cat { gap: 12px; }
  .cat .grow { display: flex; flex-direction: column; min-width: 0; }
  .thumb { flex: none; width: 64px; height: 64px; padding: 0; border: 0; border-radius: 12px; overflow: hidden; background: var(--bmo-surface-2);
    display: inline-flex; align-items: center; justify-content: center; }
  .thumb img { width: 100%; height: 100%; object-fit: cover; display: block; }
  h2 { margin: 0; }
</style>

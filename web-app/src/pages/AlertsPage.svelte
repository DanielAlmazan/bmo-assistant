<!-- Cámaras › Avisos: cat detection and Telegram alerts, general and per camera. -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { cameras } from '../lib/cameras.svelte';
  import { settings, type CameraSettings } from '../lib/settings.svelte';
  import CamerasHeader from '../components/CamerasHeader.svelte';
  import Row from '../components/Row.svelte';
  import Switch from '../components/Switch.svelte';

  onMount(() => { void settings.load(); void cameras.load(); });
  const s = $derived(settings.value);
  const busy = $derived(!s || settings.saving);
  const CONFIDENCE = [40, 50, 60, 70, 80, 90];
  const COOLDOWN: [number, string][] = [[0, 'Sin límite'], [5, '5 min'], [10, '10 min'], [15, '15 min'], [30, '30 min'], [60, '1 h'], [120, '2 h']];

  function schedule(change: Partial<{ enabled: boolean; start: string; end: string }>) {
    if (s) void settings.save({ alert_schedule: { ...s.alert_schedule, ...change } });
  }
  function camera(id: string, patch: CameraSettings) {
    return settings.save({ cameras: { [id]: patch } });
  }
  // Only one camera watches the litter box: marking one unmarks the rest.
  function litter(id: string, on: boolean) {
    const patch: Record<string, CameraSettings> = { [id]: { litter_box: on } };
    if (on) for (const cam of cameras.list) if (cam.id !== id && s?.cameras?.[cam.id]?.litter_box) patch[cam.id] = { litter_box: false };
    return settings.save({ cameras: patch });
  }
  // Where the detector's square sits while the slider is being dragged.
  let dragging = $state<Record<string, number>>({});
  let zoneOpen = $state<Record<string, boolean>>({});
  function position(id: string): number {
    return dragging[id] ?? s?.cameras?.[id]?.detect_position_percent ?? 50;
  }
  async function place(id: string, value: number) {
    await camera(id, { detect_position_percent: value });
    delete dragging[id];
  }
  async function rename(id: string, input: HTMLInputElement) {
    const name = input.value.trim() || null;
    if ((name ?? '') === (s?.cameras?.[id]?.name ?? '')) return;
    await camera(id, { name });
    if (!settings.error) cameras.rename(id, name);
  }
</script>

<main class="page">
  <CamerasHeader picker={false} />
  <p class="lead">Qué hace BMO cuando sus cámaras ven a los gatos. Los cambios se aplican al momento.</p>
  {#if s && !settings.visionAvailable}
    <p class="notice warn">La visión no está en marcha (desactivada en <code>config.toml</code> o detenida). Los ajustes se guardan, pero no tendrán efecto hasta que arranque.</p>
  {/if}
  {#if settings.error}<p class="notice error">{settings.error}</p>{/if}

  <section class="group" aria-labelledby="g-general">
    <h2 id="g-general" class="eyebrow">Todas las cámaras</h2>
    <div class="list">
      <Row title="Detectar gatos" hint="Analiza las cámaras con la Hailo y guarda los gatos en Grabaciones. El directo sigue igual.">
        <Switch label="Detectar gatos" checked={s?.cat_detection ?? false} disabled={busy} onchange={(v) => settings.save({ cat_detection: v })} />
      </Row>
      <Row title="Confianza mínima" hint="Más alta, menos falsos avisos; más baja, detecta mejor de noche." id="confidence">
        <select id="confidence" disabled={busy || !s?.cat_detection} value={String(s?.cat_min_confidence_percent ?? 60)}
          onchange={(e) => settings.save({ cat_min_confidence_percent: Number(e.currentTarget.value) })}>
          {#each CONFIDENCE as value (value)}<option value={String(value)}>{value} %</option>{/each}
          {#if s && !CONFIDENCE.includes(s.cat_min_confidence_percent)}<option value={String(s.cat_min_confidence_percent)}>{s.cat_min_confidence_percent} %</option>{/if}
        </select>
      </Row>
      <Row title="Ignorar gatos sobre personas" hint="Descarta «gatos» dentro de una persona (piernas, ropa). No avisará de un gato en tu regazo.">
        <Switch label="Ignorar gatos sobre personas" checked={s?.ignore_cats_on_person ?? false} disabled={busy || !s?.cat_detection} onchange={(v) => settings.save({ ignore_cats_on_person: v })} />
      </Row>
      <Row title="Avisos por Telegram" hint="Una foto al grupo cuando entra un gato en el plano.">
        <Switch label="Avisos por Telegram" checked={s?.cat_alerts ?? false} disabled={busy} onchange={(v) => settings.save({ cat_alerts: v })} />
      </Row>
    </div>
  </section>

  <section class="group" aria-labelledby="g-when">
    <h2 id="g-when" class="eyebrow">Cuándo avisar</h2>
    <div class="list">
      <Row title="Limitar a un horario" hint="Fuera de la franja los gatos se registran, pero no se avisa.">
        <Switch label="Limitar a un horario" checked={s?.alert_schedule.enabled ?? false} disabled={busy || !s?.cat_alerts} onchange={(v) => schedule({ enabled: v })} />
      </Row>
      {#if s?.alert_schedule.enabled}
        <div class="item times">
          <label for="from">De</label><input id="from" type="time" step="60" value={s.alert_schedule.start} disabled={busy || !s.cat_alerts} onchange={(e) => schedule({ start: e.currentTarget.value })}>
          <label for="to">a</label><input id="to" type="time" step="60" value={s.alert_schedule.end} disabled={busy || !s.cat_alerts} onchange={(e) => schedule({ end: e.currentTarget.value })}>
        </div>
      {/if}
      <Row title="Tiempo entre avisos" hint="Evita una ráfaga si el gato entra y sale. Para todas las cámaras juntas." id="cooldown">
        <select id="cooldown" disabled={busy || !s?.cat_alerts} value={String(s?.alert_cooldown_minutes ?? 0)}
          onchange={(e) => settings.save({ alert_cooldown_minutes: Number(e.currentTarget.value) })}>
          {#each COOLDOWN as [value, text] (value)}<option value={String(value)}>{text}</option>{/each}
          {#if s && !COOLDOWN.some(([v]) => v === s.alert_cooldown_minutes)}<option value={String(s.alert_cooldown_minutes)}>{s.alert_cooldown_minutes} min</option>{/if}
        </select>
      </Row>
    </div>
  </section>

  {#each cameras.list as cam (cam.id)}
    {@const own = s?.cameras?.[cam.id] ?? {}}
    <section class="group" aria-labelledby={`cam-${cam.id}`}>
      <div class="cam-head">
        <h2 id={`cam-${cam.id}`} class="eyebrow">{cam.name}</h2>
        <a href={cam.id === 'main' ? '/live' : `/live?camera=${encodeURIComponent(cam.id)}`}>Ver en directo</a>
      </div>
      {#if !cam.vision}
        <p class="notice warn">Esta cámara no tiene la detección configurada en este equipo, así que estos ajustes no tienen efecto.</p>
      {/if}
      <div class="list">
        <Row title="Nombre" hint="Cómo la llama BMO en la web, la pantalla y los avisos." id={`name-${cam.id}`}>
          <input id={`name-${cam.id}`} type="text" maxlength="40" enterkeyhint="done" autocomplete="off"
            value={own.name ?? ''} placeholder={cam.default_name} disabled={busy}
            onchange={(e) => rename(cam.id, e.currentTarget)}
            onkeydown={(e) => { if (e.key === 'Enter') e.currentTarget.blur(); }}>
        </Row>
        <Row title="Vigila el arenero" hint="Sus gatos cuentan como visitas al arenero: registro por gato en Cámaras › Eventos y aviso si alguno cambia de hábitos.">
          <Switch label={`${cam.name} vigila el arenero`} checked={own.litter_box ?? false} disabled={busy} onchange={(v) => litter(cam.id, v)} />
        </Row>
        <Row title="Detectar movimiento y personas" hint="Guarda lo que se mueve aunque no se reconozca un gato, y a las personas que aparezcan en cualquier parte de la imagen; los cambios de luz no cuentan. Después BMO mira si era uno de tus gatos. Sin aviso de Telegram.">
          <Switch label={`Detectar movimiento y personas en ${cam.name}`} checked={own.motion_detection ?? own.litter_box ?? false} disabled={busy} onchange={(v) => camera(cam.id, { motion_detection: v })} />
        </Row>
        <Row title="Detectar gatos" hint={s?.cat_detection ? 'Apagada, esta cámara no busca gatos; las demás siguen.' : 'Apagada en general: enciéndela arriba.'}>
          <Switch label={`Detectar gatos en ${cam.name}`} checked={own.cat_detection ?? true} disabled={busy || !s?.cat_detection} onchange={(v) => camera(cam.id, { cat_detection: v })} />
        </Row>
        {#if cam.vision}
          <details class="zone" bind:open={zoneOpen[cam.id]}>
            <summary>
              <span class="zone-title">Zona que vigila</span>
              <span class="zone-hint">La detección mira un cuadrado de la imagen, sin deformarla. Colócalo donde suelen estar los gatos.</span>
            </summary>
            {#if zoneOpen[cam.id]}
              <div class="zone-frame">
                <img src={`/api/cameras/${encodeURIComponent(cam.id)}/camera.mjpeg`} alt={`Imagen de ${cam.name}`}>
                <div class="zone-square" style:left={`${position(cam.id)}%`} style:transform={`translateX(-${position(cam.id)}%)`}></div>
              </div>
            {/if}
            <input type="range" min="0" max="100" step="1" aria-label={`Zona que vigila ${cam.name}`}
              value={position(cam.id)} disabled={busy || own.cat_detection === false}
              oninput={(e) => { dragging[cam.id] = Number(e.currentTarget.value); }}
              onchange={(e) => place(cam.id, Number(e.currentTarget.value))}>
            <div class="zone-ends"><span>Izquierda</span><span>Centro</span><span>Derecha</span></div>
          </details>
        {/if}
        <Row title="Confianza mínima" id={`conf-${cam.id}`}>
          <select id={`conf-${cam.id}`} disabled={busy || !s?.cat_detection || own.cat_detection === false}
            value={own.cat_min_confidence_percent == null ? '' : String(own.cat_min_confidence_percent)}
            onchange={(e) => camera(cam.id, { cat_min_confidence_percent: e.currentTarget.value === '' ? null : Number(e.currentTarget.value) })}>
            <option value="">Como en general ({s?.cat_min_confidence_percent ?? '–'} %)</option>
            {#each CONFIDENCE as value (value)}<option value={String(value)}>{value} %</option>{/each}
          </select>
        </Row>
        <Row title="Avisos por Telegram" hint={s?.cat_alerts ? 'Apagados, sus gatos se registran pero no se avisa.' : 'Apagados en general: enciéndelos arriba.'}>
          <Switch label={`Avisos de ${cam.name}`} checked={own.cat_alerts ?? true} disabled={busy || !s?.cat_alerts} onchange={(v) => camera(cam.id, { cat_alerts: v })} />
        </Row>
      </div>
    </section>
  {/each}
</main>

<style>
  .times { gap: 8px; flex-wrap: wrap; }
  .times input { flex: 1; min-width: 110px; }
  .cam-head { display: flex; justify-content: space-between; align-items: baseline; gap: 12px; }
  .cam-head h2 { margin-bottom: 0; }
  .cam-head a { font-size: .875rem; font-weight: 600; }
  .list select { max-width: 52%; }
  .list input[type='text'] { width: 44%; min-width: 130px; }
  .zone { padding: 12px 16px; border-top: 1px solid var(--border, rgba(127,127,127,.2)); }
  .zone summary { cursor: pointer; display: flex; flex-direction: column; gap: 2px; list-style: none; }
  .zone summary::-webkit-details-marker { display: none; }
  .zone-title { font-weight: 600; }
  .zone-hint { font-size: .875rem; opacity: .7; }
  .zone-frame { position: relative; margin-top: 12px; border-radius: 10px; overflow: hidden; background: #000; }
  .zone-frame img { display: block; width: 100%; height: auto; min-height: 120px; }
  .zone-square { position: absolute; top: 0; bottom: 0; aspect-ratio: 1; border: 3px solid #FFD600;
    box-shadow: 0 0 0 9999px rgba(0,0,0,.45); border-radius: 4px; }
  .zone input[type='range'] { width: 100%; margin-top: 12px; }
  .zone-ends { display: flex; justify-content: space-between; font-size: .75rem; opacity: .7; }
</style>

<!-- Ajustes: theme, BMO's voice and screen, and a dry run of a sentence. -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { api, get } from '../lib/api';
  import { settings } from '../lib/settings.svelte';
  import { toast } from '../lib/toast.svelte';
  import Row from '../components/Row.svelte';
  import Segmented from '../components/Segmented.svelte';
  import Switch from '../components/Switch.svelte';

  type Theme = 'system' | 'light' | 'dark';
  const themeApi = (window as unknown as { bmoTheme?: { get(): Theme; set(v: Theme): void } }).bmoTheme;
  let theme = $state<Theme>(themeApi?.get() ?? 'system');
  let volume = $state<number | null>(null);
  let brightness = $state(80);
  let tryText = $state('');
  let tryResult = $state<{ kind: 'plan' | 'rejected' | 'llm' | 'error'; lines: string[] } | null>(null);

  onMount(async () => {
    await settings.load();
    if (settings.value) brightness = settings.value.face_brightness_percent;
    try { volume = Math.round((await get<{ volume: number }>('/api/volume')).volume * 100); } catch { volume = null; }
  });

  const s = $derived(settings.value);

  function setTheme(value: Theme) {
    theme = value;
    themeApi?.set(value);
  }

  async function saveVolume() {
    if (volume === null) return;
    try {
      const result = await api<{ volume: number }>('PUT', '/api/volume', { volume: volume / 100, preview: true });
      volume = Math.round(result.volume * 100);
      toast.show('Volumen guardado ✓');
    } catch (error) {
      toast.show(`No se pudo cambiar el volumen: ${(error as Error).message}`, true);
    }
  }

  function sleepPatch(change: Partial<{ enabled: boolean; start: string; end: string }>) {
    if (!s) return;
    void settings.save({ face_sleep: { ...s.face_sleep, ...change } });
  }

  interface Call { tool: string; args: { actions?: { device: string; on: boolean; backend?: string }[]; speak?: boolean; reply?: string; devices?: string[] }; clause: string }
  const TOOLS: Record<string, string> = { control_device: 'Dispositivos', device_status: 'Estado', bmo_settings: 'Ajustes de BMO', get_weather: 'Tiempo', get_time: 'Hora' };
  function describe(call: Call) {
    const label = TOOLS[call.tool] ?? call.tool;
    if (call.tool === 'control_device') {
      const actions = (call.args.actions ?? []).map((a) => `${a.on ? 'encender' : 'apagar'} ${a.device}${a.backend === 'wifi' ? ' (wifi)' : ''}`);
      return `${label}: ${actions.length ? actions.join(', ') : 'solo responde'}${call.args.speak ? ` → dirá «${call.args.reply}»` : ' (en silencio)'}`;
    }
    if (call.tool === 'device_status') return `${label}: ${(call.args.devices ?? []).join(', ') || 'lista de dispositivos'}`;
    return `${label} («${call.clause}»)`;
  }
  async function trySentence(event: Event) {
    event.preventDefault();
    const text = tryText.trim();
    if (!text) return;
    try {
      const result = await api<{ outcome: 'plan' | 'rejected' | 'llm'; reply?: string; calls: Call[]; unknown?: string[] }>('POST', '/api/catalog/try', { text });
      if (result.outcome === 'llm') tryResult = { kind: 'llm', lines: ['No es una orden: lo contestaría el modelo.'] };
      else if (result.outcome === 'rejected') tryResult = { kind: 'rejected', lines: [`No haría nada: ${result.reply ?? ''}`] };
      else {
        const lines = result.calls.map(describe);
        if (result.unknown?.length) lines.push(`Después diría que no sabe lo que es ${result.unknown.map((n) => `«${n}»`).join(', ')}`);
        tryResult = { kind: 'plan', lines };
      }
    } catch (error) {
      tryResult = { kind: 'error', lines: [(error as Error).message] };
    }
  }
</script>

<main class="page">
  <header class="page-head"><h1>Ajustes</h1></header>

  <section class="group" aria-labelledby="g-look">
    <h2 id="g-look" class="eyebrow">Apariencia</h2>
    <div class="list">
      <div class="item stack-row">
        <span class="title">Tema</span>
        <Segmented label="Tema" value={theme} onchange={setTheme} options={[['system', 'Sistema'], ['light', 'Claro'], ['dark', 'Oscuro']]} />
        <small>Solo en este dispositivo. «Sistema» sigue el modo claro u oscuro del móvil.</small>
      </div>
    </div>
  </section>

  {#if settings.error}<p class="notice error">{settings.error}</p>{/if}

  <section class="group" aria-labelledby="g-voice">
    <h2 id="g-voice" class="eyebrow">Voz</h2>
    <div class="list">
      <div class="item stack-row">
        <div class="slider-head"><label class="title" for="volume">Volumen</label><output for="volume">{volume === null ? 'No disponible' : `${volume} %`}</output></div>
        <input id="volume" type="range" min="0" max="100" step="1" disabled={volume === null} bind:value={volume} onchange={saveVolume}>
        <small>El altavoz de BMO. Al soltar suena el «tilín» con el volumen nuevo.</small>
      </div>
      <Row title="Sonido al confirmar" hint="Cuando una orden sale bien, BMO no habla: suena un «tilín». Apagado, silencio total.">
        <Switch label="Sonido al confirmar" checked={s?.confirm_chime ?? false} disabled={!s || settings.saving} onchange={(v) => settings.save({ confirm_chime: v })} />
      </Row>
    </div>
  </section>

  <section class="group" aria-labelledby="g-health">
    <h2 id="g-health" class="eyebrow">Avisos del sistema</h2>
    <div class="list">
      <Row title="Avisar si algo falla" hint="Un mensaje al grupo de Telegram si una cámara deja de grabar, la voz no responde, se pierde Matter o queda poco disco, y otro cuando se arregla.">
        <Switch label="Avisar si algo falla" checked={s?.health_alerts ?? false} disabled={!s || settings.saving} onchange={(v) => settings.save({ health_alerts: v })} />
      </Row>
    </div>
  </section>

  <section class="group" aria-labelledby="g-screen">
    <h2 id="g-screen" class="eyebrow">Pantalla de BMO</h2>
    <div class="list">
      <div class="item stack-row">
        <div class="slider-head"><label class="title" for="brightness">Brillo</label><output for="brightness">{brightness} %</output></div>
        <input id="brightness" type="range" min="10" max="100" step="1" disabled={!s} bind:value={brightness} onchange={() => settings.save({ face_brightness_percent: brightness })}>
        <small>La pantalla no deja regular su luz, así que BMO oscurece la imagen.</small>
      </div>
      <Row title="Subtítulos" hint="Lo que dice BMO y lo que ha entendido, en su pantalla.">
        <Switch label="Subtítulos" checked={s?.face_subtitles ?? false} disabled={!s || settings.saving} onchange={(v) => settings.save({ face_subtitles: v })} />
      </Row>
      <Row title="Dormir por la noche" hint="En esta franja BMO cierra los ojos; si le tocas o le hablas, se despierta un rato.">
        <Switch label="Dormir por la noche" checked={s?.face_sleep.enabled ?? false} disabled={!s || settings.saving} onchange={(v) => sleepPatch({ enabled: v })} />
      </Row>
      {#if s?.face_sleep.enabled}
        <div class="item times">
          <label for="sleep-start">De</label><input id="sleep-start" type="time" step="60" value={s.face_sleep.start} onchange={(e) => sleepPatch({ start: e.currentTarget.value })}>
          <label for="sleep-end">a</label><input id="sleep-end" type="time" step="60" value={s.face_sleep.end} onchange={(e) => sleepPatch({ end: e.currentTarget.value })}>
        </div>
        <Row title="Apagar la pantalla" hint="Tiempo dormido antes de apagarla. Un toque la enciende." id="screen-off">
          <select id="screen-off" value={String(s.face_screen_off_minutes)} onchange={(e) => settings.save({ face_screen_off_minutes: Number(e.currentTarget.value) })}>
            {#each [[0, 'Nunca'], [1, '1 min'], [5, '5 min'], [10, '10 min'], [30, '30 min'], [60, '1 h']] as [value, text] (value)}
              <option value={String(value)}>{text}</option>
            {/each}
            {#if ![0, 1, 5, 10, 30, 60].includes(s.face_screen_off_minutes)}<option value={String(s.face_screen_off_minutes)}>{s.face_screen_off_minutes} min</option>{/if}
          </select>
        </Row>
      {/if}
    </div>
  </section>

  <section class="group" aria-labelledby="g-try">
    <h2 id="g-try" class="eyebrow">Probar una frase</h2>
    <div class="list try">
      <form onsubmit={trySentence}>
        <label for="try-text" class="sr-only">Frase</label>
        <input id="try-text" type="text" bind:value={tryText} placeholder="enciende el monitor y la luz del despacho" autocomplete="off">
        <button type="submit" class="tonal" disabled={!tryText.trim()}>Probar</button>
      </form>
      <small>Muestra qué haría BMO, sin ejecutar nada.</small>
      {#if tryResult}
        <ol class="result" class:error-text={tryResult.kind === 'error'}>{#each tryResult.lines as line, i (i)}<li>{line}</li>{/each}</ol>
      {/if}
    </div>
  </section>
</main>

<style>
  .slider-head { display: flex; justify-content: space-between; align-items: baseline; }
  .slider-head output { color: var(--bmo-muted); font-variant-numeric: tabular-nums; }
  input[type='range'] { width: 100%; height: 32px; }
  .times { gap: 8px; flex-wrap: wrap; }
  .times input { flex: 1; min-width: 110px; }
  .try { padding: 14px 16px; display: flex; flex-direction: column; gap: 8px; }
  .try form { display: flex; gap: 8px; }
  .try input { flex: 1; }
  .try small { color: var(--bmo-muted); }
  .result { margin: 4px 0 0; padding-left: 20px; }
</style>

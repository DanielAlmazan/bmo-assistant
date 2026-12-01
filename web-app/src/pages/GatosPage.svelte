<!-- Cámaras › Gatos: the events BMO has archived (cats the detector saw and
     things that moved), to say who is in each one. Every label goes into the
     gallery the cat identifier learns from. -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { api, get } from '../lib/api';
  import { cameras } from '../lib/cameras.svelte';
  import { toast } from '../lib/toast.svelte';
  import CamerasHeader from '../components/CamerasHeader.svelte';
  import Sheet from '../components/Sheet.svelte';

  type Label = { kind: 'cats'; names: string[] } | { kind: 'not_a_cat' };
  interface Crop { file: string; confidence: number }
  interface Sighting {
    id: string; camera_id: string; started_at?: string; taken_at?: string; crops: Crop[]; label: { label: Label } | null;
    trigger?: 'detector' | 'motion'; kind?: 'movement' | 'person' | 'pet';
  }
  interface ListView { names: string[]; sightings: Sighting[] }

  let all = $state(false);
  let names = $state<string[]>([]);
  let sightings = $state<Sighting[]>([]);
  let loading = $state(true);
  let error = $state('');
  let saving = $state('');
  let open = $state<Sighting | null>(null);
  interface CatDay { visits: number; minutes: number }
  interface LitterView { camera_id: string | null; camera_name: string | null; names: string[]; days: { date: string; cats: Record<string, CatDay>; unknown: number }[] }
  let litter = $state<LitterView | null>(null);
  interface GuessView { guesses: ({ name: string | null; confident: boolean; margin: number } | null)[]; reason?: string }
  let guess = $state<string>('');

  // What BMO thinks the open photo shows (only for the open one: each guess
  // runs the identifier over the whole gallery).
  $effect(() => {
    const sighting = open;
    guess = '';
    if (!sighting || !sighting.crops.length) return;
    guess = 'Pensando…';
    get<GuessView>(`/api/cat-id/sightings/${encodeURIComponent(sighting.id)}/guess`).then((view) => {
      if (open?.id !== sighting.id) return;
      if (view.reason === 'not_installed') guess = 'El identificador no está instalado.';
      else if (view.reason === 'not_enough_labels') guess = `Aún no sé distinguirlos: necesito al menos 3 fotos etiquetadas de cada uno.`;
      else guess = '🔎 Creo que: ' + view.guesses.map((g) => (!g ? '¿?' : `${g.name ?? 'no es un gato'}${g.confident ? '' : ' (no estoy seguro)'}`)).join(', ');
    }).catch(() => { if (open?.id === sighting.id) guess = 'No he podido pensarlo.'; });
  });

  async function load() {
    loading = true;
    try {
      const view = await get<ListView>(`/api/cat-id/sightings?limit=120${all ? '&all=1' : ''}`);
      names = view.names;
      sightings = view.sightings;
      error = '';
    } catch (e) {
      error = e instanceof Error ? e.message : 'No se pudieron cargar los gatos.';
    } finally {
      loading = false;
    }
  }
  onMount(() => {
    void cameras.load();
    void load();
    get<LitterView>('/api/litter?days=7').then((view) => { litter = view; }).catch(() => {});
  });
  const day = (iso: string) => new Date(`${iso}T12:00:00`).toLocaleDateString('es-ES', { weekday: 'short', day: 'numeric' });

  function choiceOf(label: Label | undefined): string | null {
    if (!label) return null;
    if (label.kind === 'not_a_cat') return 'n';
    return label.names.length === 1 ? `c:${label.names[0]}` : 'a';
  }
  const choices = $derived([
    ...names.map((name) => [`c:${name}`, name]),
    ...(names.length >= 2 ? [['a', names.length === 2 ? 'Los dos' : 'Todos']] : []),
    ['n', 'No es un gato'],
  ]);

  async function choose(sighting: Sighting, choice: string) {
    saving = sighting.id;
    try {
      const updated = await api<Sighting>('POST', `/api/cat-id/sightings/${encodeURIComponent(sighting.id)}/label`, { choice });
      if (all) sightings = sightings.map((s) => (s.id === updated.id ? updated : s));
      else sightings = sightings.filter((s) => s.id !== updated.id);
      if (open?.id === updated.id) open = all ? updated : null;
    } catch (e) {
      toast.show(e instanceof Error ? e.message : 'No se pudo guardar', true);
    } finally {
      saving = '';
    }
  }

  const when = (iso: string) => new Date(iso).toLocaleString('es-ES', { weekday: 'short', day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' });
  // `taken_at` is what a server from before events had types sends.
  const at = (s: Sighting) => s.started_at ?? s.taken_at ?? '';
  const cameraName = (id: string) => cameras.list.find((c) => c.id === id)?.name ?? id;
  const img = (s: Sighting, file: string) => `/api/cat-id/sightings/${encodeURIComponent(s.id)}/${file}`;
</script>

<main class="page">
  <CamerasHeader picker={false} />
  <p class="lead">Di quién sale en cada foto. Con cada respuesta BMO aprende a distinguir a tus gatos. Las marcadas «Movimiento» son cosas que se movieron sin que BMO reconociera un gato.</p>
  {#if litter?.camera_id && litter.days.length}
    <section class="group" aria-labelledby="litter">
      <h2 id="litter" class="eyebrow">Arenero · {litter.camera_name}</h2>
      <div class="list litter">
        <table>
          <thead><tr><th scope="col">Día</th>{#each litter.names as name (name)}<th scope="col">{name}</th>{/each}<th scope="col" title="Sin identificar">¿?</th></tr></thead>
          <tbody>
            {#each litter.days as d (d.date)}
              <tr>
                <th scope="row">{day(d.date)}</th>
                {#each litter.names as name (name)}
                  {@const c = d.cats[name]}
                  <td>{c ? c.visits : 0}{#if c?.minutes}<small> · {Math.round(c.minutes)} min</small>{/if}</td>
                {/each}
                <td class="muted">{d.unknown || ''}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
      <small class="meta">Visitas por día. «¿?» son las que BMO aún no sabe de quién son: etiquétalas abajo.</small>
    </section>
  {/if}

  <div class="segmented" role="radiogroup" aria-label="Qué fotos">
    <button type="button" role="radio" aria-checked={!all} onclick={() => { all = false; void load(); }}>Sin etiquetar</button>
    <button type="button" role="radio" aria-checked={all} onclick={() => { all = true; void load(); }}>Todas</button>
  </div>
  {#if error}<p class="notice error">{error}</p>{/if}
  {#if !names.length && !loading}
    <p class="notice warn">Aún no sé cómo se llaman tus gatos: falta <code>BMO_CAT_NAMES</code> en la configuración.</p>
  {/if}

  {#if loading && !sightings.length}
    <p class="empty">Cargando…</p>
  {:else if !sightings.length}
    <p class="empty">{all ? 'BMO aún no ha guardado ningún gato.' : 'No queda ninguna foto por etiquetar. 🐾'}</p>
  {:else}
    <div class="grid">
      {#each sightings as sighting (sighting.id)}
        {@const chosen = choiceOf(sighting.label?.label)}
        <article class="card">
          <button type="button" class="photo" onclick={() => (open = sighting)} aria-label="Ver la foto entera">
            {#if sighting.crops.length}
              <img src={img(sighting, sighting.crops[0].file)} alt={sighting.trigger === 'motion' ? 'Lo que se movió' : 'Gato detectado'} loading="lazy" width="224" height="224">
            {:else}
              <img src={img(sighting, 'frame.jpg')} alt="Foto de la cámara" loading="lazy">
            {/if}
            {#if sighting.crops.length > 1}<span class="badge">{sighting.crops.length} gatos</span>{/if}
            {#if sighting.trigger === 'motion'}<span class="badge motion">Movimiento</span>{/if}
          </button>
          <small class="meta">{when(at(sighting))} · {cameraName(sighting.camera_id)}</small>
          <div class="choices">
            {#each choices as [code, text] (code)}
              <button type="button" class="small" class:tonal={chosen === code} aria-pressed={chosen === code}
                disabled={saving === sighting.id} onclick={() => choose(sighting, code)}>{text}</button>
            {/each}
          </div>
        </article>
      {/each}
    </div>
  {/if}
</main>

{#if open}
  <Sheet title={`${when(at(open))} · ${cameraName(open.camera_id)}`} onclose={() => (open = null)}>
    <img class="frame" src={img(open, 'frame.jpg')} alt="Foto entera de la cámara">
    {#if guess}<p class="guess">{guess}</p>{/if}
    <div class="choices">
      {#each choices as [code, text] (code)}
        <button type="button" class="small" class:tonal={choiceOf(open.label?.label) === code} disabled={saving === open.id}
          onclick={() => open && choose(open, code)}>{text}</button>
      {/each}
    </div>
  </Sheet>
{/if}

<style>
  .grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(160px, 1fr)); gap: 12px; }
  .card { display: flex; flex-direction: column; gap: 8px; padding: 8px; background: var(--bmo-surface); border: 1px solid var(--bmo-line);
    border-radius: var(--bmo-radius); box-shadow: var(--bmo-shadow); }
  .photo { position: relative; padding: 0; border: 0; border-radius: 12px; overflow: hidden; aspect-ratio: 1; background: var(--bmo-surface-2); }
  .photo img { width: 100%; height: 100%; object-fit: cover; display: block; }
  .badge { position: absolute; top: 6px; right: 6px; padding: 2px 8px; border-radius: 10px; background: rgba(0, 0, 0, .6); color: #fff; font-size: .75rem; }
  .badge.motion { right: auto; left: 6px; }
  .meta { color: var(--bmo-muted); font-size: .8125rem; }
  .choices { display: flex; flex-wrap: wrap; gap: 6px; }
  .choices button { flex: 1 1 auto; }
  .frame { width: 100%; border-radius: 12px; }
  .guess { margin: 0; color: var(--bmo-muted); }
  .litter { overflow-x: auto; }
  .litter table { width: 100%; border-collapse: collapse; font-variant-numeric: tabular-nums; }
  .litter th, .litter td { padding: 8px 12px; text-align: left; border-top: 1px solid var(--bmo-line); white-space: nowrap; }
  .litter thead th { border-top: 0; color: var(--bmo-muted); font-weight: 600; font-size: .8125rem; }
  .litter tbody th { font-weight: 500; text-transform: capitalize; }
  .litter small, .muted { color: var(--bmo-muted); }
</style>

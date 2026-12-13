<!-- Cámaras › Eventos: what the cameras archived (pets the detector saw and
     things that moved), to say what each one is and who is in it. Reviewing
     takes two steps (what, then who); every answer goes into the gallery the
     identifier learns from. The litter-box log sits on top. -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { api, get } from '../lib/api';
  import { cameras } from '../lib/cameras.svelte';
  import { toast } from '../lib/toast.svelte';
  import CamerasHeader from '../components/CamerasHeader.svelte';
  import Icon from '../components/Icon.svelte';
  import Sheet from '../components/Sheet.svelte';

  type Kind = 'pet' | 'person' | 'movement';
  interface Box { x_min: number; y_min: number; x_max: number; y_max: number }
  interface Crop { file: string; bbox: Box; confidence: number }
  interface Tag { name: string; source: { by: 'owner' | 'identifier'; confident?: boolean } }
  interface CamEvent {
    id: string; event_id: string; camera_id: string; started_at: string; ended_at?: string; crops: Crop[];
    trigger: 'detector' | 'motion'; kind: Kind; tags: Tag[]; review?: { at: string };
  }
  interface Subject { name: string; kind: 'pet' | 'person' }
  interface ListView { subjects: Subject[]; sightings: CamEvent[] }
  interface CatDay { visits: number; minutes: number }
  interface LitterView { camera_id: string | null; camera_name: string | null; names: string[]; days: { date: string; cats: Record<string, CatDay>; unknown: number }[] }
  interface Reidentified { checked: number; guessed: number; recognised: number; nobody: number; changed: number }
  interface GuessView { guesses: ({ name: string | null; confident: boolean } | null)[]; reason?: string }

  const KINDS: [Kind, string][] = [['pet', 'Mascota'], ['person', 'Persona'], ['movement', 'Nada']];
  const TYPES: [Kind, string][] = [['pet', 'Mascotas'], ['person', 'Personas'], ['movement', 'Movimiento']];

  let all = $state(false);
  // The filter: what is ticked in each list (nothing ticked shows everything).
  let kinds = $state<Kind[]>([]);
  let tags = $state<string[]>([]);
  let cams = $state<string[]>([]);
  let filtering = $state(false);
  let subjects = $state<Subject[]>([]);
  let events = $state<CamEvent[]>([]);
  let loading = $state(true);
  let error = $state('');
  let saving = $state('');
  let litter = $state<LitterView | null>(null);
  // «Re-evaluar pendientes»: running, and what the last run found.
  let reidentifying = $state(false);
  let reidentified = $state('');

  // The event being reviewed and the answer being composed for it.
  let open = $state<CamEvent | null>(null);
  let draftKind = $state<Kind>('movement');
  let draftNames = $state<string[]>([]);
  let touched = $state(false);
  let guess = $state('');

  // The catalogue editor.
  let editing = $state(false);
  let newName = $state('');
  let newKind = $state<'pet' | 'person'>('pet');
  let savingSubjects = $state(false);

  const namesOf = (k: Kind) => subjects.filter((s) => s.kind === k).map((s) => s.name);
  const list = (names: string[]) => (names.length <= 1 ? names.join('') : `${names.slice(0, -1).join(', ')} y ${names[names.length - 1]}`);
  /** Who BMO is sure is in an event nobody reviewed yet. */
  const proposal = (e: CamEvent) => (e.review || e.kind !== 'pet' ? [] : e.tags.filter((t) => t.source.by === 'identifier' && t.source.confident).map((t) => t.name));

  /** Whether the detector opened the event because it saw a person. */
  const personDetection = (e: CamEvent) => e.trigger === 'detector' && e.event_id.startsWith('person-');
  /** A person detection BMO is sure shows nobody (it learnt that from your «Nada»). */
  const nobody = (e: CamEvent) => !e.review && personDetection(e) && e.kind === 'movement';

  /** One line saying what an event is, as far as anyone knows. */
  function what(e: CamEvent): string {
    const names = e.tags.map((t) => t.name);
    if (e.review) {
      if (e.kind === 'pet') return list(names) || 'Mascota';
      if (e.kind === 'person') return names.length ? list(names) : 'Persona';
      return 'Nada';
    }
    const sure = proposal(e);
    if (sure.length) return `BMO cree: ${list(sure)}`;
    if (nobody(e)) return 'BMO cree: nada';
    if (e.kind === 'person') return 'Una persona';
    return e.trigger === 'motion' ? 'Algo se movió' : 'Un gato sin identificar';
  }

  async function load() {
    loading = true;
    reidentified = '';
    try {
      const query = new URLSearchParams({ limit: '120' });
      if (all) query.set('all', '1');
      if (kinds.length) query.set('kind', kinds.join(','));
      if (tags.length) query.set('tag', tags.join(','));
      if (cams.length) query.set('camera', cams.join(','));
      const view = await get<ListView>(`/api/events?${query}`);
      subjects = view.subjects;
      events = view.sightings;
      error = '';
    } catch (e) {
      error = e instanceof Error ? e.message : 'No se pudieron cargar los eventos.';
    } finally {
      loading = false;
    }
  }
  onMount(() => {
    void cameras.load();
    void load();
    get<LitterView>('/api/litter?days=7').then((view) => { litter = view; }).catch(() => {});
  });

  const flip = <T,>(list: T[], value: T) => (list.includes(value) ? list.filter((item) => item !== value) : [...list, value]);
  const active = $derived(kinds.length + tags.length + cams.length);
  /** The ticked filters, to show (and remove) under the bar. */
  const ticked = $derived<[string, () => void][]>([
    ...TYPES.filter(([value]) => kinds.includes(value)).map(([value, text]): [string, () => void] => [text, () => { kinds = flip(kinds, value); }]),
    ...tags.map((name): [string, () => void] => [name, () => { tags = flip(tags, name); }]),
    ...cams.map((id): [string, () => void] => [cameraName(id), () => { cams = flip(cams, id); }]),
  ]);
  function clearFilter() {
    kinds = []; tags = []; cams = [];
    void load();
  }
  /** Tick or untick a whole type; its names go with it. */
  function toggleType(k: Kind) {
    kinds = flip(kinds, k);
    if (k !== 'movement') { const own = namesOf(k); tags = tags.filter((name) => !own.includes(name)); }
    void load();
  }
  /** Tick or untick one name of a type. Unticking one while the whole type
      is ticked leaves the type's other names ticked. */
  function toggleTag(k: Kind, name: string) {
    if (kinds.includes(k)) {
      kinds = kinds.filter((value) => value !== k);
      tags = [...tags, ...namesOf(k).filter((other) => other !== name)];
    } else {
      tags = flip(tags, name);
    }
    void load();
  }
  /** Whether a reviewed event still belongs in the list being shown: one of
      the ticked types, or a ticked name of its own type. */
  function shown(e: CamEvent): boolean {
    if (cams.length && !cams.includes(e.camera_id)) return false;
    if (!kinds.length && !tags.length) return true;
    return kinds.includes(e.kind)
      || e.tags.some((t) => tags.includes(t.name) && subjects.some((s) => s.name === t.name && s.kind === e.kind));
  }

  function review(event: CamEvent) {
    open = event;
    touched = false;
    draftKind = event.kind;
    draftNames = event.review ? event.tags.map((t) => t.name) : proposal(event);
  }

  // What BMO thinks the open photo shows (only for the open one: each guess
  // runs the identifier over the whole gallery). It fills the answer in
  // until the user touches it.
  $effect(() => {
    const event = open;
    guess = '';
    if (!event || !event.crops.length) return;
    // A person the detector saw: the cat identifier has nothing to add. The
    // person identifier already answered on the event itself.
    if (personDetection(event) && !event.review) {
      guess = nobody(event) ? '🔎 BMO cree que no hay nadie.' : 'Si no hay nadie, marca «Nada»: así BMO aprende a reconocerlo.';
      return;
    }
    if (event.kind === 'person' && !event.review) return;
    guess = 'Pensando…';
    get<GuessView>(`/api/events/${encodeURIComponent(event.id)}/guess`).then((view) => {
      if (open?.id !== event.id) return;
      if (view.reason === 'not_installed') { guess = 'El identificador no está instalado.'; return; }
      if (view.reason === 'not_enough_labels') { guess = 'Aún no sé distinguirlos: necesito al menos 3 fotos revisadas de cada uno.'; return; }
      const known = view.guesses.filter((g) => g !== null);
      const sure = known.length === view.guesses.length && known.every((g) => g.confident);
      const names = [...new Set(known.flatMap((g) => (g.name ? [g.name] : [])))];
      if (!names.length) guess = sure ? '🔎 BMO cree que no es ninguna de tus mascotas.' : '🔎 BMO no lo tiene claro.';
      else guess = `🔎 BMO cree: Mascota · ${list(names)}${sure ? '' : ' (no está seguro)'}`;
      if (!event.review && !touched && sure) {
        draftKind = names.length ? 'pet' : 'movement';
        draftNames = names;
      }
    }).catch(() => { if (open?.id === event.id) guess = 'No he podido pensarlo.'; });
  });

  function pickKind(k: Kind) {
    touched = true;
    if (k !== draftKind) draftNames = [];
    draftKind = k;
  }
  function toggleName(name: string) {
    touched = true;
    draftNames = draftNames.includes(name) ? draftNames.filter((n) => n !== name) : [...draftNames, name];
  }
  const canSave = $derived(draftKind !== 'pet' || draftNames.length > 0);

  async function save(event: CamEvent, k: Kind, names: string[]) {
    saving = event.id;
    try {
      const updated = await api<CamEvent>('POST', `/api/events/${encodeURIComponent(event.id)}/review`, { kind: k, names });
      const stays = all && shown(updated);
      events = stays ? events.map((e) => (e.id === updated.id ? updated : e)) : events.filter((e) => e.id !== updated.id);
      if (open?.id === updated.id) open = null;
      if (updated.kind === 'pet') get<LitterView>('/api/litter?days=7').then((view) => { litter = view; }).catch(() => {});
    } catch (e) {
      toast.show(e instanceof Error ? e.message : 'No se pudo guardar', true);
    } finally {
      saving = '';
    }
  }

  const eventos = (n: number) => (n === 1 ? '1 evento' : `${n} eventos`);
  /** The identifier looks at every unreviewed event again, so the labels
      given since each was archived count for it. */
  async function reidentify() {
    reidentifying = true;
    try {
      const done = await api<Reidentified>('POST', '/api/events/reidentify');
      await load();
      if (!done.checked) reidentified = 'No hay ningún evento por revisar con fotos que mirar.';
      else if (!done.guessed) reidentified = 'Aún no sé distinguirlos: necesito al menos 3 fotos revisadas de cada uno.';
      else if (done.recognised || done.nobody) {
        const n = (count: number) => (count === 1 ? 'uno' : String(count));
        const found = [
          done.recognised ? `reconozco a alguien en ${n(done.recognised)}` : '',
          done.nobody ? `creo que en ${n(done.nobody)} no hay nadie` : '',
        ].filter(Boolean).join(' y ');
        reidentified = `He vuelto a mirar ${eventos(done.checked)}. Ahora ${found}: ${done.recognised + done.nobody === 1 ? 'confírmalo' : 'confírmalos'} abajo.`;
      } else if (done.changed) reidentified = `He vuelto a mirar ${eventos(done.checked)} y he cambiado de opinión en ${done.changed === 1 ? 'uno' : done.changed}: ${done.changed === 1 ? 'échale' : 'échales'} un vistazo abajo.`;
      else reidentified = `He vuelto a mirar ${eventos(done.checked)}, pero no he cambiado de opinión en ninguno.`;
      if (done.recognised) get<LitterView>('/api/litter?days=7').then((view) => { litter = view; }).catch(() => {});
    } catch (e) {
      toast.show(e instanceof Error ? e.message : 'No se pudieron re-evaluar', true);
    } finally {
      reidentifying = false;
    }
  }

  async function saveSubjects(next: Subject[]) {
    savingSubjects = true;
    try {
      subjects = (await api<{ subjects: Subject[] }>('PUT', '/api/subjects', { subjects: next })).subjects;
      newName = '';
    } catch (e) {
      toast.show(e instanceof Error ? e.message : 'No se pudo guardar', true);
    } finally {
      savingSubjects = false;
    }
  }
  function addSubject() {
    const name = newName.trim();
    if (name) void saveSubjects([...subjects, { name, kind: newKind }]);
  }

  const when = (iso: string) => new Date(iso).toLocaleString('es-ES', { weekday: 'short', day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' });
  const day = (iso: string) => new Date(`${iso}T12:00:00`).toLocaleDateString('es-ES', { weekday: 'short', day: 'numeric' });
  const cameraName = (id: string) => cameras.list.find((c) => c.id === id)?.name ?? id;
  const img = (e: CamEvent, file: string) => `/api/events/${encodeURIComponent(e.id)}/${file}`;
  const pct = (value: number) => `${Math.max(0, Math.min(1, value)) * 100}%`;
</script>

<main class="page">
  <CamerasHeader picker={false} />
  <p class="lead">Lo que han visto las cámaras. Di qué es cada cosa y quién sale: con cada respuesta BMO aprende a distinguirlos.</p>

  {#if litter?.camera_id && litter.days.length}
    <details class="litter-box" open>
      <summary class="eyebrow">Arenero · {litter.camera_name}</summary>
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
      <small class="meta">Visitas por día. «¿?» son las de un gato que BMO aún no sabe quién es: revísalas abajo.</small>
    </details>
  {/if}

  <section class="group" aria-label="Filtros">
    <div class="bar">
      <div class="segmented" role="radiogroup" aria-label="Qué eventos">
        <button type="button" role="radio" aria-checked={!all} onclick={() => { all = false; void load(); }}>Por revisar</button>
        <button type="button" role="radio" aria-checked={all} onclick={() => { all = true; void load(); }}>Todos</button>
      </div>
      <button type="button" class="icon filter" class:on={active > 0} aria-haspopup="dialog"
        aria-label={active ? `Filtrar (${active} puestos)` : 'Filtrar'} onclick={() => (filtering = true)}>
        <Icon name="filter" />{#if active}<span class="count">{active}</span>{/if}
      </button>
    </div>
    {#if ticked.length}
      <div class="chips" role="group" aria-label="Filtros puestos">
        {#each ticked as [text, remove] (text)}
          <button type="button" class="chip-btn on" aria-label={`Quitar el filtro ${text}`} onclick={() => { remove(); void load(); }}>{text} <Icon name="close" size={14} /></button>
        {/each}
      </div>
    {/if}
  </section>

  {#if !all && (events.length || reidentified)}
    <section class="reidentify" aria-live="polite">
      <button type="button" class="tonal" disabled={reidentifying} onclick={reidentify}>
        {#if reidentifying}<span class="spinner" aria-hidden="true"></span>Re-evaluando eventos…{:else}<Icon name="search" size={20} />Re-evaluar pendientes{/if}
      </button>
      {#if reidentified}
        <p class="notice ok"><Icon name="check" size={20} />{reidentified}</p>
      {:else}
        <small class="meta">{reidentifying
          ? 'Puede tardar un poco: tiene que mirar cada foto. Puedes seguir usando la app.'
          : 'BMO vuelve a mirar las fotos sin revisar con todo lo que ha aprendido desde entonces.'}</small>
      {/if}
    </section>
  {/if}

  {#if error}<p class="notice error">{error}</p>{/if}

  {#if loading && !events.length}
    <p class="empty">Cargando…</p>
  {:else if !events.length}
    <p class="empty">{all ? 'No hay ningún evento así guardado.' : 'No queda nada por revisar. 🐾'}</p>
  {:else}
    <div class="grid">
      {#each events as event (event.id)}
        {@const sure = proposal(event)}
        <article class="card">
          <button type="button" class="photo" onclick={() => review(event)} aria-label={`Revisar el evento: ${what(event)}`}>
            <img src={img(event, event.crops.length ? event.crops[0].file : 'frame.jpg')} alt="" loading="lazy" width="224" height="224">
            <span class="badge">{event.trigger === 'motion' ? 'Movimiento' : 'Detector'}</span>
          </button>
          <strong class="what" class:pending={!event.review}>{what(event)}</strong>
          <small class="meta">{when(event.started_at)} · {cameraName(event.camera_id)}</small>
          <div class="choices">
            {#if sure.length}
              <button type="button" class="small tonal" disabled={saving === event.id} onclick={() => save(event, 'pet', sure)}>Sí, {sure.length > 1 ? 'son ellos' : `es ${sure[0]}`}</button>
              <button type="button" class="small" disabled={saving === event.id} onclick={() => review(event)}>No</button>
            {:else if nobody(event)}
              <button type="button" class="small tonal" disabled={saving === event.id} onclick={() => save(event, 'movement', [])}>Sí, no hay nadie</button>
              <button type="button" class="small" disabled={saving === event.id} onclick={() => review(event)}>No</button>
            {:else}
              <button type="button" class="small" disabled={saving === event.id} onclick={() => review(event)}>{event.review ? 'Cambiar' : 'Revisar'}</button>
            {/if}
          </div>
        </article>
      {/each}
    </div>
  {/if}

  <button type="button" class="small catalogue" onclick={() => (editing = true)}>Quién vive en casa</button>
</main>

{#if open}
  {@const event = open}
  {@const who = draftKind === 'movement' ? [] : namesOf(draftKind)}
  <Sheet title={`${when(event.started_at)} · ${cameraName(event.camera_id)}`} onclose={() => (open = null)}>
    <div class="frame">
      <img src={img(event, 'frame.jpg')} alt="Foto entera de la cámara">
      {#each event.crops as crop (crop.file)}
        <span class="box" style:left={pct(crop.bbox.x_min)} style:top={pct(crop.bbox.y_min)}
          style:width={pct(crop.bbox.x_max - crop.bbox.x_min)} style:height={pct(crop.bbox.y_max - crop.bbox.y_min)}></span>
      {/each}
    </div>
    {#if guess}<p class="guess">{guess}</p>{/if}

    <fieldset class="step">
      <legend>¿Qué es?</legend>
      <div class="segmented" role="radiogroup" aria-label="Qué es">
        {#each KINDS as [value, text] (value)}
          <button type="button" role="radio" aria-checked={draftKind === value} onclick={() => pickKind(value)}>{text}</button>
        {/each}
      </div>
    </fieldset>

    {#if draftKind !== 'movement'}
      <fieldset class="step">
        <legend>¿Quién?{#if draftKind === 'person'} <small>(opcional)</small>{/if}</legend>
        {#if who.length}
          <div class="chips">
            {#each who as name (name)}
              <button type="button" class="chip-btn" aria-pressed={draftNames.includes(name)} onclick={() => toggleName(name)}>{name}</button>
            {/each}
          </div>
        {:else}
          <p class="hint">{draftKind === 'pet' ? 'Aún no hay ninguna mascota apuntada.' : 'Aún no hay ninguna persona apuntada.'}
            <button type="button" class="link" onclick={() => (editing = true)}>Añadir nombres</button></p>
        {/if}
      </fieldset>
    {/if}

    <button type="button" class="primary save" disabled={!canSave || saving === event.id} onclick={() => save(event, draftKind, draftNames)}>
      {draftKind === 'pet' && !draftNames.length ? 'Di qué mascota es' : 'Guardar'}
    </button>
  </Sheet>
{/if}

{#if filtering}
  <Sheet title={`Filtrar (${events.length})`} sticky onclose={() => (filtering = false)}>
    <p class="hint">Marca qué quieres ver: un tipo entero o solo algunos de sus nombres. Sin nada marcado se muestra todo.</p>
    <fieldset class="step">
      <legend>Tipo de evento</legend>
      {#each TYPES as [value, text] (value)}
        {@const names = value === 'movement' ? [] : namesOf(value)}
        <label class="check"><input type="checkbox" checked={kinds.includes(value)}
          indeterminate={!kinds.includes(value) && names.some((name) => tags.includes(name))} onchange={() => toggleType(value)}>{text}</label>
        {#each names as name (name)}
          <label class="check sub"><input type="checkbox" checked={kinds.includes(value) || tags.includes(name)} onchange={() => toggleTag(value, name)}>{name}</label>
        {/each}
      {/each}
    </fieldset>
    {#if cameras.list.length > 1}
      <fieldset class="step">
        <legend>Cámara</legend>
        {#each cameras.list as cam (cam.id)}
          <label class="check"><input type="checkbox" checked={cams.includes(cam.id)} onchange={() => { cams = flip(cams, cam.id); void load(); }}>{cam.name}</label>
        {/each}
      </fieldset>
    {/if}
    {#snippet footer()}
      <button type="button" disabled={!active} onclick={clearFilter}>Quitar filtros</button>
      <button type="button" class="primary" onclick={() => (filtering = false)}>Ver eventos</button>
    {/snippet}
  </Sheet>
{/if}

{#if editing}
  <Sheet title="Quién vive en casa" onclose={() => (editing = false)}>
    <p class="hint">Las mascotas y personas con las que puedes etiquetar un evento. BMO aprende a reconocer a las mascotas con tus respuestas; a las personas, de momento, solo las apuntas tú.</p>
    {#if subjects.length}
      <ul class="subjects">
        {#each subjects as subject (subject.name)}
          <li>
            <span><strong>{subject.name}</strong> <small>{subject.kind === 'pet' ? 'Mascota' : 'Persona'}</small></span>
            <button type="button" class="small" disabled={savingSubjects} aria-label={`Quitar a ${subject.name}`}
              onclick={() => saveSubjects(subjects.filter((s) => s.name !== subject.name))}>Quitar</button>
          </li>
        {/each}
      </ul>
    {:else}
      <p class="empty">Aún no hay nadie apuntado.</p>
    {/if}
    <form class="add" onsubmit={(e) => { e.preventDefault(); addSubject(); }}>
      <input type="text" maxlength="32" autocomplete="off" enterkeyhint="done" placeholder="Nombre" aria-label="Nombre" bind:value={newName} disabled={savingSubjects}>
      <div class="segmented" role="radiogroup" aria-label="Tipo">
        <button type="button" role="radio" aria-checked={newKind === 'pet'} onclick={() => (newKind = 'pet')}>Mascota</button>
        <button type="button" role="radio" aria-checked={newKind === 'person'} onclick={() => (newKind = 'person')}>Persona</button>
      </div>
      <button type="submit" class="primary" disabled={savingSubjects || !newName.trim()}>Añadir</button>
    </form>
    <small class="meta">Quitar un nombre no borra lo que ya está etiquetado con él.</small>
  </Sheet>
{/if}

<style>
  .grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(160px, 1fr)); gap: 12px; }
  .card { display: flex; flex-direction: column; gap: 6px; padding: 8px; background: var(--bmo-surface); border: 1px solid var(--bmo-line);
    border-radius: var(--bmo-radius); box-shadow: var(--bmo-shadow); }
  .photo { position: relative; padding: 0; border: 0; border-radius: 12px; overflow: hidden; aspect-ratio: 1; background: var(--bmo-surface-2); }
  .photo img { width: 100%; height: 100%; object-fit: cover; display: block; }
  .badge { position: absolute; top: 6px; left: 6px; padding: 2px 8px; border-radius: 10px; background: rgba(0, 0, 0, .6); color: #fff; font-size: .75rem; }
  .what { font-size: .9375rem; line-height: 1.25; overflow-wrap: anywhere; }
  .what.pending { font-weight: 500; color: var(--bmo-muted); }
  .meta, .hint { color: var(--bmo-muted); font-size: .8125rem; }
  .hint { margin: 0; }
  .choices { display: flex; flex-wrap: wrap; gap: 6px; margin-top: auto; }
  .choices button { flex: 1 1 auto; }
  .chips { display: flex; gap: 8px; flex-wrap: wrap; }
  .chip-btn { min-height: 36px; padding: 0 14px; border-radius: 10px; border: 1px solid var(--bmo-line); background: transparent; font-weight: 600; font-size: .875rem; }
  .chip-btn[aria-pressed='true'] { background: var(--bmo-container); color: var(--bmo-on-container); border-color: transparent; }
  .chip-btn.on { display: inline-flex; align-items: center; gap: 6px; background: var(--bmo-container); color: var(--bmo-on-container); border-color: transparent; }
  .bar { display: flex; align-items: center; gap: 8px; }
  .bar .segmented { flex: 1; }
  .filter { position: relative; flex: none; height: 44px; border: 1px solid var(--bmo-line); border-radius: 12px; display: inline-flex; align-items: center; justify-content: center; }
  .filter.on { background: var(--bmo-container); color: var(--bmo-on-container); border-color: transparent; }
  .count { position: absolute; top: -6px; right: -6px; min-width: 18px; height: 18px; padding: 0 5px; border-radius: 9px; background: var(--bmo-primary);
    color: var(--bmo-on-primary); font-size: .6875rem; font-weight: 700; line-height: 18px; text-align: center; }
  .check { display: flex; align-items: center; gap: 12px; min-height: 44px; font-weight: 500; }
  .check input { width: 20px; height: 20px; accent-color: var(--bmo-primary); flex: none; }
  .step .check + .check { border-top: 1px solid var(--bmo-line); }
  .check.sub { padding-left: 32px; font-weight: 400; }
  .catalogue { align-self: center; }
  .reidentify { display: flex; flex-direction: column; gap: 8px; }
  .reidentify button { width: 100%; display: inline-flex; align-items: center; justify-content: center; gap: 8px; }
  .reidentify button:disabled { opacity: 1; background: var(--bmo-surface-2); color: var(--bmo-muted); }
  .reidentify .notice { display: flex; gap: 10px; align-items: flex-start; margin: 0; }
  .spinner { width: 18px; height: 18px; border-radius: 50%; border: 2.5px solid transparent; border-top-color: var(--bmo-primary);
    border-right-color: var(--bmo-primary); animation: spin .8s linear infinite; }
  @keyframes spin { to { transform: rotate(360deg); } }
  @media (prefers-reduced-motion: reduce) { .spinner { animation-duration: 2.4s; } }
  .frame { position: relative; border-radius: 12px; overflow: hidden; line-height: 0; }
  .frame img { width: 100%; }
  .box { position: absolute; border: 2px solid #ffd600; border-radius: 4px; box-shadow: 0 0 0 1px rgba(0, 0, 0, .5); pointer-events: none; }
  .guess { margin: 0; color: var(--bmo-muted); }
  .step { border: 0; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 8px; min-width: 0; }
  .step legend { padding: 0; margin-bottom: 8px; font-weight: 600; }
  .step legend small { font-weight: 400; color: var(--bmo-muted); }
  .save { width: 100%; }
  .link { border: 0; background: none; padding: 0; color: var(--bmo-primary); font-weight: 600; text-decoration: underline; }
  .subjects { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; }
  .subjects li { display: flex; align-items: center; justify-content: space-between; gap: 12px; padding: 8px 0; border-top: 1px solid var(--bmo-line); }
  .subjects li:first-child { border-top: 0; }
  .subjects small { color: var(--bmo-muted); margin-left: 6px; }
  .add { display: flex; flex-direction: column; gap: 8px; }
  .litter-box { display: flex; flex-direction: column; gap: 8px; }
  .litter-box summary { cursor: pointer; margin-bottom: 8px; }
  .litter { overflow-x: auto; }
  .litter table { width: 100%; border-collapse: collapse; font-variant-numeric: tabular-nums; }
  .litter th, .litter td { padding: 8px 12px; text-align: left; border-top: 1px solid var(--bmo-line); white-space: nowrap; }
  .litter thead th { border-top: 0; color: var(--bmo-muted); font-weight: 600; font-size: .8125rem; }
  .litter tbody th { font-weight: 500; text-transform: capitalize; }
  .litter small, .muted { color: var(--bmo-muted); }
</style>

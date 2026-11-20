<!-- A routine: «Cuando…», «BMO hará…», where its reply is heard; one step
     per screen like the Alexa app. Steps live in `?paso=` so the browser's
     back button closes them; the draft survives while you move between them. -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../lib/api';
  import { home, type Group } from '../lib/home.svelte';
  import { router } from '../lib/router.svelte';
  import { toast } from '../lib/toast.svelte';
  import {
    DAYS, GROUPS, actionText, capital, draftFrom, editing, plainPhrase, sceneFrom, triggerText,
    type Action, type Trigger,
  } from '../lib/routines.svelte';
  import Icon from '../components/Icon.svelte';
  import Switch from '../components/Switch.svelte';
  import TopBar from '../components/TopBar.svelte';
  import type { IconName } from '../lib/icons';

  onMount(() => { home.load().catch(() => {}); });

  const key = $derived(router.query.has('nueva') ? '\u0000new' : router.query.get('r') ?? '');
  const paso = $derived(router.query.get('paso'));
  const index = $derived(Number(router.query.get('i') ?? -1));
  const group = $derived((router.query.get('g') ?? 'light') as Group);
  let draftKey = '';

  // The draft for this routine, made once the catalogue is loaded.
  $effect(() => {
    if (!home.loaded || draftKey === key) return;
    draftKey = key;
    const scene = key === '\u0000new' ? null : home.catalog.scenes.find((s) => s.name === key);
    editing.draft = draftFrom(scene ?? {});
    // A reload in the middle of a step: back to the routine.
    if (paso) router.go(base(), true);
  });
  const d = $derived(editing.draft);
  const isNew = $derived(!d?.original);

  // Work in progress of the open step.
  let work = $state<Record<string, unknown>>({});
  let expansion = $state('');

  function base() {
    return key === '\u0000new' ? '/rutinas?nueva' : `/rutinas?r=${encodeURIComponent(key)}`;
  }
  function open(step: string, params: Record<string, string | number> = {}, replace = false) {
    const extra = Object.entries(params).map(([k, v]) => `&${k}=${encodeURIComponent(String(v))}`).join('');
    router.go(`${base()}&paso=${step}${extra}`, replace);
  }
  function close(depth = 1) {
    history.go(-depth);
  }

  // ---- Opening steps (each fills `work`) -------------------------------------
  function openName() { work = { name: d!.name, aliases: d!.aliases.join(', ') }; open('name'); }
  function openVoice(i: number, replace = false) {
    const t = i >= 0 ? (d!.triggers[i] as Extract<Trigger, { type: 'voice' }>) : null;
    work = { phrases: t ? [...t.phrases] : [''] };
    expansion = '';
    open('voice', { i }, replace);
  }
  function openTime(i: number, replace = false) {
    const t = i >= 0 ? (d!.triggers[i] as Extract<Trigger, { type: 'time' }>) : null;
    const days = t ? [...t.days] : [];
    const presets: Record<string, number[]> = { every: [], week: [1, 2, 3, 4, 5], weekend: [6, 7] };
    const same = (a: number[], b: number[]) => [...a].sort().join() === [...b].sort().join();
    const mode = Object.entries(presets).find(([, p]) => same(p, days))?.[0] ?? 'custom';
    work = { at: t?.at ?? '08:00', days, mode };
    open('time', { i }, replace);
  }
  function openTrigger(i: number, replace = false) {
    const t = i >= 0 ? (d!.triggers[i] as Extract<Trigger, { type: 'device' }>) : null;
    work = { device: t?.device ?? '', on: t?.on ?? true };
    open('trigger', { i }, replace);
  }
  function openPick(g: Group, i: number, replace = false) {
    const a = i >= 0 ? (d!.actions[i] as Extract<Action, { type: 'devices' }>) : null;
    work = { all: a?.all ?? false, devices: [...(a?.devices ?? [])], except: [...(a?.except ?? [])], on: a?.on ?? true };
    open('pick', { g, i }, replace);
  }
  async function openVolume(i: number, replace = false) {
    const a = i >= 0 ? (d!.actions[i] as Extract<Action, { type: 'volume' }>) : null;
    work = { level: a?.level ?? 50 };
    open('volume', { i }, replace);
    // A new action starts at today's volume.
    if (!a) {
      try { work.level = Math.round((await api<{ volume: number }>('GET', '/api/volume')).volume * 100); } catch { /* keep 50 */ }
    }
  }
  function openSay(i: number, replace = false) {
    const a = i >= 0 ? (d!.actions[i] as Extract<Action, { type: 'say' }>) : null;
    work = { text: a?.text ?? '' };
    open('say', { i }, replace);
  }
  function openTriggerAt(i: number) {
    const t = d!.triggers[i];
    if (t.type === 'voice') openVoice(i); else if (t.type === 'time') openTime(i); else openTriggerStep(i);
  }
  const openTriggerStep = (i: number) => openTrigger(i);
  function openActionAt(i: number) {
    const a = d!.actions[i];
    if (a.type === 'say') openSay(i); else if (a.type === 'volume') void openVolume(i); else openPick(a.group, i);
  }

  // ---- Closing steps (each writes the draft) -----------------------------------
  function doneName() {
    d!.name = String(work.name ?? '').trim();
    d!.named = !!d!.name;
    d!.aliases = String(work.aliases ?? '').split(',').map((s) => s.trim()).filter(Boolean);
    close();
  }
  let expandTimer = 0;
  function refreshExpansion() {
    clearTimeout(expandTimer);
    expandTimer = window.setTimeout(async () => {
      const patterns = (work.phrases as string[]).map((p) => p.trim()).filter(Boolean);
      if (!patterns.some((p) => /[()[\]|]/.test(p))) { expansion = ''; return; }
      try {
        const all: string[] = [];
        for (const pattern of patterns) all.push(...(await api<{ phrases: string[] }>('POST', '/api/catalog/expand', { pattern })).phrases);
        expansion = `Responde a ${all.length} frases: ${all.slice(0, 10).map((p) => `«${p}»`).join(', ')}${all.length > 10 ? '…' : ''}`;
      } catch (error) { expansion = (error as Error).message; }
    }, 350);
  }
  function doneVoice() {
    const clean = (work.phrases as string[]).map((p) => p.trim()).filter(Boolean);
    if (!clean.length) { toast.show('Escribe al menos una frase.', true); return; }
    const t = index >= 0 ? (d!.triggers[index] as Extract<Trigger, { type: 'voice' }>) : null;
    if (t) t.phrases = clean; else d!.triggers.unshift({ type: 'voice', phrases: clean });
    if (!d!.named) d!.name = capital(plainPhrase(clean[0]));
    close();
  }
  function doneTime() {
    const at = String(work.at ?? '');
    const days = work.days as number[];
    if (!/^\d{2}:\d{2}$/.test(at)) { toast.show('Elige una hora.', true); return; }
    if (work.mode === 'custom' && !days.length) { toast.show('Elige al menos un día.', true); return; }
    const trigger: Trigger = { type: 'time', at, days };
    if (index >= 0) d!.triggers[index] = trigger; else d!.triggers.push(trigger);
    close();
  }
  function doneTrigger() {
    if (!work.device) { toast.show('Elige un dispositivo.', true); return; }
    const trigger: Trigger = { type: 'device', device: String(work.device), on: Boolean(work.on) };
    if (index >= 0) d!.triggers[index] = trigger; else d!.triggers.push(trigger);
    close();
  }
  function donePick() {
    const ready = work.all ? names.some((n) => !(work.except as string[]).includes(n)) : (work.devices as string[]).length > 0;
    if (!ready) { toast.show('Elige al menos un dispositivo.', true); return; }
    open('state', { g: group, i: index });
  }
  function doneState() {
    const action: Action = {
      type: 'devices', group, all: Boolean(work.all),
      devices: work.all ? [] : (work.devices as string[]), except: work.all ? (work.except as string[]) : [], on: Boolean(work.on),
    };
    if (index >= 0) d!.actions[index] = action; else d!.actions.push(action);
    close(2);
  }
  function doneVolume() {
    const action: Action = { type: 'volume', level: Number(work.level) };
    if (index >= 0) d!.actions[index] = action; else d!.actions.push(action);
    close();
  }
  function doneSay() {
    const text = String(work.text ?? '').trim();
    if (!text) { toast.show('Escribe lo que dirá BMO.', true); return; }
    if (index >= 0) d!.actions[index] = { type: 'say', text }; else d!.actions.push({ type: 'say', text });
    close();
  }

  // ---- Pick helpers ----------------------------------------------------------
  const names = $derived(home.inGroup(group).map((x) => x.name));
  function togglePick(name: string, checked: boolean) {
    const list = work.all ? 'except' : 'devices';
    const add = work.all ? !checked : checked;
    const current = work[list] as string[];
    work[list] = add ? [...current, name] : current.filter((n) => n !== name);
  }
  function toggleAll() {
    if (work.all && (work.except as string[]).length) work.except = [];
    else { work.all = !work.all; work.except = []; work.devices = []; }
  }

  // ---- Saving ------------------------------------------------------------------
  let saving = $state(false);
  async function save() {
    if (!d) return;
    if (!d.name.trim()) { toast.show('Ponle un nombre a la rutina.', true); openName(); return; }
    saving = true;
    try {
      await home.saveScene(sceneFrom(d), d.original?.name ?? null);
      toast.show(`Rutina «${d.name}» guardada ✓`);
      editing.draft = null;
      draftKey = '';
      router.go('/rutinas');
    } catch (error) {
      toast.show(`No se pudo guardar: ${(error as Error).message}`, true);
    } finally {
      saving = false;
    }
  }
  async function remove() {
    const name = d?.original?.name;
    if (!name || !confirm(`¿Borrar la rutina «${name}»?`)) return;
    try {
      await home.deleteScene(name);
      toast.show(`Rutina «${name}» borrada`);
      editing.draft = null;
      draftKey = '';
      router.go('/rutinas');
    } catch (error) {
      toast.show(`No se pudo borrar: ${(error as Error).message}`, true);
    }
  }
  async function runNow() {
    const name = d?.original?.name;
    if (!name) return;
    try {
      const reply = await home.runScene(name);
      toast.show(reply === '✓' ? `«${name}»: hecho ✓` : `«${name}»: ${reply}`);
    } catch (error) {
      toast.show(`No se pudo ejecutar: ${(error as Error).message}`, true);
    }
  }

  const TRIGGER_ICON: Record<string, IconName> = { voice: 'voice', time: 'time', device: 'home' };
  const actionIcon = (a: Action): IconName => (a.type === 'say' ? 'say' : a.type === 'volume' ? 'volume' : a.group === 'plug' ? 'plug' : a.group === 'light' ? 'light' : 'other');
  const actionClass = (a: Action) => (a.type === 'say' ? 'c-green' : a.type === 'volume' ? 'c-other' : `c-${a.group}`);
  const byItself = $derived(!!d?.triggers.some((t) => t.type !== 'voice'));
  const hasSay = $derived(!!d?.actions.some((a) => a.type === 'say'));
  const hasVolume = $derived(!!d?.actions.some((a) => a.type === 'volume'));
  const voiceIndex = $derived(d ? d.triggers.findIndex((t) => t.type === 'voice') : -1);
</script>

{#if !d}
  <main class="page"><TopBar back="/rutinas" backLabel="Rutinas" title="Rutinas" /><p class="empty">{home.error || 'Cargando…'}</p></main>
{:else}
  <main class="page">
    <TopBar back="/rutinas" backLabel="Rutinas" title={isNew ? 'Nueva rutina' : 'Rutinas'} />
    <button type="button" class="name-row" onclick={openName}>
      <span class="grow"><span class="label">Nombre</span><strong>{d.name || 'Ponle un nombre'}</strong>
        {#if d.aliases.length}<small>También «{d.aliases.join('», «')}»</small>{/if}</span>
      <Icon name="edit" size={20} />
    </button>

    <section class="group" aria-labelledby="when">
      <h2 id="when">Cuando</h2>
      {#if d.triggers.length}
        <div class="list">
          {#each d.triggers as t, i (i)}
            <div class="item">
              <button type="button" class="item inner" onclick={() => openTriggerAt(i)}>
                <span class="tile-icon {t.type === 'voice' ? 'c-green' : t.type === 'time' ? 'c-blue' : 'c-light'}"><Icon name={TRIGGER_ICON[t.type]} /></span>
                <span class="grow"><span class="title">{t.type === 'voice' ? 'Le dices a BMO' : t.type === 'time' ? 'A una hora' : 'Un dispositivo'}</span><small>{triggerText(t)}</small></span>
              </button>
              <button type="button" class="icon" aria-label="Quitar" onclick={() => d.triggers.splice(i, 1)}><Icon name="close" size={18} /></button>
            </div>
          {/each}
        </div>
      {:else}
        <p class="note">Sin eventos, se lanza diciendo «activa {d.name || 'nombre de la rutina'}».</p>
      {/if}
      <button type="button" class="add" onclick={() => open('when')}><Icon name="plus" size={18} />Añadir frase, hora o dispositivo</button>
    </section>

    <section class="group" aria-labelledby="does">
      <h2 id="does">BMO hará</h2>
      {#if d.actions.length}
        <ol class="list">
          {#each d.actions as a, i (i)}
            {@const [what, how] = actionText(a)}
            <li class="item">
              <span class="num">{i + 1}</span>
              <button type="button" class="item inner" onclick={() => openActionAt(i)}>
                <span class="tile-icon {actionClass(a)}"><Icon name={actionIcon(a)} /></span>
                <span class="grow"><span class="title">{what}</span><small>{how}</small></span>
              </button>
              <button type="button" class="icon" aria-label="Quitar" onclick={() => d.actions.splice(i, 1)}><Icon name="close" size={18} /></button>
            </li>
          {/each}
        </ol>
      {/if}
      <button type="button" class="add" onclick={() => open('add')}><Icon name="plus" size={18} />Añadir acción</button>
    </section>

    {#if hasSay}
      <section class="group" aria-labelledby="where">
        <h2 id="where">Se escucha en</h2>
        <div class="list" role="radiogroup" aria-labelledby="where">
          <label class="item"><span class="grow"><span class="title">Donde se lo pidas</span><small>La web, Telegram o el micrófono de BMO</small></span>
            <input type="radio" name="speak-on" checked={d.speak_on === 'source'} onchange={() => (d.speak_on = 'source')}></label>
          <label class="item"><span class="grow"><span class="title">Altavoz de BMO</span><small>Aunque se lo pidas desde el móvil</small></span>
            <input type="radio" name="speak-on" checked={d.speak_on === 'pi'} onchange={() => (d.speak_on = 'pi')}></label>
        </div>
        {#if byItself && d.speak_on !== 'pi'}<p class="note">Cuando se lanza sola, por hora o por un dispositivo, BMO habla por su altavoz.</p>{/if}
      </section>
    {/if}

    {#if !isNew}
      <div class="list">
        <div class="item">
          <span class="grow"><span class="title">Activa</span><small>{d.enabled ? 'Responde a sus frases, horas y dispositivos' : 'Pausada: solo con «activa …»'}</small></span>
          <Switch label="Rutina activa" checked={d.enabled} onchange={(v) => (d.enabled = v)} />
        </div>
        <button type="button" class="item" onclick={runNow}><span class="tile-icon c-other"><Icon name="play" size={18} /></span><span class="grow"><span class="title">Ejecutar ahora</span></span></button>
        <button type="button" class="item danger-row" onclick={remove}><span class="tile-icon c-red"><Icon name="trash" size={18} /></span><span class="grow"><span class="title">Borrar rutina</span></span></button>
      </div>
    {/if}

    <div class="actionbar">
      <a class="button" href="/rutinas">Cancelar</a>
      <button type="button" class="primary" disabled={saving || !d.actions.length} onclick={save}>{saving ? 'Guardando…' : 'Guardar'}</button>
    </div>
  </main>

  {#if paso}
    <div class="panel-screen" role="dialog" aria-modal="true">
      <main class="page">
        {#if paso === 'name'}
          <TopBar onback={() => close()} title="Nombre de la rutina">{#snippet actions()}<button type="button" class="tonal" onclick={doneName}>Hecho</button>{/snippet}</TopBar>
          <div class="field"><label for="r-name">Nombre</label><input id="r-name" type="text" maxlength="60" placeholder="Buenas noches" bind:value={work.name}>
            <span class="hint">También sirve para lanzarla diciendo «activa …».</span></div>
          <div class="field"><label for="r-aliases">Otros nombres</label><input id="r-aliases" type="text" placeholder="modo noche, noche" bind:value={work.aliases}>
            <span class="hint">Separados por comas.</span></div>

        {:else if paso === 'when'}
          <TopBar onback={() => close()} title="Cuando" />
          <div class="list">
            <button type="button" class="item" onclick={() => openVoice(voiceIndex, true)}><span class="tile-icon c-green"><Icon name="voice" /></span>
              <span class="grow"><span class="title">Le dices a BMO</span><small>{voiceIndex >= 0 ? 'Añade más frases a las que ya tiene' : 'Una frase'}</small></span><span class="chev"><Icon name="chevron" /></span></button>
            <button type="button" class="item" onclick={() => openTime(-1, true)}><span class="tile-icon c-blue"><Icon name="time" /></span>
              <span class="grow"><span class="title">A una hora</span><small>Unos días de la semana</small></span><span class="chev"><Icon name="chevron" /></span></button>
            <button type="button" class="item" onclick={() => openTrigger(-1, true)}><span class="tile-icon c-light"><Icon name="home" /></span>
              <span class="grow"><span class="title">Un dispositivo</span><small>Cuando una luz o un enchufe se encienda o se apague</small></span><span class="chev"><Icon name="chevron" /></span></button>
          </div>

        {:else if paso === 'voice'}
          <TopBar onback={() => close()} title="Le dices a BMO">{#snippet actions()}<button type="button" class="tonal" onclick={doneVoice}>Hecho</button>{/snippet}</TopBar>
          {#each work.phrases as string[] as _, i (i)}
            <div class="phrase">
              <span>BMO,</span>
              <label for={`phrase-${i}`} class="sr-only">Frase {i + 1}</label>
              <input id={`phrase-${i}`} type="text" maxlength="120" placeholder={i ? 'otra frase' : 'buenas noches'}
                bind:value={(work.phrases as string[])[i]} oninput={refreshExpansion}>
              {#if (work.phrases as string[]).length > 1}
                <button type="button" class="icon" aria-label="Quitar frase" onclick={() => { (work.phrases as string[]).splice(i, 1); refreshExpansion(); }}><Icon name="close" size={18} /></button>
              {/if}
            </div>
          {/each}
          <button type="button" class="add" onclick={() => (work.phrases as string[]).push('')}><Icon name="plus" size={18} />Añadir otra frase</button>
          {#if expansion}<p class="note">{expansion}</p>{/if}
          <details class="note"><summary>Frases con variantes</summary>
            <p><code>(a|b)</code> es una de las opciones y <code>[x]</code> es opcional: <code>(me voy|me marcho) a dormir [ya]</code>. Da igual mayúsculas, tildes y «por favor».</p></details>

        {:else if paso === 'time'}
          <TopBar onback={() => close()} title="A una hora">{#snippet actions()}<button type="button" class="tonal" onclick={doneTime}>Hecho</button>{/snippet}</TopBar>
          <div class="field"><label for="at">A las</label><input id="at" type="time" step="60" bind:value={work.at}></div>
          <div class="list" role="radiogroup" aria-label="Repetir">
            {#each [['every', 'Todos los días', []], ['week', 'De lunes a viernes', [1, 2, 3, 4, 5]], ['weekend', 'Fines de semana', [6, 7]], ['custom', 'Días concretos', null]] as [id, label, days] (id)}
              <label class="item"><span class="grow"><span class="title">{label}</span></span>
                <input type="radio" name="repeat" checked={work.mode === id} onchange={() => { work.mode = id; if (days) work.days = [...(days as number[])]; }}></label>
            {/each}
          </div>
          {#if work.mode === 'custom'}
            <div class="days" role="group" aria-label="Días">
              {#each DAYS as [n, letter, full] (n)}
                <button type="button" aria-label={full} aria-pressed={(work.days as number[]).includes(n)}
                  onclick={() => { const ds = work.days as number[]; work.days = ds.includes(n) ? ds.filter((x) => x !== n) : [...ds, n].sort(); }}>{letter}</button>
              {/each}
            </div>
          {/if}

        {:else if paso === 'trigger'}
          <TopBar onback={() => close()} title="Un dispositivo">{#snippet actions()}<button type="button" class="tonal" onclick={doneTrigger}>Hecho</button>{/snippet}</TopBar>
          <div class="segmented" role="radiogroup" aria-label="Cuando">
            <button type="button" role="radio" aria-checked={work.on === true} onclick={() => (work.on = true)}>Se encienda</button>
            <button type="button" role="radio" aria-checked={work.on === false} onclick={() => (work.on = false)}>Se apague</button>
          </div>
          {#each ['light', 'plug', 'other'] as g (g)}
            {@const list = home.inGroup(g as Group).filter((x) => x.live)}
            {#if list.length}
              <h2 class="eyebrow">{GROUPS[g as Group].title}</h2>
              <div class="list" role="radiogroup" aria-label={GROUPS[g as Group].title}>
                {#each list as x (x.name)}
                  <label class="item"><span class="grow"><span class="title">{x.title}</span>{#if x.room}<small>{x.room}</small>{/if}</span>
                    <input type="radio" name="trigger-device" checked={work.device === x.name} onchange={() => (work.device = x.name)}></label>
                {/each}
              </div>
            {/if}
          {/each}

        {:else if paso === 'add'}
          <TopBar onback={() => close()} title="Añadir acción" />
          <div class="list">
            {#each ['light', 'plug', 'other'] as g (g)}
              {@const count = home.inGroup(g as Group).length}
              {#if count}
                <button type="button" class="item" onclick={() => openPick(g as Group, -1, true)}>
                  <span class="tile-icon c-{g}"><Icon name={g === 'plug' ? 'plug' : g === 'light' ? 'light' : 'other'} /></span>
                  <span class="grow"><span class="title">{GROUPS[g as Group].title}</span><small>{count} {count === 1 ? 'dispositivo' : 'dispositivos'}</small></span>
                  <span class="chev"><Icon name="chevron" /></span></button>
              {/if}
            {/each}
            <button type="button" class="item" disabled={hasVolume} onclick={() => openVolume(-1, true)}><span class="tile-icon c-other"><Icon name="volume" /></span>
              <span class="grow"><span class="title">Volumen de BMO</span><small>{hasVolume ? 'Esta rutina ya cambia el volumen' : 'Subir o bajar su altavoz'}</small></span></button>
            <button type="button" class="item" disabled={hasSay} onclick={() => openSay(-1, true)}><span class="tile-icon c-green"><Icon name="say" /></span>
              <span class="grow"><span class="title">BMO dice</span><small>{hasSay ? 'Esta rutina ya dice algo' : 'Una frase al terminar'}</small></span></button>
          </div>

        {:else if paso === 'pick'}
          {@const g = GROUPS[group]}
          {@const partial = Boolean(work.all) && (work.except as string[]).length > 0}
          <TopBar onback={() => close()} title={g.title}>{#snippet actions()}<button type="button" class="tonal" onclick={donePick}>Siguiente</button>{/snippet}</TopBar>
          <div class="list">
            {#if g.all}
              <label class="item"><span class="grow"><span class="title">{g.all}</span><small>{partial ? g.exceptHint : g.allHint}</small></span>
                <input type="checkbox" checked={Boolean(work.all) && !partial} indeterminate={partial} onchange={toggleAll}></label>
            {/if}
          </div>
          <h2 class="eyebrow">{g.pick}</h2>
          <div class="list">
            {#each home.inGroup(group) as x (x.name)}
              <label class="item"><span class="grow"><span class="title">{x.title}</span>{#if x.room}<small>{x.room}</small>{/if}</span>
                <input type="checkbox" checked={work.all ? !(work.except as string[]).includes(x.name) : (work.devices as string[]).includes(x.name)}
                  onchange={(e) => togglePick(x.name, e.currentTarget.checked)}></label>
            {/each}
          </div>
          {#if !work.all && (work.devices as string[]).length}<p class="note">{g.fixedHint}</p>{/if}

        {:else if paso === 'state'}
          <TopBar onback={() => close()} title={GROUPS[group].title}>{#snippet actions()}<button type="button" class="tonal" onclick={doneState}>Hecho</button>{/snippet}</TopBar>
          <div class="segmented" role="radiogroup" aria-label="Encendido">
            <button type="button" role="radio" aria-checked={work.on === true} onclick={() => (work.on = true)}>Encender</button>
            <button type="button" role="radio" aria-checked={work.on === false} onclick={() => (work.on = false)}>Apagar</button>
          </div>
          <p class="note">El brillo y el color llegarán más adelante.</p>

        {:else if paso === 'volume'}
          <TopBar onback={() => close()} title="Volumen de BMO">{#snippet actions()}<button type="button" class="tonal" onclick={doneVolume}>Hecho</button>{/snippet}</TopBar>
          <p class="level" aria-live="polite">{work.level} %</p>
          <div class="volume-row"><Icon name="mute" /><input type="range" min="0" max="100" step="1" aria-label="Volumen de BMO" bind:value={work.level}><Icon name="volume" /></div>
          <p class="note">Se aplica al empezar, antes que lo demás: si BMO dice algo, ya suena con el volumen nuevo.</p>

        {:else if paso === 'say'}
          <TopBar onback={() => close()} title="BMO dice">{#snippet actions()}<button type="button" class="tonal" onclick={doneSay}>Hecho</button>{/snippet}</TopBar>
          <div class="field"><label for="say">Lo que dirá BMO</label>
            <textarea id="say" rows="3" maxlength="300" placeholder="¡Buenas noches! Apago las luces." bind:value={work.text}></textarea></div>
          <p class="note">Lo dice al terminar. Sin esto la rutina va en silencio: suena el «tilín» si lo tienes activado.</p>
        {/if}
      </main>
    </div>
  {/if}
{/if}

<style>
  .name-row { display: flex; align-items: center; gap: 12px; text-align: left; min-height: 64px; padding: 12px 16px; border-radius: var(--bmo-radius);
    border: 1px solid var(--bmo-line); background: var(--bmo-surface); box-shadow: var(--bmo-shadow); font: inherit; color: inherit; justify-content: flex-start; }
  .name-row .grow { flex: 1; display: flex; flex-direction: column; gap: 2px; }
  .name-row .label { font-size: .75rem; font-weight: 600; letter-spacing: .06em; text-transform: uppercase; color: var(--bmo-primary); }
  .name-row strong { font: 800 1.25rem/1.2 var(--bmo-font-display); }
  .name-row small { color: var(--bmo-muted); }
  h2 { margin: 0; }
  ol.list { margin: 0; padding: 0; list-style: none; }
  .item .inner { padding: 0; min-height: 0; border: 0; flex: 1; }
  .item .inner:hover { background: none; }
  .num { width: 18px; text-align: center; font-size: .875rem; font-weight: 600; color: var(--bmo-muted); flex: none; }
  .add { min-height: 52px; border-style: dashed; color: var(--bmo-primary); }
  .note { margin: 0; color: var(--bmo-muted); font-size: .875rem; }
  .danger-row .title { color: var(--bmo-danger); }
  .phrase { display: flex; align-items: center; gap: 8px; }
  .phrase span { font-weight: 600; color: var(--bmo-muted); }
  .phrase input { flex: 1; }
  .days { display: grid; grid-template-columns: repeat(7, minmax(0, 1fr)); gap: 6px; }
  .days button { min-height: 44px; padding: 0; font-weight: 600; }
  .days button[aria-pressed='true'] { background: var(--bmo-primary); color: var(--bmo-on-primary); border-color: var(--bmo-primary); }
  .level { margin: 8px 0 0; text-align: center; font: 800 2.5rem/1 var(--bmo-font-display); }
  .volume-row { display: flex; align-items: center; gap: 12px; color: var(--bmo-muted); }
  .volume-row input { flex: 1; height: 32px; }
  label.item { cursor: pointer; }
</style>

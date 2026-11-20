<!-- Rutinas: your routines as cards; `?r=<name>` or `?nueva` opens the editor. -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { home, type Scene } from '../lib/home.svelte';
  import { router } from '../lib/router.svelte';
  import { toast } from '../lib/toast.svelte';
  import { doesText, sceneTypes, triggerText, draftFrom } from '../lib/routines.svelte';
  import Icon from '../components/Icon.svelte';
  import Switch from '../components/Switch.svelte';
  import RoutineEditor from './RoutineEditor.svelte';
  import type { IconName } from '../lib/icons';

  onMount(() => { home.load().catch(() => {}); });

  type Filter = 'all' | 'voice' | 'time' | 'device' | 'none';
  let text = $state('');
  let filter = $state<Filter>('all');
  let running = $state('');
  const FILTERS: [Filter, string][] = [['all', 'Todas'], ['voice', 'Voz'], ['time', 'Horario'], ['device', 'Hogar digital'], ['none', 'Sin evento']];
  const ICON: Record<string, IconName> = { voice: 'voice', time: 'time', device: 'home', none: 'routine' };
  const norm = (t: string) => t.normalize('NFD').replace(/[̀-ͯ]/g, '').toLowerCase();

  const editing = $derived(router.query.has('r') || router.query.has('nueva'));
  const scenes = $derived(home.catalog.scenes.filter((scene) =>
    (!text || [scene.name, ...(scene.aliases ?? [])].some((n) => norm(n).includes(norm(text))))
    && (filter === 'all' || sceneTypes(scene).includes(filter))));

  function whenLines(scene: Scene) {
    const d = draftFrom(scene);
    if (!d.triggers.length) return [{ icon: 'routine' as IconName, text: `Al decir «activa ${scene.name}»` }];
    return d.triggers.slice(0, 2).map((t) => ({ icon: ICON[t.type], text: triggerText(t) }))
      .concat(d.triggers.length > 2 ? [{ icon: 'plus' as IconName, text: `y ${d.triggers.length - 2} más` }] : []);
  }

  async function run(scene: Scene) {
    running = scene.name;
    try {
      const reply = await home.runScene(scene.name);
      toast.show(reply === '✓' ? `«${scene.name}»: hecho ✓` : `«${scene.name}»: ${reply}`);
    } catch (error) {
      toast.show(`No se pudo ejecutar: ${(error as Error).message}`, true);
    } finally {
      running = '';
    }
  }

  async function setEnabled(scene: Scene, enabled: boolean) {
    try {
      await home.setSceneEnabled(scene.name, enabled);
    } catch (error) {
      toast.show(`No se pudo cambiar: ${(error as Error).message}`, true);
    }
  }
</script>

{#if editing}
  <RoutineEditor />
{:else}
  <main class="page">
    <header class="page-head"><h1>Rutinas</h1></header>
    <p class="lead">Varias acciones con una frase, a una hora o cuando cambia un dispositivo.</p>

    <div class="search">
      <Icon name="search" size={20} />
      <label for="search" class="sr-only">Buscar rutina</label>
      <input id="search" type="search" bind:value={text} placeholder="Buscar rutina">
    </div>
    <div class="chips" role="group" aria-label="Filtrar">
      {#each FILTERS as [id, label] (id)}
        <button type="button" class="chip-btn" aria-pressed={filter === id} onclick={() => (filter = id)}>{label}</button>
      {/each}
    </div>

    {#if !home.loaded}
      <p class="empty">{home.error || 'Cargando…'}</p>
    {:else}
      {#each scenes as scene (scene.name)}
        <article class="card-routine" class:off={scene.enabled === false}>
          <a class="head" href={`/rutinas?r=${encodeURIComponent(scene.name)}`}>
            <span class="tile-icon c-blue"><Icon name={ICON[sceneTypes(scene)[0]]} /></span>
            <span class="grow">
              <span class="name">{scene.name}</span>
              {#each whenLines(scene) as line, i (i)}
                <span class="when"><Icon name={line.icon} size={16} />{line.text}</span>
              {/each}
              <span class="does">{doesText(scene)}</span>
            </span>
            <span class="chev"><Icon name="chevron" size={20} /></span>
          </a>
          <div class="foot">
            <Switch label={`${scene.name} activa`} checked={scene.enabled !== false} onchange={(v) => setEnabled(scene, v)} />
            <span class="state">{scene.enabled === false ? `Pausada · solo con «activa ${scene.name}»` : 'Activa'}</span>
            <button type="button" class="tonal" disabled={running === scene.name} onclick={() => run(scene)}>
              <Icon name="play" size={16} />{running === scene.name ? 'Ejecutando…' : 'Ejecutar'}</button>
          </div>
        </article>
      {:else}
        <p class="empty">{home.catalog.scenes.length ? 'Ninguna rutina coincide.' : 'Aún no hay rutinas. Crea la primera con «Nueva rutina».'}</p>
      {/each}
    {/if}
    <a class="fab" href="/rutinas?nueva"><Icon name="plus" />Nueva rutina</a>
  </main>
{/if}

<style>
  .search { display: flex; align-items: center; gap: 8px; padding: 0 14px; border: 1px solid var(--bmo-line-strong); border-radius: 24px; background: var(--bmo-surface); color: var(--bmo-muted); }
  .search input { flex: 1; border: 0; background: transparent; min-height: 46px; padding: 0; box-shadow: none; }
  .search input:focus { box-shadow: none; }
  .search:focus-within { border-color: var(--bmo-primary); box-shadow: 0 0 0 1px var(--bmo-primary); }
  .chip-btn { min-height: 36px; padding: 0 14px; border-radius: 10px; border: 1px solid var(--bmo-line); background: transparent; font-weight: 600; font-size: .875rem; }
  .chip-btn[aria-pressed='true'] { background: var(--bmo-container); color: var(--bmo-on-container); border-color: transparent; }
  .card-routine { background: var(--bmo-surface); border: 1px solid var(--bmo-line); border-radius: 22px; box-shadow: var(--bmo-shadow); }
  .head { display: flex; gap: 14px; padding: 16px 16px 12px; color: inherit; text-decoration: none; }
  .head .grow { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: 6px; }
  .name { font-weight: 600; font-size: 1.0625rem; }
  .when { display: flex; align-items: center; gap: 6px; font-size: .875rem; color: var(--bmo-muted); }
  .does { font-size: .875rem; line-height: 1.4; }
  .chev { color: var(--bmo-muted); align-self: center; }
  .foot { display: flex; align-items: center; gap: 12px; padding: 8px 12px 12px 16px; border-top: 1px solid var(--bmo-line); }
  .foot .state { flex: 1; font-size: .875rem; color: var(--bmo-muted); }
  .off .head { opacity: .7; }
  .fab { position: fixed; right: 16px; bottom: calc(var(--bmo-tabbar-h) + env(safe-area-inset-bottom) + 16px); z-index: 50; min-height: 56px;
    padding: 0 22px 0 18px; border-radius: 18px; background: var(--bmo-primary); color: var(--bmo-on-primary); display: inline-flex; align-items: center;
    gap: 8px; font-weight: 600; text-decoration: none; box-shadow: 0 6px 18px rgba(0, 0, 0, .25); }
  @media (min-width: 900px) { .fab { bottom: 24px; right: 24px; } }
  main { padding-bottom: 96px; }
</style>

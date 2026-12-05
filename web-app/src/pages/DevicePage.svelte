<!-- One device: switch it, and its name, other names, kind and room. -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { home, type Kind } from '../lib/home.svelte';
  import { router } from '../lib/router.svelte';
  import { toast } from '../lib/toast.svelte';
  import Icon from '../components/Icon.svelte';
  import Switch from '../components/Switch.svelte';
  import TopBar from '../components/TopBar.svelte';

  let { name }: { name: string } = $props();
  onMount(() => { home.load().catch(() => {}); });

  const device = $derived(home.device(name));
  // The form, filled once the device is known.
  let form = $state<{ label: string; aliases: string[]; kind: Kind | ''; room: string } | null>(null);
  let newAlias = $state('');
  let saving = $state(false);
  let switching = $state(false);
  $effect(() => {
    if (form || !device) return;
    form = {
      label: device.entry?.label ?? '',
      aliases: [...(device.entry?.aliases ?? [])],
      kind: device.entry?.kind ?? device.live?.kind ?? '',
      room: device.room ?? '',
    };
  });

  const KINDS: [Kind, string][] = [['light', 'Luz'], ['switch', 'Interruptor'], ['plug', 'Enchufe'], ['other', 'Otro']];
  const icon = $derived(form?.kind === 'plug' ? 'plug' : form?.kind === 'switch' ? 'switch' : form?.kind === 'light' ? 'light' : 'other');
  const guessed = $derived(!!device && !device.entry?.kind && !!device.live?.kind && form?.kind === device.live?.kind);
  const kindHint = $derived(
    form?.kind === 'light' || form?.kind === 'switch' ? 'Cuenta como luz: «apaga las luces» lo incluye.'
      : form?.kind === 'plug' ? 'Es un enchufe: «apaga las luces» no lo toca, «apaga los enchufes» sí.'
      : form?.kind === 'other' ? 'Ni luz ni enchufe: solo se enciende o apaga por su nombre o su estancia.'
      : 'Sin tipo: solo se enciende o apaga por su nombre o su estancia.');
  const source = $derived(device?.wifi ? 'Wi‑Fi (nube de eWeLink)' : device?.live?.source === 'matter' ? 'Matter' : device?.live?.source === 'bravia' ? 'Tele Sony (red de casa)' : device?.live ? 'Zigbee' : 'Sin conexión');
  const plug = $derived(form?.kind === 'plug');
  const stateText = $derived(!device ? '' : !(device.reachable || device.wifi) ? 'Sin conexión'
    : device.on ? (plug ? 'Encendido' : 'Encendida') : (plug ? 'Apagado' : 'Apagada'));

  function addAlias() {
    const alias = newAlias.trim();
    if (form && alias && !form.aliases.includes(alias)) form.aliases.push(alias);
    newAlias = '';
  }

  async function toggle(on: boolean) {
    if (!device) return;
    switching = true;
    try {
      await home.switch(device, on);
    } catch (error) {
      toast.show(`No se pudo: ${(error as Error).message}`, true);
    } finally {
      switching = false;
    }
  }

  async function save() {
    if (!device || !form) return;
    addAlias();
    saving = true;
    try {
      await home.saveDevice({
        name: device.name,
        label: form.label.trim() || null,
        aliases: form.aliases,
        room: form.room || null,
        kind: form.kind || null,
        backend: device.wifi ? 'wifi' : 'zigbee',
      });
      toast.show('Guardado ✓');
      router.go('/dispositivos');
    } catch (error) {
      toast.show(`No se pudo guardar: ${(error as Error).message}`, true);
    } finally {
      saving = false;
    }
  }

  async function forget() {
    if (!device) return;
    const question = device.wifi
      ? `¿Borrar el dispositivo wifi «${device.title}»? Sale también de las rutinas.`
      : `¿Quitar el nombre, los otros nombres, el tipo y la estancia de «${device.title}»?`;
    if (!confirm(question)) return;
    try {
      await home.deleteDevice(device.name);
      toast.show(device.wifi ? 'Borrado' : 'Datos quitados');
      router.go('/dispositivos');
    } catch (error) {
      toast.show(`No se pudo: ${(error as Error).message}`, true);
    }
  }
</script>

<main class="page">
  <TopBar back="/dispositivos" backLabel="Casa" title="Casa" />
  {#if !device || !form}
    <p class="empty">{home.loaded ? `No hay ningún dispositivo «${name}».` : 'Cargando…'}</p>
  {:else}
    <section class="hero g-{device.group}" class:on={device.on}>
      <span class="hero-icon"><Icon name={icon} size={30} /></span>
      <div class="hero-text">
        <h1>{form.label.trim() || device.name}</h1>
        <span>{stateText}{device.room ? ` · ${device.room}` : ''}</span>
      </div>
      {#if device.reachable || device.wifi}
        <Switch checked={device.on} label={`${device.title} encendido`} disabled={switching} onchange={toggle} />
      {/if}
    </section>

    {#if device.live?.source === 'bravia'}
      <a class="button tonal" href="/mando"><Icon name="tv" size={20} />Abrir el mando</a>
    {/if}

    <div class="field">
      <label for="dev-label">Nombre</label>
      <input id="dev-label" type="text" bind:value={form.label} placeholder={device.name} maxlength="60">
      <span class="hint">Lo que ves aquí y lo que entiende BMO. {device.live?.source === 'matter' ? `El bridge lo llama «${device.name}».` : ''}</span>
    </div>

    <div class="field">
      <span class="label" id="aliases-label">Otros nombres</span>
      <div class="chips" role="group" aria-labelledby="aliases-label">
        {#each form.aliases as alias, index (alias)}
          <span class="alias">{alias}<button type="button" class="icon x" aria-label={`Quitar «${alias}»`} onclick={() => form!.aliases.splice(index, 1)}><Icon name="close" size={16} /></button></span>
        {/each}
      </div>
      <form class="add-alias" onsubmit={(event) => { event.preventDefault(); addAlias(); }}>
        <label for="new-alias" class="sr-only">Otro nombre</label>
        <input id="new-alias" type="text" bind:value={newAlias} placeholder="techo del pasillo" maxlength="60">
        <button type="submit" class="tonal" disabled={!newAlias.trim()}>Añadir</button>
      </form>
      <span class="hint">BMO también te entenderá si lo llamas así.</span>
    </div>

    <div class="field">
      <div class="kind-label"><span class="label" id="kind-label">Tipo</span>{#if guessed}<span class="badge on">Detectado</span>{/if}</div>
      <div class="segmented" role="radiogroup" aria-labelledby="kind-label">
        {#each KINDS as [id, text] (id)}
          <button type="button" role="radio" aria-checked={form.kind === id} onclick={() => (form!.kind = form!.kind === id ? '' : id)}>{text}</button>
        {/each}
      </div>
      <span class="hint">{kindHint}</span>
    </div>

    <div class="field">
      <label for="dev-room">Estancia</label>
      <select id="dev-room" bind:value={form.room}>
        <option value="">Sin estancia</option>
        {#each home.catalog.rooms as room (room.name)}<option value={room.name}>{room.name}</option>{/each}
      </select>
    </div>

    <section class="origin" aria-labelledby="origin">
      <h2 id="origin" class="eyebrow">Origen</h2>
      <div class="row-kv"><span>Conexión</span><span>{source}</span></div>
      <div class="row-kv"><span>Identificador</span><code>{device.name}</code></div>
    </section>

    <div class="actionbar">
      {#if device.entry}<button type="button" class="danger" onclick={forget}>{device.wifi ? 'Borrar' : 'Quitar datos'}</button>{/if}
      <button type="button" class="primary" disabled={saving} onclick={save}>{saving ? 'Guardando…' : 'Guardar'}</button>
    </div>
  {/if}
</main>

<style>
  .hero { display: flex; align-items: center; gap: 16px; padding: 20px; border-radius: 24px; background: var(--bmo-surface); box-shadow: var(--bmo-shadow); }
  .hero.on { background: var(--bmo-yellow-bg); color: var(--bmo-yellow-ink); box-shadow: none; }
  .hero.on.g-plug { background: var(--bmo-blue-bg); color: var(--bmo-blue-ink); }
  .hero.on.g-other { background: var(--bmo-container); color: var(--bmo-on-container); }
  .hero-icon { width: 56px; height: 56px; border-radius: 18px; display: grid; place-items: center; flex: none; background: var(--bmo-yellow-bg); color: var(--bmo-yellow-icon); }
  .g-plug .hero-icon { background: var(--bmo-blue-bg); color: var(--bmo-blue-icon); }
  .g-other .hero-icon { background: var(--bmo-container); color: var(--bmo-primary); }
  .hero.on .hero-icon { background: color-mix(in srgb, currentColor 14%, transparent); }
  .hero-text { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: 2px; }
  .hero-text h1 { margin: 0; font-size: 1.5rem; overflow-wrap: anywhere; }
  .hero-text span { font-size: .875rem; }
  .alias { display: inline-flex; align-items: center; min-height: 36px; padding-left: 14px; border-radius: 10px; background: var(--bmo-surface-2); font-size: .875rem; font-weight: 500; }
  .x { width: 36px; min-height: 36px; color: var(--bmo-muted); }
  .add-alias { display: flex; gap: 8px; }
  .add-alias input { flex: 1; }
  .kind-label { display: flex; align-items: center; gap: 8px; }
  .kind-label .label { font-size: .875rem; font-weight: 600; }
  .origin { background: var(--bmo-surface); border: 1px solid var(--bmo-line); border-radius: 20px; padding: 16px 18px; display: flex; flex-direction: column; gap: 10px; }
  .origin h2 { margin: 0; }
  .row-kv { display: flex; justify-content: space-between; gap: 12px; font-size: .875rem; }
  .row-kv > span:first-child { color: var(--bmo-muted); }
  .row-kv code { font-size: .8125rem; overflow-wrap: anywhere; text-align: right; }
</style>

<!-- Casa: devices grouped by room, as tiles you tap to switch. -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { home, suggestKind, suggestRoom, type Device, type Group, type Room } from '../lib/home.svelte';
  import { toast } from '../lib/toast.svelte';
  import DeviceTile from '../components/DeviceTile.svelte';
  import Icon from '../components/Icon.svelte';
  import Sheet from '../components/Sheet.svelte';

  type Filter = 'all' | Group;
  let filter = $state<Filter>('all');
  let menu = $state(false);
  let roomSheet = $state<{ room: Room | null; name: string; aliases: string } | null>(null);
  let wifiSheet = $state<{ name: string } | null>(null);
  let switching = $state(false);

  onMount(() => { home.load().catch(() => {}); });

  const visible = $derived(home.devices.filter((d) => (d.live || d.wifi) && (filter === 'all' || d.group === filter)));
  const gone = $derived(home.devices.filter((d) => !d.live && !d.wifi));
  const sections = $derived.by(() => {
    const list: { room: Room | null; name: string; devices: Device[] }[] = home.catalog.rooms.map((room) => ({
      room, name: room.name, devices: visible.filter((d) => d.room === room.name),
    }));
    list.push({ room: null, name: 'Sin estancia', devices: visible.filter((d) => !d.room || !home.catalog.rooms.some((r) => r.name === d.room)) });
    return list.filter((s) => s.devices.length || (s.room && filter === 'all'));
  });
  // Live devices BMO has no room for: shown first with a one-tap fix when
  // their name gives the room away («Led cocina» → Cocina).
  const pending = $derived(home.devices
    .filter((d) => d.live && !d.wifi && (!d.room || !home.catalog.rooms.some((r) => r.name === d.room)))
    .map((device) => ({ device, room: suggestRoom(device, home.catalog.rooms), kind: device.entry?.kind ?? suggestKind(device) })));
  let placing = $state('');

  async function place(device: Device, room: Room, kind: ReturnType<typeof suggestKind>) {
    placing = device.name;
    try {
      const entry = device.entry ?? { name: device.name, aliases: [], room: null };
      await home.saveDevice({ ...entry, room: room.name, kind: entry.kind ?? kind ?? undefined });
      toast.show(`«${device.title}» está ahora en ${room.name} ✓`);
    } catch {
      toast.show(`No se pudo guardar «${device.title}»`, true);
    } finally {
      placing = '';
    }
  }

  const tvDevice = $derived(home.devices.find((d) => d.live?.source === 'bravia'));
  const lightsOn = $derived(home.devices.filter((d) => d.group === 'light' && d.on && d.reachable));
  const plugsOn = $derived(home.devices.filter((d) => d.group === 'plug' && d.on && d.reachable).length);
  const groups = $derived((['light', 'plug', 'other'] as Group[]).filter((g) => home.devices.some((d) => d.live && d.group === g)));
  const FILTER_LABEL: Record<Filter, string> = { all: 'Todo', light: 'Luces', plug: 'Enchufes', other: 'Otros' };

  function count(devices: Device[]) {
    const on = devices.filter((d) => d.on).length;
    if (!devices.length) return 'Vacía';
    if (on) return `${on} de ${devices.length} ${on === 1 ? 'encendido' : 'encendidos'}`;
    return devices.length === 1 ? 'Apagado' : `${devices.length} apagados`;
  }

  async function allOff() {
    switching = true;
    const results = await Promise.allSettled(lightsOn.map((d) => home.switch(d, false)));
    switching = false;
    const failed = results.filter((r) => r.status === 'rejected').length;
    toast.show(failed ? `No se pudieron apagar ${failed}` : 'Luces apagadas ✓', failed > 0);
  }

  async function saveRoom() {
    if (!roomSheet) return;
    const name = roomSheet.name.trim();
    if (!name) { toast.show('Ponle un nombre a la estancia.', true); return; }
    try {
      const aliases = roomSheet.aliases.split(',').map((a) => a.trim()).filter(Boolean);
      // An existing room keeps its devices (null); a new one starts empty.
      await home.saveRoom({ name, aliases }, roomSheet.room?.name ?? null, roomSheet.room ? null : []);
      toast.show('Estancia guardada ✓');
      roomSheet = null;
    } catch (error) {
      toast.show(`No se pudo guardar: ${(error as Error).message}`, true);
    }
  }

  async function deleteRoom() {
    const room = roomSheet?.room;
    if (!room || !confirm(`¿Borrar la estancia «${room.name}»? Sus dispositivos se quedan sin estancia.`)) return;
    try {
      await home.deleteRoom(room.name);
      toast.show('Estancia borrada');
      roomSheet = null;
    } catch (error) {
      toast.show(`No se pudo borrar: ${(error as Error).message}`, true);
    }
  }

  async function addWifi() {
    const name = wifiSheet?.name.trim() ?? '';
    if (!name) { toast.show('Escribe su nombre en eWeLink.', true); return; }
    try {
      await home.saveDevice({ name, aliases: [], room: null, backend: 'wifi' });
      wifiSheet = null;
      toast.show('Dispositivo añadido ✓');
    } catch (error) {
      toast.show(`No se pudo añadir: ${(error as Error).message}`, true);
    }
  }

  async function forget(device: Device) {
    if (!confirm(`¿Quitar «${device.title}»? Ya no aparece en ningún bridge.`)) return;
    try {
      await home.deleteDevice(device.name);
      toast.show('Quitado');
    } catch (error) {
      toast.show(`No se pudo quitar: ${(error as Error).message}`, true);
    }
  }
</script>

<main class="page">
  <header class="page-head">
    <h1>Casa</h1>
    <div class="actions">
      <button type="button" class="icon tonal" aria-label="Añadir" aria-expanded={menu} onclick={() => (menu = !menu)}><Icon name="plus" /></button>
    </div>
  </header>
  {#if menu}
    <div class="list add-menu">
      <button type="button" class="item" onclick={() => { menu = false; roomSheet = { room: null, name: '', aliases: '' }; }}>
        <span class="tile-icon c-other"><Icon name="home" /></span><span class="grow"><span class="title">Nueva estancia</span><small>Salón, cocina…</small></span>
      </button>
      <button type="button" class="item" onclick={() => { menu = false; wifiSheet = { name: '' }; }}>
        <span class="tile-icon c-blue"><Icon name="wifi" /></span><span class="grow"><span class="title">Dispositivo wifi</span><small>Uno de eWeLink que no está en el bridge</small></span>
      </button>
    </div>
  {/if}

  {#if !home.loaded && !home.error}
    <p class="empty">Cargando…</p>
  {:else if home.error}
    <p class="empty error-text">{home.error}</p>
  {:else}
    <section class="summary" aria-label="Resumen">
      <div class="mini-bmo" aria-hidden="true"><div class="scr"><i></i><i></i><b></b></div></div>
      <div class="sum-text">
        <strong>{lightsOn.length ? `${lightsOn.length} ${lightsOn.length === 1 ? 'luz encendida' : 'luces encendidas'}` : 'Luces apagadas'}</strong>
        <span>{plugsOn ? `${plugsOn} ${plugsOn === 1 ? 'enchufe encendido' : 'enchufes encendidos'}` : 'Ningún enchufe encendido'}</span>
      </div>
      {#if lightsOn.length}
        <button type="button" class="primary" disabled={switching} onclick={allOff}>{switching ? 'Apagando…' : 'Apagar todas'}</button>
      {/if}
    </section>

    {#if tvDevice}
      <a class="list remote-link" href="/mando">
        <span class="item">
          <span class="tile-icon c-other"><Icon name="tv" /></span>
          <span class="grow"><span class="title">Mando de la tele</span><small>{tvDevice.title} · {!tvDevice.reachable ? 'No contesta' : tvDevice.on ? 'Encendida' : 'Apagada'} · y la barra de sonido</small></span>
          <span class="chev"><Icon name="chevron" size={20} /></span>
        </span>
      </a>
    {/if}

    {#if groups.length > 1}
      <div class="chips" role="group" aria-label="Filtrar">
        {#each ['all', ...groups] as id (id)}
          <button type="button" class="chip-btn" aria-pressed={filter === id} onclick={() => (filter = id as Filter)}>{FILTER_LABEL[id as Filter]}</button>
        {/each}
      </div>
    {/if}

    {#if pending.length && filter === 'all'}
      <section class="group" aria-labelledby="pending">
        <h2 id="pending" class="eyebrow">Por colocar</h2>
        <p class="lead">BMO los ve, pero no sabe en qué estancia están, así que órdenes como «enciende la cocina» no los incluyen.</p>
        <div class="list">
          {#each pending as { device, room, kind } (device.name)}
            <div class="item">
              <span class="grow"><span class="title">{device.title}</span>
                <small>{room ? `Parece de ${room.name}${kind && !device.entry?.kind ? ` · ${kind === 'plug' ? 'enchufe' : kind === 'switch' ? 'interruptor' : 'luz'}` : ''}` : 'Elige su estancia en su página'}</small></span>
              {#if room}
                <button type="button" class="tonal small" disabled={placing === device.name} onclick={() => place(device, room, kind)}>A {room.name}</button>
              {/if}
              <a class="button small" href={`/dispositivos?d=${encodeURIComponent(device.name)}`}>{room ? 'Otra' : 'Elegir'}</a>
            </div>
          {/each}
        </div>
      </section>
    {/if}

    {#each sections as section (section.name)}
      <section class="room" aria-label={section.name}>
        <div class="room-head">
          <h2>{section.name}</h2>
          <span class="count">{count(section.devices)}</span>
          {#if section.room}
            <button type="button" class="icon small-icon" aria-label={`Editar ${section.name}`}
              onclick={() => (roomSheet = { room: section.room, name: section.room!.name, aliases: section.room!.aliases.join(', ') })}><Icon name="edit" size={18} /></button>
          {/if}
        </div>
        {#if section.devices.length}
          <div class="grid">
            {#each section.devices as device (device.name)}<DeviceTile {device} />{/each}
          </div>
        {:else}
          <p class="room-empty">Sin dispositivos. Asígnalos desde su «⋯».</p>
        {/if}
      </section>
    {:else}
      <p class="empty">Ni Zigbee ni Matter han informado de ningún dispositivo.</p>
    {/each}

    {#if gone.length}
      <section class="group" aria-labelledby="gone">
        <div class="notice warn gone-head"><Icon name="alert" /><span id="gone">{gone.length === 1 ? '1 dispositivo guardado ya no aparece' : `${gone.length} dispositivos guardados ya no aparecen`}</span></div>
        <div class="list">
          {#each gone as device (device.name)}
            <div class="item">
              <span class="grow"><span class="title">{device.title}</span><small>{device.name === device.title ? 'Guardado pero sin conexión' : `${device.name} · sin conexión`}</small></span>
              <button type="button" class="danger small" onclick={() => forget(device)}>Quitar</button>
            </div>
          {/each}
        </div>
      </section>
    {/if}
  {/if}
</main>

{#if roomSheet}
  <Sheet title={roomSheet.room ? 'Editar estancia' : 'Nueva estancia'} onclose={() => (roomSheet = null)}>
    <div class="field"><label for="room-name">Nombre</label><input id="room-name" type="text" bind:value={roomSheet.name} placeholder="despacho"></div>
    <div class="field"><label for="room-aliases">Otros nombres</label><input id="room-aliases" type="text" bind:value={roomSheet.aliases} placeholder="estudio, oficina"><span class="hint">Separados por comas. «Enciende el estudio» enciende todo lo de esta estancia.</span></div>
    <div class="sheet-actions">
      {#if roomSheet.room}<button type="button" class="danger" onclick={deleteRoom}>Borrar</button>{/if}
      <button type="button" class="primary" onclick={saveRoom}>Guardar</button>
    </div>
  </Sheet>
{/if}

{#if wifiSheet}
  <Sheet title="Dispositivo wifi" onclose={() => (wifiSheet = null)}>
    <div class="field"><label for="wifi-name">Nombre en eWeLink</label><input id="wifi-name" type="text" bind:value={wifiSheet.name} placeholder="ventilador"><span class="hint">BMO lo controla por la nube de eWeLink, así que necesita internet.</span></div>
    <div class="sheet-actions"><button type="button" class="primary" onclick={addWifi}>Añadir</button></div>
  </Sheet>
{/if}

<style>
  .add-menu { margin-top: -8px; }
  .remote-link { text-decoration: none; color: inherit; display: block; }
  .remote-link:hover .item { background: var(--bmo-surface-2); }
  .summary { background: var(--bmo-screen); color: var(--bmo-screen-ink); border-radius: 24px; padding: 16px; display: flex; align-items: center; gap: 14px; flex-wrap: wrap; }
  .mini-bmo { width: 52px; height: 52px; border-radius: 16px; background: #5fc4ae; display: grid; place-items: center; flex: none; }
  .scr { width: 40px; height: 30px; border-radius: 7px; background: #d3ebcb; position: relative; }
  .scr i { position: absolute; top: 9px; width: 5px; height: 5px; border-radius: 50%; background: #16352b; }
  .scr i:first-child { left: 10px; } .scr i:nth-child(2) { right: 10px; }
  .scr b { position: absolute; top: 17px; left: 15px; width: 10px; height: 5px; border-radius: 0 0 6px 6px; background: #16352b; }
  .sum-text { flex: 1; min-width: 140px; display: flex; flex-direction: column; gap: 2px; }
  .sum-text strong { font: 800 1.25rem/1.2 var(--bmo-font-display); }
  .sum-text span { font-size: .875rem; }
  .chip-btn { min-height: 36px; padding: 0 14px; border-radius: 10px; border: 1px solid var(--bmo-line); background: transparent; font-weight: 600; font-size: .875rem; }
  .chip-btn[aria-pressed='true'] { background: var(--bmo-container); color: var(--bmo-on-container); border-color: transparent; }
  .room { display: flex; flex-direction: column; gap: 10px; }
  .room-head { display: flex; align-items: center; gap: 8px; }
  .room-head h2 { margin: 0; flex: 1; }
  .count { font-size: .875rem; color: var(--bmo-muted); }
  .small-icon { width: 40px; min-height: 40px; color: var(--bmo-muted); }
  .grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(156px, 1fr)); gap: 12px; }
  .room-empty { margin: 0; color: var(--bmo-muted); font-size: .875rem; }
  .gone-head { display: flex; align-items: center; gap: 10px; font-weight: 600; }
  .sheet-actions { display: flex; gap: 12px; justify-content: flex-end; }
  .sheet-actions .primary { flex: 1; max-width: 240px; }
</style>

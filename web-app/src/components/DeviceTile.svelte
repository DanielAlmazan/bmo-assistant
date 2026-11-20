<!-- A device as a tile: tap to switch it, «⋯» opens its page. -->
<script lang="ts">
  import Icon from './Icon.svelte';
  import { home, type Device } from '../lib/home.svelte';
  import { toast } from '../lib/toast.svelte';

  let { device }: { device: Device } = $props();
  let busy = $state(false);
  const icon = $derived(device.kind === 'plug' ? 'plug' : device.kind === 'switch' ? 'switch' : device.kind === 'light' ? 'light' : 'other');
  const plug = $derived(device.kind === 'plug');
  const canSwitch = $derived(device.reachable || device.wifi);
  const stateText = $derived(
    busy ? (device.on ? 'Apagando…' : 'Encendiendo…')
      : !canSwitch ? 'Sin conexión'
      : device.wifi && !device.live ? 'Wi‑Fi'
      : device.on ? (plug ? 'Encendido' : 'Encendida') : (plug ? 'Apagado' : 'Apagada'));

  async function toggle() {
    if (busy || !canSwitch) return;
    busy = true;
    try {
      await home.switch(device, !device.on);
    } catch (error) {
      toast.show(`«${device.title}»: ${(error as Error).message}`, true);
    } finally {
      busy = false;
    }
  }
</script>

<div class="tile-wrap">
  <button type="button" class="tile g-{device.group}" class:on={device.on} class:off-line={!canSwitch}
    aria-pressed={device.on} aria-label={`${device.title}: ${stateText}`} disabled={!canSwitch} onclick={toggle}>
    <span class="ico"><Icon name={icon} size={26} /></span>
    <span class="text"><span class="name">{device.title}</span><span class="state">{stateText}</span></span>
  </button>
  <a class="more" href={`/dispositivos?d=${encodeURIComponent(device.name)}`} aria-label={`Ajustes de ${device.title}`}><Icon name="more" size={20} /></a>
</div>

<style>
  .tile-wrap { position: relative; }
  .tile { width: 100%; min-height: 108px; text-align: left; border: 0; border-radius: 20px; padding: 14px; background: var(--bmo-surface);
    color: var(--bmo-text); box-shadow: var(--bmo-shadow); display: flex; flex-direction: column; align-items: flex-start; justify-content: space-between;
    gap: 12px; font: inherit; transition: background .2s, color .2s; }
  .tile:hover { background: var(--bmo-surface); filter: brightness(.98); }
  .ico { color: var(--bmo-yellow-icon); }
  .g-plug .ico { color: var(--bmo-blue-icon); }
  .g-other .ico { color: var(--bmo-primary); }
  .text { display: flex; flex-direction: column; gap: 2px; padding-right: 22px; min-width: 0; width: 100%; }
  .name { font-weight: 600; font-size: 1rem; line-height: 1.25; overflow-wrap: anywhere; }
  .state { font-size: .875rem; color: var(--bmo-muted); }
  .tile.on { background: var(--bmo-yellow-bg); color: var(--bmo-yellow-ink); box-shadow: none; }
  .tile.on .state { color: var(--bmo-yellow-ink); }
  .tile.on.g-plug { background: var(--bmo-blue-bg); color: var(--bmo-blue-ink); }
  .tile.on.g-plug .state { color: var(--bmo-blue-ink); }
  .tile.on.g-other { background: var(--bmo-container); color: var(--bmo-on-container); }
  .tile.on.g-other .state { color: var(--bmo-on-container); }
  .tile.off-line { opacity: .6; }
  .tile:disabled { cursor: default; }
  .more { position: absolute; top: 4px; right: 4px; width: 44px; height: 44px; border-radius: 22px; display: grid; place-items: center;
    color: var(--bmo-muted); }
  .more:hover { background: color-mix(in srgb, var(--bmo-text) 8%, transparent); }
</style>

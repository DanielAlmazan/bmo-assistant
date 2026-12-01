<!-- The five sections: a bottom bar on phones, a rail from 900 px. -->
<script lang="ts">
  import { router } from '../lib/router.svelte';
  import Icon from './Icon.svelte';
  import type { IconName } from '../lib/icons';

  const TABS: { href: string; match: string[]; label: string; icon: IconName }[] = [
    { href: '/', match: ['/'], label: 'BMO', icon: 'face' },
    { href: '/dispositivos', match: ['/dispositivos', '/casa'], label: 'Casa', icon: 'home' },
    { href: '/rutinas', match: ['/rutinas', '/comandos'], label: 'Rutinas', icon: 'routine' },
    { href: '/live', match: ['/live', '/camera', '/review', '/camaras', '/eventos', '/gatos'], label: 'Cámaras', icon: 'camera' },
    { href: '/ajustes', match: ['/ajustes'], label: 'Ajustes', icon: 'settings' },
  ];
</script>

<nav class="tabs" aria-label="Secciones de BMO">
  <a class="logo" href="/" aria-label="BMO" tabindex="-1">
    <svg width="44" height="40" viewBox="0 0 28 24" aria-hidden="true"><rect x="1" y="1" width="26" height="22" rx="6" fill="var(--bmo-body)"/><rect x="4" y="4" width="20" height="14" rx="3" fill="#d3ebcb"/><circle cx="10" cy="10" r="1.4" fill="#16352b"/><circle cx="18" cy="10" r="1.4" fill="#16352b"/><path d="M12 13.2h4a2 2 0 0 1-4 0z" fill="#16352b"/></svg>
  </a>
  {#each TABS as tab (tab.href)}
    <a href={tab.href} aria-current={tab.match.includes(router.path) ? 'page' : undefined}>
      <span class="pill"><Icon name={tab.icon} /></span>
      <span>{tab.label}</span>
    </a>
  {/each}
</nav>

<style>
  .tabs { position: fixed; z-index: 60; display: grid; background: var(--bmo-surface); font: 500 12px/1.2 var(--bmo-font); }
  a { display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 4px; min-height: 56px;
    color: var(--bmo-muted); text-decoration: none; -webkit-tap-highlight-color: transparent; }
  .pill { display: flex; align-items: center; justify-content: center; width: 56px; height: 30px; border-radius: 15px; transition: background .2s; }
  a:hover .pill { background: var(--bmo-surface-2); }
  a[aria-current='page'] { color: var(--bmo-text); font-weight: 600; }
  a[aria-current='page'] .pill { background: var(--bmo-container); color: var(--bmo-on-container); }
  a:focus-visible { outline: none; }
  a:focus-visible .pill { outline: 2px solid var(--bmo-primary); outline-offset: 2px; }
  .logo { display: none; }
  @media (max-width: 899px) {
    .tabs { left: 0; right: 0; bottom: 0; grid-template-columns: repeat(5, minmax(0, 1fr));
      padding: 6px max(4px, env(safe-area-inset-right)) max(8px, env(safe-area-inset-bottom)) max(4px, env(safe-area-inset-left));
      border-top: 1px solid var(--bmo-line); }
  }
  @media (min-width: 900px) {
    .tabs { top: 0; bottom: 0; left: 0; width: 88px; grid-auto-rows: min-content; align-content: start; gap: 8px; padding: 20px 0;
      border-right: 1px solid var(--bmo-line); }
    .logo { display: flex; margin-bottom: 12px; min-height: 0; }
  }
</style>

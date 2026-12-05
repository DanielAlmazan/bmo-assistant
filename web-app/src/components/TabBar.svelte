<!-- The five sections: a bottom bar on phones, a rail from 900 px. -->
<script lang="ts">
  import { router } from '../lib/router.svelte';
  import Icon from './Icon.svelte';
  import type { IconName } from '../lib/icons';

  const TABS: { href: string; match: string[]; label: string; icon: IconName }[] = [
    { href: '/', match: ['/'], label: 'BMO', icon: 'face' },
    { href: '/dispositivos', match: ['/dispositivos', '/casa', '/mando'], label: 'Casa', icon: 'home' },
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
  /* Phones: a floating, opaque bar with a bevelled, slightly metallic body. It
     stays clear of the edges because iOS 26 Safari paints nothing fixed under
     its collapsed toolbar, so a bar glued to the bottom leaves a gap there; for
     the same reason its drop shadow must fit in the 8 px below it. */
  @media (max-width: 899px) {
    .tabs { left: max(12px, env(safe-area-inset-left)); right: max(12px, env(safe-area-inset-right));
      bottom: calc(env(safe-area-inset-bottom) + 8px); grid-template-columns: repeat(5, minmax(0, 1fr));
      padding: 4px 6px; border-radius: 31px;
      border: 1px solid color-mix(in srgb, var(--bmo-line-strong) 55%, var(--bmo-surface));
      background: linear-gradient(180deg,
        color-mix(in srgb, var(--bmo-surface-2), white 10%) 0%,
        var(--bmo-surface-2) 42%,
        color-mix(in srgb, var(--bmo-surface-2), black 14%) 100%);
      box-shadow: inset 0 1px 0 rgba(255, 255, 255, .28), inset 0 -2px 3px rgba(0, 0, 0, .22),
        0 1px 3px rgba(0, 0, 0, .3); }
    a { min-height: 52px; gap: 2px; }
    /* The current tab is a key pressed into the body. */
    a[aria-current='page'] .pill { box-shadow: inset 0 2px 3px rgba(0, 0, 0, .35), 0 1px 0 rgba(255, 255, 255, .16); }
  }
  @media (min-width: 900px) {
    .tabs { top: 0; bottom: 0; left: 0; width: 88px; grid-auto-rows: min-content; align-content: start; gap: 8px; padding: 20px 0;
      border-right: 1px solid var(--bmo-line); }
    .logo { display: flex; margin-bottom: 12px; min-height: 0; }
  }
</style>

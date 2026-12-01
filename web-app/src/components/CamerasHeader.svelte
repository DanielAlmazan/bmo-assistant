<!-- Cámaras: title, Directo / Grabaciones / Eventos / Avisos, and the camera picker. -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { cameras } from '../lib/cameras.svelte';
  import { router } from '../lib/router.svelte';
  let { picker = true }: { picker?: boolean } = $props();
  onMount(() => { void cameras.load(); });
  const PAGES = [['/live', 'Directo'], ['/review', 'Grabaciones'], ['/eventos', 'Eventos'], ['/camaras', 'Avisos']];
  const keep = $derived(cameras.id === 'main' ? '' : `?camera=${encodeURIComponent(cameras.id)}`);
  const current = $derived(router.path === '/camera' ? '/live' : router.path === '/gatos' ? '/eventos' : router.path);
</script>

<header class="page-head"><h1>Cámaras</h1></header>
<nav class="segmented" aria-label="Cámaras">
  {#each PAGES as [href, label] (href)}
    <a href={href + keep} aria-current={current === href ? 'page' : undefined}>{label}</a>
  {/each}
</nav>
{#if picker && cameras.list.length > 1}
  <div class="pick" role="group" aria-label="Cámara">
    {#each cameras.list as camera (camera.id)}
      <button type="button" class="chip-btn" aria-pressed={camera.id === cameras.id}
        onclick={() => router.setParam('camera', camera.id === 'main' ? null : camera.id, true)}>{camera.name}</button>
    {/each}
  </div>
{/if}

<style>
  .segmented a { display: flex; align-items: center; justify-content: center; min-height: 40px; border-radius: 10px; color: var(--bmo-muted);
    text-decoration: none; font-weight: 500; }
  .segmented a[aria-current='page'] { background: var(--bmo-surface); color: var(--bmo-text); font-weight: 600; box-shadow: var(--bmo-shadow-sm); }
  .pick { display: flex; gap: 8px; flex-wrap: wrap; }
  .chip-btn { min-height: 36px; padding: 0 14px; border-radius: 10px; border: 1px solid var(--bmo-line); background: transparent; font-weight: 600; font-size: .875rem; }
  .chip-btn[aria-pressed='true'] { background: var(--bmo-container); color: var(--bmo-on-container); border-color: transparent; }
</style>

<!-- A pushed screen's top bar: back link (or nothing), a title, actions. -->
<script lang="ts">
  import type { Snippet } from 'svelte';
  import Icon from './Icon.svelte';
  let { back = '', backLabel = '', onback, title = '', actions }: {
    back?: string; backLabel?: string; onback?: () => void; title?: string; actions?: Snippet;
  } = $props();
</script>

<header class="topbar">
  {#if onback}
    <button type="button" class="icon" aria-label={`Volver${backLabel ? ` a ${backLabel}` : ''}`} onclick={onback}><Icon name="back" size={24} /></button>
  {:else if back}
    <a class="button icon" href={back} aria-label={`Volver${backLabel ? ` a ${backLabel}` : ''}`}><Icon name="back" size={24} /></a>
  {/if}
  <span class="title">{title}</span>
  <span class="actions">{@render actions?.()}</span>
</header>

<style>
  .topbar { display: flex; align-items: center; gap: 4px; min-height: 56px; padding: 6px 0; }
  .title { flex: 1; font-weight: 600; font-size: 1rem; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .actions { display: flex; gap: 4px; align-items: center; }
  .topbar :global(.icon) { margin-left: -10px; }
</style>

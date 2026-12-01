<!-- A dialog that slides up from the bottom (centred on wide screens). With
     `sticky`, the title stays on top while the content scrolls; a `footer`
     snippet always stays at the bottom. -->
<script lang="ts">
  import type { Snippet } from 'svelte';
  import { onMount } from 'svelte';
  import Icon from './Icon.svelte';
  let { title, onclose, children, footer, sticky = false }: { title: string; onclose: () => void; children: Snippet; footer?: Snippet; sticky?: boolean } = $props();
  let box: HTMLDivElement;
  onMount(() => {
    const previous = document.activeElement as HTMLElement | null;
    box.querySelector<HTMLElement>('input, select, textarea, button')?.focus();
    const key = (event: KeyboardEvent) => { if (event.key === 'Escape') onclose(); };
    document.addEventListener('keydown', key);
    return () => { document.removeEventListener('keydown', key); previous?.focus?.(); };
  });
</script>

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div class="scrim" onclick={(event) => { if (event.target === event.currentTarget) onclose(); }}>
  <div class="sheet" role="dialog" aria-modal="true" aria-label={title} bind:this={box}>
    <div class="sheet-head" class:sticky>
      <h2>{title}</h2>
      <button type="button" class="icon" aria-label="Cerrar" onclick={onclose}><Icon name="close" /></button>
    </div>
    {@render children()}
    {#if footer}<div class="sheet-foot">{@render footer()}</div>{/if}
  </div>
</div>

<style>
  /* The sheet scrolls as a whole, so the fixed parts stretch over its padding. */
  .sheet-head.sticky { position: sticky; top: 0; z-index: 1; margin: 0 -16px; padding: 8px 16px; background: var(--bmo-bg); border-bottom: 1px solid var(--bmo-line); }
  .sheet-foot { position: sticky; bottom: 0; z-index: 1; display: flex; gap: 8px; margin: auto -16px calc(-1 * max(20px, env(safe-area-inset-bottom)));
    padding: 12px 16px max(20px, env(safe-area-inset-bottom)); background: var(--bmo-bg); border-top: 1px solid var(--bmo-line); }
  .sheet-foot :global(button) { flex: 1; }
</style>

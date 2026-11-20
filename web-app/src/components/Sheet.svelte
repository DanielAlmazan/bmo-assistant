<!-- A dialog that slides up from the bottom (centred on wide screens). -->
<script lang="ts">
  import type { Snippet } from 'svelte';
  import { onMount } from 'svelte';
  import Icon from './Icon.svelte';
  let { title, onclose, children }: { title: string; onclose: () => void; children: Snippet } = $props();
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
    <div class="sheet-head">
      <h2>{title}</h2>
      <button type="button" class="icon" aria-label="Cerrar" onclick={onclose}><Icon name="close" /></button>
    </div>
    {@render children()}
  </div>
</div>

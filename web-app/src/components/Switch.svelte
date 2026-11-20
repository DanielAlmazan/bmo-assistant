<!-- An on/off switch: a real button with role="switch". -->
<script lang="ts">
  let { checked = false, label, disabled = false, onchange }: {
    checked?: boolean; label: string; disabled?: boolean; onchange?: (value: boolean) => void;
  } = $props();
</script>

<button type="button" role="switch" class="sw" aria-checked={checked} aria-label={label} {disabled}
  onclick={() => onchange?.(!checked)}><span></span></button>

<style>
  .sw { width: 52px; min-height: 32px; height: 32px; padding: 0; border-radius: 16px; border: 2px solid var(--bmo-line-strong);
    background: var(--bmo-surface-2); position: relative; flex: none; transition: background .15s, border-color .15s; }
  .sw:hover { background: var(--bmo-surface-2); }
  .sw span { position: absolute; left: 6px; top: 6px; width: 16px; height: 16px; border-radius: 50%; background: var(--bmo-line-strong);
    transition: all .15s; }
  .sw[aria-checked='true'] { background: var(--bmo-primary); border-color: var(--bmo-primary); }
  .sw[aria-checked='true'] span { left: 22px; top: 2px; width: 24px; height: 24px; background: var(--bmo-on-primary); }
  .sw:active { transform: none; }
  /* A bigger hit area than the drawing. */
  .sw::after { content: ''; position: absolute; inset: -8px; }
</style>

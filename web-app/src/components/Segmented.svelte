<!-- One choice among a few, as a segmented control (radio group). -->
<script lang="ts" generics="T extends string">
  let { options, value, label, onchange }: {
    options: [T, string][]; value: T; label: string; onchange: (value: T) => void;
  } = $props();
</script>

<div class="segmented" role="radiogroup" aria-label={label}>
  {#each options as [id, text] (id)}
    <button type="button" role="radio" aria-checked={value === id} onclick={() => onchange(id)}>{text}</button>
  {/each}
</div>

<!-- A settings row: title and hint on the left, a control on the right. -->
<script lang="ts">
  import type { Snippet } from 'svelte';
  let { title, hint = '', id = '', children }: { title: string; hint?: string; id?: string; children?: Snippet } = $props();
</script>

<div class="item">
  <span class="grow">
    {#if id}<label class="title" for={id}>{title}</label>{:else}<span class="title">{title}</span>{/if}
    {#if hint}<small>{hint}</small>{/if}
  </span>
  {@render children?.()}
</div>

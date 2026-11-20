<script lang="ts">
  import { ICONS, type IconName } from '../lib/icons';
  let { name, size = 22, label = '' }: { name: IconName; size?: number; label?: string } = $props();
</script>

<svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8"
  stroke-linecap="round" stroke-linejoin="round" role={label ? 'img' : undefined}
  aria-label={label || undefined} aria-hidden={label ? undefined : 'true'}>{@html ICONS[name]}</svg>

<style>
  svg { flex: none; display: block; }
</style>

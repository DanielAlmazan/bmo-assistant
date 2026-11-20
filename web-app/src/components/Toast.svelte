<script lang="ts">
  import { toast } from '../lib/toast.svelte';
</script>

<div class="toast" class:on={toast.text} class:error={toast.error} role="status" aria-live="polite">{toast.text}</div>

<style>
  .toast { position: fixed; z-index: 90; left: 50%; bottom: calc(var(--bmo-tabbar-h) + env(safe-area-inset-bottom) + 12px);
    transform: translate(-50%, 12px); max-width: min(92vw, 480px); padding: 12px 18px; border-radius: 14px;
    background: var(--bmo-text); color: var(--bmo-bg); font-weight: 500; font-size: .9375rem; box-shadow: 0 6px 20px rgba(0,0,0,.25);
    opacity: 0; pointer-events: none; transition: opacity .2s, transform .2s; }
  .toast.on { opacity: 1; transform: translate(-50%, 0); }
  .toast.error { background: var(--bmo-danger); color: var(--bmo-danger-bg); }
  @media (min-width: 900px) { .toast { bottom: 24px; margin-left: 44px; } }
</style>

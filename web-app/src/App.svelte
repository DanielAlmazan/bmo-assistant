<script lang="ts">
  import { router } from './lib/router.svelte';
  import TabBar from './components/TabBar.svelte';
  import Toast from './components/Toast.svelte';
  import BmoPage from './pages/BmoPage.svelte';
  import CasaPage from './pages/CasaPage.svelte';
  import DevicePage from './pages/DevicePage.svelte';
  import RutinasPage from './pages/RutinasPage.svelte';
  import MandoPage from './pages/MandoPage.svelte';
  // The video pages bring hls.js (~500 KB): loaded only when opened.
  const livePage = () => import('./pages/LivePage.svelte');
  const reviewPage = () => import('./pages/ReviewPage.svelte');
  import AlertsPage from './pages/AlertsPage.svelte';
  import EventosPage from './pages/EventosPage.svelte';
  import AjustesPage from './pages/AjustesPage.svelte';

  const TITLES: Record<string, string> = {
    '/': 'BMO', '/dispositivos': 'Casa', '/casa': 'Casa', '/rutinas': 'Rutinas', '/comandos': 'Rutinas',
    '/live': 'Directo', '/camera': 'Directo', '/review': 'Grabaciones', '/camaras': 'Avisos de gatos', '/eventos': 'Eventos', '/gatos': 'Eventos', '/ajustes': 'Ajustes', '/mando': 'Mando',
  };
  $effect(() => {
    const title = TITLES[router.path];
    document.title = title && title !== 'BMO' ? `BMO · ${title}` : 'BMO';
  });
</script>

<div class="app">
  {#if router.path === '/'}
    <BmoPage />
  {:else if router.path === '/dispositivos' || router.path === '/casa'}
    {#if router.query.get('d') !== null}
      <DevicePage name={router.query.get('d') ?? ''} />
    {:else}
      <CasaPage />
    {/if}
  {:else if router.path === '/mando'}
    <MandoPage />
  {:else if router.path === '/rutinas' || router.path === '/comandos'}
    <RutinasPage />
  {:else if router.path === '/live' || router.path === '/camera'}
    {#await livePage() then page}<page.default />{/await}
  {:else if router.path === '/review'}
    {#await reviewPage() then page}<page.default />{/await}
  {:else if router.path === '/camaras'}
    <AlertsPage />
  {:else if router.path === '/eventos' || router.path === '/gatos'}
    <EventosPage />
  {:else if router.path === '/ajustes'}
    <AjustesPage />
  {:else}
    <main class="page"><h1>No existe</h1><p><a href="/">Volver con BMO</a></p></main>
  {/if}
</div>
<TabBar />
<Toast />

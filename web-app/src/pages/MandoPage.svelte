<!-- Mando: a remote for the TV (Sony BRAVIA) and the soundbar it drives
     over HDMI eARC. Design: Figma «BMO · Mando TV y barra». The soundbar
     has no network API of its own, so its tab only offers what goes
     through the TV; the rest is marked experimental. -->
<script lang="ts">
  import { onMount } from 'svelte';
  import Icon from '../components/Icon.svelte';
  import Segmented from '../components/Segmented.svelte';
  import Sheet from '../components/Sheet.svelte';
  import TopBar from '../components/TopBar.svelte';
  import type { IconName } from '../lib/icons';
  import { router } from '../lib/router.svelte';
  import { holdKey, tv, type TvApp } from '../lib/tv.svelte';

  type Tab = 'tele' | 'barra';
  const tab = $derived<Tab>(router.query.get('a') === 'barra' ? 'barra' : 'tele');
  let allApps = $state(false);
  let sheet = $state<'numeros' | 'texto' | 'entradas' | null>(null);
  let text = $state('');
  let sending = $state(false);

  onMount(() => {
    tv.refresh().then(() => { if (tv.state?.on) tv.loadLists(); });
    const timer = setInterval(() => tv.refresh(), 5000);
    return () => clearInterval(timer);
  });

  const on = $derived(!!tv.state?.on);
  const reachable = $derived(!!tv.state?.reachable);
  const stateText = $derived(!tv.state ? 'Cargando…' : !reachable ? 'No contesta' : on ? 'Encendida' : 'Apagada');
  const apps = $derived(tv.sortedApps);
  const shownApps = $derived(allApps ? apps : apps.slice(0, 8));
  const bar = $derived(tv.inputs.find((i) => i.uri.includes('type=freeuse') || /HT-|Theatre|Bar/i.test(i.title)));
  const inputs = $derived(tv.inputs.filter((i) => i !== bar));

  const NAV: [string, IconName, string][] = [['Return', 'ret', 'Atrás'], ['Home', 'home', 'Inicio'], ['Options', 'settings', 'Opciones'], ['GGuide', 'guide', 'Guía']];
  const PLAY: [string, IconName, string][] = [['Prev', 'prev', 'Anterior'], ['Rewind', 'rew', 'Retroceder'], ['PlayPause', 'pause', 'Reproducir o pausar'],
    ['Forward', 'ffwd', 'Avanzar'], ['Next', 'next', 'Siguiente'], ['Stop', 'stop', 'Detener']];
  const MORE: [string, IconName, string][] = [['SubTitle', 'subtitles', 'Subtítulos'], ['MediaAudioTrack', 'audiotrack', 'Idioma audio'],
    ['PictureMode', 'picture', 'Imagen'], ['PictureOff', 'pictureoff', 'Sin imagen'], ['SleepTimer', 'time', 'Apagar en…'],
    ['Display', 'info', 'Info'], ['Teletext', 'teletext', 'Teletexto'], ['AudioOutput_Toggle', 'soundbar', 'Salida audio']];
  const COLORS: [string, string][] = [['Red', 'Rojo'], ['Green', 'Verde'], ['Yellow', 'Amarillo'], ['Blue', 'Azul']];
  const DIGITS = ['1', '2', '3', '4', '5', '6', '7', '8', '9', 'DOT', '0', 'Confirm'];

  function initial(app: TvApp) { return app.title.replace(/[^\p{L}\p{N}]/gu, '').charAt(0).toUpperCase() || '·'; }

  async function send() {
    const value = text.trim();
    if (!value) return;
    sending = true;
    if (await tv.sendText(value)) { text = ''; sheet = null; }
    sending = false;
  }
</script>

<main class="page mando">
  <TopBar back="/dispositivos" backLabel="Casa" title="Mando" />
  <Segmented label="Aparato" value={tab} options={[['tele', 'Tele'], ['barra', 'Barra']]}
    onchange={(value) => router.setParam('a', value === 'barra' ? 'barra' : null, true)} />

  {#if !tv.configured}
    <p class="empty">No hay ninguna tele configurada. Añade <code>BMO_BRAVIA_HOST</code> y <code>BMO_BRAVIA_PSK</code> a <code>.env</code>.</p>
  {:else if tab === 'tele'}
    <section class="status">
      <div class="status-head">
        <span class="status-icon"><Icon name="tv" size={24} /></span>
        <div class="status-text"><strong>{tv.state?.name ?? 'Tele'}</strong><span>{stateText}</span></div>
      </div>
      <div class="row4">
        <button type="button" class="key danger-key" disabled={tv.switching || !tv.state} onclick={() => tv.power(!on)}
          aria-label={on ? 'Apagar la tele' : 'Encender la tele'}><span class="cap"><Icon name="power" /></span><span class="lbl">{tv.switching ? '…' : on ? 'Apagar' : 'Encender'}</span></button>
        <button type="button" class="key light" disabled={!on} onclick={() => (sheet = 'entradas')}><span class="cap"><Icon name="input" /></span><span class="lbl">Entrada</span></button>
        <button type="button" class="key light" disabled={!on} use:holdKey={'Mute'}><span class="cap"><Icon name="muted" /></span><span class="lbl">Silencio</span></button>
        <button type="button" class="key light" disabled={!on} use:holdKey={'ActionMenu'}><span class="cap"><Icon name="quick" /></span><span class="lbl">Ajustes</span></button>
      </div>
    </section>

    <fieldset class="remote" disabled={!on}>
      <section class="card">
        <h2>Navegar</h2>
        <div class="nav">
          <div class="rocker" role="group" aria-label="Volumen">
            <button type="button" aria-label="Subir volumen" use:holdKey={'VolumeUp'}><Icon name="plus" /></button>
            <span>VOL</span>
            <button type="button" aria-label="Bajar volumen" use:holdKey={'VolumeDown'}><Icon name="minus" /></button>
          </div>
          <div class="dpad" role="group" aria-label="Cruceta">
            <button type="button" class="d up" aria-label="Arriba" use:holdKey={'Up'}><Icon name="up" /></button>
            <button type="button" class="d left" aria-label="Izquierda" use:holdKey={'Left'}><Icon name="back" /></button>
            <button type="button" class="ok" use:holdKey={'Confirm'}>OK</button>
            <button type="button" class="d right" aria-label="Derecha" use:holdKey={'Right'}><Icon name="chevron" /></button>
            <button type="button" class="d down" aria-label="Abajo" use:holdKey={'Down'}><Icon name="down" /></button>
          </div>
          <div class="rocker" role="group" aria-label="Canal">
            <button type="button" aria-label="Canal siguiente" use:holdKey={'ChannelUp'}><Icon name="up" /></button>
            <span>CANAL</span>
            <button type="button" aria-label="Canal anterior" use:holdKey={'ChannelDown'}><Icon name="down" /></button>
          </div>
        </div>
        <div class="row4">
          {#each NAV as [key, icon, label] (key)}
            <button type="button" class="key" use:holdKey={key}><span class="cap"><Icon name={icon} /></span><span class="lbl">{label}</span></button>
          {/each}
        </div>
      </section>

      <section class="card">
        <h2>Reproducción</h2>
        <div class="row6">
          {#each PLAY as [key, icon, label] (key)}
            <button type="button" class="cap solo" class:primary-key={key === 'PlayPause'} aria-label={label} use:holdKey={key}><Icon name={icon} /></button>
          {/each}
        </div>
      </section>

      <section class="card">
        <div class="card-head"><h2>Apps</h2>
          {#if apps.length > 8}<button type="button" class="link" onclick={() => (allApps = !allApps)}>{allApps ? 'Ver menos' : `Ver todas (${apps.length})`}</button>{/if}
        </div>
        {#if apps.length}
          <div class="apps">
            {#each shownApps as app (app.uri)}
              <button type="button" class="app" onclick={() => tv.openApp(app)}>
                {#if app.icon}<img src={app.icon} alt="" loading="lazy" width="56" height="56">{:else}<span class="app-initial">{initial(app)}</span>{/if}
                <span class="lbl">{app.title}</span>
              </button>
            {/each}
          </div>
        {:else}
          <p class="hint">{on ? 'Cargando las apps de la tele…' : 'Enciende la tele para ver sus apps.'}</p>
        {/if}
      </section>

      <section class="card">
        <h2>Más funciones</h2>
        <div class="row4 wrap">
          {#each MORE as [key, icon, label] (key)}
            <button type="button" class="key" use:holdKey={key}><span class="cap"><Icon name={icon} /></span><span class="lbl">{label}</span></button>
          {/each}
          <button type="button" class="key" onclick={() => (sheet = 'numeros')}><span class="cap"><Icon name="numpad" /></span><span class="lbl">Números</span></button>
          <button type="button" class="key" onclick={() => (sheet = 'texto')}><span class="cap"><Icon name="keyboard" /></span><span class="lbl">Escribir</span></button>
        </div>
        <div class="colors">
          {#each COLORS as [key, label] (key)}
            <button type="button" class="color c-{key.toLowerCase()}" aria-label={`Botón ${label.toLowerCase()}`} use:holdKey={key}></button>
          {/each}
        </div>
      </section>
    </fieldset>
    <p class="hint foot">BMO manda las órdenes a la tele por la red de casa. Las apps y sus iconos salen de la propia tele.</p>
  {:else}
    <section class="status">
      <div class="status-head">
        <span class="status-icon"><Icon name="soundbar" size={24} /></span>
        <div class="status-text"><strong>Barra de sonido</strong>
          <span>{!on ? 'Se enciende y apaga con la tele' : bar ? `Conectada por HDMI eARC${bar.title ? ` · ${bar.title}` : ''}` : 'Por HDMI eARC, a través de la tele'}</span></div>
      </div>
      <div class="row4">
        <button type="button" class="key danger-key" disabled={tv.switching || !tv.state} onclick={() => tv.power(!on)}>
          <span class="cap"><Icon name="power" /></span><span class="lbl">{tv.switching ? '…' : on ? 'Apagar' : 'Encender'}</span></button>
        <button type="button" class="key light" disabled={!on} use:holdKey={'Mute'}><span class="cap"><Icon name="muted" /></span><span class="lbl">Silencio</span></button>
        <button type="button" class="key light" disabled={!on} use:holdKey={'SleepTimer'}><span class="cap"><Icon name="time" /></span><span class="lbl">Apagar en…</span></button>
      </div>
    </section>

    <fieldset class="remote" disabled={!on}>
      <section class="card">
        <h2>Volumen</h2>
        <div class="volume">
          <button type="button" class="cap big" aria-label="Bajar volumen" use:holdKey={'VolumeDown'}><Icon name="minus" size={28} /></button>
          <span class="hint">Mantén pulsado para subir o bajar seguido</span>
          <button type="button" class="cap big primary-key" aria-label="Subir volumen" use:holdKey={'VolumeUp'}><Icon name="plus" size={28} /></button>
        </div>
        <p class="hint">La tele no sabe a qué volumen está la barra, así que aquí no sale el número.</p>
      </section>

      <section class="card">
        <h2>¿Por dónde suena la tele?</h2>
        <button type="button" class="tonal wide" use:holdKey={'AudioOutput_Toggle'}><Icon name="soundbar" size={20} />Cambiar entre barra y altavoces de la tele</button>
      </section>

      <section class="card">
        <div class="card-head"><h2>Ajustes avanzados</h2><span class="badge-exp"><Icon name="flask" size={14} />Experimental</span></div>
        <p class="hint">Modo de sonido, voz clara, modo noche, subwoofer y altavoces traseros: Sony no publica cómo controlarlos por la red. BMO intentará hablar con la barra por Bluetooth más adelante; de momento puedes abrirlos en la tele.</p>
        <button type="button" class="tonal wide" use:holdKey={'ActionMenu'}><Icon name="quick" size={20} />Abrir los ajustes rápidos en la tele</button>
      </section>
    </fieldset>
  {/if}
</main>

{#if sheet === 'entradas'}
  <Sheet title="Entrada" onclose={() => (sheet = null)}>
    <div class="list">
      {#each inputs as input (input.uri)}
        <button type="button" class="item" onclick={() => { tv.setInput(input); sheet = null; }}>
          <span class="tile-icon c-other"><Icon name={input.uri.includes('cec') ? 'other' : 'input'} size={20} /></span>
          <span class="grow"><span class="title">{input.title}</span><small>{input.connected ? 'Conectado' : 'Sin nada enchufado'}</small></span>
        </button>
      {:else}
        <p class="empty">La tele no ha dado sus entradas.</p>
      {/each}
    </div>
  </Sheet>
{:else if sheet === 'numeros'}
  <Sheet title="Números" onclose={() => (sheet = null)}>
    <div class="numpad">
      {#each DIGITS as d (d)}
        <button type="button" class="num" class:primary-key={d === 'Confirm'} use:holdKey={d === 'DOT' || d === 'Confirm' ? d : `Num${d}`}>{d === 'DOT' ? '·' : d === 'Confirm' ? 'OK' : d}</button>
      {/each}
    </div>
    <p class="hint">«·» es el punto de los subcanales (p. ej. 1·2).</p>
  </Sheet>
{:else if sheet === 'texto'}
  <Sheet title="Escribir en la tele" onclose={() => (sheet = null)}>
    <form class="text-form" onsubmit={(event) => { event.preventDefault(); send(); }}>
      <label for="tv-text" class="sr-only">Texto</label>
      <input id="tv-text" type="text" bind:value={text} maxlength="200" placeholder="el ministerio del tiempo" autocomplete="off">
      <button type="submit" class="primary" disabled={sending || !text.trim()}>Enviar</button>
    </form>
    <p class="hint">Se escribe en el buscador o campo que tenga abierto la tele.</p>
  </Sheet>
{/if}

<style>
  .mando { gap: 16px; }
  .card { background: var(--bmo-surface); border-radius: var(--bmo-radius); box-shadow: var(--bmo-shadow); padding: 16px;
    display: flex; flex-direction: column; gap: 14px; }
  .card h2 { font: 800 1.0625rem/1.3 var(--bmo-font-display); margin: 0; }
  .card-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
  .hint { color: var(--bmo-muted); font-size: .8125rem; margin: 0; line-height: 1.4; }
  .foot { padding: 0 4px; }
  fieldset.remote { border: 0; margin: 0; padding: 0; min-width: 0; display: flex; flex-direction: column; gap: 16px; }
  fieldset.remote:disabled { opacity: .5; }

  .status { background: var(--bmo-screen); color: var(--bmo-screen-ink); border-radius: var(--bmo-radius); padding: 16px;
    display: flex; flex-direction: column; gap: 14px; }
  .status-head { display: flex; align-items: center; gap: 12px; }
  .status-icon { width: 44px; height: 44px; border-radius: 14px; background: var(--bmo-surface); display: grid; place-items: center; flex: none; }
  .status-text { display: flex; flex-direction: column; gap: 2px; }
  .status-text strong { font: 800 1.0625rem/1.25 var(--bmo-font-display); }
  .status-text span { font-size: .8125rem; font-weight: 500; }

  .row4 { display: grid; grid-template-columns: repeat(4, 1fr); gap: 10px; }
  .row4.wrap { row-gap: 14px; }
  .row6 { display: grid; grid-template-columns: repeat(6, 1fr); gap: 8px; }
  .key { all: unset; display: flex; flex-direction: column; align-items: center; gap: 6px; cursor: pointer; min-width: 0;
    -webkit-tap-highlight-color: transparent; touch-action: manipulation; user-select: none; -webkit-user-select: none; }
  .key:disabled { cursor: default; opacity: .45; }
  .key:focus-visible .cap { outline: 2px solid var(--bmo-primary); outline-offset: 2px; }
  .cap { height: 52px; width: 100%; border-radius: 14px; background: var(--bmo-surface-2); color: var(--bmo-text); display: grid; place-items: center;
    border: 0; padding: 0; min-height: 0; transition: transform .08s, filter .15s; }
  .key:active .cap, .cap.solo:active { transform: scale(.94); }
  .key.light .cap { background: var(--bmo-surface); }
  .danger-key .cap { background: var(--bmo-red); color: #fff; }
  .primary-key { background: var(--bmo-primary); color: var(--bmo-on-primary); }
  .primary-key:hover { background: var(--bmo-primary); }
  .lbl { font-size: .75rem; font-weight: 500; color: var(--bmo-muted); text-align: center; line-height: 1.2; overflow-wrap: anywhere; }
  .status .lbl { color: var(--bmo-screen-ink); }
  .cap.solo { touch-action: manipulation; user-select: none; -webkit-user-select: none; }

  .nav { display: flex; align-items: center; justify-content: center; gap: 14px; }
  .rocker { width: 64px; height: 168px; border-radius: 32px; background: var(--bmo-surface-2); display: flex; flex-direction: column;
    align-items: center; justify-content: space-between; padding: 6px 0; flex: none; }
  .rocker button { border: 0; background: none; width: 56px; height: 56px; min-height: 0; padding: 0; border-radius: 28px;
    touch-action: manipulation; user-select: none; -webkit-user-select: none; }
  .rocker button:active { background: color-mix(in srgb, var(--bmo-text) 10%, transparent); }
  .rocker span { font-size: .75rem; font-weight: 600; color: var(--bmo-muted); }
  .dpad { position: relative; width: 174px; height: 174px; border-radius: 50%; background: var(--bmo-surface-2); flex: none; }
  .dpad button { position: absolute; border: 0; padding: 0; min-height: 0; background: none; touch-action: manipulation;
    user-select: none; -webkit-user-select: none; }
  .d { width: 52px; height: 52px; border-radius: 26px; }
  .d:active { background: color-mix(in srgb, var(--bmo-text) 10%, transparent); }
  .up { top: 4px; left: 61px; } .down { bottom: 4px; left: 61px; } .left { left: 4px; top: 61px; } .right { right: 4px; top: 61px; }
  .ok { left: 49px; top: 49px; width: 76px; height: 76px; border-radius: 50%; background: var(--bmo-primary) !important;
    color: var(--bmo-on-primary); font: 800 1.0625rem var(--bmo-font-display); }
  .ok:active { transform: scale(.95); }

  .apps { display: grid; grid-template-columns: repeat(4, 1fr); gap: 14px 8px; }
  .app { all: unset; display: flex; flex-direction: column; align-items: center; gap: 6px; cursor: pointer; min-width: 0; }
  .app img, .app-initial { width: 56px; height: 56px; border-radius: 14px; object-fit: cover; background: var(--bmo-container); }
  .app-initial { display: grid; place-items: center; font: 800 1.5rem var(--bmo-font-display); color: var(--bmo-on-container); }
  .app:active img, .app:active .app-initial { transform: scale(.94); }
  .app .lbl { color: var(--bmo-text); }
  .app:focus-visible img { outline: 2px solid var(--bmo-primary); outline-offset: 2px; }

  .colors { display: grid; grid-template-columns: repeat(4, 1fr); gap: 10px; }
  .color { min-height: 28px; height: 28px; border: 0; padding: 0; border-radius: 14px; }
  .c-red { background: var(--bmo-red); } .c-green { background: var(--bmo-green); }
  .c-yellow { background: var(--bmo-yellow); } .c-blue { background: var(--bmo-blue); }

  .volume { display: flex; align-items: center; justify-content: space-between; gap: 12px; }
  .volume .hint { text-align: center; }
  .cap.big { width: 72px; height: 64px; flex: none; touch-action: manipulation; user-select: none; -webkit-user-select: none; }
  .wide { width: 100%; }
  .link { border: 0; background: none; color: var(--bmo-primary); min-height: 32px; padding: 0 4px; font-size: .875rem; }
  .badge-exp { display: inline-flex; align-items: center; gap: 4px; padding: 3px 10px 3px 8px; border-radius: 999px;
    background: var(--bmo-warn-bg); color: var(--bmo-warn-ink); font-size: .75rem; font-weight: 600; }

  .numpad { display: grid; grid-template-columns: repeat(3, 1fr); gap: 10px; }
  .num { min-height: 56px; border: 0; border-radius: 14px; background: var(--bmo-surface-2); font: 700 1.375rem var(--bmo-font);
    touch-action: manipulation; user-select: none; -webkit-user-select: none; }
  .text-form { display: flex; gap: 8px; }
  .text-form input { flex: 1; min-width: 0; }
</style>

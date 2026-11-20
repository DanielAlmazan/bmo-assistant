<!-- BMO: the live face in his screen, subtitles, and the chat as a sheet. -->
<script lang="ts">
  import { onMount, tick } from 'svelte';
  import * as face from '../lib/face';
  import { bmo } from '../lib/bmo.svelte';
  import { subtitle } from '../lib/subtitle.svelte';
  import Icon from '../components/Icon.svelte';

  const STATES: Record<string, [string, string]> = {
    idle: ['En reposo · di «Bimo»', '#7e9a93'],
    listening: ['Te escucho…', 'var(--bmo-green)'],
    thinking: ['Pensando…', 'var(--bmo-yellow)'],
    speaking: ['Hablando', 'var(--bmo-blue)'],
    offline: ['Sin conexión', 'var(--bmo-red)'],
  };
  const SUGGESTIONS = ['¿Qué hora es?', '¿Va a llover mañana?', '¿Qué hay encendido?'];

  let svg: SVGSVGElement;
  let log: HTMLDivElement;
  let input: HTMLInputElement;
  let text = $state('');
  const pill = $derived(STATES[bmo.state] ?? STATES.idle);

  onMount(() => {
    const detach = face.attach(svg);
    face.setState(bmo.state);
    if (location.hash === '#chat') {
      input.focus();
      history.replaceState(null, '', '/');
    }
    return detach;
  });

  // Keep the newest message in view.
  $effect(() => {
    void bmo.messages.length;
    void tick().then(() => { if (log) log.scrollTop = log.scrollHeight; });
  });

  function send(message = text) {
    if (bmo.send(message) && message === text) text = '';
  }
</script>

<div class="bmo-page">
  <section class="face-area" aria-label="Cara de BMO">
    <div class="face-top">
      <span class="state" role="status" style:--dot={pill[1]}>{pill[0]}</span>
      <button type="button" class="audio" onclick={() => bmo.toggleAudio()}
        aria-label={bmo.audioHere ? 'Las respuestas suenan en este dispositivo. Cambiar al altavoz de BMO' : 'Las respuestas suenan en el altavoz de BMO. Cambiar a este dispositivo'}>
        <Icon name={bmo.audioHere ? 'phone' : 'pi'} size={18} />{bmo.audioHere ? 'Suena aquí' : 'Suena en BMO'}
      </button>
    </div>
    <div class="screen-frame">
      <svg bind:this={svg} role="img" aria-label="Cara de BMO"></svg>
    </div>
    <p class="subtitle" class:on={subtitle.on} class:heard={subtitle.heard} aria-live="polite">{subtitle.text}</p>
  </section>

  <section class="chat" aria-label="Conversación">
    <div class="log" bind:this={log}>
      {#each bmo.messages as message (message.id)}
        {#if message.done}
          <div class="msg bmo done"><span class="check"><Icon name="check" size={14} /></span>{message.text}</div>
        {:else}
          <div class="msg {message.who}">{message.text}</div>
        {/if}
      {:else}
        <p class="hello">Escribe a BMO, o háblale por su micrófono diciendo «Bimo».</p>
      {/each}
    </div>
    <div class="suggestions" role="group" aria-label="Sugerencias">
      {#each SUGGESTIONS as suggestion (suggestion)}
        <button type="button" onclick={() => send(suggestion)} disabled={!bmo.connected}>{suggestion}</button>
      {/each}
    </div>
    <form class="composer" onsubmit={(event) => { event.preventDefault(); send(); }}>
      <label for="chat-input" class="sr-only">Mensaje para BMO</label>
      <input id="chat-input" type="text" bind:this={input} bind:value={text} placeholder="Escribe a BMO…" autocomplete="off" enterkeyhint="send">
      <button type="submit" class="send" aria-label="Enviar" disabled={!bmo.connected || !text.trim()}><Icon name="send" /></button>
    </form>
    {#if bmo.status}<p class="status-line">{bmo.status}</p>{/if}
  </section>
</div>

<style>
  .bmo-page { min-height: calc(100dvh - var(--bmo-tabbar-h) - env(safe-area-inset-bottom)); height: calc(100dvh - var(--bmo-tabbar-h) - env(safe-area-inset-bottom));
    display: flex; flex-direction: column; background: var(--bmo-body); }
  .face-area { padding: max(12px, env(safe-area-inset-top)) 20px 14px; display: flex; flex-direction: column; align-items: center; gap: 12px; flex: none; }
  .face-top { align-self: stretch; display: flex; justify-content: space-between; align-items: center; gap: 8px; }
  .state { min-height: 32px; padding: 0 12px; border-radius: 16px; background: var(--bmo-body-deep); color: var(--bmo-body-ink);
    font-size: .8125rem; font-weight: 600; display: inline-flex; align-items: center; gap: 8px; }
  .state::before { content: ''; width: 8px; height: 8px; border-radius: 50%; background: var(--dot); }
  .audio { min-height: 36px; border: 0; background: var(--bmo-body-deep); color: var(--bmo-body-ink); font-size: .8125rem; padding: 0 12px; }
  .audio:hover { background: var(--bmo-body-deep); filter: brightness(1.08); }
  .screen-frame { width: min(100%, 720px, calc(36dvh * 16 / 9)); aspect-ratio: 16 / 9; border-radius: 28px; background: #c9e4c3;
    box-shadow: inset 0 0 0 6px var(--bmo-body-deep); padding: 6px; }
  .screen-frame svg { display: block; width: 100%; height: 100%; border-radius: 22px; touch-action: manipulation; }
  .subtitle { margin: 0; min-height: 1.35em; max-width: min(100%, 640px); text-align: center; color: var(--bmo-body-ink);
    font: 700 1.125rem/1.35 var(--bmo-font-display); visibility: hidden; }
  .subtitle.on { visibility: visible; }
  .subtitle.heard { opacity: .85; font-style: italic; }
  .chat { flex: 1; min-height: 0; background: var(--bmo-bg); border-radius: 28px 28px 0 0; display: flex; flex-direction: column;
    padding: 10px 16px 12px; gap: 10px; }
  .chat::before { content: ''; align-self: center; width: 40px; height: 4px; border-radius: 2px; background: var(--bmo-line); flex: none; }
  .log { flex: 1; min-height: 0; overflow-y: auto; display: flex; flex-direction: column; gap: 10px; padding: 4px 0; overscroll-behavior: contain; }
  .msg { max-width: 82%; padding: 10px 14px; font-size: 1rem; line-height: 1.45; white-space: pre-wrap; overflow-wrap: anywhere; }
  .msg.user { align-self: flex-end; background: var(--bmo-primary); color: var(--bmo-on-primary); border-radius: 20px 20px 6px 20px; }
  .msg.bmo { align-self: flex-start; background: var(--bmo-surface); border-radius: 20px 20px 20px 6px; box-shadow: var(--bmo-shadow); }
  .msg.done { display: inline-flex; align-items: center; gap: 8px; }
  .check { width: 22px; height: 22px; border-radius: 50%; background: var(--bmo-ok-bg); color: var(--bmo-ok-ink); display: grid; place-items: center; }
  .hello { margin: auto; text-align: center; color: var(--bmo-muted); max-width: 280px; }
  .suggestions { display: flex; gap: 8px; overflow-x: auto; flex: none; scrollbar-width: none; }
  .suggestions button { flex: none; min-height: 36px; border-radius: 18px; border: 1px solid var(--bmo-line); background: var(--bmo-surface);
    font-weight: 500; font-size: .875rem; }
  .composer { display: flex; gap: 8px; align-items: center; flex: none; }
  .composer input { flex: 1; min-height: 52px; border-radius: 26px; padding: 0 20px; }
  .send { width: 52px; min-height: 52px; padding: 0; border: 0; background: var(--bmo-primary); color: var(--bmo-on-primary); flex: none; }
  .send:hover { background: var(--bmo-primary); filter: brightness(1.06); }
  .status-line { margin: 0; font-size: .8125rem; color: var(--bmo-muted); padding: 0 8px; }
  @media (min-width: 900px) {
    .bmo-page { height: 100dvh; min-height: 100dvh; flex-direction: row; }
    .face-area { flex: 1.3; justify-content: center; padding: 32px; }
    .screen-frame { width: min(100%, 860px); }
    .chat { flex: 1; max-width: 520px; border-radius: 28px 0 0 28px; padding: 20px; }
    .chat::before { display: none; }
  }
</style>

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

  // The chat sheet: peeking under the face, or expanded up to the status bar.
  // It follows a drag on its grip and snaps to the nearer position.
  let faceTop = $state<HTMLDivElement>();
  let faceHeight = $state(0);
  let expanded = $state(false);
  let drag = $state<{ startY: number; startTop: number; top: number; moved: boolean; at: number } | null>(null);
  // Just under the status pill, which stays visible; re-measured as the face area resizes.
  const fullTop = $derived.by(() => { void faceHeight; return faceTop ? faceTop.offsetTop + faceTop.offsetHeight + 8 : 64; });
  const sheetTop = $derived(drag ? drag.top : expanded ? fullTop : faceHeight);
  // The on-screen keyboard: while it is up, the sheet fills what is left of
  // the screen (the visual viewport), so the input and the last messages show.
  let keyboard = $state<{ top: number; height: number } | null>(null);

  function grab(event: PointerEvent) {
    (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
    drag = { startY: event.clientY, startTop: sheetTop, top: sheetTop, moved: false, at: event.timeStamp };
  }
  function move(event: PointerEvent) {
    if (!drag) return;
    const dy = event.clientY - drag.startY;
    if (Math.abs(dy) > 6) drag.moved = true;
    drag.top = Math.min(faceHeight, Math.max(fullTop, drag.startTop + dy));
  }
  function release(event: PointerEvent) {
    if (!drag) return;
    const { moved, top, startTop, at } = drag;
    drag = null;
    if (!moved) { expanded = !expanded; return; }
    const flick = event.timeStamp - at < 300 && Math.abs(top - startTop) > 30;
    expanded = flick ? top < startTop : top < (fullTop + faceHeight) / 2;
  }

  onMount(() => {
    const viewport = window.visualViewport;
    // Compared with the tallest viewport seen, because some browsers (iOS
    // Safari) shrink innerHeight with the keyboard too.
    let tallest = viewport?.height ?? 0;
    const follow = () => {
      if (!viewport) return;
      tallest = Math.max(tallest, viewport.height, window.innerHeight);
      const open = tallest - viewport.height > 120;
      // The keyboard going down brings the face back.
      if (keyboard && !open) expanded = false;
      keyboard = open ? { top: viewport.offsetTop, height: viewport.height } : null;
    };
    viewport?.addEventListener('resize', follow);
    viewport?.addEventListener('scroll', follow);
    const detach = face.attach(svg);
    face.setState(bmo.state);
    if (location.hash === '#chat') {
      input.focus();
      history.replaceState(history.state, '', '/');
    }
    return () => {
      detach();
      viewport?.removeEventListener('resize', follow);
      viewport?.removeEventListener('scroll', follow);
    };
  });

  // Keep the newest message in view.
  $effect(() => {
    void bmo.messages.length;
    void keyboard?.height;
    void expanded;
    void tick().then(() => { if (log) log.scrollTop = log.scrollHeight; });
  });

  // ---- Microphone: tap to talk, tap again to send ---------------------------
  // The clip goes to /api/transcribe (Whisper on BMO) and what it heard is
  // sent as an ordinary chat message.
  const MAX_RECORDING_MS = 20000;
  let recorder: MediaRecorder | null = null;
  let stream: MediaStream | null = null;
  let chunks: Blob[] = [];
  let limit = 0;
  let recording = $state(false);
  let transcribing = $state(false);
  let micStatus = $state('');

  async function toggleMic() {
    if (recording) {
      stopRecording();
      // Free the microphone before playing anything, then use this tap (a
      // gesture) to let the reply play on this device.
      stream?.getTracks().forEach((track) => track.stop());
      bmo.unlockAudio();
      return;
    }
    if (recorder || transcribing) return;
    bmo.prepareRecording();
    micStatus = '';
    if (!navigator.mediaDevices?.getUserMedia || typeof MediaRecorder === 'undefined') {
      micStatus = window.isSecureContext ? 'Este navegador no puede grabar audio.' : 'El micrófono web requiere HTTPS.';
      return;
    }
    try {
      stream = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: true, noiseSuppression: true }, video: false });
      const preferred = ['audio/webm;codecs=opus', 'audio/mp4', 'audio/ogg;codecs=opus'].find((t) => MediaRecorder.isTypeSupported(t));
      recorder = preferred ? new MediaRecorder(stream, { mimeType: preferred }) : new MediaRecorder(stream);
      chunks = [];
      recorder.ondataavailable = (e) => { if (e.data.size) chunks.push(e.data); };
      recorder.onstop = sendRecording;
      recorder.start(250);
      recording = true;
      limit = window.setTimeout(stopRecording, MAX_RECORDING_MS);
    } catch (error) {
      releaseMic();
      const name = error instanceof DOMException ? error.name : '';
      console.warn('microphone unavailable', error);
      micStatus = !window.isSecureContext ? 'El micrófono web requiere HTTPS.'
        : name === 'NotAllowedError' ? 'El navegador no deja usar el micrófono: permítelo en los ajustes de la web.'
        : `No se pudo acceder al micrófono${name ? ` (${name})` : ''}.`;
    }
  }
  function stopRecording() {
    if (recorder && recorder.state === 'recording') recorder.stop();
    else releaseMic();
  }
  function releaseMic() {
    clearTimeout(limit);
    stream?.getTracks().forEach((track) => track.stop());
    stream = null;
    recorder = null;
    recording = false;
  }
  async function sendRecording() {
    const mime = (recorder?.mimeType || 'audio/webm').split(';')[0];
    const blob = new Blob(chunks, { type: mime });
    releaseMic();
    if (!blob.size) return;
    transcribing = true;
    try {
      const response = await fetch('/api/transcribe', { method: 'POST', headers: { 'Content-Type': mime }, body: blob });
      if (!response.ok) throw new Error(String(response.status));
      const heard = String((await response.json()).text ?? '').trim();
      if (!heard) micStatus = 'No te he entendido; prueba otra vez.';
      else if (!bmo.send(heard)) text = heard;
    } catch {
      micStatus = 'No se pudo entender el audio.';
    } finally {
      transcribing = false;
    }
  }
  onMount(() => releaseMic);

  function send(message = text) {
    if (bmo.send(message) && message === text) text = '';
    // Sending hides the keyboard, so the face shows while BMO answers.
    input.blur();
  }
</script>

<div class="bmo-page">
  <section class="face-area" aria-label="Cara de BMO" bind:clientHeight={faceHeight}>
    <div class="face-top" bind:this={faceTop}>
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

  <section class="chat" aria-label="Conversación" class:dragging={!!drag} class:keyboard={!!keyboard}
    style:--sheet-top="{sheetTop}px" style:--kb-top="{keyboard?.top ?? 0}px" style:--kb-height="{keyboard?.height ?? 0}px">
    <button type="button" class="grip" aria-expanded={expanded} aria-label={expanded ? 'Reducir la conversación' : 'Ampliar la conversación'}
      onpointerdown={grab} onpointermove={move} onpointerup={release} onpointercancel={() => (drag = null)}
      onkeydown={(event) => { if (event.key === 'Enter' || event.key === ' ') { event.preventDefault(); expanded = !expanded; } }}></button>
    <div class="log" bind:this={log}>
      {#each bmo.messages as message (message.id)}
        {#if message.done}
          <div class="msg bmo done"><span class="check"><Icon name="check" size={14} /></span>{message.text}</div>
        {:else}
          <div class="msg {message.who}">{message.text}</div>
        {/if}
      {:else}
        <p class="hello">Escribe a BMO, o toca el micrófono para hablarle.</p>
      {/each}
    </div>
    <div class="suggestions" role="group" aria-label="Sugerencias">
      {#each SUGGESTIONS as suggestion (suggestion)}
        <button type="button" onclick={() => send(suggestion)} disabled={!bmo.connected}>{suggestion}</button>
      {/each}
    </div>
    <form class="composer" onsubmit={(event) => { event.preventDefault(); send(); }}>
      <label for="chat-input" class="sr-only">Mensaje para BMO</label>
      <input id="chat-input" type="text" bind:this={input} bind:value={text} onfocus={() => (expanded = true)} onblur={() => (expanded = false)} placeholder="Escribe a BMO…" autocomplete="off" enterkeyhint="send">
      {#if text.trim()}
        <button type="submit" class="send" aria-label="Enviar" disabled={!bmo.connected}><Icon name="send" /></button>
      {:else}
        <button type="button" class="send mic" class:recording aria-label={recording ? 'Dejar de grabar y enviar' : 'Hablar a BMO'}
          aria-pressed={recording} disabled={!bmo.connected || transcribing} onclick={toggleMic}><Icon name={recording ? 'send' : 'mic'} /></button>
      {/if}
    </form>
    {#if recording}<p class="status-line rec">Te escucho… toca de nuevo para enviar.</p>
    {:else if transcribing}<p class="status-line">Entendiendo lo que has dicho…</p>
    {:else if micStatus}<p class="status-line">{micStatus}</p>{/if}
    {#if bmo.status}<p class="status-line">{bmo.status}</p>{/if}
  </section>
</div>

<style>
  .bmo-page { min-height: calc(100dvh - var(--bmo-tabbar-h) - env(safe-area-inset-bottom)); height: calc(100dvh - var(--bmo-tabbar-h) - env(safe-area-inset-bottom));
    display: flex; flex-direction: column; background: var(--bmo-body); position: relative; overflow: hidden; }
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
  .chat { position: absolute; left: 0; right: 0; bottom: 0; top: var(--sheet-top); min-height: 0; background: var(--bmo-bg);
    border-radius: 28px 28px 0 0; display: flex; flex-direction: column; padding: 0 16px 12px; gap: 10px;
    box-shadow: 0 -4px 16px rgba(0, 0, 0, .12); transition: top .28s cubic-bezier(.2, .8, .2, 1); }
  .chat.dragging { transition: none; }
  .chat.keyboard { position: fixed; z-index: 75; top: var(--kb-top); height: var(--kb-height); bottom: auto; transition: none; }
  .grip { flex: none; align-self: stretch; min-height: 28px; padding: 0; border: 0; border-radius: 0; background: transparent;
    display: grid; place-items: center; cursor: grab; touch-action: none; }
  .grip::before { content: ''; width: 40px; height: 4px; border-radius: 2px; background: var(--bmo-line-strong); }
  .grip:hover { background: transparent; }
  .chat.keyboard .grip { pointer-events: none; }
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
  .send.recording, .send.recording:hover { background: var(--bmo-red); color: #fff; animation: pulse 1.2s ease-in-out infinite; }
  .status-line.rec { color: var(--bmo-red); font-weight: 600; }
  @keyframes pulse { 50% { box-shadow: 0 0 0 8px color-mix(in srgb, var(--bmo-red) 25%, transparent); } }
  @media (prefers-reduced-motion: reduce) { .send.recording { animation: none; } }
  .status-line { margin: 0; font-size: .8125rem; color: var(--bmo-muted); padding: 0 8px; }
  @media (min-width: 900px) {
    .bmo-page { height: 100dvh; min-height: 100dvh; flex-direction: row; }
    .face-area { flex: 1.3; justify-content: center; padding: 32px; }
    .screen-frame { width: min(100%, 860px); }
    .chat, .chat.keyboard { position: static; flex: 1; height: auto; max-width: 520px; border-radius: 28px 0 0 28px; padding: 20px; box-shadow: none; }
    .grip { display: none; }
  }
</style>

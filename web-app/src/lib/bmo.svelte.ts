// The live connection to BMO (/ws): chat, BMO's state and the replies'
// audio. It lives for the whole app, so moving between tabs never cuts a
// reply short.
//
// Replies played on this device: per sentence the server sends a
// `speak_audio` event (lip-sync timeline) followed by the WAV as a binary
// frame, and `speak_end` after the last one. Sentences play one after
// another on a single <audio> element (on iPhone, Web Audio is muted by the
// silent switch; a media element unlocked by one tap keeps playing later
// sources), and the face starts each timeline when its sound starts. While
// a reply of ours is in flight the face follows this queue, not the
// server's global state. Every reply is acknowledged with `spoken`.

import * as face from './face';
import { subtitle } from './subtitle.svelte';
import type { Timeline } from './face';

const WS_URL = `${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/ws`;
// Give up on a reply that never finishes (lost speak_end).
const REPLY_WATCHDOG_MS = 120000;
const AUDIO_KEY = 'bmo-audio';

/** One line of the chat. */
export interface ChatMessage {
  id: number;
  who: 'user' | 'bmo';
  text: string;
  /** A silent «✓» (device orders): shown as «Hecho». */
  done: boolean;
}

/** BMO's state names, as the face uses them. */
export type BmoState = 'idle' | 'listening' | 'thinking' | 'speaking' | 'offline';

interface Sentence { timeline: Timeline; url: string; started: boolean; timer: number }

class Bmo {
  connected = $state(false);
  state = $state<BmoState>('offline');
  messages = $state<ChatMessage[]>([]);
  status = $state('Conectando con BMO…');
  /** Replies play on this device (true) or on BMO's speaker. */
  audioHere = $state(true);

  #ws: WebSocket | null = null;
  #nextId = 1;
  #audio: HTMLAudioElement | null = null;
  #queue: Sentence[] = [];
  #current: Sentence | null = null;
  #pending: Timeline | null = null;
  #ended: number | null = null;
  #busy = false;
  #watchdog = 0;
  #played = 0;
  #failed = 0;
  #error = '';
  #silentUrl = '';

  constructor() {
    const query = new URLSearchParams(location.search).get('audio');
    let stored: string | null = null;
    try { stored = localStorage.getItem(AUDIO_KEY); } catch { /* private mode */ }
    this.audioHere = query ? query !== 'bmo' : stored !== 'bmo';
    this.#connect();
  }

  /** Switches where replies play and remembers it on this device. */
  toggleAudio() {
    this.audioHere = !this.audioHere;
    try { localStorage.setItem(AUDIO_KEY, this.audioHere ? 'client' : 'bmo'); } catch { /* this session only */ }
  }

  /** Sends a chat message. Call it from the tap or key that sends it. */
  send(text: string): boolean {
    const message = text.trim();
    if (!message) return false;
    if (!this.#ws || this.#ws.readyState !== WebSocket.OPEN) {
      this.status = 'Sin conexión con BMO; reintentando…';
      return false;
    }
    this.#add('user', message);
    this.#unlockAudio();
    if (this.audioHere) this.#beginReply();
    this.#setFace('thinking');
    this.#ws.send(JSON.stringify({ action: 'chat', message, audio: this.audioHere ? 'client' : 'bmo' }));
    return true;
  }

  /**
   * Readies this device's speaker for a reply sent later, outside the tap
   * (the chat microphone sends once the transcription arrives). Call it from
   * a tap: phones only let a page start audio from a gesture.
   */
  unlockAudio() {
    this.#unlockAudio();
  }

  /**
   * Lets the page record: Safari refuses the microphone while the audio
   * session is `playback`. Nothing plays here, because starting playback
   * while capture starts makes iOS cut the recording short.
   */
  prepareRecording() {
    this.#setAudioSession('play-and-record');
  }

  /** Asks BMO to listen through its own microphone (only while idle). */
  listen() {
    if (this.#ws && this.#ws.readyState === WebSocket.OPEN) this.#ws.send(JSON.stringify({ action: 'listen' }));
  }

  #add(who: ChatMessage['who'], text: string) {
    const done = who === 'bmo' && /^✓/.test(text);
    this.messages.push({ id: this.#nextId++, who, text: done ? text.replace(/^✓\s*/, '') || 'Hecho' : text, done });
    if (this.messages.length > 200) this.messages.splice(0, this.messages.length - 200);
  }

  #setFace(name: BmoState) {
    this.state = name;
    face.setState(name);
  }

  // ---- Connection ------------------------------------------------------------

  #connect() {
    this.status = 'Conectando con BMO…';
    const ws = new WebSocket(WS_URL);
    ws.binaryType = 'arraybuffer';
    this.#ws = ws;
    ws.onopen = () => {
      this.connected = true;
      this.status = '';
      if (this.state === 'offline') this.#setFace('idle');
    };
    ws.onmessage = (event) => {
      if (typeof event.data !== 'string') {
        this.#onAudioFrame(event.data as ArrayBuffer);
        return;
      }
      let d: Record<string, unknown>;
      try { d = JSON.parse(event.data); } catch { return; }
      if (d.type === 'state') {
        if (!this.#busy) this.#setFace(String(d.state || '').toLowerCase() as BmoState);
      } else if (d.type === 'speak_audio') {
        this.#onSpeakAudio(d as Timeline);
      } else if (d.type === 'speak_end') {
        this.#onSpeakEnd(Number(d.id));
      } else if (d.type === 'speak' && !this.#busy) {
        face.speak(d as Timeline);
      } else if (d.type === 'heard') {
        subtitle.show(String(d.text ?? ''), { heard: true });
      } else if (d.type === 'chat') {
        this.#add('bmo', String(d.message ?? ''));
      }
    };
    ws.onclose = () => {
      this.connected = false;
      if (this.#busy) {
        this.#ended = null;
        this.#finishReply();
      }
      this.#setFace('offline');
      this.status = 'Sin conexión; reintentando…';
      window.setTimeout(() => this.#connect(), 3000);
    };
    ws.onerror = () => {
      this.status = 'No se pudo conectar con BMO.';
    };
  }

  // ---- Replies played here ---------------------------------------------------

  #silence() {
    if (this.#silentUrl) return this.#silentUrl;
    const rate = 8000, samples = 400;
    const view = new DataView(new ArrayBuffer(44 + samples * 2));
    const text = (offset: number, str: string) => [...str].forEach((c, i) => view.setUint8(offset + i, c.charCodeAt(0)));
    text(0, 'RIFF'); view.setUint32(4, 36 + samples * 2, true); text(8, 'WAVE');
    text(12, 'fmt '); view.setUint32(16, 16, true); view.setUint16(20, 1, true);
    view.setUint16(22, 1, true); view.setUint32(24, rate, true); view.setUint32(28, rate * 2, true);
    view.setUint16(32, 2, true); view.setUint16(34, 16, true);
    text(36, 'data'); view.setUint32(40, samples * 2, true);
    this.#silentUrl = URL.createObjectURL(new Blob([view.buffer], { type: 'audio/wav' }));
    return this.#silentUrl;
  }

  #noteAudioError(error: unknown) {
    this.#failed += 1;
    const e = error as { name?: string; message?: string } | null;
    this.#error = (e && (e.name || e.message)) || String(error);
    console.warn('BMO audio could not play', error);
    this.status = this.#error === 'NotAllowedError'
      ? 'El navegador ha bloqueado el audio: envía otro mensaje para activarlo.'
      : `No se pudo reproducir el audio (${this.#error}).`;
  }

  #ensureAudio() {
    if (this.#audio) return this.#audio;
    const audio = new Audio();
    audio.preload = 'auto';
    audio.setAttribute('playsinline', '');
    audio.onended = () => { if (this.#current && this.#current.url) this.#sentenceDone(); };
    audio.onerror = () => {
      if (!this.#current || !this.#current.url) return;
      this.#noteAudioError(audio.error || new Error('media error'));
      this.#sentenceDone();
    };
    audio.onplaying = () => {
      const item = this.#current;
      if (!item || !item.url || item.started) return;
      item.started = true;
      face.speak(item.timeline, { offsetMs: 0 });
    };
    this.#audio = audio;
    return audio;
  }

  #setAudioSession(type: 'playback' | 'play-and-record') {
    try {
      const session = (navigator as Navigator & { audioSession?: { type: string } }).audioSession;
      if (session) session.type = type;
    } catch (error) {
      console.warn('audioSession not set', error);
    }
  }

  // Must run inside a user gesture.
  #unlockAudio() {
    if (!this.audioHere) return;
    // Safari 17+: play even with the iPhone's silent switch on.
    this.#setAudioSession('playback');
    const audio = this.#ensureAudio();
    if (this.#current) return;
    audio.src = this.#silence();
    audio.play().catch((error) => console.warn('audio unlock failed', error));
  }

  #beginReply() {
    this.#busy = true;
    this.#ended = null;
    this.#pending = null;
    this.#played = 0;
    this.#failed = 0;
    this.#error = '';
    clearTimeout(this.#watchdog);
    this.#watchdog = window.setTimeout(() => this.#finishReply(), REPLY_WATCHDOG_MS);
  }

  #finishReply() {
    clearTimeout(this.#watchdog);
    if (this.#ended !== null && this.#ws && this.#ws.readyState === WebSocket.OPEN) {
      this.#ws.send(JSON.stringify({
        action: 'spoken', id: this.#ended, played: this.#played, failed: this.#failed, error: this.#error,
      }));
    }
    if (this.#current) {
      clearTimeout(this.#current.timer);
      if (this.#current.url) URL.revokeObjectURL(this.#current.url);
    }
    this.#queue.forEach((item) => item.url && URL.revokeObjectURL(item.url));
    this.#queue = [];
    this.#current = null;
    this.#busy = false;
    this.#ended = null;
    this.#setFace('idle');
  }

  #playNext() {
    const item = this.#queue.shift() ?? null;
    this.#current = item;
    if (!item) {
      if (this.#ended !== null) this.#finishReply();
      // Otherwise the next sentence is still being generated.
      else this.#setFace('thinking');
      return;
    }
    this.state = 'speaking';
    const duration = Number(item.timeline.duration_ms) || 0;
    const mouthOnly = () => {
      face.speak(item.timeline);
      item.timer = window.setTimeout(() => this.#sentenceDone(), duration);
    };
    if (!item.url) {
      mouthOnly();
      return;
    }
    const audio = this.#ensureAudio();
    audio.src = item.url;
    audio.play().then(() => { this.#played += 1; }).catch((error) => {
      if (this.#current !== item) return;
      this.#noteAudioError(error);
      // Still mouth the words, silently, so the reply ends.
      if (item.url) URL.revokeObjectURL(item.url);
      item.url = '';
      mouthOnly();
    });
  }

  #sentenceDone() {
    const item = this.#current;
    if (!item) return;
    clearTimeout(item.timer);
    if (item.url) URL.revokeObjectURL(item.url);
    this.#current = null;
    this.#playNext();
  }

  #enqueue(timeline: Timeline, wav: ArrayBuffer | null) {
    const url = wav ? URL.createObjectURL(new Blob([wav], { type: 'audio/wav' })) : '';
    this.#queue.push({ timeline, url, started: false, timer: 0 });
    if (!this.#current) this.#playNext();
  }

  #onSpeakAudio(d: Timeline) {
    if (!this.#busy) this.#beginReply();
    if (d.audio) this.#pending = d;
    else this.#enqueue(d, null);
  }

  #onAudioFrame(data: ArrayBuffer) {
    const timeline = this.#pending;
    this.#pending = null;
    if (timeline) this.#enqueue(timeline, data);
  }

  #onSpeakEnd(id: number) {
    this.#ended = id;
    if (!this.#current && this.#queue.length === 0) this.#finishReply();
  }
}

/** The app's one connection to BMO. */
export const bmo = new Bmo();

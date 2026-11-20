// BMO's animated face for the web app.
//
// The face model (states, mouth shapes, blinks, glances, lip-sync,
// reactions) is Rust: crates/bmo-face, the same code that draws the face on
// the Pi's own screen, compiled to /bmo-face.wasm (crates/bmo-face-wasm).
// This module loads it once, forwards events, and paints each scene it
// returns into the SVG that is attached (the BMO page), reusing the same
// elements frame after frame. The loop stops by itself when nothing moves,
// and nothing is painted while no SVG is attached; the model keeps its
// state, so the face is right when the page comes back.
//
// Lip-sync: `speak` takes the timeline the server sends the instant the
// speaker starts (viseme keyframes + loudness envelope + the sentence).

import { subtitle } from './subtitle.svelte';

const NS = 'http://www.w3.org/2000/svg';
const BG = '#C9E4C3';
const STATES: Record<string, number> = { idle: 0, listening: 1, thinking: 2, speaking: 3, offline: 4 };
const MOODS: Record<string, number> = { neutral: 0, happy: 1, curious: 2 };
const REACTIONS: Record<string, number> = { annoyed: 0, delighted: 1, surprised: 2 };
const EYES: [number, number][] = [[333.5, 271], [945.5, 271]];
const EYE_RADIUS = 95;
const MOUTH = { x: 640, y: 440, halfWidth: 140, halfHeight: 80 };

const query = new URLSearchParams(location.search);
const parsedOffset = Number.parseFloat(query.get('lipsync') ?? '');
// Output latency of pw-play + PipeWire; tune per installation.
const OFFSET_MS = Number.isFinite(parsedOffset) ? parsedOffset : 60;

/** A sentence's lip-sync timeline, as the server sends it. */
export interface Timeline {
  duration_ms?: number;
  frame_ms?: number;
  env?: number[];
  visemes?: [number, string][];
  mood?: string;
  text?: string;
  id?: number;
  audio?: boolean;
}

interface Shape {
  l?: string; d?: string; cx?: number; cy?: number; rx?: number; ry?: number;
  fill?: string; stroke?: string; sw?: number; o?: number;
}
interface Scene { t: number; b: number; c: string; s: Shape[]; a: boolean; w: number }

interface Exports {
  memory: WebAssembly.Memory;
  bmo_init(now: number, seed: number): void;
  bmo_frame(now: number): number;
  bmo_out_ptr(): number;
  bmo_alloc(bytes: number): number;
  bmo_free(ptr: number, bytes: number): void;
  bmo_set_state(code: number, now: number): void;
  bmo_speak(duration: number, frame: number, env: number, envLen: number, times: number, letters: number,
    keys: number, mood: number, offset: number, now: number): void;
  bmo_react(code: number, now: number): void;
  bmo_poke(where: number, now: number): void;
  bmo_sleep(on: number): void;
}

let wasm: Exports | null = null;
let loading: Promise<void> | null = null;
const pending: (() => void)[] = [];
const decoder = new TextDecoder();
let running = false;
let timer = 0;

// ---- Painting ----------------------------------------------------------------

interface View {
  svg: SVGSVGElement;
  clip: SVGPathElement;
  head: SVGGElement;
  screen: SVGGElement;
  pools: { head: SVGElement[]; screen: SVGElement[] };
  cache: WeakMap<Element, Record<string, string | number | null>>;
}
let view: View | null = null;

function el<K extends keyof SVGElementTagNameMap>(name: K, attrs: Record<string, string | number>, parent?: Element) {
  const node = document.createElementNS(NS, name);
  for (const [key, value] of Object.entries(attrs)) node.setAttribute(key, String(value));
  if (parent) parent.appendChild(node);
  return node;
}

function setAttr(node: Element, name: string, value: string | number | null | undefined) {
  if (!view) return;
  let cache = view.cache.get(node);
  if (!cache) { cache = {}; view.cache.set(node, cache); }
  const v = value ?? null;
  if (cache[name] === v) return;
  cache[name] = v;
  if (v === null) node.removeAttribute(name);
  else node.setAttribute(name, String(v));
}

function shapeNode(pool: SVGElement[], group: SVGGElement, index: number, tag: 'path' | 'ellipse') {
  const node = pool[index];
  if (node && node.tagName === tag) return node;
  const fresh = document.createElementNS(NS, tag);
  if (node) group.replaceChild(fresh, node);
  else group.appendChild(fresh);
  pool[index] = fresh;
  return fresh;
}

function paint(scene: Scene) {
  if (!view) return;
  const v = view;
  setAttr(v.head, 'transform', `rotate(${scene.t} 640 400) translate(0 ${scene.b})`);
  setAttr(v.clip, 'd', scene.c);
  const used = { head: 0, screen: 0 };
  for (const shape of scene.s) {
    const which = shape.l === 's' ? 'screen' : 'head';
    const group = which === 'screen' ? v.screen : v.head;
    const node = shapeNode(v.pools[which], group, used[which]++, shape.d !== undefined ? 'path' : 'ellipse');
    if (shape.d !== undefined) {
      setAttr(node, 'd', shape.d);
    } else {
      setAttr(node, 'cx', shape.cx);
      setAttr(node, 'cy', shape.cy);
      setAttr(node, 'rx', shape.rx);
      setAttr(node, 'ry', shape.ry);
    }
    setAttr(node, 'fill', shape.fill || 'none');
    setAttr(node, 'stroke', shape.stroke || null);
    setAttr(node, 'stroke-width', shape.stroke ? shape.sw : null);
    setAttr(node, 'stroke-linecap', shape.stroke ? 'round' : null);
    setAttr(node, 'stroke-linejoin', shape.stroke ? 'round' : null);
    setAttr(node, 'opacity', shape.o);
    setAttr(node, 'clip-path', shape.l === 'i' ? 'url(#bmo-mouth-clip)' : null);
    setAttr(node, 'display', null);
  }
  for (const which of ['head', 'screen'] as const) {
    v.pools[which].slice(used[which]).forEach((node) => setAttr(node, 'display', 'none'));
  }
}

// ---- The model loop ----------------------------------------------------------

function frame() {
  if (!wasm) return;
  const now = performance.now();
  const length = wasm.bmo_frame(now);
  const scene = JSON.parse(decoder.decode(new Uint8Array(wasm.memory.buffer, wasm.bmo_out_ptr(), length))) as Scene;
  paint(scene);
  if (scene.a && view) {
    requestAnimationFrame(frame);
  } else {
    running = false;
    // Sleep until the next blink or glance.
    timer = window.setTimeout(wake, Math.max(16, scene.w - performance.now()));
  }
}

function wake() {
  if (!wasm || running) return;
  running = true;
  clearTimeout(timer);
  frame();
}

function load(): Promise<void> {
  if (!loading) {
    loading = (async () => {
      const url = '/bmo-face.wasm';
      const result = WebAssembly.instantiateStreaming
        ? await WebAssembly.instantiateStreaming(fetch(url), {})
        : await WebAssembly.instantiate(await (await fetch(url)).arrayBuffer(), {});
      wasm = result.instance.exports as unknown as Exports;
      wasm.bmo_init(performance.now(), Math.random() * 1e9 + 1);
      pending.splice(0).forEach((fn) => fn());
      wake();
    })().catch((error) => console.error('BMO face: could not load /bmo-face.wasm', error));
  }
  return loading;
}

function call(fn: () => void) {
  if (wasm) { fn(); wake(); } else { pending.push(fn); void load(); }
}

function put(array: Uint8Array | Float64Array): [number, number] {
  const w = wasm as Exports;
  const bytes = array.byteLength;
  const ptr = w.bmo_alloc(bytes);
  new Uint8Array(w.memory.buffer, ptr, bytes).set(new Uint8Array(array.buffer, array.byteOffset, bytes));
  return [ptr, bytes];
}

// ---- Public API --------------------------------------------------------------

/** Paints the face into `svg` (cleared) until `detach`. */
export function attach(svg: SVGSVGElement): () => void {
  svg.setAttribute('viewBox', '0 0 1280 720');
  svg.setAttribute('preserveAspectRatio', 'xMidYMid meet');
  svg.replaceChildren();
  const defs = el('defs', {}, svg);
  const clip = el('path', {}, el('clipPath', { id: 'bmo-mouth-clip' }, defs));
  el('rect', { width: 1280, height: 720, fill: BG }, svg);
  const head = el('g', {}, svg);
  const screen = el('g', {}, svg);
  view = { svg, clip, head, screen, pools: { head: [], screen: [] }, cache: new WeakMap() };

  let press: { x: number; y: number; t: number } | null = null;
  const toView = (event: PointerEvent) => {
    const matrix = svg.getScreenCTM();
    if (!matrix) return null;
    const point = new DOMPoint(event.clientX, event.clientY).matrixTransform(matrix.inverse());
    return { x: point.x, y: point.y };
  };
  const down = (event: PointerEvent) => {
    const at = toView(event);
    if (at) press = { ...at, t: performance.now() };
  };
  const up = (event: PointerEvent) => {
    const start = press;
    press = null;
    const at = toView(event);
    if (!start || !at) return;
    const dx = at.x - start.x;
    const dy = at.y - start.y;
    if (Math.hypot(dx, dy) < 30 && performance.now() - start.t < 500) {
      const eye = EYES.findIndex(([x, y]) => Math.hypot(start.x - x, start.y - y) < EYE_RADIUS);
      if (eye >= 0) poke(eye);
      else if (Math.abs(start.x - MOUTH.x) < MOUTH.halfWidth && Math.abs(start.y - MOUTH.y) < MOUTH.halfHeight) poke(2);
    } else if (dx > 150 && Math.abs(dy) < dx) {
      react('delighted');
    }
  };
  svg.addEventListener('pointerdown', down);
  svg.addEventListener('pointerup', up);
  void load().then(() => { running = false; wake(); });
  return () => {
    svg.removeEventListener('pointerdown', down);
    svg.removeEventListener('pointerup', up);
    if (view && view.svg === svg) view = null;
  };
}

/** idle | listening | thinking | speaking | offline */
export function setState(name: string) {
  const code = STATES[name] ?? STATES.idle;
  call(() => wasm!.bmo_set_state(code, performance.now()));
}

/** Lip-syncs one sentence. `offsetMs` replaces the default speaker latency. */
export function speak(timeline: Timeline, options?: { offsetMs?: number }) {
  if (!timeline || !Array.isArray(timeline.visemes)) return;
  const offset = options && Number.isFinite(options.offsetMs) ? (options.offsetMs as number) : OFFSET_MS;
  if (timeline.text) subtitle.show(timeline.text, { ms: Number(timeline.duration_ms) || 0 });
  const started = performance.now();
  call(() => {
    const w = wasm as Exports;
    const keys = timeline.visemes ?? [];
    const env = Uint8Array.from(Array.isArray(timeline.env) ? timeline.env : []);
    const times = Float64Array.from(keys.map((key) => Number(key[0]) || 0));
    const letters = Uint8Array.from(keys.map((key) => String(key[1] || 'X').charCodeAt(0)));
    const parts = [put(env), put(times), put(letters)];
    // A call made before the model loaded keeps its original start.
    w.bmo_speak(
      Number(timeline.duration_ms) || 0, Number(timeline.frame_ms) || 20,
      parts[0][0], env.length, parts[1][0], parts[2][0], keys.length,
      MOODS[timeline.mood ?? ''] ?? 0, offset - (performance.now() - started), performance.now(),
    );
    parts.forEach(([ptr, bytes]) => w.bmo_free(ptr, bytes));
  });
}

/** annoyed | delighted | surprised */
export function react(name: string) {
  const code = REACTIONS[name];
  if (code !== undefined) call(() => wasm!.bmo_react(code, performance.now()));
}

/** 0 left eye, 1 right eye, 2 mouth. */
export function poke(where: number) {
  call(() => wasm!.bmo_poke(where, performance.now()));
}

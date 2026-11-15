// BMO's animated face on the web page.
//
// The face model (states, mouth shapes, blinks, glances, lip-sync,
// reactions) is Rust: crates/bmo-face, the same code that draws the face on
// the Pi's own screen, compiled to /bmo-face.wasm (crates/bmo-face-wasm).
// This file only loads it, forwards events, and paints each scene it
// returns into the inline SVG, reusing the same elements frame after frame.
// The loop stops by itself when nothing moves.
//
// Lip-sync: the server sends a `speak` event the instant the speaker starts
// playing (viseme keyframes + loudness envelope, and the sentence for
// subtitles). The model replays it against the page clock.
//
// Touch: tapping an eye makes BMO wink it shut and frown; tapping the mouth
// makes it press its lips together; dragging right across the face is a
// pat. A double tap is left to the page (it opens the chat).
//
// Public API (window.BmoFace): setState(name), speak(timeline, {offsetMs}),
// subtitle(text, {heard, ms}), react(name), poke(0|1|2), setSleeping(on),
// demo().
// `?lipsync=<ms>` shifts the mouth to compensate speaker latency.
(function () {
    'use strict';

    const NS = 'http://www.w3.org/2000/svg';
    const BG = '#C9E4C3';
    const STATES = { idle: 0, listening: 1, thinking: 2, speaking: 3, offline: 4 };
    const MOODS = { neutral: 0, happy: 1, curious: 2 };
    const REACTIONS = { annoyed: 0, delighted: 1, surprised: 2 };
    const EYES = [[333.5, 271], [945.5, 271]];
    const EYE_RADIUS = 95;
    const MOUTH = { x: 640, y: 440, halfWidth: 140, halfHeight: 80 };

    const query = new URLSearchParams(location.search);
    const parsedOffset = Number.parseFloat(query.get('lipsync') ?? '');
    // Output latency of pw-play + PipeWire; tune per installation.
    const OFFSET_MS = Number.isFinite(parsedOffset) ? parsedOffset : 60;

    const svg = document.getElementById('face');
    if (!svg) return;

    // ---- SVG skeleton --------------------------------------------------------

    function el(name, attrs, parent) {
        const node = document.createElementNS(NS, name);
        for (const [key, value] of Object.entries(attrs)) node.setAttribute(key, value);
        if (parent) parent.appendChild(node);
        return node;
    }

    svg.setAttribute('viewBox', '0 0 1280 720');
    svg.setAttribute('preserveAspectRatio', 'xMidYMid meet');
    svg.replaceChildren();
    const defs = el('defs', {}, svg);
    const clip = el('path', {}, el('clipPath', { id: 'bmo-mouth-clip' }, defs));
    el('rect', { width: 1280, height: 720, fill: BG }, svg);
    const head = el('g', {}, svg);
    const screen = el('g', {}, svg);
    const pools = { head: [], screen: [] };

    // Subtitles: an HTML band over the bottom of the face.
    const style = document.createElement('style');
    style.textContent =
        '#bmo-subtitle{position:fixed;left:0;right:0;margin:0 auto;width:fit-content;bottom:5vh;max-width:min(92vw,900px);' +
        'padding:.45em .9em;border-radius:14px;background:rgba(0,0,0,.55);color:#fff;font:600 clamp(15px,2.6vw,28px)/1.3 system-ui,sans-serif;' +
        'text-align:center;opacity:0;transition:opacity .3s;pointer-events:none;z-index:5}' +
        '#bmo-subtitle.on{opacity:1}#bmo-subtitle.heard{color:#DCEBD8;font-style:italic}' +
        'body.chat-open #bmo-subtitle{bottom:calc(25vh + 120px)}';
    document.head.appendChild(style);
    const subtitleEl = document.createElement('div');
    subtitleEl.id = 'bmo-subtitle';
    subtitleEl.setAttribute('aria-live', 'polite');
    document.body.appendChild(subtitleEl);
    let subtitleTimer = 0;

    function subtitle(text, options) {
        const clean = String(text || '').trim();
        if (!clean) return;
        const heard = Boolean(options && options.heard);
        subtitleEl.textContent = heard ? `«${clean}»` : clean;
        subtitleEl.classList.toggle('heard', heard);
        subtitleEl.classList.add('on');
        clearTimeout(subtitleTimer);
        const ms = Number(options && options.ms) || 0;
        subtitleTimer = setTimeout(() => subtitleEl.classList.remove('on'), heard ? 3000 : ms + 1500);
    }

    // ---- Painting --------------------------------------------------------------

    const attrCache = new WeakMap();
    function setAttr(node, name, value) {
        let cache = attrCache.get(node);
        if (!cache) { cache = {}; attrCache.set(node, cache); }
        if (cache[name] === value) return;
        cache[name] = value;
        if (value === null) node.removeAttribute(name);
        else node.setAttribute(name, value);
    }

    function shapeNode(pool, group, index, tag) {
        let node = pool[index];
        if (node && node.tagName === tag) return node;
        const fresh = document.createElementNS(NS, tag);
        if (node) group.replaceChild(fresh, node);
        else group.appendChild(fresh);
        pool[index] = fresh;
        return fresh;
    }

    function paint(scene) {
        setAttr(head, 'transform', `rotate(${scene.t} 640 400) translate(0 ${scene.b})`);
        setAttr(clip, 'd', scene.c);
        const used = { head: 0, screen: 0 };
        for (const shape of scene.s) {
            const which = shape.l === 's' ? 'screen' : 'head';
            const group = which === 'screen' ? screen : head;
            const node = shapeNode(pools[which], group, used[which]++, shape.d !== undefined ? 'path' : 'ellipse');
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
        for (const which of ['head', 'screen']) {
            pools[which].slice(used[which]).forEach((node) => setAttr(node, 'display', 'none'));
        }
    }

    // ---- The model (WebAssembly) ---------------------------------------------

    let wasm = null;
    const pending = [];   // calls made before the model loaded
    const decoder = new TextDecoder();
    let running = false;
    let timer = 0;

    function frame() {
        const now = performance.now();
        const length = wasm.bmo_frame(now);
        const scene = JSON.parse(decoder.decode(new Uint8Array(wasm.memory.buffer, wasm.bmo_out_ptr(), length)));
        paint(scene);
        if (scene.a) {
            requestAnimationFrame(frame);
        } else {
            running = false;
            // Sleep until the next blink or glance.
            timer = setTimeout(wake, Math.max(16, scene.w - performance.now()));
        }
    }

    function wake() {
        if (!wasm || running) return;
        running = true;
        clearTimeout(timer);
        // Paint right away (first frame, a state change); the next frames
        // follow the display's refresh while something moves.
        frame();
    }

    function call(fn) {
        if (wasm) { fn(); wake(); } else pending.push(fn);
    }

    async function load() {
        const url = '/bmo-face.wasm';
        const result = WebAssembly.instantiateStreaming
            ? await WebAssembly.instantiateStreaming(fetch(url), {})
            : await WebAssembly.instantiate(await (await fetch(url)).arrayBuffer(), {});
        wasm = result.instance.exports;
        wasm.bmo_init(performance.now(), Math.random() * 1e9 + 1);
        pending.splice(0).forEach((fn) => fn());
        wake();
    }

    // Copy a typed array into model memory; returns [pointer, bytes].
    function put(array) {
        const bytes = array.byteLength;
        const ptr = wasm.bmo_alloc(bytes);
        new Uint8Array(wasm.memory.buffer, ptr, bytes).set(new Uint8Array(array.buffer, array.byteOffset, bytes));
        return [ptr, bytes];
    }

    // ---- Public API ------------------------------------------------------------

    function setState(name) {
        const code = STATES[name] ?? STATES.idle;
        call(() => wasm.bmo_set_state(code, performance.now()));
    }

    // `options.offsetMs` replaces the default speaker latency, for audio
    // played by this browser (whose own output latency is known).
    function speak(timeline, options) {
        if (!timeline || !Array.isArray(timeline.visemes)) return;
        const offset = options && Number.isFinite(options.offsetMs) ? options.offsetMs : OFFSET_MS;
        if (timeline.text) subtitle(timeline.text, { ms: Number(timeline.duration_ms) || 0 });
        const started = performance.now();
        call(() => {
            const keys = timeline.visemes;
            const env = Uint8Array.from(Array.isArray(timeline.env) ? timeline.env : []);
            const times = Float64Array.from(keys.map((key) => Number(key[0]) || 0));
            const letters = Uint8Array.from(keys.map((key) => String(key[1] || 'X').charCodeAt(0)));
            const parts = [put(env), put(times), put(letters)];
            // A call made before the model loaded keeps its original start.
            wasm.bmo_speak(
                Number(timeline.duration_ms) || 0, Number(timeline.frame_ms) || 20,
                parts[0][0], env.length, parts[1][0], parts[2][0], keys.length,
                MOODS[timeline.mood] ?? 0, offset - (performance.now() - started), performance.now(),
            );
            parts.forEach(([ptr, bytes]) => wasm.bmo_free(ptr, bytes));
        });
    }

    function react(name) {
        const code = REACTIONS[name];
        if (code !== undefined) call(() => wasm.bmo_react(code, performance.now()));
    }

    // 0 left eye, 1 right eye, 2 mouth.
    function poke(where) {
        call(() => wasm.bmo_poke(where, performance.now()));
    }

    function setSleeping(on) {
        call(() => wasm.bmo_sleep(on ? 1 : 0));
    }

    // Plays every mouth shape in turn; handy from the browser console.
    function demo() {
        const order = ['A', 'E', 'I', 'O', 'U', 'M', 'F', 'L', 'S', 'K', 'C', 'X'];
        const visemes = order.map((v, i) => [i * 400, v]);
        speak({ duration_ms: order.length * 400, frame_ms: 20, env: [], visemes, mood: 'happy', text: 'A, E, I, O, U…' });
        setTimeout(() => setState('idle'), order.length * 400 + 200);
    }

    // ---- Touch ---------------------------------------------------------------

    let press = null;
    function toView(event) {
        const matrix = svg.getScreenCTM();
        if (!matrix) return null;
        const point = new DOMPoint(event.clientX, event.clientY).matrixTransform(matrix.inverse());
        return { x: point.x, y: point.y };
    }
    svg.addEventListener('pointerdown', (event) => {
        const at = toView(event);
        if (at) press = { ...at, t: performance.now() };
    });
    svg.addEventListener('pointerup', (event) => {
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
    });

    window.BmoFace = { setState, speak, subtitle, react, poke, setSleeping, demo };
    load().catch((error) => console.error('BMO face: could not load /bmo-face.wasm', error));
})();

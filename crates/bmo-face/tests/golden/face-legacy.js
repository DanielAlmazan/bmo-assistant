// BMO's animated face: a single inline SVG whose shapes are recomputed from
// a handful of numeric parameters on each animation frame.
//
// Why not image swaps: every <img src> change makes the browser fetch and
// decode a whole SVG, which is what made the old face lag. Here a frame is
// a few attribute updates (one mouth path, two eyes, two brows), and the
// loop stops by itself when nothing moves, so the Pi's CPU idles.
//
// Lip-sync: the server sends a `speak` event the instant the speaker starts
// playing. It carries viseme keyframes (mouth shapes from the Spanish text)
// and the loudness envelope of the real audio (one byte per 20 ms). The
// face replays them against its own clock, so there is no drift.
//
// Public API (window.BmoFace): setState(name), speak(timeline, {offsetMs}), demo().
// `?lipsync=<ms>` shifts the mouth to compensate speaker latency.
(function () {
    'use strict';

    const NS = 'http://www.w3.org/2000/svg';
    const CX = 640;
    const CY = 440;
    const EYES = [{ x: 333.5, y: 271 }, { x: 945.5, y: 271 }];
    const EYE_RX = 37.5;
    const EYE_RY = 43;
    const COLORS = { bg: '#C9E4C3', ink: '#000', mouth: '#396337', tongue: '#A2B36A', teeth: '#fff' };

    const query = new URLSearchParams(location.search);
    const parsedOffset = Number.parseFloat(query.get('lipsync') ?? '');
    // Output latency of pw-play + PipeWire; tune per installation.
    const OFFSET_MS = Number.isFinite(parsedOffset) ? parsedOffset : 60;
    // Lips move slightly before the sound they make.
    const ANTICIPATION_MS = 35;

    // Mouth shapes. w: half width, h: opening below the lip line, up: how
    // much the upper lip lifts, bow: how far the centre sits below the
    // corners (smile), round: 0 = pointed corners, 1 = rounded, teeth/low:
    // upper/lower teeth, tongue: visibility, tup: tongue raised, shift: x.
    const MOUTH = {
        X: { w: 116, h: 0, up: 0, bow: 36, round: 0.5, teeth: 0, low: 0, tongue: 0, tup: 0 },
        M: { w: 92, h: 0, up: 0, bow: 6, round: 0.5, teeth: 0, low: 0, tongue: 0, tup: 0 },
        F: { w: 98, h: 24, up: 0, bow: 8, round: 0.3, teeth: 1.4, low: 0, tongue: 0, tup: 0 },
        A: { w: 104, h: 124, up: 4, bow: 6, round: 0.85, teeth: 0.8, low: 0, tongue: 0.9, tup: 0 },
        E: { w: 118, h: 66, up: 2, bow: 12, round: 0.45, teeth: 1, low: 0, tongue: 0.6, tup: 0 },
        I: { w: 126, h: 34, up: 0, bow: 16, round: 0.25, teeth: 1, low: 0.7, tongue: 0, tup: 0 },
        O: { w: 62, h: 66, up: 44, bow: 0, round: 1, teeth: 0.25, low: 0, tongue: 0.5, tup: 0 },
        U: { w: 34, h: 30, up: 22, bow: 0, round: 1, teeth: 0, low: 0, tongue: 0.25, tup: 0 },
        L: { w: 96, h: 52, up: 2, bow: 10, round: 0.5, teeth: 0.7, low: 0, tongue: 1, tup: 1 },
        S: { w: 112, h: 20, up: 0, bow: 12, round: 0.2, teeth: 1, low: 1, tongue: 0, tup: 0 },
        K: { w: 92, h: 60, up: 2, bow: 8, round: 0.6, teeth: 0.5, low: 0, tongue: 0.7, tup: 0 },
        C: { w: 64, h: 38, up: 12, bow: 2, round: 0.85, teeth: 1, low: 0.8, tongue: 0, tup: 0 },
    };
    const MOUTH_KEYS = ['w', 'h', 'up', 'bow', 'round', 'teeth', 'low', 'tongue', 'tup', 'shift'];

    // Whole-face poses per state. Mouth entries override the resting mouth.
    // open: eye openness, size: eye scale, gx/gy: gaze, happy: ^^ eyes,
    // browL/browR: eyebrow lift (0 = hidden), tilt: head roll in degrees.
    const POSES = {
        idle: { open: 1, size: 1, happy: 0, browL: 0, browR: 0, tilt: 0, mouth: {} },
        listening: {
            open: 1.1, size: 1.08, happy: 0, browL: 1, browR: 1, tilt: -3,
            mouth: { w: 58, h: 20, up: 8, bow: 10, round: 0.9, teeth: 0.3, tongue: 0.3 },
        },
        thinking: {
            open: 0.92, size: 1, happy: 0, browL: 0.5, browR: 1.3, tilt: 4,
            mouth: { w: 44, h: 0, bow: -5, shift: 52 },
        },
        speaking: { open: 1, size: 1, happy: 0, browL: 0, browR: 0, tilt: 0, mouth: {} },
        offline: { open: 0.05, size: 1, happy: 0, browL: 0, browR: 0, tilt: 0, mouth: { w: 70, bow: 4 } },
    };
    const MOODS = {
        neutral: {},
        happy: { open: 0.8, size: 1.04, browL: 0.8, browR: 0.8 },
        curious: { browL: 0.5, browR: 1.2, tilt: -4 },
    };

    // ---- SVG construction ---------------------------------------------------

    function el(name, attrs, parent) {
        const node = document.createElementNS(NS, name);
        for (const [key, value] of Object.entries(attrs)) node.setAttribute(key, value);
        if (parent) parent.appendChild(node);
        return node;
    }

    function build(svg) {
        svg.setAttribute('viewBox', '0 0 1280 720');
        svg.setAttribute('preserveAspectRatio', 'xMidYMid meet');
        svg.replaceChildren();
        const defs = el('defs', {}, svg);
        const clip = el('clipPath', { id: 'bmo-mouth-clip' }, defs);
        const clipPath = el('path', {}, clip);
        el('rect', { width: 1280, height: 720, fill: COLORS.bg }, svg);

        const head = el('g', {}, svg);
        const eyes = EYES.map(() => el('ellipse', { fill: COLORS.ink }, head));
        const happyEyes = EYES.map(() => el('path', {
            fill: 'none', stroke: COLORS.ink, 'stroke-width': 15, 'stroke-linecap': 'round', opacity: 0,
        }, head));
        const brows = EYES.map(() => el('path', {
            fill: 'none', stroke: COLORS.ink, 'stroke-width': 13, 'stroke-linecap': 'round', opacity: 0,
        }, head));

        const mouthFill = el('path', { fill: COLORS.mouth }, head);
        const inner = el('g', { 'clip-path': 'url(#bmo-mouth-clip)' }, head);
        const tongue = el('ellipse', { fill: COLORS.tongue }, inner);
        const teethTop = el('path', { fill: COLORS.teeth }, inner);
        const teethLow = el('path', { fill: COLORS.teeth }, inner);
        const mouthLine = el('path', {
            fill: 'none', stroke: COLORS.ink, 'stroke-width': 13,
            'stroke-linecap': 'round', 'stroke-linejoin': 'round',
        }, head);

        const dots = el('g', { class: 'bmo-thought' }, svg);
        [[182, 168, 11], [130, 118, 15], [68, 70, 20]].forEach(([cx, cy, r], i) => {
            el('circle', { cx, cy, r, fill: COLORS.ink, style: `animation-delay:${i * 0.22}s` }, dots);
        });

        const style = el('style', {}, svg);
        style.textContent =
            '.bmo-thought{opacity:0;transition:opacity .25s}' +
            '.thinking .bmo-thought{opacity:1}' +
            '.bmo-thought circle{opacity:.15}' +
            '.thinking .bmo-thought circle{animation:bmo-dot 1.1s ease-in-out infinite}' +
            '@keyframes bmo-dot{0%,100%{opacity:.15}40%{opacity:.9}}' +
            '@media (prefers-reduced-motion:reduce){.thinking .bmo-thought circle{animation:none;opacity:.6}}';

        return { svg, head, eyes, happyEyes, brows, mouthFill, clipPath, tongue, teethTop, teethLow, mouthLine };
    }

    // ---- Animation state ---------------------------------------------------

    const svg = document.getElementById('face');
    if (!svg) return;
    const dom = build(svg);

    const target = { open: 1, size: 1, gx: 0, gy: 0, happy: 0, browL: 0, browR: 0, tilt: 0, bob: 0 };
    const current = { ...target };
    const mouthTarget = { ...MOUTH.X, shift: 0 };
    const mouth = { ...mouthTarget };

    let state = 'idle';
    let mood = 'neutral';
    let speech = null; // { t0, dur, frame, env, vis, idx }
    let blink = null; // { start, double }
    let nextBlinkAt = 0;
    let nextGazeAt = 0;
    let running = false;
    let lastFrame = 0;
    const attrCache = new WeakMap();

    function setAttr(node, name, value) {
        let cache = attrCache.get(node);
        if (!cache) { cache = {}; attrCache.set(node, cache); }
        if (cache[name] !== value) {
            cache[name] = value;
            node.setAttribute(name, value);
        }
    }

    const rand = (min, max) => min + Math.random() * (max - min);
    const f1 = (n) => (Math.round(n * 10) / 10).toString();

    function scheduleBlink(now) {
        const [min, max] = state === 'thinking' ? [3500, 7000] : [2200, 6000];
        nextBlinkAt = now + rand(min, max);
    }

    function scheduleGaze(now) {
        nextGazeAt = now + (state === 'thinking' ? rand(1400, 2600) : rand(2500, 7000));
    }

    function pickGaze() {
        if (state === 'thinking') {
            const left = target.gx > 0;
            target.gx = left ? rand(-24, -14) : rand(12, 22);
            target.gy = rand(-26, -18);
        } else if (state === 'listening' || state === 'speaking') {
            target.gx = rand(-5, 5);
            target.gy = rand(-4, 3);
        } else if (Math.random() < 0.3) {
            target.gx = 0;
            target.gy = 0;
        } else {
            target.gx = rand(-15, 15);
            target.gy = rand(-9, 8);
        }
    }

    function applyPose() {
        const pose = POSES[state] || POSES.idle;
        const moodPose = state === 'speaking' ? (MOODS[mood] || {}) : {};
        for (const key of ['open', 'size', 'happy', 'browL', 'browR', 'tilt']) {
            target[key] = key in moodPose ? moodPose[key] : pose[key];
        }
        Object.assign(mouthTarget, MOUTH.X, { shift: 0 }, pose.mouth);
        pickGaze();
    }

    // ---- Speech sampling -----------------------------------------------------

    function sampleSpeech(now) {
        if (!speech) return null;
        const at = now - speech.t0 + ANTICIPATION_MS;
        if (at < 0) return { viseme: 'X', env: 0 };
        if (at > speech.dur + 150) {
            speech = null;
            return null;
        }
        const vis = speech.vis;
        if (speech.idx >= vis.length || (vis[speech.idx] && vis[speech.idx][0] > at)) speech.idx = 0;
        while (speech.idx + 1 < vis.length && vis[speech.idx + 1][0] <= at) speech.idx++;
        const viseme = vis.length ? vis[speech.idx][1] : 'X';
        let env;
        if (speech.env.length) {
            const frame = Math.min(speech.env.length - 1, Math.floor((now - speech.t0) / speech.frame));
            env = frame >= 0 ? speech.env[frame] / 255 : 0;
        } else {
            env = viseme === 'X' ? 0 : 0.6 + 0.3 * Math.sin(at / 70);
        }
        return { viseme, env };
    }

    // Generic chatter when the state says Speaking but no timeline arrived
    // (e.g. an older server, or a path that does not send `speak`).
    const BABBLE = ['A', 'E', 'O', 'L', 'A', 'M', 'I', 'O', 'S', 'E'];
    function babble(now) {
        const viseme = BABBLE[Math.floor(now / 110) % BABBLE.length];
        return { viseme, env: 0.55 + 0.35 * Math.abs(Math.sin(now / 95)) };
    }

    function setMouthFromSpeech(sample) {
        const shape = MOUTH[sample.viseme] || MOUTH.X;
        const env = Math.max(0, Math.min(1, sample.env));
        const gain = sample.viseme === 'M' ? 0 : 0.28 + 0.9 * env;
        Object.assign(mouthTarget, shape, { shift: 0 });
        mouthTarget.h = shape.h * Math.min(1.15, gain);
        mouthTarget.w = shape.w * (0.93 + 0.1 * env);
        target.bob = -env * 5;
    }

    // ---- Geometry --------------------------------------------------------------

    function mouthPaths(m) {
        const cx = CX + m.shift;
        const x0 = cx - m.w;
        const x1 = cx + m.w;
        const y = CY;
        const k = 0.5 + 0.5 * m.round;
        const xa = cx - m.w * k;
        const xb = cx + m.w * k;
        // For a cubic with equal control heights, the midpoint height is
        // 0.25*end + 0.75*control; solve for the control height.
        const topMid = y + m.bow - m.up;
        const botMid = y + m.bow + Math.max(0, m.h);
        const ct = (topMid - 0.25 * y) / 0.75;
        const cb = (botMid - 0.25 * y) / 0.75;
        const outline =
            `M${f1(x0)} ${f1(y)}C${f1(xa)} ${f1(ct)} ${f1(xb)} ${f1(ct)} ${f1(x1)} ${f1(y)}` +
            `C${f1(xb)} ${f1(cb)} ${f1(xa)} ${f1(cb)} ${f1(x0)} ${f1(y)}Z`;

        const open = Math.max(0, m.h + m.up);
        const tt = m.teeth * Math.min(28, 5 + open * 0.28);
        const teethTop = tt > 0.5
            ? `M${f1(x0 - 4)} ${f1(y - 6)}C${f1(xa)} ${f1(ct - 6)} ${f1(xb)} ${f1(ct - 6)} ${f1(x1 + 4)} ${f1(y - 6)}` +
              `L${f1(x1 + 4)} ${f1(y + tt)}C${f1(xb)} ${f1(ct + tt)} ${f1(xa)} ${f1(ct + tt)} ${f1(x0 - 4)} ${f1(y + tt)}Z`
            : '';
        const tl = m.low * Math.min(22, 4 + open * 0.3);
        const teethLow = tl > 0.5
            ? `M${f1(x0 - 4)} ${f1(y + 6)}C${f1(xa)} ${f1(cb + 6)} ${f1(xb)} ${f1(cb + 6)} ${f1(x1 + 4)} ${f1(y + 6)}` +
              `L${f1(x1 + 4)} ${f1(y - tl)}C${f1(xb)} ${f1(cb - tl)} ${f1(xa)} ${f1(cb - tl)} ${f1(x0 - 4)} ${f1(y - tl)}Z`
            : '';
        const tongue = {
            cx: cx + m.w * 0.12,
            cy: botMid - m.h * (0.1 + 0.35 * m.tup),
            rx: m.w * 0.62,
            ry: Math.max(0, m.h * 0.42 * m.tongue),
        };
        return { outline, teethTop, teethLow, tongue, open };
    }

    // ---- Frame loop --------------------------------------------------------------

    function approach(obj, goal, keys, dt, tau) {
        const a = 1 - Math.exp(-dt / tau);
        let moving = false;
        for (const key of keys) {
            const delta = goal[key] - obj[key];
            if (Math.abs(delta) > 0.02) moving = true;
            obj[key] += delta * a;
        }
        return moving;
    }

    function blinkFactor(now) {
        if (!blink) return 1;
        const length = 150;
        const p = (now - blink.start) / length;
        if (p >= 1) {
            if (blink.double) {
                blink = { start: now + 90, double: false };
                return 1;
            }
            blink = null;
            return 1;
        }
        if (p < 0) return 1;
        // Close fast, open a bit slower.
        return p < 0.4 ? 1 - p / 0.4 : (p - 0.4) / 0.6;
    }

    function frame(now) {
        const dt = Math.min(0.1, Math.max(0.001, (now - (lastFrame || now)) / 1000));
        lastFrame = now;

        if (now >= nextBlinkAt && state !== 'offline') {
            blink = { start: now, double: Math.random() < 0.18 };
            scheduleBlink(now);
        }
        if (now >= nextGazeAt) {
            pickGaze();
            scheduleGaze(now);
        }

        const sample = sampleSpeech(now) || (state === 'speaking' ? babble(now) : null);
        if (sample) {
            setMouthFromSpeech(sample);
        } else {
            target.bob = 0;
            const pose = POSES[state] || POSES.idle;
            Object.assign(mouthTarget, MOUTH.X, { shift: 0 }, pose.mouth);
        }

        const talking = Boolean(sample);
        let moving = approach(mouth, mouthTarget, MOUTH_KEYS, dt, talking ? 0.032 : 0.09);
        moving = approach(current, target, ['gx', 'gy'], dt, 0.05) || moving;
        moving = approach(current, target, ['open', 'size', 'happy', 'browL', 'browR'], dt, 0.11) || moving;
        moving = approach(current, target, ['tilt', 'bob'], dt, talking ? 0.06 : 0.3) || moving;

        render(now);

        if (moving || talking || blink) {
            requestAnimationFrame(frame);
        } else {
            running = false;
            lastFrame = 0;
            // Sleep until the next blink or glance.
            const wait = Math.max(16, Math.min(nextBlinkAt, nextGazeAt) - performance.now());
            setTimeout(wake, wait);
        }
    }

    function render(now) {
        const b = blinkFactor(now);
        const c = current;
        setAttr(dom.head, 'transform', `rotate(${f1(c.tilt)} 640 400) translate(0 ${f1(c.bob)})`);

        EYES.forEach((base, i) => {
            const eye = dom.eyes[i];
            const ry = EYE_RY * c.size * Math.max(0.06, c.open * b);
            setAttr(eye, 'cx', f1(base.x + c.gx));
            setAttr(eye, 'cy', f1(base.y + c.gy + (1 - b) * 10));
            setAttr(eye, 'rx', f1(EYE_RX * c.size));
            setAttr(eye, 'ry', f1(Math.max(3.5, ry)));
            // Swap shapes instead of cross-fading: half-transparent black reads as grey.
            setAttr(eye, 'opacity', c.happy < 0.5 ? '1' : '0');

            const hx = base.x + c.gx;
            const hy = base.y + c.gy + 8;
            setAttr(dom.happyEyes[i], 'd', `M${f1(hx - 38)} ${f1(hy + 12)}Q${f1(hx)} ${f1(hy - 46)} ${f1(hx + 38)} ${f1(hy + 12)}`);
            setAttr(dom.happyEyes[i], 'opacity', c.happy < 0.5 ? '0' : '1');

            const lift = i === 0 ? c.browL : c.browR;
            const bx = base.x + c.gx * 0.4;
            const by = base.y - 78 - lift * 16 + c.gy * 0.3;
            const slant = (i === 0 ? -1 : 1) * (lift - 0.5) * 8;
            setAttr(dom.brows[i], 'd', `M${f1(bx - 42)} ${f1(by + 8 - slant)}Q${f1(bx)} ${f1(by - 14)} ${f1(bx + 42)} ${f1(by + 8 + slant)}`);
            setAttr(dom.brows[i], 'opacity', lift > 0.3 ? '1' : f1(Math.max(0, lift / 0.3)));
        });

        const p = mouthPaths(mouth);
        setAttr(dom.mouthLine, 'd', p.outline);
        setAttr(dom.mouthFill, 'd', p.outline);
        setAttr(dom.clipPath, 'd', p.outline);
        setAttr(dom.mouthFill, 'opacity', p.open > 1 ? '1' : '0');
        setAttr(dom.teethTop, 'd', p.teethTop);
        setAttr(dom.teethLow, 'd', p.teethLow);
        setAttr(dom.tongue, 'cx', f1(p.tongue.cx));
        setAttr(dom.tongue, 'cy', f1(p.tongue.cy));
        setAttr(dom.tongue, 'rx', f1(p.tongue.rx));
        setAttr(dom.tongue, 'ry', f1(p.tongue.ry));
    }

    function wake() {
        if (running) return;
        running = true;
        requestAnimationFrame(frame);
    }

    // ---- Public API --------------------------------------------------------------

    function setState(name) {
        const next = POSES[name] ? name : 'idle';
        if (next === state) return;
        state = next;
        if (state !== 'speaking') mood = 'neutral';
        dom.svg.classList.toggle('thinking', state === 'thinking');
        applyPose();
        const now = performance.now();
        scheduleGaze(now);
        // A quick blink on most state changes reads as "noticing".
        if (state === 'listening' || state === 'thinking') blink = { start: now, double: false };
        wake();
    }

    // `options.offsetMs` replaces the default speaker latency, for audio
    // played by this browser (whose own output latency is known).
    function speak(timeline, options) {
        if (!timeline || !Array.isArray(timeline.visemes)) return;
        const offset = options && Number.isFinite(options.offsetMs) ? options.offsetMs : OFFSET_MS;
        speech = {
            t0: performance.now() + offset,
            dur: Number(timeline.duration_ms) || 0,
            frame: Number(timeline.frame_ms) || 20,
            env: Array.isArray(timeline.env) ? Uint8Array.from(timeline.env) : new Uint8Array(0),
            vis: timeline.visemes,
            idx: 0,
        };
        mood = MOODS[timeline.mood] ? timeline.mood : 'neutral';
        state = '';
        setState('speaking');
    }

    // Plays every mouth shape in turn; handy from the browser console.
    function demo() {
        const order = ['A', 'E', 'I', 'O', 'U', 'M', 'F', 'L', 'S', 'K', 'C', 'X'];
        const visemes = order.map((v, i) => [i * 400, v]);
        speak({ duration_ms: order.length * 400, frame_ms: 20, env: [], visemes, mood: 'happy' });
        setTimeout(() => setState('idle'), order.length * 400 + 200);
    }

    window.BmoFace = { setState, speak, demo };
    applyPose();
    const now = performance.now();
    scheduleBlink(now);
    scheduleGaze(now);
    wake();
})();

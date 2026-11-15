const mouthTarget = {};
const result = { mouths: {}, poses: {}, speech: [], render: [] };
for (const [name, shape] of Object.entries(MOUTH)) {
    result.mouths[name] = mouthPaths({ ...shape, shift: 0 });
}
for (const [name, pose] of Object.entries(POSES)) {
    result.poses[name] = mouthPaths(Object.assign({}, MOUTH.X, { shift: 0 }, pose.mouth));
}
for (const viseme of ['A', 'M', 'O', 'S', 'X']) {
    for (const env of [0, 0.37, 1, 1.4]) {
        setMouthFromSpeech({ viseme, env });
        result.speech.push({ viseme, env, bob: target.bob, paths: mouthPaths(mouthTarget) });
    }
}
// Eye, happy-eye and brow geometry from render(), for a few expressions.
const exprs = [
    { open: 1, size: 1, gx: 0, gy: 0, happy: 0, browL: 0, browR: 0, tilt: 0, bob: 0, b: 1 },
    { open: 1.1, size: 1.08, gx: -4.3, gy: 2.6, happy: 0, browL: 1, browR: 1, tilt: -3, bob: 0, b: 0.35 },
    { open: 0.8, size: 1.04, gx: 12.2, gy: -7.9, happy: 0.7, browL: 0.8, browR: 0.2, tilt: 1.5, bob: -3.3, b: 1 },
    { open: 0.05, size: 1, gx: 0, gy: 0, happy: 0, browL: 0.15, browR: 1.3, tilt: 4, bob: 0, b: 0 },
];
for (const c of exprs) {
    const b = c.b;
    const eyes = EYES.map((base, i) => {
        const ry = EYE_RY * c.size * Math.max(0.06, c.open * b);
        const hx = base.x + c.gx;
        const hy = base.y + c.gy + 8;
        const lift = i === 0 ? c.browL : c.browR;
        const bx = base.x + c.gx * 0.4;
        const by = base.y - 78 - lift * 16 + c.gy * 0.3;
        const slant = (i === 0 ? -1 : 1) * (lift - 0.5) * 8;
        return {
            cx: f1(base.x + c.gx), cy: f1(base.y + c.gy + (1 - b) * 10),
            rx: f1(EYE_RX * c.size), ry: f1(Math.max(3.5, ry)),
            eyeOpacity: c.happy < 0.5 ? '1' : '0',
            happy: `M${f1(hx - 38)} ${f1(hy + 12)}Q${f1(hx)} ${f1(hy - 46)} ${f1(hx + 38)} ${f1(hy + 12)}`,
            brow: `M${f1(bx - 42)} ${f1(by + 8 - slant)}Q${f1(bx)} ${f1(by - 14)} ${f1(bx + 42)} ${f1(by + 8 + slant)}`,
            browOpacity: lift > 0.3 ? '1' : f1(Math.max(0, lift / 0.3)),
        };
    });
    result.render.push({ expr: c, head: `rotate(${f1(c.tilt)} 640 400) translate(0 ${f1(c.bob)})`, eyes });
}
return result;

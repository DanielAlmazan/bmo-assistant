// Extracts the pure geometry from web/face.js and prints reference values
// for the Rust port's parity tests. Usage: node golden.js <face.js>
'use strict';
const fs = require('fs');
const src = fs.readFileSync(process.argv[2], 'utf8');

function slice(from, to) {
    const a = src.indexOf(from);
    const b = src.indexOf(to, a);
    if (a < 0 || b < 0) throw new Error(`not found: ${from}`);
    return src.slice(a, b + to.length);
}

const code = [
    slice('const CX', 'const EYE_RY = 43;'),
    slice('const MOUTH = {', '};'),
    slice('const POSES = {', '    };\n    const MOODS'),
    'const f1 = (n) => (Math.round(n * 10) / 10).toString();',
    slice('function setMouthFromSpeech', '\n    }'),
    slice('function mouthPaths', '\n    }'),
].join('\n').replace('const MOODS', '');

const body = fs.readFileSync(require('path').join(__dirname, 'golden_body.js'), 'utf8');
const out = new Function('target', code + '\n' + body)({ bob: 0 });

process.stdout.write(JSON.stringify(out, null, 1) + '\n');

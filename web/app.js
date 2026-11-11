const WS_URL = `${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/ws`;
const TOTAL_FRAMES = 30;

const STATE_MAP = {
    'Idle': 'idle', 'Listening': 'listening',
    'Thinking': 'thinking', 'Speaking': 'speaking',
};
const STATUS_TEXT = {
    'Idle': 'Esperando...', 'Listening': 'Te escucho...',
    'Thinking': 'Pensando...', 'Speaking': 'Respondiendo...',
};

// Frame ranges for each state (can be tuned)
const FRAMES = {
    idle: [1, 3, 30, 27],       // neutral faces
    listening: [4, 8, 10, 25],  // attentive
    thinking: [14, 16, 18, 22], // processing
    speaking: [5, 6, 7, 9, 11, 12, 13, 15, 17, 19, 20, 21, 23, 24, 26, 2, 28, 29], // animated mouth
};

const face = document.getElementById('face');
const status = document.getElementById('status');
const chatLog = document.getElementById('chat-log');
const chatInput = document.getElementById('chat-input');
const chatSend = document.getElementById('chat-send');

let ws = null;
let currentState = 'idle';
let animFrame = 0;
let animTimer = null;

function pad(n) { return String(n).padStart(2, '0'); }

function nextFrame() {
    const frames = FRAMES[currentState] || FRAMES.idle;
    const idx = frames[animFrame % frames.length];
    face.src = `faces/Rosto-${pad(idx)}.svg`;
    animFrame++;
}

function startAnim(state) {
    currentState = state;
    animFrame = 0;
    if (animTimer) clearInterval(animTimer);

    const fps = state === 'speaking' ? 120 : state === 'thinking' ? 500 : 800;
    animTimer = setInterval(nextFrame, fps);
    nextFrame();
}

function connect() {
    ws = new WebSocket(WS_URL);

    ws.onopen = () => {
        status.textContent = 'Conectado';
        startAnim('idle');
    };

    ws.onmessage = (event) => {
        const data = JSON.parse(event.data);
        if (data.type === 'state') {
            const css = STATE_MAP[data.state] || 'idle';
            status.textContent = STATUS_TEXT[data.state] || data.state;
            if (css !== currentState) startAnim(css);
        } else if (data.type === 'chat') {
            addLog('bmo', data.message);
        }
    };

    ws.onclose = () => {
        status.textContent = 'Reconectando...';
        if (animTimer) clearInterval(animTimer);
        face.src = 'faces/Rosto-01.svg';
        setTimeout(connect, 3000);
    };
}

function addLog(who, text) {
    const div = document.createElement('div');
    div.className = who;
    div.textContent = text;
    chatLog.appendChild(div);
    chatLog.scrollTop = chatLog.scrollHeight;
}

function sendChat() {
    const text = chatInput.value.trim();
    if (!text || !ws || ws.readyState !== WebSocket.OPEN) return;
    addLog('user', text);
    ws.send(JSON.stringify({ action: 'chat', message: text }));
    chatInput.value = '';
}

chatSend.onclick = sendChat;
chatInput.onkeydown = (e) => { if (e.key === 'Enter') sendChat(); };

connect();

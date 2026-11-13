// Shared navigation for every BMO page. Include with:
//   <script src="/nav.js" defer></script>
// Pages served by the Rust server (/live, /review, /comandos, /ajustes) and the static
// face page (/) all load this file, so navigation changes need no rebuild.
// `data-variant="floating"` renders round buttons over the content (used on
// the face page); otherwise a slim bar is fixed to the top of the page.
// Floating buttons auto-hide: mouse movement or a single tap shows them,
// and they fade out after AUTOHIDE_MS of inactivity or on another tap. A
// double tap is left to the page (the face page uses it to open the chat).
(() => {
  const script = document.currentScript;
  const floating = script && script.dataset.variant === 'floating';
  const AUTOHIDE_MS = 5000;
  // A single tap waits this long so the second tap of a double tap can
  // cancel it; otherwise every double tap would also flash the buttons.
  const TAP_DELAY_MS = 300;
  const icon = (paths) =>
    `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${paths}</svg>`;
  const ITEMS = [
    { href: '/#chat', match: ['/'], label: 'Chat', chat: true,
      svg: icon('<path d="M21 11.5a8.4 8.4 0 0 1-9 8.4 9 9 0 0 1-3.9-.9L3 20l1.1-4.4A8.4 8.4 0 0 1 3 11.5 8.5 8.5 0 0 1 12 3a8.5 8.5 0 0 1 9 8.5z"/>') },
    { href: '/live', match: ['/live', '/camera'], label: 'Directo',
      svg: icon('<rect x="2" y="6" width="14" height="12" rx="2"/><path d="m16 10 6-3v10l-6-3"/>') },
    { href: '/review', match: ['/review'], label: 'Grabaciones',
      svg: icon('<rect x="3" y="3" width="18" height="18" rx="2"/><path d="M7 3v18M17 3v18M3 8h4M3 16h4M17 8h4M17 16h4"/>') },
    { href: '/comandos', match: ['/comandos'], label: 'Órdenes',
      svg: icon('<path d="M4 6h16M4 12h10M4 18h6"/><path d="m16 15 3 3-3 3"/>') },
    { href: '/ajustes', match: ['/ajustes'], label: 'Ajustes',
      svg: icon('<circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06A1.65 1.65 0 0 0 4.68 15a1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06A1.65 1.65 0 0 0 9 4.68a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06A1.65 1.65 0 0 0 19.4 9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z"/>') },
  ];

  const style = document.createElement('style');
  style.textContent = `
    .bmo-nav{position:fixed;z-index:50;display:flex;gap:4px;font:14px/1.2 system-ui,sans-serif}
    .bmo-nav a{display:flex;align-items:center;gap:6px;color:#e8f4ef;text-decoration:none;border-radius:999px;transition:background .15s,opacity .15s}
    .bmo-nav svg{width:22px;height:22px;flex:none}
    .bmo-nav a:focus-visible{outline:2px solid #8de4c8;outline-offset:2px}
    .bmo-nav--bar{top:0;left:0;right:0;justify-content:center;padding:max(6px,env(safe-area-inset-top)) 8px 6px;background:rgba(10,16,15,.92);border-bottom:1px solid #1f3a33;backdrop-filter:blur(6px)}
    .bmo-nav--bar a{padding:8px 12px}
    .bmo-nav--bar a:hover{background:#17352e}
    .bmo-nav--bar a[aria-current="page"]{background:#168b68;color:#fff}
    body.bmo-has-navbar{padding-top:calc(52px + env(safe-area-inset-top))!important}
    .bmo-nav--floating{top:max(12px,env(safe-area-inset-top));right:max(12px,env(safe-area-inset-right));gap:8px;transition:opacity .4s}
    .bmo-nav--floating.bmo-nav--hidden{opacity:0;pointer-events:none}
    .bmo-nav--floating a{justify-content:center;width:44px;height:44px;background:rgba(0,0,0,.35);opacity:.5}
    .bmo-nav--floating a:hover,.bmo-nav--floating a:focus-visible,.bmo-nav--floating a[aria-pressed="true"]{opacity:1}
    .bmo-nav--floating .bmo-nav-label{position:absolute;width:1px;height:1px;overflow:hidden;clip:rect(0 0 0 0)}
    @media (max-width:420px){.bmo-nav--bar .bmo-nav-label{display:none}.bmo-nav--bar a{padding:9px 16px}}
  `;
  document.head.appendChild(style);

  const nav = document.createElement('nav');
  nav.className = `bmo-nav ${floating ? 'bmo-nav--floating' : 'bmo-nav--bar'}`;
  nav.setAttribute('aria-label', 'Secciones de BMO');
  const path = location.pathname.replace(/\/+$/, '') || '/';
  for (const item of ITEMS) {
    const link = document.createElement('a');
    link.href = item.href;
    link.title = item.label;
    link.innerHTML = `${item.svg}<span class="bmo-nav-label">${item.label}</span>`;
    if (item.match.includes(path)) link.setAttribute('aria-current', 'page');
    if (item.chat && typeof window.bmoToggleChat === 'function') {
      // On the face page the chat is an overlay: toggle it instead of navigating.
      link.setAttribute('aria-pressed', String(document.body.classList.contains('chat-open')));
      link.addEventListener('click', (event) => {
        event.preventDefault();
        link.setAttribute('aria-pressed', String(window.bmoToggleChat()));
      });
    }
    nav.appendChild(link);
  }
  document.body.prepend(nav);
  if (!floating) {
    document.body.classList.add('bmo-has-navbar');
    return;
  }

  let hideTimer = null;
  let tapTimer = null;
  const isHidden = () => nav.classList.contains('bmo-nav--hidden');
  const scheduleHide = () => {
    clearTimeout(hideTimer);
    hideTimer = setTimeout(() => {
      // Keep the buttons while they are being used.
      if (nav.matches(':hover') || nav.contains(document.activeElement)) {
        scheduleHide();
      } else {
        hide();
      }
    }, AUTOHIDE_MS);
  };
  const show = () => {
    nav.classList.remove('bmo-nav--hidden');
    scheduleHide();
  };
  const hide = () => {
    clearTimeout(hideTimer);
    nav.classList.add('bmo-nav--hidden');
  };
  // Clicks on the nav itself or on interactive page content (the chat
  // box, links, inputs) must not toggle the buttons.
  const isInteractive = (target) =>
    nav.contains(target) || target.closest('#chat-ui, a, button, input, textarea, select, label');

  // Real mouse movement only: touch screens also emit emulated mouse
  // events on tap, which would fight with the tap toggle below.
  document.addEventListener('pointermove', (event) => {
    if (event.pointerType === 'mouse') show();
  });
  document.addEventListener('click', (event) => {
    if (isInteractive(event.target)) return;
    clearTimeout(tapTimer);
    tapTimer = setTimeout(() => (isHidden() ? show() : hide()), TAP_DELAY_MS);
  });
  document.addEventListener('dblclick', () => clearTimeout(tapTimer));
  nav.addEventListener('focusin', show);
  document.addEventListener('keydown', (event) => {
    if (event.key === 'Tab') show();
  });
  show();
})();

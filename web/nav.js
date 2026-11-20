// Shared navigation for every BMO page: a side drawer that slides in from
// the left. Include with:
//   <script src="/nav.js" defer></script>
// Every page is a static file under web/, so navigation changes need no
// rebuild.
//
// Default variant: a slim top bar with the menu button (a burger icon)
// and the page title. BMO's face is the icon of the "Chat" entry and the
// drawer's logo. `data-variant="floating"` (the face page) shows only
// a round menu button over the content, which auto-hides: mouse movement
// or a single tap shows it, and it fades out after AUTOHIDE_MS of
// inactivity or on another tap. A double tap is left to the page (the
// face page uses it to open the chat).
//
// On the face page the "Chat" entry toggles the chat overlay through
// window.bmoToggleChat() instead of navigating.
(() => {
  const script = document.currentScript;
  const floating = script && script.dataset.variant === 'floating';
  const AUTOHIDE_MS = 5000;
  // A single tap waits this long so the second tap of a double tap can
  // cancel it; otherwise every double tap would also flash the button.
  const TAP_DELAY_MS = 300;
  const icon = (paths) =>
    `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${paths}</svg>`;
  // Each entry carries one of BMO's button colours.
  const ITEMS = [
    { href: '/#chat', match: ['/'], label: 'Chat', hint: 'Habla con BMO', chat: true, color: 'var(--bmo-green,#7ccf72)', face: true },
    { href: '/live', match: ['/live', '/camera'], label: 'Directo', hint: 'Cámara en vivo', color: 'var(--bmo-red,#e8645a)',
      svg: icon('<rect x="2" y="6" width="14" height="12" rx="2"/><path d="m16 10 6-3v10l-6-3"/>') },
    { href: '/review', match: ['/review'], label: 'Grabaciones', hint: 'Vídeos y gatos', color: 'var(--bmo-yellow,#f2c94c)',
      svg: icon('<rect x="3" y="3" width="18" height="18" rx="2"/><path d="M7 3v18M17 3v18M3 8h4M3 16h4M17 8h4M17 16h4"/>') },
    { href: '/rutinas', match: ['/rutinas', '/comandos'], label: 'Rutinas', hint: 'Voz, horas y automatismos', color: 'var(--bmo-blue,#5aa6e0)',
      svg: icon('<path d="M4 6h16M4 12h10M4 18h6"/><path d="m16 15 3 3-3 3"/>') },
    { href: '/dispositivos', match: ['/dispositivos'], label: 'Dispositivos', hint: 'Estancias, tipos y alias', color: 'var(--bmo-green,#7ccf72)',
      svg: icon('<path d="M9 18h6M10 22h4"/><path d="M12 2a7 7 0 0 0-4 12.7c.6.5 1 1.3 1 2.1V18h6v-1.2c0-.8.4-1.6 1-2.1A7 7 0 0 0 12 2z"/>') },
    { href: '/camaras', match: ['/camaras'], label: 'Cámaras', hint: 'Gatos y avisos por cámara', color: 'var(--bmo-yellow,#f2c94c)',
      svg: icon('<path d="M3 8a2 2 0 0 1 2-2h2l2-2h6l2 2h2a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/><circle cx="12" cy="13" r="4"/>') },
    { href: '/ajustes', match: ['/ajustes'], label: 'Ajustes', hint: 'Voz y pantalla', color: 'var(--bmo-teal,#5fc4ae)',
      svg: icon('<circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06A1.65 1.65 0 0 0 4.68 15a1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06A1.65 1.65 0 0 0 9 4.68a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06A1.65 1.65 0 0 0 19.4 9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z"/>') },
  ];
  // The menu button: three lines.
  const BURGER = icon('<path d="M4 7h16M4 12h16M4 17h16"/>');
  // BMO's face (chat entry and drawer logo): screen, two eyes, a smile.
  const BMO_ICON = `<svg viewBox="0 0 28 24" aria-hidden="true"><rect x="1.5" y="1.5" width="25" height="21" rx="5" fill="var(--bmo-screen,#c9e4c3)" stroke="var(--bmo-teal-strong,#2f9c86)" stroke-width="2.4"/><circle cx="9.5" cy="10" r="1.7" fill="#17302a"/><circle cx="18.5" cy="10" r="1.7" fill="#17302a"/><path d="M10 15c2.3 2 5.7 2 8 0" fill="none" stroke="#17302a" stroke-width="1.7" stroke-linecap="round"/></svg>`;

  const style = document.createElement('style');
  style.textContent = `
    .bmo-nav,.bmo-drawer{font:15px/1.3 var(--bmo-font,system-ui,sans-serif)}
    .bmo-nav{position:fixed;z-index:60;display:flex;align-items:center;gap:10px}
    .bmo-nav--bar{top:0;left:0;right:0;padding:max(6px,env(safe-area-inset-top)) 12px 6px;background:color-mix(in srgb,var(--bmo-bg,#0e1a19) 90%,transparent);border-bottom:1px solid var(--bmo-line,#2b4c47);backdrop-filter:blur(8px)}
    .bmo-nav-title{font-weight:650;color:var(--bmo-text,#e6f3ef);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
    .bmo-menu-button{display:flex;align-items:center;justify-content:center;gap:8px;height:44px;min-width:44px;padding:0 10px;border-radius:14px;border:0;background:transparent;color:var(--bmo-text,#e6f3ef);cursor:pointer}
    .bmo-menu-button svg{width:30px;height:26px;transition:transform .25s}
    .bmo-menu-button:hover svg{transform:rotate(-6deg) scale(1.05)}
    .bmo-menu-button:focus-visible{outline:2px solid var(--bmo-teal,#5fc4ae);outline-offset:2px}
    body.bmo-has-navbar{padding-top:calc(57px + env(safe-area-inset-top))!important}
    .bmo-nav--floating{top:max(12px,env(safe-area-inset-top));left:max(12px,env(safe-area-inset-left));transition:opacity .4s}
    .bmo-nav--floating .bmo-menu-button{background:rgba(0,0,0,.3);border-radius:16px;opacity:.6}
    .bmo-nav--floating .bmo-menu-button:hover,.bmo-nav--floating .bmo-menu-button:focus-visible{opacity:1}
    .bmo-nav--floating.bmo-nav--hidden{opacity:0;pointer-events:none}
    .bmo-backdrop{position:fixed;inset:0;z-index:70;background:rgba(4,10,9,.5);opacity:0;pointer-events:none;transition:opacity .25s}
    .bmo-drawer{position:fixed;z-index:80;top:0;bottom:0;left:0;width:min(300px,84vw);display:flex;flex-direction:column;gap:4px;padding:max(14px,env(safe-area-inset-top)) 12px 16px max(12px,env(safe-area-inset-left));background:var(--bmo-surface,#142725);color:var(--bmo-text,#e6f3ef);border-right:4px solid var(--bmo-teal-strong,#2f9c86);border-radius:0 22px 22px 0;box-shadow:8px 0 30px rgba(0,0,0,.35);transform:translateX(-105%);visibility:hidden;transition:transform .28s cubic-bezier(.2,.8,.2,1),visibility 0s linear .28s;overflow-y:auto}
    .bmo-open .bmo-drawer{transform:none;visibility:visible;transition:transform .28s cubic-bezier(.2,.8,.2,1)}
    .bmo-open .bmo-backdrop{opacity:1;pointer-events:auto}
    .bmo-drawer-head{display:flex;align-items:center;gap:10px;padding:6px 6px 14px}
    .bmo-drawer-head svg{width:40px;height:34px}
    .bmo-drawer-head strong{font-size:1.25rem;letter-spacing:.02em}
    .bmo-drawer-head span{display:block;color:var(--bmo-muted,#9fc0b7);font-size:.82rem}
    .bmo-drawer a{display:flex;align-items:center;gap:12px;padding:10px 12px;border-radius:14px;color:inherit;text-decoration:none;opacity:0;transform:translateX(-12px);transition:background .15s,opacity .25s,transform .25s}
    .bmo-open .bmo-drawer a{opacity:1;transform:none}
    .bmo-drawer a:hover{background:var(--bmo-surface-2,#1b3431)}
    .bmo-drawer a[aria-current="page"]{background:var(--bmo-surface-2,#1b3431);box-shadow:inset 4px 0 0 var(--item-color)}
    .bmo-drawer a:focus-visible{outline:2px solid var(--bmo-teal,#5fc4ae);outline-offset:-2px}
    .bmo-drawer .bmo-item-icon{display:grid;place-items:center;width:38px;height:38px;flex:none;border-radius:12px;background:color-mix(in srgb,var(--item-color) 22%,transparent);color:var(--item-color)}
    .bmo-drawer .bmo-item-icon svg{width:21px;height:21px}
    .bmo-drawer .bmo-item-face svg{width:28px;height:24px}
    .bmo-menu-button svg{stroke-width:2.4}
    .bmo-drawer small{display:block;color:var(--bmo-muted,#9fc0b7);font-size:.8rem}
    @media (prefers-reduced-motion:reduce){.bmo-drawer,.bmo-backdrop,.bmo-drawer a,.bmo-menu-button svg{transition:none}}
  `;
  document.head.appendChild(style);

  const path = location.pathname.replace(/\/+$/, '') || '/';
  const current = ITEMS.find((item) => item.match.includes(path));

  // Menu button (bar or floating).
  const nav = document.createElement('nav');
  nav.className = `bmo-nav ${floating ? 'bmo-nav--floating' : 'bmo-nav--bar'}`;
  nav.setAttribute('aria-label', 'BMO');
  const button = document.createElement('button');
  button.type = 'button';
  button.className = 'bmo-menu-button';
  button.setAttribute('aria-controls', 'bmo-drawer');
  button.setAttribute('aria-expanded', 'false');
  button.setAttribute('aria-label', 'Abrir el menú');
  button.innerHTML = BURGER;
  nav.appendChild(button);
  if (!floating) {
    const title = document.createElement('span');
    title.className = 'bmo-nav-title';
    title.textContent = current ? current.label : document.title.replace(/^BMO\s*·\s*/, '');
    nav.appendChild(title);
  }

  // Drawer.
  const backdrop = document.createElement('div');
  backdrop.className = 'bmo-backdrop';
  const drawer = document.createElement('nav');
  drawer.id = 'bmo-drawer';
  drawer.className = 'bmo-drawer';
  drawer.setAttribute('aria-label', 'Secciones de BMO');
  drawer.inert = true;
  drawer.innerHTML = `<div class="bmo-drawer-head">${BMO_ICON}<div><strong>BMO</strong><span>¿A qué jugamos hoy?</span></div></div>`;
  ITEMS.forEach((item, index) => {
    const link = document.createElement('a');
    link.href = item.href;
    link.style.setProperty('--item-color', item.color);
    // Entries slide in one after another.
    link.style.transitionDelay = `${60 + index * 35}ms`;
    const itemIcon = item.face ? BMO_ICON : item.svg;
    link.innerHTML = `<span class="bmo-item-icon${item.face ? ' bmo-item-face' : ''}">${itemIcon}</span><span>${item.label}<small>${item.hint}</small></span>`;
    if (item === current) link.setAttribute('aria-current', 'page');
    if (item.chat && typeof window.bmoToggleChat === 'function') {
      // On the face page the chat is an overlay: toggle it instead of navigating.
      link.addEventListener('click', (event) => {
        event.preventDefault();
        close();
        window.bmoToggleChat();
      });
    }
    drawer.appendChild(link);
  });

  const root = document.documentElement;
  const isOpen = () => root.classList.contains('bmo-open');
  function open() {
    root.classList.add('bmo-open');
    drawer.inert = false;
    button.setAttribute('aria-expanded', 'true');
    button.setAttribute('aria-label', 'Cerrar el menú');
    const target = drawer.querySelector('a[aria-current="page"]') || drawer.querySelector('a');
    if (target) target.focus({ preventScroll: true });
  }
  function close() {
    if (!isOpen()) return;
    root.classList.remove('bmo-open');
    drawer.inert = true;
    button.setAttribute('aria-expanded', 'false');
    button.setAttribute('aria-label', 'Abrir el menú');
    if (drawer.contains(document.activeElement)) button.focus({ preventScroll: true });
  }
  button.addEventListener('click', () => (isOpen() ? close() : open()));
  backdrop.addEventListener('click', close);
  document.addEventListener('keydown', (event) => {
    if (event.key === 'Escape') close();
  });
  // Swipe left on the drawer closes it.
  let touchX = null;
  drawer.addEventListener('touchstart', (event) => { touchX = event.touches[0].clientX; }, { passive: true });
  drawer.addEventListener('touchend', (event) => {
    if (touchX !== null && touchX - event.changedTouches[0].clientX > 60) close();
    touchX = null;
  });

  document.body.prepend(nav);
  document.body.append(backdrop, drawer);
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
      // Keep the button while it is being used or the drawer is open.
      if (isOpen() || nav.matches(':hover') || nav.contains(document.activeElement)) {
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
  // box, links, inputs) must not toggle the button.
  const isInteractive = (target) =>
    nav.contains(target) || drawer.contains(target) || backdrop.contains(target) ||
    target.closest('#chat-ui, a, button, input, textarea, select, label');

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

// Shared navigation for every BMO page. Include with:
//   <script src="/nav.js" defer></script>
// Every page is a static file under web/, so navigation changes need no
// rebuild.
//
// Five sections, as in the «BMO Hogar» design: BMO (face and chat), Casa
// (devices), Rutinas, Cámaras and Ajustes. On a phone they are a bottom
// tab bar; from 900 px wide, a rail on the left. The active tab carries a
// pill in the container colour. Cámaras groups three pages (live view,
// recordings, per-camera alerts); on those pages a segmented control on
// top switches between them.
//
// `data-variant="face"` (the BMO page) only changes how the body is
// padded: that page lays itself out around the bar.
(() => {
  const script = document.currentScript;
  const facePage = script && script.dataset.variant === 'face';
  const icon = (paths) =>
    `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${paths}</svg>`;
  const TABS = [
    { href: '/', match: ['/'], label: 'BMO',
      svg: icon('<path d="M5 4h14a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2zM9 10v.5M15 10v.5M9.5 14.5a3.5 3.5 0 0 0 5 0"/>') },
    { href: '/dispositivos', match: ['/dispositivos', '/casa'], label: 'Casa',
      svg: icon('<path d="M3 11l9-7 9 7M5 10v10h14V10"/>') },
    { href: '/rutinas', match: ['/rutinas', '/comandos'], label: 'Rutinas',
      svg: icon('<path d="M12 3l1.8 4.7 4.7 1.8-4.7 1.8L12 16l-1.8-4.7-4.7-1.8 4.7-1.8z"/>') },
    { href: '/live', match: ['/live', '/camera', '/review', '/camaras', '/directo-yi'], label: 'Cámaras',
      svg: icon('<path d="M3 8a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2zM16 10l5-3v10l-5-3"/>') },
    { href: '/ajustes', match: ['/ajustes'], label: 'Ajustes',
      svg: icon('<path d="M4 6h9M17 6h3M4 12h3M11 12h9M4 18h11M19 18h1M15 4v4M7 10v4M17 16v4"/>') },
  ];
  // Pages inside Cámaras.
  const CAMERA_PAGES = [
    { href: '/live', match: ['/live', '/camera', '/directo-yi'], label: 'Directo' },
    { href: '/review', match: ['/review'], label: 'Grabaciones' },
    { href: '/camaras', match: ['/camaras'], label: 'Avisos' },
  ];

  const style = document.createElement('style');
  style.textContent = `
    .bmo-tabs{position:fixed;z-index:60;display:grid;background:var(--bmo-surface,#fff);font:500 12px/1.2 var(--bmo-font,system-ui,sans-serif)}
    .bmo-tabs a{display:flex;flex-direction:column;align-items:center;justify-content:center;gap:4px;min-height:56px;color:var(--bmo-muted,#4c6862);text-decoration:none;-webkit-tap-highlight-color:transparent}
    .bmo-tabs a .pill{display:flex;align-items:center;justify-content:center;width:56px;height:30px;border-radius:15px;transition:background .2s}
    .bmo-tabs a svg{width:22px;height:22px}
    .bmo-tabs a:hover .pill{background:var(--bmo-surface-2,#e7f1ed)}
    .bmo-tabs a[aria-current="page"]{color:var(--bmo-text,#10241f);font-weight:600}
    .bmo-tabs a[aria-current="page"] .pill{background:var(--bmo-container,#cfefe5);color:var(--bmo-on-container,#0a3a30)}
    .bmo-tabs a:focus-visible{outline:none}
    .bmo-tabs a:focus-visible .pill{outline:2px solid var(--bmo-primary,#1e7a68);outline-offset:2px}
    @media (max-width:899px){
      .bmo-tabs{left:0;right:0;bottom:0;grid-template-columns:repeat(5,minmax(0,1fr));padding:6px max(4px,env(safe-area-inset-right)) max(8px,env(safe-area-inset-bottom)) max(4px,env(safe-area-inset-left));border-top:1px solid var(--bmo-line,#d2e3dc)}
      body.bmo-has-tabs{padding-bottom:calc(var(--bmo-tabbar-h,72px) + env(safe-area-inset-bottom))}
    }
    @media (min-width:900px){
      .bmo-tabs{top:0;bottom:0;left:0;width:88px;grid-auto-rows:min-content;align-content:start;gap:8px;padding:20px 0;border-right:1px solid var(--bmo-line,#d2e3dc)}
      body.bmo-has-tabs{padding-left:88px}
    }
    .bmo-tabs .logo{display:none}
    @media (min-width:900px){.bmo-tabs .logo{display:flex;justify-content:center;margin-bottom:12px}}
    .bmo-subnav{width:min(100% - 32px,1080px);margin:16px auto 0}
    .bmo-subnav .segmented a{display:flex;align-items:center;justify-content:center;min-height:40px;border-radius:10px;color:var(--bmo-muted,#4c6862);text-decoration:none;font-weight:500}
    .bmo-subnav .segmented a[aria-current="page"]{background:var(--bmo-surface,#fff);color:var(--bmo-text,#10241f);font-weight:600;box-shadow:var(--bmo-shadow-sm)}
    @media (prefers-reduced-motion:reduce){.bmo-tabs a .pill{transition:none}}
  `;
  document.head.appendChild(style);

  const path = location.pathname.replace(/\/+$/, '') || '/';
  const current = TABS.find((tab) => tab.match.includes(path));

  const nav = document.createElement('nav');
  nav.className = 'bmo-tabs';
  nav.setAttribute('aria-label', 'Secciones de BMO');
  // BMO's face as the rail's logo (wide screens only).
  nav.innerHTML = `<a class="logo" href="/" aria-label="BMO" tabindex="-1"><svg width="44" height="40" viewBox="0 0 28 24" aria-hidden="true"><rect x="1" y="1" width="26" height="22" rx="6" fill="var(--bmo-body,#5fc4ae)"/><rect x="4" y="4" width="20" height="14" rx="3" fill="#d3ebcb"/><circle cx="10" cy="10" r="1.4" fill="#16352b"/><circle cx="18" cy="10" r="1.4" fill="#16352b"/><path d="M12 13.2h4a2 2 0 0 1-4 0z" fill="#16352b"/></svg></a>`;
  for (const tab of TABS) {
    const link = document.createElement('a');
    link.href = tab.href;
    link.innerHTML = `<span class="pill">${tab.svg}</span><span>${tab.label}</span>`;
    if (tab === current) link.setAttribute('aria-current', 'page');
    nav.appendChild(link);
  }
  document.body.append(nav);
  document.body.classList.add('bmo-has-tabs');
  if (facePage) document.body.classList.add('bmo-face-page');

  // Cámaras: Directo / Grabaciones / Avisos.
  const cameraPage = CAMERA_PAGES.find((page) => page.match.includes(path));
  if (cameraPage) {
    const sub = document.createElement('nav');
    sub.className = 'bmo-subnav';
    sub.setAttribute('aria-label', 'Cámaras');
    const group = document.createElement('div');
    group.className = 'segmented';
    for (const page of CAMERA_PAGES) {
      const link = document.createElement('a');
      // Keep the chosen camera (?camera=cam2) across the three pages.
      link.href = page.href + location.search;
      link.textContent = page.label;
      if (page === cameraPage) link.setAttribute('aria-current', 'page');
      group.appendChild(link);
    }
    sub.appendChild(group);
    document.body.prepend(sub);
  }
})();

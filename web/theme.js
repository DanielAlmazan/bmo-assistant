// Applies the «Tema» setting before the page paints. Load it in <head>
// without defer:
//   <script src="/theme.js"></script>
// The choice is per device (localStorage `bmo-theme`: system, light or
// dark); «system» leaves the theme to prefers-color-scheme in theme.css.
// window.bmoTheme.set(value) changes it at once.
(() => {
  const KEY = 'bmo-theme';
  const apply = (value) => {
    const root = document.documentElement;
    if (value === 'light' || value === 'dark') root.dataset.theme = value;
    else delete root.dataset.theme;
  };
  const read = () => {
    try { return localStorage.getItem(KEY) || 'system'; } catch { return 'system'; }
  };
  apply(read());
  window.bmoTheme = {
    get: read,
    set(value) {
      try { localStorage.setItem(KEY, value); } catch { /* private mode: this page only */ }
      apply(value);
    },
  };
})();

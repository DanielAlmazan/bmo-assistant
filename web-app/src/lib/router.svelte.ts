// A small client-side router over the History API. The server answers
// every page route with the app, so these paths are also real URLs that
// can be bookmarked or opened from Telegram (/live?camera=cam2).

class Router {
  path = $state(normalize(location.pathname));
  query = $state(new URLSearchParams(location.search));

  constructor() {
    window.addEventListener('popstate', () => this.#sync());
    // Plain <a href="/..."> links inside the app navigate without reloading.
    document.addEventListener('click', (event) => {
      if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
      const link = (event.target as Element | null)?.closest?.('a');
      if (!link || link.target || link.hasAttribute('download')) return;
      const url = new URL(link.href, location.href);
      if (url.origin !== location.origin || !isAppPath(url.pathname)) return;
      event.preventDefault();
      this.go(url.pathname + url.search + url.hash);
    });
  }

  /** Navigates to `url` (path + query); `replace` keeps the history entry. */
  go(url: string, replace = false) {
    const next = new URL(url, location.href);
    const same = next.pathname === location.pathname && next.search === location.search;
    if (replace || same) history.replaceState(null, '', next);
    else history.pushState(null, '', next);
    this.#sync();
    if (!same && !next.hash) window.scrollTo(0, 0);
  }

  /** Changes one query parameter (null removes it). */
  setParam(name: string, value: string | null, replace = false) {
    const params = new URLSearchParams(location.search);
    if (value === null) params.delete(name);
    else params.set(name, value);
    const search = params.toString();
    this.go(location.pathname + (search ? `?${search}` : ''), replace);
  }

  #sync() {
    this.path = normalize(location.pathname);
    this.query = new URLSearchParams(location.search);
  }
}

function normalize(path: string) {
  return path.replace(/\/+$/, '') || '/';
}

/** Paths the app draws itself (everything else is a server resource). */
export const APP_PATHS = ['/', '/dispositivos', '/casa', '/rutinas', '/comandos', '/live', '/camera', '/review', '/camaras', '/ajustes'];
function isAppPath(path: string) {
  return APP_PATHS.includes(normalize(path));
}

/** The app's router. */
export const router = new Router();

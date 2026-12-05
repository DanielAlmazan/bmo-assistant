// A small client-side router over the History API. The server answers
// every page route with the app, so these paths are also real URLs that
// can be bookmarked or opened from Telegram (/live?camera=cam2).
//
// Every navigation that changes the screen is animated with the View
// Transitions API where the browser has it (see `motion`): sections fade
// through, opening a detail (?d=, ?r=, ?paso=) slides in from the right and
// going back slides the other way. The tab bar stays put. Nothing moves when
// the system asks for reduced motion or the browser already animated a
// swipe-back itself.

import { flushSync } from 'svelte';

/** How a navigation is animated (`html[data-nav]` in app.css). */
export type Motion = 'section' | 'forward' | 'back' | 'none';

class Router {
  path = $state(normalize(location.pathname));
  query = $state(new URLSearchParams(location.search));

  /** Position in this tab's history, kept in `history.state` to tell back from forward. */
  #index = typeof history.state?.i === 'number' ? history.state.i : 0;

  constructor() {
    if (typeof history.state?.i !== 'number') history.replaceState({ i: this.#index }, '');
    window.addEventListener('popstate', (event) => {
      const index = typeof event.state?.i === 'number' ? event.state.i : 0;
      const dir = index < this.#index ? 'back' : 'forward';
      this.#index = index;
      const uaAnimated = (event as PopStateEvent & { hasUAVisualTransition?: boolean }).hasUAVisualTransition;
      this.#navigate(uaAnimated ? 'none' : dir, () => this.#sync());
    });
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
    const push = !replace && !same;
    this.#navigate('forward', () => {
      if (push) history.pushState({ i: ++this.#index }, '', next);
      else history.replaceState({ i: this.#index }, '', next);
      this.#sync();
      if (!same && !next.hash) window.scrollTo(0, 0);
    }, next);
  }

  /** Runs `update` (which changes the URL and the state) inside a view
   * transition when the screen changes. `dir` is the history direction;
   * `next` the target when `update` hasn't moved `location` yet. */
  #navigate(dir: 'forward' | 'back' | 'none', update: () => void, next?: URL) {
    const to = next ?? new URL(location.href);
    const kind = dir === 'none' ? 'none' : motion(this.path, this.query, normalize(to.pathname), to.searchParams, dir);
    const start = (document as Document & { startViewTransition?: (cb: () => void) => { finished: Promise<void> } }).startViewTransition;
    if (kind === 'none' || !start || matchMedia('(prefers-reduced-motion: reduce)').matches) {
      update();
      return;
    }
    const root = document.documentElement;
    root.dataset.nav = kind;
    const transition = start.call(document, () => flushSync(update));
    transition.finished.finally(() => { if (root.dataset.nav === kind) delete root.dataset.nav; });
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

/** Query parameters that open a screen inside a section, in depth order. */
const DETAIL_PARAMS = [['d', 'r', 'nueva'], ['paso']];

/** How deep inside its section a URL is: 0 the list, 1 a detail, 2 a step. */
function depth(query: URLSearchParams) {
  return DETAIL_PARAMS.filter((names) => names.some((name) => query.has(name))).length;
}

/** The screen a URL shows, ignoring parameters that only filter it (?camera=). */
function screen(path: string, query: URLSearchParams) {
  return [path, ...DETAIL_PARAMS.flat().map((name) => `${name}=${query.get(name) ?? ''}`)].join('|');
}

/** The animation for going from one URL to another. A different path is a
 * new section; a deeper or shallower screen of the same path slides; a
 * same-depth change (the next step) follows the history direction. */
export function motion(fromPath: string, fromQuery: URLSearchParams, toPath: string, toQuery: URLSearchParams, dir: 'forward' | 'back'): Motion {
  if (fromPath !== toPath) return 'section';
  if (screen(fromPath, fromQuery) === screen(toPath, toQuery)) return 'none';
  const from = depth(fromQuery);
  const to = depth(toQuery);
  if (to !== from) return to > from ? 'forward' : 'back';
  return dir;
}

function normalize(path: string) {
  return path.replace(/\/+$/, '') || '/';
}

/** Paths the app draws itself (everything else is a server resource). */
export const APP_PATHS = ['/', '/dispositivos', '/casa', '/rutinas', '/comandos', '/live', '/camera', '/review', '/camaras', '/eventos', '/gatos', '/ajustes', '/mando'];
function isAppPath(path: string) {
  return APP_PATHS.includes(normalize(path));
}

/** The app's router. */
export const router = new Router();

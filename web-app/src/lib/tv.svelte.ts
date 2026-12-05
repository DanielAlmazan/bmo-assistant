// The TV remote's state and actions, over /api/tv (src/server/tv.rs).
// Key names are the TV's own IRCC names («VolumeUp», «Confirm»…).

import { api, get } from './api';
import { toast } from './toast.svelte';

/** The TV as BMO sees it. */
export interface TvState { name: string; on: boolean | null; reachable: boolean }
/** An installed app; `icon` is a path on this server. */
export interface TvApp { title: string; uri: string; icon: string | null }
/** An HDMI port or CEC device. */
export interface TvInput { title: string; uri: string; connected: boolean }

/** Apps shown first, in this order, when installed. The rest sit behind «Ver todas». */
const FAVOURITES = ['Netflix', 'YouTube', 'Prime Video', 'Disney+', 'HBO Max', 'Movistar Plus', 'Spotify', 'RTVE Play',
  'Apple TV', 'SkyShowtime', 'Atresplayer', 'Twitch', 'Crunchyroll', 'Jellyfin'];
/** System entries that aren't apps anyone opens from a remote. */
const HIDDEN = ['Ajustes', 'Ayuda', 'Notificaciones BRAVIA', 'Panel Eco', 'Calman for BRAVIA', 'Temporizadores y reloj',
  'Lista de títulos grabados', 'Control de TV con altavoces inteligentes', 'SONY PICTURES CORE', 'Tailscale', 'Sony Select'];

class Tv {
  state = $state<TvState | null>(null);
  /** False when the server has no TV configured. */
  configured = $state(true);
  apps = $state<TvApp[]>([]);
  inputs = $state<TvInput[]>([]);
  /** Power order in flight. */
  switching = $state(false);

  /** Apps in the order the remote shows them: favourites first, then A–Z. */
  get sortedApps(): TvApp[] {
    const visible = this.apps.filter((a) => !HIDDEN.includes(a.title));
    const seen = new Set<string>();
    const unique = visible.filter((a) => (seen.has(a.title) ? false : (seen.add(a.title), true)));
    const rank = (a: TvApp) => { const i = FAVOURITES.indexOf(a.title); return i < 0 ? FAVOURITES.length : i; };
    return unique.sort((a, b) => rank(a) - rank(b) || a.title.localeCompare(b.title, 'es'));
  }

  /** Reads the TV's state; marks it unconfigured on 404. */
  async refresh() {
    try {
      this.state = await get<TvState>('/api/tv');
      this.configured = true;
    } catch (error) {
      if ((error as { status?: number }).status === 404) this.configured = false;
    }
  }

  /** Loads apps and inputs (they need the TV awake; failures are quiet). */
  async loadLists() {
    const [apps, inputs] = await Promise.allSettled([get<TvApp[]>('/api/tv/apps'), get<TvInput[]>('/api/tv/inputs')]);
    if (apps.status === 'fulfilled') this.apps = apps.value;
    if (inputs.status === 'fulfilled') this.inputs = inputs.value;
  }

  /** Presses one remote key. Errors show as a toast. */
  async key(name: string) {
    navigator.vibrate?.(8);
    try {
      await api('POST', '/api/tv/key', { key: name });
    } catch (error) {
      toast.show((error as Error).message, true);
      throw error;
    }
  }

  async power(on: boolean) {
    this.switching = true;
    try {
      await api('POST', '/api/tv/power', { on });
      await this.refresh();
      if (on) this.loadLists();
    } catch (error) {
      toast.show((error as Error).message, true);
    } finally {
      this.switching = false;
    }
  }

  async openApp(app: TvApp) {
    try {
      await api('POST', '/api/tv/apps/open', { uri: app.uri });
      toast.show(`Abriendo ${app.title}`);
    } catch (error) {
      toast.show((error as Error).message, true);
    }
  }

  async setInput(input: TvInput) {
    try {
      await api('POST', '/api/tv/input', { uri: input.uri });
      toast.show(`Cambiando a ${input.title}`);
    } catch (error) {
      toast.show((error as Error).message, true);
    }
  }

  async sendText(text: string) {
    try {
      await api('POST', '/api/tv/text', { text });
      toast.show('Escrito en la tele ✓');
      return true;
    } catch (error) {
      toast.show((error as Error).message, true);
      return false;
    }
  }
}

/** The app's TV. */
export const tv = new Tv();

/** Svelte action: press `key` on tap and repeat it while the button is
 * held (volume, arrows). A tap is sent on release, so a scroll that
 * starts on the button presses nothing. */
export function holdKey(node: HTMLElement, key: string) {
  let current = key;
  let delay = 0;
  let timer = 0;
  let down: { x: number; y: number } | null = null;
  let repeating = false;
  const clear = () => { clearTimeout(delay); clearInterval(timer); };
  const press = () => tv.key(current).catch(clear);
  const start = (event: PointerEvent) => {
    if (event.button !== 0) return;
    clear();
    down = { x: event.clientX, y: event.clientY };
    repeating = false;
    delay = window.setTimeout(() => {
      repeating = true;
      press();
      timer = window.setInterval(press, 180);
    }, 450);
  };
  const move = (event: PointerEvent) => {
    if (down && Math.hypot(event.clientX - down.x, event.clientY - down.y) > 10) { down = null; clear(); }
  };
  const end = () => {
    if (down && !repeating) press();
    down = null;
    clear();
  };
  const cancel = () => { down = null; clear(); };
  const onKey = (event: KeyboardEvent) => {
    if (event.key === 'Enter' || event.key === ' ') { event.preventDefault(); press(); }
  };
  const noMenu = (event: Event) => event.preventDefault();
  node.addEventListener('pointerdown', start);
  node.addEventListener('pointermove', move);
  node.addEventListener('pointerup', end);
  node.addEventListener('pointerleave', cancel);
  node.addEventListener('pointercancel', cancel);
  node.addEventListener('keydown', onKey);
  node.addEventListener('contextmenu', noMenu);
  return {
    update(next: string) { current = next; },
    destroy() {
      clear();
      node.removeEventListener('pointerdown', start);
      node.removeEventListener('pointermove', move);
      node.removeEventListener('pointerup', end);
      node.removeEventListener('pointerleave', cancel);
      node.removeEventListener('pointercancel', cancel);
      node.removeEventListener('keydown', onKey);
      node.removeEventListener('contextmenu', noMenu);
    },
  };
}

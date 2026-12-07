// The cameras (/api/cameras) and which one is chosen (`?camera=<id>`,
// absent = the main one), shared by the three Cámaras pages.

import { get } from './api';
import { router } from './router.svelte';

/** One camera, as the server lists it: `name` is the one shown (renamed in
 * Avisos or configured), `default_name` the configured one; `talk` is where
 * the walkie-talkie is heard (BMO's speaker or the camera's), absent when
 * the camera has none. */
export interface Camera { id: string; name: string; default_name: string; vision: boolean; talk?: 'bmo' | 'camera' }

class Cameras {
  list = $state<Camera[]>([]);
  #loading: Promise<void> | null = null;

  /** The chosen camera's id. */
  get id() { return router.query.get('camera') || 'main'; }

  /** The chosen camera, once loaded. */
  get current() { return this.list.find((c) => c.id === this.id) ?? null; }

  /** Loads the list once. */
  load() {
    this.#loading ??= get<Camera[]>('/api/cameras').then((list) => { this.list = list; }).catch(() => { this.#loading = null; });
    return this.#loading;
  }

  /** Shows a new name for camera `id` right away (after the settings saved it). */
  rename(id: string, name: string | null) {
    const camera = this.list.find((c) => c.id === id);
    if (camera) camera.name = name || camera.default_name;
  }

  /** `?camera=` suffix for the camera-aware endpoints. */
  query(separator = '?') {
    return this.id === 'main' ? '' : `${separator}camera=${encodeURIComponent(this.id)}`;
  }

  /** URL of this camera's archive API (`archive.m3u8`, `archive/coverage`, `archive/clip.mp4`). */
  api(path: string) {
    return `/api/cameras/${encodeURIComponent(this.id)}/${path}`;
  }
}

/** The app's cameras. */
export const cameras = new Cameras();

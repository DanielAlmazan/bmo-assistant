// The house as the app sees it: the command catalogue (rooms, device
// entries, routines) and the devices Zigbee2MQTT and Matter report now.
// Loaded once and shared by Casa, the device page and Rutinas; on/off
// changes arrive live over /api/devices/events (server-sent events), so
// a switch flipped from Alexa or the wall shows up at once.

import { api, get } from './api';

export type Kind = 'light' | 'switch' | 'plug' | 'other';
export type Group = 'light' | 'plug' | 'other';

export interface Room { name: string; aliases: string[] }
export interface DeviceEntry {
  name: string;
  label?: string | null;
  aliases: string[];
  room: string | null;
  kind?: Kind | null;
  backend?: 'zigbee' | 'wifi';
  uid?: string | null;
}
export interface SceneAction { device?: string; all?: Group; except?: string[]; on: boolean; volume?: number | null }
export interface Schedule { at: string; days: number[] }
export interface DeviceTrigger { device: string; on: boolean }
export interface Scene {
  name: string;
  aliases: string[];
  phrases?: string[];
  reply?: string | null;
  actions: SceneAction[];
  enabled?: boolean;
  speak_on?: 'source' | 'pi';
  schedules?: Schedule[];
  device_triggers?: DeviceTrigger[];
}
export interface Catalog { rooms: Room[]; devices: DeviceEntry[]; scenes: Scene[] }
export interface LiveDevice {
  name: string;
  state: string | null;
  source: 'zigbee' | 'matter' | 'bravia';
  kind: Kind | null;
  reachable: boolean;
}
interface CatalogView { catalog: Catalog; devices: LiveDevice[] }

/** One device as the pages show it: live data and its catalogue entry. */
export interface Device {
  /** Internal name (what the backend and routines use). */
  name: string;
  /** What to show: its «Nombre» in BMO, else `name`. */
  title: string;
  entry: DeviceEntry | null;
  live: LiveDevice | null;
  kind: Kind | null;
  /** The kind was guessed, not saved. */
  guessed: boolean;
  group: Group;
  on: boolean;
  /** Known state (it can be switched from here). */
  reachable: boolean;
  wifi: boolean;
  room: string | null;
}

/** Group a kind belongs to: switches drive lights, unknown is «otros». */
export function groupOf(kind: Kind | null | undefined): Group {
  if (kind === 'light' || kind === 'switch') return 'light';
  if (kind === 'plug') return 'plug';
  return 'other';
}

/** Lowercase without accents, for matching names. */
function fold(text: string) {
  return text.normalize('NFD').replace(/[\u0300-\u036f]/g, '').toLowerCase();
}

/** The room whose name or alias appears as words in the device's title
 * («Led cocina» → Cocina), when exactly one does. */
export function suggestRoom(device: Device, rooms: Room[]): Room | null {
  const words = ` ${fold(device.title).replace(/[^a-z0-9ñ]+/g, ' ').trim()} `;
  const matches = rooms.filter((room) => [room.name, ...room.aliases].some((name) => {
    const target = fold(name).replace(/[^a-z0-9ñ]+/g, ' ').trim();
    return target !== '' && words.includes(` ${target} `);
  }));
  return matches.length === 1 ? matches[0] : null;
}

/** A kind guessed from the device's title, for one-tap set-up. */
export function suggestKind(device: Device): Kind | null {
  const title = fold(device.title);
  if (/\b(luz|luces|led|leds|lampara|bombilla|foco|plafon|tira)\b/.test(title)) return 'light';
  if (/\b(enchufe|regleta)\b/.test(title)) return 'plug';
  if (/\b(interruptor)\b/.test(title)) return 'switch';
  return null;
}

class Home {
  catalog = $state<Catalog>({ rooms: [], devices: [], scenes: [] });
  live = $state<LiveDevice[]>([]);
  loaded = $state(false);
  error = $state('');
  #events: EventSource | null = null;
  #loading: Promise<void> | null = null;

  /** Every device, live or only in the catalogue, sorted by title. */
  devices = $derived.by<Device[]>(() => {
    const byName = new Map<string, Device>();
    const make = (name: string): Device => ({
      name, title: name, entry: null, live: null, kind: null, guessed: false, group: 'other',
      on: false, reachable: false, wifi: false, room: null,
    });
    for (const live of this.live) {
      const d = make(live.name);
      d.live = live;
      byName.set(live.name, d);
    }
    for (const entry of this.catalog.devices) {
      const d = byName.get(entry.name) ?? make(entry.name);
      d.entry = entry;
      byName.set(entry.name, d);
    }
    for (const d of byName.values()) {
      d.title = d.entry?.label || d.name;
      d.kind = d.entry?.kind ?? d.live?.kind ?? null;
      d.guessed = !d.entry?.kind && !!d.live?.kind;
      d.group = groupOf(d.kind);
      d.wifi = d.entry?.backend === 'wifi';
      d.on = (d.live?.state ?? '').toUpperCase() === 'ON';
      d.reachable = !!d.live && d.live.reachable && d.live.state != null;
      d.room = d.entry?.room ?? null;
    }
    return [...byName.values()].sort((a, b) => a.title.localeCompare(b.title, 'es'));
  });

  /** Loads everything (once; `force` reloads) and starts the live feed. */
  load(force = false): Promise<void> {
    if (!this.#loading || force) {
      this.#loading = get<CatalogView>('/api/catalog').then((view) => {
        this.#apply(view);
        this.loaded = true;
        this.error = '';
      }).catch((error) => {
        this.error = 'No se pudieron cargar los dispositivos.';
        this.#loading = null;
        throw error;
      });
      this.#listen();
    }
    return this.#loading;
  }

  #apply(view: CatalogView) {
    this.catalog = view.catalog;
    this.live = view.devices;
  }

  #listen() {
    if (this.#events || typeof EventSource === 'undefined') return;
    const events = new EventSource('/api/devices/events');
    this.#events = events;
    events.addEventListener('state', (event) => {
      try {
        const { name, state } = JSON.parse((event as MessageEvent).data) as { name: string; state: string };
        const device = this.live.find((d) => d.name === name);
        if (device) device.state = state;
        else void this.load(true).catch(() => {});
      } catch { /* ignore a malformed event */ }
    });
    events.addEventListener('refresh', () => void this.load(true).catch(() => {}));
    // After being away (phone locked), the feed may have missed changes.
    events.addEventListener('open', () => { if (this.loaded) void this.load(true).catch(() => {}); });
  }

  /** The device called `name`, if any. */
  device(name: string) {
    return this.devices.find((d) => d.name === name) ?? null;
  }

  /** Title of the device called `name` (its «Nombre» if it has one). */
  title(name: string) {
    return this.catalog.devices.find((d) => d.name === name)?.label || name;
  }

  /** Devices of `group`, sorted by title. */
  inGroup(group: Group) {
    return this.devices.filter((d) => d.group === group);
  }

  /** Switches a device and returns its new state. */
  async switch(device: Device, on: boolean) {
    const result = await api<{ state: string }>('POST', '/api/devices/state', { name: device.name, on });
    const live = this.live.find((d) => d.name === device.name);
    if (live) live.state = result.state;
    return result.state;
  }

  /** Saves a device entry (PUT replaces it whole). */
  async saveDevice(entry: DeviceEntry) {
    this.#apply(await api<CatalogView>('PUT', '/api/catalog/devices', entry));
  }

  /** Deletes a device entry (a Wi-Fi device is removed altogether). */
  async deleteDevice(name: string) {
    this.#apply(await api<CatalogView>('DELETE', `/api/catalog/devices?name=${encodeURIComponent(name)}`));
  }

  /** Saves a room; `previous` renames it, `members` (null: unchanged) are its devices. */
  async saveRoom(room: Room, previous: string | null, members: string[] | null) {
    this.#apply(await api<CatalogView>('PUT', '/api/catalog/rooms', { previous, room, members }));
  }

  /** Deletes a room; its devices stay, without room. */
  async deleteRoom(name: string) {
    this.#apply(await api<CatalogView>('DELETE', `/api/catalog/rooms?name=${encodeURIComponent(name)}`));
  }

  /** Saves a routine; `previous` is its old name when renamed. */
  async saveScene(scene: Scene, previous: string | null) {
    this.#apply(await api<CatalogView>('PUT', '/api/catalog/scenes', { previous, scene }));
  }

  /** Deletes a routine. */
  async deleteScene(name: string) {
    this.#apply(await api<CatalogView>('DELETE', `/api/catalog/scenes?name=${encodeURIComponent(name)}`));
  }

  /** Turns a routine's triggers on or off. */
  async setSceneEnabled(name: string, enabled: boolean) {
    this.#apply(await api<CatalogView>('PUT', '/api/catalog/scenes/enabled', { name, enabled }));
  }

  /** Runs a routine now; returns BMO's reply. */
  async runScene(name: string) {
    return (await api<{ reply: string }>('POST', `/api/catalog/scenes/run?name=${encodeURIComponent(name)}`)).reply;
  }
}

/** The app's view of the house. */
export const home = new Home();

// BMO's runtime settings (/api/settings): edited from Ajustes and Cámaras ›
// Avisos, applied by the server at once.

import { api, get } from './api';
import { toast } from './toast.svelte';

/** A daily window ("HH:MM" to "HH:MM"; crossing midnight when end < start). */
export interface Window { enabled: boolean; start: string; end: string }
/** Per-camera overrides. */
export interface CameraSettings { name?: string | null; litter_box?: boolean; cat_detection?: boolean; cat_alerts?: boolean; cat_min_confidence_percent?: number | null; detect_position_percent?: number | null; motion_detection?: boolean | null; speaker_volume_percent?: number | null }
/** The settings, as the server sends them. */
export interface Settings {
  cat_detection: boolean;
  cat_min_confidence_percent: number;
  ignore_cats_on_person: boolean;
  cat_alerts: boolean;
  alert_schedule: Window;
  alert_cooldown_minutes: number;
  confirm_chime: boolean;
  health_alerts: boolean;
  face_sleep: Window;
  face_screen_off_minutes: number;
  face_subtitles: boolean;
  face_brightness_percent: number;
  cameras: Record<string, CameraSettings>;
}
interface SettingsView { settings: Settings; vision_available: boolean }

class SettingsStore {
  value = $state<Settings | null>(null);
  visionAvailable = $state(true);
  saving = $state(false);
  error = $state('');

  /** Loads the settings from the server. */
  async load() {
    try {
      this.#apply(await get<SettingsView>('/api/settings'));
      this.error = '';
    } catch {
      this.error = 'No se pudieron cargar los ajustes.';
    }
  }

  /** Saves a partial change; on error reloads what the server has. */
  async save(patch: Record<string, unknown>) {
    this.saving = true;
    try {
      this.#apply(await api<SettingsView>('PATCH', '/api/settings', patch));
      toast.show('Guardado ✓');
    } catch (error) {
      toast.show(`No se pudo guardar: ${(error as Error).message}`, true);
      await this.load();
    } finally {
      this.saving = false;
    }
  }

  #apply(view: SettingsView) {
    this.value = view.settings;
    this.visionAvailable = view.vision_available;
  }
}

/** The app's settings. */
export const settings = new SettingsStore();

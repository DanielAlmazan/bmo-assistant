// Routines as the editor sees them: a draft with triggers («Cuando…») and
// actions («BMO hará…»), converted to and from the catalogue's Scene.
// Consecutive single-device orders of one group and state read as one
// step, like Alexa's «Lámpara y tira led · Apagar».

import { home, type Group, type Scene } from './home.svelte';

export const DAYS: [number, string, string][] = [
  [1, 'L', 'lunes'], [2, 'M', 'martes'], [3, 'X', 'miércoles'], [4, 'J', 'jueves'], [5, 'V', 'viernes'], [6, 'S', 'sábado'], [7, 'D', 'domingo'],
];
export const GROUPS: Record<Group, { title: string; all?: string; allHint?: string; pick: string; fixedHint: string; exceptHint?: string }> = {
  light: { title: 'Luces', all: 'Todas las luces', allHint: 'Incluye interruptores y las que añadas más adelante', pick: 'Elegir luces',
    fixedHint: 'Solo las marcadas: las luces que añadas más adelante no entrarán.', exceptHint: 'Todas menos las desmarcadas, también las que añadas más adelante' },
  plug: { title: 'Enchufes', all: 'Todos los enchufes', allHint: 'Incluye los que añadas más adelante', pick: 'Elegir enchufes',
    fixedHint: 'Solo los marcados: los enchufes que añadas más adelante no entrarán.', exceptHint: 'Todos menos los desmarcados, también los que añadas más adelante' },
  // Untyped devices: only picked one by one, never «todos».
  other: { title: 'Otros', pick: 'Elegir dispositivos', fixedHint: 'Solo los marcados.' },
};

export type Trigger =
  | { type: 'voice'; phrases: string[] }
  | { type: 'time'; at: string; days: number[] }
  | { type: 'device'; device: string; on: boolean };
export type Action =
  | { type: 'devices'; group: Group; all: boolean; devices: string[]; except: string[]; on: boolean }
  | { type: 'volume'; level: number }
  | { type: 'say'; text: string };
export interface Draft {
  original: Scene | null;
  name: string;
  named: boolean;
  aliases: string[];
  enabled: boolean;
  speak_on: 'source' | 'pi';
  triggers: Trigger[];
  actions: Action[];
}

const groupOfDevice = (name: string): Group => home.device(name)?.group ?? 'other';

/** A draft for `scene` (an empty scene for a new routine). */
export function draftFrom(scene: Partial<Scene>): Draft {
  const triggers: Trigger[] = [];
  if (scene.phrases?.length) triggers.push({ type: 'voice', phrases: [...scene.phrases] });
  for (const s of scene.schedules ?? []) triggers.push({ type: 'time', at: s.at, days: [...(s.days ?? [])] });
  for (const t of scene.device_triggers ?? []) triggers.push({ type: 'device', device: t.device, on: t.on });
  const actions: Action[] = [];
  for (const action of scene.actions ?? []) {
    if (action.volume != null) { actions.push({ type: 'volume', level: action.volume }); continue; }
    if (action.all) { actions.push({ type: 'devices', group: action.all, all: true, devices: [], except: [...(action.except ?? [])], on: action.on }); continue; }
    const device = action.device ?? '';
    const group = groupOfDevice(device);
    const last = actions[actions.length - 1];
    if (last && last.type === 'devices' && !last.all && last.group === group && last.on === action.on) last.devices.push(device);
    else actions.push({ type: 'devices', group, all: false, devices: [device], except: [], on: action.on });
  }
  if (scene.reply) actions.push({ type: 'say', text: scene.reply });
  return {
    original: scene.name ? (scene as Scene) : null, name: scene.name ?? '', named: !!scene.name, aliases: [...(scene.aliases ?? [])],
    enabled: scene.enabled !== false, speak_on: scene.speak_on ?? 'source', triggers, actions,
  };
}

/** The scene to save for a draft. */
export function sceneFrom(d: Draft): Scene {
  const voice = d.triggers.find((t) => t.type === 'voice');
  const actions: Scene['actions'] = [];
  for (const a of d.actions) {
    if (a.type === 'volume') actions.push({ volume: a.level, on: false });
    else if (a.type !== 'devices') continue;
    else if (a.all) actions.push({ all: a.group, except: a.except, on: a.on });
    else for (const device of a.devices) actions.push({ device, on: a.on });
  }
  const say = d.actions.find((a) => a.type === 'say');
  return {
    name: d.name.trim(), aliases: d.aliases, enabled: d.enabled, speak_on: d.speak_on,
    phrases: voice?.type === 'voice' ? voice.phrases : [],
    schedules: d.triggers.flatMap((t) => (t.type === 'time' ? [{ at: t.at, days: t.days }] : [])),
    device_triggers: d.triggers.flatMap((t) => (t.type === 'device' ? [{ device: t.device, on: t.on }] : [])),
    actions, reply: say?.type === 'say' ? say.text : null,
  };
}

/** «buenas noches [bmo]» → «buenas noches». */
export const plainPhrase = (pattern: string) =>
  pattern.replace(/\[[^\]]*\]/g, '').replace(/\(([^|)]*)[^)]*\)/g, '$1').replace(/\s+/g, ' ').trim();
export const capital = (text: string) => (text ? text[0].toUpperCase() + text.slice(1) : text);
export const joinNames = (names: string[]) =>
  names.length <= 1 ? names[0] ?? '' : `${names.slice(0, -1).join(', ')} y ${names[names.length - 1]}`;

/** «todos los días», «de lunes a viernes»… */
export function daysText(days: number[]) {
  const set = [...new Set(days)].sort();
  if (!set.length || set.length === 7) return 'todos los días';
  if (set.join() === '1,2,3,4,5') return 'de lunes a viernes';
  if (set.join() === '6,7') return 'los fines de semana';
  return set.map((d) => DAYS[d - 1][2]).join(', ');
}

/** A trigger in words. */
export function triggerText(t: Trigger) {
  if (t.type === 'voice') return `«${t.phrases.map(plainPhrase).join('», «')}»`;
  if (t.type === 'time') return `A las ${t.at}, ${daysText(t.days)}`;
  return `Cuando ${home.title(t.device)} se ${t.on ? 'encienda' : 'apague'}`;
}

/** An action as [what, how]. */
export function actionText(a: Action): [string, string] {
  if (a.type === 'say') return ['BMO dice', `«${a.text}»`];
  if (a.type === 'volume') return ['Volumen de BMO', `Al ${a.level} %`];
  const titles = (names: string[]) => names.map((n) => home.title(n));
  const what = !a.all ? capital(joinNames(titles(a.devices)))
    : a.except.length ? `${GROUPS[a.group].all} menos ${joinNames(titles(a.except))}` : GROUPS[a.group].all ?? '';
  return [what, a.on ? 'Encender' : 'Apagar'];
}

/** What the routine does, in one line. */
export function doesText(scene: Scene) {
  const d = draftFrom(scene);
  const parts = d.actions.map((a) => {
    if (a.type === 'say') return `dice «${a.text}»`;
    if (a.type === 'volume') return `pone el volumen al ${a.level} %`;
    const [what, how] = actionText(a);
    return `${how === 'Encender' ? 'enciende' : 'apaga'} ${what.charAt(0).toLowerCase() + what.slice(1)}`;
  });
  return capital(joinNames(parts));
}

/** Trigger kinds of a scene (for the list's filter and icon). */
export function sceneTypes(scene: Scene): ('voice' | 'time' | 'device' | 'none')[] {
  const types: ('voice' | 'time' | 'device')[] = [];
  if (scene.phrases?.length) types.push('voice');
  if (scene.schedules?.length) types.push('time');
  if (scene.device_triggers?.length) types.push('device');
  return types.length ? types : ['none'];
}

/** The routine being edited, shared by the editor's steps. */
class Editing {
  draft = $state<Draft | null>(null);
}
export const editing = new Editing();

import {
  defaultKnobs,
  isSaid,
  type KnobValues,
  knobsFault,
  type Said,
} from './quiz';

export const SLOTS = 3;
export const VERSION = 1;

export interface SavedAnswer {
  item: string;
  seed: string;
  said: Said;
  reasoning: string;
  mark: string;
  marked_by?: string;
}

export interface Save {
  version: typeof VERSION;
  session: number;
  full: boolean;
  knobs: KnobValues;
  answers: SavedAnswer[];
  updated: string;
}

export type Slot =
  | { kind: 'empty' }
  | { kind: 'held'; save: Save }
  | { kind: 'unreadable'; reason: string };

function keyOf(slot: number): string {
  return `type-quiz/slot/${slot}`;
}

export interface Store {
  readonly persisting: boolean;
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

function layered(open: () => Storage): Store {
  let under: Storage | null;
  try {
    const held = open();
    const probe = 'type-quiz/probe';
    held.setItem(probe, '1');
    held.removeItem(probe);
    under = held;
  } catch {
    under = null;
  }
  const over = new Map<string, string | null>();
  let persisting = under !== null;
  return {
    getItem: (key) => {
      if (over.has(key)) {
        return over.get(key) ?? null;
      }
      try {
        return under?.getItem(key) ?? null;
      } catch {
        return null;
      }
    },
    get persisting() {
      return persisting;
    },
    removeItem: (key) => {
      try {
        under?.removeItem(key);
        over.delete(key);
      } catch {
        over.set(key, null);
      }
    },
    setItem: (key, value) => {
      if (persisting && under !== null) {
        try {
          under.setItem(key, value);
          over.delete(key);
          return;
        } catch {
          persisting = false;
        }
      }
      over.set(key, value);
    },
  };
}

let sittings: Store | null = null;
let keys: Store | null = null;

export function storageOf(): Store {
  sittings ??= layered(() => window.localStorage);
  return sittings;
}

export function keyStoreOf(): Store {
  keys ??= layered(() => window.sessionStorage);
  return keys;
}

export function readSlot(storage: Store, slot: number): Slot {
  const text = storage.getItem(keyOf(slot));
  if (text === null) {
    return { kind: 'empty' };
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch (error) {
    return { kind: 'unreadable', reason: `not JSON (${String(error)})` };
  }
  const save = asSave(parsed);
  return typeof save === 'string'
    ? { kind: 'unreadable', reason: save }
    : { kind: 'held', save };
}

export function readSlots(storage: Store): Slot[] {
  return Array.from({ length: SLOTS }, (_, slot) => readSlot(storage, slot));
}

export function writeSlot(storage: Store, slot: number, save: Save): void {
  storage.setItem(keyOf(slot), JSON.stringify(save));
}

export function clearSlot(storage: Store, slot: number): void {
  storage.removeItem(keyOf(slot));
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

export function asSave(value: unknown): Save | string {
  if (!isRecord(value)) {
    return 'not an object';
  }
  if (value.version !== VERSION) {
    return `version ${String(value.version)}, and this quiz writes ${VERSION}`;
  }
  if (typeof value.session !== 'number') {
    return 'no session';
  }
  if (typeof value.full !== 'boolean') {
    return 'no mode';
  }
  if (typeof value.updated !== 'string') {
    return 'no time';
  }
  const knobs = asKnobs(value.knobs);
  if (typeof knobs === 'string') {
    return knobs;
  }
  if (!Array.isArray(value.answers)) {
    return 'no answers';
  }
  const answers: SavedAnswer[] = [];
  for (const [at, entry] of value.answers.entries()) {
    const answer = asAnswer(entry);
    if (typeof answer === 'string') {
      return `answer ${at + 1}: ${answer}`;
    }
    answers.push(answer);
  }
  return {
    answers,
    full: value.full,
    knobs,
    session: value.session,
    updated: value.updated,
    version: VERSION,
  };
}

function asKnobs(value: unknown): KnobValues | string {
  if (!isRecord(value)) {
    return 'no knobs';
  }
  const template: Record<string, unknown> = { ...defaultKnobs() };
  for (const [name, example] of Object.entries(template)) {
    if (typeof value[name] !== typeof example) {
      return `knob ${name} is ${typeof value[name]}, and this quiz wants ${typeof example}`;
    }
  }
  const unknown = Object.keys(value).filter((name) => !(name in template));
  if (unknown.length > 0) {
    return `knobs this quiz has none of: ${unknown.join(', ')}`;
  }
  const held = Object.fromEntries(
    Object.keys(template).map((name) => [name, value[name]]),
  ) as KnobValues;
  const fault = knobsFault(held);
  if (fault !== null) {
    return fault;
  }
  return held;
}

function asAnswer(value: unknown): SavedAnswer | string {
  if (!isRecord(value)) {
    return 'not an object';
  }
  if (typeof value.item !== 'string') {
    return 'no item';
  }
  if (typeof value.seed !== 'string' || !/^-?\d+$/.test(value.seed)) {
    return 'seed is not an integer';
  }
  if (!isSaid(value.said)) {
    return `said ${JSON.stringify(value.said)}`;
  }
  if (typeof value.reasoning !== 'string') {
    return 'no reasoning';
  }
  if (typeof value.mark !== 'string') {
    return 'no mark';
  }
  if (value.marked_by !== undefined && typeof value.marked_by !== 'string') {
    return 'marked_by is not a name';
  }
  return {
    item: value.item,
    mark: value.mark,
    ...(typeof value.marked_by === 'string' && value.marked_by !== ''
      ? { marked_by: value.marked_by }
      : {}),
    reasoning: value.reasoning,
    said: value.said,
    seed: value.seed,
  };
}

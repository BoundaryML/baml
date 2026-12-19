import { engine } from '@quiz/sdk';
import type { Revealed } from './quiz';
import { keyStoreOf } from './saves';

export type Grade = engine.Grade;

export type Judgement =
  | { kind: 'grade'; grade: Grade; mark: string }
  | { kind: 'failed'; why: string };

const KEY = 'type-quiz/judge';

export type Offer = engine.Offer;

export interface JudgeSettings {
  keys: Record<string, string>;
  model: string;
}

export function models(): Offer[] {
  return engine.offered_sync();
}

export function offerOf(model: string): Offer {
  return engine.offer_of_sync(model);
}

export function wordsFor(model: string): engine.ProviderWords {
  return offerOf(model).words;
}

export function keyFor(settings: JudgeSettings, model: string): string {
  return settings.keys[offerOf(model).provider] ?? '';
}

export function withKey(settings: JudgeSettings, key: string): JudgeSettings {
  return {
    ...settings,
    keys: { ...settings.keys, [offerOf(settings.model).provider]: key },
  };
}

function fresh(): JudgeSettings {
  return { keys: {}, model: models()[0].id };
}

export function loadJudge(): JudgeSettings {
  try {
    const raw = keyStoreOf().getItem(KEY);
    if (raw === null) {
      return fresh();
    }
    const value: unknown = JSON.parse(raw);
    if (typeof value !== 'object' || value === null) {
      return fresh();
    }
    const { key, keys, model } = value as {
      key?: unknown;
      keys?: unknown;
      model?: unknown;
    };
    const offers = models();
    const chosen =
      typeof model === 'string' && offers.some((o) => o.id === model)
        ? model
        : offers[0].id;
    const held: Record<string, string> = {};
    if (typeof keys === 'object' && keys !== null) {
      for (const [provider, value] of Object.entries(keys)) {
        if (typeof value === 'string') {
          held[provider] = value;
        }
      }
    }
    if (typeof key === 'string' && key !== '') {
      held[offerOf(chosen).provider] ??= key;
    }
    return { keys: held, model: chosen };
  } catch {
    return fresh();
  }
}

export function saveJudge(settings: JudgeSettings): void {
  try {
    keyStoreOf().setItem(KEY, JSON.stringify(settings));
  } catch {
    return;
  }
}

export function judgeReady(settings: JudgeSettings): boolean {
  return keyFor(settings, settings.model).trim() !== '';
}

export async function judgeReasoning(
  settings: JudgeSettings,
  revealed: Revealed,
  said: string,
  reasoning: string,
): Promise<Judgement> {
  const judged = await engine.judge_reasoning(
    keyFor(settings, settings.model).trim(),
    settings.model,
    revealed,
    said,
    reasoning,
  );
  return judged instanceof engine.Unjudged
    ? { kind: 'failed', why: judged.why }
    : { grade: judged, kind: 'grade', mark: markOf(judged) };
}

function markOf(grade: Grade): string {
  return engine.mark_of_sync(grade);
}

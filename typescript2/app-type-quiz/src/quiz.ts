import {
  type Answered,
  adaptive_json_sync,
  answer_case_sync,
  describe_model_sync,
  engine,
  fresh_profile_sync,
  type Given,
  Given as GivenClass,
  type Next,
  next_prompt_sync,
  replay_sync as replayAnswers,
  type Taken,
  Taken as TakenClass,
} from '@quiz/sdk';

export { engine };
export type { Answered, Given, Next, Taken };
export type Claim = engine.Claim;
export type Exchange = engine.Exchange;
export type Knobs = engine.Knobs;
export type Points = engine.Points;
export type Profile = engine.Profile;
export type Prompt = engine.Prompt;
export type Reported = engine.Reported;
export type Revealed = engine.Revealed;
export type Rule = engine.Rule;
export type Verdicted = engine.Verdicted;
export type Standing = engine.Standing;
export const Why = engine.Why;

export type Said = 'compiles' | 'rejected' | 'first' | 'second' | 'unsure';
const SAIDS: readonly string[] = [
  'compiles',
  'rejected',
  'first',
  'second',
  'unsure',
];

export function wordsFor(programs: number): [Said, string][] {
  return programs > 1
    ? [
        ['first', 'The first compiles'],
        ['second', 'The second compiles'],
      ]
    : [
        ['compiles', 'It compiles'],
        ['rejected', 'It is rejected'],
      ];
}

export function isSaid(value: unknown): value is Said {
  return typeof value === 'string' && SAIDS.includes(value);
}

export function given(
  said: Said,
  reasoning: string,
  mark: string,
  markedBy = '',
): Given {
  return new GivenClass({ mark, marked_by: markedBy, reasoning, said });
}

export function taken(item: string, seed: bigint, said: Given): Taken {
  return new TakenClass({ given: said, item, seed });
}

export type KnobValues = ConstructorParameters<typeof engine.Knobs>[0];

export function defaultKnobs(): Knobs {
  return engine.default_knobs_sync();
}

export function knobsFault(values: KnobValues): string | null {
  return engine.knobs_fault_sync(knobsFrom(values));
}

export function knobsFrom(values: KnobValues): Knobs {
  return new engine.Knobs(values);
}

export function knobValues(knobs: Knobs): KnobValues {
  return { ...knobs };
}

export function pointsOf(knobs: Knobs): Points {
  return engine.points_sync(knobs);
}

export function freshProfile(): Profile {
  return fresh_profile_sync();
}

export function replay(knobs: Knobs, history: Taken[]): Profile {
  return replayAnswers(knobs, history);
}

export function standingOf(profile: Profile, knobs: Knobs): Standing {
  return engine.standing_sync(profile, knobs);
}

export function nextPrompt(
  profile: Profile,
  knobs: Knobs,
  session: number,
  step: number,
): Next | null {
  return next_prompt_sync(profile, knobs, session, step);
}

export function answerCase(
  profile: Profile,
  knobs: Knobs,
  item: string,
  seed: bigint,
  said: Given,
): Answered {
  return answer_case_sync(profile, knobs, item, seed, said);
}

declare const __TYPE_QUIZ_COMMIT__: string;

export function transcriptJson(
  session: number,
  full: boolean,
  knobs: Knobs,
  history: Taken[],
): string {
  return adaptive_json_sync(
    session,
    full,
    knobs,
    history,
    __TYPE_QUIZ_COMMIT__,
  );
}

export function describeModel(id: string): string | null {
  return describe_model_sync(id);
}

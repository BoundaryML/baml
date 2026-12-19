import { useCallback, useEffect, useRef, useState } from 'react';
import { formatSource, loadFormatter } from './format';
import { Home } from './home';
import {
  type Grade,
  type JudgeSettings,
  judgeReady,
  judgeReasoning,
  loadJudge,
} from './judge';
import { Claims, PointsRule, Program, Prose, signed, Teach } from './panels';
import {
  type Answered,
  answerCase,
  freshProfile,
  given,
  isSaid,
  type Knobs,
  knobsFrom,
  knobValues,
  type Next,
  nextPrompt,
  type Profile,
  type Prompt,
  pointsOf,
  type Revealed,
  replay,
  type Said,
  type Standing,
  standingOf,
  type Taken,
  taken,
  transcriptJson,
  type Verdicted,
  Why,
  wordsFor,
} from './quiz';
import { Readout } from './readout';
import {
  clearSlot,
  readSlots,
  type Save,
  type SavedAnswer,
  type Slot,
  storageOf,
  VERSION,
  writeSlot,
} from './saves';
import { type Chosen, Setup } from './setup';

interface Live {
  slot: number;
  session: number;
  full: boolean;
  knobs: Knobs;
  history: Taken[];
  profile: Profile;
}

type Shown = { name: string; source: string }[];

function shownOf(prompt: Prompt): Shown[] {
  const programs = [prompt.program];
  if (prompt.against != null) {
    programs.push(prompt.against);
  }
  return programs.map((files) =>
    Object.entries(files).map(([name, source]) => ({
      name,
      source: formatSource(source),
    })),
  );
}

const LABELS = ['First', 'Second'];

function labelOf(at: number, count: number): string | null {
  return count > 1 ? (LABELS[at] ?? `Program ${at + 1}`) : null;
}

type Phase =
  | { kind: 'home' }
  | { kind: 'setup'; slot: number }
  | { kind: 'asking'; live: Live; next: Next; shown: Shown[] }
  | {
      kind: 'why';
      live: Live;
      next: Next;
      shown: Shown[];
      said: Said;
      why: string;
    }
  | {
      kind: 'revealed';
      live: Live;
      next: Next;
      shown: Shown[];
      said: Said;
      why: string;
      answered: Answered;
    }
  | { kind: 'done'; live: Live; standing: Standing; starved: boolean }
  | { kind: 'broken'; message: string };

type Posed = Extract<Phase, { kind: 'asking' | 'why' | 'revealed' }>;

function asksWhy(said: Said, programs: number): boolean {
  if (said === 'unsure') {
    return false;
  }
  return programs > 1 || said === 'rejected';
}

function failingOne(said: Said): string {
  return said === 'first' ? 'second' : 'first';
}

const storage = storageOf();

function newSession(): number {
  const asked = new URLSearchParams(window.location.search).get('session');
  const given = asked === null ? Number.NaN : Number(asked);
  return Number.isSafeInteger(given) && given >= 0
    ? given
    : Math.floor(Math.random() * 2 ** 31);
}

function savedAnswer(kept: Taken): SavedAnswer {
  const { said } = kept.given;
  if (!isSaid(said)) {
    throw new Error(`an answer the page never offered: ${said}`);
  }
  return {
    item: kept.item,
    mark: kept.given.mark,
    marked_by: kept.given.marked_by,
    reasoning: kept.given.reasoning,
    said,
    seed: kept.seed.toString(),
  };
}

function saveOf(live: Live): Save {
  return {
    answers: live.history.map(savedAnswer),
    full: live.full,
    knobs: knobValues(live.knobs),
    session: live.session,
    updated: new Date().toISOString(),
    version: VERSION,
  };
}

function heldBy(save: Save): { knobs: Knobs; history: Taken[] } {
  return {
    history: save.answers.map((a) =>
      taken(
        a.item,
        BigInt(a.seed),
        given(a.said, a.reasoning, a.mark, a.marked_by ?? ''),
      ),
    ),
    knobs: knobsFrom(save.knobs),
  };
}

function fromSave(slot: number, save: Save): Live {
  const { knobs, history } = heldBy(save);
  return {
    full: save.full,
    history,
    knobs,
    profile: replay(knobs, history),
    session: save.session,
    slot,
  };
}

function advance(live: Live): Phase {
  const standing = standingOf(live.profile, live.knobs);
  if (standing.why !== Why.Continue) {
    return { kind: 'done', live, standing, starved: false };
  }
  const next = nextPrompt(
    live.profile,
    live.knobs,
    live.session,
    live.history.length,
  );
  if (next === null) {
    return { kind: 'done', live, standing, starved: true };
  }
  return { kind: 'asking', live, next, shown: shownOf(next.prompt) };
}

function download(name: string, json: string): void {
  const url = URL.createObjectURL(
    new Blob([json], { type: 'application/json' }),
  );
  const link = document.createElement('a');
  link.href = url;
  link.download = name;
  link.click();
  URL.revokeObjectURL(url);
}

type Judging =
  | { kind: 'asking' }
  | { kind: 'judged'; grade: Grade; mark: string }
  | { kind: 'failed'; why: string }
  | { kind: 'by hand' }
  | { kind: 'nothing' };

function marker(judge: JudgeSettings, reasoning: string): Judging {
  if (reasoning.trim() === '') {
    return { kind: 'nothing' };
  }
  return judgeReady(judge) ? { kind: 'asking' } : { kind: 'by hand' };
}

function Reveal({
  revealed,
  said,
  reasoning,
  onKeep,
  onLeave,
}: {
  revealed: Revealed;
  said: Said;
  reasoning: string;
  onKeep: (mark: string, markedBy?: string) => void;
  onLeave: () => void;
}) {
  const shared = revealed.programs.length > 1 ? revealed.shared : [];
  const [judge] = useState(loadJudge);
  const [judging, setJudging] = useState<Judging>(() =>
    marker(judge, reasoning),
  );
  const asked = useRef(false);
  useEffect(() => {
    if (judging.kind !== 'asking' || asked.current) {
      return;
    }
    asked.current = true;
    const ask = async () => {
      try {
        const judged = await judgeReasoning(judge, revealed, said, reasoning);
        setJudging((was) => {
          if (was.kind !== 'asking') {
            return was;
          }
          return judged.kind === 'grade'
            ? { grade: judged.grade, kind: 'judged', mark: judged.mark }
            : judged;
        });
      } catch (error: unknown) {
        setJudging((was) =>
          was.kind === 'asking' ? { kind: 'failed', why: String(error) } : was,
        );
      }
    };
    void ask();
  }, [judging.kind, judge, revealed, said, reasoning]);
  const again = () => {
    asked.current = false;
    setJudging({ kind: 'asking' });
  };
  return (
    <div className="reveal">
      <Claims claims={shared} />
      {judging.kind === 'judged' && (
        <div className="judged">
          <p className="mark">
            The judge marks this <strong>{judging.mark}</strong>.
          </p>
          <p>
            <Prose text={judging.grade.feedback} />
          </p>
          {judging.grade.missed.length > 0 && (
            <>
              <p className="ask">What the reasoning did not reach</p>
              <ul>
                {judging.grade.missed.map((line) => (
                  <li key={line}>
                    <Prose text={line} />
                  </li>
                ))}
              </ul>
            </>
          )}
        </div>
      )}
      {judging.kind === 'failed' && (
        <p className="notice">The judge could not answer. {judging.why}</p>
      )}
      <div className="choices">
        {judging.kind === 'asking' && <span className="ask">Judging…</span>}
        {judging.kind === 'judged' && (
          <button
            onClick={() => onKeep(judging.mark, judge.model)}
            type="button"
          >
            Next
          </button>
        )}
        {judging.kind === 'failed' && (
          <button onClick={again} type="button">
            Ask the judge again
          </button>
        )}
        {judging.kind === 'by hand' && (
          <>
            <span className="ask">Your reasoning was</span>
            <button onClick={() => onKeep('sound')} type="button">
              Sound
            </button>
            <button onClick={() => onKeep('partial')} type="button">
              Partial
            </button>
            <button onClick={() => onKeep('wrong')} type="button">
              Wrong
            </button>
          </>
        )}
        {judging.kind !== 'judged' && (
          <button
            className={judging.kind === 'nothing' ? undefined : 'quiet'}
            onClick={() => onKeep('')}
            type="button"
          >
            {judging.kind === 'nothing' ? 'Next' : 'Skip'}
          </button>
        )}
        <button className="quiet leave" onClick={onLeave} type="button">
          Leave
        </button>
      </div>
    </div>
  );
}

function verdictedAt(
  revealed: Revealed | null,
  at: number,
  programs: number,
): Verdicted | null {
  if (revealed === null) {
    return null;
  }
  const shown = revealed.programs[at];
  return programs > 1 ? shown : { ...shown, claims: revealed.shared };
}

function Mark({ answered }: { answered: Answered }) {
  const judged = answered.exchange.judgement.verdict_correct;
  const [word, tone] =
    judged === true
      ? ['Right.', 'right']
      : judged === false
        ? ['Wrong.', 'wrong']
        : ['You held back.', 'held'];
  return (
    <p className={`mark ${tone}`}>
      {word} {outcome(answered.revealed)}
      <span className="points">{signed(answered.points)}</span>
    </p>
  );
}

function outcome(revealed: Revealed): string {
  const compiles = revealed.programs.findIndex((program) => program.compiles);
  if (revealed.programs.length < 2) {
    return compiles === 0 ? 'It compiles.' : 'The compiler rejects it.';
  }
  return compiles === 0
    ? 'The compiler accepts the first.'
    : 'The compiler accepts the second.';
}

function Question({
  phase,
  onReasoning,
  onAnswer,
  onGive,
  onKeep,
  onLeave,
}: {
  phase: Posed;
  onReasoning: (text: string) => void;
  onAnswer: (said: Said) => void;
  onGive: (why: string) => void;
  onKeep: (mark: string, markedBy?: string) => void;
  onLeave: () => void;
}) {
  const { live, next, shown } = phase;
  const answered = phase.kind === 'revealed';
  const asked = answered ? live.history.length : live.history.length + 1;
  const progress = live.knobs.practice
    ? `Case ${asked} of ${live.knobs.budget}`
    : `Case ${asked}`;
  const words = wordsFor(shown.length);
  const ordered =
    shown.length === 1 && next.prompt.seed % 2n === 1n
      ? [words[1], words[0]]
      : words;
  const revealed = phase.kind === 'revealed' ? phase.answered.revealed : null;
  return (
    <section className="question">
      <p className="progress">{progress}</p>
      {shown.length > 1 && !answered && (
        <p className="ask">
          The compiler accepts one of these two and rejects the other. Which one
          does it accept?
        </p>
      )}
      {!answered && next.teach != null && <Teach rule={next.teach} />}
      {phase.kind === 'revealed' && <Mark answered={phase.answered} />}
      {revealed !== null && revealed.difference !== '' && (
        <p className="difference">
          <Prose text={revealed.difference} />.
        </p>
      )}
      {shown.map((files, at) => (
        <Program
          files={files}
          key={files[0]?.source ?? at}
          label={labelOf(at, shown.length)}
          verdicted={verdictedAt(revealed, at, shown.length)}
        />
      ))}
      {phase.kind === 'asking' && (
        <>
          <div className="choices">
            {ordered.map(([said, label]) => (
              <button key={said} onClick={() => onAnswer(said)} type="button">
                {label}
              </button>
            ))}
            <button
              className="quiet"
              onClick={() => onAnswer('unsure')}
              type="button"
            >
              Not sure
            </button>
            <button className="quiet leave" onClick={onLeave} type="button">
              Leave
            </button>
          </div>
          <PointsRule points={pointsOf(live.knobs)} />
        </>
      )}
      {phase.kind === 'why' && (
        <>
          <label className="why">
            {shown.length > 1
              ? `You said the ${phase.said} compiles. Why does the ${failingOne(phase.said)} fail?`
              : 'Why does the compiler reject it?'}
            <textarea
              onChange={(e) => onReasoning(e.target.value)}
              placeholder="Which rule does it run into?"
              rows={3}
              value={phase.why}
            />
          </label>
          <div className="choices">
            <button
              disabled={phase.why.trim() === ''}
              onClick={() => onGive(phase.why)}
              type="button"
            >
              That is my reasoning
            </button>
            <button className="quiet" onClick={() => onGive('')} type="button">
              Skip the reason
            </button>
            <button className="quiet leave" onClick={onLeave} type="button">
              Leave
            </button>
          </div>
          <PointsRule points={pointsOf(live.knobs)} />
        </>
      )}
      {phase.kind === 'revealed' && (
        <Reveal
          onKeep={onKeep}
          onLeave={onLeave}
          reasoning={phase.why}
          revealed={phase.answered.revealed}
          said={phase.said}
        />
      )}
    </section>
  );
}

export default function App() {
  const [phase, setPhase] = useState<Phase>({ kind: 'home' });
  const [slots, setSlots] = useState<Slot[]>(() => readSlots(storage));
  const [ready, setReady] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);

  useEffect(() => {
    loadFormatter().then(
      () => setReady(true),
      (error: unknown) =>
        setNotice(`the formatter would not load: ${String(error)}`),
    );
  }, []);

  const store = useCallback((live: Live) => {
    writeSlot(storage, live.slot, saveOf(live));
    if (!storage.persisting) {
      setNotice(
        'This browser is not keeping sittings, so this one will not be here next time. It is safe to carry on, and the download at the end still works.',
      );
    }
    setSlots(readSlots(storage));
  }, []);

  const move = useCallback((doing: string, act: () => Phase) => {
    try {
      setPhase(act());
    } catch (error) {
      setPhase({ kind: 'broken', message: `${doing}: ${String(error)}` });
    }
  }, []);

  const home = useCallback(() => {
    setSlots(readSlots(storage));
    setPhase({ kind: 'home' });
  }, []);

  const begin = useCallback(
    (slot: number, chosen: Chosen) =>
      move('starting the sitting', () => {
        const live: Live = {
          full: chosen.full,
          history: [],
          knobs: knobsFrom(chosen.knobs),
          profile: freshProfile(),
          session: newSession(),
          slot,
        };
        store(live);
        return advance(live);
      }),
    [move, store],
  );

  const resume = useCallback(
    (slot: number, save: Save) =>
      move('resuming the sitting', () => advance(fromSave(slot, save))),
    [move],
  );

  const answer = useCallback(
    (said: Said, why: string) => {
      if (phase.kind !== 'asking' && phase.kind !== 'why') {
        return;
      }
      const { live, next, shown } = phase;
      move('answering', () => {
        const what = given(said, why, '');
        const answered = answerCase(
          live.profile,
          live.knobs,
          next.prompt.item,
          next.prompt.seed,
          what,
        );
        const after: Live = {
          ...live,
          history: [
            ...live.history,
            taken(next.prompt.item, next.prompt.seed, what),
          ],
          profile: answered.profile,
        };
        store(after);
        return {
          answered,
          kind: 'revealed',
          live: after,
          next,
          said,
          shown,
          why,
        };
      });
    },
    [phase, move, store],
  );

  const writing = useCallback((text: string) => {
    setPhase((was) => (was.kind === 'why' ? { ...was, why: text } : was));
  }, []);

  const give = useCallback(
    (why: string) => {
      if (phase.kind !== 'why') {
        return;
      }
      answer(phase.said, why);
    },
    [phase, answer],
  );

  const say = useCallback(
    (said: Said) => {
      if (phase.kind !== 'asking') {
        return;
      }
      const { live, next, shown } = phase;
      if (live.full && asksWhy(said, shown.length)) {
        setPhase({ kind: 'why', live, next, said, shown, why: '' });
        return;
      }
      answer(said, '');
    },
    [phase, answer],
  );

  const keep = useCallback(
    (mark: string, markedBy = '') => {
      if (phase.kind !== 'revealed') {
        return;
      }
      const { live, said } = phase;
      move('keeping the answer', () => {
        const last = live.history.at(-1);
        if (last === undefined) {
          throw new Error('nothing was answered');
        }
        const marked = taken(
          last.item,
          last.seed,
          given(said, phase.why, mark, markedBy),
        );
        const after: Live = {
          ...live,
          history: [...live.history.slice(0, -1), marked],
        };
        store(after);
        return advance(after);
      });
    },
    [phase, move, store],
  );

  const exportHistory = useCallback(
    (session: number, full: boolean, knobs: Knobs, history: Taken[]) => {
      try {
        download(
          `type-quiz-${session}.json`,
          transcriptJson(session, full, knobs, history),
        );
      } catch (error) {
        setNotice(`could not export the sitting: ${String(error)}`);
      }
    },
    [],
  );

  const exportSave = useCallback(
    (save: Save) => {
      const { knobs, history } = heldBy(save);
      exportHistory(save.session, save.full, knobs, history);
    },
    [exportHistory],
  );

  const reset = useCallback((slot: number) => {
    clearSlot(storage, slot);
    setSlots(readSlots(storage));
  }, []);

  return (
    <main className="shell">
      <header>
        <h1>BAML type-system quiz</h1>
        <p className="blurb">
          Every program below was generated from the rules in TYPE_SYSTEM.md and
          checked against the real compiler. Say whether it compiles, or that
          you are not sure.
        </p>
      </header>

      {notice !== null && <p className="notice">{notice}</p>}

      {phase.kind === 'home' && (
        <Home
          onExport={exportSave}
          onNew={(slot) => setPhase({ kind: 'setup', slot })}
          onReset={reset}
          onResume={resume}
          ready={ready}
          slots={slots}
        />
      )}

      {phase.kind === 'setup' && (
        <Setup
          onBack={home}
          onStart={(chosen) => begin(phase.slot, chosen)}
          ready={ready}
        />
      )}

      {(phase.kind === 'asking' ||
        phase.kind === 'why' ||
        phase.kind === 'revealed') && (
        <Question
          onAnswer={say}
          onGive={give}
          onKeep={keep}
          onLeave={home}
          onReasoning={writing}
          phase={phase}
        />
      )}

      {phase.kind === 'done' && (
        <section className="done">
          <h2>Done</h2>
          <Readout
            knobs={phase.live.knobs}
            profile={phase.live.profile}
            standing={phase.standing}
            starved={phase.starved}
          />
          <div className="choices">
            <button
              disabled={phase.live.history.length === 0}
              onClick={() =>
                exportHistory(
                  phase.live.session,
                  phase.live.full,
                  phase.live.knobs,
                  phase.live.history,
                )
              }
              type="button"
            >
              Download the sitting
            </button>
            <button className="quiet" onClick={home} type="button">
              Back to the slots
            </button>
          </div>
          <p className="note">
            The download is what <code>baml run review</code> reads back, case
            by case, to check every one of them against the compiler again.
          </p>
        </section>
      )}

      {phase.kind === 'broken' && (
        <section>
          <p className="notice">{phase.message}</p>
          <button className="quiet" onClick={home} type="button">
            Back to the slots
          </button>
        </section>
      )}
    </main>
  );
}

'use client';

import { type ReactNode, useEffect, useId, useRef, useState } from 'react';
import { Phase } from './phase';
import { leftVertically, useReducedMotion, useVisible } from './pinned';
import { ramp } from './scroll';

const CLOVER = 'var(--color-clover)';
const GREY = 'rgb(from var(--color-ink) r g b / 0.16)';

const HOURS = 72;
const ROLLOUT: [number, number][] = [
  [0, 0],
  [10, 0],
  [11.5, 0.1],
  [34, 0.1],
  [35.5, 0.5],
  [58, 0.5],
  [59.5, 1],
  [HOURS, 1],
];

function share(hour: number) {
  for (let i = 1; i < ROLLOUT.length; i++) {
    const [h1, s1] = ROLLOUT[i];
    if (hour <= h1) {
      const [h0, s0] = ROLLOUT[i - 1];
      return s0 + ((hour - h0) / (h1 - h0)) * (s1 - s0);
    }
  }
  return 1;
}

const CALLS_PER_HOUR = 4200;
const TOKENS = { input: 300, output: 5 };
const PRICE = { 'gpt-6-luna': [0.1, 0.5], 'gpt-6-sol': [2, 10] } as const;
const perCall = ([input, output]: readonly [number, number]) =>
  (TOKENS.input * input + TOKENS.output * output) / 1e6;
const LUNA = perCall(PRICE['gpt-6-luna']);
const SOL = perCall(PRICE['gpt-6-sol']);

function spend(from: number, to: number) {
  let total = 0;
  for (let h = from; h < to; h += 0.25) {
    const s = share(Math.min(h + 0.125, to));
    const dt = Math.min(0.25, to - h);
    total += CALLS_PER_HOUR * dt * (LUNA * (1 - s) + SOL * s);
  }
  return total;
}

const dollars = (v: number) =>
  v.toLocaleString('en-US', {
    currency: 'USD',
    maximumFractionDigits: 2,
    minimumFractionDigits: 2,
    style: 'currency',
  });
const per1k = (v: number) => `${dollars(v * 1000)} per 1k calls`;

const W = 720;
const H = 200;
const x = (hour: number) => (hour / HOURS) * W;
const y = (s: number) => H - s * H;

const EDGE = ROLLOUT.map(
  ([h, s], i) => `${i ? 'L' : 'M'}${x(h).toFixed(1)},${y(s).toFixed(1)}`,
).join('');

const STEPS = [
  { at: 11.5, hour: 22.75, label: '10%', share: 0.1 },
  { at: 35.5, hour: 46.75, label: '50%', share: 0.5 },
  { at: 59.5, hour: 65.75, label: '100%', share: 1 },
];

const DAYS = ['Mon', 'Tue', 'Wed'];

const MODELS = [
  {
    name: 'gpt-6-luna',
    note: `3.1% labelled other, ${per1k(LUNA)}`,
    swatch: GREY,
  },
  {
    name: 'gpt-6-sol',
    note: `0.3% labelled other, ${per1k(SOL)}`,
    swatch: CLOVER,
  },
];

function RolloutChart({ t }: { t: number }) {
  const now = Math.min(1, Math.max(0, t / 0.9)) * HOURS;
  const id = useId();

  return (
    <div className="p-5 md:p-6">
      <div className="flex flex-wrap gap-x-8 gap-y-2 text-[13px] md:text-[14px]">
        {MODELS.map((m) => (
          <p className="flex items-center gap-2.5" key={m.name}>
            <span
              className="size-2.5 rounded-[2px]"
              style={{ background: m.swatch }}
            />
            <span className="font-mono text-ink">{m.name}</span>
            <span className="text-muted">{m.note}</span>
          </p>
        ))}
      </div>

      <p className="sr-only">
        gpt-6-sol took 10% of classify's traffic on Monday, 50% on Tuesday, and
        100% on Wednesday, replacing gpt-6-luna. The three days cost{' '}
        {DAYS.map((_, i) => dollars(spend(i * 24, (i + 1) * 24))).join(', ')}.
      </p>
      <div
        aria-hidden
        className="mt-6 grid grid-cols-[auto_minmax(0,1fr)] gap-x-3"
      >
        <div className="relative w-8 h-44 font-mono text-[11px] text-muted">
          {['100%', '50%', '0'].map((label, i) => (
            <span
              className="absolute right-0 -translate-y-1/2"
              key={label}
              style={{ top: `${i * 50}%` }}
            >
              {label}
            </span>
          ))}
        </div>

        <div className="relative h-44">
          <svg
            aria-hidden="true"
            className="absolute inset-0 size-full"
            preserveAspectRatio="none"
            viewBox={`0 0 ${W} ${H}`}
          >
            <defs>
              <clipPath id={id}>
                <rect height={H} width={x(now)} />
              </clipPath>
            </defs>
            <g clipPath={`url(#${id})`}>
              <rect fill={GREY} height={H} width={W} />
              <path
                d={`${EDGE}L${W},${H}L0,${H}Z`}
                fill={CLOVER}
                opacity={0.55}
              />
              <path
                d={EDGE}
                fill="none"
                stroke="var(--color-raised)"
                strokeWidth={2}
                vectorEffect="non-scaling-stroke"
              />
            </g>
          </svg>

          {now > 0 && now < HOURS && (
            <span
              className="absolute inset-y-0 w-px bg-ink/40"
              style={{ left: `${(now / HOURS) * 100}%` }}
            />
          )}
          <span
            className="absolute left-3 top-3 font-mono text-[12px] md:text-[13px] text-ink"
            style={{ opacity: ramp(now, 0, 6) }}
          >
            gpt-6-luna
          </span>
          {STEPS.map((s) => (
            <span
              className="absolute -translate-x-1/2 font-mono text-[12px] md:text-[13px] text-ink"
              key={s.label}
              style={{
                bottom:
                  s.share === 1
                    ? undefined
                    : `calc(${s.share * 100}% + 0.4rem)`,
                left: `${(s.hour / HOURS) * 100}%`,
                opacity: ramp(now, s.at, s.at + 4),
                top: s.share === 1 ? '0.75rem' : undefined,
                transform: `translate(-50%, ${(1 - ramp(now, s.at, s.at + 4)) * 6}px)`,
              }}
            >
              {s.label}
            </span>
          ))}
        </div>

        <div />
        <div className="grid grid-cols-3 mt-2 font-mono text-[11px]">
          {DAYS.map((d, i) => {
            const start = i * 24;
            return (
              <div className="flex flex-col gap-1" key={d}>
                <span className="text-muted">{d}</span>
                <span
                  className="tabular-nums text-ink-2"
                  style={{ opacity: now > start ? 1 : 0 }}
                >
                  {dollars(spend(start, Math.min(now, start + 24)))}
                </span>
              </div>
            );
          })}
        </div>
      </div>
    </div>
  );
}

const RED = '#f85149';

const LANES = ['local', 'cloud-1', 'cloud-2'];
const DEMO = 'https://youtu.be/vAJA9iGXjcc';
const HOPS: [number, number, number][] = [
  [0, 0, 0.26],
  [1, 0.26, 0.5],
  [2, 0.5, 0.76],
  [0, 0.76, 1],
];
const FAILS = 1;
const GUTTER = '3.5rem';
const laneMiddle = (lane: number) => `${0.5 + lane * 1.5}rem`;

function Durable({ t }: { t: number }) {
  const now = Math.min(1, t / 0.9);
  const at = HOPS.findIndex(([, from, to]) => now >= from && now < to);
  const current = at === -1 ? HOPS.length - 1 : at;
  const done = now >= 1;
  const across = (x: number) => `calc(${GUTTER} + (100% - ${GUTTER}) * ${x})`;
  return (
    <div>
      <div className="relative space-y-2">
        {LANES.map((lane, i) => (
          <div className="flex items-center gap-2" key={lane}>
            <span
              className={`w-12 shrink-0 font-mono text-[11px] transition-colors duration-300 ${HOPS[current][0] === i && !done ? 'text-clover' : 'text-muted'}`}
            >
              {lane}
            </span>
            <div className="relative h-4 flex-1 rounded-[3px] bg-white/[0.04]">
              {HOPS.map(([lane2, from, to]) =>
                lane2 === i && now > from ? (
                  <span
                    className="absolute inset-y-0 rounded-[3px] bg-clover"
                    key={from}
                    style={{
                      backgroundColor:
                        lane2 === HOPS[FAILS][0] && now >= to ? RED : undefined,
                      left: `${from * 100}%`,
                      width: `${(Math.min(now, to) - from) * 100}%`,
                    }}
                  />
                ) : null,
              )}
            </div>
          </div>
        ))}
        {now >= HOPS[FAILS][2] && (
          <span
            className="absolute -translate-y-1/2 pl-1 font-mono text-[11px] font-semibold"
            style={{
              color: RED,
              left: across(HOPS[FAILS][2]),
              top: laneMiddle(HOPS[FAILS][0]),
            }}
          >
            ✗
          </span>
        )}
        {HOPS.slice(1).map(([lane, from], k) => {
          const prev = HOPS[k][0];
          if (now < from) return null;
          const top = Math.min(prev, lane);
          const span = Math.abs(lane - prev);
          return (
            <span key={from}>
              <span
                className="absolute w-px bg-clover/70"
                style={{
                  height: `${span * 1.5}rem`,
                  left: across(from),
                  top: laneMiddle(top),
                }}
              />
              <span
                className="absolute size-2 -translate-x-1/2 -translate-y-1/2 rotate-45 border border-black/40 bg-[#f5c451]"
                style={{ left: across(from), top: laneMiddle(prev) }}
              />
            </span>
          );
        })}
      </div>
      <p className="mt-3 font-mono text-[12px]">
        {done ? (
          <span className="text-clover">
            ✓ one run, finished: cloud-1 died, cloud-2 picked it up
          </span>
        ) : current === FAILS + 1 ? (
          <span style={{ color: RED }}>
            cloud-1 died, resuming on cloud-2 from the last snapshot
          </span>
        ) : (
          <span className="text-muted">
            running on {LANES[HOPS[current][0]]}…
          </span>
        )}
      </p>
      <a
        className="focus-ring group mt-3 flex items-center gap-3 rounded-lg border border-white/10 bg-white/[0.03] p-2 transition-colors hover:border-clover/50 hover:bg-white/[0.05]"
        href={DEMO}
        rel="noopener noreferrer"
        target="_blank"
      >
        <span className="grid size-8 shrink-0 place-items-center rounded-md bg-clover text-black transition-transform group-hover:scale-105">
          <svg aria-hidden="true" className="ml-0.5 size-4" viewBox="0 0 16 16">
            <path d="M4 2.5v11l9-5.5z" fill="currentColor" />
          </svg>
        </span>
        <span className="min-w-0">
          <span className="block text-[14px] text-head">
            Watch the proof of concept ✓
          </span>
          <span className="block font-mono text-[11px] text-muted">
            It works. BEP incoming to design it for reliability.
          </span>
        </span>
        <span className="ml-auto shrink-0 font-mono text-[12px] text-clover">
          ↗
        </span>
      </a>
    </div>
  );
}

const TESTED = 5;
const EVERY = 84;

function Dots({ count, lit }: { count: number; lit: number }) {
  return (
    <div className="grid w-fit grid-cols-[repeat(14,0.5rem)] gap-1">
      {Array.from({ length: count }, (_, i) => (
        <span
          className={`size-2 rounded-full transition-colors duration-200 ${i < lit ? 'bg-clover' : 'bg-white/10'}`}
          // biome-ignore lint/suspicious/noArrayIndexKey: a fixed drawing
          key={i}
        />
      ))}
    </div>
  );
}

function Verify({ t }: { t: number }) {
  const tests = Math.min(TESTED, Math.floor((t / 0.2) * TESTED));
  const proof = Math.min(
    EVERY,
    Math.floor(Math.max(0, (t - 0.2) / 0.6) * EVERY),
  );
  const done = proof >= EVERY;
  return (
    <div className="flex h-full flex-col gap-4">
      <div className="rounded-md border border-white/8 bg-white/[0.02] px-2.5 py-2 font-mono text-[12px] text-ink-2">
        <span className="text-clover">refund</span>(order) ≤ order.total
      </div>
      <div>
        <p className="mb-1.5 flex justify-between font-mono text-[11px] text-muted">
          <span>tests</span>
          <span>{TESTED} inputs</span>
        </p>
        <Dots count={TESTED} lit={tests} />
      </div>
      <div>
        <p className="mb-1.5 flex justify-between font-mono text-[11px] text-muted">
          <span>proof</span>
          <span>every input</span>
        </p>
        <Dots count={EVERY} lit={proof} />
      </div>
      <p className="mt-auto font-mono text-[11px]">
        {done ? (
          <span className="text-clover">✓ holds for every input</span>
        ) : (
          <span className="text-muted">checking…</span>
        )}
      </p>
    </div>
  );
}

// One benchmark on one machine (Apple M2 Max): quicksort on the native bench's quick-random input at
// 65,536 integers (seed 1729). Median per-job wall time of 20 trials; a second 20-trial run agreed within
// about 2%. BAML rows are built from the ahead-of-time Rust backend with native telemetry (#5240); the
// Rust, Go, Node and Python rows are line-for-line ports of the same BAML. Times are in microseconds.
// Tracing records each call, not each loop iteration, so it adds nothing measurable here; the "on" row
// is the highest level.
const SPEEDS: { lit?: boolean; name: string; time: number }[] = [
  { lit: true, name: 'BAML interpreted', time: 151_600 },
  { name: 'Python', time: 111_700 },
  { name: 'Node', time: 6560 },
  { lit: true, name: 'BAML compiled', time: 6070 },
  { lit: true, name: '↳ tracing on', time: 6080 },
  { name: 'Go', time: 4930 },
  { name: 'Rust', time: 4000 },
];

const AXIS = 7500;

const duration = (us: number) =>
  us >= 1000 ? `${(us / 1000).toPrecision(3)} ms` : `${us.toPrecision(3)} µs`;

function Native() {
  return (
    <div>
      <p className="mb-2 flex justify-between gap-3 font-mono text-[11px]">
        <span className="text-ink-2">
          quicksort, 65,536 random ints · run on Apple M2 Max
        </span>
        <span className="shrink-0 text-muted">shorter is better</span>
      </p>
      <div className="space-y-1">
        {SPEEDS.map((s) => {
          const off = s.time > AXIS;
          const lit = Boolean(s.lit);
          return (
            <div className="flex items-center gap-2" key={s.name}>
              <span
                className={`w-[7.5rem] shrink-0 whitespace-nowrap font-mono text-[11px] ${lit ? 'text-clover' : 'text-muted'}`}
              >
                {s.name}
              </span>
              <div className="relative h-2.5 flex-1 rounded-[3px] bg-white/[0.04]">
                <span
                  className={`absolute inset-y-0 left-0 rounded-[3px] ${lit ? 'bg-clover' : 'bg-white/30'}`}
                  style={{ width: `${Math.min(1, s.time / AXIS) * 100}%` }}
                />
                {off && (
                  <span className="absolute -inset-y-0.5 right-3 w-1.5 -skew-x-[20deg] bg-raised" />
                )}
              </div>
              <span
                className={`w-14 shrink-0 text-right font-mono text-[11px] tabular-nums ${lit ? 'text-clover' : 'text-ink-2'}`}
              >
                {duration(s.time)}
              </span>
            </div>
          );
        })}
      </div>
    </div>
  );
}

// What a sandbox costs, as one BAML task on the interpreter (M2 Max): about 13 µs to start and finish
// one, and about 31 KB to hold one parked. Shown as rounded-up bounds.
const SANDBOX_STATS: [string, string][] = [
  ['<20 µs', 'to start'],
  ['<50 KB', 'of memory'],
  ['Zero', 'infrastructure'],
];

const SANDBOX_CODE: [string, string?][][] = [
  [['let', 'k'], [' sb = sandbox.'], ['new', 'f'], ['(']],
  [['  max_memory = '], ['2 GB', 'n'], [',']],
  [['  deadline = '], ['30s', 'n'], [',']],
  [['  allow = [FsRead])']],
  [['sb.'], ['run', 'f'], ['(() -> '], ['agent', 'f'], ['(task))']],
];
const CODE_TONE: Record<string, string> = {
  c: 'text-muted',
  f: 'text-clover',
  k: 'text-ink-2',
  n: 'text-head',
};

const ATTEMPTS: { at: number; call: string; ok: boolean; result: string }[] = [
  { at: 0.12, call: 'fs.read("docs/faq.md")', ok: true, result: 'allowed' },
  { at: 0.3, call: 'http.get("pastebin.com")', ok: false, result: 'IoDenied' },
  { at: 0.52, call: 'spawn 50k tasks', ok: false, result: 'MemoryExceeded' },
];

function Sandbox({ t }: { t: number }) {
  const caught = t > 0.75;
  return (
    <div className="flex h-full flex-col gap-1.5">
      <pre className="rounded-md border border-dashed border-clover/60 px-3 py-2 font-mono text-[12px] leading-[1.4] text-body">
        {SANDBOX_CODE.map((runs, i) => (
          // biome-ignore lint/suspicious/noArrayIndexKey: the sample's lines never reorder.
          <span className="block whitespace-pre" key={i}>
            {runs.map(([text, tone], j) => (
              // biome-ignore lint/suspicious/noArrayIndexKey: a line's runs never reorder.
              <span className={tone ? CODE_TONE[tone] : undefined} key={j}>
                {text}
              </span>
            ))}
          </span>
        ))}
      </pre>
      <div className="space-y-1.5">
        {ATTEMPTS.map((a) => {
          const shown = t >= a.at;
          return (
            <div
              className="flex items-center justify-between gap-3 rounded-md border border-white/8 bg-white/[0.02] px-2.5 py-1.5 font-mono text-[11px] transition-opacity duration-300"
              key={a.call}
              style={{ opacity: shown ? 1 : 0.25 }}
            >
              <span className="truncate text-ink-2">{a.call}</span>
              <span
                className={`shrink-0 ${a.ok ? 'text-clover' : ''}`}
                style={a.ok ? undefined : { color: RED }}
              >
                {shown ? `${a.ok ? '✓' : '✗'} ${a.result}` : ''}
              </span>
            </div>
          );
        })}
      </div>
      <p className="mt-auto font-mono text-[11px]">
        {caught ? (
          <span className="text-clover">
            ✓ caught, your program keeps running
          </span>
        ) : (
          <span className="text-muted">agent running in the sandbox…</span>
        )}
      </p>
      <p className="border-t border-white/8 pt-2 text-[12px] leading-snug text-muted">
        For stateless code. Long-lived, stateful environments still need a
        traditional VM sandbox.
      </p>
    </div>
  );
}

const STAGE: Record<string, string> = {
  Designing: 'bg-white/50',
  'In progress': 'bg-clover',
  Proposed: 'bg-white/50',
  Prototype: 'bg-clover',
  Researching: 'border border-white/40',
};

const FEATURES: {
  bleed?: boolean;
  draw: (t: number) => ReactNode;
  ms: number;
  name: string;
  says: ReactNode;
  status?: {
    label: string;
    links?: { href: string; label: string }[];
    note?: string;
  };
  tile: string;
}[] = [
  {
    draw: () => <Native />,
    ms: 3800,
    name: 'Compiled to native',
    says: 'Interpret for instant builds. Compile for instant execution.',
    status: {
      label: 'In progress',
      links: [
        {
          href: 'https://github.com/BoundaryML/baml/pull/5218',
          label: 'PR #5218',
        },
      ],
    },
    tile: 'lg:col-span-7',
  },
  {
    draw: (t) => <Durable t={t} />,
    ms: 4600,
    name: 'Durable execution',
    says: 'Pause a run on one machine and pick it up on another.',
    status: {
      label: 'Prototype',
      links: [
        {
          href: 'https://github.com/BoundaryML/baml/pull/4956',
          label: 'PR #4956',
        },
      ],
    },
    tile: 'lg:col-span-5',
  },
  {
    draw: (t) => <Sandbox t={t} />,
    ms: 4200,
    name: 'Sandboxes',
    says: (
      <>
        Milliseconds are too slow, megabytes too big.
        <span className="mt-2 flex flex-wrap gap-2">
          {SANDBOX_STATS.map(([value, label]) => (
            <span
              className="flex flex-1 flex-col whitespace-nowrap"
              key={label}
            >
              <span className="font-display text-[20px] font-medium leading-none text-clover">
                {value}
              </span>
              <span className="mt-1 font-mono text-[11px] text-muted">
                {label}
              </span>
            </span>
          ))}
        </span>
      </>
    ),
    status: {
      label: 'Proposed',
      links: [
        { href: 'https://beps.boundaryml.com/beps/63', label: 'BEP-063' },
      ],
    },
    tile: 'lg:col-span-4',
  },
  {
    bleed: true,
    draw: (t) => <RolloutChart t={t} />,
    ms: 5200,
    name: 'Feature flags',
    says: 'Roll out experiments 100x faster than CI/CD.',
    status: { label: 'Designing' },
    tile: 'sm:col-span-2 lg:col-span-5',
  },
  {
    draw: (t) => <Verify t={t} />,
    ms: 4200,
    name: 'Formal verification',
    says: 'Prove a rule holds for every input, not just the ones you tested.',
    status: { label: 'Researching' },
    tile: 'lg:col-span-3',
  },
];

function Collage() {
  const ref = useRef<HTMLDivElement>(null);
  const dot = useRef<HTMLSpanElement>(null);
  const visible = useVisible(ref);
  const reduce = useReducedMotion();
  const [stage, setStage] = useState(0);
  const [held, setHeld] = useState(false);
  const [t, setT] = useState(1);
  const at = useRef(0);
  useEffect(() => {
    at.current = stage;
  }, [stage]);
  useEffect(() => {
    const el = dot.current;
    if (!el) return;
    if (!visible || held || reduce) {
      el.style.opacity = '0';
      setT(1);
      return;
    }
    let start = performance.now();
    let frame = 0;
    const tick = (now: number) => {
      let p = (now - start) / FEATURES[at.current].ms;
      if (p >= 1) {
        start = now;
        p = 0;
        at.current = (at.current + 1) % FEATURES.length;
        setStage(at.current);
      }
      setT(p);
      const x = (at.current + p) / FEATURES.length;
      const edge = Math.min(
        1,
        x * FEATURES.length * 4,
        (1 - x) * FEATURES.length * 4,
      );
      el.style.opacity = String(edge);
      el.style.transform = `translate3d(${x * 100}%, 0, 0)`;
      frame = requestAnimationFrame(tick);
    };
    frame = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(frame);
  }, [visible, held, reduce]);
  useEffect(() => {
    if (!visible) setHeld(false);
  }, [visible]);
  const pick = (i: number) => {
    setHeld(true);
    setStage(i);
    setT(1);
  };
  return (
    // A pick holds until the mouse leaves above or below or focus leaves the collage. Touch fires its leave before
    // the click, so it's left out, and a touch pick holds until the collage scrolls away.
    <div
      onBlur={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget)) setHeld(false);
      }}
      onPointerLeave={(e) => {
        if (e.pointerType === 'mouse' && leftVertically(e)) setHeld(false);
      }}
      ref={ref}
    >
      <ol
        className="grid gap-2"
        style={{
          gridTemplateColumns: `repeat(${FEATURES.length}, minmax(0, 1fr))`,
        }}
      >
        {FEATURES.map((f, i) => {
          const on = i === stage;
          return (
            <li className="min-w-0" key={f.name}>
              <button
                aria-current={on ? 'step' : undefined}
                aria-label={f.name}
                className="focus-ring flex w-full cursor-pointer items-start gap-2.5 rounded-lg py-1.5 pr-2 text-left transition-colors hover:bg-white/5"
                onClick={() => pick(i)}
                type="button"
              >
                <span
                  className={`grid size-7 shrink-0 place-items-center rounded-full border font-mono text-[13px] transition-colors ${on ? 'border-clover bg-clover text-black' : 'border-white/20 text-white/50'}`}
                >
                  {i + 1}
                </span>
                <span
                  className={`hidden pt-1 text-[14px] leading-snug transition-colors md:block ${on ? 'text-white' : 'text-white/50'}`}
                >
                  {f.name}
                </span>
              </button>
            </li>
          );
        })}
      </ol>
      <div
        aria-hidden
        className="relative mt-2 h-px overflow-x-clip bg-white/15"
      >
        <span
          className="absolute inset-x-0 top-0 block will-change-[transform,opacity]"
          ref={dot}
          style={{ opacity: 0 }}
        >
          <span className="absolute left-0 top-0 size-[7px] -translate-x-1/2 -translate-y-1/2 rounded-full bg-clover" />
        </span>
      </div>
      <div className="mt-6 grid gap-3 sm:grid-cols-2 lg:grid-cols-12">
        {FEATURES.map((f, i) => {
          const on = i === stage;
          return (
            <div
              className={`flex min-w-0 flex-col rounded-xl border bg-raised transition-[border-color,opacity] duration-300 ${f.tile} ${on ? 'border-clover/70 opacity-100' : 'border-rule opacity-60 hover:opacity-90'}`}
              key={f.name}
            >
              <div className="px-4 pt-4">
                {f.status && (
                  <p className="mb-2 pointer-coarse:mb-3 flex flex-wrap items-center gap-x-2 gap-y-1 font-mono text-[11px] uppercase tracking-wider">
                    <span className="flex items-center gap-1.5 text-ink-2">
                      <span
                        className={`size-1.5 rounded-full ${STAGE[f.status.label] ?? 'bg-white/30'}`}
                      />
                      {f.status.label}
                    </span>
                    {f.status.note && (
                      <span className="text-clover">{f.status.note}</span>
                    )}
                    {f.status.links?.map((l) => (
                      <a
                        // The link is 17px tall. On a touch screen its target grows to 39px: up
                        // through the card's top padding, and 6px down, which is where the
                        // title's target starts. Not the .tap overlay: that is centered, so it
                        // reached 14px down into the title and took taps meant for it.
                        className="focus-ring rounded-md normal-case tracking-normal text-clover hover:underline pointer-coarse:relative pointer-coarse:before:absolute pointer-coarse:before:inset-x-0 pointer-coarse:before:-top-4 pointer-coarse:before:-bottom-1.5 pointer-coarse:before:content-['']"
                        href={l.href}
                        key={l.href}
                        rel="noopener noreferrer"
                        target="_blank"
                      >
                        {l.label} ↗
                      </a>
                    ))}
                  </p>
                )}
                <button
                  className="focus-ring flex cursor-pointer items-center gap-2.5 whitespace-nowrap rounded-md text-left font-display text-[17px] font-medium text-head md:text-[18px] pointer-coarse:py-2 pointer-coarse:-mt-1.5 pointer-coarse:-mb-2"
                  onClick={() => pick(i)}
                  type="button"
                >
                  <span
                    className={`grid size-5 place-items-center rounded-full font-mono text-[11px] ${on ? 'bg-clover text-black' : 'border border-white/20 text-white/50'}`}
                  >
                    {i + 1}
                  </span>
                  {f.name}
                </button>
                <p className="mt-1 pl-[1.875rem] text-[14px] leading-snug text-ink-2">
                  {f.says}
                </p>
              </div>
              <div className={`flex-1 ${f.bleed ? '' : 'p-4'}`}>
                {f.draw(on ? t : 1)}
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}

export default function Improve() {
  return (
    <Phase
      heading="More things to look forward to."
      id="improve"
      name="Improve"
      soon
    >
      <Collage />
    </Phase>
  );
}

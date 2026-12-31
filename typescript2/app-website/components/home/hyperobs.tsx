'use client';

import {
  type CSSProperties,
  type ReactNode,
  useCallback,
  useEffect,
  useRef,
  useState,
} from 'react';
import { SiClaude, SiGithub } from 'react-icons/si';
import { section } from '@/components/home/analytics';
import { Highlight } from '@/components/home/code';
import { LAMB_PATHS } from '@/components/home/lamb';
import { Panel } from '@/components/home/phase';
import { Hyper, Played } from '@/components/home/pinned';
import { ramp } from '@/components/home/scroll';

type Kind = 'logic' | 'span' | 'metric' | 'hist' | 'log';
type Line = { at: number; d: number; d0?: number; k: Kind; s: string };

const TS: Line[] = [
  { at: 1, d: 0, k: 'span', s: 'const tracer = trace.getTracer("support");' },
  {
    at: 3,
    d: 0,
    k: 'metric',
    s: 'const replies = meter.createCounter("replies");',
  },
  {
    at: 3,
    d: 0,
    k: 'hist',
    s: 'const latency = meter.createHistogram("reply_ms");',
  },
  { at: 0, d: 0, k: 'logic', s: 'async function draftReply(ticket) {' },
  {
    at: 1,
    d: 1,
    k: 'span',
    s: 'return tracer.startActiveSpan("draftReply", async (span) => {',
  },
  { at: 3, d: 2, k: 'hist', s: 'const start = performance.now();' },
  { at: 2, d: 2, k: 'span', s: 'try {' },
  { at: 1, d: 3, k: 'span', s: 'span.setAttribute("ticket.id", ticket.id);' },
  {
    at: 0,
    d: 3,
    d0: 1,
    k: 'logic',
    s: 'const label = await classify(ticket);',
  },
  { at: 0, d: 3, d0: 1, k: 'logic', s: 'if (label === "Spam") return "";' },
  {
    at: 0,
    d: 3,
    d0: 1,
    k: 'logic',
    s: 'const reply = await writeReply(ticket, label);',
  },
  { at: 3, d: 3, k: 'metric', s: 'replies.add(1, { status: "ok" });' },
  {
    at: 4,
    d: 3,
    k: 'log',
    s: 'logger.info("drafted", { traceId: span.spanContext().traceId });',
  },
  { at: 0, d: 3, d0: 1, k: 'logic', s: 'return reply;' },
  { at: 2, d: 2, k: 'span', s: '} catch (err) {' },
  { at: 2, d: 3, k: 'span', s: 'span.recordException(err);' },
  {
    at: 2,
    d: 3,
    k: 'span',
    s: 'span.setStatus({ code: SpanStatusCode.ERROR });',
  },
  { at: 3, d: 3, k: 'metric', s: 'replies.add(1, { status: "error" });' },
  { at: 2, d: 3, k: 'span', s: 'throw err;' },
  { at: 2, d: 2, k: 'span', s: '} finally {' },
  { at: 3, d: 3, k: 'hist', s: 'latency.record(performance.now() - start);' },
  { at: 1, d: 3, k: 'span', s: 'span.end();' },
  { at: 2, d: 2, k: 'span', s: '}' },
  { at: 1, d: 1, k: 'span', s: '});' },
  { at: 0, d: 0, k: 'logic', s: '}' },
];

const BAML = [
  'function draft_reply(ticket: Ticket) -> string {',
  '    let label = classify(ticket);',
  '    match (label) {',
  '        Label.Spam => "",',
  '        _ => write_reply(ticket, label),',
  '    }',
  '}',
];

type Span = {
  depth: number;
  gc?: boolean;
  ms: number;
  name: string;
  start: number;
  auto?: boolean;
  kind?: string;
  step?: number;
};

const TOTAL = 1842;

const DEEP: Span[] = [
  { depth: 0, ms: 1842, name: 'draft_reply', start: 0 },
  { depth: 1, ms: 612.3, name: 'classify', start: 0.4 },
  { depth: 2, ms: 0.3, name: 'classify.render_prompt', start: 0.5 },
  { depth: 2, ms: 0.1, name: 'classify.build_request', start: 0.8 },
  { depth: 2, ms: 611.2, name: 'ai.Client.invoke', start: 0.9 },
  {
    depth: 3,
    ms: 610.8,
    name: 'POST api.openai.com/v1/chat/completions',
    start: 1.2,
  },
  { depth: 4, kind: '200', ms: 0, name: 'connection', start: 402 },
  { depth: 4, kind: 'event', ms: 0, name: 'data', start: 598 },
  { depth: 4, kind: 'event', ms: 0, name: 'end', start: 611 },
  { depth: 2, ms: 0.4, name: 'classify.parse', start: 612.1 },
  { depth: 1, ms: 1228.6, name: 'write_reply', start: 613.1 },
  { depth: 2, ms: 0.4, name: 'write_reply.render_prompt', start: 613.2 },
  { depth: 2, ms: 0.1, name: 'write_reply.build_request', start: 613.6 },
  { depth: 2, ms: 1227.4, name: 'ai.Client.invoke', start: 613.7 },
  {
    depth: 3,
    ms: 1227,
    name: 'POST api.openai.com/v1/chat/completions',
    start: 614,
  },
  { depth: 4, kind: '200', ms: 0, name: 'connection', start: 980 },
  { depth: 4, kind: 'event', ms: 0, name: 'data', start: 1100 },
  { depth: 4, kind: 'event', ms: 0, name: 'data', start: 1500 },
  { depth: 4, kind: 'event', ms: 0, name: 'end', start: 1840 },
  { depth: 2, ms: 0.5, name: 'write_reply.parse', start: 1841 },
  { depth: 0, gc: true, ms: 6.1, name: 'garbage collector', start: 1834 },
  {
    depth: 1,
    gc: true,
    kind: 'major',
    ms: 0,
    name: 'collection_level',
    start: 1834,
  },
  {
    depth: 1,
    gc: true,
    kind: '1,204',
    ms: 0,
    name: 'reclaimed_slots',
    start: 1834,
  },
  { depth: 1, gc: true, kind: '3,817', ms: 0, name: 'live_slots', start: 1834 },
  {
    depth: 1,
    gc: true,
    kind: '96 KB',
    ms: 0,
    name: 'live_payload_bytes',
    start: 1834,
  },
];

const DEEP_GROUPS = (() => {
  let group: string | null = null;
  return DEEP.map((s) => {
    if (s.gc) return null;
    if (s.depth === 0) {
      group = null;
      return s.name;
    }
    if (s.depth === 1) group = s.name;
    return group;
  });
})();
const BAML_GROUPS = [
  'draft_reply',
  'classify',
  null,
  null,
  'write_reply',
  null,
  'draft_reply',
];

const BUILT: Span[] = [
  { depth: 0, ms: 1842, name: 'draftReply', start: 0, step: 1 },
  { auto: true, depth: 1, ms: 611.4, name: 'http.post', start: 0.9, step: 0 },
  {
    auto: true,
    depth: 1,
    ms: 1227.2,
    name: 'http.post',
    start: 613.8,
    step: 0,
  },
  { depth: 1, kind: 'error', ms: 0, name: 'exception', start: 1841, step: 2 },
  { depth: 1, kind: 'counter', ms: 0, name: 'replies', start: 1841, step: 3 },
  {
    depth: 1,
    kind: 'histogram',
    ms: 0,
    name: 'reply_ms',
    start: 1842,
    step: 3,
  },
  { depth: 1, kind: 'log', ms: 0, name: 'drafted', start: 1841, step: 4 },
];

const ROW = 'var(--r)';

const TS_TOKENS =
  /("[^"]*"|\b(?:const|async|function|return|await|try|catch|finally|throw|if)\b|\b\w+(?=\())/;
const TS_KEYWORD =
  /^(const|async|function|return|await|try|catch|finally|throw|if)$/;

function TsText({ line, tracing }: { line: string; tracing?: boolean }) {
  const [string, keyword, call] = tracing
    ? ['text-[#efd9a4]', 'text-[#f7c548]', 'text-[#fff3d1]']
    : ['text-(--color-pasture-200)', 'text-clover', 'text-white'];
  return (
    <>
      {line.split(TS_TOKENS).map((part, i) => {
        const key = `${i}-${part}`;
        if (i % 2 === 0) return <span key={key}>{part}</span>;
        const tone = part.startsWith('"')
          ? string
          : TS_KEYWORD.test(part)
            ? keyword
            : call;
        return (
          <span className={tone} key={key}>
            {part}
          </span>
        );
      })}
    </>
  );
}

function TsCode({ level }: { level: number }) {
  return (
    <div className="code-pane py-3 font-mono text-[12.5px] text-[#BDBDC4]">
      <div
        className="w-max min-w-full max-md:min-h-[calc(var(--r)_*_var(--rows))]"
        style={{ '--rows': TS.length } as CSSProperties}
      >
        {TS.map((l, i) => {
          const shown = l.at === 0 ? 1 : ramp(level, l.at - 1, l.at);
          const indent = level > 0.5 ? l.d : (l.d0 ?? l.d);
          return (
            <div
              className={`flex items-center overflow-hidden whitespace-pre px-4 transition-[padding] duration-300 ${l.k === 'logic' ? 'text-white' : 'bg-[#f5c451]/12 text-[#c9ab68]'}`}
              // biome-ignore lint/suspicious/noArrayIndexKey: fixed listing
              key={i}
              style={{
                height: `calc(${ROW} * ${shown})`,
                opacity: shown,
                paddingLeft: `calc(1rem + ${indent * 2}ch)`,
              }}
            >
              <TsText line={l.s} tracing={l.k !== 'logic'} />
            </div>
          );
        })}
      </div>
    </div>
  );
}

type Hover = { hot: string | null; onHot: (group: string | null) => void };

const dim = (hot: string | null, group: string | null) =>
  hot !== null && group !== hot ? 0.35 : 1;

function BamlCode({ hot, onHot }: Hover) {
  return (
    <div className="code-pane py-3 font-mono text-[12.5px] text-[#BDBDC4]">
      <div className="w-max min-w-full">
        {BAML.map((l, i) => {
          const group = BAML_GROUPS[i];
          return (
            <div
              className={`flex items-center whitespace-pre px-4 text-white transition-[background-color,opacity] duration-150 ${hot !== null && group === hot ? 'bg-clover/14' : ''}`}
              key={l}
              onMouseEnter={() => onHot(group)}
              onMouseLeave={() => onHot(null)}
              style={{ height: ROW, opacity: dim(hot, group) }}
            >
              <span>
                <Highlight line={l} />
              </span>
            </div>
          );
        })}
      </div>
    </div>
  );
}

function Waterfall({
  groups,
  hover,
  rows,
  shown = rows.length,
  steps,
}: {
  groups?: (string | null)[];
  hover?: Hover;
  rows: Span[];
  shown?: number;
  steps?: number;
}) {
  return (
    <div className="py-3 px-4 font-mono text-[12px]">
      {rows.map((s, i) => {
        const on =
          steps !== undefined && s.step !== undefined
            ? ramp(steps, s.step - 1, s.step)
            : Math.min(1, Math.max(0, shown - i));
        const group = groups?.[i] ?? null;
        const hot = hover?.hot ?? null;
        return (
          <div
            className={`-mx-2 grid grid-cols-[minmax(0,52%)_minmax(0,1fr)_64px] gap-x-3 items-center overflow-hidden rounded-[3px] px-2 transition-[background-color,opacity] duration-150 ${hot !== null && group === hot ? 'bg-white/8' : ''}`}
            key={`${s.name}-${s.start}`}
            onMouseEnter={hover && (() => hover.onHot(group))}
            onMouseLeave={hover && (() => hover.onHot(null))}
            style={{
              height: `calc(${ROW} * ${on})`,
              opacity: on * dim(hot, group),
            }}
          >
            <span
              className={`truncate ${s.gc ? 'text-white/45' : 'text-white/80'}`}
              style={{ paddingLeft: `${s.depth}ch` }}
            >
              {s.name}
              {s.auto && <span className="text-white/35"> auto</span>}
            </span>
            <span className="relative h-full">
              <span
                className={`absolute top-[5px] bottom-[5px] rounded-[2px] ${s.gc ? 'bg-white/25' : s.depth === 0 ? 'bg-clover' : 'bg-clover/60'}`}
                style={{
                  left: `${(s.start / TOTAL) * 100}%`,
                  minWidth: 3,
                  width: `${(s.ms / TOTAL) * 100}%`,
                }}
              />
            </span>
            <span className="text-right tabular-nums text-white/45">
              {s.kind ?? `${s.ms.toFixed(1)}ms`}
            </span>
          </div>
        );
      })}
    </div>
  );
}

const STEP_GAP = 0.28;
const STEP_LEN = 0.18;

function stepsDone(p: number) {
  return [0, 1, 2].reduce(
    (sum, i) =>
      sum + ramp(p, 0.1 + i * STEP_GAP, 0.1 + i * STEP_GAP + STEP_LEN),
    1,
  );
}

function FilePanel({
  children,
  file,
  lines,
  logo,
}: {
  children: ReactNode;
  file: string;
  lines: number;
  logo: ReactNode;
}) {
  return (
    <figure className="rounded-xl overflow-hidden border border-rule bg-raised">
      <figcaption className="v4-caption h-10 flex items-center gap-2.5 px-4 border-b border-rule text-ink-2">
        {logo}
        {file}
        <span className="ml-auto tabular-nums text-head">{lines} lines</span>
      </figcaption>
      {children}
    </figure>
  );
}

const SIDE_ROWS = TS.length + BUILT.length;
if (BAML.length + DEEP.length !== SIDE_ROWS) {
  throw new Error(
    'The two sides of the build must have the same number of rows.',
  );
}

function HyperSide() {
  const [hot, setHot] = useState<string | null>(null);
  return (
    <div className="min-w-0">
      <p className="v4-h3">
        <Hyper>Hyperobservability</Hyper>
      </p>
      <p className="mt-1 mb-4 text-[20px] text-ink-2">No work, more data.</p>
      <FilePanel
        file="support.baml"
        lines={BAML.length}
        logo={
          <svg
            aria-hidden="true"
            className="h-[20px] w-auto text-clover"
            fill="currentColor"
            viewBox="0 0 356 422"
          >
            {LAMB_PATHS.map((d) => (
              <path d={d} key={d} />
            ))}
          </svg>
        }
      >
        <BamlCode hot={hot} onHot={setHot} />
      </FilePanel>
      <Panel className="mt-3" title="what you get">
        <Waterfall
          groups={DEEP_GROUPS}
          hover={{ hot, onHot: setHot }}
          rows={DEEP}
        />
      </Panel>
    </div>
  );
}

function SideBySide() {
  return (
    <Played line={0.45} linear ms={6500}>
      {(p) => {
        const steps = stepsDone(p);
        const lines = Math.round(
          TS.reduce(
            (sum, l) => sum + (l.at === 0 ? 1 : ramp(steps, l.at - 1, l.at)),
            0,
          ),
        );
        return (
          <div
            className="grid md:grid-cols-2 gap-6 items-start"
            style={
              {
                '--r': `clamp(13px, calc((100vh - 335px) / ${SIDE_ROWS}), 18px)`,
              } as CSSProperties
            }
          >
            <div className="min-w-0">
              <p className="v4-h3 text-head">Observability</p>
              <p className="mt-1 mb-4 text-[20px] text-ink-2">
                More work, less data.
              </p>
              <FilePanel
                file="support.ts"
                lines={lines}
                logo={
                  // biome-ignore lint/performance/noImgElement: a tiny static svg
                  <img
                    alt=""
                    className="size-[18px]"
                    height={18}
                    src="/logos/typescript.svg"
                    width={18}
                  />
                }
              >
                <TsCode level={steps} />
              </FilePanel>
              <Panel className="mt-3" title="what you get">
                <div
                  className="max-md:min-h-[calc(var(--r)_*_var(--rows)_+_1.5rem)]"
                  style={{ '--rows': BUILT.length } as CSSProperties}
                >
                  <Waterfall rows={BUILT} steps={steps} />
                </div>
              </Panel>
            </div>
            <HyperSide />
          </div>
        );
      }}
    </Played>
  );
}

export function SideName({ lit }: { lit?: boolean }) {
  return lit ? (
    <p className="v4-h3">
      <Hyper>Hyperobservability</Hyper>
    </p>
  ) : (
    <p className="v4-h3 text-head">Observability</p>
  );
}

const FIRST_DATE = 2;

export type Msg = [
  from: string,
  time: string,
  text: string,
  opts?: { decides?: boolean; pr?: PullRequest; react?: string },
];

export type PullRequest = {
  additions: number;
  deletions: number;
  files: number;
  number: number;
  repo: string;
  title: string;
};

const TRACING_PR: PullRequest = {
  additions: 52,
  deletions: 2,
  files: 3,
  number: 1287,
  repo: 'acme/support-agent',
  title: 'Trace issue_refund and its retries',
};

export type ThreadDay = { day: number; hyper: Msg[]; obs: Msg[] };

const DECIDES = { decides: true };

const THREAD: ThreadDay[] = [
  {
    day: 0,
    hyper: [
      [
        'Vaibhav',
        '6:12 PM',
        '@claude the support agent refunded a customer twice. How?',
      ],
      [
        'Claude',
        '6:13 PM',
        'The model called the `issue_refund` tool once. The AI part is fine.',
      ],
      [
        'Claude',
        '6:13 PM',
        'Inside the tool, `POST /refunds` took 31s. The client retried at 30s, and both went through.',
      ],
      [
        'Claude',
        '6:14 PM',
        'Same thing hit 23 customers since October 3. $4,180 in all.',
      ],
      [
        'Vaibhav',
        '6:15 PM',
        'Make refunds idempotent, then email those 23 👍',
        DECIDES,
      ],
      [
        'Claude',
        '8:40 PM',
        'Fix is through CI and deployed. Emailed all 23 customers.',
      ],
    ],
    obs: [
      [
        'Vaibhav',
        '6:12 PM',
        '@claude the support agent refunded a customer twice. How?',
      ],
      [
        'Claude',
        '6:13 PM',
        'The LLM trace shows one issue_refund tool call. Inside the tool, nothing is traced.',
      ],
      ['Claude', '6:14 PM', "I'll add tracing inside the tool."],
    ],
  },
  {
    day: 1,
    hyper: [],
    obs: [
      [
        'Claude',
        '9:21 AM',
        'Opened a PR to trace refunds.',
        { pr: TRACING_PR },
      ],
      ['Claude', '10:40 AM', 'Merged. Waiting for another double refund ⏳'],
    ],
  },
  {
    day: 4,
    hyper: [],
    obs: [
      ['Vaibhav', '2:05 PM', 'Finance found two more 😬'],
      [
        'Claude',
        '2:09 PM',
        "Checked the traces: no new double refunds since Tuesday. Finance's two must be older, from before we traced. Still waiting ⏳",
      ],
    ],
  },
  {
    day: 8,
    hyper: [],
    obs: [
      [
        'Claude',
        '9:40 AM',
        'Caught one. Inside `issue_refund`, `POST /refunds` took 31s. The client retried at 30s.',
      ],
      ['Vaibhav', '9:45 AM', 'How many customers did it hit before this?'],
      [
        'Claude',
        '9:46 AM',
        "Can't tell. We weren't recording then. Finance would have to dig through the payment records.",
      ],
      [
        'Vaibhav',
        '9:52 AM',
        'Make refunds idempotent, and ask finance who else got two 👍',
        DECIDES,
      ],
      [
        'Claude',
        '12:20 PM',
        'Fix is through CI and deployed. Finance is still working on the list.',
      ],
    ],
  },
];

const THREAD_DAYS = 9.2;
const HYPER_DAY = 1.2;

const dayNumber = (day: number) => Math.max(1, Math.floor(day - 0.3) + 1);

export type Skin = 'slack' | 'teams';

const FULL_DAYS = [
  'Monday',
  'Tuesday',
  'Wednesday',
  'Thursday',
  'Friday',
  'Saturday',
  'Sunday',
];

export type ChatItem = { when: number } & (
  | { kind: 'date'; label: string }
  | {
      decides: boolean;
      from: string;
      kind: 'msg';
      long: boolean;
      pr?: PullRequest;
      react?: string;
      text: string;
      time: string;
    }
);

export function chatItems(thread: ThreadDay[], lit: boolean): ChatItem[] {
  return thread.flatMap((r): ChatItem[] => {
    const msgs = lit ? r.hyper : r.obs;
    if (msgs.length === 0) return [];
    const date: ChatItem = {
      kind: 'date',
      label: `${FULL_DAYS[r.day % 7]}, November ${FIRST_DATE + r.day}`,
      when: r.day,
    };
    return [
      date,
      ...msgs.map(
        ([from, time, text, opts], i): ChatItem => ({
          decides: opts?.decides === true,
          from,
          kind: 'msg',
          long: text.length > 32,
          pr: opts?.pr,
          react: opts?.react,
          text,
          time,
          when: r.day + 0.15 + (i * 0.75) / msgs.length,
        }),
      ),
    ];
  });
}

const CHATS = { hyper: chatItems(THREAD, true), obs: chatItems(THREAD, false) };

const PEOPLE: Record<string, { photo: string; x: string }> = {
  Vaibhav: { photo: '/profile-vbv.jpeg', x: 'https://x.com/vaibcode' },
};

const isApp = (from: string) => !PEOPLE[from];

function Avatar({ from, round }: { from: string; round: boolean }) {
  if (isApp(from)) {
    return (
      <span
        aria-hidden
        className={`grid size-[36px] shrink-0 place-items-center bg-[#D97757] text-[20px] text-white ${round ? 'rounded-full' : 'rounded-[7px]'}`}
      >
        <SiClaude />
      </span>
    );
  }
  return (
    <a
      aria-label={`${from} on X`}
      className="shrink-0"
      href={PEOPLE[from].x}
      rel="noopener noreferrer"
      target="_blank"
    >
      {/* biome-ignore lint/performance/noImgElement: a small static avatar */}
      <img
        alt=""
        className={`size-[36px] object-cover object-[50%_30%] ${round ? 'rounded-full' : 'rounded-[7px]'}`}
        height={36}
        src={PEOPLE[from].photo}
        width={36}
      />
    </a>
  );
}

const GOLD = '#F5C542';

function Star({ size = 15 }: { size?: number }) {
  return (
    <svg aria-hidden="true" height={size} viewBox="0 0 24 24" width={size}>
      <path
        d="M12 2.5l2.9 6.2 6.800.8-5 4.700 1.300 6.800-6-3.400-6 3.400 1.300-6.800-5-4.700 6.800-.8z"
        fill={GOLD}
      />
    </svg>
  );
}

const SPARKS = [-60, -25, 15, 55, 100, 140, 200, 250, 300];

function DecisionTag({ on }: { on: boolean }) {
  return (
    <span
      className={`relative shrink-0 inline-flex items-center gap-1.5 rounded-full border px-2.5 py-0.5 text-[13px] font-semibold text-white ${on ? 'decision-pop' : 'scale-[0.4] opacity-0'}`}
      style={{
        background: 'rgb(245 197 66 / 0.16)',
        borderColor: 'rgb(245 197 66 / 0.6)',
      }}
    >
      <Star />
      Decision
      {on &&
        SPARKS.map((deg) => {
          const a = (deg * Math.PI) / 180;
          return (
            <span
              className="decision-spark absolute left-[14px] top-1/2 -mt-[5px] -ml-[5px]"
              key={deg}
              style={
                {
                  '--dx': `${Math.cos(a) * 48}px`,
                  '--dy': `${Math.sin(a) * 48}px`,
                } as CSSProperties
              }
            >
              <Star size={10} />
            </span>
          );
        })}
    </span>
  );
}

function Reaction({ react }: { react: string }) {
  return (
    <span className="shrink-0 rounded-full border border-white/15 bg-white/8 px-2 text-[12px] leading-[20px] text-white/80">
      {react}
    </span>
  );
}

function Mentions({ text }: { text: string }) {
  return (
    <>
      {text.split(/(@claude|`[^`]+`)/).map((part, i) =>
        part.startsWith('`') ? (
          <code
            className="rounded-[3px] border border-white/10 bg-white/[0.06] px-1 font-mono text-[0.88em] text-[#e8912d]"
            // biome-ignore lint/suspicious/noArrayIndexKey: a fixed split of one string
            key={i}
          >
            {part.slice(1, -1)}
          </code>
        ) : part === '@claude' ? (
          <span
            className="rounded-[3px] bg-[#1d9bd1]/20 px-0.5 font-medium text-[#4fb6e8]"
            // biome-ignore lint/suspicious/noArrayIndexKey: a fixed split of one string
            key={i}
          >
            {part}
          </span>
        ) : (
          part
        ),
      )}
    </>
  );
}

function PrCard({ pr }: { pr: PullRequest }) {
  return (
    <span className="mt-1.5 flex max-w-[22rem] gap-2.5 rounded-[4px] border-l-[3px] border-white/20 bg-white/[0.04] py-1.5 pr-3 pl-2.5 text-left">
      <SiGithub
        aria-hidden="true"
        className="mt-0.5 shrink-0 text-[15px] text-white/80"
      />
      <span className="min-w-0 leading-[1.35]">
        <span className="block truncate text-[12px] text-white/50">
          {pr.repo}
        </span>
        <span className="block truncate text-[13px] font-semibold text-[#4fb6e8]">
          #{pr.number} {pr.title}
        </span>
        <span className="mt-0.5 flex items-center gap-2 text-[12px]">
          <span className="rounded-full bg-[#238636] px-1.5 font-medium text-white">
            Open
          </span>
          <span className="font-mono text-[#3fb950]">+{pr.additions}</span>
          <span className="font-mono text-[#f85149]">−{pr.deletions}</span>
          <span className="text-white/50">{pr.files} files</span>
        </span>
      </span>
    </span>
  );
}

const PR_H = 70;
const LINE_H = 20;
const MSG_H = 56;
const REACTION_H = 28;
const DATE_H = 40;

function ChatMessage({
  item,
  on,
  skin,
}: {
  item: Extract<ChatItem, { kind: 'msg' }>;
  on: boolean;
  skin: Skin;
}) {
  const { decides, from, pr, react, text, time } = item;
  if (skin === 'slack') {
    return (
      <div
        className={`flex items-start gap-3 h-full px-4 pt-[7px] border-l-[3px] ${decides ? 'border-clover bg-clover/20' : 'border-transparent'}`}
      >
        <Avatar from={from} round={false} />
        <div className="min-w-0 leading-[1.35]">
          <p className="text-[15px]">
            {isApp(from) ? (
              <>
                <b className="font-bold text-white">{from}</b>
                <span className="ml-1.5 rounded-[3px] bg-white/10 px-1 py-px align-[1px] text-[10px] font-semibold text-white/60">
                  APP
                </span>
              </>
            ) : (
              <a
                className="font-bold text-white hover:underline"
                href={PEOPLE[from].x}
                rel="noopener noreferrer"
                target="_blank"
              >
                {from}
              </a>
            )}
            <span className="ml-2 text-[12px] text-white/40">{time}</span>
          </p>
          <p
            className={`line-clamp-2 text-[13px] sm:text-[15px] ${decides ? 'font-medium text-white' : 'text-[#d1d2d3]'}`}
          >
            <Mentions text={text} />
          </p>
          {pr && <PrCard pr={pr} />}
          {react && (
            <p className="mt-1.5">
              <Reaction react={react} />
            </p>
          )}
        </div>
        {decides && (
          <span className="ml-auto self-center -mt-[7px]">
            <DecisionTag on={on} />
          </span>
        )}
      </div>
    );
  }
  const sam = from === 'Vaibhav';
  return (
    <div
      className={`flex items-center gap-2.5 h-full px-4 ${sam ? 'justify-end' : ''}`}
    >
      {!sam && <Avatar from={from} round />}
      {decides && sam && <DecisionTag on={on} />}
      <div
        className={`min-w-0 flex flex-col gap-1 ${sam ? 'items-end' : 'items-start'}`}
      >
        <div
          className={`min-w-0 rounded-md px-3 py-1 leading-[1.35] ${decides ? 'bg-clover text-black' : sam ? 'bg-[#444791] text-white/90' : 'bg-[#333] text-white/90'}`}
        >
          <p
            className={`text-[12px] ${decides ? 'text-black/60' : 'text-white/50'}`}
          >
            {from} {time}
          </p>
          <p
            className={`line-clamp-2 text-[13px] sm:text-[15px] ${decides ? 'font-medium' : ''}`}
          >
            <Mentions text={text} />
          </p>
        </div>
        {pr && <PrCard pr={pr} />}
        {react && <Reaction react={react} />}
      </div>
      {decides && !sam && <DecisionTag on={on} />}
      {sam && <Avatar from={from} round />}
    </div>
  );
}

function fullHeight(item: ChatItem) {
  return item.kind === 'date'
    ? DATE_H
    : MSG_H +
        (item.long ? LINE_H : 0) +
        (item.react ? REACTION_H : 0) +
        (item.pr ? PR_H : 0);
}

const arrived = (day: number, item: ChatItem) => day >= item.when + 0.05;

export function ChatWindow({
  day,
  height = 'h-[clamp(330px,calc(100vh-300px),580px)]',
  items,
  skin,
}: {
  day: number;
  height?: string;
  items: ChatItem[];
  skin: Skin;
}) {
  const slack = skin === 'slack';
  return (
    <div
      className={`flex overflow-hidden rounded-lg border border-white/10 ${slack ? 'bg-[#1a1d21]' : 'bg-[#1f1f1f]'}`}
    >
      <div
        className={`w-[36px] shrink-0 flex justify-center py-3 ${slack ? 'bg-[#3f0e40]' : 'bg-[#141414]'}`}
      >
        <span
          className={`size-[20px] rounded-[5px] ${slack ? 'bg-white/30' : 'bg-[#7f85f5]'}`}
        />
      </div>
      <div className="min-w-0 flex-1 flex flex-col">
        <div
          className={`h-11 shrink-0 flex items-center gap-3 px-4 border-b border-white/10 ${slack ? '' : 'bg-[#292929]'}`}
        >
          <b className="text-[15px] font-bold text-white">
            {slack ? '# support' : 'Support'}
          </b>
          <span className="ml-auto font-mono text-[13px] tabular-nums text-white/55">
            day {dayNumber(day)}
          </span>
        </div>
        <div className={`relative ${height} overflow-hidden`}>
          <div
            className="absolute inset-x-0 bottom-0 will-change-transform transition-transform duration-500 ease-[cubic-bezier(0.22,1,0.36,1)] motion-reduce:transition-none"
            style={{
              transform: `translate3d(0, ${items.reduce((sum, item) => sum + (arrived(day, item) ? 0 : fullHeight(item)), 0)}px, 0)`,
            }}
          >
            {items.map((item) => {
              const on = arrived(day, item);
              return (
                <div
                  className="will-change-[opacity,transform] transition-[opacity,transform] delay-100 duration-400 ease-out motion-reduce:transition-none"
                  // Not arrived yet: out of the tab order and the accessibility tree, so keyboard
                  // focus can't scroll it into view early and screen readers don't read ahead.
                  inert={!on}
                  key={`${item.when}-${item.kind}`}
                  style={{
                    height: fullHeight(item),
                    opacity: on ? 1 : 0,
                    transform: `translate3d(0, ${on ? 0 : 10}px, 0)`,
                  }}
                >
                  {item.kind === 'date' ? (
                    <p className="flex h-full items-center justify-center text-[12px] font-medium text-white/50">
                      {item.label}
                    </p>
                  ) : (
                    <ChatMessage item={item} on={on} skin={skin} />
                  )}
                </div>
              );
            })}
          </div>
        </div>
        <div className="p-2.5">
          <p
            className={`flex h-[34px] items-center px-3 text-[14px] text-white/40 ${slack ? 'rounded-lg border border-white/20' : 'rounded-sm bg-[#333] border-b-2 border-[#7f85f5]'}`}
          >
            {slack ? 'Message #support' : 'Type a message'}
          </p>
        </div>
      </div>
    </div>
  );
}

type TimelineEvent = {
  at: number;
  end?: boolean;
  kind: 'event' | 'answer' | 'shipped';
  label: string;
  pos?: number;
  side: 'above' | 'below';
  sub?: string;
};

type Wait = {
  count?: boolean;
  from: number;
  label: string;
  open?: boolean;
  sub?: string;
  to: number;
};

const LANES: Record<'hyper' | 'obs', TimelineEvent[]> = {
  hyper: [
    {
      at: 0.65,
      kind: 'answer',
      label: 'Answered in 3 minutes',
      pos: 0.15,
      side: 'above',
      sub: 'Decided: make refunds idempotent',
    },
    {
      at: 0.78,
      kind: 'shipped',
      label: 'Fix shipped after CI, 8:40 PM',
      pos: 0.5,
      side: 'below',
      sub: 'All 23 customers emailed',
    },
  ],
  obs: [
    {
      at: 0.4,
      kind: 'event',
      label: 'Asked',
      pos: 0.15,
      side: 'above',
      sub: 'Inside the tool isn’t traced',
    },
    {
      at: 1.53,
      kind: 'event',
      label: 'Tracing merged',
      side: 'below',
      sub: 'Now wait for a repeat',
    },
    {
      at: 4.4,
      kind: 'event',
      label: 'Finance finds 2 more',
      side: 'above',
      sub: 'From before the tracing',
    },
    {
      at: 8.6,
      end: true,
      kind: 'answer',
      label: 'Caught one',
      pos: 8.25,
      side: 'above',
      sub: 'Decided: make refunds idempotent',
    },
    {
      at: 8.75,
      end: true,
      kind: 'shipped',
      label: 'Fix shipped after CI, 12:20 PM',
      pos: 8.6,
      side: 'below',
      sub: 'Customers not emailed',
    },
  ],
};

const WAITS: Wait[] = [
  { count: true, from: 1.53, label: 'Waiting for data', to: 8.25 },
  {
    from: 8.85,
    label: 'Waiting on finance',
    open: true,
    sub: 'to identify the rest of the customers',
    to: 11,
  },
];

const SPAN = 11;
const PLAY_MS = 24000;
const WEEKDAYS = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];
const AMBER = '#f5c451';
const CLOVER = 'var(--color-clover, #8be39b)';
const LABEL_W = '11rem';

const posOf = (e: TimelineEvent) => e.pos ?? e.at;
const at = (x: number) => `${(Math.max(0, Math.min(x, SPAN)) / SPAN) * 100}%`;

function WaitBand({ day, w }: { day: number; w: Wait }) {
  if (day <= w.from) return null;
  const until = Math.min(day, w.to);
  const n = Math.max(1, Math.round(until - w.from));
  return (
    <div
      className={`absolute inset-y-2.5 rounded-lg border border-[#f5c451]/40 ${w.open ? 'rounded-r-none border-r-0' : ''}`}
      style={{
        background:
          'repeating-linear-gradient(135deg, rgb(245 196 81 / 0.14) 0 7px, rgb(245 196 81 / 0.05) 7px 14px)',
        left: at(w.from),
        width: at(until - w.from),
      }}
    >
      {(until - w.from > 0.6 || w.open) && (
        <span className="absolute top-2.5 left-2.5 flex flex-col items-start gap-1">
          <span
            className="whitespace-nowrap rounded-full px-2.5 py-0.5 text-[11.5px] font-semibold text-black"
            style={{ background: AMBER }}
          >
            {w.label}
            {w.count && `: ${n} ${n === 1 ? 'day' : 'days'}`}
          </span>
          {w.sub && (
            <span
              className="w-[8.5rem] text-[11.5px] leading-snug"
              style={{ color: AMBER }}
            >
              {w.sub}
            </span>
          )}
        </span>
      )}
    </div>
  );
}

function Pin({ day, e }: { day: number; e: TimelineEvent }) {
  const green = e.kind !== 'event';
  return (
    <div
      className={`absolute top-1/2 transition-opacity duration-500 ${day >= e.at ? 'opacity-100' : 'opacity-0'}`}
      style={{ left: at(posOf(e)) }}
    >
      <span
        className={`absolute top-0 left-0 block -translate-x-1/2 -translate-y-1/2 rounded-full ${green ? 'size-3' : 'size-2.5'}`}
        style={{
          background: green ? CLOVER : 'rgb(255 255 255 / 0.85)',
          boxShadow: green
            ? '0 0 0 4px rgb(10 11 13), 0 0 14px rgb(139 227 155 / 0.6)'
            : '0 0 0 4px rgb(10 11 13)',
        }}
      />
      <div
        className={`absolute whitespace-nowrap rounded-md border bg-[#101114] px-2 py-1 leading-tight shadow-[0_4px_16px_rgb(0_0_0/0.4)] ${green ? 'border-clover/30' : 'border-white/10'} ${e.side === 'above' ? 'bottom-3' : 'top-3'} ${e.end ? 'right-0 -mr-2 text-right' : 'left-0 -ml-2'}`}
      >
        <p
          className={`text-[12.5px] font-medium ${green ? 'text-clover' : 'text-head'}`}
        >
          {e.label}
        </p>
        {e.sub && <p className="mt-0.5 text-[11.5px] text-muted">{e.sub}</p>}
      </div>
    </div>
  );
}

function laneStatus(events: TimelineEvent[], day: number, lit: boolean) {
  const answer = events.find((e) => e.kind === 'answer');
  const shipped = events.find((e) => e.kind === 'shipped');
  if (day < 0.15) return '';
  if (!answer || day < answer.at) return `open, day ${dayNumber(day)}`;
  if (!shipped || day < shipped.at)
    return lit
      ? 'answered in 3 minutes'
      : `answered on day ${dayNumber(answer.at)}`;
  return lit
    ? 'shipped the same night'
    : `shipped on day ${dayNumber(shipped.at)}`;
}

function Timeline({
  day,
  onReplay,
  onScrub,
}: {
  day: number;
  onReplay: () => void;
  onScrub: (day: number) => void;
}) {
  const track = useRef<HTMLDivElement>(null);
  const toDay = (clientX: number) => {
    const r = track.current?.getBoundingClientRect();
    if (!r) return day;
    return Math.max(0, Math.min(SPAN, ((clientX - r.left) / r.width) * SPAN));
  };
  const today = Math.min(SPAN - 1, dayNumber(day) - 1);
  return (
    <div className="mt-6 overflow-x-auto">
      <div
        className="relative min-w-[780px] select-none overflow-hidden rounded-2xl border border-white/10"
        style={{
          background:
            'linear-gradient(180deg, rgb(255 255 255 / 0.04), rgb(255 255 255 / 0.015))',
        }}
      >
        <div
          className="grid h-11 border-b border-white/[0.07]"
          style={{ gridTemplateColumns: `${LABEL_W} minmax(0, 1fr)` }}
        >
          <div className="flex items-center px-5">
            <button
              className="focus-ring flex cursor-pointer items-center gap-1.5 rounded-full px-2 py-1 text-[12px] text-muted transition-colors hover:bg-white/10 hover:text-head"
              onClick={onReplay}
              type="button"
            >
              <span aria-hidden>↺</span> Replay
            </button>
          </div>
          <div className="relative mr-6">
            {Array.from({ length: SPAN }, (_, d) => (
              <span
                className={`absolute inset-y-0 flex items-center justify-center font-mono text-[11.5px] ${d === today ? 'text-head' : d % 7 >= 5 ? 'text-muted/45' : 'text-muted'}`}
                // biome-ignore lint/suspicious/noArrayIndexKey: one per day
                key={d}
                style={{ left: at(d), width: at(1) }}
              >
                {WEEKDAYS[d % 7]} {FIRST_DATE + d}
              </span>
            ))}
          </div>
        </div>

        {[false, true].map((lit) => {
          const events = lit ? LANES.hyper : LANES.obs;
          const first = events[0];
          const last = events.at(-1);
          const answer = events.find((e) => e.kind === 'answer');
          const shipped = events.find((e) => e.kind === 'shipped');
          return (
            <div
              className="grid border-b border-white/[0.07] last:border-b-0"
              key={String(lit)}
              style={{ gridTemplateColumns: `${LABEL_W} minmax(0, 1fr)` }}
            >
              <div className="flex flex-col justify-center gap-1 px-5">
                <span
                  className={`text-[14px] font-medium ${lit ? 'text-clover' : 'text-head'}`}
                >
                  {lit ? 'Hyperobservability' : 'Observability'}
                </span>
                <span className="font-mono text-[11.5px] text-muted">
                  {laneStatus(events, day, lit)}
                </span>
              </div>
              <div className="relative mr-6 h-[148px]">
                {Array.from({ length: SPAN }, (_, d) =>
                  d % 7 >= 5 ? (
                    <span
                      className="absolute inset-y-0 bg-white/[0.022]"
                      // biome-ignore lint/suspicious/noArrayIndexKey: one per day
                      key={d}
                      style={{ left: at(d), width: at(1) }}
                    />
                  ) : null,
                )}
                {first && last && (
                  <span
                    className="absolute top-1/2 h-[2px] -translate-y-1/2 bg-white/15"
                    style={{
                      left: at(posOf(first)),
                      width: at(posOf(last) - posOf(first)),
                    }}
                  />
                )}
                {!lit &&
                  WAITS.map((w) => <WaitBand day={day} key={w.label} w={w} />)}
                {answer && shipped && day >= answer.at && (
                  <span
                    className="absolute top-1/2 h-[3px] -translate-y-1/2 rounded-full transition-[width] duration-500"
                    style={{
                      background: CLOVER,
                      boxShadow: '0 0 12px rgb(139 227 155 / 0.5)',
                      left: at(posOf(answer)),
                      width: at(
                        day >= shipped.at ? posOf(shipped) - posOf(answer) : 0,
                      ),
                    }}
                  />
                )}
                {events.map((e) => (
                  <Pin day={day} e={e} key={e.label} />
                ))}
                {lit && last && day >= last.at && (
                  <p
                    className="absolute top-1/2 -translate-y-1/2 text-[13px] text-muted"
                    style={{ left: at(2.2) }}
                  >
                    Nothing left to wait for.
                  </p>
                )}
              </div>
            </div>
          );
        })}

        <div
          aria-label="Day"
          aria-valuemax={SPAN}
          aria-valuemin={0}
          aria-valuenow={Math.round(day * 10) / 10}
          aria-valuetext={`${FULL_DAYS[today % 7]}, November ${FIRST_DATE + today}`}
          className="focus-ring absolute top-0 bottom-0 cursor-ew-resize touch-none"
          onKeyDown={(e) => {
            const step = e.shiftKey ? 1 : 0.25;
            if (e.key === 'ArrowRight') onScrub(Math.min(SPAN, day + step));
            else if (e.key === 'ArrowLeft') onScrub(Math.max(0, day - step));
            else if (e.key === 'Home') onScrub(0);
            else if (e.key === 'End') onScrub(SPAN);
            else return;
            e.preventDefault();
          }}
          onPointerDown={(e) => {
            e.currentTarget.setPointerCapture(e.pointerId);
            onScrub(toDay(e.clientX));
          }}
          onPointerMove={(e) => {
            if (e.currentTarget.hasPointerCapture(e.pointerId))
              onScrub(toDay(e.clientX));
          }}
          ref={track}
          role="slider"
          style={{ left: LABEL_W, right: '1.5rem' }}
          tabIndex={0}
        >
          <span
            className="pointer-events-none absolute top-11 bottom-0 right-0 bg-[#0a0b0d]/60"
            style={{ left: at(day) }}
          />
          <span
            className="pointer-events-none absolute top-9 bottom-0 w-px bg-white/70"
            style={{ left: at(day) }}
          />
          <span
            className="pointer-events-none absolute top-[9px] -translate-x-1/2 rounded-full bg-white px-2.5 py-[3px] font-mono text-[11px] font-semibold whitespace-nowrap text-black shadow-[0_2px_10px_rgb(0_0_0/0.5)]"
            style={{ left: at(day) }}
          >
            {WEEKDAYS[today % 7]} {FIRST_DATE + today}
          </span>
        </div>
      </div>
      <p className="mt-2.5 text-[12.5px] text-muted">
        Drag across the timeline to move through the days.
      </p>
    </div>
  );
}

function Decided({ day, lit }: { day: number; lit: boolean }) {
  const waiting = !lit && day < THREAD_DAYS - 0.4;
  return (
    <p className="text-right leading-tight">
      <span className="block text-[12px] text-muted">Time to a decision</span>
      <span
        className={`whitespace-nowrap font-mono text-[15px] tabular-nums sm:text-[18px] ${lit ? 'text-clover' : 'text-head'}`}
      >
        {lit ? (
          '3 minutes'
        ) : waiting ? (
          <>
            <span className="max-[399px]:hidden">still </span>waiting, day{' '}
            {dayNumber(day)}
          </>
        ) : (
          `${dayNumber(day)} days`
        )}
      </span>
    </p>
  );
}

function Threads() {
  const [skin, setSkin] = useState<Skin>('slack');
  useEffect(() => {
    if (/Windows/i.test(navigator.userAgent)) setSkin('teams');
  }, []);
  const [day, setDay] = useState(0);
  const raf = useRef(0);
  const box = useRef<HTMLDivElement>(null);
  const play = useCallback(() => {
    cancelAnimationFrame(raf.current);
    if (window.matchMedia('(prefers-reduced-motion: reduce)').matches) {
      setDay(SPAN);
      return;
    }
    const start = performance.now();
    const tick = (now: number) => {
      const k = Math.min(1, (now - start) / PLAY_MS);
      setDay(k * SPAN);
      if (k < 1) raf.current = requestAnimationFrame(tick);
    };
    raf.current = requestAnimationFrame(tick);
  }, []);
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const io = new IntersectionObserver(
      ([entry]) => {
        if (!entry.isIntersecting) return;
        io.disconnect();
        play();
      },
      { threshold: 0.35 },
    );
    io.observe(el);
    return () => {
      io.disconnect();
      cancelAnimationFrame(raf.current);
    };
  }, [play]);
  return (
    <div ref={box}>
      <div className="grid gap-x-6 gap-y-8 md:grid-cols-2">
        {[false, true].map((lit) => {
          const d = lit ? Math.min(HYPER_DAY, day) : Math.min(THREAD_DAYS, day);
          return (
            <div className="min-w-0" key={String(lit)}>
              <div className="mb-3 flex items-end justify-between gap-4">
                <SideName lit={lit} />
                <Decided day={d} lit={lit} />
              </div>
              <ChatWindow
                day={d}
                height="h-[clamp(200px,calc(100vh-690px),340px)]"
                items={lit ? CHATS.hyper : CHATS.obs}
                skin={skin}
              />
            </div>
          );
        })}
      </div>
      <Timeline
        day={day}
        onReplay={play}
        onScrub={(d) => {
          cancelAnimationFrame(raf.current);
          setDay(d);
        }}
      />
    </div>
  );
}

export default function Hyperobs() {
  return (
    <section
      {...section('hyperobservability')}
      aria-labelledby="hyperobservability"
      className="border-t border-rule"
    >
      <div className="v3-wrap mx-auto px-(--frame-pad) py-20 md:py-28">
        <h2 className="v4-h2 text-head max-w-[24em]" id="hyperobservability">
          <Hyper>Hyperobservability</Hyper> is observability that is always on,
          by default, for everything.
        </h2>
        <p className="mt-4 max-w-[40rem] v4-body text-ink-2">
          BAML's toolchain helps agents at compile time, and after deployment.
          The runtime records your program as it runs and sends it to Boundary
          Cloud, or stores it locally in SQLite if you don't use the cloud.
          There's no SDK to install and no collector to run.
        </p>

        <div className="mt-10 md:mt-12">
          <SideBySide />
        </div>
      </div>
    </section>
  );
}

export function WhyNow() {
  return (
    <section
      {...section('why-now')}
      aria-labelledby="why-now"
      className="border-t border-rule"
    >
      <div className="v3-wrap mx-auto px-(--frame-pad) py-20 md:py-28">
        <h2 className="v4-h2 text-head max-w-[22em]" id="why-now">
          Make decisions faster, with less CI time.
        </h2>
        <p className="mt-4 max-w-[40rem] v4-body text-ink-2">
          BAML enables you to observe{' '}
          <span className="text-clover">everything</span> at a fraction of the
          cost, allowing you to have more complete information.
        </p>

        <div className="mt-10 md:mt-12">
          <Threads />
        </div>
      </div>
    </section>
  );
}

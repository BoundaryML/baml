import type {
  ExecutionTelemetry,
  SourceVerification,
  TelemetryCall,
  TelemetryCallPath,
  TelemetryErrorCapture,
  TelemetryErrorStep,
  TelemetryExecution,
  TelemetryThread,
} from '../worker-protocol';

export type { SourceVerification } from '../worker-protocol';

export type TelemetryStatus =
  | 'succeeded'
  | 'failed'
  | 'running'
  | 'cancelled'
  | 'incomplete';

export type CallKind = 'baml' | 'llm' | 'host' | 'spawn';

export type SourceKind = 'cli' | 'playground' | 'test' | 'sdk' | 'unknown';

export interface ExecutionRow {
  id: string;
  target: string;
  entryPoint: string;
  entryPointIsIdentity: boolean;
  sourceKind: SourceKind;
  status: TelemetryStatus;
  startedMs: number | null;
  durationMs: number | null;
  calls: number | null;
  errors: number | null;
  spanCount: number | null;
  revision: string | null;
  indexComplete: boolean;
  recordsLost: boolean;
  valueState: string | null;
}

export interface ContextNode {
  id: string;
  parentId: string | null;
  fn: string;
  fqn: string | null;
  kind: CallKind;
  enters: number | null;
  errors: number | null;
  ok: number | null;
  cancelled: number | null;
  outcomeState: TelemetryCallPath['outcomeState'] | null;
  totalMs: number | null;
  selfMs: number | null;
  awaitMs: number | null;
  subtreeAwaitMs: number | null;
  spawn: boolean;
  folded: boolean;
  timingComplete: boolean;
  source: SourceRef | null;
}

export interface SourceRef {
  file: string;
  line: number | null;
  start: number | null;
  end: number | null;
  verification: SourceVerification;
}

export interface SpanNode {
  id: string;
  parentId: string | null;
  contextId: string | null;
  fn: string;
  kind: CallKind;
  threadId: string | null;
  threadName: string;
  startMs: number;
  durationMs: number | null;
  status: TelemetryStatus;
  reasons: string[];
  values: {
    args: CapturedValue;
    output: CapturedValue;
    error: CapturedValue;
  };
  source: SourceRef | null;
  errorId: string | null;
}

export type ValueAvailability =
  | { state: 'available'; cid: string | null }
  | { state: 'notCaptured' }
  | { state: 'lost'; reason: string }
  | { state: 'notApplicable' };

export interface CapturedValue {
  availability: ValueAvailability;
  body: unknown;
  mediaCid: string | null;
}

export interface GapInfo {
  id: string;
  contextId: string;
  fn: string;
  calls: number;
}

export interface ThreadLane {
  id: string;
  name: string;
  firstMs: number;
  lastMs: number | null;
  status: TelemetryStatus | null;
  spawnedBy: { atMs: number | null; fn: string | null; thread: string } | null;
  spawnSite: SourceRef | null;
  busyMs: null;
  awaitMs: null;
}

export type ErrorGrain = 'throw' | 'erroredCall';

export interface ErrorCapture {
  id: string;
  grain: ErrorGrain;
  fn: string | null;
  callId: string | null;
  threadId: string | null;
  kind: string | null;
  originState: 'fresh' | 'proven' | 'ambiguous' | 'unresolved' | null;
  originCandidates: number | null;
  unresolvedReason: string | null;
  raiseKind: string | null;
  boundary: boolean;
  propagation: ErrorStep[];
  unwindResult: string | null;
  handlerFn: string | null;
  failedCallIds: string[];
  inheritedStack: string[];
  source: string | null;
  source_location: SourceRef | null;
  stack: string[];
  stackComplete: boolean;
  value: unknown;
  valueUnavailable: ValueAvailability | null;
}

export interface ErrorStep {
  raiseId: string;
  kind: string | null;
  fn: string | null;
  threadId: string | null;
  source: SourceRef | null;
  result: string | null;
  handlerFn: string | null;
}

export interface Evidence {
  contexts: ContextNode[];
  spans: SpanNode[];
  gaps: GapInfo[];
  threads: ThreadLane[];
  errors: ErrorCapture[];
  durationMs: number | null;
  cpuMs: number | null;
  awaitMs: number | null;
  totalCalls: number | null;
  retainedCalls: number;
  indexComplete: boolean;
  recordsLost: boolean;
  timingComplete: boolean;
  valuesReadable: boolean;
}

const NS_PER_MS = 1_000_000;

export function minOf(values: number[]): number {
  let smallest = Number.POSITIVE_INFINITY;
  for (const value of values) if (value < smallest) smallest = value;
  return Number.isFinite(smallest) ? smallest : 0;
}

export function maxOf(values: number[]): number {
  let largest = Number.NEGATIVE_INFINITY;
  for (const value of values) if (value > largest) largest = value;
  return Number.isFinite(largest) ? largest : 0;
}

function ms(ns: number | null | undefined): number | null {
  return ns == null ? null : ns / NS_PER_MS;
}

export function shortFunctionName(fqn: string): string {
  const cut = fqn.lastIndexOf('.');
  return cut >= 0 ? fqn.slice(cut + 1) : fqn;
}

function statusOf(status: string | null | undefined): TelemetryStatus {
  switch (status) {
    case 'failed':
    case 'panicked':
    case 'errored':
      return 'failed';
    case 'cancelled':
      return 'cancelled';
    case 'running':
      return 'running';
    case 'incomplete':
      return 'incomplete';
    case 'abandoned':
      return 'failed';
    case 'succeeded':
    case 'ok':
      return 'succeeded';
    case 'exited':
      return 'succeeded';
    default:
      return 'running';
  }
}

function threadStatusOf(
  status: string | null | undefined,
): TelemetryStatus | null {
  switch (status) {
    case 'completed':
      return 'succeeded';
    case 'cancelled':
      return 'cancelled';
    case 'errored':
      return 'failed';
    default:
      return null;
  }
}

function availability(
  state: string | null,
  cid: string | null,
): ValueAvailability {
  if (state == null || state === 'not_applicable') {
    return { state: 'notApplicable' };
  }
  if (state === 'available') return { cid, state: 'available' };
  if (state === 'not_captured') return { state: 'notCaptured' };
  if (state.startsWith('lost:')) {
    return { reason: state.slice('lost:'.length), state: 'lost' };
  }
  return { state: 'notApplicable' };
}

export function isOpaqueSourceLabel(label: string | null): boolean {
  return label != null && /^[0-9a-f]{16,}$/i.test(label);
}

export function sourceKindOf(label: string | null): SourceKind {
  if (label == null || label === '' || isOpaqueSourceLabel(label)) {
    return 'unknown';
  }
  const text = label.toLowerCase();
  if (text.includes('test')) return 'test';
  if (text.includes('playground')) return 'playground';
  if (text.includes('cli') || text.startsWith('baml ')) return 'cli';
  return 'sdk';
}

function recordsWereLost(
  indexState: string | null,
  status: string | null,
): boolean {
  if (indexState == null || indexState === 'complete') return false;
  if (indexState === 'no_root_ended') {
    return status !== 'running' && status !== 'incomplete';
  }
  return true;
}

function shortIdentity(label: string): string {
  return label.slice(0, 12);
}

export function shortExecutionId(id: string): string {
  const payload = id.replace(/^baml_thread_1_/, '');
  return `execution ${payload.slice(0, 10)}`;
}

function callKind(
  fqn: string | null,
  edgeKind: string | null,
  llmFunctions: ReadonlySet<string>,
): CallKind {
  if (
    fqn &&
    (llmFunctions.has(fqn) || llmFunctions.has(shortFunctionName(fqn)))
  ) {
    return 'llm';
  }
  if (edgeKind === 'spawn') return 'spawn';
  return 'baml';
}

export interface EvidenceOptions {
  llmFunctions?: ReadonlySet<string>;
}

export function toExecutionRow(execution: TelemetryExecution): ExecutionRow {
  const entry = execution.entryFqn;
  const label = execution.sourceLabel;
  const opaque = isOpaqueSourceLabel(label);
  return {
    calls: execution.totalCalls,
    durationMs: ms(execution.durationNs),
    entryPoint: opaque
      ? `source ${shortIdentity(label as string)}`
      : (label ?? 'local runtime'),
    entryPointIsIdentity: opaque,
    errors: execution.totalErrors,
    id: execution.executionId,
    indexComplete: execution.indexState === 'complete',
    recordsLost: recordsWereLost(execution.indexState, execution.status),
    revision: execution.revisionId,
    sourceKind: sourceKindOf(execution.sourceLabel),
    spanCount: execution.callsRetained,
    startedMs: execution.startedAtMs,
    status: statusOf(execution.status),
    target: entry
      ? shortFunctionName(entry)
      : shortExecutionId(execution.executionId),
    valueState: execution.valueState,
  };
}

export function buildEvidence(
  telemetry: ExecutionTelemetry,
  options: EvidenceOptions = {},
): Evidence {
  const llmFunctions = options.llmFunctions ?? new Set<string>();

  const starts = [
    ...telemetry.threads.map((thread) => thread.startedNs),
    ...telemetry.calls.map((call) => call.startedNs),
  ].filter((value): value is number => value != null);
  const zeroNs = starts.length > 0 ? minOf(starts) : 0;
  const offsetMs = (ns: number | null): number =>
    ns == null ? 0 : (ns - zeroNs) / NS_PER_MS;

  const verification: SourceVerification =
    telemetry.execution?.sourceState ?? 'unverified';
  const contexts = telemetry.callPaths.map((path) =>
    toContext(path, llmFunctions, verification),
  );
  assignSubtreeAwait(contexts);
  const threadNames = new Map(
    telemetry.threads.map((thread) => [
      thread.threadId,
      threadLabel(thread, telemetry.threads),
    ]),
  );
  const spans = telemetry.calls.map((call) =>
    toSpan(call, offsetMs, threadNames, llmFunctions, verification),
  );
  reparentToRetainedAncestors(spans, telemetry.threads);

  const gaps = buildGaps(contexts, spans);
  const threads = telemetry.threads.map((thread) =>
    toThread(thread, offsetMs, telemetry.threads, verification),
  );

  const cpuNs = sumOf(telemetry.callPaths, (path) => path.selfNs);
  const awaitNs = sumOf(telemetry.callPaths, (path) => path.awaitNs);

  const rootPath = telemetry.callPaths.find(
    (path) => path.parentCallPathId == null && path.edgeKind === 'root',
  );
  const laneEnd = Math.max(
    maxOf(threads.map((lane) => lane.lastMs ?? lane.firstMs)),
    maxOf(spans.map((span) => span.startMs + (span.durationMs ?? 0))),
    0,
  );
  const durationMs =
    ms(telemetry.execution?.durationNs) ??
    ms(rootPath?.inclusiveNs) ??
    (laneEnd > 0 ? laneEnd : null);

  return {
    awaitMs: awaitNs == null ? null : awaitNs / NS_PER_MS,
    contexts,
    cpuMs: cpuNs == null ? null : cpuNs / NS_PER_MS,
    durationMs,
    errors: telemetry.errors.map((capture) =>
      toErrorCapture(capture, verification),
    ),
    gaps,
    indexComplete: telemetry.execution?.indexState === 'complete',
    recordsLost: recordsWereLost(
      telemetry.execution?.indexState ?? null,
      telemetry.execution?.status ?? null,
    ),
    retainedCalls: spans.length,
    spans,
    threads,
    timingComplete: contexts.every((context) => context.timingComplete),
    totalCalls:
      sumOf(contexts, (context) => context.enters) ??
      (contexts.length === 0 ? 0 : null),
    valuesReadable: false,
  };
}

export function sumOf<T>(
  rows: T[],
  pick: (row: T) => number | null,
): number | null {
  let total = 0;
  for (const row of rows) {
    const value = pick(row);
    if (value == null) return null;
    total += value;
  }
  return rows.length > 0 ? total : null;
}

function parseErrorValue(raw: string | null): unknown {
  if (raw == null) return null;
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return raw;
  }
  if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
    const out: Record<string, unknown> = {};
    for (const [key, value] of Object.entries(parsed)) {
      if (typeof value === 'string') {
        const trimmed = value.trim();
        if (trimmed.startsWith('{') || trimmed.startsWith('[')) {
          try {
            out[key] = JSON.parse(trimmed);
            continue;
          } catch {
          }
        }
      }
      out[key] = value;
    }
    return out;
  }
  return parsed;
}

function toErrorStep(
  step: TelemetryErrorStep,
  verification: SourceVerification,
): ErrorStep {
  return {
    fn: step.fqn ? shortFunctionName(step.fqn) : null,
    handlerFn: step.handlerFqn ? shortFunctionName(step.handlerFqn) : null,
    kind: step.kind,
    raiseId: step.raiseId,
    result: step.result,
    source: sourceRef(
      step.site.file,
      step.site.line,
      step.site.start,
      step.site.end,
      verification,
    ),
    threadId: step.threadId,
  };
}

function toErrorCapture(
  capture: TelemetryErrorCapture,
  verification: SourceVerification,
): ErrorCapture {
  const unavailable = availability(capture.valueState, capture.valueCid);
  const erroredCall = capture.grain === 'errored_call';
  const fqn = erroredCall ? (capture.callFqn ?? null) : capture.throwFqn;
  const raiseKind = capture.raiseKind ?? null;
  return {
    boundary: raiseKind === 'native_boundary' || raiseKind === 'host_boundary',
    callId: erroredCall ? (capture.callId ?? null) : capture.throwCallId,
    failedCallIds: capture.failedCallIds ?? [],
    fn: fqn ? shortFunctionName(fqn) : null,
    grain: erroredCall ? 'erroredCall' : 'throw',
    handlerFn: capture.handlerFqn
      ? shortFunctionName(capture.handlerFqn)
      : null,
    id: capture.errorId,
    inheritedStack: capture.inheritedStack ?? [],
    kind: capture.kind,
    originCandidates: capture.originCandidates ?? null,
    originState: capture.originState ?? null,
    propagation: (capture.propagation ?? []).map((step) =>
      toErrorStep(step, verification),
    ),
    raiseKind,
    source: capture.source,
    source_location: sourceRef(
      capture.throwSiteFile,
      capture.throwSiteLine,
      capture.throwSiteStart ?? null,
      capture.throwSiteEnd ?? null,
      verification,
    ),
    stack: capture.stack,
    stackComplete: capture.stackComplete ?? false,
    threadId: erroredCall
      ? (capture.callThreadId ?? null)
      : capture.throwThreadId,
    unresolvedReason: capture.unresolvedReason ?? null,
    unwindResult: capture.unwindResult ?? null,
    value: parseErrorValue(capture.value),
    valueUnavailable: capture.value == null ? unavailable : null,
  };
}

function toContext(
  path: TelemetryCallPath,
  llmFunctions: ReadonlySet<string>,
  verification: SourceVerification,
): ContextNode {
  const folded = path.overflowReason != null;
  return {
    awaitMs: ms(path.awaitNs),
    cancelled: path.completedCancelled,
    enters: path.callsStarted ?? path.completedCalls ?? null,
    errors: path.completedError,
    fn: path.fqn
      ? shortFunctionName(path.fqn)
      : folded
        ? (path.overflowReason ?? 'folded contexts')
        : `function#${path.callPathId}`,
    folded,
    fqn: path.fqn,
    id: path.callPathId,
    kind: callKind(path.fqn, path.edgeKind, llmFunctions),
    ok: path.completedOk,
    outcomeState: path.outcomeState ?? null,
    parentId: path.parentCallPathId,
    selfMs: ms(path.selfNs),
    source: sourceRef(
      path.callSiteFile,
      path.callSiteLine,
      path.callSiteStart,
      path.callSiteEnd,
      verification,
    ),
    spawn: path.edgeKind === 'spawn',
    subtreeAwaitMs: null,
    timingComplete: path.timingComplete ?? false,
    totalMs: ms(path.inclusiveNs),
  };
}

function assignSubtreeAwait(contexts: ContextNode[]): void {
  const childrenOf = new Map<string, ContextNode[]>();
  for (const context of contexts) {
    if (context.parentId == null) continue;
    const list = childrenOf.get(context.parentId);
    if (list) list.push(context);
    else childrenOf.set(context.parentId, [context]);
  }

  const computed = new Map<string, number | null>();
  const inProgress = new Set<string>();

  const total = (context: ContextNode): number | null => {
    const done = computed.get(context.id);
    if (done !== undefined) return done;
    if (inProgress.has(context.id)) return 0;
    inProgress.add(context.id);

    let sum: number | null = context.awaitMs;
    for (const child of childrenOf.get(context.id) ?? []) {
      const childSum = total(child);
      sum = sum == null || childSum == null ? null : sum + childSum;
    }

    inProgress.delete(context.id);
    computed.set(context.id, sum);
    context.subtreeAwaitMs = sum;
    return sum;
  };

  for (const context of contexts) total(context);
}

function sourceRef(
  file: string | null,
  line: number | null,
  start: number | null,
  end: number | null,
  verification: SourceVerification,
): SourceRef | null {
  return file ? { end, file, line, start, verification } : null;
}

function toSpan(
  call: TelemetryCall,
  offsetMs: (ns: number | null) => number,
  threadNames: Map<string, string>,
  llmFunctions: ReadonlySet<string>,
  verification: SourceVerification,
): SpanNode {
  return {
    contextId: call.callPathId,
    durationMs: ms(call.durationNs),
    errorId: call.errorId,
    fn: call.fqn ? shortFunctionName(call.fqn) : `function#${call.callId}`,
    id: call.callId,
    kind: callKind(call.fqn, call.edgeKind, llmFunctions),
    parentId: call.parentCallId,
    reasons: call.selectionReasons,
    source: sourceRef(
      call.callSiteFile,
      call.callSiteLine,
      null,
      null,
      verification,
    ),
    startMs: offsetMs(call.startedNs),
    status: statusOf(call.status),
    threadId: call.threadId,
    threadName: call.threadId
      ? (threadNames.get(call.threadId) ?? call.threadId)
      : '',
    values: {
      args: capturedValue(call.args, call.argsState, call.argsCid),
      error: capturedValue(call.error, call.errorState, call.errorCid),
      output: capturedValue(call.output, call.outputState, call.outputCid),
    },
  };
}

export function holdsMedia(body: unknown): boolean {
  if (body == null || typeof body !== 'object') return false;
  if (Array.isArray(body)) return body.some(holdsMedia);
  const record = body as Record<string, unknown>;
  if (typeof record.$media === 'string') return true;
  return Object.values(record).some(holdsMedia);
}

function capturedValue(
  raw: string | null,
  state: string | null,
  cid: string | null,
): CapturedValue {
  const body = parseErrorValue(raw);
  return {
    availability: availability(state, cid),
    body,
    mediaCid: cid != null && holdsMedia(body) ? cid : null,
  };
}

function reparentToRetainedAncestors(
  spans: SpanNode[],
  threads: TelemetryThread[],
): void {
  const retained = new Set(spans.map((span) => span.id));
  const spawnCallByThread = new Map(
    threads
      .filter((thread) => thread.spawnCallId != null)
      .map((thread) => [thread.threadId, thread.spawnCallId as string]),
  );

  const endOf = (span: SpanNode): number =>
    span.durationMs == null
      ? Number.POSITIVE_INFINITY
      : span.startMs + span.durationMs;

  const byThread = new Map<string, SpanNode[]>();
  for (const span of spans) {
    const key = span.threadId ?? '';
    const list = byThread.get(key);
    if (list) list.push(span);
    else byThread.set(key, [span]);
  }

  const containerOf = new Map<string, string | null>();
  for (const lane of byThread.values()) {
    const ordered = [...lane].sort(
      (left, right) =>
        left.startMs - right.startMs || endOf(right) - endOf(left),
    );
    const open: SpanNode[] = [];
    for (const span of ordered) {
      let top = open.at(-1);
      while (top !== undefined && endOf(top) < endOf(span)) {
        open.pop();
        top = open.at(-1);
      }
      containerOf.set(span.id, top?.id ?? null);
      open.push(span);
    }
  }

  for (const span of spans) {
    if (span.parentId != null && retained.has(span.parentId)) continue;

    const container = containerOf.get(span.id) ?? null;
    if (container != null && container !== span.id) {
      span.parentId = container;
      continue;
    }

    const spawnCallId = span.threadId
      ? spawnCallByThread.get(span.threadId)
      : undefined;
    span.parentId =
      spawnCallId != null &&
      spawnCallId !== span.id &&
      retained.has(spawnCallId)
        ? spawnCallId
        : null;
  }
}

function buildGaps(contexts: ContextNode[], spans: SpanNode[]): GapInfo[] {
  const retainedByContext = new Map<string, number>();
  for (const span of spans) {
    if (!span.contextId) continue;
    retainedByContext.set(
      span.contextId,
      (retainedByContext.get(span.contextId) ?? 0) + 1,
    );
  }
  const gaps: GapInfo[] = [];
  for (const context of contexts) {
    if (context.folded || context.enters == null) continue;
    const retained = retainedByContext.get(context.id) ?? 0;
    const missing = context.enters - retained;
    if (missing > 0) {
      gaps.push({
        calls: missing,
        contextId: context.id,
        fn: context.fn,
        id: `gap:${context.id}`,
      });
    }
  }
  return gaps;
}

function threadLabel(
  thread: TelemetryThread,
  threads: TelemetryThread[],
): string {
  if (thread.name) return thread.name;
  if (thread.kind === 'root') return 'main';
  const spawns = threads
    .filter((other) => other.kind !== 'root')
    .sort((left, right) => (left.startedNs ?? 0) - (right.startedNs ?? 0));
  const index = spawns.findIndex((other) => other.threadId === thread.threadId);
  return index >= 0 ? `thread-${index + 1}` : thread.threadId;
}

function toThread(
  thread: TelemetryThread,
  offsetMs: (ns: number | null) => number,
  threads: TelemetryThread[],
  verification: SourceVerification,
): ThreadLane {
  const parent = thread.parentThreadId
    ? threads.find((other) => other.threadId === thread.parentThreadId)
    : undefined;
  return {
    awaitMs: null,
    busyMs: null,
    firstMs: offsetMs(thread.startedNs),
    id: thread.threadId,
    lastMs: thread.endedNs == null ? null : offsetMs(thread.endedNs),
    name: threadLabel(thread, threads),
    spawnedBy: thread.parentThreadId
      ? {
          atMs: thread.startedNs == null ? null : offsetMs(thread.startedNs),
          fn: thread.spawnFqn ? shortFunctionName(thread.spawnFqn) : null,
          thread: parent ? threadLabel(parent, threads) : thread.parentThreadId,
        }
      : null,
    spawnSite: sourceRef(
      thread.spawnSiteFile,
      thread.spawnSiteLine,
      null,
      null,
      verification,
    ),
    status: threadStatusOf(thread.endStatus),
  };
}

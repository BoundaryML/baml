import { describe, expect, it } from 'vitest';

import type {
  ExecutionTelemetry,
  TelemetryCall,
  TelemetryCallPath,
  TelemetryErrorCapture,
  TelemetryExecution,
  TelemetryThread,
} from '../worker-protocol';
import {
  buildEvidence,
  holdsMedia,
  sourceKindOf,
  toExecutionRow,
} from './evidence';

const MS = 1_000_000;

function callPath(
  overrides: Partial<TelemetryCallPath> & { callPathId: string },
): TelemetryCallPath {
  return {
    awaitNs: 0,
    callSiteEnd: null,
    callSiteFile: null,
    callSiteLine: null,
    callSiteStart: null,
    callsSelected: 0,
    callsStarted: 1,
    completedCancelled: 0,
    completedError: 0,
    completedOk: 1,
    depth: 0,
    directChildNs: 0,
    edgeKind: 'call',
    fqn: 'demo.Fn',
    inclusiveNs: 10 * MS,
    kind: 'bytecode',
    origin: 'user',
    overflowReason: null,
    parentCallPathId: null,
    selfNs: 10 * MS,
    timingComplete: true,
    ...overrides,
  };
}

function call(
  overrides: Partial<TelemetryCall> & { callId: string },
): TelemetryCall {
  return {
    args: null,
    argsCid: null,
    argsState: 'not_captured',
    callPathId: null,
    callSiteFile: null,
    callSiteLine: null,
    durationNs: 5 * MS,
    edgeKind: 'call',
    endedNs: 15 * MS,
    error: null,
    errorCid: null,
    errorId: null,
    errorState: 'not_applicable',
    fqn: 'demo.Fn',
    kind: 'bytecode',
    output: null,
    outputCid: null,
    outputState: 'not_captured',
    parentCallId: null,
    selectionReasons: [],
    startedNs: 10 * MS,
    status: 'ok',
    threadId: 'thread-root',
    ...overrides,
  };
}

function thread(
  overrides: Partial<TelemetryThread> & { threadId: string },
): TelemetryThread {
  return {
    endedNs: 100 * MS,
    endStatus: 'completed',
    kind: 'root',
    name: null,
    parentThreadId: null,
    spawnCallId: null,
    spawnFqn: null,
    spawnSiteFile: null,
    spawnSiteLine: null,
    startedNs: 0,
    ...overrides,
  };
}

function execution(
  overrides: Partial<TelemetryExecution> = {},
): TelemetryExecution {
  return {
    callsRetained: 1,
    durationNs: 100 * MS,
    entryFqn: 'demo.Root',
    executionId: 'exec-1',
    indexState: 'complete',
    revisionId: 'rev-1',
    sourceLabel: 'playground',
    startedAtMs: 1_700_000_000_000,
    status: 'succeeded',
    threadsTotal: 1,
    totalCalls: 1,
    totalErrors: 0,
    valueState: 'complete',
    ...overrides,
  };
}

function errorCapture(
  overrides: Partial<TelemetryErrorCapture> = {},
): TelemetryErrorCapture {
  return {
    errorId: 'err-1',
    kind: 'fresh',
    source: 'bytecode',
    stack: ['user.main', 'user.Render', 'user.Describe'],
    stackComplete: true,
    throwCallId: 'c1',
    throwCallPathId: 'p1',
    throwFqn: 'user.Describe',
    throwSiteFile: 'baml_src/main.baml',
    throwSiteLine: 28,
    throwThreadId: 'thread-root',
    value: null,
    valueCid: null,
    valueState: 'not_captured',
    ...overrides,
  };
}

function telemetry(
  overrides: Partial<ExecutionTelemetry> = {},
): ExecutionTelemetry {
  return {
    callPaths: [],
    calls: [],
    errors: [],
    execution: execution(),
    threads: [thread({ threadId: 'thread-root' })],
    ...overrides,
  };
}

describe('toExecutionRow', () => {
  it('shows the short function name, not the fully qualified one', () => {
    const row = toExecutionRow(
      execution({ entryFqn: 'checkout.ProcessOrder' }),
    );
    expect(row.target).toBe('ProcessOrder');
  });

  it('falls back to a trimmed id when no root span was retained', () => {
    const row = toExecutionRow(
      execution({
        entryFqn: null,
        executionId:
          'baml_thread_1_ARD5wl79VUxhp7yIl-M8vQsAAAAAAAAAQAAAAAAAAAL',
      }),
    );
    expect(row.target).toBe('execution ARD5wl79VU');
  });

  it('treats an abandoned execution as failed, never as succeeded', () => {
    const row = toExecutionRow(execution({ status: 'abandoned' }));
    expect(row.status).toBe('failed');
  });

  it('reports a lossy index so counts are not read as totals', () => {
    const row = toExecutionRow(
      execution({ indexState: 'root_started_lost', status: 'failed' }),
    );
    expect(row.indexComplete).toBe(false);
    expect(row.recordsLost).toBe(true);
  });

  it('does not call a running execution damaged', () => {
    const row = toExecutionRow(
      execution({ indexState: 'no_root_ended', status: 'running' }),
    );
    expect(row.indexComplete).toBe(false);
    expect(row.recordsLost).toBe(false);
  });

  it('does call an abandoned execution damaged', () => {
    const row = toExecutionRow(
      execution({ indexState: 'no_root_ended', status: 'abandoned' }),
    );
    expect(row.recordsLost).toBe(true);
  });

  it('treats a corrupt index as loss whatever the status', () => {
    expect(
      toExecutionRow(execution({ indexState: 'index_corrupt' })).recordsLost,
    ).toBe(true);
  });
});

describe('sourceKindOf', () => {
  it('classifies readable entry points', () => {
    expect(sourceKindOf('baml test -i commerce/**')).toBe('test');
    expect(sourceKindOf('playground')).toBe('playground');
    expect(sourceKindOf('baml run Foo')).toBe('cli');
    expect(sourceKindOf('python agents/research.py')).toBe('sdk');
  });

  it('reads no origin out of a source-snapshot hash', () => {
    expect(
      sourceKindOf(
        'd5743c9b836e34fa2c110194e915e9ad39e5ab8838fdd3c1352df5ff88f7d57e',
      ),
    ).toBe('unknown');
    expect(sourceKindOf(null)).toBe('unknown');
    expect(sourceKindOf('')).toBe('unknown');
  });
});

describe('toExecutionRow entry points', () => {
  it('shortens an opaque source identity instead of printing the hash', () => {
    const row = toExecutionRow(
      execution({
        sourceLabel:
          'd5743c9b836e34fa2c110194e915e9ad39e5ab8838fdd3c1352df5ff88f7d57e',
      }),
    );
    expect(row.entryPoint).toBe('source d5743c9b836e');
    expect(row.entryPointIsIdentity).toBe(true);
  });

  it('shows a readable label verbatim', () => {
    const row = toExecutionRow(execution({ sourceLabel: 'baml run main' }));
    expect(row.entryPoint).toBe('baml run main');
    expect(row.entryPointIsIdentity).toBe(false);
  });
});

describe('buildEvidence', () => {
  it('rebases times onto the execution clock', () => {
    const evidence = buildEvidence(
      telemetry({
        calls: [call({ callId: 'c1', startedNs: 40 * MS })],
        threads: [thread({ startedNs: 10 * MS, threadId: 'thread-root' })],
      }),
    );
    expect(evidence.spans[0].startMs).toBe(30);
    expect(evidence.threads[0].firstMs).toBe(0);
  });

  it('joins spans to contexts exactly, never by function name', () => {
    const evidence = buildEvidence(
      telemetry({
        callPaths: [
          callPath({ callPathId: 'p1', fqn: 'demo.Helper' }),
          callPath({ callPathId: 'p2', fqn: 'demo.Helper' }),
        ],
        calls: [call({ callId: 'c1', callPathId: 'p2', fqn: 'demo.Helper' })],
      }),
    );
    expect(evidence.spans[0].contextId).toBe('p2');
  });

  it('derives gaps by subtraction, covering unretained calls', () => {
    const evidence = buildEvidence(
      telemetry({
        callPaths: [callPath({ callPathId: 'p1', callsStarted: 41 })],
        calls: [
          call({ callId: 'c1', callPathId: 'p1' }),
          call({ callId: 'c2', callPathId: 'p1' }),
        ],
      }),
    );
    expect(evidence.gaps).toEqual([
      { calls: 39, contextId: 'p1', fn: 'Fn', id: 'gap:p1' },
    ]);
  });

  it('reports no gap when every call was retained', () => {
    const evidence = buildEvidence(
      telemetry({
        callPaths: [callPath({ callPathId: 'p1', callsStarted: 1 })],
        calls: [call({ callId: 'c1', callPathId: 'p1' })],
      }),
    );
    expect(evidence.gaps).toEqual([]);
  });

  it('does not count folded rows as gaps', () => {
    const evidence = buildEvidence(
      telemetry({
        callPaths: [
          callPath({
            callPathId: 'overflow:mem:call',
            callsStarted: 12,
            fqn: null,
            overflowReason: 'call_path_memory_unavailable',
          }),
        ],
      }),
    );
    expect(evidence.contexts[0].folded).toBe(true);
    expect(evidence.gaps).toEqual([]);
  });

  it('nests a span under a retained ancestor across unretained levels', () => {
    const evidence = buildEvidence(
      telemetry({
        calls: [
          call({
            callId: 'root',
            durationNs: 100 * MS,
            parentCallId: null,
            startedNs: 0,
          }),
          call({
            callId: 'leaf',
            durationNs: 10 * MS,
            parentCallId: 'unretained-middle',
            startedNs: 40 * MS,
          }),
        ],
      }),
    );
    const leaf = evidence.spans.find((span) => span.id === 'leaf');
    expect(leaf?.parentId).toBe('root');
  });

  it('picks the innermost enclosing span, not merely an enclosing one', () => {
    const evidence = buildEvidence(
      telemetry({
        calls: [
          call({ callId: 'outer', durationNs: 100 * MS, startedNs: 0 }),
          call({
            callId: 'middle',
            durationNs: 60 * MS,
            parentCallId: 'outer',
            startedNs: 20 * MS,
          }),
          call({
            callId: 'leaf',
            durationNs: 5 * MS,
            parentCallId: 'gone',
            startedNs: 40 * MS,
          }),
        ],
      }),
    );
    const leaf = evidence.spans.find((span) => span.id === 'leaf');
    expect(leaf?.parentId).toBe('middle');
  });

  it('keeps a span a root when nothing encloses it', () => {
    const evidence = buildEvidence(
      telemetry({
        calls: [
          call({ callId: 'first', durationNs: 10 * MS, startedNs: 0 }),
          call({
            callId: 'second',
            durationNs: 10 * MS,
            parentCallId: 'gone',
            startedNs: 40 * MS,
          }),
        ],
      }),
    );
    expect(evidence.spans.find((span) => span.id === 'second')?.parentId).toBe(
      null,
    );
  });

  it('does not nest a span under a call on another thread', () => {
    const evidence = buildEvidence(
      telemetry({
        calls: [
          call({ callId: 'root', durationNs: 100 * MS, startedNs: 0 }),
          call({
            callId: 'spawned',
            durationNs: 10 * MS,
            parentCallId: 'gone',
            startedNs: 40 * MS,
            threadId: 'spawn-1',
          }),
        ],
        threads: [
          thread({ threadId: 'thread-root' }),
          thread({
            kind: 'spawn',
            parentThreadId: 'thread-root',
            spawnCallId: 'root',
            startedNs: 30 * MS,
            threadId: 'spawn-1',
          }),
        ],
      }),
    );
    const spawned = evidence.spans.find((span) => span.id === 'spawned');
    expect(spawned?.parentId).toBe('root');
  });

  it('treats a still-running span as enclosing what follows it', () => {
    const evidence = buildEvidence(
      telemetry({
        calls: [
          call({
            callId: 'root',
            durationNs: null,
            endedNs: null,
            startedNs: 0,
            status: 'ok',
          }),
          call({
            callId: 'leaf',
            durationNs: 5 * MS,
            parentCallId: 'gone',
            startedNs: 40 * MS,
          }),
        ],
      }),
    );
    expect(evidence.spans.find((span) => span.id === 'leaf')?.parentId).toBe(
      'root',
    );
  });

  it('sums self and await time without double counting', () => {
    const evidence = buildEvidence(
      telemetry({
        callPaths: [
          callPath({
            awaitNs: 30 * MS,
            callPathId: 'p1',
            directChildNs: 50 * MS,
            inclusiveNs: 100 * MS,
            selfNs: 20 * MS,
          }),
          callPath({
            awaitNs: 10 * MS,
            callPathId: 'p2',
            directChildNs: 0,
            inclusiveNs: 50 * MS,
            selfNs: 40 * MS,
          }),
        ],
      }),
    );
    expect(evidence.cpuMs).toBe(60);
    expect(evidence.awaitMs).toBe(40);
  });

  it('keeps await null when the store reported none', () => {
    const evidence = buildEvidence(
      telemetry({
        callPaths: [callPath({ awaitNs: null, callPathId: 'p1' })],
      }),
    );
    expect(evidence.awaitMs).toBe(null);
    expect(evidence.contexts[0].awaitMs).toBe(null);
  });

  it('keeps not-captured and lost values distinct', () => {
    const evidence = buildEvidence(
      telemetry({
        calls: [
          call({
            argsState: 'not_captured',
            callId: 'c1',
            errorState: 'lost:value_too_large',
            outputCid: 'bamlv_1_abc',
            outputState: 'available',
          }),
        ],
      }),
    );
    const values = evidence.spans[0].values;
    expect(values.args.availability).toEqual({ state: 'notCaptured' });
    expect(values.error.availability).toEqual({
      reason: 'value_too_large',
      state: 'lost',
    });
    expect(values.output.availability).toEqual({
      cid: 'bamlv_1_abc',
      state: 'available',
    });
  });

  it('marks timing incomplete when any context says so', () => {
    const evidence = buildEvidence(
      telemetry({
        callPaths: [
          callPath({ callPathId: 'p1' }),
          callPath({ callPathId: 'p2', timingComplete: false }),
        ],
      }),
    );
    expect(evidence.timingComplete).toBe(false);
  });

  it('flags spawned contexts, which overlap their parent in time', () => {
    const evidence = buildEvidence(
      telemetry({
        callPaths: [callPath({ callPathId: 'p1', edgeKind: 'spawn' })],
      }),
    );
    expect(evidence.contexts[0].spawn).toBe(true);
    expect(evidence.contexts[0].kind).toBe('spawn');
  });

  it('marks a function the project reports as an LLM call', () => {
    const evidence = buildEvidence(
      telemetry({
        callPaths: [callPath({ callPathId: 'p1', fqn: 'demo.FraudSignals' })],
      }),
      { llmFunctions: new Set(['FraudSignals']) },
    );
    expect(evidence.contexts[0].kind).toBe('llm');
  });

  it('names spawned threads and records their lineage', () => {
    const evidence = buildEvidence(
      telemetry({
        threads: [
          thread({ threadId: 'root' }),
          thread({
            kind: 'spawn',
            parentThreadId: 'root',
            spawnFqn: 'demo.WriteAuditLog',
            startedNs: 20 * MS,
            threadId: 'spawn-1',
          }),
        ],
      }),
    );
    const spawned = evidence.threads[1];
    expect(spawned.name).toBe('thread-1');
    expect(spawned.spawnedBy).toEqual({
      atMs: 20,
      fn: 'WriteAuditLog',
      thread: 'main',
    });
  });

  it('leaves per-lane busy and await unset rather than inventing them', () => {
    const evidence = buildEvidence(telemetry());
    expect(evidence.threads[0].busyMs).toBe(null);
    expect(evidence.threads[0].awaitMs).toBe(null);
  });

  it('reports value bodies as unreadable here, not as absent', () => {
    const evidence = buildEvidence(telemetry());
    expect(evidence.valuesReadable).toBe(false);
  });
});

describe('error captures', () => {
  it('shortens the throwing function and keeps the full stack', () => {
    const evidence = buildEvidence(telemetry({ errors: [errorCapture()] }));
    const error = evidence.errors[0];
    expect(error.fn).toBe('Describe');
    expect(error.stack).toEqual(['user.main', 'user.Render', 'user.Describe']);
    expect(error.stackComplete).toBe(true);
    expect(error.source_location).toEqual({
      end: null,
      file: 'baml_src/main.baml',
      line: 28,
      start: null,
      verification: 'unverified',
    });
  });

  it('carries origin, boundary and propagation from recorded raises', () => {
    const evidence = buildEvidence(
      telemetry({
        errors: [
          errorCapture({
            failedCallIds: ['c1', 'c2'],
            handlerFqn: 'user.main',
            originState: 'fresh',
            propagation: [
              {
                fqn: 'user.main',
                handlerFqn: 'user.main',
                kind: 'await',
                raiseId: 'r2',
                result: 'caught',
                site: {
                  end: 60,
                  file: 'baml_src/main.baml',
                  line: 40,
                  start: 49,
                  state: 'resolved',
                },
                threadId: 'thread-root',
              },
            ],
            raiseKind: 'native_boundary',
            throwSiteEnd: 30,
            throwSiteStart: 12,
            unwindResult: 'unhandled',
          }),
          errorCapture({
            errorId: 'r9',
            kind: 'rethrow',
            originCandidates: 2,
            originState: 'ambiguous',
            raiseKind: 'rethrow',
          }),
        ],
        execution: execution({ sourceState: 'stale' }),
      }),
    );
    const [origin, ambiguous] = evidence.errors;
    expect(origin.boundary).toBe(true);
    expect(origin.originState).toBe('fresh');
    expect(origin.failedCallIds).toEqual(['c1', 'c2']);
    expect(origin.unwindResult).toBe('unhandled');
    expect(origin.source_location).toEqual({
      end: 30,
      file: 'baml_src/main.baml',
      line: 28,
      start: 12,
      verification: 'stale',
    });
    expect(origin.propagation).toEqual([
      {
        fn: 'main',
        handlerFn: 'main',
        kind: 'await',
        raiseId: 'r2',
        result: 'caught',
        source: {
          end: 60,
          file: 'baml_src/main.baml',
          line: 40,
          start: 49,
          verification: 'stale',
        },
        threadId: 'thread-root',
      },
    ]);
    expect(ambiguous.originState).toBe('ambiguous');
    expect(ambiguous.originCandidates).toBe(2);
    expect(ambiguous.boundary).toBe(false);
    expect(ambiguous.propagation).toEqual([]);
  });

  it('older backends carry no origin and no propagation', () => {
    const [error] = buildEvidence(
      telemetry({ errors: [errorCapture()] }),
    ).errors;
    expect(error.originState).toBeNull();
    expect(error.propagation).toEqual([]);
    expect(error.failedCallIds).toEqual([]);
    expect(error.boundary).toBe(false);
  });

  it('parses a captured error value', () => {
    const evidence = buildEvidence(
      telemetry({
        errors: [
          errorCapture({
            value: '{"provider":"openai","status_code":400}',
            valueState: 'available',
          }),
        ],
      }),
    );
    expect(evidence.errors[0].value).toEqual({
      provider: 'openai',
      status_code: 400,
    });
  });

  it('unwraps a provider body nested as a JSON string', () => {
    const evidence = buildEvidence(
      telemetry({
        errors: [
          errorCapture({
            value: JSON.stringify({
              detail: 'http 400',
              raw_body: JSON.stringify({
                error: { message: "Invalid value: 'input_image'." },
              }),
            }),
            valueState: 'available',
          }),
        ],
      }),
    );
    expect(evidence.errors[0].value).toEqual({
      detail: 'http 400',
      raw_body: { error: { message: "Invalid value: 'input_image'." } },
    });
  });

  it('keeps a non-JSON value as the text it is', () => {
    const evidence = buildEvidence(
      telemetry({
        errors: [errorCapture({ value: 'boom', valueState: 'available' })],
      }),
    );
    expect(evidence.errors[0].value).toBe('boom');
  });

  it('leaves a string field alone when it only looks like JSON', () => {
    const evidence = buildEvidence(
      telemetry({
        errors: [
          errorCapture({
            value: JSON.stringify({ detail: '{not actually json' }),
            valueState: 'available',
          }),
        ],
      }),
    );
    expect(evidence.errors[0].value).toEqual({ detail: '{not actually json' });
  });

  it('says why a value is missing rather than showing nothing', () => {
    const evidence = buildEvidence(
      telemetry({
        errors: [
          errorCapture({ value: null, valueState: 'lost:value_too_large' }),
        ],
      }),
    );
    expect(evidence.errors[0].value).toBe(null);
    expect(evidence.errors[0].valueUnavailable).toEqual({
      reason: 'value_too_large',
      state: 'lost',
    });
  });
});

describe('captured values', () => {
  it('parses a hydrated value body', () => {
    const evidence = buildEvidence(
      telemetry({
        calls: [
          call({
            args: '{"subject":"a dog running on the beach"}',
            argsState: 'available',
            callId: 'c1',
          }),
        ],
      }),
    );
    expect(evidence.spans[0].values.args.body).toEqual({
      subject: 'a dog running on the beach',
    });
  });

  it('offers a media fetch only when the value holds media', () => {
    const evidence = buildEvidence(
      telemetry({
        calls: [
          call({
            args: '{"subject":"a dog"}',
            argsCid: 'bamlv_1_aaa',
            argsState: 'available',
            callId: 'c1',
            output:
              '{"_data":{"$media":"image","mime":"image/png","bytes_len":1641918}}',
            outputCid: 'bamlv_1_bbb',
            outputState: 'available',
          }),
        ],
      }),
    );
    const values = evidence.spans[0].values;
    expect(values.output.mediaCid).toBe('bamlv_1_bbb');
    expect(values.args.mediaCid).toBe(null);
  });

  it('finds media nested inside an argument object', () => {
    expect(
      holdsMedia({
        art: { _data: { $media: 'image', bytes_len: 10 } },
      }),
    ).toBe(true);
    expect(holdsMedia({ subject: 'a dog' })).toBe(false);
    expect(holdsMedia([{ _data: { $media: 'image' } }])).toBe(true);
  });

  it('keeps the availability reason when nothing hydrated', () => {
    const evidence = buildEvidence(
      telemetry({
        calls: [call({ args: null, argsState: 'not_captured', callId: 'c1' })],
      }),
    );
    expect(evidence.spans[0].values.args.body).toBe(null);
    expect(evidence.spans[0].values.args.availability).toEqual({
      state: 'notCaptured',
    });
  });
});

describe('subtree waiting', () => {
  it("rolls a transport leaf's wait up to the call that caused it", () => {
    const evidence = buildEvidence(
      telemetry({
        callPaths: [
          callPath({
            awaitNs: 0,
            callPathId: 'main',
            fqn: 'user.main',
            inclusiveNs: 52_000 * MS,
          }),
          callPath({
            awaitNs: 0,
            callPathId: 'draw',
            fqn: 'user.Draw',
            inclusiveNs: 44_000 * MS,
            parentCallPathId: 'main',
          }),
          callPath({
            awaitNs: 43_000 * MS,
            callPathId: 'send',
            fqn: 'baml.http._send',
            inclusiveNs: 43_100 * MS,
            parentCallPathId: 'draw',
          }),
        ],
      }),
    );
    const byId = new Map(evidence.contexts.map((c) => [c.id, c]));
    expect(byId.get('main')?.awaitMs).toBe(0);
    expect(byId.get('draw')?.awaitMs).toBe(0);
    expect(byId.get('main')?.subtreeAwaitMs).toBe(43_000);
    expect(byId.get('draw')?.subtreeAwaitMs).toBe(43_000);
    expect(byId.get('send')?.subtreeAwaitMs).toBe(43_000);
  });

  it('sums waiting across sibling branches', () => {
    const evidence = buildEvidence(
      telemetry({
        callPaths: [
          callPath({ awaitNs: 0, callPathId: 'root', inclusiveNs: 100 * MS }),
          callPath({
            awaitNs: 30 * MS,
            callPathId: 'a',
            parentCallPathId: 'root',
          }),
          callPath({
            awaitNs: 20 * MS,
            callPathId: 'b',
            parentCallPathId: 'root',
          }),
        ],
      }),
    );
    const root = evidence.contexts.find((c) => c.id === 'root');
    expect(root?.subtreeAwaitMs).toBe(50);
  });

  it('reports no waiting when none was recorded', () => {
    const evidence = buildEvidence(
      telemetry({
        callPaths: [callPath({ awaitNs: 0, callPathId: 'p1' })],
      }),
    );
    expect(evidence.contexts[0].subtreeAwaitMs).toBe(0);
  });
});

describe('errored calls without captures', () => {
  it('counts errors per call path even when no span was retained', () => {
    const evidence = buildEvidence(
      telemetry({
        callPaths: [
          callPath({
            callPathId: 'send',
            completedError: 1,
            completedOk: 0,
            fqn: 'baml.http._send',
          }),
          callPath({
            callPathId: 'invoke',
            completedError: 1,
            completedOk: 0,
            fqn: 'openai.internal.invoke',
          }),
          callPath({ callPathId: 'ok', fqn: 'user.main' }),
        ],
        calls: [],
        errors: [],
      }),
    );
    const errored = evidence.contexts.filter(
      (c) => c.errors != null && c.errors > 0,
    );
    expect(errored.map((c) => c.fn).sort()).toEqual(['_send', 'invoke']);
    expect(evidence.spans).toHaveLength(0);
    expect(evidence.errors).toHaveLength(0);
  });
});

describe('subtree waiting is order independent', () => {
  const leaf = () =>
    callPath({
      awaitNs: 40 * MS,
      callPathId: 'leaf',
      fqn: 'baml.http._send',
      parentCallPathId: 'root',
    });
  const root = () =>
    callPath({ awaitNs: 0, callPathId: 'root', fqn: 'user.main' });

  it('rolls waiting up whichever order the rows arrive in', () => {
    const parentFirst = buildEvidence(
      telemetry({ callPaths: [root(), leaf()] }),
    );
    const childFirst = buildEvidence(
      telemetry({ callPaths: [leaf(), root()] }),
    );
    const rootOf = (e: typeof parentFirst) =>
      e.contexts.find((c) => c.id === 'root')?.subtreeAwaitMs;
    expect(rootOf(parentFirst)).toBe(40);
    expect(rootOf(childFirst)).toBe(40);
  });

  it('still terminates on a cyclic parent chain', () => {
    const evidence = buildEvidence(
      telemetry({
        callPaths: [
          callPath({ awaitNs: 1 * MS, callPathId: 'a', parentCallPathId: 'b' }),
          callPath({ awaitNs: 2 * MS, callPathId: 'b', parentCallPathId: 'a' }),
        ],
      }),
    );
    expect(evidence.contexts).toHaveLength(2);
  });
});

describe('status honesty', () => {
  it('does not call a call with no end fact succeeded', () => {
    const evidence = buildEvidence(
      telemetry({
        calls: [
          call({ callId: 'c1', durationNs: null, endedNs: null, status: null }),
        ],
      }),
    );
    expect(evidence.spans[0].status).toBe('running');
  });

  it('still reads a terminal exit as a success', () => {
    const evidence = buildEvidence(
      telemetry({ calls: [call({ callId: 'c1', status: 'exited' })] }),
    );
    expect(evidence.spans[0].status).toBe('succeeded');
  });
});

describe('large executions', () => {
  it('does not overflow the stack on many spans', () => {
    const many = Array.from({ length: 200_000 }, (_, i) =>
      call({ callId: `c${i}`, startedNs: (i + 1) * MS }),
    );
    expect(() => buildEvidence(telemetry({ calls: many }))).not.toThrow();
  });
});

describe('source sites', () => {
  it('spawned lanes carry their spawn expression, roots none', () => {
    const evidence = buildEvidence(
      telemetry({
        execution: execution({ sourceState: 'verified' }),
        threads: [
          thread({ threadId: 'thread-root' }),
          thread({
            kind: 'spawn',
            parentThreadId: 'thread-root',
            spawnFqn: 'user.main',
            spawnSiteFile: 'baml_src/main.baml',
            spawnSiteLine: 12,
            spawnSiteState: 'resolved',
            startedNs: 5 * MS,
            threadId: 'thread-child',
          }),
        ],
      }),
    );
    const byId = new Map(evidence.threads.map((lane) => [lane.id, lane]));
    expect(byId.get('thread-root')?.spawnSite).toBeNull();
    expect(byId.get('thread-child')?.spawnSite).toEqual({
      end: null,
      file: 'baml_src/main.baml',
      line: 12,
      start: null,
      verification: 'verified',
    });
  });

  it('a call without a recorded site gets no invented one', () => {
    const evidence = buildEvidence(
      telemetry({
        calls: [
          call({
            callId: 'c-reentry',
            callSiteFile: null,
            callSiteLine: null,
            callSiteState: 'recursive_reentry',
          }),
        ],
      }),
    );
    expect(evidence.spans[0].source).toBeNull();
  });
});

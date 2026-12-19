import type { BamlJsValue } from '@b/pkg-proto';
import { applyRunPatch } from './execution-store';
import { decodeRunResultValue } from './run-store-projections';
import type { RunStoreClient, RunSubscriptionEvent } from './run-store-client';
import type { ValueBodyCache } from './value-body-cache';
import type { BoundaryId, Run } from './worker-protocol';

const TERMINAL_RUN_STATUS = new Set<Run['status']>([
  'succeeded',
  'failed',
  'cancelled',
  'panicked',
]);

export interface AwaitedRun {
  run: Run | null;
  status: Run['status'] | undefined;
  value: BamlJsValue | null;
}

export async function awaitRunCompletion(
  client: RunStoreClient,
  valueBodyCache: ValueBodyCache,
  boundaryId: BoundaryId,
  opts: { timeoutMs?: number } = {},
): Promise<AwaitedRun> {
  const timeoutMs = opts.timeoutMs ?? 30_000;
  const handle = client.subscribe(boundaryId);
  const iterator = handle.events[Symbol.asyncIterator]();
  let timeoutId: ReturnType<typeof setTimeout>;
  const timeout = new Promise<'timeout'>((resolve) => {
    timeoutId = setTimeout(() => resolve('timeout'), timeoutMs);
  });

  let run: Run | null = null;
  try {
    while (true) {
      const next = await Promise.race([
        iterator.next().catch((err) => {
          console.error('[awaitRunCompletion] subscription error:', err);
          return { done: true, value: undefined } as const;
        }),
        timeout,
      ]);
      if (next === 'timeout' || next.done) break;
      const event = next.value as RunSubscriptionEvent;
      if (event.type === 'snapshot') run = event.snapshot;
      else if (event.type === 'patch' && run)
        run = applyRunPatch(run, event.patch);
      else if (event.type === 'cursorExpired')
        run = await client.snapshot(boundaryId);
      if (run && TERMINAL_RUN_STATUS.has(run.status)) break;
    }
  } finally {
    clearTimeout(timeoutId!);
    void handle.unsubscribe();
  }

  if (!run || !TERMINAL_RUN_STATUS.has(run.status)) {
    return { run, status: run?.status, value: null };
  }

  const resultRef = run.result?.valueRef;
  if (resultRef) {
    try {
      await valueBodyCache.read(run.boundaryId, resultRef);
    } catch {
    }
  }
  const value = decodeRunResultValue(run, valueBodyCache);
  return { run, status: run.status, value };
}

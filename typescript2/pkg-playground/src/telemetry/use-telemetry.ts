import { useCallback, useEffect, useMemo, useRef, useState } from 'react';

import { RunCommandError, type RunStoreClient } from '../run-store-client';
import type {
  ExecutionTelemetry,
  TelemetryExecution,
} from '../worker-protocol';
import {
  buildEvidence,
  type Evidence,
  type ExecutionRow,
  toExecutionRow,
} from './evidence';

export interface TelemetryState {
  executions: ExecutionRow[];
  evidence: Evidence | null;
  selectedId: string | null;
  select: (executionId: string | null) => void;
  refresh: () => void;
  loading: boolean;
  storeMissing: boolean;
  error: string | null;
}

export interface UseTelemetryOptions {
  client: RunStoreClient;
  project: string | null;
  active: boolean;
  llmFunctions: ReadonlySet<string>;
  revision?: unknown;
  running?: boolean;
}

const RUNNING_POLL_MS = 2000;

const RECENT_INCOMPLETE_MS = 10 * 60_000;
const STALE_POLL_MS = 30_000;

const RUN_SETTLE_MS = 5000;

export function pollInterval(
  rows: readonly Pick<ExecutionRow, 'status' | 'startedMs'>[],
  now: number,
): number | null {
  let incomplete = false;
  for (const row of rows) {
    if (row.status === 'running') return RUNNING_POLL_MS;
    if (row.status !== 'incomplete') continue;
    if (row.startedMs != null && now - row.startedMs < RECENT_INCOMPLETE_MS) {
      return RUNNING_POLL_MS;
    }
    incomplete = true;
  }
  return incomplete ? STALE_POLL_MS : null;
}

const BUSY_CODE = 'telemetryBusy';

function isBusy(cause: unknown): boolean {
  return cause instanceof RunCommandError && cause.code === BUSY_CODE;
}

export function useTelemetry({
  client,
  project,
  active,
  llmFunctions,
  revision,
  running = false,
}: UseTelemetryOptions): TelemetryState {
  const [executions, setExecutions] = useState<TelemetryExecution[]>([]);
  const [telemetry, setTelemetry] = useState<ExecutionTelemetry | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [storeMissing, setStoreMissing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [reloadToken, setReloadToken] = useState(0);

  const listRequest = useRef(0);
  const detailRequest = useRef(0);
  const listPending = useRef(false);
  const detailPending = useRef(false);
  const executionsRef = useRef(executions);
  executionsRef.current = executions;
  const telemetryRef = useRef(telemetry);
  telemetryRef.current = telemetry;

  // biome-ignore lint/correctness/useExhaustiveDependencies: refetch triggers
  useEffect(() => {
    if (!active || !project) return;
    const request = ++listRequest.current;
    listPending.current = true;
    setLoading((current) => current || executionsRef.current.length === 0);
    setError(null);
    client
      .listExecutions(project)
      .then((result) => {
        if (request !== listRequest.current) return;
        setExecutions(result.executions);
        setStoreMissing(result.storeMissing);
      })
      .catch((cause: unknown) => {
        if (request !== listRequest.current || isBusy(cause)) return;
        setExecutions([]);
        setError(cause instanceof Error ? cause.message : String(cause));
      })
      .finally(() => {
        if (request !== listRequest.current) return;
        listPending.current = false;
        setLoading(false);
      });
  }, [active, client, project, reloadToken, revision]);

  // biome-ignore lint/correctness/useExhaustiveDependencies: refetch trigger
  useEffect(() => {
    if (!active || !project || !selectedId) {
      setTelemetry(null);
      return;
    }
    const request = ++detailRequest.current;
    detailPending.current = true;
    setLoading((current) => current || telemetryRef.current == null);
    setError(null);
    client
      .openExecution(project, selectedId)
      .then((result) => {
        if (request !== detailRequest.current) return;
        setTelemetry(result);
      })
      .catch((cause: unknown) => {
        if (request !== detailRequest.current || isBusy(cause)) return;
        setTelemetry(null);
        setError(cause instanceof Error ? cause.message : String(cause));
      })
      .finally(() => {
        if (request !== detailRequest.current) return;
        detailPending.current = false;
        setLoading(false);
      });
  }, [active, client, project, selectedId, reloadToken]);

  // biome-ignore lint/correctness/useExhaustiveDependencies: reset on project
  useEffect(() => {
    setSelectedId(null);
  }, [project]);

  const [settleUntil, setSettleUntil] = useState(0);
  const settled = useRef({ project, revision });
  useEffect(() => {
    const last = settled.current;
    settled.current = { project, revision };
    if (last.project !== project) {
      setSettleUntil(0);
      return;
    }
    if (Object.is(last.revision, revision)) return;
    setSettleUntil(Date.now() + RUN_SETTLE_MS);
  }, [project, revision]);

  const rows = useMemo(() => executions.map(toExecutionRow), [executions]);
  const poll = useMemo(() => {
    const now = Date.now();
    return running || now < settleUntil
      ? RUNNING_POLL_MS
      : pollInterval(rows, now);
  }, [rows, running, settleUntil]);

  useEffect(() => {
    if (!active || !project || poll == null) return;
    const timer = setInterval(() => {
      if (!listPending.current && !detailPending.current) {
        setReloadToken((token) => token + 1);
      }
    }, poll);
    return () => clearInterval(timer);
  }, [active, project, poll]);
  const evidence = useMemo(
    () => (telemetry ? buildEvidence(telemetry, { llmFunctions }) : null),
    [llmFunctions, telemetry],
  );

  const select = useCallback((executionId: string | null) => {
    setSelectedId(executionId);
  }, []);
  const refresh = useCallback(() => {
    setReloadToken((token) => token + 1);
  }, []);

  return {
    error,
    evidence,
    executions: rows,
    loading,
    refresh,
    select,
    selectedId,
    storeMissing,
  };
}

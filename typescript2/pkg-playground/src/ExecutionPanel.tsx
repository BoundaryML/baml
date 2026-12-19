/** biome-ignore-all lint/style/useFilenamingConvention: preserve the public component filename */
import type { BamlJsValue } from '@b/pkg-proto';
import {
  KeyRound,
  Loader2,
  PanelLeft,
  Play,
  Settings,
  Square,
} from 'lucide-react';
import type { ChangeEvent, FC } from 'react';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { ArgsForm } from './ArgsForm';
import {
  isPlainObject,
  reconcileArgs,
  typeLookupFrom,
} from './args-form-model';
import { ApiKeysDialog } from './components/ApiKeysDialog';
import { CopyButton } from './components/CopyButton';
import { ErrorDisplay } from './components/ErrorDisplay';
import { MetadataBadges } from './components/MetadataBadges';
import { PromptStats } from './components/PromptStats';
import { Button } from './components/ui/button';
import { CodeBlock } from './components/ui/code-block';
import { Input } from './components/ui/input';
import { Tabs, TabsContent, TabsList, TabsTrigger } from './components/ui/tabs';
import { ToggleGroup } from './components/ui/toggle-group';
import {
  Tooltip,
  TooltipContent,
  TooltipProvider,
  TooltipTrigger,
} from './components/ui/tooltip';
import {
  selectDefaultFunctionName,
  selectMainFunctionName,
} from './default-function-selection';
import { useEnvVars } from './envAtoms';
import type { ExecutionStoreSnapshot } from './execution-store';
import { createExecutionStore, type ExecutionStore } from './execution-store';
import { FunctionSidebar } from './FunctionSidebar';
import { setGatewayEnabled } from './gateway';
import { GraphView } from './graph/GraphView';
import { findLatestGraphRunSnapshot } from './graph-run-selection';
import { cn } from './lib/utils';
import { projectLabels, toProjectEntry } from './project-label';
import { BOUNDARY_PROXY_URL_KEY, getProxyEnvVarConfig } from './proxy-config';
import { ResultDisplay } from './ResultDisplay';
import { RunOutputTerminal } from './RunOutputTerminal';
import { registerBuiltinResultRenderers } from './renderers/registerBuiltins';
import type { ResultRendererProps } from './result-renderers';
import {
  applyProjectUpdateToGating,
  isRunGated,
  markProjectNotReady,
  NO_NOT_READY_PROJECTS,
  type NotReadyProjects,
} from './run-gating';
import {
  createRunStoreClient,
  isProjectNotReadyError,
} from './run-store-client';
import {
  decodeRunResultValue,
  type RunStoreDisplayRun,
  runToDisplayRun,
} from './run-store-projections';
import type { RuntimePort } from './runtime-port';
import {
  parseSerializedTestTreeJson,
  type SerializedTestDef,
  type SerializedTestSet,
} from './serialized-test-tree';
import { companionFunctionName } from './shared/companion-functions';
import { TelemetryView } from './telemetry/TelemetryView';
import { useTelemetry } from './telemetry/use-telemetry';
import { collectLatestTestRunResults } from './test-run-results';
import { createValueBodyCache } from './value-body-cache';
import type {
  BoundaryId,
  ControlFlowGraph,
  CursorContext,
  FetchLogEntry,
  FunctionInfo,
  ProjectUpdate,
  Run,
  RunStatus,
  SourceNavigationTarget,
  WorkerOutMessage,
} from './worker-protocol';

registerBuiltinResultRenderers();

const LOGS_PANEL_DEFAULT_HEIGHT = 180;
const LOGS_PANEL_MIN_HEIGHT = 40;
const LOGS_PANEL_MAX_HEIGHT = 620;
const LOGS_PANEL_RESERVED_HEIGHT = 260;

const IS_MAC =
  typeof navigator !== 'undefined' && /Mac|iP/.test(navigator.platform);
const RUN_SHORTCUT_HINT = IS_MAC ? '⌘↵' : 'Ctrl+↵';

function tryFormatJson(str: string): string {
  try {
    return JSON.stringify(JSON.parse(str), null, 2);
  } catch {
    return str;
  }
}

function isTerminalRunStatus(status: RunStatus): boolean {
  return (
    status === 'succeeded' ||
    status === 'failed' ||
    status === 'cancelled' ||
    status === 'panicked'
  );
}

type RunScopedEnvRequest = { boundaryId: BoundaryId; envRequestId: string };
type PendingEnvDialogRequest = {
  variable: string;
  runScoped: RunScopedEnvRequest | null;
};

function findPendingEnvRequest(
  runs: Run[],
  requestId: string,
  variable: string,
): RunScopedEnvRequest | null {
  for (const run of runs) {
    for (const payload of run.payloads) {
      const kind = payload.kind;
      if (
        kind.type === 'envRequested' &&
        kind.requestId === requestId &&
        kind.key === variable &&
        kind.state === 'pending'
      ) {
        return { boundaryId: run.boundaryId, envRequestId: kind.requestId };
      }
    }
  }
  return null;
}

function stringifyResult(value: BamlJsValue): string {
  return JSON.stringify(
    value,
    (_, v) => (typeof v === 'bigint' ? v.toString() : v),
    2,
  );
}

type PendingTestTarget = {
  project: string;
  kind: 'test' | 'testset';
  name: string;
};

function testTargetMatches(candidate: string, target: string): boolean {
  return (
    candidate === target ||
    candidate.endsWith(`/${target}`) ||
    candidate.split('/').pop() === target
  );
}

function isExpandedTestSet(def: SerializedTestDef): def is SerializedTestSet {
  return Array.isArray((def as { items?: unknown }).items);
}

function findTestNameInTree(
  items: SerializedTestDef[],
  target: string,
): string | null {
  for (const item of items) {
    if ('type' in item && item.type === 'test') {
      if (testTargetMatches(item.name, target)) return item.name;
      continue;
    }
    if (isExpandedTestSet(item)) {
      const found = findTestNameInTree(item.items, target);
      if (found) return found;
    }
  }
  return null;
}

function collectAllTestNames(item: SerializedTestDef): string[] {
  if ('type' in item && item.type === 'test') return [item.name];
  if (!isExpandedTestSet(item)) return [];
  return item.items.flatMap(collectAllTestNames);
}

function collectTestNamesInSet(
  items: SerializedTestDef[],
  target: string,
): string[] | 'pending' | null {
  for (const item of items) {
    if ('type' in item && item.type === 'lazyTestSet') {
      if (testTargetMatches(item.name, target)) return 'pending';
      continue;
    }
    if (!isExpandedTestSet(item)) continue;
    if (testTargetMatches(item.name, target)) return collectAllTestNames(item);
    const nested = collectTestNamesInSet(item.items, target);
    if (nested !== null) return nested;
  }
  return null;
}

function hasLazyTestSets(items: SerializedTestDef[]): boolean {
  for (const item of items) {
    if ('type' in item && item.type === 'lazyTestSet') return true;
    if (isExpandedTestSet(item) && hasLazyTestSets(item.items)) return true;
  }
  return false;
}

function isInternalFunction(fn: FunctionInfo): boolean {
  return fn.origin != null && fn.origin !== 'userDefined';
}

function formatBuildTime(epochSecs: number): {
  absolute: string;
  relative: string;
} {
  const d = new Date(epochSecs * 1000);
  const absolute = d.toLocaleTimeString([], {
    hour: '2-digit',
    hour12: false,
    minute: '2-digit',
    second: '2-digit',
  });
  const delta = Math.floor(Date.now() / 1000) - epochSecs;
  let relative: string;
  if (delta < 60) relative = `${delta}s ago`;
  else if (delta < 3600) relative = `${Math.floor(delta / 60)}m ago`;
  else if (delta < 86400) relative = `${Math.floor(delta / 3600)}h ago`;
  else relative = `${Math.floor(delta / 86400)}d ago`;
  return { absolute, relative };
}

export interface ExecutionPanelProps {
  port: RuntimePort;
  connectionVersion?: number;
  resultRenderers?: Record<string, FC<ResultRendererProps>>;
  onReload?: () => void;
  onNavigateToSource?: (source: SourceNavigationTarget) => void;
  onSelectedProjectChange?: (project: string | null) => void;
  initialTab?: 'run' | 'graph' | 'telemetry' | 'prompt' | 'curl';
  initialFunctionName?: string;
  initialTestName?: string;
  initialTestsetName?: string;
  initialArgsJson?: string;
  argsByFunction?: Record<string, string>;
  initialSidebarOpen?: boolean;
}

const ORIGINAL_URL_HEADER = 'baml-original-url';

function findHeaderValue(
  headers: Record<string, string> | null | undefined,
  name: string,
): string | undefined {
  if (!headers) return undefined;
  const lower = name.toLowerCase();
  for (const key of Object.keys(headers)) {
    if (key.toLowerCase() === lower) return headers[key];
  }
  return undefined;
}

const RequestUrlLabel: FC<{
  url: string;
  requestHeaders: Record<string, string> | null | undefined;
}> = ({ url, requestHeaders }) => {
  const original = findHeaderValue(requestHeaders, ORIGINAL_URL_HEADER);
  let display = url;
  let via: string | null = null;
  if (original && original !== '<redacted>') {
    try {
      const parsed = new URL(url);
      display = `${original.replace(/\/+$/, '')}${parsed.pathname}${parsed.search}`;
      via = parsed.origin;
    } catch {
    }
  }
  return (
    <span className="text-vsc-text flex-1 overflow-hidden text-ellipsis whitespace-nowrap text-[11px]">
      {display}
      {via && <span className="text-vsc-text-faint"> (via {via})</span>}
    </span>
  );
};

interface CollectionDebugState {
  id: number;
  fetchLogs: FetchLogEntry[];
  error: string | null;
  status: 'success' | 'error';
}

interface CollectionDebugViewProps {
  state: CollectionDebugState;
  expandedLogId: number | null;
  setExpandedLogId: (id: number | null) => void;
}

const CollectionDebugView: FC<CollectionDebugViewProps> = ({
  state,
  expandedLogId,
  setExpandedLogId,
}) => {
  const hasError = state.status === 'error';
  const errorMessage = state.error || 'Unknown expansion error';
  return (
    <div className="flex-1 flex flex-col min-h-0">
      <div className="flex items-center gap-1.5 px-2.5 py-1.5 bg-vsc-surface border-b border-vsc-border shrink-0">
        <span
          className={cn(
            'w-1.5 h-1.5 rounded-full shrink-0',
            hasError ? 'bg-vsc-red' : 'bg-vsc-green',
          )}
        />
        <span className="text-vsc-accent font-semibold text-[11px]">
          Test collection
        </span>
        <span className="text-vsc-text-faint text-[10px] flex-1">
          {hasError ? 'expansion error' : 'collection fetch logs'}
        </span>
        <span className="text-vsc-text-faint text-[10px]">
          {state.fetchLogs.length} request
          {state.fetchLogs.length !== 1 ? 's' : ''}
        </span>
      </div>
      {hasError && (
        <div className="px-2.5 py-2 bg-vsc-surface border-b border-vsc-border">
          <div className="text-[10px] font-semibold text-red-500 mb-1 uppercase tracking-wide">
            Expansion Error
          </div>
          <pre className="text-[11px] text-vsc-text whitespace-pre-wrap font-vsc-mono bg-vsc-bg p-2 rounded border border-vsc-border overflow-auto max-h-[300px]">
            {errorMessage}
          </pre>
        </div>
      )}
      <div className="flex-1 overflow-auto font-vsc-mono text-xs bg-vsc-bg">
        {state.fetchLogs.length === 0 && !hasError && (
          <div className="p-5 text-center text-vsc-text-faint text-[11px]">
            No fetch logs — collection may not have made any HTTP requests
          </div>
        )}
        {state.fetchLogs.map((log) => {
          const isExp = expandedLogId === log.id;
          const statusColorCls =
            log.status === null
              ? 'text-vsc-text-muted'
              : log.status >= 200 && log.status < 300
                ? 'text-vsc-green'
                : log.status === 0
                  ? 'text-vsc-red'
                  : 'text-vsc-yellow';
          return (
            <div key={`cl-${log.id}`}>
              <button
                className="flex w-full items-center gap-1.5 border-0 border-b border-vsc-border-subtle bg-transparent py-0.5 pr-2.5 pl-[22px] text-left cursor-pointer"
                onClick={() => setExpandedLogId(isExp ? null : log.id)}
                type="button"
              >
                <span className={`${statusColorCls} font-semibold text-[11px]`}>
                  {log.status ?? '...'}
                </span>
                <span className="text-vsc-text-faint text-[10px]">
                  {log.method}
                </span>
                <RequestUrlLabel
                  requestHeaders={log.requestHeaders}
                  url={log.url}
                />
                {log.durationMs != null && (
                  <span className="text-vsc-text-faint text-[10px]">
                    {log.durationMs}ms
                  </span>
                )}
                <span className="text-vsc-text-faint text-[9px]">
                  {isExp ? '\u25B4' : '\u25BE'}
                </span>
              </button>
              {isExp && (
                <div className="py-2 pr-2.5 pl-[22px] flex flex-col gap-2 border-b border-vsc-border">
                  {log.error && (
                    <CodeBlock variant="error">{log.error}</CodeBlock>
                  )}
                  <div>
                    <div className="text-[10px] font-semibold text-vsc-text-muted mb-0.5 uppercase tracking-wide">
                      Request Headers
                    </div>
                    <CodeBlock>
                      {JSON.stringify(log.requestHeaders, null, 2)}
                    </CodeBlock>
                  </div>
                  {log.requestBody && (
                    <div>
                      <div className="text-[10px] font-semibold text-vsc-text-muted mb-0.5 uppercase tracking-wide">
                        Request Body
                      </div>
                      <CodeBlock>{tryFormatJson(log.requestBody)}</CodeBlock>
                    </div>
                  )}
                  {log.responseBody != null && (
                    <div>
                      <div className="text-[10px] font-semibold text-vsc-text-muted mb-0.5 uppercase tracking-wide">
                        Response Body
                      </div>
                      <CodeBlock>{tryFormatJson(log.responseBody)}</CodeBlock>
                    </div>
                  )}
                </div>
              )}
            </div>
          );
        })}
      </div>
    </div>
  );
};

export const ExecutionPanel: FC<ExecutionPanelProps> = ({
  port,
  connectionVersion,
  resultRenderers,
  onReload,
  onNavigateToSource,
  onSelectedProjectChange,
  initialTab,
  initialFunctionName,
  initialTestName,
  initialTestsetName,
  initialArgsJson,
  argsByFunction,
  initialSidebarOpen = true,
}) => {
  const runStoreClient = useMemo(() => createRunStoreClient(port), [port]);
  const executionStore = useMemo(
    () => createExecutionStore(runStoreClient),
    [runStoreClient],
  );
  const valueBodyCache = useMemo(
    () => createValueBodyCache(runStoreClient),
    [runStoreClient],
  );
  const pendingExecutionStoreDisposalsRef = useRef(
    new Map<ExecutionStore, ReturnType<typeof setTimeout>>(),
  );
  const [executionSnapshot, setExecutionSnapshot] =
    useState<ExecutionStoreSnapshot>(() => executionStore.getSnapshot());
  const [valueBodyCacheVersion, setValueBodyCacheVersion] = useState(0);
  const [argsJsonByBoundaryId, setArgsJsonByBoundaryId] = useState<
    Record<string, string>
  >({});

  useEffect(() => {
    setExecutionSnapshot(executionStore.getSnapshot());
    return executionStore.subscribe(setExecutionSnapshot);
  }, [executionStore]);

  useEffect(
    () =>
      valueBodyCache.subscribe(() => {
        setValueBodyCacheVersion((version) => version + 1);
      }),
    [valueBodyCache],
  );

  useEffect(() => {
    const pendingDispose =
      pendingExecutionStoreDisposalsRef.current.get(executionStore);
    if (pendingDispose) {
      clearTimeout(pendingDispose);
      pendingExecutionStoreDisposalsRef.current.delete(executionStore);
    }

    return () => {
      const timer = setTimeout(() => {
        pendingExecutionStoreDisposalsRef.current.delete(executionStore);
        executionStore.dispose();
      }, 0);
      pendingExecutionStoreDisposalsRef.current.set(executionStore, timer);
    };
  }, [executionStore]);

  const [projectRoots, setProjectRoots] = useState<string[]>([]);
  const [projectNames, setProjectNames] = useState<Record<string, string>>({});
  const projectTabLabels = useMemo(
    () =>
      projectLabels(
        projectRoots.map((path) => ({ name: projectNames[path], path })),
      ),
    [projectRoots, projectNames],
  );
  const [projectUpdates, setProjectUpdates] = useState<
    Record<string, ProjectUpdate>
  >({});
  const [notReadyProjects, setNotReadyProjects] = useState<NotReadyProjects>(
    NO_NOT_READY_PROJECTS,
  );
  const [testTree, setTestTree] = useState<SerializedTestDef[] | null>(null);
  const [collectionCallId, setCollectionCallId] = useState<number | null>(null);
  const [generation, setGeneration] = useState<number>(0);
  const [testStartErrors, setTestStartErrors] = useState<Map<string, string>>(
    new Map(),
  );
  const [failedExpands, setFailedExpands] = useState<Set<string>>(new Set());
  const [collectionDebug, setCollectionDebug] =
    useState<CollectionDebugState | null>(null);
  const [viewingCollection, setViewingCollection] = useState(false);
  const [viewingTestRun, setViewingTestRun] = useState(false);
  const [selectedProject, setSelectedProject] = useState<string | null>(null);
  const [pendingTestTarget, setPendingTestTarget] =
    useState<PendingTestTarget | null>(null);

  const [selectedFn, setSelectedFn] = useState<string | null>(null);
  const [selectedTestName, setSelectedTestName] = useState<string | null>(null);
  const graphTargetName = selectedTestName ?? selectedFn;
  const [selectedGraphRunId, setSelectedGraphRunId] =
    useState<BoundaryId | null>(null);
  const [showInternalFunctions, setShowInternalFunctions] = useState(false);
  const [argsJson, setArgsJson] = useState(initialArgsJson ?? '{}');
  const [argsMode, setArgsMode] = useState<'form' | 'raw'>('form');
  const typedArgsByFnRef = useRef<Record<string, string>>({});

  const displayRuns = useMemo(
    () =>
      executionSnapshot.runs
        .map((run) =>
          runToDisplayRun(run, argsJsonByBoundaryId, valueBodyCache),
        )
        .filter((run): run is RunStoreDisplayRun => run != null),
    [
      executionSnapshot.runs,
      argsJsonByBoundaryId,
      valueBodyCache,
      valueBodyCacheVersion,
    ],
  );
  const functionRuns = useMemo(
    () =>
      displayRuns.filter(
        (run) =>
          run.kind === 'function' &&
          (!selectedProject || run.projectId === selectedProject),
      ),
    [displayRuns, selectedProject],
  );
  const testRuns = useMemo(
    () =>
      displayRuns.filter(
        (run) =>
          run.kind === 'test' &&
          (!selectedProject || run.projectId === selectedProject) &&
          run.projectGeneration === generation,
      ),
    [displayRuns, generation, selectedProject],
  );
  const testRunResults = useMemo(
    () => collectLatestTestRunResults(testRuns, testStartErrors),
    [testRuns, testStartErrors],
  );
  const [expandedLogId, setExpandedLogId] = useState<number | null>(null);
  const outputRef = useRef<HTMLDivElement>(null);
  const promptContentRef = useRef<HTMLDivElement>(null);

  const [controlFlowGraph, setControlFlowGraph] =
    useState<ControlFlowGraph | null>(null);
  const workflowCfgCacheRef = useRef<Map<string, ControlFlowGraph>>(new Map());
  const workflowCfgResponsesRef = useRef<Map<string, ControlFlowGraph | null>>(
    new Map(),
  );
  const cfgRequestSequenceRef = useRef(0);
  const cfgRequestIdsRef = useRef<Map<string, number>>(new Map());
  const [workflowCacheVersion, setWorkflowCacheVersion] = useState(0);
  const [activeTab, setActiveTab] = useState<
    'run' | 'graph' | 'telemetry' | 'prompt' | 'curl'
  >(initialTab ?? 'run');
  const [highlightedNodeId, setHighlightedNodeId] = useState<number | null>(
    null,
  );
  const [cursorOffset, setCursorOffset] = useState<number | null>(null);

  const [workflowContext, setWorkflowContext] = useState<{
    functionName: string;
    workflows: string[];
  } | null>(null);
  const [promptPreviewResult, setPromptPreviewResult] =
    useState<BamlJsValue | null>(null);
  const [curlPreviewResult, setCurlPreviewResult] =
    useState<BamlJsValue | null>(null);
  const [promptPreviewError, setPromptPreviewError] = useState<string | null>(
    null,
  );
  const [curlPreviewError, setCurlPreviewError] = useState<string | null>(null);
  const [previewLoading, setPreviewLoading] = useState(false);
  const [sidebarOpen, setSidebarOpen] = useState(initialSidebarOpen);
  const [sidebarWidth, setSidebarWidth] = useState(168);
  const [showSettingsMenu, setShowSettingsMenu] = useState(false);
  const [logsPanelHeight, setLogsPanelHeight] = useState(
    LOGS_PANEL_DEFAULT_HEIGHT,
  );
  const panelRef = useRef<HTMLDivElement | null>(null);
  const resizingRef = useRef(false);
  const [resultModes, setResultModes] = useState<
    Record<string, 'parsed' | 'raw'>
  >({});
  const [runValidationError, setRunValidationError] = useState<string | null>(
    null,
  );

  const [showApiKeysDialog, setShowApiKeysDialog] = useState(false);
  const showApiKeysDialogRef = useRef(false);

  const [diagsExpanded, setDiagsExpanded] = useState(false);
  const [buildTime, setBuildTime] = useState<number | null>(null);
  const [wasmPanic, setWasmPanic] = useState<{
    message: string;
    stack?: string;
  } | null>(null);
  const {
    envVars,
    knownRequiredKeys,
    shellEnvVars,
    shellOverriddenKeys,
    shellDeletedKeys,
    addEnvVar,
    removeEnvVar,
    importEnvVars,
    addRequiredKey,
    addShellEnvVar,
    importShellEnvVars,
    revertToShell,
  } = useEnvVars(port);
  const pendingEnvRequestsRef = useRef<Map<number, PendingEnvDialogRequest>>(
    new Map(),
  );

  const envVarsRef = useRef(envVars);
  useEffect(() => {
    envVarsRef.current = envVars;
  }, [envVars]);
  const executionRunsRef = useRef(executionSnapshot.runs);
  useEffect(() => {
    executionRunsRef.current = executionSnapshot.runs;
    for (const [id, pending] of pendingEnvRequestsRef.current) {
      if (pending.runScoped) continue;
      const runScoped = findPendingEnvRequest(
        executionSnapshot.runs,
        String(id),
        pending.variable,
      );
      if (runScoped) {
        pendingEnvRequestsRef.current.set(id, { ...pending, runScoped });
      }
    }
  }, [executionSnapshot.runs]);

  useEffect(() => {
    onSelectedProjectChange?.(selectedProject);
  }, [onSelectedProjectChange, selectedProject]);

  const workflowRouteForRef = useRef<
    (fn: string) => { roots: string[]; firstHop: Map<string, string> }
  >(() => ({ firstHop: new Map(), roots: [] }));
  const pendingHighlightRef = useRef<{ fn: string; nodeId: number } | null>(
    null,
  );
  const selectedFnRef = useRef(selectedFn);
  useEffect(() => {
    selectedFnRef.current = selectedFn;
  }, [selectedFn]);
  useEffect(() => {
    if (selectedFn && selectedTestName) {
      setSelectedTestName(null);
    }
  }, [selectedFn, selectedTestName]);
  const selectedTestNameRef = useRef(selectedTestName);
  useEffect(() => {
    selectedTestNameRef.current = selectedTestName;
  }, [selectedTestName]);
  const graphTargetNameRef = useRef(graphTargetName);
  useEffect(() => {
    graphTargetNameRef.current = graphTargetName;
  }, [graphTargetName]);
  const testGraphRequestsRef = useRef(new Set<string>());
  const pendingTestSourceNavigationRef = useRef<string | null>(null);
  const controlFlowGraphRef = useRef(controlFlowGraph);
  useEffect(() => {
    controlFlowGraphRef.current = controlFlowGraph;
  }, [controlFlowGraph]);
  const graphNavigationRef = useRef<{
    nodeId: number;
    startOffset: number;
    endOffset: number;
    expiresAt: number;
  } | null>(null);

  const pendingLogsRef = useRef<Map<number, FetchLogEntry[]>>(new Map());

  function graphNodeOwnerFunction(
    node: ControlFlowGraph['nodes'][string],
  ): string | null {
    return node.logFilterKey.split('|', 1)[0] || null;
  }

  function setSourceExprIndexEntry(
    map: Map<number, number>,
    sourceExpr: number,
    nodeId: number,
    nodeType: string,
    preferred: Set<string>,
  ) {
    if (preferred.has(nodeType) || !map.has(sourceExpr)) {
      map.set(sourceExpr, nodeId);
    }
  }

  function buildSourceExprIndexes(
    graph: ControlFlowGraph | null,
    functionName: string | null,
  ): { owner: Map<number, number>; any: Map<number, number> } {
    const owner = new Map<number, number>();
    const any = new Map<number, number>();
    if (!graph) return { any, owner };
    const preferred = new Set([
      'otherScope',
      'loop',
      'branchGroup',
      'headerContextEnter',
    ]);
    for (const [, node] of Object.entries(graph.nodes)) {
      if (node.sourceExpr == null) continue;
      setSourceExprIndexEntry(
        any,
        node.sourceExpr,
        node.id,
        node.nodeType,
        preferred,
      );
      if (functionName && graphNodeOwnerFunction(node) === functionName) {
        setSourceExprIndexEntry(
          owner,
          node.sourceExpr,
          node.id,
          node.nodeType,
          preferred,
        );
      }
    }
    return { any, owner };
  }

  function resolveCandidatesToNodeId(
    graph: ControlFlowGraph | null,
    candidates: number[],
    functionName: string | null,
  ): number | null {
    if (!graph || candidates.length === 0) return null;
    const index = buildSourceExprIndexes(graph, functionName);
    for (const exprId of candidates) {
      const nodeId = index.owner.get(exprId);
      if (nodeId != null) return nodeId;
    }
    for (const exprId of candidates) {
      const nodeId = index.any.get(exprId);
      if (nodeId != null) return nodeId;
    }
    return null;
  }

  function functionNameAliases(functionName: string): string[] {
    const shortName = functionName.split('.').pop();
    return shortName && shortName !== functionName
      ? [functionName, shortName]
      : [functionName];
  }

  function labelCalleeName(label: string): string {
    const trimmed = label.trim();
    const optionalCallStart = trimmed.indexOf('?.(');
    if (optionalCallStart >= 0)
      return trimmed.slice(0, optionalCallStart).trim();

    const callStart = trimmed.indexOf('(');
    if (callStart >= 0) return trimmed.slice(0, callStart).trim();

    return trimmed;
  }

  function nodeLabelMatchesFunctionName(
    label: string,
    functionName: string,
  ): boolean {
    const calleeName = labelCalleeName(label);
    return functionNameAliases(functionName).some(
      (name) => calleeName === name,
    );
  }

  function nodeMatchesFunctionName(
    node: ControlFlowGraph['nodes'][string],
    functionName: string,
  ): boolean {
    const aliases = functionNameAliases(functionName);
    if (node.calleeName && aliases.includes(node.calleeName)) return true;
    return nodeLabelMatchesFunctionName(node.label, functionName);
  }

  function resolveNodeByFunctionName(
    graph: ControlFlowGraph | null,
    funcName: string,
  ): number | null {
    if (!graph || !funcName) return null;
    for (const [, node] of Object.entries(graph.nodes)) {
      if (nodeMatchesFunctionName(node, funcName)) return node.id;
    }
    return null;
  }

  function handleGraphNodeClick(nodeId: number) {
    setHighlightedNodeId(nodeId);

    const source = (controlFlowGraph ?? controlFlowGraphRef.current)?.nodes[
      String(nodeId)
    ]?.sourceSpan;
    if (source && onNavigateToSource) {
      if (source.startOffset != null && source.endOffset != null) {
        graphNavigationRef.current = {
          endOffset: source.endOffset,
          expiresAt: performance.now() + 1000,
          nodeId,
          startOffset: source.startOffset,
        };
      }
      onNavigateToSource(source);
    }
  }

  function handleCursorContext(ctx: CursorContext) {
    setCursorOffset(ctx.cursorOffset ?? null);

    const graphNavigation = graphNavigationRef.current;
    if (
      graphNavigation &&
      performance.now() <= graphNavigation.expiresAt &&
      ctx.cursorOffset != null &&
      ctx.cursorOffset >= graphNavigation.startOffset &&
      ctx.cursorOffset <= graphNavigation.endOffset
    ) {
      setHighlightedNodeId(graphNavigation.nodeId);
      graphNavigationRef.current = null;
      return;
    }
    if (graphNavigation && performance.now() > graphNavigation.expiresAt) {
      graphNavigationRef.current = null;
    }

    if (!ctx.functionName) return;

    const currentFn = selectedFnRef.current;
    const cachedGraph = controlFlowGraphRef.current;

    const candidates = ctx.sourceExprCandidates ?? [];
    const sourceExprFunctionName =
      ctx.sourceExprFunctionName ?? ctx.functionName;
    const nodeId =
      resolveCandidatesToNodeId(
        cachedGraph,
        candidates,
        sourceExprFunctionName,
      ) ??
      (ctx.sourceExprId != null
        ? resolveNodeByFunctionName(cachedGraph, ctx.functionName)
        : null);
    const isCallSite = sourceExprFunctionName !== ctx.functionName;

    if (nodeId != null && sourceExprFunctionName === currentFn) {
      setHighlightedNodeId(nodeId);
      return;
    }

    if (nodeId != null && ctx.workflowMemberships.includes(currentFn ?? '')) {
      setHighlightedNodeId(nodeId);
      return;
    }

    if (isCallSite) {
      if (sourceExprFunctionName !== currentFn) {
        setSelectedFn(sourceExprFunctionName);
        setViewingCollection(false);
        setViewingTestRun(false);
        setHighlightedNodeId(null);
      }
      setWorkflowContext(null);
      return;
    }

    const route = workflowRouteForRef.current(ctx.functionName);
    const workflows =
      route.roots.length > 0 ? route.roots : ctx.workflowMemberships;
    const root =
      currentFn && workflows.includes(currentFn) ? currentFn : workflows[0];
    if (root) {
      const hop = route.firstHop.get(root) ?? ctx.functionName;
      const target =
        findCallSiteNode(root, ctx.functionName) ?? findCallSiteNode(root, hop);
      if (root !== currentFn) {
        pendingHighlightRef.current =
          target != null ? { fn: root, nodeId: target } : null;
        setSelectedFn(root);
        setViewingCollection(false);
        setViewingTestRun(false);
        setHighlightedNodeId(null);
      } else if (target != null) {
        setHighlightedNodeId(target);
      }
      setWorkflowContext(
        workflows.length > 1
          ? { functionName: ctx.functionName, workflows }
          : null,
      );
      return;
    }
    if (ctx.functionName !== currentFn) {
      setSelectedFn(ctx.functionName);
      setViewingCollection(false);
      setViewingTestRun(false);
      setHighlightedNodeId(null);
    }
    setWorkflowContext(null);
  }

  function handleControlFlowGraphResult(
    targetName: string,
    graph: ControlFlowGraph | null,
    requestId?: number,
  ) {
    if (
      requestId != null &&
      cfgRequestIdsRef.current.get(targetName) !== requestId
    ) {
      return;
    }
    const isTestGraph = testGraphRequestsRef.current.has(targetName);
    if (!isTestGraph) {
      workflowCfgResponsesRef.current.set(targetName, graph);
      setWorkflowCacheVersion((version) => version + 1);
      if (graph) {
        workflowCfgCacheRef.current.set(targetName, graph);
      }
    }

    if (!graph || targetName !== graphTargetNameRef.current) return;
    setControlFlowGraph(graph);
    const pendingHighlight = pendingHighlightRef.current;
    if (pendingHighlight && pendingHighlight.fn === targetName) {
      pendingHighlightRef.current = null;
      setHighlightedNodeId(pendingHighlight.nodeId);
    }

    if (pendingTestSourceNavigationRef.current === targetName) {
      pendingTestSourceNavigationRef.current = null;
      const source = Object.values(graph.nodes).find(
        (node) => node.nodeType === 'functionRoot',
      )?.sourceSpan;
      if (source) onNavigateToSource?.(source);
    }
  }

  useEffect(() => {
    const unsubscribe = port.onMessage((data: WorkerOutMessage) => {
      switch (data.type) {
        case 'playgroundNotification': {
          const n = data.notification;
          if (!n) break;
          switch (n.type) {
            case 'listProjects': {
              const entries = (n.projects ?? []).map(toProjectEntry);
              const paths = entries.map((entry) => entry.path);
              setProjectRoots(paths);
              setProjectNames(
                Object.fromEntries(
                  entries.flatMap((entry) =>
                    entry.name ? [[entry.path, entry.name] as const] : [],
                  ),
                ),
              );
              setSelectedProject((prev) =>
                prev && paths.includes(prev) ? prev : (paths[0] ?? null),
              );
              break;
            }
            case 'updateProject':
              setProjectUpdates((prev) => ({ ...prev, [n.project]: n.update }));
              setNotReadyProjects((prev) =>
                applyProjectUpdateToGating(prev, n.project, n.update),
              );
              break;
            case 'testCollectionResult': {
              try {
                const jsonStr = new TextDecoder().decode(
                  new Uint8Array(n.data),
                );
                const tree = parseSerializedTestTreeJson(jsonStr);

                if (n.expandError) {
                  setFailedExpands((prev) => {
                    const next = new Set(prev);
                    next.add(n.expandError!.testsetName);
                    return next;
                  });
                }

                setTestTree(tree);
                setCollectionCallId(n.callId);
                setGeneration(n.generation);
                setTestStartErrors(new Map());

                const buffered = pendingLogsRef.current.get(n.callId) ?? [];
                pendingLogsRef.current.delete(n.callId);
                const hasError = !!n.expandError;
                const collectionState: CollectionDebugState = {
                  error: hasError ? n.expandError!.message : null,
                  fetchLogs: buffered,
                  id: n.callId,
                  status: hasError ? 'error' : 'success',
                };
                setCollectionDebug(collectionState);
              } catch (e) {
                console.error('[testCollectionResult] decode error:', e);
              }
              break;
            }
            case 'openPlayground':
              setSelectedProject(n.project);
              if (n.functionName) {
                setWorkflowContext(null);
                setSelectedFn(n.functionName);
                setViewingCollection(false);
                setViewingTestRun(false);
              } else if (n.testName || n.testsetName) {
                setWorkflowContext(null);
                setSelectedFn(null);
                setViewingCollection(false);
                setViewingTestRun(true);
                setTestTree(null);
                setCollectionCallId(null);
                setCollectionDebug(null);
                setTestStartErrors(new Map());
                setPendingTestTarget({
                  kind: n.testName ? 'test' : 'testset',
                  name: n.testName ?? n.testsetName!,
                  project: n.project,
                });
                port.postMessage({
                  project: n.project,
                  type: 'requestCollectTests',
                });
              }
              break;
            case 'controlFlowGraphResult':
              handleControlFlowGraphResult(
                n.functionName,
                n.graph,
                n.requestId,
              );
              break;
          }
          break;
        }

        case 'runStarted':
        case 'runPatch':
        case 'commandAck':
        case 'commandError':
        case 'runList':
        case 'historyList':
        case 'runSnapshot':
        case 'valueBody':
        case 'runCursorExpired':
          break;

        case 'fetchLogNew': {
          const logEntry = data.entry;
          const existing = pendingLogsRef.current.get(data.callId);
          if (existing) {
            existing.push(logEntry);
          } else {
            pendingLogsRef.current.set(data.callId, [logEntry]);
          }
          setCollectionDebug((prev) => {
            if (prev && data.callId === prev.id) {
              return { ...prev, fetchLogs: [...prev.fetchLogs, logEntry] };
            }
            return prev;
          });
          break;
        }

        case 'fetchLogUpdate':
          setCollectionDebug((prev) => {
            if (!prev) return prev;
            const updated = prev.fetchLogs.map((e) =>
              e.id === data.logId ? { ...e, ...data.patch } : e,
            );
            if (updated === prev.fetchLogs) return prev;
            return { ...prev, fetchLogs: updated };
          });
          break;

        case 'processEnvVars': {
          importShellEnvVars(data.vars);
          break;
        }

        case 'envVarFromShell': {
          addRequiredKey(data.variable);
          addShellEnvVar(data.variable, data.value);
          break;
        }

        case 'knownEnvVarNames': {
          for (const name of data.names) {
            addRequiredKey(name);
          }
          break;
        }

        case 'envVarRequest': {
          addRequiredKey(data.variable);
          const cached = envVarsRef.current[data.variable];
          const runScoped = findPendingEnvRequest(
            executionRunsRef.current,
            String(data.id),
            data.variable,
          );
          if (cached !== undefined) {
            if (runScoped) {
              void executionStore
                .respondToEnv(
                  runScoped.boundaryId,
                  runScoped.envRequestId,
                  cached,
                )
                .catch((error) => {
                  console.warn('[ExecutionPanel] respondToEnv failed:', error);
                });
            } else {
              port.postMessage({
                id: data.id,
                type: 'envVarResponse',
                value: cached,
                variable: data.variable,
              });
            }
          } else {
            pendingEnvRequestsRef.current.set(data.id, {
              runScoped,
              variable: data.variable,
            });
            if (!showApiKeysDialogRef.current) {
              setShowApiKeysDialog(true);
              showApiKeysDialogRef.current = true;
            }
          }
          break;
        }

        case 'inputRequest': {
          break;
        }

        case 'inputResolved': {
          break;
        }

        case 'ready':
          break;

        case 'buildTime':
          setBuildTime(Number(data.value) || null);
          break;

        case 'vfsFileChanged':
        case 'vfsFileDeleted':
        case 'diagnostics':
          break;

        case 'controlFlowGraphResult':
          handleControlFlowGraphResult(
            data.functionName,
            data.graph,
            data.requestId,
          );
          break;

        case 'cursorContext':
          handleCursorContext(data.context);
          break;

        case 'wasmPanic':
          setWasmPanic({ message: data.message, stack: data.stack });
          break;

        case 'logDecorations':
        case 'clearLogDecorations':
          break;

        case 'executionList':
        case 'executionTelemetry':
        case 'telemetryMedia':
          break;

        default:
          data satisfies never;
      }
    });

    port.postMessage({ type: 'requestState' });

    return unsubscribe;
  }, [port]);

  const prevGraphTargetRef = useRef(graphTargetName);
  const prevGraphProjectRef = useRef(selectedProject);
  const projectUpdateVersion = selectedProject
    ? projectUpdates[selectedProject]
    : undefined;
  const requestControlFlowGraph = useCallback(
    (project: string, functionName: string) => {
      const requestId = cfgRequestSequenceRef.current + 1;
      cfgRequestSequenceRef.current = requestId;
      cfgRequestIdsRef.current.set(functionName, requestId);
      port.postMessage({
        functionName,
        project,
        requestId,
        type: 'requestControlFlowGraph',
      });
    },
    [port],
  );

  useEffect(() => {
    const targetChanged = prevGraphTargetRef.current !== graphTargetName;
    const projChanged = prevGraphProjectRef.current !== selectedProject;
    prevGraphTargetRef.current = graphTargetName;
    prevGraphProjectRef.current = selectedProject;

    if (targetChanged || projChanged) {
      setControlFlowGraph(null);
      setHighlightedNodeId(null);
    }
    if (!graphTargetName || !selectedProject) return;
    if (selectedTestName) {
      testGraphRequestsRef.current.add(selectedTestName);
    }
    requestControlFlowGraph(selectedProject, graphTargetName);
  }, [
    graphTargetName,
    requestControlFlowGraph,
    selectedProject,
    selectedTestName,
    projectUpdateVersion,
  ]);

  useEffect(() => {
    setPromptPreviewResult(null);
    setCurlPreviewResult(null);
    setPromptPreviewError(null);
    setCurlPreviewError(null);
    setPreviewLoading(false);
  }, [selectedFn]);

  const baseArgsFor = useCallback(
    (fn: string) =>
      typedArgsByFnRef.current[fn] ??
      argsByFunction?.[fn] ??
      argsByFunction?.[fn.split('.').pop() ?? ''] ??
      initialArgsJson ??
      '{}',
    [argsByFunction, initialArgsJson],
  );

  const prevArgsFnRef = useRef(selectedFn);
  useEffect(() => {
    if (prevArgsFnRef.current === selectedFn) return;
    prevArgsFnRef.current = selectedFn;
    if (!selectedFn) return;
    setArgsJson(baseArgsFor(selectedFn));
  }, [selectedFn, baseArgsFor]);

  const runtimePreparing = isRunGated(
    notReadyProjects,
    selectedProject,
    selectedProject ? projectUpdates[selectedProject] : undefined,
  );

  const markSelectedProjectNotReady = useCallback((project: string) => {
    setNotReadyProjects((prev) => markProjectNotReady(prev, project));
  }, []);

  useEffect(() => {
    if (activeTab !== 'prompt' && activeTab !== 'curl') return;
    if (!selectedFn || !selectedProject) return;

    const subFn = activeTab === 'prompt' ? 'render_prompt' : 'build_request';
    const setResult =
      activeTab === 'prompt' ? setPromptPreviewResult : setCurlPreviewResult;
    const setError =
      activeTab === 'prompt' ? setPromptPreviewError : setCurlPreviewError;

    setError(null);

    if (!argsJson.trim()) {
      setPreviewLoading(false);
      return;
    }

    let parsed: unknown;
    try {
      parsed = JSON.parse(argsJson);
    } catch {
      setPreviewLoading(false);
      setError('Invalid JSON — fix args to preview');
      return;
    }

    if (
      typeof parsed !== 'object' ||
      parsed === null ||
      Array.isArray(parsed)
    ) {
      setPreviewLoading(false);
      setError('Args must be a JSON object');
      return;
    }

    if (runtimePreparing) {
      setPreviewLoading(false);
      return;
    }

    setPreviewLoading(true);

    let cancelled = false;
    const timer = setTimeout(async () => {
      const waitForPreviewRun = (boundaryId: BoundaryId): Promise<Run> => {
        const existing = executionStore
          .getSnapshot()
          .runs.find((run) => run.boundaryId === boundaryId);
        if (existing && isTerminalRunStatus(existing.status)) {
          return Promise.resolve(existing);
        }

        return new Promise((resolve) => {
          let resolved = false;
          let shouldUnsubscribe = false;
          let unsubscribe: (() => void) | null = null;
          const finish = (run: Run) => {
            if (resolved) return;
            resolved = true;
            if (unsubscribe) {
              unsubscribe();
            } else {
              shouldUnsubscribe = true;
            }
            resolve(run);
          };

          unsubscribe = executionStore.subscribe((snapshot) => {
            const run = snapshot.runs.find(
              (entry) => entry.boundaryId === boundaryId,
            );
            if (run && isTerminalRunStatus(run.status)) {
              finish(run);
            }
          });
          if (shouldUnsubscribe) {
            unsubscribe();
          }
        });
      };

      try {
        const previewFunctionName = companionFunctionName(selectedFn, subFn);
        const boundaryId = await executionStore.startPreviewRun({
          args: argsJson,
          functionName: previewFunctionName,
          helper: subFn,
          parentFunctionName: selectedFn,
          project: selectedProject,
        });
        const run = await waitForPreviewRun(boundaryId);
        if (run.error) {
          throw new Error(run.error.message);
        }
        if (run.status === 'cancelled') {
          throw new Error('Cancelled');
        }
        if (run.result?.valueRef) {
          await valueBodyCache.read(run.boundaryId, run.result.valueRef);
        }
        const resultValue = decodeRunResultValue(run, valueBodyCache);
        if (resultValue == null) {
          throw new Error('Preview completed without a result');
        }
        if (cancelled) return;
        setResult(resultValue);
        setError(null);
        setPreviewLoading(false);
      } catch (e) {
        if (cancelled) return;
        if (isProjectNotReadyError(e)) {
          markSelectedProjectNotReady(selectedProject);
          setError(null);
          setPreviewLoading(false);
          return;
        }
        const errMsg = e instanceof Error ? e.message : String(e);
        setError(errMsg);
        setPreviewLoading(false);
      }
    }, 500);

    return () => {
      cancelled = true;
      clearTimeout(timer);
      setPreviewLoading(false);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [
    activeTab,
    selectedFn,
    selectedProject,
    argsJson,
    port,
    executionStore,
    valueBodyCache,
    projectUpdateVersion,
    runtimePreparing,
    markSelectedProjectNotReady,
  ]);

  const updateArgsJson = useCallback(
    (next: string) => {
      setArgsJson(next);
      if (selectedFn) typedArgsByFnRef.current[selectedFn] = next;
    },
    [selectedFn],
  );

  const onArgsJsonChange = useCallback(
    (e: ChangeEvent<HTMLInputElement>) => updateArgsJson(e.target.value),
    [updateArgsJson],
  );

  const onArgsFormChange = useCallback(
    (next: Record<string, unknown>) => updateArgsJson(JSON.stringify(next)),
    [updateArgsJson],
  );

  const isRunning = functionRuns[0]?.status === 'running';

  const onCancelFunctionRun = useCallback(
    (boundaryId: BoundaryId) => {
      void executionStore.cancelRun(boundaryId).catch((error) => {
        console.warn('[ExecutionPanel] cancelRun failed:', error);
      });
    },
    [executionStore],
  );

  const submitRunInput = useCallback(
    (boundaryId: BoundaryId, inputRequestId: string, value: string) => {
      void executionStore
        .respondToInput(boundaryId, inputRequestId, value)
        .catch((error) => {
          console.warn('[ExecutionPanel] respondToInput failed:', error);
        });
    },
    [executionStore],
  );

  const toggleResultMode = useCallback((boundaryId: string) => {
    setResultModes((prev) => ({
      ...prev,
      [boundaryId]:
        (prev[boundaryId] ?? 'parsed') === 'parsed' ? 'raw' : 'parsed',
    }));
  }, []);

  const onResizeStart = useCallback(
    (e: React.MouseEvent) => {
      e.preventDefault();
      resizingRef.current = true;
      const startX = e.clientX;
      const startWidth = sidebarWidth;

      const onMouseMove = (moveE: MouseEvent) => {
        const delta = moveE.clientX - startX;
        setSidebarWidth(Math.max(160, Math.min(400, startWidth + delta)));
      };
      const onMouseUp = () => {
        resizingRef.current = false;
        document.removeEventListener('mousemove', onMouseMove);
        document.removeEventListener('mouseup', onMouseUp);
      };
      document.addEventListener('mousemove', onMouseMove);
      document.addEventListener('mouseup', onMouseUp);
    },
    [sidebarWidth],
  );

  useEffect(() => {
    const element = panelRef.current;
    if (!element) return;
    const clamp = () => {
      const available = element.clientHeight;
      if (!available) return;
      const maxHeight = Math.max(
        LOGS_PANEL_MIN_HEIGHT,
        Math.min(LOGS_PANEL_MAX_HEIGHT, available - LOGS_PANEL_RESERVED_HEIGHT),
      );
      setLogsPanelHeight((current) => Math.min(current, maxHeight));
    };
    clamp();
    const observer = new ResizeObserver(clamp);
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  const onLogsResizeStart = useCallback(
    (e: React.MouseEvent) => {
      e.preventDefault();
      const startY = e.clientY;
      const startHeight = logsPanelHeight;

      const onMouseMove = (moveE: MouseEvent) => {
        const delta = startY - moveE.clientY;
        const available = panelRef.current?.clientHeight ?? window.innerHeight;
        const maxHeight = Math.max(
          LOGS_PANEL_MIN_HEIGHT,
          Math.min(
            LOGS_PANEL_MAX_HEIGHT,
            available - LOGS_PANEL_RESERVED_HEIGHT,
          ),
        );
        setLogsPanelHeight(
          Math.max(
            LOGS_PANEL_MIN_HEIGHT,
            Math.min(maxHeight, startHeight + delta),
          ),
        );
      };
      const onMouseUp = () => {
        document.removeEventListener('mousemove', onMouseMove);
        document.removeEventListener('mouseup', onMouseUp);
      };
      document.addEventListener('mousemove', onMouseMove);
      document.addEventListener('mouseup', onMouseUp);
    },
    [logsPanelHeight],
  );

  const handleRefreshTests = useCallback(() => {
    if (!selectedProject) return;
    port.postMessage({ project: selectedProject, type: 'requestCollectTests' });
  }, [selectedProject, port]);

  const appliedInitialTestTargetRef = useRef(false);
  useEffect(() => {
    if (
      appliedInitialTestTargetRef.current ||
      !selectedProject ||
      (!initialTestName && !initialTestsetName)
    ) {
      return;
    }

    appliedInitialTestTargetRef.current = true;
    setWorkflowContext(null);
    setSelectedFn(null);
    setViewingCollection(false);
    setViewingTestRun(true);
    setTestTree(null);
    setCollectionCallId(null);
    setCollectionDebug(null);
    setTestStartErrors(new Map());
    setPendingTestTarget({
      kind: initialTestName ? 'test' : 'testset',
      name: initialTestName ?? initialTestsetName!,
      project: selectedProject,
    });
    port.postMessage({ project: selectedProject, type: 'requestCollectTests' });
  }, [initialTestName, initialTestsetName, selectedProject, port]);

  const waitForTerminalRun = useCallback(
    (boundaryId: BoundaryId) => {
      const existing = executionStore
        .getSnapshot()
        .runs.find((run) => run.boundaryId === boundaryId);
      if (existing && isTerminalRunStatus(existing.status)) {
        return Promise.resolve();
      }

      return new Promise<void>((resolve) => {
        let resolved = false;
        let unsubscribe: (() => void) | null = null;

        const finish = () => {
          if (resolved) return;
          resolved = true;
          resolve();
          unsubscribe?.();
        };

        unsubscribe = executionStore.subscribe((snapshot) => {
          const run = snapshot.runs.find(
            (entry) => entry.boundaryId === boundaryId,
          );
          if (run && isTerminalRunStatus(run.status)) {
            finish();
          }
        });
        if (resolved) unsubscribe();
      });
    },
    [executionStore],
  );

  const handleRunTest = useCallback(
    async (name: string) => {
      if (!selectedProject) return;
      setViewingTestRun(true);
      setViewingCollection(false);
      setTestStartErrors((prev) => {
        if (!prev.has(name)) return prev;
        const next = new Map(prev);
        next.delete(name);
        return next;
      });
      try {
        const boundaryId = await executionStore.startTestRun({
          generation,
          project: selectedProject,
          testName: name,
        });
        await waitForTerminalRun(boundaryId);
      } catch (e) {
        if (isProjectNotReadyError(e)) {
          markSelectedProjectNotReady(selectedProject);
          return;
        }
        setTestStartErrors((prev) =>
          new Map(prev).set(name, e instanceof Error ? e.message : String(e)),
        );
      }
    },
    [
      executionStore,
      generation,
      selectedProject,
      waitForTerminalRun,
      markSelectedProjectNotReady,
    ],
  );

  useEffect(() => {
    if (!pendingTestTarget || !selectedProject || !testTree) {
      return;
    }
    if (pendingTestTarget.project !== selectedProject) {
      setPendingTestTarget(null);
      setViewingTestRun(false);
      return;
    }

    const treeItems = testTree;
    const hasPendingLazyTestSets = hasLazyTestSets(treeItems);
    if (pendingTestTarget.kind === 'test') {
      const testName = findTestNameInTree(treeItems, pendingTestTarget.name);
      if (!testName) {
        if (hasPendingLazyTestSets) return;
        setPendingTestTarget(null);
        setViewingTestRun(false);
        return;
      }
      setPendingTestTarget(null);
      void handleRunTest(testName);
      return;
    }

    const testNames = collectTestNamesInSet(treeItems, pendingTestTarget.name);
    if (testNames === 'pending') return;
    if (testNames === null) {
      if (hasPendingLazyTestSets) return;
      setPendingTestTarget(null);
      setViewingTestRun(false);
      return;
    }
    setPendingTestTarget(null);
    setViewingTestRun(true);
    void (async () => {
      for (const testName of testNames) {
        await handleRunTest(testName);
      }
    })();
  }, [pendingTestTarget, selectedProject, testTree, handleRunTest]);

  const pendingExpandsRef = useRef<{
    project: string | null;
    generation: number;
    names: Set<string>;
  }>({ generation: -1, names: new Set(), project: null });

  useEffect(() => {
    if (!testTree || !selectedProject) return;
    if (
      pendingExpandsRef.current.generation !== generation ||
      pendingExpandsRef.current.project !== selectedProject
    ) {
      pendingExpandsRef.current = {
        generation,
        names: new Set(),
        project: selectedProject,
      };
      setFailedExpands(new Set());
    }
    const pending = pendingExpandsRef.current.names;
    const expandLazy = (items: SerializedTestDef[]) => {
      for (const item of items) {
        if (
          'type' in item &&
          item.type === 'lazyTestSet' &&
          !pending.has(item.name)
        ) {
          pending.add(item.name);
          port.postMessage({
            generation,
            project: selectedProject,
            testsetName: item.name,
            type: 'expandTestSet',
          });
        } else if (isExpandedTestSet(item)) {
          expandLazy(item.items);
        }
      }
    };
    expandLazy(testTree);
  }, [testTree, selectedProject, generation, port]);

  const handleRetryExpand = useCallback(
    (testsetName: string) => {
      if (!selectedProject) return;
      setFailedExpands((prev) => {
        const next = new Set(prev);
        next.delete(testsetName);
        return next;
      });
      pendingExpandsRef.current.names.delete(testsetName);
      pendingExpandsRef.current.names.add(testsetName);
      port.postMessage({
        generation,
        project: selectedProject,
        testsetName,
        type: 'expandTestSet',
      });
    },
    [selectedProject, generation, port],
  );

  const currentUpdate = selectedProject
    ? projectUpdates[selectedProject]
    : undefined;
  const isLoadingProject = selectedProject != null && currentUpdate == null;
  const functions: FunctionInfo[] = currentUpdate?.functions ?? [];
  const internalFunctionCount = functions.filter(isInternalFunction).length;
  const visibleFunctions = showInternalFunctions
    ? functions
    : functions.filter((fn) => !isInternalFunction(fn));
  const functionNames = visibleFunctions.map((f) => f.name);
  const diags = currentUpdate?.diagnostics ?? [];

  const selectedFnInfo = visibleFunctions.find((f) => f.name === selectedFn);
  const canPreviewPrompt = selectedFnInfo?.capabilities?.renderPrompt ?? false;
  const canPreviewCurl = selectedFnInfo?.capabilities?.buildRequest ?? false;

  const handleSelectTest = useCallback(
    (name: string) => {
      const currentGraph =
        graphTargetNameRef.current === name
          ? controlFlowGraphRef.current
          : null;
      const currentSource = currentGraph
        ? Object.values(currentGraph.nodes).find(
            (node) => node.nodeType === 'functionRoot',
          )?.sourceSpan
        : null;
      if (currentSource) {
        pendingTestSourceNavigationRef.current = null;
        onNavigateToSource?.(currentSource);
      } else {
        pendingTestSourceNavigationRef.current = name;
      }

      selectedTestNameRef.current = name;
      graphTargetNameRef.current = name;
      testGraphRequestsRef.current.add(name);
      setSelectedFn(null);
      setSelectedTestName(name);
      setViewingCollection(false);
      setViewingTestRun(false);
      setHighlightedNodeId(null);
      setWorkflowContext(null);
      setActiveTab('graph');
    },
    [onNavigateToSource],
  );

  const paramSchemas = selectedFnInfo?.params;
  const projectTypes = currentUpdate?.types;
  const typeLookup = useMemo(
    () => typeLookupFrom(projectTypes),
    [projectTypes],
  );
  const argsSchemaKey = JSON.stringify([
    paramSchemas ?? null,
    projectTypes ?? null,
  ]);
  const parsedArgs = useMemo<Record<string, unknown> | null>(() => {
    try {
      const parsed: unknown = JSON.parse(argsJson);
      if (isPlainObject(parsed)) {
        return parsed;
      }
    } catch {
    }
    return null;
  }, [argsJson]);
  const reconciledFormArgs = useMemo(() => {
    if (parsedArgs === null || paramSchemas === undefined) return null;
    return reconcileArgs(parsedArgs, paramSchemas, typeLookup);
  }, [parsedArgs, paramSchemas, typeLookup]);
  const showArgsForm =
    argsMode === 'form' && paramSchemas !== undefined && parsedArgs !== null;
  const argsFormUnavailable =
    argsMode === 'form' && paramSchemas !== undefined && parsedArgs === null;

  const argsSchemaScope = selectedFn
    ? JSON.stringify([selectedProject ?? null, selectedFn, argsSchemaKey])
    : null;
  const reconcileStateRef = useRef<{ scope: string | null; done: boolean }>({
    done: false,
    scope: null,
  });
  useEffect(() => {
    const state = reconcileStateRef.current;
    if (argsMode === 'raw') {
      state.done = false;
      return;
    }
    if (!selectedFn || paramSchemas === undefined || argsSchemaScope === null) {
      return;
    }
    if (state.scope === argsSchemaScope && state.done) return;
    reconcileStateRef.current = { done: true, scope: argsSchemaScope };
    let args: unknown;
    try {
      args = JSON.parse(baseArgsFor(selectedFn));
    } catch {
      return;
    }
    if (!isPlainObject(args)) return;
    const reconciled = reconcileArgs(args, paramSchemas, typeLookup);
    if (reconciled !== args) {
      updateArgsJson(JSON.stringify(reconciled));
    }
  }, [
    argsMode,
    selectedFn,
    paramSchemas,
    typeLookup,
    argsSchemaScope,
    baseArgsFor,
    updateArgsJson,
  ]);

  const onRunFunction = useCallback(async () => {
    if (!selectedFn || !selectedProject || isRunning) return;

    setExpandedLogId(null);
    setRunValidationError(null);

    requestAnimationFrame(() => {
      outputRef.current?.scrollTo({ behavior: 'smooth', top: 0 });
    });

    try {
      const parsed: unknown = JSON.parse(argsJson);
      if (!isPlainObject(parsed)) {
        throw new Error(
          'Arguments must be a JSON object, e.g. {"arr": [3,1,2]}',
        );
      }
      const runArgs =
        argsMode === 'form' && paramSchemas !== undefined
          ? reconcileArgs(parsed, paramSchemas, typeLookup)
          : parsed;
      const runArgsJson =
        runArgs === parsed ? argsJson : JSON.stringify(runArgs);
      if (runArgs !== parsed) updateArgsJson(runArgsJson);

      const boundaryId = await executionStore.startRun({
        args: runArgsJson,
        functionName: selectedFn,
        project: selectedProject,
      });
      setSelectedGraphRunId(null);
      setArgsJsonByBoundaryId((prev) => ({
        ...prev,
        [boundaryId]: runArgsJson,
      }));
    } catch (e) {
      if (isProjectNotReadyError(e)) {
        markSelectedProjectNotReady(selectedProject);
        return;
      }
      const errMsg = e instanceof Error ? e.message : String(e);
      setRunValidationError(errMsg);
    }
  }, [
    selectedFn,
    selectedProject,
    argsJson,
    argsMode,
    paramSchemas,
    typeLookup,
    isRunning,
    executionStore,
    updateArgsJson,
    markSelectedProjectNotReady,
  ]);
  const llmFunctionNames = useMemo(
    () => new Set(functions.filter((f) => f.kind === 'llm').map((f) => f.name)),
    [functions],
  );
  const functionSignatures = useMemo(() => {
    const map = new Map<string, string>();
    for (const info of functions) {
      if (info.signature) map.set(info.name, info.signature);
    }
    return map;
  }, [functions]);

  const telemetryRuns = executionSnapshot.runs.filter(
    (run) => run.request.projectId === selectedProject,
  );
  const completedRunCount = telemetryRuns.filter((run) =>
    isTerminalRunStatus(run.status),
  ).length;
  const telemetry = useTelemetry({
    active: activeTab === 'telemetry',
    client: runStoreClient,
    llmFunctions: llmFunctionNames,
    project: selectedProject,
    revision: completedRunCount,
    running: completedRunCount < telemetryRuns.length,
  });
  const handleOpenTelemetrySource = useCallback(
    (file: string, line: number | null) => {
      onNavigateToSource?.({ column: 1, filePath: file, line: line ?? 1 });
    },
    [onNavigateToSource],
  );
  const handleLoadTelemetryMedia = useCallback(
    (cid: string) => {
      if (!selectedProject) {
        return Promise.reject(new Error('no project selected'));
      }
      return runStoreClient.readTelemetryMedia(selectedProject, cid);
    },
    [runStoreClient, selectedProject],
  );

  const latestGraphRunSnapshot = useMemo(
    () =>
      findLatestGraphRunSnapshot(
        executionSnapshot.runs,
        selectedFn,
        selectedProject,
        currentUpdate?.generation ?? null,
        selectedGraphRunId,
      ),
    [
      executionSnapshot.runs,
      selectedFn,
      selectedProject,
      currentUpdate?.generation,
      selectedGraphRunId,
    ],
  );
  const handleSelectHistoryRun = useCallback(
    (run: RunStoreDisplayRun) => {
      if (
        !functionNames.includes(run.functionName) ||
        currentUpdate?.generation == null ||
        run.projectGeneration !== currentUpdate.generation
      ) {
        return;
      }
      setWorkflowContext(null);
      setViewingCollection(false);
      setViewingTestRun(false);
      setSelectedTestName(null);
      setSelectedFn(run.functionName);
      setSelectedGraphRunId(run.id);
      setHighlightedNodeId(null);
      setActiveTab('graph');
    },
    [currentUpdate?.generation, functionNames],
  );
  const runLogsVisible =
    activeTab === 'run' &&
    !!selectedFn &&
    !viewingCollection &&
    !viewingTestRun;

  useEffect(() => {
    setSelectedFn((prev) =>
      prev && !functionNames.includes(prev) ? null : prev,
    );
  }, [functionNames]);

  const prefetchedCfgRef = useRef<{ version: unknown; names: Set<string> }>({
    names: new Set(),
    version: undefined,
  });
  useEffect(() => {
    if (!selectedProject) return;
    const slot = prefetchedCfgRef.current;
    if (slot.version !== projectUpdateVersion) {
      slot.version = projectUpdateVersion;
      slot.names = new Set();
      workflowCfgCacheRef.current = new Map();
      workflowCfgResponsesRef.current = new Map();
      cfgRequestIdsRef.current = new Map();
    }
    for (const name of functionNames) {
      if (slot.names.has(name)) continue;
      slot.names.add(name);
      requestControlFlowGraph(selectedProject, name);
    }
  }, [
    functionNames,
    selectedProject,
    projectUpdateVersion,
    requestControlFlowGraph,
  ]);

  const workflowNodeCounts = useMemo(() => {
    void workflowCacheVersion;
    if (
      prefetchedCfgRef.current.version !== projectUpdateVersion ||
      !functionNames.every((name) => workflowCfgResponsesRef.current.has(name))
    ) {
      return undefined;
    }

    return new Map(
      functionNames.map((name) => [
        name,
        Object.keys(workflowCfgResponsesRef.current.get(name)?.nodes ?? {})
          .length,
      ]),
    );
  }, [functionNames, projectUpdateVersion, workflowCacheVersion]);

  const workflowCallers = useMemo(() => {
    void workflowCacheVersion;
    const resolve = (callee: string): string | null =>
      functionNames.find(
        (n) =>
          n === callee || n.endsWith(`.${callee}`) || callee.endsWith(`.${n}`),
      ) ?? null;
    const callers = new Map<string, Set<string>>();
    for (const [fn, g] of workflowCfgCacheRef.current) {
      for (const node of Object.values(g.nodes)) {
        const names =
          node.calleeNames && node.calleeNames.length > 0
            ? node.calleeNames
            : node.calleeName
              ? [node.calleeName]
              : [];
        for (const raw of names) {
          const callee = resolve(raw);
          if (!callee || callee === fn) continue;
          let set = callers.get(callee);
          if (!set) {
            set = new Set();
            callers.set(callee, set);
          }
          set.add(fn);
        }
      }
    }
    return callers;
  }, [workflowCacheVersion, functionNames]);

  const workflowRouteFor = useCallback(
    (rawFn: string): { roots: string[]; firstHop: Map<string, string> } => {
      const fn =
        functionNames.find(
          (n) =>
            n === rawFn || n.endsWith(`.${rawFn}`) || rawFn.endsWith(`.${n}`),
        ) ?? rawFn;
      const roots = new Set<string>();
      const firstHop = new Map<string, string>();
      const seen = new Set<string>([fn]);
      const stack: Array<{ node: string; via: string }> = [
        ...(workflowCallers.get(fn) ?? []),
      ].map((c) => ({ node: c, via: fn }));
      while (stack.length > 0) {
        const entry = stack.pop();
        if (!entry || seen.has(entry.node)) continue;
        seen.add(entry.node);
        const ups = workflowCallers.get(entry.node);
        if (!ups || ups.size === 0) {
          roots.add(entry.node);
          if (!firstHop.has(entry.node)) firstHop.set(entry.node, entry.via);
        } else {
          stack.push(...[...ups].map((u) => ({ node: u, via: entry.node })));
        }
      }
      return { firstHop, roots: [...roots] };
    },
    [workflowCallers, functionNames],
  );
  useEffect(() => {
    workflowRouteForRef.current = workflowRouteFor;
  }, [workflowRouteFor]);

  const findCallSiteNode = useCallback(
    (rootFn: string, hopFn: string): number | null => {
      const g = workflowCfgCacheRef.current.get(rootFn);
      if (!g) return null;
      const matches = (raw: string) =>
        raw === hopFn || hopFn.endsWith(`.${raw}`) || raw.endsWith(`.${hopFn}`);
      let fallback: number | null = null;
      for (const node of Object.values(g.nodes)) {
        const names =
          node.calleeNames && node.calleeNames.length > 0
            ? node.calleeNames
            : node.calleeName
              ? [node.calleeName]
              : [];
        if (!names.some(matches)) continue;
        if (!node.isContainer) return node.id;
        fallback = fallback ?? node.id;
      }
      return fallback;
    },
    [],
  );

  const appliedInitialFnRef = useRef(false);
  useEffect(() => {
    if (appliedInitialFnRef.current || !initialFunctionName) return;
    const match = functionNames.find(
      (n) => n === initialFunctionName || n.endsWith(`.${initialFunctionName}`),
    );
    if (!match) return;
    appliedInitialFnRef.current = true;
    setSelectedFn((prev) => prev ?? match);
  }, [functionNames, initialFunctionName]);

  const defaultSelectionScopeRef = useRef<{
    project: string | null;
    update: ProjectUpdate | undefined;
    applied: boolean;
  }>({ applied: false, project: null, update: undefined });
  useEffect(() => {
    const scope = defaultSelectionScopeRef.current;
    if (
      scope.project !== selectedProject ||
      scope.update !== projectUpdateVersion
    ) {
      defaultSelectionScopeRef.current = {
        applied: false,
        project: selectedProject,
        update: projectUpdateVersion,
      };
    }

    const currentScope = defaultSelectionScopeRef.current;
    if (
      currentScope.applied ||
      selectedFn ||
      !selectedProject ||
      functionNames.length === 0 ||
      viewingCollection ||
      viewingTestRun
    ) {
      return;
    }

    if (initialFunctionName && !appliedInitialFnRef.current) {
      const initialMatch = functionNames.find(
        (n) =>
          n === initialFunctionName || n.endsWith(`.${initialFunctionName}`),
      );
      if (initialMatch) return;
    }

    let next = selectMainFunctionName(functionNames);
    if (!next) {
      const graphResponses = workflowCfgResponsesRef.current;
      const hasAllGraphResponses = functionNames.every((name) =>
        graphResponses.has(name),
      );
      if (!hasAllGraphResponses) return;
      next = selectDefaultFunctionName(
        functionNames,
        workflowCfgCacheRef.current,
      );
    }
    if (!next) return;

    currentScope.applied = true;
    setWorkflowContext(null);
    setSelectedFn(next);
    setViewingCollection(false);
    setViewingTestRun(false);
  }, [
    functionNames,
    initialFunctionName,
    projectUpdateVersion,
    selectedFn,
    selectedProject,
    viewingCollection,
    viewingTestRun,
    workflowCacheVersion,
  ]);

  useEffect(() => {
    if (activeTab === 'prompt' && !canPreviewPrompt) setActiveTab('run');
    if (activeTab === 'curl' && !canPreviewCurl) setActiveTab('run');
  }, [activeTab, canPreviewPrompt, canPreviewCurl]);

  const errors = diags.filter((d) => d.severity === 'error');
  const warnings = diags.filter((d) => d.severity === 'warning');
  const hasErrors = errors.length > 0;
  const runtimeControlsDisabled = hasErrors || runtimePreparing;

  const hasMissingKeys = [...knownRequiredKeys].some((k) => !envVars[k]);

  const workflowSwitcherBar = workflowContext && (
    <div className="flex items-center gap-1.5 px-2.5 py-1 text-[10px] bg-vsc-bg-secondary border-b border-vsc-border shrink-0">
      <span className="text-vsc-text-faint">Workflow:</span>
      {workflowContext.workflows.map((wf) => (
        <Button
          className="h-auto px-1.5 py-0.5 text-[10px]"
          key={wf}
          onClick={() => {
            if (wf === selectedFn) return;
            const route = workflowRouteFor(workflowContext.functionName);
            const hop = route.firstHop.get(wf) ?? workflowContext.functionName;
            const target =
              findCallSiteNode(wf, workflowContext.functionName) ??
              findCallSiteNode(wf, hop);
            pendingHighlightRef.current =
              target != null ? { fn: wf, nodeId: target } : null;
            setSelectedFn(wf);
            setHighlightedNodeId(null);
          }}
          size="sm"
          variant={wf === selectedFn ? 'secondary' : 'outline'}
        >
          {wf}
        </Button>
      ))}
    </div>
  );

  return (
    <>
      {buildTime != null && (
        <span data-testid="hot-reload-test" style={{ display: 'none' }}>
          {buildTime}
        </span>
      )}
      <Tabs
        className="relative flex h-full min-h-0 w-full flex-1 flex-col gap-0 overflow-hidden"
        onKeyDown={(e) => {
          if (!((e.metaKey || e.ctrlKey) && e.key === 'Enter')) return;
          if (viewingCollection || viewingTestRun) return;
          e.preventDefault();
          if (!runtimeControlsDisabled) void onRunFunction();
        }}
        onValueChange={(v) => setActiveTab(v as typeof activeTab)}
        ref={panelRef}
        value={activeTab}
      >
        {projectRoots.length > 1 && (
          <div className="flex items-center gap-1.5 px-2 py-1 shrink-0 overflow-x-auto border-b border-vsc-border bg-vsc-surface">
            <ToggleGroup
              onValueChange={(v) => setSelectedProject(v)}
              options={projectRoots.map((root) => ({
                label: (
                  <>
                    {projectTabLabels.get(root) ?? root}
                    {projectUpdates[root] &&
                      !projectUpdates[root].isBexCurrent && (
                        <span className="ml-0.5 text-vsc-yellow">*</span>
                      )}
                  </>
                ),
                title: root,
                value: root,
              }))}
              size="sm"
              value={selectedProject ?? projectRoots[0]}
            />
          </div>
        )}

        <div className="flex items-center gap-1.5 px-2 py-1 shrink-0 border-b border-vsc-border bg-vsc-surface">
          <TooltipProvider>
            <Tooltip>
              <TooltipTrigger asChild>
                <Button
                  className="h-6 w-6 shrink-0"
                  onClick={() => setSidebarOpen((prev) => !prev)}
                  size="icon"
                  variant="ghost"
                >
                  <PanelLeft className="h-3.5 w-3.5 text-vsc-text-muted" />
                </Button>
              </TooltipTrigger>
              <TooltipContent>
                {sidebarOpen ? 'Hide sidebar' : 'Show sidebar'}
              </TooltipContent>
            </Tooltip>
          </TooltipProvider>

          {selectedTestName && !viewingCollection && !viewingTestRun && (
            <>
              <span className="max-w-64 truncate text-[11px] font-vsc-mono text-vsc-accent font-semibold">
                {selectedTestName}
              </span>
              <TabsList className="bg-transparent border-b-0 ml-1 h-7">
                <TabsTrigger className="py-1 h-7" value="graph">
                  Graph
                </TabsTrigger>
              </TabsList>
            </>
          )}

          {selectedFn && !viewingCollection && !viewingTestRun && (
            <>
              <span className="text-[11px] font-vsc-mono text-vsc-accent font-semibold whitespace-nowrap">
                {selectedFn}()
              </span>
              <TabsList className="bg-transparent border-b-0 ml-1 h-7">
                <TabsTrigger className="py-1 h-7" value="run">
                  Run
                </TabsTrigger>
                <TabsTrigger className="py-1 h-7" value="graph">
                  Graph
                </TabsTrigger>
                <TabsTrigger className="py-1 h-7" value="telemetry">
                  Telemetry
                </TabsTrigger>
                {canPreviewPrompt && (
                  <TabsTrigger className="py-1 h-7" value="prompt">
                    Prompt
                    {selectedFnInfo?.capabilities?.clientName && (
                      <span className="ml-1 px-1 py-0 text-[9px] rounded bg-vsc-bg-secondary text-vsc-text-faint">
                        {selectedFnInfo.capabilities.clientName}
                      </span>
                    )}
                  </TabsTrigger>
                )}
                {canPreviewCurl && (
                  <TabsTrigger className="py-1 h-7" value="curl">
                    cURL
                  </TabsTrigger>
                )}
              </TabsList>
            </>
          )}

          <div className="flex-1" />

          {selectedFn &&
            !viewingCollection &&
            !viewingTestRun &&
            activeTab !== 'run' && (
              <TooltipProvider>
                <Tooltip>
                  <TooltipTrigger asChild>
                    <Button
                      aria-label="Run"
                      className="h-7 w-7"
                      disabled={
                        runtimeControlsDisabled || isRunning || !selectedProject
                      }
                      onClick={onRunFunction}
                      size="icon-xs"
                      variant="success"
                    >
                      <Play />
                    </Button>
                  </TooltipTrigger>
                  <TooltipContent>
                    Run {selectedFn}() ({RUN_SHORTCUT_HINT})
                  </TooltipContent>
                </Tooltip>
              </TooltipProvider>
            )}

          <TooltipProvider>
            <Tooltip>
              <TooltipTrigger asChild>
                <Button
                  className="relative h-7 w-7 shrink-0"
                  onClick={() => setShowApiKeysDialog(true)}
                  size="icon"
                  variant="ghost"
                >
                  <KeyRound size={14} />
                  {hasMissingKeys && (
                    <span className="absolute -top-0.5 -right-0.5 w-2 h-2 rounded-full bg-yellow-400" />
                  )}
                </Button>
              </TooltipTrigger>
              <TooltipContent>
                <div className="flex flex-col gap-0.5">
                  <span>API Keys</span>
                  {connectionVersion != null && (
                    <span className="text-[9px] text-vsc-text-faint font-vsc-mono">
                      v{connectionVersion}
                    </span>
                  )}
                  {buildTime != null &&
                    (() => {
                      const { absolute, relative } = formatBuildTime(buildTime);
                      return (
                        <span className="text-[9px] text-vsc-text-faint font-vsc-mono">
                          {absolute} ({relative})
                        </span>
                      );
                    })()}
                  {projectRoots.length === 1 && (
                    <span className="text-[9px] text-vsc-text-faint font-vsc-mono">
                      {projectRoots[0]}
                    </span>
                  )}
                </div>
              </TooltipContent>
            </Tooltip>
          </TooltipProvider>

          <div className="relative shrink-0">
            <TooltipProvider>
              <Tooltip>
                <TooltipTrigger asChild>
                  <Button
                    className="h-7 w-7 shrink-0"
                    onClick={() => setShowSettingsMenu((v) => !v)}
                    size="icon"
                    variant="ghost"
                  >
                    <Settings size={14} />
                  </Button>
                </TooltipTrigger>
                <TooltipContent>Playground settings</TooltipContent>
              </Tooltip>
            </TooltipProvider>
            {showSettingsMenu && (
              <>
                <button
                  aria-label="Close settings"
                  className="fixed inset-0 z-40 cursor-default bg-transparent border-none"
                  onClick={() => setShowSettingsMenu(false)}
                  type="button"
                />
                <div className="absolute right-0 top-full mt-1 z-50 w-60 rounded border border-vsc-border bg-vsc-surface shadow-lg p-2.5">
                  <label className="flex items-center gap-1.5 text-[11px] text-vsc-text-muted cursor-pointer select-none">
                    <input
                      checked={showInternalFunctions}
                      className="h-3 w-3 accent-vsc-accent"
                      onChange={(e) =>
                        setShowInternalFunctions(e.currentTarget.checked)
                      }
                      type="checkbox"
                    />
                    <span>Show internal functions</span>
                    <span className="ml-auto font-vsc-mono text-vsc-text-faint">
                      {internalFunctionCount}
                    </span>
                  </label>
                </div>
              </>
            )}
          </div>
        </div>

        {wasmPanic && (
          <button
            className="w-full flex items-center gap-2 px-2.5 py-2 border-none border-b border-vsc-border shrink-0 bg-[#5c1a1a] hover:bg-[#6e1f1f] transition-colors cursor-pointer text-left"
            onClick={() => {
              setWasmPanic(null);
              if (onReload) {
                onReload();
              } else {
                window.location.reload();
              }
            }}
            type="button"
          >
            <span className="text-[12px]">⚠️</span>
            <div className="flex-1 min-w-0">
              <span className="font-vsc-mono text-[11px] text-[#ff6b6b] font-medium">
                WASM Panic — Click to reload worker
              </span>
              <div className="font-vsc-mono text-[10px] text-[#ff6b6b]/70 truncate">
                {wasmPanic.message}
              </div>
            </div>
          </button>
        )}

        {selectedProject && runtimePreparing && !hasErrors && (
          <output className="flex shrink-0 items-center gap-2 border-b border-vsc-border bg-vsc-surface px-2.5 py-1.5">
            <Loader2 className="h-3.5 w-3.5 shrink-0 animate-spin text-vsc-accent" />
            <span className="font-vsc-mono text-[11px] text-vsc-text">
              Preparing current build…
            </span>
          </output>
        )}

        {hasErrors && (
          <div className="border-b border-vsc-border shrink-0 bg-[#3e1a1a]">
            {diags.length > 0 ? (
              <>
                <button
                  className="w-full flex items-center gap-1 px-2.5 py-1 bg-transparent border-none cursor-pointer text-left"
                  onClick={() => setDiagsExpanded((v) => !v)}
                  type="button"
                >
                  <span
                    className="text-[10px] text-[#f48771] select-none transition-transform duration-150"
                    style={{
                      display: 'inline-block',
                      transform: diagsExpanded
                        ? 'rotate(90deg)'
                        : 'rotate(0deg)',
                    }}
                  >
                    ▶
                  </span>
                  <span className="font-vsc-mono text-[10px] text-[#f48771]">
                    {errors.length > 0
                      ? `${errors.length} error${errors.length !== 1 ? 's' : ''}`
                      : ''}
                    {errors.length > 0 && warnings.length > 0 ? ', ' : ''}
                    {warnings.length > 0
                      ? `${warnings.length} warning${warnings.length !== 1 ? 's' : ''}`
                      : ''}
                    {' — current build unavailable'}
                  </span>
                </button>
                {diagsExpanded && (
                  <div className="px-2.5 pb-1.5 flex flex-col gap-0.5 max-h-[200px] overflow-y-auto">
                    {errors.map((e) => (
                      <div
                        className="font-vsc-mono text-[10px] text-[#f48771]/80 pl-3.5 break-words whitespace-pre-wrap"
                        key={`error-${e.message}`}
                      >
                        {e.message}
                      </div>
                    ))}
                    {warnings.map((w) => (
                      <div
                        className="font-vsc-mono text-[10px] text-[#cca700]/80 pl-3.5 break-words whitespace-pre-wrap"
                        key={`warning-${w.message}`}
                      >
                        {w.message}
                      </div>
                    ))}
                  </div>
                )}
              </>
            ) : null}
          </div>
        )}

        <div
          className="flex flex-1 min-h-0"
          style={{
            paddingBottom: runLogsVisible ? logsPanelHeight + 6 : 0,
          }}
        >
          {sidebarOpen && (
            <>
              <div
                className="shrink-0 overflow-hidden"
                style={{ width: sidebarWidth }}
              >
                <FunctionSidebar
                  collectionLogCount={collectionDebug?.fetchLogs.length ?? 0}
                  failedExpands={failedExpands}
                  functions={visibleFunctions}
                  internalFunctionCount={internalFunctionCount}
                  isLoadingProject={isLoadingProject}
                  onRefreshTests={handleRefreshTests}
                  onRetryExpand={handleRetryExpand}
                  onRunTest={handleRunTest}
                  onSelectCollectionView={() => {
                    setViewingCollection(true);
                    setViewingTestRun(false);
                    setSelectedTestName(null);
                    setSelectedFn(null);
                  }}
                  onSelectFn={(fn) => {
                    setSelectedTestName(null);
                    setViewingCollection(false);
                    setViewingTestRun(false);
                    setHighlightedNodeId(null);
                    setWorkflowContext(null);
                    setSelectedFn(fn);
                  }}
                  onSelectTest={handleSelectTest}
                  runtimeControlsDisabled={runtimeControlsDisabled}
                  selectedFn={selectedFn}
                  selectedTestName={selectedTestName}
                  showInternalFunctions={showInternalFunctions}
                  testRunResults={testRunResults}
                  testTree={testTree}
                  viewingCollection={viewingCollection}
                  workflowNodeCounts={workflowNodeCounts}
                />
              </div>
              <div
                className="w-1 shrink-0 cursor-col-resize hover:bg-vsc-accent/30 transition-colors border-r border-vsc-border"
                onMouseDown={onResizeStart}
              />
            </>
          )}

          <div className="flex-1 flex flex-col min-h-0 min-w-0">
            {viewingCollection && collectionDebug ? (
              <CollectionDebugView
                expandedLogId={expandedLogId}
                setExpandedLogId={setExpandedLogId}
                state={collectionDebug}
              />
            ) : viewingTestRun ? (
              <div
                className="flex-1 overflow-auto font-vsc-mono text-xs bg-vsc-bg"
                ref={outputRef}
              >
                {testRuns.length === 0 && (
                  <div className="p-5 text-center text-vsc-text-faint text-[11px]">
                    No test runs yet
                  </div>
                )}
                {testRuns.map((run, boundaryIdx) => {
                  const isLatest = boundaryIdx === 0;
                  const statusCls =
                    run.status === 'error'
                      ? 'bg-vsc-red'
                      : run.status === 'success'
                        ? 'bg-vsc-green'
                        : run.status === 'cancelled'
                          ? 'bg-vsc-yellow'
                          : 'bg-vsc-text-muted';
                  return (
                    <div
                      className={
                        !isLatest ? 'border-b-2 border-vsc-border' : ''
                      }
                      key={run.id}
                    >
                      <div className="flex items-center gap-1.5 px-2.5 py-1.5 bg-vsc-surface border-b border-vsc-border-subtle">
                        <span
                          className={`w-1.5 h-1.5 rounded-full shrink-0 ${statusCls}`}
                        />
                        <span className="text-vsc-accent font-semibold text-[11px]">
                          {run.testName ?? run.functionName}
                        </span>
                        {run.status === 'running' && (
                          <>
                            <span className="text-vsc-text-muted text-[10px]">
                              running...
                            </span>
                            <TooltipProvider>
                              <Tooltip>
                                <TooltipTrigger asChild>
                                  <Button
                                    className="h-5 w-5 text-vsc-text-muted hover:text-vsc-error"
                                    onClick={() => onCancelFunctionRun(run.id)}
                                    size="icon"
                                    variant="ghost"
                                  >
                                    <Square size={12} />
                                  </Button>
                                </TooltipTrigger>
                                <TooltipContent>
                                  Cancel execution
                                </TooltipContent>
                              </Tooltip>
                            </TooltipProvider>
                          </>
                        )}
                        {run.durationMs != null && (
                          <span className="text-vsc-text-faint text-[10px] shrink-0">
                            {run.durationMs}ms
                          </span>
                        )}
                      </div>
                      {run.rootInput != null && (
                        <div className="py-1.5 pr-2.5 pl-[22px] border-b border-vsc-border-subtle">
                          <div className="text-[10px] font-semibold text-vsc-text-muted mb-0.5 uppercase tracking-wide">
                            Input
                          </div>
                          <ResultDisplay
                            customRenderers={resultRenderers}
                            result={run.rootInput}
                          />
                        </div>
                      )}
                      {run.fetchLogs.map((log) => {
                        const isExp = expandedLogId === log.id;
                        const statusColorCls =
                          log.status === null
                            ? 'text-vsc-text-muted'
                            : log.status >= 200 && log.status < 300
                              ? 'text-vsc-green'
                              : log.status === 0
                                ? 'text-vsc-red'
                                : 'text-vsc-yellow';
                        return (
                          <div key={`t-${log.id}`}>
                            <button
                              className="flex w-full items-center gap-1.5 border-0 border-b border-vsc-border-subtle bg-transparent py-0.5 pr-2.5 pl-[22px] text-left cursor-pointer"
                              onClick={() =>
                                setExpandedLogId(isExp ? null : log.id)
                              }
                              type="button"
                            >
                              <span
                                className={`${statusColorCls} font-semibold text-[11px]`}
                              >
                                {log.status ?? '...'}
                              </span>
                              <span className="text-vsc-text-faint text-[10px]">
                                {log.method}
                              </span>
                              <RequestUrlLabel
                                requestHeaders={log.requestHeaders}
                                url={log.url}
                              />
                              {log.durationMs != null && (
                                <span className="text-vsc-text-faint text-[10px]">
                                  {log.durationMs}ms
                                </span>
                              )}
                              <span className="text-vsc-text-faint text-[9px]">
                                {isExp ? '\u25B4' : '\u25BE'}
                              </span>
                            </button>
                            {isExp && (
                              <div className="py-2 pr-2.5 pl-[22px] flex flex-col gap-2 border-b border-vsc-border">
                                {log.error && (
                                  <CodeBlock variant="error">
                                    {log.error}
                                  </CodeBlock>
                                )}
                                <div>
                                  <div className="text-[10px] font-semibold text-vsc-text-muted mb-0.5 uppercase tracking-wide">
                                    Request Headers
                                  </div>
                                  <CodeBlock>
                                    {JSON.stringify(
                                      log.requestHeaders,
                                      null,
                                      2,
                                    )}
                                  </CodeBlock>
                                </div>
                                {log.requestBody && (
                                  <div>
                                    <div className="text-[10px] font-semibold text-vsc-text-muted mb-0.5 uppercase tracking-wide">
                                      Request Body
                                    </div>
                                    <CodeBlock>
                                      {tryFormatJson(log.requestBody)}
                                    </CodeBlock>
                                  </div>
                                )}
                                {log.responseBody != null && (
                                  <div>
                                    <div className="text-[10px] font-semibold text-vsc-text-muted mb-0.5 uppercase tracking-wide">
                                      Response Body
                                    </div>
                                    <CodeBlock>
                                      {tryFormatJson(log.responseBody)}
                                    </CodeBlock>
                                  </div>
                                )}
                              </div>
                            )}
                          </div>
                        );
                      })}
                      {run.inputRequests.map((req) => (
                        <div
                          className="flex items-center gap-2 px-[22px] py-1.5 border-b border-vsc-border bg-vsc-surface"
                          key={req.id}
                        >
                          <span className="text-vsc-text-faint text-xs shrink-0">
                            {req.prompt ?? 'Input:'}
                          </span>
                          <input
                            // biome-ignore lint/a11y/noAutofocus: focus the newly requested inline input
                            autoFocus
                            className="flex-1 bg-vsc-bg border border-vsc-border rounded px-2 py-1 text-xs text-vsc-text font-vsc-mono focus:outline-none focus:border-vsc-accent"
                            onKeyDown={(e) => {
                              if (e.key === 'Enter') {
                                submitRunInput(
                                  run.id,
                                  req.id,
                                  e.currentTarget.value,
                                );
                              }
                            }}
                          />
                        </div>
                      ))}
                      {run.outputChunks.length > 0 && (
                        <div className="py-1.5 pr-2.5 pl-[22px] border-b border-vsc-border-subtle">
                          <div className="text-[10px] font-semibold text-vsc-text-muted mb-0.5 uppercase tracking-wide">
                            Output
                          </div>
                          <RunOutputTerminal
                            chunks={run.outputChunks}
                            runKey={run.id}
                          />
                        </div>
                      )}
                      {run.status === 'cancelled' && (
                        <div className="py-1.5 pr-2.5 pl-[22px]">
                          <div className="text-[11px] text-vsc-text-faint italic">
                            Cancelled
                          </div>
                        </div>
                      )}
                      {run.error && (
                        <div className="py-1.5 pr-2.5 pl-[22px]">
                          <div className="text-[10px] font-semibold text-vsc-red mb-0.5 uppercase tracking-wide">
                            Error
                          </div>
                          <ErrorDisplay error={run.error} />
                          {run.errorValue != null && (
                            <div className="mt-1">
                              <ResultDisplay
                                customRenderers={resultRenderers}
                                result={run.errorValue}
                              />
                            </div>
                          )}
                        </div>
                      )}
                      {run.result != null && (
                        <div className="py-1.5 pr-2.5 pl-[22px]">
                          <div className="text-[10px] font-semibold text-vsc-green mb-0.5 uppercase tracking-wide">
                            Result
                          </div>
                          <ResultDisplay
                            customRenderers={resultRenderers}
                            result={run.result}
                          />
                        </div>
                      )}
                    </div>
                  );
                })}
              </div>
            ) : graphTargetName ? (
              <>
                <TabsContent
                  className="flex-1 min-h-0 mt-0 flex flex-col"
                  style={{ minHeight: 300 }}
                  value="graph"
                >
                  {workflowSwitcherBar}
                  {controlFlowGraph ? (
                    <GraphView
                      customRenderers={resultRenderers}
                      functionName={graphTargetName}
                      graph={controlFlowGraph}
                      onNodeClick={handleGraphNodeClick}
                      run={latestGraphRunSnapshot ?? null}
                      runError={latestGraphRunSnapshot?.error?.message ?? null}
                      runStatus={latestGraphRunSnapshot?.status}
                      selectedNodeId={highlightedNodeId}
                      valueBodyCache={valueBodyCache}
                      valueBodyCacheVersion={valueBodyCacheVersion}
                    />
                  ) : (
                    <div className="flex-1 flex items-center justify-center text-vsc-text-faint text-xs bg-vsc-bg h-full">
                      Loading graph...
                    </div>
                  )}
                </TabsContent>

                <TabsContent
                  className="flex-1 min-h-0 mt-0 flex flex-col"
                  style={{ minHeight: 300 }}
                  value="telemetry"
                >
                  <TelemetryView
                    error={telemetry.error}
                    evidence={telemetry.evidence}
                    executions={telemetry.executions}
                    loading={telemetry.loading}
                    onLoadMedia={handleLoadTelemetryMedia}
                    onOpenSource={handleOpenTelemetrySource}
                    onRefresh={telemetry.refresh}
                    onSelect={telemetry.select}
                    selectedId={telemetry.selectedId}
                    signatures={functionSignatures}
                    storeMissing={telemetry.storeMissing}
                  />
                </TabsContent>

                {canPreviewPrompt && (
                  <TabsContent
                    className="flex-1 flex flex-col overflow-hidden mt-0"
                    value="prompt"
                  >
                    {promptPreviewError && (
                      <div className="px-2.5 py-1.5 text-[10px] text-vsc-error bg-vsc-error/10 border-b border-vsc-error/20 shrink-0">
                        Preview error: {promptPreviewError}
                      </div>
                    )}
                    <div className="flex-1 overflow-auto font-vsc-mono text-xs bg-vsc-bg p-2.5 group relative">
                      {promptPreviewResult != null && (
                        <div className="absolute top-1 right-1 z-10">
                          <CopyButton textRef={promptContentRef} />
                        </div>
                      )}
                      <div ref={promptContentRef}>
                        {promptPreviewResult != null ? (
                          <ResultDisplay
                            customRenderers={resultRenderers}
                            result={promptPreviewResult}
                          />
                        ) : (
                          <div className="flex items-center justify-center text-vsc-text-faint text-xs h-full">
                            {previewLoading
                              ? 'Loading prompt preview...'
                              : 'Enter args to preview prompt'}
                          </div>
                        )}
                      </div>
                    </div>
                    {promptPreviewResult != null && (
                      <PromptStats
                        text={stringifyResult(promptPreviewResult)}
                      />
                    )}
                  </TabsContent>
                )}

                {canPreviewCurl && (
                  <TabsContent
                    className="flex-1 overflow-auto font-vsc-mono text-xs bg-vsc-bg p-2.5 mt-0"
                    value="curl"
                  >
                    {curlPreviewResult != null ? (
                      <ResultDisplay
                        customRenderers={resultRenderers}
                        result={curlPreviewResult}
                      />
                    ) : curlPreviewError ? (
                      <div className="flex items-center justify-center text-vsc-error text-xs h-full">
                        {curlPreviewError}
                      </div>
                    ) : (
                      <div className="flex items-center justify-center text-vsc-text-faint text-xs h-full">
                        {previewLoading
                          ? 'Loading cURL preview...'
                          : 'Enter args to preview cURL'}
                      </div>
                    )}
                  </TabsContent>
                )}

                <TabsContent
                  className="flex-1 flex flex-col min-h-0 mt-0"
                  value="run"
                >
                  <div className="nokey flex flex-col border-b border-vsc-border shrink-0">
                    <div className="flex items-center min-h-7">
                      <span className="px-2 py-1 text-[10px] text-vsc-text-faint font-vsc-mono bg-vsc-surface border-r border-vsc-border self-stretch flex items-center">
                        args
                      </span>
                      {showArgsForm ? (
                        <div className="flex-1" />
                      ) : (
                        <div className="flex-1 flex items-center min-w-0">
                          <Input
                            className="flex-1 h-7 rounded-none border-none font-vsc-mono text-xs"
                            onChange={onArgsJsonChange}
                            placeholder='{"key": "value"}'
                            spellCheck={false}
                            value={argsJson}
                          />
                          {argsFormUnavailable && (
                            <span className="px-2 text-[10px] text-vsc-text-faint whitespace-nowrap">
                              not a JSON object — form off
                            </span>
                          )}
                        </div>
                      )}
                      {paramSchemas !== undefined && (
                        <ToggleGroup
                          className="px-1.5 shrink-0"
                          onValueChange={setArgsMode}
                          options={[
                            { label: 'form', value: 'form' },
                            { label: 'raw', value: 'raw' },
                          ]}
                          size="sm"
                          value={argsMode}
                        />
                      )}
                      <Button
                        aria-label={isRunning ? 'Running' : 'Run'}
                        className="mx-1 my-0.5 shrink-0 text-[11px] font-semibold"
                        disabled={
                          runtimeControlsDisabled ||
                          isRunning ||
                          !selectedProject
                        }
                        onClick={onRunFunction}
                        size="xs"
                        variant="success"
                      >
                        {isRunning ? (
                          'Running...'
                        ) : (
                          <>
                            Run
                            <span className="font-normal opacity-70">
                              {RUN_SHORTCUT_HINT}
                            </span>
                          </>
                        )}
                      </Button>
                    </div>
                    {showArgsForm && paramSchemas && reconciledFormArgs && (
                      <div className="max-h-56 overflow-y-auto px-2 py-1.5 border-t border-vsc-border">
                        <ArgsForm
                          key={`${selectedProject ?? ''}:${selectedFn ?? ''}:${argsSchemaKey}`}
                          onChange={onArgsFormChange}
                          params={paramSchemas}
                          types={projectTypes}
                          value={reconciledFormArgs}
                        />
                      </div>
                    )}
                  </div>

                  <div
                    className="flex-1 min-h-0 flex flex-col bg-vsc-bg border-b border-vsc-border"
                    style={{ minHeight: 180 }}
                  >
                    {workflowSwitcherBar}
                    {controlFlowGraph ? (
                      <GraphView
                        customRenderers={resultRenderers}
                        functionName={graphTargetName}
                        graph={controlFlowGraph}
                        onNodeClick={handleGraphNodeClick}
                        run={latestGraphRunSnapshot ?? null}
                        runError={
                          latestGraphRunSnapshot?.error?.message ?? null
                        }
                        runStatus={latestGraphRunSnapshot?.status}
                        selectedNodeId={highlightedNodeId}
                        valueBodyCache={valueBodyCache}
                        valueBodyCacheVersion={valueBodyCacheVersion}
                      />
                    ) : (
                      <div className="flex-1 flex items-center justify-center text-vsc-text-faint text-xs bg-vsc-bg h-full">
                        Loading graph...
                      </div>
                    )}
                  </div>

                  <div
                    className="absolute left-0 right-0 z-10 h-1.5 cursor-row-resize bg-vsc-surface hover:bg-vsc-accent/30 transition-colors border-y border-vsc-border"
                    onMouseDown={onLogsResizeStart}
                    style={{ bottom: logsPanelHeight }}
                    title="Resize logs"
                  />

                  <div
                    className="absolute left-0 right-0 bottom-0 z-10 overflow-auto font-vsc-mono text-xs bg-vsc-bg"
                    ref={outputRef}
                    style={{ height: logsPanelHeight }}
                  >
                    {runValidationError && (
                      <div className="p-2.5 border-b border-vsc-border bg-vsc-error/10">
                        <ErrorDisplay error={runValidationError} />
                      </div>
                    )}

                    {functionRuns.length === 0 && !runValidationError && (
                      <div className="p-5 text-center text-vsc-text-faint text-[11px]">
                        Press Run to execute {selectedFn}()
                      </div>
                    )}

                    {functionRuns.map((run, boundaryIdx) => {
                      const isLatest = boundaryIdx === 0;
                      const isCurrentGeneration =
                        currentUpdate?.generation != null &&
                        run.projectGeneration === currentUpdate.generation;
                      const canViewRunInGraph =
                        functionNames.includes(run.functionName) &&
                        isCurrentGeneration;
                      const isLlmFunctionRun = llmFunctionNames.has(
                        run.functionName,
                      );
                      const statusCls =
                        run.status === 'error'
                          ? 'bg-vsc-red'
                          : run.status === 'success'
                            ? 'bg-vsc-green'
                            : run.status === 'cancelled'
                              ? 'bg-vsc-yellow'
                              : 'bg-vsc-text-muted';

                      return (
                        <div
                          className={
                            !isLatest ? 'border-b-2 border-vsc-border' : ''
                          }
                          key={run.id}
                        >
                          <div className="flex items-center bg-vsc-surface border-b border-vsc-border-subtle">
                            <button
                              aria-label={`View ${run.functionName} run in graph`}
                              className="flex flex-1 min-w-0 items-center gap-1.5 px-2.5 py-1.5 text-left hover:bg-vsc-accent/10 focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-vsc-accent disabled:cursor-default disabled:hover:bg-transparent"
                              disabled={!canViewRunInGraph}
                              onClick={() => handleSelectHistoryRun(run)}
                              title={
                                !functionNames.includes(run.functionName)
                                  ? 'This function is not available in the current build'
                                  : isCurrentGeneration
                                    ? 'View this run in the graph'
                                    : 'This run belongs to an older build'
                              }
                              type="button"
                            >
                              <span
                                className={`w-1.5 h-1.5 rounded-full shrink-0 ${statusCls}`}
                              />
                              <span className="text-vsc-accent font-semibold text-[11px]">
                                {run.functionName}()
                              </span>
                              <span className="text-vsc-text-faint text-[10px] flex-1 overflow-hidden text-ellipsis whitespace-nowrap">
                                {run.argsJson}
                              </span>
                            </button>
                            {run.status === 'running' && (
                              <>
                                <span className="text-vsc-text-muted text-[10px]">
                                  running...
                                </span>
                                <TooltipProvider>
                                  <Tooltip>
                                    <TooltipTrigger asChild>
                                      <Button
                                        className="mr-1 h-5 w-5 text-vsc-text-muted hover:text-vsc-error"
                                        onClick={() =>
                                          onCancelFunctionRun(run.id)
                                        }
                                        size="icon"
                                        variant="ghost"
                                      >
                                        <Square size={12} />
                                      </Button>
                                    </TooltipTrigger>
                                    <TooltipContent>
                                      Cancel execution
                                    </TooltipContent>
                                  </Tooltip>
                                </TooltipProvider>
                              </>
                            )}
                            {run.durationMs != null && (
                              <span className="px-2.5 text-vsc-text-faint text-[10px] shrink-0">
                                {run.durationMs}ms
                              </span>
                            )}
                          </div>

                          {run.rootInput != null && (
                            <div className="py-1.5 pr-2.5 pl-[22px] border-b border-vsc-border-subtle">
                              <div className="text-[10px] font-semibold text-vsc-text-muted mb-0.5 uppercase tracking-wide">
                                Input
                              </div>
                              <ResultDisplay
                                customRenderers={resultRenderers}
                                result={run.rootInput}
                              />
                            </div>
                          )}

                          {run.fetchLogs.map((log) => {
                            const isExp = expandedLogId === log.id;
                            const statusColorCls =
                              log.status === null
                                ? 'text-vsc-text-muted'
                                : log.status >= 200 && log.status < 300
                                  ? 'text-vsc-green'
                                  : log.status === 0
                                    ? 'text-vsc-red'
                                    : 'text-vsc-yellow';
                            return (
                              <div key={`n-${log.id}`}>
                                <button
                                  className="flex w-full items-center gap-1.5 border-0 border-b border-vsc-border-subtle bg-transparent py-0.5 pr-2.5 pl-[22px] text-left cursor-pointer"
                                  onClick={() =>
                                    setExpandedLogId(isExp ? null : log.id)
                                  }
                                  type="button"
                                >
                                  <span
                                    className={`${statusColorCls} font-semibold text-[11px]`}
                                  >
                                    {log.status ?? '...'}
                                  </span>
                                  <span className="text-vsc-text-faint text-[10px]">
                                    {log.method}
                                  </span>
                                  <RequestUrlLabel
                                    requestHeaders={log.requestHeaders}
                                    url={log.url}
                                  />
                                  {log.durationMs != null && (
                                    <span className="text-vsc-text-faint text-[10px]">
                                      {log.durationMs}ms
                                    </span>
                                  )}
                                  <span className="text-vsc-text-faint text-[9px]">
                                    {isExp ? '\u25B4' : '\u25BE'}
                                  </span>
                                </button>
                                {isExp && (
                                  <div className="py-2 pr-2.5 pl-[22px] flex flex-col gap-2 border-b border-vsc-border">
                                    {log.error && (
                                      <CodeBlock variant="error">
                                        {log.error}
                                      </CodeBlock>
                                    )}
                                    <div>
                                      <div className="text-[10px] font-semibold text-vsc-text-muted mb-0.5 uppercase tracking-wide">
                                        Request Headers
                                      </div>
                                      <CodeBlock>
                                        {JSON.stringify(
                                          log.requestHeaders,
                                          null,
                                          2,
                                        )}
                                      </CodeBlock>
                                    </div>
                                    {log.requestBody && (
                                      <div>
                                        <div className="text-[10px] font-semibold text-vsc-text-muted mb-0.5 uppercase tracking-wide">
                                          Request Body
                                        </div>
                                        <CodeBlock>
                                          {tryFormatJson(log.requestBody)}
                                        </CodeBlock>
                                      </div>
                                    )}
                                    {log.responseBody != null && (
                                      <div>
                                        <div className="text-[10px] font-semibold text-vsc-text-muted mb-0.5 uppercase tracking-wide">
                                          Response Body
                                        </div>
                                        <CodeBlock>
                                          {tryFormatJson(log.responseBody)}
                                        </CodeBlock>
                                      </div>
                                    )}
                                  </div>
                                )}
                              </div>
                            );
                          })}

                          {run.inputRequests.map((req) => (
                            <div
                              className="flex items-center gap-2 px-[22px] py-1.5 border-b border-vsc-border bg-vsc-surface"
                              key={req.id}
                            >
                              <span className="text-vsc-text-faint text-xs shrink-0">
                                {req.prompt ?? 'Input:'}
                              </span>
                              <input
                                // biome-ignore lint/a11y/noAutofocus: focus the newly requested inline input
                                autoFocus
                                className="flex-1 bg-vsc-bg border border-vsc-border rounded px-2 py-1 text-xs text-vsc-text font-vsc-mono focus:outline-none focus:border-vsc-accent"
                                onKeyDown={(e) => {
                                  if (e.key === 'Enter') {
                                    submitRunInput(
                                      run.id,
                                      req.id,
                                      e.currentTarget.value,
                                    );
                                  }
                                }}
                              />
                            </div>
                          ))}

                          {run.outputChunks.length > 0 && (
                            <div className="py-1.5 pr-2.5 pl-[22px] border-b border-vsc-border-subtle">
                              <div className="text-[10px] font-semibold text-vsc-text-muted mb-0.5 uppercase tracking-wide">
                                Output
                              </div>
                              <RunOutputTerminal
                                chunks={run.outputChunks}
                                runKey={run.id}
                              />
                            </div>
                          )}

                          {run.status === 'cancelled' && (
                            <div className="py-1.5 pr-2.5 pl-[22px]">
                              <div className="text-[11px] text-vsc-text-faint italic">
                                Cancelled
                              </div>
                            </div>
                          )}
                          {run.error && (
                            <div className="py-1.5 pr-2.5 pl-[22px]">
                              <div className="text-[10px] font-semibold text-vsc-red mb-0.5 uppercase tracking-wide">
                                Error
                              </div>
                              <ErrorDisplay
                                error={run.error}
                                onRetry={onRunFunction}
                              />
                              {run.errorValue != null && (
                                <div className="mt-1">
                                  <ResultDisplay
                                    customRenderers={resultRenderers}
                                    result={run.errorValue}
                                  />
                                </div>
                              )}
                            </div>
                          )}
                          {run.result != null && (
                            <div className="py-1.5 pr-2.5 pl-[22px]">
                              {run.status === 'success' &&
                                run.fetchLogs.length > 0 && (
                                  <div className="mb-1">
                                    <MetadataBadges
                                      durationMs={run.durationMs}
                                      fetchLogs={run.fetchLogs}
                                    />
                                  </div>
                                )}
                              <div className="space-y-1">
                                <div className="flex items-center gap-1">
                                  <div className="text-[10px] font-semibold text-vsc-green uppercase tracking-wide">
                                    Result
                                  </div>
                                  {isLlmFunctionRun && (
                                    <ToggleGroup
                                      onValueChange={(v) =>
                                        setResultModes((prev) => ({
                                          ...prev,
                                          [run.id]: v as 'parsed' | 'raw',
                                        }))
                                      }
                                      options={[
                                        { label: 'Parsed', value: 'parsed' },
                                        { label: 'Raw', value: 'raw' },
                                      ]}
                                      size="sm"
                                      value={resultModes[run.id] ?? 'parsed'}
                                    />
                                  )}
                                  <CopyButton
                                    iconSize={11}
                                    text={stringifyResult(run.result)}
                                  />
                                </div>
                                {isLlmFunctionRun &&
                                (resultModes[run.id] ?? 'parsed') === 'raw' ? (
                                  <pre className="whitespace-pre-wrap break-all font-vsc-mono text-[11px] text-vsc-text bg-vsc-bg-secondary p-2 rounded border border-vsc-border max-h-[400px] overflow-auto">
                                    {stringifyResult(run.result)}
                                  </pre>
                                ) : (
                                  <ResultDisplay
                                    customRenderers={resultRenderers}
                                    result={run.result}
                                  />
                                )}
                              </div>
                            </div>
                          )}
                        </div>
                      );
                    })}
                  </div>
                </TabsContent>
              </>
            ) : (
              <div className="flex-1 flex items-center justify-center text-vsc-text-faint text-xs bg-vsc-bg">
                {isLoadingProject
                  ? 'Loading project...'
                  : viewingCollection
                    ? 'Collection not yet available — click Refresh'
                    : 'Select a function to run'}
              </div>
            )}
          </div>
        </div>
      </Tabs>

      <ApiKeysDialog
        envVars={envVars}
        onDeleteEnvVar={removeEnvVar}
        onImportEnvVars={importEnvVars}
        onOpenChange={(open) => {
          setShowApiKeysDialog(open);
          showApiKeysDialogRef.current = open;
          if (!open) {
            for (const [id, pending] of pendingEnvRequestsRef.current) {
              const value = envVarsRef.current[pending.variable];
              if (pending.runScoped) {
                void executionStore
                  .respondToEnv(
                    pending.runScoped.boundaryId,
                    pending.runScoped.envRequestId,
                    value,
                  )
                  .catch((error) => {
                    console.warn(
                      '[ExecutionPanel] respondToEnv failed:',
                      error,
                    );
                  });
              } else {
                port.postMessage({
                  id,
                  type: 'envVarResponse',
                  value,
                  variable: pending.variable,
                });
              }
            }
            pendingEnvRequestsRef.current.clear();
          }
        }}
        onRevertToShell={revertToShell}
        onSetEnvVar={addEnvVar}
        onToggleProxy={setGatewayEnabled}
        open={showApiKeysDialog}
        proxyEnabled={BOUNDARY_PROXY_URL_KEY in envVars}
        requiredKeys={knownRequiredKeys}
        shellDeletedKeys={shellDeletedKeys}
        shellEnvVars={shellEnvVars}
        shellOverriddenKeys={shellOverriddenKeys}
        showProxyEnvVar={getProxyEnvVarConfig().visible}
      />
    </>
  );
};

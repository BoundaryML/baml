import type { ProjectEntry } from './project-label';
export type LogLevel = 'debug' | 'info' | 'warn' | 'error';

export interface LogDecoration {
  line: number;
  level: LogLevel;
  message: string;
  count: number;
}

interface SourceNavigationTargetBase {
  line: number;
  column: number;
  endLine?: number;
  endColumn?: number;
  startOffset?: number;
  endOffset?: number;
}

export type SourceNavigationTarget = SourceNavigationTargetBase &
  (
    | { fileId: number; filePath?: string }
    | { filePath: string; fileId?: number }
  );

export interface DiagnosticEntry {
  severity: 'error' | 'warning' | 'info';
  message: string;
}

export type FunctionKind = 'llm' | 'expr';
export type FunctionOrigin =
  | 'userDefined'
  | 'companion'
  | 'internal'
  | 'autoDerive';

export interface LlmCapabilities {
  renderPrompt: boolean;
  buildRequest: boolean;
  clientName?: string;
}

export interface ParamSchema {
  name: string;
  hasDefault: boolean;
  defaultExpression?: string;
  schema: FieldSchema;
}

export interface FieldSchemaField {
  name: string;
  schema: FieldSchema;
}

export type FieldSchema =
  | { type: 'string' }
  | { type: 'int' }
  | { type: 'float' }
  | { type: 'bool' }
  | { type: 'null' }
  | { type: 'bigint' }
  | { type: 'media'; kind: string }
  | { type: 'literal'; value: unknown }
  | { type: 'ref'; name: string }
  | { type: 'enumVariant'; name: string; value: string }
  | { type: 'list'; item: FieldSchema }
  | { type: 'map'; key: FieldSchema; value: FieldSchema }
  | { type: 'tuple'; elements: FieldSchema[] }
  | { type: 'optional'; inner: FieldSchema }
  | { type: 'union'; variants: FieldSchema[] }
  | { type: 'unsupported'; display: string };

export type TypeSchema =
  | { kind: 'class'; fields: FieldSchemaField[] }
  | { kind: 'enum'; values: string[] }
  | { kind: 'alias'; schema: FieldSchema };

export interface FunctionInfo {
  name: string;
  kind: FunctionKind;
  origin: FunctionOrigin;
  signature?: string;
  sourcePosition?: {
    file: string;
    line: number;
    column: number;
  };
  capabilities?: LlmCapabilities;
  params?: ParamSchema[];
}

export interface ProjectUpdate {
  isBexCurrent: boolean;
  generation?: number;
  functions: FunctionInfo[];
  types?: Record<string, TypeSchema>;
  diagnostics: DiagnosticEntry[];
}

export type PlaygroundNotification =
  | { type: 'listProjects'; projects: (ProjectEntry | string)[] }
  | { type: 'updateProject'; project: string; update: ProjectUpdate }
  | {
      type: 'openPlayground';
      project: string;
      functionName?: string;
      testName?: string;
      testsetName?: string;
    }
  | {
      type: 'controlFlowGraphResult';
      functionName: string;
      graph: ControlFlowGraph | null;
      requestId?: number;
    }
  | { type: 'cursorContext'; context: CursorContext }
  | {
      type: 'testCollectionResult';
      project: string;
      generation: number;
      callId: number;
      data: number[];
      expandError?: { testsetName: string; message: string };
    }
  | ({ type: 'valueBody' } & ValueBodyResponse);

export type CfgNodeType =
  | 'functionRoot'
  | 'llmFunction'
  | 'headerContextEnter'
  | 'branchGroup'
  | 'branchArm'
  | 'loop'
  | 'otherScope'
  | 'return';

export interface CfgNode {
  id: number;
  parentNodeId: number | null;
  logFilterKey: string;
  label: string;
  sourceExpr: number | null;
  sourceSpan?: SourceNavigationTarget;
  nodeType: CfgNodeType;
  llmClient?: string;
  calleeName?: string;
  calleeNames?: string[];
  isContainer: boolean;
}

export interface CfgEdge {
  src: number;
  dst: number;
  label?: string;
}

export interface ControlFlowGraph {
  nodes: Record<string, CfgNode>;
  edgesBySrc: Record<string, CfgEdge[]>;
}

export interface CursorContext {
  functionName: string | null;
  isWorkflow: boolean;
  workflowMemberships: string[];
  sourceExprId: number | null;
  sourceExprCandidates?: number[];
  sourceExprFunctionName?: string | null;
  testName: string | null;
  cursorOffset?: number | null;
}

export interface FetchLogEntry {
  id: number;
  timestamp: number;
  method: string;
  url: string;
  requestHeaders: Record<string, string>;
  requestBody: string;
  status: number | null;
  responseBody: string | null;
  error: string | null;
  durationMs: number | null;
  responseHeaders: Record<string, string> | null;
}

export interface EnvVarRequest {
  id: number;
  variable: string;
}

export type BoundaryId = string;
export type RunCursor = number;

export type ValueCodec = 'bamlOutboundValue';
export type ValueAvailability =
  | 'pending'
  | 'available'
  | 'missing'
  | 'omitted'
  | 'lost';

export interface ValueRef {
  id: string;
  codec: ValueCodec;
  availability: ValueAvailability;
  originalSizeBytes: number | null;
  retainedSizeBytes: number | null;
  diagnostic: string | null;
}

export interface ValueBodyResponse {
  requestId: number;
  boundaryId: BoundaryId;
  valueRefId: string;
  codec: ValueCodec;
  availability: ValueAvailability;
  bodyBase64?: string;
  diagnostic?: string;
}

export type RunStatus =
  | 'pending'
  | 'running'
  | 'waitingForInput'
  | 'waitingForEnv'
  | 'cancelling'
  | 'succeeded'
  | 'failed'
  | 'cancelled'
  | 'panicked';

export type RunTarget =
  | { kind: 'function'; functionName: string }
  | { kind: 'test'; generation: number; testName: string }
  | { kind: 'preview'; parentFunctionName: string; helper: string }
  | {
      kind: 'companion';
      parentBoundaryId: BoundaryId | null;
      functionName: string;
    }
  | { kind: 'internal'; name: string };

export type RunVisibility =
  | { kind: 'history' }
  | { kind: 'scoped'; scopeId: string }
  | { kind: 'hidden' }
  | { kind: 'debugOnly' };

export interface RunRequestSummary {
  projectId: string;
  projectGeneration: number;
  target: RunTarget;
  argsSummary: string | null;
  optionsSummary: string | null;
}

export interface RunResult {
  valueRef: ValueRef | null;
  value?: string | null;
  rendererHint: string | null;
  supportingPayloadIds: string[];
}

export interface RunError {
  class: string;
  message: string;
  details: string | null;
  valueRef: ValueRef | null;
}

export interface RunCancellation {
  requestedAtMs: number;
  completedAtMs: number | null;
  reason: string | null;
}

export interface RunDiagnostic {
  severity: 'error' | 'warning' | 'info';
  code: string | null;
  message: string;
  callNodeId: string | null;
  payloadId: string | null;
}

export interface RunSourceLocation {
  filePath?: string | null;
  fileId?: number | null;
  line: number;
  column: number;
  endLine?: number | null;
  endColumn?: number | null;
  startOffset?: number | null;
  endOffset?: number | null;
}

export type RunRequestState =
  | 'pending'
  | 'resolved'
  | 'cancelled'
  | 'expired'
  | 'runTerminal';

export interface PayloadBody {
  state:
    | { kind: 'inlineBytes' }
    | { kind: 'inlineJson' }
    | { kind: 'retainedByRef'; id: string }
    | { kind: 'truncated' }
    | { kind: 'compacted' }
    | { kind: 'omittedByPolicy' };
  contentType: string | null;
  originalSizeBytes: number | null;
  retainedSizeBytes: number | null;
}

export interface PayloadEvent {
  id: string;
  callNodeId: string | null;
  timestampMs: number;
  kind:
    | {
        type: 'fetchStarted';
        fetchId: string;
        method: string;
        url: string;
        requestHeaders: Array<{
          name: string;
          valueRedacted: boolean;
          value?: string | null;
        }>;
      }
    | {
        type: 'fetchUpdated';
        fetchId: string;
        status: number | null;
        durationMs: number | null;
        responseHeaders: Array<{
          name: string;
          valueRedacted: boolean;
          value?: string | null;
        }>;
        error: string | null;
      }
    | {
        type: 'inputRequested';
        requestId: string;
        prompt: string | null;
        state: RunRequestState;
      }
    | { type: 'inputResolved'; requestId: string; state: RunRequestState }
    | {
        type: 'envRequested';
        requestId: string;
        key: string;
        state: RunRequestState;
        waiterCount: number;
      }
    | {
        type: 'envResolved';
        requestId: string;
        key: string;
        status:
          | 'resolvedFromOverride'
          | 'resolvedFromProcess'
          | 'resolvedFromUser'
          | 'declinedMissing';
        state: RunRequestState;
        valueRedacted: boolean;
        displayValue: string | null;
      }
    | {
        type: 'log';
        level: string | null;
        message: string;
        source: RunSourceLocation | null;
        valueRef: ValueRef | null;
      }
    | {
        type: 'output';
        stream: 'stdout' | 'stderr';
        text: string;
      }
    | {
        type: 'capturedValue';
        role: 'rootInput' | 'callInput' | 'callOutput' | 'callError';
        label: string | null;
        valueRef: ValueRef | null;
      };
  redaction: {
    valueRedacted: boolean;
    displaySafe: boolean;
    reason: string | null;
    policyId: string | null;
  };
  body: PayloadBody | null;
}

export interface Run {
  boundaryId: BoundaryId;
  target: RunTarget;
  visibility: RunVisibility;
  status: RunStatus;
  createdAtMs: number;
  startedAtMs: number | null;
  completedAtMs: number | null;
  timeAnchor: { epochCreatedAtMs: number; traceZeroNs: string };
  request: RunRequestSummary;
  result: RunResult | null;
  error: RunError | null;
  cancellation: RunCancellation | null;
  payloads: PayloadEvent[];
  diagnostics: RunDiagnostic[];
  cursor: RunCursor;
}

export interface RunSummary {
  boundaryId: BoundaryId;
  target: RunTarget;
  visibility: RunVisibility;
  status: RunStatus;
  request: RunRequestSummary;
  touchedFunctions: string[];
  createdAtMs: number;
  completedAtMs: number | null;
  retention: string;
}

export interface TelemetryExecution {
  executionId: string;
  entryFqn: string | null;
  sourceLabel: string | null;
  revisionId: string | null;
  status:
    | 'running'
    | 'abandoned'
    | 'succeeded'
    | 'failed'
    | 'cancelled'
    | 'panicked'
    | 'incomplete'
    | null;
  indexState: string | null;
  valueState: string | null;
  startedAtMs: number | null;
  durationNs: number | null;
  totalCalls: number | null;
  totalErrors: number | null;
  callsRetained: number | null;
  threadsTotal: number | null;
  sourceState?: SourceVerification;
}

export type SourceVerification = 'verified' | 'stale' | 'unverified';

export interface TelemetryThread {
  threadId: string;
  parentThreadId: string | null;
  spawnCallId: string | null;
  spawnFqn: string | null;
  spawnSiteFile: string | null;
  spawnSiteLine: number | null;
  spawnSiteState?: string | null;
  name: string | null;
  kind: 'root' | 'spawn' | null;
  startedNs: number | null;
  endedNs: number | null;
  endStatus: 'completed' | 'cancelled' | 'errored' | null;
}

export interface TelemetryCallPath {
  callPathId: string;
  parentCallPathId: string | null;
  depth: number | null;
  fqn: string | null;
  kind: string | null;
  origin: string | null;
  edgeKind: 'root' | 'call' | 'spawn' | null;
  callSiteFile: string | null;
  callSiteLine: number | null;
  callSiteStart: number | null;
  callSiteEnd: number | null;
  callSiteState?: string | null;
  callsStarted: number | null;
  completedCalls?: number | null;
  callsSelected: number | null;
  completedOk: number | null;
  completedError: number | null;
  completedCancelled: number | null;
  outcomeState?:
    | 'recorded'
    | 'none_observed'
    | 'not_recorded'
    | 'partial'
    | 'invalid'
    | 'overflow';
  inclusiveNs: number | null;
  directChildNs: number | null;
  awaitNs: number | null;
  selfNs: number | null;
  timingComplete: boolean | null;
  overflowReason: string | null;
}

export interface TelemetryCall {
  callId: string;
  parentCallId: string | null;
  threadId: string | null;
  callPathId: string | null;
  fqn: string | null;
  kind: string | null;
  edgeKind: 'root' | 'call' | 'spawn' | null;
  callSiteFile: string | null;
  callSiteLine: number | null;
  callSiteState?: string | null;
  errorOccurrenceId?: string | null;
  errorLinked?: boolean;
  startedNs: number | null;
  endedNs: number | null;
  durationNs: number | null;
  status: 'ok' | 'errored' | 'cancelled' | 'exited' | 'incomplete' | null;
  selectionReasons: string[];
  argsState: string | null;
  outputState: string | null;
  errorState: string | null;
  argsCid: string | null;
  outputCid: string | null;
  errorCid: string | null;
  errorId: string | null;
  args: string | null;
  output: string | null;
  error: string | null;
}

export interface TelemetryMedia {
  kind: string;
  mime: string;
  base64: string | null;
  url: string | null;
  bytesLen: number | null;
}

export interface TelemetryErrorCapture {
  errorId: string;
  grain?: 'throw' | 'errored_call';
  callId?: string | null;
  callFqn?: string | null;
  callThreadId?: string | null;
  throwCallId: string | null;
  throwThreadId: string | null;
  throwCallPathId: string | null;
  throwFqn: string | null;
  throwSiteFile: string | null;
  throwSiteLine: number | null;
  throwSiteStart?: number | null;
  throwSiteEnd?: number | null;
  throwSiteState?: string | null;
  kind: string | null;
  raiseKind?: string | null;
  originState?: 'fresh' | 'proven' | 'ambiguous' | 'unresolved' | null;
  originVia?: string | null;
  originCandidates?: number | null;
  unresolvedReason?: string | null;
  unwindResult?: string | null;
  handlerFqn?: string | null;
  propagation?: TelemetryErrorStep[];
  failedCallIds?: string[];
  inheritedStack?: string[];
  source: string | null;
  valueState: string | null;
  valueCid: string | null;
  stackComplete: boolean | null;
  stack: string[];
  value: string | null;
}

export interface TelemetryErrorStep {
  raiseId: string;
  kind: string | null;
  fqn: string | null;
  threadId: string | null;
  site: {
    state: string | null;
    file: string | null;
    line: number | null;
    start: number | null;
    end: number | null;
  };
  result: string | null;
  handlerFqn: string | null;
}

export interface ExecutionTelemetry {
  execution: TelemetryExecution | null;
  threads: TelemetryThread[];
  callPaths: TelemetryCallPath[];
  calls: TelemetryCall[];
  errors: TelemetryErrorCapture[];
}

export interface RunListFilter {
  projectId?: string;
  projectGeneration?: number;
  kinds?: RunTarget['kind'][];
  callTreeContainsFunction?: string;
  visibility?: 'historyOnly' | 'includeHidden' | 'allForDebug';
}

export type RunPatchChange =
  | { type: 'upsertPayload'; payload: PayloadEvent }
  | { type: 'upsertDiagnostic'; diagnostic: RunDiagnostic }
  | { type: 'setStatus'; status: RunStatus }
  | {
      type: 'complete';
      outcome:
        | { status: 'succeeded'; result: RunResult }
        | { status: 'failed'; error: RunError }
        | { status: 'cancelled'; cancellation: RunCancellation }
        | { status: 'panicked'; error: RunError };
    };

export interface RunPatch {
  boundaryId: BoundaryId;
  cursor: RunCursor;
  changes: RunPatchChange[];
}

export type RequestCommandOutcome =
  | 'accepted'
  | 'alreadyResolved'
  | 'rejectedStale'
  | 'cancelled'
  | 'missing'
  | 'alreadyTerminal';

export type RunCursorExpiredReason =
  | 'expired'
  | 'compacted'
  | 'unknown'
  | 'future'
  | 'unavailable';

export type WebSocketOutMessage =
  | {
      type: 'hello';
      toolchainVersion: string;
      playgroundProtocol: number;
      minClientPlaygroundProtocol: number;
      capabilities: string[];
    }
  | { type: 'ready' }
  | { type: 'playgroundNotification'; notification: PlaygroundNotification }
  | { type: 'runStarted'; requestId?: number; run: Run }
  | { type: 'runPatch'; patch: RunPatch }
  | { type: 'commandAck'; requestId: number; outcome: string }
  | { type: 'commandError'; requestId: number; code: string; message: string }
  | { type: 'runList'; requestId: number; runs: RunSummary[] }
  | { type: 'historyList'; requestId: number; runs: RunSummary[] }
  | {
      type: 'executionList';
      requestId: number;
      executions: TelemetryExecution[];
      storeMissing?: boolean;
    }
  | {
      type: 'executionTelemetry';
      requestId: number;
      executionId: string;
      telemetry: ExecutionTelemetry;
    }
  | {
      type: 'telemetryMedia';
      requestId: number;
      cid: string;
      media: TelemetryMedia;
    }
  | {
      type: 'runSnapshot';
      requestId?: number;
      boundaryId: BoundaryId;
      snapshot: Run;
    }
  | ({ type: 'valueBody' } & ValueBodyResponse)
  | {
      type: 'runCursorExpired';
      requestId?: number;
      subscriptionId?: string;
      boundaryId: BoundaryId;
      reason: RunCursorExpiredReason;
    }
  | { type: 'envVarRequest'; id: number; variable: string }
  | { type: 'processEnvVars'; vars: Record<string, string> }
  | { type: 'envVarFromShell'; variable: string; value: string }
  | { type: 'knownEnvVarNames'; names: string[] }
  | {
      type: 'inputRequest';
      id: number;
      prompt: string | undefined;
      callId: number;
    }
  | { type: 'inputResolved'; id: number; callId: number }
  | {
      type: 'fetchLogNew';
      callId: number;
      id: number;
      method: string;
      url: string;
      requestHeaders: Record<string, string>;
      requestBody: string;
    }
  | {
      type: 'fetchLogUpdate';
      callId: number;
      logId: number;
      status?: number;
      durationMs?: number;
      responseBody?: string;
      error?: string;
      responseHeaders?: Record<string, string>;
    }
  | {
      type: 'controlFlowGraphResult';
      functionName: string;
      graph: ControlFlowGraph | null;
      requestId?: number;
    }
  | { type: 'cursorContext'; context: CursorContext };

export type WebSocketInMessage =
  | {
      type: 'startRun';
      requestId: number;
      project: string;
      functionName: string;
      args: string;
    }
  | {
      type: 'startPreviewRun';
      requestId: number;
      project: string;
      parentFunctionName: string;
      helper: string;
      functionName: string;
      args: string;
    }
  | {
      type: 'startTestRun';
      requestId: number;
      project: string;
      generation: number;
      testName: string;
    }
  | { type: 'cancelRun'; requestId: number; boundaryId: BoundaryId }
  | {
      type: 'respondToInput';
      requestId: number;
      boundaryId: BoundaryId;
      inputRequestId: string;
      value: string;
    }
  | {
      type: 'respondToEnv';
      requestId: number;
      boundaryId: BoundaryId;
      envRequestId: string;
      value?: string;
    }
  | { type: 'listRuns'; requestId: number; filter?: RunListFilter }
  | { type: 'listHistory'; requestId: number; filter?: RunListFilter }
  | { type: 'listExecutions'; requestId: number; project: string }
  | {
      type: 'readTelemetryMedia';
      requestId: number;
      project: string;
      cid: string;
    }
  | {
      type: 'openExecution';
      requestId: number;
      project: string;
      executionId: string;
    }
  | { type: 'openHistory'; requestId: number; boundaryId: BoundaryId }
  | { type: 'snapshot'; requestId: number; boundaryId: BoundaryId }
  | {
      type: 'readValue';
      requestId: number;
      boundaryId: BoundaryId;
      valueRef: ValueRef;
    }
  | {
      type: 'subscribe';
      requestId: number;
      subscriptionId: string;
      boundaryId: BoundaryId;
      afterCursor?: RunCursor;
    }
  | { type: 'unsubscribe'; requestId: number; subscriptionId: string }
  | {
      type: 'expandTestSet';
      project: string;
      generation: number;
      testsetName: string;
    }
  | {
      type: 'envVarResponse';
      id: number;
      value: string | undefined;
      variable?: string;
    }
  | { type: 'inputResponse'; id: number; value: string; callId: number }
  | { type: 'setEnvVar'; key: string; value: string }
  | { type: 'deleteEnvVar'; key: string }
  | { type: 'requestState' }
  | {
      type: 'ensureProjectRuntime';
      requestId: number;
      project: string;
      incarnation?: number;
    }
  | {
      type: 'releaseProjectRuntime';
      requestId: number;
      project: string;
      incarnation?: number;
    }
  | { type: 'requestCollectTests'; project: string }
  | {
      type: 'requestControlFlowGraph';
      project: string;
      functionName: string;
      requestId?: number;
    }
  | { type: 'cursorPosition'; file: string; line: number; column: number };

export type WorkerOutMessage =
  | { type: 'ready'; version?: string; commit?: string }
  | { type: 'playgroundNotification'; notification: PlaygroundNotification }
  | { type: 'diagnostics'; entries: DiagnosticEntry[] }
  | { type: 'runStarted'; requestId?: number; run: Run }
  | { type: 'runPatch'; patch: RunPatch }
  | {
      type: 'commandAck';
      requestId: number;
      outcome: RequestCommandOutcome | string;
    }
  | { type: 'commandError'; requestId: number; code: string; message: string }
  | { type: 'runList'; requestId: number; runs: RunSummary[] }
  | { type: 'historyList'; requestId: number; runs: RunSummary[] }
  | {
      type: 'executionList';
      requestId: number;
      executions: TelemetryExecution[];
      storeMissing?: boolean;
    }
  | {
      type: 'executionTelemetry';
      requestId: number;
      executionId: string;
      telemetry: ExecutionTelemetry;
    }
  | {
      type: 'telemetryMedia';
      requestId: number;
      cid: string;
      media: TelemetryMedia;
    }
  | {
      type: 'runSnapshot';
      requestId?: number;
      boundaryId: BoundaryId;
      snapshot: Run;
    }
  | ({ type: 'valueBody' } & ValueBodyResponse)
  | {
      type: 'runCursorExpired';
      requestId?: number;
      subscriptionId?: string;
      boundaryId: BoundaryId;
      reason: RunCursorExpiredReason;
    }
  | { type: 'fetchLogNew'; callId: number; entry: FetchLogEntry }
  | { type: 'fetchLogUpdate'; logId: number; patch: Partial<FetchLogEntry> }
  | { type: 'envVarRequest'; id: number; variable: string }
  | { type: 'processEnvVars'; vars: Record<string, string> }
  | { type: 'envVarFromShell'; variable: string; value: string }
  | { type: 'knownEnvVarNames'; names: string[] }
  | {
      type: 'inputRequest';
      id: number;
      prompt: string | undefined;
      callId: number;
    }
  | { type: 'inputResolved'; id: number; callId: number }
  | { type: 'vfsFileChanged'; path: string; content: string }
  | { type: 'vfsFileDeleted'; path: string }
  | { type: 'buildTime'; value: string }
  | {
      type: 'controlFlowGraphResult';
      functionName: string;
      graph: ControlFlowGraph | null;
      requestId?: number;
    }
  | { type: 'cursorContext'; context: CursorContext }
  | { type: 'logDecorations'; decorations: LogDecoration[] }
  | { type: 'clearLogDecorations' }
  | { type: 'wasmPanic'; message: string; stack?: string };

export type WorkerInMessage =
  | {
      type: 'startRun';
      requestId: number;
      project: string;
      functionName: string;
      args: string;
    }
  | {
      type: 'startPreviewRun';
      requestId: number;
      project: string;
      parentFunctionName: string;
      helper: string;
      functionName: string;
      args: string;
    }
  | {
      type: 'startTestRun';
      requestId: number;
      project: string;
      generation: number;
      testName: string;
    }
  | { type: 'cancelRun'; requestId: number; boundaryId: BoundaryId }
  | {
      type: 'respondToInput';
      requestId: number;
      boundaryId: BoundaryId;
      inputRequestId: string;
      value: string;
    }
  | {
      type: 'respondToEnv';
      requestId: number;
      boundaryId: BoundaryId;
      envRequestId: string;
      value?: string;
    }
  | { type: 'listRuns'; requestId: number; filter?: RunListFilter }
  | { type: 'listHistory'; requestId: number; filter?: RunListFilter }
  | { type: 'listExecutions'; requestId: number; project: string }
  | {
      type: 'readTelemetryMedia';
      requestId: number;
      project: string;
      cid: string;
    }
  | {
      type: 'openExecution';
      requestId: number;
      project: string;
      executionId: string;
    }
  | { type: 'openHistory'; requestId: number; boundaryId: BoundaryId }
  | { type: 'snapshot'; requestId: number; boundaryId: BoundaryId }
  | {
      type: 'readValue';
      requestId: number;
      boundaryId: BoundaryId;
      valueRef: ValueRef;
    }
  | {
      type: 'subscribe';
      requestId: number;
      subscriptionId: string;
      boundaryId: BoundaryId;
      afterCursor?: RunCursor;
    }
  | { type: 'unsubscribe'; requestId: number; subscriptionId: string }
  | {
      type: 'envVarResponse';
      id: number;
      value: string | undefined;
      variable?: string;
    }
  | { type: 'inputResponse'; id: number; value: string; callId: number }
  | { type: 'setEnvVar'; key: string; value: string }
  | { type: 'deleteEnvVar'; key: string }
  | { type: 'selectProject'; root: string }
  | { type: 'requestState' }
  | {
      type: 'ensureProjectRuntime';
      requestId: number;
      project: string;
      incarnation?: number;
    }
  | {
      type: 'releaseProjectRuntime';
      requestId: number;
      project: string;
      incarnation?: number;
    }
  | {
      type: 'requestControlFlowGraph';
      project: string;
      functionName: string;
      requestId?: number;
    }
  | { type: 'cursorPosition'; file: string; line: number; column: number }
  | { type: 'requestCollectTests'; project: string }
  | {
      type: 'expandTestSet';
      project: string;
      generation: number;
      testsetName: string;
    }
  | { type: 'filesChanged'; files: Record<string, string> }
  | { type: 'dispose' };

export interface WorkerInitMessage {
  port: MessagePort;
  initialFiles: Record<string, string>;
  rootPath: string;
}

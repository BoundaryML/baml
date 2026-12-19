// biome-ignore-all lint/style/useFilenamingConvention: Preserve the existing public class filename.

import { isPlaygroundProtocolCompatible } from '../protocol';
import type { RuntimePort } from '../runtime-port';
import type {
  WebSocketInMessage,
  WebSocketOutMessage,
  WorkerInMessage,
  WorkerOutMessage,
} from '../worker-protocol';

const MAX_RECONNECT_DELAY = 5000;

const MAX_PRE_SESSION_QUEUE = 64;

export const PORT_DISCONNECTED_ERROR_CODE = 'disconnected';

export class WebSocketRuntimePort implements RuntimePort {
  private url: string;
  private ws: WebSocket | null = null;
  private handlers = new Set<(msg: WorkerOutMessage) => void>();
  private outQueue: WebSocketInMessage[] = [];
  private inBuffer: WorkerOutMessage[] = [];
  private disposed = false;
  private reconnectDelay = 500;
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private playgroundCompatible = false;
  private handshakeComplete = false;
  private everHadSession = false;
  private desiredRuntimeLease: Extract<
    WorkerInMessage,
    { type: 'ensureProjectRuntime' }
  > | null = null;

  constructor(url: string) {
    this.url = url;
    this.connect();
  }

  private connect(): void {
    if (this.disposed) return;

    this.handshakeComplete = false;
    this.playgroundCompatible = false;

    let socket: WebSocket;
    try {
      socket = new WebSocket(this.url);
      this.ws = socket;
    } catch {
      this.scheduleReconnect();
      return;
    }

    socket.onopen = () => {
      if (this.ws !== socket) return;
      this.reconnectDelay = 500;
      socket.send(JSON.stringify({ type: 'requestState' }));
    };

    socket.onmessage = (event: MessageEvent) => {
      if (this.ws !== socket) return;
      try {
        const raw: WebSocketOutMessage = JSON.parse(event.data as string);
        const msg = this.fromServer(raw);
        if (!msg) return;
        this.deliver(msg);
      } catch (e) {
        console.warn('WebSocketRuntimePort: failed to parse message', e);
      }
    };

    socket.onclose = () => {
      if (this.ws !== socket) return;
      this.ws = null;
      this.handshakeComplete = false;
      this.playgroundCompatible = false;
      if (this.everHadSession) {
        this.dropQueuedCommands('connection closed');
      }
      if (!this.disposed) {
        this.scheduleReconnect();
      }
    };

    socket.onerror = () => {
    };
  }

  private scheduleReconnect(): void {
    if (this.disposed || this.reconnectTimer) return;
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null;
      this.connect();
    }, this.reconnectDelay);
    this.reconnectDelay = Math.min(
      this.reconnectDelay * 2,
      MAX_RECONNECT_DELAY,
    );
  }

  private get sendable(): boolean {
    return (
      this.ws !== null &&
      this.ws.readyState === WebSocket.OPEN &&
      this.handshakeComplete &&
      this.playgroundCompatible
    );
  }

  postMessage(msg: WorkerInMessage): void {
    if (msg.type === 'ensureProjectRuntime') {
      this.desiredRuntimeLease = msg;
    } else if (
      msg.type === 'releaseProjectRuntime' &&
      this.desiredRuntimeLease?.project === msg.project &&
      this.desiredRuntimeLease.incarnation === msg.incarnation
    ) {
      this.desiredRuntimeLease = null;
    }

    if (
      msg.type === 'requestState' &&
      (!this.ws || this.ws.readyState !== WebSocket.OPEN)
    ) {
      return;
    }

    const serverMsg = this.toServer(msg);
    if (!serverMsg) return;

    if (
      (msg.type === 'ensureProjectRuntime' ||
        msg.type === 'releaseProjectRuntime') &&
      !this.sendable
    ) {
      return;
    }

    if (this.sendable) {
      this.ws!.send(JSON.stringify(serverMsg));
      return;
    }

    if (!this.everHadSession && !this.handshakeComplete) {
      this.outQueue.push(serverMsg);
      if (this.outQueue.length > MAX_PRE_SESSION_QUEUE) {
        const dropped = this.outQueue.shift()!;
        this.synthesizeDropError(
          dropped,
          'queue overflow before the first playground handshake',
        );
      }
      return;
    }

    this.synthesizeDropError(serverMsg, 'playground connection unavailable');
  }

  private dropQueuedCommands(reason: string): void {
    const dropped = this.outQueue.splice(0);
    for (const msg of dropped) {
      this.synthesizeDropError(msg, reason);
    }
  }

  private synthesizeDropError(msg: WebSocketInMessage, reason: string): void {
    const requestId = (msg as { requestId?: unknown }).requestId;
    if (typeof requestId !== 'number') return;
    this.deliver({
      code: PORT_DISCONNECTED_ERROR_CODE,
      message: `Playground command dropped: ${reason}.`,
      requestId,
      type: 'commandError',
    });
  }

  onMessage(handler: (msg: WorkerOutMessage) => void): () => void {
    this.handlers.add(handler);

    if (this.inBuffer.length > 0) {
      const buffered = this.inBuffer.splice(0);
      for (const msg of buffered) {
        handler(msg);
      }
    }

    return () => {
      this.handlers.delete(handler);
    };
  }

  dispatchLocalMessage(msg: WorkerOutMessage): void {
    this.deliver(msg);
  }

  dispose(): void {
    this.disposed = true;
    if (this.reconnectTimer) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    if (this.ws) {
      this.ws.onclose = null;
      this.ws.close();
      this.ws = null;
    }
    this.handlers.clear();
    this.outQueue = [];
    this.inBuffer = [];
    this.desiredRuntimeLease = null;
  }

  private toServer(msg: WorkerInMessage): WebSocketInMessage | null {
    switch (msg.type) {
      case 'startRun':
        this.clearLogDecorations();
        return {
          args: msg.args,
          functionName: msg.functionName,
          project: msg.project,
          requestId: msg.requestId,
          type: 'startRun',
        };
      case 'startPreviewRun':
        this.clearLogDecorations();
        return {
          args: msg.args,
          functionName: msg.functionName,
          helper: msg.helper,
          parentFunctionName: msg.parentFunctionName,
          project: msg.project,
          requestId: msg.requestId,
          type: 'startPreviewRun',
        };
      case 'startTestRun':
        this.clearLogDecorations();
        return {
          generation: msg.generation,
          project: msg.project,
          requestId: msg.requestId,
          testName: msg.testName,
          type: 'startTestRun',
        };
      case 'cancelRun':
        return {
          boundaryId: msg.boundaryId,
          requestId: msg.requestId,
          type: 'cancelRun',
        };
      case 'respondToInput':
        return {
          boundaryId: msg.boundaryId,
          inputRequestId: msg.inputRequestId,
          requestId: msg.requestId,
          type: 'respondToInput',
          value: msg.value,
        };
      case 'respondToEnv':
        return {
          boundaryId: msg.boundaryId,
          envRequestId: msg.envRequestId,
          requestId: msg.requestId,
          type: 'respondToEnv',
          value: msg.value,
        };
      case 'listRuns':
        return {
          filter: msg.filter,
          requestId: msg.requestId,
          type: 'listRuns',
        };
      case 'listHistory':
        return {
          filter: msg.filter,
          requestId: msg.requestId,
          type: 'listHistory',
        };
      case 'openHistory':
        return {
          boundaryId: msg.boundaryId,
          requestId: msg.requestId,
          type: 'openHistory',
        };
      case 'listExecutions':
        return {
          project: msg.project,
          requestId: msg.requestId,
          type: 'listExecutions',
        };
      case 'openExecution':
        return {
          executionId: msg.executionId,
          project: msg.project,
          requestId: msg.requestId,
          type: 'openExecution',
        };
      case 'readTelemetryMedia':
        return {
          cid: msg.cid,
          project: msg.project,
          requestId: msg.requestId,
          type: 'readTelemetryMedia',
        };
      case 'snapshot':
        return {
          boundaryId: msg.boundaryId,
          requestId: msg.requestId,
          type: 'snapshot',
        };
      case 'readValue':
        return {
          boundaryId: msg.boundaryId,
          requestId: msg.requestId,
          type: 'readValue',
          valueRef: msg.valueRef,
        };
      case 'subscribe':
        return {
          afterCursor: msg.afterCursor,
          boundaryId: msg.boundaryId,
          requestId: msg.requestId,
          subscriptionId: msg.subscriptionId,
          type: 'subscribe',
        };
      case 'unsubscribe':
        return {
          requestId: msg.requestId,
          subscriptionId: msg.subscriptionId,
          type: 'unsubscribe',
        };
      case 'envVarResponse':
        return {
          id: msg.id,
          type: 'envVarResponse',
          value: msg.value,
          variable: msg.variable,
        };
      case 'setEnvVar':
        return { key: msg.key, type: 'setEnvVar', value: msg.value };
      case 'deleteEnvVar':
        return { key: msg.key, type: 'deleteEnvVar' };
      case 'selectProject':
        return null;
      case 'filesChanged':
        return null;
      case 'requestState':
        return { type: 'requestState' };
      case 'ensureProjectRuntime':
        return {
          incarnation: msg.incarnation,
          project: msg.project,
          requestId: msg.requestId,
          type: 'ensureProjectRuntime',
        };
      case 'releaseProjectRuntime':
        return {
          incarnation: msg.incarnation,
          project: msg.project,
          requestId: msg.requestId,
          type: 'releaseProjectRuntime',
        };
      case 'requestControlFlowGraph':
        return {
          functionName: msg.functionName,
          project: msg.project,
          type: 'requestControlFlowGraph',
          ...(msg.requestId !== undefined ? { requestId: msg.requestId } : {}),
        };
      case 'cursorPosition':
        return {
          column: msg.column,
          file: msg.file,
          line: msg.line,
          type: 'cursorPosition',
        };
      case 'requestCollectTests':
        return { project: msg.project, type: 'requestCollectTests' };
      case 'expandTestSet':
        return {
          generation: msg.generation,
          project: msg.project,
          testsetName: msg.testsetName,
          type: 'expandTestSet',
        };
      case 'inputResponse':
        return {
          callId: msg.callId,
          id: msg.id,
          type: 'inputResponse',
          value: msg.value,
        };
      case 'dispose':
        return null;
    }
    msg satisfies never;
    return null;
  }

  private fromServer(raw: WebSocketOutMessage): WorkerOutMessage | null {
    if (raw.type === 'hello') {
      this.playgroundCompatible = isPlaygroundProtocolCompatible(
        raw.playgroundProtocol,
        raw.minClientPlaygroundProtocol,
      );
      this.handshakeComplete = true;
      if (this.everHadSession) {
        this.inBuffer = [];
      }
      this.everHadSession = true;
      if (!this.playgroundCompatible) {
        console.warn(
          `BAML playground protocol ${raw.playgroundProtocol} from toolchain ${raw.toolchainVersion} is incompatible with this extension.`,
        );
        this.dropQueuedCommands('playground protocol is incompatible');
        return null;
      }
      if (this.desiredRuntimeLease) {
        const lease = this.toServer(this.desiredRuntimeLease);
        if (lease) this.ws?.send(JSON.stringify(lease));
      }
      const queued = this.outQueue.splice(0);
      for (const pending of queued) {
        this.ws?.send(JSON.stringify(pending));
      }
      return null;
    }

    if (!this.handshakeComplete || !this.playgroundCompatible) return null;

    switch (raw.type) {
      case 'ready':
        return { type: 'ready' };
      case 'playgroundNotification':
        return {
          notification: raw.notification,
          type: 'playgroundNotification',
        };
      case 'runStarted':
        return {
          requestId: raw.requestId,
          run: raw.run,
          type: 'runStarted',
        };
      case 'runPatch':
        return { patch: raw.patch, type: 'runPatch' };
      case 'commandAck':
        return {
          outcome: raw.outcome,
          requestId: raw.requestId,
          type: 'commandAck',
        };
      case 'commandError':
        return {
          code: raw.code,
          message: raw.message,
          requestId: raw.requestId,
          type: 'commandError',
        };
      case 'runList':
        return { requestId: raw.requestId, runs: raw.runs, type: 'runList' };
      case 'executionList':
        return {
          executions: raw.executions,
          requestId: raw.requestId,
          storeMissing: raw.storeMissing,
          type: 'executionList',
        };
      case 'executionTelemetry':
        return {
          executionId: raw.executionId,
          requestId: raw.requestId,
          telemetry: raw.telemetry,
          type: 'executionTelemetry',
        };
      case 'telemetryMedia':
        return {
          cid: raw.cid,
          media: raw.media,
          requestId: raw.requestId,
          type: 'telemetryMedia',
        };
      case 'runSnapshot':
        return {
          boundaryId: raw.boundaryId,
          requestId: raw.requestId,
          snapshot: raw.snapshot,
          type: 'runSnapshot',
        };
      case 'valueBody':
        return {
          availability: raw.availability,
          bodyBase64: raw.bodyBase64,
          boundaryId: raw.boundaryId,
          codec: raw.codec,
          diagnostic: raw.diagnostic,
          requestId: raw.requestId,
          type: 'valueBody',
          valueRefId: raw.valueRefId,
        };
      case 'runCursorExpired':
        return {
          boundaryId: raw.boundaryId,
          reason: raw.reason,
          requestId: raw.requestId,
          subscriptionId: raw.subscriptionId,
          type: 'runCursorExpired',
        };
      case 'envVarRequest':
        return { id: raw.id, type: 'envVarRequest', variable: raw.variable };
      case 'processEnvVars':
        return { type: 'processEnvVars', vars: raw.vars };
      case 'envVarFromShell':
        return {
          type: 'envVarFromShell',
          value: raw.value,
          variable: raw.variable,
        };
      case 'knownEnvVarNames':
        return { names: raw.names, type: 'knownEnvVarNames' };
      case 'inputRequest':
        return {
          callId: raw.callId,
          id: raw.id,
          prompt: raw.prompt,
          type: 'inputRequest',
        };
      case 'inputResolved':
        return { callId: raw.callId, id: raw.id, type: 'inputResolved' };
      case 'fetchLogNew':
        return {
          callId: raw.callId,
          entry: {
            durationMs: null,
            error: null,
            id: raw.id,
            method: raw.method,
            requestBody: raw.requestBody,
            requestHeaders: raw.requestHeaders,
            responseBody: null,
            responseHeaders: null,
            status: null,
            timestamp: Date.now(),
            url: raw.url,
          },
          type: 'fetchLogNew',
        };
      case 'fetchLogUpdate':
        return {
          logId: raw.logId,
          patch: {
            ...(raw.status !== undefined ? { status: raw.status } : {}),
            ...(raw.durationMs !== undefined
              ? { durationMs: raw.durationMs }
              : {}),
            ...(raw.responseBody !== undefined
              ? { responseBody: raw.responseBody }
              : {}),
            ...(raw.error !== undefined ? { error: raw.error } : {}),
            ...(raw.responseHeaders !== undefined
              ? { responseHeaders: raw.responseHeaders }
              : {}),
          },
          type: 'fetchLogUpdate',
        };
      case 'controlFlowGraphResult':
        return {
          functionName: raw.functionName,
          graph: (raw.graph ?? null) as
            | import('../worker-protocol').ControlFlowGraph
            | null,
          type: 'controlFlowGraphResult',
          ...(raw.requestId !== undefined ? { requestId: raw.requestId } : {}),
        };
      case 'cursorContext':
        return {
          context: raw.context as import('../worker-protocol').CursorContext,
          type: 'cursorContext',
        };
      default:
        return null;
    }
  }

  private deliver(msg: WorkerOutMessage): void {
    if (this.handlers.size === 0) {
      this.inBuffer.push(msg);
    } else {
      for (const h of this.handlers) h(msg);
    }
  }

  private clearLogDecorations(): void {
    this.deliver({ type: 'clearLogDecorations' });
  }
}

import { WebSocketRuntimePort } from '@b/pkg-playground';
import type { EditorBackend, EditorConnection, WorkbenchHandle } from './backend';

export interface RemoteBackendOptions {
  lspUrl: string;
  runtimeUrl: string;
  windowLabel?: string;
}

export function remoteUrlsFromLocation(
  loc: { host: string; protocol: string } = window.location,
): { lspUrl: string; runtimeUrl: string } {
  const scheme = loc.protocol === 'https:' ? 'wss' : 'ws';
  return {
    lspUrl: `${scheme}://${loc.host}/api/lsp`,
    runtimeUrl: `${scheme}://${loc.host}/api/ws`,
  };
}

export function createRemoteBackend(options: RemoteBackendOptions): EditorBackend {
  return {
    windowLabel: options.windowLabel ?? 'BAML Playground',
    supportsReload: false,
    async connect(_handle: WorkbenchHandle): Promise<EditorConnection> {
      const runtimePort = new WebSocketRuntimePort(options.runtimeUrl);

      return {
        lcConnection: {
          options: { $type: 'WebSocketUrl', url: options.lspUrl },
        },
        runtimePort,
        onCursorMoved(file, line, column) {
          runtimePort.postMessage({ type: 'cursorPosition', file, line, column });
        },
        dispose() {
          runtimePort.dispose();
        },
      };
    },
  };
}

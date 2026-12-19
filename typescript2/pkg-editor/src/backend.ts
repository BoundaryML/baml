import type { ConnectionConfig } from 'monaco-languageclient/lcwrapper';
import type { RuntimePort } from '@b/pkg-playground';

export interface WorkbenchFs {
  mkdir(uri: unknown): Promise<void> | void;
  writeFile(uri: unknown, content: Uint8Array, opts: unknown): Promise<void> | void;
  delete(uri: unknown, opts: unknown): Promise<void> | void;
  readFile(uri: unknown): Promise<Uint8Array> | Uint8Array;
}

export interface WorkbenchHandle {
  readonly vscode: typeof import('vscode');
  readonly liveFiles: Record<string, string>;
  readonly fileSystemProvider: WorkbenchFs;
  readonly encoder: TextEncoder;
  readonly decoder: TextDecoder;
  updateBlobUrl(filename: string, bytes: Uint8Array): void;
  removeBlobUrl(filename: string): void;
  notifyFilesChanged(files?: Record<string, string>): void;
  isDisposed(): boolean;
}

export interface EditorConnection {
  lcConnection: ConnectionConfig;
  runtimePort: RuntimePort;
  onFilesChanged?(files: Record<string, string>): void;
  onCursorMoved?(file: string, line: number, column: number): void;
  dispose(): void | Promise<void>;
}

export interface EditorBackend {
  connect(handle: WorkbenchHandle): Promise<EditorConnection>;
  readonly supportsReload?: boolean;
  readonly windowLabel?: string;
}

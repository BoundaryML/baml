'use client';

export { MonacoEditor } from './MonacoEditor';
export type { MonacoEditorProps } from './MonacoEditor';

export type {
  EditorBackend,
  EditorConnection,
  WorkbenchHandle,
  WorkbenchFs,
} from './backend';

export {
  createRemoteBackend,
  remoteUrlsFromLocation,
} from './remote-backend';
export type { RemoteBackendOptions } from './remote-backend';

export {
  isMediaPath,
  mimeFromPath,
  toDataUrl,
  fromDataUrl,
  MIME_TYPES,
} from './media';

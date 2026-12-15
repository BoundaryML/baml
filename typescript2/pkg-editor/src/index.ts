'use client';

// Shared Monaco workbench (file tree + editor + LSP + Playground pane).
export { MonacoEditor } from './MonacoEditor';
export type { MonacoEditorProps } from './MonacoEditor';

// The pluggable transport seam.
export type {
  EditorBackend,
  EditorConnection,
  WorkbenchHandle,
  WorkbenchFs,
} from './backend';

// Media helpers (text vs data-URL files).
export {
  isMediaPath,
  mimeFromPath,
  toDataUrl,
  fromDataUrl,
  MIME_TYPES,
} from './media';

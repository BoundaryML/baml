import { useEffect, useMemo, useState } from 'react';
import { MonacoEditor, createRemoteBackend, remoteUrlsFromLocation } from '@b/pkg-editor';
import '@b/pkg-editor/views-workbench.css';

interface SourceFile {
  path: string;
  relativePath?: string;
  relative_path?: string;
  content: string;
}

interface SourceFilesResponse {
  project: string;
  files: SourceFile[];
}

export interface RemoteEditorViewProps {
  project: string;
  onUnsavedChange?: (hasUnsaved: boolean) => void;
}

const RemoteEditorView: React.FC<RemoteEditorViewProps> = ({ project, onUnsavedChange }) => {
  const [files, setFiles] = useState<Record<string, string> | null>(null);
  const [error, setError] = useState<string | null>(null);

  const backend = useMemo(() => {
    const { lspUrl, runtimeUrl } = remoteUrlsFromLocation();
    return createRemoteBackend({ lspUrl, runtimeUrl, windowLabel: 'BAML Playground' });
  }, []);

  useEffect(() => {
    let cancelled = false;
    setFiles(null);
    setError(null);
    void (async () => {
      try {
        const res = await fetch(`/api/source-files?project=${encodeURIComponent(project)}`);
        if (!res.ok) throw new Error(`Failed to load source files (${res.status})`);
        const data = (await res.json()) as SourceFilesResponse;
        if (cancelled) return;
        const map: Record<string, string> = {};
        for (const f of data.files) {
          const relativePath = f.relativePath ?? f.relative_path;
          if (!relativePath) {
            throw new Error('Invalid source file payload: missing relative path');
          }
          map[relativePath] = f.content;
        }
        setFiles(map);
      } catch (e) {
        if (!cancelled) setError(e instanceof Error ? e.message : String(e));
      }
    })();
    return () => { cancelled = true; };
  }, [project]);

  if (error) {
    return (
      <div className="flex h-full w-full items-center justify-center p-4 text-sm text-red-400">
        Failed to open editor: {error}
      </div>
    );
  }

  if (!files) {
    return (
      <div className="flex h-full w-full items-center justify-center text-sm text-muted-foreground">
        Loading project…
      </div>
    );
  }

  return (
    <MonacoEditor
      files={files}
      onFilesChange={() => {}}
      backend={backend}
      workspaceRoot={project}
      showSaveHint
      onUnsavedChange={onUnsavedChange}
      height="100%"
    />
  );
};

export default RemoteEditorView;

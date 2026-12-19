/** biome-ignore-all lint/style/useFilenamingConvention: the root component and its file are named together */

import {
  ExecutionPanel,
  type SourceNavigationTarget,
  toProjectEntry,
  WebSocketRuntimePort,
} from '@b/pkg-playground';
import { lazy, Suspense, useEffect, useRef, useState } from 'react';

const RemoteEditorView = lazy(() => import('./RemoteEditorView'));

declare global {
  interface Window {
    __PLAYGROUND_WS_URL?: string;
    __PLAYGROUND_CURSOR_POSITION?: CursorPositionMessage['position'];
    __PLAYGROUND_OPEN_TARGET?: OpenPlaygroundMessage['target'];
    acquireVsCodeApi?: () => { postMessage: (message: unknown) => void };
  }
}

let vscodeApi: { postMessage: (message: unknown) => void } | null | undefined;

interface CursorPositionMessage {
  type: 'cursorPosition';
  position: {
    file: string;
    line: number;
    column: number;
  };
}

interface OpenPlaygroundMessage {
  type: 'openPlayground';
  target: {
    project: string;
    functionName?: string;
    testName?: string;
    testsetName?: string;
  };
}

interface OpenInBrowserMessage {
  type: 'openInBrowser';
  project?: string;
}

function getVsCodeApi() {
  if (vscodeApi !== undefined) return vscodeApi;
  vscodeApi =
    typeof window.acquireVsCodeApi === 'function'
      ? window.acquireVsCodeApi()
      : null;
  return vscodeApi;
}

const App: React.FC = () => {
  const [port, setPort] = useState<WebSocketRuntimePort | null>(null);
  const [activeProject, setActiveProject] = useState<string | null>(null);
  const [showEditor, setShowEditor] = useState(false);
  const [editorHasUnsaved, setEditorHasUnsaved] = useState(false);
  const [editorEverOpened, setEditorEverOpened] = useState(false);
  const portRef = useRef<WebSocketRuntimePort | null>(null);
  const pendingCursorPositionRef = useRef<
    CursorPositionMessage['position'] | null
  >(null);
  const pendingOpenTargetRef = useRef<OpenPlaygroundMessage['target'] | null>(
    null,
  );
  const inVsCode = getVsCodeApi() !== null;
  const canShowEditor = !inVsCode;

  useEffect(() => {
    portRef.current = port;
    if (!port) return;

    if (pendingOpenTargetRef.current) {
      const target = pendingOpenTargetRef.current;
      pendingOpenTargetRef.current = null;
      setActiveProject(target.project);
      port.dispatchLocalMessage({
        notification: {
          project: target.project,
          type: 'openPlayground',
          ...(target.functionName !== undefined
            ? { functionName: target.functionName }
            : {}),
          ...(target.testName !== undefined
            ? { testName: target.testName }
            : {}),
          ...(target.testsetName !== undefined
            ? { testsetName: target.testsetName }
            : {}),
        },
        type: 'playgroundNotification',
      });
    }

    if (pendingCursorPositionRef.current) {
      const position = pendingCursorPositionRef.current;
      pendingCursorPositionRef.current = null;
      port.postMessage({
        column: position.column,
        file: position.file,
        line: position.line,
        type: 'cursorPosition',
      });
    }
  }, [port]);

  useEffect(() => {
    const scheme = window.location.protocol === 'https:' ? 'wss' : 'ws';
    const wsUrl =
      window.__PLAYGROUND_WS_URL ??
      `${scheme}://${window.location.host}/api/ws`;
    const runtimePort = new WebSocketRuntimePort(wsUrl);
    setPort(runtimePort);
    return () => runtimePort.dispose();
  }, []);

  useEffect(() => {
    if (!port) return;
    const unsubscribe = port.onMessage((msg) => {
      if (msg.type !== 'playgroundNotification') return;
      const n = msg.notification;
      if (n.type === 'openPlayground') {
        setActiveProject(n.project);
      } else if (n.type === 'listProjects' && n.projects.length > 0) {
        setActiveProject((prev) => prev ?? toProjectEntry(n.projects[0]).path);
      }
    });
    port.postMessage({ type: 'requestState' });
    return unsubscribe;
  }, [port]);

  useEffect(() => {
    const forwardCursorPosition = (
      position: CursorPositionMessage['position'],
    ) => {
      const currentPort = portRef.current;
      if (!currentPort) {
        pendingCursorPositionRef.current = position;
        return;
      }
      currentPort.postMessage({
        column: position.column,
        file: position.file,
        line: position.line,
        type: 'cursorPosition',
      });
    };

    const forwardOpenPlayground = (target: OpenPlaygroundMessage['target']) => {
      setActiveProject(target.project);
      const currentPort = portRef.current;
      if (!currentPort) {
        pendingOpenTargetRef.current = target;
        return;
      }
      currentPort.dispatchLocalMessage({
        notification: {
          project: target.project,
          type: 'openPlayground',
          ...(target.functionName !== undefined
            ? { functionName: target.functionName }
            : {}),
          ...(target.testName !== undefined
            ? { testName: target.testName }
            : {}),
          ...(target.testsetName !== undefined
            ? { testsetName: target.testsetName }
            : {}),
        },
        type: 'playgroundNotification',
      });
    };

    const initialPosition = window.__PLAYGROUND_CURSOR_POSITION;
    if (initialPosition) {
      forwardCursorPosition(initialPosition);
    }
    const initialOpenTarget = window.__PLAYGROUND_OPEN_TARGET;
    if (initialOpenTarget) {
      forwardOpenPlayground(initialOpenTarget);
    }

    const onMessage = (event: MessageEvent<unknown>) => {
      const message = event.data as
        | Partial<CursorPositionMessage | OpenPlaygroundMessage>
        | undefined;
      if (message?.type === 'cursorPosition' && message.position) {
        forwardCursorPosition(message.position);
      } else if (message?.type === 'openPlayground' && message.target) {
        forwardOpenPlayground(message.target);
      }
    };

    window.addEventListener('message', onMessage);
    getVsCodeApi()?.postMessage({ type: 'webviewReady' });
    return () => window.removeEventListener('message', onMessage);
  }, []);

  if (!port) {
    return (
      <main className="playground-root h-full w-full overflow-hidden flex flex-col items-center justify-center text-sm text-muted-foreground gap-2">
        <p>Connecting to playground server...</p>
      </main>
    );
  }

  const editorActive = showEditor && canShowEditor && activeProject !== null;
  if (editorActive && !editorEverOpened) {
    setEditorEverOpened(true);
  }

  return (
    <div className="playground-root flex h-full min-h-0 w-full flex-col overflow-hidden">
      {(inVsCode || canShowEditor) && (
        <header className="flex h-10 shrink-0 items-center justify-end gap-2 border-b border-border bg-background px-2">
          {editorActive && (
            <span
              className={
                'flex items-center gap-1.5 rounded-md px-2.5 py-1 text-xs font-semibold ' +
                (editorHasUnsaved
                  ? 'bg-amber-500 text-black'
                  : 'bg-emerald-600/90 text-white')
              }
              title={
                editorHasUnsaved
                  ? 'You have unsaved changes. Press ⌘S / Ctrl+S to write them to disk.'
                  : 'All changes saved to disk.'
              }
            >
              <span
                className={
                  'inline-block h-2 w-2 rounded-full ' +
                  (editorHasUnsaved ? 'bg-black/80' : 'bg-white/90')
                }
              />
              {editorHasUnsaved ? 'Unsaved — ⌘S to save' : 'All saved'}
            </span>
          )}
          {canShowEditor && (
            <>
              <button
                className="h-7 rounded-md border border-border px-3 text-xs font-medium text-foreground hover:bg-muted disabled:cursor-not-allowed disabled:opacity-50"
                disabled={!showEditor && activeProject === null}
                onClick={() => setShowEditor((v) => !v)}
                title={
                  activeProject === null
                    ? 'Waiting for a BAML project to load…'
                    : showEditor
                      ? 'Hide the code editor'
                      : 'Open the code editor alongside the playground'
                }
                type="button"
              >
                {showEditor ? 'Playground only' : 'Open editor'}
              </button>
            </>
          )}
          {inVsCode && (
            <button
              className="h-7 rounded-md border border-border px-3 text-xs font-medium text-foreground hover:bg-muted"
              onClick={() => {
                const message: OpenInBrowserMessage = {
                  type: 'openInBrowser',
                  ...(activeProject ? { project: activeProject } : {}),
                };
                getVsCodeApi()?.postMessage(message);
              }}
              type="button"
            >
              Open in browser
            </button>
          )}
        </header>
      )}
      {editorEverOpened && (
        <div
          className="min-h-0 flex-1"
          style={{ display: editorActive ? 'flex' : 'none' }}
        >
          <Suspense
            fallback={
              <div className="flex h-full w-full items-center justify-center text-sm text-muted-foreground">
                Loading editor…
              </div>
            }
          >
            <RemoteEditorView
              onUnsavedChange={setEditorHasUnsaved}
              project={activeProject!}
            />
          </Suspense>
        </div>
      )}
      {!editorActive && (
        <ExecutionPanel
          onNavigateToSource={(source: SourceNavigationTarget) => {
            getVsCodeApi()?.postMessage({ source, type: 'navigateToSource' });
          }}
          port={port}
        />
      )}
    </div>
  );
};

export default App;

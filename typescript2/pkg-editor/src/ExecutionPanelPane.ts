// biome-ignore-all lint/style/useFilenamingConvention: Keep the existing public module path.
// biome-ignore-all lint/suspicious/noExplicitAny: Monaco's dynamic editor registration APIs are not publicly typed.

import type { RuntimePort, SourceNavigationTarget } from '@b/pkg-playground';
import type { Dimension } from '@codingame/monaco-vscode-api/vscode/vs/base/browser/dom';
import { createElement } from 'react';
import { createRoot, type Root } from 'react-dom/client';

let portResolve: ((port: RuntimePort) => void) | null = null;
const portPromise = new Promise<RuntimePort>((resolve) => {
  portResolve = resolve;
});
let currentPort: RuntimePort | null = null;
let currentConnectionVersion = 0;
const portChangeListeners = new Set<(port: RuntimePort) => void>();
let reloadCallback: (() => void) | null = null;
let navigateToSource: ((source: SourceNavigationTarget) => void) | null = null;

const PANE_TYPE_ID = 'baml.executionPanel';

let PlaygroundInputCtor: (new () => any) | null = null;
let singletonInput: any = null;

async function openPlaygroundTab(): Promise<void> {
  if (!PlaygroundInputCtor) return;
  if (!singletonInput || singletonInput.isDisposed?.()) {
    singletonInput = new PlaygroundInputCtor();
  }

  const { StandaloneServices } = await import('@codingame/monaco-vscode-api');
  const { IEditorService } = await import(
    '@codingame/monaco-vscode-api/vscode/vs/workbench/services/editor/common/editorService.service'
  );

  const editorService = StandaloneServices.get(IEditorService);
  const SIDE_GROUP = -2;
  await editorService.openEditor(
    singletonInput,
    { revealIfOpened: true },
    SIDE_GROUP,
  );
}

let registered = false;

export async function registerExecutionPanelPane(): Promise<void> {
  if (registered) return;
  registered = true;

  const [
    {
      SimpleEditorPane,
      SimpleEditorInput,
      registerEditorPane,
      EditorInputCapabilities,
    },
    vscode,
  ] = await Promise.all([
    import('@codingame/monaco-vscode-api/service-override/tools/views'),
    import('vscode'),
  ]);

  class PlaygroundInput extends SimpleEditorInput {
    constructor() {
      super(undefined);
      this.setName('Playground');
      this.setTitle('Playground');
      this.addCapability(EditorInputCapabilities.Singleton);
      this.addCapability(EditorInputCapabilities.Readonly);
    }

    get typeId(): string {
      return PANE_TYPE_ID;
    }

    get editorId(): string {
      return PANE_TYPE_ID;
    }
  }

  PlaygroundInputCtor = PlaygroundInput;

  class PlaygroundEditorPane extends SimpleEditorPane {
    private reactRoot: Root | null = null;
    private _el: HTMLElement | null = null;
    private _portChangeCleanup: (() => void) | undefined;

    async renderInput() {
      return { dispose() {} };
    }

    initialize(): HTMLElement {
      const el = document.createElement('div');
      el.style.overflow = 'hidden';
      el.style.display = 'flex';
      el.style.flexDirection = 'column';
      el.className = 'playground-root font-vsc text-vsc-text bg-vsc-panel';
      this._el = el;

      this.reactRoot = createRoot(el);

      this.reactRoot.render(
        createElement(
          'div',
          {
            style: { color: '#888', fontSize: 12, padding: 20 },
          },
          'Loading playground...',
        ),
      );

      const renderWithPort = (port: RuntimePort) => {
        import('@b/pkg-playground').then(({ ExecutionPanel }) => {
          this.reactRoot?.render(
            createElement(ExecutionPanel, {
              connectionVersion: currentConnectionVersion,
              key: `playground-${currentConnectionVersion}`,
              onNavigateToSource: navigateToSource ?? undefined,
              onReload: reloadCallback ?? undefined,
              port,
            }),
          );
        });
      };

      portPromise.then(renderWithPort);

      const onPortChange = (port: RuntimePort) => {
        renderWithPort(port);
      };
      portChangeListeners.add(onPortChange);
      const removeListener = () => portChangeListeners.delete(onPortChange);
      this._portChangeCleanup = removeListener;

      return el;
    }

    layout(dimension: Dimension): void {
      super.layout(dimension);
      if (this._el) {
        this._el.style.width = `${dimension.width}px`;
        this._el.style.height = `${dimension.height}px`;
      }
    }

    dispose(): void {
      this._portChangeCleanup?.();
      this._portChangeCleanup = undefined;
      this.reactRoot?.unmount();
      this.reactRoot = null;
      this._el = null;
      super.dispose();
    }
  }

  registerEditorPane(PANE_TYPE_ID, 'Playground', PlaygroundEditorPane as any, [
    PlaygroundInput,
  ]);

  vscode.commands.registerCommand('baml.openPlayground', () =>
    openPlaygroundTab(),
  );
}

export interface SetRuntimePortOptions {
  connectionVersion?: number;
}

export function setRuntimePort(
  port: RuntimePort,
  options?: SetRuntimePortOptions,
): void {
  currentPort = port;
  currentConnectionVersion =
    options?.connectionVersion ?? currentConnectionVersion;
  if (portResolve) {
    const shouldOpen = !singletonInput || singletonInput.isDisposed?.();
    portResolve(port);
    portResolve = null;
    if (shouldOpen) {
      void openPlaygroundTab().catch((error: unknown) => {
        console.error('[ExecutionPanelPane] failed to open Playground:', error);
      });
    }
  } else {
    portChangeListeners.forEach((cb) => cb(port));
  }
}

export function setReloadCallback(cb: () => void): void {
  reloadCallback = cb;
}

export function setNavigateToSource(
  cb: (source: SourceNavigationTarget) => void,
): void {
  navigateToSource = cb;
}

export function getCurrentPort(): RuntimePort | null {
  return currentPort;
}

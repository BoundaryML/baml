import * as fs from 'node:fs';
import * as path from 'node:path';
import {
  STDLIB_SCHEME,
  STDLIB_SOURCE_METHOD,
  StdlibDocuments,
  type StdlibSourceResult,
} from '@b/pkg-lsp';
import * as vscode from 'vscode';
import {
  LanguageClient,
  type LanguageClientOptions,
  type ServerOptions,
  State,
} from 'vscode-languageclient/node';
import {
  BAML_LSP_PROTOCOL_MAX,
  BAML_LSP_PROTOCOL_MIN,
  BAML_PLAYGROUND_PROTOCOL_MAX,
  BAML_PLAYGROUND_PROTOCOL_MIN,
  type BamlServerMetadata,
  isProtocolCompatible,
} from './compat';
import { WebviewPanel } from './panels/WebviewPanel';

// ── One client per window ────────────────────────────────────────────────
//
// The server multiplexes projects: it receives the window's workspace
// folders, discovers every BAML project underneath them, and serves ALL
// `.baml` documents, including read-only stdlib documents, which belong
// to no project and previously caused the extension to spawn a doomed
// sibling server per stdlib directory (its `baml.openBamlPanel`
// registration collided with the first client's and start() rejected).
// One client also makes the `baml.trace.server` setting work (the client
// id is the literal `baml`), and Start/Stop/Restart act on the whole
// window instead of one arbitrary project.

let client: LanguageClient | undefined;
/** The restart in flight, so a second request queues instead of racing. */
let restarting: Promise<void> | undefined;
let stdlibDocuments: StdlibDocuments;
let stdlibConnection: vscode.Disposable | undefined;
let clientStartFailed = false;
let knownProjects: ProjectEntry[] = [];
let currentServerState: 'starting' | 'running' | 'stopped' | 'error' =
  'starting';
let statusBarItem: vscode.StatusBarItem | undefined;
let playgroundDir: string | undefined;

// ── The `baml` wrapper ───────────────────────────────────────────────────
//
// The extension never runs a toolchain binary directly: it runs the `baml`
// wrapper, which picks the toolchain (`BAML_TOOLCHAIN`, else the nearest
// `[toolchain]` pin in a `baml.toml` or the `baml.workspace.toml` at or above
// its working directory, else the machine default) and execs it.

/** The folder in a package that holds its BAML files. */
const BAML_SRC_DIR = 'baml_src';

type WrapperSource = 'BAML_CLI_PATH' | 'baml.cliPath' | 'PATH';

interface Wrapper {
  path: string;
  source: WrapperSource;
}

/** Where the wrapper comes from, in precedence order. Resolved at every
 * server start, so a changed setting takes effect on restart. */
function resolveWrapper(): Wrapper {
  const fromEnv = process.env.BAML_CLI_PATH;
  if (fromEnv) {
    return { path: fromEnv, source: 'BAML_CLI_PATH' };
  }
  const fromConfig = vscode.workspace
    .getConfiguration('baml')
    .get<string | null>('cliPath');
  if (fromConfig) {
    return { path: fromConfig, source: 'baml.cliPath' };
  }
  return { path: 'baml', source: 'PATH' };
}

let wrapper: Wrapper = { path: 'baml', source: 'PATH' };

/**
 * The server's working directory: the window's first workspace folder. One
 * server serves the whole window, and the wrapper reads its toolchain pin by
 * walking up from its cwd, so the first folder (VS Code's primary) is the
 * pin that applies to every folder. Reordering folders takes effect on the
 * next start; `BAML_TOOLCHAIN` overrides any pin outright.
 */
function serverWorkingDirectory(): string | undefined {
  return vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
}

function getExtVersion(): string {
  return (
    vscode.extensions.getExtension('Boundary.baml-language')?.packageJSON
      ?.version ?? '?'
  );
}

/** A project as the server lists it: its root path, and the name it declares
 * in `[package].name` if it declares one. */
interface ProjectEntry {
  path: string;
  name?: string;
}

/**
 * How a project reads in the status bar.
 *
 * A package that names itself is shown by that name. Most do not, and the
 * fallback is the directory, kept with its parent so two checkouts of one
 * project stay apart.
 */
function projectLabel(project: ProjectEntry): string {
  if (project.name) {
    return project.name;
  }
  const normalized = path.normalize(project.path);
  const name = path.basename(normalized);
  const parent = path.basename(path.dirname(normalized));
  return parent && parent !== name ? `${parent}/${name}` : name || project.path;
}

/** Escape text for trusted Markdown, so a path's brackets or asterisks
 * cannot break the link that carries it. */
function escapeMarkdown(text: string): string {
  return text.replace(/[\\`*_[\]()<>]/g, '\\$&');
}

function buildStatusTooltip(
  serverState: 'starting' | 'running' | 'stopped' | 'error',
): vscode.MarkdownString {
  const serverVersion = client?.initializeResult?.serverInfo?.version ?? '—';

  const md = new vscode.MarkdownString(undefined, true);
  md.isTrusted = true;
  md.supportThemeIcons = true;

  md.appendMarkdown(
    `Extension Info: Version ${getExtVersion()}, Server Version ${serverVersion}\n\n`,
  );
  md.appendMarkdown('---\n\n');
  md.appendMarkdown('[$(output) Open Logs](command:baml.openLogs)\n\n');

  const projects = [...knownProjects].sort((left, right) =>
    projectLabel(left).localeCompare(projectLabel(right)),
  );
  if (projects.length > 0) {
    for (const project of projects) {
      const encoded = encodeURIComponent(JSON.stringify(project.path));
      md.appendMarkdown(
        `[$(play) Open Playground — ${escapeMarkdown(projectLabel(project))}](command:baml.openPlayground?${encoded})\n\n`,
      );
    }
  } else {
    md.appendMarkdown(
      '[$(play) Open Playground](command:baml.openPlayground)\n\n',
    );
  }

  md.appendMarkdown('---\n\n');

  if (serverState === 'running') {
    md.appendMarkdown(
      '[$(debug-stop) Stop Server](command:baml.stopLanguageServer)\n\n',
    );
    md.appendMarkdown(
      '[$(debug-restart) Restart Server](command:baml.restartLanguageServer)\n\n',
    );
  } else if (serverState === 'stopped' || serverState === 'error') {
    md.appendMarkdown(
      '[$(debug-start) Start Server](command:baml.startLanguageServer)\n\n',
    );
  }

  return md;
}

function updateStatusBar(state: 'starting' | 'running' | 'stopped' | 'error') {
  currentServerState = state;
  if (!statusBarItem) return;
  switch (state) {
    case 'starting':
      statusBarItem.text = '$(loading~spin) 🐑 BAML';
      break;
    case 'running':
      statusBarItem.text = '🐑 BAML';
      break;
    case 'stopped':
      statusBarItem.text = '$(circle-slash) 🐑 BAML';
      break;
    case 'error':
      statusBarItem.text = '$(error) 🐑 BAML';
      break;
  }
  statusBarItem.tooltip = buildStatusTooltip(state);
}

function refreshTooltip() {
  if (statusBarItem) {
    statusBarItem.tooltip = buildStatusTooltip(currentServerState);
  }
}

function getPlaygroundDir(
  context: vscode.ExtensionContext,
): string | undefined {
  const playgroundDir = vscode.Uri.joinPath(
    context.extensionUri,
    'dist',
    'playground',
  ).fsPath;
  return fs.existsSync(playgroundDir) ? playgroundDir : undefined;
}

function playgroundArgsForPath(projectPath?: string): {
  args: string[];
  cwd?: string;
} {
  if (!projectPath) {
    return { args: ['playground'] };
  }

  try {
    const stat = fs.statSync(projectPath);
    if (stat.isFile()) {
      return {
        args: ['playground', '--file', projectPath],
        cwd: path.dirname(projectPath),
      };
    }
    if (stat.isDirectory()) {
      return {
        args: ['playground', '--project-dir', projectPath],
        cwd: projectPath,
      };
    }
  } catch {
    // Fall through to --project-dir. The CLI will surface the real path error.
  }

  return { args: ['playground', '--project-dir', projectPath] };
}

function openPlaygroundInBrowserTerminal(projectPath?: string): void {
  const { args, cwd } = playgroundArgsForPath(projectPath);
  // The CLI IS the terminal's process (no shell): a shell-hosted server gets
  // killed about a second in when the Python extension reclaims the new
  // terminal to type its venv activation (it interrupts the foreground
  // process first). No shell also means no quoting and no shell integration.
  const terminal = vscode.window.createTerminal({
    name: 'BAML Playground',
    shellArgs: args,
    shellPath: wrapper.path,
    ...(cwd ? { cwd } : {}),
  });
  terminal.show(false);
}

function createClient(context: vscode.ExtensionContext): LanguageClient {
  wrapper = resolveWrapper();
  const cwd = serverWorkingDirectory();
  const serverOptions: ServerOptions = {
    args: ['lsp'],
    command: wrapper.path,
    options: {
      ...(cwd ? { cwd } : {}),
      env: {
        ...process.env,
        ...(playgroundDir ? { DEV_BAML_PLAYGROUND_DIR: playgroundDir } : {}),
      },
    },
  };

  const clientOptions: LanguageClientOptions = {
    // Every `.baml` document in the window — project files, files outside
    // any project (the server mints provisional roots for those), and
    // read-only stdlib documents alike. No `workspaceFolder` pin: the
    // client library forwards ALL workspace folders in `initialize` and
    // `workspace/didChangeWorkspaceFolders`, and the server discovers
    // projects underneath them.
    documentSelector: [
      { language: 'baml', scheme: 'file' },
      { language: 'baml', scheme: STDLIB_SCHEME },
    ],
    initializationOptions: {
      bamlClient: {
        capabilities: [
          'openPlayground.v1',
          'listProjects.v1',
          'playgroundWebSocket.v1',
        ],
        extensionVersion: getExtVersion(),
        kind: 'vscode',
        supportedLspProtocol: {
          max: BAML_LSP_PROTOCOL_MAX,
          min: BAML_LSP_PROTOCOL_MIN,
        },
        supportedPlaygroundProtocol: {
          max: BAML_PLAYGROUND_PROTOCOL_MAX,
          min: BAML_PLAYGROUND_PROTOCOL_MIN,
        },
      },
    },
    synchronize: {
      fileEvents: [
        vscode.workspace.createFileSystemWatcher('**/*.baml'),
        // Manifests, source folders and ignore files decide what is read. Their
        // changes reach the server as didChangeWatchedFiles; it rediscovers.
        vscode.workspace.createFileSystemWatcher(
          `**/{baml.toml,baml.workspace.toml,.gitignore,.ignore,${BAML_SRC_DIR}}`,
        ),
      ],
    },
  };

  // The literal id `baml` is what makes the `baml.trace.server` setting
  // work: vscode-languageclient looks the trace level up under the client
  // id, and the previous per-root ids (`baml:/path`) never matched.
  const created = new LanguageClient(
    'baml',
    'BAML Language Server',
    serverOptions,
    clientOptions,
  );

  created.onDidChangeState((e) => {
    switch (e.newState) {
      case State.Starting:
        updateStatusBar('starting');
        break;
      case State.Running:
        stdlibConnection?.dispose();
        stdlibConnection = stdlibDocuments.connect((uri, token) =>
          created.sendRequest<StdlibSourceResult>(
            STDLIB_SOURCE_METHOD,
            { uri },
            token,
          ),
        );
        clientStartFailed = false;
        updateStatusBar('running');
        validateServerCompatibility(created);
        break;
      case State.Stopped:
        stdlibConnection?.dispose();
        stdlibConnection = undefined;
        knownProjects = [];
        updateStatusBar(clientStartFailed ? 'error' : 'stopped');
        break;
    }
  });

  created.onNotification(
    'baml/openPlayground',
    async (params: {
      port: number;
      projectPath: string;
      functionName?: string;
      testName?: string;
      testsetName?: string;
    }) => {
      await WebviewPanel.render(context.extensionUri, params.port, {
        project: params.projectPath,
        ...(params.functionName !== undefined
          ? { functionName: params.functionName }
          : {}),
        ...(params.testName !== undefined ? { testName: params.testName } : {}),
        ...(params.testsetName !== undefined
          ? { testsetName: params.testsetName }
          : {}),
      });
    },
  );

  created.onNotification(
    'baml/listProjects',
    (params: { projects: (ProjectEntry | string)[] }) => {
      // A server older than this extension lists bare paths. That skew is the
      // designed arrangement, not an edge case: the wrapper exists so a
      // project can pin an older toolchain than the editor is running.
      knownProjects = (params.projects ?? []).map((project) =>
        typeof project === 'string' ? { path: project } : project,
      );
      refreshTooltip();
    },
  );

  return created;
}

async function startClient(): Promise<void> {
  if (!client || client.state !== State.Stopped) {
    return;
  }
  const cwd = serverWorkingDirectory();
  client.outputChannel.appendLine(
    `Starting \`${wrapper.path} lsp\` (${wrapper.source})${cwd ? ` in ${cwd}` : ''}`,
  );
  try {
    await client.start();
    clientStartFailed = false;
  } catch (error) {
    clientStartFailed = true;
    updateStatusBar('error');
    console.error('Failed to start the BAML language server', error);
  }
}

/**
 * Stop the running server and start a fresh client: the wrapper path and
 * working directory are re-resolved, so a changed `baml.cliPath` or a
 * reordered workspace takes effect. `LanguageClient.restart()` would reuse
 * the options it was created with.
 *
 * Restarts queue behind one another. Two at once would each stop the client
 * they saw and then each create a replacement, and the one that finished
 * first would be left running with nothing referencing it: a live server that
 * never stops, not even on deactivate, still handling notifications into
 * shared state.
 */
function restartClient(context: vscode.ExtensionContext): Promise<void> {
  const queued = (restarting ?? Promise.resolve())
    // A failed restart must not poison the ones behind it.
    .catch(() => undefined)
    .then(async () => {
      const current = client;
      client = undefined;
      if (current && current.state !== State.Stopped) {
        await current.stop();
      }
      client = createClient(context);
      await startClient();
    });
  restarting = queued;
  return queued.finally(() => {
    if (restarting === queued) {
      restarting = undefined;
    }
  });
}

function validateServerCompatibility(client: LanguageClient) {
  const metadata = client.initializeResult?.capabilities?.experimental?.baml as
    | BamlServerMetadata
    | undefined;
  if (!metadata?.lspProtocol || !metadata.minSupportedClientLspProtocol) {
    return;
  }
  if (
    !isProtocolCompatible(
      metadata.lspProtocol,
      metadata.minSupportedClientLspProtocol,
      {
        max: BAML_LSP_PROTOCOL_MAX,
        min: BAML_LSP_PROTOCOL_MIN,
      },
    )
  ) {
    vscode.window.showWarningMessage(
      'BAML language server protocol is incompatible with this extension. Update the BAML extension or the active BAML toolchain.',
    );
  }
}

export async function activate(context: vscode.ExtensionContext) {
  stdlibDocuments = new StdlibDocuments(vscode);
  context.subscriptions.push(stdlibDocuments);
  playgroundDir = getPlaygroundDir(context);

  statusBarItem = vscode.window.createStatusBarItem(
    vscode.StatusBarAlignment.Left,
    0,
  );
  statusBarItem.text = '$(loading~spin) 🐑 BAML';
  statusBarItem.tooltip = buildStatusTooltip('starting');
  statusBarItem.show();
  context.subscriptions.push(statusBarItem);

  client = createClient(context);

  // ── Commands ────────────────────────────────────────────────────────

  context.subscriptions.push(
    vscode.commands.registerCommand('baml.openLogs', () => {
      client?.outputChannel.show();
    }),
  );

  context.subscriptions.push(
    vscode.commands.registerCommand('baml.restartLanguageServer', async () => {
      await restartClient(context);
      if (client?.state === State.Running) {
        vscode.window.showInformationMessage('BAML Language Server restarted.');
      }
    }),
  );

  // A changed wrapper setting restarts the server on the new path; an
  // environment override (`BAML_CLI_PATH`) makes the setting moot.
  context.subscriptions.push(
    vscode.workspace.onDidChangeConfiguration(async (event) => {
      if (!event.affectsConfiguration('baml.cliPath')) {
        return;
      }
      const next = resolveWrapper();
      if (next.path === wrapper.path && next.source === wrapper.source) {
        return;
      }
      await restartClient(context);
    }),
  );

  context.subscriptions.push(
    vscode.commands.registerCommand('baml.stopLanguageServer', async () => {
      if (client && client.state !== State.Stopped) {
        await client.stop();
        vscode.window.showInformationMessage('BAML Language Server stopped.');
      }
    }),
  );

  context.subscriptions.push(
    vscode.commands.registerCommand('baml.startLanguageServer', async () => {
      await startClient();
      if (client?.state === State.Running) {
        vscode.window.showInformationMessage('BAML Language Server started.');
      }
    }),
  );

  // "Open Playground" accepts an optional project path (passed from the
  // status bar tooltip links). Routes through the LSP so
  // NativePlaygroundSender can decide how to open it (and attach the port).
  context.subscriptions.push(
    vscode.commands.registerCommand(
      'baml.openPlayground',
      async (projectPath?: string) => {
        if (!client || client.state !== State.Running) {
          vscode.window.showWarningMessage(
            'BAML Language Server is not running.',
          );
          return;
        }
        const args: Record<string, unknown> = {};
        if (projectPath) {
          args.projectPath = projectPath;
        }
        await client.sendRequest('workspace/executeCommand', {
          arguments: [args],
          command: 'baml.openBamlPanel',
        });
      },
    ),
  );

  context.subscriptions.push(
    vscode.commands.registerCommand(
      'baml.openPlaygroundInBrowser',
      (projectPath?: string) => {
        openPlaygroundInBrowserTerminal(projectPath);
      },
    ),
  );

  // Activation fires on `onLanguage:baml`, so a BAML document exists (or
  // is about to): start immediately.
  await startClient();
}

export async function deactivate() {
  const current = client;
  client = undefined;
  if (current && current.state !== State.Stopped) {
    await current.stop();
  }
}

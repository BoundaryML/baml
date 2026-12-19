# `@b/pkg-playground`

Shared React UI components, runtime transport abstractions, execution state management, and `bridge_wasm` build/publishing utilities for the BAML Playground.

## Consumers

This package is shared across the `typescript2/` workspace:

- **`app-vscode-webview`** — playground webview embedded in the VS Code extension (`app-vscode-ext`)
- **`app-promptfiddle`** — standalone PromptFiddle web playground
- **`app-website`** — embedded playground on the BAML website
- **`pkg-editor`** — shared Monaco editor and execution panel integration

## Package Architecture

- **Entry point & styles:** Public exports live in `src/index.ts`; shared playground styles live in `src/styles/playground.css`.
- **UI & visualization (`src/`):**
  - `ExecutionPanel` (`src/ExecutionPanel.tsx`), `FunctionSidebar` (`src/FunctionSidebar.tsx`), `ArgsForm` (`src/ArgsForm.tsx`), and `RunOutputTerminal` (`src/RunOutputTerminal.tsx`, powered by `@xterm/xterm`)
  - `GraphView` (`src/graph/GraphView.tsx`) — control-flow graph visualization using `@xyflow/react` and `elkjs`
  - `TelemetryView` (`src/telemetry/TelemetryView.tsx`) — execution telemetry inspection
  - `ResultDisplay` (`src/ResultDisplay.tsx`) & `ValueRenderer` (`src/ValueRenderer.tsx`) — extensible result rendering with built-in renderers (`src/renderers/registerBuiltins.ts`) for `baml.http.Request`, `baml.sys.ShellOutput`, `$media`, `$prompt_ast`, and `testing.TestReport`
- **Runtime transport (`src/runtime-port.ts`, `src/ports/`):**
  - `RuntimePort` — common message interface between the playground UI and a BAML runtime backend (typed via `src/worker-protocol.ts` and `@b/pkg-proto`)
  - `WorkerRuntimePort` — communicates with an in-browser Web Worker running `bridge_wasm`
  - `WebSocketRuntimePort` — communicates with a WebSocket playground server with protocol handshake and reconnect handling
- **State & session stores (`src/`):** `createExecutionStore` / `applyRunPatch`, `createRunStoreClient`, `createSessionStore` / `defaultSessionStore`, `createValueBodyCache`, `awaitRunCompletion`, plus proxy/gateway environment helpers (`configureProxyEnvVar`, `initPlaygroundEnv`, `setGatewayEnabled`).
- **WASM panic handling (`src/wasm-panic/`):** `installWasmPanicHook`, `onWasmPanic`, `WasmPanicRegistry`, and `handleWasmError` for capturing and surfacing Rust/WASM panics.

## WASM Runtime (`wasm/` & `@boundaryml/bridge-wasm`)

`typescript2/pkg-playground/wasm/` is the gitignored output directory for `baml_language/crates/bridge_wasm` (linked by downstream apps as `@b/bridge_wasm`).

```bash
# Preferred: run from typescript2/ (passes --scope b for @b/bridge_wasm)
pnpm build:wasm

# Or run the package script directly (from typescript2/)
pnpm --filter @b/pkg-playground build:wasm
```

To stage a prebuilt `@boundaryml/bridge-wasm` npm package (used by web deploys such as `app-website/scripts/restore-bridge-wasm-from-npm.sh` to avoid requiring a Rust toolchain):

```bash
# Stages wasm-publish/ and updates pkg-playground/wasm.version
pnpm --filter @b/pkg-playground prep:wasm-publish [version]
```

## Development & Testing

Run from `typescript2/`:

```bash
# Build TypeScript declarations and output
pnpm --filter @b/pkg-playground build

# Watch mode
pnpm --filter @b/pkg-playground dev

# Type-check without emitting
pnpm --filter @b/pkg-playground typecheck

# Run Vitest unit tests
pnpm --filter @b/pkg-playground test
```

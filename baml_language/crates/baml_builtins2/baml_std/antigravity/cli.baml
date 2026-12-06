/// A harness client: the authenticated Antigravity CLI (`agy`) as an
/// `ai.Client`. Each turn runs a local process with a strict `--json-schema`
/// file contract; prompts travel on stdin as `--input-format stream-json` with
/// `--disable-slash-commands` always enabled so prompt text is never expanded
/// as a slash command; BAML tools ride the `outcome` envelope.
///
/// Note: `agy` currently has no `--no-session-persistence` flag, so each
/// invocation records a conversation (including prompt and tool results) in
/// `agy`'s local store (`agy conversations clean`).
class AntigravityClient {
    executable: string,
    /// Null leaves the model to Antigravity's own configuration.
    model: string?,
    cwd: string?,
    timeout_ms: int,
    /// Passes `--sandbox` to restrict terminal commands where OS containment
    /// is available; built-in file tools can still edit the workspace while
    /// `sandbox = true`. A bool rather than `codex`'s enum because `agy` only
    /// exposes an on/off flag.
    sandbox: bool,
    /// Execution mode for `agy`'s own tools (`"accept-edits"` or `"auto"`).
    /// Null leaves mode to `agy`'s default (`request-review`) or local
    /// configuration; `"plan"` is intentionally omitted because headless
    /// `stream-json` turns expect a final answer, and `agy` has no
    /// `--tools ""` flag to disable its built-in tools.
    mode: ("accept-edits" | "auto")?,
    effort: ("low" | "medium" | "high" | "xhigh" | "max")?,
    /// Extra directories added to the harness workspace (`--add-dir`).
    add_dirs: string[],
    /// Ephemeral `--settings` JSON overrides for this run only (never saved).
    /// When non-empty, the JSON travels in a private temporary file rather than
    /// on argv so other local processes cannot read it. `agy` has no
    /// per-invocation `--mcp-config` flag; BAML's own `ai.mcp` tools work
    /// through the `outcome` envelope.
    settings: map<string, json>,
    /// The transport is a local process, so there is no HTTP exchange to
    /// record. What this controls instead is content in the event log: true
    /// logs previews of completed (`DONE`) step text deltas, failed result
    /// errors, and non-JSON stdout lines; false logs only each event's kind
    /// and status.
    capture_wire: bool,

    /// Creates a client. Construction reads no environment variable;
    /// credentials and the default model resolve when the CLI runs.
    function new(
        model: string? = null,
        executable: string = "agy",
        cwd: string? = null,
        timeout_ms: int = 240000,
        sandbox: bool = true,
        mode: ("accept-edits" | "auto")? = null,
        effort: ("low" | "medium" | "high" | "xhigh" | "max")? = null,
        add_dirs: string[]? = null,
        settings: map<string, json>? = null,
        capture_wire: bool = true,
    ) -> AntigravityClient {
        let overrides: map<string, json> = {};
        AntigravityClient {
            executable: executable,
            model: model,
            cwd: cwd,
            timeout_ms: timeout_ms,
            sandbox: sandbox,
            mode: mode,
            effort: effort,
            add_dirs: add_dirs ?? [],
            settings: settings ?? overrides,
            capture_wire: capture_wire,
        }
    }

    implements ai.Client {
        /// The configured model, or `""` when Antigravity's configuration picks it.
        function requested_model(self) -> string {
            self.model ?? ""
        }

        function provider(self) -> string {
            "antigravity"
        }

        /// Antigravity is a process-backed client rather than an HTTP client;
        /// there is no wire Request to preview.
        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            throw ai.errors.PreviewUnsupported {
                provider: "antigravity",
                detail: "antigravity has no HTTP request representation",
            };
        }

        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            root.internal.invoke(self, input) catch_all (e) {
                _ => throw ai.errors.normalize_invoke(e),
            }
        }
    }
}

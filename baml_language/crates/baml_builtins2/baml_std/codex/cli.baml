/// A harness client: the authenticated Codex CLI (`codex exec`) as an
/// `ai.Client`. The transport is a local process, not HTTP; the output contract
/// travels natively via --output-schema, held to OpenAI's strict structured
/// output rules; BAML tools ride the `outcome` envelope.
class CodexClient {
    executable: string,
    // null leaves the model to Codex's own configuration.
    model: string?,
    cwd: string?,
    timeout_ms: int,
    // Codex's OWN shell and file tools cannot be turned off, only sandboxed;
    // BAML tools use the envelope.
    sandbox: "read-only" | "workspace-write" | "danger-full-access",
    // MCP servers attached to the harness, name -> config (the value shape of
    // a config.toml [mcp_servers.<name>] table, as JSON). The map is read
    // fresh on every invoke, so an entry added between turns attaches on the
    // next turn. Attaching any server ignores the user's config.toml, so the
    // run sees only these servers. Their tools run without asking unless a
    // config sets its own default_tools_approval_mode.
    mcp_servers: map<string, json>,
    // Accepted for surface consistency with the HTTP-backed clients, but INERT
    // here: the transport is a local process, there is no HTTP request or
    // response to record, and this client never fabricates wire records.
    capture_wire: bool,

    /// Creates a client. Construction reads no environment variable, so
    /// declaring one is always safe; credentials resolve when the CLI runs.
    function new(
        model: string? = null,
        executable: string = "codex",
        cwd: string? = null,
        timeout_ms: int = 240000,
        sandbox: "read-only" | "workspace-write" | "danger-full-access" = "read-only",
        mcp_servers: map<string, json>? = null,
        capture_wire: bool = true,
    ) -> CodexClient {
        let servers: map<string, json> = {};
        CodexClient {
            executable: executable,
            model: model,
            cwd: cwd,
            timeout_ms: timeout_ms,
            sandbox: sandbox,
            mcp_servers: mcp_servers ?? servers,
            capture_wire: capture_wire,
        }
    }

    implements ai.Client {
        /// The configured model, or `""` when Codex's configuration picks it.
        function requested_model(self) -> string {
            self.model ?? ""
        }

        function provider(self) -> string {
            "codex"
        }

        /// Codex is a process-backed client rather than an HTTP client; there
        /// is no wire Request to preview. Keep this explicit so adding render
        /// to ai.Client cannot accidentally invoke the CLI.
        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            throw ai.errors.PreviewUnsupported {
                provider: "codex",
                detail: "codex has no HTTP request representation",
            };
        }

        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            root.internal.invoke(self, input) catch_all (e) {
                _ => throw ai.errors.normalize_invoke(e),
            }
        }
    }
}

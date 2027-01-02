/// A harness client: the authenticated Claude Code CLI as an `ai.Client`.
/// The transport is a local process, not HTTP; the output contract travels
/// natively via --json-schema; BAML tools ride the `outcome` envelope.
class ClaudeCodeClient {
    executable: string,
    model: string,
    cwd: string?,
    timeout_ms: int,
    permission_mode: string,
    harness_tools: string[], // Claude Code's OWN tools; BAML tools use the envelope
    // MCP servers attached to the harness, name -> config (the value shape of
    // an .mcp.json "mcpServers" entry). The map is read fresh on every
    // invoke, so an entry added between turns attaches on the next turn. The
    // run sees only these servers, never the user's or project's own.
    mcp_servers: map<string, json>,
    // The transport is a local process, so there is no HTTP exchange to
    // record. What this controls instead is content in the event log: true
    // logs previews of the model's text and thinking as they stream, false
    // logs only each event's kind.
    capture_wire: bool,

    /// Creates a client. Construction reads no environment variable, so
    /// declaring one is always safe; credentials and endpoints resolve when a
    /// request is built.
    function new(
        model: string = "haiku",
        executable: string = "claude",
        cwd: string? = null,
        timeout_ms: int = 240000,
        permission_mode: string = "default",
        own harness_tools: string[] = [],
        own mcp_servers: map<string, json>? = null,
        capture_wire: bool = true,
    ) -> ClaudeCodeClient {
        own servers: map<string, json> = {};
        ClaudeCodeClient {
            executable: executable,
            model: model,
            cwd: cwd,
            timeout_ms: timeout_ms,
            permission_mode: permission_mode,
            harness_tools: own harness_tools,
            mcp_servers: mcp_servers ?? servers,
            capture_wire: capture_wire,
        }
    }

    implements ai.Client {
        function requested_model(self) -> string {
            self.model
        }

        function provider(self) -> string {
            "claude-code"
        }

        /// Claude Code is a process-backed client rather than an HTTP client;
        /// there is no wire Request to preview. Keep this explicit so adding
        /// render to ai.Client cannot accidentally invoke the CLI.
        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            throw ai.errors.PreviewUnsupported {
                provider: "claude-code",
                detail: "claude-code has no HTTP request representation",
            };
        }

        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            root.internal.invoke(self, input) catch_all (e) {
                _ => throw ai.errors.normalize_invoke(own e),
            }
        }
    }
}

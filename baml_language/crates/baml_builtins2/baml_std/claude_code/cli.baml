class ClaudeCodeClient {
    executable: string,
    model: string,
    cwd: string?,
    timeout_ms: int,
    permission_mode: string,
    harness_tools: string[],
    mcp_servers: map<string, json>,
    capture_wire: bool,

    function new(
        model: string = "haiku",
        executable: string = "claude",
        cwd: string? = null,
        timeout_ms: int = 240000,
        permission_mode: string = "default",
        harness_tools: string[] = [],
        mcp_servers: map<string, json>? = null,
        capture_wire: bool = true,
    ) -> ClaudeCodeClient {
        let servers: map<string, json> = {};
        ClaudeCodeClient {
            executable: executable,
            model: model,
            cwd: cwd,
            timeout_ms: timeout_ms,
            permission_mode: permission_mode,
            harness_tools: harness_tools,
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

        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            throw ai.errors.PreviewUnsupported {
                provider: "claude-code",
                detail: "claude-code has no HTTP request representation",
            };
        }

        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            root.internal.invoke(self, input) catch_all (e) {
                _ => throw ai.errors.normalize_invoke(e),
            }
        }
    }
}

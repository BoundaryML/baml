class CodexClient {
    executable: string,
    model: string?,
    cwd: string?,
    timeout_ms: int,
    sandbox: "read-only" | "workspace-write" | "danger-full-access",
    mcp_servers: map<string, json>,
    user_config: bool,
    capture_wire: bool,

    function new(
        model: string? = null,
        executable: string = "codex",
        cwd: string? = null,
        timeout_ms: int = 240000,
        sandbox: "read-only" | "workspace-write" | "danger-full-access" = "read-only",
        mcp_servers: map<string, json>? = null,
        user_config: bool = false,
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
            user_config: user_config,
            capture_wire: capture_wire,
        }
    }

    implements ai.Client {
        function requested_model(self) -> string {
            self.model ?? ""
        }

        function provider(self) -> string {
            "codex"
        }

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

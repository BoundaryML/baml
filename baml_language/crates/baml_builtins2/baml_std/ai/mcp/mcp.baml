// mcp — MCP servers as ordinary BAML tools. A library over public
// primitives (baml.sys.subprocess, root.raw_tool), not part of
// ai: the core namespace carries no protocol knowledge.
//
// One Connection is one server child process speaking JSON-RPC 2.0 over
// stdio, one message per line. tools() projects the server's catalog into
// root.Tool values whose handlers proxy tools/call, so MCP calls are
// executed by the runner, journaled as ToolRequested/ToolCompleted, and
// visible to on_event — with any client.
// Mirrors _planv2/pages/03_how_to/06_use_mcp_tools_with_any_client.md.

/// One JSON-RPC message as one line. Pure; tested with literal values.
function rpc_line(id: int?, method: string, params: map<string, unknown>?) -> string {
    let m: map<string, unknown> = { "jsonrpc": "2.0", "method": method };
    if let i: int = id {
        let _ = m.set("id", i);
    }
    if let p: map<string, unknown> = params {
        let _ = m.set("params", p.clone());
    }
    baml.json.stringify(m)
}

class _ConnectionState {
    out: baml.sys.ReadPipeLines,
    next_id: int,
    closed: bool,
}

class Connection {
    server_name: string,
    p: baml.sys.Subprocess,
    timeout_ms: int,
    _state: baml.sync.Mutex<_ConnectionState>,

    /// Spawn the server and perform the initialize handshake. The connection
    /// is live until close(); the caller owns the lifetime.
    function connect(
        name: string,
        command: string,
        args: string[],
        timeout_ms: int = 30000,
    ) -> Connection {
        let p = baml.sys.subprocess(
            command,
            args = args,
            stdin = "pipe",
            stdout = "pipe",
            cwd = null,
            input = null,
        ) catch_all (e) {
            _ => {
                throw root.errors.NetworkFailure {
                    status_code: null,
                    provider: `mcp/${name}`,
                    detail: `the MCP server could not start: ${e.to_string()}`,
                    raw_body: null,
                };
            },
        };
        let out = (p.stdout ?? baml.sys.panic("stdout is not piped")).lines();
        let conn = Connection {
            server_name: name,
            p: p,
            timeout_ms: timeout_ms,
            _state: baml.sync.Mutex.new(_ConnectionState {
                out: out,
                next_id: 1,
                closed: false,
            }),
        };
        let cleanup_conn = conn.clone();
        let connected = false;
        defer {
            if (!connected) {
                cleanup_conn.close();
            }
        }
        let init: map<string, unknown> = {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "baml-mcp", "version": "0.1" },
        };
        let _ = conn._request("initialize", init);
        conn._send(rpc_line(null, "notifications/initialized", null));
        connected = true;
        conn
    }

    function _send(self, line: string) -> void {
        // Template literals trim trailing whitespace, so `${line}\n` would
        // lose the newline the protocol frames on; the newline is a quoted
        // string, appended before the single write.
        let framed = [line, "\n"].join("");
        let _ = (self.p.stdin ?? baml.sys.panic("stdin is not piped")).write(framed) catch_all (e) {
            _ => {
                throw root.errors.NetworkFailure {
                    status_code: null,
                    provider: `mcp/${self.server_name}`,
                    detail: `writing to the MCP server failed: ${e.to_string()}`,
                    raw_body: null,
                };
            },
        };
    }

    /// (internal) One request/response round-trip. Server notifications and unrelated
    /// ids are skipped; a JSON-RPC error object throws.
    function _request(self, method: string, params: map<string, unknown>) -> json {
        let id = self._state.with((mut st: _ConnectionState) -> int throws never {
            let current = st.next_id;
            st.next_id += 1;
            current
        });
        self._send(rpc_line(id, method, params));
        baml.future.with_timeout(
            baml.time.Duration.from_milliseconds(self.timeout_ms),
            () -> {
                while (true) {
                    let next = self._state.with(
                        (mut st: _ConnectionState) -> string | baml.iter.Done throws root.errors.NetworkFailure {
                            st.out.next() catch_all (e) {
                                _ => {
                                    throw root.errors.NetworkFailure {
                                        status_code: null,
                                        provider: `mcp/${self.server_name}`,
                                        detail: `reading from the MCP server failed: ${e.to_string()}`,
                                        raw_body: null,
                                    };
                                },
                            }
                        },
                    );
                    match (next) {
                        let line: string => {
                            let trimmed = line.trim();
                            if (trimmed.length() > 0) {
                                // stdout is protocol-only per the spec; tolerate stray lines
                                let msg = baml.json.parse(trimmed) catch_all (e) {
                                    _ => null,
                                };
                                if (baml.json.path_or<int>(msg, ".id", -1) == id) {
                                    let err = baml.json.path_or<json>(msg, ".error", null);
                                    if (err != null) {
                                        throw root.errors.InvalidRequest {
                                            provider: `mcp/${self.server_name}`,
                                            status_code: baml.json
                                                .path_or<int?>(err, ".code", null),
                                            detail: baml.json
                                                .path_or<string>(err, ".message", "MCP error"),
                                            raw_body: baml.json.stringify(err),
                                        };
                                    }
                                    return baml.json.path_or<json>(msg, ".result", null);
                                }
                            }
                        },
                        _ => {
                            throw root.errors.NetworkFailure {
                                status_code: null,
                                provider: `mcp/${self.server_name}`,
                                detail: `the MCP server stream ended before answering ${method}`,
                                raw_body: null,
                            };
                        },
                    };
                }
            },
        ) catch (e) {
            baml.errors.Timeout => {
                throw root.errors.NetworkFailure {
                    status_code: null,
                    provider: `mcp/${self.server_name}`,
                    detail: `reading from the MCP server timed out after ${self.timeout_ms}ms`,
                    raw_body: null,
                };
            },
        }
    }

    /// The server's catalog as ordinary tools. Each tool's inputSchema is
    /// already JSON Schema, so it carries into Tool.input_schema unchanged;
    /// the handler proxies tools/call over this connection.
    function tools(self) -> root.tools.Tool[] {
        let result = self._request("tools/list", {});
        let out: root.tools.Tool[] = [];
        for (let t in baml.json.path_or<json[]>(result, ".tools", [])) {
            let tool_name = baml.json.path_or<string>(t, ".name", "");
            let schema = baml.json.to<map<string, unknown>>(
                baml.json.path_or<json>(t, ".inputSchema", {}),
            ) catch_all (e) {
                _ => {
                    let empty: map<string, unknown> = {};
                    empty
                },
            };
            out.push(root.tools.raw_tool(
                tool_name,
                baml.json.path_or<string>(t, ".description", ""),
                schema,
                root.internal._proxy(self, tool_name),
            ));
        }
        out
    }

    /// One tools/call. Text content items join as the tool's result; an
    /// isError result throws, which the runner journals as ToolFailed.
    function call_tool(self, name: string, args: map<string, unknown>) -> string {
        let params: map<string, unknown> = { "name": name, "arguments": args.clone() };
        let result = self._request("tools/call", params);
        let texts: string[] = [];
        for (let item in baml.json.path_or<json[]>(result, ".content", [])) {
            if (baml.json.path_or<string>(item, ".type", "") == "text") {
                texts.push(baml.json.path_or<string>(item, ".text", ""));
            }
        }
        let joined = texts.join("\n");
        if (baml.json.path_or<bool>(result, ".isError", false)) {
            throw baml.errors.InvalidArgument {
                message: `mcp tool ${name} failed: ${joined}`,
            };
        }
        joined
    }

    /// Terminate the server and release its independently owned pipes, even after a kill error.
    function close(self) -> void {
        let already_closed = self._state.with((mut st: _ConnectionState) -> bool throws never {
            if (st.closed) {
                true
            } else {
                st.closed = true;
                false
            }
        });
        if (already_closed) {
            return;
        }
        defer {
            self.p.close();
        }
        defer {
            if let stdout: baml.sys.ReadPipe = self.p.stdout {
                stdout.close();
            }
        }
        defer {
            if let stdin: baml.sys.WritePipe = self.p.stdin {
                stdin.close();
            }
        }
        self.p.kill();
    }
}

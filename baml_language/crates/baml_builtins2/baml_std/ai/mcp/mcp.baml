/// One JSON-RPC message as one line. Pure; tested with literal values.
function rpc_line(id: int?, method: string, params: map<string, unknown>?) -> string {
    own m: map<string, unknown> = { "jsonrpc": "2.0", "method": method };
    if own i: int = id {
        own _ = m.set("id", i);
    }
    if borrow p: map<string, unknown> = params {
        return baml.json.stringify({ ...m, "params": p });
    }
    baml.json.stringify(m)
}

class _ConnectionState {
    p: baml.sys.Subprocess,
    mut out: baml.sys.ReadPipeLines,
    mut next_id: int,
    mut closed: bool,
}

class Connection {
    server_name: string,
    timeout_ms: int,
    _state: baml.sync.Mutex<_ConnectionState>,

    implements baml.Clone {
        function clone(self) -> Self throws never {
            Connection {
                server_name: self.server_name,
                timeout_ms: self.timeout_ms,
                _state: self._state.clone(),
            }
        }
    }

    /// Spawn the server and perform the initialize handshake. The connection
    /// is live until close(); the caller owns the lifetime.
    function connect(
        name: string,
        command: string,
        args: string[],
        timeout_ms: int = 30000,
    ) -> Connection {
        own p = baml.sys.subprocess(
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
        own out = (p.stdout ?? baml.sys.panic("stdout is not piped")).lines();
        own state = baml.sync.Mutex.new(_ConnectionState {
            p: own p,
            out: own out,
            next_id: 1,
            closed: false,
        });
        own conn = Connection {
            server_name: name,
            timeout_ms: timeout_ms,
            _state: own state,
        };
        own guard = conn.clone();
        own connected = false;
        defer {
            if (!connected) {
                guard.close();
            }
        }
        own init: map<string, unknown> = {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "baml-mcp", "version": "0.1" },
        };
        own _ = conn._request("initialize", init);
        conn._send(rpc_line(null, "notifications/initialized", null));
        connected = true;
        conn
    }

    function _send_on(self, state: _ConnectionState, line: string) -> void {
        // Template literals trim trailing whitespace, so `${line}\n` would
        // lose the newline the protocol frames on; the newline is a quoted
        // string, appended before the single write.
        own framed = [line, "\n"].join("");
        own _ = (state.p.stdin ?? baml.sys.panic("stdin is not piped")).write(framed) catch_all (e) {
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

    function _send(self, line: string) -> void {
        self._state.with((mut state) -> {
            self._send_on(state, line);
        });
    }

    function _request(self, method: string, params: map<string, unknown>) -> json {
        own id = self._state.with((mut state) -> {
            own next_id = state.next_id;
            state.next_id += 1;
            self._send_on(state, rpc_line(next_id, method, params));
            next_id
        });
        baml.future.with_timeout(
            baml.time.Duration.from_milliseconds(self.timeout_ms),
            () -> {
                self._state.with((mut state) -> {
                    while (true) {
                        own next = state.out.next() catch_all (e) {
                            _ => {
                                throw root.errors.NetworkFailure {
                                    status_code: null,
                                    provider: `mcp/${self.server_name}`,
                                    detail: `reading from the MCP server failed: ${e.to_string()}`,
                                    raw_body: null,
                                };
                            },
                        };
                        match (next) {
                            borrow line: string => {
                                own trimmed = line.trim();
                                if (trimmed.length() > 0) {
                                    // stdout is protocol-only per the spec; tolerate stray lines
                                    own msg = baml.json.parse(trimmed) catch_all (e) {
                                        _ => null,
                                    };
                                    if (baml.json.path_or<int>(msg, ".id", -1) == id) {
                                        own err = baml.json.path_or<json>(msg, ".error", null);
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
                })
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
        own result = self._request("tools/list", {});
        own out: root.tools.Tool[] = [];
        for (borrow t in baml.json.path_or<json[]>(result, ".tools", [])) {
            own tool_name = baml.json.path_or<string>(t, ".name", "");
            own schema = baml.json.to<map<string, unknown>>(
                baml.json.path_or<json>(t, ".inputSchema", {}),
            ) catch_all (e) {
                _ => {
                    own empty: map<string, unknown> = {};
                    empty
                },
            };
            out.push(root.tools.raw_tool(
                tool_name,
                baml.json.path_or<string>(t, ".description", ""),
                own schema,
                root.internal._proxy(self.clone(), tool_name),
            ));
        }
        out
    }

    /// One tools/call. Text content items join as the tool's result; an
    /// isError result throws, which the runner journals as ToolFailed.
    function call_tool(self, name: string, args: map<string, unknown>) -> string {
        own result = self._request("tools/call", { "name": name, "arguments": args });
        own texts: string[] = [];
        for (borrow item in baml.json.path_or<json[]>(result, ".content", [])) {
            if (baml.json.path_or<string>(item, ".type", "") == "text") {
                texts.push(baml.json.path_or<string>(item, ".text", ""));
            }
        }
        own joined = texts.join("\n");
        if (baml.json.path_or<bool>(result, ".isError", false)) {
            throw baml.errors.InvalidArgument {
                message: `mcp tool ${name} failed: ${joined}`,
            };
        }
        joined
    }

    /// Terminate the server and release its independently owned pipes, even after a kill error.
    function close(self) -> void {
        self._state.with((mut state) -> {
            if (state.closed) {
                return;
            }
            state.closed = true;
            defer {
                state.p.close();
            }
            defer {
                if borrow stdout: baml.sys.ReadPipe = state.p.stdout {
                    stdout.close();
                }
            }
            defer {
                if borrow stdin: baml.sys.WritePipe = state.p.stdin {
                    stdin.close();
                }
            }
            state.p.kill();
        });
    }
}

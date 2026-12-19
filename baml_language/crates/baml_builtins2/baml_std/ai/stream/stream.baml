interface StreamingClient requires root.Client {
    function invoke_stream(self, input: root.ModelTurnInput) -> TurnStream
        throws root.errors.InvokeError;
}

class SseEvent {
    event: string?,
    data: string?,
    id: string?,
}

function decode_sse_batch(batch: string) -> SseEvent[] {
    baml.json.decode<SseEvent[]>(batch)
}

class TextDelta {
    text: string,
}

class TurnMeta {
    stop_reason: root.content.StopReason?,
    usage: root.events.Usage?,
    resolved_model: string?,
}

class TurnDone {}

class ContentSeen {}

type Event = TextDelta | ContentSeen | TurnMeta | TurnDone;

class Done {}

type EventSource = () -> Event[] | Done throws root.errors.InvokeError;

class TurnStream {
    _event_source: EventSource?,
    _sse: baml.http.SseStream?,
    _decode: ((string) -> Event[] throws root.errors.InvokeError)?,
    _chunks: string[],
    _cursor: int,
    _pending: Event[],
    _pcursor: int,
    _text: string,
    _stop_reason: root.content.StopReason?,
    _usage: root.events.Usage?,
    _done: bool,
    _require_terminal: string?,
    _saw_terminal: bool,
    _wire_call: root.events.ModelCall?,
    _requested_model: string?,
    _resolved_model: string?,
    _child_turns: root.ModelTurn[],
    _settled: root.ModelTurn?,
    _call_started: baml.time.Instant?,
    _ttft_from: baml.time.Instant?,
    _first_token_timeout: baml.time.Duration?,
    _stream_token_timeout: baml.time.Duration?,
    _content_deltas: int,
    _token_waited: baml.time.Duration,
    _capture_sse: bool,

    function from_sse(
        sse: baml.http.SseStream,
        decode: (string) -> Event[] throws root.errors.InvokeError,
        require_terminal: string? = null,
        timeout_options: root.LlmTimeoutOptions? = null,
        dispatched: baml.time.Instant? = null,
    ) -> TurnStream {
        let first_token_timeout = _token_limit(timeout_options?.first_token_timeout);
        let waited = match (dispatched) {
            let at: baml.time.Instant => at.elapsed(),
            null => baml.time.Duration.from_nanoseconds(0),
        };
        if let limit: baml.time.Duration = first_token_timeout {
            if (waited.to_nanoseconds() >= limit.to_nanoseconds()) {
                sse.close();
                throw _token_timeout_error(limit, "first_token_timeout");
            }
        }
        TurnStream {
            _event_source: null,
            _sse: sse,
            _decode: decode,
            _chunks: [],
            _cursor: 0,
            _pending: [],
            _pcursor: 0,
            _text: "",
            _stop_reason: null,
            _usage: null,
            _done: false,
            _require_terminal: require_terminal,
            _saw_terminal: false,
            _wire_call: null,
            _requested_model: null,
            _resolved_model: null,
            _child_turns: [],
            _settled: null,
            _call_started: null,
            _ttft_from: null,
            _first_token_timeout: first_token_timeout,
            _stream_token_timeout: _token_limit(timeout_options?.stream_token_timeout),
            _content_deltas: 0,
            _token_waited: waited,
            _capture_sse: false,
        }
    }

    function from_chunks(chunks: string[]) -> TurnStream {
        TurnStream {
            _event_source: null,
            _sse: null,
            _decode: null,
            _chunks: chunks,
            _cursor: 0,
            _pending: [],
            _pcursor: 0,
            _text: "",
            _stop_reason: null,
            _usage: null,
            _done: false,
            _require_terminal: null,
            _saw_terminal: false,
            _wire_call: null,
            _requested_model: null,
            _resolved_model: null,
            _child_turns: [],
            _settled: null,
            _call_started: null,
            _ttft_from: null,
            _first_token_timeout: null,
            _stream_token_timeout: null,
            _content_deltas: 0,
            _token_waited: baml.time.Duration.from_nanoseconds(0),
            _capture_sse: false,
        }
    }

    function from_event_source(
        next_event: EventSource,
        call: root.events.ModelCall? = null,
    ) -> TurnStream {
        TurnStream {
            _event_source: next_event,
            _sse: null,
            _decode: null,
            _chunks: [],
            _cursor: 0,
            _pending: [],
            _pcursor: 0,
            _text: "",
            _stop_reason: null,
            _usage: null,
            _done: false,
            _require_terminal: null,
            _saw_terminal: false,
            _wire_call: call,
            _requested_model: null,
            _resolved_model: null,
            _child_turns: [],
            _settled: null,
            _call_started: null,
            _ttft_from: null,
            _first_token_timeout: null,
            _stream_token_timeout: null,
            _content_deltas: 0,
            _token_waited: baml.time.Duration.from_nanoseconds(0),
            _capture_sse: false,
        }
    }

    function _stamp_first_delta(self) -> void {
        if let call: root.events.ModelCall = self._wire_call {
            if (call.timing.ttft == null) {
                if let base: baml.time.Instant = self._ttft_from ?? self._call_started {
                    call.timing.ttft = base.elapsed();
                }
            }
        }
    }

    function _saw_content(self) -> void {
        self._content_deltas += 1;
        self._token_waited = baml.time.Duration.from_nanoseconds(0);
    }

    function _pull(self, sse: baml.http.SseStream) -> string? {
        let timeout_type = if (self._content_deltas > 0) {
            "stream_token_timeout"
        } else {
            "first_token_timeout"
        };
        let active = if (self._content_deltas > 0) {
            self._stream_token_timeout
        } else {
            self._first_token_timeout
        };
        match (active) {
            null => sse.next(),
            let limit: baml.time.Duration => {
                let remaining = limit.sub(self._token_waited);
                if (remaining.to_nanoseconds() <= 0n) {
                    self._finish();
                    throw _token_timeout_error(limit, timeout_type);
                }
                let pull_started = baml.time.Instant.now();
                let pulled = baml.future.with_timeout(remaining, () -> {
                    sse.next() catch (e) {
                        let transport: baml.errors.Timeout => transport,
                    }
                }) catch (e) {
                    baml.errors.Timeout => {
                        self._finish();
                        throw _token_timeout_error(limit, timeout_type);
                    },
                };
                self._token_waited = self._token_waited.add(pull_started.elapsed());
                match (pulled) {
                    let transport: baml.errors.Timeout => throw transport,
                    let batch: string => batch,
                    null => null,
                }
            },
        }
    }

    function _capture_batch(self, batch: string) -> void {
        if (!self._capture_sse) {
            return;
        }
        if let call: root.events.ModelCall = self._wire_call {
            let none: SseEvent[] = [];
            let decoded = decode_sse_batch(batch) catch_all (e) {
                _ => none,
            };
            let records = call.sse_responses ?? [];
            for (let e in decoded) {
                records.push(root.events.SseEventRecord {
                    event: e.event,
                    data: e.data,
                    id: e.id,
                });
            }
            call.sse_responses = records;
        }
    }

    function _finish(self) -> void {
        self._done = true;
        if let sse: baml.http.SseStream = self._sse {
            sse.close();
        }
        let _ = self._settled_turn();
    }

    function _check_terminal(self) -> void {
        if let provider: string = self._require_terminal {
            if (!self._saw_terminal) {
                let partial: string? = if (self._text == "") { null } else { self._text };
                throw root.errors.NetworkFailure {
                    status_code: null,
                    provider: provider,
                    detail: `stream ended before the provider's terminal event: the connection closed after ${self._text.length()} characters of assistant text with no end-of-turn event, so the turn is truncated`,
                    raw_body: partial,
                };
            }
        }
    }

    function next(self) -> string[] | Done {
        let ready: string[] = [];
        while (true) {
            if (self._done) {
                return Done {};
            }
            while (self._pcursor < self._pending.length()) {
                let e = self._pending.at(self._pcursor);
                self._pcursor += 1;
                match (e) {
                    let d: TextDelta => {
                        self._stamp_first_delta();
                        if (d.text != "") {
                            self._saw_content();
                        }
                        self._text = `${self._text}${d.text}`;
                        ready.push(d.text);
                        null
                    },
                    let seen: ContentSeen => {
                        self._saw_content();
                        null
                    },
                    let m: TurnMeta => {
                        if let s: root.content.StopReason = m.stop_reason {
                            self._stop_reason = s;
                        }
                        if let u: root.events.Usage = m.usage {
                            self._usage = _overlay_usage(self._usage, u);
                        }
                        if let model: string = m.resolved_model {
                            self._resolved_model = model;
                        }
                        null
                    },
                    let d: TurnDone => {
                        self._saw_terminal = true;
                        self._finish();
                        if (ready.length() > 0) {
                            return ready;
                        }
                        return Done {};
                    },
                    null => null,
                };
            }
            if (ready.length() > 0) {
                return ready;
            }
            if let source: EventSource = self._event_source {
                match (source()) {
                    let events: Event[] => {
                        if (events.length() == 0) {
                            baml.sys.panic("an EventSource returned an empty batch");
                        }
                        for (let e in events) {
                            self._pending.push(e);
                        }
                        null
                    },
                    let done: Done => {
                        self._finish();
                        return done;
                    },
                };
                continue;
            }
            match (self._sse) {
                let sse: baml.http.SseStream => {
                    match (self._pull(sse)) {
                        null => {
                            self._finish();
                            self._check_terminal();
                            return Done {};
                        },
                        let batch: string => {
                            self._capture_batch(batch);
                            if let decode: (string) -> Event[]
                                throws root.errors.InvokeError = self._decode
                            {
                                for (let e in decode(batch)) {
                                    self._pending.push(e);
                                }
                                null
                            } else {
                                null
                            };
                            null
                        },
                    };
                    null
                },
                null => {
                    match (self._chunks.at(self._cursor)) {
                        let c: string => {
                            self._stamp_first_delta();
                            self._cursor += 1;
                            self._text = `${self._text}${c}`;
                            return [c];
                        },
                        null => {
                            self._finish();
                            return Done {};
                        },
                    }
                },
            };
        }
    }

    function final_turn(self) -> root.ModelTurn {
        while (true) {
            match (self.next()) {
                let d: Done => {
                    break;
                },
                _ => null,
            };
        }
        self._check_terminal();
        self._settled_turn()
    }

    function _settled_turn(self) -> root.ModelTurn {
        match (self._settled) {
            let turn: root.ModelTurn => turn,
            null => {
                let turn = self._settle();
                self._settled = turn;
                turn
            },
        }
    }

    function _settle(self) -> root.ModelTurn {
        let turn = root.ModelTurn {
            content: [root.content.Text { text: self._text }],
            stop_reason: self._stop_reason ?? root.content.StopReason.Complete,
            calls: [],
            child_turns: self._child_turns,
        };
        if let call: root.events.ModelCall = self._wire_call {
            if (call.timing.duration == null) {
                if let started: baml.time.Instant = self._call_started {
                    call.timing.duration = started.elapsed();
                }
            }
            return root.internal.with_own_call(
                turn,
                call,
                self._usage,
                self._requested_model,
                self._resolved_model,
            );
        }
        if (self._child_turns.length() > 0) {
            let answered = self._child_turns[self._child_turns.length() - 1];
            turn.resolved_model = answered.resolved_model;
            turn.requested_model = answered.requested_model;
        }
        turn
    }
}

function _overlay_usage(base: root.events.Usage?, next: root.events.Usage) -> root.events.Usage {
    root.events.Usage {
        input_tokens: next.input_tokens ?? base?.input_tokens,
        output_tokens: next.output_tokens ?? base?.output_tokens,
        cached_input_tokens: next.cached_input_tokens ?? base?.cached_input_tokens,
        reasoning_tokens: next.reasoning_tokens ?? base?.reasoning_tokens,
        cache_write_input_tokens: next.cache_write_input_tokens ?? base?.cache_write_input_tokens,
        uncached_input_tokens: next.uncached_input_tokens ?? base?.uncached_input_tokens,
    }
}

function _token_limit(limit: baml.time.Duration?) -> baml.time.Duration? {
    match (limit) {
        null => null,
        let configured: baml.time.Duration => {
            if (configured.to_nanoseconds() > 0n) {
                configured
            } else {
                null
            }
        },
    }
}

function _token_timeout_error(
    limit: baml.time.Duration,
    timeout_type: string,
) -> baml.errors.Timeout {
    let waiting_for = if (timeout_type == "first_token_timeout") {
        "the first content from the model"
    } else {
        "more content from the model"
    };
    baml.errors.Timeout {
        message: `no ${waiting_for} within ${limit.to_milliseconds()}ms (${timeout_type})`,
        duration: limit,
        timeout_type: timeout_type,
    }
}

class _StreamValue<T> {
    value: T,
}

class _StreamError {
    error: root.errors.InvokeError | trace.SpanError | baml.panics.Panic,
}

class Stream<T> {
    _provider: string,
    _next_text: () -> string? throws root.errors.InvokeError,
    _release: () -> void throws never,
    _span: trace.Span,
    _cache: baml.sap._ParseCache<T>,
    _text: string,
    _finished: bool,
    _result: _StreamValue<T> | _StreamError | null,

    function next(self) -> T | Done {
        if (self._finished) {
            return Done {};
        }
        let caller = trace.current_context();
        self._span.run(() -> {
            _in_context(() -> { self._next() }, $trace = _context_patch(caller))
        }) catch_all_panics (e, context) {
            _ => {
                self._fail(e, context);
                throw e;
            },
        }
    }

    function _next(self) -> T | Done {
        while (true) {
            match ((self._next_text)()) {
                null => {
                    self._finished = true;
                    self._settle() catch (e) {
                        root.errors.ParseFailed => {},
                    };
                    return Done {};
                },
                let s: string => {
                    self._text = self._text + s;
                    let parsed: T | baml.sap._NoYield = self._cache
                        ._parse_partial(self._text) catch (e) {
                            let parse: baml.errors.LlmClient => {
                                throw root.errors.ParseFailed {
                                    provider: self._provider,
                                    raw_output: self._text,
                                    message: parse.message,
                                };
                            },
                        };
                    match (parsed) {
                        baml.sap._NoYield => {},
                        let p: T => {
                            return p;
                        },
                    }
                },
            }
        }
    }

    function final(self) -> T {
        if (self._result != null) {
            return self._settle();
        }
        let caller = trace.current_context();
        self._span.run(() -> {
            _in_context(
                () -> {
                    while (!self._finished) {
                        match ((self._next_text)()) {
                            null => {
                                self._finished = true;
                            },
                            let s: string => {
                                self._text = self._text + s;
                            },
                        }
                    }
                    self._settle()
                },
                $trace = _context_patch(caller),
            )
        }) catch_all_panics (e, context) {
            _ => {
                self._fail(e, context);
                throw e;
            },
        }
    }

    function _settle(self) -> T {
        match (self._result) {
            let result: _StreamValue<T> => {
                return result.value;
            },
            let failure: _StreamError => {
                throw failure.error;
            },
            null => {},
        }
        let value = self._parse_final_value() catch_all_panics (e, context) {
            _ => {
                self._fail(e, context);
                throw e;
            },
        };
        self._result = _StreamValue<T> { value: value };
        self._span.finish(value);
        value
    }

    function _parse_final_value(self) -> T {
        self._cache._parse_final(self._text) catch (e) {
            let parse: baml.errors.LlmClient => {
                throw root.errors.ParseFailed {
                    provider: self._provider,
                    raw_output: self._text,
                    message: parse.message,
                };
            },
        }
    }

    function _fail(
        self,
        error: root.errors.InvokeError | trace.SpanError | baml.panics.Panic,
        context: baml.errors.Context,
    ) -> void {
        if (self._result == null) {
            self._finished = true;
            self._result = _StreamError { error: error };
            (self._release)();
            self._span.fail_with_context(error, context);
        }
    }

    implements baml.Cleanup {
        function cleanup(self) -> void throws never {
            self._finished = true;
            (self._release)() catch_all (e) {
                _ => {
                    self._span.close();
                    throw e;
                },
            };
            self._span.close();
        }
    }
}

function _in_context<T, E>(body: () -> T throws E) -> T throws E {
    body()
}

function _context_patch(caller: trace.Context) -> trace.Options throws never {
    let metadata: map<string, string | int | float | bool | null> = {};
    for (let (let key, let entry_value) in caller.metadata.entries()) {
        metadata[key] = entry_value;
    }
    trace.context(metadata = metadata, distinct_id = caller.distinct_id)
}

//baml:trace_passthrough
function from_spec<T>(
    spec: root.FunctionSpec<T>,
    client: StreamingClient? = null,
    on_event: ((root.events.Event) -> void)? = null,
) -> Stream<T> {
    let selected: StreamingClient = match (client) {
        let s: StreamingClient => s,
        null => {
            match (spec.default_client) {
                let s: StreamingClient => s,
                _ => {
                    throw root.errors.StreamingUnsupported {
                        requested_model: spec.default_client.requested_model(),
                    };
                },
            }
        },
    };
    let inputs: map<string, unknown> = {};
    let arguments = spec.arguments();
    for (let (let key, let entry_value) in arguments.entries()) {
        inputs[key] = entry_value;
    }
    inputs["client"] = selected;
    inputs["on_event"] = on_event;
    let span = trace._create_span(
        spec.target(),
        inputs = inputs,
        config = trace._passthrough(),
    );
    span.run(() -> {
        if (!spec.tools().is_empty()) {
            throw baml.errors.InvalidArgument {
                message: `streaming does not run the tool loop yet: ${spec.name()} has a non-empty toolbox`,
            };
        }
        let emit = root.events.guard(on_event);
        let settled = false;
        if let cb: (root.events.Event) -> void throws never = emit {
            cb(root.events.RunStarted {
                spec_name: spec.name(),
                arguments: spec.arguments(),
            });
        }
        let turns = selected.invoke_stream(root.ModelTurnInput {
            prompt: spec.prompt_template,
            journal: root.Journal.new(spec),
            toolbox: spec.tools(),
            output_type: spec.output_type(),
        });
        let provider = turns._wire_call?.resolved_model?.provider ?? "unknown";
        Stream {
            _provider: provider,
            _next_text: () -> {
                match (turns.next()) {
                    let d: Done => {
                        if (!settled) {
                            settled = true;
                            if let cb: (root.events.Event) -> void throws never = emit {
                                let turn = turns.final_turn();
                                cb(root.events.AssistantMessage {
                                    content: turn.content,
                                    resolved_model: turn.resolved_model,
                                    requested_model: turn.requested_model,
                                });
                                for (let call in turn.all_calls()) {
                                    cb(call);
                                }
                            }
                        }
                        null
                    },
                    let batch: string[] => batch.join(""),
                } catch_all (e) {
                    _ => throw root.errors.normalize(e),
                }
            },
            _release: () -> {
                turns._finish();
            },
            _span: span,
            _result: null,
            _cache: baml.sap._new_parse_cache<T>() catch (e) {
                let err: baml.errors.ParseError => {
                    throw baml.errors.InvalidArgument {
                        message: err.message,
                    };
                },
            },
            _text: "",
            _finished: false,
        }
    }) catch_all_panics (e, context) {
        _ => {
            span.fail_with_context(e, context);
            throw e;
        },
    }
}

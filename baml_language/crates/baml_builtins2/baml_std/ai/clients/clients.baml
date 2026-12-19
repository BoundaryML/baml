type Selector = root.Client | string | baml.env.Ref;

function resolve(
    selector: Selector,
    providers: (string, string) -> root.Client?,
    prefixes: string[],
) -> root.Client {
    match (selector) {
        let shorthand: string => root.internal._from_shorthand(shorthand, providers, prefixes),
        let named: baml.env.Ref => {
            if let value: string = named.get() {
                root.internal._from_shorthand(value, providers, prefixes)
            } else {
                throw root.errors.InvalidRequest {
                    provider: "ai.clients",
                    status_code: null,
                    detail: `client selector env.${named.name} is not set: point it at a "provider/model" string (valid prefixes are ${prefixes.join(", ")}), or give the client: position a value with a fallback — env.${named.name}.get() ?? "openai/gpt-4o-mini"`,
                    raw_body: null,
                };
            }
        },
        let existing: root.Client => existing,
    }
}

type Retryable = root.errors.Failure | baml.errors.Timeout;

function _may_try_again(cause: Retryable) -> bool {
    match (cause) {
        let failure: root.errors.Failure => failure.retry_safety() == root.errors.RetrySafety.Safe,
        baml.errors.Timeout => true,
    }
}

function default_retry_judgment(f: root.errors.Failure) -> bool {
    match (f) {
        let r: root.errors.Refused => false,
        let i: root.errors.InvalidRequest => i.status_code != null,
        let p: root.errors.ParseFailed => false,
        let f: root.errors.FinishReasonError => false,
        let p: root.errors.ProviderError => _provider_error_retryable(p),
        _ => true,
    }
}

function _provider_error_retryable(error: root.errors.ProviderError) -> bool {
    let code = ((error.error_code ?? "") + " " + (error.error_type ?? "")).to_lower_case();
    let native_code = error.error_code ?? "";
    let kind = error.error_type ?? "";
    if (error.provider == "aws-bedrock") {
        return kind == "throttlingException"
            || kind == "serviceUnavailableException"
            || kind == "internalServerException"
            || kind == "modelTimeoutException"
            || kind.starts_with("error:");
    }
    if (error.provider == "anthropic") {
        return kind == "rate_limit_error"
            || kind == "overloaded_error"
            || kind == "api_error"
            || kind == "timeout_error";
    }
    if (native_code == "408" || native_code == "429") {
        return true;
    }
    let status = baml.Int.parse(native_code) catch (e) {
        baml.errors.ParseError => 0,
    };
    if (status >= 500) {
        return true;
    }
    if (
        code.includes("refusal") || code.includes("content_filter") || code.includes("moderation")
    ) {
        return false;
    }
    code.includes("rate_limit")
        || code.includes("quota")
        || code.includes("credit_balance")
        || code.includes("server_error")
        || code.includes("timeout")
        || code.includes("timed_out")
        || code.includes("overloaded")
        || code.includes("unavailable")
        || code.includes("try_again")
}

class Backoff {
    initial_ms: int,
    multiplier: int,
    max_ms: int,

    function new(initial_ms: int = 250, multiplier: int = 2, max_ms: int = 10000) -> Backoff {
        Backoff {
            initial_ms: initial_ms,
            multiplier: multiplier,
            max_ms: max_ms,
        }
    }

    function delay_ms(self, attempt: int, f: Retryable) -> int {
        let hinted = match (f) {
            let r: root.errors.RateLimited => r.retry_after_ms,
            _ => null,
        };
        if let h: int = hinted {
            h
        } else {
            let d = self.initial_ms;
            let i = 1;
            while (i < attempt) {
                d = d * self.multiplier;
                i = i + 1;
            }
            if (d > self.max_ms) {
                self.max_ms
            } else {
                d
            }
        }
    }
}

function _failed_attempt(member: root.Client, f: Retryable) -> root.ModelTurn {
    let status: int? = match (f) {
        let e: root.errors.RateLimited => e.status_code,
        let e: root.errors.NetworkFailure => e.status_code,
        let e: root.errors.InvalidRequest => e.status_code,
        let e: root.errors.InvalidResponse => e.status_code,
        let e: root.errors.ProviderError => e.status_code,
        _ => null,
    };
    let raw: string? = match (f) {
        let e: root.errors.RateLimited => e.raw_body,
        let e: root.errors.NetworkFailure => e.raw_body,
        let e: root.errors.InvalidRequest => e.raw_body,
        let e: root.errors.InvalidResponse => e.raw_body,
        let e: root.errors.ProviderError => e.raw_body,
        let e: root.errors.Refused => e.raw_body,
        _ => null,
    };
    let calls: root.events.ModelCall[] = [];
    if let s: int = status {
        calls.push(root.events.ModelCall {
            resolved_model: root.events.ModelKey {
                provider: member.provider(),
                model: null,
            },
            usage: null,
            timing: root.events.Timing {
                start_time: null,
                duration: null,
                ttft: null,
            },
            http_request: null,
            http_response: root.events.HttpResponse {
                status: s,
                headers: {},
                body: raw,
            },
            sse_responses: null,
        });
    }
    root.ModelTurn {
        parsed_output: null,
        content: [],
        stop_reason: root.content.StopReason.Failed,
        resolved_model: null,
        requested_model: member.requested_model(),
        calls: calls,
        child_turns: [],
        error: f,
    }
}

function _wrapper_turn(attempts: root.ModelTurn[]) -> root.ModelTurn {
    let answered = attempts[attempts.length() - 1];
    root.ModelTurn {
        ...answered,
        calls: [],
        child_turns: attempts,
        error: null,
    }
}

function retry_attempt<T, E>(attempt: int, client: string, body: () -> T throws E) -> T throws E {
    body()
}

function fallback_attempt<T, E>(member: int, client: string, body: () -> T throws E) -> T throws E {
    body()
}

function _attempt_trace() -> trace.Options throws never {
    trace.span(inputs = true, output = false)
}

class RetryCause {
    cause: Retryable,
}

class Retry {
    inner: root.Client,
    max_attempts: int,
    retry_if: (root.errors.Failure) -> bool throws never,
    backoff: Backoff,

    function new(
        inner: root.Client,
        max_attempts: int = 3,
        retry_if: ((root.errors.Failure) -> bool throws never)? = null,
        backoff: Backoff? = null,
    ) -> Retry {
        Retry {
            inner: inner,
            max_attempts: max_attempts,
            retry_if: retry_if ?? default_retry_judgment,
            backoff: backoff ?? Backoff.new(),
        }
    }

    function _attempt(
        self,
        input: root.ModelTurnInput,
        remaining: int,
        attempts: root.ModelTurn[],
    ) -> root.ModelTurn {
        let attempt = self.max_attempts - remaining + 1;
        let inner = self.inner;
        let result: root.ModelTurn | RetryCause = retry_attempt(
            attempt,
            inner.requested_model(),
            () -> root.ModelTurn { inner.invoke(input) },
            $trace = _attempt_trace(),
        ) catch_all (e) {
            let cause: Retryable => {
                if (remaining > 1 && self._wants_retry(cause)) {
                    RetryCause { cause: cause }
                } else {
                    throw e;
                }
            },
            _ => throw e,
        };
        match (result) {
            let turn: root.ModelTurn => {
                attempts.push(turn);
                _wrapper_turn(attempts)
            },
            let retry: RetryCause => {
                attempts.push(_failed_attempt(self.inner, retry.cause));
                baml.sys.sleep(baml.time.Duration.from_milliseconds(
                    self.backoff.delay_ms(attempt, retry.cause),
                ));
                self._attempt(input, remaining - 1, attempts)
            },
        }
    }

    function _wants_retry(self, cause: Retryable) -> bool {
        _may_try_again(cause) && match (cause) {
            let failure: root.errors.Failure => (self.retry_if)(failure),
            baml.errors.Timeout => true,
        }
    }

    implements root.Client {
        function requested_model(self) -> string {
            self.inner.requested_model()
        }

        function provider(self) -> string {
            self.inner.provider()
        }

        function render(self, input: root.ModelTurnInput) -> baml.http.Request {
            self.inner.render(input) catch_all (e) {
                _ => throw root.errors.normalize(e),
            }
        }

        function invoke(self, input: root.ModelTurnInput) -> root.ModelTurn {
            self._attempt(input, self.max_attempts, []) catch_all (e) {
                _ => throw root.errors.normalize_invoke(e),
            }
        }
    }

    implements root.stream.StreamingClient {
        function invoke_stream(self, input: root.ModelTurnInput) -> root.stream.TurnStream {
            let remaining = self.max_attempts;
            let open = () -> root.stream.TurnStream {
                match (self.inner) {
                    let streaming: root.stream.StreamingClient => {
                        retry_attempt(
                            self.max_attempts - remaining + 1,
                            self.inner.requested_model(),
                            () -> root.stream.TurnStream { streaming.invoke_stream(input) },
                            $trace = _attempt_trace(),
                        )
                    },
                    let member: root.Client => {
                        throw root.errors.StreamingUnsupported {
                            requested_model: member.requested_model(),
                        };
                    },
                }
            };
            let retry = (cause: Retryable) -> bool {
                if (cause is root.errors.StreamingUnsupported) {
                    false
                } else if (remaining > 1 && self._wants_retry(cause)) {
                    let attempt = self.max_attempts - remaining + 1;
                    baml.sys.sleep(
                        baml.time.Duration.from_milliseconds(self.backoff.delay_ms(attempt, cause)),
                    );
                    remaining -= 1;
                    true
                } else {
                    false
                }
            };
            let relay = StreamRelay {
                open: open,
                retry: retry,
                member: () -> root.Client { self.inner },
                current: null,
                emitted: false,
                finished: false,
                child_turns: [],
            };
            let stream = root.stream.TurnStream.from_event_source(relay.next_event);
            stream._child_turns = relay.child_turns;
            stream
        }
    }
}

class RoundRobin {
    members: root.Client[],
    counter: int,

    function new(members: root.Client[]) -> RoundRobin {
        if (members.length() == 0) {
            throw root.errors.InvalidRequest {
                provider: "roundrobin",
                status_code: null,
                detail: "RoundRobin needs at least one member",
                raw_body: null,
            };
        }
        RoundRobin {
            members: members,
            counter: 0,
        }
    }

    implements root.Client {
        function requested_model(self) -> string {
            if (self.members.length() == 0) {
                return "round-robin";
            }
            if let c: root.Client = self.members.at(self.counter % self.members.length()) {
                c.requested_model()
            } else {
                "round-robin"
            }
        }

        function provider(self) -> string {
            if (self.members.length() == 0) {
                return "round-robin";
            }
            if let c: root.Client = self.members.at(self.counter % self.members.length()) {
                c.provider()
            } else {
                "round-robin"
            }
        }

        function render(self, input: root.ModelTurnInput) -> baml.http.Request {
            match (self.members.at(0)) {
                let c: root.Client => c.render(input),
                null => {
                    throw root.errors.InvalidRequest {
                        provider: "roundrobin",
                        status_code: null,
                        detail: "RoundRobin needs at least one member",
                        raw_body: null,
                    };
                },
            } catch_all (e) {
                _ => throw root.errors.normalize(e),
            }
        }

        function invoke(self, input: root.ModelTurnInput) -> root.ModelTurn {
            {
                if (self.members.length() == 0) {
                    throw root.errors.InvalidRequest {
                        provider: "roundrobin",
                        status_code: null,
                        detail: "RoundRobin needs at least one member",
                        raw_body: null,
                    };
                }
                let index = self.counter % self.members.length();
                self.counter = self.counter + 1;
                match (self.members.at(index)) {
                    let c: root.Client => _wrapper_turn([c.invoke(input)]),
                    null => {
                        throw root.errors.InvalidRequest {
                            provider: "roundrobin",
                            status_code: null,
                            detail: "RoundRobin needs at least one member",
                            raw_body: null,
                        };
                    },
                }
            } catch_all (e) {
                _ => throw root.errors.normalize_invoke(e),
            }
        }
    }

    implements root.stream.StreamingClient {
        function invoke_stream(self, input: root.ModelTurnInput) -> root.stream.TurnStream {
            {
                if (self.members.length() == 0) {
                    throw root.errors.InvalidRequest {
                        provider: "roundrobin",
                        status_code: null,
                        detail: "RoundRobin needs at least one member",
                        raw_body: null,
                    };
                }
                let index = self.counter % self.members.length();
                self.counter += 1;
                match (self.members.at(index)) {
                    let streaming: root.stream.StreamingClient => {
                        _relayed(streaming.invoke_stream(input), streaming)
                    },
                    let member: root.Client => {
                        throw root.errors.StreamingUnsupported {
                            requested_model: member.requested_model(),
                        };
                    },
                    null => {
                        throw root.errors.InvalidRequest {
                            provider: "roundrobin",
                            status_code: null,
                            detail: "RoundRobin needs at least one member",
                            raw_body: null,
                        };
                    },
                }
            } catch_all (e) {
                _ => throw root.errors.normalize_invoke(e),
            }
        }
    }
}

class Fallback {
    members: root.Client[],

    function _try(
        self,
        input: root.ModelTurnInput,
        index: int,
        attempts: root.ModelTurn[],
    ) -> root.ModelTurn {
        match (self.members.at(index)) {
            let c: root.Client => {
                let result: root.ModelTurn | RetryCause = fallback_attempt(
                    index,
                    c.requested_model(),
                    () -> root.ModelTurn { c.invoke(input) },
                    $trace = _attempt_trace(),
                ) catch_all (e) {
                    let cause: Retryable => {
                        if (index + 1 < self.members.length() && _may_try_again(cause)) {
                            RetryCause { cause: cause }
                        } else {
                            throw e;
                        }
                    },
                    _ => throw e,
                };
                match (result) {
                    let turn: root.ModelTurn => {
                        attempts.push(turn);
                        _wrapper_turn(attempts)
                    },
                    let retry: RetryCause => {
                        attempts.push(_failed_attempt(c, retry.cause));
                        self._try(input, index + 1, attempts)
                    },
                }
            },
            null => {
                throw root.errors.InvalidRequest {
                    provider: "fallback",
                    status_code: null,
                    detail: "Fallback needs at least one member",
                    raw_body: null,
                };
            },
        }
    }

    implements root.Client {
        function requested_model(self) -> string {
            if let c: root.Client = self.members.at(0) {
                c.requested_model()
            } else {
                "fallback"
            }
        }

        function provider(self) -> string {
            if let c: root.Client = self.members.at(0) {
                c.provider()
            } else {
                "fallback"
            }
        }

        function render(self, input: root.ModelTurnInput) -> baml.http.Request {
            match (self.members.at(0)) {
                let c: root.Client => c.render(input),
                null => {
                    throw root.errors.InvalidRequest {
                        provider: "fallback",
                        status_code: null,
                        detail: "Fallback needs at least one member",
                        raw_body: null,
                    };
                },
            } catch_all (e) {
                _ => throw root.errors.normalize(e),
            }
        }

        function invoke(self, input: root.ModelTurnInput) -> root.ModelTurn {
            self._try(input, 0, []) catch_all (e) {
                _ => throw root.errors.normalize_invoke(e),
            }
        }
    }

    implements root.stream.StreamingClient {
        function invoke_stream(self, input: root.ModelTurnInput) -> root.stream.TurnStream {
            let index = 0;
            let open = () -> root.stream.TurnStream {
                match (self.members.at(index)) {
                    let streaming: root.stream.StreamingClient => {
                        let member_id = if let member: root.Client = self.members.at(index) {
                            member.requested_model()
                        } else {
                            "fallback"
                        };
                        fallback_attempt(
                            index,
                            member_id,
                            () -> root.stream.TurnStream { streaming.invoke_stream(input) },
                            $trace = _attempt_trace(),
                        )
                    },
                    let member: root.Client => {
                        throw root.errors.StreamingUnsupported {
                            requested_model: member.requested_model(),
                        };
                    },
                    null => {
                        throw root.errors.InvalidRequest {
                            provider: "fallback",
                            status_code: null,
                            detail: "Fallback needs at least one member",
                            raw_body: null,
                        };
                    },
                }
            };
            let advance = (cause: Retryable) -> bool {
                if (index + 1 < self.members.length() && _may_try_again(cause)) {
                    index += 1;
                    true
                } else {
                    false
                }
            };
            let relay = StreamRelay {
                open: open,
                retry: advance,
                member: () -> root.Client {
                    match (self.members.at(index)) {
                        let member: root.Client => member,
                        null => baml.sys.panic("a fallback stream relayed without a member"),
                    }
                },
                current: null,
                emitted: false,
                finished: false,
                child_turns: [],
            };
            let stream = root.stream.TurnStream.from_event_source(relay.next_event);
            stream._child_turns = relay.child_turns;
            stream
        }
    }
}

function _relayed(stream: root.stream.TurnStream, member: root.Client) -> root.stream.TurnStream {
    let relay = StreamRelay {
        open: () -> root.stream.TurnStream { stream },
        retry: (cause: Retryable) -> bool { false },
        member: () -> root.Client { member },
        current: null,
        emitted: false,
        finished: false,
        child_turns: [],
    };
    let relayed = root.stream.TurnStream.from_event_source(relay.next_event);
    relayed._child_turns = relay.child_turns;
    relayed
}

class StreamRelay {
    open: () -> root.stream.TurnStream throws root.errors.InvokeError,
    retry: (Retryable) -> bool throws root.errors.InvokeError,
    member: () -> root.Client throws never,
    current: root.stream.TurnStream?,
    emitted: bool,
    finished: bool,
    child_turns: root.ModelTurn[],

    function close_current(self) -> void {
        if let stream: root.stream.TurnStream = self.current {
            stream._finish();
        }
    }

    function recover(self, error: root.errors.RaisedInClient) -> void {
        match (root.errors.normalize_invoke(error)) {
            let cause: Retryable => {
                let failed = (self.member)();
                if (!self.emitted && (self.retry)(cause)) {
                    self.child_turns.push(_failed_attempt(failed, cause));
                    self.close_current();
                    self.current = null;
                } else {
                    self.close_current();
                    throw cause;
                }
            },
            let unknown_error: baml.errors.UnknownError => {
                self.close_current();
                throw unknown_error;
            },
            let compilation: reflect.errors.CompilationError => {
                self.close_current();
                throw compilation;
            },
        }
    }

    function next_event(self) -> root.stream.Event[] | root.stream.Done {
        if (self.finished) {
            return root.stream.Done {};
        }
        if (self.current == null) {
            let opened: root.stream.TurnStream | StreamRelayError = (self.open)() catch_all (e) {
                _ => StreamRelayError { error: e },
            };
            if let failed: StreamRelayError = opened {
                self.recover(failed.error);
                return self.next_event();
            } else if let stream: root.stream.TurnStream = opened {
                self.current = stream;
            }
        }
        if let stream: root.stream.TurnStream = self.current {
            let next: string[] | root.stream.Done | StreamRelayError = stream.next() catch_all (e) {
                _ => StreamRelayError { error: e },
            };
            match (next) {
                let batch: string[] => {
                    if (batch.length() == 0) {
                        baml.sys.panic("StreamRelay received an empty batch");
                    }
                    self.emitted = true;
                    batch.map((text: string) -> root.stream.Event {
                        root.stream.TextDelta { text: text }
                    })
                },
                let done: root.stream.Done => {
                    let final: root.ModelTurn | StreamRelayError = stream
                        .final_turn() catch_all (e) {
                            _ => StreamRelayError { error: e },
                        };
                    if let failed: StreamRelayError = final {
                        self.recover(failed.error);
                        return self.next_event();
                    } else if let turn: root.ModelTurn = final {
                        self.finished = true;
                        self.child_turns.push(turn);
                        let terminal: root.stream.Event[] = [
                            root.stream.TurnMeta {
                                stop_reason: turn.stop_reason,
                                usage: null,
                            },
                            root.stream.TurnDone {},
                        ];
                        return terminal;
                    }
                    done
                },
                let failed: StreamRelayError => {
                    self.recover(failed.error);
                    self.next_event()
                },
            }
        } else {
            baml.sys.panic("StreamRelay has no current stream")
        }
    }
}

class StreamRelayError {
    error: root.errors.RaisedInClient,
}

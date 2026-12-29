// Reliability composes at the client boundary: wrapper clients.
// Mirrors _planv2/pages/02_guides/03_clients/04_reliability.md.

// ---------------------------------------------------------------------------
// Dynamic client selection.
//
// A `client:` position accepts more than a constructed client: the same
// "provider/model" shorthand the compiler understands, and a late-bound
// `baml.env.Ref` so a deployment can pick its model with an environment
// variable that is read at CALL time rather than snapshotted during `$init`.

/// What a `client:` position accepts: an already-built client, a
/// `"provider/model"` shorthand string, or a `baml.env.Ref` naming a variable
/// that holds one. `ai.clients.resolve` turns any of them into a `ai.Client`.
type Selector = root.Client | string | baml.env.Ref;

/// Resolve a `Selector` to the client to call, at CALL time.
///
///   * a `ai.Client` is returned unchanged (identity);
///   * a string is the `"provider/model"` shorthand, constructed through
///     `providers` — the runtime twin of the compiler's literal-`client:`
///     lowering. An unknown prefix throws `ai.errors.InvalidRequest` listing
///     the valid ones;
///   * a `baml.env.Ref` is read now and its value takes the string path. An
///     UNSET variable is a typed `ai.errors.InvalidRequest` naming it — not
///     a panic, so a `catch_all` at the call boundary can still fall back.
///
/// Write it as `ai.clients.resolve(selector)`: the call is compiler-assisted.
/// Only the compiler knows every provider (each provider package depends on
/// this one, so this package cannot name them), so at every call site it
/// appends `providers` — constructing the client for a prefix and model, or
/// `null` for a prefix it does not know — and `prefixes`, the prefixes it
/// knows, both synthesized from the one provider table the literal
/// `client "provider/model"` lowering reads.
///
/// This is what makes `client: env.MODEL.get() ?? "openai/gpt-4o-mini"` work:
/// nothing about the selection is decided until the call happens.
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
        let existing: root.Client => existing.clone(),
    }
}

/// What a reliability wrapper may try again after: a typed failure, or a
/// member's own deadline.
type Retryable = root.errors.Failure | baml.errors.Timeout;

/// (internal) The safety gate shared by Retry and Fallback, streaming or not.
/// A typed failure passes only when replaying it is safe. A `baml.errors.Timeout`
/// always passes: a member raises it for its own deadline (any of the four in
/// its `ai.LlmTimeoutOptions`, or a `baml.future.with_timeout` it applies
/// itself), which is a failed attempt like a transport failure, and legacy
/// clients retried and failed over on it too. A caller's deadline never reaches
/// this gate: it cancels the members, and every wrapper re-throws
/// `baml.panics.Cancelled`. When no attempt or member is left, the original
/// `Timeout` propagates unchanged.
function _may_try_again(cause: Retryable) -> bool {
    match (cause) {
        let failure: root.errors.Failure => failure.retry_safety() == root.errors.RetrySafety.Safe,
        baml.errors.Timeout => true,
    }
}

/// The default judgment. An `InvalidRequest` with an HTTP status is retried:
/// the provider answered with an error status, and providers do return
/// transient 4xx responses (the legacy BAML DSL's retry policy repeated these
/// too). One without a status is not: BAML refused to build the request, so
/// resending the identical request cannot help.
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

// Provider-reported failures have no reliable HTTP status. Keep the native
// code/type so policy does not infer retryability from the human message.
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
    // Responses API codes (including quota/billing, which previously used
    // RateLimited) and matching OpenAI-compatible provider codes.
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

    /// The delay before attempt N (first retry is attempt 1). A
    /// `ai.errors.RateLimited.retry_after_ms` hint overrides the computed value.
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

// Streaming retries use the same safety judgment and backoff as invoke, but a
// new stream may be opened only before the first text delta is returned.
/// (internal) Map a classified failure or a member timeout to a failed attempt
/// of `member`. It holds the call only when a response arrived. No response
/// named a model and the call's timing was never measured, so both are null,
/// never fabricated.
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
        error: f.clone(),
    }
}

/// (internal) A wrapper's turn over its member `attempts`, oldest first: it
/// answers as the last one, which succeeded, and makes no call itself.
function _wrapper_turn(attempts: root.ModelTurn[]) -> root.ModelTurn {
    let answered = attempts[attempts.length() - 1].clone();
    root.ModelTurn {
        ...answered,
        calls: [],
        child_turns: attempts.clone(),
        error: null,
    }
}

/// One `Retry` attempt, as a span of its own: `attempt` counts from 1 and
/// `client` is the member's `requested_model()`. Run with `$trace = _attempt_trace()`, which
/// captures those inputs (`body` is recorded as an opaque closure) and never
/// the client or the prompt. An attempt that fails records the error it ended
/// with, as any span does, so a failed attempt says why it failed; a recording
/// made with HTTP bodies withheld records none. The attempt's requests are
/// network spans under it, and each attempt's span ends before the next starts.
function retry_attempt<T, E>(attempt: int, client: string, body: () -> T throws E) -> T throws E {
    body()
}

/// One `Fallback` member try, as a span of its own: `member` is the member's
/// index in `members`, from 0, and `client` its `requested_model()`. Captured like
/// `retry_attempt`.
function fallback_attempt<T, E>(member: int, client: string, body: () -> T throws E) -> T throws E {
    body()
}

/// (internal) The tracing options of an attempt span: its inputs, and the
/// error it ends with, as every span records it.
function _attempt_trace() -> trace.Options throws never {
    trace.span(inputs = true, output = false)
}

/// (internal) An attempt that failed and may be tried again: kept apart from
/// the turn it would have returned.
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
            inner: inner.clone(),
            max_attempts: max_attempts,
            retry_if: retry_if ?? default_retry_judgment,
            backoff: backoff ?? Backoff.new(),
        }
    }

    function _attempt(
        self,
        input: root.ModelTurnInput,
        remaining: int,
        mut attempts: root.ModelTurn[],
    ) -> root.ModelTurn {
        let attempt = self.max_attempts - remaining + 1;
        let inner = self.inner.clone();
        // The attempt's span ends here, before the backoff and the next
        // attempt, so attempts are siblings.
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
            _ => throw e, // untyped failures are never retried
        };
        match (result) {
            let turn: root.ModelTurn => {
                attempts.push(turn.clone());
                _wrapper_turn(attempts)
            },
            let retry: RetryCause => {
                attempts.push(_failed_attempt(self.inner, retry.cause));
                baml.sys.sleep(baml.time.Duration.from_milliseconds(
                    self.backoff.delay_ms(attempt, retry.cause),
                ));
                self._attempt(input, remaining - 1, mut attempts)
            },
        }
    }

    /// The safety gate is not overridable; the judgment is. `retry_if` judges
    /// typed failures; a member timeout passes the gate and is always retried.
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

        /// Rendering is a pure preview of the inner client. It deliberately
        /// does not apply retry policy or backoff because no request is sent.
        function render(self, input: root.ModelTurnInput) -> baml.http.Request {
            self.inner.render(input) catch_all (e) {
                _ => throw root.errors.normalize(e),
            }
        }

        function invoke(self, input: root.ModelTurnInput) -> root.ModelTurn {
            let attempts: root.ModelTurn[] = [];
            self._attempt(input, self.max_attempts, mut attempts) catch_all (e) {
                _ => throw root.errors.normalize_invoke(e),
            }
        }
    }

    implements root.stream.StreamingClient {
        function invoke_stream(self, input: root.ModelTurnInput) -> root.stream.TurnStream {
            let remaining = self.max_attempts;
            // Each open is an attempt span. It ends when the stream is open;
            // the request's network span stays open while the stream is read.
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
            let child_turns = baml.sync.Mutex.new<root.ModelTurn[]>([]);
            let relay = StreamRelay {
                open: open,
                retry: retry,
                member: () -> root.Client { self.inner.clone() },
                _state: baml.sync.Mutex.new(_StreamRelayState {
                    current: null,
                    emitted: false,
                    finished: false,
                }),
                child_turns: child_turns,
            };
            let stream = root.stream.TurnStream.from_event_source(relay.next_event);
            // one mutex, two holders: the relay appends, final_turn() reads
            stream._child_turns = child_turns;
            stream
        }
    }
}

/// Rotates invocations across members. Replaces the legacy round-robin
/// provider: distribution is a client-boundary concern, exactly like Retry
/// and Fallback. The counter mutates on the shared value, so every call
/// site holding this client participates in one rotation. A streaming call
/// selects and advances the counter exactly once; a failure from that selected
/// stream never rotates again within the same call.
class RoundRobin {
    members: root.Client[],
    counter: baml.sync.Mutex<int>,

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
            members: members.clone(),
            counter: baml.sync.Mutex.new(0),
        }
    }

    implements root.Client {
        /// The member the next call goes to.
        function requested_model(self) -> string {
            if (self.members.length() == 0) {
                return "round-robin";
            }
            let cur = self.counter.with((mut n: int) -> int throws never { n });
            if let c: root.Client = self.members.at(cur % self.members.length()) {
                c.requested_model()
            } else {
                "round-robin"
            }
        }

        /// The member the next call goes to.
        function provider(self) -> string {
            if (self.members.length() == 0) {
                return "round-robin";
            }
            let cur = self.counter.with((mut n: int) -> int throws never { n });
            if let c: root.Client = self.members.at(cur % self.members.length()) {
                c.provider()
            } else {
                "round-robin"
            }
        }

        /// Rendering is deterministic and side-effect free: preview the first
        /// member rather than mutating the invocation rotation counter.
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
                // Guard before the modulo: an empty rotation would otherwise
                // panic with DivisionByZero, which bypasses every catch.
                if (self.members.length() == 0) {
                    throw root.errors.InvalidRequest {
                        provider: "roundrobin",
                        status_code: null,
                        detail: "RoundRobin needs at least one member",
                        raw_body: null,
                    };
                }
                let index = self.counter.with((mut n: int) -> int throws never {
                    let cur = n % self.members.length();
                    n = n + 1;
                    cur
                });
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
                let index = self.counter.with((mut n: int) -> int throws never {
                    let cur = n % self.members.length();
                    n += 1;
                    cur
                });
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

/// Streaming fallback advances in member order only for a typed, safely
/// retryable failure or a member timeout that occurs before the first text
/// delta is returned.
class Fallback {
    members: root.Client[],

    function _try(
        self,
        input: root.ModelTurnInput,
        index: int,
        mut attempts: root.ModelTurn[],
    ) -> root.ModelTurn {
        match (self.members.at(index)) {
            let c: root.Client => {
                // The try's span ends here, before the next member's.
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
                        attempts.push(turn.clone());
                        _wrapper_turn(attempts)
                    },
                    let retry: RetryCause => {
                        attempts.push(_failed_attempt(c, retry.cause));
                        self._try(input, index + 1, mut attempts)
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
            // NOTE: `?.method()` on an interface-typed optional trips a VM bug;
            // if-let is the reliable form.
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

        /// Rendering previews the first fallback member. It never probes later
        /// members because request construction itself must remain pure.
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
            let attempts: root.ModelTurn[] = [];
            self._try(input, 0, mut attempts) catch_all (e) {
                _ => throw root.errors.normalize_invoke(e),
            }
        }
    }

    implements root.stream.StreamingClient {
        function invoke_stream(self, input: root.ModelTurnInput) -> root.stream.TurnStream {
            let index = 0;
            // Each open is a member try span, as for Retry.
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
            let child_turns = baml.sync.Mutex.new<root.ModelTurn[]>([]);
            let relay = StreamRelay {
                open: open,
                retry: advance,
                member: () -> root.Client {
                    match (self.members.at(index)) {
                        let member: root.Client => member,
                        // A stream is current only once `open` found its member.
                        null => baml.sys.panic("a fallback stream relayed without a member"),
                    }
                },
                _state: baml.sync.Mutex.new(_StreamRelayState {
                    current: null,
                    emitted: false,
                    finished: false,
                }),
                child_turns: child_turns,
            };
            let stream = root.stream.TurnStream.from_event_source(relay.next_event);
            stream._child_turns = child_turns;
            stream
        }
    }
}

/// (internal) `stream`, from `member`, relayed
/// without retrying, so its turn is a child of the relay's, as a wrapper's
/// turn has its member's.
function _relayed(stream: root.stream.TurnStream, member: root.Client) -> root.stream.TurnStream {
    let child_turns = baml.sync.Mutex.new<root.ModelTurn[]>([]);
    let relay = StreamRelay {
        open: () -> root.stream.TurnStream { stream.clone() },
        retry: (cause: Retryable) -> bool { false },
        member: () -> root.Client { member.clone() },
        _state: baml.sync.Mutex.new(_StreamRelayState {
            current: null,
            emitted: false,
            finished: false,
        }),
        child_turns: child_turns,
    };
    let relayed = root.stream.TurnStream.from_event_source(relay.next_event);
    relayed._child_turns = child_turns;
    relayed
}

class _StreamRelayState {
    current: root.stream.TurnStream?,
    emitted: bool,
    finished: bool,
}

/// Pulls one selected stream through a reliability policy. A typed, safely
/// retryable failure or a member timeout may replace the selected stream only
/// before the first text delta has been returned. Once any delta is visible,
/// every later failure is terminal: replaying would duplicate a prefix and
/// there is no resumable-stream contract at the client boundary.
class StreamRelay {
    open: () -> root.stream.TurnStream throws root.errors.InvokeError,
    retry: (Retryable) -> bool throws root.errors.InvokeError,
    // The member whose stream is current; read before `retry` moves past it.
    member: () -> root.Client throws never,
    _state: baml.sync.Mutex<_StreamRelayState>,
    // Member attempts, oldest first: failed ones pushed on retry, the
    // winning member's final turn appended at terminal time. Shared via
    // Mutex with the outer TurnStream's _child_turns so final_turn()
    // surfaces them.
    child_turns: baml.sync.Mutex<root.ModelTurn[]>,

    function close_current(self) -> void {
        let current = self._state.with(
            (mut st: _StreamRelayState) -> root.stream.TurnStream? throws never {
                st.current.clone()
            },
        );
        if let stream: root.stream.TurnStream = current {
            stream._finish();
        }
    }

    function recover(self, error: root.errors.RaisedInClient) -> void {
        match (root.errors.normalize_invoke(error)) {
            let cause: Retryable => {
                let failed = (self.member)();
                let emitted = self._state.with(
                    (mut st: _StreamRelayState) -> bool throws never { st.emitted },
                );
                if (!emitted && (self.retry)(cause)) {
                    let attempt = _failed_attempt(failed, cause);
                    self.child_turns.with(
                        (mut turns: root.ModelTurn[]) -> void throws never {
                            turns.push(attempt.clone());
                        },
                    );
                    self.close_current();
                    self._state.with((mut st: _StreamRelayState) -> void throws never {
                        st.current = null;
                    });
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
        let (let finished, let initial_current) = self._state.with(
            (mut st: _StreamRelayState) -> (bool, root.stream.TurnStream?) throws never {
                (st.finished, st.current.clone())
            },
        );
        if (finished) {
            return root.stream.Done {};
        }
        let current = initial_current;
        if (current == null) {
            let opened: root.stream.TurnStream | StreamRelayError = (self.open)() catch_all (e) {
                _ => StreamRelayError { error: e },
            };
            if let failed: StreamRelayError = opened {
                self.recover(failed.error);
                return self.next_event();
            } else if let stream: root.stream.TurnStream = opened {
                self._state.with((mut st: _StreamRelayState) -> void throws never {
                    st.current = stream.clone();
                });
                current = stream.clone();
            }
        }
        if let stream: root.stream.TurnStream = current {
            let next: string[] | root.stream.Done | StreamRelayError = stream.next() catch_all (e) {
                _ => StreamRelayError { error: e },
            };
            match (next) {
                let batch: string[] => {
                    // `TurnStream.next()` never returns an empty batch, and
                    // one would wrongly mark the relay as emitted.
                    if (batch.length() == 0) {
                        baml.sys.panic("StreamRelay received an empty batch");
                    }
                    self._state.with((mut st: _StreamRelayState) -> void throws never {
                        st.emitted = true;
                    });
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
                        self._state.with((mut st: _StreamRelayState) -> void throws never {
                            st.finished = true;
                        });
                        self.child_turns.with(
                            (mut turns: root.ModelTurn[]) -> void throws never {
                                turns.push(turn.clone());
                            },
                        );
                        let terminal: root.stream.Event[] = [
                            // The member's usage is on its turn's calls.
                            root.stream.TurnMeta {
                                stop_reason: turn.stop_reason,
                                usage: null,
                            },
                            root.stream.TurnDone {},
                        ];
                        return terminal;
                    }
                    done.clone()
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

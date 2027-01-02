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
    own selector: Selector,
    providers: (string, string) -> root.Client?,
    prefixes: string[],
) -> root.Client {
    match (own selector) {
        own shorthand: string => root.internal._from_shorthand(shorthand, providers, prefixes),
        borrow named: baml.env.Ref => {
            if own value: string = named.get() {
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
        own existing: root.Client => existing,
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
        borrow failure: root.errors.Failure => failure.retry_safety() == root.errors.RetrySafety.Safe,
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
        borrow r: root.errors.Refused => false,
        borrow i: root.errors.InvalidRequest => i.status_code != null,
        borrow p: root.errors.ParseFailed => false,
        borrow f: root.errors.FinishReasonError => false,
        borrow p: root.errors.ProviderError => _provider_error_retryable(p),
        _ => true,
    }
}

// Provider-reported failures have no reliable HTTP status. Keep the native
// code/type so policy does not infer retryability from the human message.
function _provider_error_retryable(error: root.errors.ProviderError) -> bool {
    own code = ((error.error_code ?? "") + " " + (error.error_type ?? "")).to_lower_case();
    own native_code = error.error_code ?? "";
    own kind = error.error_type ?? "";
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
    own status = baml.Int.parse(native_code) catch (e) {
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

    implements baml.Clone {
        function clone(self) -> Self throws never {
            Backoff {
                initial_ms: self.initial_ms,
                multiplier: self.multiplier,
                max_ms: self.max_ms,
            }
        }
    }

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
        own hinted = match (f) {
            borrow r: root.errors.RateLimited => r.retry_after_ms,
            _ => null,
        };
        if own h: int = hinted {
            h
        } else {
            own d = self.initial_ms;
            own i = 1;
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
function _failed_attempt(member: root.Client, own f: Retryable) -> root.ModelTurn {
    _failed_attempt_info(member.provider(), member.requested_model(), own f)
}

function _failed_attempt_info(
    provider: string,
    requested_model: string,
    own f: Retryable,
) -> root.ModelTurn {
    own status: int? = match (f) {
        borrow e: root.errors.RateLimited => e.status_code,
        borrow e: root.errors.NetworkFailure => e.status_code,
        borrow e: root.errors.InvalidRequest => e.status_code,
        borrow e: root.errors.InvalidResponse => e.status_code,
        borrow e: root.errors.ProviderError => e.status_code,
        _ => null,
    };
    own raw: string? = match (f) {
        borrow e: root.errors.RateLimited => e.raw_body,
        borrow e: root.errors.NetworkFailure => e.raw_body,
        borrow e: root.errors.InvalidRequest => e.raw_body,
        borrow e: root.errors.InvalidResponse => e.raw_body,
        borrow e: root.errors.ProviderError => e.raw_body,
        borrow e: root.errors.Refused => e.raw_body,
        _ => null,
    };
    own calls: root.events.ModelCall[] = [];
    if own s: int = status {
        calls.push(root.events.ModelCall {
            resolved_model: root.events.ModelKey {
                provider: provider,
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
        requested_model: requested_model,
        calls: own calls,
        child_turns: [],
        error: own f,
    }
}

function _wrapper_turn(own attempts: root.ModelTurn[]) -> root.ModelTurn {
    own last = attempts.pop() ?? baml.sys.panic("_wrapper_turn requires at least one attempt");
    own root.ModelTurn {
        parsed_output,
        content,
        stop_reason,
        resolved_model,
        requested_model,
        calls,
        child_turns,
        error,
    } = last;
    own content_copy = content.clone();
    own resolved_copy = resolved_model.clone();
    own parsed_pair: (root.ParsedOutput?, root.ParsedOutput?) = match (own parsed_output) {
        null => (null, null),
        own p: root.ParsedOutput => {
            own cloned: root.ParsedOutput? = match (p.value) {
                borrow c: baml.Clone => root.ParsedOutput { value: c.clone() },
                _ => null,
            };
            match (own cloned) {
                own copy: root.ParsedOutput => (copy, p),
                null => (p, null),
            }
        },
    };
    own (own parsed_for_wrapper, own parsed_for_child) = parsed_pair;
    attempts.push(root.ModelTurn {
        parsed_output: own parsed_for_child,
        content: own content,
        stop_reason: stop_reason,
        resolved_model: own resolved_model,
        requested_model: requested_model,
        calls: own calls,
        child_turns: own child_turns,
        error: own error,
    });
    root.ModelTurn {
        parsed_output: own parsed_for_wrapper,
        content: own content_copy,
        stop_reason: stop_reason,
        resolved_model: own resolved_copy,
        requested_model: requested_model,
        calls: [],
        child_turns: own attempts,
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

function _attempt_trace() -> trace.Options throws never {
    trace.span(inputs = true, output = false)
}

class RetryCause {
    cause: Retryable,
}

function _wants_retry_with(
    retry_if: (root.errors.Failure) -> bool throws never,
    cause: Retryable,
) -> bool {
    _may_try_again(cause) && match (cause) {
        borrow failure: root.errors.Failure => retry_if(failure),
        baml.errors.Timeout => true,
    }
}

function _clone_turn_input(input: root.ModelTurnInput) -> root.ModelTurnInput throws never {
    own rendered: root.Prompt | root.errors.PromptRenderError = (input.prompt)(
        root.internal.build_output_format(input.output_type),
    ) catch (e) {
        own err: root.errors.PromptRenderError => err,
    };
    root.ModelTurnInput {
        prompt: (_of: root.OutputFormat) -> root.Prompt throws root.errors.PromptRenderError
            |own rendered| {
            match (rendered) {
                borrow p: root.Prompt => root.Prompt { _messages: p.messages() },
                borrow err: root.errors.PromptRenderError => throw err.clone(),
            }
        },
        journal: input.journal.clone(),
        toolbox: input.toolbox.clone(),
        output_type: input.output_type.clone(),
    }
}

class Retry {
    _inner: root.Client[],
    max_attempts: int,
    _retry_if: ((root.errors.Failure) -> bool throws never)[],
    backoff: Backoff,

    function new(
        own inner: root.Client,
        max_attempts: int = 3,
        own retry_if: ((root.errors.Failure) -> bool throws never)? = null,
        own backoff: Backoff? = null,
    ) -> Retry {
        Retry {
            _inner: [own inner],
            max_attempts: max_attempts,
            _retry_if: [retry_if ?? default_retry_judgment],
            backoff: backoff ?? Backoff.new(),
        }
    }

    function _attempt(
        self,
        input: root.ModelTurnInput,
        remaining: int,
        own attempts: root.ModelTurn[],
    ) -> root.ModelTurn {
        own attempt = self.max_attempts - remaining + 1;
        borrow inner = self._inner[0];
        // The attempt's span ends here, before the backoff and the next
        // attempt, so attempts are siblings.
        own result: root.ModelTurn | RetryCause = retry_attempt(
            attempt,
            inner.requested_model(),
            () -> root.ModelTurn { inner.invoke(input) },
            $trace = _attempt_trace(),
        ) catch_all (e) {
            own cause: Retryable => {
                if (remaining > 1 && self._wants_retry(cause)) {
                    RetryCause { cause: own cause }
                } else {
                    throw cause;
                }
            },
            _ => throw e,
        };
        match (own result) {
            own turn: root.ModelTurn => {
                attempts.push(own turn);
                _wrapper_turn(own attempts)
            },
            own retry: RetryCause => {
                own RetryCause { cause } = retry;
                own delay = self.backoff.delay_ms(attempt, cause);
                attempts.push(_failed_attempt(inner, own cause));
                baml.sys.sleep(baml.time.Duration.from_milliseconds(delay));
                self._attempt(input, remaining - 1, own attempts)
            },
        }
    }

    function _wants_retry(self, cause: Retryable) -> bool {
        _wants_retry_with(self._retry_if[0], cause)
    }

    implements root.Client {
        function requested_model(self) -> string {
            self._inner[0].requested_model()
        }

        function provider(self) -> string {
            self._inner[0].provider()
        }

        /// Rendering is a pure preview of the inner client. It deliberately
        /// does not apply retry policy or backoff because no request is sent.
        function render(self, input: root.ModelTurnInput) -> baml.http.Request {
            self._inner[0].render(input) catch_all (e) {
                _ => throw root.errors.normalize(own e),
            }
        }

        function invoke(self, input: root.ModelTurnInput) -> root.ModelTurn {
            self._attempt(input, self.max_attempts, []) catch_all (e) {
                _ => throw root.errors.normalize_invoke(own e),
            }
        }
    }

    implements root.stream.StreamingClient {
        function invoke_stream(self, input: root.ModelTurnInput) -> root.stream.TurnStream {
            own max_attempts = self.max_attempts;
            own remaining = baml.sync.Mutex.new(max_attempts);
            own remaining_for_open = remaining.clone();
            own remaining_for_retry = remaining;
            own inner_for_open = self._inner._slice_raw(0, self._inner.length());
            own input_for_open = _clone_turn_input(input);
            own retry_if_copy = self._retry_if._slice_raw(0, self._retry_if.length());
            own backoff_copy = self.backoff.clone();
            own provider_name = self._inner[0].provider();
            own requested_name = self._inner[0].requested_model();
            // Each open is an attempt span. It ends when the stream is open;
            // the request's network span stays open while the stream is read.
            own open = () -> root.stream.TurnStream
                |own inner_for_open, own input_for_open, own remaining_for_open, own max_attempts| {
                own current_remaining = remaining_for_open.with((mut r) -> { r });
                match (inner_for_open[0]) {
                    borrow streaming: root.stream.StreamingClient => {
                        retry_attempt(
                            max_attempts - current_remaining + 1,
                            inner_for_open[0].requested_model(),
                            () -> root.stream.TurnStream { streaming.invoke_stream(input_for_open) },
                            $trace = _attempt_trace(),
                        )
                    },
                    borrow member: root.Client => {
                        throw root.errors.StreamingUnsupported {
                            requested_model: member.requested_model(),
                        };
                    },
                }
            };
            own retry = (cause: Retryable) -> bool
                |own remaining_for_retry, own max_attempts, own retry_if_copy, own backoff_copy| {
                if (cause is root.errors.StreamingUnsupported) {
                    false
                } else {
                    own current_remaining = remaining_for_retry.with((mut r) -> { r });
                    if (current_remaining > 1 && _wants_retry_with(retry_if_copy[0], cause)) {
                        own attempt = max_attempts - current_remaining + 1;
                        baml.sys.sleep(
                            baml.time.Duration.from_milliseconds(
                                backoff_copy.delay_ms(attempt, cause),
                            ),
                        );
                        remaining_for_retry.with((mut r) -> {
                            r -= 1;
                        });
                        true
                    } else {
                        false
                    }
                }
            };
            own empty_turns: root.ModelTurn[] = [];
            own shared_turns = baml.sync.Mutex.new(own empty_turns);
            own turns_for_stream = shared_turns.clone();
            own relay = StreamRelay {
                open: own open,
                retry: own retry,
                member_info: () -> (string, string) |own provider_name, own requested_name| {
                    (provider_name, requested_name)
                },
                state: baml.sync.Mutex.new(_StreamRelayState {
                    current: null,
                    emitted: false,
                    finished: false,
                }),
                child_turns: own shared_turns,
            };
            own stream = root.stream.TurnStream.from_event_source(
                () -> |own relay| { relay.next_event() },
            );
            // one list, two holders: the relay appends, final_turn() reads
            stream._shared_child_turns = turns_for_stream;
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

    function new(own members: root.Client[]) -> RoundRobin {
        if (members.length() == 0) {
            throw root.errors.InvalidRequest {
                provider: "roundrobin",
                status_code: null,
                detail: "RoundRobin needs at least one member",
                raw_body: null,
            };
        }
        RoundRobin {
            members: own members,
            counter: baml.sync.Mutex.new(0),
        }
    }

    implements root.Client {
        /// The member the next call goes to.
        function requested_model(self) -> string {
            if (self.members.length() == 0) {
                return "round-robin";
            }
            own idx = self.counter.with((mut cnt) -> { cnt % self.members.length() });
            self.members[idx].requested_model()
        }

        /// The member the next call goes to.
        function provider(self) -> string {
            if (self.members.length() == 0) {
                return "round-robin";
            }
            own idx = self.counter.with((mut cnt) -> { cnt % self.members.length() });
            self.members[idx].provider()
        }

        /// Rendering is deterministic and side-effect free: preview the first
        /// member rather than mutating the invocation rotation counter.
        function render(self, input: root.ModelTurnInput) -> baml.http.Request {
            {
                if (self.members.length() == 0) {
                    throw root.errors.InvalidRequest {
                        provider: "roundrobin",
                        status_code: null,
                        detail: "RoundRobin needs at least one member",
                        raw_body: null,
                    };
                }
                self.members[0].render(input)
            } catch_all (e) {
                _ => throw root.errors.normalize(own e),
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
                own index = self.counter.with((mut cnt) -> {
                    own i = cnt % self.members.length();
                    cnt = cnt + 1;
                    i
                });
                _wrapper_turn([self.members[index].invoke(input)])
            } catch_all (e) {
                _ => throw root.errors.normalize_invoke(own e),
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
                own index = self.counter.with((mut cnt) -> {
                    own i = cnt % self.members.length();
                    cnt += 1;
                    i
                });
                match (self.members[index]) {
                    borrow streaming: root.stream.StreamingClient => {
                        _relayed(streaming.invoke_stream(input), streaming)
                    },
                    borrow member: root.Client => {
                        throw root.errors.StreamingUnsupported {
                            requested_model: member.requested_model(),
                        };
                    },
                }
            } catch_all (e) {
                _ => throw root.errors.normalize_invoke(own e),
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
        own attempts: root.ModelTurn[],
    ) -> root.ModelTurn {
        if (index < self.members.length()) {
            borrow c = self.members[index];
            own result: root.ModelTurn | RetryCause = fallback_attempt(
                index,
                c.requested_model(),
                () -> root.ModelTurn { c.invoke(input) },
                $trace = _attempt_trace(),
            ) catch_all (e) {
                own cause: Retryable => {
                    if (index + 1 < self.members.length() && _may_try_again(cause)) {
                        RetryCause { cause: own cause }
                    } else {
                        throw cause;
                    }
                },
                _ => throw e,
            };
            match (own result) {
                own turn: root.ModelTurn => {
                    attempts.push(own turn);
                    _wrapper_turn(own attempts)
                },
                own retry: RetryCause => {
                    own RetryCause { cause } = retry;
                    attempts.push(_failed_attempt(c, own cause));
                    self._try(input, index + 1, own attempts)
                },
            }
        } else {
            throw root.errors.InvalidRequest {
                provider: "fallback",
                status_code: null,
                detail: "Fallback needs at least one member",
                raw_body: null,
            };
        }
    }

    implements root.Client {
        function requested_model(self) -> string {
            if (self.members.length() > 0) {
                self.members[0].requested_model()
            } else {
                "fallback"
            }
        }

        function provider(self) -> string {
            if (self.members.length() > 0) {
                self.members[0].provider()
            } else {
                "fallback"
            }
        }

        /// Rendering previews the first fallback member. It never probes later
        /// members because request construction itself must remain pure.
        function render(self, input: root.ModelTurnInput) -> baml.http.Request {
            {
                if (self.members.length() == 0) {
                    throw root.errors.InvalidRequest {
                        provider: "fallback",
                        status_code: null,
                        detail: "Fallback needs at least one member",
                        raw_body: null,
                    };
                }
                self.members[0].render(input)
            } catch_all (e) {
                _ => throw root.errors.normalize(own e),
            }
        }

        function invoke(self, input: root.ModelTurnInput) -> root.ModelTurn {
            self._try(input, 0, []) catch_all (e) {
                _ => throw root.errors.normalize_invoke(own e),
            }
        }
    }

    implements root.stream.StreamingClient {
        function invoke_stream(self, input: root.ModelTurnInput) -> root.stream.TurnStream {
            own index = baml.sync.Mutex.new(0);
            own index_for_open = index.clone();
            own index_for_advance = index.clone();
            own index_for_member = index;
            own members_for_open = self.members._slice_raw(0, self.members.length());
            own members_for_member = self.members._slice_raw(0, self.members.length());
            own members_len = self.members.length();
            own input_for_open = _clone_turn_input(input);
            own open = () -> root.stream.TurnStream
                |own members_for_open, own input_for_open, own index_for_open| {
                own current_index = index_for_open.with((mut idx) -> { idx });
                if (current_index < members_for_open.length()) {
                    match (members_for_open[current_index]) {
                        borrow streaming: root.stream.StreamingClient => {
                            own member_id = members_for_open[current_index].requested_model();
                            fallback_attempt(
                                current_index,
                                member_id,
                                () -> root.stream.TurnStream {
                                    streaming.invoke_stream(input_for_open)
                                },
                                $trace = _attempt_trace(),
                            )
                        },
                        borrow member: root.Client => {
                            throw root.errors.StreamingUnsupported {
                                requested_model: member.requested_model(),
                            };
                        },
                    }
                } else {
                    throw root.errors.InvalidRequest {
                        provider: "fallback",
                        status_code: null,
                        detail: "Fallback needs at least one member",
                        raw_body: null,
                    };
                }
            };
            own advance = (cause: Retryable) -> bool |own index_for_advance, own members_len| {
                index_for_advance.with((mut idx) -> {
                    if (idx + 1 < members_len && _may_try_again(cause)) {
                        idx += 1;
                        true
                    } else {
                        false
                    }
                })
            };
            own empty_turns: root.ModelTurn[] = [];
            own shared_turns = baml.sync.Mutex.new(own empty_turns);
            own turns_for_stream = shared_turns.clone();
            own relay = StreamRelay {
                open: own open,
                retry: own advance,
                member_info: () -> (string, string) |own members_for_member, own index_for_member| {
                    own current_index = index_for_member.with((mut idx) -> { idx });
                    if (current_index < members_for_member.length()) {
                        borrow m = members_for_member[current_index];
                        (m.provider(), m.requested_model())
                    } else {
                        baml.sys.panic("a fallback stream relayed without a member")
                    }
                },
                state: baml.sync.Mutex.new(_StreamRelayState {
                    current: null,
                    emitted: false,
                    finished: false,
                }),
                child_turns: own shared_turns,
            };
            own stream = root.stream.TurnStream.from_event_source(
                () -> |own relay| { relay.next_event() },
            );
            stream._shared_child_turns = turns_for_stream;
            stream
        }
    }
}

function _relayed(
    own stream: root.stream.TurnStream,
    member: root.Client,
) -> root.stream.TurnStream {
    own pending_stream = baml.sync.Mutex.new([own stream]);
    own provider_name = member.provider();
    own requested_name = member.requested_model();
    own empty_turns: root.ModelTurn[] = [];
    own shared_turns = baml.sync.Mutex.new(own empty_turns);
    own turns_for_stream = shared_turns.clone();
    own relay = StreamRelay {
        open: () -> root.stream.TurnStream |own pending_stream| {
            pending_stream.with((mut box) -> {
                if own s: root.stream.TurnStream = box.pop() {
                    s
                } else {
                    baml.sys.panic("a relayed stream was opened more than once")
                }
            })
        },
        retry: (cause: Retryable) -> bool { false },
        member_info: () -> (string, string) |own provider_name, own requested_name| {
            (provider_name, requested_name)
        },
        state: baml.sync.Mutex.new(_StreamRelayState {
            current: null,
            emitted: false,
            finished: false,
        }),
        child_turns: own shared_turns,
    };
    own relayed = root.stream.TurnStream.from_event_source(
        () -> |own relay| { relay.next_event() },
    );
    relayed._shared_child_turns = turns_for_stream;
    relayed
}

class _StreamRelayState {
    mut current: root.stream.TurnStream?,
    mut emitted: bool,
    mut finished: bool,
}

/// Pulls one selected stream through a reliability policy. A typed, safely
/// retryable failure or a member timeout may replace the selected stream only
/// before the first text delta has been returned. Once any delta is visible,
/// every later failure is terminal: replaying would duplicate a prefix and
/// there is no resumable-stream contract at the client boundary.
class StreamRelay {
    open: () -> root.stream.TurnStream throws root.errors.InvokeError,
    retry: (Retryable) -> bool throws root.errors.InvokeError,
    // The provider and requested_model of the member whose stream is current;
    // read before `retry` moves past it.
    member_info: () -> (string, string) throws never,
    state: baml.sync.Mutex<_StreamRelayState>,
    // Member attempts, oldest first: failed ones pushed on retry, the
    // winning member's final turn appended at terminal time. Shared via Mutex
    // with the outer TurnStream's _shared_child_turns so final_turn() surfaces
    // them.
    child_turns: baml.sync.Mutex<root.ModelTurn[]>,

    function close_current(self) -> void {
        self.state.with((mut st) -> {
            if borrow mut stream: root.stream.TurnStream = st.current {
                stream._finish();
            }
        });
    }

    function recover(self, own error: root.errors.RaisedInClient) -> void {
        match (own root.errors.normalize_invoke(own error)) {
            own cause: Retryable => {
                own (provider_name, requested_name) = (self.member_info)();
                own already_emitted = self.state.with((mut st) -> { st.emitted });
                if (!already_emitted && (self.retry)(cause)) {
                    self.child_turns.with((mut turns) -> |own cause| {
                        turns.push(_failed_attempt_info(provider_name, requested_name, own cause));
                    });
                    self.close_current();
                    self.state.with((mut st) -> {
                        st.current = null;
                    });
                } else {
                    self.close_current();
                    throw cause;
                }
            },
            own unknown_error: baml.errors.UnknownError => {
                self.close_current();
                throw unknown_error;
            },
            own compilation: reflect.errors.CompilationError => {
                self.close_current();
                throw compilation;
            },
        }
    }

    function next_event(self) -> root.stream.Event[] | root.stream.Done {
        while (true) {
            own is_finished = self.state.with((mut st) -> { st.finished });
            if (is_finished) {
                return root.stream.Done {};
            }
            own needs_open = self.state.with((mut st) -> { st.current == null });
            if (needs_open) {
                own opened: root.stream.TurnStream | StreamRelayError = (self.open)() catch_all (e) {
                    _ => StreamRelayError { error: own e },
                };
                match (own opened) {
                    own failed: StreamRelayError => {
                        own StreamRelayError { error } = failed;
                        self.recover(own error);
                        continue;
                    },
                    own stream: root.stream.TurnStream => {
                        self.state.with((mut st) -> |own stream| {
                            st.current = stream;
                        });
                    },
                }
            }
            own next: string[] | root.stream.Done | StreamRelayError = self.state.with((mut st) -> {
                if borrow mut stream: root.stream.TurnStream = st.current {
                    stream.next() catch_all (e) {
                        _ => StreamRelayError { error: own e },
                    }
                } else {
                    baml.sys.panic("StreamRelay has no current stream")
                }
            });
            match (own next) {
                own batch: string[] => {
                    // `TurnStream.next()` never returns an empty batch, and
                    // one would wrongly mark the relay as emitted.
                    if (batch.length() == 0) {
                        baml.sys.panic("StreamRelay received an empty batch");
                    }
                    self.state.with((mut st) -> {
                        st.emitted = true;
                    });
                    return batch.map((text: string) -> root.stream.Event {
                        root.stream.TextDelta { text: text }
                    });
                },
                own done: root.stream.Done => {
                    own final: root.ModelTurn | StreamRelayError = self.state.with((mut st) -> {
                        if borrow mut stream: root.stream.TurnStream = st.current {
                            stream.final_turn() catch_all (e) {
                                _ => StreamRelayError { error: own e },
                            }
                        } else {
                            baml.sys.panic("StreamRelay has no current stream")
                        }
                    });
                    match (own final) {
                        own failed: StreamRelayError => {
                            own StreamRelayError { error } = failed;
                            self.recover(own error);
                            continue;
                        },
                        own turn: root.ModelTurn => {
                            self.state.with((mut st) -> {
                                st.finished = true;
                            });
                            own stop_reason = turn.stop_reason;
                            self.child_turns.with((mut turns) -> |own turn| {
                                turns.push(own turn);
                            });
                            own terminal: root.stream.Event[] = [
                                root.stream.TurnMeta {
                                    stop_reason: stop_reason,
                                    usage: null,
                                },
                                root.stream.TurnDone {},
                            ];
                            return terminal;
                        },
                    }
                },
                own failed: StreamRelayError => {
                    own StreamRelayError { error } = failed;
                    self.recover(own error);
                    continue;
                },
            }
        }
    }
}

class StreamRelayError {
    error: root.errors.RaisedInClient,
}

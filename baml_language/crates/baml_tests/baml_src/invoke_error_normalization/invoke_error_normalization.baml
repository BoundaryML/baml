function normalized_kind(own error: ai.errors.RaisedInClient) -> string {
    match (ai.errors.normalize_invoke(own error)) {
        borrow timeout: baml.errors.Timeout => {
            `Timeout:${timeout.message}:${timeout.duration?.to_milliseconds() ?? -1n}`
        },
        borrow network: ai.errors.NetworkFailure => `NetworkFailure:${network.detail}`,
        borrow unknown_error: baml.errors.UnknownError => {
            `UnknownError:${unknown_error.message.join("|")}`
        },
        _ => "other",
    }
}

function TimeoutSpec_spec() -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "TimeoutSpec",
        target_function: TimeoutSpec,
        args: {},
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`Return one string. ${ctx.output_format()}`,
    }
}

function TimeoutSpec(
    own client: ai.Client? = null,
    own on_event: ((ai.events.Event) -> void)? = null,
) -> string {
    TimeoutSpec_spec().call(client = own client, on_event = own on_event)
}

class TimeoutInvocationProbe {
    count: baml.sync.Mutex<int>,

    function new() -> TimeoutInvocationProbe throws never {
        TimeoutInvocationProbe {
            count: baml.sync.Mutex.new(0),
        }
    }

    function clone(self) -> TimeoutInvocationProbe throws never {
        TimeoutInvocationProbe {
            count: self.count.clone(),
        }
    }

    function inc(self) -> void throws never {
        self.count.with((c) -> {
            c += 1;
        })
    }

    function get(self) -> int throws never {
        self.count.with((c) -> { c })
    }
}

class TimeoutInvokeClient {
    timeout: baml.errors.Timeout,
    probe: TimeoutInvocationProbe,

    implements ai.Client {
        function requested_model(self) -> string {
            "timeout-provider"
        }
        function provider(self) -> string {
            "test"
        }

        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            borrow _ = input;
            baml.http.Request {
                method: "POST",
                url: "https://example.invalid/timeout",
                headers: {},
                body: "{}",
            }
        }

        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            borrow _ = input;
            self.probe.inc();
            throw ai.errors.normalize_invoke(self.timeout.clone());
        }
    }
}

function timeout_input() -> ai.ModelTurnInput {
    own spec = TimeoutSpec_spec();
    own journal = ai.Journal.new(spec);
    own toolbox = spec.tools();
    own output_type = spec.output_type();
    own ai.FunctionSpec<string> { prompt_template } = spec;
    ai.ModelTurnInput {
        prompt: own prompt_template,
        journal: own journal,
        toolbox: own toolbox,
        output_type: own output_type,
    }
}

function capture_client_timeout(client: ai.Client) -> unknown {
    client.invoke(timeout_input()) catch_all (e) {
        _ => e,
    }
}

function capture_agent_timeout(own client: ai.Client) -> unknown {
    ai.Agent.new(client = own client).run(TimeoutSpec_spec()) catch_all (e) {
        _ => e,
    }
}

function timeout_detail(error: unknown) -> string {
    match (error) {
        borrow timeout: baml.errors.Timeout =>
            `${timeout.message}:${timeout.duration?.to_milliseconds() ?? -1n}`,
        _ => `unexpected:${error.to_string()}`,
    }
}

test "normalize_invoke_preserves_timeout_identity" {
    own original = baml.errors.Timeout {
        message: "before",
        duration: baml.time.Duration.from_milliseconds(10),
        timeout_type: "timeout",
    };
    own normalized = ai.errors.normalize_invoke(own original);
    assert.equal(normalized_kind(own normalized), "Timeout:before:10")
}

test "normalize_invoke_preserves_failure_identity" {
    own original = ai.errors.NetworkFailure {
        status_code: null,
        provider: "test",
        detail: "before",
        raw_body: null,
    };
    own normalized = ai.errors.normalize_invoke(own original);
    assert.equal(normalized_kind(own normalized), "NetworkFailure:before")
}

test "normalize_invoke_preserves_unknown_error_identity" {
    own payload = baml.sync.Mutex.new("payload");
    own original = baml.errors.UnknownError {
        data: payload.clone(),
        message: ["before"],
    };
    own normalized = ai.errors.normalize_invoke(own original);
    match (own normalized) {
        own u: baml.errors.UnknownError => {
            if borrow p: baml.sync.Mutex<string> = u.data {
                p.with((s) -> {
                    s = "after";
                })
            }
            payload.with((s) -> {
                assert.equal(s, "after");
            });
            assert.equal(normalized_kind(own u), "UnknownError:before")
        },
        _ => assert.is_true(false),
    }
}

// Raw infrastructure types are CLASSIFIED into typed failures, never wrapped
// in UnknownError: a config bug arrives as InvalidRequest with the message
// preserved in `detail`.
test "normalize_invoke_classifies_config_errors" {
    own original = baml.errors.InvalidArgument { message: "invalid" };
    own normalized = ai.errors.normalize_invoke(own original);
    match (normalized) {
        borrow invalid: ai.errors.InvalidRequest => {
            assert.equal(invalid.provider, "client");
            assert.equal(invalid.detail, "invalid")
        },
        _ => assert.is_true(false),
    }
}

test "Client and Agent preserve typed timeout" {
    own timeout = baml.errors.Timeout {
        message: "deadline elapsed",
        duration: baml.time.Duration.from_milliseconds(30000),
        timeout_type: "timeout",
    };
    own direct_probe = TimeoutInvocationProbe.new();
    own direct = TimeoutInvokeClient {
        timeout: timeout.clone(),
        probe: direct_probe.clone(),
    };
    own direct_error = capture_client_timeout(direct);
    own agent_probe = TimeoutInvocationProbe.new();
    own agent_client = TimeoutInvokeClient {
        timeout: own timeout,
        probe: agent_probe.clone(),
    };
    own agent_error = capture_agent_timeout(own agent_client);

    assert.equal(timeout_detail(direct_error), "deadline elapsed:30000");
    assert.equal(timeout_detail(agent_error), "deadline elapsed:30000");
    assert.equal(direct_probe.get(), 1);
    assert.equal(agent_probe.get(), 1)
}

// A member's own deadline (its request timeout, a first-token timeout, or a
// `with_timeout` the member applies itself) is a failed attempt, like a safe
// transport failure: Retry tries again and Fallback moves to the next member.
// When nothing is left, the caller still receives the original typed Timeout.
test "non-stream composed clients exhaust member timeouts and keep the type" {
    own retry_probe = TimeoutInvocationProbe.new();
    own retry_inner = TimeoutInvokeClient {
        timeout: baml.errors.Timeout {
            message: "retry-timeout",
            duration: baml.time.Duration.from_milliseconds(100),
            timeout_type: "timeout",
        },
        probe: retry_probe.clone(),
    };
    own retry = ai.clients.Retry.new(
        own retry_inner,
        max_attempts = 3,
        backoff = ai.clients.Backoff.new(initial_ms = 0, max_ms = 0),
    );
    own retry_error = capture_client_timeout(retry);

    own round_robin_probe = TimeoutInvocationProbe.new();
    own round_robin_inner = TimeoutInvokeClient {
        timeout: baml.errors.Timeout {
            message: "round-robin-timeout",
            duration: baml.time.Duration.from_milliseconds(200),
            timeout_type: "timeout",
        },
        probe: round_robin_probe.clone(),
    };
    own round_robin = ai.clients.RoundRobin.new([round_robin_inner]);
    own round_robin_error = capture_client_timeout(round_robin);

    own fallback_probe = TimeoutInvocationProbe.new();
    own fallback_inner = TimeoutInvokeClient {
        timeout: baml.errors.Timeout {
            message: "fallback-timeout",
            duration: baml.time.Duration.from_milliseconds(300),
            timeout_type: "timeout",
        },
        probe: fallback_probe.clone(),
    };
    own backup_probe = TimeoutInvocationProbe.new();
    own backup = TimeoutInvokeClient {
        timeout: baml.errors.Timeout {
            message: "backup-timeout",
            duration: baml.time.Duration.from_milliseconds(400),
            timeout_type: "timeout",
        },
        probe: backup_probe.clone(),
    };
    own fallback = ai.clients.Fallback {
        members: [fallback_inner, backup],
    };
    own fallback_error = capture_client_timeout(fallback);

    assert.equal(timeout_detail(retry_error), "retry-timeout:100");
    assert.equal(timeout_detail(round_robin_error), "round-robin-timeout:200");
    assert.equal(timeout_detail(fallback_error), "backup-timeout:400");
    assert.equal(retry_probe.get(), 3);
    assert.equal(round_robin_probe.get(), 1);
    assert.equal(fallback_probe.get(), 1);
    assert.equal(backup_probe.get(), 1)
}

// Times out on its first `timeouts` invocations, then answers.
class FlakyTimeoutClient {
    client_id: string,
    timeouts: int,
    probe: TimeoutInvocationProbe,

    implements ai.Client {
        function requested_model(self) -> string {
            self.client_id
        }
        function provider(self) -> string {
            "test"
        }

        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            borrow _ = input;
            baml.http.Request {
                method: "POST",
                url: `https://example.invalid/${self.client_id}`,
                headers: {},
                body: "{}",
            }
        }

        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            borrow _ = input;
            self.probe.inc();
            if (self.probe.get() <= self.timeouts) {
                throw baml.errors.Timeout {
                    message: `${self.client_id} timed out`,
                    duration: baml.time.Duration.from_milliseconds(100),
                    timeout_type: "timeout",
                };
            }
            ai.ModelTurn {
                child_turns: [],
                calls: [],
                content: [
                    ai.content.Text {
                        text: `answer from ${self.client_id}`,
                    },
                ],
                stop_reason: ai.content.StopReason.Complete,
            }
        }
    }
}

function failed_leg_names(turn: ai.ModelTurn) -> string {
    turn.child_turns
        .filter((attempt) -> { attempt.error != null })
        .map((attempt) -> { attempt.requested_model ?? "-" })
        .join(",")
}

test "Fallback moves past a timed-out member to the next one" {
    own slow_probe = TimeoutInvocationProbe.new();
    own slow = FlakyTimeoutClient {
        client_id: "slow",
        timeouts: 1,
        probe: slow_probe.clone(),
    };
    own backup_probe = TimeoutInvocationProbe.new();
    own backup = FlakyTimeoutClient {
        client_id: "backup",
        timeouts: 0,
        probe: backup_probe.clone(),
    };
    own fallback = ai.clients.Fallback {
        members: [slow, backup],
    };

    own turn = fallback.invoke(timeout_input());

    assert.equal(turn.terminal_text(), "answer from backup");
    assert.equal(failed_leg_names(turn), "slow");
    assert.equal(slow_probe.get(), 1);
    assert.equal(backup_probe.get(), 1)
}

test "Retry retries a timed-out attempt until one answers" {
    own probe = TimeoutInvocationProbe.new();
    own flaky = FlakyTimeoutClient {
        client_id: "flaky",
        timeouts: 2,
        probe: probe.clone(),
    };
    own retry = ai.clients.Retry.new(
        own flaky,
        max_attempts = 3,
        backoff = ai.clients.Backoff.new(initial_ms = 0, max_ms = 0),
    );

    own turn = retry.invoke(timeout_input());

    assert.equal(turn.terminal_text(), "answer from flaky");
    assert.equal(failed_leg_names(turn), "flaky,flaky");
    assert.equal(probe.get(), 3)
}

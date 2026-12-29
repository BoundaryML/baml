// The Runner interface, the loop building blocks, and the default Agent
// runner. The runner owns the loop: tool execution, correlation, budgets,
// journal writes, and the typed parse of the final output.
// Mirrors _planv2/pages/02_guides/02_specs_and_runners/02_the_default_runner.md.

interface Runner {
    /// The error surface of this runner (`never` if the runner cannot throw).
    type Error = never;

    /// Execute one spec to completion. `Out` lives on the method and is
    /// inferred from the spec argument, so no call site needs to name it.
    function run<Out>(self, spec: FunctionSpec<Out>) -> RunResult<Out> throws Self.Error;
}

class RunResult<Out> {
    value: Out,
    journal: Journal,
    // The usage of every model call the run made, summed per model.
    usage: root.events.ModelUsage[],
}

/// (internal) How far `on_event` has read a journal: the count of entries it was
/// given. One count for a run, so each event is delivered one time.
class _Delivered {
    count: int,
}

/// (internal) A turn `Agent._attempt_turn` accepted. When parsing its terminal
/// text is what accepted it, `text_output` holds that parse, so `Agent.run`
/// does not parse the same text a second time.
type _AcceptedTurn = (ModelTurn, ParsedOutput?);

/// The default runner. A spec-mode LLM function's direct call runs
/// `Agent.new(client = client).run(Fn@spec(...)).value`; construct it
/// yourself to set the other fields (`$` call-site parameters are a future
/// phase).
///
/// The class itself is not generic: none of its configuration involves the
/// output type. `Out` lives on `run`, where it is inferred from the spec
/// argument, so no call site needs to name it.
///
/// By default (`schema_attempts = 1`) a complete reply that does not fit the
/// output type throws `errors.ParseFailed` carrying that reply, so a direct
/// call makes one request. `schema_attempts = 2` or more opts in to
/// correction re-asks.
///
/// `on_event` gets every event of the run's journal, in journal order, one
/// time each. A run that ends with an error has delivered everything it
/// recorded before the error leaves `run`: the reply that did not parse (and
/// every repair attempt before it), the turn the model cut short, the refusal,
/// the tool failure. No event stands for the failure itself: a good run ends
/// with `FinalProduced`, a failed one with the error.
class Agent {
    max_steps: int,
    // Total model invocations allowed for one schema candidate. The default,
    // 1, makes one request and throws `ParseFailed` with that reply when it
    // does not parse. Set 2 or more to re-ask with a correction before giving
    // up.
    schema_attempts: int,
    client: Client?,
    tool_errors: root.tools.ErrorMode,
    on_event: ((root.events.Event) -> void throws never)?,

    function new(
        max_steps: int = 12,
        schema_attempts: int = 1,
        client: Client? = null,
        tool_errors: root.tools.ErrorMode = root.tools.ErrorMode.Report,
        on_event: ((root.events.Event) -> void)? = null,
    ) -> Agent {
        if (schema_attempts < 1) {
            throw baml.errors.InvalidArgument {
                message: "Agent schema_attempts must be at least 1",
            };
        }
        Agent {
            max_steps: max_steps,
            schema_attempts: schema_attempts,
            client: client.clone(),
            tool_errors: tool_errors,
            on_event: root.events.guard(on_event),
        }
    }

    function _validated_schema_attempts(self) -> int {
        if (self.schema_attempts < 1) {
            throw baml.errors.InvalidArgument {
                message: "Agent schema_attempts must be at least 1",
            };
        }
        self.schema_attempts
    }

    /// (internal) Execute one call: validate, dispatch, append the correlated result.
    /// A Raise-mode failure throws ToolFailedError after ToolFailed lands.
    function _run_one_tool(
        self,
        tb: root.tools.Toolbox,
        call: root.content.ToolUse,
        recorded: baml.sync.Mutex<root.events.Event[]>,
    ) -> void {
        match (tb.get(call.name)) {
            let t: root.tools.Tool => {
                let outcome: string? = t.call(call.args) catch_all (e) {
                    _ => {
                        let msg = e.to_string();
                        recorded.with((mut events: root.events.Event[]) -> void throws never {
                            events.push(root.events.ToolFailed {
                                id: call.id,
                                message: msg,
                            });
                        });
                        // the per-tool setting wins; null inherits the run's mode
                        if ((t.on_error ?? self.tool_errors) == root.tools.ErrorMode.Raise) {
                            let classified = match (e) {
                                let f: root.errors.Failure => f.clone(),
                                _ => null,
                            };
                            throw root.errors.ToolFailedError {
                                id: call.id,
                                name: call.name,
                                message: msg,
                                cause: classified,
                            };
                        } else {
                            null
                        }
                    },
                };
                if let output: string = outcome {
                    recorded.with((mut events: root.events.Event[]) -> void throws never {
                        events.push(root.events.ToolCompleted.new(call.id, output));
                    });
                }
                null
            },
            null => {
                recorded.with((mut events: root.events.Event[]) -> void throws never {
                    events.push(root.events.ToolFailed {
                        id: call.id,
                        message: `tool is not in the active toolbox: ${call.name}`,
                    });
                });
                null
            },
        }
    }

    /// (internal) Does this turn carry content a media-shaped `Out` can be built from?
    /// Mirrors the `Ok(None)` condition of sys_llm's
    /// `parse_llm_output_for_target`: nothing to build from means fall back to
    /// the ordinary text parse. Always false when `Out` holds no media.
    function _has_media_output<Out>(self, turn: ModelTurn) -> bool {
        let shape = root.internal._media_shape(reflect.Type.of<Out>());
        let form = shape.split(":").at(0) ?? "";
        if (form == "") {
            return false;
        }
        if (form == "mixed" || form == "mixedlist") {
            return root.internal._media_mixed_parts(turn).length() > 0;
        }
        root.internal
            ._media_of_kind(turn, shape.split(":").at(1) ?? "")
            .length()
            > 0
    }

    /// (internal) Build a media-shaped `Out` from the turn's content blocks. Only called
    /// when `_has_media_output` holds; the shape-specific errors below are the
    /// ported sys_llm messages, thrown after the turn is already on the record.
    function _media_value<Out>(self, turn: ModelTurn, provider: string) -> Out {
        let t = reflect.Type.of<Out>();
        let shape = root.internal._media_shape(t);
        let form = shape.split(":").at(0) ?? "";
        let kind = shape.split(":").at(1) ?? "";
        let payload = match (form) {
            "mixedlist" => {
                let items: baml.json.json = root.internal._media_mixed_parts(turn);
                items
            },
            "mixed" => {
                let items = root.internal._media_mixed_parts(turn);
                if (items.length() == 1) {
                    let only: baml.json.json = null;
                    for (let i in items) {
                        only = i;
                    }
                    only
                } else if (root.internal._media_all_text(items)) {
                    // several plain text parts collapse into one string
                    root.internal._media_join_text(items)
                } else {
                    throw root.errors.ParseFailed {
                        provider: provider,
                        raw_output: `Expected one text or image output for ${t.to_string()}, got ${items.length()} parts. Use (image | string)[] to preserve mixed outputs.`,
                    };
                }
            },
            "list" => {
                root.internal._media_reject_mixed(turn, kind, provider);
                let items: baml.json.json = root.internal._media_of_kind(turn, kind);
                items
            },
            _ => {
                let parts = root.internal._media_of_kind(turn, kind);
                root.internal._media_reject_mixed(turn, kind, provider);
                if (parts.length() != 1) {
                    throw root.errors.ParseFailed {
                        provider: provider,
                        raw_output: if (form == "one") {
                            `Expected exactly one ${kind} output, got ${parts.length()}. Use ${kind}[] for multiple outputs.`
                        } else {
                            `Expected zero or one ${kind} output for ${t.to_string()}, got ${parts.length()}. Use ${kind}[] for multiple outputs.`
                        },
                    };
                }
                let only: baml.json.json = null;
                for (let p in parts) {
                    only = p;
                }
                only
            },
        };
        baml.json.to<Out>(payload) catch_all (e) {
            _ => {
                throw root.errors.ParseFailed {
                    provider: provider,
                    raw_output: `the ${kind} output did not fit ${t.to_string()}: ${e.to_string()}`,
                };
            },
        }
    }

    /// (internal) Whether the turn answers with an `Out` without parsing its
    /// text: the provider-decoded output decides, or the turn's media does.
    /// `null` when only parsing the terminal text can tell.
    function _fits_without_text<Out>(self, turn: ModelTurn) -> bool? {
        if let parsed: ParsedOutput = turn.parsed_output {
            return match (parsed.value) {
                let value: Out => true,
                _ => false,
            };
        }
        // A media-shaped `Out` is satisfied by the turn's blocks. When the turn
        // carries NONE, this falls through to the ordinary text parse rather
        // than declaring failure — that is sys_llm's `Ok(None)` -> SAP path
        // (`lib.rs:594-645`), and SAP is what turns a media-less answer into
        // `null` for `image?` and `[]` for `image[]`. Short-circuiting to
        // `false` here made those shapes unrepresentable: the runner re-asked
        // and then raised ParseFailed on a perfectly valid absence. Only a
        // required `image` genuinely fails the text parse.
        if (self._has_media_output<Out>(turn)) {
            return true;
        }
        null
    }

    /// (internal) The terminal text parsed into an `Out`, or `null` when it does
    /// not parse.
    function _parse_text<Out>(self, candidate: string) -> ParsedOutput? {
        let value = sap.parse<Out>(candidate) catch_all (e) {
            _ => {
                return null;
            },
        };
        ParsedOutput { value: value }
    }

    /// (internal) One accepted model turn, with the within-turn repair loop: when a
    /// Complete turn's candidate does not parse, commit the failed turn and a
    /// correction request as ordinary events and invoke again, under the
    /// `schema_attempts` budget (1 by default, which never re-asks).
    /// Everything that happened is on the record; a repair attempt does not
    /// consume a step. Token usage of every attempt is added to `total`.
    function _attempt_turn<Out>(
        self,
        c: Client,
        spec: FunctionSpec<Out>,
        mut j: Journal,
        mut total: root.events.ModelUsage[],
        attempts_left: int,
    ) -> _AcceptedTurn {
        let turn = c.invoke(ModelTurnInput {
            prompt: spec.prompt_template,
            journal: j.clone(),
            toolbox: spec.tools(),
            output_type: spec.output_type(),
        });
        let calls = turn.all_calls();
        root.events.merge_usage(mut total, root.events.call_usage(calls));
        let provider = turn.resolved_model?.provider ?? "unknown";
        // every attempt commits: the journal is the complete record
        let batch: root.events.Event[] = [
            root.events.AssistantMessage {
                content: turn.content.clone(),
                resolved_model: turn.resolved_model.clone(),
                requested_model: turn.requested_model,
            },
        ];
        // wire records ride the journal, oldest first
        for (let call in calls) {
            batch.push(move call);
        }
        for (let u in turn.tool_uses()) {
            batch.push(root.events.ToolRequested {
                id: u.id,
                name: u.name,
                args: u.args,
            });
        }
        let candidate = turn.terminal_text() ?? "";
        let text_output: ParsedOutput? = null;
        let accepted = if (
            turn.tool_uses().length() > 0
                || turn.stop_reason == root.content.StopReason.MaxTokens
                || turn.stop_reason == root.content.StopReason.Refused
        ) {
            true
        } else {
            match (self._fits_without_text<Out>(turn)) {
                let fits: bool => fits,
                null => {
                    text_output = self._parse_text<Out>(candidate);
                    text_output != null
                },
            }
        };
        if (accepted) {
            j.append_all(batch);
            // terminal wire outcomes are thrown here, with the turn on the record
            match (turn.stop_reason) {
                root.content.StopReason.MaxTokens => {
                    throw root.errors.FinishReasonError {
                        provider: provider,
                        finish_reason: turn.stop_reason,
                        raw_output: candidate,
                    };
                },
                root.content.StopReason.Refused => {
                    throw root.errors.Refused {
                        provider: provider,
                        reason: "the model declined to answer",
                        raw_body: null,
                    };
                },
                _ => null,
            };
            (turn, text_output)
        } else if (attempts_left > 1) {
            batch.push(root.events.UserMessage.new(
                "The reply did not match the required schema. Answer again with only the corrected value.",
            ));
            j.append_all(batch);
            self._attempt_turn<Out>(c, spec, mut j, mut total, attempts_left - 1)
        } else {
            j.append_all(batch);
            throw root.errors.ParseFailed {
                provider: provider,
                raw_output: candidate,
            };
        }
    }

    /// (internal) Give `on_event` the events appended since the last delivery, in
    /// journal order.
    function _deliver(self, j: Journal, mut delivered: _Delivered) -> void {
        let entries = j.entries();
        if let cb: (root.events.Event) -> void throws never = self.on_event {
            let i = delivered.count;
            while (i < entries.length()) {
                if let e: root.events.Event = entries.at(i) {
                    cb(e);
                }
                i = i + 1;
            }
        }
        delivered.count = entries.length();
    }

    /// (internal) The loop of `run`: turns, tool calls and the final value. It
    /// delivers events as it goes; an error it throws can leave events on the
    /// record that it did not deliver, and `run` delivers those.
    function _run_steps<Out>(
        self,
        selected: Client,
        spec: FunctionSpec<Out>,
        mut j: Journal,
        mut delivered: _Delivered,
        schema_attempts: int,
    ) -> RunResult<Out> {
        let steps = 0;
        let total: root.events.ModelUsage[] = [];
        // the futility breaker: identical repeated failures stop the run
        let fail_counts: map<string, int> = {};
        while (steps < self.max_steps) {
            // Repair re-asks happen inside the step and share this total
            // schema-attempt budget.
            let (let turn, let text_output) =
                self._attempt_turn<Out>(selected, spec, mut j, mut total, schema_attempts);
            steps = steps + 1;
            self._deliver(j, mut delivered);
            let calls = turn.tool_uses();
            if (calls.length() > 0) {
                let before = j.entries().length();
                // execute concurrently; each call records its correlated result
                let tool_events = baml.sync.Mutex.new<root.events.Event[]>([]);
                let futures = calls.map((call) -> {
                    spawn {
                        self._run_one_tool(spec.tools(), call, tool_events)
                    }
                });
                let _ = await baml.future.all(futures) catch_all (e) {
                    _ => {
                        j.append_all(tool_events.replace([]));
                        throw e;
                    },
                };
                j.append_all(tool_events.replace([]));
                self._deliver(j, mut delivered);
                // Reporting a failure lets the model adapt; repeating the
                // IDENTICAL failing call is futile, and each step can be
                // expensive. Three identical failures end the run.
                let entries = j.entries();
                let i = before;
                while (i < entries.length()) {
                    if let f: root.events.ToolFailed = entries.at(i) {
                        let failed_call =
                            calls.find((one: root.content.ToolUse) -> { one.id == f.id });
                        if let known: root.content.ToolUse = failed_call {
                            let key = `${known.name}|${f.message}`;
                            let n = (fail_counts.get(key) ?? 0) + 1;
                            let _ = fail_counts.set(key, n);
                            if (n >= 3) {
                                throw root.errors.ToolFailedError {
                                    id: known.id,
                                    name: known.name,
                                    message: `the same tool call failed ${n} times; stopping the run: ${f.message}`,
                                    cause: null,
                                };
                            }
                        }
                    }
                    i = i + 1;
                }
            } else {
                let candidate = turn.terminal_text() ?? "";
                // `_attempt_turn` accepted this turn for exactly one of three
                // reasons: the provider decoded the output, the terminal text
                // parsed (it kept that value), or the turn carries the media
                // a media-shaped Out is built from. A media Out the turn
                // produced no media for went through the text parse, which is
                // how absence is expressed (`_fits_without_text`).
                let provider = turn.resolved_model?.provider ?? "unknown";
                let value = if let parsed: ParsedOutput = turn.parsed_output ?? text_output {
                    let typed: Out = parsed.value else {
                        throw root.errors.ParseFailed {
                            provider: provider,
                            raw_output: candidate,
                        };
                    };
                    typed
                } else {
                    self._media_value<Out>(turn, provider)
                };
                let value_json = baml.json.stringify(value) catch_all (e) {
                    _ => {
                        throw baml.errors.UnknownError.with_message<never>(
                            e,
                            "final value serialization failed",
                        );
                    },
                };
                j.append_all([
                    root.events.FinalProduced {
                        value_json: value_json,
                    },
                ]);
                self._deliver(j, mut delivered);
                return RunResult {
                    value: value,
                    journal: j.clone(),
                    usage: total,
                };
            }
        }
        throw root.errors.StepBudgetExceeded { steps: steps };
    }

    implements Runner {
        // Cancellation is absent for the same reason it is absent from
        // `ai.errors.InvokeError`: a panic unwinds past the error channel
        // rather than travelling in it.
        type Error = baml.errors.InvalidArgument
            | baml.errors.Timeout
            | baml.errors.UnknownError
            | reflect.errors.CompilationError
            | root.errors.Failure;

        //baml:trace_passthrough
        function run<Out>(self, spec: FunctionSpec<Out>) -> RunResult<Out> {
            let selected = self.client ?? spec.default_client;
            let inputs: map<string, unknown> = {};
            let arguments = spec.arguments();
            for (let (let key, let entry_value) in arguments.entries()) {
                inputs[key] = entry_value;
            }
            inputs["client"] = selected.clone();
            inputs["on_event"] = self.on_event;
            let span = trace._create_span(
                spec.target(),
                inputs = inputs,
                config = trace._passthrough(),
            ) catch_all (e) {
                _ => {
                    throw baml.errors.UnknownError.with_message<never>(
                        e,
                        "could not start agent span",
                    );
                },
            };
            span.run(() -> {
                let schema_attempts = self._validated_schema_attempts();
                let j = Journal.new(spec);
                let delivered = _Delivered { count: 0 };
                self._deliver(j, mut delivered);
                let result = self
                    ._run_steps<Out>(selected, spec, mut j, mut delivered, schema_attempts) catch_all (e) {
                        _ => {
                            // A turn is on the record before it is judged, so the turn
                            // that ends the run with an error is in the journal: the
                            // reply that did not parse and the repair attempts before
                            // it, the cut-short turn, the refusal, the failed tool.
                            // Every error passes here, and the listener gets what the
                            // journal holds before the error propagates.
                            self._deliver(j, mut delivered);
                            throw e;
                        },
                    };
                span.finish(result.value);
                result
            }) catch_all_panics (e, context) {
                let e: trace.SpanError => {
                    let error = baml.errors.UnknownError.with_message<never>(
                        e,
                        "could not enter agent span",
                    );
                    span.fail_with_context(error, context);
                    throw error;
                },
                _ => {
                    span.fail_with_context(e, context);
                    throw e;
                },
            }
        }
    }
}

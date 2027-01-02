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
    usage: root.events.ModelUsage[],
}

class _Delivered {
    mut count: int,
}

type _AcceptedTurn = (ModelTurn, ParsedOutput?);

/// The default runner. `FunctionSpec.call` runs
/// `Agent.new(client = client).run(spec).value`; construct it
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
    schema_attempts: int,
    client: Client?,
    tool_errors: root.tools.ErrorMode,
    on_event: ((root.events.Event) -> void throws never)?,

    function new(
        max_steps: int = 12,
        schema_attempts: int = 1,
        own client: Client? = null,
        tool_errors: root.tools.ErrorMode = root.tools.ErrorMode.Report,
        own on_event: ((root.events.Event) -> void)? = null,
    ) -> Agent {
        if (schema_attempts < 1) {
            throw baml.errors.InvalidArgument {
                message: "Agent schema_attempts must be at least 1",
            };
        }
        Agent {
            max_steps: max_steps,
            schema_attempts: schema_attempts,
            client: own client,
            tool_errors: tool_errors,
            on_event: root.events.guard(own on_event),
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

    function _run_one_tool(
        self,
        tb: root.tools.Toolbox,
        call: root.content.ToolUse,
        events: baml.sync.Mutex<root.events.Event[]>,
    ) -> void {
        match (tb.get(call.name)) {
            borrow t: root.tools.Tool => {
                own outcome: string? = t.call(own baml.internal.clone_unknown_map(call.args)) catch_all (e) {
                    _ => {
                        own err_msg = e.to_string();
                        events.with((mut recorded) -> {
                            recorded.push(root.events.ToolFailed {
                                id: call.id,
                                message: err_msg,
                            });
                        });
                        if ((t.on_error ?? self.tool_errors) == root.tools.ErrorMode.Raise) {
                            own classified = match (own e) {
                                own f: root.errors.Failure => f,
                                _ => null,
                            };
                            throw root.errors.ToolFailedError {
                                id: call.id,
                                name: call.name,
                                message: err_msg,
                                cause: own classified,
                            };
                        } else {
                            null
                        }
                    },
                };
                if own output: string = outcome {
                    events.with((mut recorded) -> {
                        recorded.push(root.events.ToolCompleted.new(call.id, output));
                    });
                }
                null
            },
            null => {
                events.with((mut recorded) -> {
                    recorded.push(root.events.ToolFailed {
                        id: call.id,
                        message: `tool is not in the active toolbox: ${call.name}`,
                    });
                });
                null
            },
        }
    }

    function _has_media_output<Out>(self, turn: ModelTurn) -> bool {
        own shape = root.internal._media_shape(reflect.Type.of<Out>());
        own form = shape.split(":").at(0) ?? "";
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

    function _media_value<Out>(self, turn: ModelTurn, provider: string) -> Out {
        own t = reflect.Type.of<Out>();
        own shape = root.internal._media_shape(t);
        own form = shape.split(":").at(0) ?? "";
        own kind = shape.split(":").at(1) ?? "";
        own payload: baml.json.json = match (form) {
            "mixedlist" => {
                own items: baml.json.json = root.internal._media_mixed_parts(turn);
                items
            },
            "mixed" => {
                own items = root.internal._media_mixed_parts(turn);
                if (items.length() == 1) {
                    own only: baml.json.json = null;
                    for (own i in items) {
                        only = i;
                    }
                    only
                } else if (root.internal._media_all_text(items)) {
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
                own items: baml.json.json = root.internal._media_of_kind(turn, kind);
                items
            },
            _ => {
                own parts = root.internal._media_of_kind(turn, kind);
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
                own only: baml.json.json = null;
                for (own p in parts) {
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

    function _fits_without_text<Out>(self, turn: ModelTurn) -> bool? {
        if borrow parsed: ParsedOutput = turn.parsed_output {
            return match (parsed.value) {
                borrow value: Out => true,
                _ => false,
            };
        }
        if (self._has_media_output<Out>(turn)) {
            return true;
        }
        null
    }

    function _parse_text<Out>(self, candidate: string) -> ParsedOutput? {
        own value = sap.parse<Out>(candidate) catch_all (e) {
            _ => {
                return null;
            },
        };
        ParsedOutput { value: own value }
    }

    function _attempt_turn<Out>(
        self,
        c: Client,
        spec: FunctionSpec<Out>,
        mut j: Journal,
        mut total: root.events.ModelUsage[],
        attempts_left: int,
    ) -> _AcceptedTurn {
        borrow input = ModelTurnInput {
            prompt: spec.prompt_template,
            journal: j,
            toolbox: spec.toolbox,
            output_type: spec.output_type(),
        };
        own turn = c.invoke(input);
        own calls = turn.all_calls();
        root.events.merge_usage(mut total, root.events.call_usage(calls));
        own provider = turn.resolved_model?.provider ?? "unknown";
        own resolved_copy: root.events.ModelKey? =
            if borrow rm: root.events.ModelKey = turn.resolved_model {
                rm.clone()
            } else {
                null
            };
        own batch: root.events.Event[] = [
            root.events.AssistantMessage {
                content: turn.content.clone(),
                resolved_model: own resolved_copy,
                requested_model: turn.requested_model,
            },
        ];
        for (own call in calls) {
            batch.push(own call);
        }
        for (own u in turn.tool_uses()) {
            own root.content.ToolUse { id, name, args } = u;
            batch.push(root.events.ToolRequested {
                id: id,
                name: name,
                args: own args,
            });
        }
        own candidate = turn.terminal_text() ?? "";
        own text_output: ParsedOutput? = null;
        own accepted = if (
            turn.tool_uses().length() > 0
                || turn.stop_reason == root.content.StopReason.MaxTokens
                || turn.stop_reason == root.content.StopReason.Refused
        ) {
            true
        } else {
            match (self._fits_without_text<Out>(turn)) {
                borrow fits: bool => fits,
                null => {
                    text_output = self._parse_text<Out>(candidate);
                    text_output != null
                },
            }
        };
        if (accepted) {
            j.append_all(own batch);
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
            j.append_all(own batch);
            self._attempt_turn<Out>(c, spec, mut j, mut total, attempts_left - 1)
        } else {
            j.append_all(own batch);
            throw root.errors.ParseFailed {
                provider: provider,
                raw_output: candidate,
            };
        }
    }

    function _deliver(self, j: Journal, mut delivered: _Delivered) -> void {
        borrow entries = j.entries();
        if borrow cb: (root.events.Event) -> void throws never = self.on_event {
            own i = delivered.count;
            while (i < entries.length()) {
                cb(entries[i]);
                i = i + 1;
            }
        }
        delivered.count = entries.length();
    }

    function _run_steps<Out>(
        self,
        selected: Client,
        spec: FunctionSpec<Out>,
        mut j: Journal,
        mut delivered: _Delivered,
        schema_attempts: int,
    ) -> (Out, root.events.ModelUsage[]) {
        own steps = 0;
        own total: root.events.ModelUsage[] = [];
        own fail_counts: map<string, int> = {};
        while (steps < self.max_steps) {
            own (turn, text_output) =
                self._attempt_turn<Out>(selected, spec, mut j, mut total, schema_attempts);
            steps = steps + 1;
            self._deliver(j, mut delivered);
            own calls = turn.tool_uses();
            if (calls.length() > 0) {
                own before = j.entries().length();
                own empty_events: root.events.Event[] = [];
                own shared_events = baml.sync.Mutex.new(own empty_events);
                own tb = spec.tools();
                {
                    scope {
                        own futures: baml.future.Future<void, root.errors.ToolFailedError>[] = [];
                        for (borrow call in calls) {
                            own call_copy = call.clone();
                            own events_handle = shared_events.clone();
                            futures.push(spawn |own call_copy, own events_handle| {
                                self._run_one_tool(tb, call_copy, events_handle)
                            });
                        }
                        own _ = await baml.future.all(own futures);
                    }
                } catch_all (e) {
                    _ => {
                        own recorded = shared_events.with((mut list) -> { list.take_all() });
                        j.append_all(own recorded);
                        throw e;
                    },
                };
                own recorded = shared_events.with((mut list) -> { list.take_all() });
                j.append_all(own recorded);
                self._deliver(j, mut delivered);
                // Reporting a failure lets the model adapt; repeating the
                // IDENTICAL failing call is futile, and each step can be
                // expensive. Three identical failures end the run.
                borrow entries = j.entries();
                own i = before;
                while (i < entries.length()) {
                    if borrow f: root.events.ToolFailed = entries[i] {
                        borrow failed_call =
                            calls.find((one: root.content.ToolUse) -> { one.id == f.id });
                        if borrow known: root.content.ToolUse = failed_call {
                            own key = `${known.name}|${f.message}`;
                            own n = (fail_counts.get(key) ?? 0) + 1;
                            own _ = fail_counts.set(key, n);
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
                own candidate = turn.terminal_text() ?? "";
                // `_attempt_turn` accepted this turn for exactly one of three
                // reasons: the provider decoded the output, the terminal text
                // parsed (it kept that value), or the turn carries the media
                // a media-shaped Out is built from. A media Out the turn
                // produced no media for went through the text parse, which is
                // how absence is expressed (`_fits_without_text`).
                own provider = turn.resolved_model?.provider ?? "unknown";
                own has_provider_parsed = turn.parsed_output != null;
                own value: Out = if (has_provider_parsed) {
                    own ModelTurn {
                        parsed_output,
                        content: _,
                        stop_reason: _,
                        resolved_model: _,
                        requested_model: _,
                        calls: _,
                        child_turns: _,
                        error: _,
                    } = turn;
                    if own parsed: ParsedOutput = parsed_output {
                        own ParsedOutput { value } = parsed;
                        match (own value) {
                            own typed: Out => typed,
                            _ => {
                                throw root.errors.ParseFailed {
                                    provider: provider,
                                    raw_output: candidate,
                                };
                            },
                        }
                    } else {
                        throw root.errors.ParseFailed {
                            provider: provider,
                            raw_output: candidate,
                        };
                    }
                } else if own parsed: ParsedOutput = text_output {
                    own ParsedOutput { value } = parsed;
                    match (own value) {
                        own typed: Out => typed,
                        _ => {
                            throw root.errors.ParseFailed {
                                provider: provider,
                                raw_output: candidate,
                            };
                        },
                    }
                } else {
                    self._media_value<Out>(turn, provider)
                };
                own value_json = baml.json.stringify(value) catch_all (e) {
                    _ => {
                        throw baml.errors.UnknownError.with_message<never>(
                            own e,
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
                return (value, total);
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
            borrow selected: Client = if (borrow c: Client = self.client) {
                c
            } else {
                spec.default_client
            };
            own arguments = spec.arguments();
            own span = trace._create_span(
                spec.target(),
                inputs = {
                    ...arguments,
                    "client": selected,
                    "on_event": self.on_event,
                },
                config = trace._passthrough(),
            ) catch_all (e) {
                _ => {
                    throw baml.errors.UnknownError.with_message<never>(
                        own e,
                        "could not start agent span",
                    );
                },
            };
            span.run(() -> {
                own schema_attempts = self._validated_schema_attempts();
                own j = Journal.new(spec);
                own delivered = _Delivered { count: 0 };
                self._deliver(j, mut delivered);
                own (value, usage) = self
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
                span.finish(value);
                RunResult {
                    value: own value,
                    journal: own j,
                    usage: own usage,
                }
            }) catch_all_panics (e, context) {
                own e: trace.SpanError => {
                    own error = baml.errors.UnknownError.with_message<never>(
                        own e,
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

class ModelTurnInput {
    prompt: (OutputFormat) -> Prompt throws root.errors.PromptRenderError,
    journal: Journal,
    toolbox: root.tools.Toolbox,
    output_type: reflect.Type,
}

/// A provider-decoded output. The wrapper distinguishes a decoded null from
/// absence. Runners check its runtime type before returning it to callers.
class ParsedOutput {
    value: unknown,
}

/// One attempt at a turn. A client returns one that succeeded; a wrapper's
/// `child_turns` also hold the attempts that failed (`error` set, no content,
/// `stop_reason` Failed).
class ModelTurn {
    parsed_output: ParsedOutput?,
    content: root.content.ModelBlock[],
    stop_reason: root.content.StopReason,
    mut resolved_model: root.events.ModelKey?,
    mut requested_model: string?,
    // The calls this client made itself, oldest first. A wrapper makes none.
    calls: root.events.ModelCall[],
    child_turns: ModelTurn[],
    error: (root.errors.Failure | baml.errors.Timeout)?,

    implements baml.Clone {
        function clone(self) -> Self throws never {
            own cloned_parsed: ParsedOutput? = match (self.parsed_output) {
                borrow p: ParsedOutput => match (p.value) {
                    borrow c: baml.Clone => ParsedOutput { value: c.clone() },
                    _ => null,
                },
                null => null,
            };
            own cloned_err: (root.errors.Failure | baml.errors.Timeout)? = match (self.error) {
                borrow t: baml.errors.Timeout => t.clone(),
                borrow f: root.errors.Failure => match (f) {
                    borrow c: baml.Clone => match (own c.clone()) {
                        own f2: root.errors.Failure => f2,
                        _ => null,
                    },
                    _ => null,
                },
                null => null,
            };
            ModelTurn {
                parsed_output: own cloned_parsed,
                content: self.content.clone(),
                stop_reason: self.stop_reason,
                resolved_model: self.resolved_model.clone(),
                requested_model: self.requested_model,
                calls: self.calls.clone(),
                child_turns: self.child_turns.clone(),
                error: own cloned_err,
            }
        }
    }

    /// Every call behind this turn: its own, then each child's, oldest first.
    function all_calls(self) -> root.events.ModelCall[] {
        own out: root.events.ModelCall[] = [];
        for (borrow call in self.calls) {
            out.push(call.clone());
        }
        for (borrow child in self.child_turns) {
            for (own call in child.all_calls()) {
                out.push(own call);
            }
        }
        out
    }

    /// The terminal Text block — the final candidate the runner parses.
    function terminal_text(self) -> string? {
        own out: string? = null;
        for (borrow b in self.content) {
            if borrow t: root.content.Text = b {
                out = t.text;
            }
        }
        out
    }

    /// The media payloads the turn produced, in order. A media-shaped output
    /// type is built from these instead of from the terminal text.
    function media(self) -> MediaPart[] {
        own out: MediaPart[] = [];
        for (borrow b in self.content) {
            if borrow m: root.content.Media = b {
                out.push(root.internal._clone_media_part(m.media));
            }
        }
        out
    }

    /// The ToolUse blocks of the turn, in order.
    function tool_uses(self) -> root.content.ToolUse[] {
        own out: root.content.ToolUse[] = [];
        for (borrow b in self.content) {
            if borrow u: root.content.ToolUse = b {
                out.push(u.clone());
            }
        }
        out
    }
}

interface Client {
    /// The model this client asks for, as configured (`"claude-sonnet-4-5"`).
    /// A wrapper reports a member's.
    function requested_model(self) -> string throws never;
    /// The provider this client's calls bill (`"anthropic"`), as its
    /// `ModelKey`s name it. A wrapper reports a member's.
    function provider(self) -> string throws never;
    /// Render the provider request shape without performing I/O. Reliability
    /// wrappers use this as a stable request-shape preview: they do not sleep,
    /// rotate, or try fallback members while rendering.
    function render(self, input: ModelTurnInput) -> baml.http.Request
        throws root.errors.InvokeError;
    function invoke(self, input: ModelTurnInput) -> ModelTurn throws root.errors.InvokeError;
    /// The `args` this client uses for a `${cache()}` written with none (or
    /// with null): the object its wire's cache marker carries. Null when the
    /// client has no cache marker on its wire, or when the model it is
    /// configured for would reject one; a `${cache()}` then sends nothing.
    ///
    /// A client that sends cache markers passes this to
    /// `ai.wire.prompt_parts(message, default_cache_args)`.
    function default_cache_args(self) -> baml.json.json throws never {
        null
    }
}

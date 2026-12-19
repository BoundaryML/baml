class ModelTurnInput {
    prompt: (OutputFormat) -> Prompt throws root.errors.PromptRenderError,
    journal: Journal,
    toolbox: root.tools.Toolbox,
    output_type: reflect.Type,
}

class ParsedOutput {
    value: unknown,
}

class ModelTurn {
    parsed_output: ParsedOutput?,
    content: root.content.ModelBlock[],
    stop_reason: root.content.StopReason,
    resolved_model: root.events.ModelKey?,
    requested_model: string?,
    calls: root.events.ModelCall[],
    child_turns: ModelTurn[],
    error: (root.errors.Failure | baml.errors.Timeout)?,

    function all_calls(self) -> root.events.ModelCall[] {
        let out: root.events.ModelCall[] = [];
        for (let call in self.calls) {
            out.push(call);
        }
        for (let child in self.child_turns) {
            for (let call in child.all_calls()) {
                out.push(call);
            }
        }
        out
    }

    function terminal_text(self) -> string? {
        let out: string? = null;
        for (let b in self.content) {
            if let t: root.content.Text = b {
                out = t.text;
            }
        }
        out
    }

    function media(self) -> MediaPart[] {
        let out: MediaPart[] = [];
        for (let b in self.content) {
            if let m: root.content.Media = b {
                out.push(m.media);
            }
        }
        out
    }

    function tool_uses(self) -> root.content.ToolUse[] {
        let out: root.content.ToolUse[] = [];
        for (let b in self.content) {
            if let u: root.content.ToolUse = b {
                out.push(u);
            }
        }
        out
    }
}

interface Client {
    function requested_model(self) -> string throws never;
    function provider(self) -> string throws never;
    function render(self, input: ModelTurnInput) -> baml.http.Request
        throws root.errors.InvokeError;
    function invoke(self, input: ModelTurnInput) -> ModelTurn throws root.errors.InvokeError;
    function default_cache_args(self) -> baml.json.json throws never {
        null
    }
}

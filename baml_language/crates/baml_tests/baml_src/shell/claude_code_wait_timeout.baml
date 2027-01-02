// The Claude Code client's `timeout_ms` also bounds waiting for the process to
// exit after it has produced its result and closed stdout. The timeout surfaces
// as a `baml.errors.Timeout` that carries the configured duration.

function CcTimeoutProbeSpec_spec() -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "CcTimeoutProbeSpec",
        target_function: CcTimeoutProbeSpec,
        args: {},
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`Return one string. ${ctx.output_format()}`,
    }
}

function CcTimeoutProbeSpec(own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    CcTimeoutProbeSpec_spec().call(client = own client, on_event = own on_event)
}

function cc_timeout_probe_input() -> ai.ModelTurnInput {
    own spec = CcTimeoutProbeSpec_spec();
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

// A fake `claude` executable that prints a result line, closes stdout, and
// then keeps running.
function cc_timeout_probe_script() -> string {
    "#!/bin/sh\nprintf '%s\\n' '{\"type\":\"result\"}'\nexec 1>&-\nexec sleep 60\n"
}

// "ok", or the first property of the thrown timeout that was wrong.
function cc_process_wait_timeout_outcome() -> string {
    own dir = baml.fs.make_temp_dir("baml-claude-code-timeout-");
    defer { baml.fs.remove_dir_all(dir) }
    own executable = baml.path.join([dir, "claude-code-timeout-probe.sh"]);
    baml.fs.write(executable, cc_timeout_probe_script());
    baml.fs.chmod(executable, 0o700);
    own cl = claude_code.ClaudeCodeClient.new(
        model = "offline-timeout-probe",
        executable = executable,
        // Leaves room for process startup and result parsing under load; the
        // wait after the result is what must time out.
        timeout_ms = 5000,
    );
    own _ = cl.invoke(cc_timeout_probe_input()) catch_all (e) {
        own timeout: baml.errors.Timeout => {
            if (!timeout.message.includes("timed out after 5000ms")) {
                return `message: ${timeout.message}`;
            }
            if ((timeout.duration?.to_milliseconds() ?? -1n) != 5000n) {
                return "the timeout does not carry the configured duration";
            }
            return "ok";
        },
        _ => { return `unexpected: ${e.to_string()}`; },
    };
    "accepted"
}

testset "claude_code_unix" {
    if (baml.sys.platform() != "windows") {
        test "claude_code_process_wait_respects_timeout" {
            assert.equal(cc_process_wait_timeout_outcome(), "ok")
        }
    }
}

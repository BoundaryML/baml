function matrix_echo(own value: unknown) -> unknown {
    value
}

function matrix_fail(own value: unknown) -> unknown throws unknown {
    throw value;
}

/// baml:$trace=trace.span
function matrix_hook_span(own value: unknown, fail: bool) -> unknown throws unknown {
    if (fail) {
        throw value;
    } else {
        value
    }
}

/// baml:$trace=trace.empty_span
function matrix_hook_empty_span(own value: unknown, fail: bool) -> unknown throws unknown {
    if (fail) {
        throw value;
    } else {
        value
    }
}

function matrix_hook_defaults(own value: unknown, empty: bool, fail: bool) -> unknown
    throws unknown
{
    if (empty) {
        matrix_hook_empty_span(own value, fail)
    } else {
        matrix_hook_span(own value, fail)
    }
}

function matrix_span_defaults(
    own value: unknown,
    empty: bool,
    chained: bool,
    reserved: bool,
    fail: bool,
) -> unknown throws unknown {
    own options = if (chained) {
        own base = trace.span(inputs = true);
        if (empty) {
            base.empty_span()
        } else {
            base.span()
        }
    } else {
        if (empty) {
            trace.empty_span()
        } else {
            trace.span()
        }
    };
    own attachment = if (reserved) {
        options.reserve()
    } else {
        options
    };
    if (fail) {
        matrix_fail(own value, $trace = attachment)
    } else {
        matrix_echo(own value, $trace = attachment)
    }
}

function matrix_case(
    own value: unknown,
    inputs: bool?,
    output: bool?,
    error: bool?,
    reserved: bool,
    fail: bool,
) -> unknown throws unknown {
    own options = trace.span(inputs = inputs, output = output, error = error);
    own attachment = if (reserved) {
        options.reserve()
    } else {
        options
    };
    if (fail) {
        matrix_fail(own value, $trace = attachment)
    } else {
        matrix_echo(own value, $trace = attachment)
    }
}

function matrix_observed(value: string, expected_span: bool) -> string {
    assert.equal(trace.current_span_id() != null, expected_span);
    value
}

function matrix_mode(mode: string, expected_span: bool, reserved: bool) -> string {
    own options = trace.span(inputs = true, output = true, error = true);
    own configured = match (mode) {
        "hidden" => options.mode(trace.Mode.Hidden),
        "timing" => options.mode(trace.Mode.Timing),
        "default" => options.mode(null),
        _ => options,
    };
    own attachment = if (reserved) {
        configured.reserve()
    } else {
        configured
    };
    matrix_observed(mode, expected_span, $trace = attachment)
}

function matrix_default(value: string? = "default") -> string? {
    value
}

function matrix_omitted() -> string? {
    matrix_default($trace = trace.span(inputs = true, output = true))
}

function matrix_explicit_null() -> string? {
    matrix_default(
        value = null,
        $trace = trace.span(inputs = true, output = true),
    )
}

function matrix_named_target(first: string, second: string) -> string {
    first + second
}

function matrix_named() -> string {
    matrix_named_target(
        second = "second",
        $trace = trace.span(inputs = true, output = true),
        first = "first",
    )
}

function matrix_no_args_target() -> int {
    42
}

function matrix_no_args() -> int {
    matrix_no_args_target($trace = trace.span(inputs = true, output = true))
}

function matrix_caught_target(value: string) -> unknown {
    own caught = matrix_fail(value) catch (error) {
        _ => "caught",
    };
    caught
}

function matrix_caught() -> unknown {
    matrix_caught_target(
        "inside",
        $trace = trace.span(inputs = true, output = true, error = true),
    )
}

function matrix_parent(value: string) -> unknown {
    matrix_echo("child", $trace = trace.span(inputs = true, output = true))
}

function matrix_nested(hidden: bool) -> unknown {
    own options = if (hidden) {
        trace.hidden()
    } else {
        trace.span(inputs = true, output = true)
    };
    matrix_parent("parent", $trace = options)
}

function matrix_parent_no_capture() -> unknown {
    matrix_parent(
        "parent",
        $trace = trace.span(inputs = false, output = false, error = false),
    )
}

function matrix_spawned() -> unknown {
    own reserved = trace.span(inputs = true, output = true).reserve();
    scope {
        own child = spawn { matrix_echo("spawned", $trace = reserved) };
        await child
    }
}

function matrix_reused(deep_copy: bool) -> unknown {
    own _ = deep_copy;
    own reserved = trace.span(inputs = true, output = true).reserve();
    borrow alias = reserved;
    matrix_echo("first", $trace = reserved);
    own rejected = {
        matrix_echo("rejected", $trace = alias);
        false
    } catch_all_panics (error) {
        _ => true,
    };
    assert.equal(rejected, true);
    assert.equal(matrix_echo("untraced after reuse"), "untraced after reuse");
    matrix_echo("later", $trace = trace.span(inputs = true, output = true))
}

class MatrixNode {
    mut value: int,
    mut next: MatrixNode?,
}

function matrix_mutate(own node: MatrixNode) -> MatrixNode {
    node.value = 2;
    node
}

function matrix_assert_cycle_rejected() -> void throws never {
    own _ = reflect.Package._compile(
        { "main.baml": `
            class MatrixNode {
                mut value: int,
                mut next: MatrixNode?,
            }
            function bad() -> MatrixNode {
                own node = MatrixNode { value: 1, next: null };
                node.next = node;
                node
            }
        ` },
        {},
        {},
    ) catch (err) {
        reflect.errors.CompilationError => {
            assert.is_true(err.diagnostics.length() > 0);
            for (borrow d in err.diagnostics) {
                if (d.code == "E0206") {
                    return;
                }
            }
            baml.sys.panic("expected E0206 for cyclic MatrixNode")
        },
    };
    baml.sys.panic("expected cyclic MatrixNode to fail compilation")
}

function matrix_cycle(cycle: bool) -> int {
    if (cycle) {
        matrix_assert_cycle_rejected();
    }
    own node = MatrixNode {
        value: 1,
        next: null,
    };
    own result = matrix_mutate(own node, $trace = trace.span(inputs = true, output = true));
    result.value = 3;
    result.value
}

enum MatrixChoice {
    First,
    Second,
}

function matrix_enum() -> unknown {
    matrix_echo(
        MatrixChoice.Second,
        $trace = trace.span(inputs = true, output = true),
    )
}

function matrix_aliases() -> unknown {
    own shared: int[] = [1, 2];
    own values: int[][] = [shared.clone(), shared];
    matrix_echo(
        own values,
        $trace = trace.span(inputs = true, output = true),
    )
}

function matrix_map(empty: bool) -> unknown {
    own values: map<string, int> = {};
    if (!empty) {
        values["first"] = 1;
        values["second"] = 2;
    }
    matrix_echo(
        own values,
        $trace = trace.span(inputs = true, output = true),
    )
}

function matrix_panic_target(value: string) -> string {
    baml.sys.panic(value)
}

function matrix_panic(error: bool?) -> string {
    matrix_panic_target(
        "captured panic",
        $trace = trace.span(inputs = true, error = error),
    )
}

function matrix_cancel_target(value: string) -> string {
    log.info("ready to cancel");
    baml.sys.sleep(baml.time.Duration.from_milliseconds(60000n));
    value
}

function matrix_cancel(error: bool?) -> string {
    matrix_cancel_target(
        "cancelled input",
        $trace = trace.span(inputs = true, error = error),
    )
}

class MatrixMethod {
    prefix: string,

    function echo(self, value: string) -> string {
        self.prefix + value
    }
}

function matrix_method(bound: bool) -> string {
    own receiver = MatrixMethod { prefix: "method:" };
    if (bound) {
        borrow call = receiver.echo;
        call("input", $trace = trace.span(inputs = true, output = true))
    } else {
        receiver.echo("input", $trace = trace.span(inputs = true, output = true))
    }
}

function matrix_closure() -> string {
    own prefix = "closure:";
    own call = (value: string) -> string { prefix + value };
    call("input", $trace = trace.span(inputs = true, output = true))
}

function matrix_optional_target(value: string) -> string {
    value
}

function matrix_optional_call(call: ((value: string) -> string)?) -> string? {
    call?.(
        "optional",
        $trace = trace.span(inputs = true, output = true),
    )
}

function matrix_optional(present: bool) -> string? {
    own call = if (present) {
        matrix_optional_target
    } else {
        null
    };
    matrix_optional_call(call)
}

function matrix_empty_array() -> unknown {
    own values: int[] = [];
    matrix_echo(
        own values,
        $trace = trace.span(inputs = true, output = true),
    )
}

class MatrixBox<T> {
    value: T,
}

function matrix_generic() -> unknown {
    own value = MatrixBox<int> { value: 7 };
    matrix_echo(own value, $trace = trace.span(inputs = true, output = true))
}

function matrix_union_target(value: int | string) -> int | string {
    value
}

function matrix_union(use_string: bool) -> int | string {
    own value: int | string = if (use_string) { "union" } else { 7 };
    matrix_union_target(value, $trace = trace.span(inputs = true, output = true))
}

function matrix_opaque() -> int {
    matrix_echo(
        trace.options(),
        $trace = trace.span(inputs = true, output = true),
    );
    1
}

function matrix_llm_spec(value: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "matrix_llm",
        target_function: matrix_llm,
        args: { "value": value },
        default_client: openai.ChatClient.new(model = "test"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${value}`,
    }
}

function matrix_llm(
    value: string,
    own client: ai.Client? = null,
    own on_event: ((ai.events.Event) -> void)? = null,
) -> string {
    matrix_llm_spec(value = value).call(client = own client, on_event = own on_event)
}

function matrix_llm_policy(
    base_url: string,
    inputs: bool?,
    output: bool?,
    error: bool?,
    reserved: bool,
) -> string {
    own cl = openai.ChatClient.new(api_key = "test", base_url = base_url);
    own options = trace.span(inputs = inputs, output = output, error = error);
    own attachment = if (reserved) {
        options.reserve()
    } else {
        options
    };
    matrix_llm("llm input", client = own cl, $trace = attachment)
}

function matrix_native_rejected(call: () -> trace.SpanId?) -> unknown {
    own rejected = {
        call($trace = trace.span(inputs = true, output = true));
        false
    } catch_all_panics (error) {
        _ => true,
    };
    assert.equal(rejected, true);
    assert.equal(
        matrix_echo("untraced after native"),
        "untraced after native",
    );
    matrix_echo(
        "native rejected",
        $trace = trace.span(inputs = true, output = true),
    )
}

function matrix_native_cleanup() -> unknown {
    matrix_native_rejected(trace.current_span_id)
}

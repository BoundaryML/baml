class NonLiteralError {
    message: string,
}

function make_non_literal_error() -> NonLiteralError {
    NonLiteralError { message: "x" }
}

function throw_call_result() -> int {
    throw make_non_literal_error()
}

function call_throw_call_result() -> int {
    throw_call_result()
}

function throw_binary_result() -> int {
    throw 1 + 2
}

function call_throw_binary_result() -> int {
    throw_binary_result()
}

function throw_array_result() -> int {
    throw [1, 2, 3]
}

function call_throw_array_result() -> int {
    throw_array_result()
}

test "throw of non-literal expressions compiles through bytecode lowering" {
    assert.is_true(true)
}

class GenericBox<T> {
    value: T,
}

global Dummy = openai.ChatClient.new(model = "gpt-4")

function GenericExtract_spec<T>(text: string) -> ai.FunctionSpec<GenericBox<T>> {
    ai.FunctionSpec<GenericBox<T>> {
        spec_name: "GenericExtract",
        target_function: GenericExtract<T>,
        args: { "text": text },
        default_client: openai.ChatClient.new(model = "gpt-4"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`x`,
    }
}

function GenericExtract<T>(text: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> GenericBox<T> {
    GenericExtract_spec<T>(text = text).call(client = own client, on_event = own on_event)
}

test "generic spec with a generic output compiles" {
    assert.is_true(true)
}

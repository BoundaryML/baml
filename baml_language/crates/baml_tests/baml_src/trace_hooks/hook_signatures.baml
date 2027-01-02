// Hook signatures the checker accepts. These declarations are never called:
// this folder compiling cleanly is the check.

// A hook may take the target's arguments followed by `trace.Settings`, may
// take broader parameter types, may return `trace.Options` or
// `trace.Options?`, and may be a stdlib hook.
function sig_policy(value: int, settings: trace.Settings) -> trace.Options throws never {
    if (value > 3) { trace.span(inputs = true) } else { trace.timing() }
}
function sig_unchanged(value: unknown, settings: unknown) -> trace.Options? throws never { null }
/// baml:$trace=sig_policy
function sig_defaulted_target(value: int = 7) -> int { value }
/// baml:$trace=sig_unchanged
function sig_broad(value: string) -> string { value }
/// baml:$trace=trace.hidden
function sig_hidden(value: int) -> int { value }
/// baml:$trace=trace.timing
function sig_timing() -> int { 1 }
/// baml:$trace=trace.empty_span
function sig_rich(value: int) -> int { value }

// A parameterless hook, and a settings-only hook on a parameterless target.
function sig_record() -> trace.Options throws never { trace.span(output = true) }
/// baml:$trace=sig_record
function sig_span() -> int { 1 }
function sig_settings_only(settings: trace.Settings) -> trace.Options? { null }
/// baml:$trace=sig_settings_only
function sig_zero() -> int { 1 }

// A generic hook is checked in each target's environment: generic or concrete.
function sig_generic_policy<T>(value: T, settings: trace.Settings) -> trace.Options throws never { trace.timing() }
/// baml:$trace=sig_generic_policy
function sig_generic_target<T>(own value: T) -> T { value }
/// baml:$trace=sig_generic_policy
function sig_generic_concrete(value: int) -> int { value }

// Extra defaulted parameters after settings are allowed.
function sig_extra_defaulted(settings: trace.Settings, extra: int = 0) -> trace.Options throws never { trace.timing() }
/// baml:$trace=sig_extra_defaulted
function sig_extra_defaulted_target() -> int { 1 }

// An all-defaulted hook is called without the target's arguments, whatever
// the target takes.
function sig_all_defaulted(label: string = "record", enabled: bool = true) -> trace.Options throws never {
    trace.span(inputs = enabled)
}
/// baml:$trace=sig_all_defaulted
function sig_all_defaulted_custom(value: int) -> int { value }
/// baml:$trace=trace.span
function sig_all_defaulted_span(value: int, other: string) -> int { value }
/// baml:$trace=trace.span
function sig_all_defaulted_zero() -> int { 1 }

// A hook's effects use the call's generic instantiation: with a
// `throws never` callback, neither the hook nor its default can throw.
function sig_generic_default<E>(callback: () -> int throws E, settings: trace.Settings, extra: int = callback()) -> trace.Options throws E {
    trace.timing()
}
/// baml:$trace=sig_generic_default
function sig_generic_default_target(callback: () -> int throws never) -> int { 1 }

// A target parameter does not shadow the hook reference.
function sig_shadowed(value: int, settings: trace.Settings) -> trace.Options throws never { trace.timing() }
/// baml:$trace=sig_shadowed
function sig_shadowing_target(sig_shadowed: int) -> int { sig_shadowed }

// A method target passes its receiver first; a static method may be a hook;
// a qualified path may name the hook.
function sig_method_policy(receiver: unknown, value: int, settings: trace.Settings) -> trace.Options throws never { trace.timing() }
class SigHandler {
    /// baml:$trace=root.trace_hooks.sig_method_policy
    function process(self, value: int) -> int { value }
    function quiet() -> trace.Options throws never { trace.hidden() }
}
/// baml:$trace=SigHandler.quiet
function sig_static_hook_target(value: int) -> int { value }

// A hook receives every argument of its target, defaulted ones included.
global SigLocal = openai.ResponsesClient.new(model = "gpt-5.4-nano", api_key = "not-used");
function sig_llm_policy(text: string, client: ai.Client?, on_event: ((ai.events.Event) -> void)?, settings: trace.Settings) -> trace.Options throws never { trace.timing() }
function SigDemo_spec(text: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "SigDemo",
        target_function: SigDemo,
        args: { "text": text },
        default_client: openai.ResponsesClient.new(model = "gpt-5.4-nano", api_key = "not-used"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${role("user")}Say hello: ${text}`,
    }
}

/// baml:$trace=sig_llm_policy
function SigDemo(text: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    SigDemo_spec(text = text).call(client = own client, on_event = own on_event)
}

// `void` is the unit type `null`, which keeps the current settings.
function sig_void_policy() -> void throws never { }
/// baml:$trace=sig_void_policy
function sig_void_target() -> int { 1 }

// Directive text inside a string literal is not an attachment.
function sig_directive_in_string() -> string { "/// baml:$trace=missing" }

// A span failure carries an existing error context.
function sig_record_failure(context: baml.errors.Context) -> void {
    trace.start_span("failure").fail_with_context("replacement", context);
}

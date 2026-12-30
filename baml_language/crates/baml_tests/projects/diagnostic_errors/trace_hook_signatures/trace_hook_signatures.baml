// A `/// baml:$trace=…` hook is called with the target's arguments followed
// by `trace.Settings` (or with no arguments at all), must return
// `trace.Options` or `null`, and must be `throws never` including its omitted
// default expressions. Each target below attaches a hook that breaks one rule.

// All-defaulted hooks are called without arguments, but their return type and
// `throws` are still checked.
function defaulted_wrong_return(value: int = 0) -> int throws never { value }
function defaulted_throwing(value: int = 0) -> trace.Options throws string { throw "bad"; }
/// baml:$trace=defaulted_wrong_return
function defaulted_first() -> int { 1 }
/// baml:$trace=defaulted_throwing
function defaulted_second() -> int { 1 }

// An optional settings parameter does not stand in for the required
// trailing `trace.Settings`: the hook has one required parameter, not two.
function optional_settings_hook(value: int, settings: trace.Settings? = null) -> trace.Options throws never { trace.timing() }
/// baml:$trace=optional_settings_hook
function optional_settings_target(value: int) -> int { value }

// A default the call omits may not throw: it is part of what the hook throws.
function throwing_default() -> int throws string { throw "bad"; }
function throwing_default_hook(value: int = throwing_default()) -> trace.Options throws string { trace.timing() }
/// baml:$trace=throwing_default_hook
function throwing_default_target() -> int { 1 }

// Default effects are checked at the call's generic instantiation: here `E`
// is `string`, so the omitted `callback()` default may throw.
function generic_default_hook<E>(callback: () -> int throws E, settings: trace.Settings, extra: int = callback()) -> trace.Options throws E {
    trace.timing()
}
/// baml:$trace=generic_default_hook
function generic_default_target(callback: () -> int throws string) -> int { 1 }

// Arity is the target's arity plus settings, or zero: one argument is neither.
function arity_hook(value: int) -> trace.Options throws never { trace.timing() }
/// baml:$trace=arity_hook
function arity_target(value: int) -> int { value }

// The hook name must resolve in the target's declaration scope.
/// baml:$trace=missing_hook
function unresolved_target() -> int { 1 }

// A hook returning neither `trace.Options` nor `null`.
function int_hook() -> int throws never { 1 }
/// baml:$trace=int_hook
function int_hook_target() -> int { 1 }

// A hook parameter must accept the matching target parameter's type.
function string_value_hook(value: string, settings: trace.Settings) -> trace.Options throws never { trace.timing() }
/// baml:$trace=string_value_hook
function string_value_target(value: int) -> int { value }

// The final required hook parameter receives `trace.Settings`.
function int_settings_hook(settings: int) -> trace.Options throws never { trace.timing() }
/// baml:$trace=int_settings_hook
function int_settings_target() -> int { 1 }

// A hook that may throw.
function throwing_hook() -> trace.Options throws string { throw "bad" }
/// baml:$trace=throwing_hook
function throwing_hook_target() -> int { 1 }

// A method hook's error points at the hook method's declaration.
class Policies {
    function capture() -> int throws never { 1 }
}
class Handler {
    /// baml:$trace=Policies.capture
    function search(self, value: int) -> int { value }
}

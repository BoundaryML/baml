// A hook is called with the target's inputs alone, so it cannot be a method
// that needs a receiver, however the receiver is spelled.
interface Picker {
    function choose(self) -> trace.Options throws never
}

class Policy {
    implements Picker {
        function choose(self) -> trace.Options throws never { trace.timing() }
    }

    function pick(self, value: int, settings: trace.Settings) -> trace.Options throws never { trace.timing() }

    function fixed() -> trace.Options throws never { trace.timing() }
}

global POLICY = Policy {};
global PICKER: Picker = POLICY;

/// baml:$trace=POLICY.pick
function method_of_a_value(value: int) -> int { value }

/// baml:$trace=PICKER.choose
function method_of_an_interface_value() -> int { 1 }

// A method without `self` is an ordinary function.
/// baml:$trace=Policy.fixed
function static_method() -> int { 1 }

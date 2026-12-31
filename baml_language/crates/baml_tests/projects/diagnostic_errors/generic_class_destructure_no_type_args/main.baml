// Moved from tests/patterns_new_runtime.rs (generic_class_destructure_without_type_args_is_rejected).
// Destructuring a generic class without specifying type arguments must be rejected
// at compile time; the diagnostics snapshot is the assertion.

class Box<T> {
    value: T
}

function main() -> int {
    own boxed: Box<int> = Box { value: 42 };
    own Box { value } = boxed;
    value
}

// A trace hook directive needs `=` and a function reference without call
// parentheses; `//baml:trace_passthrough` must precede a function; and a doc
// line or directive that precedes no declaration is an orphan.

/// baml:$trace
function no_equals() -> int { 1 }

/// baml:$trace=
function empty_reference() -> int { 1 }

/// baml:$trace=trace.hidden()
function called_reference() -> int { 1 }

//baml:trace_passthrough
class Holder { value: int }

function orphan_in_body() -> int {
    /// baml:$trace=missing
    1
}

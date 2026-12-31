// Patterns: weird union and binding cases.

// Same typed binding repeated across both `|` branches with explicit parens.
function or_with_repeated_typed_binding(v: int | string) -> int {
    match (v) {
        (own x: int) | (own x: int) => x,
        own _ => 0
    }
}

// Same bare binding repeated across multiple `|` branches.
function or_with_repeated_bare_binding(v: int) -> int {
    match (v) {
        own x | x | x => x
    }
}

// Wildcard arm last; non-trivial chain narrow in the first arm.
function chain_narrow_then_wildcard(v: int | string | bool) -> int {
    match (v) {
        own n: int => n,
        _ => 0
    }
}

// Bare type pattern (no binding, no narrow) in match-arm position.
function bare_type_arm(v: int | string) -> int {
    match (v) {
        int => 1,
        string => 2
    }
}

// ============================================================================
// Function-type patterns
// ============================================================================

// Match on a single function type — arm narrows to the callable.
function call_int_callback(cb: (int) -> int) -> int {
    match (cb) {
        own f: (int) -> int => f(10)
    }
}

// Match on a union of two distinct function types; dispatch by signature.
function dispatch_callback(cb: ((int) -> int) | ((string) -> string)) -> int {
    match (cb) {
        own f: (int) -> int => f(0),
        (string) -> string => 0
    }
}

// Or-pattern across two function-typed alternatives that share the same return.
function call_either_int_caller(cb: ((int) -> int) | ((bool) -> int)) -> int {
    match (cb) {
        (int) -> int => 1,
        (bool) -> int => 2
    }
}

// Function-type narrow with chain-narrow position (`(int) -> T`).
function dispatch_with_wildcard(cb: ((int) -> int) | ((string) -> int)) -> int {
    match (cb) {
        (int) -> int => 1,
        _ => 0
    }
}

// Generic function-type pattern. T is unified at the call site. The outer
// parens disambiguate the union — without them the parser binds `|` inside
// the return type, yielding `(int) -> (T | (string) -> T)`.
function unwrap_typed<T>(cb: ((int) -> T) | ((string) -> T)) -> T {
    match (cb) {
        own f: (int) -> T => f(0),
        own f: (string) -> T => f("")
    }
}

// ============================================================================
// Triple higher-order: function returning a function returning a function
// ============================================================================

// `f: (int) -> (int) -> (int) -> int` — three-deep curried int function.
// `g: (string) -> (string) -> string`   — two-deep curried string function.
// The match dispatches on which curried shape was passed and unwraps it.
function unwrap_curried(
    f: ((int) -> (int) -> (int) -> int) | ((string) -> (string) -> string)
) -> int {
    match (f) {
        own triple: (int) -> (int) -> (int) -> int => triple(1)(2)(3),
        own pair: (string) -> (string) -> string => 0
    }
}

// Match on a function that takes a callback. The arm narrows to the
// callback-accepting shape, then we synthesize an int callback inline.
function call_with_callback(
    runner: (((int) -> int) -> int) | (((string) -> int) -> int)
) -> int {
    match (runner) {
        own r: ((int) -> int) -> int => r((x: int) -> int { x + 1 }),
        own r: ((string) -> int) -> int => r((s: string) -> int { 0 })
    }
}

// ============================================================================
// Chain narrows + subtyping: each link must be a subtype of the next, so the
// chain widens left-to-right. The rightmost concrete narrow is the effective
// annotation.
// ============================================================================

// Literal-narrow widening to primitive: `1 <: int`.
function literal_widens_to_int(v: int) -> int {
    match (v) {
        own n: int => n,
    }
}

// Function-type widening: a narrower return type is a subtype of a wider one,
// so `(int) -> int <: (int) -> int | string`.
function fn_return_widens(cb: (int) -> int | string) -> int {
    match (cb) {
        (int) -> int | string => 1,
    }
}

type Number = int | float
function int_widens_to_alias(v: Number) -> int {
    match (v) {
        own n: Number => 1,
    }
}

// ============================================================================
// Nested unions and chains in parentheses
// ============================================================================

// Paren-wrapped Or with each branch itself a chain.
function paren_chains_in_or(v: int) -> int {
    match (v) {
        ((own x: int)) | ((own x: int)) => 1
    }
}

function fn_pattern(cb: (int) -> int) -> int {
    match (cb) {
        own f: (int) -> int => f(0)
    }
}

// ============================================================================
// for own with crazy chains
// ============================================================================

// for own with a single type narrow.
function for_own_with_narrow(items: int[]) -> int {
    own sum = 0;
    for (own n: int in items) {
        sum += n
    }
    sum
}

function for_own_ascription(items: int[]) -> int {
    own sum = 0;
    for (own n: int | string in items) {
        sum += 1
    }
    sum
}

// for own with a function-type narrow.
function for_own_fn_narrow(items: ((int) -> int)[]) -> int {
    own total = 0;
    for (own f: (int) -> int in items) {
        total += f(0)
    }
    total
}

// ============================================================================
// catch arms with crazy chains
// ============================================================================

class AppError { code: int }

function risky_error(mode: int) -> int throws AppError | string {
    if (mode == 0) {
        throw AppError { code: 1 }
    }
    throw "boom"
}

// Catch arm with a chain narrow of a union — binds the joined type.
function catch_chain_union(mode: int) -> int {
    risky_error(mode) catch (e) {
        AppError | string => 1
    }
}

// Catch arms with paren-wrapped Or chains, each branch a typed binding.
function catch_paren_or_chain(mode: int) -> int {
    risky_error(mode) catch (e) {
        (AppError) | (string) => 1
    }
}

// Catch arms with widening chain narrows (literal -> primitive -> union).
function catch_widening_chain(mode: int) -> int {
    risky_error(mode) catch (e) {
        own s: string => 1,
        own app: AppError => 2
    }
}

// ============================================================================
// Type unions with suffixes wrapped in many layers of parens
// ============================================================================

// Single-layer paren around a union with array suffix.
function nested_paren_union_array_one(items: (int | string)[]) -> int {
    items.length()
}

// Two paren layers: `((int | string)[])` is the same as `(int | string)[]`.
function nested_paren_union_array_two(items: ((int | string)[])) -> int {
    items.length()
}

// Three paren layers. Chain narrow on the outside.
function nested_paren_union_array_three(v: (((int | string)[])[])) -> int {
    v.length()
}

// Chained suffix: union with `[]` wrapped, then `?` outside.
function nested_paren_union_array_optional(v: ((int | string)[])?) -> int {
    match (v) {
        ((int | string)[])? => 1
    }
}

// In a match arm, deeply parenthesized type union as the pattern.
function match_nested_paren_union(v: (int | string)[]) -> int {
    match (v) {
        (((int | string)[])) => 1
    }
}

// ============================================================================
// Nested array/class destructuring with branch-local bindings
// ============================================================================

class PatternBucket {
    values: int[]
}

class PatternMatrix {
    rows: int[][]
}
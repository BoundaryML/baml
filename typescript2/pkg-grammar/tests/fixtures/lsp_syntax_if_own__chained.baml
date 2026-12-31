// `else if own` and `else if` chains.
class Ok {
  value: string
}
class Err {
  message: string
}
class Empty {}

// Plain `else if` after `if own`. The `is Empty { ... }` form is no
// longer ambiguous with the then-block in condition position — the
// parser suppresses destructure patterns there (Rust-style restriction).
function MixedChainPlain(r: Ok | Err | Empty) -> string {
  if own o: Ok = r {
    o.value
  } else if r is Empty {
    "empty"
  } else {
    "other"
  }
}

// `else if own` chain — each branch binds its own name.
function IfOwnChain(r: Ok | Err | Empty) -> string {
  if own o: Ok = r {
    o.value
  } else if own e: Err = r {
    e.message
  } else {
    "empty"
  }
}

// `else if own` without a final else.
function IfOwnChainNoElse(r: Ok | Err) -> string {
  if own o: Ok = r {
    return o.value;
  } else if own e: Err = r {
    return e.message;
  }
  "unreachable"
}

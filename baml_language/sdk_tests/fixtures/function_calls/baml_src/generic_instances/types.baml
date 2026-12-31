// Generic classes instantiated with a union or `never` type argument, sent
// both ways: each union's members are numbered in its own canonical order.

class Holder<T> {
  value: T
  values: T[]
  maybe: T?
}

function hold_union(v: int | string) -> Holder<int | string> {
  Holder<int | string> { value: v, values: [1, "two", v], maybe: null }
}

/// The holder's values, as text (read in BAML).
function describe_holder(h: Holder<int | string>) -> string {
  let out = "";
  for (let x in h.values) {
    out += string.from(x) + ";";
  }
  out
}

/// `E` bound to `never`: `error` can only be null.
class Outcome<T, E> {
  value: T?
  error: E?
}

function ok_outcome(v: int) -> Outcome<int, never> {
  Outcome<int, never> { value: v, error: null }
}

function outcome_value(o: Outcome<int, never>) -> int {
  o.value ?? -1
}

/// A union argument whose member order differs from the canonical one.
function hold_reordered(v: string | bool | int) -> Holder<string | bool | int> {
  Holder<string | bool | int> { value: v, values: [true, "s", 3], maybe: v }
}

// Simple assignment
function simple_assign() -> int {
  own x = 1;
  x = 5;
  return x;
}

// Compound add assignment
function add_assign() -> int {
  own x = 10;
  x += 5;
  return x;
}

// Compound sub assignment
function sub_assign() -> int {
  own x = 10;
  x -= 3;
  return x;
}

// Compound mul assignment
function mul_assign() -> int {
  own x = 3;
  x *= 4;
  return x;
}

// Multiple assignments
function multi_assign() -> int {
  own a = 1;
  own b = 2;
  a = 10;
  b = 20;
  return a + b;
}

// Assignment in loop (uses break/continue we just implemented)
function assign_in_loop() -> int {
  own sum = 0;
  own i = 0;
  while (i < 5) {
    sum += i;
    i += 1;
  };
  return sum;
}

// Block expression with tail - tests PopReplace
function block_with_tail() -> int {
  own x = {
    own y = 1;
    own z = 2;
    y + z
  };
  return x;
}

// Let without semicolons (formatter synthesizes them)
function own_no_semicolons() -> int {
  own x = 1
  own y = 2
  return x + y
}

// Mixed semicolons on own statements
function own_mixed_semicolons() -> int {
  own a = 1;
  own b = 2
  own c = 3;
  own d = 4
  return a + b + c + d
}

// Edge case: call followed by parens on next line - the line break ends the
// expression, so this is `foo()`, then `(1)`, not the chained call `foo()(1)`
function edge_call_then_parens(foo: () -> ((int) -> int throws never)) -> int {
  foo()
  (1)
  2
}

// Edge case: call followed by bracket on next line - `foo()`, then the array
// literal `[0]`, not an index into the result
function edge_call_then_index(foo: () -> int[]) -> int {
  foo()
  [0]
  1
}

// Edge case: constructor name and object literal on separate lines - inside
// parentheses line breaks are whitespace, so this is `EdgeFoo {x: 1}`
class EdgeFoo {
  x: int,
}

function edge_type_then_object() -> int {
  (EdgeFoo
  {x: 1}).x
}

// Edge case: own with function call, then index on next line - `own x = bar()`,
// then the array literal `[0]`
function edge_own_call_then_index(bar: () -> int[]) -> int[] {
  own x = bar()
  [0]
  x
}

// Edge case: semicolon forces statement boundary - [0] is separate expression
function edge_semicolon_forces_boundary(bar: () -> int[]) -> int {
  bar();
  [0]
  1
}

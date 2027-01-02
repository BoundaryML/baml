function branch_locals(b: bool) -> int {
  if (b) {
    own a = 1;
    a
  } else {
    own a = 2;
    a
  }
}

function same_scope_shadow() -> int {
  own x = 1;
  own x = 2;
  x
}

function initializer_uses_previous() -> int {
  own x = 1;
  own x = x + 1;
  x
}

function shadow_param(x: int) -> int {
  own x = x + 1;
  x
}

function outer_restored() -> int {
  own x = 1;
  {
    own x = 2;
  };
  x
}

function declared_type_restored() -> string {
  own x: string = "outer";
  {
    own x: int = 1;
  };
  x
}

function for_loop_restores_outer() -> int {
  own x = 1;
  for (borrow x in [2, 3]) {
    x;
  };
  x
}

function nested_outer_restored() -> int {
  own x = 1;
  {
    own x = 2;
    {
      own x = 3;
      x;
    };
    x;
  };
  x
}

function capture_before_after_shadow() -> int {
  own x = 1;
  own g = () -> int { x };
  own x = 2;
  own f = () -> int { x };
  g() * 10 + f()
}

function nested_lambda_capture() -> int {
  own x = 7;
  own outer = () -> int {
    own inner = () -> int { x };
    inner()
  };
  outer()
}

// A `let` declared inside a `while` body must NOT leak to the enclosing
// scope. The inner `x = 99` shadows the outer `x` for the duration of the
// body only — after the loop, `x` resolves to the outermost binding.
function while_body_restores_outer() -> int {
  own x = 1;
  own once = true;
  while (once) {
    own x = 99;
    once = false;
  };
  x
}

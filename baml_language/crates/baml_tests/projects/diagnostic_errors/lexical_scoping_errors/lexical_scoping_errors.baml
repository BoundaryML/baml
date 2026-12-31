function block_does_not_leak(b: bool) -> int {
  if (b) {
    own a = 1;
  };
  a
}

function standalone_block_does_not_leak() -> int {
  {
    own x = 1;
  };
  x
}

function for_binding_does_not_leak() -> int {
  for (own x in [1, 2]) {
    x;
  };
  x
}

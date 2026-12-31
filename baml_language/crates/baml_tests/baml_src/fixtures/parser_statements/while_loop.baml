function simple_while_loop() -> int {
  own i = 0;
  while (i < 10) {
    i = i + 1;
  };
  return i;
}

function nested_while_loop() -> int {
  own i = 0;
  while (i < 10) {
    own j = 0;
    while (j < 10) {
      j = j + 1;
    };
  };
  return i;
}
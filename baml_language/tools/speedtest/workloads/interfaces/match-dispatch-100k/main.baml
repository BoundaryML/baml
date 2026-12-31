interface Animal {
  function noise(self) -> int throws never
}
class Dog {
  implements Animal {
    function noise(self) -> int { return 3 }
  }
}
class Cat {
  implements Animal {
    function noise(self) -> int { return 5 }
  }
}
function pick(i: int) -> Animal {
  if i % 2 == 0 { return Dog {}; };
  return Cat {};
}
function code(a: Animal) -> int {
  return match (a) {
    own d: Dog => d.noise()
    own c: Cat => c.noise()
    _ => 0
  }
}
function main() -> int {
  own acc = 0;
  for (own i = 0; i < 100000; i += 1) {
    acc += code(pick(i));
  };
  return acc;
}

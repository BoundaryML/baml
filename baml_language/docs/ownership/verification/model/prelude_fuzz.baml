class Car {
  mut name: string
}
class Foo {
  mut items: Car[]
  name: string
  function new(own car: Car) -> Foo { Foo { items: [car], name: "garage" } }
  function car_counts(self) -> int { self.items.length() }
  function register(mut self, index: int, name: string) -> void { self.items[index].name = name; }
  function get(mut self, index: int) -> Car lends mut { mut self.items } { lend self.items[index] }
}
class Zip<T, U> { first: T[] second: U[] mut curr: int }
class Cursor {
  mut items: int[]
  mut at: int
  function step(mut self) -> void { self.items.push(self.at); self.at += 1; }
}
function total(foo: Foo) -> int { foo.car_counts() }
function reset(mut xs: int[]) -> void { xs.push(0); }
function append(mut to: int[], from: int[]) -> void { to.push(from.length()); }
function archive(own xs: int[]) -> void { drop xs; }
function smallest<T>(a: T[], b: T[]) -> T[] lends { a, b } {
  if (a.length() < b.length()) { lend a } else { lend b }
}
function zip<T>(a: T[], b: T[]) -> Zip<T, T> lends mut { a, b } {
  borrow mut z = Zip { first: a, second: b, curr: 0 };
  lend z
}

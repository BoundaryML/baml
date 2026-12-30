class Lamb {
  mut name: string
}
class Rocket {
  mut crew: Lamb[]
  name: string
  function new(own lamb: Lamb) -> Rocket { Rocket { crew: [lamb], name: "Baa-pollo 11" } }
  function headcount(self) -> int { self.crew.length() }
  function rename(mut self, index: int, name: string) -> void { self.crew[index].name = name; }
  function seat(mut self, index: int) -> Lamb lends mut { mut self.crew } { lend self.crew[index] }
}
class Zip<T, U> { first: T[] second: U[] mut curr: int }
class Pump {
  mut tank: int[]
  mut at: int
  function step(mut self) -> void { self.tank.push(self.at); self.at += 1; }
}
function roll_call(rocket: Rocket) -> int { rocket.headcount() }
function refuel(mut fuel: int[]) -> void { fuel.push(0); }
function top_up(mut to: int[], from: int[]) -> void { to.push(from.length()); }
function jettison(own fuel: int[]) -> void { drop fuel; }
function lighter<T>(a: T[], b: T[]) -> T[] lends { a, b } {
  if (a.length() < b.length()) { lend a } else { lend b }
}
function zip<T>(a: T[], b: T[]) -> Zip<T, T> lends mut { a, b } {
  borrow mut z = Zip { first: a, second: b, curr: 0 };
  lend z
}
function make() -> int[] lends { } { own out = [1, 2]; lend out }

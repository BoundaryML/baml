class Lamb {
  mut name: string
}
class Rocket {
  mut crew: Lamb[]
  name: string
  function new(own lamb: Lamb) -> Rocket { Rocket { crew: [lamb], name: "Baa-pollo 11" } }
  function headcount(self) -> int { self.crew.length() }
  function rename(mut self, index: int, name: string) -> void { self.crew[index].name = name; }
  function seat(mut self, index: int) -> Lamb loans { mut self.crew } { loan self.crew[index] }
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
function lighter<T>(a: T[], b: T[]) -> T[] loans { a, b } {
  if (a.length() < b.length()) { loan a } else { loan b }
}
function zip<T>(a: T[], b: T[]) -> mut Zip<T, T> loans { a, b } {
  borrow mut z = Zip { first: a, second: b, curr: 0 };
  loan z
}
function make() -> int[] loans { } { own out = [1, 2]; loan out }

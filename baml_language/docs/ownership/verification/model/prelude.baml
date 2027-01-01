class Item {
  mut name: string
}
class Cart {
  mut items: Item[]
  customer: string
  function new(own item: Item) -> Cart { Cart { items: [item], customer: "Ada" } }
  function count(self) -> int { self.items.length() }
  function rename(mut self, index: int, name: string) -> void { self.items[index].name = name; }
  function item(mut self, index: int) -> Item lends mut { mut self.items } { lend self.items[index] }
}
class Zip<T, U> { first: T[] second: U[] mut curr: int }
class Writer {
  mut list: int[]
  mut at: int
  function step(mut self) -> void { self.list.push(self.at); self.at += 1; }
}
function count_items(cart: Cart) -> int { cart.count() }
function add_freebie(mut prices: int[]) -> void { prices.push(0); }
function add_count(mut to: int[], from: int[]) -> void { to.push(from.length()); }
function archive(own prices: int[]) -> void { drop prices; }
function shorter<T>(a: T[], b: T[]) -> T[] lends { a, b } {
  if (a.length() < b.length()) { lend a } else { lend b }
}
function zip<T>(a: T[], b: T[]) -> Zip<T, T> lends mut { a, b } {
  borrow mut z = Zip { first: a, second: b, curr: 0 };
  lend z
}
function make() -> int[] lends { } { own out = [1, 2]; lend out }

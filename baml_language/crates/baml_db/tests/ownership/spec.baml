//# start(own prices: int[], own sale: int[], own item: Item, own new_items: Item[], own cart: Cart, own quantity: int, own total: int)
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
class Zip<T, U> {
  first: T[]
  second: U[]
  mut curr: int
  implements baml.iter.Iterable {
    type Item = (T, U);
    function iter(self) -> baml.iter.Iterator<Item = (T, U), Error = never> throws never {
      own none: (T, U)[] = [];
      none.iter()
    }
  }
}
class Writer {
  mut list: int[]
  mut at: int
  function step(mut self) -> void { self.list.push(self.at); self.at += 1; }
}
function count_items(cart: Cart) -> int { cart.count() }
function add_freebie(mut prices: int[]) -> void { prices.push(0); }
function add_count(mut to: int[], from: int[]) -> void { to.push(from.length()); }
function archive<T>(own list: T[]) -> void { drop list; }
function shorter<T>(a: T[], b: T[]) -> T[] lends { a, b } {
  if (a.length() < b.length()) { lend a } else { lend b }
}
function zip<T>(a: T[], b: T[]) -> Zip<T, T> lends mut { a, b } {
  borrow mut z = Zip { first: a, second: b, curr: 0 };
  lend z
}
function make() -> int[] lends { } { own out = [1, 2]; lend out }
function print(a: unknown) -> void { }
function print2(a: unknown, b: unknown) -> void { }
function print3(a: unknown, b: unknown, c: unknown) -> void { }
function log(text: string) -> void { }
function coin() -> bool { true }
type Future<T> = baml.future.Future<T, never>;
class Mutex<T> {
  function new(own value: T) -> Mutex<T> { Mutex.new<T>(own value) }
  function lock(self) -> T lends mut { self } { lend self.lock() }
  implements baml.Clone { function clone(self) -> Self { self.clone() } }
}
class Sender<T> {
  function send(self, own value: T) -> void { }
}
class Channel<T> {
  function new() -> Channel<T> { Channel<T> { } }
  function sender(self) -> Sender<T> { Sender<T> { } }
  function receive(self) -> Future<T> { self.receive() }
}

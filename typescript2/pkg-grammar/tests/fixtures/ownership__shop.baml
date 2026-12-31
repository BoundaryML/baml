class Item {
  mut name: string
}

class Cart {
  mut items: Item[]
  customer: string

  function new(own item: Item) -> Cart {
    Cart { items: [own item], customer: "Ada" }
  }

  function rename(mut self, index: int, name: string) -> void {
    self.items[index].name = name;
  }

  function item(mut self, index: int) -> Item lends mut { mut self.items } {
    lend self.items[index]
  }
}

interface Shelf {
  mut size: int
  function top(self) -> Item lends { self } throws never;
  function size_of(self) -> int
}

class Log { mut lines: int[], name: string

  implements baml.Drop {
    function drop(last self) -> void throws never {
      print("writing", self.lines);
    }
  }
}

class Zip<T, U> {
  first: T[]
  second: U[]
  mut curr: int
}

type Change = (mut item: Item, own Item) -> void
type Twice = (mut ((int) -> void), own (mut (int) -> void)) -> once () -> int
type Pick = (a: Cart, b: Cart) -> Item lends { a.items, mut b } throws Empty

function call_twice(mut step: mut (int) -> void) -> void {
  step(2);
  step(1);
}

function renamer(mut cart: Cart) -> mut (string) -> void lends mut { mut cart } {
  borrow mut f = (name: string) -> |mut cart| { cart.rename(0, name); };
  lend f
}

function shorter<T>(a: T[], b: T[]) -> T[] lends { a, b } {
  if (a.length() < b.length()) {
    lend a
  } else {
    lend b
  }
}

function shop(mut cart: Cart, own new_items: Item[]) -> int {
  own prices = [1, 2, 3];
  borrow look = cart.items;
  borrow mut item: Item = cart.items[0];
  item.name = "Lamp";
  drop item;
  borrow z = Zip { first: prices, second: own look, curr: 0 };
  borrow Zip { first, second: rest, mut curr } = z;
  own [head, ..tail] = prices else { return 0 };
  borrow both = { "a": mut prices, "b": own cart.items };

  if (borrow [mut first, .., mut last] = cart.items) {
    first.name = last.name;
  }
  if borrow (a, (mut b, _: int)) = z { b = a; }
  while (own next: Item = new_items.pop()) { cart.items.push(own next); }
  for (borrow mut each in cart.items) { rename(mut each, name = own prices); }

  match (shape) {
    borrow mut c: Circle => { c.points.push(2); },
    borrow Square { sides } | Hexagon { sides } => lend sides,
    _ => 0
  }

  prices.for_each((x) -> |mut total, own cart.items| { total += x; });
  prices.map((mut x, own y: int) -> int throws E |mut total| { total });
  prices.map((c: Cart) -> Item lends { c } throws E |own cart| { c.items[0] });
  prices.map((c) -> lends { c } { c });
  own task = spawn |own cart| { cart.total };
  own named = spawn "sum" with limit(3) |mut a, own b| { a + b };
  print(binding_lifetime cart.items, (binding_lifetime cart).level);
  1
}

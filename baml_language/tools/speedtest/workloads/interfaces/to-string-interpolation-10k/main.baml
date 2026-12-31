class Money {
  cents: int
  implements baml.ToString {
    function to_string(self) -> string throws never {
      own frac = self.cents % 100;
      own pad = if (frac < 10) { "0" } else { "" };
      "$" + (self.cents / 100).to_string() + "." + pad + frac.to_string()
    }
  }
}

class Sku {
  family: string
  number: int
  implements baml.ToString {
    function to_string(self) -> string throws never {
      self.family + "-" + self.number.to_string()
    }
  }
}

class Item {
  sku: Sku
  name: string
  price: Money
  qty: int
}

function line(item: Item) -> string {
  `${item.qty} x ${item.name} [${item.sku}] @ ${item.price}`
}

function main() -> int {
  own names = ["apple", "pear", "plum", "fig", "kiwi"];
  own families = ["FR", "VG", "DY"];
  own seed = 7;
  own total = 0;
  for (own i = 0; i < 10000; i += 1) {
    seed = seed * 16807 % 2147483647;
    own item = Item {
      sku: Sku { family: families[seed % 3], number: seed % 1000 },
      name: names[i % 5],
      price: Money { cents: seed % 100000 },
      qty: seed % 9 + 1,
    };
    total += line(item).length();
  }
  total
}

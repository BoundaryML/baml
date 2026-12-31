enum OrderStatus {
  Pending
  Shipped
  Delivered
}

class Address {
  street: string
  city: string
  zip: string
}

class Customer {
  name: string
  email: string
  address: Address
}

class LineItem {
  sku: string
  qty: int
  price_cents: int
}

class Order {
  id: int
  customer: Customer
  shipping: Address
  status: OrderStatus
  items: LineItem[]
}

class Rng {
  seed: int
}

function draw(rng: Rng, n: int) -> int {
  rng.seed = rng.seed * 16807 % 2147483647;
  rng.seed % n
}

function address(rng: Rng) -> string {
  own cities = ["Lisbon", "Oslo", "Lima", "Kyoto", "Austin"];
  "{\"street\":\"" + (1 + draw(rng, 999)).to_string() + " Main St\",\"city\":\"" + cities[draw(rng, 5)]
    + "\",\"zip\":\"" + (10000 + draw(rng, 89999)).to_string() + "\"}"
}

function setup() -> string[] {
  own rng = Rng { seed: 41 };
  own names = ["ada", "bob", "cy", "dee", "eve", "fay"];
  own statuses = ["Pending", "Shipped", "Delivered"];
  own orders: string[] = [];
  for (own i = 0; i < 1000; i += 1) {
    own name = names[draw(rng, 6)];
    own items: string[] = [];
    own count = 1 + draw(rng, 3);
    for (own k = 0; k < count; k += 1) {
      items.push("{\"sku\":\"SKU" + draw(rng, 500).to_string() + "\",\"qty\":" + (1 + draw(rng, 4)).to_string()
        + ",\"price_cents\":" + (99 + draw(rng, 5000)).to_string() + "}");
    }
    own order = "{\"id\":" + i.to_string()
      + ",\"customer\":{\"name\":\"" + name + "\",\"email\":\"" + name + "@example.com\",\"address\":" + address(rng) + "}"
      + ",\"shipping\":" + address(rng)
      + ",\"status\":\"" + statuses[draw(rng, 3)] + "\""
      + ",\"items\":[" + items.join(",") + "]}";
    orders.push(order);
  }
  orders
}

function run(orders: string[]) -> int {
  own check = 0;
  for (own raw in orders) {
    own o = baml.json.decode<Order>(raw);
    own h = o.id + o.customer.name.length() + o.customer.address.city.length() + o.shipping.zip.length();
    h += match (o.status) {
      OrderStatus.Pending => 1,
      OrderStatus.Shipped => 2,
      OrderStatus.Delivered => 3,
    };
    for (own item in o.items) {
      h += item.qty * item.price_cents + item.sku.length();
    }
    check = (check + h) % 1000000007;
  }
  check
}

function main() -> int {
  run(setup())
}

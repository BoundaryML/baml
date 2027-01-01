// Two function types that differ only in the order of their union members:
// the library indexes a union member by the order at each site, so each
// function type must be read with its own order.
@baml.bridge.Export
function order_ab(f: (map<string, int> | map<string, string>) -> int) -> int {
  f({"k": 1}) + f({"s": "v"})
}

@baml.bridge.Export
function order_ba(f: (map<string, string> | map<string, int>) -> int) -> int {
  f({"k": 2}) + f({"s": "w"})
}

@baml.bridge.Export
function order_fab() -> (bool) -> map<string, int> | map<string, string> throws never {
  (num: bool) -> map<string, int> | map<string, string> {
    if (num) { {"k": 1} } else { {"s": "v"} }
  }
}

@baml.bridge.Export
function order_fba() -> (bool) -> map<string, string> | map<string, int> throws never {
  (num: bool) -> map<string, string> | map<string, int> {
    if (num) { {"k": 2} } else { {"s": "w"} }
  }
}

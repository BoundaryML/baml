// Phase 2: Verify that baml.json.parse / stringify / stringify_pretty compile
// and lower correctly through TIR and MIR.

function parse_and_roundtrip(s: string) -> string {
  own j: json = baml.json.parse(s)
  baml.json.stringify(j)
}

function parse_and_roundtrip_pretty(s: string) -> string {
  own j: json = baml.json.parse(s)
  baml.json.stringify(j, indent = 2)
}

function match_parsed(s: string) -> string {
  own j: json = baml.json.parse(s)
  match (j) {
    borrow arr: json[] => baml.json.stringify(arr)
    borrow m: map<string, json> => baml.json.stringify(m)
    borrow n: int => "int"
    borrow bi: bigint => "bigint"
    borrow f: float => "float"
    borrow b: bool => "bool"
    borrow st: string => st
    null => "null"
  }
}

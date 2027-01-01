// Recursive aliases: unrolled once at the boundary, `unknown` at the inner
// references, where a value crosses self-described and the library checks
// it against the alias.

type RecList = int | RecList[]

@baml.bridge.Export
class Win {
  code: int
}

type RecResult = int | Win | RecResult[]

type MutualA = int | MutualB[]

type MutualB = string | MutualA[]

@baml.bridge.Export
class RecHolder {
  rec: RecList
  many: RecList[]
  named: map<string, RecResult>
  mutual: MutualA?
}

@baml.bridge.Export
function echo_rec(xs: RecList) -> RecList {
  xs
}

@baml.bridge.Export
function sum_list(l: RecList[]) -> int {
  let total = 0;
  for (let x in l) {
    total += sum_rec(x);
  }
  total
}

@baml.bridge.Export
function sum_rec(xs: RecList) -> int {
  match (xs) {
    let i: int => i,
    let l: RecList[] => sum_list(l),
  }
}

@baml.bridge.Export
function nest_rec(n: int) -> RecList {
  let out: RecList = n;
  for (let i = 0; i < n; i += 1) {
    out = [out];
  }
  out
}

@baml.bridge.Export
function echo_result(r: RecResult) -> RecResult {
  r
}

@baml.bridge.Export
function echo_mutual(a: MutualA) -> MutualA {
  a
}

@baml.bridge.Export
function echo_holder(h: RecHolder) -> RecHolder {
  h
}

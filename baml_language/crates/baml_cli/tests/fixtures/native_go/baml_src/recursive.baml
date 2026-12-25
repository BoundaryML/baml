// Recursive aliases (rule 7): a union-bodied one is its union's struct, any
// other a defined type. The library describes the body unrolled once; a
// reference inside it crosses self-describing.
type RecList = int | RecList[]
type Nested = Nested[]
type Tree = map<string, Tree>

function echo_rec_list(r: RecList) -> RecList {
  r
}

function rec_list_depth(r: RecList) -> int {
  match (r) {
    let n: int => 0,
    let items: RecList[] => {
      let deepest = 0;
      for (let i = 0; i < items.length(); i += 1) {
        let d = rec_list_depth(items[i]);
        if (d > deepest) { deepest = d; }
      }
      deepest + 1
    },
  }
}

function echo_nested(n: Nested) -> Nested {
  n
}

function echo_tree(t: Tree) -> Tree {
  t
}

function rec_list_through(r: RecList, f: (RecList) -> RecList) -> RecList {
  f(r)
}

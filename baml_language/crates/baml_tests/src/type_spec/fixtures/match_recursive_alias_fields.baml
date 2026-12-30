// A field typed by a recursive alias is matched by the shape the alias names
type NestedLists = NestedLists[]
type Tree = int | Tree[]

class Lists {
    f: NestedLists
}
class Holder {
    f: Tree
}

function lists_not_covered(c: Lists) -> int {
    let r = match (c) { Lists { f: [] } => 1 };
     // ^ !error
          //^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^ non-exhaustive
    r
}

function lists_covered(c: Lists) -> int {
    match (c) {
        Lists { f: [] } => 1,
        Lists { f: [_, ..] } => 2,
    }
}

function tree_members_cover(d: Holder) -> int {
    let r = match (d) {
     // ^ int
        Holder { f: let i: int } => i,
        Holder { f: let l: Tree[] } => 2,
    };
    r
}

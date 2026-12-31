// `implements baml.Clone {}` asks the compiler to write `clone`. What it can't
// write one for, and what can't be cloned.

class Plain {
    n: int,
}

class Holder {
    plain: Plain,
    plains: Plain[],
    either: Plain | int,
    ask: () -> int throws never,
    fine: string[],

    implements baml.Clone {} // error: four fields can't be cloned
}

class File {
    name: string,

    implements baml.Drop {
        function drop(last self) -> void throws never {}
    }

    implements baml.Clone {} // error: it has a `drop`
}

class ByHand {
    plain: Plain,

    implements baml.Clone {
        function clone(self) -> Self throws never {
            ByHand { plain: Plain { n: self.plain.n } }
        }
    }
}

class Box<T> {
    value: T,

    implements baml.Clone {}
}

class Outside {
    n: int,
}

implement baml.Clone for Outside {} // error: only the class's own block may be empty

function uses(good: Box<int>, bad: Box<Plain>, mixed: (Plain | int)[], some: (ByHand | int)[]) -> void {
    good.clone();
    bad.clone(); // error
    mixed.clone(); // error
    some.clone();
}

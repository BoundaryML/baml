// A `requires` argument may name an associated type that another target of the
// same `requires` list provides.
interface Source {
    type Item
    function pull(self) -> Self.Item throws never
}

interface Holds<T> {
    function held(self) -> T throws never
}

interface Batch<T> requires Source {
    function batch(self) -> T throws never
}

interface Beside requires Source, Holds<Self.Item> {}

// `Item` is reached through the target whose argument names it.
interface Through requires Batch<Self.Item[]> {}

interface Bounded<U extends Holds<Self.Item>> requires Through {
    function pick(self, u: U) -> Self.Item throws never
}

function beside<T extends Beside>(t: T) -> null throws never {
    let held = t.held();
     // ^^^^ (T as user.Source).Item
    null
}

function through<T extends Through>(t: T) -> null throws never {
    let batch = t.batch();
     // ^^^^^ (T as user.Source).Item[]
    null
}

class Ints {
    v: int
    implements Source {
        type Item = int
        function pull(self) -> int throws never { self.v }
    }
    implements Holds<int> {
        function held(self) -> int throws never { self.v }
    }
    implements Batch<int[]> {
        function batch(self) -> int[] throws never { [self.v] }
    }
    implements Beside {}
    implements Through {}
    implements Bounded<Ints> {
        function pick(self, u: Ints) -> int throws never { u.held() }
    }
}

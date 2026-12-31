// `Box<One>` is `Box<1>`, no `Box<int>`: naming a literal or a variant through
// an alias must not let an argument widen to its base.
enum Side {
    Left
    Right
}

interface Reset {
    function reset(self) -> null throws never
}

class Box<T> {
    v: T
}

type One = 1
type Leftward = Side.Left
type Whole = int

implement Reset for Box<int> {
    function reset(self) -> null throws never { null }
}

implement Reset for Box<Side> {
    function reset(self) -> null throws never { null }
}

function run<T extends Reset>(t: T) -> null throws never {
    t.reset()
}

function literal(b: Box<One>) -> null throws never {
    run(b)
//  ^^^^^^ implements: user.Box<user.One> does not implement user.Reset
}

function variant(b: Box<Leftward>) -> null throws never {
    run(b)
//  ^^^^^^ implements: user.Box<user.Leftward> does not implement user.Reset
}

function same(b: Box<Whole>) -> null throws never {
    let r = run(b);
     // ^ null
    r
}

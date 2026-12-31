// Syntax calls methods too, and what those read must be initialized before a
// global that uses the syntax. Every constant a method reads is declared
// after the globals that need it.
class Money {
    n: int,

    implements baml.ops.Add<Money> {
        type Output = int;

        function add(self, rhs: Money) -> int throws never {
            self.n + rhs.n + BASE
        }
    }

    implements baml.ops.Negate {
        type Output = int;

        function neg(self) -> int throws never {
            BASE - self.n
        }
    }

    implements baml.ops.Index<int> {
        type Output = int;

        function index(self, idx: int) -> int throws never {
            idx + BASE
        }
    }

    // `>=` is a default method, which calls this one.
    implements baml.ops.Compare {
        function cmp(self, other: Self) -> baml.ops.Ordering throws never {
            if (self.n + LIMIT > other.n) {
                baml.ops.Ordering.Greater
            } else {
                baml.ops.Ordering.Less
            }
        }
    }

    implements baml.ToString {
        function to_string(self) -> string throws never {
            LABEL
        }
    }
}

class Coin {
    implements baml.ops.Add<Money> {
        type Output = int;

        function add(self, rhs: Money) -> int throws never {
            rhs.n + COIN_BASE
        }
    }

    implements baml.ops.Add<Other> {
        type Output = int;

        function add(self, rhs: Other) -> int throws never {
            rhs.n + COIN_BASE
        }
    }
}

class Other {
    n: int,
}

// Compared, and printed, by what a container of it does.
class Tag {
    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            LIMIT == 10
        }

        function hash(self, state: baml.hash.Hasher) -> void throws never {}
    }

    implements baml.ToString {
        function to_string(self) -> string throws never {
            LABEL
        }
    }
}

// Have neither method of their own, so both go field by field.
class Wrap<T> {
    held: T,
}

class Adopts {
    held: Tag,

    implements baml.ToString {}
}

// Printed by its own method alone, so what `Quiet` reads is no cycle.
class Shown {
    quiet: Quiet,

    implements baml.ToString {
        function to_string(self) -> string throws never {
            "shown"
        }
    }
}

class Quiet {
    implements baml.ToString {
        function to_string(self) -> string throws never {
            SHOWN_TEXT
        }
    }
}

// `x == null` calls no method, so this one reading `ABSENT` is no cycle.
class Unasked {
    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            ABSENT
        }

        function hash(self, state: baml.hash.Hasher) -> void throws never {}
    }
}

class Tally {
    n: int,

    implements baml.ops.Add<int> {
        type Output = Tally;

        function add(self, rhs: int) -> Tally throws never {
            Tally {
                n: self.n + rhs + BASE,
            }
        }
    }
}

class Countdown {
    left: int,

    implements baml.iter.Iterable {
        type Item = int;

        function iter(self) -> baml.iter.Iterator<Item = int> throws never {
            self
        }
    }

    implements baml.iter.Iterator {
        type Item = int;

        function next(self) -> int | baml.iter.Done throws never {
            if (self.left == 0) {
                return baml.iter.Done {};
            }
            self.left -= 1;
            STEP
        }
    }
}

function total_steps() -> int throws never {
    let total = 0;
    for (let step in Countdown { left: 3 }) {
        total += step;
    }
    total
}

function compound() -> int throws never {
    let tally = Tally { n: 1 };
    tally += 2;
    tally.n
}

function either(coin: Coin | Money) -> int throws never {
    coin + Money { n: 1 }
}

type Either = Coin | Money;

function either_alias(either: Either) -> int throws never {
    either + Money { n: 1 }
}

function either_argument(coin: Coin, rhs: Money | Other) -> int throws never {
    coin + rhs
}

function optional_index(money: Money?) -> int throws never {
    money?.[1] ?? 0
}

// Fields that lead back to their class, one at a larger type every time.
class Grow<T> { held: T, tail: Grow<(T, T)>? }
class Swap<A, B> { held: A, next: Swap<B, A>? }

// `T` is the type of no field, so a `Quoter` is never printed.
class Phantom<T> { next: Phantom<Quoter>? }
class Quoter {
    implements baml.ToString {
        function to_string(self) -> string throws never { PHANTOM_TEXT }
    }
}

// Only the inner `Node` holds a type whose method reads a global.
class Cell<T> { held: T }
class Node<T> { cell: Cell<T>, next: Node<bool>? }
implement baml.ToString for Cell<bool> {
    function to_string(self) -> string throws never { LABEL }
}

// A `Cell` in a `Cell`, the inner one of a larger type.
class Nest { cell: Cell<Tag[]> }

function is_absent(x: Unasked?) -> bool throws never {
    x == null
}

const SUM: int = Money { n: 1 } + Money { n: 2 };
const NEGATED: int = -Money { n: 1 };
const INDEXED: int = Money { n: 1 }[3];
const COMPARED: bool = Money { n: 1 } >= Money { n: 5 };
const TEXT: string = `is ${if (SUM > 0)}${Money { n: 1 }}${endif}`;
const STEPS: int = total_steps();
const COMPOUND: int = compound();
const EITHER: int = either(Coin {});
const EITHER_ALIAS: int = either_alias(Money { n: 1 });
const EITHER_ARGUMENT: int = either_argument(Coin {}, Other { n: 1 });
const OPTIONAL_INDEX: int = optional_index(Money { n: 1 });
const TUPLE_COMPARED: bool = (Money { n: 1 }, 1) > (Money { n: 5 }, 1);
const TUPLE_EQUAL: bool = (Tag {}, 1) == (Tag {}, 1);
const LIST_EQUAL: bool = [Tag {}] == [Tag {}];
const LIST_TEXT: string = `${[Tag {}]}`;
const FIELD_EQUAL: bool = Wrap { held: Tag {} } == Wrap { held: Tag {} };
const FIELD_TEXT: string = `${Wrap { held: Tag {} }}`;
const ADOPTED_TEXT: string = `${Adopts { held: Tag {} }}`;
const SHOWN_TEXT: string = `${Shown { quiet: Quiet {} }}`;
const GROWN_TEXT: string = `${Grow<Tag> { held: Tag {}, tail: null }}`;
const SWAPPED_TEXT: string = `${Swap<int, Tag> { held: 1, next: Swap<Tag, int> { held: Tag {}, next: null } }}`;
const PHANTOM_TEXT: string = `${Phantom<int> { next: null }}`;
const NODE_TEXT: string = `${Node<int> { cell: Cell<int> { held: 1 }, next: Node<bool> { cell: Cell<bool> { held: true }, next: null } }}`;
const NEST_TEXT: string = `${Cell<Nest> { held: Nest { cell: Cell<Tag[]> { held: [Tag {}] } } }}`;
const ABSENT: bool = is_absent(null);
const CALLED: int = (() -> int { Money { n: 3 } + Money { n: 4 } })();

const BASE: int = "abcdefghij".length() * 10;
const COIN_BASE: int = "abcdefghij".length() * 5;
const LIMIT: int = "abcdefghij".length();
const LABEL: string = "money".to_upper_case();
const STEP: int = "abcdefg".length();

testset "globals read by methods that syntax calls" {
    test "are initialized first" {
        assert.equal(SUM, 103);
        assert.equal(NEGATED, 99);
        assert.equal(INDEXED, 103);
        assert.is_true(COMPARED);
        assert.equal(TEXT, "is MONEY");
        assert.equal(STEPS, 21);
        assert.equal(COMPOUND, 103);
        assert.equal(EITHER, 51);
        assert.equal(EITHER_ALIAS, 102);
        assert.equal(EITHER_ARGUMENT, 51);
        assert.equal(OPTIONAL_INDEX, 101);
        assert.is_true(TUPLE_COMPARED);
        assert.is_true(TUPLE_EQUAL);
        assert.is_true(LIST_EQUAL);
        assert.equal(LIST_TEXT, "[MONEY]");
        assert.is_true(FIELD_EQUAL);
        assert.equal(FIELD_TEXT, "Wrap { held: MONEY }");
        assert.equal(ADOPTED_TEXT, "Adopts { held: MONEY }");
        assert.equal(SHOWN_TEXT, "shown");
        assert.equal(GROWN_TEXT, "Grow { held: MONEY, tail: null }");
        assert.equal(SWAPPED_TEXT, "Swap { held: 1, next: Swap { held: MONEY, next: null } }");
        assert.equal(PHANTOM_TEXT, "Phantom { next: null }");
        assert.equal(NODE_TEXT, "Node { cell: Cell { held: 1 }, next: Node { cell: MONEY, next: null } }");
        assert.equal(NEST_TEXT, "Cell { held: Nest { cell: Cell { held: [MONEY] } } }");
        assert.is_true(ABSENT);
        assert.equal(CALLED, 107)
    }
}

// `a` has no type wherever it is read, so the cycle is the only error.
test "a global that needs itself is reported once, whoever reads it" {
    let globals = "const a = [f];\nfunction f() -> int { let n: string = a.length(); 1 }\n";
    let reader = "function aa_reader() -> int { a.length() }\n";
    assert.equal(root.compiler.CompileDiagnostics({ "main.baml": globals }).length(), 1);
    assert.equal(root.compiler.CompileDiagnostics({ "main.baml": globals + reader }).length(), 1)
}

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

const SUM: int = Money { n: 1 } + Money { n: 2 };
const NEGATED: int = -Money { n: 1 };
const INDEXED: int = Money { n: 1 }[3];
const COMPARED: bool = Money { n: 1 } >= Money { n: 5 };
const TEXT: string = `is ${if (SUM > 0)}${Money { n: 1 }}${endif}`;
const STEPS: int = total_steps();
const COMPOUND: int = compound();
const EITHER: int = either(Coin {});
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
        assert.equal(CALLED, 107)
    }
}

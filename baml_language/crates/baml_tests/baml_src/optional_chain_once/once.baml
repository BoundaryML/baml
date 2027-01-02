// What stands before a `?.` is evaluated once: the value tested for null is
// the value the rest of the chain uses.

interface OcGreets {
    function greet(self) -> string throws never;
}

class OcItem {
    name: string,
    next: OcItem | null,
    scores: int[] | null,
    shout: (() -> string throws never) | null,

    function hello(self) -> string {
        self.name
    }

    function pick<T>(self, own v: T) -> T {
        v
    }

    function add(self, n: int) -> int {
        n + 1
    }

    implements OcGreets {
        function greet(self) -> string throws never {
            "hi " + self.name
        }
    }
}

class OcCounter {
    mut calls: int,

    function bump(mut self) -> int {
        self.calls += 1;
        self.calls
    }

    function item(mut self) -> OcItem | null {
        self.calls += 1;
        OcItem {
            name: "n",
            next: null,
            scores: [7],
            shout: null,
        }
    }

    // Present the first time, null after: a second evaluation shows.
    function once(mut self) -> OcItem | null {
        self.calls += 1;
        if (self.calls == 1) {
            OcItem {
                name: "first",
                next: OcItem {
                    name: "second",
                    next: null,
                    scores: null,
                    shout: null,
                },
                scores: [7],
                shout: () -> string throws never { "loud" },
            }
        } else {
            null
        }
    }

    function list(mut self) -> int[] | null {
        self.calls += 1;
        if (self.calls == 1) {
            [10, 20]
        } else {
            null
        }
    }

    function table(mut self) -> map<string, int> | null {
        self.calls += 1;
        if (self.calls == 1) {
            { "a": 5 }
        } else {
            null
        }
    }

    function greeter(mut self) -> OcGreets | null {
        self.calls += 1;
        if (self.calls == 1) {
            OcItem {
                name: "g",
                next: null,
                scores: null,
                shout: null,
            }
        } else {
            null
        }
    }
}

function oc_counter() -> OcCounter {
    OcCounter { calls: 0 }
}

test "method_receiver_is_evaluated_once" {
    own c = oc_counter();
    assert.equal(c.once()?.hello(), "first");
    assert.equal(c.calls, 1)
}

test "generic_method_receiver_is_evaluated_once" {
    own c = oc_counter();
    assert.equal(c.once()?.pick<int>(3), 3);
    assert.equal(c.calls, 1)
}

test "builtin_receivers_are_evaluated_once" {
    own l = oc_counter();
    assert.equal(l.list()?.at(1), 20);
    assert.equal(l.calls, 1);
    own n = oc_counter();
    assert.equal(n.list()?.length(), 2);
    assert.equal(n.calls, 1);
    own m = oc_counter();
    assert.equal(m.table()?.get("a"), 5);
    assert.equal(m.calls, 1)
}

test "interface_receiver_is_evaluated_once" {
    own c = oc_counter();
    assert.equal(c.greeter()?.greet(), "hi g");
    assert.equal(c.calls, 1)
}

class OcMaker {
    mut calls: int,

    function callback(mut self) -> ((int) -> int throws never) | null {
        self.calls += 1;
        if (self.calls == 1) {
            (n: int) -> int throws never { n * 2 }
        } else {
            null
        }
    }
}

test "an_optional_callee_is_evaluated_once" {
    own m = OcMaker { calls: 0 };
    assert.equal(m.callback()?.(4), 8);
    assert.equal(m.calls, 1);
    assert.equal(m.callback()?.(4), null);
    assert.equal(m.calls, 2);
    own c = oc_counter();
    assert.equal(c.once()?.shout?.(), "loud");
    assert.equal(c.calls, 1)
}

test "every_link_of_a_chain_is_evaluated_once" {
    own c = oc_counter();
    assert.equal(c.once()?.next?.hello(), "second");
    assert.equal(c.calls, 1);
    own d = oc_counter();
    assert.equal(d.once()?.scores?.at(0), 7);
    assert.equal(d.calls, 1)
}

test "arguments_are_evaluated_once_after_the_receiver" {
    own c = oc_counter();
    assert.equal(c.item()?.add(c.bump()), 3);
    assert.equal(c.calls, 2)
}

test "a_nested_chain_in_an_argument_is_evaluated_once" {
    own c = oc_counter();
    own inner = oc_counter();
    assert.equal(
        c.once()?.pick<string | null>(inner.once()?.hello()),
        "first",
    );
    assert.equal(c.calls, 1);
    assert.equal(inner.calls, 1)
}

// User `Equals` and `ToString` hooks that suspend (sleep) in the middle of a
// map write or a string interpolation still complete with the right result.
// Overwriting an existing key hashes the new key once and compares it once.

class Counter {
    hashes: baml.sync.Mutex<int>,
    eqs: baml.sync.Mutex<int>,

    function new() -> Counter {
        Counter {
            hashes: baml.sync.Mutex.new(0),
            eqs: baml.sync.Mutex.new(0),
        }
    }

    implements baml.Clone {
        function clone(self) -> Self throws never {
            Counter {
                hashes: self.hashes.clone(),
                eqs: self.eqs.clone(),
            }
        }
    }
}

class SuspendingKey {
    id: int,
    ctr: Counter,

    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool {
            self.ctr.eqs.with((g) -> {
                g += 1;
            });
            baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
            self.id == other.id
        }

        function hash(self, state: baml.hash.Hasher) -> void {
            self.ctr.hashes.with((g) -> {
                g += 1;
            });
            baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
            self.id.hash(state);
        }
    }

    implements baml.ToString {
        function to_string(self) -> string {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
            `SK(${self.id})`
        }
    }
}

// Returns "hashes,eqs,value" for the overwrite of an existing key.
function overwrite_counts() -> string {
    own ctr = Counter.new();
    own m: map<SuspendingKey, int> = {};
    own k1 = SuspendingKey { id: 7, ctr: ctr.clone() };
    own k2 = SuspendingKey { id: 7, ctr: ctr.clone() };
    own k_lookup = SuspendingKey { id: 7, ctr: ctr.clone() };
    m[k1] = 10;
    ctr.hashes.with((h) -> {
        h = 0;
    });
    ctr.eqs.with((e) -> {
        e = 0;
    });
    m[k2] = 20;
    own h_count = ctr.hashes.with((h) -> {
        h
    });
    own e_count = ctr.eqs.with((e) -> {
        e
    });
    `${h_count},${e_count},${m[k_lookup]}`
}

test "overwriting a key with suspending hooks hashes once and compares once" {
    assert.equal(overwrite_counts(), "1,1,20")
}

test "a suspending to_string hook renders in interpolation" {
    own k = SuspendingKey { id: 7, ctr: Counter.new() };
    assert.equal(`${k}`, "SK(7)")
}

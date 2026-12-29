// User `Equals` and `ToString` hooks that suspend (sleep) in the middle of a
// map write or a string interpolation still complete with the right result.
// Overwriting an existing key hashes the new key once and compares it once.

class Counter {
    hashes: int,
    eqs: int,
}

class SuspendingKey {
    id: int,
    ctr: baml.sync.Mutex<Counter>,

    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool {
            self.ctr.with((mut c: Counter) -> void { c.eqs += 1; });
            baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
            self.id == other.id
        }

        function hash(self, state: baml.hash.Hasher) -> void {
            self.ctr.with((mut c: Counter) -> void { c.hashes += 1; });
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
    let ctr = baml.sync.Mutex.new(Counter { hashes: 0, eqs: 0 });
    let m: map<SuspendingKey, int> = {};
    let k1 = SuspendingKey { id: 7, ctr: ctr };
    let k2 = SuspendingKey { id: 7, ctr: ctr };
    m[k1.clone()] = 10;
    ctr.with((mut c: Counter) -> void {
        c.hashes = 0;
        c.eqs = 0;
    });
    m[k2] = 20;
    let (let h, let e) = ctr.with((mut c: Counter) -> (int, int) { (c.hashes, c.eqs) });
    `${h},${e},${m[k1]}`
}

test "overwriting a key with suspending hooks hashes once and compares once" {
    assert.equal(overwrite_counts(), "1,1,20")
}

test "a suspending to_string hook renders in interpolation" {
    let k = SuspendingKey { id: 7, ctr: baml.sync.Mutex.new(Counter { hashes: 0, eqs: 0 }) };
    assert.equal(`${k}`, "SK(7)")
}

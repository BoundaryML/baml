class Key {
    id: int,
    implements baml.Clone {}
    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            self.id == other.id
        }
        function hash(self, state: baml.hash.Hasher) -> void throws never {
            self.id.hash(state)
        }
    }
}

class Val {
    mut items: int[],
    implements baml.Clone {}
}

function run_case() -> string throws never {
    own m: map<Key, Val> = {};
    m.set(own Key { id: 1 }, own Val { items: [10] });
    m.set(own Key { id: 2 }, own Val { items: [20, 30] });

    own ks = m.keys();
    own vs = m.values();
    own es = m.entries();

    // Mutate and drop `m` before consuming the iterators!
    m.clear();
    drop m;

    own k_out: string[] = [];
    for (own k in ks) {
        k_out.push(k.id.to_string());
    }
    own v_out: string[] = [];
    for (own v in vs) {
        v.items.push(99);
        v_out.push(v.items.length().to_string());
    }
    own e_out: string[] = [];
    for (own pair in es) {
        e_out.push(`${pair.0.id}:${pair.1.items[0]}`);
    }
    `${k_out.join(",")}|${v_out.join(",")}|${e_out.join(",")}`
}

test "map_iterators_clone_gate_and_no_uaf" {
    assert.equal(run_case(), "1,2|2,3|1:10,2:20")
}

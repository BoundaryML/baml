// Maps keyed by classes, arrays and maps: growth past the linear-scan size
// into the indexed table, and custom `Equals`/`Hash` that allocate (so
// collections run in the middle of map operations).

class CkKey {
    id: int,
    name: string,
}

class CkOuterKey {
    inner: CkKey,
    tag: int,
}

class CkQName {
    ns: string[],
    name: string,
}

class CkCustomKey {
    id: int,
    label: string,

    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            let junk = [`eq:${self.label}`, `other:${other.label}`];
            let _ = junk.join("-");
            self.id == other.id
        }
        function hash(self, state: baml.hash.Hasher) -> void throws never {
            let junk = [`h:${self.label}`, "alloc-padding-for-gc-stress-long-string"];
            let _ = junk.join(":");
            self.id.hash(state);
        }
    }
}

function ck_structural_map() -> map<CkKey, int> {
    let m: map<CkKey, int> = {};
    m[CkKey { id: 1, name: "a" }] = 10;
    m[CkKey { id: 2, name: "b" }] = 20;
    m[CkKey { id: 1, name: "a" }] = 100;
    let i = 10;
    while (i < 22) {
        m[CkKey { id: i, name: `k${i}` }] = i;
        i += 1;
    }
    m
}

function ck_custom_map() -> map<CkCustomKey, int> {
    let cm: map<CkCustomKey, int> = {};
    cm[CkCustomKey { id: 42, label: "first" }] = 111;
    cm[CkCustomKey { id: 42, label: "second-different-label" }] = 222;
    let j = 0;
    while (j < 12) {
        cm[CkCustomKey { id: 100 + j, label: `item-${j}` }] = j * 10;
        j += 1;
    }
    cm
}

test "structural_class_keys_overwrite_and_grow_past_eight_entries" {
    let m = ck_structural_map();
    assert.equal(m.length(), 14);
    assert.equal(m[CkKey { id: 1, name: "a" }], 100);
    assert.equal(m[CkKey { id: 2, name: "b" }], 20);
    assert.equal(m[CkKey { id: 15, name: "k15" }], 15);
    assert.is_true(m.has(CkKey { id: 2, name: "b" }));
    assert.is_true(!m.has(CkKey { id: 3, name: "c" }))
}

test "nested_structural_class_key" {
    let nm: map<CkOuterKey, int> = {};
    nm[CkOuterKey { inner: CkKey { id: 7, name: "x" }, tag: 9 }] = 21;
    assert.equal(nm[CkOuterKey { inner: CkKey { id: 7, name: "x" }, tag: 9 }], 21);
    assert.is_true(!nm.has(CkOuterKey { inner: CkKey { id: 7, name: "x" }, tag: 10 }))
}

test "custom_equality_keys_ignore_the_label_and_overwrite" {
    let cm = ck_custom_map();
    assert.equal(cm.length(), 13);
    assert.equal(cm[CkCustomKey { id: 42, label: "third-lookup" }], 222);
    assert.is_true(cm.has(CkCustomKey { id: 105, label: "different" }));
    assert.equal(cm[CkCustomKey { id: 105, label: "other" }], 50)
}

test "custom_equality_keys_delete_and_get_or_insert" {
    let cm = ck_custom_map();
    assert.equal(cm.delete(CkCustomKey { id: 105, label: "removed" }) ?? -1, 50);
    assert.is_true(!cm.has(CkCustomKey { id: 105, label: "gone" }));
    assert.equal(cm.get_or_insert(CkCustomKey { id: 42, label: "goi-hit" }, 999), 222);
    assert.equal(cm.get_or_insert(CkCustomKey { id: 105, label: "goi-miss" }, 777), 777);
    assert.equal(cm.length(), 13)
}

test "array_and_class_with_array_field_keys" {
    let am: map<int[], int> = {};
    am[[1, 2, 3]] = 31;
    am[[4, 5]] = 45;
    assert.equal(am[[1, 2, 3]] + am[[4, 5]], 76);

    let qm: map<CkQName, int> = {};
    qm[CkQName { ns: ["baml", "http"], name: "Request" }] = 88;
    assert.equal(qm[CkQName { ns: ["baml", "http"], name: "Request" }], 88);
    assert.is_true(!qm.has(CkQName { ns: ["baml", "net"], name: "Request" }))
}

test "map_keys_ignore_insertion_order" {
    let mm: map<map<string, int>, int> = {};
    mm[{ "a": 1, "b": 2 }] = 55;
    assert.equal(mm[{ "b": 2, "a": 1 }], 55);
    assert.is_true(!mm.has({ "a": 1, "b": 3 }))
}

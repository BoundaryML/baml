// Every kind of value works as a map key under the universal `Equals` and
// `Hash`, and its identity survives collections.

type UmIntOrStr = int | string
type UmStrOrInt = string | int

class UmPair {
    x: int,
    y: string,

    function get_x(self) -> int throws never { self.x }
}

class UmCustomEqHash {
    id: int,
    note: string,

    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            self.id == other.id
        }
        function hash(self, state: baml.hash.Hasher) -> void throws never {
            self.id.hash(state);
        }
    }
}

function um_put_and_get<K, V extends baml.Clone>(mut m: map<K, V>, own k: K, lookup: K, own v: V) -> V throws never {
    m[k] = v;
    m[lookup].clone()
}

function um_id_fn<T>(own x: T) -> T throws never { x }

function um_hash_any(v: unknown) -> int throws never {
    own h = baml.hash.DefaultHasher.new();
    baml._hash_structural_default(v, h);
    h.finish()
}

test "tuple_keys_through_an_unbounded_generic_map" {
    own tm: map<(int, string), int> = {};
    assert.equal(um_put_and_get(mut tm, (1, "a"), (1, "a"), 10), 10);
    assert.equal(tm[(1, "a")], 10);
    assert.is_true(!tm.has((1, "b")))
}

test "type_keys_equal_up_to_union_order_and_alias" {
    own tym: map<reflect.Type, string> = {};
    tym[reflect.Type.of<UmIntOrStr>()] = "union";
    tym[reflect.Type.of<int>()] = "int";
    assert.equal(tym[reflect.Type.of<UmStrOrInt>()], "union");
    assert.equal(tym[reflect.Type.of<string | int>()], "union");
    assert.equal(tym[reflect.Type.of<int>()], "int");
    assert.equal(
        um_hash_any(reflect.Type.of<UmIntOrStr>()),
        um_hash_any(reflect.Type.of<UmStrOrInt>())
    )
}

test "closure_keys_hit_by_identity_across_collections" {
    own base = 7;
    own c1 = (x: int) -> int throws never { x + base };
    own c2 = (x: int) -> int throws never { x + base };
    own before = um_hash_any(c1);
    own cm: map<(int) -> int throws never, string> = {};
    cm[c1] = "c1";
    baml.sys.collect_garbage();
    assert.is_true(!cm.has(c2));
    own checked = false;
    for (borrow (k, _) in cm) {
        assert.equal(cm[k], "c1");
        assert.equal(um_hash_any(k), before);
        checked = true;
    }
    assert.is_true(checked)
}

test "rust_instance_keys_hit_by_identity_across_collections" {
    own r1 = baml.hash.DefaultHasher.new();
    own r2 = baml.hash.DefaultHasher.new();
    own before = um_hash_any(r1);
    own rm: map<baml.hash.DefaultHasher, int> = {};
    rm[r1] = 101;
    baml.sys.collect_garbage();
    assert.is_true(!rm.has(r2));
    own checked = false;
    for (borrow (k, _) in rm) {
        assert.equal(rm[k], 101);
        assert.equal(um_hash_any(k), before);
        checked = true;
    }
    assert.is_true(checked)
}

test "generic_function_values_and_bound_methods_as_keys" {
    own fm: map<unknown, string> = {};
    fm[um_id_fn<UmIntOrStr>] = "gen_union";
    fm[um_id_fn<int>] = "gen_int";
    own p1 = UmPair { x: 1, y: "a" };
    own p2 = UmPair { x: 1, y: "a" };
    borrow bm1 = p1.get_x;
    borrow bm2 = p1.get_x;
    borrow bm3 = p2.get_x;
    borrow bmm: map<unknown, string> = { (bm1): "bm_p1" };
    baml.sys.collect_garbage();
    assert.equal(fm[um_id_fn<UmStrOrInt>], "gen_union");
    assert.equal(fm[um_id_fn<int>], "gen_int");
    assert.equal(bmm[bm2], "bm_p1");
    assert.is_true(!bmm.has(bm3))
}

test "nan_and_negative_zero_normalize_in_an_unknown_keyed_map" {
    own um: map<unknown, int> = {};
    um[-0.0] = 11;
    um[float.nan()] = 22;
    um[UmCustomEqHash { id: 5, note: "first" }] = 33;
    assert.equal(um[0.0], 11);
    assert.equal(um[float.parse("NaN")], 22);
    assert.equal(um[UmCustomEqHash { id: 5, note: "second" }], 33)
}

test "future_keys_hit_by_identity_across_collections" {
    scope {
        own fut1 = spawn { 1 };
        own fut2 = spawn { 1 };
        own fut_map: map<baml.future.Future<int, never>, string> = {};
        fut_map[fut1] = "f1";
        baml.sys.collect_garbage();
        own checked = false;
        for (borrow (k, _) in fut_map) {
            assert.equal(fut_map[k], "f1");
            checked = true;
        }
        assert.is_true(checked);
        assert.is_true(!fut_map.has(fut2));
        for (own (f, _) in fut_map) {
            own _ = await f;
        }
        own _ = await fut2;
    }
}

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

function um_put_and_get<K, V>(mut m: map<K, V>, k: K, v: V) -> V throws never {
    m[k.clone()] = v.clone();
    m[k].clone()
}

function um_id_fn<T>(x: T) -> T throws never { x.clone() }

function um_hash_any(v: unknown) -> int throws never {
    let h = baml.hash.DefaultHasher.new();
    baml._hash_structural_default(v, h);
    h.finish()
}

test "tuple_keys_through_an_unbounded_generic_map" {
    let tm: map<(int, string), int> = {};
    assert.equal(um_put_and_get(mut tm, (1, "a"), 10), 10);
    assert.equal(tm[(1, "a")], 10);
    assert.is_true(!tm.has((1, "b")))
}

test "type_keys_equal_up_to_union_order_and_alias" {
    let tym: map<reflect.Type, string> = {};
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
    let base = 7;
    let c1 = (x: int) -> int throws never { x + base };
    let c2 = (x: int) -> int throws never { x + base };
    let cm: map<(int) -> int throws never, string> = {};
    cm[c1] = "c1";
    let before = um_hash_any(c1);
    baml.sys.collect_garbage();
    assert.equal(cm[c1], "c1");
    assert.is_true(!cm.has(c2));
    assert.equal(um_hash_any(c1), before)
}

test "rust_instance_keys_hit_by_identity_across_collections" {
    let r1 = baml.hash.DefaultHasher.new();
    let r2 = baml.hash.DefaultHasher.new();
    let rm: map<baml.hash.DefaultHasher, int> = {};
    rm[r1] = 101;
    let before = um_hash_any(r1);
    baml.sys.collect_garbage();
    assert.equal(rm[r1], 101);
    assert.is_true(!rm.has(r2));
    assert.equal(um_hash_any(r1), before)
}

test "generic_function_values_and_bound_methods_as_keys" {
    let fm: map<unknown, string> = {};
    fm[um_id_fn<UmIntOrStr>] = "gen_union";
    fm[um_id_fn<int>] = "gen_int";
    let p1 = UmPair { x: 1, y: "a" };
    let p2 = UmPair { x: 1, y: "a" };
    let bm1 = p1.get_x;
    let bm2 = p1.get_x;
    let bm3 = p2.get_x;
    fm[bm1] = "bm_p1";
    baml.sys.collect_garbage();
    assert.equal(fm[um_id_fn<UmStrOrInt>], "gen_union");
    assert.equal(fm[um_id_fn<int>], "gen_int");
    assert.equal(fm[bm2], "bm_p1");
    assert.is_true(!fm.has(bm3))
}

test "nan_and_negative_zero_normalize_in_an_unknown_keyed_map" {
    let um: map<unknown, int> = {};
    um[-0.0] = 11;
    um[float.nan()] = 22;
    um[UmCustomEqHash { id: 5, note: "first" }] = 33;
    assert.equal(um[0.0], 11);
    assert.equal(um[float.parse("NaN")], 22);
    assert.equal(um[UmCustomEqHash { id: 5, note: "second" }], 33)
}

test "future_keys_hit_by_identity_across_collections" {
    let fut1 = spawn { 1 };
    let fut2 = spawn { 1 };
    let fut_map: map<baml.future.Future<int, never>, string> = {};
    fut_map[fut1] = "f1";
    baml.sys.collect_garbage();
    assert.equal(fut_map[fut1], "f1");
    assert.is_true(!fut_map.has(fut2));
    let _ = await fut1;
    let _ = await fut2;
}

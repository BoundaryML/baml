// The stress project through the TypeScript native SDK: every nesting of
// alias, optional and union round-trips; names that collide with the
// generated code or JS built-ins work; functions the library cannot run say
// why.
import { describe, expect, it } from "vitest";
import * as s from "./baml_sdk/index.js";
import { Color, Holder, Named, NativeUnavailableError, BamlError, BamlPanic, BamlType } from "./baml_sdk/index.js";
import { Twin as TwinA } from "./baml_sdk/twin_a/index.js";
import { Twin as TwinB } from "./baml_sdk/twin_b/index.js";

const cases: [string, (x: any) => any, unknown[]][] = [
  ["u_alias", s.u_alias_sync, [1, "a", true]],
  ["u_alias_null", s.u_alias_null_sync, [1, "a", true, null]],
  ["u_opt_union", s.u_opt_union_sync, [1, "a", true, null]],
  ["u_opt_alias", s.u_opt_alias_sync, [1, "a", null]],
  ["u_alias_of_opt", s.u_alias_of_opt_sync, [1, "a", 1.5, null]],
  ["u_opt_outer", s.u_opt_outer_sync, [1, "a", false, null]],
  ["u_two_aliases", s.u_two_aliases_sync, [1, "a", null]],
  ["u_two_opts", s.u_two_opts_sync, [1, "a", null]],
  ["u_list", s.u_list_sync, [[], [1, "a", true]]],
  ["u_map", s.u_map_sync, [{}, { k: 1, l: "a", m: null }]],
  ["u_list_or_scalar", s.u_list_or_scalar_sync, [1, "a", [1, "b"]]],
  ["u_list_opt_union", s.u_list_opt_union_sync, [[], [1, "a", true, null]]],
  ["u_alias_opt_union", s.u_alias_opt_union_sync, [1, "a", true, null, 1.5]],
  ["u_lit", s.u_lit_sync, ["red", "green"]],
  ["u_one_lit", s.u_one_lit_sync, ["only"]],
  ["u_enum_or_null", s.u_enum_or_null_sync, [Color.Red, null]],
  ["p_int", s.p_int_sync, [0, -(2 ** 53) + 1, 2 ** 53 - 1]],
  ["p_float", s.p_float_sync, [0, -1.5]],
  ["p_bool", s.p_bool_sync, [true, false]],
  ["p_string", s.p_string_sync, ["", "héllo", "\0"]],
  ["p_bytes", s.p_bytes_sync, [new Uint8Array([]), new Uint8Array([0, 255])]],
  ["p_bigint", s.p_bigint_sync, [0n, -(2n ** 100n), 2n ** 100n]],
  ["p_null", s.p_null_sync, [null]],
  ["p_unknown", s.p_unknown_sync, [null, 1, "a", [1, { k: 2.5 }], 2n ** 70n, 2n ** 62n + 1n, -(2n ** 63n)]],
];

describe("native stress", () => {
  for (const [name, fn, values] of cases) {
    it(`${name} round-trips`, () => {
      for (const v of values) expect(fn(v)).toEqual(v);
    });
  }

  it("tuples, classes and own keys", async () => {
    expect(s.u_tuples_sync([1, "a"])).toEqual([1, "a"]);
    expect(s.u_tuples_sync([1, "a", true])).toEqual([1, "a", true]);
    const h = new Holder({ a: 1, b: null, c: "x", d: [1, null, "s"], e: { k: null, l: 2 } });
    expect(s.u_holder_sync(h)).toEqual(h);
    const h2 = new Holder({ a: "a", b: true, c: null, d: [], e: {} });
    expect(s.u_holder_sync(h2)).toEqual(h2);
    expect(await s.u_holder(h2)).toEqual(h2);
    const n = new Named({ toString: null, hasOwnProperty: 3, valueOf: "v" } as any);
    expect(s.named_sync(n)).toEqual(n);
    const m = JSON.parse('{"__proto__": "x", "constructor": "y"}');
    const back = s.proto_keys_sync(m);
    expect(Object.keys(back)).toEqual(["__proto__", "constructor"]);
    expect(back["__proto__"]).toBe("x");
  });

  it("async calls of functions that never wait, all at once", async () => {
    const values = Array.from({ length: 200 }, (_, i) => [i, `s${i}`, i % 2 === 0, null][i % 4]);
    expect(await Promise.all(values.map((v) => s.u_alias_null(v as any)))).toEqual(values);
    expect(await Promise.all(["aaaa", "bb", "c"].map((v) => s.p_string(v)))).toEqual(["aaaa", "bb", "c"]);
  });

  it("refuses values that do not fit", () => {
    expect(() => s.u_one_lit_sync("other" as any)).toThrow(TypeError);
    expect(() => s.p_null_sync(1 as any)).toThrow(TypeError);
    expect(() => s.u_alias_sync(1.5 as any)).toThrow(TypeError);
    expect(() => s.p_int_sync(2 ** 64)).toThrow(TypeError);
    expect(() => s.p_int_sync(2 ** 63)).toThrow(TypeError);
    expect(() => s.p_int_sync(1e300)).toThrow(TypeError);
    expect(s.p_int_sync(5n as any)).toBe(5);
    expect(() => s.p_bigint_sync(5 as any)).toThrow(TypeError);
    expect(() => s.u_map_sync(new Map([["k", 1]]) as any)).toThrow(TypeError);
    expect(() => s.p_string_sync("\ud800x")).toThrow(TypeError);
  });

  it("names that collide", async () => {
    expect(s.under_sync(1, 2, 3, 4, 5, 6)).toBe(21);
    expect(s.letters_sync(1, 1, 1, 1, 1, 1, 1, 1, 1)).toBe(9);
    expect(s.defaults_sync(1)).toBe(1123);
    expect(s.defaults_sync(1, {})).toBe(1123);
    expect(s.defaults_sync(1, { valueOf: 4 })).toBe(1124);
    expect(s.defaults_sync(1, { $baml: {} })).toBe(1123);
    expect(s.builtins_sync(1, "s", true, 1)).toBe("s");
    await expect(s.initNative_(7)).resolves.toBe(7);
    expect(typeof s.initNative).toBe("function");
    expect(s.ensure_sync(3)).toBe(3);
    expect(s.prepare_sync(4)).toBe(4);
    expect(() => (s.p_int_sync as any)(1, { nope: 2 })).toThrow(/unknown optional argument/);
  });

  it("generic functions and methods run through instantiation", async () => {
    // The type arguments from `$types` or inferred from the values; the
    // library's derived function is called like any other.
    expect(s.generic_ident_sync(5)).toBe(5);
    expect(s.generic_ident_sync("x", { $types: { T: "string" } })).toBe("x");
    expect(s.generic_ident_sync([1, 2], { $types: { T: { list: "int" } } })).toEqual([1, 2]);
    expect(s.generic_ident_sync({ k: [1.5] })).toEqual({ k: [1.5] });
    expect(s.generic_ident_sync(null)).toBe(null);
    await expect(s.generic_ident(7, { $types: { T: "int" } })).resolves.toBe(7);
    expect(() => s.generic_ident_sync(1, { $types: { U: "int" } } as any)).toThrow(/unknown type parameter/);
    expect(() => s.generic_ident_sync(1, { $types: { T: Symbol("x") } } as any)).toThrow(
      /unsupported TypeScript type token/,
    );
    expect(() => s.generic_ident_sync("no" as any, { $types: { T: "int" } })).toThrow(/invalid argument/);
    // A generic class: the library's instances carry their type arguments.
    const b = s.gbox_of_sync(3);
    expect(b).toBeInstanceOf(s.GBox);
    expect(b.value).toBe(3);
    expect((b as any).$types).toEqual({ T: "int" });
    expect(b.get_sync()).toBe(3);
    await expect(b.get()).resolves.toBe(3);
    expect(s.gbox_value_sync(b)).toBe(3);
    const c = b.with_other_sync("s");
    expect(c.value).toBe("s");
    expect((c as any).$types).toEqual({ T: "string" });
    const m = s.GBox.make_sync([1], { $types: { V: { list: "int" } } });
    expect(m.value).toEqual([1]);
    expect((m as any).$types).toEqual({ T: { list: "int" } });
    // A receiver built here: its type argument from `$types`, or its value.
    expect(new s.GBox({ value: "h" }).get_sync()).toBe("h");
    expect(new s.GBox({ value: 1, $types: { T: "int" } }).with_other_sync(2.5, { $types: { U: "float" } }).value).toBe(2.5);
    expect(() => new s.GBox({ value: 1 }).with_other_sync(1, { $types: { U: "int" } })).toThrow(
      /requires a generic receiver/,
    );
    // Two instances of one generic class join to a union of instances, each
    // sent as its member.
    const picked = (s.generic_choose_sync as any)(s.gbox_of_sync(1), s.gbox_of_sync("x"));
    expect(picked.value).toBe(1);
    expect((picked as any).$types).toEqual({ T: "int" });
    // A host object with no BAML type is refused before the call, as today.
    class HostThing {
      n = 3;
    }
    expect(() => s.generic_ident_sync(new HostThing() as any)).toThrow(
      /argument `x`: cannot encode HostThing: it has no BAML type/,
    );
  });

  it("explicit type arguments through a BamlType, as today", () => {
    // The explicit form of a generic call: `$types` names each type
    // argument, by a type token or by a BamlType made from one.
    expect(s.generic_ident_sync(5, { $types: { T: BamlType.from("int") } })).toBe(5);
    expect(s.generic_ident_sync([1, 2], { $types: { T: BamlType.from("int").array() } })).toEqual([1, 2]);
    expect(s.generic_ident_sync(null, { $types: { T: BamlType.from("int").optional() } })).toBe(null);
    expect(s.generic_ident_sync(["a", 1], { $types: { T: BamlType.from({ tuple: ["string", "int"] }) } })).toEqual(["a", 1]);
    expect(() => s.generic_ident_sync("x" as any, { $types: { T: BamlType.from("int") } })).toThrow();
    // Its shape is checked when it is made.
    expect(() => BamlType.from({ tuple: [] })).toThrow(/unsupported TypeScript type token/);
    expect(() => BamlType.from("integer" as any)).toThrow(/unsupported TypeScript type token/);
    expect(String(BamlType.from("int"))).toBe("BamlType(<opaque>)");
    expect(() => JSON.stringify(BamlType.from("int"))).toThrow(/cannot be serialized/);
  });

  it("generic calls from many concurrent calls", async () => {
    const xs = Array.from({ length: 400 }, (_, i) => i);
    const got = await Promise.all(xs.map((i) => (i % 2 ? s.generic_ident(i) : s.gbox_of(i).then((b) => b.value))));
    expect(got).toEqual(xs);
  });

  for (const [name, why] of [
    ["gbox_or_int", "instance of a generic class"],
  ] as const) {
    it(`${name} says why it is not available`, async () => {
      expect(() => (s as any)[`${name}_sync`](null)).toThrow(NativeUnavailableError);
      expect(() => (s as any)[`${name}_sync`](null)).toThrow(new RegExp(why));
      await expect((s as any)[name](null)).rejects.toBeInstanceOf(NativeUnavailableError);
    });
  }

  it("unions of two lists, maps or tuples pick as today", () => {
    // Sent self-describing, a tuple member taking an array first (today's
    // JavaScript rule); the library picks by today's rule and refuses what
    // today refuses. Expected values taken from today's back end.
    expect(s.refused_lists_sync(["a"])).toBe(1);
    expect(s.refused_lists_sync([1])).toBe(1);
    expect(s.pick_lists_sync(["a"])).toEqual(["a"]);
    expect(s.pick_lists_sync([1, 2])).toEqual([1, 2]);
    expect(s.pick_maps_sync({ k: 1 })).toEqual({ k: 1 });
    expect(s.pick_maps_sync({ k: "v" })).toEqual({ k: "v" });
    expect(s.pick_tuples_sync([1, "a"])).toEqual([1, "a"]);
    expect(s.pick_tuples_sync(["a", 1])).toEqual(["a", 1]);
    expect(s.pick_field_sync(new s.HoldsLists({ v: [3] })).v).toEqual([3]);
    expect(s.pick_field_sync(new s.HoldsLists({ v: ["x"] })).v).toEqual(["x"]);
    expect(s.pick_in_list_sync([["a"], [1]])).toEqual([["a"], [1]]);
    expect(s.refused_optional_sync(null)).toBe(1);
    expect(s.refused_optional_sync({ k: "v" })).toBe(1);
    expect(s.refused_wider_sync(true)).toBe(1);
    expect(s.refused_wider_sync(["a", "b"])).toBe(1);
    expect(s.refused_wider_sync([1, 2])).toBe(1);
    expect(s.refused_in_map_sync({ k: [1] })).toBe(1);
    expect(s.refused_tuples_sync([1, "a"])).toBe(1);
    expect(s.refused_maps_sync({ k: 1 })).toBe(1);
    for (const bad of [[], [1.5], [1, "a"]]) expect(() => s.pick_lists_sync(bad as any)).toThrow();
    expect(() => s.pick_maps_sync({})).toThrow();
    expect(() => s.pick_tuples_sync(["a", "b"] as any)).toThrow();
    expect(() => s.pick_in_list_sync([[]])).toThrow();
  });

  it("a class with a private field crosses by its fields", () => {
    // The underscore means nothing: `Secret` (with `_token`) is a plain
    // class, built in JS or returned by BAML, with every field readable.
    expect(s.with_secret_sync(new s.Secret({ name: "n", _token: "t" }))).toBe("n");
    const x = s.make_secret_sync("n");
    expect(x).toBeInstanceOf(s.Secret);
    expect(x.name).toBe("n");
    expect(x._token).toBe("t");
    expect(s.with_secret_sync(x)).toBe("n");
    expect(() => s.with_duration_sync(null as any)).toThrow(TypeError);
  });

  it("two classes with one name in two namespaces keep their own methods", async () => {
    expect(TwinA.make_sync(3).tag_sync()).toBe("a3");
    expect((await TwinA.make(4)).n).toBe(4);
    expect(await new TwinA({ n: 5 }).tag()).toBe("a5");
    expect(TwinB.make_sync("x").tag_sync()).toBe("bx!");
    expect((await TwinB.make("y")).s).toBe("y!");
    expect(TwinB.make_sync("z")).toBeInstanceOf(TwinB);
  });

  it("bigint literals are checked on the host", () => {
    // The library reads any bigint for a bigint literal; today's back end
    // refuses another value, and so does this one.
    expect(s.lit_big_sync(5n)).toBe(5n);
    expect(s.lit_bigs_sync(2n)).toBe(2n);
    expect(s.lit_bigs_or_string_sync("x")).toBe("ok");
    expect(s.lit_bigs_or_string_sync(1n)).toBe("ok");
    expect(() => s.lit_big_sync(6n as any)).toThrow(/expected 5n/);
    expect(() => s.lit_big_sync(5 as any)).toThrow(TypeError);
    expect(() => s.lit_bigs_sync(3n as any)).toThrow(/not a member of 1n \| 2n/);
    expect(() => s.lit_bigs_or_string_sync(3n as any)).toThrow(/1n \| 2n \| string/);
  });

  it("runtime panics are panics", async () => {
    let err: any;
    try {
      s.panic_explicit_sync("boom");
    } catch (e) {
      err = e;
    }
    expect(err).toBeInstanceOf(BamlPanic);
    expect(err.className).toBe("baml.panics.UserPanic");
    expect(err.value.message).toBe("boom");
    expect(() => s.panic_divide_sync(0)).toThrow(BamlPanic);
    expect(() => s.panic_recurse_sync(0)).toThrow(BamlPanic);
    // The library reports these two as thrown strings, not panics (reported
    // to the library's owner); today's back end throws `BamlPanic`.
    expect(() => s.panic_index_sync(7)).toThrow(/IndexOutOfBounds/);
    expect(() => s.panic_map_key_sync("zz")).toThrow(/MapKeyNotFound/);
    await expect(s.panic_explicit("boom")).rejects.toBeInstanceOf(BamlPanic);
  });

  it("a union the library cannot receive is kept as a result", () => {
    expect(s.returns_lists_sync(true)).toEqual(["a"]);
    expect(s.returns_lists_sync(false)).toEqual([1]);
    expect(s.returns_maps_sync(true)).toEqual({ k: 1 });
    expect(s.returns_maps_sync(false)).toEqual({ k: "v" });
    expect(s.returns_tuples_sync(true)).toEqual([1, 2]);
    expect(s.returns_tuples_sync(false)).toEqual(["a", "b"]);
  });

  it("names that shadow Python, TypeScript or the generated code work", async () => {
    // names.baml: every Python and TypeScript keyword, builtin and prelude
    // name, and every helper the generated bodies use, that BAML accepts.
    const n = s.names_params_sync.length - 1; // the last parameter is $opts
    expect(n).toBeGreaterThan(150);
    const args = Array.from({ length: n }, (_, i) => i + 1);
    expect((s.names_params_sync as any)(...args)).toBe((n * (n + 1)) / 2);
    expect(s.names_defaults_sync(5)).toBe(5 + n);
    const f = s.names_make_fields_sync();
    expect(s.names_echo_fields_sync(f)).toEqual(f);
    expect(await s.names_echo_fields(f)).toEqual(f);
  });

  it("errors are exported from the root", () => {
    expect(new BamlError("x")).toBeInstanceOf(Error);
  });
});

// The stress project through the TypeScript native SDK: every nesting of
// alias, optional and union round-trips; names that collide with the
// generated code or JS built-ins work; functions the library cannot run say
// why.
import { describe, expect, it } from "vitest";
import * as s from "./baml_sdk/index.js";
import { Color, Holder, Named, NativeUnavailableError, BamlError, BamlPanic, BamlType } from "./baml_sdk/index.js";
import { Twin as TwinA } from "./baml_sdk/twin_a/index.js";
import { Twin as TwinB } from "./baml_sdk/twin_b/index.js";

const cases: [string, (x: any) => Promise<any>, unknown[]][] = [
  ["u_alias", s.u_alias, [1, "a", true]],
  ["u_alias_null", s.u_alias_null, [1, "a", true, null]],
  ["u_opt_union", s.u_opt_union, [1, "a", true, null]],
  ["u_opt_alias", s.u_opt_alias, [1, "a", null]],
  ["u_alias_of_opt", s.u_alias_of_opt, [1, "a", 1.5, null]],
  ["u_opt_outer", s.u_opt_outer, [1, "a", false, null]],
  ["u_two_aliases", s.u_two_aliases, [1, "a", null]],
  ["u_two_opts", s.u_two_opts, [1, "a", null]],
  ["u_list", s.u_list, [[], [1, "a", true]]],
  ["u_map", s.u_map, [{}, { k: 1, l: "a", m: null }]],
  ["u_list_or_scalar", s.u_list_or_scalar, [1, "a", [1, "b"]]],
  ["u_list_opt_union", s.u_list_opt_union, [[], [1, "a", true, null]]],
  ["u_alias_opt_union", s.u_alias_opt_union, [1, "a", true, null, 1.5]],
  ["u_lit", s.u_lit, ["red", "green"]],
  ["u_one_lit", s.u_one_lit, ["only"]],
  ["u_enum_or_null", s.u_enum_or_null, [Color.Red, null]],
  ["p_int", s.p_int, [0, -(2 ** 53) + 1, 2 ** 53 - 1]],
  ["p_float", s.p_float, [0, -1.5]],
  ["p_bool", s.p_bool, [true, false]],
  ["p_string", s.p_string, ["", "héllo", "\0"]],
  ["p_bytes", s.p_bytes, [new Uint8Array([]), new Uint8Array([0, 255])]],
  ["p_bigint", s.p_bigint, [0n, -(2n ** 100n), 2n ** 100n]],
  ["p_null", s.p_null, [null]],
  ["p_unknown", s.p_unknown, [null, 1, "a", [1, { k: 2.5 }], 2n ** 70n, 2n ** 62n + 1n, -(2n ** 63n)]],
];

describe("native stress", () => {
  for (const [name, fn, values] of cases) {
    it(`${name} round-trips`, async () => {
      for (const v of values) expect(await fn(v)).toEqual(v);
    });
  }

  it("tuples, classes and own keys", async () => {
    expect(await s.u_tuples([1, "a"])).toEqual([1, "a"]);
    expect(await s.u_tuples([1, "a", true])).toEqual([1, "a", true]);
    const h = new Holder({ a: 1, b: null, c: "x", d: [1, null, "s"], e: { k: null, l: 2 } });
    expect(await s.u_holder(h)).toEqual(h);
    const h2 = new Holder({ a: "a", b: true, c: null, d: [], e: {} });
    expect(await s.u_holder(h2)).toEqual(h2);
    const n = new Named({ toString: null, hasOwnProperty: 3, valueOf: "v" } as any);
    expect(await s.named(n)).toEqual(n);
    const m = JSON.parse('{"__proto__": "x", "constructor": "y"}');
    const back = await s.proto_keys(m);
    expect(Object.keys(back)).toEqual(["__proto__", "constructor"]);
    expect(back["__proto__"]).toBe("x");
  });

  it("async calls of functions that never wait, all at once", async () => {
    const values = Array.from({ length: 200 }, (_, i) => [i, `s${i}`, i % 2 === 0, null][i % 4]);
    expect(await Promise.all(values.map((v) => s.u_alias_null(v as any)))).toEqual(values);
    expect(await Promise.all(["aaaa", "bb", "c"].map((v) => s.p_string(v)))).toEqual(["aaaa", "bb", "c"]);
  });

  it("refuses values that do not fit", async () => {
    await expect(s.u_one_lit("other" as any)).rejects.toThrow(TypeError);
    await expect(s.p_null(1 as any)).rejects.toThrow(TypeError);
    await expect(s.u_alias(1.5 as any)).rejects.toThrow(TypeError);
    await expect(s.p_int(2 ** 64)).rejects.toThrow(TypeError);
    await expect(s.p_int(2 ** 63)).rejects.toThrow(TypeError);
    await expect(s.p_int(1e300)).rejects.toThrow(TypeError);
    expect(await s.p_int(5n as any)).toBe(5);
    await expect(s.p_bigint(5 as any)).rejects.toThrow(TypeError);
    await expect(s.u_map(new Map([["k", 1]]) as any)).rejects.toThrow(TypeError);
    await expect(s.p_string("\ud800x")).rejects.toThrow(TypeError);
  });

  it("names that collide", async () => {
    expect(await s.under(1, 2, 3, 4, 5, 6)).toBe(21);
    expect(await s.letters(1, 1, 1, 1, 1, 1, 1, 1, 1)).toBe(9);
    expect(await s.defaults(1)).toBe(1123);
    expect(await s.defaults(1, {})).toBe(1123);
    expect(await s.defaults(1, { valueOf: 4 })).toBe(1124);
    expect(await s.defaults(1, { $baml: {} })).toBe(1123);
    expect(await s.builtins(1, "s", true, 1)).toBe("s");
    await expect(s.initNative_(7)).resolves.toBe(7);
    expect(typeof s.initNative).toBe("function");
    expect(await s.ensure(3)).toBe(3);
    expect(await s.prepare(4)).toBe(4);
    await expect((s.p_int as any)(1, { nope: 2 })).rejects.toThrow(/unknown optional argument/);
  });

  it("generic functions and methods run through instantiation", async () => {
    // The type arguments from `$types` or inferred from the values; the
    // library's derived function is called like any other.
    expect(await s.generic_ident(5)).toBe(5);
    expect(await s.generic_ident("x", { $types: { T: "string" } })).toBe("x");
    expect(await s.generic_ident([1, 2], { $types: { T: { list: "int" } } })).toEqual([1, 2]);
    expect(await s.generic_ident({ k: [1.5] })).toEqual({ k: [1.5] });
    expect(await s.generic_ident(null)).toBe(null);
    await expect(s.generic_ident(7, { $types: { T: "int" } })).resolves.toBe(7);
    await expect(s.generic_ident(1, { $types: { U: "int" } } as any)).rejects.toThrow(/unknown type parameter/);
    await expect(s.generic_ident(1, { $types: { T: Symbol("x") } } as any)).rejects.toThrow(
      /unsupported TypeScript type token/,
    );
    await expect(s.generic_ident("no" as any, { $types: { T: "int" } })).rejects.toThrow(/invalid argument/);
    // A generic class: the library's instances carry their type arguments.
    const b = await s.gbox_of(3);
    expect(b).toBeInstanceOf(s.GBox);
    expect(b.value).toBe(3);
    expect((b as any).$types).toEqual({ T: "int" });
    await expect(b.get()).resolves.toBe(3);
    expect(await s.gbox_value(b)).toBe(3);
    const c = await b.with_other("s");
    expect(c.value).toBe("s");
    expect((c as any).$types).toEqual({ T: "string" });
    const m = await s.GBox.make([1], { $types: { V: { list: "int" } } });
    expect(m.value).toEqual([1]);
    expect((m as any).$types).toEqual({ T: { list: "int" } });
    // A receiver built here: its type argument from `$types`, or its value.
    expect(await new s.GBox({ value: "h" }).get()).toBe("h");
    expect((await new s.GBox({ value: 1, $types: { T: "int" } }).with_other(2.5, { $types: { U: "float" } })).value).toBe(2.5);
    await expect(new s.GBox({ value: 1 }).with_other(1, { $types: { U: "int" } })).rejects.toThrow(
      /requires a generic receiver/,
    );
    // Two instances of one generic class join to a union of instances, each
    // sent as its member.
    const picked = await (s.generic_choose as any)(await s.gbox_of(1), await s.gbox_of("x"));
    expect(picked.value).toBe(1);
    expect((picked as any).$types).toEqual({ T: "int" });
    // A host object with no BAML type is refused before the call, as today.
    class HostThing {
      n = 3;
    }
    await expect(s.generic_ident(new HostThing() as any)).rejects.toThrow(
      /argument `x`: cannot encode HostThing: it has no BAML type/,
    );
  });

  it("explicit type arguments through a BamlType, as today", async () => {
    // The explicit form of a generic call: `$types` names each type
    // argument, by a type token or by a BamlType made from one.
    expect(await s.generic_ident(5, { $types: { T: BamlType.from("int") } })).toBe(5);
    expect(await s.generic_ident([1, 2], { $types: { T: BamlType.from("int").array() } })).toEqual([1, 2]);
    expect(await s.generic_ident(null, { $types: { T: BamlType.from("int").optional() } })).toBe(null);
    expect(await s.generic_ident(["a", 1], { $types: { T: BamlType.from({ tuple: ["string", "int"] }) } })).toEqual(["a", 1]);
    await expect(s.generic_ident("x" as any, { $types: { T: BamlType.from("int") } })).rejects.toThrow();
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
      await expect((s as any)[name](null)).rejects.toBeInstanceOf(NativeUnavailableError);
      await expect((s as any)[name](null)).rejects.toThrow(new RegExp(why));
    });
  }

  it("unions of two lists, maps or tuples pick as today", async () => {
    // Sent self-describing, a tuple member taking an array first (today's
    // JavaScript rule); the library picks by today's rule and refuses what
    // today refuses. Expected values taken from today's back end.
    expect(await s.refused_lists(["a"])).toBe(1);
    expect(await s.refused_lists([1])).toBe(1);
    expect(await s.pick_lists(["a"])).toEqual(["a"]);
    expect(await s.pick_lists([1, 2])).toEqual([1, 2]);
    expect(await s.pick_maps({ k: 1 })).toEqual({ k: 1 });
    expect(await s.pick_maps({ k: "v" })).toEqual({ k: "v" });
    expect(await s.pick_tuples([1, "a"])).toEqual([1, "a"]);
    expect(await s.pick_tuples(["a", 1])).toEqual(["a", 1]);
    expect((await s.pick_field(new s.HoldsLists({ v: [3] }))).v).toEqual([3]);
    expect((await s.pick_field(new s.HoldsLists({ v: ["x"] }))).v).toEqual(["x"]);
    expect(await s.pick_in_list([["a"], [1]])).toEqual([["a"], [1]]);
    expect(await s.refused_optional(null)).toBe(1);
    expect(await s.refused_optional({ k: "v" })).toBe(1);
    expect(await s.refused_wider(true)).toBe(1);
    expect(await s.refused_wider(["a", "b"])).toBe(1);
    expect(await s.refused_wider([1, 2])).toBe(1);
    expect(await s.refused_in_map({ k: [1] })).toBe(1);
    expect(await s.refused_tuples([1, "a"])).toBe(1);
    expect(await s.refused_maps({ k: 1 })).toBe(1);
    for (const bad of [[], [1.5], [1, "a"]]) await expect(s.pick_lists(bad as any)).rejects.toThrow();
    await expect(s.pick_maps({})).rejects.toThrow();
    await expect(s.pick_tuples(["a", "b"] as any)).rejects.toThrow();
    await expect(s.pick_in_list([[]])).rejects.toThrow();
  });

  it("a class with a private field crosses by its fields", async () => {
    // The underscore means nothing: `Secret` (with `_token`) is a plain
    // class, built in JS or returned by BAML, with every field readable.
    expect(await s.with_secret(new s.Secret({ name: "n", _token: "t" }))).toBe("n");
    const x = await s.make_secret("n");
    expect(x).toBeInstanceOf(s.Secret);
    expect(x.name).toBe("n");
    expect(x._token).toBe("t");
    expect(await s.with_secret(x)).toBe("n");
    await expect(s.with_duration(null as any)).rejects.toThrow(TypeError);
  });

  it("two classes with one name in two namespaces keep their own methods", async () => {
    expect(await (await TwinA.make(3)).tag()).toBe("a3");
    expect((await TwinA.make(4)).n).toBe(4);
    expect(await new TwinA({ n: 5 }).tag()).toBe("a5");
    expect(await (await TwinB.make("x")).tag()).toBe("bx!");
    expect((await TwinB.make("y")).s).toBe("y!");
    expect(await TwinB.make("z")).toBeInstanceOf(TwinB);
  });

  it("bigint literals are checked on the host", async () => {
    // The library reads any bigint for a bigint literal; today's back end
    // refuses another value, and so does this one.
    expect(await s.lit_big(5n)).toBe(5n);
    expect(await s.lit_bigs(2n)).toBe(2n);
    expect(await s.lit_bigs_or_string("x")).toBe("ok");
    expect(await s.lit_bigs_or_string(1n)).toBe("ok");
    await expect(s.lit_big(6n as any)).rejects.toThrow(/expected 5n/);
    await expect(s.lit_big(5 as any)).rejects.toThrow(TypeError);
    await expect(s.lit_bigs(3n as any)).rejects.toThrow(/not a member of 1n \| 2n/);
    await expect(s.lit_bigs_or_string(3n as any)).rejects.toThrow(/1n \| 2n \| string/);
  });

  it("runtime panics are panics", async () => {
    let err: any;
    try {
      await s.panic_explicit("boom");
    } catch (e) {
      err = e;
    }
    expect(err).toBeInstanceOf(BamlPanic);
    expect(err.className).toBe("baml.panics.UserPanic");
    expect(err.value.message).toBe("boom");
    await expect(s.panic_divide(0)).rejects.toThrow(BamlPanic);
    await expect(s.panic_recurse(0)).rejects.toThrow(BamlPanic);
    // The library reports these two as thrown strings, not panics (reported
    // to the library's owner); today's back end throws `BamlPanic`.
    await expect(s.panic_index(7)).rejects.toThrow(/IndexOutOfBounds/);
    await expect(s.panic_map_key("zz")).rejects.toThrow(/MapKeyNotFound/);
    await expect(s.panic_explicit("boom")).rejects.toBeInstanceOf(BamlPanic);
  });

  it("a union the library cannot receive is kept as a result", async () => {
    expect(await s.returns_lists(true)).toEqual(["a"]);
    expect(await s.returns_lists(false)).toEqual([1]);
    expect(await s.returns_maps(true)).toEqual({ k: 1 });
    expect(await s.returns_maps(false)).toEqual({ k: "v" });
    expect(await s.returns_tuples(true)).toEqual([1, 2]);
    expect(await s.returns_tuples(false)).toEqual(["a", "b"]);
  });

  it("names that shadow Python, TypeScript or the generated code work", async () => {
    // names.baml: every Python and TypeScript keyword, builtin and prelude
    // name, and every helper the generated bodies use, that BAML accepts.
    const n = s.names_params.length - 1; // the last parameter is $opts
    expect(n).toBeGreaterThan(150);
    const args = Array.from({ length: n }, (_, i) => i + 1);
    expect(await (s.names_params as any)(...args)).toBe((n * (n + 1)) / 2);
    expect(await s.names_defaults(5)).toBe(5 + n);
    const f = await s.names_make_fields();
    expect(await s.names_echo_fields(f)).toEqual(f);
  });

  it("errors are exported from the root", () => {
    expect(new BamlError("x")).toBeInstanceOf(Error);
  });
});

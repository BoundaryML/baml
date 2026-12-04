// The stress project through the TypeScript native SDK: every nesting of
// alias, optional and union round-trips; names that collide with the
// generated code or JS built-ins work; functions the library cannot run say
// why.
import { describe, expect, it } from "vitest";
import * as s from "./baml_sdk/index.js";
import { Color, Holder, Named, NativeUnavailableError, BamlError, BamlPanic } from "./baml_sdk/index.js";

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

  it("names that collide", () => {
    expect(s.under_sync(1, 2, 3, 4, 5, 6)).toBe(21);
    expect(s.letters_sync(1, 1, 1, 1, 1, 1, 1, 1, 1)).toBe(9);
    expect(s.defaults_sync(1)).toBe(1123);
    expect(s.defaults_sync(1, {})).toBe(1123);
    expect(s.defaults_sync(1, { valueOf: 4 })).toBe(1124);
    expect(s.defaults_sync(1, { $baml: {} })).toBe(1123);
    expect(s.builtins_sync(1, "s", true, 1)).toBe("s");
    expect(s.initNative_(7)).resolves.toBe(7);
    expect(typeof s.initNative).toBe("function");
    expect(s.ensure_sync(3)).toBe(3);
    expect(s.prepare_sync(4)).toBe(4);
    expect(() => (s.p_int_sync as any)(1, { nope: 2 })).toThrow(/unknown optional argument/);
  });

  for (const [name, why] of [
    ["refused_lists", "two list members"],
    ["refused_maps", "two map members"],
    ["refused_tuples", "two tuple members"],
    ["refused_field", "two list members"],
    ["refused_optional", "two map members"],
    ["refused_wider", "two tuple members"],
    ["refused_in_list", "two list members"],
    ["refused_in_map", "two list members"],
    ["generic_ident", "type parameter"],
    ["recursive", "recursive alias"],
    ["with_duration", "private field"],
    ["with_secret", "private field"],
  ] as const) {
    it(`${name} says why it is not available`, async () => {
      expect(() => (s as any)[`${name}_sync`](null)).toThrow(NativeUnavailableError);
      expect(() => (s as any)[`${name}_sync`](null)).toThrow(new RegExp(why));
      await expect((s as any)[name](null)).rejects.toBeInstanceOf(NativeUnavailableError);
    });
  }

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

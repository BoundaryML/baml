// The stress project through the TypeScript native SDK: every nesting of
// alias, optional and union round-trips; names that collide with the
// generated code or JS built-ins work; functions the library cannot run say
// why.
import { describe, expect, it } from "vitest";
import * as s from "./baml_sdk/index.js";
import {
  Color,
  Holder,
  ListRef,
  MapRef,
  Named,
  NativeUnavailableError,
  BamlError,
  BamlPanic,
  BamlRef,
  BamlType,
  TupleRef,
} from "./baml_sdk/index.js";
import { Twin as TwinA } from "./baml_sdk/twin_a/index.js";
import { Twin as TwinB } from "./baml_sdk/twin_b/index.js";

const listArr = (l: ListRef<any>) => [...l];
const mapObj = (m: MapRef<any, any>) => Object.fromEntries(m.entries());
const tupleArr = (t: TupleRef<any>) => Array.from({ length: t.length }, (_, i) => t.get(i));

const AB_OR_BOOL = { union: ["int", "string", "bool"] } as const;
const ABN = { union: ["int", "string", "null"] } as const;
const AB = { union: ["int", "string"] } as const;
const OAB = { optional: AB } as const;
const OU = { union: ["int", "string", "null", "bool"] } as const;

const makeCases = (): [string, (x: any) => Promise<any>, unknown[]][] => [
  ["u_alias", s.u_alias, [1, "a", true]],
  ["u_alias_null", s.u_alias_null, [1, "a", true, null]],
  ["u_opt_union", s.u_opt_union, [1, "a", true, null]],
  ["u_opt_alias", s.u_opt_alias, [1, "a", null]],
  ["u_alias_of_opt", s.u_alias_of_opt, [1, "a", 1.5, null]],
  ["u_opt_outer", s.u_opt_outer, [1, "a", false, null]],
  ["u_two_aliases", s.u_two_aliases, [1, "a", null]],
  ["u_two_opts", s.u_two_opts, [1, "a", null]],
  ["u_list", s.u_list, [new ListRef(AB_OR_BOOL, []), new ListRef(AB_OR_BOOL, [1, "a", true])]],
  ["u_map", s.u_map, [new MapRef("string", ABN, {}), new MapRef("string", ABN, { k: 1, l: "a", m: null })]],
  ["u_list_or_scalar", s.u_list_or_scalar, [1, "a", new ListRef(AB, [1, "b"])]],
  ["u_list_opt_union", s.u_list_opt_union, [new ListRef(OU, []), new ListRef(OU, [1, "a", true, null])]],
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
  [
    "p_unknown",
    s.p_unknown,
    [
      null,
      1,
      "a",
      new ListRef("unknown", [1, new MapRef("string", "float", { k: 2.5 })]),
      2n ** 70n,
      2n ** 62n + 1n,
      -(2n ** 63n),
    ],
  ],
];

describe("native stress", () => {
  for (const [name, fn, values] of makeCases()) {
    it(`${name} round-trips`, async () => {
      for (const v of values) {
        const got = await fn(v);
        if (v instanceof BamlRef) {
          expect(got).toBeInstanceOf(BamlRef);
          expect(got.equals(v)).toBe(true);
        } else {
          expect(got).toEqual(v);
        }
      }
    });
  }

  it("tuples, classes and own keys", async () => {
    const t2 = new TupleRef(["int", "string"], [1, "a"]);
    const gotT2 = await s.u_tuples(t2);
    expect(gotT2.equals(t2)).toBe(true);
    expect(tupleArr(gotT2)).toEqual([1, "a"]);
    const t3 = new TupleRef(["int", "string", "bool"], [1, "a", true]);
    const gotT3 = await s.u_tuples(t3);
    expect(gotT3.equals(t3)).toBe(true);
    expect(tupleArr(gotT3)).toEqual([1, "a", true]);
    const h = new Holder({
      a: 1,
      b: null,
      c: "x",
      d: new ListRef(OAB, [1, null, "s"]),
      e: new MapRef("string", ABN, { k: null, l: 2 }),
    });
    expect(await s.u_holder(h)).toBe(h);
    const h2 = new Holder({
      a: "a",
      b: true,
      c: null,
      d: new ListRef(OAB, []),
      e: new MapRef("string", ABN, {}),
    });
    expect(await s.u_holder(h2)).toBe(h2);
    const n = new Named({ toString: null, hasOwnProperty: 3, valueOf: "v" } as any);
    expect(await s.named(n)).toBe(n);
    const m = new MapRef("string", "string", JSON.parse('{"__proto__": "x", "constructor": "y"}'));
    const back = await s.proto_keys(m);
    expect(back).toBe(m);
    expect(back.keys()).toEqual(["__proto__", "constructor"]);
    expect(back.get("__proto__")).toBe("x");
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
    const intList = new ListRef("int", [1, 2]);
    expect(listArr(await s.generic_ident(intList, { $types: { T: { list: "int" } } }))).toEqual([1, 2]);
    const mapOfLists = new MapRef("string", { list: "float" }, { k: new ListRef("float", [1.5]) });
    const gotMap = await s.generic_ident(mapOfLists);
    expect(listArr(gotMap.get("k"))).toEqual([1.5]);
    expect(await s.generic_ident(null)).toBe(null);
    await expect(s.generic_ident(7, { $types: { T: "int" } })).resolves.toBe(7);
    await expect(s.generic_ident(1, { $types: { U: "int" } } as any)).rejects.toThrow(/unknown type parameter/);
    await expect(s.generic_ident(1, { $types: { T: Symbol("x") } } as any)).rejects.toThrow(
      /unsupported TypeScript type token/,
    );
    await expect(s.generic_ident("no" as any, { $types: { T: "int" } })).rejects.toThrow(/invalid argument/);
    // Generic class handles carrying `$types` / generic receiver methods are
    // intentionally deferred to a follow-up PR; verify basic returned GBox
    // handle field access works.
    const b = await s.gbox_of(3);
    expect(b).toBeInstanceOf(s.GBox);
    expect(b.value).toBe(3);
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
    expect(
      listArr(await s.generic_ident(new ListRef("int", [1, 2]), { $types: { T: BamlType.from("int").array() } })),
    ).toEqual([1, 2]);
    expect(await s.generic_ident(null, { $types: { T: BamlType.from("int").optional() } })).toBe(null);
    expect(
      tupleArr(
        await s.generic_ident(new TupleRef(["string", "int"], ["a", 1]), {
          $types: { T: BamlType.from({ tuple: ["string", "int"] }) },
        }),
      ),
    ).toEqual(["a", 1]);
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
    ["json_or_secret", "json"],
  ] as const) {
    it(`${name} says why it is not available`, async () => {
      await expect((s as any)[name](null)).rejects.toBeInstanceOf(NativeUnavailableError);
      await expect((s as any)[name](null)).rejects.toThrow(new RegExp(why));
    });
  }

  it("gbox_or_int works across a union via RealizedTyPb handles", async () => {
    expect(await (s as any).gbox_or_int(1)).toBe(1);
    const box = await s.gbox_of(7);
    expect(await (s as any).gbox_or_int(box)).toBe(1);
  });

  it("unions of two lists, maps or tuples pick as today", async () => {
    const strList = new ListRef("string", ["a"]);
    const intList = new ListRef("int", [1, 2]);
    const intMap = new MapRef("string", "int", { k: 1 });
    const strMap = new MapRef("string", "string", { k: "v" });
    const tupIS = new TupleRef(["int", "string"], [1, "a"]);
    const tupSI = new TupleRef(["string", "int"], ["a", 1]);
    expect(await s.refused_lists(strList)).toBe(1);
    expect(await s.refused_lists(intList)).toBe(1);
    expect(listArr(await s.pick_lists(strList))).toEqual(["a"]);
    expect(listArr(await s.pick_lists(intList))).toEqual([1, 2]);
    expect(mapObj(await s.pick_maps(intMap))).toEqual({ k: 1 });
    expect(mapObj(await s.pick_maps(strMap))).toEqual({ k: "v" });
    expect(tupleArr(await s.pick_tuples(tupIS))).toEqual([1, "a"]);
    expect(tupleArr(await s.pick_tuples(tupSI))).toEqual(["a", 1]);
    expect(listArr((await s.pick_field(new s.HoldsLists({ v: new ListRef("int", [3]) }))).v)).toEqual([3]);
    expect(listArr((await s.pick_field(new s.HoldsLists({ v: new ListRef("string", ["x"]) }))).v)).toEqual(["x"]);
    const listOfLists = new ListRef({ union: [{ list: "string" }, { list: "int" }] }, [
      new ListRef("string", ["a"]),
      new ListRef("int", [1]),
    ]);
    expect(listArr(await s.pick_in_list(listOfLists)).map((x: any) => listArr(x))).toEqual([["a"], [1]]);
    expect(await s.refused_optional(null)).toBe(1);
    expect(await s.refused_optional(strMap)).toBe(1);
    expect(await s.refused_wider(true)).toBe(1);
    expect(await s.refused_wider(new TupleRef(["string", "string"], ["a", "b"]))).toBe(1);
    expect(await s.refused_wider(new TupleRef(["int", "int"], [1, 2]))).toBe(1);
    expect(
      await s.refused_in_map(
        new MapRef("string", { union: [{ list: "string" }, { list: "int" }] }, { k: new ListRef("int", [1]) }),
      ),
    ).toBe(1);
    expect(await s.refused_tuples(tupIS)).toBe(1);
    expect(await s.refused_maps(intMap)).toBe(1);
    for (const bad of [[], [1.5], [1, "a"], new ListRef("float", [1.5])]) {
      await expect(s.pick_lists(bad as any)).rejects.toThrow();
    }
    await expect(s.pick_maps({} as any)).rejects.toThrow();
    await expect(s.pick_tuples(new TupleRef(["string", "string"], ["a", "b"]) as any)).rejects.toThrow();
    await expect(s.pick_in_list([[]] as any)).rejects.toThrow();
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
    await expect(s.lit_bigs(3n as any)).rejects.toThrow(/does not match any union member|not a member of 1n \| 2n/);
    await expect(s.lit_bigs_or_string(3n as any)).rejects.toThrow(/does not match any union member|1n \| 2n \| string/);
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
    expect(listArr(await s.returns_lists(true))).toEqual(["a"]);
    expect(listArr(await s.returns_lists(false))).toEqual([1]);
    expect(mapObj(await s.returns_maps(true))).toEqual({ k: 1 });
    expect(mapObj(await s.returns_maps(false))).toEqual({ k: "v" });
    expect(tupleArr(await s.returns_tuples(true))).toEqual([1, 2]);
    expect(tupleArr(await s.returns_tuples(false))).toEqual(["a", "b"]);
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

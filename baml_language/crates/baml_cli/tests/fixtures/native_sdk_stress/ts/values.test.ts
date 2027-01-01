// Values: the native back end accepts a value exactly when today's back end
// accepts it, and gives the same value back (values.baml).
import { describe, expect, it } from "vitest";
import * as s from "./baml_sdk/index.js";
import { BamlError, C0, Color, FlatHolder, ListRef, Lonely, MapRef, TupleRef } from "./baml_sdk/index.js";

const listArr = (l: ListRef<any>) => [...l];
const mapObj = (m: MapRef<any, any>) => Object.fromEntries(m.entries());
const tupleArr = (t: TupleRef<any>) => Array.from({ length: t.length }, (_, i) => t.get(i));

const refused = async (f: (x: any) => Promise<unknown>, v: unknown) => {
  await expect(f(v)).rejects.toThrow(TypeError);
};

describe("native values", () => {
  it("a null inside a union member refuses other values", async () => {
    await refused(s.mn_int, { k: 5 });
    await refused(s.mn_int, new MapRef("string", "int", { k: 5 }));
    await refused(s.ln_int, [5]);
    await refused(s.ln_int, new ListRef("int", [5]));
    await refused(s.tn_int, [5, 1]);
    await refused(s.tn_int, new TupleRef(["int", "int"], [5, 1]));
    const mn = new MapRef("string", "null", { k: null });
    expect(mapObj(await s.mn_int(mn) as MapRef)).toEqual({ k: null });
    const ln = new ListRef("null", [null]);
    expect(listArr(await s.ln_int(ln) as ListRef)).toEqual([null]);
    const tn = new TupleRef(["null", "int"], [null, 1]);
    expect(tupleArr(await s.tn_int(tn) as TupleRef)).toEqual([null, 1]);
    const c = await s.mn_cls(new C0({ a: 1 }));
    expect(c).toBeInstanceOf(C0);
    expect((c as C0).a).toBe(1);
    await refused(s.mn_cls, { a: 1 });
  });

  it("elements inside a union member are checked", async () => {
    await refused(s.u_truemap, { k: 1 });
    await refused(s.u_truemap, new MapRef("string", "int", { k: 1 }));
    expect(await s.u_truemap(7)).toBe(7);
    await refused(s.u_booltuple, [1, 2]);
    await refused(s.u_booltuple, new TupleRef(["int", "int"], [1, 2]));
    expect(tupleArr(await s.u_booltuple(new TupleRef(["bool", "int"], [true, 2])) as TupleRef)).toEqual([true, 2]);
    await refused(s.u_bigintlit, [5n]);
    expect(await s.u_bigintlit("ok")).toBe("ok");
    await refused(s.u_intlist, [true]);
    await refused(s.u_intlist, new ListRef("bool", [true]));
    expect(listArr(await s.u_intlist(new ListRef("int", [1])) as ListRef)).toEqual([1]);
  });

  it("a container with a tuple or class takes the member the value fits", async () => {
    const t = await s.mk_lc();
    expect((await s.lc(t) as TupleRef).equals(t as TupleRef)).toBe(true);
    const ints = new ListRef("int", [1, 2]);
    expect(listArr(await s.lc(ints) as ListRef)).toEqual([1, 2]);
    const tInt = new TupleRef(["int", "int"], [7, 2]);
    expect(tupleArr(await s.st(tInt) as TupleRef)).toEqual([7, 2]);
    const strs = new ListRef("string", ["a"]);
    expect(listArr(await s.st(strs) as ListRef)).toEqual(["a"]);
    expect(await s.msc(new C0({ a: 1 }))).toBeInstanceOf(C0);
    const sm = new MapRef("string", "string", { a: "x" });
    expect(mapObj(await s.msc(sm) as MapRef)).toEqual({ a: "x" });
    const back = await s.msc(sm);
    expect(mapObj(await s.msc(back as any) as MapRef)).toEqual({ a: "x" });
    expect(await s.mbc(new C0({ a: 1 }))).toBeInstanceOf(C0);
  });

  it("integers today's back end accepts are accepted", async () => {
    expect(await s.p_int(2 ** 53)).toBe(2 ** 53);
    expect(await s.p_int(2 ** 53 + 2)).toBe(2 ** 53 + 2);
    expect(await s.p_int(-(2 ** 63))).toBe(-(2 ** 63));
    await refused(s.p_int, 2 ** 63);
    expect(await s.p_int_or_str(5n as any)).toBe(5);
    expect(await s.p_int_or_float(5n as any)).toBe(5);
    expect(await s.p_lits(1n as any)).toBe(1);
  });

  it("a bigint is a bigint through unknown, and an int a number", async () => {
    expect(await s.kind(5n)).toBe("bigint");
    expect(await s.kind(2n ** 60n)).toBe("bigint");
    expect(await s.kind(5)).toBe("int");
    expect(await s.kind(1.5)).toBe("float");
    expect(await s.p_unknown(5n)).toBe(5n);
    expect(typeof (await s.big_unknown())).toBe("number");
  });

  it("decoded maps are MapRef handles", async () => {
    const m = await s.p_strmap(new MapRef("string", "int", { a: 1 }));
    expect(m).toBeInstanceOf(MapRef);
    expect(m.get("a")).toBe(1);
    expect(mapObj(m)).toEqual({ a: 1 });
    const mu = await s.p_unknown(new MapRef("string", "int", { a: 1 }));
    expect(mu).toBeInstanceOf(MapRef);
    expect((mu as MapRef).get("a")).toBe(1);
  });

  it("an own constructor key does not decide the class", async () => {
    await expect(s.p_unknown({ constructor: "x", a: 1 })).rejects.toThrow(TypeError);
    await expect(s.p_unknown({ constructor: C0, a: 1 })).rejects.toThrow(TypeError);
    const m = new MapRef("string", { union: ["string", "int"] }, { constructor: "x", a: 1 });
    expect(mapObj(await s.p_unknown(m) as MapRef)).toEqual({ constructor: "x", a: 1 });
    class Sub extends C0 {}
    expect(await s.p_unknown(new Sub({ a: 3 }))).toBeInstanceOf(C0);
  });

  it("bytes through unknown are a Uint8Array", async () => {
    const got = await s.bytes_unknown(new Uint8Array([104, 105]));
    expect(got).toBeInstanceOf(Uint8Array);
    expect(Array.from(got as Uint8Array)).toEqual([104, 105]);
  });

  it("undefined for an unknown parameter is null", async () => {
    expect(await s.p_unknown(undefined)).toBe(null);
  });

  it("wrong container types are refused", async () => {
    await refused(s.p_strlist, "abc");
    await refused(s.p_bytes, 3);
    await refused(s.p_bytes, [1, 2]);
    await refused(s.p_tup2, "ab");
  });

  it("a class reached only through unknown crosses both ways", async () => {
    const l = await s.make_lonely();
    expect(l).toBeInstanceOf(Lonely);
    const back = await s.p_unknown(new Lonely({ q: 4 }));
    expect(back).toBeInstanceOf(Lonely);
    expect((back as Lonely).q).toBe(4);
    expect(await s.p_unknown(new Lonely({ q: 5 }))).toBeInstanceOf(Lonely);
  });

  it("a getter on the options that calls BAML does not change the arguments", async () => {
    const nested: Promise<unknown>[] = [];
    const ctl = new AbortController();
    const asyncOpts = {
      $baml: {
        get signal() {
          nested.push(s.p_string("else"));
          return ctl.signal;
        },
      },
    };
    expect(await s.p_string("home", asyncOpts as any)).toBe("home");
    await Promise.all(nested);
  });

  it("unions cross flat", async () => {
    const cases: [string, unknown[]][] = [
      ["fu1", [1, true, null]],
      ["fu2", [1, true]],
      ["fu3", [true, 1, null]],
      ["fu4", [1, null]],
      ["fu5", [Color.Red, Color.Green]],
      ["fu6", [Color.Red, Color.Green, null]],
    ];
    for (const [name, values] of cases) {
      for (const v of values) {
        expect(await (s as any)[name](v)).toEqual(v);
      }
    }
    const h = new FlatHolder({
      a: null,
      b: true,
      c: Color.Green,
      d: new ListRef({ optional: Color }, [Color.Red, null]),
      e: new MapRef("string", { optional: "int" }, { k: null, l: 2 }),
    });
    expect(await s.fu_holder(h)).toBe(h);
    let err: any;
    try {
      await s.fu_throw(1);
    } catch (e) {
      err = e;
    }
    expect(err.value).toBe(true);
    try {
      await s.fu_throw_enum(1);
    } catch (e) {
      err = e;
    }
    expect(err.value).toBe(Color.Green);
  });

  it("enum variant types and extra keys, as today", async () => {
    expect(await s.p_variant(Color.Red)).toBe(Color.Red);
    await refused(s.p_variant, Color.Green);
    expect(await s.p_variants(Color.Red)).toBe(Color.Red);
    await refused(s.p_variants, Color.Green);
    await refused(s.p_cls, { a: 1, b: 2 });
    await refused(s.p_cls_or_int, { a: 1, b: 2 });
  });

  it("nested BAML calls while reading a list result do not interfere", async () => {
    const nested: Promise<unknown>[] = [];
    const r = await s.c0_list(new ListRef(C0, [0, 1, 2, 3, 4].map((a) => new C0({ a }))));
    const got: number[] = [];
    for (const c of r) {
      nested.push(s.c0_list(new ListRef(C0, [1000, 1001, 1002].map((a) => new C0({ a })))));
      got.push(c.a);
    }
    expect(got).toEqual([0, 1, 2, 3, 4]);
    await Promise.all(nested);
  });

  it("errors thrown by user code pass through unchanged", async () => {
    const ranged = { get a() { throw new RangeError("user range"); } };
    expect(() => new C0(ranged as any)).toThrow(RangeError);
    const typed = { get a() { throw new TypeError("mine"); } };
    expect(() => new C0(typed as any)).toThrow(/^mine$/);
    // Strict handle inputs refuse plain objects even with throwing getters.
    await expect(s.p_cls(ranged as any)).rejects.toThrow(TypeError);
  });

  it("values today's back end refuses are refused", async () => {
    class Lookalike { a = 1; }
    await refused(s.p_cls, new Lookalike());
    const nonenum = Object.defineProperty({}, "a", { value: 1, enumerable: false });
    await refused(s.p_cls, nonenum);
    await refused(s.p_unknown, new Map([["a", 1]]));
    await expect(s.p_int(1, null as any)).rejects.toThrow(TypeError);
  });

  it("a list through unknown is matched element by element", async () => {
    expect(await s.len_unknown(new ListRef("unknown", [1, 2]))).toBe(2);
  });

  it("a thrown enum names its enum", async () => {
    let err: any;
    try {
      await s.throw_color(1);
    } catch (e) {
      err = e;
    }
    expect(err).toBeInstanceOf(BamlError);
    expect(err.value).toBe(Color.Red);
  });
});

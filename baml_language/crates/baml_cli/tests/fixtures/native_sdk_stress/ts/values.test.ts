// Values: the native back end accepts a value exactly when today's back end
// accepts it, and gives the same value back (values.baml).
import { describe, expect, it } from "vitest";
import * as s from "./baml_sdk/index.js";
import { BamlError, C0, Color, FlatHolder, Lonely } from "./baml_sdk/index.js";

const refused = async (f: (x: any) => Promise<unknown>, v: unknown) => {
  await expect(f(v)).rejects.toThrow(TypeError);
};

describe("native values", () => {
  it("a null inside a union member refuses other values", async () => {
    await refused(s.mn_int, { k: 5 });
    await refused(s.ln_int, [5]);
    await refused(s.tn_int, [5, 1]);
    expect(await s.mn_int({ k: null })).toEqual({ k: null });
    expect(await s.ln_int([null])).toEqual([null]);
    expect(await s.tn_int([null, 1])).toEqual([null, 1]);
    // A plain object that is not a map of nulls is the class, as today.
    const c = await s.mn_cls({ a: 1 } as any);
    expect(c).toBeInstanceOf(C0);
    expect((c as C0).a).toBe(1);
  });

  it("elements inside a union member are checked", async () => {
    await refused(s.u_truemap, { k: 1 });
    expect(await s.u_truemap({ k: true })).toEqual({ k: true });
    await refused(s.u_booltuple, [1, 2]);
    await refused(s.u_bigintlit, [5n]);
    expect(await s.u_bigintlit([1n, 2n])).toEqual([1n, 2n]);
    await refused(s.u_intlist, [true]);
  });

  it("a container with a tuple or class takes the member the value fits", async () => {
    const t = await s.mk_lc();
    expect(await s.lc(t)).toEqual(t);
    expect(await s.lc([1, 2])).toEqual([1, 2]);
    expect(await s.st([7, 2] as any)).toEqual([7, 2]);
    expect(await s.st(["a"])).toEqual(["a"]);
    expect(await s.msc({ a: 1 } as any)).toBeInstanceOf(C0);
    expect(await s.msc({ a: "x" })).toEqual({ a: "x" });
    // A map the library returned (no prototype) goes back in as the map.
    const back = await s.msc({ a: "x" });
    expect(await s.msc(back as any)).toEqual({ a: "x" });
    expect(await s.mbc({ a: 1 } as any)).toBeInstanceOf(C0);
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

  it("decoded maps have no prototype", async () => {
    const m = await s.p_strmap({ a: 1 });
    expect(Object.getPrototypeOf(m)).toBe(null);
    expect((m as any)["constructor"]).toBeUndefined();
    expect(Object.getPrototypeOf(await s.p_unknown({ a: 1 }))).toBe(null);
  });

  it("an own constructor key does not decide the class", async () => {
    expect(await s.p_unknown({ constructor: "x", a: 1 })).toEqual({ constructor: "x", a: 1 });
    await expect(s.p_unknown({ constructor: C0, a: 1 })).rejects.toThrow(TypeError);
    class Sub extends C0 {}
    expect(await s.p_unknown(new Sub({ a: 3 }))).toBeInstanceOf(C0);
  });

  it("bytes through unknown are a Buffer, as today", async () => {
    expect(Buffer.isBuffer(await s.bytes_unknown(new Uint8Array([104, 105])))).toBe(true);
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
    const h = new FlatHolder({ a: null, b: true, c: Color.Green, d: [Color.Red, null], e: { k: null, l: 2 } });
    expect(await s.fu_holder(h)).toEqual(h);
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

  it("a setter that calls BAML while a result is decoded does not change it", async () => {
    let guard = false;
    let acceptNested = true;
    const nested: Promise<unknown>[] = [];
    Object.defineProperty(C0.prototype, "a", {
      configurable: true,
      set(v) {
        Object.defineProperty(this, "a", { value: v, enumerable: true, writable: true, configurable: true });
        if (acceptNested && !guard && typeof v === "number" && v < 1000) {
          guard = true;
          try {
            nested.push(s.c0_list([1000, 1001, 1002, 1003, 1004].map((a) => new C0({ a }))));
          } finally {
            guard = false;
          }
        }
      },
    });
    try {
      const r = await s.c0_list([0, 1, 2, 3, 4].map((a) => new C0({ a })));
      acceptNested = false;
      expect(r.map((c) => c.a)).toEqual([0, 1, 2, 3, 4]);
      while (nested.length > 0) {
        await Promise.all(nested.splice(0));
      }
    } finally {
      acceptNested = false;
      delete (C0.prototype as any).a;
    }
  });

  it("errors thrown by user code pass through unchanged", async () => {
    const ranged = { get a() { throw new RangeError("user range"); } };
    await expect(s.p_cls(ranged as any)).rejects.toThrow(RangeError);
    const typed = { get a() { throw new TypeError("mine"); } };
    await expect(s.p_cls_or_int(typed as any)).rejects.toThrow(/^mine$/);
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
    // A deliberate difference: today's back end gives -1 here.
    expect(await s.len_unknown([1, 2])).toBe(2);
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

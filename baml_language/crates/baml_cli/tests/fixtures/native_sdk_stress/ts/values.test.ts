// Values: the native back end accepts a value exactly when today's back end
// accepts it, and gives the same value back (values.baml).
import { describe, expect, it } from "vitest";
import * as s from "./baml_sdk/index.js";
import { BamlError, C0, Color, FlatHolder, Lonely } from "./baml_sdk/index.js";

const refused = (f: (x: any) => unknown, v: unknown) => expect(() => f(v)).toThrow(TypeError);

describe("native values", () => {
  it("a null inside a union member refuses other values", () => {
    refused(s.mn_int_sync, { k: 5 });
    refused(s.ln_int_sync, [5]);
    refused(s.tn_int_sync, [5, 1]);
    expect(s.mn_int_sync({ k: null })).toEqual({ k: null });
    expect(s.ln_int_sync([null])).toEqual([null]);
    expect(s.tn_int_sync([null, 1])).toEqual([null, 1]);
    // A plain object that is not a map of nulls is the class, as today.
    const c = s.mn_cls_sync({ a: 1 } as any);
    expect(c).toBeInstanceOf(C0);
    expect((c as C0).a).toBe(1);
  });

  it("elements inside a union member are checked", () => {
    refused(s.u_truemap_sync, { k: 1 });
    expect(s.u_truemap_sync({ k: true })).toEqual({ k: true });
    refused(s.u_booltuple_sync, [1, 2]);
    refused(s.u_bigintlit_sync, [5n]);
    expect(s.u_bigintlit_sync([1n, 2n])).toEqual([1n, 2n]);
    refused(s.u_intlist_sync, [true]);
  });

  it("a container with a tuple or class takes the member the value fits", () => {
    const t = s.mk_lc_sync();
    expect(s.lc_sync(t)).toEqual(t);
    expect(s.lc_sync([1, 2])).toEqual([1, 2]);
    expect(s.st_sync([7, 2] as any)).toEqual([7, 2]);
    expect(s.st_sync(["a"])).toEqual(["a"]);
    expect(s.msc_sync({ a: 1 } as any)).toBeInstanceOf(C0);
    expect(s.msc_sync({ a: "x" })).toEqual({ a: "x" });
    // A map the library returned (no prototype) goes back in as the map.
    const back = s.msc_sync({ a: "x" });
    expect(s.msc_sync(back as any)).toEqual({ a: "x" });
    expect(s.mbc_sync({ a: 1 } as any)).toBeInstanceOf(C0);
  });

  it("integers today's back end accepts are accepted", () => {
    expect(s.p_int_sync(2 ** 53)).toBe(2 ** 53);
    expect(s.p_int_sync(2 ** 53 + 2)).toBe(2 ** 53 + 2);
    expect(s.p_int_sync(-(2 ** 63))).toBe(-(2 ** 63));
    refused(s.p_int_sync, 2 ** 63);
    expect(s.p_int_or_str_sync(5n as any)).toBe(5);
    expect(s.p_int_or_float_sync(5n as any)).toBe(5);
    expect(s.p_lits_sync(1n as any)).toBe(1);
  });

  it("a bigint is a bigint through unknown, and an int a number", () => {
    expect(s.kind_sync(5n)).toBe("bigint");
    expect(s.kind_sync(2n ** 60n)).toBe("bigint");
    expect(s.kind_sync(5)).toBe("int");
    expect(s.kind_sync(1.5)).toBe("float");
    expect(s.p_unknown_sync(5n)).toBe(5n);
    expect(typeof s.big_unknown_sync()).toBe("number");
  });

  it("decoded maps have no prototype", () => {
    const m = s.p_strmap_sync({ a: 1 });
    expect(Object.getPrototypeOf(m)).toBe(null);
    expect((m as any)["constructor"]).toBeUndefined();
    expect(Object.getPrototypeOf(s.p_unknown_sync({ a: 1 }))).toBe(null);
  });

  it("an own constructor key does not decide the class", () => {
    expect(s.p_unknown_sync({ constructor: "x", a: 1 })).toEqual({ constructor: "x", a: 1 });
    expect(() => s.p_unknown_sync({ constructor: C0, a: 1 })).toThrow(TypeError);
    class Sub extends C0 {}
    expect(s.p_unknown_sync(new Sub({ a: 3 }))).toBeInstanceOf(C0);
  });

  it("bytes through unknown are a Buffer, as today", () => {
    expect(Buffer.isBuffer(s.bytes_unknown_sync(new Uint8Array([104, 105])))).toBe(true);
  });

  it("undefined for an unknown parameter is null", () => {
    expect(s.p_unknown_sync(undefined)).toBe(null);
  });

  it("wrong container types are refused", () => {
    refused(s.p_strlist_sync, "abc");
    refused(s.p_bytes_sync, 3);
    refused(s.p_bytes_sync, [1, 2]);
    refused(s.p_tup2_sync, "ab");
  });

  it("a class reached only through unknown crosses both ways", async () => {
    const l = s.make_lonely_sync();
    expect(l).toBeInstanceOf(Lonely);
    const back = s.p_unknown_sync(new Lonely({ q: 4 }));
    expect(back).toBeInstanceOf(Lonely);
    expect((back as Lonely).q).toBe(4);
    expect(await s.p_unknown(new Lonely({ q: 5 }))).toBeInstanceOf(Lonely);
  });

  it("a getter on the options that calls BAML does not change the arguments", async () => {
    const opts = {
      $baml: {
        get timeoutMs() {
          s.p_string_sync("evil".repeat(1000));
          return undefined;
        },
      },
    };
    expect(s.p_string_sync("mine", opts as any)).toBe("mine");
    const ctl = new AbortController();
    const asyncOpts = {
      $baml: {
        get signal() {
          s.p_string_sync("else");
          return ctl.signal;
        },
      },
    };
    expect(await s.p_string("home", asyncOpts as any)).toBe("home");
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
        expect((s as any)[`${name}_sync`](v)).toEqual(v);
        expect(await (s as any)[name](v)).toEqual(v);
      }
    }
    const h = new FlatHolder({ a: null, b: true, c: Color.Green, d: [Color.Red, null], e: { k: null, l: 2 } });
    expect(s.fu_holder_sync(h)).toEqual(h);
    let err: any;
    try {
      s.fu_throw_sync(1);
    } catch (e) {
      err = e;
    }
    expect(err.value).toBe(true);
    try {
      s.fu_throw_enum_sync(1);
    } catch (e) {
      err = e;
    }
    expect(err.value).toBe(Color.Green);
  });

  it("enum variant types and extra keys, as today", () => {
    expect(s.p_variant_sync(Color.Red)).toBe(Color.Red);
    refused(s.p_variant_sync, Color.Green);
    expect(s.p_variants_sync(Color.Red)).toBe(Color.Red);
    refused(s.p_variants_sync, Color.Green);
    refused(s.p_cls_sync, { a: 1, b: 2 });
    refused(s.p_cls_or_int_sync, { a: 1, b: 2 });
  });

  it("a setter that calls BAML while a result is decoded does not change it", () => {
    let guard = false;
    Object.defineProperty(C0.prototype, "a", {
      configurable: true,
      set(v) {
        Object.defineProperty(this, "a", { value: v, enumerable: true, writable: true, configurable: true });
        if (!guard) {
          guard = true;
          s.c0_list_sync([1000, 1001, 1002, 1003, 1004].map((a) => new C0({ a })));
          guard = false;
        }
      },
    });
    try {
      const r = s.c0_list_sync([0, 1, 2, 3, 4].map((a) => new C0({ a })));
      expect(r.map((c) => c.a)).toEqual([0, 1, 2, 3, 4]);
    } finally {
      delete (C0.prototype as any).a;
    }
  });

  it("errors thrown by user code pass through unchanged", () => {
    const ranged = { get a() { throw new RangeError("user range"); } };
    expect(() => s.p_cls_sync(ranged as any)).toThrow(RangeError);
    const typed = { get a() { throw new TypeError("mine"); } };
    expect(() => s.p_cls_or_int_sync(typed as any)).toThrow(/^mine$/);
    const nested = { get a() { return s.p_int_sync("notint" as any); } };
    expect(() => s.p_cls_sync(nested as any)).toThrow(/^user\.p_int:/);
  });

  it("values today's back end refuses are refused", () => {
    class Lookalike { a = 1; }
    refused(s.p_cls_sync, new Lookalike());
    const nonenum = Object.defineProperty({}, "a", { value: 1, enumerable: false });
    refused(s.p_cls_sync, nonenum);
    refused(s.p_unknown_sync, new Map([["a", 1]]));
    expect(() => s.p_int_sync(1, null as any)).toThrow(TypeError);
  });

  it("a list through unknown is matched element by element", () => {
    // A deliberate difference: today's back end gives -1 here.
    expect(s.len_unknown_sync([1, 2])).toBe(2);
  });

  it("a thrown enum names its enum", () => {
    let err: any;
    try {
      s.throw_color_sync(1);
    } catch (e) {
      err = e;
    }
    expect(err).toBeInstanceOf(BamlError);
    expect(err.value).toBe(Color.Red);
  });
});

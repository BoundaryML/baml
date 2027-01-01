// End to end: the TypeScript SDK generated with backend = "native" against
// the library `baml pack --native --shared` built from the same project.
import { describe, expect, it } from "vitest";
import {
  Address,
  ListRef,
  MapRef,
  Mood,
  MyError,
  Person,
  birthday,
  counts,
  divide,
  do_panic,
  echo_int,
  echo_unknown,
  maybe_mood,
  nap,
  pick,
  round_trip_complex_profile,
  throw_my_error,
  with_default,
  spin,
  echo_alias_union,
  echo_lit,
} from "./baml_sdk/index.js";
import { spawnSync } from "node:child_process";
import * as os from "node:os";
import * as path from "node:path";
import * as rt from "./baml_sdk/_baml_native.js";
import * as sdk from "./baml_sdk/index.js";
import {
  BamlAbortError,
  BamlError,
  BamlPanic,
  BamlRefusedError,
  BamlTimeoutError,
} from "./baml_sdk/_baml_native.js";
import { makeProfile } from "./profile_value.js";

const ada = () =>
  new Person({
    name: "Ada",
    age: 36,
    tags: new ListRef<string>("string", ["math", "engines"]),
    address: new Address({ street: "12 Main St", zip: 12345 }),
    nick: null,
  });

describe("native back end", () => {
  it("does not generate _sync functions", () => {
    expect("echo_int_sync" in sdk).toBe(false);
    expect("birthday_sync" in sdk).toBe(false);
  });

  it("scalars", async () => {
    expect(await echo_int(41)).toBe(41);
    expect(await echo_int(-(2 ** 53) + 1)).toBe(-(2 ** 53) + 1);
    expect(await echo_int(7)).toBe(7);
  });

  it("class round trip builds the generated class", async () => {
    const older = await birthday(ada());
    expect(older).toBeInstanceOf(Person);
    expect(older.address).toBeInstanceOf(Address);
    expect(older.name).toBe("Ada");
    expect(older.age).toBe(37);
    expect([...older.tags]).toEqual(["math", "engines"]);
    expect(older.address.street).toBe("12 Main St");
    expect(older.address.zip).toBe(12345);
    expect(older.nick).toBe(null);
  });

  it("nested profile round trips", async () => {
    const profile = makeProfile();
    expect(await round_trip_complex_profile(profile)).toBe(profile);
  });

  it("many async calls at once", async () => {
    const t = performance.now();
    const results = await Promise.all(Array.from({ length: 500 }, () => nap(50)));
    expect(results).toEqual(new Array(500).fill(50));
    expect(performance.now() - t).toBeLessThan(2000);
  });

  it("AbortSignal cancels the library call", async () => {
    const ctl = new AbortController();
    const pending = nap(5000, { $baml: { signal: ctl.signal } });
    await new Promise((r) => setTimeout(r, 50));
    const t = performance.now();
    ctl.abort();
    await expect(pending).rejects.toBeInstanceOf(BamlAbortError);
    expect(performance.now() - t).toBeLessThan(500);
    await expect(echo_int(1, { $baml: { signal: AbortSignal.abort() } })).rejects.toBeInstanceOf(BamlAbortError);
    expect(await echo_int(1)).toBe(1);
  });

  it("timeoutMs", async () => {
    const t = performance.now();
    // As today's SDK: BamlAbortError whose reason is the cancellation.
    const err = await nap(5000, { $baml: { timeoutMs: 50 } }).catch((e) => e);
    expect(err).toBeInstanceOf(BamlAbortError);
    expect(err.reason).toBeInstanceOf(BamlTimeoutError);
    expect(performance.now() - t).toBeLessThan(1000);
    expect(await nap(1, { $baml: { timeoutMs: 5000 } })).toBe(1);
  });

  it("invalid controls are refused as today's SDK refuses them", async () => {
    for (const options of [[], 3, { trace: {} }, { unknown: 1 }]) {
      await expect(echo_int(1, { $baml: options as any })).rejects.toThrow(TypeError);
    }
    expect(await echo_int(1, { $baml: { trace: null } })).toBe(1);
  });

  it("a thrown class is the generated class", async () => {
    let caught: unknown;
    try {
      await throw_my_error(7);
    } catch (e) {
      caught = e;
    }
    expect(caught).toBeInstanceOf(BamlError);
    const err = caught as BamlError;
    expect(err.value).toBeInstanceOf(MyError);
    expect((err.value as MyError).code).toBe(7);
    expect(err.className).toBe("user.MyError");
    await expect(throw_my_error(8)).rejects.toBeInstanceOf(BamlError);
  });

  it("a thrown value under a union throws type names its member", async () => {
    // The library writes it in the member form (tag 16); the runtime reads
    // it against the declared throws type.
    const thrown = async (f: () => Promise<unknown>): Promise<BamlError> => {
      try {
        await f();
      } catch (e) {
        expect(e).toBeInstanceOf(BamlError);
        return e as BamlError;
      }
      throw new Error("did not throw");
    };
    const a = (await thrown(() => sdk.throw_union(0))).value;
    expect(a).toBeInstanceOf(MyError);
    expect((a as MyError).code).toBe(3);
    expect(((await thrown(() => sdk.throw_union(1))).value as any).why).toBe("b");
    expect(await Promise.all([0, 1, 2, 3].map(async (k) => (await thrown(() => sdk.throw_opt_union(k))).value))).toEqual([7, "s", null, true]);
    expect([...((await thrown(() => sdk.throw_empty_list(0))).value as ListRef<any>)]).toEqual([]);
    expect([...((await thrown(() => sdk.throw_empty_list(1))).value as ListRef<any>)]).toEqual([]);
    expect([...((await thrown(() => sdk.throw_nested(0))).value as ListRef<any>)]).toEqual([1, "a"]);
    await expect(sdk.throw_union(1)).rejects.toBeInstanceOf(BamlError);
  });

  it("panics", async () => {
    await expect(do_panic("kaboom")).rejects.toThrow(BamlPanic);
    await expect(do_panic("kaboom")).rejects.toThrow(/kaboom/);
    await expect(divide(1, 0)).rejects.toThrow(BamlPanic);
  });

  it("arguments the encoder or the library refuses", async () => {
    await expect(echo_int("seven" as any)).rejects.toThrow(/echo_int: invalid argument/);
    await expect(pick(1.5 as any)).rejects.toThrow(TypeError);
    // The library refuses: a required argument omitted, a value nested too deep.
    // An omitted required argument is today's InvalidArgument error.
    await expect((with_default as any)(undefined)).rejects.toThrow(rt.BamlInvalidArgumentError);
    // Plain JS arrays are rejected directly at the boundary in Bridge3.
    await expect(echo_unknown([1, 2])).rejects.toThrow(TypeError);
  });

  it("unknown values cross self-described", async () => {
    for (const v of [null, true, 3, 2.5, "s", 2n ** 70n]) {
      expect(await echo_unknown(v)).toEqual(v);
    }
    const lst = new ListRef<any>({ union: ["int", "string", "null"] }, [1, "a", null]);
    const gotLst = await echo_unknown(lst) as ListRef<any>;
    expect(gotLst._hid).toBe(lst._hid);
    expect([...gotLst]).toEqual([1, "a", null]);
    const mp = new MapRef<string, ListRef<number>>("string", { list: "int" }, [["k", new ListRef<number>("int", [1, 2])]]);
    const gotMp = await echo_unknown(mp) as MapRef<string, any>;
    expect(gotMp._hid).toBe(mp._hid);
    expect([...gotMp.get("k")]).toEqual([1, 2]);
    const p = ada();
    expect(await echo_unknown(p)).toBe(p);
  });

  it("unions, optionals, defaults, maps", async () => {
    const p = ada();
    expect(await pick(1)).toBe(1);
    expect(await pick("a")).toBe("a");
    expect(await pick(p)).toBe(p);
    expect(await pick("b")).toBe("b");
    expect(await maybe_mood(Mood.Happy)).toBe(Mood.Happy);
    expect(await maybe_mood(null)).toBe(null);
    expect(await with_default(1)).toBe(110);
    expect(await with_default(1, { b: 2 })).toBe(102);
    expect(Object.fromEntries((await counts(new ListRef<string>("string", ["a", "bb"]))).entries())).toEqual({ a: 1, bb: 2 });
  });

  it("a union through an alias is flattened like the library", async () => {
    for (const v of [1, "s", true]) expect(await echo_alias_union(v as any)).toEqual(v);
  });

  it("a literal union decodes by value", async () => {
    expect(await echo_lit("red")).toBe("red");
    expect(await echo_lit("green")).toBe("green");
  });

  it("a library from another version of the program disables what changed", () => {
    const v2 = process.env.BAML_NATIVE_LIBRARY_V2;
    if (!v2) return;
    // In v2, Address.zip is a float, with_default's parameters are swapped,
    // echo_lit's members, MyError's fields and Mood's variants are reordered.
    // A thrown MyError and a Mood inside `unknown` are read by name. A union
    // written in another order is the same union (its member numbers are the
    // canonical order, whatever the order written), so echo_lit works.
    const code = [
      "const s = await import('./ts_js/baml_sdk/index.js');",
      "if (await s.echo_int(1) !== 1) throw new Error('echo');",
      "try { await s.throw_my_error(7); throw new Error('no error'); } catch (e) { if (e.value?.code !== 7 || e.value?.message !== 'boom') throw new Error('thrown: ' + JSON.stringify(e.value)); }",
      "if (await s.echo_unknown(s.Mood.Sad) !== s.Mood.Sad || await s.echo_unknown(s.Mood.Happy) !== s.Mood.Happy) throw new Error('mood');",
      // A changed class inside unchanged ones, and a renamed thrown field:
      // read by name, never with the SDK's layout or class.
      "try { await s.throw_outer(1); throw new Error('no error'); } catch (e) { const v = e.value; if (v?.inner?.n !== 1 || v.inner.s !== 'x' || v.mood !== s.Mood.Sad) throw new Error('outer: ' + JSON.stringify(v)); }",
      "{ const o = await s.make_outer(); if (o.inner.n !== 7 || o.inner.s !== 'seven' || o.mood !== s.Mood.Sad || o.tag !== 't') throw new Error('made: ' + JSON.stringify(o)); }",
      "try { await s.throw_err3(1); throw new Error('no error'); } catch (e) { if (e.value?.k !== 1 || !String(e.value.repr()).includes('new_name')) throw new Error('err3: ' + String(e.value)); }",
      // An SDK instance of a class the library changed cannot be allocated against v2.
      "try { await s.echo_unknown(new s.OptRen({ a: 5, b: 'o' })); throw new Error('no error'); } catch (e) { if (!(e instanceof TypeError) && !(e instanceof s.NativeUnavailableError)) throw e; }",
      "{ const o = await s.make_optren(); if (o.b !== 'x' || !String(o.repr()).includes('c: 1')) throw new Error('optren: ' + String(o)); }",
      "if (await s.echo_lit('green') !== 'green' || await s.echo_lit('red') !== 'red') throw new Error('lit');",
      "for (const [f, a] of [[s.birthday, null], [s.with_default, 1], [s.maybe_mood, null]]) {",
      "  try { await f(a); throw new Error('no error'); } catch (e) { if (!/another version of the program/.test(String(e))) throw e; }",
      "}",
      "console.log('ok');",
    ].join("\n");
    const r = spawnSync("node", ["--input-type=module", "-e", code], { env: { ...process.env, BAML_NATIVE_LIBRARY: v2 }, encoding: "utf8" });
    expect(r.stderr).toBe("");
    expect(r.stdout).toContain("ok");
  });

  it("a function type is read from any site the library exports", () => {
    // v2 leaves out site_a_cb and site_a_fn, the first sites of two function
    // types; site_b_cb and site_b_fn share them and must still read the
    // member the library names (tag 16) at their union positions.
    const v2 = process.env.BAML_NATIVE_LIBRARY_V2;
    if (!v2) return;
    const code = [
      "const s = await import('./ts_js/baml_sdk/index.js');",
      "const seen = [];",
      "if (await s.site_b_cb((m) => (seen.push(Object.fromEntries(m.entries())), 1)) !== 2) throw new Error('cb');",
      "if (JSON.stringify(seen) !== JSON.stringify([{ k: 2 }, { s: 'v' }])) throw new Error('seen ' + JSON.stringify(seen));",
      "const f = await s.site_b_fn();",
      "if (JSON.stringify(Object.fromEntries(f.callSync(true).entries())) !== '{\"k\":2}' || JSON.stringify(Object.fromEntries((await f(false)).entries())) !== '{\"s\":\"w\"}') throw new Error('fn');",
      "console.log('ok');",
    ].join("\n");
    const r = spawnSync("node", ["--input-type=module", "-e", code], { env: { ...process.env, BAML_NATIVE_LIBRARY: v2 }, encoding: "utf8" });
    expect(r.stderr).toBe("");
    expect(r.stdout).toContain("ok");
  });

  it("a file that cannot be opened can be replaced by another path, from any working directory", () => {
    const code = [
      `const s = await import(${JSON.stringify(path.resolve("ts_js/baml_sdk/index.js"))});`,
      "try { s.initNative({ path: '/nonexistent/lib.dylib' }); throw new Error('no error'); } catch (e) { if (!/cannot open/.test(String(e))) throw e; }",
      "s.initNative({ path: process.env.BAML_NATIVE_LIBRARY });",
      "if (await s.echo_int(3) !== 3) throw new Error('echo');",
      "console.log('ok');",
    ].join("\n");
    // From another directory: koffi is found from the package, not the cwd.
    const r = spawnSync("node", ["--input-type=module", "-e", code], { env: process.env, encoding: "utf8", cwd: os.tmpdir() });
    expect(r.stderr).toBe("");
    expect(r.stdout).toContain("ok");
  });

  it("two SDKs on one library file refuse instead of losing results", () => {
    const r = spawnSync("node", ["--input-type=module", "-e", "const a = await import('./ts_js/baml_sdk/index.js'); const b = await import('./ts_js/twin_sdk/index.js'); await a.echo_int(1); await b.echo_int(2);"], { env: process.env, encoding: "utf8" });
    expect(r.status).not.toBe(0);
    expect(r.stderr).toMatch(/already initialized in this process/);
  });

  it("a stopped event pump fails waiting and later calls", async () => {
    const st: any = rt.ensure();
    const real = st.lib.nextEvent;
    st.lib.nextEvent = () => -4; // BAML_LIB_ERR_INTERNAL
    try {
      await expect(nap(20)).rejects.toThrow(/event pump stopped/);
    } finally {
      st.lib.nextEvent = real;
    }
    await expect(nap(1)).rejects.toThrow(/event pump stopped/);
    // Let the other tests of this process go on: the event that `nap(20)`
    // left queued is drained, or the library (which wakes only when its
    // queue becomes non-empty) would never wake the pump again.
    st.broken = null;
    st.drain();
  });

  it("async calls of functions that never wait run off the loop, each with its own result", async () => {
    expect(await Promise.all([echo_int(1), echo_int(2), echo_int(3)])).toEqual([1, 2, 3]);
    const p = echo_int(4);
    expect(await echo_int(5)).toBe(5);
    expect(await p).toBe(4);
    let ticks = 0;
    const timer = setInterval(() => ticks++, 2);
    // Enough work that each call outlasts several ticks: a native
    // spin(3_000_000) takes about 1.4 ms, so 100,000,000 takes ~45 ms.
    const n = 100_000_000;
    const results = await Promise.all([spin(n), spin(n), ...Array.from({ length: 100 }, (_, i) => echo_int(i))]);
    clearInterval(timer);
    expect(results).toEqual([n, n, ...Array.from({ length: 100 }, (_, i) => i)]);
    expect(ticks).toBeGreaterThan(0);
  });

  it("integers that do not fit are refused, and bigints stay exact through unknown", async () => {
    await expect(echo_int(2 ** 64)).rejects.toThrow(TypeError);
    await expect(echo_int(2 ** 63)).rejects.toThrow(TypeError);
    expect(await echo_unknown(2n ** 63n - 1n)).toBe(2n ** 63n - 1n);
    expect(await echo_unknown(2n ** 62n + 1n)).toBe(2n ** 62n + 1n);
  });

  it("undefined for an optional parameter is null", async () => {
    expect(await maybe_mood(undefined as any)).toBe(null);
  });
});

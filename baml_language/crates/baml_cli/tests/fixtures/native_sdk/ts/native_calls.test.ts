// End to end: calls beyond plain values (calls.baml). JS functions BAML
// calls back, BAML function values, handles, methods, deadlines, failures
// nobody awaited.
import { AsyncLocalStorage } from "node:async_hooks";
import { spawnSync } from "node:child_process";
import * as v8 from "node:v8";
import * as vm from "node:vm";
import { describe, expect, it } from "vitest";
import * as s from "./baml_sdk/index.js";
import { Address, Counter, MyError, Person } from "./baml_sdk/index.js";
import { Duration } from "./baml_sdk/baml/time/index.js";
import * as rt from "./baml_sdk/_baml_native.js";
import { CancelToken } from "./baml_sdk/baml/spawn/index.js";
import { BamlAbortError, BamlCancelledError, BamlError, BamlPanic, BamlRefusedError, BamlTimeoutError } from "./baml_sdk/_baml_native.js";

v8.setFlagsFromString("--expose-gc");
const gc: () => void = vm.runInNewContext("gc");

const ada = () =>
  new Person({ name: "Ada", age: 36, tags: [], address: new Address({ street: "x", zip: 1 }), nick: null });

const st = (): any => rt.ensure();
const stats = (): any => st().lib.stats();
const tick = () => new Promise((r) => setImmediate(r));
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** Waits until `cond` holds, making BAML collect meanwhile. */
async function until(cond: () => boolean, seconds = 20): Promise<boolean> {
  const end = performance.now() + seconds * 1000;
  while (performance.now() < end) {
    if (cond()) return true;
    s.churn_sync(20_000);
    s.collect_sync();
    gc();
    await sleep(10);
  }
  return cond();
}

const SYNC_REFUSED = /host callables.*async/i;

describe("host functions", () => {
  it("a JS function is called back by an async call, sync or returning a Promise", async () => {
    expect(await s.apply((x) => x * 3, 14)).toBe(42);
    expect(await s.apply_person((p) => new Person({ ...p, name: p.name + "!" }), ada())).toBe("Ada!");
    const slow = async (x: number) => {
      await sleep(10);
      return x * 10;
    };
    expect(await s.apply(slow, 4)).toBe(40);
  });

  it("a sync call refuses a JS function before running, as today", () => {
    let ran = false;
    expect(() =>
      s.apply_sync((x) => {
        ran = true;
        return x;
      }, 1),
    ).toThrow(SYNC_REFUSED);
    expect(ran).toBe(false);
    // The refused function is not kept.
    expect(s.echo_int_sync(3)).toBe(3);
  });

  it("a sync call whose BAML code reaches a JS function an async call passed is refused, and the library is left clean", async () => {
    const seen: number[] = [];
    const h = await s.make_holder((x) => {
      seen.push(x);
      return x + 1;
    });
    const waiting = () => stats().host_calls_waiting;
    expect(() => s.holder_run_sync(h, 41)).toThrow(SYNC_REFUSED);
    expect(seen).toEqual([]);
    expect(waiting()).toBe(0);
    expect(stats().calls_in_flight).toBe(0);
    // Usable afterwards, sync and async.
    expect(await s.holder_run(h, 1)).toBe(2);
    expect(seen).toEqual([1]);
    expect(() => s.holder_run_sync(h, 2)).toThrow(SYNC_REFUSED);
    expect(s.echo_int_sync(4)).toBe(4);
  });

  it("callbacks run on the event loop thread in the async context of the call", async () => {
    const store = new AsyncLocalStorage<string>();
    const cb = (x: number) => {
      expect(store.getStore()).toBe("call");
      return x;
    };
    expect(await store.run("call", () => s.apply(cb, 9))).toBe(9);
    // A callback reached through a later call sees that later call's store.
    const h = await store.run("first", () => s.make_holder((x) => (store.getStore() === "second" ? x : -1)));
    expect(await store.run("second", () => s.holder_run(h, 5))).toBe(5);
  });

  it("callbacks reenter BAML", async () => {
    expect(await s.apply(async (x) => (await s.apply((y) => y + 100, x)) + 1, 1)).toBe(102);
    expect(await s.apply((x) => s.echo_int_sync(x) * 2, 4)).toBe(8);
    // A sync call that takes a callback, inside a callback: refused as any.
    await expect(s.apply((x) => s.apply_sync((y) => y, x), 1)).rejects.toThrow();
  });

  it("a callback called many times and from many concurrent calls", async () => {
    expect(await s.call_many((i) => i, 2000)).toBe((1999 * 2000) / 2);
    let seen = 0;
    const cb = (_i: number) => {
      seen++;
      return 1;
    };
    const results = await Promise.all(Array.from({ length: 50 }, () => s.call_many(cb, 100)));
    expect(results).toEqual(Array(50).fill(100));
    expect(seen).toBe(5000);
  });

  it("a callback from a spawned task, and after the call returned", async () => {
    expect(await s.call_in_task((x) => x + 2, 1)).toBe(3);
    const store = new AsyncLocalStorage<string>();
    let resolve!: (v: [number, string | undefined]) => void;
    const got = new Promise<[number, string | undefined]>((r) => (resolve = r));
    expect(
      await store.run("later", () =>
        s.call_later((ms) => {
          resolve([ms, store.getStore()]);
          return 0;
        }, 20),
      ),
    ).toBe(0);
    expect(await got).toEqual([20, "later"]);
  });

  it("a callback that throws", async () => {
    const raised = new Error("nope");
    const boom = (_x: number): number => {
      throw raised;
    };
    // Uncaught, the caller gets the same error object back.
    await expect(s.apply(boom, 1)).rejects.toBe(raised);
    await expect(s.pass_host_error(boom, 1)).rejects.toBe(raised);
    await expect(s.apply(async () => Promise.reject(raised), 1)).rejects.toBe(raised);
    // Caught in BAML as baml.errors.HostCallable, with the JS class name.
    expect(await s.call_catch_host(boom, 1)).toBe("caught Error: nope");
    const typeError = (_x: number): number => {
      throw new TypeError("bad");
    };
    expect(await s.call_catch_host(typeError, 2)).toBe("caught TypeError: bad");
    expect(await s.call_catch_host((x) => x, 3)).toBe("ok 3");
    // Under `throws never`, or a result of the wrong type: a contract
    // violation, as today.
    const never = await s.apply_never(boom, 1).catch((e) => e);
    expect(never).toBeInstanceOf(BamlPanic);
    expect(never.className).toBe("baml.panics.HostContractViolation");
    const wrong = await s.apply(() => "not an int" as any, 1).catch((e) => e);
    expect(wrong).toBeInstanceOf(BamlPanic);
    expect(wrong.className).toBe("baml.panics.HostContractViolation");
    // A BamlError with a value of the declared throws type is thrown into BAML.
    const typed = (x: number): number => {
      throw new BamlError("typed", { value: new MyError({ code: x, message: "m" }) });
    };
    expect(await s.call_catch(typed, 4)).toBe("caught 4");
    expect(await s.call_catch((x) => x, 6)).toBe("ok 6");
    // The errors' host values are let go once BAML drops them.
    expect(await until(() => st().hostValues.size === 0)).toBe(true);
  });

  it("cancelling a call during its callback", async () => {
    let entered!: () => void;
    const inside = new Promise<void>((r) => (entered = r));
    let finish!: () => void;
    const hold = new Promise<void>((r) => (finish = r));
    let exited = false;
    const ctl = new AbortController();
    const p = s.apply(
      async (x) => {
        entered();
        try {
          await hold;
          return x;
        } finally {
          exited = true;
        }
      },
      1,
      { $baml: { signal: ctl.signal } },
    );
    await inside;
    ctl.abort();
    await expect(p).rejects.toBeInstanceOf(BamlAbortError);
    // The callback keeps running (as today); its late answer is dropped.
    finish();
    await tick();
    await tick();
    expect(exited).toBe(true);
    expect(await s.apply((x) => x, 2)).toBe(2);
    expect(stats().host_calls_waiting).toBe(0);
  });

  it("a deadline during a callback", async () => {
    const t = performance.now();
    const err = await s.apply(async (x) => (await sleep(2000), x), 1, { $baml: { timeoutMs: 50 } }).catch((e) => e);
    expect(err).toBeInstanceOf(BamlAbortError);
    expect(err.reason).toBeInstanceOf(BamlTimeoutError);
    expect(() => s.nap_sync(5000, { $baml: { timeoutMs: 50 } })).toThrow(BamlAbortError);
    expect(performance.now() - t).toBeLessThan(1900);
  });

  it("host functions are released when BAML drops them", async () => {
    const before = st().hostFns.size;
    for (let i = 0; i < 200; i++) expect(await s.apply((x) => x + i, 1)).toBe(1 + i);
    expect(await until(() => st().hostFns.size < before + 50)).toBe(true);
  });
});

describe("callbacks, as today's back end gives them", () => {
  // Expected values taken from today's back end (bridge) on this project.
  it("what BAML code sees of a host error", async () => {
    expect(await s.host_error_fields(() => { throw new Error("boom"); }, 1)).toBe("Error|boom|nodejs|some");
    expect(await s.host_error_fields(() => { throw new TypeError("bad"); }, 1)).toBe("TypeError|bad|nodejs|some");
    expect(await s.host_error_fields(() => { throw new Error(""); }, 1)).toBe("Error|Error|nodejs|some");
    expect(await s.host_error_fields(() => { throw undefined; }, 1)).toBe("Error|undefined|nodejs|none");
    expect(await s.host_error_fields(() => { throw null; }, 1)).toBe("Error|null|nodejs|none");
    expect(await s.host_error_fields(() => { throw "str"; }, 1)).toBe("Error|str|nodejs|none");
    expect(await s.host_error_fields(() => { throw { a: 1 }; }, 1)).toBe("Error|[object Object]|nodejs|none");
    expect(await s.host_error_fields(() => { throw new DOMException("stop", "AbortError"); }, 1)).toBe("AbortError|stop|nodejs|some");
    expect(await s.host_error_fields(() => { throw new Error("\ud800 lone"); }, 1)).toMatch(/^Error\|/);
  });

  it("errors a callback throws come back as themselves, primitives as the HostCallable", async () => {
    const abort = new DOMException("stop", "AbortError");
    await expect(s.apply(() => { throw abort; }, 1)).rejects.toBe(abort);
    const undef = await s.apply(() => Promise.reject(undefined), 1).catch((e) => e);
    expect(undef).toBeInstanceOf(BamlError);
    expect(undef.className).toBe("baml.errors.HostCallable");
    // A class is not callable without `new`: its TypeError is the callback's.
    await expect(s.apply(class Foo {} as any, 1)).rejects.toThrow(/cannot be invoked without 'new'/);
    expect(await s.apply(((x: number) => x + 1).bind(null), 1)).toBe(2);
    expect(await s.apply(new Proxy((x: number) => x + 2, {}), 1)).toBe(3);
    await expect(s.apply({ call: () => 1 } as any, 1)).rejects.toThrow();
    expect(await s.apply(() => 5n as any, 1)).toBe(5);
  });

  it("results that do not fit are contract violations", async () => {
    for (const r of [Symbol("x"), 1.5, undefined, "s", {}]) {
      const e = await s.apply(() => r as any, 1).catch((x) => x);
      expect(e).toBeInstanceOf(BamlPanic);
      expect(e.className).toBe("baml.panics.HostContractViolation");
    }
    expect(stats().host_calls_waiting).toBe(0);
  });

  it("a panic of a nested call leaves as that panic, whatever catches", async () => {
    for (const f of [s.apply, s.call_catch_host, s.apply_catch_all, s.apply_never] as any[]) {
      const e = await f(() => s.divide_sync(1, 0), 1).catch((x: unknown) => x);
      expect(e).toBeInstanceOf(BamlPanic);
      expect(e.className).toBe("baml.panics.DivisionByZero");
    }
    const e = await s.apply(() => s.throw_my_error_sync(3), 1).catch((x) => x);
    expect(e).toBeInstanceOf(BamlError);
    expect(e.value).toBeInstanceOf(MyError);
    expect(await s.call_catch(() => s.throw_my_error_sync(3), 1)).toBe("caught 3");
  });

  it("handles inside function types, every position", async () => {
    // A callback that takes a handle (Duration) before another argument.
    expect(await s.apply_dur((d, x) => (d instanceof Duration ? x : -100), 5)).toBe(15);
    // A callback that returns a handle.
    expect(await s.dur_from_callback((x) => s.make_duration_sync(x), 3)).toBe("slept");
    // Function values that take and return a handle.
    const take = s.make_dur_taker_sync();
    expect(take.callSync(s.make_duration_sync(5), 3)).toBe(4);
    expect(await take(s.make_duration_sync(5), 9)).toBe(10);
    const make = s.make_dur_maker_sync();
    const d = make.callSync(7);
    expect(d).toBeInstanceOf(Duration);
    expect(await s.nap_for(await make(2))).toBe("slept");
    expect(s.nap_for_sync(d)).toBe("slept");
    // Handles received by callbacks are released when collected.
    const handles = stats().handles;
    for (let i = 0; i < 50; i++) await s.apply_dur((_d, x) => x, 1);
    expect(await until(() => stats().handles <= handles + 5)).toBe(true);
  });

  it("an empty list or map under two list or map members, to a callback and from a function value", async () => {
    const seen: unknown[] = [];
    expect(await s.lists_to_callback((xs, m) => (seen.push([xs, { ...m }]), 1))).toBe(2);
    expect(seen).toEqual([[[], {}], [["a"], { k: 1 }]]);
    const lists = s.make_lists_fn_sync();
    expect(lists.callSync(true)).toEqual([]);
    expect(await lists(false)).toEqual([1, 2]);
    const maps = s.make_maps_fn_sync();
    expect({ ...(maps.callSync(true) as object) }).toEqual({});
    expect({ ...((await maps(false)) as object) }).toEqual({ k: "v" });
  });

  it("thrown values at a union throws type, from an export and from a function value", async () => {
    // Expected values taken from today's back end.
    const caught = async (f: () => unknown) => {
      try {
        await f();
      } catch (e) {
        return e as any;
      }
      throw new Error("no error");
    };
    let e = await caught(() => s.throw_err_or_str_sync(0));
    expect(e).toBeInstanceOf(BamlError);
    expect([e.value, e.className]).toEqual(["zero", undefined]);
    e = await caught(() => s.throw_err_or_str(3));
    expect(e.value).toBeInstanceOf(MyError);
    expect(e.className).toBe("user.MyError");
    expect((await caught(() => s.throw_lists_sync(true))).value).toEqual([]);
    expect((await caught(() => s.throw_lists(false))).value).toEqual(["a"]);
    const th = s.make_thrower_sync();
    expect((await caught(() => th.callSync(true))).value).toEqual([]);
    expect((await caught(() => th(false))).value).toEqual([1, 2]);
  });

  it("function types that differ only in union member order keep their own order", async () => {
    // Each function type is read with the member order of its own site: the
    // library names a union member by its index there (tag 16).
    const seen: unknown[] = [];
    const cb = (m: Record<string, unknown>) => (seen.push({ ...m }), 1);
    expect(await s.order_ab(cb)).toBe(2);
    expect(await s.order_ba(cb)).toBe(2);
    expect(seen).toEqual([{ k: 1 }, { s: "v" }, { k: 2 }, { s: "w" }]);
    expect({ ...(s.order_fab_sync().callSync(true) as object) }).toEqual({ k: 1 });
    expect({ ...((await s.order_fab_sync()(false)) as object) }).toEqual({ s: "v" });
    expect({ ...(s.order_fba_sync().callSync(true) as object) }).toEqual({ k: 2 });
    expect({ ...((await s.order_fba_sync()(false)) as object) }).toEqual({ s: "w" });
  });

  it("values naming their union member (tag 16) decode against the declared type", async () => {
    const { Reader, decAt } = await import("./baml_sdk/_baml_rt.js");
    const u32 = (n: number) => [n & 255, (n >> 8) & 255, (n >> 16) & 255, n >>> 24];
    const read = (t: unknown, bytes: number[]) => decAt(t, new Reader(Buffer.from(bytes)));
    const lists = { kind: "union", members: [{ kind: "list", of: { kind: "string" } }, { kind: "list", of: { kind: "int" } }] };
    const maps = { kind: "union", members: [{ kind: "map", key: { kind: "string" }, value: { kind: "int" } }, { kind: "map", key: { kind: "string" }, value: { kind: "string" } }] };
    // `int[]`, empty; `int[]` with 7; an empty map named as the second member.
    expect(read(lists, [16, ...u32(1), ...u32(0)])).toEqual([]);
    expect(read(lists, [16, ...u32(1), ...u32(1), 7, 0, 0, 0, 0, 0, 0, 0])).toEqual([7]);
    expect({ ...(read(maps, [16, ...u32(1), ...u32(0)]) as object) }).toEqual({});
    // Nested: a list of such unions, an optional around one, the plain form.
    expect(read({ kind: "list", of: lists }, [7, ...u32(2), 16, ...u32(0), ...u32(0), 16, ...u32(1), ...u32(0)])).toEqual([[], []]);
    expect(read({ kind: "optional", of: lists }, [16, ...u32(0), ...u32(1), ...u32(1), 0x61])).toEqual(["a"]);
    expect(read(lists, [7, ...u32(1), 2, 5, 0, 0, 0, 0, 0, 0, 0])).toEqual([5]);
    // Under `unknown` the plain form only.
    expect(read({ kind: "unknown" }, [4, ...u32(1), 0x62])).toBe("b");
  });

  it("calling a function value with a missing or extra argument", async () => {
    const add = s.make_adder_sync(10);
    expect(() => (add as any).callSync()).toThrow(rt.BamlInvalidArgumentError);
    await expect((add as any)()).rejects.toBeInstanceOf(rt.BamlInvalidArgumentError);
    expect(() => (add as any).callSync(1, 2)).toThrow(/must be passed as an object/);
    expect(() => (add as any).callSync(1, {}, 3)).toThrow(/accepts 1 required arguments/);
    expect(() => (add as any).callSync(1, { z: 1 })).toThrow(/unknown optional argument/);
    expect([typeof add, typeof add.callSync, add.length, add.name]).toEqual(["function", "function", 0, "closure"]);
  });

  it("a deadline while a callback runs ends the call; the callback runs to its end, as today", async () => {
    let after = "not finished";
    const e = await s
      .apply(async (x) => {
        await sleep(200);
        after = "finished";
        return x;
      }, 1, { $baml: { timeoutMs: 30 } })
      .catch((x) => x);
    expect(e).toBeInstanceOf(BamlAbortError);
    await sleep(400);
    expect(after).toBe("finished");
    expect(stats().host_calls_waiting).toBe(0);
  });

  it("the time an argument takes to encode counts against the deadline, as today", async () => {
    const busy = (ms: number) => {
      const t = performance.now();
      while (performance.now() - t < ms);
    };
    const slow = () =>
      ({ get name() { busy(120); return "Ada"; }, age: 1, tags: [], address: new Address({ street: "x", zip: 1 }), nick: null }) as any;
    expect(() => s.birthday_sync(slow(), { $baml: { timeoutMs: 50 } })).toThrow(BamlAbortError);
    await expect(s.birthday(slow(), { $baml: { timeoutMs: 50 } })).rejects.toBeInstanceOf(BamlAbortError);
    expect(s.birthday_sync(slow(), { $baml: { timeoutMs: 5000 } }).age).toBe(2);
  });

  it("a handle a callback returns stays valid until the library has read it, then is released", async () => {
    const handles = stats().handles;
    for (let i = 0; i < 30; i++) {
      // The JS side lets go of the handle as soon as the callback returns.
      expect(
        await s.dur_from_callback((x) => {
          const d = s.make_duration_sync(x);
          queueMicrotask(() => rt.release(d));
          return d;
        }, 1),
      ).toBe("slept");
    }
    expect(await until(() => stats().handles <= handles + 5)).toBe(true);
  });

  it("a deadline of 0 ends the call before it runs", async () => {
    await expect(s.echo_int(1, { $baml: { timeoutMs: 0 } })).rejects.toBeInstanceOf(BamlAbortError);
    expect(() => s.echo_int_sync(1, { $baml: { timeoutMs: 0 } })).toThrow(BamlAbortError);
    expect(s.spin_sync(3_000_000, { $baml: { timeoutMs: 1 } })).toBe(3_000_000);
  });
});

describe("function values", () => {
  it("are called sync and async, and passed back", async () => {
    const add = s.make_adder_sync(10);
    expect(add.callSync(5)).toBe(15);
    expect(await add(1)).toBe(11);
    // A function value needs no host function: a sync call takes it.
    expect(s.apply_sync(add, 7)).toBe(17);
    expect(await s.apply(add, 8)).toBe(18);
    const greet = s.make_greeter_sync("hi");
    expect(greet.callSync("ada", 2)).toBe("hi ada;hi ada;");
    expect(await greet("bo", 1)).toBe("hi bo;");
    expect(() => (greet as any).callSync("x", 1, 2)).toThrow(TypeError);
    expect(() => (greet as any).callSync("x", "y")).toThrow(/invalid argument/);
    const handles = stats().handles;
    rt.release(add);
    rt.release(greet);
    expect(stats().handles).toBeLessThanOrEqual(handles - 2);
    expect(() => add.callSync(1)).toThrow(/released/);
  });

  it("are released when collected", async () => {
    const handles = stats().handles;
    for (let i = 0; i < 100; i++) s.make_adder_sync(i).callSync(1);
    expect(await until(() => stats().handles <= handles + 10)).toBe(true);
  });
});

describe("handles", () => {
  it("values that cross as handles", async () => {
    // A callback kept in a function value BAML returned (a handle).
    const h = await s.make_holder((x) => x + 1);
    expect(typeof h).toBe("function");
    expect(await s.holder_run(h, 41)).toBe(42);

    const t = s.new_token_sync();
    expect(s.token_fired_sync(t)).toBe(false);
    s.fire_token_sync(t);
    expect(s.token_fired_sync(t)).toBe(true);
  });

  it("a handle released while a call uses it", async () => {
    const d = s.new_token_sync();
    const p = s.token_fired(d);
    rt.release(d);
    gc();
    expect(await p).toBe(false);
    expect(() => s.token_fired_sync(d)).toThrow(/released/);
  });

  it("are released when collected", async () => {
    const handles = stats().handles;
    for (let i = 0; i < 100; i++) s.token_fired_sync(s.new_token_sync());
    expect(await until(() => stats().handles <= handles + 10)).toBe(true);
  });
});

describe("methods, unions, panics, failures nobody awaited", () => {
  it("methods, static and instance, sync and async", async () => {
    const c = Counter.zero_sync();
    expect(c).toBeInstanceOf(Counter);
    expect(c.n).toBe(0);
    expect(c.bump_sync(2).bump_sync(3).n).toBe(5);
    expect(await new Counter({ n: 3 }).wait_and_read(5)).toBe(3);
    expect((await Counter.zero()).n).toBe(0);
  });

  it("unions of two list members pick as today", () => {
    expect(s.pick_lists_sync([1])).toEqual([1]);
    expect(s.pick_lists_sync(["a"])).toEqual(["a"]);
    expect(() => s.pick_lists_sync([])).toThrow(BamlRefusedError);
  });

  it("a runtime panic has its class", () => {
    let e: any;
    try {
      s.divide_sync(1, 0);
    } catch (x) {
      e = x;
    }
    expect(e).toBeInstanceOf(BamlPanic);
    expect(e.className).toBe("baml.panics.DivisionByZero");
  });

  it("a failure nobody awaited is thrown on its own, as today", () => {
    // In a process of its own: an uncaught exception ends it.
    const r = spawnSync("node", ["unhandled.mjs"], { encoding: "utf8", timeout: 30000 });
    expect(r.status).not.toBe(0);
    expect(r.stdout).toContain("returned 0");
    expect(r.stderr).toMatch(/MyError|lost/);
  });
});

describe("unhappy paths leave nothing behind", () => {
  it("arguments refused after a callback was registered", async () => {
    const before = st().hostFns.size;
    await expect(s.apply((x) => x, "bad" as any)).rejects.toThrow(TypeError);
    expect(st().hostFns.size).toBe(before);
    const h = s.make_duration_sync(1);
    await expect(s.dur_from_callback(() => h, "bad" as any)).rejects.toThrow(TypeError);
    expect(st().hostFns.size).toBe(before);
  });

  it("a call given up after the library finished it still releases its result's handles", async () => {
    const handles = stats().handles;
    for (let i = 0; i < 50; i++) {
      // The call computes without waiting: it ends Returned with a handle
      // although the caller already gave up.
      const ctl = new AbortController();
      const q = s.make_duration(5, { $baml: { signal: ctl.signal } });
      ctl.abort();
      await expect(q).rejects.toBeInstanceOf(BamlAbortError);
    }
    expect(await until(() => stats().handles <= handles + 5)).toBe(true);
  });

  it("errors kept for replies the library refused (a cancelled call) are let go", async () => {
    for (let i = 0; i < 20; i++) {
      const ctl = new AbortController();
      let go!: () => void;
      const gate = new Promise<void>((r) => (go = r));
      let entered!: () => void;
      const entry = new Promise<void>((r) => (entered = r));
      const p = s.apply(async () => { entered(); await gate; throw new Error("late"); }, 1, { $baml: { signal: ctl.signal } });
      // The callback is running before the abort: its error comes late.
      await entry;
      ctl.abort();
      await expect(p).rejects.toBeInstanceOf(BamlAbortError);
      go();
      await tick();
    }
    expect(await until(() => st().hostValues.size === 0)).toBe(true);
  });

  it("thousands of raises come back as themselves", async () => {
    const errs = Array.from({ length: 2000 }, (_, i) => new Error(`e${i}`));
    for (let i = 0; i < errs.length; i++) {
      if (i % 100 === 0) s.collect_sync();
      const got = await s.apply(() => { throw errs[i]; }, i).catch((e) => e);
      expect(got).toBe(errs[i]);
    }
  });
});

describe("review A of #5875", () => {
  it("a callback result whose `then` cannot be read fails that call only", async () => {
    const boom = new Error("getter boom");
    const bad = { get then() { throw boom; } };
    await expect(s.apply(() => bad as any, 1)).rejects.toBe(boom);
    const { proxy, revoke } = Proxy.revocable({}, {});
    revoke();
    await expect(s.apply(() => proxy as any, 1)).rejects.toThrow(TypeError);
    // The library is still usable, and holds nothing for those host calls.
    expect(await s.apply((x) => x + 1, 1)).toBe(2);
    expect(s.echo_int_sync(5)).toBe(5);
    expect(stats().host_calls_waiting).toBe(0);
    expect(st().broken).toBe(null);
  });

  it("a callback a task calls after its call returned runs while something keeps Node alive", () => {
    // Today's back end also keeps the process alive for it by itself; the
    // native SDK does not (a listed limit): here a timer does.
    const r = spawnSync("node", ["late.mjs"], { encoding: "utf8", timeout: 30000 });
    expect(r.stderr).toBe("");
    expect(r.stdout).toContain("returned 0");
    expect(r.stdout).toContain("late callback ran 200");
  });

  it("a late thrown value at a union throws type is read with that type, so its handle is released", async () => {
    const handles = stats().handles;
    for (let i = 0; i < 50; i++) {
      const ctl = new AbortController();
      const p = s.throw_dur_or_str(5, { $baml: { signal: ctl.signal } });
      ctl.abort();
      await expect(p).rejects.toBeInstanceOf(BamlAbortError);
    }
    // Not given up: the thrown Duration names its member and is the class.
    const e = await s.throw_dur_or_str(5).catch((x) => x);
    expect(e.value).toBeInstanceOf(Duration);
    expect(await until(() => stats().handles <= handles + 5)).toBe(true);
  });
});

describe("review B of #5875 (values from today's back end)", () => {
  it("a BamlError the callback's throws type does not take is a contract violation, not a catchable HostCallable", async () => {
    const e = await s.host_error_fields(() => s.throw_my_error_sync(5), 1).catch((x) => x);
    expect(e).toBeInstanceOf(BamlPanic);
    expect(e.className).toBe("baml.panics.HostContractViolation");
    // Where the throws type takes it, it is thrown into BAML code.
    expect(await s.call_catch(() => s.throw_my_error_sync(3), 1)).toBe("caught 3");
  });

  it("objects String() cannot print come back as themselves; a description that throws is an SdkPanic", async () => {
    const hostile = { toString() { throw new Error("hostile"); } };
    const bare = Object.create(null);
    await expect(s.apply(() => { throw hostile; }, 1)).rejects.toBe(hostile);
    await expect(s.apply(() => { throw bare; }, 1)).rejects.toBe(bare);
    expect(await s.host_error_fields(() => { throw hostile; }, 1)).toBe("Error|<unstringifiable error>|nodejs|none");
    expect(await s.host_error_fields(() => { throw bare; }, 1)).toBe("Error|<unstringifiable error>|nodejs|none");
    const trap = new Proxy(new Error("x"), {
      get(t, p) {
        if (p === "name" || p === "message") throw new Error("trap");
        return Reflect.get(t, p);
      },
    });
    for (const f of [s.apply, s.host_error_fields] as any[]) {
      const e = await f(() => { throw trap; }, 1).catch((x: unknown) => x);
      expect(e).toBeInstanceOf(BamlPanic);
      expect(e.className).toBe("baml.panics.SdkPanic");
      expect(e.message).toMatch(/host callable dispatch failed and the error could not be reported: Error: trap/);
    }
  });

  it("a class with a private field crosses by its fields", () => {
    // The underscore means nothing: a time value is a plain class.
    const d = s.make_duration_sync(5);
    expect(d._nanoseconds).toBe(5_000_000n);
    expect(s.nap_for_sync({ _nanoseconds: 5n } as any)).toBe("slept");
  });

  it("a sync call reaching a retained callback throws today's SdkPanic", async () => {
    const h = await s.make_holder((x) => x);
    let e: any;
    try {
      s.holder_run_sync(h, 1);
    } catch (x) {
      e = x;
    }
    expect(e).toBeInstanceOf(BamlPanic);
    expect(e.className).toBe("baml.panics.SdkPanic");
    expect(e.message).toMatch(/host callables are only supported on the async call path/);
  });

  it("a JS number for a bigint result is refused", async () => {
    const e = await s.cb_bigint(() => 5 as any).catch((x) => x);
    expect(e).toBeInstanceOf(BamlPanic);
    expect(e.className).toBe("baml.panics.HostContractViolation");
    expect(await s.cb_bigint(() => 5n)).toBe(5n);
  });

  it("misuse errors have today's classes", async () => {
    let e: any;
    try {
      (s.echo_int_sync as any)();
    } catch (x) {
      e = x;
    }
    expect(e).toBeInstanceOf(rt.BamlInvalidArgumentError);
    expect(e.className).toBe("baml.errors.InvalidArgument");
    e = await (s.apply as any)((x: number) => x).catch((x: unknown) => x);
    expect(e.className).toBe("baml.errors.InvalidArgument");
    e = await s.apply(s.make_greeter_sync("x") as any, 1).catch((x) => x);
    expect(e).toBeInstanceOf(BamlError);
    expect(e.className).toBe("baml.errors.TypeMismatch");
  });

  it("a host value has no own keys and can be cloned", async () => {
    const raised = new Error("v");
    const e = await s.host_error_fields(() => { throw raised; }, 1);
    expect(e).toMatch(/^Error\|v\|/);
    const hv = new rt.BamlHandle(1n, raised);
    expect(Object.keys(hv)).toEqual([]);
    expect(JSON.stringify(hv)).toBe("{}");
    expect(hv.clone().value).toBe(raised);
  });
});

describe("handles in accepted bytes (library guarantee)", () => {
  it("a kept callback that returned 100,000 handles holds none of them once the library has read the replies", async () => {
    gc();
    const base = stats().handles;
    let peak = 0;
    let n = 0;
    const k = await s.keep_dur_cb((_i) => {
      // The JS side drops each handle at once; the SDK lets go of it as soon
      // as the library accepted the reply.
      if (++n % 1000 === 0) {
        gc();
        peak = Math.max(peak, stats().handles - base);
      }
      return s.new_token_sync();
    });
    expect(await s.run_dur_keeper(k, 100_000)).toBe(100_000);
    expect(peak).toBeLessThanOrEqual(2000);
    // Back to base while the callback is still registered (k is alive).
    expect(await until(() => stats().handles <= base + 5)).toBe(true);
    expect(st().hostFns.size).toBeGreaterThan(0);
    expect(typeof k).toBe("function");
  }, 120_000);
});

describe("CodeRabbit on #5875", () => {
  it("a stack formatter that calls BAML while a retained callback is refused leaves the library clean", async () => {
    const h = await s.make_holder((x) => x);
    const E = Error as any;
    const prev = E.prepareStackTrace;
    // V8 formats a stack when it is first read, calling this hook: here a
    // sync BAML call in the middle of the refusal's reply.
    E.prepareStackTrace = () => {
      s.echo_int_sync(1);
      return "formatted";
    };
    let e: any;
    try {
      s.holder_run_sync(h, 1);
    } catch (x) {
      e = x;
    } finally {
      E.prepareStackTrace = prev;
    }
    expect(e).toBeInstanceOf(BamlPanic);
    expect(e.className).toBe("baml.panics.SdkPanic");
    expect(stats().host_calls_waiting).toBe(0);
    expect(stats().calls_in_flight).toBe(0);
  });

  it("a host value built in JS is refused, as today", () => {
    expect(() => s.echo_unknown_sync(new rt.BamlHandle(1n, "forged") as any)).toThrow(/built only by BAML/);
    expect(() => s.echo_unknown_sync(new rt.BamlHandle(1n, "forged").clone() as any)).toThrow(/built only by BAML/);
  });
});

describe("an error a nested call threw under a throws union, let through a callback", () => {
  // The nested function throws `OrdB | OrdA` (`int | float`); the callback
  // declares `OrdA | OrdB` (`float | int`), or a union without OrdB. The SDK
  // re-encodes the decoded value against the callback's throws type, so BAML
  // gets the member at the callback's site. Expected values from today's
  // back end (TypeScript has async outer calls only: both back ends refuse a
  // callback in a sync call).
  it("the member is named at the callback's site", async () => {
    for (const cb of [(x: number) => s.ord_inner_sync(x), async (x: number) => s.ord_inner(x)]) {
      expect(await s.ord_outer(cb as any, 0)).toBe("OrdA x");
      expect(await s.ord_outer(cb as any, 1)).toBe("OrdB 7");
    }
    for (const cb of [(x: number) => s.ord_num_inner_sync(x), async (x: number) => s.ord_num_inner(x)]) {
      expect(await s.ord_num_outer(cb as any, 0)).toBe("int 3");
      expect(await s.ord_num_outer(cb as any, 1)).toBe("float 2.5");
      // JavaScript has one number type: a thrown 2.0 reads as 2, an int on
      // both back ends.
      expect(await s.ord_num_outer(cb as any, 2)).toBe("int 2");
    }
  });

  it("a member the callback's throws union lacks is a contract violation, as today", async () => {
    expect(await s.ord_lacks_outer((x) => s.ord_inner_sync(x), 0)).toBe("OrdA x");
    const e = await s.ord_lacks_outer((x) => s.ord_inner_sync(x), 1).catch((x) => x);
    expect(e).toBeInstanceOf(BamlPanic);
    expect(e.className).toBe("baml.panics.HostContractViolation");
  });
});

describe("accounting", () => {
  it("everything returns to zero", async () => {
    gc();
    expect(
      await until(
        () =>
          st().hostValues.size === 0 &&
          st().running.size === 0 &&
          st().hostFns.size < 30 &&
          stats().host_calls_waiting === 0 &&
          stats().calls_in_flight === 0,
      ),
    ).toBe(true);
  });
});

describe("cancel tokens ($baml.cancel)", () => {
  const cancelled = (e: unknown) => {
    expect(e).toBeInstanceOf(BamlAbortError);
    expect((e as any).reason).toBeInstanceOf(BamlCancelledError);
  };

  it("CancelToken is the library's own", async () => {
    // Bound from the library's describe: made, fired and read from JS, and
    // the same object as BAML code's.
    const t = CancelToken.new_sync();
    expect(t.is_cancelled_sync()).toBe(false);
    expect(s.token_fired_sync(t)).toBe(false);
    expect(t.cancel_sync()).toBe(1);
    expect(t.cancel_sync()).toBe(0);
    expect(s.token_fired_sync(t)).toBe(true);
    const u = s.new_token_sync();
    expect(u).toBeInstanceOf(CancelToken);
    expect(u.is_cancelled_sync()).toBe(false);
    expect((await CancelToken.new()).is_cancelled_sync()).toBe(false);
    expect(() => s.nap_sync(1, { $baml: { cancel: {} as any } })).toThrow(/cancel must be a generated baml.spawn.CancelToken/);
  });

  it("a token fired before the call cancels it before it runs, sync too", async () => {
    const t = CancelToken.new_sync();
    t.cancel_sync();
    let err: unknown;
    try {
      s.churn_sync(10, { $baml: { cancel: t } });
    } catch (e) {
      err = e;
    }
    cancelled(err);
    // Fired by BAML code: the same.
    const u = CancelToken.new_sync();
    s.fire_token_sync(u);
    cancelled(await s.nap(10, { $baml: { cancel: u } }).catch((e) => e));
    expect(s.nap_sync(1)).toBe(1);
  });

  it("a token fired during a wait, through its own method", async () => {
    const t = CancelToken.new_sync();
    const start = performance.now();
    const p = s.nap(5000, { $baml: { cancel: t } }).catch((e) => e);
    await sleep(50);
    await t.cancel();
    cancelled(await p);
    expect(performance.now() - start).toBeLessThan(2500);
  });

  it("a token fired during a callback", async () => {
    const t = CancelToken.new_sync();
    let entered!: () => void;
    const inside = new Promise<void>((r) => (entered = r));
    const p = s
      .apply(
        (x) => {
          entered();
          return new Promise<number>(() => void x);
        },
        1,
        { $baml: { cancel: t } },
      )
      .catch((e) => e);
    await inside;
    t.cancel_sync();
    cancelled(await p);
    expect(await s.apply((x) => x, 2)).toBe(2);
    expect(await until(() => stats().host_calls_waiting === 0)).toBe(true);
  });

  it("a token shared by several calls", async () => {
    const t = CancelToken.new_sync();
    const ps = Array.from({ length: 5 }, () => s.nap(5000, { $baml: { cancel: t } }).catch((e) => e));
    const other = s.nap(50);
    await sleep(50);
    t.cancel_sync();
    for (const p of ps) cancelled(await p);
    expect(await other).toBe(50);
  });

  it("a call with two tokens", async () => {
    // Today's option takes one token; `CancelToken.any` combines two, and the
    // call ends when either fires.
    const a = CancelToken.new_sync();
    const b = CancelToken.new_sync();
    const both = CancelToken.any_sync([a, b]);
    const p = s.nap(5000, { $baml: { cancel: both } }).catch((e) => e);
    await sleep(50);
    b.cancel_sync();
    cancelled(await p);
    expect(a.is_cancelled_sync()).toBe(false);
    expect(b.is_cancelled_sync()).toBe(true);
  });

  it("cancelling the call leaves its token untouched", async () => {
    // The call cancelled on its own (its signal, a deadline): its token does
    // not fire, and stays usable for other calls.
    const t = CancelToken.new_sync();
    const ctl = new AbortController();
    const p = s.nap(5000, { $baml: { cancel: t, signal: ctl.signal } }).catch((e) => e);
    await sleep(50);
    ctl.abort();
    expect(await p).toBeInstanceOf(BamlAbortError);
    expect(t.is_cancelled_sync()).toBe(false);
    const late = await s.nap(5000, { $baml: { cancel: t, timeoutMs: 30 } }).catch((e) => e);
    expect(late.reason).toBeInstanceOf(BamlTimeoutError);
    expect(t.is_cancelled_sync()).toBe(false);
    expect(await s.nap(1, { $baml: { cancel: t } })).toBe(1);
  });
});

describe("refused arguments", () => {
  it("a refused argument says where", () => {
    // Values the type checker would have refused, forced past it: the SDK
    // refuses them while it encodes, and names the parameter and the path.
    const mk = () => new Person({ name: "Ada", age: 36, tags: ["a", "b"], address: new Address({ street: "x", zip: 1 }), nick: null });
    const bad = mk();
    (bad.tags as any)[1] = 7;
    expect(() => s.birthday_sync(bad)).toThrow(/birthday: invalid argument: p\.tags\[1\]: expected a string, got number 7$/);
    const deep = mk();
    deep.address = new Address({ street: "x", zip: "1" as any });
    expect(() => s.birthday_sync(deep)).toThrow(/invalid argument: p\.address\.zip: expected int, got string 1$/);
    expect(() => s.counts_sync(["a", "b", 3 as any])).toThrow(/invalid argument: words\[2\]: expected a string, got number 3$/);
    // The second of two parameters.
    expect(() => s.divide_sync(1, "x" as any)).toThrow(/invalid argument: b: expected int, got string x$/);
  });
});

describe("projections", () => {
  it("a generic result typed by an unpinned projection", async () => {
    // `take_any<T extends Source>(source: T) -> T.Item`: the result's type is
    // known once T is, from the instance the library derives.
    expect(s.take_any_sync(new s.TextSource({ text: "hi" }))).toBe("hi");
    expect(s.take_any_sync(new s.CountSource({ n: 3 }))).toBe(3);
    expect(await s.take_any(new s.TextSource({ text: "yo" }))).toBe("yo");
    expect(await s.take_any(new s.CountSource({ n: 4 }))).toBe(4);
  });
});

describe("recursive aliases", () => {
  it("cross at every depth", async () => {
    const deep: any = [1, [2, [3, [4]]], []];
    expect(s.echo_rec_sync(deep)).toEqual(deep);
    expect(s.echo_rec_sync(5)).toBe(5);
    // BAML reads the value at every depth, and builds one.
    expect(s.sum_rec_sync(deep)).toBe(10);
    expect(s.nest_rec_sync(3)).toEqual([[[3]]]);
    expect(s.sum_rec_sync(s.nest_rec_sync(4))).toBe(4);
    // A class among the members, at any depth.
    const r: any = [1, new s.Win({ code: 2 }), [new s.Win({ code: 3 }), [4]]];
    expect(s.echo_result_sync(r)).toEqual(r);
    expect(s.echo_result_sync(new s.Win({ code: 7 }))).toEqual(new s.Win({ code: 7 }));
    // Mutual recursion: a MutualA list holds MutualB values, and back.
    const m: any = ["a", [1, ["b", [2]]]];
    expect(s.echo_mutual_sync(m)).toEqual(m);
    // As class fields, in a list and in a map.
    const h = new s.RecHolder({ rec: [1, [2]], many: [3, [4, [5]]], named: { x: [new s.Win({ code: 1 }), 2], y: 3 }, mutual: ["a", [1]] } as any);
    expect(s.echo_holder_sync(h)).toEqual(h);
    expect(await s.echo_holder(h)).toEqual(h);
  });

  it("refuses what it does not take", () => {
    // At the top: the SDK's own check; at an inner reference: the value
    // crosses self-described and the library checks it against the alias.
    expect(() => s.echo_rec_sync("x" as any)).toThrow(/invalid argument: xs: .* is not a member of int \| list\(unknown\)/);
    expect(() => s.echo_rec_sync([1, ["x"]] as any)).toThrow();
    expect(() => s.echo_mutual_sync([1, [2]] as any)).toThrow();
  });
});

describe("identity", () => {
  it("one BAML object is one reference", () => {
    // The same object crosses with the same handle id while the host holds
    // it: the host gives back the same JS object.
    const t = s.new_token_sync();
    expect(s.same_token_sync(t)).toBe(t);
    expect(s.new_token_sync()).not.toBe(t);
    const [a, b] = s.tokens_twice_sync(t);
    expect(a).toBe(t);
    expect(b).toBe(t);
  });

  it("receiving one object many times balances the library count", async () => {
    // Each crossing is one count; the object gives them all back when it is
    // released or collected: the library's handles go back to where they were.
    const base = stats().handles;
    const t = s.new_token_sync();
    for (let i = 0; i < 2000; i++) expect(s.same_token_sync(t)).toBe(t);
    for (let i = 0; i < 500; i++) for (const x of s.tokens_twice_sync(t)) expect(x).toBe(t);
    expect(stats().handles).toBe(base + 1);
    rt.release(t);
    expect(stats().handles).toBe(base);
  });
});

describe("the handle rule: classes with an underscore field cross by their fields", () => {
  it("a user class with an underscore field", () => {
    const s1 = new s.Sealed({ _key: "k", label: "l" });
    const back = s.echo_sealed_sync(s1);
    expect(back).toEqual(s1);
    expect(back.label).toBe("l");
    expect(s.sealed_key_sync(s1)).toBe("k");
    const made = s.make_sealed_sync("key", "label");
    expect(made).toBeInstanceOf(s.Sealed);
    expect(s.sealed_key_sync(made)).toBe("key");
  });

  it("time values", () => {
    const t = performance.now();
    expect(s.nap_for_sync(new Duration({ _nanoseconds: 20_000_000n }))).toBe("slept");
    expect(s.nap_for_sync(s.make_duration_sync(20))).toBe("slept");
    expect(performance.now() - t).toBeGreaterThanOrEqual(40);
    const d = s.make_duration_sync(1500);
    expect(d).toBeInstanceOf(Duration);
    // A plain class (each instance has its own method fields, so compare
    // the value).
    expect(s.echo_duration_sync(d)._nanoseconds).toBe(d._nanoseconds);
    expect(s.duration_ms_sync(d)).toBe(1500n);
    expect(s.duration_ms_sync(new Duration({ _nanoseconds: 2_000_000n }))).toBe(2n);
  });

  it("an http.Response has plain fields, and its body is a handle", async () => {
    const http = await import("node:http");
    const server = http.createServer((_req, res) => {
      res.writeHead(200, { "Content-Type": "text/plain" });
      res.end("hello from the host");
    });
    await new Promise<void>((ok) => server.listen(0, "127.0.0.1", () => ok()));
    try {
      const port = (server.address() as any).port;
      const r = await s.fetch_url(`http://127.0.0.1:${port}/x`);
      expect(r.status_code).toBe(200);
      expect(r.url.startsWith("http://127.0.0.1")).toBe(true);
      const headers = Object.fromEntries(Object.entries(r.headers).map(([k, v]) => [k.toLowerCase(), v]));
      expect(headers["content-type"]).toBe("text/plain");
      expect(await s.response_text(r)).toBe("hello from the host");
    } finally {
      server.close();
    }
  });
});

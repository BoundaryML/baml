// Calls under load through the TypeScript native SDK (calls.baml): thousands
// of callbacks from many concurrent async calls, deep re-entry, random
// cancellation in the middle of callbacks, function value and handle churn,
// and the accounting that releases what BAML no longer holds.
import * as v8 from "node:v8";
import * as vm from "node:vm";
import { describe, expect, it } from "vitest";
import * as s from "./baml_sdk/index.js";
import * as rt from "./baml_sdk/_baml_native.js";
import { BamlAbortError } from "./baml_sdk/_baml_native.js";

v8.setFlagsFromString("--expose-gc");
const gc: () => void = vm.runInNewContext("gc");
const st = (): any => rt.ensure();
const stats = (): any => st().lib.stats();
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** Runs the collector until `cond()` holds (or time runs out). */
async function settle(cond: () => boolean, seconds = 30): Promise<boolean> {
  const end = performance.now() + seconds * 1000;
  while (performance.now() < end) {
    if (cond()) return true;
    s.cs_churn_sync(50_000);
    s.cs_collect_sync();
    gc();
    await sleep(10);
  }
  return cond();
}

describe("calls under load", () => {
  it("thousands of callbacks, plain and Promise, from concurrent async calls", async () => {
    let count = 0;
    const cb = async (i: number) => {
      count++;
      if (i % 7 === 0) await new Promise((r) => setImmediate(r));
      return 1;
    };
    const results = await Promise.all(Array.from({ length: 200 }, () => s.cs_call_many(cb, 50)));
    expect(results).toEqual(Array(200).fill(50));
    expect(count).toBe(10_000);
    let plain = 0;
    const totals = await Promise.all(Array.from({ length: 32 }, (_, k) => s.cs_call_many((i) => (plain++, i * k), 500)));
    expect(totals).toEqual(Array.from({ length: 32 }, (_, k) => ((499 * 500) / 2) * k));
    expect(plain).toBe(16_000);
  }, 120_000);

  it("deep re-entry", async () => {
    const down = async (n: number): Promise<number> => await s.cs_descend(down, n - 1);
    expect(await s.cs_descend(down, 40)).toBe(40);
    // A sync call inside each callback.
    expect(await s.cs_descend((n) => s.cs_churn_sync(n) * 0 + n, 3)).toBe(4);
  });

  it("callbacks from spawned tasks", async () => {
    expect(await s.cs_in_tasks((x) => x, 4)).toBe(7);
    expect((await Promise.all(Array.from({ length: 100 }, (_, i) => s.cs_in_tasks((x) => x * i, 3)))).reduce((a, b) => a + b)).toBe(
      ((99 * 100) / 2) * 6,
    );
  });

  it("random cancellation during callbacks leaves nothing behind", async () => {
    let seed = 7;
    const rnd = () => ((seed = (seed * 1103515245 + 12345) % 2147483648) / 2147483648);
    const cb = async (_i: number) => {
      await sleep(rnd() * 10);
      return 1;
    };
    const ctls = Array.from({ length: 300 }, () => new AbortController());
    const calls = ctls.map((c) => s.cs_call_many(cb, 20, { $baml: { signal: c.signal } }));
    await sleep(20);
    ctls.forEach((c, i) => i % 3 === 0 && c.abort());
    const done = await Promise.allSettled(calls);
    const ok = done.filter((d) => d.status === "fulfilled" && d.value === 20).length;
    const aborted = done.filter((d) => d.status === "rejected" && d.reason instanceof BamlAbortError).length;
    expect(ok + aborted).toBe(300);
    expect(aborted).toBeGreaterThanOrEqual(1);
    // Late answers to cancelled calls are dropped; nothing stays registered.
    expect(await settle(() => st().running.size === 0 && stats().host_calls_waiting === 0 && stats().calls_in_flight === 0)).toBe(true);
  }, 60_000);

  it("function values and handles churn back to where they started", async () => {
    gc();
    const base = stats().handles;
    for (let i = 0; i < 2000; i++) {
      const add = s.cs_adder_sync(i);
      expect(add.callSync(1)).toBe(i + 1);
      const box = await s.cs_box((x) => x + i);
      expect(await s.cs_unbox(box, 1)).toBe(i + 1);
      // The function value passed back into a sync call (no host function).
      expect(s.cs_unbox_sync(await s.cs_box(add), 0)).toBe(i);
    }
    expect(await settle(() => stats().handles <= base + 5)).toBe(true);
  }, 120_000);

  it("host functions BAML no longer holds are let go", async () => {
    const before = st().hostFns.size;
    for (let i = 0; i < 3000; i++) await s.cs_call_many(() => i, 1);
    expect(await settle(() => st().hostFns.size < before + 100)).toBe(true);
  }, 120_000);

  it("ends with everything back to zero", async () => {
    gc();
    expect(
      await settle(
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

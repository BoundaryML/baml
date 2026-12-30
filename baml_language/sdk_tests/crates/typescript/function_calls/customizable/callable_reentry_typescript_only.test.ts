/** TypeScript-only callable reentry.
 * Node sync entries reject host callbacks. Promises use application-owned
 * AbortSignals; these assertions do not promise bridge-driven cancellation.
 * Native-blocking cases require an external process deadline.
 */
import "./baml_sdk/index.js";
import { describe, expect, it } from "vitest";
import * as baml from "./baml_sdk/host_callable_tests/index.js";
import { isTestRuntime } from "./test_runtime.js";

let AsyncLocalStorage: typeof import("node:async_hooks").AsyncLocalStorage;
let nextTurn: typeof import("node:timers/promises").setImmediate;
if (isTestRuntime("node")) {
  ({ AsyncLocalStorage } = await import(
    /* @vite-ignore */ ["node", "async_hooks"].join(":")
  ));
  ({ setImmediate: nextTurn } = await import(
    /* @vite-ignore */ ["node", "timers/promises"].join(":")
  ));
}

describe.runIf(isTestRuntime("node"))(
  "callable_reentry_typescript_only",
  async () => {
    // SDK_PARITY_LINT(skip): Node event loop, AsyncLocalStorage, or cooperative Promise cancellation
    it("async_reentry_preserves_async_local_storage_typescript_only", async () => {
      const request = new AsyncLocalStorage<string>();
      const seen: Array<[string, number]> = [];
      const leaf = async (value: number) => {
        expect(request.getStore()).toBe("A");
        seen.push(["leaf", value]);
        await nextTurn();
        expect(request.getStore()).toBe("A");
        return value + 1;
      };
      const callback = async (value: number) => {
        expect(request.getStore()).toBe("A");
        seen.push(["outer", value]);
        return await baml.call_int_callback(
          leaf as unknown as (value: number) => number,
          value,
        );
      };
      await request.run("A", async () => {
        expect(
          await baml.call_int_callback(
            callback as unknown as (value: number) => number,
            6,
          ),
        ).toBe(7);
        expect(request.getStore()).toBe("A");
      });
      expect(seen).toEqual([
        ["outer", 6],
        ["leaf", 6],
      ]);
    });
  },
);

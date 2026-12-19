import { describe, it, expect } from "vitest";

import "./baml_sdk/index.js";
import * as lorem from "./baml_sdk/lorem/index.js";
import { Done } from "./baml_sdk/ai/stream/index.js";
import { isTestRuntime } from "./test_runtime.js";

let withReplayServer: typeof import("./replay_harness.js").withReplayServer =
  () => async () => {};
if (isTestRuntime("node")) {
  ({ withReplayServer } = await import("./replay_harness.js"));
}

const T = 30_000;

describe.runIf(isTestRuntime("node"))("streaming e2e — string-typed T", () => {
  it(
    "streaming_e2e_next_yields_10_partials_and_drains_to_stream_finished",
    { timeout: T },
    withReplayServer("replay_extract_string", () => {
      const stream = lorem.stream_e2e_extract$stream_sync(
        "ignored-by-replay-server",
      );
      let results = 0;
      for (;;) {
        const v: unknown = stream.nextSync();
        if (v instanceof Done) break;
        results += 1;
        expect(typeof v).toBe("string");
        expect(results).toBeLessThan(10_000);
      }
      expect(results).toBeGreaterThanOrEqual(10);
      expect(typeof stream.finalSync()).toBe("string");
    }),
  );

  it(
    "streaming_e2e_async_next_async_yields_10_partials",
    { timeout: T },
    withReplayServer("replay_extract_string", async () => {
      const stream = await lorem.stream_e2e_extract$stream(
        "ignored-by-replay-server",
      );
      let results = 0;
      for (;;) {
        const v: unknown = await stream.next();
        if (v instanceof Done) break;
        results += 1;
        expect(typeof v).toBe("string");
        expect(results).toBeLessThan(10_000);
      }
      expect(results).toBeGreaterThanOrEqual(10);
      expect(typeof (await stream.final())).toBe("string");
    }),
  );

  it(
    "streaming_e2e_baml_driven_collect_keeps_the_s_stream_finished_union_engine_side",
    { timeout: T },
    withReplayServer("replay_extract_string", () => {
      const result = lorem.stream_e2e_collect_sync("ignored-by-replay-server");
      expect(result).toBeInstanceOf(lorem.StreamE2ECollectResult);
      expect(result.next_calls.length).toBeGreaterThanOrEqual(10);
      for (const item of result.next_calls) {
        expect(typeof item).toBe("string");
      }
      expect(typeof result.final_call).toBe("string");
    }),
  );
});

describe.runIf(isTestRuntime("node"))("streaming e2e — class-typed T", () => {
  it(
    "streaming_e2e_next_yields_10_doc_partials_final_is_a_typed_streaming_doc",
    { timeout: T },
    withReplayServer("replay_extract_doc", () => {
      const stream = lorem.stream_e2e_extract_doc$stream_sync(
        "ignored-by-replay-server",
      );
      let results = 0;
      for (;;) {
        const v: unknown = stream.nextSync();
        if (v instanceof Done) break;
        results += 1;
        expect(v).toBeInstanceOf(lorem.StreamingDoc);
        expect(results).toBeLessThan(10_000);
      }
      expect(results).toBeGreaterThanOrEqual(10);
      expect(stream.finalSync()).toBeInstanceOf(lorem.StreamingDoc);
    }),
  );

  it(
    "streaming_e2e_async_class_typed_next_async_yields_10_partials",
    { timeout: T },
    withReplayServer("replay_extract_doc", async () => {
      const stream = await lorem.stream_e2e_extract_doc$stream(
        "ignored-by-replay-server",
      );
      let results = 0;
      for (;;) {
        const v: unknown = await stream.next();
        if (v instanceof Done) break;
        results += 1;
        expect(v).toBeInstanceOf(lorem.StreamingDoc);
        expect(results).toBeLessThan(10_000);
      }
      expect(results).toBeGreaterThanOrEqual(10);
      expect(await stream.final()).toBeInstanceOf(lorem.StreamingDoc);
    }),
  );

  it(
    "streaming_e2e_baml_driven_collect_returns_the_final_doc",
    { timeout: T },
    withReplayServer("replay_extract_doc", () => {
      const result = lorem.stream_e2e_collect_doc_sync("ignored-by-replay-server");
      expect(result).toBeInstanceOf(lorem.StreamingDoc);
      expect(result).toHaveProperty("title");
    }),
  );
});

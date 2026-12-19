import { existsSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { replay_serve_detached_sync } from "./baml_sdk/replay/index.js";

function recordingPath(name: string): string {
  let dir = dirname(fileURLToPath(import.meta.url));
  while (basename(dir) !== "sdk_tests") {
    const parent = dirname(dir);
    if (parent === dir) {
      throw new Error("could not locate the sdk_tests/ ancestor directory");
    }
    dir = parent;
  }
  const rec = join(
    dir,
    "fixtures",
    "llm_functions",
    "recordings",
    `${name}.snap.sse`,
  );
  if (!existsSync(rec)) throw new Error(`missing recording ${rec}`);
  return rec;
}

export function withReplayServer(
  recording: string,
  body: () => void | Promise<void>,
): () => Promise<void> {
  return async () => {
    const addr = replay_serve_detached_sync(recordingPath(recording));
    process.env.BAML_REPLAY_BASE_URL = `http://${addr}`;
    process.env.BAML_REPLAY_API_KEY = "replay-test-key";
    try {
      await body();
    } finally {
      try {
        await fetch(`http://${addr}/__replay__/shutdown`, { method: "POST" });
      } catch {
      }
      delete process.env.BAML_REPLAY_BASE_URL;
      delete process.env.BAML_REPLAY_API_KEY;
    }
  };
}

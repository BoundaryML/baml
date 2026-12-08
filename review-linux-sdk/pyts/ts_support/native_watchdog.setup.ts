import { afterEach, beforeEach } from "vitest";
import { Worker } from "node:worker_threads";

const limit = Number(process.env.BAML_NATIVE_E2E_TEST_TIMEOUT_SECS ?? "120") * 1000;
const dog = new Worker(
  `const { parentPort } = require("node:worker_threads");
const fs = require("node:fs");
let timer;
parentPort.on("message", (m) => {
  clearTimeout(timer);
  if (m.name === undefined) return;
  timer = setTimeout(() => {
    fs.writeSync(2, "\\n[native e2e] test did not finish within " + m.limit / 1000 + " s (a native call that never returns?): " + m.name + "\\n");
    process.kill(process.pid, "SIGKILL");
  }, m.limit);
});`,
  { eval: true },
);
dog.unref();

function fullName(task: { name: string; suite?: { name: string; suite?: unknown } | undefined; file?: { name: string } }): string {
  const parts: string[] = [task.name];
  let s = task.suite as { name: string; suite?: unknown } | undefined;
  while (s && s.name) {
    parts.unshift(s.name);
    s = s.suite as typeof s;
  }
  return (task.file ? task.file.name + " > " : "") + parts.join(" > ");
}

beforeEach((ctx) => {
  dog.postMessage({ name: fullName(ctx.task as never), limit });
});
afterEach(() => {
  dog.postMessage({});
});

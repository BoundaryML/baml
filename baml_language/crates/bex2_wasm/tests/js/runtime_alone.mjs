// The runtime module on its own: instantiation, initialization, an idle
// driver tick, every VFS export through the loader's helpers, the env and
// clock imports, tolerance of late and unknown completions, and memory
// growth. Prints "ok" on success. Usage: node runtime_alone.mjs <runtime.wasm>

import { Status, VfsError } from "../../js/loader.mjs";
import { check, eq, instantiateCapturing, put } from "./harness.mjs";

const path = process.argv[2];
const t0 = performance.now();
const { rt, host, completions } = await instantiateCapturing(path, {
  env: { GREETING: "hello", EMPTY: "" },
  files: { "/data/a.txt": "alpha", "/data/sub/b.bin": new Uint8Array([0, 1, 2, 255]) },
  cwd: "/data",
  maxHeapBytes: 64 << 20,
});
const instantiateMs = performance.now() - t0;

// Initialization read the clock; registering the empty program armed nothing.
check(rt.stats.now_ns > 0, "the clock import was called during initialization");

// Idle tick: no program tasks, no deadline.
const scratch = rt.exports.baml_wasm_alloc(8);
eq(rt.exports.baml_wasm_tick(-1n, scratch), 0, "idle tick returns 0");
eq(new DataView(rt.exports.memory.buffer).getBigInt64(scratch, true), -1n, "no deadline");

// VFS helpers.
eq(rt.readText("/data/a.txt"), "alpha", "readText");
eq([...rt.readFile("sub/b.bin")], [0, 1, 2, 255], "readFile, relative to cwd");
const st = rt.stat("/data/a.txt");
eq([st.type, st.size], ["file", 5], "stat file");
eq(rt.stat("/data").type, "dir", "stat dir");
eq(rt.readDir("/data"), [{ name: "a.txt", type: "file" }, { name: "sub", type: "dir" }], "readDir");
rt.mkdir("/x/y/z");
eq(rt.stat("/x/y/z").type, "dir", "mkdir creates parents");
rt.writeFile("/x/y/z/f", "1");
let err = null;
try {
  rt.remove("/x");
} catch (e) {
  err = e;
}
check(err instanceof VfsError && err.code === "ENOTEMPTY", `remove non-empty dir fails: ${err}`);
rt.remove("/x", { recursive: true });
err = null;
try {
  rt.stat("/x");
} catch (e) {
  err = e;
}
check(err instanceof VfsError && err.code === "ENOENT", `removed tree is gone: ${err}`);
rt.setCwd("/data/sub");
eq([...rt.readFile("b.bin")], [0, 1, 2, 255], "setCwd");
// Host writes are not program changes.
eq(rt.drainChanges(), [], "drainChanges after host writes");
rt.clearFiles();
eq(rt.readDir("/").map((e) => e.name), ["tmp"], "clearFiles leaves /tmp");

// env_get: value, missing key, empty value, and a stable length when the
// buffer is too small.
const key = (s) => {
  const b = new TextEncoder().encode(s);
  return [put(rt, b), b.length];
};
const out = rt.exports.baml_wasm_alloc(64);
let [kp, kl] = key("GREETING");
eq(host.env_get(kp, kl, out, 64), 5, "env_get length");
eq(new TextDecoder().decode(new Uint8Array(rt.exports.memory.buffer, out, 5)), "hello", "env_get value");
eq(host.env_get(kp, kl, out, 2), 5, "env_get reports the full length for a short buffer");
eq(host.env_get(kp, kl, out, 2), 5, "env_get length is stable");
[kp, kl] = key("MISSING");
eq(host.env_get(kp, kl, out, 64), -1, "env_get missing");
[kp, kl] = key("EMPTY");
eq(host.env_get(kp, kl, out, 64), 0, "env_get empty value");
check(typeof host.now_ns() === "bigint", "now_ns returns an i64");
check(host.wall_time_ns() > 1_600_000_000_000_000_000n, "wall_time_ns is Unix time in ns");

// Late and unknown completions are ignored.
rt.complete(9999, Status.Data, "late data");
rt.complete(9999, Status.End);
rt.complete(0, Status.Error, "op zero");
await new Promise((r) => setTimeout(r, 5));

// A timer import completes through the protocol; cancelling one stops it.
host.timer_start(77, 1);
host.timer_start(78, 1);
host.timer_cancel(78);
await new Promise((r) => setTimeout(r, 20));
eq(completions.filter((c) => c.op === 77).map((c) => c.status), [Status.End], "timer 77 completed once");
eq(completions.filter((c) => c.op === 78).length, 0, "cancelled timer 78 never completes");

// Memory growth: a 16 MiB file grows linear memory.
const before = rt.exports.memory.buffer.byteLength;
const big = new Uint8Array(16 << 20);
big[big.length - 1] = 42;
rt.writeFile("/big", big);
const after = rt.exports.memory.buffer.byteLength;
check(after > before, `memory grew (${before} -> ${after})`);
const back = rt.readFile("/big");
eq([back.length, back[back.length - 1]], [big.length, 42], "large file round trip");
rt.remove("/big");

rt.close();
console.log(JSON.stringify({ ok: true, instantiateMs, memoryBytes: after, stats: rt.stats }));

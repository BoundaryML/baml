#!/usr/bin/env node
// Runs a linked BAML wasm module the way a natively packed executable runs.
//
//   node run.mjs <module.wasm> [program arguments...]
//   node run.mjs <module.wasm> --call <function> [json-args]
//
// The first form uses the program's pack dispatch table: the arguments are
// parsed as the packed executable parses them (subcommand, `--param value`,
// `--json-args`). The second calls an exported function by name with JSON
// arguments (an object or an array).
//
// Output mirrors `bex2_runtime::cli_entry`: a non-null result is printed to
// stdout followed by a newline (plain scalars and strings as text, other
// values as JSON); an uncaught exception prints
// `error (uncaught exception): <message>` (and the indented context) to
// stderr and exits 1; `baml.panics.Exit` exits with its code; usage errors
// print `error: <message>` and exit 2; failed initialization prints
// `error (initialization failed): <message>` and exits 1.
//
// Environment: the process environment is passed to the program.
// `BAML_GC_STRESS=1` collects at every allocation; `BAML_MAX_HEAP_BYTES` sets
// the heap limit. `BAML_WASM_MOUNT` lists host directories (separated by the
// platform's path delimiter) that are copied into the virtual file system at
// the same absolute paths before the call; the program's changes under them
// are written back to the host afterwards. The working directory is the
// host's when it lies under a mount, else `/`.

import {
  mkdirSync,
  readdirSync,
  readFileSync,
  renameSync,
  rmSync,
  writeFileSync,
  writeSync as fsWriteSync,
} from "node:fs";
import { basename, delimiter, dirname, join, resolve, sep } from "node:path";
import { BamlRuntime } from "./loader.mjs";

const argv = process.argv.slice(2);
if (argv.length < 1) {
  process.stderr.write("usage: run.mjs <module.wasm> [args...] | <module.wasm> --call <function> [json-args]\n");
  process.exit(2);
}
const modulePath = argv[0];
const direct = argv[1] === "--call";
const progName = basename(modulePath).replace(/\.wasm$/, "");

const env = { ...process.env };
const options = {
  env,
  args: [progName, ...argv.slice(1)],
  gcStress: env.BAML_GC_STRESS === "1",
};
if (env.BAML_MAX_HEAP_BYTES) options.maxHeapBytes = Number(env.BAML_MAX_HEAP_BYTES);

// Output is written synchronously so it is complete before the process exits
// and ordered with respect to the runner's own messages.
const writeSync = (fd) => (bytes) => {
  let off = 0;
  while (off < bytes.length) {
    try {
      off += fsWriteSync(fd, bytes, off, bytes.length - off);
    } catch (e) {
      if (e.code !== "EAGAIN") throw e;
    }
  }
};
options.stdout = writeSync(1);
options.stderr = writeSync(2);
const out = (s) => options.stdout(new TextEncoder().encode(s));
const err = (s) => options.stderr(new TextEncoder().encode(s));

const mounts = (env.BAML_WASM_MOUNT ?? "").split(delimiter).filter(Boolean).map((d) => resolve(d));
const skip = resolve(modulePath);
const underMount = (p) => mounts.some((m) => p === m || p.startsWith(m + sep));
const files = {};
function collect(dir) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, entry.name);
    if (entry.isDirectory()) collect(p);
    else if (entry.isFile() && p !== skip) files[p] = readFileSync(p);
  }
}
for (const m of mounts) collect(m);
options.files = files;
if (underMount(process.cwd())) options.cwd = process.cwd();

let rt;
try {
  rt = await BamlRuntime.instantiate(readFileSync(modulePath), options);
  for (const m of mounts) rt.mkdir(m);
} catch (e) {
  err(`error: ${e.message}\n`);
  process.exit(1);
}

/** Applies the program's file-system changes under the mounts to the host. */
function syncBack() {
  for (const c of rt.drainChanges()) {
    if (c.kind === "overflow") {
      err("warning: the virtual file system change log overflowed; host copies may be stale\n");
      continue;
    }
    if (!underMount(c.path) && !(c.to && underMount(c.to))) continue;
    try {
      switch (c.kind) {
        case "write":
          mkdirSync(dirname(c.path), { recursive: true });
          writeFileSync(c.path, rt.readFile(c.path));
          break;
        case "mkdir":
          mkdirSync(c.path, { recursive: true });
          break;
        case "remove":
          rmSync(c.path, { recursive: true, force: true });
          break;
        case "rename":
          renameSync(c.path, c.to);
          break;
      }
    } catch {
      // The path changed again later in the log (or no longer exists in the
      // VFS); a later entry brings the host copy up to date.
    }
  }
}

let outcome;
if (direct) {
  if (argv.length < 3) {
    err("error: --call needs a function name\n");
    process.exit(2);
  }
  outcome = await rt.callRaw(argv[2], argv[3] ?? "{}");
} else {
  outcome = await rt.callRaw(progName, argv.slice(1), { packed: true });
}
if (mounts.length > 0) syncBack();
rt.close();

let code = 0;
if (outcome.status === "returned") {
  if (outcome.display !== null && outcome.display !== undefined) out(`${outcome.display}\n`);
} else {
  switch (outcome.kind) {
    case "exit":
      break;
    case "arguments":
      err(`error: ${outcome.message}\n`);
      break;
    case "init":
      err(`error (initialization failed): ${outcome.message}\n`);
      break;
    case "render":
      err(`error: failed to format return value: ${outcome.message}\n`);
      break;
    default:
      err(`error (uncaught exception): ${outcome.message}\n`);
      if (outcome.context) err(`  ${outcome.context}\n`);
  }
  code = outcome.exit_code;
}
process.exit(code);

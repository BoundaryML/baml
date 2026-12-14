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

import * as fs from "node:fs";
import * as path from "node:path";
import { readdirSync, readFileSync, writeSync as fsWriteSync } from "node:fs";
import { basename, delimiter, join, resolve, sep } from "node:path";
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
const underMount = (p) => mounts.some((m) => p === m || p.startsWith(m.endsWith(sep) ? m : m + sep));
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

/**
 * Brings the host directories under `mounts` up to date with the final VFS
 * tree for every path in `changes` (the VFS change log), and returns one
 * message per path that could not be updated.
 *
 * Paths are reconciled against the final tree rather than by replaying the
 * log, so a file written and then renamed arrives with its contents. A path
 * is only touched when it lies under a mount and no symbolic link takes it
 * outside one. After a change-log overflow, the mounts and every path in
 * `snapshot` (what was copied into the VFS at start) are reconciled.
 */
function reconcile(fs, path, rt, mounts, snapshot, changes) {
  const under = (root, p) => p === root || p.startsWith(root.endsWith(path.sep) ? root : root + path.sep);
  const underMount = (p) => mounts.some((m) => under(m, p));
  const realMounts = [];
  for (const m of mounts) {
    try {
      realMounts.push(fs.realpathSync(m));
    } catch {
      // A mount that no longer exists accepts no writes.
    }
  }
  const lstat = (p) => {
    try {
      return fs.lstatSync(p);
    } catch {
      return null;
    }
  };
  // The nearest existing ancestor of `p` must resolve inside a mount.
  const checkConfined = (p) => {
    let dir = path.dirname(p);
    while (lstat(dir) === null && path.dirname(dir) !== dir) dir = path.dirname(dir);
    const real = fs.realpathSync(dir);
    if (!realMounts.some((m) => under(m, real))) throw new Error("resolves outside the mounted directories");
  };
  const vfsType = (p) => {
    try {
      return rt.stat(p).type;
    } catch {
      return null;
    }
  };
  const copyOut = (p, type) => {
    checkConfined(p);
    const host = lstat(p);
    if (host?.isSymbolicLink()) throw new Error("is a symbolic link on the host");
    if (type === "dir") {
      if (host !== null && !host.isDirectory()) fs.rmSync(p, { force: true });
      fs.mkdirSync(p, { recursive: true });
      for (const entry of rt.readDir(p)) copyOut(path.join(p, entry.name), entry.type);
    } else {
      if (host?.isDirectory()) fs.rmSync(p, { recursive: true, force: true });
      fs.mkdirSync(path.dirname(p), { recursive: true });
      fs.writeFileSync(p, rt.readFile(p));
    }
  };

  const touched = new Set();
  let overflow = false;
  for (const c of changes) {
    if (c.kind === "overflow") {
      overflow = true;
      continue;
    }
    if (underMount(c.path)) touched.add(c.path);
    if (c.to !== undefined && underMount(c.to)) touched.add(c.to);
  }
  if (overflow) {
    for (const m of mounts) touched.add(m);
    for (const p of snapshot) touched.add(p);
  }
  const failures = [];
  // Parents before children, so a directory is in place before its entries.
  for (const p of [...touched].sort()) {
    try {
      const type = vfsType(p);
      if (type !== null) {
        copyOut(p, type);
      } else if (!mounts.includes(p) && lstat(p) !== null) {
        checkConfined(p);
        fs.rmSync(p, { recursive: true, force: true });
      }
    } catch (e) {
      failures.push(`${p}: ${e?.message ?? e}`);
    }
  }
  return failures;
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
const syncFailures =
  mounts.length > 0 ? reconcile(fs, path, rt, mounts, [...Object.keys(files), ...mounts], rt.drainChanges()) : [];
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
if (syncFailures.length > 0) {
  err(`error: could not write file changes back to the mounted directories:\n${syncFailures.map((f) => `  ${f}\n`).join("")}`);
  if (code === 0) code = 1;
}
process.exit(code);

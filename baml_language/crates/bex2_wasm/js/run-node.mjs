// Node 22+ host filesystem provider and CLI runner shared by `baml run --wasm`,
// `baml test --wasm`, and packed `.mjs` executables.
//
// `nodeFsProvider` in `loader.mjs` makes the filesystem calls.
//
// `baml build --wasm` copies this file into the packed `.mjs`, rewriting the
// import lines below (`node_runner_source` in `baml_cli/src/wasm_build.rs`), so
// keep each import on one line and without `as` inside braces.

import * as fs from "node:fs/promises";
import { constants, readFileSync, readlinkSync } from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { BamlRuntime, nodeFsProvider } from "./loader.mjs";

/** The filesystem provider for this Node process. */
export const createNodeFs = () => nodeFsProvider({ fs, constants, os, path });

const NOT_UTF8 = new Uint8Array([0xff]);

/**
 * Looks up an environment variable, as raw bytes when it is not valid UTF-8.
 *
 * `process.env` has already replaced invalid bytes with U+FFFD. Linux still has
 * the original; elsewhere a value with that character is taken to be invalid,
 * because passing on a changed value would be worse than an error.
 */
function nodeEnv(key) {
  const value = process.env[key];
  if (typeof value !== "string") return undefined;
  if (!value.includes("\uFFFD") || process.platform === "win32") return value;
  let environ;
  try {
    environ = readFileSync("/proc/self/environ");
  } catch {
    return NOT_UTF8;
  }
  const prefix = Buffer.from(`${key}=`);
  for (let at = 0; at < environ.length; ) {
    const nul = environ.indexOf(0, at);
    const end = nul < 0 ? environ.length : nul;
    if (environ.subarray(at, at + prefix.length).equals(prefix)) {
      const raw = environ.subarray(at + prefix.length, end);
      // JavaScript may have assigned a new value since the process started.
      return raw.toString("utf8") === value ? raw : value;
    }
    at = end + 1;
  }
  return value;
}

/** The system's timezone setting when `TZ` is unset, like the native runtime. */
function nodeTimeZone() {
  if (process.platform === "win32") return Intl.DateTimeFormat().resolvedOptions().timeZone;
  try {
    return readlinkSync("/etc/localtime");
  } catch {
    return undefined;
  }
}

/** Creates a line reader over a Node stream, by default `process.stdin`. */
export function createNodeStdin(stream) {
  const waiters = [];
  let input = null;
  let partial = []; // chunks of a line whose end has not been read
  let rest = Buffer.alloc(0); // bytes after the last line taken
  let ended = false;
  let failure = null;

  function takeLine() {
    const nl = rest.indexOf(10);
    const end = nl < 0 ? rest.length : nl + 1;
    if (end > 0) partial.push(rest.subarray(0, end));
    rest = rest.subarray(end);
    if (nl < 0 && !ended) return null;
    const line = Buffer.concat(partial);
    partial = [];
    return line;
  }

  function serve() {
    while (waiters.length > 0) {
      const line = takeLine();
      if (line !== null) waiters.shift().resolve(line);
      else if (failure !== null) waiters.shift().reject(failure);
      else break;
    }
    // An open pipe or terminal must not keep the process alive once nothing reads
    // it. Files have no `ref`, and no need for it.
    if (waiters.length > 0) {
      input.ref?.();
      input.resume();
    } else {
      input.pause();
      input.unref?.();
    }
  }

  function open() {
    input = stream ?? process.stdin;
    input.on("data", (chunk) => {
      rest = rest.length > 0 ? Buffer.concat([rest, chunk]) : chunk;
      serve();
    });
    input.on("end", () => {
      ended = true;
      serve();
    });
    input.on("error", (e) => {
      failure = e;
      serve();
    });
  }

  return {
    readLine({ signal } = {}) {
      return new Promise((resolve, reject) => {
        const waiter = { resolve, reject };
        signal?.addEventListener("abort", () => {
          const at = waiters.indexOf(waiter);
          if (at < 0) return;
          waiters.splice(at, 1);
          serve();
        });
        waiters.push(waiter);
        if (input === null) open();
        serve();
      });
    },
  };
}

/**
 * Runs a BAML wasm binary from Node as a CLI command (used by `baml run --wasm`,
 * `baml test --wasm`, and packed `.mjs` entrypoints). `program` is the wasm
 * bytes, or a function that instantiates them with the options it is given.
 */
export async function runNodeCli(
  program,
  {
    progName,
    argv,
    guestArgv,
    callName,
    cliMode = "packed",
    outputFormat = "text",
    compiler,
    supportsRuntimeCompile = true,
    defaultCompilerPath,
  },
) {
  // Output to a closed pipe is dropped, as in the native runtime. Without a
  // listener Node ends the process with a stack trace.
  for (const out of [process.stdout, process.stderr]) out.on("error", () => {});
  const compilerPath = supportsRuntimeCompile
    ? process.env.BAML_WASM_COMPILER || defaultCompilerPath
    : undefined;
  const rawCompiler =
    compiler ?? (compilerPath ? await fs.readFile(compilerPath) : undefined);
  const instantiate =
    typeof program === "function"
      ? program
      : (options) => BamlRuntime.instantiate(program, options);
  const rt = await instantiate({
    env: nodeEnv,
    timeZone: nodeTimeZone,
    stdin: createNodeStdin(),
    args: guestArgv ?? [progName, ...argv],
    fs: createNodeFs(),
    compiler: rawCompiler,
    gcStress: process.env.BAML_GC_STRESS === "1",
    maxHeapBytes: process.env.BAML_WASM_MAX_HEAP
      ? Number(process.env.BAML_WASM_MAX_HEAP)
      : undefined,
  });
  try {
    const outcome = await rt.callRaw(
      callName ?? progName,
      argv,
      cliMode === "packed" ? { packed: true } : { cli: true },
    );
    if (outcome.status === "returned") {
      if (outputFormat === "json") {
        if (outcome.json !== null && outcome.json !== undefined) {
          process.stdout.write(outcome.json);
          if (!outcome.json.endsWith("\n")) process.stdout.write("\n");
        }
      } else if (outcome.display !== null && outcome.display !== undefined) {
        process.stdout.write(outcome.display);
        if (!outcome.display.endsWith("\n")) process.stdout.write("\n");
      }
      return 0;
    }
    if (outcome.kind !== "exit") {
      if (outcome.message) {
        process.stderr.write(outcome.message);
        if (!outcome.message.endsWith("\n")) process.stderr.write("\n");
      }
      if (outcome.context) {
        process.stderr.write(outcome.context);
        if (!outcome.context.endsWith("\n")) process.stderr.write("\n");
      }
    }
    return outcome.exit_code ?? 1;
  } finally {
    rt.close();
  }
}

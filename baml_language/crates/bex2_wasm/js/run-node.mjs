// Node 22+ host filesystem provider and CLI runner shared by `baml run --wasm`,
// `baml test --wasm`, and packed `.mjs` executables.
//
// `createNodeFs` in `loader.mjs` makes the filesystem calls.

import * as fs from "node:fs/promises";
import { constants } from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { BamlRuntime, createNodeFs as createNodeFsFrom } from "./loader.mjs";

/** The filesystem provider for this Node process. */
export const createNodeFs = () => createNodeFsFrom({ fs, constants, os, path });

/**
 * Runs a BAML wasm binary from Node as a CLI command (used by `baml run --wasm`,
 * `baml test --wasm`, and packed `.mjs` entrypoints).
 */
export async function runNodeCli(
  wasmBytes,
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
  const compilerPath = supportsRuntimeCompile
    ? process.env.BAML_WASM_COMPILER || defaultCompilerPath
    : undefined;
  const rawCompiler =
    compiler ?? (compilerPath ? await fs.readFile(compilerPath) : undefined);
  const rt = await BamlRuntime.instantiate(wasmBytes, {
    env: process.env,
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

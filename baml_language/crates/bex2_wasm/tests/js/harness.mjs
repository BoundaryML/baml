// Helpers for the Node tests of the runtime module.
//
// `instantiateCapturing` instantiates through the loader while capturing the
// `baml_host` import object the loader built and every completion it
// delivers, so a test can call host imports directly and observe the
// completion protocol.

import { readFileSync } from "node:fs";
import { BamlRuntime } from "../../js/loader.mjs";

export async function instantiateCapturing(path, options = {}) {
  const original = WebAssembly.instantiate;
  const captured = { host: null, completions: [] };
  WebAssembly.instantiate = async (source, imports) => {
    // Other modules (Node's own HTTP parser) are instantiated unchanged.
    if (!imports?.baml_host) return original(source, imports);
    captured.host = imports.baml_host;
    const result = await original(source, imports);
    const instance = result.instance ?? result;
    const exports = { ...instance.exports };
    const complete = instance.exports.baml_wasm_complete;
    exports.baml_wasm_complete = (op, ptr, len, status) => {
      const data = new Uint8Array(instance.exports.memory.buffer).slice(ptr, ptr + len);
      captured.completions.push({ op, status, data, at: performance.now() });
      return complete(op, ptr, len, status);
    };
    const wrapped = { exports };
    return result.instance ? { module: result.module, instance: wrapped } : wrapped;
  };
  try {
    const rt = await BamlRuntime.instantiate(readFileSync(path), options);
    return { rt, ...captured };
  } finally {
    WebAssembly.instantiate = original;
  }
}

export function check(cond, message) {
  if (!cond) throw new Error(`check failed: ${message}`);
}

export function eq(actual, expected, message) {
  const str = (v) => JSON.stringify(v, (_, x) => (typeof x === "bigint" ? `${x}n` : x));
  const a = str(actual);
  const e = str(expected);
  if (a !== e) throw new Error(`${message}: expected ${e}, got ${a}`);
}

/** Copies `bytes` into a new runtime buffer; returns its address. */
export function put(rt, bytes) {
  const ptr = rt.exports.baml_wasm_alloc(bytes.length);
  new Uint8Array(rt.exports.memory.buffer).set(bytes, ptr);
  return ptr;
}

export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

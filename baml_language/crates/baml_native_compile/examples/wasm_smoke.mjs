// Instantiates the `wasm_smoke` example module and runs it. See
// `wasm_smoke.rs` for how to build it.
import { readFileSync } from "node:fs";

const bytes = readFileSync(process.argv[2]);
// The compiler's dependency graph links `wasm-bindgen` (through `uuid`),
// which leaves placeholder imports that `wasm-bindgen` would rewrite. Nothing
// on the compile path calls them; each stub traps if something does.
const imports = {};
for (const { module, name, kind } of WebAssembly.Module.imports(new WebAssembly.Module(bytes))) {
  if (kind !== "function") throw new Error(`unexpected import ${module}.${name}`);
  imports[module] ??= {};
  imports[module][name] = () => {
    throw new Error(`import ${module}.${name} was called`);
  };
}
const { instance } = await WebAssembly.instantiate(bytes, imports);
let started = performance.now();
let status = instance.exports.prepare();
const prepared = performance.now() - started;
started = performance.now();
if (status === 0) status = instance.exports.compile_twice();
const compiled = performance.now() - started;
const memory = new Uint8Array(instance.exports.memory.buffer);
const ptr = instance.exports.out_ptr();
const len = instance.exports.out_len();
process.stdout.write(new TextDecoder().decode(memory.subarray(ptr, ptr + len)));
console.log(
  `status ${status}; host image built and decoded in ${prepared.toFixed(0)} ms; ` +
    `two compiles in ${compiled.toFixed(0)} ms`,
);
process.exit(status === 0 ? 0 : 1);

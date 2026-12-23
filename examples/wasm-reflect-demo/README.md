# `reflect.Package.compile` Browser WebAssembly Demo

Interactive browser playground that dynamically compiles and executes user-written BAML code inside WebAssembly using `baml build --wasm` and the sidecar `baml_wasm_compiler.wasm`.

## Build & Run

From an installed BAML toolchain that includes the WebAssembly backend:

```bash
baml build --wasm --project-dir examples/wasm-reflect-demo -f eval_baml -o examples/wasm-reflect-demo/dist/playground
node examples/wasm-reflect-demo/serve.mjs
```

From a source checkout of this repository:

```bash
# 1. Build prebuilt wasm32 runtime archives + sidecar compiler.wasm
python3 scripts/baml-native-toolchain build-libs --out /tmp/baml-wasm-libs --target wasm32-unknown-unknown

# 2. Build baml-cli
(cd baml_language && cargo build -p baml_cli --bin baml-cli)

# 3. Build the demo host runner to dist/playground.{mjs,wasm,compiler.wasm,d.mts}
./baml_language/target/debug/baml-cli build --wasm \
  --project-dir examples/wasm-reflect-demo \
  -f eval_baml \
  -o examples/wasm-reflect-demo/dist/playground

# 4. Serve locally (browsers require HTTP for ESM + WebAssembly.instantiateStreaming)
node examples/wasm-reflect-demo/serve.mjs
```

Then open <http://127.0.0.1:4173/>.

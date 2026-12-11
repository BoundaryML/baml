// Runs functions of MIR-lowered program modules (from `baml_wasm::compile`)
// against the mock runtime.
//
// Usage: node run_mir.mjs <manifest.json>
//
// The manifest is { layout, worker_offsets, cases: [{ wasm, descriptor_addr,
// site_table_word, site_base, table_size, calls: [{ export, args: [[type,
// value]] }] }] }. `export` is the exported function's name. Only the
// runtime imports below are mocked; calling any other import fails the call.
// Bigints are mocked as plain `i64` payloads. Prints { outcomes: [[outcome...]
// per case] }, where an outcome is { mode, results, exception, stats } or { error }.

import { readFileSync } from 'node:fs';
import { MockRuntime, STACK_LO } from './mock_runtime.mjs';

const manifest = JSON.parse(readFileSync(process.argv[2], 'utf8'));
const W = manifest.worker_offsets;
const ALLOC_LO = 3 << 20;
const ALLOC_HI = ALLOC_LO + (256 << 10);

function runtimeImports(rt, mod) {
  const env = rt.imports().env;
  const thrown = (h, p) => {
    const at = 1024 + W.thrown_value;
    rt.dv.setBigInt64(at, BigInt.asIntN(64, h), true);
    rt.dv.setBigInt64(at + 8, BigInt.asIntN(64, p), true);
    rt.excCode = BigInt.asIntN(64, p);
    rt.setStatus(rt.status() | 0x0001);
  };
  const setVal = (out, h, p) => {
    rt.dv.setBigInt64(out, BigInt.asIntN(64, h), true);
    rt.dv.setBigInt64(out + 8, BigInt.asIntN(64, p), true);
  };
  // Objects the runtime allocates come from a bump region below the
  // program's static data (the mock collector does not move them).
  let bump = ALLOC_LO;
  const mocks = {
    baml_rt_alloc: (_w, size) => {
      const at = bump;
      bump += (size + 15) & ~15;
      if (bump > ALLOC_HI) throw new Error('mock allocation region exhausted');
      new Uint8Array(rt.memory.buffer).fill(0, at, bump);
      return at;
    },
    baml_rt_throw: (_w, h, p) => thrown(h, p),
    baml_rt_trap: (_w, code, a0, _a1) => thrown(0n, BigInt(1000 + code) * 1000000n + BigInt.asIntN(64, a0)),
    baml_rt_bigint_from_i64: (_w, n, out) => setVal(out, 0n, n),
    baml_rt_bigint_binop: (_w, code, _h1, a, _h2, b, out) => {
      const f = [(x, y) => x + y, (x, y) => x - y, (x, y) => x * y, (x, y) => x / y, (x, y) => x % y];
      if (!f[code]) throw new Error(`mock bigint op ${code}`);
      setVal(out, 0n, BigInt.asIntN(64, f[code](a, b)));
    },
    baml_rt_bigint_cmp: (_h1, a, _h2, b) => (a < b ? -1n : a > b ? 1n : 0n),
    // Every type test matches (the programs run here are well typed).
    baml_rt_is_type: () => 1,
    baml_rt_safepoint_poll: () => 0,
    baml_rt_safepoint_or_overflow: () => {
      rt.walk(rt.topFp(), () => {});
      thrown(0n, -999n);
      return 0;
    },
    baml_rt_yield: () => rt.suspend({ kind: 'int', v: 0n }),
    // `sleep(d)`: suspends; the resume value is d * 3 + 1.
    baml_rt_sleep: (_out, _h, p, _shielded) => rt.suspend({ kind: 'int', v: p }),
  };
  const imports = { env: { ...env } };
  for (const imp of WebAssembly.Module.imports(mod)) {
    if (imp.kind !== 'function') continue;
    imports[imp.module] ??= {};
    imports[imp.module][imp.name] =
      mocks[imp.name] ??
      (() => {
        throw new Error(`unmocked runtime import ${imp.name}`);
      });
  }
  return imports;
}

function toArg([t, v]) {
  return t === 'i64' ? BigInt(v) : Number(v);
}

const outcomes = [];
for (const c of manifest.cases) {
  const results = [];
  let instance;
  let rt;
  try {
    rt = new MockRuntime(manifest.layout, { tableSize: c.table_size });
    const mod = new WebAssembly.Module(readFileSync(c.wasm));
    instance = new WebAssembly.Instance(mod, runtimeImports(rt, mod));
    const siteTable = rt.dv.getUint32(c.descriptor_addr + 4 * c.site_table_word, true);
    rt.register(siteTable, c.site_base);
  } catch (e) {
    outcomes.push(c.calls.map(() => ({ error: `instantiate: ${e.stack ?? e}` })));
    continue;
  }
  for (const call of c.calls) {
    try {
      const name = call.export;
      if (!instance.exports[name]) throw new Error(`no export ${name}`);
      const out = rt.run(instance.exports[name], call.args.map(toArg), STACK_LO);
      let r;
      if (out.exception !== null) r = [];
      else if (out.mode === 'direct') r = [String(out.direct)];
      else r = [String(out.resumeValue[1])];
      results.push({ mode: out.mode, results: r, exception: out.exception, stats: rt.stats });
    } catch (e) {
      results.push({ error: String(e.stack ?? e) });
    }
  }
  outcomes.push(results);
}
console.log(JSON.stringify({ outcomes }));

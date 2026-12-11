// Runs test cases against the mock runtime.
//
// Usage: node run_cases.mjs <manifest.json>
//
// The manifest is { layout, cases: [{ wasm, site_table_addr, site_base, table_size,
// gc_stress, calls: [{ export, args: [[type, value]], result, stack_limit? }] }] }
// where `result` is "none", "i32", "i64", "f64", or "value". Prints one JSON
// object { outcomes: [[call outcome...] per case] } to stdout. A call outcome
// is { results: [string], exception: string|null, trace: [string], mode,
// stats } or { error: string }.

import { readFileSync } from 'node:fs';
import { MockRuntime, STACK_LO } from './mock_runtime.mjs';

const manifest = JSON.parse(readFileSync(process.argv[2], 'utf8'));

function toArg([t, v]) {
  switch (t) {
    case 'i64':
      return BigInt(v);
    case 'i32':
    case 'f64':
      return Number(v);
    default:
      throw new Error(`unknown arg type ${t}`);
  }
}

function normalize(kind, out) {
  if (out.mode === 'direct') {
    const d = out.direct;
    if (kind === 'none') return [];
    if (kind === 'value') return d.map(String);
    return [String(d)];
  }
  const [h, p] = out.resumeValue;
  switch (kind) {
    case 'none':
      return [];
    case 'value':
      return [String(h), String(p)];
    case 'i64':
      return [String(p)];
    case 'i32':
      return [String(Number(BigInt.asIntN(32, p)))];
    case 'f64': {
      const b = new DataView(new ArrayBuffer(8));
      b.setBigInt64(0, p, true);
      return [String(b.getFloat64(0, true))];
    }
    default:
      throw new Error(`unknown result kind ${kind}`);
  }
}

const outcomes = [];
for (const c of manifest.cases) {
  const results = [];
  let instance;
  let rt;
  try {
    rt = new MockRuntime(manifest.layout, { gcStress: c.gc_stress, tableSize: c.table_size });
    const mod = new WebAssembly.Module(readFileSync(c.wasm));
    instance = new WebAssembly.Instance(mod, rt.imports());
    rt.register(c.site_table_addr, c.site_base);
  } catch (e) {
    outcomes.push(c.calls.map(() => ({ error: `instantiate: ${e.stack ?? e}` })));
    continue;
  }
  for (const call of c.calls) {
    try {
      const fn = instance.exports[call.export];
      if (!fn) throw new Error(`no export ${call.export}`);
      const args = call.args.map(toArg);
      const out = rt.run(call.raw ? (_fp, ...a) => fn(...a) : fn, args, call.stack_limit ?? STACK_LO);
      results.push({
        mode: out.mode,
        results: out.exception === null ? normalize(call.result, out) : [],
        exception: out.exception,
        trace: rt.trace,
        stats: { ...rt.stats },
      });
    } catch (e) {
      results.push({ error: String(e.stack ?? e), trace: rt.trace });
    }
  }
  outcomes.push(results);
}
process.stdout.write(JSON.stringify({ outcomes }));

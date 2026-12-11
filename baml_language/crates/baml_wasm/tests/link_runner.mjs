// Runs linker test cases: a merged module on its own, or a runtime module and
// a program module instantiated separately (the program imports the
// runtime's exports), which is the reference behaviour for a merged module.
//
// Usage: node link_runner.mjs <manifest.json>
//
// The manifest is { cases: [case] } where a case is
//   { merged: path } or { runtime: path, program: path }
// plus { steps: [step] }. A step is
//   { call: name, args: [arg] }   call an export (program exports first)
//   { global: name }              read an exported global
//   { read_u64: addr }            read a little-endian u64 from memory
//   { table_size: true }          the table's current length
//   { call_slot: name, args }     call the function whose table index is
//                                 the u32 at the address global `name` holds
// and an arg is ["i32" | "i64" | "f64", "<decimal>"] or ["global", name].
//
// Host imports (module `baml_host`): now_ns() returns 123456789, write(fd,
// ptr, len) appends the text to the case's output, random_fill(ptr, len)
// fills with 7. Only the imports the module declares are supplied.
//
// Prints { outcomes: [{ results: [string], host: [string], imports: [string] }
// or { error: string }] }; a step that traps yields "trap: <message>" and
// the case continues.

import { readFileSync } from 'node:fs';

const manifest = JSON.parse(readFileSync(process.argv[2], 'utf8'));

function hostImports(mod, log, getMemory) {
  const host = {
    now_ns: () => 123456789n,
    write: (fd, ptr, len) => {
      const bytes = new Uint8Array(getMemory().buffer, ptr, len);
      log.push(`${fd}:${new TextDecoder().decode(bytes)}`);
    },
    random_fill: (ptr, len) => {
      new Uint8Array(getMemory().buffer, ptr, len).fill(7);
    },
  };
  const imports = {};
  const names = [];
  for (const imp of WebAssembly.Module.imports(mod)) {
    names.push(`${imp.module}.${imp.name}`);
    if (imp.module !== 'baml_host' || !(imp.name in host)) {
      throw new Error(`unexpected import ${imp.module}.${imp.name}`);
    }
    (imports[imp.module] ??= {})[imp.name] = host[imp.name];
  }
  return { imports, names };
}

function instantiate(c, log) {
  let memory = null;
  const getMemory = () => memory;
  if (c.merged) {
    const mod = new WebAssembly.Module(readFileSync(c.merged));
    const { imports, names } = hostImports(mod, log, getMemory);
    const inst = new WebAssembly.Instance(mod, imports);
    memory = inst.exports.memory;
    return { lookup: [inst.exports], memory, table: inst.exports.__indirect_function_table, names };
  }
  const rmod = new WebAssembly.Module(readFileSync(c.runtime));
  const { imports, names } = hostImports(rmod, log, getMemory);
  const rt = new WebAssembly.Instance(rmod, imports);
  memory = rt.exports.memory;
  const table = rt.exports.__indirect_function_table;
  const pmod = new WebAssembly.Module(readFileSync(c.program));
  const pimports = {};
  for (const imp of WebAssembly.Module.imports(pmod)) {
    const v = rt.exports[imp.name];
    if (v === undefined) throw new Error(`runtime does not export ${imp.name}`);
    (pimports[imp.module] ??= {})[imp.name] = v;
  }
  // The JS API does not report import minimums; the manifest does.
  // Grow the runtime's memory and table to what the program declares.
  const pages = c.memory_pages - memory.buffer.byteLength / 65536;
  if (pages > 0) memory.grow(pages);
  if (c.table_size > table.length) table.grow(c.table_size - table.length);
  const prog = new WebAssembly.Instance(pmod, pimports);
  return { lookup: [prog.exports, rt.exports], memory, table, names };
}

function arg(a, env) {
  const [t, v] = a;
  switch (t) {
    case 'i64':
      return BigInt(v);
    case 'i32':
    case 'f64':
      return Number(v);
    case 'global':
      return env.global(v);
    default:
      throw new Error(`unknown arg type ${t}`);
  }
}

function show(v) {
  if (v === undefined) return 'none';
  if (v instanceof WebAssembly.Global) return String(v.value);
  return String(v);
}

const outcomes = [];
for (const c of manifest.cases) {
  const log = [];
  let env;
  try {
    env = instantiate(c, log);
  } catch (e) {
    outcomes.push({ error: `instantiate: ${e.stack ?? e}` });
    continue;
  }
  const find = (name) => {
    for (const ex of env.lookup) if (name in ex) return ex[name];
    throw new Error(`no export ${name}`);
  };
  env.global = (name) => find(name).value;
  const results = [];
  for (const s of c.steps) {
    try {
      if (s.call !== undefined) {
        const f = find(s.call);
        results.push(show(f(...s.args.map((a) => arg(a, env)))));
      } else if (s.global !== undefined) {
        results.push(show(find(s.global)));
      } else if (s.read_u64 !== undefined) {
        results.push(String(new DataView(env.memory.buffer).getBigUint64(s.read_u64, true)));
      } else if (s.call_slot !== undefined) {
        const addr = env.global(s.call_slot);
        const slot = new DataView(env.memory.buffer).getUint32(addr, true);
        const f = env.table.get(slot);
        if (f === null) throw new WebAssembly.RuntimeError(`table slot ${slot} is empty`);
        results.push(show(f(...s.args.map((a) => arg(a, env)))));
      } else if (s.table_size) {
        results.push(String(env.table.length));
      } else {
        throw new Error(`unknown step ${JSON.stringify(s)}`);
      }
    } catch (e) {
      results.push(e instanceof WebAssembly.RuntimeError ? `trap: ${e.message}` : `error: ${e}`);
    }
  }
  outcomes.push({ results, host: log, imports: env.names });
}
process.stdout.write(JSON.stringify({ outcomes }));

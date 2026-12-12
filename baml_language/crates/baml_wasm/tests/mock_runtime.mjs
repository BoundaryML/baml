// Mock runtime for baml_wasm tests.
//
// It provides the memory, table, and worker a program module imports, plus a
// set of runtime imports that exercise the frame and suspension protocol:
//
// - a moving collector (semispace copy, every live object moves, the old
//   space is poisoned) that finds roots by walking the task stack through the
//   site table,
// - suspending imports and a driver that resumes suspended tasks frame by
//   frame through resume thunks, as WASM_BACKEND.md "Suspension" describes,
// - exception-raising and catching imports.
//
// Usage: node run_cases.mjs <manifest.json>; see run_cases.mjs.

// Memory layout (bytes).
export const WORKER = 1024;
export const STACK_LO = 65536;
export const STACK_HI = STACK_LO + 256 * 1024;
const HEAP_SIZE = 1 << 20;
const HEAP_A = 1 << 20;
const HEAP_B = 2 << 20;
const PAGES = 64;

// Heap objects ("boxes") are 16 bytes: tag u32, aux u32, value i64.
const TAG_LIVE = 0x0b1ec7ed;
const TAG_FORWARD = 0x0f0f0f0f;
const POISON = 0xde;
const STACK_POISON = 0xdd;

// Value headers used by the tests: 0 = inline int in the payload,
// 1 = payload is a pointer to a box.
const HDR_INT = 0n;
const HDR_BOX = 1n;

export const SUSPEND_MASK = 0xff00;

// Decodes a site table in the runtime's format (WASM_BACKEND.md "Sites"):
// [version, length, N, N x (frame size, thunk, slot list index), slot lists].
function decodeSiteTable(mem, addr, base) {
  const dv = new DataView(mem.buffer);
  const word = (i) => dv.getUint32(addr + i * 4, true);
  if (word(0) !== 1) throw new Error(`bad site table version ${word(0)}`);
  const len = word(1);
  const n = word(2);
  if (3 + 3 * n > len) throw new Error('site table entries out of bounds');
  const sites = new Map();
  for (let i = 0; i < n; i++) {
    const at = 3 + 3 * i;
    const frameSize = word(at);
    const thunk = word(at + 1);
    const list = word(at + 2);
    if (list < 3 + 3 * n || list >= len) throw new Error(`site ${i}: bad slot list ${list}`);
    const c = word(list);
    if (list + 1 + c > len) throw new Error(`site ${i}: slot list out of bounds`);
    const refs = [];
    for (let j = 0; j < c; j++) {
      const w = word(list + 1 + j);
      refs.push({ offset: w & ~1, value: (w & 1) === 1 });
    }
    sites.set(base + i, { frameSize, thunk, refs });
  }
  return sites;
}

export class MockRuntime {
  constructor(layout, opts = {}) {
    this.layout = layout;
    this.gcStress = !!opts.gcStress;
    this.memory = new WebAssembly.Memory({ initial: PAGES });
    this.table = new WebAssembly.Table({ element: 'anyfunc', initial: opts.tableSize ?? 16 });
    this.worker = new WebAssembly.Global({ value: 'i32', mutable: false }, WORKER);
    this.sites = new Map();
    this.from = HEAP_A;
    this.to = HEAP_B;
    this.bump = this.from;
    this.trace = [];
    this.stats = { gcs: 0, moved: 0, suspends: 0, resumes: 0, maxDepth: 0 };
    this.excCode = 0n;
    this.pending = null;
    this.taskSp = 0;
    new Uint8Array(this.memory.buffer).fill(POISON, HEAP_A, HEAP_B + HEAP_SIZE);
  }

  get dv() {
    return new DataView(this.memory.buffer);
  }

  register(siteTableAddr, siteBase) {
    for (const [id, e] of decodeSiteTable(this.memory, siteTableAddr, siteBase)) {
      if (this.sites.has(id)) throw new Error(`site id ${id} registered twice`);
      this.sites.set(id, e);
    }
  }

  // Worker fields.
  status() {
    return this.dv.getUint16(WORKER + this.layout.status, true);
  }
  setStatus(v) {
    this.dv.setUint16(WORKER + this.layout.status, v, true);
  }
  topFp() {
    return this.dv.getUint32(WORKER + this.layout.top_fp, true);
  }
  setResumeValue(h, p) {
    this.dv.setBigUint64(WORKER + this.layout.resume_value, BigInt.asUintN(64, h), true);
    this.dv.setBigUint64(WORKER + this.layout.resume_value + 8, BigInt.asUintN(64, p), true);
  }
  resumeValue() {
    return [
      this.dv.getBigInt64(WORKER + this.layout.resume_value, true),
      this.dv.getBigInt64(WORKER + this.layout.resume_value + 8, true),
    ];
  }

  reset(stackLimit) {
    new Uint8Array(this.memory.buffer).fill(0, WORKER, WORKER + 256);
    new Uint8Array(this.memory.buffer).fill(STACK_POISON, STACK_LO, STACK_HI);
    this.dv.setUint32(WORKER + this.layout.stack_limit, stackLimit, true);
    this.dv.setUint32(WORKER + this.layout.top_fp, STACK_HI, true);
    this.trace = [];
    this.excCode = 0n;
    this.pending = null;
    this.stats = { gcs: 0, moved: 0, suspends: 0, resumes: 0, maxDepth: 0 };
  }

  // ---- heap ----

  checkBox(ptr, what) {
    const tag = this.dv.getUint32(ptr, true);
    if (ptr < HEAP_A || ptr >= HEAP_B + HEAP_SIZE || tag !== TAG_LIVE) {
      throw new Error(`${what}: ${ptr} is not a live object (tag ${tag.toString(16)})`);
    }
    if (ptr < this.from || ptr >= this.from + HEAP_SIZE) {
      throw new Error(`${what}: ${ptr} is in the old space`);
    }
  }

  alloc(value) {
    if (this.gcStress || this.bump + 16 > this.from + HEAP_SIZE) this.collect(this.topFp());
    if (this.bump + 16 > this.from + HEAP_SIZE) throw new Error('mock heap exhausted');
    const p = this.bump;
    this.bump += 16;
    this.dv.setUint32(p, TAG_LIVE, true);
    this.dv.setUint32(p + 4, 0, true);
    this.dv.setBigInt64(p + 8, value, true);
    return p;
  }

  // Walks frames from `fp` to the stack base; calls visit(fp, site).
  walk(fp, visit) {
    let depth = 0;
    while (fp !== STACK_HI) {
      if (fp > STACK_HI || fp < STACK_LO || fp % 16 !== 0) {
        throw new Error(`stack walk: bad frame pointer ${fp}`);
      }
      const id = this.dv.getUint32(fp, true);
      const site = this.sites.get(id);
      if (!site) throw new Error(`stack walk: unknown site id ${id} at frame ${fp}`);
      visit(fp, site);
      fp += site.frameSize;
      depth++;
    }
    return depth;
  }

  forward(ptr) {
    const tag = this.dv.getUint32(ptr, true);
    const inOld = ptr >= this.gcOld && ptr < this.gcOld + HEAP_SIZE;
    if (!inOld) throw new Error(`collector: slot holds ${ptr}, which is not in the space being collected`);
    if (tag === TAG_FORWARD) return this.dv.getUint32(ptr + 4, true);
    if (tag !== TAG_LIVE) throw new Error(`collector: slot holds ${ptr}, which is not an object (tag ${tag.toString(16)})`);
    const n = this.bump;
    this.bump += 16;
    new Uint8Array(this.memory.buffer).copyWithin(n, ptr, ptr + 16);
    this.dv.setUint32(ptr, TAG_FORWARD, true);
    this.dv.setUint32(ptr + 4, n, true);
    this.stats.moved++;
    return n;
  }

  // Semispace collection: every reachable object moves.
  collect(topFp) {
    this.stats.gcs++;
    const oldFrom = this.from;
    this.gcOld = oldFrom;
    [this.from, this.to] = [this.to, this.from];
    this.bump = this.from;
    this.walk(topFp, (fp, site) => {
      for (const r of site.refs) {
        const a = fp + r.offset;
        if (r.value) {
          const h = this.dv.getBigInt64(a, true);
          if (h === HDR_BOX) {
            const p = Number(this.dv.getBigUint64(a + 8, true));
            this.dv.setBigUint64(a + 8, BigInt(this.forward(p)), true);
          }
        } else {
          const p = this.dv.getUint32(a, true);
          if (p !== 0) this.dv.setUint32(a, this.forward(p), true);
        }
      }
    });
    new Uint8Array(this.memory.buffer).fill(POISON, oldFrom, oldFrom + HEAP_SIZE);
  }

  // ---- suspension ----

  suspend(op) {
    if (this.status() & SUSPEND_MASK) throw new Error('suspend while suspending');
    this.taskSp = this.topFp();
    this.pending = op;
    this.stats.suspends++;
    const depth = (STACK_HI - this.taskSp);
    if (depth > this.stats.maxDepth) this.stats.maxDepth = depth;
    // The stack is consistent at a suspension: check it, and collect in
    // stress mode.
    this.walk(this.taskSp, () => {});
    if (this.gcStress) this.collect(this.taskSp);
    this.setStatus(this.status() | 0x0100);
  }

  // Completes the pending operation: stores the resume value or raises.
  deliver() {
    const op = this.pending;
    this.pending = null;
    switch (op.kind) {
      case 'int':
        this.setResumeValue(HDR_INT, op.v * 3n + 1n);
        break;
      case 'val': {
        const r = op.v * 3n + 1n;
        if (r % 2n !== 0n) {
          // Allocating here collects (in stress mode) with the task stack
          // quiescent at taskSp.
          const savedTop = this.topFp();
          this.dv.setUint32(WORKER + this.layout.top_fp, this.taskSp, true);
          const p = this.alloc(r);
          this.dv.setUint32(WORKER + this.layout.top_fp, savedTop, true);
          this.setResumeValue(HDR_BOX, BigInt(p));
        } else {
          this.setResumeValue(HDR_INT, r);
        }
        break;
      }
      case 'throw':
        this.excCode = op.v;
        this.setResumeValue(0n, 0n);
        this.setStatus(this.status() | 0x0001);
        break;
      default:
        throw new Error(`unknown op ${op.kind}`);
    }
  }

  imports() {
    const rt = this;
    return {
      env: {
        memory: this.memory,
        __indirect_function_table: this.table,
        BAML_WASM_WORKER: this.worker,
      },
      mock: {
        alloc: (v) => rt.alloc(v),
        get: (p) => {
          rt.checkBox(p, 'get');
          return rt.dv.getBigInt64(p + 8, true);
        },
        // The int a test Value holds: inline (header 0) or boxed (header 1).
        unbox: (h, p) => {
          if (h === HDR_INT) return p;
          if (h !== HDR_BOX) throw new Error(`unbox: bad header ${h}`);
          const ptr = Number(BigInt.asUintN(32, p));
          rt.checkBox(ptr, 'unbox');
          return rt.dv.getBigInt64(ptr + 8, true);
        },
        throw_if: (v) => {
          if (BigInt.asUintN(64, v) % 5n === 0n) {
            rt.excCode = v;
            rt.setStatus(rt.status() | 0x0001);
          }
        },
        gc: () => rt.collect(rt.topFp()),
        trace: (v) => {
          rt.trace.push(String(v));
        },
        suspend_int: (v) => {
          rt.suspend({ kind: 'int', v });
          return 0xbadn;
        },
        suspend_val: (v) => {
          rt.suspend({ kind: 'val', v });
          return [0xbadn, 0xbadn];
        },
        maybe_suspend: (v) => {
          if (BigInt.asUintN(64, v) % 3n === 0n) return v * 3n + 1n;
          rt.suspend({ kind: 'int', v });
          return 0xbadn;
        },
        // Writes the 16-byte result to `out` when it completes at once
        // (v % 3 == 0), else suspends; on resume the result arrives in
        // worker.resume_value.
        suspend_out: (v, out) => {
          if (BigInt.asUintN(64, v) % 3n === 0n) {
            rt.dv.setBigInt64(out, 0n, true);
            rt.dv.setBigInt64(out + 8, BigInt.asIntN(64, v * 3n + 1n), true);
            return;
          }
          rt.suspend({ kind: 'int', v });
        },
        // Always suspend; the resume value's payload is v * 3 + 1, read by
        // the landing as f64 bits or as its low 32 bits.
        suspend_f64: (v) => {
          rt.suspend({ kind: 'int', v });
          return 0;
        },
        suspend_i32: (v) => {
          rt.suspend({ kind: 'int', v });
          return 0;
        },
        suspend_throw: (v) => {
          rt.suspend({ kind: 'throw', v });
          return 0xbadn;
        },
        throw_: (v) => {
          rt.excCode = v;
          rt.setStatus(rt.status() | 0x0001);
        },
        catch_: () => {
          if ((rt.status() & 0x00ff) === 0) throw new Error('catch_ without a pending exception');
          rt.setStatus(rt.status() & 0xff00);
          return rt.excCode;
        },
        stack_overflow: () => {
          // top_fp is the caller's frame; it must walk.
          rt.walk(rt.topFp(), () => {});
          rt.excCode = -999n;
          rt.setStatus(rt.status() | 0x0001);
        },
      },
    };
  }

  // Calls an exported BAML function as a root task and drives it to
  // completion. Returns { mode, direct, resumeValue, exception }.
  run(fn, args, stackLimit) {
    this.reset(stackLimit);
    const direct = fn(STACK_HI, ...args);
    if (!(this.status() & SUSPEND_MASK)) {
      return { mode: 'direct', direct, exception: this.exception() };
    }
    for (;;) {
      // The task is suspended with its top frame at taskSp.
      this.setStatus(this.status() & ~SUSPEND_MASK & 0xffff);
      let sp = this.taskSp;
      this.deliver();
      for (;;) {
        const id = this.dv.getUint32(sp, true);
        const site = this.sites.get(id);
        if (!site) throw new Error(`resume: unknown site id ${id} at ${sp}`);
        if (site.thunk === 0) throw new Error(`resume: site ${id} cannot suspend`);
        // Frames below sp are dead now.
        const lo = Math.max(STACK_LO, sp - 8192);
        new Uint8Array(this.memory.buffer).fill(STACK_POISON, lo, sp);
        this.dv.setUint32(WORKER + this.layout.top_fp, sp, true);
        this.stats.resumes++;
        this.table.get(site.thunk)(sp);
        if (this.status() & SUSPEND_MASK) break;
        // The frame completed; its thunk stored the boxed result.
        sp += site.frameSize;
        if (sp === STACK_HI) {
          return { mode: 'resumed', resumeValue: this.resumeValue(), exception: this.exception() };
        }
        if (sp > STACK_HI) throw new Error(`resume: popped past the stack base (${sp})`);
      }
    }
  }

  exception() {
    return (this.status() & 0x00ff) !== 0 ? String(this.excCode) : null;
  }
}

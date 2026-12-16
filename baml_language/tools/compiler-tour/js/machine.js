// Two animated widgets about the machine itself:
//   cpu       a small arm64 simulator: program counter, stack pointer, frame pointer, link register
//   memsides  the memory of a native build and of a wasm instance, side by side, through one story
import { esc } from "./h.js";

const hex = (n) => "0x" + n.toString(16);

// ---------------------------------------------------------------- cpu
// A program is a list of labels ("name:") and instructions [text, op, why].
// `op(m, L)` mutates the machine; `m.pc` already points at the following instruction when it runs.
const BASE = 0x1000;
const STACK_TOP = 0x8000;
const RUNTIME = 0x0ff0; // pretend return address into the runtime

const wr = (m, addr, v, tag) => (m.mem[addr] = { v, tag });
const stpPre = (size) => (m, L, fn) => {
  const old = m.r.sp;
  m.r.sp -= size;
  wr(m, m.r.sp, m.r.x29, `saved x29: caller's frame pointer`);
  wr(m, m.r.sp + 8, m.r.x30, `saved x30: return to ${L.sym(m.r.x30)}`);
  m.frames.push({ fn, lo: m.r.sp, hi: old });
};
const ldpPost = (size) => (m) => {
  m.r.x29 = m.mem[m.r.sp].v;
  m.r.x30 = m.mem[m.r.sp + 8].v;
  m.r.sp += size;
  m.frames.pop();
};
const ret = (m) => (m.pc = m.r.x30);
const bl = (name) => (m, L) => {
  m.r.x30 = m.pc;
  m.pc = L.at[name];
};

const PRELUDE_WHY = (size) =>
  `<b>Open a frame.</b> One instruction does three things: it moves <code>sp</code> down by ${size} bytes, then stores two registers into the space it just made. <code>x29</code> (the caller's frame pointer) goes at <code>[sp]</code> and <code>x30</code> (the return address) at <code>[sp+8]</code>. They must be saved because this function is about to overwrite both.`;
const FP_WHY = `<b>Point the frame pointer at the new frame.</b> <code>x29</code> now holds the address of the pair just saved. The value stored there is the <em>previous</em> <code>x29</code>, which points at the caller's pair, and so on. That chain of saved frame pointers is how a debugger, a profiler, or BAML's collector walks the stack from the newest frame to the oldest.`;
const EPI_WHY = (size) =>
  `<b>Close the frame.</b> The reverse of the first instruction: load <code>x29</code> and <code>x30</code> back from <code>[sp]</code> and <code>[sp+8]</code>, then move <code>sp</code> up by ${size}. The bytes are not erased. They are simply below <code>sp</code> now, so the next call will overwrite them.`;
const RET_WHY = `<b>Return.</b> <code>ret</code> copies <code>x30</code> into <code>pc</code>. That is all a return is: a jump to an address that was saved earlier. Nothing checks that the address is sensible, which is why overwriting a saved return address is the classic way to hijack a native program.`;

const PROGRAMS = {
  call: {
    tab: "A call and a return",
    regs: ["pc", "sp", "x29", "x30", "x0", "x1"],
    cells: 7,
    intro: `<b>Before the first instruction.</b> The runtime has just called <code>main</code>. <code>pc</code> holds the address of the instruction about to run. <code>sp</code> is at the top of this task's stack, with nothing of ours on it yet. <code>x30</code> holds the address inside the runtime to return to. This program computes <code>inc(5) + 5 + 100</code> through two nested calls.`,
    done: (m) => `<b>Finished.</b> <code>pc</code> left our code and is back in the runtime, with the answer ${m.r.x0} in <code>x0</code>. <code>sp</code> and <code>x29</code> are exactly where they started. Look at the stack: the old saved values are still in memory below <code>sp</code>. Nobody clears them.`,
    src: [
      "main:",
      ["stp x29, x30, [sp, #-16]!", stpPre(16), PRELUDE_WHY(16)],
      ["mov x29, sp", (m) => (m.r.x29 = m.r.sp), FP_WHY],
      ["mov x0, #5", (m) => (m.r.x0 = 5), `<b>Place the argument.</b> The calling convention says the first argument travels in <code>x0</code>. Nothing is pushed on the stack for it.`],
      ["bl  double_inc", bl("double_inc"), `<b>Call.</b> <code>bl</code> (branch with link) does two things at once. It writes the address of the instruction <em>after</em> itself into <code>x30</code>, and it writes the address of <code>double_inc</code> into <code>pc</code>. Watch both registers change. The stack is not touched: the return address is in a register.`],
      ["add x0, x0, #100", (m) => (m.r.x0 += 100), `<b>Back in <code>main</code>.</b> The result arrived in <code>x0</code>. Add 100 to it.`],
      ["ldp x29, x30, [sp], #16", ldpPost(16), EPI_WHY(16)],
      ["ret", ret, RET_WHY],
      "double_inc:",
      ["stp x29, x30, [sp, #-32]!", stpPre(32), PRELUDE_WHY(32) + ` This function asks for 32 bytes because it also needs room for one local.`],
      ["mov x29, sp", (m) => (m.r.x29 = m.r.sp), FP_WHY],
      ["str x0, [sp, #16]", (m) => wr(m, m.r.sp + 16, m.r.x0, "local n"), `<b>Save a value that must survive the next call.</b> <code>x0</code> holds <code>n</code>, but the callee will overwrite <code>x0</code> with its result. So <code>n</code> is written to a slot in this frame. This is a "spill": a value moved from a register to the stack.`],
      ["bl  inc", bl("inc"), `<b>Call again.</b> <code>x30</code> is overwritten with a new return address. The old one is not lost, because the first instruction of this function saved it on the stack. This is why every function that makes a call has to save <code>x30</code>.`],
      ["ldr x1, [sp, #16]", (m) => (m.r.x1 = m.mem[m.r.sp + 16].v), `<b>Reload the local.</b> Read <code>n</code> back from its slot into <code>x1</code>.`],
      ["add x0, x0, x1", (m) => (m.r.x0 += m.r.x1), `<b>Compute.</b> <code>x0</code> = result of <code>inc</code> + <code>n</code>. The result of this function is now in <code>x0</code>, where the caller expects it.`],
      ["ldp x29, x30, [sp], #32", ldpPost(32), EPI_WHY(32)],
      ["ret", ret, RET_WHY],
      "inc:",
      ["add x0, x0, #1", (m) => (m.r.x0 += 1), `<b>A leaf function.</b> <code>inc</code> calls nothing, so <code>x30</code> stays valid and it needs no frame at all. <code>sp</code> and <code>x29</code> did not move when we entered it. Most small functions look like this, and it is why BAML can skip the stack check for tiny leaf functions.`],
      ["ret", ret, RET_WHY],
    ],
  },
  fnptr: fnptrProgram(8, "square"),
  fnptr0: fnptrProgram(0, "triple"),
};

function fnptrProgram(offset, target) {
  return {
    tab: `A function pointer (table entry ${offset / 8})`,
    regs: ["pc", "sp", "x29", "x30", "x0", "x1", "x8", "x9"],
    cells: 5,
    table: ["triple", "square"],
    intro: `<b>Before the first instruction.</b> The table on the right is ordinary data in memory: two 8-byte numbers. Each number is the address of the first instruction of a function. That is all a function pointer is. This program loads entry ${offset / 8} and calls whatever it finds there. Compare with the other table-entry tab: the code of <code>apply</code> is byte-for-byte identical, and it ends up somewhere else.`,
    done: (m) => `<b>Finished</b> with ${m.r.x0} in <code>x0</code>. <code>apply</code> never knew which function it was calling. BAML uses exactly this for closures, for method calls on values whose type is not known until run time, and for the export table that the runtime uses to find your functions.`,
    src: [
      "main:",
      ["stp x29, x30, [sp, #-16]!", stpPre(16), PRELUDE_WHY(16)],
      ["mov x29, sp", (m) => (m.r.x29 = m.r.sp), FP_WHY],
      ["mov x9, #0x2000", (m) => (m.r.x9 = 0x2000), `<b>Address of the table.</b> <code>x9</code> now holds <code>0x2000</code>, where the table starts.`],
      [`ldr x8, [x9, #${offset}]`, (m) => (m.r.x8 = m.mem[0x2000 + offset].v), `<b>Load a function pointer.</b> Read 8 bytes from address <code>x9 + ${offset}</code> into <code>x8</code>. The value is the address of <code>${target}</code>. To the CPU this is a number like any other. It could be added to, compared, stored in an object, or passed as an argument.`],
      ["mov x0, #7", (m) => (m.r.x0 = 7), `<b>Place the argument</b> in <code>x0</code>.`],
      ["bl  apply", bl("apply"), `<b>A direct call.</b> The destination is written into the instruction itself. <code>x30</code> gets the return address, <code>pc</code> gets the address of <code>apply</code>.`],
      ["ldp x29, x30, [sp], #16", ldpPost(16), EPI_WHY(16)],
      ["ret", ret, RET_WHY],
      "apply:",
      ["stp x29, x30, [sp, #-16]!", stpPre(16), PRELUDE_WHY(16)],
      ["mov x29, sp", (m) => (m.r.x29 = m.r.sp), FP_WHY],
      ["blr x8", (m) => { m.r.x30 = m.pc; m.pc = m.r.x8; }, `<b>An indirect call.</b> <code>blr</code> (branch with link to register) is <code>bl</code> with one difference: the destination comes from a register instead of from the instruction. <code>pc</code> becomes whatever <code>x8</code> holds. If <code>x8</code> held garbage, the CPU would jump there just the same.`],
      ["add x0, x0, #1", (m) => (m.r.x0 += 1), `<b>Back in <code>apply</code>.</b> Add 1 to the result.`],
      ["ldp x29, x30, [sp], #16", ldpPost(16), EPI_WHY(16)],
      ["ret", ret, RET_WHY],
      "triple:",
      ["add x1, x0, x0", (m) => (m.r.x1 = m.r.x0 + m.r.x0), `<b>In <code>triple</code>.</b> <code>x1</code> = 2 × the argument.`],
      ["add x0, x1, x0", (m) => (m.r.x0 = m.r.x1 + m.r.x0), `<code>x0</code> = 3 × the argument.`],
      ["ret", ret, RET_WHY],
      "square:",
      ["mul x0, x0, x0", (m) => (m.r.x0 = m.r.x0 * m.r.x0), `<b>In <code>square</code>.</b> <code>x0</code> = the argument times itself.`],
      ["ret", ret, RET_WHY],
    ],
  };
}

// Assign addresses, run to completion, and record the machine after every instruction.
function assemble(prog) {
  const rows = [];
  const at = {};
  const byAddr = {};
  let addr = BASE;
  let fn = "";
  for (const item of prog.src) {
    if (typeof item === "string") {
      fn = item.slice(0, -1);
      at[fn] = addr;
      rows.push({ label: fn });
    } else {
      const ins = { addr, text: item[0], op: item[1], why: item[2], fn };
      byAddr[addr] = ins;
      rows.push(ins);
      addr += 4;
    }
  }
  const sym = (a) => {
    if (a === RUNTIME) return "the runtime";
    const ins = byAddr[a];
    if (!ins) return hex(a);
    const off = a - at[ins.fn];
    return off ? `${ins.fn}+${off}` : ins.fn;
  };
  const L = { at, sym };
  const m = { pc: at.main, r: { sp: STACK_TOP, x29: 0, x30: RUNTIME, x0: 0, x1: 0, x8: 0, x9: 0 }, mem: {}, frames: [] };
  (prog.table || []).forEach((name, i) => wr(m, 0x2000 + i * 8, at[name], `address of ${name}`));
  const snap = (why, ran) => ({ pc: m.pc, r: { ...m.r }, mem: JSON.parse(JSON.stringify(m.mem)), frames: m.frames.map((f) => ({ ...f })), why, ran });
  const trace = [snap(prog.intro, null)];
  for (let guard = 0; guard < 200 && byAddr[m.pc]; guard++) {
    const ins = byAddr[m.pc];
    m.pc += 4;
    ins.op(m, L, ins.fn);
    trace.push(snap(ins.why, ins.addr));
  }
  trace[trace.length - 1].why += " " + prog.done(m);
  return { rows, trace, sym };
}

const ROLE = {
  pc: "program counter: address of the next instruction",
  sp: "stack pointer: lowest stack address in use",
  x29: "frame pointer: where the current frame's saved pair is",
  x30: "link register: where ret will jump",
  x0: "first argument, then the return value",
  x1: "second argument, or scratch",
  x8: "scratch (holds a function address here)",
  x9: "scratch (holds the table address here)",
};

export function registerMachine(WIDGETS, { shell, stepper }) {
  WIDGETS.cpu = (el) => {
    const keys = Object.keys(PROGRAMS);
    const { body, note, head } = shell(el, "A CPU, one instruction at a time", `<div class="tabs">${keys.map((k, i) => `<button data-p="${k}" class="${i ? "" : "on"}">${esc(PROGRAMS[k].tab)}</button>`).join("")}</div>`);
    let prog, asm, cellAddrs;
    const load = (key) => {
      prog = PROGRAMS[key];
      asm = assemble(prog);
      cellAddrs = Array.from({ length: prog.cells }, (_, i) => STACK_TOP - i * 8);
      body.innerHTML = `<div class="cpu">
        <div class="cpu-col code"><h6>Code · read-only memory</h6><div class="cpu-code"><span class="cpu-mark pc">pc</span>${asm.rows
          .map((r) => (r.label ? `<div class="crow lab">${esc(r.label)}:</div>` : `<div class="crow" data-a="${r.addr}"><span class="ad">${hex(r.addr)}</span><code>${esc(r.text)}</code></div>`))
          .join("")}</div></div>
        <div class="cpu-col"><h6>Registers · inside the CPU</h6><div class="cpu-regs">${prog.regs
          .map((r) => `<div class="rrow" data-r="${r}"><b>${r}</b><code></code><small>${ROLE[r]}</small></div>`)
          .join("")}</div>
        </div>
        <div class="cpu-col"><h6>Stack · memory, high addresses at the top</h6><div class="cpu-stack"><span class="cpu-mark sp">sp</span><span class="cpu-mark fp">x29</span>${cellAddrs
          .map((a, i) => `<div class="srow" data-a="${a}"><span class="ad">${hex(a)}</span><code></code><small>${i ? "" : "the runtime's frames start here and go up"}</small></div>`)
          .join("")}</div>
          ${prog.table ? `<h6 style="margin-top:14px">Data · a table of function addresses at 0x2000</h6><div class="cpu-table">${prog.table.map((n, i) => `<div class="trow" data-a="${0x2000 + i * 8}"><span class="ad">${hex(0x2000 + i * 8)}</span><code>${hex(asm.trace[0].mem[0x2000 + i * 8].v)}</code><small>entry ${i}: address of ${n}</small></div>`).join("")}</div>` : ""}
        </div>
      </div>`;
    };
    const rowIndex = (addr) => asm.rows.findIndex((r) => r.addr === addr);
    const show = (i) => {
      const s = asm.trace[i];
      const prev = asm.trace[Math.max(0, i - 1)];
      const fmt = (v) => hex(v);
      // code column
      const pcRow = rowIndex(s.pc);
      const mark = body.querySelector(".cpu-mark.pc");
      mark.style.transform = `translateY(${(pcRow < 0 ? asm.rows.length : pcRow) * 24}px)`;
      mark.classList.toggle("gone", pcRow < 0);
      body.querySelectorAll(".crow[data-a]").forEach((n) => n.classList.toggle("ran", +n.dataset.a === s.ran));
      // registers
      body.querySelectorAll(".rrow").forEach((n) => {
        const r = n.dataset.r;
        const v = r === "pc" ? s.pc : s.r[r];
        const pv = r === "pc" ? prev.pc : prev.r[r];
        const isAddr = r === "pc" || r === "x30" || (r === "x8" && v >= BASE && v < 0x2000);
        const small = r === "x0" || r === "x1";
        n.querySelector("code").textContent = small ? String(v) : fmt(v) + (isAddr && v ? `  ${asm.sym(v)}` : "");
        const chg = i > 0 && v !== pv;
        n.classList.remove("chg");
        if (chg) {
          void n.offsetWidth; // restart the flash
          n.classList.add("chg");
        }
      });
      // stack
      const idx = (a) => (STACK_TOP - a) / 8;
      body.querySelector(".cpu-mark.sp").style.transform = `translateY(${idx(s.r.sp) * 28}px)`;
      const fpm = body.querySelector(".cpu-mark.fp");
      fpm.classList.toggle("gone", !s.r.x29);
      if (s.r.x29) fpm.style.transform = `translateY(${idx(s.r.x29) * 28}px)`;
      body.querySelectorAll(".srow").forEach((n, k) => {
        if (!k) return;
        const a = +n.dataset.a;
        const cell = s.mem[a];
        const depth = s.frames.findIndex((f) => a >= f.lo && a < f.hi);
        n.className = "srow" + (a < s.r.sp ? " free" : depth >= 0 ? ` f${depth % 2}` : "");
        n.querySelector("code").textContent = cell ? fmt(cell.v) : "";
        n.querySelector("small").textContent = cell ? (a < s.r.sp ? "stale: " : depth >= 0 ? `${s.frames[depth].fn}: ` : "") + cell.tag : a < s.r.sp ? "free" : "";
        const pc = prev.mem[a];
        if (i > 0 && cell && (!pc || pc.v !== cell.v || pc.tag !== cell.tag)) {
          void n.offsetWidth;
          n.classList.add("chg");
        }
      });
      body.querySelectorAll(".trow").forEach((n) => n.classList.toggle("ran", s.r.x8 === s.mem[+n.dataset.a].v && prev.r.x8 !== s.r.x8));
      note.innerHTML = s.why;
    };
    load(keys[0]);
    const ctl = stepper(head, () => asm.trace.length, show, { interval: 2600 });
    head.querySelector(".tabs").onclick = (e) => {
      const k = e.target.dataset.p;
      if (!k) return;
      head.querySelectorAll(".tabs button").forEach((b) => b.classList.toggle("on", b === e.target));
      load(k);
      ctl.go(0);
    };
  };

  // ---------------------------------------------------------------- memsides
  WIDGETS.memsides = (el) => {
    const { body, note, head } = shell(el, "The same program in two kinds of memory");
    // [id, name, detail, extras]  extras: "bar" = fill meter, "chips" = items that come and go
    const NATIVE = [
      ["reg", "CPU registers", "pc, sp, x29, x30, and x21, which generated code keeps pointed at its runtime state · not memory at all", "chips"],
      ["text", "Code", "your compiled functions and the runtime · readable and executable, not writable"],
      ["ro", "Read-only data", "stack maps, export table, type metadata, string literals"],
      ["nur", "Nursery", "two halves, 16 MiB each to start, mapped from the OS · each worker bump-allocates in a 64 KiB buffer", "bar"],
      ["old", "Old space and large objects", "32 KiB blocks split into 128-byte lines · objects over 8 KiB are kept apart · a card table records old-to-young pointers", "bar"],
      ["stk", "Task stacks", "256 KiB usable per task, carved 256 at a time from one mapping · 8 MiB for the main task", "chips"],
    ];
    const ENGINE = [
      ["wcode", "Compiled code", "functions are numbered · a function has no address the module can read"],
      ["wstk", "Call stack", "return addresses, locals, and the operand stack of every active call", "chips"],
      ["wglob", "Globals and the function table", "numbered variables such as the shadow stack pointer · indirect calls go through the table by index", "chips"],
    ];
    const LINEAR = [
      ["wnull", "offset 0", "left unused, so that offset 0 can mean “no object”"],
      ["wstatic", "Static data", "copied in from the file's data segments at start-up: string literals, type metadata"],
      ["wshadow", "Shadow stack and task frames", "the references the collector must find, and the saved state of paused tasks", "chips"],
      ["wheap", "GC heap", "nursery and old space are ranges of this same array", "bar"],
      ["wgrow", "beyond the end", "does not exist until memory.grow adds 64 KiB pages · any access here traps"],
    ];
    const region = ([id, name, detail, extra]) =>
      `<div class="mreg" data-m="${id}"><b>${name}</b><small>${detail}</small>${extra === "bar" ? `<div class="mbar"><i></i><span></span></div>` : ""}${extra === "chips" ? `<div class="mchips"></div>` : ""}</div>`;
    body.innerHTML = `<div class="memsides">
      <div class="mside"><h5>Native build <span>one process · addresses are 64-bit and mean something to the OS</span></h5>
        <div class="mgroup"><h6>The process's address space · sparse: most of it is unmapped</h6>${NATIVE.slice(1).map(region).join("")}</div>
        <div class="mgroup out"><h6>Outside memory</h6>${region(NATIVE[0])}</div>
        <div class="mptr" data-m="nptr">a reference is <code>0x0000_7f3a_4c01_2040</code><small>a virtual address the CPU can use directly</small></div>
      </div>
      <div class="mside"><h5>Wasm instance <span>one array of bytes · addresses are 32-bit offsets into it</span></h5>
        <div class="mgroup out"><h6>Kept by the engine · the module cannot address any of this</h6>${ENGINE.map(region).join("")}</div>
        <div class="mgroup lin"><h6>Linear memory · one contiguous array, offset 0 at the top</h6>${LINEAR.map(region).join("")}</div>
        <div class="mptr" data-m="wptr">a reference is <code>0x0001_2040</code><small>an index into linear memory; the engine adds the base</small></div>
      </div>
    </div>`;
    // on: highlighted regions. bars: fill percentages and labels. chips: contents of the chip rows.
    const S = (on, bars, chips, text) => ({ on, bars, chips, text });
    const REG0 = ["pc", "sp", "x29", "x30", "x21"];
    const STEPS = [
      S([], { nur: [0, "empty"], old: [0, "empty"], wheap: [0, "empty"] }, { reg: REG0, stk: [], wstk: [], wglob: ["$sp", "$heap"], wshadow: [] },
        `<b>Two layouts for the same compiled program.</b> On the left, a native binary produced through Cranelift. Everything is a range of one 64-bit address space, placed wherever the operating system and the runtime put it. On the right, a WebAssembly instance. The program sees one array of bytes, and everything else is held by the engine out of reach. Step through one run and watch where each thing goes.`),
      S(["text", "ro", "wcode", "wstatic"], { nur: [0, "empty"], old: [0, "empty"], wheap: [0, "empty"] }, { reg: REG0, stk: [], wstk: [], wglob: ["$sp", "$heap"], wshadow: [] },
        `<b>1. Loading.</b> <em>Native:</em> the OS maps the file's sections into memory: code as read-and-execute, tables as read-only. The runtime then asks the OS for the nursery and reserves address space for the rest of the heap. <em>Wasm:</em> the engine validates the code and compiles it into its own memory, creates the linear memory at its initial size, and copies the data segments into it. The module's code is not in linear memory, so the program cannot read or overwrite it.`),
      S(["stk", "reg", "wstk"], { nur: [0, "empty"], old: [0, "empty"], wheap: [0, "empty"] }, { reg: REG0, stk: ["task A: main", "task A: fetch_user"], wstk: ["main", "fetch_user"], wglob: ["$sp", "$heap"], wshadow: [] },
        `<b>2. A function call.</b> <em>Native:</em> the call writes the return address into <code>x30</code>, and the callee's first instruction moves <code>sp</code> down and saves <code>x29</code> and <code>x30</code> into the task's stack. That stack is ordinary memory: the program could read its own return address. <em>Wasm:</em> the engine pushes a frame on its own stack. The frame holds the return address and the locals, and no instruction can produce an address that points at it.`),
      S(["stk", "ro", "wshadow", "wglob"], { nur: [0, "empty"], old: [0, "empty"], wheap: [0, "empty"] }, { reg: REG0, stk: ["task A: main", "task A: fetch_user · slot 2 holds a reference"], wstk: ["main", "fetch_user"], wglob: ["$sp moved down", "$heap"], wshadow: ["fetch_user: 1 reference"] },
        `<b>3. Holding a reference across a call.</b> The collector has to find every reference to know what is alive. <em>Native:</em> the reference stays in a stack slot, and a <b>stack map</b> in the read-only data says "at this return address, slot 2 holds a reference". The collector walks the task stacks and looks each frame up. Cost while running: nothing. <em>Wasm:</em> the collector cannot see locals. So before the call, generated code writes the reference into linear memory and moves a global that marks the top of this <b>shadow stack</b>. Cost: a store before and a load after.`),
      S(["nur", "nptr", "wheap", "wptr", "wglob"], { nur: [12, "bump →"], old: [0, "empty"], wheap: [10, "bump →"] }, { reg: REG0, stk: ["task A: main", "task A: fetch_user · slot 2 holds a reference"], wstk: ["main", "fetch_user"], wglob: ["$sp", "$heap moved up"], wshadow: ["fetch_user: 1 reference"] },
        `<b>4. Allocating an object.</b> Both sides do the same thing: take the next free bytes and advance a pointer. <em>Native:</em> the pointer lives in the worker's allocation buffer inside the nursery, and the result is a 64-bit address. <em>Wasm:</em> the result is a 32-bit offset from the start of linear memory. Every pointer stored in every object is half the size, which is a real saving, and it means a native heap image and a wasm heap image are never byte-compatible.`),
      S(["nur", "wheap", "wgrow"], { nur: [12, "one load"], old: [0, "empty"], wheap: [10, "base + offset"] }, { reg: REG0, stk: ["task A: main", "task A: fetch_user · slot 2 holds a reference"], wstk: ["main", "fetch_user"], wglob: ["$sp", "$heap"], wshadow: ["fetch_user: 1 reference"] },
        `<b>5. Reading a field.</b> <em>Native:</em> one instruction, <code>ldr x1, [x0, #16]</code>. The CPU and OS translate the address; if it is not mapped, the process gets a fault. <em>Wasm:</em> <code>i64.load offset=16</code>. The engine adds the offset to the base of linear memory and guarantees the access stays inside the array. A wild pointer can damage the program's own data, but it cannot reach the engine, the host, or a return address.`),
      S(["stk", "reg", "wstk", "wshadow"], { nur: [12, ""], old: [0, "empty"], wheap: [10, ""] }, { reg: ["pc", "sp → task B", "x29", "x30", "x21"], stk: ["task A: main (parked)", "task A: fetch_user (parked)", "task B: running"], wstk: ["scheduler loop", "task B step"], wglob: ["$sp", "$heap"], wshadow: ["task A frame: fetch_user, state 2, locals"] },
        `<b>6. <code>await</code>.</b> This is the largest difference. <em>Native:</em> task A's frames stay exactly where they are. The runtime saves a few registers and points <code>sp</code> at task B's stack. Resuming is the reverse. <em>Wasm:</em> the engine's stack cannot be set aside. So <code>fetch_user</code> writes its live locals and a state number into a frame in linear memory and <em>returns</em>, all the way out to the scheduler loop. The engine's stack really is empty of task A. Resuming means calling the function again and jumping to the saved state.`),
      S(["nur", "old", "stk", "ro", "wheap", "wshadow"], { nur: [2, "survivors moved out"], old: [9, "promoted"], wheap: [14, "young range emptied"] }, { reg: REG0, stk: ["task A: main (parked)", "task A: fetch_user (parked) · slot 2 rewritten", "task B: running"], wstk: ["scheduler loop", "collector"], wglob: ["$sp", "$heap"], wshadow: ["task A frame: reference rewritten"] },
        `<b>7. A collection.</b> Live objects are copied out of the nursery and every reference to them is rewritten. <em>Native:</em> the roots are found by walking every task stack with the stack maps. <em>Wasm:</em> the roots are exactly what was written to the shadow stack and the saved task frames. This is why the reference had to be reloaded after the call in step 3: the collector changed it in linear memory, and the local in the engine's frame would have been stale.`),
      S(["nur", "old", "stk", "wgrow", "wheap"], { nur: [30, ""], old: [34, "new blocks mapped"], wheap: [58, "nearly full"] }, { reg: REG0, stk: ["task A", "task B", "task C · new stack from the arena"], wstk: ["scheduler loop", "task C step"], wglob: ["$sp", "$heap"], wshadow: ["task A frame", "task C frame"] },
        `<b>8. Needing more memory.</b> <em>Native:</em> the runtime asks the OS for another mapping. It can land anywhere in the address space, regions do not need to touch, and unused pages can be handed back. <em>Wasm:</em> the only operation is <code>memory.grow</code>, which appends 64 KiB pages to the end of the one array. It cannot shrink, there are no gaps, and a 32-bit memory stops at 4 GiB. In a JavaScript host, growing also detaches every <code>ArrayBuffer</code> view the host held.`),
      S(["text", "stk", "wgrow", "wstk", "wcode"], { nur: [30, ""], old: [34, ""], wheap: [58, ""] }, { reg: REG0, stk: ["task A", "task B", "task C"], wstk: ["scheduler loop", "task C step"], wglob: ["$sp", "$heap"], wshadow: ["task A frame", "task C frame"] },
        `<b>9. A bug writes through a bad pointer.</b> <em>Native:</em> if the address is unmapped, the process dies with a fault. If it happens to be mapped, the write succeeds: it may land in another object, in a stack, or on a saved return address. BAML guards against one case deliberately, by comparing the frame pointer with a limit on function entry so that deep recursion becomes a BAML error instead of a write past the stack. <em>Wasm:</em> past the end is a trap. Inside the array the write succeeds and can corrupt the program's own heap, but the call stack and the code are not in the array, so control flow cannot be hijacked this way.`),
      S(["wcode", "wstk", "wglob", "wheap", "wstatic", "wshadow", "nur", "old", "stk", "text"], { nur: [30, ""], old: [34, ""], wheap: [58, ""] }, { reg: REG0, stk: ["task A", "task B", "task C"], wstk: ["scheduler loop"], wglob: ["$sp", "$heap"], wshadow: ["task A frame", "task C frame"] },
        `<b>10. Zoom out.</b> The right-hand picture lives inside a left-hand picture. The engine (V8, Wasmtime) is a native process. Linear memory is one region that the engine mapped, the "engine call stack" is the engine thread's ordinary native stack, and the module's compiled code sits in the engine's executable pages. Wasm removes none of the native machinery. It puts a wall inside one process and lets the module touch only one side of it.`),
    ];
    const setChips = (box, want) => {
      const have = new Map([...box.children].map((c) => [c.textContent, c]));
      want.forEach((t) => {
        if (have.has(t)) return have.delete(t);
        const c = document.createElement("span");
        c.className = "mchip new";
        c.textContent = t;
        box.append(c);
      });
      have.forEach((c) => c.remove());
      // keep the order of `want`
      want.forEach((t) => box.append([...box.children].find((c) => c.textContent === t)));
    };
    stepper(head, () => STEPS.length, (i) => {
      const s = STEPS[i];
      body.querySelectorAll("[data-m]").forEach((n) => {
        const id = n.dataset.m;
        n.classList.toggle("on", s.on.includes(id));
        if (s.bars[id]) {
          n.querySelector(".mbar i").style.width = s.bars[id][0] + "%";
          n.querySelector(".mbar span").textContent = s.bars[id][1];
        }
        if (s.chips[id]) setChips(n.querySelector(".mchips"), s.chips[id]);
      });
      note.innerHTML = s.text;
    }, { interval: 5200 });
  };
}

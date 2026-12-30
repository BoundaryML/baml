// Modules 6 and 7: the WebAssembly backend and the wider topics.
import { code, note, bridge, quiz, widget, fig, flow, layers, table, esc } from "../js/h.js";

const BRANCH = note(
  "plan",
  "Status of what this module describes",
  `<p>The wasm backend lives on a working branch (<code>trusting-noether-e1d862</code>) and is not committed, so the crates named here (<code>baml_wasm</code>, <code>bex2_wasm</code>, <code>baml_native_plan</code>) are not in the checkout this tour ships with. The design is described from that branch's <code>WASM_BACKEND.md</code> and hand-off notes. Numbers are from its last full test run.</p>
   <p>Because of that, this module cannot quote the backend's source. Every WebAssembly listing below is <b>hand-written for this tour</b> and was assembled and run under Node. Every Rust listing is a real excerpt from this checkout, showing the code the wasm design depends on or has to replace. Statements about the branch are reported, not re-checked.</p>`,
);

// Hand-placed SVG pieces, same visual language as ARCH_BUILD in data.js.
const bx = (x, y, w, h, t, sub, tone = "") =>
  `<g class="box ${tone}"><rect x="${x}" y="${y}" width="${w}" height="${h}" rx="8"/><text x="${x + w / 2}" y="${y + (sub ? h / 2 - 3 : h / 2 + 5)}" class="bt">${esc(t)}</text>${sub ? `<text x="${x + w / 2}" y="${y + h / 2 + 14}" class="bs">${esc(sub)}</text>` : ""}</g>`;
const defs = (id) => `<defs><marker id="${id}" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto"><path class="head" d="M0 0L10 5L0 10z"/></marker></defs>`;
const ar = (id, d) => `<path class="arrow flowing" d="${d}" marker-end="url(#${id})"/>`;
const lbl = (x, y, t) => `<text class="lbl" x="${x}" y="${y}">${esc(t)}</text>`;

// What one wasm module instance consists of, and its only two connections to the outside.
const INSTANCE = `<svg class="dia" viewBox="0 0 904 236" role="img">${defs("inst-h")}
  ${lbl(2, 14, "THE HOST")}${lbl(252, 14, "ONE MODULE INSTANCE: EVERYTHING THE CODE CAN TOUCH")}
  ${bx(2, 24, 170, 200, "JS engine", "or Wasmtime, Wasmer, ...")}
  <g class="box muted"><rect x="250" y="24" width="652" height="200" rx="10"/></g>
  ${bx(268, 40, 190, 60, "Functions", "validated, then compiled", "accent")}
  ${bx(478, 40, 190, 60, "Linear memory", "one array of bytes", "violet")}
  ${bx(688, 40, 196, 60, "Table", "function references", "violet")}
  ${bx(268, 148, 190, 60, "Operand stack + locals", "kept by the engine, no address")}
  ${bx(478, 148, 190, 60, "Globals", "single typed values")}
  ${bx(688, 148, 196, 60, "Call stack", "hidden from the code", "warn")}
  ${ar("inst-h", "M172 70 H264")}${lbl(178, 60, "imports")}
  ${ar("inst-h", "M264 178 H176")}${lbl(178, 168, "exports")}
</svg>`;

// Native: a stack per task. Wasm: one hidden stack, task frames in linear memory.
const STACKS = `<svg class="dia" viewBox="0 0 904 232" role="img">${defs("stk-h")}
  ${lbl(2, 14, "NATIVE: ONE STACK PER TASK, PAUSE BY MOVING THE STACK POINTER")}
  ${bx(2, 26, 124, 150, "Task A stack", "frames stay here")}${bx(138, 26, 124, 150, "Task B stack", "frames stay here")}${bx(274, 26, 130, 150, "Scheduler stack", "", "accent")}
  ${bx(110, 192, 190, 36, "CPU stack pointer", "", "good")}
  ${ar("stk-h", "M180 192 C150 186 90 186 66 178")}${ar("stk-h", "M240 192 C280 186 320 186 338 178")}
  ${lbl(482, 14, "WASM: ONE STACK THE CODE CANNOT SEE, FRAMES IN LINEAR MEMORY")}
  ${bx(482, 26, 420, 56, "Engine call stack", "driver loop → one task function at a time", "warn")}
  <g class="box muted"><rect x="482" y="100" width="420" height="128" rx="10"/></g>
  ${lbl(494, 118, "LINEAR MEMORY")}
  ${bx(494, 128, 124, 88, "Task A frames", "site + spills", "violet")}${bx(630, 128, 124, 88, "Task B frames", "site + spills", "violet")}${bx(766, 128, 124, 88, "GC heap", "objects")}
  ${ar("stk-h", "M560 82 V124")}${ar("stk-h", "M690 82 V124")}
</svg>`;

// Two modules in, one module and a loader out.
const WASM_LINK = `<svg class="dia" viewBox="0 0 904 190" role="img">${defs("wl-h")}
  ${lbl(2, 14, "WHEN BAML ITSELF IS BUILT")}
  ${bx(2, 24, 200, 56, "Runtime source (Rust)", "bex2_*, std_* for wasm32")}${ar("wl-h", "M202 52 H236")}${bx(240, 24, 170, 56, "Runtime module", "exports its functions")}
  ${lbl(2, 118, "WHEN YOU RUN baml pack --wasm")}
  ${bx(2, 128, 130, 56, "Linked MIR", "your program", "accent")}${ar("wl-h", "M132 156 H166")}${bx(170, 128, 240, 56, "Program module", "imports runtime functions by name", "accent")}
  ${ar("wl-h", "M410 52 C450 52 440 96 478 100")}${ar("wl-h", "M410 156 C450 156 440 116 478 112")}
  ${bx(482, 78, 190, 56, "Module linker", "merge, resolve, prune", "violet")}
  ${ar("wl-h", "M672 96 C700 90 700 60 726 54")}${ar("wl-h", "M672 116 C700 122 700 152 726 158")}
  ${bx(730, 24, 172, 56, "name.wasm", "one merged module", "good")}${bx(730, 128, 172, 56, "name.mjs", "JS loader + host functions", "good")}
</svg>`;

// The same 128 bits viewed with different lane widths.
const laneRow = (y, n, name) => {
  const w = 640 / n;
  let out = lbl(2, y + 20, name);
  for (let i = 0; i < n; i++) out += `<g class="box ${n === 16 ? "accent" : ""}"><rect x="${252 + i * w}" y="${y}" width="${w - 3}" height="30" rx="4"/><text x="${252 + i * w + (w - 3) / 2}" y="${y + 20}" class="bs">${i}</text></g>`;
  return out;
};
const LANES = `<svg class="dia" viewBox="0 0 904 170" role="img">
  ${laneRow(4, 16, "16 lanes of 8 bits   (i8x16)")}${laneRow(46, 8, "8 lanes of 16 bits   (i16x8)")}${laneRow(88, 4, "4 lanes of 32 bits   (i32x4)")}${laneRow(130, 2, "2 lanes of 64 bits   (i64x2)")}
</svg>`;


// Native address space and a wasm instance, side by side.
const mrow = (x, y, w, h, t, sub, tone = "") =>
  `<g class="box ${tone}"><rect x="${x}" y="${y}" width="${w}" height="${h}" rx="6"/><text x="${x + 12}" y="${y + 19}" class="bt" style="text-anchor:start">${esc(t)}</text><text x="${x + 12}" y="${y + 35}" class="bs" style="text-anchor:start">${esc(sub)}</text></g>`;
const gap = (x, y, w, t) => `<text x="${x + w / 2}" y="${y + 13}" class="bs" style="text-anchor:middle;opacity:.7">${esc(t)}</text>`;
const hdr = (x, y, t) => `<text x="${x}" y="${y}" class="bs" style="text-anchor:start;font-weight:600;letter-spacing:.06em">${esc(t)}</text>`;
const MEM_SIDES = `<svg class="dia" viewBox="0 0 932 470" role="img" aria-label="Native process memory and wasm instance memory side by side">
  ${hdr(2, 14, "NATIVE PROCESS · ONE 64-BIT ADDRESS SPACE")}
  ${mrow(2, 24, 440, 44, "Code", "your functions + runtime · read, execute", "accent")}
  ${mrow(2, 72, 440, 44, "Read-only data", "stack maps, export table, type metadata, strings", "accent")}
  ${gap(2, 118, 440, "· · · unmapped · · ·")}
  ${mrow(2, 138, 440, 44, "Nursery", "2 halves × 16 MiB · bump allocation in 64 KiB buffers", "good")}
  ${mrow(2, 186, 440, 44, "Old space + large objects", "32 KiB blocks, 128 B lines · over 8 KiB kept apart", "good")}
  ${gap(2, 232, 440, "· · · unmapped · · ·")}
  ${mrow(2, 252, 216, 44, "Task A stack", "256 KiB usable")}
  ${mrow(226, 252, 216, 44, "Task B stack", "256 KiB usable")}
  ${gap(2, 298, 440, "· · · unmapped · · ·")}
  ${mrow(2, 318, 440, 44, "OS thread stacks, libc, loader", "one per worker thread")}
  ${hdr(2, 392, "CPU REGISTERS · NOT MEMORY")}
  ${mrow(2, 402, 440, 44, "pc   sp   x29   x30   x21", "next instr · stack top · frame · return addr · runtime state", "warn")}
  ${hdr(490, 14, "WASM INSTANCE · HELD BY THE ENGINE, NOT ADDRESSABLE")}
  ${mrow(490, 24, 440, 44, "Compiled code", "functions known by index only")}
  ${mrow(490, 72, 440, 44, "Call stack", "return addresses, locals, operand stack")}
  ${mrow(490, 120, 440, 44, "Globals + function table", "shadow stack pointer, heap top · indirect-call targets", "warn")}
  ${hdr(490, 196, "LINEAR MEMORY · ONE ARRAY, OFFSET 0 AT THE TOP")}
  ${mrow(490, 206, 440, 34, "offset 0: unused", "", "violet")}
  ${mrow(490, 244, 440, 44, "Static data", "data segments: strings, type metadata", "violet")}
  ${mrow(490, 292, 440, 44, "Shadow stack + saved task frames", "what the collector must be able to read", "violet")}
  ${mrow(490, 340, 440, 62, "GC heap", "nursery and old space as ranges of the same array", "violet")}
  <rect x="490" y="406" width="440" height="40" rx="6" fill="none" stroke="currentColor" stroke-dasharray="5 4" opacity=".45"/>
  ${gap(490, 418, 440, "memory.grow adds 64 KiB pages here · beyond it: trap")}
</svg>`;

export const wasm = {
  id: "wasm",
  title: "The wasm backend",
  summary: "A second way out of linked MIR: what WebAssembly forbids, and how the design works around it.",
  pages: [
    {
      id: "machine",
      title: "WebAssembly as a compile target",
      lede: "Wasm is an instruction set for a CPU that does not exist. It was designed so that a program can be checked in one pass and then run without being able to touch anything outside itself. This page shows what that machine looks like, then the three rules that shape BAML's backend.",
      html: `
<h2>1. The picture</h2>
<p>Start from a browser tab. A page wants to run a compiled program. The browser will not accept arm64 or x86-64 machine code: it would only work on one kind of CPU, and machine code can jump anywhere and read any memory. So the page sends a <code>.wasm</code> file instead. This is what happens to it:</p>
${fig(flow([{ t: ".wasm bytes", s: "portable", tone: "accent" }, { t: "Validate", s: "one pass, type checks", tone: "violet" }, { t: "Compile", s: "to this CPU", tone: "violet" }, { t: "Instantiate", s: "memory + imports" }, { t: "Run", s: "sandboxed", tone: "good" }], { w: 132 }), "The engine (V8 in Chrome and Node, Wasmtime on servers) does all five steps. A compiler that targets wasm only produces the first box.")}
<p>The thing that runs is called an <b>instance</b>. It is a closed box with exactly two openings. Through <b>imports</b>, the host hands it functions it may call. Through <b>exports</b>, it offers functions the host may call. Inside the box:</p>
${fig(INSTANCE, "The code can read and write the violet boxes freely. It can use its own operand stack and locals but cannot take their address. It cannot see the call stack at all.")}
<p>Wasm has no registers. Every instruction takes its inputs from an <b>operand stack</b> and puts its result back there. Step through the expression from the MIR module, now on this machine:</p>
${widget("lab", { views: "wasm,clif,tree", expr: "a + b * c" })}
<p>A whole function works the same way. This is <code>sum_to(2)</code>, the loop from the MIR page, one instruction at a time:</p>
${widget("frames", { id: "wasm-loop" })}

<h2>2. The precise version</h2>
${table([
  ["Term", "Meaning"],
  ["<b>Module</b>", "One <code>.wasm</code> file: a list of function types, imports, functions, tables, memories, globals, exports, and initial data. It is the unit you compile and ship, like one object file."],
  ["<b>Instance</b>", "A module that has been given its imports and its own fresh memory. One module can be instantiated many times."],
  ["<b>Import</b>", "A function (or memory, table, global) the module declares but does not define. It has a two-part name such as <code>\"env\" \"log\"</code>. The host must supply it at instantiation."],
  ["<b>Export</b>", "A function (or memory, table, global) the module makes visible to the host under a name."],
  ["<b>Value types</b>", "<code>i32</code>, <code>i64</code>, <code>f32</code>, <code>f64</code>, <code>v128</code> (a 128-bit vector), and two reference types. There are no structs, strings, or pointers."],
  ["<b>Stack machine</b>", "A machine whose instructions pop their inputs from a stack and push their outputs. <code>i64.add</code> pops two values and pushes one."],
  ["<b>Local</b>", "A numbered, typed variable that lives for one call. Parameters are the first locals. Read with <code>local.get</code>, written with <code>local.set</code>."],
  ["<b>Linear memory</b>", "One resizable array of bytes per instance, measured in 64 KiB <b>pages</b>. Addresses are <code>i32</code> indexes into it. <code>i32.load</code> and <code>i32.store</code> read and write it."],
  ["<b>Table</b>", "An array of function references. <code>call_indirect</code> calls the function at a given table index. This is how function pointers, closures, and virtual calls are expressed, since code has no addresses."],
  ["<b>Trap</b>", "An error that stops the instance immediately and reports to the host: out-of-bounds memory access, integer division by zero, an indirect call with the wrong type, <code>unreachable</code>. It cannot be caught by the wasm code that caused it."],
  ["<b>Validation</b>", "A check, done once before running, that every instruction finds operands of the right type on the stack on every path. It is why the engine can trust a module from the network."],
  ["<b>Structured control flow</b>", "Control flow made only of nested <code>block</code>, <code>loop</code>, and <code>if</code>, with branches that can only target an enclosing one. There is no <code>goto</code>."],
  ["<b>Label</b>", "The name of an enclosing <code>block</code> or <code>loop</code>. <code>br</code> to a block's label jumps forward to its end. <code>br</code> to a loop's label jumps back to its start."],
])}
<p>Three of these rules decide what a BAML backend for wasm has to do:</p>
${table([
  ["Rule", "Consequence for a compiler"],
  ["1. Stack machine", "No register allocation. The engine's own compiler assigns registers later. This makes the backend smaller than the Cranelift one."],
  ["2. Structured control flow only", "MIR is a graph of blocks with arbitrary jumps. The backend needs a <b>structuring</b> pass that rebuilds nested blocks and loops from the graph."],
  ["3. The call stack is hidden", "Code cannot read return addresses, another frame's locals, or the stack pointer. Two native techniques stop working (table below)."],
])}
${table([
  ["Native technique", "Why it fails on wasm", "Replacement"],
  ["Switch stacks to suspend a task", "no access to the stack pointer", "compile functions so they can return and be re-entered"],
  ["Collector walks the stack using stack maps", "locals on the wasm stack are invisible", "keep references somewhere the collector can read: linear memory"],
])}

<h2>3. Real code: five small modules</h2>
<p>These are written in the WebAssembly text format (<code>.wat</code>), which is the one-to-one readable form of the binary. Each was assembled with the <code>wabt</code> toolkit and run under Node while writing this page. The results quoted are what Node printed.</p>
<p><b>Example 1: arithmetic.</b> The comments show the operand stack after each instruction. <code>mul_add(1n, 2n, 3n)</code> returns <code>7n</code>. The whole module is 49 bytes.</p>
${code("hand-written wasm: a + b * c", `
(module
  (func (export "mul_add") (param $a i64) (param $b i64) (param $c i64) (result i64)
    local.get $a        ;; stack: a
    local.get $b        ;; stack: a b
    local.get $c        ;; stack: a b c
    i64.mul             ;; stack: a (b*c)
    i64.add))           ;; stack: (a + b*c)   <- the result is whatever is left`)}
<p><b>Example 2: a loop.</b> This is the same function as in the animation, written in the nested form that <code>.wat</code> also allows: <code>(i64.add X Y)</code> means "evaluate X, evaluate Y, then <code>i64.add</code>". <code>sum_to(100n)</code> returns <code>5050n</code>.</p>
${code("hand-written wasm: the sum_to loop", `
(module
  (func (export "sum_to") (param $n i64) (result i64)
    (local $total i64) (local $i i64)
    (local.set $i (i64.const 1))
    (block $exit                          ;; br $exit jumps to the END of this block
      (loop $top                          ;; br $top  jumps to the START of this loop
        ;; bb1: leave when i > n
        (br_if $exit (i64.gt_s (local.get $i) (local.get $n)))
        ;; bb2: the body
        (local.set $total (i64.add (local.get $total) (local.get $i)))
        (local.set $i     (i64.add (local.get $i) (i64.const 1)))
        (br $top)))                       ;; the back edge
    ;; bb3
    (local.get $total)))`)}
<p>Compare that with what MIR allows. In MIR any block may name any other block as its target:</p>
${code("crates/baml_bcu/src/mir/mod.rs (re-exported by crates/baml_compiler2_mir/src/ir.rs), abridged", `
/// How a basic block transfers control.
pub enum Terminator {
    /// Unconditional jump to another block.
    Goto { target: BlockId },

    /// Conditional branch based on a boolean.
    Branch {
        condition: Operand,
        then_block: BlockId,
        else_block: BlockId,
    },
    ...
}`)}
<p><code>BlockId</code> is a number. Nothing in the type says the jump goes outward or backward to an enclosing loop. Rebuilding that structure is the structuring pass, shown step by step on the next page. It is always possible when every loop has a single entry block, and the MIR crate already checks that property:</p>
${code("crates/baml_compiler2_mir/src/reducible.rs", `
//! Exact reducibility test for a MIR body.
//!
//! Reducible means every loop has one way in: its header dominates every block
//! of the loop. Structured control flow (\`while\`, \`for\`, \`break\`, \`continue\`)
//! produces only such loops.
//! Lowering alone never makes an irreducible graph, but optimization rewrites
//! the CFG afterwards, so the debug verifier tests its output here.`)}
<p><b>Example 3: calling the host.</b> A module can do nothing but compute unless it imports something. Here the host passes in a function, and the module calls it. With <code>log</code> set to a function that prints, Node printed <code>log called with 42</code>. With no imports object, instantiation fails with a <code>TypeError</code> before any code runs.</p>
${code("hand-written wasm: an import", `
(module
  ;; "I need a function called env.log that takes one i32. Whoever loads me must supply it."
  (import "env" "log" (func $log (param i32)))
  (func (export "run")
    (call $log (i32.const 42))))`)}
${code("JavaScript: the host side", `
const imports = { env: { log: (x) => console.log("log called with", x) } };
const { instance } = await WebAssembly.instantiate(bytes, imports);
instance.exports.run();`)}
<p><b>Example 4: linear memory.</b> One function that adds 1 to the 4-byte integer at an address. Step through it:</p>
${widget("frames", { id: "wasm-mem" })}
${code("hand-written wasm: load and store", `
(module
  (memory (export "memory") 1)            ;; 1 page = 65,536 bytes, all zero at start
  (func (export "bump") (param $addr i32) (result i32)
    ;; memory[addr] = memory[addr] + 1, as a 4-byte little-endian integer
    (i32.store (local.get $addr)
      (i32.add (i32.load (local.get $addr)) (i32.const 1)))
    (i32.load (local.get $addr))))`)}
<p>Calling <code>bump(16)</code> twice returned 1 then 2. Calling <code>bump(65536)</code> threw <code>RuntimeError: memory access out of bounds</code>: a trap.</p>
<p><b>Example 5: a call through a table.</b> Code has no addresses, so "call the function this variable refers to" is a call by table index. The engine checks at run time that the entry has the expected type.</p>
${code("hand-written wasm: an indirect call", `
(module
  (type $binop (func (param i64 i64) (result i64)))
  (func $add (type $binop) (i64.add (local.get 0) (local.get 1)))
  (func $mul (type $binop) (i64.mul (local.get 0) (local.get 1)))
  (table 2 funcref)                       ;; a table: an array of function references
  (elem (i32.const 0) $add $mul)          ;; slot 0 = $add, slot 1 = $mul
  (func (export "apply") (param $which i32) (param $a i64) (param $b i64) (result i64)
    ;; call whatever function is in table slot $which, checking it has type $binop
    (call_indirect (type $binop) (local.get $a) (local.get $b) (local.get $which))))`)}
<p><code>apply(0, 6n, 7n)</code> returned <code>13n</code> and <code>apply(1, 6n, 7n)</code> returned <code>42n</code>. <code>apply(2, 6n, 7n)</code> trapped with <code>table index is out of bounds</code>.</p>
${note("key", "Try these yourself", `<p>Install the assembler with <code>npm install wabt</code>, save a listing as <code>loop.wat</code>, and run:</p>${code("JavaScript (Node, as an .mjs file)", `
import wabtInit from "wabt";
import { readFileSync } from "node:fs";
const wabt = await wabtInit();
const { buffer } = wabt.parseWat("loop.wat", readFileSync("loop.wat", "utf8")).toBinary({});
const { instance } = await WebAssembly.instantiate(buffer);
console.log(instance.exports.sum_to(100n));   // 5050n`)}`)}
${bridge(`<p>Wasm is to machine code what a container is to a host: the guest gets a restricted, uniform interface, and gives up direct access to the things that make isolation hard. Imports are the container's mounted volumes and allowed network routes: nothing is reachable unless it was passed in. Compiling to it feels like porting a service that used raw sockets to one that may only speak HTTP.</p>`)}
${quiz("structured")}
${quiz("stack-result")}
${quiz("trap")}
${quiz("hidden")}`,
      quizzes: {
        structured: {
          type: "mc",
          q: "MIR's <code>goto -&gt; bb1</code> from the loop body has no direct wasm equivalent. What does it become?",
          options: ["A <code>call</code> to block 1", "A <code>br</code> to an enclosing <code>loop</code> label", "A jump to a numeric address", "It cannot be expressed, so loops are unrolled"],
          answer: 1,
          explain: "Branching to a <code>loop</code> label jumps to the loop's start; branching to a <code>block</code> label jumps to its end. Those are the only jumps wasm has, and structuring arranges the code so they suffice.",
        },
        "stack-result": {
          type: "mc",
          q: "The operand stack holds <code>5</code> below <code>3</code> below <code>2</code> (2 is on top). The next two instructions are <code>i64.mul</code> then <code>i64.add</code>. What is on the stack afterwards?",
          options: ["<code>5 3 2 6 11</code>", "<code>11</code>", "<code>16</code>", "<code>5 6</code>"],
          answer: 1,
          explain: "<code>i64.mul</code> pops 2 and 3 and pushes 6, leaving <code>5 6</code>. <code>i64.add</code> pops both and pushes 11. Operators consume their inputs.",
          hints: { 3: "That is the stack after the multiply. One more instruction runs." },
        },
        trap: {
          type: "mc",
          q: "A wasm function executes <code>i32.load</code> with an address past the end of its linear memory. What happens?",
          options: ["It reads whatever bytes follow the memory in the host process", "It returns 0", "The instance traps: execution stops and the host receives an error", "The memory grows automatically to fit"],
          answer: 2,
          explain: "Every access is bounds-checked. A trap cannot be caught by the wasm code that caused it; in JavaScript it surfaces as a <code>WebAssembly.RuntimeError</code>. Memory grows only when the code calls <code>memory.grow</code>.",
        },
        hidden: {
          type: "text",
          q: "WebAssembly does not let code inspect or modify the call stack. Name the two native-backend techniques this breaks, and say in one sentence each what a wasm backend has to do instead.",
          rubric: "1) Stackful task switching: the native runtime suspends a task by saving registers and switching the stack pointer to another stack; wasm cannot touch the stack pointer, so functions that may suspend must be compiled as re-entrant state machines that save their live locals to memory, return to a driver, and jump back to the right place when called again. 2) Precise GC root scanning via stack maps: the native collector walks frames and reads reference slots; wasm locals and the engine's stack are invisible, so the backend must keep GC references (at least across calls that might collect) in a shadow stack or frame in linear memory where the collector can read and update them.",
        },
      },
    },
    {
      id: "design",
      title: "The design: MIR straight to wasm",
      lede: "The backend emits WebAssembly directly from linked MIR. It reuses the front end, the MIR linker, and most of the runtime, and replaces only the code generator and the scheduler's core. The hard part is pausing a function when the machine hides the stack.",
      html: `
${BRANCH}
<h2>1. The picture</h2>
<p>Take a BAML function that awaits an HTTP response. While it waits, other tasks should run. In a native binary each task has its own stack, and pausing means pointing the CPU's stack pointer at a different stack. On wasm the stack pointer is out of reach, so the task's state has to live somewhere the code <em>can</em> reach:</p>
${fig(STACKS, "Left: what the native runtime does today. Right: what the wasm design does instead. The task's frames move from a private stack into linear memory.")}
<p>Step through both solutions for one <code>await</code>:</p>
${widget("frames", { id: "suspend" })}
<p>The backend that produces the right-hand side sits where Cranelift sits in the native pipeline:</p>
${fig(flow([{ t: "Linked MIR", s: "shared", tone: "accent" }, { t: "Plan", s: "baml_native_plan", tone: "accent" }, { t: "Emit", s: "baml_wasm", tone: "violet" }, { t: "Link modules", s: "program + runtime", tone: "violet" }, { t: ".wasm + .mjs", s: "", tone: "good" }], { w: 140 }), "Blue is shared with the native backend. Violet is new.")}

<h2>2. The precise version</h2>
<h3>The options that were considered</h3>
${table([
  ["Option", "Idea", "Verdict"],
  ["<b>A. Direct emitter</b>", "Write a new backend: MIR in, wasm out.", "Chosen: best speed and smallest output, because the engine's own compiler optimises the result."],
  ["B. Interpreter in wasm", "Compile to Cranelift's Pulley bytecode and ship an interpreter compiled to wasm.", "Least work, but every operation pays interpreter overhead, and the interpreter is dead weight in every module."],
])}
<p>Cranelift itself cannot help: it generates machine code for real CPUs and has no WebAssembly target. (<b>Pulley</b> is a portable bytecode that Cranelift can emit, together with an interpreter for it. An <b>interpreter</b> is a program that reads instructions one at a time and performs each, instead of translating them to machine code first.)</p>
<h3>The vocabulary</h3>
${table([
  ["Term", "Meaning"],
  ["<b>Stackful</b> coroutine", "A pausable task that owns a whole call stack. Pausing saves the registers and switches stack pointers. Any function in the call chain can pause without knowing about it. Native BAML tasks and goroutines work this way."],
  ["<b>Stackless</b> coroutine", "A pausable task with no stack of its own. Each function that may pause is rewritten into a state machine that can return in the middle and continue when called again. JavaScript <code>async</code> functions and Rust futures work this way."],
  ["<b>Suspension site</b>", "A place in a function where it may pause: an <code>await</code>, a runtime call that may wait, or a call to another function that may pause."],
  ["<b>Live</b> local", "A local whose current value may still be read later. A local that will be overwritten before it is next read is <b>dead</b>."],
  ["<b>Spill</b>", "To copy a value out of a fast place (a register, or here a wasm local) into memory so that it survives something that would lose it."],
  ["<b>Resume site</b>", "The code just after a suspension site. Re-entering the function has to land here with the spilled locals reloaded."],
  ["<b>Resume dispatch</b>", "A jump table at the function's entry: read the saved site number and branch to that resume site. Site 0 means a fresh call."],
  ["<b>Driver loop</b>", "The scheduler's core on wasm: repeatedly pick a runnable task, call its function, and act on whether it returned finished or suspended."],
  ["<b>Task frame</b>", "A block of linear memory per function activation of a task, holding the site number and spill slots. The collector scans these frames for references."],
])}
<h3>The emitter's passes</h3>
${table([
  ["Pass", "Input", "Output", "Why it is feasible"],
  ["1. Site planning", "MIR terminators", "the list of suspension sites, numbered", "MIR made every operation that can pause a terminator, so sites are a subset of block ends."],
  ["2. Spill planning", "sites + liveness of each local", "for each site, the locals to save and their slots", "Liveness is a standard backward walk over the block graph."],
  ["3. Structuring", "the block graph", "nested <code>block</code> / <code>loop</code> with <code>br</code>", "MIR bodies are reducible."],
  ["4. Resume dispatch", "the structured body + sites", "a <code>br_table</code> at entry, reloads at each resume site", "<code>br_table</code> is wasm's multi-way branch."],
])}
<p>On the runtime side the scheduler becomes stackless: a driver loop. Each task has a small stack in linear memory for its frames, which is also where the collector finds its roots. That solves both broken techniques with one structure.</p>
<h3>Sharing the plan</h3>
<p>Before generating code, the native backend decides which functions are reachable, how static metadata is laid out, and which runtime functions the program imports. None of that depends on the target. On the branch it was moved into a new crate, <code>baml_native_plan</code>, which both backends call. The move was checked by confirming the native output stayed byte-identical across 102 object files.</p>

<h2>3. Real code</h2>
<p><b>Example 1: where a function can pause, in MIR.</b> These are three of the terminators from this checkout. Each one names a <code>target</code> block to continue in. That block is the resume site.</p>
${code("crates/baml_bcu/src/mir/mod.rs, abridged", `
    /// Direct call to a known function.
    Call {
        has_trace: bool,
        callee: Operand,
        args: Vec<Operand>,
        ntypeargs: usize,
        destination: Place,
        target: BlockId,
        unwind: Option<BlockId>,
    },

    /// Await a future — suspend until result is ready.
    Await {
        future: Place,
        destination: Place,
        target: BlockId,
        unwind: Option<BlockId>,
    },

    /// Direct heap/runtime operation that may throw or suspend.
    HeapCall {
        op: CallHeapOp,
        type_args: Vec<Operand>,
        args: Vec<Operand>,
        destination: Place,
        target: BlockId,
        unwind: Option<BlockId>,
    },`)}
<p>Site planning is a walk over block terminators that keeps <code>Await</code>, the <code>HeapCall</code>s that can wait, and the calls whose callee may pause. No block has to be split, because nothing in the middle of a block can pause.</p>
<p><b>Example 2: the native context switch that wasm cannot express.</b> This is the arm64 routine every native suspension ends in. It is hand-written assembly inside Rust. Read the two <code>mov</code> lines that involve <code>sp</code>.</p>
${code("crates/bex2_scheduler/src/switch.rs, return_to_scheduler (aarch64, abridged)", `
        naked_asm!(
            // 1. Push 176-byte \`SwitchFrame\` onto \`task.stack\` (\`x21\` NEVER saved!).
            "sub sp, sp, #176",
            "stp x29, x30, [sp, #0]",
            "stp x19, x20, [sp, #16]",
            ...
            // 3. Store \`task.sp\` and park request onto \`worker.current_task\`.
            "mov x11, sp",
            "str x11, [x10, #{TASK_SP_OFF}]",
            ...
            // 4. Switch back to \`worker.scheduler_sp\`, restore scheduler registers, return.
            "ldr x11, [x21, #{SCHED_SP_OFF}]",
            "mov sp, x11",
            ...
            "ret",`)}
<p><code>mov x11, sp</code> reads the stack pointer so it can be saved in the task. <code>mov sp, x11</code> replaces it with the scheduler's. After the <code>ret</code>, the CPU is running on a different stack and the task's frames are parked, untouched. Wasm has no instruction that reads or writes <code>sp</code>, so this routine has no translation. The file confirms it is tied to real CPUs: the implementations are guarded by <code>#[cfg(target_arch = "aarch64")]</code> and <code>#[cfg(all(target_arch = "x86_64", not(windows)))]</code>.</p>
<p>Generated native code reaches that routine through small stubs such as this one. On wasm the equivalent has to be an ordinary function that returns a status:</p>
${code("crates/bex2_scheduler/src/switch.rs", `
    /// Naked stub: \`baml_rt_await_slow(future_hdr, future_pay, shielded_flag) -> (res_hdr, res_pay)\`.
    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_await_slow(
        _future_hdr: usize,
        _future_pay: usize,
        _shielded_flag: usize,
    ) {
        naked_asm!(
            "mov x3, xzr",
            "mov w9, #{OP}",
            "b {ret_sched}",
            OP = const PARK_OP_AWAIT_SLOW,
            ret_sched = sym return_to_scheduler,
        );
    }`)}
<p><b>Example 3: structuring.</b> Pass 3 turns the block graph into nested wasm. This animation shows the standard technique on the <code>sum_to</code> loop. The branch's exact algorithm is not available here.</p>
${widget("frames", { id: "wasm-structure" })}
<p><b>Example 4: resume dispatch.</b> A function with two awaits, written by hand in the shape the design describes: a <code>br_table</code> at the top, a spill before each return, a reload at each resume site.</p>
${widget("frames", { id: "wasm-resume" })}
<p>The full module and the driver that ran it:</p>
${code("hand-written wasm: a function that suspends twice", `
(module
  (import "host" "start_fetch" (func $start_fetch (param $task i32)))
  (memory (export "memory") 1)
  ;; Task frame in linear memory, at address $task:
  ;;   +0  i32  resume site (0 = not started)
  ;;   +8  i64  spill slot 0
  ;;   +16 i64  result of the operation we waited for (written by the host)
  ;; Returns 1 for "suspended, call me again later" and 0 for "finished".
  (func (export "two_awaits") (param $task i32) (result i32)
    (local $id i64) (local $sum i64)
    (block $site2
      (block $site1
        (block $start
          ;; resume dispatch: jump by the saved site number
          (br_table $start $site1 $site2 (i32.load (local.get $task))))
        ;; ---- site 0: a fresh call starts here
        (local.set $id (i64.const 42))
        (i64.store offset=8 (local.get $task) (local.get $id))   ;; spill id
        (i32.store (local.get $task) (i32.const 1))              ;; next time: site 1
        (call $start_fetch (local.get $task))
        (return (i32.const 1)))                                  ;; SUSPENDED
      ;; ---- site 1: after the first await
      (local.set $id (i64.load offset=8 (local.get $task)))      ;; reload id
      (local.set $sum (i64.add (local.get $id) (i64.load offset=16 (local.get $task))))
      (i64.store offset=8 (local.get $task) (local.get $sum))    ;; spill sum (id is dead now)
      (i32.store (local.get $task) (i32.const 2))                ;; next time: site 2
      (call $start_fetch (local.get $task))
      (return (i32.const 1)))                                    ;; SUSPENDED
    ;; ---- site 2: after the second await
    (local.set $sum (i64.load offset=8 (local.get $task)))       ;; reload sum
    (i64.store offset=16 (local.get $task)
      (i64.add (local.get $sum) (i64.load offset=16 (local.get $task))))
    (i32.const 0)))                                              ;; DONE`)}
${code("JavaScript: a driver loop for it (hand-written, run under Node)", `
const pending = [];
const imports = { host: { start_fetch: (task) => pending.push(task) } };
const { instance } = await WebAssembly.instantiate(bytes, imports);
const mem = new DataView(instance.exports.memory.buffer);
const task = 1024;                       // the frame's address; memory starts zeroed
const replies = [100n, 1000n];           // what the two "fetches" will answer

while (instance.exports.two_awaits(task) === 1) {      // 1 = suspended
  const t = pending.shift();                           // the operation it started
  mem.setBigInt64(t + 16, replies.shift(), true);      // host writes the result
}                                                      // ...and the loop calls again
console.log(mem.getBigInt64(task + 16, true));         // 1142n`)}
<p>The function was called three times and printed 1142, which is 42 + 100 + 1000. Two things in this listing are the general pattern. The nested <code>block</code>s exist only to give <code>br_table</code> forward targets. And the two sites save different locals into the same slot, because <code>id</code> is dead after the first resume.</p>
<p><b>Example 5: roots the collector can read.</b> The native runtime already has a small version of "keep references in memory the collector scans" for Rust code that holds BAML values across an allocation. The wasm design applies the same idea to every generated function, using the task frame.</p>
${code("crates/bex2_runtime/src/native_abi.rs", `
// ============================================================================
// GC Rooting & Exceptions
// ============================================================================

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_root_mark(worker: *mut OSWorker) -> usize {
    unsafe { (*worker).root_mark() }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_push_root(
    worker: *mut OSWorker,
    val: *const Value,
) -> usize {
    ...
    unsafe { (*worker).push_root(v) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_native_rt_pop_roots_to(worker: *mut OSWorker, mark: usize) {
    unsafe { (*worker).pop_roots_to(mark) };
}`)}
${note("warn", "A real bug this design produced", `<p>After a call returns, a function that was resumed reloads its spilled locals. An early version reloaded a slot on top of the call's own result, replacing the fresh return value with a stale one. It was found by adversarial testing and has a regression test. Bugs of this kind (wrong value live across a suspension) are the characteristic failure of state-machine transforms.</p>`)}
${bridge(`<p>Spilling live locals at a suspension point is checkpointing: persist exactly the state needed to continue, yield the worker, and restore on resume. A durable workflow engine does the same thing with a database where this does it with linear memory. Spill planning is deciding what belongs in the checkpoint. The resume dispatch is the "which step was I on" column. And the whole transform is the one the TypeScript compiler applies to an <code>async</code> function when it targets ES5: a <code>switch</code> on a state number inside a loop.</p>`)}
${quiz("why-terminators")}
${quiz("optionb")}
${quiz("dispatch")}
${quiz("spill-min")}`,
      quizzes: {
        "why-terminators": {
          type: "mc",
          q: "Which earlier MIR design decision makes \"find every place this function might suspend\" easy for the wasm emitter?",
          options: ["MIR locals are numbered", "Everything that can suspend or leave the function is a terminator, so suspension can only happen at block ends", "MIR is serialised with Borsh", "MIR has no types"],
          answer: 1,
          explain: "The emitter never needs to split a block or search inside statements. Suspension sites are a subset of terminators.",
        },
        optionb: {
          type: "mc",
          q: "Why was shipping a bytecode interpreter compiled to wasm rejected in favour of a direct emitter?",
          options: ["Interpreters cannot run in wasm", "Each BAML operation would pay dispatch overhead and every module would carry the interpreter, hurting both speed and size", "Bytecode cannot represent loops", "It would need a garbage collector"],
          answer: 1,
          explain: "The stated priorities were performance and small binaries. Direct wasm is compiled to machine code by the host engine, so the program gets a real optimising compiler for free.",
        },
        dispatch: {
          type: "mc",
          q: "A wasm function compiled this way has three suspension sites. The driver calls it and the saved site number in its frame is 2. What does the function do first?",
          options: ["Runs from its first source statement again", "Executes a <code>br_table</code> that branches to the code after the second suspension site, which reloads the spilled locals", "Asks the engine to restore its previous call stack", "Traps, because a function cannot be called twice"],
          answer: 1,
          explain: "Re-entry is an ordinary call. The dispatch table turns the saved number into a jump to the matching resume site. The engine restores nothing: the function's old locals are gone, and everything it needs is reloaded from the frame.",
        },
        "spill-min": {
          type: "text",
          q: "At a suspension site the emitter saves only some locals to linear memory. Which ones, and why does saving fewer matter?",
          rubric: "Only the locals that are live across the site: those whose current value may still be read after the function resumes. Locals that are dead (never read again, or always overwritten before the next read) and the value being produced by the awaited operation itself need not be saved. This is a liveness analysis over the CFG. Saving fewer matters because every spilled local costs a store before the site and a load after it, on every execution of that path whether or not it actually suspends, plus frame space per task; smaller spill sets make code both smaller and faster. (On the branch, an optimised spill planner reduced program module size by about 37%.) Correctness needs the set to be a superset of the truly live locals.",
        },
      },
    },
    {
      id: "memory",
      title: "Memory layout: native and wasm side by side",
      lede: "The same BAML program needs the same things in both builds: code, constants, call frames, a garbage-collected heap, and somewhere to keep a paused task. This page puts the two layouts next to each other and follows one run through both.",
      html: `
<h2>1. The picture</h2>
<p>You run a native BAML binary. The operating system gives the process a 64-bit address space, which is mostly empty, and the program's parts are placed in it as separate ranges: the code here, a 16 MiB nursery there, a block of task stacks somewhere else. A pointer is an address in that space, and the CPU uses it directly.</p>
<p>You run the same program compiled to WebAssembly. The module gets one array of bytes called linear memory. A pointer is an index into that array. The code, the call stack, and the local variables are not in the array at all: the engine keeps them where the module cannot reach.</p>
${fig(MEM_SIDES, "Left: a native process, low addresses at the top, not to scale. Regions are separate mappings with unmapped gaps between them. Right: a wasm instance. Only the violet column is memory the program can address, and it has no gaps. The grouping of ranges inside linear memory is chosen by the compiler that produced the module; the one shown is the common convention.")}
<p>Now follow one run through both. Each step lights up the regions involved on each side, and the chips and bars show what was added:</p>
${widget("memsides")}
<p>And one field read, at the level of single instructions:</p>
${widget("frames", { id: "field-read" })}

<h2>2. The precise version</h2>
${table([
  ["", "Native build (Cranelift)", "Wasm build"],
  ["What a reference is", "A 64-bit virtual address", "A 32-bit offset into linear memory (on <code>wasm32</code>)"],
  ["Where code lives", "In the same address space, readable, at known addresses", "Inside the engine. Functions are known by index only."],
  ["Return addresses and saved registers", "On the task's stack, in ordinary memory", "On the engine's stack, not addressable"],
  ["Locals", "Registers, or slots in the frame on the task's stack", "Wasm locals, held by the engine. Copied to linear memory when something outside the function must see them."],
  ["How the collector finds references in frames", "Walks each task stack using the frame-pointer chain and stack maps", "Reads the shadow stack and saved task frames in linear memory"],
  ["Where a paused task lives", "Its own stack, left in place (256 KiB usable by default)", "A frame object in linear memory holding the live locals and a state number"],
  ["Getting more memory", "Map a new region anywhere; release pages back to the OS", "<code>memory.grow</code> appends 64 KiB pages at the end; never shrinks"],
  ["Upper limit", "The address space (about 128 TiB of user space on typical 64-bit systems)", "4 GiB for a 32-bit memory"],
  ["An access outside what you own", "A fault if unmapped. Silent corruption if mapped.", "A trap past the end. Corruption of your own data inside. Never the engine or the call stack."],
  ["Stack overflow", "Checked by generated code: frame pointer against a limit", "Detected by the engine, which traps"],
])}
<h3>Terms</h3>
<ul>
  <li><b>Virtual address space.</b> The range of addresses a process may use. The OS maps parts of it to real memory on demand. Unmapped addresses cost nothing and fault when touched.</li>
  <li><b>Mapping.</b> One contiguous range the process asked the OS for (<code>mmap</code> on Unix, <code>VirtualAlloc</code> on Windows), with permissions: read, write, execute.</li>
  <li><b>Linear memory.</b> A wasm instance's single byte array. Its size is a whole number of 64 KiB <b>pages</b>.</li>
  <li><b>Data segment.</b> Bytes stored in the <code>.wasm</code> file that the engine copies into linear memory at a fixed offset when the instance is created. The counterpart of a native binary's read-only data section, except that nothing makes it read-only afterwards.</li>
  <li><b>Shadow stack.</b> A stack that generated code maintains by hand inside linear memory, using a wasm global as its stack pointer. It exists because the real stack is hidden.</li>
  <li><b>Global.</b> A numbered variable owned by the instance, read with <code>global.get</code>. Not part of linear memory.</li>
</ul>
<h3>Why 32-bit offsets matter</h3>
<p>BAML's native values are 16 bytes, and a reference occupies 8 of them. A heap object that holds references is laid out around that size. On <code>wasm32</code> an address is 4 bytes. So object layouts, field offsets, and the tables that describe them differ between the two builds, and anything that hard-codes "a pointer is 8 bytes" has to be found and parameterised. This is a large share of the porting work in the runtime, and it has nothing to do with instructions.</p>
<h3>Why the nursery numbers do not carry over</h3>
<p>The native heap starts by mapping two 16 MiB nursery halves. That is cheap natively because untouched pages of a mapping use no real memory. In wasm, growing linear memory to hold them commits the whole range as far as the module can tell, and the memory can never be given back. Initial sizes for a wasm build therefore have to be chosen much more carefully.</p>

<h2>3. Real code</h2>
<p><b>Example 1: native task stacks.</b> These constants set the left-hand "Task stacks" box. Stacks are slices of one large mapping, so creating a task does not involve the OS:</p>
${code("crates/bex2_scheduler/src/stack.rs", `
/// Stack reserve below \`stack_limit\` for leaf/runtime calls on \`BexTaskStack\`
/// before switching to \`OSWorker.scheduler_sp\` (32 KiB).
pub const RUNTIME_STACK_RESERVE: usize = 32 * 1024;

/// Default usable virtual size for spawned \`BexTask\` stacks (256 KiB).
pub const DEFAULT_TASK_STACK_USABLE: usize = 256 * 1024;

/// Number of [\`BexTaskStack\`] slices carved from one contiguous [\`BexStackArena\`]
/// (\`256 × 256 KiB = 64 MiB\` per single OS VMA).
pub const STACKS_PER_ARENA: usize = 256;

/// Usable virtual size for the root entry \`BexTask\` stack (8 MiB).
pub const MAIN_STACK_USABLE: usize = 8 * 1024 * 1024;`)}
<p>64 MiB of address space for 256 stacks sounds expensive. It is not, because only the pages a task actually touches are backed by real memory. That trick is unavailable inside linear memory, which is one reason the wasm design stores a paused task as a small frame object and not as a stack.</p>
<p><b>Example 2: native heap regions.</b> The sizes behind the nursery, old-space, and large-object boxes come from three files:</p>
${code("crates/bex2_heap/src/heap.rs", `
/// Default initial Nursery semi-space size (16 MiB for production heaps;
/// smaller \`with_initial_size\` values are honored for tests).
pub const INITIAL_SPACE_SIZE: usize = 16 * 1024 * 1024;

/// Default private TLAB refill chunk size (64 KiB).
pub const DEFAULT_TLAB_SIZE: usize = 64 * 1024;`)}
${code("crates/bex2_heap/src/immix.rs", `
/// Log2 of an Immix block size (\`1 << 15 == 32 KiB\`).
pub const IMMIX_BLOCK_SHIFT: usize = 15;

/// Log2 of an Immix line size (\`1 << 7 == 128 B\`).
pub const IMMIX_LINE_SHIFT: usize = 7;`)}
${code("crates/bex2_heap/src/large_object_space.rs", `
/// Objects strictly larger than 8 KiB (1/4 of a 32 KiB Immix block) allocate
/// directly in the non-moving Large Object Space.
pub const LARGE_OBJECT_THRESHOLD: usize = 8 * 1024;`)}
<p><b>Example 3: where the native heap gets its memory.</b> The nursery is described in the source as "a contiguous semi-space backed directly by OS virtual memory", and the rest of the heap as a reservation with pages committed lazily:</p>
${code("crates/bex2_heap/src/va_arena.rs (module comment)", `
//! ... with lazy page commit and physical-page release (\`madvise\` / \`VirtualAlloc\`).
//!
/// A contiguous virtual address reservation backed by \`mmap(PROT_NONE)\` on Unix`)}
<p>Reserve a large range, commit pages when first used, release them when a block empties. None of those three operations exists for linear memory.</p>
<p><b>Example 4: a complete wasm memory layout in 25 lines.</b> This module has static data, a shadow stack, a bump-allocated heap, and growth. It was assembled and run under Node for this page:</p>
${code("hand-written wasm: static data, shadow stack, heap, growth", `
(module
  (memory (export "memory") 2)                    ;; 2 pages = 131,072 bytes
  (data (i32.const 1024) "hello")                 ;; static data, copied in at start-up
  (global $sp   (mut i32) (i32.const 65536))      ;; shadow stack pointer: grows down from 64 KiB
  (global $heap (mut i32) (i32.const 65536))      ;; next free heap byte: grows up from 64 KiB

  ;; Bump allocation. Returns an offset into linear memory, growing it when full.
  (func $alloc (export "alloc") (param $n i32) (result i32)
    (local $p i32)
    (local.set $p (global.get $heap))
    (global.set $heap (i32.add (local.get $p) (local.get $n)))
    (if (i32.gt_u (global.get $heap) (i32.mul (memory.size) (i32.const 65536)))
      (then (drop (memory.grow (i32.const 1)))))  ;; one more 64 KiB page at the end
    (local.get $p))

  ;; Keeps a reference where a collector could find it while a second call runs.
  (func (export "pair") (result i32)
    (local $a i32)
    (local.set $a (call $alloc (i32.const 16)))
    (global.set $sp (i32.sub (global.get $sp) (i32.const 4)))   ;; push one 4-byte slot
    (i32.store (global.get $sp) (local.get $a))                 ;; spill the reference
    (drop (call $alloc (i32.const 65536)))                      ;; may collect and move $a
    (local.set $a (i32.load (global.get $sp)))                  ;; reload: it may have changed
    (global.set $sp (i32.add (global.get $sp) (i32.const 4)))   ;; pop
    (local.get $a))

  (func (export "pages") (result i32) (memory.size)))`)}
<p>Results: <code>pages()</code> returned 2, <code>pair()</code> returned 65536 (the first object's offset), and <code>pages()</code> then returned 3, because the second allocation ran past the end and grew the memory. Reading bytes 1024 to 1028 from JavaScript gave <code>hello</code>. An <code>ArrayBuffer</code> obtained from <code>memory.buffer</code> before the growth had length 0 afterwards: it was detached.</p>
<p>The four lines around the second <code>alloc</code> call are the whole cost of a shadow stack: move the pointer, store, load, move it back. A native build does none of that at run time, because the stack map already says where the reference is.</p>
${note("warn", "What is verified here and what is not", `<p>Everything on the native side is taken from this checkout: the constants, the mapping calls, the pinned register, and the frame-pointer setting. The wasm side describes how WebAssembly works and the convention most compilers follow for arranging linear memory. The exact ranges, sizes, and frame format that BAML's wasm backend uses are on the branch that is not in this checkout, so they are not shown as fact.</p>`)}
${bridge(`<p>A native process is a machine in a data centre: it has a large address range, attaches volumes wherever it likes, and can corrupt its own boot disk. A wasm instance is a process handed one pre-sized, append-only volume and nothing else. Its code and its call stack are on the host's side of the boundary, like the control plane of a managed service: they exist, they run your workload, and no request you can form will address them.</p>`)}
${quiz("where-ret")}
${quiz("ptr-size")}
${quiz("grow")}
${quiz("reload")}
${quiz("paused")}`,
      quizzes: {
        "where-ret": {
          type: "mc",
          q: "A buggy function writes 64 bytes past the end of a local buffer. In which build can this overwrite the function's own return address?",
          options: ["Both", "Only the native build", "Only the wasm build", "Neither"],
          answer: 1,
          explain: "Natively the return address is saved in the frame, in ordinary memory next to the locals. In wasm it is on the engine's stack, and no offset into linear memory refers to it. The wasm write still corrupts something: whatever follows the buffer in linear memory.",
        },
        "ptr-size": {
          type: "mc",
          q: "An object holds three references and nothing else. Ignoring headers and padding, how much smaller is its payload on <code>wasm32</code> than on a 64-bit native build, counting only the addresses?",
          options: ["The same size", "12 bytes smaller: 3 × 4 instead of 3 × 8", "24 bytes smaller", "It is larger, because of bounds checks"],
          answer: 1,
          explain: "A native address is 8 bytes and a wasm32 offset is 4. Bounds checks are performed by the engine and take no space in the object.",
        },
        grow: {
          type: "mc",
          q: "A wasm module's heap is full and a large allocation arrives. Which of these can it do?",
          options: ["Map a new region at a high address, leaving a gap", "Append pages to the end of linear memory with <code>memory.grow</code>", "Return unused pages in the middle to the host", "Ask the engine for a second, separate heap array at any time"],
          answer: 1,
          explain: "Linear memory only grows, only at the end, and only in 64 KiB pages. There are no gaps and no way to give memory back, which is why initial heap sizes that are free natively are costly in wasm.",
        },
        reload: {
          type: "mc",
          q: "In Example 4, after the second call the code reloads <code>$a</code> from the shadow stack instead of using the local it already had. Why?",
          options: ["Wasm locals are cleared by every call", "A moving collector may have relocated the object and updated the slot in linear memory; the local would still hold the old offset", "<code>i32.load</code> is faster than <code>local.get</code>", "The local was needed for the call's argument"],
          answer: 1,
          explain: "The collector can only rewrite what it can see. It sees the shadow-stack slot, not the local, so after any call that might collect, the slot is the up-to-date copy.",
        },
        paused: {
          type: "text",
          q: "Task A is suspended at an <code>await</code> inside a function three calls deep. Describe where task A's state physically is in the native build and in the wasm build, and explain why the wasm build cannot use the native approach.",
          rubric: "Native: task A has its own stack (a slice of a stack arena, 256 KiB usable by default). Its three frames, including saved frame pointers, return addresses and spilled locals, stay in place on that stack; the scheduler saved the callee-saved registers and switched the stack pointer to another stack. Resuming switches sp back. Wasm: the call stack is held by the engine and cannot be addressed, saved, or switched by the module, so the three functions must each save their live locals and a resume-state number into a frame in linear memory and return, unwinding the engine stack back to the scheduler loop; resuming re-calls them and jumps to the saved state. A good answer states (1) native = frames left on the task's own stack plus an sp switch, (2) wasm = live locals copied to linear memory and the functions actually return, (3) the reason is that wasm hides the stack/stack pointer.",
        },
      },
    },
    {
      id: "packaging",
      title: "Linking, the file system, and what works",
      lede: "The native backend borrows the operating system's linker and file system. In a browser there is neither, so the wasm path brings its own. This page follows a program from the pack command to a finished HTTP request.",
      html: `
${BRANCH}
<h2>1. The picture</h2>
<p>When you run <code>baml pack --wasm</code>, two wasm modules exist to begin with. The <b>runtime</b> module was compiled from the Rust <code>bex2_*</code> and <code>std_*</code> crates for the <code>wasm32</code> target. The <b>program</b> module is emitted from your MIR. The program refers to runtime functions by name, the same way <code>module.o</code> did on the native path. A purpose-built linker merges the two and writes two files:</p>
${fig(WASM_LINK, "The same shape as the native build picture, with the system linker replaced by a module linker and the executable replaced by a .wasm file plus a JavaScript loader.")}
<p>Then you run it. This is the whole life of a program that makes one HTTP request, from the command line to exit:</p>
${widget("frames", { id: "wasm-run" })}
<p>Underneath the program, the layers are the native ones with the bottom two replaced:</p>
${fig(layers([
  { t: "BAML program", s: "calls fs.read, http.get, time.sleep as usual", tone: "accent" },
  { t: "Standard library (std_* crates on wasm32)", s: "same Rust code as native wherever possible" },
  { t: "Virtual file system  ·  host fetch  ·  host timers", s: "an in-memory tree of files; HTTP delegated to the host", tone: "violet" },
  { t: "The host: a JS engine", s: "provides only what the loader passes in" },
]), "The same layering as native, with the bottom two layers replaced.")}

<h2>2. The precise version</h2>
${table([
  ["Term", "Meaning"],
  ["<b>Module linker</b>", "A tool that takes several wasm modules and produces one. It is a build-time step. Without it, a host can still connect modules at instantiation by passing one module's exports as another's imports."],
  ["<b>Index space</b>", "Wasm refers to functions, globals, types, and data segments by position in a list: function 0, function 1, and so on. Merging two modules means concatenating the lists and rewriting every index in the second one. This is <b>relocation</b>, on indexes instead of addresses."],
  ["<b>Import resolution</b>", "Matching each import of the program module to the runtime export with the same name, and replacing the import with a direct reference."],
  ["<b>Dead-code elimination (DCE)</b>", "Removing every function and data segment that cannot be reached from the module's exports. \"Dead\" means no execution can ever use it."],
  ["<b>Root</b>", "A starting point for the reachability walk: an export, or the start function."],
  ["<b>Loader</b>", "The <code>.mjs</code> file. JavaScript that reads the <code>.wasm</code>, builds the imports object, instantiates the module, and calls its entry export."],
  ["<b>Host function</b>", "A function implemented outside the module (here in JavaScript) and passed in as an import."],
  ["<b>VFS</b>", "Virtual file system: an implementation of open, read, write, and list that is backed by something other than a disk. Here it is a tree of paths and byte arrays that the host can fill before the program starts."],
])}
<h3>What the linker does, in order</h3>
<ol>
  <li>Combine the two modules' functions, types, and data, and renumber every index.</li>
  <li>Resolve the program's imports to the runtime's exports, turning them into direct calls.</li>
  <li>Starting from the exports, mark every reachable function and data segment and drop the rest.</li>
</ol>
<p>Step 3 is what keeps modules small. Reported from the branch: a hello-world module went from 2.26 MB to 666 KB (253 KB gzipped) as unreachable runtime code and data were removed.</p>
<h3>What gets written</h3>
<p><code>baml pack --wasm</code> writes <code>name.wasm</code>, the merged module, and <code>name.mjs</code>, the loader that instantiates it and provides the host functions the module imports.</p>
<h3>No operating system</h3>
<p>A wasm module can do nothing but compute unless the host hands it functions. So file access goes to the VFS, and HTTP requests are forwarded to the host's <code>fetch</code>. Because the scheduler is a driver loop, waiting for a fetch means the task returns to the driver and is made runnable again when the host's promise resolves.</p>
<h3>Where it stands</h3>
${table([
  ["Area", "State on the branch (reported)"],
  ["End-to-end suite under Node", "100 of 103 programs pass. The other three need WebSockets, a shell, or a user Rust crate, which have no wasm equivalent."],
  ["Native suite after the shared-plan refactor", "103 of 103"],
  ["<code>reflect.Package.compile</code>", "Written, never run on wasm. It needs the compiler itself inside the module, and a way to load the code it emits."],
  ["Recursion depth", "About 1,485 frames for a small function at the default stack size, well below native."],
  ["Out of memory", "Traps instead of raising a BAML panic."],
  ["Performance", "Not yet measured."],
])}

<h2>3. Real code</h2>
<p><b>Example 1: linking two modules by hand.</b> A program module that imports one function, and a runtime module that exports it along with one the program never uses. All three listings were assembled and run.</p>
${code("hand-written wasm: the program module", `
(module                                   ;; the program module, emitted from your MIR
  (import "rt" "alloc" (func $alloc (param i32) (result i32)))   ;; function index 0
  (func $main (export "run") (result i32)                        ;; function index 1
    (call $alloc (i32.const 32))))`)}
${code("hand-written wasm: the runtime module", `
(module                                   ;; the runtime module, compiled from Rust
  (memory (export "memory") 1)
  (global $cursor (mut i32) (i32.const 1024))
  (func $alloc (export "alloc") (param $size i32) (result i32)   ;; function index 0
    (local $p i32)
    (local.set $p (global.get $cursor))
    (global.set $cursor (i32.add (global.get $cursor) (local.get $size)))
    (local.get $p))
  (func $http_get (export "http_get") (result i32)               ;; function index 1
    (i32.const 0)))`)}
<p>Without a linker, the host can connect them when it instantiates. This is linking at load time:</p>
${code("JavaScript: connecting two modules at instantiation", `
const rt   = (await WebAssembly.instantiate(runtimeBytes)).instance;
const prog = (await WebAssembly.instantiate(programBytes, {
  rt: { alloc: rt.exports.alloc },       // one module's export becomes the other's import
})).instance;
console.log(prog.exports.run(), prog.exports.run());   // 1024 1056`)}
<p>It works, but both files ship whole, including <code>http_get</code>, and every call to <code>alloc</code> crosses a module boundary. A build-time linker produces this instead:</p>
${code("hand-written wasm: what a linker would produce from the two", `
(module
  (memory (export "memory") 1)
  (global $cursor (mut i32) (i32.const 1024))
  (func $alloc (param $size i32) (result i32)                    ;; function index 0
    (local $p i32)
    (local.set $p (global.get $cursor))
    (global.set $cursor (i32.add (global.get $cursor) (local.get $size)))
    (local.get $p))
  (func $main (export "run") (result i32)                        ;; function index 1
    (call $alloc (i32.const 32))))        ;; a direct call; the import is gone`)}
<p>Three things changed. The import disappeared and the call became direct. <code>$main</code> kept index 1 only by coincidence: in the program module index 0 was the import, here it is <code>$alloc</code>. And <code>http_get</code> is gone, along with the <code>alloc</code> export that only the program needed. The merged file is 85 bytes; the two inputs were 153 bytes together. The merged module returned the same <code>1024 1056</code>.</p>
<p><b>Example 2: dead-code elimination at scale.</b> The same walk on a module with more in it:</p>
${widget("frames", { id: "wasm-dce" })}
<p><b>Example 3: what the program module imports.</b> On the native path, the names generated code refers to are Rust functions marked <code>#[no_mangle]</code>, which keeps the symbol name exactly as written. The wasm program module imports runtime functions by name in the same way. This one is from this checkout:</p>
${code("crates/bex2_runtime/src/alloc_abi.rs", `
/// Allocates a string (\`SmallStringObject\` if \`<= 29\` bytes, \`StringObject\` backed
/// by \`SharedStr\` otherwise) from a UTF-8 \`(ptr, len)\` byte slice.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc_string(
    worker: *mut OSWorker,
    ptr: *const u8,
    len: usize,
    out: *mut Value,
) {`)}
<p>Compiled for <code>wasm32</code>, a pointer is an <code>i32</code> address in linear memory, so this signature becomes four <code>i32</code> parameters. In this checkout the runtime crates are not yet set up for that target. Each of them says so in its manifest:</p>
${code("crates/bex2_runtime/Cargo.toml (the same two lines are in every bex2_* crate)", `
[package.metadata.ci]
wasm_support = false`)}
<p><b>Example 4: a VFS that already exists.</b> BAML's browser playground predates the wasm backend and already runs the compiler in a browser with no disk. Its file system is a JavaScript object the page passes in. This is the interface, from this checkout:</p>
${code("crates/bridge_wasm/src/wasm_vfs.rs", `
//! [\`WasmVfs\`] is the JS object the host hands to
//! [\`crate::BamlWasmRuntime::create\`] — an in-memory or origin-private file
//! system living on the JS side. Calls into it are synchronous by contract:
//! the runtime is single-threaded and the server's discovery jobs run inline
//! on the executor, so there is nothing to await into.
...
#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(typescript_type = r#"{
        readDir: (path: string) => string[];
        readDirEntries: (path: string) => WasmVfsDirEntry[];
        createDir: (path: string) => void;
        exists: (path: string) => boolean;
        readFile: (path: string) => Uint8Array;
        writeFile: (path: string, data: Uint8Array) => void;
        ...
    }"#)]
    pub type WasmVfs;`)}
<p>The <code>extern "C"</code> block is the Rust side of an import: "these functions exist, the host supplies them". Whether the wasm backend's VFS reuses this interface or defines its own is not something this checkout can show.</p>
${note("key", "Why runtime compilation is more natural here than in native", `<p>A native binary would need a JIT to run freshly compiled code. (A <b>JIT</b>, just-in-time compiler, generates machine code while the program runs and jumps into it.) A wasm host can instantiate a new module at any time. So <code>reflect.Package.compile</code> on wasm can run the compiler inside the module, emit a new program module, and ask the host to load it next to the first one, sharing the same memory. That is also the first step towards the compiler compiling itself, which is the last page of this tour.</p>`)}
${bridge(`<p>The VFS is dependency injection for the operating system. BAML's standard library already goes through a <code>SysOps</code> interface, which is how the existing browser playground (<code>sys_wasm</code>, <code>bridge_wasm</code>) works. The wasm backend plugs a different implementation into the same socket. The module linker is a bundler: it does for wasm modules what esbuild or Rollup does for ES modules, including the tree shaking. And the loader's imports object is the service's list of injected clients.</p>`)}
${quiz("merge")}
${quiz("renumber")}
${quiz("return-to-js")}
${quiz("vfs")}`,
      quizzes: {
        merge: {
          type: "mc",
          q: "What does the wasm module linker do that most reduces the size of the output?",
          options: ["Compresses the file with gzip", "Starts from the exports and removes every function and data segment that nothing reachable refers to", "Renames functions to shorter names", "Removes the runtime entirely"],
          answer: 1,
          explain: "It is the same reachability idea as <code>--gc-sections</code> and as the garbage collector, applied to code at build time.",
        },
        renumber: {
          type: "mc",
          q: "The linker removes function number 3 from a merged module. A surviving function contains <code>call 5</code>. What must happen to that instruction?",
          options: ["Nothing: wasm calls functions by name", "It must be rewritten to <code>call 4</code>, because every function after the removed one moved down by one", "It must become a <code>call_indirect</code>", "It must be removed as well"],
          answer: 1,
          explain: "Wasm identifies functions by their position in the module's function list. Deleting or merging changes positions, so the linker rewrites each reference. Native linkers do the same job with addresses and call it relocation.",
        },
        "return-to-js": {
          type: "mc",
          q: "A task in a wasm module running in a browser is waiting for <code>fetch</code>, and no other task is runnable. What must the module's driver loop do?",
          options: ["Spin in a loop until the response arrives", "Block the thread with a sleep", "Return out of the exported function to JavaScript, so the event loop can run and the promise can resolve; the callback then calls back into the module", "Trap"],
          answer: 2,
          explain: "JavaScript on one thread runs one thing at a time. While wasm code is on the stack, no promise callback can run, so spinning would wait forever. Because every task's state is in linear memory and nothing is on the wasm stack, returning to the host loses nothing.",
        },
        vfs: {
          type: "text",
          q: "A BAML program compiled to wasm calls <code>fs.read(\"config.json\")</code> while running in a browser. Describe what has to exist for that call to return the file's contents.",
          rubric: "A wasm module has no ambient access to an operating system; it can only call functions the host provides. So the standard library's file operations on wasm32 must be implemented against a virtual file system: an in-memory tree of paths to bytes living in the module's linear memory (or backed by host callbacks). Something must populate it before the read: the loader (.mjs) or the embedding page mounts files into the VFS (from fetched assets, bundled data, or user input). The read then resolves the path in the VFS and copies the bytes into a BAML string or byte array on the GC heap. If the data must come from the host asynchronously, the task suspends in the driver loop and is resumed when the host promise resolves. The program's own code is unchanged because std goes through an abstraction (SysOps) with a different implementation on wasm.",
        },
      },
    },
  ],
};

export const wider = {
  id: "wider",
  title: "Wider view",
  summary: "SIMD, what \"zero C\" claims, and how a compiler comes to compile itself.",
  pages: [
    {
      id: "simd",
      title: "SIMD",
      lede: "Single instruction, multiple data: one CPU instruction that works on 16 or 32 bytes at a time. It is why tools like ripgrep feel instant. This page builds the idea from one register up to the search routines those tools use.",
      html: `
<h2>1. The picture</h2>
<p>You run a search for one character in a large file. The obvious program looks at byte 0, then byte 1, then byte 2. Each step is a load, a compare, and a branch. The CPU can do better because it has a second set of registers that are wider than the ordinary ones.</p>
<p>A <b>register</b> is a storage cell inside the CPU that instructions operate on directly. General-purpose registers hold 64 bits. <b>Vector registers</b> hold 128 bits or more, and the CPU has instructions that treat one as a row of equal-sized slots called <b>lanes</b>. The same 128 bits can be divided in several ways:</p>
${fig(LANES, "One 128-bit register. The instruction, not the register, decides the lane width: a byte compare uses the top row, a 32-bit add uses the third.")}
<p>An instruction on a vector register does the same operation in every lane at once. "Compare these 16 bytes with those 16 bytes" is one instruction with 16 results. Run both loops side by side:</p>
${widget("simd")}
<p>Now the vector loop in slow motion, for the chunk that contains the match:</p>
${widget("frames", { id: "simd-cmp" })}

<h2>2. The precise version</h2>
${table([
  ["Term", "Meaning"],
  ["<b>SIMD</b>", "Single instruction, multiple data. Any instruction that applies one operation to several values packed in one register."],
  ["<b>Scalar</b>", "The opposite: one value per instruction."],
  ["<b>Lane</b>", "One of the equal-sized slots in a vector register. Lanes do not interact: there is no carry from one to the next."],
  ["<b>Splat</b> (broadcast)", "Fill every lane with the same value."],
  ["<b>Mask</b>", "The result of a comparison. First as a vector, with each lane all ones or all zeros. Then, after a <b>movemask</b> or <b>bitmask</b> instruction, as an ordinary integer with one bit per lane."],
  ["<b>Trailing zeros</b>", "The number of zero bits below the lowest set bit of an integer. Applied to a mask it gives the index of the first matching lane."],
  ["<b>Intrinsic</b>", "A function that the compiler replaces with one specific machine instruction instead of a call. <code>_mm_cmpeq_epi8</code> in Rust or C becomes the single instruction <code>pcmpeqb</code>."],
  ["<b>Instruction set extension</b>", "A named group of instructions that a CPU may or may not have: SSE2, AVX2, NEON. Code that uses one must only run on CPUs that have it."],
  ["<b>Prefilter</b>", "A cheap test that finds positions where a match is possible, so that the expensive matcher runs only there."],
  ["<b>Auto-vectorisation</b>", "The compiler turning a scalar loop into SIMD by itself. It works for simple loops over arrays. A search loop that exits early at a position that depends on the data is a hard case, which is why search routines are written with intrinsics."],
])}
<p>The four steps of the routine are the same on every CPU. Only the instruction names differ:</p>
${table([
  ["Step", "x86-64 (SSE2)", "arm64 (NEON)", "wasm (simd128)"],
  ["Register size", "128 bits, <code>xmm0</code>–<code>xmm15</code>", "128 bits, <code>v0</code>–<code>v31</code>", "the <code>v128</code> value type"],
  ["Load 16 bytes", "<code>_mm_loadu_si128</code>", "<code>vld1q_u8</code>", "<code>v128.load</code>"],
  ["Splat a byte", "<code>_mm_set1_epi8</code>", "<code>vdupq_n_u8</code>", "<code>i8x16.splat</code>"],
  ["Compare lanes", "<code>_mm_cmpeq_epi8</code>", "<code>vceqq_u8</code>", "<code>i8x16.eq</code>"],
  ["Vector to bit mask", "<code>_mm_movemask_epi8</code>", "no single instruction; a narrowing shift gives 4 bits per lane", "<code>i8x16.bitmask</code>"],
  ["First set bit", "<code>trailing_zeros</code>", "<code>trailing_zeros / 4</code>", "<code>i32.ctz</code>"],
])}
<p>x86-64 also has AVX2, with 256-bit registers and 32 byte lanes. SSE2 is guaranteed on every x86-64 CPU and NEON on every arm64 CPU, so those two need no run-time check. AVX2 does.</p>

<h2>3. Real code: the same search three ways</h2>
<p>All three find the first occurrence of a byte. The Rust listings were compiled while writing this page: the SSE2 version was compiled and tested against the scalar one for all 256 byte values, the NEON and wasm versions were compiled for <code>aarch64</code> and <code>wasm32</code> but not run. They are teaching code, not from the BAML repository.</p>
<p><b>Version 1: scalar.</b></p>
${code("Rust", `
pub fn find_scalar(hay: &[u8], needle: u8) -> Option<usize> {
    for i in 0..hay.len() {
        if hay[i] == needle {        // one load, one compare, one branch per byte
            return Some(i);
        }
    }
    None
}`)}
<p><b>Version 2: intrinsics.</b> Rust exposes each CPU's instructions as functions in <code>core::arch</code>. Calling them requires <code>unsafe</code>, because the compiler cannot check that the pointer is valid for 16 bytes.</p>
${code("Rust, x86-64 SSE2", `
pub fn find_sse2(hay: &[u8], needle: u8) -> Option<usize> {
    use core::arch::x86_64::*;
    let mut i = 0;
    // SAFETY: SSE2 is part of the x86-64 baseline, and each load reads
    // hay[i..i + 16], which the loop condition keeps in bounds.
    unsafe {
        let n16 = _mm_set1_epi8(needle as i8);                 // splat
        while i + 16 <= hay.len() {
            let chunk = _mm_loadu_si128(hay.as_ptr().add(i) as *const __m128i);
            let eq = _mm_cmpeq_epi8(chunk, n16);               // 0xFF or 0x00 per lane
            let mask = _mm_movemask_epi8(eq) as u32;           // one bit per lane
            if mask != 0 {
                return Some(i + mask.trailing_zeros() as usize);
            }
            i += 16;
        }
    }
    hay[i..].iter().position(|&b| b == needle).map(|p| i + p)  // the last 0..15 bytes
}`)}
<p>The arm64 version is a second, separate function. The loop is the same. The mask step differs because NEON has no movemask:</p>
${code("Rust, arm64 NEON (the loop body)", `
            let chunk = vld1q_u8(hay.as_ptr().add(i));
            let eq = vceqq_u8(chunk, n16);                     // 0xFF or 0x00 per lane
            // NEON has no movemask. Shift each 16-bit pair right by 4 and keep
            // the low byte: the result is 64 bits, 4 bits per lane.
            let nibbles = vshrn_n_u16::<4>(vreinterpretq_u16_u8(eq));
            let mask = vget_lane_u64::<0>(vreinterpret_u64_u8(nibbles));
            if mask != 0 {
                return Some(i + (mask.trailing_zeros() / 4) as usize);
            }`)}
<p><b>Version 3: wasm simd128.</b> The same routine as a wasm function. This one was assembled and run: on the widget's haystack it returns 35 for <code>z</code>, and -1 for a byte that is not there.</p>
${code("hand-written wasm, using the simd128 instructions", `
(module
  (memory (export "memory") 1)
  ;; Index of the first byte equal to $needle in memory[$ptr .. $ptr+$len), or -1.
  ;; $len must be a multiple of 16 here; a real routine also handles the tail.
  (func (export "find") (param $ptr i32) (param $len i32) (param $needle i32) (result i32)
    (local $i i32) (local $mask i32) (local $n16 v128)
    (local.set $n16 (i8x16.splat (local.get $needle)))           ;; 16 copies of the needle
    (block $done
      (loop $next
        (br_if $done (i32.ge_u (local.get $i) (local.get $len)))
        (local.set $mask
          (i8x16.bitmask                                         ;; 16 lanes -> 16 bits
            (i8x16.eq                                            ;; 16 compares at once
              (v128.load (i32.add (local.get $ptr) (local.get $i)))
              (local.get $n16))))
        (if (local.get $mask)
          (then (return (i32.add (local.get $i) (i32.ctz (local.get $mask))))))
        (local.set $i (i32.add (local.get $i) (i32.const 16)))
        (br $next)))
    (i32.const -1)))`)}
<p>Three targets, three spellings of one algorithm. That duplication is the practical cost of SIMD, and it is what the next section's language question is about.</p>

<h2>4. From one byte to a whole pattern</h2>
<p>Searching for a string or a regex uses the byte routine as a <b>prefilter</b>. The simplest prefilter looks for one byte of the pattern. A better one looks for two bytes at their known distance apart:</p>
${widget("frames", { id: "simd-pair" })}
<p>This is the "packed pair" technique from Rust's <code>memchr</code> crate. The bgrep page you linked shows this routine written in the Blood language: its prefilter looks for two bytes of the search string, ANDs the two masks, and only then runs the real comparison on each surviving candidate. Rare byte pairs make the candidate list tiny, so the regex engine proper rarely runs.</p>
<h3>Many patterns at once: Teddy</h3>
<p>With several search strings (say <code>GET</code>, <code>POST</code>, <code>PUT</code>), one compare per string per chunk would be slow. <b>Teddy</b> tests all of them with two table lookups. The idea:</p>
<ol>
  <li>Sort the patterns into at most 8 <b>buckets</b>. Each bucket gets one bit of a byte. Here: bucket 0 (bit <code>01</code>) holds <code>GET</code>; bucket 1 (bit <code>10</code>) holds <code>POST</code> and <code>PUT</code>.</li>
  <li>Split every byte value into two 4-bit halves, called <b>nibbles</b>. <code>G</code> is <code>0x47</code>: high nibble 4, low nibble 7. <code>P</code> is <code>0x50</code>: high 5, low 0.</li>
  <li>Build two 16-entry tables. <code>lo[n]</code> has a bucket's bit set if some pattern in that bucket starts with a byte whose low nibble is <code>n</code>. <code>hi[n]</code> is the same for the high nibble.</li>
  <li>For each haystack byte, look up both tables and AND the results. A bit that survives means "a pattern in this bucket could start here".</li>
</ol>
${table([
  ["Tables for GET / POST, PUT", "Entry", "Value (bucket bits)"],
  ["<code>lo</code>", "<code>lo[7]</code> (from G = 0x4<b>7</b>)", "<code>01</code>"],
  ["<code>lo</code>", "<code>lo[0]</code> (from P = 0x5<b>0</b>)", "<code>10</code>"],
  ["<code>hi</code>", "<code>hi[4]</code> (from G = 0x<b>4</b>7)", "<code>01</code>"],
  ["<code>hi</code>", "<code>hi[5]</code> (from P = 0x<b>5</b>0)", "<code>10</code>"],
  ["both", "every other entry", "<code>00</code>"],
])}
${table([
  ["Haystack byte", "<code>lo[low nibble]</code>", "<code>hi[high nibble]</code>", "AND", "Meaning"],
  ["<code>G</code> = 0x47", "<code>lo[7]</code> = 01", "<code>hi[4]</code> = 01", "01", "candidate for bucket 0: check <code>GET</code> here"],
  ["<code>P</code> = 0x50", "<code>lo[0]</code> = 10", "<code>hi[5]</code> = 10", "10", "candidate for bucket 1: check <code>POST</code> and <code>PUT</code> here"],
  ["<code>W</code> = 0x57", "<code>lo[7]</code> = 01", "<code>hi[5]</code> = 10", "00", "no pattern starts with W: skip"],
  ["<code>@</code> = 0x40", "<code>lo[0]</code> = 10", "<code>hi[4]</code> = 01", "00", "skip"],
  ["<code>e</code> = 0x65", "<code>lo[5]</code> = 00", "<code>hi[6]</code> = 00", "00", "skip"],
])}
<p>The reason for nibbles is that a 16-entry table fits in one vector register, and CPUs have an instruction that does 16 such lookups at once, using each lane of one register as an index into another (<code>pshufb</code> on x86, <code>tbl</code> on arm64, <code>i8x16.swizzle</code> in wasm). So the whole table above is evaluated for 16 haystack bytes with two shuffles and one AND. Real Teddy repeats this for the second and third byte of each pattern and ANDs those in too, which removes most false candidates. Like the packed pair, it only nominates positions. A normal comparison confirms each one.</p>

<h2>5. Why the language matters</h2>
<p>SIMD instructions differ per CPU. The usual approach, which the bgrep page attributes to <code>memchr</code>, is one hand-written backend per instruction set (SSE2, AVX2, NEON, simd128), each in <code>unsafe</code> code, chosen by a CPU check at run time. Blood's claim is that one portable routine written against <code>std.simd</code> is lowered by the compiler to NEON, AVX2, or wasm simd128, and that the bounds of every 16-byte load are proven from the loop condition, so no <code>unsafe</code> is needed.</p>
<p>For a compiler, that means three things have to exist: vector types in the IR (Cranelift has them, such as <code>i8x16</code>), instruction selection rules that map vector operations to each CPU's instructions, and a way for the language to expose them.</p>
${note("warn", "Where BAML is", `<p>BAML's Cranelift backend emits no SIMD today; the lowering never creates a vector type. What was checked: a search of <code>crates/baml_cranelift/src</code> for the vector type names (<code>I8X16</code> and the other lane shapes), <code>splat</code>, lane insert and extract, and the word "simd" finds nothing. The only Cranelift value types the crate names are <code>I8</code>, <code>I16</code>, <code>I32</code>, <code>I64</code>, <code>I128</code>, and <code>F64</code>.</p>
<p>Its 128-bit values are a different thing: one scalar header-plus-payload pair. There is one place a vector <em>register</em> can appear. On x86-64 the backend turns AVX off by default, and a test shows that turning it on makes 128-bit atomic loads and stores use <code>vmovdqa</code>, which moves the 16 bytes through an <code>xmm</code> register. That uses the register as a 128-bit container. No lane arithmetic is involved.</p>
${code("crates/baml_cranelift/src/codegen.rs", `
    // Enable \`cmpxchg16b\` on x86_64 so Cranelift natively lowers 128-bit atomic
    // \`Value\` slot operations (\`atomic_load.i128\`, \`atomic_store.i128\`, \`atomic_cas.i128\`).
    // Default \`has_avx = false\` (portable baseline regardless of build host,
    // \`NB-73\`); callers/tests may opt in explicitly via \`isa_overrides\`.`)}
<p>SIMD does appear inside the Rust runtime wherever Rust's own libraries use it. <code>Cargo.lock</code> contains the <code>memchr</code> crate, pulled in by <code>regex</code> and <code>serde_json</code> among others. The bgrep numbers are the vendor's own measurements and are best read as claims.</p>`)}
${bridge(`<p>SIMD is batching at the instruction level. The reasoning is the one you apply to network round trips: the per-operation overhead dominates, so do sixteen per trip. A prefilter is a Bloom filter in front of a database: it answers "definitely not" cheaply and "maybe" for the rest, and only the maybes pay for the real lookup. The per-CPU intrinsics problem is the one browsers gave you before a common API existed: the same feature, three vendor spellings, and a feature check at run time.</p>`)}
${quiz("lanes")}
${quiz("mask")}
${quiz("pair")}
${quiz("prefilter")}`,
      quizzes: {
        lanes: {
          type: "mc",
          q: "A 128-bit register holds 16 byte lanes. A lane-wise byte addition adds <code>0xFF + 0x01</code> in lane 3. What happens to lane 4?",
          options: ["It receives the carry and increases by one", "Nothing: lanes are independent, so lane 3 wraps to <code>0x00</code> and lane 4 is unaffected", "The CPU traps", "The whole register becomes zero"],
          answer: 1,
          explain: "A lane-wise operation is sixteen separate small operations that happen to share a register. That independence is the difference between a 16-lane byte add and one 128-bit integer add.",
        },
        mask: {
          type: "mc",
          q: "After a 16-byte compare, the routine turns the result into a 16-bit mask and counts trailing zeros. What does that count give you?",
          options: ["The number of matches in the chunk", "The index within the chunk of the first matching byte", "The length of the haystack", "Whether the CPU supports SIMD"],
          answer: 1,
          explain: "Bit <em>k</em> of the mask is set if byte <em>k</em> matched. The number of zero bits below the lowest set bit is that byte's index.",
        },
        pair: {
          type: "mc",
          q: "A packed-pair prefilter for the needle <code>lazy</code> uses <code>l</code> at offset 0 and <code>z</code> at offset 2. It reports a candidate at position 40. What is known for certain?",
          options: ["<code>lazy</code> occurs at position 40", "Byte 40 is <code>l</code> and byte 42 is <code>z</code>; the other two bytes still have to be checked", "<code>lazy</code> does not occur anywhere before position 40", "Bytes 40 to 43 contain <code>l</code> and <code>z</code> in some order"],
          answer: 1,
          explain: "The prefilter proves exactly what it tested. A candidate can be a false positive such as <code>luzo</code>. What it guarantees is the other direction: a position it did not report cannot be a match.",
          hints: { 2: "Close, but that depends on the search having scanned from the start. The question is what the candidate itself tells you." },
        },
        prefilter: {
          type: "text",
          q: "A grep tool runs a SIMD \"prefilter\" before its regex engine. What is the prefilter doing, and why does it make the whole search faster even though it cannot decide matches by itself?",
          rubric: "The prefilter scans the raw bytes with a very cheap vectorised test for something any match must contain, such as one or two literal bytes from the pattern at fixed offsets (packed pair) or any of several literal prefixes (Teddy). It produces candidate positions, with false positives allowed but no false negatives. The expensive regex engine (an automaton, far slower per byte) is then run only at those candidates. Because most of a typical input contains no candidate, almost all bytes are processed at SIMD speed of 16 to 32 bytes per instruction and the regex engine runs on a tiny fraction. Choosing rare bytes for the prefilter reduces false candidates further.",
        },
      },
    },
    {
      id: "zero-c",
      title: "What \"zero C\" means",
      lede: "The phrase on the bgrep page is a statement about dependencies. A finished binary is assembled from several sources, and C can enter through four different doors. This page shows each door in a BAML binary and how to check any binary yourself.",
      html: `
<h2>1. The picture</h2>
<p>The page says bgrep is written "end to end in safe Blood: zero <code>unsafe</code>, zero C dependencies, zero PCRE2", and that the binary "links only libSystem". The comparison it draws is with tools that link C libraries such as PCRE2 for regex or zlib and zstd for decompression.</p>
<p>To read a claim like that, start from what is in an executable file and what it needs around it. This is a native BAML binary that makes an HTTPS request:</p>
${fig(layers([
  { t: "Your program", s: "BAML source, compiled by Cranelift. No C.", tone: "good" },
  { t: "Runtime and standard library", s: "Rust: bex2_* and std_* crates, copied in by the linker. No C.", tone: "good" },
  { t: "TLS cryptography (only if HTTPS or WebSockets are reachable)", s: "aws-lc: C and assembly, compiled into std_http / std_ws", tone: "warn" },
  { t: "The C library: libc on Linux, libSystem on macOS", s: "not in the file; loaded when the process starts", tone: "warn" },
  { t: "The kernel", s: "reached by system calls, almost always through the C library" },
]), "Green contains no C. Orange is C. The top three layers are inside the executable file. The bottom two are not.")}
<p>Follow the build and one write to see where each piece enters:</p>
${widget("frames", { id: "c-origins" })}

<h2>2. The precise version</h2>
${table([
  ["Term", "Meaning"],
  ["<b>libc</b>", "The C standard library that ships with the operating system: <code>malloc</code>, <code>printf</code>, and thin wrappers around system calls such as <code>write</code> and <code>mmap</code>. On Linux it is usually glibc or musl. On macOS it is part of <b>libSystem</b>."],
  ["<b>Syscall</b> (system call)", "A request from a program to the kernel, made with a special CPU instruction. Opening files, sending on sockets, and mapping memory are all system calls."],
  ["<b>FFI</b>", "Foreign function interface: calling a function written in another language. In practice it means declaring the function's C signature and using the C calling convention from the binary page."],
  ["<b>Static linking</b>", "Copying a library's machine code into the executable at build time."],
  ["<b>Dynamic linking</b>", "Recording only the library's name in the executable. The operating system's loader finds and maps the library each time the program starts."],
  ["<b>Linker driver</b>", "The <code>cc</code> command when it is given object files instead of C source. It compiles nothing and runs the system linker (<code>ld</code>) with the platform's default libraries and start-up files."],
  ["<b><code>-sys</code> crate</b>", "A Rust package whose job is to build and expose a C library. Its build script runs a C compiler. The name is a convention: <code>aws-lc-sys</code>, <code>openssl-sys</code>."],
])}
<h3>Four layers where C can appear</h3>
${table([
  ["Layer", "Question", "bgrep's claim", "BAML native today"],
  ["Application source", "Is any of the program written in C?", "No", "No: BAML source"],
  ["Libraries linked in", "Does it link C libraries for its features?", "No: regex, walker, and gzip/zstd decoding are in Blood", "Mostly no. The runtime is Rust with no C files. The exception is TLS: <code>std_http</code> and <code>std_ws</code> use <code>rustls</code> with <code>aws-lc</code>, which is C and assembly."],
  ["System interface", "How does it reach the kernel?", "Through libSystem on macOS, which is the system's C library", "Through libc. The runtime crates depend on the <code>libc</code> crate, and the link line adds <code>-lm -lpthread -ldl</code>."],
  ["Toolchain", "Is a C toolchain needed to build?", "Not stated on the page", "Yes: <code>baml pack --native</code> invokes <code>cc</code> as the linker driver."],
])}
<p>So "zero C" on that page covers the first two rows. It says nothing about the Blood compiler or its runtime, and the binary still talks to the operating system through the platform's C library, as nearly every program on macOS must.</p>

<h2>3. Real code: each door, in this repository</h2>
<p><b>Door 1: a dependency that is C.</b> The HTTP standard library asks its TLS library to use <code>aws_lc_rs</code> for cryptography:</p>
${code("crates/std_http/Cargo.toml", `
rustls = { workspace = true, features = [ "aws_lc_rs", "std", "tls12" ] }`)}
<p>The lock file records what that pulls in. <code>aws-lc-rs</code> is a Rust wrapper. <code>aws-lc-sys</code> is the C library, and its own dependencies are the tools that build C:</p>
${code("Cargo.lock", `
[[package]]
name = "aws-lc-rs"
version = "1.18.2"
dependencies = [
 "aws-lc-sys",
 "zeroize",
]

[[package]]
name = "aws-lc-sys"
version = "0.46.0"
dependencies = [
 "cc",
 "cmake",
 "dunce",
 "fs_extra",
 "pkg-config",
]`)}
<p><code>cc</code> is a Rust package that finds and runs the machine's C compiler from a build script. <code>cmake</code> does the same for CMake projects. A package that depends on either is compiling C or assembly. In this workspace's lock file the packages that depend on <code>cc</code> include <code>aws-lc-sys</code>, <code>ring</code>, <code>openssl-sys</code>, <code>libmimalloc-sys</code>, and <code>libsqlite3-sys</code>. That list covers every tool in the workspace, not only what ends up in a packed program. The same line as above appears in <code>crates/std_ws/Cargo.toml</code>.</p>
<p><b>Door 2: the system interface.</b> The runtime declares a dependency on the <code>libc</code> crate, on Unix only:</p>
${code("crates/bex2_runtime/Cargo.toml", `
[target.'cfg(unix)'.dependencies]
libc = { workspace = true }`)}
<p>The <code>libc</code> crate contains no C. It is a list of FFI declarations that let Rust call the functions in the system's C library. This is one such call, where the scheduler asks the kernel for memory for a task stack:</p>
${code("crates/bex2_scheduler/src/stack.rs", `
            // SAFETY: Anonymous private read/write mapping with a page-aligned size.
            let mapped = unsafe {
                libc::mmap(
                    ptr::null_mut(),
                    total_size,
                    libc::PROT_READ | libc::PROT_WRITE,
                    flags,
                    -1,
                    0,
                )
            };`)}
<p><code>libc::mmap</code> is a call to the C function <code>mmap</code> in libc or libSystem, which performs the system call. The C here was written by the operating system vendor and is not in the BAML binary.</p>
<p><b>Door 3: the toolchain.</b> This is where <code>baml pack --native</code> links. The program it runs is <code>cc</code> unless overridden (the file reads <code>BAML_CC</code> and <code>CC</code> from the environment):</p>
${code("crates/baml_cli/src/native_link.rs (macOS branch, abridged)", `
    if is_apple_darwin(target_triple) {
        let (program, extra_args) = linker_override
            .map(parse_linker_command)
            .unwrap_or_else(|| (OsString::from("cc"), Vec::new()));
        let mut cmd = Command::new(&program);
        ...
        cmd.arg(&safe_runtime)
            .arg("-o")
            .arg(&safe_out)
            .arg("-Wl,-dead_strip");
        if needs_io_runtime {
            cmd.args([
                "-framework",
                "Security",
                "-framework",
                "CoreFoundation",
                "-framework",
                "SystemConfiguration",
            ]);
        }`)}
${code("crates/baml_cli/src/native_link.rs (Linux branch, abridged)", `
        cmd.arg("-o").arg(&safe_out).args([
            "-Wl,--gc-sections",
            "-Wl,--strip-debug",
            "-lm",
            "-lpthread",
            "-ldl",
        ]);`)}
<p><code>-lm</code>, <code>-lpthread</code>, and <code>-ldl</code> name parts of the C library: maths, threads, and dynamic loading. <code>-Wl,</code> passes an option through <code>cc</code> to the linker. On macOS the three frameworks are added only when the program uses the I/O runtime.</p>
<p><b>A fourth example: the compiler is not its output.</b> The <code>baml</code> command-line tool itself uses a C memory allocator. That is a fact about the tool, in the Toolchain row. It does not put C into the programs it packs.</p>
${code("crates/baml_cli/src/main.rs", `
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;`)}

<h2>4. Check a binary yourself</h2>
<p>These are commands to run on a binary you have. No output is shown here because it depends on your machine and your program.</p>
${table([
  ["Question", "macOS", "Linux"],
  ["Which dynamic libraries does it load?", "<code>otool -L ./my_program</code>", "<code>ldd ./my_program</code><br>or <code>readelf -d ./my_program | grep NEEDED</code>"],
  ["Which functions does it expect from them?", "<code>nm -u ./my_program</code>", "<code>nm -u ./my_program</code><br>or <code>nm -D --undefined-only ./my_program</code>"],
  ["Is a particular library's code inside it?", "<code>nm ./my_program | grep -i aws_lc</code>", "<code>nm ./my_program | grep -i aws_lc</code>"],
  ["Which C-building packages could a Rust project pull in?", "<code>cargo tree -i cc</code>", "<code>cargo tree -i cc</code>"],
])}
<p>How to read the results. The first row answers "links only libSystem": on macOS, a binary for which <code>otool -L</code> lists only <code>/usr/lib/libSystem.B.dylib</code> loads nothing else. The second row lists <b>undefined symbols</b>, names the file uses but does not contain, which is the exact set of C-library functions it calls. The third row searches the file's own symbol table and stops working if the binary was fully stripped of symbols. None of these can tell you what language a statically linked function was written in. For that you need the build's dependency list, which is the fourth row.</p>
<p>The test described in the linking module does the third check automatically: it packs a compute-only program and asserts that no TLS symbols are present.</p>

<h2>5. Why people care, and what it would take for BAML</h2>
<ul>
  <li><b>Memory safety.</b> A dependency written in C is outside the safe language's guarantees. A bug in it is a bug in your program.</li>
  <li><b>Building and cross-compiling.</b> C dependencies need a C compiler, headers, and often CMake for each target. A pure dependency tree builds with one tool.</li>
  <li><b>Static linking and size.</b> Fewer dynamic libraries to find at start-up, and the dead-stripping from the linking module can see through everything.</li>
  <li><b>Whole-program optimisation.</b> The compiler cannot inline across a language boundary.</li>
</ul>
<p>A pure-compute BAML binary is already free of C in the first two rows: the test from the linking module shows the TLS stack is left out when unreachable. Going further would mean a TLS implementation with no C, and a built-in linker so <code>cc</code> is not needed. The wasm backend is the one place BAML already has both: its module linker is its own, and a wasm module has no libc underneath it, only the host's imports.</p>
${bridge(`<p>This is supply-chain analysis for one executable. "Zero C dependencies" is like "no native addons" for a Node package: a statement about what is in <code>node_modules</code>, which is useful and checkable, and which says nothing about Node itself being C++ or about the operating system underneath. <code>otool -L</code> and <code>ldd</code> are the binary's <code>npm ls</code> for dynamic libraries. Static linking is bundling. The C library is the platform API you cannot opt out of, like the DOM in a browser.</p>`)}
${quiz("claim")}
${quiz("where-c")}
${quiz("libc-crate")}
${quiz("check")}`,
      quizzes: {
        claim: {
          type: "mc",
          q: "A tool's page says the binary has \"zero C\" and \"links only libSystem\". Which statement is consistent with both?",
          options: ["The binary makes no use of any C code at any level", "The program and the libraries compiled into it contain no C, and it calls the operating system through the platform's standard C library", "The compiler that built it was not written in C", "The program cannot be run on Linux"],
          answer: 1,
          explain: "libSystem is macOS's C library. The claim is about the application's source and its bundled dependencies, which is the part the authors control.",
        },
        "where-c": {
          type: "mc",
          q: "A BAML program calls <code>http.get</code> on an <code>https://</code> URL and is packed natively. Where does C machine code end up <em>inside</em> the executable file?",
          options: ["Nowhere: BAML and its runtime are Rust", "In the TLS cryptography library (<code>aws-lc</code>) that <code>std_http</code> links, which was compiled from C and assembly when BAML was built", "In <code>module.o</code>, because Cranelift emits C", "In libc, which the linker copies into the file"],
          answer: 1,
          explain: "<code>std_http</code> configures <code>rustls</code> with the <code>aws_lc_rs</code> feature, and <code>aws-lc-sys</code> builds C with <code>cc</code> and <code>cmake</code>. libc is C too, but it is linked dynamically: its code is not in the file.",
          hints: { 3: "libc is linked dynamically. The file records its name, not its code." },
        },
        "libc-crate": {
          type: "mc",
          q: "<code>bex2_runtime</code> depends on the Rust package named <code>libc</code>. What does that package contribute to the binary?",
          options: ["A copy of the C standard library, compiled from C source", "Declarations only: the signatures of the system C library's functions, so Rust code can call them", "A C compiler", "Nothing; it is used only in tests"],
          answer: 1,
          explain: "The crate is FFI bindings. The functions themselves live in the operating system's libc or libSystem and are found by the dynamic loader at start-up.",
        },
        check: {
          type: "text",
          q: "Someone hands you a macOS executable and says it has \"no C dependencies\". Which commands would you run, what would each tell you, and what can they not tell you?",
          rubric: "otool -L lists the dynamic libraries the executable loads; seeing only /usr/lib/libSystem.B.dylib supports 'links only libSystem' (on Linux: ldd or readelf -d for NEEDED entries). nm -u lists undefined symbols, i.e. the functions the binary expects from those dynamic libraries (write, mmap, pthread_create...), which shows it uses the system C library as its system interface. nm without -u (plus grep for known library prefixes such as aws_lc, pcre2, ZSTD_, deflate) searches the symbols defined inside the file for statically linked C libraries; this fails if the binary is stripped. Limits: none of these reveal what language a statically linked function was written in, since machine code carries no language tag; a stripped binary hides names; and they say nothing about the compiler or toolchain used to build it. To settle the claim you need the build's dependency list (for Rust, cargo tree -i cc or looking for -sys crates). A good answer also notes that libSystem itself is C, so the claim is about the program and its bundled libraries.",
        },
      },
    },
    {
      id: "bootstrap",
      title: "Bootstrapping and self-hosting",
      lede: "A self-hosted compiler is written in the language it compiles. Getting there, and staying buildable afterwards, is a problem with a neat wasm-shaped answer.",
      html: `
<h2>1. The picture</h2>
<p>Suppose the BAML compiler were rewritten in BAML. To turn that source into a program you can run, you need a BAML compiler. That is the thing you were trying to build. Every self-hosted language has solved this loop, and they all solve it the same way: start with a compiler written in some other language, and use it once.</p>
${fig(flow([{ t: "compiler-0", s: "other language", tone: "muted" }, { t: "compiler-1", s: "built by 0", tone: "accent" }, { t: "compiler-2", s: "built by 1", tone: "accent" }, { t: "compiler-3", s: "built by 2", tone: "accent" }, { t: "2 = 3 ?", s: "fixed point", tone: "good" }], { w: 132 }), "Each arrow means \"compiles the source of\". Boxes 1, 2, and 3 are all built from the same source text, by different compilers.")}
${widget("frames", { id: "bootstrap" })}

<h2>2. The precise version</h2>
${table([
  ["Term", "Meaning"],
  ["<b>Self-hosting</b>", "A compiler whose source is written in the language it compiles."],
  ["<b>Bootstrapping</b>", "The procedure for building a self-hosted compiler starting from something that is not itself."],
  ["<b>Seed</b> (bootstrap compiler)", "The pre-existing compiler binary the procedure starts from."],
  ["<b>Fixed point</b>", "The state where the compiler, compiling its own source, produces a byte-for-byte copy of itself. Feeding the output back in changes nothing."],
  ["<b>Deterministic build</b>", "A build whose output depends only on its input source. Without it the fixed-point comparison fails for reasons that are not bugs, such as embedded timestamps or hash-map iteration order."],
  ["<b>Cross-compilation</b>", "Running a compiler on one platform to produce a binary for another. It is the usual way to get the first compiler binary onto a new CPU or operating system."],
])}
${table([
  ["Stage", "Its source is written in", "It is built by", "What it tells you"],
  ["0", "an existing language (for BAML today: Rust)", "that language's compiler (<code>rustc</code>)", "The language exists. It is not self-hosted."],
  ["1", "the language itself", "stage 0", "The language is expressive enough to write its own compiler."],
  ["2", "the same source as stage 1", "stage 1", "The self-written compiler can compile a large real program correctly enough to run."],
  ["3", "the same source again", "stage 2", "If stage 3 equals stage 2 byte for byte, the compiler reproduces itself: the fixed point."],
])}
<p>Why compare 2 and 3 instead of 1 and 2? Stages 1 and 2 are <em>expected</em> to differ as files. They have the same source and should behave the same, but stage 1's machine code was generated by the stage 0 compiler and stage 2's by the new one, and two compilers do not emit identical code. Stages 2 and 3 were both generated by compilers built from the new source, so any difference is a bug or a non-deterministic build.</p>
${note("key", "Numbering differs between projects", `<p>The stage numbers above match the animation. Real projects shift them. In the Rust project, "stage0" means the downloaded pre-built compiler, "stage1" is the current source built by it, and "stage2" is the current source built by stage1. The idea is the same; check each project's definition before comparing.</p>`)}

<h2>3. Real examples</h2>
<p><b>Go.</b> Through Go 1.4 the Go compiler was written in C. For Go 1.5, released in 2015, the compiler and runtime were converted to Go, largely by a translation tool written for the purpose, and C was removed from the toolchain. From then on, building Go from source needs an existing Go installation. For years the documented seed was Go 1.4 itself, the last version a C compiler could build. Go chose the "keep an old version buildable" approach to the seed problem.</p>
<p><b>Rust.</b> The first Rust compiler was written in OCaml. Once the Rust-written compiler could build itself, the OCaml one was retired. Today the build script in the Rust repository downloads a pre-built compiler from the previous release series as its seed, then builds the current source with it, then builds the current source again with the result. Rust chose "download a binary of the previous version".</p>
<p><b>Zig.</b> The Zig compiler was first written in C++ and then rewritten in Zig. To drop the C++ version without depending on downloaded binaries, the project commits a WebAssembly build of the compiler to its repository. Building from source starts from that file and a C compiler. Step through the chain:</p>
${widget("frames", { id: "seed" })}
<p><b>TypeScript.</b> You have used a self-hosted compiler for years: <code>tsc</code> was written in TypeScript from its first public release. Its repository keeps a "last known good" build of the compiler, as JavaScript, which compiles the current source. JavaScript engines are everywhere, so that seed is already platform-independent, which is the property the wasm seed gives a language that compiles to machine code.</p>
<p><b>BAML.</b> BAML is at stage 0. This checkout has 111 packages under <code>crates/</code> and each is a Rust package with a <code>Cargo.toml</code>. The parser, type checker, MIR, and Cranelift backend are Rust source. Parts of the standard library are written in BAML (the <code>.baml</code> files under <code>crates/baml_builtins2</code>), but nothing in the compiler is. Self-hosting is not a current plan in the repository.</p>

<h2>4. Why languages do it</h2>
<ul>
  <li>The compiler is a large, demanding program. Writing it in the language is the best test the language will get.</li>
  <li>The people who work on the compiler use the language every day, and feel its problems first.</li>
  <li>Improvements compound: a better optimiser makes the compiler itself faster.</li>
</ul>
<h2>5. Why wasm first</h2>
<p>The lasting cost of self-hosting is the seed: to build version N you need a binary of version N-1, for your platform. Three ways to handle that:</p>
${table([
  ["Approach", "Cost", "Who does it"],
  ["Keep the original compiler (in Rust, C++, …) working forever", "Two compilers to maintain, and the old one must accept the whole current language.", "Go kept its last C-built release as the seed"],
  ["Download a prebuilt native binary of the previous version", "One binary per platform, and you must trust opaque binaries. A new platform has nothing to download.", "Rust"],
  ["Commit one <code>compiler.wasm</code> as the seed", "One file for every platform. Needs only a small program that can run or translate wasm, written in portable C.", "Zig"],
])}
<p>A wasm seed is also deterministic and sandboxed, which helps with reproducible builds.</p>
<h3>What this means for BAML</h3>
<p>The pieces of this tour line up along that road:</p>
<ol>
  <li><b>A wasm backend</b>, so BAML code can run anywhere a wasm engine does.</li>
  <li><b><code>reflect.Package.compile</code> on wasm</b>, which needs the compiler running <em>inside</em> a wasm module and producing new modules. At that point the (Rust) compiler has been compiled to wasm and is driving itself there.</li>
  <li><b>Compiler components written in BAML</b>, compiled by the existing compiler: stage 1.</li>
  <li><b>The fixed-point check</b>: the BAML-written compiler compiles itself and the output matches.</li>
</ol>
${note("warn", "The trust problem", `<p>A compiler binary can contain behaviour that is absent from its source and that it copies into every compiler it builds. This is Ken Thompson's "Reflections on Trusting Trust". A self-hosted compiler has no independent second opinion unless you keep one, which is one argument for a small, auditable seed and for reproducible builds that different parties can compare.</p>`)}
${bridge(`<p>Bootstrapping is the cold-start problem. A cluster whose control plane runs on the cluster needs some way to come up from nothing; so does a compiler that needs itself. The wasm seed is a golden image small and portable enough to keep in version control. The fixed-point check is an idempotence test: applying the deploy a second time must change nothing.</p>`)}
${quiz("stages")}
${quiz("stage0")}
${quiz("fixed")}
${quiz("seed")}`,
      quizzes: {
        stages: {
          type: "order",
          q: "Put the steps of bootstrapping a self-hosted compiler in order.",
          items: ["Write the first compiler in an existing language", "Rewrite the compiler in the new language", "Build the rewritten compiler using the first compiler", "Use that build to compile its own source", "Rebuild once more and check the two outputs are identical"],
          explain: "The final step is the fixed-point check: a compiler that reproduces itself exactly.",
        },
        stage0: {
          type: "mc",
          q: "The BAML compiler is written in Rust and built by <code>rustc</code>. Some of BAML's standard library is written in BAML. Is BAML self-hosted?",
          options: ["Yes, because part of the project is written in BAML", "No: self-hosting is about the compiler's own source, and that is Rust, so BAML is at stage 0", "Yes, because <code>rustc</code> is self-hosted", "It cannot be determined"],
          answer: 1,
          explain: "A standard library written in the language is normal at every stage. The question is which compiler you need in order to build the compiler. For BAML the answer is <code>rustc</code>.",
        },
        fixed: {
          type: "mc",
          q: "Stage 2 and stage 3 of a self-hosted compiler are built from the same source but are not byte-identical. What does that tell you?",
          options: ["Nothing, this is expected", "The compiler miscompiles itself or its output is not deterministic", "The source has a syntax error", "The machine is too slow"],
          answer: 1,
          explain: "Stage 2 was built by stage 1; stage 3 by stage 2. If stages 1 and 2 behave identically, their outputs are identical. A difference means stage 1 and stage 2 differ in behaviour, or something such as hash-map ordering or timestamps leaks into the output.",
        },
        seed: {
          type: "text",
          q: "Explain why a self-hosted language might commit a <code>compiler.wasm</code> file to its repository, and what a newcomer's machine needs in order to build the compiler from source.",
          rubric: "A self-hosted compiler needs a previous compiler binary to build itself. Instead of maintaining a second implementation in another language, or distributing a trusted native seed binary per platform, the project compiles its compiler to WebAssembly once and commits that single platform-independent file. A new machine then needs only a way to run wasm: a small interpreter (or wasm-to-C translation) that can be built with a basic C compiler or is otherwise easy to port. The seed runs slowly but only once: it compiles the compiler's source to a native compiler for the host, which then rebuilds itself at full speed (and can be checked for a fixed point). Benefits: one seed for all platforms, deterministic and sandboxed, easy bring-up on new targets. Zig is the well-known example.",
        },
      },
    },
  ],
};

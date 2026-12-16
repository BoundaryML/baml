// Step-through frames for the wasm pages and the wider-view pages. Each entry: { title, frames: [{ title, note, html }] }.
import { esc } from "../js/h.js";
import { pre, two, kv, qrow } from "./kit.js";

// ---- small local building blocks -------------------------------------------------------------

// Three panels side by side.
const three = (t1, h1, t2, h2, t3, h3) =>
  `<div class="split" style="grid-template-columns:minmax(0,1.6fr) minmax(0,0.8fr) minmax(0,0.8fr)">${[[t1, h1], [t2, h2], [t3, h3]]
    .map(([t, h]) => `<div class="panel"><h6>${esc(t)}</h6>${h}</div>`)
    .join("")}</div>`;

// The wasm operand stack. Items are listed bottom first; the newest value is drawn on top.
const stack = (items) =>
  items.length
    ? `<div class="stack" style="min-height:96px">${items.map((v) => `<div>${esc(v)}</div>`).join("")}</div>`
    : `<div class="memempty" style="min-height:68px">empty</div>`;

// A row of sixteen byte cells. `marks` maps a cell index to "hit" | "cur" | "seen".
const row = (label, cells, marks = {}) =>
  `<div class="w-label">${label}</div><div class="cells" style="margin-bottom:8px">${cells
    .map((c, i) => `<div class="cell ${marks[i] || ""}">${esc(c === " " ? "␣" : c)}</div>`)
    .join("")}</div>`;
const mark = (idx, cls) => Object.fromEntries(idx.map((i) => [i, cls]));
const chars = (s) => [...s];
const para = (html) => `<p style="margin:0;font-size:14px;line-height:1.55">${html}</p>`;

// ---- wasm-loop: sum_to(2) on the stack machine --------------------------------------------------

const LOOP = `
(block $exit
  (loop $top
    local.get $i
    local.get $n
    i64.gt_s          ;; i > n ?
    br_if $exit       ;; then leave
    local.get $total
    local.get $i
    i64.add
    local.set $total  ;; total += i
    local.get $i
    i64.const 1
    i64.add
    local.set $i      ;; i += 1
    br $top))         ;; again
local.get $total      ;; result`;
const loopFrame = (on, st, locals, chg) => three("Instructions", pre(LOOP, on), "Operand stack", stack(st), "Locals", kv(locals, chg));

// ---- wasm-mem: one load and one store ----------------------------------------------------------

const MEMOP = `
local.get $addr   ;; for the store
local.get $addr   ;; for the load
i32.load          ;; read 4 bytes
i32.const 1
i32.add
i32.store         ;; write 4 bytes`;
const hex = (bytes) => bytes.map((b) => b.toString(16).toUpperCase().padStart(2, "0"));
const memRow = (bytes, marks) =>
  row("linear memory, bytes 16 to 31 (hex)", hex(bytes.concat(Array(12).fill(0))), marks);
const memFrame = (on, st, bytes, marks) =>
  `${two("Instructions", pre(MEMOP, on), "Operand stack", stack(st))}<div style="margin-top:12px">${memRow(bytes, marks)}</div>`;

// ---- wasm-structure: from a block graph to block / loop / br ------------------------------------

const MIR_LOOP = `
bb0:  _2 = const 0
      _3 = const 1
      goto -> bb1
bb1:  _4 = _3 <= _1
      branch _4 -> [bb2, bb3]
bb2:  _2 = _2 + _3
      _3 = _3 + 1
      goto -> bb1
bb3:  _0 = copy _2
      return`;

// ---- wasm-resume: two awaits through the dispatch table ----------------------------------------

const RESUME = `
(func $two_awaits (param $task i32) (result i32)
  (block $site2
    (block $site1
      (block $start
        (br_table $start $site1 $site2 (i32.load (local.get $task))))
      ;; site 0: a fresh call
      (local.set $id (i64.const 42))
      (i64.store offset=8 (local.get $task) (local.get $id))
      (i32.store (local.get $task) (i32.const 1))
      (call $start_fetch (local.get $task))
      (return (i32.const 1)))      ;; SUSPENDED
    ;; site 1: after the first await
    (local.set $id (i64.load offset=8 (local.get $task)))
    (local.set $sum (i64.add (local.get $id) (i64.load offset=16 (local.get $task))))
    (i64.store offset=8 (local.get $task) (local.get $sum))
    (i32.store (local.get $task) (i32.const 2))
    (call $start_fetch (local.get $task))
    (return (i32.const 1)))        ;; SUSPENDED
  ;; site 2: after the second await
  (local.set $sum (i64.load offset=8 (local.get $task)))
  (i64.store offset=16 (local.get $task)
    (i64.add (local.get $sum) (i64.load offset=16 (local.get $task))))
  (i32.const 0))                   ;; DONE`;
const resumeFrame = (on, frame, chg, side) =>
  `<div class="panel"><h6>The function (hand-written wasm)</h6>${pre(RESUME, on).replace('<ol class="lines"', '<ol class="lines" style="font-size:11.5px;line-height:1.55"')}</div><div style="margin-top:10px">${two("Task frame in linear memory", kv(frame, chg), "Who is on the wasm call stack", side)}</div>`;

// ---- simd-cmp / simd-pair ----------------------------------------------------------------------

const CHUNK = chars(" lazy dog and st"); // bytes 32..47 of the widget's default haystack
const EQ = CHUNK.map((c) => (c === "z" ? "FF" : "00"));
const BITS = CHUNK.map((c) => (c === "z" ? "1" : "0"));

const PA = chars("a small lazy dog"); // haystack bytes 0..15
const PB = chars("small lazy dog o"); // haystack bytes 2..17
const pa = PA.map((c) => (c === "l" ? "1" : "0"));
const pb = PB.map((c) => (c === "z" ? "1" : "0"));
const pand = pa.map((b, i) => (b === "1" && pb[i] === "1" ? "1" : "0"));
const ones = (bits) => bits.map((b, i) => (b === "1" ? i : -1)).filter((i) => i >= 0);

export const FRAMES_WIDE = {
  "wasm-loop": {
    title: "sum_to(2) running on the wasm stack machine",
    frames: [
      { title: "Before the first instruction", note: "A wasm function has two kinds of storage. <b>Locals</b> are named slots that last for the whole call (parameters are locals too). The <b>operand stack</b> holds values between instructions. It starts empty and must hold exactly the result when the function ends. Here <code>n = 2</code>, and <code>i</code> was set to 1 before the loop.", html: loopFrame([], [], { "$n": "2", "$total": "0", "$i": "1" }) },
      { title: "Two pushes", note: "<code>local.get</code> copies a local onto the stack. Nothing is consumed. After these two instructions the stack holds <code>i</code> below <code>n</code>.", html: loopFrame([2, 3], ["1", "2"], { "$n": "2", "$total": "0", "$i": "1" }) },
      { title: "Compare: two values in, one out", note: "<code>i64.gt_s</code> (greater than, signed) pops two values and pushes one: 1 for true, 0 for false. Every operator works this way. There is no \"where is my input\" to decide, which is why a wasm backend needs no register allocator.", html: loopFrame([4], ["0  (1 > 2 is false)"], { "$n": "2", "$total": "0", "$i": "1" }) },
      { title: "br_if pops the condition", note: "<code>br_if $exit</code> pops one value. If it is non-zero, control jumps to the <em>end</em> of the block labelled <code>$exit</code>. It was 0, so execution continues with the next instruction.", html: loopFrame([5], [], { "$n": "2", "$total": "0", "$i": "1" }) },
      { title: "The loop body", note: "Push <code>total</code>, push <code>i</code>, add, and <code>local.set</code> pops the sum into <code>$total</code>. Four instructions for one line of source. The engine's compiler will turn them into one machine <code>add</code>.", html: loopFrame([6, 7, 8, 9], [], { "$n": "2", "$total": "1", "$i": "1" }, "$total") },
      { title: "Increment i", note: "The same pattern: push, push, add, set.", html: loopFrame([10, 11, 12, 13], [], { "$n": "2", "$total": "1", "$i": "2" }, "$i") },
      { title: "br to a loop label goes backwards", note: "<code>br $top</code> names a <code>loop</code>, so it jumps to the loop's <em>start</em>. This is the only backward jump wasm has. A branch to a <code>block</code> label always goes forward, to the block's end.", html: loopFrame([14, 1], [], { "$n": "2", "$total": "1", "$i": "2" }) },
      { title: "Second time round", note: "<code>2 &gt; 2</code> is false, so the body runs again: <code>total</code> becomes 3 and <code>i</code> becomes 3.", html: loopFrame([2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13], [], { "$n": "2", "$total": "3", "$i": "3" }, "$total") },
      { title: "Third test: leave the loop", note: "<code>3 &gt; 2</code> pushes 1. <code>br_if $exit</code> pops it, leaving the stack empty again, and this time takes the branch: control moves to just after the closing bracket of <code>(block $exit</code>.", html: loopFrame([4, 5, 0], [], { "$n": "2", "$total": "3", "$i": "3" }) },
      { title: "The result is what is left on the stack", note: "<code>local.get $total</code> pushes 3 and the function ends. The validator checked before the program ran that exactly one <code>i64</code> would be here on every path. Run under Node, <code>sum_to(2n)</code> returns <code>3n</code> and <code>sum_to(100n)</code> returns <code>5050n</code>.", html: loopFrame([15], ["3"], { "$n": "2", "$total": "3", "$i": "3" }) },
    ],
  },

  "wasm-mem": {
    title: "One load and one store on linear memory",
    frames: [
      { title: "Memory is one array of bytes", note: "<b>Linear memory</b> is a single resizable byte array that belongs to the module instance. An address is an index into it, stored as a plain <code>i32</code>. There are no pointer types. The four bytes at address 16 currently hold the integer 255. <code>$addr</code> is 16.", html: memFrame([], [], [0xff, 0, 0, 0], mark([0, 1, 2, 3], "cur")) },
      { title: "Push the address twice", note: "The store at the end needs the address underneath the value, so the address is pushed first and then pushed again for the load.", html: memFrame([0, 1], ["16", "16"], [0xff, 0, 0, 0], mark([0, 1, 2, 3], "cur")) },
      { title: "i32.load", note: "Pops an address and pushes the 4 bytes found there as one integer. Wasm is <b>little-endian</b>: the first byte is the least significant. <code>FF 00 00 00</code> is 255.", html: memFrame([2], ["16", "255"], [0xff, 0, 0, 0], mark([0, 1, 2, 3], "hit")) },
      { title: "Add one", note: "Ordinary stack arithmetic. 255 + 1 = 256.", html: memFrame([3, 4], ["16", "256"], [0xff, 0, 0, 0], mark([0, 1, 2, 3], "cur")) },
      { title: "i32.store", note: "Pops the value, pops the address, and writes 4 bytes. 256 is <code>0x00000100</code>, so the bytes become <code>00 01 00 00</code>. The carry moved into the second byte.", html: memFrame([5], [], [0, 1, 0, 0], mark([0, 1, 2, 3], "hit")) },
      { title: "Out of bounds is a trap", note: "A memory of one page is 65,536 bytes. A 4-byte load at address 65,534 would read past the end. The engine checks every access, and a failed check is a <b>trap</b>: execution of the module stops at once and the host gets an error. Run under Node, this throws <code>RuntimeError: memory access out of bounds</code>. No neighbouring data is read or damaged.", html: two("The access", pre(`i32.const 65534\ni32.load          ;; needs bytes 65534..65537`, [1]), "The memory", kv({ "size": "1 page = 65,536 bytes", "last valid byte": "65,535", "result": "trap" }, "result")) },
      { title: "What is not in linear memory", note: "Locals, the operand stack, return addresses, and the code itself are kept by the engine somewhere the module cannot address. A stray store can corrupt your own data. It cannot overwrite a return address, because no address reaches one. That is the sandbox, and it is also why the garbage collector cannot find references held in locals.", html: two("Addressable by wasm code", kv({ "linear memory": "yes, every byte", "globals": "by index only" }), "Not addressable", kv({ "locals": "by index, own function only", "operand stack": "no", "return addresses": "no", "other functions' locals": "no", "machine code": "no" })) },
    ],
  },

  "field-read": {
    title: "Reading one field: p.age",
    frames: [
      { title: "The object, twice", note: "The same object in both builds: a header and two fields. Natively it sits at a 64-bit virtual address. In wasm it sits at an offset from the start of linear memory. The field <code>age</code> is 16 bytes in on the native side. (Offsets here are illustrative: the wasm layout is smaller because references are 4 bytes.)", html: two("Native", kv({ "p (in x0)": "0x00007f3a4c012040", "+0  header": "type User", "+8  name": "→ 0x00007f3a4c012080", "+16 age": "36" }), "Wasm", kv({ "p (local $p)": "0x00012040", "+0  header": "type User", "+4  name": "→ 0x00012060", "+8  age": "36" })) },
      { title: "Native: one instruction", note: "<code>ldr</code> (load register) adds 16 to the address in <code>x0</code> and reads 8 bytes from there into <code>x1</code>. The address is used as it is. The processor's memory-management unit translates it to physical memory using tables the OS set up, and that translation is the only check there is: if the page is not mapped, the process receives a fault.", html: two("arm64", pre(`ldr x1, [x0, #16]      ; x1 = memory[x0 + 16]`, [0]), "What happened", kv({ "address used": "0x00007f3a4c012050", "checked by": "the CPU's page tables", "if unmapped": "fault (SIGSEGV)", "if mapped but wrong": "reads it anyway" }, "address used")) },
      { title: "Wasm: what the module says", note: "The module pushes the offset and executes <code>i64.load</code> with a constant extra offset. It names no base address, because it does not know one. The rule it relies on: the effective offset must lie inside linear memory, or the instance traps.", html: two("wasm", pre(`local.get $p\ni64.load offset=8      ;; push memory[$p + 8]`, [1]), "What the module knows", kv({ "$p": "0x00012040", "effective offset": "0x00012048", "base of linear memory": "unknown to the module", "memory size": "readable with memory.size" }, "effective offset")) },
      { title: "Wasm: what the engine turns it into", note: "The engine compiled that load to native code. It keeps the base address of linear memory in a register and adds the 32-bit offset to it. A naive engine would compare the offset with the memory size first. On 64-bit hosts, engines usually avoid the compare: they reserve far more address space than the memory can ever use and leave everything past the end unmapped, so an out-of-range offset lands on an unmapped page and the resulting fault is turned into a trap.", html: two("arm64 the engine might emit (illustrative)", pre(`; x28 = base of linear memory, w0 = $p\nadd  x9, x28, w0, uxtw   ; base + zero-extended offset\nldr  x1, [x9, #8]        ; the actual read`, [1, 2]), "What happened", kv({ "base": "0x000070a000000000", "offset": "0x00012040", "address used": "0x000070a000012048", "largest reachable": "base + 4 GiB + small constant" }, "address used")) },
      { title: "The same read, compared", note: "Both end in one native load. The wasm version costs an extra add and a register permanently holding the base. What it buys: the offset is 32 bits, so no value the module can compute reaches outside the reserved range. The native version has no such fence. That fence is the reason a browser can run a wasm module it has never seen.", html: two("Native", kv({ "instructions": "1", "address width": "64 bits", "can reach": "anything mapped in the process", "wrong address": "fault, or silent corruption" }), "Wasm", kv({ "instructions": "1 or 2 after compilation", "address width": "32 bits + hidden base", "can reach": "its own linear memory only", "wrong address": "trap, or corruption of its own data" })) },
    ],
  },

  "wasm-structure": {
    title: "Structuring: block graph to block / loop / br",
    frames: [
      { title: "The input is a graph", note: "This is the <code>sum_to</code> loop as MIR blocks (written by hand, one statement per line; <code>_1</code> is <code>n</code>, <code>_2</code> is <code>total</code>, <code>_3</code> is <code>i</code>). Each block ends by naming the blocks it can go to. Nothing says which blocks form a loop. Wasm will not accept this: it has no instruction that means \"go to block 1\".", html: two("MIR blocks", pre(MIR_LOOP, []), "Edges", kv({ "bb0 → bb1": "forward", "bb1 → bb2": "forward", "bb1 → bb3": "forward", "bb2 → bb1": "backward" }, "bb2 → bb1")) },
      { title: "Find the loop header", note: "Block A <b>dominates</b> block B when every path from the entry to B passes through A. <code>bb1</code> dominates <code>bb2</code>, because the only way into the body is through the test. An edge that points at a dominator is a <b>back edge</b>, and its target is a <b>loop header</b>. So <code>bb1</code> heads a loop that contains <code>bb1</code> and <code>bb2</code>.", html: two("MIR blocks", pre(MIR_LOOP, [3, 4, 5, 6, 7]), "Facts", kv({ "bb1 dominates bb2": "yes", "back edge": "bb2 → bb1", "loop header": "bb1", "loop body": "bb1, bb2" }, "loop header")) },
      { title: "Wrap the loop in loop", note: "Emit a wasm <code>loop</code> around the loop's blocks, in order. A branch to a loop label jumps to its start, so the back edge becomes <code>br $bb1</code>.", html: two("MIR blocks", pre(MIR_LOOP, [7]), "Wasm so far", pre(`(loop $bb1\n  ;; bb1 code\n  ;; bb2 code\n  (br $bb1))        ;; bb2 -> bb1`, [0, 3])) },
      { title: "Wrap forward targets in block", note: "<code>bb1 → bb3</code> leaves the loop. A branch to a <code>block</code> label jumps to the block's end, so open a <code>block</code> that ends exactly where <code>bb3</code>'s code begins. The exit edge becomes a conditional branch to it. The condition is inverted because the branch is taken when <code>i &lt;= n</code> is false.", html: two("MIR blocks", pre(MIR_LOOP, [4, 8, 9]), "Wasm so far", pre(`(block $bb3\n  (loop $bb1\n    ;; bb1 code\n    (br_if $bb3 (i32.eqz (local.get $4)))   ;; bb1 -> bb3\n    ;; bb2 code\n    (br $bb1)))\n;; bb3 code`, [0, 3, 6])) },
      { title: "Fall-through edges cost nothing", note: "<code>bb0 → bb1</code> and <code>bb1 → bb2</code> go to the block that comes next in the output. No instruction is needed: execution simply continues.", html: two("MIR blocks", pre(MIR_LOOP, [2, 4]), "Wasm", pre(`;; bb0 code\n(block $bb3\n  (loop $bb1\n    ;; bb1 code\n    (br_if $bb3 (i32.eqz (local.get $4)))\n    ;; bb2 code\n    (br $bb1)))\n;; bb3 code`, [0, 3, 5])) },
      { title: "Every edge is accounted for", note: "Four edges in, three kinds of output: fall through, branch outward to a <code>block</code>, branch backward to a <code>loop</code>. The same three cases handle <code>if</code>/<code>else</code>, <code>break</code>, <code>continue</code>, and <code>match</code>.", html: two("Edge", kv({ "bb0 → bb1": "fall through", "bb1 → bb2": "fall through", "bb1 → bb3": "br_if to a block label", "bb2 → bb1": "br to a loop label" }), "Wasm", pre(`;; bb0 code\n(block $bb3\n  (loop $bb1\n    ;; bb1 code\n    (br_if $bb3 (i32.eqz (local.get $4)))\n    ;; bb2 code\n    (br $bb1)))\n;; bb3 code`, [])) },
      { title: "When it cannot be done", note: "If a loop can be entered at two different blocks, neither dominates the other and there is no single place to put <code>loop</code>. Such a graph is <b>irreducible</b>. <code>while</code>, <code>for</code>, <code>break</code>, and <code>continue</code> never produce one, and BAML's MIR crate has a check (<code>reducible.rs</code>) that the optimiser did not create one either.", html: two("Reducible: one way in", pre(`bb0 -> bb1\nbb1 -> bb2\nbb2 -> bb1      ;; bb1 dominates bb2`, [2]), "Irreducible: two ways in", pre(`bb0 -> bb1\nbb0 -> bb2      ;; a second entrance\nbb1 -> bb2\nbb2 -> bb1      ;; which one is the header?`, [1, 3])) },
    ],
  },

  "wasm-resume": {
    title: "One function, two awaits, three calls",
    frames: [
      { title: "The set-up", note: "This function waits for two host operations and adds their results to 42. It is hand-written to show the technique; the branch's emitter output is not available here. The task's frame is 24 bytes of linear memory: a site number, one spill slot, and a place where the host writes each result. This exact module was run under Node with a ten-line driver loop; the values in the following frames are the ones it printed.", html: resumeFrame([], { "+0  resume site": "0", "+8  spill slot 0": "0", "+16 awaited result": "0" }, "", kv({ "driver loop": "about to call" })) },
      { title: "Call 1: dispatch on site 0", note: "<code>br_table</code> pops an index and branches to the label at that position in its list. Index 0 is <code>$start</code>, the innermost block, so control lands right after it: the normal beginning of the function.", html: resumeFrame([4, 5, 6], { "+0  resume site": "0", "+8  spill slot 0": "0", "+16 awaited result": "0" }, "+0  resume site", kv({ "driver loop": "waiting for a return", "two_awaits": "running" })) },
      { title: "Call 1: spill, record, return", note: "<code>id</code> is needed after the wait, so it is <b>spilled</b>: copied from a wasm local into the frame. The site number 1 is stored, the host is asked to start the operation, and the function <em>returns</em> the value 1, meaning suspended. Its wasm locals are gone. Everything it needs is in the frame.", html: resumeFrame([7, 8, 9, 10], { "+0  resume site": "1", "+8  spill slot 0": "42   (id)", "+16 awaited result": "0" }, "+8  spill slot 0", kv({ "driver loop": "free to run other tasks", "two_awaits": "(returned)" })) },
      { title: "The host finishes the first operation", note: "Some time later the host writes the result, 100, into the frame and marks the task runnable. No wasm code of this task ran in between.", html: resumeFrame([], { "+0  resume site": "1", "+8  spill slot 0": "42   (id)", "+16 awaited result": "100" }, "+16 awaited result", kv({ "driver loop": "picks this task again" })) },
      { title: "Call 2: dispatch on site 1", note: "The driver calls the same function with the same argument. This time <code>br_table</code> reads 1 and branches to <code>$site1</code>, which ends just before the code that follows the first await. The first instruction there reloads <code>id</code> from the frame. This is a <b>resume site</b>.", html: resumeFrame([4, 11, 12], { "+0  resume site": "1", "+8  spill slot 0": "42   (id)", "+16 awaited result": "100" }, "+0  resume site", kv({ "driver loop": "waiting for a return", "two_awaits": "running, at site 1" })) },
      { title: "Call 2: a different spill set", note: "<code>sum = 42 + 100</code>. After this point <code>id</code> is never read again, so it is not saved. <code>sum</code> is, and it reuses slot 0. Choosing what to save at each site is spill planning. The function records site 2 and returns suspended again.", html: resumeFrame([13, 14, 15, 16, 17], { "+0  resume site": "2", "+8  spill slot 0": "142  (sum)", "+16 awaited result": "100" }, "+8  spill slot 0", kv({ "driver loop": "free to run other tasks", "two_awaits": "(returned)" })) },
      { title: "Call 3: finish", note: "The host wrote 1000. The third call dispatches to <code>$site2</code>, reloads <code>sum</code>, writes 142 + 1000 as the final result, and returns 0 for done. One source function became three short runs separated by returns.", html: resumeFrame([4, 18, 19, 20, 21, 22], { "+0  resume site": "2", "+8  spill slot 0": "142  (sum)", "+16 awaited result": "1142" }, "+16 awaited result", kv({ "driver loop": "sees 0: task finished", "two_awaits": "(returned for good)" })) },
    ],
  },

  "wasm-dce": {
    title: "Dead-code elimination: walking from the exports",
    frames: [
      { title: "After merging, before pruning", note: "The runtime module and the program module have been combined. Most of the runtime is here whether or not this program uses it. The names are illustrative; the real runtime has far more functions.", html: qrow([["export  run", "ok", "the entry point the loader calls"], ["func    user.main", "ok", "your code"], ["func    rt_alloc", "ok", "runtime"], ["func    rt_heap_grow", "ok", "runtime"], ["func    rt_print", "ok", "runtime"], ["import  host.write", "ok", "provided by the loader"], ["func    rt_http_get", "ok", "runtime"], ["func    rt_json_parse", "ok", "runtime"], ["data    \"hello, world\"", "ok", "your string literal"], ["data    HTTP header tables", "ok", "runtime"]]) },
      { title: "The roots", note: "A <b>root</b> is something the outside world can reach without the module's help. For a wasm module that is the exports (and the start function, if there is one). Mark them.", html: qrow([["export  run", "same", "root: marked"], ["func    user.main", "stale", "not visited"], ["func    rt_alloc", "stale", "not visited"], ["func    rt_heap_grow", "stale", "not visited"], ["func    rt_print", "stale", "not visited"], ["import  host.write", "stale", "not visited"], ["func    rt_http_get", "stale", "not visited"], ["func    rt_json_parse", "stale", "not visited"], ["data    \"hello, world\"", "stale", "not visited"], ["data    HTTP header tables", "stale", "not visited"]]) },
      { title: "Follow the references of each marked item", note: "The linker reads the body of each marked function. Every <code>call</code> names a function index, every <code>global.get</code> a global, every reference to a data segment a segment. <code>run</code> calls <code>user.main</code>. <code>user.main</code> calls <code>rt_alloc</code> and <code>rt_print</code> and refers to its string literal.", html: qrow([["export  run", "same", "marked"], ["func    user.main", "same", "marked: called by run"], ["func    rt_alloc", "new", "queued: called by user.main"], ["func    rt_heap_grow", "stale", "not visited"], ["func    rt_print", "new", "queued: called by user.main"], ["import  host.write", "stale", "not visited"], ["func    rt_http_get", "stale", "not visited"], ["func    rt_json_parse", "stale", "not visited"], ["data    \"hello, world\"", "same", "marked: used by user.main"], ["data    HTTP header tables", "stale", "not visited"]]) },
      { title: "Repeat until nothing new is found", note: "<code>rt_alloc</code> calls <code>rt_heap_grow</code>. <code>rt_print</code> calls the imported <code>host.write</code>, so that import must stay. The queue is now empty. This is the same mark phase the garbage collector runs on objects, applied to code at build time.", html: qrow([["export  run", "same", "marked"], ["func    user.main", "same", "marked"], ["func    rt_alloc", "same", "marked"], ["func    rt_heap_grow", "same", "marked: called by rt_alloc"], ["func    rt_print", "same", "marked"], ["import  host.write", "same", "marked: called by rt_print"], ["func    rt_http_get", "stale", "never reached"], ["func    rt_json_parse", "stale", "never reached"], ["data    \"hello, world\"", "same", "marked"], ["data    HTTP header tables", "stale", "never reached"]]) },
      { title: "One complication: indirect calls", note: "A function can also be reached through a <b>table</b>, by number, with <code>call_indirect</code>. The linker cannot tell from the call instruction which entry will be used, so a function that is placed in a live table has to be treated as reachable. Closures and interface methods are called this way.", html: two("Direct: the target is in the instruction", pre(`(call $rt_alloc)`, [0]), "Indirect: the target is a run-time number", pre(`(call_indirect (type $sig)\n  ...\n  (local.get $which))     ;; any table entry of this type`, [0, 2])) },
      { title: "Drop the rest and renumber", note: "Unmarked functions and data segments are left out of the output. Wasm refers to functions by position, so removing one shifts every later index. The linker rewrites each <code>call</code> operand to the new number. This is relocation, on indexes instead of addresses.", html: two("Kept", pre(`0  import host.write\n1  run\n2  user.main\n3  rt_alloc\n4  rt_heap_grow\n5  rt_print\n   data "hello, world"`, [0, 1, 2, 3, 4, 5, 6]), "Dropped", pre(`rt_http_get\nrt_json_parse\ndata HTTP header tables`)) },
      { title: "The reported effect", note: "From the branch's hand-off notes, not re-measured here: a hello-world module was 2.26 MB before this step and 666 KB after it, 253 KB once gzipped.", html: two("Before pruning", kv({ "hello world .wasm": "2.26 MB" }), "After pruning", kv({ "hello world .wasm": "666 KB", "gzipped": "253 KB" }, "hello world .wasm")) },
    ],
  },

  "wasm-run": {
    title: "From running node hello.mjs to a finished HTTP request",
    frames: [
      { title: "You run the loader", note: "The <code>.mjs</code> file is ordinary JavaScript. It is the only thing the host knows how to start. The names of imports and exports below are illustrative: the branch's loader is not in this checkout.", html: two("JavaScript host", pre(`$ node hello.mjs`, [0]), "Wasm module", para("Not loaded yet. <code>hello.wasm</code> is a file of bytes.")) },
      { title: "Compile and validate", note: "The engine reads the bytes, checks every function against wasm's typing rules (<b>validation</b>), and compiles it to machine code for this CPU. A module that fails validation is rejected before any of it runs.", html: two("JavaScript host", pre(`const bytes = await readFile("hello.wasm");\nconst module = await WebAssembly.compile(bytes);`, [1]), "Wasm module", kv({ "state": "compiled, not instantiated", "memory": "none yet" }, "state")) },
      { title: "Instantiate with imports", note: "The loader passes an object holding one JavaScript function for each import the module declares: writing output, starting a fetch, reading the clock. If one is missing, instantiation fails. This object is the module's entire view of the outside world.", html: two("JavaScript host", pre(`const imports = { host: {\n  write, start_fetch, now, ...\n} };\nconst instance =\n  await WebAssembly.instantiate(module, imports);`, [0, 1, 2]), "Wasm module", kv({ "state": "instantiated", "memory": "allocated and zeroed, data segments copied in", "imports": "bound" }, "imports")) },
      { title: "Call the entry export", note: "The loader calls an exported function. Inside, the runtime sets up its heap in linear memory, creates a task for your <code>main</code>, and enters the <b>driver loop</b>: pick a runnable task, call its function, look at what it returned.", html: two("JavaScript host", pre(`instance.exports.run();`, [0]), "Wasm module", pre(`loop:\n  task = next runnable task\n  status = call task.function(task)\n  if status == SUSPENDED: continue\n  if status == DONE: finish task`, [1, 2])) },
      { title: "Your code asks for a URL", note: "The program reaches an HTTP call. The runtime calls the imported host function with the request and a task id. The JavaScript side calls <code>fetch</code>, which returns a promise immediately. The task function spills, records its site, and returns suspended.", html: two("JavaScript host", pre(`function start_fetch(task, urlPtr, urlLen) {\n  fetch(readString(urlPtr, urlLen))\n    .then((res) => deliver(task, res));\n}`, [1]), "Wasm module", pre(`loop:\n  task = next runnable task\n  status = call task.function(task)\n  if status == SUSPENDED: continue      <-\n  if status == DONE: finish task`, [3])) },
      { title: "The module must return to JavaScript", note: "JavaScript runs one thing at a time. The promise cannot resolve while wasm code is still on the stack. So when no task is runnable, the driver loop returns out of the export, back to the loader, and the event loop gets control. A native scheduler would park the thread here. Wasm in a browser cannot block.", html: two("JavaScript host", kv({ "call stack": "empty", "event loop": "waiting on the network" }, "event loop"), "Wasm module", kv({ "on the stack": "nothing", "task 1": "suspended at site 1", "its locals": "in its frame in linear memory" })) },
      { title: "The response arrives", note: "The promise resolves. The callback copies the response bytes into linear memory, marks the task runnable, and calls into the module again to restart the driver loop.", html: two("JavaScript host", pre(`function deliver(task, res) {\n  writeResult(task, res);       // into linear memory\n  instance.exports.wake(task);  // re-enter the driver\n}`, [1, 2]), "Wasm module", kv({ "task 1": "runnable", "driver loop": "running again" }, "task 1")) },
      { title: "Resume and finish", note: "The driver calls the task function. Its dispatch table jumps to the resume site, reloads the spilled locals, and the program continues as if the call had simply returned. When <code>main</code> finishes, the export returns and the loader exits.", html: two("JavaScript host", pre(`// export returned; nothing left to wait for\nprocess.exit(code);`, [1]), "Wasm module", pre(`loop:\n  task = next runnable task\n  status = call task.function(task)\n  if status == SUSPENDED: continue\n  if status == DONE: finish task          <-`, [4])) },
    ],
  },

  "simd-cmp": {
    title: "One 16-byte compare, instruction by instruction",
    frames: [
      { title: "A register 128 bits wide", note: "A <b>register</b> is a small fixed-size storage cell inside the CPU. The ordinary ones hold 64 bits: one integer or one pointer. <b>Vector registers</b> hold 128 bits or more. The same 128 bits can be treated as 16 separate bytes. Each of the 16 positions is a <b>lane</b>.", html: row("one 128-bit register = 16 lanes of 8 bits (lane 0 on the left)", Array.from({ length: 16 }, (_, i) => String(i))) },
      { title: "Load 16 bytes of the haystack", note: "One instruction copies 16 consecutive bytes from memory into the register. These are bytes 32 to 47 of the haystack in the widget above: <code>\" lazy dog and st\"</code>.", html: row("chunk = load(haystack + 32)", CHUNK, mark([...Array(16).keys()], "cur")) },
      { title: "Splat the needle", note: "<b>Splat</b> means fill every lane with the same value. This is done once, before the loop.", html: row("chunk", CHUNK) + row("needle16 = splat('z')", Array(16).fill("z"), mark([...Array(16).keys()], "cur")) },
      { title: "Compare all lanes", note: "One instruction compares lane 0 with lane 0, lane 1 with lane 1, and so on. There is no loop and no branch. Each lane of the result is all ones (<code>FF</code>) where the bytes were equal and all zeros where they were not.", html: row("chunk", CHUNK, { 3: "hit" }) + row("needle16", Array(16).fill("z"), { 3: "hit" }) + row("eq = compare_equal(chunk, needle16)", EQ, { 3: "hit" }) },
      { title: "Squeeze to a mask", note: "The answer is still spread over 128 bits. A second instruction takes the top bit of each lane and packs them into an ordinary integer, lane 0 in bit 0. That integer is the <b>mask</b>. Here only bit 3 is set, so the mask is 8.", html: row("eq", EQ, { 3: "hit" }) + row("mask = bitmask(eq), one bit per lane", BITS, { 3: "hit" }) + para(`As an integer: <code>0b0000000000001000</code> = 8`) },
      { title: "Count trailing zeros", note: "<code>trailing_zeros(8)</code> is 3: the number of zero bits below the lowest set bit. That is the lane index of the first match, so the match is at 32 + 3 = 35. CPUs have a single instruction for this (<code>tzcnt</code>, or <code>rbit</code> + <code>clz</code> on arm64; wasm has <code>i32.ctz</code>).", html: row("mask bits, lane 0 first", BITS, { 0: "seen", 1: "seen", 2: "seen", 3: "hit" }) + para(`three zeros, then a one → index 3 → position <b>35</b>`) },
      { title: "The cost", note: "The two chunks before this one had mask 0 and were skipped with one test each. Finding the byte at position 35 took 3 loads, 3 compares, 3 mask extractions, and 1 count. The scalar loop needs 36 loads, 36 compares, and 36 branches.", html: two("Scalar loop", kv({ "loads": "36", "compares": "36", "conditional branches": "36" }), "16-lane loop", kv({ "loads": "3", "compares": "3", "mask + test": "3", "trailing_zeros": "1" })) },
    ],
  },

  "simd-pair": {
    title: "The packed-pair prefilter: looking for \"lazy\"",
    frames: [
      { title: "One byte is a weak signal", note: "To find the string <code>lazy</code> you could search for its first byte with the routine above and check the other three bytes at each hit. In this text <code>l</code> occurs three times in the first 16 bytes, so that is three checks for one real match.", html: row("haystack bytes 0 to 15", PA, mark(ones(pa), "cur")) + para(`Candidates from <code>l</code> alone: positions ${ones(pa).join(", ")}`) },
      { title: "Pick two bytes of the needle", note: "Choose two bytes and remember how far apart they are. Here: <code>l</code> at offset 0 and <code>z</code> at offset 2. Rust's <code>memchr</code> crate prefers bytes that are rare in typical text, since rare bytes give fewer false candidates.", html: row("needle", chars("lazy").concat(Array(12).fill("")), { 0: "hit", 2: "hit" }) + kv({ "byte 1": "'l' at offset 0", "byte 2": "'z' at offset 2" }) },
      { title: "Load the text twice, two bytes apart", note: "Chunk A starts at position <code>i</code>. Chunk B starts at <code>i + 2</code>. Lane <em>k</em> of A and lane <em>k</em> of B are now exactly the two bytes that would have to be <code>l</code> and <code>z</code> if a match started at <code>i + k</code>.", html: row("A = load(haystack + 0)", PA) + row("B = load(haystack + 2)", PB) },
      { title: "Two compares", note: "Compare A with sixteen <code>l</code>s and B with sixteen <code>z</code>s.", html: row("A", PA, mark(ones(pa), "cur")) + row("A == 'l'", pa, mark(ones(pa), "cur")) + row("B", PB, mark(ones(pb), "cur")) + row("B == 'z'", pb, mark(ones(pb), "cur")) },
      { title: "AND the results", note: "A lane survives only if both tests passed there. One candidate is left, at lane 8. The other two <code>l</code>s were rejected without any per-position work.", html: row("A == 'l'", pa, mark(ones(pa), "cur")) + row("B == 'z'", pb, mark(ones(pb), "cur")) + row("both", pand, mark(ones(pand), "hit")) },
      { title: "Confirm the candidate", note: "The prefilter only proves two of the four bytes. The full comparison runs at position 8 and finds <code>lazy</code>. With a regex instead of a fixed string, this is where the regex engine would start.", html: row("haystack", PA, mark([8, 9, 10, 11], "hit")) + para("<code>haystack[8..12] == \"lazy\"</code> → match at 8") },
      { title: "Why this is safe", note: "A real match at position <em>p</em> always has <code>l</code> at <em>p</em> and <code>z</code> at <em>p</em> + 2, so the prefilter can never skip one. It may report positions that turn out not to match. <b>False positives cost time; false negatives would be bugs.</b> Every prefilter is built on that asymmetry.", html: two("Prefilter says no", kv({ "meaning": "certainly no match here", "cost": "none" }), "Prefilter says maybe", kv({ "meaning": "run the real check", "cost": "one full comparison" })) },
    ],
  },

  "c-origins": {
    title: "Where each piece of a native BAML binary comes from",
    frames: [
      { title: "Your code", note: "<code>baml pack --native</code> compiles your <code>.baml</code> files to an object file with Cranelift. No C compiler runs and no C source is involved. Green rows contain no C; orange rows contain or are C.", html: qrow([["module.o", "same", "from your .baml files, by Cranelift (Rust)"]]) },
      { title: "The runtime", note: "The scheduler, heap, and collector were compiled from Rust when BAML was released and ship as a static library. A <b>static library</b> (<code>.a</code>) is an archive of object files that the linker copies into your executable.", html: qrow([["module.o", "same", "from your .baml files"], ["libbex2_runtime.a", "same", "Rust: bex2_scheduler, bex2_heap, ..."]]) },
      { title: "The standard library, if you use it", note: "Each <code>std_*</code> crate is its own archive. <code>std_http</code> needs TLS, and its TLS library (<code>rustls</code>) is configured to use <code>aws-lc</code> for cryptography. <code>aws-lc</code> is written in C and assembly. Its build script compiled that C when BAML was built, and the resulting machine code sits inside the archive.", html: qrow([["module.o", "same", "from your .baml files"], ["libbex2_runtime.a", "same", "Rust"], ["libstd_http.a", "new", "Rust + aws-lc (C and assembly) for TLS"]]) },
      { title: "The linker driver", note: "The CLI runs <code>cc</code>. It compiles nothing here: given only object files and archives, the C compiler driver's job is to run the system <b>linker</b> with the right default arguments. On Linux those defaults add small start-up objects such as <code>crt1.o</code>, which contain the real entry point <code>_start</code>.", html: qrow([["module.o", "same", "from your .baml files"], ["libbex2_runtime.a", "same", "Rust"], ["libstd_http.a", "new", "Rust + aws-lc"], ["cc → ld", "new", "a C toolchain is required on the machine"], ["start-up objects (Linux)", "new", "part of the C library's development files"]]) },
      { title: "Libraries that are not copied in", note: "The C library is linked <b>dynamically</b>: the executable records only its name. At process start the operating system's loader finds the file on disk and maps it in. This is what <code>links only libSystem</code> describes on macOS.", html: qrow([["module.o", "same", "copied into the executable"], ["libbex2_runtime.a", "same", "copied in (the parts that are reachable)"], ["libstd_http.a", "new", "copied in if reachable"], ["libc.so.6 / libSystem.B.dylib", "new", "named in the executable, loaded at start-up"]]) },
      { title: "At run time: one write", note: "A <b>syscall</b> is the CPU instruction that switches into the kernel. Programs rarely execute it directly. The runtime's Rust code calls the C library's <code>write</code> wrapper, and the wrapper executes the syscall. On macOS this route is the only supported one: Apple does not keep raw syscall numbers stable.", html: two("The path of one write", pre(`BAML:    print("hi")\nRust:    std::io::Write::write(...)\nlibc:    write(1, buf, 2)        ;; a C function\nCPU:     svc / syscall           ;; enter the kernel\nkernel:  copies 2 bytes to the terminal`, [2, 3]), "Whose code", kv({ "BAML": "yours", "Rust": "runtime", "libc": "the operating system's C library", "kernel": "the operating system" }, "libc")) },
      { title: "The four places", note: "So \"is there C in it?\" has four separate answers, and a claim of \"zero C\" needs to say which rows it covers.", html: qrow([["1. Your program's source", "same", "BAML: no C"], ["2. Libraries copied into the binary", "new", "no C unless TLS is reachable (aws-lc)"], ["3. The system interface", "new", "libc / libSystem, always"], ["4. The build toolchain", "new", "cc and the system linker"]]) },
    ],
  },

  seed: {
    title: "From a wasm seed to a native compiler (Zig's route)",
    frames: [
      { title: "A machine with nothing", note: "You have the compiler's source code, which is written in the language itself, and a C compiler. You do not have a binary of the compiler. The repository also contains one committed binary file: the compiler, compiled to WebAssembly.", html: two("On disk", kv({ "compiler source": "in language L", "compiler.wasm": "the seed, committed", "wasm2c.c": "small C program, committed" }), "Available tools", kv({ "C compiler": "yes", "compiler for L": "no" }, "compiler for L")) },
      { title: "Build the one C program", note: "The only hand-maintained C in the chain is a small tool that translates a wasm module into C source. It is small and depends on nothing but a C compiler.", html: pre(`cc wasm2c.c -o wasm2c`, [0]) },
      { title: "Turn the seed into a native program", note: "Translate <code>compiler.wasm</code> to one large C file and compile that. The result is a native executable of a cut-down build of the compiler: enough to compile the current source, with only a C-emitting backend.", html: pre(`./wasm2c compiler.wasm compiler1.c\ncc compiler1.c -o compiler1`, [0, 1]) },
      { title: "Compile the real source", note: "Run the seed compiler on the current compiler source. Since it can only emit C, its output goes through the C compiler once more. Now there is a compiler built from today's source.", html: pre(`./compiler1 build compiler.src --emit=c -o compiler2.c\ncc compiler2.c -o compiler2`, [0, 1]) },
      { title: "Build the final compiler", note: "<code>compiler2</code> has the full language but was compiled by way of generic C. Use it to compile the source once more with the real optimising backend. This is the binary that ships.", html: pre(`./compiler2 build compiler.src -o compiler3      (full backends, optimised)`, [0]) },
      { title: "Refreshing the seed", note: "When the compiler's own source starts using a new language feature, the old seed can no longer compile it. A maintainer then builds a new <code>compiler.wasm</code> with the current compiler and commits it. The seed is a binary in the repository, which is the trade-off: it is small and platform-independent, but it is not source.", html: two("Seed properties", kv({ "files": "1, for every platform", "needs": "a C compiler", "runs": "once per bootstrap" }), "Cost", kv({ "reviewable as source": "no", "must be refreshed": "when the source outgrows it" }, "reviewable as source")) },
    ],
  },
};

// Data for the scripted widgets: pipeline stages, step-through frames, and sorting games.
import { highlight, esc } from "../js/h.js";

const pre = (text, on = []) =>
  `<ol class="lines">${text
    .trim()
    .split("\n")
    .map((l, i) => `<li class="${on.includes(i) ? "on" : ""}">${highlight(l) || " "}</li>`)
    .join("")}</ol>`;
const two = (leftTitle, left, rightTitle, right) =>
  `<div class="split" style="grid-template-columns:1fr 1fr"><div class="panel"><h6>${esc(leftTitle)}</h6>${left}</div><div class="panel"><h6>${esc(rightTitle)}</h6>${right}</div></div>`;
const kv = (obj, chg) =>
  `<div class="kv">${Object.entries(obj)
    .map(([k, v]) => `<span>${esc(k)}</span><span class="${k === chg ? "chg" : ""}">${esc(v)}</span>`)
    .join("")}</div>`;


// Stack and heap side by side. frames: [{ name, slots: {k: v}, on? }], top of stack last. heap: [{ id, body, tone? }].
// A slot value that starts with "#" is drawn as a pointer to that heap object.
const ptr = (v) => (String(v).startsWith("#") ? `<span class="ptr">→ ${esc(v)}</span>` : esc(v));
const mem = (frames, heap, regs) =>
  `<div class="mem"><div><h6>${regs ? "Registers" : "Stack"}${regs ? "" : " <small>(newest frame at the bottom)</small>"}</h6>${
    regs ? `<div class="memframe"><div class="kv">${Object.entries(regs).map(([k, v]) => `<span>${esc(k)}</span><span>${ptr(v)}</span>`).join("")}</div></div><h6 style="margin-top:10px">Stack</h6>` : ""
  }${frames
    .map((f) => `<div class="memframe ${f.on ? "on" : ""} ${f.gone ? "gone" : ""}"><b>${esc(f.name)}</b><div class="kv">${Object.entries(f.slots).map(([k, v]) => `<span>${esc(k)}</span><span>${ptr(v)}</span>`).join("")}</div></div>`)
    .join("")}</div><div><h6>Heap</h6>${
    heap.length ? heap.map((o) => `<div class="memobj ${o.tone || ""}"><b>${esc(o.id)}</b> ${o.body}</div>`).join("") : `<div class="memempty">empty</div>`
  }</div></div>`;
const gens = (nursery, old, cards) =>
  `<div class="mem"><div><h6>Nursery <small>(new objects)</small></h6>${nursery.length ? nursery.map((o) => `<div class="memobj ${o.tone || ""}"><b>${esc(o.id)}</b> ${o.body}</div>`).join("") : `<div class="memempty">empty: the cursor is back at the start</div>`}</div>
   <div><h6>Old generation</h6>${old.map((o) => `<div class="memobj ${o.tone || ""}"><b>${esc(o.id)}</b> ${o.body}</div>`).join("")}<h6 style="margin-top:10px">Card table</h6><div class="cards">${cards.map((c) => `<span class="${c ? "dirty" : ""}">${c ? "dirty" : "clean"}</span>`).join("")}</div></div></div>`;
const qrow = (rows) => `<div class="qgraph">${rows.map(([name, state, why]) => `<div class="q ${state}"><b>${esc(name)}</b><span>${esc(why)}</span></div>`).join("")}</div>`;

// Hand-placed architecture diagram: who builds which part of a native binary, and when.
const B = (x, y, w, t, sub, tone = "") => `<g class="box ${tone}"><rect x="${x}" y="${y}" width="${w}" height="56" rx="8"/><text x="${x + w / 2}" y="${y + 24}" class="bt">${esc(t)}</text><text x="${x + w / 2}" y="${y + 42}" class="bs">${esc(sub)}</text></g>`;
const A = (d) => `<path class="arrow flowing" d="${d}" marker-end="url(#arch-h)"/>`;
export const ARCH_BUILD = `<svg class="dia" viewBox="0 0 932 244" role="img">
  <defs><marker id="arch-h" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto"><path class="head" d="M0 0L10 5L0 10z"/></marker></defs>
  <text class="lbl" x="2" y="14">MONTHS EARLIER, WHEN THE BAML TEAM BUILDS A RELEASE</text>
  ${B(2, 24, 210, "Runtime source (Rust)", "bex2_heap, bex2_scheduler, std_*")}${A("M212 52 H256")}${B(260, 24, 100, "rustc", "Rust compiler")}${A("M360 52 H404")}${B(408, 24, 226, "libbex2_runtime.a, libstd_*.a", "machine code, shipped with the CLI")}
  <text class="lbl" x="2" y="162">ON YOUR MACHINE, WHEN YOU RUN baml pack --native</text>
  ${B(2, 172, 110, "Your code", ".baml files", "accent")}${A("M112 200 H146")}${B(150, 172, 150, "Front end + MIR", "parse, check, link MIR", "accent")}${A("M300 200 H334")}${B(338, 172, 110, "Cranelift", "baml_cranelift", "accent")}${A("M448 200 H482")}${B(486, 172, 148, "module.o", "your code + its tables", "accent")}
  ${A("M634 52 C670 52 660 108 694 112")}${A("M634 200 C670 200 660 140 694 134")}
  ${B(698, 96, 96, "Linker", "cc")}${A("M794 124 H814")}${B(818, 96, 112, "my_program", "one executable", "good")}
</svg>`;

export const STAGES = [
  {
    name: "Lex", crate: "baml_syntax",
    in: `function add(a: int, b: int) -> int {\n    a + b\n}`,
    out: `function  add  (  a  :  int  ,  b  :  int  )\n->  int  {  a  +  b  }`,
    what: "Cuts the text into tokens with a generated state machine (the <code>logos</code> crate). Nothing is thrown away: joining the tokens gives back the exact file.",
    like: "Like splitting a log line into fields before you interpret them.",
  },
  {
    name: "Parse", crate: "baml_parser",
    in: `function  add  (  a  :  int  ...`,
    out: `FunctionDef\n  name: add\n  params: [a: int, b: int]\n  body: Block\n    tail: Binary(+)\n      Name(a)  Name(b)`,
    what: "Builds a lossless, typed syntax tree. Broken code still produces a tree, with <code>Missing</code> and <code>Bogus</code> nodes where the text made no sense.",
    like: "Like the TypeScript parser that keeps your editor working while you are mid-keystroke.",
  },
  {
    name: "AST", crate: "baml_compiler2_ast",
    in: `syntax tree (every comma and comment)`,
    out: `Item::Function {\n  name, params, return type,\n  body: Expr / Stmt\n}`,
    what: "Drops punctuation and layout and keeps meaning. Sugar is removed here: an LLM function becomes an ordinary expression that builds an <code>ai.FunctionSpec</code>.",
    like: "Like the step where JSX is rewritten into plain function calls.",
  },
  {
    name: "HIR", crate: "baml_compiler2_hir",
    in: `Item list per file`,
    out: `scopes, definitions, and\n"which declaration does\n this name refer to?"`,
    what: "Resolves names across files and packages and builds a tree of scopes. Each question is a memoised Salsa query, so editing one file recomputes only what depends on it.",
    like: "Like a build graph with a content-addressed cache (Bazel, Turborepo), at the granularity of one function.",
  },
  {
    name: "Types", crate: "baml_compiler2_hir_ty",
    in: `function body + signatures`,
    out: `a + b   : int\nadd     : (int, int) -> int\n+ diagnostics`,
    what: "Infers a type for every expression and reports mismatches. Modelled on rust-analyzer's <code>hir-ty</code>.",
    like: "This is the part <code>tsc --noEmit</code> does.",
  },
  {
    name: "MIR", crate: "baml_compiler2_mir",
    in: `typed function body`,
    out: `bb0: {\n    _0 = Add(copy _1, copy _2);\n    return;\n}`,
    what: "Flattens nested expressions and control flow into basic blocks of simple statements. Optimisations run here. The result is serialised into a <code>.bcu</code> file per package.",
    like: "Like the plan a query planner produces from SQL: explicit steps, no syntax left.",
  },
  {
    name: "Link MIR", crate: "baml_mir_linker",
    in: `one .bcu per package\n(each with its own ID space)`,
    out: `LinkedMirProgram\n(one global ID space,\n init order, all functions)`,
    what: "Merges packages into one program, renumbers every reference, orders package initialisers, then runs the cross-package optimisations.",
    like: "Like a bundler concatenating modules and rewriting imports to direct references.",
  },
  {
    name: "Cranelift", crate: "baml_cranelift",
    in: `LinkedMirProgram`,
    out: `module.o\n(machine code + data +\n a list of unresolved names)`,
    what: "Lowers each MIR function to Cranelift IR; Cranelift selects instructions, assigns registers, and emits bytes. The output is a relocatable object file.",
    like: "Like V8's optimising tier, but run once, ahead of time, and saved to disk.",
  },
  {
    name: "Link native", crate: "cc (system linker)",
    in: `module.o + libbex2_runtime.a\n+ libstd_*.a`,
    out: `one executable file`,
    what: "The platform linker joins your code to the prebuilt runtime, fills in addresses, and throws away unused sections.",
    like: "Like the final bundle step, except the output is a native binary.",
  },
  {
    name: "Wasm", crate: "baml_wasm (branch)", planned: true,
    in: `LinkedMirProgram`,
    out: `name.wasm + name.mjs`,
    what: "A second backend that starts from the same linked MIR and writes a WebAssembly module instead of an object file. It lives on a working branch and is not in this checkout.",
    like: "Same front half, different last mile.",
  },
];

const OBJ_A = `
; module.o  (your program)
symbols defined:    user.main
symbols undefined:  baml_rt_alloc
code:
  0x00  bl   0x00000000   ; call baml_rt_alloc  <- placeholder
  0x04  ret
relocations:
  at 0x00: fill in address of baml_rt_alloc`;
const OBJ_B = `
; libbex2_runtime.a  (prebuilt)
symbols defined:    baml_rt_alloc
                    baml_rt_yield
                    baml_rt_http_get
                    ...`;


const CALLER = `
; your function (from Cranelift)
mov  x0, x21         ; arg 1: worker
mov  x1, #32         ; arg 2: size
bl   baml_rt_alloc   ; call
str  x0, [sp, #8]    ; use result`;
const CALLEE = `
; the runtime (from rustc)
baml_rt_alloc:
  stp  x29, x30, [sp, #-16]!  ; save fp, lr
  ...                         ; the work
  mov  x0, x8                 ; result
  ldp  x29, x30, [sp], #16
  ret                         ; jump to x30`;
export const FRAMES = {
  callconv: {
    title: "One call from your code into the runtime, register by register (arm64, simplified)",
    frames: [
      { title: "Two compilers that never met", note: "Cranelift generated the caller today. <code>rustc</code> compiled <code>baml_rt_alloc</code> months ago. Neither saw the other's output. For the call to work they must agree on four things: where the arguments are, where the result will be, which registers the callee may overwrite, and how to get back. That agreement is a <b>calling convention</b>.", html: two("Caller: your code", pre(CALLER, []), "Callee: the runtime", pre(CALLEE, [])) },
      { title: "Arguments go in x0, x1, x2, … in order", note: "The convention says the first eight integer or pointer arguments travel in registers <code>x0</code> to <code>x7</code>. The caller puts them there; the callee will look there. Nothing else tells the callee what it was given.", html: two("Caller", pre(CALLER, [1, 2]), "Registers", kv({ x0: "→ Worker", x1: "32", "x9..x15": "caller's temporaries", x21: "→ Worker (pinned)", x30: "?" }, "x1")) },
      { title: "The call instruction records where to come back", note: "<code>bl</code> (branch with link) does two things: it writes the address of the next instruction into <code>x30</code>, and it jumps. A call is just a jump that leaves a note.", html: two("Caller", pre(CALLER, [3]), "Registers", kv({ x0: "→ Worker", x1: "32", "x9..x15": "caller's temporaries", x21: "→ Worker (pinned)", x30: "address of the str line" }, "x30")) },
      { title: "The callee may destroy some registers, and must preserve others", note: "The convention splits the registers. <code>x9</code>–<code>x15</code> are <b>caller-saved</b>: the callee can use them freely, so the caller must have stored anything it still needs. <code>x19</code>–<code>x28</code> are <b>callee-saved</b>: the callee must hand them back unchanged. BAML's pinned register, <code>x21</code>, was chosen from the second group, so every runtime function preserves it without knowing it is special.", html: two("Callee", pre(CALLEE, [2, 3]), "Registers", kv({ x0: "(in use)", x1: "(in use)", "x9..x15": "overwritten", x21: "→ Worker (untouched)", x30: "saved on the stack" }, "x9..x15")) },
      { title: "The result comes back in x0", note: "The callee puts its answer in <code>x0</code> and executes <code>ret</code>, which jumps to the address in <code>x30</code>.", html: two("Callee", pre(CALLEE, [4, 5, 6]), "Registers", kv({ x0: "0x104a81c0 (the new object)", x1: "garbage", "x9..x15": "garbage", x21: "→ Worker", x30: "address of the str line" }, "x0")) },
      { title: "Back in your code", note: "The caller reads <code>x0</code> and carries on. That was the whole protocol. It is called the <b>C calling convention</b> only because C compilers were the first to follow the platform's published rules; no C code ran here. Rust opts in by declaring the function <code>extern \"C\"</code>, and Cranelift is told to emit calls in the same convention.", html: two("Caller", pre(CALLER, [4]), "Registers", kv({ x0: "0x104a81c0", x21: "→ Worker", x30: "(free again)" }, "x0")) },
    ],
  },
  memory: {
    title: "Stack and heap while a function runs",
    frames: [
      { title: "The code", note: "<code>main</code> calls <code>make_user</code>, which creates an object and returns it. Watch where each value lives.", html: pre(`function make_user(age: int) -> User {\n    let bonus = age + 1;\n    let u = User { name: "ada", age: bonus };\n    u\n}\nfunction main() -> int {\n    let user = make_user(36);\n    user.age\n}`) },
      { title: "main starts", note: "Calling a function reserves a <b>stack frame</b>: a fixed-size block for its locals. Reserving it is one subtraction on the stack pointer. <code>user</code> has no value yet.", html: mem([{ name: "main", slots: { user: "?" }, on: true }], []) },
      { title: "Call make_user(36)", note: "A new frame goes on top (drawn below). The argument and the local <code>bonus</code> are plain integers, so they live directly in the frame. In real machine code they would most likely be in registers and never touch memory.", html: mem([{ name: "main", slots: { user: "?" } }, { name: "make_user", slots: { age: "36", bonus: "37", u: "?" }, on: true }], []) },
      { title: "Allocate the object", note: "A <code>User</code> has to outlive this function, so it cannot live in the frame. It is allocated on the <b>heap</b>, and the local <code>u</code> holds a <b>pointer</b>: the object's address.", html: mem([{ name: "main", slots: { user: "?" } }, { name: "make_user", slots: { age: "36", bonus: "37", u: "#A" }, on: true }], [{ id: "#A", body: `User { name: <span class="ptr">→ #S</span>, age: 37 }`, tone: "new" }, { id: "#S", body: `"ada"` }]) },
      { title: "Return", note: "The frame of <code>make_user</code> is discarded by moving the stack pointer back. Nothing is cleaned up: <code>age</code> and <code>bonus</code> are simply gone. The object survives because it was never in the frame; only the pointer was, and it was copied to the caller.", html: mem([{ name: "main", slots: { user: "#A" }, on: true }, { name: "make_user", slots: { age: "36", bonus: "37", u: "#A" }, gone: true }], [{ id: "#A", body: `User { name: <span class="ptr">→ #S</span>, age: 37 }` }, { id: "#S", body: `"ada"` }]) },
      { title: "main returns", note: "Now no frame points at <code>#A</code>. Nobody freed it, and nobody will until the garbage collector next runs, finds it unreachable, and reclaims it. This is the entire reason a collector exists: stack memory frees itself, heap memory does not.", html: mem([{ name: "main", slots: { user: "#A" }, gone: true }], [{ id: "#A", body: `User { name: <span class="ptr">→ #S</span>, age: 37 }`, tone: "dead" }, { id: "#S", body: `"ada"`, tone: "dead" }]) },
    ],
  },
  minor: {
    title: "A minor collection, with the card table",
    frames: [
      { title: "Before", note: "Three young objects in the nursery, two older ones that survived earlier collections. All cards are clean.", html: gens([{ id: "#N1", body: "Request {..}" }, { id: "#N2", body: "temp string" }, { id: "#N3", body: "temp list" }], [{ id: "#O1", body: `Cache { latest: null }` }, { id: "#O2", body: "Config {..}" }], [0, 0, 0, 0]) },
      { title: "The program stores a young pointer into an old object", note: "<code>cache.latest = request</code>. The generated code performs the store and then the <b>write barrier</b>: it marks the card covering <code>#O1</code> as dirty. That is one extra byte written.", html: gens([{ id: "#N1", body: "Request {..}" }, { id: "#N2", body: "temp string" }, { id: "#N3", body: "temp list" }], [{ id: "#O1", body: `Cache { latest: <span class="ptr">→ #N1</span> }`, tone: "new" }, { id: "#O2", body: "Config {..}" }], [1, 0, 0, 0]) },
      { title: "Nursery is full: find the survivors", note: "Roots are the stacks, the globals, and <em>objects in dirty cards</em>. The collector does not scan the old generation; it looks only where the card table points. That finds <code>#N1</code>. Nothing refers to <code>#N2</code> or <code>#N3</code>.", html: gens([{ id: "#N1", body: "Request {..}", tone: "new" }, { id: "#N2", body: "temp string", tone: "dead" }, { id: "#N3", body: "temp list", tone: "dead" }], [{ id: "#O1", body: `Cache { latest: <span class="ptr">→ #N1</span> }`, tone: "new" }, { id: "#O2", body: "Config {..}" }], [1, 0, 0, 0]) },
      { title: "Copy survivors out, fix the pointers", note: "<code>#N1</code> is copied into the old generation and gets a new address. Every pointer to it is rewritten, including the one inside <code>#O1</code> and any on the stack (found through the stack maps).", html: gens([{ id: "#N2", body: "temp string", tone: "dead" }, { id: "#N3", body: "temp list", tone: "dead" }], [{ id: "#O1", body: `Cache { latest: <span class="ptr">→ #O3</span> }` }, { id: "#O2", body: "Config {..}" }, { id: "#O3", body: "Request {..} (was #N1)", tone: "new" }], [1, 0, 0, 0]) },
      { title: "Reset", note: "The nursery is declared empty by moving the cursor back to the start. The dead objects are never visited: the cost of a minor collection depends on how much <em>survived</em>, not on how much was allocated. Cards are cleared.", html: gens([], [{ id: "#O1", body: `Cache { latest: <span class="ptr">→ #O3</span> }` }, { id: "#O2", body: "Config {..}" }, { id: "#O3", body: "Request {..}" }], [0, 0, 0, 0]) },
    ],
  },
  salsa: {
    title: "What re-runs after an edit",
    frames: [
      { title: "Everything is cached", note: "Each box is a query whose result is stored. <code>main</code> calls <code>helper</code>, so inferring <code>main</code>'s types asked for <code>helper</code>'s signature.", html: qrow([["text(file)", "ok", "input"], ["typed_tree(file)", "ok", "cached"], ["signature(helper)", "ok", "cached"], ["body(helper)", "ok", "cached"], ["infer(helper)", "ok", "cached"], ["infer(main)", "ok", "cached, depends on signature(helper)"]]) },
      { title: "You edit a line inside helper's body", note: "Only the input changed. Salsa does not recompute anything yet; it just bumps a revision counter.", html: qrow([["text(file)", "new", "changed"], ["typed_tree(file)", "stale", "maybe stale"], ["signature(helper)", "stale", "maybe stale"], ["body(helper)", "stale", "maybe stale"], ["infer(helper)", "stale", "maybe stale"], ["infer(main)", "stale", "maybe stale"]]) },
      { title: "Someone asks for diagnostics", note: "The file is re-parsed. Then <code>signature(helper)</code> re-runs and produces a value <em>equal</em> to the old one.", html: qrow([["text(file)", "new", "changed"], ["typed_tree(file)", "new", "re-ran: different"], ["signature(helper)", "same", "re-ran: same result"], ["body(helper)", "stale", "maybe stale"], ["infer(helper)", "stale", "maybe stale"], ["infer(main)", "stale", "maybe stale"]]) },
      { title: "Early cutoff", note: "<code>infer(main)</code> depended only on the signature, and the signature is unchanged, so its cached result is reused without running. Only the body and types of <code>helper</code> are recomputed. In a large project this is the difference between milliseconds and seconds per keystroke.", html: qrow([["text(file)", "new", "changed"], ["typed_tree(file)", "new", "re-ran"], ["signature(helper)", "same", "re-ran: same result"], ["body(helper)", "new", "re-ran"], ["infer(helper)", "new", "re-ran"], ["infer(main)", "ok", "reused, never re-ran"]]) },
    ],
  },

  linker: {
    title: "What a native linker does",
    frames: [
      { title: "Two inputs", note: "The compiler produced <code>module.o</code>. It calls <code>baml_rt_alloc</code> but does not contain it, so it left a hole in the instruction and a note (a <em>relocation</em>) saying what belongs there.", html: two("Object file", pre(OBJ_A, [2, 4, 7]), "Runtime library", pre(OBJ_B, [])) },
      { title: "Symbol resolution", note: "The linker builds one table of every defined name and looks up each undefined one. <code>baml_rt_alloc</code> is found in the runtime archive, so that member is pulled in.", html: two("Object file", pre(OBJ_A, [2]), "Runtime library", pre(OBJ_B, [1])) },
      { title: "Layout", note: "All code is laid out end to end in the output file. Now every function has a final address.", html: two("Output layout", pre(`0x1000  user.main\n0x1008  baml_rt_alloc\n        (reachable from main)`, [0, 1]), "Still not placed", pre(`baml_rt_yield\nbaml_rt_http_get\n...`)) },
      { title: "Relocation", note: "The linker goes through the relocation list and patches each hole with the real distance to the target. The call instruction is now complete.", html: two("Before", pre(`0x1000  bl   0x00000000`, [0]), "After", pre(`0x1000  bl   +8          ; -> 0x1008`, [0])) },
      { title: "Dead stripping", note: "Nothing reachable from the entry point uses <code>baml_rt_http_get</code>, so with <code>--gc-sections</code> (Linux) or <code>-dead_strip</code> (macOS) it is left out. This is tree shaking for machine code, and it is why a pure-compute BAML binary contains no HTTP stack.", html: two("Kept", pre(`user.main\nbaml_rt_alloc`, [0, 1]), "Dropped", pre(`baml_rt_yield\nbaml_rt_http_get\n...`)) },
    ],
  },
  suspend: {
    title: "One await, two ways to pause",
    frames: [
      { title: "The code", note: "<code>fetch_user</code> has to stop at the <code>await</code>, let other tasks run, and later continue with <code>id</code> and <code>retries</code> intact. The question is where those two values live while it is paused.", html: pre(`function fetch_user(id: int) -> User {\n    let retries = 3;\n    let resp = await http.get(url(id));   // may take 200 ms\n    parse(resp, retries)\n}`, [2]) },
      { title: "Native: the task has its own stack", note: "Every BAML task runs on a private 256 KiB stack. Locals sit in registers and stack slots like in any native code.", html: two("Task stack (256 KiB)", kv({ "frame: fetch_user": "", "  id": "42", "  retries": "3", "frame: main": "..." }), "CPU", kv({ "stack pointer": "→ task stack", "pinned reg (x21 / r15)": "*mut Mutator" })) },
      { title: "Native: suspend by switching stacks", note: "If the future is not ready, generated code calls <code>baml_rt_await_slow</code>, a hand-written assembly routine. It saves the callee-saved registers on the task stack and points the stack pointer at the scheduler's stack. Nothing is copied: the frames simply stay where they are.", html: two("Task stack (parked)", kv({ "saved registers": "176 bytes (arm64)", "frame: fetch_user": "", "  id": "42", "  retries": "3" }, "saved registers"), "CPU", kv({ "stack pointer": "→ scheduler stack", "running": "another task" }, "stack pointer")) },
      { title: "Native: resume", note: "When the response arrives the scheduler switches the stack pointer back and returns into the middle of <code>fetch_user</code>. This is a <em>stackful</em> coroutine, the same idea as a goroutine.", html: two("Task stack", kv({ "frame: fetch_user": "", "  id": "42", "  retries": "3", "  resp": "<Response>" }, "  resp"), "CPU", kv({ "stack pointer": "→ task stack" }, "stack pointer")) },
      { title: "Wasm: there is no stack pointer to switch", note: "A wasm module cannot read or change the real call stack; the engine hides it. So the trick above is impossible. The function has to be compiled so that it can <em>return</em> at the await and be <em>called again</em> later.", html: two("What wasm code can see", kv({ "its own locals": "yes", "linear memory": "yes", "the engine's call stack": "no", "the program counter": "no" }), "Consequence", `<p style="margin:0;font-size:14px">Pausing in the middle of a function must be built by the compiler, out of ordinary returns and calls.</p>`) },
      { title: "Wasm: spill, record the site, return", note: "Before the await the emitter writes every local that is still needed into the task's frame in linear memory, records which suspension site it stopped at, and returns a <code>SUSPENDED</code> signal all the way out to a driver loop.", html: two("Task frame in linear memory", kv({ "resume site": "1", "slot 0 (id)": "42", "slot 1 (retries)": "3" }, "resume site"), "Wasm call stack", kv({ "driver loop": "picks the next task", "fetch_user": "(returned)" })) },
      { title: "Wasm: resume by re-entering", note: "The driver calls <code>fetch_user</code> again. Its first instruction is a jump table on the saved site number, which lands just after the await and reloads the spilled locals. This is the transform TypeScript applies to <code>async</code> functions when targeting ES5: a state machine.", html: pre(`func $fetch_user (param $task i32)\n  ;; dispatch on where we stopped\n  (br_table $start $after_await_1 (load resume_site))\n  ...\n  $after_await_1:\n    local.set $id      (load slot 0)\n    local.set $retries (load slot 1)\n    ;; continue: parse(resp, retries)`, [2, 5, 6]) },
    ],
  },
  bootstrap: {
    title: "Bootstrapping a self-hosted compiler",
    frames: [
      { title: "The chicken and the egg", note: "A self-hosted compiler is written in the language it compiles. To build it you need a compiler for that language, which is the thing you are trying to build.", html: pre(`compiler.src   (written in language L)\n      |\n      v   needs: a compiler for L\n      ?`, [3]) },
      { title: "Stage 0: borrow a compiler", note: "The first version is written in an existing language. For BAML today that is Rust: <code>rustc</code> builds the BAML compiler. A language at this stage is not self-hosted.", html: pre(`compiler.rs  --[ rustc ]-->  compiler-0   (a native binary)`, [0]) },
      { title: "Stage 1: rewrite it in L", note: "Rewrite the compiler in L and compile that source with stage 0. The output is a compiler for L, written in L, but built by the borrowed one.", html: pre(`compiler.L   --[ compiler-0 ]-->  compiler-1`, [0]) },
      { title: "Stage 2: compile yourself", note: "Now use compiler-1 to compile its own source. From here on the language does not need the borrowed compiler for day-to-day work.", html: pre(`compiler.L   --[ compiler-1 ]-->  compiler-2`, [0]) },
      { title: "Stage 3: the fixed point check", note: "Build once more with compiler-2. If compiler-2 and compiler-3 are byte-for-byte identical, the compiler reproduces itself. A difference means a miscompilation somewhere.", html: pre(`compiler.L   --[ compiler-2 ]-->  compiler-3\n\ncompiler-2 == compiler-3 ?   yes: fixed point reached`, [2]) },
      { title: "The catch: new machines", note: "On a machine with no compiler-N binary you are back at the start. Keeping the old Rust or C++ version alive forever just for this is a burden, and shipping one native seed binary per platform does not scale.", html: pre(`new CPU or OS\n   no compiler-N binary exists here\n   need: some seed that runs everywhere`, [2]) },
      { title: "Wasm first", note: "Compile the compiler to one <code>compiler.wasm</code> and commit that as the seed. Any machine that can run wasm (a small interpreter is enough) can run the seed, which compiles the real compiler natively. Zig does exactly this. This is why a wasm backend is a natural first target for a language that wants to self-host.", html: pre(`compiler.L --[ compiler-N ]--> compiler.wasm      (one file, every platform)\n\non a new machine:\n  tiny wasm interpreter + compiler.wasm  -->  native compiler`, [0, 3]) },
    ],
  },
  aot: {
    title: "Who does what when new_user() runs",
    frames: [
      { title: "The source", note: "One line that allocates an object. Follow which parts are machine code generated from your program and which parts are prebuilt Rust.", html: pre(`let u = User { name: "ada", age: 36 };`, [0]) },
      { title: "Generated code: bump the cursor", note: "Cranelift emitted the allocation fast path inline. It reads the thread's allocation cursor, checks there is room, and moves the cursor forward. No call happens at all.", html: two("Your code (from module.o)", pre(`cur = worker.cursor\nif limit - cur >= 32:\n    worker.cursor = cur + 32\n    obj = cur`, [0, 1, 2, 3]), "Runtime (libbex2_runtime.a)", pre(`(not involved)`)) },
      { title: "Slow path: call the runtime", note: "If the buffer is full, the generated code calls an imported function. The call crosses from your code into Rust through a plain C calling convention.", html: two("Your code", pre(`else:\n    obj = call baml_rt_alloc(32)`, [1]), "Runtime", pre(`fn baml_rt_alloc(size) {\n    // get a new buffer,\n    // maybe run a collection\n}`, [0])) },
      { title: "The runtime needs to see your stack", note: "A collection must find every object your code still holds. The compiler emitted a <em>stack map</em> for this exact call site: a table saying which stack slots hold object references right now.", html: two("Your frame at this call", kv({ "slot 0": "reference (u.name)", "slot 1": "integer", "slot 2": "reference" }), "Stack map for this site", kv({ "return address": "0x1040", "reference slots": "0, 2" })) },
      { title: "Back in generated code: store fields", note: "Storing a reference into an object also runs a few inline instructions called a write barrier, which records that this region of the heap was modified. The collector uses that record to avoid rescanning everything.", html: two("Your code", pre(`obj.name = "ada"\ncard[obj >> 9] = dirty   ; write barrier\nobj.age  = 36`, [1]), "Runtime", pre(`(reads the card table\n at the next collection)`)) },
    ],
  },
};

export const CLASSIFY = {
  scalar: {
    title: "Can the allocation be removed?",
    prompt: "does the Point have to exist on the heap?",
    wrong: "Think about who else can reach the object, then try the other bin.",
    bins: ["Can be replaced by plain locals", "Must stay a heap object"],
    done: "The rule the BAML pass uses: an object can be dissolved into locals only if every mention of it is its creation, a copy to another local, a field read or write, or a drop.",
    items: [
      { code: `function len2(x: int, y: int) -> int {\n    let p = Point { x: x, y: y };\n    p.x * p.x + p.y * p.y\n}`, answer: 0, why: "<code>p</code> is created, its fields are read, and it is never seen again. The compiler replaces it with two integer locals and no allocation happens." },
      { code: `function make(x: int) -> Point {\n    let p = Point { x: x, y: 0 };\n    p\n}`, answer: 1, why: "The object is returned, so the caller needs a real object. It escapes the function. (If <code>make</code> is inlined into a caller that only reads fields, it can still disappear there.)" },
      { code: `function f(x: int) -> int {\n    let p = Point { x: x, y: 1 };\n    registry.push(p);\n    p.x\n}`, answer: 1, why: "<code>p</code> is passed to another function and stored in a longer-lived structure. Anyone might look at it later, so it has to exist." },
      { code: `function g(x: int) -> int {\n    let p = Point { x: x, y: 2 };\n    let q = p;\n    q.y = q.y + 1;\n    q.x + q.y\n}`, answer: 0, why: "A copy to another local and field writes are all on the allow-list. <code>p</code> and <code>q</code> are the same two integers." },
      { code: `class File {\n    fd: int\n    function cleanup(self) { close(self.fd) }\n}\nfunction h() -> int {\n    let f = File { fd: open("a.txt") };\n    f.fd\n}`, answer: 1, why: "The class has a <code>cleanup</code> finalizer. The runtime must call it when the object dies, so the object has to be real. BAML never scalar-replaces finalizable classes." },
      { code: `function k(x: int) -> int {\n    let p = Point { x: x, y: 3 };\n    let get = () -> p.x;\n    spawn worker(get);\n    0\n}`, answer: 1, why: "A closure captures <code>p</code> and is handed to another task. The object is now shared between threads, which is exactly what BAML's escape analysis is looking for." },
    ],
  },
  when: {
    title: "Compile time or run time?",
    prompt: "when is this decided?",
    wrong: "Ask whether the answer is knowable from the source alone, or only once the program is running. Then try the other bin.",
    bins: ["Ahead of time, by the compiler", "While the program runs, by the runtime"],
    done: "The split is the whole design of an ahead-of-time system: the compiler fixes everything it can prove, and leaves calls into the runtime for the rest.",
    items: [
      { code: `// Which machine instruction adds two ints`, answer: 0, why: "Instruction selection happens inside Cranelift when <code>baml pack</code> runs. The binary contains the chosen <code>add</code>." },
      { code: `// Which OS thread runs a task next`, answer: 1, why: "The work-stealing scheduler in <code>bex2_scheduler</code> decides this live, depending on which workers are idle." },
      { code: `// Which stack slots hold object references\n// at a given call site`, answer: 0, why: "The compiler knows the type of every local, so it writes this table (the stack map) into the binary. The collector only reads it." },
      { code: `// When to run a garbage collection`, answer: 1, why: "It depends on how fast the program allocates, which is only known while it runs." },
      { code: `// Whether shape.area() calls Circle.area\n// when the compiler can see shape = Circle {..}`, answer: 0, why: "Devirtualisation: the MIR optimiser proves the receiver's class and rewrites the interface call into a direct call." },
      { code: `// The concrete type behind T in\n// function first<T>(xs: T[]) -> T`, answer: 1, why: "BAML does not stamp out one copy of the function per type. Calls pass type arguments along, and the function consults them at run time when it needs to." },
    ],
  },
};

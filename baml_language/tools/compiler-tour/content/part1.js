// Modules 0 to 2: orientation, the front end, and MIR.
import { code, note, bridge, quiz, widget, fig, flow, table } from "../js/h.js";

export const orientation = {
  id: "start",
  title: "Orientation",
  summary: "The whole route on one page, and the three ways a language can be run.",
  pages: [
    {
      id: "pipeline",
      title: "The whole pipeline",
      lede: "A compiler is a chain of translators. Each one takes a representation that is good for humans and produces one that is a little better for machines.",
      html: `
<p>You already use a pipeline like this every day. <code>tsc</code> reads text, builds a tree, checks types, and writes JavaScript. Then a bundler joins modules, and V8 turns the result into machine code while it runs. The BAML compiler does all of those jobs, in one program, before the code ever runs.</p>
${widget("pipeline")}
<p>Three ideas recur at every stage, and the rest of the tour is these three ideas in more detail:</p>
<ul>
  <li><b>Lowering.</b> Each stage removes one kind of convenience. Parsing removes text. MIR removes nesting. Cranelift removes types and variables and leaves registers and bytes.</li>
  <li><b>Intermediate representations (IRs).</b> The data structure between two stages. BAML has several: a syntax tree, an AST, HIR, MIR, and then Cranelift's own IR.</li>
  <li><b>Linking.</b> Code is compiled in pieces that refer to each other by name. A linker replaces the names with real locations. BAML links twice: once at the MIR level and once at the machine-code level.</li>
</ul>
${fig(flow([{ t: "Source", s: ".baml" }, { t: "MIR", s: ".bcu per package", tone: "accent" }, { t: "Linked MIR", s: "whole program", tone: "accent" }, { t: "Object", s: "module.o" }, { t: "Executable", s: "one file", tone: "good" }]), "The artifacts you can find on disk. Everything left of MIR lives only in memory.")}
${bridge(`<p>Think of MIR as the <code>.js</code> + <code>.d.ts</code> output of a package: target-independent, cacheable, and what downstream packages consume. Think of the object file as a single bundled chunk that still has unresolved <code>import</code>s, and the native linker as the step that resolves them.</p>`)}
${quiz("order")}
${quiz("why-ir")}`,
      quizzes: {
        order: {
          type: "order",
          q: "Put the stages in the order a BAML function passes through them on its way to a native binary.",
          items: ["Lexing into tokens", "Parsing into a syntax tree", "Name resolution and type inference (HIR)", "Lowering to MIR basic blocks", "MIR linking across packages", "Cranelift code generation to an object file", "System linker produces the executable"],
          explain: "Types are checked before MIR exists, and packages are merged before any machine code is generated, so cross-package inlining can happen on MIR.",
        },
        "why-ir": {
          type: "text",
          q: "Why does a compiler use several intermediate representations instead of going straight from the syntax tree to machine code? Use an analogy from systems you have built if it helps.",
          rubric: "Each IR makes one kind of work easy: the syntax tree is good for editor features and error messages, HIR for name and type questions, MIR for optimisation and control-flow analysis because control flow is explicit and expressions are flat, and Cranelift IR for machine concerns like registers. Separate IRs also decouple front ends from back ends: one MIR can feed the bytecode VM, the Cranelift native backend, and a wasm backend, so N sources and M targets need N+M translators and not N*M. Stable IRs are also cache and serialisation boundaries (.bcu files). A good analogy is a layered protocol stack or an ETL pipeline with a normalised intermediate schema.",
        },
      },
    },
    {
      id: "run-modes",
      title: "Interpreter, JIT, or ahead of time",
      lede: "The same MIR can be executed in three different ways. Knowing which one you are in explains most performance and packaging questions.",
      html: `
${table([
  ["Strategy", "What ships", "Where time is spent", "You know it as"],
  ["<b>Interpreter / VM</b>", "Bytecode plus a program that loops over it", "Every operation pays for decode and dispatch, every time", "CPython, the old <code>bex_vm</code>"],
  ["<b>JIT</b>", "Source or bytecode plus a compiler inside the runtime", "Warm-up while hot code is compiled at run time", "V8, the JVM"],
  ["<b>AOT (ahead of time)</b>", "Machine code plus a runtime library with no compiler in it", "All compilation happens at build time", "Go, Rust, <code>baml pack --native</code>"],
])}
${widget("modes")}
<p>BAML has two of these. Plain <code>baml pack</code> appends your compiled bytecode to a prebuilt host binary that contains the VM. <code>baml pack --native</code> runs Cranelift and the system linker and produces a binary with no interpreter in it. This tour is about the second path.</p>
<h2>Cranelift is used as an AOT compiler here</h2>
<p>Cranelift is best known as the JIT inside Wasmtime. It is a library: you hand it a function in its IR and it returns machine code bytes. Whether those bytes are executed immediately (JIT) or written to a file (AOT) is up to the caller. BAML's <code>baml_cranelift</code> crate writes them to an object file.</p>
${note("key", "Consequence", `<p>An AOT binary cannot compile new code, because the compiler was left behind on the build machine. That is why <code>reflect.Package.compile</code>, which compiles BAML source at run time, works in the VM and is not implemented in native binaries today. It comes back in the wasm module of this tour.</p>`)}
${bridge(`<p>AOT against JIT is the same trade as server-side rendering against client-side rendering: do the expensive work once at build time and ship the result, or ship the machinery and do the work on every start.</p>`)}
${quiz("aot")}
${quiz("compile-fn")}`,
      quizzes: {
        aot: {
          type: "mc",
          q: "A native BAML binary starts faster than the same program in a JIT. What is the main reason?",
          options: ["Native binaries use a faster CPU mode", "Machine code was generated at build time, so there is no warm-up compilation at start", "AOT compilers always optimise better than JITs", "The garbage collector is disabled in native mode"],
          answer: 1,
          explain: "The work is moved to build time. A JIT can in fact optimise better on long-running code because it sees real behaviour; AOT wins on start-up and predictability.",
          hints: { 2: "Often the reverse: a JIT can specialise on values it observes at run time." },
        },
        "compile-fn": {
          type: "text",
          q: "Explain why a function that compiles BAML source at run time (<code>reflect.Package.compile</code>) is easy to support in a VM and hard to support in an AOT-compiled binary.",
          rubric: "In the VM the interpreter and usually the whole compiler front end are already inside the host binary, so new source can be compiled to bytecode and handed to the same interpreter loop. An AOT binary contains only machine code for the program plus a runtime library; the compiler (parser, type checker, MIR lowering, code generator) is not in it. To support runtime compilation the binary would need to embed the compiler and a way to make new code executable: a JIT emitting into executable memory, an interpreter fallback for the new code, or loading a newly produced module. It also needs the new code to agree with the already-compiled code on type IDs, layouts and runtime imports.",
        },
      },
    },
    {
      id: "memory",
      title: "Registers, stack, and heap",
      lede: "Three places a value can live while a program runs. Most of the later pages are about deciding which one, and about what goes wrong when the choice is forced.",
      html: `
<p>In JavaScript you never choose where a value lives, so the distinction stays invisible. A compiler has to choose for every value, and the three options differ in cost by orders of magnitude.</p>
${table([
  ["", "Registers", "Stack", "Heap"],
  ["What it is", "A few dozen 64-bit slots inside the CPU", "A contiguous block of memory per thread (or per task), used in strict last-in-first-out order", "A large pool of memory where objects can be created and die in any order"],
  ["Cost to use", "None: instructions operate on them directly", "One add or subtract on the stack pointer per call", "An allocation, a header per object, and later work for the collector"],
  ["Lifetime", "Until overwritten", "Until the function returns", "Until nothing points to it any more"],
  ["Who frees it", "Nobody", "Returning frees it automatically", "The garbage collector"],
  ["Holds", "Values being computed right now", "Locals that do not fit in registers, return addresses", "Anything that outlives the function that made it, or whose size is not fixed"],
])}
<h2>Watch one call</h2>
${widget("frames", { id: "memory" })}
<h2>Why the stack is so cheap</h2>
<p>Calls nest: the function called last always returns first. So "all memory in use by calls" is one contiguous region with a single moving edge, the <b>stack pointer</b>. Entering a function moves the edge by the frame's size; leaving moves it back. There is no bookkeeping, no search for free space, and no fragmentation.</p>
<p>The price is the rule that made it cheap. A frame dies when its function returns, so nothing that must live longer can be stored in it. That is what "escaping" means on the escape-analysis page: the value needs to outlive the frame.</p>
<h2>Why a pointer changes everything</h2>
<p>An integer in a frame is self-contained. A <b>pointer</b> is an address: its meaning depends on something elsewhere staying where it is and staying alive. Most of the machinery in a language runtime exists to keep pointers valid:</p>
<ul>
  <li>The collector must <em>find</em> every pointer to decide what is alive. That is what stack maps are for.</li>
  <li>If the collector <em>moves</em> an object, it must rewrite every pointer to it.</li>
  <li>If two threads share a pointer, they can touch the same object at the same instant. That is what the page on 128-bit atomics is about.</li>
</ul>
<h2>Where these show up in BAML</h2>
${table([
  ["Place", "In BAML native", "Size"],
  ["Registers", "Unboxed <code>int</code>, <code>float</code>, <code>bool</code> locals; one register is pinned to the worker's state", "about 30 on arm64, 16 on x86-64"],
  ["Stack", "One per task, not per OS thread. Suspending a task parks its whole stack.", "256 KiB each"],
  ["Heap", "Class instances, strings, arrays, maps, closures. Managed by <code>bex2_heap</code>.", "grows on demand"],
])}
<p>A stack of fixed size can run out. Deep recursion pushes frames until the edge passes the end of the block: a <b>stack overflow</b>. BAML checks for this at the start of every function by comparing the stack position with a limit, and raises a catchable error instead of crashing.</p>
${bridge(`<p>The stack is an arena allocator scoped to a request: allocate by bumping, free everything at once when the request ends. The heap is a general-purpose store with independent object lifetimes, which is why it needs something like reference tracking to know when to delete.</p>`)}
${quiz("where")}
${quiz("dangling")}`,
      quizzes: {
        where: {
          type: "mc",
          q: "A function creates a <code>User</code> object and returns it. Why can't the object's fields be stored in that function's stack frame?",
          options: ["Stack frames can only hold integers", "The frame is discarded when the function returns, but the caller still needs the object", "The stack is slower than the heap", "Objects are too large for the stack"],
          answer: 1,
          explain: "Lifetime decides. The frame's memory is reused by the very next call, so anything that must survive the return has to live elsewhere, and the frame holds only a pointer to it.",
          hints: { 2: "The reverse: the stack is the cheap one." },
        },
        dangling: {
          type: "text",
          q: "Explain why freeing stack memory needs no garbage collector but freeing heap memory does.",
          rubric: "Stack frames have nested lifetimes that follow the call structure: the most recently called function always returns first, so its frame is always at the edge of the stack, and freeing is just moving the stack pointer back; the compiler knows statically when each frame dies (at return). Heap objects have lifetimes independent of any call: they can be returned, stored in other objects or globals, and shared, so the program text does not say when the last reference disappears. Something has to determine at run time that no pointer to an object remains, which is what a tracing collector does by following pointers from roots (or what reference counting does incrementally). Languages without a collector push that job to the programmer (free) or to a static ownership system (Rust).",
        },
      },
    },
  ],
};

export const frontend = {
  id: "front",
  title: "Front end",
  summary: "Text to tokens to trees, then names and types. The part that also powers the editor.",
  pages: [
    {
      id: "lex-parse",
      title: "Lexing and parsing",
      lede: "The first two stages turn a string into a tree. Type in the box and watch both happen.",
      html: `
<p>A <b>lexer</b> groups characters into <b>tokens</b>: words, numbers, symbols. A <b>parser</b> arranges the tokens into a tree according to the grammar. The tree is what gives <code>a + b * c</code> its meaning: multiplication sits deeper, so it happens first.</p>
${widget("lab", { views: "tokens,tree", expr: "a + b * c" })}
<p>The parser in the lab uses <b>precedence climbing</b>, the same family of technique as real expression parsers: read an operand, then keep absorbing operators as long as they bind at least as tightly as the level you are at.</p>
<h2>What BAML does</h2>
<ul>
  <li>The lexer lives in <code>baml_syntax</code> and is generated by the <code>logos</code> crate. It never fails. Unknown characters become error tokens, and joining all tokens gives back the original text exactly.</li>
  <li>The parser (<code>baml_parser</code>, entry point <code>parse(text)</code>) produces a <b>lossless typed tree</b>: every comment and space is still reachable, and every node is a typed Rust struct stored in a flat arena.</li>
  <li>A required child that is absent is recorded as <code>Missing</code>, and unparseable regions become <code>Bogus</code> nodes. The tree always exists.</li>
</ul>
${note("key", "Why lossless and error-tolerant", `<p>The same parser serves the compiler, the formatter, and the language server. A formatter needs the comments. An editor needs a tree for a file that is broken right now, because you are in the middle of typing.</p>`)}
${bridge(`<p>Arena storage means nodes refer to each other by integer ID and live in a few big vectors. It is the same reason you would store a graph as tables with foreign keys instead of nested JSON: cheap to copy, cache-friendly, and easy to hash for change detection.</p>`)}
${quiz("prec")}
${quiz("lossless")}`,
      quizzes: {
        prec: {
          type: "mc",
          q: "In the tree for <code>a - b - c</code>, which operation is at the root?",
          options: ["The first minus, with <code>b - c</code> as its right child", "The second minus, with <code>a - b</code> as its left child", "Both are at the same level", "It depends on the values"],
          answer: 1,
          explain: "Subtraction is left-associative: it means <code>(a - b) - c</code>. The last operation performed is the root. Try it in the lab.",
          hints: { 0: "That tree would compute a - (b - c), which is a different number." },
        },
        lossless: {
          type: "mc",
          q: "Why does the BAML parser keep whitespace and comments and produce a tree even for invalid code?",
          options: ["To make compilation faster", "Because the same tree is used by the formatter and the editor, which need exact text and must work on half-typed files", "Because MIR needs comments", "Because Cranelift requires it"],
          answer: 1,
          explain: "The back end never sees any of this. Losslessness and error recovery exist for tooling.",
        },
      },
    },
    {
      id: "hir-types",
      title: "AST, HIR, and types",
      lede: "A tree says what was written. The next stages work out what it means: which declaration each name points to, and what type each expression has.",
      html: `
${fig(flow([{ t: "Syntax tree", s: "lossless" }, { t: "AST", s: "meaning only" }, { t: "HIR", s: "names resolved", tone: "accent" }, { t: "Types", s: "every expr typed", tone: "accent" }], { w: 150 }), "Each step answers one more question about the program.")}
<p>Watch the last two steps happen on a five-line function before reading how each stage is built:</p>
${widget("infer")}
<h2>AST: forget the punctuation</h2>
<p><code>baml_compiler2_ast</code> lowers the syntax tree into plain data: <code>Item</code> (function, class, enum, interface, type alias, let), <code>Expr</code>, and <code>Stmt</code>. It also removes syntactic sugar. The most BAML-specific case: a function with a prompt and a client is rewritten into an ordinary expression that constructs an <code>ai.FunctionSpec</code>. After this point an LLM function is not special syntax any more.</p>
<h2>HIR: resolve names</h2>
<p><code>baml_compiler2_hir</code> builds a tree of scopes and answers "what does this identifier refer to?", across files and packages. HIR stands for high-level IR: still shaped like the source, but with the cross-references filled in.</p>
<h2>Type inference</h2>
<p><code>baml_compiler2_hir_ty</code> walks each function body and assigns a type to every expression (<code>infer_body</code>). It is modelled on rust-analyzer's <code>hir-ty</code>. The output is a table from expression to type plus diagnostics. Everything after this stage may assume the program is well-typed.</p>
${code("BAML", `
function while_loops_fib(n: int) -> int {
    let a = 0;          // inferred: int
    let b = 1;          // inferred: int
    while (n > 0) {     // checked: bool
        n -= 1;
        let t = a + b;  // inferred: int
        b = a;
        a = t;
    }
    a                   // must match the declared return type
}`)}
${bridge(`<p>Up to here BAML and TypeScript do the same job. The difference is what happens next. <code>tsc</code> erases the types and emits JavaScript. BAML keeps them, and uses them to choose machine representations: an <code>int</code> local can live in a CPU register as a raw 64-bit integer, with no boxing and no type check at run time.</p>`)}
${quiz("erase")}`,
      quizzes: {
        erase: {
          type: "text",
          q: "TypeScript erases types when it emits JavaScript. BAML's native backend keeps using them after type checking. Give one concrete thing the later stages can do because the type of every local is known.",
          rubric: "Any of: choose an unboxed machine representation (an int in a 64-bit register, a float in a float register) instead of a tagged value, and skip run-time type checks; know exactly which locals and stack slots hold heap references so the compiler can emit precise stack maps for the garbage collector; resolve field accesses to fixed offsets; devirtualise an interface call when the receiver's class is known; decide which values need write barriers. A strong answer names the representation choice and the GC stack map.",
        },
      },
    },
    {
      id: "queries",
      title: "Incremental queries",
      lede: "The front end is not a batch job. It is a set of memoised functions that recompute only what an edit invalidated.",
      html: `
<p>If the compiler were a script that runs top to bottom, the editor would re-check the whole project on every keystroke. BAML's front end is built on <b>Salsa</b>, the same framework rust-analyzer uses. Each stage is a <b>query</b>: a pure function of its inputs whose result is cached.</p>
${code("the shape of it (simplified)", `
typed_tree(file)            -> syntax tree          // re-runs when the file's text changes
file_ast(file)              -> items                // re-runs when the tree changes
function_signature(func)    -> params and return    // per function
function_body(func)         -> HIR body             // per function
infer_function_body(func)   -> types                // depends on the body + callees' signatures`)}
<p>When you edit the body of one function, its <code>function_body</code> changes. Type inference for that function re-runs. Its <em>signature</em> did not change, so nothing that calls it is recomputed. That firewall between signature and body is the main trick.</p>
${widget("frames", { id: "salsa" })}
<p><code>baml_db</code> holds the database (<code>ProjectDatabase</code>). The Salsa world ends at MIR: lowering produces a plain, self-contained <code>BcuModule</code> with no pointers back into the database, and everything after that is ordinary batch code.</p>
${bridge(`<p>This is a build system inside a process: a dependency graph with content-based invalidation and early cutoff. If you know how Turborepo or Bazel skip tasks whose inputs hash the same, you know Salsa. The unit is a function call and the cache is in memory.</p>`)}
${quiz("firewall")}`,
      quizzes: {
        firewall: {
          type: "mc",
          q: "You change one line inside the body of <code>helper()</code> without touching its parameters or return type. Which cached results must be thrown away?",
          options: ["Everything in the project", "Type inference for every function that calls <code>helper</code>", "The parse of that file, and the body and inferred types of <code>helper</code>", "Nothing, bodies are not cached"],
          answer: 2,
          explain: "Callers depend on <code>helper</code>'s signature, which is unchanged, so their cached results are still valid. Salsa notices the signature query returned an equal value and stops there.",
          hints: { 1: "Callers only asked for the signature. Did it change?" },
        },
      },
    },
  ],
};

export const mir = {
  id: "mir",
  title: "MIR",
  summary: "The mid-level IR: basic blocks, locals, and the optimisations that run on them.",
  pages: [
    {
      id: "shape",
      title: "What MIR looks like",
      lede: "MIR removes nesting. Expressions become a flat list of simple assignments, and <code>if</code>, <code>while</code>, and <code>&amp;&amp;</code> become jumps between blocks.",
      html: `
<h2>Step 1: flatten expressions</h2>
<p>Switch between the tree and the MIR for the same expression. Each inner node of the tree becomes one statement that writes a numbered local.</p>
${widget("lab", { views: "tree,mir", expr: "a + b * c" })}
<h2>Step 2: make control flow a graph</h2>
<p>A <b>basic block</b> is a run of statements with one way in and one way out: nothing jumps into the middle and nothing leaves early. It ends with a <b>terminator</b> that says where to go next. Blocks plus the arrows between them form the <b>control-flow graph (CFG)</b>.</p>
<p>Here is a loop that sums 1 to <code>n</code>, as a CFG you can run:</p>
${code("BAML", `
function sum_to(n: int) -> int {
    let total = 0;
    let i = 1;
    while (i <= n) { total += i; i += 1; }
    total
}`)}
${widget("cfg")}
<h2>The real thing</h2>
<p>This is an actual snapshot from the test corpus. The source is one line, <code>let ok = a &amp;&amp; b &amp;&amp; c;</code>. Short-circuit evaluation has no operator in MIR. It is branches.</p>
${code("crates/baml_tests/snapshots/.../ns_short_circuit_locals/mir.snap (abridged)", `
fn user.fixtures.short_circuit_locals.chained_and(a: bool, b: bool, c: bool) -> bool {
    let _0: bool // return
    let _1: bool // a // param
    let _2: bool // b // param
    let _3: bool // c // param
    let _4: bool // ok

    bb0: { branch copy _1 -> [bb2, bb1]; }      // if a ...
    bb1: { _7 = const false; goto -> bb3; }     //   a was false: skip b entirely
    bb2: { _7 = copy _2;     goto -> bb3; }     //   a was true: result so far is b
    bb3: { _6 = copy _7; branch copy _6 -> [bb5, bb4]; }
    bb4: { _5 = const false; goto -> bb6; }
    bb5: { _5 = copy _3;     goto -> bb6; }
    bb6: { _4 = copy _5; _0 = copy _4; return; }
}`)}
<h2>The vocabulary</h2>
${table([
  ["Piece", "Meaning", "Examples from <code>baml_bcu/src/mir</code>"],
  ["Local", "A numbered variable. <code>_0</code> is the return slot, parameters start at <code>_1</code>.", "<code>_4</code>"],
  ["Place", "Somewhere a value can be read or written.", "<code>Local</code>, <code>Field</code>, <code>Index</code>, <code>Capture</code>, <code>Deref</code>"],
  ["Operand", "An input to an operation.", "<code>Copy(place)</code>, <code>Move(place)</code>, <code>Constant</code>"],
  ["Rvalue", "A computation producing a value. 32 kinds.", "<code>BinaryOp</code>, <code>Aggregate</code>, <code>MakeClosure</code>, <code>Len</code>, <code>Heap</code>"],
  ["Statement", "Something that happens inside a block and cannot jump.", "<code>Assign</code>, <code>Drop</code>, <code>StoreGlobal</code>"],
  ["Terminator", "The last thing in a block: where control goes.", "<code>Goto</code>, <code>Branch</code>, <code>Switch</code>, <code>Call</code>, <code>Await</code>, <code>Spawn</code>, <code>Throw</code>, <code>Return</code>"],
])}
<p>Two design choices are worth noticing:</p>
<ul>
  <li><b>Anything that can leave the function is a terminator.</b> A <code>Call</code> has a normal <code>target</code> block and an optional <code>unwind</code> block for when the callee throws. An <code>Await</code> is a terminator because the task may be suspended there. This makes "where can this function pause or fail?" a question you answer by looking at block ends only. The wasm backend depends on this.</li>
  <li><b>MIR locals are mutable.</b> <code>_2</code> is assigned several times in the loop above. This is the Rust-MIR style. Cranelift IR, later, is in SSA form where each value is assigned once.</li>
</ul>
${bridge(`<p>A CFG is a state machine: blocks are states, terminators are transitions. If you have drawn a workflow as boxes and arrows for a saga or a job orchestrator, you have drawn a CFG.</p>`)}
${quiz("terminator")}
${quiz("backedge")}
${quiz("explain-bb")}`,
      quizzes: {
        terminator: {
          type: "mc",
          q: "In BAML MIR, why is a function call a terminator and not an ordinary statement?",
          options: ["Calls are slow, so they are kept separate", "A call may throw, so control can continue at two different blocks (normal or unwind), and only terminators may choose a successor", "Because calls return values", "It is a historical accident"],
          answer: 1,
          explain: "The invariant is that statements never transfer control. A call has a normal successor and an unwind successor, so it must end the block.",
          hints: { 2: "Plenty of statements produce values. What can a call do that an addition cannot?" },
        },
        backedge: {
          type: "mc",
          q: "In the CFG widget, how can you tell there is a loop without reading the source?",
          options: ["There is a block with two outgoing edges", "There is an edge from a later block back to an earlier one", "The function has more than three blocks", "There is a <code>return</code>"],
          answer: 1,
          explain: "A back edge is the graph form of a loop. A block with two outgoing edges is only a branch (an <code>if</code> has one too).",
        },
        "explain-bb": {
          type: "text",
          q: "In your own words: what is a basic block, and why is it a useful unit for an optimiser or a code generator?",
          rubric: "A basic block is a straight-line sequence of statements with a single entry at the top and a single exit at the bottom (its terminator); if the first statement runs, all of them run, in order. That makes local reasoning trivial: inside a block there is no control flow, so facts established by one statement hold for the next. All control flow is on the edges between blocks, so analyses (liveness, reachability, loop detection, dominators) work on a small graph, and code generators can lay blocks out linearly and turn terminators into jumps.",
        },
      },
    },
    {
      id: "optimise",
      title: "Optimisation passes",
      lede: "An optimiser is a set of small rewrites, each obviously correct by itself, run repeatedly until nothing changes.",
      html: `
<p>Turn on the checkbox in the lab and try <code>a * 1 + 2 * 3</code>. Two rewrites fire: <b>constant folding</b> computes <code>2 * 3</code> at compile time, and an algebraic identity removes <code>* 1</code>.</p>
${widget("lab", { views: "mir,tree", expr: "a * 1 + 2 * 3" })}
<h2>The loop</h2>
<p>BAML's <code>optimize_body</code> runs a group of cleanup passes in a loop and stops when the number of blocks, locals, and statements no longer changes. One pass often exposes work for another: folding a constant can make a branch always-true, which makes a block unreachable, which makes a local unused.</p>
${table([
  ["Pass", "What it does", "Level"],
  ["Dead block elimination", "Removes blocks no edge reaches.", "all"],
  ["Copy propagation", "Replaces <code>_5 = copy _3; use(_5)</code> with <code>use(_3)</code>.", "all"],
  ["Dead store / dead local elimination", "Removes writes nobody reads.", "all"],
  ["Constant folding", "Evaluates operations on constants at compile time.", "O2"],
  ["Inlining", "Copies a small callee's body into the caller. Limits: callee up to 24 statements (96 for higher-order), depth 4.", "O2"],
  ["Devirtualisation", "Proves which class a receiver is, so an interface call becomes a direct call.", "O1+"],
  ["Scalar replacement", "Dissolves a non-escaping object into one local per field. Next page.", "O2"],
  ["Common subexpression elimination", "Reuses a value that was already computed.", "O2"],
  ["Loop-invariant hoisting, loop rotation", "Moves work out of loops; saves one jump per iteration.", "O2"],
])}
<p><code>baml pack</code> compiles at O2. The repository's optimiser ledger reports a geometric-mean speed-up of 1.48x across 78 workloads from these passes, and up to 17x on code that creates many small nested objects.</p>
<h2>Inlining is the enabler</h2>
<p>Most passes only look inside one function. Inlining removes the function boundary, so the others can see more. A getter that is inlined becomes a field read; a field read on an object created two lines earlier lets scalar replacement delete the object.</p>
${note("warn", "Optimisations have to respect what you can observe", `<p>BAML records trace spans for function calls. An inlined call would lose its span, so the inliner never touches LLM functions or code with trace configuration, and stack traces keep the inlined frames through a side table. With hot reload on, user functions are not inlined at all, because a function that was copied into its callers can no longer be swapped.</p>`)}
<h2>They run twice</h2>
<p>The passes exist in two places: per package during MIR lowering, and again in the MIR linker once all packages are merged. The second run is what allows a function from one package to be inlined into another. That is the BAML equivalent of link-time optimisation.</p>
${bridge(`<p>This is what Terser and esbuild do when they minify: constant folding, dead-code removal, inlining. The difference is that a typed IR with explicit control flow lets the compiler prove much more.</p>`)}
${quiz("fixpoint")}
${quiz("inline-hot")}`,
      quizzes: {
        fixpoint: {
          type: "mc",
          q: "Why are the cleanup passes run in a loop until nothing changes, instead of once each?",
          options: ["To use more CPU cores", "Because one pass's output can create new opportunities for another pass", "Because passes are unreliable and may miss things at random", "Because MIR is mutable"],
          answer: 1,
          explain: "Folding exposes dead branches, dead branches expose dead locals, and so on. Running to a fixed point picks up the whole cascade.",
        },
        "inline-hot": {
          type: "text",
          q: "With hot reload enabled, the BAML optimiser refuses to inline user functions. Explain why inlining and hot-swapping a function are in conflict.",
          rubric: "Inlining copies the callee's body into every caller, so after inlining there is no single place where the function's code lives and callers no longer go through a call that can be redirected. Hot swap works by replacing a function's definition so that subsequent calls reach the new version; callers that contain a stale inlined copy would keep running the old code. To stay correct the optimiser must keep real calls to anything that can be swapped (standard library functions, which are not swapped, can still be inlined). The general point: an optimisation bakes in an assumption (the callee's body is fixed), and it is only valid while that assumption holds.",
        },
      },
    },
    {
      id: "escape",
      title: "Escape analysis and scalar replacement",
      lede: "The cheapest allocation is the one that never happens. To remove one, the compiler has to prove nobody else can ever see the object.",
      html: `
<h2>What "escape" means</h2>
<p>A value <b>escapes</b> a region of code if something outside that region can get a reference to it. Returning it, storing it in a global or in another object, passing it to an unknown function, or capturing it in a closure all make it escape.</p>
<p>Escape analysis is the proof that a value does <em>not</em> escape. What you do with the proof varies:</p>
${table([
  ["If a value does not escape…", "…the compiler may", "Who does this"],
  ["the function", "put it on the stack, or dissolve it into locals", "Go (stack allocation), the JVM and BAML (scalar replacement)"],
  ["the thread", "skip locks and atomic operations when touching it", "BAML's <code>escape.rs</code>, the JVM (lock elision)"],
])}
<h2>What BAML does with it</h2>
<p>BAML uses both rows, as two separate mechanisms:</p>
<ul>
  <li><b>Scalar replacement</b> (<code>optimize/scalar_replace.rs</code>) removes the allocation of a class instance when every mention of it is one of four harmless things: its creation, a copy to another local, a field read or write, or a drop. The object becomes one local per field. There is no separate "allocate on the stack" pass; the object stops existing.</li>
  <li><b>Thread-escape analysis</b> (<code>escape.rs</code>) is a points-to analysis that finds objects no other task can reach. BAML tasks run in parallel on several OS threads, so object slots are normally read and written with atomic 128-bit operations. For objects proven thread-local, the backend can use plain loads and stores. The loop optimiser also needs this proof before hoisting a field read out of a loop: if another thread could write the field, hoisting would be wrong.</li>
</ul>
${code("before and after scalar replacement", `
// before                                  // after
_3 = Point { x: copy _1, y: copy _2 };     _3x = copy _1;
_4 = Mul(copy _3.x, copy _3.x);            _3y = copy _2;
_5 = Mul(copy _3.y, copy _3.y);            _4 = Mul(copy _3x, copy _3x);
_0 = Add(move _4, move _5);                _5 = Mul(copy _3y, copy _3y);
                                           _0 = Add(move _4, move _5);`)}
<p>After this, copy propagation removes <code>_3x</code> and <code>_3y</code> too, and the function is three arithmetic instructions.</p>
<h2>Play the analysis</h2>
${widget("classify", { id: "scalar" })}
${note("key", "Why a garbage-collected language cares", `<p>Allocation in BAML is cheap (a pointer bump, as you will see), but every object still costs a header, a later trace by the collector, and memory traffic. Code that builds small temporary objects in a loop benefits the most. That is the 17x case in the ledger.</p>`)}
${bridge(`<p>Thread-escape analysis is the compiler proving that a piece of state is not shared, so no coordination is needed. It is the static version of "this data is owned by one actor, so no lock".</p>`)}
${quiz("escapes")}
${quiz("two-uses")}`,
      quizzes: {
        escapes: {
          type: "mc",
          q: "Which of these does <em>not</em> make an object escape the function that created it?",
          options: ["Returning it", "Reading one of its fields into a local integer", "Storing it into a field of a parameter", "Passing it to a function the compiler cannot see into"],
          answer: 1,
          explain: "Reading a field copies a value out; no reference to the object itself leaves. The other three hand a reference to code outside the function.",
        },
        "two-uses": {
          type: "text",
          q: "BAML uses escape information for two different optimisations. Name both and say what each one saves.",
          rubric: "1) Scalar replacement: when a class instance never leaves the function (only created, copied between locals, field-accessed, dropped), the object is replaced with one local per field, saving the heap allocation, the object header, and later GC work; classes with a cleanup finalizer are excluded. 2) Thread-escape (thread-locality) analysis: a points-to analysis proving an object cannot be reached by another task/thread, which lets the backend skip atomic operations or locks on its fields and lets the loop optimiser hoist field reads out of loops safely. A good answer distinguishes escaping the function from escaping the thread.",
        },
      },
    },
  ],
};

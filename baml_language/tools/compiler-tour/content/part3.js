// Modules 6 and 7: the WebAssembly backend and the wider topics.
import { code, note, bridge, quiz, widget, fig, flow, layers, table } from "../js/h.js";

const BRANCH = note(
  "plan",
  "Status of what this module describes",
  `<p>The wasm backend lives on a working branch (<code>trusting-noether-e1d862</code>) and is not committed, so the crates named here (<code>baml_wasm</code>, <code>bex2_wasm</code>, <code>baml_native_plan</code>) are not in the checkout this tour ships with. The design is described from that branch's <code>WASM_BACKEND.md</code> and hand-off notes. Numbers are from its last full test run.</p>`,
);

export const wasm = {
  id: "wasm",
  title: "The wasm backend",
  summary: "A second way out of linked MIR: what WebAssembly forbids, and how the design works around it.",
  pages: [
    {
      id: "machine",
      title: "WebAssembly as a compile target",
      lede: "Wasm is a made-up CPU designed to be validated quickly and sandboxed completely. Three of its rules shape the whole backend.",
      html: `
<h2>Rule 1: a stack machine</h2>
<p>There are no registers. Instructions pop their inputs from an implicit operand stack and push their result. Step through the expression you have been following:</p>
${widget("lab", { views: "wasm,clif,tree", expr: "a + b * c" })}
<p>Good news for a compiler writer: there is no register allocation to do. The wasm engine (V8, Wasmtime) does that when it compiles the module to real machine code.</p>
<h2>Rule 2: structured control flow only</h2>
<p>Wasm has no <code>goto</code>. It has <code>block</code>, <code>loop</code>, and <code>if</code>, which nest, and <code>br</code>, which can only jump outward to an enclosing construct. MIR is an arbitrary graph of blocks. So the backend needs a <b>structuring</b> pass that rebuilds nested loops and blocks from the graph.</p>
${code("the sum_to loop, structured", `
(block $exit
  (loop $top
    ;; bb1: if !(i <= n) leave the loop
    (br_if $exit (i64.gt_s (local.get $i) (local.get $n)))
    ;; bb2: body
    (local.set $total (i64.add (local.get $total) (local.get $i)))
    (local.set $i     (i64.add (local.get $i) (i64.const 1)))
    (br $top)))               ;; the back edge
;; bb3
(local.get $total)`)}
<p>This is always possible for <em>reducible</em> graphs, which is what structured source code produces. BAML's MIR crate already has a reducibility check.</p>
<h2>Rule 3: the call stack is hidden</h2>
<p>Wasm code can use its own locals and one big byte array called <b>linear memory</b>. It cannot see return addresses, cannot read another frame's locals, and cannot change the stack pointer. This is the sandbox guarantee. It breaks two things the native backend relies on:</p>
${table([
  ["Native technique", "Why it fails on wasm", "Replacement"],
  ["Switch stacks to suspend a task", "no access to the stack pointer", "compile functions so they can return and be re-entered"],
  ["Collector walks the stack using stack maps", "locals on the wasm stack are invisible", "keep references somewhere the collector can read: linear memory"],
])}
${bridge(`<p>Wasm is to machine code what a container is to a host: the guest gets a restricted, uniform interface, and gives up direct access to the things that make isolation hard. Compiling to it feels like porting a service that used raw sockets to one that may only speak HTTP.</p>`)}
${quiz("structured")}
${quiz("hidden")}`,
      quizzes: {
        structured: {
          type: "mc",
          q: "MIR's <code>goto -&gt; bb1</code> from the loop body has no direct wasm equivalent. What does it become?",
          options: ["A <code>call</code> to block 1", "A <code>br</code> to an enclosing <code>loop</code> label", "A jump to a numeric address", "It cannot be expressed, so loops are unrolled"],
          answer: 1,
          explain: "Branching to a <code>loop</code> label jumps to the loop's start; branching to a <code>block</code> label jumps to its end. Those are the only jumps wasm has, and structuring arranges the code so they suffice.",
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
      lede: "The backend emits WebAssembly directly from linked MIR. It reuses the front end, the MIR linker, and most of the runtime, and replaces only the code generator and the scheduler's core.",
      html: `
${BRANCH}
<h2>The options that were considered</h2>
${table([
  ["Option", "Idea", "Verdict"],
  ["<b>A. Direct emitter</b>", "Write a new backend: MIR in, wasm out.", "Chosen: best speed and smallest output, because the engine's own compiler optimises the result."],
  ["B. Interpreter in wasm", "Compile to Cranelift's Pulley bytecode and ship an interpreter compiled to wasm.", "Least work, but every operation pays interpreter overhead, and the interpreter is dead weight in every module."],
])}
<p>Cranelift itself cannot help: it generates machine code for real CPUs and has no WebAssembly target.</p>
${fig(flow([{ t: "Linked MIR", s: "shared", tone: "accent" }, { t: "Plan", s: "baml_native_plan", tone: "accent" }, { t: "Emit", s: "baml_wasm", tone: "violet" }, { t: "Link modules", s: "program + runtime", tone: "violet" }, { t: ".wasm + .mjs", s: "", tone: "good" }], { w: 140 }), "Blue is shared with the native backend. Violet is new.")}
<h2>Sharing the plan</h2>
<p>Before generating code, the native backend decides which functions are reachable, how static metadata is laid out, and which runtime functions the program imports. None of that depends on the target. On the branch it was moved into a new crate, <code>baml_native_plan</code>, which both backends call. The move was checked by confirming the native output stayed byte-identical across 102 object files.</p>
<h2>Suspending without a stack</h2>
<p>This is the hard part. Step through both solutions side by side:</p>
${widget("frames", { id: "suspend" })}
<p>The emitter does this in passes:</p>
<ol>
  <li><b>Site planning.</b> Find every terminator where the function might pause: <code>Await</code>, suspending heap calls, and calls to functions that may themselves pause. This is cheap because MIR made all of them terminators.</li>
  <li><b>Spill planning.</b> For each site, compute which locals are needed afterwards. Only those are written to the task's frame in linear memory.</li>
  <li><b>Structuring.</b> Turn the block graph into nested <code>block</code>/<code>loop</code>.</li>
  <li><b>Resume dispatch.</b> Add a jump table at the function's entry that goes to the right site and reloads the spilled locals.</li>
</ol>
<p>On the runtime side the scheduler becomes <b>stackless</b>: a driver loop that picks a runnable task and calls into it. Each task has a small stack in linear memory for its frames, which is also where the collector finds its roots. That solves both broken techniques with one structure.</p>
${note("warn", "A real bug this design produced", `<p>After a call returns, a function that was resumed reloads its spilled locals. An early version reloaded a slot on top of the call's own result, replacing the fresh return value with a stale one. It was found by adversarial testing and has a regression test. Bugs of this kind (wrong value live across a suspension) are the characteristic failure of state-machine transforms.</p>`)}
${bridge(`<p>Spilling live locals at a suspension point is checkpointing: persist exactly the state needed to continue, yield the worker, and restore on resume. A durable workflow engine does the same thing with a database where this does it with linear memory. Spill planning is deciding what belongs in the checkpoint.</p>`)}
${quiz("why-terminators")}
${quiz("optionb")}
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
        "spill-min": {
          type: "text",
          q: "At a suspension site the emitter saves only some locals to linear memory. Which ones, and why does saving fewer matter?",
          rubric: "Only the locals that are live across the site: those whose current value may still be read after the function resumes. Locals that are dead (never read again, or always overwritten before the next read) and the value being produced by the awaited operation itself need not be saved. This is a liveness analysis over the CFG. Saving fewer matters because every spilled local costs a store before the site and a load after it, on every execution of that path whether or not it actually suspends, plus frame space per task; smaller spill sets make code both smaller and faster. (On the branch, an optimised spill planner reduced program module size by about 37%.) Correctness needs the set to be a superset of the truly live locals.",
        },
      },
    },
    {
      id: "packaging",
      title: "Linking, the file system, and what works",
      lede: "The native backend borrows the operating system's linker and file system. In a browser there is neither, so the wasm path brings its own.",
      html: `
${BRANCH}
<h2>A linker for wasm modules</h2>
<p>There are two wasm modules to begin with: the <b>runtime</b> (the Rust <code>bex2_*</code> crates compiled to <code>wasm32</code>) and the <b>program</b> (emitted from your MIR). The program imports runtime functions by name, exactly as <code>module.o</code> did. A purpose-built module linker merges them into one file:</p>
<ol>
  <li>Combine the two modules' functions, types, and data, and renumber every index. This is relocation again, on wasm's index spaces instead of addresses.</li>
  <li>Resolve the program's imports to the runtime's exports, turning them into direct calls.</li>
  <li>Starting from the exports, mark every reachable function and data segment and drop the rest.</li>
</ol>
<p>Step 3 is what keeps modules small. A hello-world module went from 2.26 MB to 666 KB (253 KB gzipped) as unreachable runtime code and data were removed.</p>
<h2>What gets written</h2>
<p><code>baml pack --wasm</code> writes two files: <code>name.wasm</code>, the merged module, and <code>name.mjs</code>, a JavaScript loader that instantiates it and provides the host functions the module imports.</p>
<h2>No operating system</h2>
${fig(layers([
  { t: "BAML program", s: "calls fs.read, http.get, time.sleep as usual", tone: "accent" },
  { t: "Standard library (std_* crates on wasm32)", s: "same Rust code as native wherever possible" },
  { t: "Virtual file system  ·  host fetch  ·  host timers", s: "an in-memory tree of files; HTTP delegated to the host", tone: "violet" },
  { t: "The host: a JS engine", s: "provides only what the loader passes in" },
]), "The same layering as native, with the bottom two layers replaced.")}
<p>A wasm module can do nothing but compute unless the host hands it functions. So file access goes to a <b>VFS</b>, a file tree held in memory that the host can populate, and HTTP requests are forwarded to the host's <code>fetch</code>. Because the scheduler is a driver loop, waiting for a fetch means the task returns to the driver and is made runnable again when the host's promise resolves.</p>
<h2>Where it stands</h2>
${table([
  ["Area", "State on the branch"],
  ["End-to-end suite under Node", "100 of 103 programs pass. The other three need WebSockets, a shell, or a user Rust crate, which have no wasm equivalent."],
  ["Native suite after the shared-plan refactor", "103 of 103"],
  ["<code>reflect.Package.compile</code>", "Written, never run on wasm. It needs the compiler itself inside the module, and a way to load the code it emits."],
  ["Recursion depth", "About 1,485 frames for a small function at the default stack size, well below native."],
  ["Out of memory", "Traps instead of raising a BAML panic."],
  ["Performance", "Not yet measured."],
])}
${note("key", "Why runtime compilation is more natural here than in native", `<p>A native binary would need a JIT to run freshly compiled code. A wasm host can instantiate a new module at any time. So <code>reflect.Package.compile</code> on wasm can run the compiler inside the module, emit a new program module, and ask the host to load it next to the first one, sharing the same memory. That is also the first step towards the compiler compiling itself, which is the last page of this tour.</p>`)}
${bridge(`<p>The VFS is dependency injection for the operating system. BAML's standard library already goes through a <code>SysOps</code> interface, which is how the existing browser playground (<code>sys_wasm</code>, <code>bridge_wasm</code>) works. The wasm backend plugs a different implementation into the same socket.</p>`)}
${quiz("merge")}
${quiz("vfs")}`,
      quizzes: {
        merge: {
          type: "mc",
          q: "What does the wasm module linker do that most reduces the size of the output?",
          options: ["Compresses the file with gzip", "Starts from the exports and removes every function and data segment that nothing reachable refers to", "Renames functions to shorter names", "Removes the runtime entirely"],
          answer: 1,
          explain: "It is the same reachability idea as <code>--gc-sections</code> and as the garbage collector, applied to code at build time.",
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
      lede: "Single instruction, multiple data: one CPU instruction that works on 16 or 32 bytes at a time. It is why tools like ripgrep feel instant.",
      html: `
<h2>The idea</h2>
<p>CPUs have wide registers (128 bits with arm64 NEON, x86 SSE2, and wasm <code>simd128</code>; 256 with AVX2) and instructions that treat one as a row of small values. "Compare these 16 bytes with those 16 bytes" is a single instruction that produces 16 results.</p>
${widget("simd")}
<h2>The pattern behind fast search</h2>
<p>Almost every SIMD text routine is the same four steps:</p>
${code("find the first occurrence of a byte", `
needle16 = splat(needle)                  // 16 copies of the byte in one register
for each 16-byte chunk of the haystack:
    eq   = compare_equal(chunk, needle16) // 16 results at once: 0xFF or 0x00 per lane
    mask = bitmask(eq)                    // squeeze to a 16-bit integer, one bit per lane
    if mask != 0:
        return position + trailing_zeros(mask)`)}
<p>The bgrep page you linked shows this routine written in the Blood language. Its prefilter looks for <em>two</em> bytes of the search string at their known distance apart, ANDs the two masks, and only then runs the real comparison on each surviving candidate. Rare byte pairs make the candidate list tiny, so the regex engine proper rarely runs. That is the "packed pair" technique from Rust's <code>memchr</code> crate. For many patterns at once it uses Teddy, which applies the same idea with small lookup tables.</p>
<h2>Why the language matters</h2>
<p>SIMD instructions differ per CPU. The usual approach, which the bgrep page attributes to <code>memchr</code>, is one hand-written backend per instruction set (SSE2, AVX2, NEON, simd128), each in <code>unsafe</code> code, chosen by a CPU check at run time. Blood's claim is that one portable routine written against <code>std.simd</code> is lowered by the compiler to NEON, AVX2, or wasm simd128, and that the bounds of every 16-byte load are proven from the loop condition, so no <code>unsafe</code> is needed.</p>
<p>For a compiler, that means three things have to exist: vector types in the IR (Cranelift has them, such as <code>i8x16</code>), instruction selection rules that map vector operations to each CPU's instructions, and a way for the language to expose them.</p>
${note("warn", "Where BAML is", `<p>BAML's Cranelift backend emits no vector instructions today; the lowering never creates a vector type. Its 128-bit values are a different thing: one scalar header-plus-payload pair. SIMD does appear inside the Rust runtime wherever Rust's own libraries use it, for example in string searching. The bgrep numbers are the vendor's own measurements and are best read as claims.</p>`)}
${bridge(`<p>SIMD is batching at the instruction level. The reasoning is the one you apply to network round trips: the per-operation overhead dominates, so do sixteen per trip.</p>`)}
${quiz("mask")}
${quiz("prefilter")}`,
      quizzes: {
        mask: {
          type: "mc",
          q: "After a 16-byte compare, the routine turns the result into a 16-bit mask and counts trailing zeros. What does that count give you?",
          options: ["The number of matches in the chunk", "The index within the chunk of the first matching byte", "The length of the haystack", "Whether the CPU supports SIMD"],
          answer: 1,
          explain: "Bit <em>k</em> of the mask is set if byte <em>k</em> matched. The number of zero bits below the lowest set bit is that byte's index.",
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
      lede: "The phrase on the bgrep page is a statement about dependencies. It is worth being exact about which layer it describes.",
      html: `
<p>The page says bgrep is written "end to end in safe Blood: zero <code>unsafe</code>, zero C dependencies, zero PCRE2", and that the binary "links only libSystem". The comparison it draws is with tools that link C libraries such as PCRE2 for regex or zlib and zstd for decompression.</p>
<h2>Four layers where C can appear</h2>
${table([
  ["Layer", "Question", "bgrep's claim", "BAML native today"],
  ["Application source", "Is any of the program written in C?", "No", "No: BAML source"],
  ["Libraries linked in", "Does it link C libraries for its features?", "No: regex, walker, and gzip/zstd decoding are in Blood", "Mostly no. The runtime is Rust with no C files. The exception is TLS: <code>std_http</code> and <code>std_ws</code> use <code>rustls</code> with <code>aws-lc</code>, which is C and assembly."],
  ["System interface", "How does it reach the kernel?", "Through libSystem on macOS, which is the system's C library", "Through libc. The runtime crates depend on the <code>libc</code> crate, and the link line adds <code>-lm -lpthread -ldl</code>."],
  ["Toolchain", "Is a C toolchain needed to build?", "Not stated on the page", "Yes: <code>baml pack --native</code> invokes <code>cc</code> as the linker driver."],
])}
<p>So "zero C" on that page covers the first two rows. It says nothing about the Blood compiler or its runtime, and the binary still talks to the operating system through the platform's C library, as nearly every program on macOS must.</p>
<h2>Why people care</h2>
<ul>
  <li><b>Memory safety.</b> A dependency written in C is outside the safe language's guarantees. A bug in it is a bug in your program.</li>
  <li><b>Building and cross-compiling.</b> C dependencies need a C compiler, headers, and often CMake for each target. A pure dependency tree builds with one tool.</li>
  <li><b>Static linking and size.</b> Fewer dynamic libraries to find at start-up, and the dead-stripping from the linking module can see through everything.</li>
  <li><b>Whole-program optimisation.</b> The compiler cannot inline across a language boundary.</li>
</ul>
<h2>What it would take for BAML</h2>
<p>A pure-compute BAML binary is already free of C in the first two rows: the test from the linking module shows the TLS stack is left out when unreachable. Going further would mean a TLS implementation with no C, and a built-in linker so <code>cc</code> is not needed. The wasm backend is the one place BAML already has both: its module linker is its own, and a wasm module has no libc underneath it, only the host's imports.</p>
${quiz("claim")}`,
      quizzes: {
        claim: {
          type: "mc",
          q: "A tool's page says the binary has \"zero C\" and \"links only libSystem\". Which statement is consistent with both?",
          options: ["The binary makes no use of any C code at any level", "The program and the libraries compiled into it contain no C, and it calls the operating system through the platform's standard C library", "The compiler that built it was not written in C", "The program cannot be run on Linux"],
          answer: 1,
          explain: "libSystem is macOS's C library. The claim is about the application's source and its bundled dependencies, which is the part the authors control.",
        },
      },
    },
    {
      id: "bootstrap",
      title: "Bootstrapping and self-hosting",
      lede: "A self-hosted compiler is written in the language it compiles. Getting there, and staying buildable afterwards, is a problem with a neat wasm-shaped answer.",
      html: `
${widget("frames", { id: "bootstrap" })}
<h2>Why languages do it</h2>
<ul>
  <li>The compiler is a large, demanding program. Writing it in the language is the best test the language will get.</li>
  <li>The people who work on the compiler use the language every day, and feel its problems first.</li>
  <li>Improvements compound: a better optimiser makes the compiler itself faster.</li>
</ul>
<h2>Why wasm first</h2>
<p>The lasting cost of self-hosting is the seed: to build version N you need a binary of version N-1, for your platform. Three ways to handle that:</p>
${table([
  ["Approach", "Cost"],
  ["Keep the original compiler (in Rust, C++, …) working forever", "Two compilers to maintain, and the old one must accept the whole current language."],
  ["Download a prebuilt native binary of the previous version", "One binary per platform, and you must trust opaque binaries. A new platform has nothing to download."],
  ["Commit one <code>compiler.wasm</code> as the seed", "One file for every platform. Needs only a small wasm interpreter, which is a few thousand lines of portable code."],
])}
<p>Zig took the third route: its repository contains a wasm build of the compiler, and bootstrapping starts by running that blob. A wasm seed is also deterministic and sandboxed, which helps with reproducible builds.</p>
<h2>What this means for BAML</h2>
<p>BAML's compiler is written in Rust, so it is at stage 0. Self-hosting is not a current plan in the repository. But the pieces of this tour line up along that road:</p>
<ol>
  <li><b>A wasm backend</b>, so BAML code can run anywhere a wasm engine does.</li>
  <li><b><code>reflect.Package.compile</code> on wasm</b>, which needs the compiler running <em>inside</em> a wasm module and producing new modules. At that point the (Rust) compiler has been compiled to wasm and is driving itself there.</li>
  <li><b>Compiler components written in BAML</b>, compiled by the existing compiler: stage 1.</li>
  <li><b>The fixed-point check</b>: the BAML-written compiler compiles itself and the output matches.</li>
</ol>
${note("warn", "The trust problem", `<p>A compiler binary can contain behaviour that is absent from its source and that it copies into every compiler it builds. This is Ken Thompson's "Reflections on Trusting Trust". A self-hosted compiler has no independent second opinion unless you keep one, which is one argument for a small, auditable seed and for reproducible builds that different parties can compare.</p>`)}
${bridge(`<p>Bootstrapping is the cold-start problem. A cluster whose control plane runs on the cluster needs some way to come up from nothing; so does a compiler that needs itself. The wasm seed is a golden image small and portable enough to keep in version control.</p>`)}
${quiz("stages")}
${quiz("fixed")}
${quiz("seed")}`,
      quizzes: {
        stages: {
          type: "order",
          q: "Put the steps of bootstrapping a self-hosted compiler in order.",
          items: ["Write the first compiler in an existing language", "Rewrite the compiler in the new language", "Build the rewritten compiler using the first compiler", "Use that build to compile its own source", "Rebuild once more and check the two outputs are identical"],
          explain: "The final step is the fixed-point check: a compiler that reproduces itself exactly.",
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

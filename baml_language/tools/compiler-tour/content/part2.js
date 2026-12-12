// Modules 3 to 5: linking and artifacts, Cranelift, and the runtime.
import { code, note, bridge, quiz, widget, fig, flow, layers, table } from "../js/h.js";
import { ARCH_BUILD } from "./data.js";

export const linking = {
  id: "link",
  title: "Linking and artifacts",
  summary: "How separately compiled pieces become one program, and which files end up on disk.",
  pages: [
    {
      id: "mir-link",
      title: "The MIR linker and .bcu files",
      lede: "Each package is compiled to MIR on its own. Before any machine code is generated, the packages are merged into a single program.",
      html: `
<h2>The per-package artifact</h2>
<p>Lowering a package produces a <code>BcuModule</code>, a "BAML compilation unit". It is written to disk as two files:</p>
${table([
  ["File", "Contains", "TypeScript analogue"],
  ["<code>.bcu</code>", "The MIR of every function, plus tables of the types, globals, and functions the package defines and the ones it imports.", "the emitted <code>.js</code>"],
  ["<code>.bmeta</code>", "Only the package's public interface.", "the <code>.d.ts</code>"],
])}
<p>Both are wrapped in the same envelope, defined in <code>baml_artifact</code>:</p>
${code("artifact layout", `
"BAMLART\\0"          8 bytes of magic, so tools can recognise the file
format version       u32 (48 at the time of writing)
header length        u64
header               build fingerprint, kind, payload length, SHA-256 hash
payload              the module, serialised with Borsh`)}
<p>The version number is bumped whenever the format changes, and a compiler refuses to read artifacts from a different version. The hash catches corruption and makes artifacts usable as cache entries.</p>
<h2>The problem linking solves</h2>
<p>Inside one <code>.bcu</code>, things are referred to by small integer IDs: function 3, type 7. Those numbers are local to the package. Package A's function 3 and package B's function 3 are unrelated, and a call from A into B is recorded as "import number 2, whose name is <code>b.parse</code>".</p>
${fig(flow([{ t: "a.bcu", s: "funcs 0..5" }, { t: "b.bcu", s: "funcs 0..9" }, { t: "MIR linker", s: "renumber + resolve", tone: "accent" }, { t: "LinkedMirProgram", s: "funcs 0..15", tone: "good" }], { w: 160 }), "After linking there is one ID space. A's function 3 is still 3; B's function 3 is now 9.")}
${widget("renumber")}
<p><code>baml_mir_linker</code> does this in three phases:</p>
<ol>
  <li><b>Plan</b> (sequential). Check that each module matches the interface digest its dependents were compiled against. Decide the order in which package initialisers run, so a package's globals are set up before anything that uses them. Compute each package's offset into the global ID space.</li>
  <li><b>Relocate</b> (parallel). Rewrite every ID in every function body from package-local to global, replacing imports with the real target. Concatenate.</li>
  <li><b>Optimise.</b> Run the MIR passes again, now across package boundaries.</li>
</ol>
${bridge(`<p>Phase 1 is a topological sort of a dependency graph, the same one a service orchestrator does for start-up order. Phase 2 is what a bundler does when it hoists modules into one scope and rewrites <code>import { parse } from "b"</code> into a direct reference. The digest check is a schema-compatibility check between a producer and a consumer.</p>`)}
${quiz("ids")}
${quiz("digest")}`,
      quizzes: {
        ids: {
          type: "mc",
          q: "Why can't the code generator simply compile each <code>.bcu</code> file separately using the IDs it contains?",
          options: ["The IDs are encrypted", "IDs are package-local, so the same number means different things in different files and cross-package references are only names", "Cranelift cannot read Borsh", "It could, linking is only for optimisation"],
          answer: 1,
          explain: "Relocation turns local indices into positions in one global table and resolves imports. Only then does every reference mean one thing.",
        },
        digest: {
          type: "text",
          q: "The MIR linker verifies that each module matches the <code>.bmeta</code> digest its dependents were compiled against. What could go wrong without this check? Relate it to a distributed-systems failure you know.",
          rubric: "Package A was compiled against a particular version of package B's interface: field order and count of classes, function signatures, enum variants. If B is rebuilt with a different interface and A is not recompiled, A's MIR would contain stale assumptions (wrong field index, wrong argument count or types), producing memory-unsafe or silently wrong behaviour after linking, with no error. The digest check turns that into a link-time error. It is the same as schema or API version skew between a client and a server: a consumer deserialising with an outdated schema, or mismatched protobuf definitions, which is why you pin or validate schema versions.",
        },
      },
    },
    {
      id: "native-link",
      title: "Object files and the native linker",
      lede: "Cranelift's output is not a program yet. It is an object file: machine code with holes in it and a list of what belongs in the holes.",
      html: `
<h2>What is inside an object file</h2>
${fig(layers([
  { t: "Code (.text)", s: "machine instructions for every compiled function", tone: "accent" },
  { t: "Read-only data (.rodata)", s: "string literals, type metadata, stack maps, the export table" },
  { t: "Zero-initialised data (.bss)", s: "space for tables the runtime fills in at start-up" },
  { t: "Symbol table", s: "names this file defines, and names it needs from elsewhere" },
  { t: "Relocations", s: "\"at offset X, insert the address of symbol Y\"", tone: "warn" },
]), "The same five ingredients appear in ELF (Linux), Mach-O (macOS), and COFF (Windows) files, with different packaging.")}
<p>The compiler cannot fill in the address of <code>baml_rt_alloc</code>, because that function lives in a different file and nobody knows yet where either will end up in memory. So it emits a placeholder and a <b>relocation</b>. Step through what the linker does with it:</p>
${widget("frames", { id: "linker" })}
<h2>How BAML does it</h2>
<p><code>baml_cranelift</code> never runs a linker and never touches the file system; it returns the object file as bytes. The CLI then invokes the platform's linker through <code>cc</code> (or <code>lld-link</code> on Windows) with roughly this:</p>
${code("what baml pack --native runs on Linux (simplified)", `
cc module.o \\
   -Wl,--start-group libstd_json.a ... libbex2_runtime.a -Wl,--end-group \\
   -Wl,--gc-sections -Wl,--strip-debug \\
   -lm -lpthread -ldl \\
   -o my_program`)}
<ul>
  <li><code>module.o</code> is your program.</li>
  <li><code>libbex2_runtime.a</code> is the runtime (scheduler, collector, built-ins), compiled from Rust ahead of time and shipped alongside the CLI. A <code>.a</code> file is an archive of object files.</li>
  <li><code>libstd_*.a</code> are standard-library crates. The compiler reports which ones the program reaches (<code>needed_rust_crates</code>), and only those are passed to the linker.</li>
  <li><code>--gc-sections</code> removes every function nothing refers to.</li>
</ul>
${note("key", "Pay for what you use", `<p>A test in the repository packs a program that only computes and sleeps, then inspects the binary's symbols and asserts it contains no Tokio, no HTTP client, and no TLS, and that it stays under 10 MiB. Two mechanisms make that hold: the compiler leaves out the archives it knows are unreachable, and the linker strips unreferenced sections from the ones that remain.</p>`)}
${bridge(`<p>Static linking plus dead stripping is tree shaking. A relocation is an unresolved import. An archive is a <code>node_modules</code> folder from which the linker picks only the files something references.</p>`)}
${quiz("reloc")}
${quiz("why-cc")}`,
      quizzes: {
        reloc: {
          type: "mc",
          q: "What is a relocation?",
          options: ["Moving the program to a different machine", "A note in an object file telling the linker to patch a specific location with the final address of a named symbol", "A garbage collector moving an object", "A compiler optimisation that reorders functions"],
          answer: 1,
          explain: "The compiler leaves a hole and a note; the linker fills it once all addresses are known. (A moving collector also has to update pointers, but that is a different mechanism with a different name.)",
        },
        "why-cc": {
          type: "text",
          q: "The Cranelift backend produces an object file and then BAML calls the system's <code>cc</code> to link it. What does the linker contribute that the compiler did not do, and what does this dependency cost?",
          rubric: "The linker resolves undefined symbols in module.o against the prebuilt runtime and std archives and the system libraries (libc, libm, pthread, frameworks on macOS), assigns final addresses and applies relocations, discards unreferenced sections (gc-sections / dead_strip), and writes a valid executable in the platform's format with the right headers and dynamic-loader information. The cost: the machine running `baml pack --native` needs a C toolchain or linker installed, behaviour differs by platform (cc on Linux/macOS, lld-link or link.exe on Windows), and cross-compiling needs a linker and libraries for the target. A built-in linker would remove that dependency at the price of implementing each object format.",
        },
      },
    },
    {
      id: "artifacts",
      title: "Every artifact, in one table",
      lede: "A reference page. When you see a file with one of these extensions, this is what produced it and what reads it.",
      html: `
${table([
  ["Artifact", "Produced by", "Consumed by", "Contents"],
  ["<code>.baml</code>", "you", "lexer", "source text"],
  ["<code>.bmeta</code>", "MIR lowering", "compilation of dependent packages; MIR linker (digest check)", "public interface of one package"],
  ["<code>.bcu</code>", "MIR lowering", "MIR linker", "MIR for one package, package-local IDs"],
  ["<code>LinkedMirProgram</code>", "MIR linker", "a backend", "whole program in one ID space (in memory)"],
  ["<code>module.o</code>", "<code>baml_cranelift</code>", "system linker", "machine code, data, symbols, relocations"],
  ["<code>libbex2_runtime.a</code>, <code>libstd_*.a</code>", "<code>cargo</code>, when the BAML toolchain itself is built", "system linker", "the runtime and standard library, as object files"],
  ["native executable", "system linker", "the operating system", "everything above, addresses resolved"],
  ["VM packed binary", "<code>baml pack</code> without <code>--native</code>", "the operating system", "prebuilt VM host with the bytecode program appended in a section"],
  ["<code>name.wasm</code> + <code>name.mjs</code>", "wasm backend (working branch)", "a JS engine or other wasm host", "one merged wasm module and its loader"],
])}
<h2>Two different meanings of "the runtime"</h2>
<p>You will see the word used for two things:</p>
<ul>
  <li><b>The runtime library</b>: code that ships inside every native binary. Allocator, collector, scheduler, I/O, built-in functions. In BAML this is the <code>bex2_*</code> crates.</li>
  <li><b>Run time</b>: the period when your program is executing, as opposed to compile time.</li>
</ul>
<p>"AOT" means compile time and run time are fully separated. It does not mean there is no runtime library. Go, Rust, and C all have one; they differ in how much it does.</p>
${quiz("which-file")}`,
      quizzes: {
        "which-file": {
          type: "mc",
          q: "You change one function body in package <code>billing</code>, which package <code>api</code> depends on. Which of <code>billing</code>'s artifacts is guaranteed to be unchanged?",
          options: ["<code>billing.bcu</code>", "<code>billing.bmeta</code>, because the public interface did not change", "<code>module.o</code>", "The final executable"],
          answer: 1,
          explain: "The interface file only changes when signatures change. That is what lets <code>api</code> skip recompilation, the same way an unchanged <code>.d.ts</code> lets downstream TypeScript projects skip a rebuild.",
        },
      },
    },
  ],
};

export const cranelift = {
  id: "cranelift",
  title: "Cranelift",
  summary: "From linked MIR to machine code: SSA, instruction selection, register allocation.",
  pages: [
    {
      id: "what",
      title: "What a code generator does",
      lede: "Cranelift takes functions written in its own small IR and returns bytes a CPU can execute. Three jobs happen inside.",
      html: `
<p>Follow the same expression down two more levels. The Cranelift IR tab shows what BAML hands to Cranelift. The arm64 tab shows the kind of thing that comes out.</p>
${widget("lab", { views: "mir,clif,arm", expr: "a + b * c" })}
<h2>Job 1: SSA form</h2>
<p>In Cranelift IR every value (<code>v0</code>, <code>v1</code>, …) is defined exactly once. This is <b>static single assignment</b>. It makes "where did this value come from?" a lookup instead of an analysis.</p>
<p>MIR locals are assigned many times, so something has to convert. BAML does not do it by hand. It uses Cranelift's <code>FunctionBuilder</code>: declare a <code>Variable</code> for each MIR local, call <code>def_var</code> on each assignment and <code>use_var</code> on each read, and the builder constructs SSA. Where two paths merge with different values, the builder adds a <b>block parameter</b>, which is how Cranelift expresses "this value depends on which edge you arrived by".</p>
${code("a loop counter in SSA", `
block0(v0: i64):               ; v0 = n
    v1 = iconst.i64 0
    jump block1(v1)            ; pass the initial i

block1(v2: i64):               ; v2 = i, a different value each time around
    v3 = icmp slt v2, v0
    brif v3, block2, block3

block2:
    v4 = iadd_imm v2, 1
    jump block1(v4)            ; pass the next i`)}
<h2>Job 2: instruction selection</h2>
<p>Cranelift IR is portable. <code>iadd</code> has to become <code>add x0, x1, x2</code> on arm64 or <code>lea rax, [rdi+rsi]</code> on x86-64. Selection is pattern matching: each backend has rules of the form "this shape of IR becomes that instruction", and a good match covers several IR operations with one instruction.</p>
<h2>Job 3: register allocation</h2>
<p>IR has unlimited values. A CPU has around thirty registers on arm64 and sixteen on x86-64. The allocator decides which value lives in which register at each moment, and when there are more live values than registers it <b>spills</b> some to the stack and reloads them later. This is usually the most expensive part of code generation.</p>
${fig(flow([{ t: "MIR", s: "mutable locals" }, { t: "CLIF", s: "SSA values", tone: "accent" }, { t: "Machine insts", s: "virtual registers" }, { t: "Reg alloc", s: "real registers" }, { t: "Bytes", s: "+ relocations", tone: "good" }], { w: 140 }), "Inside Cranelift. BAML owns the first arrow; Cranelift owns the rest.")}
${bridge(`<p>Register allocation is a scheduling problem: many tenants, few slots, each tenant needs a slot only during an interval. Spilling is paging to disk. Cranelift and LLVM differ mainly in how much effort they spend here and on optimisation: Cranelift is built to compile fast and produce good code; LLVM compiles slowly and produces excellent code.</p>`)}
${quiz("ssa")}
${quiz("spill")}`,
      quizzes: {
        ssa: {
          type: "mc",
          q: "In SSA form, how does the IR express a variable like a loop counter that takes a new value on every iteration?",
          options: ["It reassigns the same value name", "Each iteration's value is a block parameter: the block receives it as an argument from whichever edge jumped there", "SSA cannot represent loops", "It stores the variable in memory"],
          answer: 1,
          explain: "The name <code>v2</code> is defined once, as a parameter of <code>block1</code>. Different jumps pass different arguments. Other compilers call the same thing a phi node.",
        },
        spill: {
          type: "mc",
          q: "What does it mean for the register allocator to spill a value?",
          options: ["Delete it because it is unused", "Keep it in a stack slot instead of a register for part of its life, because all registers are busy", "Move it to the heap so the garbage collector can find it", "Copy it into every register"],
          answer: 1,
          explain: "Spilling trades a register for memory traffic. Keeping hot loop values in registers is most of what makes generated code fast.",
        },
      },
    },
    {
      id: "binary",
      title: "Inside the finished binary",
      lede: "Your code and the runtime end up in one executable file. This page shows where each part comes from, how control passes between them, and what \"the C calling convention\" means.",
      html: `
<h2>1. The picture</h2>
<p>A native BAML binary has two authors. One half is produced on your machine from your <code>.baml</code> files. The other half was compiled from Rust by the BAML team and ships with the CLI as library files. The linker copies both into one file.</p>
${fig(ARCH_BUILD, "Two build pipelines that meet at the linker. Only the bottom row runs when you pack a program.")}
<p>Once they are in the same file, there is nothing between them. Both halves are machine code at fixed addresses, and they call each other with ordinary call instructions. Step through one complete run:</p>
${widget("binmap")}
<h2>2. The precise version</h2>
${table([
  ["Part of the file", "Produced by", "When", "Contains"],
  ["Generated code", "Cranelift, from linked MIR", "<code>baml pack --native</code>", "<code>main</code>, <code>baml_program_init</code>, one trampoline per exported function, your functions, runtime-call stubs"],
  ["Generated tables", "Cranelift, from linked MIR", "<code>baml pack --native</code>", "export table, pack dispatch, stack maps, unwind table, type metadata, string literals"],
  ["Runtime", "<code>rustc</code>, from the <code>bex2_*</code> and <code>std_*</code> crates", "when BAML itself was released", "<code>baml_rt_main</code>, scheduler, heap and collector, about 127 <code>baml_rt_*</code> functions"],
  ["libc", "your operating system", "loaded when the process starts", "the code that calls <code>main</code>, plus threads, memory mapping, sockets"],
])}
<p>Three rules describe every interaction between the halves:</p>
<ol>
  <li><b>The runtime knows nothing about your program at compile time.</b> Everything it learns, it learns from pointers passed to <code>baml_rt_main</code>.</li>
  <li><b>Generated code reaches the runtime only by calling functions named <code>baml_rt_*</code>.</b> The linker fills in their addresses.</li>
  <li><b>The runtime reaches generated code only through function pointers</b> it was given: the init function and the trampolines in the export table.</li>
</ol>
<h2>3. What a calling convention is</h2>
<p>Rule 2 and rule 3 have a problem. The caller and the callee were produced by different compilers at different times. A call instruction only jumps. It does not say where the arguments are.</p>
<p>A <b>calling convention</b> is the agreement that fills that gap. It answers four questions: which registers hold the arguments, which register holds the result, which registers the callee is allowed to overwrite, and where the return address is kept.</p>
${widget("frames", { id: "callconv" })}
<p>Each platform publishes one such agreement and every compiler on that platform can follow it. It is called the <b>C calling convention</b> for historical reasons. No C code is involved in a BAML binary: it is a Rust function and a Cranelift-generated function agreeing to use the platform's rules.</p>
${table([
  ["Platform", "Name of the convention", "First integer arguments", "Result"],
  ["arm64 (macOS, Linux)", "AAPCS64", "<code>x0</code> … <code>x7</code>", "<code>x0</code>"],
  ["x86-64 (Linux, macOS)", "System V", "<code>rdi, rsi, rdx, rcx, r8, r9</code>", "<code>rax</code>"],
  ["x86-64 (Windows)", "Microsoft x64", "<code>rcx, rdx, r8, r9</code>", "<code>rax</code>"],
])}
<p>BAML uses two conventions, and the generated trampolines and stubs are the adapters between them:</p>
${table([
  ["Call", "Convention", "Why"],
  ["your function → your function", "Cranelift's <code>tail</code>", "Both sides are generated by the same compiler, so it can use its own rules, including ones that allow tail calls."],
  ["your function → <code>baml_rt_*</code>", "the platform's C convention", "The callee was compiled by <code>rustc</code>, which only promises a layout for <code>extern \"C\"</code> functions."],
  ["runtime → trampoline → your function", "C into the trampoline, <code>tail</code> out of it", "The runtime can only speak C; the trampoline translates."],
])}
<h2>4. Real code: four crossings</h2>
<p><b>Example 1: the hand-over at start-up.</b> This is the runtime's side of the one call that generated <code>main</code> makes. Eight arguments, so on arm64 they arrive in <code>x0</code> to <code>x7</code>.</p>
${code("crates/bex2_runtime/src/cli_entry.rs", `
pub unsafe extern "C" fn baml_rt_main(
    argc: c_int,
    argv: *const *const c_char,
    export_table: *const ExportTable,     // names and pointers for your functions
    pack_dispatch: *const PackDispatch,   // which function the command line runs
    stack_maps: *const usize,             // where references live in each frame
    unwind_table: *const UnwindTable,
    init_fn: Option<ProgramInitFn>,       // pointer to generated baml_program_init
    global_count: usize,
) -> c_int`)}
<p>And the generator's side, in the compiler. It declares <code>baml_rt_main</code> as an import and <code>main</code> as an export, then emits the call:</p>
${code("crates/baml_cranelift/src/symbols.rs and trampoline.rs (abridged)", `
let rt_main_id = module.declare_function("baml_rt_main", Linkage::Import, &rt_sig)?;
let main_id    = module.declare_function("main",         Linkage::Export, &main_sig)?;
...
let call = builder.ins().call(rt_main_ref, &[
    argc, argv, export_table, pack_dispatch,
    stack_maps, unwind_table, init_fn, global_count,
]);`)}
<p><code>Linkage::Import</code> is what becomes an undefined symbol and a relocation in <code>module.o</code>. <code>Linkage::Export</code> is what lets libc find <code>main</code>.</p>
<p><b>Example 2: generated code calls the runtime to allocate.</b> The slow path of every allocation. Two arguments in, one pointer out. The first argument is the worker, which generated code always has at hand in the pinned register.</p>
${code("crates/bex2_runtime/src/alloc_abi.rs", `
/// Slow-path raw bump allocation called from Cranelift-compiled code when the
/// worker's private TLAB is exhausted.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc(worker: *mut OSWorker, size: usize) -> *mut u8 {
    unsafe { (*worker).alloc_raw(size) }
}`)}
<p>Two attributes make this callable from code <code>rustc</code> never saw. <code>extern "C"</code> fixes the calling convention. <code>#[no_mangle]</code> keeps the symbol name exactly <code>baml_rt_alloc</code>, so the linker can match it to the hole in <code>module.o</code>.</p>
<p><b>Example 3: generated code raises an error.</b> A BAML value is 16 bytes, which does not fit the "one register per argument" rule neatly, so values cross the boundary by pointer:</p>
${code("crates/bex2_runtime/src/native_abi.rs", `
pub unsafe extern "C" fn baml_native_rt_set_exception(
    worker: *mut OSWorker,
    val: *const Value,      // pointer to the 16-byte value being thrown
    is_panic: bool,
)`)}
<p><b>Example 4: the runtime calls your function.</b> The other direction. Every exported BAML function gets a trampoline with the same shape, whatever its real parameters are, so the runtime can call any of them without knowing their types:</p>
${code("crates/bex2_abi/src/abi.rs", `
pub type TrampolineFn = unsafe extern "C" fn(
    worker: *mut c_void,
    args: *const Value,      // an array of 16-byte values
    arg_count: usize,
    out: *mut Value,         // where to write the result
    type_args: *const Value,
    type_arg_count: usize,
);

pub struct ExportedFunc {
    pub name_ptr: *const u8,
    pub name_len: usize,
    ...
    pub trampoline: TrampolineFn,       // <- the runtime calls this
    pub params_ptr: *const ExportedParam,
    pub param_count: usize,
    pub return_ty: *const TypeObject,
}`)}
<p>The trampoline unpacks <code>args</code>, loads the worker pointer into the one register generated code always expects it in (the "pinned register", explained on the next page), calls your function in the <code>tail</code> convention, and writes the result through <code>out</code>.</p>
${bridge(`<p>A calling convention is a wire protocol between two services written in different languages: field order, who owns what, how errors come back. The C convention is plain HTTP and JSON: not the best protocol, but the one every implementation speaks. <code>baml_rt_main</code>'s argument list is service discovery done once at start-up, and the export table is the route table.</p>`)}
${quiz("who-main")}
${quiz("why-conv")}
${quiz("tramp")}`,
      quizzes: {
        "who-main": {
          type: "mc",
          q: "A packed native binary has a symbol called <code>main</code> that the operating system's start-up code calls. Where did that function come from?",
          options: ["It is the BAML function named main, compiled as-is", "It is written in Rust inside libbex2_runtime.a", "Cranelift generated it: a small C-convention function that calls baml_rt_main with pointers to your program's tables", "The linker synthesises it"],
          answer: 2,
          explain: "Generated <code>main</code> exists to hand the runtime the export table, pack dispatch, stack maps, unwind table, init function, and global count. Your BAML entry function is reached later, through a trampoline.",
          hints: { 1: "The runtime contains baml_rt_main, which is what the generated main calls." },
        },
        "why-conv": {
          type: "text",
          q: "Generated BAML code calls <code>baml_rt_alloc</code>, which was compiled by <code>rustc</code> months earlier. Explain what a calling convention is and why this call needs one. Why is it the \"C\" convention when there is no C code?",
          rubric: "A call instruction only saves a return address and jumps; it does not describe arguments. A calling convention is the agreement between caller and callee on where arguments are placed (which registers, then stack), where the result is returned, which registers the callee may overwrite (caller-saved) versus must preserve (callee-saved), and how the stack and return address are handled. The caller here was generated by Cranelift and the callee by rustc at a different time, so neither compiler could see the other's choices; they must both follow a fixed published rule set. The platform's C ABI (AAPCS64, System V, Microsoft x64) is the one every compiler can target; Rust opts in with extern \"C\" (and no_mangle for a stable symbol name), Cranelift is told to use the same convention for those calls. It is called C for historical reasons: it is the platform's standard, not code written in C. Bonus: Rust's default ABI is unspecified, which is why extern \"C\" is required; the pinned register is callee-saved in that convention so runtime calls preserve it.",
        },
        tramp: {
          type: "mc",
          q: "Why does every exported BAML function get a generated trampoline with the same six-parameter signature?",
          options: ["To make the binary larger", "So the runtime can call any exported function through one function-pointer type without knowing its real parameter list, with the trampoline translating to the internal convention", "Because Cranelift cannot compile functions with other signatures", "To encrypt the arguments"],
          answer: 1,
          explain: "The runtime was compiled before your program existed, so it cannot contain a call shaped for your particular function. A uniform shape (array of values in, pointer for the result) works for all of them.",
        },
      },
    },
    {
      id: "baml-lowering",
      title: "How BAML uses Cranelift",
      lede: "The interesting decisions are in the lowering: how a BAML value is represented in registers and how generated code talks to the runtime.",
      html: `
<h2>The driver</h2>
<p>The entry point is <code>baml_cranelift::compile(program, roots, pack, target, options)</code>. It takes a <code>LinkedMirProgram</code> and returns a <code>NativeObject</code> (the <code>.o</code> bytes plus metadata). Inside:</p>
<ol>
  <li>Build the target description (the ISA) for arm64 or x86-64.</li>
  <li>Declare every symbol up front, so functions can refer to each other.</li>
  <li>Lower and compile all functions in parallel with <code>rayon</code>, longest first.</li>
  <li>Add the results to the object in a fixed order, so the output is the same on every run, then write the data sections.</li>
</ol>
${bridge(`<p>Step 3 is a work queue with longest-job-first scheduling. Step 4 exists because parallel work finishes in a random order and a build that differs from run to run cannot be cached or compared.</p>`)}
<h2>Value representation</h2>
<p>At the ABI level a BAML value is 16 bytes: an 8-byte header carrying a type tag and flags, and an 8-byte payload that is either the number itself or a pointer to a heap object.</p>
${code("crates/bex2_heap_types/src/value.rs (shape)", `
#[repr(C, align(16))]
struct Value {
    header:  ValueHeader,   // type tag (u32) + flag bits
    payload: u64,           // the int, the float's bits, or a pointer
}`)}
<p>The header's eight bytes are laid out like this:</p>
${table([
  ["Bytes", "Field", "Meaning"],
  ["0–3", "type tag (<code>u32</code>)", "What kind of value this is: null, bool, int, float, or which kind of heap object the payload points to."],
  ["4–6", "three more header bytes", "Not part of the tag or the flags."],
  ["7", "flags (<code>u8</code>)", "Single bits that are true or false independently of the type. Two are defined today."],
])}
<p>A <b>flag</b> is one bit used as a yes/no marker. The two that exist:</p>
<ul>
  <li><code>IS_PANIC</code> (bit 6). Set on a value that is being thrown as a panic, so the runtime can tell a panic from an ordinary thrown error while it travels.</li>
  <li><code>BUSY</code> (bit 7). A lock bit for a shared 16-byte slot, used on targets that cannot read or write 16 bytes atomically: whoever touches the slot sets the bit first and clears it afterwards. Where a real 128-bit atomic operation is available it is not needed. The atomics page covers why either mechanism has to exist.</li>
</ul>
${code("crates/bex2_heap_types/src/value.rs", `
pub struct ValueHeader {
    type_tag: TruncatedTypeTag,   // u32
    payload: [u8; 3],
    flags: ValueHeaderFlags,      // u8
}

bitflags! {
    pub struct ValueHeaderFlags: u8 {
        const IS_PANIC = 1 << 6;
        const BUSY = 1 << 7;
    }
}`)}
<p>Carrying 16 bytes for every integer would be slow. So the lowering consults the MIR type of each local and picks the cheapest representation:</p>
${table([
  ["MIR type", "Cranelift variable", "Cost"],
  ["<code>int</code>", "one <code>i64</code>", "a register"],
  ["<code>float</code>", "one <code>f64</code>", "a float register"],
  ["<code>bool</code>", "one <code>i64</code>", "a register"],
  ["anything else (objects, strings, unions…)", "one <code>i128</code> (header + payload), registered with the stack map", "two registers, and the collector tracks it"],
])}
<p>This is the pay-off for keeping types after type checking. The <code>fib</code> loop from earlier compiles to integer adds on raw registers.</p>
<h2>What happens when the CPU reaches your function</h2>
<p>Start from the run on the previous page. You type <code>./my_program</code>. The OS calls generated <code>main</code>, the runtime boots, and it starts a few <b>worker threads</b>: ordinary OS threads whose job is to execute BAML code. One of them jumps into the machine code for your function.</p>
<p>From that instruction on, nobody is supervising. There is no interpreter loop around your code. The CPU just executes what Cranelift wrote. So every generated function has to solve four practical problems by itself, and the "conventions" are simply the four solutions that all generated functions share.</p>

<h3>Problem 1: where is the state for the thread I am running on?</h3>
<p>Your function runs <code>User { name: "ada" }</code>. To allocate, it needs this thread's allocation cursor. Each worker thread owns a block of memory, the <b>worker struct</b>, holding its cursor, its pending error, and its stack limit. But the same machine code runs on every worker thread, so the address of "my" worker struct cannot be baked into the code.</p>
<p>BAML's answer: reserve one CPU register that always holds the address of the current thread's worker struct. It is <code>x21</code> on arm64 and <code>r15</code> on x86-64. Cranelift's register allocator is told the register is taken (this is what <b>pinned</b> means), and the runtime sets it before entering generated code.</p>
${code("reading a worker field (arm64, simplified)", `
ldr  x9, [x21, #cursor_offset]     ; x9 = worker.alloc_cursor
ldr  x10, [x21, #limit_offset]     ; x10 = worker.alloc_limit`)}
<p>One instruction per field, no function call. The alternatives would be passing the worker as a hidden argument to every function, or asking the OS for thread-local storage each time; both cost more on every allocation.</p>

<h3>Problem 2: how do I call another function?</h3>
<p>Covered on the previous page. In short: your functions call each other using Cranelift's <code>tail</code> convention, and call the Rust runtime using the platform's C convention, because that is the only one <code>rustc</code> guarantees.</p>

<h3>Problem 3: the function I called threw an error. Now what?</h3>
<p>BAML has <code>throw</code> and <code>catch</code>. If <code>parse_user()</code> throws, the code after the call must not run as if nothing happened. But a call instruction always comes back to the next instruction. Something has to redirect it.</p>
<p>BAML's answer is the one Go uses for <code>if err != nil</code>, except the compiler writes it for you. The thrower stores the error value in the worker struct, sets a field called <code>has_exception</code>, and returns normally. After every call that can throw, generated code looks at that field:</p>
${code("after a call that can throw (arm64, simplified)", `
bl    parse_user                        ; returns normally even if it threw
ldrb  w9, [x21, #has_exception_offset]  ; did it throw?
cbnz  w9, on_error                      ; yes: go to the handler block
...                                     ; no: carry on`)}
<p><code>on_error</code> is the block MIR named as the <code>unwind</code> target of that call (every MIR call has a normal <code>target</code> and an <code>unwind</code>). If your function has a <code>catch</code>, that block is the handler. If it has none, the block cleans up and returns, and <em>its</em> caller performs the same check. That is how an error travels up the stack: one ordinary return and one check per frame.</p>
<p>The compiler also emits a small table for the runtime, listing for each call site the address of its handler (<code>UnwindEntry { call_ret_pc, handler_pc }</code>).</p>

<h3>Problem 4: how can anything ever stop me?</h3>
<p>Two different needs, one mechanism.</p>
<ul>
  <li><b>Runaway recursion.</b> Each task has a fixed-size stack. A function that recurses too deep must produce an error, not write past the end of its stack.</li>
  <li><b>Being paused.</b> The garbage collector needs every thread to stop for a moment. The scheduler wants a long-running task to give others a turn. But a CPU running your loop will not stop because someone would like it to.</li>
</ul>
<p>BAML's answer: generated code checks one worker field, <code>stack_limit</code>, in two places. First, at the start of every function (the <b>prologue</b>, the few instructions that set up a function's stack frame). Second, at every <b>loop back edge</b>, the jump from the bottom of a loop body back to its top.</p>
${code("the check (arm64, simplified)", `
ldr  x9, [x21, #stack_limit_offset]
cmp  sp, x9
b.lo slow_path          ; stack pointer is below the limit: call the runtime`)}
<p>Normally the stack pointer is above the limit and the branch is not taken. Recurse too deep and it is taken: stack overflow. And when the runtime wants the task to stop, it writes an impossibly high value into <code>stack_limit</code>, so the very next check fails and the task walks into the runtime by itself. Try it:</p>
${widget("safepoint")}
<h2>Data that rides along</h2>
<p>Besides code, the object file carries data the runtime reads at start-up: a serialised description of every type (<code>__baml_static_meta</code>), string literals laid out as ready-made heap objects, an export table, and the stack maps. The next module shows what the stack maps are for.</p>
${quiz("unboxed")}
${quiz("pinned")}`,
      quizzes: {
        unboxed: {
          type: "mc",
          q: "A MIR local has type <code>int</code>. How is it held in the generated machine code?",
          options: ["As a 16-byte tagged value on the heap", "As a raw 64-bit integer in a register, with no tag", "As a string that is parsed when needed", "As a pointer to a boxed number object"],
          answer: 1,
          explain: "The type is known at compile time, so the tag is unnecessary. Only locals whose type does not pin down a machine representation are carried as a 128-bit header-plus-payload pair.",
        },
        pinned: {
          type: "text",
          q: "The BAML backend reserves one CPU register to always hold a pointer to the current worker's state. What does this buy, and what does it cost?",
          rubric: "Benefit: thread-local runtime state (allocation cursor and limit, the exception flag, the stack limit used for overflow checks and preemption polls) is reachable with a single load at a fixed offset from the register, with no function call and no thread-local-storage lookup, so hot paths like allocation, exception checks after calls, and loop safepoint polls are a couple of instructions. It also survives task switches cheaply because the scheduler sets it per worker. Cost: one fewer general-purpose register for the register allocator (more painful on x86-64 with 16 registers than on arm64), and all code, including hand-written assembly and calls into foreign code, must preserve it.",
        },
      },
    },
    {
      id: "atomics",
      title: "16-byte values and 128-bit atomics",
      lede: "A BAML value is two machine words. Two threads can run at once. Put those together and you get a bug that most languages never have to think about, and the reason BAML carries a patched copy of Cranelift.",
      html: `
<h2>The problem</h2>
<p>From the previous page: a field that can hold any value is 16 bytes, an 8-byte header that says what kind of value it is and an 8-byte payload that is the number or the pointer. A CPU register is 8 bytes. So the obvious way to write a field is two instructions: store the header, store the payload. Reading is two loads.</p>
<p>BAML tasks run in parallel on several OS threads, and they can share objects. Nothing stops one thread from reading a field at the same moment another writes it. Play both threads:</p>
${widget("tear")}
<p>The broken result is called a <b>torn read</b>: half of one value glued to half of another. It is especially bad here because the two halves describe each other. A header that says "pointer" next to a payload that is really the integer 42 turns a data race into a wild pointer, and the garbage collector will follow it too.</p>
${bridge(`<p>This is a non-atomic multi-key write. You update <code>type</code> and <code>data</code> as two separate writes to a store with no transaction, and a concurrent reader observes one new and one old. The fix is the same in both worlds: make the pair change as one indivisible unit.</p>`)}
<h2>The fix: one indivisible 16-byte operation</h2>
<p>An <b>atomic</b> operation is one that no other thread can observe half-done. Cranelift IR has them: <code>atomic_load.i128</code> and <code>atomic_store.i128</code> read or write all 128 bits as a unit. BAML uses them for every slot that another thread could reach, and plain loads and stores everywhere else:</p>
${table([
  ["Location", "Can another thread see it?", "Access used"],
  ["Object fields, array and tuple slots, closure cells, globals", "Yes", "128-bit atomic"],
  ["Locals in registers and stack slots", "No, a stack belongs to one task", "plain"],
  ["Unboxed <code>int</code> / <code>float</code> locals", "No, and they are 8 bytes anyway", "plain"],
  ["Heap objects the escape analysis proved thread-local", "No", "can be plain"],
])}
<p>A test in <code>baml_cranelift</code> compiles a small program and asserts exactly this split: at least four <code>atomic_load.i128</code> for field, cell, tuple, and global, and none for stack slots.</p>
<p>The last row is the pay-off from the escape-analysis page. Proving an object never leaves its thread is what allows the cheap access.</p>
<h2>Why this is hard for the hardware</h2>
<p>CPUs are built around 8-byte atomic operations. Sixteen bytes is an awkward size, and each architecture offers something different:</p>
${table([
  ["CPU", "Portable way", "Cost", "Better way, when available"],
  ["x86-64", "<code>lock cmpxchg16b</code>: compare-and-swap 16 bytes", "Slow. It locks the cache line, and even a <em>read</em> has to be phrased as a swap. A store is a retry loop.", "With AVX, one aligned 16-byte vector move (<code>vmovdqa</code>) reads or writes the slot in a single instruction."],
  ["arm64", "<code>ldaxp</code> / <code>stxp</code>: load a pair exclusively, try to store, retry if someone interfered", "A loop of several instructions per access", "With the LSE2 extension, an ordinary load-pair (<code>ldp</code>) or store-pair (<code>stp</code>) on a 16-byte-aligned address is guaranteed atomic."],
])}
<p>Both better ways rely on <b>alignment</b>: the slot must start at an address divisible by 16, so it never straddles two cache lines. That is why <code>Value</code> and every heap object are declared <code>align(16)</code>.</p>
<p>BAML turns on what is guaranteed for each target. On Apple Silicon, LSE2 is part of the platform's ABI, so <code>has_lse2</code> is set and a field read is a single <code>ldp</code>. On Linux arm64 it is not guaranteed, so the exclusive-pair loop is used. On x86-64 the default is <code>cmpxchg16b</code>, with AVX as an opt-in, so binaries run on any 64-bit x86 machine.</p>
<h2>Why BAML forks Cranelift</h2>
<p>Stock Cranelift knows only the portable column, and it has only one strength of atomic. The repository vendors <code>cranelift-codegen</code> 0.138 under <code>vendor/</code> with three patches, listed in <code>vendor/cranelift-codegen/PATCHES.md</code> and wired in with <code>[patch.crates-io]</code>:</p>
${table([
  ["Patch", "What it adds", "Why"],
  ["1. A <code>relaxed</code> flag on memory operations", "A way for BAML to say \"atomic, but without the strongest ordering\"", "Upstream atomics are always sequentially consistent, which costs full memory barriers on every access."],
  ["2. arm64 LSE2 rules", "Lower 128-bit atomic load and store to <code>ldp</code> / <code>stp</code> when <code>has_lse2</code> is set", "Replaces a retry loop with one instruction on Apple Silicon."],
  ["3. x86-64 AVX rules", "Lower them to aligned <code>vmovdqa</code> when <code>has_avx</code> is set", "A read no longer needs a locked compare-and-swap."],
])}
<h2>What "relaxed" means</h2>
<p>Atomicity and <b>ordering</b> are separate guarantees. Atomic means no torn values. Ordering is about what a thread may assume regarding <em>other</em> memory once it has seen a write.</p>
<ul>
  <li><b>Sequentially consistent</b> (the default): all threads agree on one global order of all atomic operations. Simple to reason about and expensive, because the CPU must flush its pending writes around each one.</li>
  <li><b>Relaxed, as BAML uses it</b>: no torn values, plus one promise called <em>safe publication</em>. If you can see a pointer to an object, you can also see the object's initialised contents.</li>
</ul>
<p>That one promise is all a memory-safe language needs. A reader may see a field's old value or its new value, which is the ordinary meaning of a race, but it never sees a broken value and never follows a pointer to an object whose fields have not arrived yet.</p>
${code("what a relaxed field access becomes on Apple Silicon (from PATCHES.md)", `
; load:   one instruction, no barriers
ldp   x1, x2, [x0]          ; header and payload together

; store:  one barrier so earlier writes (the object's fields) land first
dmb   ishst
stp   x1, x2, [x0]`)}
${note("key", "The trade", `<p>Carrying a patched compiler backend is a real cost: every Cranelift upgrade means re-applying the patches. It buys field access that is close to free on the common platforms, in a language where every field read of a non-primitive goes through this path. The alternatives were a slower access everywhere, or a different value representation (8-byte tagged pointers) that would give up unboxed 64-bit integers and floats inside values.</p>`)}
${bridge(`<p>Sequentially consistent against relaxed is linearizable against a weaker consistency level with a specific guarantee attached. You pick the weakest level that still keeps your invariant, because the strongest one is paid for on every operation. Here the invariant is "no reader ever observes a half-written or half-constructed value".</p>`)}
${quiz("torn")}
${quiz("which")}
${quiz("fork")}`,
      quizzes: {
        torn: {
          type: "mc",
          q: "A reader thread ends up with a header saying \"string\" and a payload of 42. What happened?",
          options: ["The writer stored the wrong value", "The reader loaded the two halves at different moments, with the writer's first store in between", "The garbage collector moved the object", "The CPU made an arithmetic error"],
          answer: 1,
          explain: "Each half is a perfectly valid half. The pair is not, because the halves come from different values. Only making the 16-byte access indivisible rules this out.",
        },
        which: {
          type: "mc",
          q: "Which of these does <em>not</em> need a 128-bit atomic access in BAML?",
          options: ["Reading a field of an object stored in a global", "Writing an element of an array captured by a closure passed to <code>spawn</code>", "Reading a local variable that lives in the current function's stack frame", "Writing a global"],
          answer: 2,
          explain: "A task's stack is private to it, so no other thread can observe the access. Everything on the shared heap or in globals must be assumed visible to others unless escape analysis proves otherwise.",
        },
        fork: {
          type: "text",
          q: "BAML vendors a patched Cranelift instead of using the published one. In your own words, what did upstream Cranelift lack, and what does the patch buy?",
          rubric: "BAML values are 16 bytes (header + payload) and shared heap slots must be read and written atomically to avoid torn values across threads. Upstream Cranelift lowers 128-bit atomic loads/stores only to the portable sequences: lock cmpxchg16b on x86-64 and ldaxp/stxp exclusive-pair retry loops on arm64, and always with sequentially consistent ordering (full barriers). The vendored fork adds (1) a 'relaxed' memory flag so BAML can ask for tear-free, publication-safe access without full sequential consistency, (2) arm64 rules using FEAT_LSE2, where an aligned ldp/stp is single-copy atomic (enabled on Apple Silicon), and (3) x86-64 rules using an aligned AVX vmovdqa (opt-in). The gain is that a field read or write becomes one or two instructions instead of a locked compare-and-swap or a retry loop with barriers, on the hottest path in the language. The cost is maintaining patches across Cranelift upgrades.",
        },
      },
    },
    {
      id: "aot-runtime",
      title: "Generated code and runtime, working together",
      lede: "A native BAML binary is two kinds of code linked into one file. The boundary between them is a list of about 127 function names.",
      html: `
${fig(layers([
  { t: "Your program", s: "machine code Cranelift generated from MIR (module.o)", tone: "accent" },
  { t: "The import table", s: "~127 functions named baml_rt_*: alloc, await, yield, throw, string concat, …", tone: "warn" },
  { t: "Runtime library", s: "Rust, compiled ahead of time: collector, scheduler, I/O, built-ins (libbex2_runtime.a)" },
  { t: "Operating system", s: "threads, memory mapping, epoll / kqueue, sockets" },
]), "Generated code only reaches the runtime through the import table. That narrow waist is what makes a second backend possible.")}
<p>The compiler's rule of thumb: <b>inline the fast path, call for the slow path.</b> The common case of an operation is emitted directly into your function as a few instructions. The rare case is a call into Rust.</p>
${widget("frames", { id: "aot" })}
${table([
  ["Operation", "Inline in generated code", "Runtime call when…"],
  ["Allocate an object", "bump the worker's cursor", "the buffer is full, the object is large, or it has a finalizer"],
  ["<code>await</code> a future", "load its state; if ready, load the value", "not ready: suspend the task"],
  ["Store a reference in an object", "the store and the write barrier", "never"],
  ["Loop back edge", "one compare against the stack limit", "the runtime asked this task to pause"],
  ["Call that may throw", "check the exception flag afterwards", "raising or handling the error"],
])}
<h2>Sort these</h2>
${widget("classify", { id: "when" })}
${bridge(`<p>The import table is an API contract between two independently built components, with all the usual consequences: both sides must agree on struct layouts and field offsets, and a change on one side without the other is a crash. The repository keeps those layouts in shared crates (<code>bex2_abi</code>, <code>bex2_heap_types</code>) that both the compiler and the runtime depend on.</p>`)}
${quiz("fast-slow")}
${quiz("contract")}`,
      quizzes: {
        "fast-slow": {
          type: "mc",
          q: "Why does the compiler emit the allocation fast path inline instead of always calling <code>baml_rt_alloc</code>?",
          options: ["Calls are impossible from generated code", "The common case is a few instructions; a call would cost more than the work itself", "To make the binary smaller", "Because the runtime does not know how to allocate"],
          answer: 1,
          explain: "Inlining it makes binaries slightly larger, and it is worth it: saving and restoring registers around a call would dominate a three-instruction bump.",
        },
        contract: {
          type: "text",
          q: "Generated code and the Rust runtime are compiled by two different compilers at two different times, yet generated code reads fields like the allocation cursor directly out of runtime structs. What has to be true for that to work, and how would you protect it?",
          rubric: "Both sides must agree exactly on the binary interface: struct layouts and field offsets (for example the cursor and limit in the worker, has_exception at a fixed offset), value representation (the 16-byte header + payload Value), calling conventions and which register is pinned, symbol names and signatures of the baml_rt_* functions, and the format of stack maps and static metadata. Protect it by defining layouts once in a shared crate both depend on (bex2_abi, bex2_heap_types) with repr(C), compile-time assertions on sizes and offsets, versioning the ABI or artifact format, and tests that build and run real programs end to end. It is the same discipline as a wire protocol between services.",
        },
      },
    },
  ],
};

export const runtime = {
  id: "runtime",
  title: "The runtime",
  summary: "Garbage collection and the task scheduler: the code that runs alongside yours.",
  pages: [
    {
      id: "gc",
      title: "Garbage collection",
      lede: "A tracing collector does not look for garbage. It finds everything that is alive and reclaims the rest.",
      html: `
<h2>Reachability</h2>
<p>An object is alive if the program can still get to it. The starting points are the <b>roots</b>: local variables on every task's stack, and globals. Anything reachable from a root by following references is alive. Everything else is garbage, even if garbage objects still point at each other.</p>
${widget("gc")}
<h2>How compiled code tells the collector where the roots are</h2>
<p>In a VM, the interpreter knows where every value is. In native code, a stack frame is raw bytes. A reference and an integer that happens to look like an address are indistinguishable.</p>
<p>BAML's collector is <b>precise</b>: it knows exactly which slots are references. The compiler makes that possible. Every 128-bit value in a function is registered with Cranelift as needing a <b>stack map</b>, and for every call site Cranelift records which stack slots hold such values at that moment. The tables are written into the binary (<code>baml_stack_maps</code>). During a collection the runtime walks each stack, looks up each return address, and reads the roots from the table.</p>
${note("key", "Safepoints", `<p>Stack maps exist only at call sites, so a thread can only be stopped for a collection at a call. Those points are <b>safepoints</b>. This is why loops poll the stack limit on their back edge: a loop with no calls would otherwise never reach one, and could hold up a collection forever.</p>`)}
<h2>The collector BAML ships</h2>
<p><code>bex2_heap</code> describes itself as generational Immix with a large-object space and a card table. In plain terms:</p>
${table([
  ["Idea", "What it means", "Why"],
  ["<b>Generational</b>", "New objects go in a small <em>nursery</em>. A minor collection scans only the nursery and copies survivors out.", "Most objects die young. Collecting the nursery is cheap because little in it is alive."],
  ["<b>Bump allocation</b>", "Allocating is adding the size to a cursor.", "Copying survivors out leaves the nursery empty, so there are no holes to manage."],
  ["<b>Immix</b>", "The old generation is 32 KiB blocks divided into 128-byte lines. A major collection marks live lines and reuses free ones, and moves objects out of sparse blocks.", "Gets most of the benefit of compaction without copying the whole heap."],
  ["<b>Card table and write barrier</b>", "Every reference store also marks the 512-byte region it wrote to as dirty.", "A minor collection must find old objects that point into the nursery. Dirty cards say where to look, so the old generation is not scanned."],
  ["<b>Stop the world</b>", "All tasks pause at safepoints while the collector runs.", "Much simpler than collecting concurrently. The cost is pause time."],
])}
<h2>Watch a minor collection</h2>
${widget("frames", { id: "minor" })}
<p>Because survivors are moved, object addresses change. The stack maps are therefore also used to <em>update</em> the references on the stack, not only to read them.</p>
${bridge(`<p>Reachability from roots is what any reference-tracking system does: a container registry deciding which layers no tag refers to, or a log store deciding which segments no consumer offset still needs. A write barrier is a change-data-capture stream: record what was touched, so the next pass looks only there.</p>`)}
${quiz("cycle")}
${quiz("stackmap")}
${quiz("barrier")}`,
      quizzes: {
        cycle: {
          type: "mc",
          q: "Objects H and I refer to each other and nothing else refers to either. What does a tracing collector do with them?",
          options: ["Keeps both, since each has a reference to it", "Frees both, because neither is reachable from a root", "Frees one of them", "Crashes on the cycle"],
          answer: 1,
          explain: "Tracing starts from roots and never arrives at H or I. Reference counting would keep them, because each count is 1; that is the classic weakness of reference counting.",
        },
        stackmap: {
          type: "mc",
          q: "What is a stack map?",
          options: ["A picture of the call stack for debugging", "A table emitted by the compiler that says, for each call site, which stack slots contain object references", "The memory region where stacks are allocated", "A list of all functions in the program"],
          answer: 1,
          explain: "It is compile-time knowledge about types, saved into the binary for the collector to use at run time.",
        },
        barrier: {
          type: "text",
          q: "A minor collection only scans the nursery. Explain the problem this creates when an old object is modified to point at a new object, and how the write barrier and card table solve it.",
          rubric: "A minor collection treats only roots (stacks, globals) as starting points and only traces within the nursery. If an old-generation object holds the only reference to a nursery object, the collector would never see that reference without scanning the whole old generation, and would wrongly free (or fail to update the pointer to) a live object. The write barrier is a few instructions emitted at every reference store that marks the card (a 512-byte region of the heap) containing the written object as dirty. At the next minor collection the collector scans only objects in dirty cards as additional roots, then clears the cards. So old-to-young pointers are found at a cost proportional to how much was written, not to heap size.",
        },
      },
    },
    {
      id: "tasks",
      title: "Tasks and the scheduler",
      lede: "BAML tasks are lightweight threads with their own stacks, multiplexed onto a few OS threads. If you know goroutines, you know the model.",
      html: `
<h2>Two ways to build async</h2>
${table([
  ["", "Stackless (state machines)", "Stackful (own stack per task)"],
  ["Used by", "JavaScript, Rust, C#", "Go, <b>BAML native</b>"],
  ["A suspended task is", "a heap object holding the locals that survive the <code>await</code>", "a whole stack, parked"],
  ["Function colour", "<code>async</code> functions are a different kind of function", "any function can suspend"],
  ["Cost to suspend", "return up through every caller", "switch the stack pointer"],
  ["Memory per task", "exactly what is needed", "a stack: 256 KiB reserved in BAML"],
])}
<p>Native BAML is stackful. Each task gets a 256 KiB stack carved out of large memory-mapped arenas. Suspending means calling a short assembly routine that saves the callee-saved registers and switches the stack pointer to the scheduler's stack. These routines are in <code>bex2_scheduler/src/switch.rs</code>, written as Rust naked functions with inline assembly for arm64, x86-64, and Windows x64.</p>
<p>An <code>await</code> in generated code follows the inline-fast-path rule: load the future's state, and if it is already complete, read the value and continue without calling anything. Only a pending future calls <code>baml_rt_await_slow</code>.</p>
<h2>The scheduler</h2>
<p><code>bex2_scheduler</code> is an M:N work-stealing scheduler: M tasks on N worker threads, where N defaults to the number of cores.</p>
<ul>
  <li>Each worker has its own queue of runnable tasks and takes from it first.</li>
  <li>An idle worker <b>steals</b> from another worker's queue. The queues are Chase-Lev deques, a structure designed so the owner and a thief rarely contend.</li>
  <li>Timers live in per-worker heaps. Network readiness comes from <code>epoll</code> on Linux and <code>kqueue</code> on macOS (<code>bex2_netpoll</code>).</li>
  <li>Calls that really block, such as file I/O, run on a separate pool of threads (<code>bex2_blocking</code>) so they cannot stall a worker.</li>
</ul>
${widget("sched")}
<p>There is no Tokio in this path. Tokio is available only as an opt-in bridge for standard-library crates that need it.</p>
<h2>Preemption</h2>
<p>A task that never awaits would hog its worker. The stack-limit check you met on the Cranelift page handles this too: the runtime sets the task's limit to an impossible value, the next function prologue or loop back edge notices, and the task calls into the runtime and yields.</p>
${note("warn", "Remember this page when you reach wasm", `<p>Everything here depends on being able to switch the stack pointer. WebAssembly does not allow that. The wasm backend has to get the same behaviour with the other column of the table.</p>`)}
${bridge(`<p>Work stealing is the per-core run queue with rebalancing that you find in any multi-queue job system. The blocking pool is a bulkhead: slow operations get their own capacity so they cannot exhaust the pool that serves everything else.</p>`)}
${quiz("stackful")}
${quiz("preempt")}`,
      quizzes: {
        stackful: {
          type: "mc",
          q: "In native BAML, where do a task's local variables live while it is suspended at an <code>await</code>?",
          options: ["They are copied into a heap object", "They stay where they were, in the task's own stack, which is parked", "They are written to disk", "They are discarded and recomputed on resume"],
          answer: 1,
          explain: "Stackful means the frames are left in place and only the stack pointer moves. Nothing is copied.",
        },
        preempt: {
          type: "text",
          q: "A BAML task runs a long loop with no awaits and no function calls. How does the runtime still manage to pause it, for a garbage collection or to let another task run?",
          rubric: "The compiler emits a cheap check on every loop back edge (and in every function prologue) that reads the worker's stack_limit field through the pinned register. Normally the check passes. When the runtime wants the task to stop, it writes an impossible value into stack_limit; the next back-edge check fails and the generated code calls into the runtime (a safepoint/poll function), which is a call site with a stack map, so the collector can scan the frame, or the scheduler can yield the task. So preemption is cooperative but compiler-inserted: the program polls a flag the runtime can flip. Without the back-edge poll the loop would never reach a safepoint.",
        },
      },
    },
  ],
};

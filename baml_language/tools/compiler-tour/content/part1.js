// Modules 0 to 2: orientation, the front end, and MIR.
// Page shape: 1. the picture (scenario, diagram, animation)  2. the precise version (definitions, tables)
// 3. real code from this repository, several examples  4. bridge and quizzes.
import { esc, code, note, bridge, quiz, widget, fig, flow, layers, table } from "../js/h.js";

// ---- small SVG kit for hand-placed diagrams -------------------------------------------------
const B = (x, y, w, t, sub, tone = "", h = 56) =>
  `<g class="box ${tone}"><rect x="${x}" y="${y}" width="${w}" height="${h}" rx="8"/><text x="${x + w / 2}" y="${y + 24}" class="bt">${esc(t)}</text><text x="${x + w / 2}" y="${y + 42}" class="bs">${esc(sub)}</text></g>`;
const A = (d, flowing = true) => `<path class="arrow ${flowing ? "flowing" : ""}" d="${d}" marker-end="url(#p1-h)"/>`;
const DEFS = `<defs><marker id="p1-h" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto"><path class="head" d="M0 0L10 5L0 10z"/></marker></defs>`;
const L = (x, y, t) => `<text class="lbl" x="${x}" y="${y}">${esc(t)}</text>`;

const TWO_PHASES = `<svg class="dia" viewBox="0 0 932 236" role="img">${DEFS}
  ${L(2, 14, "BUILD TIME: baml pack --native main   (the compiler runs, your program does not)")}
  ${B(2, 24, 118, "Source", ".baml text", "accent")}${A("M120 52 H142")}
  ${B(146, 24, 150, "Front end", "tree, names, types")}${A("M296 52 H318")}
  ${B(322, 24, 118, "MIR", "per package", "accent")}${A("M440 52 H462")}
  ${B(466, 24, 130, "MIR linker", "whole program")}${A("M596 52 H618")}
  ${B(622, 24, 118, "Cranelift", "machine code")}${A("M740 52 H762")}
  ${B(766, 24, 164, "System linker", "+ runtime library")}
  ${A("M848 80 V140")}
  ${L(2, 136, "RUN TIME: ./main   (your program runs, the compiler is not there)")}
  ${B(2, 146, 150, "OS loads ./main", "maps file to memory")}${A("M152 174 H184")}
  ${B(188, 146, 130, "main", "generated")}${A("M318 174 H350")}
  ${B(354, 146, 190, "baml_rt_main", "runtime: workers, heap")}${A("M544 174 H576")}
  ${B(580, 146, 180, "your function", "CPU runs it directly", "good")}
  ${B(766, 146, 164, "./main", "one executable file", "good")}
</svg>`;

const THREE_PLACES = `<svg class="dia" viewBox="0 0 932 190" role="img">${DEFS}
  ${L(2, 14, "INSIDE THE CPU")}${L(322, 14, "MEMORY: ONE BLOCK PER TASK")}${L(642, 14, "MEMORY: SHARED POOL")}
  ${B(2, 24, 280, "Registers", "x0 = 36   x1 = 37   x2 = address of #A", "accent")}
  ${B(322, 24, 280, "Stack", "frames of the calls in progress")}
  ${B(642, 24, 288, "Heap", "objects: #A User { name, age }", "violet")}
  ${B(322, 104, 280, "frame: make_user", "age = 36   bonus = 37   u = address of #A")}
  ${A("M602 132 C640 132 640 80 680 80", false)}
  ${L(2, 106, "about 30 slots, no address,")}${L(2, 122, "gone when overwritten")}
  ${L(642, 106, "any size, any lifetime,")}${L(642, 122, "freed by the garbage collector")}
  ${L(322, 180, "newest frame at the bottom; dropped when the function returns")}
</svg>`;

const IF_CFG = `<svg class="dia" viewBox="0 0 620 250" role="img">${DEFS}
  ${B(210, 2, 200, "bb0", "branch copy _1 -> [bb1, bb2]")}
  ${B(40, 96, 200, "bb1  (then)", "_2 = const 1_i64; goto -> bb3", "accent")}
  ${B(380, 96, 200, "bb2  (else)", "_2 = const 2_i64; goto -> bb3", "accent")}
  ${B(210, 190, 200, "bb3  (join)", "_0 = copy _2; return", "good")}
  ${A("M270 58 L160 94")}${A("M350 58 L460 94")}${A("M160 152 L270 188")}${A("M460 152 L350 188")}
  ${L(150, 78, "true")}${L(440, 78, "false")}
</svg>`;

const LOOP_CFG = `<svg class="dia" viewBox="0 0 620 250" role="img">${DEFS}
  ${B(210, 2, 200, "bb0", "_1 = const 0_i64; goto")}
  ${B(210, 96, 200, "header", "test; branch -> [body, exit]", "accent")}
  ${B(450, 96, 160, "body", "...; goto -> header", "accent")}
  ${B(210, 190, 200, "exit", "_0 = copy _1; return", "good")}
  ${A("M310 58 V94")}${A("M410 116 H448")}${A("M450 136 H412")}${A("M310 152 V188")}
  ${L(416, 108, "true")}${L(416, 150, "back edge")}${L(318, 176, "false")}
</svg>`;

// ---- real excerpts quoted on more than one page ----------------------------------------------
const WHILE_SRC = String.raw`
function simple_while_loop() -> int {
  let i = 0;
  while (i < 10) {
    i = i + 1;
  };
  return i;
}`;

const WHILE_MIR = String.raw`
fn user.fixtures.parser_statements.simple_while_loop() -> int {
    // Locals:
    let _0: int // _0 // return
    let _1: int // i
    let _2: bool
    let _3: int
    let _4: int
    let _5: bool
    let _6: int

    bb0: {
        _1 = const 0_i64;
        goto -> bb1;
    }

    bb1: {
        _3 = copy _1;
        _2 = int_lt copy _3, const 10_i64;
        branch copy _2 -> [bb2, bb4];
    }

    bb2: {
        _4 = copy _1;
        _1 = int_add copy _4, const 1_i64;
        goto -> bb3;
    }

    bb3: {
        _6 = copy _1;
        _5 = int_lt copy _6, const 10_i64;
        branch copy _5 -> [bb2, bb4];
    }

    bb4: {
        _0 = copy _1;
        return;
    }
}`;

const AND_SRC = String.raw`
function chained_and(a: bool, b: bool, c: bool) -> bool {
    let ok = a && b && c;
    ok
}`;

const AND_BYTECODE = String.raw`
function fixtures.short_circuit_locals.chained_and(a: bool, b: bool, c: bool) -> bool {
    load_var a
    pop_jump_if_true L0
    load_const false
    jump L1

  L0:
    load_var b

  L1:
    pop_jump_if_true L2
    load_const false
    jump L3

  L2:
    load_var c

  L3:
    return
}`;

export const orientation = {
  id: "start",
  title: "Orientation",
  summary: "What happens when you build and run a BAML program, the three ways a language can be run, and where values live.",
  pages: [
    {
      id: "pipeline",
      title: "The whole pipeline",
      lede: "What happens between typing <code>baml pack --native</code> and your function running on the CPU. Every later page is a closer look at one box on this page.",
      html: `
<h2>1. The picture</h2>
<p>You have a file <code>main.baml</code>. You type <code>baml pack --native main</code>, wait a moment, and get a file called <code>main</code>. Then you type <code>./main</code> and your function runs.</p>
<p>Two different programs did work there, at two different times. The first is the <b>compiler</b>: a program that reads source code and writes another program. The second is the program it wrote.</p>
${fig(TWO_PHASES, "Top row: what the compiler does, once. Bottom row: what happens each time you start the result.")}
<p>Step through both rows:</p>
${widget("frames", { id: "journey" })}
<p>The compiler does not go from text to machine code in one step. It rewrites the program several times, and each rewrite is a little closer to what a CPU can execute. Follow one expression through every form:</p>
${widget("frames", { id: "one-line" })}
<p>The explorer below has one card per stage, with its input and output, for a whole function:</p>
${widget("pipeline")}

<h2>2. The precise version</h2>
<p>Four terms are used on every page from here on.</p>
<ul>
  <li>A <b>representation</b> is a data structure that holds the program. Source text is one. A tree is another. A list of machine instructions is another.</li>
  <li>An <b>intermediate representation (IR)</b> is any representation between the source text and the final machine code. BAML has several: a syntax tree, an AST, HIR, MIR, and then Cranelift's IR.</li>
  <li><b>Lowering</b> is translating from one representation to the next one down. Each lowering removes one convenience. Parsing removes text. MIR lowering removes nesting. Cranelift removes variables and types and leaves registers and bytes.</li>
  <li><b>Linking</b> is joining pieces that were compiled separately and refer to each other by name. A linker replaces each name with the location of the thing it names. BAML links twice: once on MIR, once on machine code.</li>
</ul>
${table([
  ["Stage", "Crate", "Reads", "Writes", "Removes"],
  ["Lex", "<code>baml_syntax</code>", "text", "tokens", "nothing: every byte is in a token"],
  ["Parse", "<code>baml_parser</code>", "tokens", "syntax tree", "nothing: the tree points back at the tokens"],
  ["AST", "<code>baml_compiler2_ast</code>", "syntax tree", "items, expressions, statements", "punctuation, comments, special syntax"],
  ["HIR", "<code>baml_compiler2_hir</code>", "AST", "scopes, and what each name refers to", "ambiguity about names"],
  ["Types", "<code>baml_compiler2_hir_ty</code>", "HIR", "a type for every expression, plus errors", "invalid programs: the build stops here"],
  ["MIR", "<code>baml_compiler2_mir</code>", "typed bodies", "basic blocks of simple statements", "nesting, <code>if</code>, <code>while</code>, <code>&amp;&amp;</code>"],
  ["MIR link", "<code>baml_mir_linker</code>", "one module per package", "one program", "package boundaries, names"],
  ["Codegen", "<code>baml_cranelift</code>", "linked MIR", "an object file", "variables, types, portability"],
  ["Link", "system linker", "object file + runtime library", "the executable", "the last unresolved names"],
])}
<p>A <b>package</b> is a unit of code with its own name: your project is one, each dependency is one, and the standard library is several. The <b>runtime</b> is the library of prebuilt code that every BAML binary needs while it runs: the memory allocator, the garbage collector, the task scheduler, I/O.</p>
${fig(flow([{ t: "Source", s: ".baml" }, { t: "MIR", s: ".bcu per package", tone: "accent" }, { t: "Linked MIR", s: "whole program", tone: "accent" }, { t: "Object", s: "module.o" }, { t: "Executable", s: "one file", tone: "good" }]), "The artifacts that can exist on disk. Everything left of MIR lives only in memory.")}

<h2>3. Real code</h2>
<p><b>Example 1: the pipeline as the CLI runs it.</b> This is the function behind <code>baml pack --native</code>. The first line runs stages 1 to 3 (front end, MIR, MIR link). <code>baml_cranelift::compile</code> is stage 4. <code>link_executable</code> is stage 5.</p>
${code("crates/baml_cli/src/pack_command.rs (abridged)", String.raw`
/// Native AOT packaging pipeline: LinkedMirProgram -> baml_cranelift ->
/// link .o + libbex2_runtime.a -> standalone executable.
fn run_native(&self, reporter: &Reporter) -> Result<()> {
    let (linked, needs_format_hint) = self.load_and_compile_linked_mir()?;
    ...
    let runtime_lib =
        crate::native_link::resolve_runtime_lib(self.runtime_lib.as_deref(), target_triple)?;
    ...
    let native_obj = baml_cranelift::compile(
        &linked,
        &roots,
        Some(&pack_mode),
        &cranelift_target,
        &options,
    )
    .map_err(|e| anyhow!("native compilation failed: {e}"))?;
    ...
    crate::native_link::link_executable(
        &native_obj,
        &runtime_lib,
        &std_libs,
        &output_path,
        target_triple,
    )?;`)}
<p><b>Example 2: the first stage.</b> The entry point of the parser. It takes a string and returns a tree and a list of errors. It always returns a tree.</p>
${code("crates/baml_parser/src/lib.rs", String.raw`
/// A parsed file.
pub struct Parse {
    pub tree: FileTree,
    pub errors: Vec<ParseError>,
}

/// Parse text completely.
pub fn parse(text: &str) -> Parse {
    let input = cursor::Input::new(text);
    let mut arenas = Arenas::default();
    let mut errors = Vec::new();
    let root = {
        let out = sink::Sink::new(&mut arenas, &mut errors);
        let mut p = parser::Parser::new(cursor::Cursor::new(&input), out);
        items::source_file(&mut p)
    };
    let tree = FileTree::new(text.into(), input.into_tokens(), arenas, root);
    ...
    Parse { tree, errors }
}`)}
<p><b>Example 3: source in, MIR out.</b> A function from the test corpus and the MIR the compiler stores for it. You do not need to read the MIR yet. Notice only that the <code>while</code> is gone and that every line does one small thing. The MIR module explains each piece.</p>
${code("crates/baml_tests/baml_src/ns_fixtures/ns_parser_statements/while_loop.baml", WHILE_SRC)}
${code("crates/baml_tests/snapshots/baml_src/ns_fixtures/ns_parser_statements/mir.snap", WHILE_MIR)}
<p><b>Example 4: the same idea, a different target.</b> BAML has a second back end that produces bytecode for a virtual machine instead of machine code. It starts from the same MIR. The next page compares the two.</p>
${code("crates/baml_tests/baml_src/ns_fixtures/ns_short_circuit_locals/short_circuit_locals.baml", AND_SRC)}
${code("crates/baml_tests/snapshots/baml_src/ns_fixtures/ns_short_circuit_locals/bytecode.snap", AND_BYTECODE)}
${bridge(`<p>You already use a pipeline like this. <code>tsc</code> reads text, builds a tree, checks types and writes JavaScript. A bundler joins modules. V8 turns the result into machine code while it runs. The BAML compiler does all of those jobs in one program, before the code runs.</p><p>Think of MIR as the <code>.js</code> + <code>.d.ts</code> output of a package: independent of the target, cacheable, and what downstream packages consume. Think of the object file as a bundled chunk that still has unresolved <code>import</code>s, and the system linker as the step that resolves them.</p>`)}
${quiz("order")}
${quiz("where-stops")}
${quiz("why-ir")}`,
      quizzes: {
        order: {
          type: "order",
          q: "Put the stages in the order a BAML function passes through them on its way to a native binary.",
          items: ["Lexing into tokens", "Parsing into a syntax tree", "Name resolution and type inference (HIR)", "Lowering to MIR basic blocks", "MIR linking across packages", "Cranelift code generation to an object file", "System linker produces the executable"],
          explain: "Types are checked before MIR exists, and packages are merged before any machine code is generated, so cross-package inlining can happen on MIR.",
        },
        "where-stops": {
          type: "mc",
          q: "Your program adds a string to an integer by mistake. Which stage reports the error, and what happens to the stages after it?",
          options: ["The lexer reports it; parsing continues", "Type inference reports it; MIR lowering, Cranelift and the linker do not run", "Cranelift reports it while generating the add instruction", "The runtime reports it when the add executes"],
          answer: 1,
          explain: "The lexer and parser only look at shape, and <code>\"a\" + 1</code> has a valid shape. The type stage is the first that knows what the operands are. Everything after it assumes a valid program, so the build stops there.",
          hints: { 3: "That is how JavaScript behaves. BAML checks types before any code exists." },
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
      lede: "The compiler has produced a description of your function. Something has to make the CPU do what it says. There are three ways, and BAML has two of them.",
      html: `
<h2>1. The picture</h2>
<p>A CPU executes one thing: its own machine instructions. Your function is not in that form when you write it. So either someone translates it into machine instructions before it runs, or a program that <em>is</em> machine instructions reads your function and acts it out.</p>
<p>Step through one small function run both ways:</p>
${widget("frames", { id: "dispatch" })}
<p>The widget below shows where the time goes in each mode as a program starts and keeps running:</p>
${widget("modes")}

<h2>2. The precise version</h2>
<ul>
  <li><b>Bytecode</b> is a compact list of instructions for an imaginary machine that is simpler than a real CPU. No hardware executes it.</li>
  <li>An <b>interpreter</b> is a program that reads such instructions one at a time and performs each. A <b>virtual machine (VM)</b> is an interpreter together with the memory management and libraries the program needs.</li>
  <li><b>Dispatch</b> is the step where the interpreter looks at an instruction and jumps to the code that handles that kind.</li>
  <li>A <b>JIT (just-in-time) compiler</b> translates to machine code while the program is running. The time before the important code has been translated is called <b>warm-up</b>.</li>
  <li>An <b>AOT (ahead-of-time) compiler</b> translates to machine code before the program runs, on the build machine.</li>
</ul>
${table([
  ["Strategy", "What ships", "Where time is spent", "You know it as"],
  ["<b>Interpreter / VM</b>", "Bytecode plus a program that loops over it", "Every operation pays for fetch and dispatch, every time it runs", "CPython, plain <code>baml pack</code>"],
  ["<b>JIT</b>", "Source or bytecode plus a compiler inside the runtime", "Warm-up while hot code is compiled at run time", "V8, the JVM"],
  ["<b>AOT</b>", "Machine code plus a runtime library with no compiler in it", "All compilation happens at build time", "Go, Rust, <code>baml pack --native</code>"],
])}
<p>BAML has the first and the third. Plain <code>baml pack</code> appends your compiled program to a prebuilt host binary that contains the VM. <code>baml pack --native</code> runs Cranelift and the system linker and produces a binary with no interpreter in it. The rest of this tour is about the second path.</p>

<h2>3. Real code</h2>
<p><b>Example 1: the same function for both targets.</b> The source, then what the VM path stores, then what the native path starts from. All three are files in the repository.</p>
${code("crates/baml_tests/baml_src/ns_fixtures/ns_short_circuit_locals/short_circuit_locals.baml", AND_SRC)}
${code("bytecode.snap: instructions for the VM's operand stack", AND_BYTECODE)}
${code("mir.snap: the form Cranelift translates (condensed to one line per block)", String.raw`
fn user.fixtures.short_circuit_locals.chained_and(a: bool, b: bool, c: bool) -> bool {
    bb0: { branch copy _1 -> [bb2, bb1]; }
    bb1: { _7 = const false; goto -> bb3; }
    bb2: { _7 = copy _2;     goto -> bb3; }
    bb3: { _6 = copy _7; branch copy _6 -> [bb5, bb4]; }
    bb4: { _5 = const false; goto -> bb6; }
    bb5: { _5 = copy _3;     goto -> bb6; }
    bb6: { _4 = copy _5; _0 = copy _4; return; }
}`)}
<p>The bytecode pushes and pops values on an <b>operand stack</b>, a scratch list the interpreter keeps. The MIR names every value with a numbered variable instead. Variables map onto CPU registers. An operand stack does not, which is one reason the native path starts from MIR and not from bytecode.</p>
<p><b>Example 2: where the two paths split.</b> One flag, checked at the top of the pack command.</p>
${code("crates/baml_cli/src/pack_command.rs (abridged)", String.raw`
// The output is the host binary (baml-pack-host) with a PackEnvelope
// (borsh-serialized) appended in an OS-native section. At runtime the
// host extracts the envelope, initializes the engine, and invokes the
// baked-in target with an auto-CLI parser driven by its signature.
...
    /// Compile directly to a standalone native executable via Cranelift (AOT)
    /// instead of embedding the VM host.
    #[arg(long, help_heading = "Build options")]
    pub native: bool,
...
    fn run_with_reporter(&self, reporter: &Reporter) -> Result<()> {
        self.validate_flags()?;
        if self.native {
            return self.run_native(reporter);
        }
        ...`)}
<p><b>Example 3: Cranelift called as a library.</b> Cranelift is best known as the JIT inside Wasmtime. It is a library: you hand it a function in its IR and it returns machine code bytes. Whether those bytes are executed immediately (JIT) or written to a file (AOT) is up to the caller. BAML writes them to an object file and passes that to the linker.</p>
${code("crates/baml_cli/src/pack_command.rs", String.raw`
let native_obj = baml_cranelift::compile(
    &linked,            // the whole program as linked MIR
    &roots,             // the functions you asked to pack
    Some(&pack_mode),
    &cranelift_target,  // which CPU and OS to generate for
    &options,
)`)}
${note("key", "Consequence", `<p>An AOT binary cannot compile new code, because the compiler stayed on the build machine. BAML's standard library has a function that compiles BAML source at run time, <code>reflect.Package.compile</code>. It works in the VM and is not implemented in native binaries today. It comes back in the wasm module of this tour.</p>`)}
${bridge(`<p>AOT against JIT is the same trade as server-side rendering against client-side rendering: do the expensive work once at build time and ship the result, or ship the machinery and do the work on every start. An interpreter is the third option: ship a template engine and evaluate the template on every request.</p>`)}
${quiz("aot")}
${quiz("ships")}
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
        ships: {
          type: "mc",
          q: "You run plain <code>baml pack main</code> (without <code>--native</code>). What is inside the file it produces?",
          options: ["Machine code for your functions and nothing else", "A prebuilt host binary that contains the VM, with your compiled program appended to it", "Your <code>.baml</code> source and a full compiler", "Only bytecode; you need BAML installed to run it"],
          answer: 1,
          explain: "The host binary is the interpreter. Your program rides along as data in a section of the same file, and the host reads it at start-up. The file runs by itself, but your functions are interpreted.",
          hints: { 0: "That describes <code>--native</code>." },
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
<h2>1. The picture</h2>
<p>A function is running. It has a parameter, it computes an integer, and it creates an object. Those three values exist physically somewhere in the machine. In JavaScript you never choose where, so the question stays invisible. A compiler has to answer it for every value.</p>
${fig(THREE_PLACES, "The three places, with the values from the animation below. The arrow is a pointer: a stack slot that holds the address of a heap object.")}
<p>Watch one call create an object and return it:</p>
${widget("frames", { id: "memory" })}
<p>Now watch the stack alone, during a function that calls itself:</p>
${widget("frames", { id: "recursion" })}

<h2>2. The precise version</h2>
<ul>
  <li>A <b>register</b> is one of a small number of 64-bit storage slots inside the CPU. Arithmetic instructions read and write registers directly.</li>
  <li>The <b>stack</b> is a contiguous block of memory used in last-in-first-out order. A <b>frame</b> is the part of it that belongs to one call. The <b>stack pointer</b> is the register that holds the address of the newest frame.</li>
  <li>The <b>heap</b> is a large pool of memory where objects can be created and die in any order. To <b>allocate</b> is to reserve part of it for a new object.</li>
  <li>A <b>pointer</b> (or reference) is a value that is the memory address of something else.</li>
  <li>The <b>garbage collector</b> is the part of the runtime that finds heap objects nothing points to any more and reuses their memory.</li>
</ul>
${table([
  ["", "Registers", "Stack", "Heap"],
  ["What it is", "A few dozen 64-bit slots inside the CPU", "A contiguous block of memory per thread (or per task), used in strict last-in-first-out order", "A large pool of memory where objects can be created and die in any order"],
  ["Cost to use", "None: instructions operate on them directly", "One add or subtract on the stack pointer per call", "An allocation, a header per object, and later work for the collector"],
  ["Lifetime", "Until overwritten", "Until the function returns", "Until nothing points to it any more"],
  ["Who frees it", "Nobody", "Returning frees it automatically", "The garbage collector"],
  ["Holds", "Values being computed right now", "Locals that do not fit in registers, return addresses", "Anything that outlives the function that made it, or whose size is not fixed"],
])}
<h3>Why the stack is so cheap</h3>
<p>Calls nest: the function called last always returns first. So all memory in use by calls is one contiguous region with a single moving edge, the stack pointer. Entering a function moves the edge by the frame's size. Leaving moves it back. There is no bookkeeping, no search for free space, and no fragmentation.</p>
<p>The price is the rule that made it cheap. A frame dies when its function returns, so nothing that must live longer can be stored in it. That is what "escaping" means on the escape-analysis page: the value needs to outlive the frame.</p>
<h3>Why a pointer changes everything</h3>
<p>An integer in a frame is self-contained. A pointer's meaning depends on something elsewhere staying where it is and staying alive. Most of the machinery in a language runtime exists to keep pointers valid:</p>
<ul>
  <li>The collector must <em>find</em> every pointer to decide what is alive. That is what stack maps are for.</li>
  <li>If the collector <em>moves</em> an object, it must rewrite every pointer to it.</li>
  <li>If two threads share a pointer, they can touch the same object at the same instant. That is what the page on 128-bit atomics is about.</li>
</ul>

<h2>3. Real code</h2>
<p><b>Example 1: the compiler knows the kind of every variable.</b> These are the local declarations from a real MIR snapshot. The type after the colon is what lets the backend decide: an <code>int</code> or <code>bool</code> is a plain value that can sit in a register, and an <code>int[]</code> is a pointer to a heap object that the collector must know about.</p>
${code("crates/baml_tests/snapshots/baml_src/ns_fixtures/ns_short_circuit_locals/mir.snap", String.raw`
fn user.fixtures.short_circuit_locals.conditional_short_circuit_in_loop(items: int[], a: bool, b: bool) -> int {
    // Locals:
    let _0: int // _0 // return
    let _1: int[] // items // param          <- pointer to a heap array
    let _2: bool // a // param               <- plain value
    let _3: bool // b // param
    let _4: bool // x
    let _5: int // hits                      <- plain value
    let _6: baml.iter.Iterator<Error = never, Item = int>   <- pointer
    ...`)}
<p>The arrows are annotations added for this page. The rest is the snapshot.</p>
<p><b>Example 2: the size of a task's stack.</b> One constant in the scheduler.</p>
${code("crates/bex2_scheduler/src/stack.rs", String.raw`
/// Default usable virtual size for spawned BexTask stacks (256 KiB).
pub const DEFAULT_TASK_STACK_USABLE: usize = 256 * 1024;`)}
<p><b>Example 3: the door to the heap.</b> When generated code needs memory for an object and its fast path has run out of room, it calls this runtime function. Two arguments in registers, one pointer back in a register.</p>
${code("crates/bex2_runtime/src/alloc_abi.rs", String.raw`
/// Slow-path raw bump allocation called from Cranelift-compiled code when the
/// worker's private TLAB is exhausted.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc(worker: *mut OSWorker, size: usize) -> *mut u8 {
    unsafe { (*worker).alloc_raw(size) }
}`)}
<p>A <b>TLAB</b> (thread-local allocation buffer) is a chunk of heap that one worker thread hands out from without asking anyone. The runtime module covers it.</p>
<p><b>Example 4: where each value in a small function lives.</b> This annotation is illustrative. The real placement is decided by Cranelift's register allocator per function.</p>
${code("BAML (annotated by hand)", String.raw`
function make_user(age: int) -> User {
    let bonus = age + 1;                        // age, bonus: registers
    let u = User { name: "ada", age: bonus };   // the object: heap.  u: a register holding its address
    u                                           // the address is returned in a register
}`)}
<h3>Where these show up in BAML</h3>
${table([
  ["Place", "In BAML native", "Size"],
  ["Registers", "Unboxed <code>int</code>, <code>float</code>, <code>bool</code> locals. One register is reserved for a pointer to the current worker thread's state for the whole run (a \"pinned\" register; the Cranelift module explains it).", "about 30 on arm64, 16 on x86-64"],
  ["Stack", "One per task, not per OS thread. Suspending a task parks its whole stack.", "256 KiB each"],
  ["Heap", "Class instances, strings, arrays, maps, closures. Managed by <code>bex2_heap</code>.", "grows on demand"],
])}
<p>A stack of fixed size can run out. Deep recursion pushes frames until the edge passes the end of the block: a <b>stack overflow</b>. BAML checks for this at the start of a function (all but tiny ones that call nothing and never loop) by comparing the frame's position with a limit, and raises a catchable error instead of crashing.</p>
${bridge(`<p>The stack is an arena allocator scoped to a request: allocate by bumping, free everything at once when the request ends. The heap is a general-purpose store with independent object lifetimes, which is why it needs something like reference tracking to know when to delete. A register is a local variable in the hottest loop of your service: no lookup, no indirection.</p>`)}
${quiz("where")}
${quiz("frames-count")}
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
        "frames-count": {
          type: "mc",
          q: "<code>main</code> calls <code>fact(3)</code>, and <code>fact(n)</code> calls <code>fact(n - 1)</code> until <code>n</code> is 1. At the moment <code>fact(1)</code> is running, how many frames of <code>fact</code> are on the stack?",
          options: ["One, because it is the same function", "Three: one per call that has started and not yet returned", "None; recursion uses the heap", "Six, the value of 3 factorial"],
          answer: 1,
          explain: "A frame belongs to a call, not to a function. <code>fact(3)</code> and <code>fact(2)</code> are both waiting for a result, and each needs its own <code>n</code>.",
          hints: { 0: "Then where would the waiting calls keep their own value of n?" },
        },
        dangling: {
          type: "text",
          q: "Explain why freeing stack memory needs no garbage collector but freeing heap memory does.",
          rubric: "Stack frames have nested lifetimes that follow the call structure: the most recently called function always returns first, so its frame is always at the edge of the stack, and freeing is just moving the stack pointer back; the compiler knows statically when each frame dies (at return). Heap objects have lifetimes independent of any call: they can be returned, stored in other objects or globals, and shared, so the program text does not say when the last reference disappears. Something has to determine at run time that no pointer to an object remains, which is what a tracing collector does by following pointers from roots (or what reference counting does incrementally). Languages without a collector push that job to the programmer (free) or to a static ownership system (Rust).",
        },
      },
    },
    {
      id: "cpu",
      title: "The program counter, the stack pointer, and a call",
      lede: "Every later page talks about registers, frames, return addresses, and function pointers. This page runs a real instruction sequence one step at a time, so that each of those words refers to something you have watched move.",
      html: `
<h2>1. The picture</h2>
<p>A CPU is a loop with almost no state. It holds a few dozen 64-bit numbers called registers. One of them, the <b>program counter</b>, holds the address of the next instruction. The loop is: read the instruction at that address, do what it says, advance the program counter by the size of an instruction. Everything a program does is built from that.</p>
<p>The instructions themselves are in memory. Compiled code is bytes in the executable file, and when the process starts the operating system maps those bytes into the process's memory, marked readable and executable but not writable. The program counter is an ordinary memory address that points into that region. This is true of every native program, not just of the simulator below. Code and data share one address space, which is why the address of a function can be stored in a variable like any other number.</p>
<p>Four registers carry the whole mechanism of calling a function. Nothing else is involved:</p>
${table([
  ["Register", "arm64 name", "Holds", "Changed by"],
  ["Program counter", "<code>pc</code>", "The address of the next instruction", "Every instruction (+4), and every branch, call, and return"],
  ["Stack pointer", "<code>sp</code>", "The lowest address of the stack that is in use. Everything below it is free.", "Function entry (down) and exit (up)"],
  ["Frame pointer", "<code>x29</code>", "The address, inside the current frame, where the caller's frame pointer and the return address were saved", "Function entry and exit"],
  ["Link register", "<code>x30</code>", "The address to return to", "Every call instruction; restored before returning"],
])}
<p>The simulator below is a real interpreter for a handful of arm64 instructions. It is not a scripted slideshow: the register and memory values are computed by executing the code on the left. Step through the first tab slowly. Each step flashes exactly what changed.</p>
${widget("cpu")}
<p>Three things to look for:</p>
<ul>
  <li><b>A call does not touch the stack.</b> <code>bl</code> changes two registers, <code>pc</code> and <code>x30</code>. The return address reaches the stack only when the callee's first instruction saves it. A function that calls nothing (<code>inc</code>) never saves it at all.</li>
  <li><b><code>sp</code> and <code>x29</code> are just numbers that move.</b> "Pushing a frame" is a subtraction. "Popping" is an addition. The memory is not cleared, which is why the freed cells still show their old values.</li>
  <li><b>A function pointer is an address in a register.</b> In the second and third tabs the instruction <code>blr x8</code> is identical. Only the number in <code>x8</code> differs, and the program goes somewhere else.</li>
</ul>

<h2>2. The precise version</h2>
<ul>
  <li><b>Instruction.</b> On arm64 every instruction is exactly 4 bytes, so "the next instruction" is <code>pc + 4</code>. On x86-64 instructions vary from 1 to 15 bytes and the same idea holds with different arithmetic.</li>
  <li><b>Branch.</b> An instruction that writes <code>pc</code>. A loop is a branch backwards; an <code>if</code> is a branch that happens only when a condition holds.</li>
  <li><b>Call.</b> A branch that first writes the address of the following instruction into <code>x30</code>. <code>bl label</code> is a direct call: the destination is part of the instruction. <code>blr x8</code> is an indirect call: the destination is read from a register.</li>
  <li><b>Return.</b> <code>ret</code> copies <code>x30</code> into <code>pc</code>.</li>
  <li><b>Frame.</b> The bytes between <code>sp</code> at function entry and <code>sp</code> after the first instruction. It holds the saved pair, and any locals that could not stay in registers.</li>
  <li><b>Prologue and epilogue.</b> The instructions at the start of a function that open the frame, and the ones at the end that close it.</li>
  <li><b>Function pointer.</b> The address of a function's first instruction, held as an ordinary 64-bit value.</li>
</ul>
${table([
  ["Instruction", "What it does to the four registers", "What it does to memory"],
  ["<code>stp x29, x30, [sp, #-16]!</code>", "<code>sp</code> = <code>sp</code> − 16", "writes <code>x29</code> at <code>[sp]</code> and <code>x30</code> at <code>[sp+8]</code>"],
  ["<code>mov x29, sp</code>", "<code>x29</code> = <code>sp</code>", "nothing"],
  ["<code>bl f</code>", "<code>x30</code> = <code>pc</code> + 4, then <code>pc</code> = address of <code>f</code>", "nothing"],
  ["<code>blr x8</code>", "<code>x30</code> = <code>pc</code> + 4, then <code>pc</code> = <code>x8</code>", "nothing"],
  ["<code>ldp x29, x30, [sp], #16</code>", "reloads <code>x29</code> and <code>x30</code>, then <code>sp</code> = <code>sp</code> + 16", "reads only"],
  ["<code>ret</code>", "<code>pc</code> = <code>x30</code>", "nothing"],
])}
<h3>Why keep a frame pointer at all</h3>
<p><code>sp</code> alone is enough to run the program. The frame pointer exists for whoever needs to look at the stack from outside. Each frame's saved <code>x29</code> holds the address of the previous frame's saved pair, so the frames form a linked list that starts in the <code>x29</code> register. Next to each link sits the return address, which identifies the function. Following that list is how a stack trace is produced, and it is how BAML's collector visits every frame to find references.</p>
<p>x86-64 has the same four roles under different names: <code>rip</code> is the program counter, <code>rsp</code> the stack pointer, <code>rbp</code> the frame pointer. It has no link register: its <code>call</code> instruction pushes the return address straight onto the stack, and <code>ret</code> pops it.</p>

<h2>3. Real code</h2>
<p><b>Example 1: BAML asks Cranelift to keep frame pointers.</b> A compiler may drop the frame pointer to free a register. BAML turns that off, because its runtime walks the chain. The same block reserves one more register for the runtime:</p>
${code("crates/baml_cranelift/src/codegen.rs", `
    flag_builder
        .set("preserve_frame_pointers", "true")
        .map_err(|e| {
            CompileError::Codegen(format!("failed to set preserve_frame_pointers: {e}"))
        })?;
    // ...
    // Reserve the target pinned register (\`x21\` on AArch64, \`r15\` on x86_64)
    // to carry \`mutator: *mut Mutator\` across internal BAML calls without
    // passing it as an explicit argument. Both registers are callee-saved in
    // AppleAarch64, SystemV, and WindowsFastcall and are saved/restored by
    // every C->BAML entry stub in \`trampoline.rs\`.
    flag_builder
        .set("enable_pinned_reg", "true")`)}
<p>So in BAML-generated code there is a fifth special register. <code>x21</code> always holds a pointer to the runtime state of the thread running this code (the comment calls it the mutator). Generated code reaches fields such as the stack limit with one load from <code>[x21 + offset]</code>, with no function call and no argument passed.</p>
<p><b>Example 2: the frame pointer used as a measurement.</b> On entry to most functions, generated code compares the frame pointer with a limit to detect a stack that is nearly full. This is the instruction sequence from the page on how BAML uses Cranelift:</p>
${code("arm64, as generated (illustrative registers)", `
ldr  x9, [x21, #stack_limit]   ; load the limit from the runtime state
cmp  x29, x9                   ; is the frame pointer below it?
b.lo slow_path                 ; unsigned "lower": yes, ask the runtime what to do`)}
<p><b>Example 3: an indirect call in the code generator.</b> When BAML calls through a function value, the generator emits Cranelift's <code>call_indirect</code>, which becomes <code>blr</code> on arm64 and <code>call *reg</code> on x86-64. <code>fn_ptr</code> is an ordinary 64-bit value, exactly like <code>x8</code> in the simulator:</p>
${code("crates/baml_cranelift/src/lower.rs", `
    pub(super) fn emit_call_indirect_trampoline(
        builder: &mut FunctionBuilder<'_>,
        sig_ref: ir::SigRef,
        fn_ptr: ir::Value,
        args_slice: &[GcVal],
        ta_ptr: ir::Value,
        nta: ir::Value,
    ) -> GcVal {
        let out_slot = alloc_value_slot(builder);
        let out_addr = builder.ins().stack_addr(types::I64, out_slot, 0);
        zero_value_slot(builder, out_addr);
        let raw = expand_rt_args(
            builder,
            &[
                RtArg::Mutator,
                RtArg::ValSliceWithLen(args_slice),
                RtArg::Raw(out_addr),
                RtArg::Raw(ta_ptr),
                RtArg::Raw(nta),
            ],
        );
        let _ = builder.ins().call_indirect(sig_ref, fn_ptr, &raw);
        load_value_from_slot(builder, out_slot)
    }`)}
<p>Notice <code>stack_addr</code>: the result is written into a slot in the caller's own frame, and the callee is handed the address of that slot. That is a pointer into the stack, which is legal natively and impossible in WebAssembly.</p>
<p><b>Example 4: the same indirect call in WebAssembly.</b> Wasm code has no addresses, so a function pointer cannot be a number that means "jump here". It is an index into a table that the engine owns, and the engine checks the type before calling:</p>
${code("hand-written wasm", `
(table 2 funcref)
(elem (i32.const 0) $triple $square)        ;; slot 0 = $triple, slot 1 = $square
(func $apply (param $x i64) (param $f i32) (result i64)
  (call_indirect (type $unary) (local.get $x) (local.get $f)))`)}
${bridge(`<p>The program counter is a cursor into an array of instructions, like the index variable of an interpreter loop. A call is "remember my cursor, set it to the callee's start". A return is "set the cursor back". A function pointer is what you get when you store a cursor position in a variable: in JavaScript terms, <code>const f = square</code> stores which function to run, and <code>f(7)</code> is the indirect call. The difference is that the CPU does no checking. It will jump to any number you give it.</p>`)}
${quiz("bl")}
${quiz("leaf")}
${quiz("after-ret")}
${quiz("fnptr")}
${quiz("chain")}`,
      quizzes: {
        bl: {
          type: "mc",
          q: "The instruction at address <code>0x100c</code> is <code>bl double_inc</code>, and <code>double_inc</code> starts at <code>0x101c</code>. Immediately after it executes, what do <code>pc</code> and <code>x30</code> hold?",
          options: ["<code>pc</code> = 0x1010, <code>x30</code> = 0x101c", "<code>pc</code> = 0x101c, <code>x30</code> = 0x1010", "<code>pc</code> = 0x101c, <code>x30</code> = 0x100c", "<code>pc</code> = 0x101c, and 0x1010 has been pushed on the stack"],
          answer: 1,
          explain: "<code>bl</code> writes the address of the following instruction into the link register and the destination into the program counter. On arm64 the stack is not involved until the callee chooses to save <code>x30</code>.",
          hints: { 2: "Returning to 0x100c would execute the call again, forever.", 3: "That is what x86-64's call instruction does. arm64 uses a register." },
        },
        leaf: {
          type: "mc",
          q: "In the simulator, <code>inc</code> has no <code>stp</code>/<code>ldp</code> pair. Why is that safe for <code>inc</code> but not for <code>double_inc</code>?",
          options: ["<code>inc</code> is shorter than 16 bytes", "<code>inc</code> makes no call, so nothing overwrites <code>x30</code> before its <code>ret</code>", "<code>inc</code> does not use <code>x0</code>", "Leaf functions return through <code>x29</code> instead"],
          answer: 1,
          explain: "The only reason to save <code>x30</code> is that a later <code>bl</code> or <code>blr</code> will overwrite it. A function that calls nothing can return through the value it was given.",
        },
        "after-ret": {
          type: "mc",
          q: "After <code>double_inc</code> returns, the simulator still shows its saved values in the cells below <code>sp</code>. What does that tell you?",
          options: ["The simulator has a bug", "Returning releases memory by moving <code>sp</code>; it does not erase anything", "Those cells are now owned by <code>main</code>", "The values are kept so the function can be resumed"],
          answer: 1,
          explain: "Freeing a frame is one addition. The bytes stay until a later call writes over them, which is why reading an uninitialised local in C yields leftovers from an earlier call.",
        },
        fnptr: {
          type: "mc",
          q: "In the function-pointer tabs, <code>apply</code> contains <code>blr x8</code>. What decides which function runs?",
          options: ["The linker, when the program is built", "The type of <code>x0</code>", "Whatever 64-bit value is in <code>x8</code> at that moment", "The order of the functions in the file"],
          answer: 2,
          explain: "An indirect call reads its destination from a register at run time. The value came from a table in memory, so changing which entry is loaded changes the callee without changing <code>apply</code>.",
        },
        chain: {
          type: "text",
          q: "A profiler interrupts a running native program and wants to print the chain of functions currently in progress. It can read the registers and memory. Describe how it finds that chain, and say what would break if the compiler had been allowed to omit frame pointers.",
          rubric: "Start from the x29 (frame pointer) register. It holds the address of the current frame's saved pair: at [x29] is the caller's saved frame pointer and at [x29+8] is the saved return address (x30). The return address identifies which function the caller is (by looking up which function contains that address). Then follow the saved frame pointer to the caller's pair and repeat until reaching the bottom of the stack. The current function itself is identified by pc. Without frame pointers there is no linked list: x29 would be a general register, so the walker would need separate unwind tables describing every function's frame size at every instruction to find where each return address is stored. A good answer mentions the linked list of saved frame pointers, the adjacent return address, and that omitting frame pointers removes the links.",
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
      lede: "The first two stages turn a string of characters into a tree. This page shows both happening one step at a time, then the code that does it.",
      html: `
<h2>1. The picture</h2>
<p>You type <code>let n = 42; // hi</code>. To the compiler this is 17 characters in a row. Before it can do anything else, it has to find the words.</p>
<p>A <b>lexer</b> does that. It walks the text from left to right and cuts it into <b>tokens</b>: the smallest pieces that mean something, such as a keyword, a name, a number or a symbol.</p>
${widget("frames", { id: "lexer" })}
<p>Tokens are a flat list. <code>a + b * c</code> is five tokens (plus spaces), and nothing in the list says that the multiplication happens first. A <b>parser</b> reads the tokens and builds a tree. In the tree, an operation that happens first sits deeper.</p>
<p>Type in the box and watch both stages. The lab is a small model written for this tour. It is not the BAML parser.</p>
${widget("lab", { views: "tokens,tree", expr: "a + b * c" })}
<p>How does the parser decide what nests inside what? BAML's expression parser gives every operator a pair of numbers and compares them. Step through it:</p>
${widget("frames", { id: "pratt" })}
<p>Source code in an editor is wrong most of the time, because you are in the middle of typing it. So the parser must also produce a tree when the input is broken:</p>
${widget("frames", { id: "recover" })}

<h2>2. The precise version</h2>
${table([
  ["Term", "Meaning"],
  ["Token", "A kind (such as <code>Word</code> or <code>Integer</code>) plus a position in the text."],
  ["Trivia", "Tokens the grammar ignores: whitespace, newlines, comments. BAML keeps them in the token list."],
  ["Grammar", "The rules that say which sequences of tokens form a valid program, for example \"a function is the keyword <code>function</code>, a name, a parameter list, an arrow, a type, a body\"."],
  ["Syntax tree", "The tokens arranged into nested nodes according to the grammar. Also called a concrete syntax tree (CST) because it keeps every token."],
  ["Precedence", "Which of two different operators takes the operand between them. <code>*</code> has higher precedence than <code>+</code>."],
  ["Associativity", "The same question for two operators of equal precedence. <code>a - b - c</code> means <code>(a - b) - c</code>: subtraction is left-associative."],
  ["Binding power", "Precedence and associativity expressed as two numbers per operator, one for each side. The technique is called Pratt parsing or precedence climbing."],
  ["Lossless", "The tree plus the text reproduce the original file exactly, including comments and spacing."],
  ["Arena", "A vector that holds all nodes of one type. Nodes refer to each other by index into an arena, not by pointer."],
  ["<code>Missing</code>", "A marker stored in the tree where the grammar required something and the text did not have it."],
  ["<code>Bogus</code>", "A node that holds a range of tokens that fit no rule, so that they still have a place in the tree."],
])}
<p>Three properties hold for BAML's lexer and parser, whatever the input:</p>
<ol>
  <li><b>The lexer never fails.</b> Every byte of the file lands in exactly one token. A character no rule matches becomes a token of kind <code>Error</code>.</li>
  <li><b>The parser always returns a tree.</b> <code>Missing</code> and <code>Bogus</code> fill the gaps.</li>
  <li><b>A <code>Missing</code> or <code>Bogus</code> never appears without an error in the error list.</b> A parse with no errors has neither.</li>
</ol>
${note("key", "Why lossless and error-tolerant", `<p>The same parser serves the compiler, the formatter, and the language server. A formatter needs the comments. An editor needs a tree for a file that is broken right now.</p>`)}

<h2>3. Real code</h2>
<p><b>Example 1: token rules.</b> The lexer is generated by the <code>logos</code> crate from attributes on an enum. <code>#[token]</code> matches a fixed string. <code>#[regex]</code> matches a pattern. A rule can name a Rust function to call when the token's extent cannot be described by a pattern.</p>
${code("crates/baml_syntax/src/token.rs (abridged)", String.raw`
pub enum TokenKind {
    #[regex(r"[ \t\u{feff}]+")]
    Whitespace,
    #[regex(r"\r?\n")]
    Newline,
    #[token("//", line_comment)]      // calls a function to find the end of the line
    LineComment,
    ...
    #[token("function")]
    Function,
    #[token("let")]
    Let,
    ...
    #[regex(r"[a-zA-Z_][a-zA-Z0-9_]*(\$[a-zA-Z_][a-zA-Z0-9_]*)*")]
    Word,
    #[regex(r"[0-9][0-9_]*")]
    #[regex(r"0[xX][0-9a-fA-F_]*")]
    Integer,
    ...
    /// Text no pattern matched.
    #[default]
    Error,
}`)}
<p><b>Example 2: what the lexer returns.</b> Two parallel arrays. A token has no text of its own and no end offset: its end is the next token's start.</p>
${code("crates/baml_syntax/src/token.rs", String.raw`
/// A file's tokens as two parallel arrays: kinds, and start offsets with one
/// trailing sentinel (the text length). Tokens are contiguous and cover the
/// whole text, so a token's end is the next token's start — gaps and overlaps
/// are unrepresentable, and text is recovered by slicing.
pub struct Tokens {
    kinds: Box<[TokenKind]>,
    starts: Box<[TextSize]>,
}`)}
<p><b>Example 3: the precedence table.</b> One declaration that the parser, the formatter and later stages all read. Each row is a pair (left power, right power). Lower rows bind tighter.</p>
${code("crates/baml_syntax/src/ops.rs (abridged)", String.raw`
define_operators! {
    binary {
        (4, 5)   => { NullCoalesce = ["?", "?"] },
        (6, 7)   => { Or = ["||"] },
        (8, 9)   => { And = ["&&"] },
        (10, 11) => { BitOr = ["|"] },
        (12, 13) => { BitXor = ["^"] },
        (14, 15) => { BitAnd = ["&"] },
        (16, 17) => { Eq = ["=="], Ne = ["!="] },
        IS_BINDING_POWER => { Lt = ["<"], Gt = [">"], Le = ["<="], Ge = [">", "="], ... },   // (18, 19)
        (20, 21) => { Shl = ["<<"], Shr = [">", ">"] },
        (22, 23) => { Add = ["+"], Sub = ["-"] },
        (24, 25) => { Mul = ["*"], Div = ["/"], Mod = ["%"] },
    }
    ...
}`)}
<p><b>Example 4: the loop from the animation.</b> This is the part of the expression parser that handles binary operators.</p>
${code("crates/baml_parser/src/expr.rs (abridged)", String.raw`
/// An expression whose operators bind at least min_bp.
fn expr_bp(p: &mut Parser<'_, '_>, min_bp: u8, r: Restrictions) -> Result<AnyExpr, Missing> {
    let lhs = prefix(p, r)?;
    Ok(infix(p, lhs, min_bp, r))
}
...
            let Some(binding_power) = p
                .cur
                .nth(0)
                .and_then(|idx| BinaryOp::at(p.cur.tokens(), idx))
                .map(BinaryOp::binding_power)
            else {
                break;
            };
            let (left_bp, right_bp) = binding_power;
            if left_bp < min_bp {
                break;
            }
            let Some(op) = p.cur.eat_op::<BinaryOp>() else {
                break;
            };
            let rhs = expr_bp(p, right_bp, r);
            lhs = AnyExpr::Binary(p.alloc(mark, BinaryExpr { lhs, op, rhs }));`)}
<p><b>Example 5: a node type.</b> The tree has no generic "node" type. Each kind of node is a Rust struct, and the type of each field says whether that piece is always there, optional in the grammar, or required but possibly absent in broken code.</p>
${code("crates/baml_syntax/src/nodes/items.rs", String.raw`
pub struct FunctionDef {
    pub docs: List<AnyDoc>,
    pub modifier: Option<Token![FunctionModifier]>,
    pub rust_crate: Option<Id<StringLit>>,
    pub kw: Token!["function"],                    // always present, or this would not be a FunctionDef
    pub name: Result<Id<Name>, Missing>,           // required; Missing if the text has none
    pub generics: Option<Id<GenericParamList>>,    // optional in the grammar
    pub params: Result<Id<ParamList>, Missing>,
    pub ret: Result<Id<ReturnType>, Missing>,
    pub throws: Option<Id<ThrowsClause>>,
    pub body: Option<Result<AnyFunctionBody, Missing>>,
}`)}
<p><code>Id&lt;Name&gt;</code> is an index into the arena of <code>Name</code> nodes. The comments on the right were added for this page.</p>
<p><b>Example 6: a valid parse.</b> Input: <code>function f(a: int, b: int) -> int { -a * b + -a.b() }</code>. The numbers after <code>@</code> are byte ranges in the text. Look at the body: <code>+</code> is at the top, <code>*</code> is its left child, and each unary minus is below the operator next to it.</p>
${code("crates/baml_parser/src/snapshots/baml_parser__tests__prefix_operators_bind_above_binary_operators.snap (body only)", String.raw`
    body: Block@34..53
      l: LBrace "{" @34..35
      tail: BinaryExpr@36..51
        lhs: BinaryExpr@36..42
          lhs: UnaryExpr@36..38
            op: Minus "-" @36..37
            operand: PathExpr@37..38
              head: Name@37..38
                token: Word "a" @37..38
          op: Star "*" @39..40
          rhs: PathExpr@41..42
            head: Name@41..42
              token: Word "b" @41..42
        op: Plus "+" @43..44
        rhs: UnaryExpr@45..51
          op: Minus "-" @45..46
          operand: CallExpr@46..51
            callee: PathExpr@46..49
              ...`)}
<p><b>Example 7: a broken parse.</b> The input from the recovery animation, with the function's part of the tree and the full error list.</p>
${code("crates/baml_parser/src/snapshots/baml_parser__tests__missing_pieces_are_reported_once.snap (abridged)", String.raw`
SourceFile@0..51
  items: FunctionDef@0..17
    kw: Function "function" @0..8
    name: <missing @9>
    params: ParamList@9..12
      l: LParen "(" @9..10
      params: Param@10..11
        name: Name@10..11
          token: Word "x" @10..11
        ascription: TypeAscription@<empty>
          ty: <missing @11>
      r: RParen ")" @11..12
    ret: ReturnType@13..15
      arrow: Arrow "->" @13..15
      ty: <missing @16>
    body: Block@16..17
      l: LBrace "{" @16..17
      r: <missing @18>
  items: ClassDef@18..25
    ...
  items: EnumDef@26..51
    ...
---
UnexpectedToken { expected: "function name", found: "'('", range: 9..10 }
UnexpectedToken { expected: "type annotation", found: "')'", range: 11..12 }
UnexpectedToken { expected: "type", found: "'{'", range: 16..17 }
UnexpectedToken { expected: "'}'", found: "class", range: 18..23 }
UnexpectedToken { expected: "class name", found: "'{'", range: 24..25 }
UnexpectedToken { expected: "'}'", found: "enum", range: 26..30 }
InvalidSyntax { message: "enum variants cannot have type annotations", range: 37..49 }`)}
${bridge(`<p>Lexing is splitting a log line into fields before you interpret them. Parsing is what <code>JSON.parse</code> does, for a richer grammar. Arena storage means nodes refer to each other by integer ID and live in a few big vectors. It is the same reason you would store a graph as tables with foreign keys instead of nested JSON: cheap to copy, cache-friendly, and easy to compare for change detection.</p>`)}
${quiz("prec")}
${quiz("bp")}
${quiz("missing")}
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
        bp: {
          type: "mc",
          q: "The parser has read <code>a</code> and <code>+</code> and is now parsing the right side of the <code>+</code> with <code>min_bp = 23</code>. It reads <code>b</code> and sees <code>-</code>, whose binding powers are (22, 23). What does it do?",
          options: ["Takes the <code>-</code>, producing <code>a + (b - ...)</code>", "Stops and returns <code>b</code>, because 22 is less than 23; the outer call takes the <code>-</code>", "Reports a syntax error", "Compares the values of <code>a</code> and <code>b</code>"],
          answer: 1,
          explain: "The left power of <code>-</code> (22) is below the minimum (23), so the inner call breaks out of its loop. The outer call then builds <code>(a + b)</code> and takes the <code>-</code> itself. That one-number gap is what makes operators of the same level group to the left.",
          hints: { 0: "That would make a - b - c mean a - (b - c)." },
        },
        missing: {
          type: "mc",
          q: "The parser reads <code>function (x) -> int { 1 }</code>. The function name is absent. What ends up in the tree?",
          options: ["Nothing: parsing stops with an error", "A <code>FunctionDef</code> whose <code>name</code> field is <code>Missing</code>, with the parameters, return type and body parsed normally, plus one error", "A <code>FunctionDef</code> named <code>x</code>", "A <code>Bogus</code> node covering the whole file"],
          answer: 1,
          explain: "The parser records the hole, reports it once, and does not consume the <code>(</code>, so everything after it is parsed as usual.",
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
<h2>1. The picture</h2>
<p>The parser has produced a tree for <code>n * factor + bonus + base</code>. The tree says there is a name spelled <code>factor</code> at a certain position in the file. It does not say which <code>factor</code>: a local variable, a parameter, a constant in another file. It also does not say whether multiplying it by <code>n</code> makes sense.</p>
<p>Three stages answer those questions, one each:</p>
${fig(flow([{ t: "Syntax tree", s: "what was typed" }, { t: "AST", s: "what was said" }, { t: "HIR", s: "what each name is", tone: "accent" }, { t: "Types", s: "what each value is", tone: "accent" }], { w: 150 }), "Each step answers one more question about the program.")}
<p><b>Which declaration does a name refer to?</b> The compiler looks outward from the place the name is used, one enclosing region at a time:</p>
${widget("frames", { id: "scopes" })}
<p><b>What type does each expression have?</b> The compiler walks the body and writes a type next to every expression, using the types it already knows for the parts:</p>
${widget("infer")}
<p><b>What about syntax that is not an expression?</b> BAML's function-calling-a-model syntax is rewritten into ordinary code before names or types are looked at:</p>
${widget("frames", { id: "llm-desugar" })}

<h2>2. The precise version</h2>
${table([
  ["Stage", "Crate", "Question it answers", "Output"],
  ["AST", "<code>baml_compiler2_ast</code>", "What declarations and expressions are in this file, ignoring how they were spelled?", "<code>Vec&lt;Item&gt;</code>; each function body is a tree of <code>Expr</code> and <code>Stmt</code>"],
  ["HIR", "<code>baml_compiler2_hir</code>", "What regions of the program exist, what names does each declare, and what does a name at a given place refer to?", "per file: a scope tree, an item tree, per-scope bindings"],
  ["Types", "<code>baml_compiler2_hir_ty</code>", "What is the type of every expression, and where do types not fit?", "per function: a map from expression to type, plus diagnostics"],
])}
<ul>
  <li><b>AST</b> stands for abstract syntax tree. "Abstract" means punctuation, comments and layout are gone. Only the structure that carries meaning is left.</li>
  <li>To <b>desugar</b> is to rewrite a convenient syntax into the plainer constructs it stands for. The AST stage does this for LLM functions and a few other forms.</li>
  <li>A <b>scope</b> is a region of the program together with the names declared directly in it. Scopes nest: a block inside a function inside a file inside a package.</li>
  <li><b>Name resolution</b> is finding the declaration a name refers to.</li>
  <li><b>HIR</b> stands for high-level IR: still shaped like the source, with the cross-references available.</li>
  <li>A function's <b>signature</b> is its name, parameters and return type: what a caller needs to know. Its <b>body</b> is the code inside.</li>
  <li><b>Type inference</b> is computing the type of an expression from the types of its parts, so you do not have to write it. <code>let a = 0</code> is an <code>int</code> because <code>0</code> is.</li>
  <li>A <b>diagnostic</b> is an error or warning tied to a position in the source.</li>
</ul>
<p>Everything after the type stage may assume the program is well-typed.</p>

<h2>3. Real code</h2>
<p><b>Example 1: what a file is, after the AST stage.</b> Seven kinds of top-level thing. An LLM function is not on the list: after desugaring it is a <code>Function</code>.</p>
${code("crates/baml_compiler2_ast/src/ast.rs", String.raw`
pub enum Item {
    Function(FunctionDef),
    Class(ClassDef),
    Enum(EnumDef),
    Interface(InterfaceDef),
    TypeAlias(TypeAliasDef),
    Let(LetDef),
    ImplementsFor(ImplementsForDef),
}`)}
<p><b>Example 2: the kinds of scope.</b> The scope tree for a file is built out of these.</p>
${code("crates/baml_compiler2_hir/src/scope.rs", String.raw`
pub enum ScopeKind {
    /// The compilation unit — collects all packages.
    Project,
    /// A unit of code with its own root (user, baml, env, ...).
    Package,
    /// A named subdivision within a package — can nest.
    Namespace,
    /// A .baml file — child of Package or innermost Namespace.
    File,
    /// Class body (fields + methods).
    Class,
    /// Enum body (variants).
    Enum,
    /// Function body.
    Function,
    /// Type alias RHS.
    TypeAlias,
    /// Block expression with let bindings.
    Block,
    /// Lambda expression body — own scope for per-scope incremental inference.
    Lambda,
    /// Match arm body — holds pattern bindings visible to the arm body and guard.
    MatchArm,
    ...
}`)}
<p><b>Example 3: the result of resolving one name.</b> There is no stored table from every name to its declaration. The answer is computed when asked, by the walk shown in the animation.</p>
${code("crates/baml_compiler2_hir/src/resolve.rs", String.raw`
/// What a name resolves to - produced on demand, NOT stored in a map.
///
/// Resolution order (innermost scope first):
/// 1. Let-bindings in the current scope (ScopeBindings::bindings)
/// 2. Parameters of the enclosing Function/Lambda scope (ScopeBindings::params)
/// 3. Walk ancestor scopes repeating 1-2
/// 4. Package-level names in the file's own namespace via package_items
///
/// There is no step 5: a name outside the file's own namespace is written
/// qualified (resolve_path_at), in any package including this one.
pub enum ResolvedName<'db> {
    /// Local variable (let binding or parameter).
    Local {
        name: Name,
        definition_site: Option<DefinitionSite>,
    },
    /// A top-level item from the file's own package_items.
    Item(Definition<'db>),
    /// An item from a dependency package (e.g. baml).
    Builtin(Definition<'db>),
    /// Could not resolve.
    Unknown,
}`)}
<p><b>Example 4: the result of type inference for one function.</b> Maps keyed by expression ID. The design follows rust-analyzer's <code>hir-ty</code>.</p>
${code("crates/baml_compiler2_hir_ty/src/infer.rs (abridged)", String.raw`
pub struct InferenceResult<'db, T = baml_type::Ty> {
    pub type_of_expr: FxHashMap<ExprId, T>,
    pub type_of_pat: FxHashMap<PatId, T>,
    /// The owner's effect: the declared clause when written, else the
    /// canonical union of the body's throw sites and callee throws
    /// (never when nothing throws).
    pub throws: T,
    /// Definite check failures, keyed by the checked expression:
    /// (expected, actual).
    pub type_mismatches: FxHashMap<ExprId, (T, T)>,
    ...
}`)}
<p><b>Example 5: inference on a loop.</b> The comments show what the type stage works out. Only the parameter and the return type were written by the programmer.</p>
${code("BAML (comments added by hand)", String.raw`
function while_loops_fib(n: int) -> int {
    let a = 0;          // inferred: int, from the literal
    let b = 1;          // inferred: int
    while (n > 0) {     // n > 0 is bool; a while condition must be bool: ok
        n -= 1;
        let t = a + b;  // int + int is int, so t is int
        b = a;          // assigning int to an int variable: ok
        a = t;
    }
    a                   // int, and the declared return type is int: ok
}`)}
<p><b>Example 6: types that never appeared in the source.</b> These are local declarations from the MIR of a <code>for (let i in items)</code> loop. The compiler created the iterator variable and the "next value or done" variable, and each has a precise type because inference assigned one. The last line is MIR narrowing <code>int | baml.iter.Done</code> to <code>int</code> after a test.</p>
${code("crates/baml_tests/snapshots/baml_src/ns_fixtures/ns_short_circuit_locals/mir.snap (excerpts)", String.raw`
    let _1: int[] // items // param
    let _6: baml.iter.Iterator<Error = never, Item = int>
    let _7: int | baml.iter.Done
    let _10: int // i
    ...
        _9 = narrow copy _7; // int | baml.iter.Done -> int`)}
<p><b>Example 7: an LLM function after desugaring.</b> The source has <code>client:</code> and <code>prompt:</code>. The MIR has two ordinary calls.</p>
${code("crates/baml_tests/baml_src/ns_fixtures/ns_llm_quoted_prompt (source, then two lines of mir.snap)", String.raw`
function QuotedPrompt(topic: string) -> string {
  client: QuotedPromptClient
  prompt: "Write one sentence. ..."
}

        _13 = call const fn user.fixtures.llm_quoted_prompt.QuotedPrompt@spec(copy _1) -> [bb8];
        ...
        _8 = call const fn ai.<(ai.Agent as ai.Runner)>.run<copy _15>(copy _9, copy _13, copy _14) -> [bb10];`)}
${bridge(`<p>Up to here BAML and TypeScript do the same job. Scopes work like JavaScript's lexical scoping. Inference works like <code>const x = 1</code> having type <code>number</code>. Desugaring is the step where JSX is rewritten into function calls.</p><p>The difference is what happens next. <code>tsc</code> erases the types and emits JavaScript. BAML keeps them, and uses them to choose machine representations: an <code>int</code> local can live in a CPU register as a raw 64-bit integer, with no boxing and no type check at run time.</p>`)}
${quiz("shadow")}
${quiz("desugar")}
${quiz("erase")}`,
      quizzes: {
        shadow: {
          type: "mc",
          q: "A file declares <code>const base = 10;</code> at the top level. A function in the same file contains <code>let base = 0;</code> and then uses <code>base</code>. Which declaration does the use refer to, and why?",
          options: ["The top-level one, because constants take priority", "The <code>let</code> inside the function, because the search starts at the innermost scope and stops at the first match", "It is an error to declare the same name twice", "Whichever was declared first in the file"],
          answer: 1,
          explain: "Resolution walks outward: the current block's <code>let</code> bindings, then parameters, then enclosing scopes, and only then the package's top-level names. The first hit wins. This is called shadowing.",
        },
        desugar: {
          type: "mc",
          q: "After the AST stage, how do later stages (HIR, types, MIR, Cranelift) treat a function declared with <code>client:</code> and <code>prompt:</code>?",
          options: ["Each stage has a special case for LLM functions", "As an ordinary function whose body builds an <code>ai.FunctionSpec</code> and runs it; no later stage needs a special case to compile it", "They skip it; LLM functions are handled only at run time", "It is turned into a string and sent to the model at compile time"],
          answer: 1,
          explain: "The declarative body is rewritten into normal expressions, and companion functions such as <code>@spec</code> and <code>@parse</code> are generated next to it. The MIR snapshot shows plain <code>call</code> terminators.",
        },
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
      lede: "You save a file in your editor. What does the compiler do in the next 20 ms? Very little, and this page shows how it knows what it can skip.",
      html: `
<h2>1. The picture</h2>
<p>Your project has 200 functions. You change one line inside one of them and save. The editor wants to show type errors again.</p>
<p>If the compiler were a script that runs from top to bottom, it would lex, parse, resolve and type-check all 200 functions on every save. BAML's front end is not a script. It is a set of functions whose results are stored, and each one runs again only if something it used has changed.</p>
<p>Follow one save. Watch which boxes run and which do not, and notice that nothing runs until something asks:</p>
${widget("frames", { id: "keystroke" })}
<p>Why did the callers of the edited function not get re-checked? Here is that part again, closer up:</p>
${widget("frames", { id: "salsa" })}
<p>And the contrasting case, where callers <em>do</em> have to be re-checked:</p>
${widget("frames", { id: "sig-change" })}

<h2>2. The precise version</h2>
<p>BAML's front end is built on <b>Salsa</b>, the framework rust-analyzer uses.</p>
${table([
  ["Term", "Meaning"],
  ["Input", "A value set from outside the compiler. In BAML: the text of each source file, and the list of packages."],
  ["Query", "A function of inputs and other queries, with no other effects. Its result is stored (<b>memoised</b>) under its arguments."],
  ["Dependency", "While a query runs, the database records every input and query it reads. That list is stored with the result."],
  ["Revision", "A counter that goes up each time an input is set. Each stored result remembers the revision at which it was last confirmed."],
  ["Demand-driven", "Setting an input computes nothing. A query runs when someone asks for its result and the stored one cannot be confirmed."],
  ["Early cutoff", "If a query re-runs and returns a value equal to its old one, the queries that read it are not re-run."],
])}
<p>The rule for reuse is one sentence: <b>a stored result is valid if every query it read last time would return an equal value now.</b></p>
${table([
  ["Query", "Crate", "Keyed by", "Returns"],
  ["<code>parse_typed</code> / <code>typed_tree</code>", "<code>baml_parser</code>", "file", "syntax tree and parse errors (lexing is inside this query)"],
  ["<code>file_ast</code>", "<code>baml_compiler2_hir</code>", "file", "AST items"],
  ["<code>file_semantic_index</code>", "<code>baml_compiler2_hir</code>", "file", "scope tree, item tree, bindings"],
  ["<code>function_signature</code>", "<code>baml_compiler2_hir</code>", "function", "parameters and return type as written"],
  ["<code>function_body</code>", "<code>baml_compiler2_hir</code>", "function", "the body's expressions, without source positions"],
  ["<code>infer_function_body</code>", "<code>baml_compiler2_hir_ty</code>", "function", "types and diagnostics"],
  ["<code>lower_package</code>", "<code>baml_compiler2_mir</code>", "package, optimisation level", "a <code>BcuModule</code> of MIR"],
])}
<p>The unit gets smaller as you go down: per file, then per function. That is what makes the firewall between functions possible. The real code splits some of these further (for example, a position-free <code>function_data</code> exists next to <code>function_signature</code>, which keeps positions). The table lists the main ones. MIR lowering is per package again, and its output, a <code>BcuModule</code>, is plain data with no references back into the database. Everything after that (MIR linking, Cranelift, the system linker) is ordinary batch code.</p>
${note("key", "Why bodies carry no source positions", `<p>If you add a blank line above a function, every byte offset inside it changes. If <code>function_body</code> stored those offsets, its result would differ and type inference would re-run for nothing. So the body is stored without positions, and a separate query holds the map from expressions to positions. A whitespace edit re-runs the per-file queries and stops before type inference.</p>`)}

<h2>3. Real code</h2>
<p><b>Example 1: the input.</b> The attribute <code>#[salsa::input]</code> makes this struct a handle to data stored in the database, with a generated setter.</p>
${code("crates/baml_base/src/files.rs", String.raw`
#[salsa::input(debug)]
pub struct SourceFile {
    /// Source text for the file
    #[returns(ref)]
    pub text: String,

    /// File path (for diagnostics and error reporting)
    #[returns(clone)]
    pub path: PathBuf,
    ...
}`)}
<p><b>Example 2: the save.</b> This is all that happens when the editor sends new text. The comment explains why even the setter is skipped when nothing changed.</p>
${code("crates/baml_db/src/db.rs", String.raw`
if let Some(&existing) = self.file_map.get(&path) {
    // Skip the setter when the text is unchanged: a Salsa set always
    // bumps the revision, and re-parsing an identical file to reach
    // early cutoff is wasted work.
    if existing.text(self) != text {
        existing.set_text(self).to(text.to_owned());
    }`)}
<p><b>Example 3: the first query.</b> <code>#[salsa::tracked]</code> turns a function into a query. The call <code>file.text(db)</code> is where the dependency on the input is recorded.</p>
${code("crates/baml_parser/src/queries.rs", String.raw`
/// Parse file.
#[salsa::tracked(returns(clone))]
pub fn parse_typed(db: &dyn salsa::Database, file: SourceFile) -> TypedParse<'_> {
    let parsed = parse(file.text(db));
    TypedParse::new(db, Arc::new(parsed.tree), parsed.errors.into())
}

/// The tree of file.
pub fn typed_tree(db: &dyn salsa::Database, file: SourceFile) -> Arc<FileTree> {
    parse_typed(db, file).tree(db)
}`)}
<p><b>Example 4: a query that calls another query.</b> <code>file_ast</code> asks for the tree. Salsa records "file_ast(file) read typed_tree(file)". The doc comment says why it is a query at all: several consumers need the same result.</p>
${code("crates/baml_compiler2_hir/src/lib.rs (abridged)", String.raw`
/// Syntax-tree -> AST lowering for one file, computed once and shared.
/// Salsa-tracked because several different consumers need a file's AST items:
/// file_semantic_index and the LSP check pass.
#[salsa::tracked(returns(ref))]
pub fn file_ast(db: &dyn Db, file: SourceFile) -> FileAst {
    let tree = baml_parser::typed_tree(db, file);
    ...
    let (mut items, diagnostics, env_var_refs) =
        baml_compiler2_ast::lower_tree::lower_file(&tree, Some(path.as_path()), Some(&test_owner));
    ...
}`)}
<p><b>Example 5: the per-function queries.</b> The body query's own comment states the firewall. The inference query's comment names early cutoff.</p>
${code("crates/baml_compiler2_hir/src/body.rs and crates/baml_compiler2_hir_ty/src/infer.rs", String.raw`
/// Salsa query: semantic function body (no source map).
///
/// Downstream type-checking queries depend on this and will NOT re-run on
/// whitespace-only file changes (the ExprBody arena is span-free).
#[salsa::tracked(returns(clone))]
pub fn function_body<'db>(db: &'db dyn crate::Db, function: FunctionLoc<'db>) -> Arc<FunctionBody> {

/// TRACKED (S2/S3): the crate's central query, per function. Inputs are
/// span-free by construction - the HIR body, the item type refs, the
/// body type refs, and the semantic index's structural joins (the
/// lambda-scope map replaced the last span dependence) - and the
/// PartialEq comparison gives downstream consumers early cutoff on
/// unchanged results.
#[salsa::tracked(returns(ref), cycle_initial = infer_function_body_cycle_initial)]
fn infer_function_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: baml_compiler2_hir::loc::FunctionLoc<'db>,
) -> InferenceResult<'db> {
    infer_body_impl(db, BodyOwnerId::Function(function))
}`)}
<p><b>Example 6: the last query.</b> MIR lowering for a whole package. Its key includes the optimisation level, so O1 and O2 results are stored side by side.</p>
${code("crates/baml_compiler2_mir/src/bcu/lower.rs", String.raw`
/// Lower a complete source-backed package root directly into a validated
/// BcuModule at optimization level opt (including cross-package O2
/// inlining when opt >= OptLevel::Two).
pub fn lower_package(
    db: &dyn crate::Db,
    root: SourceRoot,
    opt: OptLevel,
) -> &Result<Arc<BcuModule>, MirInternalError> {
    if opt >= OptLevel::Two {
        lower_package_o2_tracked(db, root, opt.as_u8())
    } else {
        lower_package_local_tracked(db, root, opt.as_u8())
    }
}`)}
<p>The database itself is <code>ProjectDatabase</code> in <code>crates/baml_db/src/db.rs</code>. The CLI, the language server and the tests each create one and set its inputs.</p>
${bridge(`<p>This is a build system inside a process: a dependency graph with content-based invalidation and early cutoff. If you know how Turborepo or Bazel skip tasks whose inputs hash the same, you know Salsa. The unit is a function call and the cache is in memory. Demand-driven evaluation is the difference between a materialised view that is refreshed on write and one that is refreshed on first read after a write.</p>`)}
${quiz("firewall")}
${quiz("lazy")}
${quiz("blank-line")}`,
      quizzes: {
        firewall: {
          type: "mc",
          q: "You change one line inside the body of <code>helper()</code> without touching its parameters or return type. Which cached results must be thrown away?",
          options: ["Everything in the project", "Type inference for every function that calls <code>helper</code>", "The parse of that file, and the body and inferred types of <code>helper</code>", "Nothing, bodies are not cached"],
          answer: 2,
          explain: "Callers depend on <code>helper</code>'s signature, which is unchanged, so their cached results are still valid. Salsa notices the signature query returned an equal value and stops there.",
          hints: { 1: "Callers only asked for the signature. Did it change?" },
        },
        lazy: {
          type: "mc",
          q: "The editor calls <code>set_text</code> with the new contents of a file. No other request arrives. How many queries have re-run one second later?",
          options: ["All queries for that file", "Only the parse", "None: setting an input records the change and computes nothing until a result is requested", "All queries in the project"],
          answer: 2,
          explain: "Salsa is demand-driven. The set bumps the revision. Work happens when something asks for a result, such as the editor requesting diagnostics, and then only along the path that request needs.",
        },
        "blank-line": {
          type: "text",
          q: "You insert a blank line at the top of a file that contains ten functions. Every function moved down by one line. Explain which queries re-run and why type inference for those ten functions does not.",
          rubric: "The file text input changed, so the parse re-runs and produces a new tree (positions differ). file_ast and the semantic index re-run. function_body for each function re-runs or is re-checked, but its result is stored without source positions (span-free), so it compares equal to the previous result. Early cutoff: because the values infer_function_body read (bodies and item data, all stored without positions) returned equal values, its stored result is confirmed valid and it does not run. Positions live in a separate source-map query, which does change, but type inference does not read it. A good answer names both ideas: results are compared for equality, and positions were deliberately kept out of the values that inference depends on.",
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
      lede: "The type checker has accepted your function. The next form has to be something a code generator can turn into machine instructions, and a CPU has no <code>if</code>, no <code>while</code> and no nested expressions.",
      html: `
<h2>1. The picture</h2>
<p>A CPU can do two kinds of thing. It can perform one small operation on a few values, such as adding two numbers. And it can jump: continue executing at a different instruction, always or only if some value is true. Everything you write in BAML has to be rebuilt out of those two.</p>
<p>MIR (mid-level IR) is the form where that rebuilding has been done but nothing is specific to one CPU yet. Two changes get you from a syntax tree to MIR.</p>
<h3>Change 1: flatten expressions</h3>
<p>A nested expression becomes a list of statements. Each inner node of the tree becomes one statement that writes its result into a new numbered variable. Switch between the tree and the MIR for the same expression. (The lab is a small model written for this tour; real MIR spells the operations <code>int_add</code> and <code>int_mul</code>, as the examples further down show.)</p>
${widget("lab", { views: "tree,mir", expr: "a + b * c" })}
<h3>Change 2: turn control flow into blocks and jumps</h3>
<p>The statements are grouped into <b>basic blocks</b>. A basic block is a list of statements that always run together, first to last, followed by exactly one instruction that says where to go next. An <code>if</code> becomes four blocks:</p>
${fig(IF_CFG, "let x = if (cond) { 1 } else { 2 }; x   as blocks. Arrows are the only way control moves.")}
<p>Watch the compiler build those four blocks. The Rust on the left is the function that does it.</p>
${widget("frames", { id: "lower-if" })}
<p>A loop is the same idea with one arrow pointing backwards:</p>
${fig(LOOP_CFG, "A while loop as blocks. The edge from the body back to the header is what makes it a loop.")}
${widget("frames", { id: "lower-while" })}
<p>Blocks and arrows together are the <b>control-flow graph (CFG)</b>. Here is a loop that sums 1 to <code>n</code> as a CFG you can run. Step it and watch the locals change and the highlighted block move.</p>
${code("BAML", String.raw`
function sum_to(n: int) -> int {
    let total = 0;
    let i = 1;
    while (i <= n) { total += i; i += 1; }
    total
}`)}
${widget("cfg")}
<p>One more kind of jump. A function call can end in two ways: it returns, or it throws. MIR writes both destinations on the call:</p>
${widget("frames", { id: "call-unwind" })}

<h2>2. The precise version</h2>
<p>A MIR function is a list of local declarations and a list of basic blocks. Execution starts at <code>bb0</code>.</p>
${table([
  ["Piece", "Meaning", "In <code>crates/baml_bcu/src/mir/mod.rs</code>"],
  ["Local", "A numbered variable. <code>_0</code> is the slot for the return value, and parameters start at <code>_1</code>. Locals can be assigned more than once.", "<code>Local(usize)</code>, declared by <code>LocalDecl { name, ty, .. }</code>"],
  ["Place", "Somewhere a value can be read from or written to.", "<code>Local</code> (<code>_1</code>), <code>Field</code> (<code>_1.0</code>), <code>Index</code> (<code>_1[_2]</code>), <code>Capture</code>, <code>Deref</code> (<code>*_1</code>)"],
  ["Operand", "An input to an operation: a read of a place, or a constant.", "<code>Copy(place)</code>, <code>Move(place)</code>, <code>Constant</code>"],
  ["Rvalue", "A computation that produces one value. The name means \"what can stand on the right of <code>=</code>\". 29 kinds.", "<code>Use</code>, <code>BinaryOp</code>, <code>UnaryOp</code>, <code>Aggregate</code>, <code>Array</code>, <code>Map</code>, <code>Len</code>, <code>IsType</code>, <code>Narrow</code>, <code>MakeClosure</code>, <code>Heap</code>, ..."],
  ["Statement", "One step inside a block. A statement never jumps.", "<code>Assign</code>, <code>Drop</code>, <code>FreshCell</code>, <code>Intrinsic</code>, <code>VirtualFieldStore</code>, <code>StoreGlobal</code>, <code>Nop</code>"],
  ["Terminator", "The last thing in a block. It names every block control can go to next.", "<code>Goto</code>, <code>Branch</code>, <code>NarrowBind</code>, <code>Switch</code>, <code>Return</code>, <code>Call</code>, <code>CallValue</code>, <code>VirtualCall</code>, <code>Spawn</code>, <code>Await</code>, <code>Throw</code>, <code>Rethrow</code>, <code>HeapCall</code>, <code>Unreachable</code>"],
  ["Basic block", "Statements plus one terminator. Entered only at the top, left only at the bottom.", "<code>BasicBlock { id, statements, terminator, unwind, landing, inline, .. }</code>"],
  ["Successor", "A block that a terminator can jump to.", "<code>Terminator::successors()</code>"],
  ["Back edge", "An edge to a block that was already on the path, such as a loop's header.", "not stored; found by analysis"],
])}
<h3>How to read one line</h3>
${code("one statement, taken apart", String.raw`
_2 = int_lt copy _3, const 10_i64;
|    |      |        |
|    |      |        +-- operand 2: the constant 10, a 64-bit integer
|    |      +----------- operand 1: read local _3 (copy leaves _3 usable afterwards)
|    +------------------ rvalue: BinaryOp, integer less-than
+----------------------- place being written: local _2`)}
${code("one terminator, taken apart", String.raw`
_8 = call const fn baml.Array.push<copy _11>(copy _9, copy _10) -> [bb1, unwind: bb3];
|         |                        |         |                      |    |
|         |                        |         |                      |    +-- where to go if the callee throws
|         |                        |         |                      +------- target: where to go when it returns
|         |                        |         +-- value arguments
|         |                        +-- type argument, passed as a runtime value
|         +-- callee: a function known at compile time
+-- destination: the result is written here before control reaches bb1`)}
<p>Two design choices are worth noticing:</p>
<ul>
  <li><b>Anything that can leave the function, pause it, or fail is a terminator.</b> A <code>Call</code> has a <code>target</code> block and an optional <code>unwind</code> block. An <code>Await</code> is a terminator because the task may be suspended there. So the question "where can this function pause or fail?" is answered by looking at block ends only. The wasm backend depends on this.</li>
  <li><b>MIR locals are mutable.</b> <code>_1</code> is assigned in two different blocks of the loop below. This is the style of Rust's MIR. Cranelift IR, later, is in SSA form, where each value is assigned exactly once.</li>
</ul>

<h2>3. Real code</h2>
<p>Every MIR listing in this section is copied from a snapshot file in the test corpus, next to the BAML source it was compiled from. The CLI can print the same thing for your own code with the hidden subcommand <code>baml mir</code>.</p>
<p><b>Example 1: <code>if</code> with <code>&amp;&amp;</code> inside.</b> Short-circuit evaluation has no operator in MIR. It is a branch: if <code>a</code> is false, <code>b</code> is never read.</p>
${code("crates/baml_tests/baml_src/ns_fixtures/ns_short_circuit_locals/short_circuit_locals.baml", String.raw`
function mixed_join(a: bool, b: bool, cond: bool) -> bool {
    let x = if (cond) {
        a && b
    } else {
        false
    };
    x
}`)}
${code("crates/baml_tests/snapshots/baml_src/ns_fixtures/ns_short_circuit_locals/mir.snap", String.raw`
fn user.fixtures.short_circuit_locals.mixed_join(a: bool, b: bool, cond: bool) -> bool {
    // Locals:
    let _0: bool // _0 // return
    let _1: bool // a // param
    let _2: bool // b // param
    let _3: bool // cond // param
    let _4: bool // x
    let _5: bool

    bb0: {
        branch copy _3 -> [bb2, bb1];     // if (cond)
    }

    bb1: {
        _4 = const false;                 // else branch: x = false
        goto -> bb6;
    }

    bb2: {
        branch copy _1 -> [bb4, bb3];     // then branch starts: test a
    }

    bb3: {
        _5 = const false;                 // a was false: result is false, b is not read
        goto -> bb5;
    }

    bb4: {
        _5 = copy _2;                     // a was true: result is b
        goto -> bb5;
    }

    bb5: {
        _4 = copy _5;                     // x = (a && b)
        goto -> bb6;
    }

    bb6: {
        _0 = copy _4;                     // return x
        return;
    }
}`)}
<p>The <code>//</code> comments on the right of the blocks were added for this page. The comments in the locals list are the printer's own: the source name and whether the local is a parameter.</p>
<p>The same source pattern, three operands: <code>let ok = a &amp;&amp; b &amp;&amp; c;</code> from <code>chained_and</code> in the same file (condensed to one line per block).</p>
${code("mir.snap, function chained_and (condensed)", String.raw`
    bb0: { branch copy _1 -> [bb2, bb1]; }      // if a ...
    bb1: { _7 = const false; goto -> bb3; }     //   a was false: skip b entirely
    bb2: { _7 = copy _2;     goto -> bb3; }     //   a was true: result so far is b
    bb3: { _6 = copy _7; branch copy _6 -> [bb5, bb4]; }
    bb4: { _5 = const false; goto -> bb6; }
    bb5: { _5 = copy _3;     goto -> bb6; }
    bb6: { _4 = copy _5; _0 = copy _4; return; }`)}
<p>And the code that produced those blocks. Compare the three <code>create_block</code> calls with <code>bb1</code>, <code>bb2</code>, <code>bb3</code> above.</p>
${code("crates/baml_compiler2_mir/src/lower.rs", String.raw`
fn lower_short_circuit(&mut self, _expr_id: AstExprId, lhs: AstExprId, rhs: AstExprId,
                       dest: Place, is_and: bool) -> Lowered<()> {
    let result = Place::Local(self.temp(RuntimeTy::Bool));
    let lhs_op = self.lower_condition_operand(lhs)?;
    let bb_rhs = self.builder.create_block();
    let bb_decided = self.builder.create_block();
    let bb_join = self.builder.create_block();
    if is_and {
        self.builder.branch(lhs_op, bb_rhs, bb_decided);
    } else {
        self.builder.branch(lhs_op, bb_decided, bb_rhs);
    }

    self.builder.set_current_block(bb_rhs);
    let rhs_op = self.lower_condition_operand(rhs)?;
    self.assign_operand(result.clone(), rhs_op);
    if !self.builder.is_current_terminated() {
        self.builder.goto(bb_join);
    }

    self.builder.set_current_block(bb_decided);
    self.assign_constant(result.clone(), Constant::Bool(!is_and));
    self.builder.goto(bb_join);

    self.builder.set_current_block(bb_join);
    self.assign_value(dest, Operand::Copy(result), &RuntimeTy::Bool);
    Ok(())
}`)}
<p><code>||</code> uses the same function with the two branch targets swapped and <code>true</code> as the decided value.</p>
<p><b>Example 2: a <code>while</code> loop.</b></p>
${code("crates/baml_tests/baml_src/ns_fixtures/ns_parser_statements/while_loop.baml", WHILE_SRC)}
${code("crates/baml_tests/snapshots/baml_src/ns_fixtures/ns_parser_statements/mir.snap", WHILE_MIR)}
<p>The test <code>i &lt; 10</code> appears twice, in <code>bb1</code> and in <code>bb3</code>. Lowering produced it once. An optimisation called loop rotation made the copy, and the next page shows why. The back edge is <code>bb3 -> bb2</code>.</p>
<p><b>Example 3: a <code>for</code> loop over an array, with calls and a type test.</b> There is no <code>for</code> in MIR either. The compiler asks the array for an iterator (a direct <code>call</code>), then calls <code>next</code> on it each time round (a <code>virtual_call</code>, because <code>next</code> is an interface method), and tests whether the result is the "done" marker.</p>
${code("short_circuit_locals.baml", String.raw`
function conditional_short_circuit_in_loop(items: int[], a: bool, b: bool) -> int {
    let x = false;
    let hits = 0;
    for (let i in items) {
        if (i > 0) {
            x = a && b
        }
        if (x) {
            hits = hits + 1
        }
    }
    hits
}`)}
${code("mir.snap (first four blocks and the last; bb4 to bb11 omitted)", String.raw`
    bb0: {
        _4 = const false;
        _5 = const 0_i64;
        _17 = load_type(int);
        _6 = call const fn baml.<(#0[] as baml.iter.Iterable)>.iter<copy _17>(copy _1) -> [bb1];
    }

    bb1: {
        _7 = virtual_call next as baml.iter.Iterator<Error = never, Item = int>(copy _6) -> [bb2];
    }

    bb2: {
        _8 = is_type(copy _7, baml.iter.Done);
        branch copy _8 -> [bb12, bb3];
    }

    bb3: {
        _9 = narrow copy _7; // int | baml.iter.Done -> int
        _10 = copy _9;
        _12 = copy _10;
        _11 = int_gt copy _12, const 0_i64;
        branch copy _11 -> [bb4, bb8];
    }
    ...
    bb12: {
        _0 = copy _5;
        return;
    }`)}
<p>Each call ends its block. <code>-> [bb1]</code> has a target and no unwind block, because nothing in this function catches errors: if <code>iter</code> throws, the error leaves the function.</p>
<p><b>Example 4: a call inside a <code>catch</code>.</b> The header of each block now carries <code>[unwind bb4]</code>, and the handler block is marked with what it receives.</p>
${code("crates/baml_tests/baml_src/ns_fixtures/ns_catch_throw/catch_throw.baml", String.raw`
function MayFail(x: int) -> string {
    match (x) {
        0 => throw "string error",
        _ => "ok"
    }
}

function SingleCatchWildcard(x: int) -> string {
    MayFail(x) catch (e) {
        _ => "caught"
    }
}`)}
${code("crates/baml_tests/snapshots/baml_src/ns_fixtures/ns_catch_throw/mir.snap", String.raw`
fn user.fixtures.catch_throw.SingleCatchWildcard(x: int) -> string {
    // Locals:
    let _0: string // _0 // return
    let _1: int // x // param
    let _2: "string error" | baml.errors.Panic // e
    let _3: baml.errors.Context
    let _4: bool

    bb0 [unwind bb4]: {
        goto -> bb1;
    }

    bb1 [unwind bb4] [inlined user.fixtures.catch_throw.MayFail]: {
        switch copy _1 [0: bb3, otherwise: bb2];
    }

    bb2 [unwind bb4] [inlined user.fixtures.catch_throw.MayFail]: {
        _0 = const "ok";
        goto -> bb6;
    }

    bb3 [unwind bb4] [inlined user.fixtures.catch_throw.MayFail]: {
        throw const "string error";
    }

    bb4 [landing _2, _3] [handling bb4]: {
        _4 = is_type_tag(copy _2, PANIC);
        branch copy _4 -> [bb7, bb5];
    }

    bb5 [handling bb4]: {
        _0 = const "caught";
        goto -> bb6;
    }

    bb6: {
        return;
    }

    bb7 [handling bb4]: {
        rethrow copy _2 with copy _3;
    }
}`)}
<p>Things to find in this listing:</p>
<ul>
  <li>The <code>match</code> became a <code>switch</code> terminator: jump to <code>bb3</code> if <code>_1</code> is 0, otherwise to <code>bb2</code>.</li>
  <li>There is no <code>call</code> to <code>MayFail</code>. The optimiser copied its body into this function. The tag <code>[inlined ...MayFail]</code> on <code>bb1</code> to <code>bb3</code> records where those blocks came from. The next page covers this.</li>
  <li><code>throw</code> in <code>bb3</code> is a terminator with no successor listed. Control goes to the block's unwind handler, <code>bb4</code>.</li>
  <li><code>bb4</code> is the handler. <code>[landing _2, _3]</code> means it starts with the error in <code>_2</code> and the error's context in <code>_3</code>. It tests whether the error is a <code>baml.errors.Panic</code>. This <code>catch</code> does not handle panics, so <code>bb7</code> throws the error again together with its original context.</li>
  <li>The type of <code>_2</code> is <code>"string error" | baml.errors.Panic</code>: the type checker worked out exactly which values can be thrown here.</li>
</ul>
<p>A call that was not inlined, inside a handler, looks like this. It is one block from the same test corpus:</p>
${code("crates/baml_tests/snapshots/baml_src/ns_fixtures/ns_llm_quoted_prompt/mir.snap (one block, abridged)", String.raw`
    bb0 [unwind bb3]: {
        _4 = []: string[];
        ...
        _9 = copy _4;
        _10 = copy _6;
        _11 = load_type(string);
        _8 = call const fn baml.Array.push<copy _11>(copy _9, copy _10) -> [bb1, unwind: bb3];
    }`)}
<p><b>Example 5: objects and fields.</b> Creating a class instance is an <code>Aggregate</code> rvalue: the class name and the field values in declaration order. A field is addressed by its position, so <code>_5.3</code> is the fourth field of the object in <code>_5</code>. Names are not needed any more because the type stage fixed the layout. The comments on the right were added for this page.</p>
${code("ns_llm_quoted_prompt/mir.snap (single lines)", String.raw`
        _15 = ai.Journal { copy _18 };                     // allocate an ai.Journal with one field
        _13 = ai.ModelTurnInput { copy _14, copy _15, copy _16, copy _17 };
        ...
        _9 = copy _5.5;                                    // read field 5 of the object in _5
        _14 = copy _5.3;
        _0 = copy _8.0;                                    // read slot 0 of the value in _8
        ...
        drop(_17);                                         // statement: this value is not needed any more`)}
<p><b>Example 6: <code>await</code> and <code>spawn</code>.</b> No snapshot in the corpus contains an <code>await</code>, so this example shows the definition and the code that prints it instead of printed output. Both are terminators. <code>Await</code> has the same two exits as a call.</p>
${code("crates/baml_bcu/src/mir/mod.rs", String.raw`
    /// Launch a baml.spawn.Plan<T, E> as a new task.
    Spawn {
        plan: Operand,
        future: Place,
        resume: BlockId,
    },

    /// Await a future — suspend until result is ready.
    Await {
        future: Place,
        destination: Place,
        target: BlockId,
        unwind: Option<BlockId>,
    },`)}
${code("crates/baml_compiler2_mir/src/pretty.rs", String.raw`
        Terminator::Spawn { plan, future, resume } => {
            write!(f, "{future} = spawn ")?;
            write_operand(f, lookup, plan)?;
            write!(f, " -> {resume};")
        }
        Terminator::Await { future, destination, target, unwind } => {
            write!(f, "{destination} = await {future} -> [{target}")?;
            if let Some(u) = unwind {
                write!(f, ", unwind: {u}")?;
            }
            write!(f, "];")
        }`)}
<p>So <code>let r = await fut;</code> prints as a line of the form <code>_5 = await _4 -> [bb2];</code>. The block ends there. If the future is not ready, the task is suspended at that point, and when it resumes it continues at <code>bb2</code> with the result in <code>_5</code>.</p>
<p><b>Example 7: all the ways a block can end.</b> The full list of terminators, abridged to their fields.</p>
${code("crates/baml_bcu/src/mir/mod.rs (abridged)", String.raw`
/// How a basic block transfers control.
pub enum Terminator {
    /// Unconditional jump to another block.
    Goto { target: BlockId },
    /// Conditional branch based on a boolean.
    Branch { condition: Operand, then_block: BlockId, else_block: BlockId },
    /// Test one value and bind that same value to destination on success.
    NarrowBind { source: Operand, test: TypeTest, destination: Local, then_block: BlockId, else_block: BlockId },
    /// Multi-way branch on an integer discriminant or a value's type tag.
    Switch { discriminant: Operand, arms: Vec<(SwitchKey, BlockId)>, otherwise: BlockId, .. },
    /// Return from function (return value is in _0).
    Return,
    /// Direct call to a known function.
    Call { callee: Operand, args: Vec<Operand>, destination: Place, target: BlockId, unwind: Option<BlockId>, .. },
    /// Indirect call to a function value.
    CallValue { callee: Operand, args: Vec<Operand>, destination: Place, target: BlockId, unwind: Option<BlockId>, .. },
    /// Open-world virtual interface-method dispatch.
    VirtualCall { iface: TyTemplateInterface, method: String, args: Vec<Operand>, destination: Place, target: BlockId, unwind: Option<BlockId>, .. },
    /// Unreachable code.
    Unreachable,
    Spawn { plan: Operand, future: Place, resume: BlockId },
    Await { future: Place, destination: Place, target: BlockId, unwind: Option<BlockId> },
    /// Throw an error value, unwinding to the nearest catch handler.
    Throw { value: Operand },
    /// Re-throw a caught error value with the context it was caught with.
    Rethrow { value: Operand, context: Operand },
    /// Direct heap/runtime operation that may throw or suspend.
    HeapCall { op: CallHeapOp, args: Vec<Operand>, destination: Place, target: BlockId, unwind: Option<BlockId>, .. },
}`)}
${bridge(`<p>A CFG is a state machine: blocks are states, terminators are transitions. If you have drawn a workflow as boxes and arrows for a saga or a job orchestrator, you have drawn a CFG. A <code>Call</code> with <code>target</code> and <code>unwind</code> is a step with a success transition and a failure transition. An <code>Await</code> is a step where the workflow engine may park the instance and pick it up later.</p>`)}
${quiz("read-line")}
${quiz("terminator")}
${quiz("backedge")}
${quiz("lower-order")}
${quiz("explain-bb")}`,
      quizzes: {
        "read-line": {
          type: "mc",
          q: "What does the MIR line <code>_8 = call const fn user.f(copy _1) -> [bb2, unwind: bb5];</code> say about <code>bb5</code>?",
          options: ["<code>bb5</code> runs after <code>bb2</code>", "Control continues at <code>bb5</code> if <code>f</code> throws; in that case <code>_8</code> is not written", "<code>bb5</code> is where <code>f</code> is defined", "<code>bb5</code> is executed in parallel with the call"],
          answer: 1,
          explain: "The first block in the brackets is the target for a normal return. The block after <code>unwind:</code> is the handler for the case where the callee throws.",
        },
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
        "lower-order": {
          type: "order",
          q: "Put the steps of <code>lower_if</code> in the order the compiler performs them.",
          items: ["Create three empty blocks: then, else, join", "End the current block with a branch on the condition", "Make the then block current and lower the then-expression into it", "End the then block with a goto to the join block", "Lower the else-expression into the else block and end it with a goto to the join block", "Make the join block current and return"],
          explain: "Blocks are created first so the branch has something to point at. Each arm is filled and closed before the next one is started, and lowering continues in the join block.",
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
      lede: "Lowering translates each piece of source separately, so its output is correct and wasteful. The optimiser is a set of small rewrites, run repeatedly until nothing changes.",
      html: `
<h2>1. The picture</h2>
<p>You write <code>let debug = false;</code> at the top of a function and <code>if (debug) { ... }</code> further down. You can see that the <code>if</code> never runs. The lowering code cannot: it translated the <code>let</code> and the <code>if</code> one at a time, and produced a real branch on a variable that always holds <code>false</code>.</p>
<p>An <b>optimisation pass</b> is a function that takes a MIR body and returns an equivalent one that does less work. Each pass knows one trick. Try two of them in the lab: turn on the checkbox and enter <code>a * 1 + 2 * 3</code>. <b>Constant folding</b> computes <code>2 * 3</code> at compile time, and an algebraic identity removes <code>* 1</code>.</p>
${widget("lab", { views: "mir,tree", expr: "a * 1 + 2 * 3" })}
<p>One pass often creates work for another. Folding a constant can make a branch always go one way, which makes a block unreachable, which leaves a variable that nobody reads. So the passes run in a loop:</p>
${widget("frames", { id: "fixpoint" })}
<p>Most passes look inside one function. <b>Inlining</b> removes the boundary between two functions so the others can see across it:</p>
${widget("frames", { id: "inline" })}
<p>And one pass that changes the shape of loops. This is why the <code>while</code> loop on the previous page had its test twice:</p>
${widget("frames", { id: "rotate" })}

<h2>2. The precise version</h2>
<ul>
  <li>A <b>pass</b> is one rewrite applied to a whole function body.</li>
  <li>A <b>fixed point</b> is a state that the process maps to itself. Here: a body that no cleanup pass changes.</li>
  <li><b>Dead</b> code is code whose removal cannot change what the program does: a block no edge reaches, a write nobody reads.</li>
  <li>The <b>callee</b> is the function being called. The <b>caller</b> is the function containing the call.</li>
  <li>A <b>virtual call</b> is a call through an interface, where the function to run is looked up from the receiver's class at run time. <b>Devirtualisation</b> replaces it with a direct call when the compiler can prove the class.</li>
  <li>A value is <b>loop-invariant</b> if it is the same on every trip around a loop.</li>
</ul>
${table([
  ["Pass", "What it does", "Example", "Level"],
  ["Dead block elimination", "Removes blocks no edge reaches.", "the body of <code>if (false)</code>", "all"],
  ["Passthrough merging", "Removes empty blocks that only <code>goto</code> somewhere else.", "<code>bb3: { goto -> bb4; }</code>", "all"],
  ["Copy propagation", "Replaces a read of a copy with a read of the original.", "<code>_5 = copy _3; use(_5)</code> becomes <code>use(_3)</code>", "all"],
  ["Dead store / dead local elimination", "Removes writes nobody reads, then locals nobody mentions.", "<code>_4 = const false;</code> with no reader", "all"],
  ["Constant folding", "Evaluates operations on constants and simplifies branches on constants.", "<code>int_mul const 2, const 3</code> becomes <code>const 6</code>", "O2"],
  ["Scalar replacement", "Dissolves an object that never leaves the function into one local per field. Next page.", "<code>Point { .. }</code> used only for <code>.x</code> and <code>.y</code>", "O2"],
  ["Inlining", "Copies a small callee's body into the caller. Limits: callee up to 24 statements and terminators (96 for a higher-order callee that is passed a closure), depth 4, caller growth 400.", "a one-line getter", "O2"],
  ["Devirtualisation", "Proves which class a receiver is, so an interface call becomes a direct call.", "<code>shape.area()</code> where <code>shape</code> was built two lines up", "O1+"],
  ["Common subexpression elimination", "Reuses a value that was already computed.", "the same <code>int_mul copy _1, copy _2</code> written twice", "O2"],
  ["Loop-invariant hoisting", "Moves a computation in a loop's test to before the loop. Heap reads are moved only from objects proven thread-local.", "a length read in the test of a <code>while</code>", "O2"],
  ["Loop rotation", "Copies the loop test to the bottom, saving one jump per iteration.", "every <code>while</code>", "O2"],
])}
<p>The CLI compiles at O2: the constant <code>CLI_OPT_LEVEL</code> in <code>crates/baml_cli/src/project_session.rs</code> is <code>OptLevel::Two</code>, and <code>run</code>, <code>test</code> and <code>pack</code> all use it. The repository's <code>MIR_OPTIMIZER_LEDGER.md</code> reports a geometric-mean speed-up of 1.48x across 78 workloads from these passes, and 17x on a workload that creates many small nested objects.</p>
<h3>They run twice</h3>
<p>The passes exist in two places. They run per package during MIR lowering (<code>crates/baml_compiler2_mir/src/optimize</code>). Then the MIR linker has its own copies that work on the merged program (<code>crates/baml_mir_linker/src/optimize</code>). The per-package inliner is only allowed to copy bodies from the same package or from the standard library. The linker's inliner sees everything, so a function from one of your dependencies can be inlined into your code there. That is the BAML equivalent of link-time optimisation.</p>
${note("warn", "Optimisations have to respect what you can observe", `<p>BAML records trace spans for function calls. An inlined call would lose its span, so the inliner never copies LLM functions or functions with a trace hook, and it never inlines into one either. Stack traces keep the inlined frames through the <code>[inlined ...]</code> tag on each copied block. With hot reload on, user functions are not inlined at all, because a function that was copied into its callers can no longer be swapped.</p>`)}

<h2>3. Real code</h2>
<p><b>Example 1: the loop.</b> This is the whole driver for one function body. The tuple it compares is (blocks, locals, statements).</p>
${code("crates/baml_compiler2_mir/src/optimize.rs", String.raw`
fn optimize_body(
    body: &mut MirFunctionBody,
    arity: usize,
    opt: crate::OptLevel,
    mut interner: Option<&mut ModuleInterner<'_>>,
) {
    loop {
        let size = |body: &MirFunctionBody| {
            (
                body.blocks.len(),
                body.locals.len(),
                body.blocks
                    .iter()
                    .map(|b| b.statements.len())
                    .sum::<usize>(),
            )
        };
        let before = size(body);
        eliminate_dead_blocks(body);
        merge_passthrough_blocks(body);
        if opt >= crate::OptLevel::Two {
            values::fold_constants(body, arity);
            eliminate_dead_blocks(body);
            if let Some(interner) = interner.as_deref_mut() {
                scalar_replace::run(interner, body, arity);
            }
        }
        effects::remove_trivial_drops(body);
        values::eliminate_dead_stores(body, arity, opt);
        propagate_copies(body, arity);
        eliminate_dead_locals(body, arity);
        merge_passthrough_blocks(body);
        if before == size(body) {
            break;
        }
    }
    if opt >= crate::OptLevel::Two {
        redundancy::optimize(body, arity, interner.as_deref());
    }
    if opt >= crate::OptLevel::One {
        values::materialize_operand_prefixes(body);
    }
    reorder_blocks_rpo(body);
}`)}
<p>After the loop, three things run once. <code>redundancy::optimize</code> does common subexpression elimination, then loop hoisting, then loop rotation. <code>reorder_blocks_rpo</code> renumbers the blocks so that <code>bb0, bb1, bb2, ...</code> follows the usual direction of execution. That is why block numbers in snapshots do not match the order in which lowering created them.</p>
<p><b>Example 2: the inlining limits.</b></p>
${code("crates/baml_compiler2_mir/src/optimize/inline.rs", String.raw`
/// The largest callee copied into a caller, in statements plus terminators.
pub(crate) const MAX_CALLEE_SIZE: usize = 24;

/// The largest higher-order callee (one that calls a function value) copied
/// into a caller when the call site passes an inlineable closure.
pub(crate) const MAX_HIGHER_ORDER_CALLEE_SIZE: usize = 96;

/// How many calls deep a copy may sit: a callee's callee's callee, and so on.
pub(crate) const MAX_DEPTH: usize = 4;

/// The most one body may grow by, in statements plus terminators, across all
/// the calls inlined into it.
pub(crate) const MAX_GROWTH: usize = 400;`)}
<p><b>Example 3: inlining plus folding removes a closure completely.</b> The function creates a closure that captures a variable, then calls it once. A <b>closure</b> is a function value together with the variables it uses from its surroundings.</p>
${code("crates/baml_tests/baml_src/ns_fixtures/ns_lambda_basic (source)", String.raw`
function test_capture() -> int {
    let offset = 10
    let add_offset = (x: int) -> int { x + offset }
    add_offset(32)
}`)}
${code("crates/baml_tests/snapshots/baml_src/ns_fixtures/ns_lambda_basic/mir.snap", String.raw`
fn user.fixtures.lambda_basic.test_capture() -> int {
    // Locals:
    let _0: int // _0 // return

    bb0: {
        goto -> bb1;
    }

    bb1 [inlined .<lambda(test_capture, 0)>]: {
        _0 = const 42_i64;
        return;
    }
}`)}
<p>The closure object, the captured variable, the call and the addition are gone. The inliner copied the lambda's body into the function. Then the cleanup loop saw <code>32 + 10</code> with both operands constant. The function returns 42.</p>
<p><b>Example 4: inlining three levels of the standard library.</b> Your function calls <code>baml.json.stringify</code>, which calls two private helpers. The tags show the chain of calls each block came from.</p>
${code("crates/baml_tests/baml_src/ns_fixtures/ns_json_to_from_string_concrete (source)", String.raw`
function serialize_user(u: User) -> string throws baml.json.SerializationError {
  baml.json.stringify(u)
}`)}
${code("crates/baml_tests/snapshots/baml_src/ns_fixtures/ns_json_to_from_string_concrete/mir.snap (abridged)", String.raw`
    bb0: {
        _2 = widen copy _1; // user.fixtures.json_to_from_string_concrete.User -> unknown
        goto -> bb1;
    }

    bb1 [inlined baml.json.stringify]: {
        _3 = const baml.json.Naming.Declared;       // a default argument, now a constant
        goto -> bb2;
    }
    ...
    bb3 [inlined baml.json.stringify > baml.json._aliased]: {
        _6 = discriminant(_3);
        switch copy _6 [Naming.Aliased: bb6, Naming.Declared: bb5, otherwise: bb4] (exhaustive);
    }
    ...
    bb7 [inlined baml.json.stringify > baml.json._stringify]: {
        _0 = do_not_use_heap_call json_stringify(copy _2, copy _5, copy _4, const false) -> [bb8];
    }`)}
<p>The only real call left is the last line, which goes into the runtime.</p>
<p><b>Example 5: who may be inlined.</b> Two guards from the inliner. The first protects tracing. The second is the hot-reload rule and the package rule in one function.</p>
${code("crates/baml_compiler2_mir/src/optimize/inline.rs", String.raw`
/// Whether the call path does something for function beyond running it:
/// its declared hook, a trace passed through it, or a model call's usage.
/// Such a function keeps its own frame and its own calls.
pub(crate) fn traced<'db>(db: &'db dyn crate::Db, function: FunctionLoc<'db>) -> bool {
    function_trace_hook(db, function).is_some()
        || function_data(db, function).metadata.trace_passthrough
        || baml_compiler2_hir::item_data::function_llm_meta(db, function).is_some()
        || crate::lower::is_model_invoke(db, function)
}`)}
${code("crates/baml_compiler2_mir/src/escape.rs", String.raw`
pub(crate) fn can_summarize(
    db: &dyn crate::Db,
    caller: SourceRoot,
    callee: FunctionLoc<'_>,
) -> bool {
    let root = callee.file(db).source_root(db);
    // A hot swap can replace any user function with another body (one that
    // leaks its arguments, say), so with swapping on only the stdlib, which
    // cannot be swapped, is safe to look through.
    if baml_env::hotswap_enabled() {
        return root.kind(db) == SourceRootKind::Stdlib;
    }
    root == caller || root.kind(db) == SourceRootKind::Stdlib
}`)}
<p><b>Example 6: loop rotation, as the source file draws it.</b></p>
${code("crates/baml_compiler2_mir/src/optimize/loops.rs (module comment)", String.raw`
//! Lowering gives while and C-style for a header that tests the condition
//! and a latch that jumps back to it, so every iteration pays for the jump as
//! well as the test:
//!
//! header: test; branch -> [body, exit]        header: test; branch -> [body, exit]
//! body:   ...                                 body:   ...
//! latch:  step; goto -> header          =>    latch:  step; goto -> bottom
//!                                             bottom: test; branch -> [body, exit]
//!
//! The header's test is copied into one new block that every in-loop
//! predecessor of the header enters instead. The copy falls out of the latch
//! and branches straight back to the body, so the back edge costs one
//! conditional jump where it cost a conditional jump and a jump.`)}
<p><b>Example 7: the second run, in the linker.</b> The linker's entry point describes what each level does to the merged program.</p>
${code("crates/baml_mir_linker/src/optimize/mod.rs", String.raw`
/// - OptLevel::Zero: no-op.
/// - OptLevel::One: parallel open-world devirtualization + per-function O1
///   cleanup fixpoint + operand-prefix materialization + RPO reordering.
/// - OptLevel::Two: parallel open-world devirtualization + cross-package
///   parallel inlining + second devirtualization pass + per-function O2
///   fixpoint (constant folding, scalar replacement, effects/dead stores,
///   copy propagation, cell release, dead locals) + redundancy/loop passes
///   (CSE, negated branches, return threading, loop invariant hoisting,
///   loop rotation) + type-change settling + operand-prefix materialization
///   + RPO reordering.
pub fn optimize(program: &mut LinkedMirProgram, opt: OptLevel) {
    optimize_with_options(program, opt, false);
}

/// When hotswap is true, non-stdlib (PackageKind::Ordinary) callees are
/// never inlined into callers so hot-swap redirects installed on user functions
/// remain observable on every call.
pub fn optimize_with_options(program: &mut LinkedMirProgram, opt: OptLevel, hotswap: bool) {`)}
${bridge(`<p>This is what Terser and esbuild do when they minify: constant folding, dead-code removal, inlining. The difference is that a typed IR with explicit control flow lets the compiler prove much more. Running passes to a fixed point is a reconciliation loop: apply, observe, repeat until the observed state stops changing.</p>`)}
${quiz("fixpoint")}
${quiz("size-tuple")}
${quiz("rotate")}
${quiz("inline-hot")}`,
      quizzes: {
        fixpoint: {
          type: "mc",
          q: "Why are the cleanup passes run in a loop until nothing changes, instead of once each?",
          options: ["To use more CPU cores", "Because one pass's output can create new opportunities for another pass", "Because passes are unreliable and may miss things at random", "Because MIR is mutable"],
          answer: 1,
          explain: "Folding exposes dead branches, dead branches expose dead locals, and so on. Running to a fixed point picks up the whole cascade.",
        },
        "size-tuple": {
          type: "mc",
          q: "How does <code>optimize_body</code> decide that the cleanup loop is finished?",
          options: ["After a fixed number of rounds", "Each pass returns a flag saying whether it changed something", "It counts blocks, locals and statements before a round and stops when the three counts are the same after it", "When the function has only one block left"],
          answer: 2,
          explain: "The loop compares one tuple, (blocks, locals, statements), before and after each round. The cleanup passes work by removing or replacing blocks, locals and statements, so the compiler takes an unchanged size as the sign that a round did nothing.",
        },
        rotate: {
          type: "mc",
          q: "After loop rotation the loop's test exists twice in the MIR. Why is the larger code faster?",
          options: ["The CPU runs the two tests in parallel", "Each iteration now ends in one conditional jump, where before it executed an unconditional jump to the header and then a conditional jump", "The second test is never executed", "Rotation lets the loop skip every other iteration"],
          answer: 1,
          explain: "The original test runs once, on entry. Every later trip uses the copy at the bottom, which branches directly back to the body. One jump per iteration is saved, at the cost of a few duplicated statements.",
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
      lede: "The cheapest allocation is the one that never happens. To remove one, the compiler has to prove that nobody else can ever see the object.",
      html: `
<h2>1. The picture</h2>
<p>A function receives two numbers, wraps them in a <code>Point</code> to keep the code readable, reads the two fields back a few times, and returns one number. The <code>Point</code> never leaves the function. Still, as written, the program asks the heap for memory, writes a header and two fields, and later the garbage collector has to notice the object is dead.</p>
<p>If the compiler can prove that no code outside the function ever gets a reference to that object, it can replace the object with two ordinary local variables:</p>
${widget("frames", { id: "scalar" })}
<p>The proof is a check on every place the object is mentioned. Try it: for each use, decide whether a reference to the object could get out.</p>
${widget("classify", { id: "scalar" })}
<p>BAML asks a second, different question about objects: can another <em>thread</em> reach this object? Tasks run in parallel on several OS threads and can share objects, so by default every field access is synchronised. For an object that provably stays on one thread, it does not need to be.</p>
${widget("frames", { id: "points-to" })}

<h2>2. The precise version</h2>
<p>A value <b>escapes</b> a region of code if something outside that region can get a reference to it. <b>Escape analysis</b> is the proof that a value does not escape. What you do with the proof depends on the region:</p>
${table([
  ["If a value does not escape…", "…the compiler may", "Who does this"],
  ["the function", "put it on the stack, or dissolve it into locals", "Go (stack allocation), the JVM and BAML (scalar replacement)"],
  ["the thread", "skip locks and atomic operations when touching it", "BAML's <code>escape.rs</code>, the JVM (lock elision)"],
])}
<p>BAML uses both rows, as two separate mechanisms.</p>
<h3>Scalar replacement</h3>
<ul>
  <li>A <b>scalar</b> is a single value such as an integer or one reference, as opposed to an object with several fields.</li>
  <li>An <b>aggregate</b> is the MIR rvalue that builds an object from its field values: <code>user.Point { copy _1, copy _2 }</code>.</li>
  <li>An <b>alias</b> is a second local that refers to the same object, made by a copy: <code>_4 = copy _3</code>.</li>
</ul>
<p>The pass (<code>optimize/scalar_replace.rs</code>) looks at a local that is only ever assigned class aggregates, together with its aliases. It replaces the object if <em>every</em> mention of those locals is one of these four:</p>
${table([
  ["Allowed mention", "MIR", "Why it is harmless"],
  ["Definition by a class aggregate", "<code>_3 = user.Point { copy _1, copy _2 };</code>", "this is the creation itself"],
  ["The copy that defines an alias", "<code>_4 = copy _3;</code>", "the reference stays in a local the pass also tracks"],
  ["A field read or write", "<code>_5 = copy _3.0;</code> &nbsp; <code>_3.1 = copy _6;</code>", "only a field's value moves, not the reference"],
  ["A discarding drop", "<code>drop(_3);</code>", "nothing receives the reference"],
])}
<p>Any other mention means the reference goes somewhere the pass does not follow: an argument to a call, a field of another object, the return slot, a type test, a string join, a closure, the unwinder. Then the object is left alone. Classes with a cleanup method (a finalizer, code that must run when the object dies) are also left alone.</p>
<p>There is no separate "allocate on the stack" pass. The object stops existing.</p>
<h3>Thread-escape analysis</h3>
<ul>
  <li><b>Points-to analysis</b> computes, for each variable, which objects it may refer to.</li>
  <li>An object is <b>thread-local</b> if it was allocated by this call and no reference to it can have reached another thread.</li>
  <li>An <b>atomic operation</b> is a read or write that the CPU guarantees other threads see either entirely or not at all. It costs more than a plain one.</li>
</ul>
<p><code>escape.rs</code> merges locals into nodes whenever one is copied to another, and marks a node shared when its value reaches a call the analysis cannot see through, a <code>spawn</code>, a system operation, a closure, the runtime, or an object that is itself shared. Returning an object does not count as a leak: the call is over by then, and the caller treats every call result as shared anyway.</p>
<p>The result is used in two places. The backend picks the unsynchronised accessor for an object that is thread-local. And the loop optimiser asks for the proof before moving a field read out of a loop: if another task could write the field while the loop runs, reading it once up front would miss the write.</p>

<h2>3. Real code</h2>
<p><b>Example 1: the rule, as the pass states it.</b></p>
${code("crates/baml_compiler2_mir/src/optimize/scalar_replace.rs (module comment)", String.raw`
//! An instance the function builds, reads and writes field by field, and
//! hands to nothing else, is a bag of slots only this frame can see. Each
//! slot becomes a local and the allocation disappears: a field read is a
//! local read, a field write a local write.
//!
//! The unit is a *group*: a root local whose every definition builds an
//! instance of one class, plus the locals that only ever alias it. ...
//! A group is replaced when every mention of its members is one of:
//!
//! - a definition of the root by a class aggregate,
//! - the copy that defines an alias,
//! - a field projection member.f, read or written, alone or as the base of
//!   a longer place (member.f.g, member.f[i]),
//! - a discarding drop(member).
//!
//! Any other mention hands the reference to something this pass does not
//! model (a call, another object, the return slot, a type test, a string
//! join, a closure cell, the unwinder), and the group is left alone.`)}
<p>The next three listings are written by hand in the MIR printer's syntax to show the rule applied. They are not compiler output.</p>
<p><b>Example 2: an object that dissolves.</b></p>
${code("BAML", String.raw`
function norm2(a: int, b: int) -> int {
    let p = Point { x: a, y: b };
    p.x * p.x + p.y * p.y
}`)}
${code("MIR before and after scalar replacement (hand-written)", String.raw`
// before                                      // after
_3 = user.Point { copy _1, copy _2 };          _10 = copy _1;        // slot 0 (x)
_4 = copy _3.0;                                _11 = copy _2;        // slot 1 (y)
_5 = copy _3.0;                                _4 = copy _10;
_6 = int_mul copy _4, copy _5;                 _5 = copy _10;
_7 = copy _3.1;                                _6 = int_mul copy _4, copy _5;
_8 = copy _3.1;                                _7 = copy _11;
_9 = int_mul copy _7, copy _8;                 _8 = copy _11;
_0 = int_add copy _6, copy _9;                 _9 = int_mul copy _7, copy _8;
                                               _0 = int_add copy _6, copy _9;`)}
<p>Copy propagation then removes the field locals, and the function is two multiplies and an add.</p>
<p><b>Example 3: one extra line, and the object stays.</b> The reference is passed to a call. The pass does not look inside <code>log_point</code>, so it must assume the callee keeps the reference.</p>
${code("BAML and MIR (hand-written)", String.raw`
function norm2_logged(a: int, b: int) -> int {
    let p = Point { x: a, y: b };
    log_point(p);                       // p escapes here
    p.x * p.x + p.y * p.y
}

_3 = user.Point { copy _1, copy _2 };
_4 = call const fn user.log_point(copy _3) -> [bb1];    // a mention that is not on the list
...
_5 = copy _3.0;                                          // still a real field read from the heap`)}
<p>If <code>log_point</code> is small, the inliner may copy its body into this function first. Then the call is gone, the mentions inside it are field reads, and the object can dissolve after all. This is the main reason inlining matters so much.</p>
<p><b>Example 4: nested objects dissolve from the outside in.</b></p>
${code("BAML and MIR (hand-written)", String.raw`
let seg = Segment { from: Point { x: 0, y: 0 }, to: Point { x: a, y: b } };
seg.to.x

_3 = user.Point { const 0_i64, const 0_i64 };
_4 = user.Point { copy _1, copy _2 };
_5 = user.Segment { copy _3, copy _4 };     // _3 and _4 are stored into another object: they escape...
_0 = copy _5.1.0;                           // ...but _5 itself is only read through fields`)}
<p>In the first round only <code>_5</code> qualifies. Replacing it turns "store <code>_4</code> into a field of <code>_5</code>" into "copy <code>_4</code> into a local", which is an allowed mention. In the second round the two points qualify. The pass's own comment says this:</p>
${code("crates/baml_compiler2_mir/src/optimize/scalar_replace.rs", String.raw`
/// Replace every non-escaping instance in body with one local per field.
pub(super) fn run(interner: &mut ModuleInterner<'_>, body: &mut MirFunctionBody, arity: usize) {
    // Replacing an outer instance turns the store of an inner one into a copy
    // between locals, which makes the inner one a candidate. Each round
    // removes at least one aggregate, so this ends.
    while replace_once(interner, body, arity) {}
}`)}
<p><b>Example 5: the thread-locality analysis, as it describes itself.</b></p>
${code("crates/baml_compiler2_mir/src/escape.rs (module comment)", String.raw`
//! Which heap objects another thread may reach.
//!
//! BEP-034 spawn lets several VMs share one heap, so every container access
//! takes a lock and every field access is atomic. An object only this thread
//! can reach needs neither. This analysis finds those objects, per function
//! body, so each backend can pick the unsynchronized accessor at an access
//! site whose object is *thread-local*.
//!
//! An object is thread-local when it was allocated by this invocation and no
//! reference to it can have left the invocation's thread: it never reached a
//! call the analysis cannot see through, a spawn, a sys-op, a cell, a closure,
//! the runtime, or a heap object that is itself not thread-local. Returning it
//! is not a leak: the invocation is over by then, and the caller sees an
//! unknown call result, which is never thread-local.
//!
//! The model is unification-based points-to (Steensgaard): one abstract node
//! per local, merged by every copy, with one contents node standing for
//! every field and element of the objects a node holds. Field- and
//! flow-insensitive, so linear in the size of the body. ...
//! Everything the analysis cannot name is shared, so a missed case
//! costs a lock, never a race.`)}
<p><b>Example 6: the loop optimiser asking for the proof.</b> The closure passed to <code>hoist_invariants</code> is the question "is the object at this place thread-local?". The escape facts are computed the first time it is asked.</p>
${code("crates/baml_compiler2_mir/src/optimize/redundancy.rs", String.raw`
    let mut facts: Option<crate::escape::EscapeFacts> = None;
    super::loops::hoist_invariants(body, arity, &mut |body, place| {
        let Some(lookup) = lookup else {
            return false;
        };
        facts
            .get_or_insert_with(|| {
                crate::escape::analyze_local(lookup, body, arity, crate::OptLevel::Two)
            })
            .object_is_thread_local(place)
    });
    super::loops::rotate_loops(body, arity);`)}
${code("crates/baml_compiler2_mir/src/optimize/loops.rs (comment on hoist_invariants)", String.raw`
/// A heap read is hoisted only from an object thread_local vouches for.
/// Another task may write a shared object while this one loops, and a loop
/// that waits for such a write would never see it through a hoisted read.`)}
${note("key", "Why a garbage-collected language cares", `<p>Allocation in BAML is cheap (a pointer bump, as the runtime module shows), but every object still costs a header, a later trace by the collector, and memory traffic. Code that builds small temporary objects in a loop benefits the most. That is the 17x case in the ledger.</p>`)}
${bridge(`<p>Scalar replacement is what you do by hand when you replace a small config object with two function parameters in a hot path. Thread-escape analysis is the compiler proving that a piece of state is not shared, so no coordination is needed. It is the static version of "this data is owned by one actor, so no lock".</p>`)}
${quiz("escapes")}
${quiz("which-stays")}
${quiz("two-uses")}`,
      quizzes: {
        escapes: {
          type: "mc",
          q: "Which of these does <em>not</em> make an object escape the function that created it?",
          options: ["Returning it", "Reading one of its fields into a local integer", "Storing it into a field of a parameter", "Passing it to a function the compiler cannot see into"],
          answer: 1,
          explain: "Reading a field copies a value out; no reference to the object itself leaves. The other three hand a reference to code outside the function.",
        },
        "which-stays": {
          type: "mc",
          q: "A function builds <code>let p = Point { x: a, y: b };</code>. Which additional line prevents scalar replacement of <code>p</code>?",
          options: ["<code>let q = p;</code> followed by <code>q.x</code>", "<code>p.y = p.y + 1;</code>", "<code>points.push(p);</code>", "<code>let s = p.x + p.y;</code>"],
          answer: 2,
          explain: "Passing <code>p</code> to a call hands the reference to code the pass does not model. A copy to another local is an alias the pass tracks, and field reads and writes are on the allow-list.",
          hints: { 0: "A copy that defines an alias is one of the four allowed mentions.", 1: "Field writes are allowed: the write goes to the field's local." },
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

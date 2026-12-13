// Modules 3 to 5: linking and artifacts, Cranelift, and the runtime.
import { code, note, bridge, quiz, widget, fig, flow, layers, table, esc } from "../js/h.js";
import { ARCH_BUILD } from "./data.js";

// Hand-placed diagrams for these pages. Same building blocks as ARCH_BUILD in data.js.
const box = (x, y, w, t, s, tone = "") => `<g class="box ${tone}"><rect x="${x}" y="${y}" width="${w}" height="52" rx="8"/><text x="${x + w / 2}" y="${y + 22}" class="bt">${esc(t)}</text><text x="${x + w / 2}" y="${y + 39}" class="bs">${esc(s)}</text></g>`;
const lbl = (x, y, t) => `<text class="lbl" x="${x}" y="${y}">${esc(t)}</text>`;
const dia = (id, w, h, draw) => {
  const arrow = (d) => `<path class="arrow flowing" d="${d}" marker-end="url(#${id})"/>`;
  return `<svg class="dia" viewBox="0 0 ${w} ${h}" role="img"><defs><marker id="${id}" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto"><path class="head" d="M0 0L10 5L0 10z"/></marker></defs>${draw(arrow)}</svg>`;
};

const LINK_INPUTS = dia("lnk-h", 760, 236, (a) => `
  ${lbl(2, 12, "WHAT THE LINKER IS GIVEN")}
  ${box(2, 20, 250, "module.o", "your program, from Cranelift", "accent")}
  ${box(2, 76, 250, "libbex2_runtime.a", "the runtime, prebuilt from Rust")}
  ${box(2, 132, 250, "libstd_json.a, ...", "only the std crates you reach")}
  ${box(2, 188, 250, "libc, libm, libpthread", "from your operating system", "muted")}
  ${a("M252 46 C300 46 300 118 346 122")}${a("M252 102 C296 102 300 126 346 128")}${a("M252 158 C296 158 300 134 346 132")}${a("M252 214 C300 214 300 142 346 138")}
  ${box(350, 104, 150, "cc, then ld", "resolve, lay out, patch")}
  ${a("M500 130 H556")}
  ${box(560, 104, 198, "my_program", "one executable file", "good")}`);

const SLOT_DIA = dia("slot-h", 760, 156, (a) => `
  ${lbl(2, 12, "ONE FIELD OF ONE OBJECT: 16 BYTES")}
  ${box(130, 20, 250, "header word", "bytes 0 to 7: the kind of value", "accent")}
  ${box(380, 20, 250, "payload word", "bytes 8 to 15: the value or a pointer", "accent")}
  ${box(2, 102, 250, "Thread A: writer", "stores header, then payload", "warn")}
  ${box(508, 102, 250, "Thread B: reader", "loads header, then payload", "violet")}
  ${a("M110 102 C110 86 200 96 200 76")}${a("M200 102 C200 86 440 96 440 76")}
  ${a("M580 102 C580 86 310 96 310 76")}${a("M660 102 C660 90 560 92 560 76")}`);

const HEAP_LAYOUT = dia("heap-h", 900, 214, (a) => `
  ${lbl(2, 12, "ONE RESERVED RANGE OF ADDRESSES, THREE REGIONS")}
  ${box(2, 20, 150, "Nursery, half A", "new objects go here", "accent")}
  ${box(158, 20, 150, "Nursery, half B", "empty: copy target", "muted")}
  ${box(336, 20, 300, "Old generation (Immix)", "32 KiB blocks, 128-byte lines")}
  ${box(664, 20, 234, "Large-object space", "objects over 8 KiB, never moved")}
  ${a("M120 76 C120 100 200 100 200 78")}${lbl(106, 112, "survived once: copied")}
  ${a("M270 76 C270 110 420 110 420 78")}${lbl(300, 126, "survived twice: promoted")}
  ${lbl(2, 150, "ONE BYTE PER 512 BYTES OF EVERYTHING ABOVE")}
  ${box(2, 158, 896, "Card table", "dirty byte = a slot in that 512-byte region was written since the last collection", "warn")}`);

const SCHED_LAYOUT = dia("sch-h", 900, 290, (a) => `
  ${box(2, 4, 250, "Network poller", "epoll (Linux), kqueue (macOS)")}
  ${box(326, 4, 248, "Global queue", "tasks woken from outside a worker")}
  ${box(648, 4, 250, "Blocking pool", "separate threads for blocking calls")}
  ${a("M127 56 V112")}${a("M450 56 V112")}${a("M400 56 C400 90 180 80 160 112")}${a("M500 56 C500 90 740 80 760 112")}
  ${lbl(136, 92, "ready tasks")}
  ${box(2, 116, 250, "Worker 0 (OS thread)", "own deque: 256 slots", "accent")}
  ${box(326, 116, 248, "Worker 1 (OS thread)", "own deque: 256 slots", "accent")}
  ${box(648, 116, 250, "Worker 2 (OS thread)", "deque empty: steals half", "accent")}
  ${a("M574 150 H644")}${lbl(582, 184, "steal")}
  ${a("M127 168 V226")}${a("M450 168 V226")}${a("M773 168 V226")}
  ${box(2, 230, 250, "task stack", "256 KiB, running fetch_user", "good")}
  ${box(326, 230, 248, "task stack", "256 KiB, running main", "good")}
  ${box(648, 230, 250, "task stack", "256 KiB, the stolen task", "good")}`);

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
<h2>1. The picture</h2>
<p>Your project has two packages. <code>app</code> is your code. <code>json</code> is a library it depends on. <code>app.main</code> calls <code>json.parse</code>.</p>
<p>The compiler handled each package separately. That is what makes builds incremental: change <code>app</code> and <code>json</code> is not recompiled. But it leaves a problem. Inside each compiled package, functions are referred to by small numbers, and each package counted from zero. <code>app</code>'s function 0 is <code>main</code>. <code>json</code>'s function 0 is something else. And <code>app</code>'s call to <code>parse</code> is recorded only as "an import named <code>parse</code> from my dependency <code>json</code>".</p>
<p>The code generator cannot work with that. It needs one list of functions in which every number means one thing. Producing that list is the job of the <b>MIR linker</b>.</p>
${fig(flow([{ t: "a.bcu", s: "funcs 0..5" }, { t: "b.bcu", s: "funcs 0..9" }, { t: "MIR linker", s: "renumber + resolve", tone: "accent" }, { t: "LinkedMirProgram", s: "funcs 0..15", tone: "good" }], { w: 160 }), "After linking there is one ID space. A's function 3 is still 3; B's function 3 is now 9.")}
<p>Try the renumbering by hand:</p>
${widget("renumber")}
<p>Then step through the whole link of <code>app</code> and <code>json</code>, including the checks that happen before any number is changed:</p>
${widget("frames", { id: "mirlink" })}

<h2>2. The precise version</h2>
<p>First the vocabulary. Every term below is used by the code you will see in section 3.</p>
${table([
  ["Term", "Meaning"],
  ["<b>MIR</b>", "The compiler's mid-level form of a function: basic blocks of simple statements. Covered in the MIR module."],
  ["<b>Compilation unit</b>", "The result of compiling one package on its own. In BAML the type is <code>BcuModule</code> (\"BAML compilation unit\")."],
  ["<b>Package-local ID</b>", "A <code>u32</code> index into one package's own table of functions, types, or globals. Meaningless outside that package."],
  ["<b>Import</b>", "A table entry that names something defined in another package. It has an ID like a local entry but no body."],
  ["<b>Relocation</b>", "Rewriting every ID in a package from package-local to global. The word is borrowed from native linkers, which do the same thing with addresses."],
  ["<b>Digest</b>", "A SHA-256 hash of a file's contents, used as its identity. Two files with the same digest are the same file."],
  ["<b>Initialiser</b>", "A function named <code>$init</code> that a package may have. It sets up the package's global variables and must run before anything uses them."],
])}
<p>A package is serialised as two artifacts:</p>
${table([
  ["File", "Rust type", "Contains", "TypeScript analogue"],
  ["<code>.bcu</code>", "<code>BcuModule</code>", "The MIR of every function, plus tables of the types, globals, and functions the package defines and the ones it imports.", "the emitted <code>.js</code>"],
  ["<code>.bmeta</code>", "<code>BcuMeta</code>", "Only the package's public interface: what other packages are allowed to refer to.", "the <code>.d.ts</code>"],
])}
<p><code>baml_mir_linker</code> turns a set of these into one <code>LinkedMirProgram</code> in three phases:</p>
${table([
  ["Phase", "Runs", "What it does"],
  ["1. Plan", "sequentially", "Validate every module. Check each module against the digest of its own <code>.bmeta</code>, and each dependency against the digest its dependent was compiled with. Decide the order of package initialisers. Give each package a range in the global ID space."],
  ["2. Relocate", "in parallel, one package per thread", "Resolve every import against a read-only map of exports. Rewrite every ID in every function body from local to global. Concatenate the results in package order."],
  ["3. Optimise", "in parallel", "Run MIR optimisations again, now across package boundaries: devirtualisation, cross-package inlining, clean-up."],
])}
<p>Phase 2 can be parallel because phase 1 finished all the decisions. Once every package knows its range, rewriting one package does not depend on any other.</p>

<h2>3. Real code</h2>
<p><b>Example 1: the entry point.</b> The three calls are phase 1a, phase 1b, and phases 1c and 2 together. The optimiser (phase 3) is a separate function the driver calls afterwards.</p>
${code("crates/baml_mir_linker/src/lib.rs", `
pub fn link(
    inputs: &[MirPackageInput<'_>],
    root_package: PackageIdx,
) -> Result<LinkedMirProgram, MirLinkError> {
    let (meta_digests, bound_deps) = bind::validate_and_bind(inputs, root_package)?;
    let init_order = order::compute_init_order(inputs)?;
    let program =
        relocate::link_and_relocate(inputs, root_package, &meta_digests, &bound_deps, init_order)?;
    ...
    Ok(program)
}`)}
<p><b>Example 2: why locals come first in every table.</b> A package's function table keeps the functions it defines at indices <code>0..locals.len()</code> and its imports after them. The comment explains what that buys.</p>
${code("crates/baml_bcu/src/ids.rs", `
/// Local-first partitioned symbol table addressed by [\`Id<K>\`].
///
/// Indices \`0..locals.len()\` name local definitions; indices
/// \`locals.len()..(locals.len() + imports.len())\` name imported entries.
/// Keeping locals contiguous at the start lets the linker assign global IDs
/// via O(packages) prefix sums ...
pub struct SymbolTable<K, Local, Import> {
    locals: Vec<Local>,
    imports: Vec<Import>,
    _kind: PhantomData<K>,
}`)}
<p><b>Example 3: assigning the ranges.</b> A <b>prefix sum</b> is a running total. The loop keeps four cursors. Each package takes the next <code>local_len()</code> numbers from each. <code>add_u32</code> returns the range and advances the cursor.</p>
${code("crates/baml_mir_linker/src/relocate.rs", `
fn compute_prefix_sums(inputs: &[MirPackageInput<'_>]) -> ... {
    let mut file_cursor = 0u32;
    let mut type_cursor = 0u32;
    let mut global_cursor = 0u32;
    let mut func_cursor = 0u32;
    let mut layouts = Vec::with_capacity(inputs.len());

    for input in inputs {
        let m = input.module;
        let files = add_u32(&mut file_cursor, m.files.len(), "files")?;
        let type_defs = add_u32(&mut type_cursor, m.type_defs.local_len(), "type_defs")?;
        let globals = add_u32(&mut global_cursor, m.globals.local_len(), "globals")?;
        let funcs = add_u32(&mut func_cursor, m.funcs.local_len(), "funcs")?;
        layouts.push(PackageLayout { files, type_defs, globals, funcs });
    }
    ...
}`)}
<p><b>Example 4: the digest checks.</b> Two different comparisons. The first asks whether this <code>.bcu</code> and this <code>.bmeta</code> were produced together. The second asks whether the dependency you are linking is the one the dependent was compiled against.</p>
${code("crates/baml_mir_linker/src/bind.rs (two excerpts)", `
let actual = input.meta.payload_digest();
if input.module.meta_digest != actual {
    return Err(MirLinkError::MetaDigestMismatch {
        package: input.display_name.clone(),
        expected: input.module.meta_digest,
        actual,
    });
}
...
Locator::Direct { edge, digest } => {
    ...
    let actual = meta_digests[target_idx.as_usize()];
    if actual != *digest {
        return Err(MirLinkError::DependencyDigestMismatch {
            package: owner_input.display_name.clone(),
            edge: edge.clone(),
            expected: *digest,
            actual,
        });
    }
    bound.push(target_idx);
}`)}
<p><b>Example 5: the file format.</b> Both artifacts are wrapped in the same envelope, defined in <code>baml_artifact</code>. This is the code that writes it. Five appends, in this order:</p>
${code("crates/baml_artifact/src/lib.rs", `
pub const MAGIC: &[u8; 8] = b"BAMLART\\0";
pub const FORMAT_VERSION: u32 = 48;

struct ArtifactHeader {
    build_fingerprint: String,
    kind: ArtifactKind,
    payload_len: u64,
    payload_hash: Hash,          // [u8; 32]
}
...
let mut artifact = Vec::with_capacity(capacity);
artifact.extend_from_slice(MAGIC);
artifact.extend_from_slice(&artifact_format.to_le_bytes());
artifact.extend_from_slice(&(header_bytes.len() as u64).to_le_bytes());
artifact.extend_from_slice(&header_bytes);
artifact.extend_from_slice(payload);`)}
<p>Step through what a reader does with those bytes:</p>
${widget("frames", { id: "envelope" })}
<p>And the last check in the reader, which is why a compiler refuses artifacts written by a different format version:</p>
${code("crates/baml_artifact/src/lib.rs", `
if artifact_format != FORMAT_VERSION
    || (ENFORCE_BUILD_FINGERPRINT && header.build_fingerprint != BUILD_FINGERPRINT)
{
    return Err(Error::Incompatible {
        kind,
        artifact_fingerprint: header.build_fingerprint,
        artifact_format,
        runtime_fingerprint: BUILD_FINGERPRINT,
        runtime_format: FORMAT_VERSION,
        remediation: kind.remediation(),
    });
}`)}
<p>The version number is bumped whenever any serialised type changes shape. The comment above the constant in the source lists what changed at each version.</p>
${bridge(`<p>Phase 1 is a topological sort of a dependency graph, the same one a service orchestrator does for start-up order. Phase 2 is what a bundler does when it hoists modules into one scope and rewrites <code>import { parse } from "b"</code> into a direct reference. The digest check is a schema-compatibility check between a producer and a consumer. The envelope is a message frame: magic, version, length, checksum, body.</p>`)}
${quiz("ids")}
${quiz("digest")}
${quiz("phases")}`,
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
        phases: {
          type: "order",
          q: "Put the MIR linker's steps in the order they happen.",
          items: ["Validate each module and compare interface digests", "Compute the order in which package initialisers run", "Assign each package a range of global IDs with prefix sums", "Resolve imports and rewrite every ID, one package per thread", "Run the optimiser across package boundaries"],
          explain: "Everything that needs a global view happens first and sequentially. After that each package can be rewritten independently, and only then is there a whole program to optimise.",
        },
      },
    },
    {
      id: "native-link",
      title: "Object files and the native linker",
      lede: "Cranelift's output is not a program yet. It is an object file: machine code with holes in it and a list of what belongs in the holes.",
      html: `
<h2>1. The picture</h2>
<p>You run <code>baml pack main --native -o my_program</code>. Cranelift has finished and the compiler is holding your whole program as machine code. Can the operating system run it?</p>
<p>No, for two reasons. Your code calls functions it does not contain: every allocation that misses the fast path calls <code>baml_rt_alloc</code>, which lives in the runtime, compiled months ago. And nothing has an address yet. A call instruction needs to know how far away its target is, and nobody knows that until all the pieces are placed next to each other in one file.</p>
<p>So the compiler's output is an intermediate file, an <b>object file</b>, and a separate program, the <b>linker</b>, finishes the job.</p>
${fig(LINK_INPUTS, "Four kinds of input, one output. Only the first input is produced from your source.")}
<p>Where the compiler could not fill in an address, it left a placeholder and a note. Step through what the linker does with one such note:</p>
${widget("frames", { id: "linker" })}

<h2>2. The precise version</h2>
<p>An object file has the same five ingredients on every platform:</p>
${fig(layers([
  { t: "Code (.text)", s: "machine instructions for every compiled function", tone: "accent" },
  { t: "Read-only data (.rodata)", s: "string literals, type metadata, stack maps, the export table" },
  { t: "Zero-initialised data (.bss)", s: "space for tables the runtime fills in at start-up" },
  { t: "Symbol table", s: "names this file defines, and names it needs from elsewhere" },
  { t: "Relocations", s: "\"at offset X, insert the address of symbol Y\"", tone: "warn" },
]), "The same five ingredients appear in ELF (Linux), Mach-O (macOS), and COFF (Windows) files, with different packaging.")}
${table([
  ["Term", "Meaning"],
  ["<b>Object file</b>", "Compiled code that is not yet runnable: it has no final addresses and may refer to names it does not define. File extension <code>.o</code>, or <code>.obj</code> on Windows."],
  ["<b>Section</b>", "A named region of an object file holding one kind of content: code, constants, or zeroed space."],
  ["<b>Symbol</b>", "A name attached to a location, such as <code>main</code> or <code>baml_rt_alloc</code>. <em>Defined</em> if this file contains the location, <em>undefined</em> if it only refers to it."],
  ["<b>Relocation</b>", "A record that says: at this offset, write the address of that symbol once it is known."],
  ["<b>Archive</b>", "A <code>.a</code> file (or <code>.lib</code>): a bundle of object files plus an index of which member defines which symbol."],
  ["<b>Static linking</b>", "Copying the needed code into the executable at build time. The alternative, dynamic linking, leaves a reference that the OS resolves each time the program starts."],
  ["<b>Dead stripping</b>", "Removing sections that nothing reachable refers to. <code>--gc-sections</code> on Linux, <code>-dead_strip</code> on macOS, <code>/OPT:REF</code> on Windows."],
  ["<b>Compiler driver</b>", "<code>cc</code>: a front program that knows where the system's linker and libraries are and invokes them with the right arguments."],
])}
<p>A linker does four things, always in this order: read every input and build one symbol table; pull in archive members until no symbol is undefined; assign every section a final address; apply every relocation. Dead stripping happens between the second and third step.</p>

<h2>3. Real code</h2>
<p><b>Example 1: where an undefined symbol comes from.</b> In the compiler, every runtime function is declared with <code>Linkage::Import</code>. That one word is what puts <code>baml_rt_alloc</code> in the "needs" column of <code>module.o</code> and makes Cranelift emit a relocation at each call site.</p>
${code("crates/baml_cranelift/src/symbols.rs", `
let rt_func_id = module.declare_function(name, Linkage::Import, &sig)?;
...
alloc: decl("baml_rt_alloc", &[p, p], Some(p), true)?,
alloc_instance: decl("baml_rt_alloc_instance", &[p, p, p], None, true)?,
alloc_string: decl("baml_rt_alloc_string", &[p, p, p, p], None, true)?,
...
safepoint_poll: decl("baml_rt_safepoint_poll", &[p], Some(i8_t), true)?,`)}
<p>And the other side, in the runtime. <code>#[no_mangle]</code> keeps the symbol name exactly as written, so the two sides match as plain strings:</p>
${code("crates/bex2_runtime/src/alloc_abi.rs", `
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc(worker: *mut OSWorker, size: usize) -> *mut u8 {
    unsafe { (*worker).alloc_raw(size) }
}`)}
<p><b>Example 2: the compiler never links.</b> <code>baml_cranelift</code> returns the object file as bytes in memory, with the facts the CLI will need:</p>
${code("crates/baml_cranelift/src/lib.rs", `
pub struct NativeObject {
    /// Raw ELF / Mach-O / COFF \`.o\` bytes.
    pub object: Vec<u8>,
    ...
    /// \`true\` iff any reachable \`rust "<crate>"\` function requires an async I/O
    /// stdlib crate (\`std_fs\`, \`std_net\`, \`std_process\`, \`std_http\`, or \`std_ws\`).
    pub needs_io_runtime: bool,
    /// Sorted set of BEP-092 \`rust "<crate>"\` crate names referenced by reachable
    /// \`rust function\`s (\`"default"\` when unspecified).
    pub needed_rust_crates: std::collections::BTreeSet<String>,
    ...
}`)}
<p><b>Example 3: the Linux link command.</b> The CLI writes the bytes to <code>module.o</code> in a temporary directory and builds an argument list for <code>cc</code>. This is the code:</p>
${code("crates/baml_cli/src/native_link.rs (Linux branch)", `
let (program, extra_args) = linker_override
    .map(parse_linker_command)
    .unwrap_or_else(|| (OsString::from("cc"), Vec::new()));
let mut cmd = Command::new(&program);
cmd.args(&extra_args).arg(&safe_obj);
if !safe_std_libs.is_empty() {
    cmd.arg("-Wl,--start-group");
    for lib in &safe_std_libs {
        cmd.arg(lib);
    }
    cmd.arg(&safe_runtime).arg("-Wl,--end-group");
} else {
    cmd.arg(&safe_runtime);
}
cmd.arg("-o").arg(&safe_out).args([
    "-Wl,--gc-sections",
    "-Wl,--strip-debug",
    "-lm",
    "-lpthread",
    "-ldl",
]);`)}
<p>Written out as a shell command, for a program that uses <code>std_json</code>:</p>
${code("the resulting command (paths shortened)", `
cc module.o \\
   -Wl,--start-group libstd_json.a libbex2_runtime.a -Wl,--end-group \\
   -o out \\
   -Wl,--gc-sections -Wl,--strip-debug \\
   -lm -lpthread -ldl`)}
<p>Step through what each part of that command causes:</p>
${widget("frames", { id: "cc-invoke" })}
<p><b>Example 4: the same job on the other two platforms.</b> The idea is identical and the spelling differs.</p>
${code("crates/baml_cli/src/native_link.rs (macOS branch, abridged)", `
cmd.arg(&safe_obj);
for lib in &safe_std_libs {
    cmd.arg(lib);
}
cmd.arg(&safe_runtime)
    .arg("-o")
    .arg(&safe_out)
    .arg("-Wl,-dead_strip");
if needs_io_runtime {
    cmd.args([
        "-framework", "Security",
        "-framework", "CoreFoundation",
        "-framework", "SystemConfiguration",
    ]);
}`)}
${code("crates/baml_cli/src/native_link.rs (Windows branch, abridged)", `
cmd.arg(&safe_runtime)
    .arg(&out_arg)                              // /OUT:<path>
    .args(["/OPT:REF", "/SUBSYSTEM:CONSOLE"])
    .args(MSVC_SYSTEM_LIBS);                    // ws2_32.lib, kernel32.lib, ucrt.lib, ...
...
match build_msvc_cmd(OsStr::new("lld-link"), &[]).output() {
    Ok(output) => Ok(("lld-link".to_string(), output)),
    Err(err) if err.kind() == ErrorKind::NotFound => {
        let output = build_msvc_cmd(OsStr::new("link.exe"), &[])
        ...`)}
${table([
  ["", "Linux", "macOS", "Windows (MSVC)"],
  ["Program run", "<code>cc</code>", "<code>cc</code>", "<code>lld-link</code>, falling back to <code>link.exe</code>"],
  ["Dead stripping", "<code>--gc-sections</code>", "<code>-dead_strip</code>", "<code>/OPT:REF</code>"],
  ["System libraries", "<code>-lm -lpthread -ldl</code>", "three frameworks, only if the program does I/O", "an explicit list of <code>.lib</code> files"],
  ["Override", "<code>BAML_CC</code> or <code>CC</code>", "<code>BAML_CC</code> or <code>CC</code>", "<code>BAML_CC</code> only"],
])}
${note("key", "Pay for what you use", `<p>A test in the repository (<code>pack_native_pure_compute_and_sleep_have_zero_tokio_symbols</code> in <code>crates/baml_cli/tests/pack_native_e2e.rs</code>) packs a program that only spawns, sleeps, and adds. It then runs <code>nm</code> on the binary and asserts that no symbol contains <code>tokio</code>, <code>reqwest</code>, <code>rustls</code>, or <code>hyper</code>, and that the file is under 10 MiB. Two mechanisms make that hold: the compiler reports which standard-library archives are reachable and only those are passed to the linker, and the linker strips unreferenced sections from the ones that remain.</p>`)}
${bridge(`<p>Static linking plus dead stripping is tree shaking. A relocation is an unresolved import. An archive is a <code>node_modules</code> folder from which the linker picks only the files something references. <code>cc</code> is the <code>npx</code> of this world: a launcher that finds the real tool and its defaults.</p>`)}
${quiz("reloc")}
${quiz("archive")}
${quiz("why-cc")}`,
      quizzes: {
        reloc: {
          type: "mc",
          q: "What is a relocation?",
          options: ["Moving the program to a different machine", "A note in an object file telling the linker to patch a specific location with the final address of a named symbol", "A garbage collector moving an object", "A compiler optimisation that reorders functions"],
          answer: 1,
          explain: "The compiler leaves a hole and a note; the linker fills it once all addresses are known. (A moving collector also has to update pointers, but that is a different mechanism with a different name.)",
        },
        archive: {
          type: "mc",
          q: "<code>libbex2_runtime.a</code> contains many functions your program never calls. Why are they not in the output?",
          options: ["The linker copies the whole archive and the OS skips unused pages", "The linker only takes archive members that define a symbol something already needs, and then strips unreferenced sections", "The compiler deletes it from the archive first", "The unused functions are loaded from a shared library at run time"],
          answer: 1,
          explain: "An archive is searched, not copied. Members are pulled in on demand, starting from the undefined symbols of <code>module.o</code>.",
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
<h2>1. The picture</h2>
<p>You run one command, <code>baml pack main --native -o my_program</code>, and one file appears. On the way, six other things were produced, some as files and some only in memory. Follow them in order:</p>
${widget("frames", { id: "artifact-chain" })}
${fig(flow([{ t: ".baml", s: "source" }, { t: ".bmeta + .bcu", s: "per package", tone: "accent" }, { t: "LinkedMirProgram", s: "in memory", tone: "accent" }, { t: "module.o", s: "object file", tone: "accent" }, { t: "my_program", s: "executable", tone: "good" }], { w: 150 }), "Each arrow is one stage of the compiler. The two archives that join at the last arrow were built long before, with the BAML toolchain itself.")}

<h2>2. The precise version</h2>
<p>An <b>artifact</b> is any output of a build step that a later step reads.</p>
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
<h3>Two different meanings of "the runtime"</h3>
<p>You will see the word used for two things:</p>
<ul>
  <li><b>The runtime library</b>: code that ships inside every native binary. Allocator, collector, scheduler, I/O, built-in functions. In BAML this is the <code>bex2_*</code> crates.</li>
  <li><b>Run time</b>: the period when your program is executing, as opposed to compile time.</li>
</ul>
<p>"AOT" (ahead of time) means compile time and run time are fully separated. It does not mean there is no runtime library. Go, Rust, and C all have one; they differ in how much it does.</p>

<h2>3. Real code: where each artifact is named in the source</h2>
<p><b>Example 1: the kinds of file that share the envelope.</b> The <code>.bcu</code> and <code>.bmeta</code> rows of the table are two variants of this enum. The other variants belong to the bytecode VM path.</p>
${code("crates/baml_artifact/src/lib.rs", `
pub enum ArtifactKind {
    Program,
    PackageInterface,
    PackedProgram,
    /// The declared surface a generated SDK embeds beside its bytecode ...
    ProgramDescriptor,
    /// A package's compiled MIR module (\`.bcu\`, \`baml_bcu::BcuModule\`).
    BcuModule,
}`)}
<p><b>Example 2: what a <code>.bcu</code> holds.</b> The first field is the link between the two per-package files: the module remembers the digest of the interface it was compiled with.</p>
${code("crates/baml_bcu/src/module.rs (abridged)", `
pub struct BcuModule {
    /// SHA-256 payload digest of this package's \`.bmeta\` (\`BcuMeta::payload_digest\`).
    pub meta_digest: Digest,
    /// Compiler version that produced this \`.bcu\` (\`COMPILER_VERSION\`).
    pub compiler_version: String,
    /// Dependency table: \`DepSlot(0)\` = SELF (implicit), \`DepSlot(k)\` = \`dependencies[k - 1]\`.
    pub dependencies: Vec<Locator>,
    ...
    pub type_defs: SymbolTable<TypeDef, LocalTypeDef, TypeDefRef>,
    pub globals: SymbolTable<Global, LocalGlobal, GlobalRef>,
    pub funcs: SymbolTable<Func, LocalFunc, FuncKey>,
    ...
    /// This package's \`$init\` function, if any (\`None\` for Session submissions).
    pub init_func: Option<FuncId>,
    ...
}`)}
<p><b>Example 3: the two archive names.</b> The file names in the table are computed here. On Windows the same archives have a different extension and no <code>lib</code> prefix.</p>
${code("crates/baml_cli/src/native_link.rs", `
pub(crate) fn runtime_lib_filename(target_triple: &str) -> &'static str {
    if is_windows_msvc(target_triple) {
        "bex2_runtime.lib"
    } else {
        "libbex2_runtime.a"
    }
}

pub(crate) fn std_lib_filename(crate_name: &str, target_triple: &str) -> String {
    if is_windows_msvc(target_triple) {
        format!("{crate_name}.lib")
    } else {
        format!("lib{crate_name}.a")
    }
}`)}
<p><b>Example 4: where <code>module.o</code> is written.</b> The object file exists on disk only for the duration of the link, inside a staging directory:</p>
${code("crates/baml_cli/src/native_link.rs (link_executable, abridged)", `
let staging = tempfile::Builder::new()
    .prefix(".baml-native-link-")
    .tempdir_in(output_dir)
    ...
let obj_path = staging
    .path()
    .join(if is_msvc { "module.obj" } else { "module.o" });
fs::write(&obj_path, &obj.object)
    ...
let staged_out = staging.path().join(if is_msvc { "out.exe" } else { "out" });`)}
${bridge(`<p>This is a build pipeline with typed intermediate outputs. <code>.bmeta</code> and <code>.bcu</code> are per-module cache entries, keyed by content hash. <code>LinkedMirProgram</code> is the bundle before minification. The two archives are a vendored dependency you received as a prebuilt binary.</p>`)}
${quiz("which-file")}
${quiz("in-memory")}`,
      quizzes: {
        "which-file": {
          type: "mc",
          q: "You change one function body in package <code>billing</code>, which package <code>api</code> depends on. Which of <code>billing</code>'s artifacts is guaranteed to be unchanged?",
          options: ["<code>billing.bcu</code>", "<code>billing.bmeta</code>, because the public interface did not change", "<code>module.o</code>", "The final executable"],
          answer: 1,
          explain: "The interface file only changes when signatures change. That is what lets <code>api</code> skip recompilation, the same way an unchanged <code>.d.ts</code> lets downstream TypeScript projects skip a rebuild.",
        },
        "in-memory": {
          type: "mc",
          q: "Which of these is never written to disk as a file of its own during <code>baml pack --native</code>?",
          options: ["<code>module.o</code>", "<code>LinkedMirProgram</code>", "The final executable", "<code>libbex2_runtime.a</code>"],
          answer: 1,
          explain: "The linked program is a data structure handed from the MIR linker to the backend inside one process. <code>module.o</code> is written, briefly, because the system linker is a separate program that reads files.",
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
<h2>1. The picture</h2>
<p>The MIR linker has finished. The compiler is holding a function whose whole body is <code>a + b * c</code>, written as MIR: numbered locals, simple statements. Your laptop's CPU understands none of that.</p>
<p>What a CPU does understand is small. It has a few dozen <b>registers</b>: named storage cells inside the processor, each holding 64 bits, and the only place arithmetic can happen. It has a fixed list of <b>instructions</b>, each a few bytes long, such as "add these two registers and put the result in a third". And each CPU family has its own list: arm64 (Apple Silicon, many servers) and x86-64 (Intel, AMD) share no instruction encodings at all.</p>
<p>A <b>code generator</b> closes that gap. BAML uses one called Cranelift. Follow the same expression down two more levels. The Cranelift IR tab shows what BAML hands to Cranelift. The arm64 tab shows the kind of thing that comes out.</p>
${widget("lab", { views: "mir,clif,arm", expr: "a + b * c" })}
${fig(flow([{ t: "MIR", s: "mutable locals" }, { t: "CLIF", s: "SSA values", tone: "accent" }, { t: "Machine insts", s: "virtual registers" }, { t: "Reg alloc", s: "real registers" }, { t: "Bytes", s: "+ relocations", tone: "good" }], { w: 140 }), "Inside Cranelift. BAML owns the first arrow; Cranelift owns the rest.")}
<p>The second arrow is called instruction selection. Watch it turn two IR operations into one arm64 instruction:</p>
${widget("frames", { id: "isel" })}
<p>The third arrow is register allocation. To make its problem visible, this animation pretends the CPU has only three registers:</p>
${widget("frames", { id: "regalloc" })}

<h2>2. The precise version</h2>
${table([
  ["Term", "Meaning"],
  ["<b>IR</b> (intermediate representation)", "A form of the program that is neither source text nor machine code. Compilers use several. MIR is BAML's. CLIF is Cranelift's."],
  ["<b>CLIF</b>", "Cranelift IR. Portable: the same CLIF can be compiled for arm64 or x86-64."],
  ["<b>Basic block</b>", "A straight run of instructions with one entry at the top and one jump at the bottom."],
  ["<b>SSA</b> (static single assignment)", "A rule: every value has exactly one definition in the text of the function. <code>v4</code> is assigned once and never changes."],
  ["<b>Block parameter</b>", "How SSA handles a value that differs depending on where you came from: the block takes it as an argument, and each jump to the block passes one. Other compilers call this a phi node."],
  ["<b>Instruction selection</b>", "Choosing real machine instructions that together compute what the IR says."],
  ["<b>Virtual register</b>", "A placeholder register name. There is an unlimited supply. Selection uses them so it does not have to think about which real registers are free."],
  ["<b>Register allocation</b>", "Replacing every virtual register with a real one."],
  ["<b>Live range</b>", "The stretch of code from a value's definition to its last use. Two values can share a register if their live ranges do not overlap."],
  ["<b>Spill</b>", "Keeping a value in a slot of the stack frame because no register is free, and loading it back before its next use."],
  ["<b>ISA</b>", "Instruction set architecture: the description of one CPU family that the code generator targets."],
])}
<p>Cranelift runs three jobs per function, in order:</p>
${table([
  ["Job", "Input", "Output", "Who does it for BAML"],
  ["1. Build SSA", "MIR locals that are assigned many times", "CLIF, where each value is defined once", "<code>baml_cranelift</code>, using Cranelift's <code>FunctionBuilder</code>"],
  ["2. Select instructions", "CLIF", "machine instructions with virtual registers", "Cranelift, from per-CPU rule files"],
  ["3. Allocate registers", "virtual registers", "real registers, plus stores and loads for spills", "Cranelift's allocator"],
])}
<p>After job 3 the instructions are encoded as bytes. Calls to functions whose address is not known yet are left as relocations, which the previous module explained.</p>

<h2>3. Real code</h2>
<h3>Job 1: SSA, in BAML's lowering</h3>
<p>MIR locals are assigned many times, so something has to convert. BAML does not do it by hand. For each MIR local it declares a Cranelift <code>Variable</code>, and the type of the variable is chosen from the local's MIR type:</p>
${code("crates/baml_cranelift/src/lower.rs (lower_body, abridged)", `
match local.ty {
    RuntimeTy::Int => LocalVar::Int(self.builder.declare_var(types::I64)),
    RuntimeTy::Float => LocalVar::Float(self.builder.declare_var(types::F64)),
    RuntimeTy::Bool => LocalVar::Bool(self.builder.declare_var(types::I64)),
    _ => {
        let var = self.builder.declare_var(types::I128);
        self.builder.declare_var_needs_stack_map(var);
        LocalVar::Boxed(var)
    }
}`)}
<p>Every MIR assignment then becomes a <code>def_var</code> and every read a <code>use_var</code>. The builder works out which SSA value a read refers to, and where two paths merge with different values it adds a block parameter.</p>
${code("crates/baml_cranelift/src/lower.rs (two excerpts)", `
fn read_local_val(&mut self, l: Local) -> LoweredVal {
    match self.local_vars[l.0] {
        LocalVar::Boxed(v) => LoweredVal::Boxed(self.use_gc_var(v)),
        LocalVar::Int(v) => LoweredVal::Int(self.builder.use_var(v)),
        ...
    }
}
...
(LocalVar::Int(v), LoweredVal::Int(n)) => {
    self.builder.def_var(v, n);
}`)}
<p>What the builder produces for a loop counter. <code>i</code> is one MIR local that is assigned on every iteration. In SSA it becomes <code>v2</code>, a parameter of the loop's header block, and each jump passes the value for that arrival:</p>
${code("a loop counter in SSA (illustrative CLIF)", `
block0(v0: i64):               ; v0 = n
    v1 = iconst.i64 0
    jump block1(v1)            ; pass the initial i

block1(v2: i64):               ; v2 = i, a different value each time around
    v3 = icmp slt v2, v0
    brif v3, block2, block3

block2:
    v4 = iadd_imm v2, 1
    jump block1(v4)            ; pass the next i`)}
<p>SSA makes "where did this value come from?" a lookup instead of an analysis, which is what the next two jobs rely on.</p>
<p>The arithmetic itself is the shortest part of the lowering. Because the MIR type says both operands are <code>int</code>, an add is one IR instruction on raw 64-bit values:</p>
${code("crates/baml_cranelift/src/lower.rs (lower_binop, abridged)", `
OperandKind::Int => {
    let l = self.eval_operand_i64(left, unwind)?;
    ...
    let r = self.eval_operand_i64(right, unwind)?;
    match op {
        BinOp::Add => Ok(LoweredVal::Int(self.builder.ins().iadd(l, r))),
        BinOp::Sub => Ok(LoweredVal::Int(self.builder.ins().isub(l, r))),
        BinOp::Mul => Ok(LoweredVal::Int(self.builder.ins().imul(l, r))),
        ...`)}
<h3>Job 2: instruction selection, in Cranelift's rule files</h3>
<p>Selection is pattern matching. Each backend has rules of the form "this shape of IR becomes that instruction", written in a small language called ISLE. The number after the rule name is its priority. These are three of the real arm64 rules for <code>iadd</code>, from the copy of Cranelift vendored in this repository:</p>
${code("vendor/cranelift-codegen/src/isa/aarch64/lower.isle", `
;; Base case, simply adding things in registers.
(rule iadd_base_case -1 (lower (iadd (ty_int_ref_scalar_64_extract ty) x y))
      (add ty  x y))

;; Special cases for when one operand is an immediate that fits in 12 bits.
(rule iadd_imm12_right 4 (lower (iadd (ty_int_ref_scalar_64_extract ty) x (imm12_from_value y)))
      (add_imm ty x y))

;; Fold an \`iadd\` and \`imul\` combination into a \`madd\` instruction.
(rule iadd_imul_right 7 (lower (iadd (ty_int_ref_scalar_64_extract ty) x (imul _ y z)))
      (madd ty y z x))`)}
<p>Read the last one as: if you are lowering an <code>iadd</code> whose second operand was produced by an <code>imul</code>, emit one <code>madd</code>. A good match covers several IR operations with one instruction. The same file has twelve rules whose names start with <code>iadd</code>, covering constants, shifted operands, and sign-extended operands.</p>
${table([
  ["IR", "arm64 rule that wins", "Machine instruction (simplified)"],
  ["<code>iadd x, y</code>", "<code>iadd_base_case</code>", "<code>add x0, x0, x1</code>"],
  ["<code>iadd x, 8</code>", "<code>iadd_imm12_right</code>", "<code>add x0, x0, #8</code>"],
  ["<code>iadd x, (imul y, z)</code>", "<code>iadd_imul_right</code>", "<code>madd x0, x1, x2, x0</code>"],
])}
<h3>Job 3: register allocation, and what BAML tells it</h3>
<p>IR has unlimited values. A CPU has around thirty registers on arm64 and sixteen on x86-64. The allocator decides which value lives in which register at each moment, and when there are more live values than registers it spills some to the stack and reloads them later. This is usually the most expensive part of code generation.</p>
<p>BAML does not write the allocator, but it constrains it through settings. Two matter for later pages. <code>enable_pinned_reg</code> removes one register from the allocator's pool so BAML can keep the worker pointer in it. <code>preserve_frame_pointers</code> makes every function keep a frame pointer, which the garbage collector uses to walk the stack.</p>
${code("crates/baml_cranelift/src/codegen.rs (build_isa, abridged)", `
let opt_str = match options.opt_level {
    OptLevel::Zero => "none",
    OptLevel::One | OptLevel::Two => "speed",
};
flag_builder.set("opt_level", opt_str)...
flag_builder.set("is_pic", "true")...
flag_builder.set("preserve_frame_pointers", "true")...
// Reserve the target pinned register (\`x21\` on AArch64, \`r15\` on x86_64)
// to carry \`mutator: *mut Mutator\` across internal BAML calls without
// passing it as an explicit argument. ...
flag_builder.set("enable_pinned_reg", "true")...`)}
<p>The other constraint is the <code>declare_var_needs_stack_map</code> call in the first excerpt. It tells Cranelift that a 128-bit value may hold a reference to a heap object. At every call, Cranelift must place such values in stack slots and record which slots, so the collector can find them. That is a deliberate spill. The runtime module explains what reads the record.</p>
${bridge(`<p>Register allocation is a scheduling problem: many tenants, few slots, each tenant needs a slot only during an interval. Spilling is paging to disk. Instruction selection is a query planner picking a physical operator for a logical one, with a rule book per storage engine. Cranelift and LLVM differ mainly in how much effort they spend here and on optimisation: Cranelift is built to compile fast and produce good code; LLVM compiles slowly and produces excellent code.</p>`)}
${quiz("ssa")}
${quiz("isel-rule")}
${quiz("spill")}`,
      quizzes: {
        ssa: {
          type: "mc",
          q: "In SSA form, how does the IR express a variable like a loop counter that takes a new value on every iteration?",
          options: ["It reassigns the same value name", "Each iteration's value is a block parameter: the block receives it as an argument from whichever edge jumped there", "SSA cannot represent loops", "It stores the variable in memory"],
          answer: 1,
          explain: "The name <code>v2</code> is defined once, as a parameter of <code>block1</code>. Different jumps pass different arguments. Other compilers call the same thing a phi node.",
        },
        "isel-rule": {
          type: "mc",
          q: "On arm64, <code>a + b * c</code> becomes a single <code>madd</code> instruction. Which part of the compiler decided that?",
          options: ["BAML's MIR optimiser rewrote the expression", "The register allocator merged two instructions", "An instruction-selection rule matched an <code>iadd</code> whose operand is an <code>imul</code> and outranked the plain add rule", "The system linker"],
          answer: 2,
          explain: "BAML emitted two portable IR instructions. The arm64 rule file contains a higher-priority pattern that covers both with one machine instruction. x86-64 has no such instruction, so its rule file has no such rule.",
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
<p>The binary also carries an unwind table symbol (its entry type is <code>UnwindEntry { call_ret_pc, handler_pc }</code>), but the native compiler currently writes it empty: zero entries. The inline check above is the whole mechanism today.</p>

<h3>Problem 4: how can anything ever stop me?</h3>
<p>Two different needs, one mechanism.</p>
<ul>
  <li><b>Runaway recursion.</b> Each task has a fixed-size stack. A function that recurses too deep must produce an error, not write past the end of its stack.</li>
  <li><b>Being paused.</b> The garbage collector needs every thread to stop for a moment. The scheduler wants a long-running task to give others a turn. But a CPU running your loop will not stop because someone would like it to.</li>
</ul>
<p>BAML's answer: generated code checks one worker field, <code>stack_limit</code>, in two places. First, at the start of a function (the <b>prologue</b>, the few instructions that set up a function's stack frame). Only tiny functions with no calls and no loops skip it. Second, at every <b>loop back edge</b>, the jump from the bottom of a loop body back to its top.</p>
${code("the function-entry check (arm64, simplified)", `
ldr  x9, [x21, #stack_limit_offset]
cmp  x29, x9            ; x29 is the frame pointer: where this function's frame starts
b.lo slow_path          ; frame is below the limit: call the runtime`)}
<p>Normally the frame is above the limit and the branch is not taken. Recurse too deep and it is taken: stack overflow. When the runtime wants the task to stop, it writes the largest possible number (<code>usize::MAX</code>, every bit set) into <code>stack_limit</code>. No frame address is above that, so the very next entry check fails and the task walks into the runtime by itself.</p>
<p>The loop check is even cheaper, because a loop does not grow the stack and only needs to answer "has the runtime asked me to stop?". Every bit set means the top bit is set, and no real stack address has its top bit set. So the loop tests that one bit:</p>
${code("the loop poll (arm64, simplified)", `
ldr  x9, [x21, #stack_limit_offset]
tbnz x9, #63, slow_path ; top bit set: the runtime wants this task to stop`)}
<p>Try it:</p>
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
<h2>1. The picture</h2>
<p>Two BAML tasks are running at the same moment on two CPU cores. Both hold a reference to the same <code>User</code> object. One executes <code>user.name = 42</code>. The other executes <code>let n = user.name</code>. The field held a string before.</p>
<p>From the previous page: a field that can hold any value is 16 bytes, an 8-byte header that says what kind of value it is and an 8-byte payload that is the number or the pointer. A CPU register is 8 bytes. So the obvious way to write a field is two instructions: store the header, store the payload. Reading is two loads.</p>
${fig(SLOT_DIA, "One field is two machine words. Each thread needs two instructions to touch both, and the other thread can run between them.")}
<p>Nothing stops the reader from running between the writer's two stores. Play both threads:</p>
${widget("tear")}
<p>The broken result is called a <b>torn read</b>: half of one value glued to half of another. It is especially bad here because the two halves describe each other. A header that says "pointer" next to a payload that is really the integer 42 turns a data race into a wild pointer, and the garbage collector will follow it too.</p>
<p>The fix is to make the 16-byte access one indivisible step. How expensive that is depends entirely on the CPU. Step through what the same field read becomes on each target:</p>
${widget("frames", { id: "atomic-lower" })}
${bridge(`<p>A torn read is a non-atomic multi-key write. You update <code>type</code> and <code>data</code> as two separate writes to a store with no transaction, and a concurrent reader observes one new and one old. The fix is the same in both worlds: make the pair change as one indivisible unit.</p>`)}

<h2>2. The precise version</h2>
${table([
  ["Term", "Meaning"],
  ["<b>Atomic operation</b>", "An operation no other thread can observe half-done. It happened entirely or not at all."],
  ["<b>Data race</b>", "Two threads access the same memory at the same time, at least one writes, and nothing coordinates them."],
  ["<b>Torn read</b>", "A read that returns part of an old value and part of a new one."],
  ["<b>Alignment</b>", "A requirement that an address be divisible by some number. A 16-byte-aligned slot starts at an address divisible by 16."],
  ["<b>Cache line</b>", "The unit in which CPU cores share memory, usually 64 bytes. An aligned 16-byte slot never straddles two of them."],
  ["<b>Compare-and-swap</b>", "An atomic instruction: write a new value only if the location still holds an expected old value, and report which happened."],
  ["<b><code>cmpxchg16b</code></b>", "The x86-64 compare-and-swap for 16 bytes. With the <code>lock</code> prefix it is atomic."],
  ["<b>Exclusive pair</b> (<code>ldaxp</code> / <code>stxp</code>)", "The portable arm64 method: load two words while marking the address as watched, then store, which fails if another core wrote there in between. Used in a retry loop."],
  ["<b>LSE2</b>", "An arm64 extension. It guarantees that an ordinary load-pair or store-pair on a 16-byte-aligned address is atomic."],
  ["<b>AVX</b>", "An x86-64 extension with 16-byte vector registers. An aligned vector move reads or writes 16 bytes in one instruction."],
  ["<b>Memory barrier</b>", "An instruction (<code>dmb</code> on arm64, <code>mfence</code> on x86-64) that forces earlier memory operations to complete before later ones."],
  ["<b>Memory ordering</b>", "What a thread may assume about <em>other</em> memory after it has seen one atomic write. Separate from atomicity."],
])}
<p>Cranelift IR has atomic instructions: <code>atomic_load.i128</code> and <code>atomic_store.i128</code> read or write all 128 bits as a unit. BAML uses them for every slot another thread could reach, and plain loads and stores everywhere else:</p>
${table([
  ["Location", "Can another thread see it?", "Access used"],
  ["Object fields, array and tuple slots, closure cells, globals", "Yes", "128-bit atomic"],
  ["Locals in registers and stack slots", "No, a stack belongs to one task", "plain"],
  ["Unboxed <code>int</code> / <code>float</code> locals", "No, and they are 8 bytes anyway", "plain"],
  ["Fields of an object that was bump-allocated a moment ago, while it is being filled in", "No, its address has not been stored anywhere yet", "plain: two 8-byte stores"],
])}
<p>CPUs are built around 8-byte atomic operations. Sixteen bytes is an awkward size, and each architecture offers something different:</p>
${table([
  ["CPU", "Portable way", "Cost", "Better way, when available"],
  ["x86-64", "<code>lock cmpxchg16b</code>: compare-and-swap 16 bytes", "Slow. It locks the cache line, and even a <em>read</em> has to be phrased as a swap. A store is a retry loop.", "With AVX, one aligned 16-byte vector move (<code>vmovdqa</code>) reads or writes the slot in a single instruction."],
  ["arm64", "<code>ldaxp</code> / <code>stxp</code>: load a pair exclusively, try to store, retry if someone interfered", "A loop of several instructions per access", "With the LSE2 extension, an ordinary load-pair (<code>ldp</code>) or store-pair (<code>stp</code>) on a 16-byte-aligned address is guaranteed atomic."],
])}
<p>Both better ways rely on alignment. That is why <code>Value</code> is declared <code>align(16)</code> and every heap allocation is rounded up to a multiple of 16 bytes.</p>
<p>Stock Cranelift knows only the portable column, and it has only one strength of atomic. The repository vendors <code>cranelift-codegen</code> 0.138 under <code>vendor/</code> with three patches, listed in <code>vendor/cranelift-codegen/PATCHES.md</code> and wired in with <code>[patch.crates-io]</code>:</p>
${table([
  ["Patch", "What it adds", "Why"],
  ["1. A <code>relaxed</code> flag on memory operations", "A way for BAML to say \"atomic, but without the strongest ordering\"", "Upstream atomics are always sequentially consistent, which costs full memory barriers on every access."],
  ["2. arm64 LSE2 rules", "Lower 128-bit atomic load and store to <code>ldp</code> / <code>stp</code> when <code>has_lse2</code> is set", "Replaces a retry loop with one instruction on Apple Silicon."],
  ["3. x86-64 AVX rules", "Lower them to aligned <code>vmovdqa</code> when <code>has_avx</code> is set", "A read no longer needs a locked compare-and-swap."],
])}
<h3>What "relaxed" means</h3>
<p>Atomicity and ordering are separate guarantees. Atomic means no torn values. Ordering is about what a thread may assume regarding other memory once it has seen a write.</p>
<ul>
  <li><b>Sequentially consistent</b> (the upstream default): all threads agree on one global order of all atomic operations. Easy to reason about and expensive, because the CPU must flush its pending writes around each one.</li>
  <li><b>Relaxed, as BAML uses it</b>: no torn values, plus one promise called <em>safe publication</em>. If you can see a pointer to an object, you can also see the object's initialised contents.</li>
</ul>
<p>That one promise is all a memory-safe language needs. A reader may see a field's old value or its new value, which is the ordinary meaning of a race, but it never sees a broken value and never follows a pointer to an object whose fields have not arrived yet.</p>

<h2>3. Real code</h2>
<p><b>Example 1: the two helpers every shared access goes through.</b> Both pass <code>with_relaxed(true)</code>, the flag from patch 1. The store ends by marking a card, which is the write barrier from the next page.</p>
${code("crates/baml_cranelift/src/lower.rs", `
pub(super) fn load_value_atomic(&mut self, base: ir::Value, byte_offset: i32) -> GcVal {
    let addr = if byte_offset == 0 {
        base
    } else {
        self.builder.ins().iadd_imm_s(base, i64::from(byte_offset))
    };
    let val = self.builder.ins().atomic_load(
        types::I128,
        MemFlagsData::trusted().with_relaxed(true),
        addr,
    );
    GcVal::from_tracked(self.builder, val)
}

pub(super) fn store_value_atomic(&mut self, base: ir::Value, byte_offset: i32, val: GcVal) {
    ...
    self.builder.ins().atomic_store(
        MemFlagsData::trusted().with_relaxed(true),
        val.0,
        addr,
    );
    self.emit_card_mark(addr);
}`)}
<p><b>Example 2: a field read uses the atomic helper.</b> This is the lowering of <code>user.name</code>. <code>Place::Local</code>, two lines above it, reads a Cranelift variable and touches no memory.</p>
${code("crates/baml_cranelift/src/lower.rs (read_place)", `
Place::Local(l) => Ok(self.read_local_boxed(*l)),
...
Place::Field { base, field } => {
    let base_val = self.read_place(base, unwind)?;
    let off = self.compute_field_byte_offset(base_val, base, *field);
    Ok(self.no_safepoint(|ns| {
        let (_, base_ptr) = ns.unpack_val(base_val);
        let field_addr = ns.ins().iadd(base_ptr, off);
        ns.load_value_atomic(field_addr, 0)
    }))
}`)}
<p><b>Example 3: the plain version, for memory no other thread can reach.</b> Values passed to the runtime through a stack buffer are read back with two ordinary 8-byte loads. This is the torn-read-prone sequence from the picture, used only where it is safe.</p>
${code("crates/baml_cranelift/src/lower.rs", `
pub(super) fn load_value_at(
    builder: &mut FunctionBuilder<'_>,
    base: ir::Value,
    byte_offset: i32,
) -> GcVal {
    let mem = MemFlagsData::trusted();
    let h = builder.ins().load(
        types::I64,
        mem,
        base,
        byte_offset + i32::try_from(VALUE_HEADER_OFFSET).unwrap(),
    );
    let p = builder.ins().load(
        types::I64,
        mem,
        base,
        byte_offset + i32::try_from(VALUE_PAYLOAD_OFFSET).unwrap(),
    );
    pack_val(builder, h, p)
}`)}
<p><b>Example 4: choosing the hardware feature per target.</b> BAML turns on only what every machine of that kind is guaranteed to have. The comments are from the source.</p>
${code("crates/baml_cranelift/src/codegen.rs (build_isa, abridged)", `
// Enable \`FEAT_LSE2\` single-copy 128-bit atomic \`ldp\`/\`stp\` ONLY on
// Apple Silicon Darwin/macOS (guaranteed by Apple's arm64 ABI). All
// other AArch64 targets (e.g. \`aarch64-unknown-linux-gnu\`) default to
// portable \`has_lse2 = false\` regardless of the build host ...
let enable_lse2 = matches!(
    triple.operating_system,
    OperatingSystem::Darwin(_) | OperatingSystem::MacOSX(_)
);
isa_builder.set("has_lse2", if enable_lse2 { "true" } else { "false" })...
...
if matches!(triple.architecture, Architecture::X86_64) {
    isa_builder.set("has_cmpxchg16b", "true")...
    isa_builder.set("has_avx", "false")...
}`)}
${table([
  ["Target", "Setting", "A relaxed field read becomes"],
  ["arm64 macOS", "<code>has_lse2 = true</code>", "one <code>ldp</code>"],
  ["arm64 Linux", "<code>has_lse2 = false</code>", "an exclusive-pair retry loop"],
  ["x86-64, default", "<code>has_cmpxchg16b = true</code>, <code>has_avx = false</code>", "<code>lock cmpxchg16b</code>"],
  ["x86-64, opt-in", "<code>has_avx = true</code>", "<code>vmovdqa</code> and two moves"],
])}
<p><b>Example 5: the patched rule.</b> This is what patch 2 added to Cranelift's arm64 rule file. Rule 3 needs both LSE2 and the relaxed flag. Rule 2 needs LSE2 only and keeps full ordering. Rule 1 is upstream's fallback.</p>
${code("vendor/cranelift-codegen/src/isa/aarch64/lower.isle", `
;; Lower relaxed 128-bit \`atomic_load\` with FEAT_LSE2 single-copy atomic bare \`ldp\` (0 fences)
(rule 3 (lower (and (use_lse2)
                    (atomic_load $I128 (little_or_native_endian flags) addr)))
      (if-let true (mem_flags_relaxed flags))
      (load_acquire_128_lse2 flags addr true))
;; Lower SeqCst 128-bit \`atomic_load\` with FEAT_LSE2 single-copy atomic \`dmb ish ; ldp ; dmb ishld\`
(rule 2 (lower (and (use_lse2)
                    (atomic_load $I128 (little_or_native_endian flags) addr)))
      (load_acquire_128_lse2 flags addr false))
;; Lower 128-bit \`atomic_load\` through a special case
(rule 1 (lower (atomic_load $I128 (little_or_native_endian flags) addr))
      (load_acquire_128 flags addr))`)}
<p>And what those rules emit, as the patch notes describe it:</p>
${code("vendor/cranelift-codegen/PATCHES.md (Patch 2, excerpt)", `
- \`LoadAcquire128Lse2\`:
  - \`relaxed == true\`: optional trap, bare \`ldp rt1, rt2, [rn]\` (0 fences;
    ARMv8 address-dependency orders dependent dereferences).
  - \`relaxed == false\`: \`dmb ish\`, optional trap, \`ldp rt1, rt2, [rn]\`,
    \`dmb ishld\` (full \`SeqCst\` ...).
- \`StoreRelease128Lse2\`:
  - \`relaxed == true\`: \`dmb ishst\`, optional trap, \`stp rt1, rt2, [rn]\`
    (Store-Store publication barrier, 0 full \`dmb ish\`, 0 trailing barrier).`)}
${code("what a relaxed field access becomes on Apple Silicon (simplified from PATCHES.md)", `
; load:   one instruction, no barriers
ldp   x1, x2, [x0]          ; header and payload together

; store:  one barrier so earlier writes (the object's fields) land first
dmb   ishst
stp   x1, x2, [x0]`)}
<p><b>Example 6: the test that pins the split down.</b> A test in <code>baml_cranelift</code> compiles a small program for each target, asks for the IR as text, and counts.</p>
${code("crates/baml_cranelift/src/lib.rs (test, abridged)", `
// Inspect emitted CLIF: shared heap fields, cells, tuple slots, and globals
// MUST use \`atomic_load.i128\` / \`atomic_store\` (128-bit), while stack slots MUST
// stay plain non-atomic loads/stores.
let clif = native.clif.as_deref().expect("CLIF emitted");
let atomic_loads = clif.matches("atomic_load.i128").count();
...
assert!(
    atomic_loads >= 4,
    "expected >= 4 \`atomic_load.i128\` (field, cell, tuple, global) for {triple}, got {atomic_loads}\\n{clif}"
);`)}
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
          explain: "A task's stack is private to it, so no other thread can observe the access. Everything on the shared heap or in globals is assumed visible to others.",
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
<h2>1. The picture</h2>
<p>Your function is running on a worker thread. It executes three lines: it creates a <code>User</code>, stores it into a cache object, and awaits a network call. How many times did the CPU leave the machine code that was generated from your program and enter the prebuilt Rust runtime?</p>
<p>Usually once, for the network call. The allocation and the store were handled by a few instructions that the compiler placed directly in your function. That is the design rule of the whole backend: <b>inline the fast path, call for the slow path.</b> The <b>fast path</b> is what happens in the common case. The <b>slow path</b> is everything else. <b>Inline</b> means the instructions are emitted into your function's body, with no call.</p>
${fig(layers([
  { t: "Your program", s: "machine code Cranelift generated from MIR (module.o)", tone: "accent" },
  { t: "The import table", s: "~127 functions named baml_rt_*: alloc, await, yield, throw, string concat, …", tone: "warn" },
  { t: "Runtime library", s: "Rust, compiled ahead of time: collector, scheduler, I/O, built-ins (libbex2_runtime.a)" },
  { t: "Operating system", s: "threads, memory mapping, epoll / kqueue, sockets" },
]), "Generated code only reaches the runtime through the import table. That narrow waist is what makes a second backend possible.")}
<p>Follow one allocation across the boundary and back:</p>
${widget("frames", { id: "aot" })}
<p>One refinement the animation leaves out: when an object was bump-allocated a moment ago, the stores that fill in its fields skip the write barrier, because card bytes covering the nursery are always dirty. The barrier runs on stores into objects that already exist. Step through one of those:</p>
${widget("frames", { id: "barrier" })}
<p>The third piece of inline code follows every call that can throw:</p>
${widget("frames", { id: "throw-check" })}

<h2>2. The precise version</h2>
${table([
  ["Operation", "Inline in generated code", "Runtime call when…"],
  ["Allocate an object", "bump the worker's cursor", "the buffer is full, the object is over 8 KiB, or its class has a finalizer"],
  ["<code>await</code> a future", "load its state; if ready, load the value", "not ready: suspend the task"],
  ["Store a reference in an object", "the store and the write barrier", "never"],
  ["Function entry", "one compare of the frame pointer against the stack limit", "the stack is nearly exhausted, or the runtime asked this thread to pause"],
  ["Loop back edge", "one sign test of the stack limit", "the runtime asked this thread to pause"],
  ["Call that may throw", "check the exception flag afterwards", "raising the error"],
])}
<p>All of these inline sequences read or write fields of one struct, the <b>worker</b>, through the pinned register. The struct is defined in Rust and compiled into the runtime, but generated code knows the byte offset of each field. These are the real offsets:</p>
${table([
  ["Offset", "Field", "Used inline by"],
  ["0", "<code>tlab_bump</code> (allocation cursor)", "allocation"],
  ["8", "<code>tlab_limit</code>", "allocation"],
  ["16", "<code>stack_limit</code>", "function entry check, loop poll"],
  ["24", "<code>anchor_head</code>", "runtime-call wrappers, for the collector's stack walk"],
  ["32", "<code>card_table_bias</code>", "write barrier"],
  ["64", "<code>thrown_value</code>", "error handling"],
  ["80", "<code>thrown_context</code>", "error handling"],
  ["96", "<code>has_exception</code>", "the check after each call"],
])}
<p>Three more terms the code below uses:</p>
<ul>
  <li>A <b>cold block</b> is a block the compiler marks as rarely executed. Cranelift places it away from the hot path so the common case runs straight through.</li>
  <li>A <b>back edge</b> is the jump from the end of a loop body back to its start.</li>
  <li>An <b>anchor stub</b> is a small generated wrapper around a runtime function. Before calling into Rust it records the stack pointer, return address, and frame pointer of your function in the worker, so that if a collection starts inside the runtime, the collector knows where the generated frames begin and never has to interpret Rust frames. Most <code>baml_rt_*</code> calls go through one. The task-switching stubs do not.</li>
</ul>

<h2>3. Real code: five inline sequences</h2>
<p>Each example shows the Rust code in the compiler that emits the sequence, then a simplified picture of the arm64 instructions it produces. The assembly was written by hand for illustration. The offsets in it are the real ones from the table above.</p>
<p><b>Example 1: the allocation fast path.</b> Load cursor and limit, compare, bump. The slow block is the call to <code>baml_rt_alloc</code>.</p>
${code("crates/baml_cranelift/src/lower.rs (lower_aggregate, abridged)", `
let cur_ptr = self.builder.ins().load(
    types::I64, mem, m,
    i32::try_from(OS_WORKER_ALLOCATION_CURSOR_OFFSET).unwrap(),
);
let limit_ptr = self.builder.ins().load(
    types::I64, mem, m,
    i32::try_from(OS_WORKER_ALLOCATION_LIMIT_OFFSET).unwrap(),
);
...
let rem = self.builder.ins().isub(limit_ptr, cur_ptr);
let fits = self.builder.ins().icmp(
    IntCC::UnsignedGreaterThanOrEqual,
    rem,
    alloc_sz_val,
);
...
self.builder.set_cold_block(slow_bb);
...
self.builder.ins().brif(fits, fast_bb, &[], slow_bb, &[]);

self.builder.switch_to_block(fast_bb);
let next_ptr = self.builder.ins().iadd(cur_ptr, alloc_sz_val);
self.builder.ins().store(
    mem, next_ptr, m,
    i32::try_from(OS_WORKER_ALLOCATION_CURSOR_OFFSET).unwrap(),
);
self.builder.ins().jump(done_bb, &[cur_ptr.into()]);

self.builder.switch_to_block(slow_bb);
let slow_ptr = self.call_rt_scalar(
    self.symbols.runtime.alloc.call_target(),
    &[RtArg::Mutator, RtArg::Raw(alloc_sz_val)],
);`)}
${code("the instructions this produces for a 64-byte object (arm64, simplified)", `
ldr   x9,  [x21, #0]        ; cursor
ldr   x10, [x21, #8]        ; limit
sub   x10, x10, x9          ; room left
cmp   x10, #64
b.lo  slow                  ; not enough: cold block
add   x11, x9, #64
str   x11, [x21, #0]        ; cursor += 64
; x9 is the new object
...
slow:
mov   x0, x21
mov   x1, #64
bl    baml_rt_alloc`)}
<p>The compiler picks the runtime call instead of this sequence in four cases, and the condition is one line:</p>
${code("crates/baml_cranelift/src/lower.rs", `
let alloc = if *finalizable
    || has_cleanup
    || alloc_size > LARGE_OBJECT_THRESHOLD
    || self.profile == RuntimeProfile::Checked
{
    let val = self.call_rt_out(
        self.symbols.runtime.alloc_instance.call_target(),
        &[RtArg::Mutator, RtArg::Raw(class_ptr)],
    );`)}
<p><b>Example 2: the write barrier.</b> Find the card byte for the slot that was written, read it, and write it only if it is not already dirty. Dirty is the value 0.</p>
${code("crates/baml_cranelift/src/lower.rs (emit_card_mark, abridged)", `
let ct_bias = self.builder.ins().load(
    types::I64, mem, m,
    i32::try_from(OS_WORKER_CARD_TABLE_BIAS_OFFSET).unwrap(),
);
let card_idx = self
    .builder
    .ins()
    .ushr_imm_s(slot_addr, i64::try_from(CARD_SHIFT).unwrap());
let card_ptr = self.builder.ins().iadd(ct_bias, card_idx);
let cur = self.builder.ins().load(types::I8, mem, card_ptr, 0);
let is_dirty = self.builder.ins().icmp_imm_s(IntCC::Equal, cur, 0);

let dirty_bb = self.builder.create_block();
let done_bb = self.builder.create_block();
self.builder.set_cold_block(dirty_bb);
self.builder
    .ins()
    .brif(is_dirty, done_bb, &[], dirty_bb, &[]);

self.builder.switch_to_block(dirty_bb);
let zero = self.builder.ins().iconst(types::I8, 0);
self.builder.ins().store(mem, zero, card_ptr, 0);
self.builder.ins().jump(done_bb, &[]);`)}
${code("the instructions this produces (arm64, simplified)", `
ldr   x9,  [x21, #32]       ; card_table_bias
lsr   x10, x0, #9           ; slot address / 512
ldrb  w11, [x9, x10]        ; the card byte
cbz   w11, done             ; already dirty
strb  wzr, [x9, x10]        ; cold: mark dirty
done:`)}
<p>The runtime has the same logic in Rust, for stores that the runtime itself performs. Both sides must agree on the shift and the encoding, so the constants live in a shared crate:</p>
${code("crates/bex2_heap_types/src/lib.rs", `
pub unsafe fn dirty_card_atomic(card_table_bias: *mut u8, addr: usize) {
    let ptr = card_table_bias.wrapping_add(addr >> CARD_SHIFT);
    // SAFETY: caller guarantees \`ptr\` points to a committed card-table byte.
    let atom = unsafe { ::core::sync::atomic::AtomicU8::from_ptr(ptr) };
    if atom.load(::core::sync::atomic::Ordering::Relaxed) != CARD_DIRTY {
        atom.store(CARD_DIRTY, ::core::sync::atomic::Ordering::Relaxed);
    }
}`)}
<p><b>Example 3: the check after a call.</b></p>
${code("crates/baml_cranelift/src/lower.rs (emit_exception_check)", `
let exc_off = i32::try_from(OS_WORKER_HAS_EXCEPTION_OFFSET).unwrap();
let m = self.mutator();
let has_exc = self.builder.ins().load(types::I64, mem, m, exc_off);
let is_exc = self.builder.ins().icmp_imm_s(IntCC::NotEqual, has_exc, 0);

let exc_bb = self.builder.create_block();
let cont_bb = self.builder.create_block();
self.builder.set_cold_block(exc_bb);
self.builder.ins().brif(is_exc, exc_bb, &[], cont_bb, &[]);

self.builder.switch_to_block(exc_bb);
self.emit_unwind_transfer(unwind_block);`)}
${code("the instructions this produces (arm64, simplified)", `
bl    parse_user
ldr   x9, [x21, #96]        ; has_exception
cbnz  x9, on_error          ; cold block
...`)}
<p><b>Example 4: the loop poll.</b> The runtime stops a thread by writing <code>usize::MAX</code> into its <code>stack_limit</code>. That value has its top bit set, and no real stack address does. So the loop poll does not compare anything. It tests one bit. The compiler adds the poll to every loop back edge, including loops that contain calls, because a called function may itself be a small leaf with no check of its own.</p>
${code("crates/baml_cranelift/src/lower.rs (emit_backedge_safepoint_poll, abridged)", `
let limit = self.builder.ins().load(
    types::I64, mem, w,
    i32::try_from(OS_WORKER_STACK_LIMIT_OFFSET).unwrap(),
);
let poisoned = self
    .builder
    .ins()
    .icmp_imm_s(IntCC::SignedLessThan, limit, 0);
...
self.builder.set_cold_block(poll_bb);
self.builder
    .ins()
    .brif(poisoned, poll_bb, &[], cont_bb, &[]);

self.builder.switch_to_block(poll_bb);
let should_yield = self.call_rt_scalar(
    self.symbols.runtime.safepoint_poll.call_target(),
    &[RtArg::Mutator],
);
...
self.builder.switch_to_block(yield_bb);
self.call_rt_void(self.symbols.runtime.yield_task.call_target(), &[]);`)}
${code("the instructions this produces (arm64, simplified)", `
loop_bottom:
ldr   x9, [x21, #16]        ; stack_limit
tbnz  x9, #63, poll         ; top bit set: the runtime wants us
b     loop_top
poll:                       ; cold
mov   x0, x21
bl    baml_rt_safepoint_poll
cbz   w0, loop_top          ; 0: carry on
bl    baml_rt_yield         ; 1: give up the worker
b     loop_top`)}
<p><b>Example 5: the function-entry check.</b> Same field, different test. It compares the frame pointer with the limit, so it catches both a nearly full stack and the poisoned value. The runtime function it calls tells the two apart.</p>
${code("crates/baml_cranelift/src/lower.rs (emit_prologue_safepoint_check, abridged)", `
let fp = self.builder.ins().get_frame_pointer(types::I64);
let tripped = self.builder.ins().icmp(IntCC::UnsignedLessThan, fp, limit);
...
self.builder.switch_to_block(slow_bb);
let should_yield = self.call_rt_scalar(
    self.symbols.runtime.safepoint_or_overflow.call_target(),
    &[RtArg::Mutator],
);
self.emit_exception_check(None);`)}
<p>The entry check is left out only for functions that contain no call and no loop. Such a function cannot recurse or run for long. The exception check after the runtime call is there because a real overflow is reported as a thrown <code>StackOverflow</code> panic, through the same <code>has_exception</code> mechanism as any other error.</p>
<h3>What keeps the two sides in agreement</h3>
<p>Generated code hard-codes the offsets 0, 8, 16, 32, 96. The runtime's Rust struct must have its fields at exactly those offsets, or every program crashes. The repository states the offsets once, in a crate both sides depend on, and makes the Rust compiler refuse to build if the struct drifts:</p>
${code("crates/bex2_abi/src/worker.rs", `
const _: () = assert!(OS_WORKER_ALLOCATION_CURSOR_OFFSET == 0);
const _: () = assert!(OS_WORKER_ALLOCATION_LIMIT_OFFSET == 8);
const _: () = assert!(OS_WORKER_STACK_LIMIT_OFFSET == 16);
const _: () = assert!(OS_WORKER_ANCHOR_HEAD_OFFSET == 24);
...
const _: () = assert!(OS_WORKER_CARD_TABLE_BIAS_OFFSET == 32);
...
const _: () = assert!(OS_WORKER_THROWN_VALUE_OFFSET == 64);
const _: () = assert!(OS_WORKER_THROWN_CONTEXT_OFFSET == 80);
const _: () = assert!(OS_WORKER_HAS_EXCEPTION_OFFSET == 96);`)}
<h2>Sort these</h2>
${widget("classify", { id: "when" })}
${bridge(`<p>The import table is an API contract between two independently built components, with all the usual consequences: both sides must agree on struct layouts and field offsets, and a change on one side without the other is a crash. The repository keeps those layouts in shared crates (<code>bex2_abi</code>, <code>bex2_heap_types</code>) that both the compiler and the runtime depend on. The fast-path and slow-path split is a client-side cache in front of a remote call: answer locally when you can, and pay for the round trip only on a miss.</p>`)}
${quiz("fast-slow")}
${quiz("card-check")}
${quiz("contract")}`,
      quizzes: {
        "fast-slow": {
          type: "mc",
          q: "Why does the compiler emit the allocation fast path inline instead of always calling <code>baml_rt_alloc</code>?",
          options: ["Calls are impossible from generated code", "The common case is a few instructions; a call would cost more than the work itself", "To make the binary smaller", "Because the runtime does not know how to allocate"],
          answer: 1,
          explain: "Inlining it makes binaries slightly larger, and it is worth it: saving and restoring registers around a call would dominate a three-instruction bump.",
        },
        "card-check": {
          type: "mc",
          q: "The write barrier reads the card byte and only writes it if it is not already dirty. Why not write it unconditionally, which is one instruction fewer?",
          options: ["Writing a byte can fail", "An unconditional write makes every core that touches the same cache line reload it, even when the value did not change", "The collector counts the writes", "Because cards are read-only most of the time"],
          answer: 1,
          explain: "Many threads store into objects whose cards share cache lines. A read leaves the line shared. A write takes it exclusively, which forces the other cores to fetch it again. Skipping redundant writes avoids that traffic, and for young objects the card is always already dirty.",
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
<h2>1. The picture</h2>
<p>Your program is a server loop. Each request builds a few hundred small objects: a parsed body, some strings, a response. When the request is done, nothing refers to them any more. After a few thousand requests the program has allocated 16 MiB of objects, almost all of them dead, and the region new objects come from is full. What happens now?</p>
<p>Something has to work out which objects the program can still reach, keep those, and make the rest of the memory usable again. That something is the <b>garbage collector</b>, part of the runtime library linked into your binary. It runs on your program's own threads, at moments the runtime chooses.</p>
<h3>Which objects are alive</h3>
<p>An object is alive if the program can still get to it. The starting points are the <b>roots</b>: local variables on every task's stack, and globals. Anything reachable from a root by following references is alive. Everything else is garbage, even if garbage objects still point at each other.</p>
${widget("gc")}
<h3>Where objects live</h3>
<p>BAML's heap is one reserved range of addresses divided into three regions, plus a side table. New objects start on the left and move right if they survive.</p>
${fig(HEAP_LAYOUT, "The three regions of the heap and the card table that covers them. Sizes are not to scale.")}
<h3>Allocating: the part that runs millions of times</h3>
<p>Before anything is collected, something has to be allocated. In BAML that is an addition:</p>
${widget("frames", { id: "tlab" })}
<h3>A minor collection: only the nursery</h3>
<p>When the nursery is full, the collector looks only at the nursery. The catch is that an old object may point at a young one, and the collector must not miss that pointer. The card table is how it finds such pointers without reading the whole old generation.</p>
${widget("frames", { id: "minor" })}
<p>The animation shows a survivor going straight to the old generation. The real policy has one more step, drawn in the heap figure above: an object that survives its first minor collection is copied into the other half of the nursery. Only if it survives a second one is it promoted. This gives an object that was allocated a moment before the collection a second chance to die young. A card stays dirty after a minor collection if the object it covers still points into the nursery.</p>
<h3>A major collection: the old generation</h3>
<p>Objects that were promoted eventually die too. The old generation is not copied wholesale. It is marked and swept in place, one block at a time:</p>
${widget("frames", { id: "major" })}

<h2>2. The precise version</h2>
<p>The first line of <code>crates/bex2_heap/src/lib.rs</code> describes the crate as a "Shared STW Generational Immix (<code>GenImmix</code>) + Large Object Space (LOS) + 512-byte Conditional Card Table garbage-collected heap". Each word in that sentence is a term from this table.</p>
${table([
  ["Term", "Meaning"],
  ["<b>Tracing collector</b>", "A collector that finds live objects by following references from the roots. The alternative, reference counting, keeps a counter in each object."],
  ["<b>Root</b>", "A reference the program holds directly: in a stack slot, a register, or a global."],
  ["<b>Stop the world</b> (STW)", "Every thread that runs BAML code is paused while the collector works. Nothing can change the object graph under it."],
  ["<b>Safepoint</b>", "A point in generated code where a thread can be paused and the collector knows where every reference in its frames is. In BAML: call sites."],
  ["<b>Stack map</b>", "A table the compiler writes into the binary. For each call site it lists which stack slots hold references at that moment."],
  ["<b>Precise</b>", "The collector knows exactly which words are references. It never guesses from bit patterns."],
  ["<b>Generational</b>", "Objects are grouped by age, and young objects are collected far more often than old ones, because most objects die young."],
  ["<b>Nursery</b>", "The region where objects are created. Two equal halves; one is in use at a time."],
  ["<b>Minor collection</b>", "Collects only the nursery, by copying survivors out of it."],
  ["<b>Major collection</b>", "Collects everything: nursery, old generation, and large-object space."],
  ["<b>TLAB</b>", "Thread-local allocation buffer. A chunk of the nursery that one worker thread owns, so it can allocate without coordinating with other threads."],
  ["<b>Bump allocation</b>", "Allocating by adding the object's size to a cursor. Possible whenever free memory is one contiguous run."],
  ["<b>Promotion</b>", "Moving an object from the nursery to the old generation."],
  ["<b>Immix</b>", "A design for the old generation: memory is cut into <b>blocks</b>, blocks into <b>lines</b>. Liveness is recorded per line. Free runs of lines are reused by bump allocation."],
  ["<b>Card table</b>", "One byte per 512 bytes of heap. A dirty byte means some slot in that region was written since the collector last looked."],
  ["<b>Write barrier</b>", "A few instructions the compiler adds to every reference store. In BAML it marks the card of the slot that was written."],
  ["<b>Large-object space</b> (LOS)", "A separate region for objects over 8 KiB. They are allocated in whole pages and never moved, because copying them would cost too much."],
  ["<b>Finalizer</b>", "A method the runtime must call when an object dies. In BAML, a class's <code>cleanup</code>."],
])}
<p>The numbers, as constants in the source:</p>
${table([
  ["Constant", "Value", "File"],
  ["<code>INITIAL_SPACE_SIZE</code> (one nursery half)", "16 MiB", "<code>bex2_heap/src/heap.rs</code>"],
  ["<code>DEFAULT_TLAB_SIZE</code>", "64 KiB (between 16 and 256 KiB)", "<code>bex2_heap/src/heap.rs</code>"],
  ["<code>NURSERY_PROMOTION_MINOR_CYCLES</code>", "2", "<code>bex2_heap/src/heap.rs</code>"],
  ["<code>IMMIX_BLOCK_SIZE</code>", "32 KiB", "<code>bex2_heap/src/immix.rs</code>"],
  ["<code>IMMIX_LINE_SIZE</code>", "128 bytes", "<code>bex2_heap/src/immix.rs</code>"],
  ["<code>DEFRAG_LIVE_THRESHOLD</code>", "a quarter of a block", "<code>bex2_heap/src/immix.rs</code>"],
  ["<code>CARD_SIZE</code>", "512 bytes", "<code>bex2_heap/src/card_table.rs</code>"],
  ["<code>LARGE_OBJECT_THRESHOLD</code>", "8 KiB", "<code>bex2_heap/src/large_object_space.rs</code>"],
])}
<p>And the two kinds of collection side by side:</p>
${table([
  ["", "Minor", "Major"],
  ["Triggered by", "the nursery running out", "old-generation or large-object growth passing a threshold after a minor collection, or the old generation running low on blocks"],
  ["Looks at", "roots, dirty cards, and the nursery", "everything"],
  ["Survivors", "copied: to the other nursery half the first time, to the old generation the second", "nursery survivors are promoted; old objects stay where they are unless their block is defragmented"],
  ["Cost depends on", "how much survived", "how much is alive in the whole heap"],
])}
<p>Setting the environment variable <code>BAML_GC_STATS=1</code> makes the runtime print one line per collection, with the kind, live sizes, cards scanned, and pause time.</p>
<h3>How compiled code tells the collector where the roots are</h3>
<p>In a VM, the interpreter knows where every value is. In native code, a stack frame is raw bytes. A reference and an integer that happens to look like an address are indistinguishable.</p>
<p>The compiler solves this. Every 128-bit value in a function is registered with Cranelift as needing a stack map, and for every call site Cranelift records which stack slots hold such values at that moment. The tables are written into the binary under the symbol <code>baml_stack_maps</code>. During a collection the runtime walks each stack frame by frame, looks up each return address, and reads the roots from the table. Because survivors are moved, the same table is used to <em>update</em> the references on the stack, not only to read them.</p>
${note("key", "Safepoints", `<p>Stack maps exist only at call sites, so a thread can only be stopped for a collection at a call. This is why loops poll the stack limit on their back edge: the poll, when it fires, is a call into the runtime. A loop without it could run for a long time without reaching a safepoint, and every other thread would wait.</p>`)}

<h2>3. Real code</h2>
<p><b>Example 1: the fields allocation uses.</b> The first 48 bytes of every worker. The comment lists the offsets generated code reads.</p>
${code("crates/bex2_heap/src/safepoint.rs", `
/// Contains ONLY the hot fields touched directly by compiled fast paths:
/// - \`tlab_bump\` (+0): next free byte in the mutator's private Nursery TLAB
/// - \`tlab_limit\` (+8): exclusive end of the mutator's private Nursery TLAB
/// - \`stack_limit\` (+16): active fiber stack-overflow limit, or \`usize::MAX\` when STW is active
/// - \`anchor_head\` (+24): head of active C->BAML [\`AnchorSegment\`] linked list
/// - \`card_table_bias\` (+32): biased 512B card-table base (\`card = bias + (slot >> 9)\`)
/// ...
#[repr(C, align(16))]
pub struct MutatorHeader {
    pub tlab_bump: *mut u8,
    pub tlab_limit: *mut u8,
    pub stack_limit: AtomicUsize,
    pub anchor_head: *mut AnchorSegment,
    pub card_table_bias: *mut u8,
    pub _reserved: usize,
}`)}
<p>("Mutator" is the collector's name for a thread that runs your program, because from the collector's point of view its job is to mutate the object graph.)</p>
<p><b>Example 2: the slow path of allocation.</b> This is what <code>baml_rt_alloc</code> runs when the inline bump fails. The three numbered steps are the last three frames of the TLAB animation.</p>
${code("crates/bex2_heap/src/safepoint.rs (alloc_raw_with_noscan, abridged)", `
// Large Object Space (> 8 KiB): never enters Nursery, never copied!
if aligned > LARGE_OBJECT_THRESHOLD {
    ...
    return match self.heap.try_alloc_large_object(aligned, is_noscan) {
        Some(ptr) => ptr,
        None => {
            // Retry once after a full Major GC to reclaim dead LOS extents ...
            self.collect_major(0);
            ...
        }
    };
}
...
loop {
    ...
    // 1. Fast path: bump inside this mutator's private Nursery TLAB.
    let cur = self.header.tlab_bump as usize;
    let lim = self.header.tlab_limit as usize;
    if cur != 0 && cur.saturating_add(aligned) <= lim {
        let result = self.header.tlab_bump;
        unsafe {
            self.header.tlab_bump = result.add(aligned);
            ptr::write_bytes(result, 0, aligned);
        }
        return result;
    }

    // 2. Refill private Nursery TLAB via lock-free CAS on \`heap.bump\`.
    if self.refill_tlab(aligned) {
        continue;
    }

    // 3. Nursery exhausted: trigger fast Minor GC (escalates to Major only on Old pressure).
    self.collect_minor(aligned);
}`)}
<p>Step 2 is the only place two threads compete. <code>refill_tlab</code> calls this function, which is one compare-and-swap loop on the nursery's shared cursor:</p>
${code("crates/bex2_heap/src/heap.rs (try_carve_buffer, abridged)", `
let end = self.space_end.load(Ordering::Acquire);
let mut cur = self.bump.load(Ordering::Relaxed);
loop {
    let avail = end.saturating_sub(cur);
    if avail < min_bytes {
        return None;
    }
    let carve = desired_bytes.max(min_bytes).min(avail) & !(VALUE_ALIGN - 1);
    ...
    let next = cur + carve;
    match self
        .bump
        .compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Relaxed)
    {
        Ok(_) => return Some((cur as *mut u8, next as *mut u8)),
        Err(observed) => cur = observed,
    }
}`)}
<p>A <b>compare-and-swap</b> writes a new value only if the old value is still what the thread last read. If another thread got there first, the loop reads the new cursor and tries again.</p>
<p><b>Example 3: stopping the world.</b> The thread that needs a collection becomes the coordinator. It cannot interrupt the others. It changes one field in each of their worker structs and waits for them to notice. This is the other end of the stack-limit check from the Cranelift pages.</p>
${code("crates/bex2_heap/src/safepoint.rs (request_stop_the_world, abridged)", `
// 1. Poison every peer's \`stack_limit = usize::MAX\` so compiled prologues
// and loop backedges trap into the safepoint slow path.
for peer in &guard.mutators {
    if peer.identity != initiator_id {
        unsafe {
            (*peer.header)
                .stack_limit
                .store(usize::MAX, Ordering::SeqCst);
        }
    }
}

// 2. Pin \`IDLE\` / \`IN_NATIVE\` peers via CAS \`s -> s | STW_HOLD\` and wait
// for all \`RUNNING\` peers to reach \`AT_SAFEPOINT\`.
loop {
    ...
    if all_stopped {
        break;
    }
    guard = self.all_stopped_cv.wait(guard).unwrap();
}

// 3. ALL mutators are stopped or pinned! Build root sets and run Cheney GC.`)}
<p>A thread that is idle, or inside a runtime call that has declared itself "in native code", is not waited for. It holds no references the collector cannot see, so it is marked with a hold flag that makes it wait if it tries to come back before the collection ends.</p>
<p><b>Example 4: registering roots at compile time.</b> In the compiler, one extra call per variable is what makes the collector precise. A local of type int, float, or bool that is not captured by a closure is declared without it and costs the collector nothing.</p>
${code("crates/baml_cranelift/src/lower.rs (lower_body)", `
RuntimeTy::Int => LocalVar::Int(self.builder.declare_var(types::I64)),
RuntimeTy::Float => LocalVar::Float(self.builder.declare_var(types::F64)),
RuntimeTy::Bool => LocalVar::Bool(self.builder.declare_var(types::I64)),
_ => {
    let var = self.builder.declare_var(types::I128);
    self.builder.declare_var_needs_stack_map(var);
    LocalVar::Boxed(var)
}`)}
<p>The table Cranelift produces from those declarations is flattened into words, and the runtime decodes it at start-up into an array sorted by return address:</p>
${code("crates/bex2_heap/src/stack_maps.rs", `
/// Decoded stack-map table sorted by return address for binary-search lookup.
///
/// Binary table encoding (64-bit \`usize\` words):
/// \`[func_count, (func_addr, site_count, (ret_offset, slot_count, slot_0, ...)*)*]\`
/// where each \`slot_i\` is \`sp_offset | (STACK_MAP_VALUE if 16B Value)\`.
pub struct StackMaps {
    /// \`(return_address, first_offset_idx, slot_count)\`, sorted by \`return_address\`.
    sites: Vec<(usize, u32, u32)>,
    /// Flat array of encoded stack-frame slot offsets.
    offsets: Vec<u32>,
}`)}
<p><b>Example 5: marking a line.</b> The heart of the major collection. One bit per 16 bytes says "an object starting here is alive". One byte per 128-byte line says "something alive touches this line". The function returns <code>false</code> if the object was already marked, which is how the trace avoids visiting anything twice.</p>
${code("crates/bex2_heap/src/immix.rs", `
pub fn mark_object(&mut self, addr: usize, size: usize) -> bool {
    ...
    let g = (addr - self.start_addr) >> 4;
    let bit = 1u64 << (g & 63);
    let word = &mut self.mark_bitmap[g >> 6];
    if (*word & bit) != 0 {
        return false;
    }
    *word |= bit;
    let first_line = (addr - self.start_addr) >> IMMIX_LINE_SHIFT;
    let last_line = (addr + size - 1 - self.start_addr) >> IMMIX_LINE_SHIFT;
    for l in first_line..=last_line {
        self.line_mark_table[l] = 1;
    }
    ...
    true
}`)}
<p>After marking, each block is in one of these states:</p>
${code("crates/bex2_heap/src/immix.rs", `
pub enum BlockState {
    /// Empty and available in \`free_blocks\` (may have OS physical pages advised away).
    Free,
    /// Currently active bump block or in use holding promoted/live objects.
    InUse,
    /// Partially live with contiguous \`0\`-lines available in a pool's \`recyclable\` list.
    Recyclable,
    /// Full (zero free lines available until next Major GC).
    Full,
    /// Selected for opportunistic evacuation during Major GC defrag.
    Evacuating,
}`)}
<p><b>Example 6: the card table's design notes.</b> The module comment explains the three choices the write barrier on the previous page depends on.</p>
${code("crates/bex2_heap/src/card_table.rs", `
//! 512-byte flat conditional card table (\`dirty = 0x00\`, \`clean = 0xFF\`).
//!
//! - Uses \`HotSpot\`'s \`dirty = 0x00\` convention so ARM64 writes dirty cards with
//!   the zero register (\`strb wzr, [x_ct, x_idx]\`) without materializing an immediate.
//! - Uses .NET's conditional read-before-write (\`if card != 0x00 { card = 0x00 }\`)
//!   to eliminate cross-core MESI cache-line ping-pong on hot Old-Gen cards.
//! - Nursery card pages are pre-initialized to \`0x00\` and never scanned/cleared,
//!   so writes into Nursery objects hit \`cbz\` and NEVER execute a store!`)}
${bridge(`<p>Reachability from roots is what any reference-tracking system does: a container registry deciding which layers no tag refers to, or a log store deciding which segments no consumer offset still needs. A write barrier is a change-data-capture stream: record what was touched, so the next pass looks only there. A TLAB is a per-connection buffer leased from a shared pool, so the hot path takes no lock. Generations are a hot tier and a cold tier with different compaction schedules. Stopping the world by poisoning a field each thread polls is a cooperative shutdown flag.</p>`)}
${quiz("cycle")}
${quiz("stackmap")}
${quiz("tlab-why")}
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
        "tlab-why": {
          type: "mc",
          q: "Eight worker threads allocate constantly from one nursery. Why do they not need a lock, or even an atomic instruction, for a typical allocation?",
          options: ["The nursery is copied once per thread", "Each worker bumps a cursor inside a private chunk of the nursery; only handing out a new chunk touches shared state", "Allocation is done by a dedicated allocator thread", "Only one worker runs at a time"],
          answer: 1,
          explain: "The TLAB's cursor and limit live in the worker struct and only that worker changes them. The shared cursor is touched once per 64 KiB, with one compare-and-swap.",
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
<h2>1. The picture</h2>
<p>Your program handles a request by calling <code>fetch_user(42)</code>, which awaits an HTTP call that takes 200 ms. Ten thousand such requests are in flight. The machine has eight cores. Three questions follow. Where are the local variables of the ten thousand waiting functions? What is each of the eight cores doing in the meantime? And how does a waiting function get going again when its response arrives?</p>
<p>BAML's answers: every task has its own small stack, and a waiting task's locals stay on it. Eight <b>worker threads</b>, ordinary OS threads, each run one task at a time and pick another when the current one waits. Moving a worker from one task to another is done by changing the CPU's stack pointer.</p>
${fig(SCHED_LAYOUT, "Workers are OS threads. Each runs one task at a time, on that task's own stack. Tasks wait in queues until a worker picks them up.")}
<p>First, the two outcomes of an <code>await</code>:</p>
${widget("frames", { id: "await2" })}
<p>The pending case ended with "the task's registers are saved". This is that step, with the real register list:</p>
${widget("frames", { id: "ctxswitch" })}
<p>Finally, the queues. Spawn tasks, block a worker, and watch idle workers take work from busy ones:</p>
${widget("sched")}

<h2>2. The precise version</h2>
${table([
  ["Term", "Meaning"],
  ["<b>Task</b>", "One independently running piece of BAML code: the body of a <code>spawn</code>, or <code>main</code>. Not an OS thread."],
  ["<b>Coroutine</b>", "A function that can pause in the middle and continue later. A task is one."],
  ["<b>Stackful</b>", "Each coroutine has its own call stack, so it can pause at any depth of nested calls."],
  ["<b>Stackless</b>", "A coroutine is compiled into a state machine object. It can only pause at an <code>await</code> in its own body, and every caller on the way up must be a state machine too."],
  ["<b>Context switch</b>", "Saving the registers of what is running and loading the registers of something else. Between tasks this is done by the runtime in a few dozen instructions, without the OS."],
  ["<b>Callee-saved register</b>", "A register that a function must return unchanged. These are the only registers a context switch has to save, because the switch happens inside a function call."],
  ["<b>M:N scheduling</b>", "M tasks multiplexed onto N OS threads."],
  ["<b>Run queue</b>", "A list of tasks that are ready to run."],
  ["<b>Work stealing</b>", "Each worker has its own run queue. A worker with an empty queue takes tasks from another worker's queue."],
  ["<b>Deque</b>", "A double-ended queue. The owner uses one end, thieves use the other, so they rarely touch the same slot."],
  ["<b>Park</b>", "To stop running a task and leave it waiting for an event."],
  ["<b><code>epoll</code> / <code>kqueue</code></b>", "The Linux and macOS system calls for asking the kernel which of many sockets are ready to read or write."],
  ["<b>Preemption</b>", "Making a running task give up its worker so another can run."],
])}
<h3>Two ways to build async</h3>
${table([
  ["", "Stackless (state machines)", "Stackful (own stack per task)"],
  ["Used by", "JavaScript, Rust, C#", "Go, <b>BAML native</b>"],
  ["A suspended task is", "a heap object holding the locals that survive the <code>await</code>", "a whole stack, parked"],
  ["Function colour", "<code>async</code> functions are a different kind of function", "any function can suspend"],
  ["Cost to suspend", "return up through every caller", "switch the stack pointer"],
  ["Memory per task", "exactly what is needed", "a stack: 256 KiB reserved in BAML"],
])}
<p>Native BAML is stackful. The numbers:</p>
${table([
  ["What", "Value", "Where"],
  ["Stack of a spawned task", "256 KiB by default (<code>BAML_TASK_STACK_KB</code> overrides it)", "<code>bex2_scheduler/src/stack.rs</code>"],
  ["Stack of the root task", "8 MiB", "<code>bex2_scheduler/src/stack.rs</code>"],
  ["Stacks per memory-mapped arena", "256, so one 64 MiB mapping serves 256 tasks", "<code>bex2_scheduler/src/stack.rs</code>"],
  ["Worker threads", "number of cores, between 1 and 64 (<code>BAML_WORKERS</code> overrides it)", "<code>bex2_scheduler/src/scheduler.rs</code>"],
  ["Local run queue", "256 slots per worker", "<code>bex2_scheduler/src/deque.rs</code>"],
  ["Saved registers per parked task", "176 bytes on arm64, 80 on x86-64 Linux and macOS, 256 on Windows", "<code>bex2_scheduler/src/switch.rs</code>"],
  ["Time slice before preemption is requested", "10 ms, checked every 5 ms", "<code>bex2_scheduler/src/scheduler.rs</code>"],
])}
<p>A stack is assigned when a task first runs, not when it is spawned, and returned to a pool when the task finishes. 256 KiB is address space. The operating system backs only the pages a task has touched with real memory.</p>
<h3>Where a worker looks for its next task</h3>
<p>In this order, from <code>find_runnable</code>:</p>
<ol>
  <li>If the network poller has not been asked for a while, ask it (without blocking) which sockets became ready.</li>
  <li>A one-slot "run next" position on this worker.</li>
  <li>This worker's own deque.</li>
  <li>The global queue, where tasks woken from outside a worker thread arrive.</li>
  <li>The network poller again.</li>
  <li>Other workers' deques, starting from a random one, taking half of what the victim has.</li>
</ol>
<p>Every 61st pass the worker checks the global queue and the poller first, so a worker with a busy local queue cannot starve them. If all six come up empty, the worker thread goes to sleep, either inside the network poller or on a list of idle workers.</p>
<p>Timers live in per-worker heaps. Calls that really block the OS thread, such as file I/O and DNS lookups, run on a separate pool of threads (<code>bex2_blocking</code>) so they cannot stall a worker. There is no Tokio in this path. Tokio is available only as an opt-in bridge for standard-library crates that need it.</p>
<h3>Preemption</h3>
<p>A task that never awaits would hog its worker. A background thread wakes every 5 ms. If other work is waiting and some worker has been on the same task for 10 ms, it writes <code>usize::MAX</code> into that worker's <code>stack_limit</code>. The next function entry or loop back edge in the running task notices, calls into the runtime, and the task yields. This is the same field and the same check the garbage collector uses to stop the world.</p>

<h2>3. Real code</h2>
<p><b>Example 1: the await fast path, in the compiler.</b> One 8-byte atomic load of the future's state and one comparison. The value is read only on the ready branch. Everything else goes to the cold block.</p>
${code("crates/baml_cranelift/src/lower.rs (Terminator::Await, abridged)", `
// Inline fast path: acquire-load \`future.state\` and compare directly
// against \`FUTURE_READY\` (1). Pending futures (0 or aligned waiter
// pointers), \`FUTURE_ERROR\` (2), and \`FUTURE_CANCELLED\` (3) all take
// the cold \`baml_rt_await_slow\` path ...
let raw_state =
    ns.ins()
        .atomic_load(types::I64, MemFlagsData::trusted(), state_addr);
let is_ready = ns.ins().icmp_imm_s(
    IntCC::Equal,
    raw_state,
    i64::try_from(FUTURE_READY).unwrap(),
);
...
ns.set_cold_block(slow_bb);
...
ns.ins().brif(is_ready, fast_bb, &[], slow_bb, &[]);

// Fast path: load \`future.value\` via relaxed 128-bit atomic load.
ns.switch_to_block(fast_bb);
let fast_val =
    ns.load_value_atomic(fp, i32::try_from(FUTURE_VALUE_OFFSET).unwrap());
...
// Cold slow path: call naked \`baml_rt_await_slow(fh, fp, shielded_flag)\`.
self.builder.switch_to_block(slow_bb);
...
let slow_val = self.call_rt_pair(
    self.symbols.runtime.await_slow.call_target(),
    &[RtArg::Val(fut_val), RtArg::Raw(shielded_imm)],
);
self.emit_exception_check(eff_unwind);`)}
<p><b>Example 2: the function generated code calls.</b> It is not Rust code in the usual sense. A <b>naked function</b> is one where the Rust compiler adds nothing: no stack frame set-up, no saved registers. The body is exactly the assembly written here. That matters because a suspended task's stack must contain only frames the collector can read, which means no Rust frames.</p>
${code("crates/bex2_scheduler/src/switch.rs (arm64)", `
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
<p><code>baml_rt_sleep</code>, <code>baml_rt_yield</code>, <code>baml_rt_net_wait</code>, and the other suspending operations are the same three instructions with a different operation code. They all end in the routine below.</p>
<p><b>Example 3: leaving a task.</b> The complete arm64 routine. Part 1 saves the task. Part 3 records why it stopped. Part 4 is the switch.</p>
${code("crates/bex2_scheduler/src/switch.rs (return_to_scheduler, arm64)", `
naked_asm!(
    // 1. Push 176-byte \`SwitchFrame\` onto \`task.stack\` (\`x21\` NEVER saved!).
    "sub sp, sp, #176",
    "stp x29, x30, [sp, #0]",
    "stp x19, x20, [sp, #16]",
    "stp x22, x23, [sp, #32]",
    "stp x24, x25, [sp, #48]",
    "stp x26, x27, [sp, #64]",
    "str x28, [sp, #80]",
    "stp xzr, xzr, [sp, #88]",
    "stp d8, d9, [sp, #112]",
    "stp d10, d11, [sp, #128]",
    "stp d12, d13, [sp, #144]",
    "stp d14, d15, [sp, #160]",

    // 2. Hard-trap if \`current_task == null || rust_depth != 0\` (\`NB-93\`/\`NB-94\`).
    "ldr x10, [x21, #{CUR_TASK_OFF}]",
    "ldr w11, [x21, #{RUST_DEPTH_OFF}]",
    "cbz x10, 9f",
    "cbnz w11, 9f",

    // 3. Store \`task.sp\` and park request onto \`worker.current_task\`.
    "mov x11, sp",
    "str x11, [x10, #{TASK_SP_OFF}]",
    "str w9, [x10, #{PARK_OP_OFF}]",
    "stp x0, x1, [x10, #{PARK_VAL0_OFF}]",
    "stp x2, x3, [x10, #{PARK_ARG_OFF}]",

    // 4. Switch back to \`worker.scheduler_sp\`, restore scheduler registers, return.
    "ldr x11, [x21, #{SCHED_SP_OFF}]",
    "mov sp, x11",
    "ldp d14, d15, [sp, #144]",
    ...
    "ldp x19, x20, [sp, #16]",
    "ldp x29, x30, [sp], #160",
    "ret",
    ...`)}
<p>The layout of what part 1 pushes is also declared as a Rust struct, so the scheduler can write the awaited value into the two result slots before resuming the task:</p>
${code("crates/bex2_scheduler/src/task.rs", `
/// \`x21\` (pinned \`*mut OSWorker\`) is **NEVER** saved because a suspended
/// \`BexTask\` may resume on any \`OSWorker\`.
pub struct SwitchFrame {
    pub saved_fp: usize, // +0   x29
    pub ret_pc: usize,   // +8   x30
    pub x19: usize,      // +16
    pub x20: usize,      // +24
    pub x22: usize,      // +32
    ...
    pub x28: usize,      // +80
    pub res_hdr: usize,  // +88  x0 on resume
    pub res_pay: usize,  // +96  x1 on resume
    pub pad: usize,      // +104 aligns d8..d15 to 16 bytes
    pub d8: u64,         // +112
    ...
    pub d15: u64,        // +168
}`)}
<p><b>Example 4: entering a task.</b> The mirror image. The scheduler calls this as an ordinary function. It "returns" when the task next parks.</p>
${code("crates/bex2_scheduler/src/switch.rs (enter_task, arm64, abridged)", `
pub unsafe extern "C" fn enter_task(worker: *mut OSWorker, task: *mut BexTask) {
    naked_asm!(
        // 1. Save scheduler callee-saved registers on OS thread stack (160B, 16B aligned).
        "sub sp, sp, #160",
        "stp x29, x30, [sp, #0]",
        ...
        // 2. Save OS thread \`scheduler_sp\` in \`OSWorkerHeader.scheduler_sp\`.
        "mov x9, sp",
        "str x9, [x0, #{SCHED_SP_OFF}]",

        // 3. Pin \`x21 = worker\` and switch SP to \`task.sp\`.
        "mov x21, x0",
        "ldr x9, [x1, #{TASK_SP_OFF}]",
        "mov sp, x9",

        // 4. Restore 176-byte \`SwitchFrame\` (\`x21\` NEVER restored from SwitchFrame!).
        "ldp x19, x20, [sp, #16]",
        ...
        "ldp x0, x1, [sp, #88]",
        ...
        "ldp x29, x16, [sp], #176",
        "br x16",`)}
<p><b>Example 5: what the scheduler does with a parked await.</b> Back in Rust, on the OS thread's own stack. The first branch handles the race where the future completed between the inline check and now.</p>
${code("crates/bex2_scheduler/src/scheduler.rs (handle_await_slow, abridged)", `
if unsafe { future_status(fut) } != FUTURE_PENDING {
    t.park_val0 = Value::NULL;
    self.deliver_settled_future(worker, task, fut);
    return StepNext::ContinueSameTask;
}

if !shielded && t.is_cancelled() {
    t.park_val0 = Value::NULL;
    Self::set_task_cancelled_exception(worker, task);
    return StepNext::ContinueSameTask;
}

if self.park_on_single_future(slot, worker, task, shielded) {
    StepNext::YieldToScheduler
} else {
    StepNext::ContinueSameTask
}`)}
<p><b>Example 6: finding the next task.</b> The local steps of the search, then the steal.</p>
${code("crates/bex2_scheduler/src/scheduler.rs (find_runnable and steal_once, abridged)", `
// 2. Local \`next_run_item\` single-slot LIFO fast path.
if let Some(rn) =
    RunItem::from_raw(ws.next_run_item.swap(ptr::null_mut(), Ordering::AcqRel))
{
    return Some(rn);
}

// 3. Local 256-slot Chase-Lev deque.
if let Some(raw) = ws.deque.pop_bottom()
    && let Some(item) = RunItem::from_raw(raw)
{
    return Some(item);
}

// 4. Global Vyukov MPSC queue (batch pull into local deque).
if let Some(item) = self.pop_global(Some(&ws.deque)) {
    return Some(item);
}
...
// Single-CAS batch half-steal from peer deque.
if let Some(raw) = victim.deque.steal_half_into(&ws.deque, |_| {})
    && let Some(item) = RunItem::from_raw(raw)
{
    return Some(item);
}`)}
<p><b>Example 7: requesting preemption.</b> The monitor thread's check and the one store that makes generated code notice.</p>
${code("crates/bex2_scheduler/src/scheduler.rs (check_and_preempt_long_runners and request_preempt_slot, abridged)", `
/// Time slice before cooperative preemption poisons \`worker.header.stack_limit = usize::MAX\` (10 ms).
const PREEMPT_SLICE_NS: u64 = 10_000_000;
...
if !has_expired_timer && !self.any_queued_work() {
    return;
}
...
for slot in 0..self.max_workers {
    let start = self.workers[slot].run_start_ns.load(Ordering::Acquire);
    if start != 0 {
        any_running = true;
        if now.saturating_sub(start) >= PREEMPT_SLICE_NS {
            self.request_preempt_slot(slot);
        }
    }
}
...
ws.preempt_requested.store(true, Ordering::Release);
let sl_ptr = ws.preempt_stack_limit_ptr.load(Ordering::Acquire);
if !sl_ptr.is_null() {
    ...
    unsafe { (*sl_ptr).store(usize::MAX, Ordering::SeqCst) };
}`)}
<p>The runtime function that generated code then calls reports whether a yield was requested, and generated code calls <code>baml_rt_yield</code>, another three-instruction stub, if so:</p>
${code("crates/bex2_runtime/src/alloc_abi.rs", `
pub unsafe extern "C" fn baml_rt_safepoint_poll(worker_header: *mut OSWorkerHeader) -> u8 {
    // SAFETY: Caller passes the live pinned \`*mut OSWorker\`.
    let worker = unsafe { &mut *worker_header };

    if worker.runtime().safepoint.is_stw_requested() {
        worker.poll_safepoint();
    }

    let saved = worker.saved_stack_limit();
    worker.set_task_stack_limit(saved);
    if let Some(sched) = bex2_scheduler::BexScheduler::from_worker(worker)
        && sched.take_preempt_request_from_anchor(worker)
    {
        return 1;
    }
    0
}`)}
${note("warn", "Remember this page when you reach wasm", `<p>Everything here depends on being able to switch the stack pointer. WebAssembly does not allow that. The wasm backend has to get the same behaviour with the other column of the table.</p>`)}
${bridge(`<p>Work stealing is the per-core run queue with rebalancing that you find in any multi-queue job system. The blocking pool is a bulkhead: slow operations get their own capacity so they cannot exhaust the pool that serves everything else. A parked task with a waiter node on a future is a callback registered on a promise, except that the "callback" is a saved stack pointer. The preemption monitor is a watchdog that sets a flag the worker polls.</p>`)}
${quiz("stackful")}
${quiz("switch-save")}
${quiz("preempt")}`,
      quizzes: {
        stackful: {
          type: "mc",
          q: "In native BAML, where do a task's local variables live while it is suspended at an <code>await</code>?",
          options: ["They are copied into a heap object", "They stay where they were, in the task's own stack, which is parked", "They are written to disk", "They are discarded and recomputed on resume"],
          answer: 1,
          explain: "Stackful means the frames are left in place and only the stack pointer moves. Nothing is copied.",
        },
        "switch-save": {
          type: "mc",
          q: "On arm64 the context switch saves <code>x19</code>, <code>x20</code>, and <code>x22</code> to <code>x28</code>, but not <code>x21</code>. Why is <code>x21</code> skipped?",
          options: ["<code>x21</code> does not exist on arm64", "It holds the pointer to the current worker, and the task may resume on a different worker, so the old value would be wrong", "It is caller-saved, so the caller already saved it", "The collector needs it"],
          answer: 1,
          explain: "<code>x21</code> is the pinned register. <code>enter_task</code> sets it to whichever worker is resuming the task. Restoring a saved copy would point the task at another thread's allocation buffer and exception state.",
        },
        preempt: {
          type: "text",
          q: "A BAML task runs a long loop with no awaits and no function calls. How does the runtime still manage to pause it, for a garbage collection or to let another task run?",
          rubric: "The compiler emits a cheap check on every loop back edge (and in every function prologue) that reads the worker's stack_limit field through the pinned register. Normally the check passes. When the runtime wants the task to stop, it writes an impossible value into stack_limit; the next back-edge check fails and the generated code calls into the runtime (a safepoint/poll function), which is a call site with a stack map, so the collector can scan the frame, or the scheduler can yield the task. So preemption is cooperative but compiler-inserted: the program polls a flag the runtime can flip. Without the back-edge poll the loop would never reach a safepoint.",
        },
      },
    },
    {
      id: "task-stacks",
      title: "A task is not a thread",
      lede: "A BAML task has its own stack but no thread of its own. A small, fixed set of OS threads moves from stack to stack. This page is one long animation of that, which you can pause and drag to any moment.",
      html: `
<h2>1. The picture</h2>
<p>You write a BAML program that spawns three tasks and awaits them. It is tempting to picture four threads. There are two, because this machine was given two workers, and there would still be two if you spawned ten thousand tasks.</p>
<ul>
  <li>A <b>worker</b> is an OS thread. The operating system schedules it onto a CPU core. BAML starts between 1 and 64 of them and never more.</li>
  <li>A <b>task</b> is a call chain in progress: a stack of frames plus a small record of where it stopped. It runs only while some worker's stack pointer is inside its stack.</li>
</ul>
<p>In the animation, the two coloured <b>sp</b> badges are the two workers' stack pointers. Follow them. Wherever a badge sits, that is the code the thread is executing. The lettered chips are the tasks as the scheduler sees them: in a queue, running, or parked. The tall columns are the tasks' stacks: dark blue is in use now, light blue is every page the task has ever touched.</p>
<p>Press Play, or drag the slider. Dragging backwards works: every frame is computed from the time alone. The chapter buttons jump to the start of each event.</p>
${widget("tasks")}
<p>Four things to notice while scrubbing:</p>
<ul>
  <li><b>Around 0:16 and 0:25</b>, a badge slides from the thread's own stack onto a task's stack. That movement is the whole of "running a task": one register changes.</li>
  <li><b>Between 0:31 and 0:50</b>, task A's column does not change at all. A parked task is frames sitting in memory.</li>
  <li><b>At 0:50</b>, the <em>red</em> badge lands on A's stack, which the <em>green</em> one left earlier. The task changed threads. Its memory did not move.</li>
  <li><b>At 0:59</b>, C's frames reach the orange line and stop. That line is a comparison in generated code, not a hardware trap.</li>
</ul>

<h2>2. The precise version</h2>
${table([
  ["", "Worker (OS thread)", "Task"],
  ["Created by", "The runtime at start-up, through the OS", "<code>spawn</code>, by taking a stack from a pool. Normally no system call."],
  ["How many", "<code>BAML_WORKERS</code>, or the number of cores, clamped to 1 to 64", "As many as the program spawns"],
  ["Its stack", "The 8 MiB stack the OS gave the thread. The scheduler loop and heavy Rust code run here.", "256 KiB usable for a spawned task, 8 MiB for the main task"],
  ["Scheduled by", "The operating system, which can interrupt it at any instruction", "The BAML scheduler, only at an <code>await</code>, a function entry, or a loop iteration"],
  ["Cost of switching", "A trip through the kernel", "Save about a dozen registers, change <code>sp</code>, restore, jump"],
  ["Blocked on the network", "Would occupy a whole thread", "Parked: frames stay on its stack, no thread is used"],
  ["Can move between cores", "Yes, the OS decides", "Yes: any worker may resume it, because its stack stays at the same addresses"],
])}
<h3>Terms</h3>
<ul>
  <li><b>M:N scheduling.</b> M tasks multiplexed over N OS threads. The source describes the scheduler as a "unified M:N work-stealing" scheduler.</li>
  <li><b>Stackful.</b> Each task owns a real stack, so it can be suspended at any depth of calls without the compiler rewriting those functions. The wasm backend cannot do this and has to rewrite them.</li>
  <li><b>Stack arena.</b> One 64 MiB region of address space divided into 256 stacks of 256 KiB. Reserving it is one request to the OS.</li>
  <li><b>Resident memory.</b> The part of a mapping that is backed by real RAM. A page becomes resident the first time it is written. The light-blue area in the animation is resident; the white area is not.</li>
  <li><b>Switch frame.</b> The block of saved registers that a task leaves at the top of its own stack when it stops, drawn as the violet line. Resuming the task means loading them back.</li>
  <li><b>Work stealing.</b> A worker with an empty queue takes tasks from another worker's queue.</li>
  <li><b>Cooperative preemption.</b> The runtime cannot interrupt a task. It sets a flag that generated code checks often, and the task stops itself.</li>
</ul>
<h3>Why a fixed 256 KiB and not a growing stack</h3>
<p>A stack that can grow must be able to move, and moving a stack means finding and rewriting every pointer into it. BAML's generated code hands out addresses of stack slots to runtime functions, so its stacks stay put. A fixed size is affordable because of the difference between reserved and resident memory: 256 KiB of addresses costs nothing until pages are touched, and a returned stack can have its pages handed back to the OS while keeping its address range.</p>
<h3>Why 256 stacks per mapping</h3>
<p>Linux limits how many separate mappings one process may have (<code>vm.max_map_count</code>, 65,530 by default). One mapping per task stack, plus a guard page each, would hit that limit at a few tens of thousands of tasks. Carving 256 stacks from one mapping makes the count 256 times smaller. The price is that there is no unmapped guard page between neighbouring stacks, which is why the overflow check has to be done in generated code.</p>

<h2>3. Real code</h2>
<p><b>Example 1: the design, in the module comment.</b> Most of this page is a picture of these lines:</p>
${code("crates/bex2_scheduler/src/stack.rs", `
//! ## Default Arena Mode (Solving Linux \`vm.max_map_count\`)
//! Standard spawned-task stacks (\`256 KiB\` default) are carved out of contiguous
//! \`64 MiB\` virtual arenas (\`256 × 256 KiB\` stacks = **1 single OS VMA** per
//! 256 concurrent \`BexTask\`s). Stack overflow safety relies on Cranelift's
//! existing prologue \`fp < worker.stack_limit\` software check with
//! [\`RUNTIME_STACK_RESERVE\`] (\`32 KiB\`), while all heavy Rust \`Future\` polling
//! runs on \`OSWorker.scheduler_sp\` (8 MiB OS thread stack).
//!
//! - Per-\`OSWorker\` LIFO stack cache ([\`LOCAL_STACK_CACHE_CAP\`] = 32): zero
//!   mutexes, zero atomics, zero syscalls on hot task churn.
//! - Central pool retains up to \`max(256, 32 * max_workers)\` warm stacks; excess
//!   returned stacks are physically scavenged via \`madvise(MADV_FREE)\` (macOS/BSD)
//!   or \`madvise(MADV_DONTNEED)\` (Linux) and parked on \`cold_free\` so physical
//!   RSS returns toward 0 without \`munmap\` or \`mmap_lock\` churn.`)}
<p><b>Example 2: where the orange line comes from.</b> The limit is the low end of the stack plus the reserve:</p>
${code("crates/bex2_scheduler/src/stack.rs", `
    /// Overflow threshold written into \`OSWorkerHeader.stack_limit\` while running
    /// (\`stack_lo + RUNTIME_STACK_RESERVE\`).
    #[inline]
    pub fn stack_limit(&self) -> *mut u8 {
        // SAFETY: \`usable_size >= RUNTIME_STACK_RESERVE + page\`, so \`stack_lo + reserve\` is in bounds.
        unsafe { self.stack_lo().add(RUNTIME_STACK_RESERVE) }
    }`)}
<p><b>Example 3: a worker running one task.</b> This is the centre of the scheduler loop, with the bookkeeping between the numbered steps removed. Step 5 is the moment a badge slides onto a task's stack, and step 6 is the moment it slides back:</p>
${code("crates/bex2_scheduler/src/scheduler.rs (abridged)", `
            // 4. Transition \`TASK_RUNNABLE -> TASK_RUNNING\`, record coarse run start
            //    for cooperative preemption, and load task state onto \`worker\`.
            t.set_state(TASK_RUNNING, Ordering::Release);
            // ...
            worker.set_task_stack_limit(t.stack_limit);

            // 5. Switch from \`worker.scheduler_sp\` to \`task.sp\` and run compiled BAML code!
            // SAFETY: \`task.sp\` points to a valid \`SwitchFrame\` on \`task.stack\`.
            unsafe { enter_task(ptr::from_mut(worker), task) };

            // 6. Returned on \`worker.scheduler_sp\`! Clear preemption timer & save task state.
            ws.run_start_ns.store(0, Ordering::Release);
            // ...
            worker.set_task_stack_limit(ptr::null_mut());
            // ...
            // 7. Dispatch \`ParkOp\` on \`worker.scheduler_sp\` (zero Rust frames on \`task.stack\`).
            match self.handle_park_op(slot, worker, task, op) {`)}
<p><code>enter_task</code> looks like a function call that returns. Between the call and the return, the thread executed an arbitrary amount of BAML code on a different stack. The task says why it came back by leaving a <code>ParkOp</code>: finished, awaiting, sleeping, waiting on the network, yielding.</p>
<p><b>Example 4: where a worker looks for its next task.</b> The order matters. Local work first, because it is cheapest and its data is likely still in this core's cache. Stealing last:</p>
${code("crates/bex2_scheduler/src/scheduler.rs", `
    /// Finds the next runnable [\`RunItem\`] for \`OSWorker\` \`slot\`:
    /// 1. Time-bounded netpoll (\`>= 1 ms\` stale) + 1-in-61 fairness tick (\`global_queue\` + netpoll).
    /// 2. Local \`next_run_item\` slot.
    /// 3. Local 256-slot \`ChaseLevDeque::pop_bottom\`.
    /// 4. Global Vyukov MPSC batch pop.
    /// 5. Non-blocking \`IoPollerOps::poll_nonblocking\`.
    /// 6. Adaptive spinning (\`<= max(1, N / 2)\` searching workers, 4 randomized steal
    ///    rounds across peer deques, peer timers, and peer \`next_run_item\`).`)}
<p><b>Example 5: the preemption numbers.</b> The 10 ms and 5 ms in chapter 6 of the animation:</p>
${code("crates/bex2_scheduler/src/scheduler.rs", `
/// Time slice before cooperative preemption poisons \`worker.header.stack_limit = usize::MAX\` (10 ms).
const PREEMPT_SLICE_NS: u64 = 10_000_000;
/// Polling cadence for the lazy cooperative-preemption watchdog thread (5 ms).
const PREEMPT_POLL_MS: u64 = 5;`)}
${note("warn", "What the animation simplifies", `<p>The sizes, limits, queue order, and the switch itself are taken from the source above. The schedule is one plausible run made up for this page: which worker steals which task, and exactly when, differs on every real run. Timings are stretched so the steps can be seen; real switches take well under a microsecond. Stack depths are illustrative. The animation shows two workers; a real machine usually has one per core.</p>`)}
${bridge(`<p>Workers are the machines in a pool and tasks are jobs in its queue. A job that is waiting on a downstream service holds no machine: its state is checkpointed and any free machine can pick it up when the reply arrives. The unusual part is the checkpoint format. In Node, an <code>async</code> function's state is a heap object the compiler built, and the call stack really is emptied at every <code>await</code>. In native BAML the checkpoint is the stack itself, left in place. That is the same trade Go makes with goroutines, except that Go's stacks start small and are copied to grow, and BAML reserves a fixed 256 KiB of addresses up front.</p>`)}
${quiz("how-many")}
${quiz("what-moves")}
${quiz("cost")}
${quiz("no-guard")}
${quiz("migrate")}`,
      quizzes: {
        "how-many": {
          type: "mc",
          q: "A native BAML program on a 4-core machine spawns 10,000 tasks that each await an HTTP reply. With default settings, about how many OS threads are running BAML code or the scheduler?",
          options: ["10,000", "10,001", "4", "1"],
          answer: 2,
          explain: "The number of workers is fixed at start-up from the core count (or <code>BAML_WORKERS</code>). Tasks waiting on the network are parked and hold no thread.",
        },
        "what-moves": {
          type: "mc",
          q: "A worker starts running a parked task. Which of these physically changes?",
          options: ["The task's frames are copied onto the worker's OS thread stack", "The worker's stack pointer register is set to an address inside the task's stack", "The OS creates a thread for the task", "The task's stack is moved next to the worker"],
          answer: 1,
          explain: "<code>enter_task</code> loads the saved stack pointer and restores registers from the switch frame. No frames are copied, in either direction.",
        },
        cost: {
          type: "mc",
          q: "A task is spawned, makes two shallow calls, and finishes. Roughly how much real memory did its 256 KiB stack consume?",
          options: ["256 KiB", "288 KiB, including the reserve", "A few kilobytes: only the pages it touched", "64 MiB"],
          answer: 2,
          explain: "The 256 KiB is reserved address space. Pages become resident only when written, and the stack is used from the top down, so a shallow task touches one or two pages.",
        },
        "no-guard": {
          type: "mc",
          q: "In the default arena mode, neighbouring task stacks have no unmapped page between them. What stops a deeply recursive task from writing into its neighbour's stack?",
          options: ["The OS raises a fault at the boundary", "Generated code compares the frame pointer with <code>stack_limit</code> at function entry and calls the runtime when it is below", "Stacks grow automatically into the next free slot", "Nothing: it is undefined behaviour"],
          answer: 1,
          explain: "The limit sits 32 KiB above the bottom of the slot, so the check fires while there is still room for the runtime to raise a BAML error. Setting <code>BAML_STACK_GUARD_PAGES=1</code> switches to one guarded mapping per stack for debugging.",
        },
        migrate: {
          type: "text",
          q: "In the animation, task A starts on worker 0, parks on the network, and resumes on worker 1. Explain why that is safe for A's local variables and return addresses, and name one thing generated code must therefore never assume.",
          rubric: "A's frames (locals, saved frame pointers, return addresses) live on A's own stack, a fixed slice of the stack arena. Parking saves the registers into a switch frame on that same stack and records the stack pointer in the task object; nothing is copied. Resuming on worker 1 just loads that stack pointer and restores the registers, so every address inside the stack, including pointers from one frame to another and frame-pointer links, is still valid because the stack never moved. Return addresses point into code, which is the same for every thread. What generated code must not assume: that it is still on the same OS thread/worker after any call that might park (so it must not cache the worker pointer or thread-local state across an await; the worker is reached through the pinned register that enter_task sets on every entry). A good answer has (1) the stack stays at the same addresses, (2) only the stack pointer/registers change hands, (3) the thread identity can change across a suspension.",
        },
      },
    },
  ],
};

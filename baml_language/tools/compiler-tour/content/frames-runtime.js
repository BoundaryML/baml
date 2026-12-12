// Step-through frames for the runtime pages. Each entry: { title, frames: [{ title, note, html }] }.
import { esc } from "../js/h.js";
import { pre, two, kv, mem, gens, qrow } from "./kit.js";

// A row of labelled cells: memory regions, bytes of a file, lines of a block, slots of a queue.
// Each cell is [label, tone, flex]. Tones: "" (plain), "used", "new", "warn", "dead", "free".
const TONE = {
  "": "background:var(--bg-2);border:1px solid var(--line-2)",
  used: "background:var(--accent-bg);border:1px solid var(--accent)",
  new: "background:var(--good-bg);border:1px solid var(--good)",
  warn: "background:var(--warn-bg);border:1px solid var(--warn)",
  dead: "border:1px dashed var(--line-2);opacity:.45;text-decoration:line-through",
  free: "border:1px dashed var(--line-2);color:var(--fg-3)",
};
const strip = (cells) =>
  `<div style="display:flex;gap:3px;margin:2px 0 8px">${cells
    .map(([label, tone = "", flex = 1]) => `<span style="flex:${flex};min-width:0;padding:6px 4px;border-radius:5px;font:11.5px var(--mono);text-align:center;overflow:hidden;white-space:nowrap;text-overflow:ellipsis;${TONE[tone]}">${esc(label)}</span>`)
    .join("")}</div>`;
const cap = (text) => `<h6 style="margin:8px 0 4px;font:500 10.5px var(--mono);letter-spacing:.06em;text-transform:uppercase;color:var(--fg-3)">${esc(text)}</h6>`;
const panel = (title, html) => `<div class="panel"><h6>${esc(title)}</h6>${html}</div>`;
const para = (html) => `<p style="margin:0;font-size:14px">${html}</p>`;

// ------------------------------------------------------------------ linking

const ENV_FILE = (on) =>
  strip([
    ["magic: 8 bytes", on === 0 ? "new" : "used", 2],
    ["format: u32", on === 1 ? "new" : "used", 1.4],
    ["header len: u64", on === 1 ? "new" : "used", 2],
    ["header (Borsh)", on === 2 ? "new" : "used", 3],
    ["payload (Borsh): the BcuModule", on === 3 ? "new" : "used", 6],
  ]);

const LINK_APP = `
; app.bcu        (PackageIdx 0)
funcs.locals:   0 main
                1 helper
                2 fmt
funcs.imports:  3 -> json "parse"
body of main:
  call fn#1          ; helper, local
  call fn#3          ; an import slot`;
const LINK_JSON = `
; json.bcu       (PackageIdx 1)
funcs.locals:   0 skip_ws
                1 parse
                2 read_str
funcs.imports:  (none)
body of parse:
  call fn#0          ; skip_ws, local
  call fn#2          ; read_str, local`;

const CC_CMD = `
cc module.o
   -Wl,--start-group
     libstd_json.a ...
     libbex2_runtime.a
   -Wl,--end-group
   -o out
   -Wl,--gc-sections
   -Wl,--strip-debug
   -lm -lpthread -ldl`;

const ARTS = (states) =>
  qrow(
    [
      ["src/*.baml", "source text, written by you"],
      ["<pkg>.bmeta", "public interface of one package"],
      ["<pkg>.bcu", "MIR of one package, package-local IDs"],
      ["LinkedMirProgram", "whole program, one ID space (in memory)"],
      ["NativeObject", "object-file bytes + metadata (in memory)"],
      ["module.o", "the same bytes, in a temporary directory"],
      ["my_program", "the executable"],
    ].map(([name, why], i) => [name, states[i], why]),
  );

// ---------------------------------------------------------------- cranelift

const ISEL_CLIF = `
; Cranelift IR for:  a + b * c
block0(v0: i64, v1: i64, v2: i64):
    v3 = imul v1, v2
    v4 = iadd v0, v3
    return v4`;
const ISEL_RULES = `
;; vendor/cranelift-codegen/src/isa/aarch64/lower.isle
(rule iadd_base_case -1
  (lower (iadd ty x y))
  (add ty x y))

(rule iadd_imm12_right 4
  (lower (iadd ty x (imm12_from_value y)))
  (add_imm ty x y))

(rule iadd_imul_right 7
  (lower (iadd ty x (imul _ y z)))
  (madd ty y z x))`;

const RA_CODE = `
; f(a, b, c) = (a + b) * (a - b) + c
v0 = a
v1 = b
v2 = c
v3 = iadd v0, v1
v4 = isub v0, v1
v5 = imul v3, v4
v6 = iadd v5, v2
return v6`;

const AT_CLIF = `
; let n = user.name      (simplified Cranelift IR)
v7 = iadd v5, v6                   ; address of the field slot
v8 = atomic_load.i128 relaxed v7   ; header + payload as one unit`;

const BAR_ASM = `
; cache.latest = request          (arm64, simplified)
dmb   ishst
stp   x1, x2, [x0]            ; the 16-byte store
ldr   x9, [x21, #32]          ; worker.card_table_bias
lsr   x10, x0, #9             ; slot address / 512
ldrb  w11, [x9, x10]          ; read the card byte
cbz   w11, done               ; 0x00 = already dirty
strb  wzr, [x9, x10]          ; cold path: mark it dirty
done:`;

const THROW_CALLER = `
; caller: load_user()            (arm64, simplified)
bl    parse_user
ldr   x9, [x21, #96]          ; worker.has_exception
cbnz  x9, on_error            ; cold block
...                           ; normal path
on_error:
ldp   x2, x3, [x21, #64]      ; thrown_value   -> error local
ldp   x4, x5, [x21, #80]      ; thrown_context -> context local
(store null to both worker slots)
str   xzr, [x21, #96]         ; has_exception = 0
b     catch_block`;

// ------------------------------------------------------------------ runtime


const LINES = (marks, tones) =>
  strip(marks.map((m, i) => [m, tones[i] || ""]));

const AWAIT_CODE = `
; let user = await fut           (simplified Cranelift IR)
v3 = atomic_load.i64 v2            ; future.state
v4 = icmp_imm eq v3, 1             ; FUTURE_READY
brif v4, fast, slow
fast:
  v5 = atomic_load.i128 relaxed v2+value
  jump merge(v5)
slow:                              ; cold
  v6, v7 = call baml_rt_await_slow(fut_hdr, fut_pay, shielded)
  (check worker.has_exception)
  jump merge(v6:v7)
merge(v8: i128):
  user = v8`;

const SW_SAVE = `
; bex2_scheduler/src/switch.rs: return_to_scheduler (arm64)
sub sp, sp, #176
stp x29, x30, [sp, #0]
stp x19, x20, [sp, #16]
stp x22, x23, [sp, #32]
stp x24, x25, [sp, #48]
stp x26, x27, [sp, #64]
str x28, [sp, #80]
stp xzr, xzr, [sp, #88]
stp d8, d9, [sp, #112]
stp d10, d11, [sp, #128]
stp d12, d13, [sp, #144]
stp d14, d15, [sp, #160]`;
const SW_SWAP = `
; still return_to_scheduler
ldr x10, [x21, #{CUR_TASK_OFF}]
...
mov x11, sp
str x11, [x10, #{TASK_SP_OFF}]
str w9, [x10, #{PARK_OP_OFF}]
stp x0, x1, [x10, #{PARK_VAL0_OFF}]
stp x2, x3, [x10, #{PARK_ARG_OFF}]
ldr x11, [x21, #{SCHED_SP_OFF}]
mov sp, x11
(restore the scheduler's x19-x28, d8-d15)
ldp x29, x30, [sp], #160
ret`;
const SW_ENTER = `
; bex2_scheduler/src/switch.rs: enter_task (arm64)
(save the scheduler's registers: 160 bytes)
mov x9, sp
str x9, [x0, #{SCHED_SP_OFF}]
mov x21, x0
ldr x9, [x1, #{TASK_SP_OFF}]
mov sp, x9
ldp x19, x20, [sp, #16]
...
ldp x0, x1, [sp, #88]
...
ldp x29, x16, [sp], #176
br x16`;

const STACKS = (taskRows, schedRows, chgT, chgS) => two("Task stack (256 KiB)", kv(taskRows, chgT), "This OS thread", kv(schedRows, chgS));

export const FRAMES_RUNTIME = {
  envelope: {
    title: "Reading a .bcu file from the first byte",
    frames: [
      {
        title: "The file is four fixed parts and a payload",
        note: "A <code>.bcu</code> file on disk. The module itself is only the last part. Everything in front of it exists so a reader can decide, before decoding anything, whether these bytes are safe to decode. The checks below are the ones in <code>decode_payload_with_digest</code>, in the order the code performs them.",
        html: ENV_FILE(-1) + para("Widths are not to scale. The header and the payload have variable length."),
      },
      {
        title: "Bytes 0 to 7: the magic",
        note: "The reader compares the first eight bytes with <code>BAMLART\\0</code>. A <b>magic number</b> is a fixed byte string at the start of a file format. If it does not match, this is not a BAML artifact and decoding stops with <code>InvalidMagic</code>.",
        html: ENV_FILE(0) + kv({ "bytes 0..8": "42 41 4D 4C 41 52 54 00", "as text": "B A M L A R T \\0", result: "matches MAGIC" }, "result"),
      },
      {
        title: "Bytes 8 to 19: format version and header length",
        note: "Two little-endian integers. The format version is a <code>u32</code>, 48 in this checkout. The header length is a <code>u64</code> that says how many bytes the next part occupies, because the header contains a string and so has no fixed size.",
        html: ENV_FILE(1) + kv({ "bytes 8..12": "30 00 00 00", "format version": "48", "bytes 12..20": "header length (u64, little-endian)" }, "format version"),
      },
      {
        title: "The header: who wrote this, and what should the payload hash to",
        note: "The header is a small struct serialised with <b>Borsh</b>, a binary format where fields are written one after another in declaration order with no field names. It records the build that wrote the file, the kind of artifact, and the length and hash of the payload.",
        html: ENV_FILE(2) + kv({ build_fingerprint: "the Git commit of the compiler that wrote it", kind: "BcuModule", payload_len: "number of payload bytes", payload_hash: "32 bytes (SHA-256)" }),
      },
      {
        title: "Integrity: recompute the hash",
        note: "The reader hashes the format version, the fingerprint, the kind, the length, and then every payload byte with SHA-256, and compares with <code>payload_hash</code>. A flipped bit anywhere gives <code>InvalidPayloadHash</code>. Bytes after the payload are also an error.",
        html: ENV_FILE(3) + two("Hashed", pre(`format version\nbuild_fingerprint\nkind\npayload_len\npayload bytes`, [0, 1, 2, 3, 4]), "Compared with", kv({ "header.payload_hash": "must be equal" }, "header.payload_hash")),
      },
      {
        title: "Compatibility: is this my format?",
        note: "Only now does the reader compare the format version with its own <code>FORMAT_VERSION</code>. A different number means the Rust types behind the payload have changed shape, so decoding would produce garbage. The file is rejected with <code>Incompatible</code> and a message telling you to recompile with one toolchain. On canary and dev builds the fingerprint must also be the exact same commit.",
        html: ENV_FILE(1) + kv({ "file format": "48", "this compiler's FORMAT_VERSION": "48", verdict: "compatible: decode the payload into a BcuModule" }, "verdict"),
      },
    ],
  },

  mirlink: {
    title: "Linking two packages, one phase at a time",
    frames: [
      {
        title: "Two packages, two private numberings",
        note: "Each <code>.bcu</code> has a function table split in two: <b>locals</b> first (functions this package defines), then <b>imports</b> (functions it calls but does not define). <code>fn#3</code> in <code>app</code> is an import slot that only carries a name. <code>fn#0</code> means <code>main</code> in one file and <code>skip_ws</code> in the other.",
        html: two("Package app", pre(LINK_APP, [5, 8]), "Package json", pre(LINK_JSON, [])),
      },
      {
        title: "Phase 1a: do these files belong together?",
        note: "<code>app</code> was compiled against <code>json</code>'s interface file. It recorded the SHA-256 digest of that interface in its dependency table. The linker recomputes the digest of the <code>json.bmeta</code> it was actually given and compares. If someone rebuilt <code>json</code> with a different public interface, linking stops here with <code>DependencyDigestMismatch</code>.",
        html: two("app's dependency table", kv({ "slot 0": "SELF", "slot 1": "Direct { edge: \"json\", digest: 9f2c… }" }, "slot 1"), "What the linker was given", kv({ "json.bmeta digest": "9f2c…", verdict: "equal: bind slot 1 to PackageIdx 1" }, "verdict")),
      },
      {
        title: "Phase 1b: initialisation order",
        note: "A package can have an <code>$init</code> function that sets up its globals. <code>app</code> depends on <code>json</code>, so <code>json</code>'s initialiser must run first. The linker sorts packages so every dependency comes before its dependents. Two packages with initialisers that depend on each other are an <code>InitCycle</code> error.",
        html: two("Dependency edges", pre(`app  -> json`, [0]), "init_order", pre(`1. json.$init\n2. app.$init`, [0, 1])),
      },
      {
        title: "Phase 1c: give every package a range",
        note: "The linker walks the packages in order and keeps a running total of how many local functions it has seen. Each package gets the next free range. This running total is a <b>prefix sum</b>. A package-local function <code>k</code> becomes global function <code>start + k</code>. The same is done for types, globals, and files.",
        html: two("Counts", kv({ "app: local funcs": "3", "json: local funcs": "3" }), "Global function ranges", kv({ app: "0..3", json: "3..6" }, "json")),
      },
      {
        title: "Phase 2: rewrite every reference (in parallel)",
        note: "Now each package can be processed independently, on its own thread. Local references add the package's start offset. Import slots are looked up by name in a read-only export map: <code>json \"parse\"</code> is <code>json</code>'s local 1, so global <code>3 + 1 = 4</code>. After this step no import slots remain.",
        html: two("Before", pre(`; app.main\ncall fn#1      ; local helper\ncall fn#3      ; import: json "parse"\n; json.parse\ncall fn#0      ; local skip_ws\ncall fn#2      ; local read_str`, [2]), "After", pre(`; fn#0 (app.main)\ncall fn#1      ; 0 + 1\ncall fn#4      ; resolved: json.parse\n; fn#4 (json.parse)\ncall fn#3      ; 3 + 0\ncall fn#5      ; 3 + 2`, [2])),
      },
      {
        title: "Phase 3: optimise across the old boundaries",
        note: "The result is one <code>LinkedMirProgram</code> where every number means one thing. The optimiser runs again and can now do what was impossible per package: inline <code>json.parse</code> into <code>app.main</code>, or turn an interface call into a direct call because it can see every implementation.",
        html: two("LinkedMirProgram.funcs", pre(`0 app.main\n1 app.helper\n2 app.fmt\n3 json.skip_ws\n4 json.parse\n5 json.read_str`, [0, 4]), "Also carried", kv({ init_order: "[json, app]", "types, globals, files": "renumbered the same way", "implements rules": "pooled from all packages" })),
      },
    ],
  },

  "cc-invoke": {
    title: "What cc is told, and what it works out",
    frames: [
      {
        title: "The command",
        note: "On Linux the CLI builds this argument list and starts <code>cc</code>. <code>cc</code> is a <b>compiler driver</b>: a small program that knows where the system's linker, C library, and start-up files are. Here it compiles nothing. It adds those system pieces to the list and runs the real linker, <code>ld</code>. Arguments starting with <code>-Wl,</code> are passed through to the linker unchanged.",
        html: two("Arguments from baml pack --native", pre(CC_CMD, [0]), "What cc adds by itself", pre(`the C start-up object\n  (contains _start, which calls main)\nlibc\nthe path of the dynamic loader`, [])),
      },
      {
        title: "Start from module.o and collect what is missing",
        note: "The linker reads <code>module.o</code> first. It learns which names this file defines and which it needs. A name the file needs but does not define is an <b>undefined symbol</b>. At this point the list of undefined symbols is the list of runtime functions your program calls.",
        html: two("module.o defines", pre(`main\nbaml_program_init\n(your functions, trampolines, tables)`, [0]), "module.o needs", pre(`baml_rt_main\nbaml_rt_alloc\nbaml_rt_await_slow\nbaml_rt_safepoint_poll\n...`, [0, 1, 2, 3])),
      },
      {
        title: "Archives are searched, not copied",
        note: "A <code>.a</code> file is an <b>archive</b>: many object files in one container, with an index of which member defines which symbol. The linker takes a member only if it defines a symbol that is currently undefined. The member that defines <code>baml_rt_alloc</code> is pulled in. A member nobody asked for is never opened.",
        html: two("Undefined", pre(`baml_rt_main\nbaml_rt_alloc\nbaml_rt_await_slow\n...`, [1]), "libbex2_runtime.a", pre(`alloc_abi.o     defines baml_rt_alloc      <- taken\ncli_entry.o     defines baml_rt_main       <- taken\n(members no symbol leads to)               <- skipped`, [0, 1])),
      },
      {
        title: "Pulled-in members have needs of their own",
        note: "The runtime member that defines <code>baml_rt_alloc</code> calls the collector, which calls <code>mmap</code>. Each new member adds its own undefined symbols, so the search repeats. <code>--start-group</code> and <code>--end-group</code> tell the linker to keep cycling through the listed archives until nothing new resolves, which matters when a standard-library archive and the runtime refer to each other.",
        html: two("Newly undefined", pre(`(collector functions)\nmmap\npthread_create\nsqrt\n...`, [1, 2, 3]), "Resolved by", pre(`libbex2_runtime.a   (more members)\nlibc                 mmap\n-lpthread            pthread_create\n-lm                  sqrt`, [1, 2, 3])),
      },
      {
        title: "Lay out, patch, strip",
        note: "With every symbol defined, the linker assigns addresses and applies relocations, as in the animation above. <code>--gc-sections</code> then removes every section nothing refers to, and <code>--strip-debug</code> drops debugging information.",
        html: two("Kept", pre(`your code and tables\nruntime members that were reached\n  minus their unreferenced sections`, [0, 1, 2]), "Gone", pre(`archive members never pulled in\nunreferenced sections (--gc-sections)\ndebug info (--strip-debug)`)),
      },
      {
        title: "Install the result",
        note: "The linker wrote its output into a temporary directory next to the destination. The CLI marks the file executable and renames it to the path you asked for. A failed link therefore never leaves a half-written binary where the old one was.",
        html: two("Staging directory", pre(`.baml-native-link-XXXX/\n  module.o\n  out`, [2]), "After rename", pre(`./my_program      (mode 755)`, [0])),
      },
    ],
  },

  "artifact-chain": {
    title: "baml pack --native, one artifact at a time",
    frames: [
      { title: "You start with source files", note: "Nothing else exists yet. Every row below will be produced from the row above it.", html: ARTS(["ok", "stale", "stale", "stale", "stale", "stale", "stale"]) },
      { title: "Each package is compiled on its own", note: "The front end and MIR lowering turn one package into two artifacts. The <code>.bmeta</code> is the interface other packages compile against. The <code>.bcu</code> is the code. Its header stores the digest of its own <code>.bmeta</code>.", html: ARTS(["ok", "new", "new", "stale", "stale", "stale", "stale"]) },
      { title: "The MIR linker merges the packages", note: "All <code>.bcu</code> modules become one <code>LinkedMirProgram</code>. This is a data structure in the compiler's memory, not a file.", html: ARTS(["ok", "ok", "ok", "new", "stale", "stale", "stale"]) },
      { title: "Cranelift produces an object file, in memory", note: "<code>baml_cranelift::compile</code> returns a <code>NativeObject</code>: the object-file bytes, plus facts the CLI needs for linking, such as which standard-library crates the program reaches.", html: ARTS(["ok", "ok", "ok", "ok", "new", "stale", "stale"]) },
      { title: "The CLI writes module.o to a temporary directory", note: "Only now do the bytes touch the disk, because the system linker reads files. The directory is created next to the output path and deleted afterwards.", html: ARTS(["ok", "ok", "ok", "ok", "ok", "new", "stale"]) },
      { title: "The system linker writes the executable", note: "<code>cc</code> joins <code>module.o</code> with the prebuilt runtime and standard-library archives. The result is renamed into place. This one file is all you need to copy to another machine with the same OS and CPU.", html: ARTS(["ok", "ok", "ok", "ok", "ok", "ok", "new"]) },
    ],
  },

  isel: {
    title: "Instruction selection: one pattern match (arm64)",
    frames: [
      {
        title: "The input: two portable operations",
        note: "This is the Cranelift IR for <code>a + b * c</code>. <code>imul</code> and <code>iadd</code> are not machine instructions. They mean the same on every CPU. The selector's job is to cover this IR with instructions the target CPU really has.",
        html: two("Cranelift IR", pre(ISEL_CLIF, [3, 4]), "Machine instructions", pre(`(none yet)`)),
      },
      {
        title: "The rule book",
        note: "Each backend has a file of rules in a small language called ISLE. A rule has a pattern on the left and the instruction to build on the right. The number is a priority: when several rules match, the highest wins. Three of the arm64 rules for <code>iadd</code> are shown, shortened.",
        html: two("Cranelift IR", pre(ISEL_CLIF, [4]), "Rules for iadd (abridged)", pre(ISEL_RULES, [])),
      },
      {
        title: "Which rules match v4 = iadd v0, v3?",
        note: "The base rule matches any add. The immediate rule does not match, because neither operand is a small constant. The third rule looks <em>through</em> the operand: it asks whether the second input of the add was itself produced by an <code>imul</code>. <code>v3</code> was. Two rules match, and priority 7 beats priority -1.",
        html: two("Cranelift IR", pre(ISEL_CLIF, [3, 4]), "Rules for iadd (abridged)", pre(ISEL_RULES, [9, 10, 11])),
      },
      {
        title: "One instruction covers both operations",
        note: "arm64 has <code>madd</code>, multiply-add: <code>madd d, n, m, a</code> computes <code>n * m + a</code>. The rule emits that single instruction. The multiply does not get an instruction of its own, because nothing else uses its result. The registers are still <b>virtual registers</b>: unlimited placeholder names that the next stage replaces.",
        html: two("Cranelift IR", pre(ISEL_CLIF, [3, 4]), "Machine instructions (virtual registers)", pre(`madd  %4, %1, %2, %0     ; %4 = %1 * %2 + %0\nret`, [0])),
      },
      {
        title: "A different CPU, different rules",
        note: "x86-64 has no integer multiply-add instruction, so its rule file has no such rule and the same IR becomes two instructions. This is the whole reason the IR is portable and the rule files are per target. (Illustrative x86-64 output, not taken from the compiler.)",
        html: two("arm64", pre(`madd  x0, x1, x2, x0\nret`, [0]), "x86-64 (illustrative)", pre(`imul  rsi, rdx\nlea   rax, [rdi + rsi]\nret`, [0, 1])),
      },
    ],
  },

  regalloc: {
    title: "Register allocation with one spill (a pretend CPU with three registers)",
    frames: [
      {
        title: "Seven values, three registers",
        note: "This example is illustrative. Real arm64 has about thirty usable registers and would not need to spill here. Shrinking the CPU to three registers, <code>r0</code> to <code>r2</code>, makes the problem visible. The allocator first works out each value's <b>live range</b>: from where it is defined to its last use.",
        html: two("Code", pre(RA_CODE, []), "Live ranges", kv({ "v0 (a)": "line 1 to line 5", "v1 (b)": "line 2 to line 5", "v2 (c)": "line 3 to line 7", v3: "line 4 to line 6", v4: "line 5 to line 6", v5: "line 6 to line 7" })),
      },
      {
        title: "The first three values fit",
        note: "Three values are live and there are three registers. Each gets one.",
        html: two("Code", pre(RA_CODE, [1, 2, 3]), "Registers", kv({ r0: "v0 (a)", r1: "v1 (b)", r2: "v2 (c)", "stack slot": "empty" })),
      },
      {
        title: "v3 needs a register and none is free",
        note: "After <code>v3 = iadd v0, v1</code> four values are live: <code>v0</code> and <code>v1</code> are still needed on the next line, <code>v2</code> is needed at the end. Something has to leave. A common choice is the value whose next use is furthest away, here <code>v2</code>. The allocator <b>spills</b> it: it emits a store to a slot in the stack frame. <code>r2</code> is now free for <code>v3</code>.",
        html: two("Code", pre(RA_CODE, [4]), "Registers", kv({ r0: "v0 (a)", r1: "v1 (b)", r2: "v3", "stack slot": "v2 (c)   <- store r2 before reusing it" }, "stack slot")),
      },
      {
        title: "Dead values give their registers back",
        note: "<code>v4 = isub v0, v1</code> is the last use of both inputs. Their registers can be reused immediately, so <code>v4</code> goes into <code>r0</code> with no extra work. Reusing a register the moment its value dies is the common case. Spilling is the exception.",
        html: two("Code", pre(RA_CODE, [5]), "Registers", kv({ r0: "v4", r1: "(free)", r2: "v3", "stack slot": "v2 (c)" }, "r0")),
      },
      {
        title: "Reload before the last use",
        note: "<code>v5</code> takes <code>r0</code>. The final add needs <code>v2</code>, which is in memory, so the allocator emits a load from the stack slot into the free <code>r1</code>. The spill cost one store and one load. In a hot loop that is the difference the allocator works to avoid.",
        html: two("Code", pre(RA_CODE, [6, 7]), "Registers", kv({ r0: "v5, then v6", r1: "v2 (c)   <- load from the stack slot", r2: "(free)", "stack slot": "v2 (c)" }, "r1")),
      },
      {
        title: "The finished code",
        note: "Virtual registers are gone. Two memory instructions were added that appear nowhere in the IR. In BAML, 128-bit values that are live across a call are also forced into stack slots on purpose, so the collector can find them. That is the stack map from the runtime module.",
        html: pre(`str   r2, [sp]           ; spill c\nadd   r2, r0, r1         ; v3\nsub   r0, r0, r1         ; v4\nmul   r0, r2, r0         ; v5\nldr   r1, [sp]           ; reload c\nadd   r0, r0, r1         ; v6\nret`, [0, 4]),
      },
    ],
  },

  "atomic-lower": {
    title: "One field read, five possible instruction sequences",
    frames: [
      {
        title: "What BAML asks Cranelift for",
        note: "Reading <code>user.name</code> lowers to one IR instruction: a 128-bit atomic load carrying the <code>relaxed</code> flag that BAML's patched Cranelift adds. The IR is the same for every target. The instruction-selection rules decide what it costs. (IR text simplified.)",
        html: pre(AT_CLIF, [2]),
      },
      {
        title: "arm64, Apple Silicon: one instruction",
        note: "<code>has_lse2</code> is on, so the priority-3 rule from patch 2 matches. LSE2 guarantees that a load-pair on a 16-byte-aligned address reads both halves as one unit. No barrier, no loop.",
        html: two("Rule that fires", pre(`(rule 3 (lower (and (use_lse2)\n          (atomic_load $I128 flags addr)))\n  (if-let true (mem_flags_relaxed flags))\n  (load_acquire_128_lse2 flags addr true))`, [0, 2]), "Emitted (from PATCHES.md)", pre(`ldp  x1, x2, [x0]`, [0])),
      },
      {
        title: "arm64, Linux: a retry loop",
        note: "<code>has_lse2</code> is off, because not every arm64 Linux machine has it. Rules 3 and 2 do not match and the upstream rule fires. It uses an <b>exclusive pair</b>: load both words while asking the CPU to watch the address, then attempt a store that succeeds only if nobody else wrote in between. If it fails, loop. (Shape simplified.)",
        html: two("Rule that fires", pre(`(rule 1 (lower (atomic_load $I128 flags addr))\n  (load_acquire_128 flags addr))`, [0]), "Emitted (simplified)", pre(`again:\n  ldaxp x1, x2, [x0]      ; load pair, exclusive\n  stxp  w3, x1, x2, [x0]  ; try to write it back\n  cbnz  w3, again         ; interfered: retry`, [1, 2, 3])),
      },
      {
        title: "x86-64, default: a locked compare-and-swap",
        note: "The portable x86-64 way to touch 16 bytes atomically is <code>lock cmpxchg16b</code>. It is a compare-and-swap, so even a read has to be phrased as one, and it takes exclusive ownership of the cache line. BAML enables it with <code>has_cmpxchg16b</code> and leaves AVX off so the binary runs on any 64-bit x86 machine. (Shape simplified.)",
        html: two("Settings", kv({ has_cmpxchg16b: "true", has_avx: "false (default)" }), "Emitted (simplified)", pre(`mov   rax, [rdi]\nmov   rdx, [rdi + 8]       ; a guess at the current value\nmov   rbx, rax\nmov   rcx, rdx\nlock cmpxchg16b [rdi]      ; swap it with itself; on mismatch\n                           ; rdx:rax now holds the real value`, [4])),
      },
      {
        title: "x86-64 with AVX: one aligned vector load",
        note: "With <code>has_avx</code> set, patch 3's rule fires. An aligned 16-byte vector move reads the slot in one instruction. Two more instructions move the halves into general-purpose registers.",
        html: two("Settings", kv({ has_avx: "true (opt-in)" }, "has_avx"), "Emitted (from PATCHES.md)", pre(`vmovdqa xmm0, [rdi]\nvmovq   rax, xmm0          ; low half\nvpextrq rdx, xmm0, 1       ; high half`, [0])),
      },
      {
        title: "The matching store on Apple Silicon",
        note: "A relaxed store is one barrier and one store-pair. <code>dmb ishst</code> makes earlier stores, such as the ones that initialised the object being published, visible before this one. The lowering then appends the card mark, which the next page explains.",
        html: two("BAML lowering", pre(`atomic_store relaxed v9, v7\n(card mark for v7)`, [0]), "Emitted (from PATCHES.md)", pre(`dmb  ishst\nstp  x1, x2, [x0]`, [0, 1])),
      },
    ],
  },

  barrier: {
    title: "One reference store and its write barrier",
    frames: [
      {
        title: "The source and the instructions",
        note: "Every store of a value into a heap slot is lowered by <code>store_value_atomic</code>, which emits the store and then <code>emit_card_mark</code>. The right side shows the shape of the result on arm64 with LSE2. The assembly is simplified, the offsets are real: <code>card_table_bias</code> is at offset 32 in the worker.",
        html: two("Instructions", pre(BAR_ASM, []), "State", kv({ x0: "address of cache.latest", "x2:x1": "the value being stored", "card byte": "0xFF (clean)" })),
      },
      {
        title: "The store itself",
        note: "Two instructions: the publication barrier and the 16-byte store-pair from the atomics page. After this the field holds the new reference. If nothing else happened, the collector would have no idea an old object now points at a young one.",
        html: two("Instructions", pre(BAR_ASM, [1, 2]), "State", kv({ "cache.latest": "→ request", "card byte": "0xFF (clean)" }, "cache.latest")),
      },
      {
        title: "Find the card",
        note: "The heap is divided into 512-byte regions called <b>cards</b>. The <b>card table</b> is an array with one byte per card. Shifting the slot address right by 9 divides it by 512, which gives the card's index. The worker holds a pre-adjusted base pointer (the <em>bias</em>) so that <code>bias + (address &gt;&gt; 9)</code> is the byte's address with no subtraction.",
        html: two("Instructions", pre(BAR_ASM, [3, 4]), "State", kv({ x9: "card_table_bias", x10: "slot address >> 9", "card address": "x9 + x10" }, "card address")),
      },
      {
        title: "Read before writing",
        note: "The barrier reads the card byte first. Dirty is encoded as <code>0x00</code> and clean as <code>0xFF</code>. If the byte is already zero there is nothing to do and the branch skips ahead. Checking first avoids writing to a cache line that other cores are also reading, which would make them all reload it.",
        html: two("Instructions", pre(BAR_ASM, [5, 6]), "State", kv({ "card byte": "0xFF: not zero, fall through" }, "card byte")),
      },
      {
        title: "Mark it",
        note: "One byte store, in a block the compiler marks as cold. The encoding was chosen so arm64 can store the always-zero register <code>wzr</code> without first loading a constant. At the next minor collection the collector looks at every dirty card and scans the objects that overlap it.",
        html: two("Instructions", pre(BAR_ASM, [7]), "State", kv({ "card byte": "0x00 (dirty)" }, "card byte")),
      },
      {
        title: "The common case: the object is young",
        note: "Card bytes covering the nursery are initialised to dirty and never cleaned. So a store into a young object reads <code>0x00</code>, takes the branch, and writes nothing. The same holds for a second store into an old object whose card is already dirty. The barrier's usual cost is a load, a shift, a byte load, and a branch.",
        html: two("Instructions", pre(BAR_ASM, [5, 6, 8]), "State", kv({ "card byte": "0x00 already: skip the store" }, "card byte")),
      },
    ],
  },

  "throw-check": {
    title: "A thrown error crossing one call",
    frames: [
      {
        title: "The situation",
        note: "<code>load_user</code> calls <code>parse_user</code> inside a <code>catch</code>. <code>parse_user</code> is about to throw. Watch three fields of the worker struct, reached through the pinned register <code>x21</code>. The offsets 64, 80, and 96 are the real ones asserted in <code>bex2_abi/src/worker.rs</code>.",
        html: two("Caller (simplified)", pre(THROW_CALLER, [1]), "Worker struct", kv({ "+64 thrown_value": "null", "+80 thrown_context": "null", "+96 has_exception": "0" })),
      },
      {
        title: "The callee throws by writing to the worker and returning",
        note: "Throwing does not jump anywhere. The error value and its context are stored in the worker, <code>has_exception</code> is set, and <code>parse_user</code> returns to its caller like any other function. Its return value is a zero placeholder that nobody will read.",
        html: two("Caller (simplified)", pre(THROW_CALLER, [1]), "Worker struct", kv({ "+64 thrown_value": "→ ParseError { .. }", "+80 thrown_context": "→ Context { .. }", "+96 has_exception": "1" }, "+96 has_exception")),
      },
      {
        title: "The caller looks at the flag",
        note: "The two instructions after the call are the <code>emit_exception_check</code> the compiler places after every call that can throw: load <code>has_exception</code>, branch if it is not zero. On the normal path this is a load and a branch that is not taken.",
        html: two("Caller (simplified)", pre(THROW_CALLER, [2, 3]), "Worker struct", kv({ "+64 thrown_value": "→ ParseError { .. }", "+80 thrown_context": "→ Context { .. }", "+96 has_exception": "1  -> branch taken" }, "+96 has_exception")),
      },
      {
        title: "With a handler: move the error into locals and clear the worker",
        note: "MIR gave this call an <code>unwind</code> block with <em>landing</em> information: which local receives the error and which receives the context. The cold block copies both out of the worker, writes null back, clears the flag, and jumps to the <code>catch</code> body. The error is now an ordinary local variable.",
        html: two("Caller (simplified)", pre(THROW_CALLER, [6, 7, 8, 9, 10]), "Worker struct", kv({ "+64 thrown_value": "null", "+80 thrown_context": "null", "+96 has_exception": "0" }, "+96 has_exception")),
      },
      {
        title: "Without a handler: return and let the next frame check",
        note: "If <code>load_user</code> had no <code>catch</code>, its cold block would leave the worker fields alone and return a zero placeholder. Its own caller runs the same two-instruction check. The error climbs the stack one ordinary return at a time until a frame has a handler or the task ends.",
        html: two("Cold block with no handler (simplified)", pre(`on_error:\n  mov  x0, #0\n  mov  x1, #0\n  ret                 ; has_exception is still 1`, [3]), "Worker struct", kv({ "+64 thrown_value": "→ ParseError { .. }", "+80 thrown_context": "→ Context { .. }", "+96 has_exception": "1" })),
      },
    ],
  },

  tlab: {
    title: "Bump allocation in a TLAB, then the slow path",
    frames: [
      {
        title: "Each worker thread owns a private buffer",
        note: "A <b>TLAB</b> (thread-local allocation buffer) is a chunk of the nursery that belongs to one worker thread. By default it is 64 KiB. Because only one thread allocates from it, no lock or atomic instruction is needed. Two fields in the worker describe it: <code>tlab_bump</code> at offset 0 and <code>tlab_limit</code> at offset 8.",
        html: cap("This worker's TLAB (64 KiB)") + strip([["free: 65536 bytes", "free", 1]]) + kv({ "worker.tlab_bump": "start", "worker.tlab_limit": "start + 65536" }),
      },
      {
        title: "Allocate a User: add 64 to the cursor",
        note: "<code>User { name, age }</code> needs a 32-byte object prefix and two 16-byte slots: 64 bytes. Generated code loads both fields, checks that <code>limit - bump &gt;= 64</code>, stores <code>bump + 64</code> back, and uses the old <code>bump</code> as the object's address. That is the whole allocation. This is <b>bump allocation</b>.",
        html: cap("This worker's TLAB") + strip([["User: 64 B", "new", 1], ["free", "free", 8]]) + kv({ "object address": "start", "worker.tlab_bump": "start + 64", "worker.tlab_limit": "start + 65536" }, "worker.tlab_bump"),
      },
      {
        title: "A thousand objects later",
        note: "Every allocation moved the cursor forward. Nothing was searched and nothing was freed. Most of these objects are already garbage, and nobody has noticed yet. The buffer is nearly full.",
        html: cap("This worker's TLAB") + strip([["in use: 65504 bytes", "used", 16], ["32 B", "free", 1]]) + kv({ "worker.tlab_bump": "start + 65504", "worker.tlab_limit": "start + 65536", "room left": "32 bytes" }, "room left"),
      },
      {
        title: "The check fails: call the runtime",
        note: "The next 64-byte request does not fit. The inline check branches to a cold block that calls <code>baml_rt_alloc(worker, 64)</code>. This is the only point where allocation leaves generated code.",
        html: two("Generated code", pre(`rem  = limit - bump          ; 32\nfits = rem >= 64             ; false\nbrif fits, fast, slow\nslow:\n  ptr = call baml_rt_alloc(worker, 64)`, [1, 4]), "Runtime", pre(`fn alloc_raw_with_noscan(size) {\n    loop {\n        // 1. bump inside the TLAB\n        // 2. refill the TLAB\n        // 3. collect, then retry\n    }\n}`, [2])),
      },
      {
        title: "Refill: carve a new buffer from the shared nursery",
        note: "The runtime's first answer is cheap. The nursery has its own shared cursor. The worker moves that cursor forward by one buffer's worth using a single <b>compare-and-swap</b>, an atomic instruction that updates a value only if no other thread changed it first. The worker now owns a fresh TLAB and the allocation succeeds inside it.",
        html: cap("The nursery, shared by all workers") + strip([["worker 0", "used", 2], ["worker 1", "used", 2], ["worker 0 (full)", "used", 2], ["worker 0: new TLAB", "new", 2], ["not handed out yet", "free", 6]]) + kv({ "heap.bump": "moved forward by 64 KiB (compare-and-swap)", "worker.tlab_bump / tlab_limit": "point into the new chunk" }, "heap.bump"),
      },
      {
        title: "The nursery itself is full: collect",
        note: "Eventually the shared cursor reaches the end of the nursery and the refill fails. Now the runtime runs a minor collection: every worker is stopped, survivors are copied out, and the nursery is empty again. The loop goes around once more and the refill succeeds. Objects over 8 KiB never enter this path. They go straight to the large-object space.",
        html: cap("The nursery") + strip([["worker 0", "used", 3], ["worker 1", "used", 3], ["worker 0", "used", 3], ["worker 2", "used", 3], ["worker 1", "used", 3], ["full", "warn", 1]]) + pre(`// 3. Nursery exhausted: trigger fast Minor GC\nself.collect_minor(aligned);`, [1]),
      },
    ],
  },

  major: {
    title: "A major collection of one Immix block",
    frames: [
      {
        title: "A block is 256 lines",
        note: "The old generation is made of 32 KiB <b>blocks</b>. Each block is divided into 128-byte <b>lines</b>, 256 per block. The picture shows twelve lines of one block. Objects are placed end to end and may span lines. A side table holds one mark byte per line, kept outside the block.",
        html: cap("Objects in the block (12 of 256 lines shown)") + LINES(["A", "A", "B", "C", "C", "C", "D", "E", "E", "F", "", ""], ["used", "used", "used", "used", "used", "used", "used", "used", "used", "used", "free", "free"]) + cap("Line mark table") + LINES(["1", "1", "1", "1", "1", "1", "1", "1", "1", "1", "0", "0"], []),
      },
      {
        title: "Step 1: clear every mark",
        note: "All workers are stopped. The collector resets the mark bits and line marks of every block in use. From here on, an object is considered dead until proven alive.",
        html: cap("Objects in the block") + LINES(["A", "A", "B", "C", "C", "C", "D", "E", "E", "F", "", ""], ["used", "used", "used", "used", "used", "used", "used", "used", "used", "used", "free", "free"]) + cap("Line mark table") + LINES(["0", "0", "0", "0", "0", "0", "0", "0", "0", "0", "0", "0"], []),
      },
      {
        title: "Step 2: trace from the roots and mark",
        note: "Starting from the stacks and globals, the collector follows every reference. For each object it reaches it calls <code>mark_object</code>, which sets the object's mark bit and sets the mark byte of every line the object touches. A, C, and E are reachable here. B, D, and F are not.",
        html: cap("Objects in the block") + LINES(["A", "A", "B", "C", "C", "C", "D", "E", "E", "F", "", ""], ["new", "new", "", "new", "new", "new", "", "new", "new", "", "free", "free"]) + cap("Line mark table") + LINES(["1", "1", "0", "1", "1", "1", "0", "1", "1", "0", "0", "0"], ["new", "new", "", "new", "new", "new", "", "new", "new", "", "", ""]),
      },
      {
        title: "Step 3: sweep by reading the line table",
        note: "The collector does not visit dead objects. It reads the line table: a line with mark 0 is free. This block has free lines between live ones, so it is classified <code>Recyclable</code>. A block with no live objects becomes <code>Free</code> and its memory can be returned to the operating system. A block with no free lines is <code>Full</code>.",
        html: cap("Objects in the block") + LINES(["A", "A", "B", "C", "C", "C", "D", "E", "E", "F", "", ""], ["used", "used", "dead", "used", "used", "used", "dead", "used", "used", "dead", "free", "free"]) + cap("Line mark table") + LINES(["1", "1", "0", "1", "1", "1", "0", "1", "1", "0", "0", "0"], ["", "", "warn", "", "", "", "warn", "", "", "warn", "warn", "warn"]) + kv({ "block state": "Recyclable" }, "block state"),
      },
      {
        title: "Free lines are reused by bump allocation",
        note: "When later minor collections promote survivors into the old generation, they are bump-allocated into runs of free lines in recyclable blocks. No free list of individual objects exists. This is the idea of Immix: mark at line granularity, then allocate into the holes with a cursor.",
        html: cap("Objects in the block, later") + LINES(["A", "A", "G", "C", "C", "C", "H", "E", "E", "J", "J", ""], ["used", "used", "new", "used", "used", "used", "new", "used", "used", "new", "new", "free"]) + cap("Line mark table") + LINES(["1", "1", "1", "1", "1", "1", "1", "1", "1", "1", "1", "0"], ["", "", "new", "", "", "", "new", "", "", "new", "new", ""]),
      },
      {
        title: "Sparse blocks can be emptied",
        note: "Holes of one line are only useful for small objects. If at least four blocks are less than 25% live, the major collection also <b>defragments</b>: it copies the live objects out of those blocks into fresh ones, leaves a forwarding record at each old address, rewrites every pointer that referred to them, and resets the emptied blocks to <code>Free</code>. The copying is capped at 4 MiB per collection.",
        html: cap("A sparse block before") + LINES(["", "K", "", "", "", "", "L", "", "", "", "", ""], ["free", "used", "free", "free", "free", "free", "used", "free", "free", "free", "free", "free"]) + cap("After evacuation: the whole block is Free") + LINES(["", "", "", "", "", "", "", "", "", "", "", ""], ["free", "free", "free", "free", "free", "free", "free", "free", "free", "free", "free", "free"]) + kv({ "K, L": "copied into another block; pointers rewritten" }, "K, L"),
      },
    ],
  },

  ctxswitch: {
    title: "A context switch, register by register (arm64)",
    frames: [
      {
        title: "Before: the CPU is running your task",
        note: "One OS thread has two stacks in play. Its own stack, where the scheduler's Rust code runs, and the task's stack, where generated code runs. The stack pointer <code>sp</code> says which one is current. <code>x21</code> is the pinned register holding the worker.",
        html: STACKS({ "frame: main": "...", "frame: fetch_user": "id = 42, retries = 3", "": "(sp points here)" }, { sp: "→ task stack", x21: "→ worker 2", "scheduler stack": "enter_task's saved registers (160 bytes)", "worker.scheduler_sp": "→ scheduler stack" }),
      },
      {
        title: "Generated code calls a parking stub",
        note: "The future is not ready, so generated code calls <code>baml_rt_await_slow</code>. That function is three instructions of hand-written assembly: put the operation code in <code>w9</code>, clear <code>x3</code>, and branch to the shared routine <code>return_to_scheduler</code>. The arguments stay where the call put them, in <code>x0</code> to <code>x2</code>.",
        html: two("bex2_scheduler/src/switch.rs", pre(`pub unsafe extern "C" fn baml_rt_await_slow(...) {\n    naked_asm!(\n        "mov x3, xzr",\n        "mov w9, #{OP}",\n        "b {ret_sched}",\n        OP = const PARK_OP_AWAIT_SLOW,\n        ret_sched = sym return_to_scheduler,\n    );\n}`, [2, 3, 4]), "Registers", kv({ "x0, x1": "the future (header, payload)", x2: "shielded flag", w9: "PARK_OP_AWAIT_SLOW", x30: "return address inside fetch_user" }, "w9")),
      },
      {
        title: "Save the task's registers on the task's own stack",
        note: "The calling convention says a function must preserve <code>x19</code> to <code>x28</code>, the frame pointer <code>x29</code>, and <code>d8</code> to <code>d15</code>. So those, plus the return address <code>x30</code>, are everything the task needs to continue later. They are pushed as one 176-byte <b>switch frame</b>. <code>x21</code> is not saved: the task may wake up on a different worker.",
        html: two("Assembly", pre(SW_SAVE, [1, 2, 3, 4, 5, 6, 7]), "Task stack", kv({ "frame: main": "...", "frame: fetch_user": "id = 42, retries = 3", "switch frame (176 bytes)": "x29, x30, x19, x20, x22-x28, result slots, d8-d15" }, "switch frame (176 bytes)")),
      },
      {
        title: "Record where the task stopped, then swap stack pointers",
        note: "The current <code>sp</code> is stored into the task struct, with the operation code and its arguments. Then <code>sp</code> is loaded from <code>worker.scheduler_sp</code>. That single <code>mov sp, x11</code> is the context switch. The task's frames are not copied or touched. They stay where they are, and nothing is running on them.",
        html: two("Assembly", pre(SW_SWAP, [4, 5, 9, 10]), "State", kv({ "task.sp": "→ top of the switch frame", "task.park_op": "AWAIT_SLOW", "task.park_val0": "the future", sp: "→ scheduler stack" }, "sp")),
      },
      {
        title: "Return into the scheduler",
        note: "The routine restores the scheduler's own saved registers from the OS thread's stack and executes <code>ret</code>. That returns from the <code>enter_task</code> call the scheduler made when it started this task. From the scheduler's point of view, a function call has come back. It reads <code>task.park_op</code> to learn why, registers the task as a waiter on the future, and looks for other work.",
        html: STACKS({ "frame: main": "...", "frame: fetch_user": "id = 42, retries = 3", "switch frame": "176 bytes (parked)" }, { sp: "→ scheduler stack", "running": "scheduler: handle_await_slow, then find_runnable", x21: "→ worker 2" }, null, "running"),
      },
      {
        title: "Later: enter_task switches back",
        note: "The future completes and the task is put on a run queue. Some worker, possibly a different one, calls <code>enter_task(worker, task)</code>. It saves the scheduler's registers, sets <code>x21</code> to <em>this</em> worker, loads <code>sp</code> from <code>task.sp</code>, pops the switch frame, and branches to the saved return address. The result of the await arrives in <code>x0</code> and <code>x1</code>, loaded from the two result slots.",
        html: two("Assembly", pre(SW_ENTER, [4, 5, 6, 9, 11, 12]), "State", kv({ sp: "→ task stack", x21: "→ worker 0 (a different thread)", "x0, x1": "the awaited value", pc: "the instruction after the call in fetch_user" }, "x21")),
      },
    ],
  },

  await2: {
    title: "One await: ready and pending",
    frames: [
      {
        title: "What the compiler emits for an await",
        note: "An <code>await</code> lowers to a test with two outcomes. The fast block is inline. The slow block is marked cold, so it is laid out away from the hot path. (IR simplified from the <code>Terminator::Await</code> lowering.)",
        html: pre(AWAIT_CODE, [1, 2, 3]),
      },
      {
        title: "Case 1: the future already has its value",
        note: "The task that produced the value finished earlier and stored state 1, <code>FUTURE_READY</code>. The comparison succeeds. One 128-bit load reads the value out of the future object. No call was made, the scheduler was not involved, and the task keeps its worker thread.",
        html: two("Generated code", pre(AWAIT_CODE, [5, 6]), "Future object", kv({ state: "1 (FUTURE_READY)", value: "User { .. }", "runtime calls": "0" }, "runtime calls")),
      },
      {
        title: "Case 2: the future is pending",
        note: "Any state other than 1 takes the slow block: pending, error, or cancelled. Generated code calls <code>baml_rt_await_slow</code>, the assembly stub from the context-switch animation. The task's registers are saved and control arrives in the scheduler with <code>park_op = AWAIT_SLOW</code>.",
        html: two("Generated code", pre(AWAIT_CODE, [8, 9]), "Future object", kv({ state: "0 (pending, nobody waiting)", value: "(none yet)" })),
      },
      {
        title: "The scheduler checks again, then parks the task",
        note: "Between the inline test and this point the future may have completed on another thread. <code>handle_await_slow</code> re-reads the status. If it is settled, the result is delivered and the same task continues immediately. If it is still pending, the scheduler attaches a <b>waiter node</b> naming this task to the future, and the worker goes to find another runnable task. The future's state word doubles as the head of the waiter list: 0 or a pointer both mean pending.",
        html: two("Scheduler", pre(`if future_status(fut) != FUTURE_PENDING {\n    self.deliver_settled_future(worker, task, fut);\n    return StepNext::ContinueSameTask;\n}\n...\nif self.park_on_single_future(slot, worker, task, shielded) {\n    StepNext::YieldToScheduler\n}`, [5, 6]), "Future object", kv({ state: "→ WaiterNode { task: fetch_user }", meaning: "a pointer here still counts as pending", value: "(none yet)" }, "state")),
      },
      {
        title: "The producer finishes and wakes the waiter",
        note: "When the task behind the future completes, the runtime stores the value, sets the state, and walks the waiter list. Each waiting task is marked runnable and pushed onto a run queue.",
        html: two("Future object", kv({ state: "1 (FUTURE_READY)", value: "User { .. }", "waiter list": "taken and woken" }, "state"), "Run queue of some worker", strip([["fetch_user", "new"], ["", "free"], ["", "free"]])),
      },
      {
        title: "The task resumes after the call",
        note: "A worker pops the task and calls <code>enter_task</code>. Execution continues at the instruction after the call to <code>baml_rt_await_slow</code>, with the value in the result registers. Generated code checks <code>has_exception</code>, because awaiting a failed or cancelled future resumes with an error set, and then joins the fast path at the merge block.",
        html: pre(AWAIT_CODE, [9, 10, 11, 12, 13]),
      },
    ],
  },
};

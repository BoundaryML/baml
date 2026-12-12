# WebAssembly backend architecture

This document describes how BAML programs are compiled ahead of time to
WebAssembly and how the `bex2` runtime runs them. It is the reference for
anyone changing the wasm emitter, the wasm build of the runtime, or the host
bindings. Keep it current: when the implementation changes, change this file in
the same commit.

Status of each part is tracked in [Implementation status](#implementation-status).

## Goals

- Run every program the native Cranelift backend runs, with the same observable
  behavior, in browsers and in Node.
- Generated code runs at the speed of the wasm engine's optimizing compiler. No
  interpreter is involved.
- Small output. A packed program is one `.wasm` file that contains only the
  runtime code the program can reach.
- `reflect.package.compile` works inside wasm: the compiler runs in the module
  and the code it produces is loaded into the running program.
- File-system access goes through an in-memory virtual file system (VFS).

Non-goals for the first version: multiple worker threads, WASI, the component
model, and wasm64.

## Why a separate emitter

Cranelift compiles from wasm, not to it, so the wasm target cannot be another
Cranelift ISA. The wasm backend is a second code generator that consumes the
same `LinkedMirProgram` as `baml_cranelift` and reuses its target-independent
analysis (reachability, static data model, runtime symbol table). Only
instruction selection and the object container differ.

## Components

| Component | Role |
|---|---|
| Wasm emitter | Compiles `LinkedMirProgram` to a *program module*. |
| Runtime module | The `bex2_*` crates compiled by rustc to `wasm32-unknown-unknown`. Contains the collector, scheduler, builtins, VFS, and (optionally) the compiler. |
| Module linker | Combines the runtime module and a program module into one file for `baml pack`, and removes unreachable functions. |
| Host loader | A small JavaScript module that instantiates the wasm, supplies host imports (clock, random, HTTP, timers, module instantiation), and drives the scheduler from the event loop. |

## Module model

There are two kinds of wasm modules.

The **runtime module** owns the linear memory and the indirect function table
and exports them, together with every runtime entry point that compiled code
calls (`baml_rt_*`).

A **program module** is the emitter's output. It imports the memory, the table,
and the runtime entry points it uses. It defines the compiled BAML functions,
places its static data (type descriptors, constants, site table) in an active
data segment, and places its indirectly callable functions in an active element
segment.

A program module contains absolute addresses and absolute table indices. The
emitter takes them as input:

```rust
pub struct ModuleBases {
    /// First byte of linear memory reserved for this module's static data.
    pub data_base: u32,
    /// First table slot reserved for this module's functions.
    pub table_base: u32,
    /// First site id reserved for this module (see "Sites").
    pub site_base: u32,
}
```

This avoids relocation records and position-independent code. The two loading
modes supply the bases differently:

- **Static (`baml pack`).** The linker reads the runtime module, reserves a data
  region and table slots after the runtime's own, compiles the program against
  those bases, and writes a single merged module. Function, type, and global
  indices of the program module are renumbered during the merge. Imports that
  resolve to runtime exports become direct calls.
  `baml_wasm::link::RuntimeModuleInfo::parse` supplies the bases:
  `data_base` is the runtime memory's initial size in bytes (the first byte
  past everything the runtime owns), `table_base` is the runtime table's
  initial length, and `site_base` is 1. Rust's allocator on
  `wasm32-unknown-unknown` obtains heap memory only through `memory.grow`, so
  bytes at and beyond the initial size are free; the linker raises the
  initial size to cover the program's data, and later `memory.grow` calls
  return pages past it.
- **Dynamic (playground, `reflect.package.compile`).** The runtime is already
  instantiated. It reserves a data region from its allocator, grows the table,
  compiles against those bases, and asks the host to instantiate the new module
  with the runtime's exports as imports.

Both modes use the same emitter output. The merged form is a pure function of
the two input modules.

## Wasm features

The emitter uses multi-value, mutable globals, bulk memory, sign extension,
non-trapping float-to-int, and tail calls. All are available in current
browsers, Node 22, and Wasmtime. It does not use threads, SIMD, exceptions,
WasmGC, JSPI, or stack switching.

## Values

A BAML value is the 16-byte `bex2_heap_types::Value`: a 64-bit header and a
64-bit payload. Heap pointers are 32 bits and are stored zero-extended in the
payload.

### One layout for both pointer widths

Every structure that compiled code reads or writes (heap objects, the worker
header, `HookStepOut`, the static tables, the export table) has the same byte
layout on wasm32 as on 64-bit native targets. Pointer and `usize` fields in
those structures occupy a fixed 8-byte slot; on wasm32 the pointer is in the low
four bytes and the high four bytes are zero. Lengths and counts are `u64`.

In Rust these fields are `bex2_heap_types::Word64<T>`: a transparent wrapper on
64-bit targets, and on 32-bit targets `T` followed by four zero bytes, aligned
to 8. `ThinPtr` is built on it, so every structure that holds a `ThinPtr`,
`ThinArc`, or `SharedStr` follows the rule without further annotation. A few
Rust-only types that compiled code never reads (`TyTemplate`, `RealizedTy`, and
the arena metadata that embeds them) have target-dependent sizes and no
exported offsets.

This rule exists because the emitter runs on two kinds of host. `baml pack` on a
64-bit machine cross-compiles to wasm32, and `reflect.Package.compile` runs the
emitter inside wasm32. With one layout, both use the layout constants exported
by `bex2_abi` directly, and the existing `const` layout assertions check the
wasm32 build.

Values cross the C ABI as `(u64, u64)` pairs, never as `usize` pairs.

Inside a compiled function, each MIR local has a *representation*:

| Representation | Wasm locals | Used for |
|---|---|---|
| `Value` | `(i64 header, i64 payload)` | Locals whose static type does not determine the header. |
| `I64`, `F64` | one `i64` / `f64` | Locals statically known to be `int` / `float`. |
| `Bool` | one `i32` | Locals statically known to be `bool`. |
| `Ptr` | one `i32` | Locals statically known to hold one heap object kind. |

The first version may assign `Value` to every local. The lowering code is
written against the representation abstraction so that narrower
representations can be turned on per type without restructuring.

There are no 128-bit atomics in wasm. With one worker, every atomic load and
store of a `Value` is two plain 64-bit accesses.

## Linear-memory frames

Wasm locals and the wasm call stack are not addressable, so the collector
cannot find roots in them and the scheduler cannot switch them. Compiled code
therefore keeps the state that must survive a call in a frame on a *task
stack* in linear memory.

Each task owns a stack region that grows down. Every compiled BAML function
takes the caller's frame pointer as its first parameter:

```
(func $f (param $fp i32) (param ...) (result ...))
```

A function that needs a frame of `S` bytes computes `my = fp - S` once and
passes `my` to its callees. No global stack pointer is updated on call or
return. Frames are contiguous: a callee's frame ends where its caller's begins.
A function that needs no frame passes `fp` through unchanged and is invisible
to the stack walker.

Frame layout, from `my` upward:

| Offset | Contents |
|---|---|
| 0 | `site: u32`, the id of the call site currently executing in this frame |
| 4 | reserved, zero |
| 8 | one 8-byte slot, usable for a scalar or raw-pointer spill |
| 16.. | scratch space for argument arrays and out-parameters passed to runtime calls |
| .. | spill slots: 16 bytes at 16-byte alignment for `Value`, 8 bytes for scalars and raw pointers |

Scratch space comes before the spill slots so that the lowering gets a fixed
offset when it reserves scratch space, before planning has decided which
locals to spill. Scratch space is not listed in any reference map. A raw
pointer is spilled as an 8-byte word with the pointer in the low four bytes and
zero in the high four.

Frame sizes are multiples of 16 and task stacks are 16-byte aligned, so every
`Value` slot is 16-byte aligned, as `Value` requires.

A function has a frame if any value is live across a safepoint call, if it has
a suspendable call site, if it needs scratch space, or (when
`RuntimeConfig::frame_for_every_call` is set, the default) if it makes any
non-tail call that may collect or suspend. A function without a frame stores no
site ids: its own `my` equals `fp`, which is the caller's frame.

Before allocating a frame the function compares `my` with
`worker.stack_limit` and raises `baml.panics.StackOverflow` if it would cross
it. Every function that makes a call other than a tail call has a frame, so
recursion depth is bounded by the task stack and the program fails with a BAML
panic before the engine's own call stack overflows.

The engine's own call stack (about 984 KB in Node and Chrome) also holds every
active BAML call, and a baseline compiler such as V8's Liftoff gives each wasm
local a slot there: a call costs the engine about 10 bytes per wasm local plus
a fixed overhead, independent of the linear-memory frame. A function with many
values can have thousands of wasm locals, so without accounting the engine
stack overflowed first and trapped the module: a one-argument function trapped
at depth 3929, and a function with 100 string locals at depth 23. Each frame
therefore also reserves an *engine charge*, unused space above its spill slots
(`plan::engine_frame_charge`): `(128 + 10 × locals) × 256 KiB / 512 KiB`,
rounded to 16. With the default 256 KiB task stack, BAML frames then use at
most about 512 KiB of engine stack before `StackOverflow` is raised. Measured
limits at the default task stack in Node 22:

| Frame shape | Depth of the catchable `StackOverflow` |
|---|---|
| One `int` argument | 1485 |
| Recursion through a closure | 1474 |
| Method recursion | 1247 |
| `to_string` hook recursion (through interpolation) | 175 |
| Four arguments and four live values, with suspension | 159 |
| 100 live `int` values | 54 |
| 100 live `string` values | 7 |

Native stacks are much deeper (all of these run to at least 100,000 natively).
A `task_stack_size` of 512 KiB doubles the limits and still raises
`StackOverflow`; at 1 MiB, wide frames trap again (100 `int` values at depth
116). The small limits for wide frames come from the number of wasm locals
(4620 for 100 live strings); see [Open issues](#open-issues).

### Sites

A *site* is a call instruction that is a safepoint: a call to a BAML function,
or a call to a runtime entry point that can allocate, call back into BAML, or
suspend. Each site has a module-local index; its global id is
`site_base + index`. Site id 0 is never assigned, so `site_base` is at least 1.
Within a function the suspendable sites are numbered first, so the resume
dispatch is a dense `br_table`.

A call that may neither collect nor suspend is not a site. It gets no spills,
no site id store, and no `worker.top_fp` store; it may still check for an
exception.

The program module's static data contains a site table. Each entry holds:

- the frame size of the enclosing function,
- the table index of the function's resume thunk (zero if the site cannot
  suspend),
- the list of spill slots that hold live heap references at this site, with a
  flag per slot saying whether it is a 16-byte `Value` or a raw pointer.

When a module is loaded it registers its site table with the runtime, which
keeps a flat array indexed by site id. Site id 0 is reserved and means "no
frame / invalid", so `site_base` is at least 1.

The table is a sequence of little-endian `u32` words. The runtime validates it
once at registration and then reads it in place, without allocating:

| Words | Contents |
|---|---|
| 0 | format version, `1` |
| 1 | `L`, total length of the table in words, header included |
| 2 | `N`, number of sites in the module |
| 3 .. 3+3N | `N` site entries of three words; entry `i` describes local index `i` |
| 3+3N .. L | slot lists |

A site entry holds:

| Word | Contents |
|---|---|
| +0 | frame size in bytes: a multiple of 16, at least 16 and at most `MAX_FRAME_SIZE` (1 MiB) |
| +1 | table index of the resume thunk, 0 if the site cannot suspend |
| +2 | word index, from the start of the table, of the site's slot list |

A slot list is a count `C` followed by `C` slot words. Sites with the same
slots may share one list. A slot word is the byte offset of a reference slot
from the frame pointer, with bit 0 set (`STACK_MAP_VALUE`) for a 16-byte `Value`
and clear for an 8-byte raw heap pointer. A `Value` slot's offset is a multiple
of 16 and at least 16; a raw-pointer slot's offset is a multiple of 8 and at
least 8; every slot ends within the frame; and no two slots of one list
overlap, in whatever order the list gives them. A raw-pointer slot holds the
pointer in its low 4 bytes and zero in its high 4 bytes.

The frame size bound is far above any real frame (compiled frames are at most
a few hundred kilobytes, and the default task stack is 256 KiB) and keeps
`fp + frame_size` from wrapping a 32-bit address for any frame pointer inside
a task stack.

The format is defined in `bex2_heap_types::site_table`, which the emitter
reaches as `bex2_abi::site_table`: `SiteDesc`, `FrameSlot`, `SlotKind`,
`encode_site_table`, `SiteTable::parse`, and the constants `SITE_TABLE_VERSION`,
`SITE_TABLE_HEADER_WORDS`, `SITE_ENTRY_WORDS`, `SLOT_VALUE_BIT`,
`INVALID_SITE_ID`, `FRAME_ALIGN`, `FRAME_SITE_OFFSET`, and `MAX_FRAME_SIZE`. The registry is
`bex2_heap::frames`, which re-exports the format: `register_module_sites` (or
`register_module_sites_raw`, given only the table's address) registers a table,
and `lookup_site` returns a site's frame size, resume thunk index, and slots.

### Safepoint protocol

At a site, compiled code:

1. stores every live value that is not already in its spill slot,
2. stores the site id at `my + 0`,
3. for a runtime call or an indirect call, stores `my` in `worker.top_fp`,
4. makes the call and stores its results in their locals,
5. if the call may suspend, loads the status word and returns with dummy
   results if the suspending byte is set,
6. reloads live values from their spill slots, because the collector may have
   moved the objects they refer to,
7. if the call may throw, branches to the exception target if the status word
   is nonzero.

"Live" means live on entry to the normal successor or to the exception target,
so the exception target sees reloaded values. The reload comes before the
exception branch for that reason. A call's result locals are written even
when the call raises (with the zeros the callee returned, or with the resume
value on the resume path); an exception target must not rely on their earlier
values.

Values that are not heap references are spilled only at suspendable sites and
are not listed in the site's reference map.

The emitter avoids redundant work with two dataflow facts per program point:
whether a local's spill slot is current, and whether `worker.top_fp` already
equals `my`.

### Root scanning

To scan a stack, the collector starts at the top frame pointer and repeats:
read the site id at the frame pointer, look up the site entry, visit the listed
slots, add the frame size. It stops at the stack base. The top frame pointer is
`worker.top_fp` for the running task and the saved `sp` for a suspended task.

`bex2_heap::walk_frame_stack(top_fp, stack_base, visitor)` implements this walk.
It passes `Value` slots to the visitor's `visit_value` and raw-pointer slots to
`visit_word`. A frame with site id 0 or an unregistered id, or a frame whose
end (`fp + frame_size`, computed with overflow checking) would pass the stack
base, stops the walk before its slots are visited and fails a debug
assertion.

Entry trampolines (runtime to BAML) pass `worker.top_fp` as the callee's `fp`
and restore `worker.top_fp` to that value when the callee returns, so frames
that have returned are never scanned.

## Suspension

Tasks are stackful on native targets. In wasm a suspended task consists of its
frames in linear memory; there is no suspended wasm stack.

The worker has a status word: the 8 bytes at
`OS_WORKER_HAS_EXCEPTION_OFFSET` (also named `OS_WORKER_STATUS_OFFSET`). Byte 0
(`OS_WORKER_EXCEPTION_PENDING_OFFSET`, mask `WORKER_STATUS_EXCEPTION_MASK`) is
nonzero when an exception is pending (as on native targets) and byte 1
(`OS_WORKER_SUSPENDING_OFFSET`, mask `WORKER_STATUS_SUSPENDING_MASK`) is nonzero
when the task is suspending (wasm only). Compiled code reads both with one
`i32.load16_u`. `worker.top_fp`, `worker.resume_value`, and the 32-bit fuel
counter are at `OS_WORKER_TOP_FP_OFFSET`, `OS_WORKER_RESUME_VALUE_OFFSET`, and
`OS_WORKER_FUEL_OFFSET`.

A runtime call that must suspend the task (await on a pending future, sleep,
I/O wait) records the park operation, saves `worker.top_fp` (which compiled
code set to `my` before the call) as the task's stack pointer, sets the
suspending byte, and returns. The driver clears the suspending byte before it
resumes the task. If both bytes are set, suspension takes precedence. After
every site,
compiled code loads the status; if it is suspending, the function returns
immediately with dummy results. Every frame on the wasm stack does the same, so
control returns to the scheduler's driver loop with all frames intact in linear
memory.

To resume a task, the driver looks up the site of the top frame and calls that
function's *resume thunk* through the table. The thunk calls the function with
`fp = my | 1` and zeros for the other parameters. Frame pointers are 16-byte
aligned, so the low bit is free; a function with suspendable sites tests it on
entry, which costs one test of a local on the normal path. In resume mode the
function recovers `my`, dispatches on the site index to the landing code for
that site, loads the call's result from `worker.resume_value`, and continues at
the status check as if the call had just returned. `worker.resume_value` always
holds a boxed `Value`; the landing code converts it to the representation the
site expects. The landing code then reloads
live values from the frame as usual.

Only the top frame is resumed. When a resumed function returns, its thunk
boxes the result, stores it in `worker.resume_value`, and returns to the driver. The driver pops
the frame and resumes the next one, which is waiting at the site where it
called the function that just returned. Resuming a task is constant time
regardless of stack depth, and the wasm stack stays shallow.

If a resumed function suspends again, the frames it created sit below its own
frame and the same protocol applies. If it finishes with an exception pending,
the driver resumes the caller with the status unchanged and the caller's status
check transfers to its handler. A tail call from a resumed function works
without special handling, because the callee's frame replaces the caller's and
the callee's results return to the thunk.

A function has suspendable sites if it contains a suspending runtime operation,
a preemption poll, a direct call to a function that can suspend, or an
indirect call. A function can suspend if it has suspendable sites or
tail-calls a function that can suspend. This is computed per program, before
lowering, from the MIR and the plan. If lowering then finds a suspending site
in a function the analysis marked as non-suspending, `compile` marks that
function as suspending and lowers the program again.

Before taking the stack-overflow path, the prologue stores the incoming `fp`
in `worker.top_fp`, so the runtime call that raises the exception sees a
walkable stack (the new frame does not exist yet). The overflow path calls
`baml_rt_safepoint_or_overflow`, which raises `StackOverflow`, and the function
returns with the exception pending. The prologue does not poll for a yield. A tail call to a runtime
import or through the table stores the incoming `fp` in `worker.top_fp` for the
same reason.

Trampolines (the uniform entry points used for indirect calls and for calls from
the runtime) have no frame and no resume entry. A trampoline reads the callee's
`fp` from `worker.top_fp`, unpacks arguments, and calls the function. If the
callee suspends, the trampoline returns like any other frame. When the callee
later completes, its resume thunk delivers the boxed result, which is what the
trampoline would have produced.

### Preemption

Native code polls for preemption in every function prologue and on every loop
back edge, and a monitor thread requests the yield. Wasm has one thread, so
compiled code keeps only the back-edge poll, driven by a fuel counter in the
worker. When the counter runs out, the poll calls the runtime, which may ask the
task to yield. This keeps a busy loop from starving other tasks and lets the
driver return to the host event loop on a time slice. The poll is a suspendable
site; its spill code is on the cold path. `CompileOptions::preemption_polls`
turns the back-edge poll on (the default) or off.

A loop written as tail recursion has no back edge, and its tail calls use no
stack, so it would never poll. When polls are on, a direct tail call to a
function in the caller's own recursive component (the strongly connected
components of the direct call graph, self-calls included) polls before the
call, and such functions are treated as suspendable
(`suspend::analyze_may_suspend`).

Runtime code written in Rust cannot be suspended in the middle of a callback
into BAML. This restriction also exists on native targets (the
zero-Rust-frame invariant), and the runtime already expresses such operations
as resumable steps.

## Exceptions

Exceptions use the same mechanism as on native targets: the thrown value and
context are stored in the worker, the status word is set, and each call site
checks the status and branches to its handler block or returns. No wasm
exception-handling instructions are used.

## Control flow

MIR is a control-flow graph; wasm requires structured control flow. The emitter
builds its own graph from MIR in which every suspendable site is split into a
block ending in the call and a *post-call block* that performs the status check
and reloads. A resume entry block dispatches to *landing* blocks, one per
suspendable site, which load the delivered value into the call's result locals
and jump to the post-call block.

The graph is then made reducible: for every loop with more than one entry
(which includes every loop that contains a suspendable site), a dispatch block
becomes the single loop header and selects the real target from a label local.
This is the transformation LLVM's `WebAssemblyFixIrreducibleControlFlow` pass
performs. On the normal path such a loop pays one branch on a local per
iteration. Loops without suspendable sites are unaffected.

The reducible graph is converted to nested `block`, `loop`, and `br`
instructions with the dominator-tree algorithm from Ramsey, "Beyond Relooper"
(ICFP 2022). No code is duplicated. Branch conditions and switch indices are
held in `i32` locals; a two-way branch whose target is a label becomes
`br_if`, and a `br 0` that falls through to the end of a `block` or `if` arm is
removed.

## Runtime on wasm

The runtime runs one worker. The scheduler's run loop executes ready tasks until
none remain and then returns to the host. The host calls back into the module
when a timer fires or an I/O operation completes, which marks tasks ready and
re-enters the run loop. Nothing in the module blocks.

Thread, context-switch, virtual-memory, and OS polling code is compiled out on
wasm. The collector obtains memory by growing the linear memory. Sections
[Runtime port](#runtime-port), [Host interface](#host-interface),
[Virtual file system](#virtual-file-system), and
[Runtime compilation](#runtime-compilation) give the details.

## Calling conventions

| Kind | Wasm signature |
|---|---|
| Internal BAML function | `(fp: i32, [closure: i32], type args as (i64, i64)*, params...) -> results`. Each parameter and the result use the representation chosen by `CallValAbi`: `(i64, i64)` for boxed values, one `i64`, `f64`, or `i32` for unboxed scalars. |
| Trampoline (`TrampolineFn`) | `(worker: i32, args: i32, argc: i32, out: i32, type_args: i32, ntypeargs: i32)`, no result. The same type is used for every indirect call and for class hook adapters. |
| Resume thunk | `(my: i32)`, no result. |
| Cleanup hook | `(worker: i32, obj: i32)` |
| Runtime import | The wasm32 C ABI lowering of the Rust `extern "C"` signature: pointers and `usize` are `i32`, `u64`/`i64` are `i64`, `u8`/`bool` are `i32`, a `Value` parameter is two `i64`s, and a `Value` result is returned through a hidden first pointer parameter. A runtime function that returns a `Value` returns `bex2_abi::ValueParts` (`#[repr(C)]`, two `u64`). A nullable object pointer parameter is `*const u8`, not `Option<ThinPtr<T>>`, which is an 8-byte struct passed in memory on wasm32. `baml_wasm::link::runtime_import_signature` computes the lowering from a `RUNTIME_IMPORTS` entry, and `check_runtime_imports` compares the whole table with a runtime module's exports. The test `bex2_runtime/tests/wasm_abi_drift.rs` checks every entry of `baml_native_plan::runtime_imports` against the Rust definitions. `baml_rt_main` is native only. |

The worker is a static in the runtime module, exported as the immutable global
`BAML_WASM_WORKER`. Program modules import that global and pass it where the
runtime ABI expects the worker pointer.

Table index 0 is never a valid function, because the runtime stores code
pointers in `NonNull` fields.

Arrays of pointers that compiled code builds for the runtime use the wasm32
pointer width, 4 bytes per element. `baml_rt_dispatch_binary_op` receives its
ten operator-interface pointers this way. Pointers stored in heap objects use
the 8-byte heap layout, and compiled code reads them with `i32.load` of the low
word.

## Program descriptor

A program module exports one immutable `i32` global, `BAML_PROGRAM`, holding
the address of a descriptor in its data segment. The runtime reads everything
it needs about the module from the descriptor, so loading a module is one call
(`baml_wasm_register_program(descriptor)`) in both the merged and the
dynamically instantiated form.

The descriptor is a sequence of little-endian `u32` words:

| Word | Contents |
|---|---|
| 0 | descriptor version, `1` |
| 1 | address of the Borsh-encoded `StaticProgramMetadata` |
| 2 | its length in bytes |
| 3 | address of the function-pointer array (8-byte slots, table index in the low 4 bytes) |
| 4 | number of entries in that array |
| 5 | address of `StaticRuntimeTables` |
| 6 | address of the site table |
| 7 | `site_base` |
| 8 | number of sites |
| 9 | table index of the init trampoline, 0 if the module has no init |
| 10 | address of the export table, 0 if none |
| 11 | address of the pack dispatch table, 0 if none |
| 12 | number of global slots the program uses |
| 13 | `data_base` |
| 14 | data length in bytes |
| 15 | `table_base` |
| 16 | number of table slots |

Version 2 (`PROGRAM_DESCRIPTOR_VERSION_2`, `bex2_abi::program_descriptor`)
keeps words 0 to 16 and appends:

| Word | Contents |
|---|---|
| 17 | flags: `PD_FLAG_DYNAMIC` (1) for a module instantiated at run time, `PD_FLAG_CAN_COMPILE` (2) for a host module that embeds its image |
| 18 | address of the Borsh-encoded `StaticLinkKeys` |
| 19 | its length in bytes |
| 20 | runtime package id of the module's own package (dynamic modules) |
| 21 | first `TypeDefId` the module defines |
| 22 | number of `TypeDefId`s it defines |
| 23 | first global slot it defines |
| 24 | number of global slots it defines |
| 25 | first index of the runtime's type-object index space the module uses |
| 26 | number of such indices |
| 27 | address of the compressed `HostImage`, 0 if none |
| 28 | its length in bytes |

A static program that cannot reach `Package._compile` still gets a version 1
descriptor, so existing loaders are unaffected. `ProgramDescriptor::read`
accepts both versions.

The init trampoline has the `TrampolineFn` type. It runs each reachable
package `$init` in order and stops at the first exception. The runtime runs it
as a root task, because an init function can suspend.

## Crates

| Crate | Contents | Builds for wasm32 |
|---|---|---|
| `baml_native_plan` | Backend-independent planning shared with `baml_cranelift`: reachability (`reach`), call ABI selection, the static-metadata plan, and the declarative table of runtime imports with their effects (may collect, may throw, may suspend, calls BAML). | Yes |
| `baml_wasm` | The emitter: the function IR, control-flow structuring, site and frame planning, MIR lowering, static data, module encoding, and the module linker. | Yes |
| `bex2_heap_types`, `bex2_abi`, `bex2_heap`, `bex2_scheduler`, `bex2_runtime`, `baml_native_rt` | The runtime. Thread, stack-switching, and OS code is behind `cfg(not(stackless))`; the driver and embedding API are behind `cfg(stackless)`. The build scripts of `bex2_heap`, `bex2_scheduler`, and `bex2_runtime` set `stackless` for every wasm target and for native builds with `RUSTFLAGS="--cfg baml_stackless"`, which is how the stackless tests run natively. Code that depends on wasm itself, not on the execution model, keeps `target_family = "wasm"`. | Yes |
| `std_*` | Standard-library natives. On wasm, `std_fs`, `std_glob`, and `std_archive` use the VFS; `std_http` uses the host fetch import; `std_time`, `std_random`, `std_env`, `std_sys`, and `std_io` use the clock, random, environment, and output imports; and `std_net`, `std_process`, and `std_ws` raise `HostUnavailable`. Every crate exports the same `__baml_rust_*` symbols on both targets. | Yes |
| `bex2_wasm` | The `cdylib` that produces the runtime module: links the runtime and `std_*`, defines the host imports and exports. | Only wasm32 |
| `baml_native_compile` | The compile-and-link half of `reflect.Package.compile` for the bex2 runtime: `HostImage`, `compile`, diagnostics, and id relocation (`IdMap`). | Yes |

`stow.toml` lists the new crates in the allowlists they need.

## Emitter pipeline

1. **Plan** (`baml_native_plan`): compute the reachable set, call ABIs,
   `can_throw`, and the static-metadata plan from the `LinkedMirProgram`.
2. **Lower** MIR to the function IR. The IR is a control-flow graph whose blocks
   hold straight-line wasm instructions over typed wasm locals. Each local has
   a class: half of a `Value`, raw heap reference, scalar, or derived pointer.
   A safepoint call is a block terminator that names the callee, its operands,
   the locals that receive its results, and its effects.
3. **Site planning**: liveness over wasm locals gives, for each site, the
   locals to spill and the reference map. Derived pointers may not be live
   across a site; the planner rejects the function if one is. Spill slots and
   the frame size are assigned. Each safepoint terminator is expanded into
   spills, the site store, the call, the status check, and reloads. Resume
   landings and the resume dispatch are added for suspendable sites.
4. **Structuring**: make the graph reducible, then emit nested blocks and loops.
5. **Encode** the module: types, imports, functions, the element segment, the
   data segment (static metadata, constants, site table, tables the runtime
   fills in), exports, and optionally the name section.

Output is deterministic: the same input and bases produce the same bytes.

## Runtime port

### Memory

The collector's address-space reservation (`va_arena`) has a wasm backend that
obtains regions with `memory.grow` directly, bypassing the Rust allocator.
Grown memory is readable, writable, and zero, so commit, release, and reclaim
are no-ops. The collector does not rely on released memory reading as zero, so
release does not clear it. Linear memory cannot shrink: a dropped reservation
is kept on a free list and zero-filled when it is reused.

The nursery, old generation, and large-object space are fixed regions carved
from one reservation whose size is `bex2_heap::max_heap_bytes()`. The host sets
it with `set_max_heap_bytes` before creating the heap; the default is 256 MiB.
`split_heap_budget` gives the nursery an eighth (between 16 and 64 MiB, split
into two semi-space slots), the large-object space a quarter, and the old
generation the rest: 32, 160, and 64 MiB for the default. Every region is a
multiple of 8 MiB. The card table is a second reservation of 1/512 of the heap
(512 KiB for the default) and covers the whole range. Both reservations are
grown when the heap is created.

`std::time::Instant` panics on `wasm32-unknown-unknown`, so the collector reads
time through `bex2_heap::monotonic_ns`, which calls the clock registered with
`set_monotonic_clock` and returns 0 on wasm when none is registered. The
`BAML_GC_STATS` and `BAML_GC_STRESS` environment flags are read only on native
targets.

### Roots

`walk_all_roots` scans compiled frames with the site-table walker described in
[Root scanning](#root-scanning) instead of frame pointers and return-address
stack maps. For each mutator it calls the function registered with
`bex2_heap::set_running_stack_fn`, which maps the mutator's extension pointer to
the running task's `worker.top_fp` and stack base; the scheduler registers it,
because it owns the per-task stack base. If none is registered, no compiled
frames are scanned. Suspended tasks are scanned by the scheduler's extra root
visitor, which calls `walk_frame_stack` with each task's saved frame pointer and
stack base. `AnchorSegment`, anchor stubs, and the pinned worker register do not
exist on wasm. Rust code keeps using `root_values` and `external_roots`.

### Scheduler

`bex2_scheduler` is split into shared logic and platform code.

- Shared: the task slab, task states, `ActiveWait`, futures and waiters, the
  timer heap, cancellation, semaphores, the atomic lock table, the package init
  table, `NativeFutureTask`, the finalizer state machine, and the park-operation
  handlers.
- Native only: `switch.rs`, `stack.rs`, parkers, the work-stealing deque, worker
  threads, the preemption monitor, and the naked `pkg_init` bridges.
- Stackless only (`stackless.rs`, `stackless_driver.rs`, `task_stack.rs`): one
  run queue, the driver loop, root tasks, resume dispatch, fuel-based
  preemption, and pooled task stacks.

The parking entry points (`baml_rt_yield`, `baml_rt_await_slow`,
`baml_rt_await_any`, `baml_rt_sleep`, `baml_rt_sync_atomic_wait`,
`baml_rt_semaphore_wait_permit`, `baml_rt_collect_garbage`,
`baml_rt_async_await`, `baml_rt_io_wait`, `baml_rt_net_wait`) are ordinary
`extern "C"` functions with the names and signatures of the runtime import
table. Each records the park operation in the current task, saves
`worker.top_fp` as the task's stack pointer, sets the suspending byte, and
returns a dummy result. The result arrives later in `worker.resume_value`; a
raw word result (the finalizer's cleanup function) is delivered as
`Value::int`. `baml_rt_collect_garbage` stays a park operation because it waits
for finalizers. Spawning completes inline. A park from Rust code that is inside
a callback into BAML (`rust_depth != 0`) or outside any task raises a panic,
since that Rust frame cannot be suspended. `baml_rt_net_wait` takes
`(poll_desc, mode: u32, deadline_ns: u64, shielded: usize)`; the stackless
handler packs `shielded` into bit 31 of the mode word.

Task stacks are allocated on first use, pooled, 16-byte aligned, and 256 KiB by
default (`StacklessConfig::task_stack_size`, at least 16 KiB). On wasm they come
from `memory.grow` directly, 16 stacks at a time, and freed stacks go to a free
list per size (`task_stack::wasm_stacks`). Through the Rust allocator, every
stack was a separate segment: creating 15,000 tasks took 15 s, and exhausting
memory with stacks made the next small allocation anywhere in the runtime
abort. Stack allocation stops 64 MiB before the 4 GiB limit and fails with the
error `failed to allocate task stack`. About 14,000 tasks can be suspended at
once with the default stack size. While a task
runs, `worker.stack_limit` is its stack's limit. On the first run
`worker.top_fp` is the stack base; the boot trampoline reads it as the callee's
`fp`.

The driver is `BexScheduler::run_until_idle(worker, budget_ns) ->
DriverStatus`. Each pass polls for a stop-the-world request, fires expired
timers, drains the I/O poller, pops one run item, and runs it:

1. On the first run of a task, call its boot `TrampolineFn` (a finalizer task
   calls its cleanup function instead).
2. On a later run, load the task's result into `worker.resume_value`, read the
   site id at the task's stack pointer, and call that site's resume thunk.
3. When control returns: if the suspending byte is set, clear it and handle the
   park operation. Otherwise the frame completed; add its frame size to the
   stack pointer and resume the next frame. When the stack pointer reaches the
   stack base, complete the task. A frame that finished with an exception
   pending resumes its caller with the exception byte still set.

`await_any` (`baml.future.race` and `any`) reports the input that settled
first. Every settlement takes a number from a global counter
(`future_settle_seq`, stored in the future's flags word), and when several
inputs have already settled, the one with the lowest number wins, on both
backends. Expired timers fire in deadline order, ties in arming order, so
sleeping tasks settle in that order too.

`run_until_idle` returns `DriverStatus::Idle { next_deadline_ns }` when nothing
is ready, or `DriverStatus::Yielded` when the host budget ran out with tasks
still ready. It never blocks. Host completions reach tasks through
`baml_rt_wake_bex_task`, the native-future waker functions, and the registered
I/O poller, which the driver drains on every pass.

The resume thunk is called through `set_resume_dispatch`. On wasm the default
dispatcher treats the thunk index as a table index and calls it as
`extern "C" fn(u32)` with `fp | 1`. Native stackless tests register their own.

Back-edge polls call `baml_rt_safepoint_poll`, which refills `worker.fuel` from
`StacklessConfig::fuel` (default 10,000) and returns 1 when the task should
yield: when its time slice (`StacklessConfig::time_slice_ns`, default 10 ms, by
the registered clock) has expired or a preemption was requested. Compiled code
then calls `baml_rt_yield`. `baml_rt_safepoint_or_overflow` raises
`StackOverflow` when the prologue check fails.

Root tasks replace the blocking `run_root_task*` entry points.
`spawn_root_task(trampoline, args, type_args) -> RootTaskId` and
`spawn_program_init(worker, init)` enqueue a task; `root_outcome` and
`take_root_outcome` read `RootTaskOutcome::{Pending, Returned, Threw}`. Root
arguments, outcomes, and values pinned with `pin_values` are collector roots.
Program and package initialization run as tasks. The `wait_*_outside_task`
spin loops raise a panic instead of spinning, and the container lock, map
seqlock, and `SharedValue` busy-bit loops fail a debug assertion on contention,
since one worker that never switches tasks inside them cannot see contention.

### Embedding

`bex2_runtime::embed` is the stackless embedding API. `bex2_wasm` wraps it in
the C exports listed under [Exports](#exports).

- `BAML_WASM_WORKER` is a `#[no_mangle]` static that holds the single
  `OSWorker`, initialized in place by `OSWorker::init_in_place`.
- `embed::init(&EmbedConfig)` sets the initial heap size, the
  `StacklessConfig`, the clock, the output writer, and collector stress mode.
  `set_argv` sets the program arguments.
- `Embedding::register_program(&ProgramDesc)` takes the export table, the
  static metadata (metadata bytes, function-pointer array, and
  `StaticRuntimeTables`), the init trampoline, the global count, the site
  table, and the site base. It registers the sites, creates the runtime and
  scheduler, materializes the static metadata with
  `baml_rt_init_static_metadata`, and starts program initialization as a root
  task. A null export table registers a program with no exports. One program
  can be registered per module instance.
- A natively compiled program materializes its metadata in its own
  `baml_program_init`; a wasm program describes it in the descriptor instead,
  and its init entry point is a `TrampolineFn` that only runs the package
  initializers. `spawn_program_init_trampoline` starts it with the
  `TrampolineFn` type, because `call_indirect` traps on a signature mismatch.
- `Embedding::start_call_json(name, json)` (an object keyed by parameter name
  or an array), `start_call_cli(name, argv)` (`--param value`,
  `--param=value`, bare `--flag` for a `bool`, `--json-args`, with the packed
  executable's usage messages), and `start_call_values` start an exported
  function as a root task. Calls wait for initialization.
- `Embedding::run(budget_ns)` runs the driver and advances calls; it returns
  the `DriverStatus`.
- `Embedding::call_outcome(id)` returns `CallOutcome::Pending`,
  `Returned { json, display }`, or `Failed(Failure { kind, message, context,
  exit_code })`. `display` is what a packed executable prints (`None` for
  `null`; plain scalars and strings as text; other values as JSON). `kind` is
  `Uncaught`, `Init`, `Exit` (from `baml.panics.Exit`, with its code),
  `Arguments` (exit code 2), or `Render`. Results are rendered with the
  runtime's JSON stringifier and errors with its value formatter, both as
  resumable steps inside root tasks.

Runtime output (the runtime's own messages) goes through
`bex2_runtime::output`: `set_output_writer` registers an `extern "C"
fn(stream: u32, ptr, len)` (1 is stdout, 2 is stderr), which `bex2_wasm` points
at the host `write` import. `std_io` does not use it: on wasm its `print` and
`eprint` call `baml_native_rt::host::write`, which calls the same import, so
program output reaches the host on every path.

### Panics

The wasm32 standard library aborts on panic, so `catch_unwind` in the native
glue cannot turn a Rust panic into a BAML panic. Runtime and `std_*` code paths
reachable on wasm must report errors as values. A Rust panic traps the module.

The trap's own message is only `unreachable`. `bex2_wasm` installs a panic
hook and a global allocator that record the panic message, or the size of a
failed allocation, in a static buffer without allocating, and write the panic
message to standard error. After a trap the loader reads the buffer through
`baml_wasm_panic_message` and appends it to the error, for example
`the wasm runtime trapped: unreachable (runtime panic: ... Old-Gen Immix
virtual address space exhausted ...)`. Exhausting the collected heap
(`max_heap_bytes`) is such a Rust panic: it traps the module rather than
raising a BAML panic.

Functionality the WebAssembly runtime does not provide raises the BAML panic
`panics.HostUnavailable` as a value, with `resource` naming the capability:

| Resource | Raised by |
|---|---|
| `filesystem` | `baml.fs.symlink` |
| `http` | `baml.http.Server`, `TlsConfig`, `Response.new_streaming` |
| `network` | `baml.net.TcpListener.bind`, `TcpStream.connect`, `UdpSocket.bind` |
| `process` | `baml.sys.run`, `shell`, `subprocess` |
| `websocket` | `baml.ws.connect`, when the host has no `WebSocket` (see [WebSocket](#websocket)) |
| `stdin` | `baml.io.input` |

Because the constructors fail, the socket, process, and pipe classes have no
values on wasm and their methods are unreachable. The other `std_*` functions
behave as on native, with these host-backed differences: `baml.sys.pid` is 0,
`current_exe` raises `Io`, `platform` is `wasm`, `HostInfo` reports
`architecture: "wasm32"`, `cpu_count: 1`, and `stderr_is_terminal: false`;
`home_dir` and `baml.path.absolute("~")` read `HOME` through `env_get`; and
`baml.time.system_timezone` returns the `TZ` variable, which the loader sets
from `Intl.DateTimeFormat().resolvedOptions().timeZone`.

A native function whose binding has no error channel reports a panic with
`baml_native_rt::defer_panic(message)` and returns any value: the glue
discards the value and raises the `UserPanic` that a Rust panic would raise on
native targets, without unwinding. `SystemRandom.random` uses it for a
negative or unallocatable byte count.

Scheduler diagnostics (an uncaught exception swallowed in a `baml.Cleanup`
hook) go through `bex2_scheduler::set_diagnostic_writer`; `set_output_writer`
registers the embedding's writer there, so they reach its stderr stream.

## Host interface

The runtime module imports a small set of functions from the module `baml_host`
and exports the entry points the host calls. Asynchronous operations follow one
pattern: the runtime calls a `*_start` import with an operation id; the host
later calls `baml_wasm_complete` with that id and the result bytes, once per
message; the waiting task is woken and runs on the driver's next turn.

`baml_native_rt::host` implements the runtime side of this protocol and is the
only Rust code that calls the imports. On native targets the same functions
call an in-process `Host` (by default `OsHost`, the operating system), which
tests replace with `host::set_host` to drive the protocol without wasm.

All pointers and lengths are wasm32 `i32` values; `u64` and `i64` are `i64`.
Strings are UTF-8 and are passed as a pointer and a length, not NUL-terminated.

### Imports

| Import | Purpose |
|---|---|
| `now_ns() -> i64` | Monotonic clock in nanoseconds (`performance.now()`). Not used by `std_*`; the runtime uses it for deadlines. |
| `wall_time_ns() -> i64` | Nanoseconds since the Unix epoch (`Date.now()`). `baml.time.Instant.now` and the VFS modification times use it. |
| `random_fill(ptr, len)` | Fill `len` bytes at `ptr` with cryptographically secure random bytes. `len` can exceed 65,536, so a host that uses `crypto.getRandomValues` must fill in chunks. Never called with `len = 0`. |
| `write(fd: u32, ptr, len)` | Write bytes to standard output (`fd = 1`) or standard error (`fd = 2`). The bytes are not guaranteed to end at a UTF-8 or line boundary. |
| `env_get(key_ptr, key_len, out_ptr, out_cap) -> i32` | Look up an environment variable. Return `-1` if it is not set. Otherwise return the value's full length in bytes and copy `min(length, out_cap)` bytes to `out_ptr`. When the length exceeds `out_cap` the runtime retries with a buffer of that length, at most four calls in all; a host whose reported length keeps growing, or exceeds 1 MiB, makes the lookup fail with `Io`. |
| `http_start(op: u32, req_ptr, req_len)` | Start an HTTP request. The request encoding and the completion messages are described in [HTTP](#http). The host must copy the request before returning. |
| `http_abort(op: u32)` | Abort the request: the program dropped it or closed its event stream. The host cancels the fetch (`AbortController.abort()`) and must not complete `op` afterwards; if it does, the completion is ignored. Not called once the operation has finished. |
| `timer_start(op: u32, delay_ms: f64)` | Complete `op` with status `End` after `delay_ms` milliseconds (`setTimeout`). `std_fs` uses it for lock timeouts. |
| `timer_cancel(op: u32)` | Cancel a timer that has not fired. |
| `ws_open(op: u32, req_ptr, req_len) -> i32` | Start opening a WebSocket; see [WebSocket](#websocket). Return 0 if started, or -1 if the host has no WebSocket client (`op` is then never completed). The host must copy the request before returning. |
| `ws_cancel(op: u32)` | Cancel a pending `ws_open` (the host abandons the connection) or `ws_recv` (an event the host has not delivered stays queued for the next `ws_recv`). The host must not complete `op` afterwards. |
| `ws_recv(op: u32, socket: u32)` | Complete `op` with the socket's next event, at once if one is queued. At most one `ws_recv` is outstanding per socket. |
| `ws_send(socket: u32, kind: u32, ptr, len) -> i32` | Queue a text (`kind = 1`, UTF-8) or binary (`kind = 2`) message. Return 0, or nonzero if the socket is not open (closing, closed, or unknown). |
| `ws_close(socket: u32, code: u32, reason_ptr, reason_len)` | Start the closing handshake with `code` and a UTF-8 `reason` of at most 123 bytes. |
| `ws_release(socket: u32)` | The program dropped the socket. The host closes it if it is connecting or open, drops its queued events, and forgets the handle. |
| `instantiate(op, bytes_ptr, bytes_len)` | Instantiate a program module against the runtime's exports (runtime compilation). Defined by `bex2_wasm`, not by `baml_native_rt`. |

The `std_*` crates and `baml_native_rt` also import the `baml_native_rt_*`
runtime entry points from the module `env` (allocation, roots, exceptions,
wakers, async operations). `bex2_runtime` defines them, so the final link
resolves them inside the runtime module and they never reach the host.

### Exports

Pointers and lengths are `i32`. A *result buffer* is a pointer and a length
written as two `u32` values at an `out` address the host passes; the host
frees it with `baml_wasm_free(ptr, len)`. Negative return codes: -1 not found,
-6 invalid argument, -7 busy or wrong state, -9 out of memory;
`baml_wasm_last_error` explains the last one.

| Export | Defined in | Purpose |
|---|---|---|
| `baml_wasm_init(config_ptr, config_len) -> i32` | `bex2_wasm` | Configure the runtime from a JSON object (all keys optional): `max_heap_bytes`, `initial_heap_size`, `task_stack_size`, `time_slice_ns`, `fuel`, `gc_stress`, `args`. Unknown keys are an error. Registers the clock and the output writer. Called once. |
| `baml_wasm_register_program(descriptor) -> i32` | `bex2_wasm` | Register the program whose descriptor is at `descriptor` (the value of `BAML_PROGRAM`), or with 0 create the runtime with no program. |
| `baml_wasm_call(name_ptr, name_len, args_ptr, args_len, mode) -> u32` | `bex2_wasm` | Start a call; returns a handle, or 0 if the function does not exist. Mode 0: `args` is a JSON object or array. Mode 1: a JSON array of command-line strings. Mode 2: the packed entry point; `args` is the command line after the program name, `name` the program name for messages, and the pack dispatch table chooses the function (and consumes the subcommand). Arguments that do not match give a handle whose outcome is an `arguments` failure. |
| `baml_wasm_poll(handle, out) -> i32` | `bex2_wasm` | 0 while the call runs. When it has finished, writes the outcome as a JSON result buffer and returns 1: `{"status": "returned", "json", "display"}` or `{"status": "failed", "kind", "message", "context", "exit_code"}`. -1 for an unknown handle. |
| `baml_wasm_tick(budget_ns: i64, deadline_out) -> i32` | `bex2_wasm` | Run ready tasks. Returns 0 when nothing is ready, after writing the next timer deadline (`i64`, the `now_ns` clock) or -1 at `deadline_out`; returns 1 when `budget_ns` (negative for none) ran out with tasks still ready. |
| `baml_wasm_panic_message(out) -> i32` | `bex2_wasm` | After a trap, write the address and length of the recorded Rust panic message as two `u32` values at `out` and return 0, or return -1 if none was recorded. The buffer belongs to the module. |
| `baml_wasm_last_error(out) -> i32` | `bex2_wasm` | The message of the last failed entry point as a result buffer, or -1. |
| `baml_wasm_alloc(len) -> ptr` | `baml_native_rt` | Allocate a buffer the host writes into. Never returns null; `len = 0` returns a non-null dangling pointer. |
| `baml_wasm_free(ptr, len)` | `baml_native_rt` | Free a buffer from `baml_wasm_alloc`, or a result buffer the runtime handed to the host. `len` must be the length the buffer was allocated or returned with. |
| `baml_wasm_complete(op: u32, ptr, len, status: u32)` | `baml_native_rt` | Deliver one completion message. `ptr` must come from `baml_wasm_alloc(len)`; the runtime takes ownership and frees it, also when it ignores the message. With `len = 0`, `ptr` may be 0. |
| `baml_wasm_vfs_*` | `baml_native_rt` | Read and write the VFS from the host; see [Virtual file system](#virtual-file-system) |

The module also exports `memory`, `__indirect_function_table` (growable, no
maximum), the immutable `i32` global `BAML_WASM_WORKER`, every
`baml_rt_*` entry point a program imports, and every `__baml_rust_*` native.
`crates/bex2_wasm/tests/runtime_module.rs` checks all of these against
`baml_native_plan::runtime_imports` and the `std_*` glue.

### Completions

| Status | Name | Meaning |
|---|---|---|
| 0 | `Data` | One message of a stream (HTTP response head, body chunk). More follow. |
| 1 | `End` | The operation finished successfully. The payload may carry final data. |
| 2 | `Error` | The operation failed. The payload is a UTF-8 message. |
| 3 | `Timeout` | A host-enforced time limit expired. The payload says which limit. |

`End`, `Error`, and `Timeout` are final; an unknown status is delivered as
`Error` with a message naming the code. The runtime queues messages per
operation, so the host can deliver several before the task runs.

A completion is ignored, without error, when its operation is unknown (never
started, or dropped by the program, which calls the matching `*_abort` or
`*_cancel` import) or has already received a final message. The host therefore
does not need to track cancellation precisely: late completions are safe.

`baml_wasm_complete` may wake a task and returns without running it. The host
calls `baml_wasm_tick` after delivering completions, for example in a microtask
after each batch.

Operation ids below `0x8000_0000` belong to `baml_native_rt` and are reused
after their operation ends. Ids at or above `0x8000_0000` are reserved for
other runtime crates: `baml_wasm_complete` forwards them to the handler that
`baml_native_rt::host::set_foreign_completion_handler` installs (`bex2_wasm`
uses it for `instantiate`), with the buffer still owned by the runtime.

### HTTP

`std_http` sends requests through `http_start`. The request bytes are a
little-endian `u32` length `n`, then `n` bytes of JSON, then the request body
(the rest of the buffer, possibly empty):

```json
{"method": "POST", "url": "https://api.example.com/v1",
 "headers": [["content-type", "application/json"]],
 "timeout_ms": 30000, "connect_timeout_ms": null}
```

`headers` is a list of name and value pairs, in program order, with repeated
names kept. `timeout_ms` limits the whole request including the body;
`connect_timeout_ms` limits the time until the response head arrives. `null`
means no limit. The runtime validates the URL scheme (`http` or `https`) and
header syntax before calling the host. The host follows redirects.

The host completes the operation with these messages, in order:

1. `Data` with the response head as JSON:
   `{"status": 200, "url": "<final URL after redirects>", "headers": [[name, value], ...]}`.
   `status` must be 100 to 999. An empty or missing `url` means the request
   URL.
2. Zero or more `Data` messages, each a chunk of the body, sent as they arrive
   (`ReadableStream` reads). Chunk boundaries carry no meaning.
3. `End`, optionally with a last chunk.

Instead of any of these the host can send `Error` with a message (network
failure, CORS rejection, DNS failure) or `Timeout` with the payload `timeout`
or `connect_timeout`. Before the head, `Error` raises
`Io("HTTP request to '<url>' failed: <message>")` and `Timeout` raises
`errors.Timeout` with the matching `timeout_type`. After the head, they raise
`Io("Failed to read HTTP response body: <message>")` and
`Timeout("HTTP response body read timed out")`. These are the native messages.

`SseStream` reads the same body incrementally and parses it as
`text/event-stream`. Each `next()` returns every event that has arrived as a
JSON array of `{"event", "data", "id"}` objects, or `null` after the stream
ends. `close()` calls `http_abort`. A non-2xx status raises
`Io("SSE request failed with status <status>: <body>")`.

`baml.http.Server`, `TlsConfig`, and `Response.new_streaming` raise
`HostUnavailable` (resource `http`).

On native targets the exported natives always use hyper. Test builds of
`std_http` also compile the host-fetch backend and test it against an
in-process host.

### WebSocket

`std_ws` implements `baml.ws` on the host's `WebSocket` (`crates/std_ws/src/web.rs`).
`connect` first validates the URL and headers as the native client does,
with the same `Io` messages: the scheme must be `ws` or `wss`, header names
and values must be valid HTTP. URL userinfo becomes an `Authorization:
Basic` header unless the program set `Authorization`, and is removed from
the URL together with the fragment. `Proxy-Authorization` is dropped. It
then calls `ws_open` with this JSON request:

```json
{"url": "wss://api.example.com/v1/realtime",
 "headers": [["authorization", "Bearer ..."]],
 "timeout_ms": 30000}
```

`headers` holds lower-case names, one entry per name (a later name that
differs only in case replaces an earlier one, as in the native header map).
`timeout_ms` is the connect timeout, or `null` for none. If `ws_open`
returns -1, `connect` raises `HostUnavailable` (resource `websocket`).
Otherwise the host completes the operation once:

- `End` with the socket handle, a nonzero little-endian `u32`, once the
  `open` event fired.
- `Error` with a message: the constructor threw (for example an invalid
  URL), the connection failed, or the request has headers and the host
  cannot send them. `connect` raises `Io("WebSocket connect failed:
  <message>")`.
- `Timeout` with the payload `timeout` when `timeout_ms` expired; the host
  closes the connecting socket. `connect` raises `errors.Timeout` with the
  native message `Connecting WebSocket to '<url>' timed out`.

If the connecting task is cancelled, the runtime calls `ws_cancel`, or
`ws_release` if the handle had already arrived.

`ws_recv` completes with `End` and one event, whose first byte is its kind:

| Kind | Payload after the kind byte |
|---|---|
| 1 | A text message, UTF-8. |
| 2 | A binary message. |
| 3 | The connection ended: the close code (`u16` LE), `was_clean` (one byte, 0 or 1), and the reason (UTF-8). |

or with `Error` and a message (for example an unknown handle). The host
queues events that arrive before the program asks for them, without a
bound, as the browser API does; the close event is the last one, and every
later `ws_recv` returns it again. The runtime keeps the outstanding
`ws_recv` operation with the socket rather than in the waiting `next()`
call, so an event is not lost when that call is cancelled, and concurrent
`next()` calls share it.

`WebSocket.next()` returns a `string`, a `uint8array`, or a `CloseEvent`
with the code and reason the host reported (1005 when the peer's close
frame had no code). After the connection ended it returns the same
`CloseEvent` without calling the host. An unclean close with code 1006
(the connection dropped without a closing handshake) raises `Io("WebSocket
receive failed: WebSocket protocol error: Connection reset without closing
handshake")` once, as the native client does, and later calls return the
1006 `CloseEvent`. An `Error` completion or a malformed event raises
`Io("WebSocket receive failed: <message>")` and ends the connection the
same way.

`send` calls `ws_send` and returns when the host queued the message
(`WebSocket.send` buffers; there is no backpressure). After `close` was
called, after the connection ended, or when `ws_send` reports the socket
not open, it raises `Io("WebSocket send failed: the connection is
closed")`. `close` validates its arguments with the native rules and
messages (`InvalidArgument` for a code outside 1000-1003, 1007-1013, and
3000-4999, or a reason over 123 bytes), then calls `ws_close` once; later
calls do nothing. Dropping the `WebSocket` object cancels an outstanding
`ws_recv` and calls `ws_release`.

Differences from the native client, all due to the `WebSocket` API:

- Browsers cannot send request headers. The loader fails a connect that
  has headers there; in Node it passes them to undici.
- The API sends only the close codes 1000 and 3000-4999. The loader sends
  the other codes `close` accepts (1001-1003, 1007-1013) as 1000 with the
  same reason.
- `send` completes when the message is queued, not when it is written to
  the connection.
- Dropping a socket without closing it sends a close frame without a code
  (the peer sees 1005); the native client drops the TCP connection (the
  peer sees no close frame).
- There are no proxy settings (`HTTP_PROXY` and the like); the host's
  networking applies, and TLS uses the host's certificate store.
- Connection and DNS errors carry the host's message, which differs from
  the operating system's.

On native targets the exported natives always use tungstenite. Test builds
of `std_ws` also compile the host backend and test it against an
in-process host (`web_tests.rs`).

### Runtime module

`crates/bex2_wasm` is the runtime module: a `cdylib` (empty on native
targets) that links `bex2_runtime`, `baml_native_rt`, and every `std_*` crate
and defines the exports above. Rust links a dependency of a `cdylib` only if
something names it, so `exports.rs` names each `std_*` crate with `use
std_x as _;` to keep its `__baml_rust_*` exports.

The `std_*` glue reads class and enum type objects through extern statics
(`__baml_class_*`, `__baml_enum_*`) that a native program defines. A wasm
program cannot define them for a runtime that is linked first, so the runtime
module defines one `u64` slot per symbol (generated by `build.rs` from the
`std_*` sources) and fills them after registration from the program's static
metadata, by mangled name (`class_slots.rs`, using the compiler's mangling).
Slots for types the program does not use stay 0.

The descriptor's function-pointer array has 8-byte slots; the runtime converts
it to the 4-byte pointers `baml_rt_init_static_metadata` takes on wasm32.

Build:

```sh
crates/bex2_wasm/build-runtime.sh                 # full flavour
crates/bex2_wasm/build-runtime.sh --flavor lite   # no optional std crates
crates/bex2_wasm/build-runtime-all.sh             # both
```

The script runs `cargo rustc -p bex2_wasm --crate-type cdylib --target
wasm32-unknown-unknown --profile wasm-runtime` (`opt-level = "s"`, fat LTO,
one codegen unit, `panic = "abort"`) with the linker flags `--export-table
--growable-table`, and writes `target/wasm-runtime/<flavor>/runtime.wasm`
(stripped) and `runtime.relocs.wasm` (`--emit-relocs`, for
`TableRoots::Relocations`). `--features` picks optional crates: `archive`,
`crypto`, `data-formats` (CSV, TOML, YAML), `http`, `regex`, `ws`; `full`
enables all of them and `lite` none. The nextest setup script `bex2_wasm_runtime`
runs `build-runtime-all.sh` before the `bex2_wasm` tests;
`BAML_WASM_RUNTIME_PREBUILT=1` skips the build.

Sizes (rustc 1.98, 2026-12-11):

| Flavour | `runtime.wasm` | gzip -9 | `runtime.relocs.wasm` | gzip -9 |
|---|---|---|---|---|
| full | 4,354,922 | 1,491,416 | 7,089,372 | 2,165,612 |
| lite | 3,084,239 | 1,025,183 | 5,122,398 | 1,508,457 |

With `--features http` only: 3,359,149 bytes (1,121,095 gzipped). Full
without `http`: 4,070,868 (1,395,665). HTTP therefore costs about 280 KB
(95 KB gzipped).

Linking a program and tree shaking against the runtime's exports removes the
runtime code the program cannot reach.

### Host loader

`crates/bex2_wasm/js/loader.mjs` is a dependency-free ES module for Node 22+
and browsers.

```js
import { BamlRuntime } from "./loader.mjs";
const rt = await BamlRuntime.instantiate(bytes, { env: { KEY: "v" } });
const result = await rt.call("my_function", { arg: 1 });
```

`instantiate(source, options)` accepts bytes, a `WebAssembly.Module`, or a
`Response`, and works for the runtime module alone or a merged module.
Options: `env`, `args`, `stdout`/`stderr` (functions receiving `Uint8Array`
writes), `files` (VFS path to string or bytes), `cwd`, `maxHeapBytes`,
`initialHeapBytes`, `taskStackSize`, `timeSliceMs`, `fuel`, `tickBudgetMs`
(default 50), `gcStress`, `fetch`, `WebSocket` (the constructor for
`baml.ws`; default `globalThis.WebSocket`), `descriptor` (for a module
without `BAML_PROGRAM`), and `register: false`. It registers the program from the
module's `BAML_PROGRAM` global, or creates the runtime with no program.
`TZ` defaults to the host time zone.

- `call(name, args)` resolves with the parsed JSON result or throws a
  `BamlError` (`kind`, `message`, `context`, `exitCode`). `callRaw(name,
  args, { cli, packed })` returns the raw outcome object.
- VFS helpers: `writeFile`, `readFile`, `readText`, `stat`, `readDir`,
  `mkdir`, `remove({ recursive })`, `clearFiles`, `setCwd`, `drainChanges`;
  failures throw `VfsError` with a POSIX-style `code`.
- `complete(op, status, data)` delivers a completion; `close()` stops the
  driver, cancels timers, aborts requests, and closes WebSockets; `stats`
  counts host-import calls.

Imports: `now_ns` from `performance.now()`, `wall_time_ns` from `Date.now()`,
`random_fill` with `crypto.getRandomValues` in 65,536-byte chunks, `write` to
the sinks, `env_get` from the `env` option (the reported length is stable for
a key, as the runtime's retry requires), `http_start`/`http_abort` with
`fetch` and an `AbortController` (head as `Data`, body chunks as `Data` as
they arrive, then `End`; `timeout_ms` and `connect_timeout_ms` complete with
`Timeout`; failures with `Error`), `timer_start`/`timer_cancel` with
`setTimeout`, and the `ws_*` imports with the `WebSocket` constructor
(`binaryType = "arraybuffer"`; one record per socket with its queue of
encoded events and its waiting `ws_recv`). Request headers are passed as
`new WebSocket(url, { headers })`, undici's extension, in Node or when the
embedder supplied the constructor; otherwise a connect with headers
completes with `Error`. `ws_open` returns -1 when there is no constructor.
A `Blob` message (from a constructor that ignores `binaryType`) is read
before later events are queued, so the order is kept.

Driving: every completion, registration, and call schedules one coalesced
microtask that calls `baml_wasm_tick` with the tick budget. If it returns 1
(yielded with work left), the next tick runs on a later macrotask
(`setImmediate`, else `MessageChannel`), so I/O and timers get a turn. If it
returns 0 with a deadline, the loader sleeps until the deadline with
`setTimeout`. Delays longer than `setTimeout` supports (2^31 - 1 ms) are
re-armed in steps, for timers and HTTP limits too. After each tick the loader
polls its open call handles. A trap rejects every pending call and closes the
runtime.

### Runner

`crates/bex2_wasm/js/run.mjs` runs a merged module the way a packed
executable runs:

```sh
node run.mjs program.wasm [program arguments...]
node run.mjs program.wasm --call <function> [json-args]
```

The first form calls the packed entry point (mode 2): a subcommand if the
program has them, `--param value`, `--json-args`. Output and exit codes follow
`bex2_runtime::cli_entry`: a non-null result is printed with a newline; an
uncaught exception prints `error (uncaught exception): <message>` and the
indented context to stderr and exits 1; `baml.panics.Exit` exits with its
code; usage errors print `error: <message>` and exit 2; initialization
failures print `error (initialization failed): <message>` and exit 1. The
process environment is passed to the program; `BAML_GC_STRESS=1` enables
collector stress and `BAML_MAX_HEAP_BYTES` sets the heap limit.
`BAML_WASM_MOUNT` lists host directories to copy into the VFS at the same
paths; the program's changes under them are written back afterwards.

Differences from a native packed executable: `--help` for a single function
is not implemented (`--help` in place of a subcommand prints the usage);
finalizers are not drained at exit.

## Virtual file system

The VFS (`baml_native_rt::vfs`) is an in-memory tree inside the runtime
module. Keeping the data in linear memory avoids a call into JavaScript per
operation and lets file handles (`open`, `seek`, partial reads and writes)
work, which the earlier JavaScript-owned store could not offer.

### Semantics

- Paths are slash-separated. A relative path is resolved against the VFS
  working directory, which starts at `/` and is set by the host. `.` and `..`
  are resolved per component, and `..` requires the directory before it to
  exist, as on POSIX. `create_dir_all` follows `std::fs::create_dir_all`
  instead: a `..` may step out of a directory it has just created, so
  `a/b/../c` creates `a/b` and `a/c`. There are no symbolic links, hard
  links, or permission checks.
- The working directory is tracked by identity: renaming it or an ancestor
  updates it, and after it is removed (or replaced by a rename) relative
  paths fail with `No such file or directory` until a new one is set.
- Files and directories carry a mode (`chmod` records it; files default to
  `0o644`, directories to `0o755`) and a modification time from the host wall
  clock.
- Errors are `std::io::Error` values with the POSIX error kind and message
  (`No such file or directory`, `Directory not empty`, and so on), so
  `std_fs` raises the same messages as on Linux.
- `rename` follows POSIX replacement rules. `write_atomic` replaces the file
  with a new inode, so open handles keep the old contents. Removing a file that
  has open handles keeps its data until the last handle closes.
- `/tmp` always exists. `make_temp_dir` creates `/tmp/<prefix><6 random
  characters>` with mode `0o700`.
- `lock(path, timeout)` creates the lock file and its parent directories,
  and waits for the holder to release it or for a host timer to expire.

`std_fs` implements the full `bindings::fs` surface on the VFS: `exists`,
`read`, `write_bytes`, `write_atomic`, `read_dir`, `mkdir`, `remove`,
`remove_dir`, `remove_dir_all`, `size`, `metadata`, `rename`, `canonicalize`,
`make_temp_dir`, `chmod`, `open` with the `File` operations, and `lock`.
`symlink` raises `HostUnavailable` (resource `filesystem`). Every operation
except a contended `lock` completes on first poll. `std_glob` walks the same
tree, `std_archive.extract` writes into it, `baml.sys.current_dir` returns its
working directory, and `baml.path.absolute` resolves against it.

On native targets the exported natives of `std_fs`, `std_glob`, and
`std_archive` always use the operating system. Their test builds also compile
the VFS backends and test them directly (`std_fs` test builds export handle
types that wrap either backend's handle), so both backends are tested by a
plain `cargo nextest run`, with or without `--all-features`. There is no
feature or `cfg` flag that selects the VFS on native targets: each native
staticlib has its own copy of `baml_native_rt` and therefore its own VFS, so
linked native programs could not share one.

### Host access

The host populates and observes the VFS through these exports. They return 0
on success or a negative error code, and do not record changes in the change
log.

| Export | Behavior |
|---|---|
| `baml_wasm_vfs_write_file(path_ptr, path_len, data_ptr, data_len) -> i32` | Create or replace a file, creating parent directories. The data is copied; the caller keeps its buffer. |
| `baml_wasm_vfs_read_file(path_ptr, path_len, out) -> i32` | Read a file. Writes the result buffer's pointer and length as two `u32` values at `out`; the host frees it with `baml_wasm_free(ptr, len)`. |
| `baml_wasm_vfs_stat(path_ptr, path_len, out) -> i32` | Write 24 bytes at `out`: `u32` type (1 file, 2 directory), `u32` mode, `u64` length, `i64` modification time in nanoseconds since the epoch. |
| `baml_wasm_vfs_list_dir(path_ptr, path_len, out) -> i32` | List a directory, sorted by name. Writes a result buffer as for `read_file`, containing a `u32` count followed by, per entry, a `u8` type, a `u32` name length, and the name. |
| `baml_wasm_vfs_remove(path_ptr, path_len, recursive: u32) -> i32` | Remove a file, an empty directory, or (with `recursive` non-zero) a directory tree. Removing `/` recursively fails with -7. |
| `baml_wasm_vfs_mkdir(path_ptr, path_len) -> i32` | Create a directory and its parents. Succeeds if it already exists. |
| `baml_wasm_vfs_clear()` | Remove everything except an empty `/tmp`, reset the working directory to `/`, and empty the change log. Open handles keep the data of the files they refer to. |
| `baml_wasm_vfs_set_cwd(path_ptr, path_len) -> i32` | Set the working directory. It must be an existing directory. |
| `baml_wasm_vfs_drain_changes(out) -> i32` | Take the change log. Writes a result buffer containing a `u32` count followed by, per change, a `u8` kind, a `u32` length and the path, and for a rename a second `u32` length and the destination path. |

All integers are little-endian. Error codes: -1 not found, -2 already exists,
-3 not a directory, -4 is a directory, -5 directory not empty, -6 invalid
argument (including a path that is not UTF-8), -7 busy, -8 other, -9 the
runtime could not allocate the result buffer.

The change log records program writes so a playground can mirror them:
kind 1 write (a file was created, truncated, or written), 2 remove, 3 mkdir,
4 rename. `chmod` is not recorded. A write through an open handle is recorded
under the path that names the file at the time of the write; a write to a file
that no path names (it was removed or replaced) is not recorded. Consecutive writes to the same path are recorded once. After 65,536
entries the log stops recording and ends with a single kind 5 entry with an
empty path; the host should then rescan the tree.

## Runtime compilation

`reflect.Package.compile(files, packages)` is `Package._compile` followed by
`Package._finish` (`baml_std/reflect/reflect.baml`). The VM implements both in
`bex_vm/src/package_reflect/reflect.rs`, front end in
`bex_project/src/runtime_compile.rs`, loader in
`bex_vm/src/package_reflect/graft.rs`. The native backend has neither; on bex2,
`reflect_package_with_types` (`bex2_runtime/src/reflect/package.rs`) panics and
there is no `_compile` export. This section specifies the AOT implementation.
It has three parts:

| Part | Owner | State |
|---|---|---|
| Compile and link: source to a relocatable `LinkedMirProgram` plus diagnostics | `baml_native_compile` | Done |
| Emit: a program module for the new package | `baml_wasm` (and `baml_cranelift` for native) | Not started |
| Load: `_compile`/`_finish` natives, merge-mode registration, `$init` | `bex2_runtime`, `bex2_scheduler`, `bex2_wasm` | Not started |

### Compile and link (`baml_native_compile`)

`HostImage` is what a running program needs to compile against itself: for
each package of the host link, in link order, its display name, kind, edges,
`.bmeta` interface, and lowered `.bcu` module, plus the raw-Borsh
standard-library interfaces and the optimization level the host was built
with. `HostImage::build(&CheckedWorld, OptLevel)` builds it at pack time from
`CheckedWorld::program_packages` (`baml_db/src/program.rs`), the same inputs
`compile_program_linked_mir` links, so `image.link()` reproduces the host's
`LinkedMirProgram` exactly. `to_bytes` writes a `baml_artifact` envelope of
kind `HostImage` around a versioned Borsh payload (`WireImage`, version 1);
language packages store no separate `.bmeta` because it equals their
standard-library blob. `to_compressed_bytes` wraps that in an LZ4 frame, and
`from_bytes` accepts both and validates modules, edges, root, and the
standard-library set before returning.

Sizes (`tests/compile_tests.rs`): an image for the standard library alone is
4.18 MB raw and 1.63 MB LZ4; a three-package user program adds about 6 KB.
Modules are 85% of the raw size, interfaces 15%. Decoding the LZ4 image takes
about 18 ms natively (release build).

`compile(&HostImage, CompileRequest) -> Result<CompiledPackage, Vec<Diagnostic>>`:

1. Resolves each alias in `packages` to a host package (`PackageRef::Host`,
   an index into the image) or a previously compiled dynamic package
   (`PackageRef::Dynamic`, whose interface and `.bcu` artifacts the request
   carries in `dynamic_packages`).
2. Builds a fresh `ProjectDatabase` as the VM path does: the precompiled
   standard library, one `Dynamic` source root per reached package served
   from its interface artifact (with that package's own edges), and a
   workspace root `<runtime>` holding `files`, with the aliases as
   dependencies. It checks the world, exports the interface, and lowers the
   package to MIR with `lower_package_local`.
3. Links the host packages first, in image order, then the reached dynamic
   packages in dependency order, then the new package, and runs
   `baml_mir_linker::optimize` at the request's level (default: the image's).

The result carries the new package's interface and `.bcu` artifacts (the
`PackageObject.surface` payload, below), the linked program, the program index
of the new package, an origin for every program package (`Host`,
`Dynamic(id)`, `New`), the host extent, and warnings. `to_dynamic_package(id)`
turns it into the `DynamicPackage` a later compile mounts.

Errors are values. Diagnostics carry the fields of
`reflect.errors.CompilationError` (`code`, `message`, `severity`, `span` with a
runtime-relative path, and the structured `details` the VM renders:
phase, headline, labels, highlights, annotations, related information). Codes
for failures outside the type checker: `E_RUNTIME_REQUEST` (unknown host
index, missing or duplicate dynamic package, duplicate alias),
`E_RUNTIME_MOUNT` (a mount the database refuses, including reserved aliases
such as `baml`), `E_RUNTIME_STDLIB`, `E_RUNTIME_LOWER`, `E_RUNTIME_INTERFACE`,
`E_RUNTIME_LINK`, and `E_RUNTIME_INTERNAL` (a panic caught by `catch_unwind`
on targets that unwind). Two paths are not total on wasm, where panics abort:
`ensure_precompiled_stdlib` panics on a corrupt standard-library blob
(`HostImage::from_bytes` checks every blob first, so only a bug reaches it),
and compiler-internal errors that panic.

### Id stability

The linker assigns `TypeDefId`, `GlobalId`, `FuncId`, file ids, and impl-rule
indices as prefix sums in input package order (`relocate.rs`), and
`PackageIdx` is the input position. Because the host packages come first and
their modules are byte-identical to the host's, every host id in the dynamic
link equals the host's id. `well_known` and canonical union order (sorted by
`TypeDefId`) are therefore the same. Tests assert the full prefix: types,
globals, functions, impl rules, and `init_order`, at O0 and O2.

New packages always start at the host extent, so two independently compiled
packages get the same numbers. `CompiledPackage::new_ids()` reports the new
ranges (`IdRanges`), `ids_of(pkg)` reports a dynamic package's ranges inside
this link, and `id_map(placements, new)` builds an `IdMap` that maps each
program id to its runtime id: host ids to themselves, each dynamic package's
type and global ids to the base the runtime reserved for it when it was
loaded (`RuntimeBases`), and the new package's to the base reserved now.
Package indices map to runtime package ids. `IdMap::new` refuses a placement
that overlaps the host extent and a program package with no placement. Tests
show that a package's mapped ids are the same whether it is linked alone or
mounted by a third package.

`FuncId`s, file ids, and impl-rule indices are not mapped. They do not escape
a module as numbers: functions are reached through `RawFunctionObject`s and
table indices, and rules through `ImplRuleObject`s. See identity below.

The optimizer only rewrites bodies. It adds no functions, types, or globals.
Devirtualization is open-world (it fires only on receivers that are concrete
class literals), and inlining skips `PackageInit` functions, so `$init`s keep
their identity. Inlining host functions into the new package's bodies is
harmless, because a host function's MIR is the host's MIR.

### Emitter

Input: `CompiledPackage` and the `IdMap` the runtime supplies (`_compile`
reserves ranges before emitting, so the module is emitted already relocated).

- **Functions.** Emit every function reachable from the new package's
  functions, `$init`, impl rules, and class hooks, including host and
  dynamic functions. Code is duplicated; nothing else is.
- **Type tags.** A nominal tag is `CLASS_BASE + mapped TypeDefId`. Dynamic
  packages use the same formula on the reserved range, not the
  `DYNAMIC_BASE` tags `with_types` uses, because value headers truncate a tag
  to 32 bits (`truncate_class_tag`) and a reserved range keeps tags below
  `u32::MAX`.
- **Globals.** A global's slot is its mapped `GlobalId`. Generated code
  already reloads `globals_ptr` from the worker on every access
  (`lower.rs`, `OS_WORKER_GLOBALS_PTR_OFFSET`), so the runtime can grow the
  globals array between loads.
- **`CurrentPackage`.** Bake the mapped runtime package id.
- **Static metadata.** Emit `StaticProgramMetadata` for everything the module
  names, marking each entry as either *bind* (host or dynamic, find by
  identity) or *create* (new). The key for a type is its tag; for a global,
  its slot; for a function, `(runtime package id, FuncId in its own link)`,
  which needs the function's package-local index, recoverable from
  `ids_of`; for an impl rule, `(owner runtime package id, rule index within
  the package)`. Reflection lookups need the new package's classes, enums,
  interfaces, functions, and globals by name even when nothing reaches them,
  so all of them are seeded, not only reached ones.
- **Descriptor.** Program descriptor version 2 adds the words: runtime
  package id, mapped type and global bases and counts, and the address and
  length of the `HostImage` (host modules only; 0 in dynamic modules).

### Runtime load

- **Image.** The host module's descriptor carries the compressed
  `HostImage`. `baml pack` includes it only when `Package._compile` is
  reachable. The runtime decodes it on first use and keeps it.
- **`_compile(files, packages)`** (async, no GC effects). Map each `Package`
  argument to a `PackageRef`: a host `PackageObject` records its image index;
  a dynamic one records its `DynamicPackage` in `surface`. Reserve a runtime
  package id (`allocate_dynamic_package_id`, `bex2_scheduler/src/pkg_init.rs`)
  and type and global ranges (bump allocators above the host extent), build
  the `IdMap`, call `compile`, emit, and return a `CompileArtifact` holding
  the module bytes, the reservations, and the `DynamicPackage`. Diagnostics
  become `CompilationError`. On wasm the compile runs inline on the single
  thread; natively it can run on the blocking pool.
- **`_finish(artifact, packages)`**. Instantiate the module (`instantiate`
  host import on wasm, dlopen natively), then register its metadata in merge
  mode, the counterpart of `materialize_static_metadata`
  (`bex2_runtime/src/static_materialize.rs`): bind entries resolve to existing
  objects (by tag in the classes table, by slot, by function key, by rule
  key); create entries are materialized into a new `PackageArena`. New impl
  rules are appended to the target `InterfaceObject`'s rule list in the
  owning `PackageObject.impl_rules`, and new classes' hooks are added to the
  `ClassHooksIndex`, which therefore needs an insertable form. Grow
  `Runtime::globals` to the reserved end and refresh each worker's cached
  `globals_ptr`/`globals_len`. Then build the `PackageObject` and run its
  `$init` through `ensure_package_initialized` with a `DynamicPackageDesc`
  whose dependencies are the runtime ids of its mounts. Init failure
  propagates out of `_finish` (`throws unknown`); the package stays
  registered and `Failed`.
- **`PackageObject.surface`** changes from `Option<()>` to a reference to
  the package's `DynamicPackage` (interface, `.bcu`, edges as
  `PackageRef`s), or to its index in the host image. `_compile` needs nothing
  else from a package.
- **Reflection.** `reflect_package_find_*` and the listing natives read the
  `PackageObject`'s own maps, so they work on a dynamic package once its maps
  are filled. `program_of(w)` is a single static `MaterializedProgram`; the
  natives that use it to find a type by index or tag must also consult the
  dynamic arenas.

Three details of the implementation matter to anyone changing it:

- A wasm program module's init entry point is a `TrampolineFn` with no
  arguments, not a `ProgramInitFn`. `_finish` runs it with
  `spawn_package_init_trampoline` (`bex2_scheduler/src/stackless_driver.rs`).
- A dynamic module is analysed with `ReachOptions::open_world`. The static
  reach analysis keeps an impl rule only when both its type and its
  interface are reachable, which is sound for a whole program. A loaded
  package can declare `implements app.Interface {}` for a class without
  using the interface itself, and the running program can then ask whether
  the class implements it. With `open_world`, every rule that a package in
  `init_order` declares for a reachable class or enum is kept, and its
  interface is described so the rule can be appended to the existing
  `InterfaceObject`.
- The host image names the commit of the toolchain that wrote it
  (`baml_artifact`), and the runtime refuses an image written by another
  commit. The `compiler` runtime module and `baml-cli` must be built from
  the same commit.

The VM equivalents to port: `FinishPackage` and `_finish` in
`bex_vm/src/package_reflect/reflect.rs` (artifact consumption, package
allocation, init continuation), `load_package` and `LoadTarget::Package` in
`graft.rs` (binding imports by identity and publishing once), and
`runtime_class_builder.rs` for class objects created at run time.

### Problems and proposed resolutions

- **Identity.** Function values compare by `RawFunctionObject` pointer, and
  enum variants by owner `EnumObject` pointer (`value_eq_core`,
  `bex2_runtime/src/ops.rs`). A dynamic module that materializes its own copy
  of a host class, enum, interface, or function breaks equality, hashing,
  `instanceof`, and rule dispatch. Resolution: the bind/create split above;
  a bind entry that finds nothing is a load error, never a silent create.
- **Host objects not materialized.** Host static metadata contains only what
  the host program reached, so a host class the host never used has no
  `ClassObject`. Resolution: a host built with the image materializes every
  class, enum, interface, and global of every package (or the runtime
  creates a missing host object on first bind and records it under the
  host's tag so later binds find it).
- **Host functions not compiled.** A host function the host program did not
  reach has no host code, so it has no host `RawFunctionObject`. The dynamic
  module compiles it anyway; the runtime canonicalizes the
  `RawFunctionObject` by `(package, FuncId)` so the first module to provide
  it defines its identity.
- **Global slots.** Host slots are fixed; dynamic ones are reserved. Growing
  the array reallocates it, so it must happen when no worker is inside
  generated code between loading `globals_ptr` and using it. On wasm the
  single worker is inside `_finish`. Natively it needs a safepoint.
- **Tag width.** Dynamic tags stay below `u32::MAX` while reserved ranges
  stay small; a runtime that exhausts the range reports an error.
- **Compile cost.** Linking re-links and optimizes the whole program on each
  compile: 20 ms at O0, 24 ms at O1, 40 ms at O2 for a standard-library-only
  host natively (release, `rayon` threads), 290 ms for two compiles at O2 in
  wasm (release, Node 22). Each compile builds a fresh database with the
  standard library, as the VM path does; that is most of the O0 cost.
  Optimizing only the new package's bodies would cut the O2 cost; the
  linker has no such scope yet.
- **`rayon` on wasm.** `rayon-core` falls back to a registry on the current
  thread when it cannot spawn threads, and `RAYON_NUM_THREADS` reads as
  absent, so no sequential path is needed. The `pack_wasm_package_compile_*`
  tests compile inside wasm32 under Node.
  The path uses no clock, environment, or thread-local state that fails on
  wasm; `fs::canonicalize` in the database returns an error that is handled.
- **Image size.** 1.6 MB compressed per packed program that can compile.
  Ship it as a separate file the loader fetches on first compile if this
  matters.
- **`with_types`** is still unsupported natively and is not covered here.
- **Hot swap.** The VM's patch mode (`LoadTarget::Patch`) has no AOT
  equivalent and is out of scope.

### Implementation

This section describes what is built; the sections above remain the design.

- **Emit.** `baml_wasm::compile_dynamic(program, roots, bases, options,
  DynamicSpec)` lowers a `CompiledPackage` program with an `IdRelocation`
  (`baml_native_plan::reloc`): every type tag, global slot, package id
  (`CurrentPackage`), and type-object index (`EvalTypeTemplate`) goes through
  it. Static metadata is planned by `prepare_static_metadata_relocated`, so
  entries carry their runtime identity. The module's descriptor is version 2
  with `PD_FLAG_DYNAMIC`. `baml_native_compile::emit` (feature `codegen`)
  builds the relocation from the `IdMap`, sets `init_order` to the new
  package only, and emits twice: a sizing emit at fixed bases, then the final
  emit at the ranges the runtime reserved for the measured sizes. The two
  must agree, or the compile fails with `EmitError::Unstable`.
- **Link keys.** `StaticLinkKeys` (`bex2_abi::static_meta`) gives, per
  metadata entry, the identity the runtime binds by: runtime package ids per
  linked package, the packages the module defines, `(runtime package id,
  package-local function index)` per function, and `(owner runtime package
  id, rule index within the package)` per impl rule. The host program writes
  them too, so dynamic modules can bind to host functions and rules.
- **Host image.** `baml_wasm::compile_with_image` embeds the compressed image
  and sets `PD_FLAG_CAN_COMPILE`. `baml_native_compile::emit::compile_static`
  embeds it only when `needs_host_image` finds `Package._compile` reachable.
  On wasm, `reach::analyze_with(.., ReachOptions { runtime_compile_natives:
  true })` resolves `Package._compile` and `Package._finish` to the runtime
  natives; the Cranelift backend still uses `analyze` and is unchanged.
- **Registration.** `bex2_runtime::dynamic::register_dynamic_program` loads a
  module in merge mode. `materialize_bound` takes a `Binding` that maps each
  metadata entry to an existing object (by type tag, by function key, by
  rule key) or marks it for creation. Created objects get their own arena;
  bound ones are never recreated, so identity holds across modules. New
  rules for an existing interface go into a new `ImplRuleTableObject` that
  replaces the interface's dynamic rule table. Type objects, class hooks, and
  interface associated names past the host's own ranges are answered by the
  `Registry` that `MaterializedProgram` now carries. Globals grow with
  `Runtime::grow_globals`, and the worker refreshes its cached pointer.
  `PackageObject.surface` holds the package's serialized `DynamicPackage`.
- **Natives.** `reflect.Package._compile` (`__baml_rust_M_7_reflect_0_7_Package_9__ucompile`)
  calls the compiler through `CompilerHooks`, a function-pointer table that
  `baml_native_compile::emit::install_compiler_hooks` fills, because `bex2_*`
  crates may not depend on the compiler. It returns synchronously on wasm.
  `reflect.Package._finish` (`__baml_rust_M_7_reflect_0_7_Package_8__ufinish`)
  checks the artifact's pins, instantiates through a `ModuleHost`, registers
  the module, runs its init as a root task
  (`StacklessDriver::spawn_package_init`), and returns the `Package`. Natively
  (non-stackless) `_finish` throws, because there is no `ModuleHost`.

#### Host imports and loader duties

The runtime module imports two functions from module `baml_host`:

| Import | Signature | Contract |
|---|---|---|
| `instantiate` | `(op: i32, bytes_ptr: i32, bytes_len: i32) -> ()` | Instantiate the module bytes against the runtime's memory, table, and exports (`env.memory`, `env.__indirect_function_table`, `env.BAML_WASM_WORKER`, `baml_rt_*`, `__baml_rust_*`). Then call `baml_wasm_complete(op, 1, ptr, 4)` with the 4-byte little-endian value of the new module's `BAML_PROGRAM` global, or `baml_wasm_complete(op, 2, ptr, len)` with a UTF-8 error. `op` is at least `0x8000_0000`. |
| `table_grow` | `(delta: i32) -> i32` | Grow the shared function table by `delta` slots and return the old size, or -1. |

The JS loader and the runtime `cdylib` must also:

1. Link the runtime with `LinkOptions::for_runtime_compile()` (or keep the
   unmerged runtime), so every symbol a dynamic module imports stays
   exported.
2. After registering the host program, call
   `bex2_runtime::runtime_compile::enable_for_host(worker, descriptor_addr)`.
3. Install `set_foreign_completion_handler(bex2_runtime::runtime_compile::complete_foreign)`
   (`baml_native_rt::host`), so completions of `instantiate` reach `_finish`.
4. Call `baml_native_compile::emit::install_compiler_hooks()` in a runtime
   built with the compiler.

None of this changes loading of a program with a version 1 descriptor.

`bex2_wasm` does steps 2 to 4 in `baml_wasm_register_program`, which accepts
descriptors of both versions. Step 4 needs the cargo feature `compiler`
(`build-runtime.sh --flavor compiler`: `full` plus `baml_native_compile` with
`codegen`). The module holds the compiler through a weak reference
(`__BAML_WEAK_COMPILER_INSTALL`) and keeps it with the feature export
`baml_feature_compiler`, like argument decoding, so a program that never
compiles can be linked against the compiler flavour without carrying the
compiler. Without the compiler, `Package._compile` throws
`E_RUNTIME_COMPILER_UNAVAILABLE`.

`baml pack --wasm` checks `baml_wasm::reaches_runtime_compile` for the
packed entry points. When it holds, pack builds the `HostImage` from the
checked world, emits with `compile_with_image`, defaults `--wasm-flavor` to
`compiler`, refuses a runtime module without `baml_feature_compiler`, and
links with the `baml_rt_*`, `__baml_rust_*`, and `BAML_WASM_WORKER` exports
kept (`pack_wasm::link_options(.., runtime_compile = true)`).

## Linking and size

`baml pack --wasm` (see [`baml pack --wasm`](#baml-pack---wasm)) links each
program into a runtime module with this linker. The linker, `baml_wasm::link::link(runtime, program, options)`, is a pure
function over the two modules' bytes:

1. Every program import is resolved by field name against the runtime's
   exports (the import's module name is not consulted) and type-checked:
   functions by signature, globals by value type and mutability, the memory
   and table by kind. Every problem is reported in one `LinkError::Imports`
   list.
2. Types are merged and deduplicated. The runtime's imports are kept. The
   program's functions and globals are appended after the runtime's, and
   every index in the program's code, element and data segments, global
   initialisers, and exports is rewritten with `wasm-encoder`'s `reencode`
   support. A program import of a runtime function becomes a direct
   reference to it. All code is re-encoded, which also shortens the padded
   LEBs that `wasm-ld` leaves in the runtime's code.
3. The memory's and table's initial sizes grow to cover the program's data
   and element segments, which are appended at their absolute offsets. A
   program segment that starts below the runtime's initial memory size or
   table length, or ends past the 32-bit address or table-index space, is a
   `LinkError::Layout`. The data-count section is kept consistent.
4. The export section keeps only what `ExportFilter` selects. The default
   keeps `memory`, `__indirect_function_table`, `BAML_PROGRAM`, and every
   export whose name starts with `baml_wasm_` or `baml_feature_`. Dropping
   the runtime's other exports is what lets their code be removed.
   `ExportFilter::with_features(names)` keeps only the named feature exports
   (see [Feature exports](#feature-exports-and-weak-references)).
5. Tree shaking keeps the functions reachable from the kept exports, the
   start function, and the element segments, following `call`,
   `return_call`, and `ref.func`, and removes the rest. Unused function and
   global imports, unused globals, and unused types are removed as well, so
   the host need not supply imports that only removed code used.
6. The `name` section is dropped by default or kept and rewritten to the new
   indices. Other custom sections (`producers`, `target_features`) are
   dropped by default. `linking`, `reloc.*`, and DWARF sections are always
   dropped, because re-encoding invalidates them.

The output is validated and deterministic.

### Table roots

By default every function in an element segment is a root, because its table
index may be stored anywhere. In a Rust module this keeps a lot of dead code:
every function whose address any linked code took, including the formatting
machinery that only removed functions use.

If the runtime module is linked with `-C link-arg=--emit-relocs`, `wasm-ld`
keeps the `linking` section and `reloc.CODE`/`reloc.DATA`, which record every
place that holds a table index (`R_WASM_TABLE_INDEX_SLEB` for an `i32.const`
in code, `R_WASM_TABLE_INDEX_I32` for a word in static data). With
`TableRoots::Relocations` the linker uses them: a runtime table slot is a root
if its index appears in static data (which the linker never removes) or in the
code of a reachable function; other runtime slots are left empty (null), and
table indices do not change. Program table slots are always roots. Before
using the relocations, the linker checks that each one points at the table
index of the function it names; relocation sections that a post-link tool
(for example `wasm-opt`) left stale are reported as an error. Without the
sections the option falls back to the default.

This is sound for non-PIC `wasm-ld` output, where a relocation is the only way
code or data obtains a table index. With the relocations the linker also
removes unused static data, which then stops keeping the functions it points
to (see [Static data](#static-data)). On the test
fixture (`crates/baml_wasm/tests/fixtures/rtmini.rs`, 58 KB with 128
functions), linking a one-function program gives 42 KB with the default roots
and 21 KB with relocation roots (80 instead of 108 functions). The runtime module build
should pass `--emit-relocs` so that `baml pack` can use it; the extra sections
cost nothing in the output, because they are dropped.

### Static data

`wasm-ld --emit-relocs` also keeps the `linking` section's symbol table, which
gives every static (`.rodata`, `.data`, `.bss` item, string literal, vtable)
as a data symbol with a segment, offset, and size, and records in
`reloc.CODE` and `reloc.DATA` every place that holds a data address
(`R_WASM_MEMORY_ADDR_*`). With `TableRoots::Relocations` the linker marks
data symbols live the way `--gc-sections` marks sections:

- A data symbol is live if the code of a live function, a global
  initialiser, or a live data symbol holds its address. A relocation with an
  addend (an address into the middle or just past the end of a symbol) keeps
  the symbol that contains the address it holds.
- A live data symbol keeps every function whose table index it holds (a
  vtable keeps its methods) and every data symbol whose address it holds.
- Program code and data reach runtime data only through runtime exports. A
  constant in the program that falls inside a data symbol that some runtime
  export's address global points into keeps that symbol.
- Bytes that only dead symbols cover are zeroed. When the memory is defined
  by the runtime and the segments are active and disjoint, each runtime
  segment is split at runs of 16 or more zero bytes, so dead data and `.bss`
  cost nothing in the output. Addresses do not change.

Before using the information the linker checks that each memory relocation
holds the address of the symbol it names plus its addend, and reports stale
sections as an error. It falls back to keeping every data symbol, and every
function any data symbol points to, when a segment is passive or has a
non-constant offset, when a PIC or TLS relocation is present, or when code
uses `memory.init` or `data.drop`. `TableRoots::RelocationsKeepData`
(`--wasm-table-roots relocs-keep-data`) selects that behaviour explicitly, for
comparison.

### Feature exports and weak references

Some runtime subsystems are reached only through a function pointer that
every program would otherwise keep. For those the runtime stores the pointer
in a static whose name contains `__BAML_WEAK_` and exports a function named
`baml_feature_<name>` that takes the pointer's address. In a static with that
marker, a table index does not keep its function. If no live code keeps the
function (normally because the feature export was dropped), the linker
removes it and zeroes the slot, so the static reads as `None`. Without data
symbol information every such reference is kept. The runtime code reading the
static must use a volatile read, so the optimiser does not fold the value at
build time.

`baml_feature_json_args` keeps the JSON argument decoder (`Embedding`'s
conversion of CLI and `--json-args` values to BAML values, with the
type-directed map and class construction it needs). `baml pack --wasm` keeps
it only when an entry point has parameters; a program linked without it
reports an `Arguments` failure if it is called with arguments.

### Size attribution

`baml_wasm::link::link_with_report` returns a `LinkReport` with the linked
module. It records, for every runtime and program function, global, and data
symbol, whether it was kept and the first reason it was kept (an export, the
start function, a table slot, a constant expression, a program address, or
another item), recorded during a breadth-first walk so that each chain is a
shortest one. It also computes a dominator tree over the kept items, which
gives the bytes that only one item keeps alive. `LinkReport::render` lists
the kept code by crate and by module (from demangled names), the largest
functions and data symbols, data by segment and by crate, code by root, and
the largest dominator subtrees. `chain(node)` gives the retention chain of
one item and `bytes_if_unreferenced(nodes)` the bytes that would go if
nothing referred to a set of items.

`baml pack --wasm` exposes this through two hidden flags:
`--wasm-link-report <PATH>` writes the rendered report, and `--wasm-why
<TEXT>` (repeatable) adds, for the items whose demangled name contains the
text, the bytes they keep and their retention chains.

### Runtime build

The runtime module is built with `opt-level = "s"`, fat LTO, and one codegen
unit. Runtime flavors (with and without the compiler, with and without HTTP)
keep code that a program cannot reach out of the file.

## `baml pack --wasm`

`baml pack --wasm` compiles the selected functions with `baml_wasm::compile`,
links the program module into a runtime module, and writes two files:

```sh
baml pack --wasm main -o greeter            # greeter.wasm, greeter.mjs
baml pack --wasm -f add -f sub -o tool      # subcommands, as with --native
baml pack --wasm --file script.baml -o out  # a single file instead of a project
baml pack --wasm --wasm-embed main -o app   # app.mjs only, module inlined
node greeter.mjs --name Ada
```

The `-o` path's `.mjs`, `.js`, or `.wasm` extension is replaced; the default
name is the function name in single-entry mode and the package name in
subcommand mode, as for `--native`. Target selection, `--file`, `-f`, and the
`--help` metadata checks are shared with `--native`.

It is a flag rather than `--target wasm32` because the output, the flags, and
the runtime it needs differ from a native target: `--target` names a Rust
target triple for `--native`, and `wasm32-unknown-unknown` is neither a
release target nor a Cranelift target. `--target wasm32...` is rejected with a
pointer to `--wasm`.

### Flags

| Flag | Meaning |
|---|---|
| `--wasm` | Produce `<name>.wasm` and `<name>.mjs`. Rejected together with `--native`, `--host-binary`, `--target`, `--runtime-lib`, or `--embed-telemetry`. |
| `--wasm-runtime <PATH>` | The runtime module: a file, or a directory searched as below. |
| `--wasm-flavor full\|lite` | The runtime flavour to look for. Default `full`. Ignored, with a warning, when the runtime is named as a file. |
| `--wasm-embed` | Write only `<name>.mjs`, with the module inlined as base64. The file then works on its own, copied anywhere. |
| `--wasm-names` | Keep the `name` section (function names in stack traces and profilers). Stripped by default. |

Hidden flags exist for size measurements: `--wasm-no-tree-shake`,
`--wasm-table-roots all|relocs|relocs-keep-data` (default `relocs`, which
falls back to `all` when the runtime module has no relocation sections), and
`--wasm-link-report <PATH>` and `--wasm-why <TEXT>` (see
[Size attribution](#size-attribution)). Any `--wasm-*` flag
without `--wasm` is an error.

### Finding the runtime module

The first of these that is set is used:

1. `--wasm-runtime <PATH>`.
2. `BAML_WASM_RUNTIME`.
3. `wasm-runtime/<flavour>/` next to the `baml-cli` executable, then in its
   parent directory. A debug or release `baml-cli` under `target/` therefore
   finds what `crates/bex2_wasm/build-runtime.sh` writes to
   `target/wasm-runtime/<flavour>/`.

A file is used as it is. In a directory, `<flavour>/runtime.relocs.wasm`,
`<flavour>/runtime.wasm`, `runtime.relocs.wasm`, and `runtime.wasm` are tried
in that order; the relocation build is preferred because it allows relocation
table roots. When nothing is found, the error names the source, every path
tried, and the `build-runtime.sh` command that produces the module.

### Unsupported programs

- A program that uses a user `rust` crate is rejected with a message that
  suggests `--native`: the runtime module only contains the standard
  library's crates. (User `rust function` declarations are currently rejected
  earlier, by the compiler, so this check is defensive.)
- A program that uses an optional standard-library module the runtime lacks
  (`baml.archive`, `baml.crypto`, `baml.csv`, `baml.http`, `baml.regex`,
  `baml.toml`, `baml.ws`, `baml.yaml` are missing from `lite`) fails at link
  time. The
  unresolved `__baml_rust_*` imports are mapped back to the module name, and
  the message suggests `--wasm-flavor full` or the `build-runtime.sh
  --features` value that adds it.
- Any other unresolved or mismatched import means the runtime module and
  `baml-cli` come from different versions, and the message says so.

Nothing is written when packing fails. Both files are written atomically
(a temporary file in the same directory, then a rename); the `.mjs` is
executable and starts with `#!/usr/bin/env node`.

### The `.mjs` module

The `.mjs` is the loader (`crates/bex2_wasm/js/loader.mjs`, included in
`baml-cli` at build time) followed by a short wrapper
(`crates/baml_cli/src/pack_wasm.mjs`). It has no dependencies and works in
Node 22 or later and in browsers. It finds the `.wasm` next to itself through
`import.meta.url` (with `node:fs` for `file:` URLs, `fetch` otherwise), or
decodes the inlined copy. It exports the loader's `BamlRuntime`, `BamlError`,
`VfsError`, and `Status`, and:

| Export | Meaning |
|---|---|
| `programInfo` | `{ name, mode, wasm, entryPoints }`; each entry point has `name`, `displayName`, `subcommand`, `doc`, and `params` (`name`, `required`, `type`, `flag`). |
| `compileModule()` | The compiled `WebAssembly.Module`, cached. |
| `instantiate(options)` | A `BamlRuntime` for repeated calls; `options` are the loader's (`files`, `env`, `stdout`, `stderr`, `cwd`, ...). |
| `call(name, args, options)` | One call on a fresh runtime. `args` is an object by parameter name or an array. Rejects with `BamlError` for uncaught exceptions, panics, and exits. |
| `run(argv, options)` | The packed entry point with command-line arguments; resolves to the exit code. Output goes to `options.stdout`/`stderr`, else to `process.stdout`/`stderr` in Node, else to `console`. |

`node <name>.mjs [args...]` calls `run` with the process arguments and the
process environment, writes output synchronously, and exits with the code. It
reads `BAML_WASM_MOUNT`, `BAML_MAX_HEAP_BYTES`, and `BAML_GC_STRESS` as
`run.mjs` does (see [Runner](#runner)); the mounted directories, including
empty subdirectories, are created in the VFS before the program starts, the
VFS working directory is the host's when it lies under a mount, and the
module's own `.mjs` and `.wasm` are not copied.

The runtime does not implement `--help` for a single function or after a
subcommand, so the wrapper prints that usage itself from `programInfo`, with
the same text and the same rules as `bex2_runtime::cli_entry` (`--help`
anywhere among the flags, an unknown flag before it is a usage error). A
native executable initializes the program before printing the usage; the
wrapper does not, so a program whose initialization fails prints the usage
under `--help` where the native executable prints the initialization error.

`baml pack` prints the module size (raw and gzip), the program module size,
the runtime flavour and size, the functions kept and removed, and the table
roots used.

### Pack output sizes

`.wasm` bytes / `gzip -9` bytes, on macOS arm64 with the runtime modules from
`crates/bex2_wasm/build-runtime-all.sh` (full: 4,454,653 / 1,520,575 bytes
without relocation sections; lite: 3,174,338 / 1,053,404). "Program module"
is the size `baml_wasm::compile` emits before linking. The programs are in
`crates/baml_cli/tests/fixtures/wasm_size/`: `hello` prints one line; the
others are the programs of `cranelift_e2e.rs` tests
(`e2e_arithmetic_loops_recursion_floats_strings_switch`,
`e2e_classes_arrays_maps_tuples_enums`,
`e2e_json_decode_generic_omit_nulls_and_structural_hooks`,
`e2e_concurrency_future_combinators`,
`e2e_stdlib_string_math_path_time_regex_crypto_random_sap`, and the largest,
`e2e_reflect_kinds_views_instantiate_and_anyclass`). `stdlib` uses
`baml.regex` and `baml.crypto`, so it cannot be packed against `lite`.

| Program | Program module | Flavour | No tree shaking | All-slots roots | Relocation roots | Functions kept |
|---|---|---|---|---|---|---|
| hello | 10,140 | full | 4,168,659 / 1,500,702 | 3,089,872 / 1,104,301 | 666,260 / 253,444 | 1,323 |
| hello | 10,140 | lite | 2,976,174 / 1,035,992 | 2,485,155 / 863,873 | 662,193 / 252,953 | 1,297 |
| arithmetic | 17,663 | full | 4,176,252 / 1,503,008 | 3,096,539 / 1,105,953 | 671,093 / 254,574 | 1,312 |
| arithmetic | 17,663 | lite | 2,983,768 / 1,038,635 | 2,491,818 / 865,448 | 667,022 / 254,085 | 1,286 |
| classes | 37,256 | full | 4,195,608 / 1,507,579 | 3,127,986 / 1,116,314 | 1,027,729 / 381,661 | 1,776 |
| classes | 37,256 | lite | 3,003,122 / 1,044,484 | 2,523,265 / 874,473 | 1,023,716 / 381,048 | 1,750 |
| json | 19,112 | full | 4,177,595 / 1,504,091 | 3,101,342 / 1,108,511 | 1,037,798 / 386,961 | 1,850 |
| json | 19,112 | lite | 2,985,109 / 1,039,607 | 2,496,621 / 867,500 | 1,033,692 / 386,369 | 1,822 |
| futures | 173,475 | full | 4,333,037 / 1,542,679 | 3,302,266 / 1,164,625 | 1,154,268 / 416,134 | 1,931 |
| futures | 173,475 | lite | 3,140,550 / 1,080,140 | 2,697,480 / 924,615 | 1,150,180 / 415,567 | 1,905 |
| stdlib | 479,338 | full | 4,636,822 / 1,586,626 | 3,928,324 / 1,326,528 | 3,115,458 / 1,034,984 | 3,672 |
| stdlib | | lite | n/a | n/a | n/a | |
| reflect | 497,489 | full | 4,657,798 / 1,562,197 | 3,619,141 / 1,182,768 | 1,527,291 / 450,706 | 1,894 |
| reflect | 497,489 | lite | 3,465,291 / 1,099,470 | 3,014,420 / 942,424 | 1,523,236 / 450,035 | 1,868 |

Command (from `baml_language/`, after `crates/bex2_wasm/build-runtime-all.sh`
and `cargo build -p baml_cli --bin baml-cli`):

```sh
crates/baml_cli/tests/wasm-size-table.sh
```

Relocation roots remove unused static data and the code that only that data
points to (vtables, formatting and panic machinery, crates such as
`regex-automata`, `toml_edit`, and `miniz_oxide` that only unused statics
referred to). For hello world they keep 1,323 of 5,790 functions and store
75 KB of the runtime's 926 KB of static data. Before data symbols were used
(`--wasm-table-roots relocs-keep-data`), hello world was 2,263,927 / 796,488
bytes with 2,929 functions.

Programs without entry-point parameters drop the JSON argument decoder
(`hello`, `arithmetic`); `classes`, `json`, and `futures` keep it, which costs
about 360 KB, most of it the type-directed value construction in
`baml_type` and `bex2_runtime::json`. `stdlib` brings in the regex and
crypto crates. `lite` now differs from `full` by a few KB, because the code
that only `full` has is unreachable from these programs.

For hello world the largest remaining items are program registration (147
KB: the metadata deserializer and `materialize_bound`), the collector (67
KB), the scheduler (53 KB), `serde_json` (68 KB, used by the embedding for
the init configuration and call outcomes), the VFS exports (44 KB),
`BigInt` formatting (31 KB), and float formatting (19 KB). Use
`--wasm-link-report` to see the current figures.

## Testing

- **Emitter unit tests** build function IR by hand, encode it, validate it with
  `wasmparser`, and run it in Node against a mock runtime written in
  JavaScript. The mock implements suspension and a moving collector that walks
  frames through the site table, so the spill, reload, and resume protocol is
  tested without the real runtime.
- **Runtime tests** run the existing native suites, which also cover the
  layout rule, plus frame-walker tests that build frames by hand.
- **Runtime module tests** (`cargo nextest run -p bex2_wasm`; the setup script
  builds the module) check the module's imports and exports against the
  runtime import table, run the runtime alone in Node (initialization, idle
  tick, every VFS helper, env and clock imports, late completions, memory
  growth), and test the loader's HTTP import against a local server through
  the completion protocol (whole, chunked, and SSE bodies, abort, timeouts),
  and its WebSocket imports against a local WebSocket server
  (`tests/js/ws.mjs`, `ws_server.mjs`: ordering, queued events, headers,
  close handshakes and the close-code mapping, an abrupt disconnect, connect
  timeout, refused and invalid URLs, cancel, release, an injected
  constructor, no constructor). `pack_wasm_e2e` packs a `baml.ws` program and
  compares it with the native client against the same server.
- **Conformance**: `BAML_E2E_BACKEND=wasm cargo nextest run -p baml_tests
  --test cranelift_e2e` compiles every program of the native end-to-end suite
  with `baml_wasm::compile` as well, links it into `runtime.wasm`, and runs it
  with `run.mjs` in place of the native executable, with the native test's
  arguments, environment (including `BAML_GC_STRESS=1` where the test sets
  it), and expected output. The test's temporary directory is mounted into
  the VFS. The harness links `runtime.relocs.wasm` with relocation roots, as
  `baml pack` does, so static-data shaking is covered. `BAML_E2E_KEEP=<dir>`
  keeps the linked modules. Build the runtime module first. On 2026-12-11,
  100 of the 103 tests pass; the three that fail
  use `baml.sys.shell`, `baml.ws.connect` (both `HostUnavailable` on wasm),
  and a user `rust` crate.
  `BAML_E2E_KEEP_NAMES=1` keeps the `name` section for profiling; point
  `BAML_WASM_RUNTIME` at `runtime.relocs.wasm`, which has one.
- **Runtime stress**: `crates/baml_tests/tests/wasm_runtime_stress.rs` runs
  programs for suspension (in class hooks, at depth, during collection),
  concurrency (thousands of tasks, cancellation, `race`, preemption of loops
  and tail recursion), limits (catchable `StackOverflow` for each frame shape,
  task-stack and heap exhaustion), and host I/O (file system, output) on the
  native backend, and with `BAML_E2E_BACKEND=wasm` on both, comparing the
  output, mostly with and without `BAML_GC_STRESS=1`.
- **Differential tests**: `crates/baml_tests/tests/wasm_differential.rs`
  compiles each program in `tests/wasm_diff/` with the native backend at
  every MIR opt level, and with the wasm backend as well when
  `BAML_E2E_BACKEND=wasm` is set. Opt level One runs with
  `BAML_GC_STRESS=1`. Every run must print the program's `.out` file, which
  `BAML_DIFF_BLESS=1` writes from the native run; each expectation was also
  checked against the VM where the VM supports the program. The `adhoc` test
  runs one file (`BAML_DIFF_FILE`, optionally `BAML_DIFF_VM=1`), and
  `corpus_matrix` (`BAML_DIFF_CORPUS=1`) runs every `baml_src/ns_*` test
  namespace on both backends under collector stress and compares the
  per-test verdicts.
- **Linker tests** (`cargo nextest run -p baml_wasm`) link hand-built
  programs into rustc-built fixtures (`tests/fixtures/rtmini.rs` and
  `rtdata.rs`) and compare results in Node against the unlinked module.
  `tests/link_data.rs` covers static-data shaking: vtables, chains of
  statics, addresses with addends, strings, function-pointer tables,
  mutable statics, a static only the program reads, weak references, and
  retention chains.
- **Adversarial testing**: independent agents write programs designed to break
  the backend (deep recursion, suspension inside loops and handlers, collection
  at every site, large frames, irreducible control flow) and compare against
  the native backend and the VM.

## Open issues

Tracked here until resolved.

- Engine call-stack overflow. A wasm engine traps when its own stack overflows,
  and the trap cannot be turned into a BAML panic. The engine charge (see
  [Linear-memory frames](#linear-memory-frames)) keeps BAML frames within about
  512 KiB of engine stack at the default task stack size, which costs depth:
  wide functions recurse only a few levels. The engine cost comes from the
  number of wasm locals, which grows with the number of live values far faster
  than the linear-memory frame does.
- Function body size. Every value live across an allocation is spilled and
  reloaded at every allocation site, so code size grows with the product of
  live values and sites. A recursive function with 300 live strings exceeds the
  engine's limit of 7,654,321 bytes per function body and fails to compile;
  native compiles it (`wasm_runtime_stress`,
  `open_repro_function_with_300_live_values_exceeds_body_size_limit`).
- Heap exhaustion traps the module instead of raising a BAML panic (see
  [Panics](#panics)).
- User-written `rust "<crate>"` functions need a custom runtime module build;
  there is no object-level linker for wasm. Linking such a program reports
  its `__baml_rust_*` imports as not exported by the runtime module.
- `std_net` and `std_process` have no browser implementation. `baml.ws`
  runs on the host's `WebSocket`, with the differences listed under
  [WebSocket](#websocket); browsers cannot send its request headers.
- The embedding does not drain finalizers when a call finishes, as the
  native packed executable does at exit.
- A function whose wasm signature has more than 1000 parameters fails
  validation, which is the limit of `wasmparser` and V8. Boxed values take
  two wasm parameters, so about 500 boxed BAML parameters is the maximum. The
  native backend has no such limit.
- A function body larger than 7,654,321 bytes fails validation, which is V8's
  limit. Body size grows faster than linearly with the number of values live
  across calls: a function with about 450 live strings, floats, and arrays
  and one call per statement exceeds it, while the native backend compiles
  it.
- `return_call` is not emitted when the callee needs more than 24 more stack
  argument slots than the caller (see `tail_call_stack_growth_ok`), because
  V8's Liftoff tier on arm64 aborts the process on such a tail call. Mutual
  recursion through such a call therefore uses stack.

## Implementation status

| Part | State |
|---|---|
| Design | Written |
| Runtime layout rule and wasm32 build of the type, ABI, and heap crates | Done: `Word64`, `(u64, u64)` value ABI, worker `top_fp`/`resume_value`/fuel/status; the three crates pass `cargo check` for wasm32 |
| Emitter core (IR, structuring, sites, encoding) with mock-runtime tests | Done (`baml_wasm`). The planner stores and reloads every live value at every site; the optimised spill planner is not integrated (see below) |
| `baml_native_plan` extraction | Done; builds for wasm32 |
| Heap on linear memory, frame walker | Done: `va_arena` wasm backend, heap budget, clock hook, site table, walker and root hook; runs on wasm, including collector stress |
| Scheduler split and driver | Done: `cfg(stackless)`, parking entry points, task stacks, driver, root tasks, fuel and overflow, init as tasks, embedding API, output writer; tested natively with hand-written frame-protocol functions and on wasm by the conformance run |
| MIR lowering | Done (`baml_wasm::compile`): every program in `cranelift_e2e.rs` that links on its own compiles and validates; mock-runtime execution covers arithmetic, control flow, calls, exceptions, and suspension in a loop. Calls with a named argument layout go through `baml_rt_call_value_prepare`. Runs on the real runtime (see Conformance run) |
| Runtime module, host loader | Done: `bex2_wasm` (`build-runtime.sh`, full and lite flavours), `js/loader.mjs`, `js/run.mjs`; tested in Node |
| VFS and `std_*` on wasm | Done: `baml_native_rt::host` (imports, completions) and `vfs`; every `std_*` crate builds for wasm32 with the same `__baml_rust_*` exports as native; VFS, host-fetch, host-WebSocket, and host-path code tested natively against a fake host and inside the runtime module in Node |
| Linker and `baml pack` | Done: `baml_wasm::link` (tested in Node against a rustc-built fixture) and `baml pack --wasm` (`crates/baml_cli/tests/pack_wasm_e2e.rs`, compared with `--native` output) |
| Runtime compilation | Compile and link done (`baml_native_compile`). The `compiler` flavour of the runtime module carries the compiler; `baml pack --wasm` selects it for a program that reaches `reflect.Package.compile`. Compiling, loading, initializing, and calling a package works on wasm in Node (`pack_wasm_e2e`, the `package_compile` tests), including mounting the host package and another compiled package |
| Conformance run | 119 of 121 `cranelift_e2e` tests pass on wasm (`BAML_E2E_BACKEND=wasm`); the rest need `shell` or a user `rust` crate |
| Hardening and CI parity | Done: backend-selecting cargo features removed, site table validation tightened, VFS path fixes, bounded host retries, deferred native panics; wasm32 release build and `clippy-wasm` pass for all 107 wasm-enabled crates |
| Adversarial testing | First round done on the emitter core and linker (6 bugs fixed, 20 tests) and on the scheduler, frame walker, and VFS (8 bugs fixed, 64 tests); round on compiled programs done (2 bugs fixed, 12 differential programs, corpus matrix over 318 namespaces) |
| Runtime module size | Done: the linker removes unreferenced static data and optional features; a packed hello-world is 666 KB (253 KB gzipped). Not yet adversarially tested |
| Program module size | Not integrated: the spill planner that cut program modules by 37% on the corpus was not merged (see below) |
| Performance | Not measured: the benchmark suite was not merged (see below) |

### Unmerged work

Three pieces of work were stopped before they were integrated. They were
saved as patches under `target/wasm-snapshots/inflight/` on the machine they
were written on; `target/` is not tracked, so they are not in the repository.

- The optimised spill planner (slot sharing and local compaction), which cut
  program modules by 37% on the corpus. It has to be rewritten unless the
  patch `code-size-spill-planner.vs-baseO.patch` is recovered.
- The `tools/wasmbench` benchmark suite (native, wasm, and VM), patch
  `performance-benchmarks.vs-baseN.patch`.
- An earlier attempt at the compiler flavour of the runtime module, which
  the implementation described under
  [Runtime compilation](#runtime-compilation) replaces.

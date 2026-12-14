# Vendored Cranelift Patches

Upstream base:
- `cranelift-codegen 0.138.0` (from crates.io / `bytecodealliance/wasmtime`)
- `cranelift-codegen-meta 0.138.0` (from crates.io / `bytecodealliance/wasmtime`)

Wired via `[patch.crates-io]` in `baml_language/Cargo.toml` and excluded from the
workspace so upstream formatting and lints stay isolated.

## Patch 1: `MemFlags` `relaxed` bit (Bit 5) for tear-free relaxed / publication-safe 128-bit atomics

- `vendor/cranelift-codegen/src/machinst/mod.rs`
- `vendor/cranelift-codegen/src/ir/memflags.rs`
  - Added `BIT_RELAXED = 1 << 5` on `MachMemFlags`, forwarding `relaxed()`,
    `set_relaxed()`, `with_relaxed()`, `Display` (`" relaxed"`), and
    `MemFlagsData::set_by_name("relaxed")`.
  - Standard Cranelift CLIF `atomic_load`/`atomic_store` (without `relaxed`)
    remains 100% `SeqCst`.

## Patch 2: AArch64 `FEAT_LSE2` single-copy 128-bit atomic load & store

- `vendor/cranelift-codegen-meta/src/isa/arm64.rs`
  - Added boolean ISA setting `has_lse2` (default `false`).
- `vendor/cranelift-codegen/src/isa/aarch64/inst.isle`
  - Added `MInst::LoadAcquire128Lse2 { rt1, rt2, rn, flags, relaxed }` and
    `MInst::StoreRelease128Lse2 { rt1, rt2, rn, flags, relaxed }`, the
    `use_lse2` extractor, `mem_flags_relaxed`, and `load_acquire_128_lse2` /
    `store_release_128_lse2` helpers.
- `vendor/cranelift-codegen/src/isa/aarch64/lower/isle.rs`
  - Implemented `use_lse2` (`self.backend.isa_flags.has_lse2()`) and
    `mem_flags_relaxed` (`flags.relaxed()`).
- `vendor/cranelift-codegen/src/isa/aarch64/lower.isle`
  - Added priority-3 (`relaxed == true`) and priority-2 (`SeqCst`) rules
    guarded by `(use_lse2)` for `atomic_load $I128` and `atomic_store $I128`.
    Priority-1 `ldaxp`/`stxp` and `ldxp`/`stlxp` rules remain the fallback
    when `has_lse2` is `false`.
- `vendor/cranelift-codegen/src/isa/aarch64/inst/mod.rs`
  - `LoadAcquire128Lse2` marks `rn` as `reg_use` and `rt1`, `rt2` as
    `reg_early_def` (guaranteeing `rt1 != rt2` per ARMv8 §C6.2.130 and keeping
    `rn` intact on trap).
  - `StoreRelease128Lse2` marks `rn`, `rt1`, `rt2` as `reg_use`.
  - Added `pretty_print_inst` formatting (`ldp ...` /
    `dmb ish ; ldp ... ; dmb ishld` and `dmb ishst ; stp ...` /
    `dmb ish ; stp ... ; dmb ish`).
- `vendor/cranelift-codegen/src/isa/aarch64/inst/emit.rs`
  - Added `enc_dmb_ishst()` (`0xD503_3ABF`) and `enc_dmb_ishld()` (`0xD503_39BF`).
  - `LoadAcquire128Lse2`:
    - `relaxed == true`: optional trap, bare `ldp rt1, rt2, [rn]` (0 fences;
      ARMv8 address-dependency orders dependent dereferences).
    - `relaxed == false`: `dmb ish`, optional trap, `ldp rt1, rt2, [rn]`,
      `dmb ishld` (full `SeqCst`; leading `dmb ish` prevents Store Buffering
      reordering before a prior `stlr`, avoiding LLVM #62652 / GCC PR108891).
  - `StoreRelease128Lse2`:
    - `relaxed == true`: `dmb ishst`, optional trap, `stp rt1, rt2, [rn]`
      (Store-Store publication barrier, 0 full `dmb ish`, 0 trailing barrier).
    - `relaxed == false`: `dmb ish`, optional trap, `stp rt1, rt2, [rn]`,
      `dmb ish` (full `SeqCst`).

## Patch 3: x86_64 `+avx` read-only 128-bit atomic load & loop-free atomic store

- `vendor/cranelift-codegen/src/isa/x64/inst.isle`
- `vendor/cranelift-codegen/src/isa/x64/lower/isle.rs`
  - Added `mem_flags_with_aligned` (`flags.with_aligned(true)`) so
    16-byte-aligned 128-bit atomics always use aligned `XmmMemAligned128`
    operands instead of silently degrading to unaligned `vmovdqu`, and
    `mem_flags_relaxed` (`flags.relaxed()`).
- `vendor/cranelift-codegen/src/isa/x64/lower.isle`
  - Added priority-3 (`relaxed == true`) and priority-2 (`SeqCst`) rules
    guarded by `(if-let true (has_avx))` (Intel SDM Vol. 3 §8.1.1 & AMD APM
    Vol. 2 §7.3.1):
    - `atomic_load $I128`: `vmovdqa xmm, [addr]` + `vmovq lo, xmm` +
      `vpextrq hi, xmm, 1` (read-only, no `lock cmpxchg16b`, no `mfence` on
      x86-TSO).
    - `atomic_store $I128` (`relaxed == true`): `vmovq` + `vmovq` +
      `vpunpcklqdq` + `vmovdqa [addr], xmm` (0 `mfence`; x86-TSO guarantees
      Store-Store publication ordering in hardware).
    - `atomic_store $I128` (`relaxed == false`): same VEX `vmovdqa` store
      followed by `mfence` (full `SeqCst`, loop-free, no fixed register clobbers).
  - Priority-1 `lock cmpxchg16b` rules remain the fallback when `has_avx` is
    `false`.

## Patch: stack bound check that returns to the caller

Cranelift's `stack_limit` check traps (`udf` / `ud2`), reads its limit through a `vmctx` parameter, and computes `limit + frame_size`, which wraps when the limit word is poisoned to `usize::MAX` to request a safepoint. BAML needs a check that throws a catchable `StackOverflow`, reads its bound through the pinned register, and runs before the prologue writes the frame.

- `vendor/cranelift-codegen/src/ir/function.rs`, `src/ir/mod.rs`
  - Added `ir::StackBoundCheck { bound_offset, overflow: FuncRef, unchecked_bytes }` and `FunctionStencil::stack_bound_check: Option<StackBoundCheck>`.
- `vendor/cranelift-codegen/src/machinst/abi.rs`
  - Added `ABIMachineSpec::gen_stack_bound_check` (default: unimplemented).
  - `Callee::new` resolves `overflow` to its `ExternalName`. `gen_prologue` emits the check right after the frame record is pushed, before the stack limit check, the probes and the register saves, when the prologue writes more than `unchecked_bytes` below the caller's stack pointer. The frame size it checks is Cranelift's `total_stacksize` (the same quantity `stack_limit` checks), rounded up to the probe size because the probe loop rounds up. The exit sequence is `gen_epilogue_frame_restore` plus `gen_return` for a layout whose `tail_args_size` is `incoming_args_size`, since the incoming argument area grows later, in the register saves.
- `vendor/cranelift-codegen/src/isa/aarch64/` (`abi.rs`, `inst.isle`, `inst/mod.rs`, `inst/emit.rs`, `lower/isle.rs`)
  - `gen_stack_bound_check`: `ldr x16, [x21, #off]`, `add x16, x16, #size` (through x17 when not an imm12), `cmp sp, x16`, then the new pseudo-instruction `StackBoundExit`, which emits `b.hs ok ; mov x0, x21 ; bl overflow ; <exit> ; ok:`.
- `vendor/cranelift-codegen/src/isa/x64/` (`abi.rs`, `inst.isle`, `inst/mod.rs`, `inst/emit.rs`, `lower/isle.rs`)
  - `gen_stack_bound_check`: `mov r10, [r15 + off]`, `add r10, size`, `cmp rsp, r10`, then `StackBoundExit`: `jbe ok ; mov rdi, r15 ; call overflow ; <exit> ; ok:` (`rcx` for `windows_fastcall`).

## Hygiene

- `vendor/cranelift-codegen/src/dominator_tree/simple.rs` (line 2): trimmed 3
  trailing spaces in an upstream doc comment so the repo's pre-commit
  `trailing-whitespace` hook passes cleanly.

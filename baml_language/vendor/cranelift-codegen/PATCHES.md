# Vendored Cranelift Patches

Upstream base:
- `cranelift-codegen 0.138.0` (from crates.io / `bytecodealliance/wasmtime`)
- `cranelift-codegen-meta 0.138.0` (from crates.io / `bytecodealliance/wasmtime`)

Wired via `[patch.crates-io]` in `baml_language/Cargo.toml` and excluded from the
workspace so upstream formatting and lints stay isolated.

## Patch 1: AArch64 `FEAT_LSE2` single-copy 128-bit atomic load & store

- `vendor/cranelift-codegen-meta/src/isa/arm64.rs`
  - Added boolean ISA setting `has_lse2` (default `false`).
- `vendor/cranelift-codegen/src/isa/aarch64/inst.isle`
  - Added `MInst::LoadAcquire128Lse2` and `MInst::StoreRelease128Lse2`, the
    `use_lse2` extractor, and `load_acquire_128_lse2` / `store_release_128_lse2`
    helpers.
- `vendor/cranelift-codegen/src/isa/aarch64/lower/isle.rs`
  - Implemented `use_lse2` reading `self.backend.isa_flags.has_lse2()`.
- `vendor/cranelift-codegen/src/isa/aarch64/lower.isle`
  - Added priority-2 rules guarded by `(use_lse2)` for `atomic_load $I128` and
    `atomic_store $I128`. Priority-1 `ldaxp`/`stxp` and `ldxp`/`stlxp` rules
    remain the fallback when `has_lse2` is `false`.
- `vendor/cranelift-codegen/src/isa/aarch64/inst/mod.rs`
  - `LoadAcquire128Lse2` marks `rn` as `reg_use` and `rt1`, `rt2` as
    `reg_early_def` (guaranteeing `rt1 != rt2` per ARMv8 §C6.2.130 and keeping
    `rn` intact on trap).
  - `StoreRelease128Lse2` marks `rn`, `rt1`, `rt2` as `reg_use`.
  - Added `pretty_print_inst` formatting (`dmb ish ; ldp ... ; dmb ishld` and
    `dmb ish ; stp ... ; dmb ish`).
- `vendor/cranelift-codegen/src/isa/aarch64/inst/emit.rs`
  - Added `enc_dmb_ishld()` (`0xD503_39BF`).
  - `LoadAcquire128Lse2`: `dmb ish`, optional trap, `ldp rt1, rt2, [rn]`,
    `dmb ishld` (read-only, single-copy atomic, full `SeqCst`; the leading
    `dmb ish` prevents Store Buffering reordering before a prior `stlr`,
    avoiding LLVM #62652 / GCC PR108891).
  - `StoreRelease128Lse2`: `dmb ish`, optional trap, `stp rt1, rt2, [rn]`,
    `dmb ish` (loop-free, single-copy atomic, full `SeqCst`).

## Patch 2: x86_64 `+avx` read-only 128-bit atomic load & loop-free atomic store

- `vendor/cranelift-codegen/src/isa/x64/inst.isle`
- `vendor/cranelift-codegen/src/isa/x64/lower/isle.rs`
  - Added `mem_flags_with_aligned` helper (`flags.with_aligned(true)`) so
    16-byte-aligned 128-bit atomics always use aligned `XmmMemAligned128`
    operands instead of silently degrading to unaligned `vmovdqu`.
- `vendor/cranelift-codegen/src/isa/x64/lower.isle`
  - Added priority-2 rules guarded by `(if-let true (has_avx))` (Intel SDM
    Vol. 3 §8.1.1 & AMD APM Vol. 2 §7.3.1):
    - `atomic_load $I128`: `vmovdqa xmm, [addr]` + `vmovq lo, xmm` +
      `vpextrq hi, xmm, 1` (read-only, no `lock cmpxchg16b`, no `mfence` on
      x86-TSO).
    - `atomic_store $I128`: `vmovq xmm_lo, lo` + `vmovq xmm_hi, hi` +
      `vpunpcklqdq xmm, xmm_lo, xmm_hi` + `vmovdqa [addr], xmm` + `mfence`
      (loop-free, no fixed `rax`/`rdx`/`rbx`/`rcx` clobbers).
  - Priority-1 `lock cmpxchg16b` rules remain the fallback when `has_avx` is
    `false`.

## Hygiene

- `vendor/cranelift-codegen/src/dominator_tree/simple.rs` (line 2): trimmed 3
  trailing spaces in an upstream doc comment so the repo's pre-commit
  `trailing-whitespace` hook passes cleanly.

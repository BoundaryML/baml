# Vendored Cranelift Patches

Upstream base:
- `cranelift-codegen 0.138.0` (from crates.io / `bytecodealliance/wasmtime`)
- `cranelift-codegen-meta 0.138.0` (from crates.io / `bytecodealliance/wasmtime`)
- `cranelift-frontend 0.138.0` (from crates.io / `bytecodealliance/wasmtime`)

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

## Patch 4: `MemFlags` `nopublish` bit (Bit 6)

- `vendor/cranelift-codegen/src/machinst/mod.rs`
- `vendor/cranelift-codegen/src/ir/memflags.rs`
- `vendor/cranelift-codegen/src/isa/aarch64/inst/emit.rs`
- `vendor/cranelift-codegen/src/isa/aarch64/inst/mod.rs`
  - A `relaxed nopublish` 128-bit store is for a value that points to nothing
    (an `int`, `float` or `bool`). It is as tear-free as a `relaxed` one, but
    has no earlier writes to publish, so FEAT_LSE2 emits a bare `stp` without
    the `dmb ishst`. Other lowerings ignore the flag: they have no separate
    fence to leave out.

## Patch 5: spill around cold safepoints only

- `vendor/cranelift-frontend/src/frontend/safepoints/rare.rs` (new)
- `vendor/cranelift-frontend/src/frontend/safepoints.rs`
  - Upstream spills a stack-map value at its definition and reloads it at every
    use as soon as it is live across any safepoint. `rewrite_rare` runs first
    and takes the values that are live across safepoints in cold blocks only.
    It spills and reloads them there, and merges the reloaded value with the
    original one through block parameters. All other values are rewritten as
    upstream does.
  - Under debug assertions, the pass reruns its liveness analysis on the result
    and panics if any stack-map value is still live across a safepoint.

## Patch 6: AArch64 pinned-register addressing and sign-bit branches

- `vendor/cranelift-codegen/src/isa/aarch64/inst.isle`
  - Added a priority-9 `amode_no_more_iconst` rule: a load or store whose address is `get_pinned_reg` plus a scaled 12-bit offset uses the pinned register (`x21`) as its base directly, instead of copying it into a fresh register first. It applies only when the register still holds the value read (`pinned_reg_holds`).
  - Declared the `pinned_reg` and `pinned_reg_holds` constructors.
- `vendor/cranelift-codegen/src/isa/aarch64/lower/isle.rs`
  - Implemented `pinned_reg` (`regs::pinned_reg()`) and `pinned_reg_holds`: the `get_pinned_reg` is in the same block as the instruction being lowered, within 32 instructions, with no call (a callee may move the task to another worker) and no `set_pinned_reg` in between.
- `vendor/cranelift-codegen/src/machinst/lower.rs`
  - Added `Lower::cur_inst()`.
- `vendor/cranelift-codegen/src/isa/aarch64/lower.isle`
  - `brif (icmp slt x, 0)` on `i64` lowers to `tbnz x, #63` and `brif (icmp sge x, 0)` to `tbz x, #63`.

## Patch 7: AArch64 `sdiv_unchecked`

- `vendor/cranelift-codegen-meta/src/isa/arm64.rs`
  - Added boolean ISA setting `sdiv_unchecked` (default `false`).
- `vendor/cranelift-codegen/src/isa/aarch64/inst.isle`, `lower/isle.rs`
  - Added the `use_sdiv_unchecked` extractor.
- `vendor/cranelift-codegen/src/isa/aarch64/lower.isle`
  - With the setting, `sdiv.i64` and `srem.i64` lower to the bare `sdiv` (and `msub`) with no zero-divisor trap and no `INT_MIN / -1` trap; the embedder checks the divisor for zero itself, and `INT_MIN / -1` returns the hardware result (`INT_MIN`). `sdiv_safe_divisor_i64` moves to priority 3 so a constant divisor still takes its rule first.

## Patch 8: AArch64 shifted operands and narrow-load extension

- `vendor/cranelift-codegen/src/isa/aarch64/lower.isle`
  - `iadd.i64` with an `ushr`/`sshr`-by-constant operand folds the shift into the add (`add x, y, z, lsr #k` / `asr #k`); `isub.i64` likewise for its right operand. Only 64-bit, since a narrower value's register may hold junk above its width.
- `vendor/cranelift-codegen/src/isa/aarch64/inst.isle`, `lower/isle.rs`
  - Added `lshr_from_imm64` and `ashr_from_imm64`.
  - `put_in_reg_zext32` of a little-endian `i8`/`i16` `load` returns the loaded register as is: `ldrb`/`ldrh` already zero the upper bits.

## Patch 9: AArch64 equality against a product

- `vendor/cranelift-codegen/src/isa/aarch64/inst.isle`
  - Added priority-10 `emit_icmp` rules: `x == y * z` and `x != y * z` on `i64` lower to `msub t, y, z, x` tested against zero (`cbz`/`cbnz` under a branch) instead of `mul` and `cmp`. The mid-end rewrites `x % c == 0` for a constant `c` into `x == (x / c) * c`, so this is the shape every such test reaches the backend in.
## Patch 10: AArch64 frame-pointer comparisons

- `vendor/cranelift-codegen/src/isa/aarch64/inst.isle`
  - Added a priority-9 `emit_icmp` rule: a 64-bit comparison whose left operand is `get_frame_pointer` compares `fp` (`x29`) directly instead of copying it into a fresh register first. The function prologue's stack-limit check (`fp < limit`) drops one `mov` per call.

## Hygiene

- `vendor/cranelift-codegen/src/dominator_tree/simple.rs` (line 2): trimmed 3
  trailing spaces in an upstream doc comment so the repo's pre-commit
  `trailing-whitespace` hook passes cleanly.

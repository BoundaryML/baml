# Native (Cranelift AOT) Compilation Stack: Architecture

This document describes how BAML source becomes a native executable: the crates, the data structures that cross each boundary, the phase order inside each stage, and the invariants every stage relies on. It is the reference for the deletion-focused refactor of this stack. Section 4 lists every fact that is computed in one place and re-derived in another; section 5 states the design those duplicates collapse into.

Parser, AST, HIR and TIR basics, Salsa, scopes and name resolution are covered in [ARCHITECTURE.md](ARCHITECTURE.md) and are only summarized here. Paths are relative to `baml_language/crates/` unless stated otherwise.

---

## 1. Scope and pipeline

### 1.1 End-to-end diagram

```
 BAML source (.baml files, one SourceRoot per package)
   │  baml_parser::typed_tree                        → baml_syntax::FileTree          [baml_syntax]
   ▼
 baml_compiler2_ast::lower_tree::lower_file          → Vec<ast::Item>, ExprBody arenas [baml_compiler2_ast]
   ▼
 baml_compiler2_hir  (file_semantic_index, ItemTree, *_data / *_source_map, package_items)
   │                                                 → FunctionData, ClassData, …     [baml_compiler2_hir]
   ▼
 baml_compiler2_hir_ty  (infer_body, impl_facts, effects, package_interface)
   │                                                 → InferenceResult, ImplFacts     [baml_compiler2_hir_ty]
   ├──────────────────────────────┐
   ▼                              ▼
 package_interface::export_interface_ref(root)       baml_compiler2_mir::lower_package_local(root, OptLevel::Zero)
   → BcuMeta  (".bmeta")  [baml_bcu]                  → Arc<BcuModule>  (".bcu")  [baml_bcu]
   └──────────────┬───────────────┘
                  │  baml_db::program::compile_program_linked_mir: one (BcuMeta, BcuModule) per package,
                  │  in baml_compiler2_hir::package::program_order, wrapped as MirPackageInput
   ▼
 baml_mir_linker::link(&[MirPackageInput], root)     → LinkedMirProgram                [baml_mir_linker]
   ▼
 baml_mir_linker::optimize_with_options(&mut program, OptLevel, hotswap)   (in place)
   ▼
 baml_cranelift::compile(&LinkedMirProgram, &CompileRoots, Option<&PackMode>, &TargetTriple, &CompileOptions)
   │                                                 → NativeObject { object: Vec<u8>, needed_rust_crates, needed_rust_crate_targets, … }
   ▼
 baml_cli::native_link::link_native_artifact (baml-lld / cc / MSVC; executable or shared library)
   + libbex2_runtime.a  (resolve_runtime_lib)
   + libstd_<crate>.a   (resolve_std_libs over NativeObject::needed_rust_crates, stdlib only)
   + user `rust` crates (ExtraLinkInputs: an umbrella staticlib that native_build.rs builds with Cargo)
   ▼
 native executable; at run time bex2_runtime (cli_entry, static_materialize), bex2_scheduler and
 bex2_heap read the compiler's output through the bex2_abi contract
```

### 1.2 What crosses each arrow

| Arrow | Data structure | Owning crate | Notes |
|---|---|---|---|
| source → AST | `ast::Item`, `ExprBody` (arenas of `Expr`/`Stmt`/`Pattern`), `AstSourceMap`, `LoweringDiagnostic` | `baml_compiler2_ast` | Desugaring (LLM `@spec` companions, `$init_test_*`, templates, defaults) happens here. |
| AST → HIR | `ItemTree` (crate-private), `FileSemanticIndex`, firewall queries `function_data` etc., `PackageItems` | `baml_compiler2_hir` | Span-free per-item data plus separate source maps. |
| HIR → TIR | `InferenceResult`, `TirTypeError`, `ImplFacts`, effect tables; `baml_type::Ty` | `baml_compiler2_hir_ty`, `baml_type` | |
| TIR → `.bmeta` | `BcuMeta { claimed, compiler_version, dependencies: Vec<Locator>, rows: PackageInterface<WireName> }` | `baml_bcu::meta` | Built by `baml_compiler2_hir_ty::package_interface::export_interface_ref`. |
| TIR → `.bcu` | `BcuModule` (MIR bodies plus local/import symbol tables) | `baml_bcu::module`, `baml_bcu::mir` | Built by `baml_compiler2_mir::lower_package_local`. On the native path it is always O0. |
| packages → linker | `MirPackageInput<'a> { display_name, kind, edges, meta, module }` | `baml_mir_linker::types` | `baml_db` passes the in-memory `BcuModule`/`BcuMeta`; `baml_artifact` is the Borsh wire envelope for the same structures. |
| linker → optimizer → codegen | `LinkedMirProgram` (global-id MIR) | `baml_mir_linker::types` | The optimizer mutates it in place. |
| codegen inputs | `CompileRoots { funcs, types, globals }`, `PackMode`, `TargetTriple`, `CompileOptions { opt_level, profile, .. }` | `baml_cranelift` | `CompileRoots::root_package` collects user-callable functions, nominal types and globals of the root package. |
| codegen → system linker | `NativeObject { object, static_meta_bytes, target, functions, needs_io_runtime, needed_rust_crates, needed_rust_crate_targets, clif, disassembly }` | `baml_cranelift` | `baml_cranelift` never touches the filesystem or spawns a linker. |
| object ↔ runtime | `#[repr(C)]` structs, symbol names, `*_OFFSET` constants, Borsh `StaticProgramMetadata`, stack-map table | `bex2_abi` (with `bex2_heap_types`, `bex2_heap`) | The only compiler↔runtime contract. |

### 1.3 Drivers

- **CLI:** `baml_cli pack --native` (also `--shared` and `--codegen-only`) → `pack_command.rs::run_native` → `load_linked_mir` → `baml_db::CheckedWorld::compile_linked_mir` → `program.rs::compile_program_linked_mir` → `resolve_native_targets` → `native_build.rs::build_native_artifact`. `run --native` and `test --native` reach the same function through `pack_command.rs::compile_temp_native_exe` → `build_native_executable` (dev profile, temporary directory). `build_native_artifact` asks `baml_cranelift::reachable_user_rust_crates` first: with none it calls `baml_cranelift::compile` alone; otherwise it syncs the generated crates of the packages declaring user `rust` items and builds a Cargo umbrella staticlib in parallel with `compile` (opt level `project_session::CLI_OPT_LEVEL = OptLevel::Two`, `RuntimeProfile::Release`). It ends in `native_link::{resolve_runtime_lib, resolve_std_libs, link_native_artifact}` (`LinkSymbols::Strip`).
- **`program.rs::program_packages`:** the one walk over a world. It filters `world_roots` (a non-root package with no files but an interface is `CompileProgramError::ServedWithoutOutput`), orders packages with `program_order`, calls `export_interface_ref` and `lower_package_local(.., OptLevel::Zero)` per package, and maps edges to `PackageIdx` positions. `compile_program_linked_mir` keeps the artifacts in memory; `CheckedWorld::serialize` encodes them to `.bmeta`/`.bcu` bytes (`SerializedProgram`). Both end in `ProgramPackages::link`: `baml_mir_linker::link`, then `optimize_with_options(opt, hotswap)` (`baml_env::hotswap_enabled()` in the CLI).
- **Executable entry:** `bex2_runtime/src/cli_entry.rs` parses argv in the produced binary; the generated `main` forwards to `baml_rt_main`.
- **Tests:** `baml_tests/tests/cranelift_e2e.rs` and `bcu_e2e.rs` use the same driver through a real Borsh round-trip (`CheckedWorld::serialize`, drop the database, `SerializedProgram::decode_and_link`). `cranelift_e2e.rs` links executables with `baml_cli::native_link::link_native_artifact` (`LinkSymbols::Export`; the CLI uses `LinkSymbols::Strip`). `LinkSymbols` only affects the cc-driver paths.

### 1.4 Legacy VM boundary

Out of scope: `bex_vm`, `bex_engine`, `bex_heap`, `bex_vm_types`, `baml_compiler2_emit`, `baml_linker`, `baml_linker_types`, `baml_exec`, `baml_pack_host`, `baml_bcu::mir::legacy_vm_bridge`.

The two paths share the front end and `baml_compiler2_mir`, and diverge at these points:

- **Per-package O1/O2.** `baml_compiler2_mir::lower_package(db, root, opt ≥ 1)` (package-local O1/O2 passes and `inline_package`) is reached only from the legacy VM (`.compile(OptLevel::Two)` in `baml_db` and `bex_project`), the `baml mir` CLI (`mir_command.rs`) and unit tests. The native path calls `lower_package_local` at O0 only.
- **Linked emit.** `baml_compiler2_emit::linked_emit` also consumes `LinkedMirProgram` (to produce an old-VM `Program`) and is the only reader of `LinkedPackage::module_digest`. compiler2_mir's interprocedural escape analysis (`escape.rs` `analyze`, `EscapeOracle`, `compute_linked_summaries`) is used only by `baml_compiler2_emit` and tests.
- **Bytecode linking.** `baml_linker` + `baml_linker_types` link old-VM `CompilationUnit`s for `CheckedWorld::compile_with`; they are not on the native path.
- **VM-named fields read natively.** `MirFunctionKind::Builtin::native_key__vm_only` is read by `baml_cranelift` (unimplemented-builtin symbol); `LocalClassDecl::rust_type__vm_only` is read by `codegen.rs` and `rodata.rs` as a redundant disjunct of `rust.is_some()`.


---

## 2. Stages

### 2.1 Front end (summary)

**`baml_compiler2_ast`**
- Entry point `lower_tree::lower_file(&FileTree, ..) -> (Vec<Item>, Vec<LoweringDiagnostic>, Vec<EnvVarRef>)`, called only from `baml_compiler2_hir::file_ast`.
- `LoweringContext` (`lower_expr_body.rs`) owns the `ExprBody` arenas and a parallel `AstSourceMap`; synthesis of LLM spec bodies, test registrars, defaults and templates allocates through `alloc_*`.
- Lambdas share the enclosing arena, and template segments share `ExprId`s with the elaborated body, so a body is a DAG.
- `TypeExpr` has span-insensitive `Eq`/`Hash`. `traverse.rs` (`expr_children`, `stmt_children`) is the shared expression walker; `TypeExprKind::children`/`children_mut` is the shared type-expression walker.

**`baml_compiler2_hir`**
- `file_semantic_index` (scope tree in DFS pre-order, bindings, captures, path resolutions) → `ItemTree` → firewall queries `{function,class,enum,interface,type_alias,let,impl_block}_data` and their `_source_map`s (each pair declared by one macro) → body queries → `namespace_items` → `package_items`.
- `package.rs` owns package-graph logic (`edge_table`, `program_order`, `DependencyTable`).
- `signature.rs` is an older span-carrying view (`FunctionSignature`, `SignatureTypeExpr`) still read by hir_ty and MIR.

**`baml_compiler2_hir_ty`**
- `lower.rs` turns `TypeRef` into interned `Ty` along two lanes: `lower_definition` for source, `lower_exported_type` for mounted interface rows.
- Impl resolution exists twice: `impls.rs` (interned `ImplFacts`, used by inference and MIR) and `interfaces/impl_rules.rs` (plain `ImplData`, used by `baml_db/src/check.rs`, the IDE and MIR `impl_rules.rs`). Coherence has one walk (`coherence.rs::package_coherence_diagnostics`) over `impls::ImplHeader`, and overlap is decided by `baml_type::unify`; the source-vs-mounted check (`source_mounted_impl_conflict`) uses the same engine with `TupleElements::All`.
- `infer.rs` is an ena-table inference engine; it collects `PendingDiag` and converts them in `finish` to `TirTypeError`.
- `effects.rs` computes BEP-91 call effects with per-package SCC fixpoints (unrelated to the optimizer's `effects.rs`).
- `package_interface.rs` lowers source items to the wire `Exported*` rows of `BcuMeta` and validates imported rows.

### 2.2 `baml_compiler2_mir`: HIR/TIR → `.bcu`

**Responsibility.** Lower one package's checked HIR/TIR into one Salsa-free `baml_bcu::BcuModule`: MIR bodies, local type/global/function declarations, `implements` rules, import tables, well-known type identities.

**One MIR type.** `ir.rs` is `pub use baml_bcu::{…, mir::*}`; every MIR value in this crate is a `baml_bcu::mir` value with `TypeDefId` heads. Crate-local additions are `MirInternalError`, `DeclRuntimeTy = RuntimeTy<DeclName>` and the union canonicalizers `canonical_ty`/`canonical_decl_ty`. The `bcu/` module does symbol interning and id remapping, not IR conversion.

**Key types.**

| Type | File | State |
|---|---|---|
| `ModuleInterner<'db>` | `bcu/intern.rs` | Symbol tables during lowering/inlining. Local ids are pre-registered in `new()`; imports are appended in first-encounter order. Implements `BcuLookup`. |
| `InternerCheckpoint`, `ImportDelta`, `DeltaRemap` | `bcu/intern.rs` | Parallel-worker protocol: checkpoint table lengths, `drain_delta` worker imports, `merge_delta` in function-index order, rewrite worker ids. |
| `BcuResolver<'a,'db>` | `bcu/resolve.rs` | Reverse map of a finished `BcuModule` to HIR refs; also implements `BcuLookup`. |
| `BcuLookup<'db>` | `bcu/lookup.rs` | Common read API (`resolve_type_def`, `resolve_func`, display names) for optimizer, pretty printer and dispatch. |
| `RuntimeLowering<'a>` | `lower.rs` | Per-package alias environment: `convert(Ty) -> RuntimeTy<DeclName>`. |
| `LoweringContext<'a,'db>` | `lower.rs` | Per-body state (about 45 fields: bindings, loop/catch/defer stacks, lambda capture state, TIR tables, `MirBuilder`). |
| `MirBuilder` | `builder.rs` | Block/local allocation; enforces "one block = one maximal run under one unwind/handling/shield" through `OutOfLine` and `Shield` tokens. |
| `Resources`, `ClobberModel` | `baml_bcu::mir::memory` (re-exported by `memory.rs`) | Read/write effect sets per rvalue, statement and terminator. Shared with the link-time optimizer. |

**Phases** (`lower_package_local` → Salsa `lower_package_local_tracked` → `bcu/lower.rs::build_package_local_inner`):
1. `ModuleInterner::new` pre-assigns local ids in a fixed bucket order: files; types (classes, enums, interfaces, recursive aliases, each by file); globals by file; functions as declared functions → global initializers in `package_global_init_plan` order → `$init`.
2. Local type declarations (`build_local_{class,enum,interface,alias}_decl`), then local globals.
3. Each local function through `lower_one_local_func` (serial, or rayon-parallel above `PARALLEL_LOWER_THRESHOLD = 16` with per-worker interners and the delta protocol). A function body goes through `lower::lower_function_direct`, which builds MIR and runs `optimize::optimize_function`; signatures through `signature.rs::build_runtime_signature`.
4. `impl_rules::build_impl_rule` per `implements` block; dependency locators; `interface_digest`; well-known stdlib types (`LangPackage::Baml` only).
5. Assemble the `BcuModule`; in debug builds `module.validate(false)`.

**Per-function pipeline at O0** (`optimize.rs::optimize_function`): `optimize_body` fixpoint (`eliminate_dead_blocks`, `merge_passthrough_blocks`, `effects::remove_trivial_drops`, `values::eliminate_dead_stores`, `propagate_copies`, `eliminate_dead_locals`, then `reorder_blocks_rpo`) → loop of `resolve_dispatches` / `call_known_functions` re-running `optimize_body` → `settle_type_changes` → `verify_compiled` (the `contract.rs` verifier, run on every compile). The O1/O2 arms of `optimize_body` and `inline_package` are not on the native path.

**Text formats.** The MIR text syntax has one printer, `baml_bcu::mir::text::MirPrinter`, generic over a `MirNames` implementation and a `MirTextStyle`. `pretty.rs` supplies Salsa names (CLI `baml mir`, MIR snapshots). `parse.rs` parses the same syntax and reads the mnemonic tables in `mir/text.rs` in the other direction; in production only `parse_mir_body_text` runs, for stdlib `//baml:trust_me_bro` bodies.

**Invariants established.** Local-first id layout (locals `0..local_len`, imports after); import numbering is the traversal order of every `intern_*` call; parallel output equals serial output byte for byte (`parallel_*_match_serial_byte_for_byte`); every `RuntimeTy` stored in locals and captures is in `canonical_ty` spelling, with union members sorted by resolved `DeclName`.

### 2.3 `baml_bcu`: artifact format and the MIR

**Responsibility.** Define the per-package artifacts and the MIR type hierarchy shared by `baml_compiler2_mir`, `baml_mir_linker` and `baml_cranelift`.

| Module | Contents |
|---|---|
| `ids.rs` | `Id<K>(u32)` (`TypeDefId`, `GlobalId`, `FuncId`), `WireRef<K>`, `BcuFileId`, `BcuSpan`, `SymbolTable<K, Local, Import>` (locals first, then imports; ids are positions). |
| `mir/mod.rs` | `MirFunction`, `MirFunctionKind::{Bytecode(MirFunctionBody), Builtin{..}}`, `MirFunctionBody { locals, captures, blocks, entry, .. }`, `BasicBlock { statements, terminator: Option<Terminator>, .. }`, `StatementKind`, `Rvalue`, `Terminator`, `Place`, `Operand`, `Constant`, `RuntimeSignature`, `ImplRule`/`ImplKey`, `Terminator::successors`, `Place::base_local`. |
| `mir/heap_op.rs` | `heap_op_table!` (an exported X-macro; each row is `Variant = mir_name<T>(params) [escape EFFECT] => [lowering]`, and row order within a tier is the Borsh discriminant) → tier enums `PureHeapOp`, `AllocHeapOp`, `InPlaceMutHeapOp`, `InPlaceMutAllocHeapOp` (legal only in `Rvalue::Heap`) and `FallibleHeapOp`, `SuspendHeapOp` (legal only in `Terminator::HeapCall`, which has `target`/`unwind` edges); wrappers `InlineHeapOp`/`CallHeapOp` with `name`, `from_name`, `params`, `value_arity`, `may_gc`, `may_suspend`, `may_throw`, `escape_effect`. The `[lowering]` column is read only by `baml_cranelift::heap_ops`. |
| `module.rs` | `BcuModule` (`meta_digest`, `dependencies: Vec<Locator>`, `files`, `file_line_starts`, `type_defs`/`globals`/`funcs: SymbolTable<..>`, `impl_rules`, `global_init_order`, `init_func`, `test_init`, `well_known_types`), `WellKnownType` (24 variants), `FuncKey`, encode/decode, `payload_digest`, `semantic_digest`, and the module `Validator`. |
| `meta.rs` | `BcuMeta`, `PackageInterface<N>` (head mapping through one private `MapHeads` trait), `FunctionThrowSets`. |
| `mir/text.rs` | The MIR text syntax: `MirPrinter`, `MirNames`, `MirTextStyle`, and the mnemonic tables (type tags, operators, conversions, intrinsics, trace hooks) used by printer and parser. |
| `module_text.rs`, `text.rs` | `.bcu` and `.bmeta` text printers; `module_text.rs` prints declarations itself and MIR bodies through `mir/text.rs` with names from the module's tables. |
| `mangle.rs` | Rust glue symbol mangling. |

The envelope crate `baml_artifact` adds magic, `FORMAT_VERSION = 49`, build fingerprint, `ArtifactKind` and a SHA-256 payload hash.

**State encoded by the types.** In a `BcuModule` a `FuncId`/`TypeDefId`/`GlobalId` means "local-or-import index"; `DepSlot(0)` is the package itself. Heap-op placement (inline vs call with CFG edges) is enforced by the tier enums. Borsh field order and heap-op variant order within a tier are the wire format.

**Validation.** `BcuModule::validate` checks the module tables (file/line tables, import slots, local-vs-import id rules) itself and hands declarations and bodies to `validate.rs::Validator<S: IdSpace>`, a `MirVisitor` that checks every id/local/block/capture/lambda/inline-scope reference and heap-op arity and stops at the first typed `BcuValidationError`. `IdSpace` (bounds of the type/global/func/file tables and `func_key`) is implemented by `BcuModule` and by `LinkedMirProgram`, so a module and a linked program are validated by the same code. It runs in `baml_mir_linker::bind::validate_and_bind` on every link and, under `debug_assertions`, after `lower_package_local`.

### 2.4 `baml_mir_linker::link`: package-local MIR → global MIR

**Responsibility.** Bind each module's dependency locators, assign global ids, and rewrite every package's MIR into one `LinkedMirProgram` where every id indexes a global table directly. No GC or ABI concerns exist at this layer.

**Key types** (`types.rs`). `PackageIdx(u32)`; `PackageKind { Language(LangPackage), Ordinary }`; `LinkedPackage` (display name, kind, edges, `meta_digest`, `module_digest`, cloned `meta`, `file_range`/`type_def_range`/`global_range`/`func_range`, `global_init_order`, `init_func`, `test_init`); `LinkedMirProgram { packages, init_order, root_package, files, type_defs, globals, funcs, impl_rules: Vec<(PackageIdx, T)>, well_known_types }`; `MirLinkError`. The linked program reuses the module-space types (`LocalFunc`, `FuncId`, …) with global meaning.

**Phases** (`lib.rs::link`):
1. `bind::validate_and_bind` (sequential): root bounds, package count fits `u32`, unique language kinds and edge names, edge targets in bounds, `BcuModule::validate(false)`, `module.meta_digest == meta.payload_digest()`. Binds each module's `Vec<Locator>` to `Vec<PackageIdx>` (`Prelude`/`Direct`/`Transitive`, slot 0 = self).
2. `order::compute_init_order`: packages with `init_func`, ordered by `baml_base::package_order::init_order`.
3. `relocate::link_and_relocate`: `compute_prefix_sums` (package-major contiguous global ranges); `build_type_and_global_exports` (`(PackageIdx, namespace, name) → id`, duplicates are errors); per-package `resolve_type_map`/`resolve_global_map` in parallel; `build_func_exports` keyed by `CanonicalFuncKey` (`ImplMethod` keys carry a canonicalized `ImplKey`: heads relocated, union members sorted by `cmp_template`, associated bindings by name, bounds by `cmp_bound`).
4. `relocate_package` (parallel): build `func_map`, then `Relocator`, a `MirVisitorMut` whose id hooks map through the package's tables, clones and walks every `LocalTypeDef`, `LocalGlobal`, `LocalFunc` (bodies, lambdas, signatures, inline scopes) and `ImplRule` (canonicalized after its ids are mapped), and maps `global_init_order`, init/test functions and well-known types into global ids. Results concatenate in `PackageIdx` order.
5. Under `debug_assertions`, `LinkedMirProgram::validate` (`validate.rs`): the linker's own table checks (contiguous ranges, ownership tags, init order is a permutation of init-bearing packages), then `baml_bcu::validate_local_tables` for declarations and bodies: all references in bounds, heap-op arities, `Constant::Function` never names a `GlobalInit` and `Constant::GlobalInitializer` always does.

**Invariants.** Parallel results are collected into `Vec` in `PackageIdx` order before `?` is applied, so the reported error is deterministic. Hash maps are used for lookup only. Export and import sides compute `CanonicalFuncKey` with the same `canonicalize_func_key`. `RuntimeTy` unions are not re-canonicalized during relocation; only templates in impl keys and rules are re-sorted.

### 2.5 Link-time optimizer (`baml_mir_linker::optimize`)

**Responsibility.** Whole-program MIR optimization on `LinkedMirProgram`, in place. This is the only O1/O2 optimizer on the native path.

**Pipeline** (`optimize/mod.rs::optimize_impl`):
- `OptLevel::Zero`: returns immediately.
- Precompute call layouts, `EscapeProgramMeta::extract` and `WellKnownTypes::extract` (O2), build `devirtualize::ImplIndex`, run `devirtualize_funcs`.
- **O1:** `par_iter` `optimize_function` (`optimize_body` with no `O2Env`) on every non-`PackageInit` function: a fixpoint until `body_size` is stable (strip_nops, dead blocks, merge_passthrough, merge_linear, remove_trivial_drops, dead stores, propagate_copies, release_body_cells, eliminate_dead_locals), then materialize, dead blocks, RPO.
- **O2:** `inline::inline_funcs` (with `hotswap`, `Ordinary` callees are never inlined), devirtualize again on functions that changed, then `par_iter` `optimize_function` with an `O2Env`: the same `optimize_body` loop plus `fold_constants`, `scalar_replace` and `settle_type_changes`, then `redundancy::optimize` (CSE, negated branches, return threading, loop hoisting/rotation), settle, materialize, dead blocks, RPO.
- Under `debug_assertions`, `program.validate()`.

**Files.** `cleanup.rs`, `effects.rs` (range/condition dataflow), `values.rs`, `redundancy.rs`, `loops.rs`, `scalar_replace.rs` (`LinkedTypeEnv: baml_type::normalize::TypeContext`), `inline.rs`, `devirtualize.rs` (`ImplIndex`, concrete-class tracing), `escape_local.rs` (local escape graph; builtin effects come from `baml_bcu::mir::heap_op::builtin_escape_effect` plus the linker's own extra rows). The memory model and the CFG utilities are `baml_bcu::mir::{memory, cfg}`; the walkers in `optimize/mod.rs`, `cleanup.rs` and `scalar_replace.rs` are `MirVisitor` clients. O1 and O2 run one per-function pipeline (`optimize_body`), with `Option<&O2Env>` switching on the O2 passes.

**Relation to compiler2_mir's optimizer.** `effects`, `values`, `redundancy` and `loops` are ports of compiler2_mir files (about 79% of same-named function lines are identical after normalization); both optimizers share one memory model, CFG module and builtin escape-effect table in `baml_bcu::mir`; `inline`, `scalar_replace` and `escape_local` are diverged forks; `devirtualize` is a different algorithm. Where the copies differ, the linker version is the stricter or more deterministic one: RPO and dead-block reachability follow handler edges; iteration uses ordered collections; `propagate_copies` resolves chains in local order with a step bound; `rvalue_can_trap` treats any indexed place in any rvalue as trapping (`IndexTraps::AnyOperand`; compiler2_mir uses `IndexTraps::ValueOperand`).

### 2.6 `baml_cranelift`: linked MIR → object file

**Responsibility.** A pure, Salsa-free AOT backend: `compile` turns a `LinkedMirProgram` plus roots into one relocatable object.

#### 2.6.1 Phase order inside `compile` (`codegen.rs::compile_program_with_isa_overrides`)

| # | Phase | Code | Output |
|---|---|---|---|
| 0 | ISA | `build_isa` | `OwnedTargetIsa`: `is_pic`, `preserve_frame_pointers`, inline probestack, `enable_pinned_reg` (x21 / r15 hold `*mut Mutator`); AArch64 `sign_return_address=false`, `has_lse2` only on Darwin; x86_64 `has_cmpxchg16b=true`, `has_avx=false`. Rejects non-64-bit-little-endian targets. |
| 1 | Module | `ObjectModule::new` | `"baml_program"` |
| 2 | Reachability | `reach::analyze` | `ReachableSet` |
| 3 | Symbols | `CompiledSymbols::declare` | every Cranelift `FuncId`/`DataId`, `StaticMetadataPlan`, read-only `SymbolDecls` snapshot |
| 4 | Jobs | `codegen.rs` | `Vec<ScheduledJob { cl_func_id, weight, job: CompileJob }>` in order: `MirFunc` per `reach.funcs`, `Trampoline(_, TrampolineKind::Function)`, `AnchorStub`, `Trampoline(_, TrampolineKind::ClassHook)`/`CleanupHook` per type, `ProgramInit`, `CMain`; variants carry only what the builder needs beyond `cl_func_id` |
| 5 | Scheduling | sort by weight desc, then `cl_func_id` | load balancing only |
| 6 | Parallel lowering | `rayon::par_iter().map_init((Context, FunctionBuilderContext))` | `Vec<CompiledUnit>`: `lower::lower_mir_function` or a `trampoline::build_*`; `gc_verify` on `MirFunc` (debug/test); `ctx.compile`; `verify_tail_call_frame_invariant`; bytes, relocs, stack maps |
| 7 | Emission | sort units by `cl_func_id`, `define_function_bytes` | functions in id order |
| 8 | Static data | `rodata::emit_stack_maps`, `rodata::emit_all_rodata` | strings, raw blobs, static-meta blob, fn-ptr table, `.bss` tables, `StaticRuntimeTables`, `ExportTable` + type patches, `PackDispatch`, global count, unwind table (always empty), stack maps |
| 9 | Serialize | `module.finish().emit()` | `.o` bytes in `NativeObject` |

Workers in phase 6 only read `program`, `reach` and `symbols` and import symbols through `SymbolDecls`; `ObjectModule` is mutated only in phases 7–9.

#### 2.6.2 Reachability (`reach.rs`)

`analyze` seeds `TypeKey::Unknown`, the 19 `WellKnownClass::CORE_PANIC_AND_ERROR` classes, the roots (with trampoline and raw-value flags) and every `$init` in `init_order`, then runs `run_worklist` (three `Worklist<T>` queues: functions, types, globals) to a fixed point. The pass is monotone: everything accumulates into ordered sets, so visit order is not observable in the output. All MIR traversal goes through `baml_bcu::mir::MirVisitor` impls: `Refs` (compiled bodies and impl rules; it handles `Switch` itself so that debug-only `arm_names` never make a class reachable), `SlotRefs` (type-argument slot counts) and `LocalThrows` (breaks on the first throwing construct). `visit_type_def` handles fields, hooks, impl rules, interfaces and aliases; every seen type becomes a `TypeKey` and `register_type_key` enqueues its nominal heads. One-time side seeds cover panic classes (when any native builtin is reachable), reflect types, package exports and `rust "<crate>"` type closures. If exports were seeded, `test_init` is added and the worklist runs again. `finish` assigns `CompiledFuncId`s in `CompiledFuncKey` order (`TopLevel(FuncId)` | `Lambda { root, path }`), builds `CompiledFuncSpec` (names, three type-slot counts, `param_abis`/`ret_abi`), demotes omitted direct-call params, runs the interprocedural `compute_can_throw`, and turns `LangDecls<Declared>` into `LangDecls<Reachable>`.

`ReachableSet` holds `funcs: Vec<CompiledFuncSpec>` (sorted by key; lookups are a binary search), `builtins: BTreeMap<FuncId, BuiltinCallee>` (`NativeIntrinsic` | `Rust(spec)` | `UnmappedRust` | `Unimplemented(sym)`; classified once by `classify_builtin` when the builtin is first reached), `trampoline_funcs`, `raw_func_values`, `types`, `class_hooks: Hooks<CompiledFuncId>` per type (an array indexed by `HookKind`), `interface_rules`, `init_funcs`, the three `Interned<T>` tables `strings`/`raw_bytes`/`static_types` (sorted `Vec` plus position map), `lang: LangDecls<Reachable>` (well-known, named and hasher declarations), `needed_rust_crates` (stdlib crates only), `needed_rust_crate_targets` (every reachable `rust "<crate>"` target, stdlib or user) and `needs_native_async`.

`TypeKey` is the canonical identity of a static `TypeObject`: a mirror of `TyTemplate<TypeDefId>` with an `Optional` variant, owned names and float literals as bits. `template_to_type_key` is the only converter; `RuntimeTy` and interface-requirement types first become a `TyTemplate` through `runtime_to_template`.

Rules reach enforces:
- Interface default methods are enqueued only when called.
- Impl rules activate when the interface is seen and the implementor is non-nominal or already seen.
- Auto-derived `FromJson` impls never become hooks (NB-46).
- `can_throw` is `false` only for call-free, loop-free leaves (no prologue check) whose statements and direct callees cannot throw; it answers a different question from the optimizer's `rvalue_can_trap`.
- Class-hook targets keep all params `Boxed`. Params that are defaulted, `maybe_omitted`, tested with `IsOmitted` or omitted at any direct call site are `Boxed`. `ret_abi` is unboxed only when both the signature template and `locals[0].ty` are the same scalar. Parameter `i` is `locals[1 + i]`.

**Reach predicts lowering.** `lower.rs`, `rodata.rs` and `trampoline.rs` recompute keys (`TypeKey`s, `encode_call_layout` bytes, bigint LE bytes, `SuspendHeapOp::CallHostValue.name()`) and look them up in reach's `Interned` tables; a key reach did not register is a panic in `Interned::index`, or a silent `Unknown` in the `rodata.rs` lookups that use `Interned::get`. Builtin callees are not recomputed: lowering matches on `ReachableSet::builtins`.

#### 2.6.3 Symbols (`symbols.rs`)

`CompiledSymbols::declare` declares, in this fixed order: `RuntimeFuncs::declare` (generated from the `runtime_funcs!` table, in row order: the 7 naked scheduler stubs, `unimplemented_native_stdlib`, `async_await` if `needs_native_async`, then the remaining helpers; each anchored import is followed by its `__baml_anchor_<name>` stub); one `CallConv::Tail`, `Linkage::Local` function per `reach.funcs`; C-ABI trampolines; class-hook adapters; BEP-092 `rust function` imports and anchors; `rodata::prepare_static_metadata` and its data symbols (`__baml_static_meta`, `__baml_static_fn_ptrs`, `__baml_static_tables`, up to 7 `.bss` tables, one per `rodata::RuntimeTable` in `RuntimeTable::ALL` order, each declared only when non-empty; descriptor symbols); small strings; raw byte blobs; `baml_program_init`, `baml_rt_main`/`main` when packing; export, pack, stack-map, unwind and global-count data; then the `SymbolDecls` snapshot.

`runtime_funcs!` has one row per `baml_rt_*` helper: `field: Kind "symbol" [params] -> [returns];`. It generates the `RuntimeFuncs` struct, `declare` and `specs()`. `RuntimeCallSpec { rt_func_id, link: RtLink, sig }` describes one import; `call_target()` returns the anchor stub for `RtLink::Anchored { stub }` and the import otherwise. The three `RtKind`s are **`Anchored`** (may GC or call back; called through an anchor stub; mutator is `params[0]`), **`Leaf`** (never GC or yield; `non_safepoint_func_ids` is exactly the `Leaf` specs) and **`Naked`** (scheduler stubs, never anchored, because the `SwitchFrame` must sit directly under the BAML frame). BEP-092 imports go through the same `declare_rt_fn`: stdlib bare-scalar functions are `Leaf`; non-stdlib bare-scalar functions (`BareScalar { catch_unwind: true }`) take the mutator first, are `Anchored` and get an exception check after the call; marshaled and async ones are `Anchored`. `internal_baml_sig` and `c_abi_param` (`uext` on `I8`, NB-79) build signatures.

#### 2.6.4 Lowering (`lower.rs`)

`lower_mir_function` builds the `ir::Function` from `internal_baml_sig`, computes `analyze_safepoint_points(body) -> SafepointPlan { needs_prologue_check, backedge_poll_edges }`, runs `FuncLowerer::lower_body`, then `resolve_and_register_stack_map_values` (every `I128` block param, result and argument, alias-resolved, is declared as needing a stack map), then `builder.finalize`. It returns `LoweredFunction { func, known_scalar_values }`.

**Value representation.**
- A BAML `Value` is 16 bytes (`bex2_heap_types::Value`: 8-byte `ValueHeader` with `TruncatedTypeTag` and flags, 8-byte payload). In CLIF it is an `I128` (`gc_guard::GcVal`, whose inner `ir::Value` is private to `mod gc_guard`).
- `LocalVar::{Boxed, Int, Float, Bool}(Variable)`: a local is a stack-mapped `I128` variable or an unboxed `I64`/`F64`/`I64` variable. It is unboxed only if not captured, not `maybe_omitted`, not `must_box` (landing error/context locals, `FreshCell` targets, `IsOmitted` bases), of scalar type and, for parameters, with a matching `CallValAbi`.
- `LoweredVal::{Boxed(GcVal), Int, Float, Bool}`: an expression result before coercion; `Bool` may be `I8` or `I64`.
- `CallValAbi::{Boxed, Int, Float, Bool}` (reach): the per-parameter call-boundary representation. Boxed takes two words; scalars take one.
- Every rvalue lowers through one exhaustive `lower_rvalue -> LoweredVal`; scalar results stay unboxed until `write_place_val` stores them.
- Three bool coercions are distinct: `eval_operand_bool_i8` (truthiness, via `truthy_i8`; `lower_is_truthy_i8` is the general boxed path), `read_local_bool_i8` (`ireduce`, for `Return` with a Bool ABI), and `unpack_known_scalar` + `ireduce` (pre-boxed direct args).

**GC safepoints and stack maps.**
- Every surviving `I128` is stack-mapped; Cranelift's frontend safepoint pass spills/reloads them around calls.
- Raw header/payload words must not be live across a safepoint. `gc_guard::RtArg::{Mutator, Val, Payload, ValSlice, ValSliceWithLen, Raw}` is the only way a GC value reaches a call: `expand_rt_args` does every `isplit` and slice spill immediately before the call instruction.
- `gc_guard::NoSafepoint` scopes inline non-allocating IR (unpack/pack, atomic 128-bit loads/stores, card marks, type-id and layout tests, array snapshots, `emit_if` diamonds). Closures that need a raw pointer use `with_cell_ptr` (cells and captures) or `with_field_addr` (instance and tuple fields). Exclusion of calls inside it is by convention: `NoSafepoint::ins()` exposes the full instruction builder.
- `unpack_known_scalar` is the only route for a payload that becomes a live scalar; it records the value in `known_scalar_values` for `gc_verify`.
- Write barriers: `store_value_atomic` (relaxed atomic store + `emit_card_mark`, which stores `0` for dirty), `store_value_atomic_global` (no card mark; globals are roots), `store_fresh_nursery_slot` (non-atomic, unbarriered, gated on the `FreshNurseryPtr` witness from the inline TLAB path).
- Polls: prologue compares `fp < worker.stack_limit` (cold `safepoint_or_overflow`, exception check, optional `yield_task`) after all locals are initialized; backedges test `stack_limit < 0` (cold `safepoint_poll`, optional `yield_task`, no exception check), emitted by `emit_safepoint(SafepointSite::Backedge)` in a trampoline block that `brif_edges` creates and fills (the prologue poll is `emit_safepoint(SafepointSite::Prologue)`). Continuation edges of `Call`, `CallValue`, `VirtualCall`, `Spawn` and `Await` do not poll even when `analyze_safepoint_points` lists them.
- Stack-map encoding: per call site, slots sorted and deduped; `I128` slots are `sp_off | STACK_MAP_VALUE` (bit 0), `I64` slots (`closure_ptr`) are raw. Table: `[func_count, (func_addr, site_count, (ret_off, n, slots…)*)*]`.

**Exception protocol.** Runtime helpers report exceptions through `worker.has_exception`, `thrown_value`, `thrown_context`. `emit_exception_check(unwind)` loads the flag and branches to a cold block running `emit_unwind_transfer`. With a handler (`ValidUnwindTarget`, constructed only by `validate_unwind`): load value and context, write the landing `error_local`/`context_local`, store NULL into both worker slots, clear `has_exception`, jump. Without one: `emit_frame_exit` (leave the shield, restore the handling context), then return zero words for `spec.ret_abi`. Per block, `lower_body` syncs shield state (`shield_enter`/`shield_exit`) and `worker.handling_ctx`. `emit_trap_if` is the cold guard that calls `baml_rt_trap` then transfers. `Unreachable` traps `user(2)`, a missing terminator `user(1)`.

**Call ABIs and families.** There are two ABIs: the internal `CallConv::Tail` signature `[closure_ptr?][type-arg hdr,pay]*type_arity[param per CallValAbi]` with the mutator in the pinned register, and the uniform C-ABI `TrampolineFn(mutator, argv, argc, out, ta_ptr, nta)`. `lower_terminator` strips the trailing trace-hook argument (`has_trace`) and the leading `ntypeargs` type arguments from `args`, then dispatches to one of seven paths:

| Path | Function | ABI | Type args | Result | Exception check |
|---|---|---|---|---|---|
| Direct, operands | `lower_direct_call` with `DirectArgs::Operands` | internal | `padded_type_args`, padded with `Unknown` | unboxed `LoweredVal` | if callee `can_throw` |
| Direct, pre-boxed | `lower_direct_call` with `DirectArgs::Boxed` (builtins go to `lower_builtin_call`: reflect, BEP-092, unimplemented) | internal | same | re-boxed `GcVal` | if callee `can_throw` |
| Tail | either of the above via `return_call` | internal | same | block terminated | none |
| Reflect `call_any` | `lower_reflect_call_any` → `prepare_and_call_trampoline` | `call_any_prepare` + trampoline | runtime-prepared | out slot | after prepare and after call |
| Named/optional layout | `lower_indirect_call_with_layout` | `call_value_prepare` + trampoline | runtime-prepared | out slot | after prepare and after call |
| Virtual | `lower_virtual_call_resolve_and_invoke` (+ inline class-pointer fast path) | `virtual_resolve` + trampoline | frame args from runtime, method args appended after resolve | out slot | after resolve and after call |
| Indirect | `lower_indirect_call` (closure / bound method / raw function switch) | trampoline | call-site or object-bound (`select`) | out slot, merged | once at the merge |

Tail calls require no unwind handler, no shield or handling-context state, the same `ret_abi`, a destination that is `_0` (or a temp copied to `_0` with only Nop/Drop around it), and self-recursion or `fits_in_tail_call_regs`. Runtime helpers are called through `call_rt(|r| &r.helper, args)` (or `call_rt_checked`), whose Rust result type follows the helper's `runtime_funcs!` return shape (`Rt<ret::*>`); `call_rt_spec` emits the call, with `Resumable` helpers running the `HookStepOut` loop (`resumable_loop`) and every `TrampolineFn` call going through `call_trampoline`.

**Heap ops.** `Rvalue::Heap` and `Terminator::HeapCall` both lower through one interpreter, `lower_heap_op`, driven by `heap_ops::Lowering` (built from the `[lowering]` column of `baml_bcu::heap_op_table!`): `Rt { rt, args: &[Opnd], hint }`, `ArrayAtFast` or `Unimplemented(name)`. `check_heap_args` first rejects an op with fewer value arguments than its `V(i)`/`I(i)` operands read (`UnsupportedMir` `HeapOp(<name>)`; heap-op arity is otherwise checked only by debug-build program validation). Operand IR is created in four phases, each in operand order: value arguments and scalar unpacks (`M`, `V(i)`, `I(i)`, and the JSON ops' defaulting `IOr0(i)`, `VOr0(i)`, `TypeArg`), then static-metadata loads (`Class`, `Enum`, `OrderingEnum`, `Iface`, `DefaultHasher`, `BinaryOps`, `DestListElemTy`), then deduplicated constants (`K(n)`, `Shielded`), then `LateTypeArg`. The call follows; its result shape is the helper's `runtime_funcs!` return shape (`RtRet::{Void, Int, Bool, WordBool, Out, Pair, Resumable}`; `Pair` for naked stubs; `Resumable` is a `*_start` helper plus the `HookStepOut` driver loop running BAML hooks via `TrampolineFn`). Exception checks follow `ExcCheck`: none for inline ops except `deep_copy` (`InlineHeapOp::may_throw`, after boxing); after boxing for fallible ops (resumable ones get a second check right after the driver loop); before boxing for suspend ops. Reach reads the same rows (`visit_heap_op`) to enqueue the types, interface methods and blobs an op's operands name. BEP-092 `rust function` calls (`lower_bep092_rust_call`) use `Bep092CallAbi::{BareScalar, MarshaledSync, Async}`.

**Trampolines and entry stubs** (`trampoline.rs`). Every builder goes through `define_stub` (function, imports, entry block, finalize). Every C→BAML stub brackets its call with `EntryFrame::enter` (saves the pinned register, links an `AnchorSegment` onto `worker.anchor_head`, filling `prev_head` only when `prev.fp == 0`, and pins the mutator) and `EntryFrame::exit` (reloads the pinned register as `worker_after` since tasks migrate, unlinks the segment, restores the pinned register if the caller was external), then stores the result into `*out` (NULL on exception for unboxed returns). Builders: `build_trampoline` (`TrampolineKind::Function` for functions and closures, `TrampolineKind::ClassHook` for the `FromJson`/`ToJson`/`Eq`/`Hash`/`ToString` adapters), `build_cleanup_hook_adapter` (`CleanupFn(mutator, obj)` with synthesized header incl. IS_PANIC), `build_program_init` (calls `baml_rt_init_static_metadata` before pushing the anchor, then each `$init`), `build_c_main`. `build_anchor_stub` is the reverse protocol for anchored helpers: trap if no segment, save and overwrite the segment's `(sp, pc, fp)` with the caller frame derived from `fp`, `rust_depth += 1`, call, restore.

#### 2.6.5 Static metadata (`rodata.rs`)

`prepare_static_metadata` (called inside `declare`) builds the Borsh `StaticProgramMetadata` and assigns every slot: class/enum/interface/alias slot = first-appearance order in `reach.types` per kind; variant slots flattened in enum order; function table = hook adapters and `DefaultHasher` methods (class pass), raw function values, interface defaults and impl methods (interned), lambdas; `fn_ptrs` interned by `CraneliftFuncId`. `StaticTypeDesc` entries come from `TypeKey`s via `reach.type_index`; `StaticFieldDesc.ty_idx` uses `field.template` (NB-46). After codegen, `emit_all_rodata` writes data with `StructWriter` (a zeroed buffer plus relocations, addressed with `offset_of!`/`size_of` of the bex2_abi structs at the write site through the `at!` macro). `RawBytesPool` and the export/pack/patch symbols are declared lazily during emission, in order `emit_export_table`, `emit_static_runtime_tables`, `emit_pack_dispatch`. Descriptor symbols `__baml_class_*`/`__baml_enum_*` are exported when unique or named by Rust glue, become `__dup{i}` locals otherwise, and are an error when two glue packages name the same symbol. The unwind table is always written empty and `Runtime::unwind_table` is never read.

#### 2.6.6 `gc_verify.rs`

Runs under `cfg(any(debug_assertions, test))` on `MirFunc` jobs only. It maps `ExplicitSlot` `stack_addr` aliases, seeds taint from every `isplit(I128).1` not in `known_scalar_values`, propagates through `iadd`/`isub`/`select`/block args, classifies slots as store-populated or call-populated (by usage and `size >= 16`), runs forward "may be written" and backward liveness fixed points over a hand-built CFG, and reports the first `GcSafepointViolation` where a tainted value or an unrooted GC slot is live after a safepoint. Calls to `non_safepoint_func_ids()` are not safepoints. A tainted value passed to a safepoint call and not used afterwards is allowed; an offset-0 store kills a slot's liveness. Trampolines, hook adapters, anchor stubs and `program_init` are not verified.

### 2.7 `bex2_abi`: compiler ↔ runtime contract

| Module | Contents |
|---|---|
| `abi.rs` | Symbol names; `TrampolineFn`, `ProgramInitFn`, `CleanupFn`; `HookStepOut` (`align(16)`, 112 bytes) with `HOOK_STEP_*`; `PreparedCallArgs`; `CLASS_HOOK_*` names; `TAG_OBJ_*` truncated tags; export/pack/unwind tables (written through `offset_of!` by rodata, no offset constants); `BigintOp`. |
| `layout.rs` | The heap-object offsets compiled code reads (from `bex2_heap_types`, via `offset_of!`), each with a literal pin assert. |
| `static_meta.rs` | Borsh `StaticProgramMetadata` and descriptors (`StaticClassDesc`, `StaticTypeDesc`, …), `StaticLangPackage`/`StaticPackageKind`, `WellKnownClass` (23; discriminants index `StaticWellKnown.classes`; first 15 are panics, first 19 are `CORE_PANIC_AND_ERROR`), `ExportTypePatch`, `StaticRuntimeTables`. |
| `worker.rs` | `Runtime`, `WorkerRuntimeHeader` (`#[repr(C, align(16))]`, 224 bytes at `+48` of `Mutator`), `OSWorker`, `OS_WORKER_*_OFFSET` (also read by `bex2_scheduler/src/switch.rs` naked assembly), typed allocators. |
| `exceptions.rs` | `RtPanic`/`RtError`/`RtTrap`, `raise_exception`, `rethrow_exception`, `preserve_error_context`. |

`STACK_MAP_VALUE` is defined in `bex2_heap::stack_maps` and re-exported; `StackMaps::decode` (bex2_heap) and `bex2_scheduler/src/task.rs` decode the table codegen writes. The `extern "C" fn baml_rt_*` definitions live in `bex2_runtime` (`alloc_abi`, `ops`, `resumable`, `native_abi`, `reflect/*`) and `bex2_scheduler/src/switch.rs`.

---

## 3. Cross-cutting invariants

### 3.1 Determinism (byte-for-byte objects)

The object bytes are a function of the input program because:
1. **Front-end ids.** `ExprId`/`StmtId` allocation order in every `alloc_*` path, HIR scope DFS numbering, and per-item type-ref allocation order are fixed by source order (`baml_compiler2_ast`, `baml_compiler2_hir`).
2. **Interning order.** `.bcu` import numbering is the visit order of `ModuleInterner::intern_*` during lowering, `bcu/remap.rs::Remapper`, `build_local_*_decl`, `impl_rules` and `signature` (field order within a variant, locals before blocks, statements before terminators, kind before span).
3. **Parallel merges.** compiler2_mir merges worker deltas in function-index order (deps → files → types → globals → funcs); the linker collects rayon results in `PackageIdx` order; global ids are package-major prefix sums.
4. **Canonical orders.** `canonical_ty` sorts union members by resolved `DeclName`; relocate canonicalizes `ImplKey`s with the hand-written `cmp_template`/`cmp_bound` (not the derived `Ord` of `TyTemplate`); reach's `TypeKey` order is its derived `Ord`.
5. **Reach output is sorted.** `CompiledFuncId` = position in `BTreeSet<CompiledFuncKey>`; static type index = position in `BTreeSet<TypeKey>`; strings, raw bytes, interface rules and `needed_rust_crates` are sorted. Hash maps are lookup-only.
6. **Declaration order is symbol order.** Cranelift ids are sequential in `CompiledSymbols::declare` order; lazily declared rodata symbols follow emission order.
7. **Emission is sorted** by `cl_func_id` before `define_function_bytes`.
8. **Per-function CLIF is deterministic.** Block creation, `switch_to_block`, stack-slot creation and instruction order follow MIR order; `ControlPlane::default()` disables chaos mode; stack-map slots are sorted and deduped.
9. **Host-independent ISA flags** (NB-73): `has_avx=false`, `has_lse2` only on Darwin.

Error messages are not deterministic when several parallel codegen jobs fail (`collect::<Result<_>>` short-circuits).

### 3.2 Id spaces and ordering rules

| Id | Space | Assigned by | Order |
|---|---|---|---|
| `ExprId`, `StmtId`, `PatId` | one `ExprBody` arena per body (lambdas share it) | `LoweringContext::alloc_*` | children before parents, synthesis order fixed |
| `FileScopeId` | one file | `SemanticIndexBuilder::build` | DFS pre-order; `descendants` is a contiguous range |
| `LocalItemId` | one file and item kind | 16-bit name hash + collision index | hash of name (`DefaultHasher`) |
| `TypeDefId`, `GlobalId`, `FuncId` in a `BcuModule` | one package (module space) | `ModuleInterner` | locals `0..local_len` in bucket order, then imports in first-encounter order |
| `DepSlot` | one package | `DependencyTable` (`.bmeta`), `ModuleInterner` (`.bcu`) | `0` = self; other slots in first-assignment order, fixed by traversal order |
| `PackageIdx` | one program | `program_order` | program order; init order separately from `init_order` |
| `TypeDefId`, `GlobalId`, `FuncId` in `LinkedMirProgram` | whole program (linked space) | `relocate::compute_prefix_sums` | package-major, module order within a package |
| `CompiledFuncId` | one object | `reach::finish` | position in `BTreeSet<CompiledFuncKey>` |
| static type index | one object | `reach::finish` | position in `BTreeSet<TypeKey>` |
| Cranelift `FuncId`, `DataId` | one object | `CompiledSymbols::declare`, lazy rodata | declaration order |
| class/enum/interface/variant/function slots | `StaticProgramMetadata` | `prepare_static_metadata` | first appearance in `reach.types`; function table interleaving per section 2.6.5 |
| `WellKnownClass` / `WellKnownType` | fixed | enum discriminants | identical `0..=22`; `WellKnownType::OrderingEnum = 23` |

Module-space and linked-space ids share the same Rust types; their meaning is determined by the container they appear in.

### 3.3 GC safety rules

- No raw heap pointer or payload word is live across a call that can GC; every `I128` is stack-mapped.
- Runtime helpers are anchored, leaf or naked; a leaf that GCs breaks root scanning, and an anchored naked stub breaks the `SwitchFrame` layout. `init_static_metadata` is a leaf because it runs before any BAML frame exists.
- Frame walking relies on `fp + 2*WORD == caller_sp`: `preserve_frame_pointers`, `sign_return_address=false` (raw saved LR matches stack-map keys), `fits_in_tail_call_regs` at planning time and `verify_tail_call_frame_invariant` on every compiled function.
- Nothing may allocate between `call_*_prepare` and the trampoline `call_indirect`, between `callable_type_args` and `call_indirect`, or before virtual-call method type args are written after `virtual_resolve`.
- `out: *mut Value` slots are zeroed before the call; trampolines load all arguments before any allocation (`WorkerRuntimeHeader.call_args` is not traced); the async fast path stores NULL back into `worker.async_fast_result`.
- Inline instance allocation writes every slot (NULL for absent ones) and is used only for non-finalizable classes without cleanup, `alloc_size <= LARGE_OBJECT_THRESHOLD`, outside `RuntimeProfile::Checked`.

### 3.4 Compiler ↔ runtime ABI

- All shared layouts are `#[repr(C)]` types in `bex2_abi`/`bex2_heap_types`; codegen addresses them through `*_OFFSET` constants. `OS_WORKER_*`, `ANCHOR_SEGMENT_*`, `HOOK_STEP_*` and the object offsets used by `lower.rs`, `trampoline.rs` and `switch.rs` have real consumers; rodata writes the export, pack, static-tables and small-string structs with `offset_of!` directly.
- Runtime helper signatures are declared twice (Rust `extern "C"` and `symbols.rs`) with no compile-time check between them; naked stubs intentionally differ (e.g. `baml_rt_await_slow` returns a pair to Cranelift).
- The Borsh layout of `StaticProgramMetadata` and the slot orders it implies are read positionally by `bex2_runtime/src/static_materialize.rs`.
- `WellKnownClass` discriminants are indices into serialized and runtime tables; new variants are appended only.
- `encode_call_layout` bytes, `CalleeLayout` packing for closures (`u16` bound count | `1 << 16`) and instance header word 0 (`Instance | type_args << 16 | fields << 32`) are formats shared with `bex2_runtime`.

### 3.5 Do-not-touch notes (deduplicated)

**Front end**
- `baml_compiler2_ast/src/lower_expr_body.rs`, `lower_tree/body.rs`: every `alloc_*` sequence must keep its exact allocation order; MIR consumes the ids.
- `baml_compiler2_ast/src/ast.rs`: `TypeExpr` span-insensitive `Eq`/`Hash` is relied on by Salsa cutoff and deliberately undone by `hir/src/signature.rs::SignatureTypeExpr`.
- `baml_compiler2_hir/src/type_ref.rs`: `TypeRefStore` Display must stay byte-identical to `TypeExpr` Display, because mangled names such as `Interface$for$Target` cross MIR and runtime.
- `baml_compiler2_hir/src/ids.rs`: `LocalItemId` uses `std DefaultHasher`; changing the hash input invalidates seeded `SeededCallableThrows`.
- `baml_compiler2_hir`: enumeration sorts by (span start, name, id), `impl_order` is source order, `package_items` uses `IndexSet`, namespace merge order is alphabetical by file path.
- `baml_compiler2_hir_ty/src/impls.rs`: the E0138 gate judges the lowered, alias-expanded head; `impls_for_type_cached` must not short-circuit its Salsa-registering iteration.
- `baml_compiler2_hir_ty/src/effects.rs`: `effect_graph`/`cycle_analysis` solve SCCs in fixed source order and must not revert to plain Salsa cycles.
- `baml_compiler2_hir_ty/src/infer/unify.rs`: policy, universe and taint stay inside the ena value so rollback reverts them.

**compiler2_mir and baml_bcu**
- `baml_compiler2_mir/src/bcu/*`: any traversal that interns must keep its visit order, because interning order is `.bcu` output.
- `baml_compiler2_mir/src/bcu/lower.rs`: Salsa pre-reads before the rayon fan-out and post-inline `lower_package_local(dep)` re-reads keep incremental invalidation correct.
- `baml_compiler2_mir/src/bcu/remap.rs`: `Remapper` deliberately skips `signature`, `span` and `lambdas`; an unchanged O2 module is returned as the same `Arc`; ids must be re-canonicalized after remapping.
- `baml_compiler2_mir/src/bcu/lower.rs::collect_baml_well_known_types`: the exhaustive match over generated `PanicClass`/`ErrorClass` enums turns stdlib renames into compile errors.
- `baml_bcu/src/mir/memory.rs`: `rvalue_can_trap`, `rvalue_allocates_identity`, `statement_clobbers` are matched exhaustively on purpose; no `_ =>` arms.
- `baml_compiler2_mir/src/parse.rs::parse_mir_body_text`: production parser for stdlib `trust_me_bro` bodies.
- `baml_compiler2_mir/src/pretty.rs`: output is the snapshot format for `baml_tests` and `baml mir`.
- `baml_compiler2_mir/src/optimize.rs`: its O0 cleanup (RPO without exceptional edges) feeds native O0 output unchanged.
- `baml_bcu/src/module.rs`, `meta.rs`, `mir/*`: Borsh field order and `FORMAT_VERSION` are the wire format; heap-op variant order within a tier is a discriminant.
- `baml_bcu/src/ids.rs`: `SymbolTable` locals precede imports; ids are positional.
- `baml_bcu/src/mangle.rs`: mangling must stay injective for Rust glue.

**Linker and optimizer**
- `baml_mir_linker/src/relocate.rs`: collect parallel results before `?`; `ImplKey` canonicalization is identical on export and import sides and happens after relocation; `RuntimeTy` unions are not re-canonicalized.
- `baml_mir_linker/src/validate.rs`: `Constant::GlobalInitializer` ↔ `FuncKey::GlobalInit` and `Constant::Function` ↛ `GlobalInit` are load-bearing for codegen.
- `baml_base::package_order::init_order` is the single init-order rule for linkers and runtime.
- `baml_mir_linker/src/optimize/*`: ordered collections, deterministic handler seeding, `MAX_FIXPOINT_ITERS = 32` and the `body_size` termination define output; the builtin escape-effect rows (`baml_bcu::mir::heap_op` plus each optimizer's extra rows) are semantic.
- `devirtualize.rs` in the linker and in compiler2_mir are different algorithms, not copies.

**Codegen**
- `baml_cranelift/src/symbols.rs`: the row order of `runtime_funcs!` (naked stubs → `unimplemented_native_stdlib` → `async_await` → the rest, each anchored import followed by its anchor) fixes symbol numbering; naked stubs are never anchored.
- `baml_cranelift/src/codegen.rs`: units are sorted before emission; hook order is from_json, to_json, eq, hash, to_string, cleanup (also the method order in `StaticClassDesc.methods`).
- `baml_cranelift/src/reach.rs`: sorted-set positions are ABI-visible; every key that lowering recomputes must be registered; union canonicalization keeps first-occurrence order, moves `Null` last, and maps a single non-null member with null to `Optional(T)`; `spawn.Plan` aggregates register `Future<T0, T1>`; the `std_net` fast-path symbol remap depends on exact mangled names.
- `baml_cranelift/src/lower.rs`: stack-slot creation order and instruction order are object-visible (out slot → zero → fallback type-arg slot → args slot; resumable loop re-zeroes its reused out slot); `resolve_and_register_stack_map_values` stays the last step before `finalize`; `declare_var_needs_stack_map` on `I128` and closure variables is required by Cranelift SSA; `PREPARED_CALL_ARGS` slots are 2^3-aligned, `Value` slots 2^4.
- `baml_cranelift/src/lower.rs`: prologue order is init locals → decode params → wrap captured params → safepoint check → save handling ctx; `emit_unwind_transfer(None)` leaves the shield before restoring the handling ctx.
- `baml_cranelift/src/lower.rs`: integer semantics (`i64::MIN / -1`, negative shifts trap, shifts ≥ 64 saturate) and the float total order (NaN reflexive and greatest, `-0.0 == 0.0`) are language semantics; bigint checks only follow Div/Mod/Shl/Shr.
- `baml_cranelift/src/lower.rs`: array index reads go to `baml_rt_array_get` on the slow path while `ArrayAt` returns null out of bounds (NB-127); both use one 128-bit `(len, storage)` load plus fence.
- `baml_cranelift/src/lower.rs`: tail-call eligibility excludes shielded and handling-ctx frames and assumes AOT `Drop` is a no-op.
- `baml_cranelift/src/trampoline.rs`: the anchor-stub `(sp, pc, fp)` save/restore and `rust_depth` wrap (NB-93/94); entry stubs reload the pinned register after the call and restore it only for external entry.
- `baml_cranelift/src/rodata.rs`: descriptor-symbol dedup naming and export rules are a contract with Rust glue crates; table slot orders are read positionally by the runtime.
- `baml_cranelift/src/gc_verify.rs`: the "argument with no later use" exemption and offset-0 store kill encode lowering protocols.
- `bex2_abi`: `HookStepOut` stays `align(16)` and 112 bytes; `WorkerRuntimeHeader.call_args` stays untraced; `baml_native_rt::__glue::CARD_TABLE_BIAS_OFFSET` mirrors `+32` (asserted by a runtime test).

---

## 4. Single sources of truth

Each row names a fact, where it is authoritatively computed or declared, and where it is re-derived or re-declared today. The refactor's goal is to empty the third column.

| Fact | Authoritative today | Also re-derived / re-declared in |
|---|---|---|
| Structure of MIR (which fields hold ids, places, operands, templates, blocks) | `baml_bcu/src/mir/visit.rs`: `MirVisitor` / `MirVisitorMut`, generated from one macro body, one exhaustive match per MIR enum, role enums `PlaceUse`/`LocalUse`/`FuncUse`/`GlobalUse`/`BlockUse` | `baml_mir_linker/src/optimize/cleanup.rs` `scan_*`; `optimize/scalar_replace.rs` `visit_*`; `baml_compiler2_mir/src/bcu/remap.rs` `Remapper` and `DeltaInPlaceRemapper`; `memory.rs` walkers; `optimize.rs` `count_in_*`, `apply_subst_*`, `remap_*`, `for_each_place_in_*` |
| MIR well-formedness | `baml_bcu/src/validate.rs` `Validator<S: IdSpace>` (modules and linked programs) | none: `BcuModule::validate` and `baml_mir_linker/src/validate.rs` keep only their table-level checks |
| Optimization passes | `baml_mir_linker/src/optimize/*` (native) | `baml_compiler2_mir/src/optimize/{effects,values,redundancy,loops,scalar_replace,inline,devirtualize}.rs`, `escape.rs::analyze_local` |
| Read/write/trap sets of MIR | `baml_bcu/src/mir/memory.rs` (`Resources`, `ClobberModel`, place/template/type-slot walkers); the one difference between the optimizers is the explicit `IndexTraps` parameter | none |
| CFG: successors, RPO, dominators, backedges | `baml_bcu/src/mir/cfg.rs`: `successors` (with unwind edges), `reverse_postorder`, `immediate_dominators`, `has_cycle`, `check` (reducibility), `loop_headers`, `LoopCfg` | Different computations that stay separate: predecessor lists in linker `optimize/mod.rs::predecessors`, compiler2_mir `devirtualize` and `available_on_entry`; `inline.rs::statement_between`; `backward_order`. Possible adopters of `cfg::successors`: `baml_cranelift/src/lower.rs` `analyze_safepoint_points` DFS, compiler2_mir `narrowing.rs` |
| Safepoint plan of a function | `baml_cranelift/src/lower.rs::analyze_safepoint_points` | `reach.rs::compute_can_throw` (recomputed for `can_throw`) |
| Heap-op name, arity, tier, escape effect, runtime helper, operand and result shape | `baml_bcu/src/mir/heap_op.rs::heap_op_table!` | none: `baml_cranelift/src/heap_ops.rs` builds `Lowering` from the same rows, and `lower.rs::lower_heap_op` and `reach.rs::visit_heap_op` interpret it |
| Builtin heap-escape effects | `baml_bcu/src/mir/heap_op.rs`: `BUILTIN_ESCAPE_EFFECTS` (27 shared rows of `BuiltinEscapeEffect`), read through `builtin_escape_effect(name, extra)` | Per-optimizer extra rows (linker: `Map.keys`, `Map.values`; compiler2_mir: `Map._entry_at`); native keys also listed in `baml_builtins2_codegen` `extract.rs` |
| Runtime helper names, signatures and call kind | `extern "C" fn baml_rt_*` in `bex2_runtime`/`bex2_scheduler` | `baml_cranelift/src/symbols.rs` `runtime_funcs!` table (one row per helper, including its return shape; no compile-time check against the Rust definitions) |
| Struct field offsets | `#[repr(C)]` definitions in `bex2_abi`, `bex2_heap_types` | `*_OFFSET` constants plus literal pin asserts in `bex2_abi/src/{layout,abi,static_meta,worker}.rs`; doc comments repeating offsets in `worker.rs`; instance header word 0 in `lower.rs::lower_aggregate`; closure layout packing in `lower.rs` vs `bex2_runtime::alloc_abi::callee_layout_from_u64` |
| Stack-map slot encoding | `bex2_heap::stack_maps::STACK_MAP_VALUE` | encoder `baml_cranelift/src/codegen.rs`; decoders `bex2_heap::StackMaps::decode`, `bex2_scheduler/src/task.rs` |
| Call value ABI words (`CallValAbi` → CLIF) | `reach.rs::CallValAbi`/`ScalarAbi` (chosen by `compute_initial_call_abi`); CLIF words and scalar payload conversions in `symbols.rs` (`CallValAbi::clif_types`, `ScalarAbi::{unbox_payload, box_payload, tag, zero}`) | `lower.rs` `Return` reads; `LocalVar`/`LoweredVal` repeat the same four-way kind |
| Type algebra (unify, alias expansion, union canonicalization, substitution, subtype/type-change, impl-pattern matching) | `baml_type` (`unify`, `normalize::TypeContext`, `flat_union`, template ops) | alias-head expanders in hir_ty (`impls.rs`, `interfaces.rs`, `infer/pat.rs`); `exhaustiveness.rs` `CtorIdentity` string keys; `baml_compiler2_mir/src/ir.rs` `canonical_ty` (three copies of the union closure), `lower.rs` tag-sufficiency helpers, `optimize/contract.rs` `same_type`/`type_change`/`move_into`; linker `optimize/mod.rs` `normalize_runtime_union`/`cmp_runtime_ty`, `scalar_replace.rs` `substitute_template_to_runtime`/`same_type`/`type_change`, `inline.rs` `move_into`/`substitute_runtime_ty`, `devirtualize.rs` `match_template`; `relocate.rs` `cmp_template`/`canonicalize_template`; `bex2_runtime/src/reflect/type_context.rs::match_template`; `reach.rs::normalize_union_keys` |
| Static type identity | `baml_type::TyTemplate<TypeDefId>` | `reach.rs::TypeKey` (one converter, `template_to_type_key`); `bex2_abi::StaticTypeDesc` with a variant-for-variant conversion in `rodata.rs` |
| Type-tag numbering and names | `baml_type::typetag` | `rodata.rs::nominal_type_tag`; the type-tag name table in `baml_bcu/src/mir/text.rs` (one table for both printers and the parser); `lower.rs` `ObjectLayout`→typetag table; `bex2_abi::TAG_OBJ_*` beside `bex2_heap_types::type_tag` |
| Type-arg slot counts of a body | `baml_type::TyTemplate::{for_each_type_arg_ref, is_fully_concrete}` | none: `reach.rs::type_slots` (`SlotRefs`) uses them directly |
| Well-known types | `baml_bcu::WellKnownType` (filled by `baml_compiler2_mir/src/bcu/lower.rs` lang-item table) | `bex2_abi::WellKnownClass` (same discriminants 0..=22, tied by const asserts in `reach.rs`); `reach.rs` `named_types!` table (concurrency and ops types found by namespace strings); `bex2_abi::RtPanic`; linker `scalar_replace::WellKnownTypes` |
| Class hooks | `reach.rs::HookKind` (order, method names from `bex2_abi::CLASS_HOOK_*`) and `Hooks<T>`, used by `symbols.rs`, `codegen.rs` and `rodata.rs` | `bex2_runtime/src/static_materialize.rs` `ClassHooks`/`HookKind` (string-matched) |
| Class is Rust-backed | `LocalClassDecl::rust` | `codegen.rs` and `rodata.rs` re-test `rust.is_some() \|\| rust_type__vm_only.is_some()` |
| Language package / package kind | `baml_base::LangPackage` | `bex2_heap_types` `LangPackage`; `bex2_abi::StaticLangPackage` with four `From` impls; `rodata.rs::convert_package_kind`; `PackageKind` in `baml_mir_linker`, `bex2_heap_types`, `StaticPackageKind` |
| Local function id layout | `baml_compiler2_mir/src/bcu/intern.rs::ModuleInterner::new` | `bcu/lower.rs` `package_func_id_map`/`package_global_init_id_map`; `bcu/resolve.rs::resolve_func_uncached` |
| Head mapping of id-headed types | `baml_type` generated `map_heads`/`try_map_heads`/`visit_heads_mut` | `bcu/lookup.rs` `resolve_*`; `bcu/intern.rs` `intern_*`; `ir.rs::try_map_ty_to_ids` (sentinel heads); `DeclImplKey`/`DeclBound` mirrors of `ImplKey`/`RuntimeInterfaceBound`; `meta.rs` hand `try_map_heads` |
| Ownership of linked entities | `LinkedPackage` `*_range` fields | `(PackageIdx, T)` tuples in `LinkedMirProgram`, cross-checked by `validate.rs`; `LinkedPackage::idx` duplicates its position |
| Global initializer's global | `FuncKey::GlobalInit(g)` | `global_init_order: Vec<(FuncId, GlobalId)>` in `BcuModule` and `LinkedPackage` |
| Class finalizability | `LocalClassDecl::cleanup` | `AggregateKind::Class::finalizable`, reconciled by `optimize/mod.rs::refine_finalizable_flags` |
| Type of a place | none shared | `baml_cranelift/src/lower.rs::static_place_ty`; `baml_mir_linker/src/optimize/scalar_replace.rs::place_ty`; `baml_compiler2_mir/src/dispatch/decide.rs::place_ty` |
| Array literal element type | `Rvalue::Array(TyTemplate, ..)` in MIR | `reach.rs::dest_list_elem_template` (shared by reach and `lower.rs`) re-derives it from the destination for `AggregateKind::Array` |
| Builtin callee classification | `reach.rs::classify_builtin` → `ReachableSet::builtins` | none: `lower.rs` matches on `BuiltinCallee` |
| Interface method default lookup | `baml_bcu::LocalInterfaceDecl::method_default` (used by `lower.rs`, `reach.rs`, `rodata.rs`) | `baml_mir_linker/src/optimize/devirtualize.rs` (ignores `structural_default`); `lower.rs::lower_virtual_call_resolve_and_invoke` sizes its type buffer from "any structural default" |
| `spawn.Plan` field layout | `LocalClassDecl` of `spawn.Plan` | `lower.rs::plan_layout` (by field-name strings, per spawn site) |
| Parameter may be omitted | `LocalDecl::maybe_omitted` | `reach.rs::initial_call_abi` (also tests `param_has_default` and `IsOmitted` uses) and the direct-call-site demotion in `finish` |
| Static metadata table sizes | `StaticMetadataPlan` index maps | `*_count` fields; seven `*_table_data: Option<DataId>` in `symbols.rs`; `lower.rs` `load_meta_ptr`/`load_optional_meta_ptr` (class, enum, interface) plus `load_variant_ptr`, `load_type_ptr`, `load_raw_func_ptr`, `load_lambda_func_ptr`, `load_string_val` |
| Bigint op mapping and which ops raise | `bex2_abi::BigintOp`, runtime | `lower.rs::lower_binop` 10-arm match and `matches!(Div\|Mod\|Shl\|Shr)` |
| Function signature types | `baml_compiler2_hir_ty::lower::function_signature` and friends | `baml_compiler2_mir/src/signature.rs::compute_function_metadata` re-lowers params, return and bounds |
| Receiver type at a call | TIR | `baml_compiler2_mir/src/lower.rs::lower_call_with_callee` fallback chain (`tir_path_segment_type` → `Self` bound → `lambda_param_tir_types` → `source_param_tir_ty_for_binding`) |
| Impl headers, resolution, coherence | `baml_compiler2_hir_ty/src/impls.rs` | `interfaces/impl_rules.rs` (second resolver); `baml_compiler2_mir/src/impl_rules.rs` re-lowers headers |
| Rust directives of a function | `ast::FunctionDef::directives` | none: the item tree and `FunctionData` carry `directives` only |
| Type-expression rendering and walking | `baml_compiler2_ast::TypeExprKind` | walking is one place (`TypeExprKind::children`/`children_mut`, used by `collect_spans` and `check_wildcard_type`, which still skips `Tuple` on purpose to keep behaviour); rendering is still three: `ast.rs` `Display`, `hir/src/type_ref.rs` `TypeRefDisplay`, `hir/src/builder.rs::render_type_expr` |
| MIR text syntax | `baml_bcu/src/mir/text.rs` (`MirPrinter` and the mnemonic tables; `pretty.rs` output is the snapshot format) | The grammar itself is still written twice: once in the printer and once in `parse.rs`'s recursive descent. The spellings that differ between MIR dumps and `.bcu` text are explicit `MirTextStyle` cases. |
| Diagnostics | `baml_compiler2_hir_ty::TirTypeError` | `infer.rs::PendingDiag` + `finish` conversion; `diagnostics.rs::render`; `baml_db/src/check.rs` code-id and message tables; `hir/src/diagnostic.rs` nine duplicate-site loops and `namespace.rs::NameConflict::to_diagnostic`; `ast/src/lowering_diagnostic.rs` enum plus match |
| Native build orchestration | `baml_db/src/program.rs` (`program_packages`, `ProgramPackages::link`), `baml_cli/src/native_link.rs` | None in the native path. `pack_command.rs::load_checked_world` is the load-and-check step for the VM pack path, `pack --codegen-only`, `pack --native` and `run --native <target>` (through `load_linked_mir`). `run --native -e` and `test --native` add a synthetic source and check it with `CheckedWorld::check` themselves. |
| MIR test fixtures | none shared | `baml_mir_linker/src/{tests,o2_tests}.rs` helper blocks; `baml_cranelift/src/lib.rs` hand-built `LocalDecl`/`MirFunction`/`LinkedMirProgram`; `reach.rs` test program; `baml_compiler2_mir/src/bcu/tests.rs` stdlib DB setup vs `baml_db/src/db.rs` |

---

## 5. Target architecture

The refactor moves the stack toward the following principles. Each names the mechanism the analysis reports propose.

1. **One MIR visitor in `baml_bcu::mir`** (landed for `baml_bcu`, `baml_mir_linker` and `baml_cranelift`; the remaining walkers are listed in section 4). A `make_mir_visitor!` macro generates `MirVisitor` and `MirVisitorMut` with default `super_*` walks in source-field order, roles for places (`PlaceUse`) and functions (`FuncUse`), and hooks for ids, spans, templates and block references. Relocation, remapping, span stripping, resource walks, use counting and reach's id enqueueing become overrides. Traversals whose visit order is observable (`Remapper` interning, reach enqueueing) keep their current order through overrides.
2. **One validator.** A single body validator generic over an `IdSpace` trait (implemented by `BcuModule` and `LinkedMirProgram`) with typed errors; the linker keeps only package-table checks.
3. **One optimizer implementation.** The linker passes are the survivors. compiler2_mir keeps its O0 cleanup, dispatch resolution and the `contract.rs` verifier; `memory`, `reducible` and the CFG utilities now live in `baml_bcu::mir::{memory, cfg}` (done), and package-local O1/O2 goes away with the legacy VM consumers.
4. **Declarative tables shared by declaration, lowering and reachability** (the heap-op table and the `runtime_funcs!` table have landed; the runtime-function table stays in `baml_cranelift` without signature assertions against the runtime). One runtime-function table in `bex2_abi` (`for_each_baml_rt_fn!` with `RtCallKind::{Anchored, Leaf, Naked}` and typed parameter and return shapes) generates `RuntimeFuncs`, `declare`, `anchor_specs`, `non_safepoint_func_ids` and compile-time signature assertions against the runtime. One heap-op lowering table (`HeapLowering { rt, args: &[HArg], ret: HRet }` with `MetaPtr` arguments) drives a single interpreter in lowering and, through `MetaPtr`, the reach dependencies. One builtin heap-effect table sits next to `HeapEscapeEffect`. `ClassHookKind`, `RtTable` and `WellKnownType` are enums with `ALL` in today's order, indexing arrays instead of named `Option` fields.
5. **Typed value and ABI representations.** One `Repr`/`CallValAbi` with CLIF word layout methods shared by signatures, prologue, returns, trampolines and BEP-092; `LocalVar`/`LoweredVal` as `{repr, ..}` structs; `RtFn<R: RtRet>` so a runtime call's return shape and exception check follow from its declaration; `CallOutcome`, `TailPosition`, `EntryFrame`, `StackMapSlot` and `AnchoredSpec` in place of `Option`s, bools and must-call protocols.
6. **Offsets derived from `#[repr(C)]` definitions.** `offset_of!` at the write site through a typed writer (`put!`/`AbiArray<T>`, `AbiStr`), one `pinned_layout!` macro where a pin has a real assembly or runtime consumer, and no constants whose only use is their own assert.
7. **Type algebra only in `baml_type`.** Substitution, `same_type`, union canonicalization (including the order relocate and reach use), `type_change` returning `TypeChange::{Same, Widen, Narrow, Incompatible}`, impl-pattern matching and alias-head expansion live in `baml_type`; `TypeKey` and `StaticTypeDesc` become instances of one shape or derive from `TyTemplate`.
8. **Facts computed once, upstream.** Well-known types (including concurrency and ops types) come from the compiler's lang-item table; signature types, receiver types and array element templates come from TIR/MIR; reach precomputes builtin classification, virtual-dispatch plans and `PlanLayout`; ownership of linked entities comes from package ranges.
9. **ICE instead of silent fallback.** Missing static-type slots, missing metadata pointers, malformed call shapes, unparsable literals and missing interface members are internal compiler errors, not `Unknown`, `0` or null.
10. **States in types across stage boundaries.** Finished MIR blocks have a non-optional terminator; `Call` carries `type_args`, `args` and `trace` as separate fields; module-space and linked-space ids are distinct types; parallel vectors (`RuntimeSignature`, `generic_params`/bounds) become vectors of records, with a `FORMAT_VERSION` bump where the wire format changes.

## 6. Left out, and why

The refactor that produced sections 4 and 5 kept generated output byte-identical and stayed out of files that an open change to the MIR type algebra rewrites. The items below were found and not done.

**Would change output or the wire format**
- Package-local O1/O2 in `baml_compiler2_mir/src/optimize` duplicates the link-time optimizer. Removing it changes the optimization level the legacy VM sees.
- Wire-format type states: a non-optional `Terminator` on finished blocks, `RuntimeSignature` as a vector of records, the `__vm_only` fields, `Switch` arm shape, and `FunctionThrowSets { direct, transitive }` (both maps always hold the same facts).
- `TypeKey` could be a canonical `TyTemplate`; the static type index is the position in a `BTreeSet<TypeKey>`, so this permutes `.rodata`.
- `AggregateKind::Array` and `Rvalue::Array` are two MIR forms for one lowering; place typing exists three times (`static_place_ty` in `baml_cranelift`, MIR dispatch, the optimizer).
- Linked-program ownership is stored as `(PackageIdx, T)` tuples and also derivable from package ranges.

**Consumers live in files the open type-algebra change rewrites**
- `baml_compiler2_hir/src/signature.rs` (`FunctionSignature`, `SignatureTypeExpr`) and the older interface views: readers are in `hir_ty` `infer.rs`, `lower.rs`, `llm_output.rs` and MIR lowering.
- The second impl resolver, `hir_ty/src/interfaces/impl_rules.rs`, read by `baml_db/src/check.rs` and MIR `impl_rules.rs`.
- A table for `LoweringDiagnostic` rendering; its output feeds `baml_db/src/check.rs`.
- The MIR-side type helpers listed in the "Type algebra" row of section 4.

**Judged too risky for the saving**
- An AST builder DSL on `LoweringContext`: every helper must reproduce the exact arena allocation order (section 3.2).
- Merging the body-lowering near-copies in `baml_compiler2_ast`, and the three string-unquoting helpers, which differ on unterminated and single-quoted input.

**Behaviour found during review and kept as it is**
- `check_wildcard_type` does not look inside tuple elements, so `(int, _)` in a field or parameter type is accepted.
- The source-vs-source impl overlap check and the source-vs-mounted check disagree on one shape (a recursive alias of an interface with a tuple inside): the mounted check keeps unifying tuple elements after a mismatch (`TupleElements::All`), the source check stops.
- `baml_mir_linker/src/optimize/devirtualize.rs` ignores `structural_default` when it picks a method's default; `baml_cranelift` falls back to it.
- Heap-op argument counts are checked only by `LinkedMirProgram::validate`, which the linker runs in debug builds only; in a release build a malformed `.bcu` reaches codegen and fails late with `UnsupportedMir` (or takes the JSON ops' defaults).
- Resumable fallible heap ops emit two consecutive exception checks.
- `with_field_addr` in `baml_cranelift`, when it has no static type, treats any non-instance object as a tuple without checking the layout.
- The two optimizers classify Map builtins differently (`Map.keys`/`values` against `Map._entry_at`).
- The plain-spawn peephole in `baml_cranelift` lowering (`lower_spawn` with a closure source) never fires on the end-to-end test corpus.
- The MIR text parser grows the locals list to any index it reads, so a huge `_N` exhausts memory.

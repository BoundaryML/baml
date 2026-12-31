# `baml_compiler2_hir_ty`

Type lowering, type inference, type checking, interface/impl resolution, coherence checking, throws analysis, typed declaration tag checking, `inline` function analysis, and type diagnostics for the BAML `compiler2` pipeline.

The language-level correctness authority is [`baml_language/TYPE_SYSTEM.md`](../../TYPE_SYSTEM.md). Where behavior is specified there, this crate implements it.

## Position in the Compiler

Layering follows the `rust-analyzer` model (`hir -> hir_ty -> mir/ide`):

- **Depends on**: `baml_compiler2_ast`, `baml_compiler2_hir`, `baml_type`, `baml_type_runtime`, `baml_compiler_diagnostics`, `baml_bcu`, `baml_artifact`, `baml_base`, `sys_regex`.
- **Never depends on**: `baml_compiler2_mir`, `baml_mir_linker`, or runtime/codegen crates.
- **Consumed by**: `baml_compiler2_mir`, `baml_compiler2_metrics`, `baml_db`, `baml_ide`, and `baml_tests`.

## Core Design

### Interned Type Representation & Normalization

Inference operates on hash-consed recursive `baml_type::interned::Ty` handles (`Arc<TyData>` in a global pool outside Salsa, carrying cached `TypeFlags`: `HAS_INFER`, `HAS_ERROR`, `HAS_TYPEVAR`, `HAS_PROJECTION`, `HAS_FRESH_LITERAL`, and `HAS_UNION`).

Subtyping and union canonicalization build on `baml_type::normalize` rather than duplicating type algebra. `facts::Facts` implements `baml_type::normalize::TypeContext`, feeding alias definitions, enum variants, declared generic bounds, impl satisfaction, `requires` closures, and associated-type projections into every subtype check.

### Constraint Solving & Obligations

- **Unification table (`infer/unify.rs`)**: `InferenceTable` wraps an `ena` union-find over `InferVar`s with universe tracking, occurs checks, `Snapshot`/rollback support, per-root `VarBounds { lowers, uppers }`, and `VarPolicy` (`Value`, `Effect`, `LambdaParam`, `ContainerSlot`, `MapKeySlot`).
- **Structural subtyping**: Subtype constraints decompose by type head (invariant generic arguments decay to equality); variable-headed constraints accumulate bounds; ground cases delegate to `baml_type::normalize`.
- **Deferred obligations (`infer/obligations.rs`)**: `Implements` and `Operator` goals register when types are not yet known and discharge in a fixpoint loop interleaved with bound resolution, failing closed if ambiguity or unsolved variables remain.
- **Finalization**: Value variables resolve via equality agreement (after fresh-literal widening) or upper-bound meets; unconstrained value variables finalize to `Error` (never silently widening to `unknown`), so no `InferVar` leaks out of `InferenceResult`. Unconstrained `Effect` (throws-channel) variables default to `never` (BAML's only defaulting rule). Post-substitution union re-canonicalization and projection normalization run at the result boundary.

### BAML Type-System Semantics

Key differences from Rust's `hir-ty`:

- **Set-theoretic subtyping**: `never <: T <: unknown`, literals subtype their concrete types, and control-flow joins form canonicalized ACI unions (`1 | int == int`, `true | false == bool`).
- **Literal freshness & widening**: Literal expressions track freshness and widen at binding/generic sites; there is no `int`/`float` numeric defaulting.
- **Variance**: Generic type parameters are invariant; function parameters are contravariant; returns and `throws` are covariant.
- **Structured flow narrowing (`infer/flow.rs`)**: Eager-forward `Flow` overlay (`BindingId -> Ty`, cloned at branches, capture-guarded) handling `is`, `if let`, `while let`, null checks, short-circuit `&&`/`||`, diverging branches/early returns, loop havoc/exit merges, narrow-on-assign, and match residuals.
- **Pattern usefulness & exhaustiveness (`exhaustiveness.rs`, `infer/pat.rs`)**: Rustc-style usefulness matrix checking coverage, unreachable arms, and union-member claiming.
- **Throws inference (`callable.rs`, `throw_facts.rs`)**: `throws` is a slot on function types. Omitted `throws` and partial `throws T | _` lower to throws-channel (`VarPolicy::Effect`) variables; `throw` and calls contribute lower bounds; `catch` subtracts handled arms via pattern set-subtraction; cross-function propagation runs via on-demand Salsa fixpoint (`callable_throws`, `cycle_initial = never`).
- **Operator dispatch (`ops.rs`)**: Arithmetic, bitwise, compound assignment, comparison, equality, unary negation, and indexing dispatch through `baml.ops.*` interfaces (`Add`, `Subtract`, `Multiply`, `Divide`, `Remainder`, `BitAnd`, `BitOr`, `BitXor`, `ShiftLeft`, `ShiftRight`, `Compare`, `Equals`, `Negate`, `Index`). Short-circuit `&&`/`||`, null coalescing `??`, and logical `!` are handled directly in type/flow algebra.

## Key Salsa Queries & Entry Points

### Body Inference & Codegen Gate (`infer.rs`)

Inference is keyed by `baml_compiler2_hir::body::BodyOwnerId` (`Function(FunctionLoc)`, `Let(LetLoc)`, `ParameterDefaults(FunctionLoc)`, `ClassTags(ClassLoc)`, `EnumTags(EnumLoc)`) and kept span-free so whitespace/comment edits do not invalidate downstream queries:

- `infer_body(db, owner)` dispatches to tracked queries `infer_function_body`, `infer_let_body`, `infer_parameter_defaults`, `infer_class_tags`, and `infer_enum_tags` (with `cycle_initial` recovery for recursive functions and lets).
- `checked_body(db, owner)` dispatches to `checked_function_body`, `checked_let_body`, `checked_parameter_defaults`, `checked_class_tags_body`, and `checked_enum_tags_body`, verifying that neither error diagnostics nor `Error` sentinels survive and returning `Result<&CheckedInferenceResult, &UncheckedBody>` (where `CheckedInferenceResult<'db> = InferenceResult<'db, RuntimeTy<DeclName>>`) for MIR and codegen.

### Declarations, Signatures & Callables (`lower.rs`, `callable.rs`)

- `function_signature_with_diagnostics`, `function_signature_ty`, `declared_throws`, `callable_throws`
- `resolve_class_fields`, `let_declared_type`, `interface_assoc_default`, `interface_assoc_bound`, `package_decl_cycles`

### Interfaces, Impls & Coherence (`impls.rs`, `interfaces.rs`, `interfaces/impl_rules.rs`, `coherence.rs`, `method_resolution.rs`)

- `impl_facts`, `package_impl_locs`, `impls_naming_interface`, `package_default_impls`, `impls_for_type`
- `impl_data`, `impl_data_source_map`, `validate_impl_signatures` (signature validation + RFC-2451-style orphan rule checks)
- `package_coherence_diagnostics` (overlap checking across a package and its dependency closure via `baml_type::unify`)
- `resolve_interface_fields`, `resolve_interface_required_methods`, `interface_associated_type_default`, `normalized_alias_map`
- `lookup_method`, `lookup_interface_member`, `lookup_union_member`, `member_candidates`

### Throws, Globals, Tags, Inline Functions & Package Interfaces (`throw_facts.rs`, `globals.rs`, `tags.rs`, `inline_analysis.rs`, `package_interface.rs`, `extern_loc.rs`)

- `file_throw_facts` (exported throw facts per file)
- `package_global_init_plan`, `global_init_deps`, `let_init_refs`, `function_init_refs`, `let_init_cycle_diagnostics`, `let_init_throw_diagnostics`
- `checked_class_tags`, `checked_enum_tags` (typed `@Path(...)` declaration tag resolution and validation)
- `package_inline_analysis` (BEP-105 `inline function` target checks, recursion cycle detection, `uses_call_site` propagation, and capture checks)
- `package_interface`, `file_interface_fragment`, `file_callable_throws_fragment`, `interface_digest`, `rust_interface_digest`, `extern_impl_facts`, `extern_signature_ty` (typed cross-package / BCU boundary)

### IDE Facade (`ide.rs`)

- `owner_for_scope`, `infer_for_scope`, `scope_body`, `members_for_receiver`, `members_for_type`

## Module Map

| Module | Responsibility |
| --- | --- |
| `infer.rs` | Core bidirectional expression/statement inference, finalization, tracked body & checked-body queries |
| `infer/unify.rs` | `InferenceTable`: union-find, bounds, `VarPolicy`, occurs check, universes, snapshots |
| `infer/obligations.rs` | `Implements` / `Operator` obligation worklist and fixpoint discharge |
| `infer/flow.rs` | Eager-forward flow-sensitive narrowing, `CondFacts`, branch/loop merges |
| `infer/frames.rs` | Control-flow frames (`return`, `break`, `continue`, divergence tracking) |
| `infer/pat.rs` | Pattern typing, destructuring, `match` / `catch` arm typing and usefulness integration |
| `infer/reachability.rs` | Dead-code / unreachability diagnostics |
| `infer/truthy.rs` | Static truthiness classification for condition narrowing and reachability |
| `infer/trace_hooks.rs` | Type checking and invocation planning for trace hooks |
| `call_args.rs` | Shared call-argument matching and argument-form validation for calls and typed tags |
| `lower.rs` | `TypeRef -> Ty` declaration lowering, generic frames, declaration cycle detection |
| `callable.rs` | Callable signatures, `callable_throws` fixpoint, `Self` / one-Self dispatch checks |
| `facts.rs` | `Facts` implementation of `baml_type::normalize::TypeContext` |
| `impls.rs` | Interned-native impl registry, blanket matching, default impls, `requires` closures, associated-type pins |
| `interfaces.rs` | Interface field/method resolution, alias maps, pattern matching, projection helpers |
| `interfaces/impl_rules.rs` | `impl_data`, impl signature validation, and orphan-rule checking |
| `coherence.rs` | Package and dependency-closure impl overlap/coherence diagnostics |
| `method_resolution.rs` | Method/member lookup across inherent classes, interfaces, impls, and unions |
| `ops.rs` | Operator-to-`baml.ops.*` interface dispatch mapping |
| `exhaustiveness.rs` | Pattern usefulness matrix and witness rendering |
| `throw_facts.rs` | File-level throw-fact extraction and export |
| `globals.rs` | Global `let` initialization dependency graph, SCCs, cycle and throw diagnostics |
| `inline_analysis.rs` | BEP-105 static analysis for `inline function`s (targets, recursion cycles, call-site sensitivity, captures) |
| `tags.rs` | Typed declaration tag (`@Path(...)`) resolution, interface checks, and compile-time argument extraction |
| `defaults.rs` | Parameter default ordering and validation diagnostics |
| `json_attrs.rs` | `@json` serialization tag validation and `baml.ToJson` / `baml.FromJson` override tracking |
| `layout.rs` | Class/enum/interface/alias head & field layout helpers, panic/cleanup metadata |
| `package_interface.rs` | Cross-package typed interface export/import, digests, and resolution contexts |
| `extern_loc.rs` | Unified references (`FunctionRef`, `ClassRef`, etc.) across source and mounted BCU packages |
| `render.rs` | Viewpoint-aware type spelling (`Viewpoint`, `Spell`) for diagnostics and IDE display |
| `diagnostics.rs` | `TirTypeError`, `TirDiagnostic`, severity, and diagnostic formatting helpers |
| `ide.rs` | Scope-to-body and receiver-member entry points for `baml_ide` |
| `test_heads.rs` | `#[cfg(test)]` minimal database/viewpoint fixtures for pure unit tests |

## Testing

- **Crate unit tests**: `cargo test -p baml_compiler2_hir_ty`
- **Type-spec fixture suite (`baml_tests::type_spec`)**:
  - `crates/baml_tests/src/type_spec/fixtures.rs` runs `.baml` fixtures under `crates/baml_tests/src/type_spec/fixtures/`, verifying `// ^^^ ty` caret annotations bidirectionally via `harness::run_fixture`. Curated `SNAPSHOT_EXAMPLES` also assert `check_infer`-style `insta` snapshots. (An optional `fixtures/pending/` directory with `// pending: <slice> <reason>` headers is supported for work-in-progress fixtures expected to fail.)
  - `crates/baml_tests/src/type_spec/coherence.rs` tests impl overlap and orphan-rule checks.
  - `crates/baml_tests/src/type_spec/pattern_corpus.rs`, `tables.rs`, and `sweep.rs` cover pattern exhaustiveness tables and a corpus-wide `baml_src` error-channel sweep.
- **Compiler & incrementality suites**: `baml_tests::compiler2_hir_ty`, `baml_tests::compiler2_tir` (inference/phase regression tests), and `baml_tests::incremental` (Salsa `WillExecute` incrementality scenarios).

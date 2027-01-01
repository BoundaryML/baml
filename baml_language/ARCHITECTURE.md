# compiler2: Architecture Reference

> **Audience:** All engineers on the BAML team and coding agents operating in the `baml_language/` workspace.
>
> **Purpose:** This document explains the design, pipeline stages, invariants, and decision framework of the BAML compiler (`compiler2`). It is the authoritative reference for understanding where features belong, what each layer owns, and why specific boundaries exist. For normative type-system semantics, see [`TYPE_SYSTEM.md`](TYPE_SYSTEM.md).

---

## Table of Contents

1. [Pipeline Overview](#pipeline-overview)
2. [The Cardinal Rule: Upstream Over Downstream](#the-cardinal-rule-upstream-over-downstream)
3. [Layer-by-Layer Reference](#layer-by-layer-reference)
   - [Parser (Lexer + Syntax Tree)](#parser-lexer--syntax-tree)
   - [Macros](#macros)
   - [AST (Abstract Syntax Tree)](#ast-abstract-syntax-tree)
   - [HIR (High-level Intermediate Representation)](#hir-high-level-intermediate-representation)
   - [Type System (`baml_type` + `baml_compiler2_hir_ty`)](#type-system-baml_type--baml_compiler2_hir_ty)
   - [MIR & BCU (`baml_compiler2_mir` + `baml_bcu`)](#mir--bcu-baml_compiler2_mir--baml_bcu)
   - [Linking & Backends (Cranelift Native, WebAssembly)](#linking--backends-cranelift-native-webassembly)
4. [Query-Based Architecture (Salsa)](#query-based-architecture-salsa)
5. [Packages, Source Roots, and Name Resolution](#packages-source-roots-and-name-resolution)
6. [Scopes](#scopes)
7. [Syntax-to-AST Lowering: Key Patterns](#syntax-to-ast-lowering-key-patterns)
   - [Lambda Expression Bodies](#lambda-expression-bodies)
   - [Templates, Auto-Derived Methods, and Test Registration](#templates-auto-derived-methods-and-test-registration)
8. [Global Variables and Initialization Order](#global-variables-and-initialization-order)
9. [The Type System: Key Concepts](#the-type-system-key-concepts)
   - [The `baml_type` Type Family](#the-baml_type-type-family)
   - [Freshness and Widening](#freshness-and-widening)
   - [`Unknown`, `Error`, and `Infer`](#unknown-error-and-infer)
   - [Bidirectional Type Checking and Narrowing](#bidirectional-type-checking-and-narrowing)
   - [Unions and Optionality](#unions-and-optionality)
   - [Recursive Types](#recursive-types)
   - [Interfaces, Implementations, `throws`, and `inline`](#interfaces-implementations-throws-and-inline)
10. [Loop Representation and Diagnostic Preservation](#loop-representation-and-diagnostic-preservation)
11. [Span Preservation and Rules for Adding Spans](#span-preservation-and-rules-for-adding-spans)
12. [Mutability](#mutability)
13. [Salsa Early Cutoff: How Edits Stay Local](#salsa-early-cutoff-how-edits-stay-local)
14. [The Standard Library](#the-standard-library)
15. [Testing and Debugging Infrastructure](#testing-and-debugging-infrastructure)
16. [Decision Framework Summary](#decision-framework-summary)
17. [Quick Reference: Layer Properties](#quick-reference-layer-properties)

---

## Pipeline Overview

The compiler processes BAML source through a sequence of representations split cleanly between **tree-producing transformations** and **query layers** over the AST:

```
Source Text
    |
    v
 [Lexer + Parser]     baml_syntax, baml_syntax_macros, baml_parser
    |                 ──> Typed lossless syntax tree (FileTree)
    |
    |  ← transformation: syntax tree → AST
    v
 [AST]                baml_compiler2_ast (pure structural lowering)
    |
    |  ← query layer (no AST rewriting)
    v
 [HIR]                baml_compiler2_hir (scopes, names, ItemTree, firewall queries)
    |
    |  ← query layer (no AST rewriting)
    v
 [Type System]        baml_type + baml_compiler2_hir_ty
    |                 (types, interfaces/coherence, throws, inline, PackageInterface)
    |
    |  ← transformation: AST + checked types → per-package MIR (BcuModule)
    v
 [MIR + BCU]          baml_compiler2_mir + baml_bcu
    |                 (CFG construction, escape/dispatch/inline optimization)
    |
    |  ← linking: multi-package (.bmeta, .bcu) → LinkedMirProgram
    v
 [MIR Linker]         baml_mir_linker (parallel bind, relocate, cross-package O2)
    |
    ├──> [Native Backend] baml_native_plan + baml_cranelift
    │                     (→ native object → baml_native_rt / bex2_* + std_*)
    └──> [WASM Backend]   baml_native_plan + baml_wasm
                          (→ WebAssembly module → bex2_wasm + std_*)
```

**Critical distinction:** Everything up to AST (parsing and syntax-tree → AST lowering) is about *producing* the AST. HIR and `baml_compiler2_hir_ty` are *query layers* that answer questions about the AST without rewriting it. MIR is the first full lowering into a machine-oriented control flow graph (`BcuModule`), which `baml_mir_linker` links into a `LinkedMirProgram` consumed by both execution backends (Cranelift native and WebAssembly).

---

## The Cardinal Rule: Upstream Over Downstream

When deciding where to implement a feature, always ask: **what is the earliest layer at which I can do this?**

| Situation | Rule |
|---|---|
| Adding a feature | Put it in the **highest** (earliest) layer possible. Most language features belong in the **standard library** or the **AST** layer. |
| Changing AST | Relatively forgiving — this is where structural desugaring lives. |
| Changing HIR | Discuss with someone working in HIR; preserve firewall and span-free invariants. |
| Changing `baml_type` / `baml_compiler2_hir_ty` | Discuss with someone working in the type system; align with `TYPE_SYSTEM.md`. |
| Changing MIR, BCU, or any backend (`cranelift`, `wasm`) | High N × M cost across optimizers, verifiers, and backends — require strong justification and review. |
| Adding a new layer | Requires explicit deliberation and architectural approval. |

Keeping downstream IRs (`BcuModule` / MIR) small and canonical minimizes N × M maintenance across MIR passes, Cranelift native codegen, and WebAssembly codegen.

---

## Layer-by-Layer Reference

### Parser (Lexer + Syntax Tree)

**Crates:** `baml_syntax` (token table, Logos lexer, node definitions, `FileTree` storage, `TreeIndex`), `baml_syntax_macros` (derives behind the node/union definitions), `baml_parser` (hand-written parser, identifier/folder naming rules in `names.rs`, and Salsa queries).

**Responsibility:** Grammar only. Answers *"is this syntactically valid BAML?"* without semantic decisions.

**What lives here:**
- One `TokenKind` enum that drives both the Logos lexer and downstream token matching.
- Typed node definitions: one Rust struct per construct (`FunctionDef`, `BinaryExpr`, …) and one `Any*` enum per choice point (`AnyExpr`, `AnyItem`, …), storing child token indices and node IDs in source order.
- Error-tolerant parsing: absent required children produce `Err(Missing)`, unplaceable tokens produce a `Bogus` variant in the enclosing `Any*` union, always paired with a `ParseError`.
- Late syntax checks that need no names or types (string escapes, directive placement, `test` outside `testset`, header comment placement, etc.).
- Path and folder-name validity rules (`baml_parser::names::why_refused`).

**What does NOT live here:** Name resolution, type information, or semantic validation.

The parser produces a **typed lossless syntax tree** (`baml_syntax::nodes::FileTree`): a canonical token array (trivia included, so source text is recoverable byte-for-byte) plus one arena per node type indexed by `Id<T>`. Comments and whitespace are never node fields; `///` doc comments and `//baml:` / `//rust:` directives *are* syntax attached to their declaration. The formatter (`baml_fmt`) prints `FileTree` directly.

**Key Salsa queries** (`baml_parser/src/queries.rs`, taking `&dyn salsa::Database`):
- `parse_typed(db, file) -> TypedParse<'_>` (internal tracked bundle)
- `typed_tree(db, file) -> Arc<FileTree>`
- `typed_parse_errors(db, file) -> Arc<[ParseError]>`
- `tree_index(db, file) -> Arc<TreeIndex>` (parent and token-owner links for IDE navigation)

---

### Macros

**Crate:** `baml_macros`

Macros (`macro function` and `#[...]`, BEP-10010) run before every other layer, on the text of the files. For each package, dependencies first, `baml_macros::expand` compiles a program from the macros and what they call, runs it on the annotated declarations, and puts the declarations it returns in the text in place of the old ones. Later layers see a macro only as a function that nobody can export.

**The same expansion runs everywhere; only a `Host` differs.** The host makes the program and gives it its requests:

| | The `baml` command and the editor (`baml_cli::macros`) | `reflect.Package.compile` (`baml_macros::dynamic`) |
|---|---|---|
| The program is | a native executable, as a package of its own in the cache of baml that depends on the package of the macros | a package like the one being compiled, loaded into the program that runs |
| It runs | in a process, in the folder of the package that uses the macro | in the program itself, native or WebAssembly |
| Macros of a package without source | do not exist | are in the compiled package, as functions that reflection does not list |

The compiler of a running program keeps nothing between two requests. So when a macro has to run, `expand` stops, and the answer to the request is that program (`MacroStep`). `Package.compile`, which is BAML, runs it and asks again with what it returned, until no macro is left. Each answer is stored under its program and its input, never by its position.

A macro can do what any program can, files and the network included, for as long as it needs: one that never ends hangs the check, as in Rust. The executable is cached, but its answers are not, so a macro runs again on every check. A macro that needs the Rust of its own package runs after all other macros of that package, since the Rust can use what those make.

Code is text in `ast` until a macro looks into it. Then the parser of the compiler answers with its tree (`baml_macros::tree`): directly in a running program, and otherwise by the command that started the program (both `ast._reply`).

A program that the command starts talks to it over its standard input and output. Before any BAML code runs, the runtime moves both to where only it has them (`bex2_runtime::macro_pipe`), so nothing that a macro prints or starts can get in between. A macro has an empty standard input, and what it prints goes to the standard error of the command. When the command ends, so does the program.

The input `SourceFile::text` is then not what the user wrote. `SourceFile::expansion` leads back: **whatever shows a place in a file to a person must use `SourceFile::written_text` and `SourceFile::written_range`.** `check_file` does that for diagnostics.

A database whose macros were not run (the editor's queries other than diagnostics) reports each `#[...]` as an error in the AST layer.

---

### AST (Abstract Syntax Tree)

**Crate:** `baml_compiler2_ast`

**Responsibility:** Pure structural lowering and desugaring from `FileTree` into semantically-oriented AST items (`Item`, `ExprBody`, `AstSourceMap`, `TypeExpr`, `LoweringDiagnostic`).

**What lives here:**
- **Exhaustive `FileTree` → AST lowering (`lower_tree/`):** Matching exhaustively over `Any*` unions so new syntax nodes are compile errors until lowered.
- **Template lowering (`lower_tree/templates.rs`):** Untyped/default backtick templates (`` `…` ``) and custom tagged templates (`` tag`…` ``) lower to `Expr::Template` (`TemplateTag::Default` / `TemplateTag::Custom`), preserving user spans while marking synthesized elaboration nodes synthetic in `AstSourceMap`.
- **Lambda expression bodies:** Lowered into the enclosing function's (or top-level `const`'s) `ExprBody` arena and referenced by `ExprId`.
- **Parameter defaults, auto-derived methods, and test registrars:** Parameter defaults (`FunctionDefaults`), synthesized `AutoDerive` methods, and per-file `TestInitializer` functions (`$init_test_<file>` / `$tests_<file>` via `lower_cst::synthesize_test_list_let`).
- **Control-flow & binding forms:** `Stmt::TypeBinding` (`let type T extends ... = ... else { ... }`), `Stmt::Defer`, `Stmt::While` / `Stmt::WhileLet` / `Stmt::For`, and `Let` with optional `else` branch.
- **Removed-item / migration diagnostics:** e.g. top-level `let` (`TopLevelLetIntroducer`) and legacy config blocks.

**What does NOT live here:** Salsa queries, name resolution, duplicate detection, or type knowledge.

---

### HIR (High-level Intermediate Representation)

**Crate:** `baml_compiler2_hir`

**Responsibility:** Names, scopes, item identities, and incremental firewall boundaries. Answers *"what are the names of things, what scopes exist, and where are items declared?"*

**What lives here:**
- **`file_ast(db, file)`:** Tracked wrapper invoking `baml_compiler2_ast::lower_tree::lower_file_with_stdlib` and attaching test-list synthesis when applicable.
- **Scope tree construction (`SemanticIndexBuilder` → `FileSemanticIndex`):** DFS pre-order scopes, local bindings, shadowing rules, and lambda capture analysis (name-only; direct vs. transitive capture and mutable-cell boxing are MIR concerns).
- **Span-free `ItemTree` + `TypeRef` arena:** Position-independent `LocalItemId`s (hashed from item name + collision index) with a parallel `ItemTreeSourceMap`, plus a flat span-free `TypeRefStore` replacing inline `ast::TypeExpr`.
- **Canonical firewall queries (`item_data`, `body`, `signature`, `body_type_refs`):**
  - Enumeration: `file_classes`, `file_functions`, `file_enums`, `file_interfaces`, `file_type_aliases`, `file_lets`, `file_impls`, `class_impls`
  - Span-free semantic data: `class_data`, `function_data`, `enum_data`, `interface_data`, `type_alias_data`, `let_data`, `impl_data`, `function_signature`, `elaborated_function_signature`, `function_body`, `let_body`, `function_parameter_defaults`
  - Parallel spans: `*_source_map` (`class_source_map`, `function_signature_source_map`, `function_body_source_map`, `let_body_source_map`, …)
  - Scope/owner links & per-body scopes: `scope_owner`, `function_scope`, `class_scope`, `method_owner`, `body_scope_tree` (span-free, body-relative `BodyScopeId`s)
  - Raw `file_item_tree`, `file_item_tree_source_map`, and `file_semantic_index` are `pub(crate)` so downstream compiler passes must go through the firewall queries; IDE and diagnostic consumers use the narrow span-bearing `ide::file_scope_map` view.
- **Namespace, folder, & package aggregation:** `folder_names`, `file_package`, `namespace_item_names`, `namespace_items`, `package_items`, `edge_table`, `visible_packages`, `world_roots`, `world_files`, `package_dependency_closure`, `program_order`, and `resolve`.

**What does NOT live here:** AST node rewriting or type checking.

---

### Type System (`baml_type` + `baml_compiler2_hir_ty`)

**Crates:**
- `baml_type` — Core type representations (`Ty`, `LoweringTy`, `RuntimeTy`, `CodegenTy`, `ConcreteTy`, `RealizedTy`, `ConcreteRealizedTy`), canonical normalization and μ-automaton minimization (`normalize`, `normalize/mu.rs`), equirecursive subtyping, unification (`unify`), call-layout matching (`call_layout`), and declaration cycle checking (`decl_cycles`).
- `baml_compiler2_hir_ty` — Salsa-tracked type checking, inference, interface resolution, coherence, `throws` inference, `inline` analysis, globals ordering, and package interface export.

**Responsibility:** Types, interfaces, `throws` sets, and semantic validation. Answers *"what is the type and thrown error set of every declaration and expression, and is the program well-typed?"*

**What lives here:**
- **Signature & type-reference lowering (`lower.rs`):** Lowers HIR `TypeRef`s into `baml_type::Ty`, checks generic bounds and declaration cycles (`package_decl_cycles`).
- **Per-body bidirectional type inference (`infer.rs`):**
  - `infer_body(db, owner)` dispatches to `infer_function_body`, `infer_let_body`, `infer_parameter_defaults`, `infer_class_tags`, and `infer_enum_tags`, returning `&InferenceResult<'db>`.
  - `checked_body(db, owner)` returns `Result<&CheckedInferenceResult<'db>, &UncheckedBody>`, guaranteeing that neither error diagnostics nor `Ty::Error` sentinels reach MIR/codegen.
- **Control-flow narrowing & exhaustiveness (`infer/`, `exhaustiveness.rs`):** Nullability/union narrowing, guard clauses, and match exhaustiveness with witness generation.
- **Interfaces, `implements ... for ...`, and coherence (`interfaces.rs`, `interfaces/impl_rules.rs`, `impls.rs`, `coherence.rs`, `method_resolution.rs`):** Method lookup, associated types, default impls, and orphan/overlap checks.
- **On-demand `throws` inference (`callable.rs`, `throw_facts.rs`):** `callable_throws` resolves each function's thrown error union (declared `throws` wins; omitted clauses infer from the body, iterating mutual recursion to fixpoint from `never` via `cycle_initial`), backed by per-file `file_throw_facts` and package-level `function_throw_sets`.
- **`inline function` analysis (`inline_analysis.rs`):** Validates `inline` targets, rejects recursion cycles among `inline` functions, propagates `uses_call_site`, and checks bare captures of call-site-sensitive `inline` functions.
- **Global variable typing & initialization order (`globals.rs`):** Type inference (`global_value_type`) and dependency/cycle analysis (`package_global_init_plan`) for top-level `const` bindings.
- **Package interface & resolution context (`package_interface.rs`):** Produces `BcuMeta` / `PackageInterface`, `interface_digest`, `rust_interface_digest`, and `PackageResolutionContext`.

**What does NOT live here:** Constructing new AST nodes or mutating syntax.

---

### MIR & BCU (`baml_compiler2_mir` + `baml_bcu`)

**Crates:**
- `baml_bcu` — Serializable compilation unit (`BcuModule`), package metadata (`BcuMeta`, `PackageInterface`), canonical MIR IR (`MirFunction`, `MirFunctionBody`, `BasicBlock`, `Statement`, `Terminator`, `MirFunctionKind`), deterministic ordering, and integrity-checked artifact encoding (`baml_artifact`).
- `baml_compiler2_mir` — AST + checked types → MIR lowering, `inline function` expansion, MIR optimization passes, escape analysis, dispatch resolution, and pretty-printing (`pretty.rs`).

**Responsibility:** First transformation after AST. Lowers human-oriented BAML bodies into a machine-oriented control flow graph (CFG) packaged per-package as a `BcuModule`.

**What lives here:**
- **Per-package MIR lowering (`bcu/lower.rs`, `lower.rs`):**
  - `lower_package_local(db, root, opt)` produces a validated `BcuModule` for a single package.
  - `lower_package(db, root, opt)` runs package-level inlining at `OptLevel::Two` on top of `lower_package_local`.
- **CFG construction:** Basic blocks (`BasicBlock`), terminators, exception unwind landings, `defer` lowering, and loop unification (all loop forms lower to basic-block loops).
- **Closure lowering:** Transitive capture analysis, mutable captured variable boxing into cells (`memory::CellId`), and deterministic synthetic lambda naming.
- **Builtin representation:** `MirFunctionKind::Bytecode(MirFunctionBody)` vs. `MirFunctionKind::Builtin { kind, native_key__vm_only, rust: Option<RustFnMeta> }`.
- **MIR optimization & verification (`optimize.rs`, `optimize/`, `escape.rs`, `dispatch/`):** Constant/value propagation, redundancy elimination, loop optimization, narrowing, scalar replacement, devirtualization, dispatch resolution, inlining, escape analysis (`escape_summary`), and post-optimization contract verification (`optimize::verify`).

**Readability:** `pretty.rs` renders human- and LLM-readable CFGs for debugging and snapshots. Maintain its clarity whenever modifying MIR.

---

### Linking & Backends (Cranelift Native, WebAssembly)

Compilation from checked packages is orchestrated by `baml_db::CheckedWorld` (`baml_db/src/program.rs`), which ensures errored worlds never reach MIR linking or code generation:

1. **MIR Linking (`baml_mir_linker::link`):**
   - Pure, Salsa-free parallel linker over per-package `(.bmeta, .bcu)` inputs.
   - Phase 1 (sequential): validates module integrity and `.bmeta` digests, binds dependency edges to `PackageIdx`, computes topological package `$init` order, and builds read-only canonical export maps.
   - Phase 2 (parallel via `rayon`): resolves every package's imports, relocates local tables, MIR bodies, and `implements` rules into global ID space, and concatenates into `LinkedMirProgram`.
   - Phase 3 (parallel via `rayon`): `optimize_with_options` performs cross-package coherence devirtualization, cross-package/closure inlining, and post-inline CFG cleanup (respecting `CompilerFlags::hot_swap`).
   - Also provides `link_dynamic` and `stub_bcu_from_meta` for compiling single dynamic packages against mounted interfaces (`reflect.Package.compile`).
2. **Shared Target Planning (`baml_native_plan`):**
   - Computes reachable roots (`reach.rs`), heap-op lowering plans (`heap_ops.rs`), GC safepoints (`safepoint.rs`), static metadata (`static_meta.rs`), symbol names, scion plans (`scion_plan.rs`), and the set of required Rust crates so unused `std_*` crates are dead-stripped.
3. **Native Backend (`baml_cranelift`, `baml_native_rt`, `baml_native_compiler`, `bex2_*`):**
   - `baml_cranelift` compiles `LinkedMirProgram` to a relocatable native object linked against `baml_native_rt`, the `bex2_*` runtime (`bex2_abi`, `bex2_runtime`, `bex2_heap`, `bex2_scheduler`, `bex2_async_io`, `bex2_boundary`, `bex2_embed`, …), and only the reachable `std_*` / user Rust crates.
   - Binaries that reach `reflect.Package.compile` optionally link `baml_native_compiler`, which registers runtime compile hooks in `baml_program_init` to emit relocatable native `bex2_abi::Scion`s in-process; ordinary native binaries carry 0 bytes of compiler code.
4. **WebAssembly Backend (`baml_wasm`, `baml_wasm_compiler`, `bex2_wasm`):**
   - `baml_wasm` compiles `LinkedMirProgram` into WebAssembly modules and site tables targeting `bex2_wasm`.
   - Dynamic `reflect.Package.compile` runs in the standalone `baml_wasm_compiler` (`compiler.wasm`) sidecar, producing `bex2_abi::Scion`s while keeping ordinary WASM apps free of compiler code.

---

## Query-Based Architecture (Salsa)

Compiler2 uses [Salsa](https://salsa-rs.github.io/salsa/) for incremental, demand-driven computation.

**Actual `Db` trait hierarchy:**

```
salsa::Database
  ├── baml_parser queries           (take &dyn salsa::Database directly; no separate Db trait)
  └── baml_compiler2_hir::Db        (source_roots, seeded stdlib/throw hooks, inline-MIR export hook)
        ├── baml_compiler2_hir_ty   (takes &dyn baml_compiler2_hir::Db directly; no separate Db trait)
        ├── baml_db::LocatedDb      (adds file/path lookups; implemented by ProjectDatabase)
        └── baml_compiler2_mir::Db  (adds compiler_flags and optional parallel_mir_db_handle)
```

`baml_db::ProjectDatabase` is the concrete Salsa database implementing `baml_compiler2_hir::Db`, `baml_db::LocatedDb`, and `baml_compiler2_mir::Db`. It owns `baml_base::SourceRootTable` and exposes `ProjectDiagnostics::collect` and `CheckedWorld` to the CLI, LSP, runtime, and tests.

---

## Packages, Source Roots, and Name Resolution

### Source Roots, Folder Namespaces, and Dependency Order

All source files live in `baml_base::SourceRoot`s registered in `SourceRootTable`, ordered by `SourceRootKind`:

```
Stdlib < Dependency < Workspace < Dynamic
```

Within every package, **every folder in `baml_src/` (and in `baml_std/<pkg>/`) is a namespace** (`baml_base::namespace::namespace_path`, validated by `baml_parser::names` and `baml_compiler2_hir::folder_names`). Folders prefixed with `_` stay in the parent namespace rather than creating a nested namespace.

Packages declare explicit dependencies (via `baml.toml` / `SourceRoot::dependencies`), forming an **acyclic DAG**. Language packages (`baml_base::LangPackage`) are resolved via `edge_table(db, root)` and `package_dependency_closure(db, root)`. Because stdlib and dependency packages are separate `SourceRoot`s (and stdlib interfaces/throw facts can be pre-seeded via `seeded_stdlib_interface` / `seeded_throw_facts`), editing workspace files does not recompute stdlib or untouched dependency packages.

### Name Resolution and `PackageInterface`

`path_head` decides which package a path starts in, and `LowerCtx` (`resolve_type`, `resolve_value`) reads the rest of it:

| Syntax | Resolution Strategy |
|---|---|
| `root.SomeName` | Look in the current package's root namespace |
| `SomeName` (unqualified) | Look in the current local scope, then in the namespace that the file is in |
| `some_package.SomeName` | Look in the package that the edge names: its interface, when it is served from one |

Every package exports a `baml_bcu::PackageInterface` (wrapped in `BcuMeta`) listing its exported types, functions, values (globals), impls, inline MIR (when applicable), and re-exports. Cross-package type checking reads external packages through their `PackageInterface` rather than reaching into their internal ASTs.

---

## Scopes

Scopes are built in HIR (`baml_compiler2_hir::scope`) because scope boundaries and lexical bindings are co-determined during semantic indexing.

### `ScopeKind` Hierarchy

```
Project
  └─ Package
      └─ Namespace (nested folders; may span multiple files)
          └─ File
              └─ Top-level items: Function, Class, Enum, TypeAlias, Let
                  └─ Block (curly-brace blocks with local let bindings)
                      ├─ Lambda
                      ├─ MatchArm (pattern bindings visible to arm body and guard)
                      └─ CatchClause → CatchArm
```

`ScopeId<'db>` is a Salsa tracked struct pairing a `SourceFile` with a DFS pre-order `FileScopeId`. Item scopes record their `ItemScopeOwner` (`Function`, `Class`, `Enum`, `Interface`, `TypeAlias`, `Let`, `Impl`), enabling O(1) lookups via `scope_owner` and `function_scope`/`class_scope`/etc.

Shadowing rules are scope-kind-dependent (for example, a match arm binding may shadow an enclosing parameter, whereas duplicate parameters in the same signature are rejected).

---

## Syntax-to-AST Lowering: Key Patterns

### Lambda Expression Bodies

A lambda's body is lowered into the **enclosing function's** (or top-level `const`'s) `ExprBody`, and the lambda holds an `ExprId` pointing to its root expression — one arena per body owner, never one per lambda.

Lambdas still receive their own `ScopeKind::Lambda` scope for lexical scoping and HIR capture analysis. Because scopes and arenas are orthogonal:
- File-level maps key on `ExprMetadataKey` (`ExprMetadataScope` + `ExprId`), since `ExprId` is unique only within its owning `ExprBody`.
- Analyses that must not attribute a lambda's behaviour to its enclosing definer (such as `throws` inference and call-graph metrics) traverse via `ExprBody::reachable_excluding_lambdas` rather than scanning the arena flatly.

### Templates, Auto-Derived Methods, and Test Registration

- **Templates (`Expr::Template`):** Backtick templates preserve their segment structure (`Text`, `Interp`, `For`, `If`) in AST alongside their elaborated expression (`TemplateTag::Default`) or custom tag expression + synthetic body (`TemplateTag::Custom`), with synthetic nodes marked in `AstSourceMap` so IDE features (such as inlay hints) ignore compiler-generated temporaries.
- **Auto-derived methods (`FunctionOrigin::AutoDerive`):** Synthesized methods on user declarations flow through HIR → type checking → MIR like regular methods while remaining distinguishable from user-written code.
- **Test registration (`FunctionOrigin::TestInitializer`):** Top-level `test`/`testset` blocks in a file lower into a synthesized per-file registrar function (`$init_test_<file>`) and global (`$tests_<file>`), assembled in `baml_compiler2_hir::file_ast` so test discovery uses the same compilation pipeline as ordinary code.

---

## Global Variables and Initialization Order

A top-level `const` declares a **global variable**: `const NAME = value;` or `const NAME: Type = value;` at file scope. A top-level `let` is a diagnostic error (`TopLevelLetIntroducer`), though it still lowers as the global it names so readers resolve without cascading errors.

### Semantics

- **One name, optionally annotated.** Destructuring, `_`, alias chains, and `const … else` are rejected at file scope (`InvalidTopLevelLet`). If annotated, the initializer is checked against the annotation; otherwise its type is inferred and widened (`baml_compiler2_hir_ty::globals::global_value_type`).
- **Scoping.** Globals live in the value namespace of their file's namespace alongside functions (`E0011` on duplicate). Bare names resolve in the file's namespace; cross-namespace/package references use `root.ns.NAME` or `dep.ns.NAME`. Locals and parameters shadow globals, type statics and enum variants win over a global root, and `root` cannot name a global (`E0176`).
- **Immutable binding, shared contents.** `$init` writes each global once; reassigning the binding is rejected (`E0179`), while heap values held by a global are shared across calls in the runtime.
- **Evaluated once at startup.** Initializers run in the package's `$init`. `return` (`E0180`) is refused where the initializer is written; an uncaught throw produces a warning (`E0183`).

### Initialization Order

1. **Across packages:** `baml_mir_linker` computes topological package initialization order (`LinkedMirProgram::init_order`), and startup (`baml_program_init` on native / `__baml_program_init` on WASM) runs each reachable package's `$init` in that order before any user entry point executes.
2. **Within a package (`baml_compiler2_hir_ty::globals`):** Follows Go's initialization rule (`package_global_init_plan`). A global depends on another in the same package when its initializer refers to it (directly, inside a lambda, or transitively through a called function/method/default). Dependencies come from inference's resolution tables (`InferenceResult::path_resolutions` and member resolutions), never raw spellings. Independent globals run in deterministic source order (file path, then position); cycles report `E0181` once at the cycle's first global.
3. **Lowering & runtime behavior:** Each global lowers to a `FuncKey::GlobalInit(GlobalId)` initializer ordered in `BcuModule::global_init_order`. Dynamic reads through indirect calls (virtual dispatch or function values) cannot be ordered statically and are caught at runtime if an uninitialized global slot is read during `$init`.

### Across Packages and Reflection

`PackageInterface::values` exports globals with their types so dependent packages read `dep.NAME` from the defining package's initialized slot. `reflect.Package.globals()`, `get_global<T>`, and `find_global<T>` inspect package globals at runtime.

---

## The Type System: Key Concepts

### The `baml_type` Type Family

`baml_type/src/family.rs` defines a single canonical type enum `Ty<N>` with axis-restricted views enforced by the Rust type system (see `baml_type/src/lib.rs`):

- `Ty<N>` — Full compiler type (primitives, `Bigint`, `Uint8Array`, `Media`, `Literal(Literal, Freshness)`, `Class`, `Interface`, `Enum`, `EnumVariant`, `List`, `Map`, `Union`, `Function` with `throws`, `Future`, `Type`, `Resource`, `PromptAst`, `TypeAlias`, `TypeVar`, `AssociatedTypeProjection`, `Unknown`, `Never`, `Error`, `Infer`, `TypeArgRef`, and live inference variables).
- `LoweringTy<N>` — Output of type-expression lowering (admits syntactic `_` holes as `Infer`, no live inference-table variables).
- `RuntimeTy<N>` — Checked runtime-facing deep subset: statically excludes `Ty::Error`, `Ty::Infer`, and live inference variables. Used by MIR and `CheckedInferenceResult`.
- `CodegenTy` — Public API / SDK codegen subset preserving aliases, generic type variables, and associated-type projections (`T.Item`), while excluding compiler-only inference states.
- `ConcreteTy`, `RealizedTy`, `ConcreteRealizedTy` — Narrower views excluding abstract types and/or type variables.
- Canonical normalized forms (`baml_type::normalize` + `normalize/mu.rs`) — Automaton-minimized, equirecursive canonical representation used for structural subtyping and disjointness.

### Freshness and Widening

Borrowed from TypeScript:
- A literal expression (e.g. `42`, `"hello"`) starts as **fresh** (`Ty::Literal(lit, Freshness::Fresh)`).
- When bound without a literal expectation (`let x = 42`), a fresh literal **widens** to its base primitive (`int`, `string`, `bool`).
- When checked against an explicit literal or union-of-literals type (`let x: 42 = 42`), the literal remains un-widened (`Freshness::Regular`).

### `Unknown`, `Error`, and `Infer`

| Variant | Meaning |
|---|---|
| `Ty::Unknown` | The **top type** (`unknown`), `T <: unknown` for all `T`. Valid in user code. |
| `Ty::Error` | Error-recovery sentinel after a diagnostic has been reported, suppressing cascading errors. Compiler-only — rejected at the `RuntimeTy` boundary and by `checked_body`. |
| `Ty::Infer` / inference vars | Syntactic inference hole (`_`) or live unification variable. Compiler-only — must be resolved or reported before finalizing a body. |

**Invariant:** `checked_body` refuses any body with error diagnostics or surviving `Ty::Error` sentinels before MIR lowering. Every `unknown` appearing in MIR of a clean program is a genuine `unknown` type (or a deliberate erasure at a runtime boundary), never a leaked checker error.

### Bidirectional Type Checking and Narrowing

`baml_compiler2_hir_ty/src/infer.rs` implements bidirectional type checking:
- **Synthesis (bottom-up):** Computes a type from expression structure alone (literals, locals, field access, unannotated `let` initializers).
- **Checking (top-down / contextual typing):** Propagates an expected type into `let x: T = init`, `return expr`, concrete function arguments, array/map/object literals, and lambdas.

**Control-flow narrowing** (`infer/`) tracks type refinements across `x != null`, `x == null`, `instanceof`, `match` arms, `!expr`, truthiness checks, and diverging guard clauses (e.g. `if (x == null) { return; }` narrows `x` for the remainder of the block).

`null` is the single unit type in BAML (`void` is a source spelling of `null`, not a distinct type).

### Unions and Optionality

- Unions are stored as `Ty::Union(Box<[Ty<N>]>)`.
- **There is no separate `Ty::Optional` variant in `baml_type::Ty`.** Source-level `T?` (`TypeRefKind::Optional`) lowers directly into a union containing `Ty::Null` (`T | null`).
- Subtyping normalizes both sides (`baml_type::normalize`), where `T <: Union(A, B)` if `T` is a subtype of any member, `Union(A, B) <: U` if every member is a subtype of `U`, `never` is bottom, `unknown` is top, enum variants are subtypes of their enum, and function types are contravariant in parameters and covariant in return/`throws` types. Concrete primitives (`int`, `float`, etc.) have no implicit subtyping between them (see `TYPE_SYSTEM.md`).
- Match exhaustiveness (`baml_compiler2_hir_ty/src/exhaustiveness.rs`) decomposes scrutinee types (booleans, enums, literals, classes, unions, `null`) and reports missing patterns with concrete witnesses.

### Recursive Types

- **HIR:** Type aliases store span-free `TypeRef`s without expanding cycles.
- **Cycle checking (`baml_type::decl_cycles`, invoked by `package_decl_cycles`):**
  - Uses Tarjan SCCs plus structural/productivity checks.
  - Non-generic alias cycles are valid when guarded by a productive constructor (e.g. `List`, `Map`, `Class`, `Function`); unguarded cycles (`type A = A`, `type A = A?`, `type A = A | string`) and cyclic generic aliases are rejected.
  - Class cycles are rejected when fields form a cycle not guarded by optionality or containers.
- **Equirecursive canonicalization & subtyping (`baml_type::normalize` + `normalize/mu.rs`):** Recursive types are canonicalized via a term-graph automaton (build → ε-closure → Moore partition refinement) into contractive μ-bound forms, and subtype/disjointness checks unfold μ-binders on demand with co-inductive assumption sets so cyclic checks always terminate without explicit fold/unfold coercions in user code.

### Interfaces, Implementations, `throws`, and `inline`

- **Interfaces & Coherence (`interfaces.rs`, `impls.rs`, `coherence.rs`):** Supports `interface` declarations (required/default methods, fields, associated types, `requires` super-interfaces) and `implements Interface for Type` blocks, with orphan and overlap coherence checking and `default.method(...)` delegation.
- **Static `throws` Inference (`callable.rs`, `throw_facts.rs`):** Computes per-function thrown error unions (`throws E` / `throws never`) on demand via `callable_throws`, with mutual recursion solved to a fixpoint from `never`. (Side-effect tag tracking such as `//baml:effects` has been removed.)
- **`inline function` Analysis (`inline_analysis.rs`):** Validates `inline` placement, forbids `inline` recursion cycles, tracks automatic `uses_call_site` propagation, and supports cross-package inlining via `BcuMeta::inline_mir`.

---

## Loop Representation and Diagnostic Preservation

BAML has four source-level loop forms: `while`, `while let`, C-style `for (init; cond; step)`, and iterator `for (let x in col)`.

In `baml_compiler2_ast::Stmt`:
- `Stmt::While { condition, body, after, origin: LoopOrigin }` represents both `while` (`LoopOrigin::While`, `after: None`) and C-style `for` (`LoopOrigin::For { init }`, `after: Some(step)`), preserving the loop origin so diagnostics and control-flow analysis report accurate source-level errors.
- `Stmt::WhileLet { pattern, scrutinee, body }` and `Stmt::For { binding, collection, body }` remain distinct AST statements so pattern/iterable type errors point directly to user-written syntax rather than synthesized temporaries.

MIR lowers all loop forms uniformly into basic-block CFG loops after type checking and diagnostics are complete.

**General principle:** Before desugaring any construct in AST, check whether type/semantic diagnostics would end up pointing at synthesized nodes the user never wrote. If so, keep distinct AST variants and unify in MIR.

---

## Span Preservation and Rules for Adding Spans

1. **Preserve real spans during AST lowering:** Every synthesized AST node (desugared loops, elaborated templates, etc.) must carry the source span of the syntax construct it originated from. Never invent dummy spans.
2. **Never put spans inside `PartialEq`-compared Salsa query outputs.** Salsa only updates a memoized value when `new != old`:
   - If a span participates in `PartialEq`, any whitespace/comment edit breaks early cutoff for all downstream queries.
   - If a span is ignored by `PartialEq`, Salsa keeps the old memo and serves stale spans forever.
3. **Follow the split-query pattern:**
   - Semantic query results (`*_data`, `function_signature`, `function_body`, `TypeRefStore`, `item_tree::Attribute`) must be **span-free**.
   - Spans live in parallel `*_source_map` queries (`class_source_map`, `function_signature_source_map`, `function_body_source_map`, …) keyed by the same `*Loc` / ID, read only when rendering diagnostics or IDE positions.
   - Inline spans are only safe inside the coarse `#[salsa::tracked(no_eq)]` `file_semantic_index` query, which always recomputes on file changes and is fronted by the span-free firewall queries.

---

## Mutability

BAML supports mutable local variables (`let x = ...; x = newValue;`, compound assignments `+=`, `-=`, …) and in-place container/object mutation (`.push()`, field assignment). MIR models these with `Assign` / `AssignOp` statements and typed heap ops (`InlineHeapOp` / `InPlaceMut`), wrapping mutable variables captured by closures in `CellId` indirection cells so inner and outer scopes observe the same mutation. Top-level `const` bindings cannot be reassigned, though heap objects they point to remain mutable.

---

## Salsa Early Cutoff: How Edits Stay Local

Salsa's **early cutoff** stops invalidation propagation whenever a re-executed tracked query returns a value equal (`PartialEq`) to its previous memo.

### How the Firewall Works

1. `file_semantic_index(db, file)` is `pub(crate)` and marked `no_eq`: it always reports changed on any edit to `file`, keeping its spans fresh.
2. Fine-grained **firewall queries** in `baml_compiler2_hir::{item_data, body, body_scope_tree, body_type_refs, signature, namespace}` sit in front of it:
   - **Enumeration:** `file_classes`, `file_functions`, `file_symbol_items`, … return interned `*Loc` handles backed by position-independent `LocalItemId`s (hashed from item name + collision index, not byte offset).
   - **Semantic data:** `class_data`, `function_data`, `function_signature`, `function_body`, `let_body`, `body_scope_tree`, `namespace_items` (including span-free `NameConflict` entries), … return **span-free** values compared by `PartialEq`.
   - **Spans:** `*_source_map` queries and `ide::file_scope_map` return spans separately and are only queried by diagnostics/IDE features.
3. Editing a function body leaves `function_signature` and sibling items unchanged, so untouched sibling functions in the same file (`hir_ty_same_file_sibling_edit_only_reinfers_edited_function`, `check_file_comment_and_sibling_edits_preserve_untouched_functions`) and callers in other files (`hir_ty_body_edit_with_stable_signature_does_not_reinfer_callers`) do **not** re-run `infer_function_body`.
4. Cosmetic edits (comments/whitespace) leave `body_scope_tree` and `namespace_items` (even with active duplicate-name conflicts) unchanged, skipping re-inference and `package_items` recomputation (`hir_ty_same_file_comment_edit_skips_inference`, `duplicate_name_comment_edit_skips_package_items`).
5. Editing one file does not re-parse or re-infer untouched files (`hir_ty_editing_one_file_preserves_other_files_inference`).

---

## The Standard Library

**Crates:** `baml_builtins2` (BAML sources in `baml_std/`), `std_*` (`std_core`, `std_http`, `std_fs`, `std_json`, `std_crypto`, `std_regex`, `std_sap`, `std_time`, …).

The standard library is organized into **16 stdlib packages** (`baml_builtins2::STDLIB_PACKAGE_NAMES`):
`baml`, `reflect`, `trace`, `sap`, `testing`, `assert`, `log`, `ai`, `openai`, `anthropic`, `typesafeai`, `google`, `aws`, `vercel`, `claude_code`, and `codex`.

### Compiler Path

All `.baml` files and `baml.toml` manifests under `baml_builtins2/baml_std/` are embedded at compile time via `include_str!` (`baml_builtins2::ALL`, `MANIFESTS`) and loaded into `SourceRootTable` as `SourceRootKind::Stdlib` roots. They flow through the normal compiler pipeline (with optional pre-seeded stdlib interfaces and throw facts for fast startup).

### Runtime Path & Implementation Tiers

See [`crates/baml_builtins2/STDLIB_RUBRIC.md`](crates/baml_builtins2/STDLIB_RUBRIC.md) for the full decision rubric. Standard library functions use one of four tiers (prefer the lowest tier that fits):

1. **Tier 1 — Pure BAML (default):** Written directly in `.baml` files; automatically gets inlining, MIR optimization, and zero backend work.
2. **Tier 2 — `builtin function`:** Call-site compiler intrinsics needing lexical/call-site metadata (e.g. `log.*`, `baml.spawn.__spawn`, `reflect.Package.current`).
3. **Tier 3 — `//baml:trust_me_bro`:** Inline MIR scalar ops (`UnaryOp`) or typed heap/scheduler ops (`InlineHeapOp`, `FallibleHeapOp`, `SuspendHeapOp`) reserved for 1:1 CPU instructions, raw heap layouts, and Tokio-free scheduler primitives.
4. **Tier 4 — `rust function` / `rust "<crate>" function` (and `rust class`):** The default for native OS/IO, math, parsers, codecs, crypto, regex, `reflect.*`, `trace.*`, and `sap.*`, implemented in modular `std_*` crates and linked selectively per reachability in native and WebAssembly builds so unused stdlib crates are dead-stripped.

**For agents:** Prefer adding user-facing types and helpers to the standard library (in appropriate sub-namespaces like `baml.http` or `ai.*`) rather than adding compiler-internal types or MIR instructions.

---

## Testing and Debugging Infrastructure

**Crate:** `baml_tests` (see [`crates/baml_tests/README.md`](crates/baml_tests/README.md) for full details).

### Test Suites

1. **Clean single-compile corpus (`baml_tests/baml_src/`):**
   - `<name>/` namespaces contain executable `test`/`testset` suites run via `baml test` (`cargo nextest run -p baml_cli --test baml_corpus`), with selected suites also executed on Cranelift and WebAssembly via `tests/common/corpus_suites.rs`.
   - `fixtures/<name>/` namespaces are compile-only compiler-phase fixtures checked and MIR-linked in one pass by `baml_tests/src/corpus.rs` (zero compile errors required; every file also passes formatter idempotency).
   - Textual goldens (`hir.snap`, `mir.snap`, `<stem>.fmt.snap`) are deliberately sparse and governed by `baml_tests/src/corpus_snapshot_policy.rs`; nonempty warning groups are snapshotted exhaustively.
2. **Native & WebAssembly E2E suites (`baml_tests/native_baml_src/`, `baml_tests/tests/`):**
   - `tests/cranelift_e2e.rs` and `tests/wasm_e2e.rs` compile and run BAML suites through both native Cranelift and WebAssembly backends.
   - Additional integration tests cover `.bmeta`/`.bcu` artifact determinism (`artifact_determinism.rs`), `std_*` codegen sync (`native_codegen_e2e.rs`), package interfaces (`hir_ty_package_interface.rs`), `inline` functions (`bep_105_inline_functions.rs`), and default impls (`default_impls.rs`).
3. **Failing-tier isolated projects (`baml_tests/projects/{broken_syntax,diagnostic_errors}/`):**
   - Projects expected to fail parsing (`broken_syntax/`) or semantic checking (`diagnostic_errors/`); `baml_tests/build.rs` generates an isolated test module per project directory automatically.
4. **Type-system spec fixtures (`baml_tests/src/type_spec/fixtures/`):**
   - Caret-annotated type and diagnostic expectation fixtures (`//^ ty`).
5. **Incremental cutoff tests (`baml_tests/src/incremental/scenarios.rs`):**
   - Wrap `ProjectDatabase` with a Salsa event log (`IncrementalTestDb`) and assert exact query execution counts (`assert_executed` / `assert_not_executed`) for firewall cutoffs, cross-file isolation, and body-only edits.

### Common Commands

```bash
# Run compiler and integration test suite
cargo nextest run -p baml_tests

# Run only the corpus snapshots, formatter, and policy checks
cargo nextest run -p baml_tests --lib -E 'test(/^corpus::/)'

# Update snapshots
cargo insta test --test-runner=nextest --accept -p baml_tests

# Run the BAML runtime corpus via the CLI
cargo nextest run -p baml_cli --test baml_corpus
```

---

## Decision Framework Summary

When implementing a new feature, ask in order:

1. **Can it live in the standard library (pure BAML or `rust function`)?** → `baml_builtins2/baml_std/` (+ `std_*` crate if native).
2. **Does it change the grammar?** → `baml_syntax` + `baml_parser` (token table, node defs, grammar).
3. **Is it a syntactic form that desugars structurally?** → `baml_compiler2_ast` (preserving spans and diagnostic quality).
4. **Does it introduce new names, scopes, or item metadata?** → `baml_compiler2_hir` (keeping firewall data span-free).
5. **Does it affect type checking, narrowing, interfaces, `throws`, or `inline`?** → `baml_type` / `baml_compiler2_hir_ty`.
6. **Does it require new control-flow or runtime semantics?** → `baml_compiler2_mir` + `baml_bcu` (requires updating optimizers, linker, and both backends).
7. **Does it change machine/WASM codegen?** → `baml_native_plan`, `baml_cranelift`, and/or `baml_wasm` (rare; verify parity across native and WebAssembly).

When briefing engineers or coding agents, name the exact target layer and crate(s) up front.

---

## Quick Reference: Layer Properties

| Layer | Crate(s) | Transforms Data? | Key Salsa Queries | Constructs New AST Nodes? |
|---|---|---|---|---|
| Parser | `baml_syntax`, `baml_syntax_macros`, `baml_parser` | Yes (text → `FileTree`) | `typed_tree`, `typed_parse_errors`, `tree_index` | Yes (`FileTree`) |
| AST | `baml_compiler2_ast` | Yes (`FileTree` → AST) | None (pure lowering; called by `file_ast`) | Yes |
| HIR | `baml_compiler2_hir` | No (indexes & fronts AST) | `file_ast`, `file_semantic_index`, `item_data::*`, `function_body`, `namespace_items`, `package_items` | No |
| Type System | `baml_type`, `baml_compiler2_hir_ty` | No (annotates & validates) | `infer_body`, `checked_body`, `callable_throws`, `package_interface`, `package_decl_cycles` | No |
| MIR & BCU | `baml_compiler2_mir`, `baml_bcu` | Yes (AST + types → `BcuModule` CFG) | `lower_package_local`, `lower_package`, `escape_summary`, `resolved_aliases_for_package` | Yes (MIR CFG) |
| Linking | `baml_mir_linker` | Yes (`(.bmeta, .bcu)` → `LinkedMirProgram`) | None (Salsa-free parallel linker & O2 optimizer) | Yes |
| Backends | `baml_native_plan`, `baml_cranelift`, `baml_wasm` | Yes (`LinkedMirProgram` → native object / WASM) | None (consumes `LinkedMirProgram` / dynamic scion plan) | Yes (target code) |

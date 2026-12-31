# compiler2: Architecture Reference

> **Audience:** All engineers on the BAML team and coding agents operating in the `baml_language/` workspace.
>
> **Purpose:** This document explains the design, pipeline stages, invariants, and decision framework of the compiler2 system. It is the authoritative reference for understanding where new features should be implemented, what each layer is responsible for, and why specific boundaries exist.

---

## Table of Contents

1. [Pipeline Overview](#pipeline-overview)
2. [The Cardinal Rule: Upstream Over Downstream](#the-cardinal-rule-upstream-over-downstream)
3. [Layer-by-Layer Reference](#layer-by-layer-reference)
   - [Parser (Lexer + Syntax Tree)](#parser-lexer--syntax-tree)
   - [Macros](#macros)
   - [AST (Abstract Syntax Tree)](#ast-abstract-syntax-tree)
   - [HIR (High-level Intermediate Representation)](#hir-high-level-intermediate-representation)
   - [TIR (Typed Intermediate Representation)](#tir-typed-intermediate-representation)
   - [MIR (Mid-level Intermediate Representation)](#mir-mid-level-intermediate-representation)
   - [Emit (Bytecode Generation)](#emit-bytecode-generation)
4. [Query-Based Architecture (Salsa)](#query-based-architecture-salsa)
5. [Packages and Name Resolution](#packages-and-name-resolution)
6. [Scopes](#scopes)
7. [Syntax-to-AST Desugaring: Detailed Examples](#syntax-to-ast-desugaring-detailed-examples)
   - [Companion Functions](#companion-functions)
   - [Lambda Expression Bodies](#lambda-expression-bodies)
8. [Global Let Bindings and Initialization Order](#global-let-bindings-and-initialization-order)
9. [The Type System: Key Concepts](#the-type-system-key-concepts)
   - [Freshness and Widening](#freshness-and-widening)
   - [Unknown, Missing, and Error Types](#unknown-missing-and-error-types)
10. [Loop Desugaring and Diagnostic Preservation](#loop-desugaring-and-diagnostic-preservation)
11. [Span Preservation](#span-preservation)
12. [The Standard Library](#the-standard-library)
13. [Debugging and Snapshot Tests](#debugging-and-snapshot-tests)
14. [Rules for Adding Spans to Data Structures](#rules-for-adding-spans-to-data-structures)
15. [Mutability](#mutability)
16. [Bidirectional Type Checking](#bidirectional-type-checking)
17. [Unions in Type Checking](#unions-in-type-checking)
18. [Recursive Types](#recursive-types)
19. [Salsa Early Cutoff: How Edits Stay Local](#salsa-early-cutoff-how-edits-stay-local)
20. [The Standard Library: Dual Pipeline](#the-standard-library-dual-pipeline)
21. [Testing Infrastructure: Phases and Incrementality](#testing-infrastructure-phases-and-incrementality)
22. [Decision Framework Summary](#decision-framework-summary)

---

## Pipeline Overview

The compiler2 pipeline processes BAML source through a series of representations. There are exactly **three transformations** that produce new data structures, and several **query layers** that answer questions about those structures without transforming them:

```
Source Text
    |
    v
 [Lexer] ──> Tokens
    |
    v
 [Parser] ──> Syntax tree (typed, lossless)
    |
    |  ← transformation: syntax tree → AST
    v
  AST (Abstract Syntax Tree)
    |
    |  ← query layer (no transformation)
    v
  HIR (names, scopes)
    |
    |  ← query layer (no transformation)
    v
  TIR (types)
    |
    |  ← transformation: AST → MIR
    v
  MIR (control flow graph)
    |
    |  ← transformation: MIR → bytecode
    v
  Emit (bytecode for BexVM)
```

**Critical distinction:** The stages above the AST (Parser, syntax-tree→AST lowering) are about *producing* the AST. The stages below it (HIR, TIR) are about *answering questions* about the AST. They do not produce new syntax trees. The MIR is the second transformation — it converts human-friendly BAML into a machine-friendly control flow graph. The Emit stage is the third transformation — it compiles MIR to bytecode.

This is fundamentally different from the compiler1 architecture, which was a strict linear pipeline where each layer copied and enriched the previous layer's data. In compiler2, each layer is a **query on top of the AST** (at least until MIR), which gives us Salsa-powered incremental compilation for free.

---

## The Cardinal Rule: Upstream Over Downstream

When deciding where to implement a feature, always ask: **what is the earliest layer at which I can do this?**

| Situation | Rule |
|---|---|
| Adding a feature | Put it in the **highest** (earliest) layer possible. Most features belong in the **AST** layer. |
| Changing AST | Relatively forgiving — this is where most work happens. |
| Changing HIR | Discuss with at least one person who works in HIR. |
| Changing TIR | Discuss with at least one person who works in TIR. |
| Changing MIR or Emit | Discuss with at least two people. You are almost certainly making a mistake unless you have a very specific reason. |
| Adding a new layer | Requires explicit approval from the tech lead and a senior contributor. No new layers without significant deliberation. |

**The lower you go, the more scrutiny is required.** Changes to downstream layers cascade into every code path on the team's surface area. Keeping boundaries clean means fewer bugs and fewer accidental coupling problems.

---

## Layer-by-Layer Reference

### Parser (Lexer + Syntax Tree)

**Crate:** `baml_syntax` (token table, lexer, node definitions, tree storage), `baml_syntax_macros` (the derives behind them), `baml_parser` (the hand-written parser and its Salsa queries)

**Responsibility:** Grammar only. The parser answers the question *"is this syntactically valid BAML?"* It knows about keywords, punctuation, delimiters, and the structural grammar of the language. It makes no semantic decisions.

**What lives here:**
- The token table: one `TokenKind` enum that is both the Logos lexer and the vocabulary every other layer names tokens by
- Node definitions: one Rust struct per construct (`FunctionDef`, `BinaryExpr`, …) and one `Any*` enum per choice point (`AnyExpr`, `AnyItem`, …); a node's fields are its children, in source order
- Grammar rules for all syntactic constructs, including the structure of backtick templates and the distinction between LLM function bodies and expression bodies
- Error-tolerant parsing: a required child that is absent is `Err(Missing)`, text the grammar cannot place is a `Bogus` variant of the enclosing `Any*` union, and both always come with a diagnostic
- Late syntax checks that need no names or types (string escapes, directive placement, `test` outside a `testset`)

**What does NOT live here:**
- Any understanding of what names mean
- Any understanding of types
- Any semantic validation

The parser produces a **typed syntax tree** (`baml_syntax::FileTree`): the canonical token array (trivia included, so the text is recoverable byte for byte) plus one arena per node type, indexed by `Id<T>`. Nodes hold token indices and child ids, never text; comments and whitespace are never node fields. `///` doc lines and `//baml:` directives *are* syntax, owned by the declaration they precede. In an error-free parse every token is owned by exactly one node and no `Missing`/`Bogus` exists. The formatter prints this tree directly.

**Key Salsa queries:** `typed_tree(db, file) -> Arc<FileTree>`, `typed_parse_errors(db, file) -> Arc<[ParseError]>`; `tree_index(db, file)` adds parent and token-owner links for IDE navigation.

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

**Responsibility:** Desugaring. The AST takes the syntax tree and produces a well-formed, semantically-oriented tree. This is where most features live.

**What lives here:**
- **Companion function expansion** — LLM functions are expanded into the base function plus generated companions (`@spec`, `@render_prompt`, `@build_request`, `@parse`, `@stream`).
- **Lambda expression bodies** — A lambda's body is lowered into the enclosing function's arena and referenced by `ExprId`; the lambda gets its own scope, not its own arena.
- **LLM function normalization** — There is no concept of "LLM function" downstream. LLM functions become regular functions with declarative metadata attached.
- **Type expression lowering** — Source-level type syntax is converted to `TypeExpr` nodes.
- **Config item lowering** — The parser preserves removed configuration items so lowering can report migration diagnostics.

**What does NOT live here:**
- Anything that requires knowing the *name* of something (that's HIR).
- Anything that requires knowing the *type* of something (that's TIR).
- Anything that requires knowing whether something is a class, enum, or alias (that's TIR).

A single LLM function can lower to the function and its generated companions. The AST is the final syntactic form of the program.

**The AST is a pure structural lowering.** It uses no Salsa queries. It does not validate names or detect duplicates. It simply converts syntax-tree shapes into AST shapes, matching exhaustively over the `Any*` unions so a new node kind is a compile error until it is lowered.

---

### HIR (High-level Intermediate Representation)

**Crate:** `baml_compiler2_hir`

**Responsibility:** Names and scopes. The HIR's sole job is to answer the question *"what are the names of things, and where are they declared?"*

**What lives here:**
- **Scope tree construction** — Every block of code gets a scope. Scopes are allocated in DFS pre-order and form a tree.
- **Name resolution** — Given a name at a position, the HIR walks up the scope tree to find where that name was declared.
- **Duplicate name detection** — Names are checked for conflicts within their scope.
- **Shadowing rules** — The HIR decides where shadowing is allowed (e.g., a match arm variable may shadow a function parameter).
- **Lambda capture analysis** — Which variables a lambda captures is determined here. You don't need to know the type to know *what* is captured, only what names are in scope.
- **Package and namespace aggregation** — Cross-file symbol merging happens here.
- **Item tree + type-reference arena** — A span-free `ItemTree` (items keyed by position-independent `LocalItemId`) with a parallel `ItemTreeSourceMap`, plus a flat span-free `TypeRef` arena that replaces inline `ast::TypeExpr`. `ItemTreeBuilder` constructs both together and records the item↔scope and method→owner indices. This is the substrate the firewall queries front.
- **The canonical item layer** — the per-item **firewall queries** (`item_data`: enumeration + `*_data` + `*_source_map`) that front the item tree. Downstream layers read items **only** through them: `file_item_tree` is `pub(crate)`, so no downstream crate can reach the raw tree (see [Salsa Early Cutoff](#salsa-early-cutoff-how-edits-stay-local)).

**What does NOT live here:**
- Node transformations. The HIR should NOT construct new AST nodes. If you find yourself doing that, the work belongs in the AST layer.
- Type information of any kind. If you need to know whether something is a class or an enum, that is a downstream concern.

**Key design decision — Lambda captures:** Captures are determined in HIR because you only need name information, not type information, to decide what is captured. The HIR records that a lambda captures variable `a` from the enclosing scope. It does *not* determine whether `a` is a direct capture or a transitive capture — that distinction only matters for the MIR (which builds the control flow graph and needs to understand transitive dependencies). The concept of a "cell" (an indirection pointer for mutable captured variables) also does NOT belong in HIR or TIR. From the TIR's perspective, a captured `int` is still an `int` — the indirection is purely a MIR/VM implementation detail.

**Key Salsa queries:**
- `file_semantic_index(db, file)` — Per-file scope tree with all bindings
- `namespace_items(db, namespace_id)` — Items contributed to a namespace
- `package_items(db, package_id)` — Package-level symbol table (merges all namespaces)
- Firewall queries (`item_data`) — enumeration (`file_classes` / `file_functions` / …), lookup (`class_data` / `function_data` / …), and spans (`class_source_map` / …)

---

### TIR (Typed Intermediate Representation)

**Crate:** `baml_compiler2_tir`

**Responsibility:** Types only. The TIR answers the question *"what is the type of this expression?"* and validates type correctness.

**What lives here:**
- **Type inference** — Per-scope expression type maps.
- **Type checking** — Is this assignment valid? Is this function call well-typed?
- **Type narrowing** — After a type guard (e.g., `match`, `instanceof`), the type is narrowed.
- **Exhaustiveness checking** — Are all match arms covered?
- **Generic instantiation** — Resolving type parameters.
- **Type normalization** — Simplifying complex types.
- **Cycle detection** — Detecting recursive types.
- **Package interface generation** — Producing the fully-resolved type interface for each package.

**What does NOT live here:**
- Constructing new statements or expressions. The TIR is purely **informative** — it annotates existing AST nodes with type information.
- Syntax transformations of any kind.

**How type resolution works for local variables:** When you ask "what is the type of `x` on line 10?":

1. The TIR takes the expression ID from the current scope.
2. It asks the HIR: "where was this expression declared?" (This is an HIR question — the HIR knows where every expression is declared.)
3. The HIR returns the declaration site (e.g., line 5).
4. The TIR then asks: "what is the type of the expression at line 5 in that scope?"
5. This recursively resolves until a leaf type is reached.

**Key Salsa queries:**
- `infer_scope_types(db, scope_id)` — Per-scope type inference. This is the main query. It returns types for a single scope, NOT a monolithic per-function result. Note that a lambda body is *not* independently incremental: it lives in the enclosing function's `ExprBody`, so editing it invalidates that function's body query and hence its inference.
- `resolve_name_at(db, file, offset, name)` — On-demand name resolution with type information.

---

### MIR (Mid-level Intermediate Representation)

**Crate:** `baml_compiler2_mir`

**Responsibility:** Control flow graph construction. The MIR is the **first layer that performs a full walk of the AST** and produces a fundamentally different representation. It converts human-friendly BAML code into machine-friendly control flow graphs.

**What lives here:**
- **CFG (Control Flow Graph) construction** — Basic blocks, terminators, branching.
- **Loop unification** — All loop variants (C-style `for`, iterator `for`, `while`) become a single loop construct in MIR. The three source-level forms exist in the AST only for diagnostic quality (see [Loop Desugaring and Diagnostic Preservation](#loop-desugaring-and-diagnostic-preservation)).
- **Transitive capture analysis** — The MIR determines whether a capture is direct or transitive (does the outer lambda also need to capture `a` because the inner lambda captures it?).
- **Cell (indirection) introduction** — Mutable captured variables become cells (indirect references) in MIR.
- **Lambda naming** — Lambdas get debug names based on their definition order and nesting depth (e.g., `anonymous_function_0`, `anonymous_function_0_1` for a lambda inside a lambda).

**Data structures:**
- `MirFunctionBody` — Basic blocks, entry block, local declarations, unwind handlers.
- `BasicBlock` — A sequence of statements plus a terminator.
- `MirFunctionKind::Bytecode(body)` — Functions with BAML code.
- `MirFunctionKind::Builtin(kind)` — Rust-bound builtins (SysOp for I/O, NativeUnresolved for VM intrinsics).

**Readability:** The MIR pretty-printer (`pretty.rs`) has been carefully designed to be readable for debugging. If you add a feature that touches MIR, you are responsible for maintaining the same level of readability. This is critical because MIR is the most bug-prone layer due to the complexity of the CFG transformation.

**Key Salsa queries:**
- `lower_function(db, ...)` — Lower a function to MIR.
- `lower_let_body(db, ...)` — Lower a let binding's initializer to MIR.

---

### Emit (Bytecode Generation)

**Crate:** `baml_compiler2_emit`

**Responsibility:** Compiles MIR to bytecode for the BexVM using stackification.

**You should almost never need to touch this layer.** Changes here should be very small and very well justified. The emit layer is straightforward in concept — it walks the MIR CFG and emits VM instructions — and bugs here are relatively rare compared to the MIR layer.

**What lives here:**
- Bytecode emission from MIR basic blocks
- Global slot allocation
- Package init function compilation (see [Global Let Bindings](#global-let-bindings-and-initialization-order))
- Optimization levels (`OptLevel`)
- Bytecode verification

---

## Query-Based Architecture (Salsa)

The compiler2 uses the [Salsa](https://salsa-rs.github.io/salsa/) incremental computation framework. The key idea is that each layer is defined as a set of **tracked queries** that depend on other queries. When a source file changes, Salsa automatically recomputes only the queries whose inputs changed.

**Database hierarchy (each layer extends the previous):**

```
salsa::Database
  └─ baml_base                 (source roots: path, package, kind, files)
      └─ baml_parser::Db            (typed_tree, typed_parse_errors)
          └─ baml_compiler2_hir::Db  (file_semantic_index, namespace_items, package_items, item_data)
              └─ baml_compiler2_tir::Db  (infer_scope_types, resolve_name_at)
                  └─ baml_compiler2_mir::Db
                      └─ baml_compiler2_emit::Db
```

The design goal: **before the AST, produce the AST. After the AST, answer questions about the AST.** The only layers that do production (create new data structures) are:
1. Parser → syntax tree
2. Syntax tree → AST (including companion synthesis)
3. AST → MIR
4. MIR → bytecode

Everything else is a query.

---

## Packages and Name Resolution

### Package Resolution Order

Packages are resolved in **topological order** based on their dependency graph. The resolution order is inferred from declared dependencies, not hardcoded.

```
baml (standard library) ← resolved first, no dependencies
    |
    v
testing, insert, etc.   ← depend on baml, resolved next
    |
    v
user                     ← depends on baml (and possibly others), resolved last
```

**Packages must form an acyclic DAG.** Recursive package dependencies are not allowed.

**Why this matters for incremental compilation:** The standard library, testing, and other non-user packages are resolved once and cached. Only the user's package changes during editing, so only it needs to be recomputed in the editor.

### Name Resolution

`path_head` decides which package a path starts in, and `LowerCtx` (`resolve_type`, `resolve_value`) reads the rest of it:

| Syntax | Resolution Strategy |
|---|---|
| `root.SomeName` | Look in the current package's root namespace |
| `SomeName` (unqualified) | Look in the current local scope, then in the namespace that the file is in |
| `some_package.SomeName` | Look in the package that the edge names: its interface, when it is served from one |

### Package Interface

Every package exposes a `PackageInterface` — a fully resolved type interface that lists every name, every type, and full structural information. This is what other packages consume when they depend on you.

---

## Scopes

Scopes are constructed at **HIR time** (not AST time) because you cannot determine scope boundaries without name resolution. Consider: `Foo.Bar.baz` — is `Foo` a namespace, a class, or a variable? You need name resolution to answer that, so scopes and name resolution are co-determined in the HIR.

### Scope Hierarchy

```
Project (root)
  └─ Package
      └─ Namespace (can be nested, can span multiple files)
          └─ File
              └─ Top-level items: Function, Class, Enum, TypeAlias, Item (test/etc.), Let
                  └─ Block (curly-brace blocks with let bindings)
                      └─ Lambda
                      └─ MatchArm (pattern bindings visible to arm body and guard)
                      └─ CatchClause → CatchArm
```

### How Name Resolution Works

When resolving a name, the system walks **up** the scope tree:

1. Check the current scope's bindings (let bindings, parameters).
2. Check parent scopes, walking up until the file scope.
3. Check the package's namespace items.
4. Check the `baml` builtin package.

Shadowing rules are scope-kind-dependent. For example, a match arm can shadow a function parameter, but two parameters in the same function cannot shadow each other. The HIR decides where shadowing is allowed.

### Scope IDs

`ScopeId<'db>` is a Salsa tracked struct pairing a `SourceFile` with a `FileScopeId`. It is the key for per-scope queries like `infer_scope_types(db, scope_id)`. Scopes are allocated in DFS pre-order within each file.

---

## Syntax-to-AST Desugaring: Detailed Examples

### Companion Functions

When the AST layer encounters an LLM function, it expands it into the original function plus up to five **companion functions**:

| Companion | Name Pattern | Parameters | Return Type | Purpose |
|---|---|---|---|---|
| `spec` | `FuncName@spec` | Same as parent | `ai.FunctionSpec<Out>` | The bound, unrun spec |
| `render_prompt` | `FuncName@render_prompt` | Same as parent | `ai.Prompt` | Renders the prompt |
| `build_request` | `FuncName@build_request` | Parent's, plus its `client` override | `baml.http.Request` | Builds the provider request without sending it |
| `parse` | `FuncName@parse` | `json: string` | Same as parent | Parses an existing reply |
| `stream` | `FuncName@stream` | Parent's, with `client` narrowed to `ai.stream.StreamingClient?` | `ai.stream.Stream<Out>` | One-turn streaming; not generated for functions that can hold tools |

**Implementation** (`baml_compiler2_ast/src/companions.rs`):

Companion expanders are pure functions that return `Option<FunctionDef>`, run by `expand_companions`. Each expander inspects the function's `declarative_meta` — if it's an LLM function, it produces a companion; otherwise, it returns `None`.

Companion functions are **complete, self-contained AST items**. They flow through HIR → TIR → MIR → emit with zero special-casing. Downstream layers have no idea they were generated.

**Implication for duplicate name detection:** If you have two LLM functions `Foo` and `Foo` (a duplicate), each produces six AST items (itself + five companions). All twelve items will trigger duplicate-name errors in the HIR. To prevent cascading duplicate errors, the HIR must be aware that companion-derived errors should not produce additional diagnostics beyond the root duplicate.

### Lambda Expression Bodies

A lambda's body is lowered into the **enclosing function's** `ExprBody`, and the
lambda holds an `ExprId` pointing at it — the same shape as rust-analyzer's
`Expr::Closure { body: ExprId }`. One arena per function (or top-level `let`),
never one per lambda.

Lambdas still get their own `ScopeKind::Lambda` scope, because both of the
reasons they need one are about *scopes*, not arenas:
- per-scope incremental inference,
- capture analysis in HIR, which needs each lambda to be a distinct scope.

Scopes and arenas are therefore orthogonal. Two consequences worth knowing:
- An `ExprId` is unambiguous within a function but **not** within a file, so
  file-level maps key on `ExprMetadataKey` (arena owner + id), which is rustc's
  `HirId { owner, local_id }`.
- Analyses that must not attribute a lambda's behaviour to its definer — effect
  (`throws`) inference, call-graph edges — cannot scan the arena flatly, because
  a lambda's expressions are siblings of the function's own. They walk
  structurally via `ExprBody::reachable_excluding_lambdas`.

---

## Global Variables and Initialization Order

A top-level `const` is a **global variable**: `const NAME = value;` or
`const NAME: Type = value;` at file scope. A top-level `let` is an error
(`TopLevelLetIntroducer`): `let` declares a reassignable binding, which only a
body has. It still lowers as the global it names, so its readers resolve
instead of cascading errors. A client value can be initialized in a `const` and
used by an LLM function’s `client:` field.

### Semantics

- **One name, optionally annotated.** Destructuring, `_`, alias chains, and
  `const … else` are refused at file scope (`InvalidTopLevelLet`). The
  binding's type is its annotation, which the initializer is checked against;
  without one it is the initializer's type, widened like any binding site
  (`baml_compiler2_hir_ty::globals::global_value_type`).
- **Scoping.** Globals live in the value namespace of their file's namespace,
  alongside functions (E0011 on a duplicate). A bare name reaches
  the file's own namespace; elsewhere it is written in full, like any item:
  `root.ns.NAME`, or `dep.ns.NAME` from another package. Locals, parameters,
  and lambda parameters shadow globals. A type's statics and enum variants win
  over a global root (`float.nan` stays the static even beside a global named
  `float`). A global named like a package is an item of its namespace, so it
  shadows that package there, as any item does (#4543). `root` cannot name a
  global (E0176).
- **Immutable binding, shared contents.** `$init` writes each global once; the
  binding cannot be reassigned (E0179), but what it holds is an ordinary heap
  value shared by every call in the engine — `G.field = v` and `G.push(x)`
  are visible to every later reader.
- **Evaluated once, at startup.** Initializers run in the package's `$init`.
  `return` (E0180) is refused where the initializer is written; a throw
  nothing catches is a warning (E0183), since it stops the program from
  starting.

### Initialization order

1. **Packages:** the linker orders packages by their dependency graph (`baml`
   before `user`); `Program::init_order` lists the packages with an `$init`,
   and the engine runs them in that order at startup.
2. **Globals within a package:** Go's rule. A global depends on another of the
   same package when its initializer refers to it — lexically, lambda bodies
   included — or refers to a function (or method, or parameter default) whose
   body does, transitively. References come from inference's resolution
   tables (`InferenceResult::path_resolutions`, member resolutions), never from
   spellings, so a shadowing local is not an edge and a qualified `root.ns.x`
   is.
   Independent globals run in source order (file path, then position). A
   cycle is E0181, reported once at its first global. See
   `baml_compiler2_hir_ty::globals`.
3. **`$init`:** one helper per global, named
   `$init_let.<package>.<namespace…>.<name>`, then
   a `StoreGlobal` into its slot; after every package's `$init` the engine
   freezes the slots into `SharedGlobals`.

What the static analysis cannot see — a global read through a virtual call or
a function value — is caught at runtime: during `$init` the VM tracks the
global slots still pending (`BexVm::pending_globals`) and reports a read of
one by name instead of reading the placeholder.

### Across packages

A package's interface exports its globals with their types
(`PackageInterface::values`), so a consumer of a package served from its
interface — a mounted package — reads
`dep.NAME` as an import of the slot the defining package's `$init` filled.

### Reflection

`reflect.Package.globals()` lists a package's global variables by package-local name with their
current values, read from the package's own slot table (`Package::globals`'
`DeclPath::Let` entries). `get_global<T>` / `find_global<T>` look one up by
name and check the value against `T` as `reflect.Class.get<T>` checks a field.
A lookup reads a global as `LoadGlobal` does: during `$init`, one whose
initializer has not run is `GlobalReadBeforeInit` (`BexVm::global_is_pending`),
and `globals()` leaves it out.

---

## The Type System: Key Concepts

### Freshness and Widening

When you write `let x = 42`, you don't want `x` to have type `literal 42` — you want it to have type `int`. This is handled through **freshness** and **widening**, a concept borrowed from TypeScript:

- A literal on the right-hand side of an assignment is considered **fresh**.
- When a fresh literal is **assigned** to a variable (bound), it is **widened** to its base type: `literal 42` → `int`, `literal "hello"` → `string`.
- If a variable is explicitly typed as a literal type (e.g., `let x: 42 = 42`), the literal is already bound to a regular literal type and does not widen.
- Widening also applies when collecting into containers: an array of fresh literals becomes an array of the widened type.

### `Unknown`, `Error`, and `Infer`

Three `Ty` variants are easy to confuse. Only two of them are failure states:

| Type | Meaning |
|---|---|
| `Unknown` | The **top type** — the user-denotable `unknown` keyword, `T <: unknown` for all `T`. Not a failure: a parameter typed `unknown` is well-typed. |
| `Error` | The error-recovery sentinel: a hard type error was already reported here, so downstream checks suppress rather than cascade. Compiler-only — it has no `RuntimeTy`, and reaching runtime lowering with one is a compiler bug. |
| `Infer` | An inference hole (written `_`) or an inference variable. Compiler-only; every one must be filled or reported before finalize. |

**Debugging heuristic:** a program with no compile errors carries no `Error`: the checked world is the only road to emit, code generation probes what it lowers in debug builds, and the runtime conversion refuses the sentinel, so an `Error` past the checker is a checker bug surfacing loudly, never a silent `unknown`. Every `unknown` in a clean program's MIR is a real top type, or a callback's implicit effect parameter, which MIR still erases to `unknown` (`runtime_ready_ty`).

---

## Loop Desugaring and Diagnostic Preservation

BAML has three loop forms: C-style `for`, iterator-style `for`, and `while`. In the MIR, all three become a single loop construct — there is no difference at the CFG level.

**Why they remain separate in the AST:** Consider what happens if you desugar a C-style `for (let i = 0; i < arr.length(); i++)` into an iterator-style `for (let item in arr)` at the AST level. You would synthesize an imaginary iterator variable. If the iteration target is non-iterable, the type error would reference this synthesized variable that the user never wrote. The error message would be confusing and unhelpful.

By keeping three distinct AST forms, each loop variant can produce type errors that reference the actual user-written syntax. The MIR then unifies them after diagnostics have been emitted.

**General principle:** Before desugaring any construct, ask yourself: *"What error messages does each form produce? Do those error messages still make sense after desugaring?"* If desugaring would produce confusing diagnostics, keep the forms separate in the AST and unify in the MIR.

---

## Span Preservation

When performing syntax-to-AST desugaring, **you must preserve span information** on every generated node. Every synthesized AST node must carry the source span of the syntax construct it was derived from. Node spans in the syntax tree cover significant tokens only, so they are already trimmed of surrounding comments and whitespace.

If you fail to do this:
- Error messages will point to the wrong location (or no location).
- Users will see confusing diagnostics.
- Coding agents will have difficulty diagnosing issues from snapshot output.

**If you find yourself hacking in incorrect spans** (e.g., using a dummy span or the wrong source location), stop and ask another team member whether the approach is correct. Incorrect spans are a persistent source of subtle bugs.

---

## The Standard Library

**Crate:** `baml_builtins2`
**Source:** `baml_builtins2/baml_std/baml/`

The BAML standard library is written in BAML itself (with Rust-backed classes tagged `@@rust_type` and Rust-backed functions marked `$rust_function` or `$rust_io_function`). It defines core types, container types, LLM infrastructure, HTTP types, error types, math/string/net utilities, and more.

**Key files:**
- `core.baml` — Core types
- `containers.baml` — Generic `Array<T>`, `Map<K,V>`, etc.
- `llm/llm.baml` — LLM types and client infrastructure
- `llm/llm_types.baml` — `Client`, `PrimitiveClient`, `PrimitiveClientOptions`, `RetryPolicy`, etc.
- `http/http.baml` — `Request`, `Response`
- `errors/errors.baml` — Error types

**Adding to the standard library:** If you want to make new functions or types available to users, the standard library is the primary mechanism. You add BAML source files, and they compile through the normal pipeline. The standard library package (`baml`) is resolved first and is available to all other packages.

**Caution:** Standard library additions pollute the user's namespace. Be deliberate about what you add. Prefer putting things in sub-namespaces (e.g., `baml.llm`, `baml.http`) rather than at the root.

**For agents:** When implementing new language features, prefer adding new types and functions to the standard library rather than introducing new compiler-internal types. The type system should not be impacted unless something is truly unrepresentable with existing types.

---

## Debugging and Snapshot Tests

**Crate:** `baml_tests`

The snapshot test infrastructure is the primary debugging tool for the compiler2 pipeline. Each pipeline stage has its own snapshot format:

| Stage | What the snapshot shows |
|---|---|
| HIR | Scope tree, name bindings, declarations, capture information, lambda definitions |
| TIR | Every expression annotated with its inferred type (similar to IDE inlay hints) |
| MIR | Control flow graph with basic blocks, statements, terminators, local declarations |
| Emit | Bytecode disassembly |

**How to use snapshots for debugging:**

1. Write a BAML test case using the `baml_test!` macro.
2. Run `cargo test` — the snapshot is generated/updated.
3. Read the snapshot output for the relevant layer.
4. For TIR: search for `unknown` — any unexpected `unknown` is a bug.
5. For MIR: read the pretty-printed CFG — it shows basic blocks, terminators, and local types.

**This debugging loop is highly effective for coding agents.** Agents can write test cases, read snapshot output, identify issues, and iterate. The snapshot format was designed specifically to be readable by both humans and LLMs.

**Test macro:**
```rust
baml_test!("baml source code here")

// Or with options:
baml_test! {
    baml: "source",
    entry: "func_name",
    args: { "x" => val },
    opt: OptLevel::Zero,
}
```

---

## Rules for Adding Spans to Data Structures

**The load-bearing invariant: anything a memoized, `PartialEq`-compared query *returns* must be span-free.** Salsa only overwrites a memoized value when the new one is *not* `Eq` to the old, so a span inside a query result is a trap either way:

- If the span is inside `PartialEq`, a whitespace edit makes the value compare unequal and **destroys early cutoff** for everything downstream.
- If the span is *ignored* by `PartialEq` (as `ast::TypeExpr` does with its own `span`), the value compares equal, Salsa keeps the old memo, and the query **serves a stale span forever**.

Concretely:

- **Do not add `TextRange`/span fields to data that flows out of a tracked query.** Type references use the span-free `TypeRef` arena (ids into a per-item store), not `ast::TypeExpr`. Attributes use the span-free `item_tree::Attribute`, not `ast::RawAttribute` (whose `PartialEq` *includes* its span — a subtle transitive leak through any `TypeExpr`).
- **Spans live in a parallel `*_source_map` query**, keyed by the same id (`LocalItemId` / `TypeRefId`), never inline with the data.
- The one place spans may remain inline is the coarse `no_eq` index (`file_semantic_index` and its `ItemTree`): because that query is `no_eq` it is always recomputed, so its spans are always fresh — never stale. Everything *fronting* it (the firewall `*_data` queries) must be span-free.

If you're unsure how to associate span information with a new construct, ask before implementing.

---

## Mutability

BAML supports mutable variables. You can reassign variables (`x = newValue`), use compound assignment operators (`i += 1`, `x -= 1`, etc.), and mutate data structures via methods like `.push()`. The MIR models this through `Assign` and `AssignOp` statements, and mutable variables captured by lambdas are wrapped in cells (indirection pointers) so that inner and outer scopes can mutate the same value.

---

## Bidirectional Type Checking

The TIR implements **bidirectional type checking**, which means it switches between two modes at well-defined boundaries.

### Synthesis (bottom-up)

No expectation from the caller. The type is computed purely from the expression's structure. Used for: literals, variable references, field access, untyped calls. You give the type checker an expression and it tells you what type it is.

### Checking (top-down)

The caller knows what type it wants and passes that expectation down. For most expression forms, checking falls through to synthesis plus a subtype assertion. But for specific forms, the expected type changes the result — this is called **contextual typing**.

### When modes switch

| Site | What happens |
|---|---|
| `let x: Foo = <init>` | Annotation provides expected type → check `init` against `Foo` (top-down) |
| `let x = <init>` (no annotation) | Synthesize the type of `init`, then widen fresh literals (bottom-up) |
| Function call arguments | If param type is fully concrete → check arg against it. If param has unresolved type vars → synthesize |
| `return <expr>` | If declared return type exists → check `expr` against it |
| Array literal where expected = `T[]` | Each element is checked against `T` |
| Map literal where expected = `map<K,V>` | Each key checked against `K`, each value against `V` |
| Object literal where expected = `SomeClass` | Expression gets `SomeClass` type directly; field values use synthesis |

**Concrete example:** `let x: Foo = { field: 42 }`

1. The `let` statement sees an annotation → expected type is `Foo`.
2. The initializer is checked against `Foo` (top-down).
3. The object literal matches in checking mode → typed as `Foo` directly.
4. The integer `42` inside the field is *synthesized* bottom-up → starts as `Literal(42, Fresh)`.

### Narrowing

TypeScript-style control-flow narrowing. The type checker recognizes patterns like `x != null`, `x == null`, `!expr`, and truthiness on nullable types.

For `if (x != null) { ... } else { ... }`:
1. In the then-branch, `x` is narrowed to remove `null`.
2. In the else-branch, `x` is narrowed to `null`.
3. After the if-expression, the original type is restored.

**Guard clause pattern:** After `if (x == null) { return; }`, the then-branch diverges (type `never`). The type checker permanently applies the else narrowing for the rest of the block — so `x` is non-nullable from that point forward.

### TypeScript features present vs absent

**Present:** fresh/regular literal types, `never` as bottom, `unknown` as top, structural typing, union types, `void` (a spelling of the unit type `null`, not a distinct type), equirecursive recursive types, control-flow narrowing, bidirectional checking.

**Absent:** intersection types, conditional types (`T extends U ? A : B`), mapped types, `infer` keyword, discriminated union contextual decomposition (checking against a union doesn't pick a member to check against — it synthesizes and subtype-checks).

---

## Unions in Type Checking

### Representation

Unions are represented as `Ty::Union(Vec<Ty>)` — a plain vector with no deduplication or sorting at construction.

`Ty::Optional(Box<Ty>)` is a **separate variant** from `Union`. They are not auto-rewritten into each other. The relationship is defined only at the subtype level.

### Subtype rules

Both types are first normalized (all aliases expanded), then structural subtyping runs:

- **`T <: Union(A, B, ...)`** (the "right union" rule): A type is a subtype of a union if it's a subtype of **any** member.
- **`Union(T1, T2) <: U`** (the "left union" rule): A union is a subtype of something if **all** members are subtypes of it.
- **`Optional(T) <: Union(types)`**: Requires `null` to be in the union AND `T` to be a subtype of some member.
- Other rules: `null <: Optional(T)`, `T <: Optional(T)`, `never` is bottom, `unknown` is top, `int <: float`, enum variants are subtypes of their enum, list/map are covariant, functions are contravariant in parameters.

### Unions are never simplified automatically

When combining branch types (e.g., if/else), the type checker does flat deduplication only. No simplification of `Union(T, never)`, no removal of subtypes (e.g., `Union(int, float)` stays as-is). Normalization happens on-demand at subtype-check time and does not write back.

### Match exhaustiveness with unions

When type-checking a `match` expression:

1. The type checker computes the set of **required cases** from the scrutinee type: booleans require `true`/`false`, enums require all variants, optionals require the inner type's cases plus `null`, unions require the union of all members' required cases.
2. Each arm covers some cases. After all arms, the uncovered set is computed.
3. Non-empty uncovered set → `NonExhaustiveMatch` error. Full coverage → the match is marked as exhaustive.
4. Per-arm narrowing: inside each arm body, the scrutinee variable is temporarily set to the narrowed type.

---

## Recursive Types

### The problem

A user writes `type JSON = string | int | bool | null | JSON[] | map<string, JSON>`. The type's body references itself. The compiler must detect the cycle, decide if it's valid, and perform subtype checking without infinite loops.

### How it works

**At HIR time**, type aliases store raw name references. `type JSON = ... | JSON[]` stores a `TypeExpr` with a path reference to `"JSON"`. No attempt to resolve or detect cycles.

**At TIR time**, the path reference becomes an opaque `Ty::TypeAlias` — never automatically expanded. The alias body still references itself via this opaque handle.

### Cycle detection and productivity

The type checker runs two passes:

**Pass 1 — Which aliases are recursive?** A DFS walks through the alias map, following all type constructors. Any alias found in a cycle is marked recursive.

**Pass 2 — Which cycles are valid?** The checker groups recursive aliases into strongly connected components. Starting with an empty set of productive aliases, it repeatedly adds aliases whose bodies satisfy the rules below. If a component still contains an unmarked alias when the set stops growing, every alias in that component receives E0068. See [the declaration cycle check](crates/baml_type/src/decl_cycles.rs).

A reference to a local alias is productive once the referenced alias is in the set. A union needs one productive arm, a tuple needs every element to be productive, and `never` is unproductive. The checker counts other types as productive immediately. Lists and maps admit empty values, and an optional admits `null`. For a class type, this check does not inspect its fields or type arguments.

| Definition | Valid? | Why |
|---|---|---|
| `type A = A` | Invalid | The only alternative is another `A` |
| `type A = A?` | Valid | `null` is a base case |
| `type A = A \| string` | Valid | A string satisfies the union |
| `type A = A[]` | Valid | The empty list satisfies the alias |
| `type A = (int, A)` | Invalid | Constructing the second element still requires an `A` |
| `type A = Box<A>`, with `class Box<T> { value T }` | Accepted | The class type counts as productive even with a recursive argument |
| `type A = B[], type B = A` | Valid | The empty list is a base case for both aliases |
| `type A = B?, type B = A` | Valid | `null` is a base case for both aliases |

Class cycles are checked separately. The checker builds a graph of required fields and rejects cycles in that graph. Optional, list, and map fields can hold a null or empty value and break the construction chain.

### Mu types and equirecursive subtyping

When subtype checking encounters a recursive alias, the normalizer produces a **mu type**: `Mu { var: "JSON", body: Union([String, Int, ..., List(TyVar("JSON"))]) }`. This is the standard type-theory mu-binder — "the type where `var` in `body` stands for this whole type."

Subtype checking uses **equirecursive co-induction**: before recursing into a pair `(sub, sup)`, the pair is inserted into an assumptions set. If the same pair is encountered again during recursive checking, it returns `true` immediately (the co-inductive assumption). If the overall check succeeds, the assumption is validated. Mu types are unfolded by substituting every `TyVar(var)` with the full Mu type, then continuing the check.

**Why equirecursive (not isorecursive)?** In isorecursive typing, `mu X.T` and its unfolding are different types requiring explicit fold/unfold coercions. Since BAML users write types naturally and expect transparent alias expansion, equirecursive is the practical choice.

---

## Salsa Early Cutoff: How Edits Stay Local

The Salsa query model has one critical optimization beyond basic memoization: **early cutoff**. When a tracked query re-runs but produces the same result as before, Salsa stops propagating invalidation to downstream dependents.

### How it works in practice

The item tree is produced by a single coarse query, `file_semantic_index`, marked `no_eq` — it always reports "changed", so its spans are always fresh but it provides no cutoff itself. In front of it sit fine-grained **firewall queries** (in `baml_compiler2_hir::item_data`), one family per item kind:

- *Enumeration* — `file_classes(file)` / `file_functions(file)` / … return a `Vec` of interned `*Loc` handles (a `ClassLoc` carries its own file plus a position-independent `LocalItemId`).
- *Lookup* — `class_data(ClassLoc)` / `function_data(FunctionLoc)` / … return **span-free** semantic data. Type references inside them are ids into a per-item `TypeRef` arena — a flat, span-free replacement for `ast::TypeExpr` — never `TextRange`s.
- *Spans* — `class_source_map(ClassLoc)` / `function_source_map(FunctionLoc)` / … are separate queries holding the spans, keyed by the same `*Loc`. The type checker reads the data query; only diagnostics read the source-map query.

Because the `*_data` queries are tracked and `PartialEq`-compared, a whitespace or comment edit that shifts spans but not semantics leaves them **byte-identical** → `PartialEq` returns `true` → anything depending on a `*_data` query cuts off. **This is why the data must be span-free** (see [Rules for Adding Spans](#rules-for-adding-spans-to-data-structures)): a span inside a `PartialEq`-compared result would either destroy the cutoff or, if `PartialEq` ignored it, serve a *stale* span forever.

Items are keyed by **position-independent IDs** — `LocalItemId` is a hash of the item's name plus a collision index, not its position in the file. Adding a blank line before `function Greet(...)` doesn't change the hash of `"Greet"`, so the `FunctionLoc` key stays the same and cached results survive.

### Concrete trace: adding a comment to a file

User adds `// comment` to `file_a.baml`. File B is untouched.

1. `file_a.text` is marked changed.
2. `file_semantic_index(file_a)` re-runs (`no_eq` — always "changed"); its spans are refreshed.
3. Each per-item firewall query for `file_a` (`class_data`, `function_data`, …) re-runs but **early-cuts**: the semantic data is identical, so its `PartialEq` returns `true`. Its `*_source_map` twin re-runs and *does* change (new spans) — correctly, since positions moved.
4. `namespace_items(user_root)` re-runs and early-cuts when the name set is unchanged. (Exception: a file already holding a *duplicate-name* conflict currently carries a `name_span` in the conflict record, so a cosmetic edit there loses cutoff — a known gap being closed.)
5. `file_semantic_index(file_b)` — NOT re-run (its input `file_b.text` is unchanged), so nothing about file B recomputes.

**Status / caveat.** The **item layer** is fully behind the firewall: every consumer (TIR, MIR, emit, LSP, project, CLI, tests) reads items through the `item_data` queries, and the raw door (`file_item_tree`) is `pub(crate)`. The remaining red edge is the **scope tree**: `infer_scope_types` (and the LSP scope walkers) still read the coarse `no_eq` `file_semantic_index` directly for scopes/bindings, and therefore re-run on *any* edit to their file today. Realizing end-to-end cutoff (a comment edit not re-running type inference) requires fronting the scope tree with the same kind of fine-grained queries (`scope_owner`/`function_scope` exist; the per-scope data queries do not yet). The incremental tests in `baml_tests` pin what actually holds today, and one of them (`comment_edit_does_not_reexecute_type_inference`) is deliberately `#[ignore]`d precisely because inference still reads the coarse index.

---

## The Standard Library: Dual Pipeline

The standard library (`baml_std`) uses two separate paths: one for the compiler and one for runtime. Understanding both is important because they share source files but consume them differently.

### Compiler path

The `.baml` stub files in `baml_builtins2/baml_std/baml/` are embedded at compile time via `include_str!`. They are injected into the compiler as a Salsa input (`Compiler2ExtraFiles`), separate from the `Project` input that carries user files. The HIR query `compiler2_all_files` unions user files with builtin files. From that point on, builtin functions are type-checked, lowered, and compiled exactly like user-written functions — no special-casing.

### Runtime path

At Rust build time (`build.rs`), the same `.baml` stub files are lexed, parsed, and lowered to AST. Every function with a `$rust_function` or `$rust_io_function` body is collected into a record. From these records, three things are generated:

- **Trait hierarchies** — One trait per class/namespace (e.g., `BamlClassArray` with a method per array builtin). These mirror the namespace structure.
- **A `SysOp` enum** — One variant per I/O builtin, used for async dispatch.
- **I/O traits** — For builtins that do async I/O.

A concrete struct (`PackageBamlImpl`) implements all generated traits. At program load time, the VM walks all functions in the compiled program. For each `NativeUnresolved` function, it calls `get_native_fn(name)` to look up the Rust function pointer. At call time, the VM invokes the function pointer directly.

### Why this matters

When you add a new builtin function to the standard library, you are touching both paths. The `.baml` file defines the signature and body marker. The compiler path type-checks it. The `build.rs` codegen path generates a trait method for it. And you must implement that trait method in Rust. The two paths share the same source of truth (the `.baml` files) but consume it independently.

---

## Testing Infrastructure: Phases and Incrementality

### Snapshot test phases

The test infrastructure generates one snapshot per pipeline phase per test project. Each phase captures a different layer's output:

| Phase | Name | What it snapshots |
|---|---|---|
| `01` | lexer | Token stream |
| `02` | parser | Syntax tree dump + parse errors |
| `03` | hir | Scope tree, item tree, symbol contributions |
| `04` | tir | Typed expressions, resolved names |
| `04_5` | mir | Control flow graphs |
| `05` | diagnostics | All diagnostics aggregated across phases |
| `06` | codegen | Bytecode |
| `10` | formatter | Formatter idempotency (format twice, assert identical) |

Phases 01 and 02 run per-file. Phases 03–06 run per-project (loading all files together). Snapshots are stored alongside the test projects.

### Adding a test case

1. Create a directory with `.baml` files in the test projects area.
2. Run `cargo test` — the build script picks up new directories automatically.
3. Run `cargo insta accept --all` to commit initial snapshots.

### Incremental tests

Separate from snapshot tests, there are targeted incremental tests that verify Salsa's early-cutoff behavior. These wrap the project database with an event log that records `WillExecute` events, then assert exact execution counts. They verify things like:

- A body edit forces re-lex but not cross-file invalidation.
- A rename forces item tree rebuild.
- A comment change re-runs the lexer then stops.
- Editing one file doesn't affect another file's cached queries.
- Repeated identical queries hit zero re-executions.

---

## Decision Framework Summary

When implementing a new feature, walk through these questions in order:

1. **Does it change the grammar?** → Parser (token table, node definitions, grammar).
2. **Does it introduce a new syntactic form that desugars to existing constructs?** → AST layer.
3. **Does it need to know the name of something?** → It needs HIR, but the *implementation* might still live in the AST with the HIR providing the answer via queries.
4. **Does it need to know the type of something?** → TIR.
5. **Does it change the control flow representation?** → MIR (with strong justification).
6. **Does it change bytecode emission?** → Emit (very rare).

**When in doubt:** put it in the AST layer. Most features live there. The AST is the workhorse of the compiler.

**When talking to coding agents:** Tell the agent which layer to operate in. This dramatically improves one-shot accuracy. Agents that understand the layer boundaries produce correct code more reliably than agents given free rein to modify any layer.

---

## Quick Reference: Layer Properties

| Layer | Crate | Transforms? | Salsa Queries? | Can construct new nodes? |
|---|---|---|---|---|
| Parser | `baml_syntax`, `baml_parser` | Yes (text → syntax tree) | `typed_tree`, `typed_parse_errors` | Yes |
| AST | `baml_compiler2_ast` | Yes (syntax tree → AST) | No (pure function) | Yes |
| HIR | `baml_compiler2_hir` | No | `file_semantic_index`, `namespace_items`, `package_items` | No |
| TIR | `baml_compiler2_tir` | No | `infer_scope_types`, `resolve_name_at` | No |
| MIR | `baml_compiler2_mir` | Yes (AST → CFG) | `lower_function`, `lower_let_body` | Yes |
| Emit | `baml_compiler2_emit` | Yes (MIR → bytecode) | `emit_package` | Yes (bytecode) |

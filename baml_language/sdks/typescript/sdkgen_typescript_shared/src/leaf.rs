//! Shared per-leaf body grouping and TypeScript rendering.
//!
//! `group_and_sort` buckets the emitted symbols by leaf and orders them
//! within each leaf. `render_index_ts` emits the full `index.ts` for a
//! directory: runtime/cross-leaf imports, child-namespace re-exports, and
//! real TS bodies for every top — classes, enums, type aliases, and
//! `defineFunction(...)` / `defineInstanceFunction(...)` bindings. The five
//! runtime-owned stdlib types re-export from the configured runtime package instead
//! of getting a generated body.
//!
//! Codegen emits only `index.ts` — no sibling `index.d.ts`. The generated
//! `.ts` is fully typed (real `export class`, typed `as` casts on every
//! `defineFunction` binding), so a separate declaration file is redundant;
//! `tsc` and editors read types straight from the `.ts`.
//!
//! Output shapes follow `00a-example-ts-codegen-type-shapes.md`.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
};

use baml_base::qualified_name::{AI_FUNCTION_SPEC, AI_STREAM_STREAM};
use baml_sdkgen_types::{ClassCrossing, FunctionArgumentDefault, SymbolPool};

use crate::{
    emit::{
        EmittedSymbol, SortKey,
        class::TypeScriptClass,
        enum_::TypeScriptEnum,
        function::{SyncAsync, TypeScriptFunction},
        method::{MethodKind, TypeScriptMethodBinding},
        type_alias::TypeScriptTypeAlias,
    },
    routing::LeafPath,
    translate_ty::{TranslateCtx, TranslatedType, translate_ty},
};

/// All symbols that land in one leaf's body, in final render order.
pub(crate) struct LeafBody {
    pub(crate) leaf: LeafPath,
    pub(crate) symbols: Vec<(EmittedSymbol, SortKey)>,
}

impl LeafBody {
    /// Every name this leaf declares at module scope.
    pub(crate) fn local_names(&self) -> BTreeSet<String> {
        self.symbols
            .iter()
            .map(|(sym, _)| match sym {
                EmittedSymbol::Class(c) => c.name.clone(),
                EmittedSymbol::Enum(e) => e.name.clone(),
                EmittedSymbol::TypeAlias(t) => t.name.clone(),
                EmittedSymbol::Function(f) => f.name.clone(),
            })
            .collect()
    }

    fn callable_child_aliases(&self, kids: &BTreeSet<String>) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        for (sym, _) in &self.symbols {
            let EmittedSymbol::Function(f) = sym else {
                continue;
            };
            // Either binding can share its name with a child namespace:
            // the async plain name, or the `_sync` twin (`id_sync` next to
            // an `id_sync` namespace). Compose whichever one collides.
            if kids.contains(&f.name) {
                out.insert(
                    f.name.clone(),
                    child_namespace_alias(&f.name, &self.local_names()),
                );
            }
        }
        out
    }
}

pub(crate) fn group_and_sort(
    triples: Vec<(LeafPath, EmittedSymbol, SortKey)>,
) -> BTreeMap<LeafPath, LeafBody> {
    let mut buckets: BTreeMap<LeafPath, Vec<(EmittedSymbol, SortKey)>> = BTreeMap::new();
    for (leaf, sym, key) in triples {
        buckets.entry(leaf).or_default().push((sym, key));
    }

    let mut out: BTreeMap<LeafPath, LeafBody> = BTreeMap::new();
    for (leaf, mut pairs) in buckets {
        // Primary: source (file, span). Tertiary tie-break: type aliases
        // last so a forward reference to a same-leaf class resolves.
        pairs.sort_by(|a, b| {
            a.1.cmp(&b.1)
                .then_with(|| symbol_kind_ord(&a.0).cmp(&symbol_kind_ord(&b.0)))
        });
        // Stable hoist: recursive aliases to the very front of the leaf.
        pairs.sort_by_key(|(sym, _)| match sym {
            EmittedSymbol::TypeAlias(a) if a.recursive => 0u8,
            _ => 1,
        });
        out.insert(
            leaf.clone(),
            LeafBody {
                leaf,
                symbols: pairs,
            },
        );
    }
    out
}

fn symbol_kind_ord(sym: &EmittedSymbol) -> u8 {
    match sym {
        EmittedSymbol::TypeAlias(_) => 1,
        _ => 0,
    }
}

/// Authoritative engine-FQN → runtime-export mapping for classes whose
/// JavaScript identity is owned by the bridge package rather than codegen.
const RUNTIME_OWNED_CLASS_REEXPORTS: &[(&str, &str)] = &[
    ("baml.media.Image", "BamlImage"),
    ("baml.media.Audio", "BamlAudio"),
    ("baml.media.Video", "BamlVideo"),
    ("baml.media.Pdf", "BamlPdf"),
    (AI_STREAM_STREAM, "BamlStream"),
    (AI_FUNCTION_SPEC, "BamlFunctionSpec"),
    ("ai.Prompt", "BamlPrompt"),
    ("reflect.Type", "reflectType"),
];

fn runtime_owned_reexport_name(c: &TypeScriptClass) -> Option<&'static str> {
    let source = c.source.to_string();
    RUNTIME_OWNED_CLASS_REEXPORTS
        .iter()
        .find_map(|(fqn, runtime_name)| (*fqn == source).then_some(*runtime_name))
}

fn mode_str(mode: SyncAsync) -> &'static str {
    match mode {
        SyncAsync::Sync => "sync",
        SyncAsync::Async => "async",
    }
}

/// ECMAScript reserved words that cannot be a `const`/binding identifier.
const JS_RESERVED: &[&str] = &[
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "debugger",
    "default",
    "delete",
    "do",
    "else",
    "enum",
    "export",
    "extends",
    "false",
    "finally",
    "for",
    "function",
    "if",
    "import",
    "in",
    "instanceof",
    "new",
    "null",
    "return",
    "super",
    "switch",
    "this",
    "throw",
    "true",
    "try",
    "typeof",
    "var",
    "void",
    "while",
    "with",
    "implements",
    "interface",
    "let",
    "package",
    "private",
    "protected",
    "public",
    "static",
    "yield",
    "await",
    // Restricted binding identifiers in strict mode. TypeScript modules are
    // always strict, so these are illegal as parameters and top-level consts
    // even though they are not ordinary ECMAScript keywords.
    "arguments",
    "eval",
];

pub(crate) fn is_js_reserved(name: &str) -> bool {
    JS_RESERVED.contains(&name)
}

/// State accumulated while rendering a leaf's symbol bodies, used to build
/// the file's import preamble.
// Each flag tracks a distinct runtime import the leaf may need; they're
// independent presence bits, not a state enum, so the bool-count lint
// (`struct_excessive_bools`) doesn't apply cleanly here.
#[allow(clippy::struct_excessive_bools)]
#[derive(Default)]
struct RenderState {
    /// A function body of the native back end (it needs `BamlOptions`).
    uses_native_call: bool,
    /// Cross-leaf references, as routed `LeafPath`s (root-relative).
    imports: BTreeSet<LeafPath>,
    uses_define_function: bool,
    uses_define_instance: bool,
    /// Set when any rendered type expression references the runtime opaque
    /// handle token `_BamlHandle` (a host's own value).
    uses_baml_handle: bool,
    /// Set when a generic class/call emits `$types`, which accepts both opaque
    /// reflected definitions and statically-known host tokens.
    uses_baml_type: bool,
    /// Set when a BAML `type` appears in a public signature.
    uses_baml_type_handle: bool,
    /// Set when the leaf declares a class the engine keeps for itself, which
    /// extends the runtime's `BamlReference`.
    uses_baml_reference: bool,
}

impl RenderState {
    fn merge(&mut self, t: &TranslatedType) {
        for p in &t.imports {
            self.imports.insert(p.clone());
        }
        if t.expr.contains("BamlType") {
            self.uses_baml_type_handle = true;
        }
    }
}

fn write_doc_with_raises(out: &mut String, doc: Option<&str>, raises_names: &[String]) {
    let has_doc = doc.is_some_and(|d| !d.trim().is_empty());
    if !has_doc && raises_names.is_empty() {
        return;
    }

    out.push_str("/**\n");
    if let Some(d) = doc {
        for line in d.lines() {
            let _ = writeln!(out, " * {line}");
        }
    }
    for name in raises_names {
        let _ = writeln!(out, " * @throws {name}");
    }
    out.push_str(" */\n");
}

fn write_class_doc(out: &mut String, c: &TypeScriptClass) {
    let documented_fields = c.properties.iter().any(|p| p.docstring.is_some());
    let has_doc = c.docstring.as_deref().is_some_and(|d| !d.trim().is_empty());
    if !has_doc && !documented_fields {
        return;
    }

    out.push_str("/**\n");
    if let Some(doc) = c.docstring.as_deref() {
        for line in doc.lines() {
            let _ = writeln!(out, " * {line}");
        }
    }
    if documented_fields {
        if has_doc {
            out.push_str(" *\n");
        }
        out.push_str(" * Attributes:\n");
        for prop in &c.properties {
            match prop.docstring.as_deref() {
                Some(doc) if !doc.trim().is_empty() => {
                    let mut lines = doc.lines();
                    if let Some(first) = lines.next() {
                        let _ = writeln!(out, " *   {}: {}", prop.name, first);
                    }
                    for line in lines {
                        let _ = writeln!(out, " *     {line}");
                    }
                }
                _ => {
                    let _ = writeln!(out, " *   {}", prop.name);
                }
            }
        }
    }
    out.push_str(" */\n");
}

fn write_enum_doc(out: &mut String, e: &TypeScriptEnum) {
    let documented_variants = e.variants.iter().any(|v| v.docstring.is_some());
    let has_doc = e.docstring.as_deref().is_some_and(|d| !d.trim().is_empty());
    if !has_doc && !documented_variants {
        return;
    }

    out.push_str("/**\n");
    if let Some(doc) = e.docstring.as_deref() {
        for line in doc.lines() {
            let _ = writeln!(out, " * {line}");
        }
    }
    if documented_variants {
        if has_doc {
            out.push_str(" *\n");
        }
        out.push_str(" * Members:\n");
        for variant in &e.variants {
            match variant.docstring.as_deref() {
                Some(doc) if !doc.trim().is_empty() => {
                    let mut lines = doc.lines();
                    if let Some(first) = lines.next() {
                        let _ = writeln!(out, " *   {}: {}", variant.ident, first);
                    }
                    for line in lines {
                        let _ = writeln!(out, " *     {line}");
                    }
                }
                _ => {
                    let _ = writeln!(out, " *   {}", variant.ident);
                }
            }
        }
    }
    out.push_str(" */\n");
}

/// `<T, U>` generic-parameter list, or empty.
fn generic_decl(params: &[String]) -> String {
    if params.is_empty() {
        String::new()
    } else {
        format!("<{}>", params.join(", "))
    }
}

/// A function-type parameter name is cosmetic (it never affects call sites),
/// but it must be a legal identifier. Append `_` to reserved words so
/// `(default: V)` becomes `(default_: V)`. The real BAML name still travels in
/// the `defineFunction` `paramNames` array for marshalling.
pub(crate) fn safe_param_name(name: &str) -> String {
    if is_js_reserved(name) {
        format!("{name}_")
    } else {
        name.to_string()
    }
}

pub(crate) fn safe_required_param_names(
    names: &[&str],
    reserve_options_param: bool,
) -> Vec<String> {
    let mut used = BTreeSet::new();
    if reserve_options_param {
        used.insert("$opts".to_string());
    }
    names
        .iter()
        .map(|name| {
            let mut candidate = safe_param_name(name);
            while !used.insert(candidate.clone()) {
                candidate.push('_');
            }
            candidate
        })
        .collect()
}

pub(crate) fn option_field_name(name: &str) -> String {
    if is_ts_property_identifier(name) {
        name.to_string()
    } else {
        crate::ts_string(name)
    }
}

fn is_ts_property_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c == '_' || c == '$' || c.is_ascii_alphabetic() => {}
        _ => return false,
    }
    chars.all(|c| c == '_' || c == '$' || c.is_ascii_alphanumeric())
}

/// Build the surface function-type `<G>(a: A, b: B) => R` (or `Promise<R>`
/// for async), given the function's own generic params, parallel
/// `names`/`tys`, and a return type. `generics` are the callable's OWN type
/// vars; a class type var is already in scope on the enclosing class.
fn fn_type_sig(
    generics: &[String],
    type_binding_params: &[String],
    names: &[&str],
    tys: &[TranslatedType],
    defaults: &[Option<FunctionArgumentDefault>],
    ret_expr: &str,
    is_async: bool,
) -> String {
    let required = required_positional_count(defaults);
    let required_names = safe_required_param_names(&names[..required], required < names.len());
    let mut params: Vec<String> = required_names
        .iter()
        .zip(tys.iter())
        .map(|(name, ty)| format!("{name}: {}", ty.expr))
        .collect();
    {
        let mut fields = Vec::new();
        for (name, ty) in names.iter().zip(tys.iter()).skip(required) {
            fields.push(format!(
                "{}?: {} | undefined",
                option_field_name(name),
                ty.expr
            ));
        }
        fields.push("$baml?: BamlOptions | null | undefined".to_string());
        if !type_binding_params.is_empty() {
            let bindings = type_binding_params
                .iter()
                .map(|name| format!("{name}?: BamlType | BamlTypeToken"))
                .collect::<Vec<_>>()
                .join("; ");
            fields.push(format!("$types?: {{ {bindings} }} | undefined"));
        }
        params.push(format!("$opts?: {{ {} }} | undefined", fields.join("; ")));
    }
    let ret = if is_async {
        format!("Promise<{ret_expr}>")
    } else {
        ret_expr.to_string()
    };
    format!("{}({}) => {ret}", generic_decl(generics), params.join(", "))
}

// ── Public entry point ──

/// Render the full `index.ts` for a directory.
#[cfg(test)]
pub(crate) fn render_index_ts(
    body: &LeafBody,
    kids: &BTreeSet<String>,
    is_root: bool,
    runtime_package: &str,
    pool: &SymbolPool,
) -> String {
    render_index_ts_with(
        body,
        kids,
        is_root,
        runtime_package,
        pool,
        pool,
        &[],
        baml_sdkgen_types::ClientMode::Async,
        None,
    )
}

/// [`render_index_ts`], with the native back end's context when it is on.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_index_ts_with(
    body: &LeafBody,
    kids: &BTreeSet<String>,
    is_root: bool,
    runtime_package: &str,
    pool: &SymbolPool,
    projected: &SymbolPool,
    leaf_interfaces: &[baml_sdkgen_types::Name],
    client_mode: baml_sdkgen_types::ClientMode,
    native: Option<&crate::native::NativeCtx>,
) -> String {
    let ctx = TranslateCtx {
        current_leaf: body.leaf.clone(),
        pool,
    };
    let mut state = RenderState::default();
    let callable_child_aliases = body.callable_child_aliases(kids);

    // Render symbol bodies first so the import preamble can be computed.
    let mut body_str = String::new();
    let mut prev: Option<&SortKey> = None;
    for (sym, key) in &body.symbols {
        if prev.is_some() {
            body_str.push('\n');
        }
        render_symbol_ts(
            &mut body_str,
            sym,
            &ctx,
            &mut state,
            &callable_child_aliases,
            runtime_package,
            native,
        );
        prev = Some(key);
    }
    if native.is_some() && !leaf_interfaces.is_empty() {
        render_native_interfaces_ts(
            &mut body_str,
            leaf_interfaces,
            projected,
            client_mode,
            &ctx,
            &mut state,
        );
    }

    state.uses_baml_handle = body_str.contains("_BamlHandle");
    let mut out = String::new();
    write_preamble_ts(
        &mut out,
        &state,
        body,
        kids,
        &callable_child_aliases,
        is_root,
        runtime_package,
        native.is_some(),
    );
    if state.uses_native_call {
        out.push_str(&crate::native::leaf_imports(body.leaf.segments.len()));
    }
    if body_str.contains("_currentTraceContext") {
        let _ = writeln!(
            out,
            "import {{ _currentTraceContext, _currentTraceContextAsync }} from \"{runtime_package}\";"
        );
    }
    if native.is_some() {
        let b3_syms = [
            ("BamlRef", "_BamlRef", false),
            ("BamlInterfaceHandle", "_BamlInterfaceHandle", true),
            ("BamlWeakRef", "_BamlWeakRef", true),
            ("RealizedTy", "_RealizedTy", true),
            ("REF_HANDLE_TOKEN", "_REF_HANDLE_TOKEN", false),
            ("REF_ALLOC_TOKEN", "_REF_ALLOC_TOKEN", false),
            ("ListRef", "_ListRef", true),
            ("MapRef", "_MapRef", true),
            ("TupleRef", "_TupleRef", true),
            ("FutureRef", "_FutureRef", true),
        ];
        let used: Vec<String> = b3_syms
            .iter()
            .filter(|(_, alias, _)| body_str.contains(alias))
            .map(|(orig, alias, is_type)| {
                if *is_type {
                    format!("type {orig} as {alias}")
                } else {
                    format!("{orig} as {alias}")
                }
            })
            .collect();
        if !used.is_empty() {
            let _ = writeln!(
                out,
                "import {{ {} }} from \"{runtime_package}\";",
                used.join(", ")
            );
        }
    }
    if !body_str.is_empty() {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&body_str);
    }
    // Keep empty namespace leaves valid ES/TS modules when re-exported by
    // parent barrels (`export * as host from "./host/index.js"`).
    if out.is_empty() {
        out.push_str("export {};\n");
    }
    out
}

// ── Preamble ──

/// Emit type-only `import type * as <seg0> from "<rel>"` lines for each
/// distinct top-level namespace referenced cross-leaf. Reserved-word
/// segments never reach here in practice (they hold functions, not the
/// classes/enums/aliases that get cross-referenced).
fn cross_leaf_imports(state: &RenderState, leaf: &LeafPath) -> String {
    use crate::translate_ty::ROOT_ALIAS;
    let mut seg0s: BTreeSet<&str> = BTreeSet::new();
    let mut needs_root = false;
    for routed in &state.imports {
        match routed.segments.first() {
            Some(first) => {
                seg0s.insert(first.as_str());
            }
            // Empty routed path = the package root (a root-namespace symbol
            // referenced from a non-root leaf).
            None => needs_root = true,
        }
    }
    let mut out = String::new();
    if needs_root {
        let rel = leaf_module_specifier(leaf, &LeafPath { segments: vec![] });
        let _ = writeln!(out, "import type * as {ROOT_ALIAS} from \"{rel}\";");
    }
    for seg0 in seg0s {
        let rel = leaf_module_specifier(
            leaf,
            &LeafPath {
                segments: vec![seg0.to_string()],
            },
        );
        let _ = writeln!(out, "import type * as {seg0} from \"{rel}\";");
    }
    out
}

fn leaf_module_specifier(from: &LeafPath, to: &LeafPath) -> String {
    let up = "../".repeat(from.segments.len());
    if to.segments.is_empty() {
        if up.is_empty() {
            "./index.js".to_string()
        } else {
            format!("{up}index.js")
        }
    } else {
        let down = to.segments.join("/");
        if up.is_empty() {
            format!("./{down}/index.js")
        } else {
            format!("{up}{down}/index.js")
        }
    }
}

/// Child-namespace re-exports. `export * as <kid>` works for nearly every
/// segment (including `void`), but a reserved word like `default` is not a
/// legal `export * as` alias — bind a mangled local and re-export under the
/// reserved name (legal as an export name).
fn child_namespace_alias(kid: &str, taken: &BTreeSet<String>) -> String {
    // A local binding, so it must not shadow anything the leaf declares.
    let mut alias = format!("__ns_{kid}");
    while taken.contains(&alias) {
        alias.push('_');
    }
    alias
}

fn write_child_reexports(
    out: &mut String,
    kids: &BTreeSet<String>,
    callable_child_aliases: &BTreeMap<String, String>,
    taken: &BTreeSet<String>,
) {
    for kid in kids {
        let child_path = format!("./{kid}/index.js");
        if let Some(local) = callable_child_aliases.get(kid) {
            let _ = writeln!(out, "import * as {local} from \"{child_path}\";");
        } else if is_js_reserved(kid) {
            let local = child_namespace_alias(kid, taken);
            let _ = writeln!(out, "import * as {local} from \"{child_path}\";");
            let _ = writeln!(out, "export {{ {local} as {kid} }};");
        } else {
            let _ = writeln!(out, "export * as {kid} from \"{child_path}\";");
        }
    }
}

fn runtime_import_line(state: &RenderState, extra: &[&str], runtime_package: &str) -> String {
    let mut names: Vec<&str> = Vec::new();
    names.extend_from_slice(extra);
    if state.uses_define_function {
        names.push("defineFunction");
    }
    if state.uses_define_instance {
        names.push("defineInstanceFunction");
    }
    // Type-only import (inline `type` modifier) for the generic `$types` field
    // token. Sorted alongside the value imports; TS accepts a mixed
    // value/type-only named import.
    if state.uses_baml_type {
        names.push("type BamlType");
        names.push("type BamlTypeToken");
    } else if state.uses_baml_type_handle {
        names.push("type BamlType");
    }
    if names.is_empty() {
        return String::new();
    }
    names.sort_unstable();
    format!(
        "import {{ {} }} from \"{runtime_package}\";\n",
        names.join(", ")
    )
}

#[allow(clippy::too_many_arguments)]
fn write_preamble_ts(
    out: &mut String,
    state: &RenderState,
    body: &LeafBody,
    kids: &BTreeSet<String>,
    callable_child_aliases: &BTreeMap<String, String>,
    is_root: bool,
    runtime_package: &str,
    native: bool,
) {
    if state.uses_define_function || state.uses_define_instance || state.uses_native_call {
        let up = "../".repeat(body.leaf.segments.len());
        let prefix = if up.is_empty() { "./" } else { &up };
        let _ = writeln!(
            out,
            "import type {{ BamlOptions }} from \"{prefix}_invocation.js\";"
        );
    }
    if state.uses_baml_handle {
        let _ = writeln!(
            out,
            "import type {{ BamlHandle as _BamlHandle }} from \"{runtime_package}\";"
        );
    }
    if state.uses_baml_reference {
        let _ = writeln!(
            out,
            "import {{ BamlReference as _BamlReference }} from \"{runtime_package}\";"
        );
    }
    if is_root && native {
        // No engine to start: the library loads on the first call.
        out.push_str(&runtime_import_line(state, &[], runtime_package));
        out.push_str(&crate::native::root_preamble(&crate::native::bound_names(
            body, kids,
        )));
        out.push_str(&cross_leaf_imports(state, &body.leaf));
        if !kids.is_empty() {
            out.push('\n');
            write_child_reexports(out, kids, callable_child_aliases, &body.local_names());
        }
    } else if is_root {
        out.push_str(&runtime_import_line(
            state,
            &["initializeRuntimeFromBlob", "setTypeMap"],
            runtime_package,
        ));
        out.push_str("import * as _inlinedbaml from \"./_inlinedbaml.js\";\n");
        out.push_str("import { _TYPE_MAP } from \"./_typemap.js\";\n");
        out.push_str(&cross_leaf_imports(state, &body.leaf));
        out.push('\n');
        out.push_str("initializeRuntimeFromBlob(_inlinedbaml.BYTECODE, _inlinedbaml.BAML_TOML);\n");
        out.push_str("setTypeMap(_TYPE_MAP);\n");
        if !kids.is_empty() {
            out.push('\n');
            write_child_reexports(out, kids, callable_child_aliases, &body.local_names());
        }
    } else {
        out.push_str(&runtime_import_line(state, &[], runtime_package));
        out.push_str(&cross_leaf_imports(state, &body.leaf));
        write_child_reexports(out, kids, callable_child_aliases, &body.local_names());
    }
}

// ── Per-symbol rendering ──

fn render_symbol_ts(
    out: &mut String,
    sym: &EmittedSymbol,
    ctx: &TranslateCtx,
    state: &mut RenderState,
    callable_child_aliases: &BTreeMap<String, String>,
    runtime_package: &str,
    native: Option<&crate::native::NativeCtx>,
) {
    match sym {
        EmittedSymbol::Class(c) => match c.crossing {
            ClassCrossing::Opaque => render_reference_class_ts(out, c, ctx, state, native),
            ClassCrossing::HostValue => {
                unreachable!("`build_emitted` emits no definition for a host value")
            }
            ClassCrossing::Fields
            | ClassCrossing::Stream
            | ClassCrossing::FunctionSpec
            | ClassCrossing::Media(_)
            | ClassCrossing::Prompt => {
                if let Some(rust_name) = runtime_owned_reexport_name(c) {
                    render_media_reexport_ts(out, &c.name, rust_name, runtime_package);
                } else {
                    render_class_ts(out, c, ctx, state, native);
                }
            }
        },
        EmittedSymbol::Enum(e) => render_enum(out, e),
        EmittedSymbol::TypeAlias(a) => render_type_alias(out, a, ctx, state, native.is_some()),
        EmittedSymbol::Function(f) => render_function_ts(
            out,
            f,
            ctx,
            state,
            callable_child_aliases.get(&f.name).map(String::as_str),
            native,
        ),
    }
}

fn render_media_reexport_ts(out: &mut String, local: &str, rust_name: &str, runtime_package: &str) {
    // Import-then-export (rather than a bare `export { … } from`) so the
    // aliased name is also a usable LOCAL binding: other symbols in the same
    // leaf (e.g. `baml.llm` functions returning `Stream<…>`) reference it. A
    // bare re-export would only create an export, not a local binding. The
    // class binding is both a value (constructors, `instanceof`) and a type,
    // so no separate `export type` is needed (that would conflict, TS2484).
    let _ = writeln!(
        out,
        "import {{ {rust_name} as {local} }} from \"{runtime_package}\";"
    );
    let _ = writeln!(out, "export {{ {local} }};");
}

fn render_enum(out: &mut String, e: &TypeScriptEnum) {
    write_enum_doc(out, e);
    let _ = writeln!(out, "export enum {} {{", e.name);
    for v in &e.variants {
        let _ = writeln!(out, "  {} = {},", v.ident, crate::ts_string(&v.value));
    }
    out.push_str("}\n");
}

fn render_type_alias(
    out: &mut String,
    a: &TypeScriptTypeAlias,
    ctx: &TranslateCtx,
    state: &mut RenderState,
    native: bool,
) {
    let rhs = if native {
        crate::translate_ty::translate_native_ty(&a.resolves_to, ctx, true)
    } else {
        translate_ty(&a.resolves_to, ctx)
    };
    state.merge(&rhs);
    // TS resolves recursive aliases natively; same shape for both.
    let _ = writeln!(out, "export type {} = {};", a.name, rhs.expr);
}

fn render_class_ts(
    out: &mut String,
    c: &TypeScriptClass,
    ctx: &TranslateCtx,
    state: &mut RenderState,
    native: Option<&crate::native::NativeCtx>,
) {
    // Native Bridge3 single-type handle-only class: emit ONLY
    // `export class Foo extends _BamlRef` (no plain data class, no `*Ref`).
    if native.is_some()
        && c.crossing == baml_sdkgen_types::ClassCrossing::Fields
        && runtime_owned_reexport_name(c).is_none()
    {
        render_native_class_ts(out, c, ctx, state, native);
        return;
    }

    write_class_doc(out, c);
    let generics = generic_decl(&c.generic_params);

    // Translate each property type once; reuse for field + constructor. A
    // nullable field's key is optional (`name?: T | null`): the runtime reads
    // an omitted nullable field as `null`, so callers may leave it out of the
    // constructor init or of a plain object passed where the class is expected.
    // Reading the property is then typed `T | null | undefined`, although a
    // value decoded from BAML always carries the key.
    let props: Vec<(&str, bool, TranslatedType)> = c
        .properties
        .iter()
        .map(|p| {
            let t = translate_ty(&p.ty, ctx);
            state.merge(&t);
            (p.name.as_str(), p.nullable, t)
        })
        .collect();

    // A generic class carries its concrete TypeVar bindings in an optional
    // `$types` field — the value-level type channel the inbound encoder reads to
    // build `class_ty` (TS erases generics, so the metadata Python recovers from
    // Pydantic must be spelled explicitly here). It is optional: an absent
    // binding lowers to the unknown/top type at encode time.
    let is_generic = !c.generic_params.is_empty();
    let types_field = is_generic.then(|| {
        let fields = c
            .generic_params
            .iter()
            .map(|p| format!("{p}?: BamlType | BamlTypeToken"))
            .collect::<Vec<_>>()
            .join("; ");
        format!("{{ {fields} }}")
    });

    let _ = writeln!(out, "export class {}{generics} {{", c.name);
    for (name, nullable, t) in &props {
        // Nullable fields are optional (`?`). The rest use `!`, the
        // definite-assignment assertion: they are populated via the
        // constructor's `Object.assign`, which tsc's flow analysis can't see.
        let marker = if *nullable { "?" } else { "!" };
        let _ = writeln!(out, "  {name}{marker}: {};", t.expr);
    }
    if let Some(types_ty) = &types_field {
        state.uses_baml_type = true;
        let _ = writeln!(out, "  $types?: {types_ty};");
    }

    // Constructor.
    if props.is_empty() && types_field.is_none() {
        out.push_str("  constructor(init: {}) {\n    Object.assign(this, init);\n  }\n");
    } else {
        out.push_str("  constructor(init: {\n");
        for (name, nullable, t) in &props {
            let marker = if *nullable { "?" } else { "" };
            let _ = writeln!(out, "    {name}{marker}: {};", t.expr);
        }
        if let Some(types_ty) = &types_field {
            let _ = writeln!(out, "    $types?: {types_ty};");
        }
        out.push_str("  }) {\n    Object.assign(this, init);\n  }\n");
    }

    // Static `$generic`: the TypeVar names in declaration order, read back by
    // the inbound encoder to position the `$types` bindings as `class_ty` args.
    if is_generic {
        let params = c
            .generic_params
            .iter()
            .map(|p| crate::ts_string(p))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(out, "  static readonly $generic = [{params}] as const;");
    }

    // Static + instance method bindings, as class fields.
    for m in &c.static_methods {
        render_method_binding_ts(out, m, &c.generic_params, ctx, state, native);
    }
    for m in &c.instance_methods {
        render_method_binding_ts(out, m, &c.generic_params, ctx, state, native);
    }
    render_views_ts(out, c, ctx, state, native);

    out.push_str("}\n");
}

fn render_native_class_ts(
    out: &mut String,
    c: &TypeScriptClass,
    ctx: &TranslateCtx,
    state: &mut RenderState,
    native: Option<&crate::native::NativeCtx>,
) {
    write_class_doc(out, c);
    let generics = generic_decl(&c.generic_params);
    let is_generic = !c.generic_params.is_empty();
    let qn = baml_sdkgen_types::describe_name(&c.source);
    let _ = writeln!(out, "export class {}{generics} extends _BamlRef {{", c.name);
    let _ = writeln!(
        out,
        "  static override $bamlQn = {};",
        crate::ts_string(&qn)
    );
    if is_generic {
        let params = c
            .generic_params
            .iter()
            .map(|p| crate::ts_string(p))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(out, "  static readonly $generic = [{params}] as const;");
    }

    let mut props: Vec<(&str, &str, bool, TranslatedType, TranslatedType)> = Vec::new();
    for p in &c.properties {
        let inp = crate::translate_ty::translate_native_ty(&p.ty, ctx, false);
        let out_t = crate::translate_ty::translate_native_ty(&p.ty, ctx, true);
        state.merge(&inp);
        state.merge(&out_t);
        props.push((
            p.name.as_str(),
            p.wire_name.as_str(),
            p.nullable,
            inp,
            out_t,
        ));
    }

    let types_field = is_generic.then(|| {
        state.uses_baml_type = true;
        let fields = c
            .generic_params
            .iter()
            .map(|p| format!("{p}: BamlType | BamlTypeToken"))
            .collect::<Vec<_>>()
            .join("; ");
        format!("{{ {fields} }}")
    });

    if c.constructible {
        if props.is_empty() && types_field.is_none() {
            out.push_str("  constructor(init?: {});\n");
        } else {
            out.push_str("  constructor(init: {\n");
            for (name, _, nullable, inp, _) in &props {
                let marker = if *nullable { "?" } else { "" };
                let _ = writeln!(out, "    {name}{marker}: {};", inp.expr);
            }
            if let Some(types_ty) = &types_field {
                let _ = writeln!(out, "    $types: {types_ty};");
            }
            out.push_str("  });\n");
        }
    }
    out.push_str("  /** @internal */\n");
    out.push_str(
        "  constructor(token: typeof _REF_HANDLE_TOKEN, st: any, hid: bigint, realizedTy?: _RealizedTy | null, descTy?: any, rtid?: number | null);\n",
    );
    out.push_str("  constructor(initOrToken?: any, st?: any, hid?: bigint, realizedTy?: _RealizedTy | null, descTy?: any, rtid?: number | null) {\n");
    out.push_str("    if (initOrToken === _REF_HANDLE_TOKEN) {\n");
    out.push_str("      super(_REF_HANDLE_TOKEN, st, hid, realizedTy, descTy, undefined, undefined, rtid);\n");
    out.push_str("    } else {\n");
    if c.constructible {
        let has_renamed_field = props.iter().any(|(name, wire, ..)| name != wire);
        if has_renamed_field {
            let mut allowed_keys: Vec<String> = props
                .iter()
                .map(|(name, ..)| crate::ts_string(name))
                .collect();
            if is_generic {
                allowed_keys.push("\"$types\"".to_string());
            }
            let _ = writeln!(
                out,
                "      if (initOrToken !== null && typeof initOrToken === \"object\") {{\n\
                 \x20       const $allowed = new Set([{}]);\n\
                 \x20       for (const $k of Object.keys(initOrToken)) {{\n\
                 \x20         if (!$allowed.has($k)) throw new TypeError(\"{}: unknown field \" + JSON.stringify($k));\n\
                 \x20       }}\n\
                 \x20     }}",
                allowed_keys.join(", "),
                c.name,
            );
            let mut entries = Vec::with_capacity(props.len() + usize::from(is_generic));
            for (name, wire, ..) in &props {
                let w = crate::ts_string(wire);
                let n = crate::ts_string(name);
                entries.push(format!("[{w}]: initOrToken?.[{n}]"));
            }
            if is_generic {
                entries.push("$types: initOrToken?.$types".to_string());
            }
            let _ = writeln!(
                out,
                "      super(_REF_ALLOC_TOKEN, new.target, {{ {} }});",
                entries.join(", ")
            );
        } else {
            out.push_str("      super(_REF_ALLOC_TOKEN, new.target, initOrToken ?? {});\n");
        }
    } else {
        let _ = writeln!(
            out,
            "      throw new TypeError({} + \" cannot be constructed directly from TypeScript\");",
            crate::ts_string(&c.name)
        );
    }
    out.push_str("    }\n");
    out.push_str("  }\n");

    let _ = writeln!(
        out,
        "  override downgrade(): _BamlWeakRef<{}{generics}> {{\n    return super.downgrade() as _BamlWeakRef<{}{generics}>;\n  }}",
        c.name, c.name
    );

    let occupied: BTreeSet<&str> = c
        .static_methods
        .iter()
        .chain(&c.instance_methods)
        .map(|m| m.name.as_str())
        .chain([
            "downgrade",
            "release",
            "repr",
            "equals",
            "toString",
            "realizedType",
            "asConcrete",
        ])
        .collect();
    for (name, wire, _, inp, out_t) in &props {
        if occupied.contains(name) {
            continue;
        }
        let wire_lit = crate::ts_string(wire);
        let _ = writeln!(
            out,
            "  get {name}(): {} {{\n    return this._fieldGet({wire_lit}) as {};\n  }}",
            out_t.expr, out_t.expr
        );
        let _ = writeln!(
            out,
            "  set {name}(value: {}) {{\n    this._fieldSet({wire_lit}, value);\n  }}",
            inp.expr
        );
    }

    for m in &c.static_methods {
        render_method_binding_ts(out, m, &c.generic_params, ctx, state, native);
    }
    for m in &c.instance_methods {
        render_method_binding_ts(out, m, &c.generic_params, ctx, state, native);
    }
    render_views_ts(out, c, ctx, state, native);
    out.push_str("}\n");
}

/// A class the engine keeps for itself (`reflect.Package`, …): an instance
/// crosses as a reference to the engine's own, which the runtime's decoder
/// wraps in this class. So it has no public constructor and no fields (its
/// declared fields are the runtime's internals), only its methods, which send
/// the reference as the receiver.
///
/// A generic one lists its params in `$generic`, as a generic data class does.
/// The decoder fills the reference's `$types` from the class type the engine
/// sent with it, so an instance method binds the class's params from its
/// receiver.
fn render_reference_class_ts(
    out: &mut String,
    c: &TypeScriptClass,
    ctx: &TranslateCtx,
    state: &mut RenderState,
    native: Option<&crate::native::NativeCtx>,
) {
    state.uses_baml_reference = true;
    write_doc_with_raises(out, c.docstring.as_deref(), &[]);
    let generics = generic_decl(&c.generic_params);
    let _ = writeln!(
        out,
        "export class {}{generics} extends _BamlReference {{",
        c.name
    );
    if !c.generic_params.is_empty() {
        let params = c
            .generic_params
            .iter()
            .map(|p| crate::ts_string(p))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(out, "  static readonly $generic = [{params}] as const;");
    }
    for m in &c.static_methods {
        render_method_binding_ts(out, m, &c.generic_params, ctx, state, native);
    }
    for m in &c.instance_methods {
        render_method_binding_ts(out, m, &c.generic_params, ctx, state, native);
    }
    out.push_str("}\n");
}

/// The generic params a method's surface function-type should declare. A
/// STATIC member cannot reference the class's type parameters (TS2302), so a
/// static method on a generic class re-declares them as its own fresh params.
/// An instance method has the class params already in scope.
fn method_sig_generics(m: &TypeScriptMethodBinding, class_generics: &[String]) -> Vec<String> {
    match m.kind {
        MethodKind::Static => {
            let mut g = class_generics.to_vec();
            g.extend(m.generic_params.iter().cloned());
            g
        }
        MethodKind::Instance => m.generic_params.clone(),
    }
}

/// Translate a binding's surface params (skipping the synthetic `self`
/// receiver for instance methods) and return type.
fn binding_surface<'a>(
    m: &'a TypeScriptMethodBinding,
    ctx: &TranslateCtx,
    state: &mut RenderState,
    use_bridge3: bool,
) -> (
    Vec<&'a str>,
    Vec<TranslatedType>,
    Vec<Option<FunctionArgumentDefault>>,
    TranslatedType,
) {
    let surface_names: Vec<&str> = m
        .required_args
        .iter()
        .map(|arg| arg.name.as_str())
        .chain(m.optional_args.iter().map(|arg| arg.name.as_str()))
        .collect();

    let mut tys: Vec<TranslatedType> = m
        .required_args
        .iter()
        .map(|arg| {
            let tt = if use_bridge3 {
                crate::translate_ty::translate_native_ty(&arg.ty, ctx, false)
            } else {
                translate_ty(&arg.ty, ctx)
            };
            state.merge(&tt);
            tt
        })
        .collect();
    tys.extend(m.optional_args.iter().map(|arg| {
        let tt = if use_bridge3 {
            crate::translate_ty::translate_native_ty(&arg.ty, ctx, false)
        } else {
            translate_ty(&arg.ty, ctx)
        };
        state.merge(&tt);
        tt
    }));

    let ret = if use_bridge3 {
        crate::translate_ty::translate_native_ty(&m.return_ty, ctx, true)
    } else {
        crate::translate_ty::translate_return_ty(&m.return_ty, ctx)
    };
    state.merge(&ret);

    let defaults = vec![None; m.required_args.len()]
        .into_iter()
        .chain(m.optional_args.iter().map(|arg| Some(arg.default.clone())))
        .collect();

    (surface_names, tys, defaults, ret)
}

/// The surface type of a method binding (`(name: string, $opts?) =>
/// Promise<string>`).
fn method_sig(
    m: &TypeScriptMethodBinding,
    class_generics: &[String],
    native: bool,
    ctx: &TranslateCtx,
    state: &mut RenderState,
) -> String {
    let (names, tys, defaults, ret) = binding_surface(m, ctx, state, native);
    let is_async = m.mode == SyncAsync::Async;
    let sig_generics = method_sig_generics(m, class_generics);
    let type_binding_params: &[String] = match m.kind {
        MethodKind::Static if native => &sig_generics,
        _ => &m.generic_params,
    };
    if !type_binding_params.is_empty() {
        state.uses_baml_type = true;
    }
    fn_type_sig(
        &sig_generics,
        type_binding_params,
        &names,
        &tys,
        &defaults,
        &ret.expr,
        is_async,
    )
}

/// The class's `upcast`: one overload per plain interface it implements
/// (a generic interface's takes its arguments as BAML writes them:
/// `num.upcast(Into, "string")`), returning an object with every method of
/// that implementation, called on this instance.
fn render_views_ts(
    out: &mut String,
    c: &TypeScriptClass,
    ctx: &TranslateCtx,
    state: &mut RenderState,
    native: Option<&crate::native::NativeCtx>,
) {
    if c.views.is_empty() {
        return;
    }
    let occupied: std::collections::HashSet<&str> = c
        .properties
        .iter()
        .map(|p| p.name.as_str())
        .chain(c.instance_methods.iter().map(|m| m.name.as_str()))
        .collect();
    let mut upcast_name = "upcast".to_string();
    while occupied.contains(upcast_name.as_str()) {
        upcast_name.push('_');
    }
    let mut bodies = Vec::new();
    for v in &c.views {
        let token = translate_ty(
            &baml_sdkgen_types::Ty::Class(v.interface.clone(), Vec::new().into()),
            ctx,
        );
        state.merge(&token);
        let mut fields = Vec::new();
        let mut entries = String::new();
        for m in &v.instance_methods {
            fields.push(format!(
                "readonly {}: {}",
                m.name,
                method_sig(m, &c.generic_params, native.is_some(), ctx, state)
            ));
            // The binding as a class field (`  name = <expr>;`), as an
            // object-literal entry: arrow functions keep `this`, the instance.
            let mut field = String::new();
            render_method_binding_ts(&mut field, m, &c.generic_params, ctx, state, native);
            for line in field.lines() {
                let line = line.strip_prefix("  ").unwrap_or(line);
                match line.split_once(" = ") {
                    Some((name, rhs)) if !name.contains(' ') || name.starts_with("static ") => {
                        let rhs = rhs.strip_suffix(';').unwrap_or(rhs);
                        let _ = writeln!(entries, "        {name}: {rhs},");
                    }
                    _ => {
                        let _ = writeln!(entries, "        {line}");
                    }
                }
            }
        }
        let is_native_ref = native.is_some()
            && c.crossing == baml_sdkgen_types::ClassCrossing::Fields
            && runtime_owned_reexport_name(c).is_none();
        if is_native_ref {
            let method_names: std::collections::HashSet<&str> =
                v.instance_methods.iter().map(|m| m.name.as_str()).collect();
            let class_scope: std::collections::HashSet<&str> =
                c.generic_params.iter().map(String::as_str).collect();
            for f in &v.fields {
                if method_names.contains(f.name.as_str()) {
                    continue;
                }
                let clean_ty = erase_unbound_type_vars(&f.ty, &class_scope);
                let f_ty = crate::translate_ty::translate_native_ty(&clean_ty, ctx, true);
                state.merge(&f_ty);
                fields.push(format!("{}: {}", f.name, f_ty.expr));
                let iqn = crate::ts_string(&f.iface_qn);
                let fname = crate::ts_string(&f.name);
                let _ = writeln!(
                    entries,
                    "        get {}() {{ return self._ifaceFieldGet({iqn}, {fname}); }},",
                    f.name
                );
                let _ = writeln!(
                    entries,
                    "        set {}(value: any) {{ self._ifaceFieldSet({iqn}, {fname}, value); }},",
                    f.name
                );
            }
            let generics = generic_decl(&c.generic_params);
            let self_ty = format!("{}{generics}", c.name);
            fields.push(format!("readonly $bamlTarget: {self_ty}"));
            fields.push("readonly $bamlRealizedTy: _RealizedTy".to_string());
            fields.push("readonly realizedType: () => _RealizedTy".to_string());
            fields.push(format!(
                "readonly asConcrete: {{ (): {self_ty}; <C extends _BamlRef>(ctor: abstract new (...args: any[]) => C, ...typeArgs: BamlTypeToken[]): C | null }}"
            ));
            state.uses_baml_type = true;
            entries.push_str("        $bamlTarget: self,\n");
            entries.push_str("        get $bamlRealizedTy() { return self.$bamlRealizedTy; },\n");
            entries.push_str("        realizedType: () => self.realizedType(),\n");
            entries.push_str("        asConcrete: (ctor?: any, ...typeArgs: any[]) => (ctor === undefined ? self : self.asConcrete(ctor, ...typeArgs)),\n");
        }
        let ty = format!("{{ {} }}", fields.join("; "));
        let mut args = String::new();
        for (i, a) in v.args.iter().enumerate() {
            let _ = write!(args, ", arg{i}: {}", crate::ts_string(a));
        }
        let _ = writeln!(
            out,
            "  /** This object through `{}` (BAML's `upcast<{}>()`). */\n  {upcast_name}(iface: typeof {}{args}): {ty};",
            v.interface_text, v.interface_text, token.expr
        );
        bodies.push((v, entries));
    }
    let needs_self = native.is_some()
        && c.crossing == baml_sdkgen_types::ClassCrossing::Fields
        && runtime_owned_reexport_name(c).is_none();
    let self_decl = if needs_self {
        "    const self = this;\n"
    } else {
        ""
    };
    let _ = writeln!(
        out,
        "  {upcast_name}(iface: {{ readonly __baml_interface_fqn__: string }}, ...args: string[]): object {{\n{self_decl}    switch ($rt.viewKey(iface, args)) {{"
    );
    let mut keys = Vec::new();
    for (v, entries) in bodies {
        let key = std::iter::once(v.interface_key.clone())
            .chain(v.args.iter().cloned())
            .collect::<Vec<_>>()
            .join(" ");
        let _ = writeln!(
            out,
            "      case {}:\n        return {{\n{entries}        }};",
            crate::ts_string(&key)
        );
        keys.push(crate::ts_string(&key));
    }
    let _ = writeln!(
        out,
        "    }}\n    return $rt.notImplemented(this, iface, args, [{}]);\n  }}",
        keys.join(", ")
    );
    state.uses_native_call = true;
}

struct CollectedIfaceField<'a> {
    field: &'a baml_sdkgen_types::ClassProperty,
    #[allow(dead_code)]
    ty: baml_sdkgen_types::Ty,
}

struct CollectedIfaceMethod<'a> {
    def_iface: &'a baml_sdkgen_types::Interface,
    method: &'a baml_sdkgen_types::InterfaceMethod,
    /// Arguments for `def_iface.generic_params` expressed in terms of the root
    /// interface's `generic_params`.
    def_args: Vec<baml_sdkgen_types::Ty>,
    /// Substitution map from `def_iface.generic_params` to `def_args`.
    subst: std::collections::HashMap<String, baml_sdkgen_types::Ty>,
}

fn collect_ts_interface_members<'a>(
    iface_name: &baml_sdkgen_types::Name,
    projected: &'a SymbolPool,
) -> (Vec<CollectedIfaceField<'a>>, Vec<CollectedIfaceMethod<'a>>) {
    let mut visited = std::collections::HashSet::new();
    let mut seen_fields = std::collections::HashSet::new();
    let mut seen_methods = std::collections::HashSet::new();
    let mut fields = Vec::new();
    let mut methods = Vec::new();
    let mut queue: std::collections::VecDeque<(
        baml_sdkgen_types::Name,
        Vec<baml_sdkgen_types::Ty>,
        std::collections::HashMap<String, baml_sdkgen_types::Ty>,
    )> = std::collections::VecDeque::new();
    let root_args: Vec<baml_sdkgen_types::Ty> = match projected.get(iface_name) {
        Some(baml_sdkgen_types::Symbol::Interface(iface)) => iface
            .generic_params
            .iter()
            .enumerate()
            .map(|(i, p)| {
                baml_sdkgen_types::Ty::TypeVar(baml_sdkgen_types::ParamTy::new(
                    u32::try_from(i).expect("generic param index fits in u32"),
                    p.clone(),
                ))
            })
            .collect(),
        _ => Vec::new(),
    };
    queue.push_back((
        iface_name.clone(),
        root_args,
        std::collections::HashMap::new(),
    ));
    while let Some((cur, cur_args, cur_subst)) = queue.pop_front() {
        if !visited.insert(cur.clone()) {
            continue;
        }
        let Some(baml_sdkgen_types::Symbol::Interface(iface)) = projected.get(&cur) else {
            continue;
        };
        for f in &iface.fields {
            if seen_fields.insert(f.name.as_str().to_string()) {
                fields.push(CollectedIfaceField {
                    field: f,
                    ty: crate::substitute_ty(&f.ty, &cur_subst),
                });
            }
        }
        for m in &iface.methods {
            if m.is_instance && seen_methods.insert(m.function.name.as_str().to_string()) {
                methods.push(CollectedIfaceMethod {
                    def_iface: iface,
                    method: m,
                    def_args: cur_args.clone(),
                    subst: cur_subst.clone(),
                });
            }
        }
        for req in &iface.requires {
            let next_args: Vec<baml_sdkgen_types::Ty> = req
                .args
                .iter()
                .map(|a| crate::substitute_ty(a, &cur_subst))
                .collect();
            let mut next_subst = std::collections::HashMap::new();
            if let Some(baml_sdkgen_types::Symbol::Interface(req_iface)) = projected.get(&req.name)
            {
                for (param, arg) in req_iface.generic_params.iter().zip(next_args.iter()) {
                    next_subst.insert(param.as_str().to_string(), arg.clone());
                }
            }
            queue.push_back((req.name.clone(), next_args, next_subst));
        }
    }
    (fields, methods)
}

fn erase_unbound_type_vars(
    ty: &baml_sdkgen_types::Ty,
    in_scope: &std::collections::HashSet<&str>,
) -> baml_sdkgen_types::Ty {
    use baml_sdkgen_types::Ty;
    match ty {
        Ty::TypeVar(p) if !in_scope.contains(p.name().as_str()) => Ty::Unknown,
        Ty::List(inner) => Ty::List(Box::new(erase_unbound_type_vars(inner, in_scope))),
        Ty::Map { key, value, .. } => Ty::Map {
            key: Box::new(erase_unbound_type_vars(key, in_scope)),
            value: Box::new(erase_unbound_type_vars(value, in_scope)),
        },
        Ty::Tuple(items) => Ty::Tuple(
            items
                .iter()
                .map(|t| erase_unbound_type_vars(t, in_scope))
                .collect(),
        ),
        Ty::Union(items) => Ty::Union(
            items
                .iter()
                .map(|t| erase_unbound_type_vars(t, in_scope))
                .collect(),
        ),
        Ty::Class(n, args) => Ty::Class(
            n.clone(),
            args.iter()
                .map(|t| erase_unbound_type_vars(t, in_scope))
                .collect(),
        ),
        Ty::Interface(n, args, assoc) => Ty::Interface(
            n.clone(),
            args.iter()
                .map(|t| erase_unbound_type_vars(t, in_scope))
                .collect(),
            assoc
                .iter()
                .map(|(k, v)| (k.clone(), erase_unbound_type_vars(v, in_scope)))
                .collect(),
        ),
        Ty::Future(ok, err) => Ty::Future(
            Box::new(erase_unbound_type_vars(ok, in_scope)),
            Box::new(erase_unbound_type_vars(err, in_scope)),
        ),
        Ty::Function {
            params,
            ret,
            throws,
        } => Ty::Function {
            params: params
                .iter()
                .map(|p| baml_sdkgen_types::CallableParam {
                    name: p.name.clone(),
                    ty: erase_unbound_type_vars(&p.ty, in_scope),
                    mode: p.mode,
                })
                .collect(),
            ret: Box::new(erase_unbound_type_vars(ret, in_scope)),
            throws: Box::new(erase_unbound_type_vars(throws, in_scope)),
        },
        other => other.clone(),
    }
}

#[allow(clippy::too_many_arguments)]
fn render_iface_method_sig_ts(
    m: &baml_sdkgen_types::InterfaceMethod,
    self_ty: Option<&str>,
    iface_tparams: &[String],
    include_iface_tparams: bool,
    subst: &std::collections::HashMap<String, baml_sdkgen_types::Ty>,
    is_async: bool,
    ctx: &TranslateCtx,
    state: &mut RenderState,
) -> String {
    let mut sig_tparams: Vec<String> = Vec::new();
    if include_iface_tparams {
        sig_tparams.extend(iface_tparams.iter().cloned());
    }
    for mp in &m.function.generic_params {
        let s = mp.as_str().to_string();
        if !sig_tparams.contains(&s) && (include_iface_tparams || !iface_tparams.contains(&s)) {
            sig_tparams.push(s);
        }
    }
    let in_scope: std::collections::HashSet<&str> = iface_tparams
        .iter()
        .map(String::as_str)
        .chain(sig_tparams.iter().map(String::as_str))
        .collect();
    let mut method_subst = subst.clone();
    for mp in &m.function.generic_params {
        method_subst.remove(mp.as_str());
    }

    let mut raw_req_names: Vec<&str> = Vec::new();
    let mut req_tys: Vec<String> = Vec::new();
    if let Some(st) = self_ty {
        raw_req_names.push("self");
        req_tys.push(st.to_string());
    }
    let mut opt_fields = Vec::new();
    for arg in &m.function.arguments {
        let sub_ty = crate::substitute_ty(&arg.ty, &method_subst);
        let clean_ty = erase_unbound_type_vars(&sub_ty, &in_scope);
        let ty = crate::translate_ty::translate_native_ty(&clean_ty, ctx, false);
        state.merge(&ty);
        let name = arg.name.as_str();
        if arg.default.is_some() {
            opt_fields.push(format!(
                "{}?: {} | undefined",
                option_field_name(name),
                ty.expr
            ));
        } else {
            raw_req_names.push(name);
            req_tys.push(ty.expr);
        }
    }
    let req_names = safe_required_param_names(&raw_req_names, true);
    let mut params: Vec<String> = req_names
        .into_iter()
        .zip(req_tys)
        .map(|(name, ty)| format!("{name}: {ty}"))
        .collect();
    opt_fields.push("$baml?: BamlOptions | undefined".to_string());
    if !sig_tparams.is_empty() {
        state.uses_baml_type = true;
        let bindings = sig_tparams
            .iter()
            .map(|p| format!("{p}?: BamlType | BamlTypeToken"))
            .collect::<Vec<_>>()
            .join("; ");
        opt_fields.push(format!("$types?: {{ {bindings} }} | undefined"));
    }
    params.push(format!(
        "$opts?: {{ {} }} | undefined",
        opt_fields.join("; ")
    ));
    let sub_ret = crate::substitute_ty(&m.function.return_type, &method_subst);
    let clean_ret = erase_unbound_type_vars(&sub_ret, &in_scope);
    let ret = crate::translate_ty::translate_native_ty(&clean_ret, ctx, true);
    state.merge(&ret);
    let ret_expr = if is_async {
        format!("Promise<{}>", ret.expr)
    } else {
        ret.expr
    };
    let gen_decl = generic_decl(&sig_tparams);
    format!("{gen_decl}({}) => {ret_expr}", params.join(", "))
}

fn render_native_interfaces_ts(
    out: &mut String,
    leaf_interfaces: &[baml_sdkgen_types::Name],
    projected: &SymbolPool,
    client_mode: baml_sdkgen_types::ClientMode,
    ctx: &TranslateCtx,
    state: &mut RenderState,
) {
    let is_async = client_mode == baml_sdkgen_types::ClientMode::Async;
    let mode_s = if is_async { "async" } else { "sync" };
    state.uses_native_call = true;

    for name in leaf_interfaces {
        let bare = name.name().as_str();
        let fqn = name.render_dotted(false);
        let qn = baml_sdkgen_types::describe_name(name);
        let iface_opt = match projected.get(name) {
            Some(baml_sdkgen_types::Symbol::Interface(i)) => Some(i),
            _ => None,
        };
        let iface_tparams: Vec<String> = iface_opt
            .map(|i| {
                i.generic_params
                    .iter()
                    .map(|p| p.as_str().to_string())
                    .collect()
            })
            .unwrap_or_default();
        let iface_scope: std::collections::HashSet<&str> =
            iface_tparams.iter().map(String::as_str).collect();
        let generics = generic_decl(&iface_tparams);
        let self_ty = format!("{bare}{generics}");

        let own_member_names: std::collections::HashSet<&str> = iface_opt
            .map(|iface| {
                iface
                    .fields
                    .iter()
                    .map(|f| f.name.as_str())
                    .chain(
                        iface
                            .methods
                            .iter()
                            .filter(|m| m.is_instance)
                            .map(|m| m.function.name.as_str()),
                    )
                    .collect()
            })
            .unwrap_or_default();

        let extends = if let Some(iface) = iface_opt
            && !iface.requires.is_empty()
        {
            let bases: Vec<String> = iface
                .requires
                .iter()
                .map(|req| {
                    let clean_args: Box<[baml_sdkgen_types::Ty]> = req
                        .args
                        .iter()
                        .map(|a| erase_unbound_type_vars(a, &iface_scope))
                        .collect();
                    let req_ty = baml_sdkgen_types::Ty::Interface(
                        req.name.clone(),
                        clean_args,
                        Box::new([]),
                    );
                    let t = crate::translate_ty::translate_native_ty(&req_ty, ctx, true);
                    state.merge(&t);
                    let (req_fields, req_methods) =
                        collect_ts_interface_members(&req.name, projected);
                    let mut overlaps: Vec<String> = req_fields
                        .iter()
                        .map(|f| f.field.name.as_str())
                        .chain(
                            req_methods
                                .iter()
                                .map(|cm| cm.method.function.name.as_str()),
                        )
                        .filter(|n| own_member_names.contains(n))
                        .map(crate::ts_string)
                        .collect();
                    overlaps.sort();
                    overlaps.dedup();
                    if overlaps.is_empty() {
                        t.expr
                    } else {
                        format!("Omit<{}, {}>", t.expr, overlaps.join(" | "))
                    }
                })
                .collect();
            bases.join(", ")
        } else {
            "_BamlInterfaceHandle".to_string()
        };

        let _ = writeln!(out, "\n/** Bridge3 handle interface `{fqn}`. */");
        let _ = writeln!(
            out,
            "export interface {bare}{generics} extends {extends} {{"
        );
        if let Some(iface) = iface_opt {
            let own_method_names: std::collections::HashSet<&str> = iface
                .methods
                .iter()
                .filter(|m| m.is_instance)
                .map(|m| m.function.name.as_str())
                .collect();
            for f in &iface.fields {
                if own_method_names.contains(f.name.as_str()) {
                    continue;
                }
                let clean_ty = erase_unbound_type_vars(&f.ty, &iface_scope);
                let ty = crate::translate_ty::translate_native_ty(&clean_ty, ctx, true);
                state.merge(&ty);
                let _ = writeln!(out, "  {}: {};", f.name.as_str(), ty.expr);
            }
            let empty_subst = std::collections::HashMap::new();
            for m in iface.methods.iter().filter(|m| m.is_instance) {
                let sig = render_iface_method_sig_ts(
                    m,
                    None,
                    &iface_tparams,
                    false,
                    &empty_subst,
                    is_async,
                    ctx,
                    state,
                );
                let _ = writeln!(out, "  readonly {}: {sig};", m.function.name.as_str());
            }
        }
        out.push_str("}\n");

        let (_, all_methods) = collect_ts_interface_members(name, projected);
        let _ = writeln!(out, "export const {bare}: {{");
        let _ = writeln!(
            out,
            "  readonly __baml_interface_fqn__: {};",
            crate::ts_string(&fqn)
        );
        let _ = writeln!(
            out,
            "  readonly $bamlInterfaceQn: {};",
            crate::ts_string(&qn)
        );
        if iface_tparams.is_empty() {
            let _ = writeln!(out, "  is(value: unknown): value is {bare};");
            for cm in &all_methods {
                let sig = render_iface_method_sig_ts(
                    cm.method,
                    Some(&self_ty),
                    &[],
                    false,
                    &cm.subst,
                    is_async,
                    ctx,
                    state,
                );
                let _ = writeln!(
                    out,
                    "  readonly {}: {sig};",
                    cm.method.function.name.as_str()
                );
            }
        } else {
            state.uses_baml_type = true;
            let of_gen = iface_tparams
                .iter()
                .map(|p| format!("{p} = unknown"))
                .collect::<Vec<_>>()
                .join(", ");
            let of_params = (0..iface_tparams.len())
                .map(|i| format!("arg{i}: BamlType | BamlTypeToken"))
                .collect::<Vec<_>>()
                .join(", ");
            let of_tuple = (0..iface_tparams.len())
                .map(|_| "BamlType | BamlTypeToken")
                .collect::<Vec<_>>()
                .join(", ");
            let _ = writeln!(out, "  of<{of_gen}>({of_params}): {{");
            let _ = writeln!(
                out,
                "    readonly interface: {{ readonly __baml_interface_fqn__: {}; readonly $bamlInterfaceQn: {} }};",
                crate::ts_string(&fqn),
                crate::ts_string(&qn)
            );
            let _ = writeln!(out, "    readonly args: readonly [{of_tuple}];");
            let _ = writeln!(out, "    is(value: unknown): value is {self_ty};");
            for cm in &all_methods {
                let sig = render_iface_method_sig_ts(
                    cm.method,
                    Some(&self_ty),
                    &iface_tparams,
                    false,
                    &cm.subst,
                    is_async,
                    ctx,
                    state,
                );
                let _ = writeln!(
                    out,
                    "    readonly {}: {sig};",
                    cm.method.function.name.as_str()
                );
            }
            out.push_str("  };\n");
            for cm in &all_methods {
                let sig = render_iface_method_sig_ts(
                    cm.method,
                    Some(&self_ty),
                    &iface_tparams,
                    true,
                    &cm.subst,
                    is_async,
                    ctx,
                    state,
                );
                let _ = writeln!(
                    out,
                    "  readonly {}: {sig};",
                    cm.method.function.name.as_str()
                );
            }
        }

        let iface_tp_refs: Vec<&str> = iface_tparams.iter().map(String::as_str).collect();
        let mut rt_methods = Vec::new();
        for cm in &all_methods {
            let def_iface = cm.def_iface;
            let m = cm.method;
            let mname = m.function.name.as_str();
            let def_qn = baml_sdkgen_types::describe_name(&def_iface.name);
            let dname = format!("<dyn {def_qn}>.{mname}");
            let mut req = vec!["self".to_string()];
            let mut opt = Vec::new();
            for arg in &m.function.arguments {
                if arg.default.is_some() {
                    opt.push(arg.name.as_str().to_string());
                } else {
                    req.push(arg.name.as_str().to_string());
                }
            }
            let def_tp: Vec<String> = def_iface
                .generic_params
                .iter()
                .map(|p| crate::ts_string(p.as_str()))
                .collect();
            let method_tp: Vec<String> = m
                .function
                .generic_params
                .iter()
                .map(|p| crate::ts_string(p.as_str()))
                .collect();
            let def_arg_tmpls: Vec<String> = cm
                .def_args
                .iter()
                .map(|a| crate::native::ty_desc_template_json(a, &iface_tp_refs, projected))
                .collect();
            let req_s = req
                .iter()
                .map(|s| crate::ts_string(s))
                .collect::<Vec<_>>()
                .join(", ");
            let opt_s = opt
                .iter()
                .map(|s| crate::ts_string(s))
                .collect::<Vec<_>>()
                .join(", ");
            rt_methods.push(format!(
                "[{}, {}, {}, [{req_s}], [{opt_s}], [{}], [{}], [{}]]",
                crate::ts_string(mname),
                crate::ts_string(&dname),
                crate::ts_string(mode_s),
                def_tp.join(", "),
                method_tp.join(", "),
                def_arg_tmpls.join(", "),
            ));
        }
        let tp_s = iface_tparams
            .iter()
            .map(|p| crate::ts_string(p))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(
            out,
            "}} = $rt.defineInterface({}, {}, [{tp_s}], [{}]) as any;",
            crate::ts_string(&fqn),
            crate::ts_string(&qn),
            rt_methods.join(", "),
        );
    }
}

fn render_method_binding_ts(
    out: &mut String,
    m: &TypeScriptMethodBinding,
    class_generics: &[String],
    ctx: &TranslateCtx,
    state: &mut RenderState,
    native: Option<&crate::native::NativeCtx>,
) {
    write_doc_with_raises(out, m.docstring.as_deref(), &m.raises_names);
    let sig = method_sig(m, class_generics, native.is_some(), ctx, state);
    let required_params = m.runtime_required_names();
    let optional_params = m.optional_names();
    let required_params_lit = param_names_literal(&required_params);
    let optional_arg = optional_param_names_arg(&optional_params);
    // An instance method of a generic class names the class's params, which
    // it recovers from the `self` receiver. Natively a static one names them
    // too: with no receiver it infers them from its arguments or takes them
    // by name in `$types`, else `unknown`; the default back end binds a
    // static's own params only. Mirrors the Python SDK's `class_type_params`.
    let class_type_params: &[String] = match m.kind {
        MethodKind::Instance => class_generics,
        MethodKind::Static if native.is_some() => class_generics,
        MethodKind::Static => &[],
    };
    let tail = factory_tail(&optional_arg, &m.generic_params, class_type_params);
    // A method the native library runs gets a body of its own.
    if let Some(body) = native.and_then(|ctx| crate::native::render_method(m, &sig, ctx)) {
        state.uses_native_call = true;
        let prefix = match m.kind {
            MethodKind::Static => "static ",
            MethodKind::Instance => "",
        };
        let _ = writeln!(out, "  {prefix}{} = {body};", m.name);
        return;
    }
    match m.kind {
        MethodKind::Static => {
            state.uses_define_function = true;
            let _ = writeln!(
                out,
                "  static {} = defineFunction(\"{}\", \"{}\", {required_params_lit}{tail}) as {sig};",
                m.name,
                m.baml_fqn,
                mode_str(m.mode),
            );
        }
        MethodKind::Instance => {
            state.uses_define_instance = true;
            let _ = writeln!(
                out,
                "  {} = defineInstanceFunction(\"{}\", \"{}\", {required_params_lit}{tail}).bind(this) as {sig};",
                m.name,
                m.baml_fqn,
                mode_str(m.mode),
            );
        }
    }
}

/// The parameter and return types of a signature that reads `T.Item`, each
/// projection written as a conditional type over `T`:
/// `(T extends TextSource ? string : T extends Wrap<infer U> ? U[] : unknown)`.
fn translate_projected_signature(
    projection: &crate::emit::function::TsProjection,
    ctx: &TranslateCtx,
    state: &mut RenderState,
    native: bool,
) -> (Vec<TranslatedType>, TranslatedType) {
    use baml_sdkgen_types::Ty;

    // Each projection becomes a placeholder type variable, translated like
    // any other, then replaced by its conditional in the text.
    let mut placeholders: Vec<(String, (String, String))> = Vec::new();
    let arg_tys: Vec<Ty> = projection
        .arg_tys
        .iter()
        .map(|t| mark_projections(t, &mut placeholders))
        .collect();
    let return_ty = mark_projections(&projection.return_ty, &mut placeholders);

    let mut conditionals: Vec<(String, String)> = Vec::new();
    for (token, key) in &placeholders {
        let mut text = String::from("(");
        for branch in projection.branches.get(key).into_iter().flatten() {
            let pattern = if native {
                crate::translate_ty::translate_native_ty(&branch.pattern, ctx, false)
            } else {
                translate_ty(&branch.pattern, ctx)
            };
            let binding = if native {
                crate::translate_ty::translate_native_ty(&branch.binding, ctx, true)
            } else {
                translate_ty(&branch.binding, ctx)
            };
            state.merge(&pattern);
            state.merge(&binding);
            let mut pattern_expr = pattern.expr;
            for p in &branch.params {
                pattern_expr = replace_all_words(&pattern_expr, p, &format!("infer {p}"));
            }
            let _ = write!(
                text,
                "{} extends {pattern_expr} ? {} : ",
                key.0, binding.expr
            );
        }
        text.push_str("unknown)");
        conditionals.push((token.clone(), text));
    }
    let fill = |mut tt: TranslatedType| {
        for (token, text) in &conditionals {
            tt.expr = tt.expr.replace(token.as_str(), text);
        }
        tt
    };
    let tys = arg_tys
        .iter()
        .map(|t| {
            let base = if native {
                crate::translate_ty::translate_native_ty(t, ctx, false)
            } else {
                translate_ty(t, ctx)
            };
            let tt = fill(base);
            state.merge(&tt);
            tt
        })
        .collect();
    let ret_base = if native {
        crate::translate_ty::translate_native_ty(&return_ty, ctx, true)
    } else {
        crate::translate_ty::translate_return_ty(&return_ty, ctx)
    };
    let ret = fill(ret_base);
    state.merge(&ret);
    (tys, ret)
}

/// `ty` with each projection `T.Item` as a placeholder type variable
/// (`__BAML_PROJECTION_<n>__`), recorded with its `(T, Item)` in
/// `placeholders`.
fn mark_projections(
    ty: &baml_sdkgen_types::Ty,
    placeholders: &mut Vec<(String, (String, String))>,
) -> baml_sdkgen_types::Ty {
    use baml_sdkgen_types::{ParamTy, Ty};
    match ty {
        Ty::AssociatedTypeProjection { base, member, .. } => match base.as_ref() {
            Ty::TypeVar(param) => {
                let key = (
                    param.name().as_str().to_string(),
                    member.as_str().to_string(),
                );
                let token = format!("__BAML_PROJECTION_{}__", placeholders.len());
                placeholders.push((token.clone(), key));
                Ty::TypeVar(ParamTy::new(0, token.as_str().into()))
            }
            _ => Ty::Unknown,
        },
        _ => ty.map_children(&mut |child| mark_projections(child, placeholders)),
    }
}

/// `text` with every whole-word occurrence of `word` replaced.
fn replace_all_words(text: &str, word: &str, with: &str) -> String {
    let is_ident = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '$';
    let mut out = String::with_capacity(text.len());
    let mut start = 0;
    while let Some(found) = text[start..].find(word) {
        let at = start + found;
        let end = at + word.len();
        let before = text[..at].chars().next_back();
        let after = text[end..].chars().next();
        if !before.is_some_and(is_ident) && !after.is_some_and(is_ident) {
            out.push_str(&text[start..at]);
            out.push_str(with);
        } else {
            out.push_str(&text[start..end]);
        }
        start = end;
    }
    out.push_str(&text[start..]);
    out
}

fn render_function_ts(
    out: &mut String,
    f: &TypeScriptFunction,
    ctx: &TranslateCtx,
    state: &mut RenderState,
    child_namespace_alias: Option<&str>,
    native: Option<&crate::native::NativeCtx>,
) {
    write_doc_with_raises(out, f.docstring.as_deref(), &f.raises_names);
    let is_native = native.is_some();
    let (tys, ret) = match &f.projection {
        Some(projection) => translate_projected_signature(projection, ctx, state, is_native),
        None => {
            let tys: Vec<TranslatedType> = f
                .arg_tys
                .iter()
                .map(|t| {
                    let tt = if is_native {
                        crate::translate_ty::translate_native_ty(t, ctx, false)
                    } else {
                        translate_ty(t, ctx)
                    };
                    state.merge(&tt);
                    tt
                })
                .collect();
            let ret = if is_native {
                crate::translate_ty::translate_native_ty(&f.return_ty, ctx, true)
            } else {
                crate::translate_ty::translate_return_ty(&f.return_ty, ctx)
            };
            state.merge(&ret);
            (tys, ret)
        }
    };
    let names: Vec<&str> = f.param_names.iter().map(String::as_str).collect();
    let is_async = f.mode == SyncAsync::Async;
    if !f.generic_params.is_empty() {
        state.uses_baml_type = true;
    }
    let sig = fn_type_sig(
        &f.generic_params,
        &f.generic_params,
        &names,
        &tys,
        &f.arg_defaults,
        &ret.expr,
        is_async,
    );
    let (required_params, optional_params) = split_param_names(&f.param_names, &f.arg_defaults, 0);
    let required_params_lit = param_names_literal(&required_params);
    let optional_arg = optional_param_names_arg(&optional_params);
    // Free functions bind only their own `<...>` params (no generic receiver).
    let tail = factory_tail(&optional_arg, &f.generic_params, &[]);
    // What this leaf imports follows from what was emitted, never from
    // searching the text (a doc comment may mention any name).
    let mut factory = match native.and_then(|ctx| crate::native::render_function(f, &sig, ctx)) {
        Some(body) => {
            state.uses_native_call = true;
            body
        }
        None => {
            state.uses_define_function = true;
            format!(
                "defineFunction(\"{}\", \"{}\", {required_params_lit}{tail}) as {sig}",
                f.baml_fqn,
                mode_str(f.mode),
            )
        }
    };
    if f.baml_fqn == "trace.current_context" {
        let binding = if is_async {
            "_currentTraceContextAsync"
        } else {
            "_currentTraceContext"
        };
        // Dynamic import paths are computed by the surrounding generator;
        // the runtime facade never imports a generated application package.
        factory = format!("{binding} as {sig}");
    }
    if let Some(alias) = child_namespace_alias {
        factory = format!("Object.assign({factory}, {alias})");
    }
    if is_js_reserved(&f.name) {
        // `export const new = …` is a syntax error; bind a mangled local
        // and re-export under the reserved name.
        let local = format!("__baml_{}", f.name);
        let _ = writeln!(out, "const {local} = {factory};");
        let _ = writeln!(out, "export {{ {local} as {} }};", f.name);
    } else {
        let _ = writeln!(out, "export const {} = {factory};", f.name);
    }
}

fn param_names_literal(names: &[String]) -> String {
    let parts: Vec<String> = names.iter().map(|n| crate::ts_string(n)).collect();
    format!("[{}]", parts.join(", "))
}

fn optional_param_names_arg(names: &[String]) -> String {
    if names.is_empty() {
        String::new()
    } else {
        format!(", {}", param_names_literal(names))
    }
}

/// The `{ typeParams, classTypeParams }` literal passed to the runtime factory
/// to turn on host-side `TypeVar` binding. `type_params` are the callee's own
/// `<...>` params (bound via the caller's `$types` option); `class_type_params`
/// are the enclosing generic class's params (bound from the `self` receiver).
/// `None` when the callee binds nothing (the non-generic fast path). Mirrors
/// the Python SDK's `render_generic_kwargs`.
fn generics_object_literal(type_params: &[String], class_type_params: &[String]) -> Option<String> {
    if type_params.is_empty() && class_type_params.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    if !type_params.is_empty() {
        parts.push(format!("typeParams: {}", param_names_literal(type_params)));
    }
    if !class_type_params.is_empty() {
        parts.push(format!(
            "classTypeParams: {}",
            param_names_literal(class_type_params)
        ));
    }
    Some(format!("{{ {} }}", parts.join(", ")))
}

/// The trailing factory arguments after the required-param-names list: the
/// optional-param-names list (if any) followed by the generics object (if the
/// callee is generic). When a callee is generic but has no optional params, the
/// optional slot is filled with `undefined` so the generics object lands in the
/// correct positional slot.
fn factory_tail(
    optional_arg: &str,
    type_params: &[String],
    class_type_params: &[String],
) -> String {
    match generics_object_literal(type_params, class_type_params) {
        None => optional_arg.to_string(),
        Some(generics) => {
            let optional = if optional_arg.is_empty() {
                ", undefined"
            } else {
                optional_arg
            };
            format!("{optional}, {generics}")
        }
    }
}

fn required_positional_count(defaults: &[Option<FunctionArgumentDefault>]) -> usize {
    defaults
        .iter()
        .take_while(|default| default.is_none())
        .count()
}

fn split_param_names(
    names: &[String],
    arg_defaults: &[Option<FunctionArgumentDefault>],
    receiver_count: usize,
) -> (Vec<String>, Vec<String>) {
    let required = receiver_count + required_positional_count(arg_defaults);
    (names[..required].to_vec(), names[required..].to_vec())
}

#[cfg(test)]
mod tests {
    use baml_base::{Literal, Name as BaseName};
    use baml_sdkgen_types::{DefaultLiteral, FunctionArgumentDefault, Name, SymbolPool, Ty};

    use super::*;

    const TEST_RUNTIME_PACKAGE: &str = "@boundaryml/baml-bridge";

    fn name(pkg: &str, ns: &[&str], n: &str) -> Name {
        Name::new(
            BaseName::new(pkg),
            ns.iter().map(|s| BaseName::new(*s)).collect(),
            BaseName::new(n),
        )
    }

    fn leaf(segs: &[&str]) -> LeafPath {
        LeafPath {
            segments: segs.iter().map(ToString::to_string).collect(),
        }
    }

    fn body(segs: &[&str], syms: Vec<EmittedSymbol>) -> LeafBody {
        LeafBody {
            leaf: leaf(segs),
            symbols: syms.into_iter().map(|s| (s, (String::new(), 0))).collect(),
        }
    }

    fn class_sym(n: &str, source: Name, props: Vec<(&str, Ty)>) -> EmittedSymbol {
        EmittedSymbol::Class(TypeScriptClass {
            name: n.to_string(),
            source,
            generic_params: Vec::new(),
            docstring: None,
            crossing: baml_sdkgen_types::ClassCrossing::Fields,
            constructible: true,
            properties: props
                .into_iter()
                .map(|(pn, ty)| crate::emit::class::TypeScriptClassProperty {
                    name: pn.to_string(),
                    wire_name: pn.to_string(),
                    nullable: baml_sdkgen_types::is_nullable(&ty, &SymbolPool::new()),
                    ty,
                    docstring: None,
                })
                .collect(),
            static_methods: Vec::new(),
            instance_methods: Vec::new(),
            views: Vec::new(),
        })
    }

    fn enum_sym(n: &str, source: Name, variants: &[&str]) -> EmittedSymbol {
        EmittedSymbol::Enum(TypeScriptEnum {
            name: n.to_string(),
            source,
            variants: variants
                .iter()
                .map(|v| crate::emit::enum_::TypeScriptEnumVariant {
                    ident: v.to_string(),
                    value: v.to_string(),
                    docstring: None,
                })
                .collect(),
            docstring: None,
        })
    }

    fn func_sym(
        n: &str,
        fqn: &str,
        mode: SyncAsync,
        params: Vec<(&str, Ty)>,
        ret: Ty,
    ) -> EmittedSymbol {
        let param_names: Vec<String> = params.iter().map(|(n, _)| n.to_string()).collect();
        let arg_tys: Vec<Ty> = params.into_iter().map(|(_, t)| t).collect();
        EmittedSymbol::Function(TypeScriptFunction {
            name: n.to_string(),
            baml_fqn: fqn.to_string(),
            mode,
            param_names,
            arg_defaults: vec![None; arg_tys.len()],
            arg_tys,
            return_ty: ret,
            generic_params: Vec::new(),
            docstring: None,
            raises_names: Vec::new(),
            projection: None,
        })
    }

    fn func_sym_with_defaults(
        n: &str,
        fqn: &str,
        mode: SyncAsync,
        params: Vec<(&str, Ty, Option<FunctionArgumentDefault>)>,
        ret: Ty,
    ) -> EmittedSymbol {
        EmittedSymbol::Function(TypeScriptFunction {
            name: n.to_string(),
            baml_fqn: fqn.to_string(),
            mode,
            param_names: params.iter().map(|(n, _, _)| n.to_string()).collect(),
            arg_tys: params.iter().map(|(_, t, _)| t.clone()).collect(),
            arg_defaults: params.into_iter().map(|(_, _, d)| d).collect(),
            return_ty: ret,
            generic_params: Vec::new(),
            docstring: None,
            raises_names: Vec::new(),
            projection: None,
        })
    }

    #[test]
    fn class_renders_real_body() {
        let b = body(
            &["lorem"],
            vec![class_sym(
                "Resume",
                name("user", &["lorem"], "Resume"),
                vec![("name", Ty::String), ("age", Ty::Int)],
            )],
        );
        let ts = render_index_ts(
            &b,
            &BTreeSet::new(),
            false,
            TEST_RUNTIME_PACKAGE,
            &SymbolPool::new(),
        );
        assert!(ts.contains("export class Resume {"));
        assert!(ts.contains("name!: string;"));
        assert!(ts.contains("age!: number;"));
        assert!(ts.contains("Object.assign(this, init);"));
    }

    #[test]
    fn enum_renders_runtime_enum() {
        let b = body(
            &["ipsum"],
            vec![enum_sym(
                "Sentiment",
                name("user", &["ipsum"], "Sentiment"),
                &["HAPPY", "SAD"],
            )],
        );
        let ts = render_index_ts(
            &b,
            &BTreeSet::new(),
            false,
            TEST_RUNTIME_PACKAGE,
            &SymbolPool::new(),
        );
        assert!(ts.contains("export enum Sentiment {"));
        assert!(ts.contains("HAPPY = \"HAPPY\","));
    }

    #[test]
    fn function_fans_out_define_function() {
        let b = body(
            &["lorem"],
            vec![
                func_sym(
                    "extract",
                    "user.lorem.extract",
                    SyncAsync::Async,
                    vec![("text", Ty::String)],
                    Ty::Int,
                ),
                func_sym(
                    "extract_sync",
                    "user.lorem.extract",
                    SyncAsync::Sync,
                    vec![("text", Ty::String)],
                    Ty::Int,
                ),
            ],
        );
        let ts = render_index_ts(
            &b,
            &BTreeSet::new(),
            false,
            TEST_RUNTIME_PACKAGE,
            &SymbolPool::new(),
        );
        assert!(ts.contains("import { defineFunction } from \"@boundaryml/baml-bridge\";"));
        assert!(ts.contains("export const extract = defineFunction(\"user.lorem.extract\", \"async\", [\"text\"]) as (text: string, $opts?: { $baml?: BamlOptions | null | undefined } | undefined) => Promise<number>;"));
        assert!(ts.contains("export const extract_sync = defineFunction(\"user.lorem.extract\", \"sync\", [\"text\"]) as (text: string, $opts?: { $baml?: BamlOptions | null | undefined } | undefined) => number;"));
    }

    #[test]
    fn optional_opts_fields_preserve_reserved_baml_names() {
        let b = body(
            &["lorem"],
            vec![func_sym_with_defaults(
                "extract",
                "user.lorem.extract",
                SyncAsync::Sync,
                vec![
                    ("arg0", Ty::Int, None),
                    (
                        "default",
                        Ty::Int,
                        Some(FunctionArgumentDefault::Literal(DefaultLiteral::Scalar(
                            Literal::Int(1),
                        ))),
                    ),
                    (
                        "not-valid",
                        Ty::String,
                        Some(FunctionArgumentDefault::Literal(DefaultLiteral::Scalar(
                            Literal::String("x".to_string()),
                        ))),
                    ),
                ],
                Ty::Int,
            )],
        );
        let ts = render_index_ts(
            &b,
            &BTreeSet::new(),
            false,
            TEST_RUNTIME_PACKAGE,
            &SymbolPool::new(),
        );
        assert!(ts.contains(
            "as (arg0: number, $opts?: { default?: number | undefined; \"not-valid\"?: string | undefined; $baml?: BamlOptions | null | undefined } | undefined) => number;"
        ));
        assert!(!ts.contains("default_?:"));
    }

    #[test]
    fn strict_mode_and_projected_parameter_collisions_keep_wire_names() {
        let b = body(
            &["lorem"],
            vec![func_sym_with_defaults(
                "extract",
                "user.lorem.extract",
                SyncAsync::Sync,
                vec![
                    ("arguments", Ty::String, None),
                    ("arguments_", Ty::String, None),
                    ("$opts", Ty::String, None),
                    (
                        "eval",
                        Ty::String,
                        Some(FunctionArgumentDefault::Literal(DefaultLiteral::Scalar(
                            Literal::String("x".to_string()),
                        ))),
                    ),
                ],
                Ty::String,
            )],
        );
        let ts = render_index_ts(
            &b,
            &BTreeSet::new(),
            false,
            TEST_RUNTIME_PACKAGE,
            &SymbolPool::new(),
        );
        assert!(ts.contains(
            "defineFunction(\"user.lorem.extract\", \"sync\", [\"arguments\", \"arguments_\", \"$opts\"], [\"eval\"])"
        ));
        assert!(ts.contains(
            "as (arguments_: string, arguments__: string, $opts_: string, $opts?: { eval?: string | undefined; $baml?: BamlOptions | null | undefined } | undefined) => string;"
        ));
    }

    #[test]
    fn cross_leaf_field_imports_seg0() {
        let b = body(
            &["consumer"],
            vec![class_sym(
                "Holder",
                name("user", &["consumer"], "Holder"),
                vec![(
                    "r",
                    Ty::Class(name("user", &["lorem"], "Resume"), Box::new([])),
                )],
            )],
        );
        let ts = render_index_ts(
            &b,
            &BTreeSet::new(),
            false,
            TEST_RUNTIME_PACKAGE,
            &SymbolPool::new(),
        );
        assert!(ts.contains("import type * as lorem from \"../lorem/index.js\";"));
        assert!(ts.contains("r!: lorem.Resume;"));
    }

    #[test]
    fn runtime_owned_reexports_use_the_configured_package_and_only_exact_bases() {
        let mut symbols = Vec::new();
        for (fqn, _) in RUNTIME_OWNED_CLASS_REEXPORTS {
            let parts = fqn.split('.').collect::<Vec<_>>();
            let class_name = parts[parts.len() - 1];
            symbols.push(class_sym(
                class_name,
                name(parts[0], &parts[1..parts.len() - 1], class_name),
                vec![],
            ));
        }
        symbols.push(class_sym(
            "UserImage",
            name("user", &["media"], "UserImage"),
            vec![],
        ));
        let b = body(&["baml", "media"], symbols);

        for runtime_package in ["@boundaryml/baml-bridge", "@boundaryml/baml-bridge-web"] {
            let ts = render_index_ts(
                &b,
                &BTreeSet::new(),
                false,
                runtime_package,
                &SymbolPool::new(),
            );
            for (fqn, runtime_name) in RUNTIME_OWNED_CLASS_REEXPORTS {
                let local_name = fqn.rsplit('.').next().unwrap();
                assert!(ts.contains(&format!(
                    "import {{ {runtime_name} as {local_name} }} from \"{runtime_package}\";"
                )));
                assert!(ts.contains(&format!("export {{ {local_name} }};")));
            }
            assert!(ts.contains("export class UserImage {"));
            assert!(!ts.contains("export type Image"));
        }
    }

    #[test]
    fn container_reexports_children() {
        let b = body(&["vendor"], vec![]);
        let mut kids = BTreeSet::new();
        kids.insert("aws".to_string());
        let ts = render_index_ts(&b, &kids, false, TEST_RUNTIME_PACKAGE, &SymbolPool::new());
        assert!(ts.contains("export * as aws from \"./aws/index.js\";"));
        assert!(!ts.contains("export const"));
    }

    #[test]
    fn callable_child_collision_composes_function_with_namespace() {
        let b = body(
            &["vendor", "factory"],
            vec![
                func_sym(
                    "id",
                    "factory.id",
                    SyncAsync::Async,
                    vec![],
                    Ty::Class(name("factory", &[], "Resource"), Box::new([])),
                ),
                func_sym(
                    "id_sync",
                    "factory.id",
                    SyncAsync::Sync,
                    vec![],
                    Ty::Class(name("factory", &[], "Resource"), Box::new([])),
                ),
                class_sym("Resource", name("factory", &[], "Resource"), vec![]),
            ],
        );
        let mut kids = BTreeSet::new();
        kids.insert("id".to_string());
        let ts = render_index_ts(&b, &kids, false, TEST_RUNTIME_PACKAGE, &SymbolPool::new());
        assert!(ts.contains("import * as __ns_id from \"./id/index.js\";"));
        assert!(!ts.contains("export * as id from \"./id/index.js\";"));
        assert!(ts.contains(
            "export const id = Object.assign(defineFunction(\"factory.id\", \"async\", []) as ($opts?: { $baml?: BamlOptions | null | undefined } | undefined) => Promise<Resource>, __ns_id);"
        ));
        assert!(
            ts.contains(
                "export const id_sync = defineFunction(\"factory.id\", \"sync\", []) as ($opts?: { $baml?: BamlOptions | null | undefined } | undefined) => Resource;"
            )
        );
    }

    #[test]
    fn callable_child_collision_composes_sync_twin_with_namespace() {
        // `id`'s blocking twin `id_sync` shares its name with an `id_sync`
        // child namespace: compose them, exactly as for the plain name.
        let b = body(
            &["vendor", "factory"],
            vec![
                func_sym(
                    "id",
                    "factory.id",
                    SyncAsync::Async,
                    vec![],
                    Ty::Class(name("factory", &[], "Resource"), Box::new([])),
                ),
                func_sym(
                    "id_sync",
                    "factory.id",
                    SyncAsync::Sync,
                    vec![],
                    Ty::Class(name("factory", &[], "Resource"), Box::new([])),
                ),
                class_sym("Resource", name("factory", &[], "Resource"), vec![]),
            ],
        );
        let mut kids = BTreeSet::new();
        kids.insert("id_sync".to_string());
        let ts = render_index_ts(&b, &kids, false, TEST_RUNTIME_PACKAGE, &SymbolPool::new());
        assert!(
            ts.contains("import * as __ns_id_sync from \"./id_sync/index.js\";"),
            "{ts}"
        );
        assert!(!ts.contains("export * as id_sync from"), "{ts}");
        assert!(ts.contains(
            "export const id_sync = Object.assign(defineFunction(\"factory.id\", \"sync\", []) as ($opts?: { $baml?: BamlOptions | null | undefined } | undefined) => Resource, __ns_id_sync);"
        ), "{ts}");
        assert!(ts.contains(
            "export const id = defineFunction(\"factory.id\", \"async\", []) as ($opts?: { $baml?: BamlOptions | null | undefined } | undefined) => Promise<Resource>;"
        ), "{ts}");
    }

    #[test]
    fn root_wires_runtime_and_reexports() {
        let b = body(
            &[],
            vec![func_sym(
                "make_foo",
                "user.make_foo",
                SyncAsync::Sync,
                vec![],
                Ty::Int,
            )],
        );
        let mut kids = BTreeSet::new();
        kids.insert("lorem".to_string());
        let ts = render_index_ts(&b, &kids, true, TEST_RUNTIME_PACKAGE, &SymbolPool::new());
        assert!(
            ts.contains(
                "initializeRuntimeFromBlob(_inlinedbaml.BYTECODE, _inlinedbaml.BAML_TOML);"
            )
        );
        assert!(ts.contains("setTypeMap(_TYPE_MAP);"));
        assert!(ts.contains("export * as lorem from \"./lorem/index.js\";"));
        assert!(ts.contains("export const make_foo = defineFunction("));
        assert!(ts.contains("import { defineFunction, initializeRuntimeFromBlob, setTypeMap } from \"@boundaryml/baml-bridge\";"));
    }
}

//! Shared BAML `Ty` → TypeScript type-expression translation. Pure function;
//! Phase 4 emitters call this from every type position (class fields,
//! function args, return types, type-alias bodies, method signatures).
//!
//! Rule sources:
//! - `00a-spec-codegen-mappings.md` §"Exhaustive Ty conversions"
//! - Python prior art: `sdkgen_python_pydantic2/src/translate_ty.rs`
//!
//! Returns a `TranslatedType { expr, imports }`: `expr` is a TS type
//! expression; `imports` is the set of cross-leaf `LeafPath`s the expr
//! references as a **root-relative dotted path** (e.g. `lorem.Resume`).
//! Phase 4 materializes these as a single root-namespace import per leaf
//! (`import type * as <rootns> from ".."`) and prefixes the dotted path.
//!
//! TypeScript resolves forward/recursive references in class bodies and
//! type aliases natively, so — unlike the Python port — there is no
//! self-ref quoting or `defer_name_refs`.
//!
use std::collections::BTreeSet;

use baml_base::{Literal, MediaKind};
use baml_sdkgen_types::{ClassCrossing, CodegenFunctionParamMode, Name, Symbol, SymbolPool, Ty};

use crate::{
    routing::{LeafPath, route},
    ts_string,
};

#[derive(Clone)]
pub(crate) struct TranslateCtx<'a> {
    pub(crate) current_leaf: LeafPath,
    /// The program's declarations, consulted for how a referenced class
    /// crosses the boundary.
    pub(crate) pool: &'a SymbolPool,
}

impl TranslateCtx<'_> {
    /// How the class `name` crosses the boundary, if the program declares it.
    fn crossing(&self, name: &Name) -> Option<ClassCrossing> {
        match self.pool.get(name)? {
            Symbol::Class(class) => Some(class.crossing),
            Symbol::Enum(_) | Symbol::TypeAlias(_) | Symbol::Function(_) | Symbol::Interface(_) => {
                None
            }
        }
    }

    pub(crate) fn has_class_ref(&self, name: &Name) -> bool {
        match self.pool.get(name) {
            Some(Symbol::Class(class)) => {
                class.crossing == ClassCrossing::Fields
                    && !matches!(
                        name.to_string().as_str(),
                        "baml.media.Image"
                            | "baml.media.Audio"
                            | "baml.media.Pdf"
                            | "baml.media.Video"
                            | "ai.stream.Stream"
                            | "ai.FunctionSpec"
                    )
            }
            _ => false,
        }
    }

    pub(crate) fn has_interface_ref(&self, name: &Name) -> bool {
        match self.pool.get(name) {
            Some(Symbol::Interface(iface)) => {
                iface.generic_params.is_empty() && iface.associated_types.is_empty()
            }
            _ => false,
        }
    }

    fn type_alias_target(&self, name: &Name) -> Option<&Ty> {
        match self.pool.get(name) {
            Some(Symbol::TypeAlias(alias)) if !alias.recursive => Some(&alias.resolves_to),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct TranslatedType {
    pub(crate) expr: String,
    pub(crate) imports: BTreeSet<LeafPath>,
}

impl TranslatedType {
    fn bare(expr: impl Into<String>) -> Self {
        Self {
            expr: expr.into(),
            imports: BTreeSet::new(),
        }
    }
}

/// Translate a host-provided value type and collect its cross-leaf imports.
/// Host callbacks accept immediate or Promise results, independently of their
/// throws contract; callable arguments supplied by BAML use closure types.
pub(crate) fn translate_ty(ty: &Ty, ctx: &TranslateCtx) -> TranslatedType {
    match ty {
        Ty::Int => TranslatedType::bare("number"),
        Ty::Bigint => TranslatedType::bare("bigint"),
        Ty::Float => TranslatedType::bare("number"),
        Ty::String => TranslatedType::bare("string"),
        Ty::Bool => TranslatedType::bare("boolean"),
        Ty::Null => TranslatedType::bare("null"),
        Ty::Uint8Array => TranslatedType::bare("Uint8Array"),
        Ty::Unknown | Ty::AssociatedTypeProjection { .. } | Ty::Interface(..) => {
            TranslatedType::bare("unknown")
        }
        Ty::Never => TranslatedType::bare("never"),
        // `_BamlHandle` is the runtime opaque-handle type; Phase 4 emits the
        // `import type { BamlHandle as _BamlHandle }` when this token appears.
        Ty::Type => TranslatedType::bare("BamlType"),
        Ty::Resource | Ty::PromptAst => TranslatedType::bare("unknown"),
        Ty::Future(ok, _) => {
            let inner = translate_ref_ty(ok, ctx);
            TranslatedType {
                expr: format!("_FutureRef<{}>", inner.expr),
                imports: inner.imports,
            }
        }

        Ty::Literal(Literal::Int(value), ..) => TranslatedType::bare(format!("{value}")),
        // `bigint` literal types use the `n` suffix in TypeScript: `42n`.
        Ty::Literal(Literal::Bigint(value), ..) => TranslatedType::bare(format!("{value}n")),
        Ty::Literal(Literal::String(value), ..) => TranslatedType::bare(ts_string(value)),
        Ty::Literal(Literal::Bool(true), ..) => TranslatedType::bare("true"),
        Ty::Literal(Literal::Bool(false), ..) => TranslatedType::bare("false"),
        // Float literals have no TS literal-type form; widen to `number`.
        Ty::Literal(Literal::Float(_), ..) => TranslatedType::bare("number"),

        Ty::Media(MediaKind::Image) => media_ref("Image", ctx),
        Ty::Media(MediaKind::Audio) => media_ref("Audio", ctx),
        Ty::Media(MediaKind::Video) => media_ref("Video", ctx),
        Ty::Media(MediaKind::Pdf) => media_ref("Pdf", ctx),
        Ty::Media(MediaKind::Generic) => TranslatedType::bare("unknown"),

        Ty::List(inner) => {
            let needs_parentheses = matches!(inner.as_ref(), Ty::Union(..) | Ty::Function { .. });
            let inner = translate_ty(inner, ctx);
            // Postfix `[]` binds tighter than unions and function arrows.
            let elem = if needs_parentheses {
                format!("({})", inner.expr)
            } else {
                inner.expr
            };
            TranslatedType {
                expr: format!("{elem}[]"),
                imports: inner.imports,
            }
        }
        Ty::Map { key, value, .. } => {
            let key_ty = key;
            let key = translate_ty(key, ctx);
            let value = translate_ty(value, ctx);
            let mut imports = key.imports;
            imports.extend(value.imports);
            // Use an inline index/mapped type rather than `Record<K, V>`: a
            // `Record` (itself a mapped-type alias) does NOT defer recursion,
            // so a recursive alias like `type Json = … | Map<string, Json>`
            // is rejected by tsc (TS2456). An inline `{ [key: string]: V }`
            // does defer. Generic stdlib methods can also return maps whose
            // key is an unconstrained host type parameter.
            let expr = map_expr(key_ty, &key.expr, &value.expr);
            TranslatedType { expr, imports }
        }
        Ty::Tuple(items) => {
            let mut imports = BTreeSet::new();
            let parts: Vec<String> = items
                .iter()
                .map(|item| {
                    let t = translate_ty(item, ctx);
                    imports.extend(t.imports);
                    t.expr
                })
                .collect();
            TranslatedType {
                expr: format!("[{}]", parts.join(", ")),
                imports,
            }
        }
        Ty::Union(items) => {
            let mut imports = BTreeSet::new();
            let parts: Vec<String> = items
                .iter()
                .map(|item| {
                    let t = translate_ty(item, ctx);
                    imports.extend(t.imports);
                    if matches!(item, Ty::Function { .. }) {
                        format!("({})", t.expr)
                    } else {
                        t.expr
                    }
                })
                .collect();
            TranslatedType {
                expr: parts.join(" | "),
                imports,
            }
        }

        Ty::Class(name, args) => {
            // Host token positions intentionally erase the distinct reflected
            // kind hierarchy (H-9). All `reflect.<Kind>` values cross
            // the bridge as the same opaque `BamlType` definition handle.
            if is_reflect_kind_type(name) {
                return TranslatedType::bare("BamlType");
            }
            match ctx.crossing(name) {
                // A host's own value crosses as the host's handle to it.
                Some(ClassCrossing::HostValue) => {
                    debug_assert!(args.is_empty(), "`{name}` takes no type arguments");
                    return TranslatedType::bare("_BamlHandle");
                }
                Some(
                    ClassCrossing::Fields
                    | ClassCrossing::Opaque
                    | ClassCrossing::Stream
                    | ClassCrossing::FunctionSpec
                    | ClassCrossing::Media(_)
                    | ClassCrossing::Prompt,
                )
                | None => {}
            }
            let mut result = render_name_ref(name, ctx);
            if !args.is_empty() {
                let mut arg_imports = BTreeSet::new();
                let arg_strs: Vec<String> = args
                    .iter()
                    .map(|a| {
                        let t = translate_ty(a, ctx);
                        arg_imports.extend(t.imports);
                        t.expr
                    })
                    .collect();
                result.expr = format!("{}<{}>", result.expr, arg_strs.join(", "));
                result.imports.extend(arg_imports);
            }
            result
        }
        Ty::Enum(name) => render_name_ref(name, ctx),
        Ty::EnumVariant(name, variant) => {
            let mut result = render_name_ref(name, ctx);
            result.expr.push('.');
            result.expr.push_str(variant.as_str());
            result
        }
        Ty::TypeAlias(name) => render_name_ref(name, ctx),
        Ty::TypeVar(name) => TranslatedType::bare(name.as_str().to_string()),

        Ty::Function { params, ret, .. } => {
            let ret_t = translate_ty(ret, ctx);
            let mut imports = ret_t.imports;
            // Required params stay positional; optional params are grouped into
            // a trailing `$opts?: { name?: T | undefined; … } | undefined`
            // object — the same convention used for *calling* a BAML function
            // (`leaf::fn_type_sig`), so a callback type and a function call read
            // the same way. The engine invokes the callback positionally; the
            // runtime adapter installed by `define_function.ts` (driven by the
            // per-param metadata `leaf::callback_params_arg` emits) translates
            // those positional args back into this `$opts` calling convention
            // before the user's callback runs.
            let mut translated_params = Vec::new();
            for (idx, p) in params.iter().enumerate() {
                // BAML makes the values it passes to a host callback, so a
                // function-typed argument is a BAML closure (async, with
                // `callSync`), typed like a returned function.
                let t = translate_return_ty(&p.ty, ctx);
                imports.extend(t.imports);
                let arg_name = p
                    .name
                    .as_ref()
                    .map(|n| n.as_str().to_string())
                    .unwrap_or_else(|| format!("arg{idx}"));
                translated_params.push((p.mode, arg_name, t.expr));
            }
            let required_names: Vec<&str> = translated_params
                .iter()
                .filter(|(mode, _, _)| *mode != CodegenFunctionParamMode::Optional)
                .map(|(_, name, _)| name.as_str())
                .collect();
            let has_optional = required_names.len() != translated_params.len();
            let projected_required =
                crate::leaf::safe_required_param_names(&required_names, has_optional);
            let mut projected_required = projected_required.into_iter();
            let mut positional: Vec<String> = Vec::new();
            let mut opt_fields: Vec<String> = Vec::new();
            for (mode, arg_name, expr) in translated_params {
                if mode == CodegenFunctionParamMode::Optional {
                    opt_fields.push(format!(
                        "{}?: {} | undefined",
                        crate::leaf::option_field_name(&arg_name),
                        expr
                    ));
                } else {
                    let projected = projected_required
                        .next()
                        .expect("every required callback parameter has a projected name");
                    positional.push(format!("{projected}: {expr}"));
                }
            }
            if !opt_fields.is_empty() {
                positional.push(format!(
                    "$opts?: {{ {} }} | undefined",
                    opt_fields.join("; ")
                ));
            }
            // A host callback may be `async`: the bridge awaits the Promise it
            // returns (and a closure BAML returned is itself Promise-returning).
            // `throws` describes the error channel, independently of whether
            // the successful result is immediate or awaited. In particular,
            // `throws never` must not remove Promise support or widen `ret`.
            let ret_expr = if matches!(ret.as_ref(), Ty::Function { .. }) {
                format!("({})", ret_t.expr)
            } else {
                ret_t.expr
            };
            TranslatedType {
                expr: format!(
                    "({}) => {ret_expr} | Promise<{ret_expr}>",
                    positional.join(", ")
                ),
                imports,
            }
        }
    }
}

/// Bridge3 `Ref(T)` return / getter / callback-parameter type for native TypeScript SDKs.
pub(crate) fn translate_ref_ty(ty: &Ty, ctx: &TranslateCtx) -> TranslatedType {
    match ty {
        Ty::Int | Ty::Float => TranslatedType::bare("number"),
        Ty::Bool => TranslatedType::bare("boolean"),
        Ty::Null => TranslatedType::bare("null"),
        Ty::Never => TranslatedType::bare("never"),
        Ty::String => TranslatedType::bare("_StringRef"),
        Ty::Uint8Array => TranslatedType::bare("_BytesRef"),
        Ty::Bigint => TranslatedType::bare("_BigIntRef"),
        Ty::List(inner) => {
            let t = translate_ref_ty(inner, ctx);
            TranslatedType {
                expr: format!("_ListRef<{}>", t.expr),
                imports: t.imports,
            }
        }
        Ty::Map { key, value, .. } => {
            let kt = translate_ty(key, ctx);
            let vt = translate_ref_ty(value, ctx);
            let mut imports = kt.imports;
            imports.extend(vt.imports);
            TranslatedType {
                expr: format!("_MapRef<{}, {}>", kt.expr, vt.expr),
                imports,
            }
        }
        Ty::Tuple(items) => {
            let mut imports = BTreeSet::new();
            let parts: Vec<String> = items
                .iter()
                .map(|item| {
                    let t = translate_ref_ty(item, ctx);
                    imports.extend(t.imports);
                    t.expr
                })
                .collect();
            TranslatedType {
                expr: format!("_TupleRef<[{}]>", parts.join(", ")),
                imports,
            }
        }
        Ty::Future(ok, _) => {
            let t = translate_ref_ty(ok, ctx);
            TranslatedType {
                expr: format!("_FutureRef<{}>", t.expr),
                imports: t.imports,
            }
        }
        Ty::Class(name, args) if ctx.has_class_ref(name) => {
            let mut t = render_name_ref(name, ctx);
            t.expr.push_str("Ref");
            if !args.is_empty() {
                let mut parts = Vec::with_capacity(args.len());
                for a in args {
                    let at = translate_ref_ty(a, ctx);
                    t.imports.extend(at.imports);
                    parts.push(at.expr);
                }
                t.expr = format!("{}<{}>", t.expr, parts.join(", "));
            }
            t
        }
        Ty::Interface(name, args, _) if args.is_empty() && ctx.has_interface_ref(name) => {
            let mut t = render_name_ref(name, ctx);
            t.expr.push_str("Ref");
            t
        }
        Ty::TypeAlias(name) => {
            if let Some(target) = ctx.type_alias_target(name) {
                translate_ref_ty(target, ctx)
            } else {
                translate_ty(ty, ctx)
            }
        }
        Ty::Union(items) => {
            let mut imports = BTreeSet::new();
            let parts: Vec<String> = items
                .iter()
                .map(|item| {
                    let t = translate_ref_ty(item, ctx);
                    imports.extend(t.imports);
                    if matches!(item, Ty::Function { .. }) || t.expr.contains("=>") {
                        format!("({})", t.expr)
                    } else {
                        t.expr
                    }
                })
                .collect();
            TranslatedType {
                expr: parts.join(" | "),
                imports,
            }
        }
        Ty::Function { params, ret, .. } => {
            let ret_t = translate_ref_ty(ret, ctx);
            let mut imports = ret_t.imports;
            let mut args_parts = Vec::new();
            for (idx, p) in params.iter().enumerate() {
                let pt = translate_mixed_ty(&p.ty, ctx);
                imports.extend(pt.imports);
                let pname = p
                    .name
                    .as_ref()
                    .map(|n| n.as_str().to_string())
                    .unwrap_or_else(|| format!("arg{idx}"));
                let safe = crate::leaf::safe_required_param_names(&[pname.as_str()], false)
                    .pop()
                    .unwrap_or(pname);
                args_parts.push(format!("{safe}: {}", pt.expr));
            }
            let args = args_parts.join(", ");
            let r = ret_t.expr;
            TranslatedType {
                expr: format!("((({args}) => Promise<{r}>) & {{ callSync({args}): {r} }})"),
                imports,
            }
        }
        _ => translate_return_ty(ty, ctx),
    }
}

/// Bridge3 `Mixed(T)` input / setter type for native TypeScript SDKs.
pub(crate) fn translate_mixed_ty(ty: &Ty, ctx: &TranslateCtx) -> TranslatedType {
    match ty {
        Ty::String => TranslatedType::bare("string | _StringRef"),
        Ty::Uint8Array => TranslatedType::bare("Uint8Array | _BytesRef"),
        Ty::Bigint => TranslatedType::bare("bigint | _BigIntRef"),
        Ty::List(inner) => {
            let m = translate_mixed_ty(inner, ctx);
            let r = translate_ref_ty(inner, ctx);
            let mut imports = m.imports;
            imports.extend(r.imports);
            let elem = if m.expr.contains(" | ") || m.expr.contains("=>") {
                format!("({})", m.expr)
            } else {
                m.expr
            };
            TranslatedType {
                expr: format!("{elem}[] | _ListRef<{}>", r.expr),
                imports,
            }
        }
        Ty::Map { key, value, .. } => {
            let kt = translate_ty(key, ctx);
            let vm = translate_mixed_ty(value, ctx);
            let vr = translate_ref_ty(value, ctx);
            let mut imports = kt.imports;
            imports.extend(vm.imports);
            imports.extend(vr.imports);
            let obj = map_expr(key, &kt.expr, &vm.expr);
            TranslatedType {
                expr: format!(
                    "{obj} | globalThis.Map<{}, {}> | _MapRef<{}, {}>",
                    kt.expr, vm.expr, kt.expr, vr.expr
                ),
                imports,
            }
        }
        Ty::Tuple(items) => {
            let mut imports = BTreeSet::new();
            let mut mparts = Vec::new();
            let mut rparts = Vec::new();
            for item in items {
                let m = translate_mixed_ty(item, ctx);
                let r = translate_ref_ty(item, ctx);
                imports.extend(m.imports);
                imports.extend(r.imports);
                mparts.push(m.expr);
                rparts.push(r.expr);
            }
            TranslatedType {
                expr: format!(
                    "[{}] | _TupleRef<[{}]>",
                    mparts.join(", "),
                    rparts.join(", ")
                ),
                imports,
            }
        }
        Ty::Future(..) => translate_ref_ty(ty, ctx),
        Ty::Class(name, args) if ctx.has_class_ref(name) => {
            let plain = translate_ty(ty, ctx);
            let rty = translate_ref_ty(ty, ctx);
            let mut imports = plain.imports;
            imports.extend(rty.imports);
            TranslatedType {
                expr: format!("{} | {}", plain.expr, rty.expr),
                imports,
            }
        }
        Ty::Interface(name, args, _) if args.is_empty() && ctx.has_interface_ref(name) => {
            let rty = translate_ref_ty(ty, ctx);
            TranslatedType {
                expr: format!("{} | unknown", rty.expr),
                imports: rty.imports,
            }
        }
        Ty::TypeAlias(name) => {
            if let Some(target) = ctx.type_alias_target(name) {
                translate_mixed_ty(target, ctx)
            } else {
                translate_ty(ty, ctx)
            }
        }
        Ty::Union(items) => {
            let mut imports = BTreeSet::new();
            let parts: Vec<String> = items
                .iter()
                .map(|item| {
                    let t = translate_mixed_ty(item, ctx);
                    imports.extend(t.imports);
                    if matches!(item, Ty::Function { .. }) || t.expr.contains("=>") {
                        format!("({})", t.expr)
                    } else {
                        t.expr
                    }
                })
                .collect();
            TranslatedType {
                expr: parts.join(" | "),
                imports,
            }
        }
        Ty::Function { params, ret, .. } => {
            // S7 host callback: receives live `*Ref` args and may return mixed value/ref (or Promise of it).
            let ret_t = translate_mixed_ty(ret, ctx);
            let mut imports = ret_t.imports;
            let mut positional = Vec::new();
            for (idx, p) in params.iter().enumerate() {
                let pt = translate_ref_ty(&p.ty, ctx);
                imports.extend(pt.imports);
                let pname = p
                    .name
                    .as_ref()
                    .map(|n| n.as_str().to_string())
                    .unwrap_or_else(|| format!("arg{idx}"));
                let safe = crate::leaf::safe_required_param_names(&[pname.as_str()], false)
                    .pop()
                    .unwrap_or(pname);
                positional.push(format!("{safe}: {}", pt.expr));
            }
            let r = ret_t.expr;
            TranslatedType {
                expr: format!("(({}) => ({r}) | Promise<{r}>)", positional.join(", ")),
                imports,
            }
        }
        _ => translate_ty(ty, ctx),
    }
}

fn is_reflect_kind_type(name: &Name) -> bool {
    const KINDS: &[&str] = &[
        "Array",
        "Class",
        "Enum",
        "Function",
        "Interface",
        "Literal",
        "Map",
        "Primitive",
        "Tuple",
        "Union",
    ];
    name.package().as_str() == "reflect"
        && name.namespace().is_empty()
        && KINDS.contains(&name.name().as_str())
}

fn media_ref(bare: &str, ctx: &TranslateCtx) -> TranslatedType {
    let name = Name::new(
        baml_base::Name::new("baml"),
        vec![baml_base::Name::new("media")],
        baml_base::Name::new(bare),
    );
    render_name_ref(&name, ctx)
}

/// The namespace alias Phase 4 binds to the package root, used to reach
/// root-namespace symbols from a non-root leaf (`_bamlRoot.Foo`). Phase 4
/// emits `import type * as _bamlRoot from "<rel-to-root>"` whenever the
/// root `LeafPath` (empty segments) appears in `imports`.
pub(crate) const ROOT_ALIAS: &str = "_bamlRoot";

/// Render a class/enum/alias name reference.
///
/// The emitted identifier is the BAML name verbatim.
///
/// - Same leaf → bare name, no import.
/// - Root-namespace symbol referenced from a non-root leaf → `_bamlRoot.Name`
///   plus the root `LeafPath` (empty segments) in `imports`.
/// - Otherwise → root-relative dotted path (`lorem.Resume`,
///   `vendor.aws.s3.Bucket`) plus the routed
///   `LeafPath` in `imports`.
fn render_name_ref(name: &Name, ctx: &TranslateCtx) -> TranslatedType {
    let routed = route(name);
    let ident = name.name().as_str();
    if routed == ctx.current_leaf {
        return TranslatedType::bare(ident.to_string());
    }
    let mut imports = BTreeSet::new();
    if routed.segments.is_empty() {
        // Root-namespace symbol from a non-root leaf (the same-leaf case is
        // caught above, so `ctx.current_leaf` is non-root here).
        imports.insert(routed);
        TranslatedType {
            expr: format!("{ROOT_ALIAS}.{ident}"),
            imports,
        }
    } else {
        let dotted = routed.segments.join(".");
        imports.insert(routed);
        TranslatedType {
            expr: format!("{dotted}.{ident}"),
            imports,
        }
    }
}

/// Returned engine functions carry invocation controls; application callbacks
/// keep their application-only signatures.
pub(crate) fn translate_return_ty(ty: &Ty, ctx: &TranslateCtx) -> TranslatedType {
    match ty {
        Ty::Function { params, ret, .. } => {
            let result = translate_return_ty(ret, ctx);
            let mut imports = result.imports;
            let mut positional = Vec::new();
            let mut optional = Vec::new();
            let required_names: Vec<String> = params
                .iter()
                .enumerate()
                .filter(|(_, param)| param.mode != CodegenFunctionParamMode::Optional)
                .map(|(index, param)| {
                    param
                        .name
                        .as_ref()
                        .map_or_else(|| format!("arg{index}"), |name| name.as_str().to_string())
                })
                .collect();
            let required_refs: Vec<&str> = required_names.iter().map(String::as_str).collect();
            let mut projected_required =
                crate::leaf::safe_required_param_names(&required_refs, true).into_iter();
            for (index, param) in params.iter().enumerate() {
                let translated = translate_ty(&param.ty, ctx);
                imports.extend(translated.imports);
                let name = param
                    .name
                    .as_ref()
                    .map_or_else(|| format!("arg{index}"), |name| name.as_str().to_string());
                if param.mode == CodegenFunctionParamMode::Optional {
                    optional.push(format!(
                        "{}?: {} | undefined",
                        crate::leaf::option_field_name(&name),
                        translated.expr
                    ));
                } else {
                    let name = projected_required
                        .next()
                        .expect("every required callback parameter has a projected name");
                    positional.push(format!("{name}: {}", translated.expr));
                }
            }
            let up = "../".repeat(ctx.current_leaf.segments.len());
            let prefix = if up.is_empty() { "./" } else { &up };
            optional.push(format!(
                "$baml?: import(\"{prefix}_invocation.js\").BamlOptions | null | undefined"
            ));
            positional.push(format!("$opts?: {{ {} }} | undefined", optional.join("; ")));
            let args = positional.join(", ");
            TranslatedType {
                expr: format!(
                    "{{ ({args}): Promise<{}>; callSync({args}): {} }}",
                    result.expr, result.expr
                ),
                imports,
            }
        }
        Ty::List(inner) => {
            let mut result = translate_return_ty(inner, ctx);
            if matches!(inner.as_ref(), Ty::Union(..) | Ty::Function { .. }) {
                result.expr = format!("({})[]", result.expr);
            } else {
                result.expr = format!("{}[]", result.expr);
            }
            result
        }
        Ty::Map { key, value, .. } => {
            let key_ty = key;
            let key = translate_ty(key, ctx);
            let value = translate_return_ty(value, ctx);
            let mut imports = key.imports;
            imports.extend(value.imports);
            let expr = map_expr(key_ty, &key.expr, &value.expr);
            TranslatedType { expr, imports }
        }
        Ty::Tuple(items) => {
            let mut imports = BTreeSet::new();
            let parts: Vec<_> = items
                .iter()
                .map(|item| {
                    let result = translate_return_ty(item, ctx);
                    imports.extend(result.imports);
                    result.expr
                })
                .collect();
            TranslatedType {
                expr: format!("[{}]", parts.join(", ")),
                imports,
            }
        }
        Ty::Union(items) => {
            let mut imports = BTreeSet::new();
            let parts: Vec<_> = items
                .iter()
                .map(|item| {
                    let result = translate_return_ty(item, ctx);
                    imports.extend(result.imports);
                    result.expr
                })
                .collect();
            TranslatedType {
                expr: parts.join(" | "),
                imports,
            }
        }
        _ => translate_ty(ty, ctx),
    }
}

/// Host maps have string keys. A generic BAML key parameter does not carry
/// that constraint into TypeScript, so intersect it before using a mapped type.
fn map_expr(key: &Ty, key_expr: &str, value_expr: &str) -> String {
    if key_expr == "string" {
        format!("{{ [key: string]: {value_expr} }}")
    } else if matches!(key, Ty::TypeVar(_)) {
        format!("{{ [key in {key_expr} & string]?: {value_expr} }}")
    } else {
        format!("{{ [key in {key_expr}]?: {value_expr} }}")
    }
}

#[cfg(test)]
mod tests {
    use baml_base::Name as BaseName;

    use super::*;

    struct Case {
        label: &'static str,
        ty: Ty,
        ctx: TranslateCtx<'static>,
        expected_expr: &'static str,
        expected_imports: &'static [&'static [&'static str]],
    }

    fn leaf(segments: &[&str]) -> LeafPath {
        LeafPath {
            segments: segments.iter().map(ToString::to_string).collect(),
        }
    }
    fn ctx(segments: &[&str]) -> TranslateCtx<'static> {
        static EMPTY_POOL: std::sync::LazyLock<SymbolPool> =
            std::sync::LazyLock::new(SymbolPool::new);
        TranslateCtx {
            current_leaf: leaf(segments),
            pool: &EMPTY_POOL,
        }
    }
    fn name(pkg: &str, namespace_path: &[&str], bare_name: &str) -> Name {
        Name::new(
            BaseName::new(pkg),
            namespace_path.iter().map(|s| BaseName::new(*s)).collect(),
            BaseName::new(bare_name),
        )
    }
    fn class_ty(name: Name, args: Vec<Ty>) -> Ty {
        Ty::Class(name, args.into())
    }
    fn enum_ty(name: Name) -> Ty {
        Ty::Enum(name)
    }
    fn enum_variant_ty(name: Name, variant: &str) -> Ty {
        Ty::EnumVariant(name, BaseName::new(variant))
    }
    fn alias_ty(name: Name) -> Ty {
        Ty::TypeAlias(name)
    }
    fn type_var(name: BaseName) -> Ty {
        Ty::TypeVar(baml_sdkgen_types::ParamTy::new(0, name))
    }
    fn list(inner: Box<Ty>) -> Ty {
        Ty::List(inner)
    }
    fn union(members: Vec<Ty>) -> Ty {
        Ty::Union(members.into())
    }
    fn media(kind: MediaKind) -> Ty {
        Ty::Media(kind)
    }
    fn literal(value: Literal) -> Ty {
        Ty::Literal(value, baml_sdkgen_types::Freshness::Regular)
    }
    fn baml_options() -> Ty {
        class_ty(name("baml", &[], "Options"), Vec::new())
    }
    fn callable(params: Vec<baml_sdkgen_types::CallableParam>, ret: Box<Ty>) -> Ty {
        Ty::Function {
            params: params.into(),
            ret,
            throws: Box::new(Ty::Never),
        }
    }
    fn callable_param(ty: Ty) -> baml_sdkgen_types::CallableParam {
        baml_sdkgen_types::CallableParam {
            name: None,
            ty,
            mode: CodegenFunctionParamMode::Required,
        }
    }
    fn optional_callable_param(name: &str, ty: Ty) -> baml_sdkgen_types::CallableParam {
        baml_sdkgen_types::CallableParam {
            name: Some(BaseName::new(name)),
            ty,
            mode: CodegenFunctionParamMode::Optional,
        }
    }

    #[test]
    fn returned_callable_names_are_legal_unique_and_reserve_options() {
        let params = ["default", "new", "arguments", "eval", "$opts", "$opts_"]
            .into_iter()
            .map(|name| baml_sdkgen_types::CallableParam {
                name: Some(BaseName::new(name)),
                ty: Ty::Int,
                mode: CodegenFunctionParamMode::Required,
            })
            .collect();
        let translated = translate_return_ty(&callable(params, boxed(Ty::Int)), &ctx(&[]));
        assert!(translated.expr.contains("default_: number, new_: number, arguments_: number, eval_: number, $opts_: number, $opts__: number, $opts?:"));
        assert!(translated.expr.contains("callSync("));
    }

    /// Every throws shape keeps the same successful callback result contract.
    #[test]
    fn callback_promise_support_is_independent_of_throws() {
        for throws in [
            Ty::Never,
            Ty::Unknown,
            class_ty(name("user", &["errors"], "CallbackError"), Vec::new()),
            union(vec![Ty::String, Ty::Int]),
        ] {
            let ty = Ty::Function {
                params: vec![callable_param(Ty::String)].into(),
                ret: Box::new(Ty::String),
                throws: Box::new(throws),
            };
            let translated = translate_ty(&ty, &ctx(&[]));
            assert_eq!(
                translated.expr,
                "(arg0: string) => string | Promise<string>"
            );
            assert!(translated.imports.is_empty());
        }
    }

    /// Factories await their own result separately from each nested callback.
    #[test]
    fn nested_host_callbacks_keep_promises_at_each_return_boundary() {
        let callback = callable(vec![callable_param(Ty::String)], Box::new(Ty::String));
        let factory = callable(Vec::new(), Box::new(callback.clone()));
        assert_eq!(
            translate_ty(&factory, &ctx(&[])).expr,
            "() => ((arg0: string) => string | Promise<string>) | Promise<((arg0: string) => string | Promise<string>)>"
        );
        let list_factory = callable(Vec::new(), Box::new(list(Box::new(callback))));
        assert_eq!(
            translate_ty(&list_factory, &ctx(&[])).expr,
            "() => ((arg0: string) => string | Promise<string>)[] | Promise<((arg0: string) => string | Promise<string>)[]>"
        );
    }

    #[test]
    fn returned_callables_are_async_and_host_callbacks_may_be() {
        // A function BAML returns: `f(x)` is a Promise; `f.callSync(x)` blocks.
        let adder = callable(
            vec![baml_sdkgen_types::CallableParam {
                name: Some(BaseName::new("x")),
                ty: Ty::Int,
                mode: CodegenFunctionParamMode::Required,
            }],
            boxed(Ty::Int),
        );
        let returned = translate_return_ty(&adder, &ctx(&[]));
        assert!(
            returned.expr.starts_with("{ (x: number, $opts?:"),
            "{}",
            returned.expr
        );
        assert!(
            returned
                .expr
                .contains("): Promise<number>; callSync(x: number, $opts?:"),
            "{}",
            returned.expr
        );
        assert!(returned.expr.ends_with("): number }"), "{}", returned.expr);

        // A host callback may return the value or a Promise of it, and a
        // function BAML passes to it is a BAML closure, typed as above.
        let hof = callable(
            vec![baml_sdkgen_types::CallableParam {
                name: Some(BaseName::new("f")),
                ty: adder,
                mode: CodegenFunctionParamMode::Required,
            }],
            boxed(Ty::Int),
        );
        let callback = translate_ty(&hof, &ctx(&[])).expr;
        assert!(callback.starts_with("(f: { (x: number"), "{callback}");
        assert!(callback.contains("callSync(x: number"), "{callback}");
        assert!(
            callback.ends_with(") => number | Promise<number>"),
            "{callback}"
        );
    }

    #[test]
    fn returned_callable_maps_preserve_partial_enum_keys() {
        let ty = Ty::Map {
            key: Box::new(enum_ty(name("user", &[], "Color"))),
            value: Box::new(callable(Vec::new(), boxed(Ty::Int))),
        };
        let translated = translate_return_ty(&ty, &ctx(&[]));
        assert!(translated.expr.contains("]?: { ("));
        assert!(translated.expr.contains("callSync("));
    }

    #[test]
    fn generic_map_returns_constrain_keys_in_both_value_and_callable_types() {
        let key = type_var(BaseName::new("K"));
        let values = Ty::Map {
            key: Box::new(key.clone()),
            value: Box::new(Ty::Int),
        };
        assert_eq!(
            translate_ty(&values, &ctx(&[])).expr,
            "{ [key in K & string]?: number }"
        );
        let callbacks = Ty::Map {
            key: Box::new(key),
            value: Box::new(callable(Vec::new(), boxed(Ty::Int))),
        };
        let returned = translate_return_ty(&callbacks, &ctx(&[])).expr;
        assert!(returned.starts_with("{ [key in K & string]?: { ("));
        assert!(returned.contains("callSync("));
    }

    #[test]
    fn returned_callable_tuple_slots_keep_invocation_controls() {
        let ty = Ty::Tuple(vec![callable(Vec::new(), boxed(Ty::Int)), Ty::String].into());
        let translated = translate_return_ty(&ty, &ctx(&[]));
        assert!(translated.expr.starts_with("[{ ("));
        assert!(translated.expr.contains("): Promise<number>; callSync("));
        assert!(translated.expr.ends_with(", string]"));
    }

    /// Forces this test file to be updated whenever a `Ty` variant is added.
    fn check_exhaustive(ty: &Ty) {
        match ty {
            Ty::Int
            | Ty::Bigint
            | Ty::Float
            | Ty::String
            | Ty::Bool
            | Ty::Null
            | Ty::Literal(..)
            | Ty::Uint8Array
            | Ty::Media(..)
            | Ty::Class(..)
            | Ty::Interface(..)
            | Ty::Enum(..)
            | Ty::EnumVariant(..)
            | Ty::TypeAlias(..)
            | Ty::TypeVar(..)
            | Ty::List(..)
            | Ty::Map { .. }
            | Ty::Union(..)
            | Ty::Tuple(..)
            | Ty::Unknown
            | Ty::AssociatedTypeProjection { .. }
            | Ty::Function { .. }
            | Ty::Future(..)
            | Ty::Never
            | Ty::Type
            | Ty::Resource
            | Ty::PromptAst => {}
        }
    }

    fn assert_ty(case: &Case) {
        check_exhaustive(&case.ty);
        let result = translate_ty(&case.ty, &case.ctx);
        assert_eq!(
            result.expr, case.expected_expr,
            "expr mismatch for case {}",
            case.label
        );
        let expected_imports: BTreeSet<LeafPath> = case
            .expected_imports
            .iter()
            .map(|segs| LeafPath {
                segments: segs.iter().map(ToString::to_string).collect(),
            })
            .collect();
        assert_eq!(
            result.imports, expected_imports,
            "imports mismatch for case {}",
            case.label
        );
    }

    fn boxed(ty: Ty) -> Box<Ty> {
        Box::new(ty)
    }

    #[test]
    fn translate_ty_matrix() {
        let cls = |pkg, ns: &[&str], n| class_ty(name(pkg, ns, n), vec![]);
        let cases: Vec<Case> = vec![
            // ── Primitives ──
            Case {
                label: "int",
                ty: Ty::Int,
                ctx: ctx(&[]),
                expected_expr: "number",
                expected_imports: &[],
            },
            Case {
                label: "bigint",
                ty: Ty::Bigint,
                ctx: ctx(&[]),
                expected_expr: "bigint",
                expected_imports: &[],
            },
            Case {
                label: "float",
                ty: Ty::Float,
                ctx: ctx(&[]),
                expected_expr: "number",
                expected_imports: &[],
            },
            Case {
                label: "string",
                ty: Ty::String,
                ctx: ctx(&[]),
                expected_expr: "string",
                expected_imports: &[],
            },
            Case {
                label: "bool",
                ty: Ty::Bool,
                ctx: ctx(&[]),
                expected_expr: "boolean",
                expected_imports: &[],
            },
            Case {
                label: "null",
                ty: Ty::Null,
                ctx: ctx(&[]),
                expected_expr: "null",
                expected_imports: &[],
            },
            Case {
                label: "uint8array",
                ty: Ty::Uint8Array,
                ctx: ctx(&[]),
                expected_expr: "Uint8Array",
                expected_imports: &[],
            },
            Case {
                label: "unknown",
                ty: Ty::Unknown,
                ctx: ctx(&[]),
                expected_expr: "unknown",
                expected_imports: &[],
            },
            Case {
                label: "never",
                ty: Ty::Never,
                ctx: ctx(&[]),
                expected_expr: "never",
                expected_imports: &[],
            },
            Case {
                label: "baml_options",
                ty: baml_options(),
                ctx: ctx(&[]),
                expected_expr: "baml.Options",
                expected_imports: &[&["baml"]],
            },
            // ── Literals ──
            Case {
                label: "lit_int",
                ty: literal(Literal::Int(42)),
                ctx: ctx(&[]),
                expected_expr: "42",
                expected_imports: &[],
            },
            Case {
                label: "lit_bigint",
                ty: literal(Literal::Bigint(42i64.into())),
                ctx: ctx(&[]),
                expected_expr: "42n",
                expected_imports: &[],
            },
            Case {
                label: "lit_string",
                ty: literal(Literal::String("hi \"x\"".into())),
                ctx: ctx(&[]),
                expected_expr: "\"hi \\\"x\\\"\"",
                expected_imports: &[],
            },
            Case {
                label: "lit_true",
                ty: literal(Literal::Bool(true)),
                ctx: ctx(&[]),
                expected_expr: "true",
                expected_imports: &[],
            },
            Case {
                label: "lit_false",
                ty: literal(Literal::Bool(false)),
                ctx: ctx(&[]),
                expected_expr: "false",
                expected_imports: &[],
            },
            Case {
                label: "lit_float",
                ty: literal(Literal::Float("3.14".into())),
                ctx: ctx(&[]),
                expected_expr: "number",
                expected_imports: &[],
            },
            // ── Media ──
            Case {
                label: "media_image_from_user",
                ty: media(MediaKind::Image),
                ctx: ctx(&["lorem"]),
                expected_expr: "baml.media.Image",
                expected_imports: &[&["baml", "media"]],
            },
            Case {
                label: "media_audio_from_user",
                ty: media(MediaKind::Audio),
                ctx: ctx(&["lorem"]),
                expected_expr: "baml.media.Audio",
                expected_imports: &[&["baml", "media"]],
            },
            Case {
                label: "media_video_from_user",
                ty: media(MediaKind::Video),
                ctx: ctx(&["lorem"]),
                expected_expr: "baml.media.Video",
                expected_imports: &[&["baml", "media"]],
            },
            Case {
                label: "media_pdf_from_user",
                ty: media(MediaKind::Pdf),
                ctx: ctx(&["lorem"]),
                expected_expr: "baml.media.Pdf",
                expected_imports: &[&["baml", "media"]],
            },
            Case {
                label: "media_image_same_leaf",
                ty: media(MediaKind::Image),
                ctx: ctx(&["baml", "media"]),
                expected_expr: "Image",
                expected_imports: &[],
            },
            Case {
                label: "media_generic",
                ty: media(MediaKind::Generic),
                ctx: ctx(&[]),
                expected_expr: "unknown",
                expected_imports: &[],
            },
            // ── Containers ──
            Case {
                label: "optional_string",
                ty: union(vec![Ty::String, Ty::Null]),
                ctx: ctx(&[]),
                expected_expr: "string | null",
                expected_imports: &[],
            },
            Case {
                label: "list_int",
                ty: list(boxed(Ty::Int)),
                ctx: ctx(&[]),
                expected_expr: "number[]",
                expected_imports: &[],
            },
            Case {
                label: "list_optional_string",
                ty: list(boxed(union(vec![Ty::String, Ty::Null]))),
                ctx: ctx(&[]),
                expected_expr: "(string | null)[]",
                expected_imports: &[],
            },
            Case {
                label: "list_callback",
                ty: list(boxed(callable(Vec::new(), boxed(Ty::Bool)))),
                ctx: ctx(&[]),
                expected_expr: "(() => boolean | Promise<boolean>)[]",
                expected_imports: &[],
            },
            Case {
                label: "tuple_int_string",
                ty: Ty::Tuple(vec![Ty::Int, Ty::String].into()),
                ctx: ctx(&[]),
                expected_expr: "[number, string]",
                expected_imports: &[],
            },
            Case {
                label: "one_tuple",
                ty: Ty::Tuple(vec![Ty::Bool].into()),
                ctx: ctx(&[]),
                expected_expr: "[boolean]",
                expected_imports: &[],
            },
            Case {
                label: "list_of_tuple",
                ty: list(boxed(Ty::Tuple(
                    vec![union(vec![Ty::String, Ty::Null]), media(MediaKind::Image)].into(),
                ))),
                ctx: ctx(&["lorem"]),
                expected_expr: "[string | null, baml.media.Image][]",
                expected_imports: &[&["baml", "media"]],
            },
            Case {
                label: "optional_tuple",
                ty: union(vec![Ty::Tuple(vec![Ty::Int].into()), Ty::Null]),
                ctx: ctx(&[]),
                expected_expr: "[number] | null",
                expected_imports: &[],
            },
            Case {
                label: "optional_list_string",
                ty: union(vec![list(boxed(Ty::String)), Ty::Null]),
                ctx: ctx(&[]),
                expected_expr: "string[] | null",
                expected_imports: &[],
            },
            Case {
                label: "map_string_int",
                ty: Ty::Map {
                    key: boxed(Ty::String),
                    value: boxed(Ty::Int),
                },
                ctx: ctx(&[]),
                expected_expr: "{ [key: string]: number }",
                expected_imports: &[],
            },
            Case {
                label: "union_three",
                ty: union(vec![Ty::Int, Ty::String, Ty::Bool]),
                ctx: ctx(&[]),
                expected_expr: "number | string | boolean",
                expected_imports: &[],
            },
            Case {
                label: "nullable_callback",
                ty: union(vec![callable(Vec::new(), boxed(Ty::Bool)), Ty::Null]),
                ctx: ctx(&[]),
                expected_expr: "(() => boolean | Promise<boolean>) | null",
                expected_imports: &[],
            },
            // ── Name refs (same / cross leaf) ──
            Case {
                label: "class_same_leaf",
                ty: cls("user", &["lorem"], "Resume"),
                ctx: ctx(&["lorem"]),
                expected_expr: "Resume",
                expected_imports: &[],
            },
            Case {
                label: "class_cross_leaf",
                ty: cls("user", &["lorem"], "Resume"),
                ctx: ctx(&["ipsum"]),
                expected_expr: "lorem.Resume",
                expected_imports: &[&["lorem"]],
            },
            Case {
                label: "class_root_from_leaf",
                ty: cls("user", &[], "Foo"),
                ctx: ctx(&["lorem"]),
                expected_expr: "_bamlRoot.Foo",
                expected_imports: &[&[]],
            },
            Case {
                label: "class_root_from_root",
                ty: cls("user", &[], "Foo"),
                ctx: ctx(&[]),
                expected_expr: "Foo",
                expected_imports: &[],
            },
            Case {
                label: "enum_cross_leaf",
                ty: enum_ty(name("user", &["ipsum"], "Sentiment")),
                ctx: ctx(&["lorem"]),
                expected_expr: "ipsum.Sentiment",
                expected_imports: &[&["ipsum"]],
            },
            Case {
                label: "enum_variant_cross_leaf",
                ty: enum_variant_ty(name("user", &["ipsum"], "Status"), "Active"),
                ctx: ctx(&["lorem"]),
                expected_expr: "ipsum.Status.Active",
                expected_imports: &[&["ipsum"]],
            },
            Case {
                label: "alias_cross_leaf",
                ty: alias_ty(name("user", &["aliases"], "Json")),
                ctx: ctx(&["lorem"]),
                expected_expr: "aliases.Json",
                expected_imports: &[&["aliases"]],
            },
            Case {
                label: "vendor_class",
                ty: cls("aws", &["s3"], "Bucket"),
                ctx: ctx(&["lorem"]),
                expected_expr: "vendor.aws.s3.Bucket",
                expected_imports: &[&["vendor", "aws", "s3"]],
            },
            Case {
                label: "baml_class",
                ty: cls("baml", &["http"], "Response"),
                ctx: ctx(&["lorem"]),
                expected_expr: "baml.http.Response",
                expected_imports: &[&["baml", "http"]],
            },
            Case {
                label: "typevar",
                ty: type_var(BaseName::new("T")),
                ctx: ctx(&[]),
                expected_expr: "T",
                expected_imports: &[],
            },
            // ── Generics ──
            Case {
                label: "generic_same_leaf",
                ty: class_ty(name("user", &["lorem"], "Box"), vec![Ty::Int]),
                ctx: ctx(&["lorem"]),
                expected_expr: "Box<number>",
                expected_imports: &[],
            },
            Case {
                label: "generic_cross_leaf",
                ty: class_ty(name("user", &["lorem"], "Box"), vec![Ty::Int]),
                ctx: ctx(&["ipsum"]),
                expected_expr: "lorem.Box<number>",
                expected_imports: &[&["lorem"]],
            },
            Case {
                label: "generic_list_arg",
                ty: class_ty(name("user", &["lorem"], "Box"), vec![list(boxed(Ty::Int))]),
                ctx: ctx(&["lorem"]),
                expected_expr: "Box<number[]>",
                expected_imports: &[],
            },
            Case {
                label: "generic_nested",
                ty: class_ty(
                    name("user", &["lorem"], "Box"),
                    vec![class_ty(name("user", &["lorem"], "Box"), vec![Ty::Int])],
                ),
                ctx: ctx(&["lorem"]),
                expected_expr: "Box<Box<number>>",
                expected_imports: &[],
            },
            Case {
                label: "generic_typevar_arg",
                ty: class_ty(
                    name("user", &["lorem"], "Box"),
                    vec![type_var(BaseName::new("T"))],
                ),
                ctx: ctx(&["lorem"]),
                expected_expr: "Box<T>",
                expected_imports: &[],
            },
            Case {
                label: "map_typevar_value",
                ty: Ty::Map {
                    key: boxed(Ty::String),
                    value: boxed(type_var(BaseName::new("V"))),
                },
                ctx: ctx(&[]),
                expected_expr: "{ [key: string]: V }",
                expected_imports: &[],
            },
            // ── Callable ──
            Case {
                label: "callable_zero",
                ty: callable(vec![], boxed(Ty::Bool)),
                ctx: ctx(&[]),
                expected_expr: "() => boolean | Promise<boolean>",
                expected_imports: &[],
            },
            Case {
                label: "callable_required",
                ty: callable(
                    vec![callable_param(Ty::Int), callable_param(Ty::String)],
                    boxed(Ty::Bool),
                ),
                ctx: ctx(&[]),
                expected_expr: "(arg0: number, arg1: string) => boolean | Promise<boolean>",
                expected_imports: &[],
            },
            Case {
                label: "callable_optional_only",
                ty: callable(vec![optional_callable_param("x", Ty::Int)], boxed(Ty::Bool)),
                ctx: ctx(&[]),
                expected_expr: "($opts?: { x?: number | undefined } | undefined) => boolean | Promise<boolean>",
                expected_imports: &[],
            },
            Case {
                label: "callable_required_and_optional",
                ty: callable(
                    vec![
                        baml_sdkgen_types::CallableParam {
                            name: Some(BaseName::new("x")),
                            ty: Ty::Int,
                            mode: CodegenFunctionParamMode::Required,
                        },
                        optional_callable_param("y", Ty::Int),
                    ],
                    boxed(Ty::String),
                ),
                ctx: ctx(&[]),
                expected_expr: "(x: number, $opts?: { y?: number | undefined } | undefined) => string | Promise<string>",
                expected_imports: &[],
            },
            Case {
                label: "callable_generic_arg",
                ty: callable(
                    vec![callable_param(list(boxed(Ty::Int)))],
                    boxed(union(vec![Ty::String, Ty::Null])),
                ),
                ctx: ctx(&[]),
                expected_expr: "(arg0: number[]) => string | null | Promise<string | null>",
                expected_imports: &[],
            },
        ];

        for case in &cases {
            assert_ty(case);
        }
    }
}

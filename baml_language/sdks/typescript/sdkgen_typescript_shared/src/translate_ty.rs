use std::collections::{BTreeSet, HashSet};

use baml_base::{Literal, MediaKind};
use baml_sdkgen_types::{ClassCrossing, CodegenFunctionParamMode, Name, Symbol, SymbolPool, Ty};

use crate::{
    routing::{LeafPath, route},
    ts_string,
};

#[derive(Clone)]
pub(crate) struct TranslateCtx<'a> {
    pub(crate) current_leaf: LeafPath,
    pub(crate) pool: &'a SymbolPool,
}

impl TranslateCtx<'_> {
    fn crossing(&self, name: &Name) -> Option<ClassCrossing> {
        match self.pool.get(name)? {
            Symbol::Class(class) => Some(class.crossing),
            Symbol::Enum(_) | Symbol::TypeAlias(_) | Symbol::Function(_) | Symbol::Interface(_) => {
                None
            }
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
        Ty::Type => TranslatedType::bare("BamlType"),
        Ty::Resource | Ty::PromptAst => TranslatedType::bare("unknown"),
        Ty::Future(ok, _) => {
            let inner = translate_ty(ok, ctx);
            TranslatedType {
                expr: format!("_FutureRef<{}>", inner.expr),
                imports: inner.imports,
            }
        }

        Ty::Literal(Literal::Int(value), ..) => TranslatedType::bare(format!("{value}")),
        Ty::Literal(Literal::Bigint(value), ..) => TranslatedType::bare(format!("{value}n")),
        Ty::Literal(Literal::String(value), ..) => TranslatedType::bare(ts_string(value)),
        Ty::Literal(Literal::Bool(true), ..) => TranslatedType::bare("true"),
        Ty::Literal(Literal::Bool(false), ..) => TranslatedType::bare("false"),
        Ty::Literal(Literal::Float(_), ..) => TranslatedType::bare("number"),

        Ty::Media(MediaKind::Image) => media_ref("Image", ctx),
        Ty::Media(MediaKind::Audio) => media_ref("Audio", ctx),
        Ty::Media(MediaKind::Video) => media_ref("Video", ctx),
        Ty::Media(MediaKind::Pdf) => media_ref("Pdf", ctx),
        Ty::Media(MediaKind::Generic) => TranslatedType::bare("unknown"),

        Ty::List(inner) => {
            let needs_parentheses = matches!(inner.as_ref(), Ty::Union(..) | Ty::Function { .. });
            let inner = translate_ty(inner, ctx);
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
            if is_reflect_kind_type(name) {
                return TranslatedType::bare("BamlType");
            }
            match ctx.crossing(name) {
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

/// Translate a BAML type for the native Bridge3 single-type handle-only SDK.
///
/// Every non-function type has the exact same TypeScript type on both input and output:
/// - `class Person` -> `Person` (live `_BamlRef` subclass, no `Ref` suffix)
/// - `string` -> `string`, `uint8array` -> `Uint8Array`, `bigint` -> `bigint`
/// - `T[]` -> `_ListRef<T>`, `map<K, V>` -> `_MapRef<K, V>`, `(T1, T2)` -> `_TupleRef<[T1, T2]>`
/// - `Future<T, E>` -> `_FutureRef<T>`
///
/// `is_output` affects `Ty::Function` (and `Ty::TypeAlias` definitions that
/// contain a function type in a direction-sensitive position):
/// - `true` (returned BAML closure): `(((...) => Promise<R>) & { callSync(...): R })`
/// - `false` (host callback passed to BAML): `(...) => R | Promise<R>`
///   (type aliases containing function types expand in input position so plain
///   host callbacks are accepted, while output positions keep the alias name)
pub(crate) fn translate_native_ty(ty: &Ty, ctx: &TranslateCtx, is_output: bool) -> TranslatedType {
    translate_native_ty_inner(ty, ctx, is_output, &mut HashSet::new())
}

/// Whether `ty` contains a `Ty::Function` in a position whose TypeScript type
/// differs between input (host callback) and output (returned BAML closure
/// with `.callSync`).
fn alias_differs_by_direction(ty: &Ty, pool: &SymbolPool, visiting: &mut HashSet<Name>) -> bool {
    match ty {
        Ty::Function { .. } => true,
        Ty::List(inner) => alias_differs_by_direction(inner, pool, visiting),
        Ty::Map { value, .. } => alias_differs_by_direction(value, pool, visiting),
        Ty::Tuple(items) | Ty::Union(items) => items
            .iter()
            .any(|item| alias_differs_by_direction(item, pool, visiting)),
        Ty::TypeAlias(name) => {
            if !visiting.insert(name.clone()) {
                return false;
            }
            let differs = match pool.get(name) {
                Some(Symbol::TypeAlias(alias)) => {
                    alias_differs_by_direction(&alias.resolves_to, pool, visiting)
                }
                _ => false,
            };
            visiting.remove(name);
            differs
        }
        Ty::Int
        | Ty::Bigint
        | Ty::Float
        | Ty::String
        | Ty::Bool
        | Ty::Null
        | Ty::Uint8Array
        | Ty::Unknown
        | Ty::AssociatedTypeProjection { .. }
        | Ty::Interface(..)
        | Ty::Resource
        | Ty::PromptAst
        | Ty::Never
        | Ty::Type
        | Ty::Literal(..)
        | Ty::Media(..)
        | Ty::Future(..)
        | Ty::Class(..)
        | Ty::Enum(..)
        | Ty::EnumVariant(..)
        | Ty::TypeVar(..) => false,
    }
}

/// Whether `ty` is directly a `Ty::Function`, or a chain of `Ty::TypeAlias`
/// definitions that resolves directly to one.
fn resolves_to_function(ty: &Ty, pool: &SymbolPool) -> bool {
    let mut cur = ty;
    let mut seen = HashSet::new();
    while let Ty::TypeAlias(name) = cur {
        if !seen.insert(name.clone()) {
            return false;
        }
        match pool.get(name) {
            Some(Symbol::TypeAlias(alias)) => cur = &alias.resolves_to,
            _ => return false,
        }
    }
    matches!(cur, Ty::Function { .. })
}

fn translate_native_ty_inner(
    ty: &Ty,
    ctx: &TranslateCtx,
    is_output: bool,
    visiting: &mut HashSet<Name>,
) -> TranslatedType {
    match ty {
        Ty::Int | Ty::Float => TranslatedType::bare("number"),
        Ty::Bigint => TranslatedType::bare("bigint"),
        Ty::String => TranslatedType::bare("string"),
        Ty::Bool => TranslatedType::bare("boolean"),
        Ty::Null => TranslatedType::bare("null"),
        Ty::Uint8Array => TranslatedType::bare("Uint8Array"),
        Ty::Interface(name, args, _) => {
            let mut result = render_name_ref(name, ctx);
            if !args.is_empty() {
                let mut arg_imports = BTreeSet::new();
                let arg_strs: Vec<String> = args
                    .iter()
                    .map(|a| {
                        let t = translate_native_ty_inner(a, ctx, true, visiting);
                        arg_imports.extend(t.imports);
                        t.expr
                    })
                    .collect();
                result.expr = format!("{}<{}>", result.expr, arg_strs.join(", "));
                result.imports.extend(arg_imports);
            }
            result
        }
        Ty::Unknown | Ty::AssociatedTypeProjection { .. } | Ty::Resource | Ty::PromptAst => {
            TranslatedType::bare("unknown")
        }
        Ty::Never => TranslatedType::bare("never"),
        Ty::Type => TranslatedType::bare("BamlType"),

        Ty::Literal(Literal::Int(value), ..) => TranslatedType::bare(format!("{value}")),
        Ty::Literal(Literal::Bigint(value), ..) => TranslatedType::bare(format!("{value}n")),
        Ty::Literal(Literal::String(value), ..) => TranslatedType::bare(ts_string(value)),
        Ty::Literal(Literal::Bool(true), ..) => TranslatedType::bare("true"),
        Ty::Literal(Literal::Bool(false), ..) => TranslatedType::bare("false"),
        Ty::Literal(Literal::Float(_), ..) => TranslatedType::bare("number"),

        Ty::Media(MediaKind::Image) => media_ref("Image", ctx),
        Ty::Media(MediaKind::Audio) => media_ref("Audio", ctx),
        Ty::Media(MediaKind::Video) => media_ref("Video", ctx),
        Ty::Media(MediaKind::Pdf) => media_ref("Pdf", ctx),
        Ty::Media(MediaKind::Generic) => TranslatedType::bare("unknown"),

        Ty::List(inner) => {
            let t = translate_native_ty_inner(inner, ctx, is_output, visiting);
            TranslatedType {
                expr: format!("_ListRef<{}>", t.expr),
                imports: t.imports,
            }
        }
        Ty::Map { key, value, .. } => {
            let kt = translate_native_ty_inner(key, ctx, true, visiting);
            let vt = translate_native_ty_inner(value, ctx, is_output, visiting);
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
                    let t = translate_native_ty_inner(item, ctx, is_output, visiting);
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
            let t = translate_native_ty_inner(ok, ctx, true, visiting);
            TranslatedType {
                expr: format!("_FutureRef<{}>", t.expr),
                imports: t.imports,
            }
        }
        Ty::Class(name, args) => {
            if is_reflect_kind_type(name) {
                return TranslatedType::bare("BamlType");
            }
            if matches!(ctx.crossing(name), Some(ClassCrossing::HostValue)) {
                debug_assert!(args.is_empty(), "`{name}` takes no type arguments");
                return TranslatedType::bare("_BamlHandle");
            }
            let mut result = render_name_ref(name, ctx);
            if !args.is_empty() {
                let mut arg_imports = BTreeSet::new();
                let arg_strs: Vec<String> = args
                    .iter()
                    .map(|a| {
                        let t = translate_native_ty_inner(a, ctx, true, visiting);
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
        Ty::TypeAlias(name) => {
            if !is_output
                && !visiting.contains(name)
                && let Some(Symbol::TypeAlias(alias)) = ctx.pool.get(name)
                && alias_differs_by_direction(
                    &alias.resolves_to,
                    ctx.pool,
                    &mut HashSet::from([name.clone()]),
                )
            {
                visiting.insert(name.clone());
                let expanded = translate_native_ty_inner(&alias.resolves_to, ctx, false, visiting);
                visiting.remove(name);
                expanded
            } else {
                render_name_ref(name, ctx)
            }
        }
        Ty::TypeVar(name) => TranslatedType::bare(name.as_str().to_string()),
        Ty::Union(items) => {
            let mut imports = BTreeSet::new();
            let parts: Vec<String> = items
                .iter()
                .map(|item| {
                    let t = translate_native_ty_inner(item, ctx, is_output, visiting);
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
            let required_names: Vec<String> = params
                .iter()
                .enumerate()
                .filter(|(_, p)| p.mode != CodegenFunctionParamMode::Optional)
                .map(|(idx, p)| {
                    p.name
                        .as_ref()
                        .map_or_else(|| format!("arg{idx}"), |n| n.as_str().to_string())
                })
                .collect();
            let required_refs: Vec<&str> = required_names.iter().map(String::as_str).collect();
            let has_optional = params
                .iter()
                .any(|p| p.mode == CodegenFunctionParamMode::Optional);
            if is_output {
                // Returned BAML closure: async callable + `.callSync(...)` with trailing `$opts`.
                let ret_t = translate_native_ty_inner(ret, ctx, true, visiting);
                let mut imports = ret_t.imports;
                let mut projected_required =
                    crate::leaf::safe_required_param_names(&required_refs, true).into_iter();
                let mut positional = Vec::new();
                let mut optional = Vec::new();
                for (idx, p) in params.iter().enumerate() {
                    let pt = translate_native_ty_inner(&p.ty, ctx, false, visiting);
                    imports.extend(pt.imports);
                    let name = p
                        .name
                        .as_ref()
                        .map_or_else(|| format!("arg{idx}"), |n| n.as_str().to_string());
                    if p.mode == CodegenFunctionParamMode::Optional {
                        optional.push(format!(
                            "{}?: {} | undefined",
                            crate::leaf::option_field_name(&name),
                            pt.expr
                        ));
                    } else {
                        let safe = projected_required
                            .next()
                            .expect("every required callback parameter has a projected name");
                        positional.push(format!("{safe}: {}", pt.expr));
                    }
                }
                let up = "../".repeat(ctx.current_leaf.segments.len());
                let prefix = if up.is_empty() { "./" } else { &up };
                optional.push(format!(
                    "$baml?: import(\"{prefix}_invocation.js\").BamlOptions | null | undefined"
                ));
                positional.push(format!("$opts?: {{ {} }} | undefined", optional.join("; ")));
                let args = positional.join(", ");
                let r = ret_t.expr;
                TranslatedType {
                    expr: format!("((({args}) => Promise<{r}>) & {{ callSync({args}): {r} }})"),
                    imports,
                }
            } else {
                // Host callback passed to BAML: receives live native values, returns sync or Promise.
                let ret_t = translate_native_ty_inner(ret, ctx, false, visiting);
                let mut imports = ret_t.imports;
                let mut projected_required =
                    crate::leaf::safe_required_param_names(&required_refs, has_optional)
                        .into_iter();
                let mut positional = Vec::new();
                let mut optional = Vec::new();
                for (idx, p) in params.iter().enumerate() {
                    let pt = translate_native_ty_inner(&p.ty, ctx, true, visiting);
                    imports.extend(pt.imports);
                    let name = p
                        .name
                        .as_ref()
                        .map_or_else(|| format!("arg{idx}"), |n| n.as_str().to_string());
                    if p.mode == CodegenFunctionParamMode::Optional {
                        optional.push(format!(
                            "{}?: {} | undefined",
                            crate::leaf::option_field_name(&name),
                            pt.expr
                        ));
                    } else {
                        let safe = projected_required
                            .next()
                            .expect("every required callback parameter has a projected name");
                        positional.push(format!("{safe}: {}", pt.expr));
                    }
                }
                if !optional.is_empty() {
                    positional.push(format!("$opts?: {{ {} }}", optional.join("; ")));
                }
                let r = ret_t.expr;
                let ret_expr = if matches!(ret.as_ref(), Ty::Function { .. })
                    || (resolves_to_function(ret, ctx.pool) && r.contains("=>"))
                {
                    format!("({r})")
                } else {
                    r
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

pub(crate) const ROOT_ALIAS: &str = "_bamlRoot";

fn render_name_ref(name: &Name, ctx: &TranslateCtx) -> TranslatedType {
    let routed = route(name);
    let ident = match ctx.pool.get(name) {
        Some(Symbol::Class(c)) => c.explicit_name.as_deref().unwrap_or(name.name().as_str()),
        Some(Symbol::Enum(e)) => e.explicit_name.as_deref().unwrap_or(name.name().as_str()),
        Some(Symbol::Function(f)) => f.explicit_name.as_deref().unwrap_or(name.name().as_str()),
        _ => name.name().as_str(),
    };
    if routed == ctx.current_leaf {
        return TranslatedType::bare(ident.to_string());
    }
    let mut imports = BTreeSet::new();
    if routed.segments.is_empty() {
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
    translate_return_ty_inner(ty, ctx, &mut HashSet::new())
}

fn translate_return_ty_inner(
    ty: &Ty,
    ctx: &TranslateCtx,
    visiting: &mut HashSet<Name>,
) -> TranslatedType {
    match ty {
        Ty::Function { params, ret, .. } => {
            let result = translate_return_ty_inner(ret, ctx, visiting);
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
            let mut result = translate_return_ty_inner(inner, ctx, visiting);
            let needs_parens = matches!(inner.as_ref(), Ty::Union(..) | Ty::Function { .. })
                || (matches!(inner.as_ref(), Ty::TypeAlias(_))
                    && (result.expr.contains(" | ") || result.expr.contains("=>")));
            if needs_parens {
                result.expr = format!("({})[]", result.expr);
            } else {
                result.expr = format!("{}[]", result.expr);
            }
            result
        }
        Ty::Map { key, value, .. } => {
            let key_ty = key;
            let key = translate_ty(key, ctx);
            let value = translate_return_ty_inner(value, ctx, visiting);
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
                    let result = translate_return_ty_inner(item, ctx, visiting);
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
                    let result = translate_return_ty_inner(item, ctx, visiting);
                    imports.extend(result.imports);
                    result.expr
                })
                .collect();
            TranslatedType {
                expr: parts.join(" | "),
                imports,
            }
        }
        Ty::TypeAlias(name) => {
            if !visiting.contains(name)
                && let Some(Symbol::TypeAlias(alias)) = ctx.pool.get(name)
                && alias_differs_by_direction(
                    &alias.resolves_to,
                    ctx.pool,
                    &mut HashSet::from([name.clone()]),
                )
            {
                visiting.insert(name.clone());
                let expanded = translate_return_ty_inner(&alias.resolves_to, ctx, visiting);
                visiting.remove(name);
                expanded
            } else {
                render_name_ref(name, ctx)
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
    } else if key_expr == "boolean" {
        format!("{{ true?: {value_expr}; false?: {value_expr} }}")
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

    #[test]
    fn translate_native_ty_uses_single_handle_types_for_input_and_output() {
        let person = class_ty(name("user", &[], "Person"), vec![]);
        let cases: &[(&str, Ty, &str)] = &[
            ("string", Ty::String, "string"),
            ("uint8array", Ty::Uint8Array, "Uint8Array"),
            ("bigint", Ty::Bigint, "bigint"),
            ("class", person.clone(), "Person"),
            ("list_string", list(boxed(Ty::String)), "_ListRef<string>"),
            (
                "list_class",
                list(boxed(person.clone())),
                "_ListRef<Person>",
            ),
            (
                "map_opt_class",
                Ty::Map {
                    key: boxed(Ty::String),
                    value: boxed(union(vec![person.clone(), Ty::Null])),
                },
                "_MapRef<string, Person | null>",
            ),
            (
                "tuple",
                Ty::Tuple(vec![Ty::Int, Ty::String].into()),
                "_TupleRef<[number, string]>",
            ),
            (
                "future",
                Ty::Future(boxed(person.clone()), boxed(Ty::Never)),
                "_FutureRef<Person>",
            ),
        ];
        for (label, ty, expected) in cases {
            assert_eq!(
                translate_native_ty(ty, &ctx(&[]), false).expr,
                *expected,
                "input mismatch for {label}"
            );
            assert_eq!(
                translate_native_ty(ty, &ctx(&[]), true).expr,
                *expected,
                "output mismatch for {label}"
            );
        }

        // Callbacks (input) vs returned closures (output)
        let cb = callable(vec![callable_param(person)], boxed(Ty::Null));
        assert_eq!(
            translate_native_ty(&cb, &ctx(&[]), false).expr,
            "(arg0: Person) => null | Promise<null>"
        );
        assert_eq!(
            translate_native_ty(&cb, &ctx(&[]), true).expr,
            "(((arg0: Person, $opts?: { $baml?: import(\"./_invocation.js\").BamlOptions | null | undefined } | undefined) => Promise<null>) & { callSync(arg0: Person, $opts?: { $baml?: import(\"./_invocation.js\").BamlOptions | null | undefined } | undefined): null })"
        );
    }

    #[test]
    fn native_and_bridge_callback_type_aliases_use_distinct_input_and_output_types() {
        let origin = baml_sdkgen_types::Origin {
            source_file_path: "test.baml".to_string(),
            span_start: 0,
        };
        let mut pool = SymbolPool::new();
        let insert_alias = |pool: &mut SymbolPool, bare: &str, resolves_to: Ty, recursive: bool| {
            let n = name("user", &[], bare);
            pool.insert(
                n.clone(),
                Symbol::TypeAlias(baml_sdkgen_types::TypeAlias {
                    name: n.clone(),
                    resolves_to,
                    recursive,
                    origin: origin.clone(),
                }),
            );
            n
        };

        let int_fn = callable(
            vec![baml_sdkgen_types::CallableParam {
                name: Some(BaseName::new("x")),
                ty: Ty::Int,
                mode: CodegenFunctionParamMode::Required,
            }],
            boxed(Ty::Int),
        );
        let transform = insert_alias(&mut pool, "Transform", int_fn, false);
        let maybe_transform = insert_alias(
            &mut pool,
            "MaybeTransform",
            union(vec![alias_ty(transform.clone()), Ty::Null]),
            false,
        );
        let pair_transform = insert_alias(
            &mut pool,
            "PairTransform",
            Ty::Tuple(vec![alias_ty(transform.clone()), alias_ty(transform.clone())].into()),
            false,
        );
        let factory = insert_alias(
            &mut pool,
            "Factory",
            callable(vec![], boxed(alias_ty(transform.clone()))),
            false,
        );
        let higher_order = insert_alias(
            &mut pool,
            "HigherOrder",
            callable(
                vec![baml_sdkgen_types::CallableParam {
                    name: Some(BaseName::new("f")),
                    ty: alias_ty(transform.clone()),
                    mode: CodegenFunctionParamMode::Required,
                }],
                boxed(alias_ty(transform.clone())),
            ),
            false,
        );
        let user_id = insert_alias(&mut pool, "UserId", Ty::String, false);
        let step_name = name("user", &[], "Step");
        insert_alias(
            &mut pool,
            "Step",
            callable(
                vec![baml_sdkgen_types::CallableParam {
                    name: Some(BaseName::new("x")),
                    ty: Ty::Int,
                    mode: CodegenFunctionParamMode::Required,
                }],
                boxed(union(vec![alias_ty(step_name.clone()), Ty::Null])),
            ),
            true,
        );

        let ctx = TranslateCtx {
            current_leaf: leaf(&[]),
            pool: &pool,
        };

        // Direct callback alias: input expands to host callback, output keeps alias.
        assert_eq!(
            translate_native_ty(&alias_ty(transform.clone()), &ctx, false).expr,
            "(x: number) => number | Promise<number>"
        );
        assert_eq!(
            translate_native_ty(&alias_ty(transform.clone()), &ctx, true).expr,
            "Transform"
        );

        // Union & tuple wrappers containing callback alias expand on input, stay named on output.
        assert_eq!(
            translate_native_ty(&alias_ty(maybe_transform.clone()), &ctx, false).expr,
            "((x: number) => number | Promise<number>) | null"
        );
        assert_eq!(
            translate_native_ty(&alias_ty(maybe_transform), &ctx, true).expr,
            "MaybeTransform"
        );
        assert_eq!(
            translate_native_ty(&alias_ty(pair_transform.clone()), &ctx, false).expr,
            "_TupleRef<[(x: number) => number | Promise<number>, (x: number) => number | Promise<number>]>"
        );
        assert_eq!(
            translate_native_ty(&alias_ty(pair_transform), &ctx, true).expr,
            "PairTransform"
        );

        // Factory returning aliased callback parenthesizes the expanded return callback.
        assert_eq!(
            translate_native_ty(&alias_ty(factory), &ctx, false).expr,
            "() => ((x: number) => number | Promise<number>) | Promise<((x: number) => number | Promise<number>)>"
        );

        // Higher-order alias flips direction on its parameter: host callback receives
        // BAML closure `Transform` (with `.callSync`) and returns plain host callback.
        assert_eq!(
            translate_native_ty(&alias_ty(higher_order), &ctx, false).expr,
            "(f: Transform) => ((x: number) => number | Promise<number>) | Promise<((x: number) => number | Promise<number>)>"
        );

        // Non-function aliases keep their alias name in both directions.
        assert_eq!(
            translate_native_ty(&alias_ty(user_id.clone()), &ctx, false).expr,
            "UserId"
        );
        assert_eq!(
            translate_native_ty(&alias_ty(user_id), &ctx, true).expr,
            "UserId"
        );

        // Recursive callback aliases terminate cleanly without infinite recursion.
        assert_eq!(
            translate_native_ty(&alias_ty(step_name.clone()), &ctx, false).expr,
            "(x: number) => Step | null | Promise<Step | null>"
        );
        assert_eq!(
            translate_native_ty(&alias_ty(step_name), &ctx, true).expr,
            "Step"
        );

        // Non-native mode: `translate_ty` keeps `Transform` (input form), while
        // `translate_return_ty` expands to the `callSync`-bearing closure type.
        assert_eq!(
            translate_ty(&alias_ty(transform.clone()), &ctx).expr,
            "Transform"
        );
        let returned = translate_return_ty(&alias_ty(transform), &ctx).expr;
        assert!(
            returned.contains("): Promise<number>; callSync(x: number"),
            "{returned}"
        );
    }
}

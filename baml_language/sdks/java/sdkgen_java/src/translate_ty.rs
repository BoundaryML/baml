use std::collections::BTreeMap;

use baml_sdkgen_types::{
    CallableParam, ClassCrossing, CodegenFunctionParamMode, Name, Ty, is_synthetic_effect_param,
};

use crate::{
    routing::{PackagePath, java_identifier, route},
    tuples::{TupleTable, tuple_base_name},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TyPosition {
    TopLevel,
    Boxed,
}

pub(crate) type AliasTable = BTreeMap<Name, (Ty, bool)>;

pub(crate) type CrossingTable = BTreeMap<Name, ClassCrossing>;

pub(crate) fn is_host_value(name: &Name, crossings: &CrossingTable) -> bool {
    match crossings.get(name) {
        Some(ClassCrossing::HostValue) => true,
        Some(
            ClassCrossing::Fields
            | ClassCrossing::Opaque
            | ClassCrossing::Stream
            | ClassCrossing::FunctionSpec
            | ClassCrossing::Media(_)
            | ClassCrossing::Prompt,
        )
        | None => false,
    }
}

#[derive(Debug, Clone)]
pub(crate) struct CallbackInterface {
    pub(crate) name: String,
    pub(crate) required: Vec<(String, String)>,
    pub(crate) optionals: Vec<(String, String)>,
    pub(crate) ret: CallbackReturn,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CallbackReturn {
    Unit,
    Value(String),
}

#[derive(Debug, Default)]
pub(crate) struct UnionSink {
    #[allow(dead_code)]
    pub(crate) unions: BTreeMap<(PackagePath, String), Vec<Ty>>,
    pub(crate) callbacks: BTreeMap<PackagePath, Vec<(String, CallbackInterface)>>,
    pub(crate) reserved: BTreeMap<PackagePath, std::collections::BTreeSet<String>>,
}

pub(crate) struct TranslateCtx<'a> {
    pub(crate) aliases: &'a AliasTable,
    pub(crate) crossings: &'a CrossingTable,
    pub(crate) tuples: &'a TupleTable,
    pub(crate) pkg: PackagePath,
}

pub(crate) fn translate_ty(
    ty: &Ty,
    pos: TyPosition,
    ctx: &TranslateCtx<'_>,
    sink: &mut UnionSink,
) -> String {
    match ty {
        Ty::Int => primitive(pos, "long", "java.lang.Long"),
        Ty::Bigint => "java.math.BigInteger".to_string(),
        Ty::Float => primitive(pos, "double", "java.lang.Double"),
        Ty::String => "java.lang.String".to_string(),
        Ty::Bool => primitive(pos, "boolean", "java.lang.Boolean"),
        Ty::Null => "java.lang.Void".to_string(),
        Ty::Literal(lit, ..) => match lit {
            baml_base::Literal::Int(_) => primitive(pos, "long", "java.lang.Long"),
            baml_base::Literal::Bigint(_) => "java.math.BigInteger".to_string(),
            baml_base::Literal::Float(_) => primitive(pos, "double", "java.lang.Double"),
            baml_base::Literal::String(_) => "java.lang.String".to_string(),
            baml_base::Literal::Bool(_) => primitive(pos, "boolean", "java.lang.Boolean"),
        },
        Ty::Uint8Array => "byte[]".to_string(),
        Ty::Media(kind) => media_type(*kind).to_string(),
        Ty::Class(name, args) => {
            let mut out = class_type(name, ctx);
            if !args.is_empty() {
                let rendered: Vec<String> = args
                    .iter()
                    .map(|a| {
                        annotate_element(
                            a,
                            translate_ty(a, TyPosition::Boxed, ctx, sink),
                            ctx.aliases,
                        )
                    })
                    .collect();
                out.push('<');
                out.push_str(&rendered.join(", "));
                out.push('>');
            }
            out
        }
        Ty::Enum(name) | Ty::EnumVariant(name, _) => qualified_type(name),
        Ty::TypeAlias(name) => {
            match ctx.aliases.get(name) {
                Some((_, true)) | None => qualified_type(name),
                Some((resolved, false)) => translate_ty(resolved, pos, ctx, sink),
            }
        }
        Ty::TypeVar(name) => java_identifier(name.as_str()),
        Ty::List(inner) => format!(
            "java.util.List<{}>",
            annotate_element(
                inner,
                translate_ty(inner, TyPosition::Boxed, ctx, sink),
                ctx.aliases
            )
        ),
        Ty::Map { value, .. } => format!(
            "java.util.Map<java.lang.String, {}>",
            annotate_element(
                value,
                translate_ty(value, TyPosition::Boxed, ctx, sink),
                ctx.aliases
            )
        ),
        Ty::Union(items) => translate_union(items, ctx, sink),
        Ty::Tuple(items) => tuple_type(items, ctx),
        Ty::Unknown => "java.lang.Object".to_string(),
        Ty::Function { params, ret, .. } => translate_callable(params, ret, ctx, sink),
        Ty::Type => "baml_bridge.BamlType".to_string(),
        Ty::Interface(..) | Ty::Resource | Ty::PromptAst | Ty::Never | Ty::Future(..) => {
            "java.lang.Object".to_string()
        }
    }
}

fn tuple_type(items: &[Ty], ctx: &TranslateCtx<'_>) -> String {
    ctx.tuples.decl(items, ctx.aliases).map_or_else(
        || "java.lang.Object".to_string(),
        |decl| format!("baml_sdk.{}", decl.ident),
    )
}

fn primitive(pos: TyPosition, unboxed: &str, boxed: &str) -> String {
    match pos {
        TyPosition::TopLevel => unboxed.to_string(),
        TyPosition::Boxed => boxed.to_string(),
    }
}

pub(crate) const NULLABLE_ANNOTATION: &str = "@org.jspecify.annotations.Nullable";

pub(crate) fn is_nullable(ty: &Ty, aliases: &AliasTable) -> bool {
    match ty {
        Ty::Union(items) => items.iter().any(|t| matches!(t, Ty::Null)),
        Ty::Null => true,
        Ty::TypeAlias(name) => match aliases.get(name) {
            Some((resolved, false)) => is_nullable(resolved, aliases),
            _ => false,
        },
        _ => false,
    }
}

pub(crate) fn annotate_nullable(rendered: &str) -> String {
    if let Some(base) = rendered.strip_suffix("[]") {
        return format!("{base} {NULLABLE_ANNOTATION} []");
    }
    let (raw, generic) = match rendered.find('<') {
        Some(idx) => (&rendered[..idx], &rendered[idx..]),
        None => (rendered, ""),
    };
    match raw.rfind('.') {
        Some(dot) => format!(
            "{}.{NULLABLE_ANNOTATION} {}{generic}",
            &raw[..dot],
            &raw[dot + 1..]
        ),
        None => format!("{NULLABLE_ANNOTATION} {raw}{generic}"),
    }
}

fn annotate_element(ty: &Ty, rendered: String, aliases: &AliasTable) -> String {
    if is_nullable(ty, aliases) {
        annotate_nullable(&rendered)
    } else {
        rendered
    }
}

fn media_type(kind: baml_base::MediaKind) -> &'static str {
    match kind {
        baml_base::MediaKind::Image => "baml_sdk.baml.media.Image",
        baml_base::MediaKind::Audio => "baml_sdk.baml.media.Audio",
        baml_base::MediaKind::Video => "baml_sdk.baml.media.Video",
        baml_base::MediaKind::Pdf => "baml_sdk.baml.media.Pdf",
        baml_base::MediaKind::Generic => "java.lang.Object",
    }
}

fn class_type(name: &Name, ctx: &TranslateCtx<'_>) -> String {
    match ctx.crossings.get(name).copied() {
        Some(ClassCrossing::Media(kind)) => media_type(kind.into()).to_string(),
        Some(ClassCrossing::Prompt) => "baml_bridge.BamlPrompt".to_string(),
        Some(ClassCrossing::Stream) => "baml_bridge.BamlStream".to_string(),
        Some(ClassCrossing::FunctionSpec) => "baml_bridge.BamlFunctionSpec".to_string(),
        Some(ClassCrossing::HostValue) => "baml_bridge.BamlHandle".to_string(),
        Some(ClassCrossing::Fields | ClassCrossing::Opaque) | None => qualified_type(name),
    }
}

fn qualified_type(name: &Name) -> String {
    let pkg = route(name);
    format!(
        "{}.{}",
        pkg.java_package(),
        java_identifier(name.name().as_str())
    )
}

fn translate_union(items: &[Ty], ctx: &TranslateCtx<'_>, sink: &mut UnionSink) -> String {
    let non_null: Vec<&Ty> = items.iter().filter(|t| !matches!(t, Ty::Null)).collect();

    match non_null.len() {
        0 => "java.lang.Void".to_string(),
        1 => translate_ty(non_null[0], TyPosition::Boxed, ctx, sink),
        _ => {
            if let Some(base) = common_literal_base(&non_null) {
                return base;
            }
            if non_null.iter().any(|arm| {
                let mut tvs = Vec::new();
                collect_type_vars(arm, &mut tvs);
                !tvs.is_empty()
            }) {
                return "java.lang.Object".to_string();
            }
            let n = non_null.len();
            if n > 10 {
                return "java.lang.Object".to_string();
            }
            let rendered: Vec<String> = non_null
                .iter()
                .map(|t| translate_ty(t, TyPosition::Boxed, ctx, sink))
                .collect();
            format!("baml_bridge.Union{n}<{}>", rendered.join(", "))
        }
    }
}

fn common_literal_base(arms: &[&Ty]) -> Option<String> {
    let mut base: Option<&'static str> = None;
    for arm in arms {
        let Ty::Literal(lit, ..) = arm else {
            return None;
        };
        let this = match lit {
            baml_base::Literal::Int(_) => "java.lang.Long",
            baml_base::Literal::Bigint(_) => "java.math.BigInteger",
            baml_base::Literal::Float(_) => "java.lang.Double",
            baml_base::Literal::String(_) => "java.lang.String",
            baml_base::Literal::Bool(_) => "java.lang.Boolean",
        };
        match base {
            None => base = Some(this),
            Some(prev) if prev == this => {}
            Some(_) => return None,
        }
    }
    base.map(str::to_string)
}

pub(crate) fn collect_type_vars(ty: &Ty, out: &mut Vec<String>) {
    match ty {
        Ty::TypeVar(name) => {
            let id = java_identifier(name.as_str());
            if !out.contains(&id) {
                out.push(id);
            }
        }
        Ty::Function { params, ret, .. } => {
            for param in params {
                collect_type_vars(&param.ty, out);
            }
            collect_type_vars(ret, out);
        }
        _ => {
            baml_sdkgen_types::any_type_child(ty, |child| {
                collect_type_vars(child, out);
                false
            });
        }
    }
}

const BAMLTYPE_UNKNOWN: &str = "baml_bridge.BamlType.UNKNOWN";

pub(crate) fn descriptor_expr(ty: &Ty, ctx: &TranslateCtx<'_>, sink: &mut UnionSink) -> String {
    match ty {
        Ty::Null => "baml_bridge.BamlType.NULL".to_string(),
        Ty::Int => "baml_bridge.BamlType.INT".to_string(),
        Ty::Bigint => "baml_bridge.BamlType.BIGINT".to_string(),
        Ty::Float => "baml_bridge.BamlType.FLOAT".to_string(),
        Ty::String => "baml_bridge.BamlType.STRING".to_string(),
        Ty::Bool => "baml_bridge.BamlType.BOOL".to_string(),
        Ty::Uint8Array => "baml_bridge.BamlType.BYTES".to_string(),
        Ty::Unknown => BAMLTYPE_UNKNOWN.to_string(),
        Ty::Never => "baml_bridge.BamlType.NEVER".to_string(),
        Ty::Media(kind) => format!(
            "baml_bridge.BamlType.media({})",
            match kind {
                baml_base::MediaKind::Image => 1,
                baml_base::MediaKind::Audio => 2,
                baml_base::MediaKind::Video => 3,
                baml_base::MediaKind::Pdf => 4,
                baml_base::MediaKind::Generic => 5,
            }
        ),
        Ty::List(inner) => {
            format!(
                "baml_bridge.BamlType.list({})",
                descriptor_expr(inner, ctx, sink)
            )
        }
        Ty::Map { key, value, .. } => format!(
            "baml_bridge.BamlType.map({}, {})",
            descriptor_expr(key, ctx, sink),
            descriptor_expr(value, ctx, sink)
        ),
        Ty::Class(name, _) if is_host_value(name, ctx.crossings) => {
            "baml_bridge.BamlType.OPAQUE".to_string()
        }
        Ty::Class(name, args) => {
            let fqn = class_by_fqn_expr(&crate::baml_fqn(name));
            if args.is_empty() {
                fqn
            } else {
                let args: Vec<String> =
                    args.iter().map(|a| descriptor_expr(a, ctx, sink)).collect();
                format!(
                    "baml_bridge.BamlType.classByFqn({:?}, {})",
                    crate::baml_fqn(name),
                    args.join(", ")
                )
            }
        }
        Ty::Enum(name) => format!(
            "baml_bridge.BamlType.enumByFqn({:?})",
            crate::baml_fqn(name)
        ),
        Ty::EnumVariant(name, variant) => format!(
            "baml_bridge.BamlType.enumVariant({:?}, {:?})",
            crate::baml_fqn(name),
            variant.as_str()
        ),
        Ty::Interface(name, args, _bindings) => {
            let mut parts = vec![format!("{:?}", crate::baml_fqn(name))];
            parts.extend(args.iter().map(|a| descriptor_expr(a, ctx, sink)));
            format!("baml_bridge.BamlType.interfaceByFqn({})", parts.join(", "))
        }
        Ty::TypeAlias(name) => match ctx.aliases.get(name) {
            Some((resolved, false)) => descriptor_expr(resolved, ctx, sink),
            _ => format!(
                "baml_bridge.BamlType.typeAlias({:?})",
                crate::baml_fqn(name)
            ),
        },
        Ty::TypeVar(name) => {
            format!("baml_bridge.BamlType.typeVar({:?})", name.as_str())
        }
        Ty::Literal(lit, ..) => literal_expr(lit),
        Ty::Union(items) => descriptor_union_expr(items, ctx, sink),
        Ty::Tuple(items) => {
            let items: Vec<String> = items
                .iter()
                .map(|i| descriptor_expr(i, ctx, sink))
                .collect();
            format!("baml_bridge.BamlType.tuple({})", items.join(", "))
        }
        Ty::Function {
            params,
            ret,
            throws,
        } => {
            let host = translate_callable(params, ret, ctx, sink);
            function_expr(&host, params, ret, throws, ctx, sink)
        }
        Ty::Type => "baml_bridge.BamlType.TYPE".to_string(),
        Ty::PromptAst => "baml_bridge.BamlType.PROMPT_AST".to_string(),
        Ty::Future(..) | Ty::Resource => "baml_bridge.BamlType.OPAQUE".to_string(),
    }
}

pub(crate) fn function_expr(
    host: &str,
    params: &[CallableParam],
    ret: &Ty,
    throws: &Ty,
    ctx: &TranslateCtx<'_>,
    sink: &mut UnionSink,
) -> String {
    let host = host.split_once('<').map_or(host, |(raw, _)| raw);
    let params: Vec<String> = params
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let optional = matches!(p.mode, CodegenFunctionParamMode::Optional);
            let name = if optional {
                format!(
                    "{:?}",
                    p.name
                        .as_ref()
                        .map_or_else(|| format!("opt{i}"), |n| n.as_str().to_string())
                )
            } else {
                "null".to_string()
            };
            format!(
                "new baml_bridge.BamlType.Param({name}, {}, {optional})",
                descriptor_expr(&p.ty, ctx, sink)
            )
        })
        .collect();
    let throws = match throws {
        Ty::TypeVar(param) if is_synthetic_effect_param(param.name()) => {
            BAMLTYPE_UNKNOWN.to_string()
        }
        other => descriptor_expr(other, ctx, sink),
    };
    format!(
        "baml_bridge.BamlType.function({host}.class, java.util.List.of({}), {}, {})",
        params.join(", "),
        descriptor_expr(ret, ctx, sink),
        throws
    )
}

pub(crate) fn descriptor_expr_opt(
    ty: &Ty,
    ctx: &TranslateCtx<'_>,
    sink: &mut UnionSink,
) -> Option<String> {
    let e = descriptor_expr(ty, ctx, sink);
    if e == BAMLTYPE_UNKNOWN { None } else { Some(e) }
}

fn descriptor_union_expr(items: &[Ty], ctx: &TranslateCtx<'_>, sink: &mut UnionSink) -> String {
    let non_null: Vec<&Ty> = items.iter().filter(|t| !matches!(t, Ty::Null)).collect();
    let nullable = non_null.len() != items.len();
    let inner = match non_null.len() {
        0 => return "baml_bridge.BamlType.NULL".to_string(),
        1 => descriptor_expr(non_null[0], ctx, sink),
        _ => {
            let arms: Vec<String> = non_null
                .iter()
                .map(|a| descriptor_expr(a, ctx, sink))
                .collect();
            format!("baml_bridge.BamlType.union({})", arms.join(", "))
        }
    };
    if nullable {
        format!("baml_bridge.BamlType.optional({inner})")
    } else {
        inner
    }
}

pub(crate) fn registry_arm_expr(
    ty: &Ty,
    aliases: &AliasTable,
    crossings: &CrossingTable,
) -> String {
    match ty {
        Ty::Int => "baml_bridge.BamlType.INT".to_string(),
        Ty::Bigint => "baml_bridge.BamlType.BIGINT".to_string(),
        Ty::Float => "baml_bridge.BamlType.FLOAT".to_string(),
        Ty::String => "baml_bridge.BamlType.STRING".to_string(),
        Ty::Bool => "baml_bridge.BamlType.BOOL".to_string(),
        Ty::List(inner) => {
            format!(
                "baml_bridge.BamlType.list({})",
                registry_arm_expr(inner, aliases, crossings)
            )
        }
        Ty::Map { key, value, .. } => format!(
            "baml_bridge.BamlType.map({}, {})",
            registry_arm_expr(key, aliases, crossings),
            registry_arm_expr(value, aliases, crossings)
        ),
        Ty::Class(name, _) if is_host_value(name, crossings) => BAMLTYPE_UNKNOWN.to_string(),
        Ty::Class(name, args) => {
            let fqn = crate::baml_fqn(name);
            if args.is_empty() {
                class_by_fqn_expr(&fqn)
            } else {
                let inner: Vec<String> = args
                    .iter()
                    .map(|a| registry_arm_expr(a, aliases, crossings))
                    .collect();
                format!(
                    "baml_bridge.BamlType.classByFqn({fqn:?}, {})",
                    inner.join(", ")
                )
            }
        }
        Ty::Enum(name) | Ty::EnumVariant(name, _) => class_by_fqn_expr(&crate::baml_fqn(name)),
        Ty::TypeAlias(name) => match aliases.get(name) {
            Some((resolved, false)) => registry_arm_expr(resolved, aliases, crossings),
            _ => class_by_fqn_expr(&crate::baml_fqn(name)),
        },
        Ty::TypeVar(name) => {
            format!("baml_bridge.BamlType.typeVar({:?})", name.as_str())
        }
        Ty::Literal(lit, ..) => literal_expr(lit),
        Ty::Tuple(items) => {
            let items: Vec<String> = items
                .iter()
                .map(|i| registry_arm_expr(i, aliases, crossings))
                .collect();
            format!("baml_bridge.BamlType.tuple({})", items.join(", "))
        }
        _ => BAMLTYPE_UNKNOWN.to_string(),
    }
}

fn class_by_fqn_expr(fqn: &str) -> String {
    format!("baml_bridge.BamlType.classByFqn({fqn:?})")
}

fn literal_expr(lit: &baml_base::Literal) -> String {
    match lit {
        baml_base::Literal::Int(v) => format!("baml_bridge.BamlType.literalInt({v}L)"),
        baml_base::Literal::Bool(v) => format!("baml_bridge.BamlType.literalBool({v})"),
        baml_base::Literal::String(s) => {
            format!("baml_bridge.BamlType.literalString({s:?})")
        }
        baml_base::Literal::Float(s) => {
            format!("baml_bridge.BamlType.literalFloat({s:?})")
        }
        baml_base::Literal::Bigint(v) => format!(
            "baml_bridge.BamlType.literalBigint(new java.math.BigInteger({:?}))",
            v.to_string()
        ),
    }
}

pub(crate) fn union_arm_tokens(arms: &[Ty], crossings: &CrossingTable) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(arms.len());
    for arm in arms {
        let base = union_arm_token(arm, crossings);
        if !out.contains(&base) {
            out.push(base);
            continue;
        }
        let mut n = 2;
        loop {
            let candidate = format!("{base}{n}");
            if !out.contains(&candidate) {
                out.push(candidate);
                break;
            }
            n += 1;
        }
    }
    out
}

pub(crate) fn union_arm_token(ty: &Ty, crossings: &CrossingTable) -> String {
    match ty {
        Ty::Int => "Int".to_string(),
        Ty::Bigint => "Bigint".to_string(),
        Ty::Float => "Float".to_string(),
        Ty::String => "String".to_string(),
        Ty::Bool => "Boolean".to_string(),
        Ty::Null => "Null".to_string(),
        Ty::Uint8Array => "Uint8Array".to_string(),
        Ty::Media(kind) => format!("{kind:?}"),
        Ty::Class(name, _) if is_host_value(name, crossings) => "Handle".to_string(),
        Ty::Class(name, _) | Ty::Enum(name) | Ty::EnumVariant(name, _) | Ty::TypeAlias(name) => {
            java_identifier(name.name().as_str())
        }
        Ty::TypeVar(name) => java_identifier(name.as_str()),
        Ty::List(inner) => format!("{}List", union_arm_token(inner, crossings)),
        Ty::Map { value, .. } => format!("{}Map", union_arm_token(value, crossings)),
        Ty::Literal(lit, ..) => match lit {
            baml_base::Literal::String(s) => format!("K{}", java_identifier(s)),
            baml_base::Literal::Int(v) => {
                format!("IntK{}", v.to_string().replace('-', "Neg"))
            }
            baml_base::Literal::Bigint(v) => {
                format!("BigintK{}", v.to_string().replace('-', "Neg"))
            }
            baml_base::Literal::Float(s) => format!("FloatK{}", java_identifier(s)),
            baml_base::Literal::Bool(v) => {
                if *v {
                    "BoolKTrue".to_string()
                } else {
                    "BoolKFalse".to_string()
                }
            }
        },
        Ty::Unknown => "Unknown".to_string(),
        Ty::Function { .. } => "Callable".to_string(),
        Ty::Never => "Never".to_string(),
        Ty::Interface(..) => "Interface".to_string(),
        Ty::Type => "Type".to_string(),
        Ty::Resource => "Resource".to_string(),
        Ty::PromptAst => "PromptAst".to_string(),
        Ty::Future(..) => "Future".to_string(),
        Ty::Union(..) => "Union".to_string(),
        Ty::Tuple(items) => tuple_base_name(items, crossings),
    }
}

fn translate_callable(
    params: &[baml_sdkgen_types::CallableParam],
    ret: &Ty,
    ctx: &TranslateCtx<'_>,
    sink: &mut UnionSink,
) -> String {
    translate_callable_profile(params, ret, ctx, sink, false)
}
pub(crate) fn translate_return_callable(
    params: &[baml_sdkgen_types::CallableParam],
    ret: &Ty,
    ctx: &TranslateCtx<'_>,
    sink: &mut UnionSink,
) -> String {
    translate_callable_profile(params, ret, ctx, sink, true)
}
fn translate_callable_profile(
    params: &[baml_sdkgen_types::CallableParam],
    ret: &Ty,
    ctx: &TranslateCtx<'_>,
    sink: &mut UnionSink,
    owning: bool,
) -> String {
    use baml_sdkgen_types::CodegenFunctionParamMode;
    let has_optional = params
        .iter()
        .any(|p| matches!(p.mode, CodegenFunctionParamMode::Optional));
    if !owning && !has_optional && params.len() <= 2 {
        let ret_is_unit = ret.is_unit();
        let p: Vec<String> = params
            .iter()
            .map(|p| translate_ty(&p.ty, TyPosition::Boxed, ctx, sink))
            .collect();
        let r = translate_ty(ret, TyPosition::Boxed, ctx, sink);
        return match (p.len(), ret_is_unit) {
            (0, true) => "java.lang.Runnable".to_string(),
            (0, false) => format!("java.util.function.Supplier<{r}>"),
            (1, true) => format!("java.util.function.Consumer<{}>", p[0]),
            (1, false) => format!("java.util.function.Function<{}, {r}>", p[0]),
            (2, true) => format!("java.util.function.BiConsumer<{}, {}>", p[0], p[1]),
            (2, false) => format!("java.util.function.BiFunction<{}, {}, {r}>", p[0], p[1]),
            _ => unreachable!("arity > 2 handled below"),
        };
    }

    let sig = callback_signature_key(params, ret, ctx.aliases, ctx.crossings);
    if let Some(name) = sink.callbacks.get(&ctx.pkg).and_then(|v| {
        v.iter()
            .find(|(k, _)| *k == sig)
            .map(|(_, i)| i.name.clone())
    }) {
        return format!("{}.{}", ctx.pkg.java_package(), name);
    }

    let mut required: Vec<(String, String)> = Vec::new();
    let mut optionals: Vec<(String, String)> = Vec::new();
    for (i, p) in params.iter().enumerate() {
        let ty = translate_ty(&p.ty, TyPosition::Boxed, ctx, sink);
        match p.mode {
            CodegenFunctionParamMode::Optional => {
                let wire = p
                    .name
                    .as_ref()
                    .map_or_else(|| format!("opt{i}"), |n| n.as_str().to_string());
                optionals.push((wire, ty));
            }
            CodegenFunctionParamMode::Required => {
                let ident = p
                    .name
                    .as_ref()
                    .map_or_else(|| format!("arg{i}"), |n| java_identifier(n.as_str()));
                required.push((ident, ty));
            }
        }
    }
    let ret_ty = if ret.is_unit() {
        CallbackReturn::Unit
    } else {
        CallbackReturn::Value(translate_ty(ret, TyPosition::Boxed, ctx, sink))
    };
    let base = callback_base_name(params, has_optional, ctx.crossings);

    let entries = sink.callbacks.entry(ctx.pkg.clone()).or_default();
    if let Some((_, iface)) = entries.iter().find(|(k, _)| *k == sig) {
        return format!("{}.{}", ctx.pkg.java_package(), iface.name);
    }
    let mut name = dedup_callback_name(&base, entries);
    let reserved = sink.reserved.entry(ctx.pkg.clone()).or_default();
    while reserved.contains(&name) {
        name.push('$');
    }
    reserved.insert(name.clone());
    entries.push((
        sig,
        CallbackInterface {
            name: name.clone(),
            required,
            optionals,
            ret: ret_ty,
        },
    ));
    format!("{}.{}", ctx.pkg.java_package(), name)
}

fn callback_signature_key(
    params: &[baml_sdkgen_types::CallableParam],
    ret: &Ty,
    aliases: &AliasTable,
    crossings: &CrossingTable,
) -> String {
    use baml_sdkgen_types::CodegenFunctionParamMode;
    let mut s = String::from("cb(");
    for p in params {
        let opt = matches!(p.mode, CodegenFunctionParamMode::Optional);
        let name = p.name.as_ref().map_or("", |n| n.as_str());
        s.push_str(name);
        s.push_str(if opt { "?:" } else { ":" });
        s.push_str(&crate::signature_token(&p.ty, aliases, crossings));
        s.push(',');
    }
    s.push_str(")->");
    s.push_str(&crate::signature_token(ret, aliases, crossings));
    s
}

fn callback_base_name(
    params: &[baml_sdkgen_types::CallableParam],
    has_optional: bool,
    crossings: &CrossingTable,
) -> String {
    use baml_sdkgen_types::CodegenFunctionParamMode;
    let mut s = String::new();
    for p in params
        .iter()
        .filter(|p| matches!(p.mode, CodegenFunctionParamMode::Required))
    {
        s.push_str(&union_arm_token(&p.ty, crossings));
    }
    if has_optional {
        s.push_str("Opt");
    }
    s.push_str("Callback");
    s
}

fn dedup_callback_name(base: &str, entries: &[(String, CallbackInterface)]) -> String {
    if entries.iter().all(|(_, i)| i.name != base) {
        return base.to_string();
    }
    let mut n = 2;
    loop {
        let candidate = format!("{base}{n}");
        if entries.iter().all(|(_, i)| i.name != candidate) {
            return candidate;
        }
        n += 1;
    }
}

#[cfg(test)]
mod tests {
    use baml_base::Name as BaseName;
    use baml_sdkgen_types::{CallableParam, CodegenFunctionParamMode};

    use super::*;

    fn name(pkg: &str, ns: &[&str], n: &str) -> Name {
        Name::new(
            BaseName::new(pkg),
            ns.iter().map(|s| BaseName::new(*s)).collect(),
            BaseName::new(n),
        )
    }

    fn crossings() -> &'static CrossingTable {
        static CROSSINGS: std::sync::OnceLock<CrossingTable> = std::sync::OnceLock::new();
        CROSSINGS.get_or_init(|| {
            CrossingTable::from([
                (name("ai", &["stream"], "Stream"), ClassCrossing::Stream),
                (name("ai", &[], "FunctionSpec"), ClassCrossing::FunctionSpec),
                (name("ai", &[], "Prompt"), ClassCrossing::Prompt),
                (
                    name("baml", &["media"], "Image"),
                    ClassCrossing::Media(baml_base::ConcreteMediaKind::Image),
                ),
            ])
        })
    }

    fn ctx_in(aliases: &AliasTable) -> TranslateCtx<'_> {
        static TUPLES: std::sync::OnceLock<TupleTable> = std::sync::OnceLock::new();
        TranslateCtx {
            aliases,
            crossings: crossings(),
            tuples: TUPLES.get_or_init(TupleTable::default),
            pkg: PackagePath {
                segments: vec!["callables".to_string()],
            },
        }
    }

    fn desc(ty: &Ty, aliases: &AliasTable) -> String {
        descriptor_expr(ty, &ctx_in(aliases), &mut UnionSink::default())
    }

    fn tr(ty: &Ty, pos: TyPosition) -> String {
        let aliases = AliasTable::new();
        let ctx = ctx_in(&aliases);
        let mut sink = UnionSink::default();
        translate_ty(ty, pos, &ctx, &mut sink)
    }

    fn int() -> Ty {
        Ty::Int
    }
    fn bigint() -> Ty {
        Ty::Bigint
    }
    fn float() -> Ty {
        Ty::Float
    }
    fn string() -> Ty {
        Ty::String
    }
    fn bool_() -> Ty {
        Ty::Bool
    }
    fn null() -> Ty {
        Ty::Null
    }
    fn uint8array() -> Ty {
        Ty::Uint8Array
    }
    fn unknown() -> Ty {
        Ty::Unknown
    }
    fn media(kind: baml_base::MediaKind) -> Ty {
        Ty::Media(kind)
    }
    fn literal(lit: baml_base::Literal) -> Ty {
        Ty::Literal(lit, baml_sdkgen_types::Freshness::Regular)
    }
    fn list(inner: Ty) -> Ty {
        Ty::List(Box::new(inner))
    }
    fn map(key: Ty, value: Ty) -> Ty {
        Ty::Map {
            key: Box::new(key),
            value: Box::new(value),
        }
    }
    fn union(items: Vec<Ty>) -> Ty {
        Ty::Union(items.into())
    }
    fn class_ty(n: Name, args: Vec<Ty>) -> Ty {
        Ty::Class(n, args.into())
    }
    fn enum_ty(n: Name) -> Ty {
        Ty::Enum(n)
    }
    fn alias_ty(n: Name) -> Ty {
        Ty::TypeAlias(n)
    }
    fn typevar(n: BaseName) -> Ty {
        Ty::TypeVar(baml_sdkgen_types::ParamTy::new(0, n))
    }
    fn callable(params: Vec<CallableParam>, ret: Ty) -> Ty {
        Ty::Function {
            params: params.into(),
            ret: Box::new(ret),
            throws: Box::new(Ty::Never),
        }
    }

    #[test]
    fn primitives_positional_boxing() {
        assert_eq!(tr(&int(), TyPosition::TopLevel), "long");
        assert_eq!(tr(&int(), TyPosition::Boxed), "java.lang.Long");
        assert_eq!(tr(&float(), TyPosition::TopLevel), "double");
        assert_eq!(tr(&bool_(), TyPosition::Boxed), "java.lang.Boolean");
        assert_eq!(tr(&string(), TyPosition::TopLevel), "java.lang.String");
        assert_eq!(tr(&bigint(), TyPosition::TopLevel), "java.math.BigInteger");
        assert_eq!(tr(&uint8array(), TyPosition::TopLevel), "byte[]");
        assert_eq!(tr(&null(), TyPosition::TopLevel), "java.lang.Void");
    }

    #[test]
    fn containers_box_their_elements() {
        assert_eq!(
            tr(&list(int()), TyPosition::TopLevel),
            "java.util.List<java.lang.Long>"
        );
        assert_eq!(
            tr(&map(string(), bool_()), TyPosition::TopLevel),
            "java.util.Map<java.lang.String, java.lang.Boolean>"
        );
    }

    #[test]
    fn class_and_enum_are_fqn() {
        let c = class_ty(name("user", &["lorem"], "Resume"), vec![]);
        assert_eq!(tr(&c, TyPosition::TopLevel), "baml_sdk.lorem.Resume");
        let e = enum_ty(name("user", &["ipsum"], "Sentiment"));
        assert_eq!(tr(&e, TyPosition::TopLevel), "baml_sdk.ipsum.Sentiment");

        let stream = class_ty(name("ai", &["stream"], "Stream"), vec![string()]);
        assert_eq!(
            tr(&stream, TyPosition::TopLevel),
            "baml_bridge.BamlStream<java.lang.String>"
        );
        let done = class_ty(name("ai", &["stream"], "Done"), vec![]);
        assert_eq!(tr(&done, TyPosition::TopLevel), "baml_sdk.ai.stream.Done");
        let prompt = class_ty(name("ai", &[], "Prompt"), vec![]);
        assert_eq!(tr(&prompt, TyPosition::TopLevel), "baml_bridge.BamlPrompt");
        let image = class_ty(name("baml", &["media"], "Image"), vec![]);
        assert_eq!(
            tr(&image, TyPosition::TopLevel),
            "baml_sdk.baml.media.Image"
        );
    }

    #[test]
    fn a_class_is_spelled_by_its_crossing_not_its_name() {
        let user_stream = class_ty(name("user", &["stream"], "Stream"), vec![]);
        assert_eq!(
            tr(&user_stream, TyPosition::TopLevel),
            "baml_sdk.stream.Stream"
        );
    }

    #[test]
    fn generic_class_args_box() {
        let c = class_ty(name("user", &["generics"], "Wrapper"), vec![int()]);
        assert_eq!(
            tr(&c, TyPosition::TopLevel),
            "baml_sdk.generics.Wrapper<java.lang.Long>"
        );
    }

    #[test]
    fn typevar_renders_bare() {
        assert_eq!(tr(&typevar(BaseName::new("T")), TyPosition::TopLevel), "T");
    }

    #[test]
    fn media_types() {
        assert_eq!(
            tr(&media(baml_base::MediaKind::Image), TyPosition::TopLevel),
            "baml_sdk.baml.media.Image"
        );
        assert_eq!(
            tr(&media(baml_base::MediaKind::Generic), TyPosition::TopLevel),
            "java.lang.Object"
        );
    }

    #[test]
    fn optional_collapses_to_boxed_inner() {
        let opt_int = union(vec![int(), null()]);
        assert_eq!(tr(&opt_int, TyPosition::TopLevel), "java.lang.Long");
        let opt_class = union(vec![
            class_ty(name("user", &["lorem"], "Resume"), vec![]),
            null(),
        ]);
        assert_eq!(
            tr(&opt_class, TyPosition::TopLevel),
            "baml_sdk.lorem.Resume"
        );
    }

    #[test]
    fn multi_arm_union_renders_generic_arity_family() {
        let aliases = AliasTable::new();
        let ctx = ctx_in(&aliases);
        let mut sink = UnionSink::default();
        let u = union(vec![int(), string()]);
        let expr = translate_ty(&u, TyPosition::TopLevel, &ctx, &mut sink);
        assert_eq!(expr, "baml_bridge.Union2<java.lang.Long, java.lang.String>");
        assert!(sink.unions.is_empty());
    }

    #[test]
    fn nullable_multi_arm_union_strips_null_arm() {
        let u = union(vec![int(), string(), null()]);
        assert_eq!(
            tr(&u, TyPosition::TopLevel),
            "baml_bridge.Union2<java.lang.Long, java.lang.String>"
        );
    }

    #[test]
    fn union_arms_render_in_declaration_order() {
        let t = class_ty(name("user", &["unions"], "T"), vec![]);
        let u = union(vec![t, string()]);
        assert_eq!(
            tr(&u, TyPosition::TopLevel),
            "baml_bridge.Union2<baml_sdk.unions.T, java.lang.String>"
        );
    }

    #[test]
    fn union_over_ten_arms_falls_back_to_object() {
        let arms: Vec<Ty> = (0..11)
            .map(|i| class_ty(name("user", &["unions"], &format!("C{i}")), vec![]))
            .collect();
        let u = union(arms);
        assert_eq!(tr(&u, TyPosition::TopLevel), "java.lang.Object");
    }

    #[test]
    fn union_with_typevar_arm_degenerates_to_object() {
        let u = union(vec![typevar(BaseName::new("T")), string(), null()]);
        assert_eq!(tr(&u, TyPosition::TopLevel), "java.lang.Object");
        let u2 = union(vec![
            typevar(BaseName::new("T")),
            typevar(BaseName::new("U")),
            int(),
        ]);
        assert_eq!(tr(&u2, TyPosition::TopLevel), "java.lang.Object");
        assert_eq!(
            tr(&union(vec![int(), string()]), TyPosition::TopLevel),
            "baml_bridge.Union2<java.lang.Long, java.lang.String>"
        );
        let nested = union(vec![
            class_ty(
                name("user", &["g"], "GenericBox"),
                vec![typevar(BaseName::new("T"))],
            ),
            string(),
        ]);
        assert_eq!(tr(&nested, TyPosition::TopLevel), "java.lang.Object");
    }

    #[test]
    fn literal_union_same_base_erases() {
        let u = union(vec![
            literal(baml_base::Literal::String("draft".into())),
            literal(baml_base::Literal::String("sent".into())),
        ]);
        assert_eq!(tr(&u, TyPosition::TopLevel), "java.lang.String");
    }

    #[test]
    fn literal_union_mixed_base_renders_generic_arity_family() {
        let u = union(vec![
            literal(baml_base::Literal::Int(1)),
            literal(baml_base::Literal::String("draft".into())),
        ]);
        assert_eq!(
            tr(&u, TyPosition::TopLevel),
            "baml_bridge.Union2<java.lang.Long, java.lang.String>"
        );
    }

    #[test]
    fn alias_erases_nonrecursive_and_names_recursive() {
        let alias_name = name("user", &["aliases"], "StringList");
        let mut aliases = AliasTable::new();
        aliases.insert(alias_name.clone(), (list(string()), false));
        let rec_name = name("user", &["aliases"], "RecList");
        aliases.insert(
            rec_name.clone(),
            (union(vec![int(), list(alias_ty(rec_name.clone()))]), true),
        );
        let ctx = ctx_in(&aliases);
        let mut sink = UnionSink::default();
        assert_eq!(
            translate_ty(&alias_ty(alias_name), TyPosition::TopLevel, &ctx, &mut sink),
            "java.util.List<java.lang.String>"
        );
        assert_eq!(
            translate_ty(&alias_ty(rec_name), TyPosition::TopLevel, &ctx, &mut sink),
            "baml_sdk.aliases.RecList"
        );
    }

    #[test]
    fn callable_maps_to_java_util_function() {
        let f = callable(
            vec![CallableParam {
                name: Some(BaseName::new("x")),
                ty: int(),
                mode: CodegenFunctionParamMode::Required,
            }],
            string(),
        );
        assert_eq!(
            tr(&f, TyPosition::TopLevel),
            "java.util.function.Function<java.lang.Long, java.lang.String>"
        );
    }

    #[test]
    fn callable_returning_unit_is_a_consumer() {
        let c = callable(
            vec![CallableParam {
                name: Some(BaseName::new("x")),
                ty: int(),
                mode: CodegenFunctionParamMode::Required,
            }],
            null(),
        );
        assert_eq!(
            tr(&c, TyPosition::TopLevel),
            "java.util.function.Consumer<java.lang.Long>"
        );
        assert_eq!(
            tr(&callable(vec![], null()), TyPosition::TopLevel),
            "java.lang.Runnable"
        );
    }

    #[test]
    fn minted_unit_callback_is_a_void_method() {
        let aliases = AliasTable::new();
        let ctx = ctx_in(&aliases);
        let mut sink = UnionSink::default();
        let param = |name: &str| CallableParam {
            name: Some(BaseName::new(name)),
            ty: int(),
            mode: CodegenFunctionParamMode::Required,
        };
        let f = callable(vec![param("a"), param("b"), param("c")], null());
        translate_ty(&f, TyPosition::TopLevel, &ctx, &mut sink);
        let pkg = PackagePath {
            segments: vec!["callables".to_string()],
        };
        let iface = &sink.callbacks.get(&pkg).expect("interface registered")[0].1;
        assert_eq!(iface.ret, CallbackReturn::Unit);
        let source = crate::emit::render_callback_interface(iface);
        assert!(source.contains("    void apply("), "{source}");
        assert!(source.contains("return null;"), "{source}");
        assert!(
            source.contains("java.util.concurrent.CompletableFuture<java.lang.Void> callAsync("),
            "{source}"
        );
    }

    #[test]
    fn callable_with_optionals_mints_functional_interface() {
        let aliases = AliasTable::new();
        let ctx = ctx_in(&aliases);
        let mut sink = UnionSink::default();
        let f = callable(
            vec![
                CallableParam {
                    name: Some(BaseName::new("x")),
                    ty: int(),
                    mode: CodegenFunctionParamMode::Required,
                },
                CallableParam {
                    name: Some(BaseName::new("y")),
                    ty: int(),
                    mode: CodegenFunctionParamMode::Optional,
                },
                CallableParam {
                    name: Some(BaseName::new("z")),
                    ty: int(),
                    mode: CodegenFunctionParamMode::Optional,
                },
            ],
            int(),
        );
        let expr = translate_ty(&f, TyPosition::TopLevel, &ctx, &mut sink);
        assert_eq!(expr, "baml_sdk.callables.IntOptCallback");

        let pkg = PackagePath {
            segments: vec!["callables".to_string()],
        };
        let entries = sink.callbacks.get(&pkg).expect("interface registered");
        assert_eq!(entries.len(), 1);
        let iface = &entries[0].1;
        assert_eq!(iface.name, "IntOptCallback");
        assert_eq!(
            iface.required,
            vec![("x".to_string(), "java.lang.Long".to_string())]
        );
        assert_eq!(
            iface.optionals,
            vec![
                ("y".to_string(), "java.lang.Long".to_string()),
                ("z".to_string(), "java.lang.Long".to_string()),
            ]
        );
        assert_eq!(
            iface.ret,
            CallbackReturn::Value("java.lang.Long".to_string())
        );

        let again = translate_ty(&f, TyPosition::TopLevel, &ctx, &mut sink);
        assert_eq!(again, "baml_sdk.callables.IntOptCallback");
        assert_eq!(sink.callbacks[&pkg].len(), 1);
    }

    #[test]
    fn misc_types() {
        assert_eq!(tr(&unknown(), TyPosition::TopLevel), "java.lang.Object");
        assert_eq!(
            tr(
                &literal(baml_base::Literal::String("draft".into())),
                TyPosition::TopLevel
            ),
            "java.lang.String"
        );
    }

    #[test]
    fn descriptor_union_return_is_ordered() {
        let aliases = AliasTable::new();
        let u = union(vec![int(), string()]);
        assert_eq!(
            desc(&u, &aliases),
            "baml_bridge.BamlType.union(baml_bridge.BamlType.INT, baml_bridge.BamlType.STRING)"
        );
    }

    #[test]
    fn bigint_descriptors_are_typed() {
        let aliases = AliasTable::new();
        assert_eq!(desc(&bigint(), &aliases), "baml_bridge.BamlType.BIGINT");
        assert_eq!(
            registry_arm_expr(&bigint(), &aliases, crossings()),
            "baml_bridge.BamlType.BIGINT"
        );
        let literals = union(vec![
            literal(baml_base::Literal::Bigint(1.into())),
            literal(baml_base::Literal::Bigint(2.into())),
        ]);
        assert_eq!(
            desc(&literals, &aliases),
            "baml_bridge.BamlType.union(baml_bridge.BamlType.literalBigint(new java.math.BigInteger(\"1\")), baml_bridge.BamlType.literalBigint(new java.math.BigInteger(\"2\")))"
        );
    }

    #[test]
    fn descriptor_nullable_is_optional() {
        let aliases = AliasTable::new();
        let opt_int = union(vec![int(), null()]);
        assert_eq!(
            desc(&opt_int, &aliases),
            "baml_bridge.BamlType.optional(baml_bridge.BamlType.INT)"
        );
    }

    #[test]
    fn descriptor_union_with_typevar_keeps_the_variable() {
        let aliases = AliasTable::new();
        let u = union(vec![typevar(BaseName::new("T")), string(), null()]);
        assert_eq!(
            desc(&u, &aliases),
            "baml_bridge.BamlType.optional(baml_bridge.BamlType.union(baml_bridge.BamlType.typeVar(\"T\"), baml_bridge.BamlType.STRING))"
        );
    }

    #[test]
    fn descriptor_literal_union_stays_exact() {
        let aliases = AliasTable::new();
        let u = union(vec![
            literal(baml_base::Literal::String("draft".into())),
            literal(baml_base::Literal::String("sent".into())),
        ]);
        assert_eq!(
            desc(&u, &aliases),
            "baml_bridge.BamlType.union(baml_bridge.BamlType.literalString(\"draft\"), baml_bridge.BamlType.literalString(\"sent\"))"
        );
    }

    #[test]
    fn signature_token_carries_class_generic_args() {
        let aliases = AliasTable::new();
        let w_int = class_ty(name("user", &["g"], "Wrapper"), vec![int()]);
        let w_str = class_ty(name("user", &["g"], "Wrapper"), vec![string()]);
        assert_eq!(
            crate::signature_token(&w_int, &aliases, crossings()),
            "user.g.Wrapper<int>"
        );
        assert_eq!(
            registry_arm_expr(&w_int, &aliases, crossings()),
            "baml_bridge.BamlType.classByFqn(\"user.g.Wrapper\", baml_bridge.BamlType.INT)"
        );
        assert_ne!(
            registry_arm_expr(&w_int, &aliases, crossings()),
            registry_arm_expr(&w_str, &aliases, crossings())
        );
        assert_eq!(
            desc(&w_int, &aliases),
            "baml_bridge.BamlType.classByFqn(\"user.g.Wrapper\", baml_bridge.BamlType.INT)"
        );
    }

    #[test]
    fn descriptor_literal_rides_raw_value_no_escaping() {
        let aliases = AliasTable::new();
        let u = union(vec![
            literal(baml_base::Literal::String("a;b".into())),
            literal(baml_base::Literal::Int(1)),
        ]);
        assert_eq!(
            desc(&u, &aliases),
            "baml_bridge.BamlType.union(baml_bridge.BamlType.literalString(\"a;b\"), \
             baml_bridge.BamlType.literalInt(1L))"
        );
        assert_eq!(
            crate::signature_token(
                &literal(baml_base::Literal::String("a;b".into())),
                &aliases,
                crossings()
            ),
            "lit:string:a;b"
        );
    }

    #[test]
    fn union_arm_tokens_disambiguates_colliding_simple_names() {
        let a_node = class_ty(name("user", &["a"], "Node"), vec![]);
        let b_node = class_ty(name("user", &["b"], "Node"), vec![]);
        assert_eq!(
            union_arm_tokens(&[a_node, b_node], crossings()),
            vec!["Node".to_string(), "Node2".to_string()]
        );
        assert_eq!(
            union_arm_tokens(&[int(), string()], crossings()),
            vec!["Int".to_string(), "String".to_string()]
        );
    }

    #[test]
    fn is_nullable_detects_null_admitting_types() {
        let aliases = AliasTable::new();
        assert!(is_nullable(&union(vec![int(), null()]), &aliases));
        assert!(is_nullable(&union(vec![int(), string(), null()]), &aliases));
        assert!(is_nullable(&null(), &aliases));
        assert!(!is_nullable(&int(), &aliases));
        assert!(!is_nullable(&string(), &aliases));
        assert!(!is_nullable(&list(int()), &aliases));
        assert!(!is_nullable(&union(vec![int(), string()]), &aliases));
    }

    #[test]
    fn is_nullable_follows_non_recursive_aliases() {
        let alias_name = name("user", &["aliases"], "MaybeInt");
        let mut aliases = AliasTable::new();
        aliases.insert(alias_name.clone(), (union(vec![int(), null()]), false));
        assert!(is_nullable(&alias_ty(alias_name), &aliases));
        let rec_name = name("user", &["aliases"], "RecList");
        aliases.insert(
            rec_name.clone(),
            (union(vec![int(), list(alias_ty(rec_name.clone()))]), true),
        );
        assert!(!is_nullable(&alias_ty(rec_name), &aliases));
    }

    #[test]
    fn annotate_nullable_places_type_use_annotation() {
        assert_eq!(
            annotate_nullable("java.lang.String"),
            "java.lang.@org.jspecify.annotations.Nullable String"
        );
        assert_eq!(
            annotate_nullable("java.util.List<java.lang.Long>"),
            "java.util.@org.jspecify.annotations.Nullable List<java.lang.Long>"
        );
        assert_eq!(
            annotate_nullable("java.util.List<java.lang.@org.jspecify.annotations.Nullable Long>"),
            "java.util.@org.jspecify.annotations.Nullable List<java.lang.@org.jspecify.annotations.Nullable Long>"
        );
        assert_eq!(
            annotate_nullable("byte[]"),
            "byte @org.jspecify.annotations.Nullable []"
        );
        assert_eq!(
            annotate_nullable("T"),
            "@org.jspecify.annotations.Nullable T"
        );
    }

    #[test]
    fn nullable_list_element_is_annotated() {
        assert_eq!(
            tr(&list(union(vec![int(), null()])), TyPosition::TopLevel),
            "java.util.List<java.lang.@org.jspecify.annotations.Nullable Long>"
        );
        assert_eq!(
            tr(&list(int()), TyPosition::TopLevel),
            "java.util.List<java.lang.Long>"
        );
    }

    #[test]
    fn nullable_map_value_is_annotated() {
        assert_eq!(
            tr(
                &map(string(), union(vec![string(), null()])),
                TyPosition::TopLevel
            ),
            "java.util.Map<java.lang.String, java.lang.@org.jspecify.annotations.Nullable String>"
        );
    }

    #[test]
    fn nullable_class_type_arg_is_annotated() {
        let c = class_ty(
            name("user", &["generics"], "Wrapper"),
            vec![union(vec![int(), null()])],
        );
        assert_eq!(
            tr(&c, TyPosition::TopLevel),
            "baml_sdk.generics.Wrapper<java.lang.@org.jspecify.annotations.Nullable Long>"
        );
    }
}

#[cfg(test)]
mod shared_traversal_tests {
    use super::*;

    #[test]
    fn collects_nested_interface_and_future_variables_in_first_appearance_order() {
        let var = || Ty::TypeVar(baml_sdkgen_types::ParamTy::new(0, "T".into()));
        let ty = Ty::Interface(
            Name::new("user".into(), vec![], "I".into()),
            Box::new([Ty::Future(Box::new(var()), Box::new(Ty::Never))]),
            Box::new([("Item".into(), var())]),
        );
        let mut names = Vec::new();
        collect_type_vars(&ty, &mut names);
        assert_eq!(names, ["T"]);
    }
}

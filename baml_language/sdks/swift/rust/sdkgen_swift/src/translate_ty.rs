use std::collections::{BTreeMap, BTreeSet};

use baml_base::MediaKind;
use baml_sdkgen_types::{ClassCrossing, Name, ParamTy, Ty};

pub(crate) struct TranslateCtx {
    pub supported_classes: BTreeSet<String>,
    pub supported_enums: BTreeSet<String>,
    pub supported_aliases: BTreeSet<String>,
    pub nullable_aliases: BTreeSet<String>,
    pub alias_bodies: BTreeMap<String, Ty>,
    pub crossings: BTreeMap<String, ClassCrossing>,
    pub class_names: BTreeMap<String, Name>,
}

impl TranslateCtx {
    pub(crate) fn crossing(&self, name: &Name) -> Option<ClassCrossing> {
        self.crossings.get(&name.to_string()).copied()
    }

    fn media_wrapper(&self, kind: MediaKind) -> Option<String> {
        let kind = kind.concrete()?;
        let (fqn, _) = self
            .crossings
            .iter()
            .find(|(_, crossing)| **crossing == ClassCrossing::Media(kind))?;
        if !self.supported_classes.contains(fqn) {
            return None;
        }
        self.class_names.get(fqn).map(swift_type_path)
    }

    fn named_ref(name: &Name, pool: &BTreeSet<String>) -> Option<String> {
        let fqn = name.to_string();
        if pool.contains(&fqn) {
            Some(swift_type_path(name))
        } else {
            None
        }
    }
}

pub(crate) fn namespace_for(name: &Name) -> Vec<String> {
    let mut ns: Vec<String> = Vec::new();
    match name.package().as_str() {
        "user" => {}
        "baml" => ns.push("baml".to_string()),
        other => {
            ns.push("vendor".to_string());
            ns.push(other.to_string());
        }
    }
    ns.extend(name.namespace().iter().map(|s| s.as_str().to_string()));
    ns
}

pub(crate) fn swift_type_path(name: &Name) -> String {
    let mut out = String::from("Baml");
    for seg in namespace_for(name) {
        out.push('.');
        out.push_str(&crate::escape_ident(&seg));
    }
    out.push('.');
    out.push_str(&crate::escape_ident(name.name().as_str()));
    out
}

pub(crate) fn translate_ty(ty: &Ty, ctx: &TranslateCtx) -> Option<String> {
    match ty {
        Ty::Int => Some("Swift.Int".to_string()),
        Ty::Bigint => Some("BamlBigInt".to_string()),
        Ty::Float => Some("Swift.Double".to_string()),
        Ty::String => Some("Swift.String".to_string()),
        Ty::Bool => Some("Swift.Bool".to_string()),
        Ty::Null => Some("BamlNull".to_string()),
        Ty::Uint8Array => Some("Foundation.Data".to_string()),
        Ty::PromptAst => Some("BamlPrompt".to_string()),
        Ty::Media(kind) => ctx.media_wrapper(*kind),
        Ty::Literal(lit, ..) => Some(
            match lit {
                baml_base::Literal::String(_) => "Swift.String",
                baml_base::Literal::Int(_) => "Swift.Int",
                baml_base::Literal::Bigint(_) => "BamlBigInt",
                baml_base::Literal::Bool(_) => "Swift.Bool",
                baml_base::Literal::Float(_) => return None,
            }
            .to_string(),
        ),
        Ty::List(inner) => Some(format!("[{}]", translate_ty(inner, ctx)?)),
        Ty::Map { key, value, .. } => {
            if !matches!(**key, Ty::String) {
                return None;
            }
            Some(format!("[Swift.String: {}]", translate_ty(value, ctx)?))
        }
        Ty::Union(members) => translate_union(members, ctx),
        Ty::Class(name, args) => match ctx.crossing(name)? {
            ClassCrossing::FunctionSpec => {
                let [final_ty] = &**args else {
                    return None;
                };
                Some(format!(
                    "BamlFunctionSpec<{}>",
                    translate_ty(final_ty, ctx)?
                ))
            }
            ClassCrossing::Stream => {
                let [value] = &**args else {
                    return None;
                };
                Some(format!("BamlStream<{}>", translate_ty(value, ctx)?))
            }
            ClassCrossing::Prompt => args.is_empty().then(|| "BamlPrompt".to_string()),
            ClassCrossing::HostValue => args.is_empty().then(|| HANDLE.to_string()),
            ClassCrossing::Fields | ClassCrossing::Opaque | ClassCrossing::Media(_) => {
                let path = TranslateCtx::named_ref(name, &ctx.supported_classes)?;
                if args.is_empty() {
                    return Some(path);
                }
                if args.iter().any(|arg| holds_native_tuple(arg, ctx)) {
                    return None;
                }
                let translated: Vec<String> = args
                    .iter()
                    .map(|a| translate_ty(a, ctx))
                    .collect::<Option<_>>()?;
                Some(format!("{path}<{}>", translated.join(", ")))
            }
        },
        Ty::TypeVar(name) => Some(crate::escape_ident(name.as_str())),
        Ty::Enum(name) => TranslateCtx::named_ref(name, &ctx.supported_enums),
        Ty::TypeAlias(name) => {
            let path = TranslateCtx::named_ref(name, &ctx.supported_aliases)?;
            if ctx.nullable_aliases.contains(&name.to_string()) {
                Some(format!("{path}?"))
            } else {
                Some(path)
            }
        }
        Ty::Tuple(items) => translate_tuple(items, ctx),
        _ => None,
    }
}

fn translate_tuple(items: &[Ty], ctx: &TranslateCtx) -> Option<String> {
    let slots = items
        .iter()
        .map(|item| translate_ty(item, ctx))
        .collect::<Option<Vec<_>>>()?;
    match slots.as_slice() {
        [] => None,
        [item] => Some(format!("BamlBridge.Tuple1<{item}>")),
        _ => Some(format!("({})", slots.join(", "))),
    }
}

pub(crate) fn holds_native_tuple(ty: &Ty, ctx: &TranslateCtx) -> bool {
    match ty {
        Ty::Tuple(items) => {
            items.len() >= 2 || items.iter().any(|item| holds_native_tuple(item, ctx))
        }
        Ty::List(inner) => holds_native_tuple(inner, ctx),
        Ty::Map { value, .. } => holds_native_tuple(value, ctx),
        Ty::Union(members) => members.iter().any(|member| holds_native_tuple(member, ctx)),
        Ty::TypeAlias(name) => ctx
            .alias_bodies
            .get(&name.to_string())
            .is_some_and(|body| holds_native_tuple(body, ctx)),
        _ => false,
    }
}

pub(crate) const MAX_UNION_ARITY: usize = 8;

pub(crate) fn normalize_union(members: &[Ty]) -> (Vec<Ty>, bool) {
    let mut nullable = false;
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut non_null: Vec<Ty> = Vec::new();
    for member in members {
        if matches!(member, Ty::Null) {
            nullable = true;
            continue;
        }
        if seen.insert(format!("{member:?}")) {
            non_null.push(member.clone());
        }
    }
    (non_null, nullable)
}

pub(crate) struct UnionArm {
    pub swift: String,
    pub members: Vec<Ty>,
}

pub(crate) fn union_arms(non_null: &[Ty], ctx: &TranslateCtx) -> Option<Vec<UnionArm>> {
    let mut arms: Vec<UnionArm> = Vec::new();
    for member in non_null {
        let swift = translate_ty(member, ctx)?;
        let leaf = is_leaf(member, ctx);
        match arms
            .iter_mut()
            .find(|arm| arm.swift == swift && leaf && arm.members.iter().all(|m| is_leaf(m, ctx)))
        {
            Some(arm) => arm.members.push(member.clone()),
            None => arms.push(UnionArm {
                swift,
                members: vec![member.clone()],
            }),
        }
    }
    Some(arms)
}

fn is_leaf(ty: &Ty, ctx: &TranslateCtx) -> bool {
    match ty {
        Ty::Int
        | Ty::Bigint
        | Ty::Float
        | Ty::String
        | Ty::Bool
        | Ty::Uint8Array
        | Ty::Media(_)
        | Ty::Literal(..)
        | Ty::Enum(_)
        | Ty::PromptAst => true,
        Ty::Class(name, _) => match ctx.crossing(name) {
            Some(
                ClassCrossing::Opaque
                | ClassCrossing::Stream
                | ClassCrossing::FunctionSpec
                | ClassCrossing::Media(_)
                | ClassCrossing::Prompt,
            ) => true,
            Some(ClassCrossing::Fields | ClassCrossing::HostValue) | None => false,
        },
        Ty::TypeAlias(name) => ctx
            .alias_bodies
            .get(&name.to_string())
            .is_some_and(|body| is_leaf(body, ctx)),
        _ => false,
    }
}

fn translate_union(members: &[Ty], ctx: &TranslateCtx) -> Option<String> {
    let (non_null, nullable) = normalize_union(members);
    let suffix = if nullable { "?" } else { "" };
    let arms = translate_union_arms(&non_null, ctx)?;
    match arms.len() {
        0 => Some("BamlNull".to_string()),
        1 => Some(format!("{}{suffix}", arms[0])),
        n if n <= MAX_UNION_ARITY => Some(format!("BamlUnion{n}<{}>{suffix}", arms.join(", "))),
        _ => None,
    }
}

pub(crate) fn translate_union_arms(non_null: &[Ty], ctx: &TranslateCtx) -> Option<Vec<String>> {
    Some(
        union_arms(non_null, ctx)?
            .into_iter()
            .map(|arm| arm.swift)
            .collect(),
    )
}

pub(crate) fn translate_optional_arg_inner(ty: &Ty, ctx: &TranslateCtx) -> Option<String> {
    if let Ty::Union(members) = ty {
        let (non_null, nullable) = normalize_union(members);
        if nullable {
            let arms = translate_union_arms(&non_null, ctx)?;
            return match arms.len() {
                0 => Some("BamlNull".to_string()),
                1 => Some(arms[0].clone()),
                n if n <= MAX_UNION_ARITY => Some(format!("BamlUnion{n}<{}>", arms.join(", "))),
                _ => None,
            };
        }
    }
    translate_ty(ty, ctx)
}

pub(crate) type TypeVarSlot<'a> = &'a dyn Fn(&ParamTy) -> String;

pub(crate) fn generic_param_slot(param: &ParamTy) -> String {
    own_slot(&crate::escape_ident(param.as_str()))
}

pub(crate) fn own_slot(swift: &str) -> String {
    format!("BamlSlot<{swift}>.own")
}

pub(crate) fn slot_expr(ty: &Ty, ctx: &TranslateCtx, vars: TypeVarSlot<'_>) -> Option<String> {
    match ty {
        Ty::Int
        | Ty::Bigint
        | Ty::Float
        | Ty::String
        | Ty::Bool
        | Ty::Null
        | Ty::Uint8Array
        | Ty::PromptAst
        | Ty::Media(_)
        | Ty::Enum(_) => Some(own_slot(&translate_ty(ty, ctx)?)),
        Ty::Literal(lit, ..) => Some(match lit {
            baml_base::Literal::String(value) => {
                format!("BamlSlot<Swift.String>.literal({value:?})")
            }
            baml_base::Literal::Int(value) => format!("BamlSlot<Swift.Int>.literal({value})"),
            baml_base::Literal::Bool(value) => format!("BamlSlot<Swift.Bool>.literal({value})"),
            baml_base::Literal::Bigint(value) => {
                format!("BamlSlot<BamlBigInt>.literal(bigint: \"{value}\")")
            }
            baml_base::Literal::Float(_) => return None,
        }),
        Ty::List(inner) => Some(format!("BamlSlots.list({})", slot_expr(inner, ctx, vars)?)),
        Ty::Map { key, value, .. } => {
            if !matches!(**key, Ty::String) {
                return None;
            }
            Some(format!("BamlSlots.map({})", slot_expr(value, ctx, vars)?))
        }
        Ty::Union(members) => {
            let (non_null, nullable) = normalize_union(members);
            let inner = union_slot(&non_null, ctx, vars)?;
            Some(if nullable && !non_null.is_empty() {
                format!("BamlSlots.optional({inner})")
            } else {
                inner
            })
        }
        Ty::Class(name, args) if ctx.crossing(name) == Some(ClassCrossing::HostValue) => {
            args.is_empty().then(handle_slot)
        }
        Ty::Class(name, args) => {
            let fqn = name.to_string();
            let swift = translate_ty(ty, ctx)?;
            let constructor = match ctx.crossing(name) {
                Some(ClassCrossing::FunctionSpec) => Some("functionSpec"),
                Some(ClassCrossing::Stream) => Some("stream"),
                _ => None,
            };
            if let Some(constructor) = constructor {
                let [argument] = &**args else {
                    return None;
                };
                return Some(format!(
                    "BamlSlots.{constructor}(\"{fqn}\", {})",
                    slot_expr(argument, ctx, vars)?
                ));
            }
            if args.is_empty() {
                return Some(own_slot(&swift));
            }
            let arguments = args
                .iter()
                .map(|arg| slot_expr(arg, ctx, vars))
                .collect::<Option<Vec<_>>>()?;
            Some(format!(
                "BamlSlot<{swift}>._classType(\"{fqn}\", {})",
                arguments.join(", ")
            ))
        }
        Ty::TypeVar(param) => Some(vars(param)),
        Ty::TypeAlias(name) => {
            let fqn = name.to_string();
            if let Some(body) = ctx.alias_bodies.get(&fqn) {
                return slot_expr(body, ctx, vars);
            }
            let path = TranslateCtx::named_ref(name, &ctx.supported_aliases)?;
            Some(if ctx.nullable_aliases.contains(&fqn) {
                format!("BamlSlots.nullable({})", own_slot(&path))
            } else {
                own_slot(&path)
            })
        }
        Ty::Tuple(items) if !items.is_empty() => {
            let slots = items
                .iter()
                .map(|item| slot_expr(item, ctx, vars))
                .collect::<Option<Vec<_>>>()?;
            Some(format!("BamlSlots.tuple({})", slots.join(", ")))
        }
        _ => None,
    }
}

pub(crate) const HANDLE: &str = "BamlHandle?";

pub(crate) fn handle_slot() -> String {
    "BamlSlots.optional(BamlSlot<BamlHandle>._leaf(.hostValue))".to_string()
}

pub(crate) fn engine_handle_slot() -> String {
    "BamlSlots.optional(BamlSlot<BamlHandle>._leaf(.unknown))".to_string()
}

pub(crate) fn is_handle(ty: &Ty, ctx: &TranslateCtx) -> bool {
    match ty {
        Ty::Class(name, _) => ctx.crossing(name) == Some(ClassCrossing::HostValue),
        _ => false,
    }
}

fn union_slot(non_null: &[Ty], ctx: &TranslateCtx, vars: TypeVarSlot<'_>) -> Option<String> {
    let arms = union_arms(non_null, ctx)?
        .iter()
        .map(|arm| arm_slot(arm, ctx, vars))
        .collect::<Option<Vec<_>>>()?;
    match arms.len() {
        0 => Some(own_slot("BamlNull")),
        1 => arms.into_iter().next(),
        n if n <= MAX_UNION_ARITY => Some(format!("BamlSlots.union({})", arms.join(", "))),
        _ => None,
    }
}

pub(crate) fn arm_slot(
    arm: &UnionArm,
    ctx: &TranslateCtx,
    vars: TypeVarSlot<'_>,
) -> Option<String> {
    match arm.members.as_slice() {
        [member] => slot_expr(member, ctx, vars),
        members => {
            let slots = members
                .iter()
                .map(|member| slot_expr(member, ctx, vars))
                .collect::<Option<Vec<_>>>()?;
            Some(format!(
                "BamlSlot<{}>.oneOf({})",
                arm.swift,
                slots.join(", ")
            ))
        }
    }
}

pub(crate) fn optional_arg_inner_slot(
    ty: &Ty,
    ctx: &TranslateCtx,
    vars: TypeVarSlot<'_>,
) -> Option<String> {
    if let Ty::Union(members) = ty {
        let (non_null, nullable) = normalize_union(members);
        if nullable {
            return union_slot(&non_null, ctx, vars);
        }
    }
    slot_expr(ty, ctx, vars)
}
